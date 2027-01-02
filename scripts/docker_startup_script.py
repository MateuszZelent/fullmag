"""Validate and activate one explicit Docker workspace startup script.

The host launcher owns source admission and the container owns execution.  A
startup script is never executed by this module and is never sent through the
legacy ``fullmag-bin`` scratch CLI.  The API must lower it through the live
accepted-v2 path after checking the same immutable bytes that the launcher
attested.
"""
from __future__ import annotations

import hashlib
import http.client
import json
import os
import re
import stat
import uuid
from contextlib import nullcontext
import urllib.error
import urllib.parse
import urllib.request
from dataclasses import dataclass
from pathlib import Path
from typing import Any, Mapping

import fullmag_storage as storage


AUTHORIZATION_SCHEMA = "fullmag.docker-startup-script.v1"
REQUEST_SCHEMA = "fullmag.startup-script-activation-request.v1"
RESPONSE_SCHEMA = "fullmag.startup-script-activation.v1"
ACTIVATION_RECEIPT_SCHEMA = "fullmag.docker-startup-activation-receipt.v1"
STARTUP_ACTIVATION_DIAGNOSTIC_SCHEMA = "fullmag.startup-activation-diagnostic.v1"
AUTHORIZATION_KIND = "explicit_startup_script"
# The existing script importer and Python helper both use a 1 MiB source
# boundary.  Startup must not create a larger, parallel script transport.
# Keep the bridge outside the browser v2 resource tree.  The API owner wires
# this beside the existing `/v1/internal/live/current/*` runner bridge and
# applies the normal current-session/epoch owner fence there.
STARTUP_ENDPOINT = "/v1/internal/live/current/startup"
RETIREMENT_ENDPOINT = "/v1/internal/live/current/retire"
RETIREMENT_REQUEST_SCHEMA = "fullmag.live-workspace-retirement-request.v1"
RETIREMENT_RESPONSE_SCHEMA = "fullmag.live-workspace-retirement-response.v1"
RETIREMENT_DIAGNOSTIC_SCHEMA = "fullmag.live-retirement-diagnostic.v1"
RETIREMENT_TIMEOUT_SECONDS = 30.0
# These canonical codes are emitted before archive publication or pointer
# mutation. Unknown codes stay quarantined after a POST.
RETIREMENT_NO_MUTATION_CODES = frozenset({
    "live_retirement_invalid_request", "live_retirement_current_mismatch",
    "live_retirement_runtime_not_terminal", "live_retirement_busy",
    "live_retirement_capture_failed",
})
MAX_SCRIPT_BYTES = 1024 * 1024
MAX_PROVENANCE_BYTES = 256 * 1024
MAX_RESPONSE_BYTES = 1024 * 1024
MAX_ACTIVATION_RECEIPT_BYTES = 2 * MAX_RESPONSE_BYTES
MAX_RETIREMENT_MANIFEST_BYTES = 512 * 1024
STARTUP_ACTIVATION_TIMEOUT_SECONDS = 2100.0
ACTIVATE_TIMEOUT_MAX_SECONDS = 10800
MAX_STARTUP_REJECTION_MESSAGE_CHARS = 2048
STARTUP_REJECTION_TRUNCATION_MARKER = "\n...[message middle truncated]...\n"
SHA256_RE = re.compile(r"^[0-9a-f]{64}$")
COMMIT_RE = re.compile(r"^[0-9a-f]{40}$")
REQUEST_ID_RE = re.compile(r"^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$")
SOLVER_PROFILE_SCHEMA = "accepted_solver_profile.v1"
SOLVER_PROFILE_PRESET = {
    "schema_version": SOLVER_PROFILE_SCHEMA,
    "config": {
        "enabled": True,
        "sample_every": 1,
        "sample_interval_wall_ms": 0,
        "max_samples": 128,
        "emit_engine_log": False,
        "persist_artifact": True,
    },
}
CUDA_TRACE_SCHEMA = "accepted_cuda_trace.v1"
CUDA_TRACE_PRESET = {
    "schema_version": CUDA_TRACE_SCHEMA,
    "max_bytes": 536870912,
    "max_duration_ms": 60000,
}
CUDA_TRACE_COMPAT_MAX_BYTES = frozenset({67108864, 134217728})
STARTUP_RECEIPT_KEY_ENV = "FULLMAG_STARTUP_RECEIPT_KEY"
STARTUP_RECEIPT_ROOT = Path("/opt/fullmag/control/backend")
PROVENANCE_SHA256_ENV = "FULLMAG_STARTUP_PROVENANCE_SHA256"
ACTIVATION_RECEIPT_PATH = Path("/state/.fullmag/docker-startup/activation.json")
# Script authoring/capability failures are command outcomes. A rejected
# execution-policy envelope is a launcher/protocol error and stays fatal.
SCRIPT_REJECTION_CODES = frozenset({
    "bad_request", "validation_error", "unprocessable_entity", "unsupported_capability",
    # Canonical accepted-study validation runs before durable RunIntent admission.
    # Do not include commit/catalog/storage errors or accept an "accepted_" prefix.
    "accepted_execution_command_unsupported", "accepted_study_plan_invalid",
    "accepted_execution_stage_missing", "accepted_gpu_scope_unsupported",
    "accepted_execution_plan_invalid", "accepted_backend_unsupported",
    "accepted_frequency_response_unsupported",
    "accepted_study_step_unsupported", "accepted_study_step_ambiguous",
    "accepted_script_capture_invalid", "accepted_script_capture_required",
    "accepted_script_compilation_failed",
    "invalid_solver_profile", "accepted_solver_profile_unsupported",
    "invalid_cuda_trace", "accepted_cuda_trace_unsupported",
    # Output mapping validation is pure and precedes durable run admission.
    "docker_startup_output_mapping_required", "docker_startup_output_mapping_invalid",
})


class StartupScriptError(ValueError):
    """Fail-closed source or activation admission error."""


def _bounded_rejection_message(message: str) -> str:
    """Keep the start and final cause of a long bounded API rejection."""

    if len(message) <= MAX_STARTUP_REJECTION_MESSAGE_CHARS:
        return message
    marker = STARTUP_REJECTION_TRUNCATION_MARKER
    available = MAX_STARTUP_REJECTION_MESSAGE_CHARS - len(marker)
    head_length = (available + 1) // 2
    tail_length = available - head_length
    return message[:head_length] + marker + message[-tail_length:]


class StartupScriptRejected(StartupScriptError):
    """An authoritative script validation rejection, before solver admission."""

    def __init__(self, http_status: int, code: str, message: str):
        self.http_status = http_status
        self.code = code
        self.message = _bounded_rejection_message(message)
        super().__init__(f"startup script rejected (HTTP {http_status}, {code}): {self.message}")


class _StartupActivationTransportUnknown(StartupScriptError):
    """The activation request may have reached the API without a result."""


class _StartupActivationReceiptExists(StartupScriptError):
    """The exclusive marker open lost a create race with another starter."""


class StartupActivationOutcomeUnknown(StartupScriptError):
    """A POST may have reached the API; its durable marker forbids retry."""

    def __init__(self, started: Mapping[str, Any], message: str):
        authorization = started.get("authorization")
        self.started = dict(started)
        self.diagnostic = {
            "schema": STARTUP_ACTIVATION_DIAGNOSTIC_SCHEMA,
            "state": "unknown",
            "request_id": started.get("request_id"),
            "source_sha256": started.get("source_sha256"),
            "source_relative": (
                authorization.get("source_relative")
                if isinstance(authorization, Mapping) else None
            ),
            "durable_state": "started",
            "error": str(message)[-4096:],
        }
        super().__init__(self.diagnostic["error"])


class RetirementRefused(StartupScriptError):
    """A verified refusal before this operation could mutate the workspace."""

    def __init__(self, operation_id: str, code: str):
        if code not in RETIREMENT_NO_MUTATION_CODES | {"preflight_failed"}:
            raise StartupScriptError("retirement refusal code is invalid")
        self.diagnostic = {
            "schema": "fullmag.live-retirement-refusal.v1",
            "state": "refused",
            "operation_id": _validate_request_id(operation_id),
            "code": code,
        }
        super().__init__("workspace retirement refused before mutation: " + code)


class RetirementOutcomeUnknown(StartupScriptError):
    """The retirement POST may have committed without a visible response."""

    def __init__(
        self,
        operation_id: str,
        phase: str,
        message: str,
        *,
        retirement: Mapping[str, Any] | None = None,
    ):
        self.diagnostic = {
            "schema": RETIREMENT_DIAGNOSTIC_SCHEMA,
            "state": "unknown",
            "operation_id": operation_id,
            "phase": phase,
            "error": str(message)[-4096:],
        }
        if retirement is not None:
            self.diagnostic["retirement"] = dict(retirement)
        super().__init__(self.diagnostic["error"])


class _NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, request, fp, code, msg, headers, newurl):
        raise StartupScriptError("startup activation API redirect is not allowed")


def _reject_duplicate_keys(pairs: list[tuple[str, Any]]) -> dict[str, Any]:
    result: dict[str, Any] = {}
    for key, value in pairs:
        if key in result:
            raise StartupScriptError(f"startup metadata contains duplicate key {key!r}")
        result[key] = value
    return result


def _no_reparse_path(path: Path, label: str, *, require_directory: bool = False) -> Path:
    """Return an existing absolute path after lexical and reparse checks."""

    path = Path(path).expanduser()
    if not path.is_absolute():
        raise StartupScriptError(f"{label} must be an absolute path")
    lexical = Path(os.path.abspath(str(path)))
    try:
        resolved = path.resolve(strict=True)
    except (OSError, RuntimeError) as error:
        raise StartupScriptError(f"{label} is unavailable: {path}") from error
    if os.path.normcase(str(lexical)) != os.path.normcase(str(resolved)):
        raise StartupScriptError(f"{label} must not traverse a symlink or reparse point")
    for ancestor in (path, *path.parents):
        try:
            if storage.is_link(ancestor):
                raise StartupScriptError(
                    f"{label} traverses a symlink or reparse point: {ancestor}"
                )
        except OSError as error:
            raise StartupScriptError(f"cannot inspect {label}: {error}") from error
    try:
        metadata = path.stat()
    except OSError as error:
        raise StartupScriptError(f"cannot inspect {label}: {error}") from error
    if require_directory:
        if not stat.S_ISDIR(metadata.st_mode):
            raise StartupScriptError(f"{label} must be a directory")
    elif not stat.S_ISREG(metadata.st_mode):
        raise StartupScriptError(f"{label} must be a regular file")
    return resolved


def _bounded_regular(path: Path, maximum: int, label: str) -> bytes:
    """Read an owned bounded file through the native no-follow helper."""

    path = _no_reparse_path(path, label)
    if os.name == "nt":
        # This helper opens a native handle, checks the reparse tag, and reads
        # from that handle.  It is the only supported Windows path read here.
        from windows_folder_host import read_owned_regular

        return read_owned_regular(path, maximum=maximum)
    flags = os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_NONBLOCK", 0)
    try:
        descriptor = os.open(path, flags)
    except OSError as error:
        raise StartupScriptError(f"cannot open {label}: {error}") from error
    try:
        metadata = os.fstat(descriptor)
        if not stat.S_ISREG(metadata.st_mode) or metadata.st_size > maximum:
            raise StartupScriptError(f"{label} must be a bounded regular file")
        data = bytearray()
        while len(data) <= maximum:
            chunk = os.read(descriptor, min(64 * 1024, maximum + 1 - len(data)))
            if not chunk:
                break
            data.extend(chunk)
        if len(data) > maximum:
            raise StartupScriptError(f"{label} exceeds the {maximum}-byte bound")
        return bytes(data)
    except OSError as error:
        raise StartupScriptError(f"cannot read {label}: {error}") from error
    finally:
        os.close(descriptor)


def _contained_relative(path: Path, root: Path, label: str) -> str:
    try:
        relative = path.relative_to(root)
    except ValueError as error:
        raise StartupScriptError(f"{label} must be inside the selected readonly checkout") from error
    if not relative.parts or any(part in {"", ".", ".."} for part in relative.parts):
        raise StartupScriptError(f"{label} has an invalid relative path")
    return relative.as_posix()


def _container_script_path(source_relative: str) -> str:
    # source_relative was produced from a checked path, but keep this boundary
    # explicit because the resulting value is sent to another process.
    parts = source_relative.split("/")
    if (
        not parts
        or "\\" in source_relative
        or "\x00" in source_relative
        or any(not part or part in {".", ".."} for part in parts)
    ):
        raise StartupScriptError("startup script relative path is invalid")
    return "/opt/fullmag/source/" + "/".join(parts)


def _validate_request_id(value: str) -> str:
    if not isinstance(value, str) or not REQUEST_ID_RE.fullmatch(value):
        raise StartupScriptError("startup request id is invalid")
    return value


@dataclass(frozen=True)
class StartupScriptAuthorization:
    """Host-attested script identity and its fixed container projection."""

    source_root: Path
    source_path: Path
    source_relative: str
    source_sha256: str
    source_size_bytes: int
    container_source_root: str
    container_script_path: str
    request_id: str
    source_commit: str | None = None
    solver_profile: dict[str, Any] | None = None
    cuda_trace: dict[str, Any] | None = None

    def as_dict(self) -> dict[str, Any]:
        value = {
            "schema": AUTHORIZATION_SCHEMA,
            "authorization": AUTHORIZATION_KIND,
            "source_root": str(self.source_root),
            "source_path": str(self.source_path),
            "source_relative": self.source_relative,
            "source_sha256": self.source_sha256,
            "source_size_bytes": self.source_size_bytes,
            "source_commit": self.source_commit,
            "container_source_root": self.container_source_root,
            "container_script_path": self.container_script_path,
            "request_id": self.request_id,
            "execution_policy": {
                "mode": "canonical_live_v2",
                "auto_study": True,
                "interactive": "script_metadata",
                "wait_for_solve": "script_metadata",
                "legacy_cli": False,
            },
        }
        if self.solver_profile is not None:
            value["solver_profile"] = dict(self.solver_profile)
        if self.cuda_trace is not None:
            value["cuda_trace"] = dict(self.cuda_trace)
        return value


def prepare(
    source_root: str | os.PathLike[str],
    script_path: str | os.PathLike[str],
    *,
    request_id: str,
    source_commit: str | None = None,
    container_source_root: str = "/opt/fullmag/source",
    solver_profile: bool = False,
    cuda_trace: bool = False,
) -> StartupScriptAuthorization:
    """Admit a regular Python file relative to one readonly checkout."""

    if type(solver_profile) is not bool:
        raise StartupScriptError("solver profile opt-in must be a boolean")
    if type(cuda_trace) is not bool:
        raise StartupScriptError("cuda trace opt-in must be a boolean")
    root = _no_reparse_path(Path(source_root), "startup source checkout", require_directory=True)
    candidate = Path(script_path).expanduser()
    if not candidate.is_absolute():
        candidate = root / candidate
    candidate = _no_reparse_path(candidate, "startup script")
    relative = _contained_relative(candidate, root, "startup script")
    if not relative.lower().endswith(".py"):
        raise StartupScriptError("startup script must have a .py extension")
    data = _bounded_regular(candidate, MAX_SCRIPT_BYTES, "startup script")
    try:
        data.decode("utf-8")
    except UnicodeDecodeError as error:
        raise StartupScriptError("startup script must be UTF-8") from error
    if not isinstance(container_source_root, str) or container_source_root != "/opt/fullmag/source":
        raise StartupScriptError("startup container source root is immutable")
    if source_commit is not None and (
        not isinstance(source_commit, str) or not COMMIT_RE.fullmatch(source_commit)
    ):
        raise StartupScriptError("startup source commit must be a full lowercase SHA-1")
    return StartupScriptAuthorization(
        source_root=root,
        source_path=candidate,
        source_relative=relative,
        source_sha256=hashlib.sha256(data).hexdigest(),
        source_size_bytes=len(data),
        source_commit=source_commit,
        container_source_root=container_source_root,
        container_script_path=_container_script_path(relative),
        request_id=_validate_request_id(request_id),
        solver_profile=_solver_profile_wrapper() if solver_profile else None,
        cuda_trace=_cuda_trace_wrapper() if cuda_trace else None,
    )


def _solver_profile_wrapper() -> dict[str, Any]:
    return {
        "schema_version": SOLVER_PROFILE_SCHEMA,
        "config": dict(SOLVER_PROFILE_PRESET["config"]),
    }


def _validate_solver_profile(value: object, label: str) -> dict[str, Any]:
    if not isinstance(value, Mapping) or set(value) != {"schema_version", "config"}:
        raise StartupScriptError(f"{label} solver profile wrapper is invalid")
    if value.get("schema_version") != SOLVER_PROFILE_SCHEMA:
        raise StartupScriptError(f"{label} solver profile schema is unsupported")
    config = value.get("config")
    expected = SOLVER_PROFILE_PRESET["config"]
    if not isinstance(config, Mapping) or set(config) != set(expected):
        raise StartupScriptError(f"{label} solver profile config is invalid")
    for key, expected_value in expected.items():
        observed = config.get(key)
        if type(observed) is not type(expected_value) or observed != expected_value:
            raise StartupScriptError(f"{label} solver profile preset differs at {key}")
    return _solver_profile_wrapper()


def solver_profile_sha256(value: object) -> str:
    """Hash the complete profile wrapper using the Rust canonical JSON rules."""

    wrapper = _validate_solver_profile(value, "solver profile")
    payload = json.dumps(
        wrapper, ensure_ascii=False, sort_keys=True, separators=(",", ":")
    ).encode("utf-8")
    return hashlib.sha256(payload).hexdigest()


def _cuda_trace_wrapper() -> dict[str, Any]:
    return dict(CUDA_TRACE_PRESET)


def _validate_cuda_trace(value: object, label: str) -> dict[str, Any]:
    if not isinstance(value, Mapping) or set(value) != set(CUDA_TRACE_PRESET):
        raise StartupScriptError(f"{label} cuda trace wrapper is invalid")
    if (type(value.get("schema_version")) is not str
            or value.get("schema_version") != CUDA_TRACE_SCHEMA):
        raise StartupScriptError(f"{label} cuda trace schema is unsupported")
    max_bytes = value.get("max_bytes")
    if (type(max_bytes) is not int
            or max_bytes not in {*CUDA_TRACE_COMPAT_MAX_BYTES, CUDA_TRACE_PRESET["max_bytes"]}):
        raise StartupScriptError(f"{label} cuda trace preset differs at max_bytes")
    max_duration_ms = value.get("max_duration_ms")
    if (type(max_duration_ms) is not int
            or max_duration_ms != CUDA_TRACE_PRESET["max_duration_ms"]):
        raise StartupScriptError(f"{label} cuda trace preset differs at max_duration_ms")
    # Preserve the exact accepted wrapper so historical 64/128 MiB request
    # and session digests remain stable while new opt-ins use the 512 MiB preset.
    return dict(value)


def cuda_trace_sha256(value: object) -> str:
    """Hash the complete immutable trace wrapper using canonical JSON."""

    wrapper = _validate_cuda_trace(value, "cuda trace")
    payload = json.dumps(
        wrapper, ensure_ascii=False, sort_keys=True, separators=(",", ":")
    ).encode("utf-8")
    return hashlib.sha256(payload).hexdigest()


def _pinned_parent(path: Path):
    """Hold native parent handles while publishing a one-shot receipt."""

    if os.name != "nt":
        return nullcontext()
    try:
        from windows_folder_host import _pinned_no_reparse_ancestors
    except ImportError as error:
        raise StartupScriptError("native Windows provenance pinning helper is unavailable") from error
    return _pinned_no_reparse_ancestors(path)


def _json_payload(value: Mapping[str, Any], maximum: int, label: str) -> bytes:
    try:
        payload = (json.dumps(value, indent=2, ensure_ascii=False) + "\n").encode("utf-8")
    except (TypeError, ValueError) as error:
        raise StartupScriptError(f"{label} is not serializable JSON") from error
    if len(payload) > maximum:
        raise StartupScriptError(f"{label} exceeds its {maximum}-byte bound")
    return payload


def _exclusive_json(
    path: Path,
    value: Mapping[str, Any],
    *,
    label: str = "startup provenance",
    maximum: int | None = None,
) -> str:
    """Create one durable JSON file without replacing a concurrent publication."""

    parent = _no_reparse_path(path.parent, f"{label} parent", require_directory=True)
    payload = _json_payload(value, maximum, label) if maximum is not None else (
        json.dumps(value, indent=2, ensure_ascii=False) + "\n"
    ).encode("utf-8")
    # The Windows CRT defaults file descriptors to text mode.  Provenance is
    # attested as bytes, so force binary mode before writing; otherwise the
    # CRT may expand LF to CRLF and the returned digest would not describe the
    # durable file that the container later reads.
    flags = (
        os.O_WRONLY
        | os.O_CREAT
        | os.O_EXCL
        | getattr(os, "O_NOFOLLOW", 0)
        | getattr(os, "O_BINARY", 0)
    )
    parent_fd = None
    descriptor = None
    try:
        with _pinned_parent(parent):
            if os.name != "nt" and hasattr(os, "O_DIRECTORY"):
                parent_fd = os.open(str(parent), os.O_RDONLY | os.O_DIRECTORY | getattr(os, "O_NOFOLLOW", 0))
                try:
                    descriptor = os.open(path.name, flags, 0o660, dir_fd=parent_fd)
                except FileExistsError as error:
                    raise _StartupActivationReceiptExists(
                        f"{label} destination already exists"
                    ) from error
            else:
                try:
                    descriptor = os.open(str(parent / path.name), flags, 0o660)
                except FileExistsError as error:
                    raise _StartupActivationReceiptExists(
                        f"{label} destination already exists"
                    ) from error
            offset = 0
            while offset < len(payload):
                offset += os.write(descriptor, payload[offset:])
            os.fsync(descriptor)
            if parent_fd is not None:
                os.fsync(parent_fd)
    except OSError as error:
        raise StartupScriptError(f"cannot publish {label}: {error}") from error
    finally:
        if descriptor is not None:
            os.close(descriptor)
        if parent_fd is not None:
            os.close(parent_fd)
    return hashlib.sha256(payload).hexdigest()


def _exclusive_retirement_intent(path: Path, value: Mapping[str, Any]) -> None:
    """Publish complete flushed bytes atomically without replacing a racer.

    Linking the completed same-directory temp is an exclusive publication;
    a crash before linking leaves no final marker, and a crash afterwards
    leaves a complete intent. No retirement POST precedes parent fsync.
    """
    parent = _no_reparse_path(path.parent, "retirement intent parent", require_directory=True)
    payload = _json_payload(value, MAX_RETIREMENT_RECEIPT_BYTES, "retirement intent")
    temporary_name = f".{path.name}.{uuid.uuid4().hex}.tmp"
    temporary = parent / temporary_name
    descriptor = parent_fd = None
    created = False
    try:
        with _pinned_parent(parent):
            if os.name != "nt":
                parent_fd = os.open(parent, os.O_RDONLY | os.O_DIRECTORY | getattr(os, "O_NOFOLLOW", 0))
            descriptor = os.open(temporary_name if parent_fd is not None else temporary,
                                 os.O_WRONLY | os.O_CREAT | os.O_EXCL | getattr(os, "O_NOFOLLOW", 0)
                                 | getattr(os, "O_BINARY", 0), 0o660, dir_fd=parent_fd)
            created = True
            offset = 0
            while offset < len(payload):
                written = os.write(descriptor, payload[offset:])
                if written <= 0:
                    raise OSError("short retirement intent write")
                offset += written
            os.fsync(descriptor)
            os.close(descriptor)
            descriptor = None
            try:
                if parent_fd is not None:
                    os.link(temporary_name, path.name, src_dir_fd=parent_fd, dst_dir_fd=parent_fd, follow_symlinks=False)
                else:
                    os.link(temporary, path, follow_symlinks=False)
            except FileExistsError as error:
                raise _StartupActivationReceiptExists("retirement intent destination already exists") from error
            if parent_fd is not None:
                os.unlink(temporary_name, dir_fd=parent_fd)
                created = False
                os.fsync(parent_fd)
            else:
                os.unlink(temporary)
                created = False
    except OSError as error:
        raise StartupScriptError(f"cannot publish retirement intent: {error}") from error
    finally:
        if descriptor is not None:
            os.close(descriptor)
        if created:
            try:
                os.unlink(temporary_name if parent_fd is not None else temporary, dir_fd=parent_fd)
            except OSError:
                pass
        if parent_fd is not None:
            os.close(parent_fd)


def _ensure_activation_receipt_parent(path: Path) -> Path:
    """Create the one missing receipt directory under an already owned state root."""

    path = Path(path).expanduser()
    if not path.is_absolute():
        raise StartupScriptError("startup activation receipt must be an absolute path")
    parent = path.parent
    # The entrypoint creates /state/.fullmag before importing this helper.  Do
    # not recursively create arbitrary path components: only the final,
    # helper-owned directory may be added here.
    state_parent = _no_reparse_path(parent.parent, "startup activation state parent", require_directory=True)
    if os.path.lexists(parent):
        return _no_reparse_path(parent, "startup activation receipt parent", require_directory=True)
    try:
        with _pinned_parent(state_parent):
            os.mkdir(parent, 0o770)
    except FileExistsError:
        pass
    except OSError as error:
        raise StartupScriptError(f"cannot create startup activation receipt parent: {error}") from error
    result = _no_reparse_path(parent, "startup activation receipt parent", require_directory=True)
    if os.name != "nt":
        try:
            descriptor = os.open(
                str(state_parent),
                os.O_RDONLY | getattr(os, "O_DIRECTORY", 0) | getattr(os, "O_NOFOLLOW", 0),
            )
            try:
                os.fsync(descriptor)
            finally:
                os.close(descriptor)
        except OSError as error:
            raise StartupScriptError("cannot durably publish startup activation parent") from error
    return result


def activation_receipt_path_for_key(key: str) -> Path:
    """Return the managed receipt path for one request-key digest."""

    if not isinstance(key, str) or not SHA256_RE.fullmatch(key):
        raise StartupScriptError("startup activation receipt key is invalid")
    return STARTUP_RECEIPT_ROOT / ("script-activation-" + key) / "activation.json"


def _replace_json(
    path: Path,
    value: Mapping[str, Any],
    *,
    label: str,
    maximum: int,
) -> str:
    """Atomically replace a validated receipt with a flushed terminal result."""

    path = Path(path)
    parent = _no_reparse_path(path.parent, f"{label} parent", require_directory=True)
    _no_reparse_path(path, label)
    payload = _json_payload(value, maximum, label)
    temporary_name = f".{path.name}.{uuid.uuid4().hex}.tmp"
    temporary = parent / temporary_name
    flags = (
        os.O_WRONLY
        | os.O_CREAT
        | os.O_EXCL
        | getattr(os, "O_NOFOLLOW", 0)
        | getattr(os, "O_BINARY", 0)
    )
    parent_fd = None
    descriptor = None
    try:
        with _pinned_parent(parent):
            if os.name != "nt" and hasattr(os, "O_DIRECTORY"):
                parent_fd = os.open(
                    str(parent), os.O_RDONLY | os.O_DIRECTORY | getattr(os, "O_NOFOLLOW", 0)
                )
                descriptor = os.open(temporary_name, flags, 0o660, dir_fd=parent_fd)
            else:
                descriptor = os.open(str(temporary), flags, 0o660)
            offset = 0
            while offset < len(payload):
                offset += os.write(descriptor, payload[offset:])
            os.fsync(descriptor)
            if descriptor is not None:
                os.close(descriptor)
                descriptor = None
            if os.name != "nt":
                os.replace(
                    temporary_name,
                    path.name,
                    src_dir_fd=parent_fd,
                    dst_dir_fd=parent_fd,
                )
                os.fsync(parent_fd)
            else:
                from windows_folder_host import _replace_write_through

                _replace_write_through(temporary, path)
    except OSError as error:
        raise StartupScriptError(f"cannot publish {label}: {error}") from error
    finally:
        if descriptor is not None:
            os.close(descriptor)
        if parent_fd is not None:
            os.close(parent_fd)
        try:
            if os.path.lexists(temporary):
                os.unlink(temporary)
        except OSError:
            # The terminal publication error is the useful evidence; never
            # remove an unrelated path while trying to clean our own temp name.
            pass
    return hashlib.sha256(payload).hexdigest()


def write_provenance(path: str | os.PathLike[str], authorization: StartupScriptAuthorization) -> str:
    """Publish the bounded startup authorization into the run-owned state."""

    return _exclusive_json(Path(path), authorization.as_dict())


def _load_provenance_with_digest(path: str | os.PathLike[str]) -> tuple[dict[str, Any], str]:
    raw = _bounded_regular(Path(path), MAX_PROVENANCE_BYTES, "startup provenance")
    try:
        value = json.loads(raw.decode("utf-8"), object_pairs_hook=_reject_duplicate_keys)
    except (UnicodeDecodeError, json.JSONDecodeError) as error:
        raise StartupScriptError("startup provenance is not valid JSON") from error
    if not isinstance(value, dict) or value.get("schema") != AUTHORIZATION_SCHEMA:
        raise StartupScriptError("startup provenance schema mismatch")
    if value.get("authorization") != AUTHORIZATION_KIND:
        raise StartupScriptError("startup provenance authorization mismatch")
    return value, hashlib.sha256(raw).hexdigest()


def _load_provenance(path: str | os.PathLike[str]) -> dict[str, Any]:
    return _load_provenance_with_digest(path)[0]


def build_activation_request(authorization: Mapping[str, Any]) -> dict[str, Any]:
    """Build the fixed live-v2 request; no executable command is accepted."""

    if authorization.get("schema") != AUTHORIZATION_SCHEMA:
        raise StartupScriptError("startup authorization schema mismatch")
    if authorization.get("authorization") != AUTHORIZATION_KIND:
        raise StartupScriptError("startup authorization kind mismatch")
    source_sha256 = authorization.get("source_sha256")
    source_relative = authorization.get("source_relative")
    source_path = authorization.get("container_script_path")
    source_root = authorization.get("container_source_root")
    request_id = _validate_request_id(authorization.get("request_id"))
    if not isinstance(source_sha256, str) or not SHA256_RE.fullmatch(source_sha256):
        raise StartupScriptError("startup authorization has an invalid SHA-256")
    if not isinstance(source_relative, str) or not source_relative.lower().endswith(".py"):
        raise StartupScriptError("startup authorization has an invalid relative path")
    if source_path != _container_script_path(source_relative):
        raise StartupScriptError("startup authorization container path mismatch")
    if source_root != "/opt/fullmag/source":
        raise StartupScriptError("startup authorization container root mismatch")
    source_commit = authorization.get("source_commit")
    if source_commit is not None and (
        not isinstance(source_commit, str) or not COMMIT_RE.fullmatch(source_commit)
    ):
        raise StartupScriptError("startup authorization commit is invalid")
    request = {
        "schema": REQUEST_SCHEMA,
        "authorization": AUTHORIZATION_KIND,
        "request_id": request_id,
        "source": {
            "path": source_path,
            "root": source_root,
            "relative": source_relative,
            "sha256": source_sha256,
            "commit": source_commit,
        },
        "execution": {
            "mode": "canonical_live_v2",
            "auto_study": True,
            "interactive": "script_metadata",
            "wait_for_solve": "script_metadata",
            "legacy_cli": False,
        },
    }
    if "solver_profile" in authorization:
        request["solver_profile"] = _validate_solver_profile(
            authorization["solver_profile"], "startup authorization"
        )
    if "cuda_trace" in authorization:
        request["cuda_trace"] = _validate_cuda_trace(
            authorization["cuda_trace"], "startup authorization"
        )
    return request


PINNED_CONTAINER_API_PORT = 8081
BACKEND_RECEIPT_SCHEMA = "fullmag.docker-process-tree.v1"
MAX_BACKEND_RECEIPT_BYTES = 512 * 1024
DEFAULT_RUNTIME_CONTROL_ROOT = Path("/opt/fullmag/runtime-control")
DEFAULT_BACKEND_RECEIPT_PATHS = (
    DEFAULT_RUNTIME_CONTROL_ROOT / "runtime-service/process-tree.json",
    Path("/state/.fullmag/runtime-service/process-tree.json"),
)


def _expected_local_api_port() -> int:
    raw = os.environ.get("FULLMAG_API_PORT")
    if raw is None or not raw.strip():
        return PINNED_CONTAINER_API_PORT
    text = raw.strip()
    if not text.isascii() or not text.isdecimal():
        raise StartupScriptError("FULLMAG_API_PORT must be a valid TCP port")
    port = int(text, 10)
    if not 1 <= port <= 65535:
        raise StartupScriptError("FULLMAG_API_PORT must be a valid TCP port")
    return port


def _pinned_local_api_base(api_base: str, label: str) -> str:
    """Validate that api_base targets the exact pinned container backend port."""

    parsed = urllib.parse.urlsplit(api_base)
    try:
        port = parsed.port
    except ValueError as error:
        raise StartupScriptError(f"{label} API port is invalid") from error
    expected_port = _expected_local_api_port()
    if (parsed.scheme != "http" or parsed.hostname not in {"127.0.0.1", "localhost"}
            or port != expected_port or parsed.username is not None or parsed.password is not None
            or parsed.path not in {"", "/"} or parsed.query or parsed.fragment):
        raise StartupScriptError(
            f"{label} API must be the pinned local backend on port {expected_port}"
        )
    return f"http://{parsed.hostname}:{expected_port}"


def _read_api_auth_token_file(raw_path: str) -> str:
    path = Path(raw_path)
    if not path.is_absolute() or any(part == ".." for part in path.parts):
        raise StartupScriptError("FULLMAG_API_AUTH_TOKEN_FILE must be absolute without parent traversal")
    current = Path(path.anchor)
    for part in path.parts[1:]:
        current /= part
        try:
            st = current.lstat()
        except OSError as error:
            raise StartupScriptError(f"cannot inspect FULLMAG_API_AUTH_TOKEN_FILE: {error}") from error
        if stat.S_ISLNK(st.st_mode):
            raise StartupScriptError("FULLMAG_API_AUTH_TOKEN_FILE must not traverse a symlink")
    descriptor: int | None = None
    try:
        descriptor = os.open(
            path,
            os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_NONBLOCK", 0),
        )
        metadata = os.fstat(descriptor)
        if (
            not stat.S_ISREG(metadata.st_mode)
            or metadata.st_nlink != 1
            or metadata.st_uid != os.getuid()
            or stat.S_IMODE(metadata.st_mode) != 0o600
            or metadata.st_size > 256
        ):
            raise StartupScriptError(
                "FULLMAG_API_AUTH_TOKEN_FILE must be a 0600 regular file owned by backend"
            )
        raw = os.read(descriptor, 257)
        if len(raw) > 256:
            raise StartupScriptError("FULLMAG_API_AUTH_TOKEN_FILE exceeds size bound")
    except OSError as error:
        raise StartupScriptError(f"cannot read FULLMAG_API_AUTH_TOKEN_FILE: {error}") from error
    finally:
        if descriptor is not None:
            os.close(descriptor)
    try:
        token = raw.decode("ascii").strip()
    except UnicodeDecodeError as error:
        raise StartupScriptError("FULLMAG_API_AUTH_TOKEN_FILE is not valid ASCII") from error
    if not token or "\r" in token or "\n" in token:
        raise StartupScriptError("FULLMAG_API_AUTH_TOKEN_FILE contains invalid header characters")
    return token


def _api_auth_token() -> str | None:
    token = os.environ.get("FULLMAG_API_AUTH_TOKEN", "").strip()
    if token:
        if "\r" in token or "\n" in token:
            raise StartupScriptError("FULLMAG_API_AUTH_TOKEN contains invalid header characters")
        return token
    token_file = os.environ.get("FULLMAG_API_AUTH_TOKEN_FILE", "").strip()
    if token_file:
        return _read_api_auth_token_file(token_file)
    return None


def _canonical_nonzero_uuid(raw: Any, label: str) -> str:
    if not isinstance(raw, str):
        raise StartupScriptError(f"{label} must be a canonical nonzero UUID")
    value = raw.strip()
    try:
        parsed = uuid.UUID(value)
    except ValueError as error:
        raise StartupScriptError(f"{label} must be a canonical nonzero UUID") from error
    if parsed.int == 0 or str(parsed) != value:
        raise StartupScriptError(f"{label} must be a canonical nonzero UUID")
    return value


def _validated_absolute_env_path(name: str) -> Path | None:
    raw = os.environ.get(name)
    if raw is None or not raw.strip():
        return None
    path = Path(raw.strip())
    if not path.is_absolute() or any(part == ".." for part in path.parts):
        raise StartupScriptError(f"{name} must be an absolute path without traversal")
    return path


def _backend_receipt_candidate_paths() -> list[Path]:
    explicit_backend = _validated_absolute_env_path("FULLMAG_BACKEND_RECEIPT_PATH")
    explicit_runtime = _validated_absolute_env_path("FULLMAG_RUNTIME_PROCESS_RECEIPT")
    if (
        explicit_backend is not None
        and explicit_runtime is not None
        and explicit_backend != explicit_runtime
    ):
        raise StartupScriptError(
            "FULLMAG_BACKEND_RECEIPT_PATH differs from FULLMAG_RUNTIME_PROCESS_RECEIPT"
        )
    if explicit_backend is not None:
        return [explicit_backend]
    if explicit_runtime is not None:
        return [explicit_runtime]

    configured_roots: list[Path] = []
    for env_name in ("FULLMAG_RUNTIME_CONTROL_ROOT", "FULLMAG_STATE_ROOT"):
        root = _validated_absolute_env_path(env_name)
        if root is not None and root not in configured_roots:
            configured_roots.append(root)
    if configured_roots:
        return [root / "runtime-service/process-tree.json" for root in configured_roots]
    return list(DEFAULT_BACKEND_RECEIPT_PATHS)


def _read_backend_receipt_api_instance_id(path: Path) -> str | None:
    """Read and validate api_instance_id from a private process-tree.json receipt."""

    try:
        link_meta = path.lstat()
    except FileNotFoundError:
        return None
    except OSError as error:
        raise StartupScriptError(f"cannot inspect backend process-tree receipt: {error}") from error
    if stat.S_ISLNK(link_meta.st_mode):
        raise StartupScriptError("backend process-tree receipt must not be a symlink")

    verified_path = _no_reparse_path(path, "backend process-tree receipt")
    flags = os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_NONBLOCK", 0)
    descriptor: int | None = None
    try:
        descriptor = os.open(verified_path, flags)
        metadata = os.fstat(descriptor)
        if not stat.S_ISREG(metadata.st_mode) or metadata.st_size > MAX_BACKEND_RECEIPT_BYTES:
            raise StartupScriptError(
                "backend process-tree receipt must be a bounded regular file"
            )
        if hasattr(os, "geteuid") and metadata.st_uid != os.geteuid():
            raise StartupScriptError(
                "backend process-tree receipt must be owned by the current UID"
            )
        data = bytearray()
        while len(data) <= MAX_BACKEND_RECEIPT_BYTES:
            chunk = os.read(
                descriptor, min(64 * 1024, MAX_BACKEND_RECEIPT_BYTES + 1 - len(data))
            )
            if not chunk:
                break
            data.extend(chunk)
        if len(data) > MAX_BACKEND_RECEIPT_BYTES:
            raise StartupScriptError(
                "backend process-tree receipt exceeds its size bound"
            )
    except StartupScriptError:
        raise
    except OSError as error:
        raise StartupScriptError(
            f"cannot read backend process-tree receipt: {error}"
        ) from error
    finally:
        if descriptor is not None:
            os.close(descriptor)

    try:
        receipt = json.loads(
            bytes(data).decode("utf-8"), object_pairs_hook=_reject_duplicate_keys
        )
    except (UnicodeDecodeError, json.JSONDecodeError) as error:
        raise StartupScriptError(
            f"backend process-tree receipt is not valid JSON: {error}"
        ) from error
    if not isinstance(receipt, dict):
        raise StartupScriptError("backend process-tree receipt must contain a JSON object")
    if receipt.get("schema") != BACKEND_RECEIPT_SCHEMA:
        raise StartupScriptError("backend process-tree receipt has an unsupported schema")
    raw_instance = receipt.get("api_instance_id")
    if raw_instance is None:
        return None
    return _canonical_nonzero_uuid(
        raw_instance, "backend process-tree receipt api_instance_id"
    )


def _expected_api_instance_id() -> str | None:
    raw_env = os.environ.get("FULLMAG_API_INSTANCE_ID")
    env_instance = (
        _canonical_nonzero_uuid(raw_env, "FULLMAG_API_INSTANCE_ID")
        if raw_env is not None and raw_env.strip()
        else None
    )
    receipt_instance: str | None = None
    for candidate in _backend_receipt_candidate_paths():
        observed = _read_backend_receipt_api_instance_id(candidate)
        if observed is None:
            continue
        if receipt_instance is not None and receipt_instance != observed:
            raise StartupScriptError(
                "backend process-tree receipts disagree on api_instance_id"
            )
        receipt_instance = observed
    if (
        env_instance is not None
        and receipt_instance is not None
        and env_instance != receipt_instance
    ):
        raise StartupScriptError(
            "FULLMAG_API_INSTANCE_ID differs from backend process-tree receipt api_instance_id"
        )
    return env_instance or receipt_instance


class _VerifiedFollowupReadError(Exception):
    """Transport error while reading the body of a received HTTP status."""

    def __init__(self, status: int, cause: BaseException):
        self.status = status
        self.cause = cause
        super().__init__(str(cause))


class _BytesResponse:
    """Minimal read/status adapter over already-read bounded response bytes."""

    def __init__(self, status: int, body: bytes):
        self.status = status
        self._body = body
        self._offset = 0

    def read(self, maximum: int = -1) -> bytes:
        if maximum < 0:
            chunk = self._body[self._offset:]
            self._offset = len(self._body)
            return chunk
        chunk = self._body[self._offset:self._offset + maximum]
        self._offset += len(chunk)
        return chunk


def _response_header_case_insensitive(response: Any, name: str) -> str | None:
    headers = getattr(response, "headers", None)
    if headers is None and hasattr(response, "getheaders"):
        headers = dict(response.getheaders())
    if headers is None:
        return None
    target = name.lower()
    if hasattr(headers, "items"):
        for key, value in headers.items():
            if str(key).lower() == target and isinstance(value, str):
                trimmed = value.strip()
                if trimmed:
                    return trimmed
        return None
    getter = getattr(headers, "get", None)
    if callable(getter):
        value = getter(name)
        if isinstance(value, str) and value.strip():
            return value.strip()
    return None


def _optional_single_response_header(
    response: Any, name: str, label: str
) -> str | None:
    getter = getattr(response, "getheaders", None)
    if callable(getter):
        raw_headers = getter()
    else:
        headers = getattr(response, "headers", None)
        raw_headers = headers.items() if hasattr(headers, "items") else []
    target = name.lower()
    values = [
        str(value).strip()
        for key, value in raw_headers
        if str(key).lower() == target
    ]
    if not values:
        return None
    if len(values) != 1 or not values[0]:
        raise StartupScriptError(f"{label} header {name} is ambiguous or empty")
    return values[0]


def _verified_local_api_request(
    pinned_base: str,
    method: str,
    path: str,
    label: str,
    *,
    timeout: float,
    headers: Mapping[str, str] | None = None,
    body: bytes | None = None,
    api_auth_token: str | None = None,
) -> tuple[int, dict[str, str], bytes, str]:
    """Verify fullmag-api identity via unauthenticated GET /healthz and send
    the follow-up request on THAT EXACT SAME live TCP socket without redirects."""

    parsed = urllib.parse.urlsplit(pinned_base)
    if parsed.scheme != "http" or not parsed.hostname or parsed.port is None:
        raise StartupScriptError(f"{label} API base is invalid")
    host, port = parsed.hostname, parsed.port
    expected_instance = _expected_api_instance_id()
    if api_auth_token is not None and expected_instance is None:
        raise StartupScriptError(
            f"{label} FULLMAG_API_AUTH_TOKEN requires a trusted api_instance_id "
            "from backend process-tree receipt or FULLMAG_API_INSTANCE_ID"
        )

    conn = http.client.HTTPConnection(host, port, timeout=min(timeout, 5.0))
    try:
        try:
            conn.request(
                "GET",
                "/healthz",
                headers={
                    "Host": f"{host}:{port}",
                    "Accept": "application/json",
                    "Connection": "keep-alive",
                },
            )
            health_resp = conn.getresponse()
            health_body = health_resp.read(MAX_RESPONSE_BYTES + 1)
        except (OSError, http.client.HTTPException, TimeoutError) as error:
            raise StartupScriptError(
                f"{label} /healthz identity probe failed: {error}"
            ) from error

        if 300 <= health_resp.status < 400:
            raise StartupScriptError(f"{label} /healthz redirect is not allowed")
        if health_resp.status != 200:
            raise StartupScriptError(
                f"{label} /healthz identity probe returned HTTP {health_resp.status}"
            )
        if len(health_body) > MAX_RESPONSE_BYTES:
            raise StartupScriptError(f"{label} /healthz response exceeds its size bound")
        try:
            health_doc = json.loads(
                health_body.decode("utf-8"), object_pairs_hook=_reject_duplicate_keys
            )
        except (UnicodeDecodeError, json.JSONDecodeError) as error:
            raise StartupScriptError(f"{label} /healthz response is not valid JSON") from error
        if (
            not isinstance(health_doc, dict)
            or health_doc.get("status") != "ok"
            or health_doc.get("service") != "fullmag-api"
        ):
            raise StartupScriptError(
                f"{label} /healthz did not confirm fullmag-api identity"
            )
        contract_version = _optional_single_response_header(
            health_resp, "x-api-contract-version", f"{label} /healthz"
        )
        if contract_version is not None and contract_version != "1.0.0":
            raise StartupScriptError(
                f"{label} /healthz returned unsupported API contract version"
            )
        instance_id = _optional_single_response_header(
            health_resp, "x-fullmag-api-instance", f"{label} /healthz"
        )
        if not instance_id or "\r" in instance_id or "\n" in instance_id:
            raise StartupScriptError(
                f"{label} /healthz did not provide a valid x-fullmag-api-instance header"
            )
        if expected_instance is not None and instance_id != expected_instance:
            raise StartupScriptError(
                f"{label} /healthz x-fullmag-api-instance differs from expected API instance"
            )
        if health_resp.will_close or conn.sock is None:
            raise StartupScriptError(
                f"{label} /healthz closed keep-alive connection before follow-up request"
            )
        orig_sock = conn.sock

        # Update timeout on the verified live socket without reconnecting.
        orig_sock.settimeout(timeout)
        req_headers: dict[str, str] = {
            "Host": f"{host}:{port}",
            "Accept": "application/json",
            "Connection": "close",
            "x-fullmag-api-instance": instance_id,
        }
        if headers:
            req_headers.update(headers)
        if api_auth_token:
            req_headers["Authorization"] = f"Bearer {api_auth_token}"
        if body is not None:
            req_headers["Content-Length"] = str(len(body))

        if conn.sock is not orig_sock:
            raise StartupScriptError(
                f"{label} persistent socket changed before sending follow-up request"
            )
        conn.request(method, path, body=body, headers=req_headers)
        if conn.sock is not orig_sock:
            raise StartupScriptError(
                f"{label} persistent socket reconnected during follow-up request"
            )
        resp = conn.getresponse()
        resp_headers = {str(k).lower(): str(v).strip() for k, v in resp.getheaders()}
        if 300 <= resp.status < 400:
            raise StartupScriptError(f"{label} API redirect is not allowed")
        resp_instance = resp_headers.get("x-fullmag-api-instance")
        if resp_instance and resp_instance != instance_id:
            raise StartupScriptError(
                f"{label} response x-fullmag-api-instance changed from verified /healthz identity"
            )
        try:
            resp_body = resp.read(MAX_RESPONSE_BYTES + 1)
        except (OSError, http.client.HTTPException, TimeoutError) as read_error:
            raise _VerifiedFollowupReadError(resp.status, read_error) from read_error
        return resp.status, resp_headers, resp_body, instance_id
    finally:
        conn.close()


def _assert_no_active_session(
    api_base: str, *, timeout: float = 5.0
) -> dict[str, Any]:
    """Require a definitive empty workspace before creating a new marker."""

    pinned_base = _pinned_local_api_base(api_base, "startup health")
    api_auth_token = _api_auth_token()
    if api_auth_token or _expected_api_instance_id() is not None:
        try:
            status, _, body, _ = _verified_local_api_request(
                pinned_base,
                "GET",
                "/v2/platform/health",
                "startup health",
                timeout=timeout,
                api_auth_token=api_auth_token,
            )
        except StartupScriptError:
            raise
        except (_VerifiedFollowupReadError, OSError, http.client.HTTPException, TimeoutError) as error:
            raise StartupScriptError(
                f"cannot confirm an empty workspace before startup activation: {error}"
            ) from error
        if status != 200:
            raise StartupScriptError(f"startup health returned HTTP {status}")
    else:
        request = urllib.request.Request(
            pinned_base + "/v2/platform/health",
            headers={"Accept": "application/json"},
            method="GET",
        )
        try:
            opener = urllib.request.build_opener(urllib.request.ProxyHandler({}), _NoRedirect())
            with opener.open(request, timeout=timeout) as result:
                if result.status != 200:
                    raise StartupScriptError(
                        f"startup health returned HTTP {result.status}"
                    )
                body = result.read(MAX_RESPONSE_BYTES + 1)
        except StartupScriptError:
            raise
        except (OSError, urllib.error.HTTPError, urllib.error.URLError, TimeoutError) as error:
            raise StartupScriptError(
                f"cannot confirm an empty workspace before startup activation: {error}"
            ) from error
    if len(body) > MAX_RESPONSE_BYTES:
        raise StartupScriptError("startup health response exceeds its size bound")
    try:
        document = json.loads(body.decode("utf-8"), object_pairs_hook=_reject_duplicate_keys)
    except (UnicodeDecodeError, json.JSONDecodeError) as error:
        raise StartupScriptError("startup health response is not valid JSON") from error
    if (not isinstance(document, dict)
            or document.get("status") != "ok"
            or type(document.get("active_session")) is not bool):
        raise StartupScriptError("startup health response is incomplete")
    if document["active_session"] is not False:
        raise StartupScriptError(
            "backend has an active or unknown session; startup activation refused"
        )
    return document


def _retirement_api_base(api_base: str) -> str:
    parsed = urllib.parse.urlsplit(api_base)
    try:
        port = parsed.port
    except ValueError as error:
        raise StartupScriptError("workspace retirement API port is invalid") from error
    if (parsed.scheme != "http" or parsed.hostname not in {"127.0.0.1", "localhost"}
            or port != 8081 or parsed.username is not None or parsed.password is not None
            or parsed.path not in {"", "/"} or parsed.query or parsed.fragment):
        raise StartupScriptError("workspace retirement requires the fixed local backend API")
    return "http://" + parsed.hostname + ":8081"


def _retirement_operator_token() -> str:
    """Read the image-private DEV capability; never accept host credentials."""
    if "FULLMAG_LOCAL_COMPUTE_OPERATOR_TOKEN" in os.environ:
        raise StartupScriptError("workspace retirement does not accept ambient credentials")
    try:
        from entrypoint import read_operator_capability
        token = read_operator_capability()
    except (ImportError, OSError, RuntimeError) as error:
        raise StartupScriptError("private backend operator capability is unavailable") from error
    if (not isinstance(token, str) or len(token) != 32
            or any(character not in "0123456789abcdef" for character in token)):
        raise StartupScriptError("private backend operator capability is unavailable")
    return token


def _retirement_json_body(response: Any, label: str) -> dict[str, Any]:
    body = response.read(MAX_RESPONSE_BYTES + 1)
    if len(body) > MAX_RESPONSE_BYTES:
        raise StartupScriptError(f"{label} response exceeds its size bound")
    try:
        value = json.loads(body.decode("utf-8"), object_pairs_hook=_reject_duplicate_keys)
    except (UnicodeDecodeError, json.JSONDecodeError) as error:
        raise StartupScriptError(f"{label} response is not valid JSON") from error
    if not isinstance(value, dict):
        raise StartupScriptError(f"{label} response is not an object")
    return value


def _retirement_scope(value: Any) -> str:
    if (not isinstance(value, str) or len(value) > 256 or ":" not in value
            or any(character.isspace() or ord(character) < 32 for character in value)):
        raise StartupScriptError("workspace retirement scope is invalid")
    incarnation, epoch = value.rsplit(":", 1)
    if not incarnation or not epoch.isascii() or not epoch.isdecimal() or str(int(epoch)) != epoch:
        raise StartupScriptError("workspace retirement scope is invalid")
    return value


def _retirement_context(api_base: str, token: str, *, timeout: float) -> dict[str, Any]:
    """Observe the API-owned scope before any mutating request is sent."""
    pinned_base = _retirement_api_base(api_base)
    api_auth_token = _api_auth_token()
    if api_auth_token or _expected_api_instance_id() is not None:
        req_headers = {"Accept": "application/json"}
        if api_auth_token:
            req_headers["x-fullmag-operator-token"] = token
        else:
            req_headers["Authorization"] = "Bearer " + token
        try:
            status, _, body, _ = _verified_local_api_request(
                pinned_base,
                "GET",
                RETIREMENT_ENDPOINT,
                "workspace retirement context",
                timeout=timeout,
                headers=req_headers,
                api_auth_token=api_auth_token,
            )
        except StartupScriptError:
            raise
        except (_VerifiedFollowupReadError, OSError, http.client.HTTPException, TimeoutError) as error:
            raise StartupScriptError(
                "workspace retirement context is unavailable; no retirement was sent"
            ) from error
        if status != 200:
            raise StartupScriptError(f"workspace retirement context returned HTTP {status}")
        value = _retirement_json_body(
            _BytesResponse(status, body), "workspace retirement context"
        )
    else:
        request = urllib.request.Request(
            pinned_base + RETIREMENT_ENDPOINT,
            headers={"Accept": "application/json", "Authorization": "Bearer " + token},
            method="GET",
        )
        try:
            opener = urllib.request.build_opener(urllib.request.ProxyHandler({}), _NoRedirect())
            with opener.open(request, timeout=timeout) as response:
                if response.status != 200:
                    raise StartupScriptError(f"workspace retirement context returned HTTP {response.status}")
                value = _retirement_json_body(response, "workspace retirement context")
        except urllib.error.HTTPError as error:
            raise StartupScriptError(f"workspace retirement context returned HTTP {error.code}") from error
        except (OSError, urllib.error.URLError, TimeoutError) as error:
            raise StartupScriptError("workspace retirement context is unavailable; no retirement was sent") from error
    if value.get("schema") != "fullmag.live-workspace-retirement-context.v1":
        raise StartupScriptError("workspace retirement context schema differs")
    scope = _retirement_scope(value.get("request_scope_epoch"))
    if value.get("api_instance_id") != scope.rsplit(":", 1)[0]:
        raise StartupScriptError("workspace retirement context incarnation differs")
    session_id, run_id = value.get("session_id"), value.get("run_id")
    if (session_id is None) != (run_id is None):
        raise StartupScriptError("workspace retirement context identity is incomplete")
    if session_id is not None:
        _validate_request_id(session_id)
        _validate_request_id(run_id)
    return value


def _validate_observation_retirement(value: Mapping[str, Any]) -> None:
    """Validate detached history without granting native completion semantics."""
    evidence = value.get("imported_observation")
    fields = {"import_id", "session_id", "run_id", "snapshot_sha256", "closure_sha256",
              "historical_terminal_outcome", "historical_catalog_revision"}
    if not isinstance(evidence, dict) or set(evidence) != fields:
        raise StartupScriptError("imported observation retirement evidence is invalid")
    _validate_request_id(evidence["import_id"])
    if (evidence["session_id"] != value.get("session_id")
            or evidence["run_id"] != value.get("run_id")
            or value.get("terminal_outcome") != "observation_closed"
            or not isinstance(evidence["historical_terminal_outcome"], str)
            or evidence["historical_terminal_outcome"] not in {"completed", "failed", "cancelled", "interrupted"}
            or type(evidence["historical_catalog_revision"]) is not int
            or evidence["historical_catalog_revision"] <= 0):
        raise StartupScriptError("imported observation retirement binding differs")
    snapshot, closure = evidence["snapshot_sha256"], evidence["closure_sha256"]
    if (not isinstance(snapshot, str) or not SHA256_RE.fullmatch(snapshot)
            or not isinstance(closure, str) or not closure.startswith("sha256:")
            or not SHA256_RE.fullmatch(closure[7:])):
        raise StartupScriptError("imported observation retirement digest is invalid")
    digest = hashlib.sha256(json.dumps(evidence, sort_keys=True, separators=(",", ":"),
                                      ensure_ascii=False).encode("utf-8")).hexdigest()
    if value.get("terminal_evidence_sha256") != digest:
        raise StartupScriptError("imported observation retirement evidence digest differs")


def _validate_retirement_response(
    response: Mapping[str, Any],
    *,
    operation_id: str,
    session_id: str,
    run_id: str,
    request_scope_epoch: str,
    api_request_scope_epoch: str,
) -> dict[str, Any]:
    observation = response.get("schema") == "fullmag.live-workspace-retirement-response.v2"
    if not observation and response.get("schema") != RETIREMENT_RESPONSE_SCHEMA:
        raise StartupScriptError("workspace retirement response schema mismatch")
    if observation:
        _validate_observation_retirement(response)
    elif response.get("imported_observation") is not None:
        raise StartupScriptError("native retirement response contains observation evidence")
    if response.get("state") not in {"retired", "replayed"}:
        raise StartupScriptError("workspace retirement response state is invalid")
    for field, expected in (
        ("operation_id", operation_id),
        ("session_id", session_id),
        ("run_id", run_id),
        ("request_scope_epoch", request_scope_epoch),
        ("api_request_scope_epoch", api_request_scope_epoch),
    ):
        if response.get(field) != expected:
            raise StartupScriptError(f"workspace retirement response {field} fence differs")
    for field in ("session_epoch", "scene_revision", "state_version"):
        if type(response.get(field)) is not int or response[field] < 0:
            raise StartupScriptError(f"workspace retirement response {field} is invalid")
    # `startup_failed` retires a workspace whose script never admitted a RunIntent.
    if not observation and response.get("terminal_outcome") not in {"completed", "failed", "cancelled", "startup_failed"}:
        raise StartupScriptError("workspace retirement response outcome is invalid")
    if response.get("ui_state_scope") != "backend_typed_workspace":
        raise StartupScriptError("workspace retirement response UI scope is invalid")
    if type(response.get("script_available")) is not bool:
        raise StartupScriptError("workspace retirement response script flag is invalid")
    archive_path = response.get("archive_manifest_path")
    if (
        not isinstance(archive_path, str)
        or not archive_path
        or archive_path.startswith("/")
        or "\\" in archive_path
        or any(part in {"", ".", ".."} for part in archive_path.split("/"))
    ):
        raise StartupScriptError("workspace retirement archive path is invalid")
    if archive_path != f"retirements/{operation_id}/project/retirement-manifest.json":
        raise StartupScriptError("workspace retirement archive belongs to another operation")
    for field in ("archive_sha256", "terminal_evidence_sha256"):
        value = response.get(field)
        if not isinstance(value, str) or not SHA256_RE.fullmatch(value):
            raise StartupScriptError(f"workspace retirement response {field} is invalid")
    return dict(response)


def _retirement_preflight_rejection(response: Any) -> str | None:
    return _retirement_rejection(response)[0]


def _retirement_rejection(response: Any) -> tuple[str | None, str]:
    """Return the no-mutation code, if any, and a bounded detail of the body.

    The detail names the API's code and message so a quarantined activation
    records why retirement was rejected instead of only its HTTP status.
    """
    try:
        value = _retirement_json_body(response, "workspace retirement rejection")
    except (StartupScriptError, OSError, ValueError):
        return None, ""
    code = value.get("code")
    message = value.get("message")
    detail = ": ".join(str(part)[:1024] for part in (code, message)
                       if isinstance(part, str) and part)
    status = getattr(response, "status", getattr(response, "code", None))
    expected_status = 400 if code == "live_retirement_invalid_request" else 409
    no_mutation = code if (isinstance(code, str) and code in RETIREMENT_NO_MUTATION_CODES
                           and status == expected_status) else None
    return no_mutation, detail


def _retirement_archive_receipt(
    operation_id: str,
    *,
    session_id: str,
    run_id: str,
    api_request_scope_epoch: str,
) -> dict[str, str] | None:
    """Return the managed predecessor pins when an archive is already durable.

    This is only an observation of the exact operation's immutable manifest.
    The API remains the authority for replay and rechecks the manifest bytes;
    an absent manifest deliberately provides no predecessor capability.
    """

    runs_root_value = os.environ.get("FULLMAG_RUNS_ROOT", "/state/runs/docker-all")
    runs_root = Path(runs_root_value)
    if not runs_root.is_absolute() or ".." in runs_root.parts:
        raise StartupScriptError("retirement store root is invalid")
    manifest = (
        runs_root
        / "session-store"
        / "retirements"
        / operation_id
        / "project"
        / "retirement-manifest.json"
    )
    try:
        os.lstat(manifest)
    except FileNotFoundError:
        return None
    except OSError as error:
        raise StartupScriptError("retirement archive cannot be inspected") from error
    raw = _bounded_regular(
        manifest,
        MAX_RETIREMENT_MANIFEST_BYTES,
        "retirement archive manifest",
    )
    try:
        proof = json.loads(raw.decode("utf-8"), object_pairs_hook=_reject_duplicate_keys)
    except (UnicodeDecodeError, json.JSONDecodeError) as error:
        raise StartupScriptError("retirement archive manifest is not valid JSON") from error
    if (
        not isinstance(proof, dict)
        or proof.get("schema") not in {"fullmag.live-workspace-retirement-proof.v2",
                                       "fullmag.live-workspace-retirement-proof.v3"}
        or proof.get("state") != "retired"
        or proof.get("operation_id") != operation_id
        or proof.get("session_id") != session_id
        or proof.get("run_id") != run_id
    ):
        raise StartupScriptError("retirement archive manifest identity differs")
    if proof["schema"] == "fullmag.live-workspace-retirement-proof.v3":
        _validate_observation_retirement(proof)
        if (proof.get("host_released_reservations") != []
                or proof.get("accepted_proof_sha256") is not None
                or proof.get("terminal_catalog_revision") != proof["imported_observation"]["historical_catalog_revision"]):
            raise StartupScriptError("imported retirement archive claims native execution authority")
    elif proof.get("imported_observation") is not None:
        raise StartupScriptError("native retirement archive contains observation evidence")
    proof_scope = proof.get("request_scope_epoch")
    if not isinstance(proof_scope, str) or not proof_scope.strip() or ":" not in proof_scope:
        raise StartupScriptError("retirement archive manifest scope is invalid")
    if not isinstance(api_request_scope_epoch, str) or not api_request_scope_epoch.strip():
        raise StartupScriptError("retirement API scope is missing")
    digest = hashlib.sha256(raw).hexdigest()
    return {
        "operation_id": operation_id,
        "archive_sha256": digest,
        "request_scope_epoch": proof_scope,
        "session_id": session_id,
        "run_id": run_id,
        "api_request_scope_epoch": api_request_scope_epoch,
    }


def _retirement_archive_receipt_or_none(
    operation_id: str,
    *,
    session_id: str,
    run_id: str,
    api_request_scope_epoch: str,
) -> dict[str, str] | None:
    """Keep an uncertain operation leased when archive inspection fails."""

    try:
        return _retirement_archive_receipt(
            operation_id,
            session_id=session_id,
            run_id=run_id,
            api_request_scope_epoch=api_request_scope_epoch,
        )
    except StartupScriptError:
        return None


RETIREMENT_RECEIPT_SCHEMA = "fullmag.docker-workspace-retirement-receipt.v1"
MAX_RETIREMENT_RECEIPT_BYTES = 64 * 1024


def _retirement_receipt_path(operation_id: str) -> Path:
    operation_id = _validate_request_id(operation_id)
    return STARTUP_RECEIPT_ROOT / ("workspace-retirement-" + operation_id) / "retirement.json"


def _read_retirement_receipt_bytes(operation_id: str, operation_inputs_sha256: str) -> tuple[dict[str, Any], bytes] | None:
    if not isinstance(operation_inputs_sha256, str) or not SHA256_RE.fullmatch(operation_inputs_sha256):
        raise StartupScriptError("retirement operation input digest is invalid")
    path = _retirement_receipt_path(operation_id)
    if not os.path.lexists(path):
        return None
    raw = _bounded_regular(path, MAX_RETIREMENT_RECEIPT_BYTES, "retirement receipt")
    try:
        value = json.loads(raw.decode("utf-8"), object_pairs_hook=_reject_duplicate_keys)
    except (UnicodeDecodeError, json.JSONDecodeError) as error:
        raise StartupScriptError("retirement receipt is not valid JSON") from error
    if (not isinstance(value, dict) or value.get("schema") != RETIREMENT_RECEIPT_SCHEMA
            or value.get("operation_id") != operation_id
            or value.get("operation_inputs_sha256") != operation_inputs_sha256
            or value.get("state") not in {"started", "retired", "rejected"}):
        raise StartupScriptError("retirement receipt identity or state differs")
    _validate_request_id(value.get("session_id"))
    _validate_request_id(value.get("run_id"))
    _retirement_scope(value.get("request_scope_epoch"))
    return value, raw


def read_retirement_receipt(operation_id: str, operation_inputs_sha256: str) -> dict[str, Any] | None:
    record = _read_retirement_receipt_bytes(operation_id, operation_inputs_sha256)
    return record[0] if record is not None else None


def retirement_receipt_evidence(operation_id: str, operation_inputs_sha256: str) -> dict[str, Any] | None:
    """Project only bounded identity pins from the exact image-owned record."""
    record = _read_retirement_receipt_bytes(operation_id, operation_inputs_sha256)
    if record is None:
        return None
    value, raw = record
    marker_sha256 = hashlib.sha256(raw).hexdigest()
    if value["state"] == "retired":
        response = value.get("response")
        if not isinstance(response, dict):
            raise StartupScriptError("retired image receipt has no response")
        result = _validate_retirement_response(
            response, operation_id=operation_id, session_id=value["session_id"], run_id=value["run_id"],
            request_scope_epoch=_retirement_scope(response.get("request_scope_epoch")),
            api_request_scope_epoch=_retirement_scope(response.get("api_request_scope_epoch")),
        )
        return dict(result, marker_sha256=marker_sha256)
    return {
        "state": "pending" if value["state"] == "started" else "rejected",
        "operation_id": operation_id, "session_id": value["session_id"], "run_id": value["run_id"],
        "request_scope_epoch": value["request_scope_epoch"],
        "api_request_scope_epoch": value["request_scope_epoch"],
        "marker_sha256": marker_sha256,
    }


def retire_current_workspace(
    operation_id: str,
    *,
    operation_inputs_sha256: str,
    api_base: str = "http://127.0.0.1:8081",
    timeout: float = RETIREMENT_TIMEOUT_SECONDS,
    predecessor: Mapping[str, Any] | None = None,
    retained_identity: Mapping[str, Any] | None = None,
    require_existing_intent: bool = False,
) -> dict[str, Any] | None:
    """Retire one exact workspace with a durable intent before the POST.

    Retrying this operation never sends a startup/Solve command. A durable
    archive supplies its own predecessor; an interrupted pre-publication
    operation may continue only while the API still owns its exact session/run.
    """
    operation_id = _validate_request_id(operation_id)
    if not 0 < timeout <= RETIREMENT_TIMEOUT_SECONDS:
        raise StartupScriptError("workspace retirement timeout is outside its bound")
    _retirement_api_base(api_base)
    existing = read_retirement_receipt(operation_id, operation_inputs_sha256)
    if require_existing_intent and existing is None:
        # Absence alone does not prove that an earlier Docker exec has ended.
        # Never bind a retained, unobserved operation to a new current model.
        raise RetirementOutcomeUnknown(operation_id, "retirement", "retained retirement has no image-owned intent yet")
    fresh_intent = False
    try:
        token = _retirement_operator_token()
        context = _retirement_context(api_base, token, timeout=timeout)
    except StartupScriptError as error:
        if existing is None and retained_identity is None and predecessor is None:
            raise RetirementRefused(operation_id, "preflight_failed") from error
        raise
    if existing is None:
        if retained_identity is not None or predecessor is not None:
            raise StartupScriptError("retained retirement has no image-owned intent")
        if context["session_id"] is None:
            return None
        started = {
            "schema": RETIREMENT_RECEIPT_SCHEMA, "state": "started",
            "operation_id": operation_id, "operation_inputs_sha256": operation_inputs_sha256,
            "session_id": context["session_id"], "run_id": context["run_id"],
            "request_scope_epoch": context["request_scope_epoch"],
        }
        path = _retirement_receipt_path(operation_id)
        _ensure_activation_receipt_parent(path)
        try:
            _exclusive_retirement_intent(path, started)
        except _StartupActivationReceiptExists:
            existing = read_retirement_receipt(operation_id, operation_inputs_sha256)
            if existing is None:
                raise StartupScriptError("retirement intent disappeared after exclusive creation")
        else:
            existing = started
            fresh_intent = True
    if existing["state"] == "rejected":
        code = existing.get("refusal_code")
        if code not in RETIREMENT_NO_MUTATION_CODES:
            raise StartupScriptError("retirement rejection has no canonical refusal code")
        raise RetirementRefused(operation_id, code)
    session_id, run_id = existing["session_id"], existing["run_id"]
    if retained_identity is not None and dict(retained_identity) != {"session_id": session_id, "run_id": run_id}:
        raise StartupScriptError("retained retirement identity differs from its image-owned intent")
    if context["session_id"] is not None and (context["session_id"], context["run_id"]) != (session_id, run_id):
        raise StartupScriptError("current workspace differs from the recorded retirement intent")
    archive = _retirement_archive_receipt(
        operation_id, session_id=session_id, run_id=run_id,
        api_request_scope_epoch=context["request_scope_epoch"],
    )
    if predecessor is not None:
        expected = {"proof_sha256": archive["archive_sha256"], "request_scope_epoch": archive["request_scope_epoch"]} if archive else None
        if dict(predecessor) != expected:
            raise StartupScriptError("retirement predecessor differs from the immutable archive")
    prior_response = existing.get("response")
    if existing["state"] == "retired":
        if (not isinstance(prior_response, dict) or archive is None
                or prior_response.get("archive_sha256") != archive["archive_sha256"]
                or prior_response.get("request_scope_epoch") != archive["request_scope_epoch"]):
            raise StartupScriptError("retired receipt has no matching immutable archive")
    if context["session_id"] is None and archive is None:
        raise RetirementOutcomeUnknown(operation_id, "retirement", "recorded workspace is absent without an archive")
    try:
        result = _retire_current_workspace_transport(
            operation_id, api_base=api_base, timeout=timeout,
            predecessor=({"proof_sha256": archive["archive_sha256"], "request_scope_epoch": archive["request_scope_epoch"]} if archive else None),
            retained_identity={"session_id": session_id, "run_id": run_id},
            observed_context=context, operator_token=token,
        )
    except RetirementOutcomeUnknown:
        raise
    except RetirementRefused as error:
        # Only the first POST of an intent can be closed by a no-mutation
        # response. A retry must preserve any earlier unknown POST outcome.
        if fresh_intent and archive is None:
            rejected = dict(existing, state="rejected", refusal_code=error.diagnostic["code"])
            try:
                _replace_json(_retirement_receipt_path(operation_id), rejected, label="retirement rejection", maximum=MAX_RETIREMENT_RECEIPT_BYTES)
            except StartupScriptError as publication_error:
                raise RetirementOutcomeUnknown(operation_id, "retirement", "retirement rejection receipt could not be published") from publication_error
            raise
        raise RetirementOutcomeUnknown(operation_id, "retirement", "retirement retry was refused but its earlier POST remains unresolved") from error
    if result is None:
        raise RetirementOutcomeUnknown(operation_id, "retirement", "recorded retirement returned no result")
    current = read_retirement_receipt(operation_id, operation_inputs_sha256)
    if current != existing:
        raise RetirementOutcomeUnknown(operation_id, "retirement", "retirement receipt changed before terminal publication", retirement=result)
    try:
        _replace_json(_retirement_receipt_path(operation_id), dict(existing, state="retired", response=result), label="retirement terminal receipt", maximum=MAX_RETIREMENT_RECEIPT_BYTES)
    except StartupScriptError as error:
        raise RetirementOutcomeUnknown(operation_id, "retirement", "retirement result is not durably recorded", retirement=result) from error
    return result


def _retire_current_workspace_transport(
    operation_id: str,
    *,
    api_base: str = "http://127.0.0.1:8081",
    timeout: float = RETIREMENT_TIMEOUT_SECONDS,
    predecessor: Mapping[str, Any] | None = None,
    retained_identity: Mapping[str, Any] | None = None,
    observed_context: Mapping[str, Any] | None = None,
    operator_token: str | None = None,
) -> dict[str, Any] | None:
    """Archive one terminal current workspace before the next script POST.

    An unpinned missing current workspace is a safe no-op. A retained
    operation instead supplies its exact session/run identity and replays the
    immutable archive against the current API incarnation. Any uncertain
    status or POST outcome is surfaced as a durable-operation failure so the
    activation route cannot silently continue with a second RunIntent.
    """
    operation_id = _validate_request_id(operation_id)
    if not 0 < timeout <= RETIREMENT_TIMEOUT_SECONDS:
        raise StartupScriptError("workspace retirement timeout is outside its bound")
    _retirement_api_base(api_base)
    if retained_identity is not None:
        if (
            set(retained_identity) != {"session_id", "run_id"}
            or any(
                not isinstance(retained_identity.get(field), str)
                or not retained_identity[field].strip()
                for field in ("session_id", "run_id")
            )
        ):
            raise StartupScriptError("managed retirement identity is incomplete")
    token = operator_token if operator_token is not None else _retirement_operator_token()
    context = dict(observed_context) if observed_context is not None else _retirement_context(api_base, token, timeout=timeout)
    request_scope_epoch = context["request_scope_epoch"]
    if context["session_id"] is None:
        if retained_identity is None:
            return None
        session_id, run_id = retained_identity["session_id"], retained_identity["run_id"]
    else:
        session_id, run_id = context["session_id"], context["run_id"]
    predecessor_scope = predecessor.get("request_scope_epoch") if predecessor is not None else None
    if retained_identity is not None and (
        session_id != retained_identity["session_id"]
        or run_id != retained_identity["run_id"]
    ):
        raise StartupScriptError("current workspace identity differs from retained retirement")
    body: dict[str, Any] = {
        "schema": RETIREMENT_REQUEST_SCHEMA,
        "operation_id": operation_id,
        "session_id": session_id,
        "run_id": run_id,
        "request_scope_epoch": request_scope_epoch,
    }
    if predecessor is not None:
        proof_sha256 = predecessor.get("proof_sha256")
        predecessor_scope = predecessor.get("request_scope_epoch")
        if (
            set(predecessor) != {"proof_sha256", "request_scope_epoch"}
            or
            not isinstance(proof_sha256, str) or not SHA256_RE.fullmatch(proof_sha256)
            or not isinstance(predecessor_scope, str) or not predecessor_scope.strip()
        ):
            raise StartupScriptError("workspace retirement predecessor is invalid")
        if predecessor_scope != request_scope_epoch:
            body["predecessor"] = {
                "proof_sha256": proof_sha256,
                "request_scope_epoch": predecessor_scope,
            }
    pinned_base = _retirement_api_base(api_base)
    payload_bytes = json.dumps(body, separators=(",", ":")).encode("utf-8")
    api_auth_token = _api_auth_token()
    if api_auth_token or _expected_api_instance_id() is not None:
        headers = {
            "Content-Type": "application/json",
            "Accept": "application/json",
        }
        if api_auth_token:
            headers["x-fullmag-operator-token"] = token
        else:
            headers["Authorization"] = "Bearer " + token
        try:
            status, _, resp_body, _ = _verified_local_api_request(
                pinned_base,
                "POST",
                RETIREMENT_ENDPOINT,
                "workspace retirement",
                timeout=timeout,
                headers=headers,
                body=payload_bytes,
                api_auth_token=api_auth_token,
            )
        except StartupScriptError:
            raise
        except (_VerifiedFollowupReadError, OSError, http.client.HTTPException, TimeoutError) as error:
            raise RetirementOutcomeUnknown(
                operation_id,
                "retirement",
                f"workspace retirement outcome is unknown: {error}",
                retirement=_retirement_archive_receipt_or_none(
                    operation_id,
                    session_id=session_id,
                    run_id=run_id,
                    api_request_scope_epoch=request_scope_epoch,
                ),
            ) from error
        wrapped = _BytesResponse(status, resp_body)
        if status < 200 or status >= 300:
            code, detail = _retirement_rejection(wrapped)
            if predecessor is None and code is not None:
                raise RetirementRefused(operation_id, code)
            if status == 409 or status >= 500:
                raise RetirementOutcomeUnknown(
                    operation_id,
                    "retirement",
                    f"workspace retirement returned HTTP {status}"
                    + (f" ({detail})" if detail else ""),
                    retirement=_retirement_archive_receipt_or_none(
                        operation_id,
                        session_id=session_id,
                        run_id=run_id,
                        api_request_scope_epoch=request_scope_epoch,
                    ),
                )
            raise StartupScriptError(f"workspace retirement returned HTTP {status}")
        try:
            document = _retirement_json_body(wrapped, "workspace retirement")
        except StartupScriptError as error:
            raise RetirementOutcomeUnknown(
                operation_id,
                "retirement",
                str(error),
                retirement=_retirement_archive_receipt_or_none(
                    operation_id,
                    session_id=session_id,
                    run_id=run_id,
                    api_request_scope_epoch=request_scope_epoch,
                ),
            ) from error
    else:
        request = urllib.request.Request(
            pinned_base + RETIREMENT_ENDPOINT,
            data=payload_bytes,
            headers={
                "Content-Type": "application/json",
                "Accept": "application/json",
                "Authorization": "Bearer " + token,
            },
            method="POST",
        )
        try:
            opener = urllib.request.build_opener(urllib.request.ProxyHandler({}), _NoRedirect())
            with opener.open(request, timeout=timeout) as response:
                if response.status < 200 or response.status >= 300:
                    code, detail = _retirement_rejection(response)
                    if predecessor is None and code is not None:
                        raise RetirementRefused(operation_id, code)
                    if response.status == 409 or response.status >= 500:
                        raise RetirementOutcomeUnknown(
                            operation_id,
                            "retirement",
                            f"workspace retirement returned HTTP {response.status}"
                            + (f" ({detail})" if detail else ""),
                            retirement=_retirement_archive_receipt_or_none(
                                operation_id,
                                session_id=session_id,
                                run_id=run_id,
                                api_request_scope_epoch=request_scope_epoch,
                            ),
                        )
                    raise StartupScriptError(
                        f"workspace retirement returned HTTP {response.status}"
                    )
                try:
                    document = _retirement_json_body(response, "workspace retirement")
                except StartupScriptError as error:
                    raise RetirementOutcomeUnknown(
                        operation_id,
                        "retirement",
                        str(error),
                        retirement=_retirement_archive_receipt_or_none(
                            operation_id,
                            session_id=session_id,
                            run_id=run_id,
                            api_request_scope_epoch=request_scope_epoch,
                        ),
                    ) from error
        except RetirementOutcomeUnknown:
            raise
        except urllib.error.HTTPError as error:
            code, detail = _retirement_rejection(error)
            if predecessor is None and code is not None:
                raise RetirementRefused(operation_id, code) from error
            if error.code == 409 or error.code >= 500:
                raise RetirementOutcomeUnknown(
                    operation_id,
                    "retirement",
                    f"workspace retirement returned HTTP {error.code}"
                    + (f" ({detail})" if detail else ""),
                    retirement=_retirement_archive_receipt_or_none(
                        operation_id,
                        session_id=session_id,
                        run_id=run_id,
                        api_request_scope_epoch=request_scope_epoch,
                    ),
                ) from error
            raise StartupScriptError(
                f"workspace retirement returned HTTP {error.code}"
            ) from error
        except (OSError, urllib.error.URLError, TimeoutError) as error:
            raise RetirementOutcomeUnknown(
                operation_id,
                "retirement",
                f"workspace retirement outcome is unknown: {error}",
                retirement=_retirement_archive_receipt_or_none(
                    operation_id,
                    session_id=session_id,
                    run_id=run_id,
                    api_request_scope_epoch=request_scope_epoch,
                ),
            ) from error
    try:
        result = _validate_retirement_response(
            document,
            operation_id=operation_id,
            session_id=session_id,
            run_id=run_id,
            request_scope_epoch=predecessor_scope or request_scope_epoch,
            api_request_scope_epoch=request_scope_epoch,
        )
        return result
    except StartupScriptError as error:
        raise RetirementOutcomeUnknown(
            operation_id,
            "retirement",
            str(error),
            retirement=_retirement_archive_receipt_or_none(
                operation_id,
                session_id=session_id,
                run_id=run_id,
                api_request_scope_epoch=request_scope_epoch,
            ),
        ) from error


def validate_activation_response(
    response: Mapping[str, Any], authorization: Mapping[str, Any]
) -> dict[str, Any]:
    if not isinstance(response, Mapping) or response.get("schema") != RESPONSE_SCHEMA:
        raise StartupScriptError("startup activation response schema mismatch")
    if response.get("authorization") != AUTHORIZATION_KIND:
        raise StartupScriptError("startup activation response authorization mismatch")
    if response.get("request_id") != authorization.get("request_id"):
        raise StartupScriptError("startup activation response request fence mismatch")
    if response.get("source_sha256") != authorization.get("source_sha256"):
        raise StartupScriptError("startup activation response source hash mismatch")
    if "solver_profile" in authorization:
        expected_profile_sha256 = solver_profile_sha256(authorization["solver_profile"])
        observed_profile_sha256 = response.get("solver_profile_sha256")
        if (not isinstance(observed_profile_sha256, str)
                or not SHA256_RE.fullmatch(observed_profile_sha256)
                or observed_profile_sha256 != expected_profile_sha256):
            raise StartupScriptError("startup activation response solver profile digest mismatch")
    if "cuda_trace" in authorization:
        expected_cuda_trace_sha256 = cuda_trace_sha256(authorization["cuda_trace"])
        observed_cuda_trace_sha256 = response.get("cuda_trace_sha256")
        if (not isinstance(observed_cuda_trace_sha256, str)
                or not SHA256_RE.fullmatch(observed_cuda_trace_sha256)
                or observed_cuda_trace_sha256 != expected_cuda_trace_sha256):
            raise StartupScriptError("startup activation response cuda trace digest mismatch")
    elif "cuda_trace_sha256" in response:
        raise StartupScriptError("startup activation response contains an unsolicited cuda trace digest")
    for field in ("session_id", "run_id"):
        value = response.get(field)
        if not isinstance(value, str) or not value.strip():
            raise StartupScriptError(f"startup activation response {field} is missing")
    step_ids = response.get("step_ids")
    if (not isinstance(step_ids, list) or not step_ids
            or any(not isinstance(step_id, str) or not step_id.strip() for step_id in step_ids)
            or len(set(step_ids)) != len(step_ids)):
        raise StartupScriptError("startup activation response step_ids are invalid")
    scene_revision = response.get("scene_revision")
    if (isinstance(scene_revision, bool) or not isinstance(scene_revision, int)
            or not 0 <= scene_revision <= 2**64 - 1):
        raise StartupScriptError("startup activation response scene_revision is invalid")
    status = response.get("status")
    if status not in {"accepted", "waiting_for_solve"}:
        raise StartupScriptError("startup activation did not reach a recognized terminal state")
    execution = response.get("execution")
    expected_execution = {
        "mode": "canonical_live_v2",
        "auto_study": True,
        "interactive": "script_metadata",
        "wait_for_solve": "script_metadata",
        "legacy_cli": False,
    }
    if not isinstance(execution, Mapping) or any(
        execution.get(key) != value for key, value in expected_execution.items()
    ):
        raise StartupScriptError("startup activation response does not attest canonical live execution")
    runtime_metadata = response.get("runtime_metadata")
    if (not isinstance(runtime_metadata, Mapping)
            or type(runtime_metadata.get("interactive")) is not bool
            or type(runtime_metadata.get("wait_for_solve")) is not bool):
        raise StartupScriptError("startup activation response runtime metadata is invalid")
    wait_for_solve = runtime_metadata["wait_for_solve"]
    if wait_for_solve and not runtime_metadata["interactive"]:
        raise StartupScriptError("startup activation response wait_for_solve requires interactive")
    if (wait_for_solve and status != "waiting_for_solve") or (
            not wait_for_solve and status != "accepted"):
        raise StartupScriptError("startup activation response status disagrees with wait_for_solve")
    return dict(response)


def _raise_for_activation_http_error(status: int, body: bytes, cause: BaseException | None = None) -> None:
    # Only a well-formed validation response is a known command rejection.
    # Authentication and malformed/client responses remain fatal; 409 and
    # server failures become outcome-unknown after the durable marker.
    if status in {400, 422} and len(body) <= MAX_RESPONSE_BYTES:
        try:
            rejection = json.loads(body.decode("utf-8"), object_pairs_hook=_reject_duplicate_keys)
        except (UnicodeDecodeError, ValueError):
            rejection = None
        if (isinstance(rejection, dict)
                and isinstance(rejection.get("code"), str)
                and rejection.get("code") in SCRIPT_REJECTION_CODES
                and isinstance(rejection.get("message"), str)
                and rejection["message"].strip()):
            err = StartupScriptRejected(status, rejection["code"], rejection["message"])
            if cause is not None:
                raise err from cause
            raise err
    detail = body[:4096].decode("utf-8", errors="replace")
    error_type = (
        _StartupActivationTransportUnknown
        if status == 409 or status >= 500
        else StartupScriptError
    )
    err = error_type(f"startup activation returned HTTP {status}: {detail}")
    if cause is not None:
        raise err from cause
    raise err


def activate(
    authorization: Mapping[str, Any],
    *,
    api_base: str = "http://127.0.0.1:8081",
    timeout: float = STARTUP_ACTIVATION_TIMEOUT_SECONDS,
) -> dict[str, Any]:
    """Activate through the one canonical current-session API endpoint."""

    if not 0 < timeout <= ACTIVATE_TIMEOUT_MAX_SECONDS:
        raise StartupScriptError(
            "startup activation timeout must be between 0 and "
            f"{ACTIVATE_TIMEOUT_MAX_SECONDS:g} seconds"
        )
    pinned_base = _pinned_local_api_base(api_base, "startup activation")
    payload_bytes = json.dumps(
        build_activation_request(authorization), separators=(",", ":")
    ).encode("utf-8")
    api_auth_token = _api_auth_token()
    if api_auth_token or _expected_api_instance_id() is not None:
        try:
            status, _, body, _ = _verified_local_api_request(
                pinned_base,
                "POST",
                STARTUP_ENDPOINT,
                "startup activation",
                timeout=timeout,
                headers={"Content-Type": "application/json", "Accept": "application/json"},
                body=payload_bytes,
                api_auth_token=api_auth_token,
            )
        except StartupScriptError:
            raise
        except _VerifiedFollowupReadError as read_error:
            error_type = (
                _StartupActivationTransportUnknown
                if read_error.status == 409 or read_error.status >= 500
                else StartupScriptError
            )
            raise error_type(
                f"startup activation HTTP {read_error.status} response read failed: {read_error.cause}"
            ) from read_error.cause
        except (OSError, http.client.HTTPException, TimeoutError) as error:
            raise _StartupActivationTransportUnknown(
                f"startup activation outcome is unknown: {error}"
            ) from error
        if status < 200 or status >= 300:
            _raise_for_activation_http_error(status, body)
    else:
        request = urllib.request.Request(
            pinned_base + STARTUP_ENDPOINT,
            data=payload_bytes,
            headers={"Content-Type": "application/json", "Accept": "application/json"},
            method="POST",
        )
        try:
            opener = urllib.request.build_opener(urllib.request.ProxyHandler({}), _NoRedirect())
            with opener.open(request, timeout=timeout) as result:
                if result.status < 200 or result.status >= 300:
                    error_type = (
                        _StartupActivationTransportUnknown
                        if result.status == 409 or result.status >= 500
                        else StartupScriptError
                    )
                    raise error_type(f"startup activation returned HTTP {result.status}")
                body = result.read(MAX_RESPONSE_BYTES + 1)
        except urllib.error.HTTPError as error:
            try:
                body = error.read(MAX_RESPONSE_BYTES + 1)
            except (OSError, urllib.error.URLError, TimeoutError) as read_error:
                error_type = (
                    _StartupActivationTransportUnknown
                    if error.code == 409 or error.code >= 500
                    else StartupScriptError
                )
                raise error_type(
                    f"startup activation HTTP {error.code} response read failed: {read_error}"
                ) from read_error
            _raise_for_activation_http_error(error.code, body, cause=error)
        except (OSError, urllib.error.URLError, TimeoutError) as error:
            raise _StartupActivationTransportUnknown(
                f"startup activation outcome is unknown: {error}"
            ) from error
    if len(body) > MAX_RESPONSE_BYTES:
        raise StartupScriptError("startup activation response exceeds its size bound")
    try:
        response = json.loads(body.decode("utf-8"), object_pairs_hook=_reject_duplicate_keys)
    except (UnicodeDecodeError, json.JSONDecodeError) as error:
        raise StartupScriptError("startup activation response is not valid JSON") from error
    return validate_activation_response(response, authorization)


def _activation_receipt_started(
    authorization: Mapping[str, Any], provenance_sha256: str
) -> dict[str, Any]:
    """Build the durable pre-POST marker from one host-attested request."""

    build_activation_request(authorization)
    source_sha256 = authorization.get("source_sha256")
    if not isinstance(source_sha256, str) or not SHA256_RE.fullmatch(source_sha256):
        raise StartupScriptError("startup activation authorization has an invalid source hash")
    if not isinstance(provenance_sha256, str) or not SHA256_RE.fullmatch(provenance_sha256):
        raise StartupScriptError("startup activation provenance hash is invalid")
    _validate_source_size(authorization, "startup activation authorization")
    return {
        "schema": ACTIVATION_RECEIPT_SCHEMA,
        "state": "started",
        "request_id": authorization["request_id"],
        "provenance_sha256": provenance_sha256,
        "source_sha256": source_sha256,
        "authorization": dict(authorization),
    }


def _validate_source_size(authorization: Mapping[str, Any], label: str) -> None:
    source_size_bytes = authorization.get("source_size_bytes")
    if (isinstance(source_size_bytes, bool) or not isinstance(source_size_bytes, int)
            or not 0 <= source_size_bytes <= MAX_SCRIPT_BYTES):
        raise StartupScriptError(f"{label} source size is invalid")


def _validate_activation_receipt(value: Mapping[str, Any]) -> dict[str, Any]:
    """Validate a bounded receipt before it can influence startup behavior."""

    if not isinstance(value, dict) or value.get("schema") != ACTIVATION_RECEIPT_SCHEMA:
        raise StartupScriptError("startup activation receipt schema mismatch")
    state = value.get("state")
    if state not in {"started", "activated", "rejected"}:
        raise StartupScriptError("startup activation receipt state is unknown")
    base_fields = {
        "schema", "state", "request_id", "provenance_sha256",
        "source_sha256", "authorization",
    }
    expected_fields = base_fields if state == "started" else base_fields | {"result"}
    if set(value) != expected_fields:
        raise StartupScriptError("startup activation receipt fields are invalid")
    request_id = value.get("request_id")
    if not isinstance(request_id, str) or not REQUEST_ID_RE.fullmatch(request_id):
        raise StartupScriptError("startup activation receipt request id is invalid")
    for field in ("provenance_sha256", "source_sha256"):
        candidate = value.get(field)
        if not isinstance(candidate, str) or not SHA256_RE.fullmatch(candidate):
            raise StartupScriptError(f"startup activation receipt {field} is invalid")
    authorization = value.get("authorization")
    if not isinstance(authorization, dict):
        raise StartupScriptError("startup activation receipt authorization is missing")
    build_activation_request(authorization)
    if authorization.get("request_id") != request_id:
        raise StartupScriptError("startup activation receipt request fence differs")
    if authorization.get("source_sha256") != value.get("source_sha256"):
        raise StartupScriptError("startup activation receipt source hash fence differs")
    _validate_source_size(authorization, "startup activation receipt")
    if state == "started":
        return dict(value)
    result = value.get("result")
    if not isinstance(result, dict) or result.get("state") != state:
        raise StartupScriptError("startup activation receipt terminal result is invalid")
    if state == "rejected":
        validate_rejection_receipt(result, authorization)
    else:
        if (result.get("schema") != RESPONSE_SCHEMA
                or result.get("request_id") != request_id
                or result.get("source_sha256") != value.get("source_sha256")
                or result.get("source_relative") != authorization.get("source_relative")):
            raise StartupScriptError("startup activation receipt terminal fence differs")
        response = result.get("response")
        if not isinstance(response, dict):
            raise StartupScriptError("startup activation receipt activation response is missing")
        validate_activation_response(response, authorization)
    return dict(value)


def _load_activation_receipt(path: Path) -> dict[str, Any] | None:
    """Read a receipt only through the bounded no-reparse reader."""

    if not os.path.lexists(path):
        return None
    raw = _bounded_regular(path, MAX_ACTIVATION_RECEIPT_BYTES, "startup activation receipt")
    try:
        value = json.loads(raw.decode("utf-8"), object_pairs_hook=_reject_duplicate_keys)
    except (UnicodeDecodeError, json.JSONDecodeError) as error:
        raise StartupScriptError("startup activation receipt is not valid JSON") from error
    return _validate_activation_receipt(value)


def _receipt_identity_matches(
    receipt: Mapping[str, Any], authorization: Mapping[str, Any], provenance_sha256: str
) -> bool:
    stored_authorization = receipt.get("authorization")
    if not isinstance(stored_authorization, Mapping):
        return False
    if receipt.get("provenance_sha256") != provenance_sha256:
        return False
    if receipt.get("request_id") != authorization.get("request_id"):
        return False
    if receipt.get("source_sha256") != authorization.get("source_sha256"):
        return False
    return dict(stored_authorization) == dict(authorization)


def _replay_or_reject_existing_receipt(
    receipt: Mapping[str, Any], authorization: Mapping[str, Any], provenance_sha256: str
) -> dict[str, Any]:
    if not _receipt_identity_matches(receipt, authorization, provenance_sha256):
        raise StartupScriptError("startup activation receipt belongs to a different request")
    if receipt.get("state") == "started":
        raise StartupActivationOutcomeUnknown(
            receipt,
            "startup activation outcome is unknown; durable started receipt prevents a retry",
        )
    result = receipt.get("result")
    if not isinstance(result, dict):
        raise StartupScriptError("startup activation receipt terminal result is missing")
    return dict(result)


def _publish_activation_terminal(
    path: Path,
    started: Mapping[str, Any],
    result: Mapping[str, Any],
) -> None:
    """Publish activated/rejected only if the pre-POST marker is still intact."""

    current = _load_activation_receipt(path)
    if current != dict(started):
        raise StartupScriptError("startup activation started receipt changed before terminal publication")
    terminal = dict(started)
    terminal["state"] = result.get("state")
    terminal["result"] = dict(result)
    _validate_activation_receipt(terminal)
    _replace_json(
        path,
        terminal,
        label="startup activation receipt",
        maximum=MAX_ACTIVATION_RECEIPT_BYTES,
    )


def run_from_environment() -> dict[str, Any] | None:
    """Run the optional startup activation after the API is ready."""

    configured_names = (
        "FULLMAG_STARTUP_ENABLED",
        "FULLMAG_STARTUP_SCRIPT",
        "FULLMAG_STARTUP_PROVENANCE",
        "FULLMAG_STARTUP_API",
        PROVENANCE_SHA256_ENV,
    )
    if not any(name in os.environ for name in configured_names):
        return None
    values = {
        "enabled": os.environ.get("FULLMAG_STARTUP_ENABLED"),
        "script": os.environ.get("FULLMAG_STARTUP_SCRIPT"),
        "provenance": os.environ.get("FULLMAG_STARTUP_PROVENANCE"),
        "api": os.environ.get("FULLMAG_STARTUP_API", "http://127.0.0.1:8081"),
        "provenance_sha256": os.environ.get(PROVENANCE_SHA256_ENV),
    }
    if (values["enabled"] != "1" or not values["script"] or not values["provenance"]
            or not isinstance(values["provenance_sha256"], str)
            or not SHA256_RE.fullmatch(values["provenance_sha256"])):
        raise StartupScriptError("startup activation environment is incomplete")
    supplied_wait = os.environ.get("FULLMAG_STARTUP_HTTP_WAIT_SECONDS")
    if supplied_wait is not None and (not re.fullmatch(r"[1-9][0-9]{0,4}", supplied_wait)
                                      or int(supplied_wait) > ACTIVATE_TIMEOUT_MAX_SECONDS):
        raise StartupScriptError("startup HTTP wait is outside the supported bound")
    authorization, provenance_sha256 = _load_provenance_with_digest(values["provenance"])
    if provenance_sha256 != values["provenance_sha256"]:
        raise StartupScriptError("mounted startup provenance differs from host-attested bytes")
    build_activation_request(authorization)
    _validate_source_size(authorization, "startup activation authorization")
    if authorization.get("container_script_path") != values["script"]:
        raise StartupScriptError("mounted startup script path differs from provenance")
    receipt_path = _ensure_activation_receipt_parent(ACTIVATION_RECEIPT_PATH) / ACTIVATION_RECEIPT_PATH.name
    existing = _load_activation_receipt(receipt_path)
    if existing is not None:
        return _replay_or_reject_existing_receipt(existing, authorization, provenance_sha256)
    script_data = _bounded_regular(Path(values["script"]), MAX_SCRIPT_BYTES, "mounted startup script")
    observed = hashlib.sha256(script_data).hexdigest()
    if observed != authorization.get("source_sha256"):
        raise StartupScriptError("mounted startup script differs from host-attested bytes")
    if len(script_data) != authorization.get("source_size_bytes"):
        raise StartupScriptError("mounted startup script size differs from host-attested bytes")
    _assert_no_active_session(values["api"])
    started = _activation_receipt_started(authorization, provenance_sha256)
    try:
        _exclusive_json(
            receipt_path,
            started,
            label="startup activation receipt",
            maximum=MAX_ACTIVATION_RECEIPT_BYTES,
        )
    except _StartupActivationReceiptExists:
        raced = _load_activation_receipt(receipt_path)
        if raced is None:
            raise StartupScriptError(
                "startup activation receipt disappeared after an exclusive-create race"
            )
        return _replay_or_reject_existing_receipt(raced, authorization, provenance_sha256)
    try:
        wait_options = {"timeout": int(supplied_wait)} if supplied_wait is not None else {}
        response = activate(authorization, api_base=values["api"], **wait_options)
    except _StartupActivationTransportUnknown as error:
        # Only the transport/server-outcome class is non-terminal here.  The
        # marker must still be byte-for-byte unchanged; malformed provenance,
        # response contracts, policy, and receipt publication remain fatal.
        current = _load_activation_receipt(receipt_path)
        if current != started or current.get("state") != "started":
            raise error
        raise StartupActivationOutcomeUnknown(started, str(error)) from error
    except StartupScriptRejected as error:
        result = {
            "schema": RESPONSE_SCHEMA,
            "state": "rejected",
            "request_id": authorization["request_id"],
            "source_sha256": authorization["source_sha256"],
            "source_relative": authorization["source_relative"],
            "rejection": {
                "http_status": error.http_status,
                "code": error.code,
                "message": error.message,
            },
        }
        _publish_activation_terminal(receipt_path, started, result)
        return result
    result = {
        "schema": RESPONSE_SCHEMA,
        "state": "activated",
        "request_id": authorization["request_id"],
        "source_sha256": authorization["source_sha256"],
        "source_relative": authorization["source_relative"],
        "response": response,
    }
    _publish_activation_terminal(receipt_path, started, result)
    return result


def validate_rejection_receipt(value: Mapping[str, Any], authorization: Mapping[str, Any]) -> dict[str, Any]:
    """Fence a known rejection to the same host-authorized script request."""
    build_activation_request(authorization)
    if (not isinstance(value, dict) or value.get("schema") != RESPONSE_SCHEMA
            or value.get("state") != "rejected"
            or any(value.get(key) != authorization.get(key)
                   for key in ("request_id", "source_sha256", "source_relative"))
            or "response" in value):
        raise StartupScriptError("startup rejection fence differs from the host authorization")
    rejection = value.get("rejection")
    if (not isinstance(rejection, dict)
            or type(rejection.get("http_status")) is not int
            or rejection["http_status"] not in {400, 422}
            or not isinstance(rejection.get("code"), str)
            or rejection.get("code") not in SCRIPT_REJECTION_CODES
            or not isinstance(rejection.get("message"), str)
            or not rejection["message"].strip() or len(rejection["message"]) > 2048):
        raise StartupScriptError("startup rejection response is invalid")
    return dict(value)


__all__ = [
    "AUTHORIZATION_SCHEMA",
    "ACTIVATION_RECEIPT_PATH",
    "ACTIVATION_RECEIPT_SCHEMA",
    "RETIREMENT_ENDPOINT",
    "RETIREMENT_REQUEST_SCHEMA",
    "RETIREMENT_RESPONSE_SCHEMA",
    "RETIREMENT_DIAGNOSTIC_SCHEMA",
    "RETIREMENT_TIMEOUT_SECONDS",
    "STARTUP_RECEIPT_KEY_ENV",
    "REQUEST_SCHEMA",
    "RESPONSE_SCHEMA",
    "StartupScriptAuthorization",
    "StartupScriptError",
    "StartupScriptRejected",
    "SOLVER_PROFILE_SCHEMA",
    "SOLVER_PROFILE_PRESET",
    "StartupActivationOutcomeUnknown",
    "RetirementOutcomeUnknown",
    "RetirementRefused",
    "STARTUP_ACTIVATION_DIAGNOSTIC_SCHEMA",
    "STARTUP_ACTIVATION_TIMEOUT_SECONDS",
    "activate",
    "activation_receipt_path_for_key",
    "build_activation_request",
    "prepare",
    "solver_profile_sha256",
    "run_from_environment",
    "retire_current_workspace",
    "read_retirement_receipt",
    "retirement_receipt_evidence",
    "validate_activation_response",
    "validate_rejection_receipt",
    "write_provenance",
]
