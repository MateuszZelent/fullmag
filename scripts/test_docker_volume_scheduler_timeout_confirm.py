"""Reconcile only an already completed scheduler-timeout stop on its original lease."""
import copy
import json
import unittest
from contextlib import ExitStack
from pathlib import Path
from types import SimpleNamespace
from unittest import mock

import docker_volume_empty_api_abort as lifecycle
import docker_volume_scheduler_timeout_probe as probe
import docker_volume_scheduler_timeout_stop as scheduler
from docker_build_control import BuildControlError, canonical
from test_docker_volume_empty_api_abort import Control, services
from test_docker_volume_scheduler_timeout_probe import process

import docker_volume_scheduler_timeout_confirm as subject


def raw(value):
    return canonical(value) + b"\n"


class Confirmation(unittest.TestCase):
    def setUp(self):
        self.control = Control()
        self.token, self.helper = "a" * 32, "e" * 64
        self.root = "stop-scheduler-timeout/attempts/" + self.token
        self.selected = Path("/source")
        self.args = SimpleNamespace(action="stop-scheduler-timeout-volume", attempt="d" * 32,
            config_sha256="b" * 64, port=3696, confirm_stopped=self.token)
        self.rows = services(stopped=True)
        for row in self.rows.values():
            row["RestartCount"] = 0
            row["State"].update(Status="exited", Dead=False, Paused=False, Restarting=False, Error="",
                StartedAt="2026-12-09T12:40:00.123456789Z", FinishedAt="2026-12-09T15:40:00.123456789Z")
        self.ids = {role: row["Id"] for role, row in self.rows.items()}
        image = self.rows["backend"]["Image"]
        initial = process()
        before = {"schema": probe.SCHEMA, "process": initial, "process_sha256": lifecycle.sha(raw(initial)),
            "stopped": False, "runtime_status": {"state": "failed", "reason": "owner_failed"}, "image_id": image,
            "backend_id": self.ids["backend"], "owner_sha256": "9" * 64, "ledger": {"reservation_count": 0}}
        shutdown = dict(initial, state="shutdown_unknown", shutdown_error=probe.SHUTDOWN, api_exit_code=0)
        self.after = dict(before, stopped=True, runtime_status=None, process=shutdown,
                          process_sha256=lifecycle.sha(raw(shutdown)))
        self.scope = lifecycle._scope(self.control, self.args, self.selected)
        self.dev = {"process_failure_sha256": before["process_sha256"], "development_terminal_sha256": "5" * 64}
        body = {"schema": lifecycle.StopProfile.SCHEDULER_TIMEOUT.plan_schema, "scope": self.scope,
            "services": {name: lifecycle.service_pin(row) for name, row in self.rows.items()},
            "guest": before, "image_id": image, **self.dev,
            "controller_sha256": lifecycle.sha(Path(lifecycle.__file__).read_bytes()),
            "development_validator_sha256": lifecycle.sha(Path(scheduler.__file__).read_bytes()),
            "probe_sha256": lifecycle.sha(Path(probe.__file__).read_bytes())}
        digest = self.args.expected_plan_sha256 = lifecycle.sha(canonical(body))
        self.plan = dict(body, plan_sha256=digest)
        intent = scheduler.stop_intent(self.scope, self.token, self.helper, digest, image, self.ids)
        self.receipt = {"schema": "fullmag.docker-build-operation.v1", "phase": "stop-scheduler-timeout",
            "attempt": self.token, "state": "outcome-unknown-resources-retained", "error": "Docker timed out",
            "finished_at": 1796825000.0, "helper_container": "fullmag-control-" + self.token,
            "helper_container_id": self.helper, "compose_project": self.control.project, "control_volume": self.control.volume,
            "inputs": {"attempt": self.args.attempt, "config_sha256": self.args.config_sha256,
                "source_root": str(self.selected), "preview_only": False, "scheduler_timeout": True},
            "config_sha256": self.args.config_sha256, "plan_sha256": digest, "image_id": image,
            "process_receipt_sha256": before["process_sha256"], "stop_intent_sha256": lifecycle.sha(raw(intent))}
        self.control.records.update({"active": (self.token + "\n").encode(),
            self.root + "/plan.json": raw(self.plan), self.root + "/stop-intent.json": raw(intent),
            self.root + "/receipt.json": raw(self.receipt)})
        self.project_ids = {*self.ids.values(), self.helper}
        self.volume_ids = set(self.project_ids)
        self.control._inspect_operation_helper = mock.Mock(return_value=self.helper)
        self.inspect_calls = []
        self.publish_count = 0
        stack = ExitStack()
        self.addCleanup(stack.close)
        for name, value in {
            "_read_from_original_helper": self.read, "docker_capture": self.docker,
            "_control_raw": lambda c, path, **options: c.read_bytes(path, **options),
            "_project_container_ids": lambda _: self.project_ids, "_volume_consumer_ids": lambda _: self.volume_ids,
            "_publish_helper_reconciliation": self.publish, "_wait_for_helper_exit": lambda helper: 0,
            "_validate_helper_logged": lambda helper: "READY\nLOGGED\n",
        }.items():
            stack.enter_context(mock.patch.object(subject, name, side_effect=value))
        stack.enter_context(mock.patch.object(lifecycle, "_development", side_effect=lambda *a: ({}, {}, self.dev)))
        self.cold = stack.enter_context(mock.patch.object(probe, "probe", side_effect=lambda c, r, *, stopped: copy.deepcopy(self.after)))

    def read(self, control, helper, path, *, optional=False, maximum=None):
        self.assertEqual(helper, self.helper)
        return self.control.read_bytes(path, optional=optional)

    def docker(self, *args, **kwargs):
        self.assertEqual(args, ("inspect", self.ids["backend"], self.ids["frontend"]))
        self.inspect_calls.append(args)
        return SimpleNamespace(stdout=json.dumps(list(self.rows.values())).encode())

    def publish(self, control, helper, *, root, active_sha256, receipt_sha256, proof_raw, terminal_raw, proof_name):
        self.assertEqual((helper, root), (self.helper, self.root))
        self.assertEqual(active_sha256, lifecycle.sha(control.records["active"]))
        self.assertEqual(receipt_sha256, lifecycle.sha(control.records[root + "/receipt.json"]))
        for name, payload in ((proof_name, proof_raw), ("terminal.json", terminal_raw)):
            self.assertEqual(control.records.setdefault(root + "/" + name, payload), payload)
        self.publish_count += 1

    def confirm(self):
        return subject.confirm_stopped(self.control, self.args, self.selected)

    def test_confirm_keeps_original_receipt_and_revalidates_both_services_on_archive(self):
        original = self.control.records[self.root + "/receipt.json"]
        result = self.confirm()
        terminal = self.control.records[self.root + "/terminal.json"]
        stop = lifecycle.decode(terminal)
        self.assertEqual(self.control.records[self.root + "/receipt.json"], original)
        self.assertEqual(result["stop_terminal_sha256"], lifecycle.sha(terminal))
        self.assertEqual(result["state"], "stopped-confirmed")
        self.assertEqual((stop["owner_state"], stop["process_outcome"]), ("failed", "shutdown_unknown"))
        self.assertTrue(stop["stop_applied"] and stop["scheduler_timeout_stopped"] and stop["reconciled_without_signal"])
        self.assertFalse(stop["data_deleted"] or stop["solve_replayed"])
        self.assertGreaterEqual(len(self.inspect_calls), 2)
        self.assertEqual(self.publish_count, 1)
        pin = (self.token, result["stop_terminal_sha256"])
        archive = lifecycle.validate_fresh(self.control, self.args, self.selected, self.rows, pin)
        self.assertEqual(archive["stop_terminal_sha256"], result["stop_terminal_sha256"])
        self.rows["frontend"]["State"]["FinishedAt"] = "2026-12-09T16:00:00Z"
        with self.assertRaises(BuildControlError):
            lifecycle.validate_fresh(self.control, self.args, self.selected, self.rows, pin)

    def test_host_disconnection_after_intent_and_before_exception_receipt(self):
        self.receipt.update(state="stopping-exact-services")
        self.receipt.pop("error")
        self.receipt.pop("finished_at")
        self.control.records[self.root + "/receipt.json"] = raw(self.receipt)
        self.assertEqual(self.confirm()["state"], "stopped-confirmed")

    def test_both_original_exited_incarnations_are_required(self):
        for role, field, value in (("backend", "Running", True), ("frontend", "ExitCode", 137),
            ("frontend", "Pid", 7), ("backend", "OOMKilled", True), ("backend", "Paused", True),
            ("frontend", "FinishedAt", ""), ("backend", "StartedAt", "2026-12-09T13:20:00Z")):
            with self.subTest(role=role, field=field), mock.patch.dict(self.rows[role]["State"], {field: value}):
                with self.assertRaises(BuildControlError):
                    self.confirm()
        for change in ({"RestartCount": 1}, {"Image": "sha256:" + "f" * 64}, {"Id": "8" * 64}):
            with self.subTest(change=change), mock.patch.dict(self.rows["backend"], change):
                with self.assertRaises(BuildControlError):
                    self.confirm()
        self.assertEqual(self.publish_count, 0)

    def test_refuses_changed_lease_activation_or_evidence(self):
        receipt_path = self.root + "/receipt.json"
        plan_path = self.root + "/plan.json"
        intent_path = self.root + "/stop-intent.json"
        intent = lifecycle.decode(self.control.records[intent_path])
        for path, value in (
            ("active", b"unrelated\n"), ("activation/unresolved.json", b"{}"), ("activation/active", b"pending"),
            (receipt_path, raw(dict(self.receipt, state="failed-confirmed"))),
            (receipt_path, raw(dict(self.receipt, helper_container_id="3" * 64))),
            (receipt_path, raw(dict(self.receipt, inputs=dict(self.receipt["inputs"], preview_only=True)))),
            (plan_path, raw(dict(self.plan, scope=dict(self.scope, frontend_port=1111)))),
            (intent_path, raw(dict(intent, services=dict(self.ids, frontend="9" * 64)))),
            (self.root + "/" + subject.PROOF_NAME, b"{}"), (self.root + "/terminal.json", b"{}"),
            (self.root + "/after.json", b"{}"), (self.root + "/stopped-services.json", b"{}"),
        ):
            with self.subTest(path=path, value=value[:30]), mock.patch.dict(self.control.records, {path: value}):
                with self.assertRaises(BuildControlError):
                    self.confirm()
        for ids in (self.project_ids, self.volume_ids):
            ids.add("7" * 64)
            with self.assertRaises(BuildControlError):
                self.confirm()
            ids.remove("7" * 64)
        self.assertEqual(self.publish_count, 0)


    def test_reuses_identical_partial_publication_and_rejects_conflicting_bytes(self):
        pin = self.confirm()
        root = self.root
        terminal = self.control.records.pop(root + "/terminal.json")
        self.assertEqual(self.confirm(), pin)
        self.assertEqual(self.control.records[root + "/terminal.json"], terminal)
        self.assertEqual(self.publish_count, 2)
        self.assertEqual(self.confirm(), pin)
        self.assertEqual(self.publish_count, 2)
        proof_key = root + "/" + subject.PROOF_NAME
        with mock.patch.dict(self.control.records, {proof_key: self.control.records[proof_key] + b" "}):
            with self.assertRaises(BuildControlError):
                lifecycle.validate_fresh(self.control, self.args, self.selected, self.rows,
                                         (self.token, pin["stop_terminal_sha256"]))

    def test_unlogged_or_changed_original_helper_refuses_publication(self):
        with mock.patch.object(subject, "_validate_helper_logged", side_effect=BuildControlError("unlogged")):
            with self.assertRaises(BuildControlError):
                self.confirm()
        self.control._inspect_operation_helper.side_effect = [self.helper, "8" * 64]
        with self.assertRaises(BuildControlError):
            self.confirm()
        self.assertEqual(self.publish_count, 0)

    def release_original(self):
        del self.control.records["active"]
        self.project_ids.remove(self.helper)
        self.volume_ids.remove(self.helper)
        self.control._inspect_operation_helper.side_effect = BuildControlError("original helper has exited")

    def test_lost_final_response_can_be_read_after_original_lease_exits(self):
        result = self.confirm()
        self.release_original()
        self.assertEqual(self.confirm(), result)
        self.assertEqual(self.publish_count, 1)
        key = self.root + "/" + subject.PROOF_NAME
        with mock.patch.dict(self.control.records, {key: self.control.records[key] + b" "}):
            with self.assertRaises(BuildControlError):
                self.confirm()
        with mock.patch.dict(self.control.records, {"active": b"88888888888888888888888888888888\n"}):
            with self.assertRaises(BuildControlError):
                self.confirm()
        with mock.patch.dict(self.rows["frontend"]["State"], {"Running": True}):
            with self.assertRaises(BuildControlError):
                self.confirm()
        with mock.patch.object(self.args, "expected_plan_sha256", "9" * 64):
            with self.assertRaises(BuildControlError):
                self.confirm()
        self.assertEqual(self.publish_count, 1)

    def persist_success_receipt(self):
        after, stopped = raw(self.after), raw(self.rows)
        normal = dict(self.receipt, state="succeeded", stop_applied=True, scheduler_timeout_stopped=True,
                      owner_state="failed", process_outcome="shutdown_unknown", data_deleted=False, solve_replayed=False,
                      after_sha256=lifecycle.sha(after), stopped_services_sha256=lifecycle.sha(stopped),
                      filesystem_after={"capacity_bytes": 1000, "available_bytes": 300, "used_bytes": 700})
        normal.pop("error")
        self.control.records.update({self.root + "/after.json": after, self.root + "/stopped-services.json": stopped,
                                     self.root + "/receipt.json": raw(normal)})
        return normal

    def test_ordinary_apply_terminal_can_also_be_read_after_a_lost_response(self):
        normal = self.persist_success_receipt()
        self.control.records[self.root + "/terminal.json"] = raw(normal)
        self.release_original()
        self.assertEqual(self.confirm()["stop_terminal_sha256"], lifecycle.sha(raw(normal)))
        self.assertEqual(self.publish_count, 0)
        self.volume_ids.add("7" * 64)
        with self.assertRaises(BuildControlError):
            self.confirm()

    def test_completed_apply_receipt_survives_loss_before_terminal_publication(self):
        succeeded = self.persist_success_receipt()
        result = self.confirm()
        self.assertEqual(self.control.records[self.root + "/terminal.json"], raw(succeeded))
        self.assertEqual(result["stop_terminal_sha256"], lifecycle.sha(raw(succeeded)))
        self.assertEqual(self.confirm(), result)
        self.assertEqual(self.publish_count, 1)
        # Ordinary finalization publishes the same terminal without an auxiliary confirmation proof.
        del self.control.records[self.root + "/" + subject.PROOF_NAME]
        self.assertEqual(self.confirm(), result)
        self.assertEqual(self.publish_count, 1)
        self.release_original()
        self.assertEqual(self.confirm(), result)

    def test_success_receipt_pending_terminal_requires_both_literal_sidecar_hashes_and_normal_success(self):
        succeeded = self.persist_success_receipt()
        for key in ("after.json", "stopped-services.json"):
            name = self.root + "/" + key
            original = self.control.records.pop(name)
            with self.subTest(missing=key), self.assertRaises(BuildControlError):
                self.confirm()
            self.control.records[name] = original + b" "
            with self.subTest(raw_changed=key), self.assertRaises(BuildControlError):
                self.confirm()
            self.control.records[name] = original
        for key, value in (("after_sha256", "9" * 64), ("stopped_services_sha256", "3" * 64),
                           ("stop_applied", False), ("owner_state", "ready"), ("process_outcome", "drained"),
                           ("scheduler_timeout_stopped", False), ("data_deleted", True), ("solve_replayed", True),
                           ("reconciled_without_signal", True), ("error", "incomplete")):
            with self.subTest(key=key), mock.patch.dict(self.control.records, {self.root + "/receipt.json":
                    raw(dict(succeeded, **{key: value}))}), self.assertRaises(BuildControlError):
                self.confirm()
        self.assertEqual(self.publish_count, 0)

    def test_refuses_a_changed_cold_owner_and_changes_between_observations(self):
        self.after["owner_sha256"] = "0" * 64
        with self.assertRaises(BuildControlError):
            self.confirm()
        self.after["owner_sha256"] = "9" * 64
        first = copy.deepcopy(self.after)
        self.cold.side_effect = [first, dict(first, ledger={"reservation_count": 1})]
        with self.assertRaises(BuildControlError):
            self.confirm()
        self.assertEqual(self.publish_count, 0)


if __name__ == "__main__":
    unittest.main()
