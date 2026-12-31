#!/usr/bin/env python3
"""Validate a complete, source-bound RK45 macrospin algebra bundle."""
from __future__ import annotations

from fractions import Fraction as F
import hashlib
import json
from pathlib import Path
import re
from typing import Any

if __package__:
    from .compare_llg_rk45_measurements import compare, LANES
    from .hash_llg_rk45_runtime_sources import snapshot, host_provenance
    from .validate_llg_rk45_lane_evidence import EvidenceError, require, END_TIME
else:
    from compare_llg_rk45_measurements import compare, LANES
    from hash_llg_rk45_runtime_sources import snapshot, host_provenance
    from validate_llg_rk45_lane_evidence import EvidenceError, require, END_TIME

SCHEMA = "fullmag.llg_rk45_algebra_bundle.v1"
SCOPE = "rk45_macrospin_tableau_and_observed_order.v1"
# Exact rational Dormand–Prince accepted tableau, before precision rounding.
A = ((), (F(1, 5),), (F(3, 40), F(9, 40)),
     (F(44, 45), F(-56, 15), F(32, 9)),
     (F(19372, 6561), F(-25360, 2187), F(64448, 6561), F(-212, 729)),
     (F(9017, 3168), F(-355, 33), F(46732, 5247), F(49, 176), F(-5103, 18656)),
     (F(35, 384), F(0), F(500, 1113), F(125, 192), F(-2187, 6784), F(11, 84)))
B = (F(35, 384), F(0), F(500, 1113), F(125, 192), F(-2187, 6784), F(11, 84), F(0))
LOW = (F(5179, 57600), F(0), F(7571, 16695), F(393, 640),
       F(-92097, 339200), F(187, 2100), F(1, 40))
GAPS = {
    "fixed": ["exchange_eigenmode_convergence", "nonuniform_field_and_energy_parity",
              "interaction_tuple_qualification", "production_release"],
    "adaptive": ["embedded_error_and_controller_failure_matrix", "exchange_eigenmode_convergence",
                 "nonuniform_field_and_energy_parity", "interaction_tuple_qualification",
                 "batch_rollback_and_work_to_accuracy_where_applicable", "production_release"],
}


def lane_id(backend: str, device: str, precision: str, policy: str) -> str:
    return f"explicit_{policy}_{backend}_{device}_{'single' if precision == 'fp32' else 'double'}"


def scope_for(policy: str) -> dict:
    return {"algebra_scope": SCOPE,
            "fixtures": ["macrospin_constant_field", "rk45_step_policy", "zeeman_energy_dissipation"],
            "remaining_gates": list(GAPS[policy])}


def tree_order(tree):
    return 1 + sum(tree_order(child) for child in tree)


def gamma(tree):
    value = tree_order(tree)
    for child in tree:
        value *= gamma(child)
    return value


def trees(max_order):
    # Unlabelled rooted trees represented by sorted tuples of child trees.
    by_order = {1: [()]}
    for order in range(2, max_order + 1):
        pool = [(n, tree) for n in range(1, order) for tree in by_order[n]]
        found = []
        def visit(remaining, start, children):
            if remaining == 0:
                found.append(tuple(children))
                return
            for index in range(start, len(pool)):
                n, child = pool[index]
                if n <= remaining:
                    visit(remaining - n, index, children + [child])
        visit(order - 1, 0, [])
        by_order[order] = found
    return by_order


def verify_order_conditions():
    matrix = [tuple(row) + (F(0),) * (7 - len(row)) for row in A]
    def stage(i, tree):
        result = F(1)
        for child in tree:
            result *= sum(matrix[i][j] * stage(j, child) for j in range(7))
        return result
    by_order = trees(5)
    require([len(by_order[n]) for n in range(1, 6)] == [1, 1, 2, 4, 9],
            "rooted-tree enumeration failed")
    for weights, order in ((B, 5), (LOW, 4)):
        for n in range(1, order + 1):
            for tree in by_order[n]:
                require(sum(weights[i] * stage(i, tree) for i in range(7)) == F(1, gamma(tree)),
                        f"DP order condition failed at order {n}")
    require(tuple(A[6]) == B[:6], "DP FSAL identity failed")


def rational(text):
    text = text.strip().replace("f", "")
    parts = text.split("/")
    require(len(parts) <= 2, "invalid tableau coefficient")
    try:
        return F(parts[0].strip()) / (F(parts[1].strip()) if len(parts) == 2 else 1)
    except (ValueError, ZeroDivisionError) as error:
        raise EvidenceError("invalid tableau coefficient") from error


def named_coefficients(text):
    pattern = r"\b(A[2-6][1-5]|B[1-6]|E[1-7])\s*(?::\s*f64)?\s*=\s*([-+]?\d+(?:\.\d+)?f?(?:\s*/\s*[-+]?\d+(?:\.\d+)?f?)?)\s*[,;]"
    values = {}
    for name, value in re.findall(pattern, text):
        values.setdefault(name, []).append(rational(value))
    return values


def verify_named(text, embedded):
    values = named_coefficients(text)
    expected = {f"A{i+1}{j+1}": A[i][j] for i in range(1, 6) for j in range(len(A[i]))}
    expected.update({f"B{i+1}": B[i] for i in (0, 2, 3, 4, 5)})
    if embedded:
        expected.update({f"E{i+1}": B[i] - LOW[i] for i in (0, 2, 3, 4, 5, 6)})
    for name, value in expected.items():
        require(name in values and all(item == value for item in values[name]),
                f"production coefficient {name} differs from DP54")


def verify_source_tableaus(root: Path):
    manifest = strict_json((root / "scripts/llg_rk45_algebra_scope.v1.json").read_bytes())
    require(manifest == {"schema_version": "fullmag.llg_rk45_algebra_scope.v1", "scope": SCOPE,
            "qualification_ceiling": "algebra_validated", "remaining_gates": GAPS,
            "runtime_activation_requires": ["trusted_runtime_inputs_sha256", "validated_artifact_sha256"]},
            "RK45 algebra scope manifest differs from validator")
    verify_order_conditions()
    for path in ("crates/fullmag-engine/src/fdm/cpu/integrators.rs",
                 "backends/fdm/gpu/cuda/integrators/llg_dp45_fp64.cu",
                 "backends/fdm/gpu/cuda/integrators/llg_dp45_fp32.cu"):
        try:
            verify_named((root / path).read_text(encoding="utf-8"), True)
        except EvidenceError as error:
            raise EvidenceError(f"{path}: {error}") from error
    text = (root / "backends/fem/cpu/mfem/integrators/rk45.cpp").read_text(encoding="utf-8")
    a = re.search(r"/\* a \*/\s*(.*?)\s*/\* b_hi \*/", text, re.S)
    hi = re.search(r"/\* b_hi \*/\s*\{([^}]+)\}", text)
    lo = re.search(r"/\* b_lo \*/\s*\{([^}]+)\}", text)
    require(a and hi and lo, "FEM CPU tableau declarations missing")
    rows = [tuple(rational(x) for x in row.split(",")) for row in re.findall(r"\{([^{}]+)\}", a[1])]
    require(rows == [(F(0),)] + list(A[1:]), "FEM CPU stage tableau differs")
    require(tuple(rational(x) for x in hi[1].split(",")) == B
            and tuple(rational(x) for x in lo[1].split(",")) == LOW, "FEM CPU weights differ")
    gpu = (root / "backends/fem/gpu/cuda/integrators/rk/rk45_stage_sequence.cu").read_text(encoding="utf-8")
    calls = re.findall(r"fullmag_cuda_rk45_stage\((.*?)active_dt", gpu, re.S)
    require(len(calls) == 5, "FEM GPU stage sequence changed")
    for i, call in enumerate(calls, start=2):
        marker = "gpu.rk.m_stage.x, gpu.rk.m_stage.y, gpu.rk.m_stage.z,"
        require(marker in call, "FEM GPU stage output changed")
        coefficients = tuple(rational(x) for x in call.split(marker, 1)[1].strip().rstrip(",").split(","))
        expected = A[i] if i < 6 else B[:6]
        require(coefficients == tuple(expected) + (F(0),) * (6 - len(expected)),
                "FEM GPU stage coefficients differ")
    setup = (root / "backends/fem/gpu/cuda/integrators/rk/rk_attempt_setup.cu").read_text(encoding="utf-8")
    require("is_rk45 ? 0.2 * active_dt" in setup, "FEM GPU first stage changed")
    accept = (root / "backends/fem/gpu/cuda/integrators/rk/rk_dp54_accept_kernel.cu").read_text(encoding="utf-8")
    for axis in "xyz":
        matches = re.findall(r"([+-]?)\s*\(([-+]?\d+(?:\.\d+)?\s*/\s*\d+(?:\.\d+)?)\)\s*\*\s*k([0-5])" + axis + r"\[i\]", accept)
        weights = [F(0)] * 6
        require(len(matches) == 5, f"FEM GPU accepted weights missing on {axis}")
        for sign, expression, index in matches:
            weights[int(index)] = (-1 if sign == "-" else 1) * rational(expression)
        require(tuple(weights) == B[:6], f"FEM GPU accepted weights differ on {axis}")


def strict_json(raw):
    def pairs(items):
        result = {}
        for key, value in items:
            require(key not in result, f"duplicate JSON key {key}")
            result[key] = value
        return result
    def invalid(value):
        raise EvidenceError(f"invalid JSON number {value}")
    return json.loads(raw, object_pairs_hook=pairs, parse_constant=invalid)


def check_measurement_fields(document, snapshot_hash, inputs_hash, configuration_hash):
    require(isinstance(document, dict) and set(document) == {
        "schema_version", "backend", "device", "precision", "integrator", "timestep_policy",
        "fixture", "runs", "gpu_receipt", "source_identity"
    }, "unexpected native measurement fields")
    require(document["source_identity"] == {
        "source_snapshot_sha256": snapshot_hash,
        "runtime_source_inputs_sha256": inputs_hash,
        "build_configuration_sha256": configuration_hash,
        "worktree_state": "clean",
    }, "native measurement is dirty or belongs to a different build")
    expected = {"dt_s", "time_s", "accepted_steps", "rejected_attempts", "m", "external_energy_j"}
    require(isinstance(document["runs"], list) and all(isinstance(row, dict) and set(row) == expected
            for row in document["runs"]), "unexpected run fields")
    if document["device"] != "cpu":
        receipt_fields = {"requested", "resolved", "executed", "device_ordinal", "precision", "integrator",
            "required_operator_mask", "resolved_device_operator_mask", "resolved_host_operator_mask",
            "resolved_unknown_operator_mask", "executed_device_operator_mask", "executed_host_operator_mask",
            "executed_unknown_operator_mask", "fallback_count", "hot_loop_full_vector_h2d_bytes",
            "hot_loop_full_vector_d2h_bytes", "hot_loop_host_compute_count", "accounting_valid"}
        require(isinstance(document["gpu_receipt"], dict) and set(document["gpu_receipt"]) == receipt_fields,
                "unexpected GPU receipt fields")
    if document["timestep_policy"] == "fixed":
        steps = [1, 2, 4] if document["precision"] == "fp32" else [4, 8, 16]
        require([row["accepted_steps"] for row in document["runs"]] == steps,
                "unexpected fixed-step study resolutions")
    else:
        require(len(document["runs"]) == 1 and
                abs(document["runs"][0]["dt_s"] - END_TIME / 2) <= END_TIME * 1e-14,
                "unexpected adaptive initial proposal")


def validate_bundle(bundle: Any, root: Path, *, for_promotion: bool = True) -> None:
    require(isinstance(bundle, dict) and set(bundle) == {
        "schema_version", "status", "scope", "source_identity", "measurements", "parity", "remaining_gates", "managed_run_receipt"
    } and bundle.get("schema_version") == SCHEMA and bundle.get("status") == "pass"
        and bundle.get("scope") == SCOPE and bundle.get("remaining_gates") == GAPS,
        "invalid RK45 algebra bundle scope")
    source = bundle["source_identity"]
    require(isinstance(source, dict) and set(source) == {
        "source_snapshot_sha256", "runtime_source_inputs_sha256", "build_configuration_sha256",
        "runtime_dirty", "runtime_dirty_patch_sha256"
    } and source["runtime_dirty"] is False and source["runtime_dirty_patch_sha256"] is None,
        "clean runtime source identity required")
    for field in ("source_snapshot_sha256", "runtime_source_inputs_sha256", "build_configuration_sha256"):
        require(isinstance(source[field], str) and re.fullmatch(r"[0-9a-f]{64}", source[field]),
                f"invalid {field}")
    # Only a clean, byte-identical checkout may mint a qualification. Archived
    # evidence stays readable after later edits. Consumers always have to match
    # its exact input hash before applying it to a particular executable.
    if for_promotion:
        digest, paths = snapshot(root)
        require(digest == source["runtime_source_inputs_sha256"] and not host_provenance(root, paths)["dirty"],
                "bundle runtime inputs are stale or dirty")
    expected = {f"{backend}-{device}-{precision}-{policy}.json": (backend, device, precision, policy)
                for backend, device, precision in LANES for policy in ("fixed", "adaptive")}
    records = bundle["measurements"]
    require(isinstance(records, dict) and set(records) == set(expected), "bundle must contain ten exact lanes")
    documents = {}
    hashes = {}
    for name, record in records.items():
        require(isinstance(record, dict) and set(record) == {"sha256", "json_utf8"}
                and isinstance(record["json_utf8"], str), "invalid measurement record")
        raw = record["json_utf8"].encode("utf-8")
        require(hashlib.sha256(raw).hexdigest() == record["sha256"], f"measurement hash mismatch: {name}")
        hashes[name] = record["sha256"]
        try:
            documents[expected[name]] = strict_json(raw)
            check_measurement_fields(documents[expected[name]], source["source_snapshot_sha256"],
                                     source["runtime_source_inputs_sha256"], source["build_configuration_sha256"])
        except (ValueError, UnicodeError) as error:
            raise EvidenceError(f"invalid measurement JSON: {name}") from error
    comparisons = compare(documents)
    require(bundle["parity"] == {"schema_version": "fullmag.llg_rk45_parity.v1", "status": "pass",
            "measurement_sha256": hashes, "comparisons": comparisons}, "parity report does not match measurements")
    require(bundle["managed_run_receipt"] == run_receipt(source["source_snapshot_sha256"],
            source["runtime_source_inputs_sha256"], source["runtime_source_inputs_sha256"], hashes, bundle["parity"],
            source["build_configuration_sha256"]),
            "managed run receipt does not match the complete bundle")
    # Archived evidence is checked against the versioned algebra contract.
    # Current source files only establish a binding for a new promotion.
    if for_promotion:
        verify_source_tableaus(root)
    else:
        verify_order_conditions()


def run_receipt(snapshot_hash, before_hash, after_hash, hashes, parity, configuration_hash):
    for value in (snapshot_hash, before_hash, after_hash, configuration_hash):
        require(isinstance(value, str) and re.fullmatch(r"[0-9a-f]{64}", value), "invalid managed source hash")
    require(before_hash == after_hash, "runtime inputs changed during managed execution")
    canonical = json.dumps(parity, sort_keys=True, separators=(",", ":"), allow_nan=False).encode()
    return {"schema_version": "fullmag.llg_rk45_managed_run.v1", "status": "pass",
            "source_snapshot_sha256": snapshot_hash, "build_configuration_sha256": configuration_hash,
            "runtime_inputs_before_sha256": before_hash,
            "runtime_inputs_after_sha256": after_hash, "measurement_sha256": hashes,
            "parity_canonical_sha256": hashlib.sha256(canonical).hexdigest()}


def validate_entry(entry, bundle):
    key = entry["key"]
    require(entry["validation_state"] == "algebra_validated" and entry["completed_gates"] == ["algebra"]
            and key["integrator"] == "rk45", "macrospin bundle cannot qualify physics or production")
    require(entry["validated_scope"] == scope_for(key["timestep_policy"]), "algebra scope mismatch")
    require(entry["runtime_dirty"] is False and entry["runtime_dirty_patch_sha256"] is None
            and entry["runtime_source_inputs_sha256"] == bundle["source_identity"]["runtime_source_inputs_sha256"],
            "registry and bundle runtime identity differ")
    precision = {"double": "fp64", "single": "fp32"}[key["precision"]]
    require(lane_id(key["backend"], key["device"], precision, key["timestep_policy"]) == key["qualification_id"],
            "registry lane does not match bundle")
    require(entry["validator_schema"] == "fullmag.llg_timestep_qualification.validator.v1"
            and isinstance(entry["validated_at"], str) and entry["validated_at"]
            and isinstance(entry["reason"], str) and entry["reason"], "incomplete algebra promotion metadata")
