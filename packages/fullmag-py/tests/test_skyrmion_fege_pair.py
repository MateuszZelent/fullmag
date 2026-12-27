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
