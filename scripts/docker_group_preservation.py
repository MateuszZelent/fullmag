"""Attest retained DEV control and ledger records. No export or deletion path."""
from __future__ import annotations

import hashlib
import re

from docker_build_control import BuildControlError, bounded_capture, canonical
from docker_dev_host import docker_argv
from docker_volume_drained_successor import ledger_read_script
from docker_volume_fresh_runtime import retained_archive_pin

SCHEMA = "fullmag.docker-control-preservation.v1"
BEFORE = "cache-retirement/control-before.json"
REASON = "control-and-ledger-require-independent-archive"
_CONTENT = ("private/backend", "private/frontend", "private/ledger", "runtime-control", "runtime-archives",
            "control_records")
_PINS = ("volume", "control", "operation_lock", "ledger_role", "ledger_root", "ledger_writer", "ledger_record")


def _require(ok, message):
    if not ok:
        raise BuildControlError("Control preservation: " + message)


# Only a pinned lease helper may observe an in-progress transaction. For a
# terminal replay take the original lock read-only and refuse any active token.
_SCRIPT = r"""
cd /control
directory() {
    test -d "$1"
    test ! -L "$1"
    test "$(readlink -e -- "$1")" = "$1"
}
inode() { stat -c '%d:%i' -- "$1"; }
regular() { test -f "$1"; test ! -L "$1"; test "$(stat -c %h -- "$1")" = 1; }
directory "$volume"
directory /control
test ! -L operation.lock
test -f operation.lock
pin=$(inode operation.lock)
test ! -L "$volume/operation.lock"
test "$(inode "$volume/operation.lock")" = "$pin"
exec 8<operation.lock
test "$(stat -Lc '%d:%i' /proc/self/fd/8)" = "$pin"
if test -n "$token"; then
    regular active
    test "$(stat -c %s active)" = 33
    test "$(cat active)" = "$token"
    if flock -n -E 88 8; then exit 70; else test "$?" = 88; fi
else
    flock -n 8
    test ! -e active
    test ! -L active
fi
printf '%s %s %s' "$(inode "$volume")" "$(inode /control)" "$pin"
for rel in private private/ledger private/ledger/ledger runtime-archives runtime-control; do
    test ! -L "$rel"
    if test -e "$rel"; then directory "/control/$rel"; fi
done
if test "$need_private" = 1; then directory /control/private/ledger; fi
if test -n "$generation"; then
    directory "/control/runtime-archives/$generation"
    test "$(inode runtime-archives/$generation)" = "$old_runtime"
    if test -n "$old_ledger"; then
        directory "/control/runtime-archives/$generation/group-ledger"
        test "$(inode runtime-archives/$generation/group-ledger)" = "$old_ledger"
        test "$(inode private/ledger/ledger)" = "$fresh_ledger"
    fi
fi
leaf=private/ledger/ledger
writer="$leaf/WRITER.lock"
record="$leaf/HOST_RESOURCE_LEDGER.json"
inventory="$leaf/HOST_INVENTORY_OWNER.lock"
test ! -L "$inventory"
if test -e "$inventory"; then
    regular "$inventory"
    exec 11<"$inventory"
    flock -n 11
    test "$(stat -Lc '%d:%i' /proc/self/fd/11)" = "$(inode "$inventory")"
fi
for rel in private/ledger "$leaf" "$writer" "$record"; do
    test ! -L "$rel"
    if test -e "$rel"; then printf ' %s' "$(inode "$rel")"; else printf ' -'; fi
done
for path in "$volume" /control/private/backend /control/private/frontend /control/private/ledger /control/runtime-control /control/runtime-archives; do
    test ! -L "$path"
    if test "$measure" = 1 && test -e "$path"; then
        directory "$path"
        bytes=$(du -x -s -B1 -- "$path" | cut -f1)
        printf ' %s' "$bytes"
    else printf ' 0'; fi
done
if test "$measure" = 1; then
    bytes=$(du -x -s -B1 --exclude=/control/private/backend --exclude=/control/private/frontend \
        --exclude=/control/private/ledger --exclude=/control/runtime-control --exclude=/control/runtime-archives \
        -- /control | cut -f1)
    printf ' %s' "$bytes"
else printf ' 0'; fi
printf '\n'
if test -e "$writer" || test -e "$record"; then
    read_ledger
elif test -d "$leaf"; then
    # Fresh roles may have an empty leaf. A partial ledger is never empty.
    first=$(find "$leaf" -mindepth 1 -maxdepth 1 -print -quit)
    test -z "$first"
fi
test "$(inode operation.lock)" = "$pin"
"""


def _script(control, operation, plan, archive, measure):
    attempt = ""
    if operation is not None:
        receipt = operation["receipt"]
        attempt = receipt.get("attempt")
        _require(receipt.get("phase") == "cache-retirement" and isinstance(attempt, str)
                 and re.fullmatch("[a-f0-9]{32}", attempt), "wrong operation token or phase")
    # Keep one implementation of the bounded, no-follow writer-lock protocol.
    ledger = ledger_read_script("/control/private/ledger")
    return (
        "read_ledger() {\n" + ledger + "\n}\n"
        + "volume=" + ("/registry" if control.namespace else "/control") + "\n"
        + f"token={attempt}\nmeasure={int(measure)}\nneed_private={int(bool(plan.get('private_group_cache')))}\n"
        + "generation=" + archive.get("generation", "") + "\n"
        + "old_runtime=" + archive.get("archived_runtime_control_device_inode", "") + "\n"
        + "old_ledger=" + archive.get("archived_group_ledger_device_inode", "") + "\n"
        + "fresh_ledger=" + archive.get("fresh_group_ledger_device_inode", "") + "\n"
        + _SCRIPT
    )


def _read(control, operation, script):
    if operation is not None:
        identifier = control._assert_live_operation_helper(operation)
        command = [*docker_argv("exec"), "--user", "65532:65532", identifier, "/bin/bash",
                   "-euo", "pipefail", "-c", control._namespace_guard(script)]
    else:
        command = control.helper_args(script)
        index = command.index("--mount") + 1
        _require(",dst=/control," in command[index], "unexpected helper mount")
        command[index] += ",readonly"
    result = bounded_capture(command, data=b"", timeout=180, maximum=8 * 1024**2 + 4096)
    if operation is not None:
        _require(identifier == control._assert_live_operation_helper(operation), "helper identity changed")
    _require(not result.returncode and isinstance(result.stdout, bytes),
             "control, ledger, archive, or writer lock could not be verified")
    return result.stdout


def _ledger_digest(raw):
    if not raw:
        return None
    from docker_completed_cache_reconcile import CompletedCacheReconcileError, _json
    _require(len(raw) <= 8 * 1024**2, "oversized ledger")
    try:
        ledger = _json(raw, "host ledger")
    except CompletedCacheReconcileError as exc:
        raise BuildControlError("Control preservation: malformed ledger") from exc
    rows = ledger.get("reservations")
    _require(ledger.get("schema_version") == "host_resource_ledger.v4"
             and isinstance(rows, list) and all(isinstance(row, dict) and row.get("state") == "released"
                                               for row in rows), "active or unrecognized ledger")
    return hashlib.sha256(raw).hexdigest()


def critical_records(attempt):
    """Fixed subset for an independent readback test. Never a volume deletion manifest."""
    _require(isinstance(attempt, str) and re.fullmatch("[0-9a-f]{32}", attempt), "invalid attempt")
    return ("operation.lock", "private/ledger/ledger/WRITER.lock",
            "private/ledger/ledger/HOST_RESOURCE_LEDGER.json", "development/current.json",
            f"development/attempts/{attempt}/terminal.json")


def readback_digest(files):
    _require(isinstance(files, dict) and len(files) <= 16 and all(
        isinstance(key, str) and isinstance(raw, bytes) and len(raw) <= 8 * 1024**2
        for key, raw in files.items()), "invalid control readback")
    hashes = {key: hashlib.sha256(raw).hexdigest() for key, raw in files.items()}
    return hashlib.sha256(canonical(hashes)).hexdigest()


def verify_readback(files, expected_sha256, project, volume, attempt):
    """Verify externally pinned bytes only. Requires separate owner and consumer checks."""
    from docker_completed_cache_reconcile import CompletedCacheReconcileError, _json
    lock, writer, ledger, current, terminal = critical_records(attempt)
    _require(readback_digest(files) == expected_sha256 and set(files) == {lock, writer, ledger, current, terminal},
             "readback inventory or digest differs")
    _require(not files[lock] and not files[writer] and files[current] == files[terminal],
             "unexpected lock contents or current reference")
    digest = _ledger_digest(files[ledger])
    _require(digest is not None, "missing ledger")
    try:
        row = _json(files[terminal], "development terminal")
    except CompletedCacheReconcileError as exc:
        raise BuildControlError("Malformed development readback") from exc
    _require(row.get("schema") == "fullmag.docker-build-operation.v1" and row.get("phase") == "development"
             and row.get("attempt") == attempt and row.get("state") in {"succeeded", "failed-confirmed"}
             and row.get("compose_project") == project and row.get("control_volume") == volume,
             "unbound archived terminal")
    return dict(schema="fullmag.control-subset-readback.v1", attempt=attempt, sha256=expected_sha256,
                ledger_sha256=digest, records=len(files), removal_authorized=False)


def capture(control, operation, plan, *, measure, docker=None):
    """Pin critical inodes and the released ledger independently of cache receipts."""
    from docker_cache_retirement import _inspect_volume
    volume = _inspect_volume(control.volume, docker)
    _require(volume and all(volume["Labels"].get(k) == v for k, v in control.shared_labels.items()),
             "missing or foreign control volume")
    archive = retained_archive_pin(control)
    raw = _read(control, operation, _script(control, operation, plan, archive, measure))
    header, separator, ledger = raw.partition(b"\n")
    items = header.decode("ascii", "replace").split()
    _require(separator and len(items) == len(_PINS) + len(_CONTENT) + 1
             and all(re.fullmatch(r"[0-9]+:[0-9]+|-", item) for item in items[:len(_PINS)])
             and "-" not in items[:3] and all(re.fullmatch("[0-9]{1,20}", item)
                                              for item in items[len(_PINS):]), "invalid probe result")
    inodes = dict(zip(_PINS, items))
    digest = _ledger_digest(ledger)
    _require(all((inodes[key] != "-") == bool(digest) for key in ("ledger_writer", "ledger_record")),
             "partial ledger observation")
    drained = plan.get("group_close", {}).get("evidence", {}).get("ledger_sha256")
    if drained and plan.get("private_group_cache"):
        _require(drained == digest, "ledger differs from the managed stop")
    sizes = [int(item) for item in items[len(_PINS):]]
    return {
        "schema": SCHEMA, "state": "control_preserved", "reason": REASON,
        "retention": "indefinite-until-independent-export-and-authorization",
        "external_export": "not-implemented", "external_archive_verified": False, "removal_authorized": False,
        "content_scope": "independent-directory-allocations-in-current-namespace-not-additive",
        "measurement": "allocated-volume-bytes-before-terminal" if operation else "allocated-volume-bytes-on-replay",
        "allocated_bytes": sizes[0], "content_bytes": dict(zip(_CONTENT, sizes[1:])),
        "pin": {
            "control_volume": control.volume, "namespace": control.namespace,
            "namespace_registry_sha256": control.namespace_registry_sha256,
            "volume_sha256": hashlib.sha256(canonical({key: volume.get(key) for key in
                ("Name", "Driver", "Scope", "Labels", "Mountpoint", "CreatedAt", "Options")})).hexdigest(),
            "device_inode": inodes, "ledger_sha256": digest, "local_archive": archive or None,
        },
    }
