from __future__ import annotations

from collections.abc import Sequence
from dataclasses import dataclass, field
from typing import Any

import copy
import math
import numpy as np

from fullmag._progress import emit_progress
from fullmag._validation import TypedValidationError, parse_finite_float

from ._airbox_grading import _geometric_size_profile_expression
from ._gmsh_types import (
    ALGO_3D_HXT,
    ALGO_3D_MMG3D,
    MeshOptions,
    resolve_mesh_size_controls,
)
from ._gmsh_selectors import resolve_entity_selectors
from ._mesh_targets import _geometry_name_aliases


_NO_OP_FIELD_SIZE = 1.0e22


def _coerce_growth_rate(value: object) -> float | None:
    if value is None:
        return None
    growth_rate = parse_finite_float(
        value,
        "/mesh_options/growth_rate",
        allow_numeric_string=True,
    )
    if growth_rate <= 1.0:
        raise TypedValidationError(
            code="numeric_range_error",
            pointer="/mesh_options/growth_rate",
            message="growth_rate must be greater than 1.0; use null to disable grading",
            value=growth_rate,
        )
    return float(growth_rate)


@dataclass(frozen=True, slots=True)
class BoundaryLayerResult:
    field_id: int | None
    status: str
    reason: str | None = None

    def to_report_dict(self) -> dict[str, object]:
        return {
            "field_id": self.field_id,
            "status": self.status,
            "reason": self.reason,
        }


@dataclass(frozen=True, slots=True)
class MeshOptionsApplicationReport:
    selector_resolution: list[dict[str, object]] = field(default_factory=list)
    boundary_layer_result: dict[str, object] | None = None
    # Keep the requested/effective pair beside the low-level Gmsh application
    # report.  A generator fallback must be observable by every consumer; a
    # later build-report reconstruction is not sufficient because pre-existing
    # airbox fields are only known at application time.
    algorithm_3d_requested: int | None = None
    algorithm_3d_effective: int | None = None
    algorithm_3d_fallback_reason: str | None = None
    # Model-local IDs, only meaningful before Gmsh finalization. A local
    # upper target must not bypass any lower branch of the sizing policy.
    background_field: int | None = None
    minimum_field: int | None = None


FIELD_SCHEMAS: dict[str, set[str]] = {
    "Box": {"VIn", "VOut", "XMin", "XMax", "YMin", "YMax", "ZMin", "ZMax"},
    "ComponentVolumeConstant": {"GeometryName", "VIn"},
    "ComponentRestrictedBox": {"GeometryName", "VIn", "XMin", "XMax", "YMin", "YMax", "ZMin", "ZMax"},
    "ComponentRestrictedRectangularPerimeter": {"GeometryName", "VIn", "Extent", "Mode", "AxisA", "AxisB", "XMin", "XMax", "YMin", "YMax", "ZMin", "ZMax"},
    "ComponentRestrictedCylinder": {"GeometryName", "VIn", "Radius", "XCenter", "YCenter"},
    "ComponentRestrictedSphere": {"GeometryName", "VIn", "Radius", "XCenter", "YCenter", "ZCenter"},
    "ComponentRestrictedMathEval": {"GeometryName", "F"},
    "ComponentRestrictedGradedBox": {"GeometryName", "VIn", "VOut", "TransitionDistance", "Size", "Center"},
    "ComponentRestrictedGradedCylinder": {"GeometryName", "VIn", "VOut", "TransitionDistance", "Radius", "Height", "Center"},
    "ComponentRestrictedGradedSphere": {"GeometryName", "VIn", "VOut", "TransitionDistance", "Radius", "Center"},
    "SurfaceDistanceThreshold": {"GeometryName", "SizeMin", "SizeMax", "DistMin", "DistMax"},
    "InterfaceShellThreshold": {"GeometryName", "SizeMin", "SizeMax", "DistMin", "DistMax"},
    "TransitionShellThreshold": {"GeometryName", "SizeMin", "SizeMax", "DistMin", "DistMax"},
    "AxisAlignedBoxDistanceThreshold": {"BoundsMin", "BoundsMax", "SizeMin", "SizeMax", "DistMin", "DistMax"},
    "BoundsSurfaceThreshold": {"BoundsMin", "BoundsMax", "SizeMin", "SizeMax", "DistMin", "DistMax"},
    "EdgeDistanceThreshold": {"GeometryName", "SizeMin", "SizeMax", "DistMin", "DistMax"},
    "CornerDistanceThreshold": {"GeometryName", "SizeMin", "SizeMax", "DistMin", "DistMax"},
}


def validate_size_field_config(config: dict[str, Any]) -> None:
    kind = config.get("kind")
    if not isinstance(kind, str) or not kind.strip():
        raise ValueError("mesh size field must define a non-empty kind")
    params = config.get("params", {})
    if not isinstance(params, dict):
        raise ValueError(f"mesh size field {kind} params must be an object")
    required = FIELD_SCHEMAS.get(kind)
    if not required:
        return
    missing = sorted(key for key in required if key not in params)
    if missing:
        raise ValueError(
            f"mesh size field {kind} missing required params: {', '.join(missing)}"
        )


def resolve_effective_algorithm_3d(
    opts: MeshOptions,
    *,
    preexisting_field_ids: Sequence[int] | None = None,
) -> tuple[int, str | None]:
    """Return the actual Gmsh 3D algorithm and a fallback reason, if any.

    MMG3D cannot consume the background-field stack used by the shared-domain
    route.  The stack may be authored explicitly (``size_fields``), generated
    from typed controls (curvature/narrow-region presets), or created before
    this function is called (the airbox field).  Resolve all three cases here
    so the value reported by the build is the value actually sent to Gmsh.
    """
    active_sources: list[str] = []
    if opts.size_fields:
        active_sources.append("authored size fields")
    if opts.lower_bound_fields:
        active_sources.append("scoped lower-bound fields")
    resolved_controls = resolve_mesh_size_controls(opts)
    if int(resolved_controls["resolved_size_from_curvature"]) > 0:
        active_sources.append("curvature refinement")
    if int(resolved_controls["resolved_narrow_regions"]) > 0:
        active_sources.append("narrow-region refinement")
    boundary_layer_valid = (
        opts.boundary_layer_count is not None
        and opts.boundary_layer_count > 0
        and opts.boundary_layer_thickness is not None
        and opts.boundary_layer_thickness > 0.0
        and (
            bool(opts.boundary_layer_target_surface_tags)
            or bool(opts.boundary_layer_target_curve_tags)
            or bool(opts.boundary_layer_target_surface_selectors)
            or bool(opts.boundary_layer_target_curve_selectors)
        )
    )
    if boundary_layer_valid:
        active_sources.append("boundary-layer field")
    if preexisting_field_ids:
        active_sources.append("pre-existing background fields")
    if active_sources and opts.algorithm_3d == ALGO_3D_MMG3D:
        source_text = ", ".join(active_sources)
        return (
            ALGO_3D_HXT,
            "MMG3D is incompatible with active background size fields "
            f"({source_text}); using HXT",
        )
    return opts.algorithm_3d, None


def _apply_mesh_options(
    gmsh: Any,
    hmax: float,
    order: int,
    opts: MeshOptions,
    hscale: float = 1.0,
    preexisting_field_ids: list[int] | None = None,
    preexisting_lower_bound_field_ids: list[int] | None = None,
    component_volume_tags: dict[str, list[int]] | None = None,
    component_surface_tags: dict[str, list[int]] | None = None,
    airbox_maximum_element_size: float | None = None,
    ball_centers: dict[int, tuple[int, ...]] | None = None,
) -> MeshOptionsApplicationReport:
    """Apply MeshOptions to the Gmsh context before mesh.generate()."""
    emit_progress("Gmsh: applying mesh options")
    selector_resolution: list[dict[str, object]] = []
    resolved_size_controls = resolve_mesh_size_controls(opts)
    preexisting_background_field_ids = [
        *(preexisting_field_ids or []),
        *(preexisting_lower_bound_field_ids or []),
    ]
    algorithm_3d, algorithm_3d_fallback_reason = resolve_effective_algorithm_3d(
        opts,
        preexisting_field_ids=preexisting_background_field_ids,
    )
    if algorithm_3d_fallback_reason is not None:
        # MMG3D has proven unstable for imported/shared-domain workflows when a
        # background size field is active; it can abort with "unable to set mesh
        # size" before tetra generation starts. HXT remains stable here while
        # preserving the intended local sizing semantics.
        emit_progress(
            f"Gmsh: {algorithm_3d_fallback_reason} for stable local sizing"
        )
    # When an airbox is present, allow larger elements in the far field
    effective_hmax = (
        max(hmax, airbox_maximum_element_size)
        if airbox_maximum_element_size is not None
        else hmax
    )
    gmsh.option.setNumber("Mesh.CharacteristicLengthMax", effective_hmax)
    # Extract corner topology first, independently of field order. An OCC
    # request can elevate the disposable model after linear extraction and
    # attach a separate shared table of geometry points to the SI mesh.
    gmsh.option.setNumber("Mesh.ElementOrder", 1)
    gmsh.option.setNumber("Mesh.Algorithm", opts.algorithm_2d)
    gmsh.option.setNumber("Mesh.Algorithm3D", algorithm_3d)
    gmsh.option.setNumber("Mesh.RandomSeed", 1)
    gmsh.option.setNumber("Mesh.RandomFactor", 1.0e-9)
    gmsh.option.setNumber("Mesh.RandomFactor3D", 1.0e-9)
    gmsh.option.setNumber("Mesh.Reproducible", 1)
    gmsh.option.setNumber("Mesh.MeshSizeFactor", opts.size_factor)
    gmsh.option.setNumber("Mesh.Smoothing", opts.smoothing_steps)
    gmsh.option.setNumber("Mesh.Optimize", 0)

    if opts.hmin is not None:
        gmsh.option.setNumber("Mesh.CharacteristicLengthMin", opts.hmin * hscale)

    resolved_curvature = int(resolved_size_controls["resolved_size_from_curvature"])
    if resolved_curvature > 0:
        # When lower-bound fields are active, keep curvature refinement in the
        # background upper-field stack below. The native Gmsh curvature target
        # is another direct minimum and would bypass Max(lower) outside that
        # pointwise composition.
        scoped_lower_bounds_active = (
            bool(opts.lower_bound_fields)
            or bool(preexisting_lower_bound_field_ids)
        )
        gmsh.option.setNumber(
            "Mesh.MeshSizeFromCurvature",
            0 if scoped_lower_bounds_active else resolved_curvature,
        )

    resolved_growth_rate = resolved_size_controls["resolved_growth_rate"]
    if isinstance(resolved_growth_rate, (int, float)):
        gmsh.option.setNumber("Mesh.SmoothRatio", float(resolved_growth_rate))
        if float(resolved_growth_rate) < 1.5:
            gmsh.option.setNumber("Mesh.Smoothing", max(opts.smoothing_steps, 5))

    extra_field_ids: list[int] = list(preexisting_field_ids or [])
    boundary_layer_result: dict[str, object] | None = None

    if resolved_curvature > 0:
        fid = _add_curvature_surface_field(
            gmsh,
            resolved_curvature,
            hmax,
            hscale,
            hmin=opts.hmin,
            curvature_factor=resolved_size_controls.get("curvature_factor"),
            component_surface_tags=component_surface_tags,
        )
        if fid is not None:
            extra_field_ids.append(fid)
            emit_progress(
                "Gmsh: curvature surface refinement active "
                f"(samples={resolved_curvature})"
            )

    resolved_narrow_regions = int(resolved_size_controls["resolved_narrow_regions"])
    if resolved_narrow_regions > 0:
        fid = _add_narrow_region_field(
            gmsh, resolved_narrow_regions, hmax, hscale,
            hmin=opts.hmin,
            component_surface_tags=component_surface_tags,
            component_volume_tags=component_volume_tags,
        )
        if fid is not None:
            extra_field_ids.append(fid)

    if (
        opts.boundary_layer_count is not None
        and opts.boundary_layer_count > 0
        and opts.boundary_layer_thickness is not None
        and opts.boundary_layer_thickness > 0.0
    ):
        bl_stretching = opts.boundary_layer_stretching if opts.boundary_layer_stretching else 1.2
        selected_surface_tags, surface_reports = resolve_entity_selectors(
            gmsh,
            opts.boundary_layer_target_surface_selectors,
            dimension=2,
            component_surface_tags=component_surface_tags,
            coord_scale=hscale,
        )
        selected_curve_tags, curve_reports = resolve_entity_selectors(
            gmsh,
            opts.boundary_layer_target_curve_selectors,
            dimension=1,
            component_surface_tags=component_surface_tags,
            coord_scale=hscale,
        )
        selector_resolution.extend(surface_reports)
        selector_resolution.extend(curve_reports)
        result = _add_boundary_layer_field(
            gmsh,
            count=opts.boundary_layer_count,
            thickness=opts.boundary_layer_thickness,
            stretching=bl_stretching,
            target_surface_tags=sorted(
                set(opts.boundary_layer_target_surface_tags or []) | set(selected_surface_tags)
            ),
            target_curve_tags=sorted(
                set(opts.boundary_layer_target_curve_tags or []) | set(selected_curve_tags)
            ),
            hscale=hscale,
            far_size=effective_hmax,
        )
        boundary_layer_result = result.to_report_dict()
        if result.field_id is not None and result.status == "degraded":
            extra_field_ids.append(result.field_id)
        if result.status in {"applied", "degraded"}:
            emit_progress(
                f"Gmsh: boundary layers ({opts.boundary_layer_count} layers, "
                f"thickness={opts.boundary_layer_thickness:.3e}, "
                f"stretching={bl_stretching:.2f}, status={result.status})"
            )
        elif result.reason:
            emit_progress(f"Gmsh: boundary layers ignored ({result.reason})")

    # When a background size field is active, disable competing Gmsh size
    # sources so the field is the authoritative sizing control.  Without these,
    # characteristic lengths embedded in GEO points (e.g. the h_outer value
    # baked into every airbox corner point by _add_airbox_geo) propagate via
    # MeshSizeFromPoints and MeshSizeExtendFromBoundary across the whole
    # volume, completely overriding per-geometry Box fields and making local
    # refinement settings have no visible effect on the final mesh.
    has_active_fields = (
        bool(extra_field_ids)
        or bool(opts.size_fields)
        or bool(opts.lower_bound_fields)
        or bool(preexisting_lower_bound_field_ids)
    )
    if has_active_fields:
        gmsh.option.setNumber("Mesh.MeshSizeFromPoints", 0)
        gmsh.option.setNumber("Mesh.MeshSizeExtendFromBoundary", 0)

    background_field = None
    minimum_fields: list[int] = []
    if (
        opts.size_fields
        or opts.lower_bound_fields
        or extra_field_ids
        or preexisting_lower_bound_field_ids
    ):
        # A lower-only policy is still a complete background field and must
        # reach the same final pointwise composition as upper fields.
        emit_progress("Gmsh: configuring mesh size fields")
        background_field = _configure_mesh_size_fields(
            gmsh,
            opts.size_fields,
            hscale,
            extra_field_ids,
            list(preexisting_lower_bound_field_ids or []),
            component_volume_tags=component_volume_tags,
            component_surface_tags=component_surface_tags,
            lower_bound_fields=opts.lower_bound_fields,
            ball_centers=ball_centers,
            default_upper_size=effective_hmax,
            minimum_fields=minimum_fields,
        )
    return MeshOptionsApplicationReport(
        background_field=background_field,
        minimum_field=minimum_fields[0] if minimum_fields else None,
        selector_resolution=selector_resolution,
        boundary_layer_result=boundary_layer_result,
        algorithm_3d_requested=int(opts.algorithm_3d),
        algorithm_3d_effective=int(algorithm_3d),
        algorithm_3d_fallback_reason=algorithm_3d_fallback_reason,
    )


def _ensure_consistent_mesh_order(gmsh: Any, element_order: int) -> None:
    """Re-promote 2D facets and 3D cells together if a P1 pass downgraded dim 3."""
    if element_order < 2:
        return
    try:
        dim2_types = {int(t) for t in gmsh.model.mesh.getElementTypes(2)}
        dim3_types = {int(t) for t in gmsh.model.mesh.getElementTypes(3)}
    except Exception:  # noqa: BLE001
        return
    # Gmsh element type codes: 2=tri3, 4=tet4, 9=tri6, 11=tet10.
    # Running P1 optimizers (such as Netgen) on a P2 mesh can downgrade 3D
    # tet10 -> tet4 while leaving 2D boundary facets as tri6, breaking facet
    # adjacency matching. Demoting to order 1 and re-promoting restores both.
    if element_order == 2 and (
        4 in dim3_types
        or 2 in dim2_types
        or (9 in dim2_types and 11 not in dim3_types)
    ):
        gmsh.model.mesh.setOrder(1)
        gmsh.model.mesh.setOrder(2)


def _apply_post_mesh_options(gmsh: Any, opts: MeshOptions) -> None:
    """Apply post-generation options (optimization passes)."""
    try:
        element_order = int(round(float(gmsh.option.getNumber("Mesh.ElementOrder"))))
    except Exception:  # noqa: BLE001
        element_order = 1
    if opts.optimize is None:
        _ensure_consistent_mesh_order(gmsh, element_order)
        return
    method = opts.optimize
    niter = opts.optimize_iters
    if method == "HighOrder" and element_order < 2:
        emit_progress(
            "Gmsh: HighOrder optimizer requires P2 (order=2); skipping on P1 mesh — use Netgen for P1 topological optimization"
        )
        return
    if element_order >= 2:
        if method == "HighOrder":
            emit_progress(
                f"Gmsh: optimizing P{element_order} mesh (P1 'Netgen' pre-pass -> setOrder({element_order}) -> 'HighOrder', iters={niter})"
            )
            try:
                gmsh.model.mesh.setOrder(1)
                gmsh.model.mesh.optimize("Netgen", niter=max(1, min(niter, 2)))
            except Exception:  # noqa: BLE001
                pass
            gmsh.model.mesh.setOrder(element_order)
            gmsh.model.mesh.optimize("HighOrder", niter=niter)
            _ensure_consistent_mesh_order(gmsh, element_order)
            return
        # P1 topological/smoothing optimizers (Netgen, Gmsh, Relocate3D, etc.)
        # must run at order 1 so dim-3 cells and dim-2 facets are promoted back
        # to consistent P2 (tet10 + tri6) afterward.
        emit_progress(
            f"Gmsh: optimizing P{element_order} mesh (setOrder(1) -> method={method!r}, iters={niter} -> setOrder({element_order}))"
        )
        gmsh.model.mesh.setOrder(1)
        gmsh.model.mesh.optimize(method, niter=niter)
        gmsh.model.mesh.setOrder(element_order)
        _ensure_consistent_mesh_order(gmsh, element_order)
        return
    emit_progress(f"Gmsh: optimizing mesh (method={method!r}, iters={niter})")
    gmsh.model.mesh.optimize(method, niter=niter)


def _add_narrow_region_field(
    gmsh: Any,
    n_resolve: int,
    hmax: float,
    hscale: float = 1.0,
    *,
    hmin: float | None = None,
    component_surface_tags: dict[str, list[int]] | None = None,
    component_volume_tags: dict[str, list[int]] | None = None,
) -> int | None:
    """Add a size field that refines narrow regions of the geometry.

    Uses two complementary constraints:

    - a Distance field from boundary surfaces, where the local wall thickness is
      approximately ``2 × dist_to_nearest_boundary``;
    - for component-aware shared-domain meshes, a per-volume bounding-box
      narrow-span constraint, where the target size is ``min_span / n_resolve``.

    Both targets are clamped to ``[max(hmin, hmax * 0.05), hmax]`` in mesh
    units.  The volume constraint prevents the middle of a thin film from
    returning to the far-field target when the nearest-surface distance reaches
    half the film thickness.

    When *component_surface_tags* is provided (shared-domain mesh with
    airbox), only the ferromagnetic component surfaces are used.  This
    prevents airbox outer-boundary faces from being treated as "walls"
    of a narrow region, which would otherwise create unnecessarily fine
    elements at airbox boundaries and in the body–airbox gap.

    When *component_volume_tags* is also provided, the resulting size
    field is restricted to body volumes only.  This prevents the field
    from constraining the airbox, where distance-to-body is not a
    physical narrow-region measurement.

    Returns the Gmsh field ID of a MathEval field, or ``None`` when
    no surfaces are present.
    """
    if n_resolve < 1:
        return None

    field_ids: list[int] = []

    # Prefer component surfaces (bodies only) so the airbox boundary
    # is not treated as a narrow-region wall.
    surf_tags: list[int] = []
    if component_surface_tags:
        for tags in component_surface_tags.values():
            surf_tags.extend(tags)
    else:
        surfaces = gmsh.model.getEntities(2)
        if surfaces:
            surf_tags = [t for _, t in surfaces]

    lower_size, upper_size = _narrow_region_size_bounds(
        hmax=hmax,
        hscale=hscale,
        hmin=hmin,
    )

    if surf_tags:
        f_dist = gmsh.model.mesh.field.add("Distance")
        gmsh.model.mesh.field.setNumbers(f_dist, "SurfacesList", surf_tags)
        gmsh.model.mesh.field.setNumber(f_dist, "Sampling", 20)

        # target_h = 2*dist / n_resolve, clamped to [lower_size, upper_size]
        expr = f"Min(Max(2*F{f_dist}/{n_resolve}, {lower_size}), {upper_size})"
        f_math = gmsh.model.mesh.field.add("MathEval")
        gmsh.model.mesh.field.setString(f_math, "F", expr)

        # Restrict to body volumes only: in the airbox, distance-to-body
        # is not a narrow-region measurement and would over-refine.
        body_vol_tags = _flatten_unique_tags(component_volume_tags)
        if body_vol_tags:
            f_restrict = gmsh.model.mesh.field.add("Restrict")
            gmsh.model.mesh.field.setNumber(f_restrict, "InField", f_math)
            gmsh.model.mesh.field.setNumbers(f_restrict, "VolumesList", body_vol_tags)
            field_ids.append(f_restrict)
        else:
            field_ids.append(f_math)

    field_ids.extend(
        _add_component_volume_narrow_span_fields(
            gmsh,
            n_resolve=n_resolve,
            lower_size=lower_size,
            upper_size=upper_size,
            component_volume_tags=component_volume_tags,
        )
    )

    if not field_ids:
        return None
    if len(field_ids) == 1:
        return field_ids[0]

    f_min = gmsh.model.mesh.field.add("Min")
    gmsh.model.mesh.field.setNumbers(f_min, "FieldsList", field_ids)
    return f_min


def _narrow_region_size_bounds(
    *,
    hmax: float,
    hscale: float,
    hmin: float | None,
) -> tuple[float, float]:
    upper_size = float(hmax) * hscale
    lower_size = upper_size * 0.05
    if hmin is not None and hmin > 0.0:
        lower_size = max(lower_size, float(hmin) * hscale)
    return min(lower_size, upper_size), upper_size


def _flatten_unique_tags(tags_by_name: dict[str, list[int]] | None) -> list[int]:
    if not tags_by_name:
        return []
    tags: set[int] = set()
    for values in tags_by_name.values():
        tags.update(int(tag) for tag in values)
    return sorted(tags)


def _add_component_volume_narrow_span_fields(
    gmsh: Any,
    *,
    n_resolve: int,
    lower_size: float,
    upper_size: float,
    component_volume_tags: dict[str, list[int]] | None,
) -> list[int]:
    volume_tags = _flatten_unique_tags(component_volume_tags)
    if not volume_tags:
        return []

    fields: list[int] = []
    for volume_tag in volume_tags:
        try:
            bbox = gmsh.model.getBoundingBox(3, int(volume_tag))
        except AttributeError:
            return []
        except Exception:
            continue
        if len(bbox) != 6:
            continue
        spans = [
            float(bbox[3]) - float(bbox[0]),
            float(bbox[4]) - float(bbox[1]),
            float(bbox[5]) - float(bbox[2]),
        ]
        positive_spans = [
            span for span in spans if np.isfinite(span) and span > 0.0
        ]
        if not positive_spans:
            continue
        target = max(lower_size, min(upper_size, min(positive_spans) / float(n_resolve)))
        if target >= upper_size:
            continue
        field_id = gmsh.model.mesh.field.add("Constant")
        gmsh.model.mesh.field.setNumbers(field_id, "VolumesList", [int(volume_tag)])
        gmsh.model.mesh.field.setNumber(field_id, "VIn", target)
        gmsh.model.mesh.field.setNumber(field_id, "VOut", upper_size)
        gmsh.model.mesh.field.setNumber(field_id, "IncludeBoundary", 1)
        gmsh.model.mesh.field.setNumber(field_id, "IncludeEmbedded", 1)
        fields.append(field_id)
    return fields


def _sample_surface_curvature_radius(
    gmsh: Any,
    surface_tag: int,
    *,
    samples_per_axis: int,
) -> float | None:
    try:
        bounds_min, bounds_max = gmsh.model.getParametrizationBounds(2, int(surface_tag))
    except AttributeError:
        raise
    except Exception:
        return None

    if len(bounds_min) < 2 or len(bounds_max) < 2:
        return None
    u_min, v_min = float(bounds_min[0]), float(bounds_min[1])
    u_max, v_max = float(bounds_max[0]), float(bounds_max[1])
    if not all(np.isfinite(value) for value in (u_min, v_min, u_max, v_max)):
        return None
    if u_max <= u_min or v_max <= v_min:
        return None

    sample_count = max(1, min(int(samples_per_axis), 5))
    fractions = [(index + 1.0) / (sample_count + 1.0) for index in range(sample_count)]
    parametric_coords: list[float] = []
    for u_fraction in fractions:
        u_value = u_min + (u_max - u_min) * u_fraction
        for v_fraction in fractions:
            v_value = v_min + (v_max - v_min) * v_fraction
            parametric_coords.extend([u_value, v_value])

    try:
        curvatures = gmsh.model.getCurvature(2, int(surface_tag), parametric_coords)
    except AttributeError:
        raise
    except Exception:
        return None

    finite_curvatures = [
        abs(float(curvature))
        for curvature in curvatures
        if np.isfinite(float(curvature)) and abs(float(curvature)) > 0.0
    ]
    if not finite_curvatures:
        return None
    max_curvature = max(finite_curvatures)
    if max_curvature <= 0.0:
        return None
    return 1.0 / max_curvature


def _curvature_limited_surfaces(
    gmsh: Any,
    surface_tags: Sequence[int],
    *,
    curvature_factor: float,
    hmax_scaled: float,
    hscale: float,
    samples_per_axis: int,
) -> tuple[list[int], float | None] | None:
    target_surfaces: list[int] = []
    target_min: float | None = None
    for surface_tag in surface_tags:
        try:
            radius_scaled = _sample_surface_curvature_radius(
                gmsh,
                int(surface_tag),
                samples_per_axis=samples_per_axis,
            )
        except AttributeError:
            return None
        if radius_scaled is None:
            continue
        if hscale <= 0.0:
            continue
        target = float(curvature_factor) * (radius_scaled / hscale)
        if target * hscale >= hmax_scaled:
            continue
        target_surfaces.append(int(surface_tag))
        target_min = target if target_min is None else min(target_min, target)
    return target_surfaces, target_min


def _add_curvature_surface_field(
    gmsh: Any,
    curvature_samples: int,
    hmax: float,
    hscale: float = 1.0,
    *,
    hmin: float | None = None,
    curvature_factor: object = None,
    component_surface_tags: dict[str, list[int]] | None = None,
) -> int | None:
    """Add an explicit surface-near field for rounded-feature refinement.

    Gmsh's global ``MeshSizeFromCurvature`` works well on native CAD in simple
    cases, but shared-domain Fullmag meshes often pass through recovered STL or
    fragmented component surfaces.  In those paths the global option can be too
    weak to survive the background-field stack, producing a visually uniform
    mesh even when the user requested curvature refinement.  This field keeps
    the same public control but turns it into a local ``Distance -> Threshold``
    constraint around recovered object surfaces.
    """
    if curvature_samples < 1:
        return None

    if component_surface_tags:
        surf_tags: list[int] = []
        for tags in component_surface_tags.values():
            surf_tags.extend(int(tag) for tag in tags)
        if not surf_tags:
            return None
    else:
        surfaces = gmsh.model.getEntities(2)
        if not surfaces:
            return None
        surf_tags = [int(tag) for _, tag in surfaces]

    target_surfaces = surf_tags
    target_min: float | None = None
    if curvature_factor is not None:
        try:
            factor_value = float(curvature_factor)
        except (TypeError, ValueError):
            factor_value = 0.0
        if factor_value > 0.0:
            limited = _curvature_limited_surfaces(
                gmsh,
                surf_tags,
                curvature_factor=factor_value,
                hmax_scaled=float(hmax) * hscale,
                hscale=hscale,
                samples_per_axis=max(1, min(int(curvature_samples), 5)),
            )
            if limited is not None:
                target_surfaces, target_min = limited
                if not target_surfaces or target_min is None:
                    return None

    if target_min is None:
        target_min = hmax / float(max(curvature_samples, 1))
    target_min = max(target_min, hmax * 0.05)
    if hmin is not None and hmin > 0.0:
        target_min = max(target_min, float(hmin))
    if target_min >= hmax:
        return None

    # Keep the influence local.  The global SmoothRatio / transition fields
    # handle far-field grading; this field only makes rounded surfaces visible
    # to the background-field stack.
    influence = min(hmax, max(target_min * 3.0, hmax * 0.25))
    return _add_surface_threshold_field(
        gmsh,
        surface_tags=target_surfaces,
        size_min=target_min,
        size_max=hmax,
        dist_min=0.0,
        dist_max=influence,
        sampling=max(20, int(curvature_samples)),
        hscale=hscale,
    )


def _add_boundary_layer_field(
    gmsh: Any,
    *,
    count: int,
    thickness: float,
    stretching: float,
    target_surface_tags: Sequence[int] | None = None,
    target_curve_tags: Sequence[int] | None = None,
    hscale: float = 1.0,
    far_size: float | None = None,
) -> BoundaryLayerResult:
    """Add a boundary-layer near-wall refinement field.

    Uses explicit target surfaces/curves as the seeding boundary.  A missing
    target selector is ignored instead of silently applying to the whole model.
    Gmsh's native ``BoundaryLayer`` field is 2D-only and crashes ``generate(3)``
    when 3D volumes are present; on 3D solid models this helper builds a graded
    ``Distance`` + ``Threshold`` near-wall background size field instead and
    reports ``status="degraded"`` so ``_apply_mesh_options`` composes it cleanly.

    Args:
        gmsh: Active Gmsh Python module.
        count: Number of boundary-layer element layers.
        thickness: Target first-layer thickness in SI meters (scaled by *hscale*
            into active Gmsh coordinates).
        stretching: Growth ratio between successive layers (e.g. 1.2–1.5).
        hscale: Coordinate scale factor (1 for SI meshes; SCALE for µm meshes).
        far_size: Outer background size in active Gmsh coordinates so the 3D
            threshold relaxes cleanly back to the domain mesh target.

    Returns:
        Boundary-layer realization status and the created field ID, if any.
    """
    if count < 1 or thickness <= 0.0:
        return BoundaryLayerResult(
            field_id=None,
            status="ignored",
            reason="boundary layer count and thickness must be positive",
        )

    surf_tags = [int(tag) for tag in (target_surface_tags or [])]
    curve_tags = [int(tag) for tag in (target_curve_tags or [])]
    if not surf_tags and not curve_tags:
        return BoundaryLayerResult(
            field_id=None,
            status="ignored",
            reason="no explicit boundary-layer target surfaces or curves were provided",
        )

    h_first = float(thickness) * hscale
    ratio = float(stretching) if stretching > 0.0 else 1.2
    try:
        has_3d_volumes = bool(gmsh.model.getEntities(3))
    except Exception:  # noqa: BLE001
        has_3d_volumes = False

    if has_3d_volumes:
        # Gmsh's native BoundaryLayer field supports 2D meshes only ("Only 2D
        # Boundary Layers are supported"). Realize 3D near-wall grading via a
        # localized Distance + Threshold background field.
        dist_fid = gmsh.model.mesh.field.add("Distance")
        if surf_tags:
            gmsh.model.mesh.field.setNumbers(dist_fid, "SurfacesList", surf_tags)
        if curve_tags:
            gmsh.model.mesh.field.setNumbers(dist_fid, "CurvesList", curve_tags)
        gmsh.model.mesh.field.setNumber(dist_fid, "Sampling", 40)

        total_thickness = h_first * sum(ratio**k for k in range(int(count)))
        dist_max = max(total_thickness, h_first * max(int(count), 1))
        outer_size = max(
            float(far_size) if (far_size is not None and float(far_size) > 0.0) else 0.0,
            h_first * (ratio ** int(count)),
            h_first * 1.5,
        )
        thresh_fid = gmsh.model.mesh.field.add("Threshold")
        gmsh.model.mesh.field.setNumber(thresh_fid, "InField", dist_fid)
        gmsh.model.mesh.field.setNumber(thresh_fid, "SizeMin", h_first)
        gmsh.model.mesh.field.setNumber(thresh_fid, "SizeMax", outer_size)
        gmsh.model.mesh.field.setNumber(thresh_fid, "DistMin", 0.0)
        gmsh.model.mesh.field.setNumber(thresh_fid, "DistMax", dist_max)
        return BoundaryLayerResult(
            field_id=thresh_fid,
            status="degraded",
            reason=(
                "Gmsh native BoundaryLayer is 2D-only; realized as 3D graded "
                "Distance+Threshold near-wall background size field"
            ),
        )

    fid = gmsh.model.mesh.field.add("BoundaryLayer")
    if surf_tags:
        try:
            boundary = gmsh.model.getBoundary(
                [(2, tag) for tag in surf_tags],
                oriented=False,
                recursive=False,
            )
            curve_tags = sorted(
                set(curve_tags) | {int(tag) for dim, tag in boundary if int(dim) == 1}
            )
        except Exception as exc:
            return BoundaryLayerResult(
                field_id=fid,
                status="ignored",
                reason=f"surface boundary-layer targets could not be converted to curves: {exc}",
            )
    if curve_tags:
        gmsh.model.mesh.field.setNumbers(fid, "CurvesList", curve_tags)
    gmsh.model.mesh.field.setNumber(fid, "hwall_n", h_first)
    gmsh.model.mesh.field.setNumber(fid, "thickness", h_first)
    gmsh.model.mesh.field.setNumber(fid, "ratio", ratio)
    gmsh.model.mesh.field.setNumber(fid, "NbLayers", int(count))
    try:
        gmsh.model.mesh.field.setAsBoundaryLayer(fid)
    except Exception as exc:
        return BoundaryLayerResult(
            field_id=fid,
            status="degraded",
            reason=f"setAsBoundaryLayer unavailable: {exc}",
        )
    return BoundaryLayerResult(field_id=fid, status="applied")


def _match_surfaces_within_bounds(
    gmsh: Any,
    bounds_min: Sequence[float],
    bounds_max: Sequence[float],
    *,
    padding: float = 0.0,
) -> list[int]:
    target_min = np.asarray(bounds_min, dtype=np.float64) - float(padding)
    target_max = np.asarray(bounds_max, dtype=np.float64) + float(padding)
    matched: list[tuple[tuple[float, ...], int]] = []
    for _dim, surf_tag in gmsh.model.getEntities(2):
        bb = np.asarray(gmsh.model.getBoundingBox(2, surf_tag), dtype=np.float64)
        surf_min = bb[:3]
        surf_max = bb[3:]
        if np.all(surf_min >= target_min) and np.all(surf_max <= target_max):
            # Gmsh entity iteration order is not a stable API contract.  Keep
            # all matching surfaces (the field is a min-envelope), but sort
            # by the complete bounding box and tag so equal-distance/tie
            # surfaces produce the same field input on every run.
            matched.append((tuple(float(value) for value in bb.tolist()), int(surf_tag)))
    matched.sort(key=lambda item: (item[0], item[1]))
    return [tag for _bbox, tag in matched]


def _resolve_tags_from_aliases(
    geometry_name: str,
    tag_dict: dict[str, list[int]],
) -> list[int]:
    """Look up component tags by geometry_name, trying canonical aliases."""
    for alias in _geometry_name_aliases(geometry_name):
        tags = tag_dict.get(alias)
        if tags:
            return [int(tag) for tag in tags]
    return []


def _component_surface_tags_for_geometry(
    geometry_name: str,
    component_surface_tags: dict[str, list[int]] | None,
) -> list[int]:
    if not component_surface_tags:
        return []
    return _resolve_tags_from_aliases(geometry_name, component_surface_tags)


def _component_volume_tags_for_geometry(
    geometry_name: str,
    component_volume_tags: dict[str, list[int]] | None,
) -> list[int]:
    if not component_volume_tags:
        return []
    return _resolve_tags_from_aliases(geometry_name, component_volume_tags)


def _add_surface_threshold_field(
    gmsh: Any,
    *,
    surface_tags: Sequence[int],
    size_min: float,
    size_max: float,
    dist_min: float,
    dist_max: float,
    sampling: int = 20,
    hscale: float = 1.0,
    grading: str | None = None,
    growth_rate: object = None,
) -> int | None:
    normalized_surface_tags = [int(tag) for tag in surface_tags]
    if not normalized_surface_tags:
        return None

    return _add_entity_distance_threshold_field(
        gmsh,
        distance_list_key="SurfacesList",
        entity_tags=normalized_surface_tags,
        size_min=size_min,
        size_max=size_max,
        dist_min=dist_min,
        dist_max=dist_max,
        sampling=sampling,
        hscale=hscale,
        grading=grading,
        growth_rate=growth_rate,
    )


def _add_entity_distance_threshold_field(
    gmsh: Any,
    *,
    distance_list_key: str,
    entity_tags: Sequence[int],
    size_min: float,
    size_max: float,
    dist_min: float,
    dist_max: float,
    sampling: int = 20,
    hscale: float = 1.0,
    grading: str | None = None,
    growth_rate: object = None,
) -> int:
    f_dist = gmsh.model.mesh.field.add("Distance")
    normalized_entity_tags = sorted({int(tag) for tag in entity_tags})
    gmsh.model.mesh.field.setNumbers(f_dist, distance_list_key, normalized_entity_tags)
    gmsh.model.mesh.field.setNumber(f_dist, "Sampling", int(max(2, sampling)))

    size_min_scaled = float(size_min) * hscale
    size_max_scaled = float(size_max) * hscale
    dist_min_scaled = float(dist_min) * hscale
    grading_mode = str(grading or "").strip().lower()
    if (
        grading_mode == "geometric"
        and size_min_scaled > 0.0
        and size_max_scaled > size_min_scaled
        and float(dist_max) * hscale > dist_min_scaled
    ):
        span = float(dist_max) * hscale - dist_min_scaled
        f_math = gmsh.model.mesh.field.add("MathEval")
        expr = _geometric_size_profile_expression(
            size_min=size_min_scaled,
            size_max=size_max_scaled,
            ramp=f"(F{f_dist} - {dist_min_scaled}) / {span}",
            growth_rate=_coerce_growth_rate(growth_rate),
        )
        gmsh.model.mesh.field.setString(f_math, "F", expr)
        return f_math

    f_thresh = gmsh.model.mesh.field.add("Threshold")
    gmsh.model.mesh.field.setNumber(f_thresh, "InField", f_dist)
    gmsh.model.mesh.field.setNumber(f_thresh, "SizeMin", size_min_scaled)
    gmsh.model.mesh.field.setNumber(f_thresh, "SizeMax", size_max_scaled)
    gmsh.model.mesh.field.setNumber(f_thresh, "DistMin", dist_min_scaled)
    gmsh.model.mesh.field.setNumber(f_thresh, "DistMax", float(dist_max) * hscale)
    return f_thresh


def _add_component_surface_threshold_field(
    gmsh: Any,
    *,
    geometry_name: str,
    size_min: float,
    size_max: float,
    dist_min: float,
    dist_max: float,
    component_surface_tags: dict[str, list[int]] | None,
    sampling: int = 20,
    hscale: float = 1.0,
    grading: str | None = None,
    growth_rate: object = None,
) -> int | None:
    surf_tags = _component_surface_tags_for_geometry(geometry_name, component_surface_tags)
    if not surf_tags:
        emit_progress(
            f"Gmsh: warning - no recovered component surfaces for '{geometry_name}', skipping local surface threshold"
        )
        return None
    return _add_surface_threshold_field(
        gmsh,
        surface_tags=surf_tags,
        size_min=size_min,
        size_max=size_max,
        dist_min=dist_min,
        dist_max=dist_max,
        sampling=sampling,
        hscale=hscale,
        grading=grading,
        growth_rate=growth_rate,
    )


def _curve_tags_for_geometry(
    gmsh: Any,
    geometry_name: str,
    params: dict[str, Any],
    component_surface_tags: dict[str, list[int]] | None,
) -> list[int]:
    explicit_curve_tags = params.get("CurveTags")
    if isinstance(explicit_curve_tags, list) and explicit_curve_tags:
        return [int(tag) for tag in explicit_curve_tags]

    selector = params.get("Selector")
    if isinstance(selector, dict):
        mode = selector.get("mode")
        if mode not in {None, "all_boundary_curves"}:
            emit_progress(
                f"Gmsh: warning - unsupported edge selector {mode!r}; using all boundary curves"
            )

    surface_tags = _component_surface_tags_for_geometry(geometry_name, component_surface_tags)
    if not surface_tags:
        return []
    curve_tags: set[int] = set()
    for surface_tag in surface_tags:
        try:
            boundary = gmsh.model.getBoundary([(2, int(surface_tag))], oriented=False)
        except Exception:
            continue
        for dim, tag in boundary:
            if int(dim) == 1:
                curve_tags.add(abs(int(tag)))
    return sorted(curve_tags)


def _add_edge_distance_threshold_field(
    gmsh: Any,
    *,
    geometry_name: str,
    size_min: float,
    size_max: float,
    dist_min: float,
    dist_max: float,
    params: dict[str, Any],
    component_surface_tags: dict[str, list[int]] | None,
    sampling: int = 40,
    hscale: float = 1.0,
    grading: str | None = None,
    growth_rate: object = None,
) -> int | None:
    curve_params = dict(params)
    curve_params["Selector"] = {"mode": "all_boundary_curves"}
    curve_tags = _curve_tags_for_geometry(
        gmsh,
        geometry_name,
        curve_params,
        component_surface_tags,
    )
    if not curve_tags:
        emit_progress(
            f"Gmsh: warning - no recovered edge curves for '{geometry_name}', skipping edge distance field"
        )
        return None

    # Edge fields intentionally cross the conformal component/air interface:
    # restricting them to the magnetic volume leaves the neighboring air coarse
    # exactly where demag needs near-edge resolution.
    return _add_entity_distance_threshold_field(
        gmsh,
        distance_list_key="CurvesList",
        entity_tags=curve_tags,
        size_min=size_min,
        size_max=size_max,
        dist_min=dist_min,
        dist_max=dist_max,
        sampling=sampling,
        hscale=hscale,
        grading=grading if grading is not None else params.get("Grading"),
        growth_rate=growth_rate if growth_rate is not None else params.get("GrowthRate"),
    )


def _point_tags_for_geometry(
    gmsh: Any,
    geometry_name: str,
    params: dict[str, Any],
    component_surface_tags: dict[str, list[int]] | None,
) -> list[int]:
    explicit_point_tags = params.get("PointTags")
    if isinstance(explicit_point_tags, list) and explicit_point_tags:
        return [int(tag) for tag in explicit_point_tags]

    selector = params.get("Selector")
    if isinstance(selector, dict):
        mode = selector.get("mode")
        if mode not in {None, "all_boundary_curve_endpoints"}:
            emit_progress(
                f"Gmsh: warning - unsupported corner selector {mode!r}; using all boundary curve endpoints"
            )

    curve_params = dict(params)
    curve_params["Selector"] = {"mode": "all_boundary_curves"}
    curve_tags = _curve_tags_for_geometry(
        gmsh,
        geometry_name,
        curve_params,
        component_surface_tags,
    )
    if not curve_tags:
        return []

    point_tags: set[int] = set()
    for curve_tag in curve_tags:
        try:
            boundary = gmsh.model.getBoundary([(1, int(curve_tag))], oriented=False)
        except Exception:
            continue
        for dim, tag in boundary:
            if int(dim) == 0:
                point_tags.add(abs(int(tag)))
    return sorted(point_tags)


def _add_corner_distance_threshold_field(
    gmsh: Any,
    *,
    geometry_name: str,
    size_min: float,
    size_max: float,
    dist_min: float,
    dist_max: float,
    params: dict[str, Any],
    component_surface_tags: dict[str, list[int]] | None,
    sampling: int = 20,
    hscale: float = 1.0,
    grading: str | None = None,
    growth_rate: object = None,
) -> int | None:
    point_tags = _point_tags_for_geometry(
        gmsh,
        geometry_name,
        params,
        component_surface_tags,
    )
    if not point_tags:
        emit_progress(
            f"Gmsh: warning - no recovered corner points for '{geometry_name}', skipping corner distance field"
        )
        return None

    return _add_entity_distance_threshold_field(
        gmsh,
        distance_list_key="PointsList",
        entity_tags=point_tags,
        size_min=size_min,
        size_max=size_max,
        dist_min=dist_min,
        dist_max=dist_max,
        sampling=sampling,
        hscale=hscale,
        grading=grading if grading is not None else params.get("Grading"),
        growth_rate=growth_rate if growth_rate is not None else params.get("GrowthRate"),
    )


def _add_component_volume_constant_field(
    gmsh: Any,
    *,
    geometry_name: str,
    vin: float,
    vout: float,
    component_volume_tags: dict[str, list[int]] | None,
    hscale: float = 1.0,
) -> int | None:
    volume_tags = _component_volume_tags_for_geometry(geometry_name, component_volume_tags)
    if not volume_tags:
        emit_progress(
            f"Gmsh: warning - no recovered component volumes for '{geometry_name}', skipping local bulk refinement"
        )
        return None

    field_id = gmsh.model.mesh.field.add("Constant")
    gmsh.model.mesh.field.setNumbers(field_id, "VolumesList", volume_tags)
    gmsh.model.mesh.field.setNumber(field_id, "VIn", float(vin) * hscale)
    gmsh.model.mesh.field.setNumber(field_id, "VOut", float(vout) * hscale)
    gmsh.model.mesh.field.setNumber(field_id, "IncludeBoundary", 1)
    gmsh.model.mesh.field.setNumber(field_id, "IncludeEmbedded", 1)
    return field_id


def _add_component_restricted_box_field(
    gmsh: Any,
    *,
    geometry_name: str,
    vin: float,
    vout: float,
    xmin: float,
    xmax: float,
    ymin: float,
    ymax: float,
    zmin: float,
    zmax: float,
    component_volume_tags: dict[str, list[int]] | None,
    hscale: float = 1.0,
) -> int | None:
    volume_tags = _component_volume_tags_for_geometry(geometry_name, component_volume_tags)
    if not volume_tags:
        emit_progress(
            f"Gmsh: warning - no recovered component volumes for '{geometry_name}', skipping restricted sub-box refinement"
        )
        return None

    field_id = gmsh.model.mesh.field.add("Box")
    gmsh.model.mesh.field.setNumber(field_id, "VIn", float(vin) * hscale)
    gmsh.model.mesh.field.setNumber(field_id, "VOut", float(vout) * hscale)
    gmsh.model.mesh.field.setNumber(field_id, "XMin", float(xmin) * hscale)
    gmsh.model.mesh.field.setNumber(field_id, "XMax", float(xmax) * hscale)
    gmsh.model.mesh.field.setNumber(field_id, "YMin", float(ymin) * hscale)
    gmsh.model.mesh.field.setNumber(field_id, "YMax", float(ymax) * hscale)
    gmsh.model.mesh.field.setNumber(field_id, "ZMin", float(zmin) * hscale)
    gmsh.model.mesh.field.setNumber(field_id, "ZMax", float(zmax) * hscale)

    restricted = gmsh.model.mesh.field.add("Restrict")
    gmsh.model.mesh.field.setNumber(restricted, "InField", field_id)
    gmsh.model.mesh.field.setNumbers(restricted, "VolumesList", volume_tags)
    return restricted


def _add_component_restricted_rectangular_perimeter_field(
    gmsh: Any,
    *,
    geometry_name: str,
    vin: float,
    vout: float,
    extent: float,
    mode: str,
    axis_a: int,
    axis_b: int,
    xmin: float,
    xmax: float,
    ymin: float,
    ymax: float,
    zmin: float,
    zmax: float,
    component_volume_tags: dict[str, list[int]] | None,
    hscale: float = 1.0,
) -> int | None:
    volume_tags = _component_volume_tags_for_geometry(geometry_name, component_volume_tags)
    if not volume_tags:
        emit_progress(
            f"Gmsh: warning - no recovered component volumes for '{geometry_name}', skipping rectangular perimeter refinement"
        )
        return None

    if extent <= 0.0:
        return None
    axes = ("x", "y", "z")
    bounds_min = [float(xmin) * hscale, float(ymin) * hscale, float(zmin) * hscale]
    bounds_max = [float(xmax) * hscale, float(ymax) * hscale, float(zmax) * hscale]
    try:
        coord_a = axes[int(axis_a)]
        coord_b = axes[int(axis_b)]
        min_a = bounds_min[int(axis_a)]
        max_a = bounds_max[int(axis_a)]
        min_b = bounds_min[int(axis_b)]
        max_b = bounds_max[int(axis_b)]
    except (IndexError, ValueError):
        emit_progress(
            f"Gmsh: warning - invalid rectangular perimeter axes for '{geometry_name}', skipping"
        )
        return None

    da = (
        f"Min({coord_a} - {_math_atom(min_a)}, "
        f"{_math_atom(max_a)} - {coord_a})"
    )
    db = (
        f"Min({coord_b} - {_math_atom(min_b)}, "
        f"{_math_atom(max_b)} - {coord_b})"
    )
    normalized_mode = str(mode).strip().lower()
    if normalized_mode == "corner":
        metric = f"Max({da}, {db})"
    elif normalized_mode == "edge":
        metric = f"Min({da}, {db})"
    else:
        emit_progress(
            f"Gmsh: warning - invalid rectangular perimeter mode {mode!r} for '{geometry_name}', skipping"
        )
        return None

    extent_scaled = float(extent) * hscale
    ramp = f"Min(Max(({metric}) / {_math_number(extent_scaled)}, 0), 1)"
    vin_scaled = float(vin) * hscale
    vout_scaled = float(vout) * hscale
    expr = (
        f"{_math_number(vin_scaled)} + "
        f"({_math_number(vout_scaled)} - {_math_number(vin_scaled)}) * {ramp}"
    )

    field_id = gmsh.model.mesh.field.add("MathEval")
    gmsh.model.mesh.field.setString(field_id, "F", expr)
    restricted = gmsh.model.mesh.field.add("Restrict")
    gmsh.model.mesh.field.setNumber(restricted, "InField", field_id)
    gmsh.model.mesh.field.setNumbers(restricted, "VolumesList", volume_tags)
    return restricted


def _finite_cylinder_field(
    gmsh: Any,
    *,
    center: Sequence[float],
    axis: Sequence[float],
    radius: float,
    height: float,
    vin: float,
    vout: float,
) -> int:
    """Intersect opposed axial cuts. All dimensions are in Gmsh model units."""
    if len(axis) != 3 or len(center) != 3:
        raise ValueError("cylinder field requires a 3D center and axis")
    norm = math.hypot(*axis)
    if not all(math.isfinite(v) and v > 0. for v in (norm, radius, height)):
        raise ValueError("cylinder field requires finite positive radius, height and axis length")
    direction = [height * (value / norm) for value in axis]
    fields = gmsh.model.mesh.field
    caps = []
    for sign in (1, -1):
        cylinder = fields.add("Cylinder")
        for key, value in (("VIn", vin), ("VOut", vout), ("Radius", radius)):
            fields.setNumber(cylinder, key, value)
        for key, coord, extent in zip("XYZ", center, direction):
            fields.setNumber(cylinder, key + "Center", coord - sign * extent / 2)
            fields.setNumber(cylinder, key + "Axis", sign * extent)
        caps.append(cylinder)
    # Upper targets have a large neutral outside value, lower limits have zero.
    result = fields.add("Max" if vout > vin else "Min")
    fields.setNumbers(result, "FieldsList", caps)
    return result


def _add_component_restricted_cylinder_field(
    gmsh: Any,
    *,
    geometry_name: str,
    vin: float,
    vout: float,
    radius: float,
    xcenter: float,
    ycenter: float,
    zcenter: float,
    component_volume_tags: dict[str, list[int]] | None,
    axis: Sequence[float] = (0.0, 0.0, 1.0),
    height: float | None = None,
    hscale: float = 1.0,
) -> int | None:
    volume_tags = _component_volume_tags_for_geometry(geometry_name, component_volume_tags)
    if not volume_tags:
        emit_progress(
            f"Gmsh: warning - no recovered component volumes for '{geometry_name}', skipping restricted cylinder refinement"
        )
        return None

    center = [v * hscale for v in (xcenter, ycenter, zcenter)]
    if height is not None:
        field_id = _finite_cylinder_field(
            gmsh, center=center, axis=axis, radius=radius * hscale,
            height=height * hscale, vin=vin * hscale, vout=vout * hscale,
        )
    else:
        # Legacy radial fields have no finite region height.
        field_id = gmsh.model.mesh.field.add("Cylinder")
        for key, value in (("VIn", vin), ("VOut", vout), ("Radius", radius)):
            gmsh.model.mesh.field.setNumber(field_id, key, value * hscale)
        for key, coord, component in zip("XYZ", center, axis):
            gmsh.model.mesh.field.setNumber(field_id, key + "Center", coord)
            gmsh.model.mesh.field.setNumber(field_id, key + "Axis", float(component))

    restricted = gmsh.model.mesh.field.add("Restrict")
    gmsh.model.mesh.field.setNumber(restricted, "InField", field_id)
    gmsh.model.mesh.field.setNumbers(restricted, "VolumesList", volume_tags)
    return restricted


def _add_component_restricted_sphere_field(
    gmsh: Any,
    *,
    geometry_name: str,
    vin: float,
    vout: float,
    radius: float,
    xcenter: float,
    ycenter: float,
    zcenter: float,
    component_volume_tags: dict[str, list[int]] | None,
    hscale: float = 1.0,
) -> int | None:
    volume_tags = _component_volume_tags_for_geometry(geometry_name, component_volume_tags)
    if not volume_tags:
        emit_progress(
            f"Gmsh: warning - no recovered component volumes for '{geometry_name}', skipping restricted sphere refinement"
        )
        return None

    field_id = gmsh.model.mesh.field.add("Ball")
    gmsh.model.mesh.field.setNumber(field_id, "VIn", float(vin) * hscale)
    gmsh.model.mesh.field.setNumber(field_id, "VOut", float(vout) * hscale)
    gmsh.model.mesh.field.setNumber(field_id, "Radius", float(radius) * hscale)
    gmsh.model.mesh.field.setNumber(field_id, "XCenter", float(xcenter) * hscale)
    gmsh.model.mesh.field.setNumber(field_id, "YCenter", float(ycenter) * hscale)
    gmsh.model.mesh.field.setNumber(field_id, "ZCenter", float(zcenter) * hscale)

    restricted = gmsh.model.mesh.field.add("Restrict")
    gmsh.model.mesh.field.setNumber(restricted, "InField", field_id)
    gmsh.model.mesh.field.setNumbers(restricted, "VolumesList", volume_tags)
    return restricted


def _add_component_restricted_matheval_field(
    gmsh: Any,
    *,
    geometry_name: str,
    expr: str,
    component_volume_tags: dict[str, list[int]] | None,
) -> int | None:
    volume_tags = _component_volume_tags_for_geometry(geometry_name, component_volume_tags)
    if not volume_tags:
        emit_progress(
            f"Gmsh: warning - no recovered component volumes for '{geometry_name}', skipping restricted MathEval refinement"
        )
        return None

    field_id = gmsh.model.mesh.field.add("MathEval")
    gmsh.model.mesh.field.setString(field_id, "F", expr)

    restricted = gmsh.model.mesh.field.add("Restrict")
    gmsh.model.mesh.field.setNumber(restricted, "InField", field_id)
    gmsh.model.mesh.field.setNumbers(restricted, "VolumesList", volume_tags)
    return restricted


def _add_bounds_surface_threshold_field(
    gmsh: Any,
    *,
    bounds_min: Sequence[float],
    bounds_max: Sequence[float],
    size_min: float,
    size_max: float,
    dist_min: float,
    dist_max: float,
    sampling: int = 20,
    match_padding: float = 0.0,
    hscale: float = 1.0,
    grading: str | None = None,
    growth_rate: object = None,
) -> int | None:
    scaled_bounds_min = [float(v) * hscale for v in bounds_min]
    scaled_bounds_max = [float(v) * hscale for v in bounds_max]
    scaled_padding = float(match_padding) * hscale
    surf_tags = _match_surfaces_within_bounds(
        gmsh,
        scaled_bounds_min,
        scaled_bounds_max,
        padding=scaled_padding,
    )
    if not surf_tags:
        emit_progress(
            "Gmsh: warning - bounds-based surface threshold matched no surfaces; skipping local refinement field"
        )
        return None

    return _add_surface_threshold_field(
        gmsh,
        surface_tags=surf_tags,
        size_min=size_min,
        size_max=size_max,
        dist_min=dist_min,
        dist_max=dist_max,
        sampling=sampling,
        hscale=hscale,
        grading=grading,
        growth_rate=growth_rate,
    )


def _math_number(value: float) -> str:
    return f"{float(value):.17g}"


def _math_atom(value: float) -> str:
    return f"({_math_number(value)})"


def _box_outside_distance_expression(bounds_min: Sequence[float], bounds_max: Sequence[float]) -> str:
    xmin, ymin, zmin = (_math_atom(value) for value in bounds_min)
    xmax, ymax, zmax = (_math_atom(value) for value in bounds_max)
    dx = f"Max(Max({xmin} - x, 0), x - {xmax})"
    dy = f"Max(Max({ymin} - y, 0), y - {ymax})"
    dz = f"Max(Max({zmin} - z, 0), z - {zmax})"
    return f"Sqrt(({dx}) * ({dx}) + ({dy}) * ({dy}) + ({dz}) * ({dz}))"


def _max_expression(expressions: Sequence[str]) -> str:
    result = expressions[0]
    for expression in expressions[1:]:
        result = f"Max({result}, {expression})"
    return result


def _box_airbox_boundary_ramp_expression(
    bounds_min: Sequence[float],
    bounds_max: Sequence[float],
    airbox_bounds_min: Sequence[float],
    airbox_bounds_max: Sequence[float],
    dist_min: float,
) -> str | None:
    coords = ("x", "y", "z")
    terms: list[str] = []
    dist_min_text = _math_number(dist_min)
    for axis, coord in enumerate(coords):
        inner_min = float(bounds_min[axis])
        inner_max = float(bounds_max[axis])
        outer_min = float(airbox_bounds_min[axis])
        outer_max = float(airbox_bounds_max[axis])

        lower_gap = inner_min - outer_min
        if lower_gap > dist_min:
            delta = f"Max({_math_atom(inner_min)} - {coord}, 0)"
            terms.append(
                f"Min(Max(({delta} - {dist_min_text}) / "
                f"{_math_number(lower_gap - dist_min)}, 0), 1)"
            )

        upper_gap = outer_max - inner_max
        if upper_gap > dist_min:
            delta = f"Max({coord} - {_math_atom(inner_max)}, 0)"
            terms.append(
                f"Min(Max(({delta} - {dist_min_text}) / "
                f"{_math_number(upper_gap - dist_min)}, 0), 1)"
            )

    if not terms:
        return None
    return _max_expression(terms)


def _add_axis_aligned_box_distance_threshold_field(
    gmsh: Any,
    *,
    bounds_min: Sequence[float],
    bounds_max: Sequence[float],
    size_min: float,
    size_max: float,
    dist_min: float,
    dist_max: float,
    hscale: float = 1.0,
    grading: str | None = None,
    growth_rate: object = None,
    airbox_bounds_min: Sequence[float] | None = None,
    airbox_bounds_max: Sequence[float] | None = None,
) -> int | None:
    scaled_bounds_min = [float(value) * hscale for value in bounds_min]
    scaled_bounds_max = [float(value) * hscale for value in bounds_max]
    size_min_scaled = float(size_min) * hscale
    size_max_scaled = float(size_max) * hscale
    dist_min_scaled = float(dist_min) * hscale
    dist_max_scaled = float(dist_max) * hscale
    if dist_max_scaled <= dist_min_scaled:
        emit_progress(
            "Gmsh: warning - analytic box distance threshold has non-positive distance span; skipping"
        )
        return None

    ramp = None
    if airbox_bounds_min is not None and airbox_bounds_max is not None:
        scaled_airbox_bounds_min = [float(value) * hscale for value in airbox_bounds_min]
        scaled_airbox_bounds_max = [float(value) * hscale for value in airbox_bounds_max]
        ramp = _box_airbox_boundary_ramp_expression(
            scaled_bounds_min,
            scaled_bounds_max,
            scaled_airbox_bounds_min,
            scaled_airbox_bounds_max,
            dist_min_scaled,
        )
    if ramp is None:
        distance = _box_outside_distance_expression(scaled_bounds_min, scaled_bounds_max)
        span = dist_max_scaled - dist_min_scaled
        ramp = (
            f"Min(Max(({distance} - {_math_number(dist_min_scaled)}) / "
            f"{_math_number(span)}, 0), 1)"
        )
    grading_mode = str(grading or "").strip().lower()
    if (
        grading_mode == "geometric"
        and size_min_scaled > 0.0
        and size_max_scaled > size_min_scaled
    ):
        expr = _geometric_size_profile_expression(
            size_min=size_min_scaled,
            size_max=size_max_scaled,
            ramp=ramp,
            growth_rate=_coerce_growth_rate(growth_rate),
        )
    else:
        expr = (
            f"{_math_number(size_min_scaled)} + "
            f"({_math_number(size_max_scaled)} - {_math_number(size_min_scaled)}) * {ramp}"
        )

    field_id = gmsh.model.mesh.field.add("MathEval")
    gmsh.model.mesh.field.setString(field_id, "F", expr)
    return field_id


def _configure_mesh_size_fields(
    gmsh: Any,
    fields: list[dict[str, Any]],
    hscale: float = 1.0,
    extra_field_ids: list[int] | None = None,
    lower_bound_field_ids: list[int] | None = None,
    component_volume_tags: dict[str, list[int]] | None = None,
    component_surface_tags: dict[str, list[int]] | None = None,
    lower_bound_fields: list[dict[str, Any]] | None = None,
    default_upper_size: float | None = None,
    set_background: bool = True,
    ball_centers: dict[int, tuple[int, ...]] | None = None,
    minimum_fields: list[int] | None = None,
) -> int | None:
    """Configure Gmsh mesh size fields from JSON-serializable configs.

    Returns the id of the composed size field, or None when nothing was
    configured.  ``set_background=False`` builds the composition without
    installing it as the background mesh (used for auxiliary cap fields).

    Each field config dict has:
        {"kind": "Box", "params": {"VIn": ..., "VOut": ..., ...}}

    Size values (VIn, VOut, hMin, hMax, SizeMin, SizeMax, Radius, etc.)
    are automatically scaled by ``hscale`` when the parameter name
    contains a size-like keyword.
    """
    _SIZE_PARAMS = {
        "vin", "vout", "hmin", "hmax", "hbulk",
        "sizemin", "sizemax", "distmin", "distmax",
        "radius", "thickness",
        "xmin", "xmax", "ymin", "ymax", "zmin", "zmax",
        "xcenter", "ycenter", "zcenter",
        "sizeminnormal", "sizemintangent",
        "sizemaxnormal", "sizemaxtangent",
    }
    _METADATA_PARAMS = {"Source"}

    field_ids = []
    resolved_lower_bound_field_ids = list(lower_bound_field_ids or [])

    def _mark_field(
        config: dict[str, Any],
        *,
        status: str,
        reason: str | None = None,
        field_id: int | None = None,
    ) -> None:
        config["_gmsh_status"] = status
        if reason is not None:
            config["_gmsh_reason"] = reason
        if field_id is not None:
            config["_gmsh_field_id"] = int(field_id)

    def _required_owner_volumes(config: dict[str, Any], geometry_name: object) -> list[int]:
        if not isinstance(geometry_name, str) or not geometry_name.strip():
            reason = "mesh_lower_bound_owner_binding_missing: GeometryName is required"
            _mark_field(config, status="rejected", reason=reason)
            raise ValueError(reason)
        volume_tags = _component_volume_tags_for_geometry(
            geometry_name,
            component_volume_tags,
        )
        if not volume_tags:
            reason = (
                "mesh_lower_bound_owner_binding_missing: "
                f"no exact component volumes for geometry='{geometry_name}'"
            )
            _mark_field(config, status="rejected", reason=reason)
            raise ValueError(reason)
        return volume_tags

    def _add_component_volume_lower_bound(config: dict[str, Any]) -> int:
        params = config.get("params", {})
        if not isinstance(params, dict):
            raise ValueError("mesh_lower_bound_field_invalid: params must be an object")
        geometry_name = params.get("GeometryName")
        volume_tags = _required_owner_volumes(config, geometry_name)
        size = float(params["MinimumElementSize"]) * hscale
        field_id = gmsh.model.mesh.field.add("Constant")
        gmsh.model.mesh.field.setNumbers(field_id, "VolumesList", volume_tags)
        gmsh.model.mesh.field.setNumber(field_id, "VIn", size)
        # Constant fields use VOut outside VolumesList.  Zero is the neutral
        # value for the later Max(lower) composition.
        gmsh.model.mesh.field.setNumber(field_id, "VOut", 0.0)
        return field_id

    def _add_component_region_lower_bound(config: dict[str, Any]) -> int:
        params = config.get("params", {})
        if not isinstance(params, dict):
            raise ValueError("mesh_lower_bound_field_invalid: params must be an object")
        geometry_name = params.get("GeometryName")
        volume_tags = _required_owner_volumes(config, geometry_name)
        shape_kind = params.get("ShapeKind")
        size = float(params["MinimumElementSize"]) * hscale
        center = [float(value) * hscale for value in params.get("Center", [])]
        if len(center) != 3:
            raise ValueError("mesh_lower_bound_shape_unsupported: region center must be 3D")

        if shape_kind == "box":
            box_size = [float(value) * hscale for value in params.get("Size", [])]
            if len(box_size) != 3:
                raise ValueError("mesh_lower_bound_shape_unsupported: box size must be 3D")
            shape_field = gmsh.model.mesh.field.add("Box")
            gmsh.model.mesh.field.setNumber(shape_field, "VIn", size)
            gmsh.model.mesh.field.setNumber(shape_field, "VOut", 0.0)
            for axis, name in enumerate(("X", "Y", "Z")):
                half_size = 0.5 * box_size[axis]
                gmsh.model.mesh.field.setNumber(
                    shape_field, f"{name}Min", center[axis] - half_size
                )
                gmsh.model.mesh.field.setNumber(
                    shape_field, f"{name}Max", center[axis] + half_size
                )
        elif shape_kind == "cylinder":
            shape_field = _finite_cylinder_field(
                gmsh, center=center, axis=params.get("Axis", (0., 0., 1.)),
                radius=float(params["Radius"]) * hscale, height=float(params["Height"]) * hscale,
                vin=size, vout=0.,
            )
        elif shape_kind == "sphere":
            shape_field = gmsh.model.mesh.field.add("Ball")
            gmsh.model.mesh.field.setNumber(shape_field, "VIn", size)
            gmsh.model.mesh.field.setNumber(shape_field, "VOut", 0.0)
            gmsh.model.mesh.field.setNumber(shape_field, "Radius", float(params["Radius"]) * hscale)
            gmsh.model.mesh.field.setNumber(shape_field, "XCenter", center[0])
            gmsh.model.mesh.field.setNumber(shape_field, "YCenter", center[1])
            gmsh.model.mesh.field.setNumber(shape_field, "ZCenter", center[2])
        else:
            region_id = params.get("RegionId", "<unknown>")
            reason = (
                "mesh_lower_bound_shape_unsupported: "
                f"region='{region_id}' shape_kind='{shape_kind}'"
            )
            _mark_field(config, status="rejected", reason=reason)
            raise ValueError(reason)

        # A scoped lower field must be zero outside both its geometric core and
        # its exact owner volumes. Restrict's large outside value is unsuitable
        # for Max(lower), so combine zero-outside shape and volume-mask fields.
        owner_mask = gmsh.model.mesh.field.add("Constant")
        gmsh.model.mesh.field.setNumbers(owner_mask, "VolumesList", volume_tags)
        gmsh.model.mesh.field.setNumber(owner_mask, "VIn", 1.0)
        gmsh.model.mesh.field.setNumber(owner_mask, "VOut", 0.0)
        scoped_field = gmsh.model.mesh.field.add("MathEval")
        expr = (
            f"Min(F{shape_field}, "
            f"{_math_number(size)}*F{owner_mask})"
        )
        gmsh.model.mesh.field.setString(scoped_field, "F", expr)
        return scoped_field

    shared_fields: dict[int, int] = {}
    for config in fields:
        if config.get("kind") == "CadSelection":
            raise ValueError("CAD sizing requires the shared conformal OCC mesh")
        if config.get("kind") == "LocalRule":
            if config.get("_gmsh_status") == "skipped" and config.get("rule_id"):
                continue
            raise ValueError("unresolved local mesh rule requires an object owner")
        if config.get("kind") == "LocalZone":
            from ._local_rules import install_local_zone

            centers = ball_centers.get(id(config)) if ball_centers else None
            if centers and centers[0] in shared_fields:
                _mark_field(config, status="applied", field_id=shared_fields[centers[0]])
                continue
            try:
                fid = install_local_zone(gmsh, config, hscale, component_volume_tags,
                                         component_surface_tags, centers=centers)
            except ValueError as exc:
                _mark_field(config, status="rejected", reason=str(exc))
                raise
            if fid is None:
                _mark_field(config, status="skipped", reason="not_adjacent")
                continue
            field_ids.append(fid)
            if centers:
                shared_fields[centers[0]] = fid
            _mark_field(config, status="applied", field_id=fid)
            continue
        validate_size_field_config(config)
        kind = config["kind"]
        params = config.get("params", {})
        if not isinstance(params, dict):
            continue
        if kind == "ComponentVolumeConstant":
            geometry_name = params.get("GeometryName")
            if not isinstance(geometry_name, str) or not geometry_name.strip():
                emit_progress("Gmsh: warning - ComponentVolumeConstant is missing GeometryName; skipping")
                _mark_field(config, status="ignored", reason="missing GeometryName")
                continue
            fid = _add_component_volume_constant_field(
                gmsh,
                geometry_name=geometry_name,
                vin=float(params.get("VIn")),
                vout=float(params.get("VOut", 1.0e22)),
                component_volume_tags=component_volume_tags,
                hscale=hscale,
            )
            if fid is not None:
                field_ids.append(fid)
                _mark_field(config, status="applied", field_id=fid)
            else:
                _mark_field(config, status="ignored", reason="no recovered component volumes")
            continue
        if kind == "ComponentRestrictedBox":
            geometry_name = params.get("GeometryName")
            if not isinstance(geometry_name, str) or not geometry_name.strip():
                emit_progress("Gmsh: warning - ComponentRestrictedBox is missing GeometryName; skipping")
                _mark_field(config, status="ignored", reason="missing GeometryName")
                continue
            fid = _add_component_restricted_box_field(
                gmsh,
                geometry_name=geometry_name,
                vin=float(params.get("VIn")),
                vout=float(params.get("VOut", 1.0e22)),
                xmin=float(params.get("XMin")),
                xmax=float(params.get("XMax")),
                ymin=float(params.get("YMin")),
                ymax=float(params.get("YMax")),
                zmin=float(params.get("ZMin")),
                zmax=float(params.get("ZMax")),
                component_volume_tags=component_volume_tags,
                hscale=hscale,
            )
            if fid is not None:
                field_ids.append(fid)
                _mark_field(config, status="applied", field_id=fid)
            else:
                _mark_field(config, status="ignored", reason="no recovered component volumes")
            continue
        if kind == "ComponentRestrictedRectangularPerimeter":
            geometry_name = params.get("GeometryName")
            if not isinstance(geometry_name, str) or not geometry_name.strip():
                emit_progress("Gmsh: warning - ComponentRestrictedRectangularPerimeter is missing GeometryName; skipping")
                _mark_field(config, status="ignored", reason="missing GeometryName")
                continue
            fid = _add_component_restricted_rectangular_perimeter_field(
                gmsh,
                geometry_name=geometry_name,
                vin=float(params.get("VIn")),
                vout=float(params.get("VOut", _NO_OP_FIELD_SIZE)),
                extent=float(params.get("Extent")),
                mode=str(params.get("Mode")),
                axis_a=int(params.get("AxisA")),
                axis_b=int(params.get("AxisB")),
                xmin=float(params.get("XMin")),
                xmax=float(params.get("XMax")),
                ymin=float(params.get("YMin")),
                ymax=float(params.get("YMax")),
                zmin=float(params.get("ZMin")),
                zmax=float(params.get("ZMax")),
                component_volume_tags=component_volume_tags,
                hscale=hscale,
            )
            if fid is not None:
                field_ids.append(fid)
                _mark_field(config, status="applied", field_id=fid)
            else:
                _mark_field(config, status="ignored", reason="no recovered component volumes")
            continue
        if kind == "ComponentRestrictedCylinder":
            geometry_name = params.get("GeometryName")
            if not isinstance(geometry_name, str) or not geometry_name.strip():
                emit_progress("Gmsh: warning - ComponentRestrictedCylinder is missing GeometryName; skipping")
                _mark_field(config, status="ignored", reason="missing GeometryName")
                continue
            fid = _add_component_restricted_cylinder_field(
                gmsh,
                geometry_name=geometry_name,
                vin=float(params.get("VIn")),
                vout=float(params.get("VOut", 1.0e22)),
                radius=float(params.get("Radius")),
                xcenter=float(params.get("XCenter")),
                ycenter=float(params.get("YCenter")),
                zcenter=float(params.get("ZCenter", 0.0)),
                component_volume_tags=component_volume_tags,
                axis=params.get("Axis", (0.0, 0.0, 1.0)),
                height=float(params["Height"]) if "Height" in params else None,
                hscale=hscale,
            )
            if fid is not None:
                field_ids.append(fid)
                _mark_field(config, status="applied", field_id=fid)
            else:
                _mark_field(config, status="ignored", reason="no recovered component volumes")
            continue
        if kind == "ComponentRestrictedSphere":
            geometry_name = params.get("GeometryName")
            if not isinstance(geometry_name, str) or not geometry_name.strip():
                emit_progress("Gmsh: warning - ComponentRestrictedSphere is missing GeometryName; skipping")
                _mark_field(config, status="ignored", reason="missing GeometryName")
                continue
            fid = _add_component_restricted_sphere_field(
                gmsh,
                geometry_name=geometry_name,
                vin=float(params.get("VIn")),
                vout=float(params.get("VOut", 1.0e22)),
                radius=float(params.get("Radius")),
                xcenter=float(params.get("XCenter")),
                ycenter=float(params.get("YCenter")),
                zcenter=float(params.get("ZCenter", 0.0)),
                component_volume_tags=component_volume_tags,
                hscale=hscale,
            )
            if fid is not None:
                field_ids.append(fid)
                _mark_field(config, status="applied", field_id=fid)
            else:
                _mark_field(config, status="ignored", reason="no recovered component volumes")
            continue
        if kind == "ComponentRestrictedMathEval":
            geometry_name = params.get("GeometryName")
            if not isinstance(geometry_name, str) or not geometry_name.strip():
                emit_progress("Gmsh: warning - ComponentRestrictedMathEval is missing GeometryName; skipping")
                _mark_field(config, status="ignored", reason="missing GeometryName")
                continue
            fid = _add_component_restricted_matheval_field(
                gmsh,
                geometry_name=geometry_name,
                expr=str(params.get("F")),
                component_volume_tags=component_volume_tags,
            )
            if fid is not None:
                field_ids.append(fid)
                _mark_field(config, status="applied", field_id=fid)
            else:
                _mark_field(config, status="ignored", reason="no recovered component volumes")
            continue
        if kind == "ComponentRestrictedGradedBox":
            geometry_name = params.get("GeometryName")
            if not isinstance(geometry_name, str) or not geometry_name.strip():
                emit_progress("Gmsh: warning - ComponentRestrictedGradedBox is missing GeometryName; skipping")
                _mark_field(config, status="ignored", reason="missing GeometryName")
                continue
            vin = float(params["VIn"])
            vout = float(params["VOut"])
            trans = float(params["TransitionDistance"])
            size = [float(v) for v in params["Size"]]
            center = [float(v) for v in params["Center"]]

            x_c_scaled = center[0] * hscale
            y_c_scaled = center[1] * hscale
            z_c_scaled = center[2] * hscale

            dx = f"Max(Abs(x - {_math_atom(x_c_scaled)}) - {_math_number(0.5 * size[0] * hscale)}, 0)"
            dy = f"Max(Abs(y - {_math_atom(y_c_scaled)}) - {_math_number(0.5 * size[1] * hscale)}, 0)"
            dz = f"Max(Abs(z - {_math_atom(z_c_scaled)}) - {_math_number(0.5 * size[2] * hscale)}, 0)"
            distance_expr = f"Sqrt(({dx})*({dx}) + ({dy})*({dy}) + ({dz})*({dz}))"

            span = trans * hscale
            ramp = f"({distance_expr}) / {_math_number(span)}"

            if config.get("automatic") is True and params.get("LinearDistance") is True:
                # Match the padded layered Box size ramp. Interpolating the
                # logarithm of h would spread sub-nm requests far into the air.
                expr = (
                    f"Min({_math_number(vout * hscale)}, "
                    f"{_math_number(vin * hscale)} + "
                    f"{_math_number((vout - vin) / trans)} * ({distance_expr}))"
                )
            else:
                expr = _geometric_size_profile_expression(
                    size_min=vin * hscale,
                    size_max=vout * hscale,
                    ramp=ramp,
                    growth_rate=float(params.get("GrowthRate", 1.2)),
                )
            fid = _add_component_restricted_matheval_field(
                gmsh,
                geometry_name=geometry_name,
                expr=expr,
                component_volume_tags=component_volume_tags,
            )
            if fid is not None:
                field_ids.append(fid)
                _mark_field(config, status="applied", field_id=fid)
            else:
                _mark_field(config, status="ignored", reason="no recovered component volumes")
            continue
        if kind == "ComponentRestrictedGradedCylinder":
            geometry_name = params.get("GeometryName")
            if not isinstance(geometry_name, str) or not geometry_name.strip():
                emit_progress("Gmsh: warning - ComponentRestrictedGradedCylinder is missing GeometryName; skipping")
                _mark_field(config, status="ignored", reason="missing GeometryName")
                continue
            vin = float(params["VIn"])
            vout = float(params["VOut"])
            trans = float(params["TransitionDistance"])
            radius = float(params["Radius"])
            height = float(params["Height"])
            center = [float(v) for v in params["Center"]]
            axis = params.get("Axis", [0.0, 0.0, 1.0])
            axis = [float(v) for v in axis]
            axis_len = math.sqrt(sum(v * v for v in axis))
            if axis_len > 0.0:
                ax, ay, az = [v / axis_len for v in axis]
            else:
                ax, ay, az = 0.0, 0.0, 1.0

            x_c_scaled = center[0] * hscale
            y_c_scaled = center[1] * hscale
            z_c_scaled = center[2] * hscale

            xc_num = _math_atom(x_c_scaled)
            yc_num = _math_atom(y_c_scaled)
            zc_num = _math_atom(z_c_scaled)
            ax_num = _math_atom(ax)
            ay_num = _math_atom(ay)
            az_num = _math_atom(az)

            # va = projection along the unit axis vector
            va = f"((x - {xc_num})*{ax_num} + (y - {yc_num})*{ay_num} + (z - {zc_num})*{az_num})"
            # da = axial distance outside the cylinder length bounds
            da = f"Max(Abs({va}) - {_math_number(0.5 * height * hscale)}, 0)"
            # vr_sq = squared distance perpendicular to the axis
            v_sq = f"((x - {xc_num})*(x - {xc_num}) + (y - {yc_num})*(y - {yc_num}) + (z - {zc_num})*(z - {zc_num}))"
            vr_sq = f"Max({v_sq} - ({va})*({va}), 0)"
            # dr = radial distance outside the cylinder radius bounds
            dr = f"Max(Sqrt({vr_sq}) - {_math_number(radius * hscale)}, 0)"

            distance_expr = f"Sqrt(({dr})*({dr}) + ({da})*({da}))"

            span = trans * hscale
            ramp = f"({distance_expr}) / {_math_number(span)}"

            expr = _geometric_size_profile_expression(
                size_min=vin * hscale,
                size_max=vout * hscale,
                ramp=ramp,
                growth_rate=float(params.get("GrowthRate", 1.2)),
            )
            fid = _add_component_restricted_matheval_field(
                gmsh,
                geometry_name=geometry_name,
                expr=expr,
                component_volume_tags=component_volume_tags,
            )
            if fid is not None:
                field_ids.append(fid)
                _mark_field(config, status="applied", field_id=fid)
            else:
                _mark_field(config, status="ignored", reason="no recovered component volumes")
            continue
        if kind == "ComponentRestrictedGradedSphere":
            geometry_name = params.get("GeometryName")
            if not isinstance(geometry_name, str) or not geometry_name.strip():
                emit_progress("Gmsh: warning - ComponentRestrictedGradedSphere is missing GeometryName; skipping")
                _mark_field(config, status="ignored", reason="missing GeometryName")
                continue
            vin = float(params["VIn"])
            vout = float(params["VOut"])
            trans = float(params["TransitionDistance"])
            radius = float(params["Radius"])
            center = [float(v) for v in params["Center"]]

            x_c_scaled = center[0] * hscale
            y_c_scaled = center[1] * hscale
            z_c_scaled = center[2] * hscale

            d = f"Sqrt((x - {_math_atom(x_c_scaled)})*(x - {_math_atom(x_c_scaled)}) + (y - {_math_atom(y_c_scaled)})*(y - {_math_atom(y_c_scaled)}) + (z - {_math_atom(z_c_scaled)})*(z - {_math_atom(z_c_scaled)}))"
            distance_expr = f"Max({d} - {_math_number(radius * hscale)}, 0)"

            span = trans * hscale
            ramp = f"({distance_expr}) / {_math_number(span)}"

            expr = _geometric_size_profile_expression(
                size_min=vin * hscale,
                size_max=vout * hscale,
                ramp=ramp,
                growth_rate=1.2,
            )
            fid = _add_component_restricted_matheval_field(
                gmsh,
                geometry_name=geometry_name,
                expr=expr,
                component_volume_tags=component_volume_tags,
            )
            if fid is not None:
                field_ids.append(fid)
                _mark_field(config, status="applied", field_id=fid)
            else:
                _mark_field(config, status="ignored", reason="no recovered component volumes")
            continue
        if kind == "AxisAlignedBoxDistanceThreshold":
            fid = _add_axis_aligned_box_distance_threshold_field(
                gmsh,
                bounds_min=params.get("BoundsMin"),
                bounds_max=params.get("BoundsMax"),
                size_min=float(params.get("SizeMin")),
                size_max=float(params.get("SizeMax")),
                dist_min=float(params.get("DistMin")),
                dist_max=float(params.get("DistMax")),
                hscale=hscale,
                grading=params.get("Grading"),
                growth_rate=params.get("GrowthRate"),
                airbox_bounds_min=params.get("AirboxBoundsMin"),
                airbox_bounds_max=params.get("AirboxBoundsMax"),
            )
            if fid is not None:
                field_ids.append(fid)
                _mark_field(config, status="applied", field_id=fid)
            else:
                _mark_field(config, status="ignored", reason="invalid analytic box distance span")
            continue
        if kind in {"SurfaceDistanceThreshold", "InterfaceShellThreshold", "TransitionShellThreshold"}:
            geometry_name = params.get("GeometryName")
            if not isinstance(geometry_name, str) or not geometry_name.strip():
                emit_progress(f"Gmsh: warning - {kind} is missing GeometryName; skipping")
                _mark_field(config, status="ignored", reason="missing GeometryName")
                continue
            fid = _add_component_surface_threshold_field(
                gmsh,
                geometry_name=geometry_name,
                size_min=float(params.get("SizeMin")),
                size_max=float(params.get("SizeMax", 1.0e22)),
                dist_min=float(params.get("DistMin", 0.0)),
                dist_max=float(params.get("DistMax", 0.0)),
                component_surface_tags=component_surface_tags,
                sampling=int(params.get("Sampling", 20)),
                hscale=hscale,
                grading=params.get("Grading"),
                growth_rate=params.get("GrowthRate"),
            )
            if fid is not None:
                field_ids.append(fid)
                _mark_field(config, status="applied", field_id=fid)
            else:
                _mark_field(config, status="ignored", reason="no recovered component surfaces")
            continue
        if kind == "EdgeDistanceThreshold":
            geometry_name = params.get("GeometryName")
            if not isinstance(geometry_name, str) or not geometry_name.strip():
                emit_progress("Gmsh: warning - EdgeDistanceThreshold is missing GeometryName; skipping")
                _mark_field(config, status="ignored", reason="missing GeometryName")
                continue
            fid = _add_edge_distance_threshold_field(
                gmsh,
                geometry_name=geometry_name,
                size_min=float(params.get("SizeMin")),
                size_max=float(params.get("SizeMax")),
                dist_min=float(params.get("DistMin", 0.0)),
                dist_max=float(params.get("DistMax")),
                params=params,
                component_surface_tags=component_surface_tags,
                sampling=int(params.get("Sampling", 40)),
                hscale=hscale,
                grading=params.get("Grading"),
                growth_rate=params.get("GrowthRate"),
            )
            if fid is not None:
                field_ids.append(fid)
                _mark_field(config, status="applied", field_id=fid)
            else:
                _mark_field(config, status="ignored", reason="no recovered edge curves")
            continue
        if kind == "CornerDistanceThreshold":
            geometry_name = params.get("GeometryName")
            if not isinstance(geometry_name, str) or not geometry_name.strip():
                emit_progress("Gmsh: warning - CornerDistanceThreshold is missing GeometryName; skipping")
                _mark_field(config, status="ignored", reason="missing GeometryName")
                continue
            fid = _add_corner_distance_threshold_field(
                gmsh,
                geometry_name=geometry_name,
                size_min=float(params.get("SizeMin")),
                size_max=float(params.get("SizeMax")),
                dist_min=float(params.get("DistMin", 0.0)),
                dist_max=float(params.get("DistMax")),
                params=params,
                component_surface_tags=component_surface_tags,
                sampling=int(params.get("Sampling", 20)),
                hscale=hscale,
                grading=params.get("Grading"),
                growth_rate=params.get("GrowthRate"),
            )
            if fid is not None:
                field_ids.append(fid)
                _mark_field(config, status="applied", field_id=fid)
            else:
                _mark_field(config, status="ignored", reason="no recovered corner points")
            continue
        if kind == "BoundsSurfaceThreshold":
            bounds_min = params.get("BoundsMin")
            bounds_max = params.get("BoundsMax")
            if not isinstance(bounds_min, list) or not isinstance(bounds_max, list):
                _mark_field(config, status="ignored", reason="missing BoundsMin/BoundsMax")
                continue
            fid = _add_bounds_surface_threshold_field(
                gmsh,
                bounds_min=bounds_min,
                bounds_max=bounds_max,
                size_min=float(params.get("SizeMin")),
                size_max=float(params.get("SizeMax")),
                dist_min=float(params.get("DistMin", 0.0)),
                dist_max=float(params.get("DistMax", 0.0)),
                sampling=int(params.get("Sampling", 20)),
                match_padding=float(params.get("MatchPadding", 0.0)),
                hscale=hscale,
                grading=params.get("Grading"),
                growth_rate=params.get("GrowthRate"),
            )
            if fid is not None:
                field_ids.append(fid)
                _mark_field(config, status="applied", field_id=fid)
            else:
                _mark_field(config, status="ignored", reason="bounds matched no surfaces")
            continue
        fid = gmsh.model.mesh.field.add(kind)
        for key, value in params.items():
            if key in _METADATA_PARAMS:
                continue
            if isinstance(value, str):
                gmsh.model.mesh.field.setString(fid, key, value)
            elif isinstance(value, list):
                gmsh.model.mesh.field.setNumbers(fid, key, value)
            else:
                # Auto-scale size-like params for µm-scaled geometries
                if hscale != 1.0 and key.lower() in _SIZE_PARAMS:
                    value = value * hscale
                gmsh.model.mesh.field.setNumber(fid, key, value)
        field_ids.append(fid)
        _mark_field(config, status="applied", field_id=fid)

    if extra_field_ids:
        field_ids.extend(extra_field_ids)

    for config in lower_bound_fields or []:
        kind = config.get("kind")
        if kind == "ComponentVolumeLowerBound":
            fid = _add_component_volume_lower_bound(config)
        elif kind == "ComponentRegionLowerBound":
            fid = _add_component_region_lower_bound(config)
        else:
            reason = f"mesh_lower_bound_field_unsupported: kind='{kind}'"
            _mark_field(config, status="rejected", reason=reason)
            raise ValueError(reason)
        resolved_lower_bound_field_ids.append(fid)
        _mark_field(config, status="applied", field_id=fid)

    if not field_ids and resolved_lower_bound_field_ids:
        if (
            default_upper_size is None
            or not math.isfinite(float(default_upper_size))
            or float(default_upper_size) <= 0.0
        ):
            raise ValueError(
                "mesh_lower_bound_upper_target_missing: lower-only fields require a finite positive default upper size"
            )
        default_upper = gmsh.model.mesh.field.add("MathEval")
        gmsh.model.mesh.field.setString(
            default_upper,
            "F",
            _math_number(float(default_upper_size) * hscale),
        )
        field_ids.append(default_upper)

    if not field_ids and not resolved_lower_bound_field_ids:
        return None

    size_upper_field = None
    if field_ids:
        if len(field_ids) > 1:
            size_upper_field = gmsh.model.mesh.field.add("Min")
            gmsh.model.mesh.field.setNumbers(size_upper_field, "FieldsList", field_ids)
        else:
            size_upper_field = field_ids[0]

    size_lower_field = None
    if resolved_lower_bound_field_ids:
        if len(resolved_lower_bound_field_ids) > 1:
            size_lower_field = gmsh.model.mesh.field.add("Max")
            gmsh.model.mesh.field.setNumbers(
                size_lower_field, "FieldsList", resolved_lower_bound_field_ids
            )
        else:
            size_lower_field = resolved_lower_bound_field_ids[0]

    if minimum_fields is not None and size_lower_field is not None:
        minimum_fields.append(size_lower_field)
    composed_field: int | None
    if size_upper_field is not None and size_lower_field is not None:
        composed_field = gmsh.model.mesh.field.add("Max")
        gmsh.model.mesh.field.setNumbers(
            composed_field, "FieldsList", [size_upper_field, size_lower_field]
        )
    elif size_upper_field is not None:
        composed_field = size_upper_field
    else:
        composed_field = size_lower_field
    if set_background and composed_field is not None:
        gmsh.model.mesh.field.setAsBackgroundMesh(composed_field)
    return composed_field


_PLANE_PROJECTED_UPPER_KINDS = frozenset(
    {
        "ComponentRestrictedGradedCylinder",
        "ComponentRestrictedGradedBox",
        "ComponentRestrictedGradedSphere",
        "ComponentRestrictedCylinder",
        "ComponentRestrictedBox",
        "ComponentRestrictedSphere",
    }
)
_PLANE_PROJECTED_LOWER_KINDS = frozenset(
    {"ComponentVolumeLowerBound", "ComponentRegionLowerBound"}
)


def _translate_field_descriptor_z(config: dict[str, Any], dz: float) -> dict[str, Any]:
    """Return a copy of a scoped field descriptor shifted by ``dz`` along z (SI)."""
    shifted = copy.deepcopy(config)
    params = shifted.get("params")
    if not isinstance(params, dict):
        return shifted
    for key in ("_gmsh_status", "_gmsh_reason", "_gmsh_field_id"):
        shifted.pop(key, None)
    if isinstance(params.get("Center"), (list, tuple)) and len(params["Center"]) == 3:
        center = [float(v) for v in params["Center"]]
        center[2] += dz
        params["Center"] = center
    for key in ("ZCenter", "ZMin", "ZMax"):
        if key in params:
            params[key] = float(params[key]) + dz
    return shifted


def _add_exact_plane_projected_cap_field(
    gmsh: Any,
    *,
    size_fields: Sequence[dict[str, Any]],
    lower_bound_fields: Sequence[dict[str, Any]],
    layer_planes: Sequence[float],
    source_z: float,
    neutral_size: float,
    geometry_name: str,
    cap_volume_tags: Sequence[int],
    hscale: float = 1.0,
) -> int | None:
    """Build a size field for a shared extrusion cap from exact-plane targets.

    A layered Box is meshed by extruding one triangulated source cap through
    every exact layer plane, so the cap triangulation is the only in-plane
    discretization of all planes.  Scoped region fields live between the
    planes in z and are therefore invisible at the cap's own z.  For each exact
    plane z_k this evaluates the scoped composition
    ``Max(Min(upper), Max(lower))`` at z_k by translating the region shapes by
    ``source_z - z_k``, and returns ``Min_k`` of those fields.  Upper-target
    transitions end at ``neutral_size`` so the field does not coarsen or refine
    the cap outside the region halos.  All inputs are SI; the returned field is
    in Gmsh model units (``hscale``).  Fields that cannot be translated are
    skipped, which leaves the status-quo cap sizing for them.
    """
    uppers = [
        config
        for config in size_fields
        if isinstance(config, dict) and config.get("kind") in _PLANE_PROJECTED_UPPER_KINDS
    ]
    lowers = [
        config
        for config in lower_bound_fields
        if isinstance(config, dict) and config.get("kind") in _PLANE_PROJECTED_LOWER_KINDS
    ]
    if not uppers or not cap_volume_tags:
        return None
    plane_fields: list[int] = []
    for plane in layer_planes:
        dz = float(source_z) - float(plane)
        shifted_uppers = []
        for config in uppers:
            shifted = _translate_field_descriptor_z(config, dz)
            params = shifted["params"]
            if "VOut" in params:
                params["VOut"] = max(float(params["VOut"]), float(neutral_size))
            shifted_uppers.append(shifted)
        shifted_lowers = [_translate_field_descriptor_z(config, dz) for config in lowers]
        composed = _configure_mesh_size_fields(
            gmsh,
            shifted_uppers,
            hscale=hscale,
            component_volume_tags={geometry_name: list(cap_volume_tags)},
            lower_bound_fields=shifted_lowers,
            set_background=False,
        )
        if composed is not None:
            plane_fields.append(int(composed))
    if not plane_fields:
        return None
    if len(plane_fields) == 1:
        return plane_fields[0]
    cap_field = gmsh.model.mesh.field.add("Min")
    gmsh.model.mesh.field.setNumbers(cap_field, "FieldsList", plane_fields)
    return int(cap_field)


def _plane_footprint(
    params: dict[str, Any], kind: str, z: float
) -> tuple[str, tuple[float, ...]] | None:
    """Footprint of a region shape on the plane at ``z`` (SI).

    Returns ``("disc", (cx, cy, r))`` or ``("rect", (x0, y0, x1, y1))``.
    Shapes whose cross-section is not axis-aligned are not supported.
    """
    center = params.get("Center")
    if not isinstance(center, (list, tuple)) or len(center) != 3:
        return None
    cx, cy, cz = (float(v) for v in center)
    if kind == "cylinder":
        axis = [float(v) for v in params.get("Axis", [0.0, 0.0, 1.0])]
        norm = math.sqrt(sum(v * v for v in axis))
        if norm <= 0.0 or abs(axis[2]) / norm < 1.0 - 1.0e-9:
            return None
        if abs(z - cz) > 0.5 * float(params["Height"]):
            return None
        return "disc", (cx, cy, float(params["Radius"]))
    if kind == "sphere":
        radius = float(params["Radius"])
        dz = abs(z - cz)
        if dz > radius:
            return None
        return "disc", (cx, cy, math.sqrt(max(radius * radius - dz * dz, 0.0)))
    if kind == "box":
        size = [float(v) for v in params.get("Size", [])]
        if len(size) != 3 or abs(z - cz) > 0.5 * size[2]:
            return None
        return "rect", (
            cx - 0.5 * size[0],
            cy - 0.5 * size[1],
            cx + 0.5 * size[0],
            cy + 0.5 * size[1],
        )
    return None


def _footprint_contains(
    footprint: tuple[str, tuple[float, ...]], x: float, y: float
) -> bool:
    shape, values = footprint
    if shape == "disc":
        return math.hypot(x - values[0], y - values[1]) <= values[2]
    return values[0] <= x <= values[2] and values[1] <= y <= values[3]


_PLANE_SEED_UPPER_SHAPES = {
    "ComponentRestrictedGradedCylinder": "cylinder",
    "ComponentRestrictedGradedBox": "box",
    "ComponentRestrictedGradedSphere": "sphere",
}
_PLANE_SEED_MAX_POINTS_PER_FOOTPRINT = 96


def _exact_plane_cap_seed_points(
    *,
    size_fields: Sequence[dict[str, Any]],
    lower_bound_fields: Sequence[dict[str, Any]],
    layer_planes: Sequence[float],
    bounds_xy: tuple[float, float, float, float],
    excluded_disc: tuple[float, float, float] | None = None,
) -> list[tuple[float, float, float]]:
    """Seed points ``(x, y, h)`` (SI) for a shared extrusion cap.

    Gmsh's 2D mesher samples the size field only at the vertices and
    circumcenters of the current triangulation.  A region smaller than the
    initial boundary triangles is therefore invisible to the field even when the
    field is correct on the cap.  Embedding a few points inside every exact-plane
    footprint of a scoped region gives the mesher vertices at the local target
    size, from which the field drives refinement across the footprint.  ``h`` is
    the local target at the footprint: the upper target raised by every lower
    bound whose shape contains the footprint center on that plane.
    """
    x_min, y_min, x_max, y_max = bounds_xy
    seeds: list[tuple[float, float, float]] = []

    def accept(x: float, y: float, h: float) -> None:
        margin = 0.5 * h
        if not (
            x_min + margin < x < x_max - margin
            and y_min + margin < y < y_max - margin
        ):
            return
        if (
            excluded_disc is not None
            and math.hypot(x - excluded_disc[0], y - excluded_disc[1])
            <= excluded_disc[2] + margin
        ):
            return
        for sx, sy, sh in seeds:
            if math.hypot(x - sx, y - sy) < 0.5 * min(h, sh):
                return
        seeds.append((x, y, h))

    for config in size_fields:
        if not isinstance(config, dict):
            continue
        shape_kind = _PLANE_SEED_UPPER_SHAPES.get(str(config.get("kind")))
        params = config.get("params")
        if shape_kind is None or not isinstance(params, dict):
            continue
        for plane in layer_planes:
            footprint = _plane_footprint(params, shape_kind, float(plane))
            if footprint is None:
                continue
            if footprint[0] == "disc":
                cx, cy = footprint[1][0], footprint[1][1]
            else:
                cx = 0.5 * (footprint[1][0] + footprint[1][2])
                cy = 0.5 * (footprint[1][1] + footprint[1][3])
            h = float(params["VIn"])
            for lower in lower_bound_fields:
                lower_params = lower.get("params") if isinstance(lower, dict) else None
                if not isinstance(lower_params, dict):
                    continue
                if lower.get("kind") == "ComponentVolumeLowerBound":
                    h = max(h, float(lower_params["MinimumElementSize"]))
                    continue
                lower_shape = lower_params.get("ShapeKind")
                if lower.get("kind") != "ComponentRegionLowerBound" or not isinstance(
                    lower_shape, str
                ):
                    continue
                lower_footprint = _plane_footprint(
                    lower_params, lower_shape, float(plane)
                )
                if lower_footprint is not None and _footprint_contains(
                    lower_footprint, cx, cy
                ):
                    h = max(h, float(lower_params["MinimumElementSize"]))
            if not math.isfinite(h) or h <= 0.0:
                continue
            accept(cx, cy, h)
            if footprint[0] == "disc":
                radius = footprint[1][2]
                count = min(
                    max(int(math.ceil(2.0 * math.pi * radius / h)), 6),
                    _PLANE_SEED_MAX_POINTS_PER_FOOTPRINT,
                )
                for index in range(count):
                    angle = 2.0 * math.pi * index / count
                    accept(
                        cx + radius * math.cos(angle),
                        cy + radius * math.sin(angle),
                        h,
                    )
            else:
                x0, y0, x1, y1 = footprint[1]
                perimeter = 2.0 * ((x1 - x0) + (y1 - y0))
                step = max(h, perimeter / _PLANE_SEED_MAX_POINTS_PER_FOOTPRINT)
                nx = max(int(math.ceil((x1 - x0) / step)), 1)
                ny = max(int(math.ceil((y1 - y0) / step)), 1)
                for index in range(nx + 1):
                    x = x0 + (x1 - x0) * index / nx
                    accept(x, y0, h)
                    accept(x, y1, h)
                for index in range(1, ny):
                    y = y0 + (y1 - y0) * index / ny
                    accept(x0, y, h)
                    accept(x1, y, h)
    return seeds
