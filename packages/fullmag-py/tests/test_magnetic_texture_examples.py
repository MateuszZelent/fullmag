"""Entrypoint-level authored IR checks for the magnetic-texture examples."""

from pathlib import Path

import pytest

import fullmag as fm

EXAMPLES = Path(__file__).resolve().parents[3] / "examples" / "magnetic_textures"

CASES = (
    ("fem_tube.py", "tube_dynamics", {"chiral_pillar"}, 6),
    ("pbc_crossing.py", "cross_seam", {"periodic_track"}, 1),
    ("skyrmion_lattice.py", "drift_and_phonons", {"b20_plate"}, 1),
    ("two_cores.py", "drive_opposing", {"nanotrack"}, 1),
    ("two_cores_cpu_smoke.py", "drive_opposing", {"nanotrack"}, 1),
    ("vortex_array.py", "ringdown", {"disk_0_0", "disk_0_1", "disk_1_0", "disk_1_1"}, 4),
    ("waveguide_controls.py", "propagate", {"waveguide"}, 1),
)


@pytest.mark.parametrize("filename,stage_id,object_ids,count", CASES)
def test_texture_example_ir(filename, stage_id, object_ids, count, monkeypatch):
    monkeypatch.setenv("FULLMAG_FEM_DEVICE", "cpu")
    monkeypatch.setenv("FULLMAG_WAVEGUIDE_CASE", "W4")
    loaded = fm.load_problem_from_script(EXAMPLES / filename, lightweight_assets=True)
    outputs = []
    for stage in loaded.stages:
        ir = stage.problem.to_ir(include_geometry_assets=False)
        outputs.extend(o for o in ir["study"]["sampling"]["outputs"] if o.get("kind") == "texture_monitor")
    assert len(outputs) == count
    assert {o["stage_id"] for o in outputs} == {stage_id}
    assert {o["object_id"] for o in outputs} == object_ids
    assert all(o["every_s"] > 0 and o["analysis_device"] == "cpu" for o in outputs)
    if filename == "two_cores_cpu_smoke.py":
        assert outputs[0]["config"]["max_cores"] == 2


@pytest.mark.parametrize("case", ("W0", "W1", "W2", "W3", "W5"))
def test_waveguide_protocol_cases_compile(case, monkeypatch):
    monkeypatch.setenv("FULLMAG_WAVEGUIDE_CASE", case)
    loaded = fm.load_problem_from_script(EXAMPLES / "waveguide_controls.py", lightweight_assets=True)
    for stage in loaded.stages:
        stage.problem.to_ir(include_geometry_assets=False)
