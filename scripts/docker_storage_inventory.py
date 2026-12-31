"""Inspect storage via existing, attested Fullmag DEV services. Never initialize storage."""
from __future__ import annotations

import argparse
import json
from pathlib import Path
import re
import subprocess
import sys

from bootstrap_docker_toolchain import CONTROL_VOLUME_PREFIX, control_volume_name
from docker_build_control import bounded_capture
from docker_compose_identity import compose_source_identity
from docker_engine_inventory import EngineError, engine_scope, inspect_consumers
from docker_named_volume_safety import validate_local_named_volume
import docker_disk_budget as disk
import docker_storage_layers as layers
import docker_shared_build_storage as shared
import fullmag_storage as storage

GUEST = Path(__file__).resolve().parents[1] / "docker/all-in-one"
CONTROL = "/opt/fullmag/control"
TARGETS = {"packages": shared.SHARED_BACKEND_TARGET, "control": CONTROL,
           "cargo": shared.SHARED_CARGO_TARGET, "pnpm": shared.SHARED_PNPM_TARGET}
SCOPES = ("packages", "all", "control", "cargo", "pnpm", "layers", "builder")


def _registered(main):
    identities = {}
    for item in storage.worktree_records(main):
        source = Path(item["worktree"])
        if not source.is_absolute() or not source.is_dir():
            continue
        try:
            identity = compose_source_identity(source)
        except (OSError, ValueError, storage.StorageError):
            continue
        if identity["project_name"] in identities:
            raise EngineError("Ambiguous Compose identity")
        identities[identity["project_name"]] = identity
    return identities


def _owners(main, identities, projects):
    """Describe possible source matches without granting data ownership."""
    from docker_backend_volume_cache import private_group_key
    from docker_completed_cache_reconcile import _historical_owners
    from docker_compose_identity import worktree_project_segment

    if not projects:
        return {}
    try:
        history = _historical_owners(storage.resolve_layout(main), describe=True)
    except (OSError, ValueError, RuntimeError, subprocess.SubprocessError):
        history = {}
    owners = {(row["worktree_id"], row["source_root"]): {
        "worktree_id": row["worktree_id"], "checkout": "history-only",
        "project": "fullmag-worktree-" + worktree_project_segment(row["worktree_id"]),
        "registration": row.get("registration"),
    } for row in history.values()}
    for project, identity in identities.items():
        key = (identity["worktree_id"], identity["source_root"])
        owners[key] = dict(worktree_id=key[0], project=project, checkout="registered",
                           source_project_id=identity["project_id"],
                           registration=owners.get(key, {}).get("registration"))
    if len(owners) * len(projects) > 65536:
        return {}  # Incomplete attribution never permits a cleanup.
    return {cache: {private_group_key(cache, *key): evidence for key, evidence in owners.items()}
            for cache in projects}


def _control_users(documents):
    # A retirement helper can still hold the lease after both DEV services
    # were detached. Include any consumer, regardless of its declared role.
    users = {}
    for doc in documents:
        for volume in {m["Name"] for m in doc["Mounts"] if m["Type"] == "volume"
                       and m["Name"].startswith(CONTROL_VOLUME_PREFIX)}:
            labels = doc["Config"]["Labels"]
            service = labels.get("com.docker.compose.service")
            if service not in ("backend", "frontend", "build-control"):
                service = "other"
            users.setdefault(volume, []).append(dict(id=doc["Id"], running=doc["State"]["Running"], service=service))
    return {key: sorted(rows, key=lambda row: row["id"]) for key, rows in users.items()}


def _annotate_group(group, before, after, prior_controls=None, current_controls=None):
    group.update(deletion_approved=False, owner_evidence=None, control_consumers=[])
    if before != after:
        group.update(classification="unknown", reason="owner-changed-during-scan")
    elif not before:
        group.update(classification="unknown", reason="unresolved-owner")
    elif any(c["project"] != before["project"] for c in group["consumers"]):
        group.update(classification="unknown", reason="consumer-owner-mismatch")
    else:
        group["owner_evidence"] = before
        control = control_volume_name(before["project"])
        users = (prior_controls or {}).get(control, [])
        group["control_consumers"] = users
        if users != (current_controls or {}).get(control, []):
            group.update(classification="unknown", reason="control-consumers-changed-during-scan")
        elif users and not group["consumers"]:
            group.update(classification="unknown", reason="control-consumer-without-package")
        elif before["checkout"] == "history-only":
            group.update(classification="unknown", reason="historical-owner-needs-reconciliation")
        elif not group["consumers"]:
            group.update(classification="unknown", reason="registered-without-consumer")


def _command(binding, *args, data=None, timeout=30):
    process = bounded_capture(binding.argv(*args), data=data, timeout=timeout, maximum=8 * 1024 * 1024)
    if process.returncode:
        raise EngineError(f"Storage observation failed ({args[0]}, exit {process.returncode})")
    return process.stdout.decode("utf-8", "strict")


def volumes(binding):
    names = sorted(name for name in _command(binding, "volume", "ls", "--format", "{{.Name}}").splitlines()
                   if name.startswith("fullmag-") and re.fullmatch(r"[a-zA-Z0-9._-]+", name))
    if len(set(names)) != len(names):
        raise EngineError("Duplicate volume record")
    result = []
    for offset in range(0, len(names), 32):
        batch = names[offset:offset + 32]
        rows = json.loads(_command(binding, "volume", "inspect", *batch))
        if not isinstance(rows, list) or sorted(row["Name"] for row in rows) != batch:
            raise EngineError("Incomplete volume observations")
        result.extend(rows)
    return result


def _role(row):
    name = row["Name"]
    labels = row.get("Labels") or {}
    if name.startswith(CONTROL_VOLUME_PREFIX):
        project = labels.get("com.fullmag.toolchain.control.project")
        if (isinstance(project, str) and re.fullmatch(r"fullmag-(?:master|worktree-[a-z0-9_-]+)", project)
                and control_volume_name(project) == name):
            return "control"
    return labels.get(shared.LABEL_ROLE) if labels.get(shared.LABEL_ROLE) in shared.VOLUME_ROLES else "unknown"


def _matches_source(mount, root, subpath):
    # Docker can display the volume root even for a proven HostConfig subpath.
    # A missing explicit declaration then requires the exact effective path.
    expected = root + "/" + subpath if subpath else root
    return (mount.get("SubPath", subpath) == subpath
            and (mount.get("Source") == expected
                 or (mount.get("Source") == root and mount.get("SubPath") == subpath)))


def _checkout_matches(mount, source):
    if mount.get("Type") != "bind" or mount.get("RW") is not False:
        return False
    if mount.get("Source") == source:
        return True
    from docker_dev_host import matches_wsl_checkout_alias
    from docker_engine_inventory import current_engine

    binding = current_engine()
    return bool(binding and binding.engine == "docker" and binding.windows_desktop_id
                and matches_wsl_checkout_alias(source, mount.get("Source")))


def reader(doc, identities, name, mountpoint, role):
    """Match the registered source, exact control, package alias and complete volume view."""
    labels = doc["Config"]["Labels"]
    project = labels.get("com.docker.compose.project")
    source = identities.get(project)
    service = "frontend" if role == "pnpm" else "backend"
    if (not source or not doc["State"]["Running"] or labels.get("com.docker.compose.service") != service
            or labels.get("org.fullmag.source.worktree-id") != source["worktree_id"]
            or labels.get("org.fullmag.source.project-id") != source["project_id"] or role not in TARGETS):
        return False
    mounts = {m["Destination"]: m for m in doc["Mounts"]}
    target = TARGETS[role]
    mount, checkout, control = (mounts.get(path, {}) for path in (target, "/opt/fullmag/source", CONTROL))
    subpath = {"cargo": shared.CARGO_HOME_DIRECTORY, "pnpm": shared.PNPM_STORE_DIRECTORY}.get(role, "")
    if (len(mounts) != len(doc["Mounts"]) or not _checkout_matches(checkout, source["source_root"])
            or control.get("Name") != control_volume_name(project) or control.get("Type") != "volume"
            or mount.get("Type") != "volume" or mount.get("Name") != name
            or not _matches_source(mount, mountpoint, subpath)
            or any(t.startswith(target + "/") for t in mounts)):
        return False
    if role == "pnpm":
        private = mounts.get("/state/development", {})
        # Compose restricts both frontend mounts to the same control generation.
        path = control.get("SubPath")
        if not isinstance(path, str) or not re.fullmatch(r"(?:namespaces/[0-9a-f]{32}/)?frontend", path):
            return False
        prefix = path.removesuffix("frontend")
        return (control.get("RW") is False
                and private.get("Type") == "volume" and private.get("Name") == control["Name"]
                and private.get("RW") is True and private.get("SubPath") == prefix + "private/frontend"
                and mount.get("RW") is True and not any(
                    m.get("Name") == control["Name"] and t not in {CONTROL, "/state/development"}
                    for t, m in mounts.items()))
    namespace = control.get("SubPath", "")
    environment = doc["Config"].get("Env") or []
    if not isinstance(environment, list) or not all(isinstance(item, str) for item in environment):
        return False
    declarations = [item for item in environment if item.partition("=")[0] == "FULLMAG_CONTROL_NAMESPACE"]
    if (not isinstance(namespace, str) or namespace and not re.fullmatch(r"namespaces/[0-9a-f]{32}", namespace)
            or declarations != (["FULLMAG_CONTROL_NAMESPACE=" + namespace] if namespace else [])):
        return False
    # A namespaced backend still sees whole shared stores, never the entire
    # control volume. Do not report the latter's capacity from a partial tree.
    if role == "control" and namespace:
        return False
    if role == "packages":
        package = mounts.get(shared.PACKAGE_ROOT_TARGET, {})
        key = labels.get("com.fullmag.backend-cache.unit-key", "")
        if (not re.fullmatch("[0-9a-f]{64}", key) or mount.get("SubPath")
                or package.get("Type") != "volume" or package.get("Name") != name
                or package.get("RW") != mount["RW"]
                or not _matches_source(package, mountpoint, shared.shared_group(key))
                or any(t.startswith(shared.PACKAGE_ROOT_TARGET + "/") for t in mounts)):
            return False
    return True


def _guest(binding, doc, role, mode):
    # No docker run, helper, cp, package imports, .pyc or temporary files.
    program = (GUEST / "backend_storage_inventory.py").read_bytes()
    result = json.loads(_command(binding, "exec", "-i", doc["Id"], "python3", "-IBS", "-",
                                 TARGETS[role], role, mode, data=program, timeout=120 if mode == "deep" else 30))
    if (not isinstance(result, dict) or result.get("schema") != "fullmag.storage-measurement.v1"
            or result.get("role") != role or result.get("estimated_reclaimable_bytes") != 0
            or result.get("mode") != mode or result.get("quality") not in ("stable", "unstable")):
        raise EngineError("Invalid metadata measurement")
    sample = result.get("capacity")
    fields = ("device", "mount_namespace", "mount_id", "total_bytes", "total_inodes", "free_bytes", "free_inodes")
    if (not isinstance(sample, dict) or type(sample.get("changed_during_scan")) is not bool
            or any(type(sample.get(k)) is not int or sample[k] < 0 for k in fields)
            or sample["free_bytes"] > sample["total_bytes"] or sample["free_inodes"] > sample["total_inodes"]
            or mode == "deep" and any(type(result.get(k)) is not int or result[k] < 0
                                      for k in ("allocated_unique_bytes", "directory_bytes"))):
        raise EngineError("Invalid filesystem measurement")
    return result


def _consumers(documents, name):
    return sorted((doc["Id"], doc["State"]["Running"], doc["Config"]["Labels"].get("com.docker.compose.project"),
                   m["Destination"], m.get("SubPath", ""), m["RW"], doc.get("Image"), m["Source"])
                  for doc in documents for m in doc["Mounts"] if m.get("Name") == name)


def _package_consumers(consumers, sources, root, key):
    """Distinguish group mounts from broader access and ambiguous mount evidence."""
    attached, wider = [], []
    target = "groups/" + key
    for consumer, source in zip(consumers, sources, strict=True):
        declared = consumer["subpath"]
        if source == root:
            effective = declared
        elif source.startswith(root + "/"):
            effective = source[len(root) + 1:]
            if declared and declared != effective:
                wider.append(consumer)
                continue
        else:
            wider.append(consumer)
            continue
        if not effective or any(part in ("", ".", "..") for part in effective.split("/")):
            wider.append(consumer)
        elif effective == target or effective.startswith(target + "/"):
            attached.append(dict(consumer, subpath=effective))
        elif target.startswith(effective + "/"):
            wider.append(consumer)
    return attached, wider


def _classify(row, identities, documents, mode, binding):
    name, role = row["Name"], _role(row)
    users = _consumers(documents, name)
    result = dict(name=name, role=role, classification="unknown", reason="no-attested-live-reader",
                  consumers=[dict(id=i, running=running, project=p, target=t, subpath=s, rw=rw, image=image)
                             for i, running, p, t, s, rw, image, _ in users],
                  measurement=None, deletion_approved=False)
    try:
        root = validate_local_named_volume(row, name)
        if role in shared.VOLUME_ROLES:
            project = row["Labels"].get(shared.LABEL_PROJECT)
            shared.validate_volume_document(row, project, role)
            result["cache_project"] = project
        elif role != "control":
            result["reason"] = "unclassified-legacy-or-foreign-volume"
            return result
        live = [d for d in documents if reader(d, identities, name, root, role)]
        if not live:
            return result
        result.update(classification="active", reason="live-consumer")
        doc = next((d for d in live if d["Config"]["Labels"]["com.docker.compose.project"] == "fullmag-master"),
                   live[0])
        result["reader_id"] = doc["Id"]
        result["reader_started_at"] = doc["State"]["StartedAt"]
        measurement = _guest(binding, doc, role, mode)
        result["capacity"] = measurement.pop("capacity")
        if role == "control":
            worker = measurement.pop("automatic_maintenance", {"state": "unobserved"})
            expected = doc["Config"]["Labels"].get("com.fullmag.backend-cache.unit-key")
            if "unit_key" in worker and worker["unit_key"] != expected:
                worker = {"state": "unknown", "reason": "worker-group-mismatch"}
            result["automatic_maintenance"] = worker
        if role == "cargo":
            result["coverage"] = "home-only"
        elif role == "pnpm":
            result["coverage"] = "store-only"
        if mode == "deep":
            result["measurement"] = measurement
            if measurement["quality"] != "stable":
                result.update(classification="unknown", reason="unstable-observation")
            if role == "packages":
                sources = [user[-1] for user in users]
                for key, group in measurement["groups"].items():
                    attached, wider = _package_consumers(result["consumers"], sources, root, key)
                    group["consumers"] = attached
                    # Root visibility is normal for publishers. It prevents inferring
                    # absence but cannot establish ownership of every group.
                    group["broader_or_ambiguous_consumer_ids"] = sorted({c["id"] for c in wider})
                    group["classification"] = ("active" if any(c["running"] for c in attached)
                                               else "protected" if attached else "unknown")
                    group["reason"] = "consumer-pin" if attached else "reconcile-owner-and-generation"
    except (ValueError, KeyError, TypeError, RuntimeError, subprocess.SubprocessError, OSError) as exc:
        result.update(classification="unknown", reason="observation-failed", error=str(exc)[:240])
    return result


def diagnose_capacity(rows):
    """Report partial observations, never a global quota or writer admission.

    st_dev comparisons are local to one pinned reader and mount namespace.
    Multiple volumes in a view can overlap. Inode accounting therefore stays
    within each canonical volume scan and capacity is never added across mounts.
    """
    views = {}
    unknown = {"approved-domain-policy", "active-obligations", "image-store-capacity", "builder-capacity",
               "writable-layers", "legacy-writer-coverage", "other-projects-and-engines",
               "parent-filesystem-if-virtualized"}
    for row in rows:
        sample = row.get("capacity")
        if not sample or row["classification"] != "active" and row.get("reason") != "unstable-observation":
            unknown.add("incomplete-volume-coverage")
            continue
        key = (row["reader_id"], sample["mount_namespace"], sample["device"])
        view = views.setdefault(key, dict(reader_id=key[0], mount_namespace=key[1], device=key[2],
                                          free_bytes=sample["free_bytes"], free_inodes=sample["free_inodes"],
                                          volumes=[], roles=[]))
        for field in ("free_bytes", "free_inodes"):
            view[field] = min(view[field], sample[field])
        if sample["changed_during_scan"]:
            unknown.add("concurrent-filesystem-changes")
        if row.get("coverage") == "home-only":
            unknown.add("cargo-outside-home")
        if row.get("coverage") == "store-only":
            unknown.add("pnpm-outside-store")
        measure = row["measurement"] or {}
        stable = measure.get("quality") == "stable"
        if not stable:
            unknown.add("unique-allocation")
        view["roles"].append(row["role"])
        view["volumes"].append(dict(name=row["name"], role=row["role"],
                                    allocated_unique_bytes=measure["allocated_unique_bytes"] if stable else None,
                                    directory_bytes=measure["directory_bytes"] if stable else None))
    if not views:
        unknown.add("no-attested-filesystem")
    if len({key[:2] for key in views}) > 1:
        unknown.add("multiple-reader-views")
    for view in views.values():
        view["roles"].sort()
        view["build_floor_deficit_bytes"] = max(0, disk.MIN_FREE_BUILD_BYTES - view["free_bytes"])
        view["shortfalls"] = [label for label, low in (
            ("build-floor", view["build_floor_deficit_bytes"] > 0),
            ("journal-bytes", view["free_bytes"] < disk.JOURNAL_BYTES),
            ("journal-inodes", view["free_inodes"] < disk.JOURNAL_INODES)) if low]
    return dict(read_only=True, authorizes_writes=False, coverage="unknown", unverified=sorted(unknown),
                views=[views[key] for key in sorted(views)])


def _same_volume(first, second):
    return all(first.get(key) == second.get(key) for key in
               ("CreatedAt", "Name", "Mountpoint", "Driver", "Scope", "Labels", "Options"))


def scan_storage(binding, scope="packages", mode="fast"):
    if scope not in SCOPES or mode not in ("fast", "deep"):
        raise ValueError("Invalid inventory scope or mode")
    identities = _registered(binding.main_checkout)
    before = inspect_consumers(binding).documents
    listing = [] if scope in ("layers", "builder") else volumes(binding)
    projects = set()
    if scope in ("all", "packages") and mode == "deep":
        for row in listing:
            if _role(row) == "packages":
                project = row["Labels"].get(shared.LABEL_PROJECT)
                if isinstance(project, str):
                    projects.add(project)
    owners = _owners(binding.main_checkout, identities, projects)
    rows = [_classify(row, identities, before, mode, binding)
            for row in listing if scope == "all" or _role(row) == scope
            or row["Name"].startswith(f"fullmag-shared-{scope}-")]
    images = writable = builder = "unmeasured"
    if scope == "builder" or scope == "all" and getattr(binding, "engine", None) == "podman":
        # A store-wide size walk is opt-in. It can compete with active builders.
        builder = layers.builder(binding, mode if scope == "builder" else "fast")
    if scope == "layers" or scope == "all" and mode == "deep":
        images, writable = layers.observe(binding, _command, before, identities, mode)
    after = inspect_consumers(binding).documents
    writable = layers.recheck(writable, before, after, identities)
    fresh = {} if scope in ("layers", "builder") else {row["Name"]: row for row in volumes(binding)}
    readers = {doc["Id"]: doc for doc in after}
    current = _owners(binding.main_checkout, _registered(binding.main_checkout), projects) if projects else {}
    controls = (_control_users(before), _control_users(after)) if projects else ({}, {})
    for result in rows:
        name = result["name"]
        original = next(row for row in listing if row["Name"] == name)
        if (not _same_volume(original, fresh.get(name, {}))
                or _consumers(before, name) != _consumers(after, name)
                or ("capacity" in result and (
                    not result["reader_started_at"] or result["reader_started_at"] !=
                    readers.get(result["reader_id"], {}).get("State", {}).get("StartedAt")))):
            result.update(classification="unknown", reason="changed-during-scan")
            if "automatic_maintenance" in result:
                result["automatic_maintenance"] = {"state": "unknown", "reason": "changed-during-scan"}
        measurement = result.get("measurement")
        if not measurement:
            continue
        if result["classification"] == "unknown":
            measurement.update(quality="unstable", estimated_reclaimable_bytes=0, pinned_bytes=0,
                               unknown_bytes=measurement["allocated_unique_bytes"])
            if result["role"] == "packages":
                measurement["group_allocations"] = measurement["accounting"] = None
        if result["role"] == "packages":
            project = result["cache_project"]
            for key, group in measurement["groups"].items():
                if result["classification"] == "active":
                    _annotate_group(group, owners.get(project, {}).get(key), current.get(project, {}).get(key),
                                    *controls)
                else:
                    group.update(classification="unknown", reason=result["reason"],
                                 owner_evidence=None, deletion_approved=False)
            result["unresolved_groups"] = sorted(key for key, group in measurement["groups"].items()
                                                 if group["classification"] == "unknown")
    budget = diagnose_capacity(rows)
    budget["podman_graph_root"] = "unmeasured"
    if getattr(binding, "engine", None) == "podman":
        from docker_engine_inventory import podman_graph_capacity
        try:
            budget["podman_graph_root"] = podman_graph_capacity(binding)
        except EngineError:
            budget["podman_graph_root"] = dict(quality="unknown", reason="graph-filesystem-unavailable")
        if scope in ("builder", "all") and budget["podman_graph_root"]["quality"] == "observed":
            from podman_admission import effective_capacity
            try:
                budget["podman_after_reservations"] = effective_capacity(binding, budget["podman_graph_root"])
            except (OSError, RuntimeError, ValueError, subprocess.SubprocessError):
                budget["podman_after_reservations"] = dict(quality="unknown", reason="unverified-disk-budget")
    binding.recheck()
    return dict(schema="fullmag.storage-inventory.v1", engine=binding.to_record(),
                scope=scope, mode=mode, deletion_approved=False, volumes=rows,
                volume_list_changed=set(fresh) != {v["Name"] for v in listing},
                reader_coverage="existing-services-only", images=images, builder=builder,
                writable_layers=writable, disk_budget=budget)


# This deliberately verifies the actual bytes. It is an explicit, heavier
# measurement, never part of a fast scan or service startup.
_MEASURE = b"""
import hashlib, json
root = Path('/opt/fullmag/package')
def receipt():
    with _open_artifact(root, 'backend-build-receipt.json') as (fd, info):
        if not 0 < info.st_size <= 8 * 1024**2:
            raise PackageMetricsError("invalid receipt length")
        raw = os.pread(fd, info.st_size, 0)
        if len(raw) != info.st_size or _stamp(os.fstat(fd)) != _stamp(info):
            raise PackageMetricsError("unstable receipt")
        return raw
raw = receipt()
manifest = json.loads(raw)
result = measure_package(root, manifest)
for item in manifest['artifacts']:
    with _open_artifact(root, item['path']) as (fd, info):
        digest = hashlib.sha256()
        while chunk := os.read(fd, 1024**2):
            digest.update(chunk)
        if digest.hexdigest() != item['sha256'] or _stamp(os.fstat(fd)) != _stamp(info):
            raise PackageMetricsError("unstable payload")
if raw != receipt() or measure_package(root, manifest) != result:
    raise PackageMetricsError("package changed")
result['receipt_sha256'] = hashlib.sha256(raw).hexdigest()
result['qualification'] = 'NOT VERIFIED'
print(json.dumps(result))
"""


def measure_current(binding, project):
    identities = _registered(binding.main_checkout)
    before = inspect_consumers(binding).documents
    readers = []
    for row in volumes(binding):
        if _role(row) != "packages":
            continue
        shared.validate_volume_document(row, row["Labels"].get(shared.LABEL_PROJECT), "packages")
        for doc in before:
            if (doc["Config"]["Labels"].get("com.docker.compose.project") == project
                    and reader(doc, identities, row["Name"], row["Mountpoint"], "packages")):
                readers.append((doc, row))
    if len(readers) != 1:
        raise EngineError("Measurement requires one exact managed backend for this Compose project")
    doc, volume = readers[0]
    name = volume["Name"]
    program = (GUEST / "backend_package_metrics.py").read_bytes() + b"\n" + _MEASURE
    result = json.loads(_command(binding, "exec", "-i", doc["Id"], "python3", "-IBS", "-",
                                 data=program, timeout=300))
    after = inspect_consumers(binding).documents
    fresh = next((item for item in after if item["Id"] == doc["Id"]), None)
    if (result.get("schema") != "fullmag.package-metrics.v1" or not fresh
            or not doc["State"].get("StartedAt") or fresh["State"].get("StartedAt") != doc["State"]["StartedAt"]
            or not reader(fresh, identities, name, volume["Mountpoint"], "packages")
            or _consumers(before, name) != _consumers(after, name)
            or not _same_volume(volume, next((item for item in volumes(binding) if item["Name"] == name), {}))):
        raise EngineError("Package observation changed")
    binding.recheck()
    return dict(engine=binding.to_record(), project=project, reader_id=doc["Id"],
                reader_started_at=doc["State"]["StartedAt"], volume=name, metrics=result)


def engine_capacity(binding):
    """Provide an early veto for slot allocation without disturbing benchmarks."""
    from docker_build_control import MIN_IDLE_STOP_INODES
    from docker_engine_inventory import podman_graph_capacity
    if binding.engine == "podman":
        from podman_admission import effective_capacity
        graph = effective_capacity(binding, podman_graph_capacity(binding))
    elif binding.engine == "docker":
        # Docker Desktop's VM cannot be inferred from host statvfs. The
        # managed launcher still checks the mounted filesystem before build.
        graph = "deferred-to-launcher"
    else:
        raise EngineError("Unknown storage engine")
    binding.recheck()
    return dict(schema="fullmag.engine-capacity.v1", engine=binding.engine, store_sha256=binding.store_sha256,
                endpoint=binding.endpoint, session_sha256=binding.session_sha256,
                minimum_bytes=disk.MIN_FREE_BUILD_BYTES, minimum_inodes=MIN_IDLE_STOP_INODES,
                graph=graph, authorizes_writes=False)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--scope", choices=SCOPES, default="packages")
    parser.add_argument("--mode", choices=("fast", "deep"), default="fast")
    action = parser.add_mutually_exclusive_group()
    action.add_argument("--measure-project")
    action.add_argument("--engine-capacity", action="store_true")
    args = parser.parse_args(argv)
    try:
        with engine_scope() as binding:
            if args.engine_capacity:
                print(json.dumps(engine_capacity(binding)))
                return 0
            if args.measure_project is not None:
                print(json.dumps(measure_current(binding, args.measure_project), indent=2))
                return 0
            result = scan_storage(binding, args.scope, args.mode)
        print(json.dumps(result, indent=2))
        incomplete = any(isinstance(result[key], dict) and result[key]["quality"] == "unknown"
                         for key in ("images", "writable_layers", "builder"))
        incomplete |= result["disk_budget"].get("podman_after_reservations", {}).get("quality") == "unknown"
        graph = result["disk_budget"]["podman_graph_root"]
        return 2 if (incomplete or isinstance(graph, dict) and graph["quality"] == "unknown"
                     or result["volume_list_changed"] or any(
            row["classification"] == "unknown" or row.get("unresolved_groups") for row in result["volumes"])) else 0
    except (OSError, RuntimeError, KeyError, TypeError, ValueError, subprocess.SubprocessError) as error:
        print(f"Storage inventory unavailable: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
