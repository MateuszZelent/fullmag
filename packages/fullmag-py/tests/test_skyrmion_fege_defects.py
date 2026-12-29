"""Check the S8b defect diagnostics against elementary spin configurations."""

import runpy
from pathlib import Path

import numpy as np
import pytest


ROOT = Path(__file__).resolve().parents[3]
EXAMPLES = ROOT / "examples"
STUDY = ROOT / "public_docs/site/_static/tutorials/skyrmion-fege"


def test_periodic_spiral_has_signed_dmi_and_no_surface_bond():
    energy = runpy.run_path(str(EXAMPLES / "fege_defects.py"))["energies"]
    # One period along x, (0, cos(theta), sin(theta)), with a pin at x = 1.
    h, step = 2.e-9, np.pi / 4
    angle = np.arange(8) * step
    m = np.stack((np.zeros(8), np.cos(angle), np.sin(angle)))[:, None, None, :]
    result = energy(m, [1])
    assert result["exchange_J"] == pytest.approx(8 * 3.25e-12 * h * (2 - 2*np.cos(step)), abs=1e-32)
    assert result["dmi_J"] == pytest.approx(-8 * .583e-3 * h**2 * np.sin(step), abs=1e-32)
    assert abs(result["zeeman_J"]) < 1e-32
    assert result["pin_J"] == pytest.approx(20_000 * h**3 * .5, abs=1e-32)
    assert result["force_h_pN"] == pytest.approx(-20_000 * h**2 * 1e12 / 2)
    assert abs(result["force_2h_pN"]) < 1e-12

    # Along y there are seven bonds. Swapping x and y reverses the chirality.
    field = m[[1, 0, 2]].swapaxes(2, 3)
    other = energy(field, [1])
    assert other["dmi_J"] == pytest.approx(-7 * result["dmi_J"] / 8, abs=1e-32)
    assert other["exchange_J"] == pytest.approx(7 * result["exchange_J"] / 8, abs=1e-32)
    assert other["force_h_pN"] == 0


def test_uniform_pinning_contribution_and_mask_validation():
    energy = runpy.run_path(str(EXAMPLES / "fege_defects.py"))["energies"]
    m = np.zeros((3, 5, 6, 8))
    m[2] = 1
    row = energy(m, [0, 239])
    assert row["exchange_J"] == row["dmi_J"] == row["force_h_pN"] == 0
    assert row["zeeman_J"] == pytest.approx(-384e3 * .15 * 240 * (2e-9)**3, abs=1e-32)
    assert row["pin_J"] == pytest.approx(2 * 20_000 * (2e-9)**3, abs=1e-32)
    for pins in ([0, 0], [240], [-1], [1.5]):
        with pytest.raises(ValueError, match="mask"):
            energy(m, pins)
    m[0, 0, 0, 0] = np.nan
    with pytest.raises(ValueError, match="unit"):
        energy(m, [0])


def test_case_uses_only_the_seven_published_times_and_checks_every_frame():
    compare = runpy.run_path(str(EXAMPLES / "fege_defects.py"))["compare_case"]
    t = np.arange(9) * 5.
    samples = [dict(time_s=s * 1e-9, x_m=(500 - 2*s) * 1e-9, y_m=50e-9, q=-1.,
                    energy_J=(40-s) * 1e-21, status="ok") for s in t]
    rows = [dict(t_ns=s, dx_nm=2*s, dy_nm=0., Q=-1., total_J=(40-s)*1e-21,
                 exchange_J=20e-21, dmi_J=-20e-21, zeeman_J=0., pin_J=(40-s)*1e-21,
                 force_h_pN=0., force_2h_pN=0.) for s in t]
    points = np.column_stack((t[2:], 2*t[2:] + 3))
    result = compare(samples, rows, points)
    assert result["mae_nm"] == pytest.approx(3.)
    assert result["dx40_nm"] == pytest.approx(80.)
    assert result["drop_after_pulse_zJ"] == pytest.approx(35.)
    for column, value, error in (("t_ns", 1., "time"), ("dx_nm", 3., "trajectory"),
                                 ("Q", np.nan, "finite"), ("pin_J", 100e-21, "energy")):
        bad = [row.copy() for row in rows]
        bad[1][column] = value
        with pytest.raises(ValueError, match=error):
            compare(samples, bad, points)
    with pytest.raises(ValueError, match="time"):
        compare(samples, rows, points[:-1])
    samples[3]["status"] = "ambiguous"
    with pytest.raises(ValueError, match="core"):
        compare(samples, rows, points)


def test_field_check_binds_the_input_script_before_reading_any_arrays(tmp_path, monkeypatch):
    monkeypatch.syspath_prepend(str(EXAMPLES))
    check = runpy.run_path(str(EXAMPLES / "fege_defects.py"))["check_zarr"]
    root = tmp_path / "variant.zarr"
    root.mkdir()
    root.with_suffix(".py").write_text("# wrong model")
    with pytest.raises(ValueError, match="input"):
        check(root, "s8b", "0" * 64)


def test_public_reports_reproduce_two_maps_and_relaxation_control(tmp_path, monkeypatch):
    import hashlib
    import json
    from zipfile import ZipFile

    monkeypatch.syspath_prepend(str(EXAMPLES))
    audit = runpy.run_path(str(EXAMPLES / "fege_defects.py"))
    generator = runpy.run_path(str(EXAMPLES / "prepare_fege_2nm.py"))
    study = STUDY / "two-nm"
    controls = json.loads((study / "defects.json").read_bytes())
    original = json.loads((study / "runs.json").read_bytes())["runs"]["s8b"]
    assert original["name"] == "j380_map2954_r2_k20000_x435"
    assert controls["baseline"] == "s8b"
    assert controls["reference_sample_times_ns"] == list(range(10, 41, 5))
    assert controls["window_ns"] == [0, 40]
    assert (controls["grid_nm"], controls["pins"], controls["spacing_nm"]) == (2, 1000, 15)
    assert (controls["K_J_m3"], controls["shift_cells"]) == (20000, 435)
    traces, stats, points = audit["read_study"](STUDY)
    assert points[-1].tolist() == [40., 42.4]
    masks = {}
    for key, seed, shell in (("s8b", 2954, 2), ("smaller", 2954, 1), ("relocated", 2955, 2),
                            ("extended", 2955, 2)):
        record = original if key == "s8b" else controls["runs"][key]
        sites = generator["indices"](generator["centres"](seed), shell, 435)
        masks[key] = set(sites)
        assert hashlib.sha256(np.asarray(sites, dtype="<u4").tobytes()).hexdigest() == record["mask_sha256"]
        assert record["resolved"] == dict(backend="fdm", device="gpu", precision="double", mode="strict")
        assert record["resolved"].items() <= record["requested"].items()
        assert stats[key]["relaxed"] is (key != "relocated")
        if key == "relocated":
            assert stats[key]["initial_max_torque_uT"] == pytest.approx(16.15466, abs=.001)
            assert record["field_sha256"]["initial"] == "7143d6dcd33e0ca752f7f5e60e179b4fb15b89bac7450f1341aecab89446b725"
        else:
            assert record["initial_max_torque_T"] <= 1.e-5
        assert [r["stage"] for r in record["stages"]] == ["relax", "pulse", "free"]
        assert all(r["status"] == "completed" for r in record["stages"])
        if key != "s8b":
            budget = 8_000_000 if key == "extended" else 2_000_000
            script = generator["prepare"](tmp_path, current_ga=38., seed=seed, shell=shell,
                                          k=20000, shift=435, end_ns=40, relax_steps=budget)
            assert hashlib.sha256(script.read_bytes()).hexdigest() == record["script_sha256"]
            assert record["sites"] == len(sites)
            assert record["observations"] == 9
            assert record["relaxed"] is stats[key]["relaxed"]
            assert record["starting_condition"] == ("torque_converged" if stats[key]["relaxed"] else "step_limit")
            assert record["max_relax_steps"] == budget and record["torque_tolerance_T"] == 1.e-5
            assert record["K_J_m3"] == 20000 and record["current_A_m2"] == 38e9
        assert stats[key]["max_energy_residual_J"] < 1e-28
        assert stats[key]["max_abs_Q_plus_one"] < .05
        assert len({r["field_sha256"] for r in traces[key]}) == 9
        assert stats[key]["drop_after_pulse_zJ"] > 0
    assert masks["extended"] == masks["relocated"]
    assert controls["runs"]["extended"]["relax_steps"] == 4421792
    assert stats["extended"]["mae_nm"] == pytest.approx(36.37168, abs=1e-4)
    assert stats["extended"]["dx40_nm"] - stats["s8b"]["dx40_nm"] == pytest.approx(62.88845, abs=1e-4)
    assert stats["extended"]["dx5_nm"] == pytest.approx(26.03064, abs=1e-4)
    assert stats["extended"]["dx40_nm"] == pytest.approx(100.026545, abs=1e-4)
    assert stats["extended"]["dx40_nm"] - stats["relocated"]["dx40_nm"] == pytest.approx(.25385, abs=1e-4)
    assert len(masks["smaller"]) == 7000 and masks["smaller"] < masks["s8b"]
    assert len(masks["s8b"]) == len(masks["relocated"]) == 19000
    assert len(masks["s8b"] & masks["relocated"]) == controls["overlap_cells"] == 216
    assert stats["s8b"]["dx40_nm"] == pytest.approx(37.1381, abs=1e-4)
    assert stats["smaller"]["dx40_nm"] == pytest.approx(79.18038, abs=1e-4)
    assert stats["s8b"]["mae_nm"] == pytest.approx(9.986, abs=.001)
    assert stats["smaller"]["mae_nm"] == pytest.approx(23.849, abs=.001)
    assert float(traces["s8b"][7]["force_h_pN"]) == pytest.approx(-1.171, abs=.001)
    assert float(traces["smaller"][7]["force_h_pN"]) == pytest.approx(.366, abs=.001)
    with ZipFile(STUDY / "fege-validation.zip") as archive:
        assert archive.read("fege_defects.py") == (EXAMPLES / "fege_defects.py").read_bytes()
        for filename in ("defects.json", "defects.csv", "smaller.skyrmion.json",
                         "relocated.skyrmion.json", "extended.skyrmion.json"):
            assert archive.read("reports/two-nm/" + filename) == (study / filename).read_bytes()


def test_step_limit_is_not_a_relaxed_initial_condition():
    check = runpy.run_path(str(EXAMPLES / "fege_defects.py"))["check_relaxation"]
    assert check("smaller", {"initial_max_torque_T": 1.e-5}) is True
    assert check("relocated", {"initial_max_torque_T": 16.15466e-6}) is False
    for value in (float("nan"), -1., float("inf")):
        with pytest.raises(ValueError, match="torque"):
            check("s8b", {"initial_max_torque_T": value})
    with pytest.raises(ValueError, match="relaxation"):
        check("smaller", {"initial_max_torque_T": 16.15466e-6})
    with pytest.raises(ValueError, match="relaxation"):
        check("relocated", {"initial_max_torque_T": 9.e-6})
    with pytest.raises(ValueError, match="relaxation"):
        check("relocated", {"initial_max_torque_T": 16.15466e-6, "relaxed": True})
    with pytest.raises(ValueError, match="relaxation"):
        check("smaller", {"initial_max_torque_T": 9.e-6, "starting_condition": "step_limit"})
    with pytest.raises(ValueError, match="relaxation"):
        check("smaller", {"initial_max_torque_T": 9.e-6, "torque_tolerance_T": 2.e-5})
