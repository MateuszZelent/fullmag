"""Group ownership validation, backend selection, and fail-closed quiescence admission."""
from __future__ import annotations

from collections.abc import Callable, Mapping
import json
from pathlib import Path
import re

from docker_build_control import (
    BuildControl,
    BuildControlError,
    docker_capture,
    toolchain_configuration,
)
from docker_compose_identity import validate_source_labels
import docker_dev_codegen as codegen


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

# Executed inside the group's persistent backend container (both standalone via
# `_QUIESCENCE_PROBE_SCRIPT` and inline under the R21 exclusive `flock` inside
# `_COMPILED_CHECK_SCRIPT`). Uses ONLY stdlib (`pathlib.Path`, never bare `Path`),
# validates `compute_queue.v1` with `item["state"]`, resolves ledger via
# `FULLMAG_HOST_LEDGER_ROOT` (`/host-ledger/ledger`), scans both `resource_leases`
# and `preparation_resource_leases`, and fails closed on truncated/malformed state.
_QUIESCENCE_PROBE_FUNCTIONS = r'''
import json, os, pathlib, stat, urllib.error, urllib.request

ACTIVE_RUN_STATUSES = {
    'pending', 'queued', 'starting', 'running', 'cancelling',
    'paused', 'preparing', 'reconciling', 'awaiting_limit_confirmation',
}
COMPUTE_QUEUE_STATES = {
    'pending_materialization', 'accepted', 'queued', 'preparing', 'running', 'stopping',
}
SOLVER_BINARIES = {
    'fullmag-api-accepted-worker',
    'fullmag-api-accepted-fem-preparer',
    'fullmag-api-accepted-supervisor',
    'fullmag-bin',
}
MAX_DOC_BYTES = 8 * 1024 * 1024
MAX_LEASE_FILES = 10000


def probe_quiescence(api_base_url='http://127.0.0.1:8081'):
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

    def _build(phase, api_health=None, active_solve=False, active_run_status=None,
               active_queue_items=0, active_reservations=0, active_local_leases=0,
               active_preparation_leases=0, queue_states=None, probe_error=None):
        return {
            'phase': phase,
            'api_health': api_health,
            'active_solve': active_solve,
            'active_run_status': active_run_status,
            'active_queue_items': active_queue_items,
            'queue_states': sorted(set(queue_states or [])),
            'solver_processes': sorted(solver_processes),
            'active_reservations': active_reservations,
            'active_local_leases': active_local_leases,
            'active_preparation_leases': active_preparation_leases,
            'probe_error': probe_error,
        }

    def _read_bounded_json_file(path_obj, label):
        if path_obj.is_symlink():
            return None, f'{label}_symlink'
        fd = None
        try:
            fd = os.open(path_obj, os.O_RDONLY | getattr(os, 'O_NOFOLLOW', 0) | getattr(os, 'O_NONBLOCK', 0))
            st = os.fstat(fd)
            if not stat.S_ISREG(st.st_mode) or st.st_nlink != 1 or st.st_size > MAX_DOC_BYTES:
                return None, f'{label}_unsafe_or_oversized'
            data = bytearray()
            while len(data) <= MAX_DOC_BYTES:
                chunk = os.read(fd, min(65536, MAX_DOC_BYTES + 1 - len(data)))
                if not chunk:
                    break
                data.extend(chunk)
            if len(data) > MAX_DOC_BYTES:
                return None, f'{label}_oversized'
            return json.loads(bytes(data).decode('utf-8')), None
        except FileNotFoundError:
            return None, 'not_found'
        except (OSError, UnicodeDecodeError, ValueError):
            return None, f'{label}_unreadable_or_invalid'
        finally:
            if fd is not None:
                os.close(fd)

    # Check host resource ledger via FULLMAG_HOST_LEDGER_ROOT (/host-ledger/ledger).
    active_reservations = 0
    ledger_root_raw = os.environ.get('FULLMAG_HOST_LEDGER_ROOT', '/host-ledger/ledger').strip()
    ledger_root = pathlib.Path(ledger_root_raw or '/host-ledger/ledger')
    ledger_path = ledger_root / 'HOST_RESOURCE_LEDGER.json'
    if ledger_path.exists() or ledger_path.is_symlink():
        ledger, ledger_err = _read_bounded_json_file(ledger_path, 'host_ledger')
        if ledger_err is not None or not isinstance(ledger, dict) or not isinstance(ledger.get('reservations'), list):
            return _build('probe-error', probe_error=ledger_err or 'host_ledger_invalid_shape')
        for item in ledger['reservations']:
            if not isinstance(item, dict):
                return _build('probe-error', probe_error='host_ledger_malformed_reservation')
            if item.get('state') != 'released':
                active_reservations += 1

    # Check BOTH resource_leases and preparation_resource_leases without silent truncation.
    active_local_leases = 0
    active_preparation_leases = 0
    runs_env = os.environ.get('FULLMAG_RUNS_ROOT', '/state/runs/docker-all').strip()
    runs_root = pathlib.Path(runs_env or '/state/runs/docker-all') / 'session-store' / 'runs'
    if runs_root.is_symlink():
        return _build('probe-error', active_reservations=active_reservations, probe_error='runs_root_symlink')
    if runs_root.is_dir():
        scanned = 0
        for kind in ('resource_leases', 'preparation_resource_leases'):
            for lease in runs_root.glob(f'*/{kind}/*/*.json'):
                scanned += 1
                if scanned > MAX_LEASE_FILES:
                    return _build(
                        'probe-error',
                        active_reservations=active_reservations,
                        active_local_leases=active_local_leases,
                        active_preparation_leases=active_preparation_leases,
                        probe_error='lease_scan_truncated',
                    )
                doc, lease_err = _read_bounded_json_file(lease, kind)
                if lease_err == 'not_found':
                    continue
                if lease_err is not None or not isinstance(doc, dict):
                    return _build(
                        'probe-error',
                        active_reservations=active_reservations,
                        active_local_leases=active_local_leases,
                        active_preparation_leases=active_preparation_leases,
                        probe_error=lease_err or f'{kind}_invalid_shape',
                    )
                if doc.get('state') != 'released' or not doc.get('released_at'):
                    active_local_leases += 1
                    if kind == 'preparation_resource_leases':
                        active_preparation_leases += 1

    def api_get(path, *, auth_token=None):
        headers = {'Accept': 'application/json', 'Host': '127.0.0.1:8081'}
        if auth_token:
            headers['Authorization'] = 'Bearer ' + auth_token
        req = urllib.request.Request(api_base_url + path, headers=headers)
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
        return _build(
            'pre-api' if not api_running else 'api-starting',
            active_reservations=active_reservations,
            active_local_leases=active_local_leases,
            active_preparation_leases=active_preparation_leases,
        )
    if (hz_err is not None or hz_status != 200 or not isinstance(hz_doc, dict)
            or hz_doc.get('service') != 'fullmag-api'):
        return _build(
            'api-error',
            active_reservations=active_reservations,
            active_local_leases=active_local_leases,
            active_preparation_leases=active_preparation_leases,
            probe_error=f'healthz_failed_status_{hz_status}_{hz_err or "bad_payload"}',
        )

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
        token_path = pathlib.Path(raw_file)
        if not token_path.is_absolute() or any(part == '..' for part in token_path.parts):
            return None, 'invalid_auth_token_file_path'
        cur = pathlib.Path(token_path.anchor)
        for part in token_path.parts[1:]:
            cur /= part
            try:
                st = cur.lstat()
            except OSError:
                return None, 'missing_auth_token_file'
            if stat.S_ISLNK(st.st_mode):
                return None, 'symlink_auth_token_file'
        fd = None
        try:
            fd = os.open(token_path, os.O_RDONLY | getattr(os, 'O_NOFOLLOW', 0) | getattr(os, 'O_NONBLOCK', 0))
            st = os.fstat(fd)
            if (not stat.S_ISREG(st.st_mode) or st.st_nlink != 1
                    or st.st_uid != os.getuid() or stat.S_IMODE(st.st_mode) != 0o600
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
        return _build(
            'api-error',
            active_reservations=active_reservations,
            active_local_leases=active_local_leases,
            active_preparation_leases=active_preparation_leases,
            probe_error=auth_err,
        )

    health_status, health_doc, health_err = api_get('/v2/platform/health', auth_token=auth_token)
    if (health_err is not None or health_status != 200 or not isinstance(health_doc, dict)
            or health_doc.get('status') not in {'ok', 'degraded'}
            or type(health_doc.get('active_session')) is not bool):
        return _build(
            'api-error',
            active_reservations=active_reservations,
            active_local_leases=active_local_leases,
            active_preparation_leases=active_preparation_leases,
            probe_error=f'platform_health_status_{health_status}_{health_err or "invalid"}',
        )

    api_health = health_doc['status']
    active_session = health_doc['active_session']
    phase = 'pre-api-diagnostic' if (api_health == 'degraded' and active_session is False) else 'api-live'

    # Validate real compute_queue.v1 schema using `item["state"]` (never `status`).
    # Any non-empty `items` (including pending_materialization, accepted, stopping)
    # or non-null `next_cursor` represents active durable queue work.
    q_status, q_doc, q_err = api_get('/v2/platform/compute/queue', auth_token=auth_token)
    if (q_err is not None or q_status != 200 or not isinstance(q_doc, dict)
            or q_doc.get('schema_version') != 'compute_queue.v1'
            or not isinstance(q_doc.get('revision'), str) or not q_doc['revision']
            or not isinstance(q_doc.get('items'), list)):
        return _build(
            phase,
            api_health=api_health,
            active_reservations=active_reservations,
            active_local_leases=active_local_leases,
            active_preparation_leases=active_preparation_leases,
            probe_error=f'compute_queue_status_{q_status}_{q_err or "invalid_schema"}',
        )

    queue_states = []
    for item in q_doc['items']:
        if not isinstance(item, dict) or not isinstance(item.get('state'), str) or not item['state']:
            return _build(
                phase,
                api_health=api_health,
                active_reservations=active_reservations,
                active_local_leases=active_local_leases,
                active_preparation_leases=active_preparation_leases,
                probe_error='compute_queue_malformed_item_state',
            )
        queue_states.append(item['state'].lower())

    active_queue_items = len(q_doc['items'])
    if q_doc.get('next_cursor') is not None and active_queue_items == 0:
        return _build(
            phase,
            api_health=api_health,
            active_reservations=active_reservations,
            active_local_leases=active_local_leases,
            active_preparation_leases=active_preparation_leases,
            probe_error='compute_queue_unexpected_cursor_with_empty_page',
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
            return _build(
                phase,
                api_health=api_health,
                active_queue_items=active_queue_items,
                active_reservations=active_reservations,
                active_local_leases=active_local_leases,
                active_preparation_leases=active_preparation_leases,
                queue_states=queue_states,
                probe_error=f'current_run_status_{r_status}_{r_err or "invalid"}',
            )

    return _build(
        phase,
        api_health=api_health,
        active_solve=active_solve,
        active_run_status=active_run_status,
        active_queue_items=active_queue_items,
        active_reservations=active_reservations,
        active_local_leases=active_local_leases,
        active_preparation_leases=active_preparation_leases,
        queue_states=queue_states,
    )


def check_quiescence_in_lock(evidence):
    probe_error = evidence.get('probe_error')
    if probe_error is not None:
        return (
            'quiescence_probe_failed_under_exclusion_lock',
            f'quiescence probe failed under compiled verification exclusion lock ({probe_error}); no MCP checks were run.',
        )
    if evidence.get('active_solve') is True:
        return (
            'active_solve_detected_under_exclusion_lock',
            f"active_solve_detected_under_exclusion_lock: active_run_status={evidence.get('active_run_status')!r}",
        )
    if int(evidence.get('active_queue_items', 0)) > 0:
        states = evidence.get('queue_states') or []
        detail = f" ({', '.join(states)})" if states else ''
        return (
            'active_solve_detected_under_exclusion_lock',
            f"active_solve_detected_under_exclusion_lock: active_queue_items={evidence['active_queue_items']}{detail}",
        )
    solver_procs = evidence.get('solver_processes') or []
    if solver_procs:
        return (
            'active_solve_detected_under_exclusion_lock',
            f"active_solve_detected_under_exclusion_lock: solver_processes={','.join(solver_procs)}",
        )
    if (
        int(evidence.get('active_reservations', 0)) > 0
        or int(evidence.get('active_local_leases', 0)) > 0
        or int(evidence.get('active_preparation_leases', 0)) > 0
    ):
        return (
            'active_solve_detected_under_exclusion_lock',
            'active_solve_detected_under_exclusion_lock: active reservation or local compute/preparation lease',
        )
    phase = evidence.get('phase')
    if phase not in {'pre-api', 'pre-api-diagnostic', 'api-live'}:
        return (
            'quiescence_probe_failed_under_exclusion_lock',
            f'indeterminate_backend_phase_under_exclusion_lock: phase={phase!r}',
        )
    return None
'''

_QUIESCENCE_PROBE_SCRIPT = _QUIESCENCE_PROBE_FUNCTIONS + "\nprint(json.dumps(probe_quiescence()))\n"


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


def resolve_existing_group_control(
    selected: Path,
    identity: Mapping[str, str],
    *,
    toolchain_config_fn: Callable[[Path, Mapping[str, str]], Mapping[str, object]] | None = None,
    build_control_cls: type[BuildControl] | None = None,
) -> BuildControl:
    """Instantiate BuildControl for an existing group using P00's pinned helper image."""
    loader = toolchain_configuration if toolchain_config_fn is None else toolchain_config_fn
    control_cls = BuildControl if build_control_cls is None else build_control_cls
    configured = loader(selected, identity)
    base_helper_image = configured["services"]["fem-gpu-toolchain"]["build"]["args"][
        "FULLMAG_CUDA_BASE_IMAGE"
    ]
    return control_cls(identity, base_helper_image)


def validate_group_ownership(
    identity: Mapping[str, str],
    *,
    expected_project: str | None = None,
    observed_container: Mapping[str, object] | None = None,
    registry_record: Mapping[str, object] | None = None,
    expected_service: str = "backend",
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
            raise BuildControlError(f"Observed {expected_service} container has no Compose labels")
        expected_labels = {
            "com.docker.compose.project": project,
            "com.docker.compose.service": expected_service,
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

        if expected_service == "backend":
            env_map = codegen._environment(observed_container)
            env_root = env_map.get("FULLMAG_SOURCE_HOST_ROOT")
            if env_root != source_root:
                raise BuildControlError(
                    f"Foreign source root environment rejected: {env_root!r} != {source_root!r}"
                )
        mounts = observed_container.get("Mounts")
        if not isinstance(mounts, list):
            raise BuildControlError(f"Observed {expected_service} container has no mount inventory")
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
        if expected_service == "frontend":
            expected_scripts_src = str(Path(source_root) / "apps" / "control-room" / "scripts")
            scripts_dest = "/state/development/workspace/apps/control-room/scripts"
            scripts_mounts = [
                row for row in mounts
                if isinstance(row, Mapping) and row.get("Destination") == scripts_dest
            ]
            if (
                len(scripts_mounts) != 1
                or scripts_mounts[0].get("Type") != "bind"
                or scripts_mounts[0].get("RW") is not False
                or scripts_mounts[0].get("Source") != expected_scripts_src
            ):
                raise BuildControlError(
                    "Foreign or writable frontend scripts bind mount rejected"
                )


def _select_service_container(
    control: BuildControl,
    service: str,
    *,
    capture_fn=None,
    inspect_fn=None,
) -> Mapping[str, object] | None:
    capture = docker_capture if capture_fn is None else capture_fn
    inspect_container = codegen._inspect if inspect_fn is None else inspect_fn
    listed = capture(
        "ps",
        "--all",
        "--quiet",
        "--no-trunc",
        "--filter",
        "label=com.docker.compose.project=" + control.project,
        "--filter",
        "label=com.docker.compose.service=" + service,
    ).stdout.decode("utf-8", "strict").split()
    if not listed:
        return None
    if len(listed) != 1 or re.fullmatch(r"[0-9a-f]{64}", listed[0]) is None:
        raise BuildControlError(
            f"MCP checks require at most one identified {service} container in the selected Compose group"
        )
    document = inspect_container(listed[0])
    if document.get("Id") != listed[0]:
        raise BuildControlError(f"Inspected {service} container identity changed during selection")
    return document


def _select_backend_container(
    control: BuildControl,
    *,
    capture_fn=None,
    inspect_fn=None,
) -> Mapping[str, object] | None:
    return _select_service_container(
        control,
        "backend",
        capture_fn=capture_fn,
        inspect_fn=inspect_fn,
    )


def _probe_backend_quiescence(backend_id: str, *, capture_fn=None) -> dict:
    capture = docker_capture if capture_fn is None else capture_fn
    result = capture(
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


def assert_quiescence_evidence(evidence: Mapping[str, object]) -> None:
    """Fail closed if any active Solve, queue item, solver process, reservation, or lease exists."""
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
        states = evidence.get("queue_states") or []
        detail = f" ({', '.join(states)})" if states else ""
        raise BuildControlError(
            f"Refusing MCP check with active queue items ({evidence['active_queue_items']}){detail}"
        )
    solver_procs = evidence.get("solver_processes") or []
    if solver_procs:
        raise BuildControlError(
            f"Refusing MCP check with active solver processes: {', '.join(solver_procs)}"
        )
    if (
        int(evidence.get("active_reservations", 0)) > 0
        or int(evidence.get("active_local_leases", 0)) > 0
        or int(evidence.get("active_preparation_leases", 0)) > 0
    ):
        raise BuildControlError(
            "Refusing MCP check with active reservation or local compute/preparation lease in the group"
        )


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

    # Read-only loopback acceptance (P09) may observe a live healthy API even
    # during an active Solve, whereas compiled and interpreted checks require
    # strict quiescence so compilation never competes with a solver.
    if execution_kind != "acceptance":
        assert_quiescence_evidence(evidence)
    elif evidence.get("probe_error") is not None:
        raise BuildControlError(
            f"Backend probe failed closed ({evidence['probe_error']}); refusing acceptance check"
        )

    phase = evidence.get("phase")
    health = state.get("Health", {})
    health_status = health.get("Status") if isinstance(health, Mapping) else None

    if phase in {"pre-api", "pre-api-diagnostic"}:
        if lifecycle_mode == "quiescent-running" or execution_kind == "acceptance":
            raise BuildControlError(
                "Requested live API mode, but backend is still in pre-API state"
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
        return ("live-acceptance" if execution_kind == "acceptance" else "quiescent-running"), evidence

    raise BuildControlError(
        f"Backend is in an indeterminate startup phase ({phase!r}); retry once pre-API gate or API health settles"
    )
