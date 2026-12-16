"""Contracts for BDMM unfolding, trajectory spectra, fitting and scans."""

import copy
import hashlib
import json
import math

import numpy as np
import pytest

from fullmag.analysis.bdmm import (
    equilibrium_magnetization,
    load_bdmm_spectrum,
    load_mode_envelope,
    mode_fourier_profile,
    parse_bdmm_spectrum,
    plot_bdmm_dispersion,
    project_mode_envelope,
    solve_bdmm,
    spectrum_from_mumax,
    spectrum_from_trajectory,
    unfold_spectrum,
)
from fullmag.analysis.bdmm_fit import (
    EnergyEvaluation,
    FrequencyObservation,
    estimate_period,
    evaluate_candidates,
    fit_frequencies,
    fit_parameters,
    optimize_period,
    profile_intervals,
)


def _payload():
    period = 100e-9
    g = 2 * math.pi / period
    harmonic = {
        "order": 0, "k_rad_per_m": [0.0, 0.0, 0.0],
        "coherent_xyz": [0.0, 0.0, 0.25], "incoherent_xyz": [0.0, 0.0, 0.5],
    }
    side = {
        "order": -1, "k_rad_per_m": [-g, 0.0, 0.0],
        "coherent_xyz": [0.25, 0.0, 0.0], "incoherent_xyz": [0.5, 0.0, 0.0],
    }
    return {
        "schema_version": "eigen_spectrum.v2", "solver_model": "fdm_bdmm", "period_m": period,
        "samples": [{
            "sample_index": 0, "k_rad_per_m": [0.0, 0.0, 0.0],
            "modes": [
                {"raw_mode_index": 0, "mode_index": 0, "band_index": 0, "frequency_hz": 10.0,
                 "zero_mode": False, "harmonics": [harmonic, side]},
                {"raw_mode_index": 1, "mode_index": 1, "band_index": 1, "frequency_hz": 12.0,
                 "zero_mode": False, "harmonics": [copy.deepcopy(harmonic)]},
            ],
        }],
    }


def test_in_memory_solve_uses_native_stage_and_signed_observation_window(monkeypatch):
    from fullmag import _core
    import fullmag as fm
    from pathlib import Path

    script = Path(__file__).resolve().parents[3] / "examples/validation/bdmm_uniform.py"
    problem = fm.load_problem_from_script(script, lightweight_assets=True).stages[0].problem

    class Native:
        def solve_bdmm_json(self, ir_json, k_min, k_max):
            ir = json.loads(ir_json)
            assert ir["study"]["operator"]["kind"]["bdmm"]["harmonics"] == 2
            assert (k_min, k_max) == (-1e8, 2e8)
            return json.dumps(_payload())

    monkeypatch.setattr(_core, "_native_core", Native())
    assert solve_bdmm(problem, k_range_rad_per_m=(-1e8, 2e8)) == parse_bdmm_spectrum(_payload())
    with pytest.raises(ValueError, match="k_range"):
        solve_bdmm(problem, k_range_rad_per_m=(0.0, -1.0))
    monkeypatch.setattr(_core, "_native_core", None)
    with pytest.raises(RuntimeError, match="native"):
        solve_bdmm(problem)


def test_read_json_run_directory_and_zarr_attributes(tmp_path):
    payload = _payload()
    run = tmp_path / "run"
    (run / "eigen").mkdir(parents=True)
    (run / "eigen" / "spectrum.v2.json").write_text(json.dumps(payload), encoding="utf-8")
    expected = parse_bdmm_spectrum(payload)
    assert load_bdmm_spectrum(run) == expected
    assert load_bdmm_spectrum(run / "eigen" / "spectrum.v2.json") == expected

    zarr = pytest.importorskip("zarr")
    group = zarr.open_group(str(tmp_path / "spectrum.zarr"), mode="w")
    group.attrs["eigen_spectrum"] = payload
    assert load_bdmm_spectrum(tmp_path / "spectrum.zarr") == expected


def _envelope_run(tmp_path):
    nx, nz = 4, 2
    period = 100e-9
    x = np.arange(nx)
    envelope = np.zeros((nz, nx, 3), dtype=np.complex128)
    envelope[0, :, 2] = np.exp(-2j * np.pi * x / nx) / np.sqrt(nx * nz)
    envelope[1, :, 2] = -envelope[0, :, 2]
    payload = {
        "schema_version": "eigen_spectrum.v2", "solver_model": "fdm_bdmm", "period_m": period,
        "grid_cells": [nx, 1, nz], "cell_size_m": [period / nx, 1e-9, 2e-9],
        "equilibrium": {
            "energy_j": -1e-21, "torque_max_a_per_m": 2e-8, "iterations": 7,
            "magnetization_xyz": [[1.0, 0.0, 0.0]] * (nx * nz),
        },
        "envelope_path": "eigen/bdmm/envelopes.c128",
        "samples": [{
            "sample_index": 3, "k_rad_per_m": [1e6, 0.0, 0.0],
            "modes": [{
                "raw_mode_index": 5, "mode_index": 0, "band_index": 0, "frequency_hz": 8e9,
                "zero_mode": False, "envelope_offset_bytes": 0,
                "harmonics": [{
                    "order": 1, "k_rad_per_m": [1e6 + 2 * np.pi / period, 0.0, 0.0],
                    "coherent_xyz": [0.0, 0.0, 0.0], "incoherent_xyz": [0.0, 0.0, 1.0],
                }],
            }],
        }],
    }
    (tmp_path / "eigen" / "bdmm").mkdir(parents=True)
    (tmp_path / "eigen" / "spectrum.v2.json").write_text(json.dumps(payload), encoding="utf-8")
    (tmp_path / "eigen" / "bdmm" / "envelopes.c128").write_bytes(envelope.astype("<c16").tobytes())
    return payload, envelope


def test_load_immutable_generation_and_verify_both_members(tmp_path):
    def digest(raw):
        return "sha256:" + hashlib.sha256(raw).hexdigest()

    staged = tmp_path / "staged"
    _, envelope = _envelope_run(staged)
    members = {}
    for member in sorted(p for p in staged.rglob("*") if p.is_file()):
        raw = member.read_bytes()
        members[member.relative_to(staged).as_posix()] = {"byte_length": len(raw), "sha256": digest(raw)}
    body = {"schema_version": "frequency_domain_artifact_generation.v2", "producer": None, "members": members}
    generation = digest(json.dumps(body, separators=(",", ":")).encode())
    directory = tmp_path / "frequency_domain" / "generations" / generation[7:]
    directory.parent.mkdir(parents=True)
    staged.rename(directory)
    marker = tmp_path / "frequency_domain" / "generation.v2.json"
    marker.write_text(json.dumps({"generation_id": generation, "content": body}))
    (tmp_path / "eigen").mkdir()
    (tmp_path / "eigen" / "spectrum.v2.json").write_text("{}")
    data = load_bdmm_spectrum(tmp_path)
    np.testing.assert_array_equal(load_mode_envelope(data, sample_index=3, raw_mode_index=5), envelope)
    member = directory / "eigen" / "bdmm" / "envelopes.c128"
    member.write_bytes(bytes(member.stat().st_size))
    with pytest.raises(ValueError, match="digest"):
        load_bdmm_spectrum(tmp_path)


def test_read_real_run_layout_and_project_selected_layers(tmp_path):
    payload, expected = _envelope_run(tmp_path)
    zarr = pytest.importorskip("zarr")
    zarr.open_group(str(tmp_path / "eigen" / "mode_fields.zarr"), mode="w")
    for path in (tmp_path, tmp_path / "eigen" / "spectrum.v2.json",
                 tmp_path / "eigen" / "mode_fields.zarr"):
        spectrum = load_bdmm_spectrum(path)
        assert spectrum.equilibrium.iterations == 7
        assert equilibrium_magnetization(spectrum).shape == (2, 4, 3)
        envelope = load_mode_envelope(spectrum, sample_index=3, raw_mode_index=5)
        assert np.allclose(envelope, expected)
        assert not envelope.flags.writeable
        projected = project_mode_envelope(
            spectrum, sample_index=3, raw_mode_index=5, harmonic_orders=[1],
        )[0]
        assert projected.coherent_xyz[2] == pytest.approx(0, abs=1e-28)
        assert projected.incoherent_xyz[2] == pytest.approx(1.0)
        selected = project_mode_envelope(
            spectrum, sample_index=3, raw_mode_index=5, harmonic_orders=[1], layer_indices=[1],
        )[0]
        assert selected.coherent_xyz[2] == pytest.approx(1.0)
        assert selected.incoherent_xyz[2] == pytest.approx(1.0)
    assert load_mode_envelope(
        payload, sample_index=3, raw_mode_index=5, artifact_root=tmp_path,
    ).shape == (2, 4, 3)
    with pytest.raises(ValueError, match="artifact_root"):
        load_mode_envelope(payload, sample_index=3, raw_mode_index=5)


def test_fourier_profile_nyquist_and_parseval():
    rng = np.random.default_rng(42)
    envelope = rng.normal(size=(3, 6, 3)) + 1j * rng.normal(size=(3, 6, 3))
    envelope /= np.linalg.norm(envelope)
    orders, coefficients = mode_fourier_profile(envelope)
    assert orders == (-3, -2, -1, 0, 1, 2)
    assert np.sum(np.abs(coefficients)**2) / 3 == pytest.approx(1)
    with pytest.raises(ValueError, match="canonical"):
        mode_fourier_profile(envelope, harmonic_orders=[3])
    with pytest.raises(ValueError, match="layer_indices"):
        mode_fourier_profile(envelope, layer_indices=[1, 1])


@pytest.mark.parametrize("defect", ["offset", "truncated", "traversal", "grid", "equilibrium"])
def test_rejects_bad_envelope_contract(tmp_path, defect):
    payload, _ = _envelope_run(tmp_path)
    if defect == "offset":
        payload["samples"][0]["modes"][0]["envelope_offset_bytes"] = 1
    elif defect == "truncated":
        (tmp_path / "eigen" / "bdmm" / "envelopes.c128").write_bytes(b"short")
        with pytest.raises(ValueError, match="truncated"):
            load_mode_envelope(payload, sample_index=3, raw_mode_index=5, artifact_root=tmp_path)
        return
    elif defect == "traversal":
        payload["envelope_path"] = "../envelopes.c128"
    elif defect == "grid":
        payload["grid_cells"][0] += 1
    else:
        payload["equilibrium"]["magnetization_xyz"][0] = [0, 0, 0]
    with pytest.raises(ValueError):
        parse_bdmm_spectrum(payload)


def test_unfold_signed_harmonics_and_thickness_weights():
    spectrum = parse_bdmm_spectrum(_payload())
    modes = unfold_spectrum(spectrum, k_max_rad_per_m=0, component="x", min_weight=0.1)
    assert len(modes) == 1
    assert modes[0].harmonic_order == -1
    assert modes[0].k_rad_per_m[0] == pytest.approx(-2 * math.pi / spectrum.period_m)
    assert modes[0].total_weight == 0.5
    coherent = unfold_spectrum(spectrum, weight="coherent", component="z", min_weight=0.1)
    assert len(coherent) == 2
    assert coherent[0].xyz == (0.0, 0.0, 0.25)
    assert coherent[0].mode_id == (0, 0)


@pytest.mark.parametrize("defect", ["schema", "duplicate_mode", "bad_k", "negative_weight", "zero"])
def test_rejects_malformed_spectrum(defect):
    payload = _payload()
    modes = payload["samples"][0]["modes"]
    if defect == "schema":
        payload["solver_model"] = "fdm_bloch_slab"
    elif defect == "duplicate_mode":
        modes[1]["raw_mode_index"] = 0
    elif defect == "bad_k":
        modes[0]["harmonics"][1]["k_rad_per_m"][0] *= -1
    elif defect == "negative_weight":
        modes[0]["harmonics"][0]["incoherent_xyz"][1] = -1
    else:
        modes[0]["zero_mode"] = True
    with pytest.raises(ValueError):
        parse_bdmm_spectrum(payload)


def _trajectory(nt=16, nx=16):
    t = np.arange(nt)[:, None]
    x = np.arange(nx)[None, :]
    wave = np.cos(2 * np.pi * 3 * t / nt - 2 * np.pi * 2 * x / nx)
    m = np.zeros((nt, 2, 1, nx, 3))
    m[:, 0, 0, :, 2] = wave
    m[:, 1, 0, :, 2] = -wave
    return m, np.arange(nt) * 1e-12, 1e-9


def test_signed_fft_parseval_and_thickness_cancellation():
    m, t, dx = _trajectory()
    inc = spectrum_from_trajectory(m, t, dx, thickness="incoherent", window="rectangular")
    coh = spectrum_from_trajectory(m, t, dx, thickness="coherent", window="rectangular")
    fi, ki = np.unravel_index(np.argmax(inc.power_xyz[:, :, 2]), inc.power_xyz.shape[:2])
    assert inc.frequencies_hz[fi] == pytest.approx(3 / (16e-12))
    assert inc.k_rad_per_m[ki] == pytest.approx(2 * np.pi * 2 / (16 * dx))
    assert np.sum(inc.power_xyz) == pytest.approx(0.5, rel=1e-13)
    assert np.max(coh.power_xyz) < 1e-28
    signed_negative = spectrum_from_trajectory(m[..., ::-1, :], t, dx, window="rectangular")
    fi, ki = np.unravel_index(np.argmax(signed_negative.power_xyz[:, :, 2]), signed_negative.power_xyz.shape[:2])
    assert signed_negative.k_rad_per_m[ki] < 0


def test_trajectory_rejects_jitter_and_invalid_layer_weights():
    m, t, dx = _trajectory()
    t[2] += 1e-13
    with pytest.raises(ValueError, match="uniformly"):
        spectrum_from_trajectory(m, t, dx)
    m, t, dx = _trajectory()
    with pytest.raises(ValueError, match="layer_weights"):
        spectrum_from_trajectory(m, t, dx, layer_weights=[1, -1])


def test_mumax_requires_time_metadata_or_explicit_dt(tmp_path):
    zarr = pytest.importorskip("zarr")
    m, t, dx = _trajectory()
    path = tmp_path / "mumax.zarr"
    group = zarr.open_group(str(path), mode="w")
    group.create_dataset("m", data=m, shape=m.shape)
    group.attrs.update({"Tx": m.shape[3] * dx, "Ty": dx, "Tz": 2 * dx})
    with pytest.raises(ValueError, match="no physical times"):
        spectrum_from_mumax(path)
    result = spectrum_from_mumax(path, dt_s=t[1], window="rectangular")
    assert np.sum(result.power_xyz) == pytest.approx(0.5)
    group.attrs["t"] = t.tolist()
    with pytest.raises(ValueError, match="disagrees"):
        spectrum_from_mumax(path, dt_s=t[1] * 2)


def test_global_assignment_prevents_double_counting_and_greedy_mismatch():
    modes = unfold_spectrum(_payload(), k_min_rad_per_m=0, k_max_rad_per_m=0)
    observations = [FrequencyObservation(0, 10.8, 1, 0), FrequencyObservation(0, 9.0, 1, 0)]
    fit = fit_frequencies(modes, observations)
    assert [m.mode.raw_mode_index for m in fit.matches] == [1, 0]
    assert fit.chi2 == pytest.approx(2.44)
    assert fit.reduced_chi2 == pytest.approx(1.22)
    # Two harmonics of the same eigenvector cannot satisfy two observations.
    modes = unfold_spectrum(_payload())
    g = 2 * math.pi / 100e-9
    repeated = fit_frequencies(
        [m for m in modes if m.raw_mode_index == 0],
        [FrequencyObservation(0, 10, 1, 0), FrequencyObservation(-g, 10, 1, 1e-6)],
    )
    assert repeated.unmatched_count == 1
    assert repeated.chi2 == 25


def test_period_estimate_propagates_absolute_wavevector_errors():
    g = 2 * np.pi / 100e-9
    n = np.array([-2, -1, 1, 2])
    q = 3e6
    result = estimate_period(q + n * g, n, 2e5, q_rad_per_m=q)
    assert result.period_m == pytest.approx(100e-9)
    assert result.reciprocal_standard_error_rad_per_m == pytest.approx(2e5 / np.sqrt(10))
    assert result.standard_error_m == pytest.approx(2 * np.pi * (2e5 / np.sqrt(10)) / g**2)
    assert result.chi2 < 1e-20
    with pytest.raises(ValueError, match="positive"):
        estimate_period(-n * g, n, 2e5)


def test_scan_preserves_failed_and_incomplete_candidates():
    def solve(parameters):
        if parameters["a"] == 2:
            raise RuntimeError("failed solve")
        payload = _payload()
        if parameters["a"] == 3:
            payload["diagnostics"] = {"stable": False}
        return payload

    results = evaluate_candidates(
        [{"a": 1}, {"a": 2}, {"a": 3}], solve, [FrequencyObservation(0, 10, 1, 0)],
    )
    assert [result.status for result in results] == ["ok", "failed", "failed"]
    assert results[0].fit.chi2 == 0
    assert "failed solve" in results[1].error
    assert "instability" in results[2].error
    incomplete = evaluate_candidates(
        [{"a": 1}], solve, [FrequencyObservation(1e9, 10, 1, 0)],
    )
    assert incomplete[0].status == "incomplete"
    assert incomplete[0].fit.unmatched_count == 1


def test_bounded_parameter_fit_and_local_covariance():
    def solve(parameters):
        payload = _payload()
        payload["samples"][0]["modes"][0]["frequency_hz"] = parameters["a"]
        payload["samples"][0]["modes"][1]["frequency_hz"] = 100.0
        return payload

    result = fit_parameters(
        {"a": 8.5}, {"a": (8.0, 12.0)}, solve, [FrequencyObservation(0, 10.3, 1, 0)],
        tolerance_fraction=1e-5, estimate_covariance=True,
    )
    assert result.converged
    assert result.best.parameters["a"] == pytest.approx(10.3, abs=1e-4)
    assert result.covariance[0, 0] == pytest.approx(1.0, rel=1e-8)
    assert len(result.evaluations) > 3


def test_parameter_search_can_enter_frequency_matching_range():
    def solve(parameters):
        payload = _payload()
        payload["samples"][0]["modes"][0]["frequency_hz"] = parameters["a"]
        payload["samples"][0]["modes"][1]["frequency_hz"] = 100.0
        return payload

    result = fit_parameters(
        {"a": 1.0}, {"a": (1.0, 30.0)}, solve, [FrequencyObservation(0, 15, 0.1, 0)],
        tolerance_fraction=1e-6,
    )
    assert result.evaluations[0].status == "incomplete"
    assert result.converged
    assert result.best.parameters["a"] == pytest.approx(15.0, abs=1e-4)


def test_profile_intervals_include_disjoint_and_unbounded_segments():
    intervals = profile_intervals([0, 1, 2, 3, 4, 5], [0, 2, np.nan, 0, 0, 2])
    assert len(intervals) == 2
    assert intervals[0].lower_limited
    assert intervals[0].upper == pytest.approx(0.5)
    assert intervals[1].lower_limited
    assert intervals[1].upper == pytest.approx(4.5)


def test_relaxed_period_search_records_invalid_trials_and_uncertainty():
    def energy(period):
        if period < 70e-9:
            return EnergyEvaluation(0.0, stable=False)
        return EnergyEvaluation(0.01 + 2e12 * (period - 108e-9)**2)

    result = optimize_period(energy, (60e-9, 150e-9), energy_uncertainty_j_per_m2=2e-6)
    assert result.converged
    assert not result.boundary_minimum
    assert result.period_m == pytest.approx(108e-9, rel=1e-4)
    assert result.standard_error_m == pytest.approx(1e-9, rel=1e-5)
    assert any(trial.error for trial in result.trials)
    boundary = optimize_period(lambda x: x, (1.0, 2.0))
    assert boundary.boundary_minimum
    assert boundary.standard_error_m is None


def test_plot_rgb_and_reference_map():
    pytest.importorskip("matplotlib")
    import matplotlib
    matplotlib.use("Agg")
    import matplotlib.pyplot as plt

    m, t, dx = _trajectory()
    reference = spectrum_from_trajectory(m, t, dx, window="rectangular")
    ax = plot_bdmm_dispersion(unfold_spectrum(_payload()), reference=reference)
    assert ax.get_xlabel().startswith("Wavevector")
    assert len(ax.collections) == 2
    plt.close(ax.figure)
