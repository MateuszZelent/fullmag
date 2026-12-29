#!/usr/bin/env python3
"""Run a batch MPI script inside the selected Docker DEV group's backend container.

Discovers the validated running ``backend`` container for the selected Fullmag
checkout/worktree through ``docker_dev_defaults`` (read-only control-volume
receipt verification) and executes:

    mpirun --allow-run-as-root --bind-to <policy> -np <np> \
        /opt/fullmag/package/bin/fullmag-bin --headless /opt/fullmag/source/<script> ...

State, workspace history, output and scratch default to ``/tmp/fullmag-mpi-<id>``.
For a single rank, ``--output-group`` reserves a fresh user-data subdirectory
for the exact input script, a CLI record and the sibling Zarr. The executable
still reads the original source mount. The runner compares the script hashes
and package hashes before and after execution. It never replaces an existing
result. The activation attempt and the publication of a newer package after
an in-place restart have distinct identities.

This runner never mutates Compose services, control volumes, or
``docker_group_ledger_bootstrap.py`` ledger/lock files.
"""
from __future__ import annotations

import argparse
from collections.abc import Sequence
import hashlib
import json
from pathlib import Path, PurePosixPath
import re
import subprocess
import sys
import time
from typing import Any
import uuid

from docker_build_control import BuildControlError, bounded_capture
from docker_dev_defaults import DiscoveryError, ScriptPins, _discover_pins, resolve_defaults
from docker_dev_host import docker_argv
from fullmag_storage import StorageError

RESULT_SCHEMA = "fullmag.docker-dev-mpi-script.v1"
CONTAINER_SOURCE_ROOT = PurePosixPath("/opt/fullmag/source")
CONTAINER_CLI_BINARY = "/opt/fullmag/package/bin/fullmag-bin"
CONTAINER_CLI_CANDIDATES = (
    "/opt/fullmag/package/bin/fullmag-bin",
    "/opt/fullmag/package/bin/fullmag-cli",
)
ALLOWED_SCRATCH_PREFIXES = ("/tmp/", "/opt/fullmag/script-output/")
VALID_BIND_TO_POLICIES = frozenset({"core", "socket", "numa", "none", "hwthread"})
MAX_MPI_RANKS = 1024
CONTAINER_ID_RE = re.compile(r"^[0-9a-f]{64}$")
SAFE_SCRATCH_RE = re.compile(r"^/[A-Za-z0-9._/-]+$")


def validate_np(value: object) -> int:
    """Validate that ``np`` is a bounded positive integer rank count."""
    if isinstance(value, bool):
        raise ValueError("np must be a positive integer, not bool")
    try:
        parsed = int(value)  # type: ignore[arg-type]
    except (TypeError, ValueError) as error:
        raise ValueError(f"np must be a positive integer: {value!r}") from error
    if parsed < 1 or parsed > MAX_MPI_RANKS:
        raise ValueError(f"np must be between 1 and {MAX_MPI_RANKS}, got {parsed}")
    return parsed


def validate_bind_to(policy: str) -> str:
    normalized = policy.strip().lower()
    if normalized not in VALID_BIND_TO_POLICIES:
        allowed = ", ".join(sorted(VALID_BIND_TO_POLICIES))
        raise ValueError(f"bind-to must be one of ({allowed}), got {policy!r}")
    return normalized


def validate_omp_threads(value: int | None) -> int | None:
    if value is None:
        return None
    if isinstance(value, bool) or value < 1 or value > MAX_MPI_RANKS:
        raise ValueError(f"omp-threads must be between 1 and {MAX_MPI_RANKS}, got {value!r}")
    return int(value)


def make_scratch_root(run_id: str | None = None) -> str:
    """Return an isolated writable scratch root under ``/tmp`` for one MPI batch run."""
    token = run_id if run_id is not None else uuid.uuid4().hex[:12]
    if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._-]{0,63}", token):
        raise ValueError(f"invalid MPI scratch run identifier: {token!r}")
    return f"/tmp/fullmag-mpi-{token}"


def validate_scratch_root(scratch_root: str) -> PurePosixPath:
    """Ensure ``scratch_root`` stays strictly inside allowed writable container roots."""
    if not isinstance(scratch_root, str) or not scratch_root.strip():
        raise ValueError("scratch_root must be a non-empty absolute POSIX path")
    normalized = scratch_root.strip().rstrip("/")
    if not SAFE_SCRATCH_RE.fullmatch(normalized):
        raise ValueError(f"scratch_root contains unsupported characters: {scratch_root!r}")
    path = PurePosixPath(normalized)
    if not path.is_absolute() or ".." in path.parts:
        raise ValueError(f"scratch_root must be an absolute path without '..': {scratch_root!r}")
    if not any(normalized.startswith(prefix) for prefix in ALLOWED_SCRATCH_PREFIXES):
        allowed = ", ".join(ALLOWED_SCRATCH_PREFIXES)
        raise ValueError(
            f"scratch_root must reside inside an allowed writable root ({allowed}), got {scratch_root!r}"
        )
    return path


def _has_cli_flag(extra_cli_args: Sequence[str], flag: str) -> bool:
    prefix = flag + "="
    return any(arg == flag or arg.startswith(prefix) for arg in extra_cli_args)


def resolve_container_script_path(source_root: Path, script: Path | str) -> str:
    """Resolve ``script`` inside ``source_root`` and return its container RO mount path."""
    root = Path(source_root).resolve(strict=True)
    raw = str(script).strip()
    if not raw:
        raise ValueError("script path must not be empty")

    # Allow an explicit container path only when its counterpart exists in source_root.
    container_prefix = str(CONTAINER_SOURCE_ROOT) + "/"
    if raw.startswith(container_prefix):
        rel_posix = PurePosixPath(raw[len(container_prefix):])
        if rel_posix.is_absolute() or ".." in rel_posix.parts:
            raise ValueError(f"script path escapes {CONTAINER_SOURCE_ROOT}: {raw}")
        host_candidate = (root / Path(*rel_posix.parts)).resolve(strict=True)
    else:
        candidate = Path(raw)
        if not candidate.is_absolute():
            candidate = root / candidate
        host_candidate = candidate.resolve(strict=True)

    try:
        relative = host_candidate.relative_to(root)
    except ValueError as error:
        raise ValueError(
            f"script path {host_candidate} must reside inside selected source root {root}"
        ) from error

    if not host_candidate.is_file():
        raise ValueError(f"script path is not a regular file: {host_candidate}")
    if any(part in {"", ".", ".."} for part in relative.parts):
        raise ValueError(f"script path contains unsafe relative segments: {relative}")

    return str(CONTAINER_SOURCE_ROOT.joinpath(*relative.parts))


def discover_backend_pins(
    repo_root: Path,
    *,
    source_root: Path | str | None = None,
    port: int | None = None,
) -> ScriptPins:
    """Resolve the validated running Compose group without mutating ledger/control state."""
    repo = Path(repo_root).resolve(strict=True)
    defaults = resolve_defaults(repo, source_root=source_root, port=port)
    requested_port = defaults.port if port is not None else None
    try:
        pins = _discover_pins(
            repo,
            defaults,
            requested_port=requested_port,
            frontend_required=True,
        )
    except DiscoveryError as gui_error:
        try:
            pins = _discover_pins(
                repo,
                defaults,
                requested_port=requested_port,
                frontend_required=False,
            )
        except DiscoveryError:
            raise gui_error
    if not CONTAINER_ID_RE.fullmatch(pins.backend_container_id):
        raise DiscoveryError("Validated DEV group did not return a valid backend container ID")
    return pins


def resolve_container_cli_binary(backend_container_id: str) -> str:
    """Resolve the packaged CLI executable inside the validated backend container."""
    if not CONTAINER_ID_RE.fullmatch(backend_container_id):
        raise ValueError(f"invalid backend container ID: {backend_container_id!r}")
    probe = subprocess.run(
        docker_argv(
            "exec",
            backend_container_id,
            "/bin/sh",
            "-c",
            "for p in /opt/fullmag/package/bin/fullmag-bin /opt/fullmag/package/bin/fullmag-cli; do "
            "if [ -x \"$p\" ]; then printf '%s\\n' \"$p\"; exit 0; fi; done; exit 1",
        ),
        capture_output=True,
        text=True,
        check=False,
        timeout=30,
    )
    resolved = probe.stdout.strip()
    if probe.returncode == 0 and resolved in CONTAINER_CLI_CANDIDATES:
        return resolved
    raise DiscoveryError(
        "No executable packaged Fullmag CLI binary found in backend container "
        f"({', '.join(CONTAINER_CLI_CANDIDATES)})"
    )


def cpu_cuda_compatibility_path(backend_container_id: str) -> str | None:
    """Use the same image-owned CUDA loader path as the CPU backend entrypoint."""
    if not CONTAINER_ID_RE.fullmatch(backend_container_id):
        raise ValueError(f"invalid backend container ID: {backend_container_id!r}")
    probe = subprocess.run(
        docker_argv(
            "exec", backend_container_id, "/bin/sh", "-ec",
            'case "${FULLMAG_DOCKER_DEVICE_ACCESS:-gpu}" in '
            'gpu) ;; '
            'cpu) test -f /usr/local/cuda/compat/libcuda.so.1; '
            'printf "%s" "${LD_LIBRARY_PATH:+$LD_LIBRARY_PATH:}/usr/local/cuda/compat" ;; '
            '*) exit 1 ;; esac',
        ),
        capture_output=True,
        text=True,
        check=False,
        timeout=30,
    )
    if probe.returncode:
        raise DiscoveryError("Unable to validate the backend device access and CPU CUDA compatibility library")
    directories = dict.fromkeys(path for path in probe.stdout.split(":") if path)
    return ":".join(directories) or None


def build_docker_exec_mpi_args(
    *,
    backend_container_id: str,
    np: int,
    container_script: str,
    cli_binary: str = CONTAINER_CLI_BINARY,
    bind_to: str = "core",
    omp_threads: int | None = None,
    scratch_root: str | None = None,
    extra_cli_args: Sequence[str] = (),
    output_group: str | None = None,
    nonlinear_cuda_trace: bool = False,
    disable_preview_3d: bool = False,
    cpu_library_path: str | None = None,
) -> list[str]:
    """Build the ``docker`` argv executing ``mpirun`` inside the backend container."""
    if not CONTAINER_ID_RE.fullmatch(backend_container_id):
        raise ValueError(f"invalid backend container ID: {backend_container_id!r}")
    if cli_binary not in CONTAINER_CLI_CANDIDATES:
        raise ValueError(f"unsupported container CLI binary: {cli_binary!r}")
    validated_np = validate_np(np)
    validated_bind = validate_bind_to(bind_to)
    validated_omp = validate_omp_threads(omp_threads)
    resolved_scratch = validate_scratch_root(
        scratch_root if scratch_root is not None else make_scratch_root()
    )
    script_stem = PurePosixPath(container_script).stem or "mpi_script"

    state_dir = str(resolved_scratch / "state")
    runtime_control_dir = str(resolved_scratch / "runtime-control")
    runtime_services_dir = str(resolved_scratch / "runtime-control" / "runtime-services")
    workspace_state_dir = str(resolved_scratch / "workspace-state")
    storage_dir = str(resolved_scratch / "storage")
    runs_dir = str(resolved_scratch / "runs")
    fem_mesh_cache_dir = str(resolved_scratch / "fem-mesh-cache")
    cuda_cache_dir = str(resolved_scratch / "cuda-cache")
    workspace_root = str(resolved_scratch / "workspace")
    output_dir = str(resolved_scratch / "output" / f"{script_stem}.zarr")
    temp_dir = str(resolved_scratch / "temp")

    if output_group is not None:
        if (not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9_.-]{0,95}", output_group)
                or not re.fullmatch(r"[A-Za-z0-9_][A-Za-z0-9_.-]*", script_stem)):
            raise ValueError("the result group and script stem must be simple names")
        if validated_np != 1 or extra_cli_args:
            raise ValueError("a persistent result group requires a single rank and no CLI overrides")
        output_dir = f"/user-data/{output_group}/{script_stem}.zarr"
    if nonlinear_cuda_trace and (validated_np != 1 or output_group is None):
        raise ValueError("nonlinear CUDA activity capture requires one rank and a persistent result group")

    args: list[str] = [
        "exec",
        "--workdir",
        "/tmp",
        "--env",
        "HOME=/tmp",
        "--env",
        "TMPDIR=/tmp",
        "--env",
        "FULLMAG_API_PORT=0",
        "--env",
        "FULLMAG_MPI_BATCH=1",
        "--env",
        "OMP_PROC_BIND=close",
        "--env",
        "OMP_PLACES=cores",
        "--env",
        f"FULLMAG_STATE_ROOT={state_dir}",
        "--env",
        f"FULLMAG_STATE_DIR={state_dir}",
        "--env",
        f"FULLMAG_RUNTIME_CONTROL_ROOT={runtime_control_dir}",
        "--env",
        f"FULLMAG_RUNTIME_SERVICES_ROOT={runtime_services_dir}",
        "--env",
        f"FULLMAG_WORKSPACE_STATE_DIR={workspace_state_dir}",
        "--env",
        f"FULLMAG_PROJECT_STORAGE_ROOT={storage_dir}",
        "--env",
        f"FULLMAG_RUNS_ROOT={runs_dir}",
        "--env",
        f"FULLMAG_FEM_MESH_CACHE_DIR={fem_mesh_cache_dir}",
        "--env",
        f"CUDA_CACHE_PATH={cuda_cache_dir}",
        "--env",
        f"XDG_STATE_HOME={state_dir}",
        "--env",
        f"XDG_CACHE_HOME={resolved_scratch / 'cache'}",
        "--env",
        f"XDG_CONFIG_HOME={resolved_scratch / 'config'}",
        "--env",
        f"XDG_DATA_HOME={resolved_scratch / 'data'}",
    ]
    if cpu_library_path is not None:
        args.extend(["--env", f"LD_LIBRARY_PATH={cpu_library_path}"])
    if nonlinear_cuda_trace:
        args.extend(["--env", "FULLMAG_FEM_NONLINEAR_CUDA_TRACE=1"])
    if disable_preview_3d:
        args.extend(["--env", "FULLMAG_DISABLE_PREVIEW_3D=1"])
    if validated_omp is not None:
        args.extend(["--env", f"OMP_NUM_THREADS={validated_omp}"])

    # Place storage flags AFTER `<container_script>` so fullmag-cli's `is_script_mode`
    # recognizes script mode before scanning `--temp-dir` / `--existing-output`.
    cli_storage_args: list[str] = []
    if not _has_cli_flag(extra_cli_args, "--workspace-root"):
        cli_storage_args.extend(["--workspace-root", workspace_root])
    if not _has_cli_flag(extra_cli_args, "--output-dir"):
        cli_storage_args.extend(["--output-dir", output_dir])
    if not _has_cli_flag(extra_cli_args, "--temp-dir"):
        cli_storage_args.extend(["--temp-dir", temp_dir])
    if output_group is not None:
        cli_storage_args.extend(["--existing-output", "error"])
    if validated_np > 1 and not _has_cli_flag(extra_cli_args, "--existing-output"):
        cli_storage_args.extend(["--existing-output", "timestamp"])

    args.extend([
        backend_container_id,
        "mpirun",
        "--allow-run-as-root",
        "--bind-to",
        validated_bind,
        "-np",
        str(validated_np),
        cli_binary,
        "--headless",
        container_script,
        *cli_storage_args,
        *extra_cli_args,
    ])
    return args


def _verified_package(pins: ScriptPins, cli_binary: str, *, require_fem: bool) -> dict[str, str]:
    """Bind a saved run to the actual linked iteration, even if the container ID is unchanged."""
    runtime = pins.runtime
    if runtime is None or (runtime.phase == "development") != (runtime.attempt == pins.attempt):
        raise DiscoveryError("no unambiguous active package receipt for this saved session")
    root = "/opt/fullmag/package/"
    receipt = root + "backend-build-receipt.json"
    if cli_binary not in CONTAINER_CLI_CANDIDATES:
        raise DiscoveryError("unrecognized packaged CLI path")
    prefix = ("exec", pins.backend_container_id)
    captured = bounded_capture(docker_argv(*prefix, "cat", receipt), timeout=30)
    if (captured.returncode or
            hashlib.sha256(captured.stdout).hexdigest() != runtime.backend_build_receipt_sha256):
        raise DiscoveryError("live package receipt differs from the verified runtime")
    build = json.loads(captured.stdout)
    if not isinstance(build, dict):
        raise DiscoveryError("package receipt is not an object")
    source = build.get("source")
    if (build.get("state") != "succeeded" or not isinstance(source, dict)
            or source.get("resolved_commit") != runtime.source_commit
            or source.get("source_snapshot_sha256") != runtime.source_snapshot_sha256):
        raise DiscoveryError("package sources differ from the verified runtime")
    artifacts = build.get("artifacts")
    if not isinstance(artifacts, list) or not all(isinstance(row, dict) for row in artifacts):
        raise DiscoveryError("package has no artifact inventory")

    result = {
        "phase": runtime.phase,
        "attempt": runtime.attempt,
        "source_commit": runtime.source_commit,
        "source_snapshot_sha256": runtime.source_snapshot_sha256,
        "backend_build_receipt_sha256": runtime.backend_build_receipt_sha256,
    }
    expected = {receipt: runtime.backend_build_receipt_sha256}
    for path, key in [(cli_binary, "cli_sha256"), (root + "lib/libfullmag_fem.so", "fem_sha256")]:
        matches = [row.get("sha256") for row in artifacts if row.get("path") == path.removeprefix(root)]
        if not matches and key == "fem_sha256" and not require_fem:
            continue
        if (len(matches) != 1 or not isinstance(matches[0], str)
                or re.fullmatch(r"[a-f0-9]{64}", matches[0]) is None):
            raise DiscoveryError(f"missing or ambiguous package identity for {path}")
        expected[path] = result[key] = matches[0]
    observed = bounded_capture(docker_argv(*prefix, "sha256sum", *expected), maximum=4096, timeout=60)
    lines = [f"{value}  {path}" for path, value in expected.items()]
    if observed.returncode or observed.stdout.decode("utf-8").splitlines() != lines:
        raise DiscoveryError("live files differ from the verified package")
    return result


def _session_root(source_root: Path) -> Path:
    from docker_dev import STORAGE_PROFILE, _compose_identity, _workspace_state_root
    from fullmag_storage import resolve_layout

    layout = resolve_layout(source_root, STORAGE_PROFILE)
    return _workspace_state_root(layout, _compose_identity(layout)["project_name"])


def _save_session_input(source_root: Path, container_script: str, group: str) -> tuple[Path, Path, str]:
    from fullmag_storage import validate_path

    relative = PurePosixPath(container_script).relative_to(CONTAINER_SOURCE_ROOT)
    source = validate_path(source_root.joinpath(*relative.parts), source_root, "session script")
    if source.suffix != ".py" or not source.is_file():
        raise ValueError("a persistent CLI session requires a regular Python script")
    snapshot = source.read_bytes()
    root = _session_root(source_root)
    session = validate_path(root / group, root, "CLI result group")
    # Reserve one new directory per attempt. Never target a prior or redirected session.
    # On Linux the group bits mask inherited ACL entries too. Keep the
    # validated user-data grant for the backend UID without granting others
    # access. An owner-only mode would mask the backend entry to ---.
    session.mkdir(mode=0o770 if sys.platform.startswith("linux") else 0o700, exist_ok=False)
    session = validate_path(session, root, "CLI result group")
    with (session / source.name).open("xb") as handle:
        handle.write(snapshot)
    return session, source, hashlib.sha256(snapshot).hexdigest()


def run_mpi_script(
    *,
    repo_root: Path | str,
    np: int,
    script: Path | str,
    source_root: Path | str | None = None,
    port: int | None = None,
    bind_to: str = "core",
    omp_threads: int | None = None,
    scratch_root: str | None = None,
    extra_cli_args: Sequence[str] = (),
    output_group: str | None = None,
    nonlinear_cuda_trace: bool = False,
    disable_preview_3d: bool = False,
    dry_run: bool = False,
) -> dict[str, Any]:
    """Discover the selected group's backend container and run the batch MPI script."""
    validated_np = validate_np(np)
    validated_bind = validate_bind_to(bind_to)
    validated_omp = validate_omp_threads(omp_threads)
    resolved_scratch = str(
        validate_scratch_root(scratch_root if scratch_root is not None else make_scratch_root())
    )

    pins = discover_backend_pins(Path(repo_root), source_root=source_root, port=port)
    container_script = resolve_container_script_path(pins.source_root, script)
    cli_binary = CONTAINER_CLI_BINARY if dry_run else resolve_container_cli_binary(pins.backend_container_id)
    cpu_library_path = cpu_cuda_compatibility_path(pins.backend_container_id)
    docker_args = build_docker_exec_mpi_args(
        backend_container_id=pins.backend_container_id,
        np=validated_np,
        container_script=container_script,
        cli_binary=cli_binary,
        bind_to=validated_bind,
        omp_threads=validated_omp,
        scratch_root=resolved_scratch,
        extra_cli_args=extra_cli_args,
        output_group=output_group,
        nonlinear_cuda_trace=nonlinear_cuda_trace,
        disable_preview_3d=disable_preview_3d,
        cpu_library_path=cpu_library_path,
    )
    command = docker_argv(*docker_args)

    if dry_run:
        return {
            "schema": RESULT_SCHEMA,
            "mode": "dry-run",
            "exit_code": 0,
            "np": validated_np,
            "bind_to": validated_bind,
            "source_root": str(pins.source_root),
            "port": pins.port,
            "attempt": pins.attempt,
            "config_sha256": pins.config_sha256,
            "backend_container_id": pins.backend_container_id,
            "container_script": container_script,
            "scratch_root": resolved_scratch,
            "command": command,
        }

    saved = None
    if output_group is not None:
        runtime = _verified_package(pins, cli_binary, require_fem=nonlinear_cuda_trace)
        saved = _save_session_input(pins.source_root, container_script, output_group)
    start = time.monotonic()
    completed = subprocess.run(command, check=False)
    elapsed = time.monotonic() - start
    result = {
        "schema": RESULT_SCHEMA,
        "mode": "exec",
        "exit_code": int(completed.returncode),
        "np": validated_np,
        "bind_to": validated_bind,
        "source_root": str(pins.source_root),
        "port": pins.port,
        "attempt": pins.attempt,
        "config_sha256": pins.config_sha256,
        "backend_container_id": pins.backend_container_id,
        "container_script": container_script,
        "scratch_root": resolved_scratch,
        "command": command,
    }
    if saved is not None:
        session, source, script_digest = saved
        after = hashlib.sha256(source.read_bytes()).hexdigest()
        try:
            verified = _verified_package(pins, cli_binary, require_fem=nonlinear_cuda_trace) == runtime
        except (BuildControlError, OSError, ValueError, subprocess.SubprocessError) as error:
            verified = False
            result["runtime_error"] = str(error)
        result.update(
            runtime=runtime,
            runtime_verified_after=verified,
            script_sha256=script_digest,
            script_sha256_after=after,
            output_group=output_group,
            cli_seconds=elapsed,
            nonlinear_cuda_trace=nonlinear_cuda_trace,
            disable_preview_3d=disable_preview_3d,
        )
        with (session / f"{source.stem}.cli.json").open("x", encoding="utf-8") as handle:
            json.dump(result, handle, ensure_ascii=False, sort_keys=True, indent=2)
            handle.write("\n")
        if not verified:
            raise DiscoveryError("the live package changed or could not be verified after the CLI session")
        if after != script_digest:
            raise ValueError("the live script changed during the CLI session")
    return result


def _build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--repo-root",
        type=Path,
        default=Path(__file__).resolve().parents[1],
        help="Repository root or worktree invoking the runner",
    )
    parser.add_argument(
        "--np",
        required=True,
        type=int,
        help="Number of MPI ranks to pass to mpirun -np",
    )
    parser.add_argument(
        "--script",
        required=True,
        type=Path,
        help="Path to the Python study script inside the selected source checkout",
    )
    parser.add_argument(
        "--source-root",
        type=Path,
        default=None,
        help="Explicit registered checkout/worktree path",
    )
    parser.add_argument(
        "--port",
        type=int,
        default=None,
        help="Optional published frontend loopback port identifying the DEV group",
    )
    parser.add_argument(
        "--bind-to",
        default="core",
        help="OpenMPI --bind-to policy (default: core)",
    )
    parser.add_argument(
        "--omp-threads",
        type=int,
        default=None,
        help="Optional OMP_NUM_THREADS override per MPI rank",
    )
    parser.add_argument(
        "--scratch-root",
        default=None,
        help="Optional isolated writable scratch root under /tmp/ or /opt/fullmag/script-output/",
    )
    parser.add_argument(
        "--dry-run",
        action="store_true",
        help="Validate group pins and emit the resolved MPI command JSON without executing",
    )
    parser.add_argument(
        "--output-group",
        help="Reserve a new /user-data/<group> for one script, its CLI record and single-rank Zarr",
    )
    parser.add_argument(
        "--disable-preview-3d",
        action="store_true",
        help="Skip 3D preview fields for this batch run. Keep the requested output files.",
    )
    parser.add_argument(
        "--nonlinear-cuda-trace",
        action="store_true",
        help="Record bounded CUPTI activity for headless nonlinear FEM GPU and Floquet stages",
    )
    parser.add_argument(
        "extra_cli_args",
        nargs="*",
        help="Optional extra arguments passed to fullmag-cli after the script path",
    )
    return parser


def main(argv: Sequence[str] | None = None) -> int:
    parser = _build_parser()
    args = parser.parse_args(argv)
    try:
        result = run_mpi_script(
            repo_root=args.repo_root,
            np=args.np,
            script=args.script,
            source_root=args.source_root,
            port=args.port,
            bind_to=args.bind_to,
            omp_threads=args.omp_threads,
            scratch_root=args.scratch_root,
            extra_cli_args=args.extra_cli_args,
            output_group=args.output_group,
            nonlinear_cuda_trace=args.nonlinear_cuda_trace,
            disable_preview_3d=args.disable_preview_3d,
            dry_run=bool(args.dry_run),
        )
    except (BuildControlError, StorageError, OSError, ValueError, subprocess.SubprocessError) as error:
        print(f"docker-dev-mpi: {error}", file=sys.stderr)
        return 2
    if args.dry_run:
        print(json.dumps(result, ensure_ascii=False, sort_keys=True))
    return int(result["exit_code"])


if __name__ == "__main__":
    raise SystemExit(main())
