"""Geometry, bounds, meshing, universe, domain frame, and initial-state extractors."""

from __future__ import annotations

from collections.abc import Mapping
import copy
import math
from pathlib import Path
import re

from fullmag.init.magnetization import (
    RandomMagnetization,
    SampledMagnetization,
    UniformMagnetization,
)
from fullmag.init.state_io import infer_magnetization_state_format
from fullmag.init.textures import PresetTexture
from fullmag.model.discretization import FEM
from fullmag.model.domain_frame import (
    build_domain_frame,
    geometry_bounds as shared_geometry_bounds,
)
from fullmag.model.energy import BulkDMI, InterfacialDMI, RotatedInterfacialDMI
from fullmag.model.geometry import (
    ANTENNA_LAYOUT_TYPES,
    ArchWaveguide,
    Array3D,
    Box,
    Cone,
    Cylinder,
    Difference,
    Ellipse,
    Ellipsoid,
    ImportedGeometry,
    Intersection,
    PolygonPrism,
    SinWaveguide,
    SlicePlane,
    Torus,
    Transform,
    Translate,
    Union,
    Woodpile,
    WrinkleShell,
    Xor,
)
from fullmag.model.problem import Problem
from fullmag.model.structure import Ferromagnet
from fullmag.runtime.script_builder.extractors.extract_physics import (
    _finite_number,
    _magnet_dmi,
    _magnet_interfacial_dmi_normal,
    _magnet_interfacial_dmi_normal_field,
    _normalize_mapping,
    _normalize_unit_vec3,
    _number_or_none,
    _optional_vec3,
    _problem_has_demag,
    _problem_has_exchange,
    _text_number,
)
from fullmag.runtime.script_builder.authoring_doc import (
    PinnedFemMeshSourceOutsideRoot,
)
from fullmag.runtime.script_builder.statement_ir import (
    DEFAULT_STYLE,
    format_compact_roundtrip,
    format_number,
    format_string,
)


def _py_number(value: float) -> str:
    return format_number(value, exact=False, context="numeric literal")


def _py_repr(value: str) -> str:
    return format_string(value, style=DEFAULT_STYLE)


def _text_transition_distance(value: object) -> str:
    numeric = _number_or_none(value)
    if numeric is not None:
        return _py_number(numeric)
    if isinstance(value, str):
        return value.strip()
    return ""


def _render_mesh_size_literal(value: object) -> str | None:
    if isinstance(value, (int, float)):
        return format_compact_roundtrip(float(value))
    if isinstance(value, str):
        stripped = value.strip()
        if not stripped:
            return None
        if stripped == "auto":
            return _py_repr("auto")
        try:
            return format_compact_roundtrip(float(stripped))
        except ValueError:
            return None
    return None


def _text_mesh_size(value: object) -> str:
    rendered = _render_mesh_size_literal(value)
    if rendered is None:
        return ""
    if rendered.startswith('"') and rendered.endswith('"'):
        return rendered[1:-1]
    return rendered


def _universe_feature_refinement_kwargs(universe: Mapping[str, object]) -> dict[str, float]:
    """Air curvature / narrow-gap controls of note 0107 as ``study.universe.mesh`` kwargs."""
    result: dict[str, float] = {}
    for key in ("curvature_factor", "narrow_region_resolution"):
        numeric = _finite_number(universe.get(f"airbox_{key}"))
        if numeric is None:
            numeric = _finite_number(universe.get(key))
        if numeric is not None:
            result[key] = numeric
    return result


def _script_api_surface(
    problem: Problem,
    *,
    overrides: dict[str, object] | None = None,
) -> str:
    runtime_metadata = _normalize_mapping(problem.runtime_metadata)
    surface = runtime_metadata.get("script_api_surface")
    overrides = overrides or {}
    if "execution_profile" in runtime_metadata:
        return "study"
    if "compute_resources" in runtime_metadata:
        return "study"
    if runtime_metadata.get("output_storage") is not None or overrides.get("output_storage") is not None:
        return "study"
    couplings_override = (overrides or {}).get("couplings")
    monitors_override = (overrides or {}).get("planar_monitors")
    rotated_dmi_override = (overrides or {}).get("rotated_interfacial_dmi")
    # Rotated interfacial DMI is a study-level term in the public API.  A
    # legacy ``fm.Problem``/``problem`` entry point can still author it
    # directly, so promote that flat source to the canonical study surface
    # instead of rendering an invalid ``fm.terms`` call (or dropping it).
    has_rotated_dmi = any(
        isinstance(term, RotatedInterfacialDMI) for term in problem.energy
    ) or _number_or_none(rotated_dmi_override) is not None or (
        overrides.get("rotated_interfacial_dmi_object_ids") is not None
    )
    if problem.couplings or (
        isinstance(couplings_override, list) and len(couplings_override) > 0
    ) or problem.monitors or (
        isinstance(monitors_override, list) and len(monitors_override) > 0
    ) or has_rotated_dmi:
        return "study"
    has_mechanics_dsl = (
        bool(problem.elasticity_modules)
        or bool(problem.magnetoelastic_modules)
        or bool(problem.piezoelectric_modules)
        or bool(problem.electric_bcs)
        or bool(problem.acoustic_drives)
        or bool(problem.mechanical_bcs)
        or bool(problem.mechanical_interfaces)
        or bool(problem.mechanical_loads)
        or any(role == "solid" for role in problem.auxiliary_geometry_roles.values())
        or any(
            isinstance(overrides.get(key), list) and len(overrides[key]) > 0  # type: ignore[arg-type]
            for key in (
                "elasticity_modules",
                "magnetoelastic_modules",
                "piezoelectric_modules",
                "electric_bcs",
                "acoustic_drives",
                "mechanical_bcs",
                "mechanical_interfaces",
                "mechanical_loads",
            )
        )
        or (
            isinstance(overrides.get("geometries"), list)
            and any(
                isinstance(entry, Mapping) and str(entry.get("role") or "").lower() == "solid"
                for entry in overrides["geometries"]  # type: ignore[union-attr]
            )
        )
    )
    if has_mechanics_dsl:
        return "study"
    constraints_override = overrides.get("magnetization_constraints")
    if bool(problem._collect_magnetization_constraints()) or (
        isinstance(constraints_override, list) and len(constraints_override) > 0
    ):
        return "study"
    return "study" if surface == "study" else "flat"


def _export_initial_state(problem: Problem) -> dict[str, object] | None:
    if len(problem.magnets) != 1:
        return None
    magnet = problem.magnets[0]
    if not isinstance(magnet.m0, SampledMagnetization) or not magnet.m0.source_path:
        return None

    return {
        "magnet_name": magnet.name,
        "source_path": str(Path(magnet.m0.source_path).resolve()),
        "format": magnet.m0.source_format
        or infer_magnetization_state_format(magnet.m0.source_path),
        "dataset": magnet.m0.dataset,
        "sample_index": magnet.m0.sample_index,
    }


def _export_fem_domain_mesh_reference(
    problem: Problem,
    *,
    source_root: Path,
) -> dict[str, object] | None:
    runtime_metadata = _normalize_mapping(problem.runtime_metadata)
    raw_reference = runtime_metadata.get("fem_domain_mesh")
    if raw_reference is None:
        return None
    if not isinstance(raw_reference, Mapping):
        raise ValueError("runtime_metadata.fem_domain_mesh must be an object")
    if set(raw_reference) != {"source", "sha256", "build_requested"}:
        raise ValueError(
            "runtime_metadata.fem_domain_mesh requires source, sha256, and build_requested"
        )

    raw_source = raw_reference.get("source")
    if not isinstance(raw_source, str) or not raw_source.strip():
        raise ValueError("runtime_metadata.fem_domain_mesh.source must be a path")
    source = Path(raw_source).expanduser()
    if not source.is_absolute():
        source = source_root / source
    resolved_source = source.resolve()
    if resolved_source.suffix != ".fullmag-mesh":
        raise ValueError(
            "runtime_metadata.fem_domain_mesh.source must name a .fullmag-mesh artifact"
        )
    try:
        relative_source = resolved_source.relative_to(source_root.resolve())
    except ValueError as exc:
        raise PinnedFemMeshSourceOutsideRoot(
            "Pinned FEM domain mesh must resolve beneath the source script's directory"
        ) from exc

    digest = raw_reference.get("sha256")
    if not isinstance(digest, str) or re.fullmatch(r"[0-9a-f]{64}", digest) is None:
        raise ValueError(
            "runtime_metadata.fem_domain_mesh.sha256 must be 64 lowercase hexadecimal characters"
        )
    build_requested = raw_reference.get("build_requested")
    if not isinstance(build_requested, bool):
        raise ValueError(
            "runtime_metadata.fem_domain_mesh.build_requested must be a bool"
        )
    return {
        "source": relative_source.as_posix(),
        "sha256": digest,
        "build_requested": build_requested,
    }


def _export_global_mesh_state(problem: Problem) -> dict[str, object]:
    from fullmag.meshing._curved_operations import has_shell_profile

    runtime_metadata = _normalize_mapping(problem.runtime_metadata)
    adaptive_mesh = _normalize_mapping(runtime_metadata.get("adaptive_mesh"))
    mesh_workflow = _normalize_mapping(runtime_metadata.get("mesh_workflow"))
    mesh_options = _normalize_mapping(mesh_workflow.get("mesh_options"))
    default_mesh = _normalize_mapping(mesh_workflow.get("default_mesh"))
    fem = problem.discretization.fem if problem.discretization is not None else None

    use_declared_defaults = _script_api_surface(problem) == "study" and "default_mesh" in mesh_workflow
    declared_hmax = default_mesh.get("hmax") if use_declared_defaults else (
        fem.hmax if isinstance(fem, FEM) else None
    )
    declared_order = default_mesh.get("order") if use_declared_defaults else None
    if not use_declared_defaults and declared_order is None and isinstance(fem, FEM):
        declared_order = fem.order

    mesh_state = {
        "algorithm_2d": int(mesh_options.get("algorithm_2d", 6)),
        "algorithm_3d": int(mesh_options.get("algorithm_3d", 1)),
        "hmax": _text_mesh_size(declared_hmax),
        "hmin": _text_number(_number_or_none(mesh_options.get("hmin"))),
        "order": int(declared_order) if isinstance(declared_order, (int, float)) else None,
        "maximum_element_size": _text_mesh_size(declared_hmax),
        "minimum_element_size": _text_number(_number_or_none(mesh_options.get("hmin"))),
        "calibrate_for": str(mesh_options.get("calibrate_for", "") or ""),
        "size_preset": str(mesh_options.get("size_preset", "") or ""),
        "size_factor": float(mesh_options.get("size_factor", 1.0)),
        "size_from_curvature": int(mesh_options.get("size_from_curvature", 0)),
        "curvature_factor": _text_number(_number_or_none(mesh_options.get("curvature_factor"))),
        "growth_rate": _text_number(_number_or_none(mesh_options.get("growth_rate"))),
        "maximum_element_growth_rate": _text_number(_number_or_none(mesh_options.get("growth_rate"))),
        "narrow_regions": int(mesh_options.get("narrow_regions", 0)),
        "narrow_region_resolution": _text_number(
            _number_or_none(mesh_options.get("narrow_region_resolution"))
        ),
        "interface_hmax": _text_number(_number_or_none(mesh_options.get("interface_hmax"))),
        "interface_maximum_element_size": _text_number(
            _number_or_none(mesh_options.get("interface_hmax"))
        ),
        "interface_thickness": _text_number(
            _number_or_none(mesh_options.get("interface_thickness"))
        ),
        "transition_distance": _text_transition_distance(
            mesh_options.get("transition_distance")
        ),
        "transition_growth": _text_number(
            _number_or_none(mesh_options.get("transition_growth"))
        ),
        "edge_maximum_element_size": _text_number(_number_or_none(mesh_options.get("edge_hmax"))),
        "edge_thickness": _text_number(_number_or_none(mesh_options.get("edge_thickness"))),
        "edge_transition_distance": _text_transition_distance(
            mesh_options.get("edge_transition_distance")
        ),
        "corner_maximum_element_size": _text_number(_number_or_none(mesh_options.get("corner_hmax"))),
        "corner_extent": _text_number(_number_or_none(mesh_options.get("corner_extent"))),
        "corner_transition_distance": _text_transition_distance(
            mesh_options.get("corner_transition_distance")
        ),
        "boundary_layer_count": (
            int(mesh_options.get("boundary_layer_count"))
            if isinstance(mesh_options.get("boundary_layer_count"), (int, float))
            else None
        ),
        "boundary_layer_thickness": _text_number(
            _number_or_none(mesh_options.get("boundary_layer_thickness"))
        ),
        "boundary_layer_stretching": _number_or_none(
            mesh_options.get("boundary_layer_stretching")
        ),
        "boundary_layer_target_surface_tags": (
            list(mesh_options.get("boundary_layer_target_surface_tags"))
            if isinstance(mesh_options.get("boundary_layer_target_surface_tags"), list)
            else []
        ),
        "boundary_layer_target_curve_tags": (
            list(mesh_options.get("boundary_layer_target_curve_tags"))
            if isinstance(mesh_options.get("boundary_layer_target_curve_tags"), list)
            else []
        ),
        "boundary_layer_target_surface_selectors": (
            list(mesh_options.get("boundary_layer_target_surface_selectors"))
            if isinstance(mesh_options.get("boundary_layer_target_surface_selectors"), list)
            else []
        ),
        "boundary_layer_target_curve_selectors": (
            list(mesh_options.get("boundary_layer_target_curve_selectors"))
            if isinstance(mesh_options.get("boundary_layer_target_curve_selectors"), list)
            else []
        ),
        "resolved_size_from_curvature": (
            int(mesh_options.get("resolved_size_from_curvature"))
            if isinstance(mesh_options.get("resolved_size_from_curvature"), (int, float))
            else None
        ),
        "resolved_narrow_regions": (
            int(mesh_options.get("resolved_narrow_regions"))
            if isinstance(mesh_options.get("resolved_narrow_regions"), (int, float))
            else None
        ),
        "resolved_growth_rate": _text_number(_number_or_none(mesh_options.get("resolved_growth_rate"))),
        "smoothing_steps": int(mesh_options.get("smoothing_steps", 1)),
        "optimize": str(mesh_options.get("optimize", "") or ""),
        "optimize_iterations": int(mesh_options.get("optimize_iterations", 1)),
        "compute_quality": bool(mesh_options.get("compute_quality", True)),
        "per_element_quality": bool(mesh_options.get("per_element_quality", True)),
        "adaptive_enabled": bool(adaptive_mesh.get("enabled", False)),
        "adaptive_policy": str(adaptive_mesh.get("policy", "auto") or "auto"),
        "adaptive_indicator": str(adaptive_mesh.get("indicator", "geometric_only") or "geometric_only"),
        "adaptive_target_quantity": str(adaptive_mesh.get("target_quantity", "auto") or "auto"),
        "adaptive_convergence_metric": str(
            adaptive_mesh.get("convergence_metric", "energy_delta") or "energy_delta"
        ),
        "adaptive_theta": (
            float(adaptive_mesh.get("theta"))
            if isinstance(adaptive_mesh.get("theta"), (int, float))
            else 0.3
        ),
        "adaptive_h_min": _text_number(_number_or_none(adaptive_mesh.get("h_min"))),
        "adaptive_h_max": _text_number(_number_or_none(adaptive_mesh.get("h_max"))),
        "adaptive_max_passes": (
            int(adaptive_mesh.get("max_passes"))
            if isinstance(adaptive_mesh.get("max_passes"), (int, float))
            else 2
        ),
        "adaptive_error_tolerance": _text_number(
            _number_or_none(adaptive_mesh.get("error_tolerance"))
        ),
    }
    if use_declared_defaults and default_mesh.get("source"):
        mesh_state["source"] = str(default_mesh["source"])
    if has_shell_profile(mesh_workflow) or default_mesh.get("build_requested") is True:
        mesh_state["build_requested"] = bool(default_mesh.get("build_requested"))
    pairs = mesh_options.get("periodic_pair_ids") or default_mesh.get("periodic_pair_ids")
    if isinstance(fem, FEM) and isinstance(pairs, (list, tuple)) and pairs:
        from fullmag.world import _periodic_pair_ids_for_axes

        axes = getattr(problem.pbc, "axes", problem.pbc)
        implied = _periodic_pair_ids_for_axes(axes) if axes else []
        if list(pairs) != implied:
            mesh_state["periodic_pair_ids"] = list(pairs)
    for key in ("algorithm_2d", "algorithm_3d", "compute_quality", "per_element_quality"):
        if key not in mesh_options:
            mesh_state.pop(key, None)
    for key in (
        "domain_mesh_mode",
        "domain_mesh_source",
        "domain_region_markers",
        "domain_object_region_markers",
    ):
        value = mesh_workflow.get(key)
        if value is not None:
            mesh_state[key] = value
    return mesh_state


def _is_pure_fdm_problem(problem: Problem) -> bool:
    discretization = problem.discretization
    runtime_backend = getattr(
        problem.runtime.backend_target,
        "value",
        problem.runtime.backend_target,
    )
    return (
        runtime_backend == "fdm"
        and (discretization is None or discretization.fem is None)
    )


def _mesh_workflow_per_geometry_entry(
    problem: Problem, owner: str | Ferromagnet,
) -> dict[str, object]:
    runtime_metadata = _normalize_mapping(problem.runtime_metadata)
    mesh_workflow = _normalize_mapping(runtime_metadata.get("mesh_workflow"))
    raw_entries = mesh_workflow.get("per_geometry")
    if not isinstance(raw_entries, list):
        return {}
    # Current object-scoped rules carry immutable identity. Older workflows
    # used the geometry name, or the display label for an implicit geometry.
    entries = [_normalize_mapping(raw_entry) for raw_entry in raw_entries]
    if isinstance(owner, str):
        names = (owner,)
    else:
        for entry in entries:
            if entry.get("object_id") == (owner.object_id or owner.name):
                return entry
        entries = [entry for entry in entries if not entry.get("object_id")]
        names = (owner.geometry.geometry_name, owner.name)
    for name in names:
        for entry in entries:
            if entry.get("geometry") == name:
                return entry
    return {}


def _export_geometry_mesh_entry(owner: str | Ferromagnet, problem: Problem) -> dict[str, object] | None:
    fem = problem.discretization.fem if problem.discretization is not None else None
    mesh_entry = _mesh_workflow_per_geometry_entry(problem, owner)
    if mesh_entry:
        mode = mesh_entry.get("mode")
        resolved_mode = str(mode) if isinstance(mode, str) and mode in {"inherit", "custom"} else "inherit"
        return {
            "mode": resolved_mode,
            "hmax": _text_mesh_size(mesh_entry.get("hmax")),
            "hmin": _text_mesh_size(_number_or_none(mesh_entry.get("hmin"))),
            "maximum_element_size": _text_mesh_size(mesh_entry.get("hmax")),
            "minimum_element_size": _text_mesh_size(_number_or_none(mesh_entry.get("hmin"))),
            "calibrate_for": str(mesh_entry.get("calibrate_for")) if isinstance(mesh_entry.get("calibrate_for"), str) else None,
            "size_preset": str(mesh_entry.get("size_preset")) if isinstance(mesh_entry.get("size_preset"), str) else None,
            "mesh_strategy": str(mesh_entry["mesh_strategy"]) if isinstance(mesh_entry.get("mesh_strategy"), str) else None,
            "order": int(mesh_entry["order"]) if isinstance(mesh_entry.get("order"), (int, float)) else None,
            "through_thickness_elements": int(mesh_entry["through_thickness_elements"]) if isinstance(mesh_entry.get("through_thickness_elements"), (int, float)) else None,
            "through_thickness_distribution": str(mesh_entry["through_thickness_distribution"]) if isinstance(mesh_entry.get("through_thickness_distribution"), str) else None,
            "through_thickness_element_ratio": _number_or_none(
                mesh_entry.get("through_thickness_element_ratio")
            ),
            "through_thickness_symmetric": bool(mesh_entry["through_thickness_symmetric"]) if isinstance(mesh_entry.get("through_thickness_symmetric"), bool) else None,
            "sweep_face_meshing": str(mesh_entry["sweep_face_meshing"]) if isinstance(mesh_entry.get("sweep_face_meshing"), str) else None,
            "topology": str(mesh_entry["topology"]) if isinstance(mesh_entry.get("topology"), str) else None,
            "sweep_direction": str(mesh_entry["sweep_direction"]) if isinstance(mesh_entry.get("sweep_direction"), str) else None,
            "element_family": str(mesh_entry["element_family"]) if isinstance(mesh_entry.get("element_family"), str) else None,
            "transition_policy": str(mesh_entry["transition_policy"]) if isinstance(mesh_entry.get("transition_policy"), str) else None,
            "exact_layer_count": bool(mesh_entry["exact_layer_count"]) if isinstance(mesh_entry.get("exact_layer_count"), bool) else None,
            "source": str(mesh_entry["source"]) if isinstance(mesh_entry.get("source"), str) else None,
            "algorithm_2d": int(mesh_entry["algorithm_2d"]) if isinstance(mesh_entry.get("algorithm_2d"), (int, float)) else None,
            "algorithm_3d": int(mesh_entry["algorithm_3d"]) if isinstance(mesh_entry.get("algorithm_3d"), (int, float)) else None,
            "size_factor": float(mesh_entry["size_factor"]) if isinstance(mesh_entry.get("size_factor"), (int, float)) else None,
            "size_from_curvature": int(mesh_entry["size_from_curvature"]) if isinstance(mesh_entry.get("size_from_curvature"), (int, float)) else None,
            "curvature_factor": _text_number(_number_or_none(mesh_entry.get("curvature_factor"))),
            "growth_rate": _text_number(_number_or_none(mesh_entry.get("growth_rate"))),
            "maximum_element_growth_rate": _text_number(_number_or_none(mesh_entry.get("growth_rate"))),
            "narrow_regions": int(mesh_entry["narrow_regions"]) if isinstance(mesh_entry.get("narrow_regions"), (int, float)) else None,
            "narrow_region_resolution": _text_number(
                _number_or_none(mesh_entry.get("narrow_region_resolution"))
            ),
            "interface_hmax": _text_number(_number_or_none(mesh_entry.get("interface_hmax"))),
            "interface_maximum_element_size": _text_number(
                _number_or_none(mesh_entry.get("interface_hmax"))
            ),
            "interface_thickness": _text_number(
                _number_or_none(mesh_entry.get("interface_thickness"))
            ),
            "transition_distance": _text_transition_distance(
                mesh_entry.get("transition_distance")
            ),
            "transition_growth": _number_or_none(mesh_entry.get("transition_growth")),
            "edge_maximum_element_size": _text_number(_number_or_none(mesh_entry.get("edge_hmax"))),
            "edge_thickness": _text_number(_number_or_none(mesh_entry.get("edge_thickness"))),
            "edge_transition_distance": _text_transition_distance(
                mesh_entry.get("edge_transition_distance")
            ),
            "corner_maximum_element_size": _text_number(_number_or_none(mesh_entry.get("corner_hmax"))),
            "corner_extent": _text_number(_number_or_none(mesh_entry.get("corner_extent"))),
            "corner_transition_distance": _text_transition_distance(
                mesh_entry.get("corner_transition_distance")
            ),
            "boundary_layer_count": (
                int(mesh_entry["boundary_layer_count"])
                if isinstance(mesh_entry.get("boundary_layer_count"), (int, float))
                else None
            ),
            "boundary_layer_thickness": _text_number(
                _number_or_none(mesh_entry.get("boundary_layer_thickness"))
            ),
            "boundary_layer_stretching": _number_or_none(
                mesh_entry.get("boundary_layer_stretching")
            ),
            "boundary_layer_target_surface_tags": (
                list(mesh_entry.get("boundary_layer_target_surface_tags"))
                if isinstance(mesh_entry.get("boundary_layer_target_surface_tags"), list)
                else []
            ),
            "boundary_layer_target_curve_tags": (
                list(mesh_entry.get("boundary_layer_target_curve_tags"))
                if isinstance(mesh_entry.get("boundary_layer_target_curve_tags"), list)
                else []
            ),
            "boundary_layer_target_surface_selectors": (
                list(mesh_entry.get("boundary_layer_target_surface_selectors"))
                if isinstance(mesh_entry.get("boundary_layer_target_surface_selectors"), list)
                else []
            ),
            "boundary_layer_target_curve_selectors": (
                list(mesh_entry.get("boundary_layer_target_curve_selectors"))
                if isinstance(mesh_entry.get("boundary_layer_target_curve_selectors"), list)
                else []
            ),
            "resolved_size_from_curvature": (
                int(mesh_entry["resolved_size_from_curvature"])
                if isinstance(mesh_entry.get("resolved_size_from_curvature"), (int, float))
                else None
            ),
            "resolved_narrow_regions": (
                int(mesh_entry["resolved_narrow_regions"])
                if isinstance(mesh_entry.get("resolved_narrow_regions"), (int, float))
                else None
            ),
            "resolved_growth_rate": _text_number(_number_or_none(mesh_entry.get("resolved_growth_rate"))),
            "smoothing_steps": int(mesh_entry["smoothing_steps"]) if isinstance(mesh_entry.get("smoothing_steps"), (int, float)) else None,
            "optimize": str(mesh_entry["optimize"]) if isinstance(mesh_entry.get("optimize"), str) else None,
            "optimize_iterations": int(mesh_entry["optimize_iterations"]) if isinstance(mesh_entry.get("optimize_iterations"), (int, float)) else None,
            "compute_quality": bool(mesh_entry["compute_quality"]) if isinstance(mesh_entry.get("compute_quality"), bool) else None,
            "per_element_quality": bool(mesh_entry["per_element_quality"]) if isinstance(mesh_entry.get("per_element_quality"), bool) else None,
            "size_fields": list(mesh_entry.get("size_fields")) if isinstance(mesh_entry.get("size_fields"), list) else [],
            "operations": copy.deepcopy(mesh_entry["operations"]) if isinstance(mesh_entry.get("operations"), list) else [],
            "build_requested": bool(mesh_entry.get("build_requested", False)),
        }
    if isinstance(fem, FEM):
        return {
            "mode": "inherit",
            "hmax": "",
            "hmin": "",
            "maximum_element_size": "",
            "minimum_element_size": "",
            "calibrate_for": None,
            "size_preset": None,
            "mesh_strategy": None,
            "order": None,
            "through_thickness_elements": None,
            "through_thickness_distribution": None,
            "through_thickness_element_ratio": None,
            "through_thickness_symmetric": None,
            "sweep_face_meshing": None,
            "topology": None,
            "sweep_direction": None,
            "element_family": None,
            "transition_policy": None,
            "exact_layer_count": None,
            "source": None,
            "algorithm_2d": None,
            "algorithm_3d": None,
            "size_factor": None,
            "size_from_curvature": None,
            "curvature_factor": "",
            "growth_rate": "",
            "maximum_element_growth_rate": "",
            "narrow_regions": None,
            "narrow_region_resolution": "",
            "interface_hmax": "",
            "interface_maximum_element_size": "",
            "interface_thickness": "",
            "transition_distance": "",
            "transition_growth": None,
            "edge_maximum_element_size": "",
            "edge_thickness": "",
            "edge_transition_distance": "",
            "corner_maximum_element_size": "",
            "corner_extent": "",
            "corner_transition_distance": "",
            "boundary_layer_count": None,
            "boundary_layer_thickness": "",
            "boundary_layer_stretching": None,
            "boundary_layer_target_surface_tags": [],
            "boundary_layer_target_curve_tags": [],
            "boundary_layer_target_surface_selectors": [],
            "boundary_layer_target_curve_selectors": [],
            "resolved_size_from_curvature": None,
            "resolved_narrow_regions": None,
            "resolved_growth_rate": "",
            "smoothing_steps": None,
            "optimize": None,
            "optimize_iterations": None,
            "compute_quality": None,
            "per_element_quality": None,
            "size_fields": [],
            "operations": [],
            "build_requested": False,
        }
    return None


def _export_geometry_entry(
    magnet: Ferromagnet,
    problem: Problem,
    *,
    source_root: Path,
) -> dict[str, object]:
    """Serialize one magnet into a geometry entry for the builder draft."""
    geom = magnet.geometry
    mat = magnet.material

    # --- Geometry kind + params ---
    geometry_kind, geometry_params = _export_geometry_kind_params(
        geom, registration_name=f"{magnet.name}_geom",
    )
    bounds_min, bounds_max = _geometry_bounds(geom, source_root=source_root)

    # --- Material ---
    material: dict[str, object] = {
        "Ms": mat.Ms if mat.Ms is not None else None,
        "Aex": mat.A if mat.A is not None else None,
        "alpha": mat.alpha,
        "Dind": None,
        "Dbulk": None,
    }
    dmi_val = _magnet_dmi(problem, magnet, "Dind", InterfacialDMI)
    if dmi_val is not None:
        material["Dind"] = dmi_val
    bulk_dmi_val = _magnet_dmi(problem, magnet, "Dbulk", BulkDMI)
    if bulk_dmi_val is not None:
        material["Dbulk"] = bulk_dmi_val
    physics_stack: list[dict[str, object]] = [
        {"kind": "exchange", "enabled": _problem_has_exchange(problem), "params": None},
        {"kind": "demag", "enabled": _problem_has_demag(problem), "params": None},
    ]
    if dmi_val is not None:
        dmi_normal = _magnet_interfacial_dmi_normal(problem)
        dmi_normal_field = _magnet_interfacial_dmi_normal_field(problem)
        dmi_params: dict[str, object] = {
            "dind": dmi_val,
            "interface_normal": (
                list(dmi_normal) if dmi_normal is not None else [0.0, 0.0, 1.0]
            ),
        }
        if dmi_normal_field is not None:
            dmi_params["interface_normal_field"] = dmi_normal_field
        physics_stack.append(
            {
                "kind": "interfacial_dmi",
                "enabled": True,
                "params": dmi_params,
            }
        )
    if bulk_dmi_val is not None:
        physics_stack.append(
            {
                "kind": "bulk_dmi",
                "enabled": True,
                "params": {"dbulk": bulk_dmi_val},
            }
        )
    whole_object_axis_field: dict[str, object] | None = None
    for assignment in magnet.material_parameter_fields:
        if (
            assignment.parameter == "AnisotropyAxis"
            and assignment.region_id is None
        ):
            payload = dict(assignment.value.to_ir())
            if assignment.value.values is not None:
                payload["values"] = list(assignment.value.values)
            whole_object_axis_field = payload
            break
    if (
        mat.Ku1 is not None
        or mat.Ku2 is not None
        or mat.anisU is not None
        or whole_object_axis_field is not None
    ):
        uniaxial_params: dict[str, object] = {
            "ku1": mat.Ku1 if mat.Ku1 is not None else 0.0,
            "ku2": mat.Ku2 if mat.Ku2 is not None else 0.0,
            "axis": (
                [float(mat.anisU[0]), float(mat.anisU[1]), float(mat.anisU[2])]
                if mat.anisU is not None
                else [0.0, 0.0, 1.0]
            ),
        }
        if whole_object_axis_field is not None:
            uniaxial_params["axis_field"] = whole_object_axis_field
        physics_stack.append(
            {
                "kind": "uniaxial_anisotropy",
                "enabled": True,
                "params": uniaxial_params,
            }
        )
    if any(
        value is not None
        for value in (mat.Kc1, mat.Kc2, mat.Kc3, mat.anisC1, mat.anisC2)
    ):
        axis1 = _normalize_unit_vec3(
            list(mat.anisC1) if mat.anisC1 is not None else None,
            field="cubic_anisotropy.axis1",
            fallback=(1.0, 0.0, 0.0),
        )
        axis2 = _normalize_unit_vec3(
            list(mat.anisC2) if mat.anisC2 is not None else None,
            field="cubic_anisotropy.axis2",
            fallback=(0.0, 1.0, 0.0),
        )
        physics_stack.append(
            {
                "kind": "cubic_anisotropy",
                "enabled": True,
                "params": {
                    "kc1": mat.Kc1 if mat.Kc1 is not None else 0.0,
                    "kc2": mat.Kc2 if mat.Kc2 is not None else 0.0,
                    "kc3": mat.Kc3 if mat.Kc3 is not None else 0.0,
                    "axis1": axis1,
                    "axis2": axis2,
                },
            }
        )

    # --- Magnetization ---
    magnetization: dict[str, object] = {
        "kind": "uniform",
        "value": [1, 0, 0],
        "seed": None,
        "source_path": None,
        "mapping": None,
        "texture_transform": None,
        "preset_kind": None,
        "preset_params": None,
        "preset_version": None,
        "ui_label": None,
    }
    if magnet.m0 is not None:
        if isinstance(magnet.m0, UniformMagnetization):
            magnetization = {"kind": "uniform", "value": list(magnet.m0.value), "seed": None, "source_path": None}
        elif isinstance(magnet.m0, RandomMagnetization):
            magnetization = {"kind": "random", "value": None, "seed": magnet.m0.seed, "source_path": None}
        elif isinstance(magnet.m0, SampledMagnetization):
            magnetization = {
                "kind": "sampled",
                "value": None,
                "seed": None,
                "source_path": magnet.m0.source_path,
                "source_format": magnet.m0.source_format,
                "dataset": magnet.m0.dataset,
                "sample_index": magnet.m0.sample_index,
            }
        elif isinstance(magnet.m0, PresetTexture):
            magnetization = {
                "kind": "preset_texture",
                "value": None,
                "seed": None,
                "source_path": None,
                "mapping": magnet.m0.mapping.to_ir(),
                "texture_transform": magnet.m0.transform.to_ir(),
                "preset_kind": magnet.m0.preset_kind,
                "preset_params": dict(magnet.m0.params),
                "preset_version": magnet.m0.preset_version,
                "ui_label": magnet.m0.ui_label,
            }

    # --- Per-geometry mesh ---
    per_mesh = _export_geometry_mesh_entry(magnet, problem)

    return {
        "name": magnet.name,
        "geometry_name": geom.geometry_name,
        "object_id": magnet.object_id or magnet.name,
        "region_name": magnet.region_name,
        "geometry_kind": geometry_kind,
        "geometry_params": geometry_params,
        "bounds_min": list(bounds_min) if bounds_min is not None else None,
        "bounds_max": list(bounds_max) if bounds_max is not None else None,
        "material": material,
        "magnetization": magnetization,
        "physics_stack": physics_stack,
        "mesh": per_mesh,
        "object_regions": [region.to_ir() for region in magnet.object_regions],
        "allocated_region_ids": list(magnet.allocated_region_ids),
        "material_parameter_fields": [
            assignment.to_ir() for assignment in magnet.material_parameter_fields
        ],
        "voronoi_fields": [
            vf.to_ir(magnet.object_id or magnet.name) for vf in magnet.voronoi_fields
        ],
        "absorbing_boundary": magnet.absorbing_boundary.to_ir()
        if magnet.absorbing_boundary is not None
        else None,
    }


def _export_auxiliary_geometry_entry(
    geometry: object,
    problem: Problem,
    *,
    source_root: Path,
) -> dict[str, object]:
    geometry_kind, geometry_params = _export_geometry_kind_params(geometry)
    bounds_min, bounds_max = _geometry_bounds(geometry, source_root=source_root)
    name = str(getattr(geometry, "geometry_name", getattr(geometry, "name", "object")))
    visualization_hint = _normalize_mapping(
        _normalize_mapping(problem.runtime_metadata).get("visualization_hint")
    )
    geometry_hints = _normalize_mapping(visualization_hint.get("geometry_hints"))
    hint = _normalize_mapping(geometry_hints.get(name))
    return {
        "name": problem.auxiliary_geometry_names.get(name, name),
        "geometry_name": name,
        "object_id": problem.auxiliary_geometry_object_ids.get(name, name),
        "role": str(
            problem.auxiliary_geometry_roles.get(name)
            or hint.get("role")
            or "geometry"
        ),
        "geometry_kind": geometry_kind,
        "geometry_params": geometry_params,
        "bounds_min": list(bounds_min) if bounds_min is not None else None,
        "bounds_max": list(bounds_max) if bounds_max is not None else None,
        "mesh": _export_geometry_mesh_entry(name, problem),
        "visualization_hint": hint,
    }


def _export_geometry_kind_params(
    geom: object, *, registration_name: str | None = None,
) -> tuple[str, dict[str, object]]:
    """Keep anonymous top-level translations in the scene object's transform."""
    flatten_translation = False
    if isinstance(geom, Translate) and geom.name in (None, registration_name):
        flatten_translation = True
        child = geom.geometry
        while isinstance(child, Translate):
            if child.name is not None:
                flatten_translation = False
                break
            child = child.geometry
    descriptor = _export_geometry_descriptor(geom, flatten_translation=flatten_translation)
    params = _normalize_mapping(descriptor["geometry_params"])
    # The registration key travels in geometry_name. A flattened translation
    # can expose a named child whose own identity must stay on the shape.
    if not flatten_translation and registration_name is not None and params.get("name") == registration_name:
        del params["name"]
    return str(descriptor["geometry_kind"]), params


def _export_geometry_descriptor(
    geom: object,
    *,
    flatten_translation: bool,
) -> dict[str, object]:
    descriptor = _export_geometry_descriptor_without_name(geom, flatten_translation=flatten_translation)
    name = getattr(geom, "name", None)
    if name is not None and not (flatten_translation and isinstance(geom, Translate)):
        descriptor["geometry_params"] = {**_normalize_mapping(descriptor["geometry_params"]), "name": name}
    return descriptor


def _export_geometry_descriptor_without_name(
    geom: object,
    *,
    flatten_translation: bool,
) -> dict[str, object]:
    if isinstance(geom, ANTENNA_LAYOUT_TYPES):
        payload = dict(geom.to_ir())
        payload.pop("name", None)
        payload.pop("kind", None)
        return {
            "geometry_kind": type(geom).__name__,
            "geometry_params": payload,
        }
    if isinstance(geom, ImportedGeometry):
        return {
            "geometry_kind": "ImportedGeometry",
            "geometry_params": {
                "source": geom.source,
                "scale": geom.scale,
                "volume": geom.volume,
                "name": geom.geometry_name,
            },
        }
    if isinstance(geom, Box):
        return {"geometry_kind": "Box", "geometry_params": {"size": list(geom.size)}}
    if isinstance(geom, Cylinder):
        params: dict[str, object] = {"radius": geom.radius, "height": geom.height}
        if geom.axis != (0.0, 0.0, 1.0):
            params["axis"] = list(geom.axis)
        return {
            "geometry_kind": "Cylinder",
            "geometry_params": params,
        }
    if isinstance(geom, Ellipsoid):
        return {
            "geometry_kind": "Ellipsoid",
            "geometry_params": {"rx": geom.rx, "ry": geom.ry, "rz": geom.rz},
        }
    if isinstance(geom, Ellipse):
        return {
            "geometry_kind": "Ellipse",
            "geometry_params": {"rx": geom.rx, "ry": geom.ry, "height": geom.height},
        }
    if isinstance(geom, Cone):
        params_cone: dict[str, object] = {
            "radius_bottom": geom.radius_bottom,
            "radius_top": geom.radius_top,
            "height": geom.height,
        }
        if geom.axis != (0.0, 0.0, 1.0):
            params_cone["axis"] = list(geom.axis)
        return {"geometry_kind": "Cone", "geometry_params": params_cone}
    if isinstance(geom, Torus):
        params_torus: dict[str, object] = {
            "major_radius": geom.major_radius,
            "minor_radius": geom.minor_radius,
        }
        if geom.axis != (0.0, 0.0, 1.0):
            params_torus["axis"] = list(geom.axis)
        return {"geometry_kind": "Torus", "geometry_params": params_torus}
    if isinstance(geom, PolygonPrism):
        return {
            "geometry_kind": "PolygonPrism",
            "geometry_params": {
                "vertices_xy": [[x, y] for x, y in geom.vertices_xy],
                "thickness": geom.thickness,
            },
        }
    if isinstance(geom, ArchWaveguide):
        return {
            "geometry_kind": "ArchWaveguide",
            "geometry_params": {
                "length": geom.length,
                "width": geom.width,
                "height": geom.height,
                "arch_height": geom.arch_height,
                "z0": geom.z0,
            },
        }
    if isinstance(geom, SinWaveguide):
        return {
            "geometry_kind": "SinWaveguide",
            "geometry_params": {
                "length": geom.length,
                "width": geom.width,
                "height": geom.height,
                "period": geom.period,
                "amplitude": geom.amplitude,
                "phase": geom.phase,
                "z0": geom.z0,
            },
        }
    if isinstance(geom, Woodpile):
        return {"geometry_kind": "Woodpile", "geometry_params": geom.spec.to_dict()}
    if isinstance(geom, WrinkleShell):
        return {
            "geometry_kind": "WrinkleShell",
            "geometry_params": {
                "width": geom.width,
                "period_y": geom.period_y,
                "thickness": geom.thickness,
                "profile_expr": geom.profile_expr,
                "membrane_strain": geom.membrane_strain,
                "c13_over_c33": geom.c13_over_c33,
                "z0": geom.z0,
            },
        }
    if isinstance(geom, Translate):
        if flatten_translation:
            base = _export_geometry_descriptor(geom.geometry, flatten_translation=True)
            base_params = _normalize_mapping(base["geometry_params"])
            existing = base_params.get("translation")
            if isinstance(existing, (list, tuple)) and len(existing) == 3:
                composed_translation = [
                    float(existing[idx]) + float(geom.offset[idx]) for idx in range(3)
                ]
            else:
                composed_translation = [float(component) for component in geom.offset]
            return {
                "geometry_kind": str(base["geometry_kind"]),
                "geometry_params": {
                    **base_params,
                    "translation": composed_translation,
                },
            }
        return {
            "geometry_kind": "Translate",
            "geometry_params": {
                "base": _export_geometry_descriptor(geom.geometry, flatten_translation=False),
                "by": list(geom.offset),
            },
        }
    if isinstance(geom, Difference):
        return {
            "geometry_kind": "Difference",
            "geometry_params": {
                "base": _export_geometry_descriptor(geom.base, flatten_translation=False),
                "tool": _export_geometry_descriptor(geom.tool, flatten_translation=False),
            },
        }
    if isinstance(geom, Union):
        return {
            "geometry_kind": "Union",
            "geometry_params": {
                "a": _export_geometry_descriptor(geom.a, flatten_translation=False),
                "b": _export_geometry_descriptor(geom.b, flatten_translation=False),
            },
        }
    if isinstance(geom, Intersection):
        return {
            "geometry_kind": "Intersection",
            "geometry_params": {
                "a": _export_geometry_descriptor(geom.a, flatten_translation=False),
                "b": _export_geometry_descriptor(geom.b, flatten_translation=False),
            },
        }
    if isinstance(geom, Xor):
        return {
            "geometry_kind": "Xor",
            "geometry_params": {
                "left": _export_geometry_descriptor(geom.left, flatten_translation=False),
                "right": _export_geometry_descriptor(geom.right, flatten_translation=False),
            },
        }
    if isinstance(geom, Transform):
        return {
            "geometry_kind": "Transform",
            "geometry_params": {
                "child": _export_geometry_descriptor(geom.child, flatten_translation=False),
                "transform": {
                    "translation": list(geom.translation),
                    "rotation_quat": list(geom.rotation_quat),
                    "scale": list(geom.scale),
                    "pivot": list(geom.pivot),
                },
            },
        }
    if isinstance(geom, SlicePlane):
        return {
            "geometry_kind": "SlicePlane",
            "geometry_params": {
                "child": _export_geometry_descriptor(geom.child, flatten_translation=False),
                "plane_origin_m": list(geom.plane_origin),
                "plane_normal": list(geom.plane_normal),
                "keep_side": geom.keep_side,
            },
        }
    if isinstance(geom, Array3D):
        return {
            "geometry_kind": "Array3D",
            "geometry_params": {
                "child": _export_geometry_descriptor(geom.child, flatten_translation=False),
                "axes": [ax.to_ir() for ax in geom.axes],
                "merge_overlapping": geom.merge_overlapping,
            },
        }
    return {"geometry_kind": type(geom).__name__, "geometry_params": {}}


def _geometry_bounds(
    geom: object,
    *,
    source_root: Path | None = None,
) -> tuple[tuple[float, float, float] | None, tuple[float, float, float] | None]:
    return shared_geometry_bounds(geom, source_root=source_root)


def _combine_bounds_union(
    left: tuple[tuple[float, float, float] | None, tuple[float, float, float] | None],
    right: tuple[tuple[float, float, float] | None, tuple[float, float, float] | None],
) -> tuple[tuple[float, float, float] | None, tuple[float, float, float] | None]:
    left_min, left_max = left
    right_min, right_max = right
    if left_min is None or left_max is None:
        return right
    if right_min is None or right_max is None:
        return left
    return (
        tuple(min(left_min[i], right_min[i]) for i in range(3)),
        tuple(max(left_max[i], right_max[i]) for i in range(3)),
    )


def _normalize_bounds_pair(
    bounds_min: tuple[float, float, float],
    bounds_max: tuple[float, float, float],
) -> tuple[tuple[float, float, float] | None, tuple[float, float, float] | None]:
    normalized_min = tuple(min(bounds_min[i], bounds_max[i]) for i in range(3))
    normalized_max = tuple(max(bounds_min[i], bounds_max[i]) for i in range(3))
    if any(normalized_max[i] - normalized_min[i] <= 0 for i in range(3)):
        return None, None
    return normalized_min, normalized_max


def _resolve_universe(
    problem: Problem,
    *,
    overrides: dict[str, object],
) -> dict[str, object] | None:
    override_universe = _normalize_mapping(overrides.get("universe"))
    if override_universe:
        return override_universe
    runtime_metadata = _normalize_mapping(problem.runtime_metadata)
    domain_frame = _normalize_mapping(runtime_metadata.get("domain_frame"))
    universe = _normalize_mapping(domain_frame.get("declared_universe"))
    if not universe:
        universe = _normalize_mapping(runtime_metadata.get("study_universe"))
    return universe or None


def _export_universe(problem: Problem) -> dict[str, object] | None:
    runtime_metadata = _normalize_mapping(problem.runtime_metadata)
    domain_frame = _normalize_mapping(runtime_metadata.get("domain_frame"))
    universe = _normalize_mapping(domain_frame.get("declared_universe"))
    if not universe:
        universe = _normalize_mapping(runtime_metadata.get("study_universe"))
    if not universe:
        return None
    mode = universe.get("mode")
    size = _optional_vec3(universe.get("size"))
    center = _optional_vec3(universe.get("center"))
    padding = _optional_vec3(universe.get("padding"))
    airbox_hmax = universe.get("airbox_hmax")
    airbox_hmin = universe.get("airbox_hmin")
    airbox_growth_rate = universe.get("airbox_growth_rate")
    airbox_grading = universe.get("airbox_grading")
    return {
        "mode": str(mode) if isinstance(mode, str) else "auto",
        "size": list(size) if size is not None else None,
        "center": list(center) if center is not None else None,
        "padding": list(padding) if padding is not None else None,
        "airbox_hmax": float(airbox_hmax) if airbox_hmax is not None else None,
        "airbox_hmin": float(airbox_hmin) if airbox_hmin is not None else None,
        "maximum_element_size": float(airbox_hmax) if airbox_hmax is not None else None,
        "minimum_element_size": float(airbox_hmin) if airbox_hmin is not None else None,
        "airbox_growth_rate": (
            float(airbox_growth_rate) if airbox_growth_rate is not None else None
        ),
        "airbox_grading": str(airbox_grading) if isinstance(airbox_grading, str) else None,
        **{
            f"airbox_{key}": value
            for key, value in _universe_feature_refinement_kwargs(universe).items()
        },
    }


def _export_domain_frame(
    problem: Problem,
    *,
    source_root: Path | None,
) -> dict[str, object] | None:
    runtime_metadata = _normalize_mapping(problem.runtime_metadata)
    domain_frame = _normalize_mapping(runtime_metadata.get("domain_frame"))
    if domain_frame:
        return domain_frame
    universe = _normalize_mapping(runtime_metadata.get("study_universe"))
    return build_domain_frame(
        geometries=[
            *(magnet.geometry for magnet in problem.magnets),
            *problem.auxiliary_geometries,
        ],
        source_root=source_root,
        study_universe=universe or None,
    )


def _study_global_mesh_config(problem: Problem, overrides: dict[str, object]) -> dict[str, object]:
    runtime_metadata = _normalize_mapping(problem.runtime_metadata)
    mesh_workflow = _normalize_mapping(runtime_metadata.get("mesh_workflow"))
    mesh_options = _normalize_mapping(mesh_workflow.get("mesh_options"))
    default_mesh = _normalize_mapping(mesh_workflow.get("default_mesh"))
    mesh_override = _normalize_mapping(overrides.get("mesh"))
    fem = problem.discretization.fem if problem.discretization is not None else None

    config: dict[str, object]
    if "default_mesh" in mesh_workflow:
        config = dict(default_mesh)
        for key, value in mesh_options.items():
            if value is not None:
                config[key] = value
        if mesh_workflow.get("build_target") is not None:
            config["build_target"] = mesh_workflow.get("build_target")
        if mesh_workflow.get("domain_mesh_mode") is not None:
            config["domain_mesh_mode"] = mesh_workflow.get("domain_mesh_mode")
        if mesh_workflow.get("domain_mesh_source") is not None:
            config["domain_mesh_source"] = mesh_workflow.get("domain_mesh_source")
        if mesh_workflow.get("frozen_magnetic_submesh_source") is not None:
            config["frozen_magnetic_submesh_source"] = mesh_workflow.get(
                "frozen_magnetic_submesh_source"
            )
        if mesh_workflow.get("domain_region_markers") is not None:
            config["domain_region_markers"] = mesh_workflow.get("domain_region_markers")
        if mesh_workflow.get("domain_object_region_markers") is not None:
            config["domain_object_region_markers"] = mesh_workflow.get(
                "domain_object_region_markers"
            )
    else:
        config = dict(mesh_options)
        fem_info = _normalize_mapping(mesh_workflow.get("fem"))
        base_hmax = fem_info.get("hmax")
        if base_hmax is None and isinstance(fem, FEM):
            base_hmax = fem.hmax
        if base_hmax is not None:
            config["hmax"] = base_hmax
        base_order = fem_info.get("order")
        if base_order is None and isinstance(fem, FEM):
            base_order = fem.order
        if base_order is not None:
            config["order"] = base_order
        base_source = fem_info.get("mesh")
        if base_source is None and isinstance(fem, FEM):
            base_source = fem.mesh
        if base_source:
            config["source"] = base_source
        if mesh_workflow:
            config["build_requested"] = bool(mesh_workflow.get("build_requested", True))
            if mesh_workflow.get("build_target") is not None:
                config["build_target"] = mesh_workflow.get("build_target")
            if mesh_workflow.get("domain_mesh_mode") is not None:
                config["domain_mesh_mode"] = mesh_workflow.get("domain_mesh_mode")
            if mesh_workflow.get("domain_mesh_source") is not None:
                config["domain_mesh_source"] = mesh_workflow.get("domain_mesh_source")
            if mesh_workflow.get("frozen_magnetic_submesh_source") is not None:
                config["frozen_magnetic_submesh_source"] = mesh_workflow.get(
                    "frozen_magnetic_submesh_source"
                )
            if mesh_workflow.get("domain_region_markers") is not None:
                config["domain_region_markers"] = mesh_workflow.get("domain_region_markers")
            if mesh_workflow.get("domain_object_region_markers") is not None:
                config["domain_object_region_markers"] = mesh_workflow.get(
                    "domain_object_region_markers"
                )

    if mesh_override:
        for key, value in mesh_override.items():
            if key == "adaptive_mesh":
                continue
            if key == "order" and value is None:
                # A missing scene order is not an authored reset; keep the
                # loaded FEM element order instead of dropping it.
                continue
            config[key] = value

    if mesh_workflow.get("domain_marker_owners") is not None:
        config["domain_marker_owners"] = copy.deepcopy(mesh_workflow["domain_marker_owners"])
    if "shared_domain_mesh_source" in overrides:
        from fullmag.runtime.domain_mesh_source import normalize_shared_domain_mesh_source
        source = normalize_shared_domain_mesh_source(overrides["shared_domain_mesh_source"])
        for key in ("domain_mesh_source", "domain_region_markers", "domain_object_region_markers", "domain_marker_owners"):
            config.pop(key, None)
        config["domain_mesh_mode"] = source["kind"]
        if source["kind"] == "explicit":
            config["build_target"] = "domain"
            config["domain_mesh_source"] = source["source"]
            config["domain_region_markers"] = source["region_markers"]
            config["domain_marker_owners"] = source["marker_owners"]
            if "object_region_markers" in source:
                config["domain_object_region_markers"] = source["object_region_markers"]
    return config
