"""Check the replay files for the 2 nm FeGe GPU controls without running a solver."""

import hashlib
import json
from pathlib import Path
import runpy
from zipfile import ZipFile

import numpy as np
import pytest


ROOT = Path(__file__).resolve().parents[3]
EXAMPLES = ROOT / "examples"
PAIR = EXAMPLES / "fege_pair"
STUDY = ROOT / "public_docs/site/_static/tutorials/skyrmion-fege"
DATA = STUDY / "two-nm"
MESH_SHA = "7f37530a739cc2de85cd2d6b3f5630377ed87d23ee6a151f89421d1104f9cddc"


def test_replay_open_scripts_match_solver_inputs_and_download():
    runs = json.loads((DATA / "runs.json").read_bytes())["runs"]
    with ZipFile(STUDY / "fege-validation.zip") as archive:
        for key in ("open_fdm", "open_fem"):
            run = runs[key]
            name = run["name"]
            script = PAIR / name / (name + ".py")
            content = script.read_bytes()
            assert hashlib.sha256(content).hexdigest() == run["script_sha256"]
            assert archive.read(script.relative_to(EXAMPLES).as_posix()) == content
            if key == "open_fem":
                assert (MESH_SHA + ".json").encode() in content
        assert archive.read("fege_pair/build_mesh.py") == (PAIR / "build_mesh.py").read_bytes()


def test_tetrahedral_lattice_has_shared_diagonals_and_outward_normals(tmp_path):
    module = runpy.run_path(str(PAIR / "build_mesh.py"))
    assert module["MESH_SHA256"] == MESH_SHA
    lattice = module["lattice"](4, 3, 2, 1.)
    nodes, cells, faces = (lattice[k] for k in ("nodes", "elements", "boundary_faces"))
    assert nodes.shape == (60, 3)
    assert cells.shape == (144, 4)
    assert faces.shape == (104, 3)
    assert np.allclose(np.linalg.det(nodes[cells[:, 1:]] - nodes[cells[:, :1]]), 1)
    body = cells[:, (0, 3)].reshape(-1, 6, 2)
    assert np.all(body == body[:, :1, :])
    assert np.all(nodes[body[:, 0, 1]] - nodes[body[:, 0, 0]] == 1)
    a, b, c = nodes[faces].transpose(1, 0, 2)
    assert np.all(np.sum(np.cross(b - a, c - a) * a, axis=1) > 0)
    # Wrong geometry must never be published under the fixed asset name.
    with pytest.raises(ValueError, match="SHA-256"):
        module["write_mesh"](lattice, tmp_path)
    assert not list(tmp_path.iterdir())


@pytest.mark.parametrize("seed,shell,expected", [
    (2954, 1, "ca4524fee371b7ceb234483d4b6d4ed493fa8c938ad85a6eded3d798060198c5"),
    (2955, 2, "960840d32bbb91012c24de9ef23e4f199184cb7110eec0dd9e702aade0bf2ca4"),
])
def test_short_controls_match_pinned_scripts(monkeypatch, tmp_path, seed, shell, expected):
    monkeypatch.syspath_prepend(str(EXAMPLES))
    model = runpy.run_path(str(EXAMPLES / "prepare_fege_2nm.py"))
    kwargs = dict(current_ga=38., seed=seed, shell=shell, k=20000, shift=435)
    source = model["prepare"](tmp_path, **kwargs, end_ns=40)
    assert source.stem.endswith("_t40")
    assert hashlib.sha256(source.read_bytes()).hexdigest() == expected
    for invalid in (5, 12, 151):
        with pytest.raises(ValueError, match="end_ns"):
            model["prepare"](tmp_path, **kwargs, end_ns=invalid)
    with pytest.raises(ValueError, match="probe"):
        model["prepare"](tmp_path, **kwargs, end_ns=40, probe=True)


def test_public_maps_reproduce_signed_moments_and_frame_colours():
    import base64

    module = runpy.run_path(str(PAIR / "measure.py"))
    measured = module["compare"](DATA)
    source = json.loads((DATA / "fields/open-planes.json").read_bytes())
    for method in ("fdm", "fem"):
        file = DATA / f"fields/{method}.npz"
        with ZipFile(STUDY / "fege-validation.zip") as archive:
            assert archive.read(f"reports/two-nm/fields/{file.name}") == file.read_bytes()
            assert archive.read("fege_pair/measure.py") == (PAIR / "measure.py").read_bytes()
        with np.load(file, allow_pickle=False) as data:
            planes = data["m"]
            assert planes.shape == (7, 50, 100, 3)
            assert planes.dtype == np.float64
            assert np.allclose(data["time_ns"], np.arange(7) * 2.5, atol=0.001, rtol=0)
        assert len(source[method]) == len(measured[method]) == len(planes)
        for actual, frame, plane in zip(source[method], measured[method], planes):
            assert actual.keys() == frame.keys()
            image = np.frombuffer(base64.b64decode(actual["mz"], validate=True), dtype=np.int8)
            assert np.max(abs(image.reshape(50, 100) / 127 - plane[..., 2])) < 0.004
            for key, value in frame.items():
                if key != "mz":
                    assert actual[key] == pytest.approx(value, rel=0, abs=1.e-9)
    assert source["fdm"][2]["local"][0] == pytest.approx(62.55075, abs=1.e-5)
    assert source["fem"][2]["local"][0] == pytest.approx(62.86309, abs=1.e-5)
    assert source["fdm"][0]["plane"][2] == pytest.approx(-0.83635, abs=1.e-5)
    assert source["fem"][0]["local"][2] == pytest.approx(-0.99911, abs=1.e-5)


def test_midplane_analysis_rejects_missing_core_or_bad_vectors():
    module = runpy.run_path(str(PAIR / "measure.py"))
    with np.load(DATA / "fields/fdm.npz", allow_pickle=False) as data:
        field = data["m"][0]
    with pytest.raises(ValueError, match="core"):
        module["moments"](np.full_like(field, [0., 0., 1.]))
    for invalid in (np.nan, 0.0, 3.0):
        damaged = field.copy()
        damaged[0, 0] = invalid
        with pytest.raises(ValueError, match="unit"):
            module["moments"](damaged)


def test_frame_analysis_refuses_a_mismatched_comparison(tmp_path):
    import shutil

    module = runpy.run_path(str(PAIR / "measure.py"))
    shutil.copytree(DATA / "fields", tmp_path / "fields")
    csv = (DATA / "open-track.csv").read_text()
    (tmp_path / "open-track.csv").write_text(csv.replace("FDM,0.0,", "FDM,1.0,", 1))
    with pytest.raises(ValueError, match="time"):
        module["compare"](tmp_path)
    (tmp_path / "open-track.csv").write_text(csv.replace("37.44925", "38.44925", 1))
    with pytest.raises(ValueError, match="moment"):
        module["compare"](tmp_path)
