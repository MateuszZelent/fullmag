"""Finalize an interrupted failed DEV resume after receipt publication."""
from __future__ import annotations

import argparse
from collections.abc import Mapping
import json
from pathlib import Path
import subprocess
import time
import uuid

from docker_build_control import (
    BuildControl,
    BuildControlError,
    canonical,
    docker_capture,
    toolchain_configuration,
)
from docker_volume_reconcile import (
    INTERRUPTED_RESUME_FINALIZATION_SCHEMA as SCHEMA,
    SHA,
    TOKEN,
    claim_script,
    digest,
    fingerprint,
    require,
    write_immutable,
)


def validate_failed_resume(
    receipt: Mapping[str, object],
    parent_terminal: Mapping[str, object],
    compose_doc: Mapping[str, object],
    process_failure: Mapping[str, object],
    readiness_failure: Mapping[str, object],
    *,
    token: str,
    project: str,
    volume: str,
    source: str,
) -> None:
    """Authenticate an interrupted failed-confirmed resume before writing terminal.json."""
    inputs = receipt.get("inputs") if isinstance(receipt, Mapping) else None
    require(isinstance(inputs, Mapping), "Resume receipt has no immutable inputs")
    parent = inputs.get("attempt", "")
    config_sha = inputs.get("config_sha256", "")
    require(
        isinstance(parent, str)
        and TOKEN.fullmatch(parent) is not None
        and parent != token
        and isinstance(config_sha, str)
        and SHA.fullmatch(config_sha) is not None,
        "Resume parent development or Compose pin is invalid",
    )
    backend = receipt.get("backend_container", "")
    frontend = receipt.get("frontend_container", "")
    finished_at = receipt.get("finished_at")
    error_text = receipt.get("error")
    require(
        receipt.get("schema") == "fullmag.docker-build-operation.v1"
        and receipt.get("phase") == "resume"
        and receipt.get("state") == "failed-confirmed"
        and receipt.get("attempt") == token
        and receipt.get("compose_project") == project
        and receipt.get("control_volume") == volume
        and receipt.get("helper_container") == "fullmag-control-" + token
        and inputs.get("source_root") == source
        and isinstance(finished_at, (int, float))
        and not isinstance(finished_at, bool)
        and isinstance(receipt.get("filesystem_after"), Mapping)
        and isinstance(error_text, str)
        and bool(error_text.strip())
        and isinstance(backend, str)
        and SHA.fullmatch(backend) is not None
        and isinstance(frontend, str)
        and SHA.fullmatch(frontend) is not None
        and backend != frontend
        and isinstance(receipt.get("backend_started_at"), str)
        and bool(receipt["backend_started_at"])
        and isinstance(receipt.get("frontend_started_at"), str)
        and bool(receipt["frontend_started_at"]),
        "Only a completed failed-confirmed resume with recorded failure outputs can be finalized",
    )
    require(
        isinstance(parent_terminal, Mapping)
        and parent_terminal.get("schema") == "fullmag.docker-build-operation.v1"
        and parent_terminal.get("phase") == "development"
        and parent_terminal.get("state") in {"succeeded", "failed-confirmed"}
        and parent_terminal.get("attempt") == parent
        and parent_terminal.get("compose_project") == project
        and parent_terminal.get("control_volume") == volume
        and isinstance(parent_terminal.get("inputs"), Mapping)
        and parent_terminal["inputs"].get("source_root") == source,
        "Parent development receipt differs from the interrupted resume",
    )
    services = compose_doc.get("services") if isinstance(compose_doc, Mapping) else None
    require(
        isinstance(compose_doc, Mapping)
        and compose_doc.get("name") == project
        and isinstance(services, Mapping)
        and set(services) == {"backend", "frontend"}
        and digest(canonical(compose_doc)) == config_sha,
        "Retained Compose identity differs from the interrupted resume",
    )
    require(
        isinstance(process_failure, Mapping)
        and process_failure.get("schema") == "fullmag.docker-process-tree.v1"
        and process_failure.get("state") == "failed_outcome_retained"
        and isinstance(readiness_failure, Mapping)
        and readiness_failure.get("backend_container_id") == backend
        and readiness_failure.get("backend_started_at") == receipt["backend_started_at"]
        and readiness_failure.get("error") == error_text,
        "Resume failure sidecars do not match the recorded failed receipt",
    )


def observe(control, selected, layout, token, receipt_sha, *, observer=None):
    """Verify the interrupted resume lease, sidecars, and exact container incarnations."""
    import docker_volume_dev as dev

    root = f"resume/attempts/{token}"
    raw = control.read_bytes(root + "/receipt.json")
    require(digest(raw) == receipt_sha, "Interrupted resume receipt CAS differs")
    require(
        control.read_bytes("active") == (token + "\n").encode(),
        "Different operation owns the active marker",
    )
    require(
        control.read_bytes(root + "/terminal.json", optional=True) is None,
        "Resume attempt already has terminal.json",
    )
    receipt = json.loads(raw)
    parent = receipt.get("inputs", {}).get("attempt", "")
    require(
        isinstance(parent, str) and TOKEN.fullmatch(parent) is not None,
        "Parent development token is missing",
    )
    parent_root = f"development/attempts/{parent}"
    previous_raw = control.read_bytes(parent_root + "/terminal.json")
    document_raw = control.read_bytes(parent_root + "/compose.json")
    process_failure_raw = control.read_bytes(root + "/process-failure.json")
    readiness_failure_raw = control.read_bytes(root + "/readiness-failure.json")

    previous = json.loads(previous_raw)
    document = json.loads(document_raw)
    process_failure = json.loads(process_failure_raw)
    readiness_failure = json.loads(readiness_failure_raw)
    validate_failed_resume(
        receipt,
        previous,
        document,
        process_failure,
        readiness_failure,
        token=token,
        project=control.project,
        volume=control.volume,
        source=str(selected),
    )

    helper = control._inspect_operation_helper({"receipt": receipt})
    log = docker_capture("logs", "--tail", "3", helper, timeout=10).stdout
    require(log.splitlines() == [b"READY", b"LOGGED"], "Original launcher has not closed the operation log")

    ids = {
        service: receipt[service + "_container"]
        for service in ("backend", "frontend")
    }
    group = (
        docker_capture(
            "ps",
            "-a",
            "--no-trunc",
            "--filter",
            "label=com.docker.compose.project=" + control.project,
            "--format",
            "{{.ID}}",
            timeout=10,
        )
        .stdout.decode()
        .splitlines()
    )
    expected = {*ids.values(), helper}
    if observer is not None:
        expected.add(observer)
    require(
        len(group) == len(expected) and set(group) == expected,
        "Additional DEV operation or container found",
    )

    actual = {}
    for service, identifier in ids.items():
        (row,) = json.loads(docker_capture("inspect", identifier, timeout=10).stdout)
        image = document["services"][service]["image"]
        (image_row,) = json.loads(docker_capture("image", "inspect", image, timeout=10).stdout)
        require(row.get("Image") == image, "Retained service image differs: " + service)
        require(
            row.get("State", {}).get("StartedAt") == receipt[service + "_started_at"],
            "Retained service start time differs: " + service,
        )
        dev._validate_retained_service(
            document,
            row,
            service,
            image_row["Config"],
            expected_started_at=receipt[service + "_started_at"],
        )
        actual[service] = row

    verified = control.read_bytes("resume/verified.json", optional=True)
    return (
        raw,
        receipt,
        {
            "schema": SCHEMA,
            "attempt": token,
            "receipt_sha256": receipt_sha,
            "helper_id": helper,
            "compose_sha256": digest(document_raw),
            "development_terminal_sha256": digest(previous_raw),
            "process_failure_sha256": digest(process_failure_raw),
            "readiness_failure_sha256": digest(readiness_failure_raw),
            "verified_sha256": None if verified is None else digest(verified),
            "containers": {
                name: {
                    "id": entry["Id"],
                    "started_at": entry["State"]["StartedAt"],
                    "fingerprint": fingerprint(entry),
                }
                for name, entry in actual.items()
            },
        },
    )


def reconcile(args: argparse.Namespace) -> dict[str, object]:
    """Preview or safely publish terminal.json for an interrupted failed resume."""
    from docker_dev import _compose_identity, _select_source
    from docker_dev_host import require_host

    require_host()
    require(
        TOKEN.fullmatch(args.attempt) is not None and SHA.fullmatch(args.receipt_sha256) is not None,
        "Invalid resume attempt or receipt SHA-256",
    )
    if not args.apply and args.expected_plan_sha256 is not None:
        raise BuildControlError("Plan confirmation digest requires --apply")
    repo_root = Path(getattr(args, "repo_root", None) or args.source_root).resolve(strict=True)
    selected, layout = _select_source(repo_root, args.source_root)
    identity = _compose_identity(layout)
    config = toolchain_configuration(selected, identity)
    control = BuildControl(
        identity,
        config["services"]["fem-gpu-toolchain"]["build"]["args"]["FULLMAG_CUDA_BASE_IMAGE"],
    )
    control.prepare()
    args_tuple = (control, selected, layout, args.attempt, args.receipt_sha256)
    original, receipt, proof = observe(*args_tuple)
    plan_sha = digest(canonical(proof))
    if not args.apply:
        payload = {"state": "validated-only", "plan_sha256": plan_sha, **proof}
        print(json.dumps(payload, indent=2, sort_keys=True))
        return payload

    require(
        args.expected_plan_sha256 == plan_sha,
        "Interrupted resume finalization plan CAS differs",
    )
    root = "resume/attempts/" + args.attempt
    request = {
        "schema": SCHEMA,
        "attempt": args.attempt,
        "unknown_receipt_sha256": args.receipt_sha256,
    }
    script = claim_script(
        control,
        root,
        request,
        args.receipt_sha256,
        phase="resume",
        publish_verified=False,
    )
    name = "fullmag-resume-finalize-observer-" + uuid.uuid4().hex
    claim = subprocess.Popen(
        control.helper_args(script, name=name),
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
    )
    try:
        require(
            control._line(claim, timeout=30) == "READY",
            "Resume finalization observer lock was not admitted",
        )
        (observer,) = json.loads(docker_capture("inspect", name, timeout=10).stdout)
        require(
            observe(*args_tuple, observer=observer["Id"])[2] == proof,
            "Resume proof changed under the observer lock",
        )
        write_immutable(control, root + "/unknown-receipt.json", original)
        final = {
            **receipt,
            "reconciliation": {
                **proof,
                "plan_sha256": plan_sha,
                "resume_replayed": False,
            },
        }
        result = canonical(final) + b"\n"
        result_sha = digest(result)
        journal = root + "/reconciliation/" + result_sha
        write_immutable(control, journal + "/result.json", result)
        claim.stdin.write(b"BEGIN\nCOMMIT " + result_sha.encode() + b"\n")
        claim.stdin.flush()
        require(
            control._line(claim, timeout=30) == "OBSERVING",
            "Observer BEGIN outcome is unknown",
        )
        require(
            control._line(claim, timeout=30) == "COMMITTED",
            "Observer terminal publication outcome is unknown",
        )
    finally:
        if claim.stdin and not claim.stdin.closed:
            claim.stdin.close()
    require(claim.wait(timeout=30) == 0, "Resume finalization observer did not terminate cleanly")
    require(control.read_bytes(root + "/terminal.json") == result, "Resume terminal differs from journal")
    for _ in range(30):
        if control.read_bytes("active", optional=True) is None:
            break
        time.sleep(0.5)
    else:
        raise BuildControlError("Terminal published but original helper has not released the active marker")

    verified = control.read_bytes("resume/verified.json", optional=True)
    require(
        (None if verified is None else digest(verified)) == proof["verified_sha256"],
        "Last verified resume changed during failure-only finalization",
    )
    summary = {
        "state": "failed-confirmed",
        "attempt": args.attempt,
        "plan_sha256": plan_sha,
        "released": True,
        "resume_replayed": False,
    }
    print(json.dumps(summary, sort_keys=True))
    return summary


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repo-root", type=Path)
    parser.add_argument("--source-root", type=Path, required=True)
    parser.add_argument("--attempt", required=True)
    parser.add_argument("--receipt-sha256", required=True)
    parser.add_argument("--apply", action="store_true")
    parser.add_argument("--expected-plan-sha256")
    try:
        reconcile(parser.parse_args())
    except (BuildControlError, ValueError, OSError) as error:
        parser.exit(1, f"resume-finalization-reconcile: {error}\n")


if __name__ == "__main__":
    main()
