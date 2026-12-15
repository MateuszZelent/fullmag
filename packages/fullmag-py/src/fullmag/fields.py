from __future__ import annotations

from collections.abc import Sequence

from fullmag.model.field_function import (
    FieldFunctionError,
    function,
    vector_function,
)
from fullmag.model.structure import MaterialParameterField, VoronoiParameterField


def constant(value: float | tuple[float, float, float], unit: str | None = None) -> MaterialParameterField:
    return MaterialParameterField.constant(value, unit=unit)


def linear(
    *,
    base: float,
    gradient: tuple[float, float, float],
    frame: str = "object",
    unit: str | None = None,
) -> MaterialParameterField:
    return MaterialParameterField.linear(
        base=base,
        gradient=gradient,
        frame=frame,
        unit=unit,
    )


def radial(
    *,
    center: tuple[float, float, float],
    radius: float,
    inside: float,
    outside: float,
    frame: str = "object",
    unit: str | None = None,
) -> MaterialParameterField:
    return MaterialParameterField.radial(
        center=center,
        radius=radius,
        inside=inside,
        outside=outside,
        frame=frame,
        unit=unit,
    )


def sampled(
    *,
    asset_id: str,
    component_count: int,
    location: str,
    unit: str,
    values: Sequence[float] | None = None,
) -> MaterialParameterField:
    return MaterialParameterField.sampled(
        asset_id=asset_id,
        component_count=component_count,
        location=location,
        unit=unit,
        values=values,
    )


def surface_normal(
    *,
    polarity: str = "outward",
    source: str = "auto",
    unit: str | None = None,
) -> MaterialParameterField:
    """Curvilinear local unit surface normal field evaluated by the planner.

    Supports ``polarity`` in ``{"outward", "inward"}`` and ``source`` in
    ``{"auto", "analytic_sdf", "cad_brep", "mesh_harmonic"}``.
    """
    return MaterialParameterField.surface_normal(
        polarity=polarity,
        source=source,
        unit=unit,
    )


def voronoi(
    grain_size: float,
    seed: int,
    *,
    ms_std: float = 0.0,
    ku1_mean: float = 0.0,
    ku1_std: float = 0.0,
    axis_distribution: str = "uniform_3d",
    gb_exchange_scale: float = 1.0,
    cone_angle_rad: float | None = None,
    cone_axis: tuple[float, float, float] | None = None,
) -> VoronoiParameterField:
    return VoronoiParameterField(
        grain_size=grain_size,
        seed=seed,
        ms_std=ms_std,
        ku1_mean=ku1_mean,
        ku1_std=ku1_std,
        axis_distribution=axis_distribution,
        gb_exchange_scale=gb_exchange_scale,
        cone_angle_rad=cone_angle_rad,
        cone_axis=cone_axis,
    )


__all__ = [
    "FieldFunctionError",
    "MaterialParameterField",
    "VoronoiParameterField",
    "constant",
    "function",
    "linear",
    "radial",
    "sampled",
    "surface_normal",
    "vector_function",
    "voronoi",
]
