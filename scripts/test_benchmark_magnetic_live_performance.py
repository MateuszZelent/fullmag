"""Offline tests for the magnetic live performance probe."""
from __future__ import annotations

import hashlib
from pathlib import Path
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts/analysis"))
import benchmark_magnetic_live_performance as bench

SOURCE = ROOT / "examples/magnetic_textures/two_cores_cpu_live.py"


class Clock:
    def __init__(self):
        self.now = 0.0

    def __call__(self):
        return self.now

    def sleep(self, seconds):
        self.now += seconds


class FakeAPI:
    def __init__(self, source, clock, variant, missing=None, bad=False):
        self.source, self.clock, self.variant = source, clock, variant
        self.missing, self.bad = missing, bad
        self.session = dict(session_id="test", session_epoch="test:1", request_scope_epoch="api:1")
        self.calls, self.started, self.polls = [], False, 0
        self.bound = None

    def identity(self):
        return self.session.copy()

    def bind(self, session):
        self.bound = session.copy()

    def request(self, path, method="GET", body=None):
        self.clock.now += .001
        self.calls.append((method, path))
        if path == "/sessions/current/model/script":
            return dict(source=self.source.decode(), source_sha256=hashlib.sha256(self.source).hexdigest()), 100
        if path == bench.STATUS:
            if self.started:
                self.polls += 1
            return dict(is_busy=self.started and self.polls < 3, can_accept_commands=True,
                        run_id="run" if self.started else None,
                        step_index=self.polls * 200 if self.started else 0), 50
        if path == bench.LIVE:
            monitors = []
            if self.started and self.variant != "off":
                monitors = [dict(monitor_id="two-cores-cpu-live-textures",
                                 stage_id="drive_opposing", object_id="nanotrack",
                                 latest_sequence=min(self.polls - 1, 2), warnings=[])]
            return dict(session_id="test", session_epoch=9, subscriptions=[], monitors=monitors), 50
        if path == bench.LIVE + "/subscriptions" and method == "POST":
            return dict(subscription_id="sub-1", monitor_id=body["monitor_id"],
                        session_id="test", session_epoch=9), 30
        if path == bench.COMMAND and method == "POST":
            self.started = True
            return dict(accepted=True, command_id="solve-1"), 20
        if method == "DELETE":
            return {}, 2
        if "/frames/" in path:
            seq = int(path.rsplit("f", 1)[1])
            if seq == self.missing:
                raise bench.ApiError(404, "expired")
            return dict(session_id="other" if self.bad else "test", session_epoch=9,
                        monitor_id="two-cores-cpu-live-textures", sequence=seq,
                        time_kind="physical_time", source_time_s=seq * 1e-11, source_step=seq * 100,
                        support=dict(object_id="nanotrack"),
                        provenance=dict(resolved_execution=dict(backend="fdm", device="cpu",
                                                                lossy_fallback_used=False))), 100
        if path == "/sessions/current/diagnostics/performance":
            return dict(run_id="run", state="completed", first_step_index=0, step_index=600,
                        elapsed_monotonic_ns=2_000_000_000, points=[]), 10
        if "/diagnostics/" in path:
            return dict(status="unavailable", reason="not exposed"), 10
        raise AssertionError((method, path))


class PerformanceTests(unittest.TestCase):
    def source(self, variant):
        return bench.render(SOURCE.read_bytes(), variant, "/opt/fullmag/script-output/bench", 600, 100).encode()

    def test_prepare_is_reproducible_and_never_overwrites(self):
        with tempfile.TemporaryDirectory() as tmp:
            out = Path(tmp)
            manifest = bench.prepare(SOURCE, out, "/opt/fullmag/script-output/bench", 600, 100)
            self.assertEqual(set(manifest["variants"]), set(bench.VARIANTS))
            for variant in bench.VARIANTS:
                source = (out / manifest["variants"][variant]["file"]).read_bytes()
                self.assertEqual(bench.digest(source), manifest["variants"][variant]["sha256"])
                monitors = bench.monitor_declarations(source)
                self.assertEqual(len(monitors), 0 if variant == "off" else 1)
                if monitors:
                    self.assertEqual(monitors[0]["storage"], variant)
                self.assertIn(b"study.wait_for_solve(True)", source)
            with self.assertRaises(ValueError):
                bench.prepare(SOURCE, out, "/opt/fullmag/script-output/bench", 600, 100)

    def test_reject_unsafe_paths_and_invalid_steps(self):
        for root, steps, interval in [("/tmp", 600, 100),
                                       ("/opt/fullmag/script-output/../bad", 600, 100),
                                       ("/opt/fullmag/script-output", 10, 100)]:
            with self.assertRaises(ValueError):
                bench.render(SOURCE.read_bytes(), "off", root, steps, interval)

    def test_variants_solve_once_and_measure_owned_frames(self):
        for variant in bench.VARIANTS:
            with self.subTest(variant=variant):
                clock = Clock()
                api = FakeAPI(self.source(variant), clock, variant)
                result = bench.measure(api, self.source(variant), variant, 5, .1, True, clock, clock.sleep, script_path=Path(__file__))
                self.assertEqual(result["status"], "complete")
                self.assertEqual(result["observed_max_step"], 600)
                self.assertGreater(result["end_to_end_steps_per_s"], 0)
                self.assertEqual(result["worker_observed_steps_per_s"], 300)
                self.assertEqual(sum(m == "POST" and p == bench.COMMAND for m, p in api.calls), 1)
                self.assertEqual(sum(m == "DELETE" for m, _ in api.calls), 0 if variant == "off" else 1)
                self.assertEqual(len(result["frames"]), 0 if variant == "off" else 3)
                self.assertEqual(result["frame_json_bytes"], 0 if variant == "off" else 300)
                self.assertTrue(all(x["data"]["status"] == "unavailable" for x in result["telemetry"]))
                if variant != "off":
                    self.assertEqual(result["frame_request_latency"]["count"], 3)
                    self.assertIsNotNone(result["discovery_to_response_latency"]["p95_ms"])

    def test_completed_solver_waits_for_last_sample_to_be_analyzed(self):
        class DelayedAPI(FakeAPI):
            def request(self, path, method="GET", body=None):
                value, size = super().request(path, method, body)
                if path == bench.STATUS and self.started:
                    value["step_index"] = min(self.polls * 100, 200)
                if path == bench.LIVE and self.started:
                    value["monitors"][0]["latest_sequence"] = 2 if self.polls >= 4 else min(self.polls - 1, 1)
                return value, size

        clock = Clock()
        api = DelayedAPI(self.source("tracks"), clock, "tracks")
        result = bench.measure(api, self.source("tracks"), "tracks", 5, .1, False, clock, clock.sleep,
                               expected_steps=200, sample_steps=100, script_path=Path(__file__))
        self.assertEqual([f["sequence"] for f in result["frames"]], [0, 1, 2])
        self.assertGreater(result["drain_wall_s"], 0)
        self.assertEqual(result["observed_max_step"], 200)

    def test_expired_frame_is_reported_without_inventing_data(self):
        clock = Clock()
        api = FakeAPI(self.source("tracks"), clock, "tracks", missing=1)
        result = bench.measure(api, self.source("tracks"), "tracks", 5, .1, False, clock, clock.sleep, script_path=Path(__file__))
        self.assertEqual(result["missing_sequences"], [1])
        self.assertEqual([x["sequence"] for x in result["frames"]], [0, 2])

    def test_wrong_owner_releases_only_own_subscription(self):
        clock = Clock()
        api = FakeAPI(self.source("tracks"), clock, "tracks", bad=True)
        with self.assertRaisesRegex(ValueError, "identity"):
            bench.measure(api, self.source("tracks"), "tracks", 5, .1, False, clock, clock.sleep, script_path=Path(__file__))
        self.assertEqual(sum(m == "DELETE" for m, _ in api.calls), 1)

    def test_percentiles_empty_single_and_interpolated(self):
        self.assertIsNone(bench.percentiles([])["p95_ms"])
        self.assertEqual(bench.percentiles([3])["p95_ms"], 3)
        self.assertAlmostEqual(bench.percentiles([0, 10])["p95_ms"], 9.5)


if __name__ == "__main__":
    unittest.main()
