"""Docker-managed build control: no build files or logs are written on the host.

The host process only observes Git/configuration and invokes Docker. Short
image-owned helpers belong to the selected Compose project; they have no
network, Docker socket, host writes, or application execution responsibility.
"""
from __future__ import annotations

from contextlib import ExitStack, contextmanager
from collections.abc import Mapping
import errno
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import queue
import re
import shlex
import shutil
import subprocess
import sys
import threading
import time
import uuid

from docker_dev_host import (
    docker_argv, local_volume, require_host, validate_host_path, validate_linux_mounts,
)
from docker_engine_inventory import command_scope, current_engine, managed_engine, native_helper
from docker_storage_writers import (
    CONTROL_WRITERS, MAX_ATTEMPTS, MAX_DOCUMENT_BYTES, MAX_ITERATION_ATTEMPTS,
    MAX_ACTIVATION_ATTEMPTS, MAX_LOG_BYTES, MAX_TOOLCHAIN_ATTEMPTS, MAX_VERIFICATION_ATTEMPTS, begin_write, finish_write,
)


MIN_FREE_BUILD_BYTES = 32 * 1024**3
# A cache-only operation can retain one bounded log and up to six bounded
# control documents per attempt. Keep room for a conservative retry window,
# while leaving the 32 GiB reserve unchanged for any Docker build or pull.
CACHE_CONTROL_ATTEMPT_WINDOW = MAX_ATTEMPTS // 4
CACHE_CONTROL_DOCUMENTS_PER_ATTEMPT = 6
MIN_FREE_CONTROL_BYTES = CACHE_CONTROL_ATTEMPT_WINDOW * (
    MAX_LOG_BYTES + CACHE_CONTROL_DOCUMENTS_PER_ATTEMPT * MAX_DOCUMENT_BYTES
)
# Per attempt allow one directory, a log, the bounded control documents
# and an equal number of temporary entries during atomic publication.
MIN_IDLE_STOP_INODES = CACHE_CONTROL_ATTEMPT_WINDOW * (CACHE_CONTROL_DOCUMENTS_PER_ATTEMPT + 2) * 2
CACHE_ONLY_PHASES = frozenset(("toolchain", "image-dev", "image-backend", "cache-maintenance", "cache-retirement"))
LABEL_SCHEMA = "fullmag.build-control.v1"


def _idle_stop_request(phase, inputs):
    fields = {"source_root", "image_id", "ui_mode", "attempt", "config_sha256", "idle_stop_only"}
    probe = {"operator_probe_environment_schema", "operator_probe_environment", "operator_probe_environment_sha256"}
    return (phase == "iteration" and isinstance(inputs, Mapping) and inputs.get("idle_stop_only") is True
            and set(inputs) in (fields, fields | probe)
            and inputs.get("ui_mode") in ("headless", "gui")
            and isinstance(inputs.get("source_root"), str) and bool(inputs["source_root"])
            and all(isinstance(inputs.get(k), str) and re.fullmatch(pattern, inputs[k])
                    for k, pattern in (("attempt", "[a-f0-9]{32}"), ("config_sha256", "[a-f0-9]{64}"),
                                       ("image_id", "sha256:[a-f0-9]{64}"))))


def _idle_stop_headroom(control):
    sample = control.space(count_inodes=True)
    _assert_free_space(sample, MIN_FREE_CONTROL_BYTES, "idle stop journal unavailable")
    if type(sample.get("available_inodes")) is not int or sample["available_inodes"] < MIN_IDLE_STOP_INODES:
        raise BuildControlError("Insufficient free inodes for the idle stop journal")
    return dict(sample, minimum_free_bytes=MIN_FREE_CONTROL_BYTES, minimum_free_inodes=MIN_IDLE_STOP_INODES)


def _attempt_limit(phase: str) -> int:
    # Recovery authenticates old helper scripts byte for byte. Only operation()
    # admits new writers. Keep the historical default for script reconstruction.
    spec = CONTROL_WRITERS.get(phase)
    return spec.max_generations if spec else MAX_ATTEMPTS


def cache_publication_lock(attempt_path):
    """Keep a late cache writer and failure confirmation off the same attempt directory."""
    path = shlex.quote(attempt_path)
    return (f'test -d {path}; test ! -L {path}; test "$(readlink -f -- {path})" = {path}; '
            f'exec 8<{path}; flock -n 8; '
            f'test "$(stat -Lc %d:%i /proc/self/fd/8)" = "$(stat -Lc %d:%i {path})"; ')


class BuildControlError(RuntimeError):
    pass


def canonical(value):
    return json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=False).encode("utf-8")


def semantic_build_inputs(inputs):
    """Project build identity while retaining console ownership in receipts.

    Only the exact, validated operation token is non-semantic. Every other
    input, including unknown future keys, remains covered by the digest.
    """
    if not isinstance(inputs, Mapping):
        raise BuildControlError("Build inputs must be an object")
    result = dict(inputs)
    if "console_session_id" in result:
        token = result["console_session_id"]
        if not isinstance(token, str) or re.fullmatch(r"[0-9a-f]{32}", token) is None:
            raise BuildControlError("Build input console session identity is invalid")
        del result["console_session_id"]
    return result


def build_input_digest(inputs):
    return hashlib.sha256(canonical(semantic_build_inputs(inputs))).hexdigest()


def _available_space(space):
    available = space["available_bytes"]
    backing = space.get("windows_backing_volume")
    if backing is not None:
        available = min(available, backing["available_bytes"])
    return available


def _assert_free_space(space, minimum, detail):
    if _available_space(space) < minimum:
        if minimum == MIN_FREE_BUILD_BYTES:
            label = "32 GiB"
        else:
            label = f"{minimum // (1024 ** 2)} MiB"
        raise BuildControlError(
            f"Docker build filesystem has less than {label} free; {detail}"
        )


def _check_podman_graph_space(detail, *, measurement=None):
    binding = current_engine()
    if binding is None or binding.engine != "podman":
        return None
    from docker_engine_inventory import EngineError, podman_graph_capacity
    try:
        sample = podman_graph_capacity(binding)
    except EngineError as error:
        raise BuildControlError(f"Cannot confirm Podman graph storage. {detail}") from error
    if measurement is not None:
        measurement["podman_graph_root"] = sample
    _assert_free_space(sample, MIN_FREE_BUILD_BYTES, detail)
    if sample["available_inodes"] < MIN_IDLE_STOP_INODES:
        raise BuildControlError(f"Insufficient free inodes on Podman graph storage. {detail}")
    return sample


def _exact_local_image_id(reference, expected):
    observed = docker_capture("image", "inspect", reference, allow_failure=True)
    if observed.returncode:
        return False
    try:
        documents = json.loads(observed.stdout)
    except (TypeError, ValueError):
        return False
    return (len(documents) == 1 and documents[0].get("Id") == expected)


def control_read_script(path, maximum=MAX_DOCUMENT_BYTES):
    """Return the image-owned, bounded read probe for one control record.

    The parent chain is authenticated before the target is tested for
    existence.  This matters for optional reads: a dangling or replaced
    ``/control/<parent>`` must be an integrity failure, never an ordinary
    missing record (and therefore never a reason to continue a recovery
    transaction).  Only a genuinely absent, non-symlink target returns 44.
    """

    if (not isinstance(path, str) or not path.startswith("/control/")
            or not re.fullmatch(r"/control/[A-Za-z0-9_./-]+", path)):
        raise BuildControlError("Invalid control-volume absolute path")
    parsed = PurePosixPath(path)
    if (str(parsed) != path or ".." in parsed.parts
            or any(part in {"", "."} for part in parsed.parts[1:])):
        raise BuildControlError("Invalid control-volume absolute path")
    if type(maximum) is not int or maximum <= 0 or maximum > MAX_DOCUMENT_BYTES:
        raise BuildControlError("Invalid control-document byte budget")

    from docker_activation_history_reader import activation_history_read_script
    historical = activation_history_read_script(path, maximum)
    if historical is not None:
        return historical

    components = parsed.parts[2:]  # omit the root slash and ``control``
    checks = [
        "check_parent() { local p=\"$1\"; test ! -L \"$p\"; "
        "if test -e \"$p\"; then test -d \"$p\"; "
        "test \"$(readlink -f \"$p\")\" = \"$p\"; "
        "else exit 44; fi; }; "
        "check_parent /control;"
    ]
    parent = "/control"
    for component in components[:-1]:
        parent += "/" + component
        checks.append(f"check_parent {shlex.quote(parent)};")
    quoted = shlex.quote(path)
    checks.append(
        f"test ! -L {quoted}; test -e {quoted} || exit 44; "
        f"test -f {quoted}; test $(stat -c %h {quoted}) = 1; "
        f"head -c {maximum + 1} {quoted}"
    )
    return " ".join(checks)


_CONSOLE_DISCONNECT_ERRNOS = frozenset((errno.EBADF, errno.EINVAL))


def _quarantine_console(stream):
    """Keep interpreter shutdown from flushing a known-dead diagnostic stream."""

    sink = open(os.devnull, "w", encoding="utf-8")
    sys.stdout = sink
    if getattr(sys, "__stdout__", None) is stream:
        sys.__stdout__ = sink


def mirror_console(data):
    """Best-effort diagnostic output; durable control records stay authoritative."""

    stream = sys.stdout
    binary = getattr(stream, "buffer", None)
    if binary is None:
        target = stream
        payload = data.decode("utf-8", "replace") if isinstance(data, bytes) else data
    else:
        target = binary
        payload = data if isinstance(data, bytes) else data.encode("utf-8")
    try:
        target.write(payload)
        target.flush()
    except BrokenPipeError:
        _quarantine_console(stream)
        return False
    except OSError as error:
        if error.errno in _CONSOLE_DISCONNECT_ERRNOS:
            _quarantine_console(stream)
            return False
        raise
    return True


class ControlOutcomeUnknown(BuildControlError):
    """The client observation ended without proving a daemon-side outcome."""


class ActivationWindowFull(BuildControlError):
    """The locked helper refused a new attempt before acquiring a lease."""


def _window_message(phase: str) -> str:
    return f"{phase.capitalize()} attempt limit ({_attempt_limit(phase)}) reached; prior records retained"


class ControlHelperExited(BuildControlError):
    """The lease helper ended without the acknowledgement it owed."""


class DockerObservationBudgetExceeded(ControlOutcomeUnknown):
    """A Docker client observation did not finish within its bounded budget."""


def bounded_capture(command, *, data=None, timeout=90, env=None, maximum=MAX_DOCUMENT_BYTES):
    # Identify the failing control step without logging command arguments,
    # stdin, or environment values (which may contain private runtime data).
    caller = sys._getframe(1).f_code.co_name
    process = subprocess.Popen(command, stdin=subprocess.PIPE if data is not None else subprocess.DEVNULL,
                               stdout=subprocess.PIPE, stderr=subprocess.PIPE, env=env)
    buffers = {"stdout": bytearray(), "stderr": bytearray()}
    lock = threading.Lock()
    exceeded = threading.Event()
    failures = []
    def drain(stream, key):
        try:
            while chunk := stream.read1(65536):
                with lock:
                    remaining = maximum - sum(len(value) for value in buffers.values())
                    buffers[key].extend(chunk[:remaining])
                    if len(chunk) > remaining:
                        exceeded.set()
                        return
        except OSError as error:
            failures.append(error)
    readers = [threading.Thread(target=drain, args=(stream, key), daemon=True)
               for stream, key in ((process.stdout, "stdout"), (process.stderr, "stderr"))]
    for reader in readers:
        reader.start()
    def send():
        try:
            process.stdin.write(data)
            process.stdin.close()
        except (OSError, ValueError) as error:
            failures.append(error)
    sender = None
    if data is not None:
        sender = threading.Thread(target=send, daemon=True)
        sender.start()
    deadline = time.monotonic() + timeout
    interrupted = False
    while process.poll() is None:
        if exceeded.wait(0.025) or time.monotonic() >= deadline:
            interrupted = True
            process.kill()  # Client only: this never claims the daemon stopped.
            break
    process.wait(timeout=5)
    for thread in [*readers, *([sender] if sender is not None else [])]:
        thread.join(timeout=1)
    for stream, reader in zip((process.stdout, process.stderr), readers):
        if not reader.is_alive():
            stream.close()
    if sender is not None and not sender.is_alive() and not process.stdin.closed:
        process.stdin.close()
    if interrupted or exceeded.is_set() or any(t.is_alive() for t in readers) or (sender and sender.is_alive()):
        raise DockerObservationBudgetExceeded(
            f"Docker observation exceeded its time/output budget during {caller} "
            f"(timeout={timeout}s); daemon resources retained"
        )
    if failures and not process.returncode:
        raise ControlOutcomeUnknown("Docker control pipes did not complete; daemon resources retained")
    return subprocess.CompletedProcess(command, process.returncode, bytes(buffers["stdout"]), bytes(buffers["stderr"]))


def docker_capture(*args, data=None, timeout=90, allow_failure=False, env=None):
    result = bounded_capture(docker_argv(*args), data=data, timeout=timeout, env=env)
    binding = current_engine()
    if (binding is not None and binding.engine == "podman" and not result.returncode
            and args in (("info", "--format", "{{.ID}}"), ("info", "--format", "{{json .}}"))):
        # Podman's Docker-compatible server ID can rotate while the graph
        # root stays put. All ledger and certificate consumers use this ID.
        binding.recheck()
        identifier = "podman-v1-" + binding.store_sha256
        if args[-1] == "{{.ID}}":
            result.stdout = (identifier + "\n").encode()
        else:
            result.stdout = canonical({**json.loads(result.stdout), "ID": identifier}) + b"\n"
    if result.returncode and not allow_failure:
        raise BuildControlError(result.stderr.decode("utf-8", "replace").strip()
                                or result.stdout.decode("utf-8", "replace").strip())
    return result


def docker_text(*args, timeout=90, combined=False):
    """Run one bounded Docker observation and decode its output."""

    result = docker_capture(*args, timeout=timeout)
    return (result.stdout + (result.stderr if combined else b"")).decode("utf-8", "replace")


def compose_capture(document, *args, timeout=90):
    return docker_capture("compose", "--project-name", document["name"], "-f", "-",
                          *args, data=canonical(document), timeout=timeout).stdout


DEV_CUDA_TARGET_ENV = "FULLMAG_DEV_CUDA_ARCHITECTURES"
_DEV_CUDA_TARGET_RE = re.compile(r"([1-9][0-9]{1,2})-real")


def _parse_dev_cuda_targets(value, *, require_canonical=False):
    if not isinstance(value, str) or not value:
        raise BuildControlError(
            f"{DEV_CUDA_TARGET_ENV} must be one or more semicolon-separated real targets, "
            "such as 86-real or 75-real;86-real"
        )
    capabilities = []
    seen = set()
    for part in value.split(";"):
        match = _DEV_CUDA_TARGET_RE.fullmatch(part)
        if match is None:
            raise BuildControlError(
                f"{DEV_CUDA_TARGET_ENV} must be one or more semicolon-separated real targets, "
                "such as 86-real or 75-real;86-real"
            )
        capability = match.group(1)
        if capability in seen:
            raise BuildControlError(
                f"{DEV_CUDA_TARGET_ENV} contains duplicate CUDA architecture target: {part}"
            )
        seen.add(capability)
        capabilities.append(capability)
    ordered = tuple(sorted(capabilities, key=int))
    canonical_target = ";".join(f"{cap}-real" for cap in ordered)
    if require_canonical and value != canonical_target:
        raise BuildControlError(
            f"Docker DEV CUDA target list must be canonical ({canonical_target}), got {value!r}"
        )
    return canonical_target, ordered


def _host_cuda_targets():
    executable = shutil.which("nvidia-smi")
    if executable is None and sys.platform == "linux":
        wsl_smi = Path("/usr/lib/wsl/lib/nvidia-smi")
        if wsl_smi.is_file():
            executable = wsl_smi.as_posix()
    if executable is None:
        return set()
    try:
        probe = subprocess.run(
            [executable, "--query-gpu=compute_cap", "--format=csv,noheader"],
            stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=10, check=False,
        )
    except (OSError, subprocess.SubprocessError, UnicodeError):
        return set()
    if probe.returncode:
        return set()
    targets = set()
    for line in probe.stdout.splitlines():
        capability = re.fullmatch(r"([1-9][0-9]?)\.([0-9])", line.strip())
        if capability is None:
            return set()
        targets.add("".join(capability.groups()) + "-real")
    return targets


def _selected_dev_cuda_target(environment):
    explicit = (environment.get(DEV_CUDA_TARGET_ENV) or "").strip()
    found = _host_cuda_targets()
    if explicit:
        canonical_target, capabilities = _parse_dev_cuda_targets(explicit)
        requested = {f"{cap}-real" for cap in capabilities}
        if found:
            missing = sorted(requested - found, key=lambda item: int(item.removesuffix("-real")))
            if missing:
                detected = ", ".join(sorted(found, key=lambda item: int(item.removesuffix("-real"))))
                raise BuildControlError(
                    f"{DEV_CUDA_TARGET_ENV}={explicit} includes target(s) not among the detected "
                    f"host CUDA targets ({detected}): " + ", ".join(missing)
                )
        return canonical_target
    if found:
        ordered = sorted(found, key=lambda item: int(item.removesuffix("-real")))
        canonical_target, _ = _parse_dev_cuda_targets(";".join(ordered))
        return canonical_target
    raise BuildControlError(
        "Could not verify a host CUDA target; confirm the GPU compute capability "
        f"and set {DEV_CUDA_TARGET_ENV} to one or more real targets, such as 86-real or 75-real;86-real"
    )


def _dev_cuda_build_args(target):
    try:
        canonical_target, capabilities = _parse_dev_cuda_targets(target, require_canonical=True)
    except BuildControlError as error:
        raise BuildControlError(f"Invalid Docker DEV CUDA target: {target!r}") from error
    return {
        "FULLMAG_CUDA_ARCHITECTURES": canonical_target,
        "FULLMAG_HYPRE_GPU_ARCHITECTURES": " ".join(capabilities),
        "FULLMAG_PETSC_CUDA_ARCHITECTURES": ",".join(capabilities),
        "FULLMAG_LIBCEED_CUDA_ARCHITECTURE": ";".join(capabilities),
    }


def _require_cuda_build_args(args, expected):
    for name, value in expected.items():
        if args.get(name) != value:
            raise BuildControlError(f"Toolchain {name} differs from the pinned DEV CUDA target: expected {value}")


def receipt_dev_cuda_target(receipt, *, required=False):
    inputs = receipt.get("inputs", {}) if isinstance(receipt, Mapping) else None
    if not isinstance(inputs, Mapping):
        raise BuildControlError("Toolchain CUDA receipt inputs are malformed")
    args = inputs.get("build_args", {})
    if not isinstance(args, Mapping):
        raise BuildControlError("Toolchain CUDA build arguments are malformed")
    target = args.get("FULLMAG_CUDA_ARCHITECTURES", "")
    if args.get("FULLMAG_LIBCEED_CUDA_ARCHITECTURE") and isinstance(target, str):
        try:
            canonical_target, _ = _parse_dev_cuda_targets(target, require_canonical=True)
        except BuildControlError:
            canonical_target = None
        if canonical_target is not None:
            _require_cuda_build_args(args, _dev_cuda_build_args(canonical_target))
            return canonical_target
    if required or args.get("FULLMAG_LIBCEED_CUDA_ARCHITECTURE"):
        raise BuildControlError("Docker DEV toolchain receipt lacks a verified CUDA target")
    # Historical multi-target images without a pinned libCEED target remain inspectable during recovery.
    return None


def toolchain_configuration(repo, identity, *, direct_dev=False, cuda_target=None):
    from bootstrap_docker_toolchain import _compose_environment
    environment = {**os.environ, **_compose_environment(repo, identity["project_name"])}
    if direct_dev:
        cuda_target = _selected_dev_cuda_target(environment)
        for name, value in _dev_cuda_build_args(cuda_target).items():
            if environment.get(name) and environment[name] != value:
                raise BuildControlError(f"{name} conflicts with DEV CUDA target {cuda_target}; "
                                        f"use {DEV_CUDA_TARGET_ENV} to configure Docker DEV")
    expected = _dev_cuda_build_args(cuda_target) if cuda_target is not None else {}
    environment.update(expected)
    document = json.loads(docker_capture("compose", "--project-name", identity["project_name"],
        "--project-directory", str(repo), "-f", str(Path(repo)/"compose.toolchain.yaml"),
        "--profile", "toolchain", "config", "--format", "json", env=environment).stdout)
    if expected:
        _require_cuda_build_args(document["services"]["fem-gpu-toolchain"]["build"]["args"], expected)
    return document


@contextmanager
def _startup_gate(control):
    """Use the same lock inode as register/close, without inheriting a CLI token."""
    import fullmag_storage as storage
    from docker_compose_identity import compose_project_identity

    identity = control.identity
    layout = storage.resolve_layout(identity["source_root"])
    root = Path(layout["storage_root"])
    key = layout["worktree_id"]
    path = storage.validate_path(root / "index" / (key + ".json"), root, "worktree registry")
    lock = storage.validate_path(root / "locks" / (key + ".lock"), root, "worktree lock")
    if not path.is_file() or path.is_symlink() or lock.is_symlink():
        raise BuildControlError("Worktree registry or lock is unavailable")
    with storage.file_lock(lock, key, shared=True):
        current = compose_project_identity(layout)
        record = json.loads(path.read_bytes())
        if (any(identity.get(k) != current[k] for k in ("project_name", "source_root", "worktree_id"))
                or record.get("schema") != storage.SCHEMA or record.get("worktree_id") != key
                or record.get("repo_root") != layout["repo_root"]
                or record.get("state") not in {"active", "blocked", "review"}
                or any(k in record for k in ("docker_cache_retirement", "ephemera_cleanup", "group_close"))):
            raise BuildControlError("Worktree registry is closing, completed or belongs to a different checkout")
        generation = record.get("generation")
        if generation is None:
            generation = hashlib.sha256(json.dumps(record, sort_keys=True).encode()).hexdigest()[:32]
        if (not re.fullmatch("[a-f0-9]{32}", generation)
                or getattr(control, "_worktree_generation", generation) != generation):
            raise BuildControlError("Worktree generation changed before dispatch")
        control._worktree_generation = generation
        yield


def _worktree_writer(control):
    identity = getattr(control, "identity", None)
    if not isinstance(identity, dict) or identity.get("checkout_kind") != "worktree":
        return False
    binding = current_engine(for_command=True)
    return binding is not None and binding.engine == "podman"


# Read the capacity of the volume containing the actual VHDX, including
# Desktop's custom WSL location. A drive inferred from LOCALAPPDATA can be
# unrelated to the data disk. No paths or daemon output enter the command.
_DESKTOP_SPACE_PROBE = r"""
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
$docker = Join-Path $env:ProgramFiles 'Docker\Docker\resources\bin\docker.exe'
$identity = & $docker --context desktop-linux info --format '{{.ID}}|{{.KernelVersion}}'
if ($LASTEXITCODE -ne 0 -or $identity -isnot [string] -or $identity -notmatch '^([^|]+)[|]([^|]+)$') {
    throw 'Desktop daemon unavailable'
}
$id = $Matches[1]
$kernel = $Matches[2]
$path = Join-Path $env:APPDATA 'Docker\settings-store.json'
$raw = [IO.File]::ReadAllText($path)
$settings = ConvertFrom-Json -InputObject $raw
# Desktop can omit settings that have their default value. Only use the live
# daemon kernel as evidence when the flag is absent, never to override it.
if ($settings -isnot [pscustomobject] -or $settings.DiskImageLocation) { throw 'Unknown Desktop storage' }
if ($settings.PSObject.Properties.Name -contains 'WslEngineEnabled') {
    if ($settings.WslEngineEnabled -isnot [bool] -or !$settings.WslEngineEnabled) { throw 'Unknown Desktop storage' }
} elseif ($kernel -notmatch '-microsoft-standard-WSL2$') {
    throw 'Unknown Desktop storage'
}
$root = $settings.CustomWslDistroDir
if (!$root) { $root = Join-Path $env:LOCALAPPDATA 'Docker\wsl' }
if ($root -isnot [string] -or $root -notmatch '^[A-Za-z]:\\') { throw 'Invalid Desktop WSL path' }
$disk = Get-Item -LiteralPath (Join-Path $root 'disk\docker_data.vhdx') -Force
if ($disk.PSIsContainer -or $disk.Length -le 0) { throw 'Missing Desktop disk' }
$volumes = @(Get-Volume -FilePath $disk.FullName)
if ($volumes.Count -ne 1 -or $volumes[0].DriveType -ne 'Fixed' -or
    $volumes[0].FileSystem -notin @('NTFS','ReFS') -or [IO.File]::ReadAllText($path) -cne $raw) {
    throw 'Ambiguous or changing Desktop storage'
}
$v = $volumes[0]
@{daemon_id=$id; data_disk_root=$disk.DirectoryName; filesystem=$v.FileSystem;
  volume_serial=$v.UniqueId; capacity_bytes=$v.Size; available_bytes=$v.SizeRemaining} | ConvertTo-Json -Compress
"""


def _desktop_backing_space(daemon_id):
    root = os.environ.get("SystemRoot", "") if os.name == "nt" else "/mnt/c/Windows"
    if not root or not Path(root).is_absolute():
        raise BuildControlError("Windows system directory unavailable for Desktop space observation")
    shell = Path(root) / "System32/WindowsPowerShell/v1.0/powershell.exe"
    try:
        result = bounded_capture([str(shell), "-NoProfile", "-NonInteractive", "-Command",
                                  _DESKTOP_SPACE_PROBE], timeout=30, maximum=16384)
        if result.returncode:
            raise BuildControlError("Cannot identify the Windows volume containing Docker Desktop data")
        sample = json.loads(result.stdout)
        if (not isinstance(sample, dict) or sample.get("daemon_id") != daemon_id
                or sample.get("filesystem") not in ("NTFS", "ReFS")
                or not all(isinstance(sample.get(k), str) and sample[k].strip()
                           for k in ("data_disk_root", "volume_serial"))
                or any(type(sample.get(k)) is not int for k in ("capacity_bytes", "available_bytes"))
                or not 0 <= sample["available_bytes"] <= sample["capacity_bytes"]
                or sample["capacity_bytes"] == 0):
            raise BuildControlError("Docker Desktop backing volume or daemon identity is inconsistent")
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        raise BuildControlError("Cannot observe Docker Desktop backing volume") from error
    sample["used_bytes"] = sample["capacity_bytes"] - sample["available_bytes"]
    del sample["daemon_id"]
    return sample


class BuildControl:
    def __init__(self, identity, helper_image, *, pending_namespace_read=None):
        self.identity = dict(identity)
        self.project = identity["project_name"]
        if not re.fullmatch(r"[a-z0-9][a-z0-9_-]*", self.project):
            raise BuildControlError("Invalid selected Compose project")
        if not re.fullmatch(r"[^\s]+@sha256:[0-9a-f]{64}|sha256:[0-9a-f]{64}", helper_image):
            raise BuildControlError("Build control requires an immutable helper image")
        self.image = helper_image
        from bootstrap_docker_toolchain import control_volume_name
        self.volume = control_volume_name(self.project)
        self.labels = {
            "org.fullmag.build-control.schema": LABEL_SCHEMA,
            "org.fullmag.compose.project": self.project,
            "org.fullmag.source.worktree-id": identity["worktree_id"],
            "org.fullmag.build.role": "control",
            "com.fullmag.compose.project": self.project,
            "com.fullmag.toolchain.control.schema": "fullmag.docker-toolchain-control.v1",
            "com.fullmag.toolchain.control.project": self.project,
            "com.fullmag.toolchain.control.mount": "/opt/fullmag/control",
        }
        self.namespace = ""
        self.namespace_registry = None
        self.namespace_registry_sha256 = None
        self._active_operation = None
        from docker_control_namespace import resolve_namespace
        if pending_namespace_read is None:
            resolve_namespace(self)
        else:
            resolve_namespace(self, pending_reader=pending_namespace_read)

    def subpath(self, relative=""):
        if relative:
            self.path(relative)
        return "/".join(value for value in (self.namespace, relative) if value)

    @property
    def shared_labels(self):
        # Master bootstrap owns this shared volume; optional launcher labels
        # must not invalidate an existing canonical volume.
        return {key: value for key, value in self.labels.items() if key.startswith("com.fullmag.")}

    def prepare(self, *, minimum_free_bytes=MIN_FREE_BUILD_BYTES, existing_only=False, retirement=False):
        with command_scope(), ExitStack() as stack:
            if not existing_only and not retirement and _worktree_writer(self):
                stack.enter_context(_startup_gate(self))
            return BuildControl._prepare_volume(self, minimum_free_bytes, existing_only)

    def _prepare_volume(self, minimum_free_bytes, existing_only):
        if type(minimum_free_bytes) is not int or minimum_free_bytes < MIN_FREE_CONTROL_BYTES:
            raise BuildControlError("Invalid build-space admission for control preparation")
        observed = docker_capture("volume", "inspect", self.volume, allow_failure=True)
        if observed.returncode:
            if existing_only:
                raise BuildControlError("Cannot confirm the original control volume for recovery")
            # An absent exact volume is the only creation case. A daemon error
            # must not be interpreted as permission to replace existing data.
            names = docker_capture("volume", "ls", "--format", "{{.Name}}").stdout.decode().splitlines()
            if self.volume in names:
                raise BuildControlError("Existing control volume could not be inspected")
            args = ["volume", "create", "--driver", "local"]
            for name, value in self.labels.items():
                args.extend(["--label", name + "=" + value])
            docker_capture(*args, self.volume)
            observed = docker_capture("volume", "inspect", self.volume)
        documents = json.loads(observed.stdout)
        if len(documents) != 1:
            raise BuildControlError("Ambiguous control volume")
        volume = documents[0]
        if (volume.get("Name") != self.volume or volume.get("Driver") != "local"
                or volume.get("Options") or any((volume.get("Labels") or {}).get(k) != v
                                                for k, v in self.shared_labels.items())):
            raise BuildControlError("Control volume ownership/driver differs; existing data retained")
        if existing_only:
            # A previous helper may still hold the lease. Do not initialize
            # permissions or change the protected records while recovering.
            _assert_free_space(self.space(), minimum_free_bytes, "existing data retained")
            return volume
        initialize = ("test $(stat -c %u /control) = 0 -o $(stat -c %u /control) = 65532; "
            "chown 65532:65532 /control; chmod 0750 /control; "
            "for namespace in toolchain image-dev image-backend development iteration recreate-services resume verification frontend; do "
            "p=/control/$namespace; test ! -L \"$p\"; "
            "if test -e \"$p\"; then test -d \"$p\"; "
            "test $(stat -c %u \"$p\") = 0 -o $(stat -c %u \"$p\") = 65532; "
            "chown 65532:65532 \"$p\"; chmod 0750 \"$p\"; fi; done")
        result = bounded_capture(self.helper_args(initialize, initialize=True), data=b"", timeout=90)
        if result.returncode:
            raise BuildControlError("Control-volume permission initialization failed: " + result.stderr.decode("utf-8", "replace"))
        space = self.space()
        _assert_free_space(space, minimum_free_bytes, "existing data retained")
        return volume

    @staticmethod
    def _windows_backing_volume():
        binding = current_engine()
        if binding is None and os.name == "nt":
            from docker_engine_inventory import resolve_engine
            binding = resolve_engine()
        if binding is None or binding.engine != "docker" or not binding.windows_desktop_id:
            return None
        return _desktop_backing_space(binding.windows_desktop_id)

    @staticmethod
    def assert_windows_pre_pull_space():
        """Measure the physical parent before a cold pull has a VM helper."""
        backing = BuildControl._windows_backing_volume()
        if backing is not None:
            _assert_free_space({"available_bytes": backing["available_bytes"]},
                               MIN_FREE_BUILD_BYTES, "cold helper pull admission refused")

    def space(self, *, count_inodes=False):
        script = "df -Pk /control" + ("; df -Pi /control" if count_inodes else "")
        operation = self._active_operation
        if operation is None:
            result = bounded_capture(self.helper_args(script), data=b"", timeout=60)
        else:
            # The pinned helper already mounts the exact filesystem. Starting
            # another container here can stall both admission and finalization.
            identifier = self._assert_live_operation_helper(operation)
            command = [*docker_argv("exec"), "--user", "65532:65532", identifier,
                       "/bin/bash", "-euo", "pipefail", "-c", self._namespace_guard(script)]
            try:
                result = bounded_capture(command, timeout=60)
            finally:
                if self._assert_live_operation_helper(operation) != identifier:
                    raise ControlOutcomeUnknown("Control helper changed during space observation; resources retained")
        if result.returncode:
            raise BuildControlError("Cannot measure Docker build filesystem")
        lines = result.stdout.decode("utf-8").strip().splitlines()
        if not lines or count_inodes and len(lines) < 4:
            raise BuildControlError("Docker filesystem measurement is incomplete")
        fields = lines[-3 if count_inodes else -1].split()
        if len(fields) < 6:
            raise BuildControlError("Docker filesystem measurement is incomplete")
        measurement = {"capacity_bytes": int(fields[-5]) * 1024,
                       "used_bytes": int(fields[-4]) * 1024,
                       "available_bytes": int(fields[-3]) * 1024,
                       "minimum_free_bytes": MIN_FREE_BUILD_BYTES,
                       "scope": "Docker VM filesystem; not a per-volume quota or Windows VHDX allocation"}
        if count_inodes:
            nodes = lines[-1].split()
            if (len(nodes) < 6 or nodes[:-5] != fields[:-5] or nodes[-1] != fields[-1]
                    or not all(re.fullmatch("[0-9]+", value) for value in nodes[-5:-2])
                    or int(nodes[-3]) > int(nodes[-5])):
                raise BuildControlError("Control filesystem inode measurement is inconsistent")
            measurement["available_inodes"] = int(nodes[-3])
        backing = self._windows_backing_volume()
        if backing is not None:
            measurement["windows_backing_volume"] = backing
        return measurement

    def volume_usage(self, name):
        if not re.fullmatch(r"[a-z0-9][a-z0-9_.-]*", name):
            raise BuildControlError("Invalid measurement volume")
        observed = json.loads(docker_capture("volume", "inspect", name).stdout)
        if len(observed) != 1 or observed[0].get("Driver") != "local" or observed[0].get("Options"):
            raise BuildControlError("Measurement requires an exact local named volume")
        labels = observed[0].get("Labels") or {}
        if (labels.get("org.fullmag.compose.project") != self.project
                and labels.get("com.fullmag.backend-cache.worktree-id") != self.identity["worktree_id"]
                and not (name == self.volume and all(labels.get(k) == v for k, v in self.shared_labels.items()))):
            raise BuildControlError("Measurement volume belongs to another source group")
        args = self.helper_args("du -x -sk /measure")
        args[args.index("--entrypoint"):args.index("--entrypoint")] = ["--mount",
            "type=volume,src=" + name + ",dst=/measure,readonly,volume-nocopy"]
        measured = bounded_capture(args, data=b"", timeout=120)
        if measured.returncode:
            raise BuildControlError("Volume usage measurement failed")
        return {"name": name, "allocated_bytes": int(measured.stdout.split()[0]) * 1024,
                "driver": observed[0]["Driver"], "labels": labels, "measured_at": time.time()}

    def helper_args(self, script, *, name=None, initialize=False):
        mount = "type=volume,src=" + self.volume + ",dst=/control,volume-nocopy"
        if self.namespace:
            mount += ",volume-subpath=" + self.namespace
            script = self._namespace_guard(script)
        args = [*docker_argv("run"), "--rm", "-i",
                "--pull", "never", "--network", "none", "--runtime", "runc",
                "--read-only", "--cap-drop", "ALL", "--security-opt", "no-new-privileges:true",
                "--pids-limit", "32", "--memory", "64m", "--cpus", "0.25",
                "--env", "NVIDIA_VISIBLE_DEVICES=void",
                "--mount", mount,
                "--label", "com.docker.compose.project=" + self.project,
                "--label", "com.docker.compose.service=build-control"]
        if self.namespace:
            args.extend(["--mount", "type=volume,src=" + self.volume
                         + ",dst=/registry,readonly,volume-nocopy"])
        args.extend(["--user", "0:0" if initialize else "65532:65532"])
        if initialize:
            args.extend(["--cap-add", "CHOWN", "--cap-add", "FOWNER", "--cap-add", "DAC_OVERRIDE"])
        # Source labels authenticate this short-lived helper as part of the
        # selected group. Keep them separate from volume labels: adding a new
        # container proof must not invalidate an existing persistent cache.
        from docker_compose_identity import source_labels
        for key, value in {**self.labels, **source_labels(self.identity)}.items():
            args.extend(["--label", key + "=" + value])
        if name:
            args.extend(["--name", name])
        return [*args, "--entrypoint", "/bin/bash", self.image, "-euo", "pipefail", "-c", script]

    @staticmethod
    def path(relative):
        path = PurePosixPath(relative)
        if (not re.fullmatch(r"[a-zA-Z0-9_./-]+", str(path)) or path.is_absolute()
                or ".." in path.parts or str(path) == "."):
            raise BuildControlError("Invalid control-volume relative path")
        return "/control/" + str(path)

    def _namespace_guard(self, script):
        if not self.namespace:
            return script
        return ("test \"$(sha256sum /registry/namespaces/current.json | cut -d' ' -f1)\" = '"
                + self.namespace_registry_sha256 + "'; " + script)

    def _inspect_operation_helper(self, operation, *, expected_id=None):
        receipt = operation.get("receipt") if isinstance(operation, dict) else None
        attempt = receipt.get("attempt") if isinstance(receipt, dict) else None
        name = receipt.get("helper_container") if isinstance(receipt, dict) else None
        if (not isinstance(attempt, str) or not re.fullmatch(r"[0-9a-f]{32}", attempt)
                or name != "fullmag-control-" + attempt):
            raise ControlOutcomeUnknown("Active operation has no exact control-helper identity")
        target = expected_id or name
        import docker_retirement_podman as retirement_podman
        binding = current_engine()
        native_retirement = receipt.get("phase") == "cache-retirement" and retirement_podman.selected()
        # Retirement compares both observations by immutable ID. Other DEV
        # operations consume the native image and subpaths directly.
        podman = binding is not None and binding.engine == "podman" and not native_retirement
        try:
            if podman:
                rows = [native_helper(binding, target)]
                images = json.loads(docker_capture("image", "inspect", self.image, timeout=60).stdout)
                if (not isinstance(images, list) or len(images) != 1
                        or not re.fullmatch(r"sha256:[0-9a-f]{64}", images[0]["Id"])
                        or rows[0].get("Image") not in {images[0]["Id"], images[0]["Id"][7:]}):
                    raise ControlOutcomeUnknown("Podman control helper image differs")
            else:
                rows = json.loads(docker_capture("inspect", target, timeout=60).stdout)
        except Exception as error:
            raise ControlOutcomeUnknown(
                "Active operation control-helper observation failed; resources retained"
            ) from error
        if not isinstance(rows, list) or len(rows) != 1:
            raise ControlOutcomeUnknown("Active operation control helper is ambiguous; resources retained")
        row = rows[0]
        identifier = row.get("Id") if isinstance(row, dict) else None
        config = row.get("Config") if isinstance(row, dict) else None
        labels = config.get("Labels") if isinstance(config, dict) else None
        state = row.get("State") if isinstance(row, dict) else None
        host = row.get("HostConfig") if isinstance(row, dict) else None
        expected_labels = {
            "com.docker.compose.project": self.project,
            "com.docker.compose.service": "build-control",
            **self.labels,
        }
        from docker_compose_identity import source_labels
        expected_labels.update(source_labels(self.identity))
        if (not isinstance(identifier, str) or not re.fullmatch(r"[0-9a-f]{64}", identifier)
                or (expected_id is not None and identifier != expected_id)
                or row.get("Name") != (name if podman else "/" + name)
                or not isinstance(config, dict) or (not podman and not native_retirement and config.get("Image") != self.image)
                or config.get("Entrypoint") != ["/bin/bash"]
                or config.get("User") != "65532:65532"
                or not isinstance(labels, dict)
                or any(labels.get(key) != value for key, value in expected_labels.items())
                or not isinstance(state, dict) or state.get("Running") is not True
                or type(state.get("Pid")) is not int or state["Pid"] <= 0
                or not isinstance(host, dict) or host.get("NetworkMode") != "none"):
            raise ControlOutcomeUnknown(
                "Active operation control helper no longer matches its pinned identity; resources retained"
            )
        mounts = row.get("Mounts")
        control_mounts = [mount for mount in mounts if isinstance(mount, dict)
                          and mount.get("Destination") == "/control"] if isinstance(mounts, list) else []
        expected_mount_count = 2 if self.namespace else 1
        if (not isinstance(mounts, list) or len(mounts) != expected_mount_count
                or len(control_mounts) != 1 or control_mounts[0].get("Type") != "volume"
                or control_mounts[0].get("Name") != self.volume
                or control_mounts[0].get("RW") is not True):
            raise ControlOutcomeUnknown(
                "Active operation control helper has a different control-volume mount; resources retained"
            )
        if self.namespace:
            registry_mounts = [mount for mount in mounts if isinstance(mount, dict)
                               and mount.get("Destination") == "/registry"] if isinstance(mounts, list) else []
            if (len(registry_mounts) != 1 or registry_mounts[0].get("Type") != "volume"
                    or registry_mounts[0].get("Name") != self.volume
                    or registry_mounts[0].get("RW") is not False):
                raise ControlOutcomeUnknown(
                    "Active operation control helper has a different namespace-registry mount; resources retained"
                )
        command = config.get("Cmd")
        phase = receipt.get("phase")
        expected_command = [
            "-euo", "pipefail", "-c",
            self._namespace_guard(self.operation_script(phase, attempt)),
        ] if isinstance(phase, str) else None
        if command != expected_command:
            raise ControlOutcomeUnknown(
                "Active operation control helper command no longer matches its lease; resources retained"
            )
        if native_retirement:
            try:
                retirement_podman.verify_helper(row, self.image, self.namespace)
            except Exception as error:
                raise ControlOutcomeUnknown(
                    "Podman could not confirm the retirement helper identity; resources retained"
                ) from error
            return identifier
        # Docker carries the requested subpath in HostConfig. Libpod reports
        # effective subpaths directly and canonicalizes the configured image.
        if podman:
            if (host.get("Privileged") is not False or host.get("ReadonlyRootfs") is not True
                    or row.get("EffectiveCaps") not in (None, [])
                    or control_mounts[0].get("SubPath", "") != self.namespace
                    or (self.namespace and registry_mounts[0].get("SubPath", "") != "")):
                raise ControlOutcomeUnknown("Podman helper exceeds the pinned mount or privilege scope")
            host_mounts = []
        else:
            host_mounts = host.get("Mounts")
        if not podman and (not isinstance(host_mounts, list) or len(host_mounts) != expected_mount_count):
            raise ControlOutcomeUnknown(
                "Active operation helper HostConfig mounts are incomplete; resources retained"
            )
        if (not podman and host.get("Binds") not in (None, [])) or host.get("Tmpfs") not in (None, {}):
            raise ControlOutcomeUnknown(
                "Active operation helper has an unexpected additional mount; resources retained"
            )
        expected_targets = {"/control": (False, self.namespace or None)}
        if self.namespace:
            expected_targets["/registry"] = (True, None)
        for mount in host_mounts:
            if not isinstance(mount, dict):
                raise ControlOutcomeUnknown("Active operation helper mount is malformed; resources retained")
            target_path = mount.get("Target")
            expected = expected_targets.get(target_path)
            options = mount.get("VolumeOptions")
            expected_read_only, expected_subpath = expected if expected is not None else (None, None)
            actual_subpath = options.get("Subpath") if isinstance(options, dict) else None
            actual_read_only = mount["ReadOnly"] if "ReadOnly" in mount else False
            if (expected is None or mount.get("Type") != "volume"
                    or mount.get("Source") != self.volume
                    or type(actual_read_only) is not bool
                    or actual_read_only is not expected_read_only
                    or not isinstance(options, dict) or options.get("NoCopy") is not True
                    or actual_subpath != expected_subpath):
                raise ControlOutcomeUnknown(
                    "Active operation helper HostConfig mount differs from its pinned namespace; resources retained"
                )
        return identifier

    def _pin_operation_helper(self, operation):
        logger = operation.get("logger")
        if not operation.get("lease_ready") or logger is None or logger.poll() is not None:
            raise ControlOutcomeUnknown("Control helper exited before its lease identity was pinned")
        identifier = self._inspect_operation_helper(operation)
        if logger.poll() is not None:
            raise ControlOutcomeUnknown("Control helper logger exited while its identity was pinned")
        operation["helper_container_id"] = identifier
        return identifier

    def _assert_live_operation_helper(self, operation):
        if self._active_operation is not operation:
            raise ControlOutcomeUnknown("No active control-helper lease is available; resources retained")
        logger = operation.get("logger")
        if logger is None or logger.poll() is not None:
            raise ControlOutcomeUnknown("Active operation logger exited; resources retained")
        identifier = operation.get("helper_container_id")
        if not isinstance(identifier, str):
            raise ControlOutcomeUnknown("Active operation helper ID is not pinned; resources retained")
        if not re.fullmatch(r"[0-9a-f]{64}", identifier):
            raise ControlOutcomeUnknown("Active operation helper ID pin is malformed; resources retained")
        return identifier

    def _read_control_bytes_from_operation(self, operation, path, maximum, timeout):
        identifier = self._assert_live_operation_helper(operation)
        script = self._namespace_guard(control_read_script(path, maximum))
        command = [*docker_argv("exec"), "--user", "65532:65532", identifier,
                   "/bin/bash", "-euo", "pipefail", "-c", script]
        try:
            result = bounded_capture(
                command, timeout=timeout, maximum=maximum + 64 * 1024
            )
        except BaseException as error:
            try:
                self._assert_live_operation_helper(operation)
            except BaseException as status_error:
                raise ControlOutcomeUnknown(
                    "Control read failed and the pinned helper state is no longer observable; resources retained: "
                    + str(error)
                ) from error
            raise
        else:
            # A failed exec observation never falls back to a fresh helper.
            self._assert_live_operation_helper(operation)
        return result

    def read_bytes(self, relative, *, optional=False, maximum=MAX_DOCUMENT_BYTES, timeout=90):
        path = self.path(relative)
        script = control_read_script(path, maximum)
        operation = self._active_operation
        if operation is None:
            result = bounded_capture(
                self.helper_args(script), data=b"", timeout=timeout,
                maximum=maximum + 64 * 1024,
            )
        else:
            result = self._read_control_bytes_from_operation(operation, path, maximum, timeout)
        if optional and result.returncode == 44:
            return None
        if result.returncode:
            raise BuildControlError(
                result.stderr.decode("utf-8", "replace")[-1024:]
                or "Control-volume read failed"
            )
        raw = bytes(result.stdout)
        if len(raw) > maximum:
            raise BuildControlError("Control document exceeds its byte budget")
        return raw

    def write(self, relative, value):
        self.write_bytes(relative, canonical(value) + b"\n")

    def write_bytes(self, relative, data):
        if not isinstance(data, bytes):
            raise BuildControlError("Control-volume files require explicit bytes")
        if len(data) > MAX_DOCUMENT_BYTES:
            raise BuildControlError("Control document exceeds its byte budget")
        path = self.path(relative)
        if relative == "activation/history-v1" or relative.startswith("activation/history-v1/"):
            raise BuildControlError("Archived activation records are immutable")
        archive_guard = ""
        activation = re.match(r"/control/activation/attempts/([0-9a-f]{32})(?:/|$)", path)
        if activation is not None:
            history = "/control/activation/history-v1"
            archived = history + "/" + activation[1]
            archive_guard = (
                f"test ! -L {history}; if test -e {history}; then test -d {history}; "
                f"test \"$(readlink -f {history})\" = {history}; fi; "
                f"test ! -L {archived}; test ! -e {archived}; "
            )
        parent = str(PurePosixPath(path).parent)
        script = (archive_guard + f"umask 027; mkdir -p '{parent}'; "
                  f"test \"$(readlink -f '{parent}')\" = '{parent}'; test ! -L '{path}'; "
                  f"if test -e '{path}'; then test -f '{path}'; test $(stat -c %h '{path}') = 1; fi; "
                  f"t=$(mktemp '{parent}/.publish.XXXXXXXX'); "
                  "trap 'rm -f -- \"$t\"' EXIT; cat > \"$t\"; sync \"$t\"; "
                  f"mv -T -- \"$t\" '{path}'; sync '{parent}'")
        cache_record = (relative == "backend/group-storage.json"
                        or re.fullmatch(r"development/attempts/[0-9a-f]{32}/backend-cache\.json", relative) is not None)
        service_record = re.fullmatch(r"development/attempts/[0-9a-f]{32}/(compose|receipt)\.json", relative)
        verification_log = re.fullmatch(r"verification/attempts/[0-9a-f]{32}/(stdout|stderr)\.log", relative)
        operation = self._active_operation if cache_record or service_record or verification_log else None
        if verification_log and operation is None:
            raise ControlOutcomeUnknown("Verification logs require their original operation lease")
        starting = service_record and operation is not None and operation["receipt"].get("state") == "starting-services"
        phase = "verification" if verification_log else "development"
        # Log publication is synchronous with the original lease. A separate docker run
        # can outlive a disconnected client and write after a failure was recorded.
        leased_write = verification_log is not None or (
            operation is not None and operation["receipt"].get("phase") == "development" and (cache_record or starting)
        )
        if leased_write:
            identifier = self._assert_live_operation_helper(operation)
            token = operation["receipt"].get("attempt")
            if (not isinstance(token, str) or not re.fullmatch(r"[0-9a-f]{32}", token)
                    or operation["receipt"].get("phase") != phase
                    or operation.get("root") != phase + "/attempts/" + token
                    or ((starting or verification_log) and relative.rsplit("/", 1)[0] != operation["root"])
                    or (cache_record and relative not in ("backend/group-storage.json", operation["root"] + "/backend-cache.json"))):
                raise ControlOutcomeUnknown(f"{phase.capitalize()} publication differs from its lease; resources retained")
            attempt_path = self.path(operation["root"])
            active = shlex.quote(self.path("active"))
            terminal = shlex.quote(attempt_path + "/terminal.json")
            guard = (cache_publication_lock(attempt_path)
                     + f'test -f {active}; test ! -L {active}; test "$(stat -c %h {active})" = 1; '
                     + f'test "$(cat {active})" = {token}; test ! -e {terminal}; test ! -L {terminal}; ')
            command = [*docker_argv("exec"), "-i", "--user", "65532:65532", identifier,
                       "/bin/bash", "-euo", "pipefail", "-c", self._namespace_guard(guard + script)]
        else:
            command = self.helper_args(script)
        result = bounded_capture(command, data=data, timeout=90)
        if leased_write:
            self._assert_live_operation_helper(operation)
            if result.returncode:
                raise ControlOutcomeUnknown(f"{phase.capitalize()} publication was not acknowledged; resources retained: "
                                            + result.stderr.decode("utf-8", "replace")[-1024:])
        if result.returncode:
            raise BuildControlError(result.stderr.decode("utf-8", "replace"))

    def read(self, relative, *, optional=False):
        raw = self.read_bytes(relative, optional=optional)
        if raw is None:
            return None
        return json.loads(raw)

    def read_pinned_resume_evidence(
        self,
        parent_attempt: str,
        config_sha256: str,
        backend_started_at: str,
        helper_image: str,
    ) -> dict[str, object]:
        from docker_volume_pre_admission_selector import read_pinned_resume_evidence

        return read_pinned_resume_evidence(
            self,
            parent_attempt=parent_attempt,
            config_sha256=config_sha256,
            backend_started_at=backend_started_at,
            helper_image=helper_image,
        )

    @staticmethod
    def _line(process, timeout=90):
        messages = queue.Queue(maxsize=1)
        def read():
            messages.put(process.stdout.readline())
        threading.Thread(target=read, daemon=True).start()
        try:
            line = messages.get(timeout=timeout)
        except queue.Empty as error:
            raise BuildControlError("Control helper outcome unknown; named resources retained") from error
        if not line:
            raise ControlHelperExited("Control helper exited before acknowledging its durable lease")
        return line.decode("utf-8", "replace").strip()

    def operation_script(self, phase, token):
        """Return the image-owned lease protocol for one admitted operation.

        Keep this in one place so recovery can authenticate an already-running
        helper's command instead of reproducing a similar shell script.  The
        helper remains the only writer allowed to remove ``/control/active``.
        """
        if not re.fullmatch(r"[a-z][a-z0-9-]+", phase):
            raise BuildControlError("Invalid build phase")
        if not re.fullmatch(r"[0-9a-f]{32}", token):
            raise BuildControlError("Invalid operation token")
        attempt_limit = _attempt_limit(phase)
        path = self.path(f"{phase}/attempts/{token}")
        admission = "umask 027; exec 9>/control/operation.lock; flock -n 9; "
        if self.namespace:
            admission = ("umask 027; exec 9</registry/operation.lock; flock -n 9; "
                         "test \"$(stat -c '%d:%i' /control/operation.lock)\" = "
                         "\"$(stat -c '%d:%i' /registry/operation.lock)\"; "
                         "test \"$(sha256sum /registry/namespaces/current.json | cut -d' ' -f1)\" = '"
                         + self.namespace_registry_sha256 + "'; ")
        if phase != "cache-retirement":
            admission += "test ! -e /control/cache-retirement/closing.json; test ! -L /control/cache-retirement/closing.json; "
        count = f"$(find /control/{phase}/attempts -mindepth 1 -maxdepth 1 -type d | wc -l)"
        capacity = f"test {count} -lt {attempt_limit}; "
        if phase in {"verification", "activation"}:
            capacity = (
                f"attempts={count}; "
                f'if test "$attempts" -ge {attempt_limit}; then '
                f"echo '{_window_message(phase)}'; exit 1; fi; "
            )
        return (admission +
                "test ! -e /control/active; "
                f"mkdir -p /control/{phase}/attempts; "
                f"test \"$(readlink -f /control/{phase}/attempts)\" = '/control/{phase}/attempts'; "
                f"{capacity}"
                f"mkdir '{path}'; printf '%s\\n' '{token}' > /control/active; "
                "sync /control; printf 'READY\\n'; "
                f"{{ head -c {MAX_LOG_BYTES}; cat > /dev/null; }} > '{path}/build.log'; "
                f"sync '{path}/build.log'; printf 'LOGGED\\n'; "
                f"until test -f '{path}/terminal.json'; do sleep 1; done; "
                "rm /control/active; sync /control")

    def _reserve(self, operation, *, image_miss=False):
        binding = current_engine()
        if binding is None or binding.engine != "podman":
            return
        import podman_admission as admission
        try:
            admission.begin(binding, operation, control=self, image_miss=image_miss)
            if "disk_grant" in operation:
                admission.recheck(operation)
                self.write(operation["root"] + "/receipt.json", operation["receipt"])
        except (RuntimeError, ValueError, OSError) as error:
            raise BuildControlError(f"Podman disk admission refused. {error}") from error

    def require_build_space(self, *, operation=None):
        """Take a fresh full-reserve measurement immediately before BuildKit."""
        space = dict(self.space())
        if operation is not None:
            operation["receipt"]["filesystem_before_build"] = space
        _check_podman_graph_space("image build admission refused", measurement=space)
        _assert_free_space(space, MIN_FREE_BUILD_BYTES, "admission refused")
        if operation is not None:
            self._reserve(operation, image_miss=True)
        return space

    @contextmanager
    def operation(self, phase, inputs, *, minimum_free_bytes=MIN_FREE_BUILD_BYTES):
        # Direct QA and recovery entry points also use this path. A decorator on
        # the generator alone would release the binding before its first IO.
        with command_scope(), ExitStack() as gate:
            if phase != "cache-retirement" and _worktree_writer(self):
                gate.enter_context(_startup_gate(self))
            with BuildControl._operation(self, phase, inputs, minimum_free_bytes, gate) as operation:
                yield operation

    @contextmanager
    def _operation(self, phase, inputs, minimum_free_bytes, gate):
        if not isinstance(phase, str) or phase not in CONTROL_WRITERS:
            raise BuildControlError("Unregistered build phase")
        idle_stop = _idle_stop_request(phase, inputs) and minimum_free_bytes == MIN_FREE_CONTROL_BYTES
        if (type(minimum_free_bytes) is not int
                or minimum_free_bytes < MIN_FREE_CONTROL_BYTES
                or (minimum_free_bytes < MIN_FREE_BUILD_BYTES
                    and phase not in CACHE_ONLY_PHASES and not idle_stop)):
            raise BuildControlError("Invalid build-space admission for operation phase")
        console_id = os.environ.get("FULLMAG_CONSOLE_SESSION_ID")
        if console_id is not None:
            if not re.fullmatch(r"[0-9a-f]{32}", console_id):
                raise BuildControlError("Invalid console session identity")
            if os.environ.get("FULLMAG_CONSOLE_CANCEL_REQUESTED") == console_id:
                raise BuildControlError("Console startup cancelled before the next managed operation")
            if "console_session_id" in inputs and inputs["console_session_id"] != console_id:
                raise BuildControlError("Console session identity differs from operation inputs")
            inputs = {**inputs, "console_session_id": console_id}
        token = uuid.uuid4().hex
        root = f"{phase}/attempts/{token}"
        path = self.path(root)
        name = "fullmag-control-" + token
        # The advisory lease and durable active marker cover the entire daemon
        # operation. An interrupted host cannot silently free an unknown build.
        script = self.operation_script(phase, token)
        space_before = _idle_stop_headroom(self) if idle_stop else self.space()
        _assert_free_space(space_before, minimum_free_bytes, "admission refused")
        logger = subprocess.Popen(self.helper_args(script, name=name), stdin=subprocess.PIPE,
                                  stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        receipt = {"schema": "fullmag.docker-build-operation.v1", "phase": phase,
                   "state": "starting", "attempt": token, "compose_project": self.project,
                   "control_volume": self.volume, "helper_container": name,
                   "inputs": inputs, "started_at": time.time(),
                   "log_byte_limit": MAX_LOG_BYTES,
                   "attempt_limit": _attempt_limit(phase),
                   "build_data_qualification": "NOT VERIFIED",
                   "minimum_free_bytes": minimum_free_bytes,
                   "filesystem_before": space_before}
        if self.namespace:
            receipt.update(control_namespace=self.namespace,
                           namespace_registry_sha256=self.namespace_registry_sha256)
        operation = {"receipt": receipt, "root": root, "logger": logger, "daemon_pending": False, "lease_ready": False}
        # A refused retry has its own durable terminal but must not supersede
        # the pinned start until its read-only handoff has passed under lease.
        continuation = inputs.get("completed_recreation")
        if (phase == "development" and isinstance(continuation, dict)
                and "failed_start_sha256" in continuation and "terminal_observation" in inputs):
            operation["terminal_retry_pending"] = True
        writer = None
        try:
            try:
                first = self._line(logger)
            except ControlHelperExited as error:
                # Recoveries authenticate a live helper by its exact command,
                # so explain the refusal here instead of changing that script.
                from docker_orphaned_lease import active_lease_error
                try:
                    logger.wait(timeout=30)  # The refused helper is not a remaining consumer.
                except subprocess.TimeoutExpired:
                    pass
                conflict = active_lease_error(self)
                if conflict is None:
                    raise
                raise conflict from error
            if phase == "activation" and first == _window_message(phase):
                raise ActivationWindowFull(first)
            if first != "READY":
                raise BuildControlError("Control helper admission failed: " + first)
            operation["lease_ready"] = True
            operation["helper_container_id"] = self._pin_operation_helper(operation)
            if self._active_operation is not None:
                raise ControlOutcomeUnknown("A control operation is already active on this BuildControl")
            try:
                writer = begin_write(CONTROL_WRITERS[phase], token, operation)
            except ValueError as error:
                raise ControlOutcomeUnknown("Control writer could not bind its lease") from error
            operation["writer_lease"] = writer
            self._active_operation = operation
            # The pinned control helper now owns the operation lease. Never
            # hold the host registry lock during allocation or compilation.
            gate.close()
            if idle_stop:
                receipt["idle_stop_headroom"] = _idle_stop_headroom(self)
            if not idle_stop and current_engine() is not None:
                self._reserve(operation)
            if "disk_grant" not in operation:
                self.write(root + "/receipt.json", receipt)
            yield operation
            if operation.get("disk_producer_pending"):
                raise ControlOutcomeUnknown("Detached Podman producer termination has not been observed")
        except BaseException as error:
            receipt.update(error=str(error), finished_at=time.time())
            if operation.get("disk_producer_pending"):
                receipt["state"] = "outcome-unknown-resources-retained"
            elif receipt.get("state") not in {"succeeded", "failed-confirmed"}:
                receipt["state"] = ("outcome-unknown-resources-retained" if operation["daemon_pending"] or isinstance(error, (ControlOutcomeUnknown, KeyboardInterrupt, SystemExit))
                                    else "failed-confirmed")
            if logger.stdin and not logger.stdin.closed:
                logger.stdin.close()
            # Unknown daemon outcomes deliberately retain the helper's lease.
            if operation["lease_ready"]:
                self.write(root + "/receipt.json", receipt)
            raise
        finally:
            try:
                if writer is not None and receipt.get("state") in {"succeeded", "failed-confirmed"}:
                    if logger.stdin and not logger.stdin.closed:
                        logger.stdin.close()
                    if self._line(logger) != "LOGGED":
                        raise BuildControlError("Build log was not durably acknowledged")
                    receipt["finished_at"] = time.time()
                    receipt["filesystem_after"] = self.space()
                    if idle_stop:
                        receipt["filesystem_after"] = dict(receipt["filesystem_after"], minimum_free_bytes=minimum_free_bytes)
                    if "disk_grant" in operation:
                        receipt["disk_dispatch_confirmed"] = not operation["daemon_pending"]
                    try:
                        evidence = finish_write(writer, receipt["state"], receipt)
                    except ValueError as error:
                        raise ControlOutcomeUnknown("Control writer terminal differs from its lease") from error
                    self.write(root + "/receipt.json", receipt)
                    self.write(root + "/terminal.json", receipt)
                    if receipt["state"] == "succeeded" or not operation.get("terminal_retry_pending"):
                        self.write(phase + "/current.json", receipt)
                    if receipt["state"] == "succeeded":
                        self.write(phase + "/verified.json", receipt)
                    if logger.wait(timeout=30) != 0:
                        raise BuildControlError("Control lease finalization failed")
                    operation["writer_receipt"] = evidence
                    if "disk_grant" in operation:
                        import podman_admission as admission
                        try:
                            # wait() has confirmed the helper observed terminal.json
                            # and released the lease. Never exec into it again.
                            if hashlib.sha256(canonical(receipt) + b"\n").hexdigest() != evidence.sha256:
                                raise BuildControlError("Changed terminal writer evidence")
                            admission.finish(current_engine(), operation, receipt)
                        except (RuntimeError, ValueError, OSError) as error:
                            raise ControlOutcomeUnknown("Podman reservation settlement not confirmed") from error
                summary = {key: receipt[key] for key in ("phase", "state", "attempt", "compose_project",
                           "control_volume", "image_id", "cache_hit", "backend_package_cache_hit", "config_sha256", "url", "error") if key in receipt}
                mirror_console(json.dumps(summary, indent=2, ensure_ascii=False) + "\n")
            finally:
                if self._active_operation is operation:
                    self._active_operation = None

    def build(self, operation, document, service):
        if operation.get("receipt", {}).get("inputs", {}).get("idle_stop_only") is True:
            raise BuildControlError("An idle stop lease cannot build an image")
        command = [*docker_argv("compose"), "--project-name",
                   self.project, "-f", "-", "build", service]
        operation["daemon_pending"] = True
        binding = current_engine()
        options = {}
        if binding and binding.engine == "podman":
            # Use Compose's engine build endpoint. A nested Docker BuildKit
            # daemon would require privileges outside the rootless cgroup.
            options["env"] = dict(os.environ, DOCKER_BUILDKIT="0", COMPOSE_BAKE="false")
            operation["receipt"]["image_builder"] = "podman"
        elif binding and operation["receipt"].get("toolchain_source") == "producer":
            builder = "desktop-linux" if binding.endpoint.startswith("npipe://") else "default"
            options["env"] = dict(os.environ, BUILDX_BUILDER=builder, COMPOSE_BAKE="false", DOCKER_BUILDKIT="1")
            operation["receipt"]["image_builder"] = builder
        process = subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                   stderr=subprocess.STDOUT, **options)
        process.stdin.write(canonical(document))
        process.stdin.close()
        console_open = True
        try:
            while chunk := process.stdout.read1(65536):
                operation["logger"].stdin.write(chunk)
                operation["logger"].stdin.flush()
                if console_open:
                    console_open = mirror_console(chunk)
            code = process.wait()
        except BaseException:
            # Terminating this client would not prove BuildKit stopped. Retain
            # the durable active marker and lease for explicit reconciliation.
            raise
        operation["receipt"]["exit_code"] = code
        if code and binding and binding.engine == "podman":
            raise ControlOutcomeUnknown(f"Podman build client exited {code}, engine outcome unknown")
        operation["daemon_pending"] = False
        if code:
            operation["receipt"]["state"] = "failed-confirmed"
            raise BuildControlError(f"Compose build failed (exit {code}); Docker data retained")
        return code


def _volume_build_tag(project, repository, digest):
    # Compose labels each export with its project, even for identical inputs.
    # Worktree tags share the parent alias namespace retired by worktree-close.
    # Keep the main checkout's existing tags for cleanup helpers and cache trim.
    prefix = "" if project == "fullmag-master" else project + "-"
    return f"fullmag/{prefix}{repository}:inputs-{digest[:24]}"


@managed_engine
def build_volume_toolchain(repo):
    """Build the canonical dependency Dockerfile without host staging/receipts."""
    import fullmag_storage as storage
    from bootstrap_docker_toolchain import tracked_input_files, read_input, DEPENDENCY_MANIFEST
    require_host()
    repo = validate_host_path(Path(repo).absolute(), "source checkout").resolve(strict=True)
    from docker_compose_identity import compose_source_identity
    identity = compose_source_identity(repo)
    local_volume(repo)
    validate_linux_mounts({repo: "toolchain build context"})
    configured = toolchain_configuration(repo, identity, direct_dev=True)
    service = configured["services"]["fem-gpu-toolchain"]
    build = service["build"]
    if (configured.get("name") != identity["project_name"]
            or set(configured["services"]) != {"fem-gpu-toolchain"}
            or Path(build["context"]).resolve() != repo
            or build.get("dockerfile") != "docker/fem-gpu/Dockerfile"
            or build.get("target") != "fem-gpu-dev"):
        raise BuildControlError("Toolchain route/source/project differs from the canonical Compose contract")
    helper = build["args"]["FULLMAG_CUDA_BASE_IMAGE"]
    if not re.fullmatch(r"[^\s]+@sha256:[0-9a-f]{64}", helper):
        raise BuildControlError("CUDA bootstrap image must be pinned by digest")
    # The control helper itself is pulled only when it is absent. Do not call
    # prepare() first: its --pull never helper cannot run on a cold host.
    probe_spec = {"name": identity["project_name"], "services": {"build-control": {
        "image": helper, "runtime": "runc", "environment": {"NVIDIA_VISIBLE_DEVICES": "void"}}}}
    helper_present = not docker_capture("image", "inspect", helper, allow_failure=True).returncode
    graph_before_pull = None
    cold_generation = None
    if not helper_present:
        binding = current_engine()
        if os.name == "nt" or (binding and binding.engine == "docker" and binding.windows_desktop_id):
            BuildControl.assert_windows_pre_pull_space()
        else:
            graph_before_pull = _check_podman_graph_space("cold helper pull admission refused")
        binding = current_engine()
        if binding and binding.engine == "podman":
            import podman_admission
            from types import SimpleNamespace
            with ExitStack() as cold:
                if identity.get("checkout_kind") == "worktree":
                    opening = SimpleNamespace(identity=identity)
                    cold.enter_context(_startup_gate(opening))
                    cold_generation = opening._worktree_generation
                podman_admission.pull(binding, identity["project_name"], helper, probe_spec)
        else:
            compose_capture(probe_spec, "pull", "build-control", timeout=1800)
    elif (binding := current_engine()) is not None and binding.engine == "podman":
        import podman_admission
        podman_admission.recover_pull(binding, identity["project_name"], helper)
    # Namespace authentication itself runs a --pull never helper. Resolve it
    # only after the pinned image exists, including when an existing group's
    # control volume survived an operator's image cleanup.
    control = BuildControl(identity, helper)
    if cold_generation is not None:
        control._worktree_generation = cold_generation
    control.prepare(minimum_free_bytes=(MIN_FREE_CONTROL_BYTES if helper_present
                                        else MIN_FREE_BUILD_BYTES))

    def inputs():
        return [{"path": p.as_posix(), "sha256": hashlib.sha256(read_input(repo, p)).hexdigest()}
                for p in tracked_input_files(repo)]

    manifest = inputs()
    eligible = {entry["path"] for entry in manifest}
    from bootstrap_docker_toolchain import input_files
    if {path.as_posix() for path in input_files(repo)} != eligible:
        raise BuildControlError("Untracked dependency inputs require explicit Git staging before build")
    source_identity = {"source_inputs": manifest, "build_args": build.get("args", {}),
                       "target": build["target"]}
    cuda_target = receipt_dev_cuda_target({"inputs": source_identity}, required=True)
    digest = build_input_digest(source_identity)
    service["image"] = _volume_build_tag(control.project, "fem-gpu-toolchain", digest)
    binding = current_engine()
    if binding and binding.engine == "podman":
        build.setdefault("labels", {})["com.docker.compose.project"] = control.project
    from docker_toolchain_catalog import VerifiedImage, catalog_session
    # Keep the digest gate through operation finalization. Waiting consumers
    # cannot observe an anchor without its immutable terminal receipt.
    with catalog_session(binding, control, source_identity, service) as catalog, \
            control.operation("toolchain", source_identity, minimum_free_bytes=MIN_FREE_CONTROL_BYTES) as operation:
        operation["receipt"].update(state="building", source_commit=storage.git(repo, "rev-parse", "HEAD"),
                                    source_digest=digest)
        if graph_before_pull is not None:
            operation["receipt"]["podman_graph_before_pull"] = graph_before_pull
        previous = (control.read("toolchain/verified.json", optional=True)
                    or control.read("toolchain/current.json", optional=True))
        cached = (isinstance(previous, dict) and previous.get("state") == "succeeded"
                  and previous.get("source_digest") == digest
                  and previous.get("compose_project") == identity["project_name"]
                  and previous.get("control_volume") == control.volume
                  and re.fullmatch(r"sha256:[0-9a-f]{64}", previous.get("image_id", "")))
        if cached:
            cached = _exact_local_image_id(previous["image_id"], previous["image_id"])
        sharing = False
        if catalog is not None:
            hit = catalog.select(operation)
            if isinstance(hit, VerifiedImage):
                previous = {"image_id": hit.image_id}
                cached = sharing = True
                operation["receipt"]["toolchain_source"] = "catalog"
            elif cached and "toolchain_pin" not in previous:
                # A warm private v1 image has no independently verifiable
                # producer labels. Never promote it by retagging.
                operation["receipt"]["toolchain_source"] = "legacy-private"
            else:
                cached, sharing = False, True
                build.setdefault("labels", {}).update(catalog.labels(operation))
                operation["receipt"]["toolchain_source"] = "producer"
        elif cached and "toolchain_pin" in previous:
            # A disabled pilot cannot convert a shared ID to a private grant.
            cached = False
        parent_attempt = os.environ.get("FULLMAG_DEV_TOOLCHAIN_PARENT_ATTEMPT")
        plan, extension = configured, None
        if not cached and parent_attempt is not None:
            if not binding or binding.engine != "podman" or catalog is not None:
                raise BuildControlError("A private toolchain extension requires Podman without catalog sharing")
            import docker_toolchain_extension
            plan, extension = docker_toolchain_extension.prepare(
                repo, control, source_identity, previous, parent_attempt, configured)
            operation["receipt"]["private_extension"] = extension
        control.write(operation["root"] + "/compose.json", plan)
        operation["receipt"]["cache_hit"] = bool(cached)
        if not cached:
            control.require_build_space(operation=operation)
            control.build(operation, plan, "fem-gpu-toolchain")
        if inputs() != manifest or {path.as_posix() for path in input_files(repo)} != eligible:
            raise BuildControlError("Dependency inputs changed during BuildKit build")
        # A cached pre-isolation image may never have had the new project tag.
        reference = previous["image_id"] if cached else service["image"]
        image = json.loads(docker_capture("image", "inspect", reference).stdout)
        if len(image) != 1 or not re.fullmatch(r"sha256:[0-9a-f]{64}", image[0].get("Id", "")):
            raise BuildControlError("Toolchain has no immutable image identity")
        # The image-owned manifest is observed through an isolated helper;
        # its only durable copy outside the image belongs to the control volume.
        args = control.helper_args("cat '" + DEPENDENCY_MANIFEST + "'")
        if cached and image[0]["Id"] != reference:
            raise BuildControlError("Dependency image changed before manifest observation")
        if sharing:
            catalog.preflight(operation, image[0])
        args[args.index(control.image)] = image[0]["Id"]
        for index, value in enumerate(args[:-1]):
            if value == "--mount" and ",readonly" not in args[index + 1]:
                args[index + 1] += ",readonly"
        installed_run = bounded_capture(args, data=b"", timeout=90)
        if installed_run.returncode or len(installed_run.stdout) > MAX_DOCUMENT_BYTES:
            raise BuildControlError("Built toolchain dependency manifest could not be read")
        installed = json.loads(installed_run.stdout)
        if (installed.get("schema") != "fullmag.docker.fem-gpu-dependencies.v1"
                or installed.get("build", {}).get("phase") != "runtime"
                or not installed.get("actual", {}).get("source_commits")):
            raise BuildControlError("Built dependency manifest is incomplete")
        declared = installed.get("declared", {})
        expected_cuda = _dev_cuda_build_args(cuda_target)
        if (declared.get("cuda", {}).get("architectures") != expected_cuda["FULLMAG_CUDA_ARCHITECTURES"]
                or declared.get("hypre", {}).get("gpu_architectures") != expected_cuda["FULLMAG_HYPRE_GPU_ARCHITECTURES"]
                or declared.get("petsc", {}).get("cuda_architectures") != expected_cuda["FULLMAG_PETSC_CUDA_ARCHITECTURES"]
                or declared.get("libceed", {}).get("cuda_architecture") != expected_cuda["FULLMAG_LIBCEED_CUDA_ARCHITECTURE"]):
            raise BuildControlError("Built dependency manifest does not attest the selected DEV CUDA target")
        manifest_sha256 = hashlib.sha256(installed_run.stdout).hexdigest()
        if extension is not None:
            if (plan, extension) != docker_toolchain_extension.prepare(
                    repo, control, source_identity, previous, parent_attempt, configured, create_alias=False):
                raise BuildControlError("Private toolchain parent or recipe changed during build")
            docker_toolchain_extension.verify(extension, image[0], installed)
        if sharing:
            catalog.confirm(operation, image[0], manifest_sha256)
        control.write("toolchain/dependency-versions.json", installed)
        operation["receipt"].update(state="succeeded", image=reference, image_id=image[0]["Id"],
                                    installed_manifest_sha256=manifest_sha256,
                                    manifest_path="toolchain/dependency-versions.json",
                                    source_digest=digest, compose_project=identity["project_name"])
    return operation["receipt"]


def runtime_context_paths(inventory, dockerignore, binding):
    """The builder and the warm-start check must fingerprint exactly the same files."""
    names = {relative for _, relative in inventory} | {dockerignore}
    if binding and binding.engine == "podman":
        names.add(".dockerignore")
    return sorted(names)


@managed_engine
def build_volume_runtime_images(repo, control, toolchain, *, helper_source_binding=None):
    """Prepare trusted wrapper layers through this project's BuildKit only."""
    from docker_dev import BASE_CONTEXT_FILES, RUNTIME_IMAGE_CONTEXT_FILES
    from bootstrap_docker_toolchain import read_input
    require_host()
    repo = validate_host_path(Path(repo).absolute(), "source checkout").resolve(strict=True)
    validate_linux_mounts({repo: "runtime image build context"})
    helper_source = None
    if helper_source_binding is not None:
        import docker_helper_source as helper_source
        try:
            helper_source_binding = helper_source.validate_binding_record(helper_source_binding)
            if Path(helper_source_binding["root"]).resolve(strict=True) != repo:
                raise helper_source.HelperSourceError("Runtime image context is not the pinned helper checkout")
            helper_source.revalidate_binding(
                helper_source_binding,
                base_context_files=BASE_CONTEXT_FILES,
                runtime_context_files=RUNTIME_IMAGE_CONTEXT_FILES,
            )
        except (OSError, helper_source.HelperSourceError) as error:
            raise BuildControlError("Pinned helper source is unavailable before runtime image build: " + str(error)) from error
    binding = current_engine(for_command=True)
    if "toolchain_pin" in toolchain:
        from docker_toolchain_catalog import verify_consumer
        verify_consumer(binding, control, toolchain)
    parent = toolchain["image_id"]
    results = {}
    for kind, inventory in (("dev", BASE_CONTEXT_FILES), ("backend", RUNTIME_IMAGE_CONTEXT_FILES)):
        if any((repo / name).exists() for name, _ in inventory):
            raise BuildControlError("Unexpected flat helper at checkout root; DEV context must use canonical helper paths")
        names = runtime_context_paths(inventory, f"docker/all-in-one/Dockerfile.{kind}.dockerignore", binding)
        def inputs():
            return [{"path": name, "sha256": hashlib.sha256(read_input(repo, name)).hexdigest()}
                    for name in names]
        manifest = inputs()
        identity = {"parent_image_id": parent, "files": manifest}
        if helper_source_binding is not None:
            identity["helper_source"] = helper_source_binding
        digest = build_input_digest(identity)
        tag = _volume_build_tag(control.project, "development-" + kind, digest)
        parent_digest = parent[7:] if parent.startswith("sha256:") else parent
        parent_ref = "fullmag/" + control.project + "-base:sha-" + parent_digest
        arguments = {"FULLMAG_DOCKER_HELPERS": "docker/all-in-one/"}
        if kind == "dev":
            arguments.update(RUNTIME_BASE=parent_ref, FULLMAG_TOOLCHAIN_IMAGE_ID=parent,
                             FULLMAG_SCRIPT_HELPERS="scripts/")
        else:
            arguments["DEV_BASE"] = parent_ref
        labels = {"org.fullmag.compose.project": control.project,
                  "org.fullmag.build.input-digest": digest}
        if binding and binding.engine == "podman":
            labels["com.docker.compose.project"] = control.project
        if helper_source_binding is not None:
            labels.update(helper_source.image_labels(helper_source_binding))
        document = {"name": control.project, "services": {"image-" + kind: {
            "image": tag, "build": {"context": str(repo),
            "dockerfile": "docker/all-in-one/Dockerfile." + kind, "args": arguments,
            "labels": labels}}}}
        with control.operation("image-" + kind, identity,
                               minimum_free_bytes=MIN_FREE_CONTROL_BYTES) as operation:
            # FROM accepts a named local reference, not Docker's raw image ID.
            # The group lease protects this content-derived alias; attest it
            # before and after BuildKit rather than trusting a mutable tag.
            docker_capture("image", "tag", parent, parent_ref)
            parent_documents = json.loads(docker_capture("image", "inspect", parent_ref).stdout)
            if (len(parent_documents) != 1 or parent_documents[0].get("Id") != parent):
                raise BuildControlError("BuildKit parent alias does not match the pinned image")
            control.write(operation["root"] + "/compose.json", document)
            previous = (control.read("image-" + kind + "/verified.json", optional=True)
                        or control.read("image-" + kind + "/current.json", optional=True))
            cached = (isinstance(previous, dict) and previous.get("state") == "succeeded"
                      and previous.get("source_digest") == digest
                      and previous.get("compose_project") == control.project
                      and previous.get("control_volume") == control.volume
                      and re.fullmatch(r"sha256:[0-9a-f]{64}", previous.get("image_id", "")))
            if cached:
                cached = _exact_local_image_id(previous["image_id"], previous["image_id"])
            operation["receipt"].update(state="building", cache_hit=bool(cached))
            if not cached:
                control.require_build_space(operation=operation)
                if helper_source_binding is not None:
                    try:
                        helper_source.revalidate_binding(
                            helper_source_binding,
                            base_context_files=BASE_CONTEXT_FILES,
                            runtime_context_files=RUNTIME_IMAGE_CONTEXT_FILES,
                        )
                    except helper_source.HelperSourceError as error:
                        raise BuildControlError("Pinned helper source changed before BuildKit: " + str(error)) from error
                control.build(operation, document, "image-" + kind)
            if helper_source_binding is not None:
                try:
                    helper_source.revalidate_binding(
                        helper_source_binding,
                        base_context_files=BASE_CONTEXT_FILES,
                        runtime_context_files=RUNTIME_IMAGE_CONTEXT_FILES,
                    )
                except helper_source.HelperSourceError as error:
                    raise BuildControlError("Pinned helper source changed during BuildKit: " + str(error)) from error
            parent_documents = json.loads(docker_capture("image", "inspect", parent_ref).stdout)
            if (inputs() != manifest
                    or len(parent_documents) != 1
                    or parent_documents[0].get("Id") != parent):
                raise BuildControlError("Runtime image inputs changed during BuildKit build")
            reference = previous["image_id"] if cached else tag
            image = json.loads(docker_capture("image", "inspect", reference).stdout)
            if len(image) != 1 or not re.fullmatch(r"sha256:[0-9a-f]{64}", image[0].get("Id", "")):
                raise BuildControlError("Runtime image has no immutable identity")
            labels = image[0].get("Config", {}).get("Labels", {})
            if (labels.get("org.fullmag.compose.project") != control.project
                    or labels.get("org.fullmag.build.input-digest") != digest):
                raise BuildControlError("Runtime image source labels differ")
            if helper_source_binding is not None:
                try:
                    helper_source.startup_hashes_from_image_labels(labels, helper_source_binding)
                except helper_source.HelperSourceError as error:
                    raise BuildControlError("Runtime image helper-source labels differ: " + str(error)) from error
            parent = image[0]["Id"]
            operation["receipt"].update(state="succeeded", source_digest=digest, image=reference,
                                        image_id=parent)
            if helper_source_binding is not None:
                operation["receipt"]["helper_source"] = helper_source_binding
        results[kind] = operation["receipt"]
    return results
