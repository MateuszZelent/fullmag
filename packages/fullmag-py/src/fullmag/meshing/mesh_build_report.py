from __future__ import annotations

import math
from dataclasses import replace as _dc_replace
from typing import Mapping

import numpy as np

from fullmag.model.discretization import FEM, PerObjectMeshRecipe
from fullmag.model.geometry import ArchWaveguide, Box, Geometry

from ._gmsh_fields import resolve_effective_algorithm_3d
from ._gmsh_swept import (
    _SCOPED_LAYER_PLANE_PROOF_KEY,
    _SCOPED_LAYER_PLANE_PROOF_TOKEN,
    _has_component_scoped_size_fields,
    _supports_scoped_layer_partitioned_box,
    classify_sweepability,
)
from ._gmsh_types import AirboxOptions, MeshData, MeshOptions, resolve_mesh_size_controls
from ._mesh_targets import (
    MeshOperationStatus,
    ResolvedSharedObjectTarget,
    SharedDomainBuildReport,
    ThinFilmDiagnostic,
    _coerce_positive_float,
    _unique_size_field_kinds,
    resolve_shared_domain_targets,
)


def _build_shared_domain_build_report(
    geometries: list[Geometry],
    hints: FEM,
    *,
    airbox: AirboxOptions | None,
    mesh_workflow: Mapping[str, object] | None,
    per_object_recipes: dict[str, PerObjectMeshRecipe] | None,
    size_fields: list[dict[str, object]],
    lower_bound_fields: list[dict[str, object]] | None = None,
    region_markers: list[dict[str, object]],
    build_mode: str,
    fallbacks_triggered: list[str],
    mesh_options: MeshOptions,
    selector_resolution: list[dict[str, object]] | None = None,
    boundary_layer_result: Mapping[str, object] | None = None,
    orphan_entities: list[dict[str, object]] | None = None,
    magnetic_submesh_signatures: list[dict[str, object]] | None = None,
    algorithm_3d_requested: int | None = None,
    algorithm_3d_effective: int | None = None,
    algorithm_3d_fallback_reason: str | None = None,
    realized_mesh: MeshData | None = None,
    geometry_object_ids: Mapping[str, str] | None = None,
    object_regions: list[dict[str, object]] | None = None,
    object_region_markers: list[dict[str, object]] | None = None,
) -> SharedDomainBuildReport:
    resolved = resolve_shared_domain_targets(
        geometries, hints,
        airbox_hmax=float(airbox.maximum_element_size) if airbox is not None and airbox.maximum_element_size is not None else None,
        airbox_hmin=(
            _coerce_positive_float(getattr(airbox, "minimum_element_size", None))
            if airbox is not None and getattr(airbox, "minimum_element_size", None) is not None
            else None
        ),
        airbox_growth_rate=(
            float(getattr(airbox, "grading_ratio", None))
            if airbox is not None and getattr(airbox, "grading_ratio", None) is not None
            else None
        ),
        mesh_workflow=mesh_workflow,
        per_object_recipes=per_object_recipes,
    )
    # Attach region markers to per-object targets using dataclass replace.
    per_object_targets: dict[str, ResolvedSharedObjectTarget] = dict(resolved.per_object)
    for region in region_markers:
        geometry_name = region.get("geometry_name")
        marker = region.get("marker")
        if isinstance(geometry_name, str) and geometry_name in per_object_targets:
            per_object_targets[geometry_name] = _dc_replace(
                per_object_targets[geometry_name],
                marker=int(marker) if isinstance(marker, (int, np.integer)) else None,
            )
    # degraded = True when topology/identity had to be simplified.  A retry
    # with another OCC tetrahedral algorithm preserves the conformal CAD path.
    non_degrading_fallbacks = {
        "conformal_occ_local_tet_optimization",
        "conformal_occ_delaunay_degenerate_retry_frontal",
        "conformal_occ_delaunay_degenerate_retry_hxt",
        "conformal_occ_hxt_degenerate_retry_delaunay",
        "conformal_occ_hxt_degenerate_retry_frontal",
        "shared_domain_degenerate_tetra_cleanup",
    }
    degraded = (
        any(fallback not in non_degrading_fallbacks for fallback in fallbacks_triggered)
        or build_mode == "concatenated_stl_fallback"
    )
    operation_statuses = _build_mesh_operation_statuses(
        geometries,
        mesh_options,
        airbox=airbox,
        build_mode=build_mode,
        fallbacks_triggered=fallbacks_triggered,
        selector_resolution=selector_resolution,
        boundary_layer_result=boundary_layer_result,
        mesh_workflow=mesh_workflow,
    )
    # Some semantic downgrades are reported by the operation planner rather
    # than by a low-level exception/fallback marker.  In particular, an
    # ArchWaveguide requested as swept/prism is deliberately realized through
    # the component-aware tetrahedral route.  Promote that explicit status to
    # the aggregate report so callers cannot treat the build as exact merely
    # because no exception was raised.
    degraded = degraded or any(
        status.kind == "swept_prism" and status.status == "fallback"
        for status in operation_statuses
    )
    if algorithm_3d_requested is None:
        algorithm_3d_requested = int(mesh_options.algorithm_3d)
    if algorithm_3d_effective is None or algorithm_3d_fallback_reason is None:
        resolved_algorithm, resolved_reason = resolve_effective_algorithm_3d(
            mesh_options,
            # A shared-domain airbox normally installs at least one background
            # field before the common option application.  Preserve that fact
            # in reports created by fallback/frozen paths as well.
            preexisting_field_ids=[1] if airbox is not None else None,
        )
        if algorithm_3d_effective is None:
            algorithm_3d_effective = int(resolved_algorithm)
        if algorithm_3d_fallback_reason is None:
            algorithm_3d_fallback_reason = resolved_reason
    thin_film_diagnostics = _build_thin_film_diagnostics(
        geometries,
        mesh_options,
        per_object_targets,
        default_hmax=float(hints.hmax),
        build_mode=build_mode,
        airbox=airbox,
        operation_statuses=operation_statuses,
    )
    # Match the field planner's precedence for scene patches and explicit Build/Compute input.
    raw_mesh_opts = (mesh_workflow or {}).get("mesh_options")
    patch = raw_mesh_opts.get("scene_problem_patch") if isinstance(raw_mesh_opts, Mapping) else None
    patched_regions = patch.get("object_regions") if isinstance(patch, Mapping) else None
    regions = patched_regions or object_regions or []

    region_outcomes: dict[str, dict[str, bool]] = {}
    for role, descriptors in (
        ("upper_target", size_fields or []),
        ("lower_bound", lower_bound_fields or []),
    ):
        for field_desc in descriptors:
            if not isinstance(field_desc, dict):
                continue
            params = field_desc.get("params")
            if not isinstance(params, dict) or params.get("Source") != "region_mesh_policy":
                continue
            region_id = params.get("RegionId")
            if not isinstance(region_id, str) or not region_id:
                continue
            region_outcomes.setdefault(region_id, {})[role] = (
                field_desc.get("_gmsh_status") == "applied"
            )

    authored_regions_count = realized_regions_count = 0
    marked_regions = {item["geometry_name"] for item in object_region_markers or []}
    for index, region in enumerate(regions):
        if not isinstance(region, Mapping) or not region.get("enabled", True):
            continue
        policy = region.get("mesh_policy") or {}
        upper = policy.get("maximum_element_size") is not None
        lower = any(policy.get(key) is not None for key in ("minimum_element_size", "hmin"))
        conformal = region.get("realization_policy") == "conformal"
        if not (upper or lower or conformal):
            continue
        authored_regions_count += 1
        region_id = str(region.get("region_id") or region.get("name") or f"{region.get('owner_object')}:{index}")
        outcomes = region_outcomes.get(region_id, {})
        if (
            (not upper or outcomes.get("upper_target", False))
            and (not lower or outcomes.get("lower_bound", False))
            and (not conformal or region_id in marked_regions)
        ):
            realized_regions_count += 1

    size_fields_realized = _realized_size_field_report(
        size_fields,
        lower_bound_fields=lower_bound_fields,
    )
    if realized_mesh is not None and any(row.get("rule_id") for row in size_fields_realized):
        from ..mesh_diagnostics import measure_hits

        size_fields_realized = measure_hits(
            realized_mesh, size_fields_realized, geometry_object_ids=geometry_object_ids,
            region_markers=region_markers, object_region_markers=object_region_markers or [],
            object_regions=regions,
        )
        for row in size_fields_realized:
            target = row.get("resolved_target") or {}
            if target.get("kind") != "pair" or row.get("reason") in ("disabled", "excluded"):
                continue
            if "center" in target and row.get("pair_components") != 1:
                reason = (row.get("measurement") or {}).get("reason") or row["status"]
                raise ValueError(
                    f"Pair anchor '{row.get('rule_name') or row['id']}' resolved to "
                    f"{row.get('pair_components', 'unknown')} components ({reason}), "
                    "rebind the pair or resolve the gap with a finer Tet4 mesh"
                )
            if target.get("shared_only") and row["status"] == "applied" and not row.get("pair_components"):
                raise ValueError("Material pair lacks a verified shared Tet4 interface, rebind the pair")
    return SharedDomainBuildReport(
        build_mode=build_mode,
        fallbacks_triggered=list(fallbacks_triggered),
        effective_airbox_target=resolved.airbox,
        effective_per_object_targets=per_object_targets,
        region_markers=[dict(region) for region in region_markers],
        object_region_markers=list(object_region_markers or []),
        used_size_field_kinds=_unique_size_field_kinds(
            [*(size_fields or []), *(lower_bound_fields or [])]
        ),
        size_fields_realized=size_fields_realized,
        operation_statuses=operation_statuses,
        thin_film_diagnostics=thin_film_diagnostics,
        magnetic_submesh_signatures=[
            dict(signature) for signature in magnetic_submesh_signatures or []
        ],
        selector_resolution=[dict(item) for item in selector_resolution or []],
        orphan_entities=[dict(item) for item in orphan_entities or []],
        algorithm_3d_requested=algorithm_3d_requested,
        algorithm_3d_effective=algorithm_3d_effective,
        algorithm_3d_fallback_reason=algorithm_3d_fallback_reason,
        degraded=degraded,
        authored_regions_count=authored_regions_count,
        realized_regions_count=realized_regions_count,
    )


def _realized_size_field_report(
    size_fields: list[dict[str, object]],
    *,
    lower_bound_fields: list[dict[str, object]] | None = None,
) -> list[dict[str, object]]:
    realized: list[dict[str, object]] = []
    descriptors = [
        ("upper_target", f"sf{index}", field_desc)
        for index, field_desc in enumerate(size_fields or [], start=1)
    ] + [
        ("lower_bound", f"lb{index}", field_desc)
        for index, field_desc in enumerate(lower_bound_fields or [], start=1)
    ]
    for role, field_id, field_desc in descriptors:
        if not isinstance(field_desc, dict):
            continue
        kind = field_desc.get("kind")
        params = field_desc.get("params")
        if not isinstance(kind, str):
            continue
        if kind == "CadSelection":
            if not field_desc.get("_cad_hits"):
                raise ValueError("CAD selection was not realized on a conformal OCC mesh")
            # Keep each row bounded, even when the authored include list is long.
            for i, hit in enumerate(field_desc["_cad_hits"]):
                realized.append(dict(
                    id=f"{field_id}.{i}", role=role, kind=kind, target=field_desc["owner"],
                    params={k: v for k, v in params.items() if k != "Shape"},
                    **{k: field_desc[k] for k in ("rule_id", "rule_name", "owner", "owner_object_id",
                                                "source", "origin", "field_origin") if k in field_desc},
                    **hit,
                ))
            continue
        if not isinstance(params, dict):
            params = {
                k: v
                for k, v in field_desc.items()
                if k not in {"kind", "source"} and not k.startswith("_")
            }
        target = (
            params.get("GeometryName")
            or params.get("target")
            or params.get("object_id")
            or params.get("InterfaceId")
        )
        realized.append(
            {
                "id": field_id,
                **{key: field_desc[key] for key in (
                    "rule_id", "rule_name", "hit_id", "owner", "resolved_target",
                    "origin", "field_origin", "owner_object_id",
                    "expected_hits", "excluded_hits", "restriction",
                ) if key in field_desc},
                "role": role,
                "kind": kind,
                "target": str(target) if target is not None else None,
                "status": str(field_desc.get("_gmsh_status", "requested")),
                "source": str(
                    field_desc.get("source")
                    or params.get("Source", "scene_config")
                ),
                "reason": (
                    str(field_desc.get("_gmsh_reason"))
                    if field_desc.get("_gmsh_reason") is not None
                    else None
                ),
                "gmsh_field_id": field_desc.get("_gmsh_field_id"),
                "params": dict(params),
            }
        )
    return realized


_ALGORITHM_3D_NAMES = {
    1: "Delaunay",
    4: "Frontal",
    7: "MMG3D",
    9: "R-tree",
    10: "HXT",
}


def _algorithm_3d_name(value: int | None) -> str | None:
    if value is None:
        return None
    return _ALGORITHM_3D_NAMES.get(int(value), f"Gmsh Algorithm3D {int(value)}")


def _requested_swept_method(opts: MeshOptions) -> str | None:
    strategy = opts.mesh_strategy
    if strategy in {"swept_prism", "swept_hex"}:
        return strategy
    if strategy in {"free_tetrahedral", "thin_film_tetrahedral"}:
        return None
    if opts.through_thickness_elements is not None and opts.through_thickness_elements > 0:
        return "swept_prism"
    return None


def _requested_thin_film_method(opts: MeshOptions) -> str | None:
    return (
        "thin_film_tetrahedral"
        if opts.mesh_strategy == "thin_film_tetrahedral"
        else None
    )


def _shared_domain_swept_fallback_reason(
    geometries: list[Geometry],
    airbox: AirboxOptions | None,
    build_mode: str,
) -> str | None:
    if build_mode == "conformal_occ_multi_object_mixed":
        return None
    geometry_count = len(geometries)
    if (
        geometry_count == 1
        and isinstance(geometries[0], ArchWaveguide)
        and build_mode in {"component_aware", "concatenated_stl_fallback"}
    ):
        # The shared-domain STL/component routes always ask Gmsh for a
        # tetrahedral volume mesh.  An ArchWaveguide may be sweepable as a
        # thin ribbon, but it is not realized as a native prism6 in these
        # routes.  Keep the downgrade explicit so a requested
        # ``swept_prism`` cannot be mistaken for a strict prism realization.
        return (
            "ArchWaveguide swept request is realized by layered surface-"
            "constrained tetrahedra; prism6 topology is not preserved"
        )
    if (
        geometry_count == 1
        and isinstance(geometries[0], Box)
        and build_mode in {
            "single_geometry_geo_mixed",
            "swept_hex_mixed_shared_domain",
            "swept_hex_pure_shared_domain",
            "pure_prism_extruded_shared_domain",
        }
    ):
        return None
    if airbox is not None:
        return "airbox combined-domain swept workflow is not implemented"
    if geometry_count > 1:
        return "multi-object shared-domain swept workflow is not implemented"
    if build_mode in {"component_aware", "concatenated_stl_fallback"}:
        return "component shared-domain workflow uses free tetrahedral meshing"
    return None


def _shared_domain_swept_actual_method(geometry: Geometry, build_mode: str, requested: str) -> str:
    if isinstance(geometry, ArchWaveguide) and build_mode in {
        "component_aware",
        "concatenated_stl_fallback",
    }:
        return "layered_surface_tetrahedral"
    if build_mode in {"swept_hex_mixed_shared_domain", "swept_hex_pure_shared_domain"}:
        return "swept_hex"
    if build_mode in {"single_geometry_geo_mixed", "pure_prism_extruded_shared_domain"}:
        return "swept_prism"
    return requested


def _airbox_shape_status(
    airbox: AirboxOptions | None,
    build_mode: str,
) -> MeshOperationStatus | None:
    if airbox is None:
        return None
    requested_shape = str(getattr(airbox, "shape", "bbox") or "bbox").strip().lower()
    if requested_shape == "sphere" and build_mode in {
        "component_aware",
        "concatenated_stl_fallback",
    }:
        return MeshOperationStatus(
            kind="airbox_shape",
            scope="global",
            requested=True,
            status="degraded",
            requested_method="sphere",
            actual_method="bbox",
            reason="GEO shared-domain airbox path approximates spherical airbox with bbox geometry",
            details={"build_mode": build_mode},
        )
    return MeshOperationStatus(
        kind="airbox_shape",
        scope="global",
        requested=True,
        status="applied",
        requested_method=requested_shape,
        actual_method=requested_shape,
        details={"build_mode": build_mode},
    )


def _component_field_degradation_statuses(
    mesh_workflow: Mapping[str, object] | None,
    build_mode: str,
) -> list[MeshOperationStatus]:
    if build_mode != "concatenated_stl_fallback":
        return []
    raw_per_geometry = (
        mesh_workflow.get("per_geometry")
        if isinstance(mesh_workflow, Mapping)
        and isinstance(mesh_workflow.get("per_geometry"), list)
        else []
    )
    if not isinstance(raw_per_geometry, list):
        return []
    statuses: list[MeshOperationStatus] = []
    for entry in raw_per_geometry:
        if not isinstance(entry, Mapping):
            continue
        geometry_name = entry.get("geometry")
        if not isinstance(geometry_name, str) or not geometry_name.strip():
            continue
        has_edge_corner = any(
            entry.get(key) is not None
            for key in (
                "edge_hmax",
                "edge_maximum_element_size",
                "corner_hmax",
                "corner_maximum_element_size",
            )
        )
        if not has_edge_corner:
            continue
        statuses.append(
            MeshOperationStatus(
                kind="size_field",
                scope=geometry_name,
                requested=True,
                status="ignored",
                requested_method="component_edge_corner_refinement",
                actual_method=None,
                reason="requires_component_tags_unavailable_in_concatenated_stl_fallback",
                details={"build_mode": build_mode},
            )
        )
    return statuses


def _build_mesh_operation_statuses(
    geometries: list[Geometry],
    opts: MeshOptions,
    *,
    airbox: AirboxOptions | None,
    build_mode: str,
    fallbacks_triggered: list[str],
    selector_resolution: list[dict[str, object]] | None = None,
    boundary_layer_result: Mapping[str, object] | None = None,
    mesh_workflow: Mapping[str, object] | None = None,
) -> list[MeshOperationStatus]:
    statuses: list[MeshOperationStatus] = []

    if opts.optimize is not None:
        statuses.append(
            MeshOperationStatus(
                kind="optimizer",
                scope="global",
                requested=True,
                status="applied",
                requested_method=opts.optimize,
                actual_method=opts.optimize,
                details={"optimize_iters": int(opts.optimize_iters)},
            )
        )
    elif opts.optimize_iters > 0:
        statuses.append(
            MeshOperationStatus(
                kind="optimizer",
                scope="global",
                requested=True,
                status="skipped",
                requested_method=None,
                actual_method=None,
                reason="optimize_iters > 0 but no optimizer method is selected",
                details={"optimize_iters": int(opts.optimize_iters)},
            )
        )

    actual_algorithm, fallback_reason = resolve_effective_algorithm_3d(
        opts,
        # Shared-domain airbox construction installs its grading field before
        # this report is assembled.  Keep the report aligned with the actual
        # application-time decision even for frozen/fallback paths.
        preexisting_field_ids=[1] if airbox is not None else None,
    )
    resolved_controls = resolve_mesh_size_controls(opts)
    statuses.append(
        MeshOperationStatus(
            kind="algorithm_3d",
            scope="global",
            requested=True,
            status="fallback" if fallback_reason else "applied",
            requested_method=_algorithm_3d_name(opts.algorithm_3d),
            actual_method=_algorithm_3d_name(actual_algorithm),
            reason=fallback_reason,
            details={
                "size_field_count": len(opts.size_fields),
                "resolved_curvature_samples": int(
                    resolved_controls["resolved_size_from_curvature"]
                ),
                "resolved_narrow_region_count": int(
                    resolved_controls["resolved_narrow_regions"]
                ),
                "preexisting_background_field_count": 1 if airbox is not None else 0,
            },
        )
    )

    airbox_shape_status = _airbox_shape_status(airbox, build_mode)
    if airbox_shape_status is not None:
        statuses.append(airbox_shape_status)
    statuses.extend(_component_field_degradation_statuses(mesh_workflow, build_mode))

    boundary_layer_requested = opts.boundary_layer_count is not None or opts.boundary_layer_thickness is not None
    if boundary_layer_requested:
        boundary_layer_valid = (
            opts.boundary_layer_count is not None
            and opts.boundary_layer_count > 0
            and opts.boundary_layer_thickness is not None
            and opts.boundary_layer_thickness > 0.0
        )
        boundary_layer_has_explicit_targets = bool(
            opts.boundary_layer_target_surface_tags
        ) or bool(opts.boundary_layer_target_curve_tags)
        boundary_layer_has_requested_selectors = bool(
            opts.boundary_layer_target_surface_selectors
        ) or bool(
            opts.boundary_layer_target_curve_selectors
        )
        resolved_selector_tags = [
            tag
            for resolution in selector_resolution or []
            for tag in (
                resolution.get("resolved_tags")
                if isinstance(resolution.get("resolved_tags"), list)
                else []
            )
        ]
        boundary_layer_has_selector_targets = (
            boundary_layer_has_requested_selectors and bool(resolved_selector_tags)
        )
        boundary_layer_has_targets = (
            boundary_layer_has_explicit_targets or boundary_layer_has_selector_targets
        )
        boundary_layer_application_status = None
        boundary_layer_application_reason = None
        boundary_layer_application_field_id = None
        if isinstance(boundary_layer_result, Mapping):
            status_value = boundary_layer_result.get("status")
            if isinstance(status_value, str) and status_value:
                boundary_layer_application_status = status_value
            reason_value = boundary_layer_result.get("reason")
            if isinstance(reason_value, str) and reason_value:
                boundary_layer_application_reason = reason_value
            field_id_value = boundary_layer_result.get("field_id")
            if isinstance(field_id_value, (int, np.integer)):
                boundary_layer_application_field_id = int(field_id_value)

        boundary_layer_applied = boundary_layer_valid and boundary_layer_has_targets
        realized_status = "applied" if boundary_layer_applied else "ignored"
        actual_method = "gmsh_boundary_layer" if boundary_layer_applied else None
        reason = None
        if not boundary_layer_valid:
            reason = "boundary_layer_count and boundary_layer_thickness must both be positive"
        elif not boundary_layer_has_targets:
            reason = (
                "no boundary-layer selector resolved to target surfaces or curves"
                if boundary_layer_has_requested_selectors
                else "no explicit boundary-layer target surfaces or curves were provided"
            )
        elif boundary_layer_application_status in {"applied", "degraded", "ignored"}:
            realized_status = boundary_layer_application_status
            reason = boundary_layer_application_reason
            if realized_status == "applied":
                actual_method = "gmsh_boundary_layer"
            elif realized_status == "degraded":
                actual_method = "background_size_field"
            else:
                actual_method = None
        statuses.append(
            MeshOperationStatus(
                kind="boundary_layer",
                scope="global",
                requested=True,
                status=realized_status,
                requested_method="gmsh_boundary_layer",
                actual_method=actual_method,
                reason=reason,
                details={
                    "target_selector": (
                        "semantic_selectors"
                        if boundary_layer_has_selector_targets
                        else (
                            "explicit_surfaces_or_curves"
                            if boundary_layer_has_explicit_targets
                            else None
                        )
                    ),
                    "target_surface_tags": list(opts.boundary_layer_target_surface_tags or []),
                    "target_curve_tags": list(opts.boundary_layer_target_curve_tags or []),
                    "target_surface_selectors": [
                        dict(selector)
                        for selector in opts.boundary_layer_target_surface_selectors or []
                    ],
                    "target_curve_selectors": [
                        dict(selector)
                        for selector in opts.boundary_layer_target_curve_selectors or []
                    ],
                    "layer_count": opts.boundary_layer_count,
                    "first_layer_thickness": opts.boundary_layer_thickness,
                    "stretching": opts.boundary_layer_stretching or 1.2,
                    "gmsh_field_id": boundary_layer_application_field_id,
                    "experimental": True,
                },
            )
        )

    requested_swept = _requested_swept_method(opts)
    requested_thin_film = _requested_thin_film_method(opts)
    requested_sweep_direction = opts.sweep_direction or "auto"
    if build_mode == "conformal_occ_multi_object_mixed":
        raw_per_geo = (
            mesh_workflow.get("per_geometry")
            if isinstance(mesh_workflow, Mapping)
            and isinstance(mesh_workflow.get("per_geometry"), list)
            else []
        )
        per_geo_by_name: dict[str, Mapping[str, object]] = {}
        for entry in raw_per_geo:
            if not isinstance(entry, Mapping):
                continue
            for key_field in ("geometry", "object_id", "geometry_name", "name"):
                raw_k = entry.get(key_field)
                if isinstance(raw_k, str) and raw_k.strip():
                    per_geo_by_name[raw_k.strip()] = entry
        for geometry in geometries:
            scope = str(getattr(geometry, "geometry_name", type(geometry).__name__))
            entry = per_geo_by_name.get(scope)
            if entry is None:
                for k, cand in per_geo_by_name.items():
                    if k == scope or scope.endswith(f":{k}") or k.endswith(f":{scope}"):
                        entry = cand
                        break
            is_custom = (
                entry is not None
                and str(entry.get("mode", "")).strip().lower() != "inherit"
            )
            strat = (
                str(entry.get("mesh_strategy")).strip().lower()
                if is_custom and isinstance(entry.get("mesh_strategy"), str) and str(entry.get("mesh_strategy")).strip()
                else (str(opts.mesh_strategy).strip().lower() if opts.mesh_strategy else "free_tetrahedral")
            )
            sweepability = classify_sweepability(geometry)
            req_dir = (
                str(entry.get("sweep_direction")).strip().lower()
                if is_custom and isinstance(entry.get("sweep_direction"), str) and str(entry.get("sweep_direction")).strip()
                else requested_sweep_direction
            )
            resolved_dir = (
                req_dir
                if req_dir in {"x", "y", "z"}
                else ("xyz"[sweepability.thin_axis] if sweepability.thin_axis is not None else None)
            )
            n_layers = (
                entry.get("through_thickness_elements")
                if is_custom and entry.get("through_thickness_elements") is not None
                else opts.through_thickness_elements
            )
            if strat in {"swept_hex", "swept_prism"}:
                statuses.append(
                    MeshOperationStatus(
                        kind="swept_prism",
                        scope=scope,
                        requested=True,
                        status="applied",
                        requested_method=strat,
                        actual_method=strat,
                        details={
                            "build_mode": build_mode,
                            "through_thickness_elements": n_layers,
                            "requested_sweep_direction": req_dir,
                            "resolved_sweep_direction": resolved_dir,
                        },
                    )
                )
            elif strat == "thin_film_tetrahedral":
                statuses.append(
                    MeshOperationStatus(
                        kind="thin_film",
                        scope=scope,
                        requested=True,
                        status="applied",
                        requested_method="thin_film_tetrahedral",
                        actual_method="feature_aware_tetrahedral",
                        details={
                            "build_mode": build_mode,
                            "through_thickness_elements": n_layers,
                            "requested_sweep_direction": req_dir,
                            "resolved_sweep_direction": resolved_dir,
                            "airbox_present": airbox is not None,
                        },
                    )
                )
        return statuses
    if requested_thin_film is not None:
        exact_box_layers = build_mode == "single_geometry_geo_layered_box"
        for geometry in geometries:
            sweepability = classify_sweepability(geometry)
            scope = getattr(geometry, "geometry_name", type(geometry).__name__)
            exact_ring_layers = (
                build_mode == "single_geometry_geo_ring"
                and _supports_scoped_layer_partitioned_box(
                    geometry,
                    airbox=airbox,
                )
            )
            scoped_layer_partitioning = (
                (exact_box_layers or exact_ring_layers)
                and _has_component_scoped_size_fields(opts)
                and _supports_scoped_layer_partitioned_box(
                    geometry,
                    airbox=airbox,
                )
            )
            expected_layer_partitions = int(opts.through_thickness_elements or 6)
            layer_plane_proof = next(
                (
                    config.get(_SCOPED_LAYER_PLANE_PROOF_KEY)
                    for config in [*opts.size_fields, *opts.lower_bound_fields]
                    if isinstance(config, Mapping)
                    and isinstance(config.get(_SCOPED_LAYER_PLANE_PROOF_KEY), Mapping)
                ),
                None,
            )
            layer_planes_realized = (
                scoped_layer_partitioning
                and isinstance(layer_plane_proof, Mapping)
                and layer_plane_proof.get("_verification_token")
                is _SCOPED_LAYER_PLANE_PROOF_TOKEN
                and layer_plane_proof.get("verification") == "passed"
                and layer_plane_proof.get("geometry_name") == str(scope)
                and layer_plane_proof.get("requested_layer_partitions")
                == expected_layer_partitions
                and layer_plane_proof.get("resolved_layer_partitions")
                == expected_layer_partitions
                and layer_plane_proof.get("exact_plane_count")
                == expected_layer_partitions + 1
                and layer_plane_proof.get("all_magnetic_nodes_on_requested_planes") is True
                and layer_plane_proof.get("no_magnetic_tetrahedra_cross_requested_planes") is True
                and isinstance(layer_plane_proof.get("layer_planes_m"), list)
                and len(layer_plane_proof["layer_planes_m"])
                == expected_layer_partitions + 1
            )
            statuses.append(
                MeshOperationStatus(
                    kind="thin_film",
                    scope=str(scope),
                    requested=True,
                    status=(
                        ("applied" if layer_planes_realized else "requested")
                        if scoped_layer_partitioning
                        else (
                            "applied"
                            if exact_box_layers
                            or exact_ring_layers
                            or sweepability.sweepable
                            else "skipped"
                        )
                    ),
                    requested_method=requested_thin_film,
                    actual_method=(
                        "geo_layer_partitioned_tetrahedral" if scoped_layer_partitioning else
                        ("geo_layered_tetrahedral" if exact_box_layers else
                         ("feature_aware_tetrahedral" if sweepability.sweepable else "free_tetrahedral"))
                    ),
                    reason=(
                        None
                        if exact_box_layers or exact_ring_layers or sweepability.sweepable
                        else sweepability.reason
                    ),
                    details={
                        "build_mode": build_mode,
                        "through_thickness_elements": opts.through_thickness_elements,
                        "requested_sweep_direction": requested_sweep_direction,
                        "resolved_sweep_direction": (
                            "z" if exact_box_layers or exact_ring_layers else
                            ("xyz"[sweepability.thin_axis] if sweepability.thin_axis is not None else None)
                        ),
                        "airbox_present": airbox is not None,
                        **(
                            {
                                "resolved_layer_partitions": (
                                    layer_plane_proof["resolved_layer_partitions"]
                                    if layer_planes_realized
                                    else None
                                ),
                                "resolved_layer_planes_m": (
                                    list(layer_plane_proof["layer_planes_m"])
                                    if layer_planes_realized
                                    else None
                                ),
                                "layer_planes_realized": bool(layer_planes_realized),
                                "layer_plane_verification": (
                                    "verified" if layer_planes_realized else "pending"
                                ),
                                "layer_mesh_mode": "unstructured_tetrahedra_per_layer_volume",
                            }
                            if scoped_layer_partitioning
                            else {}
                        ),
                    },
                )
            )
    if requested_swept is not None:
        fallback_reason = _shared_domain_swept_fallback_reason(
            geometries, airbox, build_mode
        )
        for geometry in geometries:
            sweepability = classify_sweepability(geometry)
            scope = getattr(geometry, "geometry_name", type(geometry).__name__)
            if not sweepability.sweepable:
                statuses.append(
                    MeshOperationStatus(
                        kind="swept_prism",
                        scope=str(scope),
                        requested=True,
                        status="skipped",
                        requested_method=requested_swept,
                        actual_method="free_tetrahedral",
                        reason=sweepability.reason,
                        details={
                            "build_mode": build_mode,
                            "requested_sweep_direction": requested_sweep_direction,
                            "resolved_sweep_direction": None,
                        },
                    )
                )
            elif fallback_reason is not None:
                statuses.append(
                    MeshOperationStatus(
                        kind="swept_prism",
                        scope=str(scope),
                        requested=True,
                        status="fallback",
                        requested_method=requested_swept,
                        actual_method="free_tetrahedral",
                        reason=fallback_reason,
                        details={
                            "build_mode": build_mode,
                            "fallbacks_triggered": list(fallbacks_triggered),
                            "through_thickness_elements": opts.through_thickness_elements,
                            "requested_sweep_direction": requested_sweep_direction,
                            "resolved_sweep_direction": (
                                "xyz"[sweepability.thin_axis]
                                if sweepability.thin_axis is not None
                                else None
                            ),
                        },
                    )
                )
            else:
                resolved_dir = (
                    requested_sweep_direction
                    if requested_sweep_direction in {"x", "y", "z"}
                    else (
                        "xyz"[sweepability.thin_axis]
                        if sweepability.thin_axis is not None
                        else None
                    )
                )
                statuses.append(
                    MeshOperationStatus(
                        kind="swept_prism",
                        scope=str(scope),
                        requested=True,
                        status="applied",
                        requested_method=requested_swept,
                        actual_method=_shared_domain_swept_actual_method(
                            geometry,
                            build_mode,
                            requested_swept,
                        ),
                        details={
                            "build_mode": build_mode,
                            "through_thickness_elements": opts.through_thickness_elements,
                            "requested_sweep_direction": requested_sweep_direction,
                            "resolved_sweep_direction": resolved_dir,
                        },
                    )
                )
    return statuses


def _actual_mesh_method_for_geometry(
    geometry_name: str,
    *,
    requested_swept: str | None,
    requested_thin_film: str | None = None,
    operation_statuses: list[MeshOperationStatus],
) -> str:
    for status in operation_statuses:
        if status.scope == geometry_name and status.kind in {"swept_prism", "thin_film"}:
            if status.actual_method:
                return status.actual_method
    if requested_thin_film is not None:
        return "feature_aware_tetrahedral"
    if requested_swept is None:
        return "free_tetrahedral"
    return "free_tetrahedral"


def _build_thin_film_diagnostics(
    geometries: list[Geometry],
    opts: MeshOptions,
    per_object_targets: dict[str, ResolvedSharedObjectTarget],
    *,
    default_hmax: float,
    build_mode: str,
    airbox: AirboxOptions | None,
    operation_statuses: list[MeshOperationStatus],
) -> list[ThinFilmDiagnostic]:
    diagnostics: list[ThinFilmDiagnostic] = []
    requested_swept = _requested_swept_method(opts)
    requested_thin_film = _requested_thin_film_method(opts)
    swept_fallback_scopes = {
        status.scope
        for status in operation_statuses
        if status.kind in {"swept_prism", "thin_film"} and status.status == "fallback"
    }
    for geometry in geometries:
        name = getattr(geometry, "geometry_name", type(geometry).__name__)
        sweepability = classify_sweepability(geometry)
        if not sweepability.sweepable and sweepability.thickness is None:
            continue
        target = per_object_targets.get(str(name))
        hmax = target.hmax if target is not None and target.hmax is not None else default_hmax
        thickness = sweepability.thickness
        lateral_size: float | None = None
        if thickness is not None and sweepability.aspect_ratio is not None:
            lateral_size = thickness * sweepability.aspect_ratio
        estimated_layers = (
            max(1, int(math.floor(thickness / hmax)))
            if thickness is not None and hmax is not None and hmax > 0
            else None
        )
        hmax_ratio = (
            hmax / thickness
            if hmax is not None and thickness is not None and thickness > 0
            else None
        )
        actual_method = _actual_mesh_method_for_geometry(
            str(name),
            requested_swept=requested_swept,
            requested_thin_film=requested_thin_film,
            operation_statuses=operation_statuses,
        )
        warnings: list[str] = []
        if opts.through_thickness_elements is not None and opts.through_thickness_elements < 4:
            warnings.append("requested through-thickness layer count is below 4")
        layer_planes_are_realized = actual_method in {
            "geo_layered_tetrahedral",
            "geo_layer_partitioned_tetrahedral",
            "swept_prism",
            "swept_hex",
            "swept_hex_mixed_shared_domain",
            "swept_hex_pure_shared_domain",
            "pure_prism_extruded_shared_domain",
            "conformal_occ_multi_object_mixed",
        }
        if not layer_planes_are_realized and estimated_layers is not None and estimated_layers < 4:
            warnings.append("estimated layers from maximum element size across thickness is below 4")
        if not layer_planes_are_realized and hmax_ratio is not None and hmax_ratio > 0.5:
            warnings.append("maximum element size is too large relative to thin-film thickness")
        if opts.smoothing_steps == 0:
            warnings.append("smoothing is disabled for a thin-film mesh")
        if (
            sweepability.sweepable
            and actual_method == "free_tetrahedral"
            and requested_thin_film is None
        ):
            warnings.append("thin-film object is using free tetrahedral meshing")
        if str(name) in swept_fallback_scopes:
            if requested_thin_film is not None and actual_method == "free_tetrahedral":
                warnings.append(
                    "requested layered thin-film tetrahedral meshing fell back to free "
                    "tetrahedral; requested through-thickness layer planes were not realized"
                )
            else:
                warnings.append("requested swept/prism meshing fell back to free tetrahedral")
        if not warnings and not sweepability.sweepable:
            continue
        diagnostics.append(
            ThinFilmDiagnostic(
                geometry_name=str(name),
                scope=str(name),
                is_thin_film=bool(sweepability.sweepable),
                thickness=thickness,
                lateral_size=lateral_size,
                aspect_ratio=sweepability.aspect_ratio,
                requested_layers=opts.through_thickness_elements,
                estimated_layers_from_hmax=estimated_layers,
                hmax_to_thickness_ratio=hmax_ratio,
                requested_method=requested_thin_film or requested_swept,
                actual_method=actual_method,
                warnings=warnings,
            )
        )
    return diagnostics


def _emit_shared_domain_mesh_summary(
    mesh: MeshData,
    region_markers: list[dict[str, object]],
    *,
    requested_airbox_hmax: float | None = None,
    requested_hmax_by_geometry: Mapping[str, float | None] | None = None,
) -> None:
    emit_progress(
        "Total mesh: "
        f"{mesh.elements.shape[0]} tetrahedra, {mesh.nodes.shape[0]} nodes, "
        f"{mesh.boundary_faces.shape[0]} boundary faces"
    )
