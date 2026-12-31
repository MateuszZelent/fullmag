"""Approved intra-package SONAME aliases, after Make and before store publication.

Only a verified ready publisher, under both the group's runtime lock and the
shared build-key claim, may enter this protocol. Ordinary interrupted Make and
historical candidate retirement keep their private-inode requirement.
"""
from __future__ import annotations

from collections import Counter
import hashlib
import json
import os
from pathlib import Path
import re
import stat


SCHEMA = "fullmag.dev-package-sonames.v1"
RECORD = "package-sonames-v1.json"
TEMPORARY = ".fullmag-soname-link"
FAMILIES = tuple(tuple(f"libfullmag_{family}.so{suffix}" for suffix in (".0.1.0", ".0", ""))
                 for family in ("fdm", "fem"))
# Historical .so.1 is still a valid private copy. Only current CMake names may link.
LIBRARIES = frozenset({"libfullmag_postprocess.so", *(name for family in FAMILIES for name in family),
                       *(family[-1] + ".1" for family in FAMILIES)})
REQUIRED_CHECKS = frozenset({
    "fdm-abi", "fem-abi", "preparer", "loader", "no-cow-consumer", "rollback",
    "interrupted-restore", "concurrent-fem-gc", "legacy-consumer-fence", "package-size",
})
# This gate is image-owned. Never turn it on via caller arguments or a receipt.
REVIEWED_QUALIFICATIONS: dict[str, dict[str, str]] = {}


def _digest(value):
    return hashlib.sha256(json.dumps(value, sort_keys=True, separators=(",", ":")).encode()).hexdigest()


def subject(identity):
    return _digest({"schema": SCHEMA, "families": FAMILIES, "toolchain": identity.get("toolchain"),
                    "build": identity.get("build"), "compiler_environment": identity.get("compiler_environment"),
                    "native_contracts": identity.get("native_contracts")})


def approval(identity):
    key = subject(identity)
    reports = REVIEWED_QUALIFICATIONS.get(key)
    if (not isinstance(reports, dict) or set(reports) != REQUIRED_CHECKS
            or any(not isinstance(sha, str) or not re.fullmatch("[0-9a-f]{64}", sha)
                   for sha in reports.values())):
        return None
    return {"schema": SCHEMA, "subject_sha256": key, "qualification_sha256": _digest(reports)}


def resolve_sibling(b, library_root: Path, child: Path) -> Path:
    """Resolve only a known chain of literal sibling names, never a generic path."""
    if child.parent != library_root:
        b._fail("native alias is outside the package library directory")
    for leaf, major, base in FAMILIES:
        edges = {base: {leaf, major, base + ".1"}, major: {leaf}}
        if child.name not in edges:
            continue
        while child.is_symlink():
            name = os.readlink(child)
            if name not in edges.get(child.name, ()):
                b._fail("unsupported native library alias target")
            child = library_root / name
        info = child.lstat()
        if not stat.S_ISREG(info.st_mode) or info.st_nlink != 1:
            b._fail("native library alias target must be private and regular")
        return child
    b._fail("unsupported native library alias")


def _stamp(info):
    return [info.st_dev, info.st_ino, info.st_uid, info.st_gid, info.st_mode, info.st_size, info.st_mtime_ns]


def _plan(b, records):
    mapping = {row["path"]: row for row in records}
    if len(mapping) != len(records):
        b._fail("duplicate SONAME package inventory")
    expected = {"lib/" + name for family in FAMILIES for name in family}
    if {name for name in mapping if name.startswith("lib/")} != expected | {"lib/libfullmag_postprocess.so"}:
        b._fail("unexpected SONAME package family")
    plan = []
    for family in FAMILIES:
        source, *targets = ["lib/" + name for name in family]
        for target in targets:
            if any(mapping[source][key] != mapping[target][key] for key in ("sha256", "size", "mode")):
                b._fail("SONAME aliases have different payloads or modes")
            plan.append((source, target))
    return plan


def _scan(b, candidate, records, origins, plan):
    """Derive progress from a prefix of exactly four replacements and one link."""
    import backend_shared_store as shared

    scratch = candidate / "lib" / TEMPORARY
    pending = scratch.exists() or scratch.is_symlink()
    extra = [{"path": "lib/" + TEMPORARY}] if pending else []
    b._assert_direct_candidate_inventory(candidate, records + extra, include_receipt=True)
    names = {row["path"] for row in records}
    if (not isinstance(origins, dict) or set(origins) != names
            or not all(isinstance(item, list) and len(item) == 7
                       and all(type(value) is int for value in item) for item in origins.values())
            or len({tuple(item[:2]) for item in origins.values()}) != len(names)):
        b._fail("SONAME intent does not bind independent original inodes")
    files = {path: shared.safe_path(candidate / path) for path in names}
    expected = dict(origins)
    cursor = 0
    for source, target in plan:
        if _stamp(files[target]) != origins[source]:
            break
        expected[target] = origins[source]
        cursor += 1
    if pending:
        if cursor == len(plan):
            b._fail("unexpected extra SONAME link")
        files["pending"] = shared.safe_path(scratch)
        expected["pending"] = origins[plan[cursor][0]]
    links = Counter(tuple(value[:2]) for value in expected.values())
    for name, info in files.items():
        if (_stamp(info) != expected[name] or info.st_nlink != links[(info.st_dev, info.st_ino)]
                or stat.S_IMODE(info.st_mode) not in (0o444, 0o555)):
            b._fail("SONAME package has changed or gained an external link")
    return cursor, pending, {name: {"identity": _stamp(info), "links": info.st_nlink}
                             for name, info in files.items()}


def _verify_completed(b, candidate, records, inventory, plan):
    import backend_shared_store as shared

    # Publication may already have linked the payload into the cache. Bind
    # every private name to its sealed inode, permitting only additional links.
    names = {row["path"] for row in records}
    if not isinstance(inventory, dict) or set(inventory) != names:
        b._fail("incomplete SONAME transaction inventory")
    files = {path: shared.safe_path(candidate / path) for path in names}
    counts = Counter((info.st_dev, info.st_ino) for info in files.values())
    if (len(counts) != len(names) - len(plan)
            or any(_stamp(files[source]) != _stamp(files[target]) for source, target in plan)):
        b._fail("SONAME transaction restored incorrect aliases")
    for row in records:
        name = row["path"]
        info = files[name]
        count = counts[(info.st_dev, info.st_ino)]
        if (info.st_nlink < count or stat.S_IMODE(info.st_mode) != shared._sealed_mode(row)
                or inventory[name] != {"identity": _stamp(info), "links": count}):
            b._fail("completed SONAME transaction identity differs")


def _persist(b, path, document):
    b._write_json(path, document, "SONAME package transaction")
    b._fsync_directory(path.parent, "SONAME transaction control")
    actual, _ = b._read_json(path, "SONAME transaction readback", 256 * 1024)
    if document != actual or path.lstat().st_nlink != 1:
        b._fail("SONAME transaction was not persisted")


def transact(b, package, build, candidate, receipt, *, recover=False):
    """The caller has validated the receipt, group mount and key under both locks."""
    import backend_shared_store as shared

    binding = receipt["shared_package"]
    inputs = binding["inputs"]
    selected = inputs.get("soname_aliases")
    if selected is None or binding.get("reuse") != "publisher":
        return
    unit = os.environ.get("FULLMAG_BACKEND_CACHE_UNIT_KEY", "")
    group = os.environ.get("FULLMAG_SHARED_BACKEND_GROUP")
    if (selected != approval(inputs) or shared.key_for(inputs) != binding.get("key")
            or os.environ.get("FULLMAG_PRIVATE_GROUP_STORAGE") != "group-volume-v1"
            or not re.fullmatch("[0-9a-f]{64}", unit) or group != "groups/" + unit
            or receipt.get("operation") != "direct-compose-build"):
        b._fail("unqualified SONAME transaction or group")
    marker = b._validate_candidate_marker(candidate, package, build, state="ready")
    records = receipt["artifacts"]
    raw, info = b._read_regular(candidate / "backend-build-receipt.json", "SONAME receipt", 8 * 1024**2)
    if (info.st_nlink != 1 or raw != b._canonical(receipt)
            or marker["artifact_inventory_sha256"] != b._sha256_bytes(b._canonical(records))):
        b._fail("SONAME ready candidate identity differs")
    plan = _plan(b, records)
    path = b.BACKEND_CONTROL_ROOT / RECORD
    owner = {"schema": SCHEMA, "group": group, "candidate": str(candidate), "key": binding["key"],
             "receipt_sha256": b._sha256_bytes(raw), "marker_sha256": b._sha256_bytes(b._canonical(marker))}
    previous = None
    if path.exists() or path.is_symlink():
        if shared.safe_path(path).st_nlink != 1:
            b._fail("SONAME transaction record is linked")
        previous, _ = b._read_json(path, "SONAME transaction record", 256 * 1024)
        if (previous.get("schema") != SCHEMA or previous.get("group") != group
                or previous.get("state") not in {"prepared", "completed"}):
            b._fail("foreign SONAME transaction record")
    if previous and previous["state"] == "prepared":
        if (not recover or any(previous.get(k) != v for k, v in owner.items())
                or set(previous) != set(owner) | {"state", "origins"}):
            b._fail("another SONAME transaction is pending")
        origins = previous["origins"]
    else:
        if recover and previous and previous.get("candidate") == str(candidate):
            if any(previous.get(k) != v for k, v in owner.items()):
                b._fail("completed SONAME transaction owner differs")
            _verify_completed(b, candidate, records, previous.get("inventory"), plan)
            return
        b._assert_direct_candidate_inventory(candidate, records, include_receipt=True)
        private = {record["path"]: shared.safe_path(candidate / record["path"]) for record in records}
        if any(info.st_nlink != 1 for info in private.values()):
            b._fail("unrecorded hardlinks before SONAME transaction")
        for source, target in plan:
            if any(getattr(private[source], field) != getattr(private[target], field)
                   for field in ("st_dev", "st_mode", "st_uid", "st_gid")):
                b._fail("SONAME alias permissions or owners differ")
        origins = {row["path"]: _stamp(shared._seal_artifact(candidate / row["path"], row)) for row in records}
        _persist(b, path, {**owner, "state": "prepared", "origins": origins})

    scratch = candidate / "lib" / TEMPORARY
    for _ in range(2 * len(plan) + 1):
        cursor, pending, inventory = _scan(b, candidate, records, origins, plan)
        if cursor == len(plan):
            break
        source, target = plan[cursor]
        if not pending:
            os.link(candidate / source, scratch, follow_symlinks=False)
        else:
            os.replace(scratch, candidate / target)
        b._fsync_directory(scratch.parent, "SONAME alias directory")
    else:
        b._fail("SONAME transaction did not converge")
    _persist(b, path, {**owner, "state": "completed", "inventory": inventory})
