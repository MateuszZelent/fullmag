"""Synthetic contract tests for the PCSS CPU MPI comparison script."""
from __future__ import annotations

import csv
import json
import math
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent))
import pcss_cpu_mpi_compare as compare


def make_run(root: Path, lane: str, nodes: int, repeat: int, *, measure: bool = True) -> Path:
    path = root / lane / str(nodes) / str(repeat)
    path.mkdir(parents=True)
    # Both lanes cover the same physical box at different resolutions.
    grid = "4 2 2 3e-9 3e-9 3e-9" if lane == "fdm" else "2 1 1 6e-9 6e-9 6e-9"
    (path / "input.txt").write_text(
        f"fullmag.cpu_mpi.box.v1 {lane} {grid} "
        "2 1e-14 8e5 1e-11 0.1 2.211e5 1 0 0 0 0 1e4 1\n", encoding="ascii")
    # Different lane values intentionally make cross-lane comparisons invalid.
    angle = (nodes - 1) * 0.01 + (repeat - 1) * 0.001
    vector = ([math.cos(angle), math.sin(angle), 0.0] if lane == "fdm"
              else [-math.sin(angle), math.cos(angle), 0.0])
    count = 16 if lane == "fdm" else 12
    for rank in range(nodes):
        points = np.empty(len(range(rank, count, nodes)), dtype=compare.FIELD_DTYPE)
        points["id"] = list(reversed(range(rank, count, nodes)))
        points["m"] = vector
        points.tofile(path / f"field-{rank}.bin")
    with (path / "trajectory.csv").open("w", newline="", encoding="ascii") as f:
        writer = csv.writer(f)
        writer.writerow(compare.TRAJECTORY_COLUMNS)
        for step in (1, 2):
            writer.writerow([step * 1e-14, -step * 1e-20, -1e-19 + angle * 1e-20,
                             2e-20, 1 + angle, 1e-16, *vector])
    with (path / "resources.csv").open("w", newline="", encoding="ascii") as f:
        writer = csv.writer(f)
        writer.writerow(compare.RESOURCE_COLUMNS)
        for rank in reversed(range(nodes)):
            writer.writerow([rank, (12 + repeat + rank) / nodes, 100 + rank])
    if measure:
        (path / "measure.json").write_text(json.dumps(
            dict(wall_seconds=20 / nodes + repeat, job_id=f"{lane}-{nodes}-{repeat}",
                 hosts=[f"host-{i}" for i in range(nodes)], extra="preserved")), encoding="utf-8")
    return path


def make_tree(root: Path) -> None:
    for lane in ("fdm", "fem"):
        for nodes in (1, 2, 3):
            for repeat in (1, 2, 3):
                make_run(root, lane, nodes, repeat)


class CompareTests(unittest.TestCase):
    def test_complete_report_and_lane_references(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            make_tree(root)
            report = compare.analyze(root)
            json.dumps(report, allow_nan=False)
            self.assertEqual(report["physical_model"]["dimensions_m"], [12e-9, 6e-9, 6e-9])
            self.assertNotEqual(report["lanes"]["fdm"]["model"]["cells"], report["lanes"]["fem"]["model"]["cells"])
            for lane in ("fdm", "fem"):
                groups = report["lanes"][lane]["nodes"]
                baseline = groups["1"]["runs"][0]
                self.assertEqual(baseline["comparison"]["field_max_abs"], 0)
                self.assertEqual(baseline["comparison"]["field_rms"], 0)
                self.assertEqual(groups["1"]["median_loop_seconds"], 14)
                self.assertEqual(groups["2"]["median_loop_seconds"], 7.5)
                self.assertAlmostEqual(groups["2"]["loop_speedup"], 14 / 7.5)
                self.assertEqual(groups["3"]["peak_rss_kib_max_rank"], 102)
                self.assertEqual(groups["3"]["peak_rss_kib_sum_ranks_max"], 303)
                changed = groups["2"]["runs"][0]
                self.assertGreater(changed["comparison"]["field_rms"], 0)
                self.assertGreater(changed["comparison"]["trajectory_mean_max_abs"], 0)
                self.assertGreater(changed["comparison"]["trajectory_total_energy_max_abs_j"], 0)
                self.assertGreater(changed["comparison"]["trajectory_zeeman_energy_max_abs_j"], 0)
                self.assertGreater(changed["comparison"]["trajectory_torque_max_abs_a_m"], 0)
                self.assertAlmostEqual(changed["comparison"]["field_rms_vector"],
                                       math.sqrt(3) * changed["comparison"]["field_rms"])
                self.assertEqual(changed["measure"]["extra"], "preserved")
                self.assertEqual(len(changed["trajectory"]), 2)
                self.assertIn("field-1.bin", changed["file_sha256"])
                self.assertEqual(len(changed["resources"]), 2)
            self.assertNotEqual(report["lanes"]["fdm"]["nodes"]["1"]["runs"][0]["final_mean"],
                                report["lanes"]["fem"]["nodes"]["1"]["runs"][0]["final_mean"])

    def test_missing_optional_measure_and_zero_reference_energy(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            make_tree(root)
            (root / "fdm/2/1/measure.json").unlink()
            report = compare.analyze(root)
            group = report["lanes"]["fdm"]["nodes"]["2"]
            self.assertIsNone(group["median_wall_seconds"])
            self.assertEqual(group["wall_measurements"], 2)
            self.assertIsNone(group["wall_speedup"])
            ref = compare.load_run(root / "fdm/1/1", "fdm", 1)
            ref.trajectory[:, 1:4] = 0
            same = compare.compare_run(ref, ref)
            self.assertEqual(same["trajectory_total_energy_relative"], 0)
            changed = compare.load_run(root / "fdm/2/1", "fdm", 2)
            self.assertIsNone(compare.compare_run(changed, ref)["trajectory_total_energy_relative"])

    def test_rejects_bad_fields_resources_times_and_measure(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            p = make_run(root, "fdm", 2, 1)
            field = p / "field-1.bin"
            original = field.read_bytes()
            field.write_bytes(original[:-1])
            with self.assertRaisesRegex(ValueError, "truncated"):
                compare.load_run(p, "fdm", 2)
            points = np.frombuffer(original, dtype=compare.FIELD_DTYPE).copy()
            points["id"][0] = 0
            points.tofile(field)
            with self.assertRaisesRegex(ValueError, "duplicate"):
                compare.load_run(p, "fdm", 2)
            field.write_bytes(original)
            resources = p / "resources.csv"
            saved = resources.read_text()
            resources.write_text("rank,solve_seconds,peak_rss_kib\n0,1,20\n0,1,20\n")
            with self.assertRaisesRegex(ValueError, "resources"):
                compare.load_run(p, "fdm", 2)
            resources.write_text(saved)
            trajectory = p / "trajectory.csv"
            saved = trajectory.read_text()
            trajectory.write_text(saved.replace("1e-14", "9e-14", 1))
            with self.assertRaisesRegex(ValueError, "time"):
                compare.load_run(p, "fdm", 2)
            trajectory.write_text(saved)
            (p / "measure.json").write_text('{"wall_seconds": 1, "job_id": "j", "hosts": ["a", "a"]}')
            with self.assertRaisesRegex(ValueError, "measure"):
                compare.load_run(p, "fdm", 2)

    def test_rejects_different_model_and_incomplete_tree(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            make_tree(root)
            path = root / "fem/3/3/input.txt"
            path.write_text(path.read_text().replace("8e5", "7e5"))
            with self.assertRaisesRegex(ValueError, "model"):
                compare.analyze(root)
            path.unlink()
            with self.assertRaisesRegex(ValueError, "input.txt"):
                compare.analyze(root)

    def test_physical_geometry_and_parameters_must_match_across_lanes(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            make_tree(root)
            path = root / "fem/1/1/input.txt"
            original = path.read_text()
            path.write_text(original.replace("6e-9", "7e-9", 1))
            with self.assertRaisesRegex(ValueError, "physical model"):
                compare.analyze(root)
            path.write_text(original.replace("8e5", "7e5"))
            with self.assertRaisesRegex(ValueError, "physical model"):
                compare.analyze(root)

    def test_discretization_must_remain_identical_within_lane(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            make_tree(root)
            path = root / "fdm/3/3/input.txt"
            path.write_text(path.read_text().replace("4 2 2 3e-9 3e-9 3e-9",
                                                     "2 4 2 6e-9 1.5e-9 3e-9"))
            with self.assertRaisesRegex(ValueError, "model differs from lane"):
                compare.analyze(root)

    def test_energy_cancellation_and_zero_component_reference(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            make_tree(root)
            ref = compare.load_run(root / "fdm/1/1", "fdm", 1)
            changed = compare.load_run(root / "fdm/2/1", "fdm", 2)
            ref.trajectory[:, 1:4] = [1.0, -1.0, 0.0]
            changed.trajectory[:, 1:4] = [2.0, -2.0, 0.0]
            changed.trajectory[:, 4] = ref.trajectory[:, 4] + 2.0
            metrics = compare.compare_run(changed, ref)
            self.assertEqual(metrics["trajectory_total_energy_max_abs_j"], 0)
            self.assertEqual(metrics["trajectory_exchange_energy_max_abs_j"], 1)
            self.assertEqual(metrics["trajectory_zeeman_energy_max_abs_j"], 1)
            self.assertEqual(metrics["trajectory_demag_energy_relative"], 0)
            self.assertEqual(metrics["trajectory_torque_max_abs_a_m"], 2)

    def test_cli_writes_json_and_reports_errors(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            make_tree(root)
            output = root / "report.json"
            command = [sys.executable, str(Path(compare.__file__)), "--root", str(root), "--output", str(output)]
            result = subprocess.run(command, capture_output=True, text=True, check=False)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertIn("FDM", result.stdout)
            self.assertIn("FEM", result.stdout)
            self.assertEqual(json.loads(output.read_text())["schema"], "fullmag.pcss_cpu_mpi.compare.v1")
            (root / "fdm/1/1/field-0.bin").unlink()
            result = subprocess.run(command, capture_output=True, text=True, check=False)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("comparison failed", result.stderr)


if __name__ == "__main__":
    unittest.main()
