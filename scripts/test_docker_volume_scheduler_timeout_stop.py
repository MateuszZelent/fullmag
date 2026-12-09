"""Lifecycle boundaries for a first-start scheduler timeout in a fresh DEV group."""
from contextlib import redirect_stderr
from io import StringIO
from pathlib import Path
from types import SimpleNamespace
import unittest

import docker_dev
import docker_volume_empty_api_abort as lifecycle
from docker_build_control import BuildControlError


class SchedulerTimeoutOptions(unittest.TestCase):
    def setUp(self):
        self.token = "8" * 32
        self.sha = "a" * 64
        self.fields = dict(scheduler_timeout_stop=self.token, scheduler_timeout_stop_sha256=self.sha,
                           fresh_state=True)

    def test_stop_cli_requires_one_mode_and_exact_development_pins(self):
        argv = ["stop-scheduler-timeout-volume", "--attempt", self.token, "--config-sha256", self.sha,
                "--port", "3242", "--source-root", "/checkout"]
        parser = docker_dev._parser()
        with redirect_stderr(StringIO()), self.assertRaises(SystemExit):
            parser.parse_args(argv)
        args = parser.parse_args(argv + ["--preview"])
        self.assertTrue(args.preview)
        self.assertEqual(lifecycle.stop_profile(args).phase, "stop-scheduler-timeout")

    def test_fresh_archival_requires_both_pins_and_preserves_old_drained_retirement(self):
        args = SimpleNamespace(**self.fields)
        self.assertEqual(lifecycle.fresh_pin(args, recreate_services=True, retire_only=True),
                         (self.token, self.sha))
        for key, value in (("scheduler_timeout_stop", None), ("scheduler_timeout_stop_sha256", None),
                           ("scheduler_timeout_stop_sha256", "0"), ("fresh_state", False),
                           ("script", "simulate.py"), ("recovery_authorization", "some-owner"),
                           ("helper_source_root", "/other"), ("empty_api_abort_stop", self.token),
                           ("prepared_quarantine_sha256", self.sha), ("native_contract", ["another"]),
                           ("migrate_host_capacity", True)):
            with self.subTest(key=key):
                altered = SimpleNamespace(**{**self.fields, key: value})
                with self.assertRaises(BuildControlError):
                    lifecycle.fresh_pin(altered, recreate_services=True, retire_only=True)
        for kwargs in (dict(recreate_services=False), dict(recreate_services=True),
                       dict(recreate_services=True, retire_only=True, refresh_frontend_service=True)):
            with self.subTest(kwargs=kwargs), self.assertRaises(BuildControlError):
                lifecycle.fresh_pin(args, **kwargs)
        ordinary = SimpleNamespace(empty_api_abort_stop=self.token, empty_api_abort_stop_sha256=self.sha,
                                   fresh_state=True)
        with self.assertRaises(BuildControlError):
            lifecycle.fresh_pin(ordinary, recreate_services=True, retire_only=True)

    def test_confirmation_does_not_send_another_stop_or_start_a_new_lease(self):
        from contextlib import ExitStack
        from unittest import mock
        from test_docker_volume_empty_api_abort import Control, IMAGE
        parser = docker_dev._parser()
        args = parser.parse_args(["stop-scheduler-timeout-volume", "--attempt", self.token,
                                  "--config-sha256", self.sha, "--port", "3242", "--source-root", "/source",
                                  "--confirm-stopped", "b" * 32])
        with self.assertRaises(BuildControlError):
            lifecycle.stop(args)
        args.expected_plan_sha256 = self.sha
        control = Control()
        with ExitStack() as stack:
            for patch in (
                mock.patch("docker_dev_host.require_host"),
                mock.patch("docker_dev._select_source", return_value=(Path("/source"), {})),
                mock.patch("docker_dev._compose_identity", return_value=control.identity),
                mock.patch("docker_build_control.BuildControl", return_value=control),
                mock.patch("docker_build_control.toolchain_configuration", return_value={"services": {
                    "fem-gpu-toolchain": {"build": {"args": {"FULLMAG_CUDA_BASE_IMAGE": IMAGE}}}}}),
                mock.patch.object(control, "prepare", side_effect=AssertionError("unexpected new lease")),
                mock.patch.object(control, "operation", side_effect=AssertionError("unexpected operation")),
            ):
                stack.enter_context(patch)
            docker = stack.enter_context(mock.patch("docker_build_control.docker_capture",
                                        return_value=SimpleNamespace(returncode=0)))
            confirm = stack.enter_context(mock.patch("docker_volume_scheduler_timeout_confirm.confirm_stopped",
                                         return_value={"state": "stopped-confirmed"}))
            self.assertEqual(lifecycle.stop(args), {"state": "stopped-confirmed"})
            confirm.assert_called_once_with(control, args, Path("/source"))
            docker.assert_called_once_with("volume", "inspect", control.volume, allow_failure=True)

    def test_mixing_an_ownerless_terminal_with_a_scheduler_archive_is_refused(self):
        from test_docker_volume_empty_api_abort import FreshProof
        old = FreshProof()
        old.setUp()
        old.args.scheduler_timeout_stop = old.token
        old.args.scheduler_timeout_stop_sha256 = old.pin[1]
        new_root = "stop-scheduler-timeout/attempts/" + old.token + "/"
        for name in ("receipt.json", "terminal.json", "after.json", "stopped-services.json", "plan.json"):
            old.control.records[new_root + name] = old.control.records[old.root + name]
        with self.assertRaises(BuildControlError):
            lifecycle.validate_fresh(old.control, old.args, old.selected, old.actual, old.pin)

    def test_scheduler_stop_receipt_cannot_reuse_ownerless_phase(self):
        profile = lifecycle.stop_profile(SimpleNamespace(**self.fields))
        self.assertEqual(profile.phase, "stop-scheduler-timeout")
        self.assertEqual(profile.owner_state, "failed")
        self.assertNotEqual(profile.plan_schema, lifecycle.SCHEMA)
        self.assertEqual(lifecycle.stop_profile(SimpleNamespace()).phase, lifecycle.PHASE)


class SchedulerTimeoutBindings(unittest.TestCase):
    def setUp(self):
        from bootstrap_docker_toolchain import control_volume_name
        from docker_group_ledger import profile
        from docker_group_storage import owner_manifest
        from test_docker_volume_empty_api_abort import Control, IMAGE
        self.control = Control()
        self.control.project = "fullmag-worktree-scheduler-test"
        self.control.volume = control_volume_name(self.control.project)
        self.control.subpath = lambda path: path
        self.path = Path(__file__).resolve().parents[1]
        self.control.identity = dict(project_name=self.control.project, source_root=str(self.path),
                                     project_id="app", worktree_id="scheduler-test")
        layout = profile("c" * 64, self.control.project, self.control.volume, IMAGE, ledger_subpath="private/ledger")
        self.doc = {"name": self.control.project, "services": {"backend": {
            **layout["backend"], "command": ["start", "--native-contract", "some-branch-contract"]}},
            "volumes": {"group-ledger": layout["compose_volume"]}}
        self.process = {"error": "cause from process-failure and native launcher"}
        self.root = "development/attempts/" + "a" * 32
        self.pins = {"build_commit": "6" * 40, "source_snapshot_sha256": "b" * 64}
        self.previous = {"inputs": {"image_id": IMAGE, "native_contracts": ["some-branch-contract"]},
                         "private_group_storage": "group-volume-v1", "ledger_profile": "group-ledger-v1",
                         "ui_mode": "gui", "backend_container": "1" * 64, "frontend_container": "2" * 64,
                         "backend_started_at": "start", "worker_cgroup": {"schema": "fullmag.worker-cgroup-ready.v1",
                             "container_id": "1" * 64, "state": "ready", "compose_project": self.control.project,
                             "image_id": IMAGE}, "error": "Runtime admission failed; services retained: " + self.process["error"]}
        self.control.write(self.root + "/private-group-storage.json", owner_manifest(self.control, self.path))
        self.ledger = {"profile": "group-ledger-v1", "volume_name": self.control.volume,
                       "compose_project": self.control.project, "daemon_id_sha256": "c" * 64,
                       "host_id": layout["environment"]["FULLMAG_GROUP_LEDGER_HOST_ID"]}
        self.control.write(self.root + "/group-ledger.json", {**self.ledger, "schema": "fullmag.docker-group-ledger.v1"})
        self.attest = {**self.ledger, "schema": "fullmag.docker-group-ledger-attestation.v1",
                       "backend_container_id": "1" * 64, "mount_target": "/host-ledger",
                       "ledger_root": "/host-ledger/ledger", "ledger_subpath": "private/ledger",
                       "backend_verification": "PASS"}
        self.control.write(self.root + "/group-ledger-attestation.json", self.attest)
        self.ready = {"backend_container_id": "1" * 64, "backend_started_at": "start",
                      "error": self.previous["error"]}
        self.control.write(self.root + "/readiness-failure.json", self.ready)
        self.control.write("runtime-control/runtime-service/docker-all.json", {"config": "original"})
        self.control.write(lifecycle.PROCESS_RELATIVE, self.process)

    def verify(self):
        # The guest proof has separate producer-format and live/offline tests.
        from unittest.mock import patch
        import docker_volume_scheduler_timeout_stop as scheduler
        with patch("docker_volume_scheduler_timeout_probe.process_contract", return_value=self.pins):
            return scheduler.development_records(self.control, self.path, self.root,
                                                self.previous, self.doc, self.process)

    def test_exact_fresh_generation_binds_live_process_and_config(self):
        import docker_volume_scheduler_timeout_stop as scheduler
        records = self.verify()
        sample = {**self.pins, "config_sha256": records["runtime_config_sha256"],
                  "process_sha256": lifecycle.sha(self.control.records[lifecycle.PROCESS_RELATIVE])}
        scheduler.bind_guest(self.control, records, sample)
        for key in sample:
            with self.subTest(key=key), self.assertRaises(BuildControlError):
                scheduler.bind_guest(self.control, records, {**sample, key: "foreign"})

    def test_wrong_service_ledger_and_pending_activation_are_ineligible(self):
        for name, row, field in (("readiness-failure", self.ready, "backend_started_at"),
                                 ("readiness-failure", self.ready, "error"),
                                 ("group-ledger-attestation", self.attest, "ledger_subpath"),
                                 ("group-ledger-attestation", self.attest, "volume_name")):
            path = self.root + "/" + name + ".json"
            self.control.write(path, {**row, field: "foreign"})
            with self.subTest(field=field), self.assertRaises(BuildControlError):
                self.verify()
            self.control.write(path, row)
        self.control.write("activation/unresolved.json", {})
        with self.assertRaises(BuildControlError):
            self.verify()
        del self.control.records["activation/unresolved.json"]
        for key in ("FULLMAG_CONTAINER_RECOVERY_AUTHORIZATION", "FULLMAG_ACCEPTED_REATTACH_REQUEST",
                    "FULLMAG_STARTUP_ENABLED"):
            self.doc["services"]["backend"]["environment"][key] = "1"
            with self.subTest(key=key), self.assertRaises(BuildControlError):
                self.verify()
            del self.doc["services"]["backend"]["environment"][key]

    def test_archive_preserves_branch_contract_without_enabling_it_for_execution(self):
        from docker_volume_dev import _native_contracts
        from docker_volume_scheduler_timeout_stop import archive_contracts
        self.assertEqual(archive_contracts(self.previous, self.doc), ("some-branch-contract",))
        with self.assertRaises(BuildControlError):
            _native_contracts(["some-branch-contract"])
        for command in (["start", "--native-contract", "other"], ["start", "--native-contract"],
                        ["start", "--native-contract=some-branch-contract"], ["start"],
                        ["start", "--native-contract", "some-branch-contract", "--native-contract", "another"]):
            self.doc["services"]["backend"]["command"] = command
            with self.subTest(command=command), self.assertRaises(BuildControlError):
                archive_contracts(self.previous, self.doc)


class SchedulerStopLifecycle(unittest.TestCase):
    def test_apply_stops_pinned_diagnostic_pair_without_forcing_and_records_failed_owner(self):
        import contextlib
        import json
        from unittest import mock
        from test_docker_volume_empty_api_abort import Control, IMAGE, services
        control = Control()
        args = SimpleNamespace(action="stop-scheduler-timeout-volume", attempt="a" * 32, config_sha256="b" * 64,
                               source_root="/source", repo_root="/tmp", apply=True, preview=False, port=12345)
        scope = lifecycle._scope(control, args, Path("/source"))
        records = {"process_failure_sha256": "9" * 64}
        body = {"schema": lifecycle.StopProfile.SCHEDULER_TIMEOUT.plan_schema, "scope": scope, "image_id": IMAGE,
                **records, "guest": {"process_sha256": "9" * 64},
                "services": {name: lifecycle.service_pin(row) for name, row in services().items()}}
        args.expected_plan_sha256 = lifecycle.sha(lifecycle.canonical(body))
        plan = {**body, "plan_sha256": args.expected_plan_sha256}
        stopped = services(stopped=True)
        for row in stopped.values():
            row.update(RestartCount=0)
            row["State"].update(Status="exited", FinishedAt="original-finish")
        expected_stop = ("stop", "--time", "-1", "1" * 64, "2" * 64)
        calls = []

        def docker(*argv, **kwargs):
            calls.append(argv)
            if argv[:2] == ("volume", "inspect"):
                return SimpleNamespace(returncode=0)
            if argv == expected_stop:
                return SimpleNamespace(returncode=0)
            if argv == ("inspect", "1" * 64, "2" * 64):
                return SimpleNamespace(stdout=json.dumps(list(stopped.values())).encode())
            self.fail(argv)

        with contextlib.ExitStack() as stack:
            for patch in (
                mock.patch("docker_dev_host.require_host"),
                mock.patch("docker_dev._select_source", return_value=(Path("/source"), {})),
                mock.patch("docker_dev._compose_identity", return_value=control.identity),
                mock.patch("docker_build_control.BuildControl", return_value=control),
                mock.patch("docker_build_control.toolchain_configuration", return_value={"services": {
                    "fem-gpu-toolchain": {"build": {"args": {"FULLMAG_CUDA_BASE_IMAGE": IMAGE}}}}}),
                mock.patch("docker_build_control.docker_capture", side_effect=docker),
                mock.patch("docker_volume_unclaimed_cancellation._publish_immutable",
                           side_effect=lambda c, name, raw: c.records.__setitem__(name, raw)),
                mock.patch.object(lifecycle, "_assert_consumers"),
                mock.patch.object(lifecycle, "_plan", return_value=(plan, services(), {})),
                mock.patch("docker_volume_stop_unadmitted._preflight_terminal_process_receipt"),
                mock.patch.object(lifecycle.StopProfile, "observe", return_value={"stopped": True}),
                mock.patch.object(lifecycle.StopProfile, "verify_transition"),
            ):
                stack.enter_context(patch)
            result = lifecycle.stop(args)
            stack.enter_context(mock.patch.object(lifecycle, "_development", return_value=({}, {}, records)))
            pin = (result["stop_attempt"], result["stop_terminal_sha256"])
            archive = lifecycle.validate_fresh(control, args, Path("/source"), stopped, pin)
            self.assertEqual(archive["schema"], lifecycle.StopProfile.SCHEDULER_TIMEOUT.archive_schema)
            self.assertEqual(archive["native_owner"], "failed")
            stopped["backend"]["State"]["FinishedAt"] = "different-finish"
            with self.assertRaises(BuildControlError):
                lifecycle.validate_fresh(control, args, Path("/source"), stopped, pin)
        self.assertEqual(calls.count(expected_stop), 1)
        self.assertEqual(result["native_owner"], "failed")
        self.assertEqual(result["process_outcome"], "shutdown_unknown")
        receipt = control.last_operation["receipt"]
        intent_raw = control.records[control.last_operation["root"] + "/stop-intent.json"]
        self.assertEqual(receipt["stop_intent_sha256"], lifecycle.sha(intent_raw))
        self.assertEqual(lifecycle.decode(intent_raw)["services"], {"backend": "1" * 64, "frontend": "2" * 64})
        self.assertTrue(receipt["scheduler_timeout_stopped"])
        self.assertNotIn("empty_api_abort_stopped", receipt)
        self.assertEqual(receipt["phase"], "stop-scheduler-timeout")


if __name__ == "__main__":
    unittest.main()
