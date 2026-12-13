"""Semantic size-field planning layer.

PR 3 — Separates field-stack construction from the asset pipeline so that
size fields can be reasoned about and tested as a pure-data layer.

The functions in this module build *field descriptors* — plain dicts with
``kind`` and ``params`` keys — that are later realized as Gmsh background
fields by ``gmsh_bridge._apply_mesh_options()``.

Field kinds:

Component-aware path (when Gmsh has volume-tag identity):
  - ``ComponentVolumeConstant`` — set size inside a named component volume
  - ``InterfaceShellThreshold`` — refine near component surface (shell)
  - ``TransitionShellThreshold`` — smooth transition from shell to airbox
  - ``AxisAlignedBoxDistanceThreshold`` — analytic air shell around a box-like body
  - ``EdgeDistanceThreshold`` — refine near component boundary curves
  - ``CornerDistanceThreshold`` — refine near component boundary curve endpoints
  - ``ComponentRestrictedBox`` — refine inside a named component sub-box
  - ``ComponentRestrictedCylinder`` — refine inside a named component radial disk

Bounds-based fallback (concatenated-STL or unknown topology):
  - ``Box`` — set size inside an axis-aligned bounding box
  - ``BoundsSurfaceThreshold`` — refine near an inferred surface (bounds)
"""
from __future__ import annotations

import math
from typing import Mapping, Sequence

from fullmag._progress import emit_progress
from fullmag._validation import parse_bool, parse_finite_float, parse_integer
from fullmag.model.discretization import PerObjectMeshRecipe, SharedMeshAssemblyPolicy
from fullmag.model.domain_frame import geometry_bounds
from fullmag.model.geometry import ArchWaveguide, Box, Geometry, Translate

from ._gmsh_types import mesh_size_preset_scale
from .gmsh_bridge import MeshOptions

from ._mesh_targets import (
    _MESH_GEOMETRY_POLICY_KEYS,
    _canonicalize_geometry_owner_mapping,
    _coerce_positive_float,
    _geometry_owner_alias_index,
    _resolve_geometry_owner_name,
    _scope_per_geometry_entries,
)

_NO_OP_FIELD_SIZE = 1.0e22
_AIRBOX_BOUNDARY_TRANSITION_TOKENS = {"airbox_boundary", "airbox-boundary", "auto_boundary"}


def _first_defined(mapping: Mapping[str, object] | None, *keys: str) -> object | None:
    """Return the first explicitly supplied value, preserving falsey values.

    Legacy mesh metadata uses aliases (for example ``bulk_hmax``/``hmax``),
    and an explicit zero is a meaningful disable token for optional fields.
    Boolean ``or`` chains lose that distinction and can silently re-enable an
    alias.  Only a missing/``None`` value falls through to the next key.
    """
    if mapping is None:
        return None
    for key in keys:
        if key in mapping and mapping[key] is not None:
            return mapping[key]
    return None


def _is_airbox_boundary_transition(value: object) -> bool:
    return (
        isinstance(value, str)
        and value.strip().lower() in _AIRBOX_BOUNDARY_TRANSITION_TOKENS
    )


def _airbox_boundary_clearance(
    *,
    bounds_min: Sequence[float],
    bounds_max: Sequence[float],
    airbox_bounds: tuple[Sequence[float], Sequence[float]] | None,
    mode: str,
) -> float | None:
    if airbox_bounds is None:
        return None
    airbox_min, airbox_max = airbox_bounds
    gaps = [
        max(
            float(bounds_min[axis]) - float(airbox_min[axis]),
            float(airbox_max[axis]) - float(bounds_max[axis]),
            0.0,
        )
        for axis in range(3)
    ]
    if not any(gap > 0.0 for gap in gaps):
        return None
    if mode == "corner":
        return math.sqrt(sum(gap * gap for gap in gaps))
    return max(gaps)


def _resolve_airbox_boundary_transition_span(
    value: object,
    *,
    bounds_min: Sequence[float],
    bounds_max: Sequence[float],
    airbox_bounds: tuple[Sequence[float], Sequence[float]] | None,
    dist_min: float,
    mode: str,
    context: str,
) -> float | None:
    if not _is_airbox_boundary_transition(value):
        return None
    clearance = _airbox_boundary_clearance(
        bounds_min=bounds_min,
        bounds_max=bounds_max,
        airbox_bounds=airbox_bounds,
        mode=mode,
    )
    if clearance is None:
        raise ValueError(
            f"{context}: airbox_boundary transition distance requires rectangular airbox bounds"
        )
    span = clearance - float(dist_min)
    return max(span, 1.0e-18)


def _unwrap_translated_geometry(geometry: Geometry) -> Geometry | object:
    current: Geometry | object = geometry
    while isinstance(current, Translate):
        current = current.geometry
    return current


def _unwrap_translated_box_geometry(geometry: Geometry) -> Box | None:
    current = _unwrap_translated_geometry(geometry)
    return current if isinstance(current, Box) else None


def _rectangular_perimeter_size(geometry: Geometry) -> tuple[float, float, float] | None:
    box = _unwrap_translated_box_geometry(geometry)
    if box is not None:
        return tuple(float(component) for component in box.size)
    flat_arch = _unwrap_translated_flat_arch_waveguide_geometry(geometry)
    if flat_arch is not None:
        return (
            float(flat_arch.length),
            float(flat_arch.width),
            float(flat_arch.height),
        )
    return None


def _unwrap_translated_flat_arch_waveguide_geometry(geometry: Geometry) -> ArchWaveguide | None:
    current = _unwrap_translated_geometry(geometry)
    if not isinstance(current, ArchWaveguide):
        return None
    tolerance = max(abs(current.height), abs(current.length), 1.0) * 1.0e-15
    return current if math.isclose(current.arch_height, 0.0, abs_tol=tolerance) else None


def _uses_analytic_box_air_shell(geometry: Geometry) -> bool:
    return _unwrap_translated_flat_arch_waveguide_geometry(geometry) is not None


def _perimeter_refinement_config(
    geometry: Geometry,
    *,
    entry: Mapping[str, object] | None,
    component_aware: bool,
) -> dict[str, float] | None:
    if entry is None:
        return None

    edge_hmax = _coerce_positive_float(
        _first_defined(entry, "edge_maximum_element_size", "edge_hmax")
    )
    edge_thickness = _coerce_positive_float(entry.get("edge_thickness"))
    corner_hmax = _coerce_positive_float(
        _first_defined(entry, "corner_maximum_element_size", "corner_hmax")
    )
    corner_extent = _coerce_positive_float(entry.get("corner_extent"))

    if all(value is None for value in (edge_hmax, edge_thickness, corner_hmax, corner_extent)):
        return None

    if not component_aware:
        emit_progress(
            f"Gmsh: warning - edge/corner refinement for '{geometry.geometry_name}' "
            "requires component-aware shared-domain meshing; skipping in fallback path"
        )
        return None

    if (edge_hmax is None) != (edge_thickness is None):
        raise ValueError(
            f"{geometry.geometry_name}: edge_maximum_element_size and edge_thickness must be set together"
        )
    if (corner_hmax is None) != (corner_extent is None):
        raise ValueError(
            f"{geometry.geometry_name}: corner_maximum_element_size and corner_extent must be set together"
        )
    rectangular_size = _rectangular_perimeter_size(geometry)
    if rectangular_size is None:
        return {
            key: value
            for key, value in {
                "edge_hmax": edge_hmax,
                "edge_thickness": edge_thickness,
                "corner_hmax": corner_hmax,
                "corner_extent": corner_extent,
            }.items()
            if value is not None
        }

    sx, sy, sz = rectangular_size
    in_plane_dims = sorted((sx, sy, sz), reverse=True)[:2]
    min_in_plane_dim = min(in_plane_dims)
    half_min_in_plane_dim = 0.5 * min_in_plane_dim

    if edge_thickness is not None and edge_thickness >= half_min_in_plane_dim:
        raise ValueError(
            f"{geometry.geometry_name}: edge_thickness must be smaller than half of the smaller in-plane dimension"
        )
    if corner_extent is not None and corner_extent >= half_min_in_plane_dim:
        raise ValueError(
            f"{geometry.geometry_name}: corner_extent must be smaller than half of the smaller in-plane dimension"
        )
    if (
        edge_hmax is not None
        and corner_hmax is not None
        and corner_hmax > edge_hmax
    ):
        raise ValueError(
            f"{geometry.geometry_name}: corner_maximum_element_size must be less than or equal to edge_maximum_element_size"
        )

    return {
        key: value
        for key, value in {
            "edge_hmax": edge_hmax,
            "edge_thickness": edge_thickness,
            "corner_hmax": corner_hmax,
            "corner_extent": corner_extent,
        }.items()
        if value is not None
    }


def _build_perimeter_refinement_fields(
    geometries: list[Geometry],
    *,
    default_hmax: float,
    override_by_name: dict[str, Mapping[str, object]],
    bounds_by_name: dict[str, tuple] | None = None,
    airbox_bounds: tuple[Sequence[float], Sequence[float]] | None = None,
    component_aware: bool = False,
) -> list[dict[str, object]]:
    """Build box-local or component-boundary edge and corner refinement fields."""
    fields: list[dict[str, object]] = []
    for geometry in geometries:
        entry = override_by_name.get(geometry.geometry_name)
        if entry is None:
            continue

        refinement = _perimeter_refinement_config(
            geometry,
            entry=entry,
            component_aware=component_aware,
        )
        if refinement is None:
            continue

        if bounds_by_name is not None:
            bounds_pair = bounds_by_name.get(geometry.geometry_name)
            if bounds_pair is None:
                continue
            bounds_min, bounds_max = bounds_pair
        else:
            bounds_min, bounds_max = geometry_bounds(geometry, source_root=None)
        if bounds_min is None or bounds_max is None:
            continue

        rectangular_size = _rectangular_perimeter_size(geometry)
        if rectangular_size is None:
            transition_growth = (
                _coerce_positive_float(entry.get("transition_growth"))
                if entry is not None
                else None
            )
            if "edge_hmax" in refinement and "edge_thickness" in refinement:
                edge_thickness = float(refinement["edge_thickness"])
                raw_edge_transition_distance = (
                    entry.get("edge_transition_distance")
                    if entry is not None
                    else None
                )
                edge_transition_distance = _coerce_positive_float(
                    raw_edge_transition_distance
                )
                if edge_transition_distance is None:
                    edge_transition_distance = _resolve_airbox_boundary_transition_span(
                        raw_edge_transition_distance,
                        bounds_min=bounds_min,
                        bounds_max=bounds_max,
                        airbox_bounds=airbox_bounds,
                        dist_min=edge_thickness,
                        mode="side",
                        context=f"{geometry.geometry_name}.mesh.edge_transition_distance",
                    )
                edge_dist_min = edge_thickness if edge_transition_distance is not None else 0.0
                edge_dist_max = (
                    edge_thickness + edge_transition_distance
                    if edge_transition_distance is not None
                    else edge_thickness
                )
                edge_params = {
                    "GeometryName": geometry.geometry_name,
                    "Selector": {"mode": "all_boundary_curves"},
                    "SizeMin": float(refinement["edge_hmax"]),
                    "SizeMax": float(default_hmax),
                    "DistMin": float(edge_dist_min),
                    "DistMax": float(edge_dist_max),
                    "Sampling": 40,
                    "Grading": "geometric",
                    "Source": (
                        "airbox_boundary"
                        if _is_airbox_boundary_transition(raw_edge_transition_distance)
                        else "per_geometry.edge_maximum_element_size"
                    ),
                }
                if transition_growth is not None and transition_growth > 1.0:
                    edge_params["GrowthRate"] = float(transition_growth)
                fields.append(
                    {
                        "kind": "EdgeDistanceThreshold",
                        "params": edge_params,
                    }
                )
            if "corner_hmax" in refinement and "corner_extent" in refinement:
                corner_extent = float(refinement["corner_extent"])
                raw_corner_transition_distance = (
                    entry.get("corner_transition_distance")
                    if entry is not None
                    else None
                )
                corner_transition_distance = (
                    _coerce_positive_float(raw_corner_transition_distance)
                )
                if corner_transition_distance is None:
                    corner_transition_distance = _resolve_airbox_boundary_transition_span(
                        raw_corner_transition_distance,
                        bounds_min=bounds_min,
                        bounds_max=bounds_max,
                        airbox_bounds=airbox_bounds,
                        dist_min=corner_extent,
                        mode="corner",
                        context=f"{geometry.geometry_name}.mesh.corner_transition_distance",
                    )
                corner_dist_min = (
                    corner_extent if corner_transition_distance is not None else 0.0
                )
                corner_dist_max = (
                    corner_extent + corner_transition_distance
                    if corner_transition_distance is not None
                    else corner_extent
                )
                corner_params = {
                    "GeometryName": geometry.geometry_name,
                    "Selector": {"mode": "all_boundary_curve_endpoints"},
                    "SizeMin": float(refinement["corner_hmax"]),
                    "SizeMax": float(default_hmax),
                    "DistMin": float(corner_dist_min),
                    "DistMax": float(corner_dist_max),
                    "Sampling": 20,
                    "Grading": "geometric",
                    "Source": (
                        "airbox_boundary"
                        if _is_airbox_boundary_transition(raw_corner_transition_distance)
                        else "per_geometry.corner_maximum_element_size"
                    ),
                }
                if transition_growth is not None and transition_growth > 1.0:
                    corner_params["GrowthRate"] = float(transition_growth)
                fields.append(
                    {
                        "kind": "CornerDistanceThreshold",
                        "params": corner_params,
                    }
                )
            continue
        size_by_axis = [float(component) for component in rectangular_size]
        in_plane_axes = sorted(range(3), key=lambda axis: size_by_axis[axis], reverse=True)[:2]
        axis_a, axis_b = in_plane_axes
        use_rectangular_distance_fields = _unwrap_translated_box_geometry(geometry) is None
        air_side_fields: list[dict[str, object]] = []
        raw_bulk_hmax = (
            _first_defined(entry, "bulk_hmax", "hmax")
            if entry is not None
            else None
        )
        bulk_hmax = _coerce_positive_float(raw_bulk_hmax)
        if bulk_hmax is None:
            bulk_hmax = default_hmax
        transition_growth = (
            _coerce_positive_float(entry.get("transition_growth"))
            if entry is not None
            else None
        )

        def add_component_sub_box(
            size_value: float | None,
            min_a: float,
            max_a: float,
            min_b: float,
            max_b: float,
        ) -> None:
            if use_rectangular_distance_fields:
                return
            if size_value is None or size_value >= default_hmax:
                return
            local_min = [float(value) for value in bounds_min]
            local_max = [float(value) for value in bounds_max]
            local_min[axis_a] = min_a
            local_max[axis_a] = max_a
            local_min[axis_b] = min_b
            local_max[axis_b] = max_b
            fields.append(
                {
                    "kind": "ComponentRestrictedBox",
                    "params": {
                        "GeometryName": geometry.geometry_name,
                        "VIn": float(size_value),
                        "VOut": float(_NO_OP_FIELD_SIZE),
                        "XMin": float(local_min[0]),
                        "XMax": float(local_max[0]),
                        "YMin": float(local_min[1]),
                        "YMax": float(local_max[1]),
                        "ZMin": float(local_min[2]),
                        "ZMax": float(local_max[2]),
                    },
                }
            )

        if "edge_hmax" in refinement and "edge_thickness" in refinement:
            edge_hmax = float(refinement["edge_hmax"])
            edge_thickness = float(refinement["edge_thickness"])
            add_component_sub_box(
                edge_hmax,
                float(bounds_min[axis_a]),
                float(bounds_min[axis_a]) + edge_thickness,
                float(bounds_min[axis_b]),
                float(bounds_max[axis_b]),
            )
            add_component_sub_box(
                edge_hmax,
                float(bounds_max[axis_a]) - edge_thickness,
                float(bounds_max[axis_a]),
                float(bounds_min[axis_b]),
                float(bounds_max[axis_b]),
            )
            add_component_sub_box(
                edge_hmax,
                float(bounds_min[axis_a]),
                float(bounds_max[axis_a]),
                float(bounds_min[axis_b]),
                float(bounds_min[axis_b]) + edge_thickness,
            )
            add_component_sub_box(
                edge_hmax,
                float(bounds_min[axis_a]),
                float(bounds_max[axis_a]),
                float(bounds_max[axis_b]) - edge_thickness,
                float(bounds_max[axis_b]),
            )
            if edge_hmax < default_hmax:
                if use_rectangular_distance_fields:
                    if edge_hmax < bulk_hmax:
                        fields.append(
                            {
                                "kind": "ComponentRestrictedRectangularPerimeter",
                                "params": {
                                    "GeometryName": geometry.geometry_name,
                                    "VIn": edge_hmax,
                                    "VOut": float(_NO_OP_FIELD_SIZE),
                                    "Extent": edge_thickness,
                                    "Mode": "edge",
                                    "AxisA": int(axis_a),
                                    "AxisB": int(axis_b),
                                    "XMin": float(bounds_min[0]),
                                    "XMax": float(bounds_max[0]),
                                    "YMin": float(bounds_min[1]),
                                    "YMax": float(bounds_max[1]),
                                    "ZMin": float(bounds_min[2]),
                                    "ZMax": float(bounds_max[2]),
                                },
                            }
                        )
                raw_edge_transition_distance = (
                    entry.get("edge_transition_distance")
                    if entry is not None
                    else None
                )
                edge_transition_distance = (
                    _coerce_positive_float(raw_edge_transition_distance)
                )
                if edge_transition_distance is None:
                    edge_transition_distance = _resolve_airbox_boundary_transition_span(
                        raw_edge_transition_distance,
                        bounds_min=bounds_min,
                        bounds_max=bounds_max,
                        airbox_bounds=airbox_bounds,
                        dist_min=edge_thickness,
                        mode="side",
                        context=f"{geometry.geometry_name}.mesh.edge_transition_distance",
                    )
                edge_dist_min = edge_thickness if edge_transition_distance is not None else 0.0
                edge_dist_max = (
                    edge_thickness + edge_transition_distance
                    if edge_transition_distance is not None
                    else edge_thickness
                )
                edge_params = {
                    "GeometryName": geometry.geometry_name,
                    "Selector": {"mode": "all_boundary_curves"},
                    "SizeMin": edge_hmax,
                    "SizeMax": float(default_hmax),
                    "DistMin": float(edge_dist_min),
                    "DistMax": float(edge_dist_max),
                    "Sampling": 40,
                    "Grading": "geometric",
                    "Source": (
                        "airbox_boundary"
                        if _is_airbox_boundary_transition(raw_edge_transition_distance)
                        else "per_geometry.edge_maximum_element_size.air_side"
                    ),
                }
                if transition_growth is not None and transition_growth > 1.0:
                    edge_params["GrowthRate"] = float(transition_growth)
                air_side_fields.append(
                    {
                        "kind": "EdgeDistanceThreshold",
                        "params": edge_params,
                    }
                )

        if "corner_hmax" in refinement and "corner_extent" in refinement:
            corner_hmax = float(refinement["corner_hmax"])
            corner_extent = float(refinement["corner_extent"])
            add_component_sub_box(
                corner_hmax,
                float(bounds_min[axis_a]),
                float(bounds_min[axis_a]) + corner_extent,
                float(bounds_min[axis_b]),
                float(bounds_min[axis_b]) + corner_extent,
            )
            add_component_sub_box(
                corner_hmax,
                float(bounds_min[axis_a]),
                float(bounds_min[axis_a]) + corner_extent,
                float(bounds_max[axis_b]) - corner_extent,
                float(bounds_max[axis_b]),
            )
            add_component_sub_box(
                corner_hmax,
                float(bounds_max[axis_a]) - corner_extent,
                float(bounds_max[axis_a]),
                float(bounds_min[axis_b]),
                float(bounds_min[axis_b]) + corner_extent,
            )
            add_component_sub_box(
                corner_hmax,
                float(bounds_max[axis_a]) - corner_extent,
                float(bounds_max[axis_a]),
                float(bounds_max[axis_b]) - corner_extent,
                float(bounds_max[axis_b]),
            )
            if corner_hmax < default_hmax:
                if use_rectangular_distance_fields:
                    if corner_hmax < bulk_hmax:
                        fields.append(
                            {
                                "kind": "ComponentRestrictedRectangularPerimeter",
                                "params": {
                                    "GeometryName": geometry.geometry_name,
                                    "VIn": corner_hmax,
                                    "VOut": float(_NO_OP_FIELD_SIZE),
                                    "Extent": corner_extent,
                                    "Mode": "corner",
                                    "AxisA": int(axis_a),
                                    "AxisB": int(axis_b),
                                    "XMin": float(bounds_min[0]),
                                    "XMax": float(bounds_max[0]),
                                    "YMin": float(bounds_min[1]),
                                    "YMax": float(bounds_max[1]),
                                    "ZMin": float(bounds_min[2]),
                                    "ZMax": float(bounds_max[2]),
                                },
                            }
                        )
                raw_corner_transition_distance = (
                    entry.get("corner_transition_distance")
                    if entry is not None
                    else None
                )
                corner_transition_distance = (
                    _coerce_positive_float(raw_corner_transition_distance)
                )
                if corner_transition_distance is None:
                    corner_transition_distance = _resolve_airbox_boundary_transition_span(
                        raw_corner_transition_distance,
                        bounds_min=bounds_min,
                        bounds_max=bounds_max,
                        airbox_bounds=airbox_bounds,
                        dist_min=corner_extent,
                        mode="corner",
                        context=f"{geometry.geometry_name}.mesh.corner_transition_distance",
                    )
                corner_dist_min = (
                    corner_extent if corner_transition_distance is not None else 0.0
                )
                corner_dist_max = (
                    corner_extent + corner_transition_distance
                    if corner_transition_distance is not None
                    else corner_extent
                )
                corner_params = {
                    "GeometryName": geometry.geometry_name,
                    "Selector": {"mode": "all_boundary_curve_endpoints"},
                    "SizeMin": corner_hmax,
                    "SizeMax": float(default_hmax),
                    "DistMin": float(corner_dist_min),
                    "DistMax": float(corner_dist_max),
                    "Sampling": 20,
                    "Grading": "geometric",
                    "Source": (
                        "airbox_boundary"
                        if _is_airbox_boundary_transition(raw_corner_transition_distance)
                        else "per_geometry.corner_maximum_element_size.air_side"
                    ),
                }
                if transition_growth is not None and transition_growth > 1.0:
                    corner_params["GrowthRate"] = float(transition_growth)
                air_side_fields.append(
                    {
                        "kind": "CornerDistanceThreshold",
                        "params": corner_params,
                    }
                )
        fields.extend(air_side_fields)
    return fields


# ===================================================================
# Legacy Box-only fields (pre-Commit 2 path)
# ===================================================================

def _entry_hmax(entry: Mapping[str, object] | None) -> float | None:
    if not isinstance(entry, Mapping):
        return None
    for key in ("hmax", "maximum_element_size", "bulk_hmax"):
        value = _coerce_positive_float(entry.get(key))
        if value is not None:
            return value
    return None


def _legacy_box_size_fields(
    geometries: list[Geometry],
    *,
    default_hmax: float,
    per_geometry: object,
    bounds_by_name: dict[str, tuple] | None = None,
) -> list[dict[str, object]]:
    """Build Box-only per-object fields (legacy path, no alias expansion)."""
    if not isinstance(per_geometry, list):
        return []

    override_by_name: dict[str, Mapping[str, object]] = {}
    for entry in per_geometry:
        if not isinstance(entry, Mapping):
            continue
        raw_name = entry.get("geometry") or entry.get("geometry_name")
        if not isinstance(raw_name, str) or not raw_name.strip():
            continue
        override_by_name[raw_name.strip()] = entry

    fields: list[dict[str, object]] = []
    for geometry in geometries:
        if bounds_by_name is not None:
            bounds_pair = bounds_by_name.get(geometry.geometry_name)
            if bounds_pair is None:
                continue
            bounds_min, bounds_max = bounds_pair
        else:
            bounds_min, bounds_max = geometry_bounds(geometry, source_root=None)
        if bounds_min is None or bounds_max is None:
            continue
        entry = override_by_name.get(geometry.geometry_name)
        target_hmax = _entry_hmax(entry)
        if target_hmax is None:
            target_hmax = default_hmax
        if target_hmax >= default_hmax:
            continue
        fields.append(
            {
                "kind": "Box",
                "params": {
                    "VIn": float(target_hmax),
                    "VOut": float(default_hmax),
                    "XMin": float(bounds_min[0]),
                    "XMax": float(bounds_max[0]),
                    "YMin": float(bounds_min[1]),
                    "YMax": float(bounds_max[1]),
                    "ZMin": float(bounds_min[2]),
                    "ZMax": float(bounds_max[2]),
                },
            }
        )
    return fields


# ===================================================================
# Layer 1: object bulk fields
# ===================================================================

def _build_object_bulk_fields(
    geometries: list[Geometry],
    *,
    default_hmax: float,
    override_by_name: dict[str, Mapping[str, object]],
    bounds_by_name: dict[str, tuple] | None = None,
    component_aware: bool = False,
    base_body_hmax: float | None = None,
) -> list[dict[str, object]]:
    """Build per-object bulk refinement fields."""
    fields: list[dict[str, object]] = []
    reference_body_hmax = (
        float(base_body_hmax)
        if base_body_hmax is not None and base_body_hmax > 0.0
        else float(default_hmax)
    )
    for geometry in geometries:
        entry = override_by_name.get(geometry.geometry_name)
        explicit_bulk_hmax = _coerce_positive_float(
            _first_defined(entry, "bulk_hmax", "hmax", "maximum_element_size") if entry else None
        )
        raw_preset = entry.get("size_preset") if entry else None
        preset_scale = (
            mesh_size_preset_scale(str(raw_preset))
            if isinstance(raw_preset, str) and raw_preset.strip()
            else 1.0
        )
        raw_factor = _coerce_positive_float(entry.get("size_factor") if entry else None)
        size_factor = float(raw_factor) if raw_factor is not None else 1.0
        scaled_by_preset_or_factor = (
            entry is not None
            and (
                (isinstance(raw_preset, str) and raw_preset.strip() != "")
                or (raw_factor is not None and not math.isclose(size_factor, 1.0))
            )
        )
        if explicit_bulk_hmax is not None:
            bulk_hmax = explicit_bulk_hmax * size_factor
            source = "per_geometry_hmax"
        elif scaled_by_preset_or_factor:
            bulk_hmax = reference_body_hmax * preset_scale * size_factor
            source = "per_geometry_size_preset"
        else:
            bulk_hmax = default_hmax
            source = "default"

        if bulk_hmax >= default_hmax and not scaled_by_preset_or_factor:
            continue

        effective_bulk_hmax = min(float(bulk_hmax), float(default_hmax)) if not scaled_by_preset_or_factor else float(bulk_hmax)
        if component_aware:
            fields.append(
                {
                    "kind": "ComponentVolumeConstant",
                    "params": {
                        "GeometryName": geometry.geometry_name,
                        "VIn": effective_bulk_hmax,
                        "VOut": float(_NO_OP_FIELD_SIZE),
                        "Source": source,
                    },
                }
            )
            continue

        if bounds_by_name is not None:
            bounds_pair = bounds_by_name.get(geometry.geometry_name)
            if bounds_pair is None:
                continue
            bounds_min, bounds_max = bounds_pair
        else:
            bounds_min, bounds_max = geometry_bounds(geometry, source_root=None)
        if bounds_min is None or bounds_max is None:
            continue

        fields.append(
            {
                "kind": "Box",
                "params": {
                    "VIn": effective_bulk_hmax,
                    "VOut": float(_NO_OP_FIELD_SIZE),
                    "XMin": float(bounds_min[0]),
                    "XMax": float(bounds_max[0]),
                    "YMin": float(bounds_min[1]),
                    "YMax": float(bounds_max[1]),
                    "ZMin": float(bounds_min[2]),
                    "ZMax": float(bounds_max[2]),
                    "Source": source,
                },
            }
        )
    return fields


# ===================================================================
# Layer 2: interface refinement fields
# ===================================================================

def _build_interface_fields(
    geometries: list[Geometry],
    *,
    default_hmax: float,
    override_by_name: dict[str, Mapping[str, object]],
    bounds_by_name: dict[str, tuple] | None = None,
    component_aware: bool = False,
) -> list[dict[str, object]]:
    """Build interface refinement fields around each object."""
    fields: list[dict[str, object]] = []
    for geometry in geometries:
        entry = override_by_name.get(geometry.geometry_name)
        bulk_hmax = _coerce_positive_float(
            _first_defined(entry, "bulk_hmax", "hmax") if entry else None
        )
        if bulk_hmax is None:
            bulk_hmax = default_hmax
        interface_hmax = _coerce_positive_float(
            entry.get("interface_hmax") if entry else None  # type: ignore[union-attr]
        )
        interface_thickness = _coerce_positive_float(
            entry.get("interface_thickness") if entry else None  # type: ignore[union-attr]
        )

        if interface_hmax is None:
            # Only generate interface refinement when the user explicitly
            # requests it.  The auto-computed 0.6×bulk default created
            # elements *finer* than the body interior at the boundary,
            # throttling SmoothRatio growth and inflating airbox element
            # count.  The transition field already grades from bulk_hmax
            # outward, so the interface layer is redundant by default.
            continue
        if interface_thickness is None:
            # Default thickness = 2× the interface element size
            interface_thickness = interface_hmax * 2.0

        if interface_hmax >= default_hmax:
            continue
        interface_ramp = max(interface_hmax, interface_thickness * 0.05, 1.0e-18)

        if component_aware:
            if _uses_analytic_box_air_shell(geometry):
                if bounds_by_name is not None:
                    bounds_pair = bounds_by_name.get(geometry.geometry_name)
                    if bounds_pair is None:
                        continue
                    bounds_min, bounds_max = bounds_pair
                else:
                    bounds_min, bounds_max = geometry_bounds(geometry, source_root=None)
                if bounds_min is None or bounds_max is None:
                    continue
                fields.append(
                    {
                        "kind": "AxisAlignedBoxDistanceThreshold",
                        "params": {
                            "BoundsMin": [float(value) for value in bounds_min],
                            "BoundsMax": [float(value) for value in bounds_max],
                            "SizeMin": float(interface_hmax),
                            "SizeMax": float(_NO_OP_FIELD_SIZE),
                            "DistMin": float(interface_thickness),
                            "DistMax": float(interface_thickness + interface_ramp),
                            "Source": "interface_hmax",
                        },
                    }
                )
                continue
            fields.append(
                {
                    "kind": "InterfaceShellThreshold",
                    "params": {
                        "GeometryName": geometry.geometry_name,
                        "SizeMin": float(interface_hmax),
                        "SizeMax": float(_NO_OP_FIELD_SIZE),
                        "DistMin": float(interface_thickness),
                        "DistMax": float(interface_thickness + interface_ramp),
                        "Sampling": 20,
                    },
                }
            )
            continue

        if bounds_by_name is not None:
            bounds_pair = bounds_by_name.get(geometry.geometry_name)
            if bounds_pair is None:
                continue
            bounds_min, bounds_max = bounds_pair
        else:
            bounds_min, bounds_max = geometry_bounds(geometry, source_root=None)
        if bounds_min is None or bounds_max is None:
            continue

        fields.append(
            {
                "kind": "BoundsSurfaceThreshold",
                "params": {
                    "BoundsMin": list(bounds_min),
                    "BoundsMax": list(bounds_max),
                    "SizeMin": float(interface_hmax),
                    "SizeMax": float(_NO_OP_FIELD_SIZE),
                    "DistMin": float(interface_thickness),
                    "DistMax": float(interface_thickness + interface_ramp),
                    "Sampling": 20,
                    "MatchPadding": float(interface_hmax * 0.5),
                },
            }
        )
    return fields


# ===================================================================
# Layer 3: transition zone fields
# ===================================================================

def _build_transition_fields(
    geometries: list[Geometry],
    *,
    default_hmax: float,
    override_by_name: dict[str, Mapping[str, object]],
    bounds_by_name: dict[str, tuple] | None = None,
    airbox_bounds: tuple[Sequence[float], Sequence[float]] | None = None,
    component_aware: bool = False,
) -> list[dict[str, object]]:
    """Build transition zone fields from fine object region to coarse airbox."""
    fields: list[dict[str, object]] = []
    for geometry in geometries:
        entry = override_by_name.get(geometry.geometry_name)
        bulk_hmax = _coerce_positive_float(
            _first_defined(entry, "bulk_hmax", "hmax") if entry else None
        )
        if bulk_hmax is None:
            bulk_hmax = default_hmax
        raw_transition_distance = entry.get("transition_distance") if entry else None  # type: ignore[union-attr]
        if raw_transition_distance == 0 or raw_transition_distance == 0.0:
            continue
        if isinstance(raw_transition_distance, str) and raw_transition_distance.strip().lower() in {"0", "off", "none", "false"}:
            continue
        transition_distance_requested = _coerce_positive_float(
            raw_transition_distance
        )
        transition_distance = transition_distance_requested
        transition_growth = _coerce_positive_float(
            entry.get("transition_growth") if entry else None  # type: ignore[union-attr]
        )
        interface_hmax = _coerce_positive_float(
            entry.get("interface_hmax") if entry else None  # type: ignore[union-attr]
        )
        interface_thickness = _coerce_positive_float(
            entry.get("interface_thickness") if entry else None  # type: ignore[union-attr]
        ) or 0.0
        transition_size_min = interface_hmax if interface_hmax is not None else bulk_hmax
        transition_dist_min = interface_thickness if interface_hmax is not None else 0.0

        if bounds_by_name is not None:
            bounds_pair = bounds_by_name.get(geometry.geometry_name)
            if bounds_pair is None:
                continue
            bounds_min, bounds_max = bounds_pair
        else:
            bounds_min, bounds_max = geometry_bounds(geometry, source_root=None)
        if bounds_min is None or bounds_max is None:
            continue

        if transition_distance is None:
            transition_distance = _resolve_airbox_boundary_transition_span(
                raw_transition_distance,
                bounds_min=bounds_min,
                bounds_max=bounds_max,
                airbox_bounds=airbox_bounds,
                dist_min=transition_dist_min,
                mode="side",
                context=f"{geometry.geometry_name}.mesh.transition_distance",
            )

        if transition_distance is None:
            continue

        if transition_size_min >= default_hmax:
            continue

        # SizeMax = default_hmax (the airbox target) so the transition
        # field grades from the near-interface target to default_hmax.
        # DistMin preserves the requested fine shell before the ramp starts.
        transition_size_max = default_hmax
        transition_dist_max = transition_dist_min + transition_distance
        transition_source = (
            "airbox_boundary"
            if _is_airbox_boundary_transition(raw_transition_distance)
            else "transition_distance" if transition_distance_requested is not None else "auto"
        )

        if component_aware:
            if _uses_analytic_box_air_shell(geometry):
                params = {
                    "BoundsMin": [float(value) for value in bounds_min],
                    "BoundsMax": [float(value) for value in bounds_max],
                    "SizeMin": float(transition_size_min),
                    "SizeMax": float(transition_size_max),
                    "DistMin": float(transition_dist_min),
                    "DistMax": float(transition_dist_max),
                    "Grading": "geometric",
                    "Source": transition_source,
                }
                if transition_growth is not None and transition_growth > 1.0:
                    params["GrowthRate"] = float(transition_growth)
                if transition_source == "airbox_boundary" and airbox_bounds is not None:
                    airbox_min, airbox_max = airbox_bounds
                    params["AirboxBoundsMin"] = [float(value) for value in airbox_min]
                    params["AirboxBoundsMax"] = [float(value) for value in airbox_max]
                fields.append(
                    {
                        "kind": "AxisAlignedBoxDistanceThreshold",
                        "params": params,
                    }
                )
                continue
            params = {
                "GeometryName": geometry.geometry_name,
                "SizeMin": float(transition_size_min),
                "SizeMax": float(transition_size_max),
                "DistMin": float(transition_dist_min),
                "DistMax": float(transition_dist_max),
                "Sampling": 20,
                "Grading": "geometric",
                "Source": transition_source,
            }
            if transition_growth is not None and transition_growth > 1.0:
                params["GrowthRate"] = float(transition_growth)
            fields.append(
                {
                    "kind": "TransitionShellThreshold",
                    "params": params,
                }
            )
            continue

        params = {
            "BoundsMin": list(bounds_min),
            "BoundsMax": list(bounds_max),
            "SizeMin": float(transition_size_min),
            "SizeMax": float(transition_size_max),
            "DistMin": float(transition_dist_min),
            "DistMax": float(transition_dist_max),
            "Sampling": 20,
            "MatchPadding": float(bulk_hmax),
            "Source": transition_source,
        }
        if transition_growth is not None and transition_growth > 1.0:
            params["GrowthRate"] = float(transition_growth)
        fields.append(
            {
                "kind": "BoundsSurfaceThreshold",
                "params": params,
            }
        )
    return fields


# ===================================================================
# Layer 4: manual hotspot fields
# ===================================================================

def _build_manual_hotspot_fields(
    per_geometry: object,
    *,
    object_name_aliases: Mapping[str, str] | None = None,
    owner_names: Sequence[str] | None = None,
) -> list[dict[str, object]]:
    """Extract manually declared size fields from per_geometry entries."""
    if not isinstance(per_geometry, list):
        return []
    fields: list[dict[str, object]] = []
    for entry in per_geometry:
        if not isinstance(entry, Mapping):
            continue
        extra = entry.get("size_fields")
        if not isinstance(extra, list):
            continue
        for sf in extra:
            if isinstance(sf, dict) and "kind" in sf:
                if sf.get("kind") == "ObjectCoreRelaxation":
                    fields.extend(
                        _expand_object_core_relaxation(
                            entry,
                            sf,
                            object_name_aliases=object_name_aliases,
                            owner_names=owner_names,
                        )
                    )
                else:
                    fields.append(sf)
    return fields


def _expand_object_core_relaxation(
    entry: Mapping[str, object],
    field: Mapping[str, object],
    *,
    object_name_aliases: Mapping[str, str] | None = None,
    owner_names: Sequence[str] | None = None,
) -> list[dict[str, object]]:
    params = field.get("params")
    if not isinstance(params, Mapping):
        params = field
    entry_owner = (
        entry.get("geometry")
        or entry.get("geometry_name")
        or entry.get("object_id")
    )
    raw_name = (
        params.get("GeometryName")
        or params.get("object_id")
        or params.get("target")
    )
    geometry_name = raw_name if isinstance(raw_name, str) and raw_name.strip() else entry_owner
    if isinstance(geometry_name, str):
        stripped = geometry_name.strip()
        if object_name_aliases and stripped in object_name_aliases:
            geometry_name = object_name_aliases[stripped]
        elif (
            isinstance(entry_owner, str)
            and entry_owner.strip()
            and (
                (owner_names and stripped not in owner_names and entry_owner in owner_names)
                or stripped == str(entry.get("object_name") or "").strip()
                or stripped == str(entry.get("name") or "").strip()
            )
        ):
            geometry_name = entry_owner.strip()
        else:
            geometry_name = stripped
    if not isinstance(geometry_name, str) or not geometry_name.strip():
        return []
    core_hmax = _coerce_positive_float(
        _first_defined(
            params,
            "core_maximum_element_size",
            "core_hmax",
            "CoreHmax",
        )
    )
    surface_hmax = _coerce_positive_float(
        _first_defined(
            params,
            "surface_maximum_element_size",
            "surface_hmax",
            "SurfaceHmax",
        )
    )
    surface_distance = _coerce_positive_float(
        _first_defined(params, "surface_distance", "SurfaceDistance")
    )
    if core_hmax is None or surface_hmax is None or surface_distance is None:
        return []
    edge_hmax = _coerce_positive_float(
        _first_defined(
            params,
            "edge_maximum_element_size",
            "edge_hmax",
            "EdgeHmax",
        )
    )
    if edge_hmax is None:
        edge_hmax = surface_hmax
    edge_distance = _coerce_positive_float(
        _first_defined(params, "edge_distance", "edge_thickness")
    )
    if edge_distance is None:
        edge_distance = surface_distance

    surface_sampling_raw = _first_defined(
        params, "sampling_surface", "SamplingSurface", "Sampling"
    )
    surface_sampling = int(
        parse_integer(
            20 if surface_sampling_raw is None else surface_sampling_raw,
            "/mesh_options/size_fields/ObjectCoreRelaxation/sampling_surface",
            minimum=2,
            allow_numeric_string=True,
        )
    )
    edge_sampling_raw = _first_defined(
        params, "sampling_edge", "SamplingEdge", "Sampling"
    )
    edge_sampling = int(
        parse_integer(
            40 if edge_sampling_raw is None else edge_sampling_raw,
            "/mesh_options/size_fields/ObjectCoreRelaxation/sampling_edge",
            minimum=2,
            allow_numeric_string=True,
        )
    )
    return [
        {
            "kind": "ComponentVolumeConstant",
            "params": {
                "GeometryName": geometry_name,
                "VIn": float(core_hmax),
                "VOut": float(_NO_OP_FIELD_SIZE),
                "Source": "ObjectCoreRelaxation",
            },
        },
        {
            "kind": "SurfaceDistanceThreshold",
            "params": {
                "GeometryName": geometry_name,
                "SizeMin": float(surface_hmax),
                "SizeMax": float(core_hmax),
                "DistMin": 0.0,
                "DistMax": float(surface_distance),
                "Sampling": max(2, surface_sampling),
                "Source": "ObjectCoreRelaxation",
            },
        },
        {
            "kind": "EdgeDistanceThreshold",
            "params": {
                "GeometryName": geometry_name,
                "SizeMin": float(edge_hmax),
                "SizeMax": float(core_hmax),
                "DistMin": 0.0,
                "DistMax": float(edge_distance),
                "Sampling": max(2, edge_sampling),
                "Source": "ObjectCoreRelaxation",
            },
        },
    ]


# ===================================================================
# Full field stack
# ===================================================================

def _build_field_stack(
    geometries: list[Geometry],
    *,
    default_hmax: float,
    per_geometry: object,
    owner_geometry_names: Sequence[str] | None = None,
    per_object_recipes: dict[str, PerObjectMeshRecipe] | None = None,
    bounds_by_name: dict[str, tuple] | None = None,
    airbox_bounds: tuple[Sequence[float], Sequence[float]] | None = None,
    component_aware: bool = False,
    object_regions: list[dict] | None = None,
    base_body_hmax: float | None = None,
    object_name_aliases: Mapping[str, str] | None = None,
) -> list[dict[str, object]]:
    """Full field stack: bulk + interface + transition + manual hotspots.

    This is the Commit 2 replacement for ``_shared_domain_local_size_fields``.
    Falls back to Box-only bulk fields when no interface/transition params are
    specified, keeping backward compatibility.
    """
    owner_names, alias_candidates, current_geometries = _geometry_owner_alias_index(
        geometries,
        owner_geometry_names,
    )
    recipes_by_owner = _canonicalize_geometry_owner_mapping(
        per_object_recipes,
        owner_names=owner_names,
        alias_candidates=alias_candidates,
        owner_label="per-object recipe",
    )
    recipe_hmax_owners: set[str] = set()
    for owner_name, recipe in recipes_by_owner.items():
        if owner_name not in current_geometries or not isinstance(
            recipe, PerObjectMeshRecipe
        ):
            continue
        recipe_hmax = (
            recipe.maximum_element_size
            if recipe.maximum_element_size is not None
            else recipe.hmax
        )
        if _coerce_positive_float(recipe_hmax) is not None:
            recipe_hmax_owners.add(owner_name)

    override_by_name: dict[str, Mapping[str, object]] = {}
    scoped_per_geometry: list[object] = []
    entries = per_geometry if isinstance(per_geometry, list) else []
    for entry in entries:
        if not isinstance(entry, Mapping):
            continue
        owner = entry.get("geometry") or entry.get("geometry_name")
        if not isinstance(owner, str) or not owner.strip():
            scoped_per_geometry.append(entry)
            continue
        has_policy = any(
            key in _MESH_GEOMETRY_POLICY_KEYS
            and value is not None
            and not (key == "size_fields" and value == [])
            for key, value in entry.items()
        )
        try:
            resolved_owner = _resolve_geometry_owner_name(
                owner,
                owner_names=owner_names,
                alias_candidates=alias_candidates,
            )
        except ValueError:
            if has_policy:
                raise
            continue
        if resolved_owner is None:
            if has_policy:
                raise ValueError(
                    "mesh_size_field_owner_binding_missing: "
                    f"per_geometry owner='{owner}' has no matching mesh geometry"
                )
            continue
        if resolved_owner not in current_geometries:
            continue
        # Match _parse_per_geometry_overrides' first-entry-wins behavior for
        # duplicate policies that resolve to the same canonical owner.
        override_by_name.setdefault(resolved_owner, entry)
        scoped_entry = dict(entry)
        scoped_entry["geometry"] = current_geometries[resolved_owner].geometry_name
        scoped_per_geometry.append(scoped_entry)

    override_by_geometry_name = {
        geometry.geometry_name: override_by_name[owner_name]
        for owner_name, geometry in current_geometries.items()
        if owner_name in override_by_name and owner_name not in recipe_hmax_owners
    }

    # Layer 1: Object bulk (Box fields)
    fields = _build_object_bulk_fields(
        geometries,
        default_hmax=default_hmax,
        override_by_name=override_by_geometry_name,
        bounds_by_name=bounds_by_name,
        component_aware=component_aware,
        base_body_hmax=base_body_hmax,
    )

    # Layer 2: Interface refinement (BoundsSurfaceThreshold)
    interface_fields = _build_interface_fields(
        geometries,
        default_hmax=default_hmax,
        override_by_name=override_by_geometry_name,
        bounds_by_name=bounds_by_name,
        component_aware=component_aware,
    )
    if interface_fields:
        fields.extend(interface_fields)

    # Layer 3: Transition zone (BoundsSurfaceThreshold with wider distance)
    transition_fields = _build_transition_fields(
        geometries,
        default_hmax=default_hmax,
        override_by_name=override_by_geometry_name,
        bounds_by_name=bounds_by_name,
        airbox_bounds=airbox_bounds,
        component_aware=component_aware,
    )
    if transition_fields:
        fields.extend(transition_fields)

    perimeter_fields = _build_perimeter_refinement_fields(
        geometries,
        default_hmax=default_hmax,
        override_by_name=override_by_geometry_name,
        bounds_by_name=bounds_by_name,
        airbox_bounds=airbox_bounds,
        component_aware=component_aware,
    )
    if perimeter_fields:
        fields.extend(perimeter_fields)

    # Layer 4: Manual hotspot fields
    hotspot_fields = _build_manual_hotspot_fields(
        scoped_per_geometry,
        object_name_aliases=object_name_aliases,
        owner_names=owner_names,
    )
    if hotspot_fields:
        fields.extend(hotspot_fields)

    # Layer 5: Region-owned mesh policies
    region_fields = []
    if object_regions:
        from fullmag.model.domain_frame import geometry_bounds
        for region_index, region in enumerate(object_regions):
            if not region.get("enabled", True):
                continue
            owner = region.get("owner_geometry_name") or region.get("owner_object")
            resolved_owner = _resolve_geometry_owner_name(
                owner,
                owner_names=owner_names,
                alias_candidates=alias_candidates,
            )
            geometry = current_geometries.get(resolved_owner)

            mesh_policy = region.get("mesh_policy")
            if not isinstance(mesh_policy, Mapping):
                continue
            region_id = str(
                region.get("region_id") or region.get("name") or f"{owner}:{region_index}"
            )
            r_order = _validate_region_mesh_policy_order(region_id, mesh_policy)
            if mesh_policy.get("maximum_element_size") is None:
                continue

            if geometry is None:
                emit_progress(
                    f"Gmsh: warning - owner geometry '{owner}' for region '{region.get('name')}' not found "
                    "in mesh geometries; skipping region mesh policy"
                )
                continue

            r_hmax = float(mesh_policy["maximum_element_size"])
            r_hmin = mesh_policy.get("minimum_element_size")
            if r_hmin is not None:
                r_hmin = float(r_hmin)
            r_trans = mesh_policy.get("transition_distance")
            if r_trans is not None:
                r_trans = float(r_trans)

            shape = region.get("shape", {})
            kind = shape.get("kind")
            if not kind:
                continue

            if kind not in ("box", "cylinder", "sphere"):
                emit_progress(
                    f"Gmsh: warning - region '{region.get('name')}' has unsupported shape kind '{kind}'; "
                    "skipping region mesh policy"
                )
                continue

            bounds = geometry_bounds(geometry, source_root=None)
            if bounds is None or bounds[0] is None or bounds[1] is None:
                continue
            g_min, g_max = bounds
            owner_center = [0.5 * (g_min[i] + g_max[i]) for i in range(3)]

            frame = region.get("frame", "object")
            raw_center = shape.get("center", [0.0, 0.0, 0.0])
            if frame == "object":
                region_center = [float(raw_center[i]) + owner_center[i] for i in range(3)]
            else:
                region_center = [float(raw_center[i]) for i in range(3)]

            owner_override = (
                override_by_name.get(resolved_owner, {})
                if override_by_name and resolved_owner is not None
                else {}
            )
            recipe = recipes_by_owner.get(resolved_owner)
            recipe_hmax = None
            if isinstance(recipe, PerObjectMeshRecipe):
                recipe_hmax = (
                    recipe.maximum_element_size
                    if recipe.maximum_element_size is not None
                    else recipe.hmax
                )
            parent_hmax = (
                _coerce_positive_float(recipe_hmax)
                or _entry_hmax(owner_override)
                or default_hmax
            )

            common_params = {
                "GeometryName": geometry.geometry_name,
                "RegionId": str(
                    region.get("region_id")
                    or region.get("name")
                    or f"{owner}:{region_index}"
                ),
                "Source": "region_mesh_policy",
            }
            if r_hmin is not None:
                common_params["MinimumElementSize"] = r_hmin
            if r_order is not None:
                common_params["Order"] = r_order

            region_field_count_before = len(region_fields)
            if kind == "box":
                size = shape.get("size", [0.0, 0.0, 0.0])
                if r_trans is not None and r_trans > 0.0:
                    region_fields.append({
                        "kind": "ComponentRestrictedGradedBox",
                        "params": {
                            **common_params,
                            "VIn": r_hmax,
                            "VOut": float(parent_hmax),
                            "TransitionDistance": r_trans,
                            "Size": [float(v) for v in size],
                            "Center": region_center,
                        }
                    })
                else:
                    region_fields.append({
                        "kind": "ComponentRestrictedBox",
                        "params": {
                            **common_params,
                            "VIn": r_hmax,
                            "VOut": float(_NO_OP_FIELD_SIZE),
                            "XMin": float(region_center[0] - 0.5 * float(size[0])),
                            "XMax": float(region_center[0] + 0.5 * float(size[0])),
                            "YMin": float(region_center[1] - 0.5 * float(size[1])),
                            "YMax": float(region_center[1] + 0.5 * float(size[1])),
                            "ZMin": float(region_center[2] - 0.5 * float(size[2])),
                            "ZMax": float(region_center[2] + 0.5 * float(size[2])),
                        }
                    })
            elif kind == "cylinder":
                radius = float(shape.get("radius", 0.0))
                height = float(shape.get("height", 0.0))
                axis = [float(v) for v in shape.get("axis", [0.0, 0.0, 1.0])]
                if r_trans is not None and r_trans > 0.0:
                    region_fields.append({
                        "kind": "ComponentRestrictedGradedCylinder",
                        "params": {
                            **common_params,
                            "VIn": r_hmax,
                            "VOut": float(parent_hmax),
                            "TransitionDistance": r_trans,
                            "Radius": radius,
                            "Height": height,
                            "Center": region_center,
                            "Axis": axis,
                        }
                    })
                else:
                    region_fields.append({
                        "kind": "ComponentRestrictedCylinder",
                        "params": {
                            **common_params,
                            "VIn": r_hmax,
                            "VOut": float(_NO_OP_FIELD_SIZE),
                            "Radius": radius,
                            "XCenter": float(region_center[0]),
                            "YCenter": float(region_center[1]),
                            "ZCenter": float(region_center[2]),
                            "Axis": axis,
                        }
                    })
            elif kind == "sphere":
                radius = float(shape.get("radius", 0.0))
                if r_trans is not None and r_trans > 0.0:
                    region_fields.append({
                        "kind": "ComponentRestrictedGradedSphere",
                        "params": {
                            **common_params,
                            "VIn": r_hmax,
                            "VOut": float(parent_hmax),
                            "TransitionDistance": r_trans,
                            "Radius": radius,
                            "Center": region_center,
                        }
                    })
                else:
                    region_fields.append({
                        "kind": "ComponentRestrictedSphere",
                        "params": {
                            **common_params,
                            "VIn": r_hmax,
                            "VOut": float(_NO_OP_FIELD_SIZE),
                            "Radius": radius,
                            "XCenter": float(region_center[0]),
                            "YCenter": float(region_center[1]),
                            "ZCenter": float(region_center[2]),
                        }
                    })

            if len(region_fields) > region_field_count_before:
                field = region_fields[-1]
                region_label = region.get("name") or region.get("region_id") or "<unnamed>"
                hmin_label = f", hmin={r_hmin:g}" if r_hmin is not None else ""
                transition_label = (
                    f", transition={r_trans:g}" if r_trans is not None else ""
                )
                emit_progress(
                    "Region mesh policy active: "
                    f"region '{region_label}' on '{geometry.geometry_name}' "
                    f"uses {field['kind']} hmax={r_hmax:g}{hmin_label}{transition_label}"
                )

    if region_fields:
        fields.extend(region_fields)

    if fields:
        emit_progress(
            f"Field stack: {len(fields)} fields "
            f"(bulk={len(fields) - len(interface_fields) - len(transition_fields) - len(perimeter_fields) - len(hotspot_fields) - len(region_fields)}, "
            f"interface={len(interface_fields)}, "
            f"transition={len(transition_fields)}, "
            f"perimeter={len(perimeter_fields)}, "
            f"hotspots={len(hotspot_fields)}, "
            f"regions={len(region_fields)})"
        )

    return fields


# ===================================================================
# Per-object recipe → size-field overrides
# ===================================================================

def _resolve_per_object_mesh_options(
    geometries: list[Geometry],
    per_object_recipes: dict[str, PerObjectMeshRecipe],
    assembly_policy: SharedMeshAssemblyPolicy,  # kept for API compat
    *,
    default_hmax: float,
    owner_geometry_names: Sequence[str] | None = None,
    bounds_by_name: dict[str, tuple] | None = None,
    component_aware: bool = False,
) -> list[dict[str, object]]:
    """Build size-field overrides from per-object mesh recipes.

    A plain ``object.mesh(maximum_element_size=...)`` recipe should only clamp
    that object's interior.  It must not inherit the auto transition shell used
    by workflow-authored field stacks, because that refines the neighboring
    airbox and can turn thin-film shared-domain meshes into million-element
    meshes.
    """
    canonical_policy = SharedMeshAssemblyPolicy()
    if not isinstance(assembly_policy, SharedMeshAssemblyPolicy):
        raise TypeError(
            "assembly_policy must be a SharedMeshAssemblyPolicy"
        )
    if assembly_policy != canonical_policy:
        raise ValueError(
            "shared_mesh_assembly_policy_unsupported: non-default assembly "
            "policy fields have no validated size-field lowering"
        )

    owner_names, alias_candidates, _current_geometries = _geometry_owner_alias_index(
        geometries,
        owner_geometry_names,
    )
    recipes_by_owner = _canonicalize_geometry_owner_mapping(
        per_object_recipes,
        owner_names=owner_names,
        alias_candidates=alias_candidates,
        owner_label="per-object recipe",
    )
    extra_fields: list[dict[str, object]] = []
    for geometry in geometries:
        geometry_owner = _resolve_geometry_owner_name(
            geometry.geometry_name,
            owner_names=owner_names,
            alias_candidates=alias_candidates,
        )
        recipe = recipes_by_owner.get(geometry_owner)
        if not isinstance(recipe, PerObjectMeshRecipe):
            continue
        recipe_payload = recipe.to_ir()
        if bounds_by_name is not None:
            bounds_pair = bounds_by_name.get(geometry.geometry_name)
            if bounds_pair is None:
                continue
            bounds_min, bounds_max = bounds_pair
        else:
            bounds_min, bounds_max = geometry_bounds(geometry, source_root=None)
        if bounds_min is None or bounds_max is None:
            continue
        target_hmax = recipe_payload.get("hmax")
        if not isinstance(target_hmax, (int, float)):
            target_hmax = default_hmax
        if float(target_hmax) >= default_hmax:
            extra_fields.extend(recipe.size_fields if recipe.size_fields else [])
            continue
        if component_aware:
            extra_fields.append(
                {
                    "kind": "ComponentVolumeConstant",
                    "params": {
                        "GeometryName": geometry.geometry_name,
                        "VIn": float(target_hmax),
                        "VOut": float(_NO_OP_FIELD_SIZE),
                    },
                }
            )
        else:
            extra_fields.append(
                {
                    "kind": "Box",
                    "params": {
                        "VIn": float(target_hmax),
                        "VOut": float(_NO_OP_FIELD_SIZE),
                        "XMin": float(bounds_min[0]),
                        "XMax": float(bounds_max[0]),
                        "YMin": float(bounds_min[1]),
                        "YMax": float(bounds_max[1]),
                        "ZMin": float(bounds_min[2]),
                        "ZMax": float(bounds_max[2]),
                    },
                }
            )
        for size_field in recipe.size_fields:
            if isinstance(size_field, dict):
                extra_fields.append(size_field)
    return extra_fields


# ===================================================================
# MeshOptions from workflow metadata
# ===================================================================

def _validate_region_mesh_policy_order(
    region_id: str,
    mesh_policy: Mapping[str, object],
) -> int | None:
    raw_order = mesh_policy.get("order")
    if raw_order is None:
        return None
    if isinstance(raw_order, bool):
        raise ValueError(
            "region_mesh_policy_order_unsupported: "
            f"region='{region_id}' requested_order={raw_order}; "
            "FEM polynomial order must be 1 (P1) or 2 (P2)"
        )
    try:
        order = int(raw_order)
    except (TypeError, ValueError, OverflowError):
        order = raw_order
    if order not in (1, 2):
        raise ValueError(
            "region_mesh_policy_order_unsupported: "
            f"region='{region_id}' requested_order={order}; "
            "FEM polynomial order must be 1 (P1) or 2 (P2)"
        )
    return int(order)


def _build_scoped_lower_bound_fields(
    geometries: list[Geometry],
    *,
    per_geometry: list[object],
    per_object_recipes: dict[str, PerObjectMeshRecipe] | None,
    object_regions: list[dict[str, object]],
    owner_geometry_names: Sequence[str] | None = None,
) -> list[dict[str, object]]:
    """Preserve body and material-region lower bounds with their owners.

    These are semantic lower-bound descriptors.  Gmsh realization happens in
    ``_configure_mesh_size_fields`` where component volume identity is known.
    A standalone object mesh may receive the full authoring roster; in that
    case valid policies for other objects stay bound to those owners and are
    omitted from this object's fields.
    """
    lower_bounds: list[dict[str, object]] = []
    owner_names, alias_candidates, current_geometries = _geometry_owner_alias_index(
        geometries,
        owner_geometry_names,
    )
    per_geometry_by_owner: dict[str, Mapping[str, object]] = {}
    recipe_by_owner = _canonicalize_geometry_owner_mapping(
        per_object_recipes,
        owner_names=owner_names,
        alias_candidates=alias_candidates,
        owner_label="per-object recipe",
        missing_error_code="mesh_lower_bound_owner_binding_missing",
    )

    for entry in per_geometry:
        if not isinstance(entry, Mapping):
            continue
        owner = entry.get("geometry") or entry.get("geometry_name")
        resolved_owner = _resolve_geometry_owner_name(
            owner,
            owner_names=owner_names,
            alias_candidates=alias_candidates,
        )
        if resolved_owner is not None:
            per_geometry_by_owner.setdefault(resolved_owner, entry)
        raw_hmin = _first_defined(entry, "hmin", "minimum_element_size")
        if _coerce_positive_float(raw_hmin) is None:
            continue
        if resolved_owner is None:
            raise ValueError(
                "mesh_lower_bound_owner_binding_missing: "
                f"per_geometry owner='{owner}' has no matching mesh geometry"
            )

    for geometry in geometries:
        geometry_owner = _resolve_geometry_owner_name(
            geometry.geometry_name,
            owner_names=owner_names,
            alias_candidates=alias_candidates,
        )
        recipe = recipe_by_owner.get(geometry_owner)
        recipe_payload = recipe.to_ir() if isinstance(recipe, PerObjectMeshRecipe) else {}
        recipe_hmin = _first_defined(recipe_payload, "hmin", "minimum_element_size")
        per_geometry_entry = per_geometry_by_owner.get(geometry_owner)
        per_geometry_hmin = (
            _first_defined(per_geometry_entry, "hmin", "minimum_element_size")
            if isinstance(per_geometry_entry, Mapping)
            else None
        )
        raw_hmin = recipe_hmin if recipe_hmin is not None else per_geometry_hmin
        body_hmin = _coerce_positive_float(raw_hmin)
        if body_hmin is None:
            continue
        lower_bounds.append(
            {
                "kind": "ComponentVolumeLowerBound",
                "params": {
                    "GeometryName": geometry.geometry_name,
                    "MinimumElementSize": float(body_hmin),
                    "Source": (
                        "per_object_mesh_recipe"
                        if recipe_hmin is not None
                        else "per_geometry_mesh_policy"
                    ),
                },
            }
        )

    for index, region in enumerate(object_regions):
        if not isinstance(region, Mapping) or not region.get("enabled", True):
            continue
        mesh_policy = region.get("mesh_policy")
        if not isinstance(mesh_policy, Mapping):
            continue
        region_id = str(region.get("region_id") or region.get("name") or f"{region.get('owner_object')}:{index}")
        _validate_region_mesh_policy_order(region_id, mesh_policy)
        region_hmin = _coerce_positive_float(
            _first_defined(mesh_policy, "minimum_element_size", "hmin")
        )
        if region_hmin is None:
            continue

        owner = region.get("owner_geometry_name") or region.get("owner_object")
        resolved_owner = _resolve_geometry_owner_name(
            owner,
            owner_names=owner_names,
            alias_candidates=alias_candidates,
        )
        if resolved_owner is None:
            raise ValueError(
                "mesh_lower_bound_owner_binding_missing: "
                f"region='{region_id}' owner='{owner}' has no matching mesh geometry"
            )
        geometry = current_geometries.get(resolved_owner)
        if geometry is None:
            continue

        shape = region.get("shape")
        if not isinstance(shape, Mapping):
            raise ValueError(
                "mesh_lower_bound_shape_unsupported: "
                f"region='{region_id}' has no supported geometric shape"
            )
        kind = shape.get("kind")
        if kind not in {"box", "cylinder", "sphere"}:
            raise ValueError(
                "mesh_lower_bound_shape_unsupported: "
                f"region='{region_id}' shape_kind='{kind}'"
            )

        bounds = geometry_bounds(geometry, source_root=None)
        if bounds is None or bounds[0] is None or bounds[1] is None:
            raise ValueError(
                "mesh_lower_bound_owner_binding_missing: "
                f"region='{region_id}' owner='{owner}' has no recoverable geometry bounds"
            )
        g_min, g_max = bounds
        owner_center = [0.5 * (g_min[axis] + g_max[axis]) for axis in range(3)]
        frame = region.get("frame", "object")
        raw_center = shape.get("center", [0.0, 0.0, 0.0])
        if not isinstance(raw_center, (list, tuple)) or len(raw_center) != 3:
            raise ValueError(
                "mesh_lower_bound_shape_unsupported: "
                f"region='{region_id}' center must have three coordinates"
            )
        center = [
            float(raw_center[axis]) + owner_center[axis]
            if frame == "object"
            else float(raw_center[axis])
            for axis in range(3)
        ]
        params: dict[str, object] = {
            "GeometryName": geometry.geometry_name,
            "RegionId": region_id,
            "ShapeKind": str(kind),
            "Center": center,
            "MinimumElementSize": float(region_hmin),
            "Source": "region_mesh_policy",
        }
        if kind == "box":
            size = shape.get("size")
            if not isinstance(size, (list, tuple)) or len(size) != 3:
                raise ValueError(
                    "mesh_lower_bound_shape_unsupported: "
                    f"region='{region_id}' box size must have three coordinates"
                )
            params["Size"] = [float(value) for value in size]
        elif kind == "cylinder":
            params["Radius"] = float(shape.get("radius"))
            params["Height"] = float(shape.get("height"))
            axis = shape.get("axis", [0.0, 0.0, 1.0])
            if not isinstance(axis, (list, tuple)) or len(axis) != 3:
                raise ValueError(
                    "mesh_lower_bound_shape_unsupported: "
                    f"region='{region_id}' cylinder axis must have three coordinates"
                )
            params["Axis"] = [float(value) for value in axis]
        else:
            params["Radius"] = float(shape.get("radius"))

        lower_bounds.append(
            {
                "kind": "ComponentRegionLowerBound",
                "params": params,
            }
        )
    return lower_bounds


def _mesh_options_from_runtime_metadata(
    mesh_workflow: Mapping[str, object] | None,
    *,
    geometries: list[Geometry],
    default_hmax: float,
    owner_geometry_names: Sequence[str] | None = None,
    bounds_by_name: dict[str, tuple] | None = None,
    airbox_bounds: tuple[Sequence[float], Sequence[float]] | None = None,
    component_aware: bool = False,
    per_object_recipes: dict[str, PerObjectMeshRecipe] | None = None,
    object_regions: list[dict] | None = None,
    include_size_fields: bool = True,
) -> MeshOptions:
    raw_mesh_options = (
        mesh_workflow.get("mesh_options")
        if isinstance(mesh_workflow, Mapping)
        and isinstance(mesh_workflow.get("mesh_options"), Mapping)
        else {}
    )
    assert isinstance(raw_mesh_options, Mapping)
    raw_per_geometry_payload = (
        mesh_workflow.get("per_geometry")
        if isinstance(mesh_workflow, Mapping)
        and isinstance(mesh_workflow.get("per_geometry"), list)
        else []
    )
    assert isinstance(raw_per_geometry_payload, list)
    raw_per_geometry = [
        entry
        for _owner, entry in _scope_per_geometry_entries(
            raw_per_geometry_payload,
            geometries=geometries,
            owner_geometry_names=owner_geometry_names,
        )
    ]
    raw_default_mesh = (
        mesh_workflow.get("default_mesh")
        if isinstance(mesh_workflow, Mapping)
        and isinstance(mesh_workflow.get("default_mesh"), Mapping)
        else {}
    )
    assert isinstance(raw_default_mesh, Mapping)

    owner_names, alias_candidates, _current_geometries = _geometry_owner_alias_index(
        geometries,
        owner_geometry_names,
    )
    recipes_by_owner = _canonicalize_geometry_owner_mapping(
        per_object_recipes,
        owner_names=owner_names,
        alias_candidates=alias_candidates,
        owner_label="per-object recipe",
    )

    def _single_geometry_value(key: str) -> object | None:
        entries = [entry for entry in raw_per_geometry if isinstance(entry, Mapping)]
        if len(entries) != 1:
            return None
        return entries[0].get(key)

    def _per_geometry_values(key: str) -> list[object]:
        return [
            entry[key]
            for entry in raw_per_geometry
            if isinstance(entry, Mapping) and entry.get(key) is not None
        ]

    def _first_non_none(*values: object) -> object | None:
        for value in values:
            if value is not None:
                return value
        return None

    def _recipe_value(*keys: str, reducer: str = "unique") -> object | None:
        if not per_object_recipes:
            return None
        values: list[object] = []
        for geometry in geometries:
            geometry_owner = _resolve_geometry_owner_name(
                geometry.geometry_name,
                owner_names=owner_names,
                alias_candidates=alias_candidates,
            )
            recipe = recipes_by_owner.get(geometry_owner)
            if not isinstance(recipe, PerObjectMeshRecipe):
                continue
            recipe_payload = recipe.to_ir()
            for key in keys:
                value = recipe_payload.get(key)
                if value is None:
                    continue
                values.append(value)
                break
        if not values:
            return None
        if reducer == "min":
            numeric_values = [
                parsed
                for value in values
                if (parsed := _coerce_positive_float(value)) is not None
            ]
            return min(numeric_values) if numeric_values else None
        first = values[0]
        if any(value != first for value in values[1:]):
            raise ValueError(f"per-object {keys[0]} values must match for shared-domain meshing")
        return first

    _PER_GEOMETRY_OVERRIDE_KEYS = frozenset({
        "calibrate_for",
        "size_preset",
        "size_factor",
        "size_from_curvature",
        "curvature_factor",
        "growth_rate",
        "maximum_element_growth_rate",
        "narrow_regions",
        "narrow_region_resolution",
        "algorithm_2d",
        "algorithm_3d",
        "smoothing_steps",
        "optimize",
        "optimize_iterations",
        "optimize_iters",
        "compute_quality",
        "per_element_quality",
        "mesh_strategy",
        "through_thickness_elements",
        "through_thickness_distribution",
        "through_thickness_element_ratio",
        "through_thickness_symmetric",
        "sweep_face_meshing",
        "sweep_direction",
    })

    _PER_GEOMETRY_STRATEGY_KEYS = frozenset({
        "mesh_strategy",
        "through_thickness_elements",
        "through_thickness_distribution",
        "through_thickness_element_ratio",
        "through_thickness_symmetric",
        "sweep_face_meshing",
        "sweep_direction",
    })

    def _custom_per_geometry_value(*keys: str) -> object | None:
        values: list[object] = []
        custom_count = 0
        for entry in raw_per_geometry:
            if not isinstance(entry, Mapping):
                continue
            if entry.get("mode") == "inherit":
                continue
            custom_count += 1
            for key in keys:
                val = entry.get(key)
                if val is None or (isinstance(val, str) and not val.strip()):
                    continue
                values.append(val)
                break
        if not values:
            return None
        first = values[0]
        if any(key in _PER_GEOMETRY_STRATEGY_KEYS for key in keys) and len(geometries) > 1:
            # In multi-object scenes, do not hoist a single body's strategy/sweep
            # control onto the global MeshOptions unless every object agrees.
            if len(values) < len(geometries) or any(value != first for value in values[1:]):
                return None
        if all(value == first for value in values[1:]):
            return first
        return first

    def _mesh_option_value(*keys: str, reducer: str = "unique") -> object | None:
        value = _recipe_value(*keys, reducer=reducer)
        if value is not None:
            return value
        if any(key in _PER_GEOMETRY_OVERRIDE_KEYS for key in keys):
            custom_value = _custom_per_geometry_value(*keys)
            if custom_value is not None:
                return custom_value
        for key in keys:
            value = raw_mesh_options.get(key)
            if value is not None:
                return value
        if reducer == "min":
            values: list[object] = []
            for key in keys:
                values.extend(_per_geometry_values(key))
            numeric_values = [
                parsed
                for value in values
                if (parsed := _coerce_positive_float(value)) is not None
            ]
            return min(numeric_values) if numeric_values else None
        for key in keys:
            value = _single_geometry_value(key)
            if value is not None:
                return value
        return None

    patch = raw_mesh_options.get("scene_problem_patch")
    patch_object_regions = patch.get("object_regions") if isinstance(patch, Mapping) else None
    effective_object_regions = patch_object_regions or object_regions

    scoped_lower_bound_fields = _build_scoped_lower_bound_fields(
        geometries,
        per_geometry=raw_per_geometry,
        per_object_recipes=per_object_recipes,
        owner_geometry_names=owner_geometry_names,
        object_regions=(
            [region for region in effective_object_regions if isinstance(region, dict)]
            if isinstance(effective_object_regions, list)
            else []
        ),
    )

    def _mesh_hmin_value() -> object | None:
        # Only mesh_options carries the operator-global floor. Per-geometry
        # recipes and body overrides are retained in scoped_lower_bound_fields.
        return _first_defined(raw_mesh_options, "hmin", "minimum_element_size")

    def _shared_per_geometry_value(key: str) -> object | None:
        values = _per_geometry_values(key)
        if not values:
            return None
        first = values[0]
        if any(value != first for value in values[1:]):
            raise ValueError(f"per-geometry {key} values must match for shared-domain boundary layers")
        return first

    def _merged_per_geometry_list(key: str) -> list[object] | None:
        merged: list[object] = []
        for value in _per_geometry_values(key):
            if isinstance(value, list):
                merged.extend(value)
        return merged or None

    size_fields: list[Mapping[str, object]] = []
    if include_size_fields:
        size_fields = (
            [field for field in raw_mesh_options.get("size_fields", []) if isinstance(field, Mapping)]
            if isinstance(raw_mesh_options.get("size_fields"), list)
            else []
        )
        raw_aliases = raw_mesh_options.get("object_name_aliases")
        object_name_aliases = (
            {str(k): str(v) for k, v in raw_aliases.items()}
            if isinstance(raw_aliases, Mapping)
            else None
        )
        base_body_hmax = _coerce_positive_float(
            _first_defined(raw_mesh_options, "hmax", "maximum_element_size")
        )
        size_fields.extend(
            _build_field_stack(
                geometries,
                default_hmax=default_hmax,
                per_geometry=mesh_workflow.get("per_geometry") if isinstance(mesh_workflow, Mapping) else None,
                owner_geometry_names=owner_geometry_names,
                per_object_recipes=per_object_recipes,
                bounds_by_name=bounds_by_name,
                airbox_bounds=airbox_bounds,
                component_aware=component_aware,
                object_regions=effective_object_regions,
                base_body_hmax=base_body_hmax,
                object_name_aliases=object_name_aliases,
            )
        )
    optimize = _mesh_option_value("optimize")
    raw_mesh_strategy = _first_non_none(
        _custom_per_geometry_value("mesh_strategy"),
        raw_mesh_options.get("mesh_strategy"),
        _single_geometry_value("mesh_strategy"),
    )
    raw_through_thickness_elements = _first_non_none(
        _custom_per_geometry_value("through_thickness_elements"),
        raw_mesh_options.get("through_thickness_elements"),
        _single_geometry_value("through_thickness_elements"),
    )
    raw_through_thickness_distribution = _first_non_none(
        _custom_per_geometry_value("through_thickness_distribution"),
        raw_mesh_options.get("through_thickness_distribution"),
        _single_geometry_value("through_thickness_distribution"),
    )
    raw_through_thickness_element_ratio = _first_non_none(
        _custom_per_geometry_value("through_thickness_element_ratio"),
        raw_mesh_options.get("through_thickness_element_ratio"),
        _single_geometry_value("through_thickness_element_ratio"),
    )
    raw_through_thickness_symmetric = _first_non_none(
        _custom_per_geometry_value("through_thickness_symmetric"),
        raw_mesh_options.get("through_thickness_symmetric"),
        _single_geometry_value("through_thickness_symmetric"),
    )
    raw_sweep_face_meshing = _first_non_none(
        _custom_per_geometry_value("sweep_face_meshing"),
        raw_mesh_options.get("sweep_face_meshing"),
        _single_geometry_value("sweep_face_meshing"),
    )
    raw_sweep_direction = _mesh_option_value("sweep_direction")
    raw_boundary_layer_count = _first_non_none(
        raw_mesh_options.get("boundary_layer_count"),
        _shared_per_geometry_value("boundary_layer_count"),
    )
    raw_boundary_layer_thickness = _first_non_none(
        raw_mesh_options.get("boundary_layer_thickness"),
        _shared_per_geometry_value("boundary_layer_thickness"),
    )
    raw_boundary_layer_stretching = _first_non_none(
        raw_mesh_options.get("boundary_layer_stretching"),
        _shared_per_geometry_value("boundary_layer_stretching"),
    )
    raw_boundary_layer_surface_tags = _first_non_none(
        raw_mesh_options.get("boundary_layer_target_surface_tags"),
        _merged_per_geometry_list("boundary_layer_target_surface_tags"),
    )
    raw_boundary_layer_curve_tags = _first_non_none(
        raw_mesh_options.get("boundary_layer_target_curve_tags"),
        _merged_per_geometry_list("boundary_layer_target_curve_tags"),
    )
    raw_boundary_layer_surface_selectors = _first_non_none(
        raw_mesh_options.get("boundary_layer_target_surface_selectors"),
        _merged_per_geometry_list("boundary_layer_target_surface_selectors"),
    )
    raw_boundary_layer_curve_selectors = _first_non_none(
        raw_mesh_options.get("boundary_layer_target_curve_selectors"),
        _merged_per_geometry_list("boundary_layer_target_curve_selectors"),
    )
    raw_compute_quality = _mesh_option_value("compute_quality")
    raw_per_element_quality = _mesh_option_value("per_element_quality")

    def _int_list(value: object) -> list[int] | None:
        if value is None:
            return None
        if not isinstance(value, list):
            raise TypedValidationError(
                code="list_type_error",
                pointer="/mesh_workflow/mesh_options/integer_list",
                message="value must be a list of integers",
                value=type(value).__name__,
            )
        return [
            int(parse_integer(
                item,
                "/mesh_workflow/mesh_options/integer_list",
                minimum=1,
                allow_numeric_string=True,
            ))
            for item in value
        ]

    def _selector_list(value: object) -> list[dict[str, object]] | None:
        if value is None:
            return None
        if not isinstance(value, list):
            raise TypedValidationError(
                code="list_type_error",
                pointer="/mesh_workflow/mesh_options/selector_list",
                message="value must be a list of selector objects",
                value=type(value).__name__,
            )
        result: list[dict[str, object]] = []
        for index, item in enumerate(value):
            if not isinstance(item, Mapping):
                raise TypedValidationError(
                    code="selector_type_error",
                    pointer=f"/mesh_workflow/mesh_options/selector_list/{index}",
                    message="selector entries must be objects",
                    value=type(item).__name__,
                )
            result.append(dict(item))
        return result

    def _str_list(value: object) -> list[str]:
        if value is None:
            return []
        if not isinstance(value, list):
            raise TypedValidationError(
                code="list_type_error",
                pointer="/mesh_workflow/mesh_options/string_list",
                message="value must be a list of non-empty strings",
                value=type(value).__name__,
            )
        result: list[str] = []
        for index, item in enumerate(value):
            if not isinstance(item, str) or not item.strip():
                raise ValueError(
                    f"/mesh_workflow/mesh_options/string_list/{index} must be a non-empty string"
                )
            result.append(item.strip())
        return result

    def _legacy_positive_float(
        value: object,
        field: str,
        *,
        default: float | None = None,
    ) -> float | None:
        if value is None:
            return default
        parsed = parse_finite_float(
            value,
            f"/mesh_workflow/mesh_options/{field}",
            positive=True,
            allow_numeric_string=True,
        )
        return float(parsed)

    def _legacy_int(value: object, field: str, *, minimum: int, default: int | None = None) -> int | None:
        if value is None:
            return default
        parsed = parse_integer(
            value,
            f"/mesh_workflow/mesh_options/{field}",
            minimum=minimum,
            allow_numeric_string=True,
        )
        return int(parsed)

    def _legacy_bool(value: object, field: str, *, default: bool) -> bool:
        parsed = parse_bool(
            default if value is None else value,
            f"/mesh_workflow/mesh_options/{field}",
        )
        return bool(parsed)

    raw_optimize_iters = _mesh_option_value("optimize_iterations", "optimize_iters")
    raw_smoothing_steps = _mesh_option_value("smoothing_steps")

    return MeshOptions(
        algorithm_2d=int(_legacy_int(_mesh_option_value("algorithm_2d"), "algorithm_2d", minimum=1, default=6)),
        algorithm_3d=int(_legacy_int(_mesh_option_value("algorithm_3d"), "algorithm_3d", minimum=1, default=1)),
        hmin=_coerce_positive_float(_mesh_hmin_value()),
        calibrate_for=(
            str(_mesh_option_value("calibrate_for"))
            if isinstance(_mesh_option_value("calibrate_for"), str)
            else None
        ),
        size_preset=(
            str(_mesh_option_value("size_preset"))
            if isinstance(_mesh_option_value("size_preset"), str)
            else None
        ),
        size_factor=float(_legacy_positive_float(_mesh_option_value("size_factor"), "size_factor", default=1.0)),
        size_from_curvature=int(_legacy_int(_mesh_option_value("size_from_curvature"), "size_from_curvature", minimum=0, default=0)),
        curvature_factor=_coerce_positive_float(
            _mesh_option_value("curvature_factor")
        ),
        growth_rate=_coerce_positive_float(
            _mesh_option_value("growth_rate", "maximum_element_growth_rate")
        ),
        narrow_regions=int(_legacy_int(_mesh_option_value("narrow_regions"), "narrow_regions", minimum=0, default=0)),
        narrow_region_resolution=_coerce_positive_float(
            _mesh_option_value("narrow_region_resolution")
        ),
        smoothing_steps=int(_legacy_int(raw_smoothing_steps, "smoothing_steps", minimum=0, default=1)),
        optimize=str(optimize) if isinstance(optimize, str) and optimize.strip() else None,
        optimize_iters=int(_legacy_int(raw_optimize_iters, "optimize_iters", minimum=1, default=1)),
        size_fields=size_fields,
        lower_bound_fields=scoped_lower_bound_fields,
        compute_quality=_legacy_bool(raw_compute_quality, "compute_quality", default=True),
        per_element_quality=_legacy_bool(
            raw_per_element_quality,
            "per_element_quality",
            default=True,
        ),
        mesh_strategy=(
            str(raw_mesh_strategy)
            if isinstance(raw_mesh_strategy, str) and raw_mesh_strategy.strip()
            else None
        ),
        through_thickness_elements=_legacy_int(
            raw_through_thickness_elements,
            "through_thickness_elements",
            minimum=1,
        ),
        through_thickness_distribution=(
            str(raw_through_thickness_distribution)
            if isinstance(raw_through_thickness_distribution, str)
            and raw_through_thickness_distribution.strip()
            else None
        ),
        through_thickness_element_ratio=_coerce_positive_float(
            raw_through_thickness_element_ratio
        ),
        through_thickness_symmetric=_legacy_bool(
            raw_through_thickness_symmetric,
            "through_thickness_symmetric",
            default=False,
        ),
        sweep_face_meshing=(
            str(raw_sweep_face_meshing)
            if isinstance(raw_sweep_face_meshing, str) and raw_sweep_face_meshing.strip()
            else None
        ),
        sweep_direction=(
            str(raw_sweep_direction).strip()
            if isinstance(raw_sweep_direction, str) and raw_sweep_direction.strip()
            else None
        ),
        boundary_layer_count=_legacy_int(
            raw_boundary_layer_count,
            "boundary_layer_count",
            minimum=1,
        ),
        boundary_layer_thickness=_coerce_positive_float(raw_boundary_layer_thickness),
        boundary_layer_stretching=_coerce_positive_float(raw_boundary_layer_stretching),
        boundary_layer_target_surface_tags=_int_list(raw_boundary_layer_surface_tags),
        boundary_layer_target_curve_tags=_int_list(raw_boundary_layer_curve_tags),
        boundary_layer_target_surface_selectors=_selector_list(
            raw_boundary_layer_surface_selectors
        ),
        boundary_layer_target_curve_selectors=_selector_list(
            raw_boundary_layer_curve_selectors
        ),
        periodic_pair_ids=_str_list(
            _first_non_none(
                _mesh_option_value("periodic_pair_ids"),
                raw_default_mesh.get("periodic_pair_ids"),
            )
        ),
    )
