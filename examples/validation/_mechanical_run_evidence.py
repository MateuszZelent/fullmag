"""Validation of direct mechanical runs and decoding of archived field frames."""
from __future__ import annotations

import csv
import hashlib
import json
import math
from pathlib import Path
from typing import Any, Sequence

import numpy as np

if __package__:
    from ._zarr_rows import zarr_row
else:
    from _zarr_rows import zarr_row


def require_single_coupled_step(out_dir: Path, summary: dict[str, Any], dt_s: float) -> None:
    """Reject an initial observation masquerading as an ultrashort Heun step."""
    if not math.isfinite(dt_s) or dt_s <= 0.0:
        raise ValueError(f"{out_dir}: invalid requested step {dt_s!r} s")

    def require_one(value: Any, source: str) -> None:
        if type(value) is not int or value != 1:
            raise ValueError(f"{out_dir}: expected one step in {source}, got {value!r}")

    def require_dt(value: Any, source: str) -> None:
        if value is None or not math.isclose(float(value), dt_s, rel_tol=2e-12, abs_tol=0.0):
            raise ValueError(f"{out_dir}: expected {dt_s!r} s in {source}, got {value!r}")

    meta = json.loads((out_dir / "metadata.json").read_text(encoding="utf-8"))
    if summary.get("status") != "completed" or meta.get("status") != "completed":
        raise ValueError(f"{out_dir}: coupled run did not complete")
    require_one(summary.get("final_step"), "CLI final_step")
    require_one(meta.get("accepted_solver_steps"), "metadata accepted_solver_steps")
    with (out_dir / "scalars.csv").open(newline="", encoding="utf-8") as stream:
        rows = list(csv.DictReader(stream))
    if not rows or rows[-1].get("step") != "1":
        raise ValueError(f"{out_dir}: missing terminal scalar row for step 1")
    require_dt(rows[-1].get("time"), "scalar time")
    require_dt(rows[-1].get("solver_dt"), "scalar solver_dt")

    frames = json.loads((out_dir / "frames.json").read_text(encoding="utf-8")).get("frames")
    if not frames:
        raise ValueError(f"{out_dir}: missing terminal field frame")
    require_one(frames[-1].get("step"), "field frame step")
    require_dt(frames[-1].get("time_s"), "field frame time")

    # These one-step recipes request every field at both endpoints. Their
    # readers consume the final, uncompressed FP64 row of a single Zarr stage.
    stages = list((out_dir / "state.zarr" / "stages").glob("*/manifest.json"))
    if len(stages) != 1:
        raise ValueError(f"{out_dir}: expected a single Zarr stage")
    manifest = json.loads(stages[0].read_text(encoding="utf-8"))
    quantities = set(manifest.get("field_quantities", []))
    if (manifest.get("complete") is not True or not quantities
            or not quantities.issubset(frames[-1].get("quantity_ids", []))):
        raise ValueError(f"{out_dir}: incomplete terminal field index")
    fields = {p.name: p for p in (stages[0].parent / "fields").iterdir() if p.is_dir()}
    if not quantities.issubset(fields):
        raise ValueError(f"{out_dir}: missing terminal field array")
    for name in quantities:
        field = fields[name]
        spec = json.loads((field / ".zarray").read_text(encoding="utf-8"))
        shape = spec.get("shape", [])
        if (len(shape) != 2 or shape[0] != 2 or shape[1] <= 0 or spec.get("dtype") != "<f8"
                or spec.get("compressor") is not None):
            raise ValueError(f"{field}: invalid terminal field layout")
        try:
            terminal = zarr_row(field, 1)
        except ValueError as exc:
            raise ValueError(f"{field}: missing or invalid terminal field values") from exc
        if not np.isfinite(terminal).all():
            raise ValueError(f"{field}: missing or invalid terminal field values")

        # By default the stage store is the only copy. When the per-sample
        # series was requested too, both must hold the same SoA payload, and
        # a valid stage must not hide a series that a Zarr reader cannot see.
        regular = out_dir / "fields" / f"{name}.zarr"
        if not regular.is_dir():
            host = out_dir / "fields" / name / "step_000001.json"
            if not host.is_file():
                continue
            row = json.loads(host.read_text(encoding="utf-8"))
            require_one(row.get("step"), "JSON field step")
            require_dt(row.get("time"), "JSON field time")
            if row.get("observable") != name or not np.array_equal(
                np.ravel(row.get("values")), terminal
            ):
                raise ValueError(f"{host}: JSON field differs from terminal stage values")
            continue
        layout = json.loads((regular / ".zarray").read_text(encoding="utf-8"))
        dims = layout.get("shape", [])
        if (len(dims) != 3 or dims[0] != 2 or dims[1] * dims[2] != shape[1]
                or layout.get("chunks") != [1, *dims[1:]]
                or layout.get("dtype") != "<f8" or layout.get("compressor") is not None):
            raise ValueError(f"{regular}: invalid native field shape")
        with (regular / "samples.csv").open(newline="", encoding="utf-8") as stream:
            samples = list(csv.DictReader(stream))
        if (len(samples) != 2 or [row["step"] for row in samples] != ["0", "1"]
                or samples[-1]["chunk_key"] != "1.0.0"):
            raise ValueError(f"{regular}: invalid native field index")
        require_dt(samples[-1]["time"], "native field time")
        if (regular / "1.0.0").read_bytes() != terminal.tobytes():
            raise ValueError(f"{regular}: native field differs from terminal stage values")


def extract_lane_and_receipt(
    out_dir: Path,
    summary: dict[str, Any] | None = None,
    *,
    expected_engine: str | None = None,
    expected_device: str | None = None,
) -> tuple[str, dict[str, Any]]:
    meta_path = out_dir / "metadata.json"
    if not meta_path.is_file() or (summary or {}).get("status") != "completed":
        raise AssertionError(f"Missing completed run or metadata for {out_dir}")
    prov = json.loads(meta_path.read_text(encoding="utf-8")).get("execution_provenance") or {}
    resolution = prov.get("execution_resolution") or {}
    res_exec = resolution.get("resolved_execution") or {}
    fallback = resolution.get("fallback_occurred")
    backend, device = res_exec.get("backend"), res_exec.get("device")
    expected = {"backend": expected_engine, "device": expected_device, "precision": "double", "mode": "strict"}
    observed = prov.get("execution_engine")
    lane = {
        "cpu_reference": "fdm_cpu_reference", "cuda_fdm": "fdm_gpu_cuda", "fdm_cuda": "fdm_gpu_cuda",
        "mfem_cpu": "fem_cpu_native", "mfem_gpu": "fem_native_gpu",
    }.get(observed, observed)
    allowed = {
        ("fdm", "cpu"): ("fdm_cpu_reference", "fdm_cpu_native_hpc"),
        ("fdm", "gpu"): ("fdm_gpu_cuda",),
        ("fem", "cpu"): ("fem_cpu_native",),
        ("fem", "gpu"): ("fem_native_gpu",),
    }.get((backend, device), ())
    if (lane not in allowed or fallback is not False
            or any(v is not None and res_exec.get(k) != v for k, v in expected.items())):
        raise AssertionError(f"{out_dir}: expected {expected} without fallback, got {lane!r} and {resolution}")
    if device == "gpu":
        gpu = prov.get(f"{backend}_gpu_execution_receipt")
        if not isinstance(gpu, dict):
            raise AssertionError(f"Missing {backend} GPU execution receipt for {out_dir}")
        required = gpu.get("required_operator_mask")
        executed = gpu.get("executed_device_operator_mask")
        if (type(required) is not int or required <= 0 or type(executed) is not int
                or gpu.get("precision") != "double" or gpu.get("resolved") != "device_resident"
                or gpu.get("executed") != f"cuda_{backend}" or gpu.get("accounting_valid") is not True
                or gpu.get("resolved_device_operator_mask") != required or executed != required
                or any(gpu.get(key) != 0 for key in (
                    "fallback_count", "resolved_host_operator_mask", "resolved_unknown_operator_mask",
                    "executed_host_operator_mask", "executed_unknown_operator_mask",
                ))):
            raise AssertionError(f"Missing or inconsistent {backend} GPU operator accounting for {out_dir}")
        # FDM bits 19–22 select mechanical integrators and solvers. FEM bit
        # 13 is RHS/projection, also required for zero-correction Newton steps.
        if backend == "fdm" and not executed & (0b1111 << 19):
            raise AssertionError(f"No FDM mechanical device operator for {out_dir}")
        if backend == "fem" and (
            not executed & (1 << 13)
            or gpu.get("requested") != "strict_device"
            or gpu.get("execution_class") != "device_resident"
            or type(gpu.get("accepted_step_count")) is not int
            or gpu["accepted_step_count"] <= 0
            or any(gpu.get(key) != 0 for key in (
                "failed_attempt_count", "hot_loop_compute_h2d_bytes",
                "hot_loop_compute_d2h_bytes", "hot_loop_compute_host_sync_count",
            ))
        ):
            raise AssertionError(f"No valid FEM mechanical device step for {out_dir}")

    receipt: dict[str, Any] = {
        "execution_engine": prov.get("execution_engine"),
        "resolved_engine_id": prov.get("resolved_engine_id") or (summary or {}).get("resolved_engine_id"),
        "resolved_realization": prov.get("resolved_realization"),
        "resolved_execution": res_exec or None,
        "resolved_linear_solver": prov.get("resolved_linear_solver"),
        "device_name": prov.get("device_name"),
        "precision": prov.get("precision") or res_exec.get("precision"),
        "fallback_occurred": fallback,
    }
    for key in (
        "fdm_gpu_execution_receipt",
        "fem_gpu_execution_receipt",
        "fem_gpu_minimizer_execution_receipt",
        "piezoelectric_telemetry",
        "fem_mechanics_v21_telemetry",
        "fem_mechanics_v22_telemetry",
        "fdm_mechanics_v22_telemetry",
        "mechanics_v22_telemetry",
    ):
        if isinstance(prov.get(key), dict):
            receipt[key] = prov[key]
            step_allocs = prov[key].get("step_device_allocation_count")
            if isinstance(step_allocs, int) and step_allocs != 0:
                raise AssertionError(
                    f"Non-zero GPU step_device_allocation_count={step_allocs} in {out_dir} ({key})"
                )
    return lane, receipt


# Spectrum and response artifacts carry the concrete execution engine.
# G13 groups their comparisons under four backend/device names.
_SPECTRAL_LANES = {
    # (backend, device): (lane, eigen engine, response engine)
    ("fdm", "cpu"): ("fdm_cpu_native_hpc", "fdm_cpu_native_hpc", "fdm_cpu_native_hpc"),
    ("fdm", "gpu"): ("fdm_gpu_cuda", "fdm_cuda", "fdm_cuda"),
    ("fem", "cpu"): ("fem_cpu_native", "fem_eigen_cpu_baseline", "fem_cpu_native"),
    ("fem", "gpu"): ("fem_native_gpu", "fem_eigen_native_gpu", "fem_native_gpu"),
}


def _validate_spectral_device_name(
    provenance: dict[str, Any], *, expected_device: str, required: bool
) -> None:
    value = provenance.get("device_name")
    if value is None:
        if required:
            raise ValueError("Missing actual CUDA device name in FEM eigen provenance")
        return
    if not isinstance(value, str):
        raise ValueError("Invalid execution device_name")
    name = value.strip()
    folded = name.casefold()
    placeholders = {
        "", "gpu", "gpu 0", "gpu 0 (default)", "cuda", "cuda device", "cuda:0",
        "nvidia", "nvidia gpu", "nvidia gpu 0", "unknown", "unknown device", "none", "n/a",
        "not available", "unavailable",
    }
    if expected_device == "gpu":
        if folded in placeholders or folded.startswith(("gpu device", "cuda device")) or "cpu" in folded:
            raise ValueError("Missing actual CUDA device name or CPU device reported for GPU execution")
    elif any(token in folded for token in ("gpu", "cuda", "nvidia", "geforce", "quadro", "tesla")):
        raise ValueError("CPU spectral execution reports a GPU device name")


def _spectral_finite_number(value: Any, label: str, *, positive: bool = False) -> float:
    if isinstance(value, bool) or not isinstance(value, (int, float)) or not math.isfinite(float(value)):
        raise ValueError(f"Invalid spectral {label}: {value!r}")
    result = float(value)
    if positive and result <= 0.0:
        raise ValueError(f"Invalid spectral {label}: {value!r}")
    if not positive and result < 0.0:
        raise ValueError(f"Invalid spectral {label}: {value!r}")
    return result


def _spectral_solver_model(backend: str, device: str, kind: str) -> str:
    if backend == "fdm" and kind == "frequency_response":
        return ("fdm_virieux_harmonic_balance_3d_gpu_cudss_c64f" if device == "gpu"
                else "fdm_virieux_harmonic_balance_3d_cpu_mkl_pardiso_mtype13")
    if backend == "fdm" and kind == "eigenmodes":
        return ("fdm_virieux_floquet_1d_gpu_cusolver_xgeev" if device == "gpu"
                else "fdm_virieux_floquet_1d_cpu_mkl_zgeev")
    if backend == "fem" and kind == "frequency_response":
        return ("coupled_magnon_polaron_cudss_c64f" if device == "gpu"
                else "coupled_magnon_polaron_mkl_pardiso_mtype13")
    if backend == "fem" and kind == "eigenmodes":
        return ("coupled_magnon_polaron_gpu_cudss_block_ritz" if device == "gpu"
                else "coupled_magnon_polaron_cpu_slepc_gnhep")
    raise ValueError(f"Unsupported spectral solver mapping: {backend}/{device}/{kind}")


def _validate_spectral_cudss(document: dict[str, Any], label: str) -> None:
    status = document.get("cudss_npivots_status")
    value = document.get("cudss_npivots_max")
    if value is None:
        value = document.get("cudss_npivots_total")
    if status not in (None, "measured", "not_applicable", "unsupported"):
        raise ValueError(f"Unknown cuDSS pivot status in {label}: {status!r}")
    if status == "measured":
        if type(value) is not int or value < 0:
            raise ValueError(f"Invalid measured cuDSS pivot count in {label}")
    elif value is not None:
        raise ValueError(f"Unexpected cuDSS pivot count for {status!r} in {label}")


def _validate_spectral_gpu_flags(
    documents: list[tuple[str, dict[str, Any]]], expected: bool, *, required: bool = False
) -> None:
    for label, document in documents:
        if (required or "used_gpu" in document) and document.get("used_gpu") is not expected:
            raise ValueError(f"Missing or conflicting used_gpu in {label}")
        _validate_spectral_cudss(document, label)


def _g13_modes(payload: dict[str, Any]) -> list[dict[str, Any]]:
    modes = payload.get("modes")
    samples = payload.get("samples")
    if not isinstance(modes, list) or not modes:
        raise ValueError("Eigen spectrum has no modes")
    if any(not isinstance(mode, dict) for mode in modes):
        raise ValueError("Eigen spectrum contains a malformed mode")
    if samples is not None:
        if not isinstance(samples, list) or len(samples) != 1 or not isinstance(samples[0], dict):
            raise ValueError("G13 spectral plan requires exactly one k sample")
        sample_modes = samples[0].get("modes")
        if (not isinstance(sample_modes, list) or len(sample_modes) != len(modes)
                or any(not isinstance(mode, dict) for mode in sample_modes)):
            raise ValueError("Eigen spectrum root and sample mode counts differ")
        if modes != sample_modes:
            raise ValueError("Eigen spectrum root modes differ from the measured k sample")
        return sample_modes
    return modes


def _validate_g13_eigen_spectrum(
    diagnostics: dict[str, Any],
    payload: dict[str, Any],
    manifest: dict[str, Any] | None,
    provenance: dict[str, Any],
    *,
    backend: str,
    device: str,
    engine_id: str,
    mode_count: int,
) -> None:
    if payload.get("backend_engine_id") != engine_id:
        raise ValueError("Eigen spectrum backend_engine_id differs from the resolved engine")
    if manifest is not None and manifest.get("backend_engine_id") != engine_id:
        raise ValueError("Eigen manifest backend_engine_id differs from the resolved engine")
    expected_kind = (
        "coupled_magnon_polaron_modal_eigen" if backend == "fem"
        else "fdm_coupled_floquet_1d_modal_eigen"
    )
    artifacts = manifest.get("artifacts") if isinstance(manifest, dict) else None
    if (manifest is None or manifest.get("solve_kind") != expected_kind or not isinstance(artifacts, dict)
            or artifacts.get("spectrum_v2_path") != "eigen/spectrum.v2.json"
            or artifacts.get("solver_diagnostics_path") != "eigen/diagnostics/solver.v1.json"
            or payload.get("coupled_mechanics") is not True):
        raise ValueError("Eigen manifest does not describe the current planned spectral artifact")
    solver = provenance.get("resolved_linear_solver")
    if not isinstance(solver, str) or not solver.strip():
        raise ValueError("Missing resolved_linear_solver for spectral eigen run")
    models = [("spectrum", payload)]
    if manifest is not None:
        models.append(("frequency-domain manifest", manifest))
    for label, document in models:
        model = document.get("solver_model")
        if model is not None and model != solver:
            raise ValueError(f"{label} solver_model differs from resolved_linear_solver")
    _validate_spectral_gpu_flags(models, device == "gpu")
    exact = _spectral_solver_model(backend, device, "eigenmodes")
    if solver != exact:
        raise ValueError(f"Unexpected spectral solver model {solver!r}; expected {exact!r}")
    lower_solver = solver.lower()
    if device == "gpu":
        if (provenance.get("uses_cuda_kernels") is not True
                or "gpu" not in lower_solver
                or not any(token in lower_solver for token in ("cuda", "cudss", "cusolver"))):
            raise ValueError("GPU spectral eigen lacks executed CUDA kernels or a GPU solver model")
    elif provenance.get("uses_cuda_kernels") is True or "gpu" in lower_solver or "cudss" in lower_solver:
        raise ValueError("CPU eigen metadata reports a GPU solver or CUDA kernels")
    if backend == "fdm":
        if type(payload.get("used_gpu")) is not bool or payload["used_gpu"] is not (device == "gpu"):
            raise ValueError("FDM spectrum used_gpu differs from the requested device")
    modes = _g13_modes(payload)
    observed_count = payload.get("mode_count")
    if type(observed_count) is not int or observed_count != len(modes):
        raise ValueError("Eigen spectrum mode_count differs from the modes array")
    if observed_count != mode_count:
        raise ValueError(f"Eigen spectrum mode_count {observed_count} differs from plan count {mode_count}")
    for index, mode in enumerate(modes):
        frequency = mode.get("frequency_hz")
        if frequency is None:
            omega = mode.get("omega_re_rad_s", mode.get("omega_rad_s"))
            frequency = (
                None if omega is None
                else _spectral_finite_number(omega, f"mode {index} angular frequency", positive=True) / (2.0 * math.pi)
            )
        _spectral_finite_number(frequency, f"mode {index} frequency", positive=True)
        residual = _spectral_finite_number(mode.get("max_block_residual"), f"mode {index} residual")
        if residual > 1.0e-8:
            raise ValueError(f"Eigen mode residual exceeds the G13 tolerance: {residual!r}")
    if not isinstance(diagnostics, dict) or diagnostics.get("backend_engine_id") != engine_id:
        raise ValueError("Eigen solver diagnostics backend_engine_id differs from the resolved engine")
    if diagnostics.get("status") != "ready":
        raise ValueError("Eigen solver diagnostics are not ready")
    if diagnostics.get("solver_model") is not None and diagnostics["solver_model"] != solver:
        raise ValueError("Eigen solver diagnostics solver_model differs from execution provenance")
    if diagnostics.get("coupled_mechanics") is not True:
        raise ValueError("Eigen solver diagnostics are not coupled to mechanics")
    _validate_spectral_gpu_flags(
        [("eigen solver diagnostics", diagnostics)], device == "gpu", required=backend == "fdm"
    )


def _g13_response_paths(out_dir: Path) -> tuple[Path, Path]:
    v1 = out_dir / "response/magnetic_response_sweep.v1.json"
    v2 = out_dir / "response/magnetic_response_sweep.v2.json"
    if not v1.is_file() or not v2.is_file():
        raise ValueError(f"G13 requires current frequency-response v1 and v2 artifacts in {out_dir}")
    return v1, v2


def _validate_g13_complex_zarr(out_dir: Path, point: dict[str, Any], index: int) -> None:
    complex_field = point.get("u_complex")
    relative = complex_field.get("zarr_array_path") if isinstance(complex_field, dict) else None
    if not isinstance(relative, str) or not relative or "\\" in relative:
        raise ValueError(f"Frequency point {index} has no safe u_complex Zarr path")
    path = Path(relative)
    if path.is_absolute() or any(part in ("", ".", "..") for part in path.parts):
        raise ValueError(f"Frequency point {index} has an unsafe u_complex Zarr path")
    root = out_dir.resolve(strict=True)
    target = (out_dir / path).resolve(strict=True)
    if target != root and root not in target.parents:
        raise ValueError(f"Frequency point {index} u_complex Zarr path escapes its run")
    layout_path = target / ".zarray"
    if not layout_path.is_file():
        raise ValueError(f"Frequency point {index} is missing its u_complex Zarr layout")
    layout = json.loads(layout_path.read_text(encoding="utf-8"))
    shape = layout.get("shape") if isinstance(layout, dict) else None
    if (not isinstance(shape, list) or len(shape) < 2 or any(type(dim) is not int or dim <= 0 for dim in shape)
            or shape[-1] != 2 or layout.get("dtype") != "<f8"):
        raise ValueError(f"Frequency point {index} has an invalid complex Zarr shape")
    declared_shape = complex_field.get("shape")
    if declared_shape is not None and declared_shape != shape:
        raise ValueError(f"Frequency point {index} Zarr shape differs from its declared field shape")
    chunk = target / ".".join("0" for _ in shape)
    expected_bytes = math.prod(shape) * 8
    if not chunk.is_file() or chunk.stat().st_size != expected_bytes:
        raise ValueError(f"Frequency point {index} complex Zarr chunk differs from its declared shape")


def _validate_g13_frequency_response(
    out_dir: Path,
    manifest: dict[str, Any] | None,
    provenance: dict[str, Any],
    *,
    backend: str,
    device: str,
    engine_id: str,
    expected_frequencies_hz: list[float],
) -> dict[str, Any]:
    v1_path, v2_path = _g13_response_paths(out_dir)
    v1 = json.loads(v1_path.read_text(encoding="utf-8"))
    v2 = json.loads(v2_path.read_text(encoding="utf-8"))
    if not isinstance(v1, dict) or v1.get("schema_version") != "magnetic_response_sweep.v1":
        raise ValueError("Invalid frequency-response v1 schema")
    if not isinstance(v2, dict) or v2.get("schema_version") != "magnetic_response_sweep.v2":
        raise ValueError("Invalid frequency-response v2 schema")
    if v2.get("status") != "completed":
        raise ValueError("Frequency-response v2 status is not completed")
    if v2.get("complete") is not True:
        raise ValueError("Frequency-response v2 complete flag is not true")
    if v2.get("interrupted") is not False:
        raise ValueError("Frequency-response v2 interrupted flag is not false")
    if manifest is None or manifest.get("status") != "ready":
        raise ValueError("Frequency-response manifest is not ready")
    if manifest.get("backend_engine_id") != engine_id:
        raise ValueError("Frequency-response manifest backend_engine_id differs from execution")
    artifacts = manifest.get("artifacts")
    if (not isinstance(artifacts, dict)
            or artifacts.get("response_sweep_v1_path") != "response/magnetic_response_sweep.v1.json"
            or artifacts.get("response_sweep_v2_path") != "response/magnetic_response_sweep.v2.json"):
        raise ValueError("Frequency-response manifest does not bind the current v1/v2 artifacts")
    expected_kind = (
        "fdm_coupled_3d_harmonic_balance_response" if backend == "fdm"
        else "coupled_magnon_polaron_driven_response"
    )
    if manifest.get("solve_kind") != expected_kind:
        raise ValueError("Frequency-response manifest has an unexpected solve kind")
    if device == "gpu" and provenance.get("uses_cuda_kernels") is not True:
        raise ValueError("GPU frequency-response evidence does not prove executed CUDA kernels")
    if device == "cpu" and provenance.get("uses_cuda_kernels") is True:
        raise ValueError("CPU frequency-response provenance reports CUDA kernels")
    solver = provenance.get("resolved_linear_solver")
    exact = _spectral_solver_model(backend, device, "frequency_response")
    if not isinstance(solver, str) or not solver.strip() or solver != exact:
        raise ValueError(f"Unexpected frequency-response resolved_linear_solver: {solver!r}")
    for label, document in (("v1 sweep", v1), ("v2 sweep", v2)):
        if document.get("backend_engine_id") != engine_id:
            raise ValueError(f"Frequency-response {label} backend_engine_id differs from execution")
        if document.get("solver_model") != solver:
            raise ValueError(f"Frequency-response {label} solver_model differs from resolved_linear_solver")
        if document.get("coupled_mechanics") is not True:
            raise ValueError(f"Frequency-response {label} is not marked as coupled mechanics")
    if manifest.get("solver_model") is not None and manifest["solver_model"] != solver:
        raise ValueError("Frequency-response manifest solver_model differs from execution")
    _validate_spectral_gpu_flags(
        [("frequency-response v1", v1), ("frequency-response v2", v2)], device == "gpu", required=True
    )
    _validate_spectral_gpu_flags([("frequency-response manifest", manifest)], device == "gpu")
    for label, document in (("v1 sweep", v1), ("v2 sweep", v2)):
        points = document.get("points")
        if not isinstance(points, list) or len(points) != len(expected_frequencies_hz):
            raise ValueError(f"Frequency-response {label} point count differs from the plan")
        point_count = document.get("point_count")
        if point_count is not None and (type(point_count) is not int or point_count != len(points)):
            raise ValueError(f"Frequency-response {label} point_count differs from points")
        for index, (point, expected_frequency) in enumerate(zip(points, expected_frequencies_hz)):
            if not isinstance(point, dict):
                raise ValueError(f"Malformed frequency-response point {index}")
            actual = _spectral_finite_number(point.get("frequency_hz"), f"point {index} frequency", positive=True)
            if not math.isclose(actual, expected_frequency, rel_tol=2e-12, abs_tol=0.0):
                raise ValueError(f"Frequency-response point {index} frequency differs from the plan")
            residual = _spectral_finite_number(point.get("max_block_residual"), f"point {index} residual")
            if residual > 1.0e-8:
                raise ValueError(f"Frequency-response residual exceeds the G13 tolerance: {residual!r}")
            _validate_g13_complex_zarr(out_dir, point, index)
    if type(v1.get("point_count")) is not int or v1["point_count"] != len(expected_frequencies_hz):
        raise ValueError("Frequency-response v1 point_count differs from the plan")
    # The v1 and v2 serializers describe one run; bind the exact paired spectral samples.
    for index, (point_v1, point_v2) in enumerate(zip(v1["points"], v2["points"])):
        if (point_v1["frequency_hz"] != point_v2["frequency_hz"]
                or point_v1["max_block_residual"] != point_v2["max_block_residual"]
                or point_v1.get("u_complex") != point_v2.get("u_complex")):
            raise ValueError(f"Frequency-response v1/v2 point {index} differs")
    return v2


_SPECTRAL_INPUT_KEY = "g13_spectral_input_sha256"


def bind_spectral_input(problem: dict[str, Any]) -> dict[str, Any]:
    """Attach the digest of the complete G13 input without modifying the original model."""
    meta = problem.get("problem_meta")
    runtime = meta.get("runtime_metadata") if isinstance(meta, dict) else None
    if not isinstance(runtime, dict):
        raise ValueError("Missing G13 input metadata")
    # Hash the JSON input with just its own digest omitted. This also checks saved, already bound inputs.
    clean = dict(runtime)
    previous = clean.pop(_SPECTRAL_INPUT_KEY, None)
    bound = {**problem, "problem_meta": {**meta, "runtime_metadata": clean}}
    encoded = json.dumps(bound, sort_keys=True, separators=(",", ":"), ensure_ascii=False, allow_nan=False)
    digest = hashlib.sha256(encoded.encode("utf-8")).hexdigest()
    if _SPECTRAL_INPUT_KEY in runtime and previous != digest:
        raise ValueError("G13 spectral input was changed after binding")
    clean[_SPECTRAL_INPUT_KEY] = digest
    return bound


def _check_spectral_input(problem: dict[str, Any], metadata: dict[str, Any]) -> str:
    expected = bind_spectral_input(problem)["problem_meta"]["runtime_metadata"][_SPECTRAL_INPUT_KEY]
    meta = metadata.get("problem_meta")
    runtime = meta.get("runtime_metadata") if isinstance(meta, dict) else None
    if not isinstance(runtime, dict) or runtime.get(_SPECTRAL_INPUT_KEY) != expected:
        raise ValueError("Missing or mismatched G13 spectral input digest")
    return expected


def _g13_top_boundary(metadata: dict[str, Any], backend: str) -> str | None:
    """Read the resolved mechanical boundary for G13.2 from the solver plan."""
    plan = (metadata.get("execution_plan") or {}).get("backend_plan") or {}
    mechanics = plan.get("elastodynamics" if backend == "fdm" else "mechanical_plan") or {}
    top = []
    for item in mechanics.get("boundary_conditions") or []:
        if not isinstance(item, dict) or (backend == "fdm" and not isinstance(item.get("bc"), dict)):
            raise ValueError("Malformed resolved mechanical boundary condition")
        bc = item["bc"] if backend == "fdm" else item
        if bc.get("surface") == "slab-b-id:z+":
            if backend == "fdm" and (item.get("object_id"), item.get("surface")) != ("slab-b-id", "z+"):
                raise ValueError("Inconsistent resolved FDM boundary target")
            top.append(bc.get("kind"))
    if len(top) > 1:
        raise ValueError("Multiple resolved conditions for the same G13 boundary")
    return top[0] if top else None


def extract_spectral_lane_and_receipt(
    out_dir: Path,
    summary: dict[str, Any],
    *,
    problem_ir: dict[str, Any],
    expected_engine: str,
    expected_device: str,
    spectral_kind: str,
    expected_mode_count: int | None = None,
) -> tuple[str, dict[str, Any], dict[str, Any]]:
    """Validate the native artifacts for the explicitly selected G13 spectral run."""
    if expected_engine not in ("fdm", "fem") or expected_device not in ("cpu", "gpu"):
        raise ValueError("Invalid expected spectral engine or device")
    if spectral_kind not in ("eigenmodes", "frequency_response"):
        raise ValueError("Invalid G13 spectral kind")
    if not isinstance(problem_ir, dict) or not isinstance(summary, dict) or summary.get("status") != "completed":
        raise ValueError(f"{out_dir}: missing completed spectral plan or run summary")
    study = problem_ir.get("study")
    if not isinstance(study, dict) or study.get("kind") != spectral_kind:
        raise ValueError(f"{out_dir}: spectral type differs from the authored plan")
    runtime = ((problem_ir.get("problem_meta") or {}).get("runtime_metadata") or {}).get("runtime_selection")
    if not isinstance(runtime, dict):
        raise ValueError(f"{out_dir}: spectral plan is missing runtime selection")
    expected_precision = runtime.get("execution_precision")
    expected_mode = runtime.get("execution_mode")
    if (runtime.get("backend") != expected_engine or runtime.get("device") != expected_device
            or expected_precision != "double" or expected_mode != "strict"):
        raise ValueError(f"{out_dir}: spectral plan differs from the expected strict FP64 lane")
    from scripts.frequency_domain_generation import capture

    generation = capture(out_dir)
    if spectral_kind == "eigenmodes":
        if generation is None:
            raise ValueError(f"{out_dir}: missing modal generation marker")
        if generation.producer is not None and generation.producer.stage_kind != spectral_kind:
            raise ValueError(f"{out_dir}: generation producer is not an eigenmodes stage")
        metadata = generation.read_json_member("metadata.json")
        manifest = generation.read_json_member("frequency_domain/manifest.v1.json")
    else:
        # The harmonic solver publishes distinct v1/v2 sweeps and loose
        # complex arrays. Never combine these with a modal generation.
        if generation is not None:
            raise ValueError(f"{out_dir}: cannot pair loose G13 response arrays with a generation marker")
        metadata_path = out_dir / "metadata.json"
        if not metadata_path.is_file():
            raise ValueError(f"{out_dir}: missing metadata for spectral run")
        metadata = json.loads(metadata_path.read_text(encoding="utf-8"))
        manifest_path = out_dir / "frequency_domain/manifest.v1.json"
        if not manifest_path.is_file():
            raise ValueError(f"{out_dir}: missing frequency-domain manifest")
        manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
    if not isinstance(manifest, dict) or manifest.get("schema_version") != "frequency_domain_manifest.v1":
        raise ValueError(f"{out_dir}: malformed frequency-domain manifest")
    if not isinstance(metadata, dict) or metadata.get("status") != "completed":
        raise ValueError(f"{out_dir}: spectral metadata status is not completed")
    provenance = metadata.get("execution_provenance")
    if not isinstance(provenance, dict):
        raise ValueError(f"{out_dir}: missing spectral execution provenance")
    resolution = provenance.get("execution_resolution")
    if not isinstance(resolution, dict) or resolution.get("fallback_occurred") is not False:
        raise ValueError(f"{out_dir}: missing exact spectral execution resolution or fallback occurred")
    expected_resolution = {
        "backend": expected_engine, "device": expected_device, "precision": "double", "mode": "strict",
    }
    for request_name in ("authored_request", "effective_request", "resolved_execution"):
        request = resolution.get(request_name)
        if not isinstance(request, dict) or any(request.get(k) != v for k, v in expected_resolution.items()):
            raise ValueError(f"{out_dir}: {request_name} differs from the spectral plan")
    engine_id = provenance.get("execution_engine")
    lane, modal, harmonic = _SPECTRAL_LANES[(expected_engine, expected_device)]
    expected_id = modal if spectral_kind == "eigenmodes" else harmonic
    if engine_id != expected_id:
        raise ValueError(f"{out_dir}: execution engine {engine_id!r} differs from {expected_id} for {spectral_kind}")
    _validate_spectral_device_name(
        provenance, expected_device=expected_device,
        required=(expected_engine == "fem" and expected_device == "gpu" and spectral_kind == "eigenmodes"),
    )
    if provenance.get("precision") != "double":
        raise ValueError(f"{out_dir}: spectral execution is not double precision")
    if "lossy_fallback_used" in metadata and metadata["lossy_fallback_used"] is not False:
        raise ValueError(f"{out_dir}: lossy execution fallback is reported")
    if "fallback_occurred" in provenance and provenance["fallback_occurred"] is not False:
        raise ValueError(f"{out_dir}: execution provenance reports a fallback")
    solver = provenance.get("resolved_linear_solver")
    if not isinstance(solver, str) or not solver.strip():
        raise ValueError(f"{out_dir}: missing resolved_linear_solver for spectral run")
    receipt: dict[str, Any] = {
        "execution_engine": engine_id,
        "resolved_engine_id": provenance.get("resolved_engine_id") or summary.get("resolved_engine_id"),
        "resolved_realization": provenance.get("resolved_realization"),
        "resolved_execution": resolution.get("resolved_execution"),
        "resolved_linear_solver": solver,
        "device_name": provenance.get("device_name"),
        "precision": "double",
        "fallback_occurred": False,
    }
    if spectral_kind == "eigenmodes":
        assert generation is not None
        if "eigen/spectrum.v2.json" not in generation.members:
            raise ValueError(f"Missing current eigen spectrum v2 artifact in {out_dir}")
        if "eigen/diagnostics/solver.v1.json" not in generation.members:
            raise ValueError("Missing current eigen solver.v1 diagnostics artifact")
        spectrum = generation.read_json_member("eigen/spectrum.v2.json")
        diagnostics = generation.read_json_member("eigen/diagnostics/solver.v1.json")
        if not isinstance(spectrum, dict) or spectrum.get("schema_version") != "eigen_spectrum.v2":
            raise ValueError(f"Malformed current eigen spectrum v2 artifact in {out_dir}")
        planned_count = study.get("count")
        if type(planned_count) is not int or planned_count <= 0:
            raise ValueError(f"{out_dir}: eigenmode plan has no positive count")
        if expected_mode_count is not None and expected_mode_count != planned_count:
            raise ValueError(f"{out_dir}: requested mode count differs from the authored plan")
        _validate_g13_eigen_spectrum(
            diagnostics, spectrum, manifest, provenance, backend=expected_engine, device=expected_device,
            engine_id=engine_id, mode_count=planned_count,
        )
        receipt["input_sha256"] = _check_spectral_input(problem_ir, metadata)
        if generation.is_immutable():
            owner = generation.producer
            producer_meta = metadata["problem_meta"]["runtime_metadata"]
            if owner is None or any(
                producer_meta.get("producer_" + key) != value for key, value in vars(owner).items()
            ):
                raise ValueError(f"{out_dir}: generation producer differs from the published metadata")
        generation.ensure_current()
        receipt["generation_id"] = generation.generation_id
        receipt["generation_marker_sha256"] = generation.marker_sha256
        receipt["generation_producer"] = vars(generation.producer) if generation.producer is not None else None
        return lane, receipt, spectrum
    raw_frequencies = (study.get("frequencies_hz") or {}).get("values_hz")
    if not isinstance(raw_frequencies, list) or not raw_frequencies:
        raise ValueError(f"{out_dir}: frequency-response plan has no frequencies")
    frequencies = [_spectral_finite_number(value, "planned frequency", positive=True) for value in raw_frequencies]
    response = _validate_g13_frequency_response(
        out_dir, manifest, provenance, backend=expected_engine, device=expected_device,
        engine_id=engine_id, expected_frequencies_hz=frequencies,
    )
    receipt["input_sha256"] = _check_spectral_input(problem_ir, metadata)
    receipt["resolved_top_boundary"] = _g13_top_boundary(metadata, expected_engine)
    if capture(out_dir) is not None:
        raise ValueError(f"{out_dir}: generation appeared during response validation")
    return lane, receipt, response


def _scattering_medium(problem: dict[str, Any]) -> dict[str, Any]:
    """Compare both scattering inputs except for job labels and the driven face."""
    medium = {key: value for key, value in problem.items() if key != "problem_meta"}
    medium["mechanical_bcs"] = [
        bc for bc in problem["mechanical_bcs"] if bc.get("surface") != "slab-b-id:z+"
    ]
    assets = problem.get("geometry_assets") or {}
    if "fem_domain_mesh_asset" in assets:
        # G13 gives the two realizations different mesh names. Coordinates, elements
        # and periodic identifications must still match.
        domain = dict(assets["fem_domain_mesh_asset"])
        domain.pop("mesh_name", None)
        domain["mesh"] = {k: v for k, v in domain["mesh"].items() if k != "mesh_name"}
        medium["geometry_assets"] = {**assets, "fem_domain_mesh_asset": domain}
    return medium


def extract_spectral_response_pair(
    free: tuple[Path, dict[str, Any], dict[str, Any]],
    clamped: tuple[Path, dict[str, Any], dict[str, Any]],
    *,
    expected_engine: str,
    expected_device: str,
    frequencies_hz: Sequence[float],
) -> tuple[str, dict[str, dict[str, Any]], list[dict[str, Any]], list[dict[str, Any]]]:
    """Bind the two independent scattering drives to the same lane and frequency grid."""
    if free[0].resolve() == clamped[0].resolve():
        raise ValueError("Free and clamped responses require distinct output paths")
    receipts = {}
    points = {}
    lane = None
    for boundary, (folder, problem, summary) in (("free", free), ("clamped", clamped)):
        current, receipt, sweep = extract_spectral_lane_and_receipt(
            folder, summary, problem_ir=problem, expected_engine=expected_engine,
            expected_device=expected_device, spectral_kind="frequency_response",
        )
        # G13.2 varies only the top face of the second slab. Matching frequency grids
        # and execution devices cannot distinguish a reversed or repeated excitation.
        role = "traction_free" if boundary == "free" else "clamped"
        bcs = problem.get("mechanical_bcs")
        if not isinstance(bcs, list) or not all(isinstance(bc, dict) for bc in bcs):
            raise ValueError(f"Missing mechanical boundary conditions for the {boundary} response")
        top = [bc.get("kind") for bc in bcs if bc.get("surface") == "slab-b-id:z+"]
        if top != [role] or receipt["resolved_top_boundary"] != role:
            raise ValueError(f"Incorrect boundary condition for the {boundary} response")
        if lane is not None and current != lane:
            raise ValueError("Free and clamped execution lanes differ")
        lane = current
        receipts[boundary] = receipt
        points[boundary] = sweep["points"]
        if len(points[boundary]) != len(frequencies_hz) or any(
            not math.isclose(point["frequency_hz"], expected, rel_tol=2e-12, abs_tol=0.0)
            for point, expected in zip(points[boundary], frequencies_hz)
        ):
            raise ValueError(f"{boundary} sweep differs from the scattering frequency grid")
    first, second = _scattering_medium(free[1]), _scattering_medium(clamped[1])
    if first != second:
        keys = sorted(
            key for key in first.keys() | second.keys()
            if key not in first or key not in second or first[key] != second[key]
        )
        raise ValueError(f"Free and clamped media or meshes differ in {keys}")
    assert lane is not None
    return lane, receipts, points["free"], points["clamped"]


_MAGNETIC_PLANAR_FIELDS = frozenset(
    {
        "m",
        "H_eff",
        "B_eff",
        "H_ex",
        "H_demag",
        "H_ext",
        "H_ani",
        "H_dmi",
        "H_mel",
        "H_drive",
        "B_drive",
        "dm_dt",
    }
)


def _decode_zarr_field_frame(
    arr: np.ndarray, name: str, cc: int, zattrs: dict[str, Any]
) -> np.ndarray:
    if cc == 1:
        return arr.reshape(-1)
    if zattrs.get("storage_layout") in ("planar", "soa_component_major"):
        return arr.reshape(cc, -1).T.copy()
    if name in _MAGNETIC_PLANAR_FIELDS and not zattrs.get("storage_layout"):
        prov = zattrs.get("provenance") if isinstance(zattrs.get("provenance"), dict) else {}
        exec_eng = str(prov.get("execution_engine") or zattrs.get("execution_engine") or "")
        if exec_eng and exec_eng != "cpu_reference":
            return arr.reshape(cc, -1).T.copy()
    return arr.reshape(-1, cc)
