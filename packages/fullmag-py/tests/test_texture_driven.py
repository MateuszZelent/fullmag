"""Unit and physics-gate tests for driven RF response, circular dichroism, Krein diagnostics, and branch tracking (Task 17)."""

from __future__ import annotations

import math

import numpy as np
import pytest

from fullmag.analysis.textures_driven import (
    CircularDichroismResult,
    LinearDriveResponseSlice,
    SweepSpectrumStep,
    SweepTrackedMode,
    compute_circular_dichroism_spectrum,
    compute_krein_symplectic_inner_product,
    compute_rf_selection_and_modal_diagnostics,
    track_mode_branches_and_anticrossings,
)


def _lorentzian_ccw_cw_tensor(
    freqs_hz: np.ndarray,
    *,
    f_ccw_hz: float = 1.8e9,
    f_cw_hz: float = 5.4e9,
    gamma_hz: float = 0.20e9,
    amp_ccw: float = 12.0,
    amp_cw: float = 9.0,
) -> np.ndarray:
    """Analytical 2x2 susceptibility tensor in canonical exp(+i*omega*t) convention.

    In exp(+i*omega*t), passive causal absorption has chi''_+- = -Im(chi_+-) > 0:
      chi_-(f) = amp_ccw * gamma / ((f_ccw - f) + i * gamma)   [pure CCW pole]
      chi_+(f) = amp_cw  * gamma / ((f_cw  - f) + i * gamma)   [pure CW pole]

    Since chi_+- = 0.5 * (chi_xx + chi_yy +- i*(chi_xy - chi_yx)) with rotational symmetry
    chi_xx = chi_yy and chi_yx = -chi_xy:
      chi_xx = chi_yy = 0.5 * (chi_+ + chi_-)
      chi_xy = -chi_yx = (chi_+ - chi_-) / (2i) = -0.5j * (chi_+ - chi_-)
    """
    chi_minus = amp_ccw * gamma_hz / ((f_ccw_hz - freqs_hz) + 1j * gamma_hz)
    chi_plus = amp_cw * gamma_hz / ((f_cw_hz - freqs_hz) + 1j * gamma_hz)

    chi = np.zeros((freqs_hz.size, 2, 2), dtype=np.complex128)
    diag = 0.5 * (chi_plus + chi_minus)
    off = -0.5j * (chi_plus - chi_minus)
    chi[:, 0, 0] = diag
    chi[:, 1, 1] = diag
    chi[:, 0, 1] = off
    chi[:, 1, 0] = -off
    return chi


def test_circular_dichroism_from_full_tensor_and_paired_hx_hy_drives() -> None:
    """D_CD approaches +1 at CCW resonance and -1 at CW resonance; paired hx/hy matches tensor."""
    freqs = np.linspace(0.5e9, 7.5e9, 281, dtype=np.float64)
    f_ccw, f_cw = 1.8e9, 5.4e9
    tensor = _lorentzian_ccw_cw_tensor(freqs, f_ccw_hz=f_ccw, f_cw_hz=f_cw)

    res_tensor = compute_circular_dichroism_spectrum(
        frequencies_hz=freqs,
        susceptibility_tensor=tensor,
        phasor_convention="exp_plus_i_omega_t",
    )
    assert isinstance(res_tensor, CircularDichroismResult)

    idx_ccw = int(np.argmin(np.abs(freqs - f_ccw)))
    idx_cw = int(np.argmin(np.abs(freqs - f_cw)))

    # At CCW resonance: chi''_- >> chi''_+ => D_CD -> +1
    assert res_tensor.chi_minus_imag_loss[idx_ccw] > 10.0
    assert res_tensor.d_cd[idx_ccw] > 0.98
    # At CW resonance: chi''_+ >> chi''_- => D_CD -> -1
    assert res_tensor.chi_plus_imag_loss[idx_cw] > 8.0
    assert res_tensor.d_cd[idx_cw] < -0.98

    # Reconstruct identical tensor from paired linear drives h_x = (100, 0, 0), h_y = (0, 100, 0)
    h0 = 100.0
    m_from_hx = np.column_stack(
        [h0 * tensor[:, 0, 0], h0 * tensor[:, 1, 0], np.zeros_like(freqs)]
    )
    m_from_hy = np.column_stack(
        [h0 * tensor[:, 0, 1], h0 * tensor[:, 1, 1], np.zeros_like(freqs)]
    )
    eq_state = np.array([[0.0, 0.0, 1.0], [1.0, 0.0, 0.0]], dtype=np.float64)

    drive_x = LinearDriveResponseSlice(
        frequencies_hz=freqs,
        excitation_field_a_per_m=(h0, 0.0, 0.0),
        mean_magnetization_complex=m_from_hx,
        equilibrium_id="relax_vortex_01",
        equilibrium_m0=eq_state,
        phasor_convention="exp_plus_i_omega_t",
    )
    drive_y = LinearDriveResponseSlice(
        frequencies_hz=freqs,
        excitation_field_a_per_m=(0.0, h0, 0.0),
        mean_magnetization_complex=m_from_hy,
        equilibrium_id="relax_vortex_01",
        equilibrium_m0=eq_state,
        phasor_convention="exp_plus_i_omega_t",
    )
    res_paired = compute_circular_dichroism_spectrum(
        drive_x=drive_x,
        drive_y=drive_y,
    )
    assert np.allclose(res_paired.d_cd, res_tensor.d_cd, atol=1e-12)
    assert np.allclose(
        res_paired.chi_minus_imag_loss, res_tensor.chi_minus_imag_loss, atol=1e-12
    )
    assert np.allclose(
        res_paired.chi_plus_imag_loss, res_tensor.chi_plus_imag_loss, atol=1e-12
    )


def test_circular_dichroism_reversed_phasor_zero_denom_and_refusals() -> None:
    """Reversed phasor convention with conjugated tensor preserves D_CD; single drive or mismatched equilibrium fails closed."""
    freqs = np.array([1.8e9, 3.6e9, 5.4e9], dtype=np.float64)
    tensor_plus = _lorentzian_ccw_cw_tensor(freqs)
    # Zero out middle frequency absorption completely to test zero-denominator safety
    tensor_plus[1] = 0.0 + 0.0j
    tensor_minus = np.conj(tensor_plus)

    res_p = compute_circular_dichroism_spectrum(
        frequencies_hz=freqs,
        susceptibility_tensor=tensor_plus,
        phasor_convention="exp_plus_i_omega_t",
    )
    res_m = compute_circular_dichroism_spectrum(
        frequencies_hz=freqs,
        susceptibility_tensor=tensor_minus,
        phasor_convention="exp_minus_i_omega_t",
    )
    assert res_p.valid_mask.tolist() == [True, False, True]
    assert math.isnan(float(res_p.d_cd[1]))  # Never clipped to 0 or +-1!
    assert res_m.d_cd[0] == pytest.approx(res_p.d_cd[0], abs=1e-12)
    assert res_m.d_cd[2] == pytest.approx(res_p.d_cd[2], abs=1e-12)

    # Refusal 1: single linear drive only
    single = LinearDriveResponseSlice(
        frequencies_hz=freqs,
        excitation_field_a_per_m=(100.0, 0.0, 0.0),
        mean_magnetization_complex=np.ones((3, 3), dtype=np.complex128),
        equilibrium_id="eq1",
    )
    with pytest.raises(ValueError, match="paired"):
        compute_circular_dichroism_spectrum(drive_x=single)

    # Refusal 2: two collinear drives (both along x)
    collinear = LinearDriveResponseSlice(
        frequencies_hz=freqs,
        excitation_field_a_per_m=(200.0, 0.0, 0.0),
        mean_magnetization_complex=np.ones((3, 3), dtype=np.complex128),
        equilibrium_id="eq1",
    )
    with pytest.raises(ValueError, match="linearly independent"):
        compute_circular_dichroism_spectrum(drive_x=single, drive_y=collinear)

    # Refusal 3: mismatched equilibrium states
    mismatched_eq = LinearDriveResponseSlice(
        frequencies_hz=freqs,
        excitation_field_a_per_m=(0.0, 100.0, 0.0),
        mean_magnetization_complex=np.ones((3, 3), dtype=np.complex128),
        equilibrium_id="different_relax_stage",
    )
    with pytest.raises(ValueError, match="equilibrium"):
        compute_circular_dichroism_spectrum(drive_x=single, drive_y=mismatched_eq)


def test_rf_selection_rules_krein_orthogonality_and_verba_korber_metrics() -> None:
    """Breathing couples to h_z, CCW/CW couple selectively to h_-/h_+, quadrupole is RF-dark, and Q_top != Q_factor."""
    axis = np.linspace(-100e-9, 100e-9, 81, dtype=np.float64)
    xx, yy = np.meshgrid(axis, axis, indexing="xy")
    rr = np.hypot(xx, yy)
    phi = np.arctan2(yy, xx)
    active = rr <= 100e-9
    n_pts = int(np.sum(active))
    weights = np.full(n_pts, (axis[1] - axis[0]) ** 2 * 10e-9, dtype=np.float64)
    r_pts = rr[active]
    phi_pts = phi[active]

    # Uniform out-of-plane m0 = +z with topological reference Q_top = -1.0 (kept distinct from Q_factor!)
    m0_pts = np.column_stack(
        [np.zeros(n_pts), np.zeros(n_pts), np.ones(n_pts)]
    )

    env = np.cos(0.5 * math.pi * (r_pts / 100e-9))
    env_quad = np.sin(math.pi * (r_pts / 100e-9))
    # 1) Spatial uniform/radial CCW Larmor mode in exp(+i*omega*t): (x_hat - i y_hat)/sqrt(2) -> couples to e_- = (x_hat - i y_hat)/sqrt(2)!
    # Note e_-^dagger . m = (x_hat + i y_hat)/sqrt(2) . (x_hat - i y_hat)/sqrt(2) = (1 + 1)/2 = 1!
    mode_ccw_uniform = np.column_stack(
        [env / math.sqrt(2.0), -1j * env / math.sqrt(2.0), np.zeros(n_pts)]
    )
    # 2) Quadrupole |m_lab| = 2 mode (vanishes at r = 0 as r^2): spatial exp(i * 2 * phi) -> integrates to zero against uniform RF!
    mode_quad = np.column_stack(
        [
            env_quad * np.exp(1j * 2.0 * phi_pts) / math.sqrt(2.0),
            -1j * env_quad * np.exp(1j * 2.0 * phi_pts) / math.sqrt(2.0),
            np.zeros(n_pts),
        ]
    )
    # 3) Breathing axial fluctuation delta_mz (radial m=0) -> couples strictly to h_z!
    mode_breath_z = np.column_stack(
        [np.zeros(n_pts), np.zeros(n_pts), env.astype(np.complex128)]
    )

    # Krein orthogonality between mode_ccw_uniform and mode_quad
    q_11 = compute_krein_symplectic_inner_product(
        mode_ccw_uniform, mode_ccw_uniform, m0_pts, weights=weights
    )
    q_12 = compute_krein_symplectic_inner_product(
        mode_ccw_uniform, mode_quad, m0_pts, weights=weights
    )
    assert abs(q_11.real) > 0.0
    assert abs(q_11.imag) < 1e-24
    assert abs(q_12) / abs(q_11) < 1e-12

    diag_ccw = compute_rf_selection_and_modal_diagnostics(
        mode_ccw_uniform,
        frequency_hz=4.0e9,
        equilibrium_m0=m0_pts,
        weights=weights,
        alpha=0.01,
        q_top=-1.0,
    )
    # Pure circular precession => E_nu = 1.0, alpha_eff = 0.01, Q_factor = 1 / (2 * 0.01) = 50.0 != Q_top (-1.0)
    assert diag_ccw.ellipticity_factor == pytest.approx(1.0, rel=1e-10)
    assert diag_ccw.alpha_eff == pytest.approx(0.01, rel=1e-10)
    assert diag_ccw.Q_factor == pytest.approx(50.0, rel=1e-10)
    assert diag_ccw.Q_top == pytest.approx(-1.0, rel=1e-12)
    assert diag_ccw.Q_factor != diag_ccw.Q_top
    assert diag_ccw.tau_nu_s == pytest.approx(1.0 / (2.0 * math.pi * 4.0e9 * 0.01), rel=1e-10)
    assert 0.4 < diag_ccw.veff_ratio <= 1.0
    assert diag_ccw.rf_coupling.eta_minus > 0.70
    assert diag_ccw.rf_coupling.eta_x + diag_ccw.rf_coupling.eta_y == pytest.approx(
        diag_ccw.rf_coupling.eta_minus, rel=1e-12
    )
    assert diag_ccw.rf_coupling.eta_plus < 1e-12
    assert diag_ccw.rf_coupling.eta_z < 1e-12
    # Missing energy normalization blocks modal_energy_j explicitly
    assert diag_ccw.modal_energy_j is None
    assert "modal_energy_j" in diag_ccw.blocked_observables

    diag_quad = compute_rf_selection_and_modal_diagnostics(
        mode_quad,
        frequency_hz=7.0e9,
        equilibrium_m0=m0_pts,
        weights=weights,
        alpha=0.01,
    )
    assert diag_quad.rf_coupling.eta_x < 1e-10
    assert diag_quad.rf_coupling.eta_y < 1e-10
    assert diag_quad.rf_coupling.eta_z < 1e-10
    assert diag_quad.rf_coupling.eta_plus < 1e-10
    assert diag_quad.rf_coupling.eta_minus < 1e-10

    diag_breath = compute_rf_selection_and_modal_diagnostics(
        mode_breath_z,
        frequency_hz=9.0e9,
        equilibrium_m0=m0_pts,
        weights=weights,
        alpha=0.01,
    )
    assert diag_breath.rf_coupling.eta_z > 0.70
    assert diag_breath.rf_coupling.eta_x < 1e-12
    assert diag_breath.rf_coupling.eta_y < 1e-12


def test_branch_and_anticrossing_tracking_invariant_under_random_mode_permutation() -> None:
    """Two-level avoided crossing with gap 2g = 0.60 GHz is recovered identically when raw mode indices are shuffled."""
    n_pts = 32
    # Two orthogonal diabatic spatial basis modes |psi_A>, |psi_B> + a third spectator mode |psi_C>
    rng = np.random.default_rng(42)
    q_mat, _ = np.linalg.qr(rng.standard_normal((n_pts, 3)))
    psi_a = np.column_stack([q_mat[:, 0], -1j * q_mat[:, 0], np.zeros(n_pts)]) / math.sqrt(2.0)
    psi_b = np.column_stack([q_mat[:, 1], -1j * q_mat[:, 1], np.zeros(n_pts)]) / math.sqrt(2.0)
    psi_c = np.column_stack([q_mat[:, 2], -1j * q_mat[:, 2], np.zeros(n_pts)]) / math.sqrt(2.0)
    m0 = np.column_stack([np.zeros(n_pts), np.zeros(n_pts), np.ones(n_pts)])

    # Control parameter B in [0, 100] mT; bare frequencies cross at B0 = 50 mT with coupling g = 0.30 GHz (2g = 0.60 GHz)
    b_vals = np.linspace(0.0, 0.100, 41, dtype=np.float64)
    b0 = 0.050
    g_hz = 0.30e9

    steps_ordered: list[SweepSpectrumStep] = []
    steps_shuffled: list[SweepSpectrumStep] = []

    for step_idx, b in enumerate(b_vals):
        fa = 5.0e9 + 40.0e9 * (b - b0)  # slopes up
        fb = 5.0e9 - 20.0e9 * (b - b0)  # slopes down
        fc = 9.5e9 + 5.0e9 * b          # spectator

        # Exact 2x2 coupled Hamiltonian [[fa, g], [g, fb]]
        h2 = np.array([[fa, g_hz], [g_hz, fb]], dtype=np.float64)
        evals, evecs = np.linalg.eigh(h2)
        # Apply arbitrary step-dependent random U(1) gauge phases to eigenvectors!
        ph0 = np.exp(1j * float(rng.uniform(-math.pi, math.pi)))
        ph1 = np.exp(1j * float(rng.uniform(-math.pi, math.pi)))
        ph2 = np.exp(1j * float(rng.uniform(-math.pi, math.pi)))

        v_low = ph0 * (evecs[0, 0] * psi_a + evecs[1, 0] * psi_b)
        v_high = ph1 * (evecs[0, 1] * psi_a + evecs[1, 1] * psi_b)
        v_spec = ph2 * psi_c

        modes_list = [
            SweepTrackedMode(raw_index=0, frequency_hz=float(evals[0]), mode_vector=v_low),
            SweepTrackedMode(raw_index=1, frequency_hz=float(evals[1]), mode_vector=v_high),
            SweepTrackedMode(raw_index=2, frequency_hz=float(fc), mode_vector=v_spec),
        ]
        steps_ordered.append(
            SweepSpectrumStep(parameter_value=float(b), equilibrium_m0=m0, modes=tuple(modes_list))
        )

        perm = rng.permutation(3)
        shuffled_modes = [
            SweepTrackedMode(
                raw_index=int(k),
                frequency_hz=modes_list[int(p)].frequency_hz,
                mode_vector=modes_list[int(p)].mode_vector,
            )
            for k, p in enumerate(perm)
        ]
        steps_shuffled.append(
            SweepSpectrumStep(parameter_value=float(b), equilibrium_m0=m0, modes=tuple(shuffled_modes))
        )

    tracked_ord = track_mode_branches_and_anticrossings(steps_ordered)
    tracked_shuf = track_mode_branches_and_anticrossings(steps_shuffled)

    # Sort branches by initial frequency at step 0 for canonical comparison
    b_ord = sorted(tracked_ord.branches, key=lambda br: br.frequencies_hz[0])
    b_shuf = sorted(tracked_shuf.branches, key=lambda br: br.frequencies_hz[0])
    assert len(b_ord) == len(b_shuf) == 3
    for bo, bs in zip(b_ord, b_shuf):
        assert np.allclose(bo.frequencies_hz, bs.frequencies_hz, rtol=1e-12, atol=1e-6)

    # Avoided crossing gap 2g = 0.60 GHz at B = 50 mT recovered identically in both!
    assert len(tracked_ord.anticrossings) >= 1
    assert len(tracked_shuf.anticrossings) == len(tracked_ord.anticrossings)
    ac_ord = min(tracked_ord.anticrossings, key=lambda a: a.gap_2g_hz)
    ac_shuf = min(tracked_shuf.anticrossings, key=lambda a: a.gap_2g_hz)
    assert ac_ord.gap_2g_hz == pytest.approx(2.0 * g_hz, rel=0.02)
    assert ac_shuf.gap_2g_hz == pytest.approx(ac_ord.gap_2g_hz, rel=1e-12)
    assert ac_shuf.parameter_at_min_gap == pytest.approx(b0, abs=0.002)
