"""Pre-solve automatic mesh sizing for isolated conforming Tet4 domains."""

from __future__ import annotations

from dataclasses import dataclass
from time import monotonic

import numpy as np
from scipy.spatial import cKDTree

from fullmag._progress import emit_progress_event
from fullmag.model.domain_frame import geometry_bounds
from fullmag.runtime.initial_state import prepare_initial_magnetization

from ._field_mesh_size import field_error_on_tetrahedra, potential_dofs, texture_error_on_tetrahedra
from ._gmsh_occ import AUTOMATIC_AIR_OWNER as AIR_OWNER, is_occ_compatible
from ._mesh_features import discover_features, measure_features


ALGORITHM = "fullmag.automatic-fem-mesh.v1"
DEFAULT_FIELD_ATOL = 1000.0
DEFAULT_FIELD_RTOL = 0.02
MAX_GEOMETRY_PROBES = 96
MAX_FIELD_PROBES = 24


@dataclass(frozen=True)
class LocalSize:
    owner: str
    minimum_m: np.ndarray
    maximum_m: np.ndarray
    target_m: float
    reason: str


def _bounds(geometries):
    parts = [geometry_bounds(geometry) for geometry in geometries]
    if any(low is None or high is None for low, high in parts):
        raise ValueError("automatic FEM mesh requires finite CAD bounds")
    return np.min([low for low, _ in parts], axis=0), np.max([high for _, high in parts], axis=0)


def _universe(base, low, high, far, *, automatic_air):
    result = {
        **base, "size": (high - low).tolist(), "center": (0.5 * (low + high)).tolist(),
        "mode": "manual", "airbox_hmax": float(far),
    }
    if automatic_air:
        if result.get("airbox_growth_rate") is None:
            result["airbox_growth_rate"] = 1.3
        if result.get("airbox_curvature_factor") is None:
            result["airbox_curvature_factor"] = 0.15
    return result


def _samples(mesh, markers, magnetic_names, source_inputs, materials):
    cells = mesh.cell_nodes.reshape(-1, 4)
    for name in magnetic_names:
        marker = markers[name]
        indices = np.flatnonzero(mesh.element_markers == marker)
        if not len(indices):
            raise ValueError(f"automatic mesh found no magnetic cells for {name!r}")
        material = materials[name]
        source = source_inputs["textures"][name]
        kind = source["spec"]["kind"]
        if kind not in {"uniform", "preset_texture"}:
            raise ValueError(f"automatic mesh requires an analytic texture for {name!r}, got {kind!r}")
        if source["spec"].get("preset_kind") in {"random", "random_seeded"}:
            raise ValueError(f"automatic mesh requires a spatially resolved texture for {name!r}")
        def sample(points, source=source):
            return prepare_initial_magnetization(
                source["spec"], points,
                object_transform=source["transform"], target_bounds=source["bounds"],
            )
        yield name, indices, cells[indices], material, sample


def _probe_cells(mesh, mask, *, near_points=None, count=MAX_FIELD_PROBES):
    indices = np.flatnonzero(mask)
    if len(indices) <= count:
        return indices
    if near_points is None:
        return indices[np.linspace(0, len(indices) - 1, count).astype(int)]
    centers = mesh.nodes[mesh.cell_nodes.reshape(-1, 4)[indices]].mean(axis=1)
    distance, _ = cKDTree(near_points).query(centers)
    # Cover the boundary layer as well as less strongly varying outer air.
    order = np.argsort(distance, kind="stable")
    ranks = np.unique(np.geomspace(1, len(order), count).astype(int) - 1)
    return indices[order[ranks]]


def _size_for_normal(feature, owner, factor=None):
    if factor is None:
        factor = 0.64 if feature.kind == "air_gap" else 0.69
    start, end = np.asarray(feature.start_m), np.asarray(feature.end_m)
    span = np.linalg.norm(end - start)
    direction = (end - start) / span
    target = float(feature.target_element_size_m) * factor
    # Cover neighboring points on a pilot facet, while restricting the
    # minimum size to a shallow band outside the measured normal.
    tangent_extent = np.sqrt(np.maximum(0.0, 1.0 - direction**2))
    margin = 1.5 * target + 0.65 * span * tangent_extent
    return LocalSize(owner, np.minimum(start, end) - margin,
                     np.maximum(start, end) + margin, target, feature.kind)


def _air_field_sizes(mesh, reference, anchors, atol, rtol):
    cells = mesh.cell_nodes.reshape(-1, 4)
    indices = np.flatnonzero(mesh.element_markers == 0)
    centers = mesh.nodes[cells[indices]].mean(axis=1)
    _, nearby = cKDTree(centers).query(anchors)
    sampled_vertices = mesh.nodes[cells[indices[np.unique(nearby)]]]
    errors, rms = field_error_on_tetrahedra(reference, sampled_vertices)
    budget = 0.5 * (atol + rtol * rms)
    ratios = errors / budget
    sizes = []
    for vertices, ratio in zip(sampled_vertices, ratios, strict=True):
        if ratio > 1.0:
            edges = vertices[:, None, :] - vertices[None, :, :]
            diameter = np.linalg.norm(edges, axis=2).max()
            target = 0.60 * diameter / np.sqrt(ratio)
            sizes.append(LocalSize(
                AIR_OWNER, vertices.min(axis=0), vertices.max(axis=0), target, "field_interpolation",
            ))
    return sizes, {"probes": len(sampled_vertices), "maximum_ratio": float(ratios.max(initial=0)),
                   "maximum_error_Apm": float(errors.max(initial=0))}


def _body_sizes(mesh, samples, selection, hmax):
    targets, report = [], {}
    for name, indices, cells, material, sample in samples:
        if name not in selection:
            continue
        exchange = material["Aex"]
        ms = material["Ms"]
        ku = material["Ku1"]
        # The exchange length is a starting upper bound, not an error estimate.
        exchange_length = np.sqrt(2 * exchange / (4e-7 * np.pi * ms**2)) if exchange > 0 and ms > 0 else None
        wall_length = np.sqrt(exchange / ku) if exchange > 0 and ku > 0 else None
        material_cap = min([hmax, *[x for x in (exchange_length, wall_length) if x is not None]])
        all_points = mesh.nodes[np.unique(cells)]
        if material_cap < hmax:
            targets.append(LocalSize(name, all_points.min(axis=0), all_points.max(axis=0),
                                     float(material_cap), "material_length"))
        probes = cells[np.linspace(0, len(indices) - 1, min(len(indices), MAX_FIELD_PROBES)).astype(int)]
        vertices = mesh.nodes[probes]
        angle, exchange_error, exchange_reference = texture_error_on_tetrahedra(sample, vertices, exchange)
        norm = max(exchange_reference.sum(), 1e-8 * exchange * np.linalg.norm(np.ptp(all_points, axis=0)), 1e-60)
        for vertex, theta, error, expected in zip(vertices, angle, exchange_error, exchange_reference):
            ratio = max(theta / 0.5, error / (0.01 * max(expected, norm / max(len(probes), 1))))
            if ratio > 1:
                diameter = np.linalg.norm(np.ptp(vertex, axis=0))
                targets.append(LocalSize(name, vertex.min(axis=0), vertex.max(axis=0),
                                         float(min(material_cap, 0.65 * diameter / np.sqrt(ratio))), "texture"))
        report[name] = {
            "measured_cells": int(len(probes)),
            "exchange_length_m": None if exchange_length is None else float(exchange_length),
            "wall_length_m": None if wall_length is None else float(wall_length),
            "sampled_direction_error_deg": float(angle.max(initial=0)),
            "exchange_error_sample_J": float(exchange_error.sum()),
            "exchange_reference_sample_J": float(exchange_reference.sum()),
        }
    return targets, report


def _local_descriptors(sizes, universe, workflow, far, owner_name_by_id):
    options = workflow.get("mesh_options") or {}
    floors = {}
    global_floor = options.get("minimum_element_size") or options.get("hmin")
    for entry in workflow.get("per_geometry") or []:
        floor = entry.get("minimum_element_size") or entry.get("hmin")
        if floor is not None:
            owner = owner_name_by_id.get(entry["geometry"], entry["geometry"])
            # Older mesh entries use the user-visible name without the _geom suffix.
            floors[owner] = float(floor)
            floors[f"{owner}_geom"] = float(floor)
    growth = float(universe.get("airbox_growth_rate") or 1.3)
    descriptors = []
    for size in sizes:
        limit = universe.get("airbox_hmin") if size.owner == AIR_OWNER else floors.get(size.owner, global_floor)
        if limit is not None and float(limit) > size.target_m:
            raise ValueError(
                f"automatic mesh floor conflict on {size.owner!r} ({size.reason}): "
                f"needed {size.target_m:.3e} m but minimum is {float(limit):.3e} m"
            )
        center = 0.5 * (size.minimum_m + size.maximum_m)
        width = np.maximum(size.maximum_m - size.minimum_m, size.target_m)
        # Use a continuous ramp long enough to moderate the near/far transition.
        transition = max(3.0 * size.target_m, (far - size.target_m) / (growth - 1.0))
        descriptors.append({
            "kind": "ComponentRestrictedGradedBox", "automatic": True,
            "params": {
                "GeometryName": size.owner, "VIn": size.target_m, "VOut": max(far, size.target_m),
                "Center": center.tolist(), "Size": width.tolist(),
                "TransitionDistance": transition, "GrowthRate": growth, "Source": size.reason,
            },
        })
    return descriptors


def _discover(mesh, air_markers, body_markers):
    return [
        *discover_features(mesh, air=True, bodies=air_markers, max_probes=MAX_GEOMETRY_PROBES),
        *discover_features(mesh, air=False, bodies=body_markers, max_probes=MAX_GEOMETRY_PROBES),
    ]


def _feature_namespace(features):
    return {(feature.kind, feature.marker) for feature in features}


def _geometry_report(report):
    result = dict(report)
    # The per-cell clipping records are local scratch. Keep each physical probe
    # and its measured summary in the published report.
    result["features"] = [
        {key: value for key, value in item.items() if key != "cell_lengths_m"}
        for item in report["features"]
    ]
    return result


def realize_automatic_mesh(geometries, hints, *, universe, workflow, source_inputs,
                           materials, object_ids, build):
    """Run mesh preparation on one authored source snapshot and its constraints."""
    started = monotonic()
    automatic = workflow["automatic"]
    air = automatic.get("airbox")
    do_air = air is not None
    qualified = source_inputs["boundary"]
    if do_air and qualified not in {"dirichlet", "robin"}:
        raise ValueError("study.airbox.auto requires isolated Dirichlet or dipole Robin Poisson demag")
    if len(geometries) != len(materials) or not is_occ_compatible(geometries):
        raise ValueError("automatic mesh preparation requires native OCC magnetic bodies")
    if hints.order != 1 or hints.mesh is not None:
        raise ValueError("automatic mesh preparation requires generated first-order tetrahedra")
    base = dict(universe or {})
    body_low, body_high = _bounds(geometries)
    span = body_high - body_low
    if base.get("size") is not None:
        size = np.asarray(base["size"], dtype=float)
        center = np.asarray(base.get("center", (0, 0, 0)), dtype=float)
        fixed = (center - size / 2, center + size / 2)
        pilot_low, pilot_high = fixed
    else:
        fixed = None
        minimum = np.asarray(base.get("padding") or (0, 0, 0), dtype=float)
        margin = np.maximum(minimum, max(float(hints.hmax), float(np.max(span)) * 0.15))
        if not do_air and np.all(minimum > 0):
            margin = minimum
        pilot_low, pilot_high = body_low - margin, body_high + margin

    if not (np.all(pilot_low < body_low) and np.all(pilot_high > body_high)):
        raise ValueError("automatic FEM mesh requires positive clearance on all open faces")
    far = float(base.get("airbox_hmax") or max(hints.hmax, np.max(span) / 5))
    pilot_universe = _universe(base, pilot_low, pilot_high, far, automatic_air=False)
    pilot, rows, pilot_report = build(pilot_universe, workflow)
    if pilot_report.degraded or np.any(pilot.cell_types != "tet4"):
        raise ValueError("automatic mesh preparation requires the conforming OCC Tet4 route")
    marker_by_name = {item["geometry_name"]: item["marker"] for item in rows}
    name_by_marker = {marker: name for name, marker in marker_by_name.items()}
    name_by_id = {object_id: name for name, object_id in object_ids.items()}
    selected_bodies = set()
    for object_id in automatic.get("body_object_ids", ()):
        if object_id not in name_by_id:
            raise ValueError(f"automatic magnetic meshing requested for unknown object {object_id!r}")
        selected_bodies.add(name_by_id[object_id])
    air_markers = set(marker_by_name.values()) if do_air else set()
    body_markers = {marker_by_name[name] for name in selected_bodies}
    features = _discover(pilot, air_markers, body_markers)
    sizes = [_size_for_normal(f, AIR_OWNER if f.kind == "air_gap" else name_by_marker[f.marker])
             for f in features]
    sampled_names = materials if do_air else sorted(selected_bodies)
    samples = list(_samples(pilot, marker_by_name, sampled_names, source_inputs, materials))
    body_sizes, body_report = _body_sizes(pilot, samples, selected_bodies, float(hints.hmax))
    sizes.extend(body_sizes)

    reference = None
    extent_report = None
    field_report = None
    resolution_atol = DEFAULT_FIELD_ATOL
    resolution_rtol = DEFAULT_FIELD_RTOL
    field_anchors = None
    budget = None
    bounds = (pilot_low, pilot_high)
    if do_air:
        from ._airbox_extent import choose_airbox
        from ._magnetostatic_reference import MagnetostaticReference

        resolution_atol = air.get("field_atol", DEFAULT_FIELD_ATOL)
        resolution_rtol = air.get("field_rtol", DEFAULT_FIELD_RTOL)
        budget = air.get("max_dofs")
        magnetic_cells = np.concatenate([cell for _, _, cell, _, _ in samples])
        m = np.concatenate([
            material["Ms"] * sample(pilot.nodes[cell].reshape(-1, 3)).reshape(len(cell), 4, 3)
            for _, _, cell, material, sample in samples
        ])
        magnetic_nodes, indexed_cells = np.unique(magnetic_cells, return_inverse=True)
        near_points = pilot.nodes[magnetic_nodes]
        reference = MagnetostaticReference(near_points, indexed_cells.reshape(-1, 4), m)
        probes = {}
        for name, _, cells, _, _ in samples:
            selected = cells[np.linspace(0, len(cells) - 1, min(len(cells), 24)).astype(int)]
            probes[name] = pilot.nodes[selected].mean(axis=1)
        gaps = [0.5 * (np.asarray(f.start_m) + np.asarray(f.end_m)) for f in features if f.kind == "air_gap"]
        if gaps:
            probes["gaps"] = np.asarray(gaps)[np.linspace(0, len(gaps) - 1, min(len(gaps), 32)).astype(int)]
        choice = choose_airbox(
            reference, (body_low, body_high), probes,
            padding_m=np.maximum(base.get("padding") or (0, 0, 0), np.max(span) * 0.125),
            fixed_bounds_m=fixed, boundary=qualified, field_atol=0.3 * resolution_atol,
            field_rtol=0.3 * resolution_rtol, max_dofs=budget,
        )
        bounds = tuple(np.asarray(point, dtype=float) for point in choice.bounds_m)
        extent_report = choice.report
        pilot_cells = _probe_cells(pilot, pilot.element_markers == 0, near_points=near_points)
        field_anchors = pilot.nodes[pilot.cell_nodes.reshape(-1, 4)[pilot_cells]].mean(axis=1)
        if gaps:
            field_anchors = np.concatenate((field_anchors, probes["gaps"]))
        air_sizes, field_report = _air_field_sizes(
            pilot, reference, field_anchors, resolution_atol, resolution_rtol,
        )
        sizes.extend(air_sizes)

    final_universe = _universe(base, *bounds, far, automatic_air=do_air)
    mesh = pilot
    mesh_report = pilot_report
    history = []
    best = None
    for attempt in range(3):
        emit_progress_event({"kind": "mesh_build_phase", "phase": "automatic_mesh",
                             "message": f"Building automatic FEM mesh, attempt {attempt+1}"})
        descriptors = _local_descriptors(sizes, final_universe, workflow, max(far, hints.hmax), name_by_id)
        authored_options = workflow.get("mesh_options") or {}
        prepared_options = {
            "algorithm_3d": 10, "optimize": "Netgen", "optimize_iterations": 2,
            **authored_options,
            "size_fields": list(authored_options.get("size_fields") or []) + descriptors,
        }
        mesh, rows, mesh_report = build(final_universe, {**workflow, "mesh_options": prepared_options})
        if mesh_report.degraded or np.any(mesh.cell_types != "tet4"):
            raise ValueError("automatic mesh attempt did not produce the conforming OCC Tet4 route")
        if {item["geometry_name"]: item["marker"] for item in rows} != marker_by_name:
            raise ValueError("automatic mesh changed the marker identities of its pilot")
        dofs = potential_dofs(mesh)
        if budget is not None and dofs > budget:
            history.append({"attempt": attempt+1, "tetrahedra": int(mesh.n_elements),
                            "potential_dofs": dofs, "status": "budget_exceeded"})
            if best is None:
                raise ValueError(f"automatic mesh needs {dofs} potential DOF, above the requested budget {budget}")
            break
        # Pilot normals drive the requests. Measure newly traced normals on
        # the realized interfaces, whose position can move with CAD faceting.
        final_features = _discover(mesh, air_markers, body_markers)
        missing_scopes = sorted(_feature_namespace(features) - _feature_namespace(final_features))
        final_measurements = measure_features(mesh, final_features)
        failed = [row for row in final_measurements["features"] if not row["pass"]]
        final_measurements["missing_scopes"] = missing_scopes
        final_measurements["pass"] = not (failed or missing_scopes)
        field_corrections = []
        if reference is not None:
            field_corrections, field_report = _air_field_sizes(
                mesh, reference, field_anchors, resolution_atol, resolution_rtol,
            )
        geometry_failures = len(failed) + len(missing_scopes)
        field_ratio = field_report["maximum_ratio"] if field_report is not None else 0.0
        score = (geometry_failures, max(1.0, field_ratio), dofs)
        history.append({"attempt": attempt+1, "tetrahedra": int(mesh.n_elements),
                        "potential_dofs": dofs, "geometry_failures": geometry_failures,
                        "field": field_report})
        if best is None or score < best[0]:
            best = (score, mesh, rows, mesh_report, final_measurements, attempt+1, bool(field_corrections))
        if geometry_failures == 0 and not field_corrections:
            break
        for row in failed:
            feature = final_features[row["feature_index"]]
            sizes.append(_size_for_normal(
                feature, AIR_OWNER if feature.kind == "air_gap" else name_by_marker[feature.marker],
                factor=0.56 / (1.3 ** attempt),
            ))
        sizes.extend(field_corrections)

    assert best is not None
    score, mesh, rows, mesh_report, final_measurements, selected_attempt, field_unmet = best
    report = {
        "schema_version": ALGORITHM,
        "bounds_m": [point.tolist() for point in bounds],
        "far_element_size_m": far,
        "growth_rate": final_universe.get("airbox_growth_rate", 1.3),
        "extent": extent_report,
        "geometry": _geometry_report(final_measurements),
        "texture_pilot": body_report,
        "pilot_tetrahedra": int(pilot.n_elements),
        "potential_order": 2 if do_air else None,
        "attempts": history,
        "selected_attempt": selected_attempt,
        "seconds": monotonic() - started,
        "sample_state": "prescribed_initial_magnetization",
        "status": (
            "tolerance_unmet" if score[0] or field_unmet or
            (extent_report is not None and not extent_report["converged"]) else "measured"
        ),
    }
    emit_progress_event({
        "kind": "automatic_fem_mesh_summary", "status": report["status"],
        "message": f"Automatic FEM mesh: {report['status']}",
    })
    result = mesh_report.to_dict()
    result["operation_statuses"].append({
        "kind": "automatic_mesh",
        "scope": "global",
        "requested": True,
        "status": "applied" if report["status"] == "measured" else "degraded",
        "details": report,
    })
    return mesh, rows, result
