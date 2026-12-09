"""Confirm a cache publication failure in a retired group before the next Compose start."""
from functools import partial
from pathlib import PurePosixPath
import re
import shlex
import time

from docker_build_control import BuildControlError, cache_publication_lock, canonical, docker_capture
from docker_volume_activation_reconcile import _validate_helper_logged, _wait_for_helper_exit
from docker_volume_empty_api_abort import SHA, TOKEN, decode, sha
from docker_volume_network_failure_reconcile import _identity_and_control
from docker_volume_offline_reconcile import _control_raw
from docker_volume_stop_diagnostic import _publish_helper_reconciliation, _read_from_original_helper

PROOF_NAME = "retired-cache-timeout-proof.json"
WRITE_TIMEOUT = "Docker observation exceeded its time/output budget during write_bytes (timeout=90s); daemon resources retained"
COMPONENT = re.compile(r"[A-Za-z0-9._-]{1,255}")


def require(condition, reason):
    if not condition:
        raise BuildControlError("Retired cache timeout: " + reason)


def _raw(value):
    return canonical(value) + b"\n"


def _observe_attempt(control, selected, attempt, helper, receipt_sha, archive_sha):
    from docker_volume_retired_cache_timeout_probe import observe
    # The development image periodically runs a Docker healthcheck in this helper.
    # An occupied snapshot supplies no evidence. Start a full new observation.
    for sample in range(5):
        try:
            return observe(control, selected, attempt, helper, receipt_sha, archive_sha)
        except BuildControlError as error:
            if str(error) != "Retired cache timeout: an active exec remains on the original helper" or sample == 4:
                raise
            time.sleep(0.5)


def _path(control, relative):
    require(isinstance(relative, str) and 0 < len(relative) <= 1024, "invalid evidence path")
    path = PurePosixPath(relative)
    require(not path.is_absolute() and str(path) == relative and path.parts
            and all(part not in {".", ".."} and COMPONENT.fullmatch(part) for part in path.parts),
            "evidence path escapes the selected control volume")
    return shlex.quote(control.path(relative))


def publication_guard(control, root, plan):
    """Recheck file bytes, missing publications and directory membership in the original helper."""
    files, absent, directories = plan["files_sha256"], plan["absent_paths"], plan["directory_entries"]
    require(isinstance(files, dict) and isinstance(absent, list) and isinstance(directories, dict)
            and len(files) + len(absent) + len(directories) <= 1024, "invalid evidence inventory")
    require({root + "/receipt.json", root + "/backend-cache.json", "backend/group-storage.json",
             "development/current.json"}.issubset(files) and {root + "/compose.json",
             root + "/group-ledger.json"}.issubset(absent) and set(files).isdisjoint(absent),
            "incomplete cache, previous development, or Compose boundary")
    inodes = plan.get("directory_inodes")
    require(isinstance(inodes, dict) and set(inodes) == set(directories), "directory inode evidence is incomplete")
    lines = ["verify_retired_cache() {"]
    for path, digest in sorted(files.items()):
        require(isinstance(digest, str) and SHA.fullmatch(digest), "invalid retained-file SHA-256")
        lines.append("  cache_file " + _path(control, path) + " " + digest + " || return 1")
    for path in sorted(absent):
        require(path != root + "/" + PROOF_NAME, "partial proof cannot be an absence pin")
        lines.append("  cache_absent " + _path(control, path) + " || return 1")
    for path, names in sorted(directories.items()):
        require(isinstance(names, list) and all(isinstance(name, str) and name not in {".", ".."}
                and COMPONENT.fullmatch(name) for name in names) and len(names) == len(set(names)),
                "invalid directory membership")
        digest = sha(b"".join(name.encode("ascii") + b"\0" for name in sorted(names)))
        # A previous interrupted confirmation may already have published this exact proof.
        omit = PROOF_NAME if path == root else ""
        inode = inodes[path]
        require(isinstance(inode, str) and re.fullmatch(r"[0-9]+:[0-9]+", inode), "invalid directory device or inode")
        lines.append("  cache_dir " + _path(control, path) + " " + digest + " " + shlex.quote(omit) + " " + inode + " || return 1")
    lines.append("}")
    functions = r"""
cache_file() {
  test -f "$1" && test ! -L "$1" && test "$(readlink -f -- "$1")" = "$1" &&
    test "$(stat -c %h -- "$1")" = 1 && test "$(sha256sum -- "$1" | cut -d' ' -f1)" = "$2" || return 1
}
cache_absent() {
  test ! -e "$1" && test ! -L "$1" && test "$(realpath -m -- "$1")" = "$1" || return 1
}
cache_dir() {
  test -d "$1" && test ! -L "$1" && test "$(readlink -f -- "$1")" = "$1" &&
    test "$(stat -c %d:%i -- "$1")" = "$4" || return 1
  local digest
  digest=$(find "$1" -mindepth 1 -maxdepth 1 ! -name "$3" -printf '%f\0' | LC_ALL=C sort -z | sha256sum | cut -d' ' -f1) || return 1
  test "$digest" = "$2"
}
"""
    script = cache_publication_lock(control.path(root)) + functions + "\n".join(lines) + "\n"
    require(len(script.encode()) <= 64 * 1024, "publication guard exceeds its command budget")
    return script


def _verify_publication(control, helper, root, plan):
    script = publication_guard(control, root, plan) + "verify_retired_cache; printf 'VERIFIED\\n'"
    result = docker_capture("exec", "--user", "65532:65532", helper, "/bin/bash", "-euo", "pipefail", "-c",
                            control._namespace_guard(script), timeout=90, allow_failure=True)
    require(result.returncode == 0 and result.stdout == b"VERIFIED\n",
            "the original helper cannot verify the cache publication boundary")


def _evidence(control, selected, args, helper, original_raw, plan):
    receipt = decode(original_raw)
    require(sha(original_raw) == args.receipt_sha256 and receipt.get("schema") == "fullmag.docker-build-operation.v1"
            and receipt.get("phase") == "development" and receipt.get("state") == "outcome-unknown-resources-retained"
            and receipt.get("attempt") == args.attempt and receipt.get("helper_container") == "fullmag-control-" + args.attempt
            and receipt.get("compose_project") == control.project and receipt.get("control_volume") == control.volume
            and isinstance(receipt.get("inputs"), dict) and receipt["inputs"].get("source_root") == str(selected)
            and receipt.get("error") == WRITE_TIMEOUT,
            "original development receipt, retained error, or source differs")
    require(isinstance(plan, dict) and plan.get("schema") == "fullmag.retired-cache-timeout-observation.v1"
            and plan.get("attempt") == args.attempt and plan.get("source_root") == str(selected)
            and plan.get("compose_project") == control.project and plan.get("control_volume") == control.volume
            and plan.get("helper_container_id") == helper and isinstance(helper, str) and SHA.fullmatch(helper)
            and plan.get("receipt_sha256") == args.receipt_sha256 and plan.get("archive_sha256") == args.archive_sha256,
            "observation pins differ from the selected operation, source, helper or archive")
    digest = sha(canonical({key: value for key, value in plan.items() if key != "plan_sha256"}))
    require(plan.get("plan_sha256") == digest and (not args.apply or args.expected_plan_sha256 == digest),
            "plan SHA-256 differs from the preview")
    proof_raw = _raw({"schema": "fullmag.retired-cache-timeout-proof.v1", "plan": plan})
    terminal_raw = _raw({**receipt, "state": "failed-confirmed", "original_receipt_sha256": args.receipt_sha256,
        "reconciliation": {"schema": "fullmag.retired-cache-timeout-reconciliation.v1",
                           "proof_sha256": sha(proof_raw), "plan_sha256": digest,
                           "archive_sha256": args.archive_sha256, "replacement_started": False}})
    require(len(proof_raw) + len(terminal_raw) <= 28 * 1024, "immutable proof exceeds publication size bound")
    return proof_raw, terminal_raw


def _completed(control, selected, args, root, read):
    original = read(root + "/receipt.json")
    proof = read(root + "/" + PROOF_NAME, optional=True)
    terminal = read(root + "/terminal.json", optional=True)
    require(proof is not None and terminal is not None, "no completed confirmation for the selected attempt")
    plan = decode(proof).get("plan")
    require(isinstance(plan, dict), "published confirmation has no plan")
    expected = _evidence(control, selected, args, plan.get("helper_container_id"), original, plan)
    require((proof, terminal) == expected, "published proof or failure terminal differs")
    return {"state": "failed-confirmed", "attempt": args.attempt, "plan_sha256": plan["plan_sha256"],
            "terminal_sha256": sha(terminal), "original_receipt_sha256": args.receipt_sha256,
            "replacement_started": False}


def reconcile(args):
    require(isinstance(args.attempt, str) and TOKEN.fullmatch(args.attempt)
            and all(isinstance(pin, str) and SHA.fullmatch(pin) for pin in (args.receipt_sha256, args.archive_sha256)),
            "complete development attempt, receipt and archive pins are required")
    require(bool(args.preview) != bool(args.apply) and (
        isinstance(args.expected_plan_sha256, str) and SHA.fullmatch(args.expected_plan_sha256)
        if args.apply else args.expected_plan_sha256 is None), "apply requires the exact preview digest")
    selected, _, control = _identity_and_control(args.source_root)
    root = "development/attempts/" + args.attempt
    offline = partial(_control_raw, control)
    active = offline("active", optional=True, maximum=256)
    if active is None:
        return _completed(control, selected, args, root, offline)
    require(active == (args.attempt + "\n").encode(), "another operation owns the control lease")
    image = decode(offline("image-dev/verified.json"))
    require(image.get("schema") == "fullmag.docker-build-operation.v1" and image.get("phase") == "image-dev"
            and image.get("state") == "succeeded" and image.get("compose_project") == control.project
            and image.get("control_volume") == control.volume and isinstance(image.get("image_id"), str)
            and re.fullmatch(r"sha256:[0-9a-f]{64}", image["image_id"]), "development helper image is not verified")
    # A fresh development operation leases its immutable development-base image.
    # The backend package image and the base image used for offline reads differ.
    control.image = image["image_id"]
    seed = {"root": root, "receipt": {"phase": "development", "attempt": args.attempt,
                                     "helper_container": "fullmag-control-" + args.attempt}}
    helper = control._inspect_operation_helper(seed)
    _validate_helper_logged(helper)
    held = partial(_read_from_original_helper, control, helper)
    if held(root + "/terminal.json", optional=True) is not None:
        result = _completed(control, selected, args, root, held)
        if args.apply:
            _wait_for_helper_exit(helper)
        return result
    original = held(root + "/receipt.json")

    def observe():
        return _observe_attempt(control, selected, args.attempt, helper, args.receipt_sha256, args.archive_sha256)

    plan = observe()
    proof, terminal = _evidence(control, selected, args, helper, original, plan)
    partial_proof = held(root + "/" + PROOF_NAME, optional=True)
    require(partial_proof is None or partial_proof == proof, "conflicting earlier confirmation proof")
    if args.preview:
        _verify_publication(control, helper, root, plan)
        return {"state": "preview-passed", "attempt": args.attempt, "plan_sha256": plan["plan_sha256"],
                "replacement_started": False}
    require(observe() == plan and control._inspect_operation_helper(seed, expected_id=helper) == helper
            and held("active") == active and held(root + "/receipt.json") == original,
            "control or Docker evidence changed since the first observation")
    _publish_helper_reconciliation(control, helper, root=root, active_sha256=sha(active),
        receipt_sha256=args.receipt_sha256, proof_raw=proof, terminal_raw=terminal,
        proof_name=PROOF_NAME, retired_cache_plan=plan)
    _wait_for_helper_exit(helper)
    return _completed(control, selected, args, root, offline)
