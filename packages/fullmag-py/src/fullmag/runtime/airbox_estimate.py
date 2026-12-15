"""Read-only airbox and mesh target estimation for a serialized SceneDocument."""

from __future__ import annotations

from collections.abc import Mapping
from copy import deepcopy
from math import isfinite
from numbers import Real
from pathlib import Path
from typing import Any

from fullmag.model import BackendTarget
from fullmag.runtime.script_builder.direct_problem import materialize_loaded_problem


def _without_manual_dimensions(value: object, include_mesh_proposal: bool) -> object:
    if not isinstance(value, dict):
        return value
    result = dict(value)
    had_manual_dimensions = result.get("size") is not None or result.get("center") is not None
    result.pop("size", None)
    result.pop("center", None)
    if had_manual_dimensions:
        result["mode"] = "auto"
    if include_mesh_proposal:
        # Match the automatic policy applied by the Inspector. Preserve padding and hmin.
        for key in ("airbox_hmax", "maximum_element_size", "hmax", "airbox_growth_rate", "growth_rate",
                    "airbox_grading", "airbox_curvature_factor", "curvature_factor",
                    "airbox_narrow_region_resolution", "narrow_region_resolution"):
            result.pop(key, None)
    return result


def _validate_result(result: object) -> dict[str, object]:
    if not isinstance(result, Mapping):
        raise ValueError("airbox estimator returned an invalid result")
    bounds = result.get("bounds_m")
    if (
        not isinstance(bounds, (list, tuple))
        or len(bounds) != 2
        or any(not isinstance(point, (list, tuple)) or len(point) != 3 for point in bounds)
    ):
        raise ValueError("airbox estimate bounds_m must contain two xyz vectors")
    normalized_bounds: list[list[float]] = []
    for point in bounds:
        vector = []
        for value in point:
            if isinstance(value, bool) or not isinstance(value, Real) or not isfinite(float(value)):
                raise ValueError("airbox estimate bounds_m must be finite numbers")
            vector.append(float(value))
        normalized_bounds.append(vector)
    converged = result.get("converged")
    if not isinstance(converged, bool):
        raise ValueError("airbox estimate converged must be a boolean")
    maximum_ratio = result.get("maximum_ratio")
    if maximum_ratio is not None:
        if isinstance(maximum_ratio, bool) or not isinstance(maximum_ratio, Real) or not isfinite(float(maximum_ratio)):
            raise ValueError("airbox estimate maximum_ratio must be a finite number or null")
        maximum_ratio = float(maximum_ratio)
    return {
        "bounds_m": normalized_bounds,
        "converged": converged,
        "maximum_ratio": maximum_ratio,
        **({"mesh_proposal": result["mesh_proposal"]} if "mesh_proposal" in result else {}),
    }


def estimate_airbox_from_scene(
    scene_document: Mapping[str, Any],
    *,
    source_root: str | Path | None = None,
    include_mesh_proposal: bool = False,
) -> dict[str, object]:
    """Estimate replacement airbox bounds without executing user Python or solving the study."""
    if not isinstance(scene_document, Mapping):
        raise ValueError("SceneDocument must be a JSON object")
    scene = deepcopy(dict(scene_document))
    study_value = scene.get("study")
    study = dict(study_value) if isinstance(study_value, Mapping) else {}

    requested_backend = str(
        study.get("requested_backend", study.get("backend", "auto"))
    ).strip().lower()
    if requested_backend in {BackendTarget.FDM.value, BackendTarget.HYBRID.value}:
        raise ValueError("airbox dimension estimate requires an FEM-compatible backend")

    automatic_value = study.get("automatic_mesh")
    if automatic_value is not None and not isinstance(automatic_value, Mapping):
        raise ValueError("SceneDocument.study.automatic_mesh must be an object")
    automatic = dict(automatic_value) if isinstance(automatic_value, Mapping) else {}
    airbox_value = automatic.get("airbox")
    if airbox_value is None or airbox_value is False:
        airbox_options: dict[str, object] = {}
    elif isinstance(airbox_value, Mapping):
        airbox_options = dict(airbox_value)
    else:
        raise ValueError("SceneDocument.study.automatic_mesh.airbox must be an object")

    study["automatic_mesh"] = {"airbox": airbox_options}
    if include_mesh_proposal:
        for key in ("body_object_ids", "forced_body_object_ids"):
            if automatic.get(key):
                study["automatic_mesh"][key] = automatic[key]
    if "universe_mesh" in study:
        study["universe_mesh"] = _without_manual_dimensions(study["universe_mesh"], include_mesh_proposal)
    scene["study"] = study
    if "universe" in scene:
        scene["universe"] = _without_manual_dimensions(scene["universe"], include_mesh_proposal)

    resolved_root = Path(source_root).resolve() if source_root is not None else Path.cwd().resolve()
    loaded = materialize_loaded_problem(
        scene,
        source_root=resolved_root,
        lightweight_assets=True,
        include_authored_stages=False,
        include_legacy_relax_stages=False,
        load_pinned_mesh=False,
    )
    result = loaded.problem.to_ir(
        requested_backend=BackendTarget.FEM,
        source_root=resolved_root,
        _airbox_estimate_only=True,
        _airbox_mesh_proposal=include_mesh_proposal,
    )
    return _validate_result(result)


def _remap_region_markers_to_object_ids(
    markers: Any,
    geom_to_object_id: Mapping[str, str],
) -> list[dict[str, Any]]:
    remapped: list[dict[str, Any]] = []
    for entry in markers:
        if isinstance(entry, Mapping):
            item = dict(entry)
            name = item.get("geometry_name")
            if isinstance(name, str) and name in geom_to_object_id:
                item["geometry_name"] = geom_to_object_id[name]
            remapped.append(item)
        else:
            remapped.append(entry)
    return remapped


def realize_automatic_domain_mesh_from_scene(
    scene_document: Mapping[str, Any],
    *,
    source_root: str | Path | None = None,
) -> tuple[Any, list[dict[str, Any]], dict[str, Any]]:
    """Build the shared-domain FEM mesh via ``realize_automatic_mesh`` from a SceneDocument."""
    if not isinstance(scene_document, Mapping):
        raise ValueError("SceneDocument must be a JSON object")
    scene = deepcopy(dict(scene_document))
    study_value = scene.get("study")
    study = dict(study_value) if isinstance(study_value, Mapping) else {}
    requested_backend = str(
        study.get("requested_backend", study.get("backend", "auto"))
    ).strip().lower()
    if requested_backend in {BackendTarget.FDM.value, BackendTarget.HYBRID.value}:
        raise ValueError("automatic FEM mesh requires an FEM-compatible backend")
    resolved_root = Path(source_root).resolve() if source_root is not None else Path.cwd().resolve()
    loaded = materialize_loaded_problem(
        scene,
        source_root=resolved_root,
        lightweight_assets=True,
        include_authored_stages=False,
        include_legacy_relax_stages=False,
        load_pinned_mesh=False,
    )
    domain_mesh, region_markers, build_report = loaded.problem.to_ir(
        requested_backend=BackendTarget.FEM,
        source_root=resolved_root,
        _realize_automatic_mesh_only=True,
    )
    report_payload = (
        dict(build_report.to_dict())
        if callable(getattr(build_report, "to_dict", None))
        else dict(build_report)
    )
    geom_to_object_id = loaded.problem._geometry_object_ids()
    remapped_region_markers = _remap_region_markers_to_object_ids(
        region_markers,
        geom_to_object_id,
    )
    if isinstance(report_payload.get("region_markers"), list):
        report_payload["region_markers"] = _remap_region_markers_to_object_ids(
            report_payload["region_markers"],
            geom_to_object_id,
        )
    return domain_mesh, remapped_region_markers, report_payload
