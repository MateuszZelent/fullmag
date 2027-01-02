"""Closed P00-P20 MCP verification catalog, test parsers, and gate input manifest hashing."""
from __future__ import annotations

from collections.abc import Sequence
from dataclasses import dataclass
import hashlib
import json
from pathlib import Path
import re
from types import MappingProxyType

import fullmag_storage as storage
from docker_build_control import BuildControlError, MAX_DOCUMENT_BYTES


MCP_REPORT_SCHEMA = "fullmag.docker-mcp-check-report.v1"
ALLOWED_CASE_IDS: tuple[str, ...] = tuple(f"P{index:02d}" for index in range(21))

_CARGO_BASE = (
    "/usr/bin/env",
    "-u", "FULLMAG_RUNTIME_SERVICE_CONFIG",
    "-u", "FULLMAG_SESSION_STORAGE_PROFILE",
    "-u", "FULLMAG_STATE_ROOT",
    "-u", "FULLMAG_RUNS_ROOT",
    "CARGO_INCREMENTAL=0",
    "CARGO_PROFILE_BACKEND_DEV_DEBUG=0",
    "CARGO_PROFILE_BACKEND_DEV_OPT_LEVEL=0",
    "RUST_MIN_STACK=16777216",
    "/root/.cargo/bin/cargo",
    "test",
    "--locked",
    "--profile",
    "backend-dev",
)
_PYTHON_UNITTEST_BASE = ("/usr/local/bin/python3", "-B", "-m", "unittest", "-v")


@dataclass(frozen=True)
class McpCommandSpec:
    name: str
    runner: str  # "python-unittest" | "cargo-test" | "node-test" | "python-script"
    argv: tuple[str, ...]
    required_tests: tuple[str, ...] = ()
    package: str | None = None
    cargo_target: str | None = None
    service: str = "backend"  # "backend" | "frontend"


@dataclass(frozen=True)
class McpCaseSpec:
    case_id: str
    gate: str
    execution_kind: str  # "interpreted" | "compiled" | "acceptance"
    commands: tuple[McpCommandSpec, ...]
    description: str


def _cargo_cmd(
    name: str,
    package: str,
    target_args: tuple[str, ...],
    filter_args: tuple[str, ...] = (),
    *,
    required_tests: tuple[str, ...] = (),
) -> McpCommandSpec:
    if package == "fullmag-api" and "--lib" in target_args:
        raise ValueError("fullmag-api disables [lib] tests; target --bin fullmag-api instead")
    argv = (
        *_CARGO_BASE,
        "-p", package,
        *target_args,
        "--",
        "--test-threads=1",
        *filter_args,
    )
    return McpCommandSpec(
        name=name,
        runner="cargo-test",
        argv=argv,
        required_tests=required_tests,
        package=package,
        cargo_target=" ".join(target_args),
    )


def _build_case_catalog() -> MappingProxyType[str, McpCaseSpec]:
    specs: tuple[McpCaseSpec, ...] = (
        McpCaseSpec(
            case_id="P00",
            gate="G0",
            execution_kind="interpreted",
            description="Managed MCP verification gate, ownership/selection preflight, and volume report.",
            commands=(
                McpCommandSpec(
                    name="docker-mcp-checks-unit",
                    runner="python-unittest",
                    argv=(*_PYTHON_UNITTEST_BASE, "test_docker_mcp_checks"),
                    required_tests=("test_rejects_foreign_group_and_empty_selection",),
                ),
            ),
        ),
        McpCaseSpec(
            case_id="P01",
            gate="G0",
            execution_kind="compiled",
            description="Isolated RMCP transport behind Tower service.",
            commands=(
                _cargo_cmd(
                    "fullmag-mcp-transport",
                    "fullmag-mcp",
                    ("--test", "transport"),
                    required_tests=(
                        "discover_and_direct_list",
                        "reject_header_mismatch_before_dispatch",
                        "legacy_handshake_is_explicit",
                    ),
                ),
            ),
        ),
        McpCaseSpec(
            case_id="P02",
            gate="G0",
            execution_kind="compiled",
            description="Bounded observer contracts, JSON schemas, decimal u64 identity, and 64 KiB wire budget.",
            commands=(
                _cargo_cmd(
                    "fullmag-application-agent-control",
                    "fullmag-application",
                    ("--lib",),
                    ("agent_control::",),
                ),
                _cargo_cmd(
                    "fullmag-mcp-contracts",
                    "fullmag-mcp",
                    ("--test", "contracts"),
                    required_tests=(
                        "observer_catalog_is_exact",
                        "decimal_identity_roundtrip",
                        "failed_data_matches_error_schema",
                        "wire_budget_includes_text_copy",
                    ),
                ),
            ),
        ),
        McpCaseSpec(
            case_id="P03",
            gate="G1",
            execution_kind="compiled",
            description="Scoped observer grant store, REST/MCP token separation, and launcher grant control.",
            commands=(
                McpCommandSpec(
                    name="docker-mcp-grants-unit",
                    runner="python-unittest",
                    argv=(*_PYTHON_UNITTEST_BASE, "test_docker_mcp_grants"),
                ),
                _cargo_cmd(
                    "fullmag-runtime-control-process-env",
                    "fullmag-runtime-control",
                    ("--lib",),
                    ("process_environment",),
                ),
                _cargo_cmd(
                    "fullmag-api-agent-control-auth",
                    "fullmag-api",
                    ("--bin", "fullmag-api"),
                    ("agent_control::auth",),
                    required_tests=(
                        "off_is_inert",
                        "grant_is_bound_and_expires",
                        "wrong_audience_has_no_access",
                        "issuer_rejects_replaced_session",
                        "no_secret_in_logs_or_receipt",
                    ),
                ),
                _cargo_cmd(
                    "fullmag-api-compiled-verification-lock",
                    "fullmag-api",
                    ("--bin", "fullmag-api"),
                    ("compiled_verification_lock::tests",),
                    required_tests=(
                        "exclusive_compiled_lock_blocks_compute_admission_and_release_restores_it",
                        "symlink_lock_file_fails_closed",
                        "http_compute_submission_returns_409_while_exclusive_lock_is_held",
                    ),
                ),
            ),
        ),
        McpCaseSpec(
            case_id="P04",
            gate="G1",
            execution_kind="compiled",
            description="Session, epoch, and revision pin enforcement for observer reads.",
            commands=(
                _cargo_cmd(
                    "fullmag-api-agent-control-context",
                    "fullmag-api",
                    ("--bin", "fullmag-api"),
                    ("agent_control::context",),
                    required_tests=(
                        "explicit_target_survives_tab_switch",
                        "replaced_epoch_invalidates_ref",
                        "absent_session_never_falls_back",
                        "stale_after_await",
                        "telemetry_tick_does_not_invalidate_scene",
                        "stage_transition_stale_series_reports_scalars_absent_matching_results",
                    ),
                ),
                _cargo_cmd(
                    "fullmag-api-session-scope",
                    "fullmag-api",
                    ("--bin", "fullmag-api"),
                    ("session_scope",),
                ),
            ),
        ),
        McpCaseSpec(
            case_id="P05",
            gate="G1",
            execution_kind="compiled",
            description="Inert model and applied script metadata summaries.",
            commands=(
                _cargo_cmd(
                    "fullmag-api-agent-control-authoring-read",
                    "fullmag-api",
                    ("--bin", "fullmag-api"),
                    ("agent_control::authoring_read",),
                    required_tests=(
                        "cold_read_is_inert",
                        "model_page_uses_object_id",
                        "script_state_is_not_disk_state",
                        "frozen_spins_selector_tri_state_is_sound",
                    ),
                ),
            ),
        ),
        McpCaseSpec(
            case_id="P06",
            gate="G1",
            execution_kind="compiled",
            description="Execution evidence separation and solver stage completion.",
            commands=(
                _cargo_cmd(
                    "fullmag-api-agent-control-execution",
                    "fullmag-api",
                    ("--bin", "fullmag-api"),
                    ("agent_control::execution",),
                    required_tests=(
                        "limit_is_not_convergence",
                        "worker_started_is_not_solve",
                        "partial_resolution_is_unknown",
                        "auto_and_launcher_override_survive",
                        "wrong_attempt_is_rejected",
                        "completed_terminal_run_preserves_solve_started_proof",
                        "preflight_limit_approval_projects_awaiting_limit_confirmation",
                    ),
                ),
                _cargo_cmd(
                    "fullmag-api-agent-control-solver",
                    "fullmag-api",
                    ("--bin", "fullmag-api"),
                    ("agent_control::solver",),
                    required_tests=(
                        "fem_and_modal_stopping_metrics_project_cleanly",
                        "unrepresented_non_catalog_metric_preserves_stage_as_partial",
                        "contradictory_or_corrupt_stage_metrics_fail_closed",
                    ),
                ),
            ),
        ),
        McpCaseSpec(
            case_id="P07",
            gate="G1",
            execution_kind="compiled",
            description="Bounded performance, diagnostics, and observation summaries.",
            commands=(
                _cargo_cmd(
                    "fullmag-runner-step-stats",
                    "fullmag-runner",
                    ("--lib",),
                    ("demag_diagnostics_default_when_deserializing_old_json",),
                    required_tests=(
                        "demag_diagnostics_default_when_deserializing_old_json",
                    ),
                ),
                _cargo_cmd(
                    "fullmag-api-agent-control-observation",
                    "fullmag-api",
                    ("--bin", "fullmag-api"),
                    ("agent_control::observation",),
                    required_tests=(
                        "profile_read_never_enables_collection",
                        "no_lease_or_workspace_change",
                        "log_payload_is_not_replayed",
                        "latest_scalar_has_one_lineage",
                        "unrelated_windows_are_not_compared",
                        "tangent_newton_unmeasured_defaults_are_missing_not_verified_zero",
                        "accepted_fem_step_profile_without_trace_is_admitted_with_verified_provenance",
                        "completed_multistage_run_preserves_stage_id_in_results",
                    ),
                ),
            ),
        ),
        McpCaseSpec(
            case_id="P08",
            gate="G1",
            execution_kind="compiled",
            description="Full router ingress, observer integration, and DEV gateway Host/Origin checks.",
            commands=(
                _cargo_cmd(
                    "fullmag-api-agent-control-ingress",
                    "fullmag-api",
                    ("--bin", "fullmag-api"),
                    ("agent_control::ingress",),
                    required_tests=(
                        "mcp_route_is_exact",
                        "ordinary_api_stays_protected",
                        "revoke_during_read",
                        "foreign_cursor_fails",
                        "handoff_fails_closed",
                        "single_request_id_correlation_and_honest_audit_error_outcomes",
                    ),
                ),
                _cargo_cmd(
                    "fullmag-mcp-observer",
                    "fullmag-mcp",
                    ("--test", "observer"),
                ),
                _cargo_cmd(
                    "fullmag-api-openapi-route-inventory",
                    "fullmag-api",
                    ("--bin", "fullmag-api"),
                    ("router_v2_mounts_every_openapi_endpoint",),
                    required_tests=("router_v2_mounts_every_openapi_endpoint",),
                ),
                McpCommandSpec(
                    name="docker-dev-gateway-contract",
                    runner="node-test",
                    argv=(
                        "/usr/local/bin/node",
                        "--test",
                        "--test-reporter=tap",
                        "/state/development/workspace/apps/control-room/scripts/docker-dev-gateway.contract.mjs",
                    ),
                    required_tests=("origin_checked_before_rewrite",),
                    service="frontend",
                ),
            ),
        ),
        McpCaseSpec(
            case_id="P09",
            gate="G1",
            execution_kind="acceptance",
            description="Observer pilot acceptance client unit tests and O01-O12 fixture contract checks.",
            commands=(
                McpCommandSpec(
                    name="mcp-observer-acceptance-unit",
                    runner="python-unittest",
                    argv=(
                        "/usr/local/bin/python3",
                        "-B",
                        "-m",
                        "unittest",
                        "discover",
                        "-v",
                        "-s",
                        "/opt/fullmag/source/scripts/mcp",
                        "-p",
                        "test_observer_acceptance.py",
                    ),
                    required_tests=(
                        "test_token_file_permissions_symlinks_and_secret_redaction",
                        "test_pre_connect_and_off_mode_html_rejection",
                        "test_run_live_observation_headers_and_semantic_guards",
                        "test_verify_fixtures_and_default_cases_gate_mode",
                        "test_benchmark_latency_excludes_pacing_and_supports_grant_refresh",
                        "test_benchmark_overload_proves_429_and_retry_after",
                        "test_benchmark_overhead_alternating_paired_windows",
                        "test_label_only_pass_bundle_returns_not_verified_and_nonzero_exit",
                    ),
                ),
            ),
        ),
        McpCaseSpec(
            case_id="P10",
            gate="G2",
            execution_kind="compiled",
            description="Pinned archive run and solution evidence comparison (planned post-G1).",
            commands=(
                _cargo_cmd(
                    "fullmag-api-agent-control-archive",
                    "fullmag-api",
                    ("--bin", "fullmag-api"),
                    ("agent_control::archive",),
                    required_tests=(
                        "compare_two_runs_without_activation",
                        "reject_foreign_manifest",
                        "unverified_is_not_verified",
                        "cursor_never_discloses_archive_root",
                    ),
                ),
            ),
        ),
        McpCaseSpec(
            case_id="P11",
            gate="G3",
            execution_kind="compiled",
            description="Durable authorized operation identity and reconciliation (planned post-G1).",
            commands=(
                _cargo_cmd(
                    "fullmag-session-agent-operations",
                    "fullmag-session",
                    ("--test", "agent_operations"),
                    required_tests=(
                        "replay_same_body_after_restart",
                        "different_body_same_key_conflicts",
                        "approval_cannot_move_to_new_revision",
                        "recovery_must_not_reissue_uncertain_effect",
                    ),
                ),
            ),
        ),
        McpCaseSpec(
            case_id="P12",
            gate="G3",
            execution_kind="compiled",
            description="Revision-bound draft model edits in project forks (planned post-G1).",
            commands=(
                _cargo_cmd(
                    "fullmag-api-agent-control-drafts",
                    "fullmag-api",
                    ("--bin", "fullmag-api"),
                    ("agent_control::draft",),
                    required_tests=(
                        "draft_preserves_user_script",
                        "edit_by_name_is_rejected",
                        "second_writer_loses_cleanly",
                        "waiting_run_is_unchanged",
                    ),
                ),
            ),
        ),
        McpCaseSpec(
            case_id="P13",
            gate="G3",
            execution_kind="compiled",
            description="Study planning, mesh binding, and resource budgets (planned post-G1).",
            commands=(
                _cargo_cmd(
                    "fullmag-api-agent-control-planning",
                    "fullmag-api",
                    ("--bin", "fullmag-api"),
                    ("agent_control::planning",),
                    required_tests=(
                        "preflight_has_no_accepted_intent",
                        "changed_mesh_invalidates_plan",
                        "gpu_request_never_becomes_cpu",
                        "budget_overflow_precedes_allocation",
                        "approval_is_exact_and_expires",
                    ),
                ),
            ),
        ),
        McpCaseSpec(
            case_id="P14",
            gate="G4",
            execution_kind="compiled",
            description="Single immutable held run submission with reconciliation (planned post-G1).",
            commands=(
                _cargo_cmd(
                    "fullmag-api-agent-control-submission",
                    "fullmag-api",
                    ("--bin", "fullmag-api"),
                    ("agent_control::submission",),
                    required_tests=(
                        "lost_submit_response_reconciles",
                        "hold_survives_materialization_and_restart",
                    ),
                ),
            ),
        ),
        McpCaseSpec(
            case_id="P15",
            gate="G4",
            execution_kind="compiled",
            description="Exact run release and verified stop acknowledgements (planned post-G1).",
            commands=(
                _cargo_cmd(
                    "fullmag-api-agent-control-control",
                    "fullmag-api",
                    ("--bin", "fullmag-api"),
                    ("agent_control::control",),
                    required_tests=(
                        "release_must_match_specification",
                        "lost_stop_ack_is_unknown",
                        "rpc_cancel_leaves_solver_running",
                        "expired_approval_cannot_release",
                        "stale_attempt_cannot_stop_successor",
                    ),
                ),
            ),
        ),
        McpCaseSpec(
            case_id="P16",
            gate="G5",
            execution_kind="compiled",
            description="Per-backend and per-device execution evidence qualification (planned post-G1).",
            commands=(
                _cargo_cmd(
                    "fullmag-api-agent-control-evidence",
                    "fullmag-api",
                    ("--bin", "fullmag-api"),
                    ("agent_control::evidence",),
                    required_tests=(
                        "missing_receipt_is_unknown",
                        "different_build_drops_claim",
                        "explicit_gpu_refuses_cpu",
                    ),
                ),
            ),
        ),
        McpCaseSpec(
            case_id="P17",
            gate="G5",
            execution_kind="compiled",
            description="Bounded field analysis and evidence-based restart levels (planned post-G1).",
            commands=(
                _cargo_cmd(
                    "fullmag-api-agent-control-analysis",
                    "fullmag-api",
                    ("--bin", "fullmag-api"),
                    ("agent_control::analysis",),
                    required_tests=(
                        "changed_manifest_blocks_slice",
                        "oversized_query_stops_before_decode",
                        "physical_restart_is_not_exact_resume",
                        "checkpoint_restore_preserves_parent",
                    ),
                ),
            ),
        ),
        McpCaseSpec(
            case_id="P18",
            gate="G6",
            execution_kind="compiled",
            description="Bounded Study campaign orchestration and MicroLab boundary (planned post-G1).",
            commands=(
                _cargo_cmd(
                    "fullmag-api-agent-control-campaigns",
                    "fullmag-api",
                    ("--bin", "fullmag-api"),
                    ("agent_control::campaign",),
                    required_tests=(
                        "continuation_is_serial",
                        "retry_counts_against_campaign",
                        "unavailable_microlab_is_terminal_for_remote_action",
                        "partial_cube_retains_case_evidence",
                    ),
                ),
            ),
        ),
        McpCaseSpec(
            case_id="P19",
            gate="optional",
            execution_kind="compiled",
            description="Gated asset import and isolated Python execution (planned post-G1).",
            commands=(
                _cargo_cmd(
                    "fullmag-api-agent-control-import",
                    "fullmag-api",
                    ("--bin", "fullmag-api"),
                    ("agent_control::import",),
                    required_tests=(
                        "agent_cannot_assert_user_consent",
                        "rebound_script_requires_fresh_consent",
                        "unsafe_asset_target_rejected",
                        "prepare_cannot_reexecute_unapproved_code",
                    ),
                ),
            ),
        ),
        McpCaseSpec(
            case_id="P20",
            gate="optional",
            execution_kind="compiled",
            description="Optional stdio, view, tasks, and remote HTTP access profiles (planned post-G1).",
            commands=(
                _cargo_cmd(
                    "fullmag-mcp-clients",
                    "fullmag-mcp",
                    ("--test", "clients"),
                ),
            ),
        ),
    )
    catalog = {spec.case_id: spec for spec in specs}
    if tuple(catalog.keys()) != ALLOWED_CASE_IDS:
        raise RuntimeError("MCP case catalog drifted from closed P00-P20 selection")
    return MappingProxyType(catalog)


MCP_CASE_CATALOG: MappingProxyType[str, McpCaseSpec] = _build_case_catalog()


def select_case(case_id: object) -> McpCaseSpec:
    """Validate and return one closed P00-P20 MCP verification case."""
    if not isinstance(case_id, str) or not case_id or case_id != case_id.strip():
        raise BuildControlError(
            "MCP check selection must be a non-empty case ID in P00-P20"
        )
    spec = MCP_CASE_CATALOG.get(case_id)
    if spec is None:
        raise BuildControlError(
            f"Unsupported MCP check case {case_id!r}; expected one of P00-P20"
        )
    return spec


def _match_required_name(required: str, observed_names: set[str]) -> bool:
    if required in observed_names:
        return True
    suffix = "::" + required
    return any(name.endswith(suffix) for name in observed_names)


def parse_test_counts(
    runner: str,
    stdout: str,
    stderr: str,
    *,
    required_tests: Sequence[str] = (),
) -> dict:
    """Parse executed/passed/failed/ignored counts and fail closed on 0 tests."""
    passed = 0
    failed = 0
    ignored = 0
    skipped = 0
    passed_names: set[str] = set()

    if runner == "cargo-test":
        summary_matches = re.findall(
            r"test result:\s+(?:ok|FAILED)\.\s+(\d+)\s+passed;\s+(\d+)\s+failed;\s+(\d+)\s+ignored;",
            stdout,
        )
        for p_str, f_str, i_str in summary_matches:
            passed += int(p_str)
            failed += int(f_str)
            ignored += int(i_str)
        for line in stdout.splitlines():
            match = re.match(r"^test\s+([^\s]+)\s+\.\.\.\s+ok$", line.strip())
            if match:
                passed_names.add(match.group(1))
        executed = passed + failed
    elif runner == "python-unittest":
        combined = stderr + "\n" + stdout
        for match in re.finditer(
            r"^([A-Za-z0-9_]+)\s+\([^)]+\)(?:\s*\.\.\.\s*ok|\r?\n[^\r\n]*\.\.\.\s*ok)$",
            combined,
            re.MULTILINE,
        ):
            passed_names.add(match.group(1))
        ran_match = re.search(r"^Ran\s+(\d+)\s+tests?\s+in\s+", combined, re.MULTILINE)
        executed = int(ran_match.group(1)) if ran_match else 0
        fail_match = re.search(r"failures=(\d+)", combined)
        err_match = re.search(r"errors=(\d+)", combined)
        skip_match = re.search(r"skipped=(\d+)", combined)
        failed = (int(fail_match.group(1)) if fail_match else 0) + (
            int(err_match.group(1)) if err_match else 0
        )
        skipped = int(skip_match.group(1)) if skip_match else 0
        passed = max(0, executed - failed - skipped)
    elif runner == "node-test":
        tests_match = re.search(r"^#\s+tests\s+(\d+)$", stdout, re.MULTILINE)
        pass_match = re.search(r"^#\s+pass\s+(\d+)$", stdout, re.MULTILINE)
        fail_match = re.search(r"^#\s+fail\s+(\d+)$", stdout, re.MULTILINE)
        skip_match = re.search(r"^#\s+skipped\s+(\d+)$", stdout, re.MULTILINE)
        executed = int(tests_match.group(1)) if tests_match else 0
        passed = int(pass_match.group(1)) if pass_match else 0
        failed = int(fail_match.group(1)) if fail_match else 0
        skipped = int(skip_match.group(1)) if skip_match else 0
        for match in re.finditer(r"^ok\s+\d+\s+-\s+(.+)$", stdout, re.MULTILINE):
            passed_names.add(match.group(1).strip())
    elif runner == "python-script":
        prefix = "MCP_ACCEPTANCE_REPORT "
        rows = [line[len(prefix):] for line in stdout.splitlines() if line.startswith(prefix)]
        if len(rows) == 1:
            try:
                payload = json.loads(rows[0])
                cases = payload.get("cases", {})
                if isinstance(cases, dict):
                    for name, outcome in cases.items():
                        if outcome == "PASS":
                            passed += 1
                            passed_names.add(str(name))
                        elif outcome == "SKIP":
                            skipped += 1
                        else:
                            failed += 1
            except ValueError:
                pass
        executed = passed + failed
    else:
        raise BuildControlError(f"Unsupported MCP check runner: {runner!r}")

    if executed == 0:
        return {
            "ok": False,
            "reason": "zero_tests_executed",
            "executed": 0,
            "passed": 0,
            "failed": failed,
            "ignored": ignored,
            "skipped": skipped,
            "missing_required_tests": list(required_tests),
        }
    if failed > 0:
        return {
            "ok": False,
            "reason": "test_failures_present",
            "executed": executed,
            "passed": passed,
            "failed": failed,
            "ignored": ignored,
            "skipped": skipped,
            "missing_required_tests": [
                req for req in required_tests if not _match_required_name(req, passed_names)
            ],
        }
    if skipped > 0:
        return {
            "ok": False,
            "reason": "skipped_tests_present",
            "executed": executed,
            "passed": passed,
            "failed": failed,
            "ignored": ignored,
            "skipped": skipped,
            "missing_required_tests": [],
        }
    missing = [req for req in required_tests if not _match_required_name(req, passed_names)]
    if missing:
        return {
            "ok": False,
            "reason": "missing_or_failed_required_tests",
            "executed": executed,
            "passed": passed,
            "failed": failed,
            "ignored": ignored,
            "skipped": skipped,
            "missing_required_tests": missing,
        }
    return {
        "ok": True,
        "reason": "ok",
        "executed": executed,
        "passed": passed,
        "failed": 0,
        "ignored": ignored,
        "skipped": 0,
        "missing_required_tests": [],
    }


def _bound_log_bytes(data: bytes, maximum: int = MAX_DOCUMENT_BYTES) -> tuple[bytes, bool]:
    """Keep technical logs within BuildControl's per-document byte budget."""
    if len(data) <= maximum:
        return data, False
    marker = f"[fullmag-mcp-check] log truncated from {len(data)} bytes to {maximum} bytes\n".encode("ascii")
    keep = max(0, maximum - len(marker))
    return marker + data[-keep:], True


def _source_commit(selected: Path) -> str:
    return storage.git(selected, "rev-parse", "HEAD").strip()


_BASE_INFRA_INPUTS: tuple[str, ...] = (
    "justfile",
    "compose.dev.yaml",
    "scripts/just_storage_shell.sh",
    "scripts/docker_dev.py",
    "scripts/docker_dev_up.py",
    "scripts/docker_dev_run_script.py",
    "scripts/docker_volume_dev.py",
    "scripts/docker_startup_script.py",
    "scripts/docker_qa_target.py",
    "scripts/docker_mcp_checks.py",
    "scripts/docker_mcp_catalog.py",
    "scripts/docker_mcp_probe.py",
    "scripts/test_docker_mcp_checks.py",
    "scripts/docker_mcp_grants.py",
    "scripts/docker_mcp_secrets.py",
    "scripts/docker_mcp_socket_client.py",
    "scripts/test_docker_mcp_grants.py",
    "docker/all-in-one/healthcheck.py",
    "docker/all-in-one/runtime_service.py",
    "docker/all-in-one/frontend_dev.py",
    "docker/all-in-one/entrypoint.py",
)

_COMPILED_EXTRA_FILES: tuple[str, ...] = (
    "Cargo.toml",
    "Cargo.lock",
    "rust-toolchain.toml",
    "crates/fullmag-runtime-control/Cargo.toml",
    "crates/fullmag-runtime-control/src/process_environment.rs",
    "crates/fullmag-application/Cargo.toml",
    "crates/fullmag-api/Cargo.toml",
    "crates/fullmag-runner/Cargo.toml",
    "crates/fullmag-runner/src/types.rs",
    "crates/fullmag-runner/src/fem/relax/lagrange.rs",
    "crates/fullmag-runner/src/relaxation/direct_minimizer.rs",
    "crates/fullmag-runner/src/fdm/gpu/cuda/direct_minimizer.rs",
    "crates/fullmag-runner/src/relaxation/multilayer_bb.rs",
    "crates/fullmag-runner/src/fdm/gpu/cuda/multilayer_bb_resident.rs",
    "apps/control-room/scripts/docker-dev-gateway.mjs",
    "apps/control-room/scripts/docker-dev-gateway.contract.mjs",
)

_COMPILED_INPUT_TREES: tuple[str, ...] = (
    "crates/fullmag-mcp",
    "crates/fullmag-application/src",
    "crates/fullmag-api/src",
)

_ACCEPTANCE_INPUT_TREES: tuple[str, ...] = (
    "scripts/mcp",
)


def _source_input_hashes(selected: Path, case_spec: McpCaseSpec) -> dict[str, str]:
    """Hash all real source and launcher inputs for the selected verification gate."""
    paths: list[Path] = []
    for rel in _BASE_INFRA_INPUTS:
        candidate = selected / rel
        if candidate.is_file() and not candidate.is_symlink():
            paths.append(candidate)

    if case_spec.execution_kind in {"compiled", "acceptance"}:
        for rel in _COMPILED_EXTRA_FILES:
            candidate = selected / rel
            if candidate.is_file() and not candidate.is_symlink():
                paths.append(candidate)
        trees = (
            _COMPILED_INPUT_TREES + _ACCEPTANCE_INPUT_TREES
            if case_spec.execution_kind == "acceptance"
            else _COMPILED_INPUT_TREES
        )
        for directory in trees:
            root = selected / directory
            if root.is_dir() and not root.is_symlink():
                paths.extend(
                    p for p in root.rglob("*")
                    if p.is_file()
                    and not p.is_symlink()
                    and p.suffix in {".rs", ".toml", ".json", ".py", ".mjs"}
                )

    unique = sorted(set(paths))
    return {
        str(path.relative_to(selected)): hashlib.sha256(path.read_bytes()).hexdigest()
        for path in unique
    }
