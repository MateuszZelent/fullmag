"""An accepted Compute can be held by a finalized preparation failure (ADR 0068)."""
from __future__ import annotations

import json
import unittest

from fullmag.client import Client, CommandFailedError, CommandTimeoutError, Target
from fullmag.client._transport import HttpResponse

_COMMANDS = "/v2/sessions/current/simulation/commands"
_DETAIL = f"{_COMMANDS}/cmd-1"
_SOLVER = "/v2/sessions/current/simulation/solver/status"
_RECOVERY = "/v2/sessions/current/simulation/stage-recovery"
_SCOPE = "session=session%201&epoch=live%3A1&request_scope_epoch=scope%2F1"


class _Replay:
    """Use the real operation table and a deterministic clock without opening a socket."""

    def __init__(self, kind: str = "solve", *, binding: bool = True) -> None:
        self.now = 0.0
        self.calls = []
        self.finish_at = None
        self.finish_on_notice = False
        self.detail = {
            "command_id": "cmd-1", "client_intent_id": "py-1", "seq": 0, "created_at_unix_ms": 0,
            "kind": kind, "status": "accepted", "run_id": "run-1", "stage_id": "relax-1",
            "execution_binding": {"run_id": "run-1", "step_id": "relax-1"},
        }
        if not binding:
            self.detail.pop("execution_binding")
        self.solver = {
            "run_id": "run-1", "runtime_state": "waiting_for_compute", "is_busy": False,
            "can_accept_commands": True, "warnings": [],
        }
        self.notice = {
            "failure_id": "failure-1", "phase": "preparation", "stage_id": "relax-1",
            "catalog_revision": 5, "can_retry": True, "message": "FEM preparer exited with code 1",
        }
        self.recovery = {
            "session_id": "session 1", "session_epoch": "live:1", "request_scope_epoch": "scope/1",
            "run_id": "run-1", "notice": self.notice,
        }
        self.recovery_status = 200
        self.client = Client(transport=self)
        self.client.session_scope = _SCOPE
        self.handle = self.client.commands.submit(kind, target=Target.study(), client_intent_id="py-1")
        self.handle.clock = lambda: self.now
        self.handle.sleep = self.advance

    def request(self, method, path, **kwargs):
        self.calls.append((method, path, kwargs, self.now))
        status = 200
        if (method, path) == ("POST", _COMMANDS):
            body = {"accepted": True, "command_id": "cmd-1", "execution_binding": self.detail.get("execution_binding")}
        elif (method, path) == ("GET", _DETAIL):
            body = dict(self.detail)
            if self.finish_at is not None and self.now >= self.finish_at:
                body.update(status="completed", completion_status="succeeded")
        elif (method, path) == ("GET", _SOLVER):
            body = self.solver
        elif (method, path) == ("GET", _RECOVERY):
            body, status = self.recovery, self.recovery_status
            if self.finish_on_notice:
                self.finish_at = self.now
        else:
            raise AssertionError(f"unexpected operation {method} {path}")
        return HttpResponse(status, {}, json.dumps(body).encode(), method, path)

    def advance(self, delay):
        if delay <= 0:
            raise AssertionError("wait must back off while preparation is pending")
        self.now += delay
        if self.now > 60:
            raise AssertionError("accepted command never observed its failed preparation")

    def reads(self, path):
        return [when for method, url, _, when in self.calls if (method, url) == ("GET", path)]


class PreparationWaitTest(unittest.TestCase):
    def test_accepted_compute_reports_finalized_failure_without_retrying_or_changing_wire_status(self):
        replay = _Replay()
        with self.assertRaisesRegex(CommandFailedError, "FEM preparer exited") as caught:
            replay.handle.wait()
        self.assertEqual(caught.exception.command_id, "cmd-1")
        self.assertEqual(caught.exception.status, "accepted")
        self.assertIn("relax-1", str(caught.exception))
        self.assertEqual(replay.handle.detail, replay.detail)
        self.assertTrue(replay.handle.done)
        self.assertEqual(replay.handle.preparation_failure, replay.notice)
        self.assertEqual([url for method, url, *_ in replay.calls if method != "GET"], [_COMMANDS])
        self.assertEqual(len(replay.reads(_RECOVERY)), 1)
        for _, _, kwargs, _ in replay.calls:
            self.assertEqual(kwargs["headers"]["x-fullmag-session-scope"], _SCOPE)

    def test_nonraising_wait_preserves_detail_and_refresh_forgets_the_old_notice(self):
        replay = _Replay("relax")
        replay.notice.update(can_retry=False, retry_unavailable_reason="inputs changed")
        self.assertEqual(replay.handle.wait(timeout=4, raise_on_failure=False), replay.detail)
        self.assertEqual(replay.handle.preparation_failure, replay.notice)
        with self.assertRaisesRegex(CommandFailedError, "FEM preparer exited"):
            replay.handle.raise_for_failure()
        replay.recovery.pop("notice")
        replay.handle.refresh()
        self.assertIsNone(replay.handle.preparation_failure)
        self.assertFalse(replay.handle.done)
        replay.finish_at = replay.now + 0.1
        self.assertEqual(replay.handle.wait()["status"], "completed")

    def test_pending_busy_unrelated_or_unbound_commands_never_read_recovery(self):
        for kind, change in (
            ("solve", {"status": "queued"}), ("run", {"status": "running"}),
            ("pause", {}), ("relax", {"command_id": "other"}), ("solve", {"kind": "run"}),
            ("solve", {"client_intent_id": "other"}), ("run", {"run_id": "other"}),
            ("solve", {"execution_binding": {"run_id": "other"}}),
        ):
            with self.subTest(kind=kind, change=change):
                replay = _Replay(kind)
                replay.detail.update(change)
                with self.assertRaises(CommandTimeoutError):
                    replay.handle.wait(timeout=4)
                self.assertEqual(replay.reads(_RECOVERY), [])
        for change in ({"is_busy": True}, {"runtime_state": "running"}, {"run_id": "other"}):
            with self.subTest(solver=change):
                replay = _Replay()
                replay.solver.update(change)
                with self.assertRaises(CommandTimeoutError):
                    replay.handle.wait(timeout=4)
                self.assertEqual(replay.reads(_RECOVERY), [])

    def test_foreign_stale_or_incomplete_notices_are_not_command_failures(self):
        for field, value in (
            ("session_id", "foreign"), ("session_epoch", "old"), ("request_scope_epoch", "old"),
            ("run_id", "other"), ("notice", None), ("notice", {}), ("phase", "execution"),
            ("stage_id", "other"), ("failure_id", ""), ("message", None), ("catalog_revision", None),
        ):
            with self.subTest(field=field):
                replay = _Replay()
                (replay.notice if field in replay.notice else replay.recovery)[field] = value
                replay.solver["warnings"] = ["FEM preparer exited with code 1"]
                replay.finish_at = 3
                self.assertEqual(replay.handle.wait()["status"], "completed")
                self.assertIsNone(replay.handle.preparation_failure)

    def test_no_expensive_reads_on_fast_completion_or_short_deadlines(self):
        replay = _Replay()
        replay.finish_at = 0.15
        self.assertEqual(replay.handle.wait()["status"], "completed")
        self.assertFalse(replay.reads(_SOLVER) or replay.reads(_RECOVERY))
        replay = _Replay()
        with self.assertRaises(CommandTimeoutError):
            replay.handle.wait(timeout=0.25)
        self.assertEqual(replay.now, 0.25)
        self.assertFalse(replay.reads(_SOLVER) or replay.reads(_RECOVERY))

    def test_absent_recovery_is_rate_limited_even_with_event_wakeups(self):
        replay = _Replay("run")
        replay.recovery.pop("notice")
        replay.client.command_waiter = lambda _cid, pause: replay.advance(min(0.1, pause))
        with self.assertRaises(CommandTimeoutError):
            replay.handle.wait(timeout=25)
        self.assertGreaterEqual(len(replay.reads(_RECOVERY)), 1)
        self.assertLessEqual(len(replay.reads(_RECOVERY)), 4)
        self.assertLessEqual(len(replay.reads(_SOLVER)), 4)
        self.assertEqual(replay.now, 25)

    def test_unavailable_optional_resource_does_not_override_real_completion(self):
        for status in (404, 409, 503):
            with self.subTest(status=status):
                replay = _Replay()
                replay.recovery_status = status
                replay.finish_at = 3
                self.assertEqual(replay.handle.wait()["status"], "completed")
                self.assertTrue(replay.reads(_RECOVERY))

    def test_receipt_or_explicit_run_target_is_required_beyond_the_current_run_projection(self):
        for target in (None, Target.study(), Target.run("other")):
            with self.subTest(target=target):
                replay = _Replay(binding=False)
                replay.detail["target"] = target
                with self.assertRaises(CommandTimeoutError):
                    replay.handle.wait(timeout=3)
                self.assertFalse(replay.reads(_SOLVER) or replay.reads(_RECOVERY))
        replay = _Replay(binding=False)
        replay.detail["target"] = Target.run("run-1")
        with self.assertRaises(CommandFailedError):
            replay.handle.wait(timeout=3)
        replay = _Replay()
        replay.detail.pop("execution_binding")
        with self.assertRaises(CommandFailedError):
            replay.handle.wait(timeout=3)

    def test_a_targeted_stage_cannot_inherit_another_failure_from_the_same_run(self):
        for target in (Target.stage_id("another-stage"), Target.stage_index(7)):
            with self.subTest(target=target):
                replay = _Replay(binding=False)
                replay.detail.pop("stage_id")
                replay.detail["execution_binding"] = {"run_id": "run-1", "requested_target": target}
                with self.assertRaises(CommandTimeoutError):
                    replay.handle.wait(timeout=3)

    def test_terminal_command_wins_a_race_with_the_notice(self):
        replay = _Replay()
        replay.finish_on_notice = True
        self.assertEqual(replay.handle.wait(timeout=3)["status"], "completed")
        self.assertIsNone(replay.handle.preparation_failure)
        self.assertEqual(len(replay.reads(_RECOVERY)), 1)

    def test_changed_client_scope_never_validates_an_earlier_handle(self):
        replay = _Replay()
        replay.client.session_scope = "session=session%201&epoch=live%3A1&request_scope_epoch=other"
        replay.recovery["request_scope_epoch"] = "other"
        with self.assertRaises(CommandTimeoutError):
            replay.handle.wait(timeout=3)
        self.assertFalse(replay.reads(_RECOVERY))

    def test_command_rejection_still_uses_the_authoritative_detail(self):
        replay = _Replay()
        replay.detail.update(status="rejected", error="denied")
        with self.assertRaisesRegex(CommandFailedError, "denied") as caught:
            replay.handle.wait()
        self.assertEqual(caught.exception.status, "rejected")
        self.assertIsNone(caught.exception.preparation_failure)
        self.assertFalse(replay.reads(_SOLVER) or replay.reads(_RECOVERY))
