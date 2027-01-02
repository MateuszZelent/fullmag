"""Managed Docker DEV MCP verification runner (closed P00-P20 selection).

Every check belongs strictly to the selected checkout's Compose group, validates
worktree/group ownership and backend lifecycle state before execution, refuses
compilation alongside an active Solve (with pre- and post-execution quiescence
verification), fails closed on zero executed tests or missing required tests or
mid-check source/HEAD drift, and persists all technical logs and reports inside
the group's Docker BuildControl volume (never host storage).
"""
from __future__ import annotations

from collections.abc import Mapping
import hashlib
import inspect
import json
from pathlib import Path
import re
import shlex
import subprocess
import time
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
from docker_compose_identity import compose_project_identity
from docker_engine_inventory import managed_engine
from docker_qa_target import (
    EXIT_WITNESS,
    QA_TARGET,
    admit_backend_mounts,
    admit_cargo_home,
    apply_qa_environment,
)
import docker_dev_codegen as codegen

# Re-exported cohesive modules (S01 decomposition) for caller/test compatibility.
from docker_mcp_catalog import (
    ALLOWED_CASE_IDS,
    MCP_CASE_CATALOG,
    MCP_REPORT_SCHEMA,
    McpCaseSpec,
    McpCommandSpec,
    _bound_log_bytes,
    _source_commit,
    _source_input_hashes,
    parse_test_counts,
    select_case,
)
from docker_mcp_probe import (
    _ACTIVE_RUN_STATUSES,
    _ACTIVE_SOLVER_BINARIES,
    _QUIESCENCE_PROBE_FUNCTIONS,
    _QUIESCENCE_PROBE_SCRIPT,
    _probe_backend_quiescence as _probe_backend_quiescence_impl,
    _read_worktree_registry_record,
    _select_backend_container as _select_backend_container_impl,
    _select_service_container as _select_service_container_impl,
    admit_backend_state as _admit_backend_state_impl,
    assert_quiescence_evidence,
    resolve_existing_group_control,
    validate_group_ownership,
)


# Shared kernel-flock exclusion lock (R21) inside container-private tmpfs `/tmp`
# (never inside `/opt/fullmag/runtime-control`). Compiled MCP gates acquire
# LOCK_EX | LOCK_NB and verify quiescence under the lock before compiling;
# `fullmag-api` Compute admission acquires LOCK_SH | LOCK_NB before publishing
# durable queue/RunIntent state. Read-only `acceptance` (P09) and `interpreted`
# (P00) checks never acquire this lock so live Solve observation stays unblocked.
COMPILED_VERIFICATION_LOCK_PATH = "/tmp/fullmag-dev-locks/compiled-verification.lock"
COMPILED_VERIFICATION_LOCK_ENV = "FULLMAG_COMPILED_VERIFICATION_LOCK_PATH"


# Guest execution wrapper serialized by /build/.fullmag-backend-runtime.lock so
# compiled Rust tests never collide with package builds or maintenance, and for
# `execution_kind == "compiled"` additionally serialized by
# `/tmp/fullmag-dev-locks/compiled-verification.lock` against Compute admission.
_COMPILED_CHECK_SCRIPT = (
    inspect.getsource(apply_qa_environment)
    + "\n"
    + _QUIESCENCE_PROBE_FUNCTIONS
    + r'''
import fcntl, os, pathlib, stat, subprocess, sys


def _open_compiled_verification_lock():
    raw_path = os.environ.get(
        'FULLMAG_COMPILED_VERIFICATION_LOCK_PATH',
        '/tmp/fullmag-dev-locks/compiled-verification.lock',
    ).strip() or '/tmp/fullmag-dev-locks/compiled-verification.lock'
    lock_path = pathlib.Path(raw_path)
    if not lock_path.is_absolute() or any(part == '..' for part in lock_path.parts):
        raise RuntimeError('invalid compiled verification lock path')
    parent = lock_path.parent
    cur = pathlib.Path(parent.anchor)
    for part in parent.parts[1:]:
        cur = cur / part
        if cur == parent:
            break
        st = cur.lstat()
        if not stat.S_ISDIR(st.st_mode) or stat.S_ISLNK(st.st_mode):
            raise RuntimeError('compiled verification lock ancestor is not a real directory')
    try:
        os.mkdir(parent, 0o700)
    except FileExistsError:
        pass
    parent_st = parent.lstat()
    if (
        not stat.S_ISDIR(parent_st.st_mode)
        or stat.S_ISLNK(parent_st.st_mode)
        or parent_st.st_uid != os.geteuid()
        or (stat.S_IMODE(parent_st.st_mode) & 0o077) != 0
    ):
        raise RuntimeError('unsafe compiled verification lock directory')
    flags = os.O_RDWR | os.O_CREAT | getattr(os, 'O_NOFOLLOW', 0)
    lock_fd = os.open(lock_path, flags, 0o600)
    try:
        info = os.fstat(lock_fd)
        if (
            not stat.S_ISREG(info.st_mode)
            or info.st_nlink != 1
            or info.st_uid != os.geteuid()
            or (stat.S_IMODE(info.st_mode) & 0o077) != 0
        ):
            raise RuntimeError('unsafe compiled verification lock file')
    except BaseException:
        os.close(lock_fd)
        raise
    return lock_fd


execution_kind = sys.argv[1]
if execution_kind not in ('compiled', 'interpreted', 'acceptance'):
    raise RuntimeError(f'unsupported MCP check execution kind: {execution_kind!r}')
runner = sys.argv[2]
cmd = sys.argv[3:]
root = pathlib.Path('/build')
fd = os.open(root / '.fullmag-backend-runtime.lock', os.O_RDWR | os.O_CREAT | os.O_NOFOLLOW, 0o660)
compute_fd = None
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
    if execution_kind == 'compiled':
        compute_fd = _open_compiled_verification_lock()
        try:
            fcntl.flock(compute_fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            print("compiled verification exclusion lock is busy (active Compute admission or "
                  "concurrent compiled check); no MCP checks were run for this command.", file=sys.stderr)
            sys.exit(75)
        in_lock_failure = check_quiescence_in_lock(probe_quiescence())
        if in_lock_failure is not None:
            print(in_lock_failure[1], file=sys.stderr)
            sys.exit(75)
    environment = dict(os.environ)
    if runner == 'cargo-test':
        apply_qa_environment(root, environment)
        environment['CARGO_BUILD_JOBS'] = '2'
        # Isolate in-process cargo unit tests from the live container exclusion lock
        # already held by this wrapper so test-only routers do not self-deadlock.
        child_lock_dir = root / 'verification' / 'authoring-contracts' / 'tmp' / 'test-locks'
        child_lock_dir.mkdir(mode=0o700, exist_ok=True)
        os.chmod(child_lock_dir, 0o700)
        environment['FULLMAG_COMPILED_VERIFICATION_LOCK_PATH'] = str(
            child_lock_dir / 'compiled-verification.lock'
        )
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
    pass_fds = (fd, compute_fd) if compute_fd is not None else (fd,)
    result = subprocess.call(cmd, cwd=cwd, env=environment, pass_fds=pass_fds)
finally:
    if compute_fd is not None:
        os.close(compute_fd)
    os.close(fd)
sys.exit(result)
'''
)


def _select_backend_container(control: BuildControl) -> Mapping[str, object] | None:
    return _select_backend_container_impl(
        control,
        capture_fn=docker_capture,
        inspect_fn=codegen._inspect,
    )


def _select_frontend_container(control: BuildControl) -> Mapping[str, object] | None:
    return _select_service_container_impl(
        control,
        "frontend",
        capture_fn=docker_capture,
        inspect_fn=codegen._inspect,
    )


def _probe_backend_quiescence(backend_id: str) -> dict:
    return _probe_backend_quiescence_impl(backend_id, capture_fn=docker_capture)


def admit_backend_state(
    observed: Mapping[str, object] | None,
    control: BuildControl,
    *,
    execution_kind: str,
    lifecycle_mode: str = "auto",
    quiescence_probe=None,
) -> tuple[str, dict]:
    probe_fn = _probe_backend_quiescence if quiescence_probe is None else quiescence_probe
    return _admit_backend_state_impl(
        observed,
        control,
        execution_kind=execution_kind,
        lifecycle_mode=lifecycle_mode,
        quiescence_probe=probe_fn,
    )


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
    *,
    execution_kind: str = "compiled",
    timeout_seconds: int = 3600,
) -> tuple[int, bytes, bytes]:
    nonce = uuid4().hex
    exec_args: list[str] = [
        "exec",
        "-e",
        f"CARGO_HOME={cargo_home}",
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
        execution_kind,
        cmd.runner,
        *cmd.argv,
    ]
    operation["daemon_pending"] = True
    result = docker_capture(*exec_args, timeout=timeout_seconds, allow_failure=True)
    _confirm_guest_exit(operation, nonce, result)
    return result.returncode, result.stdout, result.stderr


_FRONTEND_CHECK_SCRIPT = r'''
import os, subprocess, sys
env = {
    k: v for k, v in os.environ.items()
    if not k.startswith('FULLMAG_MCP_GATEWAY_TOKEN') and not k.startswith('FULLMAG_API_AUTH_TOKEN')
}
env.setdefault('TMPDIR', '/tmp')
raise SystemExit(subprocess.call(sys.argv[1:], cwd='/state/development/workspace/apps/control-room', env=env))
'''


def _run_in_frontend(
    frontend_id: str,
    cmd: McpCommandSpec,
    operation: dict,
    *,
    timeout_seconds: int = 300,
) -> tuple[int, bytes, bytes]:
    nonce = uuid4().hex
    exec_args: list[str] = [
        "exec",
        frontend_id,
        "/bin/sh",
        "-c",
        EXIT_WITNESS,
        "qa",
        nonce,
        "/usr/local/bin/python3",
        "-B",
        "-c",
        _FRONTEND_CHECK_SCRIPT,
        *cmd.argv,
    ]
    operation["daemon_pending"] = True
    result = docker_capture(*exec_args, timeout=timeout_seconds, allow_failure=True)
    _confirm_guest_exit(operation, nonce, result)
    return result.returncode, result.stdout, result.stderr


def build_report(
    *,
    case_spec: McpCaseSpec,
    identity: Mapping[str, str],
    control: BuildControl,
    source_commit: str,
    source_commit_after: str | None = None,
    source_hashes: Mapping[str, str],
    source_hashes_after: Mapping[str, str] | None = None,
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
    post_quiescence_evidence: Mapping[str, object] | None = None,
) -> dict:
    source_hashes_sha256 = hashlib.sha256(
        json.dumps(source_hashes, sort_keys=True, separators=(",", ":")).encode("utf-8")
    ).hexdigest()
    after_hashes = source_hashes if source_hashes_after is None else source_hashes_after
    after_commit = source_commit if source_commit_after is None else source_commit_after
    source_hashes_sha256_after = hashlib.sha256(
        json.dumps(after_hashes, sort_keys=True, separators=(",", ":")).encode("utf-8")
    ).hexdigest()
    totals = {
        "executed": sum(int(item["test_counts"]["executed"]) for item in command_results),
        "passed": sum(int(item["test_counts"]["passed"]) for item in command_results),
        "failed": sum(int(item["test_counts"]["failed"]) for item in command_results),
        "ignored": sum(int(item["test_counts"]["ignored"]) for item in command_results),
        "skipped": sum(int(item["test_counts"]["skipped"]) for item in command_results),
    }
    preflight: dict[str, object] = {"quiescence": dict(quiescence_evidence)}
    if case_spec.execution_kind == "compiled":
        preflight["compute_exclusion_lock"] = {
            "lock_path": COMPILED_VERIFICATION_LOCK_PATH,
            "env_override": COMPILED_VERIFICATION_LOCK_ENV,
            "mode": "flock_exclusive_with_in_lock_quiescence",
        }
    if post_quiescence_evidence is not None:
        preflight["post_quiescence"] = dict(post_quiescence_evidence)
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
            "source_commit_after": after_commit,
            "worktree_id": identity["worktree_id"],
            "source_hashes_sha256": source_hashes_sha256,
            "source_hashes_sha256_after": source_hashes_sha256_after,
            "source_stable": after_commit == source_commit and after_hashes == source_hashes,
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
        "preflight": preflight,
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

    control = resolve_existing_group_control(
        selected,
        identity,
        toolchain_config_fn=toolchain_configuration,
        build_control_cls=BuildControl,
    )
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
        else:
            assert observed is not None
            backend_id = str(observed["Id"])
            image_id = str(observed.get("Image", ""))
            admit_backend_mounts(observed, control)
            if case_spec.execution_kind == "compiled":
                cargo_home = admit_cargo_home(observed, layout)

        needs_frontend = any(cmd.service == "frontend" for cmd in case_spec.commands)
        observed_frontend: Mapping[str, object] | None = None
        frontend_id: str | None = None
        if needs_frontend:
            observed_frontend = _select_frontend_container(control)
            if observed_frontend is None:
                raise BuildControlError(
                    "Selected group has no running frontend service required for gateway contract checks "
                    "(no autonomous start/restart)"
                )
            validate_group_ownership(
                identity,
                expected_project=getattr(args, "expected_project", None),
                observed_container=observed_frontend,
                registry_record=registry_record,
                expected_service="frontend",
            )
            fstate = observed_frontend.get("State")
            if not isinstance(fstate, Mapping) or fstate.get("Running") is not True:
                raise BuildControlError(
                    "Selected group frontend service is not running (no autonomous start/restart)"
                )
            frontend_id = str(observed_frontend["Id"])

        command_results: list[dict] = []
        all_stdout: list[bytes] = []
        all_stderr: list[bytes] = []
        exit_code = 0
        overall_reason = "all_selected_tests_passed"

        for cmd in case_spec.commands:
            started = time.monotonic()
            if cmd.service == "frontend":
                assert frontend_id is not None
                cmd_exit, raw_out, raw_err = _run_in_frontend(
                    frontend_id, cmd, operation
                )
            elif resolved_mode == "offline-group-helper":
                cmd_exit, raw_out, raw_err = _run_offline_interpreted(
                    control, selected, image_id, cmd, operation
                )
            else:
                assert backend_id is not None
                cmd_exit, raw_out, raw_err = _run_in_backend(
                    backend_id,
                    cargo_home,
                    cmd,
                    operation,
                    execution_kind=case_spec.execution_kind,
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
            elif cmd_exit == 75 and "compiled verification exclusion lock is busy" in err_text:
                cmd_reason = "compiled_verification_lock_busy"
            elif cmd_exit == 75 and "active_solve_detected_under_exclusion_lock" in err_text:
                cmd_reason = "active_solve_detected_under_exclusion_lock"
            elif cmd_exit == 75 and (
                "quiescence probe failed under compiled verification exclusion lock" in err_text
                or "indeterminate_backend_phase_under_exclusion_lock" in err_text
            ):
                cmd_reason = "quiescence_probe_failed_under_exclusion_lock"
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
                if cmd_exit == 75 and cmd_reason in {
                    "backend_build_lock_busy",
                    "compiled_verification_lock_busy",
                    "active_solve_detected_under_exclusion_lock",
                    "quiescence_probe_failed_under_exclusion_lock",
                }:
                    exit_code = 75
                else:
                    exit_code = cmd_exit if cmd_exit != 0 else 1
                overall_reason = f"{cmd.name}:{cmd_reason}"
                break

        combined_out, _ = _bound_log_bytes(b"\n".join(all_stdout))
        combined_err, _ = _bound_log_bytes(b"\n".join(all_stderr))
        control.write_bytes(root + "/stdout.log", combined_out)
        control.write_bytes(root + "/stderr.log", combined_err)

        # R09: Re-verify BOTH git HEAD commit and full gate input digests after execution.
        after_commit = _source_commit(selected)
        after_hashes = _source_input_hashes(selected, case_spec)
        if after_commit != source_commit:
            exit_code = 1
            overall_reason = "source_commit_changed_during_check"
        elif after_hashes != before_hashes:
            exit_code = 1
            overall_reason = "source_inputs_changed_during_check"

        post_quiescence: dict | None = None
        if resolved_mode != "offline-group-helper":
            after = _select_backend_container(control)
            if (
                after is None
                or after.get("Id") != backend_id
                or after.get("State", {}).get("StartedAt") != observed["State"]["StartedAt"]
            ):
                exit_code = 1
                overall_reason = "backend_identity_changed_during_check"
            elif case_spec.execution_kind == "compiled" and exit_code == 0:
                # B03 exclusivity: confirm no active Solve, queue item, reservation,
                # or lease started concurrently while compiling inside backend.
                assert backend_id is not None
                try:
                    post_quiescence = _probe_backend_quiescence(backend_id)
                    assert_quiescence_evidence(post_quiescence)
                except BuildControlError:
                    exit_code = 1
                    overall_reason = "active_solve_detected_during_check"

        outcome = "PASS" if exit_code == 0 else ("BLOCKED" if exit_code == 75 else "FAIL")
        final_state = "succeeded" if exit_code == 0 else "failed-confirmed"
        report = build_report(
            case_spec=case_spec,
            identity=identity,
            control=control,
            source_commit=source_commit,
            source_commit_after=after_commit,
            source_hashes=before_hashes,
            source_hashes_after=after_hashes,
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
            post_quiescence_evidence=post_quiescence,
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
