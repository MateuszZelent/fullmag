#!/usr/bin/env python3
"""Run a batch MPI script inside the selected Docker DEV group's backend container.

Discovers the validated running ``backend`` container for the selected Fullmag
checkout/worktree through ``docker_dev_defaults`` (read-only control-volume
receipt verification) and executes:

    mpirun --allow-run-as-root --bind-to <policy> -np <np> \
        /opt/fullmag/package/bin/fullmag-cli --headless /opt/fullmag/source/<script>

This runner never mutates Compose services, control volumes, or
``docker_group_ledger_bootstrap.py`` ledger/lock files.
"""
from __future__ import annotations

import argparse
from collections.abc import Sequence
import json
from pathlib import Path, PurePosixPath
import re
import subprocess
import sys
from typing import Any

from docker_build_control import BuildControlError
from docker_dev_defaults import DiscoveryError, ScriptPins, _discover_pins, resolve_defaults
from docker_dev_host import docker_argv

RESULT_SCHEMA = "fullmag.docker-dev-mpi-script.v1"
CONTAINER_SOURCE_ROOT = PurePosixPath("/opt/fullmag/source")
CONTAINER_CLI_BINARY = "/opt/fullmag/package/bin/fullmag-bin"
CONTAINER_CLI_CANDIDATES = (
    "/opt/fullmag/package/bin/fullmag-bin",
    "/opt/fullmag/package/bin/fullmag-cli",
)
VALID_BIND_TO_POLICIES = frozenset({"core", "socket", "numa", "none", "hwthread"})
MAX_MPI_RANKS = 1024
CONTAINER_ID_RE = re.compile(r"^[0-9a-f]{64}$")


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


def build_docker_exec_mpi_args(
    *,
    backend_container_id: str,
    np: int,
    container_script: str,
    cli_binary: str = CONTAINER_CLI_BINARY,
    bind_to: str = "core",
    omp_threads: int | None = None,
    extra_cli_args: Sequence[str] = (),
) -> list[str]:
    """Build the ``docker`` argv executing ``mpirun`` inside the backend container."""
    if not CONTAINER_ID_RE.fullmatch(backend_container_id):
        raise ValueError(f"invalid backend container ID: {backend_container_id!r}")
    if cli_binary not in CONTAINER_CLI_CANDIDATES:
        raise ValueError(f"unsupported container CLI binary: {cli_binary!r}")
    validated_np = validate_np(np)
    validated_bind = validate_bind_to(bind_to)
    validated_omp = validate_omp_threads(omp_threads)

    args: list[str] = [
        "exec",
        "--env",
        "FULLMAG_MPI_BATCH=1",
        "--env",
        "OMP_PROC_BIND=close",
        "--env",
        "OMP_PLACES=cores",
    ]
    if validated_omp is not None:
        args.extend(["--env", f"OMP_NUM_THREADS={validated_omp}"])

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
        *extra_cli_args,
    ])
    return args


def run_mpi_script(
    *,
    repo_root: Path | str,
    np: int,
    script: Path | str,
    source_root: Path | str | None = None,
    port: int | None = None,
    bind_to: str = "core",
    omp_threads: int | None = None,
    extra_cli_args: Sequence[str] = (),
    dry_run: bool = False,
) -> dict[str, Any]:
    """Discover the selected group's backend container and run the batch MPI script."""
    validated_np = validate_np(np)
    validated_bind = validate_bind_to(bind_to)
    validated_omp = validate_omp_threads(omp_threads)

    pins = discover_backend_pins(Path(repo_root), source_root=source_root, port=port)
    container_script = resolve_container_script_path(pins.source_root, script)
    cli_binary = CONTAINER_CLI_BINARY if dry_run else resolve_container_cli_binary(pins.backend_container_id)
    docker_args = build_docker_exec_mpi_args(
        backend_container_id=pins.backend_container_id,
        np=validated_np,
        container_script=container_script,
        cli_binary=cli_binary,
        bind_to=validated_bind,
        omp_threads=validated_omp,
        extra_cli_args=extra_cli_args,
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
            "command": command,
        }

    completed = subprocess.run(command, check=False)
    return {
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
        "command": command,
    }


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
        "--dry-run",
        action="store_true",
        help="Validate group pins and emit the resolved MPI command JSON without executing",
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
            extra_cli_args=args.extra_cli_args,
            dry_run=bool(args.dry_run),
        )
    except (BuildControlError, OSError, ValueError, subprocess.SubprocessError) as error:
        print(f"docker-dev-mpi: {error}", file=sys.stderr)
        return 2
    if args.dry_run:
        print(json.dumps(result, ensure_ascii=False, sort_keys=True))
    return int(result["exit_code"])


if __name__ == "__main__":
    raise SystemExit(main())
