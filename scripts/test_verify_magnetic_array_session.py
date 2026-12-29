"""Offline checks for the held-run multi-monitor probe."""
from __future__ import annotations

import hashlib
from pathlib import Path
import sys
import unittest

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts/analysis"))
import prepare_magnetic_array_smoke as prepare
import verify_magnetic_array_session as probe


class FakeAPI:
    def __init__(self, source, monitors, *, bad_frame=False):
        self.source = source
        self.monitors = monitors
        self.bad_frame = bad_frame
        self.session = dict(session_id="test", session_epoch="test:125:active", request_scope_epoch="api:3")
        self.calls = []
        self.started = False
        self.polls = 0

    def identity(self):
        return self.session

    def bind(self, session):
        self.bound = session

    def request(self, path, method="GET", body=None):
        self.calls.append((method, path))
        if path == "/sessions/current/model/script":
            return dict(source=self.source.decode(), source_sha256=hashlib.sha256(self.source).hexdigest())
        if path == "/sessions/current/simulation/solver/status":
            if self.started:
                self.polls += 1
            return dict(is_busy=self.started and self.polls < 2, run_id="run")
        if path == probe.LIVE:
            return dict(session_id="test", session_epoch=3, subscriptions=[], monitors=[
                dict(monitor_id=m["monitor_id"], latest_sequence=self.polls - 1,
                     gap_count=0, dropped_frame_count=0)
                for m in self.monitors
            ] if self.started else [])
        if path == probe.LIVE + "/subscriptions" and method == "POST":
            return dict(subscription_id=body["monitor_id"], monitor_id=body["monitor_id"],
                        session_id="test", session_epoch=3)
        if path == "/sessions/current/simulation/commands" and method == "POST":
            self.started = True
            return dict(accepted=True, command_id="solve")
        if method == "DELETE":
            return {}
        if "/frames/" in path:
            monitor = next(m for m in self.monitors if "/" + m["monitor_id"] + "/" in path)
            seq = int(path.rsplit("f", 1)[1])
            return dict(sequence=seq, session_id="test", session_epoch=3,
                        monitor_id=monitor["monitor_id"], time_kind="physical_time",
                        support=dict(object_id="wrong" if self.bad_frame else monitor["object_id"]),
                        source_time_s=seq * 0.4e-12, source_step=seq * 4,
                        provenance=dict(resolved_execution=dict(backend="fdm", device="cpu",
                                                                lossy_fallback_used=False)),
                        track_samples=[])
        raise AssertionError((method, path))


class ArrayProbeTests(unittest.TestCase):
    def setUp(self):
        self.source = prepare.render("vortex_array_multimagnet_control", Path("/opt/fullmag/script-output/results")).encode()
        self.monitors = probe.declared_monitors(self.source)

    def test_evidence_names_stay_under_the_selected_directory(self):
        object_id = self.monitors[0]["object_id"].encode()
        with self.assertRaisesRegex(ValueError, "safe evidence filename"):
            probe.declared_monitors(self.source.replace(object_id, b"../foreign"))

    def test_all_subscriptions_precede_one_solve(self):
        api = FakeAPI(self.source, self.monitors)
        evidence = probe.capture(api, self.source, self.monitors, 5, 2)
        self.assertEqual(len(evidence), 4)
        self.assertTrue(all(len(item["frames"]) == 2 for item in evidence.values()))
        posts = [i for i, (method, path) in enumerate(api.calls)
                 if method == "POST" and path == probe.LIVE + "/subscriptions"]
        solves = [i for i, (_, path) in enumerate(api.calls) if path == "/sessions/current/simulation/commands"]
        self.assertEqual(len(posts), 4)
        self.assertEqual(len(solves), 1)
        self.assertLess(max(posts), solves[0])
        self.assertEqual(sum(method == "DELETE" for method, _ in api.calls), 4)

    def test_failure_releases_only_owned_subscriptions(self):
        api = FakeAPI(self.source, self.monitors, bad_frame=True)
        with self.assertRaisesRegex(ValueError, "another session or object"):
            probe.capture(api, self.source, self.monitors, 5, 2)
        self.assertEqual(sum(method == "DELETE" for method, _ in api.calls), 4)

    def test_script_identity_and_result_root(self):
        self.assertIn(b"/opt/fullmag/script-output/results/vortex_array_multimagnet_control.zarr", self.source)
        api = FakeAPI(self.source, self.monitors)
        with self.assertRaisesRegex(ValueError, "not the active held model"):
            probe.capture(api, self.source + b"\\n", self.monitors, 5, 2)
        self.assertFalse(api.started)


if __name__ == "__main__":
    unittest.main()
