"""Unit and physics-gate tests for topological spin-texture mode spectroscopy (Task 16 / Note 1080)."""

from __future__ import annotations

import math
import struct

import numpy as np
import pytest
from scipy.special import jn_zeros, jv

from fullmag.analysis.topological_modes import (
    DecodedFmmtTopology,
    EquilibriumTextureInvariants,
    FemMeshModeCarrier,
    TopologicalModeConfig,
    TopologicalModeInput,
    build_local_tangent_basis,
    classify_topological_modes,
    compute_analytical_gyrotropic_frequency_hz,
    compute_equilibrium_texture_invariants,
    decode_fmmt_topology,
)


def _disk_grid(radius_m: float = 150e-9, n_xy: int = 121):
    axis = np.linspace(-radius_m, radius_m, n_xy, dtype=np.float64)
    xx, yy = np.meshgrid(axis, axis, indexing="xy")
    rr = np.hypot(xx, yy)
    phi = np.arctan2(yy, xx)
    mask = rr <= radius_m + 1e-18
    return axis, xx, yy, rr, phi, mask


def _vortex_equilibrium(
    xx: np.ndarray,
    yy: np.ndarray,
    mask: np.ndarray,
    *,
    polarity: int = 1,
    chirality: int = 1,
    core_radius_m: float = 15e-9,
    center_xy: tuple[float, float] = (0.0, 0.0),
) -> np.ndarray:
    dx = xx - center_xy[0]
    dy = yy - center_xy[1]
    r = np.hypot(dx, dy)
    varphi = np.arctan2(dy, dx)
    # Smooth Usov/ansatz-like profile: cos(theta_0) = P * exp(-r^2 / (2 r_c^2))
    cos_t = polarity * np.exp(-(r * r) / (2.0 * core_radius_m * core_radius_m))
    cos_t = np.clip(cos_t, -1.0, 1.0)
    sin_t = np.sqrt(np.maximum(0.0, 1.0 - cos_t * cos_t))
    gamma = (math.pi / 2.0) if chirality >= 0 else (-math.pi / 2.0)
    phi_0 = varphi + gamma
    m0 = np.stack(
        [sin_t * np.cos(phi_0), sin_t * np.sin(phi_0), cos_t],
        axis=-1,
    )
    m0 = np.where(mask[..., None], m0, 0.0)
    return m0


def _skyrmion_equilibrium(
    xx: np.ndarray,
    yy: np.ndarray,
    mask: np.ndarray,
    *,
    polarity: int = -1,
    vorticity: int = 1,
    helicity_rad: float = 0.0,
    radius_m: float = 35e-9,
    wall_m: float = 10e-9,
    center_xy: tuple[float, float] = (0.0, 0.0),
) -> np.ndarray:
    dx = xx - center_xy[0]
    dy = yy - center_xy[1]
    r = np.hypot(dx, dy)
    varphi = np.arctan2(dy, dx)
    # 360-degree domain-wall radial profile: theta(0)=pi (for P=-1) -> theta(inf)=0 (m_z=+1)
    u = 2.0 * np.arctan(np.exp((radius_m - r) / wall_m))
    # For P = -1: core m_z = -1 (theta=pi at r<<R), background m_z = +1 (theta=0 at r>>R)
    theta_0 = u if polarity < 0 else (math.pi - u)
    sin_t = np.sin(theta_0)
    cos_t = np.cos(theta_0)
    phi_0 = vorticity * varphi + helicity_rad
    m0 = np.stack(
        [sin_t * np.cos(phi_0), sin_t * np.sin(phi_0), cos_t],
        axis=-1,
    )
    return np.where(mask[..., None], m0, 0.0)


def _skyrmionium_equilibrium(
    xx: np.ndarray,
    yy: np.ndarray,
    mask: np.ndarray,
    *,
    r_inner_m: float = 25e-9,
    r_outer_m: float = 65e-9,
    wall_m: float = 7e-9,
) -> np.ndarray:
    r = np.hypot(xx, yy)
    varphi = np.arctan2(yy, xx)
    # 2*pi wall profile: theta(0) = 0 (mz=+1), theta(r_mid) = pi (mz=-1), theta(inf) = 2*pi (mz=+1)
    u1 = 2.0 * np.arctan(np.exp((r - r_inner_m) / wall_m))
    u2 = 2.0 * np.arctan(np.exp((r - r_outer_m) / wall_m))
    theta_0 = u1 + u2 - 2.0 * np.arctan(np.exp(-r_inner_m / wall_m)) - 2.0 * np.arctan(
        np.exp(-r_outer_m / wall_m)
    )
    sin_t = np.sin(theta_0)
    cos_t = np.cos(theta_0)
    m0 = np.stack(
        [sin_t * np.cos(varphi), sin_t * np.sin(varphi), cos_t],
        axis=-1,
    )
    return np.where(mask[..., None], m0, 0.0)


# ── 1. Equilibrium Topological Invariants (1080 §2.1 & §10.1) ─────────────────


@pytest.mark.parametrize("polarity", [1, -1])
@pytest.mark.parametrize("chirality", [1, -1])
def test_equilibrium_invariants_vortex_four_states(
    polarity: int,
    chirality: int,
) -> None:
    axis, xx, yy, _, _, mask = _disk_grid(radius_m=150e-9, n_xy=121)
    m0 = _vortex_equilibrium(
        xx, yy, mask, polarity=polarity, chirality=chirality, center_xy=(12e-9, -8e-9)
    )
    inv = compute_equilibrium_texture_invariants(
        m0, x_coords_m=axis, y_coords_m=axis, active_mask=mask
    )
    assert isinstance(inv, EquilibriumTextureInvariants)
    assert inv.P == polarity
    assert inv.C == chirality
    assert inv.W == 1
    assert inv.Q == pytest.approx(0.5 * polarity * inv.W, abs=0.03)
    expected_gamma = (math.pi / 2.0) if chirality > 0 else (-math.pi / 2.0)
    assert math.sin(inv.helicity_rad) == pytest.approx(math.sin(expected_gamma), abs=0.03)
    assert inv.center_xy_m[0] == pytest.approx(12e-9, abs=1.5e-9)
    assert inv.center_xy_m[1] == pytest.approx(-8e-9, abs=1.5e-9)
    assert inv.texture_class == "Vortex"
    assert inv.multi_core_detected is False
    assert inv.trust == "Qualified"


@pytest.mark.parametrize(
    ("vorticity", "helicity", "expected_class", "expected_q"),
    [
        (1, 0.0, "Néel Skyrmion", -1.0),
        (1, math.pi, "Néel Skyrmion", -1.0),
        (1, math.pi / 2.0, "Bloch Skyrmion", -1.0),
        (1, -math.pi / 2.0, "Bloch Skyrmion", -1.0),
        (-1, 0.0, "Antiskyrmion", 1.0),
    ],
)
def test_equilibrium_invariants_skyrmion_families(
    vorticity: int,
    helicity: float,
    expected_class: str,
    expected_q: float,
) -> None:
    axis, xx, yy, _, _, mask = _disk_grid(radius_m=160e-9, n_xy=141)
    m0 = _skyrmion_equilibrium(
        xx,
        yy,
        mask,
        polarity=-1,
        vorticity=vorticity,
        helicity_rad=helicity,
        radius_m=32e-9,
        wall_m=8e-9,
    )
    inv = compute_equilibrium_texture_invariants(
        m0, x_coords_m=axis, y_coords_m=axis, active_mask=mask
    )
    assert inv.P == -1
    assert inv.W == vorticity
    assert inv.Q == pytest.approx(expected_q, abs=0.05)
    assert math.cos(inv.helicity_rad - helicity) == pytest.approx(1.0, abs=0.03)
    assert inv.texture_class == expected_class
    assert inv.multi_core_detected is False


def test_equilibrium_invariants_skyrmionium_and_antivortex() -> None:
    axis, xx, yy, _, _, mask = _disk_grid(radius_m=160e-9, n_xy=141)
    m_skm = _skyrmionium_equilibrium(xx, yy, mask)
    inv_skm = compute_equilibrium_texture_invariants(
        m_skm, x_coords_m=axis, y_coords_m=axis, active_mask=mask
    )
    assert abs(inv_skm.Q) < 0.08
    assert inv_skm.texture_class == "Skyrmionium"

    # Antivortex: W = -1, P = +1 => Q ~= -0.5
    dx, dy = xx, yy
    r = np.hypot(dx, dy)
    varphi = np.arctan2(dy, dx)
    cos_t = np.exp(-(r * r) / (2.0 * (15e-9) ** 2))
    sin_t = np.sqrt(np.maximum(0.0, 1.0 - cos_t * cos_t))
    m_av = np.stack([sin_t * np.cos(-varphi), sin_t * np.sin(-varphi), cos_t], axis=-1)
    m_av = np.where(mask[..., None], m_av, 0.0)
    inv_av = compute_equilibrium_texture_invariants(
        m_av, x_coords_m=axis, y_coords_m=axis, active_mask=mask
    )
    assert inv_av.W == -1
    assert inv_av.P == 1
    assert inv_av.Q == pytest.approx(-0.5, abs=0.04)
    assert inv_av.texture_class == "Antivortex"


# ── 2. Continuous Local Tangent Basis & Pole Continuation (1080 §2.2) ────────


def test_local_tangent_basis_right_handedness_and_pole_continuation() -> None:
    """(e_1, e_2, m_0) must satisfy e_1 x e_2 = m_0 and remain finite & smooth at theta_0 in {0, pi}."""
    axis, xx, yy, _, _, mask = _disk_grid(radius_m=120e-9, n_xy=81)
    # Center pixel (40, 40) is at exact r = 0 => theta_0 = pi (south pole),
    # and outer pixels we clamp to exact m_z = +1 => theta_0 = 0 (north pole).
    m0 = _skyrmion_equilibrium(
        xx, yy, mask, polarity=-1, vorticity=1, helicity_rad=0.0, radius_m=30e-9, wall_m=6e-9
    )
    rr = np.hypot(xx, yy)
    m0[rr > 95e-9] = np.array([0.0, 0.0, 1.0])
    m0[40, 40] = np.array([0.0, 0.0, -1.0])

    basis = build_local_tangent_basis(
        m0,
        xx,
        yy,
        center_xy_m=(0.0, 0.0),
        vorticity=1,
        helicity_rad=0.0,
        active_mask=mask,
    )
    assert np.any(basis.pole_mask & mask), "expected explicit pole_mask hits at theta_0 in {0, pi}"
    assert np.all(np.isfinite(basis.e1[mask]))
    assert np.all(np.isfinite(basis.e2[mask]))
    assert np.all(np.isfinite(basis.m0_unit[mask]))

    # Orthonormality & right-handedness e_1 x e_2 = m_0 at every active point (including poles!)
    e1_act = basis.e1[mask]
    e2_act = basis.e2[mask]
    m0_act = basis.m0_unit[mask]
    assert np.allclose(np.linalg.norm(e1_act, axis=-1), 1.0, atol=1e-12)
    assert np.allclose(np.linalg.norm(e2_act, axis=-1), 1.0, atol=1e-12)
    assert np.allclose(np.sum(e1_act * e2_act, axis=-1), 0.0, atol=1e-12)
    assert np.allclose(np.sum(e1_act * m0_act, axis=-1), 0.0, atol=1e-12)
    assert np.allclose(np.cross(e1_act, e2_act), m0_act, atol=1e-12)

    # Radial ray continuity specifically across south-pole core (k=0..2) and outer north-pole transition (r ~ 95 nm, k=20..30)
    assert float(np.linalg.norm(basis.e1[41, 41] - basis.e1[42, 42])) < 0.05
    outer_pole_ray = [basis.e1[40 + k, 40 + k] for k in range(20, 34) if mask[40 + k, 40 + k]]
    outer_diffs = np.linalg.norm(np.diff(np.asarray(outer_pole_ray), axis=0), axis=-1)
    assert float(np.max(outer_diffs)) < 1e-3


# ── 3. Bessel Modes, Standing Waves, Hybrid Rejection & 3D n_z (1080 §10.2–3) ─


def _synthesize_tangent_bessel_mode(
    m0: np.ndarray,
    xx: np.ndarray,
    yy: np.ndarray,
    mask: np.ndarray,
    *,
    radius_m: float,
    m_order: int,
    n_r_nodes: int,
    vorticity: int = 1,
    helicity_rad: float = math.pi / 2.0,
    standing: bool = False,
) -> np.ndarray:
    basis = build_local_tangent_basis(
        m0,
        xx,
        yy,
        center_xy_m=(0.0, 0.0),
        vorticity=vorticity,
        helicity_rad=helicity_rad,
        active_mask=mask,
    )
    rr = np.hypot(xx, yy)
    varphi = np.arctan2(yy, xx)
    abs_m = abs(m_order)
    zeros = jn_zeros(abs_m, n_r_nodes + 1)
    alpha_root = float(zeros[n_r_nodes])
    radial_env = jv(abs_m, alpha_root * np.clip(rr / radius_m, 0.0, 1.0))

    if standing and abs_m > 0:
        psi = radial_env * (np.exp(1j * abs_m * varphi) + np.exp(-1j * abs_m * varphi)) / math.sqrt(2.0)
    else:
        psi = radial_env * np.exp(1j * m_order * varphi)

    # Construct complex mode vector m_tilde such that (e_1 + i e_2) . m_tilde = psi:
    # Since (e_1 + i e_2) . (e_1 - i e_2) / 2 = (1 + 1)/2 = 1:
    # m_tilde = 0.5 * psi * (e_1 - i e_2)
    e_minus = basis.e1.astype(np.complex128) - 1j * basis.e2.astype(np.complex128)
    mode_vec = 0.5 * psi[..., None] * e_minus
    return np.where(mask[..., None], mode_vec, 0.0 + 0.0j)


@pytest.mark.parametrize(
    ("m_order", "n_r_expected", "expected_sense"),
    [
        (0, 0, "radial"),
        (0, 1, "radial"),
        (0, 2, "radial"),
        (-1, 0, "ccw"),
        (+1, 0, "cw"),
        (-2, 1, "ccw"),
        (+3, 0, "cw"),
    ],
)
def test_fdm_bessel_modes_achieve_purity_above_099_and_exact_quantum_numbers(
    m_order: int,
    n_r_expected: int,
    expected_sense: str,
) -> None:
    radius_m = 150e-9
    axis, xx, yy, _, _, mask = _disk_grid(radius_m=radius_m, n_xy=141)
    m0 = _vortex_equilibrium(xx, yy, mask, polarity=1, chirality=1)
    mode_vec = _synthesize_tangent_bessel_mode(
        m0,
        xx,
        yy,
        mask,
        radius_m=radius_m,
        m_order=m_order,
        n_r_nodes=n_r_expected,
    )
    cfg = TopologicalModeConfig(
        m_max=8,
        n_r=128,
        n_phi=256,
        r_min_m=3e-9,
        r_max_m=146e-9,
        phasor_convention="exp_plus_i_omega_t",
    )
    res = classify_topological_modes(
        [TopologicalModeInput(mode_id="m0", frequency_hz=4.5e9, mode_field=mode_vec)],
        equilibrium=m0,
        x_coords_m=axis,
        y_coords_m=axis,
        active_mask=mask,
        config=cfg,
    )
    assert len(res.modes) == 1
    rec = res.modes[0]
    assert rec.classification_status == "classified"
    assert rec.purity > 0.99
    assert rec.m == m_order
    assert rec.n_r == n_r_expected
    assert rec.n_z is None  # 2D input MUST keep n_z = None
    assert rec.rotary_sense == expected_sense
    assert rec.m_lab_plus == m_order + res.texture_invariants.W
    assert rec.m_lab_minus == m_order - res.texture_invariants.W
    assert len(rec.radial_nodes_m) == n_r_expected
    if m_order < 0:
        assert rec.rotary_asymmetry > 0.98
    elif m_order > 0:
        assert rec.rotary_asymmetry < -0.98


def test_standing_wave_and_equal_m1_m2_hybrid_rejection_and_doublet_pairing() -> None:
    radius_m = 150e-9
    axis, xx, yy, _, _, mask = _disk_grid(radius_m=radius_m, n_xy=141)
    m0 = _vortex_equilibrium(xx, yy, mask, polarity=1, chirality=1)

    standing_vec = _synthesize_tangent_bessel_mode(
        m0, xx, yy, mask, radius_m=radius_m, m_order=2, n_r_nodes=0, standing=True
    )
    m1_vec = _synthesize_tangent_bessel_mode(
        m0, xx, yy, mask, radius_m=radius_m, m_order=1, n_r_nodes=0
    )
    m2_vec = _synthesize_tangent_bessel_mode(
        m0, xx, yy, mask, radius_m=radius_m, m_order=2, n_r_nodes=0
    )
    # Normalize m1_vec and m2_vec to identical L2 energy so superposition has w_1 ~= 0.5, w_2 ~= 0.5
    m1_norm = m1_vec / np.linalg.norm(m1_vec)
    m2_norm = m2_vec / np.linalg.norm(m2_vec)
    hybrid_vec = (m1_norm + m2_norm) / math.sqrt(2.0)

    ccw_doublet = _synthesize_tangent_bessel_mode(
        m0, xx, yy, mask, radius_m=radius_m, m_order=-1, n_r_nodes=1
    )
    cw_doublet = _synthesize_tangent_bessel_mode(
        m0, xx, yy, mask, radius_m=radius_m, m_order=+1, n_r_nodes=1
    )

    cfg = TopologicalModeConfig(r_min_m=3e-9, r_max_m=146e-9, purity_threshold=0.70)
    res = classify_topological_modes(
        [
            TopologicalModeInput(mode_id="st_2", frequency_hz=6.0e9, mode_field=standing_vec),
            TopologicalModeInput(mode_id="hyb_12", frequency_hz=7.1e9, mode_field=hybrid_vec),
            TopologicalModeInput(mode_id="d_ccw", frequency_hz=8.20e9, mode_field=ccw_doublet),
            TopologicalModeInput(mode_id="d_cw", frequency_hz=8.75e9, mode_field=cw_doublet),
        ],
        equilibrium=m0,
        x_coords_m=axis,
        y_coords_m=axis,
        active_mask=mask,
        config=cfg,
    )

    st = res.modes[0]
    assert st.classification_status == "classified"
    assert st.rotary_sense == "standing"
    assert st.purity > 0.99
    assert abs(st.rotary_asymmetry) < 0.05
    assert abs(st.m) == 2

    hyb = res.modes[1]
    assert hyb.classification_status == "hybrid_unclassified"
    assert hyb.rotary_sense == "hybrid"
    assert hyb.purity < 0.70
    assert len(hyb.top_harmonics) >= 3
    top2 = {h.m: h.weight for h in hyb.top_harmonics[:2]}
    assert set(top2.keys()) == {1, 2}
    assert top2[1] == pytest.approx(0.5, abs=0.03)
    assert top2[2] == pytest.approx(0.5, abs=0.03)

    assert len(res.doublets) == 1
    dbl = res.doublets[0]
    assert dbl.n_r == 1
    assert dbl.abs_m == 1
    assert dbl.mode_minus_id == "d_ccw"
    assert dbl.mode_plus_id == "d_cw"
    assert dbl.splitting_hz == pytest.approx(0.55e9, rel=1e-12)


def test_phasor_convention_conjugation_invariance_and_chirality_independence() -> None:
    """Changing exp(+i*omega*t) <-> exp(-i*omega*t) with complex conjugation preserves physical CCW/CW without double reversal."""
    radius_m = 120e-9
    axis, xx, yy, _, _, mask = _disk_grid(radius_m=radius_m, n_xy=101)
    for eq_chirality in (+1, -1):
        m0 = _vortex_equilibrium(xx, yy, mask, polarity=1, chirality=eq_chirality)
        gamma = (math.pi / 2.0) if eq_chirality > 0 else (-math.pi / 2.0)
        basis = build_local_tangent_basis(
            m0, xx, yy, center_xy_m=(0.0, 0.0), vorticity=1, helicity_rad=gamma, active_mask=mask
        )
        rr = np.hypot(xx, yy)
        varphi = np.arctan2(yy, xx)
        alpha_0 = float(jn_zeros(1, 1)[0])
        radial_env = jv(1, alpha_0 * np.clip(rr / radius_m, 0.0, 1.0))
        # Elliptically polarized spin-wave mode in exp(+i*omega*t)
        elliptical_frame = basis.e1.astype(np.complex128) - 0.5j * basis.e2.astype(np.complex128)
        ccw_plus = np.where(
            mask[..., None],
            (radial_env * np.exp(-1j * varphi))[..., None] * elliptical_frame,
            0.0 + 0.0j,
        )
        # Exact same physical wave delta_m(t) = Re[ccw_plus * exp(+i*omega*t)] = Re[conj(ccw_plus) * exp(-i*omega*t)]
        ccw_minus_repr = np.conj(ccw_plus)

        res_plus = classify_topological_modes(
            [TopologicalModeInput(mode_id="m", frequency_hz=5e9, mode_field=ccw_plus)],
            equilibrium=m0,
            x_coords_m=axis,
            y_coords_m=axis,
            active_mask=mask,
            config=TopologicalModeConfig(
                r_min_m=4e-9, r_max_m=115e-9, phasor_convention="exp_plus_i_omega_t"
            ),
        ).modes[0]

        res_minus_conj = classify_topological_modes(
            [TopologicalModeInput(mode_id="m", frequency_hz=5e9, mode_field=ccw_minus_repr)],
            equilibrium=m0,
            x_coords_m=axis,
            y_coords_m=axis,
            active_mask=mask,
            config=TopologicalModeConfig(
                r_min_m=4e-9, r_max_m=115e-9, phasor_convention="exp_minus_i_omega_t"
            ),
        ).modes[0]

        # Unconjugated array interpreted under opposite phasor convention reverses physical propagation sense
        res_minus_unconj = classify_topological_modes(
            [TopologicalModeInput(mode_id="m", frequency_hz=5e9, mode_field=ccw_plus)],
            equilibrium=m0,
            x_coords_m=axis,
            y_coords_m=axis,
            active_mask=mask,
            config=TopologicalModeConfig(
                r_min_m=4e-9, r_max_m=115e-9, phasor_convention="exp_minus_i_omega_t"
            ),
        ).modes[0]

        assert res_plus.rotary_sense == "ccw"
        assert res_minus_conj.rotary_sense == "ccw"
        assert res_minus_conj.m == res_plus.m == -1
        assert res_minus_conj.rotary_asymmetry == pytest.approx(
            res_plus.rotary_asymmetry, abs=1e-12
        )
        assert res_minus_unconj.rotary_sense == "cw"
        assert res_minus_unconj.m == +1
        assert res_minus_unconj.rotary_asymmetry == pytest.approx(
            -res_plus.rotary_asymmetry, abs=1e-12
        )


def test_3d_thickness_index_nz_and_multi_core_roi_gate() -> None:
    radius_m = 120e-9
    lz_m = 30e-9
    nz = 7
    axis, xx, yy, _, _, mask_2d = _disk_grid(radius_m=radius_m, n_xy=81)
    z_axis = np.linspace(0.0, lz_m, nz, dtype=np.float64)
    m0_2d = _vortex_equilibrium(xx, yy, mask_2d, polarity=1, chirality=1)
    base_2d = _synthesize_tangent_bessel_mode(
        m0_2d, xx, yy, mask_2d, radius_m=radius_m, m_order=-1, n_r_nodes=0
    )

    m0_3d = np.broadcast_to(m0_2d[None, ...], (nz, *m0_2d.shape)).copy()
    mask_3d = np.broadcast_to(mask_2d[None, ...], (nz, *mask_2d.shape)).copy()
    profile_z1 = np.cos(1.0 * math.pi * z_axis / lz_m)[:, None, None, None]
    profile_z2 = np.cos(2.0 * math.pi * z_axis / lz_m)[:, None, None, None]
    mode_nz1 = base_2d[None, ...] * profile_z1
    mode_nz2 = base_2d[None, ...] * profile_z2

    res_3d = classify_topological_modes(
        [
            TopologicalModeInput(mode_id="flex_1", frequency_hz=9.0e9, mode_field=mode_nz1),
            TopologicalModeInput(mode_id="flex_2", frequency_hz=12.0e9, mode_field=mode_nz2),
        ],
        equilibrium=m0_3d,
        x_coords_m=axis,
        y_coords_m=axis,
        z_coords_m=z_axis,
        active_mask=mask_3d,
        config=TopologicalModeConfig(r_min_m=4e-9, r_max_m=115e-9, z_mode="profile_nz"),
    )
    assert res_3d.modes[0].n_z == 1
    assert res_3d.modes[1].n_z == 2
    assert res_3d.modes[0].purity > 0.99

    # Multi-core gate: two well-separated cores without localized ROI returns 'unsupported'
    m0_multi = _vortex_equilibrium(
        xx, yy, mask_2d, center_xy=(-50e-9, 0.0), core_radius_m=10e-9
    )
    second_core = np.hypot(xx - 55e-9, yy) <= 30e-9
    m0_right = _vortex_equilibrium(
        xx, yy, mask_2d, center_xy=(55e-9, 0.0), core_radius_m=10e-9
    )
    m0_multi[second_core] = m0_right[second_core]

    res_unbounded = classify_topological_modes(
        [TopologicalModeInput(mode_id="global", frequency_hz=3e9, mode_field=base_2d)],
        equilibrium=m0_multi,
        x_coords_m=axis,
        y_coords_m=axis,
        active_mask=mask_2d,
    )
    assert res_unbounded.texture_invariants.multi_core_detected is True
    assert res_unbounded.modes[0].classification_status == "unsupported"


# ── 4. Unstructured FEM FMMT v2 + FMVP v5 Binary Carrier & Node Permutation ──


def _align8(buf: bytearray) -> None:
    rem = len(buf) % 8
    if rem:
        buf.extend(b"\x00" * (8 - rem))


def _encode_fmmt_v2_triangles(
    positions_xyz: np.ndarray,
    triangles: np.ndarray,
) -> bytes:
    """Build a spec-compliant FMMT v2 binary buffer matching topologyCodec.ts."""
    node_count = int(positions_xyz.shape[0])
    facet_count = int(triangles.shape[0])
    facet_conn_count = facet_count * 3

    header = bytearray(64)
    header[0:4] = b"FMMT"
    header[4] = 2  # version 2
    header[5] = 1  # KIND_F64_U32
    struct.pack_into("<I", header, 8, node_count)
    struct.pack_into("<I", header, 12, 0)  # cellCount = 0
    struct.pack_into("<I", header, 16, facet_count)
    struct.pack_into("<I", header, 20, 0)  # cellConnectivityCount
    struct.pack_into("<I", header, 24, facet_conn_count)
    struct.pack_into("<I", header, 28, 0)  # cellMarkerCount
    struct.pack_into("<I", header, 32, 0)  # facetMarkerCount
    struct.pack_into("<I", header, 36, 64)  # headerLength = 64
    struct.pack_into("<I", header, 40, 0)
    struct.pack_into("<I", header, 44, 0)

    out = bytearray(header)
    # 1. positions (f64 * 3 * nodeCount)
    out.extend(np.asarray(positions_xyz, dtype="<f8").tobytes())
    _align8(out)
    # 2. cellTypes (0)
    # 3. cellOffsets (1 u32 = 0)
    out.extend(struct.pack("<I", 0))
    _align8(out)
    # 4. cellConnectivity (0)
    # 5. facetTypes (facetCount u32 = 1 for Tri3)
    out.extend(np.full(facet_count, 1, dtype="<u4").tobytes())
    _align8(out)
    # 6. facetRoles (facetCount u32 = 1)
    out.extend(np.full(facet_count, 1, dtype="<u4").tobytes())
    _align8(out)
    # 7. facetOffsets ((facetCount + 1) u32)
    offsets = np.arange(0, facet_conn_count + 1, 3, dtype="<u4")
    out.extend(offsets.tobytes())
    _align8(out)
    # 8. facetNodes
    out.extend(np.asarray(triangles, dtype="<u4").ravel().tobytes())
    _align8(out)
    # 9. cellMarkers (0), 10. facetMarkers (0)
    return bytes(out)


def _encode_fmvp_v5_explicit_nodes(
    values: np.ndarray,
    node_indices: np.ndarray,
    quantity_id: str = "mode",
) -> bytes:
    """Build a spec-compliant FMVP v5 binary payload with explicit_node_indices (code=1)."""
    vals = np.asarray(values, dtype="<f8")
    point_count, n_comp = vals.shape
    idx_arr = np.asarray(node_indices, dtype="<u4")
    assert idx_arr.shape == (point_count,)

    domain_bytes = b"dom-fem-v2"
    qty_bytes = quantity_id.encode("utf-8")

    meta = bytearray(88)
    meta[0:4] = b"FMMI"
    struct.pack_into("<H", meta, 4, 4)  # metadata version 4 for FMVP v5
    struct.pack_into("<H", meta, 8, len(domain_bytes))
    struct.pack_into("<Q", meta, 16, 1)  # topology_revision = 1
    meta[24:56] = bytes.fromhex("ab" * 32)
    struct.pack_into("<I", meta, 56, 1)  # indexing = 1 (explicit_node_indices)
    struct.pack_into("<I", meta, 60, point_count)
    struct.pack_into("<H", meta, 80, len(qty_bytes))

    # Variable tail: scope_kind(0), scope_id(0), domain, src_kind(0), src_id(0), field_gen(0), quantity
    meta.extend(domain_bytes)
    meta.extend(qty_bytes)
    meta.extend(idx_arr.tobytes())
    _align8(meta)

    header = bytearray(48)
    header[0:4] = b"FMVP"
    header[4] = 5  # version 5
    header[5] = 1  # KIND_F64
    header[6] = n_comp
    struct.pack_into("<I", header, 8, len(meta))
    struct.pack_into("<I", header, 12, point_count * n_comp)
    struct.pack_into("<I", header, 16, point_count)
    struct.pack_into("<I", header, 20, 1)
    struct.pack_into("<I", header, 24, 1)
    header[28:44] = qty_bytes[:16].ljust(16, b"\x00")

    return bytes(header) + bytes(meta) + vals.tobytes()


def _build_unstructured_disk_mesh(radius_m: float = 120e-9, n_rings: int = 28):
    from scipy.spatial import Delaunay

    pts: list[tuple[float, float]] = [(0.0, 0.0)]
    for ir in range(1, n_rings + 1):
        r = radius_m * (ir / n_rings)
        n_theta = max(12, int(round(2.0 * math.pi * ir)))
        for it in range(n_theta):
            ang = 2.0 * math.pi * (it + 0.5 * (ir % 2)) / n_theta
            pts.append((r * math.cos(ang), r * math.sin(ang)))
    xy = np.asarray(pts, dtype=np.float64)
    tri = Delaunay(xy).simplices.astype(np.uint32)
    # Ensure positive +z counter-clockwise triangle orientation
    p0, p1, p2 = xy[tri[:, 0]], xy[tri[:, 1]], xy[tri[:, 2]]
    signed_area2 = (p1[:, 0] - p0[:, 0]) * (p2[:, 1] - p0[:, 1]) - (
        p1[:, 1] - p0[:, 1]
    ) * (p2[:, 0] - p0[:, 0])
    flip = signed_area2 < 0.0
    tri[flip, 1], tri[flip, 2] = tri[flip, 2].copy(), tri[flip, 1].copy()
    positions = np.column_stack([xy, np.zeros(xy.shape[0], dtype=np.float64)])
    return positions, tri


def test_unstructured_fem_fmmt_v2_and_fmvp_v5_bessel_mode_and_node_permutation_invariance() -> None:
    """FEM FMMT v2 + FMVP v5 classification achieves Pi_m > 0.99 and is invariant to arbitrary node order."""
    radius_m = 120e-9
    positions, triangles = _build_unstructured_disk_mesh(radius_m=radius_m, n_rings=30)
    n_nodes = positions.shape[0]
    xx = positions[:, 0]
    yy = positions[:, 1]
    mask_1d = np.ones(n_nodes, dtype=bool)

    m0_nodes = _vortex_equilibrium(xx, yy, mask_1d, polarity=1, chirality=1)
    mode_nodes = _synthesize_tangent_bessel_mode(
        m0_nodes, xx, yy, mask_1d, radius_m=radius_m, m_order=-2, n_r_nodes=1
    )
    interleaved_mode = np.column_stack(
        [
            mode_nodes[:, 0].real,
            mode_nodes[:, 0].imag,
            mode_nodes[:, 1].real,
            mode_nodes[:, 1].imag,
            mode_nodes[:, 2].real,
            mode_nodes[:, 2].imag,
        ]
    )

    fmmt_bytes = _encode_fmmt_v2_triangles(positions, triangles)
    decoded_topo = decode_fmmt_topology(fmmt_bytes)
    assert isinstance(decoded_topo, DecodedFmmtTopology)
    assert decoded_topo.version == 2
    assert decoded_topo.node_count == n_nodes

    natural_idx = np.arange(n_nodes, dtype=np.uint32)
    m0_fmvp = _encode_fmvp_v5_explicit_nodes(m0_nodes, natural_idx, quantity_id="m")
    mode_fmvp = _encode_fmvp_v5_explicit_nodes(
        interleaved_mode, natural_idx, quantity_id="eigenmode"
    )

    # Permute the FMVP payload row order AND explicit_node_indices!
    rng = np.random.default_rng(20261225)
    perm = rng.permutation(n_nodes).astype(np.uint32)
    m0_fmvp_perm = _encode_fmvp_v5_explicit_nodes(
        m0_nodes[perm], perm, quantity_id="m"
    )
    mode_fmvp_perm = _encode_fmvp_v5_explicit_nodes(
        interleaved_mode[perm], perm, quantity_id="eigenmode"
    )

    cfg = TopologicalModeConfig(r_min_m=5e-9, r_max_m=114e-9, n_r=96, n_phi=192)
    carrier_nat = FemMeshModeCarrier.from_binary(
        fmmt_bytes=fmmt_bytes, equilibrium_fmvp_bytes=m0_fmvp
    )
    carrier_perm = FemMeshModeCarrier.from_binary(
        fmmt_bytes=fmmt_bytes, equilibrium_fmvp_bytes=m0_fmvp_perm
    )

    res_nat = classify_topological_modes(
        [TopologicalModeInput.from_fmvp("fem_m", 7.4e9, mode_fmvp)],
        fem_carrier=carrier_nat,
        config=cfg,
    )
    res_perm = classify_topological_modes(
        [TopologicalModeInput.from_fmvp("fem_m", 7.4e9, mode_fmvp_perm)],
        fem_carrier=carrier_perm,
        config=cfg,
    )

    rec_nat = res_nat.modes[0]
    rec_perm = res_perm.modes[0]
    assert rec_nat.classification_status == "classified"
    assert rec_nat.purity > 0.99
    assert rec_nat.m == -2
    assert rec_nat.n_r == 1
    assert rec_nat.rotary_sense == "ccw"

    # Machine-precision invariance under arbitrary FMVP node-index permutation!
    assert res_perm.texture_invariants.Q == pytest.approx(
        res_nat.texture_invariants.Q, abs=1e-12
    )
    assert rec_perm.purity == pytest.approx(rec_nat.purity, abs=1e-12)
    assert rec_perm.rotary_asymmetry == pytest.approx(
        rec_nat.rotary_asymmetry, abs=1e-12
    )
    assert rec_perm.core_localization_eta == pytest.approx(
        rec_nat.core_localization_eta, abs=1e-12
    )
    assert rec_perm.m == rec_nat.m
    assert rec_perm.n_r == rec_nat.n_r


def test_analytical_gyrotropic_reference_frequency() -> None:
    ref = compute_analytical_gyrotropic_frequency_hz(
        kappa_n_per_m=1.2e-3,
        ms_a_per_m=8.0e5,
        thickness_m=20e-9,
        q_top=0.5,
    )
    assert ref.model_tag == "ANALYTIC MODEL"
    assert ref.gyrocoupling_z_n_s_per_m < 0.0
    assert ref.frequency_hz == pytest.approx(
        1.2e-3 / (2.0 * math.pi * abs(ref.gyrocoupling_z_n_s_per_m)), rel=1e-12
    )


@pytest.mark.parametrize("polarity", [1, -1])
def test_stereographic_gauge_identity_and_ring_coverage_rejection(polarity: int) -> None:
    """Verifies eq-1080-spherical-stereographic-basis gauge identity for P=+-1 and <0.75 ring rejection."""
    axis, xx, yy, rr, _, mask = _disk_grid(radius_m=120e-9, n_xy=81)
    m0 = _skyrmion_equilibrium(
        xx, yy, mask, polarity=polarity, vorticity=1, helicity_rad=0.4, radius_m=36e-9, wall_m=9e-9
    )
    basis = build_local_tangent_basis(
        m0,
        xx,
        yy,
        center_xy_m=(0.0, 0.0),
        vorticity=1,
        helicity_rad=0.4,
        polarity=polarity,
        active_mask=mask,
    )
    st1 = basis.stereographic_e1[mask]
    st2 = basis.stereographic_e2[mask]
    m0_u = basis.m0_unit[mask]
    assert np.allclose(np.linalg.norm(st1, axis=-1), 1.0, atol=1e-12)
    assert np.allclose(np.linalg.norm(st2, axis=-1), 1.0, atol=1e-12)
    assert np.allclose(np.cross(st1, st2), m0_u, atol=1e-12)
    # C^infty smooth core limit at center (40, 40): stereographic_e1 -> x_hat, stereographic_e2 -> P y_hat
    assert basis.stereographic_e1[40, 40, 0] > 0.999
    assert basis.stereographic_e2[40, 40, 1] * polarity > 0.999

    # Gauge identity away from poles: psi_stereo = P * exp(i * P * phi_0) * psi_sph
    unmasked = mask & (~basis.pole_mask)
    rng = np.random.default_rng(42 + polarity)
    rand_mode = rng.normal(size=(*xx.shape, 3)) + 1j * rng.normal(size=(*xx.shape, 3))
    psi_sph = basis.chi_pole * (
        np.sum(basis.e_theta * rand_mode, axis=-1) + 1j * np.sum(basis.e_phi * rand_mode, axis=-1)
    )
    psi_stereo = (
        np.sum(basis.stereographic_e1 * rand_mode, axis=-1)
        + 1j * np.sum(basis.stereographic_e2 * rand_mode, axis=-1)
    )
    gauge = float(polarity) * np.exp(1j * float(polarity) * basis.phi_0_continued)
    assert np.allclose(psi_stereo[unmasked], (gauge * psi_sph)[unmasked], atol=1e-12)

    # Half-disk mask (< 0.75 angular coverage on every ring around (0, 0)) must return 'under_resolved'
    half_mask = mask & (xx >= 0.0)
    mode_vec = _synthesize_tangent_bessel_mode(
        m0, xx, yy, half_mask, radius_m=120e-9, m_order=1, n_r_nodes=0
    )
    res_half = classify_topological_modes(
        [TopologicalModeInput(mode_id="half", frequency_hz=3.5e9, mode_field=mode_vec)],
        equilibrium=m0,
        x_coords_m=axis,
        y_coords_m=axis,
        active_mask=half_mask,
        config=TopologicalModeConfig(
            center_mode="manual",
            center_xy_m=(0.0, 0.0),
            r_min_m=10e-9,
            r_max_m=90e-9,
        ),
    )
    assert res_half.modes[0].classification_status == "under_resolved"
