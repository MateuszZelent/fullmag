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


def test_long_run_distinguishes_a_local_cycle_from_net_motion():
    cycle = runpy.run_path(str(MODULE))["cycle"]
    # Enter the fixed well after two transients, then a different map rocks
    # across the origin without translating by a full period.
    assert cycle([1, 2, 2], 0) == (2, 1, 0)
    assert cycle([-1, 1, 3], 0) == (0, 2, 0)
    assert cycle([1, 2, 3], -1) == (0, 3, 1)
    assert cycle([-1, 0, 1], 3) == (0, 3, -1)
    assert cycle([1, 7, 2], 0) == (1, 1, 2)
    assert cycle([1, -30, 2], 0) is None
    assert cycle([1, -30, 2], 2) == (0, 1, 0)


def test_pulse_count_preserves_the_original_sixteen_positions_and_unwraps():
    follow = runpy.run_path(str(MODULE))["follow"]
    transfer = np.array([[1, 2, 3], [-1, 0, 1], [1, 2, 2], [0, 1, 2]])
    wells = np.array([4., 14., 24.])
    positions = follow(transfer, wells, 30., 0, 30)
    assert positions.shape == (31, 4)
    np.testing.assert_array_equal(positions[:17], follow(transfer, wells, 30., 0, 16))
    np.testing.assert_array_equal(positions[-1], [300, -300, 20, 0])
    np.testing.assert_array_equal(positions[:, 0], np.arange(31)*10.)
    with pytest.raises(ValueError, match="settle"):
        follow(np.array([[1, -30, 2]]), wells, 30., 0, 2)


def test_duration_uses_the_same_maps_and_distinguishes_rocking_from_transport():
    from zipfile import ZipFile

    module = runpy.run_path(str(MODULE))
    data = module["read_series"](STUDY)
    result = module["duration"](data)
    assert result["samples"] == 39
    assert result["mae30_m_s"] == pytest.approx(4.552488, abs=1.e-6)
    assert result["high_current_mae30_m_s"] == pytest.approx(4.105556, abs=1.e-6)
    rows = {r["current_GA_m2"]: r for r in result["currents"]}
    assert len(rows) == 33
    assert rows[38.]["speed15_m_s"] == pytest.approx(5.28853, abs=1.e-5)
    assert rows[38.]["speed30_m_s"] == pytest.approx(3.60, abs=.005)
    assert rows[38.]["local_cycles"] == 3
    assert rows[38.]["fixed"] == 7
    assert rows[42.4]["fixed"] == 10
    assert rows[57.]["transport"] == 1
    assert rows[57.]["max_transient"] == 76
    assert rows[84.7]["transport"] == 10
    assert rows[86.9]["cycle_speed_m_s"] == pytest.approx(49.77, abs=.005)
    with ZipFile(STUDY / "fege-validation.zip") as archive:
        assert archive.read("reports/pulse-train/duration.csv") == (STUDY / "pulse-train/duration.csv").read_bytes()


def test_duration_requires_the_correct_seed_and_current_order(tmp_path):
    import hashlib
    import json
    import shutil

    module = runpy.run_path(str(MODULE))
    folder = tmp_path / "pulse-train"
    shutil.copytree(STUDY / "pulse-train", folder)
    shutil.copyfile(STUDY / "song-figures.json", tmp_path / "song-figures.json")
    path = folder / "duration.csv"
    path.write_text(path.read_text().replace("3200,", "3201,", 1))
    with pytest.raises(ValueError, match="SHA-256"):
        module["read_series"](tmp_path)
    params = folder / "model.json"
    meta = json.loads(params.read_bytes())
    meta["duration_sha256"] = hashlib.sha256(path.read_bytes()).hexdigest()
    params.write_text(json.dumps(meta))
    with pytest.raises(ValueError, match="duration"):
        module["read_series"](tmp_path)
