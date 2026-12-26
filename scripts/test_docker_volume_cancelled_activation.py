"""Interpreted safety regressions for explicit cancelled-activation drain."""

from __future__ import annotations

import ast
import argparse
import hashlib
import importlib
import io
import json
from pathlib import Path
import subprocess
import sys
import unittest
from unittest.mock import patch


sys.path.insert(0, str(Path(__file__).resolve().parent))
module = importlib.import_module("docker_volume_cancelled_activation")
docker_dev = importlib.import_module("docker_dev")
from docker_build_control import BuildControlError, ControlOutcomeUnknown, canonical
from docker_volume_dev import _cancelled_activation_probe_script, _retained_startup_enabled


ATTEMPT = "a" * 32
PREVIOUS_ATTEMPT = "b" * 32
DEV_ATTEMPT = "c" * 32
ITERATION_ATTEMPT = "d" * 32
CONFIG = "e" * 64
SOURCE_SHA = "f" * 64
REQUEST = "fdm:cpu-docker-cancelled-activation"
RUN_ID = "run-" + "1" * 40
TASK_ID = "task-" + "2" * 40
CANCELLATION_ID = "cancel-" + "3" * 40
BACKEND = "4" * 64
FRONTEND = "5" * 64
IMAGE = "sha256:" + "6" * 64
HELPER = "7" * 64
STATE_ROOT = "/state/fullmag"


class FakeControl:
    project = "fullmag-worktree-test"
    volume = "fullmag-worktree-test-control"
    namespace = ""
    identity = {"project_name": project}


def _owner(*, state: str, child_status: str) -> dict[str, object]:
    return {
        "schema_version": "runtime_service_owner.v1",
        "protocol": "stdin-v1",
        "state": state,
        "target_id": "docker-all",
        "owner_token": "owner-token-1",
        "process_start_token": "process-start-1",
        "pid": 100,
        "host": "backend",
        "control_address": "unix:///run/fullmag/control.sock",
        "build_commit": "a" * 40,
        "build_snapshot": "b" * 64,
        "compute_pool_id": "compute-pool-1",
        "preparation_pool_id": "preparation-pool-1",
        "compute_pool_generation": 1,
        "preparation_pool_generation": 1,
        "acquired_at": "2026-10-25T10:00:00Z",
        "heartbeat_at": "2026-10-25T10:00:01Z",
        "children": [
            {"role": "compute", "pid": 101, "status": child_status},
            {"role": "preparation", "pid": 102, "status": child_status},
        ],
    }


def _ready_process() -> dict[str, object]:
    return {
        "schema": module.PROCESS_RECEIPT_SCHEMA,
        "state": "ready",
        "service_owner": _owner(state="ready", child_status="running"),
    }


def _probe(**overrides: object) -> dict[str, object]:
    exit_path = "preparation_process_exit_receipts/exit-1.json"
    lease_path = "preparation_resource_leases/resource-1/lease-1.json"
    launch_path = "preparation_process_launches/launch-1.json"
    task_path = "task_preparation_receipts/task-1.json"
    hashes = {path: str(index) * 64 for index, path in enumerate(
        (exit_path, launch_path, lease_path, task_path), start=1
    )}
    probe: dict[str, object] = {
        "schema": "fullmag.docker-activation-cancel-probe.v1",
        "run_id": RUN_ID,
        "task_id": TASK_ID,
        "request_id": REQUEST,
        "source_sha256": SOURCE_SHA,
        "catalog_revision": 3,
        "cancellation_id": CANCELLATION_ID,
        "run_intent_sha256": "8" * 64,
        "run_catalog_sha256": "9" * 64,
        "cancellation_intent_sha256": "a" * 64,
        "activation_marker_sha256": "b" * 64,
        "matching_reservations": 0,
        "task_count": 1,
        "live_api_instance_id": "api-instance-1",
        "live_session_id": "session-1",
        "live_session_epoch": 2,
        "live_scene_revision": 5,
        "live_workspace_sha256": "c" * 64,
        "retained_current_run_sha256": "d" * 64,
        "retained_current_run_task_count": 1,
        "compute_queue": {"items": []},
        "runtime_service": {"configured": True, "state": "ready"},
        "health": {"status": "ok", "active_session": True},
        "preparation_evidence": [
            {"path": path, "sha256": hashes[path]}
            for path in sorted(hashes)
        ],
        "preparation_host_reservations": [],
        "failed_preparation": {
            "launch_id": "launch-1",
            "preparation_attempt_id": "prep-attempt-1",
            "resource_id": "resource-1",
            "lease_token": "lease-1",
            "exit_receipt_path": exit_path,
            "exit_receipt_sha256": hashes[exit_path],
            "lease_path": lease_path,
            "lease_sha256": hashes[lease_path],
            "lease_heartbeat_sequence": 6,
            "status_success": False,
            "exit_code": 1,
            "timed_out": False,
            "lease_state": "released",
            "released_at": "2026-10-25T10:03:00Z",
        },
    }
    probe.update(overrides)
    return probe


def _proof(
    control: FakeControl | None = None,
    *,
    runtime_phase: str = "iteration",
) -> dict[str, object]:
    control = control or FakeControl()
    process = _ready_process()
    process_raw = canonical(process) + b"\n"
    receipt = {
        "schema": "fullmag.docker-build-operation.v1",
        "phase": "activation",
        "attempt": ATTEMPT,
        "state": "outcome-unknown-resources-retained",
        "helper_container": "fullmag-control-" + ATTEMPT,
        "inputs": {},
    }
    receipt_raw = canonical(receipt) + b"\n"
    current_raw = canonical({"attempt": PREVIOUS_ATTEMPT}) + b"\n"
    result_raw = canonical({"attempt": ATTEMPT, "result": "unknown"}) + b"\n"
    proof = {
        "selected": "/repo/worktree",
        "identity": {"project_name": control.project},
        "control": control,
        "config_sha256": CONFIG,
        "previous": {"attempt": DEV_ATTEMPT},
        "pin": {"attempt": ITERATION_ATTEMPT},
        "state_root": STATE_ROOT,
        "image_id": IMAGE,
        "backend": {"Id": BACKEND},
        "frontend": {"Id": FRONTEND},
        "backend_container": BACKEND,
        "frontend_container": FRONTEND,
        "backend_started_at": "2026-10-25T09:00:00.000000000Z",
        "frontend_started_at": "2026-10-25T09:00:01.000000000Z",
        "receipt": receipt,
        "receipt_raw": receipt_raw,
        "receipt_sha256": hashlib.sha256(receipt_raw).hexdigest(),
        "retirement_context": {"run_id": RUN_ID, "session_id": "session-1"},
        "helper_id": HELPER,
        "active_raw": ATTEMPT.encode("ascii"),
        "result_raw": result_raw,
        "current_raw": current_raw,
        "terminal_path": "activation/attempts/" + ATTEMPT + "/terminal.json",
        "process_raw": process_raw,
        "process": process,
        "ready_owner": process["service_owner"],
        "ready_owner_identity_sha256": module._identity_hash(process["service_owner"]),
        "request_id": REQUEST,
        "source_sha256": SOURCE_SHA,
        "cancellation": {
            "run_id": RUN_ID,
            "session_id": "session-1",
            "task_id": TASK_ID,
            "cancellation_id": CANCELLATION_ID,
            "request_id": REQUEST,
            "source_sha256": SOURCE_SHA,
            "activation_marker_sha256": "b" * 64,
        },
    }
    if runtime_phase != "iteration":
        proof["runtime_phase"] = runtime_phase
    return proof


def _inprocess_fdm_proof(control: FakeControl | None = None) -> dict[str, object]:
    proof = _proof(control)
    proof["cancellation"] = {
        **proof["cancellation"],
        "preparation_kind": "in-process-fdm",
        "in_process_fdm": {"schema_version": "fullmag.inprocess-fdm-preparation-evidence.v1"},
    }
    return proof


def _args(
    proof: dict[str, object],
    *,
    digest: str | None = None,
    runtime_phase: str | None = None,
) -> argparse.Namespace:
    plan = module._plan(proof)
    args = argparse.Namespace(
        attempt=DEV_ATTEMPT,
        iteration_attempt=ITERATION_ATTEMPT,
        activation_attempt=ATTEMPT,
        config_sha256=CONFIG,
        port=3198,
        preparation_kind=proof["cancellation"].get("preparation_kind", "failed-external"),
        apply=True,
        expected_plan_sha256=digest or plan["plan_sha256"],
    )
    if runtime_phase is not None:
        args.runtime_phase = runtime_phase
    return args


def _drained_receipt(proof: dict[str, object]) -> tuple[bytes, dict[str, object]]:
    ready_owner = proof["ready_owner"]
    receipt = {
        "schema": module.PROCESS_RECEIPT_SCHEMA,
        "state": "drained",
        "service_owner": ready_owner,
        "terminal_service_owner": _owner(state="drained", child_status="exited_success"),
    }
    return canonical(receipt) + b"\n", receipt


class CancelledActivationProofTests(unittest.TestCase):
    def test_completed_retirement_reader_only_calls_image_owned_read_helpers(self):
        context = {"helper_sha256": "1" * 64, "operation_id": ATTEMPT,
                   "inputs_sha256": "2" * 64, "session_id": "old-session",
                   "run_id": "old-run", "api_request_scope_epoch": "api:1"}
        with patch.object(module, "docker_capture", return_value=subprocess.CompletedProcess(
            [], 0, stdout=b'{"receipt":null,"archive":null}', stderr=b"")) as capture:
            module._read_completed_retirement_evidence(BACKEND, context)
        args = capture.call_args.args
        self.assertEqual(args[:6], ("exec", BACKEND, "/usr/local/bin/python3", "-I", "-B", "-c"))
        tree = ast.parse(args[6])
        helper_calls = {node.func.attr for node in ast.walk(tree)
                        if isinstance(node, ast.Call) and isinstance(node.func, ast.Attribute)
                        and isinstance(node.func.value, ast.Name) and node.func.value.id == "helper"}
        self.assertEqual(helper_calls, {"retirement_receipt_evidence", "_retirement_archive_receipt"})
        self.assertEqual(capture.call_args.kwargs["timeout"], 30)

    def test_completed_startup_predecessor_requires_exact_next_epoch_and_archive(self):
        retirement = {
            "schema": "fullmag.live-workspace-retirement-response.v1", "state": "retired",
            "operation_id": ATTEMPT, "session_id": "old-session", "run_id": "old-run",
            "request_scope_epoch": "api:1", "api_request_scope_epoch": "api:1",
            "session_epoch": 1, "archive_sha256": "1" * 64,
            "terminal_evidence_sha256": "2" * 64, "terminal_outcome": "completed",
            "archive_manifest_path": f"retirements/{ATTEMPT}/project/retirement-manifest.json",
        }
        receipt = {"retirement": retirement, "retirement_result": {
            "state": "retirement-only", "retirement": dict(retirement)}}
        context = dict(retirement, phase="startup", retirement=dict(retirement),
                       inputs_sha256="3" * 64, helper_sha256="4" * 64)
        scope = {"request_scope_epoch": "api:2", "api_instance_id": "api",
                 "run_id": RUN_ID, "session_id": "new-session", "task_id": TASK_ID}
        archive = {key: retirement[key] for key in (
            "operation_id", "archive_sha256", "request_scope_epoch", "session_id", "run_id", "api_request_scope_epoch")}
        evidence = {"receipt": dict(retirement, marker_sha256="5" * 64), "archive": archive}
        with patch.object(module, "_read_completed_retirement_evidence", return_value=evidence):
            proof = module._completed_startup_predecessor(BACKEND, receipt, context, scope)
            self.assertEqual(proof["session_epoch"], 2)
            for changed in [dict(scope, request_scope_epoch="api:3"),
                            dict(scope, request_scope_epoch="other:2"),
                            dict(scope, api_instance_id="other")]:
                with self.assertRaises(BuildControlError):
                    module._completed_startup_predecessor(BACKEND, receipt, context, changed)
        with patch.object(module, "_read_completed_retirement_evidence", return_value={
            **evidence, "archive": dict(archive, archive_sha256="f" * 64)}):
            with self.assertRaises(BuildControlError):
                module._completed_startup_predecessor(BACKEND, receipt, context, scope)
        for phase, state in [("retirement", "retired"), ("startup", "pending")]:
            changed = dict(context, phase=phase, retirement=dict(retirement, state=state))
            with self.assertRaises(BuildControlError):
                module._completed_startup_predecessor(BACKEND, receipt, changed, scope)
            old_scope = dict(scope, run_id="old-run", session_id="old-session")
            self.assertIsNone(module._completed_startup_predecessor(BACKEND, receipt, changed, old_scope))
        # The no-op/first-start path still has no predecessor scope guard.
        self.assertIsNone(module._completed_startup_predecessor(BACKEND, {}, {"phase": "startup"}, scope))

    def test_completed_predecessor_cannot_authorize_an_unrelated_locked_probe(self):
        predecessor = {"session_epoch": 2, "api_instance_id": "api", "session_id": "new-session",
                       "run_id": RUN_ID, "task_id": TASK_ID}
        cancellation = {"live_session_epoch": 2, "live_api_instance_id": "api",
                        "session_id": "new-session", "run_id": RUN_ID, "task_id": TASK_ID,
                        "request_id": REQUEST, "source_sha256": SOURCE_SHA}
        module._bind_completed_startup_predecessor(cancellation, predecessor, REQUEST, SOURCE_SHA)
        proof = _proof()
        proof["cancellation"] = cancellation
        plan = module._plan(proof)
        journal = module._initial_journal(_args(proof), proof, plan, proof["control"])
        self.assertEqual(plan["cancellation_proof"]["completed_startup_predecessor"], predecessor)
        self.assertEqual(journal["proof"]["completed_startup_predecessor"], predecessor)
        changed = _proof()
        changed["cancellation"] = {**cancellation, "completed_startup_predecessor": {**predecessor, "session_epoch": 3}}
        self.assertNotEqual(module._plan(changed)["plan_sha256"], plan["plan_sha256"])
        for key, wrong in [("request_id", "unrelated"), ("source_sha256", "0" * 64),
                           ("live_session_epoch", 3), ("live_api_instance_id", "other"),
                           ("session_id", "old-session")]:
            with self.assertRaises(BuildControlError):
                module._bind_completed_startup_predecessor(dict(cancellation, **{key: wrong}), predecessor, REQUEST, SOURCE_SHA)

    def test_runtime_phase_cli_defaults_to_legacy_iteration_and_accepts_resume(self) -> None:
        common = [
            "--repo-root", "/repo", "recover-cancelled-activation",
            "--attempt", DEV_ATTEMPT, "--iteration-attempt", ITERATION_ATTEMPT,
            "--activation-attempt", ATTEMPT, "--config-sha256", CONFIG,
            "--source-root", "/repo", "--port", "3197",
        ]
        legacy = docker_dev._parser().parse_args(common)
        self.assertIsNone(legacy.previous_recovery_sha256)
        rotated = docker_dev._parser().parse_args(common + ["--previous-recovery-sha256", "9" * 64])
        self.assertEqual(rotated.previous_recovery_sha256, "9" * 64)
        resumed = docker_dev._parser().parse_args(common + ["--runtime-phase", "resume"])

        self.assertEqual(legacy.runtime_phase, "iteration")
        self.assertEqual(legacy.iteration_attempt, ITERATION_ATTEMPT)
        self.assertEqual(resumed.runtime_phase, "resume")
        self.assertEqual(resumed.iteration_attempt, ITERATION_ATTEMPT)
        with patch("sys.stderr", new_callable=io.StringIO):
            with self.assertRaises(SystemExit):
                docker_dev._parser().parse_args(common + ["--runtime-phase", "development"])

    def test_initial_development_needs_identical_pins_and_failed_external_proof(self):
        phase = "initial-development"
        proof = _proof(runtime_phase=phase)
        with self.assertRaises(module.CancelledActivationRecoveryError):
            module._plan(proof)
        proof["pin"]["attempt"] = DEV_ATTEMPT
        args = _args(proof, runtime_phase=phase)
        with self.assertRaises(module.CancelledActivationRecoveryError):
            module._runtime_phase(args)
        args.iteration_attempt = DEV_ATTEMPT
        plan = module._plan(proof)
        journal = module._initial_journal(args, proof, plan, proof["control"])
        journal["drain"] = {}
        self.assertEqual(module._record_from_journal(journal)["runtime_phase"], phase)
        args.preparation_kind = "in-process-fdm"
        with self.assertRaises(module.CancelledActivationRecoveryError):
            module._runtime_phase(args)
        proof["cancellation"] = _inprocess_fdm_proof()["cancellation"]
        with self.assertRaises(module.CancelledActivationRecoveryError):
            module._plan(proof)

    def test_initial_development_revalidates_exact_development_terminal(self):
        control = FakeControl()
        receipt = {
            "schema": "fullmag.docker-build-operation.v1", "phase": "development",
            "state": "succeeded", "attempt": DEV_ATTEMPT, "config_sha256": CONFIG,
            "compose_project": control.project, "control_volume": control.volume,
            "state_root": STATE_ROOT, "backend_container": BACKEND, "frontend_container": FRONTEND,
            "backend_started_at": "2026-10-25T09:00:00Z",
            "inputs": {"image_id": IMAGE, "source_root": "/repo/worktree"},
            "worker_cgroup": {"schema": "fullmag.worker-cgroup-ready.v1", "state": "ready",
                              "root": "/opt/fullmag/worker-cgroup", "compose_project": control.project,
                              "container_id": BACKEND, "image_id": IMAGE},
        }

        def verify(raw, attempt=DEV_ATTEMPT):
            with patch("docker_volume_stop_diagnostic._read_raw", return_value=canonical(raw)) as read:
                pin = module._validate_resume_terminal(
                    control, attempt, development_attempt=DEV_ATTEMPT, config_sha256=CONFIG,
                    previous=receipt, phase="initial-development",
                )
                read.assert_called_once_with(control, f"development/attempts/{DEV_ATTEMPT}/terminal.json")
                self.assertEqual(pin["backend_container"], BACKEND)

        verify(receipt)
        with self.assertRaises(BuildControlError):
            verify(receipt, ITERATION_ATTEMPT)
        for key, value in (("phase", "resume"), ("state", "failed-confirmed"),
                           ("worker_cgroup", {}), ("backend_container", None),
                           ("inputs", {"image_id": IMAGE, "source_root": "/other"})):
            with self.subTest(key=key), self.assertRaises(BuildControlError):
                verify(dict(receipt, **{key: value}))

    def test_existing_terminal_validator_receives_exact_selected_runtime_phase(self) -> None:
        compose = {"name": FakeControl.project}
        previous = {"state_root": STATE_ROOT}
        control = type("Control", (), {
            "project": FakeControl.project,
            "read": lambda _self, path: previous if path.endswith("terminal.json") else compose,
        })()
        for phase in ("iteration", "resume"):
            args = argparse.Namespace(
                attempt=DEV_ATTEMPT,
                iteration_attempt=ITERATION_ATTEMPT,
                activation_attempt=ATTEMPT,
                config_sha256=hashlib.sha256(canonical(compose)).hexdigest(),
                port=3197,
                runtime_phase=phase,
            )
            with self.subTest(phase=phase), \
                 patch.object(module, "_selected_context", return_value=("/repo", {}, control)), \
                 patch.object(module, "_require_recovery_current_clear"), \
                 patch.object(module, "_port_matches"), \
                 patch.object(module, "_validate_resume_terminal", return_value={"attempt": ITERATION_ATTEMPT}) as validate:
                with self.assertRaisesRegex(module.CancelledActivationRecoveryError, "not bound to this Compose"):
                    module._build_proof(args)
            self.assertEqual(validate.call_args.kwargs["phase"], phase)

    def test_legacy_iteration_plan_bytes_and_record_shape_remain_unchanged(self) -> None:
        proof = _proof()
        plan = module._plan(proof)
        self.assertEqual(plan["plan_sha256"], "dde6d60bcdae2634cce86d25a7b10e8da49907a2ddb85e3a7465197bb11a8895")
        self.assertNotIn("runtime_phase", plan["target"])
        args = _args(proof)
        journal = module._initial_journal(args, proof, plan, proof["control"])
        self.assertNotIn("runtime_phase", journal)
        journal["drain"] = {}
        record = module._record_from_journal(journal)
        self.assertNotIn("runtime_phase", record)

    def test_resume_phase_is_bound_across_plan_journal_record_and_readback(self) -> None:
        proof = _proof(runtime_phase="resume")
        args = _args(proof, runtime_phase="resume")
        plan = module._plan(proof)
        self.assertEqual(plan["target"]["runtime_phase"], "resume")
        self.assertEqual(plan["target"]["iteration_attempt"], ITERATION_ATTEMPT)
        self.assertNotEqual(plan["plan_sha256"], module._plan(_proof())["plan_sha256"])
        journal = module._initial_journal(args, proof, plan, proof["control"])
        self.assertEqual(journal["runtime_phase"], "resume")
        journal["drain"] = {}
        self.assertEqual(module._record_from_journal(journal)["runtime_phase"], "resume")

        original = {
            "receipt": proof["receipt"],
            "receipt_raw": proof["receipt_raw"],
            "result_raw": proof["result_raw"],
            "activation_current_raw": proof["current_raw"],
            "activation_terminal_raw": None,
        }
        with patch.object(module, "_read_pinned_original_records", return_value=original), \
             patch.object(module, "_read_control_bytes", return_value=proof["active_raw"]):
            resumed = module._proof_from_journal(
                args, proof["selected"], proof["identity"], proof["control"], journal,
            )
        self.assertEqual(resumed["runtime_phase"], "resume")

        wrong_phase_args = _args(proof, runtime_phase="iteration")
        with self.assertRaisesRegex(module.CancelledActivationRecoveryError, "runtime phase"):
            module._proof_from_journal(
                wrong_phase_args, proof["selected"], proof["identity"], proof["control"], journal,
            )
        tampered = dict(journal, runtime_phase="iteration")
        with patch.object(module, "_preserve_original_records"):
            with self.assertRaisesRegex(module.CancelledActivationRecoveryError, "runtime phase"):
                module._validate_journal_pins(args, tampered, proof, plan)

    def test_inprocess_fdm_plan_binds_exact_sigterm_protocol_and_kind(self) -> None:
        proof = _inprocess_fdm_proof()
        plan = module._plan(proof)
        self.assertEqual(plan["cancellation_proof"]["preparation_kind"], "in-process-fdm")
        self.assertEqual(plan["stop"]["command"], ["docker", "kill", "--signal=TERM", BACKEND])
        self.assertEqual(plan["stop"]["signal"], "SIGTERM")
        self.assertEqual(plan["stop"]["on_timeout"], "retain-journal-no-escalation-or-resignal")
        self.assertNotIn("stop", plan["stop"]["command"])
        self.assertNotIn("--time", plan["stop"]["command"])
        self.assertNotIn("KILL", plan["stop"]["command"])
        self.assertNotEqual(plan["plan_sha256"], module._plan(_proof())["plan_sha256"])

    def test_inprocess_sigterm_journal_binds_preparation_kind_and_stop_policy(self) -> None:
        proof = _inprocess_fdm_proof()
        args = _args(proof)
        plan = module._plan(proof)
        journal = module._initial_journal(args, proof, plan, proof["control"])
        self.assertEqual(journal["preparation_kind"], "in-process-fdm")
        self.assertEqual(journal["stop_policy"], plan["stop"])
        self.assertEqual(journal["stop_command"], plan["stop"]["command"])

        changed = dict(journal, preparation_kind="failed-external")
        with patch.object(module, "_preserve_original_records"):
            with self.assertRaises(module.CancelledActivationRecoveryError):
                module._validate_journal_pins(args, changed, proof, plan)
            wrong_args = argparse.Namespace(**vars(args))
            wrong_args.preparation_kind = "failed-external"
            with self.assertRaisesRegex(module.CancelledActivationRecoveryError, "resume preparation kind"):
                module._validate_journal_pins(wrong_args, journal, proof, plan)

    def test_failed_probe_script_is_read_only_strict_and_does_not_change_baseline(self) -> None:
        baseline = _cancelled_activation_probe_script()
        generated = module._failed_preparation_probe_script()
        self.assertEqual(_cancelled_activation_probe_script(), baseline)
        ast.parse(generated)
        self.assertIn('process_exit.get("status_success") is not False', generated)
        self.assertIn('process_exit.get("exit_code")!=1', generated)
        self.assertIn('process_exit.get("timed_out") is not False', generated)
        self.assertIn('prep_lease["state"]', generated)
        self.assertIn('prep_lease["released_at"]', generated)
        self.assertIn("if task_receipts or stage_receipts:", generated)
        self.assertIn("launch_heartbeat>exit_heartbeat or exit_heartbeat!=lease_heartbeat", generated)
        self.assertIn('retained_run.get("total_steps")!=len(tasks)', generated)
        self.assertNotIn('retained_run.get("solver_steps")', generated)
        for forbidden in ("requests.post", "os.unlink(", "os.remove(", "os.rename("):
            self.assertNotIn(forbidden, generated)
        ast.parse(module._scope_discovery_script())

    def test_awaiting_command_requires_the_cancelled_run_and_explicit_zero_progress(self) -> None:
        # Execute the generated read-model guard against both API projections.
        tree = ast.parse(module._failed_preparation_probe_script())
        guard, = [
            node for node in ast.walk(tree)
            if isinstance(node, ast.If) and any(
                isinstance(value, ast.Constant)
                and value.value == "retained current run is not the exact pre-Compute cancelled read model"
                for statement in node.body if isinstance(statement, ast.Expr)
                for value in ast.walk(statement)
            )
        ]
        rejected = compile(ast.Expression(guard.test), "<failed-preparation-read-model>", "eval")
        retained = {
            "run_id": RUN_ID, "session_id": "session-1", "started_at": "123",
            "status": "cancelled", "total_steps": 1,
        }
        progress = {"run_id": RUN_ID, "started_at": "123", "solver_steps": 0, "solver_time": 0.0}

        def refuses(state="awaiting_command", *, run=retained, live=progress):
            return eval(rejected, {
                "retained_run": run, "run_id": RUN_ID, "session_id": "session-1",
                "current_session": {"created_at": "123"}, "tasks": [TASK_ID],
                "current_status": {"solver": {"state": state}, "run": live},
            })

        self.assertFalse(refuses())
        self.assertFalse(refuses("idle", live={}))
        self.assertTrue(refuses("running"))
        for change in (
            {"status": "stopping"}, {"status": "completed"}, {"total_steps": 2},
            {"run_id": "other"}, {"final_energy": 0}, {"solver_time_seconds": 0},
        ):
            with self.subTest(retained=change):
                self.assertTrue(refuses(run={**retained, **change}))
        for live in (
            {}, None, dict(progress, solver_steps=1), dict(progress, solver_steps=False),
            dict(progress, solver_time=1e-15), dict(progress, solver_time=False),
            dict(progress, run_id="other"), dict(progress, started_at="124"),
        ):
            with self.subTest(progress=live):
                self.assertTrue(refuses(live=live))

    def test_failed_exit_and_released_exact_lease_are_required(self) -> None:
        accepted = module._validate_failed_preparation_probe(
            _probe(), request_id=REQUEST, source_sha256=SOURCE_SHA,
            expected_run_id=RUN_ID, expected_session_id="session-1",
        )
        self.assertEqual(accepted["failed_preparation"]["exit_code"], 1)
        self.assertEqual(accepted["failed_preparation"]["lease_state"], "released")
        for changes in (
            {"request_id": "another-request"},
            {"source_sha256": "0" * 64},
            {"run_id": "run-foreign"},
            {"live_session_id": "session-foreign"},
            {"failed_preparation": {**_probe()["failed_preparation"], "status_success": True}},
            {"failed_preparation": {**_probe()["failed_preparation"], "exit_code": 0}},
            {"failed_preparation": {**_probe()["failed_preparation"], "timed_out": True}},
            {"failed_preparation": {**_probe()["failed_preparation"], "lease_state": "active"}},
            {"matching_reservations": 1},
            {"retained_current_run_task_count": 0},
            {"compute_queue": {"items": [{"state": "queued"}]}},
        ):
            with self.subTest(changes=changes):
                with self.assertRaises(module.CancelledActivationRecoveryError):
                    module._validate_failed_preparation_probe(
                        _probe(**changes), request_id=REQUEST, source_sha256=SOURCE_SHA,
                        expected_run_id=RUN_ID, expected_session_id="session-1",
                    )

    def test_heartbeat_changes_are_excluded_but_marker_and_scope_are_pinned(self) -> None:
        first = _probe()
        second = _probe(heartbeat_at="later", host_ledger_sha256="different")
        stable_first = module._stable_store_probe(first)
        stable_second = module._stable_store_probe(second)
        self.assertEqual(stable_first, stable_second)
        changed = _probe(activation_marker_sha256="c" * 64)
        cancellation = module._validate_failed_preparation_probe(
            changed, request_id=REQUEST, source_sha256=SOURCE_SHA,
        )
        self.assertNotEqual(
            module._plan(dict(_proof(), cancellation=cancellation))["plan_sha256"],
            module._plan(_proof())["plan_sha256"],
        )

    def test_ready_receipt_is_explicit_activation_with_startup_disabled(self) -> None:
        process = _ready_process()
        module._validate_original_process(process)
        self.assertEqual(_retained_startup_enabled({"Config": {"Env": []}}), False)
        self.assertEqual(
            module._explicit_activation_environment({"services": {"backend": {"environment": {}}}}),
            {},
        )
        for bad_process in (
            {**process, "startup_activation": {"state": "unknown"}},
            {**process, "state": "drained"},
            {**process, "terminal_service_owner": {}},
        ):
            with self.subTest(bad_process=bad_process):
                with self.assertRaises(module.CancelledActivationRecoveryError):
                    module._validate_original_process(bad_process)
        for environment in (None, "1", "invalid"):
            with self.subTest(environment=environment):
                with self.assertRaises(module.CancelledActivationRecoveryError):
                    module._explicit_activation_environment({
                        "services": {"backend": {"environment": {
                            "FULLMAG_STARTUP_ENABLED": environment,
                        }}}
                    })
        with self.assertRaises(Exception):
            _retained_startup_enabled({"Config": {"Env": ["FULLMAG_STARTUP_ENABLED=invalid"]}})

    def test_drain_requires_same_backend_and_all_native_children_successfully_exit(self) -> None:
        proof = _proof()
        stopped = {
            "Id": BACKEND,
            "Image": IMAGE,
            "State": {
                "StartedAt": proof["backend_started_at"],
                "FinishedAt": "2026-10-25T10:00:00Z",
                "Running": False,
                "OOMKilled": False,
                "ExitCode": 0,
            },
        }
        raw, terminal_receipt = _drained_receipt(proof)
        accepted = module._validate_drain(
            stopped, raw, terminal_receipt, proof=proof, ready_owner=proof["ready_owner"],
        )
        self.assertEqual(accepted["native_children_exit_status"], "exited_success")
        for changes in (
            {"Id": "8" * 64},
            {"Image": "sha256:" + "9" * 64},
            {"State": {**stopped["State"], "StartedAt": "different"}},
            {"State": {**stopped["State"], "OOMKilled": True}},
            {"State": {**stopped["State"], "ExitCode": 1}},
        ):
            with self.subTest(changes=changes):
                with self.assertRaises(module.CancelledActivationRecoveryError):
                    module._validate_drain(
                        {**stopped, **changes}, raw, terminal_receipt,
                        proof=proof, ready_owner=proof["ready_owner"],
                    )
        bad_owner = _owner(state="drained", child_status="exited_success")
        bad_owner["children"][0]["status"] = "failed"
        bad_receipt = {**terminal_receipt, "terminal_service_owner": bad_owner}
        with self.assertRaises(module.CancelledActivationRecoveryError):
            module._validate_drain(stopped, raw, bad_receipt, proof=proof,
                                   ready_owner=proof["ready_owner"])

    def test_helper_active_lease_cannot_switch_operation_or_helper(self) -> None:
        control = FakeControl()
        with patch.object(module, "_read_control_bytes", return_value=ATTEMPT.encode("ascii")), \
             patch.object(module, "_read_control_record", return_value=({"helper_container": "helper"}, b"{}")), \
             patch.object(module, "_validate_helper", return_value=(None, HELPER)):
            self.assertEqual(module._validate_helper_and_active(
                control, ATTEMPT, expected_helper_id=HELPER, require_active=True,
            ), ATTEMPT.encode("ascii"))
        with patch.object(module, "_read_control_bytes", return_value=b"foreign"), \
             patch.object(module, "_read_control_record") as read_receipt:
            with self.assertRaises(ControlOutcomeUnknown):
                module._validate_helper_and_active(
                    control, ATTEMPT, expected_helper_id=HELPER, require_active=True,
                )
            read_receipt.assert_not_called()
        with patch.object(module, "_read_control_bytes", return_value=ATTEMPT.encode("ascii")), \
             patch.object(module, "_read_control_record", return_value=({"helper_container": "helper"}, b"{}")), \
             patch.object(module, "_validate_helper", return_value=(None, "8" * 64)):
            with self.assertRaises(ControlOutcomeUnknown):
                module._validate_helper_and_active(
                    control, ATTEMPT, expected_helper_id=HELPER, require_active=False,
                )

    def test_pre_stop_barrier_rejects_changed_marker_active_lease_and_current_pointer(self) -> None:
        proof = _proof()
        plan = module._plan(proof)
        variants = (
            dict(proof, cancellation={**proof["cancellation"], "activation_marker_sha256": "0" * 64}),
            dict(proof, active_raw=b"foreign"),
            dict(proof, current_raw=b"changed prior current pointer"),
            dict(proof, receipt_raw=b"changed receipt"),
        )
        for changed in variants:
            with self.subTest(changed=changed):
                with self.assertRaises(ControlOutcomeUnknown):
                    module._assert_pre_stop_barrier(proof, changed, plan)

    def test_journal_resume_reconstructs_flat_backend_and_frontend_pins(self) -> None:
        proof = _proof()
        args = _args(proof)
        plan = module._plan(proof)
        journal = module._initial_journal(args, proof, plan, proof["control"])
        original = {
            "receipt": proof["receipt"],
            "receipt_raw": proof["receipt_raw"],
            "result_raw": proof["result_raw"],
            "activation_current_raw": proof["current_raw"],
            "activation_terminal_raw": None,
        }
        with patch.object(module, "_read_pinned_original_records", return_value=original), \
             patch.object(module, "_read_control_bytes", return_value=proof["active_raw"]):
            resumed = module._proof_from_journal(
                args, proof["selected"], proof["identity"], proof["control"], journal,
            )
        self.assertEqual(resumed["backend_container"], BACKEND)
        self.assertEqual(resumed["frontend_container"], FRONTEND)
        self.assertEqual(resumed["backend_started_at"], proof["backend_started_at"])
        self.assertEqual(resumed["frontend_started_at"], proof["frontend_started_at"])

    def test_journal_plan_digest_is_mandatory(self) -> None:
        proof = _proof()
        args = _args(proof)
        plan = module._plan(proof)
        journal = module._initial_journal(args, proof, plan, proof["control"])
        journal.pop("plan_sha256")
        with patch.object(module, "_preserve_original_records"):
            with self.assertRaises(module.CancelledActivationRecoveryError):
                module._validate_journal_pins(args, journal, proof, plan)

    def test_prior_recovery_current_blocks_a_new_stop_before_any_mutation(self) -> None:
        control = FakeControl()
        prior = canonical({
            "schema": module.RECOVERY_SCHEMA,
            "activation_attempt": PREVIOUS_ATTEMPT,
            "state": module.RECOVERY_STATE,
        }) + b"\n"
        with patch.object(module, "_read_control_bytes", return_value=prior):
            with self.assertRaisesRegex(
                module.CancelledActivationRecoveryError,
                "prior cancelled-activation recovery current record",
            ):
                module._require_recovery_current_clear(control, ATTEMPT)
        same_attempt = canonical({
            "schema": module.RECOVERY_SCHEMA,
            "activation_attempt": ATTEMPT,
            "state": module.RECOVERY_STATE,
        }) + b"\n"
        with patch.object(module, "_read_control_bytes", return_value=same_attempt):
            with self.assertRaisesRegex(
                module.CancelledActivationRecoveryError,
                "resume its retained journal",
            ):
                module._require_recovery_current_clear(control, ATTEMPT)


class CancelledActivationApplyTests(unittest.TestCase):
    def setUp(self) -> None:
        self.proof = _proof()
        self.control = self.proof["control"]
        self.selected = self.proof["selected"]
        self.identity = self.proof["identity"]
        self.args = _args(self.proof)
        self.records: dict[str, bytes] = {}
        self.stop_calls = 0
        self.terminal_calls: list[dict[str, object]] = []
        self.ready_drain = _drained_receipt(self.proof)
        self.pins = {
            "receipt": self.proof["receipt"],
            "receipt_raw": self.proof["receipt_raw"],
            "result_raw": self.proof["result_raw"],
            "activation_current_raw": self.proof["current_raw"],
            "activation_terminal_raw": None,
        }

    def _patch_common(self, *, build_proofs: list[dict[str, object]] | None = None):
        def read_journal(_control: object, path: str):
            raw = self.records.get(path)
            return (None, None) if raw is None else (module._strict_object(raw, "test journal"), raw)

        def publish(_control: object, path: str, value: object, *, expected_raw: bytes | None):
            old = self.records.get(path)
            if expected_raw is None:
                if old is not None:
                    raise AssertionError("unexpected existing record")
            elif old != expected_raw:
                raise AssertionError("CAS expected bytes differ")
            raw = canonical(dict(value)) + b"\n"
            self.records[path] = raw
            return raw

        def capture(*args: str, **kwargs: object):
            if args and args[0] == "stop":
                self.stop_calls += 1
                return subprocess.CompletedProcess(args, 0, stdout=b"", stderr=b"")
            if args and args[0] == "inspect":
                state = {
                    "StartedAt": self.proof["backend_started_at"],
                    "FinishedAt": "2026-10-25T10:00:00Z",
                    "Running": False,
                    "OOMKilled": False,
                    "ExitCode": 0,
                }
                rows = [{"Id": BACKEND, "Image": IMAGE, "State": state}]
                return subprocess.CompletedProcess(args, 0, stdout=json.dumps(rows).encode(), stderr=b"")
            raise AssertionError("unexpected Docker command " + repr(args))

        def terminal(args: object, proof: dict[str, object], journal: dict[str, object],
                     _journal_raw: bytes, _pins: object, _control: object):
            self.terminal_calls.append(dict(journal))
            return {"terminal_reached": True, "journal_state": journal["state"]}

        patches = [
            patch.object(module, "_selected_context", return_value=(self.selected, self.identity, self.control)),
            patch.object(module, "_read_journal", side_effect=read_journal),
            patch.object(module, "_publish_cas", side_effect=publish),
            patch.object(module, "docker_capture", side_effect=capture),
            patch.object(module, "_read_terminal_process_receipt", return_value=self.ready_drain),
            patch.object(module, "_verify_frontend_unchanged"),
            patch.object(module, "_resume_pins_from_journal", return_value=self.pins),
            patch.object(module, "_publish_recovery_and_activation_terminal", side_effect=terminal),
        ]
        if build_proofs is not None:
            patches.append(patch.object(module, "_build_proof", side_effect=build_proofs))
        return patches

    def test_fresh_apply_and_drain_confirmed_resume_reach_terminal_without_second_stop(self) -> None:
        patches = self._patch_common(build_proofs=[self.proof, self.proof])
        with patches[0], patches[1], patches[2], patches[3], patches[4], patches[5], patches[6], patches[7], patches[8]:
            first = module.run(self.args)
            self.assertTrue(first["terminal_reached"])
            self.assertEqual(self.stop_calls, 1)
            journal_path = module._journal_path(ATTEMPT)
            journal = module._strict_object(self.records[journal_path], "journal")
            self.assertEqual(journal["state"], "drain-confirmed")
            self.assertEqual(journal["plan_sha256"], module._plan(self.proof)["plan_sha256"])

            resume_patches = [
                patch.object(module, "_selected_context", return_value=(self.selected, self.identity, self.control)),
                patch.object(module, "_read_journal", side_effect=lambda _c, _p: (
                    module._strict_object(self.records[journal_path], "journal"), self.records[journal_path]
                )),
                patch.object(module, "_proof_from_journal", return_value=self.proof),
                patch.object(module, "_validate_journal_pins"),
                patch.object(module, "_inspect_exact_backend", return_value={
                    "Id": BACKEND, "Image": IMAGE, "State": {
                        "StartedAt": self.proof["backend_started_at"], "Running": False,
                    },
                }),
                patch.object(module, "_verify_saved_drain", return_value=journal["drain"]),
                patch.object(module, "_verify_frontend_unchanged"),
                patch.object(module, "_resume_pins_from_journal", return_value=self.pins),
                patch.object(module, "_publish_recovery_and_activation_terminal", side_effect=lambda *a: {
                    "terminal_reached": True, "journal_state": a[2]["state"],
                }),
            ]
            with resume_patches[0], resume_patches[1], resume_patches[2], resume_patches[3], \
                    resume_patches[4], resume_patches[5], resume_patches[6], resume_patches[7], resume_patches[8]:
                second = module.run(self.args)
            self.assertTrue(second["terminal_reached"])
            self.assertEqual(self.stop_calls, 1)

    def test_prepared_barrier_failure_is_resumable_but_stop_issued_running_is_not_replayed(self) -> None:
        changed = dict(self.proof, current_raw=b"changed marker/current")
        patches = self._patch_common(build_proofs=[self.proof, changed])
        with patches[0], patches[1], patches[2], patches[3], patches[4], patches[5], patches[6], patches[7], patches[8]:
            with self.assertRaises(ControlOutcomeUnknown):
                module.run(self.args)
            journal_path = module._journal_path(ATTEMPT)
            journal = module._strict_object(self.records[journal_path], "journal")
            self.assertEqual(journal["state"], "prepared")
            self.assertEqual(self.stop_calls, 0)

            running = {"Id": BACKEND, "Image": IMAGE, "State": {
                "StartedAt": self.proof["backend_started_at"], "Running": True,
            }}
            def stop_and_track(*args: str, **kwargs: object):
                if args and args[0] == "stop":
                    self.stop_calls += 1
                return subprocess.CompletedProcess(args, 0)

            resume_patches = [
                patch.object(module, "_selected_context", return_value=(self.selected, self.identity, self.control)),
                patch.object(module, "_read_journal", side_effect=lambda _c, _p: (
                    module._strict_object(self.records[journal_path], "journal"), self.records[journal_path]
                )),
                patch.object(module, "_proof_from_journal", return_value=self.proof),
                patch.object(module, "_validate_journal_pins"),
                patch.object(module, "_inspect_exact_backend", return_value=running),
                patch.object(module, "_build_proof", return_value=self.proof),
                patch.object(module, "docker_capture", side_effect=stop_and_track),
                patch.object(module, "_validate_stopped_incarnation", side_effect=ControlOutcomeUnknown("test stop confirmed")),
            ]
            with resume_patches[0], resume_patches[1], resume_patches[2], resume_patches[3], \
                    resume_patches[4], resume_patches[5], resume_patches[6], resume_patches[7]:
                with self.assertRaises(ControlOutcomeUnknown):
                    module.run(self.args)
            journal = module._strict_object(self.records[journal_path], "journal")
            self.assertEqual(journal["state"], "stop-command-confirmed")
            self.assertEqual(self.stop_calls, 1)

            issued = dict(journal, state="stop-issued", stop_response="pending")
            self.records[journal_path] = canonical(issued) + b"\n"
            with patch.object(module, "_selected_context", return_value=(self.selected, self.identity, self.control)), \
                 patch.object(module, "_read_journal", return_value=(issued, self.records[journal_path])), \
                 patch.object(module, "_proof_from_journal", return_value=self.proof), \
                 patch.object(module, "_validate_journal_pins"), \
                 patch.object(module, "_inspect_exact_backend", return_value=running), \
                 patch.object(module, "docker_capture") as capture:
                with self.assertRaises(ControlOutcomeUnknown):
                    module.run(self.args)
                capture.assert_not_called()

    def test_stale_review_digest_does_not_create_journal_or_stop(self) -> None:
        args = _args(self.proof, digest="0" * 64)
        patches = self._patch_common(build_proofs=[self.proof])
        with patches[0], patches[1], patches[2], patches[3], patches[4], patches[5], patches[6], patches[7], patches[8]:
            with self.assertRaises(module.CancelledActivationRecoveryError):
                module.run(args)
        self.assertEqual(self.records, {})
        self.assertEqual(self.stop_calls, 0)

    def test_inprocess_stop_issues_only_pinned_sigterm_command(self) -> None:
        proof = _inprocess_fdm_proof(self.control)
        args = _args(proof)
        plan = module._plan(proof)
        journal = module._initial_journal(args, proof, plan, self.control)
        commands: list[tuple[tuple[object, ...], dict[str, object]]] = []

        def capture(*argv: object, **kwargs: object):
            commands.append((argv, kwargs))
            return subprocess.CompletedProcess(argv, 0, stdout=b"", stderr=b"")

        def publish(_control: object, _path: str, document: object, *, expected_raw: bytes | None):
            return canonical(dict(document)) + b"\n"

        with patch.object(module, "_publish_cas", side_effect=publish), \
             patch.object(module, "docker_capture", side_effect=capture), \
             patch.object(module, "_wait_for_cooperative_sigterm", return_value={"State": {"Running": False}}):
            issued, _ = module._issue_backend_stop(
                args, self.control, proof, journal, canonical(journal) + b"\n",
            )

        self.assertEqual(len(commands), 1)
        self.assertEqual(commands[0][0], ("kill", "--signal=TERM", BACKEND))
        self.assertEqual(issued["stop_command"], ["docker", "kill", "--signal=TERM", BACKEND])
        self.assertEqual(issued["stop_response"], "confirmed")
        self.assertEqual(issued["state"], "stop-command-confirmed")
        self.assertGreater(issued["stop_observation_deadline_at"], issued["stop_issued_at"])

    def test_inprocess_resume_waits_without_resending_and_refuses_changed_incarnation(self) -> None:
        proof = _inprocess_fdm_proof(self.control)
        args = _args(proof)
        plan = module._plan(proof)
        journal = module._initial_journal(args, proof, plan, self.control)
        journal.update(
            state="stop-issued",
            stop_response="pending",
            stop_issued_at=100.0,
            stop_observation_deadline_at=160.0,
        )
        journal_path = module._journal_path(ATTEMPT)
        raw = canonical(journal) + b"\n"

        with patch.object(module, "_selected_context", return_value=(self.selected, self.identity, self.control)), \
             patch.object(module, "_read_journal", return_value=(journal, raw)), \
             patch.object(module, "_proof_from_journal", return_value=proof), \
             patch.object(module, "_validate_journal_pins"), \
             patch.object(module, "_inspect_exact_backend", return_value={
                 "Id": BACKEND, "Image": IMAGE, "State": {
                     "StartedAt": proof["backend_started_at"], "Running": True,
                 },
             }), \
             patch.object(module, "_wait_for_cooperative_sigterm", side_effect=ControlOutcomeUnknown("deadline")) as wait, \
             patch.object(module, "docker_capture") as capture:
            with self.assertRaises(ControlOutcomeUnknown):
                module.run(args)
        wait.assert_called_once_with(proof, journal)
        capture.assert_not_called()
        self.assertEqual(journal["state"], "stop-issued")
        self.assertEqual(journal["stop_command"], ["docker", "kill", "--signal=TERM", BACKEND])
        self.assertEqual(raw, canonical(journal) + b"\n")

    def test_inprocess_sigterm_observation_refuses_changed_backend_incarnation(self) -> None:
        proof = _inprocess_fdm_proof(self.control)
        journal = module._initial_journal(_args(proof), proof, module._plan(proof), self.control)
        journal.update(
            state="stop-issued",
            stop_command=["docker", "kill", "--signal=TERM", BACKEND],
            stop_issued_at=100.0,
            stop_observation_deadline_at=100.0 + module.COOPERATIVE_SIGTERM_OBSERVATION_SECONDS,
        )
        changed = {"Id": "9" * 64, "Image": IMAGE, "State": {
            "StartedAt": proof["backend_started_at"], "Running": True,
        }}
        with patch.object(module, "_inspect_exact_backend", return_value=changed):
            with self.assertRaises(module.CancelledActivationRecoveryError):
                module._wait_for_cooperative_sigterm(proof, journal)

    def test_inprocess_sigterm_timeout_retains_journal_without_escalation(self) -> None:
        clock = {"now": 100.0}

        class FakeTime:
            @staticmethod
            def time() -> float:
                return clock["now"]

            @staticmethod
            def sleep(duration: float) -> None:
                clock["now"] += duration

        with patch.object(module, "COOPERATIVE_SIGTERM_OBSERVATION_SECONDS", 2):
            proof = _inprocess_fdm_proof(self.control)
            args = _args(proof)
            plan = module._plan(proof)
            journal = module._initial_journal(args, proof, plan, self.control)
            journal.update(
                state="stop-command-confirmed",
                stop_response="confirmed",
                stop_issued_at=100.0,
                stop_observation_deadline_at=102.0,
            )
            before = dict(journal)
            running = {"Id": BACKEND, "Image": IMAGE, "State": {
                "StartedAt": proof["backend_started_at"], "Running": True,
            }}
            with patch.object(module, "time", FakeTime), \
                 patch.object(module, "_inspect_exact_backend", return_value=running) as inspect, \
                 patch.object(module, "_publish_cas") as publish, \
                 patch.object(module, "docker_capture") as capture:
                with self.assertRaisesRegex(ControlOutcomeUnknown, "journal and resources are retained"):
                    module._wait_for_cooperative_sigterm(proof, journal)

            self.assertEqual(clock["now"], 102.0)
            self.assertEqual(inspect.call_count, 3)
            publish.assert_not_called()
            capture.assert_not_called()
            self.assertEqual(journal, before)

    def test_recovery_and_original_terminal_publication_resume_after_release_loss(self) -> None:
        proof = self.proof
        plan = module._plan(proof)
        journal = {
            "schema": module.JOURNAL_SCHEMA,
            "state": "drain-confirmed",
            "journal_path": module._journal_path(ATTEMPT),
            "plan": plan,
            "drain": {
                "backend_container": BACKEND,
                "image_id": IMAGE,
                "backend_started_at": proof["backend_started_at"],
                "backend_exit_code": 0,
                "process_receipt_sha256": "9" * 64,
            },
            "docker_stop_command_return_code": 0,
            "stop_response": "confirmed",
        }
        records = {
            "activation/attempts/" + ATTEMPT + "/receipt.json": proof["receipt_raw"],
            "activation/attempts/" + ATTEMPT + "/result.json": proof["result_raw"],
            "activation/current.json": proof["current_raw"],
        }
        helper_active = [proof["active_raw"], proof["active_raw"], None]
        release_results = [False, True]
        preserved: list[dict[str, object]] = []

        def read(_control: object, path: str, *, optional: bool = False, maximum: int = 0):
            value = records.get(path)
            if value is None and not optional:
                raise AssertionError("missing test control record " + path)
            return value

        def publish(_control: object, path: str, document: object, *, expected_raw: bytes | None):
            old = records.get(path)
            if expected_raw is None:
                if old is not None:
                    if old == canonical(dict(document)) + b"\n":
                        return old
                    raise AssertionError("unexpected immutable record collision")
            elif old != expected_raw:
                raise AssertionError("CAS mismatch")
            raw = canonical(dict(document)) + b"\n"
            records[path] = raw
            return raw

        def validate_active(*_args: object, **_kwargs: object):
            return helper_active.pop(0)

        def preserve(_control: object, _attempt: str, pins: dict[str, object]):
            self.assertEqual(records["activation/attempts/" + ATTEMPT + "/receipt.json"], pins["receipt_raw"])
            self.assertEqual(records["activation/attempts/" + ATTEMPT + "/result.json"], pins["result_raw"])
            self.assertEqual(records["activation/current.json"], pins["activation_current_raw"])
            expected_terminal = pins.get("activation_terminal_raw")
            if expected_terminal is not None:
                self.assertEqual(records["activation/attempts/" + ATTEMPT + "/terminal.json"], expected_terminal)
            preserved.append(dict(pins))

        with patch.object(module, "_read_control_bytes", side_effect=read), \
             patch.object(module, "_publish_cas", side_effect=publish), \
             patch.object(module, "_preserve_original_records", side_effect=preserve), \
             patch.object(module, "_verify_frontend_unchanged"), \
             patch.object(module, "_validate_helper_and_active", side_effect=validate_active), \
             patch.object(module, "_wait_retirement_lease_release", side_effect=lambda *a, **k: release_results.pop(0)):
            with self.assertRaises(ControlOutcomeUnknown):
                module._publish_recovery_and_activation_terminal(
                    self.args, proof, journal, b"journal", self.pins, self.control,
                )
            recovery_path = module._recovery_terminal_path(ATTEMPT)
            self.assertEqual(records[recovery_path], records[module.RECOVERY_CURRENT])
            self.assertIn("activation/attempts/" + ATTEMPT + "/terminal.json", records)
            outcome = module._publish_recovery_and_activation_terminal(
                self.args, proof, journal, b"journal", self.pins, self.control,
            )
        self.assertTrue(outcome["active_lease_released"])
        self.assertTrue(outcome["original_records_preserved"])
        terminal = json.loads(records["activation/attempts/" + ATTEMPT + "/terminal.json"])
        self.assertEqual(terminal["activation_state"], module.ACTIVATION_TERMINAL_STATE)
        self.assertEqual(terminal["state"], "failed-confirmed")
        self.assertEqual(terminal["cancelled_recovery_sha256"], hashlib.sha256(records[module.RECOVERY_CURRENT]).hexdigest())
        self.assertGreaterEqual(len(preserved), 3)


class CancelledActivationRotationPublicationTests(unittest.TestCase):
    def test_rotation_publication_boundaries_resume_without_repeating_stop(self):
        import docker_volume_cancelled_activation_guard as guard
        import docker_volume_unclaimed_cancellation as immutable
        import test_docker_volume_cancelled_activation_guard as fixtures
        from contextlib import ExitStack

        for boundary in ["immutable", "current", "activation", "release"]:
            with self.subTest(boundary=boundary), ExitStack() as stack:
                control, old = fixtures._record_fixture()
                old_raw = control.raw_files[guard.RECORD]
                generation = fixtures._install_archive(control, old, fixtures.ARCHIVE_ATTEMPT_A)
                anchor_path = "cancelled-activation-recovery/archives/" + old["activation_attempt"] + ".json"
                anchor = {"schema": "fullmag.cancelled-activation-archive.v1",
                          "recovery_sha256": hashlib.sha256(canonical(old)).hexdigest(),
                          "generation": generation}
                control.files[anchor_path] = anchor
                control.raw_files[anchor_path] = fixtures._raw(anchor)
                stack.enter_context(patch.object(guard, "_read_control_bytes", side_effect=fixtures._read_control_bytes))
                stack.enter_context(patch.object(module, "_read_control_bytes", side_effect=fixtures._read_control_bytes))

                def publish_immutable(c, path, raw):
                    if path in c.raw_files and c.raw_files[path] != raw:
                        raise AssertionError("immutable history changed")
                    c.raw_files[path] = raw
                    c.files[path] = json.loads(raw)
                stack.enter_context(patch.object(immutable, "_publish_immutable", side_effect=publish_immutable))
                new_attempt = "b" * 32
                pin = guard.qualified_previous(control, hashlib.sha256(old_raw).hexdigest(), new_attempt)
                guard.preserve_previous(control, pin)
                proof = _proof(control)
                proof["receipt"]["attempt"] = new_attempt
                proof["receipt_raw"] = canonical(proof["receipt"]) + b"\n"
                proof["receipt_sha256"] = hashlib.sha256(proof["receipt_raw"]).hexdigest()
                proof["active_raw"] = new_attempt.encode()
                proof["terminal_path"] = "activation/attempts/" + new_attempt + "/terminal.json"
                proof["previous_recovery"] = pin
                args = _args(proof)
                args.activation_attempt = new_attempt
                args.previous_recovery_sha256 = pin["recovery_sha256"]
                plan = module._plan(proof)
                journal = module._initial_journal(args, proof, plan, control)
                self.assertEqual(plan["previous_recovery"], pin)
                self.assertEqual(journal["previous_recovery"], pin)
                saved_sha = args.previous_recovery_sha256
                args.previous_recovery_sha256 = "f" * 64
                with self.assertRaises(BuildControlError):
                    module._journal_rotation(args, journal)
                args.previous_recovery_sha256 = saved_sha
                journal.update(state="drain-confirmed", drain={
                    "backend_container": BACKEND, "image_id": IMAGE,
                    "backend_started_at": proof["backend_started_at"],
                    "backend_exit_code": 0, "process_receipt_sha256": "9" * 64,
                }, docker_stop_command_return_code=0, stop_response="confirmed")
                for path, raw in {
                    "activation/attempts/" + new_attempt + "/receipt.json": proof["receipt_raw"],
                    "activation/attempts/" + new_attempt + "/result.json": proof["result_raw"],
                    "activation/current.json": proof["current_raw"],
                }.items():
                    control.raw_files[path] = raw
                recovery_path = module._recovery_terminal_path(new_attempt)
                failed = [False]

                def publish(c, path, document, *, expected_raw):
                    self.assertEqual(c.raw_files.get(path), expected_raw)
                    raw = canonical(document) + b"\n"
                    c.raw_files[path] = raw
                    c.files[path] = dict(document)
                    stage = {recovery_path: "immutable", guard.RECORD: "current",
                             proof["terminal_path"]: "activation"}.get(path)
                    if stage == boundary and not failed[0]:
                        failed[0] = True
                        raise ControlOutcomeUnknown("publication response lost")
                    return raw
                stack.enter_context(patch.object(module, "_publish_cas", side_effect=publish))
                stack.enter_context(patch.object(module, "_verify_frontend_unchanged"))
                stack.enter_context(patch.object(module, "_validate_helper_and_active", return_value=proof["active_raw"]))
                def release(*a, **kw):
                    if boundary == "release" and not failed[0]:
                        failed[0] = True
                        return False
                    return True
                stack.enter_context(patch.object(module, "_wait_retirement_lease_release", side_effect=release))
                pins = {"receipt": proof["receipt"], "receipt_raw": proof["receipt_raw"],
                        "result_raw": proof["result_raw"], "activation_current_raw": proof["current_raw"],
                        "activation_terminal_raw": None}
                with self.assertRaises(ControlOutcomeUnknown):
                    module._publish_recovery_and_activation_terminal(args, proof, journal, b"journal", pins, control)
                if boundary == "immutable":
                    self.assertEqual(control.raw_files[guard.RECORD], old_raw)
                pins["activation_terminal_raw"] = control.raw_files.get(proof["terminal_path"])
                stack.enter_context(patch.object(module, "_selected_context", return_value=(proof["selected"], proof["identity"], control)))
                stack.enter_context(patch.object(module, "_read_journal", return_value=(journal, canonical(journal) + b"\n")))
                stack.enter_context(patch.object(module, "_proof_from_journal", return_value=proof))
                stack.enter_context(patch.object(module, "_validate_journal_pins"))
                stack.enter_context(patch.object(module, "_inspect_exact_backend", return_value={
                    "Id": BACKEND, "Image": IMAGE,
                    "State": {"Running": False, "StartedAt": proof["backend_started_at"]}}))
                stack.enter_context(patch.object(module, "_verify_saved_drain", return_value=journal["drain"]))
                stack.enter_context(patch.object(module, "_resume_pins_from_journal", return_value=pins))
                stop = stack.enter_context(patch.object(module, "_issue_backend_stop", side_effect=AssertionError("stop replay")))
                outcome = module._apply(args)
                stop.assert_not_called()
                self.assertEqual(outcome["schema"], guard.SCHEMA_V2)
                self.assertEqual(control.raw_files[pin["history_path"]], old_raw)
                successor = guard.read_record(control)
                self.assertEqual(successor["previous_recovery"], pin)
                self.assertNotEqual(successor["schema"], guard.SCHEMA)  # v1 readers reject this schema.
                saved_index = control.raw_files.pop(pin["request_index_path"])
                with self.assertRaises(BuildControlError):
                    guard.read_record(control)
                control.raw_files[pin["request_index_path"]] = saved_index
                for kw in [{"request_id": old["request_id"]}, {"reuse_state": {"state": old["state_root"]}}]:
                    with self.assertRaises(BuildControlError):
                        guard.assert_start_allowed(control, **kw)


if __name__ == "__main__":
    unittest.main()
