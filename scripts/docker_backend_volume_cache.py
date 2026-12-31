"""Versioned Docker-VM named-volume backend development cache.

This module is a host-side adapter contract.  It does not inspect or invent a
Windows path for a Docker volume: the Docker Engine volume name and its
attested inspect document are the storage identity.  The v2 cache is a set of
local named volumes (build, package and a shared control volume) with one stable
unit identity.

``prepare`` only derives the plan and may create the exact set when an
explicit Docker callback is supplied.  ``overlay`` describes only the runtime
backend; ``maintenance_overlay`` separately describes the fixed maintenance
service that initializes or reopens owner markers and performs the bounded
readback probe.  ``validate`` admits the set only after that receipt and
returns the canonical receipt in memory.  The receipt's ``receipt_path`` is a
path inside the control volume; this adapter never writes build-control data to
host storage.  No function removes a volume or performs a migration.
"""

from __future__ import annotations

import hashlib
import json
import os
import posixpath
import re
from pathlib import Path, PurePosixPath
from typing import Any, Callable, Iterable, Mapping

from docker_named_volume_safety import (
    DockerNamedVolumeSafetyError,
    validate_linux_volume_mountpoint,
    validate_local_named_volume,
)
from docker_shared_build_storage import (
    LABEL_INITIALIZER as SHARED_INITIALIZER_LABEL,
    LABEL_PROJECT as SHARED_PROJECT_LABEL,
    LABEL_SCHEMA as SHARED_SCHEMA_LABEL,
    LABEL_UNIT as SHARED_UNIT_LABEL,
    PACKAGE_ROLE as SHARED_PACKAGE_ROLE,
    SHARED_BACKEND_TARGET,
    SharedBuildStorageError,
    package_mount_descriptor,
    shared_group,
    shared_volume_labels,
    shared_volume_names,
    validate_volume_document as validate_shared_volume_document,
)

SCHEMA = "fullmag.backend-build-cache.v2"
KEY_SCHEMA = "fullmag.backend-build-cache-key.v2"
OWNER_SCHEMA = "fullmag.backend-build-cache-owner.v2"
PROBE_SCHEMA = "fullmag.backend-build-cache-probe.v2"
MAINTENANCE_RECEIPT_SCHEMA = "fullmag.backend-build-cache-maintenance.v2"
PROFILE = "backend-build-cache-v2"
MAINTENANCE_PROFILE = "backend-build-cache-v2-maintenance"
MAINTENANCE_SERVICE = "backend-cache-volume-maintenance"
VOLUME_DRIVER = "local"
BUILD_VOLUME_ROLE = "build"
PACKAGE_VOLUME_ROLE = "package"
CONTROL_VOLUME_ROLE = "control"
VOLUME_ROLES = (BUILD_VOLUME_ROLE, PACKAGE_VOLUME_ROLE, CONTROL_VOLUME_ROLE)
BUILD_TARGET = "/build"
PACKAGE_TARGET = "/opt/fullmag/package"
CONTROL_TARGET = "/opt/fullmag/control"
CONTROL_BACKEND_TARGET = f"{CONTROL_TARGET}/backend"
COMPOSE_BUILD_VOLUME = "backend-cache-build"
COMPOSE_PACKAGE_VOLUME = "backend-cache-package"
COMPOSE_CONTROL_VOLUME = "backend-cache-control"
MAINTENANCE_ENTRYPOINT = (
    "/usr/local/bin/python3",
    "/opt/fullmag/backend_volume_cache_maintenance.py",
)
BACKEND_SERVICE = "backend"
SUPPORTED_CARGO_PROFILES = frozenset({"backend-dev", "release"})
RECEIPT_NAME = "backend-volume-cache-receipt.json"
RECEIPT_TARGET = f"{CONTROL_BACKEND_TARGET}/{RECEIPT_NAME}"

CONTROL_VOLUME_SCHEMA = "fullmag.docker-toolchain-control.v1"
CONTROL_VOLUME_LABEL_SCHEMA = "com.fullmag.toolchain.control.schema"
CONTROL_VOLUME_LABEL_PROJECT = "com.fullmag.toolchain.control.project"
CONTROL_VOLUME_LABEL_MOUNT = "com.fullmag.toolchain.control.mount"
CONTROL_VOLUME_MOUNT = CONTROL_TARGET

LABEL_SCHEMA = "com.fullmag.backend-cache.schema"
LABEL_PROFILE = "com.fullmag.backend-cache.profile"
LABEL_PROJECT = "com.fullmag.backend-cache.project-id"
LABEL_CACHE_KEY = "com.fullmag.backend-cache.key"
LABEL_UNIT = "com.fullmag.backend-cache.unit-key"
LABEL_WORKTREE = "com.fullmag.backend-cache.worktree-id"
LABEL_TOOLCHAIN = "com.fullmag.backend-cache.toolchain-image-id"
LABEL_CARGO_PROFILE = "com.fullmag.backend-cache.cargo-profile"
LABEL_OWNER = "com.fullmag.backend-cache.owner-id"
LABEL_ROLE = "com.fullmag.backend-cache.volume-role"
_LABEL_PREFIX = "com.fullmag.backend-cache."

_SHA256 = re.compile(r"^[0-9a-f]{64}$")
_IMAGE_ID = re.compile(r"^sha256:[0-9a-f]{64}$")
_IDENTIFIER = re.compile(r"^[a-z0-9][a-z0-9._-]{0,127}$")
_WORKTREE_IDENTIFIER = re.compile(r"^[a-z0-9_][a-z0-9._-]{0,127}$")
_VOLUME_NAME = re.compile(r"^[a-z0-9][a-z0-9_.-]{0,127}$")
_HEX_OR_ID = re.compile(r"^[0-9a-f]{64}$")
_CONTROL_NAMESPACE = re.compile(r"^namespaces/[0-9a-f]{32}$")
_WINDOWS_ABSOLUTE = re.compile(r"^[A-Za-z]:[\\/].*$")


class BackendVolumeCacheError(RuntimeError):
    """Raised when a named-volume cache cannot be proven exact and owned."""


class VolumeNotFound(BackendVolumeCacheError):
    """The Docker callback reports that one exact volume does not exist."""


def _canonical_bytes(value: Any) -> bytes:
    return json.dumps(
        value, ensure_ascii=True, sort_keys=True, separators=(",", ":")
    ).encode("utf-8")


def _sha256(value: Any) -> str:
    return hashlib.sha256(_canonical_bytes(value)).hexdigest()


def private_group_key(project_id: str, worktree_id: str, source_root: str) -> str:
    """Derive the same group address during publication, measurement and recovery."""
    return _sha256({"schema": "fullmag.private-group-cache-unit.v1", "project_id": project_id,
                    "worktree_id": worktree_id, "source_root": source_root})


def _read_json_output(value: Any) -> Any:
    if isinstance(value, (dict, list)):
        return value
    if not isinstance(value, str):
        raise BackendVolumeCacheError("Docker command returned a non-text result")

    def reject_duplicates(pairs: list[tuple[str, Any]]) -> dict[str, Any]:
        result: dict[str, Any] = {}
        for key, item in pairs:
            if key in result:
                raise BackendVolumeCacheError(
                    f"Docker JSON contains duplicate key: {key}"
                )
            result[key] = item
        return result

    candidates = [value.strip()]
    candidates.extend(line.strip() for line in reversed(value.splitlines()))
    seen: set[str] = set()
    for candidate in candidates:
        if not candidate or candidate in seen:
            continue
        seen.add(candidate)
        try:
            return json.loads(candidate, object_pairs_hook=reject_duplicates)
        except json.JSONDecodeError:
            continue
    raise BackendVolumeCacheError("Docker command did not return JSON")


def _require_image_id(value: str, label: str) -> str:
    if not isinstance(value, str) or _IMAGE_ID.fullmatch(value) is None:
        raise BackendVolumeCacheError(f"{label} must be a full immutable image ID")
    return value


def _require_identifier(value: str, label: str) -> str:
    if not isinstance(value, str) or _IDENTIFIER.fullmatch(value) is None:
        raise BackendVolumeCacheError(f"{label} is not a safe identifier")
    return value


def _require_worktree_identifier(value: str, label: str = "worktree_id") -> str:
    if not isinstance(value, str) or _WORKTREE_IDENTIFIER.fullmatch(value) is None:
        raise BackendVolumeCacheError(f"{label} is not a safe worktree identifier")
    return value


def _validated_control_namespace(value: Any) -> str:
    if not isinstance(value, str) or (value and _CONTROL_NAMESPACE.fullmatch(value) is None):
        raise BackendVolumeCacheError("control namespace must be empty or namespaces/<32 lowercase hexadecimal characters>")
    return value


def _control_namespace_subpath(value: str) -> str:
    return _validated_control_namespace(value)


def _source_root(value: str | os.PathLike[str]) -> str:
    path = Path(value)
    if not path.is_absolute() or path.is_symlink():
        raise BackendVolumeCacheError("source_root must be an absolute real directory")
    try:
        resolved = path.resolve(strict=True)
    except OSError as error:
        raise BackendVolumeCacheError(f"source_root is unavailable: {path}") from error
    if not resolved.is_dir() or resolved.is_symlink():
        raise BackendVolumeCacheError("source_root must be a real directory")
    return str(resolved)


def _safe_project_id(layout: Mapping[str, Any]) -> str:
    value = layout.get("project_id")
    if value is None:
        value = layout.get("host_ledger_project_id")
    if value is None:
        project_root = layout.get("project_root")
        if project_root is None:
            raise BackendVolumeCacheError("storage layout has no project identity")
        value = hashlib.sha256(str(Path(project_root).resolve()).encode()).hexdigest()[:16]
    return _require_identifier(str(value), "project_id")


def _safe_daemon_path(value: Any, label: str) -> str:
    if not isinstance(value, str) or not value.startswith("/"):
        raise BackendVolumeCacheError(f"{label} must be an absolute daemon path")
    if _WINDOWS_ABSOLUTE.fullmatch(value) or "\\" in value:
        raise BackendVolumeCacheError(f"{label} must not be a Windows path")
    path = PurePosixPath(value)
    if any(part in {"", ".", ".."} for part in path.parts[1:]):
        raise BackendVolumeCacheError(f"{label} has unsafe path components")
    return str(path)


def cache_key(
    source_root: str | os.PathLike[str],
    worktree_id: str,
    toolchain_image: str,
    cargo_profile: str = "backend-dev",
) -> dict[str, Any]:
    """Derive a stable cache identity without the mutable runtime image.

    Source edits and a wrapper-image refresh intentionally reuse the same
    incremental Cargo/CMake cache.  A worktree, compiler/toolchain, profile or
    source-root change receives a different unit.
    """

    source = _source_root(source_root)
    worktree = _require_worktree_identifier(worktree_id)
    toolchain = _require_image_id(toolchain_image, "toolchain_image")
    if cargo_profile not in SUPPORTED_CARGO_PROFILES:
        raise BackendVolumeCacheError(
            f"unsupported cargo profile: {cargo_profile}; expected one of "
            f"{', '.join(sorted(SUPPORTED_CARGO_PROFILES))}"
        )
    inputs = {
        "source_root": source,
        "worktree_id": worktree,
        "toolchain_image_id": toolchain,
        "cargo_profile": cargo_profile,
    }
    return {
        "schema": KEY_SCHEMA,
        "key": _sha256({"schema": KEY_SCHEMA, **inputs}),
        "inputs": inputs,
    }


def _volume_names(
    project_id: str, unit_key: str, control_volume_name: str,
    *, shared_packages: bool = False,
) -> dict[str, str]:
    # Keep Docker names bounded.  Full identity remains in labels and receipts.
    name_id = hashlib.sha256(f"{project_id}:{unit_key}".encode()).hexdigest()[:24]
    base = f"fullmag-backend-v2-{name_id}"
    if not isinstance(control_volume_name, str) or _VOLUME_NAME.fullmatch(control_volume_name) is None:
        raise BackendVolumeCacheError("control_volume_name is not a safe Docker volume name")
    package_name = (
        shared_volume_names(project_id)[SHARED_PACKAGE_ROLE]
        if shared_packages else f"{base}-package"
    )
    return {
        BUILD_VOLUME_ROLE: f"{base}-build",
        PACKAGE_VOLUME_ROLE: package_name,
        CONTROL_VOLUME_ROLE: control_volume_name,
    }


def _control_volume_labels(profile: Mapping[str, Any]) -> dict[str, str]:
    project = profile.get("control_project")
    if not isinstance(project, str) or _IDENTIFIER.fullmatch(project) is None:
        raise BackendVolumeCacheError(
            "control_project is required to create or describe the shared control volume"
        )
    return {
        "com.fullmag.compose.project": project,
        CONTROL_VOLUME_LABEL_SCHEMA: CONTROL_VOLUME_SCHEMA,
        CONTROL_VOLUME_LABEL_PROJECT: project,
        CONTROL_VOLUME_LABEL_MOUNT: CONTROL_VOLUME_MOUNT,
    }


def volume_labels(profile: Mapping[str, Any], role: str) -> dict[str, str]:
    if role not in set(VOLUME_ROLES):
        raise BackendVolumeCacheError(f"unknown volume role: {role}")
    if role == CONTROL_VOLUME_ROLE or (role == BUILD_VOLUME_ROLE and profile.get("group_volume")):
        labels = _control_volume_labels(profile)
        return labels
    if role == PACKAGE_VOLUME_ROLE and profile.get("shared_packages") is True:
        return shared_volume_labels(str(profile["project_id"]), SHARED_PACKAGE_ROLE)
    return {
        LABEL_SCHEMA: SCHEMA,
        LABEL_PROFILE: PROFILE,
        LABEL_PROJECT: str(profile["project_id"]),
        LABEL_CACHE_KEY: str(profile["cache_key"]),
        LABEL_UNIT: str(profile["unit_key"]),
        LABEL_WORKTREE: str(profile["worktree_id"]),
        LABEL_TOOLCHAIN: str(profile["toolchain_image_id"]),
        LABEL_CARGO_PROFILE: str(profile["cargo_profile"]),
        LABEL_OWNER: str(profile["owner_id"]),
        LABEL_ROLE: role,
    }


# Keep internal callers explicit while exposing the label contract to consumers.
_labels = volume_labels


def mount_specs(profile: Mapping[str, Any]) -> list[dict[str, Any]]:
    volumes = profile["volume_names"]
    control_namespace = _validated_control_namespace(profile.get("control_namespace", ""))
    control_volume = {"nocopy": True}
    control_subpath = _control_namespace_subpath(control_namespace)
    if control_subpath:
        control_volume["subpath"] = control_subpath
    package_mount = (
        package_mount_descriptor(
            str(profile["project_id"]), str(profile["unit_key"])
        )
        if profile.get("shared_packages") is True
        else {
            "type": "volume",
            "source": COMPOSE_PACKAGE_VOLUME,
            "target": PACKAGE_TARGET,
            "read_only": False,
            "volume": {"nocopy": True},
        }
    )
    package_mount["source"] = COMPOSE_PACKAGE_VOLUME
    mounts = [
        {
            "type": "volume",
            "source": COMPOSE_BUILD_VOLUME,
            "target": BUILD_TARGET,
            "read_only": False,
            "volume": {"nocopy": True},
        },
        package_mount,
    ]
    if profile.get("shared_packages") is True:
        mounts.append({
            "type": "volume",
            "source": COMPOSE_PACKAGE_VOLUME,
            "target": SHARED_BACKEND_TARGET,
            "read_only": False,
            "volume": {"nocopy": True},
        })
    mounts.append({
        "type": "volume",
        "source": COMPOSE_CONTROL_VOLUME,
        "target": CONTROL_TARGET,
        "read_only": False,
        "volume": control_volume,
    })
    if profile.get("group_volume"):
        mounts[0]["volume"]["subpath"] = profile["build_subpath"]
    return mounts


_mount_specs = mount_specs


def _maintenance_mount_specs(profile: Mapping[str, Any]) -> list[dict[str, Any]]:
    """Keep root maintenance scoped to the private package subpath."""

    mounts = _mount_specs(profile)
    if profile.get("shared_packages") is True:
        mounts = [mount for mount in mounts if mount.get("target") != SHARED_BACKEND_TARGET]
    return mounts


def _cache_environment(profile: Mapping[str, Any]) -> dict[str, str]:
    environment = {
        "FULLMAG_BACKEND_CACHE_SCHEMA": SCHEMA,
        "FULLMAG_BACKEND_CACHE_PROFILE": PROFILE,
        "FULLMAG_BACKEND_CACHE_PROJECT_ID": str(profile["project_id"]),
        "FULLMAG_BACKEND_CACHE_KEY": str(profile["cache_key"]),
        "FULLMAG_BACKEND_CACHE_UNIT_KEY": str(profile["unit_key"]),
        "FULLMAG_BACKEND_CACHE_OWNER_ID": str(profile["owner_id"]),
        "FULLMAG_BACKEND_CACHE_WORKTREE_ID": str(profile["worktree_id"]),
        "FULLMAG_BACKEND_CACHE_TOOLCHAIN_IMAGE_ID": str(profile["toolchain_image_id"]),
        "FULLMAG_BACKEND_RUNTIME_IMAGE_ID": str(profile["runtime_image_id"]),
        "FULLMAG_BACKEND_CARGO_PROFILE": str(profile["cargo_profile"]),
        "FULLMAG_BACKEND_CACHE_BUILD_VOLUME": profile["volume_names"][BUILD_VOLUME_ROLE],
        "FULLMAG_BACKEND_CACHE_PACKAGE_VOLUME": profile["volume_names"][PACKAGE_VOLUME_ROLE],
        "FULLMAG_BUILD_CONTROL_VOLUME": profile["volume_names"][CONTROL_VOLUME_ROLE],
        "FULLMAG_BACKEND_CACHE_CONTROL_VOLUME": profile["volume_names"][CONTROL_VOLUME_ROLE],
        "FULLMAG_BACKEND_PACKAGE": PACKAGE_TARGET,
        "FULLMAG_BACKEND_CACHE_BUILD_ROOT": BUILD_TARGET,
        "FULLMAG_BACKEND_CACHE_PACKAGE_ROOT": PACKAGE_TARGET,
        "FULLMAG_BACKEND_CACHE_CONTROL_ROOT": CONTROL_TARGET,
        "FULLMAG_BACKEND_CACHE_CONTROL_NAMESPACE": CONTROL_BACKEND_TARGET,
        "FULLMAG_BACKEND_CACHE_RECEIPT": RECEIPT_TARGET,
    }
    if profile.get("group_volume"):
        environment["FULLMAG_PRIVATE_GROUP_STORAGE"] = "group-volume-v1"
    if profile.get("shared_packages") is True:
        environment.update({
            "FULLMAG_SHARED_BACKEND_STORE": SHARED_BACKEND_TARGET,
            "FULLMAG_SHARED_BACKEND_UNIT_KEY": str(profile["unit_key"]),
            "FULLMAG_SHARED_BACKEND_GROUP": shared_group(str(profile["unit_key"])),
            "FULLMAG_SHARED_BACKEND_VOLUME": profile["volume_names"][PACKAGE_VOLUME_ROLE],
        })
    return environment


def _container_labels(profile: Mapping[str, Any]) -> dict[str, str]:
    """Return the cache identity labels shared by runtime and maintenance."""

    return {
        LABEL_SCHEMA: SCHEMA,
        LABEL_PROFILE: PROFILE,
        LABEL_PROJECT: str(profile["project_id"]),
        LABEL_CACHE_KEY: str(profile["cache_key"]),
        LABEL_UNIT: str(profile["unit_key"]),
        LABEL_WORKTREE: str(profile["worktree_id"]),
        LABEL_TOOLCHAIN: str(profile["toolchain_image_id"]),
        LABEL_CARGO_PROFILE: str(profile["cargo_profile"]),
        LABEL_OWNER: str(profile["owner_id"]),
    }


def _volume_declarations(profile: Mapping[str, Any]) -> dict[str, dict[str, Any]]:
    return {
        COMPOSE_BUILD_VOLUME: {
            "name": profile["volume_names"][BUILD_VOLUME_ROLE],
            "external": True,
        },
        COMPOSE_PACKAGE_VOLUME: {
            "name": profile["volume_names"][PACKAGE_VOLUME_ROLE],
            "external": True,
        },
        COMPOSE_CONTROL_VOLUME: {
            "name": profile["volume_names"][CONTROL_VOLUME_ROLE],
            "external": True,
        },
    }


def _maintenance_service(profile: Mapping[str, Any]) -> dict[str, Any]:
    environment = {
        **_cache_environment(profile),
        "FULLMAG_BACKEND_CACHE_MAINTENANCE_PROFILE": MAINTENANCE_PROFILE,
        "FULLMAG_BACKEND_CACHE_MAINTENANCE_ACTION": "ensure",
        "FULLMAG_BACKEND_CACHE_OWNER_UID": "65532",
        "FULLMAG_BACKEND_CACHE_OWNER_GID": "65532",
    }
    return {
        "image": profile["runtime_image_id"],
        "pull_policy": "never",
        "user": "0:0",
        "read_only": True,
        "privileged": False,
        "cap_drop": ["ALL"],
        "cap_add": ["CHOWN", "DAC_OVERRIDE"],
        "security_opt": ["no-new-privileges:true"],
        "network_mode": "none",
        "restart": "no",
        "entrypoint": list(MAINTENANCE_ENTRYPOINT),
        "command": ["ensure"],
        "labels": _container_labels(profile),
        "volumes": _maintenance_mount_specs(profile),
        "environment": environment,
    }


def _plan(
    layout: Mapping[str, Any],
    repo: str | os.PathLike[str],
    image: str,
    runroot: str | os.PathLike[str],
    *,
    source_root: str | os.PathLike[str],
    toolchain_image: str,
    cargo_profile: str,
    control_volume_name: str,
    control_namespace: str,
    shared_packages: bool = False,
    group_volume: bool = False,
    group_helper_id: str | None = None,
    prepared_group_owner: Mapping[str, Any] | None = None,
) -> dict[str, Any]:
    if not isinstance(shared_packages, bool):
        raise BackendVolumeCacheError("shared_packages must be a boolean")
    repo_path = Path(repo)
    if not repo_path.is_absolute() or repo_path.is_symlink() or not repo_path.is_dir():
        raise BackendVolumeCacheError("repo must be an absolute real directory")
    image = _require_image_id(image, "runtime image")
    toolchain_image = _require_image_id(toolchain_image, "toolchain image")
    control_namespace = _validated_control_namespace(control_namespace)
    worktree_id = _require_worktree_identifier(str(layout.get("worktree_id", "")))
    project_id = _safe_project_id(layout)
    control_project = layout.get("compose_project")
    if control_project is not None:
        control_project = _require_identifier(str(control_project), "compose_project")
    identity = cache_key(source_root, worktree_id, toolchain_image, cargo_profile)
    unit_key = _sha256({
        "schema": SCHEMA,
        "project_id": project_id,
        "cache_key": identity["key"],
        "worktree_id": worktree_id,
        "toolchain_image_id": toolchain_image,
        "cargo_profile": cargo_profile,
    })
    volume_names = _volume_names(
        project_id, unit_key, control_volume_name,
        shared_packages=shared_packages,
    )
    if not isinstance(group_volume, bool):
        raise BackendVolumeCacheError("group_volume must be a boolean")
    if group_volume:
        from bootstrap_docker_toolchain import control_volume_name as canonical_control_volume
        if not shared_packages or control_project is None or canonical_control_volume(control_project) != control_volume_name:
            raise BackendVolumeCacheError("Single group storage requires canonical control and shared packages")
        if group_helper_id is not None and re.fullmatch(r"[0-9a-f]{64}", group_helper_id) is None:
            raise BackendVolumeCacheError("Group helper identity must be an exact container ID")
        unit_key = private_group_key(project_id, worktree_id, identity["inputs"]["source_root"])
        volume_names[BUILD_VOLUME_ROLE] = control_volume_name
    owner_id = unit_key
    profile = {
        "schema": SCHEMA,
        "profile": PROFILE,
        "state": "prepared",
        "shared_packages": bool(shared_packages),
        "shared_package_subpath": shared_group(unit_key) if shared_packages else None,
        "project_id": project_id,
        "worktree_id": worktree_id,
        "cache_key": identity["key"],
        "identity": identity,
        "unit_key": unit_key,
        "owner_id": owner_id,
        "cargo_profile": cargo_profile,
        "runtime_image_id": image,
        "toolchain_image_id": toolchain_image,
        "control_project": control_project,
        # This transport selector scopes only the control volume mount. It is
        # intentionally absent from cache/unit/owner identity derivation.
        "control_namespace": control_namespace,
        "volume_names": volume_names,
        "volume_roles": {
            BUILD_VOLUME_ROLE: {"target": BUILD_TARGET, "labels": _labels({
                "project_id": project_id, "cache_key": identity["key"],
                "unit_key": unit_key, "worktree_id": worktree_id,
                "toolchain_image_id": toolchain_image,
                "cargo_profile": cargo_profile, "owner_id": owner_id,
            }, BUILD_VOLUME_ROLE)},
            PACKAGE_VOLUME_ROLE: {
                "target": PACKAGE_TARGET,
                "labels": _labels({
                    "project_id": project_id, "cache_key": identity["key"],
                    "unit_key": unit_key, "worktree_id": worktree_id,
                    "toolchain_image_id": toolchain_image,
                    "cargo_profile": cargo_profile, "owner_id": owner_id,
                    "shared_packages": shared_packages,
                }, PACKAGE_VOLUME_ROLE),
            },
            CONTROL_VOLUME_ROLE: {
                "target": CONTROL_TARGET,
                "labels": {
                    "com.fullmag.compose.project": control_project,
                    CONTROL_VOLUME_LABEL_SCHEMA: CONTROL_VOLUME_SCHEMA,
                    CONTROL_VOLUME_LABEL_PROJECT: control_project,
                    CONTROL_VOLUME_LABEL_MOUNT: CONTROL_VOLUME_MOUNT,
                },
            },
        },
        "mount_root": BUILD_TARGET,
        "build_root": BUILD_TARGET,
        "package_root": PACKAGE_TARGET,
        # This is a guest path in the per-group control named volume. It is
        # deliberately not derived from runroot: build-control records must
        # never be materialized in the Windows project storage tree.
        "receipt_path": RECEIPT_TARGET,
        "receipt_storage": "docker-named-volume",
        "host_receipt_path": None,
        "environment": {},
    }
    if group_volume:
        profile.update(group_volume=True, group_helper_id=group_helper_id,
                       build_subpath="/".join(x for x in (control_namespace, "private/backend") if x))
        profile["volume_roles"][BUILD_VOLUME_ROLE]["labels"] = volume_labels(profile, BUILD_VOLUME_ROLE)
    if prepared_group_owner is not None:
        environment = layout.get("env")
        if not isinstance(environment, Mapping):
            raise BackendVolumeCacheError("prepared group owner requires the resolver source project identity")
        profile["source_project_id"] = _require_identifier(
            environment.get("FULLMAG_PROJECT_ID"), "resolver source project identity"
        )
        profile["prepared_group_owner"] = prepared_group_owner
        profile["prepared_group_owner"] = _validated_prepared_group_owner(profile)
    profile["environment"] = _cache_environment(profile)
    profile["mounts"] = _mount_specs(profile)
    profile["maintenance_service"] = _maintenance_service(profile)
    return profile


def prepare(
    layout: Mapping[str, Any],
    repo: str | os.PathLike[str],
    image: str,
    runroot: str | os.PathLike[str],
    docker: Callable[..., Any] | None = None,
    *,
    source_root: str | os.PathLike[str],
    toolchain_image: str,
    cargo_profile: str = "backend-dev",
    control_volume_name: str | None = None,
    control_namespace: str = "",
    active_consumers: Iterable[Mapping[str, Any]]
    | Callable[[], Iterable[Mapping[str, Any]]] = (),
    shared_packages: bool = False,
    group_volume: bool = False,
    group_helper_id: str | None = None,
    prepared_group_owner: Mapping[str, Any] | None = None,
) -> dict[str, Any]:
    """Build the v2 plan and optionally create only its exact missing pair.

    ``docker`` is deliberately optional so callers can inspect/compose the
    plan without mutating the Engine.  When provided, it must implement the
    narrow calls documented by ``ensure_volume_pair``; no removal or prune is
    ever attempted.
    """

    if control_volume_name is None:
        raise BackendVolumeCacheError("prepare requires the shared control_volume_name")
    profile = _plan(
        layout, repo, image, runroot, source_root=source_root,
        toolchain_image=toolchain_image, cargo_profile=cargo_profile,
        control_volume_name=control_volume_name,
        control_namespace=control_namespace,
        shared_packages=shared_packages, group_volume=group_volume, group_helper_id=group_helper_id,
        prepared_group_owner=prepared_group_owner,
    )
    if docker is not None:
        profile["volume_documents"] = ensure_volume_pair(
            docker, profile, active_consumers=active_consumers
        )
    return profile


def prepare_ready(
    layout: Mapping[str, Any],
    repo: str | os.PathLike[str],
    image: str,
    runroot: str | os.PathLike[str],
    docker: Callable[..., Any],
    maintenance: Callable[[Mapping[str, Any], Mapping[str, Any]], Mapping[str, Any]],
    *,
    source_root: str | os.PathLike[str],
    toolchain_image: str,
    cargo_profile: str = "backend-dev",
    control_volume_name: str | None = None,
    control_namespace: str = "",
    active_consumers: Iterable[Mapping[str, Any]]
    | Callable[[], Iterable[Mapping[str, Any]]] = (),
    shared_packages: bool = False,
    group_volume: bool = False,
    group_helper_id: str | None = None,
    prepared_group_owner: Mapping[str, Any] | None = None,
) -> dict[str, Any]:
    """Prepare and admit a pair after a managed guest maintenance callback.

    The callback receives only the immutable cache profile and the separate
    maintenance overlay.  It is responsible for running the fixed helper in
    the managed Docker group and returning its JSON receipt; this adapter does
    not invent a host path for either named volume or create a container.
    """

    profile = prepare(
        layout,
        repo,
        image,
        runroot,
        docker,
        source_root=source_root,
        toolchain_image=toolchain_image,
        cargo_profile=cargo_profile,
        control_volume_name=control_volume_name,
        control_namespace=control_namespace,
        active_consumers=active_consumers,
        shared_packages=shared_packages, group_volume=group_volume, group_helper_id=group_helper_id,
        prepared_group_owner=prepared_group_owner,
    )
    if not isinstance(profile.get("volume_documents"), Mapping):
        raise BackendVolumeCacheError("ready cache preparation has no volume receipt")
    if not callable(maintenance):
        raise BackendVolumeCacheError("ready cache preparation requires maintenance callback")
    receipt = maintenance(profile, maintenance_overlay(profile))
    if not isinstance(receipt, Mapping):
        raise BackendVolumeCacheError("maintenance callback returned no JSON receipt")
    return validate(profile, profile["volume_documents"], receipt, active_consumers)


def _normal_volume_document(value: Any, expected_name: str) -> dict[str, Any]:
    parsed = _read_json_output(value)
    if isinstance(parsed, list):
        if len(parsed) != 1:
            raise BackendVolumeCacheError("Docker volume inspect is ambiguous")
        parsed = parsed[0]
    if not isinstance(parsed, Mapping):
        raise BackendVolumeCacheError("Docker volume inspect is not an object")
    result = dict(parsed)
    if result.get("Name") != expected_name:
        raise BackendVolumeCacheError("Docker volume name changed during inspect")
    return result


def _validate_mountpoint(value: Any) -> str:
    try:
        return validate_linux_volume_mountpoint(value)
    except DockerNamedVolumeSafetyError as error:
        raise BackendVolumeCacheError(str(error)) from error



def _validated_prepared_group_owner(profile: Mapping[str, Any]) -> dict[str, Any] | None:
    """Validate the namespace owner already authenticated by group_storage.

    Root volume labels describe physical-root provenance. The bounded launcher
    obtains this manifest under its active BuildControl lease, after the root
    volume and the exact namespaced private/.owner.json have been verified.
    """
    owner = profile.get("prepared_group_owner")
    if owner is None:
        return None
    if not isinstance(owner, Mapping):
        raise BackendVolumeCacheError("prepared group owner must be a manifest")
    from bootstrap_docker_toolchain import control_volume_name
    from docker_group_storage import SCHEMA as GROUP_OWNER_SCHEMA, ROLE_SUBPATHS

    namespace = _validated_control_namespace(profile.get("control_namespace", ""))
    project = profile.get("control_project")
    if (profile.get("group_volume") is not True or profile.get("shared_packages") is not True
            or not namespace or not isinstance(project, str)
            or profile["volume_names"][CONTROL_VOLUME_ROLE] != control_volume_name(project)
            or profile["volume_names"][BUILD_VOLUME_ROLE] != profile["volume_names"][CONTROL_VOLUME_ROLE]):
        raise BackendVolumeCacheError("prepared group owner requires the exact namespaced stable group volume")
    source_project = _require_identifier(profile.get("source_project_id"), "resolver source project identity")
    expected = {
        "schema": GROUP_OWNER_SCHEMA,
        "compose_project": project,
        "control_volume": profile["volume_names"][CONTROL_VOLUME_ROLE],
        "control_namespace": namespace,
        "source_project_id": source_project,
        "source_worktree_id": profile["worktree_id"],
        "source_root": profile["identity"]["inputs"]["source_root"],
        "layout": {"version": 1, "private_root": "private",
                   "roles": {role: path for role, path in ROLE_SUBPATHS.items() if role != "control"}},
    }
    try:
        encoded = json.dumps(dict(owner), sort_keys=True, separators=(",", ":"))
    except (TypeError, ValueError) as error:
        raise BackendVolumeCacheError("prepared group owner is not a bounded JSON manifest") from error
    if encoded != json.dumps(expected, sort_keys=True, separators=(",", ":")):
        raise BackendVolumeCacheError("prepared group owner differs from the current namespace/source profile")
    return json.loads(encoded)

def _validate_volume_document(
    document: Mapping[str, Any], profile: Mapping[str, Any], role: str
) -> dict[str, Any]:
    expected_name = profile["volume_names"][role]
    try:
        mountpoint = validate_local_named_volume(document, expected_name)
    except DockerNamedVolumeSafetyError as error:
        raise BackendVolumeCacheError(str(error)) from error
    labels = document.get("Labels")
    if not isinstance(labels, Mapping):
        raise BackendVolumeCacheError("backend cache named volume has no labels")
    if role == CONTROL_VOLUME_ROLE or (role == BUILD_VOLUME_ROLE and profile.get("group_volume")):
        if profile.get("group_volume"):
            # Bootstrap's shared labels are canonical. Extra launcher labels
            # were historically optional; when present, they must still agree.
            optional = {
                "org.fullmag.build-control.schema": "fullmag.build-control.v1",
                "org.fullmag.compose.project": profile["control_project"],
                "org.fullmag.source.worktree-id": profile["worktree_id"],
                "org.fullmag.build.role": "control",
            }
            namespace_owner = _validated_prepared_group_owner(profile)
            for key, value in optional.items():
                if key not in labels or labels[key] == value:
                    continue
                if key == "org.fullmag.source.worktree-id" and namespace_owner is not None:
                    _require_worktree_identifier(labels[key], "historical root worktree label")
                    continue
                raise BackendVolumeCacheError("Group cache volume belongs to another source/group")
        required = {
            CONTROL_VOLUME_LABEL_SCHEMA: CONTROL_VOLUME_SCHEMA,
            CONTROL_VOLUME_LABEL_MOUNT: CONTROL_VOLUME_MOUNT,
        }
        control_project = labels.get(CONTROL_VOLUME_LABEL_PROJECT)
        compose_project = labels.get("com.fullmag.compose.project")
        if (not isinstance(control_project, str)
                or _IDENTIFIER.fullmatch(control_project) is None
                or compose_project != control_project):
            raise BackendVolumeCacheError("shared control volume group identity is invalid")
        expected_project = profile.get("control_project")
        if expected_project is not None and control_project != expected_project:
            raise BackendVolumeCacheError("shared control volume belongs to another Compose group")
        if any(labels.get(key) != value for key, value in required.items()):
            raise BackendVolumeCacheError("shared control volume bootstrap labels are invalid")
        if any(key.startswith(_LABEL_PREFIX) for key in labels):
            raise BackendVolumeCacheError("shared control volume has backend cache labels")
        return {**dict(document), "Mountpoint": mountpoint, "Labels": dict(labels)}
    if role == PACKAGE_VOLUME_ROLE and profile.get("shared_packages") is True:
        try:
            return validate_shared_volume_document(
                document, str(profile["project_id"]), SHARED_PACKAGE_ROLE
            )
        except SharedBuildStorageError as error:
            raise BackendVolumeCacheError(str(error)) from error
    expected = volume_labels(profile, role)
    for key, value in expected.items():
        if labels.get(key) != value:
            raise BackendVolumeCacheError(f"backend cache named volume label mismatch: {key}")
    if any(key.startswith(_LABEL_PREFIX) and key not in expected for key in labels):
        raise BackendVolumeCacheError("backend cache named volume has an unexpected identity label")
    return {**dict(document), "Mountpoint": mountpoint, "Labels": dict(labels)}


def _validate_volume_documents(
    documents: Mapping[str, Any], profile: Mapping[str, Any]
) -> dict[str, dict[str, Any]]:
    if set(documents) != set(VOLUME_ROLES):
        raise BackendVolumeCacheError("backend cache requires an exact build/package/control volume set")
    result = {
        role: _validate_volume_document(documents[role], profile, role)
        for role in VOLUME_ROLES
    }
    paired_labels = result[BUILD_VOLUME_ROLE]["Labels"]
    for role in ((PACKAGE_VOLUME_ROLE,) if profile.get("shared_packages") is not True else ()):
        labels = result[role]["Labels"]
        for key in (LABEL_SCHEMA, LABEL_PROFILE, LABEL_PROJECT, LABEL_CACHE_KEY,
                    LABEL_UNIT, LABEL_WORKTREE, LABEL_TOOLCHAIN, LABEL_CARGO_PROFILE,
                    LABEL_OWNER):
            if paired_labels.get(key) != labels.get(key):
                raise BackendVolumeCacheError("backend cache volume identity is not paired")
    return result


def _selected_volume_mountpoints(profile: Mapping[str, Any]) -> tuple[str, ...]:
    """Return inspected daemon mountpoints when the selected pair is known."""

    documents = profile.get("volume_documents")
    if documents is None:
        return ()
    if not isinstance(documents, Mapping):
        raise BackendVolumeCacheError("backend cache volume inventory is malformed")
    if not set(documents) or not set(documents).issubset(set(VOLUME_ROLES)):
        raise BackendVolumeCacheError("backend cache volume inventory is incomplete")
    mountpoints: list[str] = []
    for role in documents:
        document = documents[role]
        if not isinstance(document, Mapping):
            raise BackendVolumeCacheError("backend cache volume inventory is malformed")
        if document.get("Name") != profile["volume_names"][role]:
            raise BackendVolumeCacheError("backend cache volume inventory changed")
        mountpoints.append(_validate_mountpoint(document.get("Mountpoint")))
    return tuple(mountpoints)


def _daemon_paths_overlap(first: str, second: str) -> bool:
    """Compare Docker daemon paths without resolving them on the host."""

    def contains(parent: str, child: str) -> bool:
        if parent == "/":
            return child.startswith("/")
        return child == parent or child.startswith(parent + "/")

    return contains(first, second) or contains(second, first)


def _linux_bind_source(value: Any) -> str | None:
    """Classify a bind source without interpreting Windows text as POSIX."""

    if not isinstance(value, str) or not value:
        raise BackendVolumeCacheError("active bind source is malformed")
    if _WINDOWS_ABSOLUTE.fullmatch(value) or value.startswith("\\\\"):
        return None
    if "\\" in value:
        raise BackendVolumeCacheError("active bind source has unsupported path format")
    if value.startswith("//"):
        value = "/" + value.lstrip("/")
    return _safe_daemon_path(value, "active bind source")


def _active_consumer_snapshot(
    source: Iterable[Mapping[str, Any]]
    | Callable[[], Iterable[Mapping[str, Any]]],
) -> tuple[Mapping[str, Any], ...]:
    inventory = source() if callable(source) else source
    if isinstance(inventory, Mapping) or isinstance(inventory, (str, bytes)):
        raise BackendVolumeCacheError("active consumer inventory is not iterable")
    try:
        return tuple(inventory)
    except TypeError as error:
        raise BackendVolumeCacheError(
            "active consumer inventory is not iterable"
        ) from error


def _safe_shared_subpath(value: Any) -> str:
    if not isinstance(value, str) or not value:
        raise BackendVolumeCacheError("shared package mount subpath is missing or malformed")
    path = PurePosixPath(value)
    if (path.is_absolute() or str(path) != value
            or any(part in {"", ".", ".."} for part in path.parts)):
        raise BackendVolumeCacheError("shared package mount subpath is unsafe")
    return value


def _observed_volume_subpath(
    document: Mapping[str, Any],
    mount: Mapping[str, Any],
    target: str,
    expected_name: str,
    mountpoint: str,
) -> str:
    """Prove one volume mount path using HostConfig or its inspected source."""

    name = mount.get("Name", mount.get("name"))
    if name != expected_name:
        raise BackendVolumeCacheError("shared package mount volume identity changed")
    explicit, observed = _declared_volume_subpath(document, mount, target)
    if explicit:
        if observed == "":
            subpath = ""
        else:
            subpath = _safe_shared_subpath(observed)
    else:
        subpath = ""
    host_config = document.get("HostConfig")
    host_mounts = host_config.get("Mounts") if isinstance(host_config, Mapping) else None
    if host_mounts is not None and not isinstance(host_mounts, list):
        raise BackendVolumeCacheError("shared package HostConfig mount inventory is malformed")
    if isinstance(host_mounts, list) and any(not isinstance(item, Mapping) for item in host_mounts):
        raise BackendVolumeCacheError("shared package HostConfig mount inventory is malformed")
    host_entries = [
        item for item in host_mounts
        if isinstance(item, Mapping) and item.get("Target") == target
    ] if isinstance(host_mounts, list) else []
    if len(host_entries) > 1:
        raise BackendVolumeCacheError("shared package HostConfig mount is ambiguous")
    host_root_proof = bool(host_entries) and not explicit

    source = mount.get("Source", mount.get("source"))
    if source is None:
        if explicit:
            return subpath
        if host_root_proof:
            return ""
        raise BackendVolumeCacheError("shared package mount subpath is not provable")
    source_path = _safe_daemon_path(source, "shared package mount source")
    root = _safe_daemon_path(mountpoint, "shared package volume mountpoint")
    if explicit:
        expected_source = posixpath.normpath(
            posixpath.join(root, subpath) if subpath else root
        )
        if posixpath.normpath(source_path) not in {root, expected_source}:
            raise BackendVolumeCacheError("shared package mount source conflicts with its subpath")
        return subpath
    if source_path == root:
        return ""
    if host_root_proof:
        raise BackendVolumeCacheError("shared package root mount source conflicts with HostConfig")
    prefix = root.rstrip("/") + "/"
    if source_path.startswith(prefix):
        return _safe_shared_subpath(source_path[len(prefix):])
    raise BackendVolumeCacheError("shared package mount source does not match its volume")


def _config_environment(config: Mapping[str, Any]) -> dict[str, str]:
    values = config.get("Env", [])
    if not isinstance(values, list):
        raise BackendVolumeCacheError("active consumer environment inventory is malformed")
    environment: dict[str, str] = {}
    for value in values:
        if isinstance(value, str) and "=" in value:
            key, item = value.split("=", 1)
            environment[key] = item
    return environment


def _is_registered_shared_initializer(
    config: Mapping[str, Any], labels: Mapping[str, Any], project_id: str
) -> bool:
    environment = _config_environment(config)
    unit_key = labels.get(SHARED_UNIT_LABEL)
    return (
        labels.get(SHARED_INITIALIZER_LABEL) == "true"
        and labels.get(SHARED_SCHEMA_LABEL) == "fullmag.shared-build-storage.v1"
        and labels.get(SHARED_PROJECT_LABEL) == project_id
        and isinstance(unit_key, str)
        and _HEX_OR_ID.fullmatch(unit_key) is not None
        and environment.get("FULLMAG_SHARED_BACKEND_UNIT_KEY") == unit_key
        and environment.get("FULLMAG_SHARED_BACKEND_GROUP") == shared_group(unit_key)
        and environment.get("FULLMAG_SHARED_BACKEND_STORE") == SHARED_BACKEND_TARGET
    )


def _is_registered_shared_maintenance(
    config: Mapping[str, Any], labels: Mapping[str, Any], project_id: str
) -> tuple[str, dict[str, str]] | None:
    """Recognize only the fixed owner-marker helper with a private group mount."""

    environment = _config_environment(config)
    unit_key = labels.get(LABEL_UNIT)
    cache_key_value = labels.get(LABEL_CACHE_KEY)
    worktree_id = labels.get(LABEL_WORKTREE)
    toolchain_id = labels.get(LABEL_TOOLCHAIN)
    cargo_profile = labels.get(LABEL_CARGO_PROFILE)
    compose_project = labels.get("com.docker.compose.project")
    valid = (
        labels.get("com.docker.compose.service") == MAINTENANCE_SERVICE
        and isinstance(compose_project, str)
        and _IDENTIFIER.fullmatch(compose_project) is not None
        and labels.get(LABEL_SCHEMA) == SCHEMA
        and labels.get(LABEL_PROFILE) == PROFILE
        and labels.get(LABEL_PROJECT) == project_id
        and isinstance(unit_key, str)
        and _HEX_OR_ID.fullmatch(unit_key) is not None
        and labels.get(LABEL_OWNER) == unit_key
        and isinstance(cache_key_value, str)
        and _HEX_OR_ID.fullmatch(cache_key_value) is not None
        and isinstance(worktree_id, str)
        and _WORKTREE_IDENTIFIER.fullmatch(worktree_id) is not None
        and isinstance(toolchain_id, str)
        and _IMAGE_ID.fullmatch(toolchain_id) is not None
        and cargo_profile in SUPPORTED_CARGO_PROFILES
        and config.get("Entrypoint") == list(MAINTENANCE_ENTRYPOINT)
        and config.get("Cmd") == ["ensure"]
        and config.get("User") in {"0", "0:0"}
        and environment.get("FULLMAG_BACKEND_CACHE_SCHEMA") == SCHEMA
        and environment.get("FULLMAG_BACKEND_CACHE_PROFILE") == PROFILE
        and environment.get("FULLMAG_BACKEND_CACHE_PROJECT_ID") == project_id
        and environment.get("FULLMAG_BACKEND_CACHE_UNIT_KEY") == unit_key
        and environment.get("FULLMAG_BACKEND_CACHE_OWNER_ID") == unit_key
        and environment.get("FULLMAG_BACKEND_CACHE_KEY") == cache_key_value
        and environment.get("FULLMAG_BACKEND_CACHE_WORKTREE_ID") == worktree_id
        and environment.get("FULLMAG_BACKEND_CACHE_TOOLCHAIN_IMAGE_ID") == toolchain_id
        and environment.get("FULLMAG_BACKEND_CARGO_PROFILE") == cargo_profile
        and environment.get("FULLMAG_BACKEND_CACHE_MAINTENANCE_PROFILE") == MAINTENANCE_PROFILE
        and environment.get("FULLMAG_BACKEND_CACHE_MAINTENANCE_ACTION") == "ensure"
        and environment.get("FULLMAG_SHARED_BACKEND_UNIT_KEY") == unit_key
        and environment.get("FULLMAG_SHARED_BACKEND_GROUP") == shared_group(unit_key)
        and environment.get("FULLMAG_SHARED_BACKEND_STORE") == SHARED_BACKEND_TARGET
    )
    if not valid:
        return None
    return unit_key, environment


def _assert_shared_package_mounts(
    document: Mapping[str, Any],
    config: Mapping[str, Any],
    labels: Mapping[str, Any],
    mounts: list[Mapping[str, Any]],
    profile: Mapping[str, Any],
    mountpoint: str,
) -> None:
    shared_name = profile["volume_names"][PACKAGE_VOLUME_ROLE]
    package_mounts = [
        mount for mount in mounts
        if mount.get("Name", mount.get("name")) == shared_name
    ]
    if len(package_mounts) == 1 and _is_registered_shared_initializer(
        config, labels, str(profile["project_id"])
    ):
        initializer_mount = package_mounts[0]
        target = initializer_mount.get("Destination", initializer_mount.get("destination"))
        if target != SHARED_BACKEND_TARGET:
            raise BackendVolumeCacheError("shared package initializer mount target is unknown")
        subpath = _observed_volume_subpath(
            document, initializer_mount, SHARED_BACKEND_TARGET, shared_name, mountpoint
        )
        if subpath != "":
            raise BackendVolumeCacheError("shared package initializer must mount the volume root")
        return
    if len(package_mounts) == 1:
        maintenance_identity = _is_registered_shared_maintenance(
            config, labels, str(profile["project_id"])
        )
        if maintenance_identity is not None:
            maintenance_mount = package_mounts[0]
            target = maintenance_mount.get("Destination", maintenance_mount.get("destination"))
            unit_key, _environment = maintenance_identity
            if target != PACKAGE_TARGET:
                raise BackendVolumeCacheError("shared package maintenance mount target is unknown")
            package_subpath = _observed_volume_subpath(
                document, maintenance_mount, PACKAGE_TARGET, shared_name, mountpoint
            )
            if package_subpath != shared_group(unit_key):
                raise BackendVolumeCacheError("shared package maintenance subpath is unknown")
            if unit_key == profile["unit_key"]:
                raise BackendVolumeCacheError("active consumer mounts this backend cache package subpath")
            return

    targets = [
        mount.get("Destination", mount.get("destination"))
        for mount in package_mounts
    ]
    if (len(package_mounts) != 2
            or targets.count(PACKAGE_TARGET) != 1
            or targets.count(SHARED_BACKEND_TARGET) != 1
            or len(set(targets)) != 2):
        raise BackendVolumeCacheError("active shared package mounts are incomplete or ambiguous")
    by_target = {
        mount.get("Destination", mount.get("destination")): mount
        for mount in package_mounts
    }
    package_subpath = _observed_volume_subpath(
        document, by_target[PACKAGE_TARGET], PACKAGE_TARGET, shared_name, mountpoint
    )
    root_subpath = _observed_volume_subpath(
        document, by_target[SHARED_BACKEND_TARGET], SHARED_BACKEND_TARGET,
        shared_name, mountpoint,
    )
    unit_key = labels.get(LABEL_UNIT)
    registered = (
        labels.get(LABEL_SCHEMA) == SCHEMA
        and labels.get(LABEL_PROFILE) == PROFILE
        and labels.get(LABEL_PROJECT) == profile["project_id"]
        and isinstance(unit_key, str)
        and _HEX_OR_ID.fullmatch(unit_key) is not None
        and labels.get(LABEL_OWNER) == unit_key
        and isinstance(labels.get(LABEL_CACHE_KEY), str)
        and _HEX_OR_ID.fullmatch(str(labels.get(LABEL_CACHE_KEY))) is not None
    )
    environment = _config_environment(config)
    expected_group = shared_group(unit_key) if isinstance(unit_key, str) else None
    if (not registered
            or environment.get("FULLMAG_SHARED_BACKEND_GROUP") != expected_group
            or environment.get("FULLMAG_SHARED_BACKEND_STORE") != SHARED_BACKEND_TARGET
            or package_subpath != expected_group
            or root_subpath != ""):
        raise BackendVolumeCacheError("active shared package subpath is unknown or unregistered")
    if unit_key == profile["unit_key"]:
        raise BackendVolumeCacheError("active consumer mounts this backend cache package subpath")


def _assert_no_active_consumers(
    profile: Mapping[str, Any], consumers: Iterable[Mapping[str, Any]]
) -> None:
    names = set(profile["volume_names"].values())
    mountpoints = _selected_volume_mountpoints(profile)
    expected_identity = _container_labels(profile)
    exact_identity = (LABEL_OWNER, LABEL_UNIT, LABEL_CACHE_KEY)
    package_volume = profile["volume_names"][PACKAGE_VOLUME_ROLE]
    shared_mountpoint = None
    if profile.get("shared_packages") is True:
        documents = profile.get("volume_documents")
        package_document = documents.get(PACKAGE_VOLUME_ROLE) if isinstance(documents, Mapping) else None
        if isinstance(package_document, Mapping):
            if package_document.get("Name") != package_volume:
                raise BackendVolumeCacheError("shared package volume inventory changed")
            shared_mountpoint = _validate_mountpoint(package_document.get("Mountpoint"))
    for document in consumers:
        if not isinstance(document, Mapping):
            raise BackendVolumeCacheError("active consumer inspect is not an object")
        state = document.get("State")
        if not isinstance(state, Mapping) or state.get("Running") is not True:
            raise BackendVolumeCacheError("active consumer inventory is not a running inspect")
        config = document.get("Config")
        if not isinstance(config, Mapping):
            raise BackendVolumeCacheError("active consumer has no config inventory")
        labels = config.get("Labels")
        if labels is None:
            labels = {}
        if not isinstance(labels, Mapping):
            raise BackendVolumeCacheError("active consumer label inventory is malformed")
        if all(labels.get(key) == expected_identity[key] for key in exact_identity):
            raise BackendVolumeCacheError(
                "backend cache has an active owned consumer"
            )
        raw_mounts = document.get("Mounts")
        if not isinstance(raw_mounts, list):
            raise BackendVolumeCacheError("active consumer has no mount inventory")
        mounts: list[Mapping[str, Any]] = []
        for mount in raw_mounts:
            if not isinstance(mount, Mapping):
                raise BackendVolumeCacheError("active consumer mount inventory is malformed")
            mounts.append(mount)
            mount_type = mount.get("Type")
            if not isinstance(mount_type, str):
                raise BackendVolumeCacheError("active consumer mount type is malformed")
            if mount_type == "volume":
                name = mount.get("Name")
                if not isinstance(name, str):
                    raise BackendVolumeCacheError("active consumer volume name is malformed")
                if profile.get("shared_packages") is True and name == package_volume:
                    continue
                if name in names:
                    if name == profile["volume_names"][CONTROL_VOLUME_ROLE] and profile.get("group_volume"):
                        helper = profile.get("group_helper_id")
                        if (helper is not None and document.get("Id") == helper
                                and labels.get("org.fullmag.compose.project") == profile["control_project"]
                                and config.get("User") == "65532:65532"
                                and document.get("HostConfig", {}).get("Privileged") is not True):
                            continue
                        source_path = mount.get("Source", "")
                        mountpoint = _validate_mountpoint(source_path.split("/_data",1)[0]+"/_data")
                        subpath = _observed_volume_subpath(document, mount, mount.get("Destination"), name, mountpoint)
                        owned = profile["build_subpath"]
                        if not subpath or _daemon_paths_overlap("/"+subpath, "/"+owned):
                            raise BackendVolumeCacheError("Active consumer aliases private group backend state")
                        continue
                    if name == profile["volume_names"][CONTROL_VOLUME_ROLE]:
                        # Control is intentionally shared by services in a Compose group.
                        continue
                    raise BackendVolumeCacheError("active consumer mounts backend cache volume")
                source = mount.get("Source")
                if source is not None:
                    source_path = _linux_bind_source(source)
                    if source_path is not None and any(
                        _daemon_paths_overlap(source_path, mountpoint)
                        for mountpoint in mountpoints
                    ):
                        raise BackendVolumeCacheError(
                            "active consumer bind aliases backend cache volume"
                        )
            elif mount_type == "bind":
                source = _linux_bind_source(mount.get("Source"))
                if source is not None and any(
                    _daemon_paths_overlap(source, mountpoint)
                    for mountpoint in mountpoints
                ):
                    raise BackendVolumeCacheError(
                        "active consumer bind aliases backend cache volume"
                    )
            elif mount_type not in {"tmpfs", "npipe", "cluster", "image"}:
                raise BackendVolumeCacheError(
                    "active consumer mount type is unsupported"
                )
        if profile.get("shared_packages") is True:
            if any(
                mount.get("Type") == "volume"
                and mount.get("Name") == package_volume
                for mount in mounts
            ):
                if shared_mountpoint is None:
                    raise BackendVolumeCacheError("shared package volume mountpoint is not available")
                _assert_shared_package_mounts(
                    document, config, labels, mounts, profile, shared_mountpoint
                )


def _inspect_volume_documents(
    docker: Callable[..., Any], profile: Mapping[str, Any]
) -> tuple[dict[str, dict[str, Any]], tuple[str, ...]]:
    documents: dict[str, dict[str, Any]] = {}
    missing: list[str] = []
    for role in VOLUME_ROLES:
        name = profile["volume_names"][role]
        try:
            raw = docker("volume", "inspect", name)
        except VolumeNotFound:
            missing.append(role)
            continue
        documents[role] = _normal_volume_document(raw, name)
    return documents, tuple(missing)


def inspect_volume_pair(
    docker: Callable[..., Any], profile: Mapping[str, Any]
) -> dict[str, dict[str, Any]]:
    """Inspect the exact volume set; absence is never silently migrated."""

    documents, missing = _inspect_volume_documents(docker, profile)
    if missing and documents:
        raise BackendVolumeCacheError("backend cache has a partial volume set")
    if missing:
        return {}
    return _validate_volume_documents(documents, profile)


def _create_volume(docker: Callable[..., Any], profile: Mapping[str, Any], role: str) -> None:
    if role == CONTROL_VOLUME_ROLE or (role == BUILD_VOLUME_ROLE and profile.get("group_volume")):
        raise BackendVolumeCacheError(
            "shared control volume must be created and labeled by Docker bootstrap"
        )
    name = profile["volume_names"][role]
    args: list[str] = ["volume", "create", "--driver", VOLUME_DRIVER]
    for key, value in volume_labels(profile, role).items():
        args.extend(("--label", f"{key}={value}"))
    # Deliberately no --opt/--mount/device argument: local named volume must
    # remain in the Docker Engine VM, never point at a Windows bind.
    args.append(name)
    result = docker(*args)
    if isinstance(result, str) and result.strip() and result.strip() != name:
        raise BackendVolumeCacheError("Docker created a different backend cache volume")


def ensure_volume_pair(
    docker: Callable[..., Any],
    profile: Mapping[str, Any],
    *,
    active_consumers: Iterable[Mapping[str, Any]]
    | Callable[[], Iterable[Mapping[str, Any]]] = (),
) -> dict[str, dict[str, Any]]:
    """Create only a completely missing exact pair and return its inspect docs."""

    if callable(active_consumers):
        consumer_snapshot = lambda: _active_consumer_snapshot(active_consumers)
    else:
        fixed_consumers = _active_consumer_snapshot(active_consumers)
        consumer_snapshot = lambda: fixed_consumers
    initial_consumers = consumer_snapshot()
    documents, missing = _inspect_volume_documents(docker, profile)
    if CONTROL_VOLUME_ROLE in missing:
        raise BackendVolumeCacheError(
            "shared control volume is missing; run the selected Compose-group bootstrap"
        )
    existing = (
        _validate_volume_documents(documents, profile)
        if not missing
        else None
    )
    checked_profile = dict(profile)
    if existing:
        checked_profile["volume_documents"] = existing
    elif documents:
        checked_profile["volume_documents"] = {
            role: _validate_volume_document(documents[role], profile, role)
            for role in documents
        }
    _assert_no_active_consumers(checked_profile, initial_consumers)
    if existing:
        _assert_no_active_consumers(checked_profile, consumer_snapshot())
        return existing
    for role in (BUILD_VOLUME_ROLE, PACKAGE_VOLUME_ROLE):
        if role in missing:
            _create_volume(docker, profile, role)
    created = _validate_volume_documents(inspect_volume_pair(docker, profile), profile)
    checked_profile["volume_documents"] = created
    _assert_no_active_consumers(checked_profile, consumer_snapshot())
    return created


def _validate_marker(marker: Any, profile: Mapping[str, Any], role: str) -> None:
    if not isinstance(marker, Mapping):
        raise BackendVolumeCacheError("maintenance receipt has no owner marker")
    if role == CONTROL_VOLUME_ROLE:
        expected = {
            "schema": "fullmag.docker-toolchain-control-owner.v1",
            "state": "owned",
            "role": CONTROL_VOLUME_ROLE,
            "volume_name": profile["volume_names"][role],
            "mount": CONTROL_TARGET,
            "namespace": CONTROL_BACKEND_TARGET,
        }
        if any(marker.get(key) != value for key, value in expected.items()):
            raise BackendVolumeCacheError("shared control owner marker is foreign or incomplete")
        return
    expected = {
        "schema": OWNER_SCHEMA,
        "state": "owned",
        "unit_key": profile["unit_key"],
        "owner_id": profile["owner_id"],
        "role": role,
        "volume_name": profile["volume_names"][role],
        "uid": 65532,
        "gid": 65532,
    }
    if any(marker.get(key) != value for key, value in expected.items()):
        raise BackendVolumeCacheError("maintenance owner marker is foreign or incomplete")


def _validate_maintenance_receipt(
    receipt: Mapping[str, Any], profile: Mapping[str, Any]
) -> dict[str, Any]:
    if not isinstance(receipt, Mapping):
        raise BackendVolumeCacheError("maintenance receipt is not an object")
    required = {
        "schema", "profile", "state", "project_id", "cache_key",
        "unit_key", "owner_id", "cargo_profile", "runtime_image_id",
        "toolchain_image_id", "volume_names", "markers", "probe",
    }
    if not required.issubset(receipt):
        raise BackendVolumeCacheError("maintenance receipt is incomplete")
    if (receipt["schema"] != MAINTENANCE_RECEIPT_SCHEMA
            or receipt["profile"] != PROFILE
            or receipt["state"] != "ready"):
        raise BackendVolumeCacheError("maintenance receipt schema/state mismatch")
    if (receipt["project_id"] != profile["project_id"]
            or receipt["cache_key"] != profile["cache_key"]
            or receipt["cargo_profile"] != profile["cargo_profile"]):
        raise BackendVolumeCacheError("maintenance receipt cache identity mismatch")
    if (receipt["runtime_image_id"] != profile["runtime_image_id"]
            or receipt["toolchain_image_id"] != profile["toolchain_image_id"]):
        raise BackendVolumeCacheError("maintenance receipt image identity mismatch")
    if receipt["unit_key"] != profile["unit_key"] or receipt["owner_id"] != profile["owner_id"]:
        raise BackendVolumeCacheError("maintenance receipt owner identity mismatch")
    if receipt["volume_names"] != profile["volume_names"]:
        raise BackendVolumeCacheError("maintenance receipt volume pair mismatch")
    markers = receipt["markers"]
    if not isinstance(markers, Mapping) or set(markers) != set(VOLUME_ROLES):
        raise BackendVolumeCacheError("maintenance receipt has an incomplete marker set")
    for role in VOLUME_ROLES:
        _validate_marker(markers[role], profile, role)
    probe = receipt["probe"]
    if (not isinstance(probe, Mapping)
            or probe.get("schema") != PROBE_SCHEMA
            or probe.get("state") != "passed"
            or probe.get("owner_uid") != 65532
            or probe.get("owner_gid") != 65532):
        raise BackendVolumeCacheError("maintenance readback probe did not pass")
    probes = probe.get("volumes")
    if not isinstance(probes, Mapping) or set(probes) != set(VOLUME_ROLES):
        raise BackendVolumeCacheError("maintenance probe has an incomplete volume set")
    for role in VOLUME_ROLES:
        result = probes[role]
        if not isinstance(result, Mapping) or any(
            result.get(name) is not True
            for name in ("regular_marker", "writable", "readonly_reopen", "no_reparse")
        ):
            raise BackendVolumeCacheError("maintenance probe did not prove the owned volume")
    return dict(receipt)


def validate(
    profile: Mapping[str, Any],
    volume_documents: Mapping[str, Any] | None,
    maintenance_receipt: Mapping[str, Any],
    active_consumers: Iterable[Mapping[str, Any]]
    | Callable[[], Iterable[Mapping[str, Any]]] = (),
    *,
    receipt_path: str | os.PathLike[str] | None = None,
) -> dict[str, Any]:
    """Admit exact inspected volumes and a fixed maintenance probe receipt."""

    if profile.get("schema") != SCHEMA or profile.get("profile") != PROFILE:
        raise BackendVolumeCacheError("unsupported backend volume cache profile")
    documents = (profile.get("volume_documents")
                 if volume_documents is None else volume_documents)
    if not isinstance(documents, Mapping):
        raise BackendVolumeCacheError("backend volume cache has no host volume receipt")
    inspected = _validate_volume_documents(documents, profile)
    checked_profile = dict(profile)
    checked_profile["volume_documents"] = inspected
    _assert_no_active_consumers(
        checked_profile, _active_consumer_snapshot(active_consumers)
    )
    maintenance = _validate_maintenance_receipt(maintenance_receipt, profile)
    path = Path(receipt_path or profile["receipt_path"])
    expected_path = Path(RECEIPT_TARGET)
    if path != expected_path or profile.get("receipt_storage") != "docker-named-volume":
        raise BackendVolumeCacheError(
            "backend cache receipt must use the canonical control-volume path"
        )
    receipt = {
        "schema": SCHEMA,
        "profile": PROFILE,
        "state": "ready",
        "project_id": profile["project_id"],
        "worktree_id": profile["worktree_id"],
        "cache_key": profile["cache_key"],
        "unit_key": profile["unit_key"],
        "owner_id": profile["owner_id"],
        "cargo_profile": profile["cargo_profile"],
        "runtime_image_id": profile["runtime_image_id"],
        "toolchain_image_id": profile["toolchain_image_id"],
        "volume_names": dict(profile["volume_names"]),
        "mounts": list(profile["mounts"]),
        "package_root": PACKAGE_TARGET,
        "build_root": BUILD_TARGET,
        "control_root": CONTROL_TARGET,
        "volume_documents": inspected,
        "maintenance_receipt": maintenance,
        "receipt_path": RECEIPT_TARGET,
        "receipt_storage": "docker-named-volume",
        "host_receipt_path": None,
    }
    if profile.get("prepared_group_owner") is not None:
        receipt["source_project_id"] = profile["source_project_id"]
        receipt["prepared_group_owner"] = _validated_prepared_group_owner(profile)
    result = dict(profile)
    result.update({
        "state": "ready",
        "volume_documents": inspected,
        "maintenance_receipt": maintenance,
        "receipt_path": RECEIPT_TARGET,
        "receipt_storage": "docker-named-volume",
        "host_receipt_path": None,
        "receipt": receipt,
    })
    result["overlay"] = overlay(result)
    result["maintenance_overlay"] = maintenance_overlay(result)
    return result


def overlay(profile: Mapping[str, Any]) -> dict[str, Any]:
    """Render the runtime overlay containing only backend and named volumes."""

    if profile.get("schema") != SCHEMA or profile.get("profile") != PROFILE:
        raise BackendVolumeCacheError("unsupported backend volume cache profile")
    document = {
        "volumes": _volume_declarations(profile),
        "services": {
            BACKEND_SERVICE: {
                "labels": _container_labels(profile),
                "environment": dict(profile.get("environment") or _cache_environment(profile)),
                "volumes": _mount_specs(profile),
            },
        },
    }
    validate_overlay(document, profile)
    return document


def maintenance_overlay(profile: Mapping[str, Any]) -> dict[str, Any]:
    """Render the one-shot maintenance service as a separate overlay."""

    if profile.get("schema") != SCHEMA or profile.get("profile") != PROFILE:
        raise BackendVolumeCacheError("unsupported backend volume cache profile")
    document = {
        "volumes": _volume_declarations(profile),
        "services": {MAINTENANCE_SERVICE: _maintenance_service(profile)},
    }
    validate_maintenance_overlay(document, profile)
    return document


def _validate_volume_declarations(
    volumes: Any, profile: Mapping[str, Any]
) -> None:
    if not isinstance(volumes, Mapping) or set(volumes) != {
        COMPOSE_BUILD_VOLUME, COMPOSE_PACKAGE_VOLUME, COMPOSE_CONTROL_VOLUME
    }:
        raise BackendVolumeCacheError("volume cache overlay has an incomplete volume declaration")
    for key, role in ((COMPOSE_BUILD_VOLUME, BUILD_VOLUME_ROLE),
                      (COMPOSE_PACKAGE_VOLUME, PACKAGE_VOLUME_ROLE),
                      (COMPOSE_CONTROL_VOLUME, CONTROL_VOLUME_ROLE)):
        declaration = volumes[key]
        if (not isinstance(declaration, Mapping)
                or declaration.get("name") != profile["volume_names"][role]
                or declaration.get("external") is not True
                or any(name in declaration for name in ("driver", "driver_opts", "device"))):
            raise BackendVolumeCacheError("volume cache overlay volume declaration is unsafe")


def _validate_service_labels(service: Mapping[str, Any], profile: Mapping[str, Any]) -> None:
    labels = service.get("labels")
    if not isinstance(labels, Mapping):
        raise BackendVolumeCacheError("volume cache service labels are missing")
    expected = _container_labels(profile)
    for key, value in expected.items():
        if labels.get(key) != value:
            raise BackendVolumeCacheError(f"volume cache service label mismatch: {key}")
    if any(key.startswith(_LABEL_PREFIX) and key not in expected for key in labels):
        raise BackendVolumeCacheError("volume cache service has an unexpected identity label")


def validate_overlay(document: Mapping[str, Any], profile: Mapping[str, Any]) -> None:
    """Validate the runtime overlay without creating a maintenance service."""

    _validated_prepared_group_owner(profile)
    services = document.get("services")
    if not isinstance(services, Mapping) or set(services) != {BACKEND_SERVICE}:
        raise BackendVolumeCacheError("volume cache overlay has unexpected services")
    _validate_volume_declarations(document.get("volumes"), profile)
    backend = services[BACKEND_SERVICE]
    if not isinstance(backend, Mapping):
        raise BackendVolumeCacheError("volume cache backend service is malformed")
    _validate_service_labels(backend, profile)
    if backend.get("volumes") != _mount_specs(profile):
        raise BackendVolumeCacheError("volume cache backend mounts are not exact")
    environment = backend.get("environment")
    if not isinstance(environment, Mapping):
        raise BackendVolumeCacheError("volume cache backend environment is missing")
    for key, value in _cache_environment(profile).items():
        if environment.get(key) != value:
            raise BackendVolumeCacheError(f"volume cache environment mismatch: {key}")


def validate_maintenance_overlay(document: Mapping[str, Any], profile: Mapping[str, Any]) -> None:
    """Validate the separate privileged-but-bounded maintenance overlay."""

    _validated_prepared_group_owner(profile)
    services = document.get("services")
    if not isinstance(services, Mapping) or set(services) != {MAINTENANCE_SERVICE}:
        raise BackendVolumeCacheError("maintenance overlay has unexpected services")
    _validate_volume_declarations(document.get("volumes"), profile)
    maintenance = services[MAINTENANCE_SERVICE]
    if not isinstance(maintenance, Mapping):
        raise BackendVolumeCacheError("volume cache maintenance service is malformed")
    _validate_service_labels(maintenance, profile)
    maintenance_environment = maintenance.get("environment")
    if not isinstance(maintenance_environment, Mapping):
        raise BackendVolumeCacheError("volume cache maintenance environment is missing")
    expected_maintenance = {
        "FULLMAG_BACKEND_CACHE_MAINTENANCE_PROFILE": MAINTENANCE_PROFILE,
        "FULLMAG_BACKEND_CACHE_MAINTENANCE_ACTION": "ensure",
        "FULLMAG_BACKEND_CACHE_OWNER_UID": "65532",
        "FULLMAG_BACKEND_CACHE_OWNER_GID": "65532",
    }
    for key, value in expected_maintenance.items():
        if maintenance_environment.get(key) != value:
            raise BackendVolumeCacheError(f"maintenance environment mismatch: {key}")
    if (maintenance.get("image") != profile["runtime_image_id"]
            or maintenance.get("pull_policy") != "never"
            or maintenance.get("restart") != "no"):
        raise BackendVolumeCacheError("volume cache maintenance image policy changed")
    maintenance_pid = maintenance.get("pid")
    if (maintenance.get("read_only") is not True
            or maintenance.get("privileged") is not False
            or maintenance.get("network_mode") != "none"
            or maintenance.get("user") != "0:0"
            or maintenance.get("cap_drop") != ["ALL"]
            or maintenance.get("cap_add") != ["CHOWN", "DAC_OVERRIDE"]
            or maintenance.get("security_opt") != ["no-new-privileges:true"]
            or "gpus" in maintenance
            or (isinstance(maintenance_pid, str)
                and maintenance_pid in {"host", "container"})):
        raise BackendVolumeCacheError("volume cache maintenance isolation changed")
    if maintenance.get("volumes") != _maintenance_mount_specs(profile):
        raise BackendVolumeCacheError("volume cache maintenance mounts are not exact")
    if maintenance.get("entrypoint") != list(MAINTENANCE_ENTRYPOINT) or maintenance.get("command") != ["ensure"]:
        raise BackendVolumeCacheError("volume cache maintenance entrypoint changed")
    for key, value in _cache_environment(profile).items():
        if maintenance_environment.get(key) != value:
            raise BackendVolumeCacheError(f"maintenance environment mismatch: {key}")


def _declared_volume_subpath(
    document: Mapping[str, Any], mount: Mapping[str, Any], target: str
) -> tuple[bool, str | None]:
    """Read an explicit subpath, correlating HostConfig to the inspected mount."""

    values: list[str] = []

    def collect(value: Any) -> None:
        if value is None:
            return
        if not isinstance(value, str):
            raise BackendVolumeCacheError("control mount subpath is malformed")
        values.append(value)

    for key in ("SubPath", "Subpath", "subpath"):
        if key in mount:
            collect(mount.get(key))
    for key in ("VolumeOptions", "volume_options", "volume"):
        options = mount.get(key)
        if isinstance(options, Mapping):
            for subpath_key in ("SubPath", "Subpath", "subpath"):
                if subpath_key in options:
                    collect(options.get(subpath_key))

    host_config = document.get("HostConfig")
    host_mounts = host_config.get("Mounts") if isinstance(host_config, Mapping) else None
    if host_mounts is not None and not isinstance(host_mounts, list):
        raise BackendVolumeCacheError("backend container host mount inventory is malformed")
    if isinstance(host_mounts, list):
        matches = [
            item for item in host_mounts
            if isinstance(item, Mapping) and item.get("Target") == target
        ]
        if len(matches) > 1:
            raise BackendVolumeCacheError("control mount has ambiguous HostConfig entries")
        if matches:
            host_mount = matches[0]
            if (host_mount.get("Type") != "volume"
                    or host_mount.get("Source") != mount.get("Name", mount.get("name"))):
                raise BackendVolumeCacheError("control mount HostConfig identity differs")
            options = host_mount.get("VolumeOptions")
            if options is not None and not isinstance(options, Mapping):
                raise BackendVolumeCacheError("control mount HostConfig options are malformed")
            if isinstance(options, Mapping):
                for key in ("Subpath", "SubPath", "subpath"):
                    if key in options:
                        collect(options.get(key))

    if not values:
        return False, None
    if any(value != values[0] for value in values[1:]):
        raise BackendVolumeCacheError("control mount subpath observations disagree")
    return True, values[0]


def _validate_control_mount_subpath(
    document: Mapping[str, Any],
    mount: Mapping[str, Any],
    target: str,
    expected_name: str,
    expected_subpath: str,
    volume_documents: Any,
) -> None:
    if mount.get("Name", mount.get("name")) != expected_name:
        raise BackendVolumeCacheError("backend control mount volume identity changed")
    explicit, observed = _declared_volume_subpath(document, mount, target)
    if explicit and observed != expected_subpath:
        raise BackendVolumeCacheError("backend control mount subpath changed")

    root_mountpoint = None
    control_volume = (
        volume_documents.get(CONTROL_VOLUME_ROLE)
        if isinstance(volume_documents, Mapping) else None
    )
    if isinstance(control_volume, Mapping):
        if control_volume.get("Name") != expected_name:
            raise BackendVolumeCacheError("backend control volume receipt name changed")
        root_mountpoint = _validate_mountpoint(control_volume.get("Mountpoint"))

    source = mount.get("Source", mount.get("source"))
    if source is not None and not isinstance(source, str):
        raise BackendVolumeCacheError("backend control mount source is malformed")
    if root_mountpoint is not None and source:
        normalized_source = posixpath.normpath(source)
        expected_root = posixpath.normpath(root_mountpoint)
        expected_source = posixpath.normpath(
            posixpath.join(root_mountpoint, expected_subpath)
            if expected_subpath else root_mountpoint
        )
        if normalized_source not in {expected_root, expected_source}:
            raise BackendVolumeCacheError("backend control mount source does not match its volume subpath")

    if explicit:
        return
    if root_mountpoint is None or not source:
        raise BackendVolumeCacheError("backend control mount subpath is not provable")
    expected_source = posixpath.normpath(
        posixpath.join(root_mountpoint, expected_subpath)
        if expected_subpath else root_mountpoint
    )
    if posixpath.normpath(source) != expected_source:
        raise BackendVolumeCacheError("backend control mount source does not prove its exact subpath")


def _validate_shared_mount_subpath(
    document: Mapping[str, Any],
    mount: Mapping[str, Any],
    target: str,
    profile: Mapping[str, Any],
    expected_subpath: str,
    volume_documents: Any,
) -> None:
    if not isinstance(volume_documents, Mapping):
        raise BackendVolumeCacheError("shared package volume receipt is missing")
    package_volume = volume_documents.get(PACKAGE_VOLUME_ROLE)
    if not isinstance(package_volume, Mapping):
        raise BackendVolumeCacheError("shared package volume receipt is malformed")
    expected_name = profile["volume_names"][PACKAGE_VOLUME_ROLE]
    if package_volume.get("Name") != expected_name:
        raise BackendVolumeCacheError("shared package volume receipt name changed")
    mountpoint = _validate_mountpoint(package_volume.get("Mountpoint"))
    observed = _observed_volume_subpath(
        document, mount, target, expected_name, mountpoint
    )
    if observed != expected_subpath:
        raise BackendVolumeCacheError("backend shared package mount subpath changed")


def validate_container(document: Mapping[str, Any], profile: Mapping[str, Any]) -> dict[str, Any]:
    """Fail closed unless the backend owns exactly the three named volume mounts."""

    if profile.get("schema") != SCHEMA or profile.get("state") != "ready":
        raise BackendVolumeCacheError("backend volume cache profile is not ready")
    _validated_prepared_group_owner(profile)
    config = document.get("Config")
    if not isinstance(config, Mapping):
        raise BackendVolumeCacheError("backend container has no config")
    if config.get("User") not in {"65532", "65532:65532"}:
        raise BackendVolumeCacheError("backend container is not unprivileged")
    host_config = document.get("HostConfig")
    if not isinstance(host_config, Mapping):
        raise BackendVolumeCacheError("backend container has no host isolation inventory")
    network_mode = host_config.get("NetworkMode")
    pid_mode = host_config.get("PidMode")
    if (host_config.get("ReadonlyRootfs") is not True
        or host_config.get("Privileged") is not False
        or network_mode == "host"
        or pid_mode == "host"
        or (isinstance(network_mode, str) and network_mode.startswith("container:"))
        or (isinstance(pid_mode, str) and pid_mode.startswith("container:"))
    ):
        raise BackendVolumeCacheError("backend container isolation changed")
    env = {}
    for value in config.get("Env", []):
        if isinstance(value, str) and "=" in value:
            key, item = value.split("=", 1)
            env[key] = item
    for key, value in _cache_environment(profile).items():
        if env.get(key) != value:
            raise BackendVolumeCacheError(f"backend container cache environment mismatch: {key}")
    control_namespace = _validated_control_namespace(profile.get("control_namespace", ""))
    observed_namespace = env.get("FULLMAG_CONTROL_NAMESPACE")
    if ((control_namespace and observed_namespace != control_namespace)
            or (observed_namespace not in {None, ""} and observed_namespace != control_namespace)):
        raise BackendVolumeCacheError("backend container control namespace differs from its cache profile")
    labels = config.get("Labels")
    if not isinstance(labels, Mapping):
        raise BackendVolumeCacheError("backend container has no cache labels")
    expected_labels = _container_labels(profile)
    for key, value in expected_labels.items():
        if labels.get(key) != value:
            raise BackendVolumeCacheError(f"backend container label mismatch: {key}")
    if any(key.startswith(_LABEL_PREFIX) and key not in expected_labels for key in labels):
        raise BackendVolumeCacheError("backend container has an unexpected identity label")
    mounts = document.get("Mounts")
    if not isinstance(mounts, list):
        raise BackendVolumeCacheError("backend container has no mount inventory")
    binds = host_config.get("Binds")
    if binds is not None and not isinstance(binds, list):
        raise BackendVolumeCacheError("backend container bind inventory is malformed")
    if isinstance(binds, list) and any(
        isinstance(item, str)
        and any(socket_path in item.split(":", 1)[0] for socket_path in ("/var/run/docker.sock", "/run/docker.sock"))
        for item in binds
    ):
        raise BackendVolumeCacheError("backend container exposes the Docker socket")
    expected = {
        BUILD_TARGET: profile["volume_names"][BUILD_VOLUME_ROLE],
        PACKAGE_TARGET: profile["volume_names"][PACKAGE_VOLUME_ROLE],
        CONTROL_TARGET: profile["volume_names"][CONTROL_VOLUME_ROLE],
    }
    if profile.get("shared_packages") is True:
        expected[SHARED_BACKEND_TARGET] = profile["volume_names"][PACKAGE_VOLUME_ROLE]
    matching: dict[str, Mapping[str, Any]] = {}
    for mount in mounts:
        if not isinstance(mount, Mapping):
            raise BackendVolumeCacheError("backend container mount inventory is malformed")
        target = mount.get("Destination", mount.get("destination"))
        source = mount.get("Source", mount.get("source"))
        if (target in {"/var/run/docker.sock", "/run/docker.sock"}
                or source in {"/var/run/docker.sock", "/run/docker.sock"}):
            raise BackendVolumeCacheError("backend container exposes the Docker socket")
        if target not in expected:
            continue
        if target in matching:
            raise BackendVolumeCacheError("backend container has duplicate cache mount")
        if (mount.get("Type", mount.get("type")) != "volume"
                or mount.get("Name", mount.get("name")) != expected[target]
                or mount.get("RW", True) is False
                or mount.get("read_only") is True):
            raise BackendVolumeCacheError("backend container cache mount identity changed")
        matching[target] = mount
    if set(matching) != set(expected):
        raise BackendVolumeCacheError("backend container is missing a cache volume mount")
    raw_volume_documents = profile.get("volume_documents")
    if raw_volume_documents is not None and not isinstance(raw_volume_documents, Mapping):
        raise BackendVolumeCacheError("backend cache volume inventory is malformed")
    volume_documents = (
        _validate_volume_documents(raw_volume_documents, profile)
        if isinstance(raw_volume_documents, Mapping) else None
    )
    _validate_control_mount_subpath(
        document,
        matching[CONTROL_TARGET],
        CONTROL_TARGET,
        profile["volume_names"][CONTROL_VOLUME_ROLE],
        _control_namespace_subpath(control_namespace),
        volume_documents,
    )
    if profile.get("group_volume"):
        _validate_control_mount_subpath(document, matching[BUILD_TARGET], BUILD_TARGET,
            profile["volume_names"][BUILD_VOLUME_ROLE], profile["build_subpath"], volume_documents)
    if profile.get("shared_packages") is True:
        package_subpath = shared_group(str(profile["unit_key"]))
        _validate_shared_mount_subpath(
            document, matching[PACKAGE_TARGET], PACKAGE_TARGET, profile,
            package_subpath, volume_documents,
        )
        _validate_shared_mount_subpath(
            document, matching[SHARED_BACKEND_TARGET], SHARED_BACKEND_TARGET,
            profile, "", volume_documents,
        )
    return {
        "schema": SCHEMA,
        "state": "attested",
        "unit_key": profile["unit_key"],
        "volume_names": dict(profile["volume_names"]),
        "targets": {
            BUILD_VOLUME_ROLE: BUILD_TARGET,
            PACKAGE_VOLUME_ROLE: PACKAGE_TARGET,
            CONTROL_VOLUME_ROLE: CONTROL_TARGET,
            **({"shared_backend": SHARED_BACKEND_TARGET}
               if profile.get("shared_packages") is True else {}),
        },
    }
