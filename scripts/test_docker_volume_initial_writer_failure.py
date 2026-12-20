"""Cold pre-Ready diagnostics after the API acquired the initial ledger writer."""
from __future__ import annotations

import json
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest import mock

import docker_dev
import docker_volume_empty_api_abort as lifecycle
import docker_volume_scheduler_timeout_probe as probe
import docker_volume_scheduler_timeout_stop as scheduler
from docker_build_control import BuildControlError
from test_docker_volume_empty_api_abort import Control, IMAGE, services
from test_docker_volume_scheduler_timeout_probe import COMMIT, SNAPSHOT, phase_log, process


RESUME = "e" * 32
TOPOLOGY = "b" * 64


class InitialWriterEvidence(unittest.TestCase):
    def setUp(self):
        self.identity = probe.process_contract(process())
        self.config = {"target_id": "docker-all", "host_execution": {"policy": {"topology_sha256": TOPOLOGY}}}
        self.owner = {"schema_version": "runtime_service_owner.v1", "state": "failed", "protocol": "stdin-v1",
                      "target_id": "docker-all", "build_commit": COMMIT, "build_snapshot": SNAPSHOT,
                      "pid": 99, "owner_token": "da78315e-4450-450b-8169-bf63f0e2f30d", "children": [
                          {"role": role, "status": "exited_failure", "pid": pid}
                          for role, pid in (("compute", 100), ("preparation", 101))]}
        lines = phase_log().splitlines()[:5]
        lines += [b'{"elapsed_ms":18343,"event":"compute_node_sample_timing","ledger_read_ms":8047,'
                  b'"ledger_write_ms":0,"outcome":"failed","probe_ms":2143,"writer_wait_and_retry_ms":8152}',
                  ("native runtime service failed: initial compute-node sample is required before releasing host "
                   "schedulers: compute-node sample rejected: observed_inventory=" + TOPOLOGY +
                   ", expected_inventory=" + TOPOLOGY + ", cpu_topology_matches_previous=Some(true), "
                   "allowed_cpu_ids=Some({0, 1}), cpu_quota=Some(Limited { capacity_millis: 3000 }), "
                   "gpu_inventory=[]: session store writer is busy: root=`/host-ledger/ledger`, conflict=native descriptor, "
                   "observed_owner_pid=72, observed_owner_acquired_at=2026-12-19 14:52:47.356682410 UTC, "
                   "observed_owner_released=false: session store writer is busy").encode()]
        self.raw = b"\n".join(lines) + b"\n"
        self.logs = {}
        for child in self.owner["children"]:
            role = child["role"]
            event = dict(event="boot", generation=None, git_commit=COMMIT, owner_token=self.owner["owner_token"],
                         pid=child["pid"], pool_id=None, protocol="stdin-v1", role=role,
                         schema_version="scheduler_owner_event.v1", source_snapshot_sha256=SNAPSHOT)
            self.logs[role + ".stdout.jsonl"] = json.dumps(event).encode() + b"\n"
            prefix = "task" if role == "compute" else "FEM preparation"
            self.logs[role + ".stderr.log"] = (
                f"accepted {prefix} scheduler failed: wait for runtime service admission release: "
                "failed to fill whole buffer\n").encode()

    def validate(self, raw=None):
        return probe._validate_initial_writer_failure(self.raw if raw is None else raw,
                                                      self.config, self.identity, self.owner, self.logs)

    def test_only_the_original_api_writer_before_release_is_eligible(self):
        self.validate()
        with self.assertRaises(BuildControlError):
            probe._validate_launcher(self.raw, 60)
        with self.assertRaises(BuildControlError):
            probe._owner_pids(self.owner, self.identity, self.config)
        self.assertEqual(probe._owner_pids(self.owner, self.identity, self.config,
                                           initial_writer=True), [99, 100, 101])
        for raw in (phase_log(), self.raw + b"extra\n",
                    self.raw.replace(b"owner_pid=72", b"owner_pid=99"),
                    self.raw.replace(b"initial_sample", b"release"),
                    self.raw.replace(b"expected_inventory=b", b"expected_inventory=c"),
                    self.raw.replace(b"ledger_write_ms\":0", b"ledger_write_ms\":10"),
                    self.raw.replace(b"released=false", b"released=true"),
                    self.raw.replace(b"/host-ledger", b"/other-ledger")):
            with self.subTest(raw=raw[-180:]), self.assertRaises(BuildControlError):
                self.validate(raw)

    def test_no_scheduler_may_have_entered_ready_or_belong_to_another_owner(self):
        for key, raw in list(self.logs.items()):
            for change in (raw + b'{"event":"ready"}\n', b"", raw.replace(b"boot", b"ready")
                           if b"boot" in raw else raw.replace(b"release", b"gate")):
                self.logs[key] = change
                with self.subTest(key=key), self.assertRaises(BuildControlError):
                    self.validate()
                self.logs[key] = raw
        self.owner["children"][0]["status"] = "exited_success"
        with self.assertRaises(BuildControlError):
            probe._owner_pids(self.owner, self.identity, self.config, initial_writer=True)

    def test_writer_stop_has_distinct_cold_proof_and_rejects_an_ordinary_timeout(self):
        control, root = Control(), "stop-scheduler-timeout/attempts/" + "c" * 32 + "/"
        actual = services(stopped=True)
        for row in actual.values():
            row.update(RestartCount=0)
            row["State"].update(Status="exited", FinishedAt="original-finish")
        before = {"schema": probe.WRITER_SCHEMA, "image_id": IMAGE, "process": process(),
                  "process_sha256": "1" * 64, "runtime_status": {"reason": "owner_failed"}, "stopped": False}
        after = dict(before, process=dict(process(), state="shutdown_unknown", api_exit_code=0,
                                          shutdown_error=probe.SHUTDOWN),
                     process_sha256="2" * 64, runtime_status=None, stopped=True)
        plan = {"scope": {"initial_sample_writer_resume": RESUME}, "guest": before, "image_id": IMAGE,
                "services": {name: lifecycle.service_pin(row) for name, row in actual.items()}}
        control.write(root + "after.json", after)
        control.write(root + "stopped-services.json", actual)
        stop = {"after_sha256": lifecycle.sha(control.records[root + "after.json"]),
                "stopped_services_sha256": lifecycle.sha(control.records[root + "stopped-services.json"])}
        profile = lifecycle.StopProfile.SCHEDULER_TIMEOUT
        with mock.patch.object(probe, "probe", return_value=after) as cold:
            lifecycle._validate_stopped_evidence(control, root, stop, plan, actual, profile)
            cold.assert_called_once_with(control, actual["backend"], stopped=True, initial_writer=True)
            with self.assertRaises(BuildControlError):
                lifecycle._validate_stopped_evidence(control, root, stop, dict(plan, scope={}), actual, profile)
            with self.assertRaises(BuildControlError):
                profile.verify_transition(dict(before, schema=probe.SCHEMA), dict(after, schema=probe.SCHEMA),
                                          IMAGE, initial_writer=True)


class ResumedFrontendEvidence(unittest.TestCase):
    def setUp(self):
        self.control = Control()
        self.previous = dict(schema="fullmag.docker-build-operation.v1", attempt="a" * 32,
                             inputs={"source_root": "/source", "image_id": IMAGE, "ui_mode": "gui"},
                             phase="development", state="failed-confirmed", compose_project="project",
                             control_volume="volume", config_sha256="b" * 64, backend_container="1" * 64,
                             frontend_container="2" * 64, worker_cgroup={"pid": 7}, backend_started_at="backend",
                             frontend_started_at="first", state_root="/state", error="same failure",
                             ui_mode="gui", private_group_storage="group-volume-v1", storage_profile="linux-native-v1")
        self.resume = dict(self.previous, phase="resume", attempt=RESUME, frontend_started_at="second",
                           worker_cgroup_helper={"state": "reused-live-incarnation"},
                           storage_delegation_reused=True,
                           inputs=dict(self.previous["inputs"], attempt=self.previous["attempt"],
                                       config_sha256=self.previous["config_sha256"]))
        self.root = "resume/attempts/" + RESUME + "/"
        self.control.write(self.root + "process-failure.json", process())
        self.control.write(self.root + "readiness-failure.json", {"failed": True})

    def verify(self, record):
        for name in ("resume/current.json", self.root + "receipt.json", self.root + "terminal.json"):
            self.control.write(name, record)
        return scheduler.frontend_resume(self.control, RESUME, self.previous,
                                         self.control.records[self.root + "process-failure.json"],
                                         lifecycle.sha(self.control.records[self.root + "readiness-failure.json"]))

    def test_link_must_prove_only_the_frontend_started_again(self):
        self.assertEqual(self.verify(self.resume)["frontend_started_at"], "second")
        for key, value in (("state", "succeeded"), ("frontend_started_at", "first"),
                           ("worker_cgroup", {"pid": 99}), ("backend_started_at", "other"),
                           ("frontend_container", "3" * 64), ("backend_container", "4" * 64),
                           ("config_sha256", "9" * 64), ("error", "another failure"),
                           ("inputs", dict(self.resume["inputs"], attempt="c" * 32)),
                           ("worker_cgroup_helper", {"state": "not-reused"})):
            with self.subTest(key=key), self.assertRaises(BuildControlError):
                self.verify(dict(self.resume, **{key: value}))
        self.verify(self.resume)
        with self.assertRaises(BuildControlError):
            scheduler.frontend_resume(self.control, RESUME, self.previous, b"other", "0" * 64)
        self.control.write("resume/current.json", dict(self.resume, attempt="9" * 32))
        with self.assertRaises(BuildControlError):
            scheduler.frontend_resume(self.control, RESUME, self.previous,
                                      self.control.records[self.root + "process-failure.json"],
                                      lifecycle.sha(self.control.records[self.root + "readiness-failure.json"]))

    def test_stop_and_archive_both_require_the_same_explicit_variant(self):
        common = ["--attempt", "a" * 32, "--config-sha256", "b" * 64, "--source-root", "/source",
                  "--port", "3479", "--initial-sample-writer-resume", RESUME]
        for action in (["stop-scheduler-timeout-volume", "--preview"],
                       ["recreate-volume", "--fresh-state", "--retire-only",
                        "--scheduler-timeout-stop", "d" * 32, "--scheduler-timeout-stop-sha256", "f" * 64]):
            args = docker_dev._parser().parse_args(action + common)
            expected = lifecycle._scope(self.control, args, Path("/source"))
            self.assertEqual(expected["initial_sample_writer_resume"], RESUME)
            args.initial_sample_writer_resume = None
            self.assertNotEqual(lifecycle._scope(self.control, args, Path("/source")), expected)
        with self.assertRaises(BuildControlError):
            lifecycle.stop_profile(SimpleNamespace(initial_sample_writer_resume=RESUME))


if __name__ == "__main__":
    unittest.main()
