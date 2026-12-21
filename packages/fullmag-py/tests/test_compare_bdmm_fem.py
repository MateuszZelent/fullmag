"""Contract tests for the standalone FEM BDMM comparison tool."""

import hashlib
import importlib.util
import json
from pathlib import Path
import sys

import numpy as np
import pytest


_SCRIPT = Path(__file__).resolve().parents[3] / "examples/validation/compare_bdmm_fem.py"
_SPEC = importlib.util.spec_from_file_location("compare_bdmm_fem", _SCRIPT)
compare = importlib.util.module_from_spec(_SPEC)
sys.modules[_SPEC.name] = compare
_SPEC.loader.exec_module(compare)


def encode(value):
    return json.dumps(value, ensure_ascii=False, separators=(",", ":"), allow_nan=False).encode()


def write_result(root, name, *, phase=1, swap=False, degenerate=False, rotate=False,
                 change_mesh=False, change_equilibrium=False, change_frequency=False):
    run = root / name
    run.mkdir(parents=True)
    (run / "fullmag-run.json").write_bytes(encode({"stages": [{"id": name}]}))
    length = 1e-8 * (2 if change_mesh else 1)
    nodes = [[0., 0., 0.], [length, 0., 0.], [0., length, 0.], [0., 0., length]]
    mesh = {"nodes": nodes, "cells": {"types": ["tet4"], "offsets": [0, 4], "nodes": [0, 1, 2, 3]},
            "element_markers": [1], "facets": {}, "boundary_markers": [],
            "periodic_boundary_pairs": [], "periodic_node_pairs": []}
    physics = {"material": {"saturation_magnetisation": 8e5},
               "mesh_parts": [{"role": "magnetic_object",
                               "element_selector": {"kind": "element_range", "start": 0, "count": 1}}],
               "external_field": [1., 0., 0.], "gyromagnetic_ratio": 221100.,
               "enable_exchange": True, "enable_demag": False, "spin_wave_bc": {},
               "magnetostatic_bc": None, "air_box_config": None, "domain_frame": {},
               "exchange_bc": None, "damping_policy": "ignore", "fe_order": 1, "precision": "double"}
    equilibrium = [[0., 1., 0.] if change_equilibrium else [1., 0., 0.]] * 4
    plan = {"kind": "fem_eigen", "mesh": mesh, "equilibrium_magnetization": equilibrium, **physics}
    g = 2 * np.pi / 1e-8
    harmonics = [{"orders": [n, 0, 0], "k_rad_per_m": [n * g, 0., 0.], "weights_xyz": [0., .1, .2]}
                 for n in (-1, 0, 1)]
    modes, files = [], {}
    for i in range(2):
        raw = 1 - i if swap else i
        vector = np.zeros((4, 3), dtype="<c16")
        if rotate:
            vector[:, 1] = 1 / np.sqrt(2)
            vector[:, 2] = (1 if i == 0 else -1) / np.sqrt(2)
        else:
            vector[:, i + 1] = 1
        vector *= phase
        freq = 2e9 if degenerate else (2e9 + i * 1e9)
        if change_frequency:
            freq *= 1.1
        modes.append({"raw_mode_index": raw, "frequency_real_hz": freq, "frequency_imag_hz": 0.,
                      "zero_mode": False, "mode_field_available": True, "bloch_harmonics": harmonics})
        files[f"eigen/mode_fields/sample_0000/mode_{raw:04d}/vector.bin"] = vector.tobytes()
    spectrum = {"schema_version": "eigen_spectrum.v3", "solver_id": "cpu",
                "bdmm": {"schema_version": "fem_bdmm.v1", "projection": "consistent_p1_envelope",
                         "translations_m": [[1e-8, 0., 0.]], "reciprocal_rad_per_m": [[g, 0., 0.]]},
                "samples": [{"sample_index": 0, "k_vector": [0., 0., 0.], "modes": modes}]}
    files["metadata.json"] = encode({"execution_plan": {"backend_plan": plan}, "material_field_assets": []})
    files["eigen/spectrum.v3.json"] = encode(spectrum)
    members = {key: {"byte_length": len(value), "sha256": "sha256:" + hashlib.sha256(value).hexdigest()}
               for key, value in files.items()}
    body = {"schema_version": "frequency_domain_artifact_generation.v2", "members": members}
    identity = "sha256:" + hashlib.sha256(encode(body)).hexdigest()
    selector = run / "frequency_domain/generation.v2.json"
    selector.parent.mkdir()
    selector.write_bytes(encode({"generation_id": identity, "content": body}))
    generation = selector.parent / "generations" / identity[7:]
    for key, value in files.items():
        path = generation / key
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(value)
    return run, generation


def test_phase_permutation_and_stage_selection(tmp_path):
    before, generation = write_result(tmp_path, "reference")
    after, _ = write_result(tmp_path, "reduced", phase=1j, swap=True)
    with pytest.raises(ValueError, match="found 2"):
        compare.load_result(tmp_path)
    a = compare.load_result(tmp_path, "reference")
    b = compare.load_result(tmp_path, "reduced")
    assert compare.select_generation(before) == generation
    rows, weights = compare.compare(a, b)
    assert len(rows) == 2 and len(weights) == 6
    assert [r["after_mode"] for r in rows] == [1, 0]
    assert all(r["subspace_min_overlap"] == pytest.approx(1) for r in rows)
    assert max(r["relative_frequency_error"] for r in rows) == 0
    assert compare.load_result(after).base == b.base


@pytest.mark.parametrize(("option", "message"), [
    ("change_mesh", "mesh differs"),
    ("change_equilibrium", "equilibrium magnetization differs"),
])
def test_reject_different_linearization(tmp_path, option, message):
    a, _ = write_result(tmp_path, "before")
    b, _ = write_result(tmp_path, "after", **{option: True})
    with pytest.raises(ValueError, match=message):
        compare.compare(compare.load_result(a), compare.load_result(b))


def test_reject_corrupt_profile(tmp_path):
    run, base = write_result(tmp_path, "run")
    path = base / "eigen/mode_fields/sample_0000/mode_0000/vector.bin"
    path.write_bytes(b"corrupted")
    with pytest.raises(ValueError, match="checksum mismatch"):
        result = compare.load_result(run)
        compare.compare(result, result)


def test_degenerate_basis_rotation_uses_subspace(tmp_path):
    a, _ = write_result(tmp_path, "before", degenerate=True)
    b, _ = write_result(tmp_path, "after", degenerate=True, rotate=True)
    rows, _ = compare.compare(compare.load_result(a), compare.load_result(b))
    assert all(r["profile_overlap"] == pytest.approx(1 / np.sqrt(2)) for r in rows)
    assert all(r["subspace_min_overlap"] == pytest.approx(1) for r in rows)


def test_frequency_difference_is_reported(tmp_path):
    a, _ = write_result(tmp_path, "before")
    b, _ = write_result(tmp_path, "after", change_frequency=True)
    rows, _ = compare.compare(compare.load_result(a), compare.load_result(b))
    assert max(r["relative_frequency_error"] for r in rows) == pytest.approx(.1)
