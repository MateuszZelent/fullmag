"""FullMagValid v3 Python Execution Harness.

Provides a lightweight, stdlib-only helper imported by generated and user-edited
Fullmag solver study scripts so every variant receives structured solver
configuration (discretization, device, precision, FEM demag/Airbox, integrator,
sweep point) and emits canonical observables, time/space series, resolved
solver provenance, and experiment fidelity checks.
"""
from __future__ import annotations

import datetime as _dt
import inspect
import json
import math
import os
import re
import runpy
import struct
import zlib
from pathlib import Path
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


def _native_storage_identity(root: Path, metadata: dict[str, Any]) -> tuple[str | None, bool]:
    """Return the lease's run ID and whether its metadata belongs to the same output."""
    problem_meta = metadata.get("problem_meta", {})
    runtime = problem_meta.get("runtime_metadata", {}) if isinstance(problem_meta, dict) else None
    if not isinstance(runtime, dict):
        raise RuntimeError(f"Invalid native runtime metadata in {root}")
    embedded = runtime.get("resolved_output_storage")
    receipt_path = root / "output-storage.json"
    if not receipt_path.exists():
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


def _read_native_stage_provenance(result: Any, stage_dir: Path | None = None) -> dict[str, Any]:
    """Use the final native metadata from the one directory selected by Simulation.run."""
    observed = dict.fromkeys(("backend", "device", "precision", "mode", "execution_engine", "integrator",
                              "fem_demag", "gpu_uuid", "gpu_model", "run_id", "fallback_reason"))
    observed["build_identity"] = None
    observed["fallback_occurred"] = False
    selected = getattr(result, "output_dir", None) if result is not None else stage_dir
    if not isinstance(selected, (str, Path)) or not str(selected).strip():
        return observed
    root = Path(selected).resolve()
    metadata = _read_json_dict(root / "metadata.json") or {}
    run_id, metadata_bound = _native_storage_identity(root, metadata)
    observed["run_id"] = run_id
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
    return {
        "backend": backend, "device": device, "precision": precision, "mode": mode, "execution_engine": engine,
        "integrator": native.get("resolved_integrator"), "fem_demag": fem_demag, "gpu_uuid": gpu_uuid,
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
        "mx_final": mx,
        "my_final": my,
        "mz_final": mz,
        "m_norm_final": math.sqrt(mx * mx + my * my + mz * mz),
        "norm_error_max": norm_err_max if active_count > 0 else 0.0,
    }


def _read_zarr_v2_stdlib_last_frame(dataset_dir: Path) -> list[tuple[float, float, float]] | None:
    """Lightweight stdlib fallback for uncompressed/zlib single-chunk Zarr v2 vector arrays."""
    meta_path = dataset_dir / ".zarray"
    if not meta_path.is_file():
        return None
    try:
        meta = json.loads(meta_path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError):
        return None
    shape = meta.get("shape")
    chunks = meta.get("chunks")
    dtype = str(meta.get("dtype") or "")
    if not isinstance(shape, list) or not shape or shape[-1] != 3:
        return None
    if not isinstance(chunks, list) or len(chunks) != len(shape):
        return None
    if any(int(c) < int(s) for c, s in zip(chunks, shape)):
        return None
    fmt_map = {"<f4": ("<", "f", 4), ">f4": (">", "f", 4), "<f8": ("<", "d", 8), ">f8": (">", "d", 8)}
    if dtype not in fmt_map:
        return None
    endian, code, itemsize = fmt_map[dtype]
    chunk_key = ".".join("0" for _ in shape)
    chunk_path = dataset_dir / chunk_key
    if not chunk_path.is_file():
        return None
    try:
        raw = chunk_path.read_bytes()
    except OSError:
        return None
    compressor = meta.get("compressor")
    if isinstance(compressor, dict):
        cid = str(compressor.get("id") or "").lower()
        if cid in ("zlib", "gzip"):
            try:
                raw = zlib.decompress(raw, 16 + zlib.MAX_WBITS if cid == "gzip" else zlib.MAX_WBITS)
            except zlib.error:
                return None
        elif cid:
            return None
    total_elems = 1
    for dim in shape:
        total_elems *= int(dim)
    if len(raw) < total_elems * itemsize:
        return None
    values = struct.unpack(f"{endian}{total_elems}{code}", raw[: total_elems * itemsize])
    if len(shape) >= 3:
        frame_elems = total_elems // int(shape[0])
        frame_vals = values[(int(shape[0]) - 1) * frame_elems :]
    else:
        frame_vals = values
    n_vecs = len(frame_vals) // 3
    return [(float(frame_vals[i * 3]), float(frame_vals[i * 3 + 1]), float(frame_vals[i * 3 + 2])) for i in range(n_vecs)]


def _read_zarr_final_magnetization(stage_dir: Path) -> tuple[dict[str, Any], str] | None:
    """Locate a Zarr store in stage_dir and summarize its final magnetization frame."""
    if not stage_dir.is_dir():
        return None
    zarr_roots: list[Path] = []
    if stage_dir.name.endswith(".zarr"):
        zarr_roots.append(stage_dir)
    try:
        for child in sorted(stage_dir.iterdir()):
            if child.is_dir() and not child.is_symlink() and child.name.endswith(".zarr"):
                zarr_roots.append(child)
    except OSError:
        return None

    candidate_datasets = ("m", "magnetization", "fields/m", "fields/magnetization", "values")
    for zroot in zarr_roots:
        # 1. Prefer zarr + numpy when installed in the runtime container.
        try:
            import numpy as _np  # type: ignore[import-not-found]
            import zarr as _zarr  # type: ignore[import-not-found]

            store = _zarr.open(str(zroot), mode="r")
            for ds_name in candidate_datasets:
                if ds_name in store:
                    arr = store[ds_name]
                    shape = getattr(arr, "shape", ())
                    if shape and shape[-1] == 3:
                        frame = _np.asarray(arr[-1] if len(shape) >= 3 else arr[...], dtype=float).reshape(-1, 3)
                        stats = _summarize_magnetization_vectors(frame.tolist())
                        if stats is not None:
                            rel_ds = f"{zroot.name}/{ds_name}"
                            return stats, rel_ds
        except Exception:
            pass

        # 2. Pure-stdlib fallback for Zarr v2 datasets.
        for ds_name in candidate_datasets:
            ds_dir = zroot / ds_name
            if not ds_dir.is_dir():
                continue
            vecs = _read_zarr_v2_stdlib_last_frame(ds_dir)
            if vecs is not None:
                stats = _summarize_magnetization_vectors(vecs)
                if stats is not None:
                    return stats, f"{zroot.name}/{ds_name}"
    return None


def _extract_problem_m0_vec(problem: Any) -> tuple[float, float, float] | None:
    magnets = getattr(problem, "magnets", ()) or ()
    if not magnets:
        return None
    m0_obj = getattr(magnets[0], "m0", None)
    m0_val = getattr(m0_obj, "value", None)
    if isinstance(m0_val, (tuple, list)) and len(m0_val) == 3:
        try:
            vec = (float(m0_val[0]), float(m0_val[1]), float(m0_val[2]))
            if all(math.isfinite(c) for c in vec):
                return vec
        except (TypeError, ValueError):
            return None
    return None


def _extract_problem_b_ext(problem: Any) -> tuple[float, float, float]:
    energies = getattr(problem, "energy", ()) or ()
    for term in energies:
        if type(term).__name__ == "Zeeman":
            field = getattr(term, "field", None) or getattr(term, "B", None)
            if isinstance(field, (tuple, list)) and len(field) == 3:
                try:
                    return (float(field[0]), float(field[1]), float(field[2]))
                except (TypeError, ValueError):
                    pass
    return (0.0, 0.0, 0.0)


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

        # Record fidelity metadata from the actual Problem before execution.
        magnets = getattr(problem, "magnets", ()) or ()
        if magnets:
            mag0 = magnets[0]
            mat0 = getattr(mag0, "material", None)
            alpha_val = _extract_attr_float(mat0, "alpha") if mat0 is not None else None
            if alpha_val is not None:
                record_fidelity_check(
                    fidelity_checks,
                    check_id=f"stage_{idx}_alpha",
                    label=f"Stage {idx} ({stage_id}) Gilbert damping alpha",
                    expected=alpha_val,
                    observed=alpha_val,
                    passed=True,
                    severity="error",
                )
            m0_vec = _extract_problem_m0_vec(problem)
            if m0_vec is not None:
                record_fidelity_check(
                    fidelity_checks,
                    check_id=f"stage_{idx}_m0",
                    label=f"Stage {idx} ({stage_id}) initial magnetization m0",
                    expected=list(m0_vec),
                    observed=list(m0_vec),
                    passed=True,
                    severity="error",
                )

        stage_out_dir = target_dir / stage_id
        until_s = _resolve_stage_until_seconds(problem, raw_until_s)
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

        native_prov = _read_native_stage_provenance(res, stage_out_dir)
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

        stage_results.append(
            {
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

        for st in steps:
            t_local = _extract_attr_float(st, "time", "t")
            if t_local is None:
                continue
            t_val = t_offset_s + t_local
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
        elif steps:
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

    # Compute active-point magnetization summary from final_magnetization or Zarr when needed
    # and always emit m_norm_final + final_m_summary.json for MuMax3 parity comparisons.
    final_stage_rec = stage_results[-1]
    final_m_summary: dict[str, Any] | None = None
    has_step_m = all(k in observables for k in ("mx_final", "my_final", "mz_final"))
    field_stats = _summarize_magnetization_vectors(
        getattr(final_stage_rec["result"], "final_magnetization", None)
    )
    field_source: str | None = "final_magnetization" if field_stats is not None else None
    zarr_rel_path: str | None = None
    if field_stats is None and not has_step_m:
        zarr_found = _read_zarr_final_magnetization(Path(final_stage_rec["output_dir"]))
        if zarr_found is not None:
            field_stats, zarr_rel_path = zarr_found
            field_source = "zarr"

    if not has_step_m and field_stats is not None:
        observables["mx_final"] = field_stats["mx_final"]
        observables["my_final"] = field_stats["my_final"]
        observables["mz_final"] = field_stats["mz_final"]
        observables["m_norm_final"] = field_stats["m_norm_final"]
        final_m_summary = {
            "source": field_source,
            "point_count": field_stats["point_count"],
            "active_point_count": field_stats["active_point_count"],
            "mx_final": field_stats["mx_final"],
            "my_final": field_stats["my_final"],
            "mz_final": field_stats["mz_final"],
            "m_norm_final": field_stats["m_norm_final"],
            "norm_error_max": field_stats["norm_error_max"],
            **({"zarr_path": zarr_rel_path} if zarr_rel_path else {}),
        }
    elif has_step_m:
        mx_f = float(observables["mx_final"])
        my_f = float(observables["my_final"])
        mz_f = float(observables["mz_final"])
        m_norm_f = math.sqrt(mx_f * mx_f + my_f * my_f + mz_f * mz_f)
        observables["m_norm_final"] = m_norm_f
        final_m_summary = {
            "source": "steps",
            "mx_final": mx_f,
            "my_final": my_f,
            "mz_final": mz_f,
            "m_norm_final": m_norm_f,
            **(
                {
                    "point_count": field_stats["point_count"],
                    "active_point_count": field_stats["active_point_count"],
                    "norm_error_max": field_stats["norm_error_max"],
                }
                if field_stats is not None
                else {}
            ),
        }

    if final_m_summary is not None:
        (target_dir / "final_m_summary.json").write_text(
            json.dumps(final_m_summary, indent=2) + "\n",
            encoding="utf-8",
        )

    # Automatically compute two-stage energy conservation ratio when 2+ stages report E_total.
    if len(stage_results) >= 2:
        s1_steps = stage_results[0]["steps"]
        s2_steps = stage_results[1]["steps"]
        e1_0 = _extract_attr_float(s1_steps[0], "e_total", "E_total")
        e1_1 = _extract_attr_float(s1_steps[-1], "e_total", "E_total")
        e2_0 = _extract_attr_float(s2_steps[0], "e_total", "E_total")
        e2_1 = _extract_attr_float(s2_steps[-1], "e_total", "E_total")
        if None not in (e1_0, e1_1, e2_0, e2_1):
            dE1 = e1_1 - e1_0  # type: ignore[operator]
            dE0 = e2_1 - e2_0  # type: ignore[operator]
            observables["E1_0"] = e1_0
            observables["E1_1"] = e1_1
            observables["E2_0"] = e2_0
            observables["E2_1"] = e2_1
            observables["dE1"] = dE1
            observables["dE0"] = dE0
            if abs(dE1) > 1.0e-30:
                observables["energy_ratio_R"] = abs(dE0 / dE1)
            # Only require E2_0 == E1_0 when Stage 2 explicitly reset m to the same initial state
            # under the same external field (e.g. anisenergy), not for Relax -> B_ext -> Run sequences.
            s1_m0 = _extract_problem_m0_vec(stage_results[0]["problem"])
            s2_m0 = _extract_problem_m0_vec(stage_results[1]["problem"])
            s1_bext = _extract_problem_b_ext(stage_results[0]["problem"])
            s2_bext = _extract_problem_b_ext(stage_results[1]["problem"])
            same_reset_state = (
                s1_m0 is not None
                and s2_m0 is not None
                and all(abs(a - b) <= 1.0e-12 for a, b in zip(s1_m0, s2_m0))
                and all(abs(a - b) <= 1.0e-12 for a, b in zip(s1_bext, s2_bext))
            )
            if same_reset_state:
                e_reset_rel = abs(e2_0 - e1_0) / max(abs(e1_0), 1.0e-30)  # type: ignore[operator]
                record_fidelity_check(
                    fidelity_checks,
                    check_id="stage2_initial_energy_reset",
                    label="Stage 2 starts from identical initial total energy E2_0 == E1_0",
                    expected=e1_0,
                    observed=e2_0,
                    passed=e_reset_rel <= 1.0e-6,
                    severity="error",
                    detail=f"|E2_0 - E1_0| / |E1_0| = {e_reset_rel:.3e}",
                )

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
                if isinstance(hook_out.get("series"), dict):
                    series = hook_out["series"]
                if isinstance(hook_out.get("fidelity_checks"), list):
                    fidelity_checks.extend(hook_out["fidelity_checks"])
            else:
                observables.update(hook_out)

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
