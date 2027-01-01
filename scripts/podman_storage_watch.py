"""Finite rootless Podman observations. No pruning, service starts or host logs."""
from __future__ import annotations

import argparse
import datetime as dt
import hashlib
import json
import os
import re
import stat
import time
import uuid

import docker_disk_budget as disk
from docker_engine_inventory import engine_scope, podman_graph_capacity
from docker_storage_inventory import scan_storage
from podman_admission import coordinator, identity, metadata_volume

DAYS = 14
DAY = 86400
MAX_BYTES = 256 * 1024
SCHEMA = "fullmag.podman-storage-watch.v1"


def slot(start, now):
    if now < start:
        raise ValueError("clock predates watch")
    return (now - start) // DAY


def summary(samples):
    missing = sorted(set(range(DAYS + 1)) - samples.keys())
    uncertain = sorted(k for k, v in samples.items() if v["quality"] != "stable")
    return dict(observed_days=sorted(samples), missing_days=missing, uncertain_days=uncertain,
                complete=not missing and not uncertain, authorizes_deletion=False)


def path_for(root, day):
    return root / f"day-{day:02d}.json"


def publish(root, day, value):
    data = json.dumps(value, sort_keys=True, allow_nan=False).encode() + b"\n"
    if len(data) > MAX_BYTES:
        raise ValueError("observation too large")
    temporary = root / (".pending-" + uuid.uuid4().hex)
    with os.fdopen(os.open(temporary, os.O_CREAT | os.O_EXCL | os.O_WRONLY | os.O_NOFOLLOW, 0o600), "wb") as fd:
        fd.write(data)
        fd.flush()
        os.fsync(fd.fileno())
    os.link(temporary, path_for(root, day), follow_symlinks=False)
    temporary.unlink()
    disk._sync(root)


def read(root, day, *, recover=False):
    with os.fdopen(os.open(path_for(root, day), os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK), "rb") as fd:
        info = os.fstat(fd.fileno())
        if (not stat.S_ISREG(info.st_mode) or info.st_uid != os.getuid()
                or info.st_mode & 0o077 or info.st_size > MAX_BYTES):
            raise ValueError("untrusted observation")
        # Only the writer holding the run directory lock may finish link/unlink.
        if recover and info.st_nlink == 2:
            pairs = [p for p in root.iterdir() if re.fullmatch(r"\.pending-[0-9a-f]{32}", p.name)
                     and os.path.samestat(info, p.lstat())]
            if len(pairs) == 1 and os.path.samestat(info, path_for(root, day).lstat()):
                pairs[0].unlink()
                disk._sync(root)
                info = os.fstat(fd.fileno())
        if info.st_nlink != 1:
            raise ValueError("untrusted observation")
        return json.loads(fd.read(MAX_BYTES + 1))


def package(row):
    measurement = row["measurement"] or {}
    accounting = measurement.get("accounting") if measurement.get("quality") == "stable" else None
    return dict(accounting=accounting, id=hashlib.sha256(row["name"].encode()).hexdigest()[:24],
                classification=row["classification"], quality=measurement.get("quality", "unknown"),
                unresolved=len(row.get("unresolved_groups", ())) if measurement else None,
                groups=len(measurement.get("groups", {})) if measurement else None,
                **{k: measurement.get(k) for k in ("allocated_unique_bytes", "logical_bytes",
                                                   "directory_bytes", "unknown_bytes", "pinned_bytes")})


def package_change(before, after):
    """Compare disjoint owner totals without comparing inode numbers across scans."""
    if before["id"] != after["id"]:
        return None
    for sample in (before, after):
        a = sample.get("accounting")
        if (sample["quality"] != "stable" or sample["unknown_bytes"] != 0 or not a
                or sum(a["by_owner"].values()) != sample["allocated_unique_bytes"]
                or sample["logical_bytes"] - a["duplicate_logical_bytes"]
                + a["allocation_delta_bytes"] != sample["allocated_unique_bytes"]):
            return None
    left, right = before["accounting"], after["accounting"]
    delta = {key: after[key] - before[key] for key in ("logical_bytes", "allocated_unique_bytes")}
    for key in ("duplicate_logical_bytes", "allocation_delta_bytes"):
        delta[key] = right[key] - left[key]
    old, new = left["by_owner"], right["by_owner"]
    delta["by_owner"] = {k: new.get(k, 0) - old.get(k, 0) for k in old.keys() | new.keys()
                         if old.get(k, 0) != new.get(k, 0)}
    # A stable namespace inventory can include legacy groups of unknown ownership.
    # Preserve the block delta without asserting who is responsible for it.
    if before.get("unresolved") == after.get("unresolved") == 0:
        delta["attribution"] = "resolved-groups"
    else:
        delta["attribution"] = "namespace-only"
        delta["by_namespace"] = delta.pop("by_owner")
    delta["cache_added"] = sorted(right["cache"].keys() - left["cache"].keys())
    delta["cache_removed"] = sorted(left["cache"].keys() - right["cache"].keys())
    return delta


def changes(samples):
    result = {}
    for day, sample in sorted(samples.items()):
        if day - 1 not in samples:
            continue
        previous = samples[day - 1]
        if (sample["store"] != previous["store"] or sample["volume_list_changed"]
                or previous["volume_list_changed"]):
            continue
        if "volume_bytes" in sample:
            a, b = previous["volume_bytes"], sample["volume_bytes"]
            result[day] = {name: b.get(name, 0) - a.get(name, 0) for name in sorted(a.keys() | b.keys())}
            continue
        old = {row["id"]: row for row in previous["packages"]}
        result[day] = {row["id"]: package_change(old[row["id"]], row)
                       for row in sample["packages"] if row["id"] in old}
    return result


def stable(packages, before, after, parent, *, parent_required=True):
    # A native Linux store has no outer drive. A missing WSL reading stays partial.
    readings = (before, after) if parent_required is False and parent is None else (before, after, parent)
    return bool(packages and all(type(value) is int and value >= 0 for value in readings)
                and all(row["quality"] == "stable" and row["unresolved"] == 0
                        and row["unknown_bytes"] == 0 for row in packages))


def sample(binding):
    graph = podman_graph_capacity(binding)
    report = scan_storage(binding, "packages", "deep")
    packages = [package(row) for row in report["volumes"]]
    after = (report["disk_budget"].get("podman_graph_root") or {}).get("available_bytes")
    state = "partial"
    ledger = parent = None
    try:
        domain, _ = coordinator(binding, create=False)
        if domain is not None:
            capacity = domain.observe()
            parent = capacity.parent_free_bytes
            if (domain.journal_root / "maintenance-v1").is_dir():
                ledger = disk.inspect_budget(domain)
                if not report["volume_list_changed"] and stable(
                        packages, graph["available_bytes"], after, parent, parent_required=capacity.parent_required):
                    state = "stable"
    except (OSError, ValueError, RuntimeError):
        state = "partial"
    binding.recheck()
    return dict(quality=state, packages=packages, reservations=ledger,
                graph_available_bytes=graph["available_bytes"], parent_available_bytes=parent,
                graph_available_inodes=graph["available_inodes"],
                graph_after_bytes=after,
                volume_list_changed=report["volume_list_changed"])


def timestamp(value):
    return dt.datetime.fromtimestamp(value, dt.timezone.utc).isoformat()


def _daily_sample(binding, day, start, now, *, allocations=False):
    """Retry transient scans before sealing a slot. Never rewrite a published day."""
    attempts = []
    if getattr(binding, "engine", None) == "podman" and allocations:
        from podman_retention_audit import measure
        return dict(schema=SCHEMA, day=day, epoch=now, observed_utc=timestamp(now), store=binding.store_sha256,
                    late_seconds=now - start - day * DAY, prior_attempts=[], **measure(binding))
    observed = sample(binding)
    for delay in (5, 15):
        if (not observed["volume_list_changed"] and observed["packages"]
                and all(row["quality"] == "stable" for row in observed["packages"])):
            break  # Owner or capacity uncertainty alone does not warrant more I/O.
        if slot(start, int(time.time()) + delay) != day:
            break
        time.sleep(delay)
        retry = int(time.time())
        if slot(start, retry) != day:
            break
        attempts.append(dict(epoch=now, quality=observed["quality"],
                             volume_list_changed=observed["volume_list_changed"],
                             package_qualities=[row["quality"] for row in observed["packages"]]))
        now, observed = retry, sample(binding)
    return dict(schema=SCHEMA, day=day, epoch=now, observed_utc=timestamp(now), store=binding.store_sha256,
                late_seconds=now - start - day * DAY, prior_attempts=attempts, **observed)


def run(binding, args):
    if os.name != "posix":
        raise ValueError("Podman storage observation requires POSIX ownership and flock")
    import fcntl

    if (binding.engine != "podman" or binding.store_sha256 != args.store or
            not re.fullmatch("[a-z0-9-]{1,48}", args.run)):
        raise ValueError("wrong Podman store or invalid observation name")
    volume = metadata_volume(binding, "disk-watch", create=args.action == "start")
    if volume is None or volume[1] != args.store:
        raise ValueError("watch must use the pinned primary Podman store")
    base = volume[0]
    root = base / args.run
    if args.action == "start":
        root.mkdir(mode=0o700, exist_ok=True)
        disk._sync(base)
    if root.resolve(strict=True) != root or root.stat().st_dev != base.stat().st_dev:
        raise ValueError("unsafe observation root")
    fd = os.open(root, os.O_DIRECTORY | os.O_RDONLY | os.O_NOFOLLOW)
    try:
        # Published records are immutable. Status must not wait on a deep scan or
        # repair an incomplete publication while the writer owns the directory.
        if args.action != "status":
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        pinned = os.fstat(fd)
        if pinned.st_uid != os.getuid() or pinned.st_mode & 0o077:
            raise ValueError("unsafe observation permissions")
        allocation_mode = getattr(args, "allocations", False) is True
        samples = {}
        for day in range(DAYS + 1):
            try:
                item = read(root, day, recover=args.action != "status")
            except FileNotFoundError:
                continue
            if (item["day"], item["store"], item["schema"]) != (day, args.store, SCHEMA):
                raise ValueError("observation identity changed")
            if ("volume_bytes" in item) != allocation_mode:
                raise ValueError("observation scope mismatch")
            samples[day] = item
        now = int(time.time())
        if not samples and args.action != "start":
            raise ValueError("start the baseline first")
        start = samples[0]["epoch"] if samples else now
        day = slot(start, now)
        if any(slot(start, record["epoch"]) != k for k, record in samples.items()):
            raise ValueError("observation timestamps disagree")
        if args.action == "start" and samples and day:
            raise ValueError("watch already running")
        if args.action != "status" and day <= DAYS and day not in samples:
            item = _daily_sample(binding, day, start, now, allocations=allocation_mode)
            if day == 0:
                start = item["epoch"]
                item["late_seconds"] = 0
            if identity(root) != (pinned.st_dev, pinned.st_ino) or root.resolve(strict=True) != root:
                raise ValueError("observation root changed")
            # Keep the original aggregate sample even for very large inventories.
            if len(json.dumps(item, sort_keys=True, allow_nan=False).encode()) >= MAX_BYTES:
                for row in item["packages"]:
                    row["accounting"] = None
                item["accounting_omitted"] = "size-limit"
            publish(root, day, item)
            samples[day] = item
        if identity(root) != (pinned.st_dev, pinned.st_ino) or root.resolve(strict=True) != root:
            raise ValueError("observation root changed")
        return dict(**summary(samples), start_epoch=start, start_utc=timestamp(start),
                    due_utc=timestamp(start + DAYS * DAY), changes=changes(samples), days=samples)
    finally:
        os.close(fd)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=("start", "sample", "status"))
    parser.add_argument("--allocations", action="store_true")
    parser.add_argument("--store", required=True)
    parser.add_argument("--main-checkout")
    parser.add_argument("--run", required=True)
    args = parser.parse_args()
    with engine_scope(args.main_checkout) as binding:
        print(json.dumps(run(binding, args), sort_keys=True))


if __name__ == "__main__":
    main()
