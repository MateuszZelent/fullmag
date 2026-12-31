"""StatementIR emitter and canonical renderer for FEM/FDM mesh workflows, universe, and pinned domain meshes."""

from __future__ import annotations

from collections.abc import Mapping, Sequence
import keyword
import math
from pathlib import Path
from typing import TYPE_CHECKING

from fullmag.runtime.script_builder.authoring_doc import (
    AuthoringDoc,
    PinnedFemMeshSourceOutsideRoot,
    validate_fem_domain_mesh_reference,
)
from fullmag.runtime.script_builder.domains.geometry_materials import (
    _relativize_path,
    _safe_identifier,
    _unique_identifier,
)
from fullmag.runtime.script_builder.domains.runtime_solver import (
    _is_vector3,
    _positive_int,
    _python_literal,
    _surface_call,
)
from fullmag.runtime.script_builder.render import register_domain_emitter
from fullmag.runtime.script_builder.statement_ir import (
    CallStmt,
    CommentBanner,
    DEFAULT_STYLE,
    ImportStmt,
    RawExpr,
    StatementMeta,
    StatementNode,
    SurfaceKind,
    format_compact_roundtrip,
    format_literal,
    format_number,
    format_string,
)

if TYPE_CHECKING:
    from fullmag.model.problem import Problem

try:
    from fullmag.runtime.script_builder.extractors import (
        _export_fem_domain_mesh_reference,
        _export_geometry_mesh_entry,
        _finite_number,
        _is_pure_fdm_problem,
        _normalize_mapping,
        _number_or_none,
        _render_mesh_size_literal,
        _study_global_mesh_config,
        _universe_feature_refinement_kwargs,
    )
    from fullmag.model.discretization import FEM
except ModuleNotFoundError:
    def _normalize_mapping(value: object) -> dict[str, object]:
        return dict(value) if isinstance(value, Mapping) else {}

    def _number_or_none(value: object) -> float | None:
        if value is None or isinstance(value, bool):
            return None
        if isinstance(value, (int, float)):
            num = float(value)
            return num if math.isfinite(num) else None
        if isinstance(value, str) and value.strip():
            try:
                num = float(value.strip())
            except ValueError:
                return None
            return num if math.isfinite(num) else None
        return None

    def _finite_number(value: object) -> float | None:
        return _number_or_none(value)

    def _render_mesh_size_literal(value: object) -> str | None:
        if isinstance(value, (int, float)) and not isinstance(value, bool):
            return _py_number(float(value))
        if isinstance(value, str):
            stripped = value.strip()
            if not stripped:
                return None
            if stripped.lower() == "auto":
                return _py_repr("auto")
            num = _number_or_none(stripped)
            if num is not None:
                return _py_number(num)
            return _py_repr(stripped)
        return None

    def _universe_feature_refinement_kwargs(mesh: Mapping[str, object]) -> dict[str, object]:
        result: dict[str, object] = {}
        for key in ("grading",):
            val = mesh.get(key)
            if isinstance(val, str) and val.strip():
                result[key] = val.strip()
        for key in ("curvature_factor", "narrow_region_resolution"):
            val = _finite_number(mesh.get(key))
            if val is not None:
                result[key] = val
        return result


def _py_repr(value: str) -> str:
    return format_string(value, style=DEFAULT_STYLE)


def _py_number(value: float) -> str:
    return format_number(value, exact=False, context="numeric literal")


def _py_literal(value: object) -> str:
    return format_literal(
        value,
        style=DEFAULT_STYLE,
        float_mode="compact",
        allow_none=True,
        context="canonical rewrite",
    )


def _omit_scene_mesh_editor_defaults(overrides: dict[str, object]) -> None:
    """Keep inherited or legacy editor placeholders from becoming explicit DSL settings.

    A custom object policy can deliberately use a default-valued setting to
    override a different study default. Its populated values remain explicit.
    """
    defaults: dict[str, object] = {
        "algorithm_2d": 6,
        "algorithm_3d": 1,
        "compute_quality": True,
        "per_element_quality": True,
        # Editor-state values that equal the DSL constructor defaults of
        # ``MeshDefaults`` (world.py). Writing them out would count as
        # explicit FEM mesh controls and make an FDM ``cell_size`` unloadable.
        "size_factor": 1.0,
        "size_from_curvature": 0,
        "narrow_regions": 0,
        "smoothing_steps": 1,
        "optimize_iterations": 1,
    }

    preserve_pinned_object_algorithm = isinstance(
        overrides.get("fem_domain_mesh"), Mapping
    )

    def omit(config: object, *, preserve_algorithm_3d: bool = False) -> None:
        if not isinstance(config, dict):
            return
        for key, default in defaults.items():
            if preserve_algorithm_3d and key == "algorithm_3d":
                continue
            value = config.get(key)
            if isinstance(value, bool) != isinstance(default, bool):
                continue
            if isinstance(value, (bool, int, float)) and value == default:
                config[key] = None

    omit(overrides.get("mesh"))
    geometries = overrides.get("geometries")
    if isinstance(geometries, list):
        for geometry in geometries:
            if isinstance(geometry, dict):
                mesh = geometry.get("mesh")
                if isinstance(mesh, dict) and mesh.get("mode") == "custom":
                    continue
                omit(
                    mesh,
                    preserve_algorithm_3d=preserve_pinned_object_algorithm,
                )


def _render_scene_mesh_kwargs(mesh: Mapping[str, object]) -> dict[str, object]:
    allowed = {
        "cell_size",
        "maximum_element_size",
        "minimum_element_size",
        "order",
        "compute_quality",
        "per_element_quality",
        "growth_rate",
        "maximum_element_growth_rate",
    }
    result: dict[str, object] = {}
    for key in allowed:
        value = mesh.get(key)
        if key == "cell_size" and _is_vector3(value):
            result[key] = tuple(value)
        elif key in {"maximum_element_size", "minimum_element_size"}:
            numeric = _finite_number(value)
            if numeric is not None:
                result[key] = numeric
        elif key == "order":
            integer = _positive_int(value)
            if integer is not None:
                result[key] = integer
        elif key in {"compute_quality", "per_element_quality"} and isinstance(value, bool):
            result[key] = value
    return result


def _render_universe_kwargs(universe: Mapping[str, object]) -> dict[str, object]:
    result: dict[str, object] = {}
    for key in ("mode", "center"):
        value = universe.get(key)
        if isinstance(value, str) and value.strip():
            result[key] = value
        elif key == "center" and _is_vector3(value):
            result[key] = tuple(value)
    padding = universe.get("padding")
    if _is_vector3(padding):
        result["padding"] = tuple(padding)
    size = universe.get("size")
    if _is_vector3(size):
        result["size"] = tuple(size)
    return result


def _render_universe_mesh_kwargs(mesh: Mapping[str, object], *, backend: str) -> dict[str, object]:
    if backend.lower() == "fdm":
        cell_size = mesh.get("cell_size") or mesh.get("common_cell_size")
        return {"cell_size": tuple(cell_size)} if _is_vector3(cell_size) else {}
    result: dict[str, object] = {}
    # The Inspector writes canonical SceneDocument keys. Older builder
    # drafts can carry only the Python keyword aliases.
    for keyword, keys in (
        ("maximum_element_size", ("airbox_hmax", "maximum_element_size", "hmax")),
        ("minimum_element_size", ("airbox_hmin", "minimum_element_size", "hmin")),
        ("growth_rate", ("airbox_growth_rate", "growth_rate", "maximum_element_growth_rate")),
    ):
        for key in keys:
            numeric = _finite_number(mesh.get(key))
            if numeric is not None:
                result[keyword] = numeric
                break
    grading = mesh.get("airbox_grading") or mesh.get("grading")
    if isinstance(grading, str) and grading.strip():
        result["grading"] = grading
    result.update(_universe_feature_refinement_kwargs(mesh))
    return result


def _mesh_mode(value: object) -> str:
    return str(value) if isinstance(value, str) and value in {"inherit", "custom"} else "inherit"


def _py_transition_distance_literal(value: object) -> str | None:
    numeric = _number_or_none(value)
    if numeric is not None:
        return _py_number(numeric)
    if isinstance(value, str) and value.strip():
        return _py_repr(value.strip())
    return None


def _render_mesh_kwargs(mesh_config: dict[str, object], *, source_root: Path) -> list[str]:
    kwargs: list[str] = []

    rendered_hmax = _render_mesh_size_literal(
        mesh_config.get("maximum_element_size")
        if mesh_config.get("maximum_element_size") is not None
        else mesh_config.get("hmax")
    )
    if rendered_hmax is not None:
        kwargs.append(f"maximum_element_size={rendered_hmax}")

    hmin_value = _number_or_none(
        mesh_config.get("minimum_element_size")
        if mesh_config.get("minimum_element_size") is not None
        else mesh_config.get("hmin")
    )
    if hmin_value is not None:
        kwargs.append(f"minimum_element_size={format_compact_roundtrip(hmin_value)}")

    order_value = mesh_config.get("order")
    if isinstance(order_value, (int, float)):
        kwargs.append(f"order={int(order_value)}")

    source_value = mesh_config.get("source")
    if isinstance(source_value, str) and source_value.strip():
        kwargs.append(f"source={_py_repr(_relativize_path(source_value, source_root))}")

    calibrate_for_value = mesh_config.get("calibrate_for")
    if isinstance(calibrate_for_value, str) and calibrate_for_value.strip():
        kwargs.append(f"calibrate_for={_py_repr(calibrate_for_value)}")

    size_preset_value = mesh_config.get("size_preset")
    if isinstance(size_preset_value, str) and size_preset_value.strip():
        kwargs.append(f"size_preset={_py_repr(size_preset_value)}")

    for key in (
        "algorithm_2d",
        "algorithm_3d",
        "size_factor",
        "size_from_curvature",
        "smoothing_steps",
        "optimize_iterations",
    ):
        if mesh_config.get(key) is not None:
            kwargs.append(f"{key}={_py_literal(mesh_config[key])}")

    curvature_factor_value = _number_or_none(mesh_config.get("curvature_factor"))
    if curvature_factor_value is not None:
        kwargs.append(f"curvature_factor={_py_number(curvature_factor_value)}")

    growth_rate_value = _number_or_none(
        mesh_config.get("maximum_element_growth_rate")
        if mesh_config.get("maximum_element_growth_rate") is not None
        else mesh_config.get("growth_rate")
    )
    if growth_rate_value is not None:
        kwargs.append(f"maximum_element_growth_rate={_py_number(growth_rate_value)}")

    narrow_regions_value = mesh_config.get("narrow_regions")
    if isinstance(narrow_regions_value, (int, float)):
        kwargs.append(f"narrow_regions={int(narrow_regions_value)}")

    narrow_region_resolution_value = _number_or_none(mesh_config.get("narrow_region_resolution"))
    if narrow_region_resolution_value is not None:
        kwargs.append(
            f"narrow_region_resolution={_py_number(narrow_region_resolution_value)}"
        )

    interface_hmax_value = _number_or_none(mesh_config.get("interface_hmax"))
    if interface_hmax_value is not None:
        kwargs.append(
            f"interface_maximum_element_size={_py_number(interface_hmax_value)}"
        )

    interface_thickness_value = _number_or_none(mesh_config.get("interface_thickness"))
    if interface_thickness_value is not None:
        kwargs.append(f"interface_thickness={_py_number(interface_thickness_value)}")

    transition_distance_value = _py_transition_distance_literal(
        mesh_config.get("transition_distance")
    )
    if transition_distance_value is not None:
        kwargs.append(f"transition_distance={transition_distance_value}")

    transition_growth_value = _number_or_none(mesh_config.get("transition_growth"))
    if transition_growth_value is not None:
        kwargs.append(f"transition_growth={_py_number(transition_growth_value)}")

    edge_hmax_value = _number_or_none(
        mesh_config.get("edge_maximum_element_size")
        if mesh_config.get("edge_maximum_element_size") is not None
        else mesh_config.get("edge_hmax")
    )
    if edge_hmax_value is not None:
        kwargs.append(f"edge_maximum_element_size={_py_number(edge_hmax_value)}")

    edge_thickness_value = _number_or_none(mesh_config.get("edge_thickness"))
    if edge_thickness_value is not None:
        kwargs.append(f"edge_thickness={_py_number(edge_thickness_value)}")

    edge_transition_distance_value = _py_transition_distance_literal(
        mesh_config.get("edge_transition_distance")
    )
    if edge_transition_distance_value is not None:
        kwargs.append(
            f"edge_transition_distance={edge_transition_distance_value}"
        )

    corner_hmax_value = _number_or_none(
        mesh_config.get("corner_maximum_element_size")
        if mesh_config.get("corner_maximum_element_size") is not None
        else mesh_config.get("corner_hmax")
    )
    if corner_hmax_value is not None:
        kwargs.append(f"corner_maximum_element_size={_py_number(corner_hmax_value)}")

    corner_extent_value = _number_or_none(mesh_config.get("corner_extent"))
    if corner_extent_value is not None:
        kwargs.append(f"corner_extent={_py_number(corner_extent_value)}")

    corner_transition_distance_value = _py_transition_distance_literal(
        mesh_config.get("corner_transition_distance")
    )
    if corner_transition_distance_value is not None:
        kwargs.append(
            f"corner_transition_distance={corner_transition_distance_value}"
        )

    boundary_layer_count_value = mesh_config.get("boundary_layer_count")
    if isinstance(boundary_layer_count_value, (int, float)):
        kwargs.append(f"boundary_layer_count={int(boundary_layer_count_value)}")

    boundary_layer_thickness_value = _number_or_none(
        mesh_config.get("boundary_layer_thickness")
    )
    if boundary_layer_thickness_value is not None:
        kwargs.append(
            f"boundary_layer_thickness={_py_number(boundary_layer_thickness_value)}"
        )

    boundary_layer_stretching_value = _number_or_none(
        mesh_config.get("boundary_layer_stretching")
    )
    if boundary_layer_stretching_value is not None:
        kwargs.append(
            f"boundary_layer_stretching={_py_number(boundary_layer_stretching_value)}"
        )

    for key in (
        "boundary_layer_target_surface_tags",
        "boundary_layer_target_curve_tags",
        "boundary_layer_target_surface_selectors",
        "boundary_layer_target_curve_selectors",
    ):
        value = mesh_config.get(key)
        if isinstance(value, list) and value:
            if key.endswith("_tags"):
                kwargs.append(f"{key}={_py_literal([int(tag) for tag in value])}")
            else:
                kwargs.append(f"{key}={_py_literal(value)}")

    if mesh_config.get("optimize") is not None:
        kwargs.append(f"optimize={_py_repr(str(mesh_config['optimize']))}")
    if mesh_config.get("compute_quality") is not None:
        kwargs.append(f"compute_quality={_py_literal(bool(mesh_config['compute_quality']))}")
    if mesh_config.get("per_element_quality") is not None:
        kwargs.append(
            f"per_element_quality={_py_literal(bool(mesh_config['per_element_quality']))}"
        )

    # Swept / through-thickness parameters
    mesh_strategy_value = mesh_config.get("mesh_strategy")
    if isinstance(mesh_strategy_value, str) and mesh_strategy_value.strip():
        kwargs.append(f"mesh_strategy={_py_repr(mesh_strategy_value)}")

    through_thickness_elements_value = mesh_config.get("through_thickness_elements")
    if isinstance(through_thickness_elements_value, (int, float)):
        kwargs.append(f"through_thickness_elements={int(through_thickness_elements_value)}")

    through_thickness_distribution_value = mesh_config.get("through_thickness_distribution")
    if isinstance(through_thickness_distribution_value, str) and through_thickness_distribution_value.strip():
        kwargs.append(f"through_thickness_distribution={_py_repr(through_thickness_distribution_value)}")

    through_thickness_element_ratio_value = _number_or_none(mesh_config.get("through_thickness_element_ratio"))
    if through_thickness_element_ratio_value is not None:
        kwargs.append(f"through_thickness_element_ratio={_py_number(through_thickness_element_ratio_value)}")

    if mesh_config.get("through_thickness_symmetric"):
        kwargs.append("through_thickness_symmetric=True")

    sweep_face_meshing_value = mesh_config.get("sweep_face_meshing")
    if isinstance(sweep_face_meshing_value, str) and sweep_face_meshing_value.strip():
        kwargs.append(f"sweep_face_meshing={_py_repr(sweep_face_meshing_value)}")

    for key in (
        "topology",
        "sweep_direction",
        "element_family",
        "transition_policy",
    ):
        value = mesh_config.get(key)
        if isinstance(value, str) and value.strip():
            kwargs.append(f"{key}={_py_repr(value)}")

    exact_layer_count = mesh_config.get("exact_layer_count")
    if isinstance(exact_layer_count, bool):
        kwargs.append(f"exact_layer_count={_py_literal(exact_layer_count)}")

    periodic_pair_ids = mesh_config.get("periodic_pair_ids")
    if isinstance(periodic_pair_ids, list) and periodic_pair_ids:
        kwargs.append(f"periodic_pair_ids={_py_literal(periodic_pair_ids)}")

    return kwargs


def _render_thin_film_mesh_kwargs(mesh_config: dict[str, object]) -> list[str] | None:
    strategy = mesh_config.get("mesh_strategy")
    topology = mesh_config.get("topology")
    legacy_tetrahedral = isinstance(strategy, str) and strategy.strip() == "thin_film_tetrahedral"
    prismatic = (
        isinstance(strategy, str)
        and strategy.strip() == "swept_prism"
        and topology == "prismatic"
    )
    if not legacy_tetrahedral and not prismatic:
        return None

    distribution = mesh_config.get("through_thickness_distribution")
    if isinstance(distribution, str) and distribution.strip() not in {"", "fixed"}:
        return None
    face_meshing = mesh_config.get("sweep_face_meshing")
    if isinstance(face_meshing, str) and face_meshing.strip() not in {"", "triangular"}:
        return None
    if prismatic and (
        mesh_config.get("sweep_direction") != "auto"
        or mesh_config.get("element_family") != "prism"
        or mesh_config.get("transition_policy") not in {"pyramid_to_tetrahedra", "pure_prism"}
        or not isinstance(mesh_config.get("exact_layer_count"), bool)
        or mesh_config.get("through_thickness_element_ratio") is not None
        or mesh_config.get("through_thickness_symmetric") is True
        or mesh_config.get("order") != 1
    ):
        return None

    kwargs: list[str] = []
    rendered_hmax = _render_mesh_size_literal(
        mesh_config.get("maximum_element_size")
        if mesh_config.get("maximum_element_size") is not None
        else mesh_config.get("hmax")
    )
    if rendered_hmax is not None:
        kwargs.append(f"maximum_element_size={rendered_hmax}")

    hmin_value = _number_or_none(
        mesh_config.get("minimum_element_size")
        if mesh_config.get("minimum_element_size") is not None
        else mesh_config.get("hmin")
    )
    if hmin_value is not None:
        kwargs.append(f"minimum_element_size={_py_number(hmin_value)}")

    order_value = mesh_config.get("order")
    if isinstance(order_value, (int, float)):
        kwargs.append(f"order={int(order_value)}")

    curvature_factor_value = _number_or_none(mesh_config.get("curvature_factor"))
    if curvature_factor_value is not None:
        kwargs.append(f"curvature_factor={_py_number(curvature_factor_value)}")

    narrow_region_resolution_value = _number_or_none(
        mesh_config.get("narrow_region_resolution")
    )
    if narrow_region_resolution_value is not None:
        kwargs.append(
            f"narrow_region_resolution={_py_number(narrow_region_resolution_value)}"
        )

    interface_hmax_value = _number_or_none(mesh_config.get("interface_hmax"))
    if interface_hmax_value is not None:
        kwargs.append(
            f"interface_maximum_element_size={_py_number(interface_hmax_value)}"
        )

    interface_thickness_value = _number_or_none(mesh_config.get("interface_thickness"))
    if interface_thickness_value is not None:
        kwargs.append(f"interface_thickness={_py_number(interface_thickness_value)}")

    transition_distance_value = _py_transition_distance_literal(
        mesh_config.get("transition_distance")
    )
    if transition_distance_value is not None:
        kwargs.append(f"transition_distance={transition_distance_value}")

    edge_hmax_value = _number_or_none(
        mesh_config.get("edge_maximum_element_size")
        if mesh_config.get("edge_maximum_element_size") is not None
        else mesh_config.get("edge_hmax")
    )
    if edge_hmax_value is not None:
        kwargs.append(f"edge_maximum_element_size={_py_number(edge_hmax_value)}")

    edge_thickness_value = _number_or_none(mesh_config.get("edge_thickness"))
    if edge_thickness_value is not None:
        kwargs.append(f"edge_thickness={_py_number(edge_thickness_value)}")

    edge_transition_distance_value = _py_transition_distance_literal(
        mesh_config.get("edge_transition_distance")
    )
    if edge_transition_distance_value is not None:
        kwargs.append(
            f"edge_transition_distance={edge_transition_distance_value}"
        )

    corner_hmax_value = _number_or_none(
        mesh_config.get("corner_maximum_element_size")
        if mesh_config.get("corner_maximum_element_size") is not None
        else mesh_config.get("corner_hmax")
    )
    if corner_hmax_value is not None:
        kwargs.append(f"corner_maximum_element_size={_py_number(corner_hmax_value)}")

    corner_extent_value = _number_or_none(mesh_config.get("corner_extent"))
    if corner_extent_value is not None:
        kwargs.append(f"corner_extent={_py_number(corner_extent_value)}")

    corner_transition_distance_value = _py_transition_distance_literal(
        mesh_config.get("corner_transition_distance")
    )
    if corner_transition_distance_value is not None:
        kwargs.append(
            f"corner_transition_distance={corner_transition_distance_value}"
        )

    layers_value = mesh_config.get("through_thickness_elements")
    if layers_value is not None:
        kwargs.append(
            f"layers={_render_element_layer_count(layers_value, context='thin-film layers')}"
        )

    if prismatic:
        kwargs.append('topology="prismatic"')
        transition = mesh_config.get("transition_policy")
        if isinstance(transition, str) and transition.strip():
            kwargs.append(f"transition={_py_repr(transition)}")
        exact_layers = mesh_config.get("exact_layer_count")
        if isinstance(exact_layers, bool):
            kwargs.append(f"exact_layers={_py_literal(exact_layers)}")

    return kwargs


def _render_swept_mesh_kwargs(mesh_config: dict[str, object]) -> list[str] | None:
    strategy = mesh_config.get("mesh_strategy")
    if strategy not in {"swept_prism", "swept_hex"} or mesh_config.get("topology") is not None:
        return None

    kwargs: list[str] = []
    elements = mesh_config.get("through_thickness_elements")
    if elements is not None:
        kwargs.append(
            f"elements={_render_element_layer_count(elements, context='swept elements')}"
        )
    distribution = mesh_config.get("through_thickness_distribution")
    if isinstance(distribution, str) and distribution.strip():
        kwargs.append(f"distribution={_py_repr(distribution)}")
    element_ratio = _number_or_none(mesh_config.get("through_thickness_element_ratio"))
    if element_ratio is not None:
        kwargs.append(f"element_ratio={_py_number(element_ratio)}")
    if mesh_config.get("through_thickness_symmetric") is True:
        kwargs.append("symmetric=True")
    face_meshing = mesh_config.get("sweep_face_meshing")
    if isinstance(face_meshing, str) and face_meshing.strip():
        kwargs.append(f"face_meshing={_py_repr(face_meshing)}")
    sweep_direction = mesh_config.get("sweep_direction")
    if isinstance(sweep_direction, str) and sweep_direction.strip():
        kwargs.append(f"sweep_direction={_py_repr(sweep_direction)}")
    transition = mesh_config.get("transition_policy")
    if isinstance(transition, str) and transition.strip():
        kwargs.append(f"transition={_py_repr(transition)}")
    exact_layers = mesh_config.get("exact_layer_count")
    if isinstance(exact_layers, bool):
        kwargs.append(f"exact_layers={_py_literal(exact_layers)}")
    return kwargs


def _render_element_layer_count(value: object, *, context: str) -> int:
    if isinstance(value, bool) or not isinstance(value, int):
        raise TypeError(f"{context} must be an integer element-layer count")
    if value < 1:
        raise ValueError(f"{context} must be >= 1")
    return value


def _render_geometry_mesh_call(
    target_var: str,
    mesh_config: dict[str, object],
    *,
    source_root: Path,
) -> str | None:
    thin_film_kwargs = _render_thin_film_mesh_kwargs(mesh_config)
    if thin_film_kwargs is not None:
        base_config = dict(mesh_config)
        for key in (
            "hmax",
            "maximum_element_size",
            "hmin",
            "minimum_element_size",
            "order",
            "curvature_factor",
            "narrow_region_resolution",
            "interface_hmax",
            "interface_thickness",
            "transition_distance",
            "edge_hmax",
            "edge_maximum_element_size",
            "edge_thickness",
            "edge_transition_distance",
            "corner_hmax",
            "corner_maximum_element_size",
            "corner_extent",
            "corner_transition_distance",
            "mesh_strategy",
            "through_thickness_elements",
            "through_thickness_distribution",
            "through_thickness_element_ratio",
            "through_thickness_symmetric",
            "sweep_face_meshing",
            "topology",
            "sweep_direction",
            "element_family",
            "transition_policy",
            "exact_layer_count",
        ):
            base_config.pop(key, None)
        base_kwargs = _render_mesh_kwargs(base_config, source_root=source_root)
        target = (
            f"{target_var}.mesh({', '.join(base_kwargs)})"
            if base_kwargs
            else f"{target_var}.mesh"
        )
        return f"{target}.thin_film({', '.join(thin_film_kwargs)})"
    swept_kwargs = _render_swept_mesh_kwargs(mesh_config)
    if swept_kwargs is not None:
        base_config = dict(mesh_config)
        for key in (
            "mesh_strategy",
            "through_thickness_elements",
            "through_thickness_distribution",
            "through_thickness_element_ratio",
            "through_thickness_symmetric",
            "sweep_face_meshing",
            "sweep_direction",
            "element_family",
            "transition_policy",
            "exact_layer_count",
        ):
            base_config.pop(key, None)
        base_kwargs = _render_mesh_kwargs(base_config, source_root=source_root)
        target = (
            f"{target_var}.mesh({', '.join(base_kwargs)})"
            if base_kwargs
            else f"{target_var}.mesh"
        )
        return f"{target}.swept({', '.join(swept_kwargs)})"
    kwargs = _render_mesh_kwargs(mesh_config, source_root=source_root)
    if kwargs:
        return f"{target_var}.mesh({', '.join(kwargs)})"
    return None


def _render_mesh_size_fields(target_var: str, mesh_config: dict[str, object]) -> list[str]:
    size_fields = mesh_config.get("size_fields")
    if not isinstance(size_fields, list):
        return []
    lines: list[str] = []
    for field in size_fields:
        field_map = _normalize_mapping(field)
        kind = field_map.get("kind")
        params = _normalize_mapping(field_map.get("params"))
        if not isinstance(kind, str) or not params:
            continue
        if any(not isinstance(key, str) or not key.isidentifier() or keyword.iskeyword(key)
               for key in params):
            raise ValueError("Invalid size field keyword")
        # A local rule is serialized again into ProblemIR and the .fms
        # document. Compact .12g would change angles, thresholds and IDs.
        literal = format_literal if kind == "LocalRule" else _py_literal
        rendered_params = ", ".join(
            f"{key}={literal(value)}" for key, value in sorted(params.items())
        )
        if kind == "LocalRule":
            lines.append(f"{target_var}.mesh.local_rule({rendered_params})")
        else:
            lines.append(f"{target_var}.mesh.size_field({_py_repr(kind)}, {rendered_params})")
    return lines


def _render_mesh_operations(target_var: str, mesh_config: dict[str, object]) -> list[str]:
    from fullmag.meshing._curved_operations import CURVED_OPERATIONS, active_object_operations, normalize_operation

    lines: list[str] = []
    for raw_operation in active_object_operations(mesh_config.get("operations")):
        operation = _normalize_mapping(raw_operation)
        kind = operation.get("kind")
        params = _normalize_mapping(operation.get("params"))
        if kind in CURVED_OPERATIONS:
            canonical = normalize_operation(kind, params)
            arguments = ", ".join(f"{key}={format_literal(value)}" for key, value in canonical.items())
            lines.append(f"{target_var}.mesh.{kind}({arguments})")
        elif kind == "optimize":
            method = params.get("method")
            iterations = int(params.get("iterations", 1)) if isinstance(params.get("iterations"), (int, float)) else 1  # type: ignore[arg-type]
            kwargs: list[str] = []
            if isinstance(method, str) and method != "default":
                kwargs.append(f"method={_py_repr(method)}")
            if iterations != 1:
                kwargs.append(f"iterations={iterations}")
            suffix = f"({', '.join(kwargs)})" if kwargs else "()"
            lines.append(f"{target_var}.mesh.optimize{suffix}")
        elif kind == "refine":
            steps = int(params.get("steps", 1)) if isinstance(params.get("steps"), (int, float)) else 1  # type: ignore[arg-type]
            if steps == 1:
                lines.append(f"{target_var}.mesh.refine()")
            else:
                lines.append(f"{target_var}.mesh.refine(steps={steps})")
        elif kind == "smooth":
            iterations = int(params.get("iterations", 1)) if isinstance(params.get("iterations"), (int, float)) else 1  # type: ignore[arg-type]
            if iterations == 1:
                lines.append(f"{target_var}.mesh.smooth()")
            else:
                lines.append(f"{target_var}.mesh.smooth(iterations={iterations})")
        elif kind == "swept":
            swept_kwargs: list[str] = []
            elements = params.get("through_thickness_elements")
            if isinstance(elements, (int, float)):
                swept_kwargs.append(f"elements={int(elements)}")
            distribution = params.get("through_thickness_distribution")
            if isinstance(distribution, str) and distribution != "fixed":
                swept_kwargs.append(f"distribution={_py_repr(distribution)}")
            element_ratio = _number_or_none(params.get("through_thickness_element_ratio"))
            if element_ratio is not None and element_ratio != 1.0:
                swept_kwargs.append(f"element_ratio={_py_number(element_ratio)}")
            if params.get("through_thickness_symmetric"):
                swept_kwargs.append("symmetric=True")
            face_meshing = params.get("sweep_face_meshing")
            if isinstance(face_meshing, str) and face_meshing != "triangular":
                swept_kwargs.append(f"face_meshing={_py_repr(face_meshing)}")
            suffix = f"({', '.join(swept_kwargs)})" if swept_kwargs else "()"
            lines.append(f"{target_var}.mesh.swept{suffix}")
    return lines


def _study_geometry_mesh_configs(
    problem: Problem,
    overrides: dict[str, object],
) -> list[tuple[str, dict[str, object]]]:
    geometries_override = overrides.get("geometries")
    if isinstance(geometries_override, list):
        items: list[tuple[str, dict[str, object]]] = []
        for raw_geometry in geometries_override:
            geometry = _normalize_mapping(raw_geometry)
            name = geometry.get("name")
            if not isinstance(name, str) or not name.strip():
                continue
            mesh = _normalize_mapping(geometry.get("mesh"))
            if mesh.get("mode") is None:
                # Legacy scenes can contain authored controls without a mode.
                for mesh_name in (name, geometry.get("geometry_name")):
                    if isinstance(mesh_name, str) and _normalize_mapping(
                        _export_geometry_mesh_entry(mesh_name, problem)
                    ).get("mode") == "custom":
                        mesh = {**mesh, "mode": "custom"}
                        break
            items.append((name, mesh))
        return items
    return [
        (magnet.name, _normalize_mapping(_export_geometry_mesh_entry(magnet, problem)))
        for magnet in problem.magnets
    ] + [
        (geometry.geometry_name, _normalize_mapping(_export_geometry_mesh_entry(geometry.geometry_name, problem)))
        for geometry in problem.auxiliary_geometries
    ]


def _mesh_entry_requests_build(mesh_config: Mapping[str, object]) -> bool:
    return bool(mesh_config.get("build_requested", False))


def _mesh_entry_requires_explicit_render(mesh_config: Mapping[str, object]) -> bool:
    return (_mesh_mode(mesh_config.get("mode")) == "custom"
            or (mesh_config.get("mode") != "inherit" and bool(mesh_config.get("operations")))
            or _mesh_entry_requests_build(mesh_config) or bool(mesh_config.get("size_fields")))


def _explicit_object_settings(config: dict[str, object]) -> dict[str, object]:
    # Match direct_problem: an inherited background can still own local size
    # fields. Never turn its stale editor sizes or operations into DSL calls.
    if config.get("mode") == "inherit":
        return {key: config[key] for key in ("size_fields", "build_requested") if key in config}
    return config


def _render_object_id_mesh_workflow(
    object_id: str, mesh_config: dict[str, object], *, source_root: Path,
) -> list[str]:
    target = f"study.objects.mesh.by_id({_py_repr(object_id)})"
    call = _render_geometry_mesh_call(target, mesh_config, source_root=source_root)
    lines = [call] if call is not None else []
    lines.extend(_render_mesh_size_fields(target, mesh_config))
    lines.extend(_render_mesh_operations(target, mesh_config))
    if _mesh_entry_requests_build(mesh_config):
        lines.append(f"{target}.mesh.build()")
    return [line.replace(f"{target}.mesh", target) for line in lines]


def _automatic_mesh_body_ids(automatic: Mapping[str, object]) -> tuple[tuple[str, ...], set[str]]:
    def read_ids(key: str) -> tuple[str, ...]:
        value = automatic.get(key, ())
        if not isinstance(value, (list, tuple)) or any(
            not isinstance(object_id, str) or not object_id.strip() for object_id in value
        ):
            raise ValueError(f"automatic_mesh.{key} must be an array of nonempty object IDs")
        if len(set(value)) != len(value):
            raise ValueError(f"automatic_mesh.{key} must contain unique object IDs")
        return tuple(value)

    selected = read_ids("body_object_ids")
    forced = set(read_ids("forced_body_object_ids"))
    if not forced.issubset(selected):
        raise ValueError("automatic_mesh.forced_body_object_ids must be a subset of body_object_ids")
    return selected, forced


def _automatic_mesh_statements(
    automatic: object, meta: StatementMeta,
) -> list[CallStmt]:
    if not isinstance(automatic, Mapping):
        return []
    selected, forced = _automatic_mesh_body_ids(automatic)
    statements = []
    airbox = automatic.get("airbox")
    if isinstance(airbox, Mapping):
        statements.append(CallStmt(
            callee="study.airbox.auto", args=(True,), kwargs=tuple(airbox.items()), meta=meta,
        ))
    for object_id in selected:
        statements.append(CallStmt(
            callee=f"study.objects.mesh.by_id({_py_repr(object_id)}).auto",
            args=(True,),
            kwargs=(('force', True),) if object_id in forced else (),
            meta=meta,
        ))
    return statements


def _render_study_mesh_workflow(
    problem: Problem,
    magnet_vars: dict[str, str],
    *,
    source_root: Path,
    overrides: dict[str, object],
) -> list[str]:
    if _is_pure_fdm_problem(problem):
        return []
    lines: list[str] = []

    workflow = _normalize_mapping(problem.runtime_metadata.get("mesh_workflow"))
    automatic = overrides.get("automatic_mesh", workflow.get("automatic"))
    if automatic:
        from fullmag.runtime.script_builder.render import render_statement

        for statement in _automatic_mesh_statements(
            automatic, StatementMeta(domain="mesh_workflow", field_path="mesh.automatic", surface="study"),
        ):
            lines.extend(render_statement(statement))
    global_mesh = _study_global_mesh_config(problem, overrides)
    global_kwargs = _render_mesh_kwargs(global_mesh, source_root=source_root)
    global_build_requested = bool(global_mesh.get("build_requested", False))
    if global_kwargs:
        lines.append(f"study.objects.mesh.defaults({', '.join(global_kwargs)})")

    for magnet_name, mesh_config in _study_geometry_mesh_configs(problem, overrides):
        if not _mesh_entry_requires_explicit_render(mesh_config):
            continue
        mesh_config = _explicit_object_settings(mesh_config)
        target_var = magnet_vars.get(magnet_name)
        geometries_override = overrides.get("geometries")
        geometry_override = next((
            geometry for geometry in geometries_override
            if isinstance(geometry, Mapping) and geometry.get("name") == magnet_name
        ), {}) if isinstance(geometries_override, list) else {}
        is_auxiliary = geometry_override.get("role", "magnet") != "magnet"
        if is_auxiliary or magnet_name in problem.auxiliary_geometry_object_ids or target_var is None:
            object_id = str(geometry_override.get("object_id") or
                            problem.auxiliary_geometry_object_ids.get(magnet_name, magnet_name))
            lines.extend(_render_object_id_mesh_workflow(object_id, mesh_config, source_root=source_root))
            continue
        mesh_call = _render_geometry_mesh_call(
            target_var,
            mesh_config,
            source_root=source_root,
        )
        if mesh_call is not None:
            lines.append(mesh_call)
        lines.extend(_render_mesh_size_fields(target_var, mesh_config))
        lines.extend(_render_mesh_operations(target_var, mesh_config))
        if _mesh_entry_requests_build(mesh_config):
            lines.append(f"{target_var}.mesh.build()")

    frozen_submesh_call = _render_frozen_magnetic_submesh_call(
        "study",
        global_mesh,
        source_root=source_root,
    )
    if frozen_submesh_call:
        lines.append(frozen_submesh_call)
    from fullmag.meshing._curved_operations import has_shell_profile

    shell = has_shell_profile(workflow)
    persisted_mesh = overrides.get("fem_domain_mesh")
    if shell and persisted_mesh is None:
        persisted_mesh = _export_fem_domain_mesh_reference(problem, source_root=source_root)
    if not (shell and persisted_mesh):
        explicit_domain_mesh_call = _render_domain_mesh_call("study", global_mesh, source_root=source_root)
        if explicit_domain_mesh_call:
            lines.append(explicit_domain_mesh_call)
        elif global_build_requested:
            lines.append("study.build_mesh()" if shell else _mesh_build_call("study", global_mesh))

    if isinstance(persisted_mesh, Mapping):
        source = str(persisted_mesh["source"])
        source_path = Path(source)
        if source_path.is_absolute():
            source_expression = _python_literal(source)
        else:
            lines.append("from pathlib import Path")
            source_expression = (
                f"(Path(__file__).resolve().parent / {_py_repr(source)})"
            )
        lines.append(
            "study.mesh.load("
            f"{source_expression}, "
            f"expected_sha256={_py_repr(str(persisted_mesh['sha256']))}, "
            f"build_requested={_python_literal(persisted_mesh['build_requested'])}"
            ")"
        )
        if shell and global_build_requested and not persisted_mesh["build_requested"]:
            lines.append("study.build_mesh()")

    if not lines:
        return []
    return ["# Mesh", *lines]


def _render_mesh_workflow(
    problem: Problem,
    magnet_vars: dict[str, str],
    *,
    source_root: Path,
    overrides: dict[str, object],
    surface: str,
) -> list[str]:
    if _is_pure_fdm_problem(problem):
        return []
    if surface == "study":
        return _render_study_mesh_workflow(
            problem,
            magnet_vars,
            source_root=source_root,
            overrides=overrides,
        )

    runtime_metadata = _normalize_mapping(problem.runtime_metadata)
    mesh_workflow = _normalize_mapping(runtime_metadata.get("mesh_workflow"))
    fem = problem.discretization.fem if problem.discretization is not None else None
    if not isinstance(fem, FEM) and not mesh_workflow:
        return []

    geometry_mesh_configs = _study_geometry_mesh_configs(problem, overrides)
    explicit_geometry_mesh_configs = [
        (magnet_name, _explicit_object_settings(mesh_config))
        for magnet_name, mesh_config in geometry_mesh_configs
        if _mesh_entry_requires_explicit_render(mesh_config)
    ]
    lines: list[str] = []

    if explicit_geometry_mesh_configs:
        geometry_build_requested = False
        for magnet_name, mesh_config in explicit_geometry_mesh_configs:
            target_var = magnet_vars.get(magnet_name)
            if target_var is None:
                continue
            mesh_call = _render_geometry_mesh_call(
                target_var,
                mesh_config,
                source_root=source_root,
            )
            if mesh_call is not None:
                lines.append(mesh_call)
            lines.extend(_render_mesh_size_fields(target_var, mesh_config))
            lines.extend(_render_mesh_operations(target_var, mesh_config))
            build_requested = _mesh_entry_requests_build(mesh_config)
            geometry_build_requested = geometry_build_requested or build_requested
            if build_requested:
                lines.append(f"{target_var}.mesh.build()")

        global_mesh = _study_global_mesh_config(problem, overrides)
        frozen_submesh_call = _render_frozen_magnetic_submesh_call(
            surface,
            global_mesh,
            source_root=source_root,
        )
        if frozen_submesh_call:
            lines.append(frozen_submesh_call)
        explicit_domain_mesh_call = _render_domain_mesh_call(surface, global_mesh, source_root=source_root)
        if explicit_domain_mesh_call and not geometry_build_requested:
            lines.append(explicit_domain_mesh_call)
        elif bool(global_mesh.get("build_requested", True)) and not geometry_build_requested:
            lines.append(_mesh_build_call(surface, global_mesh))
    else:
        global_mesh = _study_global_mesh_config(problem, overrides)
        kwargs = _render_mesh_kwargs(global_mesh, source_root=source_root)
        if kwargs:
            lines.append(f"{_surface_call(surface, 'mesh')}({', '.join(kwargs)})")
        elif isinstance(fem, FEM):
            lines.append(
                f"{_surface_call(surface, 'mesh')}(maximum_element_size={_py_number(fem.hmax)}, order={fem.order})"
            )

        frozen_submesh_call = _render_frozen_magnetic_submesh_call(
            surface,
            global_mesh,
            source_root=source_root,
        )
        if frozen_submesh_call:
            lines.append(frozen_submesh_call)
        explicit_domain_mesh_call = _render_domain_mesh_call(surface, global_mesh, source_root=source_root)
        if explicit_domain_mesh_call:
            lines.append(explicit_domain_mesh_call)
        elif bool(global_mesh.get("build_requested", True)):
            lines.append(_mesh_build_call(surface, global_mesh))

    if not lines:
        return []
    return ["# Mesh", *lines]


def _mesh_build_call(surface: str, mesh_config: dict[str, object]) -> str:
    build_target = mesh_config.get("build_target")
    build_fn = "build_domain_mesh" if build_target == "domain" else "build_mesh"
    return f"{_surface_call(surface, build_fn)}()"


def _render_frozen_magnetic_submesh_call(
    surface: str,
    mesh_config: dict[str, object],
    *,
    source_root: Path,
) -> str | None:
    raw_source = _normalize_mapping(mesh_config.get("frozen_magnetic_submesh_source"))
    source_value = raw_source.get("mesh_source")
    if not isinstance(source_value, str) or not source_value.strip():
        return None
    raw_markers = raw_source.get("region_markers")
    if not isinstance(raw_markers, list) or not raw_markers:
        return None
    rendered_markers = {}
    for raw_entry in raw_markers:
        entry = _normalize_mapping(raw_entry)
        geometry_name = entry.get("geometry_name")
        marker = entry.get("marker")
        if not isinstance(geometry_name, str) or not geometry_name.strip():
            continue
        if not isinstance(marker, (int, float)):
            continue
        rendered_markers[geometry_name] = int(marker)
    if not rendered_markers:
        return None
    kwargs = [
        f"source={_py_repr(_relativize_path(source_value, source_root))}",
        f"region_markers={_py_literal(rendered_markers)}",
    ]
    air_mesh_source = raw_source.get("air_mesh_source")
    if isinstance(air_mesh_source, str) and air_mesh_source.strip():
        kwargs.append(
            f"air_mesh_source={_py_repr(_relativize_path(air_mesh_source, source_root))}"
        )
    return f"{_surface_call(surface, 'frozen_magnetic_submesh')}({', '.join(kwargs)})"


def _render_domain_mesh_call(
    surface: str,
    mesh_config: dict[str, object],
    *,
    source_root: Path,
) -> str | None:
    source_value = mesh_config.get("domain_mesh_source")
    if not isinstance(source_value, str) or not source_value.strip():
        return None
    raw_markers = mesh_config.get("domain_region_markers")
    if not isinstance(raw_markers, list):
        return None
    rendered_markers = {}
    for raw_entry in raw_markers:
        entry = _normalize_mapping(raw_entry)
        geometry_name = entry.get("geometry_name")
        marker = entry.get("marker")
        if not isinstance(geometry_name, str) or not geometry_name.strip():
            continue
        if not isinstance(marker, (int, float)):
            continue
        rendered_markers[geometry_name] = int(marker)
    if raw_markers and not rendered_markers:
        return None
    kwargs = [
        f"source={_py_repr(_relativize_path(source_value, source_root))}",
        f"region_markers={_py_literal(rendered_markers if raw_markers else [])}",
    ]
    raw_object_region_markers = mesh_config.get("domain_object_region_markers")
    if isinstance(raw_object_region_markers, list):
        rendered_object_region_markers = {}
        for raw_entry in raw_object_region_markers:
            entry = _normalize_mapping(raw_entry)
            geometry_name = entry.get("geometry_name")
            marker = entry.get("marker")
            if not isinstance(geometry_name, str) or not geometry_name.strip():
                continue
            if not isinstance(marker, (int, float)):
                continue
            rendered_object_region_markers[geometry_name] = int(marker)
        if rendered_object_region_markers or not raw_object_region_markers:
            kwargs.append(
                f"object_region_markers={_py_literal(rendered_object_region_markers if raw_object_region_markers else [])}"
            )
    if "domain_marker_owners" in mesh_config:
        owners = []
        for owner in mesh_config["domain_marker_owners"]:
            target = owner["target"]
            target_args = f"object_id={_py_repr(target['object_id'])}"
            if "region_id" in target:
                target_args += f", region_id={_py_repr(target['region_id'])}"
            fields = ", ".join(f"{_py_repr(key)}: {_py_literal(owner[key])}"
                               for key in ("table", "geometry_name", "marker"))
            owners.append("{" + fields + f", 'target': fm.RegionRef({target_args})" + "}")
        kwargs.append("marker_owners=[" + ", ".join(owners) + "]")
    return f"{_surface_call(surface, 'domain_mesh')}({', '.join(kwargs)})"


def _validate_pinned_fem_mesh_source(source: str, source_root: Path) -> str:
    """Resolve and enforce that a pinned FEM mesh stays beneath ``source_root``."""
    raw = Path(source).expanduser()
    resolved_root = source_root.resolve()
    candidate = raw.resolve() if raw.is_absolute() else (resolved_root / raw).resolve()
    try:
        rel = candidate.relative_to(resolved_root)
    except ValueError as exc:
        raise PinnedFemMeshSourceOutsideRoot(
            "Pinned FEM domain mesh must resolve beneath the source script's directory"
        ) from exc
    return rel.as_posix()


def _split_chained_by_id_call(line: str) -> tuple[str, str] | None:
    """Split ``study.objects.mesh.by_id(...)(...)`` at the outer call boundary."""
    prefix = "study.objects.mesh.by_id("
    if not line.startswith(prefix) or not line.endswith(")"):
        return None
    depth = 0
    in_quote: str | None = None
    escaped = False
    first_close: int | None = None
    for idx in range(len(prefix) - 1, len(line)):
        ch = line[idx]
        if in_quote is not None:
            if escaped:
                escaped = False
            elif ch == "\\":
                escaped = True
            elif ch == in_quote:
                in_quote = None
            continue
        if ch in ("'", '"'):
            in_quote = ch
        elif ch == "(":
            depth += 1
        elif ch == ")":
            depth -= 1
            if depth == 0:
                first_close = idx
                break
    if first_close is None or first_close + 1 >= len(line) or line[first_close + 1] != "(":
        return None
    callee = line[: first_close + 1]
    inner = line[first_close + 2 : -1].strip()
    return callee, inner


def _mesh_line_to_statement(line: str, *, meta: StatementMeta) -> StatementNode:
    if line == "from pathlib import Path":
        return ImportStmt(module="pathlib", names=(("Path", None),), meta=meta)
    chained = _split_chained_by_id_call(line)
    if chained is not None:
        chained_callee, chained_inner = chained
        return CallStmt(
            callee=chained_callee,
            args=(RawExpr(chained_inner),) if chained_inner else (),
            meta=meta,
        )
    callee, sep, rest = line.partition("(")
    if sep and rest.endswith(")"):
        inner = rest[:-1].strip()
        return CallStmt(callee=callee, args=(RawExpr(inner),) if inner else (), meta=meta)
    return CallStmt(callee=line, meta=meta)


def emit_mesh_workflow(
    doc_or_payload: AuthoringDoc | Mapping[str, object],
    surface: SurfaceKind = "study",
) -> list[StatementNode]:
    """Emit typed StatementIR nodes for global/per-object/universe/pinned FEM mesh workflows."""
    source_root = Path(".")
    backend = "auto"
    object_vars_by_id: dict[str, str] = {}
    object_roles_by_id: dict[str, str] = {}

    if isinstance(doc_or_payload, AuthoringDoc):
        mesh = _normalize_mapping(doc_or_payload.mesh)
        backend = str(
            doc_or_payload.execution_intent.get("requested_backend")
            or doc_or_payload.execution_intent.get("backend")
            or "auto"
        )
        used_vars: set[str] = set()
        for obj in doc_or_payload.objects:
            obj_name = str(obj.get("name") or obj.get("id") or "body")
            obj_id = str(obj.get("id") or obj.get("object_id") or obj_name)
            var_name = _unique_identifier(_safe_identifier(obj_name), used_vars)
            used_vars.add(var_name)
            role = str(obj.get("role") or "magnet").strip().lower()
            object_vars_by_id[obj_id] = var_name
            object_vars_by_id.setdefault(obj_name, var_name)
            object_roles_by_id[obj_id] = role
            object_roles_by_id.setdefault(obj_name, role)
        raw_root = doc_or_payload.metadata.get("source_root")
        if isinstance(raw_root, (str, Path)) and str(raw_root).strip():
            source_root = Path(raw_root)
    else:
        payload = _normalize_mapping(doc_or_payload)
        mesh = payload["mesh"] if isinstance(payload.get("mesh"), Mapping) else payload
        backend = str(payload.get("backend") or "auto")
        raw_root = payload.get("source_root")
        if isinstance(raw_root, (str, Path)) and str(raw_root).strip():
            source_root = Path(raw_root)

    if backend.lower() == "fdm" and not any(
        mesh.get(k) for k in ("universe", "universe_mesh", "fem_domain_mesh", "shared_domain_mesh")
    ):
        return []

    meta = StatementMeta(domain="mesh_workflow", field_path="mesh", surface=surface)
    body_stmts: list[StatementNode] = []

    universe = mesh.get("universe")
    if isinstance(universe, Mapping):
        u_kwargs = _render_universe_kwargs(universe)
        if u_kwargs and surface == "study":
            body_stmts.append(
                CallStmt(
                    callee="study.universe",
                    kwargs=tuple(u_kwargs.items()),
                    meta=StatementMeta(domain="mesh_workflow", field_path="mesh.universe", surface=surface),
                )
            )

    universe_mesh = mesh.get("universe_mesh")
    if isinstance(universe_mesh, Mapping) and surface == "study":
        um_kwargs = _render_universe_mesh_kwargs(universe_mesh, backend=backend)
        if um_kwargs:
            body_stmts.append(
                CallStmt(
                    callee="study.universe.mesh",
                    kwargs=tuple(um_kwargs.items()),
                    meta=StatementMeta(domain="mesh_workflow", field_path="mesh.universe_mesh", surface=surface),
                )
            )

    global_mesh = _normalize_mapping(mesh.get("global_mesh"))
    global_kwargs = _render_mesh_kwargs(global_mesh, source_root=source_root) if global_mesh else []
    if global_kwargs:
        callee = "study.objects.mesh.defaults" if surface == "study" else f"{_surface_call(surface, 'mesh')}"
        body_stmts.append(
            CallStmt(
                callee=callee,
                args=(RawExpr(", ".join(global_kwargs)),),
                meta=StatementMeta(domain="mesh_workflow", field_path="mesh.global_mesh", surface=surface),
            )
        )

    shell_build = False
    per_object = mesh.get("per_object")
    if isinstance(per_object, Mapping):
        for key, raw_cfg in per_object.items():
            cfg = _normalize_mapping(raw_cfg)
            if not cfg or not _mesh_entry_requires_explicit_render(cfg):
                continue
            obj_id = str(cfg.get("object_id") or key)
            role = str(cfg.get("role") or object_roles_by_id.get(obj_id) or "magnet").strip().lower()
            target_var = str(cfg.get("var_name") or object_vars_by_id.get(obj_id) or _safe_identifier(obj_id))
            cfg = _explicit_object_settings(cfg)
            if cfg.get("operations"):
                from fullmag.meshing._curved_operations import requests_shell_build

                shell_build = shell_build or requests_shell_build(cfg, global_mesh)
            item_meta = StatementMeta(
                domain="mesh_workflow",
                entity_id=obj_id,
                field_path="mesh.per_object",
                surface=surface,
            )
            if role != "magnet" and surface == "study":
                for line in _render_object_id_mesh_workflow(obj_id, cfg, source_root=source_root):
                    body_stmts.append(_mesh_line_to_statement(line, meta=item_meta))
            else:
                mesh_call = _render_geometry_mesh_call(target_var, cfg, source_root=source_root)
                if mesh_call is not None:
                    body_stmts.append(_mesh_line_to_statement(mesh_call, meta=item_meta))
                for line in _render_mesh_size_fields(target_var, cfg):
                    body_stmts.append(_mesh_line_to_statement(line, meta=item_meta))
                for line in _render_mesh_operations(target_var, cfg):
                    body_stmts.append(_mesh_line_to_statement(line, meta=item_meta))
                if _mesh_entry_requests_build(cfg):
                    body_stmts.append(CallStmt(callee=f"{target_var}.mesh.build", meta=item_meta))

    if surface == "study":
        body_stmts.extend(_automatic_mesh_statements(mesh.get("automatic"), meta))

    frozen_call = _render_frozen_magnetic_submesh_call(surface, global_mesh, source_root=source_root) if global_mesh else None
    if frozen_call:
        body_stmts.append(_mesh_line_to_statement(frozen_call, meta=meta))

    domain_call = _render_domain_mesh_call(surface, global_mesh, source_root=source_root) if global_mesh else None
    if domain_call:
        body_stmts.append(_mesh_line_to_statement(domain_call, meta=meta))
    elif shell_build and surface == "study" and not mesh.get("fem_domain_mesh"):
        body_stmts.append(CallStmt(callee="study.build_mesh", meta=meta))
    elif not shell_build and bool(global_mesh.get("build_requested", False)):
        body_stmts.append(_mesh_line_to_statement(_mesh_build_call(surface, global_mesh), meta=meta))

    persisted_mesh = mesh.get("fem_domain_mesh")
    if persisted_mesh is not None:
        if backend.lower() == "fdm":
            raise ValueError("fem_domain_mesh requires the FEM backend")
        if not isinstance(persisted_mesh, Mapping):
            raise ValueError("mesh.fem_domain_mesh must be an object")
        if surface != "study":
            raise ValueError("pinned fem_domain_mesh requires the canonical study API surface")
        raw_source = persisted_mesh.get("source")
        if not isinstance(raw_source, str) or not raw_source.strip():
            raise ValueError("fem_domain_mesh.source must be a non-empty path string")
        rel_source = _validate_pinned_fem_mesh_source(raw_source, source_root)
        validated_mesh = validate_fem_domain_mesh_reference(
            persisted_mesh, context="mesh.fem_domain_mesh"
        )
        body_stmts.append(ImportStmt(module="pathlib", names=(("Path", None),), meta=meta))
        source_expr = RawExpr(f"(Path(__file__).resolve().parent / {_py_repr(rel_source)})")
        load_kwargs: list[tuple[str, object]] = [
            ("expected_sha256", str(validated_mesh["sha256"])),
            ("build_requested", bool(validated_mesh["build_requested"])),
        ]
        body_stmts.append(
            CallStmt(
                callee="study.mesh.load",
                args=(source_expr,),
                kwargs=tuple(load_kwargs),
                meta=StatementMeta(domain="mesh_workflow", field_path="mesh.fem_domain_mesh", surface=surface),
            )
        )
        if shell_build and global_mesh.get("build_requested") and not validated_mesh["build_requested"]:
            body_stmts.append(CallStmt(callee="study.build_mesh", meta=meta))

    if not body_stmts:
        return []
    return [CommentBanner(text="Mesh", blank_before=True, meta=meta), *body_stmts]


register_domain_emitter("mesh_workflow", emit_mesh_workflow)

__all__ = sorted([
    "PinnedFemMeshSourceOutsideRoot",
    "emit_mesh_workflow",
    "_omit_scene_mesh_editor_defaults",
    "_render_scene_mesh_kwargs",
    "_render_universe_kwargs",
    "_render_universe_mesh_kwargs",
    "_mesh_mode",
    "_py_transition_distance_literal",
    "_render_mesh_kwargs",
    "_render_thin_film_mesh_kwargs",
    "_render_swept_mesh_kwargs",
    "_render_element_layer_count",
    "_render_geometry_mesh_call",
    "_render_mesh_size_fields",
    "_render_mesh_operations",
    "_study_geometry_mesh_configs",
    "_mesh_entry_requests_build",
    "_mesh_entry_requires_explicit_render",
    "_render_object_id_mesh_workflow",
    "_render_study_mesh_workflow",
    "_render_mesh_workflow",
    "_mesh_build_call",
    "_render_frozen_magnetic_submesh_call",
    "_render_domain_mesh_call"
])
