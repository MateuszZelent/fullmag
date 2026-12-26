import copy
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

from docker_build_control import BuildControlError, canonical
from docker_volume_idle_restart_interrupted import SCHEMA, validate_restart
from docker_volume_reconcile import commit_script


class InterruptedIdleRestartTests(unittest.TestCase):
    def setUp(self):
        self.token = "1" * 32
        backend = "a" * 64
        frontend = "b" * 64
        self.scope = dict(token=self.token, project="project", volume="control", source="/source")
        self.previous = dict(
            state="succeeded", attempt="2" * 32, compose_project="project", control_volume="control",
            config_sha256="c" * 64, state_root="/state", ledger_profile="group-ledger-v1",
            backend_container=backend, frontend_container=frontend,
            backend_started_at="2026-11-23T18:01:00Z", frontend_started_at="2026-11-23T18:01:01Z",
        )
        self.receipt = {
            **self.previous,
            "schema": "fullmag.docker-build-operation.v1", "phase": "iteration",
            "state": "restarting-idle-backend", "attempt": self.token,
            "helper_container": "fullmag-control-" + self.token,
            "inputs": {"attempt": self.previous["attempt"], "source_root": "/source", "config_sha256": "c" * 64},
            "backend_started_at": "2026-11-23T18:02:00Z", "frontend_started_at": "2026-11-23T18:02:01Z",
        }
        self.drain = {
            "schema": "fullmag.docker-idle-restart-drain.v1", "backend_container_id": backend,
            "process_receipt_sha256": "d" * 64,
            "process_receipt": {
                "schema": "fullmag.docker-process-tree.v1", "state": "drained", "api_exit_code": -15,
                "terminal_service_owner": {"state": "drained"},
            },
        }
        raw = (json.dumps(self.drain["process_receipt"], sort_keys=True, separators=(",", ":")) + "\n").encode()
        self.drain["process_receipt_sha256"] = hashlib.sha256(raw).hexdigest()

    def _stopped(self):
        image = "sha256:" + "e" * 64
        receipt = self.receipt
        receipt.update(state="outcome-unknown-resources-retained",
                       error="Backend termination is not confirmed graceful; restart withheld",
                       started_at=1795457220, finished_at=1795457245, backend_volumes={"build": "control"},
                       frontend_volume="control")
        receipt["inputs"].update(image_id=image)
        self.previous.update(phase="development", schema=receipt["schema"],
                             backend_volumes={"build": "control"}, frontend_volume="control")
        verified = {**receipt, "attempt": "3" * 32, "state": "succeeded", "finished_at": 1795457210,
                    "source_commit": "a" * 40, "source_snapshot_sha256": "b" * 64}
        actual = {}
        for service in ("backend", "frontend"):
            actual[service] = dict(Id=receipt[service + "_container"], Image=image, State=dict(
                StartedAt=receipt[service + "_started_at"], Status="exited", Pid=0, Error="",
                ExitCode=0, Running=False, Restarting=False, Paused=False, Dead=False, OOMKilled=service == "backend",
                FinishedAt="2026-11-23T18:07:20Z" if service == "backend" else "2026-11-23T18:07:03Z"))
        pre = dict(schema="fullmag.docker-terminal-session-drain-preflight.v1", api_instance_id="api",
                   session_id="s", run=dict(session_id="s", status="failed", run_id="run"),
                   runtime_service=dict(state="ready"), compute_queue=dict(items=[]))
        receipt["terminal_session_preflight_sha256"] = hashlib.sha256(canonical(pre)).hexdigest()
        process = copy.deepcopy(self.drain["process_receipt"])
        process.update(api_instance_id="api")
        process["terminal_service_owner"].update(build_commit="a" * 40, build_snapshot="b" * 64,
            heartbeat_at="2026-11-23T18:07:19Z", children=[dict(role=role, status="exited_success")
                                                       for role in ("preparation", "compute")])
        return (receipt, self.previous, verified, actual, pre, process)

    def test_stopped_oom_is_a_failure_only_with_a_bound_drain(self):
        import docker_volume_idle_restart_interrupted as restart
        args = self._stopped()
        restart.validate_stopped_drain(*args, **self.scope)
        with self.assertRaises(BuildControlError):
            validate_restart(args[0], args[1], self.drain, **self.scope)

    def test_rejects_stale_drain_or_unfinished_service(self):
        import docker_volume_idle_restart_interrupted as restart
        original = self._stopped()
        for index, path, value in [
            (0, "api_quiescence_intent_sha256", "d" * 64), (0, "state", "restarting-idle-backend"),
            (0, "error", "different"), (1, "state", "failed-confirmed"),
            (2, "frontend_started_at", "different"), (2, "inputs.image_id", "different"),
            (3, "backend.State.OOMKilled", False), (3, "backend.State.ExitCode", 137),
            (3, "frontend.State.OOMKilled", True), (3, "frontend.State.Running", True),
            (3, "backend.Id", "0" * 64), (3, "backend.State.StartedAt", "different"),
            (4, "run.status", "running"), (4, "compute_queue.items", [{}]),
            (5, "api_exit_code", 137), (5, "api_instance_id", "new"),
            (5, "terminal_service_owner.heartbeat_at", "2026-11-23T18:06:59Z"),
            (5, "terminal_service_owner.children", []), (5, "terminal_service_owner.build_snapshot", "c" * 64),
            (5, "terminal_service_owner.state", "ready"),
        ]:
            args = [copy.deepcopy(item) for item in original]
            entry = args[index]
            *keys, key = path.split(".")
            for part in keys:
                entry = entry[part]
            entry[key] = value
            if index == 4:
                args[0]["terminal_session_preflight_sha256"] = hashlib.sha256(canonical(args[4])).hexdigest()
            with self.subTest(path=path), self.assertRaises(BuildControlError):
                restart.validate_stopped_drain(*args, **self.scope)

    def test_partial_stop_publication_resumes_only_the_exact_prepared_failure(self):
        from docker_volume_idle_restart_interrupted import prepare_stopped_failure, validate_stop_journal
        original = canonical(self._stopped()[0]) + b"\n"
        verified = b'{"state":"succeeded"}\n'
        proof = dict(stopped_before_restart={"process_sha256": "f" * 64},
                     verified_sha256=hashlib.sha256(verified).hexdigest(),
                     receipt_sha256=hashlib.sha256(original).hexdigest(), attempt=self.token)
        result = prepare_stopped_failure(original, proof)
        self.assertEqual(json.loads(result)["state"], "failed-confirmed")
        self.assertEqual(prepare_stopped_failure(original, proof), result)
        for receipt, pointer in ((original, verified), (result, verified), (result, result)):
            validate_stop_journal(receipt, pointer, original, result, proof, result)
        for receipt, pointer, journal in ((result, verified, None), (result, result, result + b" "),
                                          (result + b" ", result, result), (original, result, result),
                                          (result, b"other", result)):
            with self.assertRaises(BuildControlError):
                validate_stop_journal(receipt, pointer, original, result, proof, journal)

    def test_partial_publication_requires_exact_fenced_failure(self):
        from types import SimpleNamespace
        from docker_volume_idle_restart_interrupted import diagnostic_binding
        process = {"state": "failed_outcome_retained", "api_diagnostic_only": True, "error": "lost owner"}
        records = {
            "process-failure.json": canonical(process) + b"\n",
            "readiness-failure.json": canonical({
                "backend_container_id": self.receipt["backend_container"],
                "backend_started_at": self.receipt["backend_started_at"],
                "error": "Runtime admission failed; services retained: lost owner",
            }),
            "backend-build-receipt.json": b"build",
            "provenance.json": b"provenance",
            "handoff-log.json": b"log",
        }
        def bind():
            return diagnostic_binding(
                SimpleNamespace(read_bytes=lambda path: records[path.split("/")[-1]]),
                "iteration/attempts/" + self.token, self.receipt, expected,
            )
        expected = hashlib.sha256(records["process-failure.json"]).hexdigest()
        proof = bind()
        self.assertEqual(proof["process_sha256"], expected)
        records["handoff-log.json"] += b"changed"
        self.assertNotEqual(proof, bind())
        with self.assertRaises(BuildControlError):
            records["process-failure.json"] += b" "
            bind()
        records["process-failure.json"] = canonical(process) + b"\n"
        with self.assertRaises(BuildControlError):
            self.receipt["backend_started_at"] += ".changed"
            bind()
        self.receipt["backend_started_at"] = self.receipt["backend_started_at"].removesuffix(".changed")
        process["api_diagnostic_only"] = False
        records["process-failure.json"] = canonical(process) + b"\n"
        expected = hashlib.sha256(records["process-failure.json"]).hexdigest()
        with self.assertRaises(BuildControlError):
            bind()

    def test_requires_original_graceful_drain_and_two_new_service_incarnations(self):
        validate_restart(self.receipt, self.previous, self.drain, **self.scope)
        for key, value in {
            "frontend_started_at": self.previous["frontend_started_at"],
            "backend_container": "f" * 64,
            "saved_authoring_restore_required": True,
            "api_quiescence_intent_sha256": "e" * 64,
        }.items():
            with self.subTest(key=key), self.assertRaises(BuildControlError):
                validate_restart({**self.receipt, key: value}, self.previous, self.drain, **self.scope)
        for field, value in (("api_exit_code", 1), ("api_pid", 42)):
            drain = copy.deepcopy(self.drain)
            drain["process_receipt"][field] = value
            with self.subTest(field=field), self.assertRaises(BuildControlError):
                validate_restart(self.receipt, self.previous, drain, **self.scope)

    def test_failed_development_requires_the_exact_successful_resume_chain(self):
        from test_docker_volume_offline_reconcile import MemoryControl

        document = {"name": "project"}
        config = hashlib.sha256(canonical(document)).hexdigest()
        image = "sha256:" + "e" * 64
        inputs = {"source_root": "/source", "source_worktree_id": "task", "image_id": image}
        parent = {**self.previous, "phase": "development", "state": "failed-confirmed",
                  "schema": self.receipt["schema"], "inputs": inputs, "backend_volumes": {"build": "control"},
                  "frontend_volume": "control"}
        del parent["config_sha256"]
        self.receipt["inputs"].update(config_sha256=config, image_id=image)
        resume = {**parent, "phase": "resume", "state": "succeeded", "config_sha256": config,
                  "inputs": self.receipt["inputs"], "attempt": "3" * 32,
                  "backend_started_at": "2026-11-23T18:01:30Z"}
        dev_root = "development/attempts/" + parent["attempt"]
        resume_root = "resume/attempts/" + resume["attempt"]
        parent_raw = canonical(parent) + b"\n"
        resume_raw = canonical(resume) + b"\n"
        records = {dev_root + "/compose.json": canonical(document) + b"\n",
                   "development/current.json": parent_raw, dev_root + "/receipt.json": parent_raw,
                   dev_root + "/terminal.json": parent_raw, "resume/verified.json": resume_raw,
                   resume_root + "/receipt.json": resume_raw, resume_root + "/terminal.json": resume_raw}
        control = MemoryControl(records)
        control.project, control.volume, control.identity = "project", "control", {"worktree_id": "task"}

        def validate():
            return validate_restart(self.receipt, parent, self.drain, control=control, **self.scope)

        self.assertEqual(validate(), hashlib.sha256(resume_raw).hexdigest())
        for path in records:
            with self.subTest(path=path), self.assertRaises(BuildControlError):
                control.records = {**records, path: records[path] + b" "}
                if path.endswith("compose.json"):
                    control.records[path] = canonical({**document, "changed": True})
                validate()
        for change in ({"state": "failed-confirmed"}, {"backend_container": "f" * 64},
                       {"frontend_started_at": "2026-11-23T18:00:59Z"},
                       {"backend_started_at": self.receipt["backend_started_at"]},
                       {"inputs": {**resume["inputs"], "attempt": "4" * 32}}):
            with self.subTest(change=change), self.assertRaises(BuildControlError):
                altered = canonical({**resume, **change}) + b"\n"
                control.records = {k: altered if k.startswith("resume/") else v for k, v in records.items()}
                validate()

    @unittest.skipUnless(os.name == "posix" and shutil.which("just"), "Linux DEV recipe")
    def test_idle_recovery_recipe_pins_its_checkout_and_requires_the_preview_for_apply(self):
        root = Path(__file__).resolve().parents[1]
        script = root / "scripts/docker_volume_idle_restart_interrupted.py"
        with tempfile.TemporaryDirectory() as tmp:
            probe = Path(tmp) / "python-probe"
            probe.write_text(f"#!{sys.executable}\nimport json, sys\n"
                             "if sys.argv[1:2] != ['-c']: print(json.dumps(sys.argv[1:]))\n")
            probe.chmod(0o700)

            def run(*args):
                return subprocess.run(
                    ["just", "docker-dev-reconcile-interrupted-idle", *args], cwd=root,
                    env={**os.environ, "FULLMAG_STORAGE_PYTHON": str(probe)},
                    capture_output=True, text=True, timeout=15,
                )

            attempt, receipt, plan = "1" * 32, "2" * 64, "3" * 64
            base = ["-B", str(script), "--source-root", str(root),
                    "--attempt", attempt, "--receipt-sha256", receipt]
            drain = "4" * 64
            for args, tail in [((), []), (("true", plan), ["--apply", "--expected-plan-sha256", plan]),
                               (("false", "", drain), ["--stopped-drain-sha256", drain]),
                               (("true", plan, drain), ["--stopped-drain-sha256", drain, "--apply",
                                                       "--expected-plan-sha256", plan])]:
                result = run(attempt, receipt, *args)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(json.loads(result.stdout), base + tail)
            for args in [(attempt, receipt, "true"), (attempt, receipt, "false", plan),
                         (attempt, receipt, "true", plan[:-1]), (attempt, receipt, "yes", plan),
                         (attempt, receipt, "true", plan, drain[:-1]),
                         (attempt + " extra", receipt), (attempt, receipt + "; echo extra")]:
                with self.subTest(args=args):
                    result = run(*args)
                    self.assertNotEqual(result.returncode, 0)
                    self.assertEqual(result.stdout, "")

    def test_interruption_may_publish_failure_but_cannot_replace_verified_success(self):
        class Control:
            def path(self, name):
                return "/control/" + name

        request = {"schema": SCHEMA, "attempt": self.token, "unknown_receipt_sha256": "a" * 64}
        root = "iteration/attempts/" + self.token
        args = (Control(), root, request, root + "/reconciliation/result", "b" * 64, "a" * 64)
        script = commit_script(*args, publish_verified=False)
        self.assertIn("/terminal.json", script)
        self.assertNotIn("/verified.json", script)
        with self.assertRaises(BuildControlError):
            commit_script(*args, publish_verified=True)
