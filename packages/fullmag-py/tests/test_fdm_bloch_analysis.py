"""Analysis contract tests for the standalone Fullmag FDM Bloch job."""

import json
from pathlib import Path
import tempfile
import unittest

import numpy as np

try:
    import scipy
    import threadpoolctl
except ImportError as exc:
    raise unittest.SkipTest("Requires Fullmag analysis dependencies") from exc

from fullmag.analysis.fdm_bloch import solve, track_branches
from fullmag.analysis.fdm_bloch.equilibrium import read_equilibrium


def write_run(root: Path):
    # A saturated, fully populated monolayer is stationary by inversion symmetry.
    base = root / "artifacts"
    (base / "mesh").mkdir(parents=True, exist_ok=True)
    cells = [5, 4, 1]
    step = [5e-9] * 3
    mask = [True] * 20
    axes = ["periodic", "periodic", "open"]
    images = [2, 2, 0]
    plan = dict(
        kind="fdm", precision="double", cell_size=step, grid={"cells": cells},
        grid_certificate={"grid_fingerprint": "grid"}, active_mask=mask,
        periodicity=dict(axes=axes, demag="truncated_images", image_counts=images),
        resolved_periodic_images=dict(resolved_image_counts=images),
        time_stage=dict(study_kind="relaxation"), enable_exchange=True, enable_demag=True,
        exchange_bc="neumann", boundary_correction="none", external_field=[0, 0, 2e6],
        material=dict(saturation_magnetisation=8e5, exchange_stiffness=13e-12, damping=0.01),
        gyromagnetic_ratio=2.211e5,
    )
    meta = dict(
        execution_plan=dict(backend_plan=plan), source_hash="a"*64, status="completed",
        completion=dict(status="completed", converged=True, reason="torque"),
    )
    pbc = dict(
        axes=[True, True, False], grid_fingerprint="grid", counts=cells, cell_m=step,
        periodic_images=plan["resolved_periodic_images"],
        executed_fft_kernel="tensor_fft_newell_periodic_xy_centered",
    )
    final = dict(
        layout=dict(active_mask=mask, grid_cells=cells, cell_size=step, grid_fingerprint="grid"),
        observable="m", unit="1", values=[[0, 0, 1]]*20,
    )
    (base / "metadata.json").write_text(json.dumps(meta))
    (base / "mesh/fdm_pbc_provenance.v1.json").write_text(json.dumps(dict(resolved=pbc)))
    (base / "m_final.json").write_text(json.dumps(final))
    return meta


class BlochAnalysisTests(unittest.TestCase):
    def test_overlap_follows_crossing_but_breaks_on_lost_branch(self):
        basis = np.eye(3, dtype=complex)
        ids, scores = track_branches(basis[:2], basis[[1, 0]] * 1j, ["a", "b"], 1)
        self.assertEqual(ids, ["b", "a"])
        np.testing.assert_allclose(scores, 1)
        ids, scores = track_branches(basis[:2], basis[[0, 2]], ["a", "b"], 2)
        self.assertEqual(ids[0], "a")
        self.assertNotIn(ids[1], ["a", "b"])
        self.assertEqual(scores[1], 0.)

    def test_band_manifest_and_physical_vector(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp) / "film.zarr"
            dest = Path(tmp) / "results"
            write_run(root)
            result = solve(root, dest, route="GXMYG", intervals=2, count=2)
            self.assertEqual(result, json.loads((dest / "manifest.json").read_text()))
            self.assertLess(result["max_residual"], 1e-7)
            samples = result["samples"]
            self.assertEqual(len(samples), 9)
            self.assertEqual([x["label"] for x in samples[::2]], ["Γ", "X", "M", "Y", "Γ"])
            self.assertEqual(len(set(x["sample_id"] for x in samples)), 9)
            self.assertEqual(samples[0]["modes"][0]["frequency_hz"], samples[-1]["modes"][0]["frequency_hz"])
            np.testing.assert_allclose(samples[4]["k_vector_rad_per_m"], [np.pi/25e-9, np.pi/20e-9, 0])
            for i, sample in enumerate(samples):
                for j, mode in enumerate(sample["modes"]):
                    self.assertGreater(mode["frequency_hz"], 0)
                    field = np.fromfile(dest / f"mode-{i}-{j}.bin", dtype="<c16").reshape(20, 3)
                    self.assertAlmostEqual(np.linalg.norm(field), 1)
                    np.testing.assert_allclose(field[:, 2], 0, atol=1e-14)
            with self.assertRaises((ValueError, FileExistsError)):
                solve(root, dest, route="G")

    def test_project_uses_matched_relaxation_instead_of_final_run(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp) / "results.zarr"
            store = Path(tmp) / "store" / "runs"
            run = "run-live-" + "a" * 64
            for i, stage in enumerate(("relaxation", "time_domain")):
                published = root / run / f"script-execution-{i:064x}-attempt-1"
                (published / "solver").mkdir(parents=True)
                location = store / run / "worker-attempts" / ("task-" + "b"*64) / f"attempt-{i:032x}"
                meta = write_run(location)
                trial = location / "epoch-1"
                (location / "artifacts").rename(trial)
                plan = meta["execution_plan"]["backend_plan"]
                plan["integrator"] = "rk23"
                plan["time_stage"]["study_kind"] = stage
                (trial / "metadata.json").write_text(json.dumps(meta))
                (published / "run.json").write_text(json.dumps({
                    "schema": "fullmag.accepted_project_output.v1",
                    "attempt_receipt_directory": str(trial),
                }))
                (published / "solver/m_final.json").write_bytes((trial / "m_final.json").read_bytes())
                if i == 0:
                    relax = published
            self.assertEqual(read_equilibrium(root, store)[1].sum(), 20)
            with self.assertRaises(ValueError):
                read_equilibrium(root, root)
            (relax / "solver/m_final.json").write_text("{}")
            with self.assertRaises(ValueError):
                read_equilibrium(root, store)

    def test_reject_stale_or_unsupported_equilibrium(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp) / "film.zarr"
            dest = Path(tmp) / "results"
            for change in ({"precision": "single"}, {"enable_dmi": True}, {"enable_demag": False},
                           {"external_field": [1e5, 1e5, 2e6]}, {"active_mask": [False]*20}):
                with self.subTest(change=change):
                    meta = write_run(root)
                    meta["execution_plan"]["backend_plan"].update(change)
                    (root / "artifacts/metadata.json").write_text(json.dumps(meta))
                    with self.assertRaises(ValueError):
                        solve(root, dest, route="G", count=1)
                    self.assertFalse((dest / "manifest.json").exists())
            for wrong in (dict(route="XYZ"), dict(count=True), dict(count=33), dict(intervals=0),
                          dict(intervals=16, count=32)):
                with self.assertRaises(ValueError):
                    solve(root, dest, **wrong)
