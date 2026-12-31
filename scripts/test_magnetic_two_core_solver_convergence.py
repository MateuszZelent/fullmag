"""Lightweight tests for the two-core solver series and its physical comparisons."""
import ast
import hashlib
import json
from pathlib import Path
import sys
import tempfile
from types import SimpleNamespace
import unittest

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent / "analysis"))
import prepare_magnetic_two_core_convergence as prep
import measure_magnetic_two_core_convergence as measure


def execution(device="cpu", dt=0.025e-12):
    lane = {"backend": "fdm", "device": device, "precision": "double", "mode": "strict"}
    return {"execution_engine": "cpu_reference", "execution_resolution": {"authored_request": lane, "resolved_execution": lane,
                                      "fallback_occurred": False},
            "resolved_integrator": "rk4", "timestep_policy": {
                "resolved": {"kind": "fixed", "integrator": "rk4", "timestep_s": dt}}}


def track(tid, index, x, segment="s"):
    return SimpleNamespace(track_id=tid, segment_id=segment, detection_id=f"d-{tid}-{index}",
                           unwrapped_m=(x, 0.0), time_s=index * prep.SAMPLE_S, q_local=-1.0, quality="ok")


def result():
    frames = [SimpleNamespace(time_kind="physical_s", time_s=i * prep.SAMPLE_S, q_total=-2.0)
              for i in range(3)]
    tracks = [track(side, i, x + i * 0.1e-9)
              for i in range(3) for side, x in zip(("a", "b"), measure.SEED_X_M)]
    return SimpleNamespace(frame_summaries=frames, tracks=tracks)


class TwoCoreSolverSeriesTests(unittest.TestCase):
    def test_prepared_sources_and_independent_refinement(self):
        self.assertEqual(prep.TEMPLATE, prep.ROOT / "examples/magnetic_textures/two_cores_cpu_live.py")
        with tempfile.TemporaryDirectory() as tmp:
            directory = Path(tmp) / "series"
            manifest = prep.prepare(directory, results_dir=Path("/opt/fullmag/script-output/qualification"))
            self.assertEqual(len(manifest["cases"]), 4)
            self.assertEqual(json.loads((directory / "series.json").read_text()), manifest)
            for case, (h, dt) in prep.CASES.items():
                source = (directory / f"{case}.py").read_text()
                ast.parse(source)
                self.assertEqual(hashlib.sha256(source.encode()).hexdigest(), manifest["cases"][case]["sha256"])
                self.assertIn('study.device("cpu", precision="double")', source)
                self.assertIn('study.mode("strict")', source)
                self.assertIn('storage="tracks"', source)
                self.assertIn('fm.FieldAutosave("m", every=SAMPLE_PERIOD_S)', source)
                self.assertNotIn("wait_for_solve", source)
                self.assertNotIn("interactive(", source)
                self.assertIn(f"fix_dt={dt!r}", source)
                self.assertIn(f"CELL_M = ({h!r}, {h!r}, 2.0e-9)", source)
                self.assertTrue(manifest["cases"][case]["exchange_rk4"]["exchange_bound_passed"])
            with self.assertRaises(FileExistsError):
                prep.prepare(directory)
        self.assertEqual([prep.CASES[k][0] for k in ("h4_dt025", "h2_dt025", "h1_dt025")],
                         [4e-9, 2e-9, 1e-9])
        self.assertEqual(prep.CASES["h2_dt025"][0], prep.CASES["h2_dt050"][0])
        self.assertFalse(prep.exchange_rk4_bound(1e-9, 0.1e-12)["exchange_bound_passed"])

    def test_clock_and_execution_reject_unsupported_data(self):
        measure.validate_execution(execution(), 0.025e-12)
        with self.assertRaises(ValueError):
            measure.validate_execution(execution("gpu"), 0.025e-12)
        with self.assertRaises(ValueError):
            measure.validate_execution(execution(), 0.05e-12)
        data = execution()
        data["execution_resolution"]["fallback_occurred"] = True
        with self.assertRaises(ValueError):
            measure.validate_execution(data, 0.025e-12)
        self.assertEqual(measure.time_index(4e-12 + 1e-23), 2)
        with self.assertRaises(ValueError):
            measure.time_index(3e-12)

    def test_track_identity_and_missing_samples(self):
        data = result()
        rows = measure.bind_tracks(data, {0, 1, 2})
        self.assertEqual(set(rows[1]["cores"]), {"left", "right"})
        data.tracks[-1].segment_id = "new"
        with self.assertRaisesRegex(ValueError, "segment"):
            measure.bind_tracks(data, {0, 1, 2})
        data = result()
        data.tracks.pop()
        with self.assertRaisesRegex(ValueError, "Incomplete"):
            measure.bind_tracks(data, {0, 1, 2})
        with self.assertRaises(ValueError):
            measure.bind_tracks(result(), {0, 1, 2, 3})

    def test_mask_runs_and_physical_overlap(self):
        layout = {"grid_cells": [4, 2, 1], "magnetic_object_id": prep.OBJECT,
                  "region_legend": [{"object_id": prep.OBJECT, "region_id": r, "numeric_id": i + 1}
                                    for i, r in enumerate(measure.REGIONS)],
                  "region_mask_runs": [[0, 2, 1], [6, 2, 2]]}
        masks = measure.region_masks(layout, 4, 2)
        self.assertEqual(int(masks[measure.REGIONS[0]].sum()), 2)
        bad = {**layout, "region_mask_runs": [[0, 2, 1], [1, 2, 2]]}
        with self.assertRaisesRegex(ValueError, "Overlapping"):
            measure.region_masks(bad, 4, 2)
        coarse = {"h_m": 2.0, "masks": {r: np.array([[True, False]]) for r in measure.REGIONS}}
        fine = {"h_m": 1.0, "masks": {r: np.array([[True, True, False, False]] * 2)
                                      for r in measure.REGIONS}}
        overlap = measure.mask_overlap(coarse, fine)
        self.assertEqual(overlap[measure.REGIONS[0]]["intersection_over_union"], 1.0)
        self.assertEqual(overlap[measure.REGIONS[0]]["symmetric_difference_m2"], 0.0)

    def test_compare_only_common_times_and_bind_terminal_receipt(self):
        rows = measure.bind_tracks(result(), {0, 1, 2})
        masks = {r: np.ones((1, 1), dtype=bool) for r in measure.REGIONS}
        a = {"rows": rows, "masks": masks, "h_m": 1.0}
        b = {**a, "rows": {k: v for k, v in rows.items() if k != 1}}
        with self.assertRaisesRegex(ValueError, "clocks"):
            measure.compare(a, b)
        compared = measure.compare(a, b, allow_sparse=True)
        self.assertEqual(compared["position_max_m"], 0.0)
        self.assertEqual(len(compared["sample_times_s"]), 2)
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "case.json"
            receipt = {"schema": "fullmag.docker-dev-run-script.v1", "run_id": "run-live-a",
                       "source_sha256": "abc", "status": "completed", "outcome": "completed",
                       "state": "terminal", "exit_code": 0, "request_id": "r", "session_id": "s",
                       "attempt": "a"}
            path.write_text(json.dumps(receipt))
            measure.verify_activation(path, "run-live-a", "abc")
            with self.assertRaises(ValueError):
                measure.verify_activation(path, "run-live-b", "abc")


if __name__ == "__main__":
    unittest.main()
