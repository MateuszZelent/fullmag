#!/usr/bin/env python3
"""Safe, Fullmag-scoped worktree closeout, orphan GC, and Docker cache trimming.

Every mutating action is strictly bounded to Fullmag worktree identities
(`fullmag-worktree-*`) or Fullmag development toolchain tags
(`fullmag/development-*:inputs-*`). Never touches shared volumes
(`fullmag-shared-*`), user data (`storage/user-data`, `storage/results`),
the main checkout, or foreign Docker containers/services.
"""

from __future__ import annotations

import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import sys
from typing import Any

SCRIPT_DIR = Path(__file__).resolve().parent
if str(SCRIPT_DIR) not in sys.path:
    sys.path.insert(0, str(SCRIPT_DIR))

from docker_compose_identity import (
    compose_network_name, compose_project_identity, compose_source_identity, worktree_project_segment,
)
import fullmag_storage as storage

WORKTREE_PROJECT_PREFIX = "fullmag-worktree-"
FULLMAG_DEV_IMAGE_REPOS = (
    "fullmag/development-backend",
    "fullmag/development-dev",
)
DEV_INPUT_TAG_RE = re.compile(r"^inputs-[a-f0-9]+$")
KEEP_STORAGE_RE = re.compile(r"^[1-9][0-9]*(?:[KMGT]?B)$", re.IGNORECASE)
EPHEMERAL_CATEGORIES = ("builds", "runtimes", "runs", "tmp")
_NO_SUCH_CONTAINER_RE = re.compile(
    r"^(?:Error(?: response from daemon)?: )?No such (?:object|container): .+$"
)


class LifecycleError(RuntimeError):
    pass


def _run_cmd(argv: list[str], *, allow_failure: bool = False, timeout: int = 120) -> subprocess.CompletedProcess[str]:
    result = subprocess.run(argv, capture_output=True, text=True, timeout=timeout)
    if result.returncode != 0 and not allow_failure:
        detail = result.stderr.strip() or result.stdout.strip() or f"exit {result.returncode}"
        raise LifecycleError(f"Command failed ({' '.join(argv)}): {detail}")
    return result


def _docker(*args: str, allow_failure: bool = False, timeout: int = 120) -> subprocess.CompletedProcess[str]:
    return _run_cmd(["docker", *args], allow_failure=allow_failure, timeout=timeout)


def _git(repo: Path | str, *args: str, allow_failure: bool = False) -> subprocess.CompletedProcess[str]:
    return _run_cmd(["git", "-C", str(repo), *args], allow_failure=allow_failure)


def _list_group_containers(compose_project: str) -> list[dict[str, str]]:
    if not compose_project.startswith(WORKTREE_PROJECT_PREFIX):
        raise LifecycleError(f"Refusing container operations outside worktree prefix: {compose_project!r}")
    res = _docker(
        "ps", "-a", "--no-trunc",
        "--filter", f"label=com.docker.compose.project={compose_project}",
        "--format", '{{.ID}}\t{{.State}}\t{{.Names}}\t{{.Label "com.docker.compose.service"}}',
    )
    items: list[dict[str, str]] = []
    for line in res.stdout.splitlines():
        if not line.strip():
            continue
        parts = line.split("\t")
        if len(parts) != 4 or not all(parts[:3]):
            raise LifecycleError("Incomplete container identity during worktree close")
        items.append({"id": parts[0], "state": parts[1], "name": parts[2], "service": parts[3]})
    return items


def _stop_and_remove_group_containers(compose_project: str, *, stop_timeout: int = 15) -> dict[str, Any]:
    containers = _list_group_containers(compose_project)
    # A retained lease must exit through its own terminal, never docker stop.
    for item in containers:
        if item["service"] == "build-control" or item["name"].startswith("fullmag-control-"):
            raise LifecycleError(
                f"Retained build-control helper {item['name']}. Inspect its receipt and use the pinned "
                "recovery for that operation before closing the worktree."
            )
    stopped: list[str] = []
    removed: list[str] = []
    for item in containers:
        if item["state"].lower() == "running":
            _docker("stop", "-t", str(stop_timeout), item["id"])
            stopped.append(item["name"])
        _docker("rm", item["id"])
        removed.append(item["name"])
    # Long Compose project names use a hashed bridge alias. Retain the
    # historical default network but never match another project by prefix.
    owned_names = {compose_network_name(compose_project), f"{compose_project}_default"}
    removed_networks: list[str] = []
    net_res = _docker(
        "network", "ls", "--no-trunc",
        "--filter", f"label=com.docker.compose.project={compose_project}",
        "--format", "{{.ID}}\t{{.Name}}",
    )
    for line in net_res.stdout.splitlines():
        net_id, _, net_name = line.partition("\t")
        if not re.fullmatch(r"[a-f0-9]{64}", net_id) or not net_name:
            raise LifecycleError("Missing or invalid network ID or name during worktree close")
        if net_name in owned_names:
            _docker("network", "rm", net_id)
            removed_networks.append(net_name)
    return {
        "compose_project": compose_project,
        "stopped_containers": stopped,
        "removed_containers": removed,
        "removed_networks": removed_networks,
    }


def _find_main_repo(repo_root: Path | str) -> Path:
    records = storage.worktree_records(repo_root)
    if not records:
        raise LifecycleError(f"Cannot resolve main checkout from {repo_root}")
    return Path(records[0]["worktree"]).resolve()


def _base_ref(main_repo: Path) -> str:
    check = _git(main_repo, "rev-parse", "--verify", "origin/master", allow_failure=True)
    if check.returncode == 0:
        return "origin/master"
    check_master = _git(main_repo, "rev-parse", "--verify", "master", allow_failure=True)
    if check_master.returncode == 0:
        return "master"
    raise LifecycleError("Cannot resolve origin/master or master base ref")


def _check_close_owner(layout, task_id: str, owner: str, purpose: str) -> None:
    root = Path(layout["storage_root"])
    key = layout["worktree_id"]
    registry = root / "index" / f"{key}.json"
    storage.validate_path(registry, root, "worktree registry")
    if registry.is_symlink() or not registry.is_file():
        raise LifecycleError("Closing a worktree requires its registry record")
    record = json.loads(registry.read_text(encoding="utf-8"))
    expected = {"task_id": task_id, "owner": owner, "worktree_id": key, "repo_root": layout["repo_root"]}
    if not isinstance(record, dict) or any(record.get(k) != v for k, v in expected.items()):
        raise LifecycleError("Closing requires the registered task, owner and worktree")
    if not purpose.strip():
        raise LifecycleError("Closing requires a reason")


def _valid_retirement_receipt(receipt: object, control_vol: str) -> bool:
    if not isinstance(receipt, str):
        return False
    prefix = f"docker-volume://{control_vol}/"
    if not receipt.startswith(prefix):
        return False
    rel = receipt[len(prefix):]
    if rel == "cache-retirement/result.json":
        return True
    parts = rel.split("/")
    return (
        rel.endswith("/cache-retirement/result.json")
        and not rel.startswith("/")
        and all(part not in ("", ".", "..") for part in parts)
    )


def _docker_all_mounted_volumes() -> set[str]:
    """Fail-closed inspection of named volumes mounted by any container (running or stopped)."""
    for attempt in range(3):
        ids = _docker("ps", "-a", "-q").stdout.split()
        if not ids:
            return set()
        inspected = _docker("inspect", *ids, allow_failure=True)
        if inspected.returncode == 0:
            try:
                docs = json.loads(inspected.stdout)
            except ValueError as error:
                raise LifecycleError(f"Docker container mount inspection returned invalid JSON: {error}") from error
            if not isinstance(docs, list):
                raise LifecycleError("Docker container mount inspection did not return a JSON list")
            mounted: set[str] = set()
            for doc in docs:
                if not isinstance(doc, dict):
                    raise LifecycleError("Docker container mount inspection returned a non-object entry")
                for mount in doc.get("Mounts") or []:
                    if isinstance(mount, dict) and mount.get("Type") == "volume" and isinstance(mount.get("Name"), str):
                        mounted.add(mount["Name"])
            return mounted
        stderr_lines = [line.strip() for line in inspected.stderr.splitlines() if line.strip()]
        if attempt < 2 and stderr_lines and all(_NO_SUCH_CONTAINER_RE.match(line) for line in stderr_lines):
            continue
        detail = inspected.stderr.strip() or inspected.stdout.strip() or f"exit {inspected.returncode}"
        raise LifecycleError(f"Could not inspect Docker container mounts: {detail}")
    raise LifecycleError("Could not inspect Docker container mounts after retries")


def _remove_retired_control_volume(compose_project: str, record: dict[str, Any]) -> str | None:
    """Remove only the exact BuildControl volume after confirmed worktree cache retirement."""
    if not compose_project.startswith(WORKTREE_PROJECT_PREFIX):
        raise LifecycleError(f"Refusing control volume removal outside worktree prefix: {compose_project!r}")
    retirement = record.get("docker_cache_retirement")
    if (
        record.get("state") != "completed"
        or not isinstance(retirement, dict)
        or retirement.get("state") != "succeeded"
        or retirement.get("compose_project") != compose_project
    ):
        raise LifecycleError("Cannot remove control volume without confirmed completed cache retirement")
    if _list_group_containers(compose_project):
        raise LifecycleError(f"Cannot remove retired control volume while containers exist for {compose_project}")

    from bootstrap_docker_toolchain import CONTROL_ROOT, CONTROL_VOLUME_SCHEMA, control_volume_name
    from docker_named_volume_safety import DockerNamedVolumeSafetyError, validate_local_named_volume

    control_vol = control_volume_name(compose_project)
    if not control_vol or control_vol.startswith("fullmag-shared-") or compose_project not in control_vol:
        raise LifecycleError(f"Refusing unexpected control volume name: {control_vol!r}")

    insp = _docker("volume", "inspect", control_vol, allow_failure=True)
    if insp.returncode != 0:
        listed = [
            line.strip()
            for line in _docker("volume", "ls", "--format", "{{.Name}}").stdout.splitlines()
            if line.strip()
        ]
        if control_vol in listed:
            raise LifecycleError(f"Retired control volume {control_vol} could not be inspected")
        return None
    if retirement.get("mode") == "no-docker-state":
        raise LifecycleError(
            f"Refusing to remove unexpected control volume {control_vol} after no-docker-state retirement without a retirement receipt"
        )
    if not _valid_retirement_receipt(retirement.get("receipt"), control_vol):
        raise LifecycleError(f"Cannot remove control volume {control_vol} without a matching cache-retirement receipt")
    try:
        docs = json.loads(insp.stdout)
    except ValueError as error:
        raise LifecycleError(f"Retired control volume inspection returned invalid JSON: {error}") from error
    if not isinstance(docs, list) or len(docs) != 1 or not isinstance(docs[0], dict):
        raise LifecycleError(f"Retired control volume identity is ambiguous: {control_vol}")
    doc = docs[0]
    try:
        validate_local_named_volume(doc, control_vol)
    except DockerNamedVolumeSafetyError as error:
        raise LifecycleError(f"Retired control volume backing failed safety validation: {error}") from error
    labels = doc.get("Labels") or {}
    if (
        not isinstance(labels, dict)
        or labels.get("com.fullmag.compose.project") != compose_project
        or labels.get("com.fullmag.toolchain.control.project") != compose_project
        or labels.get("com.fullmag.toolchain.control.schema") != CONTROL_VOLUME_SCHEMA
        or labels.get("com.fullmag.toolchain.control.mount") != CONTROL_ROOT
    ):
        raise LifecycleError(f"Control volume ownership/labels differ from {compose_project}: {control_vol}")
    if control_vol in _docker_all_mounted_volumes():
        raise LifecycleError(f"Refusing to remove retired control volume still mounted by a container: {control_vol}")
    _docker("volume", "rm", control_vol)
    return control_vol


def _check_no_active_lease(layout, compose_project: str, *, helper_image: str | None,
                           retirement_resume: str | None) -> None:
    """Read the group's control lease before the first container is touched."""
    from bootstrap_docker_toolchain import control_volume_name

    volumes = _docker("volume", "ls", "--format", "{{.Name}}").stdout.splitlines()
    if control_volume_name(compose_project) not in {line.strip() for line in volumes}:
        return
    from docker_orphaned_lease import require_no_active_lease

    try:
        require_no_active_lease(layout, helper_image=helper_image, retirement_resume=retirement_resume)
    except (RuntimeError, ValueError, OSError, subprocess.SubprocessError) as error:
        raise LifecycleError(f"Worktree close changed nothing. {error}") from error


def close_worktree(
    repo_root: str | Path,
    task_id: str,
    owner: str,
    purpose: str,
    *,
    remove_containers: bool = True,
    remove_worktree: bool = False,
    allow_unmerged: bool = False,
    retirement_helper_image: str | None = None,
    retirement_resume: str | None = None,
    cleanup_ephemera: bool = True,
    remove_retired_control_volume: bool = False,
) -> dict[str, Any]:
    """Close one non-main worktree end-to-end: stop/rm group containers, retire volumes/images, clean ephemera, optionally remove worktree."""
    if remove_retired_control_volume and not remove_worktree:
        raise LifecycleError("--remove-retired-control-volume requires --remove-worktree")
    if remove_retired_control_volume and not remove_containers:
        raise LifecycleError("--remove-retired-control-volume requires container removal")
    layout = storage.resolve_layout(repo_root)
    if storage._is_main_checkout(layout):
        raise LifecycleError("worktree-close cannot target the main checkout")
    identity = compose_project_identity(layout)
    if identity.get("checkout_kind") != "worktree":
        raise LifecycleError("worktree-close requires a non-main worktree")
    compose_project = identity["project_name"]
    disk_before = storage.disk_headroom(layout["storage_root"])

    # Keep the check, service shutdown and retirement under the same lock.
    # register() and cleanup_worktree_ephemera() re-enter it for this worktree.
    with storage.build_lock(layout):
        _check_close_owner(layout, task_id, owner, purpose)
        if cleanup_ephemera:
            storage.cleanup_worktree_ephemera(layout, dry_run=True)
        _check_no_active_lease(layout, compose_project, helper_image=retirement_helper_image,
                               retirement_resume=retirement_resume)
        container_cleanup = None
        if remove_containers:
            container_cleanup = _stop_and_remove_group_containers(compose_project)
            from docker_result_archive import stop_workspace_archive

            stop_workspace_archive(compose_project)

        record = storage.register(
            layout,
            task_id,
            owner,
            purpose,
            state="completed",
            retirement_resume=retirement_resume,
            retirement_helper_image=retirement_helper_image,
            cleanup_ephemera=cleanup_ephemera,
        )

        worktree_removed = False
        branch_deleted: str | None = None
        removed_control_volume: str | None = None
        if remove_worktree:
            main_repo = _find_main_repo(layout["repo_root"])
            wt_path = Path(layout["repo_root"]).resolve()
            status_out = _git(wt_path, "status", "--porcelain").stdout.strip()
            if status_out:
                raise LifecycleError(f"Refusing to remove dirty worktree {wt_path}; commit or clean first")
            branch = _git(wt_path, "branch", "--show-current").stdout.strip()
            if not allow_unmerged:
                base = _base_ref(main_repo)
                ahead_out = _git(wt_path, "rev-list", "--count", f"{base}..HEAD").stdout.strip()
                if int(ahead_out or "0") > 0:
                    raise LifecycleError(
                        f"Refusing to remove worktree {wt_path} with {ahead_out} commit(s) not merged into {base}"
                    )
            if remove_retired_control_volume:
                removed_control_volume = _remove_retired_control_volume(compose_project, record)
            _git(main_repo, "worktree", "remove", str(wt_path))
            worktree_removed = True
            if branch:
                del_flag = "-D" if allow_unmerged else "-d"
                del_res = _git(main_repo, "branch", del_flag, branch, allow_failure=True)
                if del_res.returncode == 0:
                    branch_deleted = branch

    disk_after = storage.disk_headroom(layout["storage_root"])
    return {
        "schema": "fullmag.worktree-close.v1",
        "worktree_id": layout["worktree_id"],
        "compose_project": compose_project,
        "container_cleanup": container_cleanup,
        "registry_record": record,
        "worktree_removed": worktree_removed,
        "branch_deleted": branch_deleted,
        "retired_control_volume_removed": removed_control_volume is not None,
        "removed_control_volume": removed_control_volume,
        "disk_before": disk_before,
        "disk_after": disk_after,
    }


def _docker_all_worktree_containers() -> list[dict[str, Any]]:
    res = _docker("ps", "-a", "--format", "{{.ID}}\t{{.State}}\t{{.Names}}\t{{.Label \"com.docker.compose.project\"}}", allow_failure=True)
    if res.returncode != 0:
        return []
    out: list[dict[str, Any]] = []
    for line in res.stdout.splitlines():
        parts = line.split("\t")
        if len(parts) < 4:
            continue
        cid, state, name, project = parts[0].strip(), parts[1].strip(), parts[2].strip(), parts[3].strip()
        if project.startswith(WORKTREE_PROJECT_PREFIX) or name.startswith(WORKTREE_PROJECT_PREFIX):
            out.append({"id": cid, "state": state, "name": name, "project": project})
    return out


def _docker_all_worktree_volumes() -> list[str]:
    # An unknown volume list could hide a control lease, so a failure stops gc.
    res = _docker("volume", "ls", "--format", "{{.Name}}")
    volumes: list[str] = []
    for line in res.stdout.splitlines():
        name = line.strip()
        if not name or name.startswith("fullmag-shared-"):
            continue
        if WORKTREE_PROJECT_PREFIX in name:
            volumes.append(name)
    return sorted(volumes)


def _docker_all_worktree_images() -> list[str]:
    res = _docker(
        "image", "ls",
        "--format", "{{.Repository}}:{{.Tag}}",
        "--filter", f"reference=fullmag/{WORKTREE_PROJECT_PREFIX}*",
        allow_failure=True,
    )
    if res.returncode != 0:
        return []
    refs: list[str] = []
    for line in res.stdout.splitlines():
        ref = line.strip()
        if ref and ref.startswith(f"fullmag/{WORKTREE_PROJECT_PREFIX}") and not ref.endswith(":<none>"):
            refs.append(ref)
    return sorted(set(refs))


def _docker_running_mount_volumes() -> set[str]:
    running_ids = _docker("ps", "-q", allow_failure=True).stdout.split()
    if not running_ids:
        return set()
    inspected = _docker("inspect", *running_ids, allow_failure=True)
    if inspected.returncode != 0:
        return set()
    mounted: set[str] = set()
    try:
        docs = json.loads(inspected.stdout)
    except ValueError:
        return set()
    for doc in docs:
        for mount in doc.get("Mounts") or []:
            if mount.get("Type") == "volume" and isinstance(mount.get("Name"), str):
                mounted.add(mount["Name"])
    return mounted


def _active_lock_worktree_ids(storage_root: Path) -> set[str]:
    locks_dir = storage_root / "locks"
    if not locks_dir.is_dir():
        return set()
    active: set[str] = set()
    for path in locks_dir.glob("*.owner.json"):
        try:
            data = json.loads(path.read_text(encoding="utf-8"))
        except (OSError, ValueError):
            continue
        pid = data.get("pid")
        wt = data.get("worktree_id") or path.name.removesuffix(".owner.json")
        if isinstance(pid, int) and pid > 0:
            try:
                os.kill(pid, 0)
                active.add(wt)
            except OSError:
                continue
    return active


def _control_lease_block(wt_path: Path, project: str, control_volumes: list[str]) -> dict[str, str] | None:
    """Explain why a checkout's group must be kept, or return ``None`` when no lease exists."""
    from bootstrap_docker_toolchain import control_volume_name
    from docker_build_control import BuildControl
    from docker_orphaned_lease import active_lease_error
    from docker_worktree_finish import control_helper_image

    try:
        if control_volumes != [control_volume_name(project)]:
            raise LifecycleError(f"Unexpected control volumes: {', '.join(control_volumes)}")
        # Git-only identity: the environment here may belong to another checkout.
        identity = compose_source_identity(wt_path)
        error = active_lease_error(BuildControl(identity, control_helper_image(identity)))
    except Exception as failure:  # noqa: BLE001 - any failed read keeps this group and lets the others continue
        return {
            "reason": "control-lease-unreadable",
            "detail": f"Cannot read /control/active: {type(failure).__name__}: {failure}",
            "next_step": (
                "Fix the reported cause and run the dry run again. For a checkout without current Compose files, "
                "close this worktree with worktree_lifecycle.py close --retirement-helper-image sha256:<image-id>."
            ),
        }
    if error is None:
        return None
    return {"reason": "active-control-lease", "detail": str(error),
            "next_step": "Follow the recovery named in detail, then run the dry run again."}


def _missing_checkout_block(storage_root: Path, project: str) -> dict[str, str]:
    """Explain why a group without a checkout is kept and how to retire it."""
    record: dict[str, Any] = {}
    for registry in sorted((storage_root / "index").glob("*.json")):
        if WORKTREE_PROJECT_PREFIX + worktree_project_segment(registry.stem) != project:
            continue
        try:
            loaded = json.loads(registry.read_text(encoding="utf-8"))
        except (OSError, ValueError):
            continue
        if isinstance(loaded, dict):
            record = loaded
            break
    detail = ("The checkout is missing, so its Compose identity and /control/active were not read; "
              "attempt and phase are unknown.")
    retirement = record.get("docker_cache_retirement")
    if (record.get("state") == "completed" and isinstance(retirement, dict)
            and retirement.get("state") == "succeeded" and retirement.get("compose_project") == project):
        detail += " The registry records a completed cache retirement for this group."
        next_step = "None required: keep the control volume. Removing it needs a separate decision."
    else:
        path = record.get("repo_root")
        where = path if isinstance(path, str) else "its original path (no registry record names it)"
        next_step = (f"Recreate the worktree at {where}, because the group name depends on that path, "
                     "then run just worktree-close there. It reads the marker and retires the private caches.")
    return {"reason": "control-volume-without-checkout", "detail": detail, "next_step": next_step}


def _in_group(container: dict[str, Any], project: str) -> bool:
    if container["project"]:
        return container["project"] == project
    return container["name"].startswith(project + "-")


def gc_worktrees(repo_root: str | Path, *, apply: bool = False) -> dict[str, Any]:
    """Audit and (with --apply) reclaim merged/clean worktrees and orphaned fullmag-worktree-* artifacts.

    A group with a control volume is reclaimed only after its ``/control/active``
    was read and found absent. Otherwise the whole group is kept and reported.
    """
    from bootstrap_docker_toolchain import CONTROL_VOLUME_PREFIX

    layout = storage.resolve_layout(repo_root)
    main_repo = _find_main_repo(layout["repo_root"])
    storage_root = Path(layout["storage_root"])
    main_wt_id = storage.identifier(main_repo)
    base = _base_ref(main_repo)
    disk_before = storage.disk_headroom(storage_root)

    wt_containers = _docker_all_worktree_containers()
    running_projects = {c["project"] for c in wt_containers if c["state"].lower() == "running" and c["project"]}
    containers_by_project: dict[str, list[dict[str, Any]]] = {}
    for c in wt_containers:
        key = c["project"] or c["name"]
        containers_by_project.setdefault(key, []).append(c)

    wt_volumes = _docker_all_worktree_volumes()
    wt_images = _docker_all_worktree_images()
    running_mounted_vols = _docker_running_mount_volumes()
    locked_wts = _active_lock_worktree_ids(storage_root)

    existing_wt_ids: set[str] = {main_wt_id}
    existing_projects: set[str] = set()
    protected: list[dict[str, Any]] = []
    safe_to_reclaim: list[dict[str, Any]] = []
    needs_decision: list[dict[str, Any]] = []
    retained: list[dict[str, Any]] = []
    stray_in_tree_targets: list[dict[str, Any]] = []

    records = storage.worktree_records(main_repo)
    for idx, rec in enumerate(records):
        wt_path = Path(rec["worktree"])
        if wt_path.is_absolute() and wt_path.is_dir():
            in_tree_target = wt_path / "target"
            if in_tree_target.is_dir() and not in_tree_target.is_symlink():
                size_bytes = storage._tree_bytes(in_tree_target)
                stray_in_tree_targets.append({
                    "worktree_path": str(wt_path),
                    "path": str(in_tree_target),
                    "bytes": size_bytes,
                    "gib": round(size_bytes / (1024 ** 3), 2),
                    "is_main_checkout": idx == 0,
                })
        if idx == 0:
            protected.append({"path": str(wt_path), "reason": "main-checkout"})
            continue
        exists = wt_path.is_absolute() and wt_path.is_dir()
        wt_id = storage.identifier(wt_path.resolve()) if exists else storage.identifier(wt_path)
        project = WORKTREE_PROJECT_PREFIX + worktree_project_segment(wt_id)
        existing_wt_ids.add(wt_id)
        existing_projects.add(project)
        branch = (rec.get("branch") or "").removeprefix("refs/heads/")

        group_volumes = [v for v in wt_volumes if project in v or wt_id in v]
        control_volumes = [v for v in group_volumes if v.startswith(CONTROL_VOLUME_PREFIX)]
        matched_containers = [c["name"] for c in wt_containers if _in_group(c, project)]
        matched_images = [img for img in wt_images if img.startswith(f"fullmag/{project}-")]
        group = {
            "path": str(wt_path),
            "worktree_id": wt_id,
            "compose_project": project,
            "branch": branch or None,
            "containers": matched_containers,
            "volumes": group_volumes,
            "images": matched_images,
        }

        if not exists:
            if control_volumes:
                retained.append({**group, **_missing_checkout_block(storage_root, project)})
                continue
            safe_to_reclaim.append({
                "kind": "prunable-worktree",
                "path": str(wt_path),
                "worktree_id": wt_id,
                "compose_project": project,
                "branch": branch or None,
                "reason": "directory-missing-prunable",
            })
            continue

        if project in running_projects:
            protected.append({"path": str(wt_path), "worktree_id": wt_id, "branch": branch or None, "reason": "running-container"})
            continue
        if wt_id in locked_wts:
            protected.append({"path": str(wt_path), "worktree_id": wt_id, "branch": branch or None, "reason": "active-build-lock"})
            continue

        st = _git(wt_path, "status", "--porcelain", allow_failure=True)
        ahead = _git(wt_path, "rev-list", "--count", f"{base}..HEAD", allow_failure=True)
        if st.returncode != 0 or ahead.returncode != 0:
            protected.append({"path": str(wt_path), "worktree_id": wt_id, "branch": branch or None, "reason": "git-inspection-failed"})
            continue

        dirty_lines = [line for line in st.stdout.splitlines() if line.strip()]
        commits_ahead = int((ahead.stdout.strip() or "0"))
        if dirty_lines or commits_ahead > 0:
            needs_decision.append({
                "path": str(wt_path),
                "worktree_id": wt_id,
                "compose_project": project,
                "branch": branch or None,
                "dirty_count": len(dirty_lines),
                "commits_ahead": commits_ahead,
            })
            continue

        block = _control_lease_block(wt_path, project, control_volumes) if control_volumes else None
        if block is not None:
            retained.append({**group, **block})
            continue
        safe_to_reclaim.append({
            "kind": "merged-clean-worktree",
            **group,
            "volumes": [v for v in group_volumes if v not in running_mounted_vols],
        })

    reclaimed_wt_ids = {item["worktree_id"] for item in safe_to_reclaim}
    reclaimed_projects = {item["compose_project"] for item in safe_to_reclaim}
    active_projects = existing_projects - reclaimed_projects
    active_wt_ids = existing_wt_ids - reclaimed_wt_ids

    # The remaining control volumes belong to checkouts Git no longer knows.
    # Their names end with one hash after the complete project name.
    orphaned_control_projects = {
        v.removeprefix(CONTROL_VOLUME_PREFIX).rpartition("-")[0]
        for v in wt_volumes
        if v.startswith(CONTROL_VOLUME_PREFIX)
        and not any(p in v for p in existing_projects)
        and not any(w in v for w in existing_wt_ids)
    }

    for project in sorted(orphaned_control_projects):
        retained.append({
            "path": None,
            "worktree_id": None,
            "compose_project": project,
            "branch": None,
            "containers": [c["name"] for c in wt_containers if _in_group(c, project)],
            "volumes": [v for v in wt_volumes if project in v],
            "images": [img for img in wt_images if img.startswith(f"fullmag/{project}-")],
            **_missing_checkout_block(storage_root, project),
        })
    retained_projects = {item["compose_project"] for item in retained}

    orphaned_containers = [
        c for c in wt_containers
        if c["state"].lower() != "running"
        and c["project"] not in active_projects
        and c["project"] not in reclaimed_projects
        and not any(_in_group(c, p) for p in retained_projects)
    ]
    orphaned_volumes = [
        v for v in wt_volumes
        if v not in running_mounted_vols
        and not any(p in v for p in active_projects)
        and not any(w in v for w in active_wt_ids)
        and not any(p in v for p in reclaimed_projects)
        and not any(w in v for w in reclaimed_wt_ids)
        and not any(p in v for p in orphaned_control_projects)
    ]
    orphaned_images = [
        img for img in wt_images
        if not any(img.startswith(f"fullmag/{p}-") for p in active_projects)
        and not any(img.startswith(f"fullmag/{p}-") for p in reclaimed_projects)
        and not any(img.startswith(f"fullmag/{p}-") for p in orphaned_control_projects)
    ]
    orphaned_ephemera: list[dict[str, Any]] = []
    for category in EPHEMERAL_CATEGORIES:
        cat_dir = storage_root / category
        if not cat_dir.is_dir():
            continue
        for entry in sorted(cat_dir.iterdir()):
            if entry.is_symlink():
                continue
            if entry.name in active_wt_ids or entry.name in reclaimed_wt_ids or entry.name == main_wt_id:
                continue
            if WORKTREE_PROJECT_PREFIX + worktree_project_segment(entry.name) in orphaned_control_projects:
                continue
            orphaned_ephemera.append({
                "category": category,
                "worktree_id": entry.name,
                "path": str(entry),
                "bytes": storage._tree_bytes(entry),
            })

    applied: dict[str, Any] = {
        "removed_containers": [],
        "removed_volumes": [],
        "removed_images": [],
        "removed_ephemera_paths": [],
        "removed_worktrees": [],
        "deleted_branches": [],
        "errors": [],
    }

    if apply:
        # 1. Remove Exited containers of safe_to_reclaim and orphaned groups.
        for item in safe_to_reclaim:
            for c in containers_by_project.get(item["compose_project"], []):
                if c["state"].lower() == "running":
                    continue
                res = _docker("rm", c["id"], allow_failure=True)
                if res.returncode == 0:
                    applied["removed_containers"].append(c["name"])
                else:
                    applied["errors"].append(f"rm container {c['name']}: {res.stderr.strip()}")
        for c in orphaned_containers:
            res = _docker("rm", c["id"], allow_failure=True)
            if res.returncode == 0:
                applied["removed_containers"].append(c["name"])
            else:
                applied["errors"].append(f"rm container {c['name']}: {res.stderr.strip()}")

        from docker_result_archive import stop_workspace_archive

        archive_stop_failed = set()
        archive_projects = {item["compose_project"] for item in safe_to_reclaim} | {
            container["project"] for container in orphaned_containers
        }
        for project in sorted(archive_projects):
            if _list_group_containers(project):
                archive_stop_failed.add(project)
                applied["errors"].append(f"archive service {project}: Compose containers still present")
                continue
            try:
                stop_workspace_archive(project)
            except (OSError, RuntimeError, ValueError, subprocess.SubprocessError) as error:
                archive_stop_failed.add(project)
                applied["errors"].append(f"archive service {project}: {error}")

        # 2. Remove private Docker volumes of safe_to_reclaim and orphaned groups.
        vol_targets = sorted(
            {v for item in safe_to_reclaim for v in item.get("volumes", ())} | set(orphaned_volumes)
        )
        for vol in vol_targets:
            if vol.startswith("fullmag-shared-"):
                continue
            res = _docker("volume", "rm", vol, allow_failure=True)
            if res.returncode == 0:
                applied["removed_volumes"].append(vol)
            else:
                applied["errors"].append(f"rm volume {vol}: {res.stderr.strip()}")

        # 3. Remove unused per-worktree Docker image tags.
        img_targets = sorted(
            {img for item in safe_to_reclaim for img in item.get("images", ())} | set(orphaned_images)
        )
        for img in img_targets:
            res = _docker("image", "rm", img, allow_failure=True)
            if res.returncode == 0:
                applied["removed_images"].append(img)
            else:
                applied["errors"].append(f"rm image {img}: {res.stderr.strip()}")

        # 4. Remove ephemeral host directories for safe_to_reclaim and orphaned worktrees.
        docker_runner = lambda args, timeout=120: _docker(*args, allow_failure=True, timeout=timeout)
        ephemera_targets: list[tuple[Path, Path]] = []
        for item in safe_to_reclaim:
            wt_id = item["worktree_id"]
            for category in EPHEMERAL_CATEGORIES:
                target = storage_root / category / wt_id
                if target.exists() and not target.is_symlink():
                    storage.validate_path(target, storage_root, f"gc ephemeral {category}")
                    ephemera_targets.append((target, storage_root))
        for eph in orphaned_ephemera:
            target = Path(eph["path"])
            if target.exists() and not target.is_symlink():
                storage.validate_path(target, storage_root, f"gc orphaned {eph['category']}")
                ephemera_targets.append((target, storage_root))
        if ephemera_targets:
            removed_paths, ephemera_errors = storage.remove_ephemeral_paths(
                ephemera_targets, docker_runner=docker_runner
            )
            applied["removed_ephemera_paths"].extend(str(path) for path in removed_paths)
            applied["errors"].extend(ephemera_errors)

        # 5. Remove merged clean worktrees (NO --force!) and their merged local branches.
        for item in safe_to_reclaim:
            if item["compose_project"] in archive_stop_failed:
                continue
            if item["kind"] == "merged-clean-worktree":
                wt_path = Path(item["path"])
                # Remove any untracked .next* dir inside apps/control-room and stray in-tree target/ before clean removal.
                cr = wt_path / "apps" / "control-room"
                if cr.is_dir() and not cr.is_symlink():
                    next_targets = [
                        (entry, cr)
                        for entry in cr.iterdir()
                        if (entry.name == ".next" or entry.name.startswith(".next-")) and not entry.is_symlink()
                    ]
                    if next_targets:
                        _, next_errors = storage.remove_ephemeral_paths(
                            next_targets, docker_runner=docker_runner
                        )
                        applied["errors"].extend(next_errors)
                in_tree_target = wt_path / "target"
                if in_tree_target.is_dir() and not in_tree_target.is_symlink():
                    rem_t, err_t = storage.remove_ephemeral_paths(
                        [(in_tree_target, wt_path)], docker_runner=docker_runner
                    )
                    applied["removed_ephemera_paths"].extend(str(p) for p in rem_t)
                    applied["errors"].extend(err_t)
                res = _git(main_repo, "worktree", "remove", str(wt_path), allow_failure=True)
                if res.returncode == 0:
                    applied["removed_worktrees"].append(str(wt_path))
                else:
                    applied["errors"].append(f"worktree remove {wt_path}: {res.stderr.strip()}")
                    continue
            if item.get("branch"):
                del_res = _git(main_repo, "branch", "-d", item["branch"], allow_failure=True)
                if del_res.returncode == 0:
                    applied["deleted_branches"].append(item["branch"])
        if any(item["path"] and not Path(item["path"]).is_dir() for item in retained):
            # A global prune would also drop the registration of a retained checkout.
            for item in safe_to_reclaim:
                if item["kind"] == "prunable-worktree":
                    _git(main_repo, "worktree", "remove", item["path"], allow_failure=True)
        else:
            _git(main_repo, "worktree", "prune", allow_failure=True)

    disk_after = storage.disk_headroom(storage_root)
    return {
        "schema": "fullmag.worktree-gc.v1",
        "dry_run": not apply,
        "base_ref": base,
        "counts": {
            "protected": len(protected),
            "safe_to_reclaim_worktrees": len(safe_to_reclaim),
            "needs_decision_worktrees": len(needs_decision),
            "retained_groups": len(retained),
            "orphaned_exited_containers": len(orphaned_containers),
            "orphaned_volumes": len(orphaned_volumes),
            "orphaned_images": len(orphaned_images),
            "orphaned_ephemera_dirs": len(orphaned_ephemera),
            "orphaned_ephemera_bytes": sum(e["bytes"] for e in orphaned_ephemera),
            "stray_in_tree_targets": len(stray_in_tree_targets),
            "stray_in_tree_target_bytes": sum(t["bytes"] for t in stray_in_tree_targets),
        },
        "protected": protected,
        "safe_to_reclaim": safe_to_reclaim,
        "needs_decision": needs_decision,
        "retained": retained,
        "stray_in_tree_targets": stray_in_tree_targets,
        "orphaned": {
            "containers": [c["name"] for c in orphaned_containers],
            "volumes": orphaned_volumes,
            "images": orphaned_images,
            "ephemera": orphaned_ephemera,
        },
        "applied": applied if apply else None,
        "disk_before": disk_before,
        "disk_after": disk_after,
    }


def _in_use_image_ids() -> set[str]:
    container_ids = _docker("ps", "-aq", allow_failure=True).stdout.split()
    if not container_ids:
        return set()
    inspected = _docker("inspect", "--format", "{{.Image}}", *container_ids, allow_failure=True)
    if inspected.returncode != 0:
        return set()
    return {line.strip() for line in inspected.stdout.splitlines() if line.strip()}


def trim_docker_cache(
    repo_root: str | Path,
    *,
    apply: bool = False,
    keep_images: int = 2,
    keep_buildkit: str = "25GB",
) -> dict[str, Any]:
    """Prune only old unused fullmag/development-*:inputs-* tags and cap BuildKit cache without touching foreign projects."""
    if keep_images < 1:
        raise LifecycleError("--keep-images must be >= 1")
    if not KEEP_STORAGE_RE.fullmatch(keep_buildkit):
        raise LifecycleError(f"Invalid --keep-buildkit size (expected e.g. 25GB): {keep_buildkit!r}")
    layout = storage.resolve_layout(repo_root)
    disk_before = storage.disk_headroom(layout["storage_root"])
    in_use = _in_use_image_ids()

    kept_tags: list[str] = []
    candidate_tags: list[str] = []
    for repo in FULLMAG_DEV_IMAGE_REPOS:
        res = _docker(
            "image", "ls", "--no-trunc",
            "--format", "{{.ID}}\t{{.Repository}}:{{.Tag}}\t{{.CreatedAt}}",
            repo,
            allow_failure=True,
        )
        if res.returncode != 0:
            continue
        entries: list[tuple[str, str, str]] = []
        for line in res.stdout.splitlines():
            parts = line.split("\t")
            if len(parts) < 3:
                continue
            img_id, ref, created = parts[0].strip(), parts[1].strip(), parts[2].strip()
            tag = ref.split(":", 1)[1] if ":" in ref else ""
            if DEV_INPUT_TAG_RE.fullmatch(tag):
                entries.append((created, img_id, ref))
        # Sort newest first by CreatedAt ISO-like timestamp string.
        entries.sort(key=lambda row: row[0], reverse=True)
        for index, (_, img_id, ref) in enumerate(entries):
            if index < keep_images or img_id in in_use:
                kept_tags.append(ref)
            else:
                candidate_tags.append(ref)

    removed_tags: list[str] = []
    errors: list[str] = []
    buildkit_output: str | None = None
    if apply:
        for ref in candidate_tags:
            rm_res = _docker("image", "rm", ref, allow_failure=True)
            if rm_res.returncode == 0:
                removed_tags.append(ref)
            else:
                errors.append(f"rm image {ref}: {rm_res.stderr.strip()}")
        bk_res = _docker("builder", "prune", "--force", f"--keep-storage={keep_buildkit}", allow_failure=True, timeout=300)
        if bk_res.returncode == 0:
            buildkit_output = bk_res.stdout.strip()[-1000:]
        else:
            errors.append(f"builder prune: {bk_res.stderr.strip()}")

    disk_after = storage.disk_headroom(layout["storage_root"])
    return {
        "schema": "fullmag.docker-cache-trim.v1",
        "dry_run": not apply,
        "keep_images_per_repo": keep_images,
        "keep_buildkit": keep_buildkit,
        "kept_dev_tags": kept_tags,
        "candidate_dev_tags": candidate_tags,
        "removed_dev_tags": removed_tags if apply else [],
        "buildkit_prune_summary": buildkit_output,
        "errors": errors,
        "disk_before": disk_before,
        "disk_after": disk_after,
    }


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)

    p_close = sub.add_parser("close", help="Stop/remove this worktree's Compose containers, retire volumes/images, and clean ephemera")
    p_close.add_argument("--repo-root", default=str(SCRIPT_DIR.parent))
    p_close.add_argument("--task-id", required=True)
    p_close.add_argument("--owner", required=True)
    p_close.add_argument("--purpose", required=True)
    p_close.add_argument("--keep-containers", action="store_true")
    p_close.add_argument("--remove-worktree", action="store_true")
    p_close.add_argument("--allow-unmerged", action="store_true")
    p_close.add_argument("--retirement-helper-image")
    p_close.add_argument("--retirement-resume")
    p_close.add_argument("--no-cleanup-ephemera", action="store_true")
    p_close.add_argument(
        "--remove-retired-control-volume",
        action="store_true",
        help="after confirmed retirement and --remove-worktree, also remove the exact retired BuildControl volume (for reusable ephemeral runner slots)",
    )

    p_gc = sub.add_parser("gc", help="Audit (default dry-run) or reclaim merged clean worktrees and orphaned fullmag-worktree-* artifacts")
    p_gc.add_argument("--repo-root", default=str(SCRIPT_DIR.parent))
    p_gc.add_argument("--apply", action="store_true")

    p_trim = sub.add_parser("trim-cache", help="Audit (default dry-run) or trim old unused fullmag/development-*:inputs-* tags and cap BuildKit cache")
    p_trim.add_argument("--repo-root", default=str(SCRIPT_DIR.parent))
    p_trim.add_argument("--apply", action="store_true")
    p_trim.add_argument("--keep-images", type=int, default=2)
    p_trim.add_argument("--keep-buildkit", default="25GB")

    args = parser.parse_args(argv)
    try:
        if args.command == "close":
            payload = close_worktree(
                args.repo_root,
                args.task_id,
                args.owner,
                args.purpose,
                remove_containers=not args.keep_containers,
                remove_worktree=args.remove_worktree,
                allow_unmerged=args.allow_unmerged,
                retirement_helper_image=args.retirement_helper_image,
                retirement_resume=args.retirement_resume,
                cleanup_ephemera=not args.no_cleanup_ephemera,
                remove_retired_control_volume=args.remove_retired_control_volume,
            )
        elif args.command == "gc":
            payload = gc_worktrees(args.repo_root, apply=args.apply)
        elif args.command == "trim-cache":
            payload = trim_docker_cache(
                args.repo_root,
                apply=args.apply,
                keep_images=args.keep_images,
                keep_buildkit=args.keep_buildkit,
            )
        else:
            raise LifecycleError(f"Unknown command: {args.command}")
        print(json.dumps(payload, indent=2, ensure_ascii=False))
        return 0
    except (LifecycleError, storage.StorageError, OSError, ValueError) as error:
        print(f"[fullmag worktree-lifecycle] {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
