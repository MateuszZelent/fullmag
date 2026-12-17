#!/usr/bin/env python3
"""Reconcile an initial DEV startup timeout before Compose/group-ledger creation.

Preview is read-only. Apply publishes a failure-only receipt after re-observing
that neither ``compose.json``, ``group-ledger.json``, nor any service
container/network was created while the original BuildControl helper retains its
active lease. Never deletes ``/control/active`` directly or interrupts services.
"""
from __future__ import annotations

import argparse
from copy import deepcopy
import json
import re
import time

from docker_build_control import (
    BuildControl,
    BuildControlError,
    bounded_capture,
    canonical,
    docker_capture,
)
from docker_volume_activation_reconcile import (
    _probe_helper_absence,
    _validate_helper,
    _validate_helper_logged,
)
from docker_volume_network_failure_reconcile import (
    _attempt_inventory_script,
    _container_inventory,
    _control_volume_evidence,
    _identity_and_control,
    _json,
    _prepared_input,
    _require_sha,
    validate_absent_publications,
    validate_container_inventory,
    validate_initial_artifacts,
    validate_network_absence,
)
from docker_volume_reconcile import digest, fingerprint, read_raw, require

SCHEMA = "fullmag.docker-development-precompose-timeout-reconciliation.v1"
OBSERVATION_SCHEMA = "fullmag.docker-development-precompose-timeout-observation.v1"
TOKEN = re.compile(r"[0-9a-f]{32}\Z")
EXPECTED_ERROR = (
    "Docker observation exceeded its time/output budget during docker_capture "
    "(timeout=30s); daemon resources retained"
)
# Pin the error text emitted by each known launcher revision. A later
# timeout setting must not widen recovery for other Docker operations.
GROUP_DAEMON_INFO_ERROR = (
    "Docker observation exceeded its time/output budget during docker_capture "
    "(timeout=120s); daemon resources retained"
)
FORBIDDEN_RECEIPT_KEYS = {
    "backend_container_id",
    "frontend_container_id",
    "backend_started_at",
    "backend_build_receipt_sha256",
    "backend_package_cache_hit",
    "startup",
    "url",
    "config_sha256",
    "backend_build_receipt",
    "provenance",
    "compose_preflight",
}


def validate_precompose_receipt(
    receipt: object,
    *,
    attempt: str,
    project: str,
    volume: str,
    identity: dict[str, str],
) -> str:
    """Authenticate an unknown pre-compose initial development receipt."""
    require(isinstance(receipt, dict), "Original development receipt is malformed")
    require(
        receipt.get("schema") == "fullmag.docker-build-operation.v1"
        and receipt.get("phase") == "development"
        and receipt.get("state") == "outcome-unknown-resources-retained"
        and receipt.get("attempt") == attempt
        and receipt.get("compose_project") == project
        and receipt.get("control_volume") == volume
        and receipt.get("helper_container") == "fullmag-control-" + attempt,
        "Only the exact unknown pre-compose initial development operation is admissible",
    )
    inputs = receipt.get("inputs")
    require(
        isinstance(inputs, dict)
        and inputs.get("source_root") == identity["source_root"]
        and inputs.get("source_project_id") == identity["project_id"]
        and inputs.get("source_worktree_id") == identity["worktree_id"]
        and inputs.get("source_checkout_kind") == identity["checkout_kind"],
        "Original development source identity differs from the selected checkout",
    )
    require(
        not (FORBIDDEN_RECEIPT_KEYS & set(receipt)),
        "Original receipt crossed a compose-preflight, container-creation, or publication boundary",
    )
    error = receipt.get("error")
    require(
        error == EXPECTED_ERROR
        or (error == GROUP_DAEMON_INFO_ERROR and receipt.get("ledger_profile") == "group-ledger-v1"),
        "Original error differs from the supported pre-compose daemon identity timeouts",
    )
    return error


def _publication_paths(attempt: str) -> dict[str, str]:
    require(isinstance(attempt, str) and TOKEN.fullmatch(attempt) is not None, "Invalid attempt")
    root = "development/attempts/" + attempt + "/reconciliation"
    return {
        "proof": root + "/precompose-timeout-proof.json",
        "result": root + "/result.json",
        "prepared": root + "/prepared.json",
    }


def _observe(
    control: BuildControl,
    identity: dict[str, str],
    args: argparse.Namespace,
) -> dict[str, object]:
    require(
        docker_capture("info", "--format", "{{.ID}}").stdout.decode().strip() == args.engine_id,
        "Docker engine identity differs from the operator pin",
    )
    volume_evidence = _control_volume_evidence(control)
    helper_name = "fullmag-control-" + args.attempt
    root = "development/attempts/" + args.attempt
    original_raw = read_raw(control, root + "/receipt.json")
    require(
        digest(original_raw) == args.receipt_sha256,
        "Original receipt digest differs from the operator pin",
    )
    original = _json(original_raw, "Original development receipt")
    timeout_error = validate_precompose_receipt(
        original,
        attempt=args.attempt,
        project=control.project,
        volume=control.volume,
        identity=identity,
    )
    require(
        read_raw(control, root + "/compose.json", optional=True) is None,
        "Pre-compose reconciliation refuses when compose.json already exists",
    )
    require(
        read_raw(control, root + "/group-ledger.json", optional=True) is None,
        "Pre-compose reconciliation refuses when group-ledger.json already exists",
    )

    helper, helper_id = _validate_helper(control, helper_name, args.attempt, phase="development")
    log_tail = _validate_helper_logged(helper_id)
    require(
        "READY\n" in log_tail and "LOGGED\n" in log_tail,
        "Original helper has not durably acknowledged its log",
    )
    helper_fingerprint = fingerprint(helper)
    helper_log_sha = digest(log_tail.encode("utf-8"))

    active = read_raw(control, "active")
    require(
        active == (args.attempt + "\n").encode(),
        "Original helper no longer owns the active marker",
    )
    publications = {
        "development/current.json": read_raw(control, "development/current.json", optional=True),
        "development/verified.json": read_raw(control, "development/verified.json", optional=True),
        root + "/terminal.json": read_raw(control, root + "/terminal.json", optional=True),
        root + "/unknown-receipt.json": read_raw(
            control, root + "/unknown-receipt.json", optional=True
        ),
        "backend/runtime-provenance.json": read_raw(
            control, "backend/runtime-provenance.json", optional=True
        ),
        "runtime-control/runtime-services/OWNER.json": read_raw(
            control, "runtime-control/runtime-services/OWNER.json", optional=True
        ),
        "runtime-control/runtime-service/process-tree.json": read_raw(
            control, "runtime-control/runtime-service/process-tree.json", optional=True
        ),
    }
    require(
        publications[root + "/unknown-receipt.json"] is None,
        "Pre-compose unknown receipt archive already exists",
    )
    absent = dict(publications)
    absent.pop(root + "/unknown-receipt.json")
    validate_absent_publications(absent, args.attempt)

    attempts_result = bounded_capture(
        control.helper_args(_attempt_inventory_script(control)), data=b"", timeout=60
    )
    require(attempts_result.returncode == 0, "Development attempt inventory could not be read")
    try:
        attempts = [
            tuple(line.split("\t", 1))
            for line in attempts_result.stdout.decode("utf-8", "strict").splitlines()
        ]
    except UnicodeDecodeError as error:
        raise BuildControlError("Development attempt inventory is not UTF-8") from error
    require(all(len(item) == 2 for item in attempts), "Development attempt inventory is malformed")
    validate_initial_artifacts(attempts, args.attempt)

    network_name = identity["network_name"]
    network_result = docker_capture("network", "inspect", network_name, allow_failure=True)
    network_error = validate_network_absence(
        network_result.returncode, network_result.stdout, network_result.stderr, network_name
    )
    containers = _container_inventory()
    inventory = validate_container_inventory(
        containers,
        helper_id=helper_id,
        helper_name=helper_name,
        project=control.project,
        network_name=network_name,
        identity=identity,
        control_volume=control.volume,
        control_mountpoint=volume_evidence["control_volume_mountpoint"],
    )

    require(read_raw(control, "active") == active, "Active ownership changed during observation")
    require(
        digest(read_raw(control, root + "/receipt.json")) == args.receipt_sha256,
        "Original receipt changed during observation",
    )
    require(
        read_raw(control, root + "/compose.json", optional=True) is None
        and read_raw(control, root + "/group-ledger.json", optional=True) is None,
        "compose.json or group-ledger.json appeared during observation",
    )

    return {
        "schema": OBSERVATION_SCHEMA,
        "attempt": args.attempt,
        "engine_id": args.engine_id,
        "source_root": identity["source_root"],
        "source_project_id": identity["project_id"],
        "source_worktree_id": identity["worktree_id"],
        "compose_project": control.project,
        "control_volume": control.volume,
        "receipt_sha256": args.receipt_sha256,
        "timeout_error": timeout_error,
        "network_absence_error": network_error,
        "network_name": network_name,
        "helper_id": helper_id,
        "helper_fingerprint": helper_fingerprint,
        "helper_log_sha256": helper_log_sha,
        **volume_evidence,
        "container_inventory": inventory,
        "development_attempts": attempts,
        "admission_scope": "precompose-timeout-failure-only-group-local",
    }


def _proof_bytes(observation: dict[str, object], original: dict[str, object]) -> bytes:
    return (
        canonical(
            {
                "schema": SCHEMA,
                "state": "failed-confirmed",
                "attempt": observation["attempt"],
                "original_receipt_sha256": observation["receipt_sha256"],
                "engine_id": observation["engine_id"],
                "compose_project": observation["compose_project"],
                "network_name": observation["network_name"],
                "network_absence_error": observation["network_absence_error"],
                "timeout_error": observation["timeout_error"],
                "helper_id": observation["helper_id"],
                "helper_fingerprint": observation["helper_fingerprint"],
                "helper_log_sha256": observation["helper_log_sha256"],
                "control_volume_fingerprint": observation["control_volume_fingerprint"],
                "control_volume_mountpoint": observation["control_volume_mountpoint"],
                "container_inventory": observation["container_inventory"],
                "development_attempts": observation["development_attempts"],
                "admission_scope": observation["admission_scope"],
                "original_error_sha256": digest(str(original["error"]).encode("utf-8")),
            }
        )
        + b"\n"
    )


def _failure_result(
    original_raw: bytes, proof_raw: bytes, observation: dict[str, object]
) -> bytes:
    result = deepcopy(_json(original_raw, "Original development receipt"))
    result.update(
        state="failed-confirmed",
        finished_at=time.time(),
        reconciliation={
            "schema": SCHEMA,
            "state": "failed-confirmed",
            "original_receipt_sha256": observation["receipt_sha256"],
            "proof_sha256": digest(proof_raw),
            "observation_sha256": digest(canonical(observation)),
            "resource_policy": "retained",
        },
        build_data_qualification="NOT VERIFIED",
    )
    return canonical(result) + b"\n"


def _cas_script(
    control: BuildControl,
    attempt: str,
    original_sha: str,
    proof_sha: str,
    result_sha: str,
    prepared_sha: str,
    prepared_documents: dict[str, bytes],
) -> str:
    root = control.path("development/attempts/" + attempt)
    current = control.path("development/current.json")
    verified = control.path("development/verified.json")
    receipt = root + "/receipt.json"
    terminal = root + "/terminal.json"
    archive = root + "/unknown-receipt.json"
    compose = root + "/compose.json"
    group_ledger = root + "/group-ledger.json"
    paths = _publication_paths(attempt)
    proof, result, prepared = (control.path(paths[key]) for key in ("proof", "result", "prepared"))
    lock = root + "/precompose-timeout-reconcile.lock"
    active = control.path("active")
    operation_lock = control.path("operation.lock")
    publish_targets = (receipt, current, terminal)

    expected = {archive: original_sha, proof: proof_sha, result: result_sha, prepared: prepared_sha}
    require(
        set(prepared_documents) == set(expected)
        and all(digest(prepared_documents[path]) == sha for path, sha in expected.items()),
        "Prepared failure documents differ from their exact pins",
    )

    owner_check = (
        f"test ! -L '{operation_lock}'; test -f '{operation_lock}'; "
        f"test $(stat -c %h '{operation_lock}') = 1; exec 8<'{operation_lock}'; "
        f"test \"$(stat -Lc '%d:%i' /proc/self/fd/8)\" = \"$(stat -Lc '%d:%i' '{operation_lock}')\"; "
        'if flock -n -E 72 8; then exit 73; else test "$?" = 72; fi; '
    )
    absent_checks = " ".join(
        f"test ! -L '{path}'; test ! -e '{path}';"
        for path in (
            compose,
            group_ledger,
            current,
            verified,
            terminal,
            lock,
            *expected.keys(),
        )
    )
    parent_checks = " ".join(
        f"test ! -L '{parent}'; test -d '{parent}'; "
        f"test \"$(readlink -f '{parent}')\" = '{parent}';"
        for parent in sorted(
            {
                "/".join(path.split("/")[:-1])
                for path in (active, operation_lock, receipt, current, verified, terminal, lock)
            }
        )
    )
    reconciliation = prepared.rsplit("/", 1)[0]
    preparation = (
        f"umask 027; test ! -L '{root}'; test -d '{root}'; "
        f"test \"$(readlink -f '{root}')\" = '{root}'; "
        f"test ! -L '{active}'; test -f '{active}'; test $(stat -c %h '{active}') = 1; "
        f"test ! -L '{receipt}'; test -f '{receipt}'; test $(stat -c %h '{receipt}') = 1; "
        + owner_check
        + f"test \"$(cat '{active}')\" = '{attempt}'; "
        + f"test \"$(sha256sum '{receipt}' | cut -d' ' -f1)\" = '{original_sha}'; "
        + absent_checks
        + f" test ! -L '{lock}'; test ! -e '{lock}'; set -C; exec 7>'{lock}'; set +C; flock -n 7; "
        + f"test ! -L '{reconciliation}'; "
        + f"if test -e '{reconciliation}'; then test -d '{reconciliation}'; "
        + f"test \"$(readlink -f '{reconciliation}')\" = '{reconciliation}'; fi; "
        + f"mkdir -p '{reconciliation}'; "
    )
    for path in prepared_documents:
        parent = path.rsplit("/", 1)[0]
        preparation += (
            "IFS= read -r payload; "
            f"t=$(mktemp '{parent}/.precompose-proof.XXXXXXXX'); "
            "printf '%s' \"$payload\" | base64 -d > \"$t\"; unset payload; "
            f"test \"$(sha256sum \"$t\" | cut -d' ' -f1)\" = '{expected[path]}'; "
            f"sync \"$t\"; ln -T -- \"$t\" '{path}'; rm -- \"$t\"; sync '{parent}'; "
        )
    script = (
        preparation
        + parent_checks
        + " "
        + f"test \"$(cat '{active}')\" = '{attempt}'; "
        + f"test \"$(sha256sum '{receipt}' | cut -d' ' -f1)\" = '{original_sha}'; "
        + f"test \"$(sha256sum '{archive}' | cut -d' ' -f1)\" = '{original_sha}'; "
        + f"test \"$(sha256sum '{proof}' | cut -d' ' -f1)\" = '{proof_sha}'; "
        + f"test \"$(sha256sum '{result}' | cut -d' ' -f1)\" = '{result_sha}'; "
        + f"test \"$(sha256sum '{prepared}' | cut -d' ' -f1)\" = '{prepared_sha}'; "
        + f"test ! -L '{compose}'; test ! -e '{compose}'; "
        + f"test ! -L '{group_ledger}'; test ! -e '{group_ledger}'; "
        + f"test ! -L '{current}'; test ! -e '{current}'; "
        + f"test ! -L '{verified}'; test ! -e '{verified}'; "
        + f"test ! -L '{terminal}'; test ! -e '{terminal}'; "
        + owner_check
        + "for p in "
        + " ".join("'" + p + "'" for p in publish_targets)
        + "; do "
        + 'test ! -L "$p"; parent=$(dirname "$p"); '
        + 'test "$(readlink -f "$parent")" = "$parent"; '
        + f"if test \"$p\" = '{receipt}'; then "
        + f"test -f \"$p\"; test $(stat -c %h \"$p\") = 1; "
        + f"test \"$(sha256sum \"$p\" | cut -d' ' -f1)\" = '{original_sha}'; "
        + 'else test ! -e "$p"; fi; '
        + 't=$(mktemp "$parent/.precompose-failure.XXXXXXXX"); '
        + f"cat '{result}' > \"$t\"; sync \"$t\"; mv -T -- \"$t\" \"$p\"; sync \"$parent\"; "
        + "done"
    )
    require(
        len(script.encode("utf-8")) <= 24 * 1024,
        "Pre-compose failure transaction exceeds the bounded helper command size",
    )
    return script


def reconcile(args: argparse.Namespace) -> dict[str, object]:
    require(
        isinstance(args.attempt, str) and TOKEN.fullmatch(args.attempt) is not None,
        "A lowercase initial development attempt token is required",
    )
    _require_sha(args.receipt_sha256, "receipt-sha256")
    require(
        isinstance(args.engine_id, str)
        and args.engine_id
        and len(args.engine_id) <= 256
        and "\x00" not in args.engine_id,
        "engine-id is not a bounded Docker engine identity",
    )
    _, identity, control = _identity_and_control(args.source_root)
    first = _observe(control, identity, args)
    time.sleep(0.5)
    second = _observe(control, identity, args)
    require(
        canonical(second) == canonical(first),
        "Full Docker/control observation changed during the stability window",
    )

    root = "development/attempts/" + args.attempt
    original_raw = read_raw(control, root + "/receipt.json")
    require(
        digest(original_raw) == args.receipt_sha256,
        "Original receipt changed after stable observation",
    )
    original = _json(original_raw, "Original development receipt")
    proof_raw = _proof_bytes(second, original)
    result_raw = _failure_result(original_raw, proof_raw, second)
    paths = _publication_paths(args.attempt)
    proof_relative, result_relative, prepared_relative = (
        paths[key] for key in ("proof", "result", "prepared")
    )
    prepared_raw = (
        canonical(
            {
                "schema": SCHEMA,
                "attempt": args.attempt,
                "original_receipt_sha256": args.receipt_sha256,
                "proof_sha256": digest(proof_raw),
                "result_sha256": digest(result_raw),
            }
        )
        + b"\n"
    )
    summary = {
        "state": "validated-only",
        "attempt": args.attempt,
        "compose_project": control.project,
        "network_name": identity["network_name"],
        "receipt_sha256": args.receipt_sha256,
        "result_sha256": digest(result_raw),
        "proof_sha256": digest(proof_raw),
        "engine_id": args.engine_id,
        "apply": bool(args.apply),
        "helper_state": "running",
    }
    if not args.apply:
        return summary

    for relative in (
        root + "/compose.json",
        root + "/group-ledger.json",
        root + "/unknown-receipt.json",
        proof_relative,
        result_relative,
        prepared_relative,
        root + "/precompose-timeout-reconcile.lock",
        "development/current.json",
        "development/verified.json",
        root + "/terminal.json",
    ):
        require(
            read_raw(control, relative, optional=True) is None,
            "An earlier publication, compose, group-ledger, or reconciliation artifact exists",
        )

    publication_documents = [
        (root + "/unknown-receipt.json", original_raw),
        (proof_relative, proof_raw),
        (result_relative, result_raw),
        (prepared_relative, prepared_raw),
    ]
    prepared_documents = {control.path(rel): payload for rel, payload in publication_documents}

    final_observation = _observe(control, identity, args)
    require(
        canonical(final_observation) == canonical(second),
        "Resources or ownership changed immediately before failure publication",
    )
    committed = bounded_capture(
        control.helper_args(
            _cas_script(
                control,
                args.attempt,
                args.receipt_sha256,
                digest(proof_raw),
                digest(result_raw),
                digest(prepared_raw),
                prepared_documents,
            )
        ),
        data=_prepared_input(prepared_documents),
        timeout=90,
    )
    require(
        committed.returncode == 0,
        "Failure publication outcome is unknown; preserve exact attempt and inspect its receipts: "
        + committed.stderr.decode("utf-8", "replace")[-1024:],
    )
    for relative in (root + "/receipt.json", "development/current.json", root + "/terminal.json"):
        require(
            read_raw(control, relative) == result_raw,
            "Failure terminal publication differs from its exact prepared result",
        )
    require(
        read_raw(control, "development/verified.json", optional=True) is None,
        "Failure reconciliation unexpectedly published a verified pointer",
    )

    deadline = time.monotonic() + 30
    helper_name = "fullmag-control-" + args.attempt
    while time.monotonic() < deadline:
        active = read_raw(control, "active", optional=True)
        if active is None:
            require(
                _probe_helper_absence(helper_name) is not None,
                "Original helper remains present after releasing its active marker",
            )
            summary["state"] = "failed-confirmed"
            return summary
        require(
            active == (args.attempt + "\n").encode(),
            "A different helper acquired the active marker during release",
        )
        time.sleep(0.25)
    raise BuildControlError("Failure terminal is committed; original helper release not confirmed")


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source-root", required=True)
    parser.add_argument("--attempt", required=True)
    parser.add_argument("--receipt-sha256", required=True)
    parser.add_argument("--engine-id", required=True)
    parser.add_argument(
        "--apply",
        action="store_true",
        help="publish failure-only terminal after full re-observation",
    )
    args = parser.parse_args(argv)
    try:
        print(json.dumps(reconcile(args), sort_keys=True, separators=(",", ":")))
        return 0
    except BuildControlError as error:
        parser.exit(2, "docker-volume-precompose-timeout-reconcile: " + str(error) + "\n")


if __name__ == "__main__":
    raise SystemExit(main())
