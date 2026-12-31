#!/usr/bin/env python3
"""Validate and resolve the fail-closed LLG qualification registry."""

from __future__ import annotations

import argparse
import hashlib
import json
from pathlib import Path
from typing import Any, Mapping

if __package__:
    from .validate_llg_rk45_algebra_bundle import (SCHEMA as ALGEBRA_BUNDLE_SCHEMA, validate_bundle, validate_entry as validate_algebra_entry, strict_json)
    from .compare_fem_llg_time_domain_qualification import validate_gpu_execution_receipt
    from .validate_fem_llg_time_domain_qualification import validate as validate_fem
else:
    from validate_llg_rk45_algebra_bundle import (SCHEMA as ALGEBRA_BUNDLE_SCHEMA, validate_bundle, validate_entry as validate_algebra_entry, strict_json)
    from compare_fem_llg_time_domain_qualification import validate_gpu_execution_receipt
    from validate_fem_llg_time_domain_qualification import validate as validate_fem


REGISTRY_SCHEMA = "fullmag.llg_timestep_qualification_registry.v1"
VALIDATOR_SCHEMA = "fullmag.llg_timestep_qualification.validator.v1"
QUALIFICATION_ARTIFACT_SCHEMA = "fem_llg_time_domain_qualification.v1"
STATES = {
    "unvalidated",
    "algebra_validated",
    "physics_validated",
    "production_qualified",
}
KEY_FIELDS = {
    "capability_id",
    "qualification_id",
    "backend",
    "device",
    "precision",
    "integrator",
    "timestep_policy",
}
ENTRY_FIELDS = {
    "key",
    "validation_state",
    "artifact_path",
    "artifact_sha256",
    "runtime_source_inputs_sha256",
    "runtime_dirty",
    "runtime_dirty_patch_sha256",
    "validated_scope",
    "validated_at",
    "validator_schema",
    "completed_gates",
    "reason",
}
QUALIFICATION_LANES = {
    "explicit_fixed_fdm_cpu_double": ("fdm", "cpu", "double", "fixed"),
    "explicit_fixed_fdm_cuda_double": ("fdm", "cuda", "double", "fixed"),
    "explicit_fixed_fdm_cuda_single": ("fdm", "cuda", "single", "fixed"),
    "explicit_fixed_fem_cpu_double": ("fem", "cpu", "double", "fixed"),
    "explicit_fixed_fem_gpu_double": ("fem", "gpu", "double", "fixed"),
    "explicit_adaptive_fdm_cpu_double": ("fdm", "cpu", "double", "adaptive"),
    "explicit_adaptive_fdm_cuda_double": ("fdm", "cuda", "double", "adaptive"),
    "explicit_adaptive_fdm_cuda_single": ("fdm", "cuda", "single", "adaptive"),
    "explicit_adaptive_fem_cpu_double": ("fem", "cpu", "double", "adaptive"),
    "explicit_adaptive_fem_gpu_double": ("fem", "gpu", "double", "adaptive"),
}
ALLOWED_INTEGRATORS = {"heun", "rk4", "rk23", "rk45", "abm3"}


class RegistryError(RuntimeError):
    pass


def require(condition: bool, message: str) -> None:
    if not condition:
        raise RegistryError(message)


def is_sha256(value: Any) -> bool:
    return (
        isinstance(value, str)
        and len(value) == 64
        and all(character in "0123456789abcdef" for character in value)
    )


def validated_artifact_path(entry: Mapping[str, Any], repo_root: Path) -> Path:
    raw_path = entry.get("artifact_path")
    require(isinstance(raw_path, str) and raw_path, "promoted entry artifact_path is required")
    relative = Path(raw_path)
    require(not relative.is_absolute(), "artifact_path must be repository-relative")
    root = repo_root.resolve()
    resolved = (root / relative).resolve()
    require(resolved.is_relative_to(root), "artifact_path must stay inside repo root")
    require(resolved.is_file(), "qualification artifact does not exist")
    return resolved


def required_gates(state: str) -> set[str]:
    return {
        "unvalidated": set(),
        "algebra_validated": {"algebra"},
        "physics_validated": {"algebra", "physics"},
        "production_qualified": {"algebra", "physics", "production"},
    }[state]


def validate_promoted_entry(entry: Mapping[str, Any], repo_root: Path, validated_bundles: set[str] | None = None) -> bool | None:
    key = entry["key"]
    state = entry["validation_state"]
    require(
        not (key["backend"] == "fem" and key["precision"] == "single"),
        "single-precision FEM cannot be promoted before its dedicated qualification",
    )
    artifact = validated_artifact_path(entry, repo_root)
    expected_artifact_hash = entry.get("artifact_sha256")
    require(is_sha256(expected_artifact_hash), "promoted entry artifact_sha256 is invalid")
    payload = artifact.read_bytes()
    actual_artifact_hash = hashlib.sha256(payload).hexdigest()
    require(
        actual_artifact_hash == expected_artifact_hash,
        "artifact_sha256 does not match the qualification artifact",
    )
    try:
        artifact_document = strict_json(payload)
    except (OSError, UnicodeError, ValueError, RuntimeError) as error:
        raise RegistryError(f"qualification artifact is not valid JSON: {error}") from error
    require(isinstance(artifact_document, dict), "qualification artifact root must be an object")
    if artifact_document.get("schema_version") == ALGEBRA_BUNDLE_SCHEMA:
        try:
            validate_algebra_entry(entry, artifact_document)
            if validated_bundles is None or expected_artifact_hash not in validated_bundles:
                validate_bundle(artifact_document, repo_root, for_promotion=False)
                if validated_bundles is not None:
                    validated_bundles.add(expected_artifact_hash)
        except (OSError, ValueError, TypeError, KeyError, RuntimeError) as error:
            raise RegistryError(f"RK45 algebra evidence failed: {error}") from error
        return True
    require(
        artifact_document.get("schema_version") == QUALIFICATION_ARTIFACT_SCHEMA,
        "qualification artifact schema is unsupported",
    )
    require(
        artifact_document.get("status") == "pass",
        "qualification artifact must have status=pass",
    )
    for field in ("backend", "device", "integrator"):
        require(
            artifact_document.get(field) == key[field],
            f"qualification artifact {field} does not match its registry lane",
        )
    expected_precision = {"double": "fp64", "single": "fp32"}[key["precision"]]
    require(
        artifact_document.get("precision") == expected_precision,
        "qualification artifact precision does not match its registry lane",
    )
    timestep_policies = artifact_document.get("timestep_policies")
    require(
        isinstance(timestep_policies, list)
        and timestep_policies
        and all(isinstance(policy, str) and policy for policy in timestep_policies)
        and len(set(timestep_policies)) == len(timestep_policies),
        "qualification artifact timestep_policies must be a non-empty unique array",
    )
    require(
        key["timestep_policy"] in timestep_policies,
        "qualification artifact timestep policy does not match its registry lane",
    )
    require(
        is_sha256(entry.get("runtime_source_inputs_sha256")),
        "promoted entry runtime_source_inputs_sha256 is invalid",
    )
    require(entry.get("runtime_dirty") is False, "promoted entry runtime must be clean")
    require(
        entry.get("runtime_dirty_patch_sha256") is None,
        "clean promoted entry cannot carry a dirty patch hash",
    )
    scope = entry.get("validated_scope")
    require(isinstance(scope, dict) and scope, "promoted entry validated_scope is required")
    require(
        isinstance(entry.get("validated_at"), str) and entry["validated_at"],
        "promoted entry validated_at is required",
    )
    require(
        entry.get("validator_schema") == VALIDATOR_SCHEMA,
        "promoted entry validator_schema is unsupported",
    )
    gates = entry.get("completed_gates")
    require(isinstance(gates, list) and all(isinstance(gate, str) for gate in gates)
            and len(gates) == len(set(gates)), "completed_gates must be unique strings")
    require(
        required_gates(state) == set(gates),
        f"{state} is missing a prerequisite promotion gate",
    )
    # A self-declared gate does not demonstrate that a fixture ran. This v1
    # format contains algebra and physics evidence only, never production evidence.
    require(key["backend"] == "fem" and key["integrator"] == "rk45",
            "no artifact validator for the requested backend or integrator")
    require(state != "production_qualified", "production requires independent release evidence")
    source = artifact_document.get("source_identity")
    require(isinstance(source, dict) and is_sha256(source.get("source_snapshot_sha256")),
            "qualification source snapshot is missing")
    require(source.get("runtime_source_inputs_sha256") == entry["runtime_source_inputs_sha256"],
            "artifact runtime source identity does not match the registry")
    try:
        validate_fem(artifact_document, key["device"])
        if key["device"] == "gpu":
            validate_gpu_execution_receipt(artifact_document)
    except RuntimeError as error:
        raise RegistryError(f"qualification evidence failed: {error}") from error

    balance = artifact_document["energy_balance"]
    fixtures = scope.get("fixtures")
    # The v1 producer measures energy and device execution in adaptive Relax → Run.
    # The separate fixed-step exchange convergence study cannot borrow those results.
    require(key["timestep_policy"] == "adaptive",
            "the v1 energy fixture qualifies only the adaptive policy")
    require(set(timestep_policies) == {"fixed", "adaptive"},
            "the FEM v1 convergence study and energy fixture require both timestep policies")
    required_fixtures = {"macrospin_constant_field", "fast_mode", "relax_to_run"}
    require(isinstance(fixtures, list) and all(isinstance(item, str) for item in fixtures)
            and len(fixtures) == len(required_fixtures) and set(fixtures) == required_fixtures,
            "qualification fixtures do not cover the exact FEM v1 scope")
    require(set(scope) == {"fixtures", "energy_balance_kind", "energy_balance_validator",
                           "power_balance_observables_complete"}
            and scope["energy_balance_kind"] == balance["energy_balance_kind"]
            and scope["energy_balance_validator"] == balance["energy_balance_validator"]
            and scope["power_balance_observables_complete"] is True,
            "validated_scope does not match the checked energy balance")


def validate_registry(document: Any, repo_root: Path) -> None:
    require(isinstance(document, dict), "registry root must be an object")
    require(document.get("schema_version") == REGISTRY_SCHEMA, "unexpected registry schema_version")
    entries = document.get("entries")
    require(isinstance(entries, list), "registry entries must be an array")
    seen: set[str] = set()
    validated_bundles: set[str] = set()
    algebra_groups: dict[tuple[str, str], set[str]] = {}
    for index, entry in enumerate(entries):
        require(isinstance(entry, dict), f"entries[{index}] must be an object")
        require(
            set(entry) == ENTRY_FIELDS,
            f"entries[{index}] must contain the exact registry fields",
        )
        key = entry.get("key")
        require(isinstance(key, dict), f"entries[{index}].key must be an object")
        require(set(key) == KEY_FIELDS, f"entries[{index}].key must contain the exact identity fields")
        require(
            all(isinstance(key[field], str) and key[field] for field in KEY_FIELDS),
            f"entries[{index}].key values must be non-empty strings",
        )
        require(
            key["capability_id"] == "llg_td_policy_v1",
            f"entries[{index}].key capability_id is unsupported",
        )
        require(
            not (key["backend"] == "fem" and key["precision"] == "single"),
            "single-precision FEM cannot be promoted before its dedicated qualification",
        )
        require(
            key["backend"] in {"fdm", "fem"}
            and key["device"] in {"cpu", "cuda", "gpu"}
            and key["precision"] in {"single", "double"}
            and key["integrator"] in ALLOWED_INTEGRATORS
            and key["timestep_policy"] in {"fixed", "adaptive"},
            f"entries[{index}].key contains an unsupported lane value",
        )
        expected_lane = QUALIFICATION_LANES.get(key["qualification_id"])
        require(
            expected_lane is not None,
            f"entries[{index}].key qualification_id is unsupported",
        )
        require(
            expected_lane
            == (
                key["backend"],
                key["device"],
                key["precision"],
                key["timestep_policy"],
            ),
            f"entries[{index}].key qualification_id does not match its lane",
        )
        canonical_key = json.dumps(key, sort_keys=True, separators=(",", ":"))
        require(canonical_key not in seen, f"duplicate registry key at entries[{index}]")
        seen.add(canonical_key)
        state = entry.get("validation_state")
        require(isinstance(state, str) and state in STATES, f"entries[{index}].validation_state is unknown")
        if state != "unvalidated":
            if validate_promoted_entry(entry, repo_root, validated_bundles):
                group = (entry["artifact_path"], entry["artifact_sha256"])
                algebra_groups.setdefault(group, set()).add(key["qualification_id"])
        else:
            require(
                all(
                    entry.get(field) is None
                    for field in (
                        "artifact_path",
                        "artifact_sha256",
                        "runtime_source_inputs_sha256",
                        "runtime_dirty",
                        "runtime_dirty_patch_sha256",
                        "validated_scope",
                        "validated_at",
                        "validator_schema",
                    )
                )
                and entry.get("completed_gates") == [],
                f"entries[{index}] unvalidated entries cannot carry promotion metadata",
            )
            require(
                isinstance(entry.get("reason"), str) and entry["reason"],
                f"entries[{index}] unvalidated entries require a reason",
            )

    for group, ids in algebra_groups.items():
        require(ids == set(QUALIFICATION_LANES),
                f"RK45 algebra bundle must qualify all ten registry lanes together: {group[0]}")


def resolve_validation_state(
    document: Any,
    identity: Mapping[str, str],
    runtime_source_inputs_sha256: str,
    repo_root: Path,
) -> str:
    try:
        validate_registry(document, repo_root)
        require(set(identity) == KEY_FIELDS, "lookup identity must contain exact key fields")
        require(is_sha256(runtime_source_inputs_sha256), "runtime source hash is invalid")
        for entry in document["entries"]:
            if entry["key"] != dict(identity):
                continue
            if entry["validation_state"] == "unvalidated":
                return "unvalidated"
            if entry["runtime_source_inputs_sha256"] != runtime_source_inputs_sha256:
                return "unvalidated"
            return str(entry["validation_state"])
    except (OSError, RegistryError):
        return "unvalidated"
    return "unvalidated"


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("registry", type=Path)
    parser.add_argument("--repo-root", type=Path, default=Path.cwd())
    args = parser.parse_args()
    try:
        document = json.loads(args.registry.read_text(encoding="utf-8"))
        validate_registry(document, args.repo_root)
    except (OSError, json.JSONDecodeError, RegistryError) as error:
        print(f"FAIL: {error}")
        return 1
    print("LLG qualification registry PASS")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
