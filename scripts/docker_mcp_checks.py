"""Managed Docker DEV MCP verification runner (closed P00-P20 selection).

Every check belongs strictly to the selected checkout's Compose group, validates
worktree/group ownership and backend lifecycle state before execution, refuses
compilation alongside an active Solve, fails closed on zero executed tests or
missing required tests, and persists all technical logs and reports inside the
group's Docker BuildControl volume (never host storage).
"""
from __future__ import annotations

from collections.abc import Callable, Mapping, Sequence
from dataclasses import dataclass
import hashlib
import inspect
import json
import os
from pathlib import Path, PurePosixPath
import re
import shlex
import subprocess
import sys
import time
from types import MappingProxyType
from uuid import uuid4

import fullmag_storage as storage
from docker_build_control import (
    BuildControl,
    BuildControlError,
    ControlOutcomeUnknown,
    MAX_DOCUMENT_BYTES,
    bounded_capture,
    docker_capture,
    mirror_console,
    require_host,
    toolchain_configuration,
)
from docker_compose_identity import compose_project_identity, validate_source_labels
from docker_engine_inventory import managed_engine
from docker_qa_target import (
    EXIT_WITNESS,
    QA_TARGET,
    admit_backend_mounts,
    admit_cargo_home,
    apply_qa_environment,
)
import docker_dev_codegen as codegen


MCP_REPORT_SCHEMA = "fullmag.docker-mcp-check-report.v1"
ALLOWED_CASE_IDS: tuple[str, ...] = tuple(f"P{index:02d}" for index in range(21))
_ACTIVE_RUN_STATUSES = frozenset({
    "pending", "queued", "starting", "running", "cancelling",
    "paused", "preparing", "reconciling", "awaiting_limit_confirmation",
})
_ACTIVE_SOLVER_BINARIES = frozenset({
    "fullmag-api-accepted-worker",
    "fullmag-api-accepted-fem-preparer",
    "fullmag-api-accepted-supervisor",
    "fullmag-bin",
})
_CARGO_BASE = (
    "/usr/bin/env",
    "-u", "FULLMAG_RUNTIME_SERVICE_CONFIG",
    "-u", "FULLMAG_SESSION_STORAGE_PROFILE",
    "-u", "FULLMAG_STATE_ROOT",
    "-u", "FULLMAG_RUNS_ROOT",
    "CARGO_INCREMENTAL=0",
    "CARGO_PROFILE_BACKEND_DEV_DEBUG=0",
    "CARGO_PROFILE_BACKEND_DEV_OPT_LEVEL=0",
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
                    ),
                ),
                _cargo_cmd(
                    "fullmag-mcp-observer",
                    "fullmag-mcp",
                    ("--test", "observer"),
                ),
                McpCommandSpec(
                    name="docker-dev-gateway-contract",
                    runner="node-test",
                    argv=(
                        "/usr/local/bin/node",
                        "--test",
                        "--test-reporter=tap",
                        "/opt/fullmag/source/apps/control-room/scripts/docker-dev-gateway.contract.mjs",
                    ),
                    required_tests=("origin_checked_before_rewrite",),
                ),
            ),
        ),
        McpCaseSpec(
            case_id="P09",
            gate="G1",
            execution_kind="acceptance",
            description="Observer pilot acceptance suite (O01-O12, rollback, and latency/overhead evidence).",
            commands=(
                McpCommandSpec(
                    name="mcp-observer-acceptance",
                    runner="python-script",
                    argv=(
                        "/usr/local/bin/python3",
                        "-B",
                        "/opt/fullmag/source/scripts/mcp/observer_acceptance.py",
                        "--cases",
                        "/opt/fullmag/source/scripts/mcp/fixtures/observer_cases.json",
                    ),
                    required_tests=tuple(f"O{index:02d}" for index in range(1, 13)),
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


# Guest execution wrapper serialized by /build/.fullmag-backend-runtime.lock so
# compiled Rust tests never collide with package builds or maintenance.
_COMPILED_CHECK_SCRIPT = inspect.getsource(apply_qa_environment) + r'''
import fcntl, os, pathlib, stat, subprocess, sys
root = pathlib.Path('/build')
fd = os.open(root / '.fullmag-backend-runtime.lock', os.O_RDWR | os.O_CREAT | os.O_NOFOLLOW, 0o660)
try:
    info = os.fstat(fd)
    if not stat.S_ISREG(info.st_mode) or info.st_nlink != 1:
        raise RuntimeError('invalid backend build lock')
    try:
        fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except BlockingIOError:
        print("backend build lock is busy, no MCP checks were run for this command. "
              "Retry after package build or maintenance finishes.", file=sys.stderr)
        sys.exit(75)
    runner = sys.argv[1]
    cmd = sys.argv[2:]
    environment = dict(os.environ)
    if runner == 'cargo-test':
        apply_qa_environment(root, environment)
        environment['CARGO_BUILD_JOBS'] = '2'
        cwd = '/opt/fullmag/source'
    elif runner == 'python-unittest':
        tmp = root / 'verification' / 'mcp-check-tmp'
        home = tmp / 'home'
        home.mkdir(parents=True, exist_ok=True)
        environment = {k: v for k, v in environment.items() if not k.startswith('FULLMAG_')}
        environment.update(
            TMPDIR=str(tmp),
            PYTHONDONTWRITEBYTECODE='1',
            HOME=str(home),
            USER='fullmag-checks',
            LOGNAME='fullmag-checks',
        )
        cwd = '/opt/fullmag/source/scripts'
    else:
        tmp = root / 'verification' / 'mcp-check-tmp'
        tmp.mkdir(parents=True, exist_ok=True)
        environment.update(TMPDIR=str(tmp), PYTHONDONTWRITEBYTECODE='1')
        cwd = '/opt/fullmag/source'
    result = subprocess.call(cmd, cwd=cwd, env=environment, pass_fds=(fd,))
finally:
    os.close(fd)
sys.exit(result)
'''


_QUIESCENCE_PROBE_SCRIPT = r'''
import json, os, pathlib, urllib.error, urllib.request

ACTIVE_RUN_STATUSES = {
    'pending', 'queued', 'starting', 'running', 'cancelling',
    'paused', 'preparing', 'reconciling', 'awaiting_limit_confirmation',
}
SOLVER_BINARIES = {
    'fullmag-api-accepted-worker',
    'fullmag-api-accepted-fem-preparer',
    'fullmag-api-accepted-supervisor',
    'fullmag-bin',
}

solver_processes = []
api_running = False
for entry in pathlib.Path('/proc').iterdir():
    if not entry.name.isdigit():
        continue
    try:
        exe = os.path.basename(os.readlink(entry / 'exe'))
    except OSError:
        continue
    if exe in SOLVER_BINARIES:
        solver_processes.append(exe)
    elif exe == 'fullmag-api':
        api_running = True

active_reservations = 0
ledger_path = pathlib.Path('/host-ledger/HOST_RESOURCE_LEDGER.json')
if ledger_path.is_file() and not ledger_path.is_symlink():
    ledger = json.loads(ledger_path.read_bytes())
    reservations = ledger.get('reservations', [])
    if isinstance(reservations, list):
        active_reservations = sum(
            1 for item in reservations
            if isinstance(item, dict) and item.get('state') != 'released'
        )

active_local_leases = 0
runs_root = pathlib.Path(os.environ.get('FULLMAG_RUNS_ROOT', '/state/runs')) / 'session-store' / 'runs'
if runs_root.is_dir() and not runs_root.is_symlink():
    for lease in list(runs_root.glob('*/resource_leases/*/*.json'))[:10000]:
        if lease.is_symlink() or not lease.is_file():
            continue
        doc = json.loads(lease.read_bytes())
        if doc.get('state') != 'released' or not doc.get('released_at'):
            active_local_leases += 1

def _emit(phase, api_health=None, active_solve=False, active_run_status=None,
          active_queue_items=0, probe_error=None):
    print(json.dumps({
        'phase': phase,
        'api_health': api_health,
        'active_solve': active_solve,
        'active_run_status': active_run_status,
        'active_queue_items': active_queue_items,
        'solver_processes': sorted(solver_processes),
        'active_reservations': active_reservations,
        'active_local_leases': active_local_leases,
        'probe_error': probe_error,
    }))

def api_get(path, *, auth_token=None):
    headers = {'Accept': 'application/json', 'Host': '127.0.0.1:8081'}
    if auth_token:
        headers['Authorization'] = 'Bearer ' + auth_token
    req = urllib.request.Request('http://127.0.0.1:8081' + path, headers=headers)
    try:
        with urllib.request.urlopen(req, timeout=5) as resp:
            raw = resp.read(256 * 1024 + 1)
            if len(raw) > 256 * 1024:
                return resp.status, None, 'response_too_large'
            if not raw:
                return resp.status, None, None
            try:
                return resp.status, json.loads(raw), None
            except ValueError:
                return resp.status, None, 'invalid_json'
    except urllib.error.HTTPError as err:
        return err.code, None, None
    except OSError:
        return None, None, 'connection_unavailable'

# Step 1: Confirm fullmag-api liveness on unauthenticated /healthz before sending any Bearer token.
hz_status, hz_doc, hz_err = api_get('/healthz')
if hz_status is None:
    _emit('pre-api' if not api_running else 'api-starting')
    raise SystemExit(0)
if (hz_err is not None or hz_status != 200 or not isinstance(hz_doc, dict)
        or hz_doc.get('service') != 'fullmag-api'):
    _emit('api-error', probe_error=f'healthz_failed_status_{hz_status}_{hz_err or "bad_payload"}')
    raise SystemExit(0)

# Step 2: Query authenticated /v2 status endpoints using backend env or 0600 token file (never printed).
def _read_auth_token():
    raw_env = os.environ.get('FULLMAG_API_AUTH_TOKEN', '').strip()
    if raw_env:
        if '\r' in raw_env or '\n' in raw_env:
            return None, 'invalid_auth_token_env'
        return raw_env, None
    raw_file = os.environ.get('FULLMAG_API_AUTH_TOKEN_FILE', '').strip()
    if not raw_file:
        return None, None
    import stat as _stat
    token_path = Path(raw_file)
    if not token_path.is_absolute() or any(part == '..' for part in token_path.parts):
        return None, 'invalid_auth_token_file_path'
    cur = Path(token_path.anchor)
    for part in token_path.parts[1:]:
        cur /= part
        try:
            st = cur.lstat()
        except OSError:
            return None, 'missing_auth_token_file'
        if _stat.S_ISLNK(st.st_mode):
            return None, 'symlink_auth_token_file'
    fd = None
    try:
        fd = os.open(token_path, os.O_RDONLY | getattr(os, 'O_NOFOLLOW', 0) | getattr(os, 'O_NONBLOCK', 0))
        st = os.fstat(fd)
        if (not _stat.S_ISREG(st.st_mode) or st.st_nlink != 1
                or st.st_uid != os.getuid() or _stat.S_IMODE(st.st_mode) != 0o600
                or st.st_size > 256):
            return None, 'unsafe_auth_token_file'
        raw = os.read(fd, 257)
        if len(raw) > 256:
            return None, 'oversized_auth_token_file'
        val = raw.decode('ascii').strip()
    except (OSError, UnicodeDecodeError):
        return None, 'unreadable_auth_token_file'
    finally:
        if fd is not None:
            os.close(fd)
    if not val or '\r' in val or '\n' in val:
        return None, 'invalid_auth_token_file_content'
    return val, None

auth_token, auth_err = _read_auth_token()
if auth_err is not None:
    _emit('api-error', probe_error=auth_err)
    raise SystemExit(0)

health_status, health_doc, health_err = api_get('/v2/platform/health', auth_token=auth_token)
if (health_err is not None or health_status != 200 or not isinstance(health_doc, dict)
        or health_doc.get('status') not in {'ok', 'degraded'}
        or type(health_doc.get('active_session')) is not bool):
    _emit('api-error', probe_error=f'platform_health_status_{health_status}_{health_err or "invalid"}')
    raise SystemExit(0)

api_health = health_doc['status']
active_session = health_doc['active_session']
phase = 'pre-api-diagnostic' if (api_health == 'degraded' and active_session is False) else 'api-live'

q_status, q_doc, q_err = api_get('/v2/platform/compute/queue', auth_token=auth_token)
if q_err is not None or q_status != 200 or not isinstance(q_doc, dict) or not isinstance(q_doc.get('items'), list):
    _emit(phase, api_health=api_health, probe_error=f'compute_queue_status_{q_status}_{q_err or "invalid"}')
    raise SystemExit(0)

active_queue_items = sum(
    1 for item in q_doc['items']
    if isinstance(item, dict) and str(item.get('status', '')).lower() in ACTIVE_RUN_STATUSES
)

active_solve = False
active_run_status = None
if active_session is True:
    r_status, r_doc, r_err = api_get('/v2/sessions/current/simulation/runs/current', auth_token=auth_token)
    if r_status == 200 and r_err is None and isinstance(r_doc, dict):
        status_value = str(r_doc.get('status', '')).lower()
        active_run_status = status_value or None
        if status_value in ACTIVE_RUN_STATUSES:
            active_solve = True
    elif r_status not in {204, 404}:
        _emit(phase, api_health=api_health, active_queue_items=active_queue_items,
              probe_error=f'current_run_status_{r_status}_{r_err or "invalid"}')
        raise SystemExit(0)

_emit(
    phase,
    api_health=api_health,
    active_solve=active_solve,
    active_run_status=active_run_status,
    active_queue_items=active_queue_items,
)
'''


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


def _read_worktree_registry_record(layout: Mapping[str, object]) -> dict | None:
    storage_root = layout.get("storage_root")
    worktree_id = layout.get("worktree_id")
    if not isinstance(storage_root, str) or not isinstance(worktree_id, str) or not worktree_id:
        return None
    record_path = Path(storage_root) / "index" / f"{worktree_id}.json"
    if not record_path.is_file() or record_path.is_symlink():
        return None
    try:
        data = json.loads(record_path.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return None
    return data if isinstance(data, dict) else None


def validate_group_ownership(
    identity: Mapping[str, str],
    *,
    expected_project: str | None = None,
    observed_container: Mapping[str, object] | None = None,
    registry_record: Mapping[str, object] | None = None,
) -> None:
    """Enforce exact Compose group, source bind, and worktree registry ownership."""
    project = identity.get("project_name")
    worktree_id = identity.get("worktree_id")
    project_id = identity.get("project_id")
    checkout_kind = identity.get("checkout_kind")
    source_root = identity.get("source_root")
    if not all(isinstance(v, str) and v for v in (project, worktree_id, project_id, checkout_kind, source_root)):
        raise BuildControlError("Resolved Compose group identity is incomplete")

    if expected_project is not None and expected_project != project:
        raise BuildControlError(
            f"Foreign Compose group rejected: expected {expected_project!r}, resolved {project!r}"
        )

    if checkout_kind == "worktree":
        if not isinstance(registry_record, Mapping):
            raise BuildControlError(
                f"Worktree {worktree_id!r} has no active registry record; register it before running MCP checks"
            )
        if registry_record.get("state") not in {"active", "review", "wip"}:
            raise BuildControlError(
                f"Worktree {worktree_id!r} registry state {registry_record.get('state')!r} is not eligible for MCP checks"
            )
        if (
            registry_record.get("worktree_id") != worktree_id
            or registry_record.get("repo_root") != source_root
        ):
            raise BuildControlError(
                "Foreign or mismatched worktree registry ownership record rejected"
            )

    if observed_container is not None:
        config = observed_container.get("Config")
        labels = config.get("Labels") if isinstance(config, Mapping) else None
        if not isinstance(labels, Mapping):
            raise BuildControlError("Observed backend container has no Compose labels")
        expected_labels = {
            "com.docker.compose.project": project,
            "com.docker.compose.service": "backend",
            "org.fullmag.compose.project": project,
            "org.fullmag.source.project-id": project_id,
            "org.fullmag.source.worktree-id": worktree_id,
            "org.fullmag.source.checkout-kind": checkout_kind,
        }
        for key, expected in expected_labels.items():
            if labels.get(key) != expected:
                raise BuildControlError(
                    f"Foreign Compose group container rejected: label {key}={labels.get(key)!r} != {expected!r}"
                )
        validate_source_labels(observed_container, identity)

        env_map = codegen._environment(observed_container)
        env_root = env_map.get("FULLMAG_SOURCE_HOST_ROOT")
        if env_root != source_root:
            raise BuildControlError(
                f"Foreign source root environment rejected: {env_root!r} != {source_root!r}"
            )
        mounts = observed_container.get("Mounts")
        if not isinstance(mounts, list):
            raise BuildControlError("Observed backend container has no mount inventory")
        source_mounts = [
            row for row in mounts
            if isinstance(row, Mapping) and row.get("Destination") == "/opt/fullmag/source"
        ]
        if (
            len(source_mounts) != 1
            or source_mounts[0].get("Type") != "bind"
            or source_mounts[0].get("RW") is not False
            or source_mounts[0].get("Source") != source_root
        ):
            raise BuildControlError(
                "Foreign or writable /opt/fullmag/source bind mount rejected"
            )


def _probe_backend_quiescence(backend_id: str) -> dict:
    result = docker_capture(
        "exec",
        backend_id,
        "/usr/local/bin/python3",
        "-B",
        "-c",
        _QUIESCENCE_PROBE_SCRIPT,
        timeout=30,
    )
    try:
        document = json.loads(result.stdout.decode("utf-8"))
    except (UnicodeError, ValueError) as error:
        raise BuildControlError("Invalid backend quiescence probe output") from error
    if not isinstance(document, dict) or not isinstance(document.get("phase"), str):
        raise BuildControlError("Incomplete backend quiescence probe output")
    return document


def admit_backend_state(
    observed: Mapping[str, object] | None,
    control: BuildControl,
    *,
    execution_kind: str,
    lifecycle_mode: str = "auto",
    quiescence_probe: Callable[[str], dict] | None = None,
) -> tuple[str, dict]:
    """Admit a safe backend lifecycle state; never start or restart containers."""
    if lifecycle_mode not in {"auto", "pre-api", "quiescent-running", "offline"}:
        raise BuildControlError(f"Unsupported MCP check lifecycle mode: {lifecycle_mode!r}")

    if observed is None:
        if execution_kind == "interpreted" and lifecycle_mode in {"auto", "offline"}:
            return "offline-group-helper", {"phase": "offline", "backend_present": False}
        raise BuildControlError(
            "Selected group has no running backend service; compiled MCP checks require "
            "a running pre-API or quiescent backend (no autonomous start/restart)"
        )

    state = observed.get("State")
    if not isinstance(state, Mapping):
        raise BuildControlError("Observed backend container has no runtime state")
    if (
        state.get("Paused") is True
        or state.get("Restarting") is True
        or state.get("Dead") is True
        or state.get("OOMKilled") is True
    ):
        raise BuildControlError(
            "Backend container is in an unhealthy lifecycle state (paused/restarting/dead/OOM); "
            "no autonomous restart permitted"
        )

    running = state.get("Running")
    if running is False:
        if state.get("Status") != "exited" or state.get("ExitCode") != 0:
            raise BuildControlError(
                f"Stopped backend exited abnormally (status={state.get('Status')!r}, "
                f"exit_code={state.get('ExitCode')!r}); no autonomous start/restart permitted"
            )
        if execution_kind == "interpreted" and lifecycle_mode in {"auto", "offline"}:
            return "offline-group-helper", {"phase": "offline-stopped-backend", "backend_present": True}
        raise BuildControlError(
            "Selected group backend is stopped; compiled MCP checks require a running "
            "pre-API or quiescent backend (no autonomous start/restart)"
        )

    if running is not True:
        raise BuildControlError("Observed backend container has an unknown running state")

    if lifecycle_mode == "offline":
        raise BuildControlError("Offline MCP check mode requires a stopped or absent backend")

    backend_id = str(observed.get("Id", ""))
    probe_fn = quiescence_probe if quiescence_probe is not None else _probe_backend_quiescence
    evidence = probe_fn(backend_id)

    probe_error = evidence.get("probe_error")
    if probe_error is not None:
        raise BuildControlError(
            f"Backend quiescence probe failed closed ({probe_error}); refusing MCP check"
        )
    if evidence.get("active_solve") is True:
        raise BuildControlError(
            f"Refusing MCP check alongside an active Solve (run status={evidence.get('active_run_status')!r})"
        )
    if int(evidence.get("active_queue_items", 0)) > 0:
        raise BuildControlError(
            f"Refusing MCP check with active queue items ({evidence['active_queue_items']})"
        )
    solver_procs = evidence.get("solver_processes") or []
    if solver_procs:
        raise BuildControlError(
            f"Refusing MCP check with active solver processes: {', '.join(solver_procs)}"
        )
    if int(evidence.get("active_reservations", 0)) > 0 or int(evidence.get("active_local_leases", 0)) > 0:
        raise BuildControlError(
            "Refusing MCP check with active reservation or local compute lease in the group"
        )

    phase = evidence.get("phase")
    health = state.get("Health", {})
    health_status = health.get("Status") if isinstance(health, Mapping) else None

    if phase in {"pre-api", "pre-api-diagnostic"}:
        if lifecycle_mode == "quiescent-running":
            raise BuildControlError(
                "Requested quiescent-running mode, but backend is still in pre-API state"
            )
        return "pre-api", evidence

    if phase == "api-live":
        if lifecycle_mode == "pre-api":
            raise BuildControlError(
                "Requested pre-API mode, but backend API is already live; no autonomous restart permitted"
            )
        if health_status != "healthy":
            raise BuildControlError(
                f"Running live backend is not healthy (health={health_status!r}); refusing check"
            )
        return "quiescent-running", evidence

    raise BuildControlError(
        f"Backend is in an indeterminate startup phase ({phase!r}); retry once pre-API gate or API health settles"
    )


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
        failed = (int(fail_match.group(1)) if fail_match else 0) + (int(err_match.group(1)) if err_match else 0)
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


def _source_input_hashes(selected: Path, case_spec: McpCaseSpec) -> dict[str, str]:
    paths: list[Path] = []
    for name in (
        "justfile",
        "scripts/just_storage_shell.sh",
        "scripts/docker_dev.py",
        "scripts/docker_volume_dev.py",
        "scripts/docker_mcp_checks.py",
        "scripts/test_docker_mcp_checks.py",
        "scripts/docker_qa_target.py",
    ):
        candidate = selected / name
        if candidate.is_file():
            paths.append(candidate)
    if case_spec.execution_kind in {"compiled", "acceptance"}:
        for name in ("Cargo.toml", "Cargo.lock", "rust-toolchain.toml"):
            candidate = selected / name
            if candidate.is_file():
                paths.append(candidate)
        for directory in (
            "crates/fullmag-mcp",
            "crates/fullmag-application/src/agent_control",
            "crates/fullmag-api/src/agent_control",
        ):
            root = selected / directory
            if root.is_dir():
                paths.extend(
                    p for p in root.rglob("*")
                    if p.is_file() and p.suffix in {".rs", ".toml", ".json"}
                )
        for extra in (
            "apps/control-room/scripts/docker-dev-gateway.mjs",
            "apps/control-room/scripts/docker-dev-gateway.contract.mjs",
            "scripts/docker_mcp_grants.py",
            "scripts/test_docker_mcp_grants.py",
            "scripts/mcp/observer_acceptance.py",
            "scripts/mcp/fixtures/observer_cases.json",
        ):
            candidate = selected / extra
            if candidate.is_file():
                paths.append(candidate)
    unique = sorted(set(paths))
    return {
        str(path.relative_to(selected)): hashlib.sha256(path.read_bytes()).hexdigest()
        for path in unique
    }


def _select_backend_container(control: BuildControl) -> Mapping[str, object] | None:
    listed = docker_capture(
        "ps",
        "--all",
        "--quiet",
        "--no-trunc",
        "--filter",
        "label=com.docker.compose.project=" + control.project,
        "--filter",
        "label=com.docker.compose.service=backend",
    ).stdout.decode("utf-8", "strict").split()
    if not listed:
        return None
    if len(listed) != 1 or re.fullmatch(r"[0-9a-f]{64}", listed[0]) is None:
        raise BuildControlError(
            "MCP checks require at most one identified backend container in the selected Compose group"
        )
    document = codegen._inspect(listed[0])
    if document.get("Id") != listed[0]:
        raise BuildControlError("Inspected backend container identity changed during selection")
    return document


def _resolve_offline_helper_image(control: BuildControl, observed: Mapping[str, object] | None) -> str:
    if observed is not None:
        image = observed.get("Image")
        if isinstance(image, str) and re.fullmatch(r"sha256:[0-9a-f]{64}", image):
            return image
    verified = control.read("toolchain/verified.json", optional=True)
    if isinstance(verified, Mapping):
        image = verified.get("image_id")
        if isinstance(image, str) and re.fullmatch(r"sha256:[0-9a-f]{64}", image):
            return image
    raise BuildControlError(
        "Offline P00 check requires a verified group toolchain image (run `just docker-dev-toolchain` first) "
        "or an existing cleanly stopped backend container in this group"
    )


def _confirm_guest_exit(operation: dict, nonce: str, result: subprocess.CompletedProcess) -> None:
    marker = f"\nFULLMAG_QA_EXIT={nonce}:{result.returncode}\n".encode("utf-8")
    if not result.stderr.endswith(marker):
        raise ControlOutcomeUnknown("MCP check client lost its guest exit record")
    result.stderr = result.stderr[:-len(marker)]
    operation["daemon_pending"] = False
    operation["receipt"].setdefault("confirmed_guest_exits", []).append(result.returncode)


def _run_offline_interpreted(
    control: BuildControl,
    selected: Path,
    image_id: str,
    cmd: McpCommandSpec,
    operation: dict,
) -> tuple[int, bytes, bytes]:
    images = json.loads(docker_capture("image", "inspect", image_id).stdout)
    if len(images) != 1 or images[0].get("Id") != image_id:
        raise BuildControlError("Offline MCP check image identity differs")
    probe = BuildControl(control.identity, image_id)
    if probe.volume != control.volume or probe.namespace != control.namespace:
        raise BuildControlError("Offline MCP check altered the group control volume")

    guest_code = r'''import json, os, pathlib, subprocess, sys
root = pathlib.Path('/control/verification/mcp-check-tmp')
root.mkdir(parents=True, exist_ok=True)
mounts = [line.split() for line in pathlib.Path('/proc/self/mountinfo').read_text().splitlines()]
source_ro = any(parts[4] == '/opt/fullmag/source' and 'ro' in parts[5].split(',') for parts in mounts)
control_rw = any(parts[4] == '/control' and 'rw' in parts[5].split(',') for parts in mounts)
if not source_ro or not control_rw:
    raise RuntimeError('Offline MCP check source/control mount boundaries differ')
env = {k: v for k, v in os.environ.items() if not k.startswith('FULLMAG_')}
env.update(
    TMPDIR=str(root),
    PYTHONDONTWRITEBYTECODE='1',
    HOME=str(root / 'home'),
    USER='fullmag-checks',
    LOGNAME='fullmag-checks',
)
pathlib.Path(env['HOME']).mkdir(exist_ok=True)
argv = json.loads(sys.argv[1])
result = subprocess.run(
    argv,
    cwd='/opt/fullmag/source/scripts',
    env=env,
    stdout=subprocess.PIPE,
    stderr=subprocess.PIPE,
    timeout=180,
)
print(json.dumps({
    'exit_code': result.returncode,
    'source_mount_readonly': source_ro,
    'control_mount_writable': control_rw,
    'tmpdir': str(root),
    'stdout': result.stdout.decode('utf-8', 'replace'),
    'stderr': result.stderr.decode('utf-8', 'replace'),
}))
'''
    command = (
        "/usr/local/bin/python3 -B -c "
        + shlex.quote(guest_code)
        + " "
        + shlex.quote(json.dumps(list(cmd.argv)))
    )
    helper_name = "fullmag-mcp-check-" + uuid4().hex
    nonce = uuid4().hex
    prefix = shlex.join(["/bin/sh", "-c", EXIT_WITNESS, "qa", nonce])
    arguments = probe.helper_args(prefix + " " + command, name=helper_name)
    anchor = arguments.index("--entrypoint")
    arguments[anchor:anchor] = ["--volume", str(selected) + ":/opt/fullmag/source:ro"]
    if "--memory" in arguments:
        arguments[arguments.index("--memory") + 1] = "256m"
    if "--pids-limit" in arguments:
        arguments[arguments.index("--pids-limit") + 1] = "64"

    operation["receipt"]["offline_helper"] = helper_name
    operation["daemon_pending"] = True
    result = bounded_capture(arguments, data=b"", timeout=210, maximum=2 * 1024 * 1024)
    _confirm_guest_exit(operation, nonce, result)
    if result.returncode != 0:
        return result.returncode, result.stdout, result.stderr
    try:
        payload = json.loads(result.stdout.decode("utf-8"))
    except (UnicodeError, ValueError) as error:
        raise BuildControlError("Offline MCP check helper returned malformed JSON") from error
    if (
        not isinstance(payload, dict)
        or payload.get("source_mount_readonly") is not True
        or payload.get("control_mount_writable") is not True
        or payload.get("tmpdir") != "/control/verification/mcp-check-tmp"
        or type(payload.get("exit_code")) is not int
    ):
        raise BuildControlError("Offline MCP check helper failed mount/boundary validation")
    return (
        payload["exit_code"],
        str(payload.get("stdout", "")).encode("utf-8"),
        str(payload.get("stderr", "")).encode("utf-8"),
    )


def _run_in_backend(
    backend_id: str,
    cargo_home: str,
    cmd: McpCommandSpec,
    operation: dict,
    timeout: int = 3600,
) -> tuple[int, bytes, bytes]:
    nonce = uuid4().hex
    operation["daemon_pending"] = True
    result = docker_capture(
        "exec",
        "-e",
        "CARGO_HOME=" + cargo_home,
        backend_id,
        "/bin/sh",
        "-c",
        EXIT_WITNESS,
        "qa",
        nonce,
        "/usr/local/bin/python3",
        "-B",
        "-c",
        _COMPILED_CHECK_SCRIPT,
        cmd.runner,
        *cmd.argv,
        allow_failure=True,
        timeout=timeout,
    )
    _confirm_guest_exit(operation, nonce, result)
    return result.returncode, result.stdout, result.stderr


def build_report(
    *,
    case_spec: McpCaseSpec,
    identity: Mapping[str, str],
    control: BuildControl,
    source_commit: str,
    source_hashes: Mapping[str, str],
    lifecycle_mode: str,
    backend_container_id: str | None,
    image_id: str,
    report_path: str,
    command_results: list[dict],
    outcome: str,
    state: str,
    exit_code: int,
    reason: str,
    quiescence_evidence: Mapping[str, object],
) -> dict:
    source_hashes_sha256 = hashlib.sha256(
        json.dumps(source_hashes, sort_keys=True, separators=(",", ":")).encode("utf-8")
    ).hexdigest()
    totals = {
        "executed": sum(int(item["test_counts"]["executed"]) for item in command_results),
        "passed": sum(int(item["test_counts"]["passed"]) for item in command_results),
        "failed": sum(int(item["test_counts"]["failed"]) for item in command_results),
        "ignored": sum(int(item["test_counts"]["ignored"]) for item in command_results),
        "skipped": sum(int(item["test_counts"]["skipped"]) for item in command_results),
    }
    return {
        "schema": MCP_REPORT_SCHEMA,
        "case_id": case_spec.case_id,
        "gate": case_spec.gate,
        "description": case_spec.description,
        "selected_cases": [
            {
                "name": cmd.name,
                "runner": cmd.runner,
                "package": cmd.package,
                "cargo_target": cmd.cargo_target,
                "required_tests": list(cmd.required_tests),
            }
            for cmd in case_spec.commands
        ],
        "source": {
            "source_root": identity["source_root"],
            "source_commit": source_commit,
            "worktree_id": identity["worktree_id"],
            "source_hashes_sha256": source_hashes_sha256,
            "hashed_file_count": len(source_hashes),
        },
        "group": {
            "compose_project": control.project,
            "control_volume": control.volume,
            "backend_container_id": backend_container_id,
            "image_id": image_id,
            "lifecycle_mode": lifecycle_mode,
            "qa_target": QA_TARGET if case_spec.execution_kind == "compiled" else None,
        },
        "preflight": {
            "quiescence": dict(quiescence_evidence),
        },
        "outcome": outcome,
        "state": state,
        "exit_code": exit_code,
        "reason": reason,
        "test_counts": totals,
        "commands": command_results,
        "report_location": {
            "storage": "docker_control_volume",
            "volume": control.volume,
            "path": report_path,
        },
        "runtime_qualification": "NOT VERIFIED",
    }


def run_mcp_check_unmanaged(args) -> int:
    """Execute one closed MCP verification case inside the selected DEV group."""
    case_spec = select_case(getattr(args, "case", None))
    require_host()
    selected = Path(args.source_root).resolve(strict=True)
    layout = storage.resolve_layout(selected, "docker-all-gpu")
    identity = compose_project_identity(layout)
    registry_record = _read_worktree_registry_record(layout)
    validate_group_ownership(
        identity,
        expected_project=getattr(args, "expected_project", None),
        registry_record=registry_record,
    )

    configured = toolchain_configuration(selected, identity)
    base_helper_image = configured["services"]["fem-gpu-toolchain"]["build"]["args"][
        "FULLMAG_CUDA_BASE_IMAGE"
    ]
    control = BuildControl(identity, base_helper_image)
    control.prepare()

    source_commit = _source_commit(selected)
    before_hashes = _source_input_hashes(selected, case_spec)
    inputs = {
        "scope": "mcp-" + case_spec.case_id.lower(),
        "case_id": case_spec.case_id,
        "gate": case_spec.gate,
        "execution_kind": case_spec.execution_kind,
        "source_commit": source_commit,
        "source_hashes": before_hashes,
        "runtime_qualification": "NOT VERIFIED",
    }

    with control.operation("verification", inputs) as operation:
        root = operation["root"]
        report_rel = root + "/mcp-report.json"
        observed = _select_backend_container(control)
        if observed is not None:
            validate_group_ownership(
                identity,
                expected_project=getattr(args, "expected_project", None),
                observed_container=observed,
                registry_record=registry_record,
            )

        requested_mode = getattr(args, "lifecycle_mode", "auto") or "auto"
        resolved_mode, quiescence = admit_backend_state(
            observed,
            control,
            execution_kind=case_spec.execution_kind,
            lifecycle_mode=requested_mode,
        )

        backend_id: str | None = None
        cargo_home = "/build/cargo"
        if resolved_mode == "offline-group-helper":
            image_id = _resolve_offline_helper_image(control, observed)
            backend_id = observed["Id"] if observed is not None else None
        else:
            assert observed is not None
            admit_backend_mounts(observed, control)
            cargo_home = admit_cargo_home(observed, layout)
            backend_id = str(observed["Id"])
            image_id = str(observed["Image"])

        operation["receipt"].update(
            state="running",
            case_id=case_spec.case_id,
            lifecycle_mode=resolved_mode,
            backend_container_id=backend_id,
            image_id=image_id,
            report_path=report_rel,
        )
        control.write(root + "/receipt.json", operation["receipt"])

        command_results: list[dict] = []
        exit_code = 0
        overall_reason = "all_selected_tests_passed"
        all_stdout: list[bytes] = []
        all_stderr: list[bytes] = []

        for cmd in case_spec.commands:
            started = time.monotonic()
            if resolved_mode == "offline-group-helper":
                cmd_exit, raw_out, raw_err = _run_offline_interpreted(
                    control, selected, image_id, cmd, operation
                )
            else:
                assert backend_id is not None
                cmd_exit, raw_out, raw_err = _run_in_backend(
                    backend_id, cargo_home, cmd, operation
                )
            duration_ms = round((time.monotonic() - started) * 1000)
            all_stdout.append(raw_out)
            all_stderr.append(raw_err)
            out_rel = f"{root}/{cmd.name}.stdout.log"
            err_rel = f"{root}/{cmd.name}.stderr.log"
            bounded_out, out_trunc = _bound_log_bytes(raw_out)
            bounded_err, err_trunc = _bound_log_bytes(raw_err)
            control.write_bytes(out_rel, bounded_out)
            control.write_bytes(err_rel, bounded_err)

            out_text = raw_out.decode("utf-8", "replace")
            err_text = raw_err.decode("utf-8", "replace")
            counts = parse_test_counts(
                cmd.runner, out_text, err_text, required_tests=cmd.required_tests
            )
            cmd_ok = cmd_exit == 0 and counts["ok"]
            if cmd_exit == 75 and "backend build lock is busy" in err_text:
                cmd_reason = "backend_build_lock_busy"
            elif cmd_exit != 0:
                cmd_reason = (
                    counts["reason"] if counts["reason"] != "ok" else f"command_exited_{cmd_exit}"
                )
            else:
                cmd_reason = counts["reason"]

            command_results.append({
                "name": cmd.name,
                "runner": cmd.runner,
                "argv": list(cmd.argv),
                "exit_code": cmd_exit,
                "duration_ms": duration_ms,
                "ok": cmd_ok,
                "reason": cmd_reason,
                "test_counts": {
                    "executed": counts["executed"],
                    "passed": counts["passed"],
                    "failed": counts["failed"],
                    "ignored": counts["ignored"],
                    "skipped": counts["skipped"],
                },
                "missing_required_tests": counts["missing_required_tests"],
                "stdout_log": out_rel,
                "stderr_log": err_rel,
                "stdout_truncated": out_trunc,
                "stderr_truncated": err_trunc,
            })

            if not cmd_ok:
                exit_code = 75 if cmd_reason == "backend_build_lock_busy" else (cmd_exit if cmd_exit != 0 else 1)
                overall_reason = f"{cmd.name}:{cmd_reason}"
                break

        combined_out, _ = _bound_log_bytes(b"\n".join(all_stdout))
        combined_err, _ = _bound_log_bytes(b"\n".join(all_stderr))
        control.write_bytes(root + "/stdout.log", combined_out)
        control.write_bytes(root + "/stderr.log", combined_err)

        # Re-verify source stability and container identity after execution.
        if _source_input_hashes(selected, case_spec) != before_hashes:
            exit_code = 1
            overall_reason = "source_inputs_changed_during_check"
        if resolved_mode != "offline-group-helper":
            after = _select_backend_container(control)
            if (
                after is None
                or after.get("Id") != backend_id
                or after.get("State", {}).get("StartedAt") != observed["State"]["StartedAt"]
            ):
                exit_code = 1
                overall_reason = "backend_identity_changed_during_check"

        outcome = "PASS" if exit_code == 0 else ("BLOCKED" if exit_code == 75 else "FAIL")
        final_state = "succeeded" if exit_code == 0 else "failed-confirmed"
        report = build_report(
            case_spec=case_spec,
            identity=identity,
            control=control,
            source_commit=source_commit,
            source_hashes=before_hashes,
            lifecycle_mode=resolved_mode,
            backend_container_id=backend_id,
            image_id=image_id,
            report_path=report_rel,
            command_results=command_results,
            outcome=outcome,
            state=final_state,
            exit_code=exit_code,
            reason=overall_reason,
            quiescence_evidence=quiescence,
        )
        control.write(report_rel, report)
        operation["receipt"].update(
            state=final_state,
            exit_code=exit_code,
            outcome=outcome,
            reason=overall_reason,
            test_counts=report["test_counts"],
            report_path=report_rel,
        )
        control.write(root + "/receipt.json", operation["receipt"])
        mirror_console(json.dumps(report, indent=2, sort_keys=True) + "\n")
        return exit_code


@managed_engine
def run_mcp_check(args) -> int:
    """Engine-managed entrypoint invoked by docker_volume_dev.mcp_check."""
    return run_mcp_check_unmanaged(args)
