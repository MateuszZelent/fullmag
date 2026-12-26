"""Unified geometry/CSG/Array3D/STL, materials, regions, textures, and initial-state domain module."""

from __future__ import annotations

import ast
from collections.abc import Mapping, Sequence
import json
import keyword
import math
from pathlib import Path
import re
from typing import TYPE_CHECKING, Any, Literal

from fullmag.runtime.script_builder.authoring_doc import AuthoringDoc
from fullmag.runtime.script_builder.domains.couplings_boundaries import (
    _render_absorbing_boundary,
)
from fullmag.runtime.script_builder.domains.runtime_solver import (
    _fdm_from_overrides,
    _is_vector3,
    _non_negative_int,
    _normalize_vec3,
    _positive_int,
    _py_lattice_tuple,
    _py_tuple3,
    _python_keyword_args,
    _python_literal,
    _surface_call,
    _uses_canonical_fdm_mesh_authoring,
)
from fullmag.runtime.script_builder.render import register_domain_emitter
from fullmag.runtime.script_builder.statement_ir import (
    AssignStmt,
    CallStmt,
    CommentBanner,
    DEFAULT_STYLE,
    RawExpr,
    StatementMeta,
    StatementNode,
    SurfaceKind,
    format_compact_roundtrip,
    format_float_roundtrip,
    format_literal,
    format_number,
    format_string,
)

if TYPE_CHECKING:
    from fullmag.model.problem import Problem


_ANTENNA_LAYOUT_KINDS = frozenset(
    {
        "cpw",
        "cpwantennalayout",
        "cpw_antenna_layout",
        "microstrip",
        "microstripantennalayout",
        "microstrip_antenna_layout",
        "meander",
        "meanderantennalayout",
        "meander_antenna_layout",
        "inductive_loop",
        "inductivelooplayout",
        "inductive_loop_layout",
        "piecewise_3d_path",
        "piecewisepath3dlayout",
        "piecewise_path_3d_layout",
    }
)

_MASK_MATH_NAMES = frozenset(
    {
        "pi",
        "sin",
        "cos",
        "tan",
        "asin",
        "acos",
        "atan",
        "atan2",
        "sinh",
        "cosh",
        "tanh",
        "exp",
        "log",
        "sqrt",
    }
)


def _py_repr(value: str) -> str:
    return format_string(value, style=DEFAULT_STYLE)


def _py_number(value: float) -> str:
    return format_number(value, exact=False, context="numeric literal")


def _py_float_roundtrip(value: float) -> str:
    return format_float_roundtrip(value)


def _py_literal(value: object) -> str:
    return format_literal(
        value,
        style=DEFAULT_STYLE,
        float_mode="compact",
        allow_none=True,
        context="canonical rewrite",
    )


def _py_parameter_literal(value: object) -> str:
    return format_literal(
        value,
        style=DEFAULT_STYLE,
        float_mode="roundtrip",
        allow_none=True,
        context="parameter rewrite",
    )


def _render_antenna_layout_expr(*args, **kwargs):
    from fullmag.runtime.script_builder.domains.antennas_fields import (
        _render_antenna_layout_expr as _impl,
    )

    return _impl(*args, **kwargs)


def _render_mask_function_def(*args, **kwargs):
    from fullmag.runtime.script_builder.domains.antennas_fields import (
        _render_mask_function_def as _impl,
    )

    return _impl(*args, **kwargs)


from fullmag.model.geometry import (
    ANTENNA_LAYOUT_TYPES,
    ArchWaveguide,
    Array3D,
    ArrayAxisSpec,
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
    quaternion_from_euler_xyz_deg,
)

try:
    from fullmag.runtime.script_builder.extractors import (
        _finite_number,
        _magnet_dmi,
        _magnet_interfacial_dmi_normal,
        _magnet_interfacial_dmi_normal_field,
        _normalize_mapping,
        _normalize_unit_vec3,
        _number_or_none,
    )
    from fullmag.init.magnetization import (
        RandomMagnetization,
        SampledMagnetization,
        UniformMagnetization,
    )
    from fullmag.init.textures import PresetTexture
    from fullmag.model.discretization import FDM, FDMGrid
    from fullmag.model.energy import BulkDMI, InterfacialDMI
    from fullmag.model.problem import Problem
except ModuleNotFoundError:
    def _normalize_mapping(value: object) -> dict[str, object]:
        return dict(value) if isinstance(value, Mapping) else {}

    def _number_or_none(value: object) -> float | None:
        if value is None or isinstance(value, bool):
            return None
        if isinstance(value, (int, float)):
            return float(value) if math.isfinite(float(value)) else None
        if isinstance(value, str):
            stripped = value.strip()
            if not stripped:
                return None
            try:
                num = float(stripped)
            except ValueError:
                return None
            return num if math.isfinite(num) else None
        return None

    def _finite_number(value: object) -> float | None:
        return _number_or_none(value)

    def _normalize_unit_vec3(
        value: object,
        *,
        field: str,
        fallback: tuple[float, float, float] | None = None,
    ) -> tuple[float, float, float]:
        from fullmag.runtime.script_builder.authoring_doc import normalize_unit_axis3

        resolved_fallback = fallback if fallback is not None else (0.0, 0.0, 1.0)
        return tuple(normalize_unit_axis3(value, field=field, fallback=resolved_fallback))  # type: ignore[return-value]


def _scene_float_sequence(
    value: object,
    *,
    count: int | None = None,
) -> tuple[float, ...] | None:
    if isinstance(value, str):
        parts: Sequence[object] = value.split(",")
    elif isinstance(value, (list, tuple)):
        parts = value
    else:
        return None
    if count is not None and len(parts) != count:
        return None
    normalized: list[float] = []
    for part in parts:
        number = _finite_number(part)
        if number is None:
            return None
        normalized.append(number)
    return tuple(normalized) if normalized else None


def _normalize_csg_op(raw_kind: str, params: Mapping[str, object]) -> str | None:
    kind = raw_kind.strip().lower()
    if kind in {"union", "difference", "intersection", "xor"}:
        return kind
    if kind == "csg":
        raw_op = str(params.get("op") or params.get("operation") or "").strip().lower()
        return {
            "union": "union",
            "difference": "difference",
            "subtract": "difference",
            "intersection": "intersection",
            "intersect": "intersection",
            "xor": "xor",
        }.get(raw_op)
    return None


def _render_transform_dict_suffix(
    expr: str,
    transform: Mapping[str, object],
    *,
    name: str | None = None,
) -> str:
    """Append fluent ``.translate(...)`` / ``.rotate(...)`` / ``.scale(...)`` / ``.transform(...)``."""
    raw_t = transform.get("translation")
    if raw_t is None:
        raw_t = transform.get("translate")
    if raw_t is None:
        raw_t = transform.get("offset")
    if raw_t is None:
        raw_t = transform.get("by")
    translation = (
        _scene_float_sequence(raw_t, count=3)
        if raw_t is not None
        else (0.0, 0.0, 0.0)
    )
    if translation is None:
        raise ValueError("Transform translation must contain three finite coordinates.")

    raw_q = transform.get("rotation_quat")
    if raw_q is not None:
        rotation_quat = _scene_float_sequence(raw_q, count=4)
        if rotation_quat is None:
            raise ValueError("Transform rotation_quat must contain four finite components.")
    elif transform.get("euler_xyz_deg") is not None:
        euler = _scene_float_sequence(transform.get("euler_xyz_deg"), count=3)
        if euler is None:
            raise ValueError("Transform euler_xyz_deg must contain three finite angles.")
        rotation_quat = quaternion_from_euler_xyz_deg(euler)
    else:
        rotation_quat = (0.0, 0.0, 0.0, 1.0)

    raw_s = transform.get("scale")
    scale = (
        _scene_float_sequence(raw_s, count=3)
        if raw_s is not None
        else (1.0, 1.0, 1.0)
    )
    if scale is None:
        raise ValueError("Transform scale must contain three finite components.")

    raw_p = transform.get("pivot")
    pivot = (
        _scene_float_sequence(raw_p, count=3)
        if raw_p is not None
        else (0.0, 0.0, 0.0)
    )
    if pivot is None:
        raise ValueError("Transform pivot must contain three finite coordinates.")

    has_t = any(v != 0.0 for v in translation)
    has_q = any(abs(a - b) > 1e-15 for a, b in zip(rotation_quat, (0.0, 0.0, 0.0, 1.0)))
    has_s = any(abs(v - 1.0) > 1e-15 for v in scale)
    has_p = any(v != 0.0 for v in pivot)

    if name is None and not (has_t or has_q or has_s or has_p):
        return expr

    def _vec3(vals: tuple[float, float, float]) -> str:
        return (
            f"({_py_float_roundtrip(vals[0])}, "
            f"{_py_float_roundtrip(vals[1])}, "
            f"{_py_float_roundtrip(vals[2])})"
        )

    def _vec4(vals: tuple[float, float, float, float]) -> str:
        return (
            f"({_py_float_roundtrip(vals[0])}, "
            f"{_py_float_roundtrip(vals[1])}, "
            f"{_py_float_roundtrip(vals[2])}, "
            f"{_py_float_roundtrip(vals[3])})"
        )

    name_kw = f", name={_py_repr(name)}" if name is not None else ""
    if name is None and has_t and not (has_q or has_s or has_p):
        return f"{expr}.translate({_vec3(translation)})"
    if has_q and not (has_t or has_s):
        pivot_kw = f", pivot={_vec3(pivot)}" if has_p else ""
        return f"{expr}.rotate(quat={_vec4(rotation_quat)}{pivot_kw}{name_kw})"
    if has_s and not (has_t or has_q):
        pivot_kw = f", pivot={_vec3(pivot)}" if has_p else ""
        return f"{expr}.scale({_vec3(scale)}{pivot_kw}{name_kw})"

    kwargs: list[str] = []
    if has_t:
        kwargs.append(f"translation={_vec3(translation)}")
    if has_q:
        kwargs.append(f"rotation_quat={_vec4(rotation_quat)}")
    if has_s:
        kwargs.append(f"scale={_vec3(scale)}")
    if has_p:
        kwargs.append(f"pivot={_vec3(pivot)}")
    if name is not None:
        kwargs.append(f"name={_py_repr(name)}")
    return f"{expr}.transform({', '.join(kwargs)})"


def _render_polygon_vertices_literal(raw_vertices: object, *, context: str) -> str:
    if isinstance(raw_vertices, (str, bytes)) or not isinstance(raw_vertices, Sequence) or len(raw_vertices) < 3:
        raise ValueError(f"{context} requires at least 3 2D vertices.")
    rendered: list[str] = []
    for idx, pt in enumerate(raw_vertices):
        pair = _scene_float_sequence(pt, count=2)
        if pair is None:
            raise ValueError(f"{context} vertices_xy[{idx}] must contain two finite numbers.")
        rendered.append(f"({_py_float_roundtrip(pair[0])}, {_py_float_roundtrip(pair[1])})")
    return "[" + ", ".join(rendered) + "]"


def _render_translate_suffix(
    expr: str,
    offset: tuple[float, float, float],
    *,
    name: str | None = None,
) -> str:
    offset_args = ", ".join(_py_float_roundtrip(value) for value in offset)
    if name is not None:
        return f"fm.Translate({expr}, ({offset_args}), name={_py_repr(name)})"
    return f"{expr}.translate(({offset_args}))"


def _translate_geometry_offsets(
    params: Mapping[str, object],
) -> tuple[
    tuple[float, float, float],
    tuple[float, float, float] | None,
] | None:
    """Decode a Translate node and its separate SceneObject translation.

    Older scene documents moved the Translate node's displacement into the
    object's ``translation`` field. Keep accepting that shape when no explicit
    node displacement is present. New canonical ``by`` values take precedence,
    while ``translation`` remains the independent owner transform.
    """
    node_key = next(
        (
            key
            for key in ("offset", "by", "translate", "translation")
            if params.get(key) is not None
        ),
        None,
    )
    if node_key is None:
        return None
    node_offset = _scene_float_sequence(params.get(node_key), count=3)
    if node_offset is None:
        return None

    owner_offset = None
    if node_key != "translation" and params.get("translation") is not None:
        owner_offset = _scene_float_sequence(params.get("translation"), count=3)
        if owner_offset is None:
            return None
    return node_offset, owner_offset


def _fold_fluent_csg(op: str, operand_exprs: list[str], *, name: str | None = None) -> str:
    method = {
        "union": "union",
        "difference": "subtract",
        "intersection": "intersect",
        "xor": "xor",
    }[op]
    acc = operand_exprs[0]
    for index, rhs in enumerate(operand_exprs[1:], start=1):
        name_kw = f", name={_py_repr(name)}" if name is not None and index == len(operand_exprs) - 1 else ""
        acc = f"{acc}.{method}({rhs}{name_kw})"
    return acc


def _render_array3d_suffix(
    child_expr: str,
    raw_axes: object,
    *,
    merge_overlapping: bool = False,
    name: str | None = None,
) -> str:
    if isinstance(raw_axes, (str, bytes)) or not isinstance(raw_axes, Sequence) or len(raw_axes) != 3:
        raise ValueError("Array3D requires exactly 3 axis specifications (x, y, z).")
    default_names = ("x", "y", "z")
    parsed: dict[str, ArrayAxisSpec] = {}
    for idx, raw_ax in enumerate(raw_axes):
        if isinstance(raw_ax, ArrayAxisSpec):
            spec = raw_ax
        elif isinstance(raw_ax, Mapping):
            spec = ArrayAxisSpec.from_ir(raw_ax, default_axis=default_names[idx])  # type: ignore[arg-type]
        else:
            raise ValueError(f"Array3D axes[{idx}] must be an ArrayAxisSpec or mapping.")
        parsed[spec.axis] = spec
    if set(parsed.keys()) != {"x", "y", "z"}:
        raise ValueError("Array3D axes must cover 'x', 'y', and 'z'.")
    ax_x, ax_y, ax_z = parsed["x"], parsed["y"], parsed["z"]
    ordered = (ax_x, ax_y, ax_z)

    def _vec3_lit(vals: tuple[float, float, float]) -> str:
        return (
            f"({_py_float_roundtrip(vals[0])}, "
            f"{_py_float_roundtrip(vals[1])}, "
            f"{_py_float_roundtrip(vals[2])})"
        )

    kwargs: list[str] = []
    for n_key, d_key, ax in (("nx", "dx", ax_x), ("ny", "dy", ax_y), ("nz", "dz", ax_z)):
        eff = ax.effective_count()
        if eff > 1:
            kwargs.append(f"{n_key}={eff}")
        if ax.pitch_m != 0.0 or (eff > 1 and ax.spacing_mode == "lattice_step"):
            kwargs.append(f"{d_key}={_py_float_roundtrip(ax.pitch_m)}")

    dirs = tuple(ax.direction for ax in ordered)
    if any(d != "positive" for d in dirs):
        kwargs.append(f"direction=({_py_repr(dirs[0])}, {_py_repr(dirs[1])}, {_py_repr(dirs[2])})")

    modes = tuple(ax.spacing_mode for ax in ordered)
    if any(m != "lattice_step" for m in modes):
        kwargs.append(f"spacing_mode=({_py_repr(modes[0])}, {_py_repr(modes[1])}, {_py_repr(modes[2])})")

    gaps = tuple(ax.gap_m for ax in ordered)
    if any(g != 0.0 for g in gaps):
        kwargs.append(f"gap={_vec3_lit(gaps)}")

    rels = tuple(ax.relative_factor for ax in ordered)
    if any(r != 1.0 for r in rels):
        kwargs.append(f"relative_factor={_vec3_lit(rels)}")

    extras = tuple(ax.step_translation_extra_m for ax in ordered)
    if any(any(c != 0.0 for c in vec) for vec in extras):
        kwargs.append(
            f"extra_step=({_vec3_lit(extras[0])}, {_vec3_lit(extras[1])}, {_vec3_lit(extras[2])})"
        )

    rots = tuple(ax.step_rotation_euler_deg for ax in ordered)
    if any(any(c != 0.0 for c in vec) for vec in rots):
        kwargs.append(
            f"step_rot_deg=({_vec3_lit(rots[0])}, {_vec3_lit(rots[1])}, {_vec3_lit(rots[2])})"
        )

    scales = tuple(ax.step_scale_factor for ax in ordered)
    if any(any(c != 1.0 for c in vec) for vec in scales):
        kwargs.append(
            f"step_scale=({_vec3_lit(scales[0])}, {_vec3_lit(scales[1])}, {_vec3_lit(scales[2])})"
        )

    if merge_overlapping:
        kwargs.append("merge=True")
    if name is not None:
        kwargs.append(f"name={_py_repr(name)}")

    return f"{child_expr}.array_3d({', '.join(kwargs)})"


def _render_texture_expression(magnetization: Mapping[str, object]) -> str | None:
    kind = str(magnetization.get("kind") or "").lower()
    preset_kind = str(magnetization.get("preset_kind") or "").lower()
    params = magnetization.get("preset_params")
    params = dict(params) if isinstance(params, Mapping) else {}
    if kind in {"sampled_field", "sampled"}:
        return None
    if preset_kind == "uniform":
        direction = params.get("direction")
        if not _is_vector3(direction):
            raise ValueError("Uniform magnetization requires a three-component direction.")
        return f"fm.texture.uniform({_python_literal(tuple(direction))})"
    if preset_kind in {"random", "random_seeded"}:
        seed = _non_negative_int(params.get("seed"))
        if seed is None:
            raise ValueError("Random magnetization requires a non-negative integer seed.")
        return f"fm.texture.random({seed})"
    if preset_kind:
        kwargs = {str(key): value for key, value in params.items()}
        return f"fm.texture.{preset_kind}({_python_keyword_args(kwargs)})"
    value = magnetization.get("value")
    if _is_vector3(value):
        return f"fm.texture.uniform({_python_literal(tuple(value))})"
    return None


def _render_study_magnetization_initializer(initializer: dict[str, object]) -> str:
    kind = initializer.get("kind")
    if kind == "uniform":
        vec = initializer["value"] if "value" in initializer else initializer["direction"]
        expression = f"fm.init.UniformMagnetization({_py_literal(vec)})"
    elif kind in {"random", "random_seeded"}:
        expression = f"fm.init.RandomMagnetization({_py_literal(initializer['seed'])})"
    elif kind == "sampled_field":
        expression = f"fm.init.SampledMagnetization({_py_literal(initializer['values'])})"
    elif kind == "preset_texture":
        expression = _render_preset_texture_expr(
            str(initializer["preset_kind"]), _normalize_mapping(initializer.get("preset_params")),
            mapping=_normalize_mapping(initializer.get("mapping")),
            transform=_normalize_mapping(initializer.get("texture_transform")),
            preset_version=int(initializer["preset_version"]),
            ui_label=initializer.get("ui_label"),
            preview_proxy=initializer.get("preview_proxy"),
        )
    else:
        raise ValueError(f"unsupported study magnetization initializer {kind!r}")
    return expression


def _render_visualization_hint_kwargs(hint: dict[str, object]) -> str:
    """Render kwargs string for a visualization hint dict."""
    parts: list[str] = []
    if "show" in hint:
        parts.append(f"show={_py_literal(hint['show'])}")
    if "mode" in hint and isinstance(hint["mode"], str) and hint["mode"].strip():
        parts.append(f"mode={_py_repr(hint['mode'])}")
    if (
        "active_quantity_id" in hint
        and isinstance(hint["active_quantity_id"], str)
        and hint["active_quantity_id"].strip()
    ):
        parts.append(
            f"active_quantity_id={_py_repr(hint['active_quantity_id'])}"
        )
    return ", ".join(parts)


def _render_geometry_visualization_hints(
    problem: "Problem",
    magnet_vars: dict[str, str],
    runtime_metadata: dict[str, object],
) -> list[str]:
    """Render per-geometry and airbox visualization hints after geometry block."""
    lines: list[str] = []
    visualization_hint = _normalize_mapping(runtime_metadata.get("visualization_hint"))
    if not visualization_hint:
        return lines
    geometry_hints = _normalize_mapping(visualization_hint.get("geometry_hints"))
    if not geometry_hints:
        return lines
    for geom_name, raw_hint in geometry_hints.items():
        hint = _normalize_mapping(raw_hint)
        if not hint:
            continue
        var_name = magnet_vars.get(geom_name)
        if not var_name:
            continue
        kwargs_str = _render_visualization_hint_kwargs(hint)
        if kwargs_str:
            lines.append(f"{var_name}.visualization({kwargs_str})")
    return lines


def _render_geometry_and_materials(
    problem: Problem,
    magnet_vars: dict[str, str],
    *,
    source_root: Path,
    overrides: dict[str, object],
    surface: str,
) -> list[str]:
    geometries_override = overrides.get("geometries")
    if isinstance(geometries_override, list):
        fdm = _fdm_from_overrides(problem, overrides)
        return _render_geometries_from_override(
            geometries_override,
            magnet_vars=magnet_vars,
            source_root=source_root,
            overrides=overrides,
            surface=surface,
            fdm=fdm,
        )

    initial_state_override = _normalize_mapping(overrides.get("initial_state"))
    fdm = _fdm_from_overrides(problem, overrides)
    canonical_fdm = (
        surface == "study"
        and isinstance(fdm, FDM)
        and _uses_canonical_fdm_mesh_authoring(fdm)
    )
    lines = ["# Geometry & Material"]
    for magnet in problem.magnets:
        var_name = magnet_vars[magnet.name]
        object_id_arg = (
            f", object_id={_py_repr(magnet.object_id)}"
            if magnet.object_id is not None
            else ""
        )
        geometry_key = magnet.geometry.geometry_name
        geometry_key_arg = (
            f", geometry_name={_py_repr(geometry_key)}"
            if geometry_key != f"{magnet.name}_geom"
            else ""
        )
        lines.append(
            f"{var_name} = {_surface_call(surface, 'geometry')}({_render_geometry_expr(magnet.geometry, magnet_name=magnet.name, source_root=source_root)}, name={_py_repr(magnet.name)}{object_id_arg}{geometry_key_arg})"
        )
        if canonical_fdm and fdm is not None and fdm.per_magnet:
            grid = fdm.per_magnet.get(magnet.name)
            if grid is not None:
                lines.append(f"{var_name}.mesh(cell_size={_py_lattice_tuple(grid.cell)})")
        if magnet.region is not None and magnet.region.name != magnet.name:
            lines.append(f"{var_name}.region_name = {_py_repr(magnet.region.name)}")
        lines.append(f"{var_name}.Ms = {_py_float_roundtrip(magnet.material.Ms)}")
        lines.append(f"{var_name}.Aex = {_py_float_roundtrip(magnet.material.A)}")
        lines.append(f"{var_name}.alpha = {_py_float_roundtrip(magnet.material.alpha)}")
        lines.extend(
            _render_absorbing_boundary(
                var_name,
                magnet.absorbing_boundary.to_ir()
                if magnet.absorbing_boundary is not None
                else None,
            )
        )
        if magnet.material.Ku1 is not None:
            lines.append(f"{var_name}.Ku1 = {_py_float_roundtrip(magnet.material.Ku1)}")
        if magnet.material.Ku2 is not None:
            lines.append(f"{var_name}.Ku2 = {_py_float_roundtrip(magnet.material.Ku2)}")
        if magnet.material.anisU is not None:
            lines.append(
                f"{var_name}.anisU = ({_py_float_roundtrip(magnet.material.anisU[0])}, "
                f"{_py_float_roundtrip(magnet.material.anisU[1])}, {_py_float_roundtrip(magnet.material.anisU[2])})"
            )
        if magnet.material.Kc1 is not None:
            lines.append(f"{var_name}.Kc1 = {_py_float_roundtrip(magnet.material.Kc1)}")
        if magnet.material.Kc2 is not None:
            lines.append(f"{var_name}.Kc2 = {_py_float_roundtrip(magnet.material.Kc2)}")
        if magnet.material.Kc3 is not None:
            lines.append(f"{var_name}.Kc3 = {_py_float_roundtrip(magnet.material.Kc3)}")
        if magnet.material.anisC1 is not None:
            lines.append(
                f"{var_name}.anisC1 = ({_py_float_roundtrip(magnet.material.anisC1[0])}, "
                f"{_py_float_roundtrip(magnet.material.anisC1[1])}, {_py_float_roundtrip(magnet.material.anisC1[2])})"
            )
        if magnet.material.anisC2 is not None:
            lines.append(
                f"{var_name}.anisC2 = ({_py_float_roundtrip(magnet.material.anisC2[0])}, "
                f"{_py_float_roundtrip(magnet.material.anisC2[1])}, {_py_float_roundtrip(magnet.material.anisC2[2])})"
            )
        rendered_initial_override = _render_initial_state_override(
            initial_state_override,
            magnet_name=magnet.name,
            object_id=magnet.object_id,
            magnet_var=var_name,
            source_root=source_root,
        )
        if rendered_initial_override is not None:
            lines.extend(rendered_initial_override)
        elif magnet.m0 is not None:
            rendered_initial = _render_initial_magnetization(
                magnet.m0,
                magnet_var=var_name,
                source_root=source_root,
            )
            if isinstance(rendered_initial, list):
                lines.extend(rendered_initial)
            else:
                lines.append(rendered_initial)
        dmi = _magnet_dmi(problem, magnet, "Dind", InterfacialDMI)
        if dmi is not None:
            lines.append(f"{var_name}.Dind = {_py_float_roundtrip(dmi)}")
            dmi_normal_field = _magnet_interfacial_dmi_normal_field(problem)
            if dmi_normal_field is not None:
                lines.append(
                    f"{var_name}.dmi_interface_normal = {_render_material_parameter_field_expr(dmi_normal_field)}"
                )
            else:
                dmi_normal = _magnet_interfacial_dmi_normal(problem)
                if dmi_normal is not None and not _is_default_z_normal(dmi_normal):
                    lines.append(
                        f"{var_name}.dmi_interface_normal = ({_py_float_roundtrip(dmi_normal[0])}, "
                        f"{_py_float_roundtrip(dmi_normal[1])}, {_py_float_roundtrip(dmi_normal[2])})"
                    )
        bulk_dmi = _magnet_dmi(problem, magnet, "Dbulk", BulkDMI)
        if bulk_dmi is not None:
            lines.append(f"{var_name}.Dbulk = {_py_float_roundtrip(bulk_dmi)}")
        lines.append("")
    for geometry in problem.auxiliary_geometries:
        role = problem.auxiliary_geometry_roles.get(geometry.geometry_name, "antenna")
        object_id = problem.auxiliary_geometry_object_ids.get(
            geometry.geometry_name, geometry.geometry_name
        )
        if role == "antenna":
            constructor = "antenna_object"
            type_suffix = ""
        elif role == "solid":
            constructor = "solid"
            type_suffix = ""
        else:
            constructor = "geometry_object"
            type_suffix = f", type={_py_repr(role)}"
        lines.append(
            f"{_safe_identifier(geometry.geometry_name)} = {_surface_call(surface, constructor)}({_render_geometry_expr(geometry, magnet_name=geometry.geometry_name, source_root=source_root)}, name={_py_repr(problem.auxiliary_geometry_names.get(geometry.geometry_name, geometry.geometry_name))}{type_suffix}, object_id={_py_repr(object_id)}, geometry_name={_py_repr(geometry.geometry_name)})"
        )
        lines.append("")
    if lines[-1] == "":
        lines.pop()
    return lines


def _render_region_owned_authoring(
    problem: Problem,
    magnet_vars: dict[str, str],
    *,
    source_root: Path,
    overrides: dict[str, object],
    function_names: set[str] | None = None,
) -> tuple[list[str], dict[tuple[str, str], str]]:
    """Regions and material fields. The names of the ``def`` lines written for
    field functions are added to ``function_names``."""
    geometries_override = overrides.get("geometries")
    if isinstance(geometries_override, list):
        return _render_region_owned_authoring_from_override(
            geometries_override,
            magnet_vars=magnet_vars,
            source_root=source_root,
            function_names=function_names,
        )

    lines: list[str] = []
    region_vars: dict[tuple[str, str], str] = {}
    functions = _FieldFunctionRenderer(set(magnet_vars.values()))
    for magnet in problem.magnets:
        magnet_var = magnet_vars[magnet.name]
        live_region_ids = {
            region.region_id for region in magnet.object_regions if region.region_id
        }
        for region_id in magnet.allocated_region_ids:
            if region_id not in live_region_ids:
                lines.append(f"{magnet_var}.regions.reserve_id({_py_repr(region_id)})")
        for index, region in enumerate(magnet.object_regions):
            region_var = _safe_identifier(f"{magnet.name}_{region.name}_region")
            if region_var in region_vars.values():
                region_var = f"{region_var}_{index}"
            region_vars[(magnet.object_id or magnet.name, region.region_id)] = region_var
            kwargs = [
                _py_repr(region.name),
                _render_region_shape_expr_from_payload(region.to_ir()["shape"], region_name=region.name, source_root=source_root),
            ]
            optional_kwargs: list[str] = []
            optional_kwargs.append(f"region_id={_py_repr(region.region_id)}")
            if region.frame != "object":
                optional_kwargs.append(f"frame={_py_repr(region.frame)}")
            if not region.enabled:
                optional_kwargs.append("enabled=False")
            if region.priority:
                optional_kwargs.append(f"priority={int(region.priority)}")
            if region.realization_policy != "inherit":
                optional_kwargs.append(
                    f"realization_policy={_py_repr(region.realization_policy)}"
                )
            call_args = ", ".join([*kwargs, *optional_kwargs])
            lines.append(f"{region_var} = {magnet_var}.add_region({call_args})")
            transition = getattr(region, "material_transition_spec", None)
            if transition is not None:
                transition_kwargs = _render_material_transition_kwargs(transition.to_ir())
                if transition_kwargs:
                    lines.append(
                        f"{region_var}.material_transition({', '.join(transition_kwargs)})"
                    )
            for override in region.material_overrides or []:
                field_expr = _render_material_parameter_field_expr(override.value, functions)
                lines.append(
                    f"{region_var}.set_material({_py_repr(override.parameter)}, {field_expr}, "
                    f"priority={int(override.priority)}, "
                    f"conflict_policy={_py_repr(override.conflict_policy)})"
                )
            if region.mesh_policy:
                mesh_kwargs = _render_region_mesh_policy_kwargs(region.mesh_policy)
                if mesh_kwargs:
                    lines.append(f"{region_var}.mesh({', '.join(mesh_kwargs)})")
            if region.texture_override is not None:
                texture_expr = _render_initial_magnetization_expr(
                    region.texture_override.initial_magnetization,
                    source_root=source_root,
                )
                lines.append(f"{region_var}.texture = {texture_expr}")
    for magnet in problem.magnets:
        magnet_var = magnet_vars[magnet.name]
        for assignment in magnet.material_parameter_fields:
            payload_or_field = assignment.value
            if getattr(assignment.value, "values", None) is not None:
                payload_or_field = {
                    **assignment.value.to_ir(),
                    "values": list(assignment.value.values or ()),
                }
            field_expr = _render_material_parameter_field_expr(payload_or_field, functions)
            if _is_object_alpha_function(
                assignment.to_ir(), magnet_name=magnet.name
            ):
                lines.append(f"{magnet_var}.alpha = {field_expr}")
                continue
            if _is_object_anisotropy_axis_field(
                assignment.to_ir(), magnet_name=magnet.name
            ):
                lines.append(f"{magnet_var}.anisU = {field_expr}")
                continue
            kwargs = [
                _py_repr(assignment.parameter),
                field_expr,
                f"assignment_id={_py_repr(assignment.assignment_id)}",
            ]
            if assignment.region_id is not None:
                region_ref = region_vars.get((magnet.object_id or magnet.name, assignment.region_id))
                if region_ref is not None:
                    kwargs.append(f"region={region_ref}")
                else:
                    kwargs.append(f"region={_py_repr(assignment.region_id)}")
            if assignment.priority:
                kwargs.append(f"priority={int(assignment.priority)}")
            if assignment.conflict_policy != "error":
                kwargs.append(f"conflict_policy={_py_repr(assignment.conflict_policy)}")
            lines.append(f"{magnet_var}.set_material_field({', '.join(kwargs)})")
        for vf in magnet.voronoi_fields:
            lines.append(f"{magnet_var}.material_fields.add({_render_voronoi_field_expr(vf)})")
    return _region_owned_section(lines, functions, function_names), region_vars


def _region_owned_section(
    lines: list[str], functions: _FieldFunctionRenderer, function_names: set[str] | None
) -> list[str]:
    if function_names is not None:
        function_names.update(functions.names())
    if lines:
        return ["# Object-owned regions and material fields", *functions.def_lines, *lines]
    return []


def _is_object_alpha_function(assignment: Mapping[str, object], *, magnet_name: str) -> bool:
    """A function alpha set as ``film.alpha = fm.fields.function(...)``: the
    whole object, the assignment id of that setter, default priority and policy."""
    value = assignment.get("value")
    payload = value.to_ir() if hasattr(value, "to_ir") else value
    return (
        isinstance(payload, Mapping)
        and payload.get("kind") == "function"
        and str(assignment.get("parameter")).lower() == "alpha"
        and assignment.get("assignment_id") == f"{magnet_name}:object:alpha"
        and assignment.get("region_id") is None
        and not assignment.get("priority")
        and assignment.get("conflict_policy", "error") == "error"
    )


def _is_object_anisotropy_axis_field(assignment: Mapping[str, object], *, magnet_name: str) -> bool:
    """Whole-object anisotropy axis field set via ``body.anisU = fm.fields.<kind>(...)``."""
    value = assignment.get("value")
    payload = value.to_ir() if hasattr(value, "to_ir") else value
    return (
        isinstance(payload, Mapping)
        and payload.get("kind") in {"surface_normal", "vector_function", "sampled", "constant"}
        and str(assignment.get("parameter")).lower() in {"anisotropy_axis", "anisotropyaxis", "anisu"}
        and assignment.get("assignment_id") == f"{magnet_name}:object:anisotropy_axis"
        and assignment.get("region_id") is None
        and not assignment.get("priority")
        and assignment.get("conflict_policy", "error") == "error"
    )


def _render_region_owned_authoring_from_override(
    geometries: list[object],
    *,
    magnet_vars: dict[str, str],
    source_root: Path,
    function_names: set[str] | None = None,
) -> tuple[list[str], dict[tuple[str, str], str]]:
    lines: list[str] = []
    region_vars: dict[tuple[str, str], str] = {}
    functions = _FieldFunctionRenderer(set(magnet_vars.values()))
    for geo_obj in geometries:
        g = _normalize_mapping(geo_obj)
        magnet_name = str(g.get("name", ""))
        magnet_var = magnet_vars.get(magnet_name, "body")
        raw_regions = g.get("object_regions")
        object_regions = raw_regions if isinstance(raw_regions, list) else []
        live_region_ids = {
            str(region.get("region_id"))
            for region in object_regions
            if isinstance(region, dict) and region.get("region_id")
        }
        allocated_region_ids = g.get("allocated_region_ids")
        if isinstance(allocated_region_ids, list):
            for raw_region_id in allocated_region_ids:
                region_id = str(raw_region_id)
                if region_id not in live_region_ids:
                    lines.append(f"{magnet_var}.regions.reserve_id({_py_repr(region_id)})")
        for index, raw_region in enumerate(object_regions):
            region = _normalize_mapping(raw_region)
            region_id = str(region.get("region_id") or region.get("id") or "")
            if not region_id:
                continue
            region_name = str(region.get("name") or region_id.rsplit(":", 1)[-1])
            region_var = _safe_identifier(f"{magnet_name}_{region_name}_region")
            if region_var in region_vars.values():
                region_var = f"{region_var}_{index}"
            object_id = str(g.get("object_id") or g.get("id") or magnet_name)
            region_vars[(object_id, region_id)] = region_var
            kwargs = [
                _py_repr(region_name),
                _render_region_shape_expr_from_payload(
                    region.get("shape"),
                    region_name=region_name,
                    source_root=source_root,
                ),
            ]
            optional_kwargs = [f"region_id={_py_repr(region_id)}"]
            frame = region.get("frame")
            if isinstance(frame, str) and frame != "object":
                optional_kwargs.append(f"frame={_py_repr(frame)}")
            if region.get("enabled") is False:
                optional_kwargs.append("enabled=False")
            priority = region.get("priority")
            if priority:
                optional_kwargs.append(f"priority={int(priority)}")
            realization_policy = region.get("realization_policy")
            if isinstance(realization_policy, str) and realization_policy != "inherit":
                optional_kwargs.append(
                    f"realization_policy={_py_repr(realization_policy)}"
                )
            call_args = ", ".join([*kwargs, *optional_kwargs])
            lines.append(f"{region_var} = {magnet_var}.add_region({call_args})")
            transition = _normalize_mapping(region.get("material_transition"))
            if transition:
                transition_kwargs = _render_material_transition_kwargs(transition)
                if transition_kwargs:
                    lines.append(
                        f"{region_var}.material_transition({', '.join(transition_kwargs)})"
                    )
            material_overrides = region.get("material_overrides")
            if isinstance(material_overrides, list):
                for raw_override in material_overrides:
                    override = _normalize_mapping(raw_override)
                    field_expr = _render_material_parameter_field_expr(
                        override.get("value"), functions
                    )
                    lines.append(
                        f"{region_var}.set_material({_py_repr(str(override.get('parameter')))}, {field_expr}, "
                        f"priority={int(override.get('priority', 0))}, "
                        f"conflict_policy={_py_repr(str(override.get('conflict_policy', 'error')))})"
                    )
            mesh_policy = _normalize_mapping(region.get("mesh_policy"))
            if mesh_policy:
                mesh_kwargs = _render_region_mesh_policy_kwargs(mesh_policy)
                if mesh_kwargs:
                    lines.append(f"{region_var}.mesh({', '.join(mesh_kwargs)})")
            texture_override = _normalize_mapping(region.get("texture_override"))
            texture = texture_override.get("initial_magnetization")
            if isinstance(texture, dict):
                texture_expr = _render_initial_magnetization_expr_from_payload(
                    texture,
                    source_root=source_root,
                )
                if texture_expr is not None:
                    lines.append(f"{region_var}.texture = {texture_expr}")
    for geo_obj in geometries:
        g = _normalize_mapping(geo_obj)
        magnet_name = str(g.get("name", ""))
        magnet_var = magnet_vars.get(magnet_name, "body")
        object_id = str(g.get("object_id") or g.get("id") or magnet_name)
        raw_assignments = g.get("material_parameter_fields")
        assignments = raw_assignments if isinstance(raw_assignments, list) else []
        uniaxial_override = _physics_stack_uniaxial_params(
            g.get("physics_stack") if isinstance(g.get("physics_stack"), list) else []
        )
        emitted_axis_field_in_stack = bool(
            uniaxial_override is not None
            and isinstance(uniaxial_override.get("axis_field"), Mapping)
        )
        for raw_assignment in assignments:
            assignment = _normalize_mapping(raw_assignment)
            field_expr = _render_material_parameter_field_expr(assignment.get("value"), functions)
            if _is_object_alpha_function(assignment, magnet_name=magnet_name):
                lines.append(f"{magnet_var}.alpha = {field_expr}")
                continue
            if _is_object_anisotropy_axis_field(assignment, magnet_name=magnet_name):
                if not emitted_axis_field_in_stack:
                    lines.append(f"{magnet_var}.anisU = {field_expr}")
                continue
            kwargs = [
                _py_repr(str(assignment.get("parameter"))),
                field_expr,
                f"assignment_id={_py_repr(str(assignment.get('assignment_id')))}",
            ]
            region_id = assignment.get("region_id")
            if isinstance(region_id, str) and region_id:
                region_ref = region_vars.get((object_id, region_id))
                if region_ref is not None:
                    kwargs.append(f"region={region_ref}")
                else:
                    kwargs.append(f"region={_py_repr(region_id)}")
            priority = assignment.get("priority")
            if priority:
                kwargs.append(f"priority={int(priority)}")
            conflict_policy = assignment.get("conflict_policy")
            if isinstance(conflict_policy, str) and conflict_policy != "error":
                kwargs.append(f"conflict_policy={_py_repr(conflict_policy)}")
            lines.append(f"{magnet_var}.set_material_field({', '.join(kwargs)})")
        raw_voronoi = g.get("voronoi_fields")
        if isinstance(raw_voronoi, list):
            for raw_vf in raw_voronoi:
                vf = _normalize_mapping(raw_vf)
                if vf:
                    lines.append(f"{magnet_var}.material_fields.add({_render_voronoi_field_expr(vf)})")
    return _region_owned_section(lines, functions, function_names), region_vars


def _render_voronoi_field_expr(field_or_payload: object) -> str:
    payload = (
        field_or_payload.to_ir("body")
        if hasattr(field_or_payload, "to_ir")
        else _normalize_mapping(field_or_payload)
    )
    args = [
        f"grain_size={_py_float_roundtrip(float(payload['grain_size']))}",
        f"seed={int(payload['seed'])}",
        f"ms_std={_py_float_roundtrip(float(payload.get('ms_std', 0.0)))}",
        f"ku1_mean={_py_float_roundtrip(float(payload.get('ku1_mean', 0.0)))}",
        f"ku1_std={_py_float_roundtrip(float(payload.get('ku1_std', 0.0)))}",
        f"axis_distribution={_py_repr(str(payload.get('axis_distribution', 'uniform_3d')))}",
        f"gb_exchange_scale={_py_float_roundtrip(float(payload.get('gb_exchange_scale', 1.0)))}",
    ]
    if payload.get("cone_angle_rad") is not None:
        args.append(f"cone_angle_rad={_py_float_roundtrip(float(payload['cone_angle_rad']))}")
    if payload.get("cone_axis") is not None:
        axis = tuple(float(c) for c in payload["cone_axis"])
        args.append(
            "cone_axis=("
            + ", ".join(_py_float_roundtrip(c) for c in axis)
            + ")"
        )
    return f"fm.fields.voronoi({', '.join(args)})"


def _render_region_shape_expr_from_payload(
    raw_shape: object,
    *,
    region_name: str,
    source_root: Path,
) -> str:
    shape = _normalize_mapping(raw_shape)
    kind = str(shape.get("kind") or "")
    if kind == "box":
        params = {"size": shape.get("size"), "translation": shape.get("center")}
        return _render_geometry_expr_from_override(
            "Box",
            params,
            name=region_name,
            source_root=source_root,
        )
    if kind == "cylinder":
        params = {
            "radius": shape.get("radius"),
            "height": shape.get("height"),
            "translation": shape.get("center"),
            "axis": shape.get("axis"),
        }
        return _render_geometry_expr_from_override(
            "Cylinder",
            params,
            name=region_name,
            source_root=source_root,
        )
    if kind == "sphere":
        radius = shape.get("radius")
        params = {"rx": radius, "ry": radius, "rz": radius, "translation": shape.get("center")}
        return _render_geometry_expr_from_override(
            "Ellipsoid",
            params,
            name=region_name,
            source_root=source_root,
        )
    if kind == "csg":
        # The public region API accepts the canonical shape IR dictionary.
        # Preserve its complete expression; a bounding box changes support.
        return _py_literal(shape)
    raise ValueError(f"unsupported object region shape kind {kind!r} in canonical export")


def _render_initial_magnetization_expr_from_payload(
    payload: dict[str, object],
    *,
    source_root: Path,
) -> str | None:
    kind = str(payload.get("kind") or "")
    if kind in {"preset_texture", "sampled_field"}:
        return _render_study_magnetization_initializer(payload)
    if kind == "uniform":
        value = payload.get("value")
        if isinstance(value, list) and len(value) == 3:
            return (
                "fm.texture.uniform("
                f"{_py_number(float(value[0]))}, "
                f"{_py_number(float(value[1]))}, "
                f"{_py_number(float(value[2]))})"
            )
    if kind == "random":
        seed = payload.get("seed")
        return f"fm.texture.random(seed={int(seed) if seed is not None else 1})"
    if kind in {"file", "sampled"}:
        source_path = payload.get("source_path")
        if isinstance(source_path, str) and source_path:
            return f"fm.texture.loadfile({_py_repr(_relativize_path(source_path, source_root))})"
    return None


def _region_mesh_policy_items(mesh_policy: Mapping[str, object]) -> tuple[tuple[str, object], ...]:
    keys = [
        "maximum_element_size",
        "minimum_element_size",
        "transition_distance",
        "order",
    ]
    return tuple((key, mesh_policy[key]) for key in keys if mesh_policy.get(key) is not None)


def _render_region_mesh_policy_kwargs(mesh_policy: dict[str, object]) -> list[str]:
    return [f"{key}={_py_literal(value)}" for key, value in _region_mesh_policy_items(mesh_policy)]


def _render_material_transition_kwargs(transition: dict[str, object]) -> list[str]:
    kind = str(transition.get("kind") or "")
    kwargs: list[str] = []
    if kind and kind != "mesh_relative":
        kwargs.append(f"kind={_py_repr(kind)}")
    if transition.get("cells") is not None:
        kwargs.append(f"cells={int(transition['cells'])}")
    if transition.get("width") is not None:
        kwargs.append(f"width={_py_parameter_literal(transition['width'])}")
    scope = transition.get("scope")
    if isinstance(scope, str) and scope != "boundary" and kind != "sharp":
        kwargs.append(f"scope={_py_repr(scope)}")
    return kwargs


def _render_material_parameter_field_expr(
    value: object, functions: "_FieldFunctionRenderer | None" = None
) -> str:
    payload = value.to_ir() if hasattr(value, "to_ir") else value
    if not isinstance(payload, dict):
        raise ValueError("material parameter field must render from a dict payload")
    kind = payload.get("kind")
    if kind == "function":
        if functions is None:
            raise ValueError("a function material field needs the field-function renderer")
        return functions.call(payload)
    if kind == "constant":
        args = [_py_parameter_literal(payload.get("value"))]
        unit = payload.get("unit")
        if unit is not None:
            args.append(f"unit={_py_repr(str(unit))}")
        return f"fm.fields.constant({', '.join(args)})"
    if kind == "linear":
        kwargs = [
            f"base={_py_parameter_literal(payload.get('base'))}",
            f"gradient={_py_parameter_literal(payload.get('gradient'))}",
        ]
        frame = payload.get("frame")
        if frame not in (None, "object"):
            kwargs.append(f"frame={_py_repr(str(frame))}")
        unit = payload.get("unit")
        if unit is not None:
            kwargs.append(f"unit={_py_repr(str(unit))}")
        return f"fm.fields.linear({', '.join(kwargs)})"
    if kind == "radial":
        kwargs = [
            f"center={_py_parameter_literal(payload.get('center'))}",
            f"radius={_py_parameter_literal(payload.get('radius'))}",
            f"inside={_py_parameter_literal(payload.get('inside'))}",
            f"outside={_py_parameter_literal(payload.get('outside'))}",
        ]
        frame = payload.get("frame")
        if frame not in (None, "object"):
            kwargs.append(f"frame={_py_repr(str(frame))}")
        unit = payload.get("unit")
        if unit is not None:
            kwargs.append(f"unit={_py_repr(str(unit))}")
        return f"fm.fields.radial({', '.join(kwargs)})"
    if kind == "sampled":
        raw_values = payload.get("values")
        kwargs = [
            f"asset_id={_py_repr(str(payload.get('asset_id')))}",
            f"component_count={int(payload.get('component_count', 1))}",
            f"location={_py_repr(str(payload.get('location')))}",
            f"unit={_py_repr(str(payload.get('unit')))}",
        ]
        if isinstance(raw_values, (list, tuple)):
            kwargs.append(f"values=[{', '.join(_py_float_roundtrip(float(v)) for v in raw_values)}]")
        return f"fm.fields.sampled({', '.join(kwargs)})"
    if kind == "surface_normal":
        kwargs = []
        polarity = str(payload.get("polarity") or "outward")
        source = str(payload.get("source") or "auto")
        if polarity != "outward":
            kwargs.append(f"polarity={_py_repr(polarity)}")
        if source != "auto":
            kwargs.append(f"source={_py_repr(source)}")
        unit = payload.get("unit")
        if unit is not None:
            kwargs.append(f"unit={_py_repr(str(unit))}")
        return f"fm.fields.surface_normal({', '.join(kwargs)})"
    if kind == "vector_function":
        fn = _normalize_mapping(payload.get("function"))
        outputs = list(fn.get("outputs") or ())
        if len(outputs) != 3:
            raise ValueError("vector_function material field requires 3 outputs")
        if fn.get("name") is None and not fn.get("locals"):
            tuple_expr = f"({_py_repr(str(outputs[0]))}, {_py_repr(str(outputs[1]))}, {_py_repr(str(outputs[2]))})"
            arguments = [tuple_expr]
        elif functions is not None:
            arguments = [functions.vector_def_name(fn)]
        else:
            tuple_expr = f"({_py_repr(str(outputs[0]))}, {_py_repr(str(outputs[1]))}, {_py_repr(str(outputs[2]))})"
            arguments = [tuple_expr]
        arguments.extend(
            f"{item['name']}={_py_float_roundtrip(float(item['value']))}"
            for item in fn.get("parameters") or []
        )
        frame = payload.get("frame")
        if frame not in (None, "object"):
            arguments.append(f"frame={_py_repr(str(frame))}")
        unit = payload.get("unit")
        if unit is not None:
            arguments.append(f"unit={_py_repr(str(unit))}")
        return f"fm.fields.vector_function({', '.join(arguments)})"
    raise ValueError(f"unsupported material parameter field kind {kind!r}")


class _FieldFunctionRenderer:
    """Renders ``fm.fields.function`` calls of one script section.

    A field written as an equation string (``FunctionIR.name`` absent, no
    locals) is written back as a string; a field written as a ``def`` gets one
    ``def`` per distinct function, collected in ``def_lines`` for the start of
    the section, and a call by name.
    """

    def __init__(self, taken: set[str]) -> None:
        self._taken = (
            set(taken)
            | set(_MASK_MATH_NAMES)
            | {"abs", "min", "max", "heaviside", "x", "y", "z", "t", "study", "fm"}
        )
        self._defs: dict[str, str] = {}
        self.def_lines: list[str] = []

    def names(self) -> set[str]:
        return set(self._defs.values())

    def call(self, payload: Mapping[str, object]) -> str:
        function = _normalize_mapping(payload.get("function"))
        if _field_function_is_text(function):
            arguments = [_py_repr(str(function["outputs"][0]))]
        else:
            arguments = [self._def_name(function)]
        # Exact literals: a parameter must survive the round trip bit for bit.
        arguments.extend(
            f"{item['name']}={_py_float_roundtrip(float(item['value']))}"
            for item in function.get("parameters") or []
        )
        frame = payload.get("frame")
        if frame not in (None, "object"):
            arguments.append(f"frame={_py_repr(str(frame))}")
        unit = payload.get("unit")
        if unit is not None:
            arguments.append(f"unit={_py_repr(str(unit))}")
        return f"fm.fields.function({', '.join(arguments)})"

    def _def_name(self, function: Mapping[str, object]) -> str:
        body_key = json.dumps(
            {key: function.get(key) for key in ("name", "locals", "outputs")}
            | {"parameters": [item["name"] for item in function.get("parameters") or []]},
            sort_keys=True,
        )
        name = self._defs.get(body_key)
        if name is None:
            name = _unique_identifier(str(function.get("name") or "material_field"), self._taken)
            self._defs[body_key] = name
            self.def_lines.extend(_render_mask_function_def("field", name, function))
            self.def_lines.extend(["", ""])
        return name

    def vector_def_name(self, function: Mapping[str, object]) -> str:
        body_key = json.dumps(
            {"kind": "vector_field"}
            | {key: function.get(key) for key in ("name", "locals", "outputs")}
            | {"parameters": [item["name"] for item in function.get("parameters") or []]},
            sort_keys=True,
        )
        name = self._defs.get(body_key)
        if name is None:
            name = _unique_identifier(
                str(function.get("name") or "vector_material_field"), self._taken
            )
            self._defs[body_key] = name
            self.def_lines.extend(_render_mask_function_def("mask", name, function))
            self.def_lines.extend(["", ""])
        return name


def _field_function_is_text(function: Mapping[str, object]) -> bool:
    """An equation string: no function name, no locals, one output."""
    return (
        function.get("name") is None
        and not function.get("locals")
        and len(function.get("outputs") or ()) == 1
    )


def _material_field_function_payloads(
    problem: Problem | None, geometries: object
) -> list[dict[str, object]]:
    """``function`` material fields of a script: the builder's geometries replace
    the problem's magnets, as in ``_render_region_owned_authoring``."""
    values: list[object] = []
    if isinstance(geometries, list):
        for raw_geometry in geometries:
            geometry = _normalize_mapping(raw_geometry)
            for raw_region in geometry.get("object_regions") or []:
                for raw_override in _normalize_mapping(raw_region).get("material_overrides") or []:
                    values.append(_normalize_mapping(raw_override).get("value"))
            for raw_assignment in geometry.get("material_parameter_fields") or []:
                values.append(_normalize_mapping(raw_assignment).get("value"))
    elif problem is not None:
        for magnet in problem.magnets:
            for region in magnet.object_regions:
                values.extend(override.value for override in region.material_overrides or [])
            values.extend(assignment.value for assignment in magnet.material_parameter_fields)
    payloads = [value.to_ir() if hasattr(value, "to_ir") else value for value in values]
    return [
        payload
        for payload in payloads
        if isinstance(payload, dict) and payload.get("kind") == "function"
    ]


def _field_function_math_names(payloads: Sequence[Mapping[str, object]]) -> set[str]:
    """``math`` names read by the ``def`` bodies of field functions; equation
    strings are not executed and need no import."""
    used: set[str] = set()
    for payload in payloads:
        function = _normalize_mapping(payload.get("function"))
        if _field_function_is_text(function):
            continue
        texts = [str(local["expression"]) for local in function.get("locals") or []]
        texts.extend(str(output) for output in function.get("outputs") or [])
        for text in texts:
            used.update(_IDENTIFIER_TOKEN.findall(text))
    return {name for name in _MASK_MATH_NAMES if name in used}


def _render_geometries_from_override(
    geometries: list[object],
    *,
    magnet_vars: dict[str, str],
    source_root: Path,
    overrides: dict[str, object],
    surface: str,
    fdm: FDM | None,
) -> list[str]:
    initial_state_override = _normalize_mapping(overrides.get("initial_state"))
    lines = ["# Geometry & Material"]
    for geo_obj in geometries:
        g = _normalize_mapping(geo_obj)
        name = str(g.get("name", ""))
        role = str(g.get("role") or "magnet")
        var_name = magnet_vars.get(name, _safe_identifier(name or "body"))

        kind = str(g.get("geometry_kind", "Box"))
        params = _normalize_mapping(g.get("geometry_params"))
        expr = _render_geometry_expr_from_override(
            kind,
            params,
            name=name,
            source_root=source_root,
        )

        object_id = g.get("object_id")
        object_id_arg = (
            f", object_id={_py_repr(object_id)}"
            if isinstance(object_id, str) and object_id
            else ""
        )
        geometry_key = g.get("geometry_name")
        if geometry_key is not None:
            object_id_arg += f", geometry_name={_py_repr(geometry_key)}"
        if role != "magnet":
            if role == "antenna":
                lines.append(
                    f"{var_name} = {_surface_call(surface, 'antenna_object')}({expr}, name={_py_repr(name)}{object_id_arg})"
                )
            elif role == "solid":
                lines.append(
                    f"{var_name} = {_surface_call(surface, 'solid')}({expr}, name={_py_repr(name)}{object_id_arg})"
                )
            else:
                lines.append(
                    f"{var_name} = {_surface_call(surface, 'geometry_object')}({expr}, "
                    f"name={_py_repr(name)}, type={_py_repr(role)}{object_id_arg})"
                )
            lines.append("")
            continue

        lines.append(
            f"{var_name} = {_surface_call(surface, 'geometry')}({expr}, name={_py_repr(name)}{object_id_arg})"
        )
        if (
            surface == "study"
            and isinstance(fdm, FDM)
            and _uses_canonical_fdm_mesh_authoring(fdm)
            and isinstance(fdm.per_magnet, Mapping)
        ):
            grid = fdm.per_magnet.get(name)
            if isinstance(grid, FDMGrid):
                lines.append(f"{var_name}.mesh(cell_size={_py_lattice_tuple(grid.cell)})")
        region_name = g.get("region_name")
        if isinstance(region_name, str) and region_name and region_name != name:
            lines.append(f"{var_name}.region_name = {_py_repr(region_name)}")

        mat = _normalize_mapping(g.get("material"))
        lines.append(f"{var_name}.Ms = {_py_float_roundtrip(float(str(mat.get('Ms', 800000))))}")
        lines.append(f"{var_name}.Aex = {_py_float_roundtrip(float(str(mat.get('Aex', 1.3e-11))))}")
        lines.append(f"{var_name}.alpha = {_py_float_roundtrip(float(str(mat.get('alpha', 0.02))))}")
        lines.extend(_render_absorbing_boundary(var_name, g.get("absorbing_boundary")))
        dmi_selection = _resolve_geometry_dmi_selection(
            g.get("physics_stack"),
            material=mat,
        )
        physics_stack = dmi_selection["physics_stack"]  # type: ignore[assignment]
        dmi = dmi_selection["dind"]
        if dmi is not None:
            lines.append(f"{var_name}.Dind = {_py_float_roundtrip(dmi)}")  # type: ignore[arg-type]
            dmi_normal_field = dmi_selection.get("dmi_interface_normal_field")
            if isinstance(dmi_normal_field, Mapping):
                lines.append(
                    f"{var_name}.dmi_interface_normal = {_render_material_parameter_field_expr(dmi_normal_field)}"
                )
            else:
                dmi_normal = dmi_selection["dmi_interface_normal"]
                if dmi_normal is not None:
                    lines.append(
                        f"{var_name}.dmi_interface_normal = ({_py_float_roundtrip(dmi_normal[0])}, "  # type: ignore[index]
                        f"{_py_float_roundtrip(dmi_normal[1])}, {_py_float_roundtrip(dmi_normal[2])})"  # type: ignore[index]
                    )
        bulk_dmi = dmi_selection["dbulk"]
        if bulk_dmi is not None:
            lines.append(f"{var_name}.Dbulk = {_py_float_roundtrip(bulk_dmi)}")  # type: ignore[arg-type]
        uniaxial = _physics_stack_uniaxial_params(physics_stack)
        if uniaxial is not None:
            ku1_val = uniaxial["ku1"]  # type: ignore[index]
            ku2_val = uniaxial["ku2"]  # type: ignore[index]
            lines.append(f"{var_name}.Ku1 = {_py_float_roundtrip(ku1_val)}")  # type: ignore[arg-type]
            if ku2_val != 0.0:
                lines.append(f"{var_name}.Ku2 = {_py_float_roundtrip(ku2_val)}")  # type: ignore[arg-type]
            axis_field = uniaxial.get("axis_field")
            if isinstance(axis_field, Mapping):
                lines.append(
                    f"{var_name}.anisU = {_render_material_parameter_field_expr(axis_field)}"
                )
            else:
                axis = uniaxial["axis"]  # type: ignore[index]
                axis0 = axis[0]  # type: ignore[index]
                axis1 = axis[1]  # type: ignore[index]
                axis2 = axis[2]  # type: ignore[index]
                lines.append(
                    f"{var_name}.anisU = ({_py_float_roundtrip(axis0)}, {_py_float_roundtrip(axis1)}, {_py_float_roundtrip(axis2)})"
                )
        cubic = _physics_stack_cubic_params(physics_stack)
        if cubic is not None:
            kc1_val = cubic["kc1"]  # type: ignore[index]
            kc2_val = cubic["kc2"]  # type: ignore[index]
            kc3_val = cubic["kc3"]  # type: ignore[index]
            axis1 = cubic["axis1"]  # type: ignore[index]
            axis2 = cubic["axis2"]  # type: ignore[index]
            lines.append(f"{var_name}.Kc1 = {_py_float_roundtrip(kc1_val)}")  # type: ignore[arg-type]
            lines.append(f"{var_name}.Kc2 = {_py_float_roundtrip(kc2_val)}")  # type: ignore[arg-type]
            lines.append(f"{var_name}.Kc3 = {_py_float_roundtrip(kc3_val)}")  # type: ignore[arg-type]
            lines.append(
                f"{var_name}.anisC1 = ({_py_float_roundtrip(axis1[0])}, {_py_float_roundtrip(axis1[1])}, {_py_float_roundtrip(axis1[2])})"
            )
            lines.append(
                f"{var_name}.anisC2 = ({_py_float_roundtrip(axis2[0])}, {_py_float_roundtrip(axis2[1])}, {_py_float_roundtrip(axis2[2])})"
            )

        rendered_initial_override = _render_initial_state_override(
            initial_state_override,
            magnet_name=name,
            object_id=str(g.get("object_id") or g.get("id") or "") or None,
            magnet_var=var_name,
            source_root=source_root,
        )
        if rendered_initial_override is not None:
            lines.extend(rendered_initial_override)
        else:
            mag = _normalize_mapping(g.get("magnetization"))
            mag_kind = str(mag.get("kind", "uniform"))
            if mag_kind == "uniform":
                val = mag.get("value")
                if isinstance(val, list) and len(val) == 3:
                    lines.append(f"{var_name}.m = fm.texture.uniform({_py_number(float(val[0]))}, {_py_number(float(val[1]))}, {_py_number(float(val[2]))})")
            elif mag_kind == "random":
                seed = mag.get("seed")
                lines.append(f"{var_name}.m = fm.texture.random(seed={int(str(seed)) if seed is not None else 1})")
            elif mag_kind in {"file", "sampled", "sampled_field"}:
                src = str(mag.get("source_path", ""))
                if src:
                    kwargs = []
                    if mag.get("source_format") and mag.get("source_format") != "json":
                        kwargs.append(f"format={_py_repr(mag.get('source_format'))}")  # type: ignore[arg-type]
                    if mag.get("dataset"): kwargs.append(f"dataset={_py_repr(mag.get('dataset'))}")  # type: ignore[arg-type]
                    if mag.get("sample_index") not in {None, -1, ""}:
                        kwargs.append(f"sample={int(str(mag.get('sample_index')))}")
                    suffix = f", {', '.join(kwargs)}" if kwargs else ""
                    lines.append(f"{var_name}.m.loadfile({_py_repr(_relativize_path(src, source_root))}{suffix})")
            elif mag_kind == "preset_texture":
                preset_kind = mag.get("preset_kind")
                preset_params = mag.get("preset_params")
                if isinstance(preset_kind, str) and isinstance(preset_params, dict):
                    preset_expr = _render_preset_texture_expr(
                        preset_kind,
                        preset_params,
                        mapping=mag.get("mapping") if isinstance(mag.get("mapping"), dict) else None,
                        transform=mag.get("texture_transform") if isinstance(mag.get("texture_transform"), dict) else None,
                        preset_version=_positive_int(mag.get("preset_version")) or 2,
                        ui_label=mag.get("ui_label") if isinstance(mag.get("ui_label"), str) else None,
                    )
                    lines.append(f"{var_name}.m = {preset_expr}")

        lines.append("")

    if lines and lines[-1] == "":
        lines.pop()
    return lines


_GEOMETRY_INTERACTION_ORDER = (
    "exchange",
    "demag",
    "interfacial_dmi",
    "rotated_interfacial_dmi",
    "bulk_dmi",
    "uniaxial_anisotropy",
    "cubic_anisotropy",
)


def _is_default_z_normal(normal: Sequence[float]) -> bool:
    return (
        len(normal) == 3
        and abs(float(normal[0])) <= 1e-12
        and abs(float(normal[1])) <= 1e-12
        and abs(float(normal[2]) - 1.0) <= 1e-12
    )


def _normalize_geometry_interaction_entry(
    raw: object,
    *,
    material_dind: object,
    material_dbulk: object,
) -> dict[str, object] | None:
    if not isinstance(raw, dict):
        return None
    kind = str(raw.get("kind") or "").strip()
    if kind not in _GEOMETRY_INTERACTION_ORDER:
        return None
    if kind == "rotated_interfacial_dmi":
        raise ValueError(
            "rotated_interfacial_dmi is study-scoped and cannot appear in object physics_stack"
        )
    if kind in {"exchange", "demag"}:
        return {"kind": kind, "enabled": bool(raw.get("enabled", True)), "params": None}
    params = dict(raw.get("params")) if isinstance(raw.get("params"), dict) else {}  # type: ignore[arg-type]
    if kind == "interfacial_dmi":
        dind = _number_or_none(params.get("dind"))
        if dind is None:
            dind = _number_or_none(material_dind)
        params["dind"] = dind if dind is not None else 1e-3
        params["interface_normal"] = _normalize_unit_vec3(
            params.get("interface_normal"),
            field="interfacial_dmi.interface_normal",
            fallback=(0.0, 0.0, 1.0),
        )
    elif kind == "bulk_dmi":
        dbulk = _number_or_none(params.get("dbulk"))
        if dbulk is None:
            dbulk = _number_or_none(material_dbulk)
        params["dbulk"] = dbulk if dbulk is not None else 1e-3
    elif kind == "uniaxial_anisotropy":
        ku1 = _number_or_none(params.get("ku1"))
        ku2 = _number_or_none(params.get("ku2"))
        params["ku1"] = ku1 if ku1 is not None else 0.0
        params["ku2"] = ku2 if ku2 is not None else 0.0
        params["axis"] = _normalize_vec3(params.get("axis"), fallback=(0.0, 0.0, 1.0))
    elif kind == "cubic_anisotropy":
        kc1 = _number_or_none(params.get("kc1"))
        kc2 = _number_or_none(params.get("kc2"))
        kc3 = _number_or_none(params.get("kc3"))
        axis1 = _normalize_unit_vec3(
            params.get("axis1"),
            field="cubic_anisotropy.axis1",
            fallback=(1.0, 0.0, 0.0),
        )
        axis2 = _normalize_unit_vec3(
            params.get("axis2"),
            field="cubic_anisotropy.axis2",
            fallback=(0.0, 1.0, 0.0),
        )
        dot = axis1[0] * axis2[0] + axis1[1] * axis2[1] + axis1[2] * axis2[2]
        if abs(dot) >= 1e-6:
            raise ValueError(
                "cubic_anisotropy axis1 and axis2 must be orthogonal "
                "(|c1·c2| / (||c1|| ||c2||) < 1e-6)"
            )
        params["kc1"] = kc1 if kc1 is not None else 0.0
        params["kc2"] = kc2 if kc2 is not None else 0.0
        params["kc3"] = kc3 if kc3 is not None else 0.0
        params["axis1"] = axis1
        params["axis2"] = axis2
    return {
        "kind": kind,
        "enabled": bool(raw.get("enabled", True)),
        "params": params,
    }


def _ensure_geometry_physics_stack(
    raw: object,
    *,
    material_dind: object,
    material_dbulk: object,
) -> list[dict[str, object]]:
    by_kind: dict[str, dict[str, object]] = {}
    if isinstance(raw, list):
        for entry in raw:
            normalized = _normalize_geometry_interaction_entry(
                entry,
                material_dind=material_dind,
                material_dbulk=material_dbulk,
            )
            if normalized is not None:
                by_kind[str(normalized["kind"])] = normalized
    for required in ("exchange", "demag"):
        if required not in by_kind:
            by_kind[required] = {"kind": required, "enabled": True, "params": None}
    material_dind_value = _number_or_none(material_dind)
    material_dbulk_value = _number_or_none(material_dbulk)
    if material_dind_value not in (None, 0.0) and "interfacial_dmi" not in by_kind:
        by_kind["interfacial_dmi"] = _normalize_geometry_interaction_entry(
            {"kind": "interfacial_dmi", "enabled": True, "params": None},
            material_dind=material_dind,
            material_dbulk=None,
        ) or {"kind": "interfacial_dmi", "enabled": True, "params": {"dind": 1e-3}}
    if material_dbulk_value not in (None, 0.0) and "bulk_dmi" not in by_kind:
        by_kind["bulk_dmi"] = _normalize_geometry_interaction_entry(
            {"kind": "bulk_dmi", "enabled": True, "params": None},
            material_dind=None,
            material_dbulk=material_dbulk,
        ) or {"kind": "bulk_dmi", "enabled": True, "params": {"dbulk": 1e-3}}
    ordered: list[dict[str, object]] = []
    for kind in _GEOMETRY_INTERACTION_ORDER:
        entry = by_kind.get(kind)
        if entry is not None:
            ordered.append(entry)
    return ordered


def _physics_stack_dmi_value(stack: list[dict[str, object]]) -> float | None:
    for entry in stack:
        if entry.get("kind") != "interfacial_dmi":
            continue
        if not bool(entry.get("enabled", True)):
            return None
        params = entry.get("params") if isinstance(entry.get("params"), dict) else {}  # type: ignore[assignment]
        return _number_or_none(params.get("dind"))
    return None


def _physics_stack_dmi_interface_normal(
    stack: list[dict[str, object]],
) -> list[float] | None:
    for entry in stack:
        if entry.get("kind") != "interfacial_dmi":
            continue
        if not bool(entry.get("enabled", True)):
            return None
        params = entry.get("params") if isinstance(entry.get("params"), dict) else {}  # type: ignore[assignment]
        if params.get("interface_normal") is None:
            return [0.0, 0.0, 1.0]
        return _normalize_unit_vec3(
            params.get("interface_normal"),
            field="interfacial_dmi.interface_normal",
            fallback=(0.0, 0.0, 1.0),
        )
    return None


def _physics_stack_dmi_interface_normal_field(
    stack: list[dict[str, object]],
) -> dict[str, object] | None:
    for entry in stack:
        if entry.get("kind") != "interfacial_dmi":
            continue
        if not bool(entry.get("enabled", True)):
            return None
        params = entry.get("params") if isinstance(entry.get("params"), dict) else {}  # type: ignore[assignment]
        raw_field = params.get("interface_normal_field")
        if isinstance(raw_field, Mapping) and "kind" in raw_field:
            return dict(raw_field)
    return None


def _physics_stack_bulk_dmi_value(stack: list[dict[str, object]]) -> float | None:
    for entry in stack:
        if entry.get("kind") != "bulk_dmi":
            continue
        if not bool(entry.get("enabled", True)):
            return None
        params = entry.get("params") if isinstance(entry.get("params"), dict) else {}  # type: ignore[assignment]
        return _number_or_none(params.get("dbulk"))
    return None


def _physics_stack_uniaxial_params(
    stack: list[dict[str, object]],
) -> dict[str, object] | None:
    for entry in stack:
        if entry.get("kind") != "uniaxial_anisotropy":
            continue
        if not bool(entry.get("enabled", True)):
            return None
        params = entry.get("params") if isinstance(entry.get("params"), dict) else {}  # type: ignore[assignment]
        ku1 = _number_or_none(params.get("ku1"))
        ku2 = _number_or_none(params.get("ku2"))
        axis = _normalize_vec3(params.get("axis"), fallback=(0.0, 0.0, 1.0))
        raw_axis_field = params.get("axis_field")
        axis_field = (
            dict(raw_axis_field)
            if isinstance(raw_axis_field, Mapping) and "kind" in raw_axis_field
            else None
        )
        return {
            "ku1": ku1 if ku1 is not None else 0.0,
            "ku2": ku2 if ku2 is not None else 0.0,
            "axis": axis,
            "axis_field": axis_field,
        }
    return None


def _physics_stack_cubic_params(
    stack: list[dict[str, object]],
) -> dict[str, object] | None:
    for entry in stack:
        if entry.get("kind") != "cubic_anisotropy":
            continue
        if not bool(entry.get("enabled", True)):
            return None
        params = entry.get("params") if isinstance(entry.get("params"), dict) else {}  # type: ignore[assignment]
        kc1 = _number_or_none(params.get("kc1"))
        kc2 = _number_or_none(params.get("kc2"))
        kc3 = _number_or_none(params.get("kc3"))
        axis1 = _normalize_unit_vec3(
            params.get("axis1"),
            field="cubic_anisotropy.axis1",
            fallback=(1.0, 0.0, 0.0),
        )
        axis2 = _normalize_unit_vec3(
            params.get("axis2"),
            field="cubic_anisotropy.axis2",
            fallback=(0.0, 1.0, 0.0),
        )
        return {
            "kc1": kc1 if kc1 is not None else 0.0,
            "kc2": kc2 if kc2 is not None else 0.0,
            "kc3": kc3 if kc3 is not None else 0.0,
            "axis1": axis1,
            "axis2": axis2,
        }
    return None


def _extract_override_child_geometry(
    raw_child: object,
    *,
    parent_kind: str,
    operand_name: str,
    object_name: str,
) -> tuple[str, dict[str, object]]:
    child = _normalize_mapping(raw_child)
    child_kind = str(child.get("geometry_kind") or child.get("kind") or "").strip()
    if not child_kind:
        raise ValueError(
            f"{parent_kind} geometry for object {object_name!r} requires a valid "
            f"{operand_name!r} operand with geometry_kind"
        )
    if "geometry_params" in child:
        child_params = _normalize_mapping(child.get("geometry_params"))
    else:
        child_params = {
            key: value
            for key, value in child.items()
            if key not in {"geometry_kind", "kind"}
        }
    return child_kind, child_params


def _render_initial_magnetization(
    initializer: object,
    *,
    magnet_var: str,
    source_root: Path,
) -> str | list[str]:
    if isinstance(initializer, SampledMagnetization):
        if initializer.source_path:
            kwargs = []
            if initializer.source_format and initializer.source_format != "json":
                kwargs.append(f"format={_py_repr(initializer.source_format)}")
            if initializer.dataset and initializer.dataset != "values":
                kwargs.append(f"dataset={_py_repr(initializer.dataset)}")
            if initializer.sample_index not in {None, -1}:
                kwargs.append(f"sample={initializer.sample_index}")
            rendered_path = _py_repr(_relativize_path(initializer.source_path, source_root))
            suffix = f", {', '.join(kwargs)}" if kwargs else ""
            return [f"{magnet_var}.m.loadfile({rendered_path}{suffix})"]
        raise ValueError(
            "canonical flat-script rewrite requires sampled-field initial magnetization to come from loadfile(...)"
        )
    return f"{magnet_var}.m = {_render_initial_magnetization_expr(initializer, source_root=source_root)}"


def _render_initial_magnetization_expr(
    initializer: object,
    *,
    source_root: Path,
) -> str:
    if isinstance(initializer, UniformMagnetization):
        return f"fm.texture.uniform({_py_number(initializer.value[0])}, {_py_number(initializer.value[1])}, {_py_number(initializer.value[2])})"
    if isinstance(initializer, RandomMagnetization):
        return f"fm.texture.random(seed={initializer.seed})"
    if isinstance(initializer, PresetTexture):
        preset_expr = _render_preset_texture_expr(
            initializer.preset_kind,
            initializer.params,
            mapping=initializer.mapping.to_ir(),
            transform=initializer.transform.to_ir(),
            preset_version=initializer.preset_version,
            ui_label=initializer.ui_label,
            preview_proxy=initializer.preview_proxy,
        )
        return preset_expr
    raise ValueError(
        f"unsupported initial magnetization kind for canonical rewrite: {type(initializer).__name__}"
    )


def _resolve_geometry_dmi_selection(
    physics_stack: object,
    *,
    material: Mapping[str, object] | None = None,
) -> dict[str, object]:
    """Single source of truth for per-object DMI (Dind/Dbulk/interface normal) across script & compute."""
    mat = material if isinstance(material, Mapping) else {}
    raw_stack = physics_stack if isinstance(physics_stack, list) else None
    normalized_stack = _ensure_geometry_physics_stack(
        raw_stack,
        material_dind=mat.get("Dind"),
        material_dbulk=mat.get("Dbulk"),
    )
    dind = _physics_stack_dmi_value(normalized_stack)
    dbulk = _physics_stack_bulk_dmi_value(normalized_stack)
    dmi_normal: tuple[float, float, float] | None = None
    dmi_normal_field: dict[str, object] | None = None
    if dind is not None:
        dmi_normal_field = _physics_stack_dmi_interface_normal_field(normalized_stack)
        if dmi_normal_field is None:
            stack_normal = _physics_stack_dmi_interface_normal(normalized_stack)
            if stack_normal is not None and not _is_default_z_normal(stack_normal):
                dmi_normal = (float(stack_normal[0]), float(stack_normal[1]), float(stack_normal[2]))
            else:
                mat_normal = _scene_float_sequence(mat.get("dmi_interface_normal"), count=3)
                if mat_normal is not None and not _is_default_z_normal(mat_normal):
                    dmi_normal = (float(mat_normal[0]), float(mat_normal[1]), float(mat_normal[2]))
    return {
        "physics_stack": normalized_stack,
        "dind": dind,
        "dmi_interface_normal": dmi_normal,
        "dmi_interface_normal_field": dmi_normal_field,
        "dbulk": dbulk,
    }


def _resolve_initial_magnetization_selection(
    raw_magnetization: object,
    *,
    initial_state_override: Mapping[str, object] | None,
    magnet_name: str,
    object_id: str | None = None,
) -> dict[str, object] | None:
    """Single source of truth for initial magnetization (study ``initial_state`` vs object ``m``)."""
    if isinstance(initial_state_override, Mapping) and initial_state_override:
        override_path = initial_state_override.get("source_path") or initial_state_override.get("file")
        if isinstance(override_path, str) and override_path.strip():
            target_magnet = initial_state_override.get("magnet_name") or initial_state_override.get("magnet")
            target_text = target_magnet.strip() if isinstance(target_magnet, str) else ""
            matches_target = (
                not target_text
                or target_text == magnet_name
                or (object_id is not None and target_text == object_id)
            )
            if matches_target:
                override_format = initial_state_override.get("format")
                fmt = (
                    override_format.strip()
                    if isinstance(override_format, str) and override_format.strip()
                    else None
                )
                override_dataset = initial_state_override.get("dataset")
                dataset = (
                    override_dataset.strip()
                    if isinstance(override_dataset, str) and override_dataset.strip()
                    else None
                )
                raw_sample = (
                    initial_state_override.get("sample_index")
                    if "sample_index" in initial_state_override
                    else initial_state_override.get("sample")
                )
                sample_index = (
                    raw_sample
                    if isinstance(raw_sample, int)
                    and not isinstance(raw_sample, bool)
                    and raw_sample >= 0
                    else None
                )
                return {
                    "kind": "initial_state_file",
                    "source_path": override_path.strip(),
                    "format": fmt,
                    "dataset": dataset,
                    "sample_index": sample_index,
                }
    if isinstance(raw_magnetization, Mapping) and raw_magnetization:
        return {
            "kind": "object_magnetization",
            "magnetization": dict(raw_magnetization),
        }
    return None


def _render_initial_state_override(
    override: dict[str, object],
    *,
    magnet_name: str,
    magnet_var: str,
    source_root: Path,
    object_id: str | None = None,
) -> list[str] | None:
    selection = _resolve_initial_magnetization_selection(
        None,
        initial_state_override=override,
        magnet_name=magnet_name,
        object_id=object_id,
    )
    if selection is None or selection.get("kind") != "initial_state_file":
        return None
    override_path = str(selection["source_path"])
    kwargs = []
    override_format = selection.get("format")
    if isinstance(override_format, str) and override_format and override_format != "json":
        kwargs.append(f"format={_py_repr(override_format)}")
    override_dataset = selection.get("dataset")
    if isinstance(override_dataset, str) and override_dataset and override_dataset != "values":
        kwargs.append(f"dataset={_py_repr(override_dataset)}")
    override_sample = selection.get("sample_index")
    if isinstance(override_sample, int) and override_sample >= 0:
        kwargs.append(f"sample={override_sample}")

    rendered_path = _py_repr(_relativize_path(override_path, source_root))
    suffix = f", {', '.join(kwargs)}" if kwargs else ""
    return [f"{magnet_var}.m.loadfile({rendered_path}{suffix})"]


def _magnet_variable_names(
    problem: Problem,
    overrides: dict[str, object] | None = None,
) -> dict[str, str]:
    geometries_override = (overrides or {}).get("geometries")
    if isinstance(geometries_override, list):
        if len(geometries_override) == 1:
            name = _normalize_mapping(geometries_override[0]).get("name")
            return {str(name): "body"} if name else {}
        return {
            str(_normalize_mapping(g).get("name")): f"body_{i}"
            for i, g in enumerate(geometries_override, 1)
        }

    used: set[str] = set()
    mapping: dict[str, str] = {}
    for magnet in problem.magnets:
        base = re.sub(r"[^a-zA-Z0-9_]+", "_", magnet.name).strip("_").lower() or "body"
        if base[0].isdigit():
            base = f"m_{base}"
        candidate = base
        suffix = 2
        while candidate in used:
            candidate = f"{base}_{suffix}"
            suffix += 1
        used.add(candidate)
        mapping[magnet.name] = candidate
    return mapping


def _safe_identifier(value: str) -> str:
    candidate = re.sub(r"[^a-zA-Z0-9_]+", "_", value).strip("_").lower()
    if not candidate:
        candidate = "region"
    if candidate[0].isdigit():
        candidate = f"r_{candidate}"
    return candidate


def _relativize_path(path_value: str, source_root: Path) -> str:
    path = Path(path_value)
    if not path.is_absolute():
        return path_value
    try:
        return str(path.relative_to(source_root))
    except ValueError:
        return path_value


_IDENTIFIER_TOKEN = re.compile(r"[A-Za-z_][A-Za-z0-9_]*")


def _unique_identifier(base: str, taken: set[str]) -> str:
    candidate = re.sub(r"[^A-Za-z0-9_]", "_", base) or "antenna"
    if candidate[0].isdigit() or keyword.iskeyword(candidate):
        candidate = f"antenna_{candidate}"
    name = candidate
    suffix = 2
    while name in taken:
        name = f"{candidate}_{suffix}"
        suffix += 1
    taken.add(name)
    return name


_DEFAULT_TEXTURE_MAPPING = {
    "space": "object",
    "projection": "object_local",
    "clamp_mode": "none",
}


_DEFAULT_TEXTURE_TRANSFORM = {
    "translation": [0.0, 0.0, 0.0],
    "rotation_quat": [0.0, 0.0, 0.0, 1.0],
    "scale": [1.0, 1.0, 1.0],
    "pivot": [0.0, 0.0, 0.0],
    "rotate_vectors": True,
}


_DEFAULT_TEXTURE_PREVIEW_PROXY = {
    "uniform": "none",
    "random": "none",
    "random_seeded": "none",
    "vortex": "disc",
    "antivortex": "disc",
    "vortex_wall": "box",
    "bloch_skyrmion": "disc",
    "neel_skyrmion": "disc",
    "antiskyrmion": "disc",
    "skyrmionium": "disc",
    "bimeron": "disc",
    "hopfion": "sphere",
    "hopfion_compact_support": "torus",
    "domain_wall": "box",
    "two_domain": "box",
    "helical": "box",
    "conical": "box",
    "skyrmion_lattice": "disc",
    "spiral": "box",
    "bloch_point": "sphere",
    "artificial_spin_ice": "box",
}


def _render_vector_literal(values: Sequence[object]) -> str:
    return f"({', '.join(_py_number(float(value)) for value in values)})"


def _render_texture_factory_call(
    preset_kind: str,
    params: Mapping[str, object],
) -> str | None:
    if preset_kind == "uniform":
        direction = params.get("direction")
        if isinstance(direction, list) and len(direction) == 3:
            return f"fm.texture.uniform{_render_vector_literal(direction)}"
        return "fm.texture.uniform((1.0, 0.0, 0.0))"
    if preset_kind in {"random", "random_seeded"}:
        seed = params.get("seed")
        return f"fm.texture.random(seed={int(str(seed)) if seed is not None else 1})"
    if preset_kind in {"vortex", "antivortex"}:
        kwargs = [
            f"circulation={int(str(params.get('circulation', 1)))}",
            f"core_polarity={int(str(params.get('core_polarity', 1)))}",
        ]
        if params.get("core_radius") is not None:
            kwargs.append(f"core_radius={_py_number(float(params['core_radius']))}")
        if params.get("plane") not in {None, "xy"}:
            kwargs.append(f"plane={_py_repr(str(params['plane']))}")
        return f"fm.texture.{preset_kind}({', '.join(kwargs)})"
    if preset_kind in {"bloch_skyrmion", "neel_skyrmion"}:
        radius = params.get("radius")
        wall_width = params.get("wall_width")
        if radius is None or wall_width is None:
            return None
        kwargs = [
            f"radius={_py_number(float(radius))}",
            f"wall_width={_py_number(float(wall_width))}",
            f"chirality={int(str(params.get('chirality', 1)))}",
            f"core_polarity={int(str(params.get('core_polarity', -1)))}",
        ]
        if params.get("plane") not in {None, "xy"}:
            kwargs.append(f"plane={_py_repr(str(params['plane']))}")
        return f"fm.texture.{preset_kind}({', '.join(kwargs)})"
    if preset_kind == "bimeron":
        radius = params.get("radius")
        wall_width = params.get("wall_width")
        if radius is None or wall_width is None:
            return None
        kwargs = [
            f"radius={_py_number(float(radius))}",
            f"wall_width={_py_number(float(wall_width))}",
            f"vorticity={int(str(params.get('vorticity', 1)))}",
            f"helicity_rad={_py_number(float(params.get('helicity_rad', 0.0)))}",
            f"background_sign={int(str(params.get('background_sign', 1)))}",
        ]
        if params.get("plane") not in {None, "xy"}:
            kwargs.append(f"plane={_py_repr(str(params['plane']))}")
        return f"fm.texture.bimeron({', '.join(kwargs)})"
    if preset_kind == "domain_wall":
        width = params.get("width")
        if width is None:
            return None
        kwargs = [
            f"width={_py_number(float(width))}",
            f"kind={_py_repr(str(params.get('kind', 'neel')))}",
            f"center_offset={_py_number(float(params.get('center_offset', 0.0)))}",
            f"normal_axis={_py_repr(str(params.get('normal_axis', 'x')))}",
        ]
        left = params.get("left")
        right = params.get("right")
        if isinstance(left, list) and len(left) == 3:
            kwargs.append(f"left={_render_vector_literal(left)}")
        if isinstance(right, list) and len(right) == 3:
            kwargs.append(f"right={_render_vector_literal(right)}")
        wall_direction = params.get("wall_center_direction")
        if isinstance(wall_direction, list) and len(wall_direction) == 3:
            kwargs.append(f"wall_center_direction={_render_vector_literal(wall_direction)}")
        return f"fm.texture.domain_wall({', '.join(kwargs)})"
    if preset_kind == "two_domain":
        left = params.get("left")
        right = params.get("right")
        wall = params.get("wall")
        if not (
            isinstance(left, list) and len(left) == 3
            and isinstance(right, list) and len(right) == 3
            and isinstance(wall, list) and len(wall) == 3
        ):
            return None
        kwargs = [
            f"left={_render_vector_literal(left)}",
            f"right={_render_vector_literal(right)}",
            f"wall={_render_vector_literal(wall)}",
            f"normal_axis={_py_repr(str(params.get('normal_axis', 'x')))}",
        ]
        sharp = params.get("sharp")
        wall_width = params.get("wall_width")
        if sharp is not None:
            kwargs.append(f"sharp={_py_literal(sharp)}")
        elif wall_width is not None:
            kwargs.append("sharp=False")
        if wall_width is not None:
            kwargs.append(f"wall_width={_py_number(float(wall_width))}")
        return f"fm.texture.two_domain({', '.join(kwargs)})"
    if preset_kind == "helical":
        wavevector = params.get("wavevector")
        if not (isinstance(wavevector, list) and len(wavevector) == 3):
            return None
        kwargs = [f"wavevector={_render_vector_literal(wavevector)}"]
        for key, default in (("e1", [1.0, 0.0, 0.0]), ("e2", [0.0, 1.0, 0.0])):
            value = params.get(key)
            if isinstance(value, list) and len(value) == 3 and value != default:
                kwargs.append(f"{key}={_render_vector_literal(value)}")
        if params.get("phase_rad") not in {None, 0.0}:
            kwargs.append(f"phase_rad={_py_number(float(params['phase_rad']))}")
        return f"fm.texture.helical({', '.join(kwargs)})"
    if preset_kind == "conical":
        wavevector = params.get("wavevector")
        if not (isinstance(wavevector, list) and len(wavevector) == 3):
            return None
        kwargs = [f"wavevector={_render_vector_literal(wavevector)}"]
        cone_axis = params.get("cone_axis")
        if isinstance(cone_axis, list) and len(cone_axis) == 3 and cone_axis != [0.0, 0.0, 1.0]:
            kwargs.append(f"cone_axis={_render_vector_literal(cone_axis)}")
        if params.get("cone_angle_rad") not in {None, 0.7853981633974483}:
            kwargs.append(f"cone_angle_rad={_py_number(float(params['cone_angle_rad']))}")
        if params.get("phase_rad") not in {None, 0.0}:
            kwargs.append(f"phase_rad={_py_number(float(params['phase_rad']))}")
        return f"fm.texture.conical({', '.join(kwargs)})"
    if preset_kind == "antiskyrmion":
        radius = params.get("radius")
        wall_width = params.get("wall_width")
        if radius is None or wall_width is None:
            return None
        kwargs = [
            f"radius={_py_number(float(radius))}",
            f"wall_width={_py_number(float(wall_width))}",
            f"chirality={int(str(params.get('chirality', 1)))}",
            f"core_polarity={int(str(params.get('core_polarity', -1)))}",
        ]
        if params.get("plane") not in {None, "xy"}:
            kwargs.append(f"plane={_py_repr(str(params['plane']))}")
        return f"fm.texture.antiskyrmion({', '.join(kwargs)})"
    if preset_kind == "skyrmionium":
        inner_radius = params.get("inner_radius")
        outer_radius = params.get("outer_radius")
        wall_width = params.get("wall_width")
        if inner_radius is None or outer_radius is None or wall_width is None:
            return None
        kwargs = [
            f"inner_radius={_py_number(float(inner_radius))}",
            f"outer_radius={_py_number(float(outer_radius))}",
            f"wall_width={_py_number(float(wall_width))}",
            f"kind={_py_repr(str(params.get('kind', 'neel')))}",
            f"chirality={int(str(params.get('chirality', 1)))}",
            f"background_sign={int(str(params.get('background_sign', 1)))}",
        ]
        if params.get("plane") not in {None, "xy"}:
            kwargs.append(f"plane={_py_repr(str(params['plane']))}")
        return f"fm.texture.skyrmionium({', '.join(kwargs)})"
    if preset_kind == "vortex_wall":
        wall_half_width = params.get("wall_half_width")
        if wall_half_width is None:
            return None
        kwargs = [
            f"wall_half_width={_py_number(float(wall_half_width))}",
            f"left_mx={_py_number(float(params.get('left_mx', 1.0)))}",
            f"right_mx={_py_number(float(params.get('right_mx', -1.0)))}",
        ]
        if params.get("circulation") is not None:
            kwargs.append(f"circulation={int(str(params['circulation']))}")
        kwargs.append(f"core_polarity={int(str(params.get('core_polarity', 1)))}")
        kwargs.append(f"core_radius={_py_number(float(params.get('core_radius', 1.0e-9)))}")
        if params.get("plane") not in {None, "xy"}:
            kwargs.append(f"plane={_py_repr(str(params['plane']))}")
        return f"fm.texture.vortex_wall({', '.join(kwargs)})"
    if preset_kind == "hopfion":
        radius = params.get("radius")
        if radius is None:
            return None
        kwargs = [
            f"radius={_py_number(float(radius))}",
            f"hopf_charge={int(str(params.get('hopf_charge', 1)))}",
            f"background_sign={int(str(params.get('background_sign', 1)))}",
            f"axial_scale={_py_number(float(params.get('axial_scale', 1.0)))}",
            f"phase_rad={_py_number(float(params.get('phase_rad', 0.0)))}",
        ]
        return f"fm.texture.hopfion({', '.join(kwargs)})"
    if preset_kind == "hopfion_compact_support":
        major_radius = params.get("major_radius")
        minor_radius = params.get("minor_radius")
        if major_radius is None or minor_radius is None:
            return None
        kwargs = [
            f"major_radius={_py_number(float(major_radius))}",
            f"minor_radius={_py_number(float(minor_radius))}",
        ]
        return f"fm.texture.hopfion_compact_support({', '.join(kwargs)})"
    if preset_kind == "skyrmion_lattice":
        lattice_constant = params.get("lattice_constant")
        radius = params.get("radius")
        wall_width = params.get("wall_width")
        if lattice_constant is None or radius is None or wall_width is None:
            return None
        kwargs = [
            f"lattice_constant={_py_number(float(lattice_constant))}",
            f"radius={_py_number(float(radius))}",
            f"wall_width={_py_number(float(wall_width))}",
            f"lattice={_py_repr(str(params.get('lattice', 'hexagonal')))}",
            f"kind={_py_repr(str(params.get('kind', 'bloch')))}",
            f"chirality={int(str(params.get('chirality', 1)))}",
            f"core_polarity={int(str(params.get('core_polarity', -1)))}",
        ]
        if params.get("plane") not in {None, "xy"}:
            kwargs.append(f"plane={_py_repr(str(params['plane']))}")
        return f"fm.texture.skyrmion_lattice({', '.join(kwargs)})"
    if preset_kind == "spiral":
        wavelength = params.get("wavelength")
        if wavelength is None:
            return None
        kwargs = [
            f"wavelength={format_compact_roundtrip(float(wavelength))}",
            f"spiral_kind={_py_repr(str(params.get('spiral_kind', 'cycloidal')))}",
        ]
        propagation_axis = params.get("propagation_axis")
        if isinstance(propagation_axis, list) and len(propagation_axis) == 3:
            kwargs.append(f"propagation_axis={_render_vector_literal(propagation_axis)}")
        spin_plane_normal = params.get("spin_plane_normal")
        if isinstance(spin_plane_normal, list) and len(spin_plane_normal) == 3:
            kwargs.append(f"spin_plane_normal={_render_vector_literal(spin_plane_normal)}")
        kwargs.append(f"chirality={int(str(params.get('chirality', 1)))}")
        if params.get("phase_rad") not in {None, 0.0}:
            kwargs.append(f"phase_rad={format_compact_roundtrip(float(params['phase_rad']))}")
        return f"fm.texture.spiral({', '.join(kwargs)})"
    if preset_kind == "bloch_point":
        kwargs = [
            f"bp_kind={_py_repr(str(params.get('bp_kind', 'circulating')))}",
            f"polarity={int(str(params.get('polarity', 1)))}",
            f"twist_rad={_py_number(float(params.get('twist_rad', math.pi / 2.0)))}",
            f"core_radius={_py_number(float(params.get('core_radius', 1.0e-9)))}",
        ]
        return f"fm.texture.bloch_point({', '.join(kwargs)})"
    if preset_kind == "artificial_spin_ice":
        pitch = params.get("pitch")
        if pitch is None:
            return None
        kwargs = [
            f"pitch={_py_number(float(pitch))}",
            f"lattice={_py_repr(str(params.get('lattice', 'square')))}",
            f"vertex_state={_py_repr(str(params.get('vertex_state', 'type_i_ground')))}",
        ]
        if params.get("plane") not in {None, "xy"}:
            kwargs.append(f"plane={_py_repr(str(params['plane']))}")
        return f"fm.texture.artificial_spin_ice({', '.join(kwargs)})"
    return None


def _quat_to_euler_xyz_deg_exact(quat: Sequence[object]) -> tuple[float, float, float] | None:
    if len(quat) != 4:
        return None
    qx, qy, qz, qw = (float(quat[0]), float(quat[1]), float(quat[2]), float(quat[3]))
    norm = math.sqrt(qx * qx + qy * qy + qz * qz + qw * qw)
    if not math.isfinite(norm) or norm <= 1e-14:
        return None
    qx, qy, qz, qw = qx / norm, qy / norm, qz / norm, qw / norm
    sinp = 2.0 * (qw * qy - qz * qx)
    sinp_clamped = max(-1.0, min(1.0, sinp))
    ry = math.asin(sinp_clamped)
    if abs(abs(sinp_clamped) - 1.0) < 1e-9:
        rx = 0.0
        rz = math.atan2(-2.0 * (qx * qy - qw * qz), 1.0 - 2.0 * (qx * qx + qz * qz))
    else:
        rx = math.atan2(2.0 * (qw * qx + qy * qz), 1.0 - 2.0 * (qx * qx + qy * qy))
        rz = math.atan2(2.0 * (qw * qz + qx * qy), 1.0 - 2.0 * (qy * qy + qz * qz))
    # Verify exact roundtrip under extrinsic XYZ (q = qz * qy * qx)
    cx, sx = math.cos(0.5 * rx), math.sin(0.5 * rx)
    cy, sy = math.cos(0.5 * ry), math.sin(0.5 * ry)
    cz, sz = math.cos(0.5 * rz), math.sin(0.5 * rz)
    rqx = sx * cy * cz - cx * sy * sz
    rqy = cx * sy * cz + sx * cy * sz
    rqz = cx * cy * sz - sx * sy * cz
    rqw = cx * cy * cz + sx * sy * sz
    dot_q = abs(qx * rqx + qy * rqy + qz * rqz + qw * rqw)
    if dot_q < 1.0 - 1e-11:
        return None
    return (math.degrees(rx), math.degrees(ry), math.degrees(rz))


def _render_preset_texture_expr(
    preset_kind: str,
    params: Mapping[str, object],
    *,
    mapping: Mapping[str, object] | None = None,
    transform: Mapping[str, object] | None = None,
    preset_version: int = 2,
    ui_label: str | None = None,
    preview_proxy: str | None = None,
) -> str:
    normalized_mapping: dict[str, Any] = {
        "space": str((mapping or {}).get("space", "object")),
        "projection": str((mapping or {}).get("projection", "object_local")),
        "clamp_mode": str((mapping or {}).get("clamp_mode", "none")),
    }
    if mapping and mapping.get("tile_period") is not None:
        normalized_mapping["tile_period"] = [float(v) for v in mapping["tile_period"]]
    if mapping and mapping.get("background_vector") is not None:
        normalized_mapping["background_vector"] = [float(v) for v in mapping["background_vector"]]
    if mapping and mapping.get("axis_extent_mode") is not None:
        extent_mode = str(mapping["axis_extent_mode"]).strip().lower()
        if extent_mode and extent_mode != "uniform":
            normalized_mapping["axis_extent_mode"] = extent_mode
    if mapping and mapping.get("axis_thickness_m") is not None:
        normalized_mapping["axis_thickness_m"] = float(mapping["axis_thickness_m"])

    normalized_transform = {
        "translation": [float(v) for v in (transform or {}).get("translation", (0.0, 0.0, 0.0))],
        "rotation_quat": [float(v) for v in (transform or {}).get("rotation_quat", (0.0, 0.0, 0.0, 1.0))],
        "scale": [float(v) for v in (transform or {}).get("scale", (1.0, 1.0, 1.0))],
        "pivot": [float(v) for v in (transform or {}).get("pivot", (0.0, 0.0, 0.0))],
        "rotate_vectors": bool((transform or {}).get("rotate_vectors", True)),
    }
    factory_expr = _render_texture_factory_call(preset_kind, params)
    if (
        factory_expr is not None
        and preset_version == 2
        and ui_label is None
        and normalized_transform["rotate_vectors"] is True
        and preview_proxy in {None, _DEFAULT_TEXTURE_PREVIEW_PROXY.get(preset_kind)}
    ):
        euler_deg = _quat_to_euler_xyz_deg_exact(normalized_transform["rotation_quat"])
        if euler_deg is not None:
            expr = factory_expr
            tx, ty, tz = normalized_transform["translation"]
            if any(abs(v) > 1e-18 for v in (tx, ty, tz)):
                expr += f".translate({_py_number(tx)}, {_py_number(ty)}, {_py_number(tz)})"
            rx_deg, ry_deg, rz_deg = euler_deg
            if abs(rx_deg) > 1e-9:
                expr += f".rotate_x_deg({_py_number(rx_deg)})"
            if abs(ry_deg) > 1e-9:
                expr += f".rotate_y_deg({_py_number(ry_deg)})"
            if abs(rz_deg) > 1e-9:
                expr += f".rotate_z_deg({_py_number(rz_deg)})"
            sx, sy, sz = normalized_transform["scale"]
            if any(abs(v - 1.0) > 1e-12 for v in (sx, sy, sz)):
                expr += f".scale({_py_number(sx)}, {_py_number(sy)}, {_py_number(sz)})"
            px, py, pz = normalized_transform["pivot"]
            if any(abs(v) > 1e-18 for v in (px, py, pz)):
                expr += f".with_pivot({_render_vector_literal((px, py, pz))})"
            mapping_kwargs: list[str] = []
            if normalized_mapping["space"] != "object":
                mapping_kwargs.append(f"space={_py_repr(normalized_mapping['space'])}")
            if normalized_mapping["projection"] != "object_local":
                mapping_kwargs.append(f"projection={_py_repr(normalized_mapping['projection'])}")
            if normalized_mapping["clamp_mode"] != "none":
                mapping_kwargs.append(f"clamp_mode={_py_repr(normalized_mapping['clamp_mode'])}")
            if "tile_period" in normalized_mapping:
                mapping_kwargs.append(
                    f"tile_period={_render_vector_literal(normalized_mapping['tile_period'])}"
                )
            if "background_vector" in normalized_mapping:
                mapping_kwargs.append(
                    f"background_vector={_render_vector_literal(normalized_mapping['background_vector'])}"
                )
            if "axis_extent_mode" in normalized_mapping:
                mapping_kwargs.append(
                    f"axis_extent_mode={_py_repr(normalized_mapping['axis_extent_mode'])}"
                )
            if "axis_thickness_m" in normalized_mapping:
                mapping_kwargs.append(
                    f"axis_thickness_m={_py_number(normalized_mapping['axis_thickness_m'])}"
                )
            if mapping_kwargs:
                expr += f".with_mapping({', '.join(mapping_kwargs)})"
            return expr

    mapping_parts = [
        f"space={_py_repr(normalized_mapping['space'])}",
        f"projection={_py_repr(normalized_mapping['projection'])}",
        f"clamp_mode={_py_repr(normalized_mapping['clamp_mode'])}",
    ]
    if "tile_period" in normalized_mapping:
        mapping_parts.append(
            f"tile_period={_render_vector_literal(normalized_mapping['tile_period'])}"
        )
    if "background_vector" in normalized_mapping:
        mapping_parts.append(
            f"background_vector={_render_vector_literal(normalized_mapping['background_vector'])}"
        )
    if "axis_extent_mode" in normalized_mapping:
        mapping_parts.append(
            f"axis_extent_mode={_py_repr(normalized_mapping['axis_extent_mode'])}"
        )
    if "axis_thickness_m" in normalized_mapping:
        mapping_parts.append(
            f"axis_thickness_m={_py_number(normalized_mapping['axis_thickness_m'])}"
        )
    mapping_expr = f"fm.TextureMapping({', '.join(mapping_parts)})"

    transform_parts = [
        f"translation={_py_literal(tuple(normalized_transform['translation']))}",
        f"rotation_quat={_py_literal(tuple(normalized_transform['rotation_quat']))}",
        f"scale={_py_literal(tuple(normalized_transform['scale']))}",
        f"pivot={_py_literal(tuple(normalized_transform['pivot']))}",
    ]
    if normalized_transform["rotate_vectors"] is False:
        transform_parts.append("rotate_vectors=False")
    transform_expr = f"fm.TextureTransform3D({', '.join(transform_parts)})"
    return (
        "fm.PresetTexture("
        f"preset_version={preset_version}, "
        f"preset_kind={_py_repr(preset_kind)}, "
        f"params={_py_literal(dict(params))}, "
        f"mapping={mapping_expr}, "
        f"transform={transform_expr}, "
        f"ui_label={_py_repr(ui_label) if ui_label is not None else 'None'}, "
        f"preview_proxy={_py_repr(preview_proxy) if preview_proxy is not None else 'None'})"
    )

def parenthesize_if_binary_csg(expr: str) -> str:
    """Wrap an unparenthesized binary CSG expression so fluent method chaining binds to the whole result."""
    stripped = expr.strip()
    if not stripped:
        return stripped
    try:
        parsed = ast.parse(stripped, mode="eval")
    except SyntaxError:
        return stripped
    if not isinstance(parsed.body, ast.BinOp):
        return stripped
    if stripped.startswith("(") and stripped.endswith(")"):
        try:
            inner = ast.parse(stripped[1:-1], mode="eval")
            if ast.dump(inner.body) == ast.dump(parsed.body):
                return stripped
        except SyntaxError:
            pass
    return f"({stripped})"


def render_geometry_spec(
    kind: str,
    params: Mapping[str, object],
    *,
    mode: Literal["shape", "override", "object"] = "override",
    name: str | None = None,
    object_label: str = "",
    source_root: Path | None = None,
) -> str:
    """Unified 18-kind geometry expression renderer replacing all 3 legacy geometry renderers."""
    raw_kind = str(kind or "").strip()
    norm_kind = raw_kind.lower()
    raw_name = params.get("name")
    explicit_name = raw_name if isinstance(raw_name, str) and raw_name else None
    effective_name = explicit_name or name or object_label or "object"
    name_kw = f", name={_py_repr(explicit_name)}" if explicit_name is not None else ""
    csg_op = _normalize_csg_op(raw_kind, params)

    def _fmt_num(val: float, *, compact_in_object: bool = True) -> str:
        if mode == "object" and compact_in_object:
            return _py_number(val)
        return _py_float_roundtrip(val)

    def _fmt_axis_kw(raw_axis: object, *, label: str, compact_in_object: bool = False) -> str:
        if raw_axis is None:
            return ""
        axis = _scene_float_sequence(raw_axis, count=3)
        if axis is None:
            if mode == "shape":
                raise ValueError(f"{label} axis must contain three finite coordinates.")
            raise ValueError(
                f"{label} for object {effective_name!r} requires a finite 3-vector axis"
            )
        if axis == (0.0, 0.0, 1.0):
            return ""
        if mode == "object" and compact_in_object:
            return f", axis={_py_tuple3(axis)}"
        return (
            f", axis=({_py_float_roundtrip(axis[0])}, "
            f"{_py_float_roundtrip(axis[1])}, {_py_float_roundtrip(axis[2])})"
        )

    def _err(shape_msg: str, override_msg: str) -> ValueError:
        return ValueError(shape_msg if mode == "shape" else override_msg)

    if norm_kind == "box":
        size = params.get("size") if params.get("size") is not None else params.get("dimensions")
        size_vec = _scene_float_sequence(size, count=3)
        if size_vec is not None:
            size_tuple = size_vec
        else:
            scalar = _finite_number(size)
            if scalar is None:
                raise _err(
                    "Box geometry requires three positive size values.",
                    f"Box geometry for object {effective_name!r} requires three finite size values",
                )
            size_tuple = (scalar, scalar, scalar)
        if mode == "shape":
            expr = (
                f"fm.Box(size=({_py_float_roundtrip(size_tuple[0])}, "
                f"{_py_float_roundtrip(size_tuple[1])}, "
                f"{_py_float_roundtrip(size_tuple[2])}))"
            )
        elif mode == "override":
            args = ", ".join(_py_float_roundtrip(v) for v in size_tuple)
            expr = f"fm.Box({args}, name={_py_repr(effective_name)})"
        else:
            args = ", ".join(_py_number(v) for v in size_tuple)
            expr = f"fm.Box({args}{name_kw})"

    elif norm_kind == "cylinder":
        radius = _finite_number(params.get("radius"))
        height = _finite_number(params.get("height"))
        if radius is None or height is None:
            raise _err(
                "Cylinder geometry requires finite radius and height.",
                f"Cylinder geometry for object {effective_name!r} requires finite radius and height",
            )
        axis_kw = _fmt_axis_kw(
            params.get("axis"), label="Cylinder geometry", compact_in_object=True
        )
        r_s = _fmt_num(radius)
        h_s = _fmt_num(height)
        if mode == "override":
            expr = f"fm.Cylinder(radius={r_s}, height={h_s}, name={_py_repr(effective_name)}{axis_kw})"
        elif mode == "object":
            expr = f"fm.Cylinder(radius={r_s}, height={h_s}{axis_kw}{name_kw})"
        else:
            expr = f"fm.Cylinder(radius={r_s}, height={h_s}{axis_kw})"

    elif norm_kind in {"sphere", "ellipsoid"}:
        radius = _finite_number(params.get("radius")) if norm_kind == "sphere" else None
        radii = _scene_float_sequence(params.get("radii"), count=3)
        if radii is None and radius is not None:
            radii = (radius, radius, radius)
        if radii is None:
            radii = _scene_float_sequence(
                (params.get("rx"), params.get("ry"), params.get("rz")), count=3
            )
        if radii is None:
            if norm_kind == "sphere":
                raise _err(
                    "Sphere geometry requires a finite radius.",
                    f"Sphere geometry for object {effective_name!r} requires a finite radius",
                )
            raise _err(
                "Ellipsoid geometry requires three finite radii.",
                f"Ellipsoid geometry for object {effective_name!r} requires three finite radii",
            )
        if norm_kind == "sphere" and mode != "object" and radii[0] == radii[1] == radii[2]:
            if mode == "override":
                expr = f"fm.Sphere({_py_float_roundtrip(radii[0])}, name={_py_repr(effective_name)})"
            else:
                expr = f"fm.Sphere({_py_float_roundtrip(radii[0])})"
        else:
            vals = ", ".join(_fmt_num(v) for v in radii)
            if mode == "override":
                expr = f"fm.Ellipsoid({vals}, name={_py_repr(effective_name)})"
            elif mode == "object":
                expr = f"fm.Ellipsoid({vals}{name_kw})"
            else:
                expr = f"fm.Ellipsoid({vals})"

    elif norm_kind == "ellipse":
        radii2 = _scene_float_sequence(params.get("radii"), count=2)
        if radii2 is None:
            radii2 = _scene_float_sequence((params.get("rx"), params.get("ry")), count=2)
        height = _finite_number(params.get("height"))
        if radii2 is None or height is None:
            raise _err(
                "Ellipse geometry requires finite radii and height.",
                f"Ellipse geometry for object {effective_name!r} requires finite radii and height",
            )
        vals = f"{_fmt_num(radii2[0])}, {_fmt_num(radii2[1])}, {_fmt_num(height)}"
        if mode == "override":
            expr = f"fm.Ellipse({vals}, name={_py_repr(effective_name)})"
        elif mode == "object":
            expr = f"fm.Ellipse({vals}{name_kw})"
        else:
            expr = f"fm.Ellipse({vals})"

    elif norm_kind == "cone":
        radius_bottom = _finite_number(params.get("radius_bottom"))
        radius_top = _finite_number(params.get("radius_top", 0.0))
        height = _finite_number(
            params.get("height") if params.get("height") is not None else params.get("length")
        )
        if radius_bottom is None or radius_top is None or height is None:
            raise _err(
                "Cone geometry requires finite radius_bottom, radius_top, and height.",
                f"Cone geometry for object {effective_name!r} requires finite radius_bottom, radius_top, and height",
            )
        axis_kw = _fmt_axis_kw(params.get("axis"), label="Cone geometry")
        base_args = (
            f"radius_bottom={_py_float_roundtrip(radius_bottom)}, "
            f"radius_top={_py_float_roundtrip(radius_top)}, "
            f"height={_py_float_roundtrip(height)}"
        )
        if mode == "override":
            expr = f"fm.Cone({base_args}, name={_py_repr(effective_name)}{axis_kw})"
        elif mode == "object":
            expr = f"fm.Cone({base_args}{axis_kw}{name_kw})"
        else:
            expr = f"fm.Cone({base_args}{axis_kw})"

    elif norm_kind == "torus":
        major_radius = _finite_number(params.get("major_radius"))
        minor_radius = _finite_number(params.get("minor_radius"))
        if major_radius is None or minor_radius is None:
            raise _err(
                "Torus geometry requires finite major_radius and minor_radius.",
                f"Torus geometry for object {effective_name!r} requires finite major_radius and minor_radius",
            )
        axis_kw = _fmt_axis_kw(params.get("axis"), label="Torus geometry")
        base_args = (
            f"major_radius={_py_float_roundtrip(major_radius)}, "
            f"minor_radius={_py_float_roundtrip(minor_radius)}"
        )
        if mode == "override":
            expr = f"fm.Torus({base_args}, name={_py_repr(effective_name)}{axis_kw})"
        elif mode == "object":
            expr = f"fm.Torus({base_args}{axis_kw}{name_kw})"
        else:
            expr = f"fm.Torus({base_args}{axis_kw})"

    elif norm_kind in {"polygonprism", "polygon_prism"}:
        ctx = (
            "PolygonPrism geometry"
            if mode == "shape"
            else f"PolygonPrism geometry for object {effective_name!r}"
        )
        verts_lit = _render_polygon_vertices_literal(params.get("vertices_xy"), context=ctx)
        thickness = _finite_number(params.get("thickness"))
        if thickness is None:
            raise _err(
                "PolygonPrism geometry requires finite thickness.",
                f"PolygonPrism geometry for object {effective_name!r} requires finite thickness",
            )
        base_args = f"vertices_xy={verts_lit}, thickness={_py_float_roundtrip(thickness)}"
        if mode == "override":
            expr = f"fm.PolygonPrism({base_args}, name={_py_repr(effective_name)})"
        elif mode == "object":
            expr = f"fm.PolygonPrism({base_args}{name_kw})"
        else:
            expr = f"fm.PolygonPrism({base_args})"

    elif norm_kind == "woodpile":
        from fullmag.meshing._woodpile import WoodpileSpec

        spec = WoodpileSpec.from_mapping({
            key: value for key, value in params.items()
            if key not in {"name", "translation", "transform"}
        })
        base_args = ", ".join(
            f"{key}={_py_parameter_literal(value)}" for key, value in spec.to_dict().items()
        )
        suffix = f", name={_py_repr(effective_name)}" if mode == "override" else (
            name_kw if mode == "object" else ""
        )
        expr = f"fm.Woodpile({base_args}{suffix})"

    elif norm_kind in {"wrinkleshell", "wrinkle_shell"}:
        width = _finite_number(params.get("width"))
        period_y = _finite_number(params.get("period_y"))
        thickness = _finite_number(params.get("thickness"))
        profile_expr = params.get("profile_expr") or params.get("profile")
        if (
            width is None
            or period_y is None
            or thickness is None
            or not isinstance(profile_expr, str)
            or not profile_expr.strip()
        ):
            raise _err(
                "WrinkleShell geometry requires finite width, period_y, thickness, and profile_expr.",
                f"WrinkleShell geometry for object {effective_name!r} requires valid dimensions and profile_expr",
            )
        membrane_strain = _finite_number(params.get("membrane_strain", 0.0))
        c13_over_c33 = _finite_number(params.get("c13_over_c33", 0.25))
        z0_val = _finite_number(params.get("z0", 0.0))
        if membrane_strain is None or c13_over_c33 is None or z0_val is None:
            raise _err(
                "WrinkleShell geometry requires finite membrane_strain, c13_over_c33, and z0.",
                f"WrinkleShell geometry for object {effective_name!r} has non-finite scalar parameter",
            )
        base_args = (
            f"width={_py_float_roundtrip(width)}, period_y={_py_float_roundtrip(period_y)}, "
            f"thickness={_py_float_roundtrip(thickness)}, profile={_py_repr(profile_expr)}, "
            f"membrane_strain={_py_float_roundtrip(membrane_strain)}, "
            f"c13_over_c33={_py_float_roundtrip(c13_over_c33)}, z0={_py_float_roundtrip(z0_val)}"
        )
        if mode == "override":
            expr = f"fm.WrinkleShell({base_args}, name={_py_repr(effective_name)})"
        elif mode == "shape":
            expr = f"fm.WrinkleShell({base_args})"
        else:
            expr = f"fm.WrinkleShell({base_args}{name_kw})"

    elif norm_kind in {"archwaveguide", "arch_waveguide"}:
        length = _finite_number(params.get("length"))
        width = _finite_number(params.get("width"))
        height = _finite_number(params.get("height"))
        arch_height = _finite_number(params.get("arch_height"))
        if length is None or width is None or height is None or arch_height is None:
            raise _err(
                "ArchWaveguide geometry requires finite dimensions.",
                f"ArchWaveguide geometry for object {effective_name!r} requires finite dimensions",
            )
        z0_raw = params.get("z0")
        z0 = _finite_number(z0_raw if z0_raw is not None else 0.0)
        if z0 is None:
            raise _err(
                "ArchWaveguide geometry requires finite z0.",
                f"ArchWaveguide geometry for object {effective_name!r} requires finite dimensions",
            )
        if mode == "shape":
            z0_kw = f", z0={_py_float_roundtrip(z0)}" if z0_raw is not None and z0 != 0.0 else ""
            expr = (
                f"fm.ArchWaveguide({_py_float_roundtrip(length)}, "
                f"{_py_float_roundtrip(width)}, {_py_float_roundtrip(height)}, "
                f"{_py_float_roundtrip(arch_height)}{z0_kw})"
            )
        else:
            base_args = (
                f"length={_fmt_num(length)}, width={_fmt_num(width)}, "
                f"height={_fmt_num(height)}, arch_height={_fmt_num(arch_height)}, "
                f"z0={_fmt_num(z0)}"
            )
            if mode == "override":
                expr = f"fm.ArchWaveguide({base_args}, name={_py_repr(effective_name)})"
            else:
                expr = f"fm.ArchWaveguide({base_args}{name_kw})"

    elif norm_kind in {"sinwaveguide", "sin_waveguide"}:
        length = _finite_number(params.get("length"))
        width = _finite_number(params.get("width"))
        height = _finite_number(params.get("height"))
        period = _finite_number(params.get("period"))
        amplitude = _finite_number(params.get("amplitude"))
        if any(v is None for v in (length, width, height, period, amplitude)):
            raise _err(
                "SinWaveguide geometry requires finite dimensions.",
                f"SinWaveguide geometry for object {effective_name!r} requires finite dimensions",
            )
        phase_raw = params.get("phase")
        z0_raw = params.get("z0")
        phase = _finite_number(phase_raw if phase_raw is not None else 0.0)
        z0 = _finite_number(z0_raw if z0_raw is not None else 0.0)
        if phase is None:
            raise _err(
                "SinWaveguide geometry requires finite phase.",
                f"SinWaveguide geometry for object {effective_name!r} requires finite dimensions",
            )
        if z0 is None:
            raise _err(
                "SinWaveguide geometry requires finite z0.",
                f"SinWaveguide geometry for object {effective_name!r} requires finite dimensions",
            )
        if mode == "shape":
            opts = []
            if phase_raw is not None and phase != 0.0:
                opts.append(f"phase={_py_float_roundtrip(phase)}")
            if z0_raw is not None and z0 != 0.0:
                opts.append(f"z0={_py_float_roundtrip(z0)}")
            opt_suffix = f", {', '.join(opts)}" if opts else ""
            expr = (
                f"fm.SinWaveguide({_py_float_roundtrip(length)}, "  # type: ignore[arg-type]
                f"{_py_float_roundtrip(width)}, {_py_float_roundtrip(height)}, "  # type: ignore[arg-type]
                f"{_py_float_roundtrip(period)}, {_py_float_roundtrip(amplitude)}{opt_suffix})"  # type: ignore[arg-type]
            )
        else:
            base_args = (
                f"length={_fmt_num(length)}, width={_fmt_num(width)}, "  # type: ignore[arg-type]
                f"height={_fmt_num(height)}, period={_fmt_num(period)}, "  # type: ignore[arg-type]
                f"amplitude={_fmt_num(amplitude)}, phase={_fmt_num(phase)}, "  # type: ignore[arg-type]
                f"z0={_fmt_num(z0)}"
            )
            if mode == "override":
                expr = f"fm.SinWaveguide({base_args}, name={_py_repr(effective_name)})"
            else:
                expr = f"fm.SinWaveguide({base_args}{name_kw})"

    elif norm_kind in _ANTENNA_LAYOUT_KINDS:
        layout_kind = str(params.get("kind") or raw_kind) if mode == "shape" else raw_kind
        layout_name = (
            str(explicit_name or name or object_label or "antenna")
            if mode == "shape"
            else effective_name
        )
        expr = _render_antenna_layout_expr(layout_kind, dict(params), name=layout_name)

    elif norm_kind in {"importedgeometry", "imported_geometry"}:
        raw_source = params.get("source")
        if mode == "shape":
            if not isinstance(raw_source, str) or not raw_source:
                raise ValueError("ImportedGeometry requires a source path.")
            kw_map: dict[str, object] = {"source": raw_source}
            for key in ("scale", "units", "volume", "name"):
                if params.get(key) is not None:
                    kw_map[key] = params[key]
            expr = f"fm.ImportedGeometry({_python_keyword_args(kw_map)})"
        elif mode == "override":
            source_str = str(raw_source or "")
            rel = _relativize_path(source_str, source_root) if source_root is not None else source_str
            kwargs_list = [f"source={_py_repr(rel)}", f"name={_py_repr(effective_name)}"]
            scale = params.get("scale")
            scale_vec = _scene_float_sequence(scale, count=3)
            if scale_vec is not None:
                kwargs_list.append(
                    f"scale=({_py_float_roundtrip(scale_vec[0])}, "
                    f"{_py_float_roundtrip(scale_vec[1])}, {_py_float_roundtrip(scale_vec[2])})"
                )
            else:
                scalar_scale = _finite_number(scale)
                if scalar_scale is not None and scalar_scale != 1.0:
                    kwargs_list.append(f"scale={_py_float_roundtrip(scalar_scale)}")
            units = params.get("units")
            if isinstance(units, str):
                kwargs_list.append(f"units={_py_repr(units)}")
            volume = params.get("volume")
            if isinstance(volume, str) and volume and volume != "full":
                kwargs_list.append(f"volume={_py_repr(volume)}")
            expr = f"fm.ImportedGeometry({', '.join(kwargs_list)})"
        else:
            source_str = str(raw_source or "")
            rel = _relativize_path(source_str, source_root) if source_root is not None else source_str
            kwargs_list = [f"source={_py_repr(rel)}"]
            scale = params.get("scale", 1.0)
            if scale != 1.0:
                kwargs_list.append(f"scale={_py_literal(scale)}")
            volume = params.get("volume", "full")
            if volume != "full":
                kwargs_list.append(f"volume={_py_repr(str(volume))}")
            if explicit_name is not None:
                kwargs_list.append(f"name={_py_repr(explicit_name)}")
            expr = f"fm.ImportedGeometry({', '.join(kwargs_list)})"

    elif norm_kind == "translate":
        raw_base = params.get("child") if params.get("child") is not None else params.get("base")
        offsets = _translate_geometry_offsets(params)
        if mode == "shape":
            if not isinstance(raw_base, Mapping) or offsets is None:
                raise ValueError(
                    "Translate geometry requires a child/base and three finite coordinates."
                )
            base_expr = _render_shape_expression(raw_base)
        else:
            if offsets is None:
                raise ValueError(
                    f"Translate geometry for object {effective_name!r} requires three finite coordinates"
                )
            base_kind, base_params = _extract_override_child_geometry(
                raw_base,
                parent_kind="Translate",
                operand_name="child" if params.get("child") is not None else "base",
                object_name=effective_name,
            )
            base_expr = render_geometry_spec(
                base_kind,
                base_params,
                mode=mode,
                name=effective_name,
                source_root=source_root,
            )
        node_offset, owner_offset = offsets
        expression = _render_translate_suffix(
            parenthesize_if_binary_csg(base_expr), node_offset, name=explicit_name
        )
        if owner_offset is not None and any(value != 0.0 for value in owner_offset):
            expression = _render_translate_suffix(
                parenthesize_if_binary_csg(expression), owner_offset
            )
        return expression

    elif norm_kind == "transform":
        raw_child = params.get("child") if params.get("child") is not None else params.get("base")
        if mode == "shape":
            if not isinstance(raw_child, Mapping):
                raise ValueError("Transform geometry requires a 'child' geometry.")
            child_expr = f"({_render_shape_expression(raw_child)})"
        else:
            child_kind, child_params = _extract_override_child_geometry(
                raw_child,
                parent_kind="Transform",
                operand_name="child",
                object_name=effective_name,
            )
            child_expr = parenthesize_if_binary_csg(
                render_geometry_spec(
                    child_kind,
                    child_params,
                    mode=mode,
                    name=effective_name,
                    source_root=source_root,
                )
            )
        transform_payload = (
            params["transform"]
            if isinstance(params.get("transform"), Mapping)
            else params
        )
        return _render_transform_dict_suffix(
            child_expr, transform_payload, name=explicit_name
        )

    elif norm_kind in {"sliceplane", "slice_plane"}:
        raw_child = params.get("child") if params.get("child") is not None else params.get("base")
        raw_origin = (
            params.get("plane_origin_m")
            if params.get("plane_origin_m") is not None
            else params.get("plane_origin")
        )
        origin = (
            _scene_float_sequence(raw_origin, count=3)
            if raw_origin is not None
            else (0.0, 0.0, 0.0)
        )
        normal = _scene_float_sequence(params.get("plane_normal"), count=3)
        keep_side = str(params.get("keep_side") or "positive").strip().lower()
        if mode == "shape":
            if not isinstance(raw_child, Mapping) or origin is None or normal is None:
                raise ValueError(
                    "SlicePlane geometry requires child, plane_origin, and plane_normal."
                )
            child_expr = f"({_render_shape_expression(raw_child)})"
        else:
            child_kind, child_params = _extract_override_child_geometry(
                raw_child,
                parent_kind="SlicePlane",
                operand_name="child",
                object_name=effective_name,
            )
            if origin is None or normal is None:
                raise ValueError(
                    f"SlicePlane geometry for object {effective_name!r} requires finite plane_origin and plane_normal"
                )
            child_expr = parenthesize_if_binary_csg(
                render_geometry_spec(
                    child_kind,
                    child_params,
                    mode=mode,
                    name=effective_name,
                    source_root=source_root,
                )
            )
        expr = (
            f"{child_expr}.slice_plane("
            f"origin=({_py_float_roundtrip(origin[0])}, {_py_float_roundtrip(origin[1])}, {_py_float_roundtrip(origin[2])}), "
            f"normal=({_py_float_roundtrip(normal[0])}, {_py_float_roundtrip(normal[1])}, {_py_float_roundtrip(normal[2])}), "
            f"keep={_py_repr(keep_side)}{name_kw})"
        )

    elif norm_kind in {"array3d", "array_3d"}:
        raw_child = params.get("child") if params.get("child") is not None else params.get("base")
        if mode == "shape":
            if not isinstance(raw_child, Mapping):
                raise ValueError("Array3D geometry requires a 'child' geometry.")
            child_expr = _render_shape_expression(raw_child)
        else:
            child_kind, child_params = _extract_override_child_geometry(
                raw_child,
                parent_kind="Array3D",
                operand_name="child",
                object_name=effective_name,
            )
            child_expr = render_geometry_spec(
                child_kind,
                child_params,
                mode=mode,
                name=f"{effective_name}_cell",
                source_root=source_root,
            )
        child_transform = params.get("child_transform")
        if isinstance(child_transform, Mapping):
            child_expr = _render_transform_dict_suffix(
                parenthesize_if_binary_csg(child_expr), child_transform
            )
        expr = _render_array3d_suffix(
            parenthesize_if_binary_csg(child_expr),
            params.get("axes"),
            merge_overlapping=bool(params.get("merge_overlapping", False)),
            name=explicit_name,
        )

    elif csg_op is not None:
        raw_operands = params.get("operands")
        if isinstance(raw_operands, list):
            active_exprs: list[str] = []
            for idx, raw_operand in enumerate(raw_operands):
                if not isinstance(raw_operand, Mapping):
                    if mode == "shape":
                        raise ValueError(f"{raw_kind} operand must be a mapping.")
                    raise ValueError(
                        f"{raw_kind} geometry for object {effective_name!r} operand[{idx}] must be a mapping"
                    )
                if raw_operand.get("enabled", True) is False:
                    continue
                op_source = (
                    raw_operand.get("geometry")
                    if isinstance(raw_operand.get("geometry"), Mapping)
                    else raw_operand
                )
                if mode == "shape":
                    op_expr = _render_shape_expression(op_source)
                else:
                    op_label = str(
                        raw_operand.get("operand_id")
                        or raw_operand.get("label")
                        or f"{effective_name}_op{idx}"
                    )
                    op_kind, op_params = _extract_override_child_geometry(
                        op_source,
                        parent_kind=raw_kind,
                        operand_name=f"operands[{idx}]",
                        object_name=effective_name,
                    )
                    op_expr = render_geometry_spec(
                        op_kind,
                        op_params,
                        mode=mode,
                        name=op_label,
                        source_root=source_root,
                    )
                op_transform = raw_operand.get("transform")
                if isinstance(op_transform, Mapping):
                    op_expr = _render_transform_dict_suffix(
                        parenthesize_if_binary_csg(op_expr), op_transform
                    )
                active_exprs.append(op_expr)
            if not active_exprs:
                if mode == "shape":
                    raise ValueError(
                        f"{raw_kind} geometry requires at least one enabled operand."
                    )
                raise ValueError(
                    f"{raw_kind} geometry for object {effective_name!r} requires at least one enabled operand"
                )
            expr = _fold_fluent_csg(csg_op, active_exprs, name=explicit_name)
        else:
            if csg_op == "difference":
                left_key, right_key = "base", "tool"
            elif csg_op == "xor":
                left_key, right_key = (
                    ("left", "right")
                    if "left" in params or "right" in params
                    else ("a", "b")
                )
            else:
                left_key, right_key = "a", "b"
            if mode == "shape":
                rendered_ops: list[str] = []
                for operand in (left_key, right_key):
                    child = params.get(operand)
                    if not isinstance(child, Mapping):
                        raise ValueError(
                            f"{raw_kind} geometry requires a '{operand}' operand."
                        )
                    rendered_ops.append(_render_shape_expression(child))
                expr = _fold_fluent_csg(csg_op, rendered_ops, name=explicit_name)
            else:
                left_kind, left_params = _extract_override_child_geometry(
                    params.get(left_key),
                    parent_kind=raw_kind,
                    operand_name=left_key,
                    object_name=effective_name,
                )
                right_kind, right_params = _extract_override_child_geometry(
                    params.get(right_key),
                    parent_kind=raw_kind,
                    operand_name=right_key,
                    object_name=effective_name,
                )
                left_expr = render_geometry_spec(
                    left_kind,
                    left_params,
                    mode=mode,
                    name=f"{effective_name}_{'lhs' if csg_op != 'difference' else 'base'}",
                    source_root=source_root,
                )
                right_expr = render_geometry_spec(
                    right_kind,
                    right_params,
                    mode=mode,
                    name=f"{effective_name}_{'rhs' if csg_op != 'difference' else 'tool'}",
                    source_root=source_root,
                )
                expr = _fold_fluent_csg(
                    csg_op, [left_expr, right_expr], name=explicit_name
                )
    else:
        if mode == "shape":
            if object_label:
                raise ValueError(
                    f"SceneDocument export does not support geometry kind '{raw_kind}' for object '{object_label}'."
                )
            raise ValueError(
                f"SceneDocument export does not support geometry kind '{raw_kind}'."
            )
        raise ValueError(
            f"unsupported geometry kind {raw_kind!r} for object {effective_name!r}"
        )

    if (
        mode == "shape"
        and explicit_name is not None
        and norm_kind
        in {
            "box",
            "cylinder",
            "sphere",
            "ellipsoid",
            "ellipse",
            "cone",
            "torus",
            "polygonprism",
            "polygon_prism",
            "archwaveguide",
            "arch_waveguide",
            "sinwaveguide",
            "sin_waveguide",
        }
    ):
        expr = f"{expr[:-1]}{name_kw})"

    if mode != "object":
        translation_keys = (
            ("translation", "translate", "by")
            if mode == "shape"
            else ("translation", "translate", "offset", "by")
        )
        raw_translation = None
        for tkey in translation_keys:
            if params.get(tkey) is not None:
                raw_translation = params.get(tkey)
                break
        translation = _scene_float_sequence(raw_translation, count=3)
        if translation is not None and any(value != 0.0 for value in translation):
            expr = (
                f"{parenthesize_if_binary_csg(expr)}.translate(("
                f"{_py_float_roundtrip(translation[0])}, "
                f"{_py_float_roundtrip(translation[1])}, "
                f"{_py_float_roundtrip(translation[2])}))"
            )
    return expr


def _geometry_object_to_spec(
    geometry: object,
    *,
    magnet_name: str,
) -> tuple[str, dict[str, object]]:
    """Normalize a typed fullmag.model.geometry object into a ``(kind, params)`` spec."""
    def _opt_name(geom_name: str | None, default_kind_name: str) -> dict[str, object]:
        if geom_name is not None and geom_name not in {
            default_kind_name,
            f"{magnet_name}_geom",
        }:
            return {"name": geom_name}
        return {}

    if isinstance(geometry, ANTENNA_LAYOUT_TYPES):
        return (
            type(geometry).__name__,
            {
                **{
                    k: v
                    for k, v in geometry.to_ir().items()
                    if k not in {"name", "kind"}
                },
                "name": geometry.geometry_name,
            },
        )
    if isinstance(geometry, ImportedGeometry):
        default_name = Path(geometry.source).stem
        params: dict[str, object] = {
            "source": geometry.source,
            "scale": geometry.scale,
            "volume": geometry.volume,
        }
        if geometry.name is not None and geometry.name not in {
            default_name,
            f"{magnet_name}_geom",
        }:
            params["name"] = geometry.name
        return "ImportedGeometry", params
    if isinstance(geometry, Box):
        return "Box", {"size": list(geometry.size), **_opt_name(geometry.name, "box")}
    if isinstance(geometry, Cylinder):
        return "Cylinder", {
            "radius": geometry.radius,
            "height": geometry.height,
            "axis": list(geometry.axis),
            **_opt_name(geometry.name, "cylinder"),
        }
    if isinstance(geometry, ArchWaveguide):
        return "ArchWaveguide", {
            "length": geometry.length,
            "width": geometry.width,
            "height": geometry.height,
            "arch_height": geometry.arch_height,
            "z0": geometry.z0,
            **_opt_name(geometry.name, "arch_waveguide"),
        }
    if isinstance(geometry, SinWaveguide):
        return "SinWaveguide", {
            "length": geometry.length,
            "width": geometry.width,
            "height": geometry.height,
            "period": geometry.period,
            "amplitude": geometry.amplitude,
            "phase": geometry.phase,
            "z0": geometry.z0,
            **_opt_name(geometry.name, "sin_waveguide"),
        }
    if isinstance(geometry, Woodpile):
        return "Woodpile", {**geometry.spec.to_dict(), **_opt_name(geometry.name, "woodpile")}
    if isinstance(geometry, WrinkleShell):
        return "WrinkleShell", {
            "width": geometry.width,
            "period_y": geometry.period_y,
            "thickness": geometry.thickness,
            "profile_expr": geometry.profile_expr,
            "membrane_strain": geometry.membrane_strain,
            "c13_over_c33": geometry.c13_over_c33,
            "z0": geometry.z0,
            **_opt_name(geometry.name, "wrinkle_shell"),
        }
    if isinstance(geometry, Ellipsoid):
        return "Ellipsoid", {
            "radii": [geometry.rx, geometry.ry, geometry.rz],
            **_opt_name(geometry.name, "ellipsoid"),
        }
    if isinstance(geometry, Ellipse):
        return "Ellipse", {
            "radii": [geometry.rx, geometry.ry],
            "height": geometry.height,
            **_opt_name(geometry.name, "ellipse"),
        }
    if isinstance(geometry, Cone):
        return "Cone", {
            "radius_bottom": geometry.radius_bottom,
            "radius_top": geometry.radius_top,
            "height": geometry.height,
            "axis": list(geometry.axis),
            **_opt_name(geometry.name, "cone"),
        }
    if isinstance(geometry, Torus):
        return "Torus", {
            "major_radius": geometry.major_radius,
            "minor_radius": geometry.minor_radius,
            "axis": list(geometry.axis),
            **_opt_name(geometry.name, "torus"),
        }
    if isinstance(geometry, PolygonPrism):
        return "PolygonPrism", {
            "vertices_xy": [list(pt) for pt in geometry.vertices_xy],
            "thickness": geometry.thickness,
            **_opt_name(geometry.name, "polygon_prism"),
        }
    if isinstance(geometry, Difference):
        bk, bp = _geometry_object_to_spec(geometry.base, magnet_name=magnet_name)
        tk, tp = _geometry_object_to_spec(geometry.tool, magnet_name=magnet_name)
        params = {
            "base": {"geometry_kind": bk, "geometry_params": bp},
            "tool": {"geometry_kind": tk, "geometry_params": tp},
        }
        if geometry.name != "difference":
            params["name"] = geometry.name
        return "Difference", params
    if isinstance(geometry, Union):
        ak, ap = _geometry_object_to_spec(geometry.a, magnet_name=magnet_name)
        bk, bp = _geometry_object_to_spec(geometry.b, magnet_name=magnet_name)
        params = {
            "a": {"geometry_kind": ak, "geometry_params": ap},
            "b": {"geometry_kind": bk, "geometry_params": bp},
        }
        if geometry.name != "union":
            params["name"] = geometry.name
        return "Union", params
    if isinstance(geometry, Intersection):
        ak, ap = _geometry_object_to_spec(geometry.a, magnet_name=magnet_name)
        bk, bp = _geometry_object_to_spec(geometry.b, magnet_name=magnet_name)
        params = {
            "a": {"geometry_kind": ak, "geometry_params": ap},
            "b": {"geometry_kind": bk, "geometry_params": bp},
        }
        if geometry.name != "intersection":
            params["name"] = geometry.name
        return "Intersection", params
    if isinstance(geometry, Xor):
        lk, lp = _geometry_object_to_spec(geometry.left, magnet_name=magnet_name)
        rk, rp = _geometry_object_to_spec(geometry.right, magnet_name=magnet_name)
        params = {
            "left": {"geometry_kind": lk, "geometry_params": lp},
            "right": {"geometry_kind": rk, "geometry_params": rp},
        }
        if geometry.name != "xor":
            params["name"] = geometry.name
        return "Xor", params
    if isinstance(geometry, Translate):
        bk, bp = _geometry_object_to_spec(geometry.geometry, magnet_name=magnet_name)
        params = {
            "child": {"geometry_kind": bk, "geometry_params": bp},
            "offset": list(geometry.offset),
        }
        if geometry.name is not None:
            params["name"] = geometry.name
        return "Translate", params
    if isinstance(geometry, Transform):
        ck, cp = _geometry_object_to_spec(geometry.child, magnet_name=magnet_name)
        params = {
            "child": {"geometry_kind": ck, "geometry_params": cp},
            "translation": list(geometry.translation),
            "rotation_quat": list(geometry.rotation_quat),
            "scale": list(geometry.scale),
            "pivot": list(geometry.pivot),
        }
        if geometry.name is not None:
            params["name"] = geometry.name
        return "Transform", params
    if isinstance(geometry, SlicePlane):
        ck, cp = _geometry_object_to_spec(geometry.child, magnet_name=magnet_name)
        params = {
            "child": {"geometry_kind": ck, "geometry_params": cp},
            "plane_origin": list(geometry.plane_origin),
            "plane_normal": list(geometry.plane_normal),
            "keep_side": geometry.keep_side,
        }
        if geometry.name is not None:
            params["name"] = geometry.name
        return "SlicePlane", params
    if isinstance(geometry, Array3D):
        ck, cp = _geometry_object_to_spec(geometry.child, magnet_name=magnet_name)
        params = {
            "child": {"geometry_kind": ck, "geometry_params": cp},
            "axes": geometry.axes,
            "merge_overlapping": geometry.merge_overlapping,
        }
        if geometry.name is not None:
            params["name"] = geometry.name
        return "Array3D", params
    raise ValueError(
        f"unsupported geometry kind for canonical rewrite: {type(geometry).__name__}"
    )


def _render_shape_expression(entry: Mapping[str, object]) -> str:
    raw_kind = str(entry.get("geometry_kind") or entry.get("kind") or "").strip()
    object_label = str(entry.get("name") or entry.get("object_id") or "").strip()
    params = entry.get("geometry_params")
    return render_geometry_spec(
        raw_kind,
        params if isinstance(params, Mapping) else {},
        mode="shape",
        name=str(entry.get("geometry_name") or object_label or "antenna"),
        object_label=object_label,
    )


def _render_geometry_expr_from_override(
    kind: str,
    params: dict[str, object],
    *,
    name: str,
    source_root: Path,
) -> str:
    return render_geometry_spec(
        kind,
        params,
        mode="override",
        name=name,
        source_root=source_root,
    )


def _render_geometry_expr(
    geometry: object,
    *,
    magnet_name: str,
    source_root: Path,
) -> str:
    kind, params = _geometry_object_to_spec(geometry, magnet_name=magnet_name)
    return render_geometry_spec(
        kind,
        params,
        mode="object",
        name=magnet_name,
        source_root=source_root,
    )


def _emit_region_shape_expr(
    region: Mapping[str, object],
    *,
    region_name: str,
    source_root: Path,
) -> str:
    raw_shape = region.get("shape")
    if isinstance(raw_shape, Mapping):
        return _render_region_shape_expr_from_payload(
            raw_shape,
            region_name=region_name,
            source_root=source_root,
        )
    selector = region.get("selector")
    if isinstance(selector, Mapping):
        sel_kind = str(selector.get("kind") or "box").strip().lower()
        if sel_kind == "box":
            min_m = _scene_float_sequence(selector.get("min_m"), count=3) or (0.0, 0.0, 0.0)
            max_m = _scene_float_sequence(selector.get("max_m"), count=3) or (0.0, 0.0, 0.0)
            size = tuple(max(0.0, hi - lo) for lo, hi in zip(min_m, max_m))
            center = tuple(0.5 * (lo + hi) for lo, hi in zip(min_m, max_m))
            params: dict[str, object] = {"size": list(size)}
            if any(abs(c) > 0.0 for c in center):
                params["translation"] = list(center)
            return render_geometry_spec(
                "Box",
                params,
                mode="shape",
                name=region_name,
                object_label=region_name,
                source_root=source_root,
            )
        if sel_kind in {"cylinder", "sphere", "ellipsoid"}:
            return _render_region_shape_expr_from_payload(
                selector,
                region_name=region_name,
                source_root=source_root,
            )
    raise ValueError(
        f"region {region_name!r} requires a valid shape or geometric selector payload"
    )


def _emit_object_initial_magnetization(
    init_spec: Mapping[str, object],
    *,
    var_name: str,
    obj_id: str,
    surface: SurfaceKind,
    source_root: Path,
) -> list[StatementNode]:
    init_kind = str(init_spec.get("kind") or "").strip().lower()
    meta = StatementMeta(
        domain="geometry_materials",
        entity_id=obj_id,
        field_path="initial_state",
        surface=surface,
    )
    if init_kind == "uniform":
        direction = _scene_float_sequence(
            init_spec.get("direction") if init_spec.get("direction") is not None else init_spec.get("value"),
            count=3,
        )
        if direction is not None:
            return [
                AssignStmt(
                    target=f"{var_name}.m",
                    value=CallStmt(
                        callee="fm.texture.uniform",
                        args=direction,
                        meta=meta,
                    ),
                    meta=meta,
                )
            ]
        return []
    if init_kind == "random":
        seed = init_spec.get("seed")
        rand_kwargs = (
            (("seed", int(seed)),)
            if isinstance(seed, int) and not isinstance(seed, bool)
            else ()
        )
        return [
            AssignStmt(
                target=f"{var_name}.m",
                value=CallStmt(
                    callee="fm.texture.random",
                    kwargs=rand_kwargs,
                    meta=meta,
                ),
                meta=meta,
            )
        ]
    if init_kind in {"loadfile", "sampled", "file"} or init_spec.get("source_path"):
        source_path = init_spec.get("source_path") or init_spec.get("path")
        if isinstance(source_path, str) and source_path.strip():
            lf_kwargs: list[tuple[str, object]] = []
            fmt = init_spec.get("format") or init_spec.get("source_format")
            if isinstance(fmt, str) and fmt.strip() and fmt != "json":
                lf_kwargs.append(("format", fmt.strip()))
            dataset = init_spec.get("dataset")
            if isinstance(dataset, str) and dataset.strip() and dataset != "values":
                lf_kwargs.append(("dataset", dataset.strip()))
            sample = init_spec.get("sample_index", init_spec.get("sample"))
            if isinstance(sample, int) and not isinstance(sample, bool) and sample >= 0:
                lf_kwargs.append(("sample", sample))
            rel_path = _relativize_path(source_path, source_root)
            return [
                CallStmt(
                    callee=f"{var_name}.m.loadfile",
                    args=(rel_path,),
                    kwargs=tuple(lf_kwargs),
                    meta=meta,
                )
            ]
        return []

    rendered_expr = _render_texture_expression(init_spec)
    if rendered_expr is None:
        rendered_expr = _render_initial_magnetization_expr_from_payload(
            dict(init_spec),
            source_root=source_root,
        )
    if rendered_expr is not None:
        return [
            AssignStmt(
                target=f"{var_name}.m",
                value=RawExpr(rendered_expr),
                meta=meta,
            )
        ]
    return []


def emit_geometry_materials(
    doc_or_payload: AuthoringDoc | Mapping[str, object],
    surface: SurfaceKind = "study",
) -> list[StatementNode]:
    """Emit typed StatementIR nodes for geometries, materials, regions, and initial states."""
    source_root = Path(".")
    doc_regions: list[dict[str, object]] = []
    initial_state_override: dict[str, object] | None = None
    if isinstance(doc_or_payload, AuthoringDoc):
        objects = list(doc_or_payload.objects)
        materials = dict(doc_or_payload.materials)
        doc_regions = list(doc_or_payload.regions)
        raw_init_ov = doc_or_payload.outputs.get("initial_state")
        if isinstance(raw_init_ov, Mapping):
            initial_state_override = dict(raw_init_ov)
    else:
        payload = _normalize_mapping(doc_or_payload)
        raw_root = payload.get("source_root")
        if isinstance(raw_root, (str, Path)) and str(raw_root).strip():
            source_root = Path(raw_root)
        raw_init_ov = payload.get("initial_state")
        if isinstance(raw_init_ov, Mapping) and ("objects" in payload or raw_init_ov.get("source_path") or raw_init_ov.get("file")):
            initial_state_override = dict(raw_init_ov)
        raw_objects = payload.get("objects")
        if isinstance(raw_objects, Sequence) and not isinstance(raw_objects, (str, bytes)):
            objects = [dict(o) for o in raw_objects if isinstance(o, Mapping)]
        elif "geometry" in payload or "geometry_kind" in payload:
            objects = [payload]
        else:
            objects = []
        raw_mats = payload.get("materials")
        materials = (
            {str(k): dict(v) for k, v in raw_mats.items() if isinstance(v, Mapping)}
            if isinstance(raw_mats, Mapping)
            else {}
        )
        raw_doc_regions = payload.get("regions")
        if isinstance(raw_doc_regions, Sequence) and not isinstance(raw_doc_regions, (str, bytes)) and "objects" in payload:
            doc_regions = [dict(r) for r in raw_doc_regions if isinstance(r, Mapping)]

    if not objects:
        return []

    statements: list[StatementNode] = []
    used_vars: set[str] = set()
    root = "study" if surface == "study" else "fm"

    for obj in objects:
        obj_name = str(obj.get("name") or obj.get("id") or "body")
        obj_id = str(obj.get("id") or obj.get("object_id") or obj_name)
        role = str(obj.get("role") or "magnet").strip().lower()
        var_name = _unique_identifier(_safe_identifier(obj_name), used_vars)
        used_vars.add(var_name)

        geom_entry = obj.get("geometry") if isinstance(obj.get("geometry"), Mapping) else obj
        geom_kind = str(geom_entry.get("geometry_kind") or geom_entry.get("kind") or "Box")
        geom_params = (
            geom_entry.get("geometry_params")
            if isinstance(geom_entry.get("geometry_params"), Mapping)
            else {}
        )
        geom_name = obj.get("geometry_name") or geom_entry.get("geometry_name")
        geom_expr = render_geometry_spec(
            geom_kind,
            geom_params,
            mode="shape",
            name=str(geom_name or obj_name),
            object_label=obj_name,
            source_root=source_root,
        )

        ctor_kwargs: list[tuple[str, object]] = [("name", obj_name)]
        if role == "magnet":
            ctor_callee = f"{root}.geometry"
        elif role == "solid":
            ctor_callee = f"{root}.solid"
        elif role == "antenna":
            ctor_callee = f"{root}.antenna_object"
        else:
            ctor_callee = f"{root}.geometry_object"
            ctor_kwargs.append(("type", role))
        if obj_id != obj_name:
            ctor_kwargs.append(("object_id", obj_id))
        if isinstance(geom_name, str) and geom_name.strip():
            ctor_kwargs.append(("geometry_name", geom_name.strip()))

        statements.append(
            AssignStmt(
                target=var_name,
                value=CallStmt(
                    callee=ctor_callee,
                    args=(RawExpr(geom_expr),),
                    kwargs=tuple(ctor_kwargs),
                    meta=StatementMeta(
                        domain="geometry_materials",
                        entity_id=obj_id,
                        field_path="geometry",
                        surface=surface,
                    ),
                ),
                meta=StatementMeta(
                    domain="geometry_materials",
                    entity_id=obj_id,
                    field_path="geometry",
                    surface=surface,
                ),
            )
        )

        region_name = obj.get("region_name")
        if isinstance(region_name, str) and region_name and region_name != obj_name:
            statements.append(
                AssignStmt(
                    target=f"{var_name}.region_name",
                    value=region_name,
                    meta=StatementMeta(
                        domain="geometry_materials",
                        entity_id=obj_id,
                        field_path="region_name",
                        surface=surface,
                    ),
                )
            )

        mat_props: dict[str, object] = {}
        mat_ref = obj.get("material_ref")
        if isinstance(mat_ref, str) and mat_ref in materials:
            mat_entry = materials[mat_ref]
            props = mat_entry.get("properties") if isinstance(mat_entry.get("properties"), Mapping) else mat_entry
            mat_props.update(dict(props))
        if isinstance(obj.get("material"), Mapping):
            mat_props.update(dict(obj["material"]))  # type: ignore[arg-type]

        dmi_selection = _resolve_geometry_dmi_selection(
            obj.get("physics_stack"),
            material=mat_props,
        )
        normalized_stack = dmi_selection["physics_stack"]  # type: ignore[assignment]

        emitted_mat_attrs: set[str] = set()
        if role == "magnet":
            for attr in ("Ms", "Aex", "alpha", "Ku1", "Ku2", "Kc1", "Kc2", "Kc3"):
                val = _number_or_none(mat_props.get(attr))
                if val is None:
                    continue
                emitted_mat_attrs.add(attr)
                statements.append(
                    AssignStmt(
                        target=f"{var_name}.{attr}",
                        value=val,
                        meta=StatementMeta(
                            domain="geometry_materials",
                            entity_id=obj_id,
                            field_path=f"material.{attr}",
                            surface=surface,
                        ),
                    )
                )

            for attr_name, alias in (
                ("anisU", "anis_u"),
                ("anisC1", "anis_c1"),
                ("anisC2", "anis_c2"),
            ):
                vec = _scene_float_sequence(
                    mat_props.get(attr_name) if mat_props.get(attr_name) is not None else mat_props.get(alias),
                    count=3,
                )
                if vec is not None:
                    emitted_mat_attrs.add(attr_name)
                    statements.append(
                        AssignStmt(
                            target=f"{var_name}.{attr_name}",
                            value=vec,
                            meta=StatementMeta(
                                domain="geometry_materials",
                                entity_id=obj_id,
                                field_path=f"material.{attr_name}",
                                surface=surface,
                            ),
                        )
                    )

            dmi_val = dmi_selection["dind"]
            if dmi_val is not None:
                emitted_mat_attrs.add("Dind")
                statements.append(
                    AssignStmt(
                        target=f"{var_name}.Dind",
                        value=dmi_val,
                        meta=StatementMeta(
                            domain="geometry_materials",
                            entity_id=obj_id,
                            field_path="material.Dind",
                            surface=surface,
                        ),
                    )
                )
            bulk_dmi_val = dmi_selection["dbulk"]
            if bulk_dmi_val is not None:
                emitted_mat_attrs.add("Dbulk")
                statements.append(
                    AssignStmt(
                        target=f"{var_name}.Dbulk",
                        value=bulk_dmi_val,
                        meta=StatementMeta(
                            domain="geometry_materials",
                            entity_id=obj_id,
                            field_path="material.Dbulk",
                            surface=surface,
                        ),
                    )
                )
            dmi_normal_field = dmi_selection.get("dmi_interface_normal_field")
            if isinstance(dmi_normal_field, Mapping):
                statements.append(
                    AssignStmt(
                        target=f"{var_name}.dmi_interface_normal",
                        value=RawExpr(_render_material_parameter_field_expr(dmi_normal_field)),
                        meta=StatementMeta(
                            domain="geometry_materials",
                            entity_id=obj_id,
                            field_path="material.dmi_interface_normal",
                            surface=surface,
                        ),
                    )
                )
            else:
                dmi_normal = dmi_selection["dmi_interface_normal"]
                if dmi_normal is not None:
                    statements.append(
                        AssignStmt(
                            target=f"{var_name}.dmi_interface_normal",
                            value=tuple(dmi_normal),  # type: ignore[arg-type]
                            meta=StatementMeta(
                                domain="geometry_materials",
                                entity_id=obj_id,
                                field_path="material.dmi_interface_normal",
                                surface=surface,
                            ),
                        )
                    )

            uniaxial = _physics_stack_uniaxial_params(normalized_stack)
            if uniaxial is not None:
                if "Ku1" not in emitted_mat_attrs:
                    statements.append(
                        AssignStmt(
                            target=f"{var_name}.Ku1",
                            value=uniaxial["ku1"],
                            meta=StatementMeta(
                                domain="geometry_materials",
                                entity_id=obj_id,
                                field_path="material.Ku1",
                                surface=surface,
                            ),
                        )
                    )
                if uniaxial["ku2"] != 0.0 and "Ku2" not in emitted_mat_attrs:
                    statements.append(
                        AssignStmt(
                            target=f"{var_name}.Ku2",
                            value=uniaxial["ku2"],
                            meta=StatementMeta(
                                domain="geometry_materials",
                                entity_id=obj_id,
                                field_path="material.Ku2",
                                surface=surface,
                            ),
                        )
                    )
                if "anisU" not in emitted_mat_attrs:
                    axis_field = uniaxial.get("axis_field")
                    if isinstance(axis_field, Mapping):
                        anis_u_value: object = RawExpr(
                            _render_material_parameter_field_expr(axis_field)
                        )
                    else:
                        anis_u_value = tuple(uniaxial["axis"])  # type: ignore[arg-type]
                    statements.append(
                        AssignStmt(
                            target=f"{var_name}.anisU",
                            value=anis_u_value,
                            meta=StatementMeta(
                                domain="geometry_materials",
                                entity_id=obj_id,
                                field_path="material.anisU",
                                surface=surface,
                            ),
                        )
                    )

            cubic = _physics_stack_cubic_params(normalized_stack)
            if cubic is not None:
                for attr_name, key in (("Kc1", "kc1"), ("Kc2", "kc2"), ("Kc3", "kc3")):
                    if attr_name not in emitted_mat_attrs:
                        statements.append(
                            AssignStmt(
                                target=f"{var_name}.{attr_name}",
                                value=cubic[key],
                                meta=StatementMeta(
                                    domain="geometry_materials",
                                    entity_id=obj_id,
                                    field_path=f"material.{attr_name}",
                                    surface=surface,
                                ),
                            )
                        )
                for attr_name, key in (("anisC1", "axis1"), ("anisC2", "axis2")):
                    if attr_name not in emitted_mat_attrs:
                        statements.append(
                            AssignStmt(
                                target=f"{var_name}.{attr_name}",
                                value=tuple(cubic[key]),
                                meta=StatementMeta(
                                    domain="geometry_materials",
                                    entity_id=obj_id,
                                    field_path=f"material.{attr_name}",
                                    surface=surface,
                                ),
                            )
                        )

        raw_obj_init = obj.get("initial_state")
        if not isinstance(raw_obj_init, Mapping):
            raw_obj_init = obj.get("magnetization")
        init_selection = _resolve_initial_magnetization_selection(
            raw_obj_init,
            initial_state_override=initial_state_override,
            magnet_name=obj_name,
            object_id=obj_id,
        )
        if init_selection is not None:
            if init_selection.get("kind") == "initial_state_file":
                load_kwargs: list[tuple[str, object]] = []
                fmt = init_selection.get("format")
                if isinstance(fmt, str) and fmt and fmt != "json":
                    load_kwargs.append(("format", fmt))
                ds = init_selection.get("dataset")
                if isinstance(ds, str) and ds and ds != "values":
                    load_kwargs.append(("dataset", ds))
                s_idx = init_selection.get("sample_index")
                if isinstance(s_idx, int) and s_idx >= 0:
                    load_kwargs.append(("sample", s_idx))
                statements.append(
                    CallStmt(
                        callee=f"{var_name}.m.loadfile",
                        args=(_relativize_path(str(init_selection["source_path"]), source_root),),
                        kwargs=tuple(load_kwargs),
                        meta=StatementMeta(
                            domain="geometry_materials",
                            entity_id=obj_id,
                            field_path="magnetization",
                            surface=surface,
                        ),
                    )
                )
            elif isinstance(init_selection.get("magnetization"), Mapping):
                statements.extend(
                    _emit_object_initial_magnetization(
                        init_selection["magnetization"],  # type: ignore[arg-type]
                        var_name=var_name,
                        obj_id=obj_id,
                        surface=surface,
                        source_root=source_root,
                    )
                )

        absorbing_boundary = obj.get("absorbing_boundary")
        if absorbing_boundary is not None:
            from fullmag.runtime.script_builder.domains.couplings_boundaries import (
                _emit_absorbing_boundary_statements,
            )

            statements.extend(
                _emit_absorbing_boundary_statements(
                    var_name,
                    absorbing_boundary,
                    entity_id=obj_id,
                    surface=surface,
                )
            )

        raw_regions = (
            obj.get("regions")
            if obj.get("regions") is not None
            else obj.get("object_regions")
        )
        object_regions: list[Mapping[str, object]] = []
        if isinstance(raw_regions, Sequence) and not isinstance(raw_regions, (str, bytes)):
            object_regions.extend(r for r in raw_regions if isinstance(r, Mapping))
        if not object_regions and doc_regions:
            object_regions.extend(
                r
                for r in doc_regions
                if str(r.get("owner_object") or r.get("object_id") or "") in {obj_id, obj_name}
            )
        for region in object_regions:
            reg_id = str(region.get("region_id") or region.get("id") or "")
            reg_name = str(region.get("name") or (reg_id.rsplit(":", 1)[-1] if reg_id else "region"))
            reg_var = _unique_identifier(f"{var_name}_{_safe_identifier(reg_name)}", used_vars)
            used_vars.add(reg_var)
            shape_expr = _emit_region_shape_expr(
                region,
                region_name=reg_name,
                source_root=source_root,
            )
            reg_kwargs: list[tuple[str, object]] = []
            if reg_id:
                reg_kwargs.append(("region_id", reg_id))
            frame = region.get("frame")
            if isinstance(frame, str) and frame and frame != "object":
                reg_kwargs.append(("frame", frame))
            if region.get("enabled") is False:
                reg_kwargs.append(("enabled", False))
            priority = region.get("priority")
            if isinstance(priority, int) and not isinstance(priority, bool) and priority != 0:
                reg_kwargs.append(("priority", priority))
            realization_policy = region.get("realization_policy")
            if isinstance(realization_policy, str) and realization_policy and realization_policy != "inherit":
                reg_kwargs.append(("realization_policy", realization_policy))
            reg_meta = StatementMeta(
                domain="geometry_materials",
                entity_id=reg_id or reg_name,
                field_path="regions",
                surface=surface,
            )
            statements.append(
                AssignStmt(
                    target=reg_var,
                    value=CallStmt(
                        callee=f"{var_name}.add_region",
                        args=(reg_name, RawExpr(shape_expr)),
                        kwargs=tuple(reg_kwargs),
                        meta=reg_meta,
                    ),
                    meta=reg_meta,
                )
            )

            mesh_kwargs = _region_mesh_policy_items(_normalize_mapping(region.get("mesh_policy")))
            if mesh_kwargs:
                statements.append(
                    CallStmt(
                        callee=f"{reg_var}.mesh",
                        kwargs=mesh_kwargs,
                        meta=StatementMeta(
                            domain="geometry_materials",
                            entity_id=reg_id or reg_name,
                            field_path="regions.mesh_policy",
                            surface=surface,
                        ),
                    )
                )

            emitted_region_params: set[str] = set()
            material_overrides = region.get("material_overrides")
            if isinstance(material_overrides, Sequence) and not isinstance(material_overrides, (str, bytes)):
                for raw_ov in material_overrides:
                    if not isinstance(raw_ov, Mapping):
                        continue
                    param = str(raw_ov.get("parameter") or "").strip()
                    if not param:
                        continue
                    emitted_region_params.add(param)
                    val_spec = raw_ov.get("value")
                    if isinstance(val_spec, Mapping) and "kind" in val_spec:
                        field_expr = _render_material_parameter_field_expr(val_spec)
                        val_arg: object = RawExpr(field_expr)
                    else:
                        val_arg = val_spec
                    ov_kwargs: list[tuple[str, object]] = []
                    if raw_ov.get("priority") is not None:
                        ov_kwargs.append(("priority", int(raw_ov["priority"])))  # type: ignore[arg-type]
                    if raw_ov.get("conflict_policy") is not None:
                        ov_kwargs.append(("conflict_policy", str(raw_ov["conflict_policy"])))
                    statements.append(
                        CallStmt(
                            callee=f"{reg_var}.set_material",
                            args=(param, val_arg),
                            kwargs=tuple(ov_kwargs),
                            meta=StatementMeta(
                                domain="geometry_materials",
                                entity_id=reg_id or reg_name,
                                field_path=f"regions.{param}",
                                surface=surface,
                            ),
                        )
                    )
            for attr in ("Ms", "Aex", "alpha", "Dind", "Dbulk", "Ku1", "Ku2", "Kc1", "Kc2", "Kc3"):
                if attr in emitted_region_params:
                    continue
                val = _number_or_none(region.get(attr))
                if val is not None:
                    statements.append(
                        CallStmt(
                            callee=f"{reg_var}.set_material",
                            args=(attr, val),
                            meta=StatementMeta(
                                domain="geometry_materials",
                                entity_id=reg_id or reg_name,
                                field_path=f"regions.{attr}",
                                surface=surface,
                            ),
                        )
                    )

            texture_override = _normalize_mapping(region.get("texture_override"))
            reg_texture = texture_override.get("initial_magnetization")
            if isinstance(reg_texture, Mapping):
                tex_expr = _render_texture_expression(reg_texture) or _render_initial_magnetization_expr_from_payload(
                    dict(reg_texture),
                    source_root=source_root,
                )
                if tex_expr is not None:
                    statements.append(
                        AssignStmt(
                            target=f"{reg_var}.texture",
                            value=RawExpr(tex_expr),
                            meta=StatementMeta(
                                domain="geometry_materials",
                                entity_id=reg_id or reg_name,
                                field_path="regions.texture",
                                surface=surface,
                            ),
                        )
                    )

    return statements


register_domain_emitter("geometry_materials", emit_geometry_materials)
