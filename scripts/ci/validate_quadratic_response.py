"""Read-only validation of a two-stage Fullmag CLI Q2 ball/shell bundle.

Compare at the final state accepted by CPU PG-BB.
Run python validate_quadratic_response.py RUN.zarr --case ball --order 2
Requires NumPy, SciPy and the adjacent independent quadratic_reference.py.
"""
import argparse
import hashlib
import json
import math
from pathlib import Path
import re
import sys

import numpy as np
from numpy.linalg import norm

import quadratic_reference as ref


VOLUME_REL = 1e-12
TORQUE = 3e-3  # A/m
DEMAG_REL = 1e-8
RESPONSE_REL = 1e-4
RESIDUAL_REL = 1e-9
ARRAY = "response/field_payloads.zarr/frequency_0000/vector_xyz_complex"
TANGENT = ARRAY.replace("xyz", "tangent")


def check(ok, label):
    if not ok:
        raise ValueError(label)


def same_value(actual, expected):
    # JSON booleans are distinct from numbers even inside masks and index tables.
    if isinstance(expected, list):
        return (isinstance(actual, list) and len(actual) == len(expected)
                and all(same_value(a, b) for a, b in zip(actual, expected)))
    if isinstance(expected, dict):
        return (isinstance(actual, dict) and actual.keys() == expected.keys()
                and all(same_value(actual[k], v) for k, v in expected.items()))
    compatible = type(actual) is type(expected) or {type(actual), type(expected)} == {float, int}
    return compatible and actual == expected


def fields(obj, label, **expected):
    for key, value in expected.items():
        check(key in obj and same_value(obj[key], value), f"{label}.{key}")


def read(path):
    return json.loads(path.read_text(encoding="utf-8"))


def number(value, label):
    check(type(value) in (float, int) and math.isfinite(value), label)
    return float(value)


def real(data, shape, label):
    check(not any(isinstance(v, bool) for v in np.asarray(data, dtype=object).flat), label)
    a = np.asarray(data)
    check(a.dtype.kind in "fiu" and a.shape == shape and np.isfinite(a).all(), label)
    return a.astype("<f8", copy=False)


def sha(data):
    return "sha256:" + hashlib.sha256(data).hexdigest()


def native_numbering(grid):
    """Derive domain ordering from the frozen source, independent of any output."""
    x, tet, nt, edges = grid
    nv = len(x) - len(edges)
    magnetic = np.unique(tet[:nt, :4])
    vertices = np.r_[magnetic, np.setdiff1d(np.arange(nv), magnetic)]
    inverse = np.argsort(vertices)
    endpoints = np.sort(inverse[edges], axis=1)
    edge_order = np.lexsort((endpoints[:, 1], endpoints[:, 0]))
    return vertices, inverse, endpoints[edge_order], edge_order


def topology(mesh, grid):
    """Check all coordinates, connectivity, material support and boundary roles."""
    x, tet, nt, edges = grid
    nv = len(x) - len(edges)
    outer, interface = ref.surfaces(tet, nt)
    # Fullmag groups magnetic vertices and interfaces before air/exterior,
    # retaining the original facet ordinals and the oriented vertex triples.
    vertices, inverse, native_edges, edge_order = native_numbering(grid)
    faces = inverse[np.vstack((interface, outer))]
    ordinals = np.r_[np.arange(len(interface)) + len(outer), np.arange(len(outer))]
    cells = inverse[tet[:, :4]]
    check(np.array_equal(mesh["nodes"], x[vertices]), "mesh.nodes")
    check(np.array_equal(mesh["quadratic_geometry"]["points_m"], x[nv + edge_order]), "Q2 points")
    fields(mesh["quadratic_geometry"], "Q2", edges=native_edges.tolist())
    fields(mesh["cells"], "cells", types=["tet4"] * len(tet),
           offsets=list(range(0, 4 * len(tet) + 1, 4)), nodes=cells.ravel().tolist(),
           global_ordinals=list(range(len(tet))), mesh_parts=[])
    fields(mesh["facets"], "facets", types=["tri3"] * len(faces),
           offsets=list(range(0, 3 * len(faces) + 1, 3)), nodes=faces.ravel().tolist(),
           global_ordinals=ordinals.tolist(),
           roles=["material_interface"] * len(interface) + ["exterior"] * len(outer))
    fields(mesh, "mesh", element_markers=[1] * nt + [0] * (len(tet) - nt),
           boundary_markers=[20] * len(interface) + [10] * len(outer))
    check(not mesh.get("periodic_boundary_pairs") and not mesh.get("periodic_node_pairs"),
          "unexpected periodic mesh")
    # Independent check of the actual native vertex/cell export (not a Q2 digest).
    records = np.zeros((len(tet), 9), dtype="<u4")
    records[:, 0], records[:, 1:5] = 1, cells
    return sha(b"fullmag.fem_native_indexed_geometry.v1\0" +
               np.array([nv, len(tet)], dtype="<u8").tobytes() +
               x[vertices].astype("<f8").tobytes() + records.tobytes())


def coefficient_map(grid, order):
    """Reconstruct MFEM's first-seen ordering, authenticated by both stage digests."""
    x, tet, nt, edges = grid
    nv = len(x) - len(edges)
    fingerprint = None
    to_ref, inverse, native_edges, edge_order = native_numbering(grid)
    if order == 2:
        pairs = np.sort(inverse[tet[:, ref.ij]].reshape(-1, 2), axis=1)
        canonical, first = np.unique(pairs, axis=0, return_index=True)
        check(np.array_equal(canonical, native_edges), "incomplete edge set")
        permutation = np.argsort(first)
        fingerprint = sha(native_edges[permutation].astype("<u4").tobytes())
        to_ref = np.r_[to_ref, nv + edge_order[permutation]]
    active_ref = np.unique(tet[:nt, :4 if order == 1 else 10])
    mask = np.isin(to_ref, active_ref)
    # Native RF compaction enumerates active global coefficients in increasing order.
    return mask, to_ref[mask], fingerprint


def native_snapshot(stage, final, fingerprint, indexed_geometry, mask, step):
    """Verify native provenance and raw coefficient order before any permutation."""
    n = len(mask)
    m = real(final["values"], (n, 3), "m_final")
    receipt = read(stage / "representation/fem_final_m_snapshot_receipt.v1.json")
    node_map = read(stage / "representation/fem_final_node_map.v1.json")
    fields(final, "snapshot", step=step, observable="m", unit="1",
           native_state_snapshot=receipt, native_node_map=node_map)
    fields(receipt["representation"], "representation", state_space="local_node_aos",
           local_node_count=n, true_node_count=n, invalid_space_assertion_count=0)
    # In these serial nonperiodic examples all three local index tables are identities.
    schema = "fullmag.fem_local_node_index_map.v1"
    identity = list(range(n))
    fields(node_map, "node map", schema_version=schema, local_node_count=n,
           mfem_local_dof_count=n, mfem_true_dof_count=n, core_periodic_class_count=n,
           core_periodic_map_revision=0, canonical_node_to_mfem_local_dof=identity,
           local_node_to_core_class=identity, core_class_representatives=identity)
    packed = n.to_bytes(8, "little")
    map_hash = sha(schema.encode() + b"\0" + packed * 4 + bytes(8) +
                   (packed + np.arange(n, dtype="<u4").tobytes()) * 3)
    fields(receipt, "receipt", schema_version="fullmag.fem_local_node_snapshot_receipt.v1",
           snapshot_step=step, native_node_map_sha256=map_hash,
           native_indexed_geometry_sha256=indexed_geometry, values_sha256=sha(m.tobytes()))
    if fingerprint is None:
        semantics = final["layout"]["field_semantics"]
        fields(semantics, "P1", active_node_mask=mask.tolist())
        fields(semantics["descriptor"], "P1 descriptor", quantity_id="m",
               topology_id=final["layout"]["topology_fingerprint"])
    check(np.all(m[~mask] == 0.), "nonzero air magnetization")
    check(np.max(np.abs(norm(m[mask], axis=1) - 1.)) <= 2e-12, "nonunit native m")
    return m


def check_stage(metadata, state, grid, case, order, mask, fingerprint, rf):
    x, tet, _, edges = grid
    nv = len(x) - len(edges)
    plan = metadata["execution_plan"]["backend_plan"]
    kind = "fem_frequency_response" if rf else "fem"
    fields(metadata, kind, status="completed")
    fields(plan, kind, kind=kind, fe_order=order, precision="double",
           domain_mesh_mode="shared_domain_mesh_with_air", enable_exchange=True,
           enable_demag=True, demag_realization="poisson_dirichlet", exchange_bc="neumann")
    fields(plan["demag_solver_policy"], "demag solver", rtol=1e-12)
    fields(plan["material"], "material", saturation_magnetisation=ref.Ms,
           exchange_stiffness=ref.A, damping=ref.alpha)
    fields(plan["air_box_config"], "outer", boundary_marker=10, bc_kind="dirichlet")
    h = real(plan["external_field"], (3,), "external H")
    check(np.allclose(h * ref.mu, ref.B0(case), atol=0., rtol=2e-14), "external B")
    indexed_geometry = topology(plan["mesh"], grid)
    mesh_id = metadata["mesh"]["topology_fingerprint"]
    check(re.fullmatch(r"sha256:[0-9a-f]{64}", mesh_id), "topology digest")
    fields(metadata["mesh"], "mesh summary", node_count=nv, element_count=len(tet),
           boundary_face_count=len(plan["mesh"]["boundary_markers"]))
    fields(state, kind, observable="m", unit="1")
    layout = state["layout"]
    fields(layout, "layout", backend=kind, fe_order=order, topology_fingerprint=mesh_id,
           n_nodes=len(mask), n_elements=len(tet))
    if order == 2:
        fields(layout["p2_magnetization"], "Bernstein",
               schema_version="fullmag.fem.bernstein-magnetization.v1",
               basis="bernstein", order=2, ordering="vertices_then_mfem_edges",
               vertex_count=nv, edge_count=len(edges), active_node_mask=mask.tolist(),
               map_sha256=fingerprint)
    else:
        check("p2_magnetization" not in layout, "unexpected P2 layout")
    if rf:
        fields(plan, "RF", requested_device="cpu", spin_wave_bc="free",
               magnetostatic_bc="open", damping_policy="include")
        fields(plan["operator"], "operator", kind="linearized_llg", include_demag=True)
        fields(plan["equilibrium"], "equilibrium", kind="provided")
        fields(plan["frequencies_hz"], "frequency", values_hz=[ref.freq])
        fields(plan["excitation"], "drive", phase_rad=0.)
        drive = real(plan["excitation"]["field_au_per_m"], (3,), "drive")
        check(np.allclose(ref.mu * drive, [0., 0., 1e-3], atol=0., rtol=2e-14), "drive B")
        check(math.isclose(plan["gyromagnetic_ratio"], ref.gamma * ref.mu,
                           rel_tol=2e-14), "RF gyromagnetic ratio")
        fields(metadata["execution_provenance"], "RF engine",
               execution_engine="native_fem.frequency_domain.production_cpu")
    else:
        fields(metadata["execution_provenance"], "relax engine", execution_engine="fem_cpu_native")
        fields(plan["relaxation"], "relax", algorithm="projected_gradient_bb")
        fields(plan["relaxation"]["stop"], "relax stop", torque_tolerance_apm=TORQUE)
    return plan, indexed_geometry


def read_coefficients(root, path, count, tangent):
    components = ["tangent_e1", "tangent_e2"] if tangent else ["x", "y", "z"]
    shape = [count, len(components), 2]
    base = root / path
    fields(read(base / ".zarray"), path, zarr_format=2, shape=shape, chunks=shape,
           dtype="<f8", order="C", compressor=None, filters=None, dimension_separator=".")
    fields(read(base / ".zattrs"), path, axes=["spatial_sample", "component", "complex"],
           component_order=components, complex_order=["real", "imag"], unit="1",
           component_basis="local_tangent_frame" if tangent else "global_xyz")
    blob = (base / "0.0.0").read_bytes()
    check(len(blob) == 8 * math.prod(shape), "truncated or extra RF data")
    values = np.frombuffer(blob, dtype="<c16").reshape(shape[:2])
    check(np.isfinite(values).all(), "nonfinite RF block")
    return values


def response(root, point, m):
    """JSON m_complex is tangent even when field_payload_path points at XYZ."""
    n = len(m)
    fields(point, "point", schema_version="frequency_response_point.v1", frequency_index=0,
           frequency_hz=ref.freq, storage_format="zarr", component_basis="global_xyz",
           zarr_shape=[n, 3, 2], zarr_dtype="<f8", zarr_array_path=ARRAY,
           zarr_chunk_path=ARRAY + "/0.0.0", field_payload_path=ARRAY + "/0.0.0",
           tangent_field_payload_path=TANGENT + "/0.0.0")
    z = read_coefficients(root, ARRAY, n, False)
    y = read_coefficients(root, TANGENT, n, True)
    pairs = real(point["m_complex"], (2 * n, 2), "m_complex")
    check(np.array_equal(pairs.view("<c16").reshape(n, 2), y), "tangent JSON vs Zarr")
    # Match the production frame only for checking the two encodings.
    unit = m / norm(m, axis=1)[:, None]
    axis = np.where(np.abs(unit[:, 2:3]) < .9, [0., 0., 1.], [0., 1., 0.])
    first = np.cross(axis, unit)
    first /= norm(first, axis=1)[:, None]
    second = np.cross(unit, first)
    reconstructed = y[:, :1] * first + y[:, 1:] * second
    check(0 < norm(z) < math.inf and norm(z - reconstructed) <= 2e-12 * norm(z),
          "RF tangent and XYZ disagree")
    return z


def moment_residual(metric):
    fields(metric, "moment residual", schema_version="fullmag.fem.frequency_response_moment_residual.v1",
           frequency_index=0, frequency_hz=ref.freq, accepted=True)
    check(metric["weight_source"] in ("control_moments_am2", "uniform_ms_times_volume"),
          "unidentified moment weights")
    count = metric["dynamic_poisson_apply_count"]
    demag_count = metric["dynamic_demag_apply_count"]
    check(type(count) is int and count > 0 and type(demag_count) is int and demag_count == count,
          "unverified Poisson application count")
    rhs = number(metric["rhs_w_norm"], "weighted rhs")
    res = number(metric["residual_w_norm"], "weighted residual")
    rel = number(metric["relative_residual_w_norm"], "relative weighted residual")
    check(rhs > 0 and res >= 0 and 0 <= rel <= RESIDUAL_REL
          and math.isclose(res / rhs, rel, rel_tol=2e-13), "inconsistent or excessive moment residual")
    return dict(moment_residual=rel, rhs_w_norm=rhs, dynamic_poisson_applies=count)


def verify_residual_gap(solver, true, rtol):
    """Retain the reported gap and distinguish roundoff from an inaccurate solve."""
    tracked = number(solver["last_tracked_relative_residual_l2_norm"], "tracked residual")
    check(0 <= tracked and 0 <= true <= rtol, "invalid estimated or true residual")
    gap = abs(true - tracked) / max(true, tracked, 1e-300)
    reported = number(solver["residual_consistency_relative_gap"], "reported gap")
    check(math.isclose(gap, reported, rel_tol=1e-12, abs_tol=8 * np.finfo(float).eps),
          "incorrect tracked/recomputed residual gap")
    status = "ok" if gap <= 0.1 else "degraded"
    fields(solver, "residual comparison", residual_consistency_status=status,
           residual_consistency_relative_gap_threshold=0.1)
    # Both estimates must independently be within the roundoff floor and
    # well below the requested relative tolerance. Never waive the b-Ax gate.
    if status == "degraded":
        check(max(true, tracked) <= min(64 * np.finfo(float).eps, 0.1 * rtol),
              "tracked residual disagrees above the roundoff floor")


def residual(solver, point):
    """Single frequency. production_cpu_driven_response.cpp recomputes b - A*x."""
    fields(solver, "solver", status="ready", stop_reason="converged",
           schema_version="frequency_domain_response_diagnostics.v1",
           resolved_execution_lane="production_cpu", validation_fallback_used=False,
           resolved_solver_method="production_cpu_host_gmres", krylov_solver="gmres",
           phasor_convention="exp_i_omega_t")
    fields(solver, "effective Poisson policy", demag_solver_relative_tolerance=1e-12)
    check(sorted(solver["operator_terms_included"]) == ["demag", "exchange", "zeeman"],
          "wrong RF operator terms")
    fields(point, "point", residual_source="matrix_free_gmres",
           resolved_solver_method=solver["resolved_solver_method"])
    rhs = number(solver["rhs_l2_norm"], "rhs norm")
    absolute = number(solver["residual_l2_norm"], "residual norm")
    check(rhs > 0 and absolute >= 0, "invalid native residual norms")
    true = number(solver["last_recomputed_relative_residual_l2_norm"], "true residual")
    rtol = number(solver["solver_relative_tolerance"], "native tolerance")
    check(0 < rtol <= RESIDUAL_REL and 0 <= true <= rtol, "native true residual exceeds tolerance")
    verify_residual_gap(solver, true, rtol)
    for value in (absolute / rhs, solver["relative_residual_l2_norm"],
                  point["relative_residual_l2_norm"]):
        value = number(value, "relative residual")
        check(0 <= value <= RESIDUAL_REL and math.isclose(value, true, rel_tol=2e-13),
              "inconsistent recomputed residual")
    check(math.isclose(point["residual_l2_norm"], absolute, rel_tol=2e-13),
          "point residual norm")
    return true


def rf_volumes(record, mesh_id, order, fingerprint, mask, perm, weights, volume):
    """Check every assembly row before reducing to the magnetic volume."""
    indices = np.flatnonzero(mask)
    fields(record, "RF volumes", schema_version="fullmag.fem.frequency_response_magnetic_volumes.v1",
           topology_fingerprint=mesh_id, magnetization_order=order,
           coefficient_map_sha256=fingerprint, magnetic_node_indices=indices.tolist())
    check(all(type(i) is int for i in record["magnetic_node_indices"]), "RF magnetic indices")
    native = real(record["volumes_m3"], (len(indices),), "RF weights")[perm]
    check(np.all(native > 0.), "nonpositive RF weight")
    relative = np.abs(native - weights) / weights
    worst = int(np.argmax(relative))
    error = float(relative[worst])
    check(error <= VOLUME_REL, f"RF weight error at MFEM {indices[perm[worst]]} = {error:.9g}")
    total = math.fsum(native)
    err = abs(total - volume) / volume
    check(err <= VOLUME_REL, f"relative RF volume error = {err:.9g}")
    return dict(native_rf_volume_m3=total, rf_volume_relative=float(err),
                max_rf_weight_relative=error)


def relax_volume(plan, terminal, m, weights, volume):
    """Independent total from one static observation, valid for constant Ms and B."""
    material = plan["material"]
    fields(material, "uniform material", saturation_magnetisation=ref.Ms)
    check(material.get("ms_field") is None and plan.get("ms_element_field") is None
          and not plan.get("region_materials") and not plan.get("field_drives")
          and not plan.get("has_oersted_cylinder") and not plan.get("antenna_zeeman_masks")
          and not plan.get("mask_field_term_bases"), "nonuniform material or field")
    fields(terminal, "terminal", e_drive=0.)
    mean = real([terminal[k] for k in ("mx", "my", "mz")], (3,), "native mean m")
    field = ref.mu * real(plan["external_field"], (3,), "H_ext")
    projection = float(field @ mean)
    check(projection > 0.5 * norm(field), "ill-conditioned Zeeman volume")
    # Both terminal quantities use Ms_i * V_i in step_metrics and zeeman_energy.
    # This identity cannot certify individual relaxation weights.
    energy = number(terminal["e_ext"], "E_Z")
    total = -energy / (ref.Ms * projection)
    err = abs(total - volume) / volume
    check(err <= VOLUME_REL, f"relative relaxation volume error = {err:.9g}")
    mean_error = float(norm(mean - (weights @ m) / math.fsum(weights)))
    check(mean_error <= 1e-12, f"static mean magnetization error = {mean_error:.9g}")
    return dict(native_relax_volume_m3=total, relax_volume_relative=float(err),
                relax_mean_m_absolute=mean_error)


def reference_residuals_at_native_z(operator, m, h, volumes, z):
    """Test the stored Cartesian wave directly, without GMRES or the reference solution."""
    effective = ref.field(operator, m, h)
    perturbation = -(operator @ z.ravel()).reshape(m.shape)
    rhs = -ref.gamma * np.cross(m, [0., 0., 1e-3])
    residual = (rhs - 1j * ref.w * (z - ref.alpha * np.cross(m, z))
                - ref.gamma * (np.cross(z, effective) + np.cross(m, perturbation)))
    # The equation is tangent to the sphere. The stored equilibrium is unit length.
    residual -= m * np.sum(m * residual, axis=1, keepdims=True)

    def relative(r, b, label):
        denominator = norm(b)
        check(0 < denominator < math.inf, f"invalid independent {label} drive")
        value = float(norm(r) / denominator)
        check(value <= RESIDUAL_REL, f"independent {label} residual at native z = {value:.9g}")
        return value

    weights = np.sqrt(ref.Ms * volumes)[:, None]
    return (relative(residual, rhs, "L2"),
            relative(weights * residual, weights * rhs, "moment"))


def verify_stage_provenance(run, static, rf):
    digest = run["source"]["sha256"]
    check(isinstance(digest, str) and re.fullmatch(r"[a-f0-9]{64}", digest), "source digest")
    check(isinstance(run["run_id"], str) and run["run_id"], "producer run id")
    for metadata, active, kind in ((static, "relax", "flat_relax"), (rf, "rf", "flat_frequency_response")):
        fields(metadata, active, source_hash=digest)
        fields(metadata["problem_meta"], active, source_hash=digest)
        fields(metadata["problem_meta"]["runtime_metadata"], active,
               active_stage_id=active, producer_run_id=run["run_id"], producer_stage_kind=kind)
    fields(rf["problem_meta"]["runtime_metadata"], "RF intent",
           frequency_response_equilibrium_request="relaxed_initial_state")
    fields(rf, "RF", build_identity=static["build_identity"])


def verify_poisson_count(solver, diagnostics, count):
    # This one-point CPU lane uses the real matrix-free demag callback once
    # per stiffness action. There is no assumption about GMRES iteration cost.
    for record in (solver, diagnostics):
        fields(record, "Poisson count", demag_tangent_operator_source="matrix_free_demag_tangent_provider",
               completed_frequency_point_count=1, complex_stiffness_apply_count=0, stiffness_apply_count=count)
        check(type(record["stiffness_apply_count"]) is int, "invalid stiffness action count")


def topology_v3(mesh):
    # Only the nonperiodic, all-Tet4, all-Tri3 topology checked by topology().
    def pack(rows, dtype):
        return len(rows).to_bytes(8, "little") + np.asarray(rows, dtype=dtype).tobytes()

    def connectivity(block, roles=False):
        kinds = pack([1] * len(block["types"]), "u1")
        if roles:
            kinds += pack([{"exterior": 1, "material_interface": 2}[r] for r in block["roles"]], "u1")
        return (kinds + pack(block["offsets"], "<u4") + pack(block["nodes"], "<u4")
                + pack(block["global_ordinals"], "<u8"))

    linear = hashlib.sha256(
        b"fullmag:fem-mesh-topology-fingerprint:v3" + pack(mesh["nodes"], "<f8")
        + connectivity(mesh["cells"]) + bytes(8) + pack(mesh["element_markers"], "<u4")
        + connectivity(mesh["facets"], True) + pack(mesh["boundary_markers"], "<u4")
        + bytes(16)).digest()
    q2 = mesh["quadratic_geometry"]
    return sha(b"fullmag.quadratic_geometry.v1\0" + linear + pack(q2["edges"], "<u4")
               + np.asarray(q2["points_m"], dtype="<f8").tobytes())


def static_digest(plan, state_sha256, mask, fingerprint):
    # The static identity in frequency_response/accepted_input.rs does not bind the drive.
    magnetic_ids = hashlib.sha256(np.flatnonzero(mask).astype("<u8").tobytes()).hexdigest()
    keys = ("factor", "grading", "boundary_marker", "bc_kind", "shape", "factor_source", "boundary_marker_source")
    check(set(plan["air_box_config"]) == set(keys), "unsupported air box descriptor")
    air_box = {key: plan["air_box_config"][key] for key in keys}
    payload = ["fullmag.fem.cpu.pg_bb.mapped_uniform.v1", topology_v3(plan["mesh"]),
               state_sha256.removeprefix("sha256:"), magnetic_ids,
               plan["fe_order"], fingerprint, plan["hmax"], plan["material"]["saturation_magnetisation"],
               plan["material"]["exchange_stiffness"], plan["external_field"], plan["demag_realization"],
               air_box, plan["exchange_bc"]]
    # For these fixtures serde_json writes exponents such as e-9, Python e-09.
    packed = json.dumps(payload, separators=(",", ":"), allow_nan=False)
    return sha(re.sub(r"(?<=\d)e-0(\d)\b", r"e-\1", packed).encode())


def verify_handoff(preflight, plan):
    proof = preflight["mapped_equilibrium"]
    fingerprint = plan["mapped_uniform_handoff_sha256"]
    check(re.fullmatch(r"sha256:[0-9a-f]{64}", fingerprint), "equilibrium binding")
    fields(plan, "RF", demag_realization="poisson_dirichlet")
    fields(proof, "equilibrium", handoff_sha256=fingerprint, demag_realization=plan["demag_realization"])
    measured = number(proof["max_torque_apm"], "fresh torque")
    poisson = number(proof["poisson_upper_apm"], "Poisson torque bound")
    delta = number(proof["exchange_discrepancy_apm"], "exchange discrepancy")
    bound = number(proof["upper_apm"], "stationarity bound")
    check(0 <= measured <= poisson <= bound <= TORQUE and delta >= 0
          and math.isclose(poisson + delta, bound, rel_tol=2e-15), "unqualified RF equilibrium")
    return bound


def validate_native(path, case, order):
    """Return scalar evidence or raise on any missing or inconsistent observation."""
    check(__debug__, "run without -O so reference assertions are enabled")
    check(case in ("ball", "shell", "refined") and type(order) is int and order in (1, 2), "case/order")
    bundle = Path(path)
    run = read(bundle / "fullmag-run.json")
    fields(run, "run", schema="fullmag.run_manifest.v1", status="completed", exit_code=0)
    check([s["id"] for s in run["stages"]] == ["stage_00_flat_relax", "final"],
          "expected exactly relaxation then RF")
    stage = bundle / "stages/stage_00_flat_relax"
    root = bundle / "artifacts"
    grid = ref.grid(case)
    x, tet, nt, edges = grid
    mask, native_ids, fingerprint = coefficient_map(grid, order)
    static = read(stage / "metadata.json")
    final = read(stage / "m_final.json")
    relax, indexed = check_stage(static, final, grid, case, order, mask, fingerprint, False)
    done = static["completion"]
    fields(done, "relax completion", status="completed", converged=True, reason="torque",
           metric="max_torque_apm", threshold=TORQUE)
    terminal = read(stage / "solver/terminal_observation.v1.json")
    steps = run["stages"][0]["steps"]
    check(type(steps) is int and steps > 0, "relaxation must move the tilted magnetization")
    fields(terminal, "terminal", kind="physical_observation", step=run["stages"][0]["steps"],
           demag_potential_order=2, demag_potential_true_dof_count=len(x))
    torque = number(terminal["max_torque_Apm"], "torque")
    check(0 <= torque <= TORQUE and math.isclose(done["metric_value"], torque, rel_tol=1e-12),
          "terminal torque or completion threshold")
    energy = number(terminal["e_demag"], "E_demag")
    check(energy > 0 and math.isclose(terminal["demag_variational_energy_joules"],
                                      energy, rel_tol=DEMAG_REL), "native demag energy balance")
    m_full = native_snapshot(stage, final, fingerprint, indexed, mask, terminal["step"])

    rf = read(root / "metadata.json")
    verify_stage_provenance(run, static, rf)
    initial = read(root / "m_initial.json")
    plan, _ = check_stage(rf, initial, grid, case, order, mask, fingerprint, True)
    mesh_id = static["mesh"]["topology_fingerprint"]
    fields(rf["mesh"], "RF mesh", topology_fingerprint=mesh_id,
           mesh_generation_id=static["mesh"]["mesh_generation_id"])
    for copy in (plan["equilibrium_magnetization"], initial["values"]):
        actual = real(copy, m_full.shape, "RF equilibrium")
        check(actual.tobytes() == m_full.tobytes(), "RF changed the native equilibrium")
    pre = read(root / "response/diagnostics/input_preflight.v1.json")
    fields(plan, "RF static inputs", air_box_config=relax["air_box_config"],
           hmax=relax["hmax"], external_field=relax["external_field"])
    handoff_bound = verify_handoff(pre, plan)
    state_digest = sha(m_full.tobytes())
    check(plan["mapped_uniform_handoff_sha256"] == static_digest(plan, state_digest, mask, fingerprint),
          "RF handoff digest does not bind the measured static state and inputs")
    fields(pre, "RF preflight", schema_version="frequency_response_input_preflight.v1",
           status="ok", magnetization_order=order, magnetostatic_bc="Open",
           magnetization_basis="bernstein" if order == 2 else "lagrange",
           spin_wave_bc_kind="Free", coefficient_map_sha256=fingerprint,
           geometry_node_count=len(x) - len(edges), full_node_count=len(mask),
           equilibrium_vector_count=len(mask), magnetic_node_count=len(native_ids),
           expected_magnetic_node_count=len(native_ids), airbox_or_zero_m_node_count=len(mask) - len(native_ids),
           expected_magnetic_nodes_missing_from_dynamic_slice_count=0,
           unexpected_dynamic_magnetic_node_count=0)
    manifest = read(root / "frequency_domain/manifest.v1.json")
    fields(manifest, "manifest",
           stage_kind="frequency_response", study_product="driven_response",
           status="ready", complete=True)
    point = read(root / "response/frequency_points/frequency_0000.json")
    solver = read(root / "response/diagnostics/solver.v1.json")
    true = residual(solver, point)
    weighted = moment_residual(point["moment_residual"])
    fields(manifest["diagnostics"], "manifest diagnostics", input_preflight=pre)
    verify_poisson_count(solver, manifest["diagnostics"], weighted["dynamic_poisson_applies"])
    iterations = solver["total_iteration_count"]
    check(type(iterations) is int and 0 < iterations <= 512, "invalid GMRES iteration count")
    m = m_full[mask]
    z = response(root, point, m)

    # Reorder active coefficients, never interpolate, normalize, refit or rotate.
    data = ref.integrate(case, order, 13, custom=grid)
    v, ids, operator = data[:3]
    perm = np.argsort(native_ids)
    check(np.array_equal(native_ids[perm], ids), "active coefficient permutation")
    m, z = m[perm], z[perm]
    h = ref.B0(case)
    volume = ref.volume_by_faces(x, tet, nt)
    check(volume > 0 and abs(v.sum() / volume - 1) <= VOLUME_REL, "oracle volume")
    volumes = read(root / "response/diagnostics/magnetic_volumes.v1.json")
    rf_check = rf_volumes(volumes, mesh_id, order, fingerprint, mask, perm, v, volume)
    fields(final["native_state_snapshot"]["representation"], "relaxation", ms_location="scalar")
    relax_check = relax_volume(relax, terminal, m, v, volume)
    ref_torque = float(np.max(norm(np.cross(m, ref.field(operator, m, h)), axis=1)) / ref.mu)
    check(ref_torque <= TORQUE, f"independent torque at native m = {ref_torque:.9g} A/m")
    expected = ref.energy(data, m)
    err_energy = abs(energy / expected - 1)
    check(err_energy <= DEMAG_REL, f"relative demag error = {err_energy:.9g}")
    drive_sq = np.sum(v * np.sum(np.cross(m, [0., 0., 1e-3])**2, axis=1))
    check(math.isclose(weighted["rhs_w_norm"], ref.gamma * math.sqrt(ref.Ms * drive_sq), rel_tol=1e-10),
          "RF moment norm disagrees with independently integrated drive")
    native_l2, native_w = reference_residuals_at_native_z(operator, m, h, v, z)
    target, diag = ref.RF(operator, m, h, v, False)
    err_z = float(norm(z - target) / norm(target))
    check(err_z <= RESPONSE_REL, f"relative complex response error = {err_z:.9g}")
    return dict(case=case, order=order, geometry_order=2, topology_fingerprint=mesh_id,
                p2_map_sha256=fingerprint, active_dofs=len(ids), phi_dofs=len(x),
                m_sha256=state_digest, torque_A_m=torque,
                handoff_upper_A_m=handoff_bound, reference_torque_at_native_m_A_m=ref_torque, demag_J=energy,
                reference_demag_at_native_m_J=expected, demag_relative=err_energy,
                complex_relative=err_z, true_residual=true,
                residual_consistency_status=solver["residual_consistency_status"],
                tracked_residual=solver["last_tracked_relative_residual_l2_norm"],
                residual_gap=solver["residual_consistency_relative_gap"],
                reference_residual=diag["true_residual"], reference_volume_m3=float(volume),
                reference_residual_at_native_z=native_l2, reference_moment_residual_at_native_z=native_w,
                requested_solver_preconditioner=plan["solver_policy"].get("preconditioner", "auto"),
                iterations=iterations, **weighted, **rf_check, **relax_check)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("path", type=Path)
    parser.add_argument("--case", required=True, choices=["ball", "shell", "refined"])
    parser.add_argument("--order", type=int, required=True, choices=[1, 2])
    args = parser.parse_args()
    try:
        result = validate_native(args.path, args.case, args.order)
    except (OSError, KeyError, TypeError, ValueError, AssertionError, ArithmeticError) as error:
        print(f"Native Q2 validation failed: {error}", file=sys.stderr)
        sys.exit(1)
    print(json.dumps(result, allow_nan=False, sort_keys=True))
