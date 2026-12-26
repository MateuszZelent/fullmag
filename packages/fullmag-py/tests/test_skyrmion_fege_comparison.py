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
