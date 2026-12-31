"""Host adapters for volume-backed Docker development on Windows and Linux/WSL."""
from __future__ import annotations

from functools import lru_cache
import hashlib
import os
from pathlib import Path
import posixpath
import re
import shutil
import stat
import sys

import fullmag_storage as storage


_LOCAL_FILESYSTEMS = frozenset({"ext4", "xfs", "btrfs"})
_WINDOWS_MOUNT_FILESYSTEMS = frozenset({"9p", "drvfs", "cifs", "smb3"})
_MOUNT_ESCAPE = re.compile(r"\\(040|011|012|134)")
_LOCAL_WSL_BIND_MOUNT_ROOT = Path("/mnt/wsl/docker-desktop-bind-mounts")
_WSL_DISTRO_RE = re.compile(r"^[A-Za-z0-9][A-Za-z0-9._-]*$")
_DESKTOP_WSL_BIND_ALIAS_RE = re.compile(
    r"^/run/desktop/mnt/host/wsl/docker-desktop-bind-mounts/"
    r"([A-Za-z0-9][A-Za-z0-9._-]*)/([0-9a-f]{64})$"
)


def require_host():
    if os.name != "nt" and not sys.platform.startswith("linux"):
        raise ValueError("Docker development supports Windows and Linux/WSL hosts")


@lru_cache(maxsize=1)
def main_checkout_root():
    return Path(storage.worktree_records(Path(__file__).resolve().parents[1])[0]["worktree"])


def container_settings(main_checkout=None):
    settings = storage.storage_dotenv(main_checkout or main_checkout_root())
    environment = getattr(os, "environ", {})
    return {name: environment.get(name, settings.get(name))
            for name in ("FULLMAG_CONTAINER_ENGINE", "FULLMAG_PODMAN_SOCKET")}


PODMAN_GPU_DEVICE = "nvidia.com/gpu=all"


def podman_argv(*args):
    from docker_engine_inventory import current_engine, resolve_engine
    binding = current_engine(for_command=True) or resolve_engine()
    binding.recheck()
    return binding.native_argv(*args)


def compose_service_logging():
    if container_engine() == "podman":
        return {"driver": "json-file", "options": {"max-size": "10m"}}
    return {"driver": "local", "options": {"max-size": "10m", "max-file": "3"}}


def container_engine(settings=None):
    if settings is None:
        from docker_engine_inventory import current_engine
        binding = current_engine()
        if binding:
            return binding.engine
    values = container_settings() if settings is None else settings
    engine = values.get("FULLMAG_CONTAINER_ENGINE") or "docker"
    if engine not in {"docker", "podman"}:
        raise ValueError("FULLMAG_CONTAINER_ENGINE must be docker or podman")
    if engine == "podman" and (os.name == "nt" or not sys.platform.startswith("linux")):
        raise ValueError("Rootless Podman requires a local Linux/WSL user session")
    return engine


def podman_socket(settings):
    runtime = Path("/run/user") / str(os.getuid())
    socket = Path(settings.get("FULLMAG_PODMAN_SOCKET") or runtime / "podman/podman.sock")
    if not socket.is_relative_to(runtime) or ".." in socket.parts or socket == runtime:
        raise ValueError("FULLMAG_PODMAN_SOCKET must be within the local user runtime directory")
    return socket


def docker_argv(*args, settings=None):
    """Use the pinned route during maintenance and the configured route for DEV."""
    from docker_engine_inventory import current_engine

    require_host()
    binding = current_engine(for_command=True)
    if binding is not None:
        return binding.argv(*args)
    values = container_settings() if settings is None else settings
    if container_engine(values) == "podman":
        endpoint = "unix://" + str(podman_socket(values))
        if os.environ.get("DOCKER_CONTEXT") or os.environ.get("DOCKER_HOST", endpoint) != endpoint:
            raise ValueError("Docker context or host conflicts with Podman")
        return ["docker", "--host", endpoint, *args]
    return ["docker", *(["--context", "desktop-linux"] if os.name == "nt" else []), *args]


def _absolute_unlinked_path(path, label):
    root = Path(path)
    if not root.is_absolute() or ".." in root.parts:
        raise ValueError(f"{label} must be an absolute path without parent traversal")
    for ancestor in (root, *root.parents):
        if storage.is_link(ancestor):
            raise ValueError(f"{label} must not traverse a symlink or reparse point: {ancestor}")
    return root


def validate_host_path(path, label="host path"):
    """Validate a durable local input path before resolving away any symlinks."""
    require_host()
    root = _absolute_unlinked_path(path, label)
    if os.name == "nt":
        from windows_folder_host import local_volume as windows_local_volume
        windows_local_volume(root)
    else:
        if any(storage.inside(root, Path(prefix))
               for prefix in ("/tmp", "/var/tmp", "/run", "/dev", "/proc", "/sys")):
            raise ValueError(f"{label} requires durable local storage: {root}")
        filesystem = storage.filesystem_type(root)
        if filesystem not in _LOCAL_FILESYSTEMS:
            raise ValueError(f"{label} requires local ext4, xfs or btrfs; observed {filesystem!r}: {root}")
    return root


def _decode_mount_path(value):
    return _MOUNT_ESCAPE.sub(lambda match: chr(int(match[1], 8)), value)


def _current_wsl_alias_root():
    distro = getattr(os, "environ", {}).get("WSL_DISTRO_NAME")
    if isinstance(distro, str) and _WSL_DISTRO_RE.fullmatch(distro):
        return _LOCAL_WSL_BIND_MOUNT_ROOT / distro
    return None


def validate_linux_mounts(paths):
    """Admit Linux bind sources and their submounts without walking their trees."""
    if os.name == "nt" or not paths:
        return
    require_host()
    try:
        lines = Path("/proc/self/mountinfo").read_text(
            encoding="utf-8", errors="surrogateescape"
        ).split("\n")
    except OSError as error:
        raise ValueError("Cannot read Linux mount topology for Docker DEV") from error
    mounts = []
    wsl_alias_root = _current_wsl_alias_root()
    wsl_aliases = {}
    for line in filter(None, lines):
        left, separator, right = line.partition(" - ")
        fields, filesystem = left.split(), right.split()
        if not separator or len(fields) < 6 or len(filesystem) < 3:
            raise ValueError("Cannot parse Linux mount topology for Docker DEV")
        device = fields[2]
        mount_root = _decode_mount_path(fields[3])
        target = Path(_decode_mount_path(fields[4]))
        mounts.append((target, filesystem[0], device, mount_root))
        if wsl_alias_root is not None and target.parent == wsl_alias_root:
            wsl_aliases[target.name] = (target, device, mount_root)

    for path, label in paths.items():
        root = _absolute_unlinked_path(path, label)
        ancestors = [
            (target, fs, device, mount_root)
            for target, fs, device, mount_root in mounts
            if root.is_relative_to(target)
        ]
        if not ancestors:
            raise ValueError(f"{label} has no Linux mount for {root}")
        # An ext4 volume mounted under /mnt is local even if the parent is 9p.
        owner_depth = max(len(target.parts) for target, *_ in ancestors)
        outside_policy = (
            (target, fs) for target, fs, _, _ in mounts
            if (root.is_relative_to(target) and len(target.parts) == owner_depth
                and fs not in _LOCAL_FILESYSTEMS)
            or (root in target.parents and fs in _WINDOWS_MOUNT_FILESYSTEMS)
        )
        blocked = next(outside_policy, None)
        if blocked is not None:
            target, filesystem = blocked
            raise ValueError(
                f"{label} requires Linux-local mounts; found {filesystem} at {target} for {root}"
            )
        owner_mounts = [
            (target, fs, device, mount_root)
            for target, fs, device, mount_root in ancestors
            if len(target.parts) == owner_depth
        ]
        owner_target, _owner_fs, owner_device, owner_mount_root = owner_mounts[-1]
        alias_key = hashlib.sha256(str(root).encode("utf-8", "surrogateescape")).hexdigest()
        alias = wsl_aliases.get(alias_key)
        if alias is not None:
            alias_target, alias_device, alias_mount_root = alias
            relative = root.relative_to(owner_target).as_posix()
            expected_mount_root = (
                owner_mount_root
                if relative == "."
                else posixpath.normpath(posixpath.join(owner_mount_root, relative))
            )
            if alias_device != owner_device or alias_mount_root != expected_mount_root:
                raise ValueError(
                    f"{label} has a stale Docker Desktop WSL bind-mount cache at {alias_target}: "
                    f"cached mount points to {alias_device} ({alias_mount_root}), "
                    f"expected {owner_device} ({expected_mount_root}) for {root}. "
                    f"Stop containers using it and unmount the stale alias or restart Docker Desktop "
                    f"after {owner_target} is mounted."
                )
            try:
                root_stat = os.lstat(root)
                alias_stat = os.lstat(alias_target)
            except FileNotFoundError:
                root_stat = alias_stat = None
            except OSError as error:
                raise ValueError(
                    f"Cannot inspect Docker Desktop WSL bind-mount cache {alias_target} for {label}: {error}"
                ) from error
            if (root_stat is not None and alias_stat is not None
                    and (alias_stat.st_dev, alias_stat.st_ino) != (root_stat.st_dev, root_stat.st_ino)):
                raise ValueError(
                    f"{label} has a stale Docker Desktop WSL bind-mount cache at {alias_target}: "
                    f"cached inode ({alias_stat.st_dev}, {alias_stat.st_ino}) differs from "
                    f"{root} ({root_stat.st_dev}, {root_stat.st_ino}). "
                    f"Stop containers using it and unmount the stale alias or restart Docker Desktop."
                )


def matches_wsl_checkout_alias(source, daemon_source):
    """Prove a Desktop alias names this registered directory in the current WSL distro."""
    if os.name != "posix" or not isinstance(daemon_source, str) or not isinstance(source, str):
        return False
    match = _DESKTOP_WSL_BIND_ALIAS_RE.fullmatch(daemon_source)
    root = _current_wsl_alias_root()
    if (match is None or root is None or match[1] != root.name
            or match[2] != hashlib.sha256(os.fsencode(source)).hexdigest()):
        return False
    try:
        checkout = _absolute_unlinked_path(source, "registered checkout")
        alias = _absolute_unlinked_path(root / match[2], "Docker Desktop checkout alias")
        expected, observed = os.lstat(checkout), os.lstat(alias)
    except (OSError, ValueError):
        return False
    return (stat.S_ISDIR(expected.st_mode) and stat.S_ISDIR(observed.st_mode)
            and os.path.samestat(expected, observed))


def validate_daemon_bind_aliases(
    service, volumes, daemon_binds, *, local_alias_root=_LOCAL_WSL_BIND_MOUNT_ROOT
):
    """Verify Docker Desktop WSL bind aliases point to the live host inode."""
    if os.name == "nt":
        return
    local_alias_root = Path(local_alias_root)
    if not local_alias_root.is_dir():
        return
    for mount in volumes:
        if mount.get("type") != "bind":
            continue
        target = mount.get("target")
        source = mount.get("source")
        daemon_source = daemon_binds.get(target)
        if not isinstance(source, str) or not isinstance(daemon_source, str):
            continue
        match = _DESKTOP_WSL_BIND_ALIAS_RE.fullmatch(daemon_source)
        if match is None:
            continue
        local_alias = local_alias_root / match.group(1) / match.group(2)
        try:
            host_stat = os.lstat(source)
            alias_stat = os.lstat(local_alias)
        except FileNotFoundError:
            continue
        except OSError as error:
            raise ValueError(
                f"Cannot verify Docker Desktop WSL bind alias {local_alias} "
                f"for DEV {service} bind {target}: {error}"
            ) from error
        if (alias_stat.st_dev, alias_stat.st_ino) != (host_stat.st_dev, host_stat.st_ino):
            raise ValueError(
                f"DEV {service} bind {target} mounted a stale Docker Desktop WSL bind alias "
                f"{local_alias} (dev={alias_stat.st_dev}, ino={alias_stat.st_ino}) instead of "
                f"{source} (dev={host_stat.st_dev}, ino={host_stat.st_ino}). "
                f"Stop the service and unmount the stale alias or restart Docker Desktop."
            )


def validate_compose_binds(document):
    """Apply the Linux mount policy to the actual application bind sources."""
    if os.name == "nt":
        return
    validate_linux_mounts({
        mount["source"]: f"DEV {service} bind {mount['target']}"
        for service, config in document["services"].items()
        for mount in config.get("volumes", ())
        if mount["type"] == "bind"
    })


def local_volume(path):
    """Describe local storage without issuing a Windows certificate on Linux."""
    require_host()
    if os.name == "nt":
        from windows_folder_host import local_volume as windows_local_volume
        return windows_local_volume(path)
    root = validate_host_path(path)
    if not root.is_dir():
        raise ValueError(f"Host storage directory does not exist: {root}")
    if shutil.disk_usage(root).free < 32 * 1024**2:
        raise ValueError("Host storage has insufficient space for startup preflight")
    return {"host_root": str(root), "host_filesystem": storage.filesystem_type(root),
            "host_platform": "linux", "host_device": root.stat().st_dev,
            "host_root_no_reparse": True}
