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


def _floquet_frc():
    import hashlib
    import math
    def sha(text):
        return hashlib.sha256(text.encode()).hexdigest()
    manifest = {"schema_version": "fullmag.floquet_stability.v1", "state": "completed",
        "spectra": "spectra.jsonl", "source_orbit_stage_id": "orbit",
        "source_orbit_manifest_sha256": "b" * 64, "source_physics_sha256": "a" * 64,
        "source_orbit_kind": "driven_frc", "sample_count": 3,
        "requested_device": "cpu", "resolved_device": "cpu",
        "parameters": {"modulation_q_grid": [[0., 0., 0.]], "num_exponents": 2},
        "source_orbit_parameters": {"llg_residual_rtol": 1e-4}}
    spectra, points = [], []
    for i, factor in enumerate((-5., .3, 6.)):
        omega = 2 * math.pi * (i + 1) * 1e9
        resolution = omega * (1e-7 + 1e-8)
        g = factor * resolution
        exponents = [[g, 0.], [-10 * resolution, .1 * omega]]
        multipliers = [[math.exp(2 * math.pi * x / omega) * math.cos(2 * math.pi * y / omega),
                        math.exp(2 * math.pi * x / omega) * math.sin(2 * math.pi * y / omega)]
                       for x, y in exponents]
        cert, phase = sha(f"cert{i}"), sha(f"phase{i}")
        points.append({"point_index": i, "frequency_hz": (i + 1) * 1e9,
                       "point_certificate_sha256": cert, "phase_samples_sha256": phase})
        spectra.append({"source_point_index": i, "source_point_certificate_sha256": cert,
            "source_phase_samples_sha256": phase, "pump_angular_frequency_rad_s": omega,
            "modulation_q_rad_per_m": [0., 0., 0.],
            "analysis": {"active_node_count": 4, "exponents_per_s": exponents, "multipliers": multipliers,
                "max_growth_per_s": g, "growth_sign_resolution_per_s": resolution,
                "leading_exponent_sign": "negative" if factor < -1 else "positive" if factor > 1 else "near_neutral",
                "max_backward_error": 1e-9, "orbit_relative_gilbert_residual": 2e-9,
                "spectrum_refinement_relative_error": 1e-7, "maximum_outer_harmonic_fraction": 1e-5,
                "replica_shift_relative_error": 1e-7}})
    return {"frequencies_hz": [1e9, 2e9, 3e9, 4e9, 5e9], "power_p": [1, 2, 3, 4, 5],
            "power_definition": "normalized orbit area",
            "orbit_identity": {"source_orbit_manifest_sha256": "b" * 64, "points": points},
            "floquet_artifact": {"manifest": manifest, "spectra": spectra}}


def test_floquet_artifact_checks_certificates_period_revision_and_crossings() -> None:
    from copy import deepcopy
    source = SimpleNamespace(source=SimpleNamespace(stage_id="orbit", manifest_meta={"physics_sha256": "a" * 64}))
    frc = _floquet_frc()
    result = _driven_frc_analysis({"driven_frc": frc}, source)
    assert list(result["point_stability"]) == ["stable", "unresolved_within_band", "unstable",
                                               "unverified_no_floquet", "unverified_no_floquet"]
    assert len(result["floquet_provenance"]["crossings"]) == 1
    assert result["floquet_provenance"]["crossings"][0]["after"]["point_index"] == 2
    for change in (
        lambda f: f["orbit_identity"].update(source_orbit_manifest_sha256="c" * 64),
        lambda f: f["orbit_identity"]["points"][0].update(phase_samples_sha256="c" * 64),
        lambda f: f["floquet_artifact"]["spectra"][0].update(pump_angular_frequency_rad_s=1.),
        lambda f: f["floquet_artifact"]["spectra"][0]["analysis"].update(growth_sign_resolution_per_s=1.),
        lambda f: f["floquet_artifact"]["manifest"].update(source_orbit_stage_id="other"),
        lambda f: f["floquet_artifact"]["manifest"].update(source_physics_sha256="c" * 64),
    ):
        bad = deepcopy(frc)
        change(bad)
        with pytest.raises(ValueError):
            _driven_frc_analysis({"driven_frc": bad}, source)
    bad = deepcopy(frc)
    bad["floquet_overlay"] = {"points": [{"max_growth_per_s": -1}]}
    with pytest.raises(ValueError, match="Uncertified"):
        _driven_frc_analysis({"driven_frc": bad}, source)


def test_public_worker_validates_floquet_artifact(monkeypatch) -> None:
    from fullmag.analysis.textures import sources
    original = sources.import_skyrmion_v1_report
    def with_identity(*args, **kwargs):
        result = original(*args, **kwargs)
        return replace(result, source=replace(result.source, stage_id="orbit",
                       manifest_meta={"physics_sha256": "a" * 64}))
    monkeypatch.setattr(sources, "import_skyrmion_v1_report", with_identity)
    job = {"operation": "bicoherence_3ms", "inline_payload": dict(_trajectory(), schema="fullmag.skyrmion.v1",
                   source="synthetic orbit", layer=0, samples=[dict(x, status="ok") for x in _trajectory()["samples"]]),
           "parameters": {"compute_bicoherence": False, "driven_frc": _floquet_frc()}}
    result = execute_texture_analysis_job(job)
    assert result["summary"]["driven_frc"]["point_stability"][1] == "unresolved_within_band"
    assert len(result["summary"]["floquet_overlay"]["crossings"]) == 1
    json.dumps(result, allow_nan=False)
    job["parameters"]["driven_frc"]["floquet_artifact"]["spectra"][0]["analysis"]["max_growth_per_s"] = 0.
    with pytest.raises(ValueError):
        execute_texture_analysis_job(job)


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


def _periodic_triad():
    n, dt, length = 2048, 1e-12, 100e-9
    times = np.arange(n) * dt
    x = np.array([0., length, .25 * length, 1.25 * length])
    frequencies = np.array([8., 13., 21.]) / (256 * dt)
    ks = np.array([.2, .3, .5]) * np.pi / length
    fields = np.zeros((n, len(x), 3))
    modes = []
    for frequency, k in zip(frequencies, ks):
        shape = np.zeros((len(x), 3), dtype=complex)
        shape[:, 0] = np.exp(1j * k * x)
        fields += np.real(np.exp(2j * np.pi * frequency * times)[:, None, None] * shape[None, :, :])
        modes.append({"frequency_hz": float(frequency), "k_rad_m": [float(k)],
                      "real": shape.real.tolist(), "imag": shape.imag.tolist()})
    readout = np.zeros((len(x), 3))
    readout[0, 0] = 1.
    evidence = {"source_id": "measured-field", "mesh_id": "periodic-support",
                "symmetry": "periodic", "spatial_signal": fields.tolist(),
                "readout_weights": readout.tolist(), "modes": modes,
                "reciprocal_basis_rad_m": [[2 * np.pi / length]], "k_tolerance_rad_m": 1.,
                "positions_m": x[:, None].tolist(), "translation_pairs": [[0, 1], [2, 3]],
                "bloch_relative_tolerance": .01, "periodic_symmetry_verified": True}
    return times, fields[:, 0, 0], evidence


def test_periodic_3ms_requires_measured_bloch_phase_and_declared_support() -> None:
    from copy import deepcopy
    t, signal, evidence = _periodic_triad()
    cfg = BicoherenceConfig(segment_samples=256, min_segments=4, surrogate_trials=2, window="rectangular")
    def analyze(e):
        return compute_three_magnon_bicoherence(t, signal, config=cfg, mode_evidence=e,
            drive_signal=np.zeros_like(t), drive_evidence={"kind": "verified_off", "source_id": "drive-log"})
    assert any(c.confirmed_3ms for c in analyze(evidence).detected_channels)
    no_geometry = deepcopy(evidence)
    for k in ("positions_m", "translation_pairs", "bloch_relative_tolerance"):
        del no_geometry[k]
    assert not any(c.confirmed_3ms for c in analyze(no_geometry).detected_channels)
    wrong = deepcopy(evidence)
    for m in wrong["modes"]:
        m["k_rad_m"][0] *= 2  # still conserves k algebraically
    assert not any(c.confirmed_3ms for c in analyze(wrong).detected_channels)
    field_mismatch = deepcopy(evidence)
    for frame in field_mismatch["spatial_signal"]:
        frame[1][0] *= 1.05
    assert not any(c.confirmed_3ms for c in analyze(field_mismatch).detected_channels)
    defect = deepcopy(evidence)
    defect["periodic_symmetry_verified"] = False
    assert not any(c.confirmed_3ms for c in analyze(defect).detected_channels)
    invalid = deepcopy(evidence)
    invalid["translation_pairs"] = [[0, 2]]
    with pytest.raises(ValueError, match="lattice periods"):
        analyze(invalid)


def test_public_worker_keeps_bloch_geometry_conditional_for_operator_signals() -> None:
    t, signal, evidence = _periodic_triad()
    job = {"operation": "bicoherence_3ms", "inline_payload": _trajectory(len(t)),
           "parameters": {"signal": signal.tolist(), "drive_signal": np.zeros_like(t).tolist(),
               "drive_evidence": {"kind": "verified_off", "source_id": "drive-log"},
               "mode_evidence": evidence, "segment_samples": 256, "surrogate_trials": 2, "window": "rectangular"}}
    result = execute_texture_analysis_job(job)
    channels = result["bicoherence_3ms"]["detected_channels"]
    assert channels and not any(c["confirmed_3ms"] for c in channels)
    proof = result["summary"]["bicoherence_evidence"]
    assert not proof["source_binding_verified"]
    assert proof["spatial_evidence"]["bloch_geometry_complete"]
    assert any(q["conditional_criteria_satisfied"] for q in proof["candidate_qualifications"])
    json.dumps(result, allow_nan=False)


def test_bloch_sampling_rejects_supercell_aliases() -> None:
    from fullmag.analysis.nonlinear_spectroscopy import _primitive_translation_coverage
    assert not _primitive_translation_coverage([[2], [4]])
    assert _primitive_translation_coverage([[2], [3]])
    assert not _primitive_translation_coverage([[1, 0], [0, 2]])
    assert _primitive_translation_coverage([[1, 1], [1, 0]])
    assert not _primitive_translation_coverage([[1, 0], [2, 0]])


def test_missing_separation_and_nonfinite_geometry_never_qualify_scattering() -> None:
    t = np.arange(256) * 1e-12
    signal = np.cos(2 * np.pi * 10e9 * t)
    args = dict(times_s=t, incident_signal=signal, transmitted_signal=0.5*signal,
                reflected_signal=0.2*signal, core_s_m=np.full(len(t), 100e-9),
                core_radius_m=5e-9, probe_positions_s_m=[0., 200e-9],
                window_duration_s=64e-12, carrier_frequency_hz=10e9)
    absent = analyze_moving_texture_scattering(**args)
    assert absent.wave_separation_evidence == "unavailable"
    assert not any(w.accepted for w in absent.windows)
    assert absent.stationary_transmission is None and absent.sideband_power is None
    valid = analyze_moving_texture_scattering(**args, wave_separation_valid=np.ones(len(t), dtype=bool))
    assert valid.wave_separation_evidence == "operator_declared_mask"
    assert valid.is_stationary and any(w.accepted for w in valid.windows)
    for changes in ({"core_s_m": np.full(len(t), np.nan)}, {"core_radius_m": -1e-9},
                    {"probe_positions_s_m": [np.nan]}, {"wave_separation_valid": np.ones(len(t))}):
        with pytest.raises(ValueError):
            analyze_moving_texture_scattering(**(args | changes))
