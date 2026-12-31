"""Read-only Podman evidence for cache retirement on a local Docker-compatible socket."""
from __future__ import annotations

import json
import os
import re

import docker_build_control as builds
from docker_engine_inventory import current_engine


class InspectFailed(RuntimeError):
    """The CLI could not inspect all requested IDs, e.g. after helper exit."""


def selected():
    binding = current_engine()
    if binding is not None:
        return binding.engine == "podman"
    return os.environ.get("FULLMAG_CONTAINER_ENGINE") == "podman"


def _inspect(ids):
    binding = current_engine()
    if binding is not None:
        binding.recheck()
        command = binding.native_argv("container", "inspect", *ids)
    else:
        endpoint = os.environ.get("DOCKER_HOST", "")
        if (os.name != "posix" or os.environ.get("DOCKER_CONTEXT")
                or not re.fullmatch(r"unix:///[a-zA-Z0-9._/-]+", endpoint)):
            raise ValueError("Podman retirement requires one explicit local DOCKER_HOST and no Docker context")
        components = json.loads(builds.docker_capture("version", "--format", "{{json .Server.Components}}").stdout)
        if not any(item.get("Name") == "Podman Engine" and re.fullmatch(r"6\.[1-9]\d*\.\d+", item.get("Version", ""))
                   for item in components):
            raise ValueError("Podman retirement requires Podman 6.1+ with native volume subpaths")
        command = ["podman", "--remote", "--url", endpoint, "container", "inspect", *ids]
    result = builds.bounded_capture(command, timeout=60)
    if binding is not None:
        binding.recheck()
    if result.returncode:
        raise InspectFailed("Native Podman inspect failed")
    rows = json.loads(result.stdout)
    if not isinstance(rows, list) or len(rows) != len(ids) or {row["Id"] for row in rows} != set(ids):
        raise ValueError("Podman inventory changed during inspection")
    return {row["Id"]: row for row in rows}


def _volumes(row):
    mounts = row["Mounts"]
    if not isinstance(mounts, list):
        raise ValueError("Missing Podman mount inventory")
    volumes = [m for m in mounts if m["Type"] == "volume"]
    indexed = {m["Destination"]: m for m in volumes}
    if len(indexed) != len(volumes):
        raise ValueError("Ambiguous Podman volume destinations")
    return indexed


def attest_mounts(documents):
    """Docker compatibility inspect omits SubPath and reports the volume root as Source."""
    from docker_backend_volume_cache import _declared_volume_subpath

    native = _inspect([row["Id"] for row in documents])
    for row in documents:
        peer = native[row["Id"]]
        mounts, actual = _volumes(row), _volumes(peer)
        if mounts.keys() != actual.keys():
            raise ValueError("Podman volume inventories differ")
        for target, mount in mounts.items():
            other = actual[target]
            if (any(mount[k] != other[k] for k in ("Name", "Source", "RW"))
                    or not isinstance(other["RW"], bool)):
                raise ValueError("Podman volume identity differs")
            explicit, path = _declared_volume_subpath(row, mount, target)
            subpath = other.get("SubPath", "")
            if not isinstance(subpath, str) or (explicit and path != subpath):
                raise ValueError("Podman volume subpaths disagree")
            mount["SubPath"] = subpath
    return native


def verify_helper(row, image, namespace):
    """Keep the original helper ID, immutable image and exact mount set pinned."""
    peer = attest_mounts([row])[row["Id"]]
    [installed] = json.loads(builds.docker_capture("image", "inspect", image).stdout)
    if (not re.fullmatch(r"sha256:[0-9a-f]{64}", installed["Id"])
            or row["Image"] != installed["Id"]
            or "sha256:" + peer["Image"].removeprefix("sha256:") != installed["Id"]):
        raise ValueError("Podman control image ID differs")
    if "@" in image:
        digest = image.split("@")[1]
        observed = row["Config"]["Image"]
        if (observed != peer["ImageName"] or observed not in installed["RepoDigests"]
                or not observed.endswith("@" + digest) or peer["ImageDigest"] != digest):
            raise ValueError("Podman control image digest differs")
    elif image != installed["Id"]:
        raise ValueError("Podman local image ID differs")
    if (row["Name"] != "/" + peer["Name"] or peer["State"]["Pid"] != row["State"]["Pid"]
            or any(peer["Config"].get(k) != row["Config"].get(k) for k in ("Cmd", "User", "Entrypoint"))
            or peer["State"]["Running"] is not True or peer["EffectiveCaps"] not in (None, [])
            or len(peer["Mounts"]) != len(row["Mounts"])):
        raise ValueError("Podman control helper identity or privileges differ")
    for doc in (row, peer):
        host = doc["HostConfig"]
        binds = host["Binds"]
        expected = {m["Name"] + ":" + m["Destination"] for m in row["Mounts"]}
        if (host["ReadonlyRootfs"] is not True or host["Privileged"] is not False
                or host["NetworkMode"] != "none" or "no-new-privileges" not in host["SecurityOpt"]
                or host.get("Tmpfs") or host.get("Mounts") or not isinstance(binds, list)
                or len(binds) != len(expected) or {b.rsplit(":", 1)[0] for b in binds} != expected):
            raise ValueError("Unexpected Podman helper configuration")
    for mount in row["Mounts"]:
        if mount["SubPath"] != (namespace if mount["Destination"] == "/control" else ""):
            raise ValueError("Podman helper namespace differs")
