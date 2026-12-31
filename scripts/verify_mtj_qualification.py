#!/usr/bin/env python3
"""Fail-closed aggregator for MTJ production qualification receipts."""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import stat
import sys
from pathlib import Path
from typing import Any, Iterable

SCRIPT_DIR = Path(__file__).resolve().parent
if str(SCRIPT_DIR) not in sys.path:
    sys.path.insert(0, str(SCRIPT_DIR))

from validate_mtj_v1_scope import load_scope, validate_scope_document


ROOT = Path(__file__).resolve().parents[1]
RECEIPT_SCHEMA = "fullmag.mtj_qualification.v1"
SOURCE_IDENTITY_SCHEMA = "fullmag.mtj.source-identity.v1"
EVIDENCE_LEDGER_SCHEMA = "fullmag.mtj.evidence-ledger.v1"
PUBLICATION_SCHEMA = "fullmag.mtj.qualification-publication.v1"
PLACEHOLDER_VALUES = {
    "",
    "unknown",
    "n/a",
    "none",
    "cuda_runtime",
    "0000:00:00.0",
    "placeholder",
}


def sha256_bytes(payload: bytes) -> str:
    return hashlib.sha256(payload).hexdigest()


def receipt_payload_sha256(receipt: dict[str, Any]) -> str:
    payload = dict(receipt)
    payload.pop("receipt_sha256", None)
    encoded = json.dumps(payload, sort_keys=True, separators=(",", ":")).encode("utf-8")
    return sha256_bytes(encoded)


def required_test_case_ids(scope: dict[str, Any]) -> set[str]:
    return {
        test_id
        for feature in scope["features"]
        for test_id in feature["required_test_case_ids"]
    }


def _required_string(document: dict[str, Any], key: str, prefix: str, errors: list[str]) -> str | None:
    value = document.get(key)
    if not isinstance(value, str) or not value.strip():
        errors.append(f"{prefix}.{key} must be a non-empty string")
        return None
    return value


def _required_object(document: dict[str, Any], key: str, prefix: str, errors: list[str]) -> dict[str, Any]:
    value = document.get(key)
    if not isinstance(value, dict):
        errors.append(f"{prefix}.{key} must be an object")
        return {}
    return value


def _required_nonempty_str_list(
    document: dict[str, Any], key: str, prefix: str, errors: list[str]
) -> list[str]:
    value = document.get(key)
    if not isinstance(value, list) or not value or any(not isinstance(item, str) or not item.strip() for item in value):
        errors.append(f"{prefix}.{key} must be a non-empty string array")
        return []
    return value


def validate_receipt(receipt: Any, receipt_path: Path) -> list[str]:
    errors: list[str] = []
    prefix = receipt_path.name
    if not isinstance(receipt, dict):
        return [f"{prefix}: receipt must be a JSON object"]
    if receipt.get("schema") != RECEIPT_SCHEMA:
        errors.append(f"{prefix}.schema must equal {RECEIPT_SCHEMA!r}")
    if receipt.get("status") != "PASS":
        errors.append(f"{prefix}.status must equal 'PASS'")
    for key in ("timestamp_utc", "evidence_id", "source_snapshot_id", "command", "binary_sha256", "toolchain"):
        _required_string(receipt, key, prefix, errors)
    evidence_id = receipt.get("evidence_id")
    if isinstance(evidence_id, str) and not evidence_id.startswith("MTJ-EV-"):
        errors.append(f"{prefix}.evidence_id must start with 'MTJ-EV-'")

    source = _required_object(receipt, "source", prefix, errors)
    for key in (
        "git_sha",
        "tree_sha",
        "tracked_diff_sha256",
        "staged_diff_sha256",
        "untracked_manifest_sha256",
    ):
        _required_string(source, key, f"{prefix}.source", errors)
    if source.get("git_dirty") is not False:
        errors.append(f"{prefix}.source.git_dirty must be false for release qualification")
    if not isinstance(source.get("submodule_identities"), dict):
        errors.append(f"{prefix}.source.submodule_identities must be an object")

    runtime = _required_object(receipt, "runtime", prefix, errors)
    for key in ("recipe", "image_digest", "build_manifest"):
        value = _required_string(runtime, key, f"{prefix}.runtime", errors)
        if isinstance(value, str) and value.strip().lower() in PLACEHOLDER_VALUES:
            errors.append(f"{prefix}.runtime.{key} cannot use a placeholder value")

    execution = _required_object(receipt, "execution_evidence", prefix, errors)
    for key in ("cwd", "started_at_utc", "finished_at_utc", "stdout_sha256", "stderr_sha256"):
        _required_string(execution, key, f"{prefix}.execution_evidence", errors)
    if execution.get("exit_code") != 0:
        errors.append(f"{prefix}.execution_evidence.exit_code must equal 0")
    if not isinstance(execution.get("environment"), dict):
        errors.append(f"{prefix}.execution_evidence.environment must be an object")

    hardware = _required_object(receipt, "hardware", prefix, errors)
    device_type = _required_string(hardware, "device_type", f"{prefix}.hardware", errors)
    for key in ("device_name", "driver"):
        value = _required_string(hardware, key, f"{prefix}.hardware", errors)
        if isinstance(value, str) and value.strip().lower() in PLACEHOLDER_VALUES:
            errors.append(f"{prefix}.hardware.{key} cannot use a placeholder value")
    if isinstance(device_type, str) and "gpu" in device_type.lower():
        pci_bus_id = _required_string(hardware, "pci_bus_id", f"{prefix}.hardware", errors)
        if isinstance(pci_bus_id, str) and pci_bus_id.strip().lower() in PLACEHOLDER_VALUES:
            errors.append(f"{prefix}.hardware.pci_bus_id cannot use a placeholder value")

    qualification_tuple = _required_object(receipt, "qualification_tuple", prefix, errors)
    for key in ("backend", "execution", "precision", "milestone"):
        _required_string(qualification_tuple, key, f"{prefix}.qualification_tuple", errors)
    _required_nonempty_str_list(qualification_tuple, "benchmarks", f"{prefix}.qualification_tuple", errors)
    _required_nonempty_str_list(qualification_tuple, "active_physics", f"{prefix}.qualification_tuple", errors)

    contract = _required_object(receipt, "contract", prefix, errors)
    if contract.get("requested_vs_resolved_preserved") is not True:
        errors.append(f"{prefix}.contract.requested_vs_resolved_preserved must be true")
    if contract.get("fallback_used") is not False:
        errors.append(f"{prefix}.contract.fallback_used must be false")
    require_cuda = contract.get("require_cuda_enforced")
    if not isinstance(require_cuda, bool):
        errors.append(f"{prefix}.contract.require_cuda_enforced must be a boolean")
    elif "gpu" in str(qualification_tuple.get("execution", "")).lower() and not require_cuda:
        errors.append(f"{prefix}.contract.require_cuda_enforced must be true for GPU executions")

    results = _required_object(receipt, "results", prefix, errors)
    tests_passed = results.get("tests_passed")
    if isinstance(tests_passed, bool) or not isinstance(tests_passed, int) or tests_passed < 1:
        errors.append(f"{prefix}.results.tests_passed must be a positive integer")
    if results.get("tests_failed") != 0 or isinstance(results.get("tests_failed"), bool):
        errors.append(f"{prefix}.results.tests_failed must equal 0")
    if results.get("tests_ignored") != 0 or isinstance(results.get("tests_ignored"), bool):
        errors.append(f"{prefix}.results.tests_ignored must equal 0")
    if results.get("fallback_count") != 0 or isinstance(results.get("fallback_count"), bool):
        errors.append(f"{prefix}.results.fallback_count must equal 0")
    if results.get("oracle_result") != "PASS":
        errors.append(f"{prefix}.results.oracle_result must equal 'PASS'")
    test_ids = _required_nonempty_str_list(results, "test_case_ids", f"{prefix}.results", errors)
    for idx, test_id in enumerate(test_ids):
        if not test_id.startswith("MTJ-Q-"):
            errors.append(f"{prefix}.results.test_case_ids[{idx}] must start with 'MTJ-Q-'")

    artifacts = receipt.get("artifacts")
    if not isinstance(artifacts, list) or not artifacts:
        errors.append(f"{prefix}.artifacts must be a non-empty array")
    else:
        for index, artifact in enumerate(artifacts):
            artifact_prefix = f"{prefix}.artifacts[{index}]"
            if not isinstance(artifact, dict):
                errors.append(f"{artifact_prefix} must be an object")
                continue
            artifact_name = _required_string(artifact, "path", artifact_prefix, errors)
            expected_sha = _required_string(artifact, "sha256", artifact_prefix, errors)
            if artifact_name and expected_sha:
                artifact_path = Path(artifact_name)
                if not artifact_path.is_absolute():
                    artifact_path = receipt_path.parent / artifact_path
                if not artifact_path.is_file():
                    errors.append(f"{artifact_prefix}.path does not exist: {artifact_path}")
                elif sha256_bytes(artifact_path.read_bytes()) != expected_sha:
                    errors.append(f"{artifact_prefix}.sha256 does not match artifact content")

    expected_receipt_sha = receipt.get("receipt_sha256")
    if not isinstance(expected_receipt_sha, str) or expected_receipt_sha != receipt_payload_sha256(receipt):
        errors.append(f"{prefix}.receipt_sha256 does not match canonical receipt payload")
    return errors


def aggregate(
    scope: dict[str, Any],
    receipts: Iterable[tuple[Path, Any]],
    expected_source_identity: dict[str, Any] | None = None,
) -> tuple[list[str], set[str]]:
    errors = validate_scope_document(scope)
    if expected_source_identity is not None:
        if expected_source_identity.get("schema") != SOURCE_IDENTITY_SCHEMA:
            errors.append(f"source identity schema must equal {SOURCE_IDENTITY_SCHEMA!r}")
        expected_source = expected_source_identity.get("source")
        if not isinstance(expected_source, dict):
            errors.append("source identity source must be an object")
        elif expected_source.get("git_dirty") is not False:
            errors.append("source identity must describe a clean qualification tree")
        if not isinstance(expected_source_identity.get("source_snapshot_id"), str):
            errors.append("source identity source_snapshot_id must be a string")

    covered: set[str] = set()
    evidence_ids: set[str] = set()
    source_snapshot_ids: set[str] = set()
    tree_shas: set[str] = set()
    count = 0
    for path, receipt in receipts:
        count += 1
        receipt_errors = validate_receipt(receipt, path)
        errors.extend(receipt_errors)
        if receipt_errors or not isinstance(receipt, dict):
            continue
        if expected_source_identity is not None:
            if receipt["source_snapshot_id"] != expected_source_identity.get("source_snapshot_id"):
                errors.append(f"{path.name} does not match qualification source_snapshot_id")
            if receipt["source"] != expected_source_identity.get("source"):
                errors.append(f"{path.name} source object does not match qualification source identity")
        evidence_id = receipt["evidence_id"]
        if evidence_id in evidence_ids:
            errors.append(f"duplicate evidence_id: {evidence_id}")
        evidence_ids.add(evidence_id)
        source_snapshot_ids.add(receipt["source_snapshot_id"])
        tree_shas.add(receipt["source"]["tree_sha"])
        covered.update(receipt["results"]["test_case_ids"])

    if count == 0:
        errors.append("no qualification receipts found")
    if len(source_snapshot_ids) > 1:
        errors.append("qualification receipts use different source_snapshot_id values")
    if len(tree_shas) > 1:
        errors.append("qualification receipts use different source.tree_sha values")
    missing = required_test_case_ids(scope) - covered
    if missing:
        errors.append("missing required test case receipts: " + ", ".join(sorted(missing)))
    return errors, covered


def load_receipts(receipt_dir: Path) -> tuple[list[str], list[tuple[Path, Any]]]:
    errors: list[str] = []
    receipts: list[tuple[Path, Any]] = []
    if not receipt_dir.is_dir():
        return [f"receipt directory does not exist: {receipt_dir}"], receipts
    for path in sorted(receipt_dir.glob("*.json")):
        try:
            receipts.append((path, json.loads(path.read_text(encoding="utf-8"))))
        except (OSError, json.JSONDecodeError) as error:
            errors.append(f"unable to read receipt {path}: {error}")
    return errors, receipts


def append_evidence_ledger(
    ledger_path: Path, receipts: Iterable[tuple[Path, Any]], *, read_only: bool = False,
) -> list[str]:
    errors: list[str] = []
    existing: dict[str, dict[str, Any]] = {}
    if ledger_path.exists():
        try:
            for line_number, line in enumerate(
                ledger_path.read_text(encoding="utf-8").splitlines(), start=1
            ):
                if not line.strip():
                    continue
                entry = json.loads(line)
                evidence_id = entry.get("evidence_id")
                if not isinstance(evidence_id, str):
                    errors.append(f"evidence ledger line {line_number} has no evidence_id")
                    continue
                if evidence_id in existing:
                    errors.append(f"evidence ledger duplicates evidence_id: {evidence_id}")
                existing[evidence_id] = entry
        except (OSError, json.JSONDecodeError) as error:
            return [f"unable to read evidence ledger: {error}"]

    additions: list[dict[str, Any]] = []
    for receipt_path, receipt in receipts:
        evidence_id = receipt["evidence_id"]
        entry = {
            "schema": EVIDENCE_LEDGER_SCHEMA,
            "evidence_id": evidence_id,
            "source_snapshot_id": receipt["source_snapshot_id"],
            "receipt_path": receipt_path.name,
            "receipt_sha256": receipt["receipt_sha256"],
            "command": receipt["command"],
            "execution_evidence": receipt["execution_evidence"],
            "binary_sha256": receipt["binary_sha256"],
            "artifacts": receipt["artifacts"],
        }
        previous = existing.get(evidence_id)
        if previous is not None and previous != entry:
            errors.append(f"evidence ledger entry is immutable: {evidence_id}")
        elif previous is None:
            additions.append(entry)
    if errors or not additions:
        return errors
    if read_only:
        return ["published evidence ledger is incomplete"]
    try:
        ledger_path.parent.mkdir(parents=True, exist_ok=True)
        with ledger_path.open("a", encoding="utf-8", newline="\n") as stream:
            for entry in additions:
                stream.write(json.dumps(entry, sort_keys=True, separators=(",", ":")) + "\n")
    except OSError as error:
        errors.append(f"unable to append evidence ledger: {error}")
    return errors


def _attempt_path(output: Path, token: str) -> Path:
    if not isinstance(token, str) or not re.fullmatch("[0-9a-f]{32}", token):
        raise ValueError("Invalid MTJ attempt identifier")
    attempt = output / "attempts" / token
    if attempt.resolve() != attempt.absolute():
        raise ValueError("MTJ attempt path must not use a link or alias")
    return attempt


def start_attempt(output: Path, token: str) -> Path:
    attempt = _attempt_path(output, token)
    attempt.mkdir(parents=True, exist_ok=False)
    (attempt / "receipts" / "logs").mkdir(parents=True)
    return attempt


def _regular(path: Path) -> bytes:
    info = path.lstat()
    if (path.resolve(strict=True) != path.absolute() or not stat.S_ISREG(info.st_mode)
            or info.st_nlink != 1):
        raise ValueError(f"Untrusted MTJ evidence record: {path.name}")
    return path.read_bytes()


def _publication(attempt: Path) -> dict:
    return {
        "schema": PUBLICATION_SCHEMA,
        "attempt": attempt.name,
        "source_sha256": sha256_bytes(_regular(attempt / "source-baseline.json")),
        "ledger_sha256": sha256_bytes(_regular(attempt / "evidence-ledger.jsonl")),
    }


def published_attempt(output: Path) -> Path:
    """Keep reading the original layout only in the absence of a publication."""
    pointer = output / "current-qualification.json"
    try:
        pointer.lstat()
    except FileNotFoundError:
        return output
    record = json.loads(_regular(pointer))
    if not isinstance(record, dict) or record.get("schema") != PUBLICATION_SCHEMA:
        raise ValueError("Invalid MTJ qualification publication")
    attempt = _attempt_path(output, record.get("attempt"))
    if record != _publication(attempt):
        raise ValueError("MTJ qualification source or ledger differs from publication")
    return attempt


def publish_attempt(output: Path, attempt: Path, source: dict, scope: dict) -> set[str]:
    """Publish a verified generation by replacing one small pointer, never old evidence."""
    if _attempt_path(output, attempt.name) != attempt:
        raise ValueError("MTJ attempt belongs to a different root")
    if json.loads(_regular(attempt / "source-baseline.json")) != source:
        raise ValueError("MTJ qualification source changed during this attempt")
    errors, receipts = load_receipts(attempt / "receipts")
    validation, covered = aggregate(scope, receipts, source)
    if errors or validation:
        raise ValueError("\n".join(errors + validation))
    # Each attempt has its own immutable evidence IDs. Reusing the previous
    # attempt's ledger would either corrupt it or reject every repeat.
    ledger = attempt / "evidence-ledger.jsonl"
    with ledger.open("xb"):
        pass
    errors = append_evidence_ledger(ledger, receipts) or append_evidence_ledger(ledger, receipts, read_only=True)
    if errors:
        raise ValueError("\n".join(errors))
    published_attempt(output)  # Reject a corrupt or redirected prior pointer.
    staged = attempt / "publication.pending"
    with staged.open("x", encoding="utf-8") as stream:
        json.dump(_publication(attempt), stream, sort_keys=True)
        stream.flush()
        os.fsync(stream.fileno())
    staged.replace(output / "current-qualification.json")
    return covered


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument(
        "--scope",
        type=Path,
        default=ROOT / "docs" / "validation" / "mtj-v1-scope.yaml",
    )
    parser.add_argument(
        "--receipt-dir",
        type=Path,
    )
    parser.add_argument(
        "--source-identity",
        type=Path,
    )
    parser.add_argument(
        "--evidence-ledger",
        type=Path,
    )
    args = parser.parse_args()
    output = ROOT / "artifacts" / "qualification" / "mtj"
    try:
        attempt = output if args.receipt_dir is not None else published_attempt(output)
        args.receipt_dir = args.receipt_dir or attempt / "receipts"
        args.evidence_ledger = args.evidence_ledger or attempt / "evidence-ledger.jsonl"
        args.source_identity = args.source_identity or attempt / "source-baseline.json"
        scope = load_scope(args.scope)
    except (OSError, ValueError) as error:
        print(f"FAIL: unable to load qualification or scope ledger: {error}")
        return 1
    try:
        source_identity = json.loads(args.source_identity.read_text(encoding="utf-8"))
        if attempt != output:
            from capture_mtj_source_identity import capture
            if source_identity != capture(ROOT):
                raise ValueError("Published MTJ evidence belongs to a different checkout snapshot")
    except (OSError, RuntimeError, ValueError) as error:
        print(f"FAIL: unable to load qualification source identity: {error}")
        return 1
    load_errors, receipts = load_receipts(args.receipt_dir)
    errors, covered = aggregate(scope, receipts, source_identity)
    errors = [*load_errors, *errors]
    if errors:
        for error in errors:
            print(f"FAIL: {error}")
        print(
            "INCOMPLETE: MTJ production qualification did not pass "
            f"({len(covered)}/{len(required_test_case_ids(scope))} required test cases covered)"
        )
        return 1
    ledger_errors = append_evidence_ledger(args.evidence_ledger, receipts, read_only=attempt != output)
    if ledger_errors:
        for error in ledger_errors:
            print(f"FAIL: {error}")
        return 1
    total_tests = sum(r["results"]["tests_passed"] for _, r in receipts)
    print(
        "PASS: MTJ production qualification receipts are complete "
        f"({len(receipts)} receipts, {len(covered)}/{len(required_test_case_ids(scope))} required case IDs, {total_tests} checks passed)"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
