#!/usr/bin/env python3
"""Promote all ten RK45 lanes to scoped algebra validation from one managed run."""
from __future__ import annotations

import argparse
from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path
import tempfile

if __package__:
    from .compare_llg_rk45_measurements import compare, LANES
    from .validate_llg_qualification_registry import validate_registry, VALIDATOR_SCHEMA, is_sha256
    from .validate_llg_rk45_algebra_bundle import (SCHEMA, SCOPE, GAPS, lane_id, scope_for,
        strict_json, check_measurement_fields, validate_bundle, run_receipt)
else:
    from compare_llg_rk45_measurements import compare, LANES
    from validate_llg_qualification_registry import validate_registry, VALIDATOR_SCHEMA, is_sha256
    from validate_llg_rk45_algebra_bundle import (SCHEMA, SCOPE, GAPS, lane_id, scope_for,
        strict_json, check_measurement_fields, validate_bundle, run_receipt)


def build_bundle(directory: Path, parity_path: Path, snapshot_hash: str, inputs_hash: str, receipt: dict) -> dict:
    if not is_sha256(snapshot_hash) or not is_sha256(inputs_hash):
        raise ValueError("managed snapshot and runtime hashes must be SHA-256")
    configuration = receipt["build_configuration_sha256"]
    records, documents = {}, {}
    for backend, device, precision in LANES:
        for policy in ("fixed", "adaptive"):
            name = f"{backend}-{device}-{precision}-{policy}.json"
            raw = (directory / name).read_bytes()
            text = raw.decode("utf-8")
            doc = strict_json(text)
            check_measurement_fields(doc, snapshot_hash, inputs_hash, configuration)
            documents[backend, device, precision, policy] = doc
            records[name] = {"sha256": hashlib.sha256(raw).hexdigest(), "json_utf8": text}
    parity = strict_json(parity_path.read_bytes())
    expected = {"schema_version": "fullmag.llg_rk45_parity.v1", "status": "pass",
                "measurement_sha256": {name: rec["sha256"] for name, rec in records.items()},
                "comparisons": compare(documents)}
    if parity != expected:
        raise ValueError("managed parity report does not match all ten measurements")
    expected_receipt = run_receipt(snapshot_hash, inputs_hash, inputs_hash,
        {name: rec["sha256"] for name, rec in records.items()}, parity, configuration)
    if receipt != expected_receipt:
        raise ValueError("managed run receipt does not match source and measurements")
    return {"schema_version": SCHEMA, "status": "pass", "scope": SCOPE,
            "source_identity": {"source_snapshot_sha256": snapshot_hash,
                "runtime_source_inputs_sha256": inputs_hash, "build_configuration_sha256": configuration,
                "runtime_dirty": False,
                "runtime_dirty_patch_sha256": None},
            "measurements": records, "parity": parity, "remaining_gates": GAPS, "managed_run_receipt": receipt}


def promote(registry: dict, bundle: dict, path: str, digest: str) -> dict:
    selected = {}
    for entry in registry["entries"]:
        key = entry["key"]
        if key["integrator"] == "rk45":
            name = key["qualification_id"]
            if name in selected:
                raise ValueError("duplicate RK45 registry lane")
            selected[name] = entry
    expected = {lane_id(backend, device, precision, policy)
                for backend, device, precision in LANES for policy in ("fixed", "adaptive")}
    if set(selected) != expected:
        raise ValueError("registry must contain exactly the ten RK45 lanes")
    if any(entry["validation_state"] != "unvalidated" for entry in selected.values()):
        raise ValueError("refusing to overwrite an existing qualification")
    now = datetime.now(timezone.utc).isoformat()
    for entry in selected.values():
        entry.update(validation_state="algebra_validated", artifact_path=path, artifact_sha256=digest,
                     runtime_source_inputs_sha256=bundle["source_identity"]["runtime_source_inputs_sha256"],
                     runtime_dirty=False, runtime_dirty_patch_sha256=None,
                     validated_scope=scope_for(entry["key"]["timestep_policy"]), validated_at=now,
                     validator_schema=VALIDATOR_SCHEMA, completed_gates=["algebra"],
                     reason="Exact DP tableau and managed macrospin observations only. Full physics remains unqualified.")
    return registry


def main():
    parser = argparse.ArgumentParser(allow_abbrev=False)
    parser.add_argument("--repo-root", type=Path, default=Path.cwd())
    parser.add_argument("--measurements", type=Path, required=True)
    parser.add_argument("--parity-report", type=Path, required=True)
    parser.add_argument("--run-receipt", type=Path, required=True)
    parser.add_argument("--source-snapshot-sha256", required=True)
    parser.add_argument("--runtime-inputs-sha256", required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--registry", type=Path, required=True)
    parser.add_argument("--write-registry", action="store_true")
    args = parser.parse_args()
    root = args.repo_root.resolve()
    output = (root / args.output).resolve()
    registry_path = (root / args.registry).resolve()
    created = False
    try:
        evidence_root = root / "benchmarks/fem-llg/qualification-evidence"
        if not output.is_relative_to(evidence_root) or output.exists():
            raise ValueError("output must be a new file under qualification-evidence")
        if registry_path != root / "benchmarks/fem-llg/qualification-registry-v1.json" or not registry_path.is_file():
            raise ValueError("registry must be the canonical qualification registry")
        bundle = build_bundle(args.measurements, args.parity_report, args.source_snapshot_sha256,
                              args.runtime_inputs_sha256, strict_json(args.run_receipt.read_bytes()))
        validate_bundle(bundle, root)
        payload = (json.dumps(bundle, indent=2, sort_keys=True, allow_nan=False) + "\n").encode()
        registry = promote(strict_json(registry_path.read_bytes()), bundle, output.relative_to(root).as_posix(),
                           hashlib.sha256(payload).hexdigest())
        output.parent.mkdir(parents=True, exist_ok=True)
        # The managed backend reads this checkout as a different user.
        # Preserve its access, without widening a private registry's audience.
        access = registry_path.stat().st_mode & 0o666
        fd = os.open(output, os.O_WRONLY | os.O_CREAT | os.O_EXCL | getattr(os, "O_BINARY", 0), 0o600)
        created = True
        with os.fdopen(fd, "wb") as file:
            file.write(payload)
            file.flush()
            if os.name == "posix":
                os.fchmod(file.fileno(), access)
            os.fsync(file.fileno())
        validate_registry(registry, root)
        if args.write_registry:
            # Replace only the explicitly selected registry after all checks pass.
            temporary = tempfile.NamedTemporaryFile(dir=registry_path.parent, delete=False)
            temp = Path(temporary.name)
            try:
                with temporary as file:
                    file.write((json.dumps(registry, indent=2) + "\n").encode())
                    file.flush()
                    if os.name == "posix":
                        os.fchmod(file.fileno(), access)
                    os.fsync(file.fileno())
                os.replace(temp, registry_path)
            finally:
                temp.unlink(missing_ok=True)
        print(f"PASS: {output}" + ("; registry updated" if args.write_registry else "; registry unchanged"))
    except (OSError, ValueError, KeyError, TypeError, RuntimeError) as error:
        if created:
            output.unlink(missing_ok=True)
        print(f"FAIL: {error}")
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
