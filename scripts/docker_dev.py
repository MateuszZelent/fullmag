#!/usr/bin/env python3
"""Start Fullmag's direct, fixed two-container Docker development workspace.

``up`` prepares one registered host checkout, starts the persistent backend
service and frontend service, and waits for the backend service to publish its
receipt-validated package and runtime provenance.  The backend compiles inside
that same long-lived service; no host package transfer or one-shot backend
container is used.  ``build`` is an explicit alias for this service-owned
build gate and leaves both services running so the receipt remains observable.

The existing runtime launcher still owns Windows storage attestation, the
frontend cache, host ledger, startup-script admission, and final Compose
readiness.  The canonical Windows heavy-build lease covers only preparation
of the image, toolchain, cache, and backend-start receipt.  The long-lived
backend service owns its compile after that lease is released.  Frontend edits
remain HMR-driven; an ordinary restart of the fixed backend service re-observes
the live readonly source and rebuilds incrementally without a host ``up`` or
``build`` invocation.
"""

from __future__ import annotations

import argparse
from docker_build_control import BuildControlError
from docker_engine_inventory import EngineError
from fullmag_storage import StorageError
from collections.abc import Mapping, Sequence
from contextlib import nullcontext
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import re
import subprocess
import sys
import time
import uuid


DEFAULT_COMPOSE_PROJECT = "fullmag-master"
STORAGE_PROFILE = "docker-all-gpu"
DEFAULT_IMAGE = "fullmag/fullmag-dev:local"
DEFAULT_BASE_IMAGE = "fullmag/development-base:local"
DEVELOPMENT_BASE_SERVICE = "development-base"
COMPOSE_BUILD_FILE = "compose.backend-build.yaml"
COMPOSE_LIVE_BUILD_FILE = "compose.backend-build-live.yaml"
COMPOSE_RUNTIME_FILE = "compose.dev.yaml"
TOOLCHAIN_BOOTSTRAP_RECEIPT = "index/docker-toolchain-bootstrap.json"
TOOLCHAIN_MANIFEST_PATH = "/opt/fullmag-deps/share/fullmag/dependency-versions.json"
TOOLCHAIN_MANIFEST_SCHEMA = "fullmag.docker.fem-gpu-dependencies.v1"
DEVELOPMENT_BASE_CONTEXT_SCHEMA = "fullmag.direct-compose.development-base-context.v1"
DEVELOPMENT_IMAGE_SCHEMA = "fullmag.direct-compose.development-image.v1"
RUNTIME_IMAGE_CONTEXT_SCHEMA = "fullmag.direct-compose.runtime-image-context.v1"
BACKEND_START_INPUTS_SCHEMA = "fullmag.direct-compose.backend-start-inputs.v1"
OPERATOR_PROBE_ENVIRONMENT_SCHEMA = "fullmag.operator-probe-environment.v1"
RUN_PERFORMANCE_STEP_CSV_ENV = "FULLMAG_RUN_PERFORMANCE_STEP_CSV"
RUST_LOG_ENV = "RUST_LOG"
OPTIONAL_OPERATOR_ENVIRONMENT = (RUN_PERFORMANCE_STEP_CSV_ENV, RUST_LOG_ENV)
OPERATOR_PROBE_ENVIRONMENT_DEFAULTS = {
    "FULLMAG_MIXED_P1_DEVICE": "gpu",
    "FULLMAG_ARTIFACT_FIELD_STORAGE": "single",
}
OPERATOR_PROBE_ENVIRONMENT_ALLOWED = {
    "FULLMAG_MIXED_P1_DEVICE": frozenset({"cpu", "gpu"}),
    "FULLMAG_ARTIFACT_FIELD_STORAGE": frozenset({"single", "json", "zarr"}),
    RUN_PERFORMANCE_STEP_CSV_ENV: frozenset({"0", "1"}),
    RUST_LOG_ENV: frozenset({"error", "warn", "info", "debug", "trace"}),
}
BASE_CONTEXT_FILES = (
    ("Dockerfile.dev", "docker/all-in-one/Dockerfile.dev"),
    ("Dockerfile.dev.dockerignore", "docker/all-in-one/Dockerfile.dev.dockerignore"),
    ("entrypoint.py", "docker/all-in-one/entrypoint.py"),
    ("backend_auto_maintenance.py", "docker/all-in-one/backend_auto_maintenance.py"),
    ("windows_folder_probe.py", "docker/all-in-one/windows_folder_probe.py"),
    ("linux_native_probe.py", "docker/all-in-one/linux_native_probe.py"),
    ("runtime_service.py", "docker/all-in-one/runtime_service.py"),
    ("runtime_service_unclaimed_cancellation.py", "docker/all-in-one/runtime_service_unclaimed_cancellation.py"),
    ("runtime_service_snapshot.py", "docker/all-in-one/runtime_service_snapshot.py"),
    ("frontend_dev.py", "docker/all-in-one/frontend_dev.py"),
    ("healthcheck.py", "docker/all-in-one/healthcheck.py"),
    ("docker_startup_script.py", "scripts/docker_startup_script.py"),
    ("fullmag_storage.py", "scripts/fullmag_storage.py"),
)
RUNTIME_IMAGE_CONTEXT_FILES = (
    ("Dockerfile.backend", "docker/all-in-one/Dockerfile.backend"),
    ("Dockerfile.backend.dockerignore", "docker/all-in-one/Dockerfile.backend.dockerignore"),
    ("backend_dev.py", "docker/all-in-one/backend_dev.py"),
    ("backend_package_metrics.py", "docker/all-in-one/backend_package_metrics.py"),
    ("backend_package_profile.py", "docker/all-in-one/backend_package_profile.py"),
    ("backend_package_trial.py", "docker/all-in-one/backend_package_trial.py"),
    ("backend_package_aliases.py", "docker/all-in-one/backend_package_aliases.py"),
    ("backend_dev_inputs.py", "docker/all-in-one/backend_dev_inputs.py"),
    ("backend_native_contracts.py", "docker/all-in-one/backend_native_contracts.py"),
    ("backend_source.py", "docker/all-in-one/backend_source.py"),
    ("backend_shared_store.py", "docker/all-in-one/backend_shared_store.py"),
    ("backend_shared_recovery.py", "docker/all-in-one/backend_shared_recovery.py"),
    ("backend_compiler_cache.py", "docker/all-in-one/backend_compiler_cache.py"),
    ("backend_group_cache_cleanup.py", "docker/all-in-one/backend_group_cache_cleanup.py"),
    ("backend_group_retirement.py", "docker/all-in-one/backend_group_retirement.py"),
    ("backend_candidate_retirement.py", "docker/all-in-one/backend_candidate_retirement.py"),
    ("worker_cgroup_gate.py", "docker/all-in-one/worker_cgroup_gate.py"),
    (
        "backend_volume_cache_maintenance.py",
        "docker/all-in-one/backend_volume_cache_maintenance.py",
    ),
)
REQUIRED_LANES = ("fdm-cpu", "fdm-gpu", "fem-cpu", "fem-gpu")
BUILD_PROFILE_TO_CARGO_PROFILE = {
    "dev": "backend-dev",
    "release": "release",
}
DEFAULT_BUILD_PROFILE = "dev"
SUPPORTED_CARGO_PROFILES = frozenset(BUILD_PROFILE_TO_CARGO_PROFILE.values())
BACKEND_CARGO_PROFILE = BUILD_PROFILE_TO_CARGO_PROFILE[DEFAULT_BUILD_PROFILE]
GPU_ACCESS_CHOICES = frozenset({"auto", "required", "disabled"})
DEVICE_ACCESS_CHOICES = frozenset({"cpu", "gpu"})
GPU_UUID_RE = re.compile(
    r"^GPU-[0-9A-Fa-f]{8}(?:-[0-9A-Fa-f]{4}){3}-[0-9A-Fa-f]{12}$"
)
CUDA_DEVICE_PROBE = (
    "import ctypes; "
    "driver=ctypes.CDLL('libcuda.so.1'); "
    "rc=driver.cuInit(0); "
    "count=ctypes.c_int(); "
    "rc = rc or driver.cuDeviceGetCount(ctypes.byref(count)); "
    "raise SystemExit(1 if rc != 0 or count.value < 1 else 0)"
)
# Cold `--gpus all` container starts under WSL2 / NVIDIA Container Toolkit can
# exceed 30s during concurrent builds; keep a bounded fail-closed budget.
DOCKER_GPU_PROBE_TIMEOUT_SECONDS = 120
REQUIRED_STARTUP_HELPERS = (
    "docker_startup_script.py",
    "fullmag_storage.py",
)
SHA256_RE = re.compile(r"^[0-9a-f]{64}$")
IMAGE_ID_RE = re.compile(r"^sha256:[0-9a-f]{64}$")
COMMIT_RE = re.compile(r"^[0-9a-f]{40}$")
CONTROL_RELATIVE_RE = re.compile(r"^[a-z0-9][a-z0-9._/-]*[a-z0-9]$")
MAX_CONTROL_RECORD_BYTES = 8 * 1024 * 1024
CONTROL_NAMESPACE = "docker-dev"


class DirectDockerError(RuntimeError):
    """A direct Docker build or launch could not be admitted safely."""


class DirectDockerOutcomeUnknown(DirectDockerError):
    """The Docker client timed out while the daemon may still own resources."""


def _normalize_operator_probe_environment(value: Mapping[str, object]) -> dict[str, str]:
    """Validate the bounded operator-probe environment without ambient passthrough."""

    if (not isinstance(value, Mapping)
            or not OPERATOR_PROBE_ENVIRONMENT_DEFAULTS.keys() <= value.keys()
            or not value.keys() <= OPERATOR_PROBE_ENVIRONMENT_ALLOWED.keys()):
        raise _fail(
            "operator_probe_environment must contain exactly the required controls and only allowed options"
        )
    normalized: dict[str, str] = {}
    for name, raw in value.items():
        allowed = OPERATOR_PROBE_ENVIRONMENT_ALLOWED[name]
        if not isinstance(raw, str):
            raise _fail(f"{name} must be a string")
        candidate = raw.strip().lower()
        if candidate not in allowed:
            choices = ", ".join(sorted(allowed))
            raise _fail(f"{name} must be one of: {choices}")
        normalized[name] = candidate
    return normalized


def _operator_probe_environment_from_host() -> dict[str, str]:
    """Capture the allowlisted host controls once for one backend start."""

    values = {name: os.environ.get(name, default)
              for name, default in OPERATOR_PROBE_ENVIRONMENT_DEFAULTS.items()}
    for name in OPTIONAL_OPERATOR_ENVIRONMENT:
        if name in os.environ:
            values[name] = os.environ[name]
    return _normalize_operator_probe_environment(values)


def _operator_probe_environment_sha256(value: Mapping[str, object]) -> str:
    """Hash the canonical schema-tagged operator control document."""

    normalized = _normalize_operator_probe_environment(value)
    document = {
        "schema": OPERATOR_PROBE_ENVIRONMENT_SCHEMA,
        "values": normalized,
    }
    encoded = (
        json.dumps(document, ensure_ascii=True, sort_keys=True, separators=(",", ":"))
        + "\n"
    ).encode("utf-8")
    return _sha256_bytes(encoded)


def _bootstrap_module():
    """Load the selected-checkout bootstrap contract lazily.

    Importing this module lazily keeps source-only helpers usable in tests and
    makes the control-volume boundary explicit: all writes go through the
    bootstrap's Compose helper, never through ``fullmag_storage``.
    """

    import bootstrap_docker_toolchain

    return bootstrap_docker_toolchain


def _control_relative_path(value: str) -> str:
    if (not isinstance(value, str) or not value or value.startswith("/")
            or "\\" in value or ".." in value.split("/")):
        raise _fail("Docker control record path is unsafe")
    if CONTROL_RELATIVE_RE.fullmatch(value) is None:
        raise _fail("Docker control record path contains unsupported characters")
    return value


def _control_guest_path(relative: str) -> str:
    relative = _control_relative_path(relative)
    return f"{_bootstrap_module().CONTROL_ROOT}/{relative}"


def _control_volume_name(project: str) -> str:
    """Return the exact control volume identity shared with bootstrap."""

    try:
        return str(_bootstrap_module().control_volume_name(project))
    except Exception as error:
        raise _fail(f"cannot derive Docker control volume for {project!r}: {error}") from error


def _toolchain_image_reference(project: str) -> str:
    """Return the exact stable toolchain tag used by bootstrap."""

    try:
        return str(_bootstrap_module().toolchain_image_reference(project))
    except Exception as error:
        raise _fail(f"cannot derive Docker toolchain image for {project!r}: {error}") from error


def _control_record_path(kind: str, project: str, identity: str, suffix: str = ".json") -> str:
    if not re.fullmatch(r"[a-z0-9][a-z0-9._-]*", kind):
        raise _fail("Docker control record kind is unsafe")
    digest = _sha256_bytes(f"{project}\0{kind}\0{identity}".encode("utf-8"))
    return _control_guest_path(f"{CONTROL_NAMESPACE}/{kind}/{digest[:32]}{suffix}")


def _control_relative_from_guest(path: str) -> str:
    root = _bootstrap_module().CONTROL_ROOT.rstrip("/") + "/"
    if not isinstance(path, str) or not path.startswith(root):
        raise _fail("Docker control path is outside the shared control volume")
    return _control_relative_path(path[len(root):])


def _write_control(repo: Path, project: str, relative: str, data: bytes) -> str:
    relative = _control_relative_path(relative)
    if not isinstance(data, bytes) or len(data) > MAX_CONTROL_RECORD_BYTES:
        raise _fail("Docker control record is missing or exceeds the bounded size")
    try:
        _bootstrap_module().ensure_control_volume(project)
        _bootstrap_module().write_control(repo, project, relative, data)
    except Exception as error:
        raise _fail(f"cannot persist Docker control record {relative}: {error}") from error
    return _control_guest_path(relative)


def _write_control_json(repo: Path, project: str, relative: str,
                        value: Mapping[str, object]) -> str:
    data = (json.dumps(value, ensure_ascii=True, indent=2, sort_keys=True) + "\n").encode("utf-8")
    return _write_control(repo, project, relative, data)


def _read_control(repo: Path, project: str, relative: str) -> bytes:
    relative = _control_relative_path(relative)
    try:
        data = _bootstrap_module().read_control(repo, project, relative)
    except Exception as error:
        raise _fail(f"cannot read Docker control record {relative}: {error}") from error
    if len(data) > MAX_CONTROL_RECORD_BYTES:
        raise _fail("Docker control record exceeds the bounded size")
    return data


def _read_control_json(repo: Path, project: str, relative: str,
                       label: str) -> dict[str, object]:
    raw = _read_control(repo, project, relative)
    try:
        value = json.loads(raw.decode("utf-8"))
    except (UnicodeDecodeError, json.JSONDecodeError) as error:
        raise _fail(f"{label} in the Docker control volume is invalid") from error
    if not isinstance(value, dict):
        raise _fail(f"{label} in the Docker control volume is not an object")
    return value



def _fail(message: str) -> DirectDockerError:
    return DirectDockerError(message)


def _cargo_profile_for_build(profile: str) -> str:
    try:
        cargo_profile = BUILD_PROFILE_TO_CARGO_PROFILE[profile]
    except (KeyError, TypeError) as error:
        allowed = ", ".join(sorted(BUILD_PROFILE_TO_CARGO_PROFILE))
        raise _fail(f"build profile must be one of: {allowed}") from error
    return cargo_profile


def _validate_cargo_profile(profile: str) -> str:
    if profile not in SUPPORTED_CARGO_PROFILES:
        allowed = ", ".join(sorted(SUPPORTED_CARGO_PROFILES))
        raise _fail(f"backend Cargo profile must be one of: {allowed}")
    return profile


def _repo_default() -> Path:
    return Path(__file__).resolve().parents[1]


def _require_native_windows() -> None:
    if os.name != "nt":
        raise _fail(
            "direct Docker Compose development must run with native Windows Python; "
            "invoke it from PowerShell, not from WSL"
        )


def _resolve_gpu_access(requested: str | None) -> str:
    """Resolve host GPU access before any backend or Compose mutation."""

    requested = requested or os.environ.get("FULLMAG_GPU_ACCESS", "auto")
    if requested not in GPU_ACCESS_CHOICES:
        raise _fail("--gpu-access must be auto, required, or disabled")
    if requested == "disabled":
        return "cpu"
    try:
        result = subprocess.run(
            ["nvidia-smi", "--query-gpu=uuid", "--format=csv,noheader,nounits"],
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            timeout=5,
        )
        lines = [line.strip() for line in result.stdout.splitlines() if line.strip()]
        available = result.returncode == 0 and bool(lines) and all(
            GPU_UUID_RE.fullmatch(line) for line in lines
        )
    except (OSError, subprocess.TimeoutExpired):
        available = False
    if available:
        return "gpu"
    if requested == "required":
        raise _fail("--gpu-access required a bounded NVIDIA host proof, but nvidia-smi was unavailable")
    return "cpu"


def _verify_docker_gpu_access(
    device_access: str, policy: str | None, image_id: str, compose_project: str,
    *, cuda_target: str | None = None,
) -> str:
    """Confirm GPU visibility through Docker before publishing backend inputs."""

    if device_access != "gpu" or policy is None:
        return device_access
    environment = ()
    probe = CUDA_DEVICE_PROBE
    if cuda_target:
        environment = (
            "--env", "FULLMAG_HOST_LEDGER_PROFILE=group-ledger-v1",
            "--env", f"FULLMAG_DEV_CUDA_ARCHITECTURES={cuda_target}",
        )
        probe = (
            "import sys; sys.path.insert(0, '/opt/fullmag'); import entrypoint\n"
            "if hasattr(entrypoint, '_probe_cuda_devices'):\n"
            "    entrypoint._probe_cuda_devices()\n"
            "else:\n"
            # Retained images built before the group GPU pin keep their
            # original visibility proof until a new backend is rendered.
            f"    {CUDA_DEVICE_PROBE}"
        )
    from docker_dev_host import PODMAN_GPU_DEVICE, container_engine
    device = ("--device", PODMAN_GPU_DEVICE) if container_engine() == "podman" else ("--gpus", "all")
    try:
        _docker_capture(
            "run", "--rm", "--pull", "never", "--network", "none",
            *device,
            "--read-only", "--user", "65532:65532", "--cap-drop", "ALL",
            "--security-opt", "no-new-privileges:true", "--pids-limit", "64",
            "--memory", "256m",
            "--label", f"org.fullmag.compose.project={compose_project}",
            "--label", f"com.docker.compose.project={compose_project}",
            "--label", "com.docker.compose.service=backend-gpu-probe",
            *environment, "--entrypoint", "/usr/local/bin/python3", image_id, "-c", probe,
            timeout=DOCKER_GPU_PROBE_TIMEOUT_SECONDS,
        )
    except DirectDockerOutcomeUnknown:
        raise
    except DirectDockerError as error:
        if policy == "required":
            raise _fail("--gpu-access required Docker GPU visibility proof: " + str(error)) from error
        return "cpu"
    return "gpu"


def _docker_argv(arguments: Sequence[object]) -> list[str]:
    from docker_dev_host import docker_argv
    return docker_argv(*(str(value) for value in arguments))


def _docker_capture(*arguments: object, timeout: int = 60,
                    environment: Mapping[str, str] | None = None,
                    combined: bool = False) -> str:
    command = _docker_argv(arguments)
    try:
        result = subprocess.run(
            command,
            text=True,
            capture_output=True,
            timeout=timeout,
            env=None if environment is None else {**os.environ, **dict(environment)},
        )
    except subprocess.TimeoutExpired as error:
        raise DirectDockerOutcomeUnknown(
            f"Docker client timed out after {timeout}s; daemon ownership is unknown: "
            + " ".join(command)
        ) from error
    output = result.stdout + result.stderr if combined else result.stdout
    if result.returncode:
        message = (result.stderr or result.stdout).strip()
        raise _fail(message or f"Docker command failed ({result.returncode}): {' '.join(command)}")
    return output.strip()


def _docker_live(log_path: Path | None, *arguments: object, timeout: int,
                 environment: Mapping[str, str] | None = None,
                 control_repo: Path | None = None,
                 control_project: str | None = None,
                 control_relative: str | None = None) -> None:
    """Stream a mutating Docker command and retain a bounded log in control.

    ``log_path`` is retained as a source-compatible label for older callers;
    it is deliberately never opened. Build output is copied to the selected
    Compose group's named control volume after the Docker client terminates.
    This prevents a failed or repeated build from creating host-side logs.
    """

    supplied_control = (control_repo, control_project, control_relative)
    if any(value is not None for value in supplied_control) and not all(
            value is not None for value in supplied_control):
        raise _fail("Docker build log persistence requires repo, project and control path")
    command = _docker_argv(arguments)
    try:
        process = subprocess.Popen(
            command,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            text=True,
            bufsize=1,
            env=None if environment is None else {**os.environ, **dict(environment)},
        )
    except OSError as error:
        raise _fail(f"cannot start Docker client: {error}") from error

    deadline = time.monotonic() + timeout
    warned = False
    interrupted = False
    output = bytearray()
    truncated = False
    exit_code: int | None = None
    try:
        assert process.stdout is not None
        while True:
            try:
                line = process.stdout.readline()
            except KeyboardInterrupt:
                interrupted = True
                continue
            if not line:
                break
            sys.stdout.write(line)
            sys.stdout.flush()
            encoded = line.encode("utf-8", "replace")
            remaining = MAX_CONTROL_RECORD_BYTES - len(output)
            if remaining > 0:
                output.extend(encoded[:remaining])
                if len(encoded) > remaining:
                    truncated = True
            elif encoded:
                truncated = True
            if not warned and time.monotonic() > deadline:
                warned = True
                print(
                    "[docker-dev] Docker build exceeded its observation budget; "
                    "waiting for terminal client exit before releasing the heavy lease",
                    file=sys.stderr,
                    flush=True,
                )
        while True:
            try:
                exit_code = process.wait()
                break
            except KeyboardInterrupt:
                interrupted = True
    except OSError as error:
        raise _fail(f"Docker client failed while streaming build output: {error}") from error
    if control_repo is not None and control_project is not None and control_relative is not None:
        if truncated:
            marker = b"\n[docker-dev] log truncated at the configured control-volume bound\n"
            if len(output) + len(marker) <= MAX_CONTROL_RECORD_BYTES:
                output.extend(marker)
        try:
            _write_control(control_repo, control_project, control_relative, bytes(output))
        except DirectDockerError as error:
            raise _fail(
                f"Docker command completed but its control-volume log could not be persisted: {error}"
            ) from error
    if interrupted:
        raise KeyboardInterrupt
    if exit_code:
        location = _control_guest_path(control_relative) if control_relative else "the Docker control volume"
        raise _fail(f"Docker command failed with exit code {exit_code}; see {location}")


def _read_json_output(output: str, label: str) -> object:
    candidates = [output.strip()]
    candidates.extend(line.strip() for line in reversed(output.splitlines()))
    seen: set[str] = set()
    for candidate in candidates:
        if not candidate or candidate in seen:
            continue
        seen.add(candidate)
        try:
            return json.loads(candidate)
        except json.JSONDecodeError:
            continue
    raise _fail(f"{label} did not return JSON")


def _sha256_bytes(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def _canonical_json(value: object) -> bytes:
    return json.dumps(value, ensure_ascii=True, sort_keys=True,
                      separators=(",", ":")).encode("utf-8")


def _sha256_file(path: Path, label: str) -> str:
    if path.is_symlink() or not path.is_file():
        raise _fail(f"{label} is not a regular file: {path}")
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(block)
    return digest.hexdigest()


def _read_json(path: Path, label: str) -> tuple[dict[str, object], bytes]:
    if path.is_symlink() or not path.is_file():
        raise _fail(f"{label} is not a regular file: {path}")
    raw = path.read_bytes()
    try:
        value = json.loads(raw.decode("utf-8"))
    except (UnicodeDecodeError, json.JSONDecodeError) as error:
        raise _fail(f"{label} is not valid JSON: {path}") from error
    if not isinstance(value, dict):
        raise _fail(f"{label} must be a JSON object: {path}")
    return value, raw


def _write_json(path: Path, value: Mapping[str, object]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    temporary = path.with_name(f".{path.name}.{uuid.uuid4().hex}.tmp")
    try:
        temporary.write_text(
            json.dumps(value, ensure_ascii=False, indent=2, sort_keys=True) + "\n",
            encoding="utf-8",
        )
        os.replace(temporary, path)
    finally:
        if temporary.exists():
            temporary.unlink()


def _inspect_image(reference: str) -> tuple[str, dict[str, object]]:
    raw = _docker_capture("image", "inspect", reference, timeout=60)
    value = _read_json_output(raw, "docker image inspect")
    if not isinstance(value, list) or len(value) != 1 or not isinstance(value[0], dict):
        raise _fail("docker image inspect did not return one image")
    document = value[0]
    image_id = document.get("Id")
    if not isinstance(image_id, str) or not IMAGE_ID_RE.fullmatch(image_id):
        raise _fail("Docker image has no immutable sha256 identity")
    config = document.get("Config")
    if not isinstance(config, dict) or config.get("Volumes") not in (None, {}):
        raise _fail("direct development image must not declare anonymous volumes")
    return image_id, document


def _image_reference_present(reference: str) -> bool:
    try:
        _docker_capture("image", "inspect", reference, timeout=60)
    except DirectDockerOutcomeUnknown:
        raise
    except DirectDockerError:
        return False
    return True


def _image_file(image: str, path: str) -> bytes:
    command = _docker_argv(
        ("run", "--rm", "--pull", "never", "--network", "none", "--read-only",
         "--entrypoint", "/bin/cat", image, path)
    )
    try:
        result = subprocess.run(command, capture_output=True, timeout=60)
    except subprocess.TimeoutExpired as error:
        raise DirectDockerOutcomeUnknown(
            f"Docker helper read timed out; daemon ownership is unknown: {' '.join(command)}"
        ) from error
    if result.returncode:
        message = result.stderr.decode("utf-8", "replace").strip()
        raise _fail(message or f"cannot read {path} from development image")
    return bytes(result.stdout)


def _image_helper_inventory(image: str, destination: Path | None = None) -> dict[str, str]:
    """Attest image-owned startup helpers without copying them to the host."""

    if destination is not None:
        raise _fail(
            "host helper staging is not permitted; startup helpers must remain image-owned"
        )
    hashes: dict[str, str] = {}
    for name in REQUIRED_STARTUP_HELPERS:
        data = _image_file(image, "/opt/fullmag/" + name)
        if not data or len(data) > 4 * 1024 * 1024:
            raise _fail(f"development image helper is missing or oversized: {name}")
        hashes[name] = _sha256_bytes(data)
    return hashes


def _development_base_context(repo: Path, run_root: Path, toolchain_id: str,
                              toolchain_manifest: Mapping[str, object]) -> dict[str, object]:
    """Hash the base image inputs in memory; never stage a host context.

    ``run_root`` remains in the signature for callers from the pre-volume
    launcher, but is intentionally ignored. Docker Compose receives the
    selected checkout as its readonly build context.
    """

    files: dict[str, str] = {}
    for destination_name, relative_source in BASE_CONTEXT_FILES:
        source = repo / relative_source
        files[destination_name] = _sha256_file(
            source, "development base input"
        )
    manifest_sha256 = _sha256_bytes(_canonical_json(toolchain_manifest))
    identity = {
        "schema": DEVELOPMENT_BASE_CONTEXT_SCHEMA,
        "toolchain_image_id": toolchain_id,
        "toolchain_manifest_sha256": manifest_sha256,
        "files": files,
    }
    context_sha256 = _sha256_bytes(_canonical_json(identity))
    return {
        "source_root": str(repo),
        "toolchain_image_id": toolchain_id,
        "context_sha256": context_sha256,
        "toolchain_manifest_sha256": manifest_sha256,
        "helper_hashes": files,
        "receipt": None,
    }


def _runtime_image_context(repo: Path) -> dict[str, object]:
    """Hash the files copied by Dockerfile.backend before reusing an image."""

    files: dict[str, str] = {}
    for name, relative_source in RUNTIME_IMAGE_CONTEXT_FILES:
        source = repo / relative_source
        if source.is_symlink() or not source.is_file():
            raise _fail(f"runtime image context input is not a regular file: {source}")
        before = source.lstat()
        digest = hashlib.sha256()
        with source.open("rb") as stream:
            for block in iter(lambda: stream.read(1024 * 1024), b""):
                digest.update(block)
        after = source.lstat()
        signature = lambda metadata: (
            metadata.st_dev, metadata.st_ino, metadata.st_size,
            metadata.st_mtime_ns, metadata.st_ctime_ns,
        )
        if signature(before) != signature(after):
            raise _fail(f"runtime image context input changed during capture: {source}")
        files[name] = digest.hexdigest()
    identity = {"schema": RUNTIME_IMAGE_CONTEXT_SCHEMA, "files": files}
    return {**identity, "context_sha256": _sha256_bytes(_canonical_json(identity))}


def _image_labels(document: Mapping[str, object]) -> dict[str, str]:
    config = document.get("Config")
    labels = config.get("Labels") if isinstance(config, dict) else None
    if not isinstance(labels, dict):
        return {}
    return {str(key): str(value) for key, value in labels.items() if isinstance(key, str)}


def _toolchain_setup_message(detail: str) -> DirectDockerError:
    return _fail(
        f"{detail}; Docker will not pull a FEM/GPU toolchain automatically. "
        "Run `just docker-dev-toolchain` in the native Windows checkout first."
    )


def _bootstrap_toolchain_reference(layout: Mapping[str, object]) -> str | None:
    """Read the bootstrap receipt from the selected group's control volume."""

    try:
        identity = _compose_identity(layout)
        project = identity["project_name"]
        repo_value = layout.get("repo_root")
        if not isinstance(repo_value, str) or not repo_value:
            raise _toolchain_setup_message("resolved layout has no selected checkout")
        repo = Path(repo_value).resolve(strict=True)
        receipt = _read_control_json(
            repo, project, _bootstrap_module().CONTROL_RECEIPT,
            "toolchain bootstrap receipt",
        )
    except DirectDockerError as error:
        # A missing control receipt is the normal first-run state. The
        # bootstrap command is the only supported way to create it.
        if any(marker in str(error).lower() for marker in (
            "no such file", "not found", "cannot read docker control record",
        )):
            return None
        raise
    if receipt.get("state") != "built":
        raise _toolchain_setup_message(
            f"toolchain bootstrap receipt is not ready: {receipt.get('state')!r}"
        )
    reference = receipt.get("image")
    expected = _toolchain_image_reference(project)
    if reference != expected:
        raise _toolchain_setup_message(
            "toolchain bootstrap receipt image does not match the selected Compose group"
        )
    return expected


def _configured_toolchain_reference(args: argparse.Namespace,
                                    layout: Mapping[str, object]) -> str:
    reference = (
        args.toolchain_image
        or os.environ.get("FULLMAG_TOOLCHAIN_IMAGE")
        or _bootstrap_toolchain_reference(layout)
    )
    if not isinstance(reference, str) or not reference.strip():
        raise _toolchain_setup_message("no local FEM/GPU toolchain image is configured")
    return reference


def _preflight_dependency_image(image_id: str) -> tuple[dict[str, object], str]:
    """Use the shared runtime preflight for one immutable dependency image."""

    try:
        from fullmag_docker_runtime import DockerOutcomeUnknown, _preflight_toolchain_image
        manifest = _preflight_toolchain_image(image_id)
    except DockerOutcomeUnknown as error:
        raise DirectDockerOutcomeUnknown(
            f"toolchain manifest probe timed out; daemon ownership is unknown: {image_id}"
        ) from error
    except Exception as error:
        raise _toolchain_setup_message(
            f"toolchain image {image_id} failed the dependency manifest preflight"
        ) from error
    if not isinstance(manifest, dict) or manifest.get("schema") != TOOLCHAIN_MANIFEST_SCHEMA:
        raise _toolchain_setup_message("toolchain dependency manifest schema is unsupported")
    return manifest, _sha256_bytes(_canonical_json(manifest))


def _direct_image_tag(reference: str, kind: str, context_sha256: str) -> str:
    base = reference.split("@", 1)[0]
    last_slash = base.rfind("/")
    colon = base.rfind(":")
    repository = base[:colon] if colon > last_slash else base
    if not repository or repository == "sha256":
        repository = "fullmag/fullmag-dev" if kind == "runtime" else "fullmag/development-base"
    return f"{repository}:direct-{kind}-{context_sha256[:20]}"


def _stable_project_image_reference(project: str, kind: str) -> str:
    """Return one replaceable image tag owned by a Compose project.

    The context digest is carried by image labels and receipts in the control
    volume. Keeping the tag stable lets BuildKit reuse layers across source
    changes and prevents one run UUID from producing an unbounded image list.
    """

    if not re.fullmatch(r"[a-z0-9][a-z0-9_-]*", project):
        raise _fail("Invalid Compose project name for development image")
    suffix = _sha256_bytes(project.encode("utf-8"))[:16]
    segment = project[:80].rstrip("-_") or "fullmag"
    if kind == "base":
        return f"fullmag/{segment}-{suffix}-development-base:live-shadow-v1"
    if kind == "runtime":
        return f"fullmag/{segment}-{suffix}-dev:live-shadow-v1"
    raise _fail(f"unsupported stable development image kind: {kind}")


def _read_image_metadata(layout: Mapping[str, object], reference: str) -> None:
    """Compatibility hook; image metadata now lives in Docker/control volume."""

    return None


def _write_image_metadata(layout: Mapping[str, object], reference: str,
                          value: Mapping[str, object]) -> None:
    raise _fail(
        "host image metadata receipts are disabled; persist provenance in the Docker control volume"
    )


def _validate_development_base(reference: str, *, expected_toolchain_id: str | None = None,
                               expected_context_sha256: str | None = None) -> dict[str, object]:
    image_id, document = _inspect_image(reference)
    labels = _image_labels(document)
    if labels.get("org.fullmag.runtime") != "docker-all-gpu-v1":
        raise _fail("development base image is not a Fullmag all-in-Docker runtime")
    if labels.get("org.fullmag.development") != "source-bind-v1":
        raise _fail("development base image is not the source-bind development image")
    toolchain_id = labels.get("org.fullmag.toolchain.image-id")
    if not isinstance(toolchain_id, str) or not IMAGE_ID_RE.fullmatch(toolchain_id):
        raise _fail("development base image has no immutable toolchain label")
    if expected_toolchain_id is not None and toolchain_id != expected_toolchain_id:
        raise _fail("development base image toolchain label differs from the requested image")
    manifest, manifest_sha256 = _preflight_dependency_image(image_id)
    context_sha256 = labels.get("org.fullmag.direct-development.context-sha256")
    if expected_context_sha256 is not None and context_sha256 != expected_context_sha256:
        raise _fail(
            "development base image context label differs; the existing image will not be replaced"
        )
    return {
        "reference": reference,
        "image_id": image_id,
        "labels": labels,
        "toolchain_image_id": toolchain_id,
        "toolchain_manifest": manifest,
        "toolchain_manifest_sha256": manifest_sha256,
        "context_sha256": context_sha256,
        "built": False,
    }


def _ensure_development_base(args: argparse.Namespace, repo: Path,
                             layout: Mapping[str, object], run_root: Path) -> dict[str, object]:
    """Build/admit the development base through the selected Compose group."""

    compose_project = _compose_identity(layout)["project_name"]
    configured = os.environ.get("FULLMAG_DEVELOPMENT_BASE_IMAGE")
    requested = configured or _stable_project_image_reference(compose_project, "base")
    toolchain_reference = _configured_toolchain_reference(args, layout)
    try:
        toolchain_id, _ = _inspect_image(toolchain_reference)
    except DirectDockerOutcomeUnknown:
        raise
    except DirectDockerError as error:
        raise _toolchain_setup_message(
            f"configured toolchain image is unavailable locally: {toolchain_reference}"
        ) from error
    toolchain_manifest, toolchain_manifest_sha256 = _preflight_dependency_image(toolchain_id)
    context_info = _development_base_context(repo, run_root, toolchain_id, toolchain_manifest)
    context_sha256 = str(context_info["context_sha256"])

    # A stable project tag is reusable only when its image labels describe the
    # exact current helper context and toolchain. The old host receipt is not
    # part of admission; Docker image metadata is the source of truth.
    if _image_reference_present(requested):
        try:
            existing = _validate_development_base(
                requested,
                expected_toolchain_id=toolchain_id,
                expected_context_sha256=context_sha256,
            )
        except DirectDockerOutcomeUnknown:
            raise
        except DirectDockerError:
            existing = None
        if existing is not None:
            existing["context"] = context_info
            existing["built"] = False
            existing["toolchain_manifest"] = toolchain_manifest
            existing["toolchain_manifest_sha256"] = toolchain_manifest_sha256
            return existing

    base_reference = requested
    source_identity = _compose_identity(layout)
    control_root = _bootstrap_module().CONTROL_ROOT
    # Compose validates interpolation for every service even when the targeted
    # operation only builds the profile-scoped base image. Provide valid,
    # non-runtime values for the unrelated application service mounts.
    build_environment = {
        **_compose_identity_environment(layout),
        "FULLMAG_DEV_IMAGE": base_reference,
        "FULLMAG_RELEASE_IMAGE": base_reference,
        "FULLMAG_DEVELOPMENT_BASE_IMAGE": base_reference,
        "FULLMAG_TOOLCHAIN_IMAGE": toolchain_reference,
        "FULLMAG_TOOLCHAIN_IMAGE_ID": toolchain_id,
        "FULLMAG_DIRECT_DEVELOPMENT_CONTEXT_SCHEMA": DEVELOPMENT_BASE_CONTEXT_SCHEMA,
        "FULLMAG_DIRECT_DEVELOPMENT_CONTEXT_SHA256": context_sha256,
        "FULLMAG_BUILD_CONTROL_VOLUME": _control_volume_name(compose_project),
        "FULLMAG_SOURCE_ROOT": str(repo),
        "FULLMAG_SOURCE_GIT_COMMON": str(repo),
        "FULLMAG_SOURCE_WORKTREE_ID": source_identity["worktree_id"],
        "FULLMAG_SOURCE_COMMIT": "0" * 40,
        "FULLMAG_DOCKER_DEVICE_ACCESS": "cpu",
        "FULLMAG_BACKEND_HOSTNAME": "fullmag-base-build-" + compose_project[:32],
        "FULLMAG_STATE_ROOT": str(run_root / "state"),
        "FULLMAG_HOST_CERTIFICATE": str(run_root / "host-certificate.json"),
        "FULLMAG_WORKSPACE_STATE_ROOT": str(
            Path(str(layout["storage_root"])) / "user-data" / compose_project
        ),
        "FULLMAG_DEVELOPMENT_INPUTS_PATH": f"{control_root}/frontend/development-inputs.json",
        "FULLMAG_FRONTEND_HOST_PORT": str(getattr(args, "port", 3197)),
    }
    log_relative = _control_record_path("development-base-build", compose_project, context_sha256, ".log")
    _docker_live(
        None,
        *_compose_prefix(repo, [repo / COMPOSE_RUNTIME_FILE], compose_project),
        "build", "--pull=false", "--progress=plain", DEVELOPMENT_BASE_SERVICE,
        timeout=4 * 60 * 60,
        environment=build_environment,
        control_repo=repo,
        control_project=compose_project,
        control_relative=_control_relative_from_guest(log_relative),
    )
    base = _validate_development_base(
        base_reference,
        expected_toolchain_id=toolchain_id,
        expected_context_sha256=context_sha256,
    )
    if base.get("toolchain_manifest_sha256") != toolchain_manifest_sha256:
        raise _fail("development base dependency manifest differs from the selected toolchain")
    base["context"] = context_info
    base["toolchain_build_reference"] = toolchain_reference
    base["built"] = True
    base["toolchain_manifest_sha256"] = toolchain_manifest_sha256
    _write_control_json(repo, compose_project,
                        _control_relative_from_guest(_control_record_path(
                            "development-base", compose_project, context_sha256
                        )), {
        "schema": DEVELOPMENT_IMAGE_SCHEMA,
        "kind": "development-base",
        "image_reference": base_reference,
        "image_id": base["image_id"],
        "base_image_id": toolchain_id,
        "toolchain_image_id": toolchain_id,
        "toolchain_manifest_sha256": toolchain_manifest_sha256,
        "toolchain_build_reference": toolchain_reference,
        "context_sha256": context_sha256,
        "context": context_info,
    })
    return base


def _select_source(
    repo: Path, source_root: Path | None, *, admit_linux_mounts: bool = False,
) -> tuple[Path, dict[str, object]]:
    from docker_development_inputs import select_checkout
    from fullmag_storage import initialize_runtime, resolve_layout

    selected = select_checkout(repo, source_root).resolve(strict=True)
    if not selected.is_dir() or selected.is_symlink():
        raise _fail(f"selected source is not a real checkout: {selected}")
    layout = resolve_layout(selected, STORAGE_PROFILE)
    if admit_linux_mounts and os.name != "nt":
        from docker_dev_host import validate_host_path, validate_linux_mounts

        root = validate_host_path(layout["storage_root"], "project storage")
        validate_linux_mounts({
            selected: "source checkout",
            Path(layout["runs_root"]): "DEV run records",
            root / "index": "storage index",
            root / "locks": "storage locks",
            root / ".fullmag-storage.json": "storage marker",
            root / ".initialize.lock": "storage initialization lock",
        })
    initialize_runtime(layout)
    return selected, layout


def _source_git_common_directory(selected: Path) -> Path:
    """Resolve only the Git common directory needed for the readonly bind.

    Source bytes and dirty state are intentionally not captured on the host.
    ``backend_dev start`` observes the mounted checkout inside its trusted
    container immediately before building.
    """

    from docker_backend_inputs import _git_common_directory

    try:
        return _git_common_directory(selected)
    except Exception as error:
        raise _fail(f"selected checkout Git common directory is unavailable: {error}") from error


def _compose_identity(layout: Mapping[str, object]) -> dict[str, str]:
    from docker_compose_identity import compose_project_identity

    return compose_project_identity(layout)


def _compose_identity_environment(layout: Mapping[str, object]) -> dict[str, str]:
    identity = _compose_identity(layout)
    return {
        "FULLMAG_COMPOSE_PROJECT": identity["project_name"],
        "FULLMAG_COMPOSE_NETWORK": identity["network_name"],
        "FULLMAG_SOURCE_PROJECT_ID": identity["project_id"],
        "FULLMAG_SOURCE_WORKTREE_ID": identity["worktree_id"],
        "FULLMAG_SOURCE_CHECKOUT_KIND": identity["checkout_kind"],
    }


def _workspace_state_root(layout: Mapping[str, object], project: str) -> Path:
    """Resolve the durable per-Compose user-data root through the runtime guard."""

    from fullmag_docker_runtime import _workspace_user_data_root

    return _workspace_user_data_root(layout, project, admit_linux_mounts=True)


def _backend_build_state_root(layout: Mapping[str, object], run_root: Path) -> Path:
    """Return the daemon path for backend build scratch state.

    The ``Path`` return type is retained for the existing environment builder;
    this path is never resolved or created on Windows. Compose maps it into the
    backend cache build volume.
    """

    del layout, run_root
    return Path("/build/.fullmag-build-state")


def _new_run_root(layout: Mapping[str, object]) -> tuple[str, Path]:
    from fullmag_storage import validate_path

    # This directory is only the small runtime handoff namespace. All build
    # contexts, compiler state, image metadata, logs and receipts live in
    # named Docker volumes; never allocate a run under ``storage/builds``.
    runtime_root = Path(str(layout["runs_root"]))
    storage_root = Path(str(layout["storage_root"]))
    run_id = uuid.uuid4().hex
    parent = validate_path(runtime_root / "docker-dev", storage_root, "direct Compose runtime root")
    parent.mkdir(parents=True, exist_ok=True)
    root = validate_path(parent / run_id, storage_root, "direct Compose runtime root")
    root.mkdir(mode=0o700)
    return run_id, root


def _direct_recreate_source_root(args: argparse.Namespace) -> Path:
    """Resolve the explicitly reused checkout without initializing storage."""

    source_value = getattr(args, "source_root", None)
    if source_value is None:
        receipt, _ = _read_json(Path(args.run_receipt), "Docker runtime run receipt")
        source_value = receipt.get("frontend_source_root") or receipt.get("source_root")
        if not isinstance(source_value, str) or not source_value:
            raise _fail("Direct development recreate requires the run receipt's source checkout")
    candidate = Path(source_value)
    if candidate.is_symlink():
        raise _fail("Direct development recreate source checkout must not be a reparse point")
    try:
        selected = candidate.resolve(strict=True)
    except OSError as error:
        raise _fail(f"Direct development recreate source checkout is unavailable: {candidate}") from error
    if not selected.is_dir() or selected.is_symlink():
        raise _fail("Direct development recreate source checkout is not a real directory")
    return selected


def _prepare_direct_recreate_backend_start(
    args: argparse.Namespace, repo: Path, *, device_access: str = "gpu",
    gpu_access_policy: str | None = None,
) -> tuple[Path, dict[str, object]]:
    """Validate the old run, then prepare a new live-source generation."""

    from fullmag_docker_runtime import _load_reuse_run, _select_reuse_compose_identity
    from fullmag_storage import resolve_layout

    selected = _direct_recreate_source_root(args)
    layout = resolve_layout(selected, STORAGE_PROFILE)
    reuse = _load_reuse_run(
        layout,
        args.run_receipt,
        project_name=None,
        frontend="dev",
        previous_config_sha256=args.previous_config_sha256,
    )
    if reuse is None or reuse.get("source_root") is None:
        raise _fail("Direct development recreate could not validate the named run")
    if Path(reuse["source_root"]).resolve() != selected:
        raise _fail("Direct development recreate source checkout differs from the reused run")
    source_identity = _compose_identity(layout)
    if reuse.get("project") == source_identity["project_name"]:
        receipt = reuse.get("receipt")
        if not isinstance(receipt, Mapping):
            raise _fail("Direct development recreate has no validated source identity receipt")
        for receipt_field, identity_field in (
            ("source_project_id", "project_id"),
            ("source_worktree_id", "worktree_id"),
            ("source_checkout_kind", "checkout_kind"),
        ):
            if receipt.get(receipt_field) != source_identity[identity_field]:
                raise _fail(
                    "Direct development recreate source identity differs from the reused run: "
                    + receipt_field
                )
    _select_reuse_compose_identity(
        source_identity, source_identity["project_name"], reuse
    )

    direct_args = argparse.Namespace(**vars(args))
    direct_args.source_root = selected
    with _direct_heavy_lock(layout):
        run_id, run_root = _new_run_root(layout)
        backend_start, _ = _backend_start_inputs(
            direct_args,
            run_root=run_root,
            run_id=run_id,
            heavy_lock_held=True,
            device_access=device_access,
            gpu_access_policy=gpu_access_policy,
        )
    return selected, backend_start


def _direct_compose_files(
    repo: Path,
    cache: Mapping[str, object] | None = None,
    *,
    source_mode: str = "archive",
) -> list[Path]:
    if source_mode not in {"archive", "live-shadow-v1"}:
        raise _fail(f"unsupported direct backend source mode: {source_mode}")
    backend_name = COMPOSE_LIVE_BUILD_FILE if source_mode == "live-shadow-v1" else COMPOSE_BUILD_FILE
    backend = repo / backend_name
    runtime = repo / COMPOSE_RUNTIME_FILE
    if backend.is_file() and runtime.is_file():
        # The versioned backend-build overlay is the direct topology.  It is
        # layered over the normal two-service development contract so the
        # builder and runtime share exactly one image/service definition.
        files = [runtime, backend]
    else:
        missing = [str(path) for path in (backend, runtime) if not path.is_file()]
        raise _fail("direct Compose definition is missing: " + ", ".join(missing))
    if cache is not None:
        overlay = cache.get("compose_overlay")
        if overlay is not None:
            raise _fail(
                "backend cache returned a host Compose overlay; named volumes must be declared "
                "by the selected Compose group"
            )
    return files


def _compose_prefix(repo: Path, files: Sequence[Path], project: str = DEFAULT_COMPOSE_PROJECT) -> list[str]:
    arguments: list[str] = [
        "compose", "--project-name", project, "--project-directory", str(repo),
    ]
    for path in files:
        arguments.extend(("-f", str(path)))
    return arguments


def _compose_config(repo: Path, files: Sequence[Path], environment: Mapping[str, str], *,
                    project: str = DEFAULT_COMPOSE_PROJECT) -> dict[str, object]:
    raw = _docker_capture(
        *_compose_prefix(repo, files, project), "config", "--format", "json",
        timeout=120, environment=environment,
    )
    value = _read_json_output(raw, "direct Compose config")
    if not isinstance(value, dict) or not isinstance(value.get("services"), dict):
        raise _fail("direct Compose config has no service map")
    services = value["services"]
    if "backend" not in services or not isinstance(services["backend"], dict):
        raise _fail("direct Compose config has no backend service")
    return value


def _service_tokens(service: Mapping[str, object]) -> list[str]:
    tokens: list[str] = []
    for key in ("entrypoint", "command"):
        value = service.get(key)
        if isinstance(value, str):
            tokens.append(value)
        elif isinstance(value, list):
            tokens.extend(str(item) for item in value)
    return tokens


def _mount_targets(service: Mapping[str, object]) -> set[str]:
    result: set[str] = set()
    volumes = service.get("volumes")
    if not isinstance(volumes, list):
        return result
    for volume in volumes:
        if isinstance(volume, dict) and isinstance(volume.get("target"), str):
            result.add(volume["target"])
        elif isinstance(volume, str):
            target = volume.rsplit(":", 1)[-1].split(":", 1)[0]
            if target.startswith("/"):
                result.add(target)
    return result


def _prepare_override(service: Mapping[str, object], source_mode: str = "archive") -> list[str]:
    tokens = _service_tokens(service)
    if source_mode == "live-shadow-v1":
        expected_tokens = {
            "prepare", "--manifest", "/input/manifest.json", "--source-root",
            "/opt/fullmag/source", "--git-common-root", "/opt/fullmag/source-git",
            "--output", "/opt/fullmag/package", "--build-root", "/build",
        }
        if expected_tokens.issubset(set(tokens)):
            # The live overlay owns the complete worker command.  Keep the
            # host override empty when Compose has resolved that contract.
            mounts = _mount_targets(service)
            if {"/input/manifest.json", "/opt/fullmag/source-git"}.issubset(mounts):
                return []
        return [
            "prepare",
            "--manifest", "/input/manifest.json",
            "--source-root", "/opt/fullmag/source",
            "--git-common-root", "/opt/fullmag/source-git",
            "--output", "/opt/fullmag/package",
            "--build-root", "/build",
        ]
    expected = {"/input/backend-source.tar", "/input/manifest.json"}
    output_targets = {"/output", "/opt/fullmag/package"}
    if "prepare" in tokens and expected.issubset(set(tokens)) and output_targets.intersection(tokens):
        # The versioned compose file owns the worker's positional contract.
        return []
    # docker/all-in-one/backend_dev.py is the current worker implementation.
    # Its flags are intentionally fixed here; callers cannot supply a shell
    # command or alter the CUDA/FEM feature set.
    return [
        "prepare",
        "--source-tar", "/input/backend-source.tar",
        "--manifest", "/input/manifest.json",
        "--output", "/opt/fullmag/package",
        "--build-root", "/build",
    ]


def _validate_runtime_image(reference: str, expected_toolchain_id: str,
                            layout: Mapping[str, object], expected_context_sha256: str | None,
                            expected_base_id: str,
                            expected_label_ids: Sequence[str] = (),
                            expected_backend_context_sha256: str | None = None,
                            expected_runtime_context_sha256: str | None = None,
                            require_receipt: bool = True) -> tuple[str, dict[str, object]]:
    image_id, document = _inspect_image(reference)
    labels = _image_labels(document)
    if labels.get("org.fullmag.runtime") != "docker-all-gpu-v1":
        raise _fail("development image is not a Fullmag all-in-Docker runtime")
    if labels.get("org.fullmag.development") != "source-bind-v1":
        raise _fail("development image is not the source-bind image")
    accepted_label_ids = {expected_toolchain_id}
    accepted_label_ids.update(
        value for value in expected_label_ids
        if isinstance(value, str) and IMAGE_ID_RE.fullmatch(value)
    )
    if labels.get("org.fullmag.toolchain.image-id") not in accepted_label_ids:
        raise _fail("development image toolchain label differs from the admitted base")
    if expected_context_sha256 is not None and labels.get(
            "org.fullmag.direct-development.base-context-sha256",
            labels.get("org.fullmag.direct-development.context-sha256"),
    ) != expected_context_sha256:
        raise _fail("development image base context label differs from the admitted base")
    if expected_backend_context_sha256 is not None and labels.get(
            "org.fullmag.direct-development.backend-context-sha256"
    ) != expected_backend_context_sha256:
        raise _fail("development image backend context label differs from the checkout")
    if expected_runtime_context_sha256 is not None and labels.get(
            "org.fullmag.direct-development.runtime-context-sha256"
    ) != expected_runtime_context_sha256:
        raise _fail("development image runtime context label differs from the checkout")
    _image_file(reference, "/opt/fullmag/backend_dev.py")
    _image_file(reference, "/opt/fullmag/backend_volume_cache_maintenance.py")
    if require_receipt and not labels.get("org.fullmag.direct-development.receipt-schema"):
        raise _fail("development image has no pinned direct-build label")
    return image_id, document


def _runtime_image_reference(args: argparse.Namespace, repo: Path,
                            environment: dict[str, str], run_root: Path,
                            layout: Mapping[str, object],
                            base_info: Mapping[str, object],
                            project: str = DEFAULT_COMPOSE_PROJECT) -> tuple[str, str, dict[str, object], bool]:
    requested = args.image or os.environ.get("FULLMAG_DEV_IMAGE")
    requested = requested or _stable_project_image_reference(project, "runtime")
    toolchain_id = str(base_info["toolchain_image_id"])
    base_id = str(base_info["image_id"])
    base_labels = base_info.get("labels")
    inherited_label = (
        base_labels.get("org.fullmag.toolchain.image-id")
        if isinstance(base_labels, Mapping) else None
    )
    expected_label_ids = (inherited_label,) if isinstance(inherited_label, str) else ()
    context_sha256 = base_info.get("context_sha256")
    context_sha256 = context_sha256 if isinstance(context_sha256, str) else None
    backend_context = _runtime_image_context(repo)
    backend_context_sha256 = str(backend_context["context_sha256"])
    runtime_context_identity = {
        "schema": RUNTIME_IMAGE_CONTEXT_SCHEMA,
        "base_context_sha256": context_sha256,
        "base_image_id": base_id,
        "backend_context_sha256": backend_context_sha256,
        "toolchain_image_id": toolchain_id,
    }
    runtime_context_sha256 = _sha256_bytes(_canonical_json(runtime_context_identity))
    if _image_reference_present(requested):
        try:
            image_id, document = _validate_runtime_image(
                requested, toolchain_id, layout, context_sha256, base_id,
                expected_label_ids,
                backend_context_sha256, runtime_context_sha256,
            )
        except DirectDockerOutcomeUnknown:
            raise
        except DirectDockerError:
            image_id = None
            document = None
        else:
            return requested, image_id, document, False
    image_reference = requested

    build_environment = dict(environment)
    build_environment.update(
        FULLMAG_DEV_IMAGE=image_reference,
        FULLMAG_RELEASE_IMAGE=image_reference,
        FULLMAG_TOOLCHAIN_IMAGE=toolchain_id,
        FULLMAG_TOOLCHAIN_IMAGE_ID=toolchain_id,
        FULLMAG_DEVELOPMENT_BASE_IMAGE=str(base_info["reference"]),
        FULLMAG_DIRECT_DEVELOPMENT_CONTEXT_SCHEMA=RUNTIME_IMAGE_CONTEXT_SCHEMA,
        FULLMAG_DIRECT_DEVELOPMENT_BASE_CONTEXT_SHA256=context_sha256 or "none",
        FULLMAG_DIRECT_DEVELOPMENT_BACKEND_CONTEXT_SHA256=backend_context_sha256,
        FULLMAG_DIRECT_DEVELOPMENT_RUNTIME_CONTEXT_SHA256=runtime_context_sha256,
        FULLMAG_DIRECT_DEVELOPMENT_RECEIPT_SCHEMA=DEVELOPMENT_IMAGE_SCHEMA,
        FULLMAG_BUILD_CONTROL_VOLUME=_control_volume_name(project),
    )
    log_relative = _control_record_path("runtime-image-build", project, runtime_context_sha256, ".log")
    _docker_live(
        None,
        *_compose_prefix(repo, [repo / COMPOSE_RUNTIME_FILE], project),
        "build", "--pull=false", "--progress=plain",
        "--build-arg", "FULLMAG_DIRECT_DEVELOPMENT_CONTEXT_SCHEMA=" + RUNTIME_IMAGE_CONTEXT_SCHEMA,
        "--build-arg", "FULLMAG_DIRECT_DEVELOPMENT_BASE_CONTEXT_SHA256=" + (context_sha256 or "none"),
        "--build-arg", "FULLMAG_DIRECT_DEVELOPMENT_BACKEND_CONTEXT_SHA256=" + backend_context_sha256,
        "--build-arg", "FULLMAG_DIRECT_DEVELOPMENT_RUNTIME_CONTEXT_SHA256=" + runtime_context_sha256,
        "--build-arg", "FULLMAG_DIRECT_DEVELOPMENT_RECEIPT_SCHEMA=" + DEVELOPMENT_IMAGE_SCHEMA,
        "backend",
        timeout=4 * 60 * 60,
        environment=build_environment,
        control_repo=repo,
        control_project=project,
        control_relative=_control_relative_from_guest(log_relative),
    )
    if _runtime_image_context(repo) != backend_context:
        raise _fail("backend image helpers changed while Docker was building; image retained without receipt")
    image_id, document = _validate_runtime_image(
        image_reference, toolchain_id, layout, context_sha256, base_id,
        expected_label_ids,
        backend_context_sha256, runtime_context_sha256,
        require_receipt=True,
    )
    _preflight_dependency_image(image_id)
    metadata = {
        "schema": DEVELOPMENT_IMAGE_SCHEMA,
        "kind": "development-runtime",
        "image_reference": image_reference,
        "image_id": image_id,
        "base_image_id": base_id,
        "toolchain_image_id": toolchain_id,
        "toolchain_manifest_sha256": base_info.get("toolchain_manifest_sha256"),
        "context_sha256": context_sha256,
        "context": base_info.get("context"),
        "backend_context_schema": RUNTIME_IMAGE_CONTEXT_SCHEMA,
        "backend_context_sha256": backend_context_sha256,
        "backend_context": backend_context,
        "runtime_context_sha256": runtime_context_sha256,
        "runtime_context_identity": runtime_context_identity,
    }
    _write_control_json(
        repo,
        project,
        _control_relative_from_guest(_control_record_path(
            "runtime-image", project, runtime_context_sha256
        )),
        metadata,
    )
    return image_reference, image_id, document, True


def _prepare_backend_cache(layout: Mapping[str, object], repo: Path, image_id: str,
                           run_root: Path, selected: Path, toolchain_id: str, *,
                           compose_environment: Mapping[str, str]) -> dict[str, object]:
    """Prepare the v2 Docker-VM named-volume pair and its fixed helper.

    The legacy loop-image adapter remains available to its existing callers.
    Direct Docker development uses this separate v2 identity, so a new cache
    pair is created beside (and never migrates or deletes) any v1 cache.
    """

    from docker_backend_volume_cache import (
        BackendVolumeCacheError,
        VolumeNotFound,
        prepare_ready,
    )

    def volume_docker(*arguments: object) -> str:
        try:
            return _docker_capture(*arguments)
        except DirectDockerError as error:
            # ``ensure_volume_pair`` needs a typed absence so a missing pair
            # can be created while every other inspect failure remains fatal.
            if (len(arguments) >= 3
                    and arguments[0] == "volume"
                    and arguments[1] == "inspect"
                    and any(
                        marker in str(error).lower()
                        for marker in ("no such volume", "volume not found")
                    )):
                raise VolumeNotFound(str(error)) from error
            raise

    project = str(_compose_identity(layout)["project_name"])
    control_volume = _control_volume_name(project)

    def running_consumers() -> tuple[Mapping[str, object], ...]:
        raw_ids = _docker_capture("ps", "--quiet", "--no-trunc", timeout=60)
        ids = tuple(line.strip() for line in raw_ids.splitlines() if line.strip())
        if not ids:
            return ()
        inspected = _read_json_output(
            _docker_capture("inspect", *ids, timeout=60),
            "running Docker cache-consumer inventory",
        )
        if not isinstance(inspected, list):
            raise _fail("running Docker cache-consumer inventory is not a list")
        consumers: list[Mapping[str, object]] = []
        for document in inspected:
            if not isinstance(document, Mapping):
                raise _fail("running Docker cache-consumer inventory is malformed")
            state = document.get("State")
            if not isinstance(state, Mapping):
                raise _fail("running Docker cache-consumer inventory is malformed")
            # A helper of another DEV group that exited after `docker ps` is
            # no longer a consumer, exactly as if it had exited before it.
            if state.get("Running") is not True:
                continue
            consumers.append(document)
        return tuple(consumers)

    def maintenance(profile: Mapping[str, object], overlay: Mapping[str, object]) -> Mapping[str, object]:
        cache_environment = profile.get("environment")
        services = overlay.get("services")
        service = services.get("backend-cache-volume-maintenance") if isinstance(services, Mapping) else None
        service_environment = service.get("environment") if isinstance(service, Mapping) else None
        if not isinstance(cache_environment, Mapping) or not isinstance(service_environment, Mapping):
            raise _fail("backend cache did not return canonical runtime and maintenance environments")
        maintenance_environment = {
            # Compose interpolates unrelated application services as well as
            # this helper. Preserve the complete selected-checkout environment.
            **dict(compose_environment),
            **_compose_identity_environment(layout),
            **{str(key): str(value) for key, value in cache_environment.items()},
            **{str(key): str(value) for key, value in service_environment.items()},
            "FULLMAG_BUILD_CONTROL_VOLUME": control_volume,
            "FULLMAG_BACKEND_CACHE_CONTROL_VOLUME": control_volume,
            "FULLMAG_RUNTIME_IMAGE_ID": image_id,
            "FULLMAG_DEV_IMAGE": image_id,
            "FULLMAG_RELEASE_IMAGE": image_id,
        }
        output = _docker_capture(
            *_compose_prefix(repo, [repo / COMPOSE_RUNTIME_FILE], project),
            "run", "--rm", "--no-deps", "backend-cache-volume-maintenance",
            timeout=180, environment=maintenance_environment,
        )
        value = _read_json_output(output, "backend cache maintenance receipt")
        if not isinstance(value, dict):
            raise _fail("backend cache maintenance returned no JSON receipt")
        return value

    try:
        profile = prepare_ready(
            layout,
            repo,
            image_id,
            run_root,
            volume_docker,
            maintenance,
            source_root=selected,
            toolchain_image=toolchain_id,
            control_volume_name=control_volume,
            active_consumers=running_consumers,
        )
    except BackendVolumeCacheError as error:
        raise _fail(f"backend named-volume cache was not admitted: {error}") from error
    if not isinstance(profile, Mapping) or profile.get("state") != "ready":
        raise _fail("backend named-volume cache did not reach ready state")

    result = dict(profile)
    # The selected Compose file contains the named-volume declarations. Keep
    # the canonical in-memory profile for consumers, but never materialize an
    # overlay YAML on Windows storage.
    result["compose_overlay"] = None
    result["compose_overlay_sha256"] = None
    result["maintenance_compose_overlay"] = None
    result["control_volume_name"] = control_volume
    return result


def _backend_cache_package_root(cache: Mapping[str, object]) -> PurePosixPath:
    """Return the helper-attested daemon package target for the backend.

    The v2 helper owns a named-volume pair and creates both volumes with the
    container UID before Compose is evaluated.  Native Windows Python must
    pass the daemon path through unchanged; deriving a sibling under the run
    root would silently switch the package back to Windows storage.
    """

    package_value = cache.get("package_root")
    mount_value = cache.get("mount_root")
    environment = cache.get("environment")
    if not isinstance(package_value, str):
        raise _fail("backend cache did not return an absolute package_root")
    if not isinstance(mount_value, str):
        raise _fail("backend cache did not return an absolute mount_root")
    try:
        package = PurePosixPath(package_value)
        mount = PurePosixPath(mount_value)
    except (TypeError, ValueError) as error:
        raise _fail("backend cache paths are malformed") from error
    if (not package.is_absolute() or not mount.is_absolute()
            or any(part in {"", ".", ".."} for part in package.parts[1:])
            or any(part in {"", ".", ".."} for part in mount.parts[1:])):
        raise _fail("backend cache did not return safe absolute daemon paths")
    if not isinstance(environment, Mapping):
        raise _fail("backend cache did not return its resolved environment")
    if environment.get("FULLMAG_BACKEND_PACKAGE") != package_value:
        raise _fail("backend cache package environment differs from package_root")
    # v2 deliberately uses two daemon named volumes: the Cargo/build volume
    # is mounted at /build and the runtime package volume at /opt/fullmag/package.
    # They are a pair, not a host-visible ``/build/package`` subtree.  Keep the
    # exact paths here so a Windows path cannot be silently reinterpreted.
    if package != PurePosixPath("/opt/fullmag/package"):
        raise _fail("backend cache package_root is not the v2 daemon package target")
    if mount != PurePosixPath("/build"):
        raise _fail("backend cache mount_root is not the v2 daemon build target")
    return package


def _environment(layout: Mapping[str, object], selected: Path, run_root: Path,
                 source_bundle: Mapping[str, object], package: str | PurePosixPath,
                 image_ref: str,
                 image_id: str, toolchain_id: str, cache: Mapping[str, object],
                 base_reference: str, cargo_profile: str,
                 device_access: str = "gpu",
                 operator_probe_environment: Mapping[str, object] | None = None) -> dict[str, str]:
    if device_access not in DEVICE_ACCESS_CHOICES:
        raise _fail("resolved device access must be cpu or gpu")
    cargo_profile = _validate_cargo_profile(cargo_profile)
    manifest_value = source_bundle.get("manifest_path")
    manifest = Path(str(manifest_value)) if manifest_value is not None else None
    source_mode = str(source_bundle.get("source_mode", "archive"))
    if source_mode not in {"archive", "commit", "snapshot", "live-shadow-v1"}:
        raise _fail(f"unsupported backend source mode: {source_mode}")
    if source_mode != "live-shadow-v1":
        raise _fail("volume-only Docker development requires the live source mode")
    state = run_root / "state"
    state.mkdir(exist_ok=True)
    (run_root / "host-certificate.json").touch(exist_ok=True)
    compose_project = _compose_identity(layout)["project_name"]
    workspace_state_root = _workspace_state_root(layout, compose_project)
    build_state_root = _backend_build_state_root(layout, run_root)
    control_root = _bootstrap_module().CONTROL_ROOT
    provenance_path = f"{control_root}/backend/runtime-provenance.json"
    development_inputs_path = f"{control_root}/frontend/development-inputs.json"
    environment = {
        **_compose_identity_environment(layout),
        "FULLMAG_DEV_IMAGE": image_ref,
        "FULLMAG_RELEASE_IMAGE": image_ref,
        "FULLMAG_RUNTIME_IMAGE_ID": image_id,
        "FULLMAG_TOOLCHAIN_IMAGE": toolchain_id,
        "FULLMAG_TOOLCHAIN_IMAGE_ID": toolchain_id,
        "FULLMAG_BACKEND_CARGO_PROFILE": cargo_profile,
        "FULLMAG_DOCKER_DEVICE_ACCESS": device_access,
        "FULLMAG_SOURCE_ROOT": str(selected),
        "FULLMAG_BACKEND_PACKAGE": str(package),
        "FULLMAG_DEVELOPMENT_BASE_IMAGE": base_reference,
        "FULLMAG_STATE_ROOT": str(state),
        "FULLMAG_HOST_CERTIFICATE": str(run_root / "host-certificate.json"),
        "FULLMAG_PACKAGE_PROVENANCE": provenance_path,
        "FULLMAG_RUNTIME_PROVENANCE": provenance_path,
        "FULLMAG_DEVELOPMENT_INPUTS": development_inputs_path,
        "FULLMAG_DEVELOPMENT_INPUTS_PATH": development_inputs_path,
        "FULLMAG_BACKEND_HOSTNAME": "fullmag-direct-backend-" + run_root.name[:12],
        "FULLMAG_PROJECT_STORAGE_ROOT": str(layout["storage_root"]),
        "FULLMAG_BUILD_ROOT": "/build",
        "FULLMAG_CACHE_ROOT": "/build/cache",
        "FULLMAG_TEMP_ROOT": "/build/tmp",
        "FULLMAG_RUNTIME_ROOT": "/opt/fullmag/package",
        "FULLMAG_WORKSPACE_STATE_ROOT": str(workspace_state_root),
        "FULLMAG_BACKEND_BUILD_STATE_ROOT": str(build_state_root),
        "FULLMAG_CARGO_TARGET_DIR": "/build/workspace/.fullmag-build/cargo-targets/direct",
        "FULLMAG_CARGO_TARGET_ROOT": "/build/workspace/.fullmag-build/cargo-targets",
        "CARGO_TARGET_DIR": "/build/workspace/.fullmag-build/cargo-targets/direct",
    }
    cache_environment = cache.get("environment")
    if isinstance(cache_environment, Mapping):
        environment.update({str(key): str(value) for key, value in cache_environment.items()})
    # Keep the source/package identities after the helper environment so the
    # backend-build overlay cannot accidentally inherit a stale host setting.
    environment.update({
        "FULLMAG_BACKEND_PACKAGE": str(package),
        "FULLMAG_SOURCE_ROOT": str(selected),
        "FULLMAG_RUNTIME_IMAGE_ID": image_id,
        "FULLMAG_TOOLCHAIN_IMAGE_ID": toolchain_id,
        "FULLMAG_BACKEND_CARGO_PROFILE": cargo_profile,
        "FULLMAG_DOCKER_DEVICE_ACCESS": device_access,
        # Reassert the validated roots after cache overlay interpolation so a
        # stale helper environment cannot redirect the build into history.
        "FULLMAG_WORKSPACE_STATE_ROOT": str(workspace_state_root),
        "FULLMAG_BACKEND_BUILD_STATE_ROOT": str(build_state_root),
    })
    # Only allowlisted controls may cross the host -> Compose boundary.
    # The caller captures them once before image/cache preparation.  Never
    # reread the mutable ambient host environment here and never let a cache
    # profile smuggle a stale workload choice into a new run.
    operator_values = _normalize_operator_probe_environment(
        operator_probe_environment
        if operator_probe_environment is not None
        else OPERATOR_PROBE_ENVIRONMENT_DEFAULTS
    )
    for name, value in operator_values.items():
        environment[name] = value
    environment["FULLMAG_OPERATOR_PROBE_ENVIRONMENT_SHA256"] = (
        _operator_probe_environment_sha256(operator_values)
    )
    if manifest is not None:
        environment["FULLMAG_BACKEND_SOURCE_MANIFEST"] = str(manifest)
    git_common = source_bundle.get("git_common_dir")
    if not isinstance(git_common, str) or not git_common:
        raise _fail("live backend source bundle has no Git common directory")
    environment["FULLMAG_SOURCE_GIT_COMMON"] = git_common
    source_commit = source_bundle.get("source_commit")
    if isinstance(source_commit, str) and COMMIT_RE.fullmatch(source_commit):
        environment["FULLMAG_SOURCE_COMMIT"] = source_commit
    return environment


def _validate_prepare_receipt(package: Path, source_bundle: Mapping[str, object],
                              toolchain_id: str,
                              expected_cargo_profile: str) -> tuple[dict[str, object], bytes]:
    receipt_path = package / "backend-build-receipt.json"
    receipt, raw = _read_json(receipt_path, "backend build receipt")
    if receipt.get("schema") != "fullmag.direct-compose.backend-build-receipt.v1":
        raise _fail("backend worker returned an unsupported build receipt schema")
    if receipt.get("state") != "succeeded" or receipt.get("operation") != "direct-compose-build":
        raise _fail("backend worker did not publish a successful direct build receipt")
    expected_cargo_profile = _validate_cargo_profile(expected_cargo_profile)
    build = receipt.get("build")
    if (not isinstance(build, dict)
            or build.get("cargo_profile") != expected_cargo_profile
            or build.get("cargo_target_profile_dir") != expected_cargo_profile):
        raise _fail(
            f"backend build receipt is not a {expected_cargo_profile} cargo profile build"
        )
    source = receipt.get("source")
    if not isinstance(source, dict):
        raise _fail("backend build receipt has no source identity")
    source_mode = str(source_bundle.get("source_mode", "archive"))
    expected_mode = "live-shadow-v1" if source_mode == "live-shadow-v1" else "archive"
    if source.get("source_mode") != expected_mode:
        raise _fail("backend build receipt source mode differs")
    expected_fields = [
        ("source_digest", source_bundle.get("source_digest")),
        ("resolved_commit", source_bundle.get("resolved_commit")),
        ("source_snapshot_sha256", source_bundle.get("source_snapshot_sha256")),
    ]
    if expected_mode == "live-shadow-v1":
        expected_fields.append(("live_manifest_sha256", source_bundle.get("live_manifest_sha256")))
    else:
        expected_fields.append(("source_tar_sha256", source_bundle.get("archive_sha256")))
    for key, expected in expected_fields:
        if source.get(key) != expected:
            raise _fail(f"backend build receipt source identity differs: {key}")
    native = receipt.get("native_source_identity")
    if native != source_bundle.get("native_source_identity"):
        raise _fail("backend build receipt native source identity differs from the source bundle")
    toolchain = receipt.get("toolchain")
    if not isinstance(toolchain, dict) or toolchain.get("image_id") != toolchain_id:
        raise _fail("backend build receipt toolchain image identity differs")
    lanes = receipt.get("execution_lanes")
    if not isinstance(lanes, dict) or set(lanes) != set(REQUIRED_LANES):
        raise _fail("backend build receipt does not attest all four execution lanes")
    if any(not isinstance(lanes[lane], dict) or lanes[lane].get("status") != "compiled"
           for lane in REQUIRED_LANES):
        raise _fail("backend build receipt has an incomplete execution lane")
    return receipt, raw


def _assembly(layout: Mapping[str, object], run_id: str, run_root: Path,
              selected: Path, source_bundle: Mapping[str, object], package: Path,
              image_id: str, toolchain_id: str, prepare_receipt: Mapping[str, object],
              prepare_receipt_bytes: bytes, base_info: Mapping[str, object],
              build_profile: str, expected_cargo_profile: str) -> Path:
    source_mode = str(source_bundle.get("source_mode", "snapshot"))
    live_source = source_mode == "live-shadow-v1"
    expected_cargo_profile = _validate_cargo_profile(expected_cargo_profile)
    if _cargo_profile_for_build(build_profile) != expected_cargo_profile:
        raise _fail("assembly build profile does not match its Cargo profile")
    from fullmag_docker_runtime import REQUIRED_BINARIES
    from fullmag_storage import validate_path

    # Startup helpers are already owned by the immutable runtime image. Keep
    # only their hashes in provenance; copying them to host staging would
    # recreate technical build data outside Docker.
    context = "image-owned:/opt/fullmag"
    helper_hashes = _image_helper_inventory(image_id)
    observed_image_id, runtime_document = _inspect_image(image_id)
    if observed_image_id != image_id:
        raise _fail("runtime image changed while assembling provenance")
    runtime_labels = _image_labels(runtime_document)
    if live_source:
        # The live package is a Docker named-volume path.  Native Windows
        # Python cannot inspect it and must not materialize a host-side copy
        # merely to assemble provenance.  The backend service already
        # attests every published binary in its receipt.
        artifacts = prepare_receipt.get("artifacts")
        if not isinstance(artifacts, list):
            raise _fail("live backend build receipt has no artifact inventory")
        binary_hashes = {
            str(record["path"])[len("bin/"):]: record["sha256"]
            for record in artifacts
            if isinstance(record, Mapping)
            and isinstance(record.get("path"), str)
            and record["path"].startswith("bin/")
            and isinstance(record.get("sha256"), str)
        }
        if set(binary_hashes) != set(REQUIRED_BINARIES):
            raise _fail("live backend build receipt has an incomplete binary inventory")
        package_root = str(package)
        backend_build_receipt = "/opt/fullmag/package/backend-build-receipt.json"
    else:
        binary_hashes = {
            name: _sha256_file(package / "bin" / name, f"backend binary {name}")
            for name in REQUIRED_BINARIES
        }
        if not (package / "_fullmag_core.so").is_file():
            raise _fail("backend package has no _fullmag_core.so")
        package_root = str(validate_path(
            package, Path(str(layout["build_storage_root"])), "backend package"
        ))
        backend_build_receipt = str(package / "backend-build-receipt.json")
    source_commit = str(source_bundle.get("resolved_commit", ""))
    if not COMMIT_RE.fullmatch(source_commit):
        raise _fail("direct source has no canonical commit")
    if not live_source:
        build_receipt = package / "backend-build-receipt.json"
        if _sha256_bytes(prepare_receipt_bytes) != _sha256_file(
                build_receipt, "backend build receipt"):
            raise _fail("backend build receipt changed while assembling provenance")
    build = prepare_receipt.get("build")
    if (not isinstance(build, dict)
            or build.get("cargo_profile") != expected_cargo_profile
            or build.get("cargo_target_profile_dir") != expected_cargo_profile):
        raise _fail("backend build receipt profile changed while assembling provenance")
    assembly = {
        "schema": "fullmag.docker-all-image.v1",
        "state": "succeeded",
        "exit_code": 0,
        "qualification": "NOT VERIFIED",
        "build_kind": "direct-compose",
        "direct_source_provenance": (
            "fullmag.docker-backend-live-source.v1"
            if source_mode == "live-shadow-v1"
            else "fullmag.docker-backend-source.v1"
        ),
        "direct_build_id": run_id,
        "commit": source_commit,
        "source_mode": source_mode,
        "source_root": str(selected),
        "source_digest": str(source_bundle["source_digest"]),
        "source_snapshot_sha256": str(source_bundle["source_snapshot_sha256"]),
        "native_source_identity": source_bundle["native_source_identity"],
        # Keep the final runtime image separate from the immutable toolchain
        # base.  The runtime launcher consumes image_id; base_image is the
        # provenance identity passed as the toolchain image to Compose.
        "image_id": image_id,
        "base_image": toolchain_id,
        "toolchain_image_id": toolchain_id,
        "development_base_image": base_info.get("reference"),
        "development_base_image_id": base_info.get("image_id"),
        "development_base_build_reference": base_info.get("toolchain_build_reference"),
        "toolchain_manifest_sha256": base_info.get("toolchain_manifest_sha256"),
        "development_base_context_sha256": base_info.get("context_sha256"),
        "development_base_context": base_info.get("context"),
        "development_base_labels": base_info.get("labels", {}),
        "runtime_image_labels": runtime_labels,
        "runtime_mode": "development_source_bind",
        "build_profile": build_profile,
        "cargo_profile": build["cargo_profile"],
        "cargo_target_profile_dir": build["cargo_target_profile_dir"],
        "package_root": package_root,
        "binary_hashes": binary_hashes,
        "startup_helper_hashes": helper_hashes,
        "build_receipt_sha256": _sha256_bytes(prepare_receipt_bytes),
        "backend_build_receipt": backend_build_receipt,
        "backend_build_receipt_schema": prepare_receipt.get("schema"),
        "output": str(run_root),
        "context": context,
    }
    if source_mode == "live-shadow-v1":
        assembly["live_manifest_sha256"] = str(source_bundle["live_manifest_sha256"])
        assembly["source_git_common_dir"] = str(source_bundle["git_common_dir"])
    else:
        assembly["source_manifest"] = str(source_bundle["manifest_path"])
        assembly["source_archive"] = {
            "path": str(source_bundle["archive_path"]),
            "manifest_path": str(source_bundle["manifest_path"]),
            "sha256": str(source_bundle["archive_sha256"]),
            "bytes": source_bundle["archive_bytes"],
        }
    if live_source:
        # Keep technical assembly/provenance in the Compose group's control
        # volume.  The host run root remains runtime handoff state only.
        compose_project = _compose_identity(layout)["project_name"]
        control_guest = _control_record_path("live-assembly", compose_project, run_id)
        control_relative = _control_relative_from_guest(control_guest)
        assembly["output"] = control_guest
        _write_control_json(selected, compose_project, control_relative, assembly)
        return Path(control_guest)

    from fullmag_storage import atomic_json
    receipt_path = validate_path(
        run_root / "assembly.json", Path(str(layout["build_storage_root"])),
        "direct assembly receipt",
    )
    atomic_json(receipt_path, assembly)
    # The runtime binds this exact receipt as /opt/fullmag/provenance.json.
    _write_json(run_root / "provenance.json", assembly)
    return receipt_path


def _assert_no_running_fullmag(
    project: str,
    source_identity: Mapping[str, object],
    *,
    owned_control: Mapping[str, object] | None = None,
) -> None:
    """Reject all stale containers/networks for the selected Compose group.

    The historical helper name is retained for callers, but the admission
    fence covers stopped containers and orphaned project networks as well as
    running services.  Compose must never silently replace an old identity.
    """

    if not re.fullmatch(r"[a-z0-9][a-z0-9_-]*", project):
        raise _fail("Invalid Compose project name")
    from docker_compose_identity import compose_network_name, source_labels

    if owned_control is not None:
        required_control_fields = {"name", "image", "volume", "attempt"}
        if (not isinstance(owned_control, Mapping)
                or set(owned_control) not in (required_control_fields, required_control_fields | {"namespace"})):
            raise _fail("Owned build-control identity must contain exactly name, image, volume, and attempt")
        control_name = owned_control["name"]
        control_image = owned_control["image"]
        control_volume = owned_control["volume"]
        control_attempt = owned_control["attempt"]
        control_namespace = owned_control.get("namespace", "")
        if not isinstance(control_namespace, str) or (
                control_namespace and re.fullmatch(r"namespaces/[0-9a-f]{32}", control_namespace) is None):
            raise _fail("Owned build-control namespace is not canonical")
        if (not isinstance(control_attempt, str)
                or re.fullmatch(r"[0-9a-f]{32}", control_attempt) is None
                or not isinstance(control_name, str)
                or control_name != "fullmag-control-" + control_attempt
                or not isinstance(control_image, str)
                or re.fullmatch(r"[^\s]+@sha256:[0-9a-f]{64}|sha256:[0-9a-f]{64}", control_image) is None
                or not isinstance(control_volume, str)
                or re.fullmatch(r"[a-z0-9][a-z0-9_.-]*", control_volume) is None):
            raise _fail("Owned build-control identity is not immutable")

    if not isinstance(source_identity, Mapping):
        raise _fail("Resolved Compose source identity is required for network admission")
    if source_identity.get("project_name") != project:
        raise _fail("Compose source identity does not match the selected project")
    network_name = source_identity.get("network_name")
    if (not isinstance(network_name, str)
            or network_name != compose_network_name(project)):
        raise _fail("Compose source identity has an invalid network name")
    try:
        expected_labels = source_labels(source_identity)
    except (TypeError, ValueError) as error:
        raise _fail(f"Compose source identity labels are invalid: {error}") from error

    container_ids: set[str] = set()
    for label in ("com.docker.compose.project", "org.fullmag.compose.project"):
        raw = _docker_capture(
            "ps", "--all", "--quiet", "--filter", "label=" + label + "=" + project,
            timeout=60,
        )
        container_ids.update(line.strip() for line in raw.splitlines() if line.strip())
    if owned_control is not None and not container_ids:
        raise _fail("Owned build-control helper is no longer present")
    if container_ids:
        ordered = sorted(container_ids)
        if owned_control is None:
            raise _fail(
                "Fullmag Docker containers already exist for project " + project
                + " (running or stopped): " + ", ".join(ordered)
                + "; use managed resume/recovery for this existing group. "
                + "Stopping containers does not remove them or make a fresh up admissible. "
                + "Services, volumes and user data were retained."
            )
        documents = _read_json_output(
            _docker_capture("inspect", *ordered, timeout=60),
            "owned build-control container inspection",
        )
        if not isinstance(documents, list) or len(documents) != len(ordered):
            raise _fail("Owned build-control inspection returned an incomplete document")
        try:
            inspected_ids = {
                document["Id"] for document in documents
                if isinstance(document, Mapping)
                and isinstance(document.get("Id"), str)
                and re.fullmatch(r"[0-9a-f]{64}", document["Id"])
            }
        except (KeyError, TypeError):
            inspected_ids = set()
        if len(inspected_ids) != len(documents):
            raise _fail("Owned build-control inspection did not return full container identities")

        def is_owned_control(document: Mapping[str, object]) -> bool:
            config = document.get("Config")
            state = document.get("State")
            host_config = document.get("HostConfig")
            labels = config.get("Labels") if isinstance(config, Mapping) else None
            mounts = document.get("Mounts")
            if (document.get("Name") not in (control_name, "/" + control_name)
                    or not isinstance(config, Mapping)
                    or config.get("Image") != control_image
                    or not isinstance(state, Mapping)
                    or state.get("Running") is not True
                    or not isinstance(host_config, Mapping)
                    or host_config.get("Runtime") != "runc"
                    or host_config.get("NetworkMode") != "none"
                    or host_config.get("DeviceRequests") not in (None, [])
                    or host_config.get("ReadonlyRootfs") is not True
                    or not isinstance(labels, Mapping)
                    or labels.get("com.docker.compose.project") != project
                    or labels.get("com.docker.compose.service") != "build-control"
                    or any(labels.get(key) != value for key, value in expected_labels.items())
                    or not isinstance(mounts, list)
                    or len(mounts) != (2 if control_namespace else 1)):
                return False
            by_target = {mount.get("Destination"): mount for mount in mounts if isinstance(mount, Mapping)}
            expected_targets = {"/control", "/registry"} if control_namespace else {"/control"}
            if set(by_target) != expected_targets:
                return False
            for destination, mount in by_target.items():
                if (mount.get("Type") != "volume" or mount.get("Name") != control_volume
                        or mount.get("RW") is not (destination == "/control")):
                    return False
            declared = host_config.get("Mounts")
            if not isinstance(declared, list) or len(declared) != len(expected_targets):
                return False
            for mount in declared:
                if not isinstance(mount, Mapping) or mount.get("Target") not in expected_targets:
                    return False
                expected_subpath = control_namespace if mount["Target"] == "/control" else ""
                if (mount.get("Source") != control_volume or mount.get("Type") != "volume"
                        or (mount.get("VolumeOptions") or {}).get("Subpath", "") != expected_subpath):
                    return False
            return True

        matches = [document for document in documents
                   if isinstance(document, Mapping) and is_owned_control(document)]
        if len(matches) != 1 or len(documents) != 1:
            raise _fail(
                "Fullmag project containers include an unadmitted container; "
                "only the exact active build-control helper may be retained"
            )

    network_ids: set[str] = set()
    network_filters = (
        "label=com.docker.compose.project=" + project,
        "label=org.fullmag.compose.project=" + project,
        # Catch a stale/manual network with the deterministic Compose name even
        # if someone stripped its labels; Compose must not replace it silently.
        "name=^" + network_name + "$",
    )
    for network_filter in network_filters:
        raw = _docker_capture(
            "network", "ls", "--quiet", "--filter", network_filter,
            timeout=60,
        )
        network_ids.update(line.strip() for line in raw.splitlines() if line.strip())
    if not network_ids:
        return
    ordered_networks = sorted(network_ids)
    try:
        documents = _read_json_output(
            _docker_capture("network", "inspect", *ordered_networks, timeout=60),
            "Fullmag Compose network inspection",
        )
    except DirectDockerError:
        raise
    if not isinstance(documents, list) or len(documents) != len(ordered_networks):
        raise _fail("Docker network identity inspection returned an incomplete document")
    if len(documents) != 1:
        raise _fail("More than one Fullmag project network matches the selected source")
    names = []
    for document in documents:
        if not isinstance(document, dict):
            raise _fail("Docker network identity inspection returned an invalid document")
        if document.get("Name") != network_name:
            raise _fail("Fullmag network name differs from the selected source checkout")
        if document.get("Driver") != "bridge" or document.get("Scope") != "local":
            raise _fail("Fullmag network driver or scope differs from the selected Compose network")
        containers = document.get("Containers")
        if not isinstance(containers, dict) or containers:
            raise _fail("Fullmag project network has attached containers")
        labels = document.get("Labels")
        if not isinstance(labels, dict):
            raise _fail("Docker network identity labels could not be verified")
        if any(labels.get(key) != value for key, value in expected_labels.items()):
            raise _fail("Docker network source labels do not match the selected checkout")
        if (labels.get("com.docker.compose.project") != project
                or labels.get("com.docker.compose.network") != "fullmag"):
            raise _fail("Docker Compose network ownership labels could not be verified")
        names.append(str(document.get("Name") or document.get("Id") or "<unknown>"))
    # A build may legitimately leave this exact, empty Compose bridge behind.
    # It is safe to reuse only after every identity and ownership field above
    # has matched; any endpoint or foreign label failed closed earlier.
    if names:
        return


def _frozen_source_bundle(manifest_path: Path, layout: Mapping[str, object], selected: Path) -> dict[str, object]:
    """Explicitly resume immutable inputs; later checkout edits are not included."""
    from fullmag_storage import validate_path
    from windows_folder_host import read_owned_regular
    from docker_backend_inputs import (
        ARCHIVE_FILENAME, ARCHIVE_MANIFEST_SCHEMA, CAPTURE_ID_RE, MAX_ARCHIVE_BYTES,
        BackendInputError, _validate_source_manifest,
        _validate_native_identity, _canonical_bytes,
    )
    manifest = validate_path(Path(manifest_path), Path(str(layout["build_storage_root"])),
                             "frozen backend source manifest")
    try:
        def unique_object(pairs):
            value = {}
            for key, item in pairs:
                if key in value:
                    raise ValueError(f"duplicate frozen manifest key: {key}")
                value[key] = item
            return value
        value = json.loads(read_owned_regular(manifest, maximum=64 * 1024 * 1024),
                           object_pairs_hook=unique_object)
        required = {
            "schema", "capture_id", "source_mode", "source_root", "resolved_commit", "source_digest",
            "backend_source_sha256", "source_snapshot_sha256", "native_source_identity", "source_manifest",
            "source_manifest_sha256", "archive_filename", "archive_sha256", "archive_bytes", "created_at",
        }
        if (not isinstance(value, dict) or set(value) != required
                or value.get("schema") != ARCHIVE_MANIFEST_SCHEMA):
            raise ValueError("unsupported frozen source manifest")
        if (not isinstance(value["capture_id"], str)
                or not CAPTURE_ID_RE.fullmatch(value["capture_id"])
                or not isinstance(value["created_at"], str) or not value["created_at"]
                or not isinstance(value["source_root"], str) or not value["source_root"]
                or isinstance(value["archive_bytes"], bool)
                or not isinstance(value["archive_bytes"], int)
                or not 0 < value["archive_bytes"] <= MAX_ARCHIVE_BYTES
                or not isinstance(value["archive_sha256"], str)
                or not SHA256_RE.fullmatch(value["archive_sha256"])):
            raise ValueError("invalid frozen source manifest metadata")
        if Path(value["source_root"]).resolve(strict=True) != selected:
            raise ValueError("frozen source checkout differs from selected live checkout")
        source, _ = _validate_source_manifest(value["source_manifest"])
        _validate_native_identity(value["native_source_identity"], source["resolved_commit"])
        if (value.get("source_digest") != source["source_digest"]
                or value.get("backend_source_sha256") != source["source_digest"]
                or value.get("source_mode") != source["source_mode"]
                or value.get("source_snapshot_sha256") != value["native_source_identity"]["source_snapshot_sha256"]
                or value.get("resolved_commit") != source["resolved_commit"]
                or value.get("source_manifest_sha256") != _sha256_bytes(_canonical_bytes(source))
                or value.get("archive_filename") != ARCHIVE_FILENAME):
            raise ValueError("frozen source manifest identity differs")
        archive = validate_path(manifest.parent / ARCHIVE_FILENAME,
                                Path(str(layout["build_storage_root"])), "frozen backend source archive")
        if (archive.stat().st_size != value.get("archive_bytes")
                or _sha256_file(archive, "frozen source archive") != value.get("archive_sha256")):
            raise ValueError("frozen source archive differs from its manifest")
        return {**value, "archive_path": str(archive), "manifest_path": str(manifest)}
    except (OSError, ValueError, KeyError, TypeError, BackendInputError) as error:
        raise _fail(f"Cannot resume frozen backend inputs: {error}") from error


def _publish_backend_start_manifest(source_manifest: Path, destination: Path) -> str:
    """Publish the mutable run-owned manifest mount used by backend start.

    The capture remains immutable evidence under the build storage root.  A
    stable run-owned copy is mounted by Compose so a controlled backend restart
    can publish a new observation after the old service has drained without
    changing the container's mount target or command.  Once the single-file
    bind mount exists, update its inode in place: ``os.replace`` would leave a
    running Linux container attached to the old inode.
    """

    if source_manifest.is_symlink() or not source_manifest.is_file():
        raise _fail(f"backend source manifest is not a regular file: {source_manifest}")
    data = source_manifest.read_bytes()
    if not data or len(data) > 64 * 1024 * 1024:
        raise _fail("backend source manifest is empty or oversized")
    destination.parent.mkdir(parents=True, exist_ok=True)
    if destination.exists() or destination.is_symlink():
        if destination.is_symlink() or not destination.is_file():
            raise _fail(f"published backend source manifest is not a regular file: {destination}")
        try:
            # The run-owned copy is read-only between observations.  Relax
            # only this file for the bounded writer, then restore the mode
            # before the next Compose publication.
            try:
                destination.chmod(0o600)
            except OSError:
                pass
            try:
                with destination.open("r+b") as stream:
                    stream.seek(0)
                    stream.truncate(0)
                    stream.write(data)
                    stream.flush()
                    os.fsync(stream.fileno())
            finally:
                try:
                    destination.chmod(0o444)
                except OSError:
                    pass
        except OSError as error:
            raise _fail(f"cannot update published backend source manifest in place: {error}") from error
    else:
        temporary = destination.with_name(f".{destination.name}.{uuid.uuid4().hex}.tmp")
        try:
            temporary.write_bytes(data)
            try:
                temporary.chmod(0o444)
            except OSError:
                pass
            os.replace(temporary, destination)
        finally:
            if temporary.exists():
                temporary.unlink()
    if _sha256_file(destination, "published backend source manifest") != _sha256_bytes(data):
        raise _fail("published backend source manifest changed during publication")
    return str(destination)


def _backend_start_inputs(
    args: argparse.Namespace,
    *,
    run_root: Path | None = None,
    run_id: str | None = None,
    heavy_lock_held: bool = False,
    device_access: str = "gpu",
    gpu_access_policy: str | None = None,
) -> tuple[dict[str, object], Path]:
    """Prepare only the inputs for the fixed backend service.

    This phase may build/admit the Docker runtime image and prepare its
    persistent cache, but it never invokes a backend one-shot container or
    captures source bytes.  The backend service receives only readonly source
    and Git binds and performs the fresh source observation/package build in
    its own long-lived container via ``backend_dev start``.
    """

    _require_native_windows()
    if device_access not in DEVICE_ACCESS_CHOICES:
        raise _fail("resolved device access must be cpu or gpu")
    build_profile = getattr(args, "profile", DEFAULT_BUILD_PROFILE)
    if build_profile != DEFAULT_BUILD_PROFILE:
        raise _fail(
            "docker-dev uses the backend-dev profile; release packages use the managed image route"
        )
    if getattr(args, "source_manifest", None) is not None:
        raise _fail(
            "--source-manifest is unsupported by docker-dev's live source service; "
            "use the managed frozen-input route for an immutable source manifest"
        )
    if getattr(args, "include_untracked", None):
        raise _fail(
            "--include-untracked is unsupported by the retired host-receipt direct-development route"
        )
    cargo_profile = _cargo_profile_for_build(build_profile)
    repo = Path(args.repo_root).resolve(strict=True)
    selected, layout = _select_source(repo, getattr(args, "source_root", None))
    compose_identity = _compose_identity(layout)
    compose_project = compose_identity["project_name"]
    control_volume = _control_volume_name(compose_project)
    # Freeze the bounded operator controls before any image, toolchain, cache
    # or Compose preparation.  Every later record and rendered configuration
    # is derived from this exact snapshot; no later host-environment fallback
    # is allowed to change a run's semantics.
    operator_probe_environment = _operator_probe_environment_from_host()
    operator_probe_environment_sha256 = _operator_probe_environment_sha256(
        operator_probe_environment
    )
    control_root = _bootstrap_module().CONTROL_ROOT
    if run_root is None:
        resolved_run_id, resolved_root = _new_run_root(layout)
    else:
        resolved_root = Path(run_root).resolve()
        if not resolved_root.is_absolute() or resolved_root.is_symlink() or not resolved_root.is_dir():
            raise _fail("controlled backend restart requires an existing real run root")
        resolved_run_id = run_id or resolved_root.name
    if not isinstance(resolved_run_id, str) or re.fullmatch(r"[0-9a-f]{32}", resolved_run_id) is None:
        raise _fail("direct backend run ID is not a canonical 32-character value")

    terminal = {
        "schema": "fullmag.direct-compose-backend-start.v1",
        "state": "preparing",
        "run_id": resolved_run_id,
        "source_root": str(selected),
        "run_root": str(resolved_root),
        "queue": "not-used",
        "build_profile": build_profile,
        "cargo_profile": cargo_profile,
        "compose_project": compose_project,
        "operator_probe_environment_schema": OPERATOR_PROBE_ENVIRONMENT_SCHEMA,
        "operator_probe_environment": dict(operator_probe_environment),
        "operator_probe_environment_sha256": operator_probe_environment_sha256,
    }
    terminal_relative = f"{CONTROL_NAMESPACE}/backend-start/{resolved_run_id}.json"
    terminal_path = _control_guest_path(terminal_relative)
    _write_control_json(selected, compose_project, terminal_relative, terminal)

    if heavy_lock_held:
        lock_context = nullcontext()
    else:
        from fullmag_storage import file_lock, validate_path

        storage_root = Path(str(layout["storage_root"]))
        heavy_lock = validate_path(
            storage_root / "locks" / "fullmag-heavy.lock",
            storage_root,
            "direct Docker backend start lock",
        )
        lock_context = file_lock(
            heavy_lock,
            "direct Docker backend start preparation",
            wait_timeout_seconds=120,
        )
    try:
        lock_context.__enter__()
        workspace_state_root = _workspace_state_root(layout, compose_project)
        build_state_root = _backend_build_state_root(layout, resolved_root)
        # Resolve the Git common directory before any runtime image build or
        # Compose interpolation.  The image build context validates this
        # source bind before the long-lived backend service starts.
        git_common = _source_git_common_directory(selected)
        from fullmag_storage import git as storage_git

        build_source_commit = storage_git(selected, "rev-parse", "HEAD")
        if COMMIT_RE.fullmatch(build_source_commit) is None:
            raise _fail("selected checkout has no canonical HEAD commit before image build")
        placeholder_environment = {
            **_compose_identity_environment(layout),
            "FULLMAG_DEV_IMAGE": getattr(args, "image", None)
            or os.environ.get("FULLMAG_DEV_IMAGE")
            or _stable_project_image_reference(compose_project, "runtime"),
            "FULLMAG_RELEASE_IMAGE": getattr(args, "image", None)
            or os.environ.get("FULLMAG_DEV_IMAGE")
            or _stable_project_image_reference(compose_project, "runtime"),
            "FULLMAG_TOOLCHAIN_IMAGE": getattr(args, "toolchain_image", None)
            or os.environ.get("FULLMAG_TOOLCHAIN_IMAGE")
            or _toolchain_image_reference(compose_project),
            "FULLMAG_TOOLCHAIN_IMAGE_ID": getattr(args, "toolchain_image", None)
            or os.environ.get("FULLMAG_TOOLCHAIN_IMAGE_ID", "pending"),
            "FULLMAG_BACKEND_CARGO_PROFILE": cargo_profile,
            "FULLMAG_DOCKER_DEVICE_ACCESS": device_access,
            "FULLMAG_DEVELOPMENT_BASE_IMAGE": os.environ.get(
                "FULLMAG_DEVELOPMENT_BASE_IMAGE",
                _stable_project_image_reference(compose_project, "base"),
            ),
            "FULLMAG_SOURCE_ROOT": str(selected),
            "FULLMAG_SOURCE_GIT_COMMON": str(git_common),
            "FULLMAG_SOURCE_COMMIT": build_source_commit,
            "FULLMAG_BACKEND_PACKAGE": "/opt/fullmag/package",
            "FULLMAG_STATE_ROOT": str(resolved_root / "state"),
            "FULLMAG_WORKSPACE_STATE_ROOT": str(workspace_state_root),
            "FULLMAG_PROJECT_STORAGE_ROOT": str(layout["storage_root"]),
            "FULLMAG_BUILD_ROOT": "/build",
            "FULLMAG_CACHE_ROOT": "/build/cache",
            "FULLMAG_RUNTIME_ROOT": "/opt/fullmag/package",
            "FULLMAG_BACKEND_BUILD_STATE_ROOT": str(build_state_root),
            "FULLMAG_HOST_CERTIFICATE": str(resolved_root / "host-certificate.json"),
            "FULLMAG_PACKAGE_PROVENANCE": f"{control_root}/backend/runtime-provenance.json",
            "FULLMAG_RUNTIME_PROVENANCE": f"{control_root}/backend/runtime-provenance.json",
            "FULLMAG_DEVELOPMENT_INPUTS": f"{control_root}/frontend/development-inputs.json",
            "FULLMAG_DEVELOPMENT_INPUTS_PATH": f"{control_root}/frontend/development-inputs.json",
            "FULLMAG_BUILD_CONTROL_VOLUME": control_volume,
            "FULLMAG_BACKEND_HOSTNAME": "fullmag-direct-backend-" + resolved_run_id[:12],
            "FULLMAG_MIXED_P1_DEVICE": operator_probe_environment["FULLMAG_MIXED_P1_DEVICE"],
            "FULLMAG_ARTIFACT_FIELD_STORAGE": operator_probe_environment["FULLMAG_ARTIFACT_FIELD_STORAGE"],
            "FULLMAG_OPERATOR_PROBE_ENVIRONMENT_SHA256": operator_probe_environment_sha256,
        }

        base_info = _ensure_development_base(args, selected, layout, resolved_root)
        terminal.update(
            development_base_image=base_info["reference"],
            development_base_image_id=base_info["image_id"],
            toolchain_image_id=base_info["toolchain_image_id"],
            toolchain_manifest_sha256=base_info["toolchain_manifest_sha256"],
            development_base_context_sha256=base_info.get("context_sha256"),
        )
        _write_control_json(selected, compose_project, terminal_relative, terminal)
        placeholder_environment["FULLMAG_DEVELOPMENT_BASE_IMAGE"] = str(base_info["reference"])
        placeholder_environment["FULLMAG_TOOLCHAIN_IMAGE"] = str(base_info["toolchain_image_id"])
        placeholder_environment["FULLMAG_TOOLCHAIN_IMAGE_ID"] = str(base_info["toolchain_image_id"])
        image_ref, image_id, _image_document, image_built = _runtime_image_reference(
            args, selected, placeholder_environment, resolved_root, layout, base_info,
            compose_project,
        )
        toolchain_id = str(base_info["toolchain_image_id"])
        helper_hashes = _image_helper_inventory(image_id)
        helper_relative = f"{CONTROL_NAMESPACE}/backend-start/{resolved_run_id}-helpers.json"
        helper_context = _control_guest_path(helper_relative)
        _write_control_json(selected, compose_project, helper_relative, {
            "schema": "fullmag.docker-dev.startup-helper-inventory.v1",
            "image_id": image_id,
            "helpers": helper_hashes,
        })
        device_access = _verify_docker_gpu_access(
            device_access, gpu_access_policy, image_id, compose_project
        )

        source_commit = storage_git(selected, "rev-parse", "HEAD")
        if COMMIT_RE.fullmatch(source_commit) is None:
            raise _fail("selected checkout has no canonical HEAD commit")
        source_for_environment = {
            "source_mode": "live-shadow-v1",
            "source_commit": source_commit,
            "git_common_dir": str(git_common),
        }
        cache = _prepare_backend_cache(
            layout, selected, image_id, resolved_root, selected, toolchain_id,
            compose_environment=placeholder_environment,
        )
        package = _backend_cache_package_root(cache)
        # ``package`` is a daemon-side /mnt path supplied by the cache helper;
        # native Windows Python cannot inspect it.  The fixed backend service
        # owns the attempt fence and publishes a fresh receipt after its
        # in-container source scan.  Do not read or hash a guessed host path.
        previous_receipt_sha256 = None
        environment = _environment(
            layout, selected, resolved_root, source_for_environment,
            package, image_ref, image_id, toolchain_id, cache,
            str(base_info["reference"]), cargo_profile, device_access,
            operator_probe_environment=operator_probe_environment,
        )
        # No backend package or source snapshot is built/captured in this host
        # preparation phase.  The service observes the live readonly mounts on
        # every start, including an ordinary Docker Desktop restart.
        environment["FULLMAG_SOURCE_GIT_COMMON"] = str(git_common)
        environment["FULLMAG_SOURCE_COMMIT"] = source_commit
        files = [selected / COMPOSE_RUNTIME_FILE]
        if device_access == "gpu":
            gpu_overlay = selected / "compose.dev.gpu.yaml"
            if gpu_overlay.is_symlink() or not gpu_overlay.is_file():
                raise _fail("GPU development Compose overlay is missing")
            files.append(gpu_overlay)
        config = _compose_config(selected, files, environment, project=compose_project)
        services = config.get("services", {})
        if not isinstance(services, Mapping) or set(services) != {"backend", "frontend"}:
            raise _fail("direct development Compose must contain exactly backend and frontend services")
        backend_service = services.get("backend")
        if not isinstance(backend_service, dict):
            raise _fail("direct development Compose backend service is malformed")
        tokens = _service_tokens(backend_service)
        if "start" not in tokens or "backend_dev.py" not in " ".join(tokens):
            raise _fail("direct development backend service does not own the typed start operation")

        inputs = {
            "schema": BACKEND_START_INPUTS_SCHEMA,
            "state": "ready",
            "run_id": resolved_run_id,
            "compose_project": compose_project,
            "source_project_id": compose_identity["project_id"],
            "source_worktree_id": compose_identity["worktree_id"],
            "source_checkout_kind": compose_identity["checkout_kind"],
            "source_root": str(selected),
            "source_mode": "live-shadow-v1",
            "source_commit": source_commit,
            "git_common_dir": str(git_common),
            "image_reference": image_ref,
            "image_id": image_id,
            "toolchain_image_id": toolchain_id,
            "toolchain_manifest_sha256": base_info["toolchain_manifest_sha256"],
            "development_base_image": str(base_info["reference"]),
            "development_base_image_id": base_info["image_id"],
            "build_profile": build_profile,
            "cargo_profile": cargo_profile,
            "device_access": device_access,
            "gpu_preflight": "PASS" if device_access == "gpu" else "NOT_REQUIRED",
            "package_root": str(package),
            "provenance_path": f"{control_root}/backend/runtime-provenance.json",
            "host_certificate": str(resolved_root / "host-certificate.json"),
            "helper_context": helper_context,
            "startup_helper_hashes": helper_hashes,
            "backend_cache": dict(cache),
            "runtime_image_built": image_built,
            "backend_start_receipt": str(terminal_path),
            "previous_backend_build_receipt_sha256": previous_receipt_sha256,
            "operator_probe_environment_schema": OPERATOR_PROBE_ENVIRONMENT_SCHEMA,
            "operator_probe_environment": dict(operator_probe_environment),
            "operator_probe_environment_sha256": operator_probe_environment_sha256,
            "backend_start_inputs": "pending",
        }
        inputs_relative = f"{CONTROL_NAMESPACE}/backend-start/{resolved_run_id}-inputs.json"
        inputs_path = _control_guest_path(inputs_relative)
        inputs["backend_start_inputs"] = inputs_path
        input_bytes = (
            json.dumps(inputs, ensure_ascii=True, indent=2, sort_keys=True) + "\n"
        ).encode("utf-8")
        _write_control(selected, compose_project, inputs_relative, input_bytes)
        input_sha256 = _sha256_bytes(input_bytes)
        # The serialized record is hashed before this handoff-only field is
        # attached. Runtime validation receives the same digest without a
        # second host-file read.
        inputs["backend_start_inputs_sha256"] = input_sha256
        terminal.update(
            state="ready",
            device_access=device_access,
            gpu_preflight="PASS" if device_access == "gpu" else "NOT_REQUIRED",
            backend_start_inputs=inputs_path,
            backend_start_inputs_sha256=input_sha256,
            image_id=image_id,
            image_reference=image_ref,
            toolchain_image_id=toolchain_id,
            runtime_image_built=image_built,
            backend_cache_receipt=cache.get("receipt_path"),
            operator_probe_environment_schema=OPERATOR_PROBE_ENVIRONMENT_SCHEMA,
            operator_probe_environment=dict(operator_probe_environment),
            operator_probe_environment_sha256=operator_probe_environment_sha256,
        )
        _write_control_json(selected, compose_project, terminal_relative, terminal)
        return inputs, resolved_root
    except Exception as error:
        terminal.update(
            state=("outcome_unknown_resources_retained"
                   if isinstance(error, DirectDockerOutcomeUnknown)
                   else "failed_resources_retained"),
            exit_code=2,
            error=str(error),
        )
        try:
            _write_control_json(selected, compose_project, terminal_relative, terminal)
        except Exception:
            pass
        raise
    finally:
        if not heavy_lock_held:
            lock_context.__exit__(None, None, None)


def _direct_heavy_lock(layout: Mapping[str, object]):
    """Return the Windows lease for backend-start preparation only."""

    from fullmag_storage import file_lock, validate_path

    storage_root = Path(str(layout["storage_root"]))
    lock = validate_path(
        storage_root / "locks" / "fullmag-heavy.lock",
        storage_root,
        "direct Docker backend start lock",
    )
    return file_lock(
        lock,
        "direct Docker backend start preparation",
        wait_timeout_seconds=120,
    )


def build(args: argparse.Namespace) -> None:
    """Explicit dev alias for the fixed two-service backend build gate.

    The backend package is built by the long-lived Compose backend service;
    this command never starts a one-shot backend container or copies a package
    through the host. It leaves the fixed frontend/backend services running,
    matching the up command so the backend receipt and runtime remain observable.
    """

    if getattr(args, "profile", DEFAULT_BUILD_PROFILE) != DEFAULT_BUILD_PROFILE:
        raise _fail(
            "docker-dev build only supports the fixed backend-dev service; "
            "release packages use the managed image route"
        )
    up(args)


def up(args: argparse.Namespace) -> None:
    import fullmag_storage as storage
    from docker_dev_up import ensure_up
    from docker_build_control import BuildControlError
    try:
        ensure_up(args)
    except (BuildControlError, storage.StorageError, ValueError, OSError, subprocess.SubprocessError) as error:
        raise _fail(str(error)) from error


def _refresh_workspace_archive(repo_root: Path, source_root: Path) -> None:
    if sys.platform != "linux":
        return
    from docker_result_archive import ensure_workspace_archive

    try:
        repo = repo_root.resolve(strict=True)
        _, layout = _select_source(repo, source_root, admit_linux_mounts=True)
        project = _compose_identity(layout)["project_name"]
        ensure_workspace_archive(
            repo, Path(str(layout["storage_root"])), _workspace_state_root(layout, project), project
        )
    except (OSError, RuntimeError, ValueError, subprocess.SubprocessError) as error:
        print(f"Fullmag results archive: {error}", file=sys.stderr)


def recreate(args: argparse.Namespace) -> None:
    """Recreate one named run, optionally promoting its Compose project."""
    _require_native_windows()
    repo = Path(args.repo_root).resolve(strict=True)
    from fullmag_docker_runtime import start

    direct_development = bool(getattr(args, "direct_development", False))
    if direct_development:
        raise _fail("Host-receipt DEV recreation is retired; use a Docker-volume attempt and docker-dev-resume")
    if args.assembly_receipt is None:
        raise _fail(
            "recreate requires --assembly-receipt unless --direct-development is selected"
        )

    # No build or latest-run lookup is allowed here.  The runtime validates the
    # receipt, owner marker, source checkout, config CAS and package receipt
    # before it mutates the explicitly named run namespace.
    start_kwargs = {
        "frontend": "dev",
        "source_root": args.source_root,
        "startup_script": args.script,
        "project_name": None,
        "compose_template": repo / COMPOSE_RUNTIME_FILE,
        "run_receipt": args.run_receipt,
        "previous_config_sha256": args.previous_config_sha256,
        "migrate_compose_project": getattr(args, "migrate_compose_project", False),
    }
    if getattr(args, "gpu_access", "auto") != "auto":
        raise _fail("--gpu-access is supported only with --direct-development")
    recovery_authorization = getattr(args, "recover_idle_failure", None)
    if recovery_authorization is not None:
        start_kwargs["recovery_authorization"] = recovery_authorization
    start(repo, args.assembly_receipt, args.port, **start_kwargs)


_MCP_GRANT_OPAQUE_OPTIONS: dict[str, frozenset[str]] = {
    "mcp-grant-preview": frozenset({
        "--session-id",
        "--session-id-b64",
        "--principal-id",
        "--permissions",
    }),
    "mcp-grant-issue": frozenset({
        "--session-id",
        "--session-id-b64",
        "--principal-id",
        "--expected-api-instance-id",
        "--expected-session-epoch",
        "--expected-session-epoch-b64",
        "--expected-request-scope-epoch",
        "--expected-request-scope-epoch-b64",
        "--preview-id",
        "--permissions",
    }),
    "mcp-grant-revoke": frozenset({
        "--grant-id",
    }),
}


def _normalize_mcp_grant_argv(
    argv: Sequence[str],
    *,
    subparsers: Mapping[str, argparse.ArgumentParser],
) -> list[str]:
    """Bind leading-`-` opaque/base64url values to their preceding MCP grant flag.

    Direct CLI callers may pass `--preview-id -P9_demo` as two tokens; standard
    argparse mistakes `-P9_demo` for an option flag and exits 2. Values that
    match a known option flag of the selected subcommand are intentionally left
    unmerged so missing option arguments still fail closed with exit 2.
    """
    raw = list(argv)
    idx = 0
    while idx < len(raw):
        tok = raw[idx]
        if tok == "--repo-root":
            idx += 2
        elif tok.startswith("--repo-root="):
            idx += 1
        elif tok in {"-h", "--help"}:
            return raw
        else:
            break
    if idx >= len(raw):
        return raw
    action = raw[idx]
    opaque_opts = _MCP_GRANT_OPAQUE_OPTIONS.get(action)
    subparser = subparsers.get(action)
    if opaque_opts is None or subparser is None:
        return raw
    known_opts = frozenset(subparser._option_string_actions.keys())
    out = list(raw[: idx + 1])
    i = idx + 1
    while i < len(raw):
        tok = raw[i]
        if tok == "--":
            out.extend(raw[i:])
            break
        if tok in opaque_opts and i + 1 < len(raw):
            nxt = raw[i + 1]
            nxt_opt = nxt.split("=", 1)[0]
            if nxt.startswith("-") and nxt != "--" and nxt_opt not in known_opts:
                out.append(f"{tok}={nxt}")
                i += 2
                continue
        out.append(tok)
        i += 1
    return out


class _DockerDevArgumentParser(argparse.ArgumentParser):
    def __init__(self, *args, **kwargs):
        super().__init__(*args, **kwargs)
        self._mcp_subparsers: dict[str, argparse.ArgumentParser] = {}

    def parse_args(self, args=None, namespace=None):
        raw = sys.argv[1:] if args is None else list(args)
        normalized = _normalize_mcp_grant_argv(raw, subparsers=self._mcp_subparsers)
        return super().parse_args(normalized, namespace=namespace)


def _parser() -> argparse.ArgumentParser:
    parser = _DockerDevArgumentParser(description=__doc__)
    parser.add_argument("--repo-root", type=Path, default=_repo_default(),
                        help="main Fullmag checkout used for storage and Compose definitions")
    subparsers = parser.add_subparsers(dest="action", required=True)
    empty_quarantine = subparsers.add_parser(
        "quarantine-empty-stopped",
        help="quarantine one empty session after an abrupt stop; preserve old evidence and never replay activation",
    )
    empty_quarantine.add_argument("--source-root", type=Path, required=True)
    empty_quarantine.add_argument("--activation", required=True)
    empty_quarantine.add_argument("--recovery-id", required=True)
    empty_quarantine.add_argument("--apply", action="store_true", help="commit after exact stopped-namespace and empty-store proofs; default is dry-run")
    cold_quarantine = subparsers.add_parser(
        "quarantine-failed-bootstrap",
        help="cold quarantine a stopped terminal snapshot; preserve old owner, leases and active marker",
    )
    cold_quarantine.add_argument("--source-root", type=Path, required=True)
    cold_quarantine.add_argument("--operation-attempt", required=True)
    cold_quarantine.add_argument("--recovery-id", required=True)
    cold_quarantine.add_argument("--apply", action="store_true")
    cold_quarantine.add_argument("--expected-plan-sha256")
    failed_diag_quarantine = subparsers.add_parser(
        "quarantine-failed-diagnostic",
        help="cold quarantine a stopped failed-diagnostic empty-store namespace; preserve old records and user data",
    )
    failed_diag_quarantine.add_argument("--source-root", type=Path, required=True)
    failed_diag_quarantine.add_argument("--attempt", required=True)
    failed_diag_quarantine.add_argument("--config-sha256", required=True)
    failed_diag_quarantine.add_argument("--recovery-id", required=True)
    failed_diag_quarantine.add_argument("--apply", action="store_true")
    failed_diag_quarantine.add_argument("--expected-plan-sha256")
    completed_cache = subparsers.add_parser(
        "reconcile-completed-cache",
        help="reconcile one omitted private package volume after completed worktree retirement",
    )
    completed_cache.add_argument("--registry", type=Path, required=True)
    completed_cache.add_argument("--volume", required=True)
    completed_cache.add_argument("--recovery-id", required=True)
    completed_cache.add_argument("--apply", action="store_true")
    completed_cache.add_argument("--expected-plan-sha256")
    offline_reconcile = subparsers.add_parser(
        "reconcile-offline-volume",
        help="repair one stopped terminal-owner control lease while preserving sessions and unknown activation evidence",
    )
    offline_reconcile.add_argument("--source-root", type=Path, required=True)
    offline_reconcile.add_argument("--attempt", required=True)
    offline_reconcile.add_argument("--config-sha256", required=True)
    offline_reconcile.add_argument("--operation-attempt", required=True)
    offline_reconcile.add_argument("--port", type=int, required=True)
    offline_reconcile.add_argument("--stopped-ready-owner", action="store_true",
                                   help="explicit lease-only recovery of a stopped historical Ready owner")
    offline_reconcile.add_argument("--apply", action="store_true")
    offline_reconcile.add_argument("--expected-plan-sha256")
    reattest = subparsers.add_parser("reattest-host-device-volume", help="explicitly reattest a stopped WSL group's renumbered host device")
    reattest.add_argument("--source-root", type=Path, required=True)
    reattest.add_argument("--attempt", required=True)
    reattest.add_argument("--config-sha256", required=True)
    reattest.add_argument("--certificate-sha256", required=True)
    reattest.add_argument("--expected-host-device", type=int, required=True)
    reattest.add_argument("--apply", action="store_true")
    reattest.add_argument("--interrupted-iteration", help="exact absent helper iteration to reconcile after an abrupt host stop")
    observe_start = subparsers.add_parser(
        "observe-pending-development", help="Observe an interrupted Linux GUI start under its original live lease")
    observe_start.add_argument("--source-root", type=Path, required=True)
    observe_start.add_argument("--port", type=int, required=True)
    for pin in ("attempt", "config-sha256", "receipt-sha256", "helper-container-id"):
        observe_start.add_argument("--" + pin, required=True)
    observe_start.add_argument("--apply", action="store_true")
    resume_parser = subparsers.add_parser("resume-volume", help="Observe one exact retained volume DEV start without restarting backend")
    resume_parser.add_argument("--attempt", required=True)
    resume_parser.add_argument("--config-sha256", required=True)
    resume_parser.add_argument("--source-root", type=Path, required=True)
    resume_parser.add_argument("--port", type=int, required=True)
    resume_parser.add_argument("--restart-backend", action="store_true", help="Start the retained stopped backend; never stop an active service")
    resume_parser.add_argument("--build-for-recovery", help="Pinned control-volume request; build behind the closed storage gate without serving")
    resume_parser.add_argument("--build-for-recovery-sha256", help="SHA-256 of the exact recovery build request")
    resume_parser.add_argument("--prestart-reconciliation", help="Exact confirmed prestart iteration UUID")
    resume_parser.add_argument("--prestart-reconciliation-sha256", help="SHA-256 of its terminal receipt")
    activate_parser = subparsers.add_parser(
        "activate-script",
        help="activate one Python script in the already-running retained backend",
    )
    activate_parser.add_argument("--attempt", required=True)
    activate_parser.add_argument("--config-sha256", required=True)
    activate_parser.add_argument("--source-root", type=Path, required=True)
    activate_parser.add_argument("--script", type=Path, required=True)
    activate_parser.add_argument(
        "--request-id",
        help="optional stable request fence; default is fresh for each explicit invocation",
    )
    activate_parser.add_argument(
        "--solver-profile", action="store_true",
        help="enable the bounded accepted FEM solver profile for this activation",
    )
    activate_parser.add_argument(
        "--cuda-trace", action="store_true",
        help="enable the bounded accepted FEM CUDA activity trace for this activation",
    )
    script_parser = subparsers.add_parser(
        "script",
        help=(
            "run one script in the foreground in the exactly validated DEV group; "
            "attempt and configuration pins are discovered from control receipts"
        ),
    )
    script_parser.add_argument("--script", type=Path, required=True)
    script_parser.add_argument(
        "--source-root", type=Path,
        help="optional registered checkout override; otherwise use the current selected worktree",
    )
    script_parser.add_argument(
        "--port", type=int,
        help="optional frontend port override; conflicting defaults fail closed",
    )
    script_parser.add_argument("--request-id", help="optional stable request fence")
    script_parser.add_argument(
        "--headless", action="store_true",
        help="require the retained explicit headless group with its frontend stopped",
    )
    frontend_refresh = subparsers.add_parser("refresh-frontend-volume", help="Replace only the pinned frontend metadata generation")
    frontend_refresh.add_argument("--attempt", required=True)
    frontend_refresh.add_argument("--config-sha256", required=True)
    frontend_refresh.add_argument("--source-root", type=Path, required=True)
    frontend_refresh.add_argument("--port", type=int, required=True)
    frontend_refresh.add_argument("--frontend-frozen-resume")
    frontend_refresh.add_argument("--frontend-frozen-resume-sha256")
    run_script_parser = subparsers.add_parser(
        "run-script",
        help="run one script in the managed DEV group and observe its result; keep API/frontend running",
    )
    run_script_parser.add_argument("--script", type=Path, required=True)
    run_script_parser.add_argument("--source-root", type=Path)
    run_script_parser.add_argument("--port", type=int)
    run_script_parser.add_argument("--request-id")
    run_script_parser.add_argument("--activation-timeout-seconds", type=int,
                                   help="wait for the original startup POST for at most 10800 seconds")
    run_script_parser.add_argument(
        "--solver-profile", action="store_true",
        help="enable the bounded accepted FEM solver profile for this run",
    )
    run_script_parser.add_argument(
        "--cuda-trace", action="store_true",
        help="enable the bounded accepted FEM CUDA activity trace for this run",
    )
    run_script_parser.add_argument("--attempt")
    run_script_parser.add_argument("--config-sha256")
    run_script_parser.add_argument(
        "--headless", action="store_true",
        help="require the retained explicit headless group with its frontend stopped",
    )
    run_script_parser.add_argument(
        "--timeout-seconds", type=float, default=None,
        help="optional observation deadline; expiration does not cancel or replay the script",
    )
    maintenance = subparsers.add_parser("maintain-cache", help="retain current/direct rollback and bound shared packages in the pinned healthy group")
    maintenance.add_argument("--attempt", required=True)
    maintenance.add_argument("--config-sha256", required=True)
    maintenance.add_argument("--source-root", type=Path, required=True)
    maintenance.add_argument("--initialize-only", action="store_true",
                             help="prepare maintenance metadata in the existing store without collecting any cache")
    maintenance.add_argument("--max-shared-entries", type=int, default=8)
    maintenance.add_argument("--max-shared-bytes", type=int, default=64 * 1024**3)
    trial = subparsers.add_parser("measure-package", help="measure a private copy under the pinned DEV group lease")
    trial.add_argument("--attempt", required=True)
    trial.add_argument("--config-sha256", required=True)
    trial.add_argument("--source-root", type=Path, required=True)
    trial.add_argument("--checkout-probe", action="store_true",
                       help="pin the selected checkout's three QA measurement modules in the retained backend")
    trial.add_argument("--profile", required=True, choices=("baseline-v1", "candidate-zlib-v1"))
    idle_restart = subparsers.add_parser("restart-idle-volume", help="Restart the pinned healthy backend only while no session is active")
    idle_restart.add_argument("--attempt", required=True)
    idle_restart.add_argument("--config-sha256", required=True)
    idle_restart.add_argument("--source-root", type=Path, required=True)
    idle_restart.add_argument("--port", type=int, required=True)
    idle_restart.add_argument("--saved-authoring-checkpoint")
    idle_restart.add_argument("--saved-authoring-checkpoint-sha256")
    idle_restart.add_argument("--stop-only", action="store_true", help="Drain and stop the pinned backend without restarting it")
    idle_restart.add_argument("--preview-fenced-idle", action="store_true",
                              help="authenticate the fenced idle stop without signalling services")
    idle_restart.add_argument(
        "--fenced-idle-pins", nargs=6,
        metavar=("DEV_SHA", "ITERATION", "ITERATION_SHA", "PROCESS_SHA", "FENCE_SHA", "NATIVE_CONFIG_SHA"),
        help="stop-only: authenticate a live idle native owner after the API fenced admissions",
    )
    idle_restart.add_argument(
        "--capture-terminal-observation", action="store_true",
        help="capture native evidence for a completed or failed run during a managed stop-only drain",
    )
    idle_restart.add_argument("--quiesce-api", action="store_true",
                              help="with native capture stop-only: close only the exact pinned API before native inspection")
    idle_restart.add_argument("--capture-native-terminal", action="store_true",
                              help="stop-only: preserve stale public Running after exact native all-Succeeded inspection")
    idle_restart.add_argument("--capture-prelaunch-failure", action="store_true",
                              help="stop-only with --quiesce-api: preserve one exact released prelaunch-failed Study run for offline archival")
    idle_restart.add_argument(
        "--allow-prepared-session", action="store_true",
        help="allow graceful drain with never-started manual Studies, including held queue entries after a terminal task; retain accepted inputs and never release Solve",
    )
    resources = subparsers.add_parser(
        "increase-resources", help="increase a pinned pre-API backend's budget without restarting its build"
    )
    resources.add_argument("--source-root", type=Path, required=True)
    resources.add_argument("--attempt", required=True)
    resources.add_argument("--backend-container-id", required=True)
    resources.add_argument("--backend-memory-gib", type=int, required=True)
    resources.add_argument("--backend-cpus", type=int, required=True)
    resources.add_argument("--apply", action="store_true", help="apply the displayed increase; default previews without changing limits")
    pre_api_stop = subparsers.add_parser(
        "stop-pre-api-start", help="checkpoint and stop an owned historical rollback reader before API"
    )
    pre_api_stop.add_argument("--source-root", type=Path, required=True)
    pre_api_stop.add_argument("--attempt", required=True)
    pre_api_stop.add_argument("--backend-container-id", required=True)
    pre_api_mode = pre_api_stop.add_mutually_exclusive_group()
    pre_api_mode.add_argument("--apply", action="store_true")
    pre_api_mode.add_argument("--finalize", action="store_true", help="observe and finalize an existing stopped intent; never repeat the signal")
    pre_api_mode.add_argument("--resume-unissued", action="store_true", help="resume a held pre-API start only after proving there is no intent or publisher")
    capture_checkpoint = subparsers.add_parser(
        "checkpoint-pre-api-failure",
        help=("record an already stopped capture-only or exact native host-init failure "
              "without replaying its held run"),
    )
    capture_checkpoint.add_argument("--source-root", type=Path, required=True)
    capture_checkpoint.add_argument("--attempt", required=True)
    capture_checkpoint.add_argument("--backend-container-id", required=True)
    stop_unadmitted = subparsers.add_parser(
        "stop-unadmitted",
        help=(
            "stop one pinned pre-admission startup rejection after proving that "
            "no run or host reservation was admitted"
        ),
    )
    stop_unadmitted.add_argument("--attempt", required=True)
    stop_unadmitted.add_argument("--config-sha256", required=True)
    stop_unadmitted.add_argument("--source-root", type=Path, required=True)
    stop_unadmitted.add_argument("--backend-container-id", required=True)
    stop_unadmitted.add_argument("--frontend-container-id", required=True)
    stop_unadmitted.add_argument("--image-id", required=True)
    stop_unadmitted.add_argument("--failure-marker-sha256", required=True)
    stop_unadmitted.add_argument("--process-receipt-sha256", required=True)
    stop_unadmitted.add_argument("--source-sha256", required=True)
    stop_unadmitted.add_argument("--request-id", required=True)
    stop_unadmitted.add_argument("--session-id", required=True)
    for name, description in (
        ("stop-empty-api-abort-volume", "preview or stop an empty ownerless API abort"),
        ("stop-scheduler-timeout-volume", "preview or stop a fenced scheduler timeout before its first Ready"),
    ):
        stop_empty = subparsers.add_parser(name, help=description)
        stop_empty.add_argument("--attempt", required=True)
        stop_empty.add_argument("--config-sha256", required=True)
        stop_empty.add_argument("--source-root", type=Path, required=True)
        stop_empty.add_argument("--port", type=int, required=True)
        stop_mode = stop_empty.add_mutually_exclusive_group(required=True)
        stop_mode.add_argument("--preview", action="store_true")
        stop_mode.add_argument("--apply", action="store_true")
        if name == "stop-scheduler-timeout-volume":
            stop_empty.add_argument("--initial-sample-writer-resume", metavar="RESUME_ATTEMPT",
                                    help="select only an initial ledger writer conflict with this frontend-only resume")
            stop_mode.add_argument("--confirm-stopped", metavar="STOP_ATTEMPT",
                                   help="confirm a stopped pair under its original lease without sending a signal")
        stop_empty.add_argument("--expected-plan-sha256")
    cache_retry = subparsers.add_parser(
        "confirm-retired-cache-timeout",
        help="confirm a pre-Compose cache write timeout following a verified scheduler retirement",
    )
    cache_retry.add_argument("--source-root", required=True, type=Path)
    cache_retry.add_argument("--attempt", required=True)
    cache_retry.add_argument("--receipt-sha256", required=True)
    cache_retry.add_argument("--archive-sha256", required=True)
    cache_mode = cache_retry.add_mutually_exclusive_group(required=True)
    cache_mode.add_argument("--preview", action="store_true")
    cache_mode.add_argument("--apply", action="store_true")
    cache_retry.add_argument("--expected-plan-sha256")
    stop_diagnostic = subparsers.add_parser(
        "stop-diagnostic-volume",
        help="stop one pinned backend that retains only its failed-owner diagnostic API",
    )
    stop_diagnostic.add_argument("--attempt", required=True)
    stop_diagnostic.add_argument("--config-sha256", required=True)
    stop_diagnostic.add_argument("--source-root", type=Path, required=True)
    stop_diagnostic.add_argument("--port", type=int, required=True)
    stop_diagnostic.add_argument("--preview", action="store_true")
    stop_diagnostic.add_argument("--apply", action="store_true",
                                 help="apply the pinned held FEM study plan under its original lease")
    stop_diagnostic.add_argument("--reconcile-startup-stop-attempt",
                                 help="observe and complete one retained startup-recovery stop without sending a signal")
    stop_diagnostic.add_argument("--startup-recovery", action="store_true",
                                 help="stop only the fenced API of an initial failed container-recovery startup")
    stop_diagnostic.add_argument("--expected-plan-sha256",
                                 help="apply the exact successful startup-recovery or held FEM study preview plan")
    stop_diagnostic.add_argument(
        "--resume-attempt",
        help="exact successful retained resume attempt that pins the current backend start time",
    )
    stop_diagnostic.add_argument(
        "--iteration-attempt",
        help="exact successful retained idle-restart iteration that pins the current backend start time; mutually exclusive with --resume-attempt",
    )
    stop_diagnostic.add_argument(
        "--reconcile-read-attempt",
        help="reconcile one exact preflight control-read timeout before beginning a new stop attempt",
    )
    stop_diagnostic.add_argument(
        "--pending-activation",
        help="close one exact unreleased preparation after native owner failure; permits only subsequent fresh-state archival",
    )
    stop_diagnostic.add_argument(
        "--catalog-failure", action="store_true",
        help="drain a Ready runtime after an exact unreleased startup catalog failure; requires --pending-activation and fresh-state archival",
    )
    stop_diagnostic.add_argument(
        "--held-fem-study", action="store_true",
        help="archive a blocked relax/eigenmodes study after an owner-bound sample expired before preparation launch",
    )
    stop_diagnostic.add_argument(
        "--cancelled-before-spawn", action="store_true",
        help="archive a failed FEM scheduler after authenticated manual cancellation before preparation launch",
    )
    stop_diagnostic.add_argument("--held-read-helper",
        help="full ID of the never-started control reader for this development's group-ledger.json, if retained")
    stop_held = subparsers.add_parser(
        "stop-held-retirement-volume",
        help="preview a pinned diagnostic backend drain; apply requires an explicit UI-reset acknowledgement and plan digest",
    )
    stop_held.add_argument("--attempt", required=True)
    stop_held.add_argument("--iteration-attempt", required=True)
    stop_held.add_argument("--activation-attempt", required=True)
    stop_held.add_argument("--config-sha256", required=True)
    stop_held.add_argument("--source-root", type=Path, required=True)
    stop_held.add_argument("--port", type=int, required=True)
    stop_held.add_argument("--apply", action="store_true")
    stop_held.add_argument("--allow-ui-reset", action="store_true")
    stop_held.add_argument("--expected-plan-sha256")
    cancelled_activation = subparsers.add_parser(
        "recover-cancelled-activation",
        help="preview archival recovery of one cancelled preparation and its retained activation lease",
    )
    cancelled_activation.add_argument("--attempt", required=True)
    cancelled_activation.add_argument("--iteration-attempt", required=True)
    cancelled_activation.add_argument(
        "--runtime-phase",
        choices=("iteration", "resume", "initial-development"),
        default="iteration",
        help="select the retained terminal; initial-development requires both attempt pins to match",
    )
    cancelled_activation.add_argument("--activation-attempt", required=True)
    cancelled_activation.add_argument("--config-sha256", required=True)
    cancelled_activation.add_argument("--source-root", type=Path, required=True)
    cancelled_activation.add_argument("--port", type=int, required=True)
    cancelled_activation.add_argument(
        "--preparation-kind",
        choices=("failed-external", "in-process-fdm"),
        default="failed-external",
        help="select the exact preparation evidence contract; defaults to the legacy failed-external path",
    )
    cancelled_activation.add_argument("--apply", action="store_true")
    cancelled_activation.add_argument("--expected-plan-sha256")
    cancelled_activation.add_argument(
        "--previous-recovery-sha256",
        help="explicitly rotate the exact archived prior recovery (SHA-256 of its raw current bytes)",
    )
    preowner_probe = subparsers.add_parser(
        'stop-preowner-probe-volume',
        help='preview or gracefully stop an empty API after a pre-owner GPU probe failure',
    )
    probe_origin = preowner_probe.add_mutually_exclusive_group(required=True)
    probe_origin.add_argument('--resume-attempt')
    probe_origin.add_argument('--iteration-attempt')
    for option in ('attempt', 'config-sha256', 'source-root', 'image-id'):
        preowner_probe.add_argument('--' + option, required=True)
    preowner_probe.add_argument('--port', type=int, required=True)
    preowner_probe.add_argument('--apply', action='store_true')
    preowner_probe.add_argument('--expected-plan-sha256')
    preowner_policy = subparsers.add_parser(
        "stop-preowner-policy-volume",
        help="preview or gracefully stop the exact startup-only diagnostic group after a refused budget",
    )
    for option in ("attempt", "config-sha256", "source-root", "backend-container-id", "image-id"):
        preowner_policy.add_argument("--" + option, required=True)
    preowner_policy.add_argument("--apply", action="store_true")
    preowner_policy.add_argument("--expected-plan-sha256")
    preowner_policy.add_argument(
        "--variant", choices=("legacy", "cold-memory-increase-restore-stored-budget", "cold-resume-restore-stored-budget",
                              "cold-recreate-restore-stored-budget", "post-drain-foreign-writer"), default="legacy")
    preowner_policy.add_argument("--writer-owner-sha256", help="Exact bytes of the retired supervisor's private ledger writer")
    preowner_policy.add_argument("--resume-attempt", help="exact failed resume for the resumed stored-budget variant")
    preowner_policy.add_argument("--recreate-attempt", help="completed recreate bridging the historical drain")
    preowner_policy.add_argument("--drain-attempt", help="exact historical successful idle-drain iteration")
    preowner_policy.add_argument("--continue-intent-sha256", help="observe and finalize this exact interrupted intent without signalling again")
    preowner_policy.add_argument("--terminal-observation-proof", dest="proof_path")
    preowner_policy.add_argument("--terminal-observation-proof-sha256", dest="proof_sha256")
    stop_bootstrap = subparsers.add_parser(
        "stop-bootstrap-volume",
        help="stop one pinned backend retaining only its exact pre-owner startup-fenced diagnostic API",
    )
    stop_bootstrap.add_argument("--attempt", required=True)
    stop_bootstrap.add_argument("--config-sha256", required=True)
    stop_bootstrap.add_argument("--resume-attempt")
    stop_bootstrap.add_argument("--development-terminal-sha256")
    stop_bootstrap.add_argument("--process-receipt-sha256")
    stop_bootstrap.add_argument("--stop-frontend", action="store_true")
    stop_bootstrap.add_argument("--source-root", type=Path, required=True)
    stop_bootstrap.add_argument("--port", type=int, required=True)
    stop_bootstrap_frontend = subparsers.add_parser(
        "stop-bootstrap-frontend-volume",
        help="Qualify and stop the exact frontend after a preserved diagnostic bootstrap stop",
    )
    stop_bootstrap_frontend.add_argument("--attempt", required=True)
    stop_bootstrap_frontend.add_argument("--config-sha256", required=True)
    stop_bootstrap_frontend.add_argument("--source-root", type=Path, required=True)
    stop_bootstrap_frontend.add_argument("--port", type=int, required=True)
    stop_bootstrap_frontend.add_argument("--bootstrap-stop-attempt", required=True)
    stop_bootstrap_frontend.add_argument("--bootstrap-stop-sha256", required=True)
    stop_bootstrap_frontend.add_argument("--historical-namespace-proof",
                                        help="immutable control-relative historical namespace absence proof")
    stop_bootstrap_frontend.add_argument("--historical-namespace-proof-sha256",
                                        help="exact raw SHA-256 of the historical namespace proof")
    stop_bootstrap_frontend.add_argument("--apply", action="store_true")
    stop_bootstrap_frontend.add_argument("--expected-plan-sha256")
    recreate_volume = subparsers.add_parser("recreate-volume", help="Replace exact stopped-backend DEV services while retaining Docker caches")
    recreate_volume.add_argument("--retire-only", action="store_true", help="archive a drained group or an explicitly verified pre-Ready scheduler stop without starting replacements")
    recreate_volume.add_argument("--attempt", required=True)
    recreate_volume.add_argument("--config-sha256", required=True)
    recreate_volume.add_argument("--source-root", type=Path, required=True)
    recreate_volume.add_argument("--port", type=int, required=True)
    recreate_volume.add_argument('--prepared-quarantine-sha256',
                                 help='exact prepared quarantine digest; permits fresh archival only after native cancellation')
    recreate_volume.add_argument("--readonly-result-archive-request")
    recreate_volume.add_argument("--readonly-result-archive-request-sha256")
    recreate_volume.add_argument("--native-contract", action="append", default=None,
                                 choices=("fem-demag-poisson", "fem-cuda-activity-trace",
                                          "fem-cuda-pgbb-reuse", "fem-cuda-rk-guard",
                                          "fem-cpu-pgbb-reuse", "fem-cuda-object-average", "fem-cpu-threads",
                                          "fem-cpu-nonlinear", "fem-gpu-nonlinear", "llg-cpu-cuda",
                                          "fem-cuda-bb-exchange-mass", "fem-cuda-mapped-exchange", "fem-k0-modal-gpu-adapter-scale", "fem-cuda-oersted-vector-potential",
                                          "fem-cudss-poisson-budget", "fdm-distributed-demag-fft", "cpu-mpi"),
                                 help="require an allowlisted native contract before publishing the replacement backend package")
    recreate_volume.add_argument(
        "--helper-source-root", type=Path,
        help="durable clean infrastructure checkout used only for managed runtime helpers",
    )
    recreate_volume.add_argument(
        "--helper-source-commit",
        help="full commit pin for --helper-source-root",
    )
    recreate_volume.add_argument(
        "--migrate-host-capacity", action="store_true",
        help="explicitly migrate quiescent shared host capacity when rendering the replacement services",
    )
    recreate_volume.add_argument(
        "--resume-recreation",
        metavar="OPERATION_UUID",
        help="resume only the exact succeeded recreate-services operation after its app containers were removed",
    )
    recreate_volume.add_argument(
        "--include-untracked",
        action="append",
        default=None,
        help="pin the complete exact-file allowlist for the recreated services; repeat for additional files",
    )
    recreate_volume.add_argument(
        "--recovery-authorization",
        type=str,
        help=(
            "opaque POSIX reference to the explicit managed control-volume "
            "authorization for one stopped container namespace recovery; the "
            "reference is passed unchanged to the volume-only recovery wrapper "
            "and is never resolved as a host path"
        ),
    )
    recreate_volume.add_argument("--recovery-network-failure-attempt",
                                 help="exact reconciled failure of this same-store recovery bridge")
    recreate_volume.add_argument("--recovery-network-failure-sha256",
                                 help="SHA-256 of that confirmed network failure terminal")
    recreate_volume.add_argument("--failed-terminal-start-sha256", help="Pin one unpublished terminal restore after a completed removal")
    recreate_volume.add_argument("--completed-recreation-attempt", help="Continue this exact succeeded removal without repeating rm")
    recreate_volume.add_argument("--completed-recreation-sha256", help="SHA-256 of the completed removal terminal receipt")
    recreate_volume.add_argument("--drained-successor-proof", help="Exact control-volume proof of a later successful managed drain")
    recreate_volume.add_argument("--drained-successor-proof-sha256", help="SHA-256 of the exact drained-successor proof")
    recreate_volume.add_argument("--pending-recovery-successor", help="Exact control-volume published v6 successor binding")
    recreate_volume.add_argument("--pending-recovery-successor-sha256", help="SHA-256 of the published v6 successor binding")
    recreate_volume.add_argument("--terminal-observation-proof", help="Exact private control-volume proof of one terminal observation")
    recreate_volume.add_argument("--terminal-observation-proof-sha256", help="SHA-256 of the exact terminal observation proof")
    recreate_volume.add_argument("--scheduler-timeout-stop", help="Fresh archive only: exact pre-Ready scheduler stop attempt")
    recreate_volume.add_argument("--scheduler-timeout-stop-sha256", help="SHA-256 of that exact raw stop terminal receipt")
    recreate_volume.add_argument("--initial-sample-writer-resume", metavar="RESUME_ATTEMPT",
                                 help="archive only the corresponding initial ledger writer conflict stop")
    recreate_volume.add_argument("--held-fem-study-plan-sha256", help="original accepted FEM study stop plan for fresh retirement")
    recreate_volume.add_argument("--pending-namespace-read",
        help="full ID of the original never-started control namespace reader for the pinned fresh retirement")
    recreate_volume.add_argument("--empty-api-abort-stop", help="Fresh-state only: exact successful ownerless API-abort stop attempt")
    recreate_volume.add_argument("--empty-api-abort-stop-sha256", help="SHA-256 of that exact raw stop terminal receipt")
    recreate_volume.add_argument("--native-terminal-stop", help="Fresh-state only: exact native-terminal stop attempt")
    recreate_volume.add_argument("--native-terminal-stop-sha256", help="SHA-256 of the exact native-terminal stop terminal receipt")
    recreate_volume.add_argument("--prelaunch-failure-stop", help="Fresh-state only: exact prelaunch-failure stop attempt")
    recreate_volume.add_argument("--prelaunch-failure-stop-sha256", help="SHA-256 of the exact prelaunch-failure stop terminal receipt")
    recreate_volume.add_argument("--terminal-observation-stop", help="Exact stop-only attempt containing the terminal observation capture")
    recreate_volume.add_argument("--drained-writer-stop-sha256", help="Exact stopped diagnostic journal for a fresh archive of a post-drain private ledger writer")
    recreate_volume.add_argument("--abandoned-diagnostic-proof", help="Exact control-volume proof of a stopped, abandoned diagnostic guest; fresh state only")
    recreate_volume.add_argument("--abandoned-diagnostic-proof-sha256", help="SHA-256 of the abandoned diagnostic proof")
    recreate_volume.add_argument(
        "--offline-reconciliation", metavar="OPERATION_TOKEN",
        help="consume the exact completed offline control repair without replaying its old operation",
    )
    recreate_volume.add_argument("--lost-state-stop", metavar="ATTEMPT@SHA256",
                                 help="Fresh Linux master only: bind the exact successful diagnostic-stop terminal when host state is lost")
    recreate_volume.add_argument("--fresh-state", action="store_true", help="Preserve the previous session and archive its runtime state before starting an empty session")
    recreate_volume.add_argument("--fresh-storage-root", type=Path,
                                 help="One-time root for this fresh replacement start; configure FULLMAG_PROJECT_STORAGE_ROOT in the main checkout or environment for later starts")
    recreate_volume.set_defaults(profile="dev", image=None, toolchain_image=None, source_manifest=None,
                                 include_untracked=None, script=None)

    interrupted_archive = subparsers.add_parser(
        "resume-interrupted-fresh-archive",
        help="finish one exact outcome-unknown fresh-state archive without stopping or starting services",
    )
    interrupted_archive.add_argument("--prior-attempt", required=True)
    interrupted_archive.add_argument("--config-sha256", required=True)
    interrupted_archive.add_argument("--source-root", type=Path, required=True)
    interrupted_archive.add_argument("--recreation-attempt", required=True)
    interrupted_archive.add_argument("--unknown-receipt-sha256", required=True)
    interrupted_archive.add_argument("--helper-container-id", required=True)
    interrupted_archive.add_argument("--helper-image", required=True)
    interrupted_archive.add_argument("--engine-id", required=True)
    interrupted_archive.add_argument("--expected-plan-sha256")
    interrupted_archive.add_argument("--apply", action="store_true")
    interrupted_archive.add_argument('--prepared-quarantine-sha256')
    interrupted_archive.add_argument('--prepared-archive-terminal-sha256')

    cancel_unclaimed = subparsers.add_parser(
        "cancel-unclaimed-volume",
        help=(
            "cancel one explicitly named accepted/queued task through a one-shot "
            "managed backend maintenance start; never start its API or solver"
        ),
    )
    cancel_unclaimed.add_argument("--attempt", required=True,
                                  help="exact retained development attempt to replace")
    cancel_unclaimed.add_argument('--prepared-quarantine-sha256',
                                  help='explicit exact prepared-unclaimed stop quarantine digest')
    cancellation_resume = cancel_unclaimed.add_mutually_exclusive_group()
    cancellation_resume.add_argument(
        "--resume-maintenance-attempt",
        metavar="OPERATION_UUID",
        help=(
            "resume only the exact failed-confirmed pre-start maintenance attempt "
            "after its pinned old services are already absent"
        ),
    )
    cancel_unclaimed.add_argument(
        "--resume-backend-image-id",
        help=("explicit immutable backend image ID from the current verified same-group "
              "image receipt; valid only with --resume-maintenance-attempt"),
    )
    cancellation_resume.add_argument(
        "--resume-native-failure-attempt",
        metavar="OPERATION_UUID",
        help=(
            "continue only the exact failed native cancellation start after proving "
            "its cancellation intent was not published"
        ),
    )
    cancel_unclaimed.add_argument(
        "--failed-backend-container-id",
        help="full backend container ID from the exact failed native maintenance attempt",
    )
    cancel_unclaimed.add_argument("--config-sha256", required=True,
                                  help="canonical SHA-256 of that attempt's retained Compose document")
    cancel_unclaimed.add_argument("--source-root", type=Path, required=True,
                                  help="exact registered checkout mounted by the retained group")
    cancel_unclaimed.add_argument("--port", type=int, required=True,
                                  help="explicit retained frontend loopback port")
    cancel_unclaimed.add_argument("--request-id", required=True,
                                  help="canonical UUID used as the durable task-cancellation ID")
    cancel_unclaimed.add_argument("--run-id", required=True,
                                  help="exact accepted run containing the unclaimed task")
    cancel_unclaimed.add_argument("--task-id", required=True,
                                  help="exact Accepted or Queued task to cancel")
    cancel_unclaimed.add_argument("--reason", required=True,
                                  help="bounded durable reason for this explicit cancellation")
    cancel_unclaimed.add_argument(
        "--include-untracked", action="append", default=None,
        help="include one exact untracked source file in the managed backend build; repeat as needed",
    )
    cancel_unclaimed.set_defaults(
        profile="dev", image=None, toolchain_image=None, source_manifest=None,
        include_untracked=None, script=None, fresh_state=False,
        migrate_host_capacity=False,
    )

    recover_cancelled = subparsers.add_parser(
        "recover-cancelled-volume",
        help=(
            "recover one retained Unknown runtime after a typed unclaimed-task cancellation; "
            "never replay the cancelled task"
        ),
    )
    recover_cancelled.add_argument("--attempt", required=True,
                                   help="successful managed cancellation attempt UUID")
    recover_cancelled.add_argument("--cancellation-terminal-sha256", required=True,
                                   help="raw SHA-256 of that exact successful terminal receipt")
    recover_cancelled.add_argument("--request-id", required=True,
                                   help="canonical UUID of the completed cancellation request")
    recover_cancelled.add_argument("--source-root", type=Path, required=True,
                                   help="exact registered checkout mounted by the retained group")
    recover_cancelled.add_argument("--port", type=int, required=True,
                                   help="explicit retained frontend loopback port")
    recover_cancelled.add_argument(
        "--include-untracked", action="append", default=None,
        help="include one exact untracked source file in the managed backend build; repeat as needed",
    )

    for name in ("build", "up"):
        command = subparsers.add_parser(name, help=(
            "start the fixed backend and frontend services; backend builds in-place"
            if name == "build" else "build and start backend plus frontend"
        ))
        command.add_argument("--source-root", type=Path,
                             help="registered checkout/worktree mounted live by both services")
        command.add_argument("--readonly-result-archive-request")
        command.add_argument("--readonly-result-archive-request-sha256")
        command.add_argument("--native-contract", action="append", default=None,
                             choices=("fem-demag-poisson", "fem-cuda-activity-trace",
                                          "fem-cuda-pgbb-reuse", "fem-cuda-rk-guard",
                                          "fem-cpu-pgbb-reuse", "fem-cuda-object-average", "fem-cpu-threads",
                                          "fem-cpu-nonlinear", "fem-gpu-nonlinear", "llg-cpu-cuda",
                                          "fem-cuda-bb-exchange-mass", "fem-cuda-mapped-exchange", "fem-k0-modal-gpu-adapter-scale", "fem-cuda-oersted-vector-potential",
                                          "fem-cudss-poisson-budget", "fdm-distributed-demag-fft", "cpu-mpi"),
                             help="qualify the package with this native contract before API startup")
        command.add_argument(
            "--profile", choices=sorted(BUILD_PROFILE_TO_CARGO_PROFILE),
            default=DEFAULT_BUILD_PROFILE,
            help="backend build profile: dev (Cargo backend-dev) or release",
        )
        command.add_argument("--image", help="existing/buildable development image/tag; default: FULLMAG_DEV_IMAGE or fullmag/fullmag-dev:local")
        command.add_argument("--toolchain-image", help="immutable toolchain image ID/tag; default: image label or configured value")
        command.add_argument(
            "--gpu-access", choices=sorted(GPU_ACCESS_CHOICES),
            default=os.environ.get("FULLMAG_GPU_ACCESS", "auto"),
            help="device access policy: auto, required, or disabled",
        )
        command.add_argument("--source-manifest", type=Path,
                             help="unsupported compatibility flag: live docker-dev does not consume frozen source manifests")
        command.add_argument(
            "--include-untracked",
            action="append",
            default=None,
            help=(
                "include this exact relative, regular untracked file in live source; "
                "repeat for additional files"
            ),
        )
        command.add_argument("--port", type=int, default=None,
                             help="loopback frontend port (up only)")
        command.add_argument("--network-subnet",
                             help="explicit unused RFC1918 IPv4 subnet for this DEV bridge; verify host routes first")
        command.add_argument(
            "--mcp-profile",
            choices=("off", "observer.v1"),
            default="off",
            help="opt-in MCP observer profile for this DEV group (default: off)",
        )
        command.add_argument(
            "--mcp-wire-profile",
            choices=("modern-2026", "dual-legacy-2025"),
            default="modern-2026",
            help="opt-in MCP wire protocol profile under observer.v1 (default: modern-2026; dual-legacy-2025 enables explicit 2025-11-25/2025-06-18 initialize)",
        )
        command.add_argument("--script", "--startup-script", dest="script", type=Path,
                             help="optional simulation script, relative to the selected checkout or absolute inside it (up only)")
        if name == "up":
            command.add_argument(
                "--headless", action="store_true",
                help="start the backend without starting the retained frontend service",
            )
            command.add_argument(
                "--cuda-trace", action="store_true",
                help="enable the bounded accepted FEM CUDA activity trace for the startup script",
            )
        command.add_argument(
            "--migrate-host-capacity", action="store_true",
            help="explicitly migrate quiescent shared host capacity when rendering new services",
        )
        if name == "build":
            command.set_defaults(script=None)
    codegen_parser = subparsers.add_parser(
        "codegen-openapi",
        help=(
            "run OpenAPI and TypeScript codegen through the already-running "
            "backend/frontend services of the selected Compose group"
        ),
    )
    codegen_parser.add_argument(
        "--source-root", type=Path,
        help="registered checkout/worktree mounted by the running services",
    )
    mcp_check_parser = subparsers.add_parser(
        "mcp-check",
        help=(
            "run one closed MCP verification case (P00-P20) inside the selected "
            "Compose group with technical reports stored only in Docker volumes"
        ),
    )
    mcp_check_parser.add_argument(
        "--source-root", type=Path, required=True,
        help="registered checkout/worktree owned by this Compose group",
    )
    mcp_check_parser.add_argument(
        "--case", required=True,
        help="closed MCP verification case identifier (P00-P20)",
    )
    mcp_check_parser.add_argument(
        "--expected-project", default=None,
        help="optional explicit Compose project pin to reject foreign groups",
    )
    mcp_check_parser.add_argument(
        "--lifecycle-mode",
        choices=("auto", "pre-api", "quiescent-running", "offline"),
        default="auto",
        help="controlled backend lifecycle mode (never autonomously starts or restarts services)",
    )
    mcp_grant_preview_parser = subparsers.add_parser(
        "mcp-grant-preview",
        help="preview an observer.v1 grant binding for one live session in the selected DEV group",
    )
    mcp_grant_preview_parser.add_argument("--source-root", type=Path, required=True)
    mcp_preview_session = mcp_grant_preview_parser.add_mutually_exclusive_group(required=True)
    mcp_preview_session.add_argument("--session-id", default=None)
    mcp_preview_session.add_argument("--session-id-b64", default=None)
    mcp_grant_preview_parser.add_argument("--principal-id", default=None)
    mcp_grant_preview_parser.add_argument("--ttl-seconds", type=int, default=None)
    mcp_grant_preview_parser.add_argument("--permissions", default=None)
    mcp_grant_preview_parser.add_argument("--expected-project", default=None)

    mcp_grant_issue_parser = subparsers.add_parser(
        "mcp-grant-issue",
        help="issue a scoped observer.v1 grant and deliver its one-shot bearer token to a 0600 file or private fd",
    )
    mcp_grant_issue_parser.add_argument("--source-root", type=Path, required=True)
    mcp_issue_session = mcp_grant_issue_parser.add_mutually_exclusive_group(required=True)
    mcp_issue_session.add_argument("--session-id", default=None)
    mcp_issue_session.add_argument("--session-id-b64", default=None)
    mcp_grant_issue_parser.add_argument("--principal-id", required=True)
    mcp_grant_issue_parser.add_argument("--expected-api-instance-id", required=True)
    mcp_issue_sepoch = mcp_grant_issue_parser.add_mutually_exclusive_group(required=True)
    mcp_issue_sepoch.add_argument("--expected-session-epoch", default=None)
    mcp_issue_sepoch.add_argument("--expected-session-epoch-b64", default=None)
    mcp_issue_rscope = mcp_grant_issue_parser.add_mutually_exclusive_group(required=True)
    mcp_issue_rscope.add_argument("--expected-request-scope-epoch", default=None)
    mcp_issue_rscope.add_argument("--expected-request-scope-epoch-b64", default=None)
    mcp_grant_issue_parser.add_argument("--preview-id", default=None)
    mcp_grant_issue_parser.add_argument("--ttl-seconds", type=int, default=None)
    mcp_grant_issue_parser.add_argument("--permissions", default=None)
    mcp_grant_issue_parser.add_argument("--expected-project", default=None)
    mcp_grant_issue_out = mcp_grant_issue_parser.add_mutually_exclusive_group(required=True)
    mcp_grant_issue_out.add_argument("--token-out-file", type=Path, default=None)
    mcp_grant_issue_out.add_argument("--token-out-fd", type=int, default=None)

    mcp_grant_list_parser = subparsers.add_parser(
        "mcp-grant-list",
        help="list active observer.v1 grant metadata (never secrets) for the selected DEV group",
    )
    mcp_grant_list_parser.add_argument("--source-root", type=Path, required=True)
    mcp_grant_list_parser.add_argument("--expected-project", default=None)

    mcp_grant_revoke_parser = subparsers.add_parser(
        "mcp-grant-revoke",
        help="revoke one observer.v1 grant or all grants for the selected DEV group",
    )
    mcp_grant_revoke_parser.add_argument("--source-root", type=Path, required=True)
    mcp_grant_revoke_parser.add_argument("--expected-project", default=None)
    mcp_grant_revoke_target = mcp_grant_revoke_parser.add_mutually_exclusive_group(required=True)
    mcp_grant_revoke_target.add_argument("--grant-id", default=None)
    mcp_grant_revoke_target.add_argument("--all", action="store_true")
    parser._mcp_subparsers = {
        "mcp-grant-preview": mcp_grant_preview_parser,
        "mcp-grant-issue": mcp_grant_issue_parser,
        "mcp-grant-revoke": mcp_grant_revoke_parser,
    }
    recreate_parser = subparsers.add_parser(
        "recreate",
        help="recreate the named development run while retaining its state and session store",
    )
    recreate_parser.add_argument(
        "--run-receipt", type=Path, required=True,
        help="receipt.json of the one existing run to reuse; latest lookup is forbidden",
    )
    recreate_mode = recreate_parser.add_mutually_exclusive_group(required=True)
    recreate_mode.add_argument(
        "--assembly-receipt", type=Path,
        help="new successful development assembly receipt to mount (legacy mode)",
    )
    recreate_mode.add_argument(
        "--direct-development", action="store_true",
        help=(
            "reuse the named DEV run with live backend_start inputs; requires "
            "--run-receipt and --previous-config-sha256 and excludes --assembly-receipt"
        ),
    )
    recreate_parser.add_argument(
        "--image",
        help="optional immutable development image/tag override for direct development mode",
    )
    recreate_parser.add_argument(
        "--toolchain-image",
        help="optional immutable toolchain image/tag override for direct development mode",
    )
    recreate_parser.add_argument(
        "--gpu-access", choices=sorted(GPU_ACCESS_CHOICES),
        default=os.environ.get("FULLMAG_GPU_ACCESS", "auto"),
        help="device access policy for --direct-development",
    )
    recreate_parser.add_argument(
        "--previous-config-sha256", required=True,
        help="exact raw SHA-256 of the prior runtime service config",
    )
    recreate_parser.add_argument(
        "--migrate-compose-project", action="store_true",
        help=(
            "explicitly promote a validated legacy fullmag run to the "
            "canonical project for the same registered checkout"
        ),
    )
    recreate_parser.add_argument(
        "--recover-idle-failure", type=Path,
        help=(
            "explicit host authorization for one stopped failed native owner; "
            "without this flag recovery/takeover is never attempted"
        ),
    )
    recreate_parser.add_argument(
        "--source-root", type=Path,
        help="registered live checkout; omitted means the checkout recorded by the run receipt",
    )
    recreate_parser.add_argument("--port", type=int, default=3197)
    recreate_parser.add_argument(
        "--script", "--startup-script", dest="script", type=Path,
        help="optional simulation script relative to the selected checkout",
    )
    return parser


def main(argv: Sequence[str] | None = None) -> int:
    args = _parser().parse_args(argv)
    try:
        if args.action in {"up", "build"}:
            from docker_dev_host import require_host
            require_host()
            from docker_dev_defaults import resolve_defaults
            args.port_explicit = args.port is not None
            selected = resolve_defaults(args.repo_root, source_root=args.source_root, port=getattr(args, "port", None))
            args.source_root = selected.source_root
            args.port = selected.port
            launch = build if args.action == "build" else up
            launch(args)
            if not getattr(args, "headless", False):
                from microlab_device import activate_if_enrolled
                activate_if_enrolled(args)
            _refresh_workspace_archive(args.repo_root, args.source_root)
        elif args.action == "refresh-frontend-volume":
            from docker_volume_dev import refresh_frontend
            refresh_frontend(args)
        elif args.action in ("maintain-cache", "measure-package"):
            from docker_volume_cache_maintenance import maintain
            return maintain(args)
        elif args.action == "restart-idle-volume":
            from docker_volume_dev import restart_idle
            result = restart_idle(args)
            if args.preview_fenced_idle:
                print(json.dumps(result, indent=2))
            elif not args.stop_only:
                # A restart closes the old private relay with the backend.
                # Reuse the launcher's local GUI and runtime identity checks.
                from microlab_device import activate_if_enrolled
                activate_if_enrolled(args)
        elif args.action == "increase-resources":
            from docker_volume_resources import increase
            increase(args)
        elif args.action == "stop-pre-api-start":
            from docker_volume_pre_api_stop import stop
            stop(args)
        elif args.action == "checkpoint-pre-api-failure":
            from docker_volume_pre_api_stop import checkpoint_capture
            checkpoint_capture(args)
        elif args.action == "stop-unadmitted":
            from docker_volume_stop_unadmitted import stop
            stop(args)
        elif args.action in {"stop-empty-api-abort-volume", "stop-scheduler-timeout-volume"}:
            from docker_volume_empty_api_abort import stop
            result = stop(args)
            print(json.dumps(result, ensure_ascii=False, sort_keys=True))
        elif args.action == "confirm-retired-cache-timeout":
            from docker_volume_retired_cache_timeout import reconcile
            print(json.dumps(reconcile(args), ensure_ascii=False, sort_keys=True))
        elif args.action == "stop-diagnostic-volume":
            from docker_volume_stop_diagnostic import stop_diagnostic
            result = stop_diagnostic(args)
            print(json.dumps(result, ensure_ascii=False, sort_keys=True))
        elif args.action == 'stop-preowner-probe-volume':
            from docker_volume_preowner_probe_stop import stop
            stop(args)
        elif args.action == "stop-preowner-policy-volume":
            if bool(args.proof_path) != bool(args.proof_sha256):
                raise _fail("Terminal observation successor requires paired proof path and digest")
            if args.variant == "post-drain-foreign-writer":
                if (not args.writer_owner_sha256 or not args.drain_attempt or not args.recreate_attempt
                        or args.proof_path or args.resume_attempt or args.continue_intent_sha256):
                    raise _fail("Post-drain writer stop requires its exact writer, drain and recreate pins")
                from docker_volume_stop_preowner_policy import stop
            elif args.writer_owner_sha256:
                raise _fail("Writer SHA-256 is only valid for a post-drain writer stop")
            elif args.variant in {"cold-memory-increase-restore-stored-budget", "cold-resume-restore-stored-budget",
                                  "cold-recreate-restore-stored-budget"}:
                if args.proof_path or not args.drain_attempt:
                    raise _fail("Cold stored-budget restore requires drain attempt without terminal observation proof")
                from docker_volume_cold_budget_restore import stop
            elif args.drain_attempt or args.continue_intent_sha256 or args.resume_attempt or args.recreate_attempt:
                raise _fail("Drain attempt and intent continuation are supported only by cold stored-budget restore")
            elif args.proof_path:
                from docker_volume_preowner_drained import stop
            else:
                from docker_volume_stop_preowner_policy import stop
            stop(args)
        elif args.action == "stop-held-retirement-volume":
            from docker_volume_stop_held_retirement import apply, plan
            from docker_volume_retirement_probe import inspect_retirement
            if args.apply:
                result = apply(args)
            else:
                if args.allow_ui_reset or args.expected_plan_sha256 is not None:
                    raise _fail("Apply acknowledgement and plan digest require --apply")
                result = plan(inspect_retirement(args))
            print(json.dumps(result, ensure_ascii=False, sort_keys=True))
        elif args.action == "quarantine-failed-bootstrap":
            from docker_volume_failed_bootstrap_quarantine import run
            print(json.dumps(run(args), ensure_ascii=False, sort_keys=True))
        elif args.action == "quarantine-failed-diagnostic":
            from docker_volume_failed_diagnostic_quarantine import run
            print(json.dumps(run(args), ensure_ascii=False, sort_keys=True))
        elif args.action == "reconcile-completed-cache":
            from docker_completed_cache_reconcile import run, CompletedCacheReconcileError
            if not args.apply and args.expected_plan_sha256 is not None:
                raise _fail("A completed-cache plan digest requires --apply")
            try:
                result = run(argparse.Namespace(**{
                    **vars(args), "repo_root": str(args.repo_root), "registry": str(args.registry),
                }))
            except CompletedCacheReconcileError as error:
                raise _fail(str(error)) from error
            print(json.dumps(result, ensure_ascii=False, sort_keys=True))
        elif args.action == "reconcile-offline-volume":
            from docker_volume_offline_reconcile import apply, collect
            if not args.apply and args.expected_plan_sha256 is not None:
                raise _fail("A plan digest requires --apply")
            result = apply(args) if args.apply else collect(args)
            print(json.dumps(result, ensure_ascii=False, sort_keys=True))
        elif args.action == "recover-cancelled-activation":
            from docker_volume_cancelled_activation import run as recover_cancelled_activation
            result = recover_cancelled_activation(args)
            print(json.dumps(result, ensure_ascii=False, sort_keys=True))
        elif args.action == "resume-interrupted-fresh-archive":
            from docker_volume_interrupted_fresh_archive import run as resume_interrupted_archive
            return resume_interrupted_archive(args)
        elif args.action == "stop-bootstrap-volume":
            from docker_volume_stop_bootstrap import stop_bootstrap
            result = stop_bootstrap(args)
            print(json.dumps(result, ensure_ascii=False, sort_keys=True))
        elif args.action == "stop-bootstrap-frontend-volume":
            from docker_volume_bootstrap_frontend_stop import run as stop_bootstrap_frontend
            result = stop_bootstrap_frontend(args)
            print(json.dumps(result, ensure_ascii=False, sort_keys=True))
        elif args.action == "recreate-volume":
            if args.recovery_network_failure_attempt is not None or args.recovery_network_failure_sha256 is not None:
                if (not args.recovery_authorization or not args.recovery_network_failure_attempt
                        or not args.recovery_network_failure_sha256 or args.resume_recreation
                        or args.fresh_state or args.retire_only):
                    raise _fail("Network retry requires an explicit same-store recovery and both failure pins")
            if args.lost_state_stop and (not args.fresh_state or any((
                    args.retire_only, args.resume_recreation, args.recovery_authorization,
                    args.migrate_host_capacity, args.completed_recreation_attempt,
                    args.drained_successor_proof, args.pending_recovery_successor,
                    args.abandoned_diagnostic_proof, args.terminal_observation_proof,
                    args.prepared_quarantine_sha256, args.offline_reconciliation,
                    args.helper_source_root, args.helper_source_commit))):
                raise _fail("Lost state requires plain fresh recreation with one diagnostic stop pin")
            if bool(args.abandoned_diagnostic_proof) != bool(args.abandoned_diagnostic_proof_sha256):
                raise _fail("Abandoned diagnostic requires paired proof and SHA-256")
            if args.abandoned_diagnostic_proof and (
                not args.fresh_state or any((args.retire_only, args.recovery_authorization,
                    args.resume_recreation, args.completed_recreation_attempt,
                    args.drained_successor_proof, args.pending_recovery_successor,
                    args.terminal_observation_proof, args.offline_reconciliation,
                    args.lost_state_stop, args.prepared_quarantine_sha256,
                    getattr(args, "script", None)))
            ):
                raise _fail("Abandoned diagnostic proof permits only a fresh-state recreation")
            if args.abandoned_diagnostic_proof and args.abandoned_diagnostic_proof.startswith("verification/"):
                args.abandoned_diagnostic_proof = "/opt/fullmag/control/" + args.abandoned_diagnostic_proof
            if bool(args.terminal_observation_proof) != bool(args.terminal_observation_proof_sha256):
                raise _fail("Terminal observation requires paired proof and SHA-256")
            if args.terminal_observation_stop and args.terminal_observation_proof:
                raise _fail("Choose one terminal observation source")
            if (args.terminal_observation_proof or args.terminal_observation_stop) and any((args.fresh_state, args.recovery_authorization, args.resume_recreation, args.completed_recreation_attempt, args.drained_successor_proof)):
                raise _fail("Terminal observation requires plain retained recreation without another restore or recovery request")
            if args.failed_terminal_start_sha256 and not args.completed_recreation_attempt:
                raise _fail("a failed terminal start requires the exact completed recreation pins")
            if bool(args.completed_recreation_attempt) != bool(args.completed_recreation_sha256):
                raise _fail("completed recreation requires both attempt and terminal SHA-256")
            if args.completed_recreation_attempt and (args.fresh_state or args.recovery_authorization or args.resume_recreation):
                raise _fail("completed recreation cannot combine fresh state, recovery authorization, or resume recreation")
            import docker_helper_source as helper_source
            try:
                helper_pair = helper_source.validate_option_pair(
                    args.helper_source_root, args.helper_source_commit
                )
            except helper_source.HelperSourceError as error:
                raise _fail(str(error)) from error
            if args.recovery_authorization is not None and helper_pair is not None:
                raise _fail("helper-source pins are unsupported with --recovery-authorization")
            if args.fresh_storage_root is not None and (
                    not args.fresh_state or args.retire_only or args.recovery_authorization
                    or args.resume_recreation or args.completed_recreation_attempt):
                raise _fail("--fresh-storage-root requires a fresh replacement without retained recovery")
            if args.initial_sample_writer_resume is not None and not (
                    args.retire_only and args.fresh_state and args.scheduler_timeout_stop
                    and args.scheduler_timeout_stop_sha256):
                raise _fail("initial ledger writer resume requires both pre-Ready stop pins and fresh retirement")
            if args.retire_only:
                if not args.fresh_state or args.recovery_authorization or args.resume_recreation or args.completed_recreation_attempt:
                    raise _fail("retire-only requires fresh-state and cannot combine recovery or continuation")
                from docker_volume_dev import retire_stopped
                retirement = retire_stopped(args)
                if args.scheduler_timeout_stop or args.held_fem_study_plan_sha256:
                    print(json.dumps(retirement, ensure_ascii=False, sort_keys=True))
            elif args.resume_recreation is not None:
                from docker_volume_dev import resume_recreation
                resume_recreation(args)
            elif args.recovery_authorization is not None:
                if args.fresh_state:
                    raise _fail(
                        "container recovery cannot combine --recovery-authorization with --fresh-state"
                    )
                from docker_volume_container_recovery import recover as recover_container
                recover_container(args)
            else:
                from docker_volume_dev import recreate as recreate_volume
                recreate_volume(args)
        elif args.action == "cancel-unclaimed-volume":
            from docker_volume_unclaimed_cancellation import cancel_unclaimed
            cancel_unclaimed(args)
        elif args.action == "recover-cancelled-volume":
            from docker_volume_cancelled_recovery import recover_cancelled
            recover_cancelled(args)
        elif args.action == "quarantine-empty-stopped":
            from docker_volume_empty_quarantine import quarantine
            quarantine(args)
        elif args.action == "reattest-host-device-volume":
            from docker_volume_host_device import run as reattest_host_device
            print(json.dumps(reattest_host_device(args), sort_keys=True))
        elif args.action == "observe-pending-development":
            from docker_volume_development_observe import observe
            observe(args)
        elif args.action == "resume-volume":
            from docker_volume_dev import resume
            resume(args)
        elif args.action == "activate-script":
            from docker_volume_activate import activate
            activate(args)
        elif args.action in {"script", "run-script"}:
            from docker_dev_run_script import run_script
            result = run_script(
                args.repo_root, args.script, source_root=args.source_root,
                port=args.port, request_id=args.request_id,
                timeout_seconds=getattr(args, "timeout_seconds", None),
                activation_timeout_seconds=getattr(args, "activation_timeout_seconds", None),
                attempt=getattr(args, "attempt", None),
                config_sha256=getattr(args, "config_sha256", None),
                headless=bool(getattr(args, "headless", False)),
                solver_profile=getattr(args, "solver_profile", False),
                cuda_trace=getattr(args, "cuda_trace", False),
            )
            print(json.dumps(result, ensure_ascii=False, sort_keys=True))
            return int(result["exit_code"])
        elif args.action == "recreate":
            recreate(args)
        elif args.action == "codegen-openapi":
            from docker_dev_codegen import run as run_codegen
            from docker_development_inputs import select_checkout
            from generate_python_api_models import write_outputs as write_python_api_models

            repo_root = args.repo_root.resolve(strict=True)
            status = run_codegen(repo_root, args.source_root)
            if status == 0:
                # The Python live-client models derive from the OpenAPI document just written.
                write_python_api_models(select_checkout(repo_root, args.source_root).resolve(strict=True))
            return status
        elif args.action == "mcp-check":
            from docker_volume_dev import mcp_check
            return mcp_check(args)
        elif args.action in {"mcp-grant-preview", "mcp-grant-issue", "mcp-grant-list", "mcp-grant-revoke"}:
            from docker_mcp_grants import McpGrantError, run_grant_action
            try:
                result = run_grant_action(args.action, args)
            except McpGrantError as error:
                raise _fail(str(error)) from error
            print(json.dumps(result, ensure_ascii=False, sort_keys=True))
            return 0
        else:
            raise _fail(f"unsupported action: {args.action}")
        return 0
    except (DirectDockerError, BuildControlError, EngineError, StorageError, ValueError, OSError,
            subprocess.SubprocessError) as error:
        print(f"docker-dev: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
