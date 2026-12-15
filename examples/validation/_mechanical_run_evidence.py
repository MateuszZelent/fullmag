"""Validation of direct mechanical runs and decoding of archived field frames."""
from __future__ import annotations

import csv
import json
import math
from pathlib import Path
from typing import Any

import numpy as np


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
                or spec.get("chunks") != [1, shape[1]] or spec.get("compressor") is not None):
            raise ValueError(f"{field}: invalid terminal field layout")
        chunk = field / "1.0"
        if (not chunk.is_file() or chunk.stat().st_size != 8 * shape[1]
                or not np.isfinite(np.fromfile(chunk, dtype="<f8")).all()):
            raise ValueError(f"{field}: missing or invalid terminal field values")

        # The independent native store and the stage contain the same SoA
        # payload for these FP64 cases. A valid stage does not imply that
        # the ordinary field series is visible to a Zarr reader.
        regular = out_dir / "fields" / f"{name}.zarr"
        if not regular.is_dir():
            host = out_dir / "fields" / name / "step_000001.json"
            if not host.is_file():
                raise ValueError(f"{out_dir}: missing regular field {name!r}")
            row = json.loads(host.read_text(encoding="utf-8"))
            require_one(row.get("step"), "JSON field step")
            require_dt(row.get("time"), "JSON field time")
            if row.get("observable") != name or not np.array_equal(
                np.ravel(row.get("values")), np.fromfile(chunk, dtype="<f8")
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
        if (regular / "1.0.0").read_bytes() != chunk.read_bytes():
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
