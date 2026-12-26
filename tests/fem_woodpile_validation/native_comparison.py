"""Audit archived native FEM CPU relaxation on the Ni-28 or box control mesh.

Read only the recorded FMMT, command receipts, final coefficient artifact and
uncompressed Zarr v2 table. No input script is executed. See docs/validation/2026-12-21-woodpile-native-comparison.md.
"""
from __future__ import annotations

import argparse
from dataclasses import dataclass
from datetime import datetime
from hashlib import sha256
from itertools import combinations
import json
from math import factorial, isclose, prod
from pathlib import Path
import struct

import numpy as np


CPU = dict(backend="fem", device="cpu", mode="strict", precision="double")
MU0 = 4e-7 * np.pi
DIRECTION = np.array([1., 1., 0.]) / np.sqrt(2)
I, J = np.array(list(combinations(range(4), 2))).T
BATCH = 8192
MAX_STEPS = 500
TORQUE_TOLERANCE_APM = .003


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def read(path):
    return json.loads(path.read_bytes())


def digest(data):
    return "sha256:" + sha256(data).hexdigest()


@dataclass
class Mesh:
    nodes: np.ndarray
    cells: np.ndarray
    magnetic: np.ndarray
    sha: str
    native_sha: str
    revision: int
    build_id: str


def read_mesh(case):
    buf = (case / "build.fmmt").read_bytes()
    fingerprint = sha256(buf).hexdigest()
    require(buf[:8] == b"FMMT\x02\x01\0\0" and len(buf) >= 64, "expected FMMT v2")
    n, t, f, nt, nf, mt, mf, offset, gt, gf = struct.unpack_from("<10I", buf, 8)
    require(n and t and f and (nt, nf, mt, offset) == (4*t, 3*f, t, 64)
            and mf in (0, f) and gt in (0, t) and gf in (0, f), "invalid topology counts")

    def block(count, dtype="<u4"):
        nonlocal offset
        offset = (offset+7) & ~7
        a = np.frombuffer(buf, dtype=dtype, count=count, offset=offset)
        offset += a.nbytes
        return a

    nodes = block(3*n, "<f8").reshape(n, 3)
    require(np.isfinite(nodes).all(), "nonfinite coordinates")
    require((block(t) == 1).all() and (block(t+1) == np.arange(t+1)*4).all(), "expected Tet4 CSR")
    cells = block(nt).reshape(t, 4)
    require(cells.max() < n and (block(f) == 1).all(), "invalid Tet4 or non-Tri3 facet")
    block(f)  # facet roles
    require((block(f+1) == np.arange(f+1)*3).all() and block(nf).max() < n, "invalid Tri3 CSR")
    markers = block(mt)
    block(mf)
    for count in (gt, gf):
        if count:
            block(count, "<u8")
    require(offset == len(buf) and len(np.unique(markers)) == 2 and markers.min() == 0,
            "expected one magnetic marker and air in a complete FMMT")
    count = int(np.count_nonzero(markers))
    require((markers[:count] != 0).all(), "magnetic cells must match the leading mesh part")
    for tag in ("build", "after"):
        meta = read(case / (tag + ".json"))
        manifest = meta["manifest"]
        if tag == "build":
            revision, build_id = manifest["source_scene_revision"], manifest["generation_id"]
        require(manifest["source_scene_revision"] == revision, "unrelated mesh revisions")
        require(meta["sha256"] == fingerprint and (tag == "build" or
                sha256((case / "after.fmmt").read_bytes()).hexdigest() == fingerprint),
                "mesh changed between Build and Compute")
        require(manifest["topology_schema_version"] == 2 and manifest["topology_counts"] == dict(
            node_count=n, element_count=t, boundary_face_count=f), "manifest topology mismatch")
        part, = [p for p in manifest["mesh_parts"] if p["role"] == "magnetic_object"]
        require((part["object_id"], part["element_start"], part["element_count"]) ==
                ("woodpile-ni", 0, count), "wrong Ni ownership")
    h = sha256(b"fullmag.fem_native_indexed_geometry.v1\0" + struct.pack("<QQ", n, t))
    h.update(nodes)
    for start in range(0, t, BATCH):
        tet = cells[start:start+BATCH]
        records = np.zeros((len(tet), 9), "<u4")
        records[:, 0], records[:, 1:5] = 1, tet
        h.update(records)
        xyz = nodes[tet]
        vol = np.linalg.det(xyz[:, 1:]-xyz[:, :1])/6
        require(np.all(np.isfinite(vol) & (vol > 0)), "invalid tetrahedron")
    return Mesh(nodes, cells, cells[:count], fingerprint, "sha256:" + h.hexdigest(), revision, build_id)


def space(mesh, order):
    """Use first-occurrence MFEM edge ids and authenticate the map before evaluating P2."""
    n = len(mesh.nodes)
    dofs, signature = mesh.magnetic, None
    if order == 2:
        pairs = np.empty((len(mesh.cells), 6), "<u8")
        for col, (i, j) in enumerate(zip(I, J)):
            a, b = mesh.cells[:, i], mesh.cells[:, j]
            pairs[:, col] = (np.minimum(a, b).astype("<u8") << 32) | np.maximum(a, b)
        unique, first, inverse = np.unique(pairs, return_index=True, return_inverse=True)
        sequence = np.argsort(first)
        keys = unique[sequence]
        signature = digest(np.column_stack((keys >> 32, keys & 0xffffffff)).astype("<u4"))
        ids = np.empty_like(sequence)
        ids[sequence] = n + np.arange(len(sequence))
        dofs = np.column_stack((mesh.magnetic, ids[inverse.reshape(-1, 6)[:len(mesh.magnetic)]]))
        n += len(sequence)
    active = np.zeros(n, bool)
    active[dofs] = True
    return dofs, active, signature


def gram(order):
    """Exact element mean of products of tetrahedral Bernstein polynomials."""
    eye = np.eye(4, dtype=int)
    indices = eye if order == 1 else np.vstack((2*eye, eye[I]+eye[J]))
    def multi(a):
        return prod(factorial(int(k)) for k in a)
    scale = 6 * factorial(order)**2 / factorial(3+2*order)
    return np.array([[scale*multi(a+b)/(multi(a)*multi(b)) for a in indices] for b in indices])


GRAM = {4: gram(1), 10: gram(2)}


def mean_square(coeff):
    return np.einsum("nic,ij,njc->n", coeff, GRAM[coeff.shape[1]], coeff, optimize=True)


def gradient_square(xyz, coeff):
    """Exact cell mean |grad m|². The derivative of a quadratic is affine."""
    jac = xyz[:, 1:] - xyz[:, :1]
    if coeff.shape[1] == 4:
        return np.sum(np.linalg.solve(jac, coeff[:, 1:]-coeff[:, :1])**2, axis=(1, 2))
    controls = np.empty((len(xyz), 4, 4, 3))
    controls[:, range(4), range(4)] = coeff[:, :4]
    controls[:, I, J] = controls[:, J, I] = coeff[:, 4:]
    rhs = 2*(controls[:, 1:]-controls[:, :1])
    grad = np.linalg.solve(jac, rhs.reshape(-1, 3, 12)).reshape(-1, 3, 4, 3)
    return mean_square(grad.transpose(0, 2, 1, 3).reshape(-1, 4, 9))


def integrals(mesh, dofs, m, *, p1=None):
    """Integrate one state, or its difference from the degree-elevated P1 state."""
    volume, moment, square, z_square, gradient = 0., np.zeros(3), 0., 0., 0.
    for start in range(0, len(dofs), BATCH):
        sl = slice(start, start + BATCH)
        xyz, coeff = mesh.nodes[mesh.magnetic[sl]], m[dofs[sl]]
        vol = np.linalg.det(xyz[:, 1:] - xyz[:, :1])/6
        if p1 is None:
            gradient += vol @ gradient_square(xyz, coeff)
        else:
            vertices = p1[mesh.magnetic[sl]]
            coeff[:, :4] -= vertices
            coeff[:, 4:] -= .5*(vertices[:, I] + vertices[:, J])
        moment += vol @ coeff.mean(axis=1)
        volume += vol.sum()
        square += vol @ mean_square(coeff)
        z_square += vol @ mean_square(coeff[:, :, 2:])
    return dict(volume_m3=float(volume), mean=(moment/volume).tolist(),
                rms_m=float(np.sqrt(square/volume)), rms_mz=float(np.sqrt(z_square/volume)),
                gradient_m=float(gradient) if p1 is None else None)


def validate_completion(c, step, torque, *, diagnostic):
    """Keep the stage metric separate from the last table torque in A/m."""
    reason, metric = c["reason"], c["metric"]
    name = c.get("metric_name", metric)
    value, threshold = c["metric_value"], c["threshold"]
    require(c["status"] == "completed" and np.isfinite(torque) and torque >= 0
            and all(type(x) in (float, int) and np.isfinite(x) for x in (value, threshold)),
            "incomplete stage or invalid stop metric")
    if reason == "torque":
        require(c["converged"] is True and metric == name == "max_torque_apm"
                and threshold == TORQUE_TOLERANCE_APM and 0 <= value <= threshold and torque <= threshold
                and isclose(torque, value, abs_tol=1e-7, rel_tol=0),
                "missing or inconsistent torque convergence at 0.003 A/m")
        unit = "A/m"
    else:
        # StageMetricKind::Steps and ::NumericalStagnation are dimensionless.
        limited = (reason == "max_steps" and metric == name == "steps"
                   and value == threshold == step == MAX_STEPS)
        stationary = (reason == "gradient" and metric == "numerical_stagnation"
                      and name == "representability_stationary" and value == threshold == 1.)
        require(c["converged"] is False and (limited or stationary),
                "unsupported or inconsistent nonconverged completion")
        require(diagnostic, f"unqualified relaxation ({reason}, step {int(step)}, {torque:g} A/m). "
                "Use --diagnostic to inspect the final iterate.")
        unit = "1"
    require(c.get("metric_unit", unit) == unit, "incorrect unit for the stop metric")
    return dict(c, metric_unit=unit)


def read_table(attempt, *, diagnostic=False):
    table = attempt / "main.zarr/stages/stage_0000_relax/table"
    meta, attrs = read(table / ".zarray"), read(table / ".zattrs")
    columns = attrs["quantities"]
    rows, width = meta["shape"]
    require(rows in range(1, MAX_STEPS+2) and width == len(set(columns)) == len(columns)
            and set(columns) == {"step", "mx", "my", "mz", "e_ex", "e_demag", "e_total", "max_torque_T"}
            and meta["chunks"] in ([1, width], [rows, width]) and meta["dtype"] == "<f8" and meta["order"] == "C"
            and meta["zarr_format"] == 2 and meta["compressor"] is None and meta["filters"] is None
            and meta.get("dimension_separator", ".") == ".", "unsupported or incomplete Zarr table")
    require(attrs["completion_stage_identity"] == dict(stage_id="relax", stage_index=0, target="main"),
            "wrong stage identity")
    # Current stage autosave publishes one buffered chunk. Older runs used one per row.
    chunk_rows = meta["chunks"][0]
    for block in range(rows // chunk_rows):
        chunk = (table / f"{block}.0").read_bytes()
        require(len(chunk) == chunk_rows*width*8, f"wrong size for table chunk {block}")
        for offset, values in enumerate(np.frombuffer(chunk, "<f8").reshape(chunk_rows, width)):
            i = block*chunk_rows + offset
            row = dict(zip(columns, values.tolist()))
            require(np.isfinite(values).all() and row["step"] == i and row["max_torque_T"] >= 0,
                    f"invalid table row {i}")
    torque = row["max_torque_T"]/MU0
    completion = validate_completion(attrs["completion"], row["step"], torque, diagnostic=diagnostic)
    return row, attrs["provenance"], float(torque), completion


def cpu(request):
    return all(request.get(k) == v for k, v in CPU.items())


def source_snapshot(provenance):
    route = provenance["execution_resolution"]
    require(provenance["execution_engine"] == "fem_cpu_native" and provenance["precision"] == "double"
            and provenance["execution_mode"] == "strict" and not provenance["lossy_fallback_used"]
            and provenance["demag_operator_kind"] == "fem_poisson_robin"
            and provenance["resolved_energy_minimizer"] == "projected_gradient_bb"
            and all(cpu(route[key]) for key in ("authored_request", "effective_request", "resolved_execution"))
            and route["fallback_occurred"] is False, "wrong or fallback native execution")
    snapshot = provenance["build_identity"]["source_snapshot_sha256"]
    require(len(snapshot) == 64 and len(bytes.fromhex(snapshot)) == 32, "invalid source snapshot")
    return snapshot


def run_receipt(attempt):
    run, number = attempt.parent.name, attempt.name.removeprefix("relax-attempt-")
    manifest = read(attempt / "fullmag-run.json")
    out = read(attempt / "output-storage.json")
    resolved = out["resolved"]
    require(number.isdecimal() and int(number) > 0 and manifest["schema"] == "fullmag.run_manifest.v1"
            and manifest["run_id"] == resolved["run_id"] == f"{run}-{number}"
            and manifest["status"] == "completed" and manifest["error"] is None
            and cpu(manifest["requested"]) and cpu(manifest["resolved"])
            and out["schema"] == "fullmag.output_storage.resolved.v1" and out["state"] == "succeeded"
            and resolved["data_format"] == "zarr" and Path(resolved["output_dir"]).parts[-3:] == attempt.parts[-3:],
            "incomplete, wrong-device or unrelated native run")
    start, stop = (datetime.fromisoformat(manifest[k].replace("Z", "+00:00"))
                   for k in ("started_at", "finished_at"))
    require(stop >= start, "invalid run times")
    return manifest["run_id"], (stop-start).total_seconds()


def validate_mapping(mapping, receipt, n):
    """Match FemLocalNodeIndexMap::content_sha256 for nonperiodic serial CPU."""
    schema = "fullmag.fem_local_node_index_map.v1"
    representation = receipt["representation"]
    require(receipt["schema_version"] == "fullmag.fem_local_node_snapshot_receipt.v1"
            and representation["state_space"] == "local_node_aos" and mapping["schema_version"] == schema
            and representation["local_node_count"] == representation["true_node_count"] == n
            and mapping["mfem_local_dof_count"] == mapping["mfem_true_dof_count"] == n
            and mapping["local_node_count"] == mapping["core_periodic_class_count"] == n
            and mapping["core_periodic_map_revision"] == representation["periodic_map_revision"] == 0,
            "noncanonical native representation")
    identity = np.arange(n, dtype="<u4")
    h = sha256(schema.encode() + bytes(1) + struct.pack("<5Q", n, n, n, n, 0))
    for key in ("canonical_node_to_mfem_local_dof", "local_node_to_core_class", "core_class_representatives"):
        require(np.array_equal(mapping[key], identity), f"unsupported map {key}")
        h.update(struct.pack("<Q", n))
        h.update(identity)
    require("sha256:"+h.hexdigest() == receipt["native_node_map_sha256"], "native node map digest mismatch")


def read_field(attempt, mesh, order, active, signature, step, snapshot):
    field = read(attempt / "solver/m_final.json")
    layout, identity = field["layout"], field["state_identity"]
    receipt, mapping = field["native_state_snapshot"], field["native_node_map"]
    v, n = len(mesh.nodes), len(active)
    validate_mapping(mapping, receipt, n)
    require(source_snapshot(field["provenance"]) == snapshot and field["observable"] == "m"
            and field["unit"] == "1" and field["step"] == receipt["snapshot_step"] == step
            and receipt["native_indexed_geometry_sha256"] == mesh.native_sha
            and identity["backend"] == layout["backend"] == "fem"
            and identity["schema_version"] == "magnetization_state.v1"
            and identity["sample_count"] == layout["n_nodes"] == n
            and layout["fe_order"] == order and layout["n_elements"] == len(mesh.cells),
            "inconsistent geometry, step, order, coefficient count or node map")
    if order == 2:
        mask = layout["p2_magnetization"]
        require(mask["schema_version"] == "fullmag.fem.bernstein-magnetization.v1"
                and mask["basis"] == "bernstein" and mask["order"] == order
                and mask["ordering"] == "vertices_then_mfem_edges"
                and mask["vertex_count"] == layout["geometry_node_count"] == v
                and mask["edge_count"] == n-v and mask["map_sha256"] == signature,
                "P2 coefficient map differs from ordered MFEM edges")
    else:
        mask = layout["field_semantics"]
        require(mask["format"] == "fullmag.fem_p1_m_field_semantics.v1"
                and "p2_magnetization" not in layout, "unexpected P1 semantics")
    marked = np.asarray(mask["active_node_mask"])
    require(marked.dtype == bool and np.array_equal(marked, active), "magnetic support differs from FMMT")
    values = np.asarray(field.pop("values"), dtype="<f8")
    require(values.shape == (n, 3) and np.isfinite(values).all()
            and digest(values) == receipt["values_sha256"] and not values[~active].any()
            and np.all(np.abs(np.linalg.norm(values[active], axis=1)-1.) <= 1e-8),
            "invalid or unbound magnetization coefficients")
    return values, layout["topology_fingerprint"], receipt["values_sha256"]


@dataclass
class State:
    mesh: Mesh
    dofs: np.ndarray
    values: np.ndarray
    summary: dict


def read_endpoint(attempt, mesh, order, field_t, *, diagnostic=False):
    require(order in (1, 2), "unsupported magnetization order")
    run_id, elapsed = run_receipt(attempt)
    row, provenance, torque, completion = read_table(attempt, diagnostic=diagnostic)
    stop_torque = completion["metric_value"] if completion["metric"] == "max_torque_apm" else None
    snapshot = source_snapshot(provenance)
    dofs, active, signature = space(mesh, order)
    m, topology, m_sha = read_field(attempt, mesh, order, active, signature, row["step"], snapshot)
    moments = integrals(mesh, dofs, m)
    mean = np.array(moments["mean"])
    exchange = moments.pop("gradient_m") * 8e-12
    zeeman = -400000. * moments["volume_m3"] * float(mean @ field_t)
    require(np.allclose(mean, [row[k] for k in ("mx", "my", "mz")], rtol=0., atol=5e-10),
            "coefficient mean disagrees with table")
    require(isclose(exchange, row["e_ex"], rel_tol=1e-8, abs_tol=1e-28) and row["e_demag"] >= 0
            and isclose(exchange+row["e_demag"]+zeeman, row["e_total"], rel_tol=1e-8, abs_tol=1e-28),
            "exchange or total energy disagrees with integrated field")
    return State(mesh, dofs, m, dict(
        **moments, parallel=float(mean @ DIRECTION), order=order, coefficients=len(m),
        active_coefficients=int(active.sum()), vertices=len(mesh.nodes), magnetic_tets=len(mesh.magnetic),
        step=int(row["step"]), qualified=completion["converged"], completion=completion,
        torque_tolerance_apm=TORQUE_TOLERANCE_APM, torque_table_apm=torque, torque_stop_apm=stop_torque,
        torque_difference_apm=None if stop_torque is None else torque-stop_torque,
        energy_j=row["e_total"], demag_j=row["e_demag"],
        exchange_j=exchange, zeeman_j=zeeman, static_field_T=list(field_t), duration_s=elapsed,
        run_id=run_id, mesh_sha256=mesh.sha, topology_fingerprint=topology, values_sha256=m_sha,
        indexed_geometry_sha256=mesh.native_sha, map_sha256=signature, source_snapshot_sha256=snapshot))


def cap_points():
    """Axial cap centres in metres for the Ni-28 model, inner offset 15 nm."""
    points = []
    for layer in range(8):
        axis, count = 1-layer % 2, 4-(layer//2) % 2
        z = (layer//2-1.5)*500*np.sqrt(2) + (layer % 2-.5)*350
        for rod in range(count):
            for sign in (-1, 1):
                p = [0., 0., z]
                p[axis], p[1-axis] = sign*2140., (rod-(count-1)/2)*1000
                points.append(p)
    return np.asarray(points)*1e-9


def cap_ring_points(radius_nm):
    """Fixed 16-point rings in the tangent plane of each axial probe."""
    centres = cap_points()
    points = np.repeat(centres[:, None], 16, axis=1)
    transverse = (np.abs(centres[:, 0]) > np.abs(centres[:, 1])).astype(int)
    angle = np.arange(16)*np.pi/8
    points[np.arange(len(points)), :, transverse] += radius_nm*1e-9*np.cos(angle)
    points[:, :, 2] += radius_nm*1e-9*np.sin(angle)
    return points


def clip_weights(height, width):
    """Integrate shape functions on h>0, normalized by *unclipped* tetrahedron volume."""
    count = (height > 0).sum(axis=1)
    weights = np.zeros((len(height), width))
    weights[count == 4] = 1/width
    for positive in (1, 2, 3):
        h = height[count == positive]
        if not len(h):
            continue
        # The first corner is isolated for 1 or 3 positives, otherwise split the wedge.
        order = np.argsort(h, axis=1)
        if positive != 3:
            order = order[:, ::-1]
        a, b, c, d = np.eye(4)[order].transpose(1, 0, 2)

        def cut(x, y):
            u, v = ((h*t).sum(axis=1, keepdims=True) for t in (x, y))
            return (u*y-v*x)/(u-v)

        def piece(*corners):
            t = np.stack(corners, axis=1)
            mean = t.mean(axis=1)
            if width == 10:
                m = t.transpose(0, 2, 1) @ GRAM[4] @ t
                mean = np.column_stack((m.diagonal(axis1=1, axis2=2), 2*m[:, I, J]))
            return np.abs(np.linalg.det(t))[:, None]*mean

        if positive == 2:
            ac, ad, bc, bd = cut(a, c), cut(a, d), cut(b, c), cut(b, d)
            w = piece(a, ac, ad, b) + piece(ac, ad, b, bc) + piece(ad, b, bc, bd)
        else:
            w = piece(a, cut(a, b), cut(a, c), cut(a, d))
            if positive == 3:
                w = 1/width-w
        weights[count == positive] = w
    require(np.all((weights >= -1e-14) & (weights <= 1/width+1e-14)), "invalid cap moments")
    return weights


def cap_mean(state):
    """Union of four disjoint Ni regions beyond the archived 1900 nm section planes."""
    volume, moment = 0., np.zeros(3)
    for start in range(0, len(state.dofs), BATCH):
        sl = slice(start, start+BATCH)
        xyz = state.mesh.nodes[state.mesh.magnetic[sl]]
        vol = np.linalg.det(xyz[:, 1:]-xyz[:, :1])/6
        planes = np.stack([s*xyz[:, :, k]-1900e-9 for k in (0, 1) for s in (-1, 1)])
        require(np.all((planes.max(axis=2) > 0).sum(axis=0) <= 1), "overlapping cap sections")
        for h in planes:
            selected = h.max(axis=1) > 0
            if selected.any():
                dofs = state.dofs[sl][selected]
                w = vol[selected, None]*clip_weights(h[selected], dofs.shape[1])
                volume += w.sum()
                moment += np.einsum("ni,nij->j", w, state.values[dofs])
    require(0 < volume < state.summary["volume_m3"], "empty or invalid cap volume")
    return dict(volume_m3=float(volume), mean=(moment/volume).tolist())


def probe_values(mesh, dofs, m, points):
    """Locate physical points in magnetic cells, including shared faces."""
    from scipy.spatial import cKDTree

    centres = np.empty((len(mesh.magnetic), 3))
    radius = 0.
    for start in range(0, len(centres), BATCH):
        sl = slice(start, start+BATCH)
        xyz = mesh.nodes[mesh.magnetic[sl]]
        centres[sl] = xyz.mean(axis=1)
        radius = max(radius, np.linalg.norm(xyz-centres[sl, None], axis=2).max())
    tree = cKDTree(centres)
    samples = []
    for point in points:
        ids = np.asarray(tree.query_ball_point(point, radius*(1+1e-8)), dtype=int)
        xyz = mesh.nodes[mesh.magnetic[ids]]
        tail = np.linalg.solve((xyz[:, 1:]-xyz[:, :1]).transpose(0, 2, 1),
                               (point-xyz[:, 0])[:, :, None])[:, :, 0]
        lam = np.column_stack((1-tail.sum(axis=1), tail))
        inside = np.min(lam, axis=1) >= -1e-8
        require(inside.any(), f"probe outside magnetic material at {point}")
        lam = lam[inside]
        shape = lam if dofs.shape[1] == 4 else np.column_stack((lam**2, 2*lam[:, I]*lam[:, J]))
        traces = np.einsum("ni,nij->nj", shape, m[dofs[ids[inside]]])
        require(np.ptp(traces, axis=0).max() < 1e-7, "ambiguous interface trace")
        samples.append(traces[0])
    return np.array(samples)


def configuration(case, storage):
    job, ir = read(case / "job.json"), read(case / "model-control.json")
    scene, applied = read(case / "scene.json"), read(case / "applied.json")
    name, order, strength = job["name"], job["order"], job["static_field_T"]
    require(name and name.isidentifier() and order in (1, 2) and job["rf"] is False
            and job["device"] == "cpu" and job["object_id"] == "woodpile-ni"
            and np.isfinite(strength) and strength > 0, "unsupported native job")
    script = (case / f"{name}.py").read_bytes()
    marker = f"magnetization_order({order})"
    require(sha256(script).hexdigest() == job["source_sha256"] == applied["source_sha256"]
            and script == (storage / f"{name}.py").read_bytes() and script.decode().count(marker) == 1
            and scene["revision"] == applied["scene_revision"], "unrelated scene or stale study source")
    normalized = script.decode().replace(name, "SAME_STUDY").replace(marker, "magnetization_order(ORDER)")
    pair = sha256(normalized.encode()).hexdigest()
    require(job["paired_source_sha256"] == pair, "paired source digest mismatch")
    study = ir["study"]
    policy = ir["backend_policy"]
    fem = policy["discretization_hints"]["fem"]
    require(study["kind"] == "relaxation" and study["algorithm"] == "projected_gradient_bb"
            and study["stop"] == dict(torque_tolerance_apm=TORQUE_TOLERANCE_APM, max_steps=MAX_STEPS)
            and policy["requested_backend"] == "fem" and policy["execution_precision"] == "double"
            and fem.pop("order") == order and isclose(fem["hmax"], job["target_h_nm"]*1e-9, rel_tol=1e-13),
            "unsupported IR study, order or size")
    config = scene["study"]
    field = config["external_field"]
    require(ir["energy_terms"] == [dict(kind="exchange"), dict(kind="demag", realization="poisson_robin"),
                                   dict(kind="zeeman", B=field)]
            and np.allclose(field, DIRECTION*strength, rtol=0, atol=1e-14)
            and config["backend"] == "fem" and config["fem_magnetization_order"] == order
            and all(config["requested_"+k] == v for k, v in CPU.items())
            and config["exchange_enabled"] is True and config["demag_enabled"] is True
            and config["demag_realization"] == "poisson_robin" and not config.get("pbc")
            and not config.get("initial_state"), "wrong field, execution, interactions or restart")
    obj, = scene["objects"]
    material, = scene["materials"]
    asset, = scene["magnetization_assets"]
    geometry = obj["geometry"]
    require(obj["id"] == job["object_id"] and obj["material_ref"] == material["id"]
            and material["properties"] == dict(Aex=8e-12, Ms=400000., alpha=.008)
            and obj["magnetization_ref"] == asset["id"] and asset["preset_kind"] == "uniform"
            and np.allclose(asset["preset_params"]["direction"], DIRECTION, rtol=0, atol=1e-14)
            and geometry["geometry_kind"] in ("Box", "Difference"), "unsupported material, shape or initial state")
    return job, scene["revision"], dict(paired_source_sha256=pair, control=ir, geometry=geometry,
                                        solver=config["solver"], magnetization=asset, material=material)


def load_case(case, storage, *, diagnostic=False):
    job, revision, config = configuration(case, storage)
    ack = read(case / "compute-ack.json")
    done = read(case / "compute-terminal.json")
    run = done["run_id"]
    binding, pre = done["execution_binding"], done["precondition"]
    require(run.startswith("run-live-") and Path(run).name == run and ack["accepted"] is True
            and binding["run_id"] == run and binding["step_id"] == done["kind"] == "relax"
            and all(ack[k] == done[k] for k in ("execution_binding", "command_id", "request_id"))
            and done["status"] == done["completion_status"] == "completed"
            and all(cpu(done[key]) for key in ("requested_execution", "resolved_execution") if key in done),
            "failed or unrelated Compute command")
    path = storage / (job["name"] + ".zarr") / run
    attempts = list(path.glob("relax-attempt-*"))
    require(len(attempts) == 1, f"expected one native relaxation in {path}")
    mesh = read_mesh(case)
    require(mesh.revision == revision == pre["scene_revision"] and mesh.build_id == pre["domain_generation_id"]
            and job["mesh_sha256"] in (None, mesh.sha), "unrelated Build and Compute")
    field_t = config["control"]["energy_terms"][2]["B"]
    state = read_endpoint(attempts[0], mesh, job["order"], field_t, diagnostic=diagnostic)
    state.summary.update(source_sha256=job["source_sha256"], paired_source_sha256=job["paired_source_sha256"],
                         target_h_nm=job["target_h_nm"], command_id=done["command_id"])
    return state, config


def compare_cases(first, second, storage, *, diagnostic=False):
    a, config = load_case(first, storage, diagnostic=diagnostic)
    order = a.summary["order"]
    report = {f"p{order}": a.summary, "publication_reproduction": "NOT VERIFIED", "caps": None}
    states = [a]
    if second is not None:
        b, other = load_case(second, storage, diagnostic=diagnostic)
        require((order, b.summary["order"]) == (1, 2) and a.summary["run_id"] != b.summary["run_id"]
                and config == other and all(a.summary[k] == b.summary[k] for k in (
                    "mesh_sha256", "topology_fingerprint", "source_snapshot_sha256", "static_field_T")),
                "expected P1 and P2 on identical FMMT, controls, geometry and native build")
        states.append(b)
        diff = integrals(a.mesh, b.dofs, b.values, p1=a.values)
        report.update(p2=b.summary, rms_delta_m=diff["rms_m"], rms_delta_mz=diff["rms_mz"],
                      delta_mean=diff["mean"], delta_energy_j=b.summary["energy_j"]-a.summary["energy_j"])
    if config["geometry"]["geometry_kind"] == "Difference":
        report["caps"] = compare_caps(states)
    qualified = all(state.summary["qualified"] for state in states)
    report.update(qualified=qualified, fmr_equilibrium_certified=False,
                  comparison_kind="qualified_static" if qualified else "diagnostic_final_iterates")
    return report


def compare_caps(states):
    centres = cap_points()
    points = np.vstack([centres] + [cap_ring_points(r).reshape(-1, 3) for r in (10, 20)])
    caps, samples = {"xyz_m": centres.tolist(), "cut_nm": 1900}, []
    for state in states:
        m = probe_values(state.mesh, state.dofs, state.values, points)
        rings = m[len(centres):].reshape(2, len(centres), 16, 3).mean(axis=2)
        samples.append(dict(centre=m[:len(centres)], ring_10nm=rings[0], ring_20nm=rings[1]))
        caps[f"p{state.summary['order']}"] = dict(
            section=cap_mean(state), **{key: a.tolist() for key, a in samples[-1].items()})
    if len(states) == 2:
        first, second = caps["p1"]["section"], caps["p2"]["section"]
        require(isclose(first["volume_m3"], second["volume_m3"], rel_tol=1e-12),
                "different P1/P2 cap integration masks")
        caps["delta_section_mean"] = (np.array(second["mean"])-first["mean"]).tolist()
        for label in samples[0]:
            delta = samples[1][label]-samples[0][label]
            caps[label] = dict(rms_delta_m=float(np.sqrt(np.mean(np.sum(delta**2, axis=1)))),
                               rms_delta_mz=float(np.sqrt(np.mean(delta[:, 2]**2))),
                               max_abs_delta_mz=float(np.max(np.abs(delta[:, 2]))))
    return caps


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--storage", type=Path, required=True)
    parser.add_argument("first", type=Path)
    parser.add_argument("second", type=Path, nargs="?")
    parser.add_argument("--output", type=Path)
    parser.add_argument("--diagnostic", action="store_true",
                        help="report intact, nonconverged final iterates and exit with code 3")
    args = parser.parse_args()
    try:
        report = compare_cases(args.first, args.second, args.storage, diagnostic=args.diagnostic)
        data = json.dumps(report, indent=2, allow_nan=False)
        if args.output:
            with args.output.open("x", encoding="utf-8") as file:
                file.write(data + "\n")
        else:
            print(data)
    except (OSError, KeyError, TypeError, ValueError, IndexError, np.linalg.LinAlgError) as err:
        parser.error(f"native comparison unavailable: {err}")
    if not report["qualified"]:
        parser.exit(3, "Diagnostic only. Nonconverged final iterates cannot be used as FMR equilibria.\n")


if __name__ == "__main__":
    main()
