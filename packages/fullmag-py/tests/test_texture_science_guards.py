"""Regression checks for scientific qualification and worker parameter routing."""

from dataclasses import replace
from types import SimpleNamespace
import json

import numpy as np
import pytest

from fullmag.analysis.nonlinear_spectroscopy import BicoherenceConfig, compute_three_magnon_bicoherence
from fullmag.analysis.textures.backaction import (
    WaveguideControlRun,
    align_waveguide_control_protocol,
    analyze_moving_texture_scattering,
)
from fullmag.analysis.textures.worker import (
    _driven_frc_analysis,
    _driven_mode_analysis,
    _result_to_api_v2_job_payload,
    execute_texture_analysis_job,
)


def test_missing_angular_indices_cannot_confirm_three_magnon() -> None:
    t = np.arange(2048) * 1e-12
    f1, f2 = 9.765625e9, 14.6484375e9
    signal = np.cos(2 * np.pi * f1 * t) + np.cos(2 * np.pi * f2 * t)
    signal += np.cos(2 * np.pi * (f1 + f2) * t)
    cfg = BicoherenceConfig(segment_samples=256, min_segments=4, surrogate_trials=0)
    result = compute_three_magnon_bicoherence(t, signal, config=cfg)
    assert result.detected_channels
    assert not any(c.confirmed_3ms for c in result.detected_channels)
    assert all(c.channel_kind == "phase_coupled_candidate" for c in result.detected_channels)


def test_rejected_scattering_windows_do_not_produce_power() -> None:
    t = np.arange(256) * 1e-12
    signal = np.sin(2 * np.pi * 10e9 * t)
    result = analyze_moving_texture_scattering(
        times_s=t, incident_signal=signal, transmitted_signal=signal, reflected_signal=signal,
        core_s_m=np.zeros_like(t), core_radius_m=10e-9, probe_positions_s_m=[0.0],
        window_duration_s=64e-12, carrier_frequency_hz=10e9, carrier_half_bandwidth_hz=1e9,
    )
    assert result.windows
    assert not any(w.accepted for w in result.windows)
    assert result.sideband_power is None
    assert result.sideband_ratio is None
    assert result.frequency_transfer_matrix is None


def test_force_attribution_needs_background_and_incident_controls() -> None:
    t = np.arange(100) * 1e-11
    runs = {
        "W2": WaveguideControlRun(case_id="W2", times_s=t, trajectory_s_m=t),
        "W4": WaveguideControlRun(case_id="W4", times_s=t, trajectory_s_m=2 * t),
    }
    out = align_waveguide_control_protocol(runs, core_initial_s_m=0, momentum_flux_balance_verified=True)
    assert not out.magnonic_force_attributed
    assert out.net_wave_velocity_s_m_s is not None


def _trajectory(n: int = 128) -> dict:
    return {"schema_version": "fullmag.skyrmion.v1", "samples": [
        {"time_s": i * 1e-12, "x_m": 50e-9 + 1e-9 * np.sin(i * 0.2),
         "y_m": 50e-9, "q": -1.0} for i in range(n)
    ]}


def test_worker_hilbert_and_driven_frc_are_real_and_strict_json() -> None:
    job = {"operation": "bicoherence_3ms", "inline_payload": _trajectory(),
           "parameters": {"compute_bicoherence": False, "hilbert": {"edge_trim_fraction": 0.03}}}
    result = execute_texture_analysis_job(job)
    assert len(result["summary"]["hilbert"]["envelope"]) == 128
    assert "bicoherence_3ms" not in result
    json.dumps(result, allow_nan=False)
    job["parameters"] = {"compute_bicoherence": False, "driven_frc": {
        "frequencies_hz": [1e9, 2e9, 3e9, 4e9, 5e9], "power_p": [1, 2, 3, 4, 5],
        "power_definition": "normalized orbit area",
    }}
    result = execute_texture_analysis_job(job)
    assert set(result["summary"]["driven_frc"]["point_stability"]) == {"unverified_no_floquet"}


def test_floquet_overlay_requires_matching_source_and_frequency() -> None:
    source = SimpleNamespace(source=SimpleNamespace(stage_id="orbit", manifest_meta={"physics_sha256": "a" * 64}))
    frc = {"frequencies_hz": [1e9, 2e9, 3e9, 4e9, 5e9], "power_p": [1, 2, 3, 4, 5],
           "power_definition": "normalized orbit area",
           "floquet_overlay": {"source_orbit_stage_id": "orbit", "source_physics_sha256": "a" * 64,
                               "points": [{"point_index": 1, "pump_frequency_hz": 2e9,
                                           "max_growth_per_s": -10, "growth_sign_resolution_per_s": 1}]}}
    result = _driven_frc_analysis({"driven_frc": frc}, source)
    assert result["point_stability"][1] == "stable"
    assert result["point_stability"][0] == "unverified_no_floquet"
    assert result["floquet_provenance"]["qualification"] == "user_supplied_matching_provenance"
    frc["floquet_overlay"]["points"][0]["pump_frequency_hz"] = 3e9
    with pytest.raises(ValueError, match="frequencies"):
        _driven_frc_analysis({"driven_frc": frc}, source)
    frc["floquet_overlay"]["source_orbit_stage_id"] = "other"
    with pytest.raises(ValueError, match="provenance"):
        _driven_frc_analysis({"driven_frc": frc}, source)


def test_missing_track_coordinates_are_gaps_not_zero_samples() -> None:
    from fullmag.analysis.textures.pipeline import open_textures
    result = open_textures(_trajectory())
    broken = replace(result.tracks[0], unwrapped_m=None)
    result = replace(result, tracks=(broken, *result.tracks[1:]))
    payload = _result_to_api_v2_job_payload(result, operation="track")
    assert len(payload["samples"]) == 127
    assert payload["projection_gaps"][0]["reason"] == "missing_track_time_or_position"


def test_measured_susceptibility_is_used_and_invalid_complex_shapes_rejected() -> None:
    chi = {"real": [[[1, 0], [0, 1]]], "imag": [[[-1, 0], [0, -2]]]}
    out = _driven_mode_analysis({"driven_response": {"frequencies_hz": [1e9],
                                "susceptibility_tensor": chi}}, None, "exp_plus_i_omega_t")
    assert len(out["circular_dichroism"]["d_cd"]) == 1
    chi["imag"] = [[[1]]]
    with pytest.raises(ValueError, match="matching shapes"):
        _driven_mode_analysis({"driven_response": {"frequencies_hz": [1e9],
                              "susceptibility_tensor": chi}}, None, "exp_plus_i_omega_t")

def test_worker_three_magnon_qualification_preserves_drive_and_indices() -> None:
    n, dt, segment = 512, 1e-12, 64
    t = np.arange(n) * dt
    df = 1 / (segment * dt)
    f1, f2, fp = 3 * df, 7 * df, 10 * df
    signal = np.cos(2 * np.pi * f1 * t) + np.cos(2 * np.pi * f2 * t) + np.cos(2 * np.pi * fp * t)
    parameters = {"signal": signal.tolist(), "segment_samples": segment, "surrogate_trials": 16}
    job = {"operation": "bicoherence_3ms", "inline_payload": _trajectory(n), "parameters": parameters}

    def target_channel():
        result = execute_texture_analysis_job(job)
        json.dumps(result, allow_nan=False)
        return next(c for c in result["bicoherence_3ms"]["detected_channels"]
                    if abs(c["f_pump_hz"] - fp) < df / 4 and
                    {round(c["f_1_hz"] / df), round(c["f_2_hz"] / df)} == {3, 7})

    assert not target_channel()["confirmed_3ms"]
    parameters["mode_m_by_frequency_hz"] = {str(f1): 1, str(f2): 1, str(fp): 2}
    assert not target_channel()["confirmed_3ms"]  # no drive or symmetry evidence
    parameters["drive_frequencies_hz"] = [fp]
    assert not target_channel()["confirmed_3ms"]  # symmetry must be established
    parameters["axisymmetric_symmetry_verified"] = True
    assert not target_channel()["confirmed_3ms"]  # declared indices are not spatial evidence
    parameters["mode_m_by_frequency_hz"][str(fp)] = 3
    assert not target_channel()["confirmed_3ms"]
    parameters["mode_m_by_frequency_hz"][str(fp)] = 2
    parameters["drive_signal"] = (np.cos(2 * np.pi * f1 * t) + np.cos(2 * np.pi * f2 * t)).tolist()
    parameters["drive_frequencies_hz"] = [f1, f2]
    channel = target_channel()
    assert not channel["confirmed_3ms"]
    assert channel["channel_kind"] == "driven_harmonic_artifact"


def test_scattering_qualification_is_per_frequency() -> None:
    from fullmag.analysis.textures.scattering import WaveguideBranchSpec, analyze_waveguide_scattering
    t = np.arange(1000) * 1e-12
    planes_l = np.array([-100e-9, -75e-9, -40e-9])
    planes_r = np.array([40e-9, 75e-9, 100e-9])
    k = 30e6
    f1, f2 = 10e9, 20e9
    def signals(planes):
        spatial = np.exp(-1j * k * planes)
        return np.real(np.exp(2j * np.pi * f1 * t[:, None]) * spatial[None, :])
    calibrated = WaveguideBranchSpec("n0", k, -k, modal_energy_flux_plus=1, modal_energy_flux_minus=1)
    uncalibrated = WaveguideBranchSpec("n0", k, -k)
    kwargs = dict(left_planes_m=planes_l, left_branch_signals=signals(planes_l),
                  right_planes_m=planes_r, right_branch_signals=signals(planes_r), times_s=t,
                  branches=[[calibrated], [uncalibrated]], target_frequencies_hz=[f1, f2])
    reference = analyze_waveguide_scattering(**kwargs)
    result = analyze_waveguide_scattering(**kwargs, empty_reference=reference)
    assert result.absorption_identifiable_by_frequency.tolist() == [True, False]
    assert not result.absorption_identifiable
    assert result.transmission_power is not None
    assert np.isfinite(result.transmission_power[0, 0])
    assert np.isnan(result.transmission_power[1, 0])
    zero = analyze_waveguide_scattering(**{**kwargs, "left_branch_signals": np.zeros_like(signals(planes_l))},
                                        empty_reference=reference)
    assert not np.any(zero.absorption_identifiable_by_frequency)
    assert zero.quality_codes == ("no_excitation", "no_excitation")

def test_worker_classifies_measured_mode_with_explicit_center_and_config() -> None:
    from test_topological_modes import _disk_grid, _vortex_equilibrium, _synthesize_tangent_bessel_mode
    radius = 70e-9
    axis, xx, yy, _, _, mask = _disk_grid(radius_m=radius, n_xy=65)
    m0 = _vortex_equilibrium(xx, yy, mask)
    mode = _synthesize_tangent_bessel_mode(m0, xx, yy, mask, radius_m=radius, m_order=1, n_r_nodes=0)
    job = {"operation": "classify_modes", "inline_payload": _trajectory(32), "parameters": {
        "equilibrium": m0.tolist(), "active_mask": mask.tolist(),
        "x_coords_m": axis.tolist(), "y_coords_m": axis.tolist(),
        "modes": [{"mode_id": "mode-1", "frequency_hz": 4e9, "source_kind": "spatial_fft", "real": mode.real.tolist(),
                   "imag": mode.imag.tolist()}],
        "classifier_config": {"center_mode": "manual", "center_xy_m": [0., 0.],
                              "m_max": 4, "n_r": 32, "n_phi": 64},
    }}
    result = execute_texture_analysis_job(job)
    json.dumps(result, allow_nan=False)
    classification = result["mode_classification"]
    assert classification["modes"][0]["mode_id"] == "mode-1"
    assert classification["modes"][0]["source_kind"] == "spatial_fft"
    assert classification["texture_invariants"]["center_xy_m"] == [0., 0.]
    assert isinstance(classification["modes"][0]["n_r"], int)
    assert np.isfinite(classification["modes"][0]["purity"])
    job["parameters"]["modes"][0]["source_kind"] = "invented"
    with pytest.raises(ValueError, match="source_kind"):
        execute_texture_analysis_job(job)
    del job["parameters"]["modes"][0]["source_kind"]
    with pytest.raises(ValueError, match="source_kind"):
        execute_texture_analysis_job(job)
    job["parameters"]["modes"][0]["source_kind"] = "spatial_fft"
    job["parameters"]["classifier_config"]["n_phi"] = 4
    with pytest.raises(ValueError, match="n_phi"):
        execute_texture_analysis_job(job)


def test_waveguide_uses_selected_segment_and_measured_contour(monkeypatch) -> None:
    import math
    from fullmag.analysis.textures import worker
    from fullmag.analysis.textures.models import (
        TextureDetectionV1, TextureResultV1, TextureSupportV1, TextureTrackSampleV1,
    )

    cov = ((0.25e-18, 0.0), (0.0, 0.25e-18))
    support = TextureSupportV1(support_id="s", object_id="wg", grid_shape_uv=(250, 50),
                               cell_size_uv_m=(2e-9, 2e-9))
    samples, detections = [], []
    angles = np.linspace(0, 2 * math.pi, 24, endpoint=False)
    for k in range(50):
        t = k * 10e-12
        segment = "first" if k < 25 else "second"
        vy = 10.0 if k < 25 else -10.0
        x, y = 100e-9 + 25 * t, 45e-9 + 10 * (min(k, 25) * 10e-12) - 10 * max(k - 25, 0) * 10e-12
        fid, did = f"f{k}", f"d{k}"
        samples.append(TextureTrackSampleV1(
            analysis_id="a", track_id="track", segment_id=segment, frame_id=fid,
            sequence=k, time_s=t, object_id="wg", detection_id=did,
            texture_class="neel_skyrmion", wrapped_m=(x, y), unwrapped_m=(x, y),
            velocity_m_s=(25, vy), q_local=-1, center_covariance_m2=cov))
        detections.append(TextureDetectionV1(
            detection_id=did, frame_id=fid, object_id="wg", texture_class="neel_skyrmion",
            center_m=(x, y), q_local=-1, center_covariance_m2=cov,
            contour_uv_m=np.column_stack((x + 12e-9 * np.cos(angles), y + 12e-9 * np.sin(angles)))))
    result = TextureResultV1(analysis_id="a", support=support, tracks=tuple(samples), detections=tuple(detections))
    monkeypatch.setattr(worker, "open_textures", lambda *args, **kwargs: result)
    output = worker.execute_texture_analysis_job({
        "operation": "waveguide", "inline_payload": {},
        "parameters": {"track_id": "track", "segment_id": "first", "waveguide": {
            "kind": "straight", "origin_m": [0, 50e-9], "direction": [1, 0],
            "length_m": 500e-9, "width_m": 100e-9}},
    })
    summary = output["summary"]
    assert summary["hall_qualified"]
    assert summary["hall_angle_rad"] == pytest.approx(math.atan2(10, 25))
    assert len(summary["contour_edge_clearance_m"]) == 25
    assert summary["contour_edge_clearance_m"][0] == pytest.approx(33e-9)
    json.dumps(output, allow_nan=False)
