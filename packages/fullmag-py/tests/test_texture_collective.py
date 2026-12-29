"""Unit tests for collective motion decomposition, MSD/diffusion gating, and spectra (Task 12)."""

from __future__ import annotations

from dataclasses import dataclass
import math
import numpy as np
import pytest

from fullmag.analysis.textures.collective import (
    CollectiveSpectrumConfig,
    DiffusionGateConfig,
    analyze_collective_modes,
    analyze_vortex_orbit_phases,
    compute_msd_and_diffusion,
    decompose_population_motion,
    reconstruct_collective_mode_at_peak,
)


@dataclass(frozen=True)
class _DuckTrackSampleV1:
    """Duck-typed stand-in for TextureTrackSampleV1."""

    track_id: str
    time_s: float
    unwrapped_m: tuple[float, float]
    radius_m: float = 15.0e-9
    polarity: int = 1
    object_id: str | None = None


def _base_hex_positions(a0: float = 50.0e-9) -> np.ndarray:
    pts = []
    for j in range(4):
        for i in range(4):
            pts.append([i * a0 + (0.5 * a0 if j % 2 else 0.0), j * (math.sqrt(3.0) / 2.0) * a0])
    return np.asarray(pts, dtype=np.float64)


def test_rigid_translation_rotation_shear_and_dropped_id() -> None:
    r0 = _base_hex_positions()
    n_sites = len(r0)
    times = np.linspace(0.0, 2.0e-9, 21)
    v_drift = np.array([25.0, -15.0], dtype=np.float64)

    # 1. Pure rigid translation: residual relative motion is zero, lab signal retained
    pos_trans = r0[None, :, :] + times[:, None, None] * v_drift[None, None, :]
    dec_trans = decompose_population_motion(pos_trans, times_s=times, method="drift")
    assert dec_trans.removal_method == "drift"
    assert dec_trans.common_id_count == n_sites
    assert np.max(np.abs(dec_trans.residual_displacements_m)) < 1.0e-20
    assert np.allclose(dec_trans.drift_m[-1], v_drift * times[-1], atol=1.0e-20)
    # Lab frame positions remain untouched
    assert np.allclose(dec_trans.lab_positions_m, pos_trans, atol=1.0e-20)

    # 2. Rigid rotation + drift
    center0 = np.mean(r0, axis=0)
    rel0 = r0 - center0
    angles_true = 0.25 * np.sin(2.0 * math.pi * times / 2.0e-9)
    pos_rot = np.empty_like(pos_trans)
    for k, ang in enumerate(angles_true):
        c, s = math.cos(ang), math.sin(ang)
        rot = np.array([[c, -s], [s, c]])
        pos_rot[k] = center0 + rel0 @ rot.T + v_drift * times[k]
    dec_rot = decompose_population_motion(pos_rot, times_s=times, method="rigid")
    assert np.allclose(dec_rot.rotation_angle_rad, angles_true, atol=1.0e-12)
    assert np.max(np.abs(dec_rot.residual_displacements_m)) < 1.0e-20

    # 3. Affine simple shear + expansion (starting from identity F(0) = I at t = 0)
    pos_shear = np.empty_like(pos_trans)
    fracs = times / times[-1]
    for k, frac in enumerate(fracs):
        f_mat = np.array([[1.0 + 0.02 * frac, 0.08 * frac], [0.0, 1.0 - 0.01 * frac]], dtype=np.float64)
        pos_shear[k] = center0 + rel0 @ f_mat.T + v_drift * times[k]
    dec_aff = decompose_population_motion(pos_shear, times_s=times, method="affine")
    assert np.max(np.abs(dec_aff.residual_displacements_m)) < 1.0e-20
    assert dec_aff.affine_matrices[-1, 0, 1] == pytest.approx(0.08, abs=1.0e-12)

    # 4. Track series with loss of one ID mid-run: zero jump in surviving residuals
    samples: list[_DuckTrackSampleV1] = []
    for k, t_s in enumerate(times):
        for i in range(n_sites):
            if i == n_sites - 1 and k >= 10:
                continue  # Lost ID halfway through
            p = pos_trans[k, i]
            samples.append(
                _DuckTrackSampleV1(
                    track_id=f"core_{i}",
                    time_s=float(t_s),
                    unwrapped_m=(float(p[0]), float(p[1])),
                )
            )
    dec_drop = decompose_population_motion(samples, method="drift")
    assert dec_drop.common_id_count == n_sites - 1
    valid_res = dec_drop.residual_displacements_m[np.isfinite(dec_drop.residual_displacements_m)]
    assert np.max(np.abs(valid_res)) < 1.0e-20


def test_antiphase_vortex_orbits_and_phase_coherence() -> None:
    times = np.linspace(0.0, 4.0e-9, 81)
    omega = 2.0 * math.pi * 0.5e9
    r_orb = 15.0e-9
    disk_centers = {"d1": (0.0, 0.0), "d2": (250.0e-9, 0.0)}

    # Antiphase gyration: core 2 is shifted by pi relative to core 1
    samples_anti = []
    samples_sync = []
    for t_s in times:
        u1 = (r_orb * math.cos(omega * t_s), r_orb * math.sin(omega * t_s))
        u2_anti = (-u1[0], -u1[1])
        samples_anti.append(
            _DuckTrackSampleV1("v1", float(t_s), u1, polarity=1, object_id="d1")
        )
        samples_anti.append(
            _DuckTrackSampleV1(
                "v2",
                float(t_s),
                (disk_centers["d2"][0] + u2_anti[0], disk_centers["d2"][1] + u2_anti[1]),
                polarity=1,
                object_id="d2",
            )
        )
        samples_sync.append(
            _DuckTrackSampleV1("v1", float(t_s), u1, polarity=1, object_id="d1")
        )
        samples_sync.append(
            _DuckTrackSampleV1(
                "v2",
                float(t_s),
                (disk_centers["d2"][0] + u1[0], disk_centers["d2"][1] + u1[1]),
                polarity=1,
                object_id="d2",
            )
        )

    anti = analyze_vortex_orbit_phases(samples_anti, disk_centers_m=disk_centers)
    sync = analyze_vortex_orbit_phases(samples_sync, disk_centers_m=disk_centers)
    assert float(np.mean(anti.kuramoto_coherence)) < 1.0e-12
    assert float(np.mean(sync.kuramoto_coherence)) == pytest.approx(1.0, abs=1.0e-12)
    # Pairwise phase difference between v1 and v2 is pi
    dphi = abs(anti.mean_pairwise_phase_diff_rad[("v1", "v2")])
    assert dphi == pytest.approx(math.pi, abs=1.0e-6)


def test_chain_traveling_wave_direction_and_radius_breathing_spectrum() -> None:
    n_sites = 32
    a0 = 40.0e-9
    length = n_sites * a0
    x0 = np.arange(n_sites, dtype=np.float64) * a0
    r0 = np.column_stack([x0, np.zeros(n_sites, dtype=np.float64)])

    nt = 200
    dt = 10.0e-12  # 10 ps -> Nyquist 50 GHz, T = 2 ns -> df = 0.5 GHz
    times = np.arange(nt, dtype=np.float64) * dt

    # Right-going wave (+x): k0 = 2*pi * 3 / L, f0 = 4.0 GHz
    m_mode = 3
    k0 = 2.0 * math.pi * m_mode / length
    f0 = 4.0e9
    amp_u = 1.5e-9
    phase = k0 * x0[None, :] - 2.0 * math.pi * f0 * times[:, None]
    positions = np.zeros((nt, n_sites, 2), dtype=np.float64)
    positions[:, :, 0] = x0[None, :] + amp_u * np.cos(phase)
    positions[:, :, 1] = 0.0

    k_grid = np.column_stack(
        [2.0 * math.pi * np.arange(-8, 9, dtype=np.float64) / length, np.zeros(17)]
    )
    spec = analyze_collective_modes(
        positions,
        times_s=times,
        k_vectors_rad_m=k_grid,
        config=CollectiveSpectrumConfig(
            window="hann",
            removal_method="drift",
            period_vectors_m=np.array([[length, 0.0], [0.0, 100.0e-9]]),
        ),
    )
    # A period matrix alone cannot establish crystalline order.
    assert spec.spectrum_kind == "finite_system_response"
    assert spec.metadata["crystal_qualification"]["reason"] == "primitive_vectors_not_supplied"

    # Find peak in longitudinal displacement power S_longitudinal(k, f) for f > 0
    pos_f_mask = spec.frequencies_hz > 0.0
    pos_freqs = spec.frequencies_hz[pos_f_mask]
    s_long = spec.longitudinal_power[:, pos_f_mask]
    ik_peak, if_peak = np.unravel_index(int(np.argmax(s_long)), s_long.shape)
    k_peak = spec.k_vectors_rad_m[ik_peak, 0]
    f_peak = pos_freqs[if_peak]

    dk = 2.0 * math.pi / length
    df = 1.0 / (nt * dt)
    assert abs(k_peak - k0) <= dk + 1.0e-6
    assert abs(f_peak - f0) <= df + 1.0e-3
    # Strictly asymmetric: (+k0, +f0) dominates over (-k0, +f0), proving propagation direction!
    ik_minus = int(np.argmin(np.abs(spec.k_vectors_rad_m[:, 0] + k0)))
    assert s_long[ik_peak, if_peak] > 50.0 * s_long[ik_minus, if_peak]

    # Peak click reconstruction recovers uniform amplitude and k0 * x_j spatial phase
    freq_full_idx = int(np.flatnonzero(pos_f_mask)[if_peak])
    recon = reconstruct_collective_mode_at_peak(
        spec,
        channel="longitudinal",
        k_index=int(ik_peak),
        frequency_index=freq_full_idx,
    )
    assert np.std(recon.amplitudes) / np.mean(recon.amplitudes) < 1.0e-6
    phase_steps = np.angle(np.exp(1j * np.diff(recon.phases_rad)))
    assert np.allclose(phase_steps, k0 * a0, atol=1.0e-3)

    # Pure radius modulation WITHOUT center motion
    pos_static = np.broadcast_to(r0[None, :, :], (nt, n_sites, 2)).copy()
    f_breath = 6.5e9
    k_breath = -2.0 * math.pi * 2 / length  # Left-going breathing wave!
    radii = 15.0e-9 + 1.2e-9 * np.cos(k_breath * x0[None, :] - 2.0 * math.pi * f_breath * times[:, None])
    spec_rad = analyze_collective_modes(
        pos_static,
        times_s=times,
        radii_m=radii,
        k_vectors_rad_m=k_grid,
        config=CollectiveSpectrumConfig(window="hann"),
    )
    assert float(np.max(spec_rad.longitudinal_power)) < 1.0e-35
    assert float(np.max(spec_rad.transverse_power)) < 1.0e-35
    s_rad = spec_rad.radius_power[:, pos_f_mask]
    ik_r, if_r = np.unravel_index(int(np.argmax(s_rad)), s_rad.shape)
    assert abs(spec_rad.k_vectors_rad_m[ik_r, 0] - k_breath) <= dk + 1.0e-6
    assert abs(pos_freqs[if_r] - f_breath) <= df + 1.0e-3


def test_msd_lab_vs_comoving_and_diffusion_gate() -> None:
    rng = np.random.default_rng(20261225)
    nt = 400
    n_particles = 48
    dt = 10.0e-12
    times = np.arange(nt, dtype=np.float64) * dt
    d_true = 2.0e-7  # m^2 / s
    step_sigma = math.sqrt(2.0 * d_true * dt)
    steps = rng.normal(0.0, step_sigma, size=(nt - 1, n_particles, 2))
    brownian = np.vstack([np.zeros((1, n_particles, 2)), np.cumsum(steps, axis=0)])

    # Add strong uniform drift so lab MSD is ballistic (~ t^2), while comoving MSD is diffusive (~ 4 D t)
    v_drift = np.array([30.0, 0.0], dtype=np.float64)
    pos_drifted = brownian + times[:, None, None] * v_drift[None, None, :]

    msd_res = compute_msd_and_diffusion(
        pos_drifted,
        times_s=times,
        dimension=2,
        gate=DiffusionGateConfig(min_independent_samples=10),
    )
    # Lab frame is dominated by ballistic drift -> rejected for diffusion D!
    assert not msd_res.lab_is_diffusive_qualified
    assert msd_res.lab_diffusion_m2_s is None
    assert msd_res.lab_reason_code == "non_diffusive_scaling"

    # Comoving frame passes linear-regime & sample-count gates and recovers D_true
    assert msd_res.comoving_is_diffusive_qualified
    assert msd_res.comoving_diffusion_m2_s is not None
    assert msd_res.comoving_diffusion_m2_s == pytest.approx(d_true, rel=0.15)
    assert msd_res.comoving_diffusion_uncertainty_m2_s is not None
    assert msd_res.comoving_diffusion_uncertainty_m2_s > 0.0

    # Short series with insufficient independent samples MUST withhold D
    msd_short = compute_msd_and_diffusion(
        brownian[:8, :2, :],
        times_s=times[:8],
        dimension=2,
        gate=DiffusionGateConfig(min_independent_samples=20),
    )
    assert not msd_short.comoving_is_diffusive_qualified
    assert msd_short.comoving_diffusion_m2_s is None
    assert msd_short.comoving_reason_code == "insufficient_independent_samples"


def test_assumed_1ps_rejection_and_real_track_sample_v1_compat() -> None:
    from fullmag.analysis.textures.collective import CollectiveAnalysisConfig
    from fullmag.analysis.textures.models import TextureTrackSampleV1

    cfg_1082 = CollectiveAnalysisConfig(remove_motion="affine", msd_min_independent_windows=16)
    assert cfg_1082.remove_motion == "affine"
    with pytest.raises(ValueError, match="msd_min_independent_windows"):
        CollectiveAnalysisConfig(msd_min_independent_windows=4)

    times = np.linspace(0.0, 1.0e-9, 11)
    pos = np.zeros((11, 4, 2), dtype=np.float64)
    for j in range(4):
        pos[:, j, 0] = j * 50.0e-9
    with pytest.raises(ValueError, match="assumed_1ps"):
        analyze_collective_modes(
            pos,
            times_s=times,
            k_vectors_rad_m=[[0.0, 0.0]],
            config=CollectiveSpectrumConfig(time_kind="assumed_1ps"),
        )

    samples = [
        TextureTrackSampleV1(
            analysis_id="an_1",
            track_id=f"trk_{j}",
            segment_id="seg_0",
            frame_id=f"frm_{k}",
            sequence=k,
            time_s=float(t_s),
            object_id="film",
            detection_id=f"det_{k}_{j}",
            texture_class="neel_skyrmion",
            wrapped_m=(float(j * 50.0e-9), 0.0),
            unwrapped_m=(float(j * 50.0e-9 + 10.0 * t_s), 0.0),
        )
        for k, t_s in enumerate(times)
        for j in range(4)
    ]
    dec = decompose_population_motion(samples, method="drift")
    assert dec.common_id_count == 4
    assert np.max(np.abs(dec.residual_displacements_m)) < 1.0e-20


def test_direct_texture_result_v1_acceptance_in_collective() -> None:
    from fullmag.analysis.textures.models import (
        TextureResultV1,
        TextureSourceV1,
        TextureSupportV1,
        TextureTrackSampleV1,
    )

    nt = 32
    dt = 10.0e-12
    n_sites = 8
    a0 = 50.0e-9
    length = n_sites * a0
    k0 = 2.0 * math.pi / length
    f0 = 3.125e9  # exact bin 1 / (32 * 10 ps) = 3.125 GHz

    tracks = []
    for k in range(nt):
        t_s = k * dt
        for j in range(n_sites):
            x = j * a0 + 5.0 * t_s + 1.0e-9 * math.cos(k0 * j * a0 - 2.0 * math.pi * f0 * t_s)
            tracks.append(
                TextureTrackSampleV1(
                    analysis_id="ana_col",
                    track_id=f"trk_{j}",
                    segment_id="seg_0",
                    frame_id=f"frm_{k}",
                    sequence=k,
                    time_s=t_s,
                    object_id="film",
                    detection_id=f"det_{k}_{j}",
                    texture_class="neel_skyrmion",
                    wrapped_m=(x, 0.0),
                    unwrapped_m=(x, 0.0),
                    radius_m=15.0e-9,
                )
            )

    tex_res = TextureResultV1(
        analysis_id="ana_col",
        source=TextureSourceV1(source_id="src_col"),
        support=TextureSupportV1(support_id="sup_col"),
        tracks=tuple(tracks),
    )

    dec = decompose_population_motion(tex_res, method="drift")
    assert dec.common_id_count == n_sites
    spec = analyze_collective_modes(tex_res, k_vectors_rad_m=[[k0, 0.0], [-k0, 0.0]])
    pos_f = spec.frequencies_hz > 0.0
    assert float(np.max(spec.longitudinal_power[0, pos_f])) > 50.0 * float(
        np.max(spec.longitudinal_power[1, pos_f])
    )


