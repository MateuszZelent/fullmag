"""Unit tests for waveguide spin-wave probes and directional S-matrix scattering (Task 14)."""

from __future__ import annotations

import cmath
import math
import numpy as np
import pytest

from fullmag.analysis.textures.probes import (
    CrossSectionProbeV1,
    WaveguideProbeSetV1,
    project_transverse_modes,
    subtract_probe_equilibrium,
)
from fullmag.analysis.textures.scattering import (
    WaveguideBranchSpec,
    analyze_waveguide_scattering,
    decompose_directional_waves,
    make_branch_from_dispersion,
)


def test_probe_equilibrium_subtraction_and_antisymmetric_transverse_branches() -> None:
    nt = 128
    ny = 40
    width = 200.0e-9
    y = (np.arange(ny, dtype=np.float64) + 0.5) * (width / ny)
    weights = np.full(ny, width / ny, dtype=np.float64)
    times = np.arange(nt, dtype=np.float64) * 5.0e-12

    # Equilibrium m0 along +z, dynamic perturbation mixing n=0 (even) and n=1 (odd!) transverse modes
    m0 = np.zeros((ny, 3), dtype=np.float64)
    m0[:, 2] = 1.0

    phi0 = np.ones(ny, dtype=np.float64) / math.sqrt(width)
    phi1 = math.sqrt(2.0 / width) * np.cos(math.pi * y / width)
    f0, f1 = 8.0e9, 12.0e9
    a0_t = 0.02 * np.cos(2.0 * math.pi * f0 * times)
    a1_t = 0.03 * np.sin(2.0 * math.pi * f1 * times)

    m_dyn = np.broadcast_to(m0[None, :, :], (nt, ny, 3)).copy()
    m_dyn[:, :, 0] += a0_t[:, None] * phi0[None, :] + a1_t[:, None] * phi1[None, :]

    probe = CrossSectionProbeV1(
        probe_id="L0",
        position_s_m=-200.0e-9,
        transverse_coords_m=y,
        quadrature_weights_m=weights,
        times_s=times,
        magnetization=m_dyn,
        equilibrium_m=m0,
        side="left",
    )
    fluct = subtract_probe_equilibrium(probe, component="x")
    # Notice naive transverse average completely misses the antisymmetric phi1 mode,
    # whereas project_transverse_modes recovers BOTH branches cleanly!
    modes = project_transverse_modes(
        fluct,
        n_modes=2,
        waveguide_width_m=width,
        boundary_condition="free",
    )
    assert np.allclose(modes.branch_signals[:, 0], a0_t, atol=1.0e-4)
    assert np.allclose(modes.branch_signals[:, 1], a1_t, atol=1.0e-4)

    # Mismatched equilibrium shape must raise ValueError
    with pytest.raises(ValueError, match="equilibrium"):
        subtract_probe_equilibrium(probe, equilibrium_m=np.zeros((ny + 3, 3)))


def test_directional_separation_uses_energy_flux_not_bare_sign_k() -> None:
    # Backward-volume-like spin wave branch where v_g = d(omega)/dk < 0 for k > 0!
    # Therefore k = -25e6 rad/m has v_g > 0 (+x energy flux!), while k = +25e6 rad/m has v_g < 0 (-x energy flux!).
    k_mag = 25.0e6
    branch_bv = make_branch_from_dispersion(
        branch_id="bv_n0",
        k_roots_rad_m=(+k_mag, -k_mag),
        group_velocities_m_s=(-1200.0, +1200.0),
        modal_norm=1.0,
    )
    assert branch_bv.k_plus_flux_rad_m == pytest.approx(-k_mag)
    assert branch_bv.k_minus_flux_rad_m == pytest.approx(+k_mag)

    planes = np.array([-300.0e-9, -275.0e-9, -240.0e-9], dtype=np.float64)
    x_ref = -200.0e-9
    # Synthesize phasors under exp(+i*omega*t): Psi(x) = A_plus * exp(-i k_plus (x - x_ref)) + B_minus * exp(-i k_minus (x - x_ref))
    a_inc_true = 0.04 * cmath.exp(1j * 0.35)
    b_ref_true = 0.015 * cmath.exp(-1j * 1.10)
    dx = planes - x_ref
    phasors = a_inc_true * np.exp(-1j * branch_bv.k_plus_flux_rad_m * dx) + b_ref_true * np.exp(
        -1j * branch_bv.k_minus_flux_rad_m * dx
    )

    dec = decompose_directional_waves(
        planes,
        phasors,
        branch_bv,
        reference_position_m=x_ref,
    )
    assert dec.quality_code == "ok"
    assert dec.condition_number < 10.0
    assert dec.forward_flux_amp == pytest.approx(a_inc_true, rel=1.0e-10)
    assert dec.backward_flux_amp == pytest.approx(b_ref_true, rel=1.0e-10)

    # Single-plane directional split MUST be refused
    with pytest.raises(ValueError, match="at least 2"):
        decompose_directional_waves(planes[:1], phasors[:1], branch_bv, reference_position_m=x_ref)


def test_two_branch_scattering_power_Empty_reference_group_delay_and_cutoffs() -> None:
    nt = 400
    dt = 5.0e-12  # T = 2.0 ns -> df = 0.5 GHz
    times = np.arange(nt, dtype=np.float64) * dt
    f0 = 10.0e9  # exact DFT bin m = 20

    left_planes = np.array([-320.0e-9, -285.0e-9, -250.0e-9], dtype=np.float64)
    right_planes = np.array([250.0e-9, 285.0e-9, 320.0e-9], dtype=np.float64)
    x_ref_l, x_ref_r = -200.0e-9, 200.0e-9

    # Two transverse branches at 10 GHz with DIFFERENT modal energy fluxes (F_0 = 1.0, F_1 = 0.64)
    # plus modest spatial background damping kappa = 0.4e6 1/m
    kappa = 0.4e6
    b0 = WaveguideBranchSpec(
        branch_id="n0",
        k_plus_flux_rad_m=30.0e6,
        k_minus_flux_rad_m=-30.0e6,
        spatial_damping_per_m=kappa,
        modal_energy_flux_plus=1.0,
        modal_energy_flux_minus=1.0,
    )
    b1 = WaveguideBranchSpec(
        branch_id="n1",
        k_plus_flux_rad_m=18.0e6,
        k_minus_flux_rad_m=-18.0e6,
        spatial_damping_per_m=kappa,
        modal_energy_flux_plus=0.64,
        modal_energy_flux_minus=0.64,
    )

    # Unitary lossless scatterer between x_ref_l and x_ref_r:
    # Incident in branch 0 with A_in = 1.0:
    # Power budget: T_00 = 0.55, R_00 = 0.20, mode-converted T_10 = 0.15, R_10 = 0.10 -> sum = 1.00!
    a_in = 0.05 + 0.0j
    t00_true = math.sqrt(0.55) * cmath.exp(-1j * 0.6)
    r00_true = math.sqrt(0.20) * cmath.exp(1j * 1.2)
    t10_true = math.sqrt(0.15 * (1.0 / 0.64)) * cmath.exp(-1j * 0.3)
    r10_true = math.sqrt(0.10 * (1.0 / 0.64)) * cmath.exp(1j * 0.7)

    def _synth_side_signals(
        planes: np.ndarray,
        x_ref: float,
        amps_plus: tuple[complex, complex],
        amps_minus: tuple[complex, complex],
    ) -> np.ndarray:
        # Shape (Nt, N_planes, N_branches)
        out = np.zeros((nt, len(planes), 2), dtype=np.float64)
        omega = 2.0 * math.pi * f0
        for ib, br in enumerate((b0, b1)):
            dx = planes - x_ref
            phasor_p = amps_plus[ib] * np.exp((-1j * br.k_plus_flux_rad_m - br.spatial_damping_per_m) * dx)
            phasor_m = amps_minus[ib] * np.exp((-1j * br.k_minus_flux_rad_m + br.spatial_damping_per_m) * dx)
            tot = phasor_p + phasor_m
            out[:, :, ib] = np.real(tot[None, :] * np.exp(1j * omega * times[:, None]))
        return out

    left_sig = _synth_side_signals(
        left_planes,
        x_ref_l,
        amps_plus=(a_in, 0.0j),
        amps_minus=(a_in * r00_true, a_in * r10_true),
    )
    right_sig = _synth_side_signals(
        right_planes,
        x_ref_r,
        amps_plus=(a_in * t00_true, a_in * t10_true),
        amps_minus=(0.0j, 0.0j),
    )

    # Empty waveguide reference (free propagation from x_ref_l to x_ref_r with distance L_gap = 400 nm)
    l_gap = x_ref_r - x_ref_l
    t00_empty = cmath.exp((-1j * b0.k_plus_flux_rad_m - b0.spatial_damping_per_m) * l_gap)
    left_empty = _synth_side_signals(left_planes, x_ref_l, (a_in, 0.0j), (0.0j, 0.0j))
    right_empty = _synth_side_signals(right_planes, x_ref_r, (a_in * t00_empty, 0.0j), (0.0j, 0.0j))

    ref_res = analyze_waveguide_scattering(
        left_planes_m=left_planes,
        left_branch_signals=left_empty,
        right_planes_m=right_planes,
        right_branch_signals=right_empty,
        times_s=times,
        branches=(b0, b1),
        left_reference_m=x_ref_l,
        right_reference_m=x_ref_r,
        target_frequencies_hz=[f0],
        incident_branch=0,
    )

    scat = analyze_waveguide_scattering(
        left_planes_m=left_planes,
        left_branch_signals=left_sig,
        right_planes_m=right_planes,
        right_branch_signals=right_sig,
        times_s=times,
        branches=(b0, b1),
        left_reference_m=x_ref_l,
        right_reference_m=x_ref_r,
        empty_reference=ref_res,
        target_frequencies_hz=[f0],
        incident_branch=0,
    )
    assert scat.power_normalized
    assert scat.t_amplitudes[0, 0] == pytest.approx(t00_true, rel=1.0e-5)
    assert scat.r_amplitudes[0, 0] == pytest.approx(r00_true, rel=1.0e-5)
    assert scat.t_amplitudes[0, 1] == pytest.approx(t10_true, rel=1.0e-5)
    assert scat.r_amplitudes[0, 1] == pytest.approx(r10_true, rel=1.0e-5)
    assert scat.transmission_power is not None and scat.reflection_power is not None
    assert scat.transmission_power[0, 0] == pytest.approx(0.55, rel=1.0e-4)
    assert scat.reflection_power[0, 0] == pytest.approx(0.20, rel=1.0e-4)
    assert scat.transmission_power[0, 1] == pytest.approx(0.15, rel=1.0e-4)
    assert scat.reflection_power[0, 1] == pytest.approx(0.10, rel=1.0e-4)
    assert scat.mode_conversion_power[0] == pytest.approx(0.25, rel=1.0e-4)
    assert scat.balance_residual[0] == pytest.approx(0.0, abs=1.0e-4)

    # Without modal energy-flux normalization: amplitudes & phases succeed, power coefficients MUST be None!
    b0_unnorm = WaveguideBranchSpec("n0", 30.0e6, -30.0e6, kappa, None, None)
    b1_unnorm = WaveguideBranchSpec("n1", 18.0e6, -18.0e6, kappa, None, None)
    scat_unnorm = analyze_waveguide_scattering(
        left_planes_m=left_planes,
        left_branch_signals=left_sig,
        right_planes_m=right_planes,
        right_branch_signals=right_sig,
        times_s=times,
        branches=(b0_unnorm, b1_unnorm),
        left_reference_m=x_ref_l,
        right_reference_m=x_ref_r,
        target_frequencies_hz=[f0],
        incident_branch=0,
    )
    assert not scat_unnorm.power_normalized
    assert scat_unnorm.transmission_power is None
    assert scat_unnorm.reflection_power is None
    assert scat_unnorm.power_unavailable_reason == "missing_energy_flux_normalization"
    assert abs(scat_unnorm.t_amplitudes[0, 0]) == pytest.approx(abs(t00_true), rel=1.0e-5)

    # Evanescent / below-cutoff branch & zero-excitation cases
    b_ev = WaveguideBranchSpec("n_cutoff", 0.0, 0.0, 20.0e6, 0.0, 0.0, is_evanescent=True)
    scat_no_exc = analyze_waveguide_scattering(
        left_planes_m=left_planes,
        left_branch_signals=np.zeros_like(left_sig),
        right_planes_m=right_planes,
        right_branch_signals=np.zeros_like(right_sig),
        times_s=times,
        branches=(b0, b_ev),
        left_reference_m=x_ref_l,
        right_reference_m=x_ref_r,
        target_frequencies_hz=[f0],
        incident_branch=0,
    )
    assert scat_no_exc.quality_codes[0] == "no_excitation"
    assert scat_no_exc.evanescent_branch_flags[1]


def test_group_delay_against_empty_reference_and_ill_conditioned_planes() -> None:
    from fullmag.analysis.textures.scattering import WaveguideScatteringConfig

    cfg = WaveguideScatteringConfig(
        upstream_probes_s_m=(-300.0e-9, -260.0e-9),
        downstream_probes_s_m=(260.0e-9, 300.0e-9),
        max_vandermonde_cond=25.0,
    )
    assert cfg.flux_normalized

    # Synthesize multi-tone passband spaced by 4 * df (8, 10, 12, 14 GHz) with group delay tau_g = 40 ps!
    nt = 400
    dt = 5.0e-12  # df = 0.5 GHz
    times = np.arange(nt, dtype=np.float64) * dt
    tones = np.array([8.0e9, 10.0e9, 12.0e9, 14.0e9], dtype=np.float64)
    tau_delay = 40.0e-12

    l_planes = np.asarray(cfg.upstream_probes_s_m, dtype=np.float64)
    r_planes = np.asarray(cfg.downstream_probes_s_m, dtype=np.float64)
    br = WaveguideBranchSpec("n0", 28.0e6, -28.0e6, 0.0, 1.0, 1.0)

    l_empty = np.zeros((nt, 2, 1), dtype=np.float64)
    r_empty = np.zeros((nt, 2, 1), dtype=np.float64)
    l_tex = np.zeros((nt, 2, 1), dtype=np.float64)
    r_tex = np.zeros((nt, 2, 1), dtype=np.float64)

    for f_hz in tones:
        w = 2.0 * math.pi * f_hz
        # Empty free propagation
        p_l = 0.02 * np.exp(-1j * br.k_plus_flux_rad_m * (l_planes - (-200.0e-9)))
        t_free = cmath.exp(-1j * br.k_plus_flux_rad_m * 400.0e-9)
        p_r_emp = 0.02 * t_free * np.exp(-1j * br.k_plus_flux_rad_m * (r_planes - 200.0e-9))
        # Texture introduces extra delay tau_delay -> phase shift -2*pi*f*tau_delay
        p_r_tex = p_r_emp * 0.9 * cmath.exp(-1j * w * tau_delay)

        l_empty[:, :, 0] += np.real(p_l[None, :] * np.exp(1j * w * times[:, None]))
        r_empty[:, :, 0] += np.real(p_r_emp[None, :] * np.exp(1j * w * times[:, None]))
        l_tex[:, :, 0] += np.real(p_l[None, :] * np.exp(1j * w * times[:, None]))
        r_tex[:, :, 0] += np.real(p_r_tex[None, :] * np.exp(1j * w * times[:, None]))

    ref = analyze_waveguide_scattering(
        left_planes_m=l_planes,
        left_branch_signals=l_empty,
        right_planes_m=r_planes,
        right_branch_signals=r_empty,
        times_s=times,
        branches=(br,),
        left_reference_m=-200.0e-9,
        right_reference_m=200.0e-9,
        target_frequencies_hz=tones,
    )
    res = analyze_waveguide_scattering(
        left_planes_m=l_planes,
        left_branch_signals=l_tex,
        right_planes_m=r_planes,
        right_branch_signals=r_tex,
        times_s=times,
        branches=(br,),
        left_reference_m=-200.0e-9,
        right_reference_m=200.0e-9,
        empty_reference=ref,
        target_frequencies_hz=tones,
    )
    assert res.group_delay_s is not None
    assert np.allclose(res.group_delay_s, tau_delay, rtol=1.0e-4)

    # Half-wavelength probe spacing (2 * k * dx = 2 * pi -> dx = pi / k) causes singular Vandermonde!
    dx_bad = math.pi / br.k_plus_flux_rad_m
    dec_bad = decompose_directional_waves(
        [0.0, dx_bad],
        [1.0 + 0.0j, -1.0 + 0.0j],
        br,
        max_condition_number=25.0,
    )
    assert dec_bad.quality_code == "ill_conditioned_decomposition"

