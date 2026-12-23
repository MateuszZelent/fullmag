"""Source and IR guards for the controlled FeGe runs."""

from pathlib import Path
import runpy

import fullmag as fm
import pytest


EXAMPLES = Path(__file__).resolve().parents[3] / "examples"
GEN = runpy.run_path(str(EXAMPLES / "prepare_fege_validation.py"))


@pytest.mark.parametrize("key", list(GEN["CASES"]))
def test_frozen_inputs_and_reproducible_controls(key, tmp_path):
    spec = GEN["CASES"][key]
    script = GEN["prepare"](key, tmp_path)
    with pytest.raises(FileExistsError):
        GEN["prepare"](key, tmp_path)
    loaded = fm.load_problem_from_script(script, lightweight_assets=True)
    stages = [s for s in loaded.stages if s.action is None]
    relax, drive, free = stages[0], stages[-2], stages[-1]
    ir = drive.problem.to_ir(include_geometry_assets=False)
    assert ir["pbc"]["axes"] == ["periodic", "open", "open"]
    stt = ir["spin_torque_modules"][0]
    assert stt["current_density"] == [spec["current"], 0, 0]
    assert stt["formula_version"] == "zhang_li.mumax3.v1"
    if spec["song"]:
        assert stt["degree"] / (1 + stt["beta"]**2) == pytest.approx(0.7)
    else:
        assert stt["degree"] == 0.7
    if spec.get("probe"):
        assert drive.default_until_seconds == free.default_until_seconds == 1e-14
    else:
        assert drive.default_until_seconds == 5e-9
        assert free.default_until_seconds * 1e9 == pytest.approx(spec["end_ns"] - 5)
    if spec.get("pin_shift"):
        assert [s.stage_id for s in stages] == ["relax", "drift", "pulse", "free"]
        drift = stages[1]
        assert drift.default_until_seconds == 15e-9
        modules = drift.problem.to_ir(include_geometry_assets=False)["physics_graph"]["modules"]
        assert modules[-1]["activation"] == "inactive"
        assert ir["physics_graph"]["modules"][-1]["activation"] == "active"
        assert drive.autosave.to_ir()["fields"][0]["every_seconds"] == 5e-9
        free_every = free.autosave.to_ir()["fields"][0]["every_seconds"]
        assert free_every * 1e9 == pytest.approx(spec.get("free_stride_ns", 5))
    if "pinning" in spec:
        # Field assets are loaded only in the full execution document.
        execution = loaded.to_ir(
            requested_backend=None, execution_mode=None, execution_precision=None,
            include_geometry_assets=True, asset_cache=loaded.problem.geometry_asset_cache,
        )
        asset, = execution["material_field_assets"]
        assert asset["unit"] == "J/m^3" and asset["parameter"] == "ku1"
        size, count = (120000, 1000) if spec["cell_nm"] == 5 else (375000, 200)
        assert len(asset["values"]) == size
        assert asset["values"].count(-spec["pinning"]) == count
        assert asset["values"].count(0.0) == size - count
        assert ir["materials"][0]["anisotropy_axis"] == [0, 0, 1]
    else:
        assert not ir.get("material_parameter_fields")


def test_pilot_minimum_distance_includes_periodic_seam():
    indices = GEN["defect_indices"]()
    assert len(set(indices)) == 1000
    xyz = [(i % 200, i // 200 % 20, i // 4000) for i in indices]
    for n, (x, y, z) in enumerate(xyz):
        for a, b, c in xyz[:n]:
            assert min(abs(x - a), 200 - abs(x - a))**2 + (y - b)**2 + (z - c)**2 >= 9


def test_bond_field_is_the_energy_gradient_including_open_faces(monkeypatch):
    monkeypatch.syspath_prepend(str(EXAMPLES))
    import numpy as np
    from verify_fege_fields import MS, bonds

    rng = np.random.default_rng(42)
    m = rng.normal(size=(3, 5, 6, 8))
    m /= np.linalg.norm(m, axis=0)
    h = 2e-9
    _, b = bonds(m, h, 0.234)
    for index in [(0, 0, 0, 0), (1, 4, 5, 7), (2, 1, 3, 0), (0, 2, 3, 4)]:
        perturbation = np.zeros_like(m)
        perturbation[index] = 1e-4
        plus, _ = bonds(m + perturbation, h, 0.234)
        minus, _ = bonds(m - perturbation, h, 0.234)
        numerical = -(plus - minus) / (2e-4 * h**3 * MS)
        assert b[index] == pytest.approx(numerical, rel=1e-6)


def test_current_and_precession_signs(monkeypatch):
    monkeypatch.syspath_prepend(str(EXAMPLES))
    import numpy as np
    from verify_fege_fields import gilbert

    angle = np.arange(32) * np.pi / 16
    m = np.stack((np.cos(angle), np.sin(angle), np.zeros_like(angle)))[:, None, None, :]
    b = np.zeros_like(m)
    on = gilbert(m, b, 2e-9, 8.69e10)
    assert on[1, 0, 0, 0] > 0
    assert on[2, 0, 0, 0] < 0
    assert np.allclose(on, -gilbert(m, b, 2e-9, -8.69e10))
    b[2] = 0.234
    free = gilbert(m, b, 2e-9, 0)
    assert free[1, 0, 0, 0] > 0
    assert free[2, 0, 0, 0] > 0
