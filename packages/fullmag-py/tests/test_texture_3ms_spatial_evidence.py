"""Measured spatial and drive evidence gates for three-magnon candidates."""

import json

import numpy as np
import pytest

from fullmag.analysis.nonlinear_spectroscopy import BicoherenceConfig, compute_three_magnon_bicoherence
from fullmag.analysis.textures.worker import execute_texture_analysis_job


def evidence_case(symmetry="axisymmetric"):
    n, segment, dt = 512, 64, 1e-12
    t = np.arange(n) * dt
    df = 1 / (segment * dt)
    frequencies = np.array([3, 7, 10]) * df
    phi = np.arange(16) * 2 * np.pi / 16
    # Resolve each cell at four positions. The pump differs by one
    # reciprocal vector from the sum of the two lower wave vectors.
    period = 32e-9
    positions = np.arange(len(phi)) * (period / 4)
    reciprocal = 2 * np.pi / period
    modes, fields = [], np.zeros((n, len(phi), 3))
    for f, m, k in zip(frequencies, (1, 1, 2), (0.2, 0.3, 1.5)):
        shape = np.zeros((len(phi), 3), dtype=complex)
        if symmetry == "periodic":
            k *= reciprocal
            shape[:, 0] = np.exp(1j * k * positions)
        else:
            shape[:, 0] = np.exp(1j * m * phi)
        fields += np.real(np.exp(2j * np.pi * f * t[:, None, None]) * shape[None, :, :])
        modes.append({"frequency_hz": float(f), "real": shape.real.tolist(),
                      "imag": shape.imag.tolist(), "m": m, "k_rad_m": [k]})
    readout = np.zeros((len(phi), 3))
    readout[0, 0] = 1
    projection = np.zeros_like(readout)
    projection[:, 0] = 1
    evidence = {"source_id": "measured-field", "mesh_id": "mesh-1", "symmetry": symmetry,
                "spatial_signal": fields.tolist(), "readout_weights": readout.tolist(),
                "modes": modes, "azimuth_rad": phi.tolist(),
                "angular_projection_real": projection.tolist(),
                "angular_projection_imag": np.zeros_like(projection).tolist()}
    if symmetry == "periodic":
        evidence.update(reciprocal_basis_rad_m=[[reciprocal]], k_tolerance_rad_m=1e-6,
                        periodic_symmetry_verified=True, positions_m=positions[:, None].tolist(),
                        translation_pairs=[[i, i + 4] for i in range(len(phi) - 4)],
                        bloch_relative_tolerance=0.01)
    signal = fields[:, 0, 0]
    drive = np.cos(2 * np.pi * frequencies[2] * t)
    return t, signal, drive, frequencies, evidence


def target(t, signal, drive, frequencies, evidence, **kwargs):
    result = compute_three_magnon_bicoherence(
        t, signal, config=BicoherenceConfig(segment_samples=64, surrogate_trials=8),
        drive_signal=drive, drive_frequencies_hz=[frequencies[2]],
        axisymmetric_symmetry_verified=True, mode_evidence=evidence,
        drive_evidence={"kind": "measured", "source_id": "recorded-rf"}, **kwargs)
    return next(c for c in result.detected_channels
                if abs(c.f_pump_hz - frequencies[2]) < 0.1 * (frequencies[1] - frequencies[0])
                and np.isclose(c.f_1_hz, frequencies[0]) and np.isclose(c.f_2_hz, frequencies[1]))


def test_axisymmetric_mode_shape_and_drive_are_required():
    t, signal, drive, f, evidence = evidence_case()
    assert target(t, signal, drive, f, evidence).confirmed_3ms
    assert not target(t, signal, drive, f, None).confirmed_3ms
    evidence["modes"][2]["m"] = 3
    assert not target(t, signal, drive, f, evidence).confirmed_3ms
    evidence["modes"][2]["m"] = 2
    evidence["azimuth_rad"] = [0.0] * len(evidence["azimuth_rad"])
    assert not target(t, signal, drive, f, evidence).confirmed_3ms
    with pytest.raises(ValueError, match="nonconstant"):
        target(t, signal, np.zeros_like(drive), f, evidence)


def test_periodic_selection_accepts_reciprocal_translation_only():
    t, signal, drive, f, evidence = evidence_case("periodic")
    assert target(t, signal, drive, f, evidence).confirmed_3ms
    evidence["modes"][2]["k_rad_m"] = [1.4 * evidence["reciprocal_basis_rad_m"][0][0]]
    assert not target(t, signal, drive, f, evidence).confirmed_3ms
    evidence["reciprocal_basis_rad_m"] = [[0.0]]
    with pytest.raises(ValueError, match="reciprocal basis"):
        target(t, signal, drive, f, evidence)


def test_worker_routes_spatial_evidence_and_rejects_unrelated_readout():
    t, signal, drive, f, evidence = evidence_case()
    samples = [{"time_s": float(v), "x_m": 50e-9, "y_m": 50e-9, "q": -1.0} for v in t]
    params = {"signal": signal.tolist(), "drive_signal": drive.tolist(),
              "drive_frequencies_hz": [float(f[2])], "segment_samples": 64,
              "surrogate_trials": 8, "axisymmetric_symmetry_verified": True,
              "mode_evidence": evidence, "drive_evidence": {"kind": "measured", "source_id": "rf"}}
    job = {"operation": "bicoherence_3ms", "inline_payload": {
        "schema_version": "fullmag.skyrmion.v1", "samples": samples}, "parameters": params}
    result = execute_texture_analysis_job(job)
    json.dumps(result, allow_nan=False)
    assert not any(c["confirmed_3ms"] for c in result["bicoherence_3ms"]["detected_channels"])
    evidence_out = result["summary"]["bicoherence_evidence"]
    assert not evidence_out["source_binding_verified"]
    assert not evidence_out["drive_qualified"]
    assert evidence_out["operator_drive_screen_passed"]
    assert any(q["conditional_criteria_satisfied"] for q in evidence_out["candidate_qualifications"])
    evidence["readout_weights"][0][0] = 2
    with pytest.raises(ValueError, match="readout does not reproduce"):
        execute_texture_analysis_job(job)


def test_direct_drive_and_harmonics_are_excluded_without_declared_frequencies():
    t, signal, drive, f, evidence = evidence_case()
    measured = drive + np.cos(2 * np.pi * (f[0] / 2) * t)
    result = compute_three_magnon_bicoherence(
        t, signal, config=BicoherenceConfig(segment_samples=64, surrogate_trials=8),
        drive_signal=measured, axisymmetric_symmetry_verified=True, mode_evidence=evidence,
        drive_evidence={"kind": "measured", "source_id": "rf"})
    channel = next(c for c in result.detected_channels if np.isclose(c.f_1_hz, f[0])
                   and np.isclose(c.f_2_hz, f[1]))
    assert not channel.confirmed_3ms
    assert channel.channel_kind == "driven_harmonic_artifact"


def test_verified_off_requires_recorded_zero_control():
    t, signal, drive, f, evidence = evidence_case()
    args = dict(config=BicoherenceConfig(segment_samples=64, surrogate_trials=8),
                mode_evidence=evidence, axisymmetric_symmetry_verified=True,
                drive_evidence={"kind": "verified_off", "source_id": "off-control"})
    result = compute_three_magnon_bicoherence(t, signal, drive_signal=np.zeros_like(t), **args)
    assert any(c.confirmed_3ms for c in result.detected_channels)
    with pytest.raises(ValueError, match="zero drive"):
        compute_three_magnon_bicoherence(t, signal, drive_signal=drive, **args)
