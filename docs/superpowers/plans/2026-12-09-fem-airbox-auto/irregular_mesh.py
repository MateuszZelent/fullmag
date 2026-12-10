#!/usr/bin/env python3
"""Reproducible OCC/Gmsh 3D probe: one notched magnet with a same-body slot."""
from __future__ import annotations

import json
from itertools import combinations

import gmsh
import numpy as np

import fullmag as fm
from fullmag.meshing._gmsh_occ import generate_shared_domain_mesh_via_occ
from fullmag.meshing._gmsh_types import AirboxOptions, MeshOptions
import fullmag.meshing._airbox_feature_fields as feature_fields

SCALE = 1e6  # _gmsh_occ creates OCC geometry in micrometres.
NM = 1e-9
RADIUS = 30 * NM
CYLINDER_CENTER_NM = (110.0, -25.0)
SLOT_CENTER_NM = (-30.0, 65.0)
SLOT_WIDTH_NM = 36.0


def geometry():
    body = fm.Box((240 * NM, 160 * NM, 20 * NM), name="irregular_magnet")
    slot = fm.Box((SLOT_WIDTH_NM * NM, 80 * NM, 40 * NM), name="sharp_slot").translate(
        (SLOT_CENTER_NM[0] * NM, SLOT_CENTER_NM[1] * NM, 0.0)
    )
    round_notch = fm.Cylinder(radius=RADIUS, height=40 * NM, name="rounded_notch").translate(
        (CYLINDER_CENTER_NM[0] * NM, CYLINDER_CENTER_NM[1] * NM, 0.0)
    )
    return body.subtract(slot).subtract(round_notch)


def capture_curved_cad_deviation() -> dict[str, object]:
    """Measure chord-sample distance to actual Gmsh cylindrical OCC faces."""
    node_tags, coordinates, _ = gmsh.model.mesh.getNodes()
    xyz = np.asarray(coordinates, dtype=np.float64).reshape(-1, 3) / SCALE
    by_tag = {int(tag): point for tag, point in zip(node_tags, xyz, strict=True)}
    deviations: list[np.ndarray] = []
    surface_count = 0
    triangle_count = 0
    failures: list[str] = []
    for dim, tag in gmsh.model.getEntities(2):
        surface_type = str(gmsh.model.getType(dim, tag))
        if "cylinder" not in surface_type.lower():
            continue
        surface_count += 1
        element_types, _, connectivity = gmsh.model.mesh.getElements(2, int(tag))
        for element_type, flat_nodes in zip(element_types, connectivity, strict=True):
            if int(element_type) == 2:
                triangles = np.asarray(flat_nodes, dtype=np.int64).reshape(-1, 3)
            elif int(element_type) == 3:
                quads = np.asarray(flat_nodes, dtype=np.int64).reshape(-1, 4)
                triangles = np.concatenate((quads[:, (0, 1, 2)], quads[:, (0, 2, 3)]), axis=0)
            else:
                failures.append(f"unsupported surface element type={element_type}")
                continue
            triangle_count += len(triangles)
            points = np.asarray([[by_tag[int(node)] for node in tri] for tri in triangles])
            samples = np.stack(
                (
                    points.mean(axis=1),
                    (points[:, 0] + points[:, 1]) / 2.0,
                    (points[:, 1] + points[:, 2]) / 2.0,
                    (points[:, 2] + points[:, 0]) / 2.0,
                ),
                axis=1,
            ).reshape(-1, 3)
            try:
                closest, _ = gmsh.model.getClosestPoint(2, int(tag), (samples * SCALE).reshape(-1).tolist())
                projected = np.asarray(closest, dtype=np.float64).reshape(-1, 3) / SCALE
            except Exception as exc:  # evidence should include an explicit limitation, not hide it
                failures.append(f"surface {tag} closest-point query: {type(exc).__name__}: {exc}")
                continue
            deviations.append(np.linalg.norm(samples - projected, axis=1))
    if not deviations:
        return {
            "surface_type": "Cylinder",
            "surface_count": surface_count,
            "triangle_count": triangle_count,
            "status": "unavailable",
            "reason": "; ".join(failures) or "no cylindrical OCC surfaces were exposed",
        }
    values_nm = np.concatenate(deviations) / NM
    return {
        "surface_type": "Cylinder",
        "surface_count": surface_count,
        "triangle_count": triangle_count,
        "sample_count": int(values_nm.size),
        "cad_deviation_nm_p50": float(np.percentile(values_nm, 50)),
        "cad_deviation_nm_p95": float(np.percentile(values_nm, 95)),
        "cad_deviation_nm_max": float(values_nm.max()),
        "status": "measured" if not failures else "partial",
        "notes": failures,
    }


def mesh_metrics(mesh):
    assert set(mesh.cell_types.tolist()) == {"tet4"}, set(mesh.cell_types.tolist())
    assert np.all(np.diff(mesh.cell_offsets) == 4)
    cells = np.asarray(mesh.cell_nodes, dtype=np.int64).reshape(-1, 4)
    vertices = np.asarray(mesh.nodes, dtype=np.float64)[cells]
    centroids = vertices.mean(axis=1)
    signed_volumes = np.einsum(
        "ij,ij->i",
        vertices[:, 1] - vertices[:, 0],
        np.cross(vertices[:, 2] - vertices[:, 0], vertices[:, 3] - vertices[:, 0]),
    ) / 6.0
    edge_pairs = np.asarray(((0, 1), (0, 2), (0, 3), (1, 2), (1, 3), (2, 3)))
    edges = np.linalg.norm(
        vertices[:, edge_pairs[:, 0]] - vertices[:, edge_pairs[:, 1]], axis=2
    ) / NM
    edge_mean_nm = edges.mean(axis=1)
    volume_size_nm = (6.0 * np.sqrt(2.0) * np.abs(signed_volumes)) ** (1.0 / 3.0) / NM
    markers = np.asarray(mesh.element_markers, dtype=np.int64)
    air = markers == 0  # `_semantic_marker_from_name("air", ...)` canonicalizes air to 0.
    x, y, z = (centroids[:, i] / NM for i in range(3))
    slot = (
        air
        & (np.abs(x - SLOT_CENTER_NM[0]) <= SLOT_WIDTH_NM / 2.0 + 1.0)
        & (y >= 32.0)
        & (y <= 72.0)
        & (np.abs(z) <= 8.0)
    )
    radial = np.hypot(x - CYLINDER_CENTER_NM[0], y - CYLINDER_CENTER_NM[1])
    curved_shell = (
        air
        & (radial < 30.0)
        & (radial > 20.0)
        & (x < 120.0)
        & (y > -55.0)
        & (y < 5.0)
        & (np.abs(z) <= 8.0)
    )

    def local(mask: np.ndarray) -> dict[str, object]:
        if not np.any(mask):
            return {"cells": 0, "mean_tet_edge_nm": None, "median_tet_edge_nm": None,
                    "p95_tet_edge_nm": None, "median_volume_equiv_size_nm": None}
        return {
            "cells": int(mask.sum()),
            "mean_tet_edge_nm": float(edge_mean_nm[mask].mean()),
            "median_tet_edge_nm": float(np.median(edge_mean_nm[mask])),
            "p95_tet_edge_nm": float(np.percentile(edge_mean_nm[mask], 95)),
            "median_volume_equiv_size_nm": float(np.median(volume_size_nm[mask])),
        }

    line_probes = _normal_line_probes(vertices, markers)
    interface = _interface_consistency(mesh, cells, markers)

    return {
        "nodes": int(len(mesh.nodes)),
        "tet4_cells": int(len(cells)),
        "magnetic_cells": int(np.count_nonzero(markers == 1)),
        "air_cells": int(np.count_nonzero(air)),
        "marker_counts": {str(int(key)): int(value) for key, value in zip(*np.unique(markers, return_counts=True), strict=True)},
        "minimum_signed_tet_volume_m3": float(signed_volumes.min()),
        "negative_signed_volume_cells": int(np.count_nonzero(signed_volumes < 0.0)),
        "zero_signed_volume_cells": int(np.count_nonzero(signed_volumes == 0.0)),
        "minimum_absolute_tet_volume_m3": float(np.abs(signed_volumes).min()),
        "tet_interface_consistency": interface,
        "same_body_slot_normal_probes": line_probes,
        "slot_air": local(slot),
        "rounded_notch_air_shell": local(curved_shell),
    }


def _normal_line_probes(tetra: np.ndarray, markers: np.ndarray) -> dict[str, object]:
    """Clip several x-normal segments through the 36 nm same-body air slot."""
    x0 = SLOT_CENTER_NM[0] - SLOT_WIDTH_NM / 2.0
    x1 = SLOT_CENTER_NM[0] + SLOT_WIDTH_NM / 2.0
    width_nm = SLOT_WIDTH_NM
    lines = ((33.1, -3.2), (41.7, 4.1), (50.3, -1.7), (61.1, 3.3), (71.4, -4.4))
    low_box = np.min(tetra, axis=1)
    high_box = np.max(tetra, axis=1)
    air = markers == 0
    outputs: list[dict[str, object]] = []
    for y_nm, z_nm in lines:
        p0 = np.asarray((x0 * NM, y_nm * NM, z_nm * NM), dtype=np.float64)
        p1 = np.asarray((x1 * NM, y_nm * NM, z_nm * NM), dtype=np.float64)
        direction = p1 - p0
        eps = 2e-15
        candidate = np.flatnonzero(
            air
            & (low_box[:, 0] <= p1[0] + eps)
            & (high_box[:, 0] >= p0[0] - eps)
            & (low_box[:, 1] <= p0[1] + eps)
            & (high_box[:, 1] >= p0[1] - eps)
            & (low_box[:, 2] <= p0[2] + eps)
            & (high_box[:, 2] >= p0[2] - eps)
        )
        if candidate.size == 0:
            outputs.append({"y_nm": y_nm, "z_nm": z_nm, "cell_count": 0,
                            "max_cell_segment_nm": None, "coverage_fraction": 0.0,
                            "segment_lengths_nm": []})
            continue

        base = tetra[candidate, 0]
        basis = np.swapaxes(tetra[candidate, 1:] - base[:, None, :], 1, 2)
        inverse = np.linalg.inv(basis)
        xi0 = np.einsum("nij,nj->ni", inverse, p0[None, :] - base)
        xid = np.einsum("nij,j->ni", inverse, direction)
        bary0 = np.column_stack((1.0 - xi0.sum(axis=1), xi0))
        bary_delta = np.column_stack((-xid.sum(axis=1), xid))
        lower = np.zeros(candidate.size, dtype=np.float64)
        upper = np.ones(candidate.size, dtype=np.float64)
        valid = np.ones(candidate.size, dtype=bool)
        bary_tolerance = 1e-10
        slope_epsilon = 1e-14
        for coordinate in range(4):
            value = bary0[:, coordinate]
            slope = bary_delta[:, coordinate]
            rising = slope > slope_epsilon
            falling = slope < -slope_epsilon
            parallel = ~(rising | falling)
            bound = (-bary_tolerance - value)
            lower[rising] = np.maximum(lower[rising], bound[rising] / slope[rising])
            upper[falling] = np.minimum(upper[falling], bound[falling] / slope[falling])
            valid &= ~(parallel & (value < -bary_tolerance))
        lower = np.maximum(lower, 0.0)
        upper = np.minimum(upper, 1.0)
        valid &= upper > lower + 1e-10
        hit_ids = candidate[valid]
        intervals = sorted(zip(lower[valid], upper[valid], strict=True))
        lengths_nm = [(end - start) * width_nm for start, end in intervals]

        covered = 0.0
        cursor = 0.0
        largest_gap = 0.0
        for start, end in intervals:
            largest_gap = max(largest_gap, max(0.0, start - cursor))
            if end > cursor:
                covered += end - max(start, cursor)
                cursor = end
        largest_gap = max(largest_gap, max(0.0, 1.0 - cursor))
        outputs.append({
            "y_nm": y_nm,
            "z_nm": z_nm,
            "cell_count": int(len(np.unique(hit_ids))),
            "max_cell_segment_nm": float(max(lengths_nm)) if lengths_nm else None,
            "coverage_fraction": float(min(1.0, covered)),
            "largest_uncovered_fraction": float(largest_gap),
            "segment_lengths_nm": [float(length) for length in lengths_nm],
        })

    counts = [int(line["cell_count"]) for line in outputs]
    max_segments = [float(line["max_cell_segment_nm"]) for line in outputs
                    if line["max_cell_segment_nm"] is not None]
    all_four_cells = bool(outputs) and all(count >= 4 for count in counts)
    max_segment = max(max_segments, default=float("inf"))
    all_nine_nm = max_segment <= 9.0 + 1e-9
    return {
        "normal_axis": "x",
        "slot_width_nm": width_nm,
        "probe_count": len(outputs),
        "minimum_distinct_cells": min(counts, default=0),
        "maximum_cell_segment_nm": max_segment if np.isfinite(max_segment) else None,
        "all_probes_have_at_least_4_cells": all_four_cells,
        "all_probes_have_max_segment_at_most_9_nm": all_nine_nm,
        "all_probes_meet_both_targets": all_four_cells and all_nine_nm,
        "probes": outputs,
    }


def _interface_consistency(mesh, cells: np.ndarray, markers: np.ndarray) -> dict[str, object]:
    """Compare explicit FEM material-interface facets with shared tet faces."""
    owners: dict[tuple[int, int, int], list[int]] = {}
    for cell_index, tet in enumerate(cells):
        for local_face in combinations(range(4), 3):
            key = tuple(sorted(int(tet[index]) for index in local_face))
            owners.setdefault(key, []).append(cell_index)
    nonmanifold = [face for face, attached in owners.items() if len(attached) > 2]
    body_air_shared = {
        face for face, attached in owners.items()
        if len(attached) == 2 and {int(markers[index]) for index in attached} == {0, 1}
    }
    explicit_interface: set[tuple[int, int, int]] = set()
    for facet_index, role in enumerate(np.asarray(mesh.facet_roles)):
        if str(role) != "material_interface":
            continue
        start = int(mesh.facet_offsets[facet_index])
        end = int(mesh.facet_offsets[facet_index + 1])
        explicit_interface.add(tuple(sorted(int(node) for node in mesh.facet_nodes[start:end])))
    return {
        "tet_face_incidence_max": max((len(attached) for attached in owners.values()), default=0),
        "nonmanifold_tet_faces": len(nonmanifold),
        "body_air_shared_tet_faces": len(body_air_shared),
        "reported_material_interface_facets": len(explicit_interface),
        "reported_interface_equals_shared_body_air_faces": explicit_interface == body_air_shared,
        "role_counts": {str(role): int(count) for role, count in zip(
            *np.unique(mesh.facet_roles, return_counts=True), strict=True
        )},
    }


def run_case(
    name: str,
    *,
    curvature: float | None,
    narrow: float | None,
    manual_box: bool = False,
) -> dict[str, object]:
    captured: dict[str, object] = {}
    feature_events: list[dict[str, object]] = []
    original_finalize = gmsh.finalize
    original_emit_event = feature_fields.emit_progress_event

    def capture_event(event):
        feature_events.append(dict(event))

    def finalize_with_capture():
        try:
            captured.update(capture_curved_cad_deviation())
        finally:
            original_finalize()

    gmsh.finalize = finalize_with_capture
    feature_fields.emit_progress_event = capture_event
    try:
        result = generate_shared_domain_mesh_via_occ(
            [geometry()],
            hmax=30 * NM,
            airbox=AirboxOptions(
                # Large clearance keeps the separate-body-to-Gamma_out field
                # from masking whether the same-body slot is detected.
                size=(800 * NM, 800 * NM, 800 * NM),
                center=(0.0, 0.0, 0.0),
                maximum_element_size=60 * NM,
                curvature_factor=curvature,
                narrow_region_resolution=narrow,
            ),
            options=MeshOptions(
                size_fields=[
                    {
                        "kind": "Box",
                        "params": {
                            "VIn": 5 * NM,
                            "VOut": 60 * NM,
                            "XMin": -55 * NM,
                            "XMax": -5 * NM,
                            "YMin": 18 * NM,
                            "YMax": 85 * NM,
                            "ZMin": -15 * NM,
                            "ZMax": 15 * NM,
                            "Source": "manual_same_body_slot_probe",
                        },
                    }
                ] if manual_box else [],
                compute_quality=False,
                per_element_quality=False,
            ),
        )
    finally:
        gmsh.finalize = original_finalize
        feature_fields.emit_progress_event = original_emit_event
    return {
        "case": name,
        "controls": {"airbox_curvature_factor": curvature,
                     "airbox_narrow_region_resolution": narrow,
                     "manual_local_gmsh_box_h_nm": 5.0 if manual_box else None},
        "gmsh_cad_deviation": captured,
        "airbox_feature_events": feature_events,
        "mesh": mesh_metrics(result.mesh),
    }


def main() -> None:
    report = {
        "experiment": "single irregular magnetic body: cylinder-cut notch plus sharp same-body slot",
        "gmsh_version": gmsh.__version__,
        "geometry_nm": {
            "body_box_size": [240, 160, 20],
            "rounded_notch_radius": RADIUS / NM,
            "rounded_notch_center_xy": list(CYLINDER_CENTER_NM),
            "sharp_slot_width": SLOT_WIDTH_NM,
            "sharp_slot_center_xy": list(SLOT_CENTER_NM),
            "slot_opening": "crosses y=+80 nm boundary; floor at y=25 nm",
        },
        "parameters_nm": {
            "magnetic_hmax": 30,
            "airbox_size": [800, 800, 800],
            "airbox_hmin": None,
            "airbox_hmax": 60,
            "manual_box_field": {
                "h_inside": 5,
                "bounds_min": [-55, 18, -15],
                "bounds_max": [-5, 85, 15],
                "applies_to": "air and both magnetic slot walls inside this local box",
            },
        },
        "cases": [
            run_case("baseline", curvature=None, narrow=None),
            run_case("same_body_narrow_only", curvature=None, narrow=1.0),
            run_case("manual_same_body_slot_h5_nm", curvature=None, narrow=None, manual_box=True),
            run_case("curvature_and_narrow", curvature=0.1, narrow=1.0),
            run_case("curvature_only", curvature=0.1, narrow=None),
        ],
    }
    cases = {case["case"]: case for case in report["cases"]}
    for case in cases.values():
        mesh = case["mesh"]
        assert mesh["minimum_signed_tet_volume_m3"] > 0
        assert mesh["tet_interface_consistency"]["nonmanifold_tet_faces"] == 0
        assert mesh["tet_interface_consistency"]["reported_interface_equals_shared_body_air_faces"]
        assert case["gmsh_cad_deviation"]["status"] == "measured"
        assert all(abs(probe["coverage_fraction"] - 1) < 1e-8
                   for probe in mesh["same_body_slot_normal_probes"]["probes"])
    manual = cases["manual_same_body_slot_h5_nm"]["mesh"]["same_body_slot_normal_probes"]
    assert manual["all_probes_meet_both_targets"]
    assert (cases["curvature_only"]["gmsh_cad_deviation"]["cad_deviation_nm_max"] <
            cases["baseline"]["gmsh_cad_deviation"]["cad_deviation_nm_max"])
    print(json.dumps(report, indent=2, sort_keys=True))


if __name__ == "__main__":
    main()
