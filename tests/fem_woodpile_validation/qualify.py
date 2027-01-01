"""Bounded mesh-only experiments for docs/physics/woodpile-geometry.md.

Run inside the selected managed backend, with an explicit report destination.
Each trial runs in a fresh process. Timings include Python preparation. Solver
physics and device qualification are separate gates, never inferred here.
"""

from __future__ import annotations

import argparse
from dataclasses import dataclass, replace
import faulthandler
import hashlib
import json
import math
import multiprocessing
import os
from pathlib import Path
import resource
import sys
import time

import numpy as np

from fullmag.meshing._woodpile import WoodpileSpec, normal_profile

NM = 1e-9
CENTER = "L0:R1/L1:R1"
CORNER = "L0:R0/L1:R0"


@dataclass(frozen=True)
class Case:
    spec: WoodpileSpec
    hmax: float
    local: float | None = None
    targets: tuple[str, ...] = ()
    exclude: tuple[str, ...] = ()
    stale: bool = False
    radius: float = 20 * NM
    algorithm_3d: int = 1

    def active(self):
        hits = set()
        if "crossing" in self.targets:
            hits.add(CENTER)
        if "layers" in self.targets:
            hits.update(hit.id for hit in self.spec.crossings())
        if "caps" in self.targets:
            hits.update(f"{rod.id}/{sign}" for rod in self.spec.rods() for sign in (-1, 1))
        return hits.difference(self.exclude)


def _cases():
    coupon = WoodpileSpec()
    result = {}
    for p in (2, 0.5, 1, 4):
        spec = replace(coupon, axis_spacing=(20 - p) * NM)
        prefix = "" if p == 2 else f"F{p}-"
        # A has no local field, but must sample the same ramp as its B/C trials.
        radius = (10 if prefix else 20) * NM
        result[prefix + "A"] = Case(spec, 5 * NM, radius=radius)
        for key, local in (("B", 2), ("C1", 1), ("C0.5", .5)):
            result[prefix + key] = Case(spec, 5 * NM, local * NM, ("crossing",), radius=radius)
            if prefix in ("F0.5-", "F1-") and key == "C0.5":
                result[prefix + key] = replace(result[prefix + key], algorithm_3d=10)
            if not prefix:
                result["Compact-" + key] = replace(result[key], radius=10 * NM)
    result["D9"] = Case(coupon, 5 * NM, 2 * NM, ("layers",))
    result["D8"] = replace(result["D9"], exclude=(CORNER,))
    for count, length in ((16, 1.6e-6), (17, 1.7e-6)):
        spec = replace(coupon, rods_per_layer=count, length=length)
        result[f"D{count**2}"] = Case(spec, 8 * NM, 3 * NM, ("layers",), radius=12 * NM, algorithm_3d=10)
    result["E"] = Case(coupon, 2 * NM)
    for name, distance in (("F-gap", 22), ("F-tangent", 20)):
        result[name] = replace(result["B"], spec=replace(coupon, axis_spacing=distance * NM), stale=True)
    result["F-gap-mesh"] = Case(replace(coupon, axis_spacing=22 * NM), 5 * NM)
    shell = WoodpileSpec(
        layers=2, rods_per_layer=1, length=4.31e-6, radius=125 * NM, half_height=350 * NM,
        pitch=1e-6, axis_spacing=math.sqrt(2) * 1e-6 / 4, shell_thickness=30 * NM,
    )
    result["R1"] = Case(shell, 30 * NM, 10 * NM, ("layers",), radius=215 * NM)
    stack = replace(shell, layers=8, rods_per_layer=3, stagger=.5e-6)
    result["R2-base"] = Case(stack, 60 * NM, radius=215 * NM, algorithm_3d=10)
    result["R2-global"] = replace(result["R2-base"], hmax=30 * NM)
    for key, targets in (("joints", ("layers",)), ("caps", ("caps",)), ("both", ("layers", "caps"))):
        result["R2-" + key] = replace(result["R2-base"], local=30 * NM, targets=targets)
    return result


CASES = _cases()


def coupon_study(case, *, device="cpu", magnetization=None):
    """Share geometry, material, Airbox and owner aliases across mesh and solver gates."""
    import fullmag as fm

    fm.reset()
    study = fm.study("woodpile-qualification")
    study.engine("fem")
    study.device(device, precision="double")
    study.mode("strict")
    shell = bool(case.spec.shell_thickness)
    width = max(600 * NM, 1.5 * case.spec.length)
    study.universe(mode="manual", size=(width, width, 5e-6 if shell else 200 * NM))
    study.universe.mesh(maximum_element_size=(300 if shell else 30) * NM)
    body = study.geometry(fm.Woodpile(**case.spec.to_dict()), name="sample")
    body.Ms = 800e3
    body.Aex = 13e-12
    body.alpha = .02
    body.m = magnetization if magnetization is not None else fm.init.UniformMagnetization((1., 0., 0.))
    body.mesh(maximum_element_size=case.hmax, algorithm_3d=case.algorithm_3d)
    for kind in case.targets:
        if kind == "caps":
            target = {"kind": "caps", "radius": case.spec.half_height}
        else:
            target = {"kind": kind, "state": "overlap", "radius": case.radius}
            if shell and kind == "layers":
                target["inner_state"] = "overlap"
            if kind == "crossing":
                target["hit_id"] = CENTER
        study.objects.mesh.by_id("sample").local_rule(
            id="caps" if kind == "caps" else "joints", name=kind, hmax=case.local,
            target=target, transition=(100 if shell else 10) * NM,
            exclude=case.exclude if kind == "layers" else (),
        )
    study.exchange()
    return study


def author(case):
    """Lower the mesh-only coupon without running the placeholder stage."""
    from fullmag.meshing.remesh_cli import _geometry_from_ir

    study = coupon_study(case)
    study.stages.add_relax(stage_id="relax", algorithm="projected_gradient_bb", max_steps=1)
    ir = study.to_ir(include_geometry_assets=False)
    meta = ir["problem_meta"]["runtime_metadata"]
    return _geometry_from_ir(ir["geometry"]["entries"][0]), meta["mesh_workflow"], meta["study_universe"]


def _shell_targets(case):
    # R1 and R2 use the analytical Woodpile rules, distinct from Ni-28 CAD hits.
    for joint in case.spec.crossings():
        yield joint.id, (joint.center, case.radius)
    for rod in case.spec.rods():
        for sign in (-1, 1):
            center = list(rod.center)
            center[0 if rod.axis == "x" else 1] += sign * case.spec.straight_half_length
            yield f"{rod.id}/{sign}", (center, case.spec.half_height)


def _matches_shell_target(case, row, expected):
    target, params = row["resolved_target"], row["params"]
    center, radius = expected
    return (row.get("owner_object_id") == "sample" and target["kind"] == "ball"
            and len(target["center"]) == 3 and np.allclose(target["center"], center, rtol=1e-12, atol=1e-21)
            and math.isclose(target["radius"], radius)
            and (row["rule_id"] == "caps" or target["state"] == target["inner_state"] == "overlap")
            and math.isclose(params["SizeMin"], case.local) and math.isclose(params["SizeMax"], case.hmax)
            and math.isclose(params["Transition"], 100 * NM))


def field_coverage(case, rows):
    fields = [row for row in rows or [] if row.get("rule_id")]
    active = {f.get("hit_id") for f in fields if f["status"] == "applied"}
    excluded = {f.get("hit_id") for f in fields if f["status"] == "skipped" and f.get("reason") == "excluded"}
    expected = case.active()
    shell = dict(_shell_targets(case)) if case.spec.shell_thickness else {}
    measured = set()
    for row in fields:
        hit = row.get("hit_id")
        if (row.get("coverage") or {}).get("complete") is not True:
            continue
        if row.get("rule_id") != ("caps" if hit and hit.endswith(("/1", "/-1")) else "joints"):
            continue
        if hit in active and hit in shell and not _matches_shell_target(case, row, shell[hit]):
            continue
        sample = row.get("measurement") or {}
        if ((hit in excluded and sample.get("status") == "excluded") or
                (hit in active and sample.get("status") == "measured" and (sample.get("count") or 0) > 0)):
            measured.add(hit)
    complete = (rows is not None and active == expected and excluded == set(case.exclude)
                and measured == active | excluded and len(fields) == len(expected) + len(case.exclude))
    return dict(expected=len(expected) + len(case.exclude), applied=len(active),
                excluded=len(excluded), missing=sorted(expected - active),
                unverified=sorted((active | excluded) - measured),
                complete=complete, fields=fields)


def summarize_cells(nodes, cells):
    """Signed orientation and tetrahedral mean ratio, one for a regular tetrahedron."""
    result = {key: np.empty(len(cells)) for key in ("signed_volume_m3", "mean_ratio", "max_edge_m")}
    result["centers"] = np.empty((len(cells), 3))
    for start in range(0, len(cells), 65536):
        span = slice(start, start + 65536)
        xyz = nodes[cells[span]]
        volume = np.linalg.det(xyz[:, 1:] - xyz[:, :1]) / 6
        lengths2 = np.stack([
            np.sum((xyz[:, i] - xyz[:, j])**2, axis=1)
            for i in range(4) for j in range(i)
        ])
        result["centers"][span] = xyz.mean(axis=1)
        result["signed_volume_m3"][span] = volume
        result["max_edge_m"][span] = np.sqrt(lengths2.max(axis=0))
        result["mean_ratio"][span] = (
            12 * np.cbrt(3 * np.abs(volume))**2 / np.maximum(lengths2.sum(axis=0), np.finfo(float).tiny)
        )
    return result


def _stats(data, ids):
    edges = data["max_edge_m"][ids]
    return dict(count=int(edges.size),
                median_m=float(np.median(edges)) if edges.size else None,
                p95_m=float(np.percentile(edges, 95)) if edges.size else None,
                min_mean_ratio=float(data["mean_ratio"][ids].min()) if edges.size else None)


def _probe(start, end, nodes, cells, markers, tree):
    from fullmag.meshing._mesh_features import _merged_intervals, _segment_tet_intervals

    ids, low, high = _segment_tet_intervals(start, end, cells, nodes, markers, 1, tree)
    length = float(np.linalg.norm(end - start))
    spans = _merged_intervals(low, high, tolerance=1e-8)
    return dict(tetrahedra=len(ids), intervals_m=[[a * length, b * length] for a, b in spans],
                maximum_chord_m=float((high - low).max() * length) if len(ids) else None)


def profile_lines(spec):
    """Exposed straight-wall normals and axial cap probes, both sides of each shell."""
    t = spec.shell_thickness
    for rod in spec.rods():
        along = np.array([1., 0., 0.]) if rod.axis == "x" else np.array([0., 1., 0.])
        across = np.array([-along[1], along[0], 0.])
        center = np.asarray(rod.center)
        for sign in (-1, 1):
            outer = center + along * sign * spec.length / 2
            normal = along * sign
            yield dict(name=f"{rod.id}/{sign}", start=outer + normal * t, end=outer - normal * 2 * t,
                       outer=outer, inner=outer - normal * t)
            tip_center = center + normal * spec.straight_half_length
            for theta in (-.7, .7):
                rho, z = normal_profile(spec, theta)
                inner_rho, inner_z = normal_profile(spec, theta, inner=True)
                direction = math.cos(theta) * normal + math.sin(theta) * across
                outer = tip_center + direction * rho + [0., 0., z]
                inner = tip_center + direction * inner_rho + [0., 0., inner_z]
                yield dict(name=f"{rod.id}/{sign}/arc/{theta}", start=2 * outer - inner,
                           end=2 * inner - outer, outer=outer, inner=inner)
        # Between the last crossing and the cap. The rod rays are not occluded here.
        for theta in (-1.0, 0., .7):
            rho, z = normal_profile(spec, theta)
            inner_rho, inner_z = normal_profile(spec, theta, inner=True)
            anchor = center + along * (spec.straight_half_length - 1.5 * spec.radius)
            outer = anchor + across * rho + [0., 0., z]
            inner = anchor + across * inner_rho + [0., 0., inner_z]
            yield dict(name=f"{rod.id}/wall/{theta}", start=2 * outer - inner, end=2 * inner - outer,
                       outer=outer, inner=inner)


def face_components(cells):
    """Face connectivity of one phase. Point contacts never join the two components."""
    from scipy.sparse import coo_matrix
    from scipy.sparse.csgraph import connected_components

    if not len(cells):
        return 0
    faces = cells[:, [[0, 1, 2], [0, 1, 3], [0, 2, 3], [1, 2, 3]]].reshape(-1, 3)
    faces.sort(axis=1)
    order = np.lexsort(faces.T)
    ordered = faces[order]
    equal = np.all(ordered[1:] == ordered[:-1], axis=1)
    if np.any(equal[1:] & equal[:-1]):
        raise ValueError("non-manifold tetrahedral face")
    rows = order[:-1][equal] // 4
    cols = order[1:][equal] // 4
    graph = coo_matrix((np.ones(len(rows), dtype=np.int8), (rows, cols)), shape=(len(cells), len(cells)))
    return int(connected_components(graph, directed=False, return_labels=False))


def _inner_crossing_radius(spec):
    """Invert the normal offset at the height halfway between the rod axes."""
    if spec.inner_state != "overlap":
        raise ValueError("the Ni crossing probe requires connected inner cores")
    lo, hi = 0., math.pi / 2
    for _ in range(60):
        theta = (lo + hi) / 2
        if normal_profile(spec, theta, inner=True)[1] < spec.axis_spacing / 2:
            lo = theta
        else:
            hi = theta
    return normal_profile(spec, (lo + hi) / 2, inner=True)[0]


def _cap_statistics(spec, spatial, data, markers):
    caps = {}
    for rod in spec.rods():
        axis = 0 if rod.axis == "x" else 1
        for sign in (-1, 1):
            center = np.array(rod.center)
            center[axis] += sign * spec.straight_half_length
            ids = np.asarray(spatial.query_ball_point(center, max(spec.radius, spec.half_height)), dtype=int)
            delta = data["centers"][ids] - center
            # Keep only the outward half-ellipsoid of this rod, even for tall caps.
            inside = ((delta[:, 0]**2 + delta[:, 1]**2) / spec.radius**2
                      + (delta[:, 2] / spec.half_height)**2 <= 1.)
            keep = inside & (sign * delta[:, axis] >= 0.) & (markers[ids] == 1)
            caps[f"{rod.id}/{sign}"] = _stats(data, ids[keep])
    return caps


def analyze(case, nodes, cells, markers):
    from scipy.spatial import cKDTree
    from fullmag.meshing._mesh_features import _AABBTree

    data = summarize_cells(nodes, cells)
    body = np.flatnonzero(markers == 1)
    if not len(body) or not np.any(markers == 0) or not np.isin(markers, [0, 1]).all():
        raise ValueError("qualification requires exactly one magnetic marker and air")
    centers = data["centers"]
    spatial = cKDTree(centers)
    body_cells = cells[body]
    wall_tree = _AABBTree(np.min(nodes[body_cells], axis=1), np.max(nodes[body_cells], axis=1))
    body_markers = np.ones(len(body), dtype=np.int32)

    def trace(start, end):
        return _probe(start, end, nodes, body_cells, body_markers, wall_tree)

    shell = bool(case.spec.shell_thickness)
    inner_radius = 200 * NM if shell else min(12 * NM, case.radius)
    # Survey the same physical volume across resolution levels and penetration
    # depths, including the air outside the diagonal contact corner.
    outer_radius = (315 if shell else 30) * NM
    transition_end = case.radius + (100 if shell else 10) * NM
    inner_width_half = _inner_crossing_radius(case.spec) if shell else 0.
    zones = {}
    for hit in case.spec.crossings():
        center = np.asarray(hit.center)
        ids = np.asarray(spatial.query_ball_point(center, outer_radius), dtype=int)
        delta = centers[ids] - center
        radial = np.linalg.norm(delta, axis=1)
        magnetic = markers[ids] == 1
        rim = ((np.abs(np.max(np.abs(delta[:, :2]), axis=1) - hit.width / 2) <= (35 if shell else 4) * NM)
               & (np.abs(delta[:, 2]) <= (45 if shell else 3) * NM))
        probes = [trace(center, center + np.array([x, y, 0.]) * case.spec.radius * 1.2)
                  for x, y in ((1, 1), (-1, 1), (-1, -1), (1, -1))]
        spans = [probe["intervals_m"] for probe in probes]
        # All four diagonals exit both strips at the same absolute coordinate.
        errors = [abs(parts[0][1] / math.sqrt(2) - hit.width / 2)
                  for parts in spans if len(parts) == 1]
        inner_errors = [abs(parts[0][0] / math.sqrt(2) - inner_width_half)
                        for parts in spans if len(parts) == 1]
        zones[hit.id] = dict(
            center_m=hit.center, analytical_area_m2=hit.area, state=hit.state,
            core=_stats(data, ids[magnetic & (radial <= inner_radius)]),
            rim=_stats(data, ids[magnetic & rim]),
            transition=_stats(data, ids[magnetic & (radial > case.radius) & (radial <= transition_end)]),
            air=_stats(data, ids[~magnetic]), diagonals=probes,
            contour_error_m=max(errors) if len(errors) == 4 else None,
            analytical_inner_radius_m=inner_width_half if shell else None,
            inner_contour_error_m=max(inner_errors) if shell and len(inner_errors) == 4 else None,
            membrane=bool(shell and any(parts and parts[0][0] <= 1e-12 for parts in spans)),
        )
        if inner_radius < 12 * NM:
            # Preserve the historical diagnostic separately from the disjoint masks.
            zones[hit.id]["survey_12nm"] = _stats(data, ids[magnetic & (radial <= 12 * NM)])

    wall = {}
    if shell:
        for line in profile_lines(case.spec):
            row = trace(line["start"], line["end"])
            spans = row["intervals_m"]
            thickness = spans[0][1] - spans[0][0] if len(spans) == 1 else None
            row["thickness_m"] = thickness
            row["outer_error_m"] = abs(spans[0][0] - case.spec.shell_thickness) if len(spans) == 1 else None
            row["inner_error_m"] = abs(spans[0][1] - 2 * case.spec.shell_thickness) if len(spans) == 1 else None
            wall[line["name"]] = row
    volumes = data["signed_volume_m3"]
    return dict(
        probe_windows_m=dict(core=inner_radius, transition=[case.radius, transition_end], survey=outer_radius),
        nodes=len(nodes), scalar_p1_dofs=len(nodes), magnetic_p1_nodes=len(np.unique(body_cells)),
        magnetic=_stats(data, body), air=_stats(data, np.flatnonzero(markers == 0)),
        magnetic_volume_m3=float(np.abs(volumes[body]).sum()),
        magnetic_components=face_components(body_cells),
        air_components=face_components(cells[markers == 0]),
        inverted_or_degenerate=int(np.count_nonzero(volumes <= 0)),
        unmeasured_hits=sum(not row["core"]["count"] for row in zones.values()),
        zones=zones, shell_profiles=wall, caps=_cap_statistics(case.spec, spatial, data, markers),
    )


def compare(baseline, candidate, *, changed=CENTER):
    """Compare two complete 3x3 trials with one newly refined crossing."""
    expected = {hit.id for hit in CASES["A"].spec.crossings()}
    if any(t.get("status") != "measured" or set(t.get("zones", {})) != expected
           for t in (baseline, candidate)):
        return {"pass": False, "reason": "two measured 3x3 trials required"}
    for key in ("geometry", "hmax_m", "probe_windows_m"):
        if not baseline.get(key) or baseline[key] != candidate.get(key):
            return {"pass": False, "reason": f"missing or incompatible {key}"}

    result = {"changed_hit": changed}
    for hit in sorted(expected):
        before, after = baseline["zones"][hit], candidate["zones"][hit]
        if before.get("center_m") is None or before["center_m"] != after.get("center_m"):
            return {"pass": False, "reason": f"{hit}: different or missing centre"}
        for area, prefix in (("core", ""), ("transition", "transition_")):
            for metric in ("median", "p95"):
                values = []
                for zone in (before, after):
                    sample = zone.get(area, {})
                    value = sample.get(metric + "_m")
                    if not sample.get("count") or value is None or not 0 < value < math.inf:
                        return {"pass": False, "reason": f"{hit}: missing {area} {metric}"}
                    values.append(value)
                result.setdefault(prefix + metric + "_ratios", {})[hit] = values[1] / values[0]
    ratios = result["median_ratios"]
    result["pass"] = (ratios[changed] <= .8 and
                      all(.85 <= r <= 1.15 for hit, r in ratios.items() if hit != changed))
    return result


def compare_pairs(trials):
    """Pair only trials in this invocation, regardless of execution order."""
    pairs = {}
    for name in trials:
        if name == "D9":
            baseline, changed = "D8", CORNER
        elif name == "B" or name.endswith("-B"):
            baseline, changed = name[:-1] + "A", CENTER
        else:
            continue
        if baseline in trials:
            pairs[f"{name}/{baseline}"] = compare(trials[baseline], trials[name], changed=changed)
    return pairs


def run_case(case):
    from fullmag.meshing.asset_pipeline import realize_fem_domain_mesh_asset_from_components_with_report
    from fullmag.meshing._size_field_plan import _build_field_stack
    from fullmag.model.discretization import FEM

    shape, workflow, universe = author(case)
    if case.stale:
        try:
            _build_field_stack([shape], default_hmax=case.hmax, per_geometry=workflow["per_geometry"])
        except ValueError as exc:
            if "topology changed" not in str(exc):
                raise
            return {"status": "expected_rejection", "reason": str(exc)}
        raise AssertionError("an overlap rule was silently reused after topology change")
    import gmsh

    started = time.monotonic()
    mesh, markers, report = realize_fem_domain_mesh_asset_from_components_with_report(
        [shape], FEM(order=1, maximum_element_size=case.hmax),
        study_universe=universe, mesh_workflow=workflow,
        geometry_object_ids={shape.geometry_name: "sample"},
    )
    build_seconds = time.monotonic() - started
    if not np.all(np.asarray(mesh.cell_types) == "tet4"):
        raise ValueError("the qualification probe requires linear tetrahedra")
    material = [row["marker"] for row in markers if row["geometry_name"] in (shape.geometry_name, "sample")]
    if len(material) != 1 or material[0] <= 0 or not np.isin(mesh.element_markers, [0, material[0]]).all():
        raise ValueError("ambiguous magnetic or air ownership")
    marker = (mesh.element_markers == material[0]).astype(np.int32)
    measurements = analyze(case, mesh.nodes, mesh.elements, marker)
    coverage = field_coverage(case, report.size_fields_realized)
    topology = hashlib.sha256()
    for array in (mesh.nodes, mesh.elements, mesh.element_markers):
        topology.update(np.ascontiguousarray(array).view(np.uint8))
    limits = mesh_violations(case, measurements, coverage)
    if report.degraded:
        limits.append("degraded mesh realization")
    return dict(status="measured" if not limits else "failed", violations=limits,
                gmsh_version=gmsh.__version__, build_seconds=build_seconds,
                topology_sha256=topology.hexdigest(), build_mode=report.build_mode,
                algorithm_3d_effective=report.algorithm_3d_effective,
                fallbacks=report.fallbacks_triggered, fields=coverage, **measurements)


def mesh_violations(case, measurements, coverage):
    limits = []
    if not coverage["complete"]:
        limits.append("field_report_incomplete")
    if measurements["inverted_or_degenerate"]:
        limits.append("invalid_tetrahedra")
    expected_bodies = len(case.spec.rods()) if case.spec.contact_state == "gap" else 1
    if measurements["magnetic_components"] != expected_bodies:
        limits.append("disconnected magnetic material or unintended bridge")
    if measurements["air_components"] != (2 if case.spec.shell_thickness else 1):
        limits.append("missing or partitioned nonmagnetic cavity")
    if measurements["unmeasured_hits"]:
        limits.append("missing_core_samples")
    shell = bool(case.spec.shell_thickness)
    expected_hits = {hit.id for hit in case.spec.crossings()}
    if set(measurements["zones"]) != expected_hits:
        limits.append("missing or unexpected crossing zones")
    for hit, row in measurements["zones"].items():
        if row["membrane"]:
            limits.append(f"{hit}: internal membrane")
        if row["state"] != case.spec.contact_state or len(row["diagonals"]) != 4:
            limits.append(f"{hit}: missing diagonals or stale topology")
        for area in ("core", "rim", "transition", "air"):
            if area == "rim" and row["state"] == "gap":
                continue  # There is no contact rim in the gap case.
            if not row.get(area, {}).get("count"):
                limits.append(f"{hit}: missing {area} samples")
        if row["state"] == "gap":
            if any(probe["intervals_m"] for probe in row["diagonals"]):
                limits.append(f"{hit}: material in air gap")
        else:
            tolerance = case.local if hit in case.active() else case.hmax
            for key in (("contour_error_m", "inner_contour_error_m") if shell else ("contour_error_m",)):
                if row.get(key) is None or not 0 <= row[key] <= tolerance:
                    limits.append(f"{hit}: {key} outside tolerance")
    expected_caps = {f"{rod.id}/{sign}" for rod in case.spec.rods() for sign in (-1, 1)}
    if set(measurements["caps"]) != expected_caps:
        limits.append("missing or unexpected cap zones")
    for name, cap in measurements["caps"].items():
        if not cap.get("count"):
            limits.append(f"{name}: missing cap samples")
    expected_profiles = {line["name"] for line in profile_lines(case.spec)} if shell else set()
    if set(measurements["shell_profiles"]) != expected_profiles:
        limits.append("missing or unexpected wall profiles")
    for name, line in measurements["shell_profiles"].items():
        tolerance = .1 * case.spec.shell_thickness
        if line["thickness_m"] is None or not abs(line["thickness_m"] - case.spec.shell_thickness) <= tolerance:
            limits.append(f"{name}: wall thickness outside 10%")
        for key in ("outer_error_m", "inner_error_m"):
            if line.get(key) is None or not 0 <= line[key] <= tolerance:
                limits.append(f"{name}: {key} outside 10% of wall thickness")
    return limits


def _worker(connection, name, measurement, kwargs):
    try:
        try:
            faulthandler.dump_traceback_later(120, repeat=True)
            if measurement is run_case:
                # The parent can terminate Gmsh before it returns a mesh report.
                # Preserve actual OCC algorithm attempts in the isolated worker log.
                os.environ["FULLMAG_PROGRESS"] = "1"
            result = measurement(CASES[name], **kwargs)
        except Exception as exc:
            result = dict(status="error", reason=f"{type(exc).__name__}: {exc}")
        result["peak_rss_bytes"] = int(resource.getrusage(resource.RUSAGE_SELF).ru_maxrss * 1024)
        connection.send(result)
    finally:
        faulthandler.cancel_dump_traceback_later()
        connection.close()


def bounded_trial(name, seconds, memory_bytes, *, measurement=run_case, **kwargs):
    ctx = multiprocessing.get_context("spawn")
    reader, writer = ctx.Pipe(duplex=False)
    worker = ctx.Process(target=_worker, args=(writer, name, measurement, kwargs))
    started = time.monotonic()
    worker.start()
    writer.close()
    sampled_peak = 0
    result = None
    try:
        # Keep the same time and RSS bounds during native library teardown.
        # A report can arrive well before the process has finished exiting.
        while worker.is_alive():
            remaining = seconds - (time.monotonic() - started)
            if remaining <= 0:
                break
            try:
                status = Path(f"/proc/{worker.pid}/status").read_text()
            except (FileNotFoundError, ProcessLookupError):
                break
            for line in status.splitlines():
                if line.startswith("VmHWM:"):
                    sampled_peak = max(sampled_peak, int(line.split()[1]) * 1024)
            if sampled_peak > memory_bytes:
                break
            if result is None and reader.poll(min(.1, remaining)):
                try:
                    result = reader.recv()
                except EOFError:
                    result = dict(status="error", reason="worker exited without a report")
            elif result is not None:
                worker.join(timeout=min(.1, remaining))
        if result is None:
            if reader.poll() and not worker.is_alive():
                try:
                    result = reader.recv()
                except EOFError:
                    result = dict(status="error", reason="worker exited without a report")
            else:
                result = dict(status="budget_exceeded")
    finally:
        reader.close()
        if worker.is_alive():
            worker.terminate()
            worker.join(timeout=3)
        if worker.is_alive():
            worker.kill()
            worker.join()
    duration = time.monotonic() - started
    peak = max(sampled_peak, result.get("peak_rss_bytes", 0))
    # Only the supervisor can attest that a control exceeded its declared budget.
    # An unverified budget exemption would silently skip the global reference.
    budget = {"elapsed_s": seconds, "peak_rss_bytes": memory_bytes}
    observed = {"elapsed_s": duration, "peak_rss_bytes": peak}
    exceeded = [key for key, limit in budget.items() if observed[key] > limit]
    if exceeded:
        result["status"] = "budget_exceeded"
        result["limits_exceeded"] = exceeded
        result["budget"] = budget
    elif result.get("status") == "budget_exceeded":
        result = dict(status="error", reason="trial stopped without exceeding the measured budget")
    elif worker.exitcode != 0:
        result["status"] = "error"
        result.setdefault("reason", f"worker exited with code {worker.exitcode}")
    case = CASES[name]
    return dict(**{**result, "peak_rss_bytes": peak}, elapsed_s=duration, exit_code=worker.exitcode,
                geometry=case.spec.to_dict(), hmax_m=case.hmax, local_m=case.local,
                crossing_radius_m=case.radius if {"crossing", "layers"}.intersection(case.targets) else None,
                algorithm_3d_requested=case.algorithm_3d,
                expected_active=sorted(case.active()), excluded=list(case.exclude))


def trial_memory_mib(requested_mib, *, cgroup=Path("/sys/fs/cgroup"),
                     membership=Path("/proc/self/cgroup")):
    """Budget one child from the visible memory limits of its backend service."""
    fallback = requested_mib if requested_mib <= 4096 else 0
    try:
        entries = membership.read_text().splitlines()
        if len(entries) != 1 or not entries[0].startswith("0::/"):
            return fallback
        member = Path(entries[0][3:])
        if ".." in member.parts:
            return 0
        limits = []
        for ancestor in (member, *member.parents):
            directory = cgroup / ancestor.relative_to("/")
            limit = directory / "memory.max"
            if not limit.is_file():
                continue
            maximum = limit.read_text().strip()
            if maximum != "max":
                current = (directory / "memory.current").read_text().strip()
                if not maximum.isdecimal() or not current.isdecimal():
                    return 0
                limits.append((int(maximum) - int(current) - (512 << 20)) >> 20)
        return max(0, min(requested_mib, *limits)) if limits else fallback
    except (OSError, ValueError):
        return 0


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--case", nargs="+", choices=list(CASES), default=["A", "B"])
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--seconds", type=int, default=600)
    parser.add_argument("--memory-mib", type=int, default=4096)
    args = parser.parse_args()
    if not sys.platform.startswith("linux") or not Path("/proc/self/status").exists():
        parser.error("Linux backend with procfs required for memory accounting")
    if not (0 < args.seconds <= 600 and 0 < args.memory_mib <= 8192):
        parser.error("per-case budget must not exceed 600 seconds or 8192 MiB")
    to_stdout = args.output == Path('-')
    if not to_stdout and args.output.exists():
        parser.error("choose a new report name to preserve existing evidence")
    trials = {}
    report = dict(schema="woodpile.mesh-qualification.v1", solver_status="NOT VERIFIED",
                  seconds=args.seconds, memory_mib=args.memory_mib, trials=trials)
    for name in dict.fromkeys(args.case):
        limit_mib = trial_memory_mib(args.memory_mib)
        if limit_mib < 256:
            trials[name] = dict(status="budget_unavailable", memory_limit_mib=limit_mib,
                                reason="less than 256 MiB available under the backend memory limit")
        else:
            trials[name] = bounded_trial(name, args.seconds, limit_mib << 20)
            trials[name]["memory_limit_mib"] = limit_mib
        print(f"{name} {trials[name]['status']}", flush=True)
        report["comparisons"] = compare_pairs(trials)
        if "B/A" in report["comparisons"]:
            report["locality"] = report["comparisons"]["B/A"]
        if not to_stdout:
            temp = args.output.with_suffix(args.output.suffix + ".partial")
            temp.write_text(json.dumps(report, indent=2, allow_nan=False) + "\n")
            temp.replace(args.output)
    if to_stdout:
        print("WOODPILE_REPORT " + json.dumps(report, allow_nan=False, separators=(",", ":")), flush=True)
    return int(any(t["status"] not in ("measured", "expected_rejection") for t in trials.values())
               or any(not comparison["pass"] for comparison in report["comparisons"].values()))


if __name__ == "__main__":
    raise SystemExit(main())
