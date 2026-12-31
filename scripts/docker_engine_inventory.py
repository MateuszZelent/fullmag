"""One engine route and a joined mount inventory for a storage operation.

The compatibility CLI supplies Compose labels and Docker metadata. Podman
additionally needs its native API for the effective volume subpath. No probe
creates a resource, starts a container or changes the current context.
"""
from __future__ import annotations

from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
from contextvars import ContextVar
from dataclasses import dataclass
from functools import wraps
import getpass
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import re
import stat
import subprocess

from docker_dev_host import container_settings, container_engine, podman_socket, require_host, validate_host_path

_ID = re.compile("[0-9a-f]{64}")
_CURRENT = ContextVar("fullmag_engine", default=None)
_COMMAND_SCOPE = ContextVar("fullmag_command_scope", default=False)


class EngineError(RuntimeError):
    """No authoritative evidence for the selected endpoint or consumer."""


class _InspectionFailed(EngineError):
    """The CLI failed before a container inventory could be decoded."""


def _windows():
    return os.name == "nt"


def _wsl():
    return os.name == "posix" and "microsoft" in os.uname().release.lower()


def _capture(argv):
    from docker_build_control import bounded_capture

    process = bounded_capture(argv, timeout=30, maximum=16 * 1024 * 1024)
    if process.returncode:
        if any(a == "container" and b == "inspect" for a, b in zip(argv, argv[1:])):
            raise _InspectionFailed("Cannot inspect the selected consumers")
        raise EngineError("Cannot observe the selected container engine or one of its consumers")
    return process.stdout.decode("utf-8", "strict")


def _json(argv):
    def unique(pairs):
        values = dict(pairs)
        if len(values) != len(pairs):
            raise EngineError("Ambiguous engine response")
        return values
    return json.loads(_capture(argv), object_pairs_hook=unique)


def _digest(*values):
    return hashlib.sha256("\0".join(str(v) for v in values).encode("utf-8")).hexdigest()


def _socket_identity(path, *, podman):
    metadata = path.stat()
    if not stat.S_ISSOCK(metadata.st_mode):
        raise EngineError("Configured local endpoint is not a socket")
    if podman and (path.resolve(strict=True) != path or metadata.st_uid != os.getuid()):
        raise EngineError("Rootless Podman requires the selected user's own local socket")
    return metadata.st_dev, metadata.st_ino, metadata.st_uid, metadata.st_ctime_ns


def _podman_store_evidence(value):
    # The compatibility daemon ID changes between observations. Preserve the
    # historical podman-v1 store identity across compatible launcher versions.
    root = validate_host_path(value, "Podman graph root")
    metadata = root.stat()
    if not stat.S_ISDIR(metadata.st_mode) or metadata.st_uid != os.getuid():
        raise EngineError("Podman graph root is not owned by the selected user")
    filesystem = _capture(["findmnt", "-rn", "-o", "UUID", "--target", str(root)]).strip()
    machine = Path("/etc/machine-id").read_text(encoding="ascii").strip()
    if not re.fullmatch("[a-f0-9]{32}", machine) or not re.fullmatch("[A-Fa-f0-9-]+", filesystem):
        raise EngineError("Podman graph root or machine identity unavailable")
    return "podman-v1-" + _digest(machine, filesystem, metadata.st_uid, metadata.st_ino, root), metadata


def _podman_store(value):
    return _podman_store_evidence(value)[0]


def _version(version):
    matched = re.fullmatch(r"(\d+)\.(\d+)(?:\.\d+)?", str(version))
    if not matched:
        raise EngineError("Unknown engine version")
    return tuple(map(int, matched.groups()))


def _route(main_checkout):
    require_host()
    settings = container_settings(main_checkout)
    engine = container_engine(settings)
    host = os.environ.get("DOCKER_HOST")
    context = os.environ.get("DOCKER_CONTEXT")
    if engine == "podman":
        path = podman_socket(settings)
        endpoint = "unix://" + str(path)
        if context or (host and host != endpoint):
            raise EngineError("Docker context or host conflicts with the selected Podman socket")
        return engine, endpoint, ("docker", "--host", endpoint), _socket_identity(path, podman=True)
    if _windows():
        if host or context and context != "desktop-linux":
            raise EngineError("Windows storage requires the desktop-linux context")
        context = "desktop-linux"
    if context and host:
        raise EngineError("Conflicting Docker context and host selections")
    if host:
        endpoint = host
    else:
        query = ["docker", "context", "inspect", "--format", "{{json .}}"]
        if context:
            if not re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9_.-]*", context):
                raise EngineError("Invalid Docker context")
            query.append(context)
        current = _json(query)
        if context and current["Name"] != context:
            raise EngineError("Docker context name changed during inspection")
        context = current["Name"]
        endpoint = current["Endpoints"]["docker"]["Host"]
    if _windows():
        if not endpoint.startswith("npipe://"):
            raise EngineError("The desktop-linux endpoint is not a named pipe")
        return engine, endpoint, ("docker", "--context", context), context
    if not endpoint.startswith("unix:///"):
        raise EngineError("Storage admission requires a local Docker endpoint")
    path = Path(endpoint.removeprefix("unix://"))
    if ".." in path.parts or "unix://" + str(path) != endpoint:
        raise EngineError("Invalid Docker socket path")
    return engine, endpoint, ("docker", "--host", endpoint), (context, _socket_identity(path, podman=False))


@dataclass(frozen=True)
class EngineBinding:
    main_checkout: Path
    engine: str
    endpoint: str
    prefix: tuple[str, ...]
    store_sha256: str
    session_sha256: str
    user: str
    capabilities: tuple[str, ...]
    # The daemon ID is already bound into store_sha256. Keep it available
    # to match the Windows Desktop client without changing persisted records.
    windows_desktop_id: str | None = None

    def to_record(self):
        return {"engine": self.engine, "endpoint": self.endpoint, "store_sha256": self.store_sha256,
                "session_sha256": self.session_sha256, "user": self.user,
                "capabilities": list(self.capabilities)}

    def recheck(self):
        if resolve_engine(self.main_checkout) != self:
            raise EngineError("Container endpoint, store, session or capabilities changed; replan required")

    def argv(self, *args):
        # Revalidate at every mutation, including helper launches and execs.
        # Reads always use the selected endpoint and are rechecked as a batch.
        command = args[:1]
        if command in {("volume",), ("image",), ("network",), ("container",)}:
            command = args[1:2]
        if command not in {("inspect",), ("ls",), ("ps",), ("info",), ("version",), ("logs",)}:
            self.recheck()
        return [*self.prefix, *args]

    def native_argv(self, *args):
        if self.engine != "podman":
            raise EngineError("Native Podman observation requested for another engine")
        return ["podman", "--remote", "--url", self.endpoint, *args]


def resolve_engine(main_checkout=None) -> EngineBinding:
    """Bind the physical store separately from the changeable socket/session."""
    from docker_dev_host import main_checkout_root

    try:
        main = Path(main_checkout or main_checkout_root()).resolve(strict=True)
        engine, endpoint, prefix, socket = _route(main)
        user = getpass.getuser() if _windows() else str(os.getuid())
        version_args = [*prefix, "version", "--format", "{{json .Server}}"]
        if engine == "podman":
            # Both reads use the endpoint pinned above. Always join them and
            # validate the socket again below before returning a binding.
            with ThreadPoolExecutor(max_workers=1) as pool:
                observed = pool.submit(_json, ["podman", "--remote", "--url", endpoint, "info", "--format", "json"])
                version = _json(version_args)
                info = observed.result()
        else:
            version = _json(version_args)
        components = version["Components"]
        podman = [c["Version"] for c in components if c["Name"] == "Podman Engine"]
        if engine == "podman":
            if len(podman) != 1 or _version(podman[0]) < (6, 1):
                raise EngineError("Rootless Podman 6.1+ is required for volume subpaths")
            if info["host"]["security"]["rootless"] is not True:
                raise EngineError("Only rootless Podman is supported")
            store = _podman_store(info["store"]["graphRoot"]).removeprefix("podman-v1-")
            capabilities = ("volume-subpath", "native-inspect")
        else:
            if podman or not components or _version(version["ApiVersion"]) < (1, 45):
                raise EngineError("Selected Docker daemon cannot attest volume subpaths")
            info = _json([*prefix, "info", "--format", "{{json .}}"])
            if (info["OSType"] != "linux" or not isinstance(info["ID"], str)
                    or not info["ID"].strip() or not info["DockerRootDir"].startswith("/")):
                raise EngineError("Docker Linux store identity unavailable")
            store = _digest("docker", info["ID"], info["DockerRootDir"])
            capabilities = ("volume-subpath",)
        if _route(main) != (engine, endpoint, prefix, socket):
            raise EngineError("Engine route changed during discovery")
        windows_desktop = engine == "docker" and (
            _windows() or (_wsl() and info.get("OperatingSystem") == "Docker Desktop")
        )
        return EngineBinding(main, engine, endpoint, prefix, store,
                             _digest(engine, endpoint, user, socket, version["Version"]),
                             user, capabilities, info["ID"] if windows_desktop else None)
    except (OSError, ValueError, KeyError, TypeError, AttributeError, subprocess.SubprocessError) as error:
        raise EngineError("Cannot establish a stable local engine identity") from error


def podman_graph_capacity(binding):
    """Measure the pinned rootless graph filesystem, even before a helper exists.

    A sample is not a reservation. The filesystem may also contain volumes,
    other projects or the checkout. Never sum this with per-mount figures.
    """
    try:
        info = _json(binding.native_argv("info", "--format", "json"))
        store = info["store"]
        root = store["graphRoot"]
        total, used = store["graphRootAllocated"], store["graphRootUsed"]
        if (info["host"]["security"]["rootless"] is not True
                or type(total) is not int or type(used) is not int or not 0 <= used <= total
                or not isinstance(root, str) or not root.startswith("/")):
            raise EngineError("Unexpected Podman graph root or allocation counters")
        identity, pinned = _podman_store_evidence(root)
        if identity != "podman-v1-" + binding.store_sha256:
            raise EngineError("Podman graph root changed")
        fd = os.open(root, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
        try:
            fs = os.fstatvfs(fd)
            if (not os.path.samestat(pinned, os.fstat(fd))
                    or not os.path.samestat(pinned, os.stat(root, follow_symlinks=False))
                    or fs.f_frsize <= 0 or fs.f_blocks * fs.f_frsize != total
                    or not 0 <= fs.f_bavail <= fs.f_blocks or not 0 <= fs.f_favail <= fs.f_files):
                raise EngineError("Inconsistent Podman graph filesystem")
        finally:
            os.close(fd)
        return dict(quality="observed", scope="podman-graph-filesystem", store_sha256=binding.store_sha256,
                    capacity_bytes=total, available_bytes=min(total - used, fs.f_bavail * fs.f_frsize),
                    available_inodes=fs.f_favail, additive=False, authorizes_writes=False)
    except (OSError, ValueError, KeyError, TypeError, AttributeError, subprocess.SubprocessError) as error:
        raise EngineError("Cannot measure the pinned Podman graph filesystem") from error


def current_engine(*, for_command=False):
    binding = _CURRENT.get()
    if binding is None and for_command and _COMMAND_SCOPE.get():
        binding = resolve_engine()
        _CURRENT.set(binding)
    return binding


@contextmanager
def command_scope():
    """Keep the first CLI binding alive across the entire caller's context."""
    if _COMMAND_SCOPE.get() or current_engine() is not None:
        yield
        return
    enabled = _COMMAND_SCOPE.set(True)
    context = _CURRENT.set(None)
    try:
        yield
    finally:
        _CURRENT.reset(context)
        _COMMAND_SCOPE.reset(enabled)


def managed_engine(function):
    """Pin on the first CLI call, after argument-only and source preflights."""
    @wraps(function)
    def scoped(*args, **kwargs):
        with command_scope():
            return function(*args, **kwargs)
    return scoped


def native_helper(binding, target):
    rows = _json(binding.native_argv("container", "inspect", target))
    if not isinstance(rows, list) or len(rows) != 1 or not isinstance(rows[0], dict):
        raise EngineError("Ambiguous Podman helper identity")
    return rows[0]


@contextmanager
def engine_scope(main_checkout=None, *, expected=None):
    """Keep nested BuildControl, lifecycle and storage calls on one endpoint."""
    binding = current_engine()
    if binding is None:
        binding = resolve_engine(main_checkout)
    else:
        if main_checkout is not None and Path(main_checkout).resolve() != binding.main_checkout:
            raise EngineError("Nested operation selects another main checkout")
        binding.recheck()
    if expected is not None and expected != binding.to_record():
        raise EngineError("Engine binding differs from the approved plan")
    token = _CURRENT.set(binding)
    try:
        yield binding
    finally:
        _CURRENT.reset(token)


@dataclass(frozen=True)
class ConsumerSnapshot:
    binding: EngineBinding
    documents: tuple[dict, ...]


def _indexed(records, key):
    if not isinstance(records, list) or not all(isinstance(item, dict) for item in records):
        raise EngineError("Incomplete consumer or mount inventory")
    by_key = {item[key]: item for item in records}
    if len(by_key) != len(records) or any(not isinstance(k, str) or not k for k in by_key):
        raise EngineError("Duplicate or missing consumer or mount identity")
    return by_key


def _mounts(row):
    mounts = _indexed(row["Mounts"], "Destination")
    for target, mount in mounts.items():
        if (not target.startswith("/") or ".." in PurePosixPath(target).parts
                or str(PurePosixPath(target)) != target or type(mount.get("RW")) is not bool
                or mount.get("Type") not in {"volume", "bind", "tmpfs", "npipe"}
                or mount["Type"] in {"volume", "bind"} and not mount.get("Source")
                or mount["Type"] == "volume" and not mount.get("Name")):
            raise EngineError("Malformed engine mount observation")
    return mounts


def _normalize(row, native):
    from docker_backend_volume_cache import BackendVolumeCacheError, _declared_volume_subpath

    mounts = _mounts(row)
    other = _mounts(native) if native is not None else None
    if other is not None and other.keys() != mounts.keys():
        raise EngineError("Native and compatibility mount targets differ")
    for target, mount in mounts.items():
        if other is not None and any(mount.get(k) != other[target].get(k)
                                     for k in ("Type", "Name", "Source", "RW")):
            raise EngineError("Native and compatibility mount identities differ")
        if mount["Type"] != "volume":
            continue
        try:
            explicit, subpath = _declared_volume_subpath(row, mount, target)
        except BackendVolumeCacheError as error:
            raise EngineError("Docker volume subpath observations conflict") from error
        if other is not None:
            effective = other[target].get("SubPath", "")
            if explicit and subpath != effective:
                raise EngineError("Native volume subpath conflicts with the compatibility API")
            subpath = effective
        elif not explicit:
            continue  # Retain daemon source-path evidence for the volume validator.
        if (not isinstance(subpath, str) or subpath and (
                not PurePosixPath(subpath).parts or PurePosixPath(subpath).is_absolute()
                or str(PurePosixPath(subpath)) != subpath or ".." in PurePosixPath(subpath).parts)):
            raise EngineError("Unsafe effective volume subpath")
        if mount["Name"].startswith("fullmag-shared-packages-"):
            if ((target == "/opt/fullmag/package" and not re.fullmatch("groups/[0-9a-f]{64}", subpath))
                    or (target == "/opt/fullmag/shared-backend" and subpath)):
                raise EngineError("Shared package mount does not prove its effective role")
        mount["SubPath"] = subpath
        if other is not None and subpath:
            mount["Source"] = str(PurePosixPath(mount["Source"]) / subpath)


def _ids(binding, include_stopped):
    options = ["--all"] if include_stopped else []
    return _capture([*binding.prefix, "ps", *options, "--no-trunc", "--quiet"]).split()


def _check_ids(requested):
    if (len(requested) > 8192 or len(set(requested)) != len(requested)
            or any(not isinstance(i, str) or not _ID.fullmatch(i) for i in requested)):
        raise EngineError("Ambiguous or truncated container inventory")


def _inspect_once(binding, requested, include_stopped):
    documents = []
    for offset in range(0, len(requested), 32):
        batch = requested[offset:offset + 32]
        rows = _indexed(_json([*binding.prefix, "container", "inspect", *batch]), "Id")
        if rows.keys() != set(batch):
            raise EngineError("One or more containers vanished during inspection")
        native = None
        if binding.engine == "podman":
            native = _indexed(_json(binding.native_argv("container", "inspect", *batch)), "Id")
            if native.keys() != set(batch):
                raise EngineError("One or more containers vanished during native inspection")
        for identifier in batch:
            row = rows[identifier]
            if not isinstance(row.get("Config"), dict) or type(row["State"]["Running"]) is not bool:
                raise EngineError("Incomplete consumer metadata")
            row["Config"].setdefault("Labels", {})
            if row["Config"]["Labels"] is None:
                row["Config"]["Labels"] = {}
            if not isinstance(row["Config"]["Labels"], dict):
                raise EngineError("Malformed container labels")
            _normalize(row, native[identifier] if native is not None else None)
            if include_stopped or row["State"]["Running"]:
                documents.append(row)
    return documents


def inspect_consumers(binding, ids=None, include_stopped=True, *, retry_vanished=False) -> ConsumerSnapshot:
    """Join by full ID and destination. Never accept a partially observed set."""
    binding.recheck()
    try:
        requested = list(ids) if ids is not None else _ids(binding, include_stopped)
        _check_ids(requested)
        for attempt in range(3):
            try:
                documents = _inspect_once(binding, requested, include_stopped)
                break
            except _InspectionFailed:
                if not retry_vanished or binding.engine != "podman" or ids is not None or attempt == 2:
                    raise
                binding.recheck()
                fresh = _ids(binding, include_stopped)
                _check_ids(fresh)
                if not set(requested).difference(fresh):
                    raise
                # Discard all prior batches and include new consumers too.
                requested = fresh
        if ids is None and sorted(requested) != sorted(_ids(binding, include_stopped)):
            raise EngineError("Consumer inventory changed during inspection")
        binding.recheck()
        return ConsumerSnapshot(binding, tuple(documents))
    except (OSError, ValueError, KeyError, TypeError, AttributeError, subprocess.SubprocessError) as error:
        raise EngineError("Incomplete or inconsistent engine inspection") from error
