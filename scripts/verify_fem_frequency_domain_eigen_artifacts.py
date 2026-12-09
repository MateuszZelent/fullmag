#!/usr/bin/env python3
"""Validate FEM frequency-domain modal eigen artifacts."""

from __future__ import annotations

import argparse
import csv
import hashlib
import json
import math
import sys
from pathlib import Path

from comsol_modal_field_certificate import ArtifactBundleReader
import frequency_domain_generation
from fem_linearization_identity_replay import (
    IdentityReplayError, replay_identity_preimage, strict_json_object,
)
from fem_equilibrium_identity_replay import (
    EquilibriumIdentityReplayError, replay_equilibrium_identity_preimages,
)


TWO_PI = 2.0 * math.pi
MU0 = 1.2566370614359173e-6
PRODUCTION_SHIFT_INVERT_SOLVER_MODELS = {
    "slepc_multi_shift_invert_production_cpu_dense",
}
PRODUCTION_K_PATH_MAX_RESIDUAL_RELATIVE_L2 = 1.0e-6
PRODUCTION_K_PATH_MAX_TANGENT_LEAKAGE_ABS = 1.0e-8
ALLOWED_MODAL_PHASOR_CONVENTIONS = {
    "exp_i_omega_t",
    "exp_plus_i_omega_t",
    "exp_minus_i_omega_t",
    "not_applicable_real_reference",
}
ALLOWED_MODAL_EIGENVALUE_MAPPINGS = {
    "lambda_eq_i_omega",
    "lambda_imag_positive_frequency",
    "omega_rad_s_eq_gamma0_rad_s_per_A_m_times_effective_field_lambda_A_per_m",
}
ALLOWED_MODAL_ALGEBRAIC_FORMS = {
    "reference_effective_field_generalized",
    "linearized_llg_generalized",
    "gyrotropic_generalized",
    "k0_macrospin_field_generalized_to_gyrotropic_modal",
    "full_coupled_poisson_airbox_augmented_gauge",
    "full_coupled_descriptor",
    "schur_reduced_descriptor",
}
ALLOWED_TRACKING_SCORE_SUMMARY_SOURCES = {
    "seed_only",
    "frequency_score_fallback",
    "modal_overlap_weighted_score",
    "modal_overlap_unweighted_score",
    "modal_subspace_transport_score",
    "modal_overlap_unavailable",
    "mixed_modal_overlap_and_frequency_fallback",
    "mixed_modal_tracking_methods",
}
ALLOWED_TRACKING_SCORE_POINT_SOURCES = {
    "seed",
    "frequency_score_fallback",
    "modal_overlap_weighted_score",
    "modal_overlap_unweighted_score",
    "modal_subspace_transport_score",
    "modal_overlap_unavailable",
}
TRACKING_SOURCES_REQUIRING_MODAL_OVERLAP = {
    "modal_overlap_weighted_score",
    "modal_overlap_unweighted_score",
    "modal_subspace_transport_score",
    "mixed_modal_overlap_and_frequency_fallback",
    "mixed_modal_tracking_methods",
}
PRODUCTION_MODAL_K_PATH_SUMMARY_TRACKING_SOURCES = {
    "modal_overlap_weighted_score",
}
PRODUCTION_MODAL_K_PATH_TRACKING_METHODS = {
    "overlap_hungarian",
}
GPU_MODAL_KITTEL_SOLVER_ALGORITHMS = {
    "gpu_device_krylov_modal_eigen",
    "gpu_dense_k0_macrospin_modal_eigen",
}
GPU_MODAL_KITTEL_CAPABILITY_STATUSES = {
    "partial_production_executable",
    "production_executable",
    "validated",
}
REFERENCE_FULL_2X2_FLOQUET_REJECTION_CONTRACTS = {
    "production_cpu_modal_nonzero_k_floquet_operator_missing": {
        "production_cpu_rejection_scope": "selected_spectrum_nonzero_k_floquet_modal",
        "required_operator_contract": "bloch_floquet_tangent_operator_with_periodic_pairs",
        "required_operator_payload_kind": "bloch_floquet_tangent_operator",
        "modal_periodic_pair_contract_available": False,
    },
    "production_cpu_modal_dynamic_demag_k_operator_missing": {
        "production_cpu_rejection_scope": (
            "selected_spectrum_nonzero_k_floquet_modal_dynamic_demag"
        ),
        "required_operator_contract": "bloch_floquet_tangent_operator_with_dynamic_demag_k",
        "required_operator_payload_kind": "bloch_floquet_tangent_operator",
        "required_demag_payload_kind": "dynamic_demag_k_operator",
        "dynamic_demag_operator_source": "missing_numeric_fem_demag_k",
        "modal_periodic_pair_contract_available": False,
    },
}

# R4 discovery binds paths and sample coverage. The additive own-identity
# preimage is replayed exactly when published; full physical payload replay
# remains a separate, explicitly unqualified gate.
R4_SIGNED_SIDECAR_DEFINITIONS = {
    "accepted_fem_equilibrium_fields_v1_paths": (
        "accepted_fem_equilibrium_fields.v1.json",
        "v7",
    ),
    "accepted_fem_equilibrium_fields_v2_paths": (
        "accepted_fem_equilibrium_fields.v2.json",
        "v8",
    ),
    "linearization_identity_v2_paths": (
        "linearization_identity.v2.json",
        "v8",
    ),
    "certified_fem_equilibrium_fields_v1_paths": (
        "certified_fem_equilibrium_fields.v1.json",
        "v7",
    ),
    "certified_fem_equilibrium_fields_v2_paths": (
        "certified_fem_equilibrium_fields.v2.json",
        "v8",
    ),
    "recomputed_fem_linearization_certificate_v1_paths": (
        "recomputed_fem_linearization_certificate.v1.json",
        "v7",
    ),
    "recomputed_fem_linearization_certificate_v2_paths": (
        "recomputed_fem_linearization_certificate.v2.json",
        "v8",
    ),
}

R4_ACCEPTED_SIDECAR_KEYS = (
    "accepted_fem_equilibrium_fields_v1_paths",
    "accepted_fem_equilibrium_fields_v2_paths",
)
R4_IDENTITY_SIDECAR_KEY = "linearization_identity_v2_paths"
R4_IDENTITY_PREIMAGE_KEY = "linearization_identity_preimage_v1_paths"
R4_NEW_SIDECAR_KEYS = (
    "certified_fem_equilibrium_fields_v1_paths",
    "certified_fem_equilibrium_fields_v2_paths",
    "recomputed_fem_linearization_certificate_v1_paths",
    "recomputed_fem_linearization_certificate_v2_paths",
)
R4_SIDECAR_FAMILY = {
    "accepted_fem_equilibrium_fields_v1_paths": "v1",
    "accepted_fem_equilibrium_fields_v2_paths": "v2",
    "certified_fem_equilibrium_fields_v1_paths": "v1",
    "certified_fem_equilibrium_fields_v2_paths": "v2",
    "recomputed_fem_linearization_certificate_v1_paths": "v1",
    "recomputed_fem_linearization_certificate_v2_paths": "v2",
}

R4_DISCOVERY_STATUSES = {
    "historical",
    "missing_accepted",
    "missing_identity",
    "missing_recomputed",
    "payload_replay_pending",
}

MAX_PRIMARY_DISPERSION_CSV_BYTES = 16 * 1024 * 1024


def fail(message: str) -> None:
    raise SystemExit(f"invalid frequency-domain eigen artifacts:\n{message}")


def _logical_bundle_path(path: Path, bundle_reader: ArtifactBundleReader) -> str:
    """Map a root-visible path back to its captured logical member spelling."""
    candidate = Path(path)
    if not candidate.is_absolute():
        candidate = bundle_reader.root / candidate
    try:
        relative = candidate.relative_to(bundle_reader.root)
        logical = relative.as_posix()
        bundle_reader.logical_path(logical)
    except (ValueError, OSError) as error:
        fail(f"artifact path is not a safe logical bundle member: {path}: {error}")
    return logical


def _read_artifact_bytes(
    path: Path,
    *,
    maximum_bytes: int,
    bundle_reader: ArtifactBundleReader | None = None,
    name: str = "artifact",
) -> bytes:
    """Read bounded bytes, using the captured reader whenever one is supplied."""
    if bundle_reader is not None:
        logical = _logical_bundle_path(path, bundle_reader)
        try:
            return bundle_reader.read_bytes(logical, maximum_bytes=maximum_bytes)
        except (OSError, ValueError) as error:
            fail(f"cannot read {name} {logical}: {error}")
    try:
        with Path(path).open("rb") as stream:
            data = stream.read(maximum_bytes + 1)
    except OSError as error:
        fail(f"cannot read {name} {path}: {error}")
    if len(data) > maximum_bytes:
        fail(f"{name} exceeds the {maximum_bytes}-byte read budget: {path}")
    return data


def _verified_member_size(
    path: Path,
    *,
    bundle_reader: ArtifactBundleReader,
    name: str,
) -> int:
    logical = _logical_bundle_path(path, bundle_reader)
    if bundle_reader.generation is not None:
        try:
            return bundle_reader.generation.verify_member(logical).byte_length
        except (OSError, ValueError) as error:
            fail(f"cannot verify {name} generation member {logical}: {error}")
    require_file(path, bundle_reader)
    try:
        return path.stat().st_size
    except OSError as error:
        fail(f"cannot inspect {name} {logical}: {error}")


def load_json(
    path: Path,
    bundle_reader: ArtifactBundleReader | None = None,
) -> dict:
    require_file(path, bundle_reader)
    raw = _read_artifact_bytes(
        path,
        maximum_bytes=frequency_domain_generation.DEFAULT_MAX_JSON_BYTES,
        bundle_reader=bundle_reader,
        name="JSON artifact",
    )
    try:
        value = json.loads(raw.decode("utf-8"))
    except (UnicodeError, json.JSONDecodeError) as error:
        fail(f"invalid JSON artifact {path}: {error}")
    if not isinstance(value, dict):
        fail(f"JSON artifact {path} must be an object")
    return value


def require_file(
    path: Path,
    bundle_reader: ArtifactBundleReader | None = None,
) -> None:
    if bundle_reader is not None:
        logical = _logical_bundle_path(path, bundle_reader)
        try:
            if bundle_reader.has_member(logical):
                return
        except (OSError, ValueError) as error:
            fail(f"invalid artifact member {logical}: {error}")
        fail(f"missing required artifact generation member: {logical}")
    if not path.is_file():
        fail(f"missing required artifact: {path}")


def require_bundle_path(
    root: Path,
    value: object,
    name: str,
    bundle_reader: ArtifactBundleReader | None = None,
) -> tuple[str, Path]:
    """Resolve an artifact path without permitting escape from the bundle."""
    relative_path = require_non_empty_string(value, name)
    candidate = Path(relative_path)
    if candidate.is_absolute() or ".." in candidate.parts:
        fail(f"{name} must be a relative path inside the artifact bundle")
    if bundle_reader is not None:
        try:
            logical_path = bundle_reader.logical_path(relative_path)
            if not bundle_reader.has_member(relative_path):
                fail(f"{name}: {relative_path} is not a member of the captured artifact generation")
        except (OSError, ValueError) as error:
            fail(f"{name} is not a safe captured artifact path: {error}")
        return relative_path, logical_path
    root_resolved = root.resolve()
    resolved = (root / candidate).resolve()
    try:
        resolved.relative_to(root_resolved)
    except ValueError:
        fail(f"{name} escapes the artifact bundle")
    require_file(resolved)
    return relative_path, resolved


def sha256_file_token(
    path: Path,
    bundle_reader: ArtifactBundleReader | None = None,
) -> str:
    if bundle_reader is not None:
        logical = _logical_bundle_path(path, bundle_reader)
        try:
            record = bundle_reader.record_for(logical)
        except ValueError:
            _read_artifact_bytes(
                path,
                maximum_bytes=frequency_domain_generation.DEFAULT_MAX_JSON_BYTES,
                bundle_reader=bundle_reader,
                name="hashed artifact",
            )
            try:
                record = bundle_reader.record_for(logical)
            except ValueError as error:
                fail(f"cannot obtain verified artifact digest for {logical}: {error}")
        return str(record["sha256"])
    return "sha256:" + hashlib.sha256(path.read_bytes()).hexdigest()


def serde_json_compact_bytes(value: object) -> bytes:
    """Serialize JSON with the compact, key-sorted serde_json::Value form."""

    def encode(item: object) -> str:
        if item is None:
            return "null"
        if item is True:
            return "true"
        if item is False:
            return "false"
        if isinstance(item, int):
            return str(item)
        if isinstance(item, float):
            if not math.isfinite(item):
                fail("field_sweep canonical digest contains a non-finite number")
            rendered = repr(item)
            if "e" in rendered:
                mantissa, exponent = rendered.split("e", 1)
                sign = ""
                if exponent[0] in "+-":
                    sign, exponent = exponent[0], exponent[1:]
                exponent_value = int(f"{sign}{exponent}")
                if -5 <= exponent_value < 0:
                    digits = mantissa.replace(".", "").lstrip("-")
                    prefix = "-" if mantissa.startswith("-") else ""
                    zero_count = -exponent_value - 1
                    rendered = f"{prefix}0.{('0' * zero_count)}{digits}"
                else:
                    rendered = f"{mantissa}e{sign}{int(exponent)}"
            return rendered
        if isinstance(item, str):
            return json.dumps(item, ensure_ascii=False)
        if isinstance(item, list):
            return "[" + ",".join(encode(entry) for entry in item) + "]"
        if isinstance(item, dict):
            if not all(isinstance(key, str) for key in item):
                fail("field_sweep canonical digest requires string object keys")
            return "{" + ",".join(
                f"{json.dumps(key, ensure_ascii=False)}:{encode(item[key])}"
                for key in sorted(item)
            ) + "}"
        fail("field_sweep canonical digest contains a non-JSON value")

    return encode(value).encode("utf-8")


def canonical_artifact_self_digest(artifact: dict, name: str) -> str:
    normalized = dict(artifact)
    normalized["revision"] = ""
    normalized["content_sha256"] = ""
    try:
        canonical_bytes = serde_json_compact_bytes(normalized)
    except (TypeError, ValueError) as error:
        fail(f"{name} cannot be canonically serialized: {error}")
    return "sha256:" + hashlib.sha256(canonical_bytes).hexdigest()


def require_equal(actual: object, expected: object, name: str) -> None:
    if actual != expected:
        fail(f"{name}: got {actual!r}, expected {expected!r}")


def validate_reference_full_2x2_floquet_rejection_contract(
    diagnostics: dict,
    *,
    prefix: str,
    expected_reason: str | None = None,
) -> str:
    reason = diagnostics.get("production_cpu_rejection_reason")
    if expected_reason is not None:
        require_equal(
            reason,
            expected_reason,
            f"{prefix}.production_cpu_rejection_reason",
        )
    if reason not in REFERENCE_FULL_2X2_FLOQUET_REJECTION_CONTRACTS:
        fail(
            f"{prefix}.production_cpu_rejection_reason: got {reason!r}, expected one of "
            f"{sorted(REFERENCE_FULL_2X2_FLOQUET_REJECTION_CONTRACTS)}"
        )
    contract = REFERENCE_FULL_2X2_FLOQUET_REJECTION_CONTRACTS[reason]
    for key, expected in contract.items():
        require_equal(diagnostics.get(key), expected, f"{prefix}.{key}")
    return reason


def require_non_empty_string(value: object, name: str) -> str:
    if not isinstance(value, str) or not value.strip():
        fail(f"{name} must be a non-empty string")
    return value


def require_sha256_token(value: object, name: str) -> str:
    token = require_non_empty_string(value, name)
    prefix = "sha256:"
    if not token.startswith(prefix) or len(token) != len(prefix) + 64:
        fail(f"{name} must be a sha256:<64 hex chars> token")
    suffix = token[len(prefix) :]
    if any(char not in "0123456789abcdef" for char in suffix):
        fail(f"{name} must use lowercase hex sha256 encoding")
    return token


def equilibrium_artifact_v7_digest(artifact: dict) -> str:
    preimage = dict(artifact)
    preimage.pop("content_sha256", None)
    preimage.pop("equilibrium_id", None)
    try:
        canonical_bytes = serde_json_compact_bytes(preimage)
    except (TypeError, ValueError) as error:
        fail(
            "equilibrium_artifact cannot be canonically serialized for "
            f"content_sha256 validation: {error}"
        )
    return "sha256:" + hashlib.sha256(canonical_bytes).hexdigest()


def equilibrium_artifact_v8_digest(artifact: dict) -> str:
    """Return the v8 content digest without changing the frozen v7 helper."""
    preimage = dict(artifact)
    preimage.pop("content_sha256", None)
    preimage.pop("equilibrium_id", None)
    try:
        canonical_bytes = serde_json_compact_bytes(preimage)
    except (TypeError, ValueError) as error:
        fail(
            "equilibrium_artifact_v8 cannot be canonically serialized for "
            f"content_sha256 validation: {error}"
        )
    return "sha256:" + hashlib.sha256(canonical_bytes).hexdigest()


def linearization_state_v7_digest(state: dict) -> str:
    """Return the canonical content digest used by LinearizationState.v7."""
    preimage = dict(state)
    preimage.pop("content_sha256", None)
    preimage.pop("linearization_state_id", None)
    try:
        canonical_bytes = serde_json_compact_bytes(preimage)
    except (TypeError, ValueError) as error:
        fail(
            "LinearizationState.v7 cannot be canonically serialized for "
            f"content_sha256 validation: {error}"
        )
    return "sha256:" + hashlib.sha256(canonical_bytes).hexdigest()


CANONICAL_EQUILIBRIUM_MATERIAL_IDENTITY_KIND = "canonical_equilibrium_material.v2"
CANONICAL_EQUILIBRIUM_MATERIAL_PROVENANCE_SCOPE = "materialization_plan"
V8_MATERIAL_IDENTITY_FIELDS = (
    "material_signature",
    "material_identity_kind",
    "material_provenance_signature",
    "material_provenance_scope",
)


def validate_canonical_equilibrium_material_identity(
    payload: dict, name: str
) -> tuple[str, str]:
    """Validate the four-field v8/v7 canonical/raw material identity contract."""
    if not isinstance(payload, dict):
        fail(f"{name} must be an object")
    canonical_signature = require_sha256_token(
        payload.get("material_signature"), f"{name}.material_signature"
    )
    require_equal(
        payload.get("material_identity_kind"),
        CANONICAL_EQUILIBRIUM_MATERIAL_IDENTITY_KIND,
        f"{name}.material_identity_kind",
    )
    provenance_signature = require_sha256_token(
        payload.get("material_provenance_signature"),
        f"{name}.material_provenance_signature",
    )
    require_equal(
        payload.get("material_provenance_scope"),
        CANONICAL_EQUILIBRIUM_MATERIAL_PROVENANCE_SCOPE,
        f"{name}.material_provenance_scope",
    )
    return canonical_signature, provenance_signature


def _reject_v8_material_identity_fields(payload: dict, name: str) -> None:
    for field_name in V8_MATERIAL_IDENTITY_FIELDS[1:]:
        if field_name in payload:
            fail(
                f"{name}.{field_name} is not allowed in the frozen legacy "
                "schema"
            )


def _require_non_negative_finite_number(value: object, name: str) -> float:
    if isinstance(value, bool):
        fail(f"{name} must be a finite number")
    number = require_finite_number(value, name)
    if number < 0.0:
        fail(f"{name} must be non-negative")
    return number


def validate_equilibrium_artifact_v7_payload(
    artifact: dict, expected_content_sha256: object | None = None
) -> None:
    """Validate an equilibrium v7 payload independently of its bundle path."""
    if not isinstance(artifact, dict):
        fail("equilibrium_artifact must be an object")
    schema_version = artifact.get("schema_version")
    if schema_version == "equilibrium_artifact.v6":
        fail(
            "equilibrium_artifact_v6_uncertified: rerun relaxation or migrate "
            "with source completion evidence"
        )
    if isinstance(artifact, dict):
        _reject_v8_material_identity_fields(artifact, "equilibrium_artifact")
    require_equal(
        schema_version,
        "equilibrium_artifact.v7",
        "equilibrium_artifact.schema_version",
    )
    accepted_for_linearization = require_boolean(
        artifact.get("accepted_for_linearization"),
        "equilibrium_artifact.accepted_for_linearization",
    )
    require_equal(
        accepted_for_linearization,
        True,
        "equilibrium_artifact.accepted_for_linearization",
    )
    certificate = artifact.get("acceptance_certificate")
    if not isinstance(certificate, dict):
        fail("equilibrium_artifact.acceptance_certificate must be an object")
    criterion = certificate.get("criterion")
    expected = {
        "torque": ("max_torque_apm", "A/m", "torque"),
        "energy": ("total_energy_plateau_range_j", "J", "energy"),
    }.get(criterion)
    if expected is None:
        fail("equilibrium_artifact.acceptance_certificate.criterion is invalid")
    metric_kind, unit, stop_reason = expected
    require_equal(
        certificate.get("metric_kind"),
        metric_kind,
        "equilibrium_artifact.acceptance_certificate.metric_kind",
    )
    require_equal(
        certificate.get("unit"),
        unit,
        "equilibrium_artifact.acceptance_certificate.unit",
    )
    require_equal(
        certificate.get("stop_reason"),
        stop_reason,
        "equilibrium_artifact.acceptance_certificate.stop_reason",
    )
    require_equal(
        certificate.get("status"),
        "completed",
        "equilibrium_artifact.acceptance_certificate.status",
    )
    converged = require_boolean(
        certificate.get("converged"),
        "equilibrium_artifact.acceptance_certificate.converged",
    )
    require_equal(
        converged,
        True,
        "equilibrium_artifact.acceptance_certificate.converged",
    )
    metric_value = _require_non_negative_finite_number(
        certificate.get("metric_value"),
        "equilibrium_artifact.acceptance_certificate.metric_value",
    )
    threshold = _require_non_negative_finite_number(
        certificate.get("threshold"),
        "equilibrium_artifact.acceptance_certificate.threshold",
    )
    if metric_value > threshold:
        fail(
            "equilibrium_artifact.acceptance_certificate.metric_value must "
            "satisfy its non-negative threshold"
        )
    completion_sha256 = require_sha256_token(
        certificate.get("completion_sha256"),
        "equilibrium_artifact.acceptance_certificate.completion_sha256",
    )
    require_equal(
        artifact.get("completion_sha256"),
        completion_sha256,
        "equilibrium_artifact.completion_sha256",
    )
    content_sha256 = require_sha256_token(
        artifact.get("content_sha256"),
        "equilibrium_artifact.content_sha256",
    )
    require_equal(
        content_sha256,
        equilibrium_artifact_v7_digest(artifact),
        "equilibrium_artifact.content_sha256",
    )
    if expected_content_sha256 is not None:
        expected_content_sha256 = require_sha256_token(
            expected_content_sha256,
            "expected_content_sha256",
        )
        require_equal(
            content_sha256,
            expected_content_sha256,
            "expected_content_sha256",
        )
    require_equal(
        artifact.get("equilibrium_id"),
        "equilibrium_artifact.v7:" + content_sha256.removeprefix("sha256:"),
        "equilibrium_artifact.equilibrium_id",
    )
    observables = artifact.get("observables")
    if not isinstance(observables, dict):
        fail("equilibrium_artifact.observables must be an object")
    for field_name in ["max_torque_Apm", "max_torque_T", "max_torque_relative"]:
        _require_non_negative_finite_number(
            observables.get(field_name),
            f"equilibrium_artifact.observables.{field_name}",
        )
    integrity = artifact.get("representation_integrity")
    if not isinstance(integrity, dict):
        fail("equilibrium_artifact.representation_integrity must be an object")
    _require_non_negative_finite_number(
        integrity.get("m0_norm_tolerance"),
        "equilibrium_artifact.representation_integrity.m0_norm_tolerance",
    )


def validate_equilibrium_artifact_v8_payload(
    artifact: dict, expected_content_sha256: object | None = None
) -> None:
    """Validate v8 and its canonical/raw equilibrium material identity."""
    if not isinstance(artifact, dict):
        fail("equilibrium_artifact must be an object")
    require_equal(
        artifact.get("schema_version"),
        "equilibrium_artifact.v8",
        "equilibrium_artifact.schema_version",
    )
    require_equal(
        require_boolean(
            artifact.get("accepted_for_linearization"),
            "equilibrium_artifact.accepted_for_linearization",
        ),
        True,
        "equilibrium_artifact.accepted_for_linearization",
    )
    certificate = artifact.get("acceptance_certificate")
    if not isinstance(certificate, dict):
        fail("equilibrium_artifact.acceptance_certificate must be an object")
    expected = {
        "torque": ("max_torque_apm", "A/m", "torque"),
        "energy": ("total_energy_plateau_range_j", "J", "energy"),
    }.get(certificate.get("criterion"))
    if expected is None:
        fail("equilibrium_artifact.acceptance_certificate.criterion is invalid")
    metric_kind, unit, stop_reason = expected
    require_equal(
        certificate.get("metric_kind"),
        metric_kind,
        "equilibrium_artifact.acceptance_certificate.metric_kind",
    )
    require_equal(
        certificate.get("unit"), unit,
        "equilibrium_artifact.acceptance_certificate.unit",
    )
    require_equal(
        certificate.get("stop_reason"), stop_reason,
        "equilibrium_artifact.acceptance_certificate.stop_reason",
    )
    require_equal(
        certificate.get("status"), "completed",
        "equilibrium_artifact.acceptance_certificate.status",
    )
    require_equal(
        require_boolean(
            certificate.get("converged"),
            "equilibrium_artifact.acceptance_certificate.converged",
        ),
        True,
        "equilibrium_artifact.acceptance_certificate.converged",
    )
    metric_value = _require_non_negative_finite_number(
        certificate.get("metric_value"),
        "equilibrium_artifact.acceptance_certificate.metric_value",
    )
    threshold = _require_non_negative_finite_number(
        certificate.get("threshold"),
        "equilibrium_artifact.acceptance_certificate.threshold",
    )
    if metric_value > threshold:
        fail(
            "equilibrium_artifact.acceptance_certificate.metric_value must "
            "satisfy its non-negative threshold"
        )
    completion_sha256 = require_sha256_token(
        certificate.get("completion_sha256"),
        "equilibrium_artifact.acceptance_certificate.completion_sha256",
    )
    require_equal(
        artifact.get("completion_sha256"), completion_sha256,
        "equilibrium_artifact.completion_sha256",
    )
    content_sha256 = require_sha256_token(
        artifact.get("content_sha256"),
        "equilibrium_artifact.content_sha256",
    )
    require_equal(
        content_sha256,
        equilibrium_artifact_v8_digest(artifact),
        "equilibrium_artifact.content_sha256",
    )
    if expected_content_sha256 is not None:
        require_equal(
            content_sha256,
            require_sha256_token(expected_content_sha256, "expected_content_sha256"),
            "expected_content_sha256",
        )
    require_equal(
        artifact.get("equilibrium_id"),
        "equilibrium_artifact.v8:" + content_sha256.removeprefix("sha256:"),
        "equilibrium_artifact.equilibrium_id",
    )
    observables = artifact.get("observables")
    if not isinstance(observables, dict):
        fail("equilibrium_artifact.observables must be an object")
    for field_name in ["max_torque_Apm", "max_torque_T", "max_torque_relative"]:
        _require_non_negative_finite_number(
            observables.get(field_name),
            f"equilibrium_artifact.observables.{field_name}",
        )
    integrity = artifact.get("representation_integrity")
    if not isinstance(integrity, dict):
        fail("equilibrium_artifact.representation_integrity must be an object")
    _require_non_negative_finite_number(
        integrity.get("m0_norm_tolerance"),
        "equilibrium_artifact.representation_integrity.m0_norm_tolerance",
    )
    validate_canonical_equilibrium_material_identity(
        artifact, "equilibrium_artifact"
    )


def validate_linearization_state_v7_payload(
    state: dict,
    equilibrium: dict,
    expected_content_sha256: object | None = None,
) -> None:
    """Validate v7 state and bind canonical material to the v8 source."""
    if not isinstance(state, dict):
        fail("linearization_state must be an object")
    require_equal(
        state.get("schema_version"),
        "LinearizationState.v7",
        "linearization_state.schema_version",
    )
    require_equal(
        require_boolean(
            state.get("accepted_for_frequency_operator"),
            "linearization_state.accepted_for_frequency_operator",
        ),
        True,
        "linearization_state.accepted_for_frequency_operator",
    )
    if not isinstance(equilibrium, dict):
        fail("linearization_state source equilibrium must be an object")
    require_equal(
        equilibrium.get("schema_version"),
        "equilibrium_artifact.v8",
        "linearization_state.source_equilibrium_schema",
    )
    equilibrium_digest = require_sha256_token(
        equilibrium.get("content_sha256"),
        "equilibrium_artifact.content_sha256",
    )
    equilibrium_id = require_non_empty_string(
        equilibrium.get("equilibrium_id"),
        "equilibrium_artifact.equilibrium_id",
    )
    require_equal(
        state.get("source_equilibrium_artifact"),
        equilibrium_digest,
        "linearization_state.source_equilibrium_artifact",
    )
    require_equal(
        state.get("source_equilibrium_id"),
        equilibrium_id,
        "linearization_state.source_equilibrium_id",
    )
    content_sha256 = require_sha256_token(
        state.get("content_sha256"),
        "linearization_state.content_sha256",
    )
    require_equal(
        content_sha256,
        linearization_state_v7_digest(state),
        "linearization_state.content_sha256",
    )
    if expected_content_sha256 is not None:
        require_equal(
            content_sha256,
            require_sha256_token(
                expected_content_sha256, "expected_linearization_state_sha256"
            ),
            "expected_linearization_state_sha256",
        )
    require_equal(
        state.get("linearization_state_id"),
        "LinearizationState.v7:" + content_sha256.removeprefix("sha256:"),
        "linearization_state.linearization_state_id",
    )
    equilibrium_material_signature, _ = validate_canonical_equilibrium_material_identity(
        equilibrium, "equilibrium_artifact"
    )
    state_material_signature, _ = validate_canonical_equilibrium_material_identity(
        state, "linearization_state"
    )
    require_equal(
        state_material_signature,
        equilibrium_material_signature,
        "linearization_state.material_signature",
    )


def validate_linearization_state_v6_payload(
    state: dict,
    equilibrium: dict,
    expected_content_sha256: object | None = None,
) -> None:
    """Validate the frozen legacy v6 state binding without v8 identity fields."""
    if not isinstance(state, dict):
        fail("linearization_state must be an object")
    require_equal(
        state.get("schema_version"),
        "LinearizationState.v6",
        "linearization_state.schema_version",
    )
    _reject_v8_material_identity_fields(state, "linearization_state")
    require_equal(
        require_boolean(
            state.get("accepted_for_frequency_operator"),
            "linearization_state.accepted_for_frequency_operator",
        ),
        True,
        "linearization_state.accepted_for_frequency_operator",
    )
    if not isinstance(equilibrium, dict):
        fail("linearization_state source equilibrium must be an object")
    require_equal(
        equilibrium.get("schema_version"),
        "equilibrium_artifact.v7",
        "linearization_state.source_equilibrium_schema",
    )
    equilibrium_digest = require_sha256_token(
        equilibrium.get("content_sha256"),
        "equilibrium_artifact.content_sha256",
    )
    equilibrium_id = require_non_empty_string(
        equilibrium.get("equilibrium_id"),
        "equilibrium_artifact.equilibrium_id",
    )
    require_equal(
        state.get("source_equilibrium_artifact"),
        equilibrium_digest,
        "linearization_state.source_equilibrium_artifact",
    )
    require_equal(
        state.get("source_equilibrium_id"),
        equilibrium_id,
        "linearization_state.source_equilibrium_id",
    )
    content_sha256 = require_sha256_token(
        state.get("content_sha256"),
        "linearization_state.content_sha256",
    )
    require_equal(
        content_sha256,
        linearization_state_v7_digest(state),
        "linearization_state.content_sha256",
    )
    if expected_content_sha256 is not None:
        require_equal(
            content_sha256,
            require_sha256_token(
                expected_content_sha256, "expected_linearization_state_sha256"
            ),
            "expected_linearization_state_sha256",
        )
    require_equal(
        state.get("linearization_state_id"),
        "LinearizationState.v6:" + content_sha256.removeprefix("sha256:"),
        "linearization_state.linearization_state_id",
    )


def _state_sample_key(relative_path: str, filename: str) -> str:
    normalized = Path(relative_path).as_posix()
    prefix = "eigen/metadata/"
    if not normalized.startswith(prefix) or not normalized.endswith(filename):
        fail(
            f"state artifact path must be under eigen/metadata and end with "
            f"{filename}"
        )
    middle = normalized[len(prefix) : -len(filename)]
    if middle.endswith("/"):
        middle = middle[:-1]
    return middle


def _r4_sidecar_sample_index(relative_path: str, filename: str, name: str) -> int:
    """Return the canonical sample index from one R4 sidecar path.

    The path is part of the signed multi-k manifest contract.  Keep this
    check stricter than the generic bundle-path resolver: accepting an
    arbitrary directory below ``eigen/metadata`` would make the sample
    binding ambiguous, even when the file itself exists.
    """
    normalized = Path(relative_path).as_posix()
    if relative_path != normalized:
        fail(f"{name} must use canonical forward-slash separators")
    prefix = "eigen/metadata/sample_"
    suffix = f"/{filename}"
    if not normalized.startswith(prefix) or not normalized.endswith(suffix):
        fail(
            f"{name} must use eigen/metadata/sample_NNNN/{filename}"
        )
    token = normalized[len(prefix) : -len(suffix)]
    if not token.isdigit():
        fail(f"{name} has an invalid sample index")
    sample_index = int(token)
    if token != f"{sample_index:04d}":
        fail(f"{name} must use the canonical sample_{sample_index:04d} directory")
    return sample_index


def _declared_r4_sidecar_paths(
    root: Path,
    artifacts: dict,
    key: str,
    filename: str,
    bundle_reader: ArtifactBundleReader | None = None,
) -> dict[int, tuple[str, Path]] | None:
    """Resolve one optional R4 plural sidecar array.

    ``None`` means that a historical manifest does not know this key.  An
    explicitly present empty list is valid for a newer spectrum-only
    manifest.  Non-empty arrays are required to contain existing canonical
    paths, one path per sample index, without traversal or duplicates.
    """
    if key not in artifacts:
        return None
    value = artifacts[key]
    if not isinstance(value, list):
        fail(f"manifest.artifacts.{key} must be a list")
    if any(not isinstance(item, str) for item in value):
        fail(f"manifest.artifacts.{key} must be a list of paths")
    if len(set(value)) != len(value):
        fail(f"manifest.artifacts.{key} must not contain duplicate paths")
    result: dict[int, tuple[str, Path]] = {}
    for index, item in enumerate(value):
        relative_path, artifact_path = require_bundle_path(
            root,
            item,
            f"manifest.artifacts.{key}[{index}]",
            bundle_reader,
        )
        sample_index = _r4_sidecar_sample_index(
            relative_path,
            filename,
            f"manifest.artifacts.{key}[{index}]",
        )
        if sample_index in result:
            fail(
                f"manifest.artifacts.{key} contains duplicate sample index "
                f"{sample_index}"
            )
        result[sample_index] = (relative_path, artifact_path)
    return result


def _native_input_diagnostics_sample_index(
    relative_path: str, filename: str, name: str
) -> int:
    """Return the sample index from the nested native-input sidecar path."""
    normalized = Path(relative_path).as_posix()
    if relative_path != normalized:
        fail(f"{name} must use canonical forward-slash separators")
    prefix = "eigen/metadata/sample_"
    suffix = f"/nonshared_source/{filename}"
    if not normalized.startswith(prefix) or not normalized.endswith(suffix):
        fail(
            f"{name} must use "
            f"eigen/metadata/sample_NNNN/nonshared_source/{filename}"
        )
    token = normalized[len(prefix) : -len(suffix)]
    if not token.isdigit():
        fail(f"{name} has an invalid sample index")
    sample_index = int(token)
    if token != f"{sample_index:04d}":
        fail(f"{name} must use the canonical sample_{sample_index:04d} directory")
    return sample_index


def _declared_nonshared_native_input_diagnostics_paths(
    root: Path,
    artifacts: dict,
    computed_sample_indices: set[int] | None,
    bundle_reader: ArtifactBundleReader | None = None,
) -> dict[str, object]:
    """Validate the additive final-C-ABI pair independently of old sidecars.

    The three historical non-shared sidecar arrays are intentionally not
    consulted here.  This keeps old manifests readable while making any
    explicitly declared native-input pair fail closed on partial coverage,
    wrong nesting, duplicate paths, or a sidecar whose own binding fields do
    not name the manifest path and sample.
    """
    definitions = (
        (
            "nonshared_floquet_native_input_diagnostics_v1_paths",
            "native_input_operator_diagnostics.v1.json",
            "nonshared_floquet_native_input_diagnostics_v1_path",
        ),
        (
            "nonshared_floquet_native_input_diagnostics_preimage_v1_paths",
            "native_input_operator_diagnostics_preimage.v1.json",
            "nonshared_floquet_native_input_diagnostics_preimage_v1_path",
        ),
    )
    present = [key in artifacts for key, _, _ in definitions]
    aliases_present = [alias in artifacts for _, _, alias in definitions]
    if not any(present) and not any(aliases_present):
        return {
            "status": "historical",
            "reason": "native-input diagnostic path arrays are absent",
            "sample_indices": [],
            "structural_complete": False,
            "qualification": "NOT_VERIFIED",
        }
    if present != [True, True]:
        fail(
            "manifest.artifacts native-input diagnostic path arrays must "
            "declare both final and preimage families together"
        )
    paths_by_key: dict[str, dict[int, tuple[str, Path]]] = {}
    for key, filename, alias in definitions:
        declared = artifacts[key]
        if not isinstance(declared, list):
            fail(f"manifest.artifacts.{key} must be a list")
        if any(not isinstance(item, str) for item in declared):
            fail(f"manifest.artifacts.{key} must be a list of paths")
        if len(set(declared)) != len(declared):
            fail(f"manifest.artifacts.{key} must not contain duplicate paths")
        paths: dict[int, tuple[str, Path]] = {}
        for position, item in enumerate(declared):
            relative, artifact_path = require_bundle_path(
                root,
                item,
                f"manifest.artifacts.{key}[{position}]",
                bundle_reader,
            )
            sample_index = _native_input_diagnostics_sample_index(
                relative, filename, f"manifest.artifacts.{key}[{position}]"
            )
            if sample_index in paths:
                fail(
                    f"manifest.artifacts.{key} contains duplicate sample index "
                    f"{sample_index}"
                )
            paths[sample_index] = (relative, artifact_path)
        if list(paths) != sorted(paths):
            fail(f"manifest.artifacts.{key} must be ordered by sample index")
        paths_by_key[key] = paths
        alias_value = artifacts.get(alias)
        if alias not in artifacts:
            if len(paths) == 1:
                fail(
                    f"manifest.artifacts.{alias} is required for a complete "
                    "single-sample native-input pair"
                )
        elif alias_value is not None:
            alias_relative, alias_path = require_bundle_path(
                root, alias_value, f"manifest.artifacts.{alias}", bundle_reader
            )
            alias_sample = _native_input_diagnostics_sample_index(
                alias_relative, filename, f"manifest.artifacts.{alias}"
            )
            if len(paths) != 1 or alias_sample not in paths:
                fail(
                    f"manifest.artifacts.{alias} must be null unless its "
                    "plural family contains exactly one sample"
                )
            if paths[alias_sample][0] != alias_relative or paths[alias_sample][1] != alias_path:
                fail(
                    f"manifest.artifacts.{alias} differs from its plural "
                    "sample set"
                )
        elif len(paths) == 1:
            fail(
                f"manifest.artifacts.{alias} cannot be null for a complete "
                "single-sample native-input pair"
            )

    final_key, preimage_key = (definitions[0][0], definitions[1][0])
    final_paths = paths_by_key[final_key]
    preimage_paths = paths_by_key[preimage_key]
    if set(final_paths) != set(preimage_paths):
        fail(
            "manifest.artifacts native-input final and preimage sample "
            "index sets must match"
        )
    sample_indices = set(final_paths)
    if computed_sample_indices is not None and sample_indices != computed_sample_indices:
        fail(
            "manifest.artifacts native-input diagnostic sample index set "
            "must match computed spectrum samples"
        )
    if not sample_indices:
        return {
            "status": "historical",
            "reason": "native-input diagnostic path arrays are explicitly empty",
            "sample_indices": [],
            "structural_complete": False,
            "qualification": "NOT_VERIFIED",
        }

    for sample_index in sorted(sample_indices):
        final_relative, final_path = final_paths[sample_index]
        preimage_relative, _preimage_path = preimage_paths[sample_index]
        try:
            final = strict_json_object(
                _read_artifact_bytes(
                    final_path,
                    maximum_bytes=frequency_domain_generation.DEFAULT_MAX_JSON_BYTES,
                    bundle_reader=bundle_reader,
                    name="native-input diagnostic manifest sidecar",
                ),
                "native-input diagnostic manifest sidecar",
            )
        except (IdentityReplayError, OSError) as error:
            fail(f"native-input diagnostic manifest sidecar is invalid: {error}")
        require_equal(
            final.get("nonshared_floquet_native_input_diagnostics_schema"),
            "nonshared_floquet_native_input_diagnostics.v1",
            "native-input diagnostic sidecar schema",
        )
        final_sample_index = final.get(
            "nonshared_floquet_native_input_diagnostics_sample_index"
        )
        if type(final_sample_index) is not int:
            fail("native-input diagnostic sidecar sample_index must be an integer")
        require_equal(
            final_sample_index,
            sample_index,
            "native-input diagnostic sidecar sample_index",
        )
        require_equal(
            final.get("nonshared_floquet_native_input_diagnostics_path"),
            final_relative,
            "native-input diagnostic sidecar path binding",
        )
        require_equal(
            final.get("nonshared_floquet_native_input_diagnostics_preimage_path"),
            preimage_relative,
            "native-input diagnostic sidecar preimage binding",
        )
    return {
        "status": "path_coverage_complete",
        "reason": "native-input diagnostic arrays and sidecar bindings cover every computed sample",
        "sample_indices": sorted(sample_indices),
        "structural_complete": True,
        "qualification": "NOT_VERIFIED",
    }


def _legacy_state_sample_indices(
    root: Path,
    artifacts: dict,
    schema: str,
    bundle_reader: ArtifactBundleReader | None = None,
) -> set[int]:
    """Return the sample indices of one existing v7/v6 or v8/v7 pair."""
    pairs = _state_path_pairs(
        root,
        {"artifacts": artifacts},
        schema=schema,
        bundle_reader=bundle_reader,
    )
    indices: set[int] = set()
    for _, _, _, sample_key in pairs:
        if sample_key == "":
            sample_index = 0
        else:
            token = sample_key.removeprefix("sample_")
            if not token.isdigit() or token != f"{int(token):04d}":
                fail(
                    f"manifest.artifacts {schema} state paths have an invalid "
                    f"sample key {sample_key!r}"
                )
            sample_index = int(token)
        if sample_index in indices:
            fail(
                f"manifest.artifacts {schema} state paths contain duplicate "
                f"sample index {sample_index}"
            )
        indices.add(sample_index)
    return indices


def _r4_discovery_result(
    status: str,
    reason: str,
    *,
    accepted_family: str | None = None,
    accepted_sample_indices: set[int] | None = None,
    identity_sample_indices: set[int] | None = None,
    missing_recomputed_keys: list[str] | None = None,
    computed_sample_indices: set[int] | None = None,
    identity_content_sha256_by_sample: dict[str, str] | None = None,
    equilibrium_preimage_sha256_by_sample: dict[str, dict[str, str]] | None = None,
) -> dict[str, object]:
    if status not in R4_DISCOVERY_STATUSES:
        raise ValueError(f"unknown R4 discovery status: {status}")
    return {
        "status": status,
        "reason": reason,
        "accepted_family": accepted_family,
        "accepted_sample_indices": sorted(accepted_sample_indices or set()),
        "identity_sample_indices": sorted(identity_sample_indices or set()),
        "missing_recomputed_keys": sorted(missing_recomputed_keys or []),
        "computed_sample_indices": (
            None
            if computed_sample_indices is None
            else sorted(computed_sample_indices)
        ),
        "identity_content_digest_status": (
            "verified_exact_preimage"
            if identity_content_sha256_by_sample else "unverified_missing_preimage"
        ),
        "identity_content_sha256_by_sample": dict(identity_content_sha256_by_sample or {}),
        "equilibrium_preimage_digest_status": (
            "verified_five_exact_preimages"
            if equilibrium_preimage_sha256_by_sample else "unverified_missing_preimage"
        ),
        "equilibrium_preimage_sha256_by_sample": dict(equilibrium_preimage_sha256_by_sample or {}),
    }


def _state_family_has_paths(artifacts: dict, schema: str) -> bool:
    if schema == "v8":
        keys = (
            "equilibrium_artifact_v8_path",
            "equilibrium_artifact_v8_paths",
            "linearization_state_v7_path",
            "linearization_state_v7_paths",
        )
    else:
        keys = (
            "equilibrium_artifact_v7_path",
            "equilibrium_artifact_v7_paths",
            "linearization_state_v6_path",
            "linearization_state_v6_paths",
        )
    return any(
        key in artifacts and artifacts.get(key) not in (None, "", [])
        for key in keys
    )


def _computed_sample_indices_from_spectrum(spectrum: object) -> set[int]:
    """Return every sample the path producer actually published.

    The path producers in ``fem/eigen_path.rs`` and
    ``fem/eigen_output.rs`` (with the modal manifest adapter in
    ``eigen/artifacts/modal_manifest.rs``) publish ``sample_count`` and
    explicit ``sample_index`` records.  Use those records as the coverage
    contract; never infer a contiguous range from the largest index or from
    selected mode fields.  ``eigen/artifacts/common.rs`` only carries the
    source-revision helpers and is not the spectrum payload producer.
    """
    if not isinstance(spectrum, dict):
        fail("eigen/spectrum.v2.json must be an object")
    samples = require_object_list(spectrum.get("samples"), "spectrum.samples")
    sample_count = require_non_negative_int(
        spectrum.get("sample_count"), "spectrum.sample_count"
    )
    require_equal(sample_count, len(samples), "spectrum.sample_count")
    indices: set[int] = set()
    for position, sample in enumerate(samples):
        sample_index = require_non_negative_int(
            sample.get("sample_index"),
            f"spectrum.samples[{position}].sample_index",
        )
        if sample_index in indices:
            fail(f"spectrum.samples contains duplicate sample_index {sample_index}")
        indices.add(sample_index)
    return indices


def validate_r4_signed_sidecars(
    root: Path,
    artifacts: object,
    computed_sample_indices: set[int] | None = None,
    bundle_reader: ArtifactBundleReader | None = None,
) -> dict[str, object]:
    """Validate R4 sidecar discovery and family/sample binding.

    Historical manifests omit all R4 keys and remain valid.  A producer may
    publish an accepted sidecar family before the identity-v2 producer is
    available; that state is reported as ``missing_identity`` rather than
    being treated as a certified result.  This function validates only path
    identity and family/sample-set consistency; when supplied, the explicit
    spectrum sample set is the complete computed-sample contract. Published
    exact identity preimages are checked cryptographically. Accepted/recomputed
    physical field replay and linked source/state checks remain separate gates.
    """
    if not isinstance(artifacts, dict):
        return _r4_discovery_result(
            "historical",
            "R4 sidecar arrays are absent from a historical manifest",
            computed_sample_indices=computed_sample_indices,
        )
    keys = tuple(R4_SIGNED_SIDECAR_DEFINITIONS)
    present = [key for key in keys if key in artifacts]
    preimage_present = R4_IDENTITY_PREIMAGE_KEY in artifacts
    if not present and not preimage_present:
        return _r4_discovery_result(
            "historical",
            "R4 sidecar arrays are absent from a historical manifest",
            computed_sample_indices=computed_sample_indices,
        )
    old_keys = (*R4_ACCEPTED_SIDECAR_KEYS, R4_IDENTITY_SIDECAR_KEY)
    new_present = [key for key in R4_NEW_SIDECAR_KEYS if key in artifacts]
    missing_old = [key for key in old_keys if key not in artifacts]
    if missing_old:
        fail(
            "manifest.artifacts R4 signed sidecars must declare all plural "
            f"arrays; missing {', '.join(missing_old)}"
        )
    if new_present:
        missing_new = [key for key in R4_NEW_SIDECAR_KEYS if key not in artifacts]
        if missing_new:
            fail(
                "manifest.artifacts R4 certified/recomputed sidecars must "
                "declare all four plural arrays; missing "
                f"{', '.join(missing_new)}"
            )

    declared = {
        key: _declared_r4_sidecar_paths(
            root,
            artifacts,
            key,
            R4_SIGNED_SIDECAR_DEFINITIONS[key][0],
            bundle_reader,
        )
        for key in present
    }
    accepted_v1 = declared.get("accepted_fem_equilibrium_fields_v1_paths") or {}
    accepted_v2 = declared.get("accepted_fem_equilibrium_fields_v2_paths") or {}
    identity_v2 = declared.get(R4_IDENTITY_SIDECAR_KEY) or {}
    identity_preimages = _declared_r4_sidecar_paths(
        root, artifacts, R4_IDENTITY_PREIMAGE_KEY,
        "linearization_identity_preimage.v1.json",
        bundle_reader,
    )
    new_sidecars = {
        key: declared.get(key) or {}
        for key in R4_NEW_SIDECAR_KEYS
    }
    missing_declared_new_keys = [
        key for key in R4_NEW_SIDECAR_KEYS if not new_sidecars[key]
    ]

    if not accepted_v1 and not accepted_v2:
        if identity_v2 or identity_preimages or any(new_sidecars.values()):
            fail(
                "manifest.artifacts R4 identity/certified/recomputed sidecars "
                "cannot be declared without an accepted FEM equilibrium "
                "sidecar family"
            )
        return _r4_discovery_result(
            "missing_accepted",
            "R4 accepted FEM equilibrium sidecars are missing",
            identity_sample_indices=set(identity_v2),
            missing_recomputed_keys=missing_declared_new_keys,
            computed_sample_indices=computed_sample_indices,
        )
    if accepted_v1 and accepted_v2:
        fail(
            "manifest.artifacts R4 sidecars mix accepted FEM equilibrium "
            "field families v1 and v2"
        )
    accepted_family = "v1" if accepted_v1 else "v2"
    accepted_sample_indices = set(accepted_v1 or accepted_v2)
    if (
        computed_sample_indices is not None
        and accepted_sample_indices != set(computed_sample_indices)
    ):
        fail(
            "manifest.artifacts accepted FEM equilibrium sidecar sample index "
            "set must match the computed spectrum sample index set"
        )
    required_new_keys = [
        key for key in R4_NEW_SIDECAR_KEYS
        if R4_SIDECAR_FAMILY[key] == accepted_family
    ]
    missing_recomputed_keys = [
        key for key in required_new_keys if not new_sidecars[key]
    ]
    if identity_v2 and set(accepted_sample_indices) != set(identity_v2):
        fail(
            "manifest.artifacts accepted fields and linearization identity "
            "sample index sets must match"
        )
    # Historical bundles omit the additive exact-preimage array. Once it is
    # declared beside actual identities it must cover the complete sample set.
    if identity_preimages is not None:
        if set(identity_preimages) != set(identity_v2):
            fail("manifest.artifacts identity preimage and identity sample index sets must match")
        if identity_v2 and set(identity_preimages) != accepted_sample_indices:
            fail("manifest.artifacts identity preimage sample index set must match accepted fields")

    identity_digests: dict[str, str] = {}
    equilibrium_digests: dict[str, dict[str, str]] = {}
    for sample_index, (_, preimage_path) in (identity_preimages or {}).items():
        identity_path = identity_v2[sample_index][1]
        try:
            identity_bytes = _read_artifact_bytes(
                identity_path,
                maximum_bytes=frequency_domain_generation.DEFAULT_MAX_JSON_BYTES,
                bundle_reader=bundle_reader,
                name="linearization identity",
            )
            identity = strict_json_object(identity_bytes, "identity")
            if require_non_negative_int(identity.get("sample_index"), "identity.sample_index") != sample_index:
                fail("linearization identity sample_index must match its canonical sidecar path")
            identity_digests[str(sample_index)] = replay_identity_preimage(
                identity_bytes,
                _read_artifact_bytes(
                    preimage_path,
                    maximum_bytes=frequency_domain_generation.DEFAULT_MAX_JSON_BYTES,
                    bundle_reader=bundle_reader,
                    name="linearization identity preimage",
                ),
            )
            equilibrium_digests[str(sample_index)] = replay_equilibrium_identity_preimages(identity_bytes)
        except (IdentityReplayError, OSError) as error:
            fail(f"sample {sample_index} identity exact preimage replay failed: {error}")
        except EquilibriumIdentityReplayError as error:
            fail(f"sample {sample_index} equilibrium exact preimage replay failed: {error}")

    # Keep the already-existing state-pair binding when those sidecars are
    # declared, but do not turn their absence into a new R4 qualification
    # failure while the producer migration is still in progress.
    state_schema = "v7" if accepted_v1 else "v8"
    opposite_state_schema = "v8" if accepted_v1 else "v7"
    if _state_family_has_paths(artifacts, opposite_state_schema):
        fail(
            "manifest.artifacts accepted fields and state paths use mixed "
            "schema families"
        )
    if _state_family_has_paths(artifacts, state_schema):
        expected_state_samples = _legacy_state_sample_indices(
            root, artifacts, state_schema, bundle_reader
        )
        if set(accepted_sample_indices) != expected_state_samples:
            fail(
                "manifest.artifacts accepted fields and state sample "
                "index sets must match"
            )

    for key, paths in new_sidecars.items():
        if not paths:
            continue
        expected_family = R4_SIDECAR_FAMILY[key]
        if expected_family != accepted_family:
            fail(
                "manifest.artifacts R4 certified/recomputed sidecar "
                f"{key} uses family {expected_family}, but accepted fields "
                f"use family {accepted_family}"
            )
        if set(paths) != accepted_sample_indices:
            fail(
                "manifest.artifacts R4 certified/recomputed sidecar "
                f"{key} sample index set must match accepted fields"
            )

    if not identity_v2 and missing_recomputed_keys:
        return _r4_discovery_result(
            "missing_recomputed",
            "R4 linearization identity v2 and certified/recomputed sidecar "
            "arrays are missing or empty; accepted field payload replay is "
            "not verified",
            accepted_family=accepted_family,
            accepted_sample_indices=accepted_sample_indices,
            missing_recomputed_keys=missing_recomputed_keys,
            computed_sample_indices=computed_sample_indices,
            identity_content_sha256_by_sample=identity_digests,
            equilibrium_preimage_sha256_by_sample=equilibrium_digests,
        )
    if not identity_v2:
        return _r4_discovery_result(
            "missing_identity",
            "R4 linearization identity v2 sidecars are missing; accepted "
            "field payload replay is not verified",
            accepted_family=accepted_family,
            accepted_sample_indices=accepted_sample_indices,
            missing_recomputed_keys=missing_recomputed_keys,
            computed_sample_indices=computed_sample_indices,
            identity_content_sha256_by_sample=identity_digests,
            equilibrium_preimage_sha256_by_sample=equilibrium_digests,
        )
    if missing_recomputed_keys:
        return _r4_discovery_result(
            "missing_recomputed",
            "R4 certified/recomputed sidecar arrays are missing or empty; "
            "accepted field payload replay is not verified",
            accepted_family=accepted_family,
            accepted_sample_indices=accepted_sample_indices,
            identity_sample_indices=set(identity_v2),
            missing_recomputed_keys=missing_recomputed_keys,
            computed_sample_indices=computed_sample_indices,
            identity_content_sha256_by_sample=identity_digests,
            equilibrium_preimage_sha256_by_sample=equilibrium_digests,
        )
    return _r4_discovery_result(
        "payload_replay_pending",
        "R4 sidecar paths are structurally consistent; source payload replay "
        "is reported separately and independent operator replay remains pending",
        accepted_family=accepted_family,
        accepted_sample_indices=accepted_sample_indices,
        identity_sample_indices=set(identity_v2),
        computed_sample_indices=computed_sample_indices,
        identity_content_sha256_by_sample=identity_digests,
        equilibrium_preimage_sha256_by_sample=equilibrium_digests,
    )


def validate_producer_provenance_discovery(
    root: Path,
    artifacts: dict,
    computed_sample_indices: set[int] | None,
    bundle_reader: ArtifactBundleReader | None = None,
) -> dict[str, object]:
    """Bind additive producer paths to actual samples without qualifying payloads.

    Shared and non-shared operators use the same immutable producer record.
    Historical absence is reported, while partial coverage or a conflicting
    singular alias is rejected before any physical replay can use the paths.
    """
    paths = _declared_r4_sidecar_paths(
        root,
        artifacts,
        "producer_provenance_v1_paths",
        "producer_provenance.v1.json",
        bundle_reader,
    )
    singular = artifacts.get("producer_provenance_v1_path")
    if singular is not None:
        relative, _ = require_bundle_path(
            root,
            singular,
            "manifest.artifacts.producer_provenance_v1_path",
            bundle_reader,
        )
        index = _r4_sidecar_sample_index(
            relative, "producer_provenance.v1.json",
            "manifest.artifacts.producer_provenance_v1_path",
        )
        if not paths or index not in paths or paths[index][0] != relative:
            fail("producer provenance singular path must belong to its plural sample set")
    if not paths:
        return {
            "status": "unverified_missing_producer_provenance",
            "sample_indices": [],
            "payload_replay_status": "NOT_VERIFIED",
        }
    indices = list(paths)
    if indices != sorted(indices):
        fail("producer provenance paths must be ordered by sample_index")
    if computed_sample_indices is not None and set(indices) != computed_sample_indices:
        fail("producer provenance sample index set must match computed spectrum samples")
    return {
        "status": "producer_paths_bound",
        "sample_indices": indices,
        "payload_replay_status": "NOT_VERIFIED",
    }


def validate_consumer_plan_exact_replay(
    root: Path, artifacts: dict, computed_sample_indices: set[int] | None,
    bundle_reader: ArtifactBundleReader | None = None,
) -> dict[str, object]:
    """Bind raw consumer plan bytes to identity, without qualifying IR or assembly.

    The sidecar is the original compact serde_json plan, not an envelope.
    Parsing checks duplicate keys and non-finite values; hashing always uses
    the retained bytes, including their original field order and whitespace.
    """
    paths = _declared_r4_sidecar_paths(
        root,
        artifacts,
        "consumer_plan_snapshot_v1_paths",
        "consumer_plan_snapshot.v1.json",
        bundle_reader,
    ) or {}
    singular = artifacts.get("consumer_plan_snapshot_v1_path")
    if singular is not None:
        relative, _ = require_bundle_path(
            root, singular, "consumer_plan_snapshot_v1_path", bundle_reader
        )
        index = _r4_sidecar_sample_index(relative, "consumer_plan_snapshot.v1.json", "consumer plan alias")
        if index not in paths or paths[index][0] != relative:
            fail("consumer plan singular path must belong to its plural sample set")
    if not paths:
        return {"status": "NOT_VERIFIED", "reason": "exact consumer plan bytes absent"}
    if list(paths) != sorted(paths):
        fail("consumer plan paths must be ordered by sample_index")
    if computed_sample_indices is not None and set(paths) != computed_sample_indices:
        fail("consumer plan sample index set must match computed spectrum samples")
    identities = _declared_r4_sidecar_paths(
        root,
        artifacts,
        R4_IDENTITY_SIDECAR_KEY,
        "linearization_identity.v2.json",
        bundle_reader,
    ) or {}
    if set(paths) != set(identities):
        fail("consumer plan sample index set must match linearization identities")
    digests = {}
    for index, (_, plan_path) in paths.items():
        raw = _read_artifact_bytes(
            plan_path,
            maximum_bytes=frequency_domain_generation.DEFAULT_MAX_JSON_BYTES,
            bundle_reader=bundle_reader,
            name="exact consumer plan",
        )
        try:
            strict_json_object(raw, "exact consumer plan")
            identity = strict_json_object(
                _read_artifact_bytes(
                    identities[index][1],
                    maximum_bytes=frequency_domain_generation.DEFAULT_MAX_JSON_BYTES,
                    bundle_reader=bundle_reader,
                    name="linearization identity",
                ),
                "linearization identity",
            )
        except IdentityReplayError as error:
            fail(f"consumer plan replay sample {index}: {error}")
        if type(identity.get("sample_index")) is not int or identity["sample_index"] != index:
            fail("consumer plan identity sample_index differs from its canonical path")
        digest = "sha256:" + hashlib.sha256(raw).hexdigest()
        require_equal(identity.get("consumer_plan_snapshot_sha256"), digest, "consumer plan raw digest")
        digests[str(index)] = digest
    return {
        "status": "consumer_plan_exact_bytes_replayed", "raw_sha256_by_sample": digests,
        "plan_semantics_status": "NOT_VERIFIED", "operator_replay_status": "NOT_VERIFIED",
    }


def validate_nonshared_operator_replay(
    root: Path, artifacts: dict, computed_sample_indices: set[int] | None,
    bundle_reader: ArtifactBundleReader | None = None,
) -> dict[str, object]:
    """Replay declared nonshared samples without qualifying native FEM assembly."""
    from fem_nonshared_operator_replay import NonSharedReplayError, replay_nonshared_operator

    native_input_coverage = _declared_nonshared_native_input_diagnostics_paths(
        root, artifacts, computed_sample_indices, bundle_reader
    )

    families = (
        "nonshared_floquet_operator_identity",
        "nonshared_floquet_operator_identity_preimage",
        "nonshared_floquet_source_state",
    )
    paths = {}
    for family in families:
        key = f"{family}_v1_paths"
        declared = _declared_r4_sidecar_paths(
            root, artifacts, key, f"{family}.v1.json", bundle_reader
        ) or {}
        alias = artifacts.get(f"{family}_v1_path")
        if alias is not None and (len(declared) != 1 or alias != next(iter(declared.values()))[0]):
            fail(f"manifest.artifacts.{family}_v1_path differs from its single-sample array")
        if list(declared) != sorted(declared):
            fail(f"manifest.artifacts.{key} must be ordered by sample index")
        paths[family] = declared
    if not any(paths.values()):
        if any(f"{family}_v1_paths" in artifacts for family in families):
            fail("explicit nonshared operator replay arrays must cover computed samples")
        return {
            "status": "NOT_VERIFIED",
            "reason": "nonshared exact sidecar declarations absent",
            "native_input_diagnostics": native_input_coverage,
        }
    indices = set(paths[families[0]])
    if not indices or any(set(paths[family]) != indices for family in families):
        fail("nonshared operator replay sidecars have incomplete sample coverage")
    if computed_sample_indices is not None and indices != computed_sample_indices:
        fail("nonshared operator replay sidecars differ from computed sample coverage")
    native_indices = set(native_input_coverage["sample_indices"])
    if native_input_coverage["structural_complete"] and native_indices != indices:
        fail(
            "manifest.artifacts native-input diagnostic sample index set must "
            "match nonshared operator replay samples"
        )
    reports = {}
    for index in sorted(indices):
        try:
            report = replay_nonshared_operator(
                root, sample_index=index,
                identity_path=Path(paths[families[0]][index][0]),
                identity_preimage_path=Path(paths[families[1]][index][0]),
                source_state_path=Path(paths[families[2]][index][0]),
                read_bytes=(
                    None
                    if bundle_reader is None
                    else lambda relative, maximum_bytes: bundle_reader.read_bytes(
                        relative, maximum_bytes=maximum_bytes
                    )
                ),
                has_member=(
                    None if bundle_reader is None else bundle_reader.has_member
                ),
            )
        except NonSharedReplayError as error:
            fail(f"nonshared operator replay sample {index}: {error}")
        reports[str(index)] = report.as_dict()
        if native_input_coverage["structural_complete"] and "native_input_diagnostics" not in report.exact_refs_verified:
            fail(
                f"nonshared operator replay sample {index} did not verify the "
                "declared native-input diagnostic sidecar"
            )
    return {
        "status": "nonshared_exact_operator_relations_replayed",
        "reports_by_sample": reports,
        "native_input_diagnostics": native_input_coverage,
        "native_operator_replay_status": "NOT_VERIFIED",
        "scientific_qualification": "NOT_VERIFIED",
    }


def validate_producer_payload_replay(
    root: Path,
    manifest: dict,
    bundle_reader: ArtifactBundleReader | None = None,
) -> dict[str, object]:
    """Replay producer payloads when v2 identity is available, independently of assembly.

    This source-only gate neither validates the modal assembly family nor
    replaces the later equilibrium/state validators or operator replay.
    Nonshared bundles without this identity need their separate source-state
    replay; no shared identity is inferred or fabricated for them.
    """
    root = root.resolve()
    artifacts = manifest.get("artifacts", {})
    producers = _declared_r4_sidecar_paths(
        root,
        artifacts,
        "producer_provenance_v1_paths",
        "producer_provenance.v1.json",
        bundle_reader,
    )
    if not producers:
        return {"status": "NOT_VERIFIED", "reason": "producer provenance absent"}
    identities = _declared_r4_sidecar_paths(
        root,
        artifacts,
        R4_IDENTITY_SIDECAR_KEY,
        "linearization_identity.v2.json",
        bundle_reader,
    )
    if not identities:
        return {"status": "NOT_VERIFIED", "reason": "shared identity absent; nonshared replay required"}
    preimages = _declared_r4_sidecar_paths(
        root,
        artifacts,
        R4_IDENTITY_PREIMAGE_KEY,
        "linearization_identity_preimage.v1.json",
        bundle_reader,
    )
    if not preimages:
        return {"status": "NOT_VERIFIED", "reason": "identity exact preimage absent"}
    pairs = _state_path_pairs(
        root, manifest, schema="v8", bundle_reader=bundle_reader
    ) or _state_path_pairs(
        root, manifest, schema="v7", bundle_reader=bundle_reader
    )
    if not pairs:
        return {"status": "NOT_VERIFIED", "reason": "equilibrium/state artifacts absent"}
    state_by_index = {
        (_r4_sidecar_sample_index(relative, eq.name, "producer replay equilibrium path") if key else 0): (relative, eq, state)
        for relative, eq, state, key in pairs
    }
    if set(producers) != set(identities) or set(producers) != set(preimages) or set(producers) != set(state_by_index):
        fail("producer payload replay sample coverage differs from identity/equilibrium/state")
    from fem_producer_provenance_replay import (
        ProducerArtifactPaths, ProducerProvenanceReplayError, replay_producer_provenance,
    )
    reports = {}
    for index, (_, producer_path) in producers.items():
        identity_path = identities[index][1]
        try:
            identity = strict_json_object(
                _read_artifact_bytes(
                    identity_path,
                    maximum_bytes=frequency_domain_generation.DEFAULT_MAX_JSON_BYTES,
                    bundle_reader=bundle_reader,
                    name="linearization identity",
                ),
                "linearization identity",
            )
        except IdentityReplayError as error:
            fail(f"producer payload replay sample {index}: {error}")
        if type(identity.get("sample_index")) is not int:
            fail("producer replay identity sample_index must be an integer")
        require_equal(identity.get("sample_index"), index, "producer replay identity sample_index")
        relative, eq_path, state_path = state_by_index[index]
        eq = load_json(eq_path, bundle_reader)
        state = load_json(state_path, bundle_reader)
        for prefix, path, payload in (
            ("equilibrium_artifact", eq_path, eq), ("linearization_state", state_path, state),
        ):
            require_equal(identity.get(prefix + "_path"), path.relative_to(root).as_posix(), prefix + " replay path")
            require_equal(identity.get(prefix + "_sha256"), payload.get("content_sha256"), prefix + " replay content")
            require_equal(identity.get(prefix + "_schema"), payload.get("schema_version"), prefix + " replay schema")
        payload_paths = {}
        for name, field in (
            ("accepted_fields", "accepted_fields_path"),
            ("certified_fields", "certified_fields_path"),
            ("recomputed_certificate", "recomputed_certificate_path"),
        ):
            payload_paths[name] = require_bundle_path(
                root, identity.get(field), field, bundle_reader
            )[1]
        try:
            report = replay_producer_provenance(
                ProducerArtifactPaths(
                    producer_root=root.resolve(), provenance_path=producer_path,
                    equilibrium_magnetization_path=eq_path, identity_path=identity_path,
                    identity_preimage_path=preimages[index][1], payload_paths=payload_paths,
                ),
                expected_source_run_id=identity.get("source_run_id"),
                expected_source_stage_id=identity.get("source_stage_id"),
                expected_source_stage_kind=identity.get("source_stage_kind"),
                expected_source_snapshot_sha256=identity.get("consumer_source_snapshot_sha256"),
                read_bytes=(
                    None
                    if bundle_reader is None
                    else lambda path, maximum_bytes: _read_artifact_bytes(
                        path,
                        maximum_bytes=maximum_bytes,
                        bundle_reader=bundle_reader,
                        name="producer replay member",
                    )
                ),
            )
        except ProducerProvenanceReplayError as error:
            fail(f"producer payload replay sample {index}: {error}")
        reports[str(index)] = {
            "status": report.status, "identity_content_sha256": report.identity_content_sha256,
            "producer_sidecar_raw_sha256": report.sidecar_raw_sha256,
            "scientific_qualification": report.scientific_qualification,
        }
    return {"status": "source_payloads_replayed", "samples": reports, "operator_replay_status": "NOT_VERIFIED"}


def _declared_state_paths(
    root: Path,
    artifacts: object,
    stem: str,
    filename: str,
    bundle_reader: ArtifactBundleReader | None = None,
) -> list[tuple[str, Path, str]]:
    if not isinstance(artifacts, dict):
        return []
    singular_key = stem + "_path"
    plural_key = stem + "_paths"
    singular = artifacts.get(singular_key)
    plural = artifacts.get(plural_key)
    if singular is not None and plural is not None:
        fail(f"manifest.artifacts.{singular_key} and {plural_key} are ambiguous")
    if singular is not None:
        relative_path, artifact_path = require_bundle_path(
            root,
            singular,
            f"manifest.artifacts.{singular_key}",
            bundle_reader,
        )
        require_equal(
            relative_path,
            f"eigen/metadata/{filename}",
            f"manifest.artifacts.{singular_key}",
        )
        return [(relative_path, artifact_path, "")]
    if plural is None:
        return []
    if (
        not isinstance(plural, list)
        or not plural
        or any(not isinstance(item, str) for item in plural)
        or len(set(plural)) != len(plural)
    ):
        fail(f"manifest.artifacts.{plural_key} must be a non-empty unique list")
    result: list[tuple[str, Path, str]] = []
    sample_keys: set[str] = set()
    for index, item in enumerate(plural):
        relative_path, artifact_path = require_bundle_path(
            root,
            item,
            f"manifest.artifacts.{plural_key}[{index}]",
            bundle_reader,
        )
        sample_key = _state_sample_key(relative_path, filename)
        if sample_key in sample_keys:
            fail(
                f"manifest.artifacts.{plural_key} contains duplicate sample key "
                f"{sample_key!r}"
            )
        sample_keys.add(sample_key)
        result.append((relative_path, artifact_path, sample_key))
    return result


def _state_path_pairs(
    root: Path,
    manifest: dict,
    *,
    schema: str,
    bundle_reader: ArtifactBundleReader | None = None,
) -> list[tuple[str, Path, Path, str]]:
    artifacts = manifest.get("artifacts")
    if schema == "v8":
        equilibrium_stem, equilibrium_filename = (
            "equilibrium_artifact_v8",
            "equilibrium_artifact.v8.json",
        )
        state_stem, state_filename = (
            "linearization_state_v7",
            "linearization_state.v7.json",
        )
    else:
        equilibrium_stem, equilibrium_filename = (
            "equilibrium_artifact_v7",
            "equilibrium_artifact.v7.json",
        )
        state_stem, state_filename = (
            "linearization_state_v6",
            "linearization_state.v6.json",
        )
    equilibria = _declared_state_paths(
        root, artifacts, equilibrium_stem, equilibrium_filename, bundle_reader
    )
    states = _declared_state_paths(
        root, artifacts, state_stem, state_filename, bundle_reader
    )
    if bool(equilibria) != bool(states):
        fail(
            f"manifest.artifacts {schema} equilibrium/state paths must be "
            "declared together"
        )
    if not equilibria:
        return []
    equilibrium_by_key = {sample_key: (relative, path) for relative, path, sample_key in equilibria}
    state_by_key = {sample_key: (relative, path) for relative, path, sample_key in states}
    if set(equilibrium_by_key) != set(state_by_key):
        fail(
            f"manifest.artifacts {schema} equilibrium/state sample filename keys "
            "do not match"
        )
    return [
        (equilibrium_by_key[key][0], equilibrium_by_key[key][1], state_by_key[key][1], key)
        for key in sorted(equilibrium_by_key)
    ]


def validate_linearization_handoff_diagnostics(
    payload: object, *, expected_equilibrium_schema: str, expected_state_schema: str, name: str
) -> bool:
    if not isinstance(payload, dict) or "linearization_handoff" not in payload:
        return False
    handoff = payload.get("linearization_handoff")
    if not isinstance(handoff, dict):
        fail(f"{name}.linearization_handoff must be an object")
    require_equal(
        handoff.get("equilibrium_artifact_schema"),
        expected_equilibrium_schema,
        f"{name}.linearization_handoff.equilibrium_artifact_schema",
    )
    require_equal(
        handoff.get("linearization_state_schema"),
        expected_state_schema,
        f"{name}.linearization_handoff.linearization_state_schema",
    )
    if "accepted_for_frequency_operator" in handoff:
        require_equal(
            require_boolean(
                handoff.get("accepted_for_frequency_operator"),
                f"{name}.linearization_handoff.accepted_for_frequency_operator",
            ),
            True,
            f"{name}.linearization_handoff.accepted_for_frequency_operator",
        )
    return True


def validate_equilibrium_artifacts(
    root: Path,
    manifest: dict,
    solver_diagnostics: dict | None = None,
    *,
    computed_sample_indices: set[int] | None = None,
    bundle_reader: ArtifactBundleReader | None = None,
) -> dict[str, object]:
    artifacts = manifest.get("artifacts")
    if not isinstance(artifacts, dict):
        return _r4_discovery_result(
            "historical",
            "R4 sidecar arrays are absent from a historical manifest",
            computed_sample_indices=computed_sample_indices,
        )
    r4_discovery = validate_r4_signed_sidecars(
        root,
        artifacts,
        computed_sample_indices=computed_sample_indices,
        bundle_reader=bundle_reader,
    )
    r4_discovery["producer_provenance_discovery"] = validate_producer_provenance_discovery(
        root, artifacts, computed_sample_indices, bundle_reader,
    )
    r4_discovery["consumer_plan_replay"] = validate_consumer_plan_exact_replay(
        root, artifacts, computed_sample_indices, bundle_reader,
    )
    r4_discovery["producer_payload_replay"] = validate_producer_payload_replay(
        root, manifest, bundle_reader
    )
    r4_discovery["nonshared_operator_replay"] = validate_nonshared_operator_replay(
        root, artifacts, computed_sample_indices, bundle_reader,
    )
    def has_declared_path(keys: tuple[str, ...]) -> bool:
        return any(
            key in artifacts
            and artifacts.get(key) is not None
            and artifacts.get(key) != []
            for key in keys
        )

    v8_keys = {
        "equilibrium_artifact_v8_path",
        "equilibrium_artifact_v8_paths",
        "linearization_state_v7_path",
        "linearization_state_v7_paths",
    }
    v7_keys = {
        "equilibrium_artifact_v7_path",
        "equilibrium_artifact_v7_paths",
        "linearization_state_v6_path",
        "linearization_state_v6_paths",
    }
    for key in v8_keys | v7_keys:
        if key not in artifacts:
            continue
        value = artifacts.get(key)
        if key.endswith("_paths"):
            if not isinstance(value, list):
                fail(f"manifest.artifacts.{key} must be a list")
        elif not isinstance(value, str) or not value.strip():
            fail(f"manifest.artifacts.{key} must be a non-empty path")

    has_v8 = has_declared_path(tuple(v8_keys))
    has_v7 = has_declared_path(tuple(v7_keys))
    if has_v8 and has_v7:
        fail("manifest.artifacts cannot mix v8/v7 and legacy v7/v6 state paths")
    if has_v8:
        pairs = _state_path_pairs(
            root, manifest, schema="v8", bundle_reader=bundle_reader
        )
        expected_equilibrium_sha = manifest.get("equilibrium_artifact_sha256")
        expected_state_sha = manifest.get("linearization_state_sha256")
        for index, (relative, equilibrium_path, state_path, sample_key) in enumerate(pairs):
            equilibrium = load_json(equilibrium_path, bundle_reader)
            state = load_json(state_path, bundle_reader)
            expected_eq = expected_equilibrium_sha if len(pairs) == 1 else None
            expected_state = expected_state_sha if len(pairs) == 1 else None
            validate_equilibrium_artifact_v8_payload(equilibrium, expected_eq)
            validate_linearization_state_v7_payload(state, equilibrium, expected_state)
        handoff_found = False
        for name, payload in (
            ("manifest.diagnostics", manifest.get("diagnostics")),
            ("solver_diagnostics", solver_diagnostics),
        ):
            handoff_found = validate_linearization_handoff_diagnostics(
                payload,
                expected_equilibrium_schema="equilibrium_artifact.v8",
                expected_state_schema="LinearizationState.v7",
                name=name,
            ) or handoff_found
        if not handoff_found:
            fail("v8/v7 artifacts require linearization_handoff diagnostics")
        return r4_discovery
    if has_v7:
        validate_equilibrium_artifact_v7(root, manifest, bundle_reader)
        has_v7_state = any(
            key in artifacts
            for key in (
                "linearization_state_v6_path",
                "linearization_state_v6_paths",
            )
        )
        if not has_v7_state:
            return r4_discovery
        pairs = _state_path_pairs(
            root, manifest, schema="v7", bundle_reader=bundle_reader
        )
        expected_equilibrium_sha = manifest.get("equilibrium_artifact_sha256")
        expected_state_sha = manifest.get("linearization_state_sha256")
        for relative, equilibrium_path, state_path, sample_key in pairs:
            equilibrium = load_json(equilibrium_path, bundle_reader)
            state = load_json(state_path, bundle_reader)
            expected_eq = expected_equilibrium_sha if len(pairs) == 1 else None
            expected_state = expected_state_sha if len(pairs) == 1 else None
            validate_equilibrium_artifact_v7_payload(equilibrium, expected_eq)
            validate_linearization_state_v6_payload(state, equilibrium, expected_state)
        handoff_found = False
        for name, payload in (
            ("manifest.diagnostics", manifest.get("diagnostics")),
            ("solver_diagnostics", solver_diagnostics),
        ):
            handoff_found = validate_linearization_handoff_diagnostics(
                payload,
                expected_equilibrium_schema="equilibrium_artifact.v7",
                expected_state_schema="LinearizationState.v6",
                name=name,
            ) or handoff_found
    return r4_discovery


def validate_equilibrium_artifact_v7(
    root: Path,
    manifest: dict,
    bundle_reader: ArtifactBundleReader | None = None,
) -> None:
    paths = _declared_state_paths(
        root,
        manifest.get("artifacts"),
        "equilibrium_artifact_v7",
        "equilibrium_artifact.v7.json",
        bundle_reader,
    )
    if not paths:
        return
    expected_content_sha256 = manifest.get("equilibrium_artifact_sha256")
    for _, artifact_path, _ in paths:
        validate_equilibrium_artifact_v7_payload(
            load_json(artifact_path, bundle_reader),
            expected_content_sha256 if len(paths) == 1 else None,
        )


def validate_periodic_mesh_certificate(
    certificate: object,
    *,
    name: str,
) -> str:
    if not isinstance(certificate, dict):
        fail(f"{name} must be an object")
    require_equal(
        certificate.get("schema_version"),
        "periodic_mesh_certificate.v5",
        f"{name}.schema_version",
    )
    require_equal(
        certificate.get("certificate_status"),
        "accepted",
        f"{name}.certificate_status",
    )
    magnetic_pair_count = require_non_negative_int(
        certificate.get("magnetic_pair_count"),
        f"{name}.magnetic_pair_count",
    )
    if magnetic_pair_count <= 0:
        fail(f"{name}.magnetic_pair_count must be positive")
    return require_sha256_token(
        certificate.get("magnetic_pair_map_sha256"),
        f"{name}.magnetic_pair_map_sha256",
    )


def report_r4_discovery(result: dict[str, object]) -> None:
    """Report the separate, currently unverified R4 replay gate."""
    status = require_non_empty_string(result.get("status"), "R4 discovery.status")
    reason = require_non_empty_string(result.get("reason"), "R4 discovery.reason")
    print(f"R4 replay NOT VERIFIED [{status}]: {reason}", file=sys.stderr)


def require_finite_number(value: object, name: str) -> float:
    if not isinstance(value, (int, float)) or not math.isfinite(float(value)):
        fail(f"{name} must be a finite number")
    return float(value)


def require_boolean(value: object, name: str) -> bool:
    if not isinstance(value, bool):
        fail(f"{name} must be boolean")
    return value


def require_tracking_score_source(
    value: object,
    name: str,
    allowed: set[str],
) -> str:
    source = require_non_empty_string(value, name)
    if source not in allowed:
        fail(f"{name} is invalid")
    return source


def require_close(
    actual: float,
    expected: float,
    name: str,
    *,
    relative_tolerance: float = 1.0e-9,
    absolute_tolerance: float = 1.0e-6,
) -> None:
    if not math.isclose(
        actual,
        expected,
        rel_tol=relative_tolerance,
        abs_tol=absolute_tolerance,
    ):
        fail(f"{name}: got {actual!r}, expected {expected!r}")


def median(values: list[float]) -> float:
    if not values:
        fail("median requires at least one value")
    sorted_values = sorted(values)
    midpoint = len(sorted_values) // 2
    if len(sorted_values) % 2 == 0:
        return (sorted_values[midpoint - 1] + sorted_values[midpoint]) / 2.0
    return sorted_values[midpoint]


def require_non_negative_int(value: object, name: str) -> int:
    if type(value) is not int or value < 0:
        fail(f"{name} must be a non-negative integer")
    return value


def require_object_list(value: object, name: str) -> list[dict]:
    if not isinstance(value, list) or any(not isinstance(item, dict) for item in value):
        fail(f"{name} must be an object list")
    return value


def require_string_list(value: object, name: str) -> list[str]:
    if not isinstance(value, list) or any(not isinstance(item, str) for item in value):
        fail(f"{name} must be a string list")
    return value


def require_ordered_string_list(value: object, expected: list[str], name: str) -> None:
    items = require_string_list(value, name)
    if items != expected:
        fail(f"{name}: got {items!r}, expected {expected!r}")


def mode_field_id(sample_index: int, raw_mode_index: int) -> str:
    return f"analysis:eigen:sample-{sample_index:04d}:mode-{raw_mode_index:04d}"


def mode_field_resource_key(field_id: str) -> str:
    return (
        f"/v2/sessions/current/data/fields/{field_id}/samples/vector"
        "?view=phase_rotated_real&phase_rad=0"
    )


def mode_meta_resource_key(sample_index: int, raw_mode_index: int) -> str:
    return (
        "/v2/sessions/current/analysis/frequency-domain/eigen/"
        f"mode-field/{sample_index}/{raw_mode_index}/meta"
    )


def nested_mode_path(sample_index: int, raw_mode_index: int) -> str:
    return f"eigen/modes/sample_{sample_index:04d}/mode_{raw_mode_index:04d}.json"


def mode_payload_path(sample_index: int, raw_mode_index: int) -> str:
    return f"eigen/mode_fields/sample_{sample_index:04d}/mode_{raw_mode_index:04d}/vector.bin"


def mode_zarr_store_path() -> str:
    return "eigen/mode_fields.zarr"


def mode_zarr_array_path(sample_index: int, raw_mode_index: int) -> str:
    return (
        f"{mode_zarr_store_path()}/sample_{sample_index:04d}/"
        f"mode_{raw_mode_index:04d}/vector_xyz_complex"
    )


def mode_zarr_chunk_path(sample_index: int, raw_mode_index: int) -> str:
    return f"{mode_zarr_array_path(sample_index, raw_mode_index)}/0.0.0"


def require_mode_field_handoff(
    payload: dict,
    name: str,
    sample_index: int,
    raw_mode_index: int,
) -> None:
    expected_field_id = mode_field_id(sample_index, raw_mode_index)
    expected_resource_key = mode_field_resource_key(expected_field_id)
    require_equal(payload.get("mode_field_id"), expected_field_id, f"{name}.mode_field_id")
    if payload.get("mode_field_resource_key") is not None:
        require_equal(
            payload.get("mode_field_resource_key"),
            expected_resource_key,
            f"{name}.mode_field_resource_key",
        )


def expected_mode_id(sample_index: int, raw_mode_index: int) -> str:
    return f"sample-{sample_index:04d}/mode-{raw_mode_index:04d}"


def validate_artifact_mode_identity(
    payload: dict,
    name: str,
    sample_index: int,
    raw_mode_index: int,
    sample_ids_by_index: dict[int, str],
    *,
    required: bool = False,
) -> None:
    publishes_identity = "sample_id" in payload or "mode_id" in payload
    if not required and not publishes_identity:
        return
    expected_sample_id = sample_ids_by_index.get(sample_index)
    if expected_sample_id is None:
        fail(
            f"{name}.sample_id cannot be verified because spectrum sample "
            f"{sample_index} has no stable sample_id"
        )
    require_equal(payload.get("sample_id"), expected_sample_id, f"{name}.sample_id")
    require_equal(
        payload.get("mode_id"),
        expected_mode_id(sample_index, raw_mode_index),
        f"{name}.mode_id",
    )


def validate_json_mode_field_availability(
    payload: dict,
    name: str,
    sample_index: int,
    raw_mode_index: int,
) -> bool:
    if "mode_field_available" in payload:
        available = require_boolean(
            payload.get("mode_field_available"),
            f"{name}.mode_field_available",
        )
    else:
        # Current durable artifacts omit transport routes. An explicit false
        # remains authoritative; legacy availability follows the stable ID.
        available = payload.get("mode_field_id") is not None
    expected_field_id = mode_field_id(sample_index, raw_mode_index)
    resource_key = payload.get("mode_field_resource_key")
    if available:
        require_mode_field_handoff(payload, name, sample_index, raw_mode_index)
    else:
        field_id = payload.get("mode_field_id")
        if field_id is not None:
            require_equal(field_id, expected_field_id, f"{name}.mode_field_id")
        if resource_key is not None:
            fail(
                f"{name}.mode_field_resource_key must be null when "
                "mode_field_available is false"
            )
    return available


def require_csv_boolean(value: object, name: str) -> bool:
    if value == "true":
        return True
    if value == "false":
        return False
    fail(f"{name} must be the CSV boolean 'true' or 'false'")


def validate_csv_mode_field_availability(
    row: dict[str, str],
    name: str,
    sample_index: int,
    raw_mode_index: int,
    expected_available: bool,
    *,
    has_explicit_availability: bool,
) -> None:
    available = (
        require_csv_boolean(row.get("mode_field_available"), f"{name}.mode_field_available")
        if has_explicit_availability
        else expected_available
    )
    require_equal(available, expected_available, f"{name}.mode_field_available")
    expected_field_id = mode_field_id(sample_index, raw_mode_index)
    field_id = row.get("mode_field_id", "").strip()
    resource_key = row.get("mode_field_resource_key", "").strip()
    if available:
        require_mode_field_handoff(row, name, sample_index, raw_mode_index)
    else:
        if field_id:
            require_equal(field_id, expected_field_id, f"{name}.mode_field_id")
        if resource_key:
            fail(
                f"{name}.mode_field_resource_key must be empty when "
                "mode_field_available is false"
            )


def require_tracking_summary(payload: dict, name: str) -> None:
    source = require_tracking_score_source(
        payload.get("tracking_score_source"),
        f"{name}.tracking_score_source",
        ALLOWED_TRACKING_SCORE_SUMMARY_SOURCES,
    )
    modal_overlap_available = require_boolean(
        payload.get("modal_overlap_available"),
        f"{name}.modal_overlap_available",
    )
    if source in TRACKING_SOURCES_REQUIRING_MODAL_OVERLAP and not modal_overlap_available:
        fail(f"{name}.modal_overlap_available must be true for {source}")
    unavailable_reason = payload.get("modal_overlap_unavailable_reason")
    if modal_overlap_available and unavailable_reason not in (None, ""):
        fail(f"{name}.modal_overlap_unavailable_reason must be empty when modal overlap is available")


def require_tracking_point(payload: dict, name: str) -> str:
    source = require_tracking_score_source(
        payload.get("tracking_score_source"),
        f"{name}.tracking_score_source",
        ALLOWED_TRACKING_SCORE_POINT_SOURCES,
    )
    modal_overlap_available = require_boolean(
        payload.get("modal_overlap_available"),
        f"{name}.modal_overlap_available",
    )
    if source in TRACKING_SOURCES_REQUIRING_MODAL_OVERLAP and not modal_overlap_available:
        fail(f"{name}.modal_overlap_available must be true for {source}")
    unavailable_reason = payload.get("modal_overlap_unavailable_reason")
    if modal_overlap_available and unavailable_reason not in (None, ""):
        fail(f"{name}.modal_overlap_unavailable_reason must be empty when modal overlap is available")
    return source


def require_tracking_method(value: object, name: str, allowed: set[str]) -> str:
    method = require_non_empty_string(value, name)
    if method not in allowed:
        fail(f"{name} is invalid")
    return method


def require_mode_payload(
    root: Path,
    relative_path: str,
    name: str,
    bundle_reader: ArtifactBundleReader | None = None,
) -> int:
    path = root / relative_path
    if bundle_reader is None:
        require_file(path)
        size = path.stat().st_size
    else:
        size = _verified_member_size(
            path, bundle_reader=bundle_reader, name=f"{name} payload"
        )
    if size <= 0:
        fail(f"{name} payload must not be empty")
    if size % 8 != 0:
        fail(f"{name} payload byte size must be divisible by 8")
    f64_count = size // 8
    if f64_count % 6 != 0:
        fail(f"{name} payload must contain complex xyz f64 tuples")
    return f64_count


def require_mode_zarr_payload(
    root: Path,
    array_path: str,
    sample_count: int,
    expected_payload_value_count: int,
    name: str,
    bundle_reader: ArtifactBundleReader | None = None,
) -> int:
    zarray_path = root / array_path / ".zarray"
    zattrs_path = root / array_path / ".zattrs"
    chunk_path = root / array_path / "0.0.0"
    require_file(zarray_path, bundle_reader)
    require_file(zattrs_path, bundle_reader)
    require_file(chunk_path, bundle_reader)
    zarray = load_json(zarray_path, bundle_reader)
    require_equal(zarray.get("zarr_format"), 2, f"{name}.zarray.zarr_format")
    require_equal(zarray.get("shape"), [sample_count, 3, 2], f"{name}.zarray.shape")
    require_equal(zarray.get("chunks"), [max(sample_count, 1), 3, 2], f"{name}.zarray.chunks")
    require_equal(zarray.get("dtype"), "<f8", f"{name}.zarray.dtype")
    require_equal(zarray.get("order"), "C", f"{name}.zarray.order")
    zattrs = load_json(zattrs_path, bundle_reader)
    require_equal(zattrs.get("quantity_id"), "delta_m", f"{name}.zattrs.quantity_id")
    require_equal(zattrs.get("unit"), "1", f"{name}.zattrs.unit")
    require_equal(
        zattrs.get("value_kind"),
        "complex_spatial_vector",
        f"{name}.zattrs.value_kind",
    )
    require_equal(
        zattrs.get("component_basis"),
        "global_xyz",
        f"{name}.zattrs.component_basis",
    )
    require_ordered_string_list(
        zattrs.get("axes"),
        ["spatial_sample", "component", "complex"],
        f"{name}.zattrs.axes",
    )
    require_ordered_string_list(
        zattrs.get("component_order"),
        ["x", "y", "z"],
        f"{name}.zattrs.component_order",
    )
    require_ordered_string_list(
        zattrs.get("complex_order"),
        ["real", "imag"],
        f"{name}.zattrs.complex_order",
    )
    if bundle_reader is None:
        size = chunk_path.stat().st_size
    else:
        size = _verified_member_size(
            chunk_path, bundle_reader=bundle_reader, name=f"{name} chunk"
        )
    expected_size = expected_payload_value_count * 8
    if size != expected_size:
        fail(f"{name} Zarr chunk byte size: got {size}, expected {expected_size}")
    return size // 8


def require_mode_zarr_store(
    root: Path,
    bundle_reader: ArtifactBundleReader | None = None,
) -> None:
    store_root = root / mode_zarr_store_path()
    zgroup_path = store_root / ".zgroup"
    zattrs_path = store_root / ".zattrs"
    require_file(zgroup_path, bundle_reader)
    require_file(zattrs_path, bundle_reader)
    zgroup = load_json(zgroup_path, bundle_reader)
    require_equal(zgroup.get("zarr_format"), 2, "mode_fields.zarr/.zgroup.zarr_format")
    zattrs = load_json(zattrs_path, bundle_reader)
    require_equal(
        zattrs.get("fullmag_kind"),
        "frequency_domain_mode_field_store",
        "mode_fields.zarr/.zattrs.fullmag_kind",
    )
    require_equal(zattrs.get("schema_version"), 1, "mode_fields.zarr/.zattrs.schema_version")
    require_equal(
        zattrs.get("preferred_container"),
        "zarr",
        "mode_fields.zarr/.zattrs.preferred_container",
    )
    require_ordered_string_list(
        zattrs.get("quantity_ids"),
        ["delta_m"],
        "mode_fields.zarr/.zattrs.quantity_ids",
    )
    if not isinstance(zattrs.get("compatibility_binary_exports"), bool):
        fail(
            "mode_fields.zarr/.zattrs.compatibility_binary_exports must be a boolean"
        )


def _bundle_has_member(
    root: Path, relative_path: str, bundle_reader: ArtifactBundleReader | None
) -> bool:
    if bundle_reader is not None:
        return bundle_reader.has_member(relative_path)
    return (root / relative_path).is_file()


def _verify_sha256_prefixed(raw_bytes: bytes, declared: object, name: str) -> None:
    if not isinstance(declared, str) or not declared.startswith("sha256:") or len(declared) != 71:
        fail(f"{name} must be a sha256:<64-hex> digest")
    actual = "sha256:" + hashlib.sha256(raw_bytes).hexdigest()
    if actual != declared:
        fail(f"{name} digest mismatch: got {actual}, expected {declared}")


def require_coefficients_zarr_store(
    root: Path,
    bundle_reader: ArtifactBundleReader | None = None,
) -> None:
    store_root = root / "eigen" / "coefficients.zarr"
    require_file(store_root / ".zgroup", bundle_reader)
    require_file(store_root / ".zattrs", bundle_reader)
    zgroup = load_json(store_root / ".zgroup", bundle_reader)
    require_equal(zgroup.get("zarr_format"), 2, "coefficients.zarr/.zgroup.zarr_format")
    zattrs = load_json(store_root / ".zattrs", bundle_reader)
    require_equal(
        zattrs.get("fullmag_kind"),
        "frequency_domain_modal_coefficients_store",
        "coefficients.zarr/.zattrs.fullmag_kind",
    )
    require_equal(zattrs.get("schema_version"), 1, "coefficients.zarr/.zattrs.schema_version")
    require_equal(
        zattrs.get("preferred_container"),
        "zarr",
        "coefficients.zarr/.zattrs.preferred_container",
    )
    require_ordered_string_list(
        zattrs.get("complex_order"),
        ["real", "imag"],
        "coefficients.zarr/.zattrs.complex_order",
    )
    mass_zarray_path = store_root / "basis" / "mass_weights" / ".zarray"
    mass_chunk_path = store_root / "basis" / "mass_weights" / "0"
    require_file(mass_zarray_path, bundle_reader)
    require_file(mass_chunk_path, bundle_reader)
    mass_zarray = load_json(mass_zarray_path, bundle_reader)
    require_equal(mass_zarray.get("zarr_format"), 2, "coefficients.zarr/basis/mass_weights/.zarray.zarr_format")
    require_equal(mass_zarray.get("dtype"), "<f8", "coefficients.zarr/basis/mass_weights/.zarray.dtype")
    require_equal(mass_zarray.get("order"), "C", "coefficients.zarr/basis/mass_weights/.zarray.order")
    raw_shape = mass_zarray.get("shape")
    if not isinstance(raw_shape, list) or len(raw_shape) != 1:
        fail("coefficients.zarr/basis/mass_weights/.zarray.shape must be a 1-element list")
    mass_count = require_non_negative_int(raw_shape[0], "coefficients.zarr/basis/mass_weights/.zarray.shape[0]")
    expected_bytes = mass_count * 8
    raw = _read_artifact_bytes(
        mass_chunk_path,
        maximum_bytes=max(expected_bytes, 1),
        bundle_reader=bundle_reader,
        name="coefficients.zarr basis/mass_weights chunk",
    )
    if len(raw) != expected_bytes:
        fail(
            f"coefficients.zarr basis/mass_weights byte length: got {len(raw)}, expected {expected_bytes}"
        )


def _validate_coefficients_zarr_dataset(
    root: Path,
    *,
    array_rel: str,
    chunk_rel: str,
    expected_shape: list[int],
    declared_sha256: object,
    name: str,
    bundle_reader: ArtifactBundleReader | None,
) -> None:
    _, zarray_path = require_bundle_path(
        root, f"{array_rel}/.zarray", f"{name}.zarray_path", bundle_reader
    )
    _, chunk_path = require_bundle_path(
        root, chunk_rel, f"{name}.zarr_chunk_path", bundle_reader
    )
    require_file(zarray_path, bundle_reader)
    require_file(chunk_path, bundle_reader)
    zarray = load_json(zarray_path, bundle_reader)
    require_equal(zarray.get("zarr_format"), 2, f"{name}.zarray.zarr_format")
    require_equal(zarray.get("shape"), expected_shape, f"{name}.zarray.shape")
    require_equal(zarray.get("dtype"), "<f8", f"{name}.zarray.dtype")
    require_equal(zarray.get("order"), "C", f"{name}.zarray.order")
    expected_scalars = 1
    for dim in expected_shape:
        expected_scalars *= dim
    expected_bytes = expected_scalars * 8
    raw = _read_artifact_bytes(
        chunk_path,
        maximum_bytes=max(expected_bytes, 1),
        bundle_reader=bundle_reader,
        name=f"{name} Zarr chunk",
    )
    if len(raw) != expected_bytes:
        fail(f"{name} Zarr chunk byte length: got {len(raw)}, expected {expected_bytes}")
    _verify_sha256_prefixed(raw, declared_sha256, f"{name} SHA-256")


def require_mode_coefficients_zarr(
    root: Path,
    metadata: dict,
    metadata_path: str,
    sample_index: int,
    raw_mode_index: int,
    bundle_reader: ArtifactBundleReader | None = None,
    *,
    coefficients_storage_mode: str | None = None,
) -> None:
    coeff = metadata.get("coefficients")
    if coeff is None:
        if coefficients_storage_mode == "zarr":
            fail(
                f"{metadata_path}.coefficients is required when manifest.artifacts.coefficients_storage_format == 'zarr'"
            )
        return
    if coefficients_storage_mode == "none":
        fail(
            f"{metadata_path}.coefficients must be absent or null when manifest.artifacts.coefficients_storage_format == 'none'"
        )
    if not isinstance(coeff, dict):
        fail(f"{metadata_path}.coefficients must be an object")
    require_equal(coeff.get("storage_format"), "zarr", f"{metadata_path}.coefficients.storage_format")
    require_equal(
        coeff.get("zarr_store_path"),
        "eigen/coefficients.zarr",
        f"{metadata_path}.coefficients.zarr_store_path",
    )
    require_equal(coeff.get("zarr_dtype"), "<f8", f"{metadata_path}.coefficients.zarr_dtype")
    require_ordered_string_list(
        coeff.get("complex_order"),
        ["real", "imag"],
        f"{metadata_path}.coefficients.complex_order",
    )
    require_coefficients_zarr_store(root, bundle_reader)

    mass_count = require_non_negative_int(
        coeff.get("mass_weights_count"),
        f"{metadata_path}.coefficients.mass_weights_count",
    )
    expected_mass_arr = "eigen/coefficients.zarr/basis/mass_weights"
    expected_mass_chunk = "eigen/coefficients.zarr/basis/mass_weights/0"
    require_equal(
        coeff.get("mass_weights_zarr_array_path"),
        expected_mass_arr,
        f"{metadata_path}.coefficients.mass_weights_zarr_array_path",
    )
    require_equal(
        coeff.get("mass_weights_zarr_chunk_path"),
        expected_mass_chunk,
        f"{metadata_path}.coefficients.mass_weights_zarr_chunk_path",
    )
    require_equal(
        coeff.get("mass_weights_shape"),
        [mass_count],
        f"{metadata_path}.coefficients.mass_weights_shape",
    )
    _validate_coefficients_zarr_dataset(
        root,
        array_rel=expected_mass_arr,
        chunk_rel=expected_mass_chunk,
        expected_shape=[mass_count],
        declared_sha256=coeff.get("mass_weights_sha256"),
        name=f"{metadata_path}.coefficients.mass_weights",
        bundle_reader=bundle_reader,
    )

    q_dof = require_non_negative_int(
        coeff.get("q_dof_count"),
        f"{metadata_path}.coefficients.q_dof_count",
    )
    expected_q_arr = f"eigen/coefficients.zarr/sample_{sample_index:04d}/mode_{raw_mode_index:04d}/q_complex"
    expected_q_chunk = f"{expected_q_arr}/0.0"
    require_equal(
        coeff.get("q_complex_zarr_array_path"),
        expected_q_arr,
        f"{metadata_path}.coefficients.q_complex_zarr_array_path",
    )
    require_equal(
        coeff.get("q_complex_zarr_chunk_path"),
        expected_q_chunk,
        f"{metadata_path}.coefficients.q_complex_zarr_chunk_path",
    )
    require_equal(
        coeff.get("q_complex_shape"),
        [q_dof, 2],
        f"{metadata_path}.coefficients.q_complex_shape",
    )
    _validate_coefficients_zarr_dataset(
        root,
        array_rel=expected_q_arr,
        chunk_rel=expected_q_chunk,
        expected_shape=[q_dof, 2],
        declared_sha256=coeff.get("q_complex_sha256"),
        name=f"{metadata_path}.coefficients.q_complex",
        bundle_reader=bundle_reader,
    )

    phi_dof = require_non_negative_int(
        coeff.get("phi_dof_count"),
        f"{metadata_path}.coefficients.phi_dof_count",
    )
    if phi_dof > 0 or coeff.get("phi_reduced_complex_zarr_chunk_path") is not None:
        expected_phi_arr = f"eigen/coefficients.zarr/sample_{sample_index:04d}/mode_{raw_mode_index:04d}/phi_reduced_complex"
        expected_phi_chunk = f"{expected_phi_arr}/0.0"
        require_equal(
            coeff.get("phi_reduced_complex_zarr_array_path"),
            expected_phi_arr,
            f"{metadata_path}.coefficients.phi_reduced_complex_zarr_array_path",
        )
        require_equal(
            coeff.get("phi_reduced_complex_zarr_chunk_path"),
            expected_phi_chunk,
            f"{metadata_path}.coefficients.phi_reduced_complex_zarr_chunk_path",
        )
        require_equal(
            coeff.get("phi_reduced_complex_shape"),
            [phi_dof, 2],
            f"{metadata_path}.coefficients.phi_reduced_complex_shape",
        )
        _validate_coefficients_zarr_dataset(
            root,
            array_rel=expected_phi_arr,
            chunk_rel=expected_phi_chunk,
            expected_shape=[phi_dof, 2],
            declared_sha256=coeff.get("phi_reduced_complex_sha256"),
            name=f"{metadata_path}.coefficients.phi_reduced_complex",
            bundle_reader=bundle_reader,
        )


def require_physical_potential_manifest(
    root: Path,
    metadata: dict,
    metadata_path: str,
    sample_index: int,
    raw_mode_index: int,
    bundle_reader: ArtifactBundleReader | None = None,
) -> None:
    manifest_rel = metadata.get("physical_potential_manifest_path")
    if manifest_rel is None:
        for candidate in (
            f"eigen/mode_fields/sample_{sample_index:04d}/mode_{raw_mode_index:04d}/physical_potential.v2.json",
            f"eigen/mode_fields/sample_{sample_index:04d}/mode_{raw_mode_index:04d}/physical_potential.v1.json",
        ):
            if _bundle_has_member(root, candidate, bundle_reader):
                manifest_rel = candidate
                break
        if manifest_rel is None:
            return
    _, manifest_path = require_bundle_path(
        root, manifest_rel, f"{metadata_path}.physical_potential_manifest_path", bundle_reader
    )
    require_file(manifest_path, bundle_reader)
    manifest = load_json(manifest_path, bundle_reader)
    schema = manifest.get("schema_version")
    require_equal(manifest.get("sample_index"), sample_index, f"{manifest_rel}.sample_index")
    require_equal(manifest.get("mode_index"), raw_mode_index, f"{manifest_rel}.mode_index")
    potential = manifest.get("potential")
    if not isinstance(potential, dict):
        fail(f"{manifest_rel}.potential must be an object")
    pot_rel = potential.get("path")
    _, pot_path = require_bundle_path(
        root, pot_rel, f"{manifest_rel}.potential.path", bundle_reader
    )
    require_file(pot_path, bundle_reader)
    pot_count = require_non_negative_int(
        potential.get("count"), f"{manifest_rel}.potential.count"
    )
    expected_pot_bytes = pot_count * 16

    if schema == "fem_modal_physical_potential.v2":
        pot_byte_length = require_non_negative_int(
            potential.get("byte_length"), f"{manifest_rel}.potential.byte_length"
        )
        if pot_byte_length != expected_pot_bytes:
            fail(
                f"{manifest_rel}.potential byte_length {pot_byte_length} != count * 16 ({expected_pot_bytes})"
            )
    elif schema == "fem_modal_physical_potential.v1":
        if potential.get("byte_length") is not None:
            declared_len = require_non_negative_int(
                potential.get("byte_length"), f"{manifest_rel}.potential.byte_length"
            )
            if declared_len != expected_pot_bytes:
                fail(
                    f"{manifest_rel}.potential byte_length {declared_len} != count * 16 ({expected_pot_bytes})"
                )
        pot_byte_length = expected_pot_bytes
    else:
        fail(
            f"{manifest_rel}.schema_version must be 'fem_modal_physical_potential.v1' or 'fem_modal_physical_potential.v2', got {schema!r}"
        )

    pot_raw = _read_artifact_bytes(
        pot_path,
        maximum_bytes=max(pot_byte_length, 1),
        bundle_reader=bundle_reader,
        name=f"{manifest_rel}.potential",
    )
    if len(pot_raw) != pot_byte_length:
        fail(
            f"{manifest_rel}.potential byte_length mismatch: got {len(pot_raw)}, expected {pot_byte_length}"
        )
    _verify_sha256_prefixed(pot_raw, potential.get("sha256"), f"{manifest_rel}.potential.sha256")

    if schema == "fem_modal_physical_potential.v2":
        require_equal(
            manifest.get("representation"),
            "full_physical_phasor",
            f"{manifest_rel}.representation",
        )
        storage_format = potential.get("storage_format")
        if storage_format not in {"zarr_chunk", "raw_binary"}:
            fail(f"{manifest_rel}.potential.storage_format invalid: {storage_format!r}")
        rep_id = potential.get("representation_identity")
        if rep_id == "open_k0_identity_map_h1_p2":
            _validate_scientific_h1_p2_potential_v2(
                manifest,
                potential,
                metadata,
                metadata_path,
                manifest_rel,
                pot_rel,
            )
        else:
            if rep_id not in {"open_k0_identity_map", "expanded_full_potential"}:
                fail(f"{manifest_rel}.potential.representation_identity invalid: {rep_id!r}")
            require_equal(potential.get("dtype"), "float64", f"{manifest_rel}.potential.dtype")
            require_equal(potential.get("byte_order"), "little", f"{manifest_rel}.potential.byte_order")
            require_equal(
                potential.get("layout"), "node_major_real_imag", f"{manifest_rel}.potential.layout"
            )
            require_equal(
                potential.get("association"),
                "source_mesh_nodes",
                f"{manifest_rel}.potential.association",
            )
            require_equal(potential.get("unit"), "A", f"{manifest_rel}.potential.unit")

            demag = manifest.get("demag_field")
            if not isinstance(demag, dict):
                fail(f"{manifest_rel}.demag_field must be an object")
            require_equal(
                demag.get("storage"), "on_demand_p1_gradient", f"{manifest_rel}.demag_field.storage"
            )
            require_equal(
                demag.get("reconstruction"),
                "-grad(phi_full)",
                f"{manifest_rel}.demag_field.reconstruction",
            )
            require_equal(demag.get("recovery"), "none", f"{manifest_rel}.demag_field.recovery")
            if demag.get("path") is not None:
                fail(
                    f"{manifest_rel}.demag_field.path must be absent or null for on-demand v2 physical potential"
                )
            require_non_negative_int(demag.get("count"), f"{manifest_rel}.demag_field.count")
            require_equal(demag.get("unit"), "A/m", f"{manifest_rel}.demag_field.unit")
    elif schema == "fem_modal_physical_potential.v1":
        demag = manifest.get("demag_field")
        if isinstance(demag, dict) and demag.get("path") is not None:
            _, demag_path = require_bundle_path(
                root, demag.get("path"), f"{manifest_rel}.demag_field.path", bundle_reader
            )
            require_file(demag_path, bundle_reader)
            demag_count = require_non_negative_int(
                demag.get("count"), f"{manifest_rel}.demag_field.count"
            )
            expected_demag_bytes = demag_count * 48
            if demag.get("byte_length") is not None:
                declared_demag_len = require_non_negative_int(
                    demag.get("byte_length"), f"{manifest_rel}.demag_field.byte_length"
                )
                if declared_demag_len != expected_demag_bytes:
                    fail(
                        f"{manifest_rel}.demag_field byte_length {declared_demag_len} != count * 48 ({expected_demag_bytes})"
                    )
            demag_raw = _read_artifact_bytes(
                demag_path,
                maximum_bytes=max(expected_demag_bytes, 1),
                bundle_reader=bundle_reader,
                name=f"{manifest_rel}.demag_field",
            )
            if len(demag_raw) != expected_demag_bytes:
                fail(
                    f"{manifest_rel}.demag_field byte_length mismatch: got {len(demag_raw)}, expected {expected_demag_bytes}"
                )
            _verify_sha256_prefixed(
                demag_raw, demag.get("sha256"), f"{manifest_rel}.demag_field.sha256"
            )


def _validate_scientific_h1_p2_potential_v2(
    manifest: dict,
    potential: dict,
    metadata: dict,
    metadata_path: str,
    manifest_rel: str,
    potential_rel: str,
) -> None:
    prefix = f"{manifest_rel}.potential"
    require_equal(
        potential.get("storage_format"), "zarr_chunk", f"{prefix}.storage_format"
    )
    require_equal(potential.get("dtype"), "float64", f"{prefix}.dtype")
    require_equal(potential.get("byte_order"), "little", f"{prefix}.byte_order")
    require_equal(potential.get("layout"), "dof_major_real_imag", f"{prefix}.layout")
    require_equal(
        potential.get("association"),
        "native_mfem_h1_p2_true_dofs",
        f"{prefix}.association",
    )
    require_equal(potential.get("basis"), "native_mfem_h1_p2", f"{prefix}.basis")
    require_equal(
        potential.get("dof_layout"),
        "native_mfem_h1_p2_true_dof_order",
        f"{prefix}.dof_layout",
    )
    require_equal(potential.get("unit"), "A", f"{prefix}.unit")

    require_equal(
        manifest.get("phasor_convention"),
        "exp(+i*omega*t)",
        f"{manifest_rel}.phasor_convention",
    )
    require_equal(
        manifest.get("reconstruction"),
        "phi(x) = sum_i phi_i * N_i^MFEM_H1_P2(x)",
        f"{manifest_rel}.reconstruction",
    )
    require_equal(
        manifest.get("normalization"),
        "same_complex_scale_as_published_magnetization_mode",
        f"{manifest_rel}.normalization",
    )

    source_identity = metadata.get("source_mesh_identity")
    if not isinstance(source_identity, dict):
        fail(f"{metadata_path}.source_mesh_identity must be an object for Scientific H1(P2)")
    topology_sha = require_sha256_token(
        manifest.get("source_mesh_topology_sha256"),
        f"{manifest_rel}.source_mesh_topology_sha256",
    )
    require_equal(
        topology_sha,
        require_sha256_token(
            source_identity.get("topology_fingerprint"),
            f"{metadata_path}.source_mesh_identity.topology_fingerprint",
        ),
        f"{manifest_rel}.source_mesh_topology_sha256 vs {metadata_path}.source_mesh_identity.topology_fingerprint",
    )
    provenance = manifest.get("provenance")
    if not isinstance(provenance, dict):
        fail(f"{manifest_rel}.provenance must be an object")
    require_equal(
        provenance.get("source_mesh_topology_sha256"),
        topology_sha,
        f"{manifest_rel}.provenance.source_mesh_topology_sha256",
    )
    for field in ("operator_input_signature_sha256", "phase_constraint_sha256"):
        identity = require_sha256_token(manifest.get(field), f"{manifest_rel}.{field}")
        require_equal(provenance.get(field), identity, f"{manifest_rel}.provenance.{field}")

    node_count = require_non_negative_int(manifest.get("node_count"), f"{manifest_rel}.node_count")
    if node_count <= 0:
        fail(f"{manifest_rel}.node_count must be positive")
    require_equal(
        node_count,
        require_non_negative_int(
            source_identity.get("node_count"),
            f"{metadata_path}.source_mesh_identity.node_count",
        ),
        f"{manifest_rel}.node_count vs {metadata_path}.source_mesh_identity.node_count",
    )
    scalar_class_count = require_non_negative_int(
        manifest.get("scalar_class_count"), f"{manifest_rel}.scalar_class_count"
    )
    require_equal(scalar_class_count, node_count, f"{manifest_rel}.scalar_class_count vs node_count")
    element_count = require_non_negative_int(
        manifest.get("element_count"), f"{manifest_rel}.element_count"
    )
    if element_count <= 0:
        fail(f"{manifest_rel}.element_count must be positive")

    vertex_count = require_non_negative_int(
        potential.get("vertex_trace_count"), f"{prefix}.vertex_trace_count"
    )
    require_equal(vertex_count, node_count, f"{prefix}.vertex_trace_count vs {manifest_rel}.node_count")
    require_equal(
        potential.get("vertex_trace_layout"),
        "source_mesh_node_order",
        f"{prefix}.vertex_trace_layout",
    )
    potential_count = require_non_negative_int(potential.get("count"), f"{prefix}.count")
    if potential_count <= vertex_count:
        fail(f"{prefix}.count must include H1(P2) edge DOFs beyond the vertex trace")

    coefficients = metadata.get("coefficients")
    if not isinstance(coefficients, dict):
        fail(f"{metadata_path}.coefficients must be an object for Scientific H1(P2)")
    phi_count = require_non_negative_int(
        coefficients.get("phi_dof_count"), f"{metadata_path}.coefficients.phi_dof_count"
    )
    require_equal(
        potential_count,
        phi_count,
        f"{prefix}.count vs {metadata_path}.coefficients.phi_dof_count",
    )
    require_equal(
        potential_rel,
        coefficients.get("phi_reduced_complex_zarr_chunk_path"),
        f"{prefix}.path vs {metadata_path}.coefficients.phi_reduced_complex_zarr_chunk_path",
    )
    require_equal(
        potential.get("sha256"),
        coefficients.get("phi_reduced_complex_sha256"),
        f"{prefix}.sha256 vs {metadata_path}.coefficients.phi_reduced_complex_sha256",
    )
    require_equal(
        coefficients.get("phi_reduced_complex_shape"),
        [potential_count, 2],
        f"{metadata_path}.coefficients.phi_reduced_complex_shape vs {prefix}.count",
    )

    demag = manifest.get("demag_field")
    if not isinstance(demag, dict):
        fail(f"{manifest_rel}.demag_field must be an object")
    require_equal(
        demag.get("storage"),
        "on_demand_mfem_h1_p2_volume_average_gradient",
        f"{manifest_rel}.demag_field.storage",
    )
    require_equal(
        demag.get("reconstruction"),
        "-MFEM_volume_average(grad(phi_h1_p2))",
        f"{manifest_rel}.demag_field.reconstruction",
    )
    require_equal(
        demag.get("recovery"), "MFEM_IntRules_order_8", f"{manifest_rel}.demag_field.recovery"
    )
    require_equal(
        demag.get("association"), "source_mesh_elements", f"{manifest_rel}.demag_field.association"
    )
    require_equal(
        require_non_negative_int(demag.get("count"), f"{manifest_rel}.demag_field.count"),
        element_count,
        f"{manifest_rel}.demag_field.count vs element_count",
    )
    require_equal(demag.get("unit"), "A/m", f"{manifest_rel}.demag_field.unit")
    if demag.get("path") is not None:
        fail(f"{manifest_rel}.demag_field.path must be absent for on-demand H1(P2) reconstruction")


def require_mode_metadata_summaries(metadata: dict, metadata_path: str) -> None:
    for forbidden in ["real", "imag", "amplitude", "phase"]:
        if forbidden in metadata:
            fail(f"{metadata_path}.{forbidden} must not inline vector arrays")
    sample_count = require_non_negative_int(
        metadata.get("mode_field_sample_count"),
        f"{metadata_path}.mode_field_sample_count",
    )
    amplitude_summary = metadata.get("amplitude_summary")
    if not isinstance(amplitude_summary, dict):
        fail(f"{metadata_path}.amplitude_summary must be an object")
    require_equal(
        amplitude_summary.get("sample_count"),
        sample_count,
        f"{metadata_path}.amplitude_summary.sample_count",
    )
    component_summary = metadata.get("component_summary")
    if not isinstance(component_summary, dict):
        fail(f"{metadata_path}.component_summary must be an object")
    require_equal(
        component_summary.get("component_count"),
        3,
        f"{metadata_path}.component_summary.component_count",
    )
    require_equal(
        component_summary.get("real_sample_count"),
        sample_count,
        f"{metadata_path}.component_summary.real_sample_count",
    )
    require_equal(
        component_summary.get("imag_sample_count"),
        sample_count,
        f"{metadata_path}.component_summary.imag_sample_count",
    )


def require_mode_source_mesh_identity(
    metadata: dict,
    metadata_path: str,
    sample_count: int,
) -> None:
    identity = metadata.get("source_mesh_identity")
    if not isinstance(identity, dict):
        fail(f"{metadata_path}.source_mesh_identity must be an object")
    require_non_empty_string(
        identity.get("mesh_id"),
        f"{metadata_path}.source_mesh_identity.mesh_id",
    )
    topology_fingerprint = require_sha256_token(
        identity.get("topology_fingerprint"),
        f"{metadata_path}.source_mesh_identity.topology_fingerprint",
    )
    source_mesh_topology_sha256 = metadata.get("source_mesh_topology_sha256")
    if source_mesh_topology_sha256 is not None:
        require_equal(
            require_sha256_token(
                source_mesh_topology_sha256,
                f"{metadata_path}.source_mesh_topology_sha256",
            ),
            topology_fingerprint,
            f"{metadata_path}.source_mesh_topology_sha256 vs source_mesh_identity.topology_fingerprint",
        )
    require_equal(
        identity.get("indexing"),
        "full_domain_node_order",
        f"{metadata_path}.source_mesh_identity.indexing",
    )
    require_equal(
        identity.get("node_count"),
        sample_count,
        f"{metadata_path}.source_mesh_identity.node_count",
    )
    if identity.get("mesh_generation_id") is not None:
        require_non_empty_string(
            identity.get("mesh_generation_id"),
            f"{metadata_path}.source_mesh_identity.mesh_generation_id",
        )
    if identity.get("mesh_revision") is not None:
        require_non_negative_int(
            identity.get("mesh_revision"),
            f"{metadata_path}.source_mesh_identity.mesh_revision",
        )


def require_mode_field_metadata(
    metadata: dict,
    metadata_path: str,
    sample_index: int,
    raw_mode_index: int,
    require_zarr_mode_fields: bool,
) -> None:
    sample_count = require_non_negative_int(
        metadata.get("mode_field_sample_count"),
        f"{metadata_path}.mode_field_sample_count",
    )
    require_equal(
        metadata.get("value_kind"),
        "complex_spatial_vector",
        f"{metadata_path}.value_kind",
    )
    require_equal(
        metadata.get("component_basis"),
        "global_xyz",
        f"{metadata_path}.component_basis",
    )
    require_equal(metadata.get("component_count"), 3, f"{metadata_path}.component_count")
    require_ordered_string_list(
        metadata.get("components"),
        ["x", "y", "z"],
        f"{metadata_path}.components",
    )
    if require_zarr_mode_fields:
        expected_zarr_array_path = mode_zarr_array_path(sample_index, raw_mode_index)
        require_equal(metadata.get("storage_format"), "zarr", f"{metadata_path}.storage_format")
        require_equal(
            metadata.get("zarr_store_path"),
            mode_zarr_store_path(),
            f"{metadata_path}.zarr_store_path",
        )
        require_equal(
            metadata.get("zarr_array_path"),
            expected_zarr_array_path,
            f"{metadata_path}.zarr_array_path",
        )
        require_equal(
            metadata.get("zarr_chunk_path"),
            mode_zarr_chunk_path(sample_index, raw_mode_index),
            f"{metadata_path}.zarr_chunk_path",
        )
        require_equal(metadata.get("zarr_dtype"), "<f8", f"{metadata_path}.zarr_dtype")
        require_equal(
            metadata.get("zarr_shape"),
            [sample_count, 3, 2],
            f"{metadata_path}.zarr_shape",
        )
        require_equal(
            metadata.get("zarr_chunk_shape"),
            [max(sample_count, 1), 3, 2],
            f"{metadata_path}.zarr_chunk_shape",
        )
        if metadata.get("compatibility_binary_payload_path") is not None:
            require_equal(
                metadata.get("compatibility_binary_payload_path"),
                mode_payload_path(sample_index, raw_mode_index),
                f"{metadata_path}.compatibility_binary_payload_path",
            )
    else:
        require_equal(
            metadata.get("storage_format"),
            "binary_compatibility_exports",
            f"{metadata_path}.storage_format",
        )
        for field_name in [
            "zarr_store_path",
            "zarr_array_path",
            "zarr_chunk_path",
            "zarr_dtype",
            "zarr_shape",
            "zarr_chunk_shape",
        ]:
            if metadata.get(field_name) is not None:
                fail(f"{metadata_path}.{field_name} must be null or absent for binary-only mode fields")
        require_equal(
            metadata.get("compatibility_binary_payload_path"),
            mode_payload_path(sample_index, raw_mode_index),
            f"{metadata_path}.compatibility_binary_payload_path",
        )
    require_equal(
        metadata.get("payload_encoding"),
        "f64_interleaved_real_imag_xyz",
        f"{metadata_path}.payload_encoding",
    )
    require_equal(
        metadata.get("binary_layout"),
        "complex_f64_pairs_little_endian",
        f"{metadata_path}.binary_layout",
    )
    require_equal(
        metadata.get("complex_pair_count"),
        sample_count * 3,
        f"{metadata_path}.complex_pair_count",
    )
    require_equal(
        metadata.get("payload_value_count"),
        sample_count * 6,
        f"{metadata_path}.payload_value_count",
    )
    require_ordered_string_list(
        metadata.get("available_views"),
        ["complex", "real", "imag", "abs", "amplitude", "phase", "phase_rotated_real"],
        f"{metadata_path}.available_views",
    )
    require_equal(
        metadata.get("default_view"),
        "phase_rotated_real",
        f"{metadata_path}.default_view",
    )
    require_finite_number(
        metadata.get("default_phase_rad"),
        f"{metadata_path}.default_phase_rad",
    )


def validate_manifest_physics(manifest: dict) -> None:
    require_equal(
        manifest.get("analysis_family"),
        "magnetic_frequency_domain",
        "manifest.analysis_family",
    )
    require_equal(
        manifest.get("study_product"),
        "modal_eigen",
        "manifest.study_product",
    )
    physics = manifest.get("physics")
    if not isinstance(physics, dict):
        fail("manifest.physics must be an object")
    require_equal(
        physics.get("analysis_family"),
        "magnetic_frequency_domain",
        "manifest.physics.analysis_family",
    )
    phase_convention = physics.get("phase_convention")
    if phase_convention not in {
        "exp_i_omega_t",
        "exp_plus_i_omega_t",
        "exp_minus_i_omega_t",
    }:
        fail(
            "manifest.physics.phase_convention must be exp_i_omega_t, "
            "exp_plus_i_omega_t, or exp_minus_i_omega_t"
        )
    require_equal(
        physics.get("frequency_units"),
        "Hz",
        "manifest.physics.frequency_units",
    )
    require_equal(
        physics.get("field_units"),
        "dimensionless_delta_m",
        "manifest.physics.field_units",
    )
    require_non_empty_string(
        physics.get("normalization"),
        "manifest.physics.normalization",
    )
    validation = manifest.get("validation")
    if isinstance(validation, dict):
        frequency_source = validation.get("dispersion_frequency_source")
        reference_model = validation.get("dispersion_reference_model")
        comparison_source = "numeric_modal_solver_with_analytic_comparison"
        if frequency_source == comparison_source:
            require_non_empty_string(
                reference_model,
                "manifest.validation.dispersion_reference_model",
            )
        elif frequency_source == "numeric_modal_solver" and reference_model is not None:
            fail(
                "manifest.validation.dispersion_reference_model must be null "
                "for numeric_modal_solver without a comparison"
            )


def validate_mode_gamma_matches_constants(mode: dict, constants: dict, name: str) -> None:
    """Bind modal gamma provenance to the execution constants, not merely to its SI conversion."""
    for field in ("gamma0_rad_s_per_A_m", "gamma_rad_s_T", "mu0_T_m_per_A"):
        actual = require_finite_number(mode.get(field), f"{name}.{field}")
        expected = require_finite_number(constants.get(field), f"execution.constants.{field}")
        if actual <= 0 or expected <= 0:
            fail(f"{name}.{field} and execution.constants.{field} must be positive")
        require_close(actual, expected, f"{name}.{field} vs execution constants",
                      relative_tolerance=1e-12, absolute_tolerance=0.0)


def validate_mode_diagnostics_fields(
    payload: dict,
    payload_path: str,
    frequency_hz: float,
) -> None:
    relax_to_eigen_handoff_sha256 = payload.get("relax_to_eigen_handoff_sha256")
    source_mesh_topology_sha256 = payload.get("source_mesh_topology_sha256")
    if relax_to_eigen_handoff_sha256 is not None or source_mesh_topology_sha256 is not None:
        require_sha256_token(
            relax_to_eigen_handoff_sha256,
            f"{payload_path}.relax_to_eigen_handoff_sha256",
        )
        require_sha256_token(
            source_mesh_topology_sha256,
            f"{payload_path}.source_mesh_topology_sha256",
        )
    frequency_imag_hz = require_finite_number(
        payload.get("frequency_imag_hz"),
        f"{payload_path}.frequency_imag_hz",
    )
    phasor_convention = require_non_empty_string(
        payload.get("phasor_convention"),
        f"{payload_path}.phasor_convention",
    )
    if phasor_convention not in ALLOWED_MODAL_PHASOR_CONVENTIONS:
        fail(f"{payload_path}.phasor_convention is invalid")
    eigenvalue_mapping = require_non_empty_string(
        payload.get("eigenvalue_mapping"),
        f"{payload_path}.eigenvalue_mapping",
    )
    if eigenvalue_mapping not in ALLOWED_MODAL_EIGENVALUE_MAPPINGS:
        fail(f"{payload_path}.eigenvalue_mapping is invalid")
    block_residuals = payload.get("block_residuals")
    native_descriptor_certified = (
        isinstance(block_residuals, dict)
        and block_residuals.get("scope") == "native_descriptor"
        and block_residuals.get("full_descriptor_certified") is True
    )
    residual_relative_l2 = require_finite_number(
        payload.get("residual_relative_l2"),
        f"{payload_path}.residual_relative_l2",
    )
    if native_descriptor_certified:
        eps_full = require_finite_number(
            block_residuals.get("eps_full"),
            f"{payload_path}.block_residuals.eps_full",
        )
        eps_q = require_finite_number(
            block_residuals.get("eps_q"),
            f"{payload_path}.block_residuals.eps_q",
        )
        eps_phi = require_finite_number(
            block_residuals.get("eps_phi"),
            f"{payload_path}.block_residuals.eps_phi",
        )
        if eps_full < 0.0 or eps_q < 0.0 or eps_phi < 0.0:
            fail(f"{payload_path}.block_residuals must be non-negative")
        require_close(
            eps_full,
            residual_relative_l2,
            f"{payload_path}.block_residuals.eps_full",
            relative_tolerance=1.0e-12,
            absolute_tolerance=1.0e-15,
        )
        raw_abs = payload.get("residual_absolute_l2")
        residual_absolute_l2 = (
            None
            if raw_abs is None
            else require_finite_number(raw_abs, f"{payload_path}.residual_absolute_l2")
        )
        raw_linf = payload.get("residual_linf")
        residual_linf = (
            None
            if raw_linf is None
            else require_finite_number(raw_linf, f"{payload_path}.residual_linf")
        )
    else:
        residual_absolute_l2 = require_finite_number(
            payload.get("residual_absolute_l2"),
            f"{payload_path}.residual_absolute_l2",
        )
        residual_linf = require_finite_number(
            payload.get("residual_linf"),
            f"{payload_path}.residual_linf",
        )
    mass_norm = require_finite_number(
        payload.get("mass_norm"),
        f"{payload_path}.mass_norm",
    )
    omega_rad_s = require_finite_number(
        payload.get("omega_rad_s"),
        f"{payload_path}.omega_rad_s",
    )
    if eigenvalue_mapping == "lambda_eq_i_omega":
        require_lambda_eq_i_omega_mapping(
            payload,
            payload_path,
            omega_rad_s,
            frequency_hz,
        )
    gamma_rad_s_t = require_finite_number(
        payload.get("gamma_rad_s_T"),
        f"{payload_path}.gamma_rad_s_T",
    )
    gamma0_rad_s_per_a_m = require_finite_number(
        payload.get("gamma0_rad_s_per_A_m"),
        f"{payload_path}.gamma0_rad_s_per_A_m",
    )
    mu0_t_m_per_a = require_finite_number(
        payload.get("mu0_T_m_per_A"),
        f"{payload_path}.mu0_T_m_per_A",
    )
    tangent_leakage_mean_abs = require_finite_number(
        payload.get("tangent_leakage_mean_abs"),
        f"{payload_path}.tangent_leakage_mean_abs",
    )
    tangent_leakage_max_abs = require_finite_number(
        payload.get("tangent_leakage_max_abs"),
        f"{payload_path}.tangent_leakage_max_abs",
    )
    if residual_absolute_l2 is not None and residual_absolute_l2 < 0.0:
        fail(f"{payload_path}.residual_absolute_l2 must be non-negative")
    if residual_relative_l2 < 0.0:
        fail(f"{payload_path}.residual_relative_l2 must be non-negative")
    if residual_linf is not None and residual_linf < 0.0:
        fail(f"{payload_path}.residual_linf must be non-negative")
    if mass_norm <= 0.0:
        fail(f"{payload_path}.mass_norm must be positive")
    if gamma_rad_s_t <= 0.0:
        fail(f"{payload_path}.gamma_rad_s_T must be positive")
    if gamma0_rad_s_per_a_m <= 0.0:
        fail(f"{payload_path}.gamma0_rad_s_per_A_m must be positive")
    if mu0_t_m_per_a <= 0.0:
        fail(f"{payload_path}.mu0_T_m_per_A must be positive")
    require_close(
        gamma0_rad_s_per_a_m,
        mu0_t_m_per_a * gamma_rad_s_t,
        f"{payload_path}.gamma0_rad_s_per_A_m",
        relative_tolerance=1.0e-12,
        absolute_tolerance=1.0e-9,
    )
    if tangent_leakage_mean_abs < 0.0:
        fail(f"{payload_path}.tangent_leakage_mean_abs must be non-negative")
    if tangent_leakage_max_abs < 0.0:
        fail(f"{payload_path}.tangent_leakage_max_abs must be non-negative")
    if tangent_leakage_mean_abs > tangent_leakage_max_abs:
        fail(
            f"{payload_path}.tangent_leakage_mean_abs must be <= "
            f"{payload_path}.tangent_leakage_max_abs"
        )
    if (
        payload.get("damping_policy") == "include"
        and phasor_convention == "exp_i_omega_t"
    ):
        if frequency_imag_hz < 0.0:
            fail(
                f"{payload_path}.frequency_imag_hz must be non-negative for "
                "exp_i_omega_t damping"
            )
        damping_rate_hz = require_finite_number(
            payload.get("damping_rate_hz"),
            f"{payload_path}.damping_rate_hz",
        )
        linewidth_fwhm_hz = require_finite_number(
            payload.get("linewidth_fwhm_hz"),
            f"{payload_path}.linewidth_fwhm_hz",
        )
        if damping_rate_hz < 0.0:
            fail(f"{payload_path}.damping_rate_hz must be non-negative")
        if linewidth_fwhm_hz < 0.0:
            fail(f"{payload_path}.linewidth_fwhm_hz must be non-negative")
        require_close(
            damping_rate_hz,
            frequency_imag_hz,
            f"{payload_path}.damping_rate_hz",
        )
        require_close(
            linewidth_fwhm_hz,
            2.0 * frequency_imag_hz,
            f"{payload_path}.linewidth_fwhm_hz",
        )
    require_close(
        omega_rad_s,
        TWO_PI * frequency_hz,
        f"{payload_path}.omega_rad_s",
        absolute_tolerance=1.0e-3,
    )


def require_lambda_eq_i_omega_mapping(
    payload: dict,
    payload_path: str,
    omega_rad_s: float,
    frequency_hz: float,
) -> None:
    require_finite_number(
        payload.get("eigenvalue_real"),
        f"{payload_path}.eigenvalue_real",
    )
    eigenvalue_imag = require_finite_number(
        payload.get("eigenvalue_imag"),
        f"{payload_path}.eigenvalue_imag",
    )
    if eigenvalue_imag <= 0.0:
        fail(
            f"{payload_path}.eigenvalue_imag must be positive for "
            "lambda_eq_i_omega accepted modes"
        )
    require_close(
        omega_rad_s,
        eigenvalue_imag,
        f"{payload_path}.omega_rad_s",
        absolute_tolerance=1.0e-3,
    )
    require_close(
        frequency_hz,
        eigenvalue_imag / TWO_PI,
        f"{payload_path}.frequency_hz",
        absolute_tolerance=1.0e-6,
    )


def require_numeric_field_close(
    actual_payload: dict,
    expected_payload: dict,
    field_name: str,
    name: str,
    *,
    absolute_tolerance: float = 1.0e-6,
) -> None:
    actual = require_finite_number(actual_payload.get(field_name), name)
    expected = require_finite_number(
        expected_payload.get(field_name),
        name.replace(" vs ", " expected vs ", 1),
    )
    require_close(
        actual,
        expected,
        name,
        absolute_tolerance=absolute_tolerance,
    )


def require_mode_metadata_matches_summary(
    mode: dict,
    metadata: dict,
    metadata_path: str,
) -> None:
    for field_name in [
        "phasor_convention",
        "eigenvalue_mapping",
        "relax_to_eigen_handoff_sha256",
        "source_mesh_topology_sha256",
    ]:
        require_equal(
            metadata.get(field_name),
            mode.get(field_name),
            f"{metadata_path}.{field_name} vs mode.{field_name}",
        )
    for field_name in [
        "eigenvalue_real",
        "eigenvalue_imag",
        "frequency_imag_hz",
        "omega_rad_s",
        "mass_norm",
        "tangent_leakage_mean_abs",
        "tangent_leakage_max_abs",
        "gamma_rad_s_T",
        "gamma0_rad_s_per_A_m",
        "mu0_T_m_per_A",
    ]:
        require_numeric_field_close(
            metadata,
            mode,
            field_name,
            f"{metadata_path}.{field_name} vs mode.{field_name}",
        )


def require_eigen_summary_mode_matches_spectrum(
    mode: dict,
    spectrum_mode: dict,
    summary_mode_path: str,
) -> None:
    for field_name in [
        "phasor_convention",
        "eigenvalue_mapping",
        "relax_to_eigen_handoff_sha256",
        "source_mesh_topology_sha256",
    ]:
        require_equal(
            mode.get(field_name),
            spectrum_mode.get(field_name),
            f"{summary_mode_path}.{field_name} vs mode.{field_name}",
        )
    for field_name in [
        "eigenvalue_real",
        "eigenvalue_imag",
        "frequency_real_hz",
        "frequency_imag_hz",
        "angular_frequency_rad_per_s",
        "omega_rad_s",
        "mass_norm",
        "tangent_leakage_mean_abs",
        "tangent_leakage_max_abs",
        "gamma_rad_s_T",
        "gamma0_rad_s_per_A_m",
        "mu0_T_m_per_A",
    ]:
        require_numeric_field_close(
            mode,
            spectrum_mode,
            field_name,
            f"{summary_mode_path}.{field_name} vs mode.{field_name}",
        )


def validate_mode_summary(
    root: Path,
    mode: dict,
    sample_index: int,
    manifest_mode_paths: set[str],
    manifest_mode_resources: set[str],
    requested_window_hz: list[float] | None,
    require_zarr_mode_fields: bool,
    bundle_reader: ArtifactBundleReader | None = None,
    coefficients_storage_mode: str | None = None,
) -> tuple[int, int, float, float, float, float]:
    raw_mode_index = require_non_negative_int(mode.get("raw_mode_index"), "mode.raw_mode_index")
    expected_field_id = mode_field_id(sample_index, raw_mode_index)
    expected_resource_key = mode_field_resource_key(expected_field_id)
    has_field_id = mode.get("mode_field_id") is not None
    has_resource_key = mode.get("mode_field_resource_key") is not None
    if has_resource_key and not has_field_id:
        fail("mode.mode_field_id is required for a legacy mode field resource key")
    field_available = (
        require_boolean(mode.get("mode_field_available"), "mode.mode_field_available")
        if "mode_field_available" in mode else has_field_id
    )
    if field_available:
        require_mode_field_handoff(mode, "mode", sample_index, raw_mode_index)
    else:
        if has_field_id:
            require_equal(mode.get("mode_field_id"), expected_field_id, "mode.mode_field_id")
        if has_resource_key:
            fail("mode.mode_field_resource_key must be null when mode.mode_field_available is false"
            )
    frequency_hz = require_finite_number(mode.get("frequency_hz"), "mode.frequency_hz")
    require_frequency_inside_window(frequency_hz, requested_window_hz, "mode.frequency_hz")
    frequency_real_hz = require_finite_number(mode.get("frequency_real_hz"), "mode.frequency_real_hz")
    require_close(frequency_hz, frequency_real_hz, "mode.frequency_hz")
    frequency_imag_hz = require_finite_number(
        mode.get("frequency_imag_hz"),
        "mode.frequency_imag_hz",
    )
    angular_frequency_rad_per_s = require_finite_number(
        mode.get("angular_frequency_rad_per_s"),
        "mode.angular_frequency_rad_per_s",
    )
    require_close(
        angular_frequency_rad_per_s,
        TWO_PI * frequency_hz,
        "mode.angular_frequency_rad_per_s",
        absolute_tolerance=1.0e-3,
    )
    validate_mode_diagnostics_fields(mode, "mode", frequency_hz)
    require_non_empty_string(mode.get("dominant_polarization"), "mode.dominant_polarization")

    if not field_available:
        return (
            sample_index,
            raw_mode_index,
            frequency_hz,
            frequency_real_hz,
            frequency_imag_hz,
            angular_frequency_rad_per_s,
        )

    metadata_path = nested_mode_path(sample_index, raw_mode_index)
    if manifest_mode_paths and metadata_path not in manifest_mode_paths:
        fail(f"manifest.artifacts.mode_metadata_paths missing {metadata_path}")
    metadata = load_json(root / metadata_path, bundle_reader)
    require_equal(metadata.get("sample_index"), sample_index, f"{metadata_path}.sample_index")
    require_equal(
        metadata.get("raw_mode_index"),
        raw_mode_index,
        f"{metadata_path}.raw_mode_index",
    )
    require_equal(metadata.get("mode_field_id"), expected_field_id, f"{metadata_path}.mode_field_id")
    if metadata.get("mode_field_resource_key") is not None:
        require_equal(
            metadata.get("mode_field_resource_key"),
            expected_resource_key,
            f"{metadata_path}.mode_field_resource_key",
        )
    metadata_frequency_hz = require_finite_number(
        metadata.get("frequency_hz"),
        f"{metadata_path}.frequency_hz",
    )
    require_close(metadata_frequency_hz, frequency_hz, f"{metadata_path}.frequency_hz")
    metadata_frequency_real_hz = require_finite_number(
        metadata.get("frequency_real_hz"),
        f"{metadata_path}.frequency_real_hz",
    )
    require_close(
        metadata_frequency_real_hz,
        frequency_real_hz,
        f"{metadata_path}.frequency_real_hz",
    )
    metadata_angular_frequency = require_finite_number(
        metadata.get("angular_frequency_rad_per_s"),
        f"{metadata_path}.angular_frequency_rad_per_s",
    )
    require_close(
        metadata_angular_frequency,
        angular_frequency_rad_per_s,
        f"{metadata_path}.angular_frequency_rad_per_s",
        absolute_tolerance=1.0e-3,
    )
    require_mode_metadata_matches_summary(mode, metadata, metadata_path)
    validate_mode_diagnostics_fields(metadata, metadata_path, frequency_hz)
    require_mode_metadata_summaries(metadata, metadata_path)
    require_mode_source_mesh_identity(
        metadata,
        metadata_path,
        require_non_negative_int(
            metadata.get("mode_field_sample_count"),
            f"{metadata_path}.mode_field_sample_count",
        ),
    )
    require_mode_field_metadata(
        metadata,
        metadata_path,
        sample_index,
        raw_mode_index,
        require_zarr_mode_fields,
    )

    expected_meta_resource = mode_meta_resource_key(sample_index, raw_mode_index)
    if manifest_mode_resources and expected_meta_resource not in manifest_mode_resources:
        fail(f"manifest.resources.mode_field_resources missing {expected_meta_resource}")
    payload_value_count = require_non_negative_int(
        metadata.get("payload_value_count"),
        f"{metadata_path}.payload_value_count",
    )
    if require_zarr_mode_fields:
        zarr_payload_value_count = require_mode_zarr_payload(
            root,
            mode_zarr_array_path(sample_index, raw_mode_index),
            require_non_negative_int(
                metadata.get("mode_field_sample_count"),
                f"{metadata_path}.mode_field_sample_count",
            ),
            payload_value_count,
            f"mode {sample_index}/{raw_mode_index}",
            bundle_reader,
        )
        if zarr_payload_value_count <= 0 or zarr_payload_value_count % 6 != 0:
            fail(f"mode {sample_index}/{raw_mode_index} Zarr payload must contain complex xyz f64 tuples")
        require_equal(
            zarr_payload_value_count,
            payload_value_count,
            f"{metadata_path}.zarr_payload_value_count",
        )
        verified_value_count = zarr_payload_value_count
        if metadata.get("compatibility_binary_payload_path") is not None:
            compat_value_count = require_mode_payload(
                root,
                mode_payload_path(sample_index, raw_mode_index),
                f"mode {sample_index}/{raw_mode_index}",
                bundle_reader,
            )
            require_equal(
                compat_value_count,
                payload_value_count,
                f"{metadata_path}.payload_value_count",
            )
    else:
        verified_value_count = require_mode_payload(
            root,
            mode_payload_path(sample_index, raw_mode_index),
            f"mode {sample_index}/{raw_mode_index}",
            bundle_reader,
        )
        require_equal(
            metadata.get("payload_value_count"),
            verified_value_count,
            f"{metadata_path}.payload_value_count",
        )
    require_equal(
        metadata.get("complex_pair_count"),
        verified_value_count // 2,
        f"{metadata_path}.complex_pair_count",
    )
    require_mode_coefficients_zarr(
        root,
        metadata,
        metadata_path,
        sample_index,
        raw_mode_index,
        bundle_reader,
        coefficients_storage_mode=coefficients_storage_mode,
    )
    require_physical_potential_manifest(
        root, metadata, metadata_path, sample_index, raw_mode_index, bundle_reader
    )
    return (
        sample_index,
        raw_mode_index,
        frequency_hz,
        frequency_real_hz,
        frequency_imag_hz,
        angular_frequency_rad_per_s,
    )


def validate_eigen_summary(
    summary: dict,
    known_modes: dict[tuple[int, int], tuple[float, float, float, float]],
    known_mode_summaries: dict[tuple[int, int], dict],
    requested_window_hz: list[float] | None,
) -> None:
    diagnostics = summary.get("solver_diagnostics")
    if not isinstance(diagnostics, dict):
        fail("eigen_summary.solver_diagnostics must be an object")
    constants = diagnostics.get("constants")
    if not isinstance(constants, dict):
        fail("eigen_summary.solver_diagnostics.constants must be an object")
    gamma_rad_s_t = require_finite_number(
        constants.get("gamma_rad_s_T"),
        "eigen_summary.solver_diagnostics.constants.gamma_rad_s_T",
    )
    gamma0_rad_s_per_a_m = require_finite_number(
        constants.get("gamma0_rad_s_per_A_m"),
        "eigen_summary.solver_diagnostics.constants.gamma0_rad_s_per_A_m",
    )
    mu0_t_m_per_a = require_finite_number(
        constants.get("mu0_T_m_per_A"),
        "eigen_summary.solver_diagnostics.constants.mu0_T_m_per_A",
    )
    require_close(
        gamma0_rad_s_per_a_m,
        mu0_t_m_per_a * gamma_rad_s_t,
        "eigen_summary.solver_diagnostics.constants.gamma0_rad_s_per_A_m",
        relative_tolerance=1.0e-12,
        absolute_tolerance=1.0e-9,
    )
    if diagnostics.get("dense_reference_oracle") is True:
        orthogonality = diagnostics.get("orthogonality")
        if not isinstance(orthogonality, list) or not orthogonality:
            fail("eigen_summary.solver_diagnostics.orthogonality must be a non-empty list")
    summary_modes = require_object_list(summary.get("modes"), "eigen_summary.modes")
    require_equal(summary.get("mode_count"), len(summary_modes), "eigen_summary.mode_count")
    for mode in summary_modes:
        sample_index = (
            require_non_negative_int(
                mode.get("sample_index"),
                "eigen_summary mode.sample_index",
            )
            if "sample_index" in mode
            else 0
        )
        raw_mode_index = require_non_negative_int(mode.get("index"), "eigen_summary mode.index")
        summary_mode_path = f"eigen_summary.modes[{sample_index}/{raw_mode_index}]"
        mode_key = (sample_index, raw_mode_index)
        if mode_key not in known_modes:
            fail(f"eigen_summary references unknown mode {mode_key!r}")
        spectrum_mode = known_mode_summaries.get(mode_key)
        if spectrum_mode is None:
            fail(f"eigen_summary references unknown mode summary {mode_key!r}")
        frequency_hz = require_finite_number(mode.get("frequency_hz"), "eigen_summary mode.frequency_hz")
        require_equal(
            mode.get("frequency_hz"),
            spectrum_mode.get("frequency_hz"),
            f"{summary_mode_path}.frequency_hz vs mode.frequency_hz",
        )
        require_frequency_inside_window(
            frequency_hz,
            requested_window_hz,
            f"{summary_mode_path}.frequency_hz",
        )
        require_eigen_summary_mode_matches_spectrum(
            mode,
            spectrum_mode,
            summary_mode_path,
        )
        validate_mode_gamma_matches_constants(mode, constants, summary_mode_path)
        validate_mode_diagnostics_fields(
            mode,
            summary_mode_path,
            frequency_hz,
        )


def require_frequency_pair(value: object, name: str) -> list[float]:
    if not isinstance(value, list) or len(value) != 2:
        fail(f"{name} must be a two-element frequency range")
    lo = require_finite_number(value[0], f"{name}[0]")
    hi = require_finite_number(value[1], f"{name}[1]")
    if lo < 0.0 or hi < lo:
        fail(f"{name} must be an ordered non-negative frequency range")
    return [lo, hi]


def require_frequency_inside_window(
    frequency_hz: float,
    requested_window_hz: list[float] | None,
    name: str,
) -> None:
    if requested_window_hz is None:
        return
    lo, hi = requested_window_hz
    tolerance = max(abs(lo), abs(hi), 1.0) * 1.0e-12
    if frequency_hz < lo - tolerance or frequency_hz > hi + tolerance:
        fail(
            f"{name} must be inside solver_diagnostics.requested_window_hz: "
            f"got {frequency_hz!r}, expected [{lo!r}, {hi!r}]"
        )


def validate_solver_window_diagnostics(
    diagnostics: dict,
    *,
    require_window: bool,
) -> list[float] | None:
    if diagnostics.get("target_kind") == "nearest_frequency":
        if require_window:
            fail("solver diagnostics require a frequency_window target")
        return None
    if "window_completeness" not in diagnostics:
        if require_window:
            fail("solver_diagnostics.window_completeness is required")
        return None

    requested = require_frequency_pair(
        diagnostics.get("requested_window_hz"),
        "solver_diagnostics.requested_window_hz",
    )
    resolved = require_frequency_pair(
        diagnostics.get("resolved_search_window_hz"),
        "solver_diagnostics.resolved_search_window_hz",
    )
    if resolved[0] > requested[0] or resolved[1] < requested[1]:
        fail("solver_diagnostics.resolved_search_window_hz must cover requested_window_hz")
    requested_mode_count = require_non_negative_int(
        diagnostics.get("requested_mode_count"),
        "solver_diagnostics.requested_mode_count",
    )
    mode_count = require_non_negative_int(
        diagnostics.get("mode_count"),
        "solver_diagnostics.mode_count",
    )
    if mode_count > requested_mode_count:
        fail("solver_diagnostics.mode_count must not exceed requested_mode_count")

    completeness = diagnostics.get("window_completeness")
    if not isinstance(completeness, dict):
        fail("solver_diagnostics.window_completeness must be an object")
    policy = completeness.get("policy")
    if policy not in {"best_effort", "certified_count"}:
        fail("solver_diagnostics.window_completeness.policy is invalid")
    status = completeness.get("status")
    if status not in {
        "not_certified",
        "certified",
        "partial_convergence",
        "truncated_by_requested_count",
        "window_exhausted",
    }:
        fail("solver_diagnostics.window_completeness.status is invalid")
    certification_method = completeness.get("certification_method")
    if not isinstance(certification_method, str) or not certification_method:
        fail("solver_diagnostics.window_completeness.certification_method must be a string")
    if not isinstance(completeness.get("additional_modes_may_exist"), bool):
        fail("solver_diagnostics.window_completeness.additional_modes_may_exist must be boolean")
    if status == "truncated_by_requested_count":
        if mode_count != requested_mode_count:
            fail(
                "solver_diagnostics.window_completeness.status=truncated_by_requested_count "
                "requires mode_count to equal requested_mode_count"
            )
        if completeness.get("additional_modes_may_exist") is not True:
            fail(
                "solver_diagnostics.window_completeness.status=truncated_by_requested_count "
                "requires additional_modes_may_exist=true"
            )
    for key in ["estimated_modes_in_window", "certified_modes_in_window"]:
        if key in completeness:
            require_non_negative_int(
                completeness.get(key),
                f"solver_diagnostics.window_completeness.{key}",
            )

    top_level_subwindows = diagnostics.get("subwindows")
    if top_level_subwindows is None and "sample_solver_diagnostics" in diagnostics:
        sample_diagnostics = require_object_list(
            diagnostics.get("sample_solver_diagnostics"),
            "solver_diagnostics.sample_solver_diagnostics",
        )
        sample_count = require_non_negative_int(
            diagnostics.get("sample_count"),
            "solver_diagnostics.sample_count",
        )
        if not sample_diagnostics or len(sample_diagnostics) != sample_count:
            fail(
                "solver_diagnostics.sample_solver_diagnostics must contain one entry "
                "per field/k sample"
            )
        seen_sample_indices: set[int] = set()
        valid_sample_statuses = {"ok", "unavailable", "validation_error", "operator_error", "solve_error"}
        for sample_position, sample in enumerate(sample_diagnostics):
            sample_name = f"solver_diagnostics.sample_solver_diagnostics[{sample_position}]"
            sample_index = require_non_negative_int(
                sample.get("sample_index"),
                f"{sample_name}.sample_index",
            )
            if sample_index in seen_sample_indices:
                fail(f"{sample_name}.sample_index must be unique")
            seen_sample_indices.add(sample_index)
            executed = sample.get("diagnostics")
            if not isinstance(executed, dict):
                fail(f"{sample_name}.diagnostics must be an object")
            if "requested_window_hz" in executed:
                sample_requested = require_frequency_pair(
                    executed.get("requested_window_hz"),
                    f"{sample_name}.diagnostics.requested_window_hz",
                )
                require_close(sample_requested[0], requested[0], f"{sample_name}.diagnostics.requested_window_hz[0]")
                require_close(sample_requested[1], requested[1], f"{sample_name}.diagnostics.requested_window_hz[1]")
            if (
                executed.get("subwindows") is None
                and certification_method == "guarded_hermitian_inertia"
                and isinstance(executed.get("window_certificate"), dict)
            ):
                wc = executed["window_certificate"]
                neg_lo = require_non_negative_int(
                    wc.get("negative_at_lower"),
                    f"{sample_name}.diagnostics.window_certificate.negative_at_lower",
                )
                neg_hi = require_non_negative_int(
                    wc.get("negative_at_upper"),
                    f"{sample_name}.diagnostics.window_certificate.negative_at_upper",
                )
                cert_count = require_non_negative_int(
                    wc.get("certified_count"),
                    f"{sample_name}.diagnostics.window_certificate.certified_count",
                )
                if neg_hi < neg_lo or cert_count != neg_hi - neg_lo:
                    fail(
                        f"{sample_name}.diagnostics.window_certificate inertia counts are inconsistent"
                    )
                partition = require_object_list(
                    wc.get("partition"),
                    f"{sample_name}.diagnostics.window_certificate.partition",
                )
                if not partition:
                    fail(f"{sample_name}.diagnostics.window_certificate.partition must not be empty")
                prev_upper_hz: float | None = None
                for part_pos, part in enumerate(partition):
                    pname = f"{sample_name}.diagnostics.window_certificate.partition[{part_pos}]"
                    part_lo = require_finite_number(part.get("lower_hz"), f"{pname}.lower_hz")
                    part_hi = require_finite_number(part.get("upper_hz"), f"{pname}.upper_hz")
                    if part_lo >= part_hi:
                        fail(f"{pname}.lower_hz must be < upper_hz")
                    if part_lo < requested[0] - 1.0 or part_hi > requested[1] + 1.0:
                        fail(f"{pname} must lie within requested_window_hz")
                    if prev_upper_hz is not None:
                        require_close(part_lo, prev_upper_hz, f"{pname}.lower_hz")
                    prev_upper_hz = part_hi
                    p_neg_lo = require_non_negative_int(
                        part.get("negative_at_lower"), f"{pname}.negative_at_lower"
                    )
                    p_neg_hi = require_non_negative_int(
                        part.get("negative_at_upper"), f"{pname}.negative_at_upper"
                    )
                    if p_neg_hi < p_neg_lo:
                        fail(f"{pname}.negative_at_upper must be >= negative_at_lower")
                    p_acc = require_non_negative_int(
                        part.get("accepted_count"), f"{pname}.accepted_count"
                    )
                    if p_acc > p_neg_hi - p_neg_lo:
                        fail(f"{pname}.accepted_count must not exceed inertia span")
                continue

            subwindows = require_object_list(
                executed.get("subwindows"),
                f"{sample_name}.diagnostics.subwindows",
            )
            if not subwindows:
                fail(f"{sample_name}.diagnostics.subwindows must not be empty")
            seen_subwindow_indices: set[int] = set()
            for subwindow_position, subwindow in enumerate(subwindows):
                name = f"{sample_name}.diagnostics.subwindows[{subwindow_position}]"
                subwindow_index = require_non_negative_int(
                    subwindow.get("subwindow_index"),
                    f"{name}.subwindow_index",
                )
                if subwindow_index in seen_subwindow_indices:
                    fail(f"{name}.subwindow_index must be unique within its sample")
                seen_subwindow_indices.add(subwindow_index)
                shift_frequency_hz = require_finite_number(
                    subwindow.get("shift_frequency_hz"),
                    f"{name}.shift_frequency_hz",
                )
                if shift_frequency_hz < requested[0] or shift_frequency_hz > requested[1]:
                    fail(f"{name}.shift_frequency_hz must be inside requested_window_hz")
                if subwindow.get("status") not in valid_sample_statuses:
                    fail(f"{name}.status is invalid")
                require_non_negative_int(
                    subwindow.get("converged_eigenpair_count"),
                    f"{name}.converged_eigenpair_count",
                )
                candidate_mode_count = None
                if "candidate_mode_count" in subwindow:
                    candidate_mode_count = require_non_negative_int(
                        subwindow.get("candidate_mode_count"),
                        f"{name}.candidate_mode_count",
                    )
                candidate_count_kind = subwindow.get("candidate_mode_count_kind")
                raw_ritz_in_window_count = None
                if candidate_count_kind is not None:
                    if candidate_count_kind != "raw_ritz_in_window":
                        fail(f"{name}.candidate_mode_count_kind is invalid")
                    raw_ritz_in_window_count = require_non_negative_int(
                        subwindow.get("raw_ritz_in_window_count"),
                        f"{name}.raw_ritz_in_window_count",
                    )
                    if candidate_mode_count != raw_ritz_in_window_count:
                        fail(
                            f"{name}.candidate_mode_count must match "
                            "raw_ritz_in_window_count"
                        )
                accepted_mode_count = require_non_negative_int(
                    subwindow.get("accepted_mode_count"),
                    f"{name}.accepted_mode_count",
                )
                for counter_name in (
                    "action_residual_evaluated_count",
                    "reconstructed_mode_count",
                    "full_residual_accepted_count",
                ):
                    if counter_name in subwindow:
                        require_non_negative_int(
                            subwindow.get(counter_name), f"{name}.{counter_name}"
                        )
                if (
                    candidate_mode_count is not None
                    and accepted_mode_count > candidate_mode_count
                ):
                    fail(f"{name}.accepted_mode_count must not exceed candidate_mode_count")
                if (
                    raw_ritz_in_window_count is not None
                    and accepted_mode_count > raw_ritz_in_window_count
                ):
                    fail(
                        f"{name}.accepted_mode_count must not exceed "
                        "raw_ritz_in_window_count"
                    )
                accepted_frequencies = subwindow.get("accepted_frequencies_hz")
                if not isinstance(accepted_frequencies, list):
                    fail(f"{name}.accepted_frequencies_hz must be a list")
                if len(accepted_frequencies) != accepted_mode_count:
                    fail(f"{name}.accepted_frequencies_hz must match accepted_mode_count")
                for frequency_position, frequency in enumerate(accepted_frequencies):
                    value = require_finite_number(
                        frequency,
                        f"{name}.accepted_frequencies_hz[{frequency_position}]",
                    )
                    if value < 0.0:
                        fail(f"{name}.accepted_frequencies_hz must be non-negative")
        return requested

    subwindows = require_object_list(
        top_level_subwindows,
        "solver_diagnostics.subwindows",
    )
    if not subwindows:
        fail("solver_diagnostics.subwindows must not be empty")
    valid_stop_reasons = {
        "converged",
        "window_exhausted",
        "partial_convergence",
        "max_iterations",
        "linear_solve_failed",
        "residual_not_met",
        "cancelled",
        "capability_missing",
        "operator_invalid",
    }
    for position, subwindow in enumerate(subwindows):
        name = f"solver_diagnostics.subwindows[{position}]"
        require_non_negative_int(subwindow.get("index"), f"{name}.index")
        requested_hz = require_frequency_pair(subwindow.get("requested_hz"), f"{name}.requested_hz")
        search_hz = require_frequency_pair(subwindow.get("search_hz"), f"{name}.search_hz")
        if search_hz[0] > requested_hz[0] or search_hz[1] < requested_hz[1]:
            fail(f"{name}.search_hz must cover requested_hz")
        shift_hz = require_finite_number(subwindow.get("shift_hz"), f"{name}.shift_hz")
        shift_frequency_hz = require_finite_number(
            subwindow.get("shift_frequency_hz"),
            f"{name}.shift_frequency_hz",
        )
        require_close(
            shift_frequency_hz,
            shift_hz,
            f"{name}.shift_frequency_hz",
        )
        if shift_hz < requested_hz[0] or shift_hz > requested_hz[1]:
            fail(f"{name}.shift_hz must be inside requested_hz")
        require_close(
            require_finite_number(subwindow.get("shift_omega_rad_s"), f"{name}.shift_omega_rad_s"),
            TWO_PI * shift_frequency_hz,
            f"{name}.shift_omega_rad_s",
            absolute_tolerance=1.0e-3,
        )
        require_non_negative_int(subwindow.get("outer_iterations"), f"{name}.outer_iterations")
        require_non_negative_int(
            subwindow.get("linear_iterations_total"),
            f"{name}.linear_iterations_total",
        )
        require_non_negative_int(subwindow.get("candidate_modes"), f"{name}.candidate_modes")
        require_non_negative_int(subwindow.get("accepted_modes"), f"{name}.accepted_modes")
        residual = require_finite_number(subwindow.get("residual_max"), f"{name}.residual_max")
        if residual < 0.0:
            fail(f"{name}.residual_max must be non-negative")
        if subwindow.get("stop_reason") not in valid_stop_reasons:
            fail(f"{name}.stop_reason is invalid")
    return requested


def validate_solver_provenance(
    diagnostics: dict,
    *,
    require_production_shift_invert_window: bool,
    require_production_modal_k_path: bool,
    require_production_gamma_k_path: bool,
    require_reference_full_2x2_floquet: bool,
) -> None:
    algebraic_form = require_non_empty_string(
        diagnostics.get("algebraic_form"),
        "solver_diagnostics.algebraic_form",
    )
    if algebraic_form not in ALLOWED_MODAL_ALGEBRAIC_FORMS:
        fail("solver_diagnostics.algebraic_form is invalid")
    require_non_empty_string(
        diagnostics.get("matrix_equation"),
        "solver_diagnostics.matrix_equation",
    )
    phasor_convention = require_non_empty_string(
        diagnostics.get("phasor_convention"),
        "solver_diagnostics.phasor_convention",
    )
    if phasor_convention not in ALLOWED_MODAL_PHASOR_CONVENTIONS:
        fail("solver_diagnostics.phasor_convention is invalid")
    diagnostics_mapping = require_non_empty_string(
        diagnostics.get("eigenvalue_mapping"),
        "solver_diagnostics.eigenvalue_mapping",
    )
    if (
        diagnostics_mapping not in ALLOWED_MODAL_EIGENVALUE_MAPPINGS
        and "gamma0_rad_s_per_A_m" not in diagnostics_mapping
    ):
        fail("solver_diagnostics.eigenvalue_mapping is invalid")
    require_non_empty_string(
        diagnostics.get("frequency_mapping"),
        "solver_diagnostics.frequency_mapping",
    )
    if not isinstance(diagnostics.get("production_gyrotropic_mapping"), bool):
        fail("solver_diagnostics.production_gyrotropic_mapping must be boolean")
    solver_model = require_non_empty_string(
        diagnostics.get("solver_model"),
        "solver_diagnostics.solver_model",
    )
    resolved_solver_family = require_non_empty_string(
        diagnostics.get("resolved_solver_family"),
        "solver_diagnostics.resolved_solver_family",
    )
    spectral_transform = require_non_empty_string(
        diagnostics.get("spectral_transform"),
        "solver_diagnostics.spectral_transform",
    )
    if spectral_transform not in {"none", "shift_invert", "contour_integral", "dense_generalized"}:
        fail("solver_diagnostics.spectral_transform is invalid")
    if require_reference_full_2x2_floquet:
        require_equal(
            solver_model,
            "reference_full_2x2_tangent",
            "solver_diagnostics.solver_model",
        )
        solver_notes = require_string_list(
            diagnostics.get("solver_notes"),
            "solver_diagnostics.solver_notes",
        )
        if "cpu_full_2x2_phase_reduced_floquet" not in solver_notes:
            fail(
                "solver_diagnostics.solver_notes must include "
                "'cpu_full_2x2_phase_reduced_floquet'"
            )
        require_equal(
            diagnostics.get("basis_transport_policy"),
            "tangent_frame_transport",
            "solver_diagnostics.basis_transport_policy",
        )
        frame_mismatch = require_finite_number(
            diagnostics.get("floquet_tangent_frame_max_mismatch"),
            "solver_diagnostics.floquet_tangent_frame_max_mismatch",
        )
        if frame_mismatch < 0.0:
            fail("solver_diagnostics.floquet_tangent_frame_max_mismatch must be non-negative")
        nonunitarity = require_finite_number(
            diagnostics.get("floquet_tangent_transport_max_nonunitarity"),
            "solver_diagnostics.floquet_tangent_transport_max_nonunitarity",
        )
        if nonunitarity < 0.0:
            fail("solver_diagnostics.floquet_tangent_transport_max_nonunitarity must be non-negative")
        if "requested_window_hz" in diagnostics and diagnostics.get("sample_count", 0) > 1:
            require_equal(
                diagnostics.get("frequency_window_solver_policy"),
                "reference_k_path_window_filter_not_shift_invert_or_feast",
                "solver_diagnostics.frequency_window_solver_policy",
            )
            window_completeness = diagnostics.get("window_completeness")
            if not isinstance(window_completeness, dict):
                fail("solver_diagnostics.window_completeness must be an object")
            require_equal(
                window_completeness.get("status"),
                "not_certified",
                "solver_diagnostics.window_completeness.status",
            )
            require_equal(
                window_completeness.get("certification_method"),
                "none",
                "solver_diagnostics.window_completeness.certification_method",
            )
            require_equal(
                window_completeness.get("additional_modes_may_exist"),
                True,
                "solver_diagnostics.window_completeness.additional_modes_may_exist",
            )
            require_equal(
                diagnostics.get("production_solver_available"),
                False,
                "solver_diagnostics.production_solver_available",
            )
            validate_reference_full_2x2_floquet_rejection_contract(
                diagnostics,
                prefix="solver_diagnostics",
            )
            require_equal(
                spectral_transform,
                "none",
                "solver_diagnostics.spectral_transform",
            )
    if require_production_modal_k_path or require_production_gamma_k_path:
        sample_count = require_non_negative_int(
            diagnostics.get("sample_count"),
            "solver_diagnostics.sample_count",
        )
        if sample_count <= 1:
            fail(
                "production modal k-path requires solver_diagnostics.sample_count > 1"
            )
        if solver_model not in PRODUCTION_SHIFT_INVERT_SOLVER_MODELS:
            fail(
                "production modal k-path requires the managed production "
                f"selected-spectrum adapter; got solver_model={solver_model!r}"
            )
        require_equal(
            diagnostics.get("solver_family"),
            solver_model,
            "solver_diagnostics.solver_family",
        )
        require_equal(
            resolved_solver_family,
            "shift_invert",
            "solver_diagnostics.resolved_solver_family",
        )
        require_equal(
            spectral_transform,
            "shift_invert",
            "solver_diagnostics.spectral_transform",
        )
        require_equal(
            diagnostics.get("solver_adapter"),
            "slepc_modal_eigen",
            "solver_diagnostics.solver_adapter",
        )
        require_equal(
            diagnostics.get("execution_lane"),
            "production_cpu",
            "solver_diagnostics.execution_lane",
        )
        require_equal(
            phasor_convention,
            "exp_i_omega_t",
            "solver_diagnostics.phasor_convention",
        )
        require_equal(
            diagnostics.get("production_solver_available"),
            True,
            "solver_diagnostics.production_solver_available",
        )
        require_equal(
            diagnostics.get("dense_reference_oracle"),
            False,
            "solver_diagnostics.dense_reference_oracle",
        )
        if (
            diagnostics.get("frequency_window_solver_policy")
            == "reference_k_path_window_filter_not_shift_invert_or_feast"
        ):
            fail(
                "production modal k-path must not use the reference "
                "k-path window-filter policy"
            )
        if require_production_modal_k_path:
            require_equal(
                diagnostics.get("basis_transport_policy"),
                "tangent_frame_transport",
                "solver_diagnostics.basis_transport_policy",
            )
            operator_diagnostics = diagnostics.get("operator_diagnostics")
            if not isinstance(operator_diagnostics, dict):
                fail("solver_diagnostics.operator_diagnostics must be an object")
            require_equal(
                operator_diagnostics.get("payload_kind"),
                "bloch_floquet_tangent_operator",
                "solver_diagnostics.operator_diagnostics.payload_kind",
            )
            if operator_diagnostics.get("demag_payload_kind") is not None:
                fail(
                    "solver_diagnostics.operator_diagnostics.demag_payload_kind "
                    "must be absent for the current no-demag production modal k-path gate"
                )
            reject_terms_if_present(
                operator_diagnostics,
                "solver_diagnostics.operator_diagnostics",
            )
            require_equal(
                diagnostics.get("modal_periodic_pair_contract_available"),
                True,
                "solver_diagnostics.modal_periodic_pair_contract_available",
            )
            floquet_periodic_pair_count = require_non_negative_int(
                diagnostics.get("floquet_periodic_pair_count"),
                "solver_diagnostics.floquet_periodic_pair_count",
            )
            if floquet_periodic_pair_count <= 0:
                fail("solver_diagnostics.floquet_periodic_pair_count must be positive")
            validate_periodic_mesh_certificate(
                diagnostics.get("periodic_mesh_certificate"),
                name="solver_diagnostics.periodic_mesh_certificate",
            )
            frame_mismatch = require_finite_number(
                diagnostics.get("floquet_tangent_frame_max_mismatch"),
                "solver_diagnostics.floquet_tangent_frame_max_mismatch",
            )
            if frame_mismatch < 0.0:
                fail("solver_diagnostics.floquet_tangent_frame_max_mismatch must be non-negative")
            nonunitarity = require_finite_number(
                diagnostics.get("floquet_tangent_transport_max_nonunitarity"),
                "solver_diagnostics.floquet_tangent_transport_max_nonunitarity",
            )
            if nonunitarity < 0.0:
                fail("solver_diagnostics.floquet_tangent_transport_max_nonunitarity must be non-negative")
        if "requested_window_hz" in diagnostics:
            window_completeness = diagnostics.get("window_completeness")
            if not isinstance(window_completeness, dict):
                fail("solver_diagnostics.window_completeness must be an object")
            require_equal(
                window_completeness.get("status"),
                "not_certified",
                "solver_diagnostics.window_completeness.status",
            )
            require_equal(
                window_completeness.get("certification_method"),
                "none",
                "solver_diagnostics.window_completeness.certification_method",
            )
            require_equal(
                window_completeness.get("additional_modes_may_exist"),
                True,
                "solver_diagnostics.window_completeness.additional_modes_may_exist",
            )
    if not require_production_shift_invert_window:
        return

    if solver_model not in PRODUCTION_SHIFT_INVERT_SOLVER_MODELS:
        fail(
            "solver_diagnostics.solver_model must identify the managed "
            f"production shift-invert adapter; got {solver_model!r}"
        )
    require_equal(
        diagnostics.get("solver_family"),
        solver_model,
        "solver_diagnostics.solver_family",
    )
    require_equal(
        resolved_solver_family,
        "shift_invert",
        "solver_diagnostics.resolved_solver_family",
    )
    require_equal(
        spectral_transform,
        "shift_invert",
        "solver_diagnostics.spectral_transform",
    )
    require_equal(
        diagnostics.get("solver_adapter"),
        "slepc_modal_eigen",
        "solver_diagnostics.solver_adapter",
    )
    require_equal(
        diagnostics.get("execution_lane"),
        "production_cpu",
        "solver_diagnostics.execution_lane",
    )
    require_equal(
        diagnostics.get("production_solver_available"),
        True,
        "solver_diagnostics.production_solver_available",
    )
    require_equal(
        diagnostics.get("dense_reference_oracle"),
        False,
        "solver_diagnostics.dense_reference_oracle",
    )


def validate_dispersion_manifest_capabilities(
    manifest: dict,
    *,
    require_reference_full_2x2_floquet: bool,
    require_production_modal_k_path: bool,
    require_production_gamma_k_path: bool,
) -> None:
    if (
        not require_reference_full_2x2_floquet
        and not require_production_modal_k_path
        and not require_production_gamma_k_path
    ):
        return
    capabilities = manifest.get("capabilities")
    if not isinstance(capabilities, dict):
        fail("manifest.capabilities must be an object for modal k-path gates")
    dispersion = capabilities.get("dispersion")
    if not isinstance(dispersion, dict):
        fail("manifest.capabilities.dispersion must be an object for modal k-path gates")
    require_capability_status(
        dispersion,
        "reference_cpu",
        "reference_executable",
        "manifest.capabilities.dispersion",
    )
    require_capability_status(
        dispersion,
        "production_cpu_gamma_k_path",
        "partial_production_executable",
        "manifest.capabilities.dispersion",
    )
    require_capability_status(
        dispersion,
        "production_gpu",
        "unsupported",
        "manifest.capabilities.dispersion",
    )
    require_capability_status(
        dispersion,
        "k_path",
        "reference_executable",
        "manifest.capabilities.dispersion",
    )
    require_capability_status(
        dispersion,
        "branch_tracking",
        "reference_executable",
        "manifest.capabilities.dispersion",
    )
    production_gpu_reason = dispersion.get("production_gpu", {}).get("reason")
    if not isinstance(production_gpu_reason, str) or "modal GPU" not in production_gpu_reason:
        fail(
            "manifest.capabilities.dispersion.production_gpu.reason must "
            "explain that modal GPU dispersion is unavailable"
        )
    if require_production_modal_k_path or require_production_gamma_k_path:
        require_equal(
            capabilities.get("production_native_solver_available"),
            True,
            "manifest.capabilities.production_native_solver_available",
        )
        require_equal(
            capabilities.get("validation_artifact"),
            False,
            "manifest.capabilities.validation_artifact",
        )
        require_capability_status(
            dispersion,
            "production_cpu",
            "partial_production_executable",
            "manifest.capabilities.dispersion",
        )
    elif require_reference_full_2x2_floquet:
        require_capability_status(
            dispersion,
            "production_cpu",
            "unsupported",
            "manifest.capabilities.dispersion",
        )


def require_capability_status(
    capabilities: dict,
    key: str,
    expected_status: str,
    name: str,
) -> None:
    entry = capabilities.get(key)
    entry_name = f"{name}.{key}"
    if not isinstance(entry, dict):
        fail(f"{entry_name} must be an object")
    require_equal(entry.get("status"), expected_status, f"{entry_name}.status")
    if not isinstance(entry.get("reason"), str) or not entry.get("reason"):
        fail(f"{entry_name}.reason must be a non-empty string")


def reject_terms_if_present(container: dict, name: str) -> None:
    terms = container.get("operator_terms_included")
    if terms is None:
        return
    if not isinstance(terms, list) or any(not isinstance(term, str) for term in terms):
        fail(f"{name}.operator_terms_included must be a string list when present")
    gated_terms = {
        "demag",
        "dynamic_demag",
        "periodic_poisson",
        "floquet_airbox",
        "dmi",
        "interfacial_dmi",
        "bulk_dmi",
        "magnetoelastic",
    }
    present = sorted(term for term in terms if term in gated_terms)
    if present:
        fail(
            f"{name}.operator_terms_included contains gated production "
            f"k-path term(s): {present!r}"
        )


def reject_driven_response_manifest_payloads(manifest: dict) -> None:
    artifacts = manifest.get("artifacts")
    if not isinstance(artifacts, dict):
        fail("manifest.artifacts must be an object for production modal k-path gates")
    for field_name in [
        "response_sweep_v1_path",
        "response_sweep_v2_path",
        "response_map_v1_path",
        "response_map_v2_path",
        "response_diagnostics_v1_path",
        "response_progress_v1_path",
        "response_cancel_requested_v1_path",
    ]:
        require_equal(
            artifacts.get(field_name),
            None,
            f"manifest.artifacts.{field_name}",
        )
    frequency_point_paths = artifacts.get("frequency_point_paths")
    if frequency_point_paths not in (None, []):
        fail("manifest.artifacts.frequency_point_paths must be empty for production modal k-path gates")

    resources = manifest.get("resources")
    if not isinstance(resources, dict):
        fail("manifest.resources must be an object for production modal k-path gates")
    for field_name in [
        "response_sweep_resource_key",
        "response_map_resource_key",
        "response_progress_resource_key",
        "response_cancel_requested_resource_key",
        "response_diagnostics_resource_key",
    ]:
        require_equal(
            resources.get(field_name),
            None,
            f"manifest.resources.{field_name}",
        )
    response_field_resources = resources.get("response_field_resources")
    if response_field_resources not in (None, []):
        fail("manifest.resources.response_field_resources must be empty for production modal k-path gates")

    capabilities = manifest.get("capabilities")
    if not isinstance(capabilities, dict):
        fail("manifest.capabilities must be an object for production modal k-path gates")
    require_equal(
        capabilities.get("driven_response_artifact_available"),
        False,
        "manifest.capabilities.driven_response_artifact_available",
    )
    require_equal(
        capabilities.get("modal_artifact_available"),
        True,
        "manifest.capabilities.modal_artifact_available",
    )


def validate_reference_full_2x2_floquet_manifest_diagnostics(
    manifest_diagnostics: dict,
    solver_diagnostics: dict,
    *,
    require_reference_full_2x2_floquet: bool,
) -> None:
    if not require_reference_full_2x2_floquet:
        return
    if (
        "requested_window_hz" not in solver_diagnostics
        or solver_diagnostics.get("sample_count", 0) <= 1
    ):
        return
    validate_reference_full_2x2_floquet_rejection_contract(
        manifest_diagnostics,
        prefix="manifest.diagnostics",
        expected_reason=solver_diagnostics.get("production_cpu_rejection_reason"),
    )


def validate_production_modal_k_path_manifest_certificate(
    manifest_diagnostics: dict,
    solver_diagnostics: dict,
    *,
    require_production_modal_k_path: bool,
) -> None:
    if not require_production_modal_k_path:
        return
    solver_hash = validate_periodic_mesh_certificate(
        solver_diagnostics.get("periodic_mesh_certificate"),
        name="solver_diagnostics.periodic_mesh_certificate",
    )
    manifest_hash = validate_periodic_mesh_certificate(
        manifest_diagnostics.get("periodic_mesh_certificate"),
        name="manifest.diagnostics.periodic_mesh_certificate",
    )
    require_equal(
        manifest_hash,
        solver_hash,
        "manifest.diagnostics.periodic_mesh_certificate.magnetic_pair_map_sha256",
    )


def validate_production_modal_k_path_scope(
    manifest: dict,
    *,
    require_production_modal_k_path: bool,
    require_production_gamma_k_path: bool,
) -> None:
    if not require_production_modal_k_path and not require_production_gamma_k_path:
        return
    if require_production_modal_k_path:
        require_equal(
            manifest.get("stage_id"),
            "eigenmodes",
            "manifest.stage_id",
        )
    requested_execution = manifest.get("requested_execution")
    if not isinstance(requested_execution, dict):
        fail("manifest.requested_execution must be an object for production modal k-path gates")
    if require_production_modal_k_path:
        require_equal(
            requested_execution.get("calculation_mode"),
            "dispersion_modal",
            "manifest.requested_execution.calculation_mode",
        )
        require_equal(
            requested_execution.get("backend"),
            "fem",
            "manifest.requested_execution.backend",
        )
        require_equal(
            requested_execution.get("device"),
            "cpu",
            "manifest.requested_execution.device",
        )
        require_equal(
            requested_execution.get("precision"),
            "double",
            "manifest.requested_execution.precision",
        )
        require_equal(
            requested_execution.get("solver_family"),
            "modal_eigen",
            "manifest.requested_execution.solver_family",
        )
        require_equal(
            requested_execution.get("solve_equation"),
            "A q = lambda B q; lambda = i omega",
            "manifest.requested_execution.solve_equation",
        )
        require_equal(
            requested_execution.get("include_demag"),
            False,
            "manifest.requested_execution.include_demag",
        )
    if requested_execution.get("include_dmi") is True:
        fail("manifest.requested_execution.include_dmi must not be true for production modal k-path gates")
    reject_terms_if_present(requested_execution, "manifest.requested_execution")

    resolved_execution = manifest.get("resolved_execution")
    if not isinstance(resolved_execution, dict):
        fail("manifest.resolved_execution must be an object for production modal k-path gates")
    if require_production_modal_k_path:
        require_equal(
            resolved_execution.get("backend"),
            "fem",
            "manifest.resolved_execution.backend",
        )
        require_equal(
            resolved_execution.get("device"),
            "cpu",
            "manifest.resolved_execution.device",
        )
        require_equal(
            resolved_execution.get("precision"),
            "double",
            "manifest.resolved_execution.precision",
        )
        require_equal(
            resolved_execution.get("demag_realization"),
            "none",
            "manifest.resolved_execution.demag_realization",
        )
        require_equal(
            resolved_execution.get("native_backend"),
            "native_cpu",
            "manifest.resolved_execution.native_backend",
        )
        require_equal(
            resolved_execution.get("reference_or_production"),
            "production",
            "manifest.resolved_execution.reference_or_production",
        )
        require_equal(
            resolved_execution.get("solver_library"),
            "slepc",
            "manifest.resolved_execution.solver_library",
        )
        require_equal(
            resolved_execution.get("solver_algorithm"),
            "slepc_multi_shift_invert_production_cpu_dense",
            "manifest.resolved_execution.solver_algorithm",
        )
        require_equal(
            resolved_execution.get("solve_kind"),
            "modal_eigen",
            "manifest.resolved_execution.solve_kind",
        )
        reject_driven_response_manifest_payloads(manifest)
    reject_terms_if_present(resolved_execution, "manifest.resolved_execution")


def validate_reference_full_2x2_floquet_mode_metadata(
    root: Path,
    mode_metadata_paths: set[str],
    bundle_reader: ArtifactBundleReader | None = None,
) -> None:
    if not mode_metadata_paths:
        fail("manifest.artifacts.mode_metadata_paths must not be empty")
    for metadata_path in sorted(mode_metadata_paths):
        metadata = load_json(root / metadata_path, bundle_reader)
        if metadata.get("solver_model") == "cpu_full_2x2_phase_reduced_floquet":
            return
    fail(
        "at least one mode metadata artifact must report "
        "solver_model='cpu_full_2x2_phase_reduced_floquet'"
    )


def validate_reference_full_2x2_floquet_dispersion_path(
    known_modes: dict[tuple[int, int], tuple[float, float, float, float]],
    known_samples: dict[int, tuple[float, tuple[float, float, float], str]],
    branch_ids_by_mode: dict[tuple[int, int], int],
) -> None:
    if len(known_samples) < 3:
        fail("reference Full2x2 Floquet dispersion requires at least 3 samples")

    nonzero_k_samples = [
        sample_index
        for sample_index, (_path_s, k_vector, _label) in known_samples.items()
        if math.sqrt(sum(component * component for component in k_vector)) > 0.0
    ]
    if not nonzero_k_samples:
        fail("reference Full2x2 Floquet dispersion requires at least one nonzero k-vector")

    ordered_samples = sorted(known_samples.items(), key=lambda item: item[1][0])
    path_values = [path_s for _sample_index, (path_s, _k_vector, _label) in ordered_samples]
    if any(next_path <= path for path, next_path in zip(path_values, path_values[1:])):
        fail("reference Full2x2 Floquet dispersion path_s values must be strictly increasing")
    endpoint_labels = [
        ordered_samples[0][1][2].strip(),
        ordered_samples[-1][1][2].strip(),
    ]
    if not all(endpoint_labels):
        fail("reference Full2x2 Floquet dispersion requires labelled path endpoints")

    modes_by_branch: dict[int, list[tuple[int, float, float]]] = {}
    for mode_key, branch_id in branch_ids_by_mode.items():
        if mode_key not in known_modes:
            continue
        sample_index, _raw_mode_index = mode_key
        sample = known_samples.get(sample_index)
        if sample is None:
            continue
        path_s, _k_vector, _label = sample
        frequency_hz, _frequency_real_hz, _frequency_imag_hz, _omega = known_modes[mode_key]
        modes_by_branch.setdefault(branch_id, []).append((sample_index, path_s, frequency_hz))

    for branch_id, branch_modes in modes_by_branch.items():
        if len(branch_modes) < 3:
            continue
        branch_modes = sorted(branch_modes, key=lambda item: item[1])
        branch_frequencies = [frequency for _sample_index, _path_s, frequency in branch_modes]
        frequency_span = max(branch_frequencies) - min(branch_frequencies)
        scale = max(max(abs(frequency) for frequency in branch_frequencies), 1.0)
        if frequency_span > max(scale * 1.0e-9, 1.0):
            return
        fail(
            "reference Full2x2 Floquet dispersion frequency span is too small "
            f"for branch {branch_id}: got {frequency_span!r} Hz"
        )
    fail("reference Full2x2 Floquet dispersion requires a branch with at least 3 points")


def vector_magnitude(values: tuple[float, float, float]) -> float:
    return math.sqrt(sum(value * value for value in values))


def vector_distance(
    lhs: tuple[float, float, float],
    rhs: tuple[float, float, float],
) -> float:
    return math.sqrt(sum((left - right) ** 2 for left, right in zip(lhs, rhs)))


def dispersion_k_sampling_sources(
    root: Path,
    bundle_reader: ArtifactBundleReader | None = None,
) -> list[tuple[str, dict]]:
    sources: list[tuple[str, dict]] = []
    path_metadata_path = root / "eigen" / "dispersion" / "path.json"
    path_metadata_exists = (
        bundle_reader.has_member("eigen/dispersion/path.json")
        if bundle_reader is not None
        else path_metadata_path.is_file()
    )
    if path_metadata_exists:
        path_metadata = load_json(path_metadata_path, bundle_reader)
        sampling = path_metadata.get("sampling", path_metadata)
        if not isinstance(sampling, dict):
            fail("eigen/dispersion/path.json sampling metadata must be an object")
        sources.append(("eigen/dispersion/path.json", sampling))

    execution_metadata_path = root / "metadata.json"
    execution_metadata_exists = (
        bundle_reader.has_member("metadata.json")
        if bundle_reader is not None
        else execution_metadata_path.is_file()
    )
    if execution_metadata_exists:
        execution_metadata = load_json(execution_metadata_path, bundle_reader)
        plan = execution_metadata.get("execution_plan", {}).get("backend_plan")
        if isinstance(plan, dict):
            sampling = plan.get("k_sampling")
            if isinstance(sampling, dict):
                sources.append(
                    ("metadata.execution_plan.backend_plan.k_sampling", sampling)
                )
    return sources


def validate_dispersion_k_sampling_path(
    root: Path,
    known_samples: dict[int, tuple[float, tuple[float, float, float], str]],
    *,
    require_path_metadata: bool = False,
    bundle_reader: ArtifactBundleReader | None = None,
) -> None:
    path_metadata_path = root / "eigen" / "dispersion" / "path.json"
    if require_path_metadata:
        require_file(path_metadata_path, bundle_reader)
    for source_name, sampling in dispersion_k_sampling_sources(root, bundle_reader):
        if sampling.get("kind") != "path":
            continue
        points = require_object_list(
            sampling.get("points"),
            f"{source_name}.points",
        )
        if len(points) < 2:
            fail(f"{source_name}.points must include at least two control points")
        control_vectors = [
            require_vector3(
                point.get("k_vector"),
                f"{source_name}.points[{index}].k_vector",
            )
            for index, point in enumerate(points)
        ]
        control_labels = []
        for index, point in enumerate(points):
            label = point.get("label", "")
            if label is None:
                label = ""
            if not isinstance(label, str):
                fail(f"{source_name}.points[{index}].label must be a string or null")
            control_labels.append(label)
        raw_samples_per_segment = sampling.get("samples_per_segment")
        if not isinstance(raw_samples_per_segment, list):
            fail(f"{source_name}.samples_per_segment must be a list")
        samples_per_segment = [
            require_non_negative_int(
                sample_count,
                f"{source_name}.samples_per_segment[{index}]",
            )
            for index, sample_count in enumerate(raw_samples_per_segment)
        ]
        if any(sample_count == 0 for sample_count in samples_per_segment):
            fail(f"{source_name}.samples_per_segment entries must be positive")
        closed = False
        if "closed" in sampling:
            closed = require_boolean(sampling.get("closed"), f"{source_name}.closed")
        expected_segment_count = len(points) if closed else len(points) - 1
        if len(samples_per_segment) != expected_segment_count:
            fail(
                f"{source_name} expected {expected_segment_count} "
                "samples_per_segment entries, got "
                f"{len(samples_per_segment)}"
            )
        expected_sample_count = sum(samples_per_segment) + 1
        if len(known_samples) != expected_sample_count:
            fail(
                f"{source_name} expected {expected_sample_count} dispersion "
                f"sample(s), got {len(known_samples)}"
            )
        ordered_samples = sorted(known_samples.items(), key=lambda item: item[1][0])
        segment_pairs = [
            (control_vectors[index], control_vectors[index + 1])
            for index in range(len(control_vectors) - 1)
        ]
        if closed:
            segment_pairs.append((control_vectors[-1], control_vectors[0]))
        degenerate_path = all(
            vector_distance(start, end) <= 1.0e-12
            for start, end in segment_pairs
        )
        path_values = [
            path_s for _sample_index, (path_s, _k_vector, _label) in ordered_samples
        ]
        if not degenerate_path and any(
            next_path <= path for path, next_path in zip(path_values, path_values[1:])
        ):
            fail(f"{source_name} dispersion path_s values must be strictly increasing")

        require_control_sample_match = (
            source_name == "eigen/dispersion/path.json" or closed
        )
        if require_control_sample_match:
            control_sample_position = 0
            control_expectations = [
                (0, control_vectors[0], control_labels[0], "initial control point")
            ]
            for segment_index, sample_count in enumerate(samples_per_segment):
                control_sample_position += sample_count
                target_control_index = (segment_index + 1) % len(control_vectors)
                control_expectations.append(
                    (
                        control_sample_position,
                        control_vectors[target_control_index],
                        control_labels[target_control_index],
                        f"control point {target_control_index}",
                    )
                )
            for sample_position, expected_k_vector, expected_label, label_path in control_expectations:
                if sample_position >= len(ordered_samples):
                    fail(f"{source_name}.{label_path} sample position is outside dispersion samples")
                sample_index, (_path_s, actual_k_vector, actual_label) = ordered_samples[
                    sample_position
                ]
                for component_index, (actual, expected) in enumerate(
                    zip(actual_k_vector, expected_k_vector)
                ):
                    require_close(
                        actual,
                        expected,
                        f"{source_name}.{label_path}.sample[{sample_index}].k_vector[{component_index}]",
                        absolute_tolerance=1.0e-6,
                    )
                if expected_label and actual_label:
                    require_equal(
                        actual_label,
                        expected_label,
                        f"{source_name}.{label_path}.sample[{sample_index}].label",
                    )

        require_endpoint_match = (
            source_name == "eigen/dispersion/path.json" or closed
        )
        if not require_endpoint_match:
            continue
        if degenerate_path:
            continue
        total_path_s = sum(vector_distance(start, end) for start, end in segment_pairs)
        final_path_s, final_k_vector, _final_label = ordered_samples[-1][1]
        require_close(
            final_path_s,
            total_path_s,
            f"{source_name}.final_path_s_rad_per_m",
            absolute_tolerance=1.0e-6,
        )
        endpoint_k_vector = control_vectors[0] if closed else control_vectors[-1]
        endpoint_label = (
            "closed k-path final sample" if closed else "open k-path final sample"
        )
        for component_index, (actual, expected) in enumerate(
            zip(final_k_vector, endpoint_k_vector)
        ):
            require_close(
                actual,
                expected,
                f"{source_name}.{endpoint_label}.k_vector[{component_index}]",
                absolute_tolerance=1.0e-6,
            )


def validate_production_k_path_samples(
    known_samples: dict[int, tuple[float, tuple[float, float, float], str]],
    *,
    require_production_modal_k_path: bool,
    require_production_gamma_k_path: bool,
) -> None:
    if not require_production_modal_k_path and not require_production_gamma_k_path:
        return
    nonzero_sample_indices = [
        sample_index
        for sample_index, (_path_s, k_vector, _label) in known_samples.items()
        if vector_magnitude(k_vector) > 1.0e-12
    ]
    if require_production_modal_k_path and not nonzero_sample_indices:
        fail(
            "production nonzero-k modal dispersion requires at least one "
            "nonzero k-vector; use --require-production-gamma-k-path for "
            "gamma-equivalent adapter bundles"
        )
    if require_production_gamma_k_path and nonzero_sample_indices:
        fail(
            "production gamma k-path requires all sampled k-vectors to be "
            f"gamma-equivalent zero; nonzero samples={nonzero_sample_indices!r}"
        )


def validate_production_k_path_mode_quality(
    known_mode_summaries: dict[tuple[int, int], dict],
    *,
    require_production_modal_k_path: bool,
    require_production_gamma_k_path: bool,
) -> None:
    if not require_production_modal_k_path and not require_production_gamma_k_path:
        return
    for (sample_index, raw_mode_index), mode in sorted(known_mode_summaries.items()):
        mode_name = f"spectrum.samples[{sample_index}].modes[{raw_mode_index}]"
        residual_relative_l2 = require_finite_number(
            mode.get("residual_relative_l2"),
            f"{mode_name}.residual_relative_l2",
        )
        if residual_relative_l2 > PRODUCTION_K_PATH_MAX_RESIDUAL_RELATIVE_L2:
            fail(
                f"{mode_name}.residual_relative_l2 exceeds production k-path "
                f"tolerance: got {residual_relative_l2!r}, "
                f"expected <= {PRODUCTION_K_PATH_MAX_RESIDUAL_RELATIVE_L2!r}"
            )
        tangent_leakage_max_abs = require_finite_number(
            mode.get("tangent_leakage_max_abs"),
            f"{mode_name}.tangent_leakage_max_abs",
        )
        if tangent_leakage_max_abs > PRODUCTION_K_PATH_MAX_TANGENT_LEAKAGE_ABS:
            fail(
                f"{mode_name}.tangent_leakage_max_abs exceeds production k-path "
                f"tolerance: got {tangent_leakage_max_abs!r}, "
                f"expected <= {PRODUCTION_K_PATH_MAX_TANGENT_LEAKAGE_ABS!r}"
            )


def validate_production_k_path_solver_subwindows(
    diagnostics: dict,
    *,
    require_production_modal_k_path: bool,
    require_production_gamma_k_path: bool,
) -> None:
    if not require_production_modal_k_path and not require_production_gamma_k_path:
        return
    subwindows = require_object_list(
        diagnostics.get("subwindows"),
        "solver_diagnostics.subwindows",
    )
    for position, subwindow in enumerate(subwindows):
        name = f"solver_diagnostics.subwindows[{position}]"
        accepted_modes = require_non_negative_int(
            subwindow.get("accepted_modes"),
            f"{name}.accepted_modes",
        )
        if accepted_modes <= 0:
            fail(f"{name}.accepted_modes must be positive for production k-path gates")
        residual = require_finite_number(subwindow.get("residual_max"), f"{name}.residual_max")
        if residual > PRODUCTION_K_PATH_MAX_RESIDUAL_RELATIVE_L2:
            fail(
                f"{name}.residual_max exceeds production k-path tolerance: "
                f"got {residual!r}, "
                f"expected <= {PRODUCTION_K_PATH_MAX_RESIDUAL_RELATIVE_L2!r}"
            )


def validate_assignment_ambiguity_metric(diagnostics: dict, prefix: str) -> None:
    metric_fields = (
        "ambiguous_assignment_count",
        "ambiguous_assignment_count_available",
        "ambiguous_assignment_count_unavailable_reason",
    )
    if not any(field in diagnostics for field in metric_fields):
        return
    available = diagnostics.get("ambiguous_assignment_count_available")
    if not isinstance(available, bool):
        fail(f"{prefix}.ambiguous_assignment_count_available must be boolean")
    count = diagnostics.get("ambiguous_assignment_count")
    reason = diagnostics.get("ambiguous_assignment_count_unavailable_reason")
    if available:
        require_non_negative_int(count, f"{prefix}.ambiguous_assignment_count")
        if reason not in (None, ""):
            fail(
                f"{prefix}.ambiguous_assignment_count_unavailable_reason must be "
                "null or empty when the metric is available"
            )
    else:
        if count is not None:
            fail(
                f"{prefix}.ambiguous_assignment_count must be null when unavailable"
            )
        require_non_empty_string(
            reason,
            f"{prefix}.ambiguous_assignment_count_unavailable_reason",
        )


def validate_production_modal_k_path_branch_tracking(
    manifest_diagnostics: dict,
    branches: dict,
    branch_diagnostics: dict,
    tracking_sources_by_mode: dict[tuple[int, int], str],
    overlap_by_mode: dict[tuple[int, int], float],
    *,
    require_production_modal_k_path: bool,
) -> None:
    if not require_production_modal_k_path:
        return
    require_equal(
        manifest_diagnostics.get("modal_overlap_available"),
        True,
        "manifest.diagnostics.modal_overlap_available",
    )
    require_tracking_score_source(
        manifest_diagnostics.get("tracking_score_source"),
        "manifest.diagnostics.tracking_score_source",
        PRODUCTION_MODAL_K_PATH_SUMMARY_TRACKING_SOURCES,
    )
    require_equal(
        branches.get("modal_overlap_available"),
        True,
        "branches.modal_overlap_available",
    )
    require_tracking_score_source(
        branches.get("tracking_score_source"),
        "branches.tracking_score_source",
        PRODUCTION_MODAL_K_PATH_SUMMARY_TRACKING_SOURCES,
    )
    require_tracking_method(
        branches.get("tracking_method"),
        "branches.tracking_method",
        PRODUCTION_MODAL_K_PATH_TRACKING_METHODS,
    )
    overlap_floor = require_finite_number(
        branches.get("overlap_floor"),
        "branches.overlap_floor",
    )
    if overlap_floor < 0.0 or overlap_floor > 1.0:
        fail("branches.overlap_floor must be in [0, 1]")
    require_equal(
        branch_diagnostics.get("modal_overlap_available"),
        True,
        "branches.diagnostics.modal_overlap_available",
    )
    require_tracking_score_source(
        branch_diagnostics.get("tracking_score_source"),
        "branches.diagnostics.tracking_score_source",
        PRODUCTION_MODAL_K_PATH_SUMMARY_TRACKING_SOURCES,
    )
    min_overlap = require_finite_number(
        branch_diagnostics.get("min_overlap"),
        "branches.diagnostics.min_overlap",
    )
    if min_overlap < overlap_floor:
        fail(
            "branches.diagnostics.min_overlap is below branches.overlap_floor: "
            f"got {min_overlap!r}, expected >= {overlap_floor!r}"
        )
    fallback_modes = sorted(
        mode_key
        for mode_key, source in tracking_sources_by_mode.items()
        if source == "frequency_score_fallback"
    )
    if fallback_modes:
        fail(
            "production modal k-path requires modal-overlap branch tracking; "
            f"frequency fallback modes={fallback_modes!r}"
        )
    if "modal_overlap_weighted_score" not in set(tracking_sources_by_mode.values()):
        fail("production modal k-path requires modal-overlap branch tracking")
    modal_overlap_values = [
        overlap
        for mode_key, overlap in overlap_by_mode.items()
        if tracking_sources_by_mode.get(mode_key) == "modal_overlap_weighted_score"
    ]
    if not modal_overlap_values:
        fail("production modal k-path requires modal-overlap branch tracking")
    require_close(
        min_overlap,
        min(modal_overlap_values),
        "branches.diagnostics.min_overlap",
        absolute_tolerance=1.0e-12,
    )
    median_overlap = require_finite_number(
        branch_diagnostics.get("median_overlap"),
        "branches.diagnostics.median_overlap",
    )
    if median_overlap < 0.0 or median_overlap > 1.0:
        fail("branches.diagnostics.median_overlap must be in [0, 1]")
    require_close(
        median_overlap,
        median(modal_overlap_values),
        "branches.diagnostics.median_overlap",
        absolute_tolerance=1.0e-12,
    )
    low_overlap_modes = sorted(
        (mode_key, overlap)
        for mode_key, overlap in overlap_by_mode.items()
        if tracking_sources_by_mode.get(mode_key) == "modal_overlap_weighted_score"
        and overlap < overlap_floor
    )
    if low_overlap_modes:
        fail(
            "production modal k-path overlap is below branches.overlap_floor: "
            f"{low_overlap_modes!r}"
        )


def require_vector3(value: object, name: str) -> tuple[float, float, float]:
    if not isinstance(value, list) or len(value) != 3:
        fail(f"{name} must be a length-3 array")
    return tuple(
        require_finite_number(component, f"{name}[{component_index}]")
        for component_index, component in enumerate(value)
    )


def require_csv_finite_number(row: dict[str, str], column: str, row_name: str) -> float:
    try:
        return require_finite_number(float(row[column]), f"{row_name}.{column}")
    except KeyError:
        fail(f"{row_name} missing column {column!r}")
    except ValueError:
        fail(f"{row_name}.{column} must be a finite number")


def require_csv_non_negative_int(row: dict[str, str], column: str, row_name: str) -> int:
    try:
        value = int(row[column])
    except KeyError:
        fail(f"{row_name} missing column {column!r}")
    except ValueError:
        fail(f"{row_name}.{column} must be a non-negative integer")
    return require_non_negative_int(value, f"{row_name}.{column}")


def validate_exchange_only_analytic_dispersion(
    root: Path,
    known_modes: dict[tuple[int, int], tuple[float, float, float, float]],
    known_samples: dict[int, tuple[float, tuple[float, float, float], str]],
    branch_ids_by_mode: dict[tuple[int, int], int],
    bundle_reader: ArtifactBundleReader | None = None,
) -> None:
    metadata_path = root / "metadata.json"
    require_file(metadata_path, bundle_reader)
    metadata = load_json(metadata_path, bundle_reader)
    plan = metadata.get("execution_plan", {}).get("backend_plan")
    if not isinstance(plan, dict):
        fail("metadata.execution_plan.backend_plan is required for exchange-only analytic dispersion")
    require_equal(
        plan.get("enable_exchange"),
        True,
        "metadata.execution_plan.backend_plan.enable_exchange",
    )
    require_equal(
        plan.get("enable_demag"),
        False,
        "metadata.execution_plan.backend_plan.enable_demag",
    )
    operator = plan.get("operator")
    if not isinstance(operator, dict):
        fail("metadata.execution_plan.backend_plan.operator must be an object")
    require_equal(
        operator.get("include_demag"),
        False,
        "metadata.execution_plan.backend_plan.operator.include_demag",
    )
    material = plan.get("material")
    if not isinstance(material, dict):
        fail("metadata.execution_plan.backend_plan.material must be an object")
    exchange_stiffness = require_finite_number(
        material.get("exchange_stiffness"),
        "metadata.execution_plan.backend_plan.material.exchange_stiffness",
    )
    saturation_magnetisation = require_finite_number(
        material.get("saturation_magnetisation"),
        "metadata.execution_plan.backend_plan.material.saturation_magnetisation",
    )
    if exchange_stiffness <= 0.0:
        fail("metadata.execution_plan.backend_plan.material.exchange_stiffness must be positive")
    if saturation_magnetisation <= 0.0:
        fail("metadata.execution_plan.backend_plan.material.saturation_magnetisation must be positive")
    gamma0 = require_finite_number(
        plan.get("gyromagnetic_ratio"),
        "metadata.execution_plan.backend_plan.gyromagnetic_ratio",
    )
    if gamma0 <= 0.0:
        fail("metadata.execution_plan.backend_plan.gyromagnetic_ratio must be positive")
    external_field = require_vector3(
        plan.get("external_field"),
        "metadata.execution_plan.backend_plan.external_field",
    )
    h0 = vector_magnitude(external_field)
    if h0 <= 0.0:
        fail("metadata.execution_plan.backend_plan.external_field must be nonzero")

    modes_by_branch: dict[int, list[tuple[int, float]]] = {}
    for mode_key, branch_id in branch_ids_by_mode.items():
        if mode_key not in known_modes:
            continue
        sample_index, _raw_mode_index = mode_key
        if sample_index not in known_samples:
            continue
        frequency_hz, _frequency_real_hz, _frequency_imag_hz, _omega = known_modes[mode_key]
        modes_by_branch.setdefault(branch_id, []).append((sample_index, frequency_hz))

    best_branch_error: float | None = None
    best_branch_id: int | None = None
    for branch_id, branch_modes in modes_by_branch.items():
        if len(branch_modes) < 3:
            continue
        branch_errors: list[float] = []
        for sample_index, frequency_hz in branch_modes:
            _path_s, k_vector, _label = known_samples[sample_index]
            k_norm = vector_magnitude(k_vector)
            exchange_field = (
                2.0 * exchange_stiffness * k_norm * k_norm
                / (MU0 * saturation_magnetisation)
            )
            expected_hz = gamma0 * (h0 + exchange_field) / TWO_PI
            branch_errors.append(abs(frequency_hz - expected_hz) / max(abs(expected_hz), 1.0))
        branch_error = max(branch_errors)
        if best_branch_error is None or branch_error < best_branch_error:
            best_branch_error = branch_error
            best_branch_id = branch_id

    if best_branch_error is None or best_branch_id is None:
        fail("exchange-only analytic dispersion requires a branch with at least 3 points")
    if best_branch_error > 0.25:
        fail(
            "exchange-only analytic dispersion max relative error is too large "
            f"for branch {best_branch_id}: got {best_branch_error:.6g}, expected <= 0.25"
        )


def validate_k0_kittel_summary_artifacts(
    root: Path,
    tolerance: float,
    *,
    require_demag: bool = False,
    bundle_reader: ArtifactBundleReader | None = None,
) -> None:
    summary_path = root / "validation/kittel_k0_pbc/summary.v1.json"
    summary_exists = (
        bundle_reader.has_member("validation/kittel_k0_pbc/summary.v1.json")
        if bundle_reader is not None
        else summary_path.exists()
    )
    if not summary_exists:
        return
    points_path = root / "validation/kittel_k0_pbc/points.v1.csv"
    require_file(points_path, bundle_reader)
    summary = load_json(summary_path, bundle_reader)
    summary_name = "validation/kittel_k0_pbc/summary.v1.json"
    require_equal(
        summary.get("schema_version"),
        "frequency_domain_kittel_k0_validation.v1",
        f"{summary_name}.schema_version",
    )
    require_equal(summary.get("status"), "passed", f"{summary_name}.status")
    if require_demag:
        require_equal(summary.get("case_id"), "K0-3", f"{summary_name}.case_id")
        require_equal(
            summary.get("model"),
            "thin_film_in_plane",
            f"{summary_name}.model",
        )
        demag_kind = require_non_empty_string(summary.get("demag_kind"), f"{summary_name}.demag_kind")
        if demag_kind not in {"synthetic_demag_factor", "periodic_airbox_k0"}:
            fail(f"{summary_name}.demag_kind is invalid for K0-3 demag validation")
        demag = summary.get("demag")
        if not isinstance(demag, dict):
            fail(f"{summary_name}.demag must be an object for K0-3 demag validation")
        require_equal(demag.get("kind"), demag_kind, f"{summary_name}.demag.kind")
        effective_magnetisation = require_finite_number(
            demag.get("effective_magnetisation_A_per_m"),
            f"{summary_name}.demag.effective_magnetisation_A_per_m",
        )
        if effective_magnetisation <= 0.0:
            fail(f"{summary_name}.demag.effective_magnetisation_A_per_m must be positive")
        if demag_kind == "periodic_airbox_k0":
            eigen_summary = load_json(
                root / "eigen/metadata/eigen_summary.json", bundle_reader
            )
            equilibrium_source = eigen_summary.get("equilibrium_source")
            if not isinstance(equilibrium_source, dict):
                fail(
                    "eigen_summary.equilibrium_source must be an object with "
                    "kind=relaxed_initial_state"
                )
            require_equal(
                equilibrium_source.get("kind"),
                "relaxed_initial_state",
                "eigen_summary.equilibrium_source.kind",
            )
            relaxation_steps = require_non_negative_int(
                eigen_summary.get("relaxation_steps"),
                "eigen_summary.relaxation_steps",
            )
            handoff = equilibrium_source.get("handoff")
            if relaxation_steps <= 0 and handoff != "stage_continuation":
                fail(
                    "eigen_summary.relaxation_steps must be positive for periodic_airbox_k0 "
                    "unless eigen_summary.equilibrium_source.handoff=stage_continuation"
                )
            solver_diagnostics = load_json(
                root / "eigen/diagnostics/solver.v1.json", bundle_reader
            )
            if solver_diagnostics.get("solver_adapter") not in {
                "k0_poisson_airbox_cpu_full_coupled_slepc",
                "k0_poisson_airbox_cpu_schur_slepc",
                "k0_poisson_airbox_gpu_petsc_slepc",
                "k0_poisson_airbox_gpu_modal_device_krylov",
            }:
                fail(
                    "solver_diagnostics.solver_adapter must be a certified "
                    "CPU or GPU K0 periodic-airbox adapter"
                )
            if solver_diagnostics.get("solver_model") not in {
                "k0_poisson_airbox_cpu_full_coupled_slepc",
                "k0_poisson_airbox_cpu_schur_slepc",
                "k0_poisson_airbox_gpu_petsc_slepc",
                "k0_poisson_airbox_gpu_modal_device_krylov",
            }:
                fail("solver_diagnostics.solver_model is not a certified K0 periodic-airbox model")
            if solver_diagnostics.get("resolved_solver_family") not in {
                "k0_poisson_airbox_full_coupled",
                "k0_poisson_airbox_schur",
                "device_resident_arnoldi_shift_invert",
            }:
                fail("solver_diagnostics.resolved_solver_family is not a certified K0 periodic-airbox family")
            require_equal(
                solver_diagnostics.get("demag_kind"),
                "periodic_airbox_k0",
                "solver_diagnostics.demag_kind",
            )
            assembly_kind = solver_diagnostics.get("assembly_kind")
            if assembly_kind is None:
                sampled = require_object_list(
                    solver_diagnostics.get("sample_solver_diagnostics"),
                    "solver_diagnostics.sample_solver_diagnostics",
                )
                if not sampled:
                    fail("solver_diagnostics.assembly_kind is required")
                sampled_assembly_kinds: list[object] = []
                for sample_position, sample in enumerate(sampled):
                    sample_payload = sample.get("diagnostics")
                    if not isinstance(sample_payload, dict):
                        fail(
                            "solver_diagnostics.sample_solver_diagnostics"
                            f"[{sample_position}].diagnostics must be an object"
                        )
                    sampled_assembly_kinds.append(sample_payload.get("assembly_kind"))
                if any(
                    value != "mfem_weak_form_shared_domain"
                    for value in sampled_assembly_kinds
                ):
                    fail(
                        "every sampled solver diagnostic must use "
                        "assembly_kind=mfem_weak_form_shared_domain"
                    )
            else:
                require_equal(
                    assembly_kind,
                    "mfem_weak_form_shared_domain",
                    "solver_diagnostics.assembly_kind",
                )
            gauge_policy = require_non_empty_string(
                demag.get("gauge_policy"),
                f"{summary_name}.demag.gauge_policy",
            )
            if gauge_policy not in {"none", "mean_zero_augmented"}:
                fail(f"{summary_name}.demag.gauge_policy is invalid")
            phi_dof_count = require_non_negative_int(
                demag.get("phi_dof_count"),
                f"{summary_name}.demag.phi_dof_count",
            )
            if phi_dof_count <= 0:
                fail(f"{summary_name}.demag.phi_dof_count must be positive")
            augmented_phi_dof_count = require_non_negative_int(
                demag.get("augmented_phi_dof_count"),
                f"{summary_name}.demag.augmented_phi_dof_count",
            )
            if gauge_policy == "mean_zero_augmented" and augmented_phi_dof_count <= phi_dof_count:
                fail(
                    f"{summary_name}.demag.augmented_phi_dof_count must exceed "
                    f"{summary_name}.demag.phi_dof_count for mean-zero gauge"
                )
            if gauge_policy == "none" and augmented_phi_dof_count != phi_dof_count:
                fail(
                    f"{summary_name}.demag.augmented_phi_dof_count must equal "
                    f"{summary_name}.demag.phi_dof_count when no gauge is present"
                )
            poisson_residual = require_finite_number(
                demag.get("poisson_constraint_relative_residual"),
                f"{summary_name}.demag.poisson_constraint_relative_residual",
            )
            if poisson_residual < 0.0 or poisson_residual > 1.0e-8:
                fail(
                    f"{summary_name}.demag.poisson_constraint_relative_residual "
                    "must be in [0, 1e-8]"
                )
            magnetic_pair_count = require_non_negative_int(
                demag.get("magnetic_pair_count"),
                f"{summary_name}.demag.magnetic_pair_count",
            )
            airbox_pair_count = require_non_negative_int(
                demag.get("airbox_pair_count"),
                f"{summary_name}.demag.airbox_pair_count",
            )
            if magnetic_pair_count <= 0:
                fail(f"{summary_name}.demag.magnetic_pair_count must be positive")
            if airbox_pair_count <= 0:
                fail(f"{summary_name}.demag.airbox_pair_count must be positive")
            require_equal(
                demag.get("production_periodic_airbox_claim"),
                True,
                f"{summary_name}.demag.production_periodic_airbox_claim",
            )
            validate_k0_kittel_demag_convergence_table(
                root, tolerance, bundle_reader
            )
        else:
            require_equal(
                demag.get("production_periodic_airbox_claim"),
                False,
                f"{summary_name}.demag.production_periodic_airbox_claim",
            )
    boundary_condition = require_non_empty_string(
        summary.get("boundary_condition"),
        f"{summary_name}.boundary_condition",
    )
    if boundary_condition not in {"periodic_k0", "floquet_k0", "gamma_k0"}:
        fail(f"{summary_name}.boundary_condition is invalid")
    k_vector = require_vector3(summary.get("k_vector_rad_per_m"), f"{summary_name}.k_vector_rad_per_m")
    if vector_magnitude(k_vector) > 1.0e-9:
        fail(f"{summary_name}.k_vector_rad_per_m must be zero for k0 Kittel validation")
    sweep_point_count = require_non_negative_int(
        summary.get("sweep_point_count"),
        f"{summary_name}.sweep_point_count",
    )
    if sweep_point_count < 3:
        fail(f"{summary_name}.sweep_point_count must be at least 3")
    max_relative_error = require_finite_number(
        summary.get("max_relative_frequency_error"),
        f"{summary_name}.max_relative_frequency_error",
    )
    median_relative_error = require_finite_number(
        summary.get("median_relative_frequency_error"),
        f"{summary_name}.median_relative_frequency_error",
    )
    if max_relative_error < 0.0:
        fail(f"{summary_name}.max_relative_frequency_error must be non-negative")
    if median_relative_error < 0.0:
        fail(f"{summary_name}.median_relative_frequency_error must be non-negative")
    if max_relative_error > tolerance:
        fail(
            f"{summary_name}.max_relative_frequency_error is too large: "
            f"got {max_relative_error:.6g}, expected <= {tolerance:.6g}"
        )
    if median_relative_error > max_relative_error:
        fail(
            f"{summary_name}.median_relative_frequency_error must be <= "
            f"{summary_name}.max_relative_frequency_error"
        )

    points_raw = _read_artifact_bytes(
        points_path,
        maximum_bytes=MAX_PRIMARY_DISPERSION_CSV_BYTES,
        bundle_reader=bundle_reader,
        name="Kittel validation points CSV",
    )
    try:
        reader = csv.DictReader(points_raw.decode("utf-8").splitlines())
    except UnicodeError as error:
        fail(f"Kittel validation points CSV is not UTF-8: {error}")
    required_columns = {
        "field_index",
        "H0_A_per_m",
        "mu0_H0_T",
        "expected_frequency_hz",
        "eigen_frequency_hz",
        "relative_frequency_error",
        "selected_mode_index",
        "eigenvalue_real",
        "eigenvalue_imag",
        "mode_residual_relative",
        "uniformity_score",
        "branch_overlap_previous",
        "max_m0_dot_delta_m_abs",
        "max_periodic_seam_mismatch",
    }
    missing = required_columns.difference(reader.fieldnames or [])
    if missing:
        fail(f"validation/kittel_k0_pbc/points.v1.csv missing columns: {sorted(missing)!r}")
    if require_demag:
        demag_missing = {"case_id", "demag_kind"}.difference(reader.fieldnames or [])
        if demag_missing:
            fail(
                "validation/kittel_k0_pbc/points.v1.csv missing K0-3 columns: "
                f"{sorted(demag_missing)!r}"
            )
    rows = list(reader)
    if len(rows) != sweep_point_count:
        fail(
            "validation/kittel_k0_pbc/points.v1.csv row count must match "
            f"{summary_name}.sweep_point_count: got {len(rows)}, expected {sweep_point_count}"
        )
    previous_h0: float | None = None
    previous_frequency: float | None = None
    observed_errors: list[float] = []
    for row_index, row in enumerate(rows):
        row_name = f"validation/kittel_k0_pbc/points.v1.csv row {row_index}"
        if require_demag:
            require_equal(row.get("case_id"), "K0-3", f"{row_name}.case_id")
            demag_kind = require_non_empty_string(row.get("demag_kind"), f"{row_name}.demag_kind")
            if demag_kind not in {"synthetic_demag_factor", "periodic_airbox_k0"}:
                fail(f"{row_name}.demag_kind is invalid for K0-3 demag validation")
        field_index = require_csv_non_negative_int(row, "field_index", row_name)
        if field_index != row_index:
            fail(f"{row_name}.field_index: got {field_index}, expected {row_index}")
        require_csv_non_negative_int(row, "selected_mode_index", row_name)
        h0 = require_csv_finite_number(row, "H0_A_per_m", row_name)
        mu0_h0 = require_csv_finite_number(row, "mu0_H0_T", row_name)
        expected_hz = require_csv_finite_number(row, "expected_frequency_hz", row_name)
        eigen_hz = require_csv_finite_number(row, "eigen_frequency_hz", row_name)
        relative_error = require_csv_finite_number(row, "relative_frequency_error", row_name)
        require_csv_finite_number(row, "eigenvalue_real", row_name)
        require_csv_finite_number(row, "eigenvalue_imag", row_name)
        residual = require_csv_finite_number(row, "mode_residual_relative", row_name)
        uniformity = require_csv_finite_number(row, "uniformity_score", row_name)
        overlap = require_csv_finite_number(row, "branch_overlap_previous", row_name)
        tangent_leakage = require_csv_finite_number(row, "max_m0_dot_delta_m_abs", row_name)
        seam_mismatch = require_csv_finite_number(row, "max_periodic_seam_mismatch", row_name)
        if h0 <= 0.0:
            fail(f"{row_name}.H0_A_per_m must be positive")
        if mu0_h0 <= 0.0:
            fail(f"{row_name}.mu0_H0_T must be positive")
        if expected_hz < 0.0 or eigen_hz < 0.0:
            fail(f"{row_name} frequencies must be non-negative")
        if relative_error < 0.0 or relative_error > tolerance:
            fail(f"{row_name}.relative_frequency_error must be in [0, tolerance]")
        if residual < 0.0:
            fail(f"{row_name}.mode_residual_relative must be non-negative")
        if not 0.0 <= uniformity <= 1.0:
            fail(f"{row_name}.uniformity_score must be in [0, 1]")
        if not 0.0 <= overlap <= 1.0:
            fail(f"{row_name}.branch_overlap_previous must be in [0, 1]")
        if tangent_leakage < 0.0:
            fail(f"{row_name}.max_m0_dot_delta_m_abs must be non-negative")
        if seam_mismatch < 0.0:
            fail(f"{row_name}.max_periodic_seam_mismatch must be non-negative")
        if previous_h0 is not None and h0 <= previous_h0:
            fail("validation/kittel_k0_pbc/points.v1.csv H0_A_per_m must be strictly increasing")
        if previous_frequency is not None and eigen_hz <= previous_frequency:
            fail(
                "validation/kittel_k0_pbc/points.v1.csv eigen_frequency_hz "
                "must be strictly increasing"
            )
        previous_h0 = h0
        previous_frequency = eigen_hz
        observed_errors.append(relative_error)
    observed_max_error = max(observed_errors)
    if observed_max_error > max_relative_error:
        fail(
            f"{summary_name}.max_relative_frequency_error must cover points.v1.csv errors: "
            f"got {max_relative_error:.6g}, observed {observed_max_error:.6g}"
        )


def validate_k0_kittel_demag_convergence_table(
    root: Path,
    tolerance: float,
    bundle_reader: ArtifactBundleReader | None = None,
) -> None:
    convergence_path = root / "validation/kittel_k0_pbc/convergence.v1.csv"
    require_file(convergence_path, bundle_reader)
    convergence_raw = _read_artifact_bytes(
        convergence_path,
        maximum_bytes=MAX_PRIMARY_DISPERSION_CSV_BYTES,
        bundle_reader=bundle_reader,
        name="Kittel convergence CSV",
    )
    try:
        reader = csv.DictReader(convergence_raw.decode("utf-8").splitlines())
    except UnicodeError as error:
        fail(f"Kittel convergence CSV is not UTF-8: {error}")
    required_columns = {
        "case_id",
        "demag_kind",
        "mesh_resolution_m",
        "airbox_size_m",
        "phi_dof_count",
        "poisson_residual_relative",
        "relative_kittel_frequency_error",
        "effective_magnetisation_A_per_m",
    }
    missing = required_columns.difference(reader.fieldnames or [])
    if missing:
        fail(f"validation/kittel_k0_pbc/convergence.v1.csv missing columns: {sorted(missing)!r}")
    rows = list(reader)
    if not rows:
        fail("validation/kittel_k0_pbc/convergence.v1.csv must contain at least one row")
    best_error: float | None = None
    for row_index, row in enumerate(rows):
        row_name = f"validation/kittel_k0_pbc/convergence.v1.csv row {row_index}"
        require_equal(row.get("case_id"), "K0-3", f"{row_name}.case_id")
        require_equal(row.get("demag_kind"), "periodic_airbox_k0", f"{row_name}.demag_kind")
        mesh_resolution = require_csv_finite_number(row, "mesh_resolution_m", row_name)
        airbox_size = require_csv_finite_number(row, "airbox_size_m", row_name)
        phi_dof_count = require_csv_non_negative_int(row, "phi_dof_count", row_name)
        poisson_residual = require_csv_finite_number(row, "poisson_residual_relative", row_name)
        relative_error = require_csv_finite_number(row, "relative_kittel_frequency_error", row_name)
        effective_magnetisation = require_csv_finite_number(
            row,
            "effective_magnetisation_A_per_m",
            row_name,
        )
        if mesh_resolution <= 0.0:
            fail(f"{row_name}.mesh_resolution_m must be positive")
        if airbox_size <= 0.0:
            fail(f"{row_name}.airbox_size_m must be positive")
        if phi_dof_count <= 0:
            fail(f"{row_name}.phi_dof_count must be positive")
        if poisson_residual < 0.0 or poisson_residual > 1.0e-8:
            fail(f"{row_name}.poisson_residual_relative must be in [0, 1e-8]")
        if relative_error < 0.0:
            fail(f"{row_name}.relative_kittel_frequency_error must be non-negative")
        if effective_magnetisation <= 0.0:
            fail(f"{row_name}.effective_magnetisation_A_per_m must be positive")
        best_error = relative_error if best_error is None else min(best_error, relative_error)
    if best_error is None or best_error > tolerance:
        fail(
            "validation/kittel_k0_pbc/convergence.v1.csv best "
            f"relative_kittel_frequency_error is too large: got {best_error}, "
            f"expected <= {tolerance:.6g}"
        )


def validate_k0_kittel_field_sweep(
    root: Path,
    known_modes: dict[tuple[int, int], tuple[float, float, float, float]],
    known_samples: dict[int, tuple[float, tuple[float, float, float], str]],
    branch_ids_by_mode: dict[tuple[int, int], int],
    *,
    require_demag: bool = False,
    require_periodic_airbox_demag: bool = False,
    bundle_reader: ArtifactBundleReader | None = None,
) -> None:
    metadata_path = root / "metadata.json"
    require_file(metadata_path, bundle_reader)
    metadata = load_json(metadata_path, bundle_reader)
    plan = metadata.get("execution_plan", {}).get("backend_plan")
    if not isinstance(plan, dict):
        fail("metadata.execution_plan.backend_plan is required for k0 Kittel field sweep")
    validation = plan.get("k0_kittel_validation")
    if not isinstance(validation, dict):
        fail("metadata.execution_plan.backend_plan.k0_kittel_validation is required")
    model = require_non_empty_string(
        validation.get("model"),
        "metadata.execution_plan.backend_plan.k0_kittel_validation.model",
    )
    if model not in {"macrospin_larmor", "thin_film_in_plane"}:
        fail("metadata.execution_plan.backend_plan.k0_kittel_validation.model is invalid")
    if require_demag:
        require_equal(
            validation.get("case_id"),
            "K0-3",
            "metadata.execution_plan.backend_plan.k0_kittel_validation.case_id",
        )
        demag_kind = require_non_empty_string(
            validation.get("demag_kind"),
            "metadata.execution_plan.backend_plan.k0_kittel_validation.demag_kind",
        )
        if demag_kind not in {"synthetic_demag_factor", "periodic_airbox_k0"}:
            fail("metadata.execution_plan.backend_plan.k0_kittel_validation.demag_kind is invalid")
        if require_periodic_airbox_demag:
            require_equal(
                demag_kind,
                "periodic_airbox_k0",
                "metadata.execution_plan.backend_plan.k0_kittel_validation.demag_kind",
            )
        require_equal(
            model,
            "thin_film_in_plane",
            "metadata.execution_plan.backend_plan.k0_kittel_validation.model",
        )
    require_equal(
        validation.get("field_units"),
        "A_per_m",
        "metadata.execution_plan.backend_plan.k0_kittel_validation.field_units",
    )
    gamma0 = require_finite_number(
        plan.get("gyromagnetic_ratio"),
        "metadata.execution_plan.backend_plan.gyromagnetic_ratio",
    )
    if gamma0 <= 0.0:
        fail("metadata.execution_plan.backend_plan.gyromagnetic_ratio must be positive")
    tolerance = require_finite_number(
        validation.get("relative_tolerance", 0.05),
        "metadata.execution_plan.backend_plan.k0_kittel_validation.relative_tolerance",
    )
    if tolerance <= 0.0 or tolerance > 0.25:
        fail(
            "metadata.execution_plan.backend_plan.k0_kittel_validation.relative_tolerance "
            "must be in (0, 0.25]"
        )
    material = plan.get("material")
    if not isinstance(material, dict):
        fail("metadata.execution_plan.backend_plan.material must be an object")
    effective_magnetisation = None
    if model == "thin_film_in_plane":
        effective_magnetisation = require_finite_number(
            material.get("effective_magnetisation", material.get("saturation_magnetisation")),
            "metadata.execution_plan.backend_plan.material.effective_magnetisation",
        )
        if effective_magnetisation <= 0.0:
            fail("metadata.execution_plan.backend_plan.material.effective_magnetisation must be positive")

    sample_specs = require_object_list(
        validation.get("samples"),
        "metadata.execution_plan.backend_plan.k0_kittel_validation.samples",
    )
    if len(sample_specs) < 3:
        fail("k0 Kittel field sweep requires at least 3 field samples")
    expected_by_sample: dict[int, tuple[float, float]] = {}
    for sample_spec in sample_specs:
        sample_index = require_non_negative_int(
            sample_spec.get("sample_index"),
            "k0 Kittel field sweep sample.sample_index",
        )
        bias_field = require_vector3(
            sample_spec.get("bias_field"),
            "k0 Kittel field sweep sample.bias_field",
        )
        field_magnitude = vector_magnitude(bias_field)
        if field_magnitude <= 0.0:
            fail("k0 Kittel field sweep sample.bias_field must be nonzero")
        sample = known_samples.get(sample_index)
        if sample is None:
            fail(f"k0 Kittel field sweep references unknown sample {sample_index}")
        _path_s, k_vector, _label = sample
        if vector_magnitude(k_vector) > 1.0e-9:
            fail("k0 Kittel field sweep requires all spectrum k-vectors to be zero")
        if model == "macrospin_larmor":
            expected_hz = gamma0 * field_magnitude / TWO_PI
        else:
            assert effective_magnetisation is not None
            expected_hz = (
                gamma0
                * math.sqrt(field_magnitude * (field_magnitude + effective_magnetisation))
                / TWO_PI
            )
        expected_by_sample[sample_index] = (field_magnitude, expected_hz)

    modes_by_branch: dict[int, list[tuple[int, float]]] = {}
    for mode_key, branch_id in branch_ids_by_mode.items():
        sample_index, _raw_mode_index = mode_key
        if sample_index not in expected_by_sample or mode_key not in known_modes:
            continue
        frequency_hz, _frequency_real_hz, _frequency_imag_hz, _omega = known_modes[mode_key]
        modes_by_branch.setdefault(branch_id, []).append((sample_index, frequency_hz))

    best_branch_error: float | None = None
    best_branch_id: int | None = None
    for branch_id, branch_modes in modes_by_branch.items():
        covered_samples = {sample_index for sample_index, _frequency in branch_modes}
        if set(expected_by_sample) - covered_samples:
            continue
        branch_errors = []
        branch_points = sorted(
            (
                expected_by_sample[sample_index][0],
                frequency_hz,
                expected_by_sample[sample_index][1],
            )
            for sample_index, frequency_hz in branch_modes
        )
        for _field_magnitude, frequency_hz, expected_hz in branch_points:
            branch_errors.append(abs(frequency_hz - expected_hz) / max(abs(expected_hz), 1.0))
        for left, right in zip(branch_points, branch_points[1:]):
            if right[1] <= left[1]:
                fail("k0 Kittel field sweep branch frequency must increase with bias field")
        branch_error = max(branch_errors)
        if best_branch_error is None or branch_error < best_branch_error:
            best_branch_error = branch_error
            best_branch_id = branch_id

    if best_branch_error is None or best_branch_id is None:
        fail("k0 Kittel field sweep requires one branch covering all field samples")
    if best_branch_error > tolerance:
        fail(
            "k0 Kittel field sweep max relative error is too large "
            f"for branch {best_branch_id}: got {best_branch_error:.6g}, expected <= {tolerance:.6g}"
        )
    validate_k0_kittel_summary_artifacts(
        root,
        tolerance,
        require_demag=require_demag,
        bundle_reader=bundle_reader,
    )


def validate_gpu_modal_k0_kittel_provenance(
    root: Path,
    bundle_reader: ArtifactBundleReader | None = None,
) -> None:
    manifest_path = root / "frequency_domain" / "manifest.v1.json"
    require_file(manifest_path, bundle_reader)
    manifest = load_json(manifest_path, bundle_reader)
    require_equal(
        manifest.get("study_product"),
        "modal_eigen",
        "manifest.study_product",
    )

    requested = manifest.get("requested_execution")
    if not isinstance(requested, dict):
        fail("manifest.requested_execution must be an object for GPU Kittel provenance")
    require_equal(requested.get("backend"), "fem", "manifest.requested_execution.backend")
    require_equal(requested.get("device"), "gpu", "manifest.requested_execution.device")
    require_equal(requested.get("precision"), "double", "manifest.requested_execution.precision")
    require_equal(
        requested.get("solver_family"),
        "modal_eigen",
        "manifest.requested_execution.solver_family",
    )
    require_equal(
        requested.get("include_demag"),
        False,
        "manifest.requested_execution.include_demag",
    )

    resolved = manifest.get("resolved_execution")
    if not isinstance(resolved, dict):
        fail("manifest.resolved_execution must be an object for GPU Kittel provenance")
    require_equal(resolved.get("backend"), "fem", "manifest.resolved_execution.backend")
    require_equal(resolved.get("device"), "gpu", "manifest.resolved_execution.device")
    require_equal(resolved.get("precision"), "double", "manifest.resolved_execution.precision")
    require_equal(
        resolved.get("solve_kind"),
        "modal_eigen",
        "manifest.resolved_execution.solve_kind",
    )
    require_equal(
        resolved.get("native_backend"),
        "native_gpu",
        "manifest.resolved_execution.native_backend",
    )
    require_equal(
        resolved.get("reference_or_production"),
        "production",
        "manifest.resolved_execution.reference_or_production",
    )
    require_equal(
        resolved.get("demag_realization"),
        "none",
        "manifest.resolved_execution.demag_realization",
    )
    solver_algorithm = require_non_empty_string(
        resolved.get("solver_algorithm"),
        "manifest.resolved_execution.solver_algorithm",
    )
    if solver_algorithm not in GPU_MODAL_KITTEL_SOLVER_ALGORITHMS:
        fail(
            "manifest.resolved_execution.solver_algorithm must be a real GPU modal "
            f"Kittel solver, got {solver_algorithm!r}"
        )
    engine = require_non_empty_string(
        resolved.get("engine"),
        "manifest.resolved_execution.engine",
    )
    if "cpu" in engine.lower():
        fail("manifest.resolved_execution.engine must not be a CPU modal engine")
    device_residency = require_non_empty_string(
        resolved.get("device_residency"),
        "manifest.resolved_execution.device_residency",
    )
    if device_residency not in {"device_resident", "gpu_device_resident"}:
        fail("manifest.resolved_execution.device_residency must prove GPU residency")

    capabilities = manifest.get("capabilities")
    if not isinstance(capabilities, dict):
        fail("manifest.capabilities must be an object for GPU Kittel provenance")
    dispersion = capabilities.get("dispersion")
    if not isinstance(dispersion, dict):
        fail("manifest.capabilities.dispersion must be an object for GPU Kittel provenance")
    production_gpu = dispersion.get("production_gpu")
    if not isinstance(production_gpu, dict):
        fail("manifest.capabilities.dispersion.production_gpu must be an object")
    gpu_status = require_non_empty_string(
        production_gpu.get("status"),
        "manifest.capabilities.dispersion.production_gpu.status",
    )
    if gpu_status not in GPU_MODAL_KITTEL_CAPABILITY_STATUSES:
        fail(
            "manifest.capabilities.dispersion.production_gpu.status must indicate "
            f"an executable GPU modal lane, got {gpu_status!r}"
        )

    summary_path = root / "validation/kittel_k0_pbc/summary.v1.json"
    require_file(summary_path, bundle_reader)
    summary = load_json(summary_path, bundle_reader)
    solver = summary.get("solver")
    if not isinstance(solver, dict):
        fail("validation/kittel_k0_pbc/summary.v1.json.solver must be an object")
    require_equal(
        solver.get("backend"),
        "modal_eigen",
        "validation/kittel_k0_pbc/summary.v1.json.solver.backend",
    )
    require_equal(
        solver.get("execution_lane"),
        "production_gpu",
        "validation/kittel_k0_pbc/summary.v1.json.solver.execution_lane",
    )
    summary_algorithm = require_non_empty_string(
        solver.get("solver_algorithm"),
        "validation/kittel_k0_pbc/summary.v1.json.solver.solver_algorithm",
    )
    if summary_algorithm != solver_algorithm:
        fail(
            "validation/kittel_k0_pbc/summary.v1.json.solver.solver_algorithm "
            "must match manifest.resolved_execution.solver_algorithm"
        )


def validate_gpu_modal_k0_periodic_airbox_provenance(
    root: Path,
    bundle_reader: ArtifactBundleReader | None = None,
) -> None:
    manifest = load_json(root / "frequency_domain/manifest.v1.json", bundle_reader)
    requested = manifest.get("requested_execution")
    resolved = manifest.get("resolved_execution")
    if not isinstance(requested, dict) or not isinstance(resolved, dict):
        fail("GPU periodic-airbox provenance requires requested/resolved execution objects")
    require_equal(requested.get("backend"), "fem", "manifest.requested_execution.backend")
    require_equal(requested.get("device"), "gpu", "manifest.requested_execution.device")
    require_equal(requested.get("precision"), "double", "manifest.requested_execution.precision")
    require_equal(requested.get("include_demag"), True, "manifest.requested_execution.include_demag")
    require_equal(resolved.get("backend"), "fem", "manifest.resolved_execution.backend")
    require_equal(resolved.get("device"), "gpu", "manifest.resolved_execution.device")
    require_equal(resolved.get("native_backend"), "native_gpu", "manifest.resolved_execution.native_backend")
    require_equal(
        resolved.get("reference_or_production"),
        "production",
        "manifest.resolved_execution.reference_or_production",
    )
    if resolved.get("solver_algorithm") not in {
        "k0_poisson_airbox_gpu_petsc_slepc",
        "k0_poisson_airbox_gpu_modal_device_krylov",
    }:
        fail("manifest.resolved_execution.solver_algorithm must identify a GPU K0 PETSc/SLEPc adapter")
    require_equal(
        resolved.get("device_residency"),
        "gpu_device_resident",
        "manifest.resolved_execution.device_residency",
    )
    engine = require_non_empty_string(resolved.get("engine"), "manifest.resolved_execution.engine")
    if "cpu" in engine.lower():
        fail("manifest.resolved_execution.engine must not contain a CPU solver for strict GPU K0 demag")

    solver = load_json(root / "eigen/diagnostics/solver.v1.json", bundle_reader)
    if solver.get("solver_adapter") not in {
        "k0_poisson_airbox_gpu_petsc_slepc",
        "k0_poisson_airbox_gpu_modal_device_krylov",
    }:
        fail("solver_diagnostics.solver_adapter must identify a GPU K0 PETSc/SLEPc adapter")
    require_equal(solver.get("execution_lane"), "production_gpu", "solver_diagnostics.execution_lane")
    require_equal(solver.get("demag_kind"), "periodic_airbox_k0", "solver_diagnostics.demag_kind")
    require_equal(solver.get("algebraic_form"), "schur_reduced_descriptor", "solver_diagnostics.algebraic_form")
    require_equal(solver.get("matrix_equation"), "L_eff q = lambda B_qq q; phi(q) = -P^-1 A_phiq q", "solver_diagnostics.matrix_equation")
    require_equal(solver.get("spectral_transform"), "shift_invert", "solver_diagnostics.spectral_transform")
    require_equal(
        solver.get("production_periodic_airbox_claim"),
        True,
        "solver_diagnostics.production_periodic_airbox_claim",
    )
    samples = require_object_list(
        solver.get("sample_solver_diagnostics"),
        "solver_diagnostics.sample_solver_diagnostics",
    )
    if not samples:
        fail("GPU periodic-airbox provenance requires executed per-sample native diagnostics")
    for sample_index, sample in enumerate(samples):
        diagnostics = sample.get("diagnostics")
        if not isinstance(diagnostics, dict):
            fail(f"solver_diagnostics.sample_solver_diagnostics[{sample_index}].diagnostics must be an object")
        prefix = f"solver_diagnostics.sample_solver_diagnostics[{sample_index}].diagnostics"
        if diagnostics.get("solver_adapter") not in {
            "k0_poisson_airbox_gpu_petsc_slepc",
            "k0_poisson_airbox_gpu_modal_device_krylov",
        }:
            fail(f"{prefix}.solver_adapter must identify a GPU K0 PETSc/SLEPc adapter")
        require_equal(diagnostics.get("assembly_kind"), "mfem_weak_form_shared_domain", f"{prefix}.assembly_kind")
        require_equal(diagnostics.get("demag_kind"), "periodic_airbox_k0", f"{prefix}.demag_kind")
        require_equal(diagnostics.get("algebraic_form"), "schur_reduced_descriptor", f"{prefix}.algebraic_form")
        require_equal(diagnostics.get("matrix_equation"), "L_eff q = lambda B_qq q; phi(q) = -P^-1 A_phiq q", f"{prefix}.matrix_equation")
        require_equal(diagnostics.get("spectral_transform"), "shift_invert", f"{prefix}.spectral_transform")
        spectral = diagnostics.get("spectral")
        if isinstance(spectral, dict):
            require_equal(spectral.get("spectral_scalar_mode"), "real_split", f"{prefix}.spectral.spectral_scalar_mode")
        require_equal(diagnostics.get("persistent_solver_context"), True, f"{prefix}.persistent_solver_context")
        require_equal(diagnostics.get("gpu_device_resident_modal_eigensolver"), True, f"{prefix}.gpu_device_resident_modal_eigensolver")
        require_equal(diagnostics.get("scalable_selected_spectrum"), True, f"{prefix}.scalable_selected_spectrum")
        require_equal(diagnostics.get("production_implication"), True, f"{prefix}.production_implication")
        require_equal(diagnostics.get("validation_only"), False, f"{prefix}.validation_only")
        require_equal(diagnostics.get("cpu_fallback"), "disabled", f"{prefix}.cpu_fallback")
        require_equal(diagnostics.get("fallback_used"), False, f"{prefix}.fallback_used")
        require_equal(diagnostics.get("per_iteration_h2d_transfer_count"), 0, f"{prefix}.per_iteration_h2d_transfer_count")
        require_equal(diagnostics.get("per_iteration_d2h_transfer_count"), 0, f"{prefix}.per_iteration_d2h_transfer_count")
        require_equal(diagnostics.get("full_residual_certified"), True, f"{prefix}.full_residual_certified")


def validate_cpu_modal_k0_periodic_airbox_provenance(
    root: Path,
    bundle_reader: ArtifactBundleReader | None = None,
) -> None:
    """Validate a fresh CPU P1 artifact without accepting Kittel metadata."""
    manifest = load_json(root / "frequency_domain/manifest.v1.json", bundle_reader)
    requested = manifest.get("requested_execution")
    resolved = manifest.get("resolved_execution")
    if not isinstance(requested, dict) or not isinstance(resolved, dict):
        fail("CPU periodic-airbox provenance requires requested/resolved execution objects")
    require_equal(requested.get("backend"), "fem", "manifest.requested_execution.backend")
    require_equal(requested.get("device"), "cpu", "manifest.requested_execution.device")
    require_equal(requested.get("precision"), "double", "manifest.requested_execution.precision")
    require_equal(requested.get("include_demag"), True, "manifest.requested_execution.include_demag")
    require_equal(resolved.get("backend"), "fem", "manifest.resolved_execution.backend")
    require_equal(resolved.get("device"), "cpu", "manifest.resolved_execution.device")
    require_equal(resolved.get("native_backend"), "native_cpu", "manifest.resolved_execution.native_backend")
    require_equal(
        resolved.get("reference_or_production"),
        "production",
        "manifest.resolved_execution.reference_or_production",
    )
    if resolved.get("solver_algorithm") not in {
        "k0_poisson_airbox_cpu_full_coupled_slepc",
        "k0_poisson_airbox_cpu_schur_slepc",
    }:
        fail("manifest.resolved_execution.solver_algorithm must identify a CPU K0 PETSc/SLEPc adapter")
    require_equal(
        resolved.get("device_residency"),
        "host",
        "manifest.resolved_execution.device_residency",
    )
    require_equal(resolved.get("fallback_used"), False, "manifest.resolved_execution.fallback_used")
    validation = manifest.get("validation")
    if not isinstance(validation, dict):
        fail("manifest.validation must be an object")
    if validation.get("k0_kittel_validation") is not None:
        fail("production CPU artifact must not carry analytical Kittel validation metadata")

    solver = load_json(root / "eigen/diagnostics/solver.v1.json", bundle_reader)
    if solver.get("solver_adapter") not in {
        "k0_poisson_airbox_cpu_full_coupled_slepc",
        "k0_poisson_airbox_cpu_schur_slepc",
    }:
        fail("solver_diagnostics.solver_adapter must identify a CPU K0 PETSc/SLEPc adapter")
    require_equal(solver.get("execution_lane"), "production_cpu", "solver_diagnostics.execution_lane")
    require_equal(solver.get("demag_kind"), "periodic_airbox_k0", "solver_diagnostics.demag_kind")
    require_equal(solver.get("algebraic_form"), "schur_reduced_descriptor", "solver_diagnostics.algebraic_form")
    require_equal(
        solver.get("matrix_equation"),
        "L_eff q = lambda B_qq q; phi(q) = -P^-1 A_phiq q",
        "solver_diagnostics.matrix_equation",
    )
    require_equal(solver.get("spectral_transform"), "shift_invert", "solver_diagnostics.spectral_transform")
    require_equal(
        solver.get("production_periodic_airbox_claim"),
        True,
        "solver_diagnostics.production_periodic_airbox_claim",
    )
    samples = require_object_list(
        solver.get("sample_solver_diagnostics"),
        "solver_diagnostics.sample_solver_diagnostics",
    )
    if not samples:
        fail("CPU periodic-airbox provenance requires executed per-sample native diagnostics")
    for sample_index, sample in enumerate(samples):
        diagnostics = sample.get("diagnostics")
        if not isinstance(diagnostics, dict):
            fail(f"solver_diagnostics.sample_solver_diagnostics[{sample_index}].diagnostics must be an object")
        prefix = f"solver_diagnostics.sample_solver_diagnostics[{sample_index}].diagnostics"
        if diagnostics.get("solver_adapter") not in {
            "k0_poisson_airbox_cpu_full_coupled_slepc",
            "k0_poisson_airbox_cpu_schur_slepc",
        }:
            fail(f"{prefix}.solver_adapter must identify a CPU K0 PETSc/SLEPc adapter")
        require_equal(diagnostics.get("assembly_kind"), "mfem_weak_form_shared_domain", f"{prefix}.assembly_kind")
        require_equal(diagnostics.get("demag_kind"), "periodic_airbox_k0", f"{prefix}.demag_kind")
        require_equal(diagnostics.get("spectral_transform"), "shift_invert", f"{prefix}.spectral_transform")
        require_equal(diagnostics.get("fallback_used"), False, f"{prefix}.fallback_used")
        require_equal(diagnostics.get("full_residual_certified"), True, f"{prefix}.full_residual_certified")


def validate_k0_periodic_airbox_production_provenance(
    root: Path,
    bundle_reader: ArtifactBundleReader | None = None,
) -> None:
    manifest = load_json(root / "frequency_domain/manifest.v1.json", bundle_reader)
    requested = manifest.get("requested_execution")
    if not isinstance(requested, dict):
        fail("K0 production provenance requires manifest.requested_execution")
    device = requested.get("device")
    if device == "cpu":
        validate_cpu_modal_k0_periodic_airbox_provenance(root, bundle_reader)
    elif device == "gpu":
        validate_gpu_modal_k0_periodic_airbox_provenance(root, bundle_reader)
        validation = manifest.get("validation")
        if not isinstance(validation, dict):
            fail("manifest.validation must be an object for GPU K0 production provenance")
        if validation.get("k0_kittel_validation") is not None:
            fail("production GPU artifact must not carry analytical Kittel validation metadata")
    else:
        fail("K0 production provenance requires requested device cpu or gpu")


def validate_exchange_only_reciprocal_dispersion(
    known_modes: dict[tuple[int, int], tuple[float, float, float, float]],
    known_samples: dict[int, tuple[float, tuple[float, float, float], str]],
    _branch_ids_by_mode: dict[tuple[int, int], int],
) -> None:
    published_modes: list[tuple[tuple[float, float, float], float]] = []
    for mode_key, mode_values in known_modes.items():
        sample_index, _raw_mode_index = mode_key
        sample = known_samples.get(sample_index)
        if sample is None:
            continue
        _path_s, k_vector, _label = sample
        if vector_magnitude(k_vector) == 0.0:
            continue
        frequency_hz, _frequency_real_hz, _frequency_imag_hz, _omega = mode_values
        published_modes.append((k_vector, frequency_hz))

    best_pair_error: float | None = None
    for left_index, (left_k, left_frequency_hz) in enumerate(published_modes):
        for right_k, right_frequency_hz in published_modes[left_index + 1 :]:
            pair_scale = max(vector_magnitude(left_k), vector_magnitude(right_k), 1.0)
            k_sum = tuple(
                left_component + right_component
                for left_component, right_component in zip(left_k, right_k)
            )
            if vector_magnitude(k_sum) > pair_scale * 1.0e-9:
                continue
            relative_error = abs(left_frequency_hz - right_frequency_hz) / max(
                abs(left_frequency_hz),
                abs(right_frequency_hz),
                1.0,
            )
            if best_pair_error is None or relative_error < best_pair_error:
                best_pair_error = relative_error

    if best_pair_error is None:
        fail("exchange-only reciprocal dispersion requires at least one published +k/-k pair")
    if best_pair_error > 1.0e-3:
        fail(
            "exchange-only reciprocal dispersion max relative error is too large "
            f"for the best +k/-k pair: got {best_pair_error:.6g}, expected <= 0.001"
        )


def unit_vector(values: tuple[float, float, float], name: str) -> tuple[float, float, float]:
    magnitude = vector_magnitude(values)
    if magnitude <= 0.0:
        fail(f"{name} must be nonzero")
    return tuple(value / magnitude for value in values)


def vector_dot(
    lhs: tuple[float, float, float],
    rhs: tuple[float, float, float],
) -> float:
    return sum(left * right for left, right in zip(lhs, rhs))


def p00_demag_factor(k_norm: float, film_thickness_m: float) -> float:
    """Stable slab P00; dimensionless argument k*t, with the Kittel limit."""
    if not math.isfinite(k_norm) or k_norm < 0.0:
        raise ValueError("k_norm must be finite and non-negative")
    if not math.isfinite(film_thickness_m) or film_thickness_m <= 0.0:
        raise ValueError("film_thickness_m must be finite and positive")
    kd = k_norm * film_thickness_m
    if not math.isfinite(kd):
        raise ValueError("k*t must be finite")
    if kd < 1.0e-4:
        return kd * (0.5 + kd * (-1.0 / 6.0 + kd * (1.0 / 24.0 + kd * (-1.0 / 120.0 + kd / 720.0))))
    return 1.0 + math.expm1(-kd) / kd


def require_kalinikos_slab_n0_material_and_bias(
    plan: dict, material: dict, magnetization_direction: tuple[float, float, float]
) -> None:
    """Reject physics omitted by the homogeneous, field-aligned slab oracle."""
    bias_direction = unit_vector(require_vector3(plan.get("external_field"), "external_field"), "external_field")
    if vector_dot(bias_direction, magnetization_direction) < 1.0 - 1.0e-6:
        fail("Kalinikos n=0 requires bias aligned with equilibrium magnetization")
    for field in ("interfacial_dmi", "bulk_dmi"):
        value = plan.get(field)
        if value is not None and require_finite_number(value, field) != 0.0:
            fail(f"Kalinikos n=0 does not include {field}")
    for field in ("uniaxial_anisotropy", "uniaxial_anisotropy_k2", "cubic_anisotropy_kc1", "cubic_anisotropy_kc2", "cubic_anisotropy_kc3"):
        value = material.get(field)
        if value is not None and require_finite_number(value, field) != 0.0:
            fail(f"Kalinikos n=0 does not include {field}")
    for field, scalar in (("ms_field", "saturation_magnetisation"), ("a_field", "exchange_stiffness")):
        values = material.get(field)
        if values is not None:
            if not isinstance(values, list) or not values:
                fail(f"Kalinikos n=0 requires a nonempty uniform {field}")
            expected = require_finite_number(material.get(scalar), scalar)
            for value in values:
                if not math.isclose(require_finite_number(value, field), expected, rel_tol=1e-12, abs_tol=0.0):
                    fail(f"Kalinikos n=0 requires uniform {field} matching {scalar}")
    for field in ("ku_field", "ku2_field", "kc1_field", "kc2_field", "kc3_field", "dind_field", "dbulk_field"):
        values = material.get(field)
        if values is not None:
            if not isinstance(values, list) or any(require_finite_number(value, field) != 0.0 for value in values):
                fail(f"Kalinikos n=0 does not include {field}")


def kalinikos_slab_n0_frequency_hz(
    *,
    k_norm: float,
    geometry: str,
    bias_field_a_per_m: float,
    film_thickness_m: float,
    exchange_stiffness_j_per_m: float,
    saturation_magnetisation_a_per_m: float,
    gamma0_rad_s_per_a_m: float,
) -> float:
    exchange_field = (
        2.0
        * exchange_stiffness_j_per_m
        * k_norm
        * k_norm
        / (MU0 * saturation_magnetisation_a_per_m)
    )
    p_factor = p00_demag_factor(k_norm, film_thickness_m)
    common = bias_field_a_per_m + exchange_field
    if geometry == "damon_eshbach":
        factor_a = common + saturation_magnetisation_a_per_m * (1.0 - p_factor)
        factor_b = common + saturation_magnetisation_a_per_m * p_factor
    elif geometry == "backward_volume":
        factor_a = common
        factor_b = common + saturation_magnetisation_a_per_m * (1.0 - p_factor)
    else:
        fail(f"unsupported DE/BV analytic geometry: {geometry!r}")
    if factor_a <= 0.0 or factor_b <= 0.0:
        fail("DE/BV analytic dispersion factors must be positive")
    return gamma0_rad_s_per_a_m * math.sqrt(factor_a * factor_b) / TWO_PI


def require_frequency_window_hz(value: object, name: str) -> tuple[float, float]:
    if isinstance(value, list) and len(value) == 2:
        lower = require_finite_number(value[0], f"{name}[0]")
        upper = require_finite_number(value[1], f"{name}[1]")
    elif isinstance(value, dict):
        lower = require_finite_number(value.get("min"), f"{name}.min")
        upper = require_finite_number(value.get("max"), f"{name}.max")
    else:
        fail(f"{name} must be a two-entry frequency window")
    if lower < 0.0 or upper <= lower:
        fail(f"{name} must be a valid positive frequency window")
    return lower, upper


def canonical_dispersion_validation(value: object, name: str) -> dict[str, object]:
    if not isinstance(value, dict):
        fail(f"{name} must be an object")
    canonical = dict(value)
    lower, upper = require_frequency_window_hz(
        value.get("frequency_window_hz"),
        f"{name}.frequency_window_hz",
    )
    canonical["frequency_window_hz"] = {"min": lower, "max": upper}
    return canonical


def require_int_list(value: object, name: str) -> list[int]:
    if not isinstance(value, list) or any(not isinstance(item, int) for item in value):
        fail(f"{name} must be an integer list")
    return value


def validate_tracking_alias(branches: dict, alias: dict) -> None:
    """Check the common contract; legacy schema/diagnostic envelopes may differ."""
    keys = ["branches", "solver_model"]
    if "tracking_policy_availability" in branches or "tracking_policy_availability" in alias:
        keys.extend(["tracking_method", "overlap_floor", "frequency_window_hz", "tracking_policy_availability"])
    for key in keys:
        require_equal(alias.get(key), branches.get(key), f"branches.json alias {key}")


def validate_tracking_edge_provenance(branches: dict, sample_order: list[int]) -> None:
    """Validate optional assignment evidence without qualifying a subspace as pair overlap."""
    positions = {sample: position for position, sample in enumerate(sample_order)}
    policies = []
    missing = False
    for branch in require_object_list(branches.get("branches"), "branches.branches"):
        branch_id = require_non_negative_int(branch.get("branch_id"), "branch_id")
        points = require_object_list(branch.get("points"), "branch.points")
        by_sample = {require_non_negative_int(point.get("sample_index"), "branch point.sample_index"): point
                     for point in points}
        if len(by_sample) != len(points) and any(point.get("tracking_edge") is not None for point in points):
            fail("tracking_edge branch cannot contain duplicate sample points")
        for point in points:
            edge = point.get("tracking_edge")
            if edge is None:
                missing = True
                continue  # historical artifact: no edge evidence is claimed
            if not isinstance(edge, dict):
                fail("tracking_edge must be an object or null")
            policy = edge.get("policy")
            if not isinstance(policy, dict):
                fail("tracking_edge.policy must be an object")
            method = policy.get("method")
            if method not in {"overlap_greedy", "overlap_hungarian"}:
                fail("tracking_edge.policy.method is unsupported")
            floor = require_finite_number(policy.get("overlap_floor"), "tracking_edge.overlap_floor")
            if not 0 <= floor <= 1:
                fail("tracking_edge.overlap_floor must be in [0, 1]")
            window = policy.get("frequency_window_hz")
            if window is not None and require_finite_number(window, "tracking_edge.frequency_window_hz") <= 0:
                fail("tracking_edge.frequency_window_hz must be positive")
            max_gap = require_non_negative_int(policy.get("max_branch_gap"), "tracking_edge.max_branch_gap")
            policies.append(policy)
            require_equal(edge.get("score_source"), point.get("tracking_score_source"), "tracking_edge.score_source")
            transition = edge.get("transition")
            source = edge.get("score_source")
            sample = require_non_negative_int(point.get("sample_index"), "tracking_edge sample")
            if sample not in positions:
                fail("tracking_edge current sample is unknown")
            gap = require_non_negative_int(edge.get("skipped_sample_count"), "tracking_edge.skipped_sample_count")
            metric = edge.get("metric")
            if metric not in {"consistent_p1_tet4_cartesian_nodal_envelope", "diagonal_nodal_mass",
                              "euclidean", "unavailable"}:
                fail("tracking_edge.metric is unsupported")
            if transition in {"seed", "new_branch"}:
                require_equal(source, "seed" if transition == "seed" else "modal_overlap_unavailable",
                              "tracking_edge seed/restart source")
                if transition == "seed" and positions[sample] != 0:
                    fail("tracking_edge seed must belong to the first sample")
                if transition == "new_branch" and positions[sample] == 0:
                    fail("tracking_edge new_branch cannot be an initial seed")
                if points[0] is not point or edge.get("previous_sample_index") is not None or \
                        edge.get("previous_raw_mode_index") is not None or gap or edge.get("subspace") is not None:
                    fail("tracking_edge seed/restart cannot claim a predecessor or subspace")
                require_equal(metric, "unavailable", "tracking_edge seed metric")
                if point.get("overlap_prev") is not None:
                    fail("tracking_edge seed/restart cannot claim pair overlap")
                continue
            previous = require_non_negative_int(edge.get("previous_sample_index"), "tracking_edge.previous_sample_index")
            previous_raw = require_non_negative_int(edge.get("previous_raw_mode_index"), "tracking_edge.previous_raw_mode_index")
            if previous not in positions or positions[previous] >= positions[sample]:
                fail("tracking_edge predecessor must be an earlier known sample")
            if any(positions[previous] < positions[retained] < positions[sample]
                   for retained in by_sample if retained in positions):
                fail("tracking_edge predecessor cannot skip a retained branch point")
            require_equal(gap, positions[sample] - positions[previous] - 1, "tracking_edge gap")
            if gap > max_gap:
                fail("tracking_edge gap exceeds recorded policy")
            if previous in by_sample:
                require_equal(previous_raw, by_sample[previous].get("raw_mode_index"), "tracking_edge predecessor raw mode")
            # Output selection may omit the predecessor; never invent an endpoint from the retained array.
            subspace = edge.get("subspace")
            if transition == "pair":
                if subspace is not None:
                    fail("tracking_edge pair cannot claim a subspace")
                if source == "frequency_score_fallback":
                    require_equal(metric, "unavailable", "tracking_edge fallback metric")
                    if point.get("overlap_prev") is not None:
                        fail("tracking_edge frequency fallback cannot claim pair overlap")
                elif source in {"modal_overlap_weighted_score", "modal_overlap_unweighted_score"}:
                    expected_metrics = {"consistent_p1_tet4_cartesian_nodal_envelope", "diagonal_nodal_mass"} \
                        if source == "modal_overlap_weighted_score" else {"euclidean"}
                    if metric not in expected_metrics:
                        fail("tracking_edge pair metric disagrees with score source")
                    overlap = require_finite_number(point.get("overlap_prev"), "tracking_edge pair overlap")
                    if not floor <= overlap <= 1:
                        fail("tracking_edge pair overlap violates recorded floor")
                else:
                    fail("tracking_edge pair source is unsupported")
                continue
            if transition not in {"degenerate_to_degenerate", "split_to_degenerate", "degenerate_to_split"}:
                fail("tracking_edge transition is unsupported")
            require_equal(source, "modal_subspace_transport_score", "tracking_edge subspace source")
            if metric == "unavailable" or point.get("overlap_prev") is not None or not isinstance(subspace, dict):
                fail("tracking_edge subspace requires a metric and separate principal-angle evidence")
            rank = require_non_negative_int(subspace.get("rank"), "tracking_edge subspace rank")
            if rank < 2:
                fail("tracking_edge subspace rank must be at least two")
            arrays = {}
            for key in ("branch_ids", "previous_raw_mode_indices", "current_raw_mode_indices"):
                values = subspace.get(key)
                if not isinstance(values, list) or len(values) != rank:
                    fail(f"tracking_edge subspace {key} must match rank")
                arrays[key] = [require_non_negative_int(value, key) for value in values]
                if len(set(arrays[key])) != rank:
                    fail(f"tracking_edge subspace {key} must be unique")
            if branch_id not in arrays["branch_ids"]:
                fail("tracking_edge subspace does not contain current branch")
            slot = arrays["branch_ids"].index(branch_id)
            require_equal(arrays["previous_raw_mode_indices"][slot], previous_raw, "tracking_edge subspace predecessor raw mode")
            if point.get("raw_mode_index") not in arrays["current_raw_mode_indices"]:
                fail("tracking_edge subspace does not contain current raw mode")
            cosines = subspace.get("principal_cosines")
            if not isinstance(cosines, list) or len(cosines) != rank:
                fail("tracking_edge principal cosines must match rank")
            cosines = [require_finite_number(value, "tracking_edge principal cosine") for value in cosines]
            if any(not 0 <= value <= 1 for value in cosines):
                fail("tracking_edge principal cosines must be in [0, 1]")
            minimum = require_finite_number(subspace.get("principal_minimum"), "tracking_edge principal minimum")
            require_close(minimum, min(cosines), "tracking_edge principal minimum", absolute_tolerance=1e-12)
            if minimum < floor:
                fail("tracking_edge principal minimum violates recorded floor")
            for key in ("previous_cluster", "current_cluster"):
                require_non_negative_int(subspace.get(key), key)
    availability = branches.get("tracking_policy_availability")
    if policies and availability is None:
        fail("tracking_edge evidence requires tracking_policy_availability")
    if availability is not None:
        complete = bool(policies) and not missing and all(policy == policies[0] for policy in policies)
        require_equal(availability, "complete" if complete else "missing_or_mixed", "tracking policy availability")
        for key in ("tracking_method", "overlap_floor", "frequency_window_hz"):
            policy_key = "method" if key == "tracking_method" else key
            require_equal(branches.get(key), policies[0].get(policy_key) if complete else None, key)


def require_branch_id(value: object, name: str) -> int:
    if isinstance(value, int) and value >= 0:
        return value
    if isinstance(value, str):
        text = value.strip()
        if text.startswith("branch_"):
            suffix = text[len("branch_") :]
            if suffix.isdigit():
                return int(suffix)
        if text.isdigit():
            return int(text)
    fail(f"{name} must be a non-negative branch id or branch_N label")


def validate_low_k_de_bv_analytic_dispersion(
    root: Path,
    known_modes: dict[tuple[int, int], tuple[float, float, float, float]],
    known_samples: dict[int, tuple[float, tuple[float, float, float], str]],
    branch_ids_by_mode: dict[tuple[int, int], int],
    dispersion_rows_by_mode: dict[tuple[int, int], dict[str, str]],
    bundle_reader: ArtifactBundleReader | None = None,
) -> None:
    metadata_path = root / "metadata.json"
    require_file(metadata_path, bundle_reader)
    metadata = load_json(metadata_path, bundle_reader)
    plan = metadata.get("execution_plan", {}).get("backend_plan")
    if not isinstance(plan, dict):
        fail("metadata.execution_plan.backend_plan is required for DE/BV analytic dispersion")
    validation = plan.get("dispersion_validation")
    if not isinstance(validation, dict):
        fail("metadata.execution_plan.backend_plan.dispersion_validation must be an object")
    manifest = load_json(root / "frequency_domain/manifest.v1.json", bundle_reader)
    manifest_validation = manifest.get("validation", {}).get("dispersion_validation")
    if not isinstance(manifest_validation, dict):
        fail("manifest.validation.dispersion_validation must be an object")
    manifest_validation_block = manifest.get("validation")
    if not isinstance(manifest_validation_block, dict):
        fail("manifest.validation must be an object")
    frequency_source = manifest_validation_block.get("dispersion_frequency_source")
    if frequency_source not in (
        "analytic_reference_model",
        "numeric_modal_solver_with_analytic_comparison",
    ):
        fail(
            "manifest.validation.dispersion_frequency_source must distinguish "
            "analytic_reference_model from numeric_modal_solver_with_analytic_comparison"
        )
    dynamic_demag_source = manifest_validation_block.get("dynamic_demag_operator_source")
    if not isinstance(dynamic_demag_source, str) or not dynamic_demag_source.strip():
        fail("manifest.validation.dynamic_demag_operator_source must be a non-empty string")
    reference_model = manifest_validation_block.get("dispersion_reference_model")
    if frequency_source == "analytic_reference_model":
        require_equal(
            reference_model,
            "kalinikos_slab_n0",
            "manifest.validation.dispersion_reference_model",
        )
        require_equal(
            dynamic_demag_source,
            "analytic_thin_film_de_bv_reference_not_fem_demag_k",
            "manifest.validation.dynamic_demag_operator_source",
        )
    else:
        require_equal(reference_model, "kalinikos_slab_n0", "manifest.validation.dispersion_reference_model")
        require_equal(dynamic_demag_source, "numeric_modal_solver", "manifest.validation.dynamic_demag_operator_source")
    require_equal(
        canonical_dispersion_validation(
            manifest_validation,
            "manifest.validation.dispersion_validation",
        ),
        canonical_dispersion_validation(
            validation,
            "metadata.execution_plan.backend_plan.dispersion_validation",
        ),
        "manifest.validation.dispersion_validation",
    )
    require_equal(
        validation.get("kind"),
        "thin_film_de_bv_low_k",
        "metadata.execution_plan.backend_plan.dispersion_validation.kind",
    )
    require_equal(
        validation.get("analytic_model"),
        "kalinikos_slab_n0",
        "metadata.execution_plan.backend_plan.dispersion_validation.analytic_model",
    )
    frequency_window_hz = require_frequency_window_hz(
        validation.get("frequency_window_hz"),
        "metadata.execution_plan.backend_plan.dispersion_validation.frequency_window_hz",
    )
    max_k = require_finite_number(
        validation.get("max_k_rad_per_m"),
        "metadata.execution_plan.backend_plan.dispersion_validation.max_k_rad_per_m",
    )
    if max_k <= 0.0:
        fail("DE/BV low-k analytic dispersion max_k_rad_per_m must be positive")
    film_thickness = require_finite_number(
        validation.get("film_thickness_m"),
        "metadata.execution_plan.backend_plan.dispersion_validation.film_thickness_m",
    )
    if film_thickness <= 0.0:
        fail("DE/BV low-k analytic dispersion film_thickness_m must be positive")
    max_relative_error = validation.get("max_relative_error")
    if max_relative_error is None:
        max_relative_error = 0.10
    max_relative_error = require_finite_number(
        max_relative_error,
        "metadata.execution_plan.backend_plan.dispersion_validation.max_relative_error",
    )
    if max_relative_error <= 0.0 or max_relative_error > 0.25:
        fail("DE/BV low-k analytic dispersion max_relative_error must be in (0, 0.25]")

    material = plan.get("material")
    if not isinstance(material, dict):
        fail("metadata.execution_plan.backend_plan.material must be an object")
    exchange_stiffness = require_finite_number(
        material.get("exchange_stiffness"),
        "metadata.execution_plan.backend_plan.material.exchange_stiffness",
    )
    saturation_magnetisation = require_finite_number(
        material.get("saturation_magnetisation"),
        "metadata.execution_plan.backend_plan.material.saturation_magnetisation",
    )
    if exchange_stiffness <= 0.0:
        fail("metadata.execution_plan.backend_plan.material.exchange_stiffness must be positive")
    if saturation_magnetisation <= 0.0:
        fail("metadata.execution_plan.backend_plan.material.saturation_magnetisation must be positive")
    gamma0 = require_finite_number(
        plan.get("gyromagnetic_ratio"),
        "metadata.execution_plan.backend_plan.gyromagnetic_ratio",
    )
    if gamma0 <= 0.0:
        fail("metadata.execution_plan.backend_plan.gyromagnetic_ratio must be positive")
    bias_field = vector_magnitude(
        require_vector3(
            plan.get("external_field"),
            "metadata.execution_plan.backend_plan.external_field",
        )
    )
    if bias_field <= 0.0:
        fail("metadata.execution_plan.backend_plan.external_field must be nonzero")
    magnetization_direction = unit_vector(
        require_vector3(
            validation.get("equilibrium_magnetization"),
            "metadata.execution_plan.backend_plan.dispersion_validation.equilibrium_magnetization",
        ),
        "metadata.execution_plan.backend_plan.dispersion_validation.equilibrium_magnetization",
    )
    film_normal = unit_vector(
        require_vector3(
            validation.get("film_normal"),
            "metadata.execution_plan.backend_plan.dispersion_validation.film_normal",
        ),
        "metadata.execution_plan.backend_plan.dispersion_validation.film_normal",
    )
    if abs(vector_dot(magnetization_direction, film_normal)) > 1.0e-6:
        fail("DE/BV low-k analytic dispersion requires in-plane equilibrium magnetization")
    require_kalinikos_slab_n0_material_and_bias(plan, material, magnetization_direction)

    scenarios = require_object_list(
        validation.get("scenarios"),
        "metadata.execution_plan.backend_plan.dispersion_validation.scenarios",
    )
    seen_geometries: set[str] = set()
    for scenario_index, scenario in enumerate(scenarios):
        raw_geometry = require_non_empty_string(
            scenario.get("geometry"),
            f"dispersion_validation.scenarios[{scenario_index}].geometry",
        )
        geometry_aliases = {
            "de": "damon_eshbach",
            "damon_eshbach": "damon_eshbach",
            "damon-eshbach": "damon_eshbach",
            "bv": "backward_volume",
            "backward_volume": "backward_volume",
            "backward-volume": "backward_volume",
        }
        geometry = geometry_aliases.get(raw_geometry.lower())
        if geometry is None:
            fail(f"dispersion_validation.scenarios[{scenario_index}].geometry is invalid")
        seen_geometries.add(geometry)
        branch_id = require_branch_id(
            scenario.get("branch_id"),
            f"dispersion_validation.scenarios[{scenario_index}].branch_id",
        )
        sample_indices = require_int_list(
            scenario.get("sample_indices"),
            f"dispersion_validation.scenarios[{scenario_index}].sample_indices",
        )
        if len(sample_indices) < 3:
            fail(f"DE/BV scenario {geometry} requires at least three samples")
        branch_errors: list[float] = []
        nonzero_samples = 0
        frequency_points: list[tuple[float, float, float, int]] = []
        for sample_index in sample_indices:
            if sample_index not in known_samples:
                fail(f"DE/BV scenario {geometry} references unknown sample_index {sample_index}")
            _path_s, k_vector, _label = known_samples[sample_index]
            k_norm = vector_magnitude(k_vector)
            if k_norm > max_k * (1.0 + 1.0e-12):
                fail(
                    f"DE/BV scenario {geometry} sample_index {sample_index} exceeds low-k range: "
                    f"{k_norm!r} > {max_k!r}"
                )
            if k_norm > 0.0:
                nonzero_samples += 1
                k_direction = unit_vector(k_vector, f"sample {sample_index} k_vector")
                if abs(vector_dot(k_direction, film_normal)) > 1.0e-6:
                    fail(f"DE/BV scenario {geometry} sample_index {sample_index} k is not in-plane")
                projection = abs(vector_dot(k_direction, magnetization_direction))
                if geometry == "backward_volume" and abs(projection - 1.0) > 1.0e-6:
                    fail(
                        f"DE/BV scenario {geometry} sample_index {sample_index} "
                        "k must be parallel to equilibrium magnetization"
                    )
                if geometry == "damon_eshbach" and projection > 1.0e-6:
                    fail(
                        f"DE/BV scenario {geometry} sample_index {sample_index} "
                        "k must be perpendicular to equilibrium magnetization"
                    )
            matching_mode_entries = [
                (mode_key, mode_values[0])
                for mode_key, mode_values in known_modes.items()
                if mode_key[0] == sample_index and branch_ids_by_mode.get(mode_key) == branch_id
            ]
            if len(matching_mode_entries) != 1:
                fail(
                    f"DE/BV scenario {geometry} requires exactly one published mode "
                    f"for sample_index {sample_index}, branch_id {branch_id}"
                )
            mode_key, frequency_hz = matching_mode_entries[0]
            if frequency_hz < frequency_window_hz[0] or frequency_hz > frequency_window_hz[1]:
                fail(
                    f"DE/BV scenario {geometry} frequency for sample_index {sample_index} "
                    "is outside the requested low-GHz window"
                )
            expected_hz = kalinikos_slab_n0_frequency_hz(
                k_norm=k_norm,
                geometry=geometry,
                bias_field_a_per_m=bias_field,
                film_thickness_m=film_thickness,
                exchange_stiffness_j_per_m=exchange_stiffness,
                saturation_magnetisation_a_per_m=saturation_magnetisation,
                gamma0_rad_s_per_a_m=gamma0,
            )
            relative_error = abs(frequency_hz - expected_hz) / max(abs(expected_hz), 1.0)
            branch_errors.append(relative_error)
            frequency_points.append((k_norm, frequency_hz, expected_hz, sample_index))
            row = dispersion_rows_by_mode.get(mode_key)
            if row is None:
                fail(
                    f"DE/BV scenario {geometry} requires a dispersion.csv row "
                    f"for sample_index {sample_index}, raw_mode_index {mode_key[1]}"
                )
            row_geometry = require_non_empty_string(
                row.get("validation_geometry"),
                f"dispersion row for sample {sample_index}.validation_geometry",
            )
            if row_geometry != geometry:
                fail(
                    f"dispersion row for sample_index {sample_index} has "
                    f"validation_geometry={row_geometry!r}, expected {geometry!r}"
                )
            row_analytic = require_finite_number(
                float(require_non_empty_string(
                    row.get("analytic_frequency_hz"),
                    f"dispersion row for sample {sample_index}.analytic_frequency_hz",
                )),
                f"dispersion row for sample {sample_index}.analytic_frequency_hz",
            )
            require_close(
                row_analytic,
                expected_hz,
                f"dispersion row for sample {sample_index}.analytic_frequency_hz",
                relative_tolerance=1.0e-12,
                absolute_tolerance=1.0e-6,
            )
            row_relative_error = require_finite_number(
                float(require_non_empty_string(
                    row.get("relative_error"),
                    f"dispersion row for sample {sample_index}.relative_error",
                )),
                f"dispersion row for sample {sample_index}.relative_error",
            )
            require_close(
                row_relative_error,
                relative_error,
                f"dispersion row for sample {sample_index}.relative_error",
                absolute_tolerance=1.0e-12,
            )
        if nonzero_samples < 2:
            fail(f"DE/BV scenario {geometry} requires at least two nonzero k samples")
        frequency_points.sort(key=lambda point: (point[0], point[3]))
        for left, right in zip(frequency_points, frequency_points[1:]):
            expected_delta = right[2] - left[2]
            observed_delta = right[1] - left[1]
            continuity_error = abs(observed_delta - expected_delta) / max(
                abs(left[2]), abs(right[2]), 1.0
            )
            if continuity_error > max_relative_error:
                fail(
                    f"DE/BV low-k frequency continuity error is too large for {geometry} "
                    f"between sample_index {left[3]} and {right[3]}: "
                    f"got {continuity_error:.6g}, expected <= {max_relative_error:.6g}"
                )
        branch_error = max(branch_errors)
        if branch_error > max_relative_error:
            fail(
                f"DE/BV low-k analytic dispersion max relative error is too large "
                f"for {geometry}: got {branch_error:.6g}, expected <= {max_relative_error:.6g}"
            )
    if seen_geometries != {"damon_eshbach", "backward_volume"}:
        fail("DE/BV low-k analytic dispersion requires both Damon-Eshbach and backward-volume scenarios")


def validate_dispersion(
    root: Path,
    known_modes: dict[tuple[int, int], tuple[float, float, float, float]],
    known_mode_summaries: dict[tuple[int, int], dict],
    known_samples: dict[int, tuple[float, tuple[float, float, float], str]],
    sample_ids_by_index: dict[int, str],
    branch_ids_by_mode: dict[tuple[int, int], int],
    tracking_sources_by_mode: dict[tuple[int, int], str],
    overlap_by_mode: dict[tuple[int, int], float],
    *,
    require_stable_ids: bool,
    bundle_reader: ArtifactBundleReader | None = None,
) -> dict[tuple[int, int], dict[str, str]]:
    path = root / "eigen/dispersion.csv"
    require_file(path, bundle_reader)
    raw = _read_artifact_bytes(
        path,
        maximum_bytes=MAX_PRIMARY_DISPERSION_CSV_BYTES,
        bundle_reader=bundle_reader,
        name="eigen/dispersion.csv",
    )
    try:
        reader = csv.DictReader(raw.decode("utf-8").splitlines())
    except UnicodeError as error:
        fail(f"eigen/dispersion.csv is not UTF-8: {error}")
    rows = list(reader)
    required_columns = {
        "sample_index",
        "path_s_rad_per_m",
        "kx_rad_per_m",
        "ky_rad_per_m",
        "kz_rad_per_m",
        "label",
        "raw_mode_index",
        "branch_id",
        "frequency_hz",
        "omega_rad_s",
        "line_width_hz",
        "residual_norm",
        "overlap_score",
        "tracking_score_source",
        "mode_field_id",
    }
    identity_columns = {"sample_id", "mode_id", "mode_field_available"}
    publishes_identity_columns = bool(identity_columns.intersection(reader.fieldnames or []))
    if require_stable_ids or publishes_identity_columns:
        required_columns.update(identity_columns)
    missing = required_columns.difference(reader.fieldnames or [])
    if missing:
        fail(f"eigen/dispersion.csv missing columns: {sorted(missing)!r}")
    seen_mode_keys: set[tuple[int, int]] = set()
    rows_by_mode: dict[tuple[int, int], dict[str, str]] = {}
    for row_index, row in enumerate(rows):
        sample_index = require_non_negative_int(
            int(row["sample_index"]),
            f"dispersion row {row_index}.sample_index",
        )
        raw_mode_index = require_non_negative_int(
            int(row["raw_mode_index"]),
            f"dispersion row {row_index}.raw_mode_index",
        )
        mode_key = (sample_index, raw_mode_index)
        if mode_key in seen_mode_keys:
            fail(
                "duplicate dispersion row for "
                f"sample={sample_index}, raw_mode={raw_mode_index}"
            )
        seen_mode_keys.add(mode_key)
        rows_by_mode[mode_key] = row
        if mode_key not in known_modes:
            fail(
                "eigen/dispersion.csv references unknown mode "
                f"sample={sample_index}, raw_mode={raw_mode_index}"
            )
        sample_metadata = known_samples.get(sample_index)
        if sample_metadata is None:
            fail(
                "eigen/dispersion.csv references unknown sample "
                f"sample={sample_index}"
            )
        validate_artifact_mode_identity(
            row,
            f"dispersion row {row_index}",
            sample_index,
            raw_mode_index,
            sample_ids_by_index,
            required=require_stable_ids,
        )
        expected_path_s, expected_k_vector, expected_label = sample_metadata
        path_s = require_finite_number(
            float(row["path_s_rad_per_m"]),
            f"dispersion row {row_index}.path_s_rad_per_m",
        )
        require_close(
            path_s,
            expected_path_s,
            f"dispersion row {row_index}.path_s_rad_per_m",
            absolute_tolerance=1.0e-9,
        )
        for component_name, actual_text, expected_value in [
            ("kx_rad_per_m", row["kx_rad_per_m"], expected_k_vector[0]),
            ("ky_rad_per_m", row["ky_rad_per_m"], expected_k_vector[1]),
            ("kz_rad_per_m", row["kz_rad_per_m"], expected_k_vector[2]),
        ]:
            component_value = require_finite_number(
                float(actual_text),
                f"dispersion row {row_index}.{component_name}",
            )
            require_close(
                component_value,
                expected_value,
                f"dispersion row {row_index}.{component_name}",
                absolute_tolerance=1.0e-9,
            )
        require_equal(
            row.get("label", ""),
            expected_label,
            f"dispersion row {row_index}.label",
        )
        branch_id = require_non_negative_int(
            int(row["branch_id"]),
            f"dispersion row {row_index}.branch_id",
        )
        expected_branch_id = branch_ids_by_mode.get(mode_key)
        if expected_branch_id is None:
            fail(
                "eigen/dispersion.csv references mode without branch point "
                f"sample={sample_index}, raw_mode={raw_mode_index}"
            )
        require_equal(
            branch_id,
            expected_branch_id,
            f"dispersion row {row_index}.branch_id",
        )
        tracking_score_source = require_tracking_score_source(
            row.get("tracking_score_source"),
            f"dispersion row {row_index}.tracking_score_source",
            ALLOWED_TRACKING_SCORE_POINT_SOURCES,
        )
        expected_tracking_score_source = tracking_sources_by_mode.get(mode_key)
        if expected_tracking_score_source is None:
            fail(
                "eigen/dispersion.csv references mode without branch tracking source "
                f"sample={sample_index}, raw_mode={raw_mode_index}"
            )
        require_equal(
            tracking_score_source,
            expected_tracking_score_source,
            f"dispersion row {row_index}.tracking_score_source",
        )
        overlap_score_text = row.get("overlap_score", "").strip()
        if tracking_score_source in {
            "modal_overlap_weighted_score",
            "modal_overlap_unweighted_score",
        } and not overlap_score_text:
            fail(
                f"dispersion row {row_index}.overlap_score must be present "
                f"for {tracking_score_source}"
            )
        if overlap_score_text:
            overlap_score = require_finite_number(
                float(overlap_score_text),
                f"dispersion row {row_index}.overlap_score",
            )
            if overlap_score < 0.0 or overlap_score > 1.0:
                fail(
                    f"dispersion row {row_index}.overlap_score must be in [0, 1]"
                )
            expected_overlap_score = overlap_by_mode.get(mode_key)
            if (
                tracking_score_source == "modal_overlap_weighted_score"
                and expected_overlap_score is not None
            ):
                require_close(
                    overlap_score,
                    expected_overlap_score,
                    f"dispersion row {row_index}.overlap_score",
                    absolute_tolerance=1.0e-12,
                )
        expected_field_available = validate_json_mode_field_availability(
            known_mode_summaries[mode_key],
            f"spectrum mode {sample_index}/{raw_mode_index}",
            sample_index,
            raw_mode_index,
        )
        validate_csv_mode_field_availability(
            row,
            f"dispersion row {row_index}",
            sample_index,
            raw_mode_index,
            expected_field_available,
            has_explicit_availability="mode_field_available" in (reader.fieldnames or []),
        )
        frequency_hz = require_finite_number(
            float(row["frequency_hz"]),
            f"dispersion row {row_index}.frequency_hz",
        )
        omega_rad_s = require_finite_number(
            float(row["omega_rad_s"]),
            f"dispersion row {row_index}.omega_rad_s",
        )
        known_frequency_hz, _, known_frequency_imag_hz, known_angular_frequency = known_modes[mode_key]
        require_close(
            frequency_hz,
            known_frequency_hz,
            f"dispersion row {row_index}.frequency_hz",
        )
        require_close(
            omega_rad_s,
            known_angular_frequency,
            f"dispersion row {row_index}.omega_rad_s",
            absolute_tolerance=1.0e-3,
        )
        line_width_hz = row.get("line_width_hz", "").strip()
        if known_frequency_imag_hz > 0.0 and not line_width_hz:
            fail(
                f"dispersion row {row_index}.line_width_hz must be present "
                "when frequency_imag_hz is positive"
            )
        if line_width_hz:
            linewidth = require_finite_number(
                float(line_width_hz),
                f"dispersion row {row_index}.line_width_hz",
            )
            if linewidth < 0.0:
                fail(f"dispersion row {row_index}.line_width_hz must be non-negative")
            require_close(
                linewidth,
                2.0 * known_frequency_imag_hz,
                f"dispersion row {row_index}.line_width_hz",
            )
    missing_mode_keys = set(known_modes.keys()).difference(seen_mode_keys)
    if missing_mode_keys:
        fail(f"missing dispersion rows for modes: {sorted(missing_mode_keys)!r}")
    return rows_by_mode


def validate_typed_modal_field_sweep(
    root: Path,
    manifest: dict,
    solver_diagnostics: dict,
    known_modes: dict[tuple[int, int], tuple[float, float, float, float]],
    known_mode_summaries: dict[tuple[int, int], dict],
    branch_ids_by_mode: dict[tuple[int, int], int],
    bundle_reader: ArtifactBundleReader | None = None,
) -> None:
    """Validate the optional A1S native modal field-sweep envelope.

    This is deliberately stricter than the v2 transport decoder: discovering a
    field-sweep artifact in the manifest means the on-disk source graph, every
    mode reference and every completion claim must be scientifically usable.
    """
    def declares_bias_field_sweep(value: object) -> bool:
        return (
            isinstance(value, dict)
            and isinstance(value.get("field_sweep"), dict)
            and value["field_sweep"].get("kind") == "bias_field_sweep"
        )

    declared = any(
        declares_bias_field_sweep(value)
        for value in [manifest, manifest.get("diagnostics"), solver_diagnostics]
    )
    artifact_path = manifest.get("artifacts", {}).get("field_sweep_v1_path")
    if artifact_path is None:
        if declared:
            fail(
                "manifest.artifacts.field_sweep_v1_path is required for a declared "
                "bias_field_sweep"
            )
        return
    relative_path, path = require_bundle_path(
        root,
        artifact_path,
        "manifest.artifacts.field_sweep_v1_path",
        bundle_reader,
    )
    require_equal(relative_path, "eigen/field_sweep.v1.json", "manifest.artifacts.field_sweep_v1_path")
    resources = manifest.get("resources")
    if not isinstance(resources, dict):
        fail("manifest.resources must be an object")
    # Exact manifests carry durable paths; validate a legacy transport key only if present.
    if resources.get("field_sweep_resource_key") is not None:
        require_equal(
            resources.get("field_sweep_resource_key"),
            "/v2/sessions/current/analysis/frequency-domain/eigen/field-sweep.v1",
            "manifest.resources.field_sweep_resource_key",
        )
    field_sweep = load_json(path, bundle_reader)
    prefix = "field_sweep"
    require_equal(field_sweep.get("schema_version"), "eigen/field_sweep.v1", f"{prefix}.schema_version")
    require_non_empty_string(field_sweep.get("artifact_id"), f"{prefix}.artifact_id")
    source = field_sweep.get("source")
    if not isinstance(source, dict):
        fail(f"{prefix}.source must be an object")
    require_equal(source.get("kind"), "modal_eigensolve", f"{prefix}.source.kind")
    source_artifact, source_path = require_bundle_path(
        root, source.get("artifact"), f"{prefix}.source.artifact", bundle_reader
    )
    require_equal(source_artifact, "eigen/spectrum.v2.json", f"{prefix}.source.artifact")
    source_revision = require_sha256_token(source.get("revision"), f"{prefix}.source.revision")
    require_equal(
        source_revision,
        sha256_file_token(source_path, bundle_reader),
        f"{prefix}.source.revision",
    )
    require_equal(field_sweep.get("source_revision"), source_revision, f"{prefix}.source_revision")
    for name in ["run_id", "stage_id", "scope_id", "runtime_id"]:
        require_non_empty_string(field_sweep.get(name), f"{prefix}.{name}")
    self_revision = require_sha256_token(
        field_sweep.get("revision"), f"{prefix}.revision"
    )
    content_sha256 = require_sha256_token(
        field_sweep.get("content_sha256"), f"{prefix}.content_sha256"
    )

    status = require_non_empty_string(field_sweep.get("status"), f"{prefix}.status")
    if status not in {"complete", "partial", "interrupted", "corrupt"}:
        fail(f"{prefix}.status is invalid")
    complete = require_boolean(field_sweep.get("complete"), f"{prefix}.complete")
    interrupted = require_boolean(field_sweep.get("interrupted"), f"{prefix}.interrupted")
    stop_reason = field_sweep.get("stop_reason")
    if stop_reason is not None:
        require_non_empty_string(stop_reason, f"{prefix}.stop_reason")
    if complete:
        require_equal(status, "complete", f"{prefix}.status")
        require_equal(interrupted, False, f"{prefix}.interrupted")
        require_equal(stop_reason, None, f"{prefix}.stop_reason")
    elif status == "interrupted":
        require_equal(interrupted, True, f"{prefix}.interrupted")
        require_non_empty_string(stop_reason, f"{prefix}.stop_reason")
    elif interrupted:
        fail(f"{prefix}.interrupted requires status='interrupted'")
    if not complete and ("promotion_binding" in field_sweep or "promotion" in field_sweep):
        fail(f"{prefix} must not carry a promotion binding when incomplete")

    requested_sample_count = require_non_negative_int(
        field_sweep.get("requested_sample_count"), f"{prefix}.requested_sample_count"
    )
    completed_sample_count = require_non_negative_int(
        field_sweep.get("completed_sample_count"), f"{prefix}.completed_sample_count"
    )
    samples = require_object_list(field_sweep.get("samples"), f"{prefix}.samples")
    if complete:
        require_equal(requested_sample_count, len(samples), f"{prefix}.requested_sample_count")
        require_equal(completed_sample_count, len(samples), f"{prefix}.completed_sample_count")
    elif requested_sample_count < len(samples):
        fail(f"{prefix}.requested_sample_count must cover all published samples")

    scan_axis = field_sweep.get("scan_axis")
    if not isinstance(scan_axis, dict):
        fail(f"{prefix}.scan_axis must be an object")
    require_equal(scan_axis.get("kind"), "bias_field", f"{prefix}.scan_axis.kind")
    require_equal(scan_axis.get("coordinate"), "bias_field_a_per_m", f"{prefix}.scan_axis.coordinate")
    require_equal(scan_axis.get("unit"), "A/m", f"{prefix}.scan_axis.unit")
    units = field_sweep.get("units")
    if not isinstance(units, dict):
        fail(f"{prefix}.units must be an object")
    for field_name, expected in [
        ("frequency", "Hz"),
        ("angular_frequency", "rad/s"),
        ("bias_field", "A/m"),
        ("bias_field_display", "mu0 H (T)"),
    ]:
        require_equal(units.get(field_name), expected, f"{prefix}.units.{field_name}")

    topology = field_sweep.get("topology")
    if not isinstance(topology, dict):
        fail(f"{prefix}.topology must be an object")
    for field_name in ["mesh_id", "topology_revision", "indexing", "sample_axis", "mode_axis"]:
        require_non_empty_string(topology.get(field_name), f"{prefix}.topology.{field_name}")
    require_equal(topology.get("indexing"), "sample_index_then_raw_mode_index", f"{prefix}.topology.indexing")
    require_equal(topology.get("sample_axis"), "sample_id", f"{prefix}.topology.sample_axis")
    require_equal(topology.get("mode_axis"), "mode_id", f"{prefix}.topology.mode_axis")
    node_count = topology.get("node_count")
    if node_count is not None:
        require_non_negative_int(node_count, f"{prefix}.topology.node_count")
    for execution_name in ["requested_execution", "resolved_execution"]:
        execution = field_sweep.get(execution_name)
        if not isinstance(execution, dict):
            fail(f"{prefix}.{execution_name} must be an object")
        for field_name in ["backend", "device", "precision", "execution_mode", "engine", "status"]:
            require_non_empty_string(execution.get(field_name), f"{prefix}.{execution_name}.{field_name}")

    references = require_object_list(field_sweep.get("cross_artifact_refs"), f"{prefix}.cross_artifact_refs")
    required_refs = {
        "source_spectrum": "eigen/spectrum.v2.json",
        "source_branches": "eigen/branches.v2.json",
    }
    seen_ref_relations: set[str] = set()
    for index, reference in enumerate(references):
        ref_prefix = f"{prefix}.cross_artifact_refs[{index}]"
        relation = require_non_empty_string(reference.get("relation"), f"{ref_prefix}.relation")
        if relation in seen_ref_relations:
            fail(f"{prefix}.cross_artifact_refs contains duplicate relation {relation!r}")
        seen_ref_relations.add(relation)
        expected_path = required_refs.get(relation)
        if expected_path is None:
            fail(f"{ref_prefix}.relation is not a supported modal source relation")
        artifact, ref_path = require_bundle_path(
            root,
            reference.get("artifact"),
            f"{ref_prefix}.artifact",
            bundle_reader,
        )
        require_equal(artifact, expected_path, f"{ref_prefix}.artifact")
        revision = require_sha256_token(reference.get("revision"), f"{ref_prefix}.revision")
        require_equal(
            revision,
            sha256_file_token(ref_path, bundle_reader),
            f"{ref_prefix}.revision",
        )
    if seen_ref_relations != set(required_refs):
        fail(f"{prefix}.cross_artifact_refs must contain spectrum and branches source refs")

    seen_sample_ids: set[str] = set()
    seen_sample_indices: set[int] = set()
    completed_from_rows = 0
    known_branch_ids = set(branch_ids_by_mode.values())
    covered_modes: set[tuple[int, int]] = set()
    covered_field_modes: set[tuple[int, int]] = set()
    for sample_position, sample in enumerate(samples):
        sample_prefix = f"{prefix}.samples[{sample_position}]"
        sample_id = require_non_empty_string(sample.get("sample_id"), f"{sample_prefix}.sample_id")
        if sample_id in seen_sample_ids:
            fail(f"{prefix}.samples contains duplicate sample_id {sample_id!r}")
        seen_sample_ids.add(sample_id)
        sample_index = require_non_negative_int(sample.get("sample_index"), f"{sample_prefix}.sample_index")
        if sample_index in seen_sample_indices:
            fail(f"{prefix}.samples contains duplicate sample_index {sample_index}")
        seen_sample_indices.add(sample_index)
        require_equal(sample_id, f"bias-field-sample-{sample_index:04d}", f"{sample_prefix}.sample_id")
        if sample_index not in {sample_key[0] for sample_key in known_modes}:
            fail(f"{sample_prefix}.sample_index does not resolve in spectrum")
        require_equal(sample.get("scan_axis"), scan_axis, f"{sample_prefix}.scan_axis")
        for field_name, scale in [("bias_field_a_per_m", 1.0), ("bias_field_mu0_t", MU0)]:
            values = sample.get(field_name)
            if not isinstance(values, list) or len(values) != 3:
                fail(f"{sample_prefix}.{field_name} must be a length-3 array")
            for component_index, value in enumerate(values):
                finite = require_finite_number(value, f"{sample_prefix}.{field_name}[{component_index}]")
                if field_name == "bias_field_mu0_t":
                    source_value = require_finite_number(
                        sample["bias_field_a_per_m"][component_index],
                        f"{sample_prefix}.bias_field_a_per_m[{component_index}]",
                    )
                    require_close(finite, source_value * scale, f"{sample_prefix}.{field_name}[{component_index}]", absolute_tolerance=1.0e-12)
        sample_topology = sample.get("topology")
        if not isinstance(sample_topology, dict):
            fail(f"{sample_prefix}.topology must be an object")
        require_equal(sample_topology, topology, f"{sample_prefix}.topology")
        sample_status = require_non_empty_string(sample.get("status"), f"{sample_prefix}.status")
        if sample_status not in {"complete", "partial", "interrupted", "corrupt"}:
            fail(f"{sample_prefix}.status is invalid")
        if sample_status == "complete":
            completed_from_rows += 1
            for handoff in [
                "equilibrium_artifact_sha256",
                "linearization_state_sha256",
                "operator_input_signature_sha256",
            ]:
                require_sha256_token(sample.get(handoff), f"{sample_prefix}.{handoff}")
        sample_stop_reason = sample.get("stop_reason")
        if sample_status in {"partial", "interrupted", "corrupt"}:
            require_non_empty_string(sample_stop_reason, f"{sample_prefix}.stop_reason")
        elif sample_stop_reason is not None:
            fail(f"{sample_prefix}.stop_reason must be null for a complete sample")
        branch_ids = sample.get("branch_ids")
        if not isinstance(branch_ids, list):
            fail(f"{sample_prefix}.branch_ids must be an integer list")
        sample_branch_ids: set[int] = set()
        for branch_position, branch_id in enumerate(branch_ids):
            numeric_branch_id = require_non_negative_int(branch_id, f"{sample_prefix}.branch_ids[{branch_position}]")
            if numeric_branch_id in sample_branch_ids:
                fail(f"{sample_prefix}.branch_ids contains duplicate branch_id")
            sample_branch_ids.add(numeric_branch_id)
            if numeric_branch_id not in known_branch_ids:
                fail(f"{sample_prefix}.branch_ids references an unknown branch")
        modes = require_object_list(sample.get("modes"), f"{sample_prefix}.modes")
        for mode_position, mode in enumerate(modes):
            mode_prefix = f"{sample_prefix}.modes[{mode_position}]"
            require_equal(mode.get("sample_id"), sample_id, f"{mode_prefix}.sample_id")
            raw_mode_index = require_non_negative_int(mode.get("raw_mode_index"), f"{mode_prefix}.raw_mode_index")
            mode_key = (sample_index, raw_mode_index)
            if mode_key not in known_modes:
                fail(f"{mode_prefix}.raw_mode_index does not resolve in spectrum")
            if mode_key in covered_modes:
                fail(f"{prefix}.samples contains duplicate sample/mode mapping {mode_key!r}")
            covered_modes.add(mode_key)
            require_equal(mode.get("mode_id"), f"sample-{sample_index:04d}/mode-{raw_mode_index:04d}", f"{mode_prefix}.mode_id")
            expected_branch_id = branch_ids_by_mode.get(mode_key)
            require_equal(mode.get("branch_id"), expected_branch_id, f"{mode_prefix}.branch_id")
            if expected_branch_id not in sample_branch_ids:
                fail(f"{mode_prefix}.branch_id is absent from {sample_prefix}.branch_ids")
            expected_frequency, _, _, expected_omega = known_modes[mode_key]
            require_close(
                require_finite_number(mode.get("frequency_hz"), f"{mode_prefix}.frequency_hz"),
                expected_frequency,
                f"{mode_prefix}.frequency_hz",
            )
            require_close(
                require_finite_number(mode.get("angular_frequency_rad_per_s"), f"{mode_prefix}.angular_frequency_rad_per_s"),
                expected_omega,
                f"{mode_prefix}.angular_frequency_rad_per_s",
                absolute_tolerance=1.0e-3,
            )
            require_equal(mode.get("source_revision"), source_revision, f"{mode_prefix}.source_revision")
            require_equal(mode.get("status"), sample_status, f"{mode_prefix}.status")
            if mode.get("residual_relative_l2") is not None:
                residual = require_finite_number(mode.get("residual_relative_l2"), f"{mode_prefix}.residual_relative_l2")
                if residual < 0.0:
                    fail(f"{mode_prefix}.residual_relative_l2 must be non-negative")
            field_status = mode.get("field_status")
            if field_status is None:
                field_status = "ready" if mode.get("mode_field_id") is not None else "spectrum-only"
            if field_status == "spectrum-only":
                for reference_name in ["mode_field_id", "mode_field_resource_key", "mode_artifact_path"]:
                    require_equal(mode.get(reference_name), None, f"{mode_prefix}.{reference_name}")
                continue
            require_equal(field_status, "ready", f"{mode_prefix}.field_status")
            require_non_empty_string(mode.get("mode_field_id"), f"{mode_prefix}.mode_field_id")
            require_non_empty_string(known_mode_summaries[mode_key].get("mode_field_id"), f"{mode_prefix}.source_mode_field_id")
            covered_field_modes.add(mode_key)
            metadata_rel, metadata_path = require_bundle_path(
                root,
                mode.get("mode_artifact_path"),
                f"{mode_prefix}.mode_artifact_path",
                bundle_reader,
            )
            require_equal(metadata_rel, nested_mode_path(sample_index, raw_mode_index), f"{mode_prefix}.mode_artifact_path")
            metadata = load_json(metadata_path, bundle_reader)
            expected_summary = known_mode_summaries[mode_key]
            require_equal(mode.get("mode_field_id"), expected_summary.get("mode_field_id"), f"{mode_prefix}.mode_field_id")
            # Field-sweep omits HTTP transport while mode/spectrum bundles may still use it.
            if mode.get("mode_field_resource_key") is not None:
                require_equal(mode.get("mode_field_resource_key"), mode_field_resource_key(mode_field_id(sample_index, raw_mode_index)), f"{mode_prefix}.mode_field_resource_key")
            require_equal(metadata.get("mode_field_id"), mode.get("mode_field_id"), f"{mode_prefix}.mode_field_id")
            require_equal(metadata.get("component_basis"), "global_xyz", f"{mode_prefix}.component_basis")
            require_equal(metadata.get("value_kind"), "complex_spatial_vector", f"{mode_prefix}.value_kind")
            require_finite_number(mode.get("residual_relative_l2"), f"{mode_prefix}.residual_relative_l2")
    require_equal(completed_sample_count, completed_from_rows, f"{prefix}.completed_sample_count")
    visualizable_modes = {
        mode_key
        for mode_key, mode_summary in known_mode_summaries.items()
        if mode_summary.get("mode_field_id") is not None
    }
    if complete and covered_field_modes != visualizable_modes:
        fail(f"{prefix}.complete requires every visualizable spectrum mode to resolve in the field sweep")
    expected_self_digest = canonical_artifact_self_digest(field_sweep, prefix)
    require_equal(
        content_sha256,
        expected_self_digest,
        f"{prefix}.content_sha256",
    )
    require_equal(self_revision, expected_self_digest, f"{prefix}.revision")


def parse_args(argv: list[str]) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="Validate FEM frequency-domain modal eigen artifacts.",
    )
    parser.add_argument(
        "root",
        nargs="?",
        default=".fullmag/reports/eigen/artifacts",
        help="artifact root directory",
    )
    parser.add_argument(
        "--require-production-shift-invert-window",
        action="store_true",
        help=(
            "require managed runtime frequency-window artifacts from the "
            "native production modal SLEPc shift-invert adapter"
        ),
    )
    parser.add_argument(
        "--require-finite-layer-p2-fourier-v2",
        action="store_true",
        help=(
            "require finite-layer P1/P2 solver provenance (magnetization_order, "
            "potential_order, phi_dof_count, stationary torque) and a valid "
            "eigen/fourier_spectrum.v2.json artifact (with v1 validated independently when present)"
        ),
    )
    parser.add_argument(
        "--require-reference-full-2x2-floquet",
        action="store_true",
        help=(
            "require reference/MVP nonzero-k Floquet dispersion artifacts from "
            "the CPU full-2x2 phase-reduced tangent path"
        ),
    )
    parser.add_argument(
        "--require-production-modal-k-path",
        action="store_true",
        help=(
            "require production selected-spectrum nonzero-k modal dispersion "
            "artifacts rather than the reference k-path filter or gamma-only "
            "production bridge"
        ),
    )
    parser.add_argument(
        "--require-production-gamma-k-path",
        action="store_true",
        help=(
            "require a gamma-equivalent production selected-spectrum modal "
            "k-path bridge with all sampled k-vectors equal to zero"
        ),
    )
    parser.add_argument(
        "--require-exchange-only-analytic-dispersion",
        action="store_true",
        help=(
            "require the no-demag exchange+Zeeman k-path branch to match "
            "f = gamma0 * (H0 + 2 A k^2/(mu0 Ms)) / (2*pi) within coarse "
            "reference-FEM tolerance"
        ),
    )
    parser.add_argument(
        "--require-exchange-only-reciprocal-dispersion",
        action="store_true",
        help=(
            "require no-demag exchange+Zeeman k-path artifacts to include a "
            "+k/-k branch pair and satisfy f(k)=f(-k) within reciprocal "
            "dispersion tolerance"
        ),
    )
    parser.add_argument(
        "--require-k0-kittel-field-sweep",
        action="store_true",
        help=(
            "require a k=0 uniform-field eigen branch to match the macrospin "
            "Larmor or in-plane thin-film Kittel formula declared in "
            "metadata.execution_plan.backend_plan.k0_kittel_validation"
        ),
    )
    parser.add_argument(
        "--require-k0-kittel-demag",
        action="store_true",
        help=(
            "require the K0-3 thin-film demag Kittel validation contract, "
            "including case_id=K0-3 and demag_kind metadata in summary/points"
        ),
    )
    parser.add_argument(
        "--require-k0-kittel-periodic-airbox-demag",
        action="store_true",
        help=(
            "require the K0-3 thin-film demag Kittel validation contract to "
            "use the real periodic_airbox_k0 Poisson-airbox demag path, not "
            "the synthetic demag-factor validation slice"
        ),
    )
    parser.add_argument(
        "--require-gpu-modal-k0-kittel-provenance",
        action="store_true",
        help=(
            "require k0 Kittel artifacts to prove a real FEM modal GPU solve "
            "instead of CPU fallback or driven-response GPU provenance"
        ),
    )
    parser.add_argument(
        "--require-gpu-modal-k0-periodic-airbox-provenance",
        action="store_true",
        help=(
            "require strict production GPU K0 periodic-airbox modal execution, "
            "persistent device Krylov residency, zero iterative vector transfers, "
            "full residual certification, and no CPU fallback"
        ),
    )
    parser.add_argument(
        "--require-k0-periodic-airbox-production",
        action="store_true",
        help=(
            "require a fresh CPU or GPU P1 periodic-airbox modal artifact "
            "without analytical Kittel metadata"
        ),
    )
    parser.add_argument(
        "--require-gpu-modal-k0-periodic-airbox-production",
        action="store_true",
        help=(
            "require a fresh GPU P1 periodic-airbox modal artifact without "
            "analytical Kittel metadata"
        ),
    )
    parser.add_argument(
        "--require-low-k-de-bv-analytic-dispersion",
        action="store_true",
        help=(
            "require realistic thin-film low-k Damon-Eshbach and "
            "backward-volume dispersion scenarios within the homogeneous thin-film "
            "Kalinikos n=0 model applicability, with analytic agreement"
        ),
    )
    parser.add_argument(
        "--require-r4-replay",
        action="store_true",
        help=(
            "require the accepted/recomputed FEM equilibrium and linearization "
            "identity replay gate; this remains unavailable until its payload "
            "consumer is implemented"
        ),
    )
    return parser.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    args = parse_args(sys.argv[1:] if argv is None else argv)
    if args.require_k0_kittel_periodic_airbox_demag:
        args.require_k0_kittel_demag = True
    if args.require_gpu_modal_k0_periodic_airbox_provenance:
        args.require_k0_kittel_periodic_airbox_demag = True
        args.require_k0_kittel_demag = True
    if args.require_gpu_modal_k0_periodic_airbox_production:
        args.require_k0_periodic_airbox_production = True
    if args.require_k0_kittel_demag:
        args.require_k0_kittel_field_sweep = True
    if args.require_production_modal_k_path and args.require_production_gamma_k_path:
        fail(
            "--require-production-modal-k-path and "
            "--require-production-gamma-k-path are mutually exclusive"
        )
    try:
        bundle_reader = ArtifactBundleReader(Path(args.root))
    except (OSError, ValueError) as error:
        fail(f"cannot capture frequency-domain artifact generation: {error}")
    root = bundle_reader.root
    for relative_path in [
        "eigen/spectrum.v2.json",
        "eigen/branches.v2.json",
        "eigen/dispersion.csv",
        "eigen/metadata/eigen_summary.json",
        "frequency_domain/manifest.v1.json",
    ]:
        require_file(root / relative_path, bundle_reader)

    spectrum = load_json(root / "eigen/spectrum.v2.json", bundle_reader)
    branches = load_json(root / "eigen/branches.v2.json", bundle_reader)
    legacy_branches_path = root / "eigen/branches.json"
    if bundle_reader.has_member("eigen/branches.json"):
        validate_tracking_alias(branches, load_json(legacy_branches_path, bundle_reader))
    summary = load_json(root / "eigen/metadata/eigen_summary.json", bundle_reader)
    manifest = load_json(root / "frequency_domain/manifest.v1.json", bundle_reader)
    solver_diagnostics = load_json(
        root / "eigen/diagnostics/solver.v1.json", bundle_reader
    )

    require_equal(spectrum.get("schema_version"), "eigen_spectrum.v2", "spectrum.schema_version")
    require_equal(branches.get("schema_version"), "eigen_branches.v2", "branches.schema_version")
    spectrum_diagnostics_summary = spectrum.get("diagnostics_summary")
    if spectrum_diagnostics_summary is not None:
        if not isinstance(spectrum_diagnostics_summary, dict):
            fail("spectrum.diagnostics_summary must be an object")
        validate_assignment_ambiguity_metric(
            spectrum_diagnostics_summary, "spectrum.diagnostics_summary"
        )
    require_equal(
        manifest.get("schema_version"),
        "frequency_domain_manifest.v1",
        "manifest.schema_version",
    )
    require_equal(manifest.get("stage_kind"), "eigenmodes", "manifest.stage_kind")
    computed_sample_indices = _computed_sample_indices_from_spectrum(spectrum)
    r4_discovery = validate_equilibrium_artifacts(
        root,
        manifest,
        solver_diagnostics,
        computed_sample_indices=computed_sample_indices,
        bundle_reader=bundle_reader,
    )
    report_r4_discovery(r4_discovery)
    if args.require_r4_replay:
        fail(
            "R4 replay NOT VERIFIED "
            f"[{r4_discovery['status']}]: {r4_discovery['reason']}"
        )
    validate_manifest_physics(manifest)
    require_equal(
        manifest.get("artifacts", {}).get("solver_diagnostics_path"),
        "eigen/diagnostics/solver.v1.json",
        "manifest.artifacts.solver_diagnostics_path",
    )
    manifest_diagnostics = manifest.get("diagnostics")
    if not isinstance(manifest_diagnostics, dict):
        fail("manifest.diagnostics must be an object")
    require_tracking_summary(manifest_diagnostics, "manifest.diagnostics")
    require_file(root / "eigen/diagnostics/solver.v1.json", bundle_reader)
    require_equal(
        solver_diagnostics.get("schema_version"),
        "frequency_domain_modal_solver_diagnostics.v1",
        "solver_diagnostics.schema_version",
    )
    require_equal(
        solver_diagnostics.get("study_product"),
        "modal_eigen",
        "solver_diagnostics.study_product",
    )
    validate_solver_provenance(
        solver_diagnostics,
        require_production_shift_invert_window=args.require_production_shift_invert_window,
        require_production_modal_k_path=args.require_production_modal_k_path,
        require_production_gamma_k_path=args.require_production_gamma_k_path,
        require_reference_full_2x2_floquet=args.require_reference_full_2x2_floquet,
    )
    validate_reference_full_2x2_floquet_manifest_diagnostics(
        manifest_diagnostics,
        solver_diagnostics,
        require_reference_full_2x2_floquet=args.require_reference_full_2x2_floquet,
    )
    validate_production_modal_k_path_manifest_certificate(
        manifest_diagnostics,
        solver_diagnostics,
        require_production_modal_k_path=args.require_production_modal_k_path,
    )
    validate_dispersion_manifest_capabilities(
        manifest,
        require_reference_full_2x2_floquet=args.require_reference_full_2x2_floquet,
        require_production_modal_k_path=args.require_production_modal_k_path,
        require_production_gamma_k_path=args.require_production_gamma_k_path,
    )
    validate_production_modal_k_path_scope(
        manifest,
        require_production_modal_k_path=args.require_production_modal_k_path,
        require_production_gamma_k_path=args.require_production_gamma_k_path,
    )
    if args.require_production_modal_k_path or args.require_production_gamma_k_path:
        require_equal(
            manifest.get("physics", {}).get("phase_convention"),
            "exp_i_omega_t",
            "manifest.physics.phase_convention",
        )
    requested_window_hz = validate_solver_window_diagnostics(
        solver_diagnostics,
        require_window=(
            args.require_production_shift_invert_window
            or args.require_production_modal_k_path
            or args.require_production_gamma_k_path
        ),
    )
    require_equal(
        manifest.get("artifacts", {}).get("spectrum_v2_path"),
        "eigen/spectrum.v2.json",
        "manifest.artifacts.spectrum_v2_path",
    )
    mode_field_storage_format = manifest.get("artifacts", {}).get("mode_field_storage_format")
    if mode_field_storage_format == "zarr":
        require_equal(
            manifest.get("artifacts", {}).get("mode_field_zarr_store_path"),
            mode_zarr_store_path(),
            "manifest.artifacts.mode_field_zarr_store_path",
        )
        require_mode_zarr_store(root, bundle_reader)
        require_zarr_mode_fields = True
    elif (
        mode_field_storage_format == "binary_compatibility_exports"
        and (
            args.require_low_k_de_bv_analytic_dispersion
            or args.require_k0_kittel_demag
            or args.require_k0_periodic_airbox_production
        )
    ):
        require_equal(
            manifest.get("artifacts", {}).get("mode_field_zarr_store_path"),
            None,
            "manifest.artifacts.mode_field_zarr_store_path",
        )
        require_zarr_mode_fields = False
    elif mode_field_storage_format == "none":
        require_equal(
            manifest.get("artifacts", {}).get("mode_field_zarr_store_path"),
            None,
            "manifest.artifacts.mode_field_zarr_store_path",
        )
        require_zarr_mode_fields = False
    else:
        fail(
            "manifest.artifacts.mode_field_storage_format must be 'zarr'"
            " or, for low-k DE/BV analytic reference and K0 Kittel demag artifacts only,"
            " 'binary_compatibility_exports'"
        )

    coefficients_storage_format = manifest.get("artifacts", {}).get("coefficients_storage_format")
    coefficients_zarr_store_rel = manifest.get("artifacts", {}).get("coefficients_zarr_store_path")
    if coefficients_storage_format == "zarr":
        require_equal(
            coefficients_zarr_store_rel,
            "eigen/coefficients.zarr",
            "manifest.artifacts.coefficients_zarr_store_path",
        )
        require_coefficients_zarr_store(root, bundle_reader)
        coefficients_storage_mode: str | None = "zarr"
    elif coefficients_storage_format == "none":
        require_equal(
            coefficients_zarr_store_rel,
            None,
            "manifest.artifacts.coefficients_zarr_store_path",
        )
        coefficients_storage_mode = "none"
    elif coefficients_storage_format is None:
        if coefficients_zarr_store_rel is not None:
            require_equal(
                coefficients_zarr_store_rel,
                "eigen/coefficients.zarr",
                "manifest.artifacts.coefficients_zarr_store_path",
            )
            require_coefficients_zarr_store(root, bundle_reader)
        coefficients_storage_mode = None
    else:
        fail(
            "manifest.artifacts.coefficients_storage_format must be 'zarr', 'none', or null"
        )

    manifest_mode_paths = set(
        require_string_list(
            manifest.get("artifacts", {}).get("mode_metadata_paths"),
            "manifest.artifacts.mode_metadata_paths",
        )
    )
    manifest_mode_resources = set(
        require_string_list(
            manifest.get("resources", {}).get("mode_field_resources"),
            "manifest.resources.mode_field_resources",
        )
    )

    samples = require_object_list(spectrum.get("samples"), "spectrum.samples")
    require_equal(spectrum.get("sample_count"), len(samples), "spectrum.sample_count")
    known_modes: dict[tuple[int, int], tuple[float, float, float, float]] = {}
    known_mode_summaries: dict[tuple[int, int], dict] = {}
    known_samples: dict[int, tuple[float, tuple[float, float, float], str]] = {}
    sample_ids_by_index: dict[int, str] = {}
    sample_indices_by_id: dict[str, int] = {}
    published_mode_counts: list[int] = []
    for sample_position, sample in enumerate(samples):
        sample_index = require_non_negative_int(
            sample.get("sample_index"),
            f"spectrum.samples[{sample_position}].sample_index",
        )
        path_s = require_finite_number(sample.get("path_s"), f"spectrum.samples[{sample_position}].path_s")
        k_vector_raw = sample.get("k_vector")
        if not isinstance(k_vector_raw, list) or len(k_vector_raw) != 3:
            fail(f"spectrum.samples[{sample_position}].k_vector must be a length-3 array")
        k_vector = tuple(
            require_finite_number(
                component,
                f"spectrum.samples[{sample_position}].k_vector[{component_index}]",
            )
            for component_index, component in enumerate(k_vector_raw)
        )
        label = sample.get("label")
        if label is None:
            label = ""
        if not isinstance(label, str):
            fail(f"spectrum.samples[{sample_position}].label must be a string or null")
        known_samples[sample_index] = (path_s, k_vector, label)
        if "sample_id" in sample or args.require_production_modal_k_path or args.require_production_gamma_k_path:
            sample_id = require_non_empty_string(
                sample.get("sample_id"),
                f"spectrum.samples[{sample_position}].sample_id",
            )
            if sample_id in sample_indices_by_id and sample_indices_by_id[sample_id] != sample_index:
                fail(f"duplicate spectrum sample_id {sample_id!r}")
            sample_ids_by_index[sample_index] = sample_id
            sample_indices_by_id[sample_id] = sample_index
        modes = require_object_list(sample.get("modes"), f"spectrum.samples[{sample_position}].modes")
        published_mode_counts.append(len(modes))
        for mode in modes:
            (
                known_sample_index,
                known_raw_mode_index,
                known_frequency_hz,
                known_frequency_real_hz,
                known_frequency_imag_hz,
                known_angular_frequency,
            ) = validate_mode_summary(
                root,
                mode,
                sample_index,
                manifest_mode_paths,
                manifest_mode_resources,
                requested_window_hz,
                require_zarr_mode_fields,
                bundle_reader,
                coefficients_storage_mode=coefficients_storage_mode,
            )
            known_modes[(known_sample_index, known_raw_mode_index)] = (
                known_frequency_hz,
                known_frequency_real_hz,
                known_frequency_imag_hz,
                known_angular_frequency,
            )
            known_mode_summaries[(known_sample_index, known_raw_mode_index)] = mode
    if not known_modes:
        fail("spectrum.samples must include at least one mode")
    if mode_field_storage_format == "none":
        if manifest_mode_paths or manifest_mode_resources:
            fail("spectrum-only manifest must not declare mode metadata paths or field resources")
        for (sample_index, raw_mode_index), mode in known_mode_summaries.items():
            if validate_json_mode_field_availability(
                mode,
                f"spectrum mode {sample_index}/{raw_mode_index}",
                sample_index,
                raw_mode_index,
            ):
                fail("spectrum-only manifest must not publish available mode fields")
    spectrum_mode_count = require_non_negative_int(
        spectrum.get("mode_count"),
        "spectrum.mode_count",
    )
    diagnostics_mode_count = require_non_negative_int(
        solver_diagnostics.get("mode_count"),
        "solver_diagnostics.mode_count",
    )
    published_mode_count = max(published_mode_counts, default=0)
    require_equal(
        spectrum_mode_count,
        published_mode_count,
        "spectrum.mode_count",
    )
    require_equal(
        diagnostics_mode_count,
        published_mode_count,
        "solver_diagnostics.mode_count",
    )
    if args.require_reference_full_2x2_floquet:
        validate_reference_full_2x2_floquet_mode_metadata(
            root, manifest_mode_paths, bundle_reader
        )
    validate_dispersion_k_sampling_path(
        root,
        known_samples,
        require_path_metadata=(
            args.require_reference_full_2x2_floquet
            or args.require_production_modal_k_path
        ),
        bundle_reader=bundle_reader,
    )
    validate_production_k_path_samples(
        known_samples,
        require_production_modal_k_path=args.require_production_modal_k_path,
        require_production_gamma_k_path=args.require_production_gamma_k_path,
    )
    validate_production_k_path_mode_quality(
        known_mode_summaries,
        require_production_modal_k_path=args.require_production_modal_k_path,
        require_production_gamma_k_path=args.require_production_gamma_k_path,
    )
    validate_production_k_path_solver_subwindows(
        solver_diagnostics,
        require_production_modal_k_path=args.require_production_modal_k_path,
        require_production_gamma_k_path=args.require_production_gamma_k_path,
    )

    validate_tracking_edge_provenance(branches, list(known_samples))
    branch_modes: set[tuple[int, int]] = set()
    branch_ids_by_mode: dict[tuple[int, int], int] = {}
    tracking_sources_by_mode: dict[tuple[int, int], str] = {}
    overlap_by_mode: dict[tuple[int, int], float] = {}
    require_tracking_summary(branches, "branches")
    branch_diagnostics = branches.get("diagnostics")
    if not isinstance(branch_diagnostics, dict):
        fail("branches.diagnostics must be an object")
    require_tracking_summary(branch_diagnostics, "branches.diagnostics")
    validate_assignment_ambiguity_metric(
        branch_diagnostics, "branches.diagnostics"
    )
    for branch_index, branch in enumerate(require_object_list(branches.get("branches"), "branches.branches")):
        branch_id = require_non_negative_int(branch.get("branch_id"), f"branches[{branch_index}].branch_id")
        for point in require_object_list(branch.get("points"), f"branches[{branch_index}].points"):
            sample_index = require_non_negative_int(point.get("sample_index"), "branch point.sample_index")
            raw_mode_index = require_non_negative_int(
                point.get("raw_mode_index"),
                "branch point.raw_mode_index",
            )
            branch_mode_key = (sample_index, raw_mode_index)
            validate_artifact_mode_identity(
                point,
                "branch point",
                sample_index,
                raw_mode_index,
                sample_ids_by_index,
                required=(
                    args.require_production_modal_k_path
                    or args.require_production_gamma_k_path
                ),
            )
            branch_modes.add(branch_mode_key)
            existing_branch_id = branch_ids_by_mode.get(branch_mode_key)
            if existing_branch_id is not None and existing_branch_id != branch_id:
                fail(
                    "branches contain duplicate mode points with conflicting branch_id: "
                    f"sample={sample_index}, raw_mode={raw_mode_index}"
                )
            branch_ids_by_mode[branch_mode_key] = branch_id
            tracking_source = require_tracking_point(point, "branch point")
            tracking_sources_by_mode[branch_mode_key] = tracking_source
            tracking_confidence = require_finite_number(
                point.get("tracking_confidence"),
                "branch point.tracking_confidence",
            )
            if tracking_confidence < 0.0 or tracking_confidence > 1.0:
                fail("branch point.tracking_confidence must be in [0, 1]")
            overlap_prev = point.get("overlap_prev")
            if tracking_source in {
                "modal_overlap_weighted_score",
                "modal_overlap_unweighted_score",
            } and overlap_prev is None:
                fail(f"branch point.overlap_prev is required for {tracking_source}")
            if overlap_prev is not None:
                overlap_by_mode[branch_mode_key] = require_finite_number(
                    overlap_prev,
                    "branch point.overlap_prev",
                )
                if overlap_by_mode[branch_mode_key] < 0.0 or overlap_by_mode[branch_mode_key] > 1.0:
                    fail("branch point.overlap_prev must be in [0, 1]")
                if tracking_source == "modal_overlap_weighted_score":
                    require_close(
                        tracking_confidence,
                        overlap_by_mode[branch_mode_key],
                        "branch point.tracking_confidence",
                        absolute_tolerance=1.0e-12,
                    )
            if branch_mode_key in known_modes:
                spectrum_mode = known_mode_summaries[branch_mode_key]
                spectrum_field_available = validate_json_mode_field_availability(
                    spectrum_mode,
                    f"spectrum mode {sample_index}/{raw_mode_index}",
                    sample_index,
                    raw_mode_index,
                )
                branch_field_available = validate_json_mode_field_availability(
                    point,
                    "branch point",
                    sample_index,
                    raw_mode_index,
                )
                require_equal(
                    branch_field_available,
                    spectrum_field_available,
                    "branch point.mode_field_available",
                )
                frequency_hz = require_finite_number(
                    point.get("frequency_hz"),
                    "branch point.frequency_hz",
                )
                frequency_real_hz = require_finite_number(
                    point.get("frequency_real_hz"),
                    "branch point.frequency_real_hz",
                )
                angular_frequency = require_finite_number(
                    point.get("angular_frequency_rad_per_s"),
                    "branch point.angular_frequency_rad_per_s",
                )
                (
                    known_frequency_hz,
                    known_frequency_real_hz,
                    _known_frequency_imag_hz,
                    known_angular_frequency,
                ) = known_modes[branch_mode_key]
                require_close(
                    frequency_hz,
                    known_frequency_hz,
                    "branch point.frequency_hz",
                )
                require_close(
                    frequency_real_hz,
                    known_frequency_real_hz,
                    "branch point.frequency_real_hz",
                )
                require_close(
                    angular_frequency,
                    known_angular_frequency,
                    "branch point.angular_frequency_rad_per_s",
                    absolute_tolerance=1.0e-3,
                )
    unknown_branch_modes = branch_modes.difference(known_modes.keys())
    if unknown_branch_modes:
        fail(f"branches reference unknown modes: {sorted(unknown_branch_modes)!r}")
    validate_production_modal_k_path_branch_tracking(
        manifest_diagnostics,
        branches,
        branch_diagnostics,
        tracking_sources_by_mode,
        overlap_by_mode,
        require_production_modal_k_path=args.require_production_modal_k_path,
    )
    dispersion_rows_by_mode = validate_dispersion(
        root,
        known_modes,
        known_mode_summaries,
        known_samples,
        sample_ids_by_index,
        branch_ids_by_mode,
        tracking_sources_by_mode,
        overlap_by_mode,
        require_stable_ids=(
            args.require_production_modal_k_path
            or args.require_production_gamma_k_path
        ),
        bundle_reader=bundle_reader,
    )
    validate_typed_modal_field_sweep(
        root,
        manifest,
        solver_diagnostics,
        known_modes,
        known_mode_summaries,
        branch_ids_by_mode,
        bundle_reader,
    )

    if args.require_reference_full_2x2_floquet:
        validate_reference_full_2x2_floquet_dispersion_path(
            known_modes,
            known_samples,
            branch_ids_by_mode,
        )
    if args.require_exchange_only_analytic_dispersion:
        validate_exchange_only_analytic_dispersion(
            root,
            known_modes,
            known_samples,
            branch_ids_by_mode,
            bundle_reader,
        )
    if args.require_exchange_only_reciprocal_dispersion:
        validate_exchange_only_reciprocal_dispersion(
            known_modes,
            known_samples,
            branch_ids_by_mode,
        )
    if args.require_k0_kittel_field_sweep:
        validate_k0_kittel_field_sweep(
            root,
            known_modes,
            known_samples,
            branch_ids_by_mode,
            require_demag=args.require_k0_kittel_demag,
            require_periodic_airbox_demag=args.require_k0_kittel_periodic_airbox_demag,
            bundle_reader=bundle_reader,
        )
    if args.require_gpu_modal_k0_kittel_provenance:
        validate_gpu_modal_k0_kittel_provenance(root, bundle_reader)
    if args.require_gpu_modal_k0_periodic_airbox_provenance:
        validate_gpu_modal_k0_periodic_airbox_provenance(root, bundle_reader)
    if args.require_k0_periodic_airbox_production:
        validate_k0_periodic_airbox_production_provenance(root, bundle_reader)
        if args.require_gpu_modal_k0_periodic_airbox_production:
            requested_execution = manifest.get("requested_execution")
            if not isinstance(requested_execution, dict):
                fail("GPU K0 production provenance requires requested execution metadata")
            require_equal(
                requested_execution.get("device"),
                "gpu",
                "manifest.requested_execution.device",
            )
    if args.require_low_k_de_bv_analytic_dispersion:
        validate_low_k_de_bv_analytic_dispersion(
            root,
            known_modes,
            known_samples,
            branch_ids_by_mode,
            dispersion_rows_by_mode,
            bundle_reader,
        )

    validate_eigen_summary(
        summary,
        known_modes,
        known_mode_summaries,
        requested_window_hz,
    )
    if args.require_finite_layer_p2_fourier_v2:
        validate_finite_layer_p2_and_fourier_v2(root, bundle_reader)
    try:
        bundle_reader.ensure_current()
    except (OSError, ValueError) as error:
        fail(f"artifact generation changed or became unreadable during verification: {error}")
    print(
        "artifact_generation: "
        + json.dumps(bundle_reader.generation_descriptor(), sort_keys=True),
        file=sys.stderr,
    )
    return 0


def validate_finite_layer_p2_and_fourier_v2(
    root: Path,
    bundle_reader: ArtifactBundleReader | None = None,
) -> dict[str, object]:
    """Validate finite-layer P1/P2 provenance and Fourier v1/v2 artifacts (Audit Stage 6/6)."""
    effective_root = (
        bundle_reader.generation.member_root
        if bundle_reader is not None and bundle_reader.generation is not None
        else root
    )
    diag_path = root / "eigen" / "diagnostics" / "solver.v1.json"
    if not (effective_root / "eigen" / "diagnostics" / "solver.v1.json").is_file():
        fail(f"missing finite-layer solver diagnostics: {diag_path}")
    diag = json.loads(
        _read_artifact_bytes(
            diag_path,
            maximum_bytes=16 * 1024 * 1024,
            bundle_reader=bundle_reader,
            name="eigen/diagnostics/solver.v1.json",
        ).decode("utf-8")
    )
    if not isinstance(diag, dict):
        fail("eigen/diagnostics/solver.v1.json must be a JSON object")

    mag_order = diag.get("magnetization_order")
    pot_order = diag.get("potential_order")
    if mag_order != 1:
        fail(f"finite-layer solver.v1.json expected magnetization_order == 1, got {mag_order!r}")
    if pot_order not in (1, 2):
        fail(f"finite-layer solver.v1.json expected potential_order in {{1, 2}}, got {pot_order!r}")
    if pot_order == 1 and not diag.get("pyramid_cells_present", False) and diag.get("potential_order_reason") != "pyramid5_fallback":
        fail("finite-layer solver.v1.json reported potential_order == 1 without explicit pyramid fallback provenance")
    q_dofs = diag.get("q_dof_count")
    phi_dofs = diag.get("phi_dof_count")
    if isinstance(q_dofs, bool) or not isinstance(q_dofs, int) or q_dofs <= 0:
        fail(f"finite-layer solver.v1.json requires positive integer q_dof_count, got {q_dofs!r}")
    if isinstance(phi_dofs, bool) or not isinstance(phi_dofs, int) or phi_dofs <= 0:
        fail(f"finite-layer solver.v1.json requires positive integer phi_dof_count, got {phi_dofs!r}")
    if pot_order == 2 and phi_dofs <= (q_dofs // 2):
        fail(f"finite-layer P2 potential requires phi_dof_count ({phi_dofs}) > magnetic node count ({q_dofs // 2})")
    torque = diag.get("static_demag_p1_max_transverse_torque_a_per_m")
    if torque is None:
        fail("finite-layer solver.v1.json missing static_demag_p1_max_transverse_torque_a_per_m")
    if isinstance(torque, bool) or not isinstance(torque, (int, float)) or not math.isfinite(float(torque)) or float(torque) < 0.0:
        fail(f"invalid static_demag_p1_max_transverse_torque_a_per_m: {torque!r}")

    v2_path = root / "eigen" / "fourier_spectrum.v2.json"
    if not (effective_root / "eigen" / "fourier_spectrum.v2.json").is_file():
        fail(f"missing normalized Fourier spectrum v2: {v2_path}")

    v2 = json.loads(
        _read_artifact_bytes(
            v2_path,
            maximum_bytes=64 * 1024 * 1024,
            bundle_reader=bundle_reader,
            name="eigen/fourier_spectrum.v2.json",
        ).decode("utf-8")
    )
    if not isinstance(v2, dict) or v2.get("schema_version") != "eigen_fourier_spectrum.v2":
        fail("eigen/fourier_spectrum.v2.json must have schema_version == 'eigen_fourier_spectrum.v2'")
    components, _window = _fourier_metadata(v2)
    k_vecs = _fourier_k_vectors(v2.get("k_vectors_rad_per_m"), "fourier_spectrum.v2.json.k_vectors_rad_per_m")
    resolved_k = _fourier_resolve_k_grid(v2.get("k_grid"), len(k_vecs))
    _fourier_compare_k_vectors(
        resolved_k,
        k_vecs,
        "fourier_spectrum.v2.json k_grid vs k_vectors_rad_per_m",
    )

    modes_v2 = _fourier_mode_list(v2.get("modes"), "fourier_spectrum.v2.json.modes")
    if not modes_v2:
        fail("fourier_spectrum.v2.json requires non-empty modes array")
    seen_mode_indices: set[int] = set()
    for idx, mode_v2 in enumerate(modes_v2):
        prefix_v2 = f"fourier_spectrum.v2.json.modes[{idx}]"
        mode_index_v2 = require_non_negative_int(mode_v2.get("mode_index"), f"{prefix_v2}.mode_index")
        if mode_index_v2 in seen_mode_indices:
            fail(f"{prefix_v2}.mode_index duplicates a prior Fourier mode")
        seen_mode_indices.add(mode_index_v2)
        require_equal(mode_v2.get("mode_id"), f"mode-{mode_index_v2:04d}", f"{prefix_v2}.mode_id")
        require_finite_number(mode_v2.get("frequency_hz"), f"{prefix_v2}.frequency_hz")
        require_finite_number(mode_v2.get("frequency_imag_hz"), f"{prefix_v2}.frequency_imag_hz")
        _fourier_validate_mode(mode_v2, components, len(k_vecs), prefix_v2, v2=True)

    # V1 is a legacy, unnormalized projection without observable/window/region
    # metadata. Validate it independently when present, but do not use it as an
    # oracle for V2 values or require it for a V2 artifact.
    v1_path = root / "eigen" / "fourier_spectrum.v1.json"
    if (effective_root / "eigen" / "fourier_spectrum.v1.json").is_file():
        v1 = json.loads(
            _read_artifact_bytes(
                v1_path,
                maximum_bytes=64 * 1024 * 1024,
                bundle_reader=bundle_reader,
                name="eigen/fourier_spectrum.v1.json",
            ).decode("utf-8")
        )
        if not isinstance(v1, dict) or v1.get("schema_version") != "eigen_fourier_spectrum.v1":
            fail("eigen/fourier_spectrum.v1.json must have schema_version == 'eigen_fourier_spectrum.v1'")
        require_equal(v1.get("weighting"), "fem_volume", "fourier_spectrum.v1.json.weighting")
        v1_components = _fourier_components(v1.get("components"), "fourier_spectrum.v1.json.components")
        v1_k_vecs = _fourier_k_vectors(
            v1.get("k_vectors_rad_per_m"), "fourier_spectrum.v1.json.k_vectors_rad_per_m"
        )
        modes_v1 = _fourier_mode_list(v1.get("modes"), "fourier_spectrum.v1.json.modes")
        seen_v1_mode_indices: set[int] = set()
        for idx, mode_v1 in enumerate(modes_v1):
            prefix_v1 = f"fourier_spectrum.v1.json.modes[{idx}]"
            mode_index_v1 = require_non_negative_int(mode_v1.get("mode_index"), f"{prefix_v1}.mode_index")
            if mode_index_v1 in seen_v1_mode_indices:
                fail(f"{prefix_v1}.mode_index duplicates a prior Fourier mode")
            seen_v1_mode_indices.add(mode_index_v1)
            require_finite_number(mode_v1.get("frequency_hz"), f"{prefix_v1}.frequency_hz")
            require_finite_number(mode_v1.get("frequency_imag_hz"), f"{prefix_v1}.frequency_imag_hz")
            _fourier_validate_mode(
                mode_v1, v1_components, len(v1_k_vecs), prefix_v1, v2=False
            )
    return {
        "magnetization_order": mag_order,
        "potential_order": pot_order,
        "q_dof_count": q_dofs,
        "phi_dof_count": phi_dofs,
        "fourier_v2_k_count": len(k_vecs),
        "fourier_v2_mode_count": len(modes_v2),
    }


def _fourier_vector3(value: object, name: str) -> list[float]:
    if not isinstance(value, list) or len(value) != 3:
        fail(f"{name} must be a three-element array")
    return [require_finite_number(item, f"{name}[{axis}]") for axis, item in enumerate(value)]


def _fourier_k_vectors(value: object, name: str) -> list[list[float]]:
    if not isinstance(value, list) or not value:
        fail(f"{name} must be a non-empty array")
    return [_fourier_vector3(item, f"{name}[{index}]") for index, item in enumerate(value)]


def _fourier_mode_list(value: object, name: str) -> list[dict]:
    if not isinstance(value, list) or any(not isinstance(item, dict) for item in value):
        fail(f"{name} must be an object array")
    return value


def _fourier_resolve_k_grid(grid: object, count: int) -> list[list[float]]:
    name = "fourier_spectrum.v2.json.k_grid"
    if not isinstance(grid, dict):
        fail(f"{name} must be an object")
    kind = grid.get("kind")
    if kind == "explicit":
        vectors = _fourier_k_vectors(grid.get("k_vectors_rad_per_m"), f"{name}.k_vectors_rad_per_m")
        if len(vectors) != count:
            fail(f"{name} vector count disagrees with emitted k vectors")
        return vectors
    if kind == "line":
        direction = _fourier_vector3(grid.get("direction"), f"{name}.direction")
        norm = math.hypot(*direction)
        lo = require_finite_number(grid.get("k_min_rad_per_m"), f"{name}.k_min_rad_per_m")
        hi = require_finite_number(grid.get("k_max_rad_per_m"), f"{name}.k_max_rad_per_m")
        n = require_non_negative_int(grid.get("count"), f"{name}.count")
        if norm <= 1.0e-15 or lo > hi or n != count or n < 1:
            fail(f"{name} has invalid direction, bounds, or count")
        unit = [x / norm for x in direction]
        scalars = [0.5 * (lo + hi)] if n == 1 else [lo + i * (hi - lo) / (n - 1) for i in range(n)]
        return [[x * k for x in unit] for k in scalars]
    if kind == "plane":
        origin = _fourier_vector3(grid.get("origin_rad_per_m"), f"{name}.origin_rad_per_m")
        e1, e2 = _fourier_vector3(grid.get("e1"), f"{name}.e1"), _fourier_vector3(grid.get("e2"), f"{name}.e2")
        n1, n2 = (require_non_negative_int(grid.get(key), f"{name}.{key}") for key in ("n1", "n2"))
        bounds = [require_finite_number(grid.get(key), f"{name}.{key}") for key in (
            "k1_min_rad_per_m", "k1_max_rad_per_m", "k2_min_rad_per_m", "k2_max_rad_per_m"
        )]
        norm1, norm2 = math.hypot(*e1), math.hypot(*e2)
        cross = [e1[1]*e2[2]-e1[2]*e2[1], e1[2]*e2[0]-e1[0]*e2[2], e1[0]*e2[1]-e1[1]*e2[0]]
        if (n1 < 1 or n2 < 1 or n1*n2 != count or n1*n2 > 1_000_000
                or norm1 <= 1.0e-15 or norm2 <= 1.0e-15
                or math.hypot(*cross) <= 1.0e-9*norm1*norm2
                or bounds[0] > bounds[1] or bounds[2] > bounds[3]):
            fail(f"{name} has invalid axes, bounds, or sample counts")
        u1, u2 = ([x/norm1 for x in e1], [x/norm2 for x in e2])
        at = lambda i, n, lo, hi: 0.5*(lo+hi) if n == 1 else lo+i*(hi-lo)/(n-1)
        return [[origin[a] + at(i,n1,bounds[0],bounds[1])*u1[a] + at(j,n2,bounds[2],bounds[3])*u2[a]
                 for a in range(3)] for j in range(n2) for i in range(n1)]
    fail(f"{name}.kind must be line, explicit, or plane")


def _fourier_compare_k_vectors(actual: list[list[float]], expected: list[list[float]], name: str) -> None:
    if len(actual) != len(expected):
        fail(f"{name} length mismatch")
    for i, (left, right) in enumerate(zip(actual, expected)):
        for axis, (a, b) in enumerate(zip(left, right)):
            if not math.isclose(a, b, rel_tol=1.0e-12, abs_tol=1.0e-12):
                fail(f"{name}[{i}][{axis}] disagrees: {a!r} vs {b!r}")


def _fourier_components(value: object, name: str) -> list[str]:
    if (not isinstance(value, list) or not value
            or any(not isinstance(component, str) or component not in {"x", "y", "z"} for component in value)
            or len(set(value)) != len(value)):
        fail(f"{name} must be a unique non-empty subset of x, y, z")
    return value


def _fourier_metadata(v2: dict) -> tuple[list[str], str]:
    prefix = "fourier_spectrum.v2.json"
    require_equal(v2.get("weighting"), "fem_volume", f"{prefix}.weighting")
    require_equal(v2.get("normalization"), "v2_volume_weighted_mean", f"{prefix}.normalization")
    require_equal(v2.get("phase_convention"), "exp_minus_i_k_dot_r_minus_r0", f"{prefix}.phase_convention")
    observable = require_non_empty_string(v2.get("observable"), f"{prefix}.observable")
    unit = {"delta_m": "1", "delta_M": "A/m"}.get(observable)
    if unit is None:
        fail(f"{prefix}.observable must be delta_m or delta_M")
    require_equal(v2.get("observable_unit"), unit, f"{prefix}.observable_unit")
    window = require_non_empty_string(v2.get("window"), f"{prefix}.window")
    if window not in {"uniform", "hann", "tukey"}:
        fail(f"{prefix}.window is unsupported")
    region = v2.get("region_id")
    if region is not None and (not isinstance(region, str) or not region.strip()):
        fail(f"{prefix}.region_id must be null or a non-empty string")
    _fourier_vector3(v2.get("phase_origin_m"), f"{prefix}.phase_origin_m")
    if require_finite_number(v2.get("total_weight_m3"), f"{prefix}.total_weight_m3") <= 0.0:
        fail(f"{prefix}.total_weight_m3 must be positive")
    components = _fourier_components(v2.get("components"), f"{prefix}.components")
    return components, window


def _fourier_arrays(mode: dict, field: str, components: list[str], nk: int, name: str) -> dict[str, list[float]]:
    payload = mode.get(field)
    if not isinstance(payload, dict) or set(payload) != set(components):
        fail(f"{name}.{field} keys must exactly match components")
    result = {}
    for component in components:
        values = payload[component]
        if not isinstance(values, list) or len(values) != nk:
            fail(f"{name}.{field}.{component} length mismatch")
        result[component] = [require_finite_number(v, f"{name}.{field}.{component}[{i}]") for i, v in enumerate(values)]
    return result


def _fourier_close(actual: float, expected: float, name: str) -> None:
    if not math.isclose(actual, expected, rel_tol=1.0e-9, abs_tol=1.0e-300):
        fail(f"{name}: got {actual!r}, expected {expected!r}")


def _fourier_validate_mode(mode: dict, components: list[str], nk: int, name: str, *, v2: bool) -> None:
    total = mode.get("intensity_total")
    if not isinstance(total, list) or len(total) != nk:
        fail(f"{name}.intensity_total length mismatch")
    total = [require_finite_number(v, f"{name}.intensity_total[{i}]") for i, v in enumerate(total)]
    by_component = _fourier_arrays(mode, "intensity_by_component", components, nk, name)
    for i, value in enumerate(total):
        powers = [by_component[c][i] for c in components]
        if value < 0.0 or any(power < 0.0 for power in powers):
            fail(f"{name}.intensity_total and component intensities must be non-negative")
        _fourier_close(value, sum(powers), f"{name}.intensity_total[{i}]")
    real, imag = mode.get("amplitudes_real_by_component"), mode.get("amplitudes_imag_by_component")
    if (real is None) != (imag is None):
        fail(f"{name} must publish both real and imaginary component amplitudes")
    if real is None:
        return
    real = _fourier_arrays(mode, "amplitudes_real_by_component", components, nk, name)
    imag = _fourier_arrays(mode, "amplitudes_imag_by_component", components, nk, name)
    for c in components:
        for i, (re, im) in enumerate(zip(real[c], imag[c])):
            _fourier_close(by_component[c][i], re*re + im*im, f"{name}.intensity_by_component.{c}[{i}]")
if __name__ == "__main__":
    raise SystemExit(main())
