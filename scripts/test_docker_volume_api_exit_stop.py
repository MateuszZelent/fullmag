import unittest
import os
from pathlib import Path
import subprocess
import tempfile

import docker_volume_api_exit_stop as stop


def ready_owner():
    return {
        "schema_version": "runtime_service_owner.v1",
        "state": "ready",
        "owner_token": "00000000-0000-0000-0000-000000000001",
        "process_start_token": "00000000-0000-0000-0000-000000000002",
        "pid": 11,
        "target_id": "docker-all",
        "children": [
            {"role": "compute", "pid": 12, "status": "running"},
            {"role": "preparation", "pid": 13, "status": "running"},
        ],
    }


def before_receipt():
    return {
        "schema": "fullmag.docker-process-tree.v1",
        "state": "failed_outcome_retained",
        "error": "Fullmag API exited unexpectedly (-6)",
        "api_exit_code": -6,
        "api_pid": 21,
        "api_diagnostic_only": False,
        "runtime_pid": None,
        "accepted_store": "/state/runs/docker-all/session-store",
        "service_owner": ready_owner(),
    }


class ApiExitStopTests(unittest.TestCase):
    def test_only_exact_post_ready_sigabrt_process_receipt_is_admissible(self):
        pin = "a" * 64
        self.assertEqual(stop.validate_pre_stop_receipt(before_receipt(), pin, pin), pin)
        for field, value in (
            ("state", "shutdown_unknown"),
            ("api_exit_code", -9),
            ("api_diagnostic_only", True),
            ("runtime_pid", 22),
            ("error", "Fullmag API exited unexpectedly (-11)"),
        ):
            receipt = before_receipt()
            receipt[field] = value
            with self.subTest(field=field), self.assertRaises(stop.ApiExitStopError):
                stop.validate_pre_stop_receipt(receipt, pin, pin)

    def test_ready_owner_is_required_and_no_terminal_transition_may_preexist(self):
        for change in (None, "failed", "drained"):
            receipt = before_receipt()
            if change is None:
                receipt.pop("service_owner")
            else:
                receipt["service_owner"]["state"] = change
            with self.subTest(change=change), self.assertRaises(stop.ApiExitStopError):
                stop.validate_pre_stop_receipt(receipt, "b" * 64, "b" * 64)
        receipt = before_receipt()
        receipt["terminal_service_owner"] = ready_owner()
        with self.assertRaises(stop.ApiExitStopError):
            stop.validate_pre_stop_receipt(receipt, "b" * 64, "b" * 64)

    def test_drained_receipt_must_prove_same_authenticated_owner_and_exit_one(self):
        before = before_receipt()
        after = dict(before, state="drained", terminal_service_owner={
            **ready_owner(), "state": "drained", "children": [
                {"role": "compute", "pid": 12, "status": "exited_success"},
                {"role": "preparation", "pid": 13, "status": "exited_success"},
            ],
        })
        stopped = {"Id": "c" * 64, "Image": "sha256:" + "d" * 64,
                   "State": {"Running": False, "Pid": 0, "ExitCode": 1,
                             "OOMKilled": False, "StartedAt": "start", "FinishedAt": "finish"}}
        result = stop.validate_terminal_drain(before, after, stopped,
                                              backend_id="c" * 64,
                                              image_id="sha256:" + "d" * 64,
                                              started_at="start")
        self.assertEqual(result["state"], "drained")
        self.assertEqual(result["api_exit_code"], -6)
        for mutation in (
            lambda doc: doc["terminal_service_owner"].update(owner_token="00000000-0000-0000-0000-000000000099"),
            lambda doc: doc["terminal_service_owner"]["children"][0].update(status="running"),
            lambda doc: doc.update(state="shutdown_unknown"),
        ):
            changed = {**after, "terminal_service_owner": dict(after["terminal_service_owner"])}
            changed["terminal_service_owner"]["children"] = [dict(x) for x in after["terminal_service_owner"]["children"]]
            mutation(changed)
            with self.assertRaises(stop.ApiExitStopError):
                stop.validate_terminal_drain(before, changed, stopped,
                                             backend_id="c" * 64,
                                             image_id="sha256:" + "d" * 64,
                                             started_at="start")

    def test_wrong_backend_exit_or_incarnation_is_not_a_successful_drain(self):
        before = before_receipt()
        after = dict(before, state="drained", terminal_service_owner={
            **ready_owner(), "state": "drained", "children": [
                {"role": "compute", "pid": 12, "status": "exited_success"},
                {"role": "preparation", "pid": 13, "status": "exited_success"},
            ],
        })
        stopped = {"Id": "c" * 64, "Image": "sha256:" + "d" * 64,
                   "State": {"Running": False, "Pid": 0, "ExitCode": 137,
                             "OOMKilled": False, "StartedAt": "start", "FinishedAt": "finish"}}
        with self.assertRaises(stop.ApiExitStopError):
            stop.validate_terminal_drain(before, after, stopped,
                                         backend_id="c" * 64,
                                         image_id="sha256:" + "d" * 64,
                                         started_at="start")
        stopped["State"]["ExitCode"] = 1
        stopped["State"]["StartedAt"] = "replacement"
        with self.assertRaises(stop.ApiExitStopError):
            stop.validate_terminal_drain(before, after, stopped,
                                         backend_id="c" * 64,
                                         image_id="sha256:" + "d" * 64,
                                         started_at="start")

    def test_apply_requires_the_exact_preview_plan_and_digest(self):
        preview = {"schema": stop.PLAN_SCHEMA, "attempt": "a" * 32,
                   "process_receipt_sha256": "b" * 64,
                   "ledger_sha256": "c" * 64}
        digest = stop.plan_sha256(preview)
        self.assertEqual(stop.require_unchanged_plan(preview, dict(preview), digest), digest)
        changed = dict(preview, ledger_sha256="e" * 64)
        with self.assertRaises(stop.ApiExitStopError):
            stop.require_unchanged_plan(preview, changed, digest)
        with self.assertRaises(stop.ApiExitStopError):
            stop.require_unchanged_plan(preview, dict(preview), "f" * 64)

    def test_only_v4_runtime_snapshot_pointer_is_projected_out_of_reviewed_ledger(self):
        ledger = {
            "schema_version": "host_resource_ledger.v4",
            "policy": {"host_id": "host-3471", "revision": 4},
            "node_policy": {"host_id": "host-3471", "revision": 2},
            "reservations": [{"state": "released", "request_sha256": "a" * 64}],
            "runtime_state": {
                "schema_version": "host_runtime_state.v1",
                "readiness_sha256": "b" * 64,
                "snapshot_sha256": "c" * 64,
            },
        }
        first, first_snapshot = stop._stable_ledger_projection(ledger)
        changed_ledger = {**ledger, "runtime_state": {
            **ledger["runtime_state"], "snapshot_sha256": "d" * 64,
        }}
        second, second_snapshot = stop._stable_ledger_projection(changed_ledger)
        self.assertEqual(first_snapshot, "c" * 64)
        self.assertEqual(second_snapshot, "d" * 64)
        self.assertEqual(first, second)
        self.assertEqual(first["policy"], ledger["policy"])
        self.assertEqual(first["node_policy"], ledger["node_policy"])
        self.assertEqual(first["reservations"], ledger["reservations"])
        self.assertNotIn("snapshot_sha256", first["runtime_state"])
        changed_policy = {**changed_ledger, "policy": {"host_id": "host-3471", "revision": 5}}
        changed_projection, _ = stop._stable_ledger_projection(changed_policy)
        self.assertNotEqual(first, changed_projection)

    def test_guest_observation_requires_terminal_store_inventory_and_ledger_writer_locks(self):
        script = stop._guest_probe_script("sha256:" + "d" * 64, "host-3471")
        compile(script, "<guest-probe>", "exec")
        self.assertIn("observe_store(store, ledger, store_id, terminal_only=True)", script)
        for path in ("STARTUP-GATE.lock", "LAUNCH.lock", "OWNER.lock", "WRITER.lock"):
            self.assertIn(path, script)
        self.assertIn("pending_transactions", script)
        self.assertIn("FULLMAG_GROUP_LEDGER_HOST_ID", script)

    def test_just_shell_dispatches_stop_without_legacy_storage_environment(self):
        repo = Path(__file__).resolve().parents[1]
        shell = repo / "scripts" / "just_storage_shell.sh"
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            fake_python = root / "python3"
            capture = root / "argv.txt"
            fake_python.write_text(
                "#!/bin/sh\n"
                "if [ \"${1:-}\" = -c ]; then exit 0; fi\n"
                "printf '%s\\n' \"$@\" >> \"$API_EXIT_CAPTURE\"\n"
                "case \"$*\" in *fullmag_storage.py*) exit 90;; esac\n"
            )
            fake_python.chmod(0o755)
            recipe = (
                f"python3 \"{repo}/scripts/docker_volume_api_exit_stop.py\" "
                f"--repo-root \"{repo}\" --source-root '/selected/source' "
                f"--attempt '{'a' * 32}' --config-sha256 '{'b' * 64}' --port '3471' "
                f"--backend-container-id '{'c' * 64}' --frontend-container-id '{'e' * 64}' "
                f"--image-id 'sha256:{'d' * 64}' --process-receipt-sha256 '{'f' * 64}' --preview"
            )
            env = dict(os.environ, FULLMAG_STORAGE_PYTHON=str(fake_python),
                       API_EXIT_CAPTURE=str(capture))
            result = subprocess.run(["bash", str(shell), recipe], cwd=repo, env=env,
                                    capture_output=True, text=True, timeout=20)
            self.assertEqual(result.returncode, 0, result.stderr)
            logged = capture.read_text()
            self.assertIn("docker_volume_api_exit_stop.py", logged)
            self.assertIn("--preview", logged)
            self.assertNotIn("fullmag_storage.py", logged)


if __name__ == "__main__":
    unittest.main()
