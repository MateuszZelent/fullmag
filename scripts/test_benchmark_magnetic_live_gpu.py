"""Offline checks for the bounded GPU lattice workload and timing report."""
from pathlib import Path
import sys
import json
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts/analysis"))
import benchmark_magnetic_live_performance as bench

SOURCE = ROOT / "examples/magnetic_textures/magnetic_live_512_gpu.py"


class FakeGPU:
    def __init__(self, source, variant, cores=100, resolved="gpu"):
        self.source, self.variant, self.cores, self.resolved = source, variant, cores, resolved
        self.polls = 0
        self.started = False
        self.deleted = False

    def identity(self):
        return {"session_id": "test", "session_epoch": 9, "request_scope_epoch": "scope"}

    def bind(self, session):
        pass

    def request(self, path, method="GET", body=None):
        if path == "/sessions/current/model/script":
            return {"source": self.source.decode(), "source_sha256": bench.digest(self.source)}, 10
        if path == bench.STATUS:
            if self.started:
                self.polls += 1
            return {"is_busy": self.started and self.polls < 7, "can_accept_commands": True,
                    "run_id": "run" if self.started else None,
                    "step_index": min(max(self.polls - 1, 0) * 20, 120)}, 10
        if path == "/sessions/current/simulation/runs/run":
            return {"run_id": "run", "session_id": "test", "status": "completed", "total_steps": 1,
                    "resolved_backend": "fdm",
                    "resolved_device": self.resolved, "resolved_precision": "double",
                    "resolved_mode": "strict"}, 10
        if path == bench.LIVE:
            monitors = []
            if self.started and self.variant != "off":
                monitors = [{"monitor_id": "magnetic-live-512-textures",
                             "stage_id": "propagate", "object_id": "film",
                             "latest_sequence": min(self.polls - 1, 6), "warnings": []}]
            return {"session_id": "test", "session_epoch": 9, "subscriptions": [], "monitors": monitors}, 10
        if path == bench.LIVE + "/subscriptions" and method == "POST":
            return {"subscription_id": "sub", "monitor_id": body["monitor_id"],
                    "session_id": "test", "session_epoch": 9}, 10
        if path == bench.COMMAND and method == "POST":
            self.started = True
            return {"accepted": True}, 10
        if method == "DELETE":
            self.deleted = True
            return {}, 10
        if "/frames/" in path:
            seq = int(path.rsplit("f", 1)[1])
            return {"session_id": "test", "session_epoch": 9, "monitor_id": "magnetic-live-512-textures",
                    "sequence": seq, "time_kind": "physical_time", "source_time_s": seq * 40e-15,
                    "source_step": seq * 20, "support": {"object_id": "film"},
                    "provenance": {"resolved_execution": {"backend": "fdm", "device": self.resolved,
                        "precision": "double", "mode": "strict", "lossy_fallback_used": False}},
                    "detections": [{}] * self.cores, "handoff_unix_ms": 100000 + seq * 100,
                    "published_at_unix_ms": 100040 + seq * 100}, 100
        if path == "/sessions/current/diagnostics/performance":
            return {"run_id": "run", "first_step_index": 0, "step_index": 120,
                    "elapsed_monotonic_ns": 1_000_000_000}, 10
        raise AssertionError((method, path))


def measure(variant, **kwargs):
    source = bench.render(SOURCE.read_bytes(), variant, "/opt/fullmag/script-output/bench", 120, 20).encode()
    api = FakeGPU(source, variant, **kwargs)
    clock = [0.0]
    def sleep(seconds):
        clock[0] += seconds
    result = bench.measure(api, source, variant, 10, .1, False, lambda: clock[0], sleep,
                           expected_steps=120, sample_steps=20, script_path=Path(__file__))
    return result, api


class GPUWorkloadTests(unittest.TestCase):
    def test_schedule_and_payload_bound(self):
        raw = SOURCE.read_bytes()
        self.assertEqual(bench.require_held_model(raw), "gpu")
        contract = bench.check_workload_schedule(raw, 120, 20)
        self.assertEqual(contract["grid_shape"], [512, 512, 1])
        self.assertEqual(contract["expected_frames"], 7)
        self.assertEqual(contract["raw_spool_bytes"], 44_040_192)
        self.assertLess(contract["raw_spool_and_saved_m_bytes"], 100_000_000)
        self.assertEqual(bench.check_workload_schedule(raw, 1200, 200)["expected_frames"], 7)
        with self.assertRaises(ValueError):
            bench.check_workload_schedule(raw, 160, 20)
        with self.assertRaises(ValueError):
            bench.render(raw.replace(b'study.device("gpu"', b'study.device("auto"'),
                         "tracks", "/opt/fullmag/script-output/bench", 120, 20)

    def test_three_variants_and_latency(self):
        for variant in bench.VARIANTS:
            with self.subTest(variant=variant):
                result, api = measure(variant)
                self.assertEqual(result["status"], "complete")
                self.assertEqual(result["resolved_execution"]["resolved_device"], "gpu")
                self.assertEqual(api.deleted, variant != "off")
                if variant != "off":
                    self.assertEqual(len(result["frames"]), 7)
                    self.assertEqual(result["handoff_to_publication_latency"]["p95_ms"], 40)
                    self.assertAlmostEqual(result["observed_source_rate"]["physical_ps_per_wall_s"], .4)
                else:
                    self.assertIsNone(result["observed_source_rate"])

    def test_short_gpu_solve_can_finish_between_polls(self):
        class FastGPU(FakeGPU):
            def request(self, path, method="GET", body=None):
                value, size = super().request(path, method, body)
                if path == bench.STATUS and self.started:
                    value.update(is_busy=False, step_index=None)
                if path == bench.LIVE and self.started and self.variant != "off":
                    value["monitors"][0]["latest_sequence"] = 6
                return value, size
        source = bench.render(SOURCE.read_bytes(), "off", "/opt/fullmag/script-output/bench", 120, 20).encode()
        api = FastGPU(source, "off")
        result = bench.measure(api, source, "off", 10, .1, False, lambda: 1.0, lambda _: None,
                               expected_steps=120, sample_steps=20, script_path=Path(__file__))
        self.assertEqual(result["observed_max_step"], 120)
        self.assertEqual(result["status"], "complete")

    def test_reject_cpu_fallback_and_report_incomplete_counts(self):
        with self.assertRaises(ValueError):
            measure("off", resolved="cpu")
        result, _ = measure("tracks", cores=99)
        self.assertEqual(result["status"], "partial")
        self.assertEqual(len(result["core_count_mismatches"]), 7)

    def test_held_gpu_script_matches_the_accepted_run_and_its_saved_project(self):
        with tempfile.TemporaryDirectory() as tmp:
            directory = Path(tmp)
            run_id, script, project = "run-live-abc", "a" * 64, "b" * 64
            receipt = directory / run_id / "run_intent.json"
            receipt.parent.mkdir()
            attempt = directory / "result.zarr" / run_id / "propagate-attempt-1"
            attempt.mkdir(parents=True)
            owner = {"session_id": "tab", "request_scope_epoch": "api:5"}
            workspace = {"api_instance_id": "api", "session_id": "tab", "session_epoch": 5,
                         "startup_source_sha256": script,
                         "command": {"kind": "startup_script", "source_sha256": script}}
            spec = {"run_id": run_id, "snapshot": {"definition_sha256": project},
                    "parameters": {"live_workspace": workspace}}
            intent = {"schema_version": "run_intent.v1", "run_id": run_id, "specification": spec,
                      "definition_object_ref": project}
            saved = {"schema": "fullmag.run_manifest.v1", "source": {"kind": "project", "sha256": project},
                     "run_id": run_id + "-1", "status": "completed", "resolved": {
                         "backend": "fdm", "device": "gpu", "precision": "double", "mode": "strict"}}
            def check():
                receipt.write_text(json.dumps(intent))
                (attempt / "fullmag-run.json").write_text(json.dumps(saved))
                return bench.check_accepted_source(directory, attempt, run_id, owner, script)
            self.assertEqual(check()["definition_sha256"], project)
            for record, key, wrong in (
                (workspace, "session_id", "other"), (workspace, "session_epoch", 6),
                (workspace, "api_instance_id", "old"), (workspace, "startup_source_sha256", "0" * 64),
                (workspace["command"], "source_sha256", "0" * 64), (workspace["command"], "kind", "compute"),
                (spec, "run_id", "different"), (intent, "run_id", "different"),
                (saved, "run_id", run_id + "-2"), (saved["source"], "sha256", "c" * 64),
                (saved["resolved"], "device", "cpu"), (saved, "status", "running"),
            ):
                old, record[key] = record[key], wrong
                with self.subTest(key=key), self.assertRaises(ValueError):
                    check()
                record[key] = old

    def test_saved_grid_and_frame_count_are_checked_without_reading_payload(self):
        workload = bench.check_workload_schedule(SOURCE.read_bytes(), 120, 20)
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            stage = root / "main.zarr/stages/stage_0000_propagate"
            field = stage / "fields/m"
            field.mkdir(parents=True)
            manifest = {"complete": True, "provenance": {"layout": {"backend": "fdm", "grid_cells": [512, 512, 1]}}}
            (stage / "manifest.json").write_text(json.dumps(manifest))
            array = {"shape": [7, 786432], "dtype": "<f8"}
            (field / ".zarray").write_text(json.dumps(array))
            self.assertEqual(bench.verify_saved_workload(root, workload)["magnetization_shape"], array["shape"])
            fingerprint = bench.digest(SOURCE.read_bytes())
            counters = {"accepted_step_index": 120, "accounting_valid": True}
            provenance = manifest["provenance"]
            provenance.update(source_hash=fingerprint, execution_engine="fdm_cuda",
                              fdm_gpu_step_transaction_telemetry=counters)
            (stage / "manifest.json").write_text(json.dumps(manifest))
            recorded = bench.verify_saved_workload(root, workload, source_sha256=fingerprint)
            self.assertEqual(recorded["accepted_steps"], 120)
            with self.assertRaisesRegex(ValueError, "GPU script"):
                bench.verify_saved_workload(root, workload, source_sha256="0" * 64)
            # A missing hash alone must not weaken the standalone verification.
            provenance["source_hash"] = None
            (stage / "manifest.json").write_text(json.dumps(manifest))
            with self.assertRaisesRegex(ValueError, "GPU script"):
                bench.verify_saved_workload(root, workload, source_sha256=fingerprint)
            provenance["source_hash"] = fingerprint
            for counter, valid in ((True, True), (0, True), (120, False), (None, True)):
                counters.update(accepted_step_index=counter, accounting_valid=valid)
                (stage / "manifest.json").write_text(json.dumps(manifest))
                with self.assertRaisesRegex(ValueError, "accepted step counters"):
                    bench.verify_saved_workload(root, workload, source_sha256=fingerprint)
            array["shape"][0] = 8
            (field / ".zarray").write_text(json.dumps(array))
            with self.assertRaises(ValueError):
                bench.verify_saved_workload(root, workload)
            manifest["provenance"]["layout"]["grid_cells"] = [256, 512, 1]
            (stage / "manifest.json").write_text(json.dumps(manifest))
            with self.assertRaises(ValueError):
                bench.verify_saved_workload(root, workload)

    def test_refuse_non_sibling_or_stale_result_before_solve(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            script, result = root / "off.py", root / "off.zarr"
            output = "/opt/fullmag/script-output/perf/off.zarr"
            bench.check_result_target(script, result, output)
            for directory, target in ((root / "other.zarr", output), (result, "/tmp/off.zarr"),
                                      (result, output.replace("off.zarr", "tracks.zarr"))):
                with self.assertRaisesRegex(ValueError, "sibling"):
                    bench.check_result_target(script, directory, target)
            result.mkdir()
            with self.assertRaisesRegex(ValueError, "already exists"):
                bench.check_result_target(script, result, output)

    def test_compare_rejects_mixed_and_partial_runs(self):
        reports = {v: {"schema": bench.SCHEMA, "variant": v, "status": "complete",
                       "run_id": v, "manifest": "same", "requested_device": "gpu",
                       "worker_observed_steps_per_s": rate}
                   for v, rate in zip(bench.VARIANTS, (100, 80, 50))}
        self.assertAlmostEqual(bench.compare_reports(reports)["tracks"]["time_overhead_percent_at_equal_steps"], 100)
        reports["preview"]["status"] = "partial"
        with self.assertRaises(ValueError):
            bench.compare_reports(reports)
        reports["preview"]["status"] = "complete"
        reports["tracks"]["run_id"] = "off"
        with self.assertRaises(ValueError):
            bench.compare_reports(reports)

    def test_unavailable_or_reversed_timestamps_are_not_invented(self):
        self.assertIsNone(bench.handoff_latency({}))
        self.assertIsNone(bench.handoff_latency({"handoff_unix_ms": 5, "published_at_unix_ms": 4}))
        self.assertEqual(bench.handoff_latency({"handoff_unix_ms": 5, "published_at_unix_ms": 5}), 0)
        self.assertIsNone(bench.source_rate([{"handoff_unix_ms": 5}, {"handoff_unix_ms": 5}]))


if __name__ == "__main__":
    unittest.main()
