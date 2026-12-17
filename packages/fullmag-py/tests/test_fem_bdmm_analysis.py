"""Tests for FEM Bloch spectrum reading and consistent P1 projections."""

import copy
import hashlib
import json

import numpy as np
import pytest

from fullmag.analysis.fem_bdmm import (
    FemFrequencyObservation,
    fit_fem_frequencies,
    load_fem_bdmm_spectrum,
    parse_fem_bdmm_spectrum,
    project_fem_mode,
    unfold_fem_spectrum,
)


def spectrum_payload(version=2):
    q = np.array([0.0, -2e6, 0.0])
    g = np.array([0.0, 2 * np.pi / 100e-9, 0.0])
    harmonics = [
        {"orders": [n, 0, 0], "k_rad_per_m": (q + n * g).tolist(), "weights_xyz": w}
        for n, w in [(0, [0.1, 0.0, 0.2]), (1, [0.0, 0.0, 0.7]), (-1, [0.1, 0.0, 0.0])]
    ]
    return {
        "schema_version": f"eigen_spectrum.v{version}", "solver_id": "fem_cpu_slepc",
        "bdmm": {"schema_version": "fem_bdmm.v1", "translations_m": [[0.0, 100e-9, 0.0]],
                 "reciprocal_rad_per_m": [g.tolist()], "projection": "consistent_p1_envelope"},
        "samples": [{"sample_index": 3, "k_vector": q.tolist(), "path_s": 2e6, "modes": [
            {"raw_mode_index": 8, "branch_id": 4, "frequency_real_hz": 9e9, "frequency_imag_hz": 0.0,
             "bloch_harmonics": harmonics},
            {"raw_mode_index": 9, "branch_id": 5, "frequency_real_hz": 11e9, "frequency_imag_hz": 0.0,
             "bloch_harmonics": copy.deepcopy(harmonics)},
        ]}],
    }


def _write_generation(root, payload, version=2):
    data = json.dumps(payload).encode()
    name = f"eigen/spectrum.v{payload['schema_version'][-1]}.json"
    members = {name: {"byte_length": len(data), "sha256": "sha256:" + hashlib.sha256(data).hexdigest()}}
    body = {"schema_version": f"frequency_domain_artifact_generation.v{version}", "producer": None, "members": members}
    digest = hashlib.sha256(json.dumps(body, separators=(",", ":")).encode()).hexdigest()
    commit = {"generation_id": "sha256:" + digest, "content": body}
    selector = root / "frequency_domain" / f"generation.v{version}.json"
    selector.parent.mkdir(parents=True, exist_ok=True)
    selector.write_text(json.dumps(commit))
    directory = root / "frequency_domain" / "generations" / digest if version == 2 else root
    target = directory / name
    target.parent.mkdir(parents=True, exist_ok=True)
    target.write_bytes(data)
    return target, selector


@pytest.mark.parametrize("version", [2, 3])
def test_load_and_unfold_rotated_lattice(version):
    data = load_fem_bdmm_spectrum(spectrum_payload(version))
    assert data.solver_id == "fem_cpu_slepc"
    assert data.samples[0].modes[0].raw_mode_index == 8
    rows = unfold_fem_spectrum(data, direction=(0, 1, 0), k_min_rad_per_m=-3e6,
                               k_max_rad_per_m=3e6, component="z", min_weight=0.1)
    assert len(rows) == 2
    assert rows[0].k_rad_per_m == (0.0, -2e6, 0.0)
    assert rows[0].mode_id == (3, 8)
    assert rows[0].xyz == (0.1, 0.0, 0.2)
    assert rows[1].mode_id == (3, 9)


@pytest.mark.parametrize("version", [1, 2])
def test_generation_is_bound_to_commit_and_ignores_stale_legacy(tmp_path, version):
    target, _ = _write_generation(tmp_path, spectrum_payload(), version)
    legacy = tmp_path / "eigen/spectrum.v2.json"
    if version == 2:
        legacy.parent.mkdir(exist_ok=True)
        legacy.write_text("{}")
    assert load_fem_bdmm_spectrum(tmp_path).samples[0].modes[0].frequency_hz == 9e9
    assert load_fem_bdmm_spectrum(legacy).solver_id == "fem_cpu_slepc"
    target.write_text("{}")
    with pytest.raises(ValueError, match="digest mismatch"):
        load_fem_bdmm_spectrum(tmp_path)


def test_legacy_and_invalid_generation_do_not_silently_fall_back(tmp_path):
    legacy = tmp_path / "eigen/spectrum.v3.json"
    legacy.parent.mkdir()
    legacy.write_text(json.dumps(spectrum_payload(3)))
    assert load_fem_bdmm_spectrum(tmp_path).solver_id == "fem_cpu_slepc"
    selector = tmp_path / "frequency_domain/generation.v2.json"
    selector.parent.mkdir()
    selector.write_text('{"content":{"schema_version":"wrong"}}')
    with pytest.raises(ValueError, match="generation content"):
        load_fem_bdmm_spectrum(tmp_path)


@pytest.mark.parametrize("mutation, message", [
    (lambda p: p["bdmm"].update(projection="lumped"), "consistent_p1"),
    (lambda p: p["bdmm"].update(reciprocal_rad_per_m=[[1, 0, 0]]), "dual bases"),
    (lambda p: p["samples"][0].update(k_vector=[1, 0, 0]), "translation span"),
    (lambda p: p["samples"][0]["modes"][0]["bloch_harmonics"][0].update(orders=[0, 1, 0]), "zero-padded"),
    (lambda p: p["samples"][0]["modes"][0]["bloch_harmonics"][0].update(k_rad_per_m=[0, 0, 0]), "harmonic k"),
    (lambda p: p["samples"][0]["modes"][0]["bloch_harmonics"][0].update(weights_xyz=[1, 1, 0]), "overlap bound"),
    (lambda p: p["samples"][0]["modes"][1].update(raw_mode_index=8), "duplicate raw"),
    (lambda p: p["samples"][0]["modes"][1]["bloch_harmonics"].pop(), "both unit orders"),
])
def test_reject_invalid_contract(mutation, message):
    payload = spectrum_payload()
    mutation(payload)
    with pytest.raises(ValueError, match=message):
        parse_fem_bdmm_spectrum(payload)


def test_rank_two_dual_lattice_and_signed_full_vectors():
    p = spectrum_payload()
    p["bdmm"]["translations_m"] = [[1e-7, 0, 0], [0, 1e-7, 0]]
    p["bdmm"]["reciprocal_rad_per_m"] = [[2 * np.pi / 1e-7, 0, 0], [0, 2 * np.pi / 1e-7, 0]]
    for mode in p["samples"][0]["modes"]:
        for h in mode["bloch_harmonics"]:
            n = h["orders"][0]
            h["orders"] = [0, n, 0]
        for n in (-1, 1):
            mode["bloch_harmonics"].append({
                "orders": [n, 0, 0], "k_rad_per_m": [n * 2 * np.pi / 1e-7, -2e6, 0],
                "weights_xyz": [0, 0, 0],
            })
    assert parse_fem_bdmm_spectrum(p).samples[0].modes[0].harmonics[1].orders == (0, 1, 0)


def test_consistent_p1_projection_matches_dense_mass_matrix():
    nodes = np.array([[0, 0, 0], [1, 0, 0], [0, 1, 0], [0, 0, 1], [1, 1, 1]], float) * 1e-8
    tets = np.array([[0, 1, 2, 3], [4, 1, 2, 3]])
    rng = np.random.default_rng(42)
    u = rng.normal(size=(5, 3)) + 1j * rng.normal(size=(5, 3))
    q = np.array([2e7, -1e7, 0.5e7])
    g = np.array([[0, 0, 0], [1e8, -2e8, 0.3e8]])
    origin = np.array([0.2e-8, -0.5e-8, 0])
    result = project_fem_mode(nodes, tets, u, g, bloch_k_rad_per_m=q, phase_origin_m=origin)
    matrix = np.zeros((5, 5))
    for tet in tets:
        vertices = nodes[tet]
        volume = abs(np.linalg.det(vertices[1:] - vertices[0])) / 6
        matrix[np.ix_(tet, tet)] += volume / 20 * (np.ones((4, 4)) + np.eye(4))
    envelope = u * np.exp(1j * ((nodes - origin) @ q))[:, None]
    norm = np.sum((envelope.conj().T @ matrix @ envelope).diagonal()).real
    assert result.mode_norm_squared == pytest.approx(norm, rel=1e-13, abs=0)
    for i, vector in enumerate(g):
        f = np.exp(-1j * ((nodes - origin) @ vector))
        inner = f.conj() @ matrix @ envelope
        fnorm = (f.conj() @ matrix @ f).real
        np.testing.assert_allclose(result.amplitudes_xyz[i], inner / fnorm, rtol=1e-13, atol=1e-14)
        np.testing.assert_allclose(result.weights_xyz[i], np.abs(inner)**2 / (fnorm * norm), rtol=1e-13, atol=1e-14)
    np.testing.assert_allclose(result.k_rad_per_m, g + q)


def test_physical_and_envelope_gauges_and_region_mask():
    nodes = np.array([[0, 0, 0], [1, 0, 0], [0, 1, 0], [0, 0, 1], [1, 1, 1]], float)
    tets = [[0, 1, 2, 3], [4, 1, 2, 3]]
    q = [0.9, -0.4, 0.2]
    u = np.tile([0, 1 + 1j, 0.3j], (5, 1))
    physical = u * np.exp(-1j * (nodes @ q))[:, None]
    g = [[0, 0, 0], [1, 2, 3]]
    ref = project_fem_mode(nodes, tets, u, g, bloch_k_rad_per_m=q,
                           representation="periodic_envelope", cell_mask=[True, False])
    got = project_fem_mode(nodes, tets, physical, g, bloch_k_rad_per_m=q, cell_mask=[True, False])
    np.testing.assert_allclose(got.weights_xyz, ref.weights_xyz, atol=1e-15)
    np.testing.assert_allclose(got.amplitudes_xyz, ref.amplitudes_xyz, atol=1e-15)
    assert ref.volume_m3 == pytest.approx(1 / 6)
    assert np.sum(ref.weights_xyz[0]) == pytest.approx(1)
    assert np.all(np.sum(ref.weights_xyz, axis=1) <= 1 + 1e-14)
    reordered = project_fem_mode(nodes, [[3, 2, 1, 0]], u, g, bloch_k_rad_per_m=q,
                                 representation="periodic_envelope")
    np.testing.assert_allclose(reordered.weights_xyz, ref.weights_xyz, atol=1e-15)


@pytest.mark.parametrize("tets, field, mask, message", [
    ([[0, 1, 2, 2]], [[1, 0, 0]] * 4, None, "degenerate"),
    ([[0, 1, 2, 3], [3, 2, 1, 0]], [[1, 0, 0]] * 4, None, "duplicate"),
    ([[0, 1, 2, 4]], [[1, 0, 0]] * 4, None, "valid integer"),
    ([[0, 1, 2, 3]], [[0, 0, 0]] * 4, None, "positive finite"),
    ([[0, 1, 2, 3]], [[1, 0, 0]] * 4, [False], "cell_mask"),
])
def test_projection_rejects_bad_mesh_and_mode(tets, field, mask, message):
    nodes = [[0, 0, 0], [1, 0, 0], [0, 1, 0], [0, 0, 1]]
    with pytest.raises(ValueError, match=message):
        project_fem_mode(nodes, tets, field, [[0, 0, 0]], cell_mask=mask)


def test_frequency_fit_uses_full_k_and_never_reuses_a_mode():
    modes = unfold_fem_spectrum(spectrum_payload())
    obs = [FemFrequencyObservation((0, -2e6, 0), 9e9, 1e8, 0, "z"),
           FemFrequencyObservation((0, -2e6, 0), 11e9, 1e8, 0, "z"),
           FemFrequencyObservation((0, -2e6 + 2 * np.pi / 100e-9, 0), 9e9, 1e8, 0, "z")]
    fit = fit_fem_frequencies(modes, obs, n_parameters=1)
    assert fit.unmatched_count == 1
    assert fit.chi2 == pytest.approx(25)
    assert fit.degrees_of_freedom == 1
    matched = [m.mode.mode_id for m in fit.matches if m.mode is not None]
    assert len(set(matched)) == 2
    wrong_axis = [FemFrequencyObservation((1e6, -2e6, 0), 9e9, 1e8, 1)]
    assert fit_fem_frequencies(modes, wrong_axis).unmatched_count == 1
