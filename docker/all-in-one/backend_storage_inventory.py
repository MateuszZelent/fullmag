"""Read-only, descriptor-relative metadata scan inside an existing Linux backend.

The caller supplies at most one canonical view per volume. Candidate paths
are exact file names from a single hypothetical plan. No plan is executed.
"""
from __future__ import annotations

import hashlib
import json
import os
from pathlib import Path
import re
import stat
import sys


_QA_BASE = "private/backend/verification/authoring-contracts/"
_QA_LEAVES = (_QA_BASE + "target/", _QA_BASE + "tmp/")


class Allocation:
    """One ledger per filesystem view. Never combine observations from two guests."""

    def __init__(self):
        self.files = {}
        self.logical = 0
        self.changed = False

    def add(self, name, metadata, candidate):
        key = (metadata.st_dev, metadata.st_ino)
        identity = (metadata.st_blocks * 512, metadata.st_nlink, metadata.st_size)
        if key not in self.files:
            self.files[key] = (identity, {name: candidate})
        else:
            previous, names = self.files[key]
            if previous != identity or len(names) >= metadata.st_nlink and name not in names:
                self.changed = True
            if name in names:
                if candidate != names[name]:
                    self.changed = True
                return
            names[name] = candidate
        self.logical += metadata.st_size

    def qa_retention(self):
        # The target can contain Cargo hardlinks. Never sum the per-path
        # counts or treat an unobserved owner as a reclaimable file.
        used = outside = 0
        for (size, links, _), names in self.files.values():
            if any(name.startswith(_QA_LEAVES) for name in names):
                used += size
                if len(names) != links or not all(name.startswith(_QA_LEAVES) for name in names):
                    outside += size
        envelope = 32 * 1024**3
        return dict(allocated_unique_bytes=used, external_or_unknown_links_bytes=outside,
                    growth_envelope_bytes=envelope, review_required=used >= envelope,
                    retained_reason="backend-lock-terminal-and-agents", authorizes_deletion=False)

    def group_allocations(self):
        """Per-group costs overlap. Only exclusive_bytes are disjoint across groups."""
        groups = {}
        for (size, links, _), names in self.files.values():
            owners = {_category(name.split("/"), "packages")[0] for name in names}
            field = ("unknown_bytes" if len(names) != links or self.changed else
                     "exclusive_bytes" if len(owners) == 1 else "shared_outside_group_bytes")
            for owner in owners - {None}:
                row = groups.setdefault(owner, dict(allocated_unique_bytes=0, exclusive_bytes=0,
                                                    shared_outside_group_bytes=0, unknown_bytes=0))
                row["allocated_unique_bytes"] += size
                row[field] += size
        return groups

    def accounting(self):
        """Partition observed blocks once. The cache key view is non-additive."""
        owners, cache = {}, {}
        unique_logical = blocks = 0
        for (size, links, logical), names in self.files.values():
            unique_logical += logical
            blocks += size
            groups = set()
            keys = {}
            kinds = set()
            for path in names:
                parts = path.split("/")
                group, kind, _ = _category(parts, "packages")
                if group:
                    groups.add(group)
                kinds.add(kind)
                if kind == "artifacts" and len(parts) >= 3 and re.fullmatch("[a-f0-9]{64}", parts[1]):
                    keys[parts[1]] = keys.get(parts[1], 0) + logical
            if len(names) != links:
                # The unseen name could be a group pin outside the scan.
                return None
            if len(groups) == 1:
                bucket = "group/" + next(iter(groups))
            elif groups:
                bucket = "multiple-groups"
            elif kinds == {"artifacts"}:
                bucket = "cache-only"
            elif len(kinds) == 1:
                bucket = next(iter(kinds))
            else:
                bucket = "mixed"
            owners[bucket] = owners.get(bucket, 0) + size
            for key, length in keys.items():
                entry = cache.setdefault(key, dict(logical=0, group_linked=0, cache_only=0))
                entry["logical"] += length
                if groups:
                    entry["group_linked"] += size
                elif bucket == "cache-only" and len(keys) == 1:
                    entry["cache_only"] += size
        return dict(duplicate_logical_bytes=self.logical - unique_logical,
                    allocation_delta_bytes=blocks - unique_logical, by_owner=owners, cache=cache)

    def result(self):
        unique = shared = pinned = unknown = eligible = 0
        for (size, links, _), names in self.files.values():
            unique += size
            if links > 1:
                shared += size
            if len(names) != links or self.changed:
                unknown += size
            elif all(names.values()):
                eligible += size
            else:
                pinned += size
        return dict(logical_bytes=self.logical, allocated_unique_bytes=unique,
                    shared_link_bytes=shared, pinned_bytes=pinned, unknown_bytes=unknown,
                    estimated_reclaimable_bytes=eligible, inode_count=len(self.files))


def _category(parts, role):
    head = parts[0]
    if role == "control":
        if head == "private" and len(parts) > 1:
            if parts[1] == "backend":
                if tuple(parts[2:4]) == ("verification", "authoring-contracts") and len(parts) >= 6:
                    if parts[4] in ("target", "tmp"):
                        return None, "backend/qa-" + ("target" if parts[4] == "target" else "scratch"), None
                for word in ("verification", "test-target", ".fullmag-build", "target", "cache"):
                    if word in parts[2:]:
                        return None, "backend/" + word, None
            if parts[1] in ("ledger", "frontend", "backend"):
                return None, parts[1], None
        return None, "control", None
    if role != "packages":
        return None, role, None
    if head == "groups" and len(parts) >= 3 and re.fullmatch("[a-f0-9]{64}", parts[1]):
        if parts[2] != ".development":
            return parts[1], "current", None
        if len(parts) >= 5 and parts[3] in ("backups", "candidates", "quarantine"):
            return parts[1], parts[3], parts[4]
        return parts[1], "development", None
    return None, head if head in ("staging", "artifacts", "locks", "maintenance-v1") else "other", None


def _mount(fd):
    for line in Path(f"/proc/self/fdinfo/{fd}").read_text().splitlines():
        if line.startswith("mnt_id:"):
            return int(line.split()[1])
    raise OSError("Unidentified mount")


def _stamp(info):
    return (info.st_dev, info.st_ino, info.st_mode, info.st_size, info.st_blocks,
            info.st_nlink, info.st_mtime_ns, info.st_ctime_ns)


def _pass(root_fd, role, candidates, *, collect):
    ledger, categories, versions = Allocation(), {}, set()
    digest = hashlib.sha256()
    issues = set()
    dirs, namespaces = set(), set()
    directory_bytes = entries = 0
    mount = _mount(root_fd)

    def visit(fd, prefix):
        nonlocal directory_bytes, entries
        initial = os.fstat(fd)
        key = (initial.st_dev, initial.st_ino)
        if key in dirs or _mount(fd) != mount or len(prefix) > 96:
            issues.add("nested-mount-or-alias")
            return
        dirs.add(key)
        directory_bytes += initial.st_blocks * 512
        digest.update(repr(_stamp(initial)).encode())
        for name in sorted(os.listdir(fd)):
            entries += 1
            if entries > 500_000:
                raise ValueError("metadata scan budget exceeded")
            parts = (*prefix, name)
            try:
                meta = os.stat(name, dir_fd=fd, follow_symlinks=False)
                digest.update(repr((name, _stamp(meta))).encode("utf-8", "surrogateescape"))
                if role == "packages" and prefix == ("groups",):
                    if stat.S_ISDIR(meta.st_mode) and re.fullmatch("[a-f0-9]{64}", name):
                        namespaces.add(name)
                    else:
                        issues.add("invalid-group-namespace")
                if stat.S_ISDIR(meta.st_mode):
                    child = os.open(name, os.O_DIRECTORY | os.O_RDONLY | os.O_NOFOLLOW, dir_fd=fd)
                    try:
                        if _stamp(os.fstat(child)) != _stamp(meta):
                            issues.add("directory-replaced")
                        else:
                            visit(child, parts)
                    finally:
                        os.close(child)
                elif stat.S_ISREG(meta.st_mode) and collect:
                    relative = "/".join(parts)
                    ledger.add(relative, meta, role == "packages" and relative in candidates)
                    group, kind, version = _category(parts, role)
                    bucket = categories.setdefault((group, kind),
                        {"logical_bytes": 0, "allocated_by_path_bytes": 0, "files": 0, "versions": 0})
                    bucket["logical_bytes"] += meta.st_size
                    bucket["allocated_by_path_bytes"] += meta.st_blocks * 512
                    bucket["files"] += 1
                    if version and (group, kind, version) not in versions:
                        versions.add((group, kind, version))
                        bucket["versions"] += 1
                elif not stat.S_ISREG(meta.st_mode):
                    issues.add("symlink-or-special-file")
            except OSError:
                issues.add("incomplete-read")
        if _stamp(os.fstat(fd)) != _stamp(initial):
            issues.add("directory-changed")

    visit(root_fd, ())
    if ledger.changed:
        issues.add("inode-changed")
    groups, totals = {}, {}
    for (group, kind), bucket in categories.items():
        dest = groups.setdefault(group, {}) if group else totals
        dest[kind] = bucket
    report = dict(**ledger.result(), groups=groups, categories=totals,
                  directory_bytes=directory_bytes, entries=entries)
    if collect and role == "control":
        report["qa_retention"] = ledger.qa_retention()
    if collect and role == "packages":
        report["accounting"] = ledger.accounting()
        report["group_allocations"] = ledger.group_allocations()
        for key in sorted(namespaces):
            groups.setdefault(key, {})
            report["group_allocations"].setdefault(key, dict(allocated_unique_bytes=0, exclusive_bytes=0,
                                                               shared_outside_group_bytes=0, unknown_bytes=0))
    return digest.hexdigest(), issues, report


def _automatic_maintenance(root_fd):
    """Report only typed status fields, never worker diagnostics or commands."""
    descriptors = []
    opened = []
    parent = root_fd
    mount = _mount(root_fd)
    try:
        for index, name in enumerate(("runtime-control", "runtime-service", "cache-maintenance.json")):
            flags = os.O_DIRECTORY if index < 2 else os.O_NONBLOCK
            fd = os.open(name, os.O_RDONLY | os.O_NOFOLLOW | flags, dir_fd=parent)
            descriptors.append(fd)
            meta = os.fstat(fd)
            if _mount(fd) != mount:
                return {"state": "unknown"}
            opened.append((parent, name, _stamp(meta)))
            parent = fd
        if not stat.S_ISREG(meta.st_mode) or meta.st_nlink != 1 or not 0 < meta.st_size <= 2 * 1024**2:
            return {"state": "unknown"}
        raw = os.pread(fd, meta.st_size, 0)
        if len(raw) != meta.st_size or any(
                _stamp(os.stat(name, dir_fd=base, follow_symlinks=False)) != stamp
                for base, name, stamp in opened):
            return {"state": "unknown"}
        proof = json.loads(raw)
        if (not isinstance(proof, dict) or proof.get("schema") != "fullmag.automatic-cache-maintenance.v1"
                or not re.fullmatch("[a-f0-9]{64}", str(proof.get("unit_key")))
                or not re.fullmatch("[a-f0-9]{32}", str(proof.get("attempt")))
                or proof.get("state") not in ("scheduled", "running", "deferred-busy", "failed",
                                               "interrupted", "succeeded")):
            return {"state": "unknown"}
        result = {k: proof[k] for k in ("unit_key", "attempt", "state")}
        for key in ("retries", "exit_code"):
            if type(proof.get(key)) is int:
                result[key] = proof[key]
        for key in ("started_at", "finished_at"):
            if isinstance(proof.get(key), str) and re.fullmatch(r"[0-9T.:+Z-]{10,40}", proof[key]):
                result[key] = proof[key]
        if result["state"] == "succeeded":
            inner = proof.get("result")
            if not isinstance(inner, dict) or inner.get("schema") != "fullmag.package-maintenance.v1":
                return {"state": "unknown"}
            shared = inner.get("shared_cache")
            if shared is not None and not isinstance(shared, dict):
                return {"state": "unknown"}
            scope = (shared or {}).get("state")
            if (shared or {}).get("gc_action") in ("scanned", "coalesced"):
                result["shared_gc_action"] = shared["gc_action"]
                if type(shared.get("gc_recorded")) is bool:
                    result["shared_gc_recorded"] = shared["gc_recorded"]
            if scope == "no-op" and (isinstance(shared.get("preview"), dict) or shared.get("preview_only") is True):
                result["shared_preview"] = True
            if scope == "deferred-busy" or inner.get("state") == "deferred-busy":
                result["state"] = "deferred-busy"
            elif (inner.get("state") != "succeeded" or scope not in (None, "succeeded", "no-op")
                  or result.get("exit_code") != 0):
                return {"state": "unknown"}
        return result
    except FileNotFoundError:
        return {"state": "unobserved"}
    except (OSError, ValueError, RecursionError):
        return {"state": "unknown"}
    finally:
        for fd in reversed(descriptors):
            os.close(fd)


def _capacity(fd):
    # This file is streamed to existing, possibly older images as a standalone
    # read-only probe. No accounting or admission code runs in the reader.
    fs = os.fstatvfs(fd)
    if (fs.f_frsize <= 0 or not 0 <= fs.f_bavail <= fs.f_blocks
            or not 0 <= fs.f_favail <= fs.f_files):
        raise ValueError("Unusable filesystem capacity evidence")
    return dict(device=os.fstat(fd).st_dev, mount_namespace=os.stat("/proc/self/ns/mnt").st_ino,
                mount_id=_mount(fd), total_bytes=fs.f_blocks * fs.f_frsize, total_inodes=fs.f_files,
                free_bytes=fs.f_bavail * fs.f_frsize, free_inodes=fs.f_favail)


def scan_tree(root, *, role="packages", candidates=frozenset(), mode="deep"):
    """Read capacity or add two metadata passes. Neither authorizes a write."""
    root = Path(root)
    if (not root.is_absolute() or ".." in root.parts or role not in ("packages", "control", "cargo", "pnpm")
            or mode not in ("fast", "deep")):
        raise ValueError("Invalid inventory scope")
    fd = os.open(root, os.O_DIRECTORY | os.O_RDONLY | os.O_NOFOLLOW)
    try:
        initial = os.fstat(fd)
        before = _capacity(fd)
        digest, issues, report = None, set(), dict(estimated_reclaimable_bytes=0)
        if mode == "deep":
            digest, issues, report = _pass(fd, role, candidates, collect=True)
            other, later, _ = _pass(fd, role, (), collect=False)
            issues |= later
            if digest != other or _stamp(initial) != _stamp(root.lstat()):
                issues.add("snapshot-changed")
            if issues:
                if role == "packages":
                    report["group_allocations"] = report["accounting"] = None
                elif role == "control":
                    report["qa_retention"].update(review_required=True, retained_reason="unstable-observation")
                report.update(estimated_reclaimable_bytes=0, pinned_bytes=0,
                              unknown_bytes=report["allocated_unique_bytes"])
        if role == "control":
            report["automatic_maintenance"] = _automatic_maintenance(fd)
        after = _capacity(fd) if mode == "deep" else before
        if not os.path.samestat(initial, root.lstat()):
            raise ValueError("Inventory mount changed")
        return dict(schema="fullmag.storage-measurement.v1", role=role, mode=mode, metadata_sha256=digest,
                    quality="unstable" if issues else "stable", issues=sorted(issues),
                    free_before=before["free_bytes"], free_after=after["free_bytes"],
                    capacity=dict(**after, changed_during_scan=before != after,
                                  free_inodes_before=before["free_inodes"]),
                    physical_recovery="unverified", **report)
    finally:
        os.close(fd)


if __name__ == "__main__":
    print(json.dumps(scan_tree(sys.argv[1], role=sys.argv[2], mode=sys.argv[3]), sort_keys=True))
