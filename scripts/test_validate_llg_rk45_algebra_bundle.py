"""Synthetic fixtures test the algebra bundle validator, never qualification evidence."""
import copy
import hashlib
import json
import math
from pathlib import Path

import pytest

import validate_llg_rk45_algebra_bundle as algebra
import validate_llg_qualification_registry as registry
from compare_llg_rk45_measurements import compare, LANES
from validate_llg_rk45_lane_evidence import END_TIME, FIELD, exact_macrospin, EvidenceError


ROOT = Path(__file__).resolve().parents[1]
HASH = "a" * 64


def receipt(backend, precision):
    mask = 0x1d1 if backend == "fem" else 0x63
    return {"requested": "strict_device", "resolved": "device_resident",
            "executed": "cuda_" + backend, "device_ordinal": 0, "precision": precision,
            "integrator": "rk45", "required_operator_mask": mask,
            "resolved_device_operator_mask": mask, "resolved_host_operator_mask": 0,
            "resolved_unknown_operator_mask": 0, "executed_device_operator_mask": mask,
            "executed_host_operator_mask": 0, "executed_unknown_operator_mask": 0,
            "fallback_count": 0, "hot_loop_full_vector_h2d_bytes": 0,
            "hot_loop_full_vector_d2h_bytes": 0, "hot_loop_host_compute_count": 0,
            "accounting_valid": True}


def measurement(backend, device, precision, policy):
    x, y, z = exact_macrospin(END_TIME)
    volume = (12e-9)**3 / 6 if backend == "fem" else (2e-9)**3
    runs = []
    steps = ([1, 2, 4] if precision == "fp32" else [4, 8, 16]) if policy == "fixed" else [16]
    for n in steps:
        error = ((1e-3 * (1 / n)**5 if precision == "fp32" else 1e-5 * (4 / n)**5)
                 if policy == "fixed" else 1e-9)
        m = [x * math.cos(error) - y * math.sin(error),
             x * math.sin(error) + y * math.cos(error), z]
        runs.append({"dt_s": END_TIME / (n if policy == "fixed" else 2), "time_s": END_TIME,
                     "accepted_steps": n, "rejected_attempts": int(policy == "adaptive"),
                     "m": m, "external_energy_j": -4 * math.pi * 1e-7 * 8e5 * FIELD * volume * z})
    return {"schema_version": "fullmag.llg_rk45_native_measurement.v1", "backend": backend,
            "device": device, "precision": precision, "integrator": "rk45", "timestep_policy": policy,
            "fixture": "macrospin_constant_field", "runs": runs,
            "source_identity": {"source_snapshot_sha256": HASH, "runtime_source_inputs_sha256": HASH,
                                "worktree_state": "clean", "build_configuration_sha256": HASH},
            "gpu_receipt": None if device == "cpu" else receipt(backend, precision)}


def bundle():
    docs, records = {}, {}
    for backend, device, precision in LANES:
        for policy in ("fixed", "adaptive"):
            doc = measurement(backend, device, precision, policy)
            name = f"{backend}-{device}-{precision}-{policy}.json"
            raw = json.dumps(doc, separators=(",", ":"))
            docs[backend, device, precision, policy] = doc
            records[name] = {"sha256": hashlib.sha256(raw.encode()).hexdigest(), "json_utf8": raw}
    hashes = {name: record["sha256"] for name, record in records.items()}
    parity = {"schema_version": "fullmag.llg_rk45_parity.v1", "status": "pass",
              "measurement_sha256": hashes, "comparisons": compare(docs)}
    return {"schema_version": algebra.SCHEMA, "status": "pass", "scope": algebra.SCOPE,
            "source_identity": {"source_snapshot_sha256": HASH, "runtime_source_inputs_sha256": HASH,
                                "build_configuration_sha256": HASH,
                                "runtime_dirty": False, "runtime_dirty_patch_sha256": None},
            "measurements": records, "parity": parity, "remaining_gates": copy.deepcopy(algebra.GAPS),
            "managed_run_receipt": algebra.run_receipt(HASH, HASH, HASH, hashes, parity, HASH)}


@pytest.fixture
def isolated_bundle(monkeypatch):
    monkeypatch.setattr(algebra, "snapshot", lambda root: (HASH, []))
    monkeypatch.setattr(algebra, "host_provenance", lambda root, paths: {"dirty": False})
    monkeypatch.setattr(algebra, "verify_source_tableaus", lambda root: None)
    return bundle()


def test_real_source_tableaus_and_order_conditions():
    algebra.verify_source_tableaus(ROOT)


def empty_registry():
    entries = []
    for name, (backend, device, precision, policy) in registry.QUALIFICATION_LANES.items():
        key = {"capability_id": "llg_td_policy_v1", "qualification_id": name, "backend": backend,
               "device": device, "precision": precision, "integrator": "rk45", "timestep_policy": policy}
        entries.append({"key": key, "validation_state": "unvalidated", "artifact_path": None,
                        "artifact_sha256": None, "runtime_source_inputs_sha256": None,
                        "runtime_dirty": None, "runtime_dirty_patch_sha256": None, "validated_scope": None,
                        "validated_at": None, "validator_schema": None, "completed_gates": [], "reason": "test"})
    return {"schema_version": registry.REGISTRY_SCHEMA, "entries": entries}


@pytest.mark.parametrize("mode", [0o644, 0o640, 0o600])
def test_atomic_promotion_preserves_registry_access(isolated_bundle, tmp_path, monkeypatch, mode):
    import os
    import stat
    import sys
    from promote_llg_rk45_algebra_bundle import main

    if os.name != "posix":
        pytest.skip("Unix file permissions")
    registry_file = tmp_path / "benchmarks/fem-llg/qualification-registry-v1.json"
    registry_file.parent.mkdir(parents=True)
    registry_file.write_text(json.dumps(empty_registry()))
    registry_file.chmod(mode)
    output = registry_file.parent / "qualification-evidence/bundle.json"
    for name, record in isolated_bundle["measurements"].items():
        (tmp_path / name).write_bytes(record["json_utf8"].encode())
    parity = tmp_path / "rk45-parity.json"
    parity.write_text(json.dumps(isolated_bundle["parity"]))
    receipt = tmp_path / "rk45-managed-run.json"
    receipt.write_text(json.dumps(isolated_bundle["managed_run_receipt"]))
    monkeypatch.setattr(sys, "argv", ["promote", "--repo-root", str(tmp_path),
        "--measurements", str(tmp_path), "--parity-report", str(parity), "--run-receipt", str(receipt),
        "--source-snapshot-sha256", HASH, "--runtime-inputs-sha256", HASH,
        "--output", str(output), "--registry", str(registry_file), "--write-registry"])
    assert main() == 0
    assert stat.S_IMODE(registry_file.stat().st_mode) == mode
    assert stat.S_IMODE(output.stat().st_mode) == mode
    assert len(json.loads(registry_file.read_bytes())["entries"]) == 10


def test_complete_bundle_and_registry(isolated_bundle, tmp_path):
    payload = (json.dumps(isolated_bundle, sort_keys=True) + "\n").encode()
    path = tmp_path / "bundle.json"
    path.write_bytes(payload)
    from promote_llg_rk45_algebra_bundle import promote
    doc = promote(empty_registry(), isolated_bundle,
                  path.name, hashlib.sha256(payload).hexdigest())
    registry.validate_registry(doc, tmp_path)
    for entry in doc["entries"]:
        assert registry.resolve_validation_state(doc, entry["key"], HASH, tmp_path) == "algebra_validated"
        assert registry.resolve_validation_state(doc, entry["key"], "b" * 64, tmp_path) == "unvalidated"
    missing = copy.deepcopy(doc)
    missing["entries"].pop()
    with pytest.raises(registry.RegistryError):
        registry.validate_registry(missing, tmp_path)
    for field, value in (("validation_state", "physics_validated"),
                         ("completed_gates", ["algebra", "physics"]),
                         ("validated_scope", {"fixtures": ["macrospin_constant_field"]})):
        bad = copy.deepcopy(doc)
        bad["entries"][0][field] = value
        with pytest.raises(registry.RegistryError):
            registry.validate_registry(bad, tmp_path)


@pytest.mark.parametrize("mutate", [
    lambda b: b["measurements"].pop(next(iter(b["measurements"]))),
    lambda b: b["measurements"][next(iter(b["measurements"]))].update(sha256="b" * 64),
    lambda b: b["parity"].update(status="fail"),
    lambda b: b["managed_run_receipt"].update(runtime_inputs_after_sha256="b" * 64),
    lambda b: b["source_identity"].update(runtime_dirty=True),
    lambda b: b["source_identity"].update(build_configuration_sha256="b" * 64),
    lambda b: b["managed_run_receipt"].update(build_configuration_sha256="b" * 64),
    lambda b: b["source_identity"].update(runtime_source_inputs_sha256="b" * 64),
    lambda b: b["remaining_gates"]["fixed"].clear(),
    lambda b: b.update(scope="physics_validated"),
    lambda b: b.update(extra=True),
])
def test_bad_bundles_rejected(isolated_bundle, mutate):
    mutate(isolated_bundle)
    with pytest.raises(EvidenceError):
        algebra.validate_bundle(isolated_bundle, ROOT)


def test_other_checkout_can_read_evidence_but_cannot_promote_it(isolated_bundle, monkeypatch):
    monkeypatch.setattr(algebra, "snapshot", lambda root: ("e" * 64, []))
    algebra.validate_bundle(isolated_bundle, ROOT, for_promotion=False)
    with pytest.raises(EvidenceError, match="stale or dirty"):
        algebra.validate_bundle(isolated_bundle, ROOT)


def test_dirty_checkout_cannot_promote_even_with_matching_hash(isolated_bundle, monkeypatch):
    monkeypatch.setattr(algebra, "host_provenance", lambda root, paths: {"dirty": True})
    with pytest.raises(EvidenceError, match="stale or dirty"):
        algebra.validate_bundle(isolated_bundle, ROOT)


@pytest.mark.parametrize("field, value", [
    ("source_snapshot_sha256", "e" * 64), ("runtime_source_inputs_sha256", "e" * 64),
    ("worktree_state", "dirty"), ("build_configuration_sha256", "e" * 64),
])
def test_rehashed_measurement_cannot_acquire_a_new_build_identity(isolated_bundle, field, value):
    record = isolated_bundle["measurements"]["fdm-cuda-fp64-fixed.json"]
    doc = json.loads(record["json_utf8"])
    doc["source_identity"][field] = value
    record["json_utf8"] = json.dumps(doc)
    record["sha256"] = hashlib.sha256(record["json_utf8"].encode()).hexdigest()
    with pytest.raises(EvidenceError, match="different build"):
        algebra.validate_bundle(isolated_bundle, ROOT)


def test_measurement_seal_requires_native_identity_and_stable_sources(isolated_bundle, tmp_path):
    from seal_llg_rk45_measurements import seal_measurements
    from promote_llg_rk45_algebra_bundle import build_bundle

    for name, record in isolated_bundle["measurements"].items():
        (tmp_path / name).write_bytes(record["json_utf8"].encode())
    parity = tmp_path / "rk45-parity.json"
    parity.write_text(json.dumps(isolated_bundle["parity"]))
    receipt = tmp_path / "rk45-managed-run.json"
    with pytest.raises(EvidenceError, match="different build"):
        seal_measurements(tmp_path, "e" * 64, HASH, HASH, HASH)
    with pytest.raises(EvidenceError, match="changed"):
        seal_measurements(tmp_path, HASH, HASH, "b" * 64, HASH)
    assert not receipt.exists()
    seal_measurements(tmp_path, HASH, HASH, HASH, HASH)
    bound = build_bundle(tmp_path, parity, HASH, HASH, json.loads(receipt.read_bytes()))
    assert bound == isolated_bundle
    with pytest.raises(FileExistsError):
        seal_measurements(tmp_path, HASH, HASH, HASH, HASH)


def test_rehashed_bad_measurement_is_rejected(isolated_bundle):
    record = isolated_bundle["measurements"]["fdm-cuda-fp64-fixed.json"]
    doc = json.loads(record["json_utf8"])
    doc["gpu_receipt"]["fallback_count"] = 1
    record["json_utf8"] = json.dumps(doc)
    record["sha256"] = hashlib.sha256(record["json_utf8"].encode()).hexdigest()
    with pytest.raises(EvidenceError):
        algebra.validate_bundle(isolated_bundle, ROOT)


def test_duplicate_json_and_source_coefficients_rejected():
    with pytest.raises(EvidenceError):
        algebra.strict_json('{"x":1,"x":2}')
    with pytest.raises(EvidenceError):
        algebra.strict_json('{"x":NaN}')
    source = (ROOT / "crates/fullmag-engine/src/fdm/cpu/integrators.rs").read_text()
    with pytest.raises(EvidenceError):
        algebra.verify_named(source.replace("35.0 / 384.0", "36.0 / 384.0"), True)

def test_cpu_gpu_parity_cannot_be_bypassed_with_rehashed_measurement(isolated_bundle):
    record = isolated_bundle["measurements"]["fdm-cuda-fp64-fixed.json"]
    doc = json.loads(record["json_utf8"])
    m = doc["runs"][0]["m"]
    angle = 1e-5
    m[0], m[1] = (m[0] * math.cos(angle) - m[1] * math.sin(angle),
                  m[0] * math.sin(angle) + m[1] * math.cos(angle))
    record["json_utf8"] = json.dumps(doc)
    record["sha256"] = hashlib.sha256(record["json_utf8"].encode()).hexdigest()
    with pytest.raises(EvidenceError, match="CPU/GPU"):
        algebra.validate_bundle(isolated_bundle, ROOT)


def test_archive_never_reads_current_tableau_or_manifest(isolated_bundle, monkeypatch, tmp_path):
    def missing_current_sources(*args):
        raise FileNotFoundError("current checkout has no tableau")
    monkeypatch.setattr(algebra, "verify_source_tableaus", missing_current_sources)
    algebra.validate_bundle(isolated_bundle, tmp_path, for_promotion=False)
    with pytest.raises(FileNotFoundError, match="current checkout"):
        algebra.validate_bundle(isolated_bundle, tmp_path, for_promotion=True)


def test_archive_still_checks_exact_order_conditions(isolated_bundle, monkeypatch):
    weights = list(algebra.B)
    weights[0] += 1
    monkeypatch.setattr(algebra, "B", tuple(weights))
    with pytest.raises(EvidenceError, match="DP order"):
        algebra.validate_bundle(isolated_bundle, ROOT, for_promotion=False)


def test_archive_rejects_rebound_source_identity(isolated_bundle):
    isolated_bundle["source_identity"]["runtime_source_inputs_sha256"] = "b" * 64
    with pytest.raises(EvidenceError, match="different build"):
        algebra.validate_bundle(isolated_bundle, ROOT, for_promotion=False)


def test_runtime_input_inventory_includes_templates_and_configuration(tmp_path):
    import hash_llg_rk45_runtime_sources as inputs
    (tmp_path / "scripts").mkdir()
    (tmp_path / inputs.MANIFEST).write_text(
        "backends/fem\n" + "docker/fem-gpu\n" + "?.cargo/config\n" + "?.cargo/config.toml\n", encoding="utf-8")
    (tmp_path / "backends/fem").mkdir(parents=True)
    (tmp_path / "docker/fem-gpu").mkdir(parents=True)
    for name in ("config.hpp.in", "CMakeLists.txt", "data.json", "ignored.md"):
        (tmp_path / "backends/fem" / name).write_text("one")
    for name in ("Dockerfile", "patch.diff", "setup.sh", "Dockerfile.dockerignore"):
        (tmp_path / "docker/fem-gpu" / name).write_text("one")
    first, paths = inputs.snapshot(tmp_path)
    assert Path("backends/fem/config.hpp.in") in paths
    assert Path("backends/fem/data.json") in paths
    assert Path("backends/fem/ignored.md") not in paths
    assert Path("docker/fem-gpu/patch.diff") in paths
    assert Path("docker/fem-gpu/Dockerfile.dockerignore") in paths
    (tmp_path / "backends/fem/config.hpp.in").write_text("two")
    second, _ = inputs.snapshot(tmp_path)
    assert second != first
    (tmp_path / ".cargo").mkdir()
    (tmp_path / ".cargo/config.toml").write_text("[build]\n")
    (tmp_path / ".cargo/config").write_text("[build]\n")
    third, paths = inputs.snapshot(tmp_path)
    assert third != second and {Path(".cargo/config"), Path(".cargo/config.toml")} <= set(paths)


def test_runtime_input_manifest_rejects_aliases_and_symlinks(tmp_path):
    import hash_llg_rk45_runtime_sources as inputs
    (tmp_path / "scripts").mkdir()
    manifest = tmp_path / inputs.MANIFEST
    manifest.write_text("file\n?file\n")
    with pytest.raises(ValueError, match="manifest"):
        inputs.input_paths(tmp_path)
    manifest.write_text("link\n")
    (tmp_path / "real").write_text("source")
    (tmp_path / "link").symlink_to(tmp_path / "real")
    with pytest.raises(ValueError, match="symlink"):
        inputs.input_paths(tmp_path)
