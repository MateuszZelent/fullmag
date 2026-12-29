"""Contract checks for the live versus independent replay qualification."""

import copy
import json
from pathlib import Path
import tempfile
import unittest

from scripts.analysis.verify_magnetic_texture_session import compare_samples, completed_stage


def sample(track_id, x, time_s):
    return {"track_id": track_id, "wrapped_m": [x, 0], "unwrapped_m": [x, 0],
            "source_time_s": time_s, "q_local": -0.98}


class SessionQualificationTests(unittest.TestCase):
    def setUp(self):
        self.live = [
            {"source_step": i * 4, "segment_break": False, "source_time_s": i * 4e-13,
             "track_samples": [sample("a", -1e-8 + i * 1e-10, i * 4e-13),
                               sample("b", 1e-8 - i * 1e-10, i * 4e-13)]}
            for i in range(3)
        ]
        self.file = [dict(copy.deepcopy(s), track_id=f"file-{s['track_id']}")
                     for frame in reversed(self.live) for s in reversed(frame["track_samples"])]

    def compare(self):
        return compare_samples(self.live, self.file, 2, 1e-12, 1e-5)

    def test_identity_matching_is_stable_across_order_and_source_ids(self):
        result = self.compare()
        self.assertEqual(result["paired_track_ids"], {"a": "file-a", "b": "file-b"})
        self.assertEqual(result["max_position_error_m"], 0.0)

    def test_gap_duplicate_time_track_swap_and_charge_are_failures(self):
        for label in ("gap", "duplicate", "time", "swap", "q", "nan", "unwrapped"):
            with self.subTest(label=label), self.assertRaises(ValueError):
                self.setUp()
                if label == "gap":
                    self.live[1]["segment_break"] = True
                elif label == "duplicate":
                    self.file[0]["track_id"] = self.file[1]["track_id"]
                elif label == "time":
                    self.file[0]["source_time_s"] += 1e-14
                elif label == "swap":
                    self.file[0]["track_id"], self.file[1]["track_id"] = (
                        self.file[1]["track_id"], self.file[0]["track_id"])
                elif label == "q":
                    self.file[0]["q_local"] += 1e-4
                elif label == "nan":
                    self.file[0]["wrapped_m"][0] = float("nan")
                else:
                    self.file[0]["unwrapped_m"][1] = 4e-7
                self.compare()

    def test_selects_only_unique_completed_stage_of_solver_run(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            def write(run, attempt, stage, complete):
                store = root / run / attempt / "main.zarr"
                manifest = store / "stages" / "stage" / "manifest.json"
                manifest.parent.mkdir(parents=True)
                manifest.write_text(json.dumps({"stage_id": stage, "complete": complete}))
                return store.relative_to(root)
            write("run-a", "other", "settle", True)
            write("run-a", "failed", "drive", False)
            write("run-b", "good", "drive", True)
            expected = write("run-a", "good", "drive", True)
            self.assertEqual(completed_stage(root, "run-a", "drive"), expected)
            write("run-a", "retry", "drive", True)
            for run in ("run-a", "../run-b", None, "missing"):
                with self.assertRaises(ValueError):
                    completed_stage(root, run, "drive")
