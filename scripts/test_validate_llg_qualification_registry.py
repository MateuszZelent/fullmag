from __future__ import annotations

import hashlib
import importlib.util
import json
import math
from pathlib import Path

import pytest


ROOT = Path(__file__).resolve().parents[1]


def load_module(name: str, path: Path):
    spec = importlib.util.spec_from_file_location(name, path)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


registry_validator = load_module(
    "validate_llg_qualification_registry",
    ROOT / "scripts" / "validate_llg_qualification_registry.py",
)
llg_validator = load_module(
    "validate_fem_llg_time_domain_qualification",
    ROOT / "scripts" / "validate_fem_llg_time_domain_qualification.py",
)
llg_compare = load_module(
    "compare_fem_llg_time_domain_qualification",
    ROOT / "scripts" / "compare_fem_llg_time_domain_qualification.py",
)


SOURCE_HASH = "a" * 64


def test_archived_rk45_measurements_survive_registry_rotation() -> None:
    directory = ROOT / "benchmarks/fem-llg/qualification-evidence"
    bundles = sorted(directory.glob("llg-rk45-*.json"))
    assert bundles, "expected the managed RK45 measurements"
    for path in bundles:
        document = registry_validator.strict_json(path.read_bytes())
        registry_validator.validate_bundle(document, ROOT, for_promotion=False)


def test_embedded_adaptive_cuda_single_has_distinct_identity() -> None:
    document = json.loads((ROOT / "benchmarks/fem-llg/qualification-registry-v1.json").read_text())
    entries = [entry for entry in document["entries"]
               if entry["key"]["qualification_id"] == "explicit_adaptive_fdm_cuda_single"]
    assert len(entries) == 1
    entry = entries[0]
    assert entry["key"] == qualification_identity(
        qualification_id="explicit_adaptive_fdm_cuda_single", backend="fdm", device="cuda",
        precision="single", integrator="rk45", timestep_policy="adaptive")
    registry_validator.validate_registry(document, ROOT)
    if entry["validation_state"] == "unvalidated":
        assert entry["artifact_sha256"] is None
        assert entry["runtime_source_inputs_sha256"] is None
    else:
        source_hash = entry["runtime_source_inputs_sha256"]
        assert registry_validator.resolve_validation_state(document, entry["key"], source_hash, ROOT) == entry["validation_state"]
        wrong_precision = dict(entry["key"], precision="double")
        assert registry_validator.resolve_validation_state(document, wrong_precision, source_hash, ROOT) == "unvalidated"
        assert registry_validator.resolve_validation_state(document, entry["key"], "0" * 64, ROOT) == "unvalidated"


def qualification_identity(**overrides: str) -> dict[str, str]:
    identity = {
        "capability_id": "llg_td_policy_v1",
        "qualification_id": "explicit_adaptive_fem_cpu_double",
        "backend": "fem",
        "device": "cpu",
        "precision": "double",
        "integrator": "rk45",
        "timestep_policy": "adaptive",
    }
    identity.update(overrides)
    return identity


def registry_entry(artifact: Path, **overrides: object) -> dict[str, object]:
    entry: dict[str, object] = {
        "key": qualification_identity(),
        "validation_state": "physics_validated",
        "artifact_path": artifact.relative_to(artifact.parents[1]).as_posix(),
        "artifact_sha256": hashlib.sha256(artifact.read_bytes()).hexdigest(),
        "runtime_source_inputs_sha256": SOURCE_HASH,
        "runtime_dirty": False,
        "runtime_dirty_patch_sha256": None,
        "validated_scope": {
            "fixtures": ["macrospin_constant_field", "fast_mode", "relax_to_run"],
            "energy_balance_kind": "undriven_dissipative",
            "energy_balance_validator": "undriven_dissipative_energy_balance.v1",
            "power_balance_observables_complete": True,
        },
        "validated_at": "2026-07-31T00:00:00Z",
        "validator_schema": "fullmag.llg_timestep_qualification.validator.v1",
        "completed_gates": ["algebra", "physics"],
        "reason": None,
    }
    entry.update(overrides)
    return entry


def registry(entry: dict[str, object]) -> dict[str, object]:
    return {
        "schema_version": "fullmag.llg_timestep_qualification_registry.v1",
        "entries": [entry],
    }


def macrospin(alpha: float) -> dict[str, object]:
    phase = 2.211e5 * 8.0e5 * 2.0e-12 / (1 + alpha**2)
    argument = math.atanh(0.8) + alpha * phase
    transverse = 1 / math.cosh(argument)
    return {
        "alpha": alpha, "time_s": 2.0e-12,
        "m": [transverse * math.cos(phase), transverse * math.sin(phase), math.tanh(argument)],
        "vector_error": 0.0, "norm_defect": 0.0,
        "frequency_relative_error": 0.0, "damping_relative_error": 0.0,
        "accepted_steps": 201, "rejected_attempts": 0,
    }


def physical_evidence() -> dict[str, object]:
    m = [0.0, 0.0, 1.0] * 4
    alpha, gamma, kappa = 0.1, 2.211e5, 2.0e5
    omega = gamma * kappa / (1 + alpha * alpha)
    shape = [0.5, -0.5, 0.5, -0.5]
    rows = []
    for i in range(3):
        dt, time = 2e-12 / 2**i, 4e-11
        magnitude = math.exp(-alpha * omega * time)
        exact = complex(magnitude * math.cos(omega * time), magnitude * math.sin(omega * time))
        mode = exact + 1e-5 / 32**i
        rows.append({"dt_s": dt, "steps": 20 * 2**i, "time_s": time,
                     "mode": [mode.real, mode.imag], "complex_error": abs(mode - exact)})
    mode = complex(*rows[-1]["mode"])
    return {
        "source_identity": {
            "source_snapshot_sha256": "b" * 64,
            "runtime_source_inputs_sha256": SOURCE_HASH,
        },
        "energy_balance": {
            "energy_balance_kind": "undriven_dissipative",
            "energy_balance_validator": "undriven_dissipative_energy_balance.v1",
            "energy_delta_j": -1e-20, "energy_balance_tolerance_j": 1e-25,
        },
        "macrospin": [macrospin(alpha) for alpha in (0.1, 1.0, 10.0)],
        "exchange_eigenmode": {
            "integrator": "rk45", "alpha": alpha, "gamma_mu0": gamma,
            "operator_eigenvalue_am": kappa, "operator_residual_relative": 0.0,
            "operator_shape": shape, "operator_field_per_amplitude_am": [-kappa * x for x in shape],
            "observed_order": min(math.log2(a["complex_error"] / b["complex_error"]) for a, b in zip(rows, rows[1:])),
            "frequency_relative_error": abs(math.remainder(math.atan2(mode.imag, mode.real) - omega * time, math.tau)) / (omega * time),
            "decay_relative_error": abs(math.log(abs(mode)) + alpha * omega * time) / (alpha * omega * time),
            "dt_study": rows,
        },
        "fast_mode": {
            "decision": "accepted_after_rejection", "rejected_attempts": 1,
            "first_decision": "retry", "accepted_decision": "accepted",
            "first_dt_s": 1e-9, "accepted_dt_s": 1e-13, "first_eta": 2.0, "eta": 0.83,
            "initial_mode_amplitude": 1e-3, "accepted_mode_amplitude": 0.98e-3,
            "amplitude_ratio": 0.98,
        },
        "relax_to_run": {
            "relax_converged": True, "state_handoff_exact": True,
            "run_clock_zero_before_first_attempt": True, "fresh_endpoint_fields": True,
            "energy_descent_within_budget": True, "trace_replay_exact": True,
            "state_replay_within_budget": True, "energy_delta_j": -1e-20,
            "energy_budget_j": 1e-25, "demag_residual": 1e-14,
            "state_replay_max_abs_error": 0.0, "demag_residual_replay_abs_error": 0.0,
            "endpoint_m": m, "handoff_m": m, "accepted_dt_s": 1e-15,
        },
    }


def write_artifact(tmp_path: Path) -> Path:
    artifact = tmp_path / "artifacts" / "qualification.json"
    artifact.parent.mkdir()
    artifact.write_text(
        json.dumps(
            {
                "schema_version": "fem_llg_time_domain_qualification.v1",
                "status": "pass",
                "backend": "fem",
                "device": "cpu",
                "precision": "fp64",
                "integrator": "rk45",
                "timestep_policies": ["adaptive", "fixed"],
                **physical_evidence(),
            }
        )
        + "\n",
        encoding="utf-8",
    )
    return artifact


def test_accepts_valid_registry_and_resolves_exact_lane(tmp_path: Path) -> None:
    artifact = write_artifact(tmp_path)
    document = registry(registry_entry(artifact))
    registry_validator.validate_registry(document, tmp_path)
    assert registry_validator.resolve_validation_state(
        document, qualification_identity(), SOURCE_HASH, tmp_path
    ) == "physics_validated"


def test_fixed_exchange_cannot_borrow_adaptive_energy_evidence(tmp_path: Path) -> None:
    artifact = write_artifact(tmp_path)
    entry = registry_entry(artifact, key=qualification_identity(
        qualification_id="explicit_fixed_fem_cpu_double", timestep_policy="fixed"))
    with pytest.raises(registry_validator.RegistryError, match="adaptive"):
        registry_validator.validate_registry(registry(entry), tmp_path)


def test_missing_lane_resolves_unvalidated(tmp_path: Path) -> None:
    artifact = write_artifact(tmp_path)
    document = registry(registry_entry(artifact))
    assert registry_validator.resolve_validation_state(
        document,
        qualification_identity(
            device="gpu", qualification_id="explicit_adaptive_fem_gpu_double"
        ),
        SOURCE_HASH,
        tmp_path,
    ) == "unvalidated"


def test_stale_runtime_source_hash_resolves_unvalidated(tmp_path: Path) -> None:
    artifact = write_artifact(tmp_path)
    document = registry(registry_entry(artifact))
    assert registry_validator.resolve_validation_state(
        document, qualification_identity(), "b" * 64, tmp_path
    ) == "unvalidated"


def test_unknown_validation_state_is_rejected(tmp_path: Path) -> None:
    artifact = write_artifact(tmp_path)
    document = registry(registry_entry(artifact, validation_state="looks_qualified"))
    with pytest.raises(registry_validator.RegistryError, match="validation_state"):
        registry_validator.validate_registry(document, tmp_path)


def test_artifact_hash_mismatch_is_rejected_and_resolves_unvalidated(
    tmp_path: Path,
) -> None:
    artifact = write_artifact(tmp_path)
    document = registry(registry_entry(artifact, artifact_sha256="f" * 64))
    with pytest.raises(registry_validator.RegistryError, match="artifact_sha256"):
        registry_validator.validate_registry(document, tmp_path)
    assert registry_validator.resolve_validation_state(
        document, qualification_identity(), SOURCE_HASH, tmp_path
    ) == "unvalidated"


def test_promoted_artifact_identity_must_match_registry_lane(tmp_path: Path) -> None:
    artifact = write_artifact(tmp_path)
    artifact.write_text(
        artifact.read_text(encoding="utf-8").replace('"device": "cpu"', '"device": "gpu"'),
        encoding="utf-8",
    )
    entry = registry_entry(artifact)
    entry["artifact_sha256"] = hashlib.sha256(artifact.read_bytes()).hexdigest()
    with pytest.raises(registry_validator.RegistryError, match="device does not match"):
        registry_validator.validate_registry(registry(entry), tmp_path)


def test_promoted_artifact_must_declare_the_registry_timestep_policy(tmp_path: Path) -> None:
    artifact = write_artifact(tmp_path)
    artifact.write_text(
        artifact.read_text(encoding="utf-8").replace('["adaptive", "fixed"]', '["fixed"]'),
        encoding="utf-8",
    )
    entry = registry_entry(artifact)
    entry["artifact_sha256"] = hashlib.sha256(artifact.read_bytes()).hexdigest()
    with pytest.raises(registry_validator.RegistryError, match="timestep policy"):
        registry_validator.validate_registry(registry(entry), tmp_path)


def test_promoted_artifact_without_identity_schema_is_rejected(tmp_path: Path) -> None:
    artifact = write_artifact(tmp_path)
    artifact.write_text('{"status":"pass"}\n', encoding="utf-8")
    entry = registry_entry(artifact)
    entry["artifact_sha256"] = hashlib.sha256(artifact.read_bytes()).hexdigest()
    with pytest.raises(registry_validator.RegistryError, match="schema"):
        registry_validator.validate_registry(registry(entry), tmp_path)


def test_fem_single_precision_cannot_be_promoted(tmp_path: Path) -> None:
    artifact = write_artifact(tmp_path)
    document = registry(
        registry_entry(
            artifact,
            key=qualification_identity(
                precision="single",
                qualification_id="explicit_fixed_fem_gpu_single",
                device="gpu",
            ),
        )
    )
    with pytest.raises(registry_validator.RegistryError, match="single-precision FEM"):
        registry_validator.validate_registry(document, tmp_path)


def test_unknown_registry_entry_field_is_rejected(tmp_path: Path) -> None:
    artifact = write_artifact(tmp_path)
    entry = registry_entry(artifact)
    entry["unexpected"] = True
    with pytest.raises(registry_validator.RegistryError, match="exact registry fields"):
        registry_validator.validate_registry(registry(entry), tmp_path)


def test_qualification_id_must_match_lane(tmp_path: Path) -> None:
    artifact = write_artifact(tmp_path)
    entry = registry_entry(
        artifact,
        key=qualification_identity(
            qualification_id="explicit_fixed_fem_gpu_double",
        ),
    )
    with pytest.raises(registry_validator.RegistryError, match="does not match its lane"):
        registry_validator.validate_registry(registry(entry), tmp_path)


def test_unvalidated_entry_cannot_carry_promotion_metadata(tmp_path: Path) -> None:
    artifact = write_artifact(tmp_path)
    entry = registry_entry(
        artifact,
        validation_state="unvalidated",
        artifact_path=None,
        artifact_sha256=None,
        runtime_source_inputs_sha256=None,
        runtime_dirty=None,
        runtime_dirty_patch_sha256=None,
        validated_scope=None,
        validated_at=None,
        validator_schema=None,
        completed_gates=[],
        reason="not yet qualified",
    )
    entry["artifact_sha256"] = "a" * 64
    with pytest.raises(registry_validator.RegistryError, match="promotion metadata"):
        registry_validator.validate_registry(registry(entry), tmp_path)


def test_embedded_registry_covers_each_executable_lane() -> None:
    document = json.loads(
        (ROOT / "benchmarks" / "fem-llg" / "qualification-registry-v1.json").read_text(
            encoding="utf-8"
        )
    )
    registry_validator.validate_registry(document, ROOT)
    ids = {entry["key"]["qualification_id"] for entry in document["entries"]}
    assert ids == set(registry_validator.QUALIFICATION_LANES)


def test_externally_driven_artifact_rejects_monotonic_energy_validator() -> None:
    with pytest.raises(
        llg_validator.QualificationError, match="externally_driven_power_balance"
    ):
        llg_validator.validate_energy_balance(
            {
                "energy_balance_kind": "externally_driven",
                "energy_balance_validator": "undriven_dissipative_energy_balance.v1",
                "energy_delta_j": 1.0e-20,
                "source_work_j": 2.0e-20,
                "dissipated_energy_j": 1.0e-20,
                "energy_balance_residual_j": 0.0,
                "energy_balance_tolerance_j": 1.0e-25,
            }
        )


def test_qualification_artifact_requires_explicit_energy_balance_contract() -> None:
    with pytest.raises(llg_validator.QualificationError, match="energy_balance evidence"):
        llg_validator.validate(
            {
                "schema_version": "fem_llg_time_domain_qualification.v1",
                "status": "pass",
                "backend": "fem",
                "device": "cpu",
                "precision": "fp64",
            },
            "cpu",
        )


def test_cpu_gpu_parity_rejects_mismatched_energy_balance_contracts() -> None:
    cpu = {
        "energy_balance": {
            "energy_balance_kind": "undriven_dissipative",
            "energy_balance_validator": "undriven_dissipative_energy_balance.v1",
        }
    }
    gpu = {
        "energy_balance": {
            "energy_balance_kind": "externally_driven",
            "energy_balance_validator": "externally_driven_power_balance.v1",
        }
    }
    with pytest.raises(RuntimeError, match="energy balance contracts must match"):
        llg_compare.validate_parity_energy_contract(cpu, gpu)


def test_cpu_gpu_parity_compares_common_time_increment_not_relaxed_endpoint() -> None:
    cpu = {
        "relax_to_run": {
            "accepted_dt_s": 1.0e-15,
            "handoff_m": [0.0, 0.0, 1.0],
            "endpoint_m": [1.0e-4, 0.0, 1.0],
        }
    }
    gpu = {
        "relax_to_run": {
            "accepted_dt_s": 1.0e-15,
            "handoff_m": [0.2, 0.0, 0.98],
            "endpoint_m": [0.2001, 0.0, 0.98],
        }
    }
    assert (
        llg_compare.validate_relax_to_run_increment_parity(cpu, gpu)
        <= 5.0e-8
    )


def test_cpu_gpu_parity_rejects_common_time_increment_mismatch() -> None:
    cpu = {
        "relax_to_run": {
            "accepted_dt_s": 1.0e-15,
            "handoff_m": [0.0, 0.0, 1.0],
            "endpoint_m": [1.0e-4, 0.0, 1.0],
        }
    }
    gpu = {
        "relax_to_run": {
            "accepted_dt_s": 1.0e-15,
            "handoff_m": [0.2, 0.0, 0.98],
            "endpoint_m": [0.2002, 0.0, 0.98],
        }
    }
    with pytest.raises(RuntimeError, match="common-time increment parity budget"):
        llg_compare.validate_relax_to_run_increment_parity(cpu, gpu)


@pytest.mark.parametrize("kind", ["externally_driven", "spin_torque_driven"])
def test_driven_artifact_without_complete_power_balance_is_rejected(kind: str) -> None:
    validator = {
        "externally_driven": "externally_driven_power_balance.v1",
        "spin_torque_driven": "spin_torque_power_balance.v1",
    }[kind]
    with pytest.raises(llg_validator.QualificationError, match="source_work_j"):
        llg_validator.validate_energy_balance(
            {
                "energy_balance_kind": kind,
                "energy_balance_validator": validator,
                "energy_delta_j": 1.0e-20,
                "dissipated_energy_j": 1.0e-20,
                "energy_balance_residual_j": 0.0,
                "energy_balance_tolerance_j": 1.0e-25,
            }
        )


@pytest.mark.parametrize("field,value", [
    ("m", [0.0] * 3), ("m", [0.0, 0.0, 1.0]), ("time_s", 1.0e-12),
    ("norm_defect", -1e-25), ("vector_error", -1e-25), ("norm_defect", 4e-12),
    ("frequency_relative_error", -1e-16), ("damping_relative_error", -1e-16),
    ("accepted_steps", True),
])
def test_macrospin_measurements_are_checked_against_vector(tmp_path, field, value):
    data = json.loads(write_artifact(tmp_path).read_text())
    data["macrospin"][1][field] = value
    with pytest.raises(llg_validator.QualificationError):
        llg_validator.validate(data, "cpu")


@pytest.mark.parametrize("torque", [False, True])
def test_recompute_signed_power_balance_in_joules(tmp_path, torque):
    data = json.loads(write_artifact(tmp_path).read_text())
    balance = data["energy_balance"] = {
        "energy_balance_kind": "spin_torque_driven" if torque else "externally_driven",
        "energy_balance_validator": ("spin_torque" if torque else "externally_driven") + "_power_balance.v1",
        "energy_balance_tolerance_j": 1e-22, "energy_delta_j": 1e-18,
        "source_work_j": 3e-18 if torque else 2e-18, "dissipated_energy_j": 1e-18,
        "energy_balance_residual_j": 0.0,
    }
    if torque:
        balance["nonconservative_work_j"] = -1e-18
    llg_validator.validate(data, "cpu")
    for patch in (
        {"source_work_j": 0.0}, {"energy_balance_residual_j": 1e-23},
        {"dissipated_energy_j": -1e-18, "energy_delta_j": 3e-18},
    ):
        with pytest.raises(llg_validator.QualificationError):
            llg_validator.validate({**data, "energy_balance": {**balance, **patch}}, "cpu")


@pytest.mark.parametrize("inconsistency", [
    "header", "missing_fixture", "runtime_hash", "no_snapshot", "scope",
    "wrong_energy", "no_production_evidence", "unphysical", "order", "malformed",
    "handoff_m", "endpoint_m", "accepted_dt_s", "delta", "budget",
])
def test_promotions_require_hash_bound_physical_evidence(tmp_path, inconsistency):
    artifact = write_artifact(tmp_path)
    data = json.loads(artifact.read_text())
    entry = registry_entry(artifact)
    if inconsistency == "header":
        for key in physical_evidence():
            del data[key]
    elif inconsistency == "missing_fixture":
        del data["fast_mode"]
    elif inconsistency == "runtime_hash":
        data["source_identity"]["runtime_source_inputs_sha256"] = "c" * 64
    elif inconsistency == "no_snapshot":
        del data["source_identity"]["source_snapshot_sha256"]
    elif inconsistency == "scope":
        entry["validated_scope"]["fixtures"] = ["unsupported_model"]
    elif inconsistency == "wrong_energy":
        entry["validated_scope"]["energy_balance_kind"] = "spin_torque_driven"
    elif inconsistency == "no_production_evidence":
        entry["validation_state"] = "production_qualified"
        entry["completed_gates"].append("production")
    elif inconsistency in {"handoff_m", "endpoint_m"}:
        data["relax_to_run"][inconsistency][3:6] = [0.0] * 3
    elif inconsistency == "accepted_dt_s":
        data["relax_to_run"]["accepted_dt_s"] = 0.0
    elif inconsistency == "delta":
        data["energy_balance"]["energy_delta_j"] *= 2
    elif inconsistency == "budget":
        data["energy_balance"]["energy_balance_tolerance_j"] *= 2
    elif inconsistency == "unphysical":
        data["macrospin"][0]["m"] = [0.0] * 3
    elif inconsistency == "order":
        data["exchange_eigenmode"]["dt_study"][2]["complex_error"] = 1.0
    else:
        data["macrospin"][1] = None
    artifact.write_text(json.dumps(data))
    entry["artifact_sha256"] = hashlib.sha256(artifact.read_bytes()).hexdigest()
    assert registry_validator.resolve_validation_state(
        registry(entry), qualification_identity(), SOURCE_HASH, tmp_path
    ) == "unvalidated"
