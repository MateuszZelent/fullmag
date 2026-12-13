"""FullMagValid v3 Python Execution Harness.

Provides a lightweight, stdlib-only helper imported by generated and user-edited
Fullmag solver study scripts so every variant receives structured solver
configuration (discretization, device, precision, FEM demag/Airbox, integrator,
sweep point) and emits canonical observables, time/space series, resolved
solver provenance, and experiment fidelity checks.
"""
from __future__ import annotations

import csv
import datetime as _dt
import hashlib
import inspect
import json
import math
import os
import pickle
import re
import runpy
import shutil
import struct
import subprocess
import sys
import tempfile
import zlib
from collections.abc import Mapping
from pathlib import Path
from types import SimpleNamespace
from typing import Any, Callable

FDM_CUDA_FP32_PRECISION_POLICY_ID = (
    "fullmag.fdm.cuda.precision.single_storage_fp64_reduction.v1"
)

_SI_UNIT_MULTIPLIERS: dict[str, float] = {
    "fs": 1e-15,
    "ps": 1e-12,
    "ns": 1e-9,
    "us": 1e-6,
    "\u00b5s": 1e-6,
    "\u03bcs": 1e-6,
    "ms": 1e-3,
    "s": 1.0,
    "nm": 1e-9,
    "um": 1e-6,
    "\u00b5m": 1e-6,
    "\u03bcm": 1e-6,
    "mm": 1e-3,
    "m": 1.0,
    "GHz": 1e9,
    "MHz": 1e6,
    "kHz": 1e3,
    "Hz": 1.0,
    "mT": 1e-3,
    "uT": 1e-6,
    "\u00b5T": 1e-6,
    "\u03bcT": 1e-6,
    "T": 1.0,
}

_SI_UNIT_MULTIPLIERS_LOWER: dict[str, float] = {
    k.lower(): v for k, v in _SI_UNIT_MULTIPLIERS.items()
}

_SCALAR_WITH_UNIT_RE = re.compile(
    r"^([+-]?(?:\d+(?:\.\d*)?|\.\d+)(?:[eE][+-]?\d+)?)\s*([A-Za-z\u00b5\u03bc]*)$"
)


def _lookup_si_multiplier(unit: str | None) -> float | None:
    if unit is None:
        return None
    cleaned = unit.strip()
    if not cleaned:
        return None
    if cleaned in _SI_UNIT_MULTIPLIERS:
        return _SI_UNIT_MULTIPLIERS[cleaned]
    return _SI_UNIT_MULTIPLIERS_LOWER.get(cleaned.lower())


def _parse_optional_float(raw: str | None) -> float | None:
    """Parse a scalar string with optional SI unit suffix into SI base float."""
    if raw is None:
        return None
    text = raw.strip()
    if not text:
        return None
    match = _SCALAR_WITH_UNIT_RE.match(text)
    if not match:
        return None
    num_str, unit_str = match.group(1), match.group(2)
    try:
        val = float(num_str)
    except ValueError:
        return None
    if not math.isfinite(val):
        return None
    if not unit_str:
        return val
    mult = _lookup_si_multiplier(unit_str)
    if mult is None:
        return None
    scaled = val * mult
    return scaled if math.isfinite(scaled) else None


def _infer_profile_requirements(profile_raw: str | None) -> dict[str, str]:
    """Extract explicit device/discretization hints from TESTLAB_REQUESTED_PROFILE."""
    profile = (profile_raw or "").strip().lower()
    if not profile:
        return {}
    out: dict[str, str] = {}
    if "gpu" in profile or "cuda" in profile:
        out["device"] = "gpu"
    elif "cpu" in profile:
        out["device"] = "cpu"
    if "fem" in profile:
        out["discretization"] = "fem"
    elif "fdm" in profile:
        out["discretization"] = "fdm"
    return out


def _load_explicit_solver_requirements() -> dict[str, Any]:
    """Load ONLY explicitly requested solver parameters without inventing defaults."""
    explicit: dict[str, Any] = {}
    raw_json = os.environ.get("FULLMAGVALID_SOLVER_SPEC_JSON", "").strip()
    if raw_json:
        try:
            parsed = json.loads(raw_json)
            if isinstance(parsed, dict):
                for k, v in parsed.items():
                    if v is not None and str(v).strip() != "":
                        explicit[k] = v
        except json.JSONDecodeError:
            pass

    for env_key, spec_key in (
        ("FULLMAGVALID_SOLVER_ENGINE", "engine"),
        ("FULLMAGVALID_DISCRETIZATION", "discretization"),
        ("FULLMAGVALID_DEVICE", "device"),
        ("FULLMAGVALID_PRECISION", "precision"),
        ("FULLMAGVALID_EXECUTION_MODE", "execution_mode"),
        ("FULLMAGVALID_FEM_DEMAG", "fem_demag"),
        ("FULLMAGVALID_INTEGRATOR", "integrator"),
        ("FULLMAGVALID_RELAXATION", "relaxation"),
        ("FULLMAGVALID_SWEEP_PARAM", "sweep_param_name"),
        ("FULLMAGVALID_SWEEP_VALUE", "sweep_param_value"),
    ):
        val = os.environ.get(env_key, "").strip()
        if val:
            explicit[spec_key] = val

    lane = os.environ.get("TESTLAB_REQUESTED_LANE", "").strip().lower()
    if lane in ("fdm_cpu", "fdm_gpu", "fem_cpu", "fem_gpu"):
        disc_part, dev_part = lane.split("_", 1)
        explicit.setdefault("discretization", disc_part)
        explicit.setdefault("device", dev_part)

    for k, v in _infer_profile_requirements(os.environ.get("TESTLAB_REQUESTED_PROFILE")).items():
        explicit.setdefault(k, v)

    return explicit


def load_solver_spec() -> dict[str, Any]:
    """Load requested SolverExecutionSpec from FullMagValid worker environment."""
    spec: dict[str, Any] = _load_explicit_solver_requirements()

    spec.setdefault("engine", "fullmag")
    spec.setdefault("discretization", "fdm")
    spec.setdefault("device", "cpu")
    spec.setdefault("precision", "double")
    spec.setdefault("execution_mode", "strict")

    if spec.get("sweep_param_numeric") is None and spec.get("sweep_param_value") is not None:
        parsed_si = _parse_optional_float(str(spec["sweep_param_value"]))
        spec["sweep_param_numeric"] = parsed_si
        if parsed_si is not None:
            spec["sweep_param_si"] = parsed_si
    elif spec.get("sweep_param_si") is None and spec.get("sweep_param_numeric") is not None:
        try:
            raw_num = float(spec["sweep_param_numeric"])
            if math.isfinite(raw_num):
                unit_mult = _lookup_si_multiplier(
                    str(spec["sweep_param_unit"]) if spec.get("sweep_param_unit") is not None else None
                )
                if unit_mult is not None:
                    spec["sweep_param_si"] = raw_num * unit_mult
                elif spec.get("sweep_param_value") is not None:
                    parsed_val = _parse_optional_float(str(spec["sweep_param_value"]))
                    spec["sweep_param_si"] = parsed_val if parsed_val is not None else raw_num
                else:
                    spec["sweep_param_si"] = raw_num
        except (TypeError, ValueError):
            pass

    return spec


def record_fidelity_check(
    checks: list[dict[str, Any]],
    *,
    check_id: str,
    label: str,
    expected: Any,
    observed: Any,
    passed: bool,
    severity: str = "error",
    source_line: int | None = None,
    detail: str | None = None,
) -> dict[str, Any]:
    """Append a structured experiment fidelity check record."""
    item: dict[str, Any] = {
        "check_id": check_id,
        "label": label,
        "expected": expected,
        "observed": observed,
        "passed": bool(passed),
        "severity": "warning" if severity == "warning" else "error",
    }
    if source_line is not None:
        item["source_line"] = int(source_line)
    if detail is not None:
        item["detail"] = str(detail)
    checks.append(item)
    return item


def _compute_fidelity_status(checks: list[dict[str, Any]]) -> str:
    if not checks:
        return "not_applicable"
    if any((not c.get("passed", False)) and c.get("severity", "error") != "warning" for c in checks):
        return "diverged"
    if any((not c.get("passed", False)) and c.get("severity") == "warning" for c in checks):
        return "warning"
    return "verified"


def _resolve_lane(resolved: dict[str, Any] | None) -> str | None:
    if not resolved:
        return None
    disc = str(resolved.get("discretization") or "").strip().lower()
    dev = str(resolved.get("device") or "").strip().lower()
    if disc not in ("fdm", "fdm_multilayer", "fem") or dev not in ("cpu", "gpu"):
        return None
    disc_prefix = "fem" if disc == "fem" else "fdm"
    return f"{disc_prefix}_{dev}"


def _precision_policy_id(resolved: dict[str, Any] | None) -> str | None:
    if not resolved:
        return None
    disc = str(resolved.get("discretization") or "").strip().lower()
    dev = str(resolved.get("device") or "").strip().lower()
    prec = str(resolved.get("precision") or "").strip().lower()
    if not disc or not dev or not prec:
        return None
    if disc != "fem" and dev == "gpu" and prec == "single":
        return FDM_CUDA_FP32_PRECISION_POLICY_ID
    return "full_double.v1"


def save_study_results(
    *,
    out_dir: str | Path,
    spec: dict[str, Any],
    observables: dict[str, Any],
    series: dict[str, Any] | None = None,
    fidelity_checks: list[dict[str, Any]] | None = None,
    resolved_spec: dict[str, Any] | None = None,
    target_execution_id: str | None = None,
    build_identity: dict[str, Any] | None = None,
    unsupported_reason: str | None = None,
) -> Path:
    """Persist observables.json, optional series.json, and fullmag_execution.json.

    Never fabricates ``resolved_solver_spec`` from requested ``spec``: callers must
    pass exact runtime provenance via ``resolved_spec``, otherwise
    ``resolved_solver_spec`` is recorded as ``None`` (unverified provenance).
    """
    _ = spec  # Requested spec is intentionally never copied into resolved provenance.
    target = Path(out_dir)
    target.mkdir(parents=True, exist_ok=True)

    (target / "observables.json").write_text(
        json.dumps(observables, indent=2, sort_keys=True) + "\n",
        encoding="utf-8",
    )

    if series is not None:
        (target / "series.json").write_text(
            json.dumps(series, indent=2) + "\n",
            encoding="utf-8",
        )

    checks = list(fidelity_checks or [])
    effective_resolved: dict[str, Any] | None = None
    if isinstance(resolved_spec, dict) and len(resolved_spec) > 0:
        effective_resolved = dict(resolved_spec)
        derived_policy = _precision_policy_id(effective_resolved)
        if derived_policy is not None:
            effective_resolved.setdefault("fdm_precision_policy", derived_policy)

    resolved_exec_id = (
        str(target_execution_id).strip()
        if isinstance(target_execution_id, str) and target_execution_id.strip()
        else None
    )
    fallback_env_exec_id = os.environ.get("TESTLAB_TARGET_EXECUTION_ID", "").strip() or None
    effective_exec_id = resolved_exec_id or fallback_env_exec_id

    exec_payload: dict[str, Any] = {
        "target_execution_id": effective_exec_id,
        "build_identity": build_identity,
        **(
            {"run_id": resolved_exec_id}
            if resolved_exec_id and not resolved_exec_id.startswith("exec_")
            else {}
        ),
        "resolved_lane": _resolve_lane(effective_resolved),
        "resolved_solver_spec": effective_resolved,
        **(
            {"host_node_id": effective_resolved["host_node_id"]}
            if isinstance(effective_resolved, dict) and effective_resolved.get("host_node_id")
            else {}
        ),
        **(
            {"confirmed_gpu_uuid": effective_resolved["gpu_uuid"]}
            if isinstance(effective_resolved, dict) and effective_resolved.get("gpu_uuid")
            else {}
        ),
        **(
            {
                "confirmed_gpu_model": effective_resolved.get("gpu_model")
                or effective_resolved.get("gpu_name")
            }
            if isinstance(effective_resolved, dict)
            and (effective_resolved.get("gpu_model") or effective_resolved.get("gpu_name"))
            else {}
        ),
        "provenance_verified": effective_resolved is not None,
        "fidelity_status": _compute_fidelity_status(checks),
        "fidelity_checks": checks,
        "unsupported_reason": unsupported_reason,
        "recorded_at_utc": _dt.datetime.now(_dt.timezone.utc).isoformat(),
    }
    exec_path = target / "fullmag_execution.json"
    exec_path.write_text(json.dumps(exec_payload, indent=2) + "\n", encoding="utf-8")
    return exec_path


def _extract_attr_float(obj: Any, *names: str) -> float | None:
    for name in names:
        val = getattr(obj, name, None)
        if val is None and isinstance(obj, dict):
            val = obj.get(name)
        if val is not None:
            try:
                f = float(val)
                if math.isfinite(f):
                    return f
            except (TypeError, ValueError):
                continue
    return None


def _enum_lower(value: Any, default: str = "") -> str:
    if value is None or callable(value):
        return default
    raw = getattr(value, "value", value)
    text = str(raw).strip().lower()
    return text or default


def _normalize_device_token(raw: str | None) -> str | None:
    token = (raw or "").strip().lower()
    if not token or token == "auto":
        return None
    if "gpu" in token or "cuda" in token:
        return "gpu"
    if "cpu" in token:
        return "cpu"
    return None


def _normalize_backend_token(raw: str | None) -> str | None:
    token = (raw or "").strip().lower()
    if not token or token == "auto":
        return None
    if "fem" in token:
        return "fem"
    if "fdm" in token or "cpu_reference" in token or "cuda_" in token:
        return "fdm"
    return None


def _read_json_dict(path: Path) -> dict[str, Any] | None:
    try:
        if not path.is_file():
            return None
        parsed = json.loads(path.read_text(encoding="utf-8"))
        return parsed if isinstance(parsed, dict) else None
    except Exception:
        return None


def _verify_run_artifact_attestation(
    root: Path,
    metadata_path: Path,
    *,
    expected_run_id: str | None = None,
) -> str:
    """Verify fullmag.run_artifact_attestation.v1 and bind metadata.json by SHA-256."""
    attestation_path = root / ".fullmag-run-artifacts.v1.json"
    if attestation_path.is_symlink() or not attestation_path.is_file():
        raise RuntimeError(f"Invalid native run artifact attestation file in {root}")
    if metadata_path.is_symlink() or not metadata_path.is_file():
        raise RuntimeError(f"Missing or invalid native metadata file {metadata_path}")
    attestation = _read_json_dict(attestation_path) or {}
    if (
        attestation.get("schema") != "fullmag.run_artifact_attestation.v1"
        or attestation.get("status") != "completed"
        or attestation.get("exit_code") != 0
    ):
        raise RuntimeError(f"Invalid native run artifact attestation in {root}")
    run_id = attestation.get("run_id")
    if not isinstance(run_id, str) or not run_id.strip() or run_id.startswith("exec_"):
        raise RuntimeError(f"Invalid native attested run ID in {root}")
    if expected_run_id is not None and run_id != expected_run_id:
        raise RuntimeError(
            f"Native run artifact attestation run_id {run_id!r} disagrees with storage receipt {expected_run_id!r} in {root}"
        )
    meta_rel = attestation.get("metadata_relative_path")
    if not isinstance(meta_rel, str) or not meta_rel.strip():
        raise RuntimeError(f"Missing metadata_relative_path in native attestation in {root}")
    attested_meta_path = (root / meta_rel).resolve()
    if attested_meta_path != metadata_path.resolve() or root not in attested_meta_path.parents:
        raise RuntimeError(f"Native attestation metadata path mismatch in {root}")
    expected_sha = attestation.get("metadata_sha256")
    if not isinstance(expected_sha, str) or not re.fullmatch(r"[a-fA-F0-9]{64}", expected_sha):
        raise RuntimeError(f"Invalid metadata_sha256 in native attestation in {root}")
    actual_sha = hashlib.sha256(metadata_path.read_bytes()).hexdigest()
    if actual_sha != expected_sha.lower():
        raise RuntimeError(
            f"Native metadata SHA-256 mismatch in {root} (expected={expected_sha.lower()}, actual={actual_sha})"
        )
    return run_id


def _native_storage_identity(
    root: Path,
    metadata: dict[str, Any],
    *,
    metadata_path: Path | None = None,
) -> tuple[str | None, bool]:
    """Return the lease's run ID and whether its metadata belongs to the same output."""
    problem_meta = metadata.get("problem_meta", {})
    runtime = problem_meta.get("runtime_metadata", {}) if isinstance(problem_meta, dict) else None
    if not isinstance(runtime, dict):
        raise RuntimeError(f"Invalid native runtime metadata in {root}")
    embedded = runtime.get("resolved_output_storage")
    receipt_path = root / "output-storage.json"
    attestation_path = root / ".fullmag-run-artifacts.v1.json"
    effective_meta_path = metadata_path if metadata_path is not None else (root / "metadata.json")
    if not receipt_path.exists():
        if attestation_path.exists() or attestation_path.is_symlink():
            run_id = _verify_run_artifact_attestation(root, effective_meta_path)
            if embedded is not None:
                if (
                    not isinstance(embedded, dict)
                    or embedded.get("run_id") != run_id
                    or (
                        embedded.get("output_dir") is not None
                        and Path(str(embedded.get("output_dir"))).resolve() != root
                    )
                ):
                    raise RuntimeError(f"Native metadata disagrees with the run artifact attestation in {root}")
            return run_id, True
        # Older native outputs predate both storage pointers; their solver fields remain useful.
        return None, embedded is None
    receipt = _read_json_dict(receipt_path) or {}
    resolved = receipt.get("resolved")
    if (
        receipt.get("schema") != "fullmag.output_storage.resolved.v1"
        or receipt.get("state") != "succeeded"
        or not isinstance(resolved, dict)
    ):
        raise RuntimeError(f"Invalid native output storage receipt in {root}")
    run_id = resolved.get("run_id")
    if (not isinstance(run_id, str) or not run_id.strip() or run_id.startswith("exec_")
            or resolved.get("output_dir") != str(root)):
        raise RuntimeError(f"Native run ID or output directory mismatch in {root}")
    if attestation_path.exists() or attestation_path.is_symlink():
        _verify_run_artifact_attestation(root, effective_meta_path, expected_run_id=run_id)
    if embedded is None:
        return run_id, False
    if (not isinstance(embedded, dict) or embedded.get("run_id") != run_id
            or embedded.get("output_dir") != str(root)):
        raise RuntimeError(f"Native metadata disagrees with the output storage receipt in {root}")
    return run_id, True


# Old native metadata has the executed engine but no final execution_resolution.
_LEGACY_ENGINE_LANES = {
    ("fdm", "cpu"): {"cpu_reference", "fdm_cpu_reference", "fdm_cpu_native_hpc", "cpu_reference_multilayer"},
    ("fdm", "gpu"): {"cuda_fdm", "fdm_cuda", "cuda_fdm_charge_only", "fdm_gpu_native", "cuda_assisted_multilayer",
                     "cuda_native_multilayer_convolution", "cuda_native_multilayer_single_grid", "cuda_native_multilayer_demag_v2"},
    ("fem", "cpu"): {"fem_cpu_native", "native_fem_cpu", "fem_cpu_baseline_internal", "fem_eigen_cpu_baseline",
                     "native_fem.frequency_domain.production_cpu", "runner.frequency_response_test", "runner.dense_block_real_validation"},
    ("fem", "gpu"): {"fem_native_gpu", "fem_eigen_native_gpu", "native_fem.frequency_domain.production_gpu"},
}


def _native_build_identity(metadata: dict[str, Any]) -> dict[str, str | None] | None:
    raw = metadata.get("build_identity")
    if not isinstance(raw, dict):
        return None
    commit = raw.get("git_commit")
    built = raw.get("built_at_utc")
    if not isinstance(commit, str) or not re.fullmatch(r"[a-f0-9]{7,40}", commit):
        return None
    if not isinstance(built, str) or not re.fullmatch(r"\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}Z", built):
        return None
    snapshot = raw.get("source_snapshot_sha256")
    worktree = raw.get("worktree_state")
    return {"git_commit": commit, "built_at_utc": built,
            "source_snapshot_sha256": snapshot if isinstance(snapshot, str) and re.fullmatch(r"[a-f0-9]{64}", snapshot) else None,
            "worktree_state": worktree if worktree in ("clean", "dirty", "unknown") else None}


def _energy_mesh(metadata: dict[str, Any], plan: dict[str, Any]) -> dict[str, Any] | None:
    """Keep the executed grid or the physical extent and identity of the FEM film."""
    layout = metadata.get("artifact_layout")
    if not isinstance(layout, dict) or layout.get("backend") != plan.get("kind"):
        return None
    if plan.get("kind") == "fdm":
        grid = plan.get("grid")
        if (isinstance(grid, dict) and grid.get("cells") == layout.get("grid_cells")
                and plan.get("cell_size") == layout.get("cell_size")):
            return {"cells": grid.get("cells"), "cell_m": plan.get("cell_size"),
                    "active_cells": layout.get("active_cell_count")}
    elif plan.get("kind") == "fem":
        mesh = metadata.get("mesh")
        key = layout.get("topology_fingerprint")
        geometry = plan.get("mesh")
        if (not isinstance(key, str) or not key.strip() or not isinstance(mesh, dict)
                or mesh.get("topology_fingerprint") != key or not isinstance(geometry, dict)):
            return None
        nodes, markers = geometry.get("nodes"), geometry.get("element_markers")
        if (not isinstance(nodes, list) or not nodes or not isinstance(markers, list) or not markers
                or not len(nodes) == mesh.get("node_count") == layout.get("n_nodes")
                or not len(markers) == mesh.get("element_count") == layout.get("n_elements")
                or any(_finite_vector(node) is None for node in nodes)):
            return None
        size = [max(p[i] for p in nodes) - min(p[i] for p in nodes) for i in range(3)]
        if not all(map(math.isfinite, size)):
            return None
        # Element marker zero denotes air in the native FEM mesh.
        return {"topology_fingerprint": key, "size_m": size,
                "magnetic_only": all(type(marker) is int and marker > 0 for marker in markers)}
    return None


def _read_native_stage_provenance(
    result: Any, stage_dir: Path | None = None, *, energy_steps: list[Any] | None = None,
    probe_request: dict[str, str] | None = None, probe_origin_s: float = 0.0,
) -> dict[str, Any]:
    """Use the final native metadata from the one directory selected by Simulation.run."""
    observed = dict.fromkeys(("backend", "device", "precision", "mode", "execution_engine", "integrator",
                              "fem_demag", "gpu_uuid", "gpu_model", "run_id", "fallback_reason"))
    observed["build_identity"] = None
    observed["fallback_occurred"] = False
    selected = getattr(result, "output_dir", None) if result is not None else stage_dir
    if not isinstance(selected, (str, Path)) or not str(selected).strip():
        return observed
    root = Path(selected).resolve()
    # Direct native runs use a flat result. Managed Zarr sessions and fullmag-bin put final metadata under artifacts.
    metadata_path = root / "metadata.json"
    if not metadata_path.exists() and (
        (root / "fullmag-run.json").is_file() or (root / ".fullmag-run-artifacts.v1.json").is_file()
    ):
        metadata_path = root / "artifacts" / "metadata.json"
    metadata = _read_json_dict(metadata_path) or {}
    run_id, metadata_bound = _native_storage_identity(root, metadata, metadata_path=metadata_path)
    observed["run_id"] = run_id
    probe_evidence = {}
    if probe_request is not None:
        # Keep the sample from the exact metadata selected by the receipt or attestation.
        # A second directory search could otherwise pick up a different execution.
        runtime = metadata.get("problem_meta", {}).get("runtime_metadata", {})
        accepted = metadata.get("accepted_solver_steps")
        origin = runtime.get("stage_start_time_s", 0.0)
        rows = metadata.get("scalar_rows", 1)
        if (not metadata_bound or not run_id or metadata.get("status") != "completed"
                or runtime.get("static_field_probe") != probe_request
                or type(origin) not in (int, float) or origin != probe_origin_s
                or type(accepted) is not int or accepted != 0
                or type(rows) is not int or rows != 1
                or not isinstance(metadata.get("static_field_probe"), dict)):
            raise RuntimeError(f"Missing or inconsistent bound native static field probe in {root}")
        probe_evidence = {
            "static_field_probe": metadata["static_field_probe"],
            "accepted_solver_steps": accepted,
        }
    if metadata.get("status") not in (None, "completed"):
        raise RuntimeError(f"Native execution did not complete in {root}")
    native = metadata.get("execution_provenance")
    if metadata.get("status") is None or not metadata_bound or not isinstance(native, dict):
        return observed
    engine = _enum_lower(native.get("execution_engine"))
    precision = _enum_lower(native.get("precision"))
    if not engine or not precision:
        return observed
    resolution = native.get("execution_resolution")
    engine_lane = next((lane for lane, engines in _LEGACY_ENGINE_LANES.items() if engine in engines), None)
    if resolution is None:
        if engine_lane is None:
            raise RuntimeError(f"Unknown native execution engine {engine!r} in {root}")
        backend, device = engine_lane
        mode = None
        fallback = native.get("resolved_fallback") or {}
        if not isinstance(fallback, dict):
            raise RuntimeError(f"Invalid native fallback record in {root}")
        fallback_occurred = fallback.get("occurred") is True
        fallback_reason = fallback.get("reason")
    else:
        actual = resolution.get("resolved_execution") if isinstance(resolution, dict) else None
        if not isinstance(actual, dict) or not isinstance(resolution.get("fallback_occurred"), bool):
            return observed
        backend, device = actual.get("backend"), actual.get("device")
        if not backend or not device or not actual.get("precision"):
            return observed
        if (not engine or backend not in {"fdm", "fem"} or device not in {"cpu", "gpu"}
                or (engine_lane and engine_lane != (backend, device)) or actual.get("precision") != precision):
            raise RuntimeError(f"Native execution resolution disagrees with engine or precision in {root}")
        mode = actual.get("mode")
        fallback_occurred = resolution["fallback_occurred"]
        fallback_reason = resolution.get("fallback_reason")
    if precision not in {"single", "double"}:
        raise RuntimeError(f"Invalid native execution precision in {root}")

    selection = native.get("gpu_selection") or {}
    if not isinstance(selection, dict):
        raise RuntimeError(f"Invalid native GPU selection in {root}")
    gpu_uuid = selection.get("resolved_gpu_uuid") if device == "gpu" else None
    gpu_model = (selection.get("resolved_gpu_name") or native.get("device_name")) if device == "gpu" else None
    if gpu_uuid is not None and (
        not isinstance(gpu_uuid, str) or not gpu_uuid.strip() or gpu_uuid.startswith(("node:", "-"))
    ):
        raise RuntimeError(f"Invalid resolved GPU UUID in {root}")
    if gpu_model is not None and (not isinstance(gpu_model, str) or not gpu_model.strip()):
        raise RuntimeError(f"Invalid resolved GPU model in {root}")
    demag = metadata.get("demag_runtime") or {}
    fem_demag = None
    if backend == "fem" and isinstance(demag, dict):
        if demag.get("model") == "fredkin_koehler":
            fem_demag = "fredkin_koehler"
        elif demag.get("model") == "airbox" and demag.get("boundary_variant") in ("robin", "dirichlet"):
            fem_demag = "poisson_" + demag["boundary_variant"]
    plan = metadata.get("execution_plan")
    backend_plan = plan.get("backend_plan") if isinstance(plan, dict) else None
    material = backend_plan.get("material") if isinstance(backend_plan, dict) else None
    damping = material.get("damping") if isinstance(material, dict) else None
    initial_sample = None
    if (backend == "fem" and run_id and energy_steps
            and (_extract_attr_float(energy_steps[0], "time", "t") or 0.) > 0):
        initial_sample = _read_fem_initial_sample(metadata_path.parent, metadata, energy_steps)
    return {
        **probe_evidence,
        "initial_sample": initial_sample,
        "energy_mesh": _energy_mesh(metadata, backend_plan)
        if energy_steps is not None and isinstance(backend_plan, dict) else None,
        "planned_integrator": backend_plan.get("integrator") if isinstance(backend_plan, dict) else None,
        "fixed_timestep": backend_plan.get("fixed_timestep") if isinstance(backend_plan, dict) else None,
        "gamma": _extract_attr_float(backend_plan, "gyromagnetic_ratio"),
        # Reference FDM and CUDA may omit llg_mode. Neither may select a relaxation plan.
        "precessional": isinstance(backend_plan, dict) and backend_plan.get("relaxation") is None
        and native.get("llg_mode") in (None, "precessional"),
        "model": _native_energy_model(backend_plan) if isinstance(backend_plan, dict)
        and backend_plan.get("kind") == backend else None,
        "damping": damping if type(damping) in (float, int) and math.isfinite(damping) else None,
        "backend": backend, "device": device, "precision": precision, "mode": mode, "execution_engine": engine,
        "integrator": _enum_lower(native.get("resolved_integrator")) or None, "fem_demag": fem_demag, "gpu_uuid": gpu_uuid,
        "gpu_model": gpu_model, "run_id": run_id, "fallback_occurred": fallback_occurred, "fallback_reason": fallback_reason,
        "build_identity": _native_build_identity(metadata),
    }


def _resolve_stage_until_seconds(problem: Any, default_until: float | None) -> float | None:
    if default_until is not None:
        return float(default_until)
    study_obj = getattr(problem, "study", None)
    if study_obj is None:
        return None
    cls_name = type(study_obj).__name__
    if cls_name == "Relaxation":
        max_phys = getattr(study_obj, "max_physical_time_s", None)
        if max_phys is not None:
            return float(max_phys)
        max_pseudo = getattr(study_obj, "max_pseudotime_s", None)
        if max_pseudo is not None:
            return float(max_pseudo)
        return float("inf")
    if cls_name in ("Eigenmodes", "FrequencyResponse"):
        return 0.0
    return None


def _summarize_magnetization_vectors(vectors: Any) -> dict[str, Any] | None:
    """Compute active-point magnetization averages from an iterable of 3-vectors."""
    if vectors is None:
        return None
    point_count = 0
    active_count = 0
    sum_x = 0.0
    sum_y = 0.0
    sum_z = 0.0
    norm_err_max = 0.0
    try:
        for vec in vectors:
            if not isinstance(vec, (list, tuple)) and not hasattr(vec, "__len__"):
                return None
            if len(vec) != 3:
                return None
            vx, vy, vz = float(vec[0]), float(vec[1]), float(vec[2])
            if not (math.isfinite(vx) and math.isfinite(vy) and math.isfinite(vz)):
                return None
            point_count += 1
            norm = math.sqrt(vx * vx + vy * vy + vz * vz)
            if norm > 1.0e-12:
                active_count += 1
                sum_x += vx
                sum_y += vy
                sum_z += vz
                err = abs(norm - 1.0)
                if err > norm_err_max:
                    norm_err_max = err
    except (TypeError, ValueError):
        return None
    if point_count == 0:
        return None
    denom = active_count if active_count > 0 else 1
    mx = sum_x / denom if active_count > 0 else 0.0
    my = sum_y / denom if active_count > 0 else 0.0
    mz = sum_z / denom if active_count > 0 else 0.0
    return {
        "point_count": point_count,
        "active_point_count": active_count,
        "active_point_mean": [mx, my, mz] if active_count else None,
        "active_point_mean_norm": math.hypot(mx, my, mz) if active_count else None,
        "norm_error_max": norm_err_max if active_count > 0 else 0.0,
    }


def _read_zarr_chunk(path: Path, meta: dict[str, Any], count: int) -> memoryview | None:
    """Read the exact contiguous float chunk written by a v2 field writer."""
    dtype = meta.get("dtype")
    if (dtype not in ("<f4", ">f4", "<f8", ">f8") or meta.get("zarr_format") != 2 or meta.get("order") != "C"
            or meta.get("filters") or meta.get("dimension_separator", ".") != "."):
        return None
    codec = meta.get("compressor")
    try:
        raw = path.read_bytes()
        if codec is not None:
            if not isinstance(codec, dict) or codec.get("id") not in ("gzip", "zlib"):
                return None
            raw = zlib.decompress(raw, 16 + zlib.MAX_WBITS if codec["id"] == "gzip" else zlib.MAX_WBITS)
    except (OSError, zlib.error):
        return None
    return memoryview(raw) if len(raw) == count * int(dtype[-1]) else None


def _read_fem_initial_sample(root: Path, metadata: dict[str, Any], steps: list[Any]) -> dict[str, float] | None:
    """Bind the FEM initialization row to the direct run and its accepted trajectory."""
    problem = metadata["problem_meta"]
    runtime = problem["runtime_metadata"]
    stage_id = runtime.get("active_stage_id", problem.get("entrypoint_kind"))
    if (runtime["resolved_output_storage"].get("data_format") != "zarr"
            or not isinstance(stage_id, str) or not re.fullmatch(r"[\w.-]+", stage_id)):
        return None

    # Simulation.run owns a fresh directory per stage, not a shared multistage store.
    stage = root / "results.zarr" / "stages" / f"stage_0000_{stage_id}"
    table = stage / "table"
    aggregate_path = root / "results.autosave.json"
    files = (aggregate_path, stage / "manifest.json", table / ".zattrs", table / ".zarray", table / "0.0")
    try:
        if any(path.resolve() != path for path in files):
            return None
    except (OSError, RuntimeError):
        return None
    aggregate, manifest, attrs, array = (_read_json_dict(path) or {} for path in files[:-1])
    policy = {"target": "results", "layout": "separate", "format": "zarr"}
    identity = {"target": "results", "stage_id": stage_id, "stage_index": 0}
    if (aggregate.get("schema_version") != "fullmag.stage_autosave.artifact.v1"
            or manifest.get("schema_version") != "stage_autosave.v1"
            or manifest.get("complete") is not True or aggregate.get("stages") != [manifest]
            or any(record.get(k) != v for record in (aggregate, manifest) for k, v in policy.items())
            or any(manifest.get(k) != v for k, v in identity.items())
            or attrs.get("completion_stage_identity") != identity):
        return None

    native = metadata["execution_provenance"]
    producer = {key: metadata.get(key) for key in ("problem_name", "ir_version", "source_hash", "build_identity")}
    producer.update({key: native.get(key) for key in ("execution_engine", "precision", "execution_resolution", "gpu_selection")})
    if not producer["problem_name"] or not producer["ir_version"] or not producer["build_identity"]:
        return None
    for record in (manifest, attrs):
        observed = record.get("provenance")
        if (not isinstance(observed, dict) or any(observed.get(k) != v for k, v in producer.items())
                or record.get("completion") != metadata.get("completion")):
            return None

    columns = manifest.get("table_quantities")
    count = manifest.get("table_sample_count")
    if (type(count) is not int or not 2 <= count <= len(steps) + 1
            or not isinstance(columns, list) or not all(isinstance(c, str) for c in columns)
            or len(columns) != len(set(columns)) or not {"step", "t", "mx", "my", "mz", "e_total"} <= set(columns)
            or attrs.get("dimension_order") != ["sample", "quantity"] or attrs.get("quantities") != columns
            or array.get("shape") != [count, len(columns)] or array.get("chunks") != array["shape"]
            or array.get("dtype") != "<f8" or array.get("compressor") is not None):
        return None
    data = _read_zarr_chunk(table / "0.0", array, count * len(columns))
    if data is None:
        return None

    # StageAutosave carries no run ID of its own. Every later row must therefore
    # agree with a measured step of this run, even if the last step was off cadence.
    rows = struct.iter_unpack(f"<{len(columns)}d", data)
    initial = dict(zip(columns, next(rows)))
    if initial["step"] != 0 or initial["t"] != 0 or not all(map(math.isfinite, initial.values())):
        return None
    accepted = iter(steps)
    for values in rows:
        row = dict(zip(columns, values))
        sample = next((s for s in accepted if _extract_attr_float(s, "step") == row["step"]), None)
        if sample is None:
            return None
        for key in ("t", "mx", "my", "mz", "e_total"):
            value = _extract_attr_float(sample, "time" if key == "t" else key)
            if value is None or not math.isclose(value, row[key], rel_tol=1e-14):
                return None
    initial["time"] = initial.pop("t")
    return initial


def _read_native_field_mean(field: Path, final_step: Any) -> dict[str, Any] | None:
    """Decode the runner's [sample,component,cell] series and its accepted-step index."""
    attrs = _read_json_dict(field / ".zattrs") or {}
    meta = _read_json_dict(field / ".zarray") or {}
    shape = meta.get("shape")
    dtype = meta.get("dtype")
    if (attrs.get("observable") != "m" or attrs.get("unit") != "1"
            or attrs.get("axes") != ["sample", "component", "cell"]
            or attrs.get("component_order") != ["x", "y", "z"]
            or attrs.get("storage_layout") != "soa_component_major"
            or attrs.get("sample_index_file") != "samples.csv"
            or not isinstance(shape, list) or len(shape) != 3 or shape[1] != 3
            or any(type(n) is not int or n <= 0 for n in shape)
            or meta.get("chunks") != [1, 3, shape[2]] or dtype not in ("<f4", "<f8")):
        return None
    last_sample, count = shape[0] - 1, shape[2]
    key = f"{last_sample}.0.0"
    try:
        with (field / "samples.csv").open(encoding="utf-8", newline="") as records:
            row = None
            for row in csv.DictReader(records):
                pass
        if (row is None or int(row["sample"]) != last_sample or row["chunk_key"] != key
                or row["dtype"] != dtype or int(row["scalar_bytes"]) != int(dtype[-1])
                or int(row["cell_count"]) != count):
            return None
        stamp = float(row["time"])
        step = int(row["step"])
        final_time = _extract_attr_float(final_step, "time", "t")
        final_index = _extract_attr_float(final_step, "step")
        if (not math.isfinite(stamp) or step < 0 or (final_time is None and final_index is None)
                or (final_index is not None and step != final_index)
                or (final_time is not None and not math.isclose(stamp, final_time, rel_tol=1e-13))):
            return None
    except (OSError, csv.Error, KeyError, TypeError, ValueError):
        return None
    data = _read_zarr_chunk(field / key, meta, 3 * count)
    if data is None:
        return None
    stride = count * int(dtype[-1])
    scalar = "<f" if dtype == "<f4" else "<d"
    components = [struct.iter_unpack(scalar, data[c * stride:(c + 1) * stride]) for c in range(3)]
    stats = _summarize_magnetization_vectors((x[0], y[0], z[0]) for x, y, z in zip(*components))
    if stats is not None:
        stats.update(sample=last_sample, step=step, time_s=stamp)
    return stats


def _read_row_field_mean(dataset: Path) -> dict[str, Any] | None:
    """Point-row and [z,y,x,c] diagnostics for a uniquely identified m dataset."""
    meta = _read_json_dict(dataset / ".zarray") or {}
    shape = meta.get("shape")
    if (not isinstance(shape, list) or len(shape) not in (2, 3, 4, 5) or shape[-1] != 3
            or any(type(n) is not int or n <= 0 for n in shape)):
        return None
    attrs = _read_json_dict(dataset / ".zattrs") or {}
    if (attrs.get("observable", "m") != "m" or attrs.get("quantity_id", "m") != "m"
            or attrs.get("unit", "1") not in ("1", "") or attrs.get("units", "1") not in ("1", "")
            or attrs.get("component_order", ["x", "y", "z"]) != ["x", "y", "z"]
            or attrs.get("storage_layout") == "soa_component_major"
            or attrs.get("dimension_order") in (["sample", "value"], ["sample", "quantity"])):
        return None
    has_time = len(shape) in (3, 5)  # [t,n,c], [t,z,y,x,c]; one [z,y,x,c] is a volume.
    chunks = meta.get("chunks")
    if chunks == shape or (has_time and chunks == [1, *shape[1:]]):
        per_frame = has_time and chunks[0] == 1
        keys = [shape[0] - 1 if per_frame else 0] + [0] * (len(shape) - 1)
        raw = _read_zarr_chunk(dataset / ".".join(map(str, keys)), meta, math.prod(chunks))
        if raw is not None:
            dtype = meta["dtype"]
            frame = raw[-math.prod(shape[1:]) * int(dtype[-1]):] if has_time else raw
            code = dtype[0] + ("fff" if dtype[-1] == "4" else "ddd")
            return _summarize_magnetization_vectors(struct.iter_unpack(code, frame))
    return None


def _read_zarr_final_magnetization(stage_dir: Path, final_step: Any = None) -> tuple[dict[str, Any], str] | None:
    """Select this stage's known magnetization store; ambiguous choices have no provenance."""
    if not stage_dir.is_dir():
        return None
    native = [p for p in (stage_dir / "artifacts/fields/m.zarr", stage_dir / "fields/m.zarr") if p.is_dir()]
    if native:
        if len(native) != 1:
            return None
        stats = _read_native_field_mean(native[0], final_step)
        return (stats, native[0].relative_to(stage_dir).as_posix()) if stats is not None else None

    roots = [stage_dir] if stage_dir.name.endswith(".zarr") else [p for p in stage_dir.glob("*.zarr") if p.is_dir() and not p.is_symlink()]
    datasets = [root / name for root in roots for name in ("m", "magnetization", "fields/m", "fields/magnetization")
                if (root / name).is_dir() and not (root / name).is_symlink()]
    if len(datasets) != 1:
        return None
    dataset = datasets[0]
    stats = _read_row_field_mean(dataset)
    if stats is None:
        # The public reader handles compressed/chunked and v3 structured grids.
        try:
            from fullmag.init import load_field_state
            field = load_field_state(dataset, format="zarr", sample=-1)
            if field.quantity_id not in ("m", "magnetization") or field.units not in (None, "", "1"):
                return None
            stats = _summarize_magnetization_vectors(field.values)
        except (ImportError, OSError, ValueError, TypeError, RuntimeError, KeyError, IndexError):
            return None
    return (stats, dataset.relative_to(stage_dir).as_posix()) if stats is not None else None


def _finite_vector(value: Any) -> tuple[float, float, float] | None:
    if (isinstance(value, (tuple, list)) and len(value) == 3
            and all(type(v) in (float, int) and math.isfinite(v) for v in value)):
        return tuple(float(v) for v in value)
    return None


def _extract_problem_m0_vec(problem: Any) -> tuple[float, float, float] | None:
    magnets = getattr(problem, "magnets", ()) or ()
    if not magnets:
        return None
    m0 = getattr(magnets[0], "m0", None)
    if getattr(m0, "preset_kind", None) == "uniform":
        params = getattr(m0, "params", None)
        return _finite_vector(params.get("direction")) if isinstance(params, Mapping) else None
    return _finite_vector(getattr(m0, "value", None))


def _optional_coefficient(value: Any) -> float | None:
    """An omitted optional coefficient is zero. Invalid values cannot certify a model."""
    if value is None:
        return 0.
    return float(value) if type(value) in (float, int) and math.isfinite(value) else None


def _native_energy_model(plan: dict[str, Any]) -> dict[str, Any] | None:
    """Retain the scalar model parameters without copying mesh or field arrays."""
    material = plan.get("material")
    if not isinstance(material, dict):
        return None
    field = (0., 0., 0.) if plan.get("external_field") is None else _finite_vector(plan["external_field"])
    if any(plan.get(k) for k in (
        "field_drives", "regional_field_drive_bases", "antenna_zeeman_masks", "mask_field_term_bases",
        "solved_antenna_drive_bases", "static_external_field_xyz", "has_oersted_cylinder", "oersted_field_xyz",
    )):
        field = None

    def dmi(key: str) -> float | None:
        # FDM and FEM can store a scalar on the material or on the plan. Check both.
        values = [_optional_coefficient(source[key]) for source in (material, plan) if source.get(key) is not None]
        if len(values) == 2 and values[0] != values[1]:
            return None
        return values[0] if values else 0.

    current = plan.get("current_density")
    spin_driven = (
        (current is not None and _finite_vector(current) != (0., 0., 0.))
        or any(_optional_coefficient(plan.get(k)) != 0. for k in ("sot_current_density", "oersted_current"))
        or any(plan.get(k) is not None for k in ("sot_drive", "spin_torque_contract", "stt_degree", "stt_spin_polarization"))
        or any(plan.get(k) for k in ("current_modules", "spin_transport_plans", "charge_transport_plans",
                                     "fdm_gpu_charge_transports"))
    )
    return {
        "Ms": material.get("saturation_magnetisation"),
        "A": material.get("exchange_stiffness"),
        "Ku1": material.get("uniaxial_anisotropy_ku1", material.get("uniaxial_anisotropy")),
        "Ku2": _optional_coefficient(material.get("uniaxial_anisotropy_ku2", material.get("uniaxial_anisotropy_k2"))),
        "Kc1": _optional_coefficient(material.get("cubic_anisotropy_kc1")),
        "Kc2": _optional_coefficient(material.get("cubic_anisotropy_kc2")),
        "Kc3": _optional_coefficient(material.get("cubic_anisotropy_kc3")),
        "Dind": dmi("interfacial_dmi"),
        "Dbulk": dmi("bulk_dmi"),
        "rotated_interfacial_dmi": dmi("rotated_interfacial_dmi"),
        "temperature_K": _optional_coefficient(plan.get("temperature")) if plan.get("thermal_seed_config") is None else None,
        "spin_driven": spin_driven,
        "frozen_spins": plan.get("frozen_spins") is not None,
        "axis": _finite_vector(material.get("anisotropy_axis")),
        "exchange": plan.get("enable_exchange"),
        "demag": plan.get("enable_demag"),
        "uniform": not any(v is not None for k, v in material.items() if k.endswith("_field"))
        and not any(plan.get(k) for k in ("ms_element_field", "a_element_field", "anisotropy_axis_field", "region_materials"))
        and plan.get("dind_field") is None and plan.get("dbulk_field") is None,
        "field": field,
    }


def _authored_energy_model(magnet: Any, problem: Any) -> dict[str, Any]:
    material = getattr(magnet, "material", None)
    terms = getattr(problem, "energy", ()) or ()
    fields = [term for term in terms if type(term).__name__ == "Zeeman"]
    field = (0., 0., 0.) if not fields else _finite_vector(getattr(fields[0], "B", None))
    if len(fields) > 1 or any(
        getattr(drive, "enabled", True)
        for name in ("field_drives", "mask_field_drives", "solved_antenna_drives")
        for drive in getattr(problem, name, ()) or ()
    ):
        field = None
    return {
        "Ms": _extract_attr_float(material, "Ms"),
        "A": _extract_attr_float(material, "A"),
        "Ku1": _extract_attr_float(material, "Ku1"),
        "Ku2": _optional_coefficient(getattr(material, "Ku2", None)),
        "Kc1": _optional_coefficient(getattr(material, "Kc1", None)),
        "Kc2": _optional_coefficient(getattr(material, "Kc2", None)),
        "Kc3": _optional_coefficient(getattr(material, "Kc3", None)),
        "Dind": _optional_coefficient(getattr(material, "Dind", None)),
        "Dbulk": _optional_coefficient(getattr(material, "Dbulk", None)),
        "rotated_interfacial_dmi": _optional_coefficient(next(
            (getattr(term, "D", None) for term in terms if type(term).__name__ == "RotatedInterfacialDMI"), None)),
        "temperature_K": _optional_coefficient(getattr(problem, "temperature", None)),
        "spin_driven": getattr(problem, "spin_torque", None) is not None or any(
            getattr(problem, k, None) for k in ("current_modules", "spin_torques", "spin_transports")),
        "frozen_spins": bool(getattr(problem, "magnetization_constraints", None)),
        "axis": _finite_vector(getattr(material, "anisU", None)),
        "exchange": [type(t).__name__ for t in terms if type(t).__name__ != "Zeeman"] == ["Exchange"],
        "demag": any(type(t).__name__ == "Demag" for t in terms),
        "uniform": not any(getattr(material, k, None) is not None
                           for k in ("Ms_field", "A_field", "alpha_field", "Ku_field", "Ku2_field",
                                     "Kc1_field", "Kc2_field", "Kc3_field", "Dind_field", "Dbulk_field")),
        "field": field,
    }


def _narrow_auto_runtime_if_explicit(
    problem: Any,
    req_device: str,
    req_disc: str,
) -> Any:
    """Narrow an authored 'auto' device/backend to an explicit single-run request without ever overriding explicit choices."""
    from dataclasses import is_dataclass, replace as dc_replace

    if not is_dataclass(problem):
        return problem
    rt = getattr(problem, "runtime", None)
    if rt is None:
        return problem
    dev_target = _enum_lower(getattr(rt, "device_target", None))
    bck_target = _enum_lower(getattr(rt, "backend_target", None))
    next_rt = rt
    changed = False
    if dev_target == "auto" and req_device in ("cpu", "gpu"):
        if req_device == "gpu" and callable(getattr(next_rt, "gpu", None)):
            next_rt = next_rt.gpu(1)
            changed = True
        elif req_device == "cpu" and callable(getattr(next_rt, "cpu", None)):
            next_rt = next_rt.cpu()
            changed = True
    if bck_target == "auto" and req_disc in ("fdm", "fem"):
        if callable(getattr(next_rt, "engine", None)):
            next_rt = next_rt.engine(req_disc)
            changed = True
    return dc_replace(problem, runtime=next_rt) if changed else problem


def _apply_stage_continuation_m0(problem: Any, fm_module: Any, prev_final_m: Any) -> Any:
    """Chain Stage k's final_magnetization into Stage k+1 when Stage k+1 did not explicitly reassign m."""
    from dataclasses import is_dataclass, replace as dc_replace

    if not prev_final_m or not is_dataclass(problem):
        return problem
    magnets = list(getattr(problem, "magnets", ()) or ())
    if len(magnets) != 1 or not is_dataclass(magnets[0]):
        return problem
    init_ns = getattr(fm_module, "init", None)
    sampled_cls = getattr(init_ns, "SampledMagnetization", None) if init_ns is not None else None
    if sampled_cls is None:
        return problem
    updated_mag = dc_replace(magnets[0], m0=sampled_cls(prev_final_m))
    return dc_replace(problem, magnets=[updated_mag])


def _load_companion_observables_hook(script_file: Path | None) -> Callable[..., Any] | None:
    """Discover an optional companion ``observables.py`` defining ``compute_observables``.

    Searches the executed script's directory first and then ``TESTLAB_PACKAGE_DIR`` (so
    generated variant scripts under ``variants/<variant_id>.py`` inherit the package-root
    ``observables.py``). Refuses symlinks or paths escaping their root directory.
    """
    candidate_dirs: list[Path] = []
    if script_file is not None:
        candidate_dirs.append(script_file.parent)
    pkg_dir_env = os.environ.get("TESTLAB_PACKAGE_DIR", "").strip()
    if pkg_dir_env:
        try:
            candidate_dirs.append(Path(pkg_dir_env).resolve())
        except OSError:
            pass

    seen_dirs: set[Path] = set()
    for root_dir in candidate_dirs:
        try:
            resolved_root = root_dir.resolve()
        except OSError:
            continue
        if resolved_root in seen_dirs:
            continue
        seen_dirs.add(resolved_root)

        obs_path = resolved_root / "observables.py"
        if not obs_path.exists() or obs_path.is_symlink() or not obs_path.is_file():
            continue
        try:
            resolved_obs = obs_path.resolve()
        except OSError:
            continue
        if resolved_obs.parent != resolved_root:
            continue

        obs_globals = runpy.run_path(str(resolved_obs), run_name="fullmagvalid_observables")
        hook = obs_globals.get("compute_observables")
        if callable(hook):
            return hook
    return None


def _invoke_observables_hook(
    hook: Callable[..., Any],
    stage_results: list[dict[str, Any]],
    script_globals: dict[str, Any],
) -> Any:
    """Invoke ``compute_observables`` with backward-compatible 1-arg or 2-arg signature."""
    try:
        sig = inspect.signature(hook)
    except (TypeError, ValueError):
        return hook(stage_results)

    params = list(sig.parameters.values())
    positional = [
        p
        for p in params
        if p.kind in (inspect.Parameter.POSITIONAL_ONLY, inspect.Parameter.POSITIONAL_OR_KEYWORD)
    ]
    has_varargs = any(p.kind == inspect.Parameter.VAR_POSITIONAL for p in params)
    if len(positional) >= 2 or has_varargs:
        return hook(stage_results, script_globals)
    kw_only_names = {p.name for p in params if p.kind == inspect.Parameter.KEYWORD_ONLY}
    if "script_globals" in kw_only_names:
        return hook(stage_results, script_globals=script_globals)
    if "context" in kw_only_names:
        return hook(stage_results, context=script_globals)
    return hook(stage_results)


def _static_probe_request(problem: Any) -> dict[str, str] | None:
    metadata = getattr(problem, "runtime_metadata", None)
    if not isinstance(metadata, Mapping) or "static_field_probe" not in metadata:
        return None
    request = metadata["static_field_probe"]
    if (not isinstance(request, dict) or set(request) != {"quantity"}
            or not isinstance(request["quantity"], str)):
        raise RuntimeError("Invalid static field probe request")
    return request


def _static_probe_averages(
    stage_id: str, problem: Any, request: dict[str, str], origin_s: float, steps: list[Any],
    provenance: dict[str, Any], prior: list[dict[str, Any]], checks: list[dict[str, Any]],
) -> dict[str, tuple[float, float, float]]:
    """Expose measured fields only after checking the native zero-step observation."""
    from fullmag.runtime.static_field_probe import parse_static_field_averages

    sample = provenance.get("static_field_probe")
    run_id = provenance.get("run_id")
    if (not sample or not run_id or len(steps) != 1
            or any(s["stage_id"] == stage_id or s["provenance"]["run_id"] == run_id for s in prior)):
        raise RuntimeError(f"Missing or reused static field probe evidence in stage '{stage_id}'")
    try:
        averages = parse_static_field_averages(sample, request["quantity"], expected_time_s=origin_s)
    except ValueError as exc:
        raise RuntimeError(f"Invalid static field probe for stage '{stage_id}': {exc}") from exc

    row = steps[0]
    def scalar(name: str) -> Any:
        return row.get(name) if isinstance(row, Mapping) else getattr(row, name, None)

    measured = _finite_vector([scalar(key) for key in ("mx", "my", "mz")])
    authored = _extract_problem_m0_vec(problem) if len(problem.magnets) == 1 else None
    expected_m = None
    if authored is not None:
        norm = math.hypot(*authored)
        if not math.isfinite(norm) or norm <= 0:
            raise RuntimeError(f"Invalid initial magnetization in stage '{stage_id}'")
        expected_m = [component / norm for component in authored]
    passed = (
        type(scalar("step")) is int and scalar("step") == 0
        and type(scalar("time")) in (float, int) and scalar("time") == origin_s
        and type(scalar("dt")) in (float, int) and scalar("dt") == 0
        and measured is not None and (expected_m is None or math.dist(measured, expected_m) <= 1e-6)
    )
    record_fidelity_check(
        checks, check_id=f"static_field_probe_{stage_id}", label="Native initial-state field measurement",
        expected={"accepted_solver_steps": 0, "time_s": origin_s, "step": 0, "dt_s": 0,
                  **({"m": expected_m} if expected_m is not None else {})},
        observed={"run_id": run_id, "accepted_solver_steps": provenance["accepted_solver_steps"],
                  "time_s": scalar("time"), "step": scalar("step"), "dt_s": scalar("dt"), "m": measured},
        passed=passed,
    )
    if not passed:
        raise RuntimeError(f"Static field probe '{stage_id}' does not match the initial state")
    return averages


def _stage_boundary(stage: dict[str, Any]) -> dict[str, Any]:
    """Keep both measurements at a reset, even though their global time is identical."""
    def sample(step: Any) -> dict[str, float | None]:
        return {
            "time": _extract_attr_float(step, "time", "t"),
            "e_total": _extract_attr_float(step, "e_total", "E_total"),
            **{axis: _extract_attr_float(step, axis) for axis in ("mx", "my", "mz")},
        }

    steps = stage["steps"]
    probe = stage["provenance"].get("static_field_probe")
    return {
        **({"static_field_probe": {**probe, "average": list(probe["average"])}} if probe else {}),
        "stage_id": stage["stage_id"],
        "run_id": stage["provenance"]["run_id"],
        "start_source": "stage_autosave" if stage["provenance"].get("initial_sample") else "steps",
        "start": sample(steps[0]),
        "end": sample(steps[-1]),
    }


def _energy_integration(stage: dict[str, Any]) -> dict[str, Any]:
    study = getattr(stage["problem"], "study", None)
    dynamics = getattr(study, "dynamics", None)
    native = stage["provenance"]
    return {
        "authored_llg": type(study).__name__ == "TimeEvolution" and type(dynamics).__name__ == "LLG",
        "precessional": native.get("precessional"),
        "authored_gamma": _extract_attr_float(dynamics, "gamma"),
        "gamma": native.get("gamma"),
        "authored": _enum_lower(getattr(dynamics, "integrator", None)),
        "planned": native.get("planned_integrator"),
        "resolved": native.get("integrator"),
        "authored_dt_s": getattr(dynamics, "fixed_timestep", None),
        "dt_s": native.get("fixed_timestep"),
    }


def _matches_energy_integration(method: dict[str, Any], request: dict[str, Any]) -> bool:
    if (method["authored_llg"] is not True or method["precessional"] is not True
            or not all(g is not None and math.isclose(g, 1.7595e11 * 4e-7 * math.pi, rel_tol=1e-14)
                       for g in (method["gamma"], method["authored_gamma"]))):
        return False
    name = method["resolved"]
    if (name not in ("heun", "rk4", "rk23", "rk45", "abm3")
            or method["authored"] != name or method["planned"] != name
            or request.get("integrator") not in (None, name)):
        return False
    dt = method["dt_s"]
    if dt != method["authored_dt_s"] or (dt is not None and
            (type(dt) not in (float, int) or not math.isfinite(dt) or dt <= 0)):
        return False
    if _enum_lower(request.get("sweep_param_name")) not in ("dt", "fixdt", "fix_dt"):
        return True
    unit = _enum_lower(request.get("sweep_param_unit"))
    value = request.get("sweep_param_numeric")
    if unit and unit not in ("s", "ms", "us", "μs", "µs", "ns", "ps", "fs"):
        return False
    if type(value) in (float, int) and unit:
        expected = value * _SI_UNIT_MULTIPLIERS[unit]
    else:
        expected = _parse_optional_float(request.get("sweep_param_value")) if not unit else None
        if expected is None and not unit:
            expected = value
    return (dt is not None and type(expected) in (float, int)
            and math.isclose(dt, expected, rel_tol=1e-12))


def _anisenergy_evidence(
    stages: list[dict[str, Any]], boundaries: list[dict[str, Any]], checks: list[dict[str, Any]], declared: int,
    request: dict[str, Any],
) -> dict[str, float]:
    """Check the two independent runs required by the anisenergy benchmark before division."""
    def check(key: str, label: str, expected: Any, observed: Any, passed: bool) -> None:
        record_fidelity_check(checks, check_id=key, label=label, expected=expected, observed=observed, passed=passed)

    check("energy_ratio_stages", "Two stages", 2, declared, declared == len(stages) == 2)
    if len(stages) != 2:
        return {}
    ids = [boundary["run_id"] for boundary in boundaries]
    check("energy_ratio_runs", "Distinct completed native executions", "two distinct run IDs", ids,
          all(ids) and len(set(ids)) == 2 and stages[0]["stage_id"] != stages[1]["stage_id"])
    check("stage_2_reset", "Explicit stage 2 magnetization reset", True, stages[1]["explicit_m_reset"],
          stages[1]["explicit_m_reset"])

    lanes = [(s["provenance"]["backend"], s["provenance"]["device"], s["provenance"]["precision"])
             for s in stages]
    check("energy_ratio_lane", "Same native lane and precision", "same lane", lanes,
          lanes[0] == lanes[1] and None not in lanes[0])
    meshes = [stage["provenance"].get("energy_mesh") for stage in stages]
    expected_size = (32e-9, 20e-9, 6e-9)
    grid = {"cells": [32, 10, 2], "cell_m": [1e-9, 2e-9, 3e-9], "active_cells": 640}
    fdm = lanes[0][0] == "fdm"
    mesh = meshes[0] or {}
    reference_mesh = mesh == grid if fdm else (
        mesh.get("magnetic_only") is True and math.dist(mesh["size_m"], expected_size) <= 1e-20
    )
    check("energy_ratio_mesh", "Reference FDM grid or common magnetic FEM film",
          grid if fdm else {"size_m": expected_size, "magnetic_only": True, "topology_fingerprint": "same"},
          meshes, meshes[0] == meshes[1] and reference_mesh)
    methods = [_energy_integration(stage) for stage in stages]
    check("energy_ratio_integration", "Precessional LLG, gamma (m/(A s)), method and time step (s)",
          "same declared and executed method at the requested sweep point", methods,
          methods[0] == methods[1] and _matches_energy_integration(methods[0], request))
    direction = (1.0, 0.0, 0.1)
    expected_m = [value / math.hypot(*direction) for value in direction]
    energies: dict[str, float] = {}
    max_rise = 0.0
    for i, (stage, boundary) in enumerate(zip(stages, boundaries), 1):
        problem = stage["problem"]
        magnets = getattr(problem, "magnets", ())
        material = getattr(magnets[0], "material", None) if len(magnets) == 1 else None
        authored = _extract_attr_float(material, "alpha")
        damping = stage["provenance"].get("damping")
        expected_alpha = 1.0 if i == 1 else 0.0
        check(f"stage_{i}_alpha", f"Stage {i} Gilbert damping", expected_alpha,
              {"authored": authored, "native": damping}, authored == damping == expected_alpha)
        m0 = _extract_problem_m0_vec(problem)
        start, end = boundary["start"], boundary["end"]
        measured = [start[axis] for axis in ("mx", "my", "mz")]
        check(f"stage_{i}_m0", f"Stage {i} initial magnetization", expected_m,
              {"authored": m0, "native": measured},
              m0 is not None and math.hypot(*m0) > 0.0
              and math.dist([v / math.hypot(*m0) for v in m0], expected_m) <= 1e-12
              and None not in measured and math.dist(measured, expected_m) <= 1e-6)
        magnet = magnets[0] if len(magnets) == 1 else None
        size = _finite_vector(getattr(getattr(magnet, "geometry", None), "size", None))
        expected_model = {"Ms": 1e6, "A": 1e-11, "Ku1": 1e6, "Ku2": 0., "Kc1": 0., "Kc2": 0., "Kc3": 0.,
                          "Dind": 0., "Dbulk": 0., "rotated_interfacial_dmi": 0.,
                          "temperature_K": 0., "spin_driven": False, "frozen_spins": False,
                          "axis": (0., 0., 1.),
                          "exchange": True, "demag": False, "uniform": True}
        authored_model = _authored_energy_model(magnet, problem)
        native_model = dict(stage["provenance"].get("model") or {})
        fields = [authored_model.pop("field"), native_model.pop("field", None)]
        check(f"stage_{i}_field", f"Stage {i} external field (T)", [0., 0., 0.], fields,
              fields == [(0., 0., 0.)] * 2)
        check(f"stage_{i}_model", f"Stage {i} geometry and magnetic parameters (SI)",
              {"size": expected_size, **expected_model},
              {"size": size, "authored": authored_model, "native": native_model},
              size is not None and math.dist(size, expected_size) < 1e-20
              and authored_model == native_model == expected_model)

        steps = stage["steps"]
        times = [_extract_attr_float(step, "time", "t") for step in steps]
        totals = [_extract_attr_float(step, "e_total", "E_total") for step in steps]
        complete = (len(times) >= 2 and None not in times and times[0] == 0.
                    and math.isclose(times[-1], 1e-9, rel_tol=1e-9)
                    and all(a < b for a, b in zip(times, times[1:]))
                    and None not in totals)
        check(f"stage_{i}_samples", f"Stage {i} ordered total energy samples (J)",
              {"start_s": 0., "end_s": 1e-9, "minimum_count": 2},
              {"start": start, "end": end, "count": len(steps)}, complete)
        if complete:
            energies[f"E{i}_0"] = start["e_total"]
            energies[f"E{i}_1"] = end["e_total"]
            if i == 1:
                # Bound cumulative drift as well as a single anomalous step.
                minimum = totals[0]
                for energy in totals:
                    max_rise = max(max_rise, energy - minimum)
                    minimum = min(minimum, energy)

    if len(energies) != 4:
        return energies
    e1, e2 = energies["E1_0"], energies["E2_0"]
    d1, d0 = energies["E1_1"] - e1, energies["E2_1"] - e2
    # Compare against a roundoff scale in joules. Ku1 * V is the anisotropy energy scale.
    eps = 2.0 ** (-23 if stages[0]["provenance"]["precision"] == "single" else -52)
    scale = max(abs(e1), abs(energies["E1_1"]), 1e6 * 32e-9 * 20e-9 * 6e-9)
    floor = 64.0 * eps * scale
    check("stage2_initial_energy_reset", "Identical initial total energy (J)", e1, e2,
          math.isclose(e1, e2, rel_tol=1e-6, abs_tol=floor))
    check("energy_ratio_dissipation", "Damped energy decrease above roundoff (J)", {"below": -floor},
          d1 if math.isfinite(d1) else None, math.isfinite(d1) and d1 < -floor)
    check("energy_ratio_monotonic", "Maximum damped energy rise from the running minimum (J)", {"max": floor},
          max_rise if math.isfinite(max_rise) else None, math.isfinite(max_rise) and max_rise <= floor)
    if math.isfinite(d1) and math.isfinite(d0):
        energies.update(dE1=d1, dE0=d0)
    if _compute_fidelity_status(checks) == "verified":
        ratio = abs(d0 / d1)
        check("energy_ratio_finite", "Finite undamped-to-damped energy ratio", "finite",
              ratio if math.isfinite(ratio) else None, math.isfinite(ratio))
        if math.isfinite(ratio):
            energies["energy_ratio_R"] = ratio
    return energies


_SCALARS_CSV_ALIASES: dict[str, str] = {
    "solver_dt": "dt",
    "E_ex": "e_ex",
    "E_demag": "e_demag",
    "E_ext": "e_ext",
    "E_drive": "e_drive",
    "E_ani": "e_ani",
    "E_rotated_dmi": "e_rotated_dmi",
    "E_dmi": "e_dmi",
    "E_total": "e_total",
}


def _resolve_fullmag_bin() -> str | None:
    """Resolve the native 4-lane fullmag-bin CLI (FDM/FEM CPU/GPU) when available."""
    if "FULLMAG_BIN" in os.environ:
        raw = os.environ["FULLMAG_BIN"].strip()
        if not raw:
            return None
        direct = Path(raw)
        if direct.is_file() and os.access(direct, os.X_OK):
            return str(direct.resolve())
        found = shutil.which(raw)
        if found:
            return found
        raise RuntimeError(f"FULLMAG_BIN={raw!r} does not point to an executable binary.")
    found = shutil.which("fullmag-bin")
    if found:
        return found
    packaged = Path("/opt/fullmag/package/bin/fullmag-bin")
    if packaged.is_file() and os.access(packaged, os.X_OK):
        return str(packaged)
    return None


def _load_steps_from_scalars_csv(
    scalars_path: Path, *, probe_origin_s: float | None = None,
) -> list[SimpleNamespace]:
    """Read fullmag-bin artifacts/scalars.csv rows into Simulation.run-compatible step objects."""
    if not scalars_path.is_file():
        return []
    steps: list[SimpleNamespace] = []
    with scalars_path.open("r", encoding="utf-8", newline="") as handle:
        for row in csv.DictReader(handle):
            if not row:
                continue
            attrs: dict[str, Any] = {}
            for key, raw_val in row.items():
                if not key or raw_val is None:
                    continue
                col = key.strip()
                text = raw_val.strip()
                if not col or not text:
                    continue
                try:
                    num = float(text)
                except ValueError:
                    continue
                if not math.isfinite(num):
                    continue
                if col == "step":
                    attrs["step"] = int(round(num))
                else:
                    attrs[col] = num
                    alias = _SCALARS_CSV_ALIASES.get(col)
                    if alias:
                        attrs[alias] = num
            if probe_origin_s is not None:
                # The native writer prints time with 15 places after the decimal.
                # Match that exact projection before restoring the bound stage clock.
                printed_time = float(f"{probe_origin_s:.15e}")
                if row.get("step") != "0" or attrs.get("time") not in (probe_origin_s, printed_time):
                    raise RuntimeError("Static field probe CSV has an invalid initial step or time")
                attrs["time"] = probe_origin_s
            if "time" in attrs or "step" in attrs:
                steps.append(SimpleNamespace(**attrs))
    return steps


def _load_final_magnetization_from_json(m_final_path: Path) -> list[tuple[float, float, float]] | None:
    """Read fullmag-bin artifacts/m_final.json vector values for stage chaining and summaries."""
    parsed = _read_json_dict(m_final_path)
    if not isinstance(parsed, dict):
        return None
    raw_values = parsed.get("values")
    if not isinstance(raw_values, list) or not raw_values:
        return None
    vectors: list[tuple[float, float, float]] = []
    for entry in raw_values:
        vec = _finite_vector(entry)
        if vec is None:
            return None
        vectors.append(vec)
    return vectors


def _parse_fullmag_bin_json_stdout(stdout: str) -> dict[str, Any] | None:
    """Extract the trailing JSON summary emitted by `fullmag-bin --headless --json`."""
    text = stdout.strip()
    if not text:
        return None
    try:
        parsed = json.loads(text)
        if isinstance(parsed, dict):
            return parsed
    except json.JSONDecodeError:
        pass
    decoder = json.JSONDecoder()
    idx = text.rfind("{")
    while idx >= 0:
        try:
            parsed, end = decoder.raw_decode(text, idx)
            if isinstance(parsed, dict) and not text[end:].strip():
                return parsed
        except json.JSONDecodeError:
            pass
        idx = text.rfind("{", 0, idx)
    return None


def _run_stage_via_fullmag_bin(
    *,
    fullmag_bin: str,
    problem: Any,
    stage_out_dir: Path,
    until_s: float | None,
    stage_id: str,
) -> SimpleNamespace:
    """Execute one captured Problem stage via native 4-lane fullmag-bin (FDM/FEM CPU/GPU)."""
    stage_out_dir.parent.mkdir(parents=True, exist_ok=True)
    target_out = stage_out_dir.resolve()
    with tempfile.TemporaryDirectory(prefix="fmv_fullmag_bin_") as tmp_dir:
        tmp_path = Path(tmp_dir)
        problem_pkl = tmp_path / "problem.pkl"
        with problem_pkl.open("wb") as fh:
            pickle.dump(problem, fh, protocol=pickle.HIGHEST_PROTOCOL)
        runner_lines = [
            "import pickle",
            "from pathlib import Path",
            f"with Path({str(problem_pkl)!r}).open('rb') as _fh:",
            "    problem = pickle.load(_fh)",
        ]
        probe_origin_s = None
        if _static_probe_request(problem) is not None:
            probe_origin_s = problem.runtime_metadata.get("stage_start_time_s", 0.0)
            runner_lines.append("DEFAULT_UNTIL = 0.0")
        elif until_s is not None and math.isfinite(until_s) and until_s > 0.0:
            runner_lines.append(f"DEFAULT_UNTIL = {float(until_s)!r}")
        runner_py = tmp_path / "run_stage.py"
        runner_py.write_text("\n".join(runner_lines) + "\n", encoding="utf-8")

        env = dict(os.environ)
        env.setdefault("FULLMAG_PYTHON", sys.executable)
        env["FULLMAG_API_PORT"] = "0"
        env["FULLMAG_DISABLE_PREVIEW_3D"] = "1"
        env["FULLMAG_DISABLE_PREVIEW_2D"] = "1"
        env["FULLMAG_DISABLE_LIVE_MAGNETIZATION"] = "1"
        env["FULLMAG_ARTIFACT_FIELD_STORAGE"] = "zarr"
        env["PYTHONUNBUFFERED"] = "1"

        cmd = [
            fullmag_bin,
            str(runner_py),
            "--headless",
            "--json",
            "--output-dir",
            str(target_out),
        ]
        proc = subprocess.run(cmd, env=env, capture_output=True, text=True, check=False)
        if proc.returncode != 0:
            stderr_tail = (proc.stderr or "").strip()[-2000:]
            stdout_tail = (proc.stdout or "").strip()[-1000:]
            detail = stderr_tail or stdout_tail or "no output"
            raise RuntimeError(
                f"fullmag-bin failed for stage '{stage_id}' (exit_code={proc.returncode}): {detail}"
            )

    summary = _parse_fullmag_bin_json_stdout(proc.stdout or "")
    workspace_dir = target_out
    if isinstance(summary, dict) and isinstance(summary.get("workspace_dir"), str) and summary["workspace_dir"].strip():
        workspace_dir = Path(summary["workspace_dir"]).resolve()
    artifact_dir = workspace_dir / "artifacts" if (workspace_dir / "artifacts").is_dir() else workspace_dir
    if isinstance(summary, dict) and isinstance(summary.get("artifact_dir"), str) and summary["artifact_dir"].strip():
        artifact_dir = Path(summary["artifact_dir"]).resolve()
    status_str = (
        str(summary.get("status") or "completed").strip().lower()
        if isinstance(summary, dict)
        else "completed"
    )
    steps = _load_steps_from_scalars_csv(artifact_dir / "scalars.csv", probe_origin_s=probe_origin_s)
    final_m = _load_final_magnetization_from_json(artifact_dir / "m_final.json")
    return SimpleNamespace(
        status=status_str,
        output_dir=str(workspace_dir),
        steps=steps,
        final_magnetization=final_m,
        notes=(),
    )


def execute_captured_study(
    *,
    fm_module: Any,
    captured_stages: list[Any],
    workspace_problem: Any,
    script_globals: dict[str, Any],
    out_dir: str | Path,
    spec: dict[str, Any] | None = None,
    script_path: str | Path | None = None,
) -> Path:
    """Execute a pure declarative `study = fm.study(...)` script and persist canonical results.

    This allows user-facing Fullmag scripts to stay 100% pure canonical DSL
    (`import fullmag as fm`, `study = fm.study(...)`, `study.stages.add_run(...)`)
    without any testlab/harness boilerplate inside the script itself.
    """
    explicit_req = dict(spec) if spec is not None else _load_explicit_solver_requirements()
    eff_spec = dict(spec) if spec is not None else load_solver_spec()
    target_dir = Path(out_dir)
    target_dir.mkdir(parents=True, exist_ok=True)

    require_ratio = os.environ.get("FULLMAGVALID_ENERGY_RATIO") == "1"
    runnable_stages: list[tuple[str, Any, float | None, bool]] = []
    for idx, st in enumerate(captured_stages, start=1):
        action = getattr(st, "action", None)
        if action is not None:
            continue
        problem = getattr(st, "problem", None)
        if problem is None:
            continue
        stage_id = getattr(st, "stage_id", None) or f"stage_{idx}"
        until_s = getattr(st, "default_until_seconds", None)
        mag_assigns = getattr(st, "magnetization_assignments", None)
        has_explicit_m_reset = bool(mag_assigns)
        if _static_probe_request(problem) is not None:
            if type(until_s) not in (float, int) or until_s != 0.0:
                raise RuntimeError(f"Static field probe '{stage_id}' requires an explicit zero horizon")
            if runnable_stages and has_explicit_m_reset:
                # A captured model can replace the prior state only after a whole-object reset of every magnet.
                reset_ids = {a.object_id for a in mag_assigns if a.region_id is None}
                if not problem.magnets or not all(
                    (getattr(m, "object_id", None) or m.name) in reset_ids for m in problem.magnets
                ):
                    raise RuntimeError(f"Stage '{stage_id}' cannot apply a partial probe magnetization reset")
        if require_ratio and has_explicit_m_reset:
            magnets = getattr(problem, "magnets", ()) or ()
            magnet = magnets[0] if len(magnets) == 1 else None
            object_id = getattr(magnet, "object_id", None) or getattr(magnet, "name", None)
            has_explicit_m_reset = bool(
                object_id and len(mag_assigns) == 1 and getattr(mag_assigns[0], "object_id", None) == object_id
                and getattr(mag_assigns[0], "region_id", None) is None
                and getattr(mag_assigns[0], "initializer", None) == getattr(magnet, "m0", None)
            )
        runnable_stages.append(
            (
                str(stage_id),
                problem,
                float(until_s) if until_s is not None else None,
                has_explicit_m_reset,
            )
        )

    if not runnable_stages and workspace_problem is not None:
        runnable_stages.append(("stage_1", workspace_problem, None, False))

    if not runnable_stages:
        raise RuntimeError(
            "Canonical Fullmag script declared no executable study or stages "
            "(expected study = fm.study(...) with study.stages.add_run/add_relax/add_eigenmodes)."
        )

    req_precision = str(explicit_req.get("precision") or "").strip().lower()
    req_device = _normalize_device_token(str(explicit_req.get("device") or "")) or ""
    req_disc = _normalize_backend_token(str(explicit_req.get("discretization") or "")) or ""

    fidelity_checks: list[dict[str, Any]] = []
    stage_results: list[dict[str, Any]] = []
    x_t: list[float] = []
    e_total_vals: list[float | None] = []
    e_ani_vals: list[float | None] = []
    e_ex_vals: list[float | None] = []
    e_demag_vals: list[float | None] = []
    e_ext_vals: list[float | None] = []
    mx_vals: list[float | None] = []
    my_vals: list[float | None] = []
    mz_vals: list[float | None] = []
    m_norm_vals: list[float | None] = []
    t_offset_s = 0.0
    prev_final_m: Any = None
    last_native_prov: dict[str, Any] = {}
    allocated_gpu = os.environ.get("TESTLAB_ALLOCATED_GPU_UUID", "").strip()
    physical_gpu_required = bool(allocated_gpu) and not allocated_gpu.startswith(("node:", "-"))

    for idx, (stage_id, raw_problem, raw_until_s, has_explicit_m_reset) in enumerate(runnable_stages, start=1):
        problem = _narrow_auto_runtime_if_explicit(raw_problem, req_device, req_disc)
        probe_request = _static_probe_request(problem)
        if probe_request is not None:
            from dataclasses import replace

            metadata = problem.runtime_metadata
            if metadata.get("stage_start_time_s", t_offset_s) != t_offset_s:
                raise RuntimeError(f"Static field probe '{stage_id}' has a conflicting start time")
            if t_offset_s and "stage_start_time_s" not in metadata:
                problem = replace(problem, runtime_metadata={**metadata, "stage_start_time_s": t_offset_s})
        if idx > 1 and prev_final_m is not None and not has_explicit_m_reset:
            # Continue from Stage (idx - 1)'s final magnetization unless Stage idx explicitly reset m.
            prev_m0 = _extract_problem_m0_vec(stage_results[-1]["problem"])
            curr_m0 = _extract_problem_m0_vec(problem)
            # Only skip continuation if the script explicitly reset m0 to a distinct state or tracked assignment.
            if prev_m0 is None or curr_m0 is None or prev_m0 == curr_m0:
                problem = _apply_stage_continuation_m0(problem, fm_module, prev_final_m)

        # Record authored strict expectations from the Problem before running.
        authored_rt = getattr(problem, "runtime", None)
        authored_dev = _normalize_device_token(_enum_lower(getattr(authored_rt, "device_target", None)))
        authored_disc = _normalize_backend_token(_enum_lower(getattr(authored_rt, "backend_target", None)))
        authored_prec = _enum_lower(getattr(authored_rt, "execution_precision", None))

        stage_out_dir = target_dir / stage_id
        until_s = _resolve_stage_until_seconds(problem, raw_until_s)
        fullmag_bin = _resolve_fullmag_bin()
        problem_cls = getattr(fm_module, "Problem", None)
        use_fullmag_bin = (
            fullmag_bin is not None
            and isinstance(problem_cls, type)
            and isinstance(problem, problem_cls)
        )
        if use_fullmag_bin:
            if stage_out_dir.exists():
                stage_out_dir = target_dir / f"{stage_id}_stage_{idx}"
            res = _run_stage_via_fullmag_bin(
                fullmag_bin=fullmag_bin,
                problem=problem,
                stage_out_dir=stage_out_dir,
                until_s=until_s,
                stage_id=stage_id,
            )
        else:
            run_kwargs: dict[str, Any] = {"output_dir": str(stage_out_dir)}
            if until_s is not None:
                run_kwargs["until"] = until_s

            sim_cls = getattr(fm_module, "Simulation", None)
            if sim_cls is None:
                raise RuntimeError("fullmag module does not expose Simulation(problem).run(...)")
            res = sim_cls(problem).run(**run_kwargs)

        status_str = _enum_lower(getattr(res, "status", None))
        steps = list(getattr(res, "steps", ()) or ())
        if status_str != "completed" or not steps:
            notes = "; ".join(str(n) for n in getattr(res, "notes", ()) or ())
            raise RuntimeError(
                f"Fullmag native solver runtime unavailable for stage '{stage_id}' "
                f"(status={status_str!r}, steps={len(steps)}, notes={notes!r}). "
                "Silent fallback or synthetic results are strictly forbidden."
            )

        native_prov = _read_native_stage_provenance(
            res, stage_out_dir, energy_steps=steps if require_ratio else None,
            probe_request=probe_request, probe_origin_s=t_offset_s,
        )
        if native_prov.get("initial_sample") is not None:
            steps.insert(0, SimpleNamespace(**native_prov["initial_sample"]))
        if native_prov["fallback_occurred"]:
            raise RuntimeError(
                f"Silent fallback reported by native solver in stage '{stage_id}': "
                f"{native_prov.get('fallback_reason') or 'fallback_occurred=True'}."
            )

        resolved_disc = native_prov["backend"]
        resolved_dev = native_prov["device"]
        resolved_prec = native_prov["precision"]

        # A contradiction is fatal; missing evidence preserves outputs but cannot attest execution.
        expected_prec = req_precision or (authored_prec if authored_prec in ("single", "double") else "")
        if expected_prec and resolved_prec is not None and resolved_prec != expected_prec:
            raise RuntimeError(
                f"Precision fallback/mismatch detected in stage '{stage_id}': "
                f"requested={expected_prec!r}, resolved={resolved_prec!r}."
            )

        expected_dev = req_device or (authored_dev or "")
        if expected_dev and resolved_dev is not None and resolved_dev != expected_dev:
            raise RuntimeError(
                f"Device fallback/mismatch detected in stage '{stage_id}': "
                f"requested={expected_dev!r}, resolved={resolved_dev!r}."
            )

        expected_disc = req_disc or (authored_disc or "")
        if expected_disc and resolved_disc is not None and resolved_disc != expected_disc:
            raise RuntimeError(
                f"Backend discretization mismatch detected in stage '{stage_id}': "
                f"requested={expected_disc!r}, resolved={resolved_disc!r}."
            )

        if physical_gpu_required and resolved_dev == "gpu" and native_prov["gpu_uuid"] is not None:
            if native_prov["gpu_uuid"].casefold() != allocated_gpu.casefold():
                raise RuntimeError(
                    f"Runtime GPU UUID mismatch in stage '{stage_id}': "
                    f"allocated={allocated_gpu!r}, confirmed={native_prov['gpu_uuid']!r}."
                )

        field_averages = (
            _static_probe_averages(
                stage_id, problem, probe_request, t_offset_s, steps, native_prov, stage_results, fidelity_checks,
            )
            if probe_request is not None else {}
        )
        stage_results.append(
            {
                "field_averages": field_averages,
                "stage_id": stage_id,
                "problem": problem,
                "result": res,
                "steps": steps,
                "provenance": native_prov,
                "explicit_m_reset": has_explicit_m_reset,
                "output_dir": Path(getattr(res, "output_dir", None) or stage_out_dir),
            }
        )
        prev_final_m = getattr(res, "final_magnetization", None)
        last_native_prov = native_prov

        for step_index, st in enumerate(steps):
            # The right limit at the reset is kept separately in stage_boundaries.
            if require_ratio and idx == 2 and step_index == 0:
                continue
            t_local = _extract_attr_float(st, "time", "t")
            if t_local is None:
                continue
            t_val = t_local if probe_request is not None else t_offset_s + t_local
            if x_t and t_val <= x_t[-1]:
                continue
            x_t.append(t_val)
            et = _extract_attr_float(st, "e_total", "E_total")
            ea = _extract_attr_float(st, "e_ani", "E_ani", "e_anis")
            ex = _extract_attr_float(st, "e_ex", "E_ex", "e_exch")
            ed = _extract_attr_float(st, "e_demag", "E_demag")
            ez = _extract_attr_float(st, "e_ext", "E_ext", "e_zeeman", "E_zeeman")
            mx = _extract_attr_float(st, "mx")
            my = _extract_attr_float(st, "my")
            mz = _extract_attr_float(st, "mz")
            e_total_vals.append(et)
            e_ani_vals.append(ea)
            e_ex_vals.append(ex)
            e_demag_vals.append(ed)
            e_ext_vals.append(ez)
            mx_vals.append(mx)
            my_vals.append(my)
            mz_vals.append(mz)
            if mx is not None and my is not None and mz is not None:
                m_norm_vals.append(math.sqrt(mx * mx + my * my + mz * mz))
            else:
                m_norm_vals.append(None)

        if until_s is not None and math.isfinite(until_s) and until_s > 0.0:
            t_offset_s += until_s
        elif steps and probe_request is None:
            t_end = _extract_attr_float(steps[-1], "time", "t")
            if t_end is not None:
                t_offset_s += t_end

    final_steps = stage_results[-1]["steps"]
    final_step = final_steps[-1]
    observables: dict[str, Any] = {
        "stages_executed": len(stage_results),
    }
    for key, attr_names in (
        ("mx_final", ("mx",)),
        ("my_final", ("my",)),
        ("mz_final", ("mz",)),
        ("e_total_final", ("e_total", "E_total")),
        ("e_ani_final", ("e_ani", "E_ani", "e_anis")),
        ("e_ex_final", ("e_ex", "E_ex", "e_exch")),
        ("e_demag_final", ("e_demag", "E_demag")),
        ("e_ext_final", ("e_ext", "E_ext", "e_zeeman", "E_zeeman")),
    ):
        val = _extract_attr_float(final_step, *attr_names)
        if val is not None:
            observables[key] = val

    # Native step components use the moment measure Ms dV (note 0910). The
    # reduced field alone cannot reconstruct material weights or FEM nodal volumes.
    final_stage_rec = stage_results[-1]
    has_step_m = all(key in observables for key in ("mx_final", "my_final", "mz_final"))
    stats = _summarize_magnetization_vectors(getattr(final_stage_rec["result"], "final_magnetization", None))
    source = "final_magnetization" if stats is not None else None
    zarr_path = None
    if stats is None and not has_step_m:
        found = _read_zarr_final_magnetization(Path(final_stage_rec["output_dir"]), final_step=final_step)
        if found is not None:
            stats, zarr_path = found
            source = "zarr"
    summary: dict[str, Any] = {
        "source": "steps" if has_step_m else source,
        "canonical_status": "available" if has_step_m else ("missing_moment_weights" if stats else "unavailable"),
    }
    if has_step_m:
        components = [observables[key] for key in ("mx_final", "my_final", "mz_final")]
        observables["m_norm_final"] = math.hypot(*components)
        summary.update(mx_final=components[0], my_final=components[1], mz_final=components[2],
                       m_norm_final=observables["m_norm_final"])
    if stats is not None:
        summary.update(stats, field_source=source)
        if source == "zarr":
            summary["field_frame"] = "matched_terminal_step" if "step" in stats else "last_stored_frame"
        if zarr_path is not None:
            summary["zarr_path"] = zarr_path
    (target_dir / "final_m_summary.json").write_text(json.dumps(summary, indent=2) + "\n", encoding="utf-8")

    channels: dict[str, dict[str, Any]] = {}
    for ch_name, unit, vals in (
        ("e_total", "J", e_total_vals),
        ("e_ani", "J", e_ani_vals),
        ("e_ex", "J", e_ex_vals),
        ("e_demag", "J", e_demag_vals),
        ("e_ext", "J", e_ext_vals),
        ("mx", "1", mx_vals),
        ("my", "1", my_vals),
        ("mz", "1", mz_vals),
        ("m_norm", "1", m_norm_vals),
    ):
        if vals and all(v is not None and math.isfinite(v) for v in vals):
            channels[ch_name] = {
                "unit": unit,
                "values": [float(v) for v in vals],  # type: ignore[arg-type]
            }

    series: dict[str, Any] = {
        "x_label": "t",
        "x_unit": "s",
        "x": x_t,
        "channels": channels,
    }

    # An explicit manifest assertion selects the benchmark. Other multistage studies
    # have different initial conditions and cannot certify this protocol.
    boundaries = [_stage_boundary(stage) for stage in stage_results]
    energy_evidence = None
    if require_ratio:
        energy_evidence = _anisenergy_evidence(
            stage_results, boundaries, fidelity_checks, len(captured_stages), explicit_req,
        )

    # Optional clean post-processing hook in scenario.py or companion observables.py:
    # def compute_observables(results[, script_globals]): -> dict of observables (or {"observables": ..., "series": ..., "fidelity_checks": ...})
    hook = script_globals.get("compute_observables")
    if not callable(hook):
        resolved_script = Path(script_path).resolve() if script_path is not None else None
        hook = _load_companion_observables_hook(resolved_script)
    if callable(hook):
        hook_out = _invoke_observables_hook(hook, stage_results, script_globals)
        if isinstance(hook_out, dict):
            if "observables" in hook_out and isinstance(hook_out["observables"], dict):
                observables.update(hook_out["observables"])
                if not require_ratio and isinstance(hook_out.get("series"), dict):
                    series = hook_out["series"]
                if isinstance(hook_out.get("fidelity_checks"), list):
                    fidelity_checks.extend(hook_out["fidelity_checks"])
            else:
                observables.update(hook_out)

    series["stage_boundaries"] = boundaries
    if energy_evidence is not None:
        # Postprocessing may add observables but cannot supply or replace native evidence.
        for key in ("E1_0", "E1_1", "E2_0", "E2_1", "dE1", "dE0", "energy_ratio_R", "e_total_final"):
            observables.pop(key, None)
        if boundaries[-1]["end"]["e_total"] is not None:
            observables["e_total_final"] = boundaries[-1]["end"]["e_total"]
        observables.update(energy_evidence)

    # The final stage describes the lane in the summary, but it does not attest previous stages.
    stage_builds = [stage["provenance"]["build_identity"] for stage in stage_results]
    observed_builds = [build for build in stage_builds if build is not None]
    if observed_builds and any(build != observed_builds[0] for build in observed_builds):
        raise RuntimeError("The study stages used different native builds")
    build_identity = observed_builds[0] if observed_builds and len(observed_builds) == len(stage_builds) else None
    execution_fields = ("backend", "device", "precision")
    provenance_complete = all(
        all(record.get(field) is not None for field in execution_fields)
        and (not physical_gpu_required or record["device"] != "gpu" or record["gpu_uuid"] is not None)
        for record in (stage["provenance"] for stage in stage_results)
    )
    disc_resolved = last_native_prov.get("backend")
    dev_resolved = last_native_prov.get("device")
    prec_resolved = last_native_prov.get("precision")
    mode_resolved = last_native_prov.get("mode")
    integrator_resolved = last_native_prov.get("integrator")
    fem_demag_resolved = last_native_prov.get("fem_demag")
    host_node_id = (
        os.environ.get("TESTLAB_ALLOCATED_NODE_ID", "").strip()
        or os.environ.get("FULLMAGVALID_NODE_ID", "").strip()
        or None
    )

    gpu_uuids = {stage["provenance"]["gpu_uuid"] for stage in stage_results}
    gpu_models = {stage["provenance"]["gpu_model"] for stage in stage_results}
    confirmed_gpu_uuid = gpu_uuids.pop() if len(gpu_uuids) == 1 else None
    confirmed_gpu_model = gpu_models.pop() if len(gpu_models) == 1 else None

    resolved_spec: dict[str, Any] | None = None
    if provenance_complete and disc_resolved and dev_resolved and prec_resolved:
        resolved_spec = {
            "engine": "fullmag",
            "discretization": disc_resolved,
            "device": dev_resolved,
            "precision": prec_resolved,
            **({"execution_mode": mode_resolved} if mode_resolved else {}),
            **({"integrator": integrator_resolved} if integrator_resolved else {}),
            **({"fem_demag": fem_demag_resolved} if fem_demag_resolved else {}),
            **({"host_node_id": host_node_id} if host_node_id else {}),
            **({"gpu_uuid": confirmed_gpu_uuid} if confirmed_gpu_uuid else {}),
            **(
                {"gpu_model": confirmed_gpu_model, "gpu_name": confirmed_gpu_model}
                if confirmed_gpu_model
                else {}
            ),
        }

    return save_study_results(
        out_dir=target_dir,
        spec=eff_spec,
        observables=observables,
        series=series,
        fidelity_checks=fidelity_checks,
        resolved_spec=resolved_spec,
        target_execution_id=last_native_prov["run_id"],
        build_identity=build_identity,
    )


def run_script_under_supervisor(script_path: str | Path, out_dir: str | Path) -> None:
    """Run any user/catalog Python script cleanly, auto-executing pure `fm.study(...)` scripts."""
    script_file = Path(script_path).resolve()
    target_dir = Path(out_dir).resolve()

    fm_module: Any = None
    world_module: Any = None
    capture_started = False
    try:
        import fullmag as _fm  # type: ignore[import-not-found]
        import fullmag.world as _world  # type: ignore[import-not-found]

        fm_module = _fm
        world_module = _world
        if hasattr(world_module, "begin_script_capture"):
            world_module.begin_script_capture(script_file.parent)
            capture_started = True
    except ImportError:
        fm_module = None
        world_module = None

    try:
        script_globals = runpy.run_path(str(script_file), run_name="__main__")
        already_emitted = any(
            (target_dir / fname).is_file()
            for fname in ("observables.json", "result_summary.json", "fullmag_execution.json")
        )
        if not already_emitted and capture_started and fm_module is not None and world_module is not None:
            workspace_problem = (
                world_module.capture_workspace_problem()
                if hasattr(world_module, "capture_workspace_problem")
                else None
            )
            declared_stages = (
                list(world_module.capture_declared_stages())
                if hasattr(world_module, "capture_declared_stages")
                else []
            )
            executed_stages = (
                list(world_module.finish_script_capture())
                if hasattr(world_module, "finish_script_capture")
                else []
            )
            capture_started = False
            stages = executed_stages or declared_stages
            if stages or workspace_problem is not None:
                execute_captured_study(
                    fm_module=fm_module,
                    captured_stages=stages,
                    workspace_problem=workspace_problem,
                    script_globals=script_globals,
                    out_dir=target_dir,
                    script_path=script_file,
                )
    finally:
        if capture_started and world_module is not None and hasattr(world_module, "finish_script_capture"):
            try:
                world_module.finish_script_capture()
            except Exception:
                pass
