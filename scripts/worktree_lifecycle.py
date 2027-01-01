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
from functools import wraps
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


class LifecycleError(RuntimeError):
    pass


def _run_cmd(argv: list[str], *, allow_failure: bool = False, timeout: int = 120) -> subprocess.CompletedProcess[str]:
    result = subprocess.run(argv, capture_output=True, text=True, timeout=timeout)
    if result.returncode != 0 and not allow_failure:
        detail = result.stderr.strip() or result.stdout.strip() or f"exit {result.returncode}"
        raise LifecycleError(f"Command failed ({' '.join(argv)}): {detail}")
    return result


def _docker(*args: str, allow_failure: bool = False, timeout: int = 120) -> subprocess.CompletedProcess[str]:
    from docker_dev_host import docker_argv
    return _run_cmd(docker_argv(*args), allow_failure=allow_failure, timeout=timeout)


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


def _retire_network(compose_project: str) -> dict[str, Any]:
    if _list_group_containers(compose_project):
        raise LifecycleError("Containers remain after fenced retirement, preserving network and checkout")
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


def _removal_identity(wt_path: Path, main_repo: Path, allow_unmerged: bool) -> tuple[str, str]:
    if _git(wt_path, "status", "--porcelain").stdout.strip():
        raise LifecycleError(f"Refusing to remove dirty worktree {wt_path}; commit or clean first")
    branch = _git(wt_path, "branch", "--show-current").stdout.strip()
    head = _git(wt_path, "rev-parse", "HEAD").stdout.strip()
    if not branch or branch == "master" or not re.fullmatch(r"[a-f0-9]{40,64}", head):
        raise LifecycleError("Refusing to detach an unidentified checkout or master")
    if not allow_unmerged:
        base = _base_ref(main_repo)
        if _git(wt_path, "merge-base", "--is-ancestor", head, base, allow_failure=True).returncode:
            raise LifecycleError(f"Refusing to remove worktree {wt_path} with commits not merged into {base}")
    return branch, head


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


def _control_outcome(receipt, project):
    """Separate an observed retained control volume from a group with no state."""
    from bootstrap_docker_toolchain import control_volume_name
    evidence = receipt.get("control_preservation")
    if not isinstance(evidence, dict) or receipt.get("retired_control_volume_removed") is not False:
        raise LifecycleError("No control preservation evidence after cache retirement")
    if receipt.get("mode") == "no-docker-state":
        if (receipt.get("control_preserved") is not False or receipt.get("control_reason") != "no-docker-state"
                or evidence != {"state": "absent", "allocated_bytes": 0} or receipt.get("receipt") is not None):
            raise LifecycleError("Ambiguous control volume absence proof")
    elif (receipt.get("control_preserved") is not True
          or receipt.get("control_reason") != "control-and-ledger-require-independent-archive"
          or evidence.get("state") != "control_preserved"
          or evidence.get("external_archive_verified") is not False or evidence.get("removal_authorized") is not False
          or type(evidence.get("allocated_bytes")) is not int or evidence["allocated_bytes"] < 0
          or not isinstance(evidence.get("pin"), dict)
          or evidence["pin"].get("control_volume") != control_volume_name(project)):
        raise LifecycleError("Retired cache has no verified control and ledger preservation receipt")
    return {key: receipt[key] for key in ("control_preserved", "control_preservation",
                                         "control_reason", "retired_control_volume_removed")}


def _bound(operation):
    """Pin all nested clients and reject a partial inventory on endpoint drift."""
    @wraps(operation)
    def run(repo_root, *args, **kwargs):
        from docker_engine_inventory import engine_scope
        with engine_scope(_find_main_repo(repo_root)) as binding:
            result = operation(repo_root, *args, **kwargs)
            binding.recheck()
            result["engine"] = binding.to_record()
            return result
    return run


@_bound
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
    """Retire an already drained group. Never issue an unfenced stop or repeat a Solve."""
    if remove_retired_control_volume:
        raise LifecycleError("Removal of control and ledger requires a separate verified external archive")
    if cleanup_ephemera and "FULLMAG_CLOSE_DIAGNOSTIC_TERMINAL_SHA256" in os.environ:
        raise LifecycleError("Diagnostic close requires --no-cleanup-ephemera to preserve incident evidence")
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
            preflight = storage.cleanup_worktree_ephemera(layout, dry_run=True)
            if any(row["category"] == "in-tree-cargo-target" for row in preflight["removed"]):
                raise LifecycleError("Cargo target requires current confirmation from each agent before cleanup")
        main_repo = _find_main_repo(layout["repo_root"])
        wt_path = Path(layout["repo_root"]).resolve()
        branch, head = _removal_identity(wt_path, main_repo, allow_unmerged)
        _check_no_active_lease(layout, compose_project, helper_image=retirement_helper_image,
                               retirement_resume=retirement_resume)
        def finalize(retirement):
            if _git(wt_path, "rev-parse", "HEAD").stdout.strip() != head or \
                    _removal_identity(wt_path, main_repo, allow_unmerged) != (branch, head):
                raise LifecycleError("Worktree branch or HEAD changed during retirement, keeping checkout")
            retained = _control_outcome(retirement, compose_project)
            if not remove_containers:
                return {"state": "retained", "compose_project": compose_project, **retained}
            proof = retirement.get("container_cleanup")
            if (not isinstance(proof, dict) or proof.get("compose_project") != compose_project
                    or proof.get("stopped_containers") != []
                    or not isinstance(proof.get("removed_container_ids"), list)
                    or not isinstance(proof.get("removed_containers"), list)
                    or len(proof["removed_containers"]) != len(proof["removed_container_ids"])
                    or any(not re.fullmatch(r"[a-f0-9]{64}", item) for item in proof["removed_container_ids"])):
                raise LifecycleError("Retirement returned no verified service detach receipt")
            network = _retire_network(compose_project)
            from docker_result_archive import stop_workspace_archive
            stop_workspace_archive(compose_project)
            return {**proof, **network, "state": "succeeded", "resources_retired": True,
                    "branch": branch, "head": head, **retained}

        record = storage.register(
            layout,
            task_id,
            owner,
            purpose,
            state="completed",
            retirement_resume=retirement_resume,
            retirement_helper_image=retirement_helper_image,
            cleanup_ephemera=cleanup_ephemera,
            close_stopped=remove_containers,
            after_retirement=finalize,
        )
        container_cleanup = record["group_close"] if remove_containers else None
        retirement = record["docker_cache_retirement"]
        if (remove_containers and retirement.get("control_preserved") is True
                and retirement.get("engine_binding", {}).get("engine") == "podman"
                and cleanup_ephemera and not allow_unmerged):
            from podman_closed_store import archive_locked, primary_endpoint
            if not primary_endpoint(main_repo, retirement["engine_binding"]):
                record["podman_archive"] = {"state": "isolated-store-preserved", "removal_authorized": False}
            else:
                # The completed retirement remains independently replayable. Never
                # replace its pinned observation with a later archive estimate.
                confirmation = os.environ.get("FULLMAG_QA_RETIRE_CONFIRM")
                path = Path(layout["storage_root"]) / "index" / (layout["worktree_id"] + ".json")
                try:
                    record["podman_archive"] = archive_locked(layout, record, confirmation)
                except (OSError, RuntimeError, ValueError, KeyError, subprocess.SubprocessError) as error:
                    record["podman_archive"] = {"state": "blocked", "reason": str(error),
                                                "removal_authorized": False}
                    storage.atomic_json(path, record)
                    raise LifecycleError(f"Closed group preserved, archive blocked: {error}") from error
                storage.atomic_json(path, record)

        worktree_removed = False
        branch_deleted: str | None = None
        if remove_worktree:
            if _git(wt_path, "rev-parse", "HEAD").stdout.strip() != head or \
                    _removal_identity(wt_path, main_repo, allow_unmerged) != (branch, head):
                raise LifecycleError("Worktree branch or HEAD changed during retirement, keeping checkout")
            _git(main_repo, "worktree", "remove", str(wt_path))
            worktree_removed = True
            if _git(main_repo, "rev-parse", f"refs/heads/{branch}").stdout.strip() != head:
                raise LifecycleError("Local branch changed during retirement, keeping branch")
            _git(main_repo, "branch", "-d", "--", branch)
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
        "removed_control_volume": None,
        **_control_outcome(record["docker_cache_retirement"], compose_project),
        "disk_before": disk_before,
        "disk_after": disk_after,
    }


def _docker_all_worktree_containers() -> list[dict[str, Any]]:
    res = _docker("ps", "-a", "--format", "{{.ID}}\t{{.State}}\t{{.Names}}\t{{.Label \"com.docker.compose.project\"}}", allow_failure=True)
    if res.returncode != 0:
        raise LifecycleError(res.stderr.strip() or "Engine listing unavailable")
    out: list[dict[str, Any]] = []
    for line in res.stdout.splitlines():
        parts = line.split("\t")
        if len(parts) != 4 or not all(parts[:3]):
            raise LifecycleError("Incomplete container listing")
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


def _inventory_name(ref: str) -> str:
    """Compare local display names only. Keep the actual reference for every report."""
    for prefix in ("docker.io/", "localhost/"):
        if ref.startswith(prefix + "fullmag/"):
            return ref[len(prefix):]
    return ref


def _docker_all_worktree_images() -> list[str]:
    res = _docker(
        "image", "ls",
        "--format", "{{.Repository}}:{{.Tag}}",
        allow_failure=True,
    )
    if res.returncode != 0:
        raise LifecycleError(res.stderr.strip() or "Engine listing unavailable")
    refs: list[str] = []
    for line in res.stdout.splitlines():
        ref = line.strip()
        if ref and _inventory_name(ref).startswith(f"fullmag/{WORKTREE_PROJECT_PREFIX}") and not ref.endswith(":<none>"):
            refs.append(ref)
    return sorted(set(refs))


def _docker_running_mount_volumes() -> set[str]:
    running_ids = _docker("ps", "-q").stdout.split()
    if not running_ids:
        return set()
    inspected = _docker("inspect", *running_ids, allow_failure=True)
    if inspected.returncode != 0:
        raise LifecycleError(inspected.stderr.strip() or "Engine inspect unavailable")
    mounted: set[str] = set()
    try:
        docs = json.loads(inspected.stdout)
    except ValueError as exc:
        raise LifecycleError("Invalid container inventory") from exc
    if not isinstance(docs, list) or len(docs) != len(running_ids):
        raise LifecycleError("Truncated container inventory")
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


@_bound
def gc_worktrees(repo_root: str | Path, *, apply: bool = False) -> dict[str, Any]:
    """Inventory only. Ownership, lease and recovery require a targeted managed close."""
    from bootstrap_docker_toolchain import CONTROL_VOLUME_PREFIX

    layout = storage.resolve_layout(repo_root)
    main_repo = _find_main_repo(layout["repo_root"])
    storage_root = Path(layout["storage_root"])
    main_wt_id = storage.identifier(main_repo)
    base = _base_ref(main_repo)
    disk_before = storage.disk_headroom(storage_root)

    wt_containers = _docker_all_worktree_containers()
    running_projects = {c["project"] for c in wt_containers if c["state"].lower() == "running" and c["project"]}
    wt_volumes = _docker_all_worktree_volumes()
    wt_images = _docker_all_worktree_images()
    running_mounted_vols = _docker_running_mount_volumes()
    locked_wts = _active_lock_worktree_ids(storage_root)

    existing_wt_ids: set[str] = {main_wt_id}
    existing_projects: set[str] = set()
    protected: list[dict[str, Any]] = []
    blocked: list[dict[str, Any]] = []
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
        matched_images = [img for img in wt_images if _inventory_name(img).startswith(f"fullmag/{project}-")]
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
            blocked.append({**group, "reason": "missing-checkout-needs-reconciliation"})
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

        if control_volumes:
            # Even a read via the control helper can create state and change modes.
            retained.append({**group, "reason": "control-requires-managed-close",
                             "next_step": "Inspect lease and owner with the targeted close protocol."})
        else:
            blocked.append({**group, "reason": "requires-registered-owner-and-targeted-close"})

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
            "images": [img for img in wt_images if _inventory_name(img).startswith(f"fullmag/{project}-")],
            **_missing_checkout_block(storage_root, project),
        })
    retained_projects = {item["compose_project"] for item in retained}

    orphaned_containers = [
        c for c in wt_containers
        if c["state"].lower() != "running"
        and c["project"] not in existing_projects
        and not any(_in_group(c, p) for p in retained_projects)
    ]
    orphaned_volumes = [
        v for v in wt_volumes
        if v not in running_mounted_vols
        and not any(p in v for p in existing_projects)
        and not any(w in v for w in existing_wt_ids)
        and not any(p in v for p in orphaned_control_projects)
    ]
    orphaned_images = [
        img for img in wt_images
        if not any(_inventory_name(img).startswith(f"fullmag/{p}-") for p in existing_projects)
        and not any(_inventory_name(img).startswith(f"fullmag/{p}-") for p in orphaned_control_projects)
    ]
    orphaned_ephemera: list[dict[str, Any]] = []
    for category in EPHEMERAL_CATEGORIES:
        cat_dir = storage_root / category
        if not cat_dir.is_dir():
            continue
        for entry in sorted(cat_dir.iterdir()):
            if entry.is_symlink():
                continue
            if entry.name in existing_wt_ids or entry.name == main_wt_id:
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

    unknown = [{"kind": kind, "resource": item, "reason": "unconfirmed-owner"}
               for kind, items in (("container", orphaned_containers), ("volume", orphaned_volumes),
                                   ("image", orphaned_images), ("ephemera", orphaned_ephemera))
               for item in items]
    blocked.extend(item for item in retained if item["reason"] == "control-requires-managed-close")
    if apply and (blocked or unknown):
        applied["errors"].append("Unqualified targets remain. Use targeted worktree-close or reconcile ownership.")

    disk_after = storage.disk_headroom(storage_root)
    return {
        "schema": "fullmag.worktree-gc.v1",
        "dry_run": not apply,
        "base_ref": base,
        "counts": {
            "protected": len(protected),
            "safe_to_reclaim_worktrees": 0,
            "blocked": len(blocked),
            "unknown": len(unknown),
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
        "safe_to_reclaim": [],
        "eligible": [],
        "blocked": blocked,
        "unknown": unknown,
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
    container_ids = _docker("ps", "-aq").stdout.split()
    if not container_ids:
        return set()
    inspected = _docker("inspect", "--format", "{{.Image}}", *container_ids, allow_failure=True)
    if inspected.returncode != 0:
        raise LifecycleError(inspected.stderr.strip() or "Engine inspect unavailable")
    return {line.strip() for line in inspected.stdout.splitlines() if line.strip()}


@_bound
def trim_docker_cache(
    repo_root: str | Path,
    *,
    apply: bool = False,
    keep_images: int = 2,
    keep_buildkit: str = "25GB",
) -> dict[str, Any]:
    """Report old tags without a race-prone tag deletion or a daemon-wide builder prune."""
    if keep_images < 1:
        raise LifecycleError("--keep-images must be >= 1")
    if not KEEP_STORAGE_RE.fullmatch(keep_buildkit):
        raise LifecycleError(f"Invalid --keep-buildkit size (expected e.g. 25GB): {keep_buildkit!r}")
    layout = storage.resolve_layout(repo_root)
    disk_before = storage.disk_headroom(layout["storage_root"])
    in_use = _in_use_image_ids()

    kept_tags: list[str] = []
    candidate_tags: list[str] = []
    from docker_worktree_images import tag_family

    res = _docker(
        "image", "ls", "--no-trunc",
        "--format", "{{.ID}}\t{{.Repository}}:{{.Tag}}\t{{.CreatedAt}}",
        allow_failure=True,
    )
    if res.returncode != 0:
        raise LifecycleError(res.stderr.strip() or "Image inventory unavailable")
    repositories: dict[str, list[tuple[str, str, str]]] = {}
    pinned = {value.removeprefix("sha256:") for value in in_use}
    for line in res.stdout.splitlines():
        parts = line.split("\t")
        if len(parts) != 3:
            continue
        img_id, ref, created = (part.strip() for part in parts)
        name = _inventory_name(ref)
        repo, _, tag = name.rpartition(":")
        if ((repo in FULLMAG_DEV_IMAGE_REPOS and DEV_INPUT_TAG_RE.fullmatch(tag))
                or tag_family(name) in {"development-dev", "development-backend", "fem-gpu-toolchain"}):
            repositories.setdefault(repo, []).append((created, img_id, ref))
    for repo in sorted(repositories):
        entries = repositories[repo]
        # Sort newest first by CreatedAt ISO-like timestamp string.
        entries.sort(key=lambda row: row[0], reverse=True)
        for index, (_, img_id, ref) in enumerate(entries):
            if index < keep_images or img_id.removeprefix("sha256:") in pinned:
                kept_tags.append(ref)
            else:
                candidate_tags.append(ref)

    errors = ["Image retirement needs an attested builder and reference check"] if apply and candidate_tags else []
    disk_after = storage.disk_headroom(layout["storage_root"])
    return {
        "schema": "fullmag.docker-cache-trim.v1",
        "dry_run": not apply,
        "keep_images_per_repo": keep_images,
        "keep_buildkit": keep_buildkit,
        "kept_dev_tags": kept_tags,
        "candidate_dev_tags": candidate_tags,
        "removed_dev_tags": [],
        "buildkit_prune_summary": None,
        "builder": {"status": "retained", "reason": "no-exclusive-builder-proof"},
        "eligible": [],
        "blocked": candidate_tags,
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
        help="reserved, blocked until control and ledger have a verified independent archive",
    )

    p_gc = sub.add_parser("gc", help="Audit worktree resources, report unqualified targets on --apply")
    p_gc.add_argument("--repo-root", default=str(SCRIPT_DIR.parent))
    p_gc.add_argument("--apply", action="store_true")

    p_trim = sub.add_parser("trim-cache", help="Audit image references, retain shared builder cache")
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
        return 2 if payload.get("errors") or (payload.get("applied") or {}).get("errors") else 0
    except (RuntimeError, storage.StorageError, OSError, ValueError, subprocess.SubprocessError) as error:
        print(f"[fullmag worktree-lifecycle] {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
