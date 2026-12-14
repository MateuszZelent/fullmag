"""Worker-side contracts for bound, zero-step magnetic field measurements."""
from __future__ import annotations

import hashlib
import json
import os
import runpy
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import Mock, patch

from fullmagvalid_harness import execute_captured_study
from test_fullmagvalid_harness import native_records, write_records

REQUEST = {"quantity": "H_demag"}
SAMPLE = {
    **REQUEST, "average": [-12.0, 4.0, 6.0], "unit": "A/m",
    "magnetic_volume_m3": 8e-27, "step": 0, "time_s": 0.0,
}


class StaticProbeHarnessTests(unittest.TestCase):
    def setUp(self):
        # The solver-worker image runs these tests without an installed DSL.
        # The parser and SI conversion are covered by the fullmag-py contracts.
        self.fields = {"H_demag": (-12., 4., 6.), "B_demag": (-1.5e-5, 5e-6, 7.5e-6)}
        self.parser = Mock(return_value=self.fields)
        self.stages = []
        self.rows = []
        self.ids = ["native-y", "native-x"]
        for axis in ("y", "x"):
            direction = tuple(float(i == axis) for i in "xyz")
            m0 = SimpleNamespace(value=direction)
            problem = SimpleNamespace(
                magnets=[SimpleNamespace(name="cube", m0=m0)],
                runtime_metadata={"static_field_probe": REQUEST},
            )
            self.stages.append(SimpleNamespace(
                stage_id=f"probe_{axis}", problem=problem, default_until_seconds=0.0,
                magnetization_assignments=() if axis == "y" else (
                    SimpleNamespace(object_id="cube", region_id=None, initializer=m0),
                ),
            ))
            self.rows.append([dict(step=0, time=0., dt=0., mx=direction[0], my=direction[1], mz=0.)])
        self.hook = Mock(return_value={"observables": {}})

    def execute(self, *, change=None, binary=False, receipt=True, workspace=False):
        fixture = self

        def write(root, problem):
            idx = int(root.name.removeprefix("stage_"))
            meta, proof = native_records(root, run_id=fixture.ids[idx], gpu=None)
            meta["problem_meta"]["runtime_metadata"].update(problem.runtime_metadata)
            if "static_field_probe" in problem.runtime_metadata:
                origin = problem.runtime_metadata.get("stage_start_time_s", 0.0)
                meta.update(static_field_probe=dict(SAMPLE, time_s=origin), accepted_solver_steps=0, scalar_rows=1)
            if change is not None:
                change(meta)
            if binary:
                dest = root / "artifacts"
                dest.mkdir(parents=True)
                write_records(dest, meta, None)
                content = (dest / "metadata.json").read_bytes()
                (root / ".fullmag-run-artifacts.v1.json").write_text(json.dumps({
                    "schema": "fullmag.run_artifact_attestation.v1",
                    "status": "completed", "exit_code": 0, "run_id": fixture.ids[idx],
                    "metadata_relative_path": "artifacts/metadata.json",
                    "metadata_sha256": hashlib.sha256(content).hexdigest(),
                }))
                row, = fixture.rows[idx]
                (dest / "scalars.csv").write_text(
                    "step,time,solver_dt,mx,my,mz\n"
                    + "{step},{time:.15e},{dt},{mx},{my},{mz}\n".format(**row)
                )
            else:
                write_records(root, meta, proof if receipt else None)
            return fixture.rows[idx]

        def run_bin(cmd, **kwargs):
            payload = runpy.run_path(cmd[1])
            root = Path(cmd[cmd.index("--output-dir") + 1])
            expected = self.stages[int(root.name.removeprefix("stage_"))].default_until_seconds
            self.assertEqual(payload["DEFAULT_UNTIL"], expected)
            write(root, payload["problem"])
            return subprocess.CompletedProcess(cmd, 0, json.dumps({"workspace_dir": str(root)}), "")

        class Simulation:
            def __init__(self, problem):
                self.problem = problem

            def run(self, *, output_dir, until):
                fixture.assertEqual(until, 0.0)
                rows = write(Path(output_dir), self.problem)
                return SimpleNamespace(status="completed", output_dir=output_dir, steps=rows)

        module = SimpleNamespace(parse_static_field_averages=self.parser)
        with (tempfile.TemporaryDirectory() as tmp,
              patch.dict(os.environ, {}, clear=True),
              patch.dict(sys.modules, {"fullmag.runtime.static_field_probe": module}),
              patch("fullmagvalid_harness._resolve_fullmag_bin", return_value="fullmag-bin" if binary else None),
              patch("subprocess.run", side_effect=run_bin)):
            path = execute_captured_study(
                fm_module=SimpleNamespace(Simulation=Simulation, Problem=SimpleNamespace),
                captured_stages=[] if workspace else self.stages,
                workspace_problem=self.stages[0].problem if workspace else None,
                out_dir=tmp, spec={},
                script_globals={"compute_observables": self.hook, "DEFAULT_UNTIL": self.stages[0].default_until_seconds},
            )
            return json.loads(path.read_text()), json.loads((path.parent / "series.json").read_text())

    def test_pycore_and_binary_use_the_same_bound_sample_and_distinct_resets(self):
        for binary in (False, True):
            with self.subTest(binary=binary):
                self.parser.reset_mock()
                execution, series = self.execute(binary=binary)
                self.assertEqual(execution["fidelity_status"], "verified")
                self.assertEqual(len(execution["fidelity_checks"]), 2)
                self.assertEqual(series["x"], [0.0])
                self.assertEqual([p["stage_id"] for p in execution["stages_provenance"]], ["probe_y", "probe_x"])
                self.assertEqual(self.parser.call_count, 2)
                self.parser.assert_called_with(SAMPLE, "H_demag", expected_time_s=0.0)
                records = self.hook.call_args.args[0]
                self.assertEqual([r["field_averages"] for r in records], [self.fields] * 2)
                self.assertEqual([b["run_id"] for b in series["stage_boundaries"]], self.ids)
                for boundary in series["stage_boundaries"]:
                    self.assertEqual(boundary["static_field_probe"], SAMPLE)
                    self.assertEqual(boundary["start"], boundary["end"])

    def _add_second_magnet(self):
        for stage in self.stages:
            stage.problem.magnets.append(SimpleNamespace(
                object_id="strip-id", name="strip", m0=stage.problem.magnets[0].m0,
            ))
        return SimpleNamespace(object_id="strip-id", region_id=None, initializer=self.stages[1].problem.magnets[1].m0)

    def test_full_probe_reset_covers_each_magnet_by_id_or_name(self):
        strip = self._add_second_magnet()
        self.stages[1].magnetization_assignments += (strip,)
        self.execute()
        records = self.hook.call_args.args[0]
        self.assertTrue(records[1]["explicit_m_reset"])
        self.assertEqual(records[1]["field_averages"], self.fields)

    def test_partial_or_regional_probe_reset_cannot_discard_the_previous_state(self):
        strip = self._add_second_magnet()
        strip.region_id = "edge"
        cube, = self.stages[1].magnetization_assignments
        for assignments in ((cube,), (cube, strip)):
            self.stages[1].magnetization_assignments = assignments
            with (self.subTest(assignments=assignments),
                  self.assertRaisesRegex(RuntimeError, "partial probe magnetization reset")):
                self.execute()
        self.hook.assert_not_called()

    def test_rejects_missing_or_inconsistent_native_evidence_before_postprocessing(self):
        for change in (
            lambda m: m.pop("static_field_probe"),
            lambda m: m.pop("accepted_solver_steps"),
            lambda m: m.update(accepted_solver_steps=1),
            lambda m: m.update(accepted_solver_steps=False),
            lambda m: m.update(scalar_rows=2),
            lambda m: m["problem_meta"]["runtime_metadata"].pop("static_field_probe"),
            lambda m: m["problem_meta"]["runtime_metadata"].update(static_field_probe={"quantity": "H_eff"}),
            lambda m: m["problem_meta"]["runtime_metadata"].update(stage_start_time_s=1e-17),
        ):
            with self.subTest(change=change), self.assertRaises(RuntimeError):
                self.execute(change=change)
        with self.assertRaises(RuntimeError):
            self.execute(receipt=False)
        self.ids[1] = self.ids[0]
        with self.assertRaises(RuntimeError):
            self.execute()
        self.hook.assert_not_called()

    def test_rejects_dynamic_samples_or_wrong_input_magnetization(self):
        original, = self.rows[1]
        for rows in ([original, original], [dict(original, step=1)], [dict(original, time=1e-17)],
                     [dict(original, dt=1e-17)], [dict(original, mx=0., my=1.)]):
            self.rows[1] = rows
            with self.subTest(rows=rows), self.assertRaises(RuntimeError):
                self.execute()
        self.hook.assert_not_called()

    def test_binary_probe_preserves_the_absolute_time_after_a_run(self):
        origin = 1.0000000000000002e-12
        self.assertNotEqual(float(f"{origin:.15e}"), origin)
        self.stages[0].default_until_seconds = origin
        self.stages[0].problem.runtime_metadata.clear()
        self.rows[0][0].update(step=1, time=origin, dt=origin)
        self.stages[1].problem.runtime_metadata["stage_start_time_s"] = origin
        self.rows[1][0].update(time=origin)
        _, series = self.execute(binary=True)
        self.assertEqual(series["stage_boundaries"][1]["start"]["time"], origin)
        self.parser.assert_called_once_with(dict(SAMPLE, time_s=origin), "H_demag", expected_time_s=origin)

        # A change in the last printed CSV place is outside the writer's projection.
        for change in ({"step": 0.1}, {"time": 0.0}, {"time": 1.000000000000001e-12},
                       {"time": 2 * origin}):
            self.rows[1][0].update({"step": 0, "time": origin, **change})
            with self.subTest(change=change), self.assertRaises(RuntimeError):
                self.execute(binary=True)

    def test_workspace_probe_requires_explicit_zero_and_time_evolution(self):
        stage = self.stages[0]
        execution, series = self.execute(binary=True, workspace=True)
        self.assertEqual(series["x"], [0.0])
        self.assertEqual([s["stage_id"] for s in execution["stages_provenance"]], ["stage_1"])
        for horizon in (None, False, 1e-17):
            stage.default_until_seconds = horizon
            with self.subTest(horizon=horizon), self.assertRaisesRegex(RuntimeError, "explicit zero"):
                self.execute(workspace=True)
        stage.default_until_seconds = 0.0
        stage.problem.study = SimpleNamespace(kind="Relaxation")
        with self.assertRaisesRegex(RuntimeError, "TimeEvolution"):
            self.execute(workspace=True)

    def test_rejects_a_probe_with_nonzero_execution_horizon(self):
        self.stages[0].default_until_seconds = 1e-17
        with self.assertRaises(RuntimeError):
            self.execute()
        self.hook.assert_not_called()

    def test_invalid_field_record_never_reaches_the_hook(self):
        self.parser.side_effect = ValueError("invalid static field measurement")
        with self.assertRaisesRegex(RuntimeError, "invalid static field measurement"):
            self.execute()
        self.hook.assert_not_called()
