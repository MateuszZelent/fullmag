"""Calibrated flow and blind time-window checks for the FeGe tutorial."""

import copy
from pathlib import Path
import runpy

import numpy as np
import pytest


ROOT = Path(__file__).resolve().parents[3]
MODEL = runpy.run_path(str(ROOT / "examples" / "compare_skyrmion_fege.py"))
DATA = ROOT / "public_docs" / "site" / "_static" / "tutorials" / "skyrmion-fege"


def test_recovery_prediction_never_reads_the_late_displacements():
    t = np.arange(5, 130, 5)
    z = 4.0 * np.exp(-(t-5)/35)
    d = 230 - 50*z
    expected = d[-1]
    d[t > 15] = np.nan
    z[t > 15] = np.nan
    prediction = MODEL["recovery"](t, d, z)
    assert prediction["forecast_125_nm"] == pytest.approx(expected)
    assert prediction["tau_ns"] == pytest.approx(35)
    assert prediction["asymptote_nm"] == pytest.approx(230)


def test_offset_fit_excludes_the_high_current_data_and_the_other_panel():
    data = MODEL["read"](DATA, "song-figures.json")
    result = MODEL["compare_flow"](data, 0.81)
    assert result["calibration_count"] == 31
    assert result["test_count"] == 7
    changed = copy.deepcopy(data)
    for row in changed["fig2b_visible_J_GA_m2_v_m_s"]:
        if row[0] >= 78:
            row[1] += 50
    changed["fig2a_bar_200nm_px"] *= 2
    new = MODEL["compare_flow"](changed, 0.81)
    assert result["offset_m_s"] == new["offset_m_s"]
    assert result["text_86_9_m_s"] == new["text_86_9_m_s"]
    assert result["test_mae_m_s"] < new["test_mae_m_s"]
    assert result["fig2a_measured_m_s"] == pytest.approx(53.22, abs=0.01)


def test_projected_distance_wraps_the_crossing_in_the_drive():
    start = dict(core_x_mod_nm=20, core_y_nm=50, G_over_alpha_Dxx=50)
    switch = dict(core_x_mod_nm=175, core_y_nm=45)
    assert MODEL["projected_distance"]([start, switch]) == pytest.approx(295)


def test_public_reports_match_inputs_and_manifest():
    import hashlib

    cases = runpy.run_path(str(ROOT / "examples" / "prepare_fege_validation.py"))
    manifest = MODEL["read"](DATA, "validation.json")
    assert set(manifest) == set(cases["CASES"])
    assert {k for k, v in manifest.items() if not v["relaxation_pass"]} == {"pin200", "pinned2"}
    assert manifest["prepared2"]["drift"]["max_drift_nm"] < 2
    for name, run in manifest.items():
        spec = cases["CASES"][name]
        assert spec == run["inputs"]
        script = cases["render"](name, **spec).encode()
        assert hashlib.sha256(script).hexdigest() == run["script_sha256"]
        assert run["resolved"]["device"] == run["requested"]["device"] == "gpu"
        assert run["resolved"]["precision"] == "double"
        for frame in run["fields"]:
            assert abs(frame["energy_error_J"]) < 1e-27
            if "rhs_relative_L2" in frame:
                assert frame["rhs_relative_L2"] < 1e-5
        if not spec.get("probe"):
            report = (DATA / f"{name}.skyrmion.json").read_bytes()
            assert hashlib.sha256(report).hexdigest() == run["report_sha256"]
            clock, _, _ = MODEL["trace"](DATA, name)
            assert clock[-1] == pytest.approx(spec["end_ns"], abs=0.001)
    result = MODEL["comparison"](DATA)
    assert result["flow"]["test_max_relative"] < 0.2
    assert abs(result["flow"]["text_86_9_m_s"] / 50 - 1) < 0.2
    assert abs(result["flow"]["fig2a_predicted_m_s"] / result["flow"]["fig2a_measured_m_s"] - 1) < 0.2
    assert result["fig3c"]["pin20"]["mae_nm"] < result["fig3c"]["recovery5"]["mae_nm"]
    # The published direct observation is still transient.
    t, d, _ = MODEL["trace"](DATA, "prepared2")
    assert (d[-1] - np.interp(t[-1] - 60, t, d)) / d[-1] > 0.05


def test_downloads_match_the_current_examples_and_reports(tmp_path):
    packaging = runpy.run_path(str(ROOT / "scripts" / "analysis" / "package_fege_tutorial.py"))
    packaging["build"](tmp_path)
    for name in ("fege-python.zip", "fege-validation.zip"):
        from zipfile import ZipFile

        with ZipFile(DATA / name) as public, ZipFile(tmp_path / name) as rebuilt:
            assert public.namelist() == rebuilt.namelist()
            for item in public.namelist():
                assert public.read(item) == rebuilt.read(item)


def test_two_nm_inputs_and_public_reports(tmp_path, monkeypatch):
    import hashlib

    folder = DATA / "two-nm"
    record = MODEL["read"](folder, "runs.json")
    runs = record["runs"]
    assert set(runs) == {"s8a", "s8b", "fig3c", "open_fdm", "open_fem"}
    assert record["reference_sha256"] == hashlib.sha256((DATA / "song-figures.json").read_bytes()).hexdigest()
    for name in ("open-track.csv", "periodic.csv"):
        assert hashlib.sha256((folder / name).read_bytes()).hexdigest() == record["csv_sha256"][name]
    for key, run in runs.items():
        report = (folder / f"{key}.skyrmion.json").read_bytes()
        assert hashlib.sha256(report).hexdigest() == run["report_sha256"]
        backend = "fem" if key == "open_fem" else "fdm"
        assert run["resolved"] == dict(backend=backend, device="gpu", precision="double", mode="strict")
        assert run["resolved"].items() <= run["requested"].items()
        assert [item["stage"] for item in run["stages"]] == ["relax", "pulse", "free"]
        assert all(item["status"] == "completed" for item in run["stages"])

    monkeypatch.syspath_prepend(str(ROOT / "examples"))
    model = runpy.run_path(str(ROOT / "examples" / "prepare_fege_2nm.py"))
    cases = ("s8a", "s8b", "fig3c")
    assert len({runs[k]["field_sha256"]["initial"] for k in cases}) == 1
    assert len({runs[k]["mask_sha256"] for k in cases}) == 1
    for key, current in zip(cases, (9.5, 38., 57.)):
        run = runs[key]
        fresh = model["prepare"](tmp_path, current_ga=current, seed=2954, shell=2, k=20000, shift=435)
        original = fresh.read_bytes().replace(fresh.stem.encode(), run["name"].encode())
        assert hashlib.sha256(original).hexdigest() == run["script_sha256"]


def test_two_nm_distinguishes_calibration_and_open_track_errors():
    result = MODEL["two_nm_comparison"](DATA)
    assert result["samples"] == 83
    assert result["mae_nm"] == pytest.approx(4.832, abs=0.001)
    assert result["over_10_nm"] == 14
    pair = result["open_track"]
    assert pair["failed_times_ns"] == [12.5, 15.0]
    assert pair["dx_gap_nm"][2] == pytest.approx(0.295, abs=0.001)
    assert pair["dx_gap_nm"][-1] == pytest.approx(1.113, abs=0.001)
    assert pair["max_abs_local_Q_plus_one"] < 0.001
    assert pair["max_abs_plane_Q_plus_one"] > 0.15
    with pytest.raises(ValueError, match="continuous"):
        MODEL["trace"](DATA / "two-nm", "open_fem")


def test_two_nm_comparison_rejects_nonfinite_positions_and_unpaired_clocks(tmp_path):
    import csv
    import shutil

    folder = tmp_path / "two-nm"
    shutil.copytree(DATA / "two-nm", folder)
    shutil.copyfile(DATA / "song-figures.json", tmp_path / "song-figures.json")
    path = folder / "open-track.csv"
    with path.open(newline="") as stream:
        samples = list(csv.DictReader(stream))
    for key, bad in (("t_ns", "6.0"), ("x_nm", "NaN")):
        rows = copy.deepcopy(samples)
        rows[9][key] = bad
        with path.open("w", newline="") as stream:
            writer = csv.DictWriter(stream, fieldnames=rows[0].keys())
            writer.writeheader()
            writer.writerows(rows)
        with pytest.raises(ValueError, match="open-track"):
            MODEL["two_nm_comparison"](tmp_path)


def test_periodic_table_and_download_use_the_same_two_nm_data():
    from zipfile import ZipFile

    reference = MODEL["read"](DATA, "song-figures.json")
    table = np.loadtxt(DATA / "two-nm" / "periodic.csv", delimiter=",", skiprows=1)
    assert len(table) == 83
    with ZipFile(DATA / "fege-validation.zip") as archive:
        assert "prepare_fege_2nm.py" in archive.namelist()
        for key, current in (("s8a", 9.5), ("s8b", 38.), ("fig3c", 57.)):
            file = f"two-nm/{key}.skyrmion.json"
            assert archive.read("reports/" + file) == (DATA / file).read_bytes()
            *_, times, target, delta = MODEL["two_nm_trace"](DATA, key, reference)
            expected = np.column_stack((times, target, target + delta, delta))
            np.testing.assert_allclose(table[table[:, 0] == current, 1:5], expected, atol=1e-8)


def test_public_comparison_rejects_plausible_but_changed_open_displacements(tmp_path):
    import shutil

    folder = tmp_path / "two-nm"
    shutil.copytree(DATA / "two-nm", folder)
    shutil.copyfile(DATA / "song-figures.json", tmp_path / "song-figures.json")
    path = folder / "open-track.csv"
    contents = path.read_bytes()
    for before, after in ((b"37.44925", b"38.44925"), (b"44.79889", b"42.79889")):
        assert contents.count(before) == 1
        path.write_bytes(contents.replace(before, after))
        with pytest.raises(ValueError, match="open-track.csv"):
            MODEL["two_nm_comparison"](tmp_path)
