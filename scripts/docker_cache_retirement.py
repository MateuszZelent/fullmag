"""Retire only private Docker build state for one completed Fullmag worktree.

The caller must first prove registry ownership/integration. This module requires
the selected Compose group to have no retained containers, records an immutable
plan under its BuildControl lease, and never removes a shared volume.
"""

from __future__ import annotations

import hashlib
import base64
import json
import re
import posixpath
import shlex
from pathlib import Path, PurePosixPath, PureWindowsPath
import textwrap
import time
import unicodedata
from typing import Any, Callable, Mapping

from docker_build_control import MIN_FREE_CONTROL_BYTES, bounded_capture, docker_capture
from docker_engine_inventory import EngineError, current_engine, inspect_consumers, managed_engine
from docker_storage_writers import FRONTEND_ACTIVE
from docker_named_volume_safety import (
    DockerNamedVolumeSafetyError,
    validate_local_named_volume,
)

PLAN_SCHEMA = "fullmag.docker-cache-retirement-plan.v1"
CLOSING_SCHEMA = "fullmag.docker-cache-retirement-closing.v1"
RESULT_SCHEMA = "fullmag.docker-cache-retirement.v1"
NAMESPACE_RESULT_SCHEMA = "fullmag.backend-shared-group-retirement.v1"
PLAN_PATH = "cache-retirement/plan.json"
CLOSING_PATH = "cache-retirement/closing.json"
NAMESPACE_RESULT_PATH = "cache-retirement/namespaces.json"
RESULT_PATH = "cache-retirement/result.json"
GROUP_STORAGE_REGISTRY_PATH = "backend/group-storage.json"
GROUP_STORAGE_OWNER_PATH = "private/.owner.json"
PRIVATE_GROUP_RESULT_PATH = "cache-retirement/private-group-cache.json"
PRIVATE_GROUP_REGISTRY_SCHEMA = "fullmag.private-group-cache-registry.v1"
PRIVATE_GROUP_CLEANUP_SCHEMA = "fullmag.private-group-cache-retirement.v1"
_ID = re.compile(r"^[a-z0-9][a-z0-9._-]{0,127}$")
_WORKTREE_ID = re.compile(r"^[a-z0-9_][a-z0-9._-]{0,127}$")
_SHA = re.compile(r"^[0-9a-f]{64}$")
_IMAGE_ID = re.compile(r"^sha256:[0-9a-f]{64}$")
_CONTAINER_ID = re.compile(r"^[0-9a-f]{64}$")
_VOLUME_NAME = re.compile(r"^[a-z0-9][a-z0-9_.-]{0,199}$")
_V1_FRONTEND = re.compile(r"^fullmag-dev-frontend-v1-([0-9a-f]{24})$")
_WSL_UNC_BIND = re.compile(r"^(?:\\\\|//)(?:wsl\.localhost|wsl\$)[\\/]([^\\/]+)[\\/](.+)$", re.IGNORECASE)
_DOCKER_DESKTOP_WSL_DISTROS = frozenset({"docker-desktop", "docker-desktop-data"})
_PRIVATE_UNIT_SCHEMA = "fullmag.private-group-cache-unit.v1"
_PRIVATE_CACHE_LEAVES = {
    "backend": ("workspace/.fullmag-build",),
    "frontend": (
        "workspace/node_modules",
        "workspace/apps/control-room/node_modules",
    ),
}
_PRIVATE_NEXT_CACHE_ALIASES = {
    "workspace/apps/control-room/.next": {
        "target": "/state/development/cache/next/default",
        "cache": "cache/next/default",
    },
    "workspace/apps/control-room/.next-control-room-8080": {
        "target": "/state/development/cache/next/dev-8080",
        "cache": "cache/next/dev-8080",
    },
}
_PRIVATE_PRESERVED = (
    "source workspaces are not mounted",
    "control records and private/.owner.json via read-only control mount",
    "private/ledger is protected by the read-only control mount",
    "all non-allowlisted backend/frontend entries",
    "unknown frontend cache/next entries",
)


class CacheRetirementError(RuntimeError):
    """Retirement could not prove an exact safe target or outcome."""


def _text(value: Any, label: str) -> str:
    if not isinstance(value, str) or not value:
        raise CacheRetirementError(f"{label} is missing or malformed")
    return value


def _mapping(value: Any, label: str) -> Mapping[str, Any]:
    if not isinstance(value, Mapping):
        raise CacheRetirementError(f"{label} is malformed")
    return value


def _canonical(value: Any) -> bytes:
    return json.dumps(value, sort_keys=True, separators=(",", ":"), allow_nan=False).encode()


def _capture(args: tuple[str, ...], docker: Callable[..., Any] | None) -> tuple[int, str, str]:
    try:
        result = (docker(*args) if docker is not None
                  else docker_capture(*args, allow_failure=True))
    except Exception as error:
        raise CacheRetirementError(f"Docker command failed: {' '.join(args[:3])}: {error}") from error
    if isinstance(result, str):
        return 0, result, ""
    code = getattr(result, "returncode", None)
    stdout = getattr(result, "stdout", None)
    stderr = getattr(result, "stderr", None)
    if type(code) is not int:
        raise CacheRetirementError("Docker callback returned no process status")
    if isinstance(stdout, bytes):
        stdout = stdout.decode("utf-8", "replace")
    if isinstance(stderr, bytes):
        stderr = stderr.decode("utf-8", "replace")
    if not isinstance(stdout, str) or not isinstance(stderr, str):
        raise CacheRetirementError("Docker callback returned malformed output")
    return code, stdout, stderr


def _run(args: tuple[str, ...], docker: Callable[..., Any] | None) -> str:
    code, stdout, stderr = _capture(args, docker)
    if code:
        raise CacheRetirementError(
            f"Docker command failed ({code}): {' '.join(args[:3])}: {stderr.strip()[:500]}"
        )
    return stdout


def _list_volumes(filters: Mapping[str, str], docker: Callable[..., Any] | None) -> list[str]:
    args: list[str] = ["volume", "ls", "--quiet"]
    for key, value in filters.items():
        args.extend(("--filter", f"label={key}={value}"))
    names = [line.strip() for line in _run(tuple(args), docker).splitlines() if line.strip()]
    if len(names) > 4096 or len(names) != len(set(names)):
        raise CacheRetirementError("Docker volume inventory is oversized or ambiguous")
    if any(_VOLUME_NAME.fullmatch(name) is None for name in names):
        raise CacheRetirementError("Docker returned an invalid volume name")
    return sorted(names)


def _inspect_volume(name: str, docker: Callable[..., Any] | None) -> dict[str, Any] | None:
    code, stdout, stderr = _capture(("volume", "inspect", name), docker)
    if code:
        lowered = stderr.lower()
        if "no such volume" in lowered or "no such object" in lowered or "volume not found" in lowered:
            return None
        raise CacheRetirementError(f"Volume inspection failed for {name}: {stderr.strip()[:500]}")
    try:
        value = json.loads(stdout)
    except json.JSONDecodeError as error:
        raise CacheRetirementError(f"Volume inspection is invalid JSON for {name}") from error
    if not isinstance(value, list) or len(value) != 1 or not isinstance(value[0], Mapping):
        raise CacheRetirementError(f"Volume inspection is ambiguous for {name}")
    document = dict(value[0])
    if document.get("Name") != name:
        raise CacheRetirementError(f"Volume identity changed for {name}")
    try:
        validate_local_named_volume(document, name)
    except DockerNamedVolumeSafetyError as error:
        raise CacheRetirementError(f"Unsafe Docker volume {name}: {error}") from error
    labels = document.get("Labels")
    if not isinstance(labels, Mapping):
        raise CacheRetirementError(f"Volume labels are malformed for {name}")
    return document


def _container_ids(docker: Callable[..., Any] | None) -> list[str]:
    ids = [line.strip() for line in _run(("ps", "--all", "--no-trunc", "--quiet"), docker).splitlines()
           if line.strip()]
    if len(ids) > 8192 or len(ids) != len(set(ids)) or any(_CONTAINER_ID.fullmatch(item) is None for item in ids):
        raise CacheRetirementError("Docker container inventory is oversized or ambiguous")
    return ids


def _container_inventory(docker: Callable[..., Any] | None) -> list[dict[str, Any]]:
    import docker_retirement_podman as podman

    if docker is None:
        binding = current_engine(for_command=True)
        if binding is not None:
            try:
                return list(inspect_consumers(binding, retry_vanished=True).documents)
            except EngineError as error:
                raise CacheRetirementError("Incomplete retirement consumer inventory") from error
    native = docker is None and podman.selected()
    ids = _container_ids(docker)
    for attempt in range(3):
        if not ids:
            return []
        try:
            raw = _run(("inspect", *ids), docker)
        except CacheRetirementError as error:
            if not native or error.__cause__ is not None:
                raise
            failure = error
        else:
            documents = _validate_container_inventory(ids, raw)
            if not native:
                return documents
            try:
                podman.attest_mounts(documents)
                return documents
            except podman.InspectFailed as error:
                failure = error
            except Exception as error:
                raise CacheRetirementError("Native Podman volume inventory was not confirmed") from error

        # A concurrent short-lived helper can exit between ps and either
        # inspect. Never filter it out or combine snapshots. Retry only after
        # a fresh listing proves an ID vanished, including any new consumers.
        if attempt == 2:
            break
        current = _container_ids(docker)
        if not set(ids).difference(current):
            break
        ids = current
    raise CacheRetirementError("Podman container inspection failed: " + str(failure)) from failure


def _validate_container_inventory(ids: list[str], raw: str) -> list[dict[str, Any]]:
    try:
        values = json.loads(raw)
    except json.JSONDecodeError as error:
        raise CacheRetirementError("Docker container inventory is invalid JSON") from error
    if not isinstance(values, list) or len(values) != len(ids):
        raise CacheRetirementError("Docker container inventory is incomplete")
    documents: list[dict[str, Any]] = []
    for item in values:
        if not isinstance(item, Mapping) or not _CONTAINER_ID.fullmatch(str(item.get("Id", ""))):
            raise CacheRetirementError("Docker container inspect is malformed")
        config = item.get("Config")
        mounts = item.get("Mounts")
        labels = config.get("Labels") if isinstance(config, Mapping) else None
        if not isinstance(config, Mapping) or (labels is not None and not isinstance(labels, Mapping)):
            raise CacheRetirementError("Docker container has no complete label inventory")
        if not isinstance(mounts, list) or any(
            not isinstance(mount, Mapping)
            or mount.get("Type") not in {"volume", "bind", "tmpfs", "npipe"}
            or (mount.get("Type") == "volume" and not isinstance(mount.get("Name"), str))
            for mount in mounts
        ):
            raise CacheRetirementError("Docker container has no complete mount inventory")
        normalized = dict(item)
        normalized["Config"] = {**dict(config), "Labels": dict(labels or {})}
        documents.append(normalized)
    if {item["Id"] for item in documents} != set(ids):
        raise CacheRetirementError("Docker container inventory changed during inspection")
    return documents


def _identity(control: Any, layout: Mapping[str, Any]) -> dict[str, str]:
    identity = _mapping(getattr(control, "identity", None), "BuildControl identity")
    worktree_id = _text(layout.get("worktree_id"), "worktree_id")
    if _WORKTREE_ID.fullmatch(worktree_id) is None:
        raise CacheRetirementError("worktree_id is not a safe registered identifier")
    if identity.get("checkout_kind") != "worktree" or worktree_id == "master":
        raise CacheRetirementError("Cache retirement is allowed only for a registered non-master worktree")
    source_root = str(Path(_text(layout.get("repo_root"), "repo_root")).resolve(strict=True))
    project_id = layout.get("project_id")
    environment = layout.get("env")
    if project_id is None and isinstance(environment, Mapping):
        project_id = environment.get("FULLMAG_PROJECT_ID")
    if not isinstance(project_id, str) or _ID.fullmatch(project_id) is None:
        raise CacheRetirementError("Resolved Fullmag project_id is invalid")
    if (identity.get("worktree_id") != worktree_id
            or identity.get("project_id") != project_id
            or identity.get("source_root") != source_root):
        raise CacheRetirementError("BuildControl identity differs from the selected registered worktree")
    project = _text(getattr(control, "project", None), "Compose project")
    segment = re.sub(r"[^a-z0-9_-]+", "-", worktree_id).strip("-")
    if project != f"fullmag-worktree-{segment}":
        raise CacheRetirementError("Compose project is not the exact worktree project")
    from docker_backend_volume_cache import BackendVolumeCacheError, _safe_project_id

    try:
        cache_project_id = _safe_project_id(layout)
    except BackendVolumeCacheError as error:
        raise CacheRetirementError("Resolved backend cache project identity is invalid") from error
    result = {"worktree_id": worktree_id, "source_root": source_root,
              "project_id": project_id, "compose_project": project}
    # Preserve the identity of durable plans written with a common project ID.
    if cache_project_id != project_id:
        result["cache_project_id"] = cache_project_id
    return result


def _cache_project_id(identity: Mapping[str, str]) -> str:
    return identity.get("cache_project_id", identity["project_id"])


def _same_volume_identity(first: Mapping[str, Any], second: Mapping[str, Any]) -> bool:
    name = second.get("Name", second.get("name"))
    return (first.get("Name") == name
            and first.get("Mountpoint", first.get("mountpoint"))
            == second.get("Mountpoint", second.get("mountpoint"))
            and first.get("Labels", first.get("labels"))
            == second.get("Labels", second.get("labels"))
            and all(first.get(key) == second.get(key) for key in ("Driver", "Options", "Scope")
                    if key in second))


def _private_group_registry(control: Any, layout: Mapping[str, Any],
                            identity: Mapping[str, str],
                            docker: Callable[..., Any] | None) -> dict[str, Any] | None:
    try:
        registry = control.read(GROUP_STORAGE_REGISTRY_PATH, optional=True)
        marker = control.read(GROUP_STORAGE_OWNER_PATH, optional=True)
    except Exception as error:
        raise CacheRetirementError("Private group cache registry/owner could not be read") from error
    if registry is None:
        if marker is not None:
            raise CacheRetirementError("Private group owner exists without an exact cache registry; namespaces retained")
        return None
    if (not isinstance(registry, Mapping)
            or set(registry) != {"schema", "state", "profile"}
            or registry.get("schema") != PRIVATE_GROUP_REGISTRY_SCHEMA
            or registry.get("state") != "ready"):
        raise CacheRetirementError("Private group cache registry is malformed or not ready")
    try:
        import docker_backend_volume_cache as cache
        import docker_group_storage as group_storage

        owner = group_storage.owner_manifest(control, identity["source_root"])
    except Exception as error:
        raise CacheRetirementError("Private group cache has no canonical source owner") from error
    if not isinstance(marker, Mapping) or dict(marker) != owner:
        raise CacheRetirementError("Private group storage owner marker differs; namespaces retained")
    profile = registry.get("profile")
    if not isinstance(profile, Mapping):
        raise CacheRetirementError("Private group cache profile is malformed")
    namespace = getattr(control, "namespace", "")
    prepared_owner = None
    if "prepared_group_owner" in profile:
        # Root labels can predate the current namespace. Only the canonical
        # marker and the resolver's independent source identity may authorize it.
        if (not namespace or not _SHA.fullmatch(str(getattr(control, "namespace_registry_sha256", "")))
                or not isinstance(layout.get("env"), Mapping)
                or layout["env"].get("FULLMAG_PROJECT_ID") != identity["project_id"]
                or profile.get("source_project_id") != identity["project_id"]
                or profile["prepared_group_owner"] != owner):
            raise CacheRetirementError("Prepared owner is not bound to the current source and namespace")
        active = getattr(control, "_active_operation", None)
        if active is not None:
            try:
                group_storage._validate_operation(control, active, identity["source_root"])
                if active["receipt"]["phase"] != "cache-retirement":
                    raise CacheRetirementError("Retirement requires its own live lease")
                control._assert_live_operation_helper(active)
            except (RuntimeError, ValueError, KeyError) as error:
                raise CacheRetirementError("Prepared owner lacks the correct live lease") from error
        prepared_owner = owner
    try:
        planned = cache._plan(
            {**dict(layout), "project_id": _cache_project_id(identity),
             "worktree_id": identity["worktree_id"],
             "compose_project": identity["compose_project"]},
            identity["source_root"], profile.get("runtime_image_id"),
            layout["storage_root"], source_root=identity["source_root"],
            toolchain_image=profile.get("toolchain_image_id"),
            cargo_profile=profile.get("cargo_profile"),
            control_volume_name=control.volume, control_namespace=namespace,
            shared_packages=True, group_volume=True,
            group_helper_id=profile.get("group_helper_id"), prepared_group_owner=prepared_owner,
        )
        if (profile.get("state") != "ready" or profile.get("group_volume") is not True
                or profile.get("shared_packages") is not True
                or profile.get("volume_names", {}).get(cache.BUILD_VOLUME_ROLE) != control.volume
                or profile.get("project_id") != _cache_project_id(identity)
                or profile.get("worktree_id") != identity["worktree_id"]
                or profile.get("control_project") != identity["compose_project"]
                or profile.get("control_namespace") != namespace):
            raise CacheRetirementError("Private group cache profile is not bound to this worktree/control volume")
        expected_unit = cache._sha256({
            "schema": _PRIVATE_UNIT_SCHEMA,
            "project_id": _cache_project_id(identity),
            "worktree_id": identity["worktree_id"],
            "source_root": identity["source_root"],
        })
        if profile.get("unit_key") != expected_unit or profile.get("owner_id") != expected_unit:
            raise CacheRetirementError("Private group cache unit/owner is not the stable source-bound identity")
        documents = profile.get("volume_documents")
        receipt = profile.get("maintenance_receipt")
        validated = cache.validate(planned, documents, receipt)
        if _canonical(dict(profile)) != _canonical(validated):
            raise CacheRetirementError("Private group cache profile, owner markers or probes are not exact")
        control_doc = _inspect_volume(control.volume, docker)
        shared_doc = _shared_package(control, identity, docker)
        if control_doc is None or shared_doc is None:
            raise CacheRetirementError("Private group control/shared package volume is missing")
        current_docs = validated["volume_documents"]
        if (not _same_volume_identity(current_docs[cache.BUILD_VOLUME_ROLE], control_doc)
                or not _same_volume_identity(current_docs[cache.CONTROL_VOLUME_ROLE], control_doc)
                or not _same_volume_identity(current_docs[cache.PACKAGE_VOLUME_ROLE], shared_doc)):
            raise CacheRetirementError("Private group cache volume documents differ from current Docker inventory")
    except CacheRetirementError:
        raise
    except (cache.BackendVolumeCacheError, AttributeError, KeyError, TypeError, ValueError) as error:
        raise CacheRetirementError(f"Private group cache registry validation failed: {error}") from error
    unit_key = profile.get("unit_key")
    if not isinstance(unit_key, str) or _SHA.fullmatch(unit_key) is None:
        raise CacheRetirementError("Private group cache has no exact stable unit key")
    return {
        "registry_sha256": hashlib.sha256(_canonical(dict(registry))).hexdigest(),
        "owner_sha256": hashlib.sha256(_canonical(dict(owner))).hexdigest(),
        "profile_sha256": hashlib.sha256(_canonical(dict(profile))).hexdigest(),
        "unit_key": unit_key,
        "volume_name": control.volume,
        "mountpoint": control_doc["Mountpoint"],
        "build_subpath": profile.get("build_subpath"),
        "owner_id": profile.get("owner_id"),
    }


def _private_group_cleanup_script(owner: Mapping[str, Any], group: Mapping[str, Any], *,
                                  plan_sha256: str,
                                  control_root: str = "/control",
                                  backend_root: str = "/private-backend",
                                  frontend_root: str = "/private-frontend") -> str:
    marker = (json.dumps(dict(owner), sort_keys=True, separators=(",", ":"),
                         ensure_ascii=True) + "\n").encode("utf-8")
    encoded = base64.b64encode(marker).decode("ascii")
    leaves = json.dumps({role: list(paths) for role, paths in _PRIVATE_CACHE_LEAVES.items()},
                        sort_keys=True, separators=(",", ":"))
    next_aliases = json.dumps(_PRIVATE_NEXT_CACHE_ALIASES,
                              sort_keys=True, separators=(",", ":"))
    expected_values = {key: group[key] for key in
                       ("unit_key", "registry_sha256", "owner_sha256")}
    expected_values["plan_sha256"] = plan_sha256
    expected = json.dumps(expected_values, sort_keys=True, separators=(",", ":"))
    preserved = json.dumps(list(_PRIVATE_PRESERVED), separators=(",", ":"))
    roots = json.dumps({"control": control_root, "backend": backend_root,
                        "frontend": frontend_root}, sort_keys=True, separators=(",", ":"))
    return textwrap.dedent(f'''\
        python3 - <<'PY'
        import base64, json, os, stat

        expected_marker = base64.b64decode("{encoded}", validate=True)
        leaves = json.loads({leaves!r})
        next_aliases = json.loads({next_aliases!r})
        expected = json.loads({expected!r})
        preserved = json.loads({preserved!r})
        paths = json.loads({roots!r})
        flags = os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW | os.O_CLOEXEC

        def opened_dir(parent_fd, name):
            before = os.stat(name, dir_fd=parent_fd, follow_symlinks=False)
            if not stat.S_ISDIR(before.st_mode) or stat.S_ISLNK(before.st_mode):
                raise SystemExit("cache path ancestry is linked or not a directory")
            fd = os.open(name, flags, dir_fd=parent_fd)
            after = os.fstat(fd)
            if (not stat.S_ISDIR(after.st_mode) or before.st_dev != after.st_dev
                    or before.st_ino != after.st_ino):
                os.close(fd)
                raise SystemExit("cache path changed while opening")
            return fd

        control_fd = os.open(paths["control"], flags)
        private_fd = opened_dir(control_fd, "private")
        marker_fd = os.open(".owner.json", os.O_RDONLY | os.O_NOFOLLOW | os.O_CLOEXEC,
                            dir_fd=private_fd)
        try:
            marker_stat = os.fstat(marker_fd)
            if not stat.S_ISREG(marker_stat.st_mode) or marker_stat.st_nlink != 1:
                raise SystemExit("private group owner marker is not a single regular file")
            marker_data = bytearray()
            while len(marker_data) <= 65536:
                chunk = os.read(marker_fd, min(4096, 65537 - len(marker_data)))
                if not chunk:
                    break
                marker_data.extend(chunk)
            if bytes(marker_data) != expected_marker:
                raise SystemExit("private group owner marker changed")
        finally:
            os.close(marker_fd)
            os.close(private_fd)
            os.close(control_fd)

        def clear_tree(fd):
            for name in os.listdir(fd):
                item = os.stat(name, dir_fd=fd, follow_symlinks=False)
                if stat.S_ISDIR(item.st_mode) and not stat.S_ISLNK(item.st_mode):
                    child = opened_dir(fd, name)
                    try:
                        clear_tree(child)
                    finally:
                        os.close(child)
                    os.rmdir(name, dir_fd=fd)
                else:
                    os.unlink(name, dir_fd=fd)

        def list_dir(fd, parts):
            current = os.dup(fd)
            try:
                for part in parts:
                    try:
                        next_fd = opened_dir(current, part)
                    except FileNotFoundError:
                        return []
                    os.close(current)
                    current = next_fd
                values = sorted(os.listdir(current))
                if len(values) > 512:
                    raise SystemExit("retained cache inventory exceeds its report bound")
                return values
            finally:
                os.close(current)

        def bounded_names(fd):
            values = sorted(os.listdir(fd))
            if len(values) > 512:
                raise SystemExit("retained cache inventory exceeds its report bound")
            return values

        def open_parent(root_fd, parts):
            current = os.dup(root_fd)
            try:
                for part in parts:
                    next_fd = opened_dir(current, part)
                    os.close(current)
                    current = next_fd
                return current
            except FileNotFoundError:
                os.close(current)
                return None
            except BaseException:
                os.close(current)
                raise

        def clear_directory_leaf(root_fd, role, relative, report_states):
            parts = relative.split("/")
            parent = open_parent(root_fd, parts[:-1])
            report_key = role + "/" + relative
            if parent is None:
                report_states[report_key] = "absent"
                return
            try:
                try:
                    metadata = os.stat(parts[-1], dir_fd=parent,
                                       follow_symlinks=False)
                except FileNotFoundError:
                    report_states[report_key] = "absent"
                    return
                if not stat.S_ISDIR(metadata.st_mode) or stat.S_ISLNK(metadata.st_mode):
                    raise SystemExit("allowlisted cache leaf is linked or not a directory")
                target_fd = opened_dir(parent, parts[-1])
                try:
                    clear_tree(target_fd)
                finally:
                    os.close(target_fd)
                os.rmdir(parts[-1], dir_fd=parent)
                report_states[report_key] = "cleared"
            finally:
                os.close(parent)

        def unlink_next_aliases(root_fd):
            states = {{}}
            opened_aliases = []
            try:
                for relative, binding in next_aliases.items():
                    parts = relative.split("/")
                    parent = open_parent(root_fd, parts[:-1])
                    if parent is None:
                        states["frontend/" + relative] = "absent"
                        continue
                    try:
                        try:
                            metadata = os.stat(parts[-1], dir_fd=parent,
                                               follow_symlinks=False)
                        except FileNotFoundError:
                            states["frontend/" + relative] = "absent"
                            continue
                        if stat.S_ISLNK(metadata.st_mode):
                            actual_target = os.readlink(parts[-1], dir_fd=parent)
                            if actual_target != binding["target"]:
                                raise SystemExit("managed Next cache alias target does not match")
                            kind = "symlink"
                        elif stat.S_ISDIR(metadata.st_mode):
                            kind = "legacy-directory"
                        else:
                            raise SystemExit("managed Next cache alias is not a directory or symlink")
                        opened_aliases.append((parent, parts[-1], relative, kind))
                        parent = None
                    finally:
                        if parent is not None:
                            os.close(parent)

                for parent, name, relative, kind in opened_aliases:
                    if kind == "symlink":
                        metadata = os.stat(name, dir_fd=parent, follow_symlinks=False)
                        if (
                            not stat.S_ISLNK(metadata.st_mode)
                            or os.readlink(name, dir_fd=parent)
                            != next_aliases[relative]["target"]
                        ):
                            raise SystemExit("managed Next cache alias changed before unlink")
                        os.unlink(name, dir_fd=parent)
                        states["frontend/" + relative] = "unlinked"
                    else:
                        clear_directory_leaf(root_fd, "frontend", relative, states)
                return states
            finally:
                for parent, _, _, _ in opened_aliases:
                    os.close(parent)

        states = {{}}
        roots = {{}}
        frontend_fd = os.open(paths["frontend"], flags)
        roots["frontend"] = (frontend_fd, bounded_names(frontend_fd))
        states.update(unlink_next_aliases(frontend_fd))
        for role, root_path in (("backend", paths["backend"]), ("frontend", paths["frontend"])):
            if role == "frontend":
                root_fd = frontend_fd
            else:
                root_fd = os.open(root_path, flags)
                roots[role] = (root_fd, bounded_names(root_fd))
            for relative in leaves[role]:
                clear_directory_leaf(root_fd, role, relative, states)

        for binding in next_aliases.values():
            clear_directory_leaf(frontend_fd, "frontend", binding["cache"], states)

        retained = {{role: {{"root_entries": entries,
                            "workspace_entries": list_dir(fd, ["workspace"]),
                            "control_room_entries": list_dir(fd, ["workspace", "apps", "control-room"])
                            if role == "frontend" else [],
                            "unknown_next_cache_entries": list_dir(fd, ["cache", "next"])
                            if role == "frontend" else []}}
                    for role, (fd, entries) in roots.items()}}
        for fd, _ in roots.values():
            os.close(fd)
        print(json.dumps({{"schema": "{PRIVATE_GROUP_CLEANUP_SCHEMA}", "state": "succeeded",
                          **expected, "leaves": states, "retained": retained,
                          "preserved": preserved}},
                         sort_keys=True, separators=(",", ":")))
        PY
    ''')


def _valid_private_group_cleanup_receipt(value: Any, group: Mapping[str, Any],
                                         plan_sha256: str) -> bool:
    expected = {
        "schema": PRIVATE_GROUP_CLEANUP_SCHEMA, "state": "succeeded",
        "plan_sha256": plan_sha256, "unit_key": group["unit_key"],
        "registry_sha256": group["registry_sha256"], "owner_sha256": group["owner_sha256"],
    }
    if (not isinstance(value, Mapping) or set(value) != {
            *expected, "leaves", "retained", "preserved"}
            or any(value.get(key) != expected_value for key, expected_value in expected.items())):
        return False
    legacy_leaves = {role + "/" + path for role, paths in _PRIVATE_CACHE_LEAVES.items()
                     for path in paths}
    alias_leaves = {"frontend/" + path for path in _PRIVATE_NEXT_CACHE_ALIASES}
    legacy_leaves.update(alias_leaves)
    expected_leaves = legacy_leaves | {
        "frontend/" + binding["cache"]
        for binding in _PRIVATE_NEXT_CACHE_ALIASES.values()
    }
    leaves = value.get("leaves")
    retained = value.get("retained")
    if (not isinstance(leaves, Mapping)
            or frozenset(leaves) not in {frozenset(expected_leaves), frozenset(legacy_leaves)}
            or not isinstance(retained, Mapping) or set(retained) != {"backend", "frontend"}
            or value.get("preserved") != list(_PRIVATE_PRESERVED)):
        return False
    leaf_keys = set(leaves)
    if leaf_keys == legacy_leaves:
        if any(state not in {"cleared", "absent"} for state in leaves.values()):
            return False
    elif (
        any(leaves[key] not in {"cleared", "absent"} for key in leaf_keys - alias_leaves)
        or any(leaves[key] not in {"unlinked", "cleared", "absent"} for key in alias_leaves)
    ):
        return False
    expected_retained_fields = {"root_entries", "workspace_entries", "control_room_entries",
                                "unknown_next_cache_entries"}
    return all(
        isinstance(retained.get(role), Mapping)
        and set(retained[role]) == expected_retained_fields
        and all(isinstance(retained[role].get(field), list)
                and len(retained[role][field]) <= 512
                and all(isinstance(item, str) for item in retained[role][field])
                for field in expected_retained_fields)
        for role in ("backend", "frontend")
    )


def _private_group_helper_image(control: Any, group: Mapping[str, Any]) -> str:
    """Return the planned group's backend image, which provides python3.

    The durable plan binds the whole registry and profile by hash, so the image
    is re-read here instead of widening the plan record.
    """
    try:
        registry = control.read(GROUP_STORAGE_REGISTRY_PATH, optional=True)
    except Exception as error:
        raise CacheRetirementError("Private group cache registry could not be re-read") from error
    profile = registry.get("profile") if isinstance(registry, Mapping) else None
    if (not isinstance(profile, Mapping)
            or hashlib.sha256(_canonical(dict(registry))).hexdigest() != group["registry_sha256"]
            or hashlib.sha256(_canonical(dict(profile))).hexdigest() != group["profile_sha256"]):
        raise CacheRetirementError("Private group cache registry changed before cache cleanup")
    image = profile.get("runtime_image_id")
    if not isinstance(image, str) or _IMAGE_ID.fullmatch(image) is None:
        raise CacheRetirementError("Private group cache profile has no immutable backend image")
    return image


def _private_group_cleanup_command(control: Any, script: str, helper_image: str) -> list[str]:
    """Run the root cleanup helper in the backend image, not the CUDA base.

    BuildControl helpers default to the CUDA base image, which ships bash but
    not python3. Keep every helper flag and swap only the image operand.
    """
    args = control.helper_args(script, initialize=True)
    if not isinstance(args, list) or args.count("--entrypoint") != 1:
        raise CacheRetirementError("Private cache cleanup helper has no unique entrypoint")
    operand = args.index("--entrypoint") + 2
    if (operand >= len(args) or args[operand - 1] != "/bin/bash"
            or args[operand] != getattr(control, "image", None)):
        raise CacheRetirementError("Private cache cleanup helper image operand differs from its pinned image")
    args[operand] = helper_image
    return args


def _clear_private_group_cache(control: Any, identity: Mapping[str, str],
                               group: Mapping[str, Any], operation: dict[str, Any],
                               plan_sha256: str, *, resumed_private_raw=None) -> dict[str, Any]:
    expected_receipt = {
        "schema": PRIVATE_GROUP_CLEANUP_SCHEMA,
        "unit_key": group["unit_key"], "registry_sha256": group["registry_sha256"],
        "owner_sha256": group["owner_sha256"], "plan_sha256": plan_sha256,
    }
    if resumed_private_raw is None:
        previous = control.read(PRIVATE_GROUP_RESULT_PATH, optional=True)
    else:
        raw = control.read_bytes(PRIVATE_GROUP_RESULT_PATH, optional=True)
        if raw is None:
            raise CacheRetirementError("Reconciled private cache receipt disappeared before retry")
        if raw != resumed_private_raw:
            raise CacheRetirementError("Prior private cache cleanup outcome is not proven; retaining group data")
        previous = json.loads(raw)
    if previous is not None:
        if (not isinstance(previous, Mapping)
                or any(previous.get(key) != value for key, value in expected_receipt.items())):
            raise CacheRetirementError("Private group cache cleanup receipt differs from the durable plan")
        if _valid_private_group_cleanup_receipt(previous, group, plan_sha256):
            return dict(previous)
        if resumed_private_raw is None:
            raise CacheRetirementError("Prior private cache cleanup outcome is not proven; retaining group data")
    if getattr(control, "_active_operation", operation) is not operation:
        raise CacheRetirementError("Private cache cleanup requires the active BuildControl operation")
    import docker_group_storage as group_storage

    attempt = operation.get("receipt", {}).get("attempt")
    if attempt is not None:
        expected_receipt["attempt"] = attempt
    try:
        owner = group_storage.owner_manifest(control, identity["source_root"])
        if hashlib.sha256(_canonical(owner)).hexdigest() != group["owner_sha256"]:
            raise CacheRetirementError("Private group owner changed before cache cleanup")
        script = _private_group_cleanup_script(owner, group, plan_sha256=plan_sha256)
        args = _private_group_cleanup_command(
            control, script, _private_group_helper_image(control, group))
        entrypoint = args.index("--entrypoint")
        mounts = [*group_storage.cli_mount_args(control, "backend", "/private-backend"),
                  *group_storage.cli_mount_args(control, "frontend", "/private-frontend")]
        args[entrypoint:entrypoint] = mounts
        for index, argument in enumerate(args[:-1]):
            if argument == "--mount" and args[index + 1].startswith(
                    "type=volume,src=" + control.volume + ",dst=/control,"):
                args[index + 1] += ",readonly"
                break
        else:
            raise CacheRetirementError("Private cache cleanup helper has no bounded control mount")
        operation["daemon_pending"] = True
        control.write(PRIVATE_GROUP_RESULT_PATH, {**expected_receipt, "state": "started"})
        result = bounded_capture(args, data=b"", timeout=900, maximum=128 * 1024)
        if getattr(result, "returncode", 1) != 0:
            control.write(PRIVATE_GROUP_RESULT_PATH,
                          {**expected_receipt, "state": "outcome-unknown"})
            diagnostic = bytes(result.stderr).decode("utf-8", errors="replace").strip()[-500:]
            raise CacheRetirementError(
                "Private group cache helper did not prove its daemon-side outcome; "
                "the BuildControl lease is retained" + (f": {diagnostic}" if diagnostic else "")
            )
        value = json.loads(bytes(result.stdout).decode("utf-8"))
        if (not isinstance(value, Mapping)
                or any(value.get(key) != expected_receipt.get(key) for key in
                       ("unit_key", "registry_sha256", "owner_sha256"))
                or value.get("plan_sha256") != plan_sha256
                or not _valid_private_group_cleanup_receipt(value, group, plan_sha256)):
            raise CacheRetirementError("Private group cache cleanup helper returned an incomplete receipt")
        receipt = dict(value)
        control.write(PRIVATE_GROUP_RESULT_PATH, receipt)
        operation["daemon_pending"] = False
        return receipt
    except CacheRetirementError:
        raise
    except Exception as error:
        if operation["daemon_pending"]:
            try:
                control.write(PRIVATE_GROUP_RESULT_PATH,
                              {**expected_receipt, "state": "outcome-unknown"})
            except Exception:
                pass
        raise CacheRetirementError("Private group cache cleanup could not be confirmed; later retirement is retained") from error


def _group_match(document: Mapping[str, Any], identity: Mapping[str, str]) -> bool:
    labels = document["Config"]["Labels"]
    return (
        labels.get("org.fullmag.source.worktree-id") == identity["worktree_id"]
        or labels.get("org.fullmag.compose.project") == identity["compose_project"]
        or labels.get("com.docker.compose.project") == identity["compose_project"]
    )


def _check_group_empty(
    documents: list[dict[str, Any]], identity: Mapping[str, str], allowed_helpers: set[str] = frozenset()
) -> None:
    for document in documents:
        labels = document["Config"]["Labels"]
        if not _group_match(document, identity):
            continue
        if document["Id"] not in allowed_helpers:
            raise CacheRetirementError(
                "Worktree Compose group still has retained containers; drain and remove all services/helpers first"
            )
        if (labels.get("com.docker.compose.project") != identity["compose_project"]
                or labels.get("org.fullmag.compose.project") != identity["compose_project"]
                or labels.get("org.fullmag.source.project-id") != identity["project_id"]
                or labels.get("org.fullmag.source.worktree-id") != identity["worktree_id"]
                or labels.get("org.fullmag.source.checkout-kind") != "worktree"):
            raise CacheRetirementError("Retirement helper container identity is not exact")


def _expected_backend_profile(control: Any, layout: Mapping[str, Any], identity: Mapping[str, str],
                              labels: Mapping[str, Any], role: str) -> dict[str, Any]:
    import docker_backend_volume_cache as cache

    worktree = labels.get(cache.LABEL_WORKTREE)
    cache_key = labels.get(cache.LABEL_CACHE_KEY)
    toolchain = labels.get(cache.LABEL_TOOLCHAIN)
    cargo_profile = labels.get(cache.LABEL_CARGO_PROFILE)
    unit = labels.get(cache.LABEL_UNIT)
    if (worktree != identity["worktree_id"] or not isinstance(cache_key, str) or _SHA.fullmatch(cache_key) is None
            or not isinstance(toolchain, str) or not re.fullmatch(r"sha256:[0-9a-f]{64}", toolchain)
            or cargo_profile not in cache.SUPPORTED_CARGO_PROFILES
            or not isinstance(unit, str) or _SHA.fullmatch(unit) is None):
        raise CacheRetirementError("Backend cache volume identity labels are incomplete")
    project_layout = {**dict(layout), "project_id": _cache_project_id(identity),
                      "compose_project": identity["compose_project"]}
    shared_packages = role == cache.BUILD_VOLUME_ROLE
    try:
        profile = cache._plan(
            project_layout, identity["source_root"], toolchain, layout["storage_root"],
            source_root=identity["source_root"], toolchain_image=toolchain,
            cargo_profile=cargo_profile, control_volume_name=control.volume,
            control_namespace=getattr(control, "namespace", ""),
            shared_packages=shared_packages,
        )
        if profile["cache_key"] != cache_key or profile["unit_key"] != unit:
            raise CacheRetirementError("Backend cache key/unit does not derive from this worktree")
        expected = cache.volume_labels(profile, role)
        if dict(labels) != expected:
            raise CacheRetirementError("Backend cache volume labels are not exact")
        return profile
    except cache.BackendVolumeCacheError as error:
        raise CacheRetirementError(f"Backend cache profile is invalid: {error}") from error


def _backend_volumes(control: Any, layout: Mapping[str, Any], identity: Mapping[str, str],
                     docker: Callable[..., Any] | None, *, allow_orphan_packages: bool = False
                     ) -> tuple[list[dict[str, Any]], list[str]]:
    import docker_backend_volume_cache as cache

    # Scope loosely enough to notice malformed identity labels for this
    # exact project and worktree, then validate the complete set below.
    filters = {cache.LABEL_PROJECT: _cache_project_id(identity),
               cache.LABEL_WORKTREE: identity["worktree_id"]}
    names = _list_volumes(filters, docker)
    builds: dict[str, dict[str, Any]] = {}
    packages: list[dict[str, Any]] = []
    for name in names:
        document = _inspect_volume(name, docker)
        if document is None:
            raise CacheRetirementError(f"Backend cache volume disappeared during inventory: {name}")
        labels = document["Labels"]
        role = labels.get(cache.LABEL_ROLE)
        if role not in {cache.BUILD_VOLUME_ROLE, cache.PACKAGE_VOLUME_ROLE}:
            raise CacheRetirementError(f"Unknown backend cache volume role; retained: {name}")
        profile = _expected_backend_profile(control, layout, identity, labels, role)
        if name != profile["volume_names"][role]:
            raise CacheRetirementError(f"Backend cache volume name is not derived from its identity: {name}")
        try:
            cache._validate_volume_document(document, profile, role)
        except cache.BackendVolumeCacheError as error:
            raise CacheRetirementError(f"Backend cache volume is not exact: {name}: {error}") from error
        item = {"name": name, "kind": "backend-build" if role == cache.BUILD_VOLUME_ROLE else "backend-package",
                "unit_key": profile["unit_key"], "labels": dict(labels),
                "mountpoint": document["Mountpoint"]}
        if role == cache.BUILD_VOLUME_ROLE:
            if item["unit_key"] in builds:
                raise CacheRetirementError("Duplicate backend build cache unit identity")
            builds[item["unit_key"]] = item
        else:
            packages.append(item)
    for package in packages:
        if not allow_orphan_packages and package["unit_key"] not in builds:
            raise CacheRetirementError("Private backend package volume has no verified build-volume owner")
    return sorted([*builds.values(), *packages], key=lambda item: (item["kind"], item["name"])), sorted(builds)


def _frontend_volumes(control: Any, identity: Mapping[str, str],
                      docker: Callable[..., Any] | None) -> list[dict[str, Any]]:
    from docker_frontend_cache import (
        PROFILE, SCHEMA, VOLUME_KEY_LABEL, VOLUME_PROFILE_LABEL,
        VOLUME_PROJECT_LABEL, VOLUME_SCHEMA_LABEL, _v2_volume_name,
    )

    result: dict[str, dict[str, Any]] = {}
    v2_prefix = identity["compose_project"] + "-fullmag-frontend-dev-v2-"
    v2_hash = hashlib.sha256(identity["compose_project"].encode("utf-8")).hexdigest()[:24]
    v2_hashed_prefix = f"fullmag-fe-v2-{v2_hash}-"
    # Catch both malformed names with our project prefix and valid v2 identity
    # labels attached to a renamed volume.
    v2_filters = {VOLUME_SCHEMA_LABEL: SCHEMA, VOLUME_PROFILE_LABEL: PROFILE,
                  VOLUME_PROJECT_LABEL: identity["compose_project"]}
    candidates = set(_list_volumes(v2_filters, docker))
    candidates.update(name for name in _list_volumes({}, docker)
                      if name.startswith((v2_prefix, v2_hashed_prefix)))
    for name in sorted(candidates):
        document = _inspect_volume(name, docker)
        if document is None:
            raise CacheRetirementError(f"Frontend v2 volume disappeared during inventory: {name}")
        labels = document["Labels"]
        key = labels.get(VOLUME_KEY_LABEL)
        expected = {VOLUME_SCHEMA_LABEL: SCHEMA, VOLUME_PROFILE_LABEL: PROFILE,
                    VOLUME_PROJECT_LABEL: identity["compose_project"], VOLUME_KEY_LABEL: key}
        if (not isinstance(key, str) or _SHA.fullmatch(key) is None or dict(labels) != expected
                or name != _v2_volume_name(identity["compose_project"], key)):
            raise CacheRetirementError(f"Frontend v2 volume identity is not exact: {name}")
        result[name] = {"name": name, "kind": "frontend-v2", "labels": dict(labels),
                        "mountpoint": document["Mountpoint"]}

    labels_from_control = {
        key: value for key, value in _mapping(getattr(control, "labels", None), "BuildControl labels").items()
        if isinstance(key, str) and key.startswith("org.fullmag.")
    }
    v1_filters = {**labels_from_control, "org.fullmag.build.role": "frontend"}
    for name in _list_volumes(v1_filters, docker):
        document = _inspect_volume(name, docker)
        if document is None:
            raise CacheRetirementError(f"Legacy frontend volume disappeared during inventory: {name}")
        labels = document["Labels"]
        match = _V1_FRONTEND.fullmatch(name)
        key = labels.get("org.fullmag.build.cache-key")
        expected = {**labels_from_control, "org.fullmag.build.role": "frontend",
                    "org.fullmag.build.cache-key": key}
        if (match is None or not isinstance(key, str) or _SHA.fullmatch(key) is None
                or match.group(1) != key[:24] or dict(labels) != expected):
            raise CacheRetirementError(f"Legacy frontend volume ownership is not exact: {name}")
        result[name] = {"name": name, "kind": "frontend-v1", "labels": dict(labels),
                        "mountpoint": document["Mountpoint"]}
    return sorted(result.values(), key=lambda item: (item["kind"], item["name"]))


def _shared_package(control: Any, identity: Mapping[str, str], docker: Callable[..., Any] | None):
    import docker_shared_build_storage as shared

    name = shared.shared_volume_names(_cache_project_id(identity))[shared.PACKAGE_ROLE]
    document = _inspect_volume(name, docker)
    if document is None:
        return None
    try:
        validated = shared.validate_volume_document(document, _cache_project_id(identity), shared.PACKAGE_ROLE)
    except shared.SharedBuildStorageError as error:
        raise CacheRetirementError(f"Shared package volume identity is unsafe: {error}") from error
    return {"name": name, "labels": dict(validated["Labels"]), "mountpoint": validated["Mountpoint"]}


def _safe_subpath(cache: Any, document: Mapping[str, Any], mount: Mapping[str, Any],
                  target: str, name: str, mountpoint: str) -> str:
    try:
        return cache._observed_volume_subpath(document, mount, target, name, mountpoint)
    except cache.BackendVolumeCacheError as error:
        raise CacheRetirementError(f"Shared package consumer subpath is unknown: {error}") from error


def _recorded_cache_key(cache: Any, source_root: Any, worktree: Any,
                        toolchain: Any, cargo_profile: Any) -> dict[str, Any]:
    """Rebuild a recorded cache identity without consulting the source checkout."""

    if (not isinstance(source_root, str) or not source_root
            or any(unicodedata.category(character) == "Cc" for character in source_root)):
        raise CacheRetirementError("Recorded source root is missing or contains control characters")

    if source_root.startswith("/"):
        if (source_root.startswith("//") or source_root.endswith("/")
                or "//" in source_root or "\\" in source_root):
            raise CacheRetirementError("Recorded POSIX source root is not canonical")
        path = PurePosixPath(source_root)
        if (not path.is_absolute() or str(path) != source_root
                or any(part in {".", ".."} for part in path.parts[1:])):
            raise CacheRetirementError("Recorded POSIX source root is not canonical")
    elif (len(source_root) >= 3 and source_root[0].isalpha()
          and source_root[1] == ":" and source_root[2] == "\\"):
        if "/" in source_root or "\\\\" in source_root or source_root.endswith("\\"):
            raise CacheRetirementError("Recorded Windows source root is not canonical")
        path = PureWindowsPath(source_root)
        if (not path.is_absolute() or str(path) != source_root
                or path.drive != source_root[:2] or not path.root
                or any(part in {".", ".."} for part in path.parts[1:])):
            raise CacheRetirementError("Recorded Windows source root is not canonical")
    else:
        raise CacheRetirementError("Recorded source root must be a local absolute POSIX or Windows drive path")

    try:
        worktree = cache._require_worktree_identifier(worktree)
        toolchain = cache._require_image_id(toolchain, "toolchain_image")
    except cache.BackendVolumeCacheError as error:
        raise CacheRetirementError("Recorded cache identity has an invalid worktree or toolchain") from error
    if not isinstance(cargo_profile, str) or cargo_profile not in cache.SUPPORTED_CARGO_PROFILES:
        raise CacheRetirementError("Recorded cache identity has an unsupported cargo profile")

    inputs = {
        "source_root": source_root,
        "worktree_id": worktree,
        "toolchain_image_id": toolchain,
        "cargo_profile": cargo_profile,
    }
    return {
        "schema": cache.KEY_SCHEMA,
        "key": cache._sha256({"schema": cache.KEY_SCHEMA, **inputs}),
        "inputs": inputs,
    }


def _registered_other_shared_consumer(document: Mapping[str, Any], identity: Mapping[str, str],
                                      shared_doc: Mapping[str, Any], retiring_units: set[str]) -> None:
    import docker_backend_volume_cache as cache

    labels = document["Config"]["Labels"]
    env_items = document["Config"].get("Env")
    if not isinstance(env_items, list) or any(not isinstance(item, str) for item in env_items):
        raise CacheRetirementError("Shared package consumer environment is malformed")
    environment = dict(item.split("=", 1) for item in env_items if "=" in item)
    volume = shared_doc["name"]
    mounts = [mount for mount in document["Mounts"] if mount.get("Type") == "volume" and mount.get("Name") == volume]
    unit = labels.get(cache.LABEL_UNIT)
    if worktree := labels.get(cache.LABEL_WORKTREE):
        if worktree == identity["worktree_id"]:
            raise CacheRetirementError("A container still consumes the retiring worktree's shared package namespace")
    if isinstance(unit, str) and unit in retiring_units:
        raise CacheRetirementError("A container still consumes a retiring groups/<unit_key> namespace")
    project_id = _cache_project_id(identity)
    maintenance = cache._is_registered_shared_maintenance(document["Config"], labels, project_id)
    compose_project = labels.get("com.docker.compose.project")
    worktree = labels.get(cache.LABEL_WORKTREE)
    cache_key = labels.get(cache.LABEL_CACHE_KEY)
    toolchain = labels.get(cache.LABEL_TOOLCHAIN)
    cargo_profile = labels.get(cache.LABEL_CARGO_PROFILE)
    if (labels.get(cache.LABEL_SCHEMA) != cache.SCHEMA
            or labels.get(cache.LABEL_PROFILE) != cache.PROFILE
            or labels.get(cache.LABEL_PROJECT) != project_id
            or not isinstance(unit, str) or _SHA.fullmatch(unit) is None
            or labels.get(cache.LABEL_OWNER) != unit
            or not isinstance(cache_key, str) or _SHA.fullmatch(cache_key) is None
            or not isinstance(worktree, str) or _WORKTREE_ID.fullmatch(worktree) is None
            or not isinstance(toolchain, str) or re.fullmatch(r"sha256:[0-9a-f]{64}", toolchain) is None
            or cargo_profile not in cache.SUPPORTED_CARGO_PROFILES):
        raise CacheRetirementError("Unknown shared package consumer identity; all shared root consumers must be registered")
    checkout_kind = labels.get("org.fullmag.source.checkout-kind")
    expected_compose = ("fullmag-master" if checkout_kind == "main-checkout"
                        else "fullmag-worktree-" + re.sub(r"[^a-z0-9_-]+", "-", worktree).strip("-"))
    # Current Compose pins source identity in labels and only exports the host
    # source path. Older profiles can also carry the matching source env pins.
    source_pins = {
        "FULLMAG_SOURCE_PROJECT_ID": identity["project_id"],
        "FULLMAG_SOURCE_WORKTREE_ID": worktree,
        "FULLMAG_SOURCE_CHECKOUT_KIND": checkout_kind,
    }
    if (compose_project != expected_compose
            or labels.get("org.fullmag.source.project-id") != identity["project_id"]
            or labels.get("org.fullmag.source.worktree-id") != worktree
            or checkout_kind not in {"worktree", "main-checkout"}
            or labels.get("org.fullmag.compose.project") != expected_compose
            or any(environment.get(key, value) != value for key, value in source_pins.items())
            or environment.get("FULLMAG_BACKEND_CACHE_SCHEMA") != cache.SCHEMA
            or environment.get("FULLMAG_BACKEND_CACHE_PROFILE") != cache.PROFILE
            or environment.get("FULLMAG_BACKEND_CACHE_PROJECT_ID") != project_id
            or environment.get("FULLMAG_BACKEND_CACHE_UNIT_KEY") != unit
            or environment.get("FULLMAG_BACKEND_CACHE_OWNER_ID") != unit
            or environment.get("FULLMAG_BACKEND_CACHE_KEY") != cache_key
            or environment.get("FULLMAG_BACKEND_CACHE_WORKTREE_ID") != worktree
            or environment.get("FULLMAG_BACKEND_CACHE_TOOLCHAIN_IMAGE_ID") != toolchain
            or environment.get("FULLMAG_BACKEND_CARGO_PROFILE") != cargo_profile
            or environment.get("FULLMAG_SHARED_BACKEND_STORE") != cache.SHARED_BACKEND_TARGET
            or environment.get("FULLMAG_SHARED_BACKEND_GROUP") != cache.shared_group(unit)):
        raise CacheRetirementError("Shared package consumer labels/environment do not form one exact registered identity")
    source_root = environment.get("FULLMAG_SOURCE_HOST_ROOT", environment.get("FULLMAG_SOURCE_ROOT"))
    try:
        key_document = _recorded_cache_key(cache, source_root, worktree, toolchain, cargo_profile)
    except (cache.BackendVolumeCacheError, TypeError, ValueError) as error:
        raise CacheRetirementError("Shared package consumer source root cannot be qualified") from error
    storage_profile = environment.get("FULLMAG_PRIVATE_GROUP_STORAGE")
    if storage_profile == "group-volume-v1":
        from bootstrap_docker_toolchain import control_volume_name

        build_volume = control_volume_name(expected_compose)
        expected_unit = cache._sha256({
            "schema": _PRIVATE_UNIT_SCHEMA, "project_id": project_id,
            "worktree_id": worktree, "source_root": key_document["inputs"]["source_root"],
        })
        if environment.get("FULLMAG_BACKEND_CACHE_CONTROL_VOLUME") != build_volume:
            raise CacheRetirementError("Shared package consumer group control volume is not canonical")
    elif storage_profile is None:
        expected_unit = cache._sha256({
            "schema": cache.SCHEMA, "project_id": project_id,
            "cache_key": cache_key, "worktree_id": worktree,
            "toolchain_image_id": toolchain, "cargo_profile": cargo_profile,
        })
        name_id = hashlib.sha256(f"{project_id}:{unit}".encode()).hexdigest()[:24]
        build_volume = f"fullmag-backend-v2-{name_id}-build"
    else:
        raise CacheRetirementError("Shared package consumer has an unknown private storage profile")
    if expected_unit != unit:
        raise CacheRetirementError("Unknown shared package consumer unit identity")
    if (key_document["key"] != cache_key
            or environment.get("FULLMAG_BACKEND_CACHE_BUILD_VOLUME") != build_volume
            or environment.get("FULLMAG_BACKEND_CACHE_PACKAGE_VOLUME") != volume
            or environment.get("FULLMAG_SHARED_BACKEND_VOLUME") != volume):
        raise CacheRetirementError("Shared package consumer cache key or volume names are not derived from its source identity")
    if maintenance is not None:
        if compose_project != labels.get("com.docker.compose.project") or len(mounts) != 1:
            raise CacheRetirementError("Shared maintenance consumer mounts are ambiguous")
        target = mounts[0].get("Destination")
        if (target != cache.PACKAGE_TARGET
                or _safe_subpath(cache, document, mounts[0], target, volume, shared_doc["mountpoint"])
                != cache.shared_group(unit)):
            raise CacheRetirementError("Shared maintenance consumer uses an unexpected group subpath")
        return
    if labels.get("com.docker.compose.service") != cache.BACKEND_SERVICE or len(mounts) != 2:
        raise CacheRetirementError("Shared package root consumer is not an exact backend runtime")
    by_target = {mount.get("Destination"): mount for mount in mounts}
    if set(by_target) != {cache.PACKAGE_TARGET, cache.SHARED_BACKEND_TARGET}:
        raise CacheRetirementError("Shared package runtime mount targets are incomplete or ambiguous")
    if (_safe_subpath(cache, document, by_target[cache.PACKAGE_TARGET], cache.PACKAGE_TARGET,
                      volume, shared_doc["mountpoint"]) != cache.shared_group(unit)
            or _safe_subpath(cache, document, by_target[cache.SHARED_BACKEND_TARGET],
                             cache.SHARED_BACKEND_TARGET, volume, shared_doc["mountpoint"]) != ""):
        raise CacheRetirementError("Shared package runtime root/private aliases do not match the registered group")


def _container_label(document: Mapping[str, Any]) -> str:
    name = document.get("Name")
    if isinstance(name, str) and name.strip():
        return name.strip().lstrip("/")
    return str(document.get("Id", "<unknown>"))


def _classify_unc_bind_source(source: str, container_label: str) -> str:
    """Resolve explicit user WSL2 UNC binds to POSIX paths while failing closed on ambiguous UNC shares."""
    match = _WSL_UNC_BIND.fullmatch(source)
    if match is None:
        raise CacheRetirementError(
            f"Container {container_label} UNC bind-source inventory is ambiguous: {source!r}"
        )
    distro, rest = match.group(1), match.group(2)
    if distro.casefold() in _DOCKER_DESKTOP_WSL_DISTROS:
        raise CacheRetirementError(
            f"Container {container_label} UNC bind-source inventory is ambiguous: {source!r}"
        )
    trimmed = rest.rstrip("\\/")
    if not trimmed:
        raise CacheRetirementError(
            f"Container {container_label} UNC bind-source inventory is ambiguous: {source!r}"
        )
    parts = re.split(r"[\\/]", trimmed)
    if any(not part or part in (".", "..") or any(ord(ch) < 32 for ch in part) for part in parts):
        raise CacheRetirementError(
            f"Container {container_label} UNC bind-source inventory is ambiguous: {source!r}"
        )
    return "/" + "/".join(parts)


def _check_consumers(documents: list[dict[str, Any]], identity: Mapping[str, str],
                     volumes: list[dict[str, Any]], shared_doc: Mapping[str, Any] | None,
                     retiring_units: set[str], allowed_helpers: set[str],
                     protected_control_volume: str | None = None,
                     protected_control_mountpoint: str | None = None) -> None:
    _check_group_empty(documents, identity, allowed_helpers)
    mounts = {item["name"]: item for item in volumes}
    for document in documents:
        helper = document["Id"] in allowed_helpers
        label = _container_label(document)
        for mount in document["Mounts"]:
            if mount.get("Type") == "volume":
                name = mount.get("Name")
                if protected_control_volume is not None and name == protected_control_volume and not helper:
                    raise CacheRetirementError(
                        f"Container {label} ({document['Id']}) still mounts the protected group control volume"
                    )
                if name in mounts:
                    raise CacheRetirementError(f"Container {label} ({document['Id']}) still mounts private cache volume {name}")
            elif mount.get("Type") == "bind":
                import docker_backend_volume_cache as cache
                source = mount.get("Source")
                # Docker Desktop reports unrelated native Windows binds with
                # drive letters (including mixed separators) and user WSL2
                # distro UNC binds (\\wsl.localhost\<distro>\...). Unknown UNC
                # shares and Docker Desktop internal distros remain ambiguous.
                if isinstance(source, str) and source.startswith(("\\\\", "//")):
                    source = _classify_unc_bind_source(source, label)
                try:
                    source = cache._linux_bind_source(source)
                except cache.BackendVolumeCacheError as error:
                    raise CacheRetirementError(
                        f"Container {label} bind-source inventory is ambiguous: {source!r}"
                    ) from error
                if source is None:
                    continue
                for item in volumes:
                    root = item["mountpoint"].rstrip("/")
                    if source == root or source.startswith(root + "/") or root.startswith(source.rstrip("/") + "/"):
                        raise CacheRetirementError(f"Container {label} ({document['Id']}) bind-aliases private cache volume {item['name']}")
                if shared_doc is not None:
                    root = shared_doc["mountpoint"].rstrip("/")
                    if source == root or source.startswith(root + "/") or root.startswith(source.rstrip("/") + "/"):
                        raise CacheRetirementError(f"Container {label} ({document['Id']}) bind-aliases the shared package volume")
                if protected_control_mountpoint is not None:
                    root = protected_control_mountpoint.rstrip("/")
                    if source == root or source.startswith(root + "/") or root.startswith(source.rstrip("/") + "/"):
                        raise CacheRetirementError(f"Container {label} ({document['Id']}) bind-aliases the protected group control volume")
        if shared_doc is not None and any(
            mount.get("Type") == "volume" and mount.get("Name") == shared_doc["name"]
            for mount in document["Mounts"]
        ):
            if helper:
                import docker_backend_volume_cache as cache
                aliases = [mount for mount in document["Mounts"]
                           if mount.get("Type") == "volume" and mount.get("Name") == shared_doc["name"]]
                if len(aliases) != 1 or aliases[0].get("Destination") != cache.SHARED_BACKEND_TARGET:
                    raise CacheRetirementError("Retirement helper shared package mount is ambiguous")
                if _safe_subpath(cache, document, aliases[0], cache.SHARED_BACKEND_TARGET,
                                 shared_doc["name"], shared_doc["mountpoint"]) != "":
                    raise CacheRetirementError("Retirement helper must use the shared package root")
            else:
                _registered_other_shared_consumer(document, identity, shared_doc, retiring_units)


def _plan(identity: Mapping[str, str], task_id: str, owner: str, volumes: list[dict[str, Any]],
          unit_keys: list[str], shared_doc: Mapping[str, Any] | None,
          private_group_cache: Mapping[str, Any] | None = None) -> dict[str, Any]:
    result = {
        "schema": PLAN_SCHEMA, "task_id": task_id, "owner": owner,
        **dict(identity), "volumes": volumes,
        "shared_package_volume": dict(shared_doc) if shared_doc is not None else None,
        "namespaces_pending": sorted(set(unit_keys)),
    }
    if private_group_cache is not None:
        result["private_group_cache"] = dict(private_group_cache)
    return result


def _recheck_inventory(control: Any, layout: Mapping[str, Any], identity: Mapping[str, str],
                       plan: Mapping[str, Any], prior_plan: Mapping[str, Any] | None,
                       docker: Callable[..., Any] | None) -> None:
    backend, live_units = _backend_volumes(
        control, layout, identity, docker, allow_orphan_packages=prior_plan is not None
    )
    frontend = _frontend_volumes(control, identity, docker)
    live = sorted([*backend, *frontend], key=lambda item: (item["kind"], item["name"]))
    live_shared = _shared_package(control, identity, docker)
    live_group = _private_group_registry(control, layout, identity, docker)
    planned = plan["volumes"]
    if live_shared != plan["shared_package_volume"]:
        raise CacheRetirementError("Docker shared/private volume inventory changed while acquiring the retirement lease")
    if live_group != plan.get("private_group_cache"):
        raise CacheRetirementError("Private group cache registry/owner changed while acquiring the retirement lease")
    if prior_plan is None:
        if live != planned:
            raise CacheRetirementError("Docker private volume inventory changed while acquiring the retirement lease")
        return

    expected = {item["name"]: item for item in planned}
    if any(expected.get(item["name"]) != item for item in live):
        raise CacheRetirementError("A new or changed private volume appeared after the durable retirement plan")
    if not set(live_units).issubset(set(plan["namespaces_pending"])):
        raise CacheRetirementError("A new backend group namespace appeared after the durable retirement plan")
    # A planned target omitted by `volume ls` is acceptable only when it is
    # genuinely absent, not when its ownership labels changed and hid it.
    for item in planned:
        observed = _inspect_volume(item["name"], docker)
        if observed is not None and (dict(observed["Labels"]) != dict(item["labels"])
                                     or observed.get("Mountpoint") != item["mountpoint"]):
            raise CacheRetirementError(f"Planned volume changed during lease admission: {item['name']}")


def _validate_prior_plan(plan: Any, control: Any, layout: Mapping[str, Any],
                         identity: Mapping[str, str], task_id: str, owner: str,
                         docker: Callable[..., Any] | None = None) -> dict[str, Any]:
    if not isinstance(plan, Mapping):
        raise CacheRetirementError("Existing retirement plan is malformed")
    expected = {"schema": PLAN_SCHEMA, "task_id": task_id, "owner": owner, **dict(identity)}
    if any(plan.get(key) != value for key, value in expected.items()):
        raise CacheRetirementError("Existing retirement plan belongs to a different task or worktree")
    records = plan.get("volumes")
    if not isinstance(records, list) or len(records) > 64:
        raise CacheRetirementError("Existing retirement plan volume inventory is malformed")
    names: set[str] = set()
    unit_keys: set[str] = set()
    import docker_backend_volume_cache as cache
    from docker_frontend_cache import (
        PROFILE, SCHEMA, VOLUME_KEY_LABEL, VOLUME_PROFILE_LABEL,
        VOLUME_PROJECT_LABEL, VOLUME_SCHEMA_LABEL, _v2_volume_name,
    )
    labels_from_control = {
        key: value for key, value in _mapping(getattr(control, "labels", None), "BuildControl labels").items()
        if isinstance(key, str) and key.startswith("org.fullmag.")
    }
    for item in records:
        if not isinstance(item, Mapping):
            raise CacheRetirementError("Existing retirement plan volume record is malformed")
        name = item.get("name")
        kind = item.get("kind")
        labels = item.get("labels")
        mountpoint = item.get("mountpoint")
        if (not isinstance(name, str) or _VOLUME_NAME.fullmatch(name) is None or name in names
                or not isinstance(labels, Mapping) or not isinstance(mountpoint, str)):
            raise CacheRetirementError("Existing retirement plan volume identity is ambiguous")
        names.add(name)
        if name == getattr(control, "volume", None):
            raise CacheRetirementError("Existing retirement plan must never target the common control volume")
        try:
            validate_local_named_volume({"Name": name, "Driver": "local", "Options": {},
                                         "Scope": "local", "Mountpoint": mountpoint}, name)
        except DockerNamedVolumeSafetyError as error:
            raise CacheRetirementError(f"Existing retirement plan has unsafe volume backing: {name}") from error
        if kind in {"backend-build", "backend-package"}:
            role = cache.BUILD_VOLUME_ROLE if kind == "backend-build" else cache.PACKAGE_VOLUME_ROLE
            profile = _expected_backend_profile(control, layout, identity, labels, role)
            if (name != profile["volume_names"][role]
                    or dict(labels) != cache.volume_labels(profile, role)
                    or item.get("unit_key") != profile["unit_key"]):
                raise CacheRetirementError("Existing retirement plan has a non-derived backend volume")
            if kind == "backend-build":
                unit_keys.add(profile["unit_key"])
        elif kind == "frontend-v2":
            key = labels.get(VOLUME_KEY_LABEL)
            expected_labels = {VOLUME_SCHEMA_LABEL: SCHEMA, VOLUME_PROFILE_LABEL: PROFILE,
                               VOLUME_PROJECT_LABEL: identity["compose_project"], VOLUME_KEY_LABEL: key}
            if (not isinstance(key, str) or _SHA.fullmatch(key) is None
                    or dict(labels) != expected_labels or name != _v2_volume_name(identity["compose_project"], key)
                    or "unit_key" in item):
                raise CacheRetirementError("Existing retirement plan has a non-derived frontend v2 volume")
        elif kind == "frontend-v1":
            match = _V1_FRONTEND.fullmatch(name)
            key = labels.get("org.fullmag.build.cache-key")
            expected_labels = {**labels_from_control, "org.fullmag.build.role": "frontend",
                               "org.fullmag.build.cache-key": key}
            if (match is None or not isinstance(key, str) or _SHA.fullmatch(key) is None
                    or match.group(1) != key[:24] or dict(labels) != expected_labels or "unit_key" in item):
                raise CacheRetirementError("Existing retirement plan has a non-derived frontend v1 volume")
        else:
            raise CacheRetirementError("Existing retirement plan names an unknown volume class")

    pending = plan.get("namespaces_pending")
    if (not isinstance(pending, list)
            or any(not isinstance(key, str) or _SHA.fullmatch(key) is None for key in pending)
            or pending != sorted(set(pending))):
        raise CacheRetirementError("Existing retirement namespace list is malformed")
    group_record = plan.get("private_group_cache")
    group_unit = None
    if group_record is not None:
        if not isinstance(group_record, Mapping) or set(group_record) != {
                "registry_sha256", "owner_sha256", "profile_sha256", "unit_key",
                "volume_name", "mountpoint", "build_subpath", "owner_id"}:
            raise CacheRetirementError("Existing private group cache plan is malformed")
        live_group = _private_group_registry(control, layout, identity, docker)
        if live_group is None or dict(live_group) != dict(group_record):
            raise CacheRetirementError("Existing private group cache plan differs from its current registry")
        group_unit = live_group["unit_key"]
        if (live_group["volume_name"] != control.volume
                or live_group["owner_id"] != group_unit
                or group_unit in names):
            raise CacheRetirementError("Existing private group cache plan has an unsafe volume or unit identity")
    shared_doc = plan.get("shared_package_volume")
    if shared_doc is not None:
        import docker_shared_build_storage as shared
        if not isinstance(shared_doc, Mapping) or not isinstance(shared_doc.get("labels"), Mapping):
            raise CacheRetirementError("Existing retirement shared package volume record is malformed")
        if (shared_doc.get("name") != shared.shared_volume_names(_cache_project_id(identity))[shared.PACKAGE_ROLE]
                or dict(shared_doc["labels"]) != shared.shared_volume_labels(_cache_project_id(identity), shared.PACKAGE_ROLE)
                or pending != sorted(set(unit_keys) | ({group_unit} if group_unit else set()))):
            raise CacheRetirementError("Existing retirement shared namespace plan is inconsistent")
        try:
            validate_local_named_volume({"Name": shared_doc["name"], "Driver": "local", "Options": {},
                                         "Scope": "local", "Mountpoint": shared_doc["mountpoint"]}, shared_doc["name"])
        except (KeyError, DockerNamedVolumeSafetyError) as error:
            raise CacheRetirementError("Existing retirement shared package volume is unsafe") from error
    elif pending or group_record is not None:
        raise CacheRetirementError("Existing retirement plan has namespaces without a shared package volume")
    return dict(plan)


def _helper_ids(operation: Mapping[str, Any]) -> set[str]:
    values = {operation.get("helper_container_id")}
    extra = operation.get("retirement_helper_ids", ())
    if isinstance(extra, (list, tuple, set)):
        values.update(extra)
    elif extra:
        raise CacheRetirementError("Retirement helper ID inventory is malformed")
    result = {value for value in values if value is not None}
    if any(not isinstance(value, str) or _CONTAINER_ID.fullmatch(value) is None for value in result):
        raise CacheRetirementError("Retirement helper ID is malformed")
    return result


def _empty_group_intents_guard(control):
    # The guest makes this directory before taking .gc.lock. Even a hidden
    # temporary file means we can no longer prove that no intent was started.
    path = shlex.quote(control.path("cache-retirement/group-intents"))
    parent = shlex.quote(control.path("cache-retirement"))
    return "; ".join([
        f'test -d {path}; test ! -L {path}; test "$(readlink -f {path})" = {path}',
        f'test "$(stat -c %d:%u:%g {path})" = "$(stat -c %d {parent}):$(id -u):$(id -g)"',
        f'before=$(stat -c %d:%i {path})',
        f'entry=$(find {path} -mindepth 1 -maxdepth 1 -printf x -quit)',
        f'test -z "$entry"; test "$(stat -c %d:%i {path})" = "$before"',
    ])


def _recheck_empty_group_intents(control, operation, docker):
    # A client may have exited after terminal publication. Verify the archive
    # again under the new lease before any package helper can adopt an intent.
    helper_id = control._assert_live_operation_helper(operation)
    _run(("exec", "--user", "65532:65532", helper_id, "/bin/bash", "-euo", "pipefail",
          "-c", control._namespace_guard(_empty_group_intents_guard(control))), docker)
    control._assert_live_operation_helper(operation)


_PREPLAN_OUTPUTS = (PLAN_PATH, CLOSING_PATH, PRIVATE_GROUP_RESULT_PATH,
                    "cache-retirement/control-before.json", "cache-retirement/image-result.json")


def _publish_interrupted_terminal(control, helper_id, attempt, terminal_path, terminal, pins, docker):
    checks = []
    for relative, raw in pins.items():
        path = shlex.quote(control.path(relative))
        digest = hashlib.sha256(raw).hexdigest()
        checks.append(f'test -f {path}; test "$(readlink -f {path})" = {path}; '
                      f'test "$(stat -c %h {path})" = 1; '
                      f'test "$(sha256sum {path} | cut -d " " -f1)" = {digest}')
    absent = [terminal_path, NAMESPACE_RESULT_PATH, RESULT_PATH]
    if "preplan_recovery" in terminal:
        absent.extend(_PREPLAN_OUTPUTS)
    if "group_store_busy_recovery" in terminal:
        checks.append(_empty_group_intents_guard(control))
    else:
        absent.append("cache-retirement/group-intents")
    for relative in absent:
        path = shlex.quote(control.path(relative))
        checks.append(f'test ! -e {path}; test ! -L {path}')
    lock = shlex.quote(control.path("operation.lock"))
    target = shlex.quote(control.path(terminal_path))
    parent = shlex.quote(posixpath.dirname(control.path(terminal_path)))
    body = shlex.quote(_canonical(terminal).decode("utf-8"))
    script = "; ".join([
        "umask 027", *checks,
        f'test "$(readlink -f {lock})" = {lock}',
        f'exec 8<{lock}', 'if flock -n 8; then exit 72; fi',
        f'test "$(cat {shlex.quote(control.path("active"))})" = {attempt}',
        f'tmp=$(mktemp {parent}/.retirement-terminal.XXXXXXXX)',
        'trap \'rm -f -- "$tmp"\' EXIT',
        f'printf "%s\\n" {body} > "$tmp"', 'sync "$tmp"',
        f'mv -nT -- "$tmp" {target}', f'sync {parent}',
    ])
    _run(("exec", "--user", "65532:65532", helper_id,
          "/bin/bash", "-euo", "pipefail", "-c", control._namespace_guard(script)), docker)


def _legacy_group_preflight_helper(receipt: Mapping[str, Any]) -> str | None:
    """Recognize only the old bind-mounted guest's *first* hash read.

    The legacy script used the same hashes() after retire(). Neither a generic
    PermissionError nor a successful private cleanup proves which call failed.
    The original lease also checks for absence of group-intents at publication.
    """
    error = receipt.get("error")
    if receipt["state"] != "outcome-unknown-resources-retained" or not isinstance(error, str):
        return None
    match = re.fullmatch(
        r"Group retirement did not confirm completion; preserve plan and retry after inspecting helper "
        r"(fullmag-group-retirement-[a-f0-9]{32}): Traceback \(most recent call last\):\n"
        r'  File "<string>", line 5, in <module>\n'
        r'  File "<string>", line 4, in hashes\n'
        r'  File "<string>", line 4, in <dictcomp>\n'
        r'  File "/usr/local/lib/python3\.10/pathlib\.py", line [0-9]+, in read_bytes\n'
        r"    with self\.open\(mode='rb'\) as f:\n"
        r'  File "/usr/local/lib/python3\.10/pathlib\.py", line [0-9]+, in open\n'
        r"    return self\._accessor\.open\(self, mode, buffering, encoding, errors,\n"
        r"PermissionError: \[Errno 13\] Permission denied: '/opt/fullmag/retirement-helpers/"
        r"backend_(?:shared_store|group_retirement)\.py'\n", error,
    )
    return match[1] if match else None


def _group_store_busy_helper(receipt: Mapping[str, Any]) -> str | None:
    """Accept only the installed guest's failed shared lock before the unit loop."""
    error = receipt.get("error")
    if receipt["state"] != "outcome-unknown-resources-retained" or not isinstance(error, str):
        return None
    trace = textwrap.dedent("""\
        Traceback (most recent call last):
          File "/opt/fullmag/backend_shared_store.py", line 84, in locked
            fcntl.flock(descriptor, (fcntl.LOCK_EX if exclusive else fcntl.LOCK_SH) | fcntl.LOCK_NB)
        BlockingIOError: [Errno 11] Resource temporarily unavailable

        During handling of the above exception, another exception occurred:

        Traceback (most recent call last):
          File "<string>", line 14, in <module>
          File "/opt/fullmag/backend_group_retirement.py", line 36, in retire
            with locked(root / '.gc.lock', exclusive=False, timeout=0):
          File "/usr/local/lib/python3.10/contextlib.py", line 135, in __enter__
            return next(self.gen)
          File "/opt/fullmag/backend_shared_store.py", line 88, in locked
            raise StoreBusy("shared cache is busy; lock wait expired")
        backend_shared_store.StoreBusy: shared cache is busy; lock wait expired
        """)
    match = re.fullmatch(
        r"Group retirement did not confirm completion; preserve plan and retry after inspecting helper "
        r"(fullmag-group-retirement-[a-f0-9]{32}): " + re.escape(trace), error,
    )
    return match[1] if match else None


def _reconcile_private_cleanup(control, identity, plan, closing, inputs, resume, docker):
    """Return prior private receipt bytes, if any, and the proven failure stage."""
    if re.fullmatch(r"[0-9a-f]{32}@[0-9a-f]{64}", resume) is None:
        raise CacheRetirementError("Retirement resume pin must be an exact attempt@receipt_sha256")
    attempt, receipt_sha = resume.split("@")
    root = f"cache-retirement/attempts/{attempt}"
    receipt_path, terminal_path = f"{root}/receipt.json", f"{root}/terminal.json"
    receipt_raw = control.read_bytes(receipt_path)
    if hashlib.sha256(receipt_raw).hexdigest() != receipt_sha:
        raise CacheRetirementError("Retirement attempt receipt differs from its operator pin")
    receipt = _mapping(json.loads(receipt_raw), "Retirement attempt receipt")
    expected = {
        "schema": "fullmag.docker-build-operation.v1", "phase": "cache-retirement",
        "attempt": attempt, "compose_project": control.project, "control_volume": control.volume,
        "helper_container": f"fullmag-control-{attempt}", "inputs": inputs,
    }
    if control.namespace:
        expected.update(control_namespace=control.namespace,
                        namespace_registry_sha256=control.namespace_registry_sha256)
    if closing is None and "group_close" not in plan and receipt.get("inputs") != inputs:
        # Legacy admission failed before the retirement body could execute.
        # Reconstruct that exact v1 inventory only for the old failure terminal.
        # A new lease below must still bind the engine and control observations.
        legacy = _plan(identity, inputs["task_id"], inputs["owner"], plan["volumes"],
                       plan["namespaces_pending"], plan["shared_package_volume"], plan["private_group_cache"])
        expected["inputs"] = {**inputs, "plan_sha256": hashlib.sha256(_canonical(legacy)).hexdigest()}
    if (any(receipt.get(key) != value for key, value in expected.items())
            or {"preplan_recovery", "private_cleanup_recovery", "group_preflight_recovery",
                "group_store_busy_recovery"} & receipt.keys()
            or receipt.get("state") not in {"starting", "outcome-unknown-resources-retained"}):
        raise CacheRetirementError("Retirement attempt is not the interrupted operation for this plan")

    group = plan["private_group_cache"]
    pins = {receipt_path: receipt_raw}
    if closing is None:
        # BuildControl pins the helper before yielding to the retirement body.
        metadata = {"state", "error", "started_at", "finished_at", "log_byte_limit", "attempt_limit",
                    "build_data_qualification", "minimum_free_bytes", "filesystem_before"}
        if (set(receipt) != set(expected) | metadata
                or receipt["error"] != "Active operation control helper no longer matches its pinned identity; resources retained"
                or receipt["state"] != "outcome-unknown-resources-retained"
                or any(control.read_bytes(path, optional=True) is not None for path in (*_PREPLAN_OUTPUTS, "cache-retirement/group-intents"))):
            raise CacheRetirementError("Retirement is not an unstarted helper identity failure")
        log = f"{root}/build.log"
        if control.read_bytes(log, optional=True) != b"":
            raise CacheRetirementError("Unstarted retirement requires an empty build log")
        pins[log] = b""
        private_raw = failed_helper = None
        recovery_key = "preplan_recovery"
        recovery_fields = {"schema": "fullmag.retirement-helper-admission-failure.v1"}
    else:
        private_raw = control.read_bytes(PRIVATE_GROUP_RESULT_PATH)
        private = _mapping(json.loads(private_raw), "Interrupted private cache receipt")
        private_expected = {
            "schema": PRIVATE_GROUP_CLEANUP_SCHEMA, "plan_sha256": inputs["plan_sha256"],
            **{key: group[key] for key in ("unit_key", "registry_sha256", "owner_sha256")},
        }
        if "attempt" in private or receipt["state"] == "starting":
            private_expected["attempt"] = attempt
        busy_helper = _group_store_busy_helper(receipt)
        failed_helper = busy_helper or _legacy_group_preflight_helper(receipt)
        if failed_helper is not None:
            if (not plan["shared_package_volume"] or group["unit_key"] not in plan["namespaces_pending"]
                    or not _valid_private_group_cleanup_receipt(private, group, inputs["plan_sha256"])):
                raise CacheRetirementError("Group preflight recovery requires a completed private cleanup for this plan")
            recovery_key = "group_store_busy_recovery" if busy_helper else "group_preflight_recovery"
            recovery_fields = {
                "schema": ("fullmag.interrupted-group-retirement-store-busy.v1" if busy_helper
                           else "fullmag.interrupted-group-retirement-preflight.v1"),
                "failed_group_helper": failed_helper,
                "completed_private_receipt_sha256": hashlib.sha256(private_raw).hexdigest(),
            }
        else:
            if str(receipt.get("error", "")).startswith("Group retirement "):
                raise CacheRetirementError("Unconfirmed package retirement cannot resume as a private cleanup")
            if (set(private) != {*private_expected, "state"}
                    or any(private.get(key) != value for key, value in private_expected.items())
                    or private.get("state") not in {"started", "outcome-unknown"}):
                raise CacheRetirementError("Interrupted private cache receipt does not bind the exact attempt and plan")
            recovery_key = "private_cleanup_recovery"
            recovery_fields = {
                "schema": "fullmag.interrupted-private-cache-retirement.v1",
                "interrupted_private_receipt_sha256": hashlib.sha256(private_raw).hexdigest(),
                "interrupted_private_receipt": dict(private),
            }
        pins[PRIVATE_GROUP_RESULT_PATH] = private_raw
        for relative, document in ((PLAN_PATH, plan), (CLOSING_PATH, closing)):
            raw = control.read_bytes(relative)
            if json.loads(raw) != document:
                raise CacheRetirementError("Retirement plan or closing marker changed during reconciliation")
            pins[relative] = raw
    if (control.read(NAMESPACE_RESULT_PATH, optional=True) is not None
            or control.read(RESULT_PATH, optional=True) is not None):
        raise CacheRetirementError("Interrupted retirement has already reached a later phase")

    for relative, key in ((GROUP_STORAGE_REGISTRY_PATH, "registry_sha256"),
                          (GROUP_STORAGE_OWNER_PATH, "owner_sha256")):
        raw = control.read_bytes(relative)
        if hashlib.sha256(_canonical(json.loads(raw))).hexdigest() != group[key]:
            raise CacheRetirementError("Private group profile or owner changed during reconciliation")
        pins[relative] = raw

    active = control.read_bytes("active", optional=True)
    terminal_raw = control.read_bytes(terminal_path, optional=True)
    if active not in (None, (attempt + "\n").encode()):
        raise CacheRetirementError("Active retirement lease belongs to a different attempt")
    if active is None and terminal_raw is None:
        raise CacheRetirementError("Interrupted attempt has neither its original lease nor a recovery terminal")
    if terminal_raw is None:
        helper_id = control._inspect_operation_helper({"receipt": dict(receipt)})
        if _run(("logs", helper_id), docker).splitlines() != ["READY", "LOGGED"]:
            raise CacheRetirementError("Original lease has not finished logging; recovery refused")
    else:
        saved = _mapping(json.loads(terminal_raw), "Retirement recovery terminal")
        recovery = _mapping(saved.get(recovery_key), "Retirement recovery proof")
        helper_id = recovery.get("helper_container_id")
    if not isinstance(helper_id, str) or _CONTAINER_ID.fullmatch(helper_id) is None:
        raise CacheRetirementError("Original retirement helper ID is malformed")

    terminal = {
        **receipt, "state": "failed-confirmed",
        recovery_key: {
            **recovery_fields, "helper_container_id": helper_id, "original_receipt_sha256": receipt_sha,
        },
    }
    if terminal_raw is not None and json.loads(terminal_raw) != terminal:
        raise CacheRetirementError("Existing retirement terminal does not match the interrupted attempt")

    documents = _container_inventory(docker)
    if failed_helper is not None:
        for doc in documents:
            name = doc.get("Name")
            if not isinstance(name, str) or not name.startswith("/") or name == "/" + failed_helper:
                raise CacheRetirementError("Failed preflight helper is not proven absent")
    matching = [doc for doc in documents if doc["Id"] == helper_id]
    if matching:
        control._inspect_operation_helper({"receipt": dict(receipt)}, expected_id=helper_id)
    elif terminal_raw is None:
        raise CacheRetirementError("Original retirement lease disappeared before terminal publication")
    _check_consumers(documents, identity, plan["volumes"], plan["shared_package_volume"],
                     set(plan["namespaces_pending"]), {helper_id} if matching else set(),
                     group["volume_name"], group["mountpoint"])
    if terminal_raw is None:
        pins["active"] = active
        _publish_interrupted_terminal(control, helper_id, attempt, terminal_path, terminal, pins, docker)
        if control.read(terminal_path) != terminal:
            raise CacheRetirementError("Reconciled terminal did not persist; retaining the retirement lease")

    deadline = time.monotonic() + 30
    while time.monotonic() < deadline:
        active = control.read_bytes("active", optional=True)
        if active is None and all(doc["Id"] != helper_id for doc in _container_inventory(docker)):
            return private_raw, recovery_key
        if active not in (None, (attempt + "\n").encode()):
            raise CacheRetirementError("A different lease appeared after retirement reconciliation")
        time.sleep(0.25)
    raise CacheRetirementError("Original retirement helper has not released the reconciled lease")


def _bind_plan(plan, control, *, preflight=True):
    binding = current_engine()
    if binding is not None:
        binding.recheck()
        if plan.get("namespaces_pending"):
            from docker_worktree_finish import retirement_helper_binding, preflight_retirement_helper
            helper = retirement_helper_binding(control, Path(plan["source_root"]))
            if preflight:
                preflight_retirement_helper(control, helper)
            plan["retirement_helper"] = helper
        plan["engine_binding"] = binding.to_record()
        plan["namespace_binding"] = {
            "namespace": control.namespace,
            "registry_sha256": control.namespace_registry_sha256,
        }


def _require_plan_binding(plan, control):
    if "engine_binding" not in plan and "namespace_binding" not in plan:
        return  # Historical plans remain subject to exact v1 inventory and identity checks.
    expected = {key: plan[key] for key in ("namespaces_pending", "source_root") if key in plan}
    _bind_plan(expected, control, preflight=False)
    if "engine_binding" not in expected:
        raise CacheRetirementError("Retirement requires the original engine binding")
    if not expected or any(plan.get(key) != value for key, value in expected.items()):
        raise CacheRetirementError("Retirement engine, store or namespace changed; plan retained")


def _require_frontend_idle(control):
    # Even corrupt, truncated or unparseable records are a fence. Only the
    # originating frontend writer can confirm termination and release it.
    if control.read_bytes(FRONTEND_ACTIVE, optional=True) is not None:
        raise CacheRetirementError("Active or unconfirmed frontend verification blocks group retirement")


@managed_engine
def retire(control: Any, layout: Mapping[str, Any], task_id: str, owner: str, *,
           retire_namespaces: Callable[[list[str], dict[str, Any]], Mapping[str, Any]] | None = None,
           docker: Callable[..., Any] | None = None, resume: str | None = None,
           close_stopped: bool = False, retire_images: Callable[..., Any] | None = None,
           preserve_control: Callable[..., Any] | None = None) -> dict[str, Any]:
    """Remove exact private cache volumes for one already-registered worktree.

    Shared `groups/<unit_key>` paths are delegated to a required guest callback
    whenever the project-shared package volume exists. The shared volume itself
    is never removed.
    """
    if not isinstance(task_id, str) or not task_id.strip() or not isinstance(owner, str) or not owner.strip():
        raise CacheRetirementError("Retirement requires exact nonempty task_id and owner")
    from docker_group_close import check_detach_intents, cleanup_receipt, execute_close, plan_close, verify_detached
    import docker_group_preservation as preservation
    if docker is None:
        # Production always verifies the group. Test adapters may provide
        # their own sensor for an engine that has no real control helper.
        preserve_control = preservation.capture
    identity = _identity(control, layout)
    _require_frontend_idle(control)
    initial = _container_inventory(docker) if resume is None else []
    if not close_stopped:
        _check_group_empty(initial, identity)

    previous_plan = control.read(PLAN_PATH, optional=True)
    if previous_plan is not None:
        _require_plan_binding(previous_plan, control)
        previous_plan = _validate_prior_plan(previous_plan, control, layout, identity, task_id, owner, docker)
    backend, observed_units = _backend_volumes(
        control, layout, identity, docker, allow_orphan_packages=previous_plan is not None
    )
    frontend = _frontend_volumes(control, identity, docker)
    shared_doc = _shared_package(control, identity, docker)
    private_group = _private_group_registry(control, layout, identity, docker)
    control_mount = private_group["mountpoint"] if private_group else None
    if preserve_control is not None and control_mount is None:
        # Even a toolchain-only volume can be referenced by a foreign bind.
        volume = _inspect_volume(control.volume, docker)
        if volume is None and docker is None:
            raise CacheRetirementError("Missing original control volume")
        if volume is not None:
            control_mount = volume["Mountpoint"]
    if private_group is not None and shared_doc is None:
        raise CacheRetirementError("Private group cache registry requires the project-shared package volume")
    if shared_doc is not None and retire_namespaces is None:
        raise CacheRetirementError("Shared package volume exists; retire_namespaces callback is required before any deletion")
    volumes = sorted([*backend, *frontend], key=lambda item: (item["kind"], item["name"]))
    unit_keys = sorted(set(observed_units) | ({private_group["unit_key"]} if private_group else set())) \
        if shared_doc is not None else []
    def check_empty_registry():
        binding = current_engine()
        if binding is not None and shared_doc is not None and not unit_keys:
            from docker_completed_cache_reconcile import require_namespace_absence
            require_namespace_absence(binding, identity, layout, {shared_doc["name"]})

    if previous_plan is None or not previous_plan["namespaces_pending"]:
        check_empty_registry()
    current_plan = _plan(identity, task_id, owner, volumes, unit_keys, shared_doc, private_group)
    if previous_plan is None:
        if close_stopped:
            targets = [row for row in initial if _group_match(row, identity)]
            current_plan["group_close"] = plan_close(identity, targets, control=control)
        if preserve_control is not None:
            current_plan["control_observation_schema"] = preservation.SCHEMA
        _bind_plan(current_plan, control)
    if previous_plan is not None:
        planned = {item["name"]: item for item in previous_plan["volumes"]}
        for item in volumes:
            if planned.get(item["name"]) != item:
                raise CacheRetirementError("New or changed private volume appeared after the durable retirement plan")
        if previous_plan["shared_package_volume"] != current_plan["shared_package_volume"]:
            raise CacheRetirementError("Shared package volume changed since the durable retirement plan")
        if previous_plan.get("private_group_cache") != current_plan.get("private_group_cache"):
            raise CacheRetirementError("Private group cache registry/owner changed since the durable retirement plan")
        for item in previous_plan["volumes"]:
            observed = _inspect_volume(item["name"], docker)
            if observed is not None and (dict(observed["Labels"]) != dict(item["labels"])
                                         or observed.get("Mountpoint") != item["mountpoint"]):
                raise CacheRetirementError(f"Planned volume changed; retaining: {item['name']}")
        if previous_plan["shared_package_volume"] is not None:
            observed = _inspect_volume(previous_plan["shared_package_volume"]["name"], docker)
            if observed is None or dict(observed["Labels"]) != dict(previous_plan["shared_package_volume"]["labels"]):
                raise CacheRetirementError("Shared package volume changed or disappeared; retaining all private caches")
        current_plan = previous_plan
        unit_keys = list(previous_plan["namespaces_pending"])
    plan_sha256 = hashlib.sha256(_canonical(current_plan)).hexdigest()
    previous_closing = control.read(CLOSING_PATH, optional=True)
    closing = {"schema": CLOSING_SCHEMA, "state": "closing", "plan_sha256": plan_sha256,
               "task_id": task_id, "owner": owner, **dict(identity)}
    if previous_plan is None and previous_closing is not None:
        raise CacheRetirementError("Closing marker exists without its durable retirement plan")
    if previous_closing is not None and previous_closing != closing:
        raise CacheRetirementError("Existing permanent closing marker differs from the retirement plan")

    previous_namespace = control.read(NAMESPACE_RESULT_PATH, optional=True)
    if previous_namespace is not None and (
        not isinstance(previous_namespace, Mapping)
        or previous_namespace.get("schema") != NAMESPACE_RESULT_SCHEMA
        or previous_namespace.get("state") != "succeeded"
        or previous_namespace.get("plan_sha256") != plan_sha256
        or previous_namespace.get("unit_keys") != unit_keys
    ):
        raise CacheRetirementError("Recorded namespace-retirement receipt differs from the durable plan")
    previous_result = control.read(RESULT_PATH, optional=True)
    close = current_plan.get("group_close")
    requires_pin = "control_observation_schema" in current_plan
    if requires_pin and (preserve_control is None
                         or current_plan["control_observation_schema"] != preservation.SCHEMA):
        raise CacheRetirementError("Retirement requires its original control observation protocol")

    def protect_control(operation, *, before=False):
        if not before:
            _check_consumers(_container_inventory(docker), identity, current_plan["volumes"],
                             current_plan["shared_package_volume"], set(unit_keys),
                             _helper_ids(operation) if operation is not None else set(), control.volume, control_mount)
            if _private_group_registry(control, layout, identity, docker) != private_group:
                raise CacheRetirementError("Private group registry or ownership changed during retirement")
        observed = preserve_control(control, operation, current_plan, measure=not before, docker=docker)
        if before and previous_plan is None:
            control.write(PLAN_PATH, current_plan)
        baseline = {"schema": preservation.SCHEMA, "plan_sha256": plan_sha256, "pin": observed["pin"]}
        saved = control.read(preservation.BEFORE, optional=True)
        if saved is None and before and (previous_closing is None or not requires_pin):
            control.write(preservation.BEFORE, baseline)
            saved = control.read(preservation.BEFORE)
        # A true legacy success has no original witness. Report the newly
        # observed state without rewriting history or claiming a comparison.
        if saved is None and not requires_pin and operation is None:
            observed["verification_scope"] = "legacy-replay-only"
        elif saved != baseline:
            raise CacheRetirementError("Missing or changed control or ledger preservation pin")
        if operation is None and requires_pin:
            prior = previous_result.get("control_preservation")
            if (not isinstance(prior, dict) or prior.get("pin") != observed["pin"]
                    or prior.get("state") != "control_preserved" or prior.get("schema") != preservation.SCHEMA):
                raise CacheRetirementError("Invalid control or ledger preservation receipt")
        return observed

    if previous_result is not None:
        if previous_plan is None or previous_closing != closing:
            raise CacheRetirementError("Successful retirement lacks the exact plan and closing fence")
        if close is not None:
            if (not isinstance(previous_result, Mapping)
                    or previous_result.get("container_cleanup") != cleanup_receipt(control.project, close)):
                raise CacheRetirementError("Recorded detachment receipt differs from the durable plan")
            verify_detached(close, plan_sha256, control)
        if (not isinstance(previous_result, Mapping)
                or previous_result.get("schema") != RESULT_SCHEMA
                or previous_result.get("state") != "succeeded"
                or previous_result.get("plan_sha256") != plan_sha256
                or previous_result.get("task_id") != task_id
                or previous_result.get("owner") != owner
                or any(previous_result.get(key) != value for key, value in identity.items())):
            raise CacheRetirementError("Recorded successful retirement receipt differs from the durable plan")
        if current_plan["shared_package_volume"] is not None and previous_namespace is None:
            raise CacheRetirementError("Successful result has no namespace-retirement receipt")
        private_cleanup = control.read(PRIVATE_GROUP_RESULT_PATH, optional=True)
        if current_plan.get("private_group_cache") is not None:
            if not _valid_private_group_cleanup_receipt(
                    private_cleanup, current_plan["private_group_cache"], plan_sha256):
                raise CacheRetirementError("Successful result has no exact private cache cleanup receipt")
        elif private_cleanup is not None:
            raise CacheRetirementError("Private cleanup receipt exists without a private group cache plan")
        planned_names = sorted(item["name"] for item in current_plan["volumes"])
        deleted_names = previous_result.get("deleted_volumes")
        absent_names = previous_result.get("already_absent_volumes")
        if (not isinstance(deleted_names, list) or not isinstance(absent_names, list)
                or any(not isinstance(name, str) for name in deleted_names + absent_names)
                or sorted(deleted_names + absent_names) != planned_names
                or set(deleted_names).intersection(absent_names)
                or previous_result.get("namespaces_pending") != unit_keys
                or previous_result.get("private_group_cache_retirement") != private_cleanup
                or previous_result.get("namespace_retirement") != (
                    previous_namespace.get("callback_receipt") if previous_namespace is not None else None
                )):
            raise CacheRetirementError("Recorded successful result does not cover the durable plan exactly")
        for item in current_plan["volumes"]:
            if _inspect_volume(item["name"], docker) is not None:
                raise CacheRetirementError("A private volume reappeared after successful retirement; retaining it")
        _check_group_empty(_container_inventory(docker), identity)
        if "image_cleanup" in previous_result:
            from docker_worktree_finish import _private_image_references
            images = control.read("cache-retirement/image-result.json")
            if (not isinstance(images, Mapping) or images != previous_result["image_cleanup"]
                    or images.get("plan_sha256") != plan_sha256
                    or set(images["removed_tags"]).intersection(_private_image_references(control.project))):
                raise CacheRetirementError("Image retirement receipt differs or a removed alias reappeared")
        result = dict(previous_result)
        if preserve_control is not None:
            result["control_preservation"] = protect_control(None)
        return result

    if close is not None and not close_stopped:
        raise CacheRetirementError("The fenced plan requires the registered group close path")
    operation_inputs = {"task_id": task_id, "owner": owner, **identity, "plan_sha256": plan_sha256}
    resumed_private_raw = None
    recovery_key = None
    if resume is not None:
        if ((previous_plan is not None and previous_closing is None)
                or private_group is None or previous_namespace is not None):
            raise CacheRetirementError("Resume requires a private group before package retirement and matching plan/closing records")
        _recheck_inventory(control, layout, identity, current_plan, previous_plan, docker)
        resumed_private_raw, recovery_key = _reconcile_private_cleanup(
            control, identity, current_plan, previous_closing, operation_inputs, resume, docker
        )
        _check_group_empty(_container_inventory(docker), identity)

    with control.operation(
        "cache-retirement",
        operation_inputs,
        minimum_free_bytes=MIN_FREE_CONTROL_BYTES,
    ) as operation:
        helper_ids = _helper_ids(operation)
        _require_frontend_idle(control)
        _require_plan_binding(current_plan, control)
        _recheck_inventory(control, layout, identity, current_plan, previous_plan, docker)
        # A concurrent caller may have committed between observation and
        # operation.lock. Never overwrite another plan or replay its mutations.
        if (control.read(PLAN_PATH, optional=True) != previous_plan
                or control.read(CLOSING_PATH, optional=True) != previous_closing
                or control.read(RESULT_PATH, optional=True) is not None
                or control.read(NAMESPACE_RESULT_PATH, optional=True) != previous_namespace):
            raise CacheRetirementError("Retirement records changed during lease admission")

        def check(*, fenced=True):
            documents = _container_inventory(docker)
            targets = []
            if close is not None:
                if fenced:
                    if control.read(PLAN_PATH) != current_plan or control.read(CLOSING_PATH) != closing:
                        raise CacheRetirementError("Retirement plan or closing fence changed")
                    _require_plan_binding(current_plan, control)
                    _recheck_inventory(control, layout, identity, current_plan, previous_plan, docker)
                targets = [row for row in documents if row["Id"] not in helper_ids and _group_match(row, identity)]
                plan_close(identity, targets, control=control, previous=close)
            allowed = {row["Id"] for row in targets}
            if close is not None:
                check_detach_intents(close, plan_sha256, control, allowed)
            _check_consumers([row for row in documents if row["Id"] not in allowed],
                             identity, current_plan["volumes"], current_plan["shared_package_volume"],
                             set(unit_keys), helper_ids, control.volume, control_mount)
            return allowed

        check_empty_registry()
        check(fenced=False)
        if recovery_key == "preplan_recovery":
            # Never overwrite output created between the old and new leases.
            for path in (*_PREPLAN_OUTPUTS, NAMESPACE_RESULT_PATH, RESULT_PATH, "cache-retirement/group-intents"):
                if control.read_bytes(path, optional=True) is not None:
                    raise CacheRetirementError("Retirement output appeared after helper admission recovery")
        if preserve_control is not None:
            protect_control(operation, before=True)
        elif previous_plan is None:
            control.write(PLAN_PATH, current_plan)
        if previous_closing is None:
            control.write(CLOSING_PATH, closing)
        _require_frontend_idle(control)
        cleanup = None
        if close is not None:
            cleanup = execute_close(current_plan, plan_sha256, control=control, operation=operation,
                                    check=check, docker=docker)

        private_cleanup = None
        if private_group is not None:
            if _private_group_registry(control, layout, identity, docker) != private_group:
                raise CacheRetirementError("Private group cache owner changed before its cache cleanup")
            private_cleanup = _clear_private_group_cache(
                control, identity, private_group, operation, plan_sha256, resumed_private_raw=resumed_private_raw
            )

        namespace_receipt = None
        if current_plan["shared_package_volume"] is not None and previous_namespace is None:
            if recovery_key == "group_store_busy_recovery":
                _recheck_empty_group_intents(control, operation, docker)
            operation["daemon_pending"] = True
            namespace_receipt = retire_namespaces(list(unit_keys), operation)
            operation["daemon_pending"] = False
            if (not isinstance(namespace_receipt, Mapping)
                    or namespace_receipt.get("state") != "succeeded"
                    or namespace_receipt.get("unit_keys") != list(unit_keys)):
                raise CacheRetirementError("Namespace retirement callback did not attest the exact unit-key set")
            receipt_doc = {"schema": NAMESPACE_RESULT_SCHEMA, "state": "succeeded",
                           "plan_sha256": plan_sha256, "unit_keys": list(unit_keys),
                           "callback_receipt": dict(namespace_receipt)}
            control.write(NAMESPACE_RESULT_PATH, receipt_doc)
        elif previous_namespace is not None:
            namespace_receipt = previous_namespace.get("callback_receipt")

        deleted: list[str] = []
        already_absent: list[str] = []
        for item in current_plan["volumes"]:
            name = item["name"]
            if name == control.volume:
                raise CacheRetirementError("The common control volume is protected from Docker volume removal")
            if private_group is not None and _private_group_registry(control, layout, identity, docker) != private_group:
                raise CacheRetirementError("Private group cache owner changed before private volume deletion")
            planned_shared = current_plan["shared_package_volume"]
            if planned_shared is not None:
                observed_shared = _inspect_volume(planned_shared["name"], docker)
                if (observed_shared is None
                        or dict(observed_shared["Labels"]) != dict(planned_shared["labels"])
                        or observed_shared.get("Mountpoint") != planned_shared["mountpoint"]):
                    raise CacheRetirementError("Shared package volume changed before private volume deletion")
            observed = _inspect_volume(name, docker)
            if observed is None:
                already_absent.append(name)
                continue
            if (dict(observed["Labels"]) != item["labels"]
                    or observed.get("Mountpoint") != item["mountpoint"]):
                raise CacheRetirementError(f"Private cache volume changed since plan; retained: {name}")
            documents = _container_inventory(docker)
            _check_consumers(documents, identity, [item], current_plan["shared_package_volume"],
                             set(unit_keys), _helper_ids(operation), control.volume, control_mount)
            _run(("volume", "rm", name), docker)
            deleted.append(name)

        # The project-scoped shared package volume is protected global state.
        if current_plan["shared_package_volume"] is not None:
            planned_shared = current_plan["shared_package_volume"]
            observed_shared = _inspect_volume(planned_shared["name"], docker)
            if (observed_shared is None or dict(observed_shared["Labels"]) != planned_shared["labels"]
                    or observed_shared.get("Mountpoint") != planned_shared["mountpoint"]):
                raise CacheRetirementError("Shared package volume changed or disappeared; it is never removed here")
        result = {
            "schema": RESULT_SCHEMA, "state": "succeeded", "task_id": task_id, "owner": owner,
            **dict(identity), "plan_sha256": plan_sha256,
            "deleted_volumes": sorted(deleted), "already_absent_volumes": sorted(already_absent),
            "namespaces_pending": list(unit_keys), "namespace_retirement": namespace_receipt,
        }
        if private_cleanup is not None:
            result["private_group_cache_retirement"] = private_cleanup
        if retire_images is not None:
            result["image_cleanup"] = retire_images(control, operation)
        if cleanup is not None:
            result["container_cleanup"] = cleanup
            _check_group_empty(_container_inventory(docker), identity, helper_ids)
        if preserve_control is not None:
            result["control_preservation"] = protect_control(operation)
        control.write(RESULT_PATH, result)
        operation["receipt"].update(state="succeeded", result=result)
        return result
