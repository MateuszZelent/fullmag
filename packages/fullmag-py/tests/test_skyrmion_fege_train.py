"""The collective-coordinate model has its own clocks, currents and validation limits."""

from pathlib import Path
import runpy

import numpy as np
import pytest


ROOT = Path(__file__).resolve().parents[3]
STUDY = ROOT / "public_docs/site/_static/tutorials/skyrmion-fege"
MODULE = ROOT / "examples/fege_pulse_train.py"


def test_fit_uses_only_on_time_with_a_free_intercept():
    slope = runpy.run_path(str(MODULE))["speed"]
    positions = np.array([3, 10, 20, 33], dtype=float)
    expected = np.polyfit([0, 5, 10, 15], positions, 1)[0]
    assert slope(positions) == pytest.approx(expected)
    assert slope(positions + 100) == pytest.approx(expected)
    np.testing.assert_allclose(slope(np.stack([positions, -positions])), [expected, -expected])
    for bad in ([2.], [1., np.nan], [1., np.inf]):
        with pytest.raises(ValueError):
            slope(bad)


def test_pulse_series_and_experimental_splits():
    module = runpy.run_path(str(MODULE))
    data = module["read_series"](STUDY)
    result = module["compare"](data)
    assert result["samples"] == 39
    assert result["high_current_samples"] == 18
    assert result["speed_57_m_s"] == pytest.approx(26.56561, abs=1.e-5)
    assert result["sd_57_m_s"] == pytest.approx(4.79368, abs=1.e-5)
    assert result["mae_m_s"] == pytest.approx(4.09502, abs=1.e-5)
    assert result["high_current_mae_m_s"] == pytest.approx(4.24819, abs=1.e-5)
    assert result["experimental_16_m_s"] == pytest.approx(53.22, abs=.005)
    assert data["traces_nm"].shape == (10, 17, 33)
    np.testing.assert_allclose(data["traces_nm"][:, :, 0], 0, atol=1e-8)


def test_sixteenth_pulse_affects_figure_2a_only():
    module = runpy.run_path(str(MODULE))
    data = module["read_series"](STUDY)
    original = module["compare"](data)
    data["traces_nm"][:, -1, 1:] += 100
    changed = module["compare"](data)
    assert original["mae_m_s"] == changed["mae_m_s"]
    assert original["model_16_m_s"] != changed["model_16_m_s"]


def test_separated_wells_cannot_drift_without_drive():
    pytest.importorskip("scipy")
    simulate = runpy.run_path(str(MODULE))["simulate"]
    params = dict(eta_pN_s_m=.1, tau_ns=100., mob57_m_s=50., u057_m_s=6.)
    energy = -np.cos(np.arange(100) * (2 * np.pi / 20) + .1)
    np.testing.assert_allclose(simulate(energy, np.array([0.]), params, .25), 0, atol=1.e-8)
    with pytest.raises(ValueError, match="well"):
        simulate(np.zeros(100), np.array([0.]), params, .25)


def test_validation_download_contains_replay_inputs():
    from zipfile import ZipFile

    with ZipFile(STUDY / "fege-validation.zip") as archive:
        assert archive.read(MODULE.name) == MODULE.read_bytes()
        for filename in ("model.json", "series.npz", "landscapes.npz"):
            assert archive.read("reports/pulse-train/" + filename) == (
                STUDY / "pulse-train" / filename
            ).read_bytes()


def test_model_and_field_provenance_match(tmp_path):
    import hashlib
    import shutil

    module = runpy.run_path(str(MODULE))
    data = module["read_series"](STUDY)
    assert data["params"]["report_sha256"] == hashlib.sha256(
        (STUDY / "long2.skyrmion.json").read_bytes()
    ).hexdigest()
    result = module["compare"](data)
    assert result["model_16_m_s"] == pytest.approx(48.60745, abs=1.e-5)
    assert result["position_mae_nm"] == pytest.approx(135.22512, abs=1.e-5)
    shutil.copytree(STUDY / "pulse-train", tmp_path / "pulse-train")
    shutil.copyfile(STUDY / "song-figures.json", tmp_path / "song-figures.json")
    (tmp_path / "pulse-train" / "series.npz").write_bytes(b"corrupt")
    with pytest.raises(ValueError, match="SHA-256"):
        module["read_series"](tmp_path)
