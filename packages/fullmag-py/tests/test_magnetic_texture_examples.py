"""Entrypoint-level authored IR checks for the magnetic-texture examples."""

from math import dist
from pathlib import Path

import pytest

import fullmag as fm

EXAMPLES = Path(__file__).resolve().parents[3] / "examples" / "magnetic_textures"

CASES = (
    ("fem_tube.py", "tube_dynamics", {"chiral_pillar"}, 6),
    ("pbc_crossing.py", "cross_seam", {"periodic_track"}, 1),
    ("skyrmion_lattice.py", "drift_and_phonons", {"b20_plate"}, 1),
    ("two_cores.py", "drive_opposing", {"nanotrack"}, 1),
    ("two_cores_cpu_live.py", "drive_opposing", {"nanotrack"}, 1),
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
    if filename == "two_cores_cpu_live.py":
        assert ir["problem_meta"]["runtime_metadata"]["interactive_session_requested"] is True
        assert ir["problem_meta"]["runtime_metadata"]["wait_for_solve"] is True
        assert stage.autosave.fields[0].every == outputs[0]["every_s"]
        assert outputs[0]["every_s"] == pytest.approx(20e-12, abs=1e-22)
    if filename in {"two_cores.py", "two_cores_cpu_smoke.py", "two_cores_cpu_live.py"}:
        assert outputs[0]["config"]["max_cores"] == 2
        drives = ir["field_drives"]
        assert len(drives) == 2
        assert all(d["enabled"] and d["target"]["kind"] == "region" for d in drives)
        assert all(d["target"]["object_id"] == "nanotrack" for d in drives)
        assert all(d["activation"] == {"kind": "stage_ids", "stage_ids": ["drive_opposing"]} for d in drives)
        assert all(d["spatial_profile"]["kind"] == "uniform" and d["waveform"]["kind"] == "constant" for d in drives)
        assert drives[0]["amplitude_B_T"] > 0
        assert drives[0]["amplitude_B_T"] == pytest.approx(drives[1]["amplitude_B_T"])
        assert drives[0]["direction"] == pytest.approx([-v for v in drives[1]["direction"]])
        regions = {r["region_id"]: r for r in ir["object_regions"]}
        targets = {d["target"]["region_id"] for d in drives}
        assert targets == {"left-core-seed", "right-core-seed"}
        assert all(regions[t]["owner_object"] == "nanotrack" and regions[t]["enabled"] for t in targets)
        shapes = [regions[t]["shape"] for t in sorted(targets)]
        assert all(shape["kind"] == "cylinder" for shape in shapes)
        assert dist(shapes[0]["center"][:2], shapes[1]["center"][:2]) > sum(s["radius"] for s in shapes)


def test_fem_tube_uses_unstructured_p1_and_physical_sections(monkeypatch):
    monkeypatch.setenv("FULLMAG_FEM_DEVICE", "cpu")
    loaded = fm.load_problem_from_script(EXAMPLES / "fem_tube.py", lightweight_assets=True)
    ir = loaded.stages[-1].problem.to_ir(include_geometry_assets=False)
    metadata = ir["problem_meta"]["runtime_metadata"]
    tube = metadata["magnetic_textures_fem_tube"]
    mesh = metadata["mesh_workflow"]["per_geometry"][0]
    assert mesh["mesh_strategy"] == "free_tetrahedral"
    assert mesh["order"] == tube["magnetization_order"] == 1
    assert loaded.stages[-1].problem.discretization.fem.magnetization_order == 1
    assert mesh["maximum_element_size"] == tube["maximum_element_size_m"]
    assert mesh["maximum_element_size"] < 10e-9  # Resolve the authored wall width.
    assert "layers" not in tube
    sections = ir["study"]["sampling"]["outputs"]
    z = [o["support"]["slice_coordinate_m"] for o in sections if o.get("kind") == "texture_monitor"]
    assert z == pytest.approx([-25e-9, -15e-9, -5e-9, 5e-9, 15e-9, 25e-9])
    assert z == pytest.approx(tube["z_section_planes_m"])
    assert all(-tube["thickness_m"] / 2 < plane < tube["thickness_m"] / 2 for plane in z)


@pytest.mark.parametrize("case", ("W0", "W1", "W2", "W3", "W5"))
def test_waveguide_protocol_cases_compile(case, monkeypatch):
    monkeypatch.setenv("FULLMAG_WAVEGUIDE_CASE", case)
    loaded = fm.load_problem_from_script(EXAMPLES / "waveguide_controls.py", lightweight_assets=True)
    for stage in loaded.stages:
        stage.problem.to_ir(include_geometry_assets=False)
