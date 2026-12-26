"""Deterministic synthetic fixture generators and expected values for Magnetic Textures v1."""

from __future__ import annotations

from dataclasses import dataclass
import math
from typing import Any, Literal

import numpy as np
from numpy.typing import NDArray

from fullmag.analysis.textures.sources import canonical_plane_frame


@dataclass(frozen=True)
class SyntheticTextureCase:
    """One synthetic benchmark field with exact analytical ground truth."""

    name: str
    magnetization: NDArray[np.float64]
    cell_size_m: tuple[float, float, float]
    origin_m: tuple[float, float, float]
    plane: Literal["xy", "xz", "yz"]
    expected: dict[str, Any]


def grid_uv_coordinates(
    nu: int,
    nv: int,
    du: float,
    dv: float,
    *,
    u0: float = 0.0,
    v0: float = 0.0,
) -> tuple[NDArray[np.float64], NDArray[np.float64]]:
    """Return 2D cell-centred ``(uu, vv)`` arrays of shape ``(nv, nu)``."""
    u = u0 + (np.arange(nu, dtype=np.float64) + 0.5) * du
    v = v0 + (np.arange(nv, dtype=np.float64) + 0.5) * dv
    return np.meshgrid(u, v)


def uvn_to_world_field(
    mu: NDArray[np.float64],
    mv: NDArray[np.float64],
    mn: NDArray[np.float64],
    *,
    plane: Literal["xy", "xz", "yz"] = "xy",
    orientation_sign: Literal[1, -1] = 1,
) -> NDArray[np.float64]:
    """Map local ``(m_u, m_v, m_n)`` unit components to world ``(m_x, m_y, m_z)``."""
    _, _, u_ax, v_ax, n_ax = canonical_plane_frame(plane, orientation_sign=orientation_sign)
    mx = mu * u_ax[0] + mv * v_ax[0] + mn * n_ax[0]
    my = mu * u_ax[1] + mv * v_ax[1] + mn * n_ax[1]
    mz = mu * u_ax[2] + mv * v_ax[2] + mn * n_ax[2]
    out = np.stack((mx, my, mz), axis=-1)
    norm = np.linalg.norm(out, axis=-1, keepdims=True)
    return np.where(norm > 1.0e-30, out / np.maximum(norm, 1.0e-30), out)


def make_uniform_plane(
    nu: int = 64,
    nv: int = 64,
    du: float = 2.0e-9,
    dv: float = 2.0e-9,
    *,
    direction_uvn: tuple[float, float, float] = (0.0, 0.0, 1.0),
    plane: Literal["xy", "xz", "yz"] = "xy",
) -> SyntheticTextureCase:
    d = np.asarray(direction_uvn, dtype=np.float64)
    d /= np.linalg.norm(d)
    mu = np.full((nv, nu), d[0], dtype=np.float64)
    mv = np.full((nv, nu), d[1], dtype=np.float64)
    mn = np.full((nv, nu), d[2], dtype=np.float64)
    m = uvn_to_world_field(mu, mv, mn, plane=plane)
    return SyntheticTextureCase(
        name="uniform",
        magnetization=m,
        cell_size_m=(du, dv, du),
        origin_m=(0.0, 0.0, 0.0),
        plane=plane,
        expected={"scene_class": "uniform", "detection_count": 0, "q_total": 0.0},
    )


def make_stripe_domain_plane(
    nu: int = 80,
    nv: int = 60,
    du: float = 2.0e-9,
    dv: float = 2.0e-9,
    *,
    center_u_m: float = 80.0e-9,
    half_width_m: float = 22.0e-9,
    wall_width_m: float = 5.0e-9,
    plane: Literal["xy", "xz", "yz"] = "xy",
) -> SyntheticTextureCase:
    """Straight reversed stripe domain spanning top-to-bottom boundaries (no point center, Q=0)."""
    uu, _vv = grid_uv_coordinates(nu, nv, du, dv)
    # m_n = -1 inside |u - center_u| < half_width, +1 outside, Neel walls
    left_xi = (uu - (center_u_m - half_width_m)) / wall_width_m
    right_xi = (uu - (center_u_m + half_width_m)) / wall_width_m
    # Profile: +1 for u << center - hw, -1 inside, +1 for u >> center + hw
    theta = (math.pi / 2.0) * (np.tanh(left_xi) - np.tanh(right_xi))
    mn = np.cos(theta)
    mu = np.sin(theta)
    mv = np.zeros_like(uu)
    m = uvn_to_world_field(mu, mv, mn, plane=plane)
    return SyntheticTextureCase(
        name="stripe",
        magnetization=m,
        cell_size_m=(du, dv, du),
        origin_m=(0.0, 0.0, 0.0),
        plane=plane,
        expected={"texture_class": "stripe", "q_total": 0.0, "has_point_center": False},
    )


def make_vortex_plane(
    nu: int = 80,
    nv: int = 80,
    du: float = 2.0e-9,
    dv: float = 2.0e-9,
    *,
    center_uv_m: tuple[float, float] = (80.0e-9, 80.0e-9),
    polarity: int = 1,
    circulation: int = 1,
    winding: int = 1,
    core_radius_m: float = 12.0e-9,
    plane: Literal["xy", "xz", "yz"] = "xy",
    orientation_sign: Literal[1, -1] = 1,
) -> SyntheticTextureCase:
    """Analytic Gaussian-core vortex (winding=+1) or antivortex (winding=-1)."""
    uu, vv = grid_uv_coordinates(nu, nv, du, dv)
    du_c = uu - center_uv_m[0]
    dv_c = vv - center_uv_m[1]
    r = np.hypot(du_c, dv_c)
    phi = np.arctan2(dv_c, du_c)
    core = np.exp(-((r / core_radius_m) ** 2))
    transverse = np.sqrt(np.maximum(0.0, 1.0 - core * core))
    phase = winding * phi + circulation * (math.pi / 2.0)
    mu = transverse * np.cos(phase)
    mv = transverse * np.sin(phase)
    mn = float(polarity) * core
    m = uvn_to_world_field(mu, mv, mn, plane=plane, orientation_sign=orientation_sign)
    cls_name = "vortex" if winding == 1 else "antivortex"
    return SyntheticTextureCase(
        name=f"{cls_name}_P{polarity:+d}_C{circulation:+d}",
        magnetization=m,
        cell_size_m=(du, dv, du),
        origin_m=(0.0, 0.0, 0.0),
        plane=plane,
        expected={
            "texture_class": cls_name,
            "center_m": center_uv_m,
            "polarity": polarity,
            "circulation": circulation if winding == 1 else None,
            "winding": winding,
            "helicity_rad": circulation * (math.pi / 2.0),
            "q_local": 0.5 * polarity * winding,
            "core_radius_m": core_radius_m,
        },
    )


def eval_skyrmion_uvn(
    uu: NDArray[np.float64],
    vv: NDArray[np.float64],
    *,
    center_uv_m: tuple[float, float],
    radius_m: float = 18.0e-9,
    wall_width_m: float = 5.0e-9,
    core_polarity: int = -1,
    winding: int = 1,
    helicity_rad: float = 0.0,
    semi_axes_m: tuple[float, float] | None = None,
    ellipse_angle_rad: float = 0.0,
) -> tuple[NDArray[np.float64], NDArray[np.float64], NDArray[np.float64]]:
    """Evaluate 360-degree domain-wall skyrmion/antiskyrmion (optionally elliptical)."""
    du_c = uu - center_uv_m[0]
    dv_c = vv - center_uv_m[1]
    if semi_axes_m is not None:
        a, b = semi_axes_m
        ca = math.cos(ellipse_angle_rad)
        sa = math.sin(ellipse_angle_rad)
        u_rot = ca * du_c + sa * dv_c
        v_rot = -sa * du_c + ca * dv_c
        r_eff_norm = np.hypot(u_rot / a, v_rot / b)
        mean_r = math.sqrt(a * b)
        r = r_eff_norm * mean_r
        eff_radius = mean_r
    else:
        r = np.hypot(du_c, dv_c)
        eff_radius = radius_m
    phi = np.arctan2(dv_c, du_c)
    # Exact theta(r) with theta(0)=pi, theta(R)=pi/2, theta(inf)=0:
    # Using preset_eval_v2 sinh ratio so m_n(0) = core_polarity and m_n(R) = 0 exactly!
    ratio_R = eff_radius / wall_width_m
    ratio_r = r / wall_width_m
    safe_r = np.clip(ratio_r, 1.0e-5, 300.0)
    log_sinh_R = ratio_R - math.log(2.0) + math.log1p(-math.exp(-2.0 * ratio_R))
    log_sinh_r = np.where(
        ratio_r < 1.0e-5,
        np.log(np.maximum(ratio_r, 1.0e-30)),
        safe_r - math.log(2.0) + np.log1p(-np.exp(-2.0 * safe_r)),
    )
    log_diff = np.clip(log_sinh_R - log_sinh_r, -40.0, 40.0)
    theta = 2.0 * np.arctan(np.exp(log_diff))
    phase = winding * phi + helicity_rad
    sin_t = np.sin(theta)
    mu = sin_t * np.cos(phase)
    mv = sin_t * np.sin(phase)
    # At r=0, theta=pi -> cos(theta)=-1 -> -core_polarity * (-1) = +core_polarity
    # At r->inf, theta=0 -> cos(theta)=+1 -> -core_polarity * (+1) = -core_polarity (background)
    mn = -float(core_polarity) * np.cos(theta)
    return mu, mv, mn


def make_skyrmion_plane(
    nu: int = 100,
    nv: int = 100,
    du: float = 2.0e-9,
    dv: float = 2.0e-9,
    *,
    center_uv_m: tuple[float, float] = (100.0e-9, 100.0e-9),
    radius_m: float = 20.0e-9,
    wall_width_m: float = 5.0e-9,
    core_polarity: int = -1,
    kind: Literal["neel", "bloch", "antiskyrmion"] = "neel",
    chirality: int = 1,
    semi_axes_m: tuple[float, float] | None = None,
    ellipse_angle_rad: float = 0.0,
    plane: Literal["xy", "xz", "yz"] = "xy",
    orientation_sign: Literal[1, -1] = 1,
) -> SyntheticTextureCase:
    uu, vv = grid_uv_coordinates(nu, nv, du, dv)
    if kind == "antiskyrmion":
        winding = -1
        helicity = 0.0 if chirality > 0 else math.pi
        expected_cls = "antiskyrmion"
    elif kind == "neel":
        winding = 1
        helicity = 0.0 if chirality > 0 else math.pi
        expected_cls = "neel_skyrmion"
    elif kind == "bloch":
        winding = 1
        helicity = chirality * (math.pi / 2.0)
        expected_cls = "bloch_skyrmion"
    else:
        raise ValueError(f"Unknown skyrmion kind {kind!r}")

    mu, mv, mn = eval_skyrmion_uvn(
        uu,
        vv,
        center_uv_m=center_uv_m,
        radius_m=radius_m,
        wall_width_m=wall_width_m,
        core_polarity=core_polarity,
        winding=winding,
        helicity_rad=helicity,
        semi_axes_m=semi_axes_m,
        ellipse_angle_rad=ellipse_angle_rad,
    )
    m = uvn_to_world_field(mu, mv, mn, plane=plane, orientation_sign=orientation_sign)
    exp_r = math.sqrt(semi_axes_m[0] * semi_axes_m[1]) if semi_axes_m is not None else radius_m
    return SyntheticTextureCase(
        name=f"{expected_cls}_P{core_polarity:+d}_chi{chirality:+d}",
        magnetization=m,
        cell_size_m=(du, dv, du),
        origin_m=(0.0, 0.0, 0.0),
        plane=plane,
        expected={
            "texture_class": expected_cls,
            "center_m": center_uv_m,
            "polarity": core_polarity,
            "winding": winding,
            "helicity_rad": helicity,
            "q_local": float(core_polarity * winding),
            "radius_m": exp_r,
            "wall_width_m": wall_width_m,
            "axes_m": semi_axes_m,
            "orientation_rad": ellipse_angle_rad if semi_axes_m is not None else None,
        },
    )


def make_skyrmionium_plane(
    nu: int = 120,
    nv: int = 120,
    du: float = 2.0e-9,
    dv: float = 2.0e-9,
    *,
    center_uv_m: tuple[float, float] = (120.0e-9, 120.0e-9),
    inner_radius_m: float = 16.0e-9,
    outer_radius_m: float = 36.0e-9,
    wall_width_m: float = 4.5e-9,
    kind: Literal["neel", "bloch"] = "neel",
    chirality: int = 1,
    background_sign: int = 1,
    plane: Literal["xy", "xz", "yz"] = "xy",
) -> SyntheticTextureCase:
    """2pi-skyrmionium matching ``preset_eval_v2._skyrmionium`` (Q_total ~= 0, 2 contours)."""
    uu, vv = grid_uv_coordinates(nu, nv, du, dv)
    du_c = uu - center_uv_m[0]
    dv_c = vv - center_uv_m[1]
    r = np.hypot(du_c, dv_c)
    phi = np.arctan2(dv_c, du_c)
    helicity = (chirality * math.pi / 2.0) if kind == "bloch" else (0.0 if chirality > 0 else math.pi)
    theta = np.arccos(-np.tanh((r - inner_radius_m) / wall_width_m)) + np.arccos(
        -np.tanh((r - outer_radius_m) / wall_width_m)
    )
    phase = phi + helicity
    mu = np.sin(theta) * np.cos(phase)
    mv = np.sin(theta) * np.sin(phase)
    mn = float(background_sign) * np.cos(theta)
    m = uvn_to_world_field(mu, mv, mn, plane=plane)
    return SyntheticTextureCase(
        name="skyrmionium",
        magnetization=m,
        cell_size_m=(du, dv, du),
        origin_m=(0.0, 0.0, 0.0),
        plane=plane,
        expected={
            "texture_class": "skyrmionium",
            "center_m": center_uv_m,
            "q_local": 0.0,
            "inner_radius_m": inner_radius_m,
            "outer_radius_m": outer_radius_m,
            "polarity": background_sign,
        },
    )


def make_bimeron_plane(
    nu: int = 120,
    nv: int = 120,
    du: float = 2.0e-9,
    dv: float = 2.0e-9,
    *,
    center_uv_m: tuple[float, float] = (120.0e-9, 120.0e-9),
    radius_m: float = 18.0e-9,
    wall_width_m: float = 5.0e-9,
    vorticity: int = 1,
    helicity_rad: float = 0.0,
    axis_angle_rad: float = 0.0,
    background_sign: int = 1,
    plane: Literal["xy", "xz", "yz"] = "xy",
) -> SyntheticTextureCase:
    """In-plane bimeron matching ``preset_eval_v2._bimeron`` rotated by ``axis_angle_rad``."""
    uu, vv = grid_uv_coordinates(nu, nv, du, dv)
    du_c = uu - center_uv_m[0]
    dv_c = vv - center_uv_m[1]
    ca = math.cos(axis_angle_rad)
    sa = math.sin(axis_angle_rad)
    # Rotate spatial coordinates into local bimeron frame
    u_loc = ca * du_c + sa * dv_c
    v_loc = -sa * du_c + ca * dv_c
    r = np.hypot(u_loc, v_loc)
    phi_loc = np.arctan2(v_loc, u_loc)
    theta = np.arcsin(np.tanh((r - radius_m) / wall_width_m)) + np.arcsin(
        np.tanh((r + radius_m) / wall_width_m)
    )
    phase = vorticity * phi_loc + helicity_rad
    mu_loc = -float(background_sign) * np.cos(theta)
    mv_loc = -float(background_sign) * np.sin(theta) * np.sin(phase)
    mn = -float(background_sign) * np.sin(theta) * np.cos(phase)
    # Rotate in-plane spin components by axis_angle_rad too
    mu = ca * mu_loc - sa * mv_loc
    mv = sa * mu_loc + ca * mv_loc
    m = uvn_to_world_field(mu, mv, mn, plane=plane)
    return SyntheticTextureCase(
        name="bimeron",
        magnetization=m,
        cell_size_m=(du, dv, du),
        origin_m=(0.0, 0.0, 0.0),
        plane=plane,
        expected={
            "texture_class": "bimeron",
            "center_m": center_uv_m,
            "q_local": float(background_sign * vorticity),
            "component_count": 2,
        },
    )


def make_multi_skyrmion_plane(
    centers_uv_m: list[tuple[float, float]],
    *,
    nu: int = 200,
    nv: int = 100,
    du: float = 1.0e-9,
    dv: float = 1.0e-9,
    radius_m: float = 12.0e-9,
    wall_width_m: float = 3.5e-9,
    core_polarities: list[int] | None = None,
    periodic_axes: tuple[bool, bool] = (False, False),
    plane: Literal["xy", "xz", "yz"] = "xy",
) -> NDArray[np.float64]:
    """Superpose multiple localized skyrmions in a ``+n`` background via exact CP^1 stereographic sum."""
    uu, vv = grid_uv_coordinates(nu, nv, du, dv)
    lu = nu * du
    lv = nv * dv
    pols = core_polarities if core_polarities is not None else [-1] * len(centers_uv_m)
    # Stereographic coordinate zeta = (m_u + i m_v) / (1 + m_n):
    # background (+n) has zeta = 0; each skyrmion core (m_n = -1) is a simple pole of zeta!
    # Summing poles zeta_total = sum_k zeta_k preserves exact multi-skyrmion topology Q = sum_k Q_k!
    zeta_re = np.zeros_like(uu)
    zeta_im = np.zeros_like(uu)
    for (cu, cv), pol in zip(centers_uv_m, pols):
        du_c = uu - cu
        dv_c = vv - cv
        if periodic_axes[0]:
            du_c = (du_c + 0.5 * lu) % lu - 0.5 * lu
        if periodic_axes[1]:
            dv_c = (dv_c + 0.5 * lv) % lv - 0.5 * lv
        mu_k, mv_k, mn_k = eval_skyrmion_uvn(
            du_c,
            dv_c,
            center_uv_m=(0.0, 0.0),
            radius_m=radius_m,
            wall_width_m=wall_width_m,
            core_polarity=-1,
            winding=1 if pol == -1 else -1,
            helicity_rad=0.0,
        )
        denom = np.maximum(1.0 + mn_k, 1.0e-15)
        zeta_re += mu_k / denom
        zeta_im += mv_k / denom
    z2 = zeta_re * zeta_re + zeta_im * zeta_im
    inv = 1.0 / (1.0 + z2)
    mu = 2.0 * zeta_re * inv
    mv = 2.0 * zeta_im * inv
    mn = (1.0 - z2) * inv
    return uvn_to_world_field(mu, mv, mn, plane=plane)


def build_reference_manifest() -> dict[str, dict[str, Any]]:
    """Return small expected-value manifest covering every canonical texture class."""
    cases = [
        make_uniform_plane(),
        make_stripe_domain_plane(),
        make_vortex_plane(polarity=1, circulation=1),
        make_vortex_plane(polarity=1, circulation=-1),
        make_vortex_plane(polarity=-1, circulation=1),
        make_vortex_plane(polarity=-1, circulation=-1),
        make_vortex_plane(polarity=1, circulation=1, winding=-1),
        make_skyrmion_plane(kind="neel", core_polarity=-1),
        make_skyrmion_plane(kind="bloch", core_polarity=-1),
        make_skyrmion_plane(kind="antiskyrmion", core_polarity=-1),
        make_skyrmionium_plane(),
        make_bimeron_plane(),
    ]
    return {c.name: dict(c.expected) for c in cases}
