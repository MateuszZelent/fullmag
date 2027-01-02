"""Contract and unit tests for managed Docker DEV MCP verification (P00-P20)."""
from __future__ import annotations

import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest import mock

SCRIPTS_DIR = Path(__file__).resolve().parent
REPO_ROOT = SCRIPTS_DIR.parent
if str(SCRIPTS_DIR) not in sys.path:
    sys.path.insert(0, str(SCRIPTS_DIR))

from docker_build_control import BuildControlError
import docker_mcp_checks as mcp_checks


def _completed_guest(returncode: int, stdout: bytes, stderr: bytes, command: tuple[str, ...]):
    nonce = command[command.index("qa") + 1]
    marker = f"\nFULLMAG_QA_EXIT={nonce}:{returncode}\n".encode("utf-8")
    return subprocess.CompletedProcess(command, returncode, stdout, stderr + marker)


def _sample_identity(
    project: str = "fullmag-worktree-fullmag-mcp-observer-ad9570eec15b0730",
    worktree_id: str = "fullmag-mcp-observer-ad9570eec15b0730",
    source_root: str = "/home/mateuszz/git/worktrees/fullmag-mcp-observer",
) -> dict[str, str]:
    return {
        "project_name": project,
        "network_name": project + "_fullmag",
        "project_id": "fullmag-491239141f66e58a",
        "worktree_id": worktree_id,
        "checkout_kind": "worktree",
        "source_root": source_root,
        "registered_name": worktree_id,
    }


def _sample_backend_document(
    identity: dict[str, str],
    *,
    running: bool = True,
    status: str = "running",
    exit_code: int = 0,
    health: str = "healthy",
    paused: bool = False,
    restarting: bool = False,
    dead: bool = False,
    oom_killed: bool = False,
    control_volume: str = "fullmag-build-control-test",
    source_mount: str | None = None,
    source_env: str | None = None,
    label_overrides: dict[str, str] | None = None,
) -> dict:
    labels = {
        "com.docker.compose.project": identity["project_name"],
        "com.docker.compose.service": "backend",
        "org.fullmag.compose.project": identity["project_name"],
        "org.fullmag.source.project-id": identity["project_id"],
        "org.fullmag.source.worktree-id": identity["worktree_id"],
        "org.fullmag.source.checkout-kind": identity["checkout_kind"],
    }
    if label_overrides:
        labels.update(label_overrides)
    resolved_source = source_mount if source_mount is not None else identity["source_root"]
    resolved_env = source_env if source_env is not None else identity["source_root"]
    state = {
        "Running": running,
        "Status": status,
        "Pid": 1234 if running else 0,
        "ExitCode": exit_code,
        "Paused": paused,
        "Restarting": restarting,
        "Dead": dead,
        "OOMKilled": oom_killed,
        "StartedAt": "2027-01-01T21:00:00Z",
    }
    if health:
        state["Health"] = {"Status": health}
    return {
        "Id": "a" * 64,
        "Image": "sha256:" + "b" * 64,
        "State": state,
        "Config": {
            "Labels": labels,
            "Env": [
                f"FULLMAG_SOURCE_HOST_ROOT={resolved_env}",
                "FULLMAG_DOCKER_ROLE=backend",
                f"FULLMAG_TOOLCHAIN_IMAGE_ID=sha256:{'c' * 64}",
            ],
        },
        "Mounts": [
            {
                "Destination": "/opt/fullmag/source",
                "Type": "bind",
                "Source": resolved_source,
                "RW": False,
            },
            {
                "Destination": "/build",
                "Type": "volume",
                "Name": control_volume,
                "RW": True,
                "SubPath": "private/backend",
            },
            {
                "Destination": "/opt/fullmag/control",
                "Type": "volume",
                "Name": control_volume,
                "RW": True,
                "SubPath": "",
            },
        ],
    }


class SelectionAndOwnershipTests(unittest.TestCase):
    def test_rejects_foreign_group_and_empty_selection(self):
        for invalid in (None, "", "   ", "P21", "P-1", "p00", "all", "P00; rm -rf /", "P00 "):
            with self.subTest(case_id=invalid):
                with self.assertRaises(BuildControlError):
                    mcp_checks.select_case(invalid)

        identity = _sample_identity()
        active_record = {
            "worktree_id": identity["worktree_id"],
            "repo_root": identity["source_root"],
            "state": "active",
            "owner": "antigravity",
        }
        # Valid ownership succeeds.
        mcp_checks.validate_group_ownership(
            identity,
            expected_project=identity["project_name"],
            observed_container=_sample_backend_document(identity),
            registry_record=active_record,
        )

        # Foreign Compose project pin is rejected.
        with self.assertRaisesRegex(BuildControlError, "Foreign Compose group"):
            mcp_checks.validate_group_ownership(
                identity,
                expected_project="fullmag-worktree-foreign-0000000000000000",
                registry_record=active_record,
            )

        # Foreign container labels or bind mount are rejected.
        foreign_cases = (
            {"label_overrides": {"com.docker.compose.project": "fullmag-master"}},
            {"label_overrides": {"org.fullmag.compose.project": "fullmag-master"}},
            {"label_overrides": {"org.fullmag.source.worktree-id": "other-worktree-1234"}},
            {"label_overrides": {"org.fullmag.source.project-id": "fullmag-0000000000000000"}},
            {"source_mount": "/home/mateuszz/git/fullmag"},
            {"source_env": "/home/mateuszz/git/worktrees/other"},
        )
        for kwargs in foreign_cases:
            with self.subTest(foreign=kwargs):
                with self.assertRaises(BuildControlError):
                    mcp_checks.validate_group_ownership(
                        identity,
                        observed_container=_sample_backend_document(identity, **kwargs),
                        registry_record=active_record,
                    )

        # Missing, retired, or mismatched worktree registry record is rejected.
        for bad_record in (
            None,
            {**active_record, "state": "completed"},
            {**active_record, "worktree_id": "other-worktree"},
            {**active_record, "repo_root": "/home/mateuszz/git/worktrees/other"},
        ):
            with self.subTest(registry_record=bad_record):
                with self.assertRaises(BuildControlError):
                    mcp_checks.validate_group_ownership(identity, registry_record=bad_record)

    def test_closed_catalog_covers_p00_through_p20_and_uses_fullmag_api_bin_target(self):
        expected_ids = tuple(f"P{index:02d}" for index in range(21))
        self.assertEqual(mcp_checks.ALLOWED_CASE_IDS, expected_ids)
        self.assertEqual(tuple(mcp_checks.MCP_CASE_CATALOG.keys()), expected_ids)

        self.assertEqual(mcp_checks.select_case("P00").execution_kind, "interpreted")
        self.assertEqual(mcp_checks.select_case("P09").execution_kind, "acceptance")
        for index in range(1, 21):
            case_id = f"P{index:02d}"
            spec = mcp_checks.select_case(case_id)
            self.assertTrue(spec.commands, f"{case_id} must declare explicit commands")
            if index != 9:
                self.assertEqual(spec.execution_kind, "compiled")

        # fullmag-api sets `[lib] test = false`, so every fullmag-api Cargo test
        # command MUST target `--bin fullmag-api` (never `--lib`).
        api_commands = 0
        for case_id in expected_ids:
            spec = mcp_checks.select_case(case_id)
            for cmd in spec.commands:
                if cmd.runner == "cargo-test" and cmd.package == "fullmag-api":
                    api_commands += 1
                    self.assertIn("--bin", cmd.argv)
                    self.assertIn("fullmag-api", cmd.argv)
                    self.assertNotIn("--lib", cmd.argv)
        self.assertGreaterEqual(api_commands, 6)

        # Spot-check mandatory P01-P08 required test names from the plan.
        self.assertIn(
            "discover_and_direct_list",
            mcp_checks.select_case("P01").commands[0].required_tests,
        )
        self.assertIn(
            "wire_budget_includes_text_copy",
            mcp_checks.select_case("P02").commands[1].required_tests,
        )
        self.assertIn(
            "explicit_target_survives_tab_switch",
            mcp_checks.select_case("P04").commands[0].required_tests,
        )
        self.assertIn(
            "cold_read_is_inert",
            mcp_checks.select_case("P05").commands[0].required_tests,
        )
        self.assertIn(
            "limit_is_not_convergence",
            mcp_checks.select_case("P06").commands[0].required_tests,
        )
        self.assertIn(
            "fem_and_modal_stopping_metrics_project_cleanly",
            mcp_checks.select_case("P06").commands[1].required_tests,
        )
        self.assertIn(
            "unrepresented_non_catalog_metric_preserves_stage_as_partial",
            mcp_checks.select_case("P06").commands[1].required_tests,
        )
        self.assertIn(
            "contradictory_or_corrupt_stage_metrics_fail_closed",
            mcp_checks.select_case("P06").commands[1].required_tests,
        )
        self.assertIn(
            "exclusive_compiled_lock_blocks_compute_admission_and_release_restores_it",
            mcp_checks.select_case("P03").commands[-1].required_tests,
        )
        self.assertIn(
            "test_label_only_pass_bundle_returns_not_verified_and_nonzero_exit",
            mcp_checks.select_case("P09").commands[0].required_tests,
        )
        self.assertIn(
            "revoke_during_read",
            mcp_checks.select_case("P08").commands[0].required_tests,
        )
        # P08 Node gateway contract MUST explicitly force TAP reporter for Node 24+.
        p08_gateway = mcp_checks.select_case("P08").commands[-1]
        self.assertEqual(p08_gateway.runner, "node-test")
        self.assertIn("--test-reporter=tap", p08_gateway.argv)
        self.assertIn("origin_checked_before_rewrite", p08_gateway.required_tests)


class ZeroTestAndResultParserTests(unittest.TestCase):
    def test_cargo_zero_tests_fails_closed(self):
        out = "running 0 tests\n\ntest result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n"
        parsed = mcp_checks.parse_test_counts("cargo-test", out, "")
        self.assertFalse(parsed["ok"])
        self.assertEqual(parsed["reason"], "zero_tests_executed")
        self.assertEqual(parsed["executed"], 0)

    def test_cargo_missing_or_ignored_required_test_fails_closed(self):
        out = (
            "running 2 tests\n"
            "test discover_and_direct_list ... ok\n"
            "test reject_header_mismatch_before_dispatch ... ignored\n"
            "test result: ok. 1 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out;\n"
        )
        parsed = mcp_checks.parse_test_counts(
            "cargo-test",
            out,
            "",
            required_tests=(
                "discover_and_direct_list",
                "reject_header_mismatch_before_dispatch",
                "legacy_handshake_is_explicit",
            ),
        )
        self.assertFalse(parsed["ok"])
        self.assertEqual(parsed["reason"], "missing_or_failed_required_tests")
        self.assertEqual(
            parsed["missing_required_tests"],
            ["reject_header_mismatch_before_dispatch", "legacy_handshake_is_explicit"],
        )

    def test_cargo_all_required_tests_passing_succeeds(self):
        out = (
            "running 3 tests\n"
            "test transport::discover_and_direct_list ... ok\n"
            "test transport::reject_header_mismatch_before_dispatch ... ok\n"
            "test transport::legacy_handshake_is_explicit ... ok\n"
            "test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out;\n"
        )
        parsed = mcp_checks.parse_test_counts(
            "cargo-test",
            out,
            "",
            required_tests=(
                "discover_and_direct_list",
                "reject_header_mismatch_before_dispatch",
                "legacy_handshake_is_explicit",
            ),
        )
        self.assertTrue(parsed["ok"])
        self.assertEqual(parsed["executed"], 3)
        self.assertEqual(parsed["passed"], 3)
        self.assertEqual(parsed["failed"], 0)

    def test_python_unittest_zero_tests_and_skip_and_required_check(self):
        zero = mcp_checks.parse_test_counts("python-unittest", "", "Ran 0 tests in 0.000s\n\nOK\n")
        self.assertFalse(zero["ok"])
        self.assertEqual(zero["reason"], "zero_tests_executed")

        skipped = mcp_checks.parse_test_counts(
            "python-unittest",
            "",
            "test_rejects_foreign_group_and_empty_selection (test_docker_mcp_checks.T) ... ok\n"
            "Ran 2 tests in 0.01s\n\nOK (skipped=1)\n",
            required_tests=("test_rejects_foreign_group_and_empty_selection",),
        )
        self.assertFalse(skipped["ok"])
        self.assertEqual(skipped["reason"], "skipped_tests_present")

        passing = mcp_checks.parse_test_counts(
            "python-unittest",
            "",
            "test_rejects_foreign_group_and_empty_selection (test_docker_mcp_checks.T) ... ok\n"
            "\n----------------------------------------------------------------------\n"
            "Ran 1 test in 0.012s\n\nOK\n",
            required_tests=("test_rejects_foreign_group_and_empty_selection",),
        )
        self.assertTrue(passing["ok"])
        self.assertEqual(passing["executed"], 1)
        self.assertEqual(passing["passed"], 1)

        with_docstring = mcp_checks.parse_test_counts(
            "python-unittest",
            "",
            "test_rejects_foreign_group_and_empty_selection (test_docker_mcp_checks.T)\n"
            "Ensure foreign Compose groups and empty selections fail closed. ... ok\n"
            "\n----------------------------------------------------------------------\n"
            "Ran 1 test in 0.012s\n\nOK\n",
            required_tests=("test_rejects_foreign_group_and_empty_selection",),
        )
        self.assertTrue(with_docstring["ok"])
        self.assertEqual(with_docstring["executed"], 1)

    def test_bound_log_bytes_truncates_oversized_logs_within_document_limit(self):
        small, truncated = mcp_checks._bound_log_bytes(b"hello", maximum=64)
        self.assertFalse(truncated)
        self.assertEqual(small, b"hello")

        big, truncated = mcp_checks._bound_log_bytes(b"a" * 200 + b"TAIL", maximum=128)
        self.assertTrue(truncated)
        self.assertEqual(len(big), 128)
        self.assertTrue(big.startswith(b"[fullmag-mcp-check] log truncated"))
        self.assertTrue(big.endswith(b"TAIL"))

    def test_node_test_zero_tests_and_required_check(self):
        zero = mcp_checks.parse_test_counts("node-test", "# tests 0\n# pass 0\n# fail 0\n", "")
        self.assertFalse(zero["ok"])
        self.assertEqual(zero["reason"], "zero_tests_executed")

        ok_out = (
            "ok 1 - origin_checked_before_rewrite\n"
            "# tests 1\n# pass 1\n# fail 0\n# skipped 0\n"
        )
        parsed = mcp_checks.parse_test_counts(
            "node-test", ok_out, "", required_tests=("origin_checked_before_rewrite",)
        )
        self.assertTrue(parsed["ok"])
        self.assertEqual(parsed["executed"], 1)


class BackendStateAndActiveSolvePreflightTests(unittest.TestCase):
    def test_refuses_active_solve_and_invalid_states_without_restart(self):
        identity = _sample_identity()
        control = mock.MagicMock(project=identity["project_name"], volume="fullmag-build-control-test", namespace="")
        healthy = _sample_backend_document(identity, running=True, health="healthy")

        # Active Solve, active queue, live solver process, or active ledger reservation must refuse.
        busy_probes = (
            {
                "phase": "api-live",
                "api_health": "ok",
                "active_solve": True,
                "active_run_status": "running",
                "active_queue_items": 0,
                "solver_processes": [],
                "active_reservations": 0,
                "active_local_leases": 0,
            },
            {
                "phase": "api-live",
                "api_health": "ok",
                "active_solve": False,
                "active_run_status": None,
                "active_queue_items": 1,
                "solver_processes": [],
                "active_reservations": 0,
                "active_local_leases": 0,
            },
            {
                "phase": "api-live",
                "api_health": "ok",
                "active_solve": False,
                "active_run_status": None,
                "active_queue_items": 0,
                "solver_processes": ["fullmag-api-accepted-worker"],
                "active_reservations": 0,
                "active_local_leases": 0,
            },
            {
                "phase": "api-live",
                "api_health": "ok",
                "active_solve": False,
                "active_run_status": None,
                "active_queue_items": 0,
                "solver_processes": [],
                "active_reservations": 1,
                "active_local_leases": 0,
            },
        )
        for probe in busy_probes:
            with self.subTest(probe=probe):
                with self.assertRaisesRegex(BuildControlError, "active Solve|active solver|active reservation|active queue"):
                    mcp_checks.admit_backend_state(
                        healthy,
                        control,
                        execution_kind="compiled",
                        quiescence_probe=lambda *_a, **_k: probe,
                    )

        # Authenticated/failing API probe errors (e.g. HTTP 401/500 on /v2/platform/health
        # or /v2/platform/compute/queue) MUST fail closed rather than treating the API as idle.
        for err_probe in (
            {"phase": "api-error", "probe_error": "platform_health_status_401_invalid"},
            {"phase": "api-live", "api_health": "ok", "probe_error": "compute_queue_status_401_invalid"},
            {"phase": "api-live", "api_health": "ok", "probe_error": "current_run_status_500_invalid"},
            {"phase": "api-error", "probe_error": "healthz_failed_status_503_bad_payload"},
        ):
            with self.subTest(probe_error=err_probe):
                with self.assertRaisesRegex(BuildControlError, "failed closed"):
                    mcp_checks.admit_backend_state(
                        healthy,
                        control,
                        execution_kind="compiled",
                        quiescence_probe=lambda *_a, **_k: err_probe,
                    )

        # Verify the guest probe script checks /healthz first and uses FULLMAG_API_AUTH_TOKEN.
        self.assertIn("/healthz", mcp_checks._QUIESCENCE_PROBE_SCRIPT)
        self.assertIn("FULLMAG_API_AUTH_TOKEN", mcp_checks._QUIESCENCE_PROBE_SCRIPT)
        self.assertIn("Authorization", mcp_checks._QUIESCENCE_PROBE_SCRIPT)

        # Compiled check refuses absent or stopped backend (never restarts!).
        stopped = _sample_backend_document(identity, running=False, status="exited", exit_code=0, health="")
        for observed in (None, stopped):
            with self.subTest(observed=bool(observed)):
                with self.assertRaisesRegex(BuildControlError, "no autonomous start/restart"):
                    mcp_checks.admit_backend_state(observed, control, execution_kind="compiled")

        # Faulty container state refused even for interpreted P00.
        for bad_kwargs in (
            {"paused": True},
            {"restarting": True},
            {"dead": True},
            {"oom_killed": True},
            {"running": False, "status": "exited", "exit_code": 137, "health": ""},
        ):
            with self.subTest(bad_state=bad_kwargs):
                doc = _sample_backend_document(identity, **bad_kwargs)
                with self.assertRaises(BuildControlError):
                    mcp_checks.admit_backend_state(doc, control, execution_kind="interpreted")

    def test_admits_pre_api_and_quiescent_running_and_offline_p00_modes(self):
        identity = _sample_identity()
        control = mock.MagicMock(project=identity["project_name"], volume="fullmag-build-control-test", namespace="")

        # Pre-API backend (starting, API not listening yet, zero solver processes/leases).
        pre_api_doc = _sample_backend_document(identity, running=True, health="starting")
        pre_api_probe = {
            "phase": "pre-api",
            "api_health": None,
            "active_solve": False,
            "active_run_status": None,
            "active_queue_items": 0,
            "solver_processes": [],
            "active_reservations": 0,
            "active_local_leases": 0,
        }
        mode, evidence = mcp_checks.admit_backend_state(
            pre_api_doc,
            control,
            execution_kind="compiled",
            lifecycle_mode="pre-api",
            quiescence_probe=lambda *_a, **_k: pre_api_probe,
        )
        self.assertEqual(mode, "pre-api")
        self.assertEqual(evidence["phase"], "pre-api")

        # Healthy quiescent backend is admitted in auto/quiescent-running, refused in strict pre-api.
        healthy_doc = _sample_backend_document(identity, running=True, health="healthy")
        quiescent_probe = {
            "phase": "api-live",
            "api_health": "ok",
            "active_solve": False,
            "active_run_status": None,
            "active_queue_items": 0,
            "solver_processes": [],
            "active_reservations": 0,
            "active_local_leases": 0,
        }
        mode, _ = mcp_checks.admit_backend_state(
            healthy_doc,
            control,
            execution_kind="compiled",
            lifecycle_mode="auto",
            quiescence_probe=lambda *_a, **_k: quiescent_probe,
        )
        self.assertEqual(mode, "quiescent-running")
        with self.assertRaisesRegex(BuildControlError, "pre-API"):
            mcp_checks.admit_backend_state(
                healthy_doc,
                control,
                execution_kind="compiled",
                lifecycle_mode="pre-api",
                quiescence_probe=lambda *_a, **_k: quiescent_probe,
            )

        # Interpreted P00 admits offline group helper when backend is absent or cleanly stopped.
        stopped_doc = _sample_backend_document(identity, running=False, status="exited", exit_code=0, health="")
        for observed in (None, stopped_doc):
            mode, _ = mcp_checks.admit_backend_state(observed, control, execution_kind="interpreted")
            self.assertEqual(mode, "offline-group-helper")


class VolumeReportAndExecutionTests(unittest.TestCase):
    def _run_mocked_p00(self, *, guest_returncode: int, guest_payload: dict):
        identity = _sample_identity()
        writes: dict[str, object] = {}
        byte_writes: dict[str, bytes] = {}
        control = mock.MagicMock(
            project=identity["project_name"],
            volume="fullmag-build-control-test",
            namespace="",
            identity=identity,
        )
        receipt: dict[str, object] = {}
        operation = {"root": "verification/attempts/" + "d" * 32, "receipt": receipt}
        control.operation.return_value.__enter__.return_value = operation
        control.write.side_effect = lambda rel, doc: writes.__setitem__(rel, json.loads(json.dumps(doc)))
        control.write_bytes.side_effect = lambda rel, data: byte_writes.__setitem__(rel, bytes(data))
        control.read.side_effect = lambda rel, optional=False: (
            {"state": "succeeded", "image_id": "sha256:" + "e" * 64}
            if rel == "toolchain/verified.json"
            else None
        )
        control.helper_args.side_effect = lambda script, name=None: [
            "docker", "run", "--rm", "--entrypoint", "/bin/bash", "sha256:" + "e" * 64, "-c", script
        ]

        args = SimpleNamespace(
            source_root=REPO_ROOT,
            case="P00",
            expected_project=identity["project_name"],
            lifecycle_mode="auto",
        )
        registry_record = {
            "worktree_id": identity["worktree_id"],
            "repo_root": str(REPO_ROOT),
            "state": "active",
            "owner": "antigravity",
        }
        identity = {**identity, "source_root": str(REPO_ROOT)}
        control.identity = identity
        stdout_json = json.dumps(guest_payload).encode("utf-8")

        def fake_docker_capture(*cmd, **kwargs):
            if cmd[:2] == ("ps", "--all"):
                return subprocess.CompletedProcess(cmd, 0, b"", b"")
            if cmd[:2] == ("image", "inspect"):
                return subprocess.CompletedProcess(
                    cmd, 0, json.dumps([{"Id": "sha256:" + "e" * 64}]).encode("utf-8"), b""
                )
            raise AssertionError(f"unexpected docker_capture: {cmd}")

        def fake_bounded_capture(argv, **kwargs):
            script_arg = argv[-1]
            # Extract the QA nonce embedded after `'qa'` in the shell command.
            marker_token = script_arg.split(" qa ", 1)[1].split(" ", 1)[0].strip("'")
            marker = f"\nFULLMAG_QA_EXIT={marker_token}:{guest_returncode}\n".encode("utf-8")
            return subprocess.CompletedProcess(argv, guest_returncode, stdout_json, marker)

        with mock.patch.object(mcp_checks.storage, "resolve_layout", return_value={"storage_root": "/mnt/wsl/storage", "worktree_id": identity["worktree_id"]}), \
                mock.patch.object(mcp_checks, "compose_project_identity", return_value=identity), \
                mock.patch.object(mcp_checks, "_read_worktree_registry_record", return_value=registry_record), \
                mock.patch.object(mcp_checks, "toolchain_configuration", return_value={"services": {"fem-gpu-toolchain": {"build": {"args": {"FULLMAG_CUDA_BASE_IMAGE": "nvidia/cuda@sha256:" + "f" * 64}}}}}), \
                mock.patch.object(mcp_checks, "BuildControl", return_value=control), \
                mock.patch.object(mcp_checks, "docker_capture", side_effect=fake_docker_capture), \
                mock.patch.object(mcp_checks, "bounded_capture", side_effect=fake_bounded_capture), \
                mock.patch.object(mcp_checks, "_source_commit", return_value="f" * 40), \
                mock.patch.object(mcp_checks, "_source_input_hashes", return_value={"scripts/docker_mcp_checks.py": "1" * 64}), \
                mock.patch.object(mcp_checks, "require_host"), \
                mock.patch.object(mcp_checks, "mirror_console"):
            code = mcp_checks.run_mcp_check_unmanaged(args)
        return code, writes, byte_writes, operation

    def test_p00_pass_and_forced_failure_write_volume_reports_never_host_storage(self):
        passing_payload = {
            "exit_code": 0,
            "source_mount_readonly": True,
            "control_mount_writable": True,
            "tmpdir": "/control/verification/mcp-check-tmp",
            "stdout": "",
            "stderr": (
                "test_rejects_foreign_group_and_empty_selection (test_docker_mcp_checks.T) ... ok\n"
                "\n----------------------------------------------------------------------\n"
                "Ran 4 tests in 0.020s\n\nOK\n"
            ),
        }
        code, writes, byte_writes, op = self._run_mocked_p00(
            guest_returncode=0, guest_payload=passing_payload
        )
        self.assertEqual(code, 0)
        report_rel = op["root"] + "/mcp-report.json"
        self.assertIn(report_rel, writes)
        report = writes[report_rel]
        self.assertEqual(report["schema"], mcp_checks.MCP_REPORT_SCHEMA)
        self.assertEqual(report["case_id"], "P00")
        self.assertEqual(report["outcome"], "PASS")
        self.assertEqual(report["test_counts"]["executed"], 4)
        self.assertEqual(report["test_counts"]["passed"], 4)
        self.assertEqual(report["report_location"]["storage"], "docker_control_volume")
        self.assertEqual(report["report_location"]["volume"], "fullmag-build-control-test")
        self.assertEqual(report["report_location"]["path"], report_rel)
        self.assertEqual(report["runtime_qualification"], "NOT VERIFIED")
        self.assertTrue(all(path.startswith("verification/attempts/") for path in writes))
        self.assertTrue(all(path.startswith("verification/attempts/") for path in byte_writes))

        failing_payload = {
            **passing_payload,
            "exit_code": 1,
            "stderr": (
                "test_rejects_foreign_group_and_empty_selection (test_docker_mcp_checks.T) ... FAIL\n"
                "\n----------------------------------------------------------------------\n"
                "Ran 4 tests in 0.020s\n\nFAILED (failures=1)\n"
            ),
        }
        fail_code, fail_writes, _, fail_op = self._run_mocked_p00(
            guest_returncode=0, guest_payload=failing_payload
        )
        self.assertNotEqual(fail_code, 0)
        fail_report = fail_writes[fail_op["root"] + "/mcp-report.json"]
        self.assertEqual(fail_report["outcome"], "FAIL")
        self.assertEqual(fail_report["state"], "failed-confirmed")
        self.assertTrue(fail_report["reason"])

    def test_compiled_p01_busy_lock_and_zero_test_fail_closed_in_volume_report(self):
        identity = _sample_identity(source_root=str(REPO_ROOT))
        backend_doc = _sample_backend_document(identity, running=True, health="healthy")
        registry_record = {
            "worktree_id": identity["worktree_id"],
            "repo_root": str(REPO_ROOT),
            "state": "active",
            "owner": "antigravity",
        }
        quiescent_probe = {
            "phase": "api-live",
            "api_health": "ok",
            "active_solve": False,
            "active_run_status": None,
            "active_queue_items": 0,
            "solver_processes": [],
            "active_reservations": 0,
            "active_local_leases": 0,
        }

        for scenario, rc, stdout, stderr, expected_code, expected_outcome in (
            (
                "busy-lock",
                75,
                b"",
                b"backend build lock is busy, no MCP checks were run for this command.\n",
                75,
                "BLOCKED",
            ),
            (
                "zero-tests",
                0,
                b"running 0 tests\ntest result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out;\n",
                b"",
                1,
                "FAIL",
            ),
        ):
            with self.subTest(scenario=scenario):
                writes: dict[str, object] = {}
                control = mock.MagicMock(
                    project=identity["project_name"],
                    volume="fullmag-build-control-test",
                    namespace="",
                    identity=identity,
                )
                operation = {"root": "verification/attempts/" + "e" * 32, "receipt": {}}
                control.operation.return_value.__enter__.return_value = operation
                control.write.side_effect = lambda rel, doc: writes.__setitem__(rel, json.loads(json.dumps(doc)))
                control.write_bytes.side_effect = lambda rel, data: None

                def fake_docker_capture(*cmd, **kwargs):
                    if cmd[:2] == ("ps", "--all"):
                        return subprocess.CompletedProcess(cmd, 0, (backend_doc["Id"] + "\n").encode("utf-8"), b"")
                    if cmd[0] == "exec" and "_QUIESCENCE" not in str(cmd) and "qa" in cmd:
                        return _completed_guest(rc, stdout, stderr, cmd)
                    if cmd[0] == "exec":
                        return subprocess.CompletedProcess(
                            cmd, 0, json.dumps(quiescent_probe).encode("utf-8"), b""
                        )
                    raise AssertionError(f"unexpected docker_capture: {cmd}")

                args = SimpleNamespace(
                    source_root=REPO_ROOT,
                    case="P01",
                    expected_project=identity["project_name"],
                    lifecycle_mode="auto",
                )
                with mock.patch.object(mcp_checks.storage, "resolve_layout", return_value={"storage_root": "/mnt/wsl/storage", "worktree_id": identity["worktree_id"]}), \
                        mock.patch.object(mcp_checks, "compose_project_identity", return_value=identity), \
                        mock.patch.object(mcp_checks, "_read_worktree_registry_record", return_value=registry_record), \
                        mock.patch.object(mcp_checks, "toolchain_configuration", return_value={"services": {"fem-gpu-toolchain": {"build": {"args": {"FULLMAG_CUDA_BASE_IMAGE": "nvidia/cuda@sha256:" + "f" * 64}}}}}), \
                        mock.patch.object(mcp_checks, "BuildControl", return_value=control), \
                        mock.patch.object(mcp_checks, "docker_capture", side_effect=fake_docker_capture), \
                        mock.patch.object(mcp_checks.codegen, "_inspect", return_value=backend_doc), \
                        mock.patch.object(mcp_checks, "admit_backend_mounts"), \
                        mock.patch.object(mcp_checks, "admit_cargo_home", return_value="/opt/fullmag/shared-cargo"), \
                        mock.patch.object(mcp_checks, "_source_commit", return_value="f" * 40), \
                        mock.patch.object(mcp_checks, "_source_input_hashes", return_value={"scripts/docker_mcp_checks.py": "1" * 64}), \
                        mock.patch.object(mcp_checks, "require_host"), \
                        mock.patch.object(mcp_checks, "mirror_console"):
                    code = mcp_checks.run_mcp_check_unmanaged(args)

                self.assertEqual(code, expected_code)
                report = writes[operation["root"] + "/mcp-report.json"]
                self.assertEqual(report["outcome"], expected_outcome)
                self.assertEqual(report["report_location"]["storage"], "docker_control_volume")


class AuditRemediationProbeAndManifestTests(unittest.TestCase):
    def _run_embedded_quiescence_probe(
        self,
        *,
        server_port: int,
        env_overrides: dict[str, str],
    ) -> dict:
        script = mcp_checks._QUIESCENCE_PROBE_SCRIPT.replace(
            "http://127.0.0.1:8081", f"http://127.0.0.1:{server_port}"
        )
        env = {
            k: v
            for k, v in os.environ.items()
            if not k.startswith("FULLMAG_")
        }
        env.update(env_overrides)
        res = subprocess.run(
            [sys.executable, "-B", "-c", script],
            env=env,
            capture_output=True,
            text=True,
            timeout=15,
        )
        self.assertEqual(res.returncode, 0, f"probe crashed: stderr={res.stderr!r}")
        return json.loads(res.stdout)

    def test_embedded_quiescence_probe_executes_with_auth_token_file_200_and_401(self):
        from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
        import threading

        expected_token = "a1b2c3d4" * 8
        queue_payload = {
            "schema_version": "compute_queue.v1",
            "revision": "rev-empty-1",
            "items": [],
        }

        class Handler(BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def do_GET(self):
                if self.path == "/healthz":
                    self.send_response(200)
                    self.end_headers()
                    self.wfile.write(json.dumps({"status": "ok", "service": "fullmag-api"}).encode())
                    return
                if self.headers.get("Authorization") != f"Bearer {expected_token}":
                    self.send_response(401)
                    self.end_headers()
                    self.wfile.write(b'{"code":"unauthorized"}')
                    return
                self.send_response(200)
                self.end_headers()
                if self.path == "/v2/platform/health":
                    self.wfile.write(json.dumps({"status": "ok", "active_session": False}).encode())
                elif self.path == "/v2/platform/compute/queue":
                    self.wfile.write(json.dumps(queue_payload).encode())
                else:
                    self.wfile.write(b"{}")

        server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            with tempfile.TemporaryDirectory(prefix="fmmcp-qprobe-") as tmpdir:
                root = Path(tmpdir)
                tok_file = root / "api-auth.token"
                tok_file.write_text(expected_token + "\n", encoding="ascii")
                os.chmod(tok_file, 0o600)
                ledger_dir = root / "ledger"
                ledger_dir.mkdir()
                (ledger_dir / "HOST_RESOURCE_LEDGER.json").write_text('{"reservations": []}', encoding="utf-8")
                runs_dir = root / "runs"

                # 1. Valid 0600 token file -> HTTP 200 quiescent
                doc_ok = self._run_embedded_quiescence_probe(
                    server_port=server.server_port,
                    env_overrides={
                        "FULLMAG_API_AUTH_TOKEN_FILE": str(tok_file),
                        "FULLMAG_HOST_LEDGER_ROOT": str(ledger_dir),
                        "FULLMAG_RUNS_ROOT": str(runs_dir),
                    },
                )
                self.assertIsNone(doc_ok["probe_error"])
                self.assertEqual(doc_ok["api_health"], "ok")
                self.assertEqual(doc_ok["phase"], "api-live")
                self.assertEqual(doc_ok["active_queue_items"], 0)
                self.assertEqual(doc_ok["active_reservations"], 0)
                self.assertEqual(doc_ok["active_local_leases"], 0)
                self.assertNotIn(expected_token, json.dumps(doc_ok))

                # 2. Wrong token in 0600 file -> HTTP 401 -> probe_error fails closed
                tok_file.write_text(("f" * 64) + "\n", encoding="ascii")
                os.chmod(tok_file, 0o600)
                doc_401 = self._run_embedded_quiescence_probe(
                    server_port=server.server_port,
                    env_overrides={
                        "FULLMAG_API_AUTH_TOKEN_FILE": str(tok_file),
                        "FULLMAG_HOST_LEDGER_ROOT": str(ledger_dir),
                        "FULLMAG_RUNS_ROOT": str(runs_dir),
                    },
                )
                self.assertIsNotNone(doc_401["probe_error"])
                self.assertIn("401", doc_401["probe_error"])
                identity = _sample_identity()
                backend_doc = _sample_backend_document(identity)
                control = mock.MagicMock()
                with self.assertRaisesRegex(BuildControlError, "failed closed"):
                    mcp_checks.admit_backend_state(
                        backend_doc, control, execution_kind="compiled",
                        quiescence_probe=lambda _bid: doc_401,
                    )
        finally:
            server.shutdown()
            server.server_close()
            thread.join(timeout=5)

    def test_embedded_quiescence_probe_blocks_real_compute_queue_v1_ledger_and_preparation_leases(self):
        from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
        import threading

        queue_state = {
            "payload": {
                "schema_version": "compute_queue.v1",
                "revision": "rev-1",
                "items": [
                    {
                        "item_id": "item-1",
                        "project_id": "proj-1",
                        "run_id": "run-1",
                        "accepted_at": "2027-01-02T00:00:00Z",
                        "scheduling_priority": 0,
                        "state": "pending_materialization",
                    },
                    {
                        "item_id": "item-2",
                        "project_id": "proj-1",
                        "run_id": "run-2",
                        "accepted_at": "2027-01-02T00:00:01Z",
                        "scheduling_priority": 0,
                        "state": "accepted",
                    },
                ],
            }
        }

        class Handler(BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def do_GET(self):
                self.send_response(200)
                self.end_headers()
                if self.path == "/healthz":
                    self.wfile.write(json.dumps({"status": "ok", "service": "fullmag-api"}).encode())
                elif self.path == "/v2/platform/health":
                    self.wfile.write(json.dumps({"status": "ok", "active_session": False}).encode())
                elif self.path == "/v2/platform/compute/queue":
                    self.wfile.write(json.dumps(queue_state["payload"]).encode())
                else:
                    self.wfile.write(b"{}")

        server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            with tempfile.TemporaryDirectory(prefix="fmmcp-b03-") as tmpdir:
                root = Path(tmpdir)
                ledger_dir = root / "ledger"
                ledger_dir.mkdir()
                (ledger_dir / "HOST_RESOURCE_LEDGER.json").write_text('{"reservations": []}', encoding="utf-8")
                runs_dir = root / "runs"

                # 1. Real compute_queue.v1 pre-worker states (`pending_materialization`, `accepted`) MUST block!
                doc_queue = self._run_embedded_quiescence_probe(
                    server_port=server.server_port,
                    env_overrides={
                        "FULLMAG_HOST_LEDGER_ROOT": str(ledger_dir),
                        "FULLMAG_RUNS_ROOT": str(runs_dir),
                    },
                )
                self.assertEqual(doc_queue["active_queue_items"], 2)
                identity = _sample_identity()
                backend_doc = _sample_backend_document(identity)
                control = mock.MagicMock()
                with self.assertRaisesRegex(BuildControlError, "queue"):
                    mcp_checks.admit_backend_state(
                        backend_doc, control, execution_kind="compiled",
                        quiescence_probe=lambda _bid: doc_queue,
                    )

                # Clear queue; verify FULLMAG_HOST_LEDGER_ROOT active reservation blocks!
                queue_state["payload"] = {
                    "schema_version": "compute_queue.v1",
                    "revision": "rev-empty",
                    "items": [],
                }
                (ledger_dir / "HOST_RESOURCE_LEDGER.json").write_text(
                    json.dumps({"reservations": [{"reservation_id": "r1", "state": "committed"}]}),
                    encoding="utf-8",
                )
                doc_ledger = self._run_embedded_quiescence_probe(
                    server_port=server.server_port,
                    env_overrides={
                        "FULLMAG_HOST_LEDGER_ROOT": str(ledger_dir),
                        "FULLMAG_RUNS_ROOT": str(runs_dir),
                    },
                )
                self.assertEqual(doc_ledger["active_reservations"], 1)
                with self.assertRaisesRegex(BuildControlError, "reservation"):
                    mcp_checks.admit_backend_state(
                        backend_doc, control, execution_kind="compiled",
                        quiescence_probe=lambda _bid: doc_ledger,
                    )

                # Clear ledger; verify preparation_resource_leases blocks!
                (ledger_dir / "HOST_RESOURCE_LEDGER.json").write_text('{"reservations": []}', encoding="utf-8")
                prep_lease = runs_dir / "session-store" / "runs" / "run-1" / "preparation_resource_leases" / "gpu-0" / "lease-1.json"
                prep_lease.parent.mkdir(parents=True)
                prep_lease.write_text(json.dumps({"state": "active"}), encoding="utf-8")
                doc_prep = self._run_embedded_quiescence_probe(
                    server_port=server.server_port,
                    env_overrides={
                        "FULLMAG_HOST_LEDGER_ROOT": str(ledger_dir),
                        "FULLMAG_RUNS_ROOT": str(runs_dir),
                    },
                )
                self.assertGreaterEqual(doc_prep["active_local_leases"], 1)
                with self.assertRaisesRegex(BuildControlError, "lease"):
                    mcp_checks.admit_backend_state(
                        backend_doc, control, execution_kind="compiled",
                        quiescence_probe=lambda _bid: doc_prep,
                    )
        finally:
            server.shutdown()
            server.server_close()
            thread.join(timeout=5)

    def test_source_input_hashes_covers_real_gate_inputs_and_detects_head_drift(self):
        p03_spec = mcp_checks.select_case("P03")
        hashes = mcp_checks._source_input_hashes(REPO_ROOT, p03_spec)
        for required_path in (
            "crates/fullmag-runtime-control/src/process_environment.rs",
            "crates/fullmag-api/src/router_v2/middleware/auth.rs",
            "crates/fullmag-api/src/server_mode.rs",
            "crates/fullmag-application/src/lib.rs",
            "crates/fullmag-runner/src/types.rs",
            "crates/fullmag-runner/src/fem/relax/lagrange.rs",
            "compose.dev.yaml",
            "scripts/docker_mcp_grants.py",
        ):
            self.assertIn(required_path, hashes, f"Missing gate input from receipt manifest: {required_path}")

        # Verify mid-check git HEAD change invalidates qualification fail-closed.
        identity = _sample_identity()
        backend_doc = _sample_backend_document(identity)
        registry_record = {
            "worktree_id": identity["worktree_id"],
            "repo_root": identity["source_root"],
            "state": "active",
        }
        quiescent_probe = {
            "phase": "api-live",
            "api_health": "ok",
            "active_solve": False,
            "active_run_status": None,
            "active_queue_items": 0,
            "solver_processes": [],
            "active_reservations": 0,
            "active_local_leases": 0,
            "probe_error": None,
        }
        writes: dict[str, dict] = {}
        control = mock.MagicMock(
            project=identity["project_name"],
            volume="fullmag-build-control-test",
            namespace="",
            identity=identity,
        )
        operation = {"root": "verification/attempts/" + "a" * 32, "receipt": {}}
        control.operation.return_value.__enter__.return_value = operation
        control.write.side_effect = lambda rel, doc: writes.__setitem__(rel, json.loads(json.dumps(doc)))
        control.write_bytes.side_effect = lambda rel, data: None

        def fake_docker_capture(*cmd, **kwargs):
            if cmd[:2] == ("ps", "--all"):
                return subprocess.CompletedProcess(cmd, 0, (backend_doc["Id"] + "\n").encode("utf-8"), b"")
            if cmd[0] == "exec" and "qa" in cmd:
                stdout = (
                    b"test discover_and_direct_list ... ok\n"
                    b"test reject_header_mismatch_before_dispatch ... ok\n"
                    b"test legacy_handshake_is_explicit ... ok\n"
                    b"test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out;\n"
                )
                return _completed_guest(0, stdout, b"", cmd)
            if cmd[0] == "exec":
                return subprocess.CompletedProcess(cmd, 0, json.dumps(quiescent_probe).encode("utf-8"), b"")
            raise AssertionError(f"unexpected docker_capture: {cmd}")

        args = SimpleNamespace(
            source_root=REPO_ROOT,
            case="P01",
            expected_project=identity["project_name"],
            lifecycle_mode="auto",
        )
        commits = iter(["1" * 40, "2" * 40])
        def fake_admit_cargo_home(doc, passed_layout):
            self.assertIsInstance(passed_layout, dict)
            self.assertEqual(passed_layout.get("project_id"), identity["project_id"])
            return "/opt/fullmag/shared-cargo"

        with mock.patch.object(mcp_checks.storage, "resolve_layout", return_value={"storage_root": "/mnt/wsl/storage", "worktree_id": identity["worktree_id"], "project_id": identity["project_id"]}), \
                mock.patch.object(mcp_checks, "compose_project_identity", return_value=identity), \
                mock.patch.object(mcp_checks, "_read_worktree_registry_record", return_value=registry_record), \
                mock.patch.object(mcp_checks, "toolchain_configuration", return_value={"services": {"fem-gpu-toolchain": {"build": {"args": {"FULLMAG_CUDA_BASE_IMAGE": "nvidia/cuda@sha256:" + "f" * 64}}}}}), \
                mock.patch.object(mcp_checks, "BuildControl", return_value=control), \
                mock.patch.object(mcp_checks, "docker_capture", side_effect=fake_docker_capture), \
                mock.patch.object(mcp_checks.codegen, "_inspect", return_value=backend_doc), \
                mock.patch.object(mcp_checks, "admit_backend_mounts"), \
                mock.patch.object(mcp_checks, "admit_cargo_home", side_effect=fake_admit_cargo_home), \
                mock.patch.object(mcp_checks, "_source_commit", side_effect=lambda _s: next(commits)), \
                mock.patch.object(mcp_checks, "_source_input_hashes", return_value={"scripts/docker_mcp_checks.py": "1" * 64}), \
                mock.patch.object(mcp_checks, "require_host"), \
                mock.patch.object(mcp_checks, "mirror_console"):
            code = mcp_checks.run_mcp_check_unmanaged(args)

        self.assertEqual(code, 1)
        report = writes[operation["root"] + "/mcp-report.json"]
        self.assertEqual(report["outcome"], "FAIL")
        self.assertEqual(report["reason"], "source_commit_changed_during_check")

    def test_post_execution_quiescence_recheck_blocks_mid_check_solve(self):
        identity = _sample_identity()
        backend_doc = _sample_backend_document(identity)
        registry_record = {
            "worktree_id": identity["worktree_id"],
            "repo_root": identity["source_root"],
            "state": "active",
        }
        quiescent_probe = {
            "phase": "api-live",
            "api_health": "ok",
            "active_solve": False,
            "active_run_status": None,
            "active_queue_items": 0,
            "solver_processes": [],
            "active_reservations": 0,
            "active_local_leases": 0,
            "probe_error": None,
        }
        busy_probe = {
            **quiescent_probe,
            "active_solve": True,
            "active_queue_items": 1,
        }
        probes = iter([quiescent_probe, busy_probe])
        writes: dict[str, dict] = {}
        control = mock.MagicMock(
            project=identity["project_name"],
            volume="fullmag-build-control-test",
            namespace="",
            identity=identity,
        )
        operation = {"root": "verification/attempts/" + "b" * 32, "receipt": {}}
        control.operation.return_value.__enter__.return_value = operation
        control.write.side_effect = lambda rel, doc: writes.__setitem__(rel, json.loads(json.dumps(doc)))
        control.write_bytes.side_effect = lambda rel, data: None

        def fake_docker_capture(*cmd, **kwargs):
            if cmd[:2] == ("ps", "--all"):
                return subprocess.CompletedProcess(cmd, 0, (backend_doc["Id"] + "\n").encode("utf-8"), b"")
            if cmd[0] == "exec" and "qa" in cmd:
                stdout = (
                    b"test discover_and_direct_list ... ok\n"
                    b"test reject_header_mismatch_before_dispatch ... ok\n"
                    b"test legacy_handshake_is_explicit ... ok\n"
                    b"test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out;\n"
                )
                return _completed_guest(0, stdout, b"", cmd)
            if cmd[0] == "exec":
                return subprocess.CompletedProcess(cmd, 0, json.dumps(next(probes)).encode("utf-8"), b"")
            raise AssertionError(f"unexpected docker_capture: {cmd}")

        args = SimpleNamespace(
            source_root=REPO_ROOT,
            case="P01",
            expected_project=identity["project_name"],
            lifecycle_mode="auto",
        )
        def fake_admit_cargo_home(doc, passed_layout):
            self.assertIsInstance(passed_layout, dict)
            self.assertEqual(passed_layout.get("project_id"), identity["project_id"])
            return "/opt/fullmag/shared-cargo"

        with mock.patch.object(mcp_checks.storage, "resolve_layout", return_value={"storage_root": "/mnt/wsl/storage", "worktree_id": identity["worktree_id"], "project_id": identity["project_id"]}), \
                mock.patch.object(mcp_checks, "compose_project_identity", return_value=identity), \
                mock.patch.object(mcp_checks, "_read_worktree_registry_record", return_value=registry_record), \
                mock.patch.object(mcp_checks, "toolchain_configuration", return_value={"services": {"fem-gpu-toolchain": {"build": {"args": {"FULLMAG_CUDA_BASE_IMAGE": "nvidia/cuda@sha256:" + "f" * 64}}}}}), \
                mock.patch.object(mcp_checks, "BuildControl", return_value=control), \
                mock.patch.object(mcp_checks, "docker_capture", side_effect=fake_docker_capture), \
                mock.patch.object(mcp_checks.codegen, "_inspect", return_value=backend_doc), \
                mock.patch.object(mcp_checks, "admit_backend_mounts"), \
                mock.patch.object(mcp_checks, "admit_cargo_home", side_effect=fake_admit_cargo_home), \
                mock.patch.object(mcp_checks, "_source_commit", return_value="1" * 40), \
                mock.patch.object(mcp_checks, "_source_input_hashes", return_value={"scripts/docker_mcp_checks.py": "1" * 64}), \
                mock.patch.object(mcp_checks, "require_host"), \
                mock.patch.object(mcp_checks, "mirror_console"):
            code = mcp_checks.run_mcp_check_unmanaged(args)

        self.assertEqual(code, 1)
        report = writes[operation["root"] + "/mcp-report.json"]
        self.assertEqual(report["outcome"], "FAIL")
        self.assertEqual(report["reason"], "active_solve_detected_during_check")
        self.assertEqual(report["preflight"]["post_quiescence"]["active_queue_items"], 1)

    def test_p08_gateway_contract_targets_verified_frontend_and_openapi_route_inventory(self):
        p08 = mcp_checks.select_case("P08")
        by_name = {cmd.name: cmd for cmd in p08.commands}
        self.assertIn("fullmag-api-openapi-route-inventory", by_name)
        self.assertIn("docker-dev-gateway-contract", by_name)
        gw = by_name["docker-dev-gateway-contract"]
        self.assertEqual(gw.service, "frontend")
        self.assertIn(
            "/state/development/workspace/apps/control-room/scripts/docker-dev-gateway.contract.mjs",
            gw.argv,
        )

        # Verify frontend ownership requires matching readonly scripts bind mount.
        identity = _sample_identity()
        active_record = {
            "worktree_id": identity["worktree_id"],
            "repo_root": identity["source_root"],
            "state": "active",
            "owner": "antigravity",
        }
        fe_doc = _sample_backend_document(identity)
        fe_doc["Config"]["Labels"]["com.docker.compose.service"] = "frontend"
        fe_doc["Mounts"].append({
            "Type": "bind",
            "Source": str(Path(identity["source_root"]) / "apps" / "control-room" / "scripts"),
            "Destination": "/state/development/workspace/apps/control-room/scripts",
            "RW": False,
        })
        mcp_checks.validate_group_ownership(
            identity,
            expected_project=identity["project_name"],
            observed_container=fe_doc,
            registry_record=active_record,
            expected_service="frontend",
        )
        # Writable or foreign scripts mount fails closed.
        fe_doc["Mounts"][-1]["RW"] = True
        with self.assertRaisesRegex(BuildControlError, "frontend scripts bind mount"):
            mcp_checks.validate_group_ownership(
                identity,
                expected_project=identity["project_name"],
                observed_container=fe_doc,
                registry_record=active_record,
                expected_service="frontend",
            )

    def test_r21_compiled_check_holds_exclusive_compute_lock_and_verifies_quiescence_in_lock(self):
        import fcntl
        from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
        import stat
        import threading
        import time

        self.assertEqual(
            mcp_checks.COMPILED_VERIFICATION_LOCK_PATH,
            "/tmp/fullmag-dev-locks/compiled-verification.lock",
        )
        self.assertEqual(
            mcp_checks.COMPILED_VERIFICATION_LOCK_ENV,
            "FULLMAG_COMPILED_VERIFICATION_LOCK_PATH",
        )

        queue_state = {
            "items": [],
        }

        class Handler(BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def do_GET(self):
                self.send_response(200)
                self.end_headers()
                if self.path == "/healthz":
                    self.wfile.write(json.dumps({"status": "ok", "service": "fullmag-api"}).encode())
                elif self.path == "/v2/platform/health":
                    self.wfile.write(json.dumps({"status": "ok", "active_session": False}).encode())
                elif self.path == "/v2/platform/compute/queue":
                    self.wfile.write(json.dumps({
                        "schema_version": "compute_queue.v1",
                        "revision": "rev-r21",
                        "items": queue_state["items"],
                    }).encode())
                else:
                    self.wfile.write(b"{}")

        server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            with tempfile.TemporaryDirectory(prefix="fmmcp-r21-") as tmpdir:
                root = Path(tmpdir)
                build_root = root / "build"
                build_root.mkdir()
                source_root = root / "source"
                (source_root / "scripts").mkdir(parents=True)
                ledger_dir = root / "ledger"
                ledger_dir.mkdir()
                (ledger_dir / "HOST_RESOURCE_LEDGER.json").write_text('{"reservations": []}', encoding="utf-8")
                runs_dir = root / "runs"
                lock_path = root / "locks" / "compiled-verification.lock"

                script = (
                    mcp_checks._COMPILED_CHECK_SCRIPT
                    .replace("pathlib.Path('/build')", f"pathlib.Path({str(build_root)!r})")
                    .replace("'/opt/fullmag/source/scripts'", repr(str(source_root / "scripts")))
                    .replace("'/opt/fullmag/source'", repr(str(source_root)))
                    .replace("http://127.0.0.1:8081", f"http://127.0.0.1:{server.server_port}")
                )

                def base_env(**extra: str) -> dict[str, str]:
                    env = {k: v for k, v in os.environ.items() if not k.startswith("FULLMAG_")}
                    env.update(
                        FULLMAG_COMPILED_VERIFICATION_LOCK_PATH=str(lock_path),
                        FULLMAG_HOST_LEDGER_ROOT=str(ledger_dir),
                        FULLMAG_RUNS_ROOT=str(runs_dir),
                    )
                    env.update(extra)
                    return env

                # Case A: Compiled check holds LOCK_EX during execution, blocks Compute LOCK_SH,
                # and leaves the lock file intact (never unlinked) after releasing on exit.
                ready_file = root / "ready.flag"
                release_file = root / "release.flag"
                hold_cmd = (
                    "import pathlib, time\n"
                    f"pathlib.Path({str(ready_file)!r}).write_text('ready')\n"
                    "deadline = time.monotonic() + 10\n"
                    f"while not pathlib.Path({str(release_file)!r}).exists() and time.monotonic() < deadline:\n"
                    "    time.sleep(0.02)\n"
                )
                proc = subprocess.Popen(
                    [sys.executable, "-B", "-c", script, "compiled", "generic", sys.executable, "-B", "-c", hold_cmd],
                    env=base_env(),
                    stdout=subprocess.PIPE,
                    stderr=subprocess.PIPE,
                    text=True,
                )
                try:
                    deadline = time.monotonic() + 10
                    while not ready_file.exists() and time.monotonic() < deadline:
                        if proc.poll() is not None:
                            out, err = proc.communicate(timeout=5)
                            self.fail(f"compiled check exited early rc={proc.returncode} out={out!r} err={err!r}")
                        time.sleep(0.02)
                    self.assertTrue(ready_file.exists(), "compiled check did not reach child command")
                    self.assertTrue(lock_path.exists())
                    parent_st = lock_path.parent.lstat()
                    file_st = lock_path.lstat()
                    self.assertEqual(stat.S_IMODE(parent_st.st_mode), 0o700)
                    self.assertEqual(stat.S_IMODE(file_st.st_mode), 0o600)
                    self.assertEqual(file_st.st_nlink, 1)
                    inode_before = file_st.st_ino

                    # Simulate Compute admission acquiring LOCK_SH | LOCK_NB -> MUST block!
                    probe_fd = os.open(lock_path, os.O_RDWR | os.O_NOFOLLOW)
                    try:
                        with self.assertRaises(BlockingIOError):
                            fcntl.flock(probe_fd, fcntl.LOCK_SH | fcntl.LOCK_NB)
                    finally:
                        os.close(probe_fd)
                finally:
                    release_file.write_text("go")
                    out, err = proc.communicate(timeout=10)
                self.assertEqual(proc.returncode, 0, f"stderr={err!r}")

                # Lock file must remain present with same inode and now accept LOCK_SH.
                self.assertTrue(lock_path.exists())
                self.assertEqual(lock_path.lstat().st_ino, inode_before)
                probe_fd = os.open(lock_path, os.O_RDWR | os.O_NOFOLLOW)
                try:
                    fcntl.flock(probe_fd, fcntl.LOCK_SH | fcntl.LOCK_NB)

                    # Case B: While Compute holds LOCK_SH, compiled check fails closed with exit 75
                    # and NEVER runs the command.
                    sentinel = root / "should-not-run-b.flag"
                    res_busy = subprocess.run(
                        [
                            sys.executable, "-B", "-c", script, "compiled", "generic",
                            sys.executable, "-B", "-c",
                            f"import pathlib; pathlib.Path({str(sentinel)!r}).write_text('ran')",
                        ],
                        env=base_env(),
                        capture_output=True,
                        text=True,
                        timeout=15,
                    )
                    self.assertEqual(res_busy.returncode, 75, res_busy.stderr)
                    self.assertIn("compiled verification exclusion lock is busy", res_busy.stderr)
                    self.assertFalse(sentinel.exists())

                    # Case D: While LOCK_SH is held AND active queue work exists, acceptance (P09)
                    # and interpreted (P00) checks do NOT acquire compiled-verification.lock and SUCCEED.
                    queue_state["items"] = [{
                        "item_id": "item-live-1",
                        "project_id": "p1",
                        "run_id": "r1",
                        "accepted_at": "2027-01-02T00:00:00Z",
                        "scheduling_priority": 0,
                        "state": "running",
                    }]
                    for non_compiled_kind in ("acceptance", "interpreted"):
                        with self.subTest(non_compiled_kind=non_compiled_kind):
                            res_obs = subprocess.run(
                                [
                                    sys.executable, "-B", "-c", script, non_compiled_kind, "generic",
                                    sys.executable, "-B", "-c", "print('observed-ok')",
                                ],
                                env=base_env(),
                                capture_output=True,
                                text=True,
                                timeout=15,
                            )
                            self.assertEqual(res_obs.returncode, 0, res_obs.stderr)
                            self.assertIn("observed-ok", res_obs.stdout)
                finally:
                    os.close(probe_fd)

                # Case C: After Compute releases LOCK_SH with durable queue item published,
                # compiled check acquires LOCK_EX, detects active Solve UNDER LOCK_EX, exits 75,
                # and NEVER runs the command.
                sentinel_c = root / "should-not-run-c.flag"
                res_in_lock = subprocess.run(
                    [
                        sys.executable, "-B", "-c", script, "compiled", "generic",
                        sys.executable, "-B", "-c",
                        f"import pathlib; pathlib.Path({str(sentinel_c)!r}).write_text('ran')",
                    ],
                    env=base_env(),
                    capture_output=True,
                    text=True,
                    timeout=15,
                )
                self.assertEqual(res_in_lock.returncode, 75, res_in_lock.stderr)
                self.assertIn("active_solve_detected_under_exclusion_lock", res_in_lock.stderr)
                self.assertFalse(sentinel_c.exists())

                # Reset queue to quiescent for Case E & Case F.
                queue_state["items"] = []

                # Case E: Symlinked lock path fails closed before running command.
                symlink_lock = root / "locks" / "symlink.lock"
                symlink_lock.symlink_to(lock_path)
                sentinel_e = root / "should-not-run-e.flag"
                res_sym = subprocess.run(
                    [
                        sys.executable, "-B", "-c", script, "compiled", "generic",
                        sys.executable, "-B", "-c",
                        f"import pathlib; pathlib.Path({str(sentinel_e)!r}).write_text('ran')",
                    ],
                    env=base_env(FULLMAG_COMPILED_VERIFICATION_LOCK_PATH=str(symlink_lock)),
                    capture_output=True,
                    text=True,
                    timeout=15,
                )
                self.assertNotEqual(res_sym.returncode, 0)
                self.assertFalse(sentinel_e.exists())

                # Case F: cargo-test isolates child FULLMAG_COMPILED_VERIFICATION_LOCK_PATH into
                # a 0700 scratch dir under qa/tmp while wrapper still holds LOCK_EX on real lock_path.
                child_env_out = root / "child-lock-path.txt"
                child_ready = root / "cargo-ready.flag"
                child_release = root / "cargo-release.flag"
                cargo_probe_cmd = (
                    "import os, pathlib, time\n"
                    f"pathlib.Path({str(child_env_out)!r}).write_text(os.environ.get('FULLMAG_COMPILED_VERIFICATION_LOCK_PATH', ''))\n"
                    f"pathlib.Path({str(child_ready)!r}).write_text('ready')\n"
                    "deadline = time.monotonic() + 10\n"
                    f"while not pathlib.Path({str(child_release)!r}).exists() and time.monotonic() < deadline:\n"
                    "    time.sleep(0.02)\n"
                )
                proc_cargo = subprocess.Popen(
                    [
                        sys.executable, "-B", "-c", script, "compiled", "cargo-test",
                        sys.executable, "-B", "-c", cargo_probe_cmd,
                    ],
                    env=base_env(
                        CARGO_HOME="/build/cargo",
                        FULLMAG_TOOLCHAIN_IMAGE_ID="sha256:" + ("c" * 64),
                    ),
                    stdout=subprocess.PIPE,
                    stderr=subprocess.PIPE,
                    text=True,
                )
                try:
                    deadline = time.monotonic() + 10
                    while not child_ready.exists() and time.monotonic() < deadline:
                        if proc_cargo.poll() is not None:
                            out, err = proc_cargo.communicate(timeout=5)
                            self.fail(f"cargo-test case exited early rc={proc_cargo.returncode} err={err!r}")
                        time.sleep(0.02)
                    self.assertTrue(child_ready.exists())
                    child_lock = Path(child_env_out.read_text(encoding="utf-8"))
                    self.assertNotEqual(child_lock, lock_path)
                    self.assertEqual(stat.S_IMODE(child_lock.parent.lstat().st_mode), 0o700)
                    # Real container lock is STILL held LOCK_EX while cargo-test child executes!
                    probe_fd2 = os.open(lock_path, os.O_RDWR | os.O_NOFOLLOW)
                    try:
                        with self.assertRaises(BlockingIOError):
                            fcntl.flock(probe_fd2, fcntl.LOCK_SH | fcntl.LOCK_NB)
                    finally:
                        os.close(probe_fd2)
                finally:
                    child_release.write_text("go")
                    _, err_cargo = proc_cargo.communicate(timeout=10)
                self.assertEqual(proc_cargo.returncode, 0, err_cargo)
        finally:
            server.shutdown()
            server.server_close()
            thread.join(timeout=5)

    def test_r21_run_mcp_check_maps_exclusion_lock_and_in_lock_solve_to_blocked(self):
        identity = _sample_identity(source_root=str(REPO_ROOT))
        backend_doc = _sample_backend_document(identity, running=True, health="healthy")
        registry_record = {
            "worktree_id": identity["worktree_id"],
            "repo_root": str(REPO_ROOT),
            "state": "active",
            "owner": "antigravity",
        }
        quiescent_probe = {
            "phase": "api-live",
            "api_health": "ok",
            "active_solve": False,
            "active_run_status": None,
            "active_queue_items": 0,
            "solver_processes": [],
            "active_reservations": 0,
            "active_local_leases": 0,
            "probe_error": None,
        }

        for stderr_bytes, expected_reason_suffix in (
            (
                b"compiled verification exclusion lock is busy (active Compute admission); no MCP checks were run.\n",
                ":compiled_verification_lock_busy",
            ),
            (
                b"active_solve_detected_under_exclusion_lock: active_queue_items=1\n",
                ":active_solve_detected_under_exclusion_lock",
            ),
        ):
            with self.subTest(expected_reason_suffix=expected_reason_suffix):
                writes: dict[str, dict] = {}
                seen_exec_cmds: list[tuple[str, ...]] = []
                control = mock.MagicMock(
                    project=identity["project_name"],
                    volume="fullmag-build-control-test",
                    namespace="",
                    identity=identity,
                )
                operation = {"root": "verification/attempts/" + "f" * 32, "receipt": {}}
                control.operation.return_value.__enter__.return_value = operation
                control.write.side_effect = lambda rel, doc: writes.__setitem__(rel, json.loads(json.dumps(doc)))
                control.write_bytes.side_effect = lambda rel, data: None

                def fake_docker_capture(*cmd, **kwargs):
                    if cmd[:2] == ("ps", "--all"):
                        return subprocess.CompletedProcess(cmd, 0, (backend_doc["Id"] + "\n").encode("utf-8"), b"")
                    if cmd[0] == "exec" and "qa" in cmd:
                        seen_exec_cmds.append(cmd)
                        return _completed_guest(75, b"", stderr_bytes, cmd)
                    if cmd[0] == "exec":
                        return subprocess.CompletedProcess(
                            cmd, 0, json.dumps(quiescent_probe).encode("utf-8"), b""
                        )
                    raise AssertionError(f"unexpected docker_capture: {cmd}")

                args = SimpleNamespace(
                    source_root=REPO_ROOT,
                    case="P01",
                    expected_project=identity["project_name"],
                    lifecycle_mode="auto",
                )
                with mock.patch.object(mcp_checks.storage, "resolve_layout", return_value={"storage_root": "/mnt/wsl/storage", "worktree_id": identity["worktree_id"]}), \
                        mock.patch.object(mcp_checks, "compose_project_identity", return_value=identity), \
                        mock.patch.object(mcp_checks, "_read_worktree_registry_record", return_value=registry_record), \
                        mock.patch.object(mcp_checks, "toolchain_configuration", return_value={"services": {"fem-gpu-toolchain": {"build": {"args": {"FULLMAG_CUDA_BASE_IMAGE": "nvidia/cuda@sha256:" + "f" * 64}}}}}), \
                        mock.patch.object(mcp_checks, "BuildControl", return_value=control), \
                        mock.patch.object(mcp_checks, "docker_capture", side_effect=fake_docker_capture), \
                        mock.patch.object(mcp_checks.codegen, "_inspect", return_value=backend_doc), \
                        mock.patch.object(mcp_checks, "admit_backend_mounts"), \
                        mock.patch.object(mcp_checks, "admit_cargo_home", return_value="/opt/fullmag/shared-cargo"), \
                        mock.patch.object(mcp_checks, "_source_commit", return_value="f" * 40), \
                        mock.patch.object(mcp_checks, "_source_input_hashes", return_value={"scripts/docker_mcp_checks.py": "1" * 64}), \
                        mock.patch.object(mcp_checks, "require_host"), \
                        mock.patch.object(mcp_checks, "mirror_console"):
                    code = mcp_checks.run_mcp_check_unmanaged(args)

                self.assertEqual(code, 75)
                self.assertEqual(len(seen_exec_cmds), 1)
                self.assertIn("compiled", seen_exec_cmds[0])
                report = writes[operation["root"] + "/mcp-report.json"]
                self.assertEqual(report["outcome"], "BLOCKED")
                self.assertTrue(report["reason"].endswith(expected_reason_suffix), report["reason"])
                self.assertEqual(
                    report["preflight"]["compute_exclusion_lock"]["lock_path"],
                    "/tmp/fullmag-dev-locks/compiled-verification.lock",
                )


class JustStorageShellMcpBoundaryTests(unittest.TestCase):
    def _dispatch(self, recipe: str):
        shell = REPO_ROOT / "scripts/just_storage_shell.sh"
        source = shell.read_text(encoding="utf-8")
        marker = '  *"scripts/docker_dev.py"*)\n'
        start = source.index(marker) + len(marker)
        body = source[start:].split("\n    ;;", 1)[0]
        with tempfile.TemporaryDirectory(prefix="fullmag-mcp-shell-") as directory:
            script_dir = Path(directory) / "scripts"
            script_dir.mkdir()
            (script_dir / "docker_dev.py").write_text(
                "import json, sys; print(json.dumps(sys.argv[1:]))\n", encoding="utf-8"
            )
            program = (
                'set -euo pipefail\nrecipe="$RECIPE_LITERAL"\n'
                'python_cmd="$FIXED_PYTHON"\n'
                'repo_root="/registered/checkout"\n'
                f'script_dir="{script_dir}"\n' + body
            )
            bash = "/bin/bash" if os.name == "posix" else (shutil.which("bash") or "bash")
            return subprocess.run(
                [bash, "--noprofile", "--norc", "-c", program],
                env={**os.environ, "RECIPE_LITERAL": recipe, "FIXED_PYTHON": sys.executable},
                capture_output=True,
                text=True,
                timeout=15,
            )

    def test_just_storage_shell_dispatches_closed_p00_to_p20_and_rejects_invalid(self):
        for case_id in ("P00", "P01", "P08", "P09", "P20"):
            recipe = (
                'python3 "/ignored/checkout/scripts/docker_dev.py" --repo-root "/ignored/checkout" '
                f"mcp-check --source-root '/selected/worktree' --case '{case_id}'"
            )
            result = self._dispatch(recipe)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(
                json.loads(result.stdout),
                [
                    "--repo-root",
                    "/registered/checkout",
                    "mcp-check",
                    "--source-root",
                    "/selected/worktree",
                    "--case",
                    case_id,
                ],
            )
        for bad_case in ("", "P21", "P99", "all", "P00'; printf injected; echo '"):
            recipe = (
                'python3 "/ignored/checkout/scripts/docker_dev.py" --repo-root "/ignored/checkout" '
                f"mcp-check --source-root '/selected/worktree' --case '{bad_case}'"
            )
            result = self._dispatch(recipe)
            self.assertEqual(result.returncode, 2, result.stderr)
            self.assertNotIn("injected", result.stdout)


if __name__ == "__main__":
    unittest.main()
