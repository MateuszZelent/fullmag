#!/usr/bin/env python3
"""Resolve a build binding from a managed read-only checkout without Git."""
from __future__ import annotations

import argparse
import os
import re
from pathlib import Path

if __package__:
    from .hash_llg_rk45_runtime_sources import snapshot
    from .validate_llg_qualification_registry import validate_registry, strict_json
    from .validate_llg_rk45_algebra_bundle import SCHEMA, validate_bundle
else:
    from hash_llg_rk45_runtime_sources import snapshot
    from validate_llg_qualification_registry import validate_registry, strict_json
    from validate_llg_rk45_algebra_bundle import SCHEMA, validate_bundle


def resolve(root: Path) -> tuple[str, str] | None:
    root = root.resolve()
    registry = strict_json((root / "benchmarks/fem-llg/qualification-registry-v1.json").read_bytes())
    # This checks paths, artifact bytes, lane identities and the complete ten-lane bundle.
    validate_registry(registry, root)
    entries = [entry for entry in registry["entries"]
               if entry["key"]["integrator"] == "rk45"
               and entry["validation_state"] == "algebra_validated"]
    if not entries:
        return None
    hashes = {(entry["runtime_source_inputs_sha256"], entry["artifact_sha256"],
               entry["artifact_path"]) for entry in entries}
    if len(hashes) != 1:
        return None
    inputs, artifact, path = hashes.pop()
    bundle = strict_json((root / path).read_bytes())
    config = os.environ.get("FULLMAG_LLG_RK45_CONFIGURATION_SHA256", "")
    if (bundle.get("schema_version") != SCHEMA or not re.fullmatch(r"[a-f0-9]{64}", config)
            or bundle["source_identity"]["build_configuration_sha256"] != config):
        return None
    actual, _ = snapshot(root)
    return (actual, artifact) if actual == inputs else None


def verify_promoted_sources(root: Path) -> None:
    registry = strict_json((root / "benchmarks/fem-llg/qualification-registry-v1.json").read_bytes())
    validate_registry(registry, root)
    paths = {entry["artifact_path"] for entry in registry["entries"]
             if entry["key"]["integrator"] == "rk45" and entry["validation_state"] == "algebra_validated"}
    for path in paths:
        bundle = strict_json((root / path).read_bytes())
        if bundle.get("schema_version") == SCHEMA:
            validate_bundle(bundle, root, for_promotion=True)


def main() -> int:
    parser = argparse.ArgumentParser(allow_abbrev=False)
    parser.add_argument("--repo-root", type=Path, required=True)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--expected", action="store_true")
    mode.add_argument("--verify-promoted-sources", action="store_true")
    args = parser.parse_args()
    try:
        if args.verify_promoted_sources:
            verify_promoted_sources(args.repo_root.resolve())
            return 0
        binding = resolve(args.repo_root)
    except (OSError, ValueError, TypeError, KeyError, RuntimeError) as error:
        raise SystemExit(f"RK45 binding check failed: {error}") from error
    if args.expected:
        print(int(binding is not None))
        return 0
    if binding is None:
        return 1
    print(*binding)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
