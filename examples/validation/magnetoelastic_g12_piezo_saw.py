#!/usr/bin/env python3
"""Canonical Qualification Gate G12: Coupled 2D/3D Piezoelectricity & SAW-IDT Validation Suite.

Synchronized 1:1 with Track B1 Implementation Contract (§1–§4) and Gates G9–G11 receipt schema:
1. G12.1 — 1D Parallel-Plate Piezoelectric Actuator, Open-Circuit Sensor & Floating Electrode
   on c-axis `AlN` & `ZnO` across ALL 4 LANES (`fdm_cpu`, `fdm_gpu`, `fem_cpu`, `fem_gpu`):
   - Actuator (`z-` clamped + grounded, `z+` traction-free + Dirichlet V_0):
       E_z = -V_0 / L, eps_33 = (e_33 / C^E_33) * E_z, u_z(L) = eps_33 * L,
       D_3 = (eps^S_33 + e_33^2 / C^E_33) * E_z, H_piezo = -(E_el + E_elec) (< 1e-8).
   - Open-circuit sensor (`z-` clamped + grounded, `z+` axial traction sigma_0 + D_3 = 0):
       C^D_33 = C^E_33 + e_33^2 / eps^S_33, eps_33 = sigma_0 / C^D_33,
       V_oc = (e_33 / eps^S_33) * eps_33 * L, H_piezo = 0.5 * C^D_33 * eps_33^2 * V_vol (< 1e-8).
   - Floating electrode with prescribed charge Q_0 (clamped strain eps = 0):
       V_elec = Q_0 * L / (eps^S_33 * A), E_elec = Q_0^2 / (2 * C), H_piezo = -E_elec (< 1e-8).
   - Gauss residual < 1e-10, CPU<->GPU parity < 1e-9, 4-lane parity < 1e-8.
2. G12.2 — Exact Stroh / Campbell-Jones 8x8 State-Space SAW Dispersion & K^2 Coupling
   across ALL 5 verified SI presets (`YZ-LiNbO3`, `128YX-LiNbO3`, `YX-LiTaO3`, `AlN`, `ZnO`):
   - Independent pure-Python/NumPy Stroh / Campbell-Jones 8x8 state-space root-finder oracle
     reproducing `YZ-LiNbO3` (v_short=3423.10 m/s, v_open_vac=3507.60 m/s, v_open_dn0=3509.34 m/s,
     K^2=4.82%-4.92%) and `128YX-LiNbO3` (v_short=3909.66 m/s, v_open_vac=4016.92 m/s, K^2=5.34%).
   - 1D Floquet (`fdm_cpu`/`fdm_gpu`) & FEM spectral `Eigenmodes` (`fem_cpu`/`fem_gpu`) matching
     oracle < 1%, verifying strict K^2 monotonicity (`YX-LiTaO3 < AlN < ZnO < YZ-LiNbO3 < 128YX-LiNbO3`),
     CPU<->GPU parity < 1e-9, plus FDM `piezo_saw_vacuum_{cpu,gpu}` vacuum half-space verification.
3. G12.3 — Alternating-Finger IDT Excitation, Reciprocity, Energy Balance & Coupled
   `Ni / YZ-LiNbO3` SAW-FMR Magnon-Polaron Hybridization across ALL 4 LANES:
   - Harmonic IDT `FrequencyResponse` on `YZ-LiNbO3` showing synchronous peak at f_0 = v_SAW / Lambda
     with complex `phi_e_complex` export and positive absorbed power.
   - Time-domain IDT Hann-burst excitation & lossless ring-down energy/enthalpy conservation
     (`H_piezo == E_el + E_elec`, `E_kin_el + H_piezo == const`, `gauss_residual_norm < 1e-10`).
   - TX<->RX floating-electrode reciprocity `|V_RX(1->2) - V_RX(2->1)| / |V_RX| < 1e-6` on `YZ-LiNbO3`.
   - Coupled `Ni / YZ-LiNbO3` heterostructure: SAW-FMR magnon-polaron anticrossing gap in `Eigenmodes`
     matching Kittel + SAW dispersion oracle AND IDT-driven SAW-FMR magnetization precession in
     `FrequencyResponse` (with resonant bias enhancement and B_1=B_2=0 zero-torque ablation).
4. G12.4 — Fail-Closed Negative Gates:
   - FP32 (`precision="single"`) rejected (`piezoelectric_requires_fp64_double`),
   - Non-SPD permittivity epsilon^S rejected (`invalid_piezoelectric_permittivity_not_spd`),
   - `Piezoelectricity` without `Elasticity` rejected (`piezoelectric_requires_object_elasticity`),
   - `ElectricBoundary` without `Piezoelectricity` rejected (`electric_bc_requires_piezoelectric_module`),
   - Unpinned piezo component with nonzero total charge rejected
     (`piezo_unpinned_component_charge_neutrality_violated`).
"""
from __future__ import annotations

import argparse
import copy
from dataclasses import asdict, dataclass
from datetime import datetime, timezone
import hashlib
import json
import math
import os
from pathlib import Path
import shutil
import subprocess
import sys
from typing import Any

import numpy as np

REPO_ROOT = Path(__file__).resolve().parents[2]
for _p in (
    Path("/opt/fullmag/source/packages/fullmag-py/src"),
    REPO_ROOT / "packages" / "fullmag-py" / "src",
    REPO_ROOT / "python",
):
    if _p.is_dir() and str(_p) not in sys.path:
        sys.path.insert(0, str(_p))

import fullmag as fm  # noqa: E402
from fullmag.model.mechanics import (  # noqa: E402
    EPSILON_0_F_PER_M,
    RayleighDamping,
    _stress_bond_matrix,
)
from fullmag.model.spin_torque import PiecewiseLinearEnvelope, TimeEnvelopePoint  # noqa: E402

if __package__:
    from ._zarr_rows import zarr_row
else:
    from _zarr_rows import zarr_row

if __package__:
    from ._mechanical_equilibrium_snapshot import final_displacement
    from ._mechanical_run_evidence import (
        _MAGNETIC_PLANAR_FIELDS, _decode_zarr_field_frame,
        extract_lane_and_receipt as _mechanical_run_receipt,
    )
else:
    from _mechanical_equilibrium_snapshot import final_displacement
    from _mechanical_run_evidence import (
        _MAGNETIC_PLANAR_FIELDS, _decode_zarr_field_frame,
        extract_lane_and_receipt as _mechanical_run_receipt,
    )

GATE_ID = "G12_piezo_saw"
MU0 = 4.0 * math.pi * 1.0e-7
GAMMA0 = 2.2127615e5  # mu0 * |gamma_e| [m / (A * s)]

ALL_FOUR_LANES: tuple[tuple[str, str], ...] = (
    ("fdm", "cpu"),
    ("fdm", "gpu"),
    ("fem", "cpu"),
    ("fem", "gpu"),
)

# Strictly monotonic order of electromechanical coupling K^2 across all 5 verified SI presets.
G12_PRESET_ORDER: tuple[str, ...] = (
    "YX-LiTaO3",
    "AlN",
    "ZnO",
    "YZ-LiNbO3",
    "128YX-LiNbO3",
)

# Canonical Ni thin-film parameters for coupled Ni / YZ-LiNbO3 SAW-FMR hybridization (G12.3).
NI_RHO = 8900.0
NI_E_PA = 200.0e9
NI_NU = 0.31
NI_MS = 4.85e5
NI_AEX = 8.0e-12
NI_ALPHA = 0.02
NI_B1 = 6.2e6
NI_B2 = 4.3e6

_VOIGT_MAP: dict[tuple[int, int], int] = {
    (0, 0): 0,
    (1, 1): 1,
    (2, 2): 2,
    (1, 2): 3,
    (2, 1): 3,
    (0, 2): 4,
    (2, 0): 4,
    (0, 1): 5,
    (1, 0): 5,
}

_CLI_BIN_CACHE: str | None = None


# ─────────────────────────────────────────────────────────────────────────────
# CLI & Lane Helpers
# ─────────────────────────────────────────────────────────────────────────────


def parse_lanes(lane_spec: str) -> list[tuple[str, str]]:
    """Resolve CLI `--lane` selector into an ordered list of `(engine, device)` pairs."""
    tok = str(lane_spec).strip().lower().replace("-", "_")
    mapping: dict[str, list[tuple[str, str]]] = {
        "all": list(ALL_FOUR_LANES),
        "fdm": [("fdm", "cpu"), ("fdm", "gpu")],
        "fem": [("fem", "cpu"), ("fem", "gpu")],
        "cpu": [("fdm", "cpu"), ("fem", "cpu")],
        "gpu": [("fdm", "gpu"), ("fem", "gpu")],
        "fdm_cpu": [("fdm", "cpu")],
        "fdm_gpu": [("fdm", "gpu")],
        "fem_cpu": [("fem", "cpu")],
        "fem_gpu": [("fem", "gpu")],
    }
    if tok not in mapping:
        raise ValueError(f"Unsupported --lane {lane_spec!r}; choose from {sorted(mapping)}")
    return mapping[tok]


def _get_cli_binary() -> str:
    global _CLI_BIN_CACHE
    if _CLI_BIN_CACHE is not None:
        return _CLI_BIN_CACHE
    for cand in (
        os.environ.get("FULLMAG_CLI_BIN"),
        os.environ.get("FULLMAG_BIN"),
        "/opt/fullmag/package/bin/fullmag-bin",
        "/opt/fullmag/bin/fullmag-bin",
        shutil.which("fullmag-bin"),
    ):
        if cand and Path(cand).is_file() and os.access(cand, os.X_OK):
            _CLI_BIN_CACHE = str(cand)
            return _CLI_BIN_CACHE
    raise RuntimeError("fullmag-bin not found; run inside managed Docker DEV backend container")


def _extract_json(text: str) -> dict[str, Any]:
    start = text.find("{")
    end = text.rfind("}")
    if start < 0 or end < start:
        raise AssertionError(f"Expected JSON payload in output, got:\n{text[:1000]}")
    return json.loads(text[start : end + 1])


def zarr_tree_sha256(root: Path) -> str:
    """Compute a deterministic SHA-256 digest over a `.zarr` output archive."""
    target = root / "state.zarr" if (root / "state.zarr").is_dir() else root
    h = hashlib.sha256()
    files = sorted(
        p for p in target.rglob("*") if p.is_file() and "performance" not in p.relative_to(target).parts
    )
    if not files:
        raise AssertionError(f"No files found inside archive {target}")
    for path in files:
        rel = path.relative_to(target).as_posix().encode("utf-8")
        h.update(rel)
        h.update(b"\0")
        h.update(path.read_bytes())
        h.update(b"\0")
    return h.hexdigest()


def write_measurement_archive(directory: Path, receipt: dict[str, Any], measurements: dict[str, float]) -> str:
    """Write a canonical Zarr v2 measurement archive for probe/oracle/negative-gate receipts."""
    root = directory / "state.zarr"
    array = root / "measurements"
    array.mkdir(parents=True, exist_ok=True)
    names = list(measurements)
    values = np.asarray(list(measurements.values()), dtype="<f8")
    if not values.size or not np.isfinite(values).all():
        raise ValueError(f"Incomplete G12 measurements in {directory}: {measurements}")
    (root / ".zgroup").write_text('{"zarr_format":2}', encoding="utf-8")
    (root / ".zattrs").write_text(json.dumps(receipt, sort_keys=True, allow_nan=False), encoding="utf-8")
    (array / ".zattrs").write_text(json.dumps({"quantities": names}), encoding="utf-8")
    (array / ".zarray").write_text(
        json.dumps(
            {
                "zarr_format": 2,
                "shape": [len(names)],
                "chunks": [len(names)],
                "dtype": "<f8",
                "compressor": None,
                "fill_value": None,
                "order": "C",
                "filters": None,
            }
        ),
        encoding="utf-8",
    )
    (array / "0").write_bytes(values.tobytes())
    return zarr_tree_sha256(directory)


def extract_lane_and_receipt(
    out_dir: Path,
    summary: dict[str, Any] | None = None,
    *,
    expected_engine: str | None = None,
    expected_device: str | None = None,
) -> tuple[str, dict[str, Any]]:
    if out_dir.suffix == ".zarr":
        return _mechanical_run_receipt(
            out_dir, summary, expected_engine=expected_engine, expected_device=expected_device,
        )
    meta: dict[str, Any] = {}
    for cand_name in ("metadata.json", "manifest.json", "eigenmodes.json", "frequency_response.json"):
        cand_path = out_dir / cand_name
        if cand_path.is_file():
            try:
                meta = json.loads(cand_path.read_text(encoding="utf-8"))
                break
            except Exception:
                pass
    prov = meta.get("execution_provenance") or (summary or {}).get("execution_provenance") or {}
    res_exec = (
        (prov.get("execution_resolution") or {}).get("resolved_execution")
        or (summary or {}).get("resolved_execution")
        or meta.get("resolved_execution")
        or {}
    )
    backend = str(res_exec.get("backend") or meta.get("backend") or (summary or {}).get("backend") or "")
    device = str(
        res_exec.get("device")
        or prov.get("resolved_device")
        or meta.get("device")
        or (summary or {}).get("device")
        or ""
    )
    engine_tok = str(
        prov.get("resolved_realization")
        or prov.get("resolved_engine_id")
        or prov.get("execution_engine")
        or meta.get("resolved_engine_id")
        or (summary or {}).get("resolved_engine_id")
        or ""
    )
    lane = {
        "cpu_reference": "fdm_cpu_reference",
        "cuda_fdm": "fdm_gpu_cuda",
        "fdm_cuda": "fdm_gpu_cuda",
        "mfem_cpu": "fem_cpu_native",
        "mfem_gpu": "fem_native_gpu",
    }.get(engine_tok, engine_tok)
    lane_devices = {
        "fdm_cpu_reference": ("fdm", "cpu"),
        "fdm_cpu_native_hpc": ("fdm", "cpu"),
        "fdm_gpu_cuda": ("fdm", "gpu"),
        "fem_cpu_native": ("fem", "cpu"),
        "fem_native_gpu": ("fem", "gpu"),
    }
    device = "gpu" if device == "cuda" else device
    if not lane:
        matches = [key for key, pair in lane_devices.items() if pair == (backend, device)]
        if len(matches) == 1:
            lane = matches[0]
    if lane not in lane_devices:
        raise AssertionError(f"Unverified execution for {out_dir}: {engine_tok!r} {backend!r} {device!r}")
    actual_engine, actual_device = lane_devices[lane]
    if ((backend and backend != actual_engine) or (device and device != actual_device)
            or (expected_engine is not None and expected_engine != actual_engine)
            or (expected_device is not None and expected_device != actual_device)):
        raise AssertionError(
            f"Inconsistent execution for {out_dir}: {lane!r}, {backend!r}, {device!r}, "
            f"requested {expected_engine!r} {expected_device!r}"
        )
    fallback = (prov.get("execution_resolution") or {}).get("fallback_occurred")
    if fallback is True:
        raise AssertionError(f"Silent fallback occurred in {out_dir}: {prov}")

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
    if isinstance(prov.get("piezoelectric_telemetry"), dict):
        receipt["piezoelectric_telemetry"] = prov["piezoelectric_telemetry"]
    for key in (
        "fdm_gpu_execution_receipt",
        "fem_gpu_execution_receipt",
        "fem_gpu_minimizer_execution_receipt",
    ):
        if isinstance(prov.get(key), dict):
            receipt[key] = prov[key]
            step_allocs = prov[key].get("step_device_allocation_count")
            if isinstance(step_allocs, int) and step_allocs != 0:
                raise AssertionError(
                    f"Non-zero GPU step_device_allocation_count={step_allocs} in {out_dir} ({key})"
                )
    return lane, receipt


def _attach_zarr_stage_autosave(
    ir: dict[str, Any],
    *,
    stage_id: str,
    fields: tuple[str, ...],
    scalars: tuple[str, ...],
    every_s: float,
) -> dict[str, Any]:
    out = copy.deepcopy(ir)
    out.setdefault("problem_meta", {}).setdefault("runtime_metadata", {})["active_stage_id"] = stage_id
    out["study"]["sampling"]["outputs"] = [
        {"kind": "field", "name": q, "every_seconds": every_s} for q in fields
    ] + [{"kind": "scalar", "name": s, "every_seconds": every_s} for s in scalars]
    is_relax = out.get("study", {}).get("kind") == "relaxation"
    table_cfg: dict[str, Any] = {
        "kind": "table_autosave",
        "quantities": ["step", "t", "dt", *(s.lower() for s in scalars)],
    }
    if is_relax:
        table_cfg["every_steps"] = 1
    else:
        table_cfg["sample_period_s"] = every_s
    out["study"]["sampling"]["stage_autosave"] = {
        "kind": "stage_autosave",
        "target": "state",
        "layout": "continuous",
        "format": "zarr",
        "table": table_cfg,
        "fields": [
            (
                {"kind": "field_autosave", "quantity": q, "every_steps": 1}
                if is_relax
                else {"kind": "field_autosave", "quantity": q, "every_seconds": every_s}
            )
            for q in fields
        ],
    }
    return out


def _set_fem_rho_inf(ir: dict[str, Any], rho_inf: float) -> dict[str, Any]:
    out = copy.deepcopy(ir)
    rmeta = out.setdefault("problem_meta", {}).setdefault("runtime_metadata", {})
    mpol = rmeta.setdefault("mechanical_policy", {})
    mpol["rho_inf"] = float(rho_inf)
    return out


def plan_problem_json(
    ir: dict[str, Any],
    ir_path: Path,
    *,
    expect_ok: bool = True,
) -> tuple[int, dict[str, Any] | None, str]:
    ir_path.parent.mkdir(parents=True, exist_ok=True)
    ir_path.write_text(json.dumps(ir), encoding="utf-8")
    env = os.environ.copy()
    env.pop("CUDA_LAUNCH_BLOCKING", None)
    proc = subprocess.run(
        [_get_cli_binary(), "plan-json", "--execution-plan", str(ir_path)],
        capture_output=True,
        text=True,
        env=env,
        check=False,
    )
    combined = proc.stdout + "\n" + proc.stderr
    if expect_ok and proc.returncode != 0:
        raise AssertionError(f"plan-json failed (rc={proc.returncode}):\n{combined}")
    parsed = _extract_json(proc.stdout) if proc.returncode == 0 else None
    return proc.returncode, parsed, combined


def run_problem_direct(
    ir: dict[str, Any],
    *,
    until_s: float | None,
    out_dir: Path,
    expect_ok: bool = True,
) -> tuple[dict[str, Any] | None, Path, int, str]:
    out_dir.parent.mkdir(parents=True, exist_ok=True)
    if out_dir.exists():
        shutil.rmtree(out_dir)
    ir_path = out_dir.parent / f"{out_dir.stem}.problem.json"
    ir_path.write_text(json.dumps(ir), encoding="utf-8")
    env = os.environ.copy()
    env.pop("CUDA_LAUNCH_BLOCKING", None)
    proc = subprocess.run(
        [
            _get_cli_binary(),
            "run-problem-json-direct",
            str(ir_path),
            "--until",
            f"{(0.0 if until_s is None else until_s):.17e}",
            "--output-dir",
            str(out_dir),
        ],
        capture_output=True,
        text=True,
        env=env,
        check=False,
    )
    combined = proc.stdout + "\n" + proc.stderr
    if expect_ok and proc.returncode != 0:
        raise AssertionError(
            f"run-problem-json-direct failed (rc={proc.returncode}) for {out_dir.name}:\n{combined}"
        )
    summary = _extract_json(proc.stdout) if proc.returncode == 0 else None
    return summary, out_dir, proc.returncode, combined


def run_probe(cmd_name: str, case: str) -> dict[str, Any]:
    env = os.environ.copy()
    env.pop("CUDA_LAUNCH_BLOCKING", None)
    proc = subprocess.run(
        [_get_cli_binary(), cmd_name, "--case", case],
        capture_output=True,
        text=True,
        env=env,
        check=False,
    )
    if proc.returncode != 0:
        raise AssertionError(
            f"{cmd_name} --case {case} failed (rc={proc.returncode}):\n"
            f"STDOUT:\n{proc.stdout}\nSTDERR:\n{proc.stderr}"
        )
    return _extract_json(proc.stdout)


# ─────────────────────────────────────────────────────────────────────────────
# Zarr / Spectral Output Loaders
# ─────────────────────────────────────────────────────────────────────────────


def _extract_submesh_node_indices(name: str, zattrs: dict[str, Any]) -> Any:
    node_idx = zattrs.get("explicit_node_indices") or zattrs.get("mech_node_indices")
    if node_idx is None and isinstance(zattrs.get("layout"), dict):
        node_idx = (
            zattrs["layout"].get("explicit_node_indices")
            or zattrs["layout"].get("mech_node_indices")
        )
    if node_idx is None and name not in _MAGNETIC_PLANAR_FIELDS:
        prov = zattrs.get("provenance") if isinstance(zattrs.get("provenance"), dict) else {}
        node_idx = prov.get("fem_mech_submesh_node_indices") or prov.get("explicit_node_indices")
    return node_idx


def _remap_submesh(mat: np.ndarray, node_idx: Any) -> np.ndarray:
    if node_idx is not None and len(node_idx) == len(mat):
        n_parent = max(int(i) for i in node_idx) + 1
        parent = np.zeros((n_parent,) + mat.shape[1:], dtype=np.float64)
        parent[np.asarray(node_idx, dtype=np.int64)] = mat
        return parent
    return mat


def load_all_frames(out_dir: Path, name: str) -> list[np.ndarray]:
    stages_dir = out_dir / "state.zarr" / "stages"
    if stages_dir.is_dir():
        cands = sorted(stages_dir.glob(f"*/fields/{name}"))
        if cands:
            fdir = cands[-1]
            zarray = json.loads((fdir / ".zarray").read_text(encoding="utf-8"))
            zattrs = json.loads((fdir / ".zattrs").read_text(encoding="utf-8"))
            n_frames = int(zarray["shape"][0])
            default_cc = (
                6
                if name in ("eps", "sigma")
                else (1 if (name in ("phi_e", "pressure") or name.startswith("eden_")) else 3)
            )
            cc = int(zattrs.get("component_count", default_cc))
            node_idx = _extract_submesh_node_indices(name, zattrs)
            frames: list[np.ndarray] = []
            for idx in range(n_frames):
                arr = zarr_row(fdir, idx)
                mat = _decode_zarr_field_frame(arr, name, cc, zattrs)
                frames.append(_remap_submesh(mat, node_idx))
            return frames
    field_dir = out_dir / "fields" / name
    if field_dir.is_dir():
        files = sorted(field_dir.glob("step_*.json"))
        if files:
            frames = []
            for fp in files:
                snap = json.loads(fp.read_text(encoding="utf-8"))
                cc = int(snap["component_count"])
                arr = np.asarray(snap["values"], dtype=np.float64)
                mat = arr.reshape(-1) if cc == 1 else arr.reshape(-1, cc)
                frames.append(_remap_submesh(mat, snap.get("layout", {}).get("explicit_node_indices")))
            return frames
    raise AssertionError(f"Missing field {name!r} in {out_dir}")


def load_field(out_dir: Path, name: str, *, index: int = -1) -> np.ndarray:
    return load_all_frames(out_dir, name)[index]


def load_table_rows(out_dir: Path) -> list[dict[str, float]]:
    stages_dir = out_dir / "state.zarr" / "stages"
    if stages_dir.is_dir():
        table_dirs = sorted(stages_dir.glob("*/table"))
        if table_dirs:
            tdir = table_dirs[-1]
            zarray = json.loads((tdir / ".zarray").read_text(encoding="utf-8"))
            zattrs = json.loads((tdir / ".zattrs").read_text(encoding="utf-8"))
            cols = [str(c) for c in zattrs["quantities"]]
            n_rows, n_cols = int(zarray["shape"][0]), int(zarray["shape"][1])
            chunk_rows = int(zarray["chunks"][0])
            rows_out: list[dict[str, float]] = []
            for r in range(n_rows):
                cidx = r // chunk_rows
                off = r % chunk_rows
                raw = np.frombuffer((tdir / f"{cidx}.0").read_bytes(), dtype="<f8").reshape(-1, n_cols)
                row_d: dict[str, float] = {}
                for j, col in enumerate(cols):
                    val = float(raw[off, j])
                    row_d[col] = val
                    row_d[col.lower()] = val
                rows_out.append(row_d)
            return rows_out
    raise AssertionError(f"Missing Zarr table in {out_dir}")


def _read_spectrum_modes(out_dir: Path) -> list[dict[str, Any]]:
    candidates: list[Path] = [
        out_dir / "eigen" / "spectrum.v2.json",
        out_dir / "eigen" / "spectrum.v3.json",
        out_dir / "eigen" / "spectrum.json",
        out_dir / "spectrum.v2.json",
    ]
    candidates.extend(sorted(out_dir.rglob("spectrum.v2.json")))
    candidates.extend(sorted(out_dir.rglob("spectrum.json")))
    for path in candidates:
        if path.is_file():
            payload = json.loads(path.read_text(encoding="utf-8"))
            if isinstance(payload, dict) and "modes" in payload:
                return list(payload["modes"])
            if isinstance(payload, list):
                return list(payload)
    raise AssertionError(f"Missing spectrum modes JSON in {out_dir}")


def _read_response_sweep(out_dir: Path) -> dict[str, Any]:
    path = out_dir / "response" / "magnetic_response_sweep.v1.json"
    if not path.is_file():
        raise AssertionError(f"Missing frequency response sweep JSON: {path}")
    return json.loads(path.read_text(encoding="utf-8"))


def _load_response_complex_zarr(out_dir: Path, point: dict[str, Any], key: str) -> np.ndarray:
    ref = point.get(key)
    if not isinstance(ref, dict) or "zarr_array_path" not in ref:
        raise AssertionError(f"Missing complex Zarr ref {key!r} in frequency response point: {sorted(point)}")
    arr_dir = out_dir / ref["zarr_array_path"]
    meta = json.loads((arr_dir / ".zarray").read_text(encoding="utf-8"))
    shape = tuple(int(s) for s in meta["shape"])
    chunk_name = ".".join(["0"] * len(shape))
    raw = np.fromfile(arr_dir / chunk_name, dtype="<f8").reshape(shape)
    return raw[..., 0] + 1j * raw[..., 1]


def _max_gauss_residual(rows: list[dict[str, float]]) -> float:
    """A final solver scalar cannot certify earlier samples in a time trace."""
    if not rows:
        raise AssertionError("Missing Gauss residual time trace")
    return max(_extract_gauss_residual(row, {}, None) for row in rows)


def _extract_gauss_residual(
    row: dict[str, float],
    receipt: dict[str, Any],
    summary: dict[str, Any] | None,
) -> float:
    for src_val in (
        row.get("gauss_residual_norm"),
        (receipt.get("piezoelectric_telemetry") or {}).get("gauss_residual_norm"),
        (summary or {}).get("final_gauss_residual_norm"),
    ):
        if src_val is None:
            continue
        if type(src_val) not in (int, float) or not math.isfinite(src_val) or src_val < 0:
            raise AssertionError(f"Invalid measured Gauss residual norm: {src_val!r}")
        return float(src_val)
    raise AssertionError("Missing measured Gauss residual norm")


# ─────────────────────────────────────────────────────────────────────────────
# Conforming Structured Tet4 Mesh Builders (Single-Body & Bilayer, Periodic)
# ─────────────────────────────────────────────────────────────────────────────


def build_tet4_box_mesh(
    geometry_name: str,
    nx: int,
    ny: int,
    nz: int,
    size: tuple[float, float, float],
    origin: tuple[float, float, float] = (0.0, 0.0, 0.0),
    *,
    marker: int = 1,
    periodic_axes: tuple[bool, bool, bool] = (False, False, False),
) -> tuple[dict[str, Any], np.ndarray, list[list[int]]]:
    """Build a conforming positive-Jacobian 6-tet Kuhn Tet4 box mesh with face markers and optional periodic seams."""
    ox, oy, oz = origin
    lx, ly, lz = size
    px, py, pz = nx + 1, ny + 1, nz + 1
    nodes: list[list[float]] = []
    for iz in range(pz):
        z = oz + lz * iz / nz
        for iy in range(py):
            y = oy + ly * iy / ny
            for ix in range(px):
                x = ox + lx * ix / nx
                nodes.append([x, y, z])

    def nid(ix: int, iy: int, iz: int) -> int:
        return ix + px * (iy + py * iz)

    kuhn = (
        (0, 1, 3, 7),
        (0, 1, 7, 5),
        (0, 5, 7, 4),
        (0, 2, 7, 3),
        (0, 2, 6, 7),
        (0, 4, 7, 6),
    )
    lfaces = ((0, 1, 2), (0, 1, 3), (0, 2, 3), (1, 2, 3))
    tets: list[list[int]] = []
    owners: dict[tuple[int, int, int], list[tuple[list[int], int]]] = {}
    for iz in range(nz):
        for iy in range(ny):
            for ix in range(nx):
                v = [
                    nid(ix, iy, iz),
                    nid(ix + 1, iy, iz),
                    nid(ix, iy + 1, iz),
                    nid(ix + 1, iy + 1, iz),
                    nid(ix, iy, iz + 1),
                    nid(ix + 1, iy, iz + 1),
                    nid(ix, iy + 1, iz + 1),
                    nid(ix + 1, iy + 1, iz + 1),
                ]
                for i0, i1, i2, i3 in kuhn:
                    tet = [v[i0], v[i1], v[i2], v[i3]]
                    p0, p1, p2, p3 = (np.asarray(nodes[k], dtype=np.float64) for k in tet)
                    if float(np.linalg.det(np.column_stack((p1 - p0, p2 - p0, p3 - p0)))) < 0.0:
                        tet = [tet[0], tet[2], tet[1], tet[3]]
                    tets.append(tet)
                    for lf in lfaces:
                        tri = [tet[lf[0]], tet[lf[1]], tet[lf[2]]]
                        opp = [k for k in tet if k not in tri][0]
                        owners.setdefault(tuple(sorted(tri)), []).append((tri, opp))

    tol = 1.0e-12 * max(lx, ly, lz, 1.0e-9)
    btris: list[list[int]] = []
    bmarks: list[int] = []
    for _, lst in sorted(owners.items()):
        if len(lst) != 1:
            continue
        tri, opp = lst[0]
        p0, p1, p2, po = (np.asarray(nodes[k], dtype=np.float64) for k in (*tri, opp))
        if float(np.dot(np.cross(p1 - p0, p2 - p0), po - p0)) > 0.0:
            tri = [tri[0], tri[2], tri[1]]
        c = (p0 + p1 + p2) / 3.0
        if abs(c[0] - ox) <= tol:
            fm_id = 1
        elif abs(c[0] - (ox + lx)) <= tol:
            fm_id = 2
        elif abs(c[1] - oy) <= tol:
            fm_id = 3
        elif abs(c[1] - (oy + ly)) <= tol:
            fm_id = 4
        elif abs(c[2] - oz) <= tol:
            fm_id = 5
        elif abs(c[2] - (oz + lz)) <= tol:
            fm_id = 6
        else:
            fm_id = 7
        btris.append(tri)
        bmarks.append(fm_id)

    bdr_pairs: list[dict[str, Any]] = []
    node_pairs: list[dict[str, Any]] = []
    pair_tol = 1.0e-9 * min(lx / nx, ly / ny, lz / nz)
    if periodic_axes[0]:
        bdr_pairs.append(
            {
                "pair_id": "x_faces",
                "marker_a": 1,
                "marker_b": 2,
                "translation": [lx, 0.0, 0.0],
                "tolerance": pair_tol,
                "axis_hint": "x",
            }
        )
        for iz in range(pz):
            for iy in range(py):
                node_pairs.append({"pair_id": "x_faces", "node_a": nid(0, iy, iz), "node_b": nid(nx, iy, iz)})
    if periodic_axes[1]:
        bdr_pairs.append(
            {
                "pair_id": "y_faces",
                "marker_a": 3,
                "marker_b": 4,
                "translation": [0.0, ly, 0.0],
                "tolerance": pair_tol,
                "axis_hint": "y",
            }
        )
        for iz in range(pz):
            for ix in range(px):
                node_pairs.append({"pair_id": "y_faces", "node_a": nid(ix, 0, iz), "node_b": nid(ix, ny, iz)})
    if periodic_axes[2]:
        bdr_pairs.append(
            {
                "pair_id": "z_faces",
                "marker_a": 5,
                "marker_b": 6,
                "translation": [0.0, 0.0, lz],
                "tolerance": pair_tol,
                "axis_hint": "z",
            }
        )
        for iy in range(py):
            for ix in range(px):
                node_pairs.append({"pair_id": "z_faces", "node_a": nid(ix, iy, 0), "node_b": nid(ix, iy, nz)})

    mesh_obj: dict[str, Any] = {
        "mesh_name": f"{geometry_name}_tet4",
        "nodes": nodes,
        "cells": {
            "types": ["tet4"] * len(tets),
            "offsets": [4 * i for i in range(len(tets) + 1)],
            "nodes": [k for tet in tets for k in tet],
            "global_ordinals": list(range(len(tets))),
        },
        "element_markers": [marker] * len(tets),
        "facets": {
            "types": ["tri3"] * len(btris),
            "offsets": [3 * i for i in range(len(btris) + 1)],
            "nodes": [k for tri in btris for k in tri],
            "global_ordinals": list(range(len(btris))),
            "roles": ["exterior"] * len(btris),
        },
        "boundary_markers": bmarks,
    }
    if bdr_pairs:
        mesh_obj["periodic_boundary_pairs"] = bdr_pairs
        mesh_obj["periodic_node_pairs"] = node_pairs

    assets = {
        "fem_mesh_assets": [
            {
                "geometry_name": geometry_name,
                "mesh_name": f"{geometry_name}_tet4",
                "mesh": mesh_obj,
                "fe_order": 1,
                "hmax": max(lx / nx, ly / ny, lz / nz),
                "mesher": "synthetic_g12",
            }
        ],
        "fem_domain_mesh_asset": None,
        "fdm_grid_assets": [],
    }
    return assets, np.asarray(nodes, dtype=np.float64), tets


def build_bilayer_tet4_domain_mesh(
    *,
    bottom_geom_name: str,
    top_geom_name: str,
    nx: int,
    ny: int,
    nz_bottom: int,
    nz_top: int,
    dx: float,
    dy: float,
    dz: float,
    periodic_axes: tuple[bool, bool, bool] = (True, True, False),
    mesh_name: str = "g12_bilayer_tet4",
) -> tuple[dict[str, Any], np.ndarray, list[list[int]], list[int]]:
    """Build a conformal 6-tet Kuhn Tet4 bilayer domain mesh (bottom marker=1, top marker=2)."""
    nz_tot = nz_bottom + nz_top
    lx, ly, lz = nx * dx, ny * dy, nz_tot * dz
    px, py, pz = nx + 1, ny + 1, nz_tot + 1

    def nid(ix: int, iy: int, iz: int) -> int:
        return ix + px * (iy + py * iz)

    nodes: list[list[float]] = []
    for iz in range(pz):
        z = iz * dz
        for iy in range(py):
            y = iy * dy
            for ix in range(px):
                x = ix * dx
                nodes.append([x, y, z])

    kuhn = (
        (0, 1, 3, 7),
        (0, 1, 7, 5),
        (0, 5, 7, 4),
        (0, 2, 7, 3),
        (0, 2, 6, 7),
        (0, 4, 7, 6),
    )
    lfaces = ((0, 1, 2), (0, 1, 3), (0, 2, 3), (1, 2, 3))
    tets: list[list[int]] = []
    markers: list[int] = []
    face_map: dict[tuple[int, int, int], list[tuple[list[int], int, int]]] = {}
    for iz in range(nz_tot):
        mk = 1 if iz < nz_bottom else 2
        for iy in range(ny):
            for ix in range(nx):
                v = [
                    nid(ix, iy, iz),
                    nid(ix + 1, iy, iz),
                    nid(ix, iy + 1, iz),
                    nid(ix + 1, iy + 1, iz),
                    nid(ix, iy, iz + 1),
                    nid(ix + 1, iy, iz + 1),
                    nid(ix, iy + 1, iz + 1),
                    nid(ix + 1, iy + 1, iz + 1),
                ]
                for i0, i1, i2, i3 in kuhn:
                    tet = [v[i0], v[i1], v[i2], v[i3]]
                    p0, p1, p2, p3 = (np.asarray(nodes[k], dtype=np.float64) for k in tet)
                    if float(np.linalg.det(np.column_stack((p1 - p0, p2 - p0, p3 - p0)))) < 0.0:
                        tet = [tet[0], tet[2], tet[1], tet[3]]
                    tets.append(tet)
                    markers.append(mk)
                    for lf in lfaces:
                        tri = [tet[lf[0]], tet[lf[1]], tet[lf[2]]]
                        opp = [k for k in tet if k not in tri][0]
                        face_map.setdefault(tuple(sorted(tri)), []).append((tri, opp, mk))

    tol = 1.0e-12 * max(lx, ly, lz, 1.0e-9)
    ftypes: list[str] = []
    fnodes: list[int] = []
    froles: list[str] = []
    fmarkers: list[int] = []
    for _, owners in sorted(face_map.items()):
        if len(owners) == 1:
            tri, opp, _ = owners[0]
            p0, p1, p2, po = (np.asarray(nodes[k], dtype=np.float64) for k in (*tri, opp))
            if float(np.dot(np.cross(p1 - p0, p2 - p0), po - p0)) > 0.0:
                tri = [tri[0], tri[2], tri[1]]
            c = (p0 + p1 + p2) / 3.0
            if abs(c[0]) <= tol:
                bmk = 101
            elif abs(c[0] - lx) <= tol:
                bmk = 102
            elif abs(c[1]) <= tol:
                bmk = 103
            elif abs(c[1] - ly) <= tol:
                bmk = 104
            elif abs(c[2]) <= tol:
                bmk = 105
            elif abs(c[2] - lz) <= tol:
                bmk = 106
            else:
                bmk = 107
            ftypes.append("tri3")
            fnodes.extend(tri)
            froles.append("exterior")
            fmarkers.append(bmk)
        elif len(owners) == 2 and owners[0][2] != owners[1][2]:
            tri, _, mk0 = owners[0]
            mk1 = owners[1][2]
            ftypes.append("tri3")
            fnodes.extend(tri)
            froles.append("material_interface")
            fmarkers.append(max(mk0, mk1))

    bdr_pairs: list[dict[str, Any]] = []
    node_pairs: list[dict[str, Any]] = []
    pair_tol = 1.0e-9 * min(dx, dy, dz)
    if periodic_axes[0]:
        bdr_pairs.append(
            {
                "pair_id": "x_faces",
                "marker_a": 101,
                "marker_b": 102,
                "translation": [lx, 0.0, 0.0],
                "tolerance": pair_tol,
                "axis_hint": "x",
            }
        )
        for iz in range(pz):
            for iy in range(py):
                node_pairs.append({"pair_id": "x_faces", "node_a": nid(0, iy, iz), "node_b": nid(nx, iy, iz)})
    if periodic_axes[1]:
        bdr_pairs.append(
            {
                "pair_id": "y_faces",
                "marker_a": 103,
                "marker_b": 104,
                "translation": [0.0, ly, 0.0],
                "tolerance": pair_tol,
                "axis_hint": "y",
            }
        )
        for iz in range(pz):
            for ix in range(px):
                node_pairs.append({"pair_id": "y_faces", "node_a": nid(ix, 0, iz), "node_b": nid(ix, ny, iz)})

    mesh_obj: dict[str, Any] = {
        "mesh_name": mesh_name,
        "nodes": nodes,
        "cells": {
            "types": ["tet4"] * len(tets),
            "offsets": [4 * i for i in range(len(tets) + 1)],
            "nodes": [k for tet in tets for k in tet],
            "global_ordinals": list(range(len(tets))),
        },
        "element_markers": markers,
        "facets": {
            "types": ftypes,
            "offsets": [3 * i for i in range(len(ftypes) + 1)],
            "nodes": fnodes,
            "global_ordinals": list(range(len(ftypes))),
            "roles": froles,
        },
        "boundary_markers": fmarkers,
    }
    if bdr_pairs:
        mesh_obj["periodic_boundary_pairs"] = bdr_pairs
        mesh_obj["periodic_node_pairs"] = node_pairs

    assets = {
        "fem_mesh_assets": [],
        "fem_domain_mesh_asset": {
            "mesh_name": mesh_name,
            "mesh": mesh_obj,
            "fe_order": 1,
            "hmax": max(dx, dy, dz),
            "mesher": "synthetic_g12_bilayer",
            "region_markers": [
                {"geometry_name": bottom_geom_name, "marker": 1},
                {"geometry_name": top_geom_name, "marker": 2},
            ],
            "air_marker": None,
        },
        "fdm_grid_assets": [],
    }
    return assets, np.asarray(nodes, dtype=np.float64), tets, markers


# ─────────────────────────────────────────────────────────────────────────────
# Independent Exact Analytical & Stroh / Campbell-Jones 8x8 Oracles
# ─────────────────────────────────────────────────────────────────────────────


def piezo_1d_actuator_oracle(
    material: fm.PiezoelectricMaterial,
    *,
    voltage_v: float,
    thickness_m: float,
    area_m2: float,
) -> dict[str, float]:
    """Exact 1D parallel-plate piezoelectric actuator solution (z- clamped+grounded, z+ free+V_0)."""
    c33_e = float(material.elasticity.voigt_matrix_6x6()[2][2])
    e33 = float(material.e_voigt[2][2])
    eps33_s = float(material.epsilon_s[2][2])
    vol = area_m2 * thickness_m

    e_z = -voltage_v / thickness_m
    d33_eff = e33 / c33_e
    eps_33 = d33_eff * e_z
    u_z_top = eps_33 * thickness_m
    d_3 = (eps33_s + (e33 * e33) / c33_e) * e_z
    e_el = 0.5 * c33_e * (eps_33**2) * vol
    e_elec = 0.5 * eps33_s * (e_z**2) * vol
    h_piezo = e_el - e33 * e_z * eps_33 * vol - e_elec  # == -(e_el + e_elec)
    return {
        "C33_E_Pa": c33_e,
        "e33_C_m2": e33,
        "eps33_S_F_m": eps33_s,
        "d33_eff_m_V": d33_eff,
        "E_z_V_m": e_z,
        "eps_33": eps_33,
        "u_z_top_m": u_z_top,
        "D_3_C_m2": d_3,
        "E_el_J": e_el,
        "E_elec_J": e_elec,
        "H_piezo_J": h_piezo,
    }


def piezo_1d_open_circuit_sensor_oracle(
    material: fm.PiezoelectricMaterial,
    *,
    axial_stress_pa: float,
    thickness_m: float,
    area_m2: float,
) -> dict[str, float]:
    """Exact 1D open-circuit piezoelectric sensor solution (z- clamped+grounded, z+ traction sigma_0 & D_3=0)."""
    c33_e = float(material.elasticity.voigt_matrix_6x6()[2][2])
    e33 = float(material.e_voigt[2][2])
    eps33_s = float(material.epsilon_s[2][2])
    vol = area_m2 * thickness_m

    c33_d = c33_e + (e33 * e33) / eps33_s
    kt_sq = (e33 * e33) / (c33_d * eps33_s)
    eps_33 = axial_stress_pa / c33_d
    u_z_top = eps_33 * thickness_m
    e_z = -(e33 / eps33_s) * eps_33
    v_oc = -e_z * thickness_m  # == +(e33 / eps33_S) * eps_33 * L
    e_el = 0.5 * c33_e * (eps_33**2) * vol
    e_elec = 0.5 * eps33_s * (e_z**2) * vol
    h_piezo = 0.5 * c33_d * (eps_33**2) * vol  # == e_el + e_elec
    return {
        "C33_E_Pa": c33_e,
        "C33_D_Pa": c33_d,
        "k_t_squared": kt_sq,
        "eps_33": eps_33,
        "u_z_top_m": u_z_top,
        "E_z_V_m": e_z,
        "V_oc_V": v_oc,
        "D_3_C_m2": 0.0,
        "E_el_J": e_el,
        "E_elec_J": e_elec,
        "H_piezo_J": h_piezo,
    }


def piezo_1d_floating_electrode_oracle(
    material: fm.PiezoelectricMaterial,
    *,
    total_charge_c: float,
    thickness_m: float,
    area_m2: float,
) -> dict[str, float]:
    """Exact 1D clamped floating-electrode solution (z- clamped+grounded, z+ clamped + floating charge Q_0)."""
    e33 = float(material.e_voigt[2][2])
    eps33_s = float(material.epsilon_s[2][2])
    capacitance_f = eps33_s * area_m2 / thickness_m
    v_elec = total_charge_c / capacitance_f  # == Q_0 * L / (eps33_S * A)
    e_z = -v_elec / thickness_m
    d_3 = -total_charge_c / area_m2
    t_3_blocking = -e33 * e_z
    e_elec = 0.5 * (total_charge_c**2) / capacitance_f
    h_piezo = -e_elec
    return {
        "eps33_S_F_m": eps33_s,
        "capacitance_F": capacitance_f,
        "V_elec_V": v_elec,
        "E_z_V_m": e_z,
        "D_3_C_m2": d_3,
        "T_3_blocking_Pa": t_3_blocking,
        "E_elec_J": e_elec,
        "H_piezo_J": h_piezo,
    }


def lab_piezo_tensors(
    material: fm.PiezoelectricMaterial,
    *,
    propagation_angle_deg: float = 0.0,
    include_piezo: bool = True,
) -> tuple[np.ndarray, np.ndarray, np.ndarray, float]:
    """Return lab-frame `(c4[3,3,3,3], e3[3,3,3], eps_s[3,3], rho)` rotated so propagation is along +x, normal +z."""
    c_cryst = np.asarray(material.elasticity.voigt_matrix_6x6(), dtype=np.float64)
    rot_obj = material.crystal_axes
    if rot_obj is not None:
        r_lab = np.asarray(rot_obj.matrix, dtype=np.float64)
    else:
        r_lab = np.eye(3, dtype=np.float64)

    if abs(propagation_angle_deg) > 0.0:
        psi = math.radians(propagation_angle_deg)
        c_p, s_p = math.cos(psi), math.sin(psi)
        # Rotate lab frame by -psi around z so propagation direction (cos psi, sin psi, 0) maps to +x
        r_z = np.array([[c_p, s_p, 0.0], [-s_p, c_p, 0.0], [0.0, 0.0, 1.0]], dtype=np.float64)
        r_tot = r_z @ r_lab
    else:
        r_tot = r_lab

    m_sig = np.asarray(_stress_bond_matrix(r_tot.tolist()), dtype=np.float64)
    c_lab = m_sig @ c_cryst @ m_sig.T
    rot_tot_obj = fm.CrystalOrientation.from_matrix(tuple(tuple(float(v) for v in row) for row in r_tot))
    e_lab_t, eps_lab_t = material.piezoelectricity.rotated_tensors(rot_tot_obj)
    e_lab = np.asarray(e_lab_t, dtype=np.float64) if include_piezo else np.zeros((3, 6), dtype=np.float64)
    eps_lab = np.asarray(eps_lab_t, dtype=np.float64)

    c4 = np.zeros((3, 3, 3, 3), dtype=np.float64)
    e3 = np.zeros((3, 3, 3), dtype=np.float64)
    for i in range(3):
        for j in range(3):
            vij = _VOIGT_MAP[(i, j)]
            for k in range(3):
                e3[k, i, j] = e_lab[k, vij]
                for l in range(3):
                    c4[i, j, k, l] = c_lab[vij, _VOIGT_MAP[(k, l)]]
    return c4, e3, eps_lab, float(material.rho)


def stiffened_christoffel_velocities(
    c4: np.ndarray,
    e3: np.ndarray,
    eps_lab: np.ndarray,
    rho: float,
    n_hat: tuple[float, float, float] = (1.0, 0.0, 0.0),
) -> tuple[float, float, float]:
    """Compute exact sorted piezoelectrically stiffened bulk phase velocities along unit direction `n_hat`."""
    n = np.asarray(n_hat, dtype=np.float64)
    n = n / np.linalg.norm(n)
    gamma_e = np.einsum("ijkl,j,l->ik", c4, n, n)
    gamma_vec = np.einsum("kij,k,j->i", e3, n, n)
    eps_nn = float(n @ eps_lab @ n)
    gamma_stiff = gamma_e + np.outer(gamma_vec, gamma_vec) / eps_nn
    gamma_stiff = 0.5 * (gamma_stiff + gamma_stiff.T)
    eigs = np.sort(np.linalg.eigvalsh(gamma_stiff))
    return (
        math.sqrt(max(float(eigs[0]), 0.0) / rho),
        math.sqrt(max(float(eigs[1]), 0.0) / rho),
        math.sqrt(max(float(eigs[2]), 0.0) / rho),
    )


def _build_stroh_8x8_blocks(
    c4: np.ndarray,
    e3: np.ndarray,
    eps_lab: np.ndarray,
) -> tuple[np.ndarray, np.ndarray, np.ndarray, np.ndarray, float, float]:
    """Assemble congruently-scaled 4x4 Stroh matrices `(Q0, R, T, Tinv, c_ref, alpha)` for O(1) conditioning."""
    c_ref = float(np.max(np.abs(c4)))
    eps_ref = float(np.max(np.abs(eps_lab)))
    alpha = math.sqrt(c_ref / eps_ref)

    t_mat = np.zeros((4, 4), dtype=np.float64)
    r_mat = np.zeros((4, 4), dtype=np.float64)
    q0_mat = np.zeros((4, 4), dtype=np.float64)

    t_mat[:3, :3] = c4[:, 2, :, 2]
    t_mat[:3, 3] = e3[2, :, 2] * alpha
    t_mat[3, :3] = e3[2, :, 2] * alpha
    t_mat[3, 3] = -eps_lab[2, 2] * (alpha * alpha)

    r_mat[:3, :3] = c4[:, 0, :, 2]
    r_mat[:3, 3] = e3[2, :, 0] * alpha
    r_mat[3, :3] = e3[0, :, 2] * alpha
    r_mat[3, 3] = -eps_lab[0, 2] * (alpha * alpha)

    q0_mat[:3, :3] = c4[:, 0, :, 0]
    q0_mat[:3, 3] = e3[0, :, 0] * alpha
    q0_mat[3, :3] = e3[0, :, 0] * alpha
    q0_mat[3, 3] = -eps_lab[0, 0] * (alpha * alpha)

    t_mat /= c_ref
    r_mat /= c_ref
    q0_mat /= c_ref
    t_inv = np.linalg.inv(t_mat)
    return q0_mat, r_mat, t_mat, t_inv, c_ref, alpha


def _stroh_decaying_modes(
    v: float,
    q0_mat: np.ndarray,
    r_mat: np.ndarray,
    t_inv: np.ndarray,
    rho: float,
    c_ref: float,
    imag_tol: float = 1.0e-8,
) -> tuple[np.ndarray, np.ndarray, np.ndarray] | None:
    """Solve 8x8 Stroh eigenproblem at speed `v` and return the 4 substrate-decaying modes (Im(p) < 0)."""
    q_mat = q0_mat.copy()
    q_mat[:3, :3] -= (rho * v * v / c_ref) * np.eye(3)
    n8 = np.zeros((8, 8), dtype=np.complex128)
    n8[:4, :4] = -t_inv @ r_mat.T
    n8[:4, 4:] = t_inv
    n8[4:, :4] = r_mat @ t_inv @ r_mat.T - q_mat
    n8[4:, 4:] = -r_mat @ t_inv
    evals, evecs = np.linalg.eig(n8)
    idx = [m for m in range(8) if evals[m].imag < -imag_tol]
    if len(idx) != 4:
        return None
    idx.sort(key=lambda m: abs(evals[m].imag))
    p_dec = evals[idx]
    u_dec = np.zeros((4, 4), dtype=np.complex128)
    l_dec = np.zeros((4, 4), dtype=np.complex128)
    for col, m in enumerate(idx):
        vec = evecs[:, m]
        nrm = float(np.linalg.norm(vec))
        u_dec[:, col] = vec[:4] / nrm
        l_dec[:, col] = vec[4:] / nrm
    return p_dec, u_dec, l_dec


def stroh_effective_permittivity(
    material_or_name: fm.PiezoelectricMaterial | str,
    v_m_s: float,
    *,
    propagation_angle_deg: float = 0.0,
) -> float | None:
    """Evaluate Ingebrigtsen effective surface permittivity eps_eff(v) = D_z(0^-) / (k * phi_e(0)) [F/m].

    Vanishes at `v_open_dn0`, equals `+epsilon_0` at `v_open_vac`, and diverges (pole) at `v_short`.
    """
    mat = fm.PiezoelectricMaterial.preset(material_or_name) if isinstance(material_or_name, str) else material_or_name
    c4, e3, eps_lab, rho = lab_piezo_tensors(mat, propagation_angle_deg=propagation_angle_deg, include_piezo=True)
    q0_mat, r_mat, _, t_inv, c_ref, alpha = _build_stroh_8x8_blocks(c4, e3, eps_lab)
    modes = _stroh_decaying_modes(v_m_s, q0_mat, r_mat, t_inv, rho, c_ref)
    if modes is None:
        return None
    _, u_dec, l_dec = modes
    # Find the 1D nullspace of traction-free mechanical rows L[:3, :] c = 0
    _, _, vh = np.linalg.svd(l_dec[:3, :])
    c_null = vh[-1, :].conj()
    phi_s = complex(u_dec[3, :] @ c_null)
    l3_s = complex(l_dec[3, :] @ c_null)
    if abs(phi_s) < 1.0e-30:
        return math.inf
    # Convert scaled L_3s / U_3s back to SI: D_z / (k * phi) = i * (c_ref / alpha^2) * (L_3s / U_3s)
    val = 1j * (c_ref / (alpha * alpha)) * (l3_s / phi_s)
    return float(val.real)


@dataclass(frozen=True)
class StrohSawResult:
    """Exact Stroh / Campbell-Jones 8x8 piezoelectric SAW oracle result."""

    material_name: str
    propagation_angle_deg: float
    v_short_m_s: float
    v_open_vac_m_s: float
    v_open_dn0_m_s: float
    v_elastic_uncoupled_m_s: float
    v_limiting_m_s: float
    k2_vac: float
    k2_dn0: float
    k2_vac_percent: float
    k2_dn0_percent: float
    det_short: float
    det_open_vac: float
    det_open_dn0: float
    decay_imag_short: tuple[float, float, float, float]
    decay_imag_open_vac: tuple[float, float, float, float]
    surface_displacement_short: tuple[float, float, float]

    def to_dict(self) -> dict[str, Any]:
        d = asdict(self)
        d["decay_imag_short"] = list(self.decay_imag_short)
        d["decay_imag_open_vac"] = list(self.decay_imag_open_vac)
        d["surface_displacement_short"] = list(self.surface_displacement_short)
        return d


def solve_stroh_saw(
    material_or_name: fm.PiezoelectricMaterial | str,
    *,
    propagation_angle_deg: float = 0.0,
    include_piezo: bool = True,
) -> StrohSawResult:
    """Exact pure-Python/NumPy Stroh / Campbell-Jones 8x8 state-space SAW velocity & K^2 root-finder."""
    mat = fm.PiezoelectricMaterial.preset(material_or_name) if isinstance(material_or_name, str) else material_or_name
    c4, e3, eps_lab, rho = lab_piezo_tensors(
        mat, propagation_angle_deg=propagation_angle_deg, include_piezo=include_piezo
    )
    q0_mat, r_mat, _, t_inv, c_ref, alpha = _build_stroh_8x8_blocks(c4, e3, eps_lab)
    eps0_scaled = EPSILON_0_F_PER_M * (alpha * alpha) / c_ref

    # Bracket limiting transonic velocity v_lim cleanly using stiffened bulk wave speeds along +x
    v_bulk_slow, _, _ = stiffened_christoffel_velocities(c4, e3, eps_lab, rho, (1.0, 0.0, 0.0))
    v_lo_scan = 0.35 * v_bulk_slow
    v_hi_scan = 1.02 * v_bulk_slow
    scan_vs = np.linspace(v_lo_scan, v_hi_scan, 120)
    last_subsonic = v_lo_scan
    first_transonic = v_hi_scan
    for vv in scan_vs:
        if _stroh_decaying_modes(float(vv), q0_mat, r_mat, t_inv, rho, c_ref, imag_tol=1.0e-7) is not None:
            last_subsonic = float(vv)
        else:
            first_transonic = float(vv)
            break
    # Bisect exact limiting velocity v_lim
    lo_lim, hi_lim = last_subsonic, first_transonic
    for _ in range(48):
        mid = 0.5 * (lo_lim + hi_lim)
        if _stroh_decaying_modes(mid, q0_mat, r_mat, t_inv, rho, c_ref, imag_tol=1.0e-7) is not None:
            lo_lim = mid
        else:
            hi_lim = mid
    v_lim = lo_lim

    def _bc_metric_from_modes(u_dec: np.ndarray, l_dec: np.ndarray, bc_kind: str) -> float:
        if bc_kind == "short":
            b_mat = np.vstack([l_dec[:3, :], u_dec[3:4, :]])
        elif bc_kind == "open_vac":
            b_mat = np.vstack([l_dec[:3, :], l_dec[3:4, :] + 1j * eps0_scaled * u_dec[3:4, :]])
        elif bc_kind == "open_dn0":
            b_mat = l_dec
        else:
            raise ValueError(f"Unknown bc_kind {bc_kind!r}")
        col_norms = np.maximum(np.linalg.norm(b_mat, axis=0, keepdims=True), 1.0e-30)
        return float(abs(np.linalg.det(b_mat / col_norms)))

    def _bc_metric(v: float, bc_kind: str) -> float | None:
        modes = _stroh_decaying_modes(v, q0_mat, r_mat, t_inv, rho, c_ref, imag_tol=1.0e-9)
        if modes is None:
            return None
        return _bc_metric_from_modes(modes[1], modes[2], bc_kind)

    # Single coarse scan shared across all 3 electrical BCs -> 6x faster with identical global bracket
    grid = np.linspace(0.55 * v_lim, v_lim - 1.0e-2, 320)
    scan_vs_valid: list[float] = []
    scan_dets: dict[str, list[float]] = {"short": [], "open_vac": [], "open_dn0": []}
    for vv in grid:
        modes = _stroh_decaying_modes(float(vv), q0_mat, r_mat, t_inv, rho, c_ref, imag_tol=1.0e-9)
        if modes is not None:
            scan_vs_valid.append(float(vv))
            for bk in ("short", "open_vac", "open_dn0"):
                scan_dets[bk].append(_bc_metric_from_modes(modes[1], modes[2], bk))
    if not scan_vs_valid:
        raise RuntimeError(f"No subsonic Stroh modes found for {mat.name}")

    def _find_root(bc_kind: str) -> tuple[float, float]:
        dlist = scan_dets[bc_kind]
        best_idx = min(range(len(dlist)), key=lambda i: dlist[i])
        lo = scan_vs_valid[max(0, best_idx - 2)]
        hi = scan_vs_valid[min(len(scan_vs_valid) - 1, best_idx + 2)]
        # Golden-section refinement to FP64 machine precision (~1e-13 m/s)
        phi_g = 0.5 * (1.0 + math.sqrt(5.0))
        for _ in range(95):
            c1 = hi - (hi - lo) / phi_g
            c2 = lo + (hi - lo) / phi_g
            d1 = _bc_metric(c1, bc_kind)
            d2 = _bc_metric(c2, bc_kind)
            if d1 is not None and (d2 is None or d1 < d2):
                hi = c2
            else:
                lo = c1
        v_opt = 0.5 * (lo + hi)
        d_opt = _bc_metric(v_opt, bc_kind)
        if d_opt is None:
            raise RuntimeError(f"Stroh root refinement failed for {mat.name} ({bc_kind})")
        return v_opt, d_opt

    v_short, det_short = _find_root("short")
    v_open_vac, det_open_vac = _find_root("open_vac")
    v_open_dn0, det_open_dn0 = _find_root("open_dn0")

    # Compute uncoupled (e_ijk = 0) Rayleigh velocity if piezoelectricity is active
    if include_piezo:
        unc = solve_stroh_saw(mat, propagation_angle_deg=propagation_angle_deg, include_piezo=False)
        v_elastic = unc.v_short_m_s
    else:
        v_elastic = v_short

    # Extract decay constants and surface displacement polarization at v_short & v_open_vac
    m_sh = _stroh_decaying_modes(v_short, q0_mat, r_mat, t_inv, rho, c_ref)
    m_ov = _stroh_decaying_modes(v_open_vac, q0_mat, r_mat, t_inv, rho, c_ref)
    assert m_sh is not None and m_ov is not None
    p_sh, u_sh, l_sh = m_sh
    p_ov, _, _ = m_ov
    b_sh = np.vstack([l_sh[:3, :], u_sh[3:4, :]])
    _, _, vh_sh = np.linalg.svd(b_sh)
    u_surf = u_sh[:3, :] @ vh_sh[-1, :].conj()
    u_surf_norm = float(np.linalg.norm(u_surf))
    u_pol = tuple(float(abs(u_surf[i]) / max(u_surf_norm, 1.0e-30)) for i in range(3))

    k2_vac = 2.0 * (v_open_vac - v_short) / v_open_vac
    k2_dn0 = 2.0 * (v_open_dn0 - v_short) / v_open_dn0
    return StrohSawResult(
        material_name=mat.name,
        propagation_angle_deg=float(propagation_angle_deg),
        v_short_m_s=v_short,
        v_open_vac_m_s=v_open_vac,
        v_open_dn0_m_s=v_open_dn0,
        v_elastic_uncoupled_m_s=v_elastic,
        v_limiting_m_s=v_lim,
        k2_vac=k2_vac,
        k2_dn0=k2_dn0,
        k2_vac_percent=100.0 * k2_vac,
        k2_dn0_percent=100.0 * k2_dn0,
        det_short=det_short,
        det_open_vac=det_open_vac,
        det_open_dn0=det_open_dn0,
        decay_imag_short=tuple(float(abs(p.imag)) for p in p_sh),  # type: ignore[arg-type]
        decay_imag_open_vac=tuple(float(abs(p.imag)) for p in p_ov),  # type: ignore[arg-type]
        surface_displacement_short=u_pol,  # type: ignore[arg-type]
    )


def solve_all_preset_saw_oracles() -> dict[str, StrohSawResult]:
    """Compute exact Stroh / Campbell-Jones 8x8 SAW oracles for all 5 verified SI presets."""
    out = {name: solve_stroh_saw(name) for name in G12_PRESET_ORDER}
    # Assert strict physical ordering and K^2 monotonicity across the 5 presets
    for name, res in out.items():
        assert res.det_short < 1.0e-12, f"{name} det_short={res.det_short:.3e}"
        assert res.det_open_vac < 1.0e-12, f"{name} det_open_vac={res.det_open_vac:.3e}"
        assert res.det_open_dn0 < 1.0e-12, f"{name} det_open_dn0={res.det_open_dn0:.3e}"
        assert (
            res.v_elastic_uncoupled_m_s
            <= res.v_short_m_s
            < res.v_open_vac_m_s
            < res.v_open_dn0_m_s
            < res.v_limiting_m_s
        ), f"Velocity ordering violated for {name}: {res}"
    k2_vacs = [out[n].k2_vac for n in G12_PRESET_ORDER]
    k2_dn0s = [out[n].k2_dn0 for n in G12_PRESET_ORDER]
    assert all(k2_vacs[i] < k2_vacs[i + 1] for i in range(len(k2_vacs) - 1)), (
        f"Expected strictly monotonic K^2_vac across {G12_PRESET_ORDER}, got {k2_vacs}"
    )
    assert all(k2_dn0s[i] < k2_dn0s[i + 1] for i in range(len(k2_dn0s) - 1)), (
        f"Expected strictly monotonic K^2_dn0 across {G12_PRESET_ORDER}, got {k2_dn0s}"
    )
    return out


def kittel_exchange_frequency_hz(
    h0_a_m: float,
    k_rad_m: float,
    *,
    ms_a_m: float = NI_MS,
    aex_j_m: float = NI_AEX,
    gamma0: float = GAMMA0,
    include_demag: bool = False,
) -> float:
    """Exact Kittel + exchange spin-wave frequency f_mag(H_0, k) [Hz]."""
    h_ex = (2.0 * aex_j_m / (MU0 * ms_a_m)) * (k_rad_m**2)
    h_eff = h0_a_m + h_ex
    if include_demag:
        omega = gamma0 * math.sqrt(max(h_eff * (h_eff + ms_a_m), 0.0))
    else:
        omega = gamma0 * h_eff
    return omega / (2.0 * math.pi)


def solve_ni_yz_linbo3_saw_fmr_oracle(
    *,
    lam_m: float = 400.0e-9,
    h_sub_m: float = 800.0e-9,
    t_ni_m: float = 40.0e-9,
    dz_m: float = 20.0e-9,
    phi_deg: float = 45.0,
    interface_bc: str = "open",
) -> dict[str, float]:
    """Independent 1D P1 Bloch oracle for coupled Ni / YZ-LiNbO3 SAW dispersion & magnon-polaron anticrossing gap."""
    mat_ln = fm.PiezoelectricMaterial.yz_linbo3()
    c4_ln, e3_ln, eps_ln, rho_ln = lab_piezo_tensors(mat_ln)
    el_ni = fm.Elasticity.isotropic(rho=NI_RHO, E=NI_E_PA, nu=NI_NU)
    c_ni_voigt = np.asarray(el_ni.voigt_matrix_6x6(), dtype=np.float64)
    c4_ni = np.zeros((3, 3, 3, 3), dtype=np.float64)
    for i in range(3):
        for j in range(3):
            for k in range(3):
                for l in range(3):
                    c4_ni[i, j, k, l] = c_ni_voigt[_VOIGT_MAP[(i, j)], _VOIGT_MAP[(k, l)]]

    k_saw = 2.0 * math.pi / lam_m
    nz_ln = int(round(h_sub_m / dz_m))
    nz_ni = int(round(t_ni_m / dz_m))
    nz = nz_ln + nz_ni
    n_nodes = nz + 1
    k_uu = np.zeros((3 * n_nodes, 3 * n_nodes), dtype=np.complex128)
    k_up = np.zeros((3 * n_nodes, nz_ln + 1), dtype=np.complex128)
    k_pp = np.zeros((nz_ln + 1, nz_ln + 1), dtype=np.complex128)
    m_uu = np.zeros((3 * n_nodes, 3 * n_nodes), dtype=np.complex128)

    gp = (0.5 * (1.0 - 1.0 / math.sqrt(3.0)), 0.5 * (1.0 + 1.0 / math.sqrt(3.0)))
    gw = (0.5 * dz_m, 0.5 * dz_m)
    for e in range(nz):
        is_ln = e < nz_ln
        rho = rho_ln if is_ln else NI_RHO
        c4 = c4_ln if is_ln else c4_ni
        n0, n1 = e, e + 1
        for xi, w in zip(gp, gw):
            nv = (1.0 - xi, xi)
            dnv = (-1.0 / dz_m, 1.0 / dz_m)
            for a, na in enumerate((n0, n1)):
                for b, nb in enumerate((n0, n1)):
                    for i in range(3):
                        m_uu[3 * na + i, 3 * nb + i] += w * rho * nv[a] * nv[b]
                    ga = (-1j * k_saw * nv[a], 0.0, dnv[a])
                    gb = (+1j * k_saw * nv[b], 0.0, dnv[b])
                    for i in range(3):
                        for kk in range(3):
                            s_uu = 0.0j
                            for j in (0, 2):
                                for l in (0, 2):
                                    s_uu += ga[j] * c4[i, j, kk, l] * gb[l]
                            k_uu[3 * na + i, 3 * nb + kk] += w * s_uu
                    if is_ln:
                        for i in range(3):
                            s_up = 0.0j
                            for j in (0, 2):
                                for l in (0, 2):
                                    s_up += ga[j] * e3_ln[l, i, j] * gb[l]
                            k_up[3 * na + i, nb] += w * s_up
                        s_pp = 0.0j
                        for j in (0, 2):
                            for l in (0, 2):
                                s_pp += ga[j] * eps_ln[j, l] * gb[l]
                        k_pp[na, nb] += w * s_pp

    free_u = list(range(3, 3 * n_nodes))
    free_p = list(range(1, nz_ln if interface_bc == "grounded" else nz_ln + 1))
    k_eff = k_uu[np.ix_(free_u, free_u)] + k_up[np.ix_(free_u, free_p)] @ np.linalg.solve(
        k_pp[np.ix_(free_p, free_p)], k_up[np.ix_(free_u, free_p)].conj().T
    )
    k_eff = 0.5 * (k_eff + k_eff.conj().T)
    m_f = 0.5 * (m_uu[np.ix_(free_u, free_u)] + m_uu[np.ix_(free_u, free_u)].conj().T)
    chol = np.linalg.cholesky(m_f)
    chol_inv = np.linalg.inv(chol)
    evals, evecs = np.linalg.eigh(chol_inv @ k_eff @ chol_inv.conj().T)

    # Identify lowest sagittal Rayleigh SAW mode
    u_full = np.zeros(3 * n_nodes, dtype=np.complex128)
    omega_saw = 0.0
    for mi in range(min(4, len(evals))):
        u_try = np.zeros(3 * n_nodes, dtype=np.complex128)
        u_try[free_u] = chol_inv.conj().T @ evecs[:, mi]
        u3 = u_try.reshape(n_nodes, 3)
        e_sag = float(np.sum(np.abs(u3[:, 0]) ** 2 + np.abs(u3[:, 2]) ** 2))
        e_sh = float(np.sum(np.abs(u3[:, 1]) ** 2))
        if e_sag >= e_sh:
            u_full = u_try
            omega_saw = math.sqrt(max(float(evals[mi].real), 0.0))
            break

    f_saw = omega_saw / (2.0 * math.pi)
    v_saw = omega_saw / k_saw
    phi = math.radians(phi_deg)
    t_ni_actual = nz_ni * dz_m
    int_h2 = 0.0j
    int_hz = 0.0j
    for e in range(nz_ln, nz):
        n0, n1 = e, e + 1
        ux0, uz0 = u_full[3 * n0 + 0], u_full[3 * n0 + 2]
        ux1, uz1 = u_full[3 * n1 + 0], u_full[3 * n1 + 2]
        eps_xx = 1j * k_saw * 0.5 * (ux0 + ux1)
        eps_xz = 0.5 * (1j * k_saw * 0.5 * (uz0 + uz1) + (ux1 - ux0) / dz_m)
        int_h2 += dz_m * (NI_B1 * math.sin(2.0 * phi) * eps_xx)
        int_hz += dz_m * (-2.0 * NI_B2 * math.cos(phi) * eps_xz)
    pref = math.sqrt(GAMMA0 / (4.0 * omega_saw * MU0 * NI_MS * t_ni_actual))
    g_plus = pref * abs(int_h2 + 1j * int_hz)
    g_minus = pref * abs(int_h2 - 1j * int_hz)
    h_ex = (2.0 * NI_AEX / (MU0 * NI_MS)) * (k_saw**2)
    h0_star = omega_saw / GAMMA0 - h_ex
    return {
        "k_saw_rad_m": k_saw,
        "v_saw_m_s": v_saw,
        "f_saw_hz": f_saw,
        "h0_crossing_a_m": h0_star,
        "gap_plus_k_mhz": (2.0 * g_plus) / (2.0 * math.pi * 1.0e6),
        "gap_minus_k_mhz": (2.0 * g_minus) / (2.0 * math.pi * 1.0e6),
    }


def _hann_burst_envelope(t_burst_s: float, t_end_s: float, n_burst_pts: int = 81) -> PiecewiseLinearEnvelope:
    """C^1-smooth Hann voltage burst over [0, t_burst_s], identically 0.0 during free ring-down (t > t_burst_s)."""
    pts: list[TimeEnvelopePoint] = []
    for i in range(n_burst_pts):
        t = t_burst_s * i / (n_burst_pts - 1)
        val = 0.5 * (1.0 - math.cos(2.0 * math.pi * t / t_burst_s))
        if i == 0 or i == n_burst_pts - 1:
            val = 0.0
        pts.append(TimeEnvelopePoint(float(t), float(val)))
    if t_end_s > t_burst_s:
        pts.append(TimeEnvelopePoint(float(t_end_s), 0.0))
    return PiecewiseLinearEnvelope(points=tuple(pts))


# ─────────────────────────────────────────────────────────────────────────────
# ProblemIR Builders (Cleanly Testable on Host Without `fullmag-bin`)
# ─────────────────────────────────────────────────────────────────────────────


def build_g12_1_plate_ir(
    *,
    preset_name: str,
    mode: str,  # "actuator" | "open_circuit_sensor" | "floating_electrode"
    engine: str,
    device: str,
    voltage_v: float = 5.0,
    axial_stress_pa: float = 1.0e8,
    total_charge_c: float = 1.0e-16,
    lx: float = 40.0e-9,
    ly: float = 40.0e-9,
    lz: float = 80.0e-9,
) -> tuple[dict[str, Any], np.ndarray | None, tuple[int, int, int]]:
    """Construct ProblemIR for G12.1 1D parallel-plate piezoelectric tests on `AlN` or `ZnO`."""
    mat = fm.PiezoelectricMaterial.preset(preset_name)
    dims = (2, 2, 8) if engine == "fdm" else (1, 1, 4)
    nx, ny, nz = dims
    dx, dy, dz = lx / nx, ly / ny, lz / nz

    fm.reset()
    tag = f"g12_1_{preset_name.lower()}_{mode}_{engine}_{device}"
    s = fm.study(tag)
    s.engine(engine)
    s.device(device, precision="double")
    s.mode("strict")
    if engine == "fdm":
        s.cell(dx, dy, dz)
        s.pbc(x=True, y=True, z=False)
    else:
        s.objects.mesh.defaults(hmax=max(dx, dy, dz), order=1)

    plate = s.solid(
        fm.Box(lx, ly, lz).translate((0.5 * lx, 0.5 * ly, 0.5 * lz)),
        name="piezo_plate",
        object_id="piezo-plate-id",
    )
    plate.material = mat
    plate.mechanical_bc.clamped(faces=("z-",))
    if engine == "fem":
        plate.mechanical_bc.roller_symmetry(faces=("x-", "x+", "y-", "y+"))
        plate.electric_bc.open_circuit(faces=("x-", "x+", "y-", "y+"))
    plate.electric_bc.grounded(faces=("z-",))

    if mode == "actuator":
        plate.mechanical_bc.traction_free(faces=("z+",))
        plate.electric_bc.dirichlet(faces=("z+",), voltage_v=voltage_v)
    elif mode == "open_circuit_sensor":
        plate.mechanical_bc.prescribed_traction(faces=("z+",), t=(0.0, 0.0, axial_stress_pa))
        plate.electric_bc.open_circuit(faces=("z+",))
    elif mode == "floating_electrode":
        plate.mechanical_bc.clamped(faces=("z+",))
        plate.electric_bc.floating_electrode(
            "z+",
            electrode_id="top_float",
            total_charge_c=total_charge_c,
        )
    else:
        raise ValueError(f"Unsupported G12.1 mode {mode!r}")

    s.stages.add_relax(mechanics="quasistatic", mechanical_solver="direct", elastic_rtol=1.0e-12)
    ir = s.to_ir(stage_index=0, include_geometry_assets=False)
    nodes_arr = None
    if engine == "fem":
        geom_name = ir["geometry"]["entries"][0]["name"]
        assets, nodes_arr, _ = build_tet4_box_mesh(
            geom_name, nx, ny, nz, (lx, ly, lz), (0.0, 0.0, 0.0), periodic_axes=(False, False, False)
        )
        ir["geometry_assets"] = assets

    ir = _attach_zarr_stage_autosave(
        ir,
        stage_id=tag,
        fields=("u", "eps", "sigma", "phi_e", "e_field", "d_field"),
        scalars=("E_el", "E_elec", "H_piezo", "gauss_residual_norm"),
        every_s=1.0e-12,
    )
    return ir, nodes_arr, dims


def build_g12_2_saw_eigen_ir(
    *,
    preset_name: str,
    top_electric_bc: str,  # "grounded" | "open_circuit"
    engine: str,
    device: str,
    h_sub_m: float = 1.8e-6,
    k_saw_rad_m: float = 1.0e7,
) -> tuple[dict[str, Any], float]:
    """Construct ProblemIR for G12.2 piezoelectric SAW Eigenmodes (1D Floquet FDM / periodic Tet4 FEM)."""
    mat = fm.PiezoelectricMaterial.preset(preset_name)
    nz = 96 if engine == "fdm" else 64
    dz = h_sub_m / nz
    lx, ly = 20.0e-9, 20.0e-9
    slug = preset_name.lower().replace("-", "_")

    fm.reset()
    tag = f"g12_2_saw_{slug}_{top_electric_bc}_{engine}_{device}"
    s = fm.study(tag)
    s.engine(engine)
    s.device(device, precision="double")
    s.mode("strict")
    if engine == "fdm":
        s.cell(10.0e-9, 10.0e-9, dz)
        s.pbc(x=True, y=True, z=False)
    else:
        s.objects.mesh.defaults(hmax=max(lx, dz), order=1)
        s.pbc(x=1, y=1, z=0)

    sub = s.solid(
        fm.Box(lx, ly, h_sub_m).translate((0.5 * lx, 0.5 * ly, 0.5 * h_sub_m)),
        name=f"{slug}_halfspace",
        object_id=f"{slug}-saw-id",
    )
    sub.material = mat
    sub.mechanical_bc.clamped(faces=("z-",))
    sub.mechanical_bc.traction_free(faces=("z+",))
    sub.electric_bc.grounded(faces=("z-",))
    if top_electric_bc == "grounded":
        sub.electric_bc.grounded(faces=("z+",))
    elif top_electric_bc == "open_circuit":
        sub.electric_bc.open_circuit(faces=("z+",))
    else:
        raise ValueError(f"Unsupported top_electric_bc {top_electric_bc!r}")

    s.stages.add_eigenmodes(
        count=4,
        k_sampling=fm.KPoint("KSAW", (k_saw_rad_m, 0.0, 0.0)),
        target="lowest",
        include_demag=False,
        include_mechanics=True,
        damping_policy="ignore",
        bc=fm.FloquetBC(["x_faces", "y_faces"], phase_convention="exp_minus_i_k_dot_delta_r"),
    )
    ir = s.to_ir(stage_index=0, include_geometry_assets=False)
    if engine == "fem":
        geom_name = ir["geometry"]["entries"][0]["name"]
        assets, _, _ = build_tet4_box_mesh(
            geom_name, 1, 1, nz, (lx, ly, h_sub_m), (0.0, 0.0, 0.0), periodic_axes=(True, True, False)
        )
        ir["geometry_assets"] = assets
    return ir, k_saw_rad_m


def build_g12_3_idt_fr_ir(
    *,
    engine: str,
    device: str,
    frequencies_hz: list[float],
    lam_m: float = 400.0e-9,
    h_sub_m: float = 800.0e-9,
    alpha_r_per_s: float = 1.5e9,
) -> dict[str, Any]:
    """Construct ProblemIR for G12.3(a) harmonic alternating-finger IDT FrequencyResponse on YZ-LiNbO3."""
    # nx = 14 with exact metallization_ratio = 0.5 guarantees >= 0.25*dx margin on ALL FDM cell centers & FEM nodes!
    nx = 14
    ny = 1
    nz = 32 if engine == "fdm" else 20
    dx = lam_m / nx
    dy = 25.0e-9
    dz = h_sub_m / nz
    lx, ly, lz = lam_m, dy, h_sub_m
    f_nom = 0.5 * (frequencies_hz[0] + frequencies_hz[-1])

    fm.reset()
    tag = f"g12_3a_idt_fr_{engine}_{device}"
    s = fm.study(tag)
    s.engine(engine)
    s.device(device, precision="double")
    s.mode("strict")
    if engine == "fdm":
        s.cell(dx, dy, dz)
        s.pbc(x=True, y=True, z=False)
    else:
        s.objects.mesh.defaults(hmax=max(dx, dy, dz), order=1)
        s.pbc(x=1, y=1, z=0)

    sub = s.solid(
        fm.Box(lx, ly, lz).translate((0.5 * lx, 0.5 * ly, 0.5 * lz)),
        name="yz_linbo3_idt",
        object_id="yz-linbo3-idt-id",
    )
    sub.material = fm.PiezoelectricMaterial.yz_linbo3(
        damping=RayleighDamping(alpha_r_per_s=alpha_r_per_s, beta_r_s=0.0)
    )
    sub.mechanical_bc.clamped(faces=("z-",))
    sub.mechanical_bc.traction_free(faces=("z+",))
    sub.electric_bc.grounded(faces=("z-",))
    sub.electric_bc.idt_voltage(
        drive_id="idt_tx_fr",
        surface="z+",
        center_m=(0.5 * lx, 0.5 * ly, lz),
        direction=(1.0, 0.0, 0.0),
        pitch_m=lam_m,
        finger_pairs=1,
        metallization_ratio=0.5,
        aperture_m=4.0 * ly,
        voltage_amplitude_v=1.0,
        voltage_phasor_v=(1.0, 0.0),
        frequency_hz=f_nom,
        bipolar=True,
    )
    s.stages.add_frequency_response(
        frequencies_hz=frequencies_hz,
        k_sampling=fm.KPoint("G", (0.0, 0.0, 0.0)),
        include_demag=False,
        include_mechanics=True,
        damping_policy="include",
        mechanical_damping_policy="include",
        observable="u_complex",
        bc=fm.FloquetBC(["x_faces", "y_faces"], phase_convention="exp_minus_i_k_dot_delta_r"),
    )
    ir = s.to_ir(stage_index=0, include_geometry_assets=False)
    if engine == "fem":
        geom_name = ir["geometry"]["entries"][0]["name"]
        assets, _, _ = build_tet4_box_mesh(
            geom_name, nx, ny, nz, (lx, ly, lz), (0.0, 0.0, 0.0), periodic_axes=(True, True, False)
        )
        ir["geometry_assets"] = assets
    return ir


def build_g12_3_idt_burst_ir(
    *,
    engine: str,
    device: str,
    f0_hz: float,
    lam_m: float = 400.0e-9,
    h_sub_m: float = 800.0e-9,
) -> tuple[dict[str, Any], float, float, float]:
    """Construct ProblemIR for G12.3(b) lossless time-domain IDT Hann-burst & free-ringdown enthalpy balance."""
    # nx = 10 with exact metallization_ratio = 0.5 has >= 0.25*dx margin on both FDM cell centers & FEM nodes!
    nx, ny, nz = 10, 1, 16
    dx = lam_m / nx
    dy = 40.0e-9
    dz = h_sub_m / nz
    lx, ly, lz = lam_m, dy, h_sub_m
    t_period = 1.0 / f0_hz
    t_burst = 1.5 * t_period
    t_end = 3.5 * t_period
    dt_s = 0.25e-12 if engine == "fdm" else 2.0e-12
    save_every = 3.0e-12 if engine == "fdm" else 2.0 * dt_s

    fm.reset()
    tag = f"g12_3b_idt_td_{engine}_{device}"
    s = fm.study(tag)
    s.engine(engine)
    s.device(device, precision="double")
    s.mode("strict")
    if engine == "fdm":
        s.cell(dx, dy, dz)
        s.pbc(x=True, y=True, z=False)
    else:
        s.objects.mesh.defaults(hmax=max(dx, dy, dz), order=1)

    sub = s.solid(
        fm.Box(lx, ly, lz).translate((0.5 * lx, 0.5 * ly, 0.5 * lz)),
        name="yz_linbo3_td",
        object_id="yz-linbo3-td-id",
    )
    sub.material = fm.PiezoelectricMaterial.yz_linbo3()  # lossless: damping=None
    sub.mechanical_bc.clamped(faces=("z-",))
    sub.mechanical_bc.traction_free(faces=("z+",))
    if engine == "fem":
        sub.mechanical_bc.roller_symmetry(faces=("x-", "x+", "y-", "y+"))
        sub.electric_bc.open_circuit(faces=("x-", "x+", "y-", "y+"))
    sub.electric_bc.grounded(faces=("z-",))
    sub.electric_bc.idt_voltage(
        drive_id="idt_tx_burst",
        surface="z+",
        center_m=(0.5 * lx, 0.5 * ly, lz),
        direction=(1.0, 0.0, 0.0),
        pitch_m=lam_m,
        finger_pairs=1,
        metallization_ratio=0.5,
        aperture_m=4.0 * ly,
        voltage_amplitude_v=2.0,
        frequency_hz=f0_hz,
        bipolar=True,
        envelope=_hann_burst_envelope(t_burst, t_end),
    )
    s.solver(integrator="heun", fix_dt=dt_s)
    if engine == "fdm":
        s.stages.add_run(t_end, mechanics="elastodynamics", mechanical_scheme="verlet", mechanical_dt=dt_s)
    else:
        s.stages.add_run(
            t_end,
            mechanics="elastodynamics",
            mechanical_scheme="generalized_alpha",
            mechanical_solver="direct",
            mechanical_dt=dt_s,
        )
    ir = s.to_ir(stage_index=0, include_geometry_assets=False)
    if engine == "fem":
        geom_name = ir["geometry"]["entries"][0]["name"]
        assets, _, _ = build_tet4_box_mesh(
            geom_name, nx, ny, nz, (lx, ly, lz), (0.0, 0.0, 0.0), periodic_axes=(False, False, False)
        )
        ir["geometry_assets"] = assets
        ir = _set_fem_rho_inf(ir, 1.0)

    ir = _attach_zarr_stage_autosave(
        ir,
        stage_id=tag,
        fields=("u", "phi_e"),
        scalars=("E_el", "E_kin_el", "E_elec", "H_piezo", "gauss_residual_norm"),
        every_s=save_every,
    )
    return ir, t_burst, t_end, dt_s


def build_g12_3_reciprocity_ir(
    *,
    engine: str,
    device: str,
    tx_port: int,  # 1 (x-) or 2 (x+)
    q0_c: float = 1.0e-16,
    lx: float = 160.0e-9,
    ly: float = 40.0e-9,
    lz: float = 80.0e-9,
) -> tuple[dict[str, Any], np.ndarray | None, tuple[int, int, int]]:
    """Construct ProblemIR for G12.3(c) TX<->RX floating-electrode reciprocity on anisotropic YZ-LiNbO3."""
    dims = (8, 2, 4) if engine == "fdm" else (4, 1, 2)
    nx, ny, nz = dims
    dx, dy, dz = lx / nx, ly / ny, lz / nz

    fm.reset()
    tag = f"g12_3c_recip_tx{tx_port}_{engine}_{device}"
    s = fm.study(tag)
    s.engine(engine)
    s.device(device, precision="double")
    s.mode("strict")
    if engine == "fdm":
        s.cell(dx, dy, dz)
        s.pbc(x=False, y=True, z=False)
    else:
        s.objects.mesh.defaults(hmax=max(dx, dy, dz), order=1)

    bar = s.solid(
        fm.Box(lx, ly, lz).translate((0.5 * lx, 0.5 * ly, 0.5 * lz)),
        name="yz_linbo3_recip",
        object_id="yz-linbo3-recip-id",
    )
    bar.material = fm.PiezoelectricMaterial.yz_linbo3()
    bar.mechanical_bc.clamped(faces=("z-",))
    bar.mechanical_bc.traction_free(faces=("z+", "x-", "x+"))
    if engine == "fem":
        bar.mechanical_bc.roller_symmetry(faces=("y-", "y+"))
        bar.electric_bc.open_circuit(faces=("y-", "y+"))
    bar.electric_bc.grounded(faces=("z-",))
    bar.electric_bc.open_circuit(faces=("z+",))
    bar.electric_bc.floating_electrode(
        "x-",
        electrode_id="port_1",
        total_charge_c=(q0_c if tx_port == 1 else 0.0),
    )
    bar.electric_bc.floating_electrode(
        "x+",
        electrode_id="port_2",
        total_charge_c=(q0_c if tx_port == 2 else 0.0),
    )
    s.stages.add_relax(mechanics="quasistatic", mechanical_solver="direct", elastic_rtol=1.0e-12)
    ir = s.to_ir(stage_index=0, include_geometry_assets=False)
    nodes_arr = None
    if engine == "fem":
        geom_name = ir["geometry"]["entries"][0]["name"]
        assets, nodes_arr, _ = build_tet4_box_mesh(
            geom_name, nx, ny, nz, (lx, ly, lz), (0.0, 0.0, 0.0), periodic_axes=(False, False, False)
        )
        ir["geometry_assets"] = assets
    ir = _attach_zarr_stage_autosave(
        ir,
        stage_id=tag,
        fields=("u", "eps", "phi_e", "e_field", "d_field"),
        scalars=("E_el", "E_elec", "H_piezo", "gauss_residual_norm"),
        every_s=1.0e-12,
    )
    return ir, nodes_arr, dims


def build_g12_3_ni_linbo3_eigen_ir(
    *,
    engine: str,
    device: str,
    stage_kind: str,  # "relax" | "eigenmodes"
    h0_a_m: float,
    b1_pa: float,
    b2_pa: float,
    k_saw_rad_m: float,
    certified_eq: dict[str, Any] | None = None,
    h_sub_m: float = 800.0e-9,
    t_ni_m: float = 40.0e-9,
    dz_m: float = 20.0e-9,
    phi_deg: float = 45.0,
) -> dict[str, Any]:
    """Construct ProblemIR for coupled Ni(40nm) / YZ-LiNbO3(800nm) SAW-FMR Eigenmodes anticrossing."""
    nz_ln = int(round(h_sub_m / dz_m))
    nz_ni = int(round(t_ni_m / dz_m))
    lx, ly = 20.0e-9, 20.0e-9
    phi = math.radians(phi_deg)
    mx, my = math.cos(phi), math.sin(phi)

    fm.reset()
    tag = f"g12_3d_eig_{stage_kind}_{engine}_{device}"
    s = fm.study(tag)
    s.engine(engine)
    s.device(device, precision="double")
    s.mode("strict")
    if engine == "fdm":
        s.cell(lx, ly, dz_m)
        s.pbc(x=True, y=True, z=False)
    else:
        s.objects.mesh.defaults(hmax=max(lx, dz_m), order=1)
        if stage_kind != "relax":
            s.pbc(x=1, y=1, z=0)

    sub = s.solid(
        fm.Box(lx, ly, h_sub_m).translate((0.5 * lx, 0.5 * ly, 0.5 * h_sub_m)),
        name="yz_linbo3_sub",
        object_id="yz-linbo3-sub-id",
    )
    sub.material = fm.PiezoelectricMaterial.yz_linbo3()
    sub.mechanical_bc.clamped(faces=("z-",))
    if engine == "fem" and stage_kind == "relax":
        sub.mechanical_bc.roller_symmetry(faces=("x-", "x+", "y-", "y+"))
        sub.electric_bc.open_circuit(faces=("x-", "x+", "y-", "y+"))
    sub.electric_bc.grounded(faces=("z-",))

    ni = s.geometry(
        fm.Box(lx, ly, t_ni_m).translate((0.5 * lx, 0.5 * ly, h_sub_m + 0.5 * t_ni_m)),
        name="ni_film",
        object_id="ni-film-id",
    )
    ni.Ms = NI_MS
    ni.Aex = NI_AEX
    ni.alpha = 0.0
    ni.m = fm.texture.uniform(mx, my, 0.0)
    ni.elasticity = fm.Elasticity.isotropic(rho=NI_RHO, E=NI_E_PA, nu=NI_NU)
    ni.magnetoelastic = fm.MagnetoelasticCoupling.cubic(
        B1=b1_pa,
        B2=b2_pa,
        include_rotation=False,
        include_shape_rotation=False,
        anisotropy_reference="clamped",
    )
    ni.mechanical_bc.traction_free(faces=("z+",))
    if engine == "fem" and stage_kind == "relax":
        ni.mechanical_bc.roller_symmetry(faces=("x-", "x+", "y-", "y+"))

    s.exchange()
    s.disable_demag()
    s.b_ext(MU0 * h0_a_m * mx, MU0 * h0_a_m * my, 0.0)
    s.solver(gamma=GAMMA0)

    if stage_kind == "relax":
        s.stages.add_relax(
            algorithm="projected_gradient_bb",
            max_steps=20,
            # Above IEEE-754 FP64 unit-sphere retraction floor sqrt(eps_mach)*mu0*H0 (~4.9e-9 T)
            tolT=1.0e-7,
            mechanics="quasistatic",
            mechanical_solver="direct",
            elastic_rtol=1.0e-12,
        )
    elif stage_kind == "eigenmodes":
        s.stages.add_eigenmodes(
            count=6,
            k_sampling=fm.KPoint("KSAW", (k_saw_rad_m, 0.0, 0.0)),
            target="lowest",
            include_demag=False,
            include_mechanics=True,
            damping_policy="ignore",
            bc=fm.FloquetBC(["x_faces", "y_faces"], phase_convention="exp_minus_i_k_dot_delta_r"),
        )
    else:
        raise ValueError(f"Unsupported stage_kind {stage_kind!r}")

    ir = s.to_ir(stage_index=0, include_geometry_assets=False)
    if engine == "fem":
        sub_g = next(o["geometry_id"] for o in ir["physics_objects"] if o.get("type") == "solid")
        ni_g = next(e["name"] for e in ir["geometry"]["entries"] if e["name"] != sub_g)
        assets, _, _, _ = build_bilayer_tet4_domain_mesh(
            bottom_geom_name=sub_g,
            top_geom_name=ni_g,
            nx=1,
            ny=1,
            nz_bottom=nz_ln,
            nz_top=nz_ni,
            dx=lx,
            dy=ly,
            dz=dz_m,
            periodic_axes=(False, False, False) if stage_kind == "relax" else (True, True, False),
            mesh_name="g12_3d_ni_linbo3_eigen_tet4",
        )
        ir["geometry_assets"] = assets
    if stage_kind == "relax":
        ir["study"]["sampling"]["outputs"].append({"kind": "field", "name": "u", "every_seconds": 1.0e-9})
    elif certified_eq is not None:
        ir["study"]["equilibrium_mechanics"] = certified_eq
    return ir


def build_g12_3_ni_linbo3_idt_fr_ir(
    *,
    engine: str,
    device: str,
    stage_kind: str,  # "relax" | "frequency_response"
    h0_a_m: float,
    b1_pa: float,
    b2_pa: float,
    frequencies_hz: list[float],
    certified_eq: dict[str, Any] | None = None,
    lam_m: float = 400.0e-9,
    t_ni_m: float = 40.0e-9,
    h_sub_m: float = 240.0e-9,
    dz_m: float = 20.0e-9,
    phi_deg: float = 45.0,
) -> dict[str, Any]:
    """Construct ProblemIR for IDT-driven SAW-FMR FrequencyResponse on Ni(40nm) / YZ-LiNbO3(240nm)."""
    nx = 10  # Exact 50% metallization with >= 0.25*dx margin on FDM cells & FEM nodes
    ny = 1
    dx = lam_m / nx
    dy = 40.0e-9
    nz_ni = int(round(t_ni_m / dz_m))
    nz_ln = int(round(h_sub_m / dz_m))
    lx, ly = lam_m, dy
    lz_tot = t_ni_m + h_sub_m
    phi = math.radians(phi_deg)
    mx, my = math.cos(phi), math.sin(phi)
    f_nom = frequencies_hz[len(frequencies_hz) // 2]

    fm.reset()
    tag = f"g12_3d_idt_fr_{stage_kind}_{engine}_{device}"
    s = fm.study(tag)
    s.engine(engine)
    s.device(device, precision="double")
    s.mode("strict")
    if engine == "fdm":
        s.cell(dx, dy, dz_m)
        s.pbc(x=True, y=True, z=False)
    else:
        s.objects.mesh.defaults(hmax=max(dx, dy, dz_m), order=1)
        if stage_kind != "relax":
            s.pbc(x=1, y=1, z=0)

    # Ni film at bottom z in [0, t_ni_m] (clamped z-); YZ-LiNbO3 above z in [t_ni_m, lz_tot] (IDT on exterior z+!)
    ni = s.geometry(
        fm.Box(lx, ly, t_ni_m).translate((0.5 * lx, 0.5 * ly, 0.5 * t_ni_m)),
        name="ni_film_fr",
        object_id="ni-film-fr-id",
    )
    ni.Ms = NI_MS
    ni.Aex = NI_AEX
    ni.alpha = NI_ALPHA
    ni.m = fm.texture.uniform(mx, my, 0.0)
    ni.elasticity = fm.Elasticity.isotropic(
        rho=NI_RHO,
        E=NI_E_PA,
        nu=NI_NU,
        damping=RayleighDamping(alpha_r_per_s=1.0e9, beta_r_s=0.0),
    )
    ni.magnetoelastic = fm.MagnetoelasticCoupling.cubic(
        B1=b1_pa,
        B2=b2_pa,
        include_rotation=False,
        include_shape_rotation=False,
        anisotropy_reference="clamped",
    )
    ni.mechanical_bc.clamped(faces=("z-",))
    if engine == "fem" and stage_kind == "relax":
        ni.mechanical_bc.roller_symmetry(faces=("x-", "x+", "y-", "y+"))

    sub = s.solid(
        fm.Box(lx, ly, h_sub_m).translate((0.5 * lx, 0.5 * ly, t_ni_m + 0.5 * h_sub_m)),
        name="yz_linbo3_top",
        object_id="yz-linbo3-top-id",
    )
    sub.material = fm.PiezoelectricMaterial.yz_linbo3(
        damping=RayleighDamping(alpha_r_per_s=1.0e9, beta_r_s=0.0)
    )
    sub.mechanical_bc.traction_free(faces=("z+",))
    if engine == "fem" and stage_kind == "relax":
        sub.mechanical_bc.roller_symmetry(faces=("x-", "x+", "y-", "y+"))
        sub.electric_bc.open_circuit(faces=("x-", "x+", "y-", "y+"))
    if stage_kind == "relax":
        sub.electric_bc.grounded(faces=("z+",))
    else:
        sub.electric_bc.idt_voltage(
            drive_id="idt_saw_fmr",
            surface="z+",
            center_m=(0.5 * lx, 0.5 * ly, lz_tot),
            direction=(1.0, 0.0, 0.0),
            pitch_m=lam_m,
            finger_pairs=1,
            metallization_ratio=0.5,
            aperture_m=4.0 * ly,
            voltage_amplitude_v=1.0,
            voltage_phasor_v=(1.0, 0.0),
            frequency_hz=f_nom,
            bipolar=True,
        )

    s.exchange()
    s.disable_demag()
    s.b_ext(MU0 * h0_a_m * mx, MU0 * h0_a_m * my, 0.0)
    s.solver(gamma=GAMMA0)

    if stage_kind == "relax":
        s.stages.add_relax(
            algorithm="projected_gradient_bb",
            max_steps=20,
            # Above IEEE-754 FP64 unit-sphere retraction floor sqrt(eps_mach)*mu0*H0 (~4.9e-9 T)
            tolT=1.0e-7,
            mechanics="quasistatic",
            mechanical_solver="direct",
            elastic_rtol=1.0e-12,
        )
    elif stage_kind == "frequency_response":
        # Longitudinal excitation parallel to m0 exerts EXACT ZERO magnetic torque (m0 x H_exc == 0):
        # 100% of magnetization precession is driven piezoelectrically by the IDT SAW!
        s.stages.add_frequency_response(
            frequencies_hz=frequencies_hz,
            excitation_field_au_per_m=(mx, my, 0.0),
            k_sampling=fm.KPoint("G", (0.0, 0.0, 0.0)),
            include_demag=False,
            include_mechanics=True,
            damping_policy="include",
            mechanical_damping_policy="include",
            observable="u_complex",
            bc=fm.FloquetBC(["x_faces", "y_faces"], phase_convention="exp_minus_i_k_dot_delta_r"),
        )
    else:
        raise ValueError(f"Unsupported stage_kind {stage_kind!r}")

    ir = s.to_ir(stage_index=0, include_geometry_assets=False)
    if engine == "fem":
        sub_g = next(o["geometry_id"] for o in ir["physics_objects"] if o.get("type") == "solid")
        ni_g = next(e["name"] for e in ir["geometry"]["entries"] if e["name"] != sub_g)
        assets, _, _, _ = build_bilayer_tet4_domain_mesh(
            bottom_geom_name=ni_g,
            top_geom_name=sub_g,
            nx=nx,
            ny=ny,
            nz_bottom=nz_ni,
            nz_top=nz_ln,
            dx=dx,
            dy=dy,
            dz=dz_m,
            periodic_axes=(False, False, False) if stage_kind == "relax" else (True, True, False),
            mesh_name="g12_3d_ni_linbo3_idt_fr_tet4",
        )
        ir["geometry_assets"] = assets
    if stage_kind == "relax":
        ir["study"]["sampling"]["outputs"].append({"kind": "field", "name": "u", "every_seconds": 1.0e-9})
    elif certified_eq is not None:
        ir["study"]["equilibrium_mechanics"] = certified_eq
    return ir


# ─────────────────────────────────────────────────────────────────────────────
# Sub-gate G12.1: 1D Parallel-Plate Actuator, Open-Circuit Sensor & Floating Electrode
# ─────────────────────────────────────────────────────────────────────────────


def _extract_g12_1_observables(
    *,
    out_dir: Path,
    engine: str,
    nodes: np.ndarray | None,
    dims: tuple[int, int, int],
    lz: float,
) -> dict[str, Any]:
    u_arr = load_field(out_dir, "u")
    eps_arr = load_field(out_dir, "eps")
    sig_arr = load_field(out_dir, "sigma")
    phi_arr = load_field(out_dir, "phi_e").reshape(-1)
    ef_arr = load_field(out_dir, "e_field")
    df_arr = load_field(out_dir, "d_field")
    row = load_table_rows(out_dir)[-1]

    if engine == "fem":
        assert nodes is not None
        z_coords = nodes[:, 2]
        top_mask = np.abs(z_coords - lz) <= 1.0e-12 * max(lz, 1.0)
        u_z_top = float(np.mean(u_arr[top_mask, 2]))
        phi_top = float(np.mean(phi_arr[top_mask]))
        phi_top_ptp = float(np.ptp(phi_arr[top_mask]))
        eps_33 = float(np.mean(eps_arr[:, 2]))
        e_z = float(np.mean(ef_arr[:, 2]))
        d_3 = float(np.mean(df_arr[:, 2]))
        t_3 = float(np.mean(sig_arr[:, 2]))
        z_profile = z_coords
        phi_profile = phi_arr
        uz_profile = u_arr[:, 2]
    else:
        nx, ny, nz = dims
        dz = lz / nz
        u3 = u_arr.reshape(nz, ny, nx, 3)
        p3 = phi_arr.reshape(nz, ny, nx)
        uz_z = np.mean(u3[:, :, :, 2], axis=(1, 2))
        phi_z = np.mean(p3, axis=(1, 2))
        # Exact linear boundary extrapolation from uniform cell centers z_k = (k + 0.5) * dz to z = L
        u_z_top = float(1.5 * uz_z[-1] - 0.5 * uz_z[-2])
        phi_top = float(1.5 * phi_z[-1] - 0.5 * phi_z[-2])
        phi_top_ptp = float(np.ptp(p3[-1, :, :]))
        eps_33 = float(np.mean(eps_arr[:, 2]))
        e_z = float(np.mean(ef_arr[:, 2]))
        d_3 = float(np.mean(df_arr[:, 2]))
        t_3 = float(np.mean(sig_arr[:, 2]))
        z_profile = (np.arange(nz, dtype=np.float64) + 0.5) * dz
        phi_profile = phi_z
        uz_profile = uz_z

    return {
        "u_z_top_m": u_z_top,
        "phi_top_v": phi_top,
        "phi_top_ptp_v": phi_top_ptp,
        "eps_33": eps_33,
        "eps_max_abs": float(np.max(np.abs(eps_arr))),
        "E_z_V_m": e_z,
        "D_3_C_m2": d_3,
        "T_3_Pa": t_3,
        "E_el_J": float(row["e_el"]),
        "E_elec_J": float(row["e_elec"]),
        "H_piezo_J": float(row["h_piezo"]),
        "row": row,
        "z_profile": z_profile,
        "phi_profile": phi_profile,
        "uz_profile": uz_profile,
    }


def run_g12_1(
    lanes: list[tuple[str, str]],
    work_dir: Path,
    cases: list[dict[str, Any]],
    archives: dict[str, str],
) -> None:
    print("[G12.1] 1D parallel-plate actuator, open-circuit sensor & floating electrode on AlN & ZnO...")
    lx, ly, lz = 40.0e-9, 40.0e-9, 80.0e-9
    area = lx * ly
    v0 = 5.0
    sigma0 = 1.0e8
    q0 = 1.0e-16

    for preset_name in ("AlN", "ZnO"):
        mat = fm.PiezoelectricMaterial.preset(preset_name)
        orc_act = piezo_1d_actuator_oracle(mat, voltage_v=v0, thickness_m=lz, area_m2=area)
        orc_oc = piezo_1d_open_circuit_sensor_oracle(mat, axial_stress_pa=sigma0, thickness_m=lz, area_m2=area)
        orc_fl = piezo_1d_floating_electrode_oracle(mat, total_charge_c=q0, thickness_m=lz, area_m2=area)

        for mode, oracle in (
            ("actuator", orc_act),
            ("open_circuit_sensor", orc_oc),
            ("floating_electrode", orc_fl),
        ):
            lane_metric_vecs: dict[str, np.ndarray] = {}
            for engine, device in lanes:
                lane_key = f"{engine}_{device}"
                ir, nodes, dims = build_g12_1_plate_ir(
                    preset_name=preset_name,
                    mode=mode,
                    engine=engine,
                    device=device,
                    voltage_v=v0,
                    axial_stress_pa=sigma0,
                    total_charge_c=q0,
                    lx=lx,
                    ly=ly,
                    lz=lz,
                )
                out_dir = work_dir / f"g12_1_{preset_name.lower()}_{mode}_{lane_key}.zarr"
                summary, out_dir, _, _ = run_problem_direct(ir, until_s=1.0e-11, out_dir=out_dir)
                lane_name, receipt = extract_lane_and_receipt(
                    out_dir, summary, expected_engine=engine, expected_device=device
                )
                sha = zarr_tree_sha256(out_dir)
                archives[f"g12_1_{preset_name.lower()}_{mode}_{lane_key}"] = sha

                meas = _extract_g12_1_observables(
                    out_dir=out_dir, engine=engine, nodes=nodes, dims=dims, lz=lz
                )
                gauss_res = _extract_gauss_residual(meas["row"], receipt, summary)
                assert gauss_res < 1.0e-10, (
                    f"[G12.1:{preset_name}:{mode}:{lane_key}] gauss_residual_norm={gauss_res:.3e} >= 1e-10"
                )

                errs: dict[str, float] = {}
                if mode == "actuator":
                    errs["eps_33_rel"] = abs(meas["eps_33"] - oracle["eps_33"]) / abs(oracle["eps_33"])
                    errs["u_z_top_rel"] = abs(meas["u_z_top_m"] - oracle["u_z_top_m"]) / abs(oracle["u_z_top_m"])
                    errs["E_z_rel"] = abs(meas["E_z_V_m"] - oracle["E_z_V_m"]) / abs(oracle["E_z_V_m"])
                    errs["D_3_rel"] = abs(meas["D_3_C_m2"] - oracle["D_3_C_m2"]) / abs(oracle["D_3_C_m2"])
                    errs["E_el_rel"] = abs(meas["E_el_J"] - oracle["E_el_J"]) / abs(oracle["E_el_J"])
                    errs["E_elec_rel"] = abs(meas["E_elec_J"] - oracle["E_elec_J"]) / abs(oracle["E_elec_J"])
                    errs["H_piezo_rel"] = abs(meas["H_piezo_J"] - oracle["H_piezo_J"]) / abs(oracle["H_piezo_J"])
                    phi_ex = (v0 / lz) * meas["z_profile"]
                    errs["phi_profile_rel"] = float(np.max(np.abs(meas["phi_profile"] - phi_ex)) / abs(v0))
                    lane_metric_vecs[lane_key] = np.array(
                        [meas["eps_33"], meas["u_z_top_m"], meas["D_3_C_m2"], meas["E_elec_J"], meas["H_piezo_J"]],
                        dtype=np.float64,
                    )
                elif mode == "open_circuit_sensor":
                    c33_d_meas = sigma0 / meas["eps_33"]
                    errs["C33_D_rel"] = abs(c33_d_meas - oracle["C33_D_Pa"]) / oracle["C33_D_Pa"]
                    errs["eps_33_rel"] = abs(meas["eps_33"] - oracle["eps_33"]) / abs(oracle["eps_33"])
                    errs["V_oc_rel"] = abs(meas["phi_top_v"] - oracle["V_oc_V"]) / abs(oracle["V_oc_V"])
                    errs["V_oc_from_Ez_rel"] = abs((-meas["E_z_V_m"] * lz) - oracle["V_oc_V"]) / abs(oracle["V_oc_V"])
                    d_scale = abs(float(mat.e_voigt[2][2]) * oracle["eps_33"])
                    errs["D_3_null_rel"] = abs(meas["D_3_C_m2"]) / max(d_scale, 1.0e-30)
                    errs["E_el_rel"] = abs(meas["E_el_J"] - oracle["E_el_J"]) / abs(oracle["E_el_J"])
                    errs["E_elec_rel"] = abs(meas["E_elec_J"] - oracle["E_elec_J"]) / abs(oracle["E_elec_J"])
                    errs["H_piezo_rel"] = abs(meas["H_piezo_J"] - oracle["H_piezo_J"]) / abs(oracle["H_piezo_J"])
                    lane_metric_vecs[lane_key] = np.array(
                        [c33_d_meas, meas["eps_33"], meas["phi_top_v"], meas["E_elec_J"], meas["H_piezo_J"]],
                        dtype=np.float64,
                    )
                else:
                    errs["V_elec_rel"] = abs(meas["phi_top_v"] - oracle["V_elec_V"]) / abs(oracle["V_elec_V"])
                    errs["V_elec_from_Ez_rel"] = abs((-meas["E_z_V_m"] * lz) - oracle["V_elec_V"]) / abs(
                        oracle["V_elec_V"]
                    )
                    errs["equipotential_rel"] = meas["phi_top_ptp_v"] / abs(oracle["V_elec_V"])
                    errs["clamped_strain_abs"] = meas["eps_max_abs"]
                    errs["E_elec_rel"] = abs(meas["E_elec_J"] - oracle["E_elec_J"]) / abs(oracle["E_elec_J"])
                    errs["H_piezo_rel"] = abs(meas["H_piezo_J"] - oracle["H_piezo_J"]) / abs(oracle["H_piezo_J"])
                    errs["D_3_rel"] = abs(meas["D_3_C_m2"] - oracle["D_3_C_m2"]) / abs(oracle["D_3_C_m2"])
                    errs["T_3_blocking_rel"] = abs(meas["T_3_Pa"] - oracle["T_3_blocking_Pa"]) / abs(
                        oracle["T_3_blocking_Pa"]
                    )
                    lane_metric_vecs[lane_key] = np.array(
                        [meas["phi_top_v"], meas["D_3_C_m2"], meas["E_elec_J"], meas["H_piezo_J"], meas["T_3_Pa"]],
                        dtype=np.float64,
                    )

                max_err = max(errs.values())
                assert max_err < 1.0e-8, (
                    f"[G12.1:{preset_name}:{mode}:{lane_key}] max_err={max_err:.3e} >= 1e-8; errs={errs}"
                )

                cases.append(
                    {
                        "case_id": f"g12_1_{preset_name.lower()}_{mode}_{lane_key}",
                        "pillar": "g12_1",
                        "geometry": f"40nm x 40nm x 80nm c-axis {preset_name} parallel plate",
                        "boundary_conditions": f"1D {mode} (z- clamped+grounded, laterally constrained)",
                        "si_parameters": {
                            "material": preset_name,
                            "L_m": lz,
                            "A_m2": area,
                            "V0_V": v0 if mode == "actuator" else None,
                            "sigma0_Pa": sigma0 if mode == "open_circuit_sensor" else None,
                            "Q0_C": q0 if mode == "floating_electrode" else None,
                        },
                        "observable_definition": f"Exact 1D {mode} constitutive, potential, and electric enthalpy check (<1e-8)",
                        "reference_oracle": oracle,
                        "measured_value": {
                            "eps_33": meas["eps_33"],
                            "u_z_top_m": meas["u_z_top_m"],
                            "phi_top_v": meas["phi_top_v"],
                            "E_z_V_m": meas["E_z_V_m"],
                            "D_3_C_m2": meas["D_3_C_m2"],
                            "E_el_J": meas["E_el_J"],
                            "E_elec_J": meas["E_elec_J"],
                            "H_piezo_J": meas["H_piezo_J"],
                            "gauss_residual_norm": gauss_res,
                        },
                        "error_norm": {**errs, "max_err": max_err, "gauss_residual_norm": gauss_res},
                        "tolerance": {"constitutive": 1.0e-8, "gauss_residual_norm": 1.0e-10},
                        "passed": True,
                        "resolved_execution_lane": lane_name,
                        "execution_receipt": receipt,
                        "zarr_archive_sha256": sha,
                    }
                )
                print(
                    f"  PASS G12.1 {preset_name:3s} {mode:19s} ({lane_name}): "
                    f"max_err={max_err:.2e}, gauss_res={gauss_res:.2e}"
                )

            # CPU<->GPU parity (< 1e-9) for each backend pair present
            for backend in ("fdm", "fem"):
                if f"{backend}_cpu" in lane_metric_vecs and f"{backend}_gpu" in lane_metric_vecs:
                    vc = lane_metric_vecs[f"{backend}_cpu"]
                    vg = lane_metric_vecs[f"{backend}_gpu"]
                    par = float(np.max(np.abs(vc - vg) / np.maximum(np.abs(vc), 1.0e-30)))
                    assert par < 1.0e-9, (
                        f"[G12.1:{preset_name}:{mode}:{backend}] CPU<->GPU parity {par:.3e} >= 1e-9"
                    )
                    cases.append(
                        {
                            "case_id": f"g12_1_{preset_name.lower()}_{mode}_cpu_gpu_parity_{backend}",
                            "pillar": "g12_1",
                            "geometry": f"40nm x 40nm x 80nm c-axis {preset_name} parallel plate",
                            "boundary_conditions": f"same as G12.1 {mode}",
                            "si_parameters": {"material": preset_name, "mode": mode},
                            "observable_definition": f"CPU<->GPU parity (<1e-9) on {backend}",
                            "reference_oracle": 0.0,
                            "measured_value": {"max_rel_diff": par},
                            "error_norm": par,
                            "tolerance": 1.0e-9,
                            "passed": True,
                            "resolved_execution_lane": f"{backend}_cpu + {backend}_gpu",
                            "execution_receipt": {"parity_pair": [f"{backend}_cpu", f"{backend}_gpu"]},
                            "zarr_archive_sha256": archives[f"g12_1_{preset_name.lower()}_{mode}_{backend}_gpu"],
                        }
                    )


# ─────────────────────────────────────────────────────────────────────────────
# Sub-gate G12.2: Exact Stroh / Campbell-Jones SAW Dispersion & K^2 Coupling
# ─────────────────────────────────────────────────────────────────────────────


def run_g12_2(
    lanes: list[tuple[str, str]],
    work_dir: Path,
    cases: list[dict[str, Any]],
    archives: dict[str, str],
) -> dict[str, StrohSawResult]:
    print("[G12.2] Exact Stroh / Campbell-Jones 8x8 SAW Dispersion & K^2 Coupling across all 5 presets...")
    oracles = solve_all_preset_saw_oracles()
    h_sub = 1.8e-6
    k_saw = 1.0e7  # k * H = 18.0 (H ~ 2.86 * lambda_SAW)

    # Track per-lane K^2 for monotonicity verification and per-material velocities for CPU<->GPU parity
    lane_k2_dn0: dict[str, dict[str, float]] = {}
    lane_vel_map: dict[str, dict[str, tuple[float, float]]] = {}

    for engine, device in lanes:
        lane_key = f"{engine}_{device}"
        lane_k2_dn0[lane_key] = {}
        lane_vel_map[lane_key] = {}
        last_lane_name = lane_key

        for preset_name in G12_PRESET_ORDER:
            orc = oracles[preset_name]
            slug = preset_name.lower().replace("-", "_")
            v_meas: dict[str, float] = {}
            rec_pair: dict[str, Any] = {}
            sha_pair: dict[str, str] = {}

            for bc_kind, oracle_v in (("grounded", orc.v_short_m_s), ("open_circuit", orc.v_open_dn0_m_s)):
                ir, _ = build_g12_2_saw_eigen_ir(
                    preset_name=preset_name,
                    top_electric_bc=bc_kind,
                    engine=engine,
                    device=device,
                    h_sub_m=h_sub,
                    k_saw_rad_m=k_saw,
                )
                out_dir = work_dir / f"g12_2_{slug}_{bc_kind}_{lane_key}"
                summary, out_dir, _, _ = run_problem_direct(ir, until_s=None, out_dir=out_dir)
                lane_name, receipt = extract_lane_and_receipt(
                    out_dir, summary, expected_engine=engine, expected_device=device
                )
                last_lane_name = lane_name
                sha = zarr_tree_sha256(out_dir)
                archives[f"g12_2_{slug}_{bc_kind}_{lane_key}"] = sha
                rec_pair[bc_kind] = receipt
                sha_pair[bc_kind] = sha

                modes = sorted(_read_spectrum_modes(out_dir), key=lambda m: float(m["frequency_hz"]))
                assert modes, f"[G12.2:{preset_name}:{bc_kind}:{lane_key}] Empty eigenmode spectrum"
                # Lowest mode is the subsonic Rayleigh SAW across all 5 presets at k*H = 18
                f_saw_meas = float(modes[0]["frequency_hz"])
                v_num = (2.0 * math.pi * f_saw_meas) / k_saw
                rel_err = abs(v_num - oracle_v) / oracle_v
                assert rel_err < 0.01, (
                    f"[G12.2:{preset_name}:{bc_kind}:{lane_key}] v_SAW={v_num:.2f} m/s vs "
                    f"Stroh oracle {oracle_v:.2f} m/s (rel_err={rel_err:.4%} >= 1%)"
                )
                v_meas[bc_kind] = v_num

            v_sh = v_meas["grounded"]
            v_op = v_meas["open_circuit"]
            assert v_op > v_sh, (
                f"[G12.2:{preset_name}:{lane_key}] Piezoelectric stiffening violated: "
                f"v_open={v_op:.3f} <= v_short={v_sh:.3f}"
            )
            k2_meas = 2.0 * (v_op - v_sh) / v_op
            err_sh = abs(v_sh - orc.v_short_m_s) / orc.v_short_m_s
            err_op = abs(v_op - orc.v_open_dn0_m_s) / orc.v_open_dn0_m_s
            lane_k2_dn0[lane_key][preset_name] = k2_meas
            lane_vel_map[lane_key][preset_name] = (v_sh, v_op)

            cases.append(
                {
                    "case_id": f"g12_2_saw_{slug}_{lane_key}",
                    "pillar": "g12_2",
                    "geometry": f"Periodic {preset_name} half-space (H=1.8um, k=1e7 rad/m, kH=18)",
                    "boundary_conditions": "z- clamped+grounded, z+ traction_free with grounded vs open_circuit (D_z=0), Floquet x/y",
                    "si_parameters": {
                        "material": preset_name,
                        "k_rad_m": k_saw,
                        "H_m": h_sub,
                        "kH": k_saw * h_sub,
                    },
                    "observable_definition": "Rayleigh SAW phase velocities v_short, v_open(D_z=0) (<1% vs Stroh 8x8 oracle) and K^2 = 2*(v_open-v_short)/v_open",
                    "reference_oracle": orc.to_dict(),
                    "measured_value": {
                        "v_short_m_s": v_sh,
                        "v_open_dn0_m_s": v_op,
                        "k2_dn0": k2_meas,
                        "k2_dn0_percent": 100.0 * k2_meas,
                    },
                    "error_norm": {
                        "v_short_rel_err": err_sh,
                        "v_open_dn0_rel_err": err_op,
                        "max_vel_rel_err": max(err_sh, err_op),
                    },
                    "tolerance": 0.01,
                    "passed": True,
                    "resolved_execution_lane": last_lane_name,
                    "execution_receipt": rec_pair,
                    "zarr_archive_sha256": sha_pair["open_circuit"],
                }
            )
            print(
                f"  PASS G12.2 {preset_name:12s} ({last_lane_name}): "
                f"v_sh={v_sh:.2f} (err={err_sh*100:.2f}%), v_op={v_op:.2f} (err={err_op*100:.2f}%), "
                f"K^2={100*k2_meas:.3f}% (oracle {orc.k2_dn0_percent:.3f}%)"
            )

        # Verify strict K^2 monotonicity across all 5 presets on this lane
        k2_seq = [lane_k2_dn0[lane_key][n] for n in G12_PRESET_ORDER]
        assert all(k2_seq[i] < k2_seq[i + 1] for i in range(len(k2_seq) - 1)), (
            f"[G12.2:{lane_key}] K^2 monotonicity violated across {G12_PRESET_ORDER}: {k2_seq}"
        )
        mono_id = f"g12_2_k2_monotonicity_{lane_key}"
        mono_sha = write_measurement_archive(
            work_dir / mono_id,
            {"lane": last_lane_name, "preset_order": list(G12_PRESET_ORDER)},
            {f"k2_{n.lower().replace('-', '_')}": lane_k2_dn0[lane_key][n] for n in G12_PRESET_ORDER},
        )
        archives[mono_id] = mono_sha
        cases.append(
            {
                "case_id": mono_id,
                "pillar": "g12_2",
                "geometry": "All 5 piezoelectric SAW presets (kH = 18)",
                "boundary_conditions": "z+ grounded vs open_circuit (D_z = 0)",
                "si_parameters": {"preset_order": list(G12_PRESET_ORDER)},
                "observable_definition": "Strict monotonicity K^2(YX-LiTaO3) < K^2(AlN) < K^2(ZnO) < K^2(YZ-LiNbO3) < K^2(128YX-LiNbO3)",
                "reference_oracle": {n: oracles[n].k2_dn0_percent for n in G12_PRESET_ORDER},
                "measured_value": {n: 100.0 * lane_k2_dn0[lane_key][n] for n in G12_PRESET_ORDER},
                "error_norm": 0.0,
                "tolerance": 0.0,
                "passed": True,
                "resolved_execution_lane": last_lane_name,
                "execution_receipt": {"monotonic_order": list(G12_PRESET_ORDER)},
                "zarr_archive_sha256": mono_sha,
            }
        )

    # FDM 1D Floquet Vacuum Half-Space probe (`D_n = +eps_0 |k| phi_e`) verification on fdm_cpu / fdm_gpu
    vac_probe_results: dict[str, dict[str, Any]] = {}
    for dev in ("cpu", "gpu"):
        if ("fdm", dev) not in lanes:
            continue
        case_name = f"piezo_saw_vacuum_{dev}"
        res = run_probe("fdm-spectral-probe", case_name)
        assert res.get("ok") is True, f"[G12.2:{case_name}] probe failed: {res}"
        mats_res = res["materials"]
        max_vac_err = 0.0
        meas_vac_summary: dict[str, float] = {}
        for preset_name in G12_PRESET_ORDER:
            orc = oracles[preset_name]
            m = mats_res[preset_name]
            v_sh = float(m["v_short_m_s"])
            v_vac = float(m["v_open_vac_m_s"])
            v_dn0 = float(m["v_open_dn0_m_s"])
            err_sh = abs(v_sh - orc.v_short_m_s) / orc.v_short_m_s
            err_vac = abs(v_vac - orc.v_open_vac_m_s) / orc.v_open_vac_m_s
            err_dn0 = abs(v_dn0 - orc.v_open_dn0_m_s) / orc.v_open_dn0_m_s
            assert v_sh < v_vac < v_dn0, (
                f"[G12.2:{case_name}:{preset_name}] Expected v_short < v_open_vac < v_open_dn0, "
                f"got ({v_sh:.3f}, {v_vac:.3f}, {v_dn0:.3f})"
            )
            assert max(err_sh, err_vac, err_dn0) < 0.01, (
                f"[G12.2:{case_name}:{preset_name}] Vacuum Floquet velocity err >= 1%: "
                f"sh={err_sh:.4%}, vac={err_vac:.4%}, dn0={err_dn0:.4%}"
            )
            max_vac_err = max(max_vac_err, err_sh, err_vac, err_dn0)
            meas_vac_summary[f"{preset_name.lower().replace('-', '_')}_v_vac"] = v_vac
            meas_vac_summary[f"{preset_name.lower().replace('-', '_')}_k2_vac"] = float(m["k2_vac"])

        vac_probe_results[dev] = res
        cid = f"g12_2_floquet_vacuum_halfspace_fdm_{dev}"
        lane_lbl = "fdm_gpu_cuda" if dev == "gpu" else "fdm_cpu_reference"
        sha_vac = write_measurement_archive(work_dir / cid, {"probe": case_name, "lane": lane_lbl}, meas_vac_summary)
        archives[cid] = sha_vac
        cases.append(
            {
                "case_id": cid,
                "pillar": "g12_2",
                "geometry": "1D-z Floquet piezoelectric half-space with vacuum DtN boundary (all 5 presets)",
                "boundary_conditions": "z- clamped+grounded, z+ traction_free with grounded vs VACUUM_HALFSPACE (D_z=+eps_0|k|phi_e) vs D_z=0",
                "si_parameters": {"k_rad_per_m": float(res["k_rad_per_m"]), "nz": int(res["nz"])},
                "observable_definition": "Vacuum half-space SAW velocity v_open_vac & K^2_vac (<1% vs Stroh 8x8 oracle) with v_short < v_open_vac < v_open_dn0",
                "reference_oracle": {n: {"v_short": oracles[n].v_short_m_s, "v_open_vac": oracles[n].v_open_vac_m_s, "k2_vac_pct": oracles[n].k2_vac_percent} for n in G12_PRESET_ORDER},
                "measured_value": mats_res,
                "error_norm": max_vac_err,
                "tolerance": 0.01,
                "passed": True,
                "resolved_execution_lane": lane_lbl,
                "execution_receipt": {"probe": f"fdm-spectral-probe:{case_name}", "used_gpu": bool(res.get("used_gpu"))},
                "zarr_archive_sha256": sha_vac,
            }
        )
        print(f"  PASS G12.2 1D Floquet vacuum half-space ({lane_lbl}): max_vel_err={max_vac_err*100:.3f}%")

    # CPU<->GPU parity (< 1e-9) on both FDM and FEM
    for backend in ("fdm", "fem"):
        if f"{backend}_cpu" in lane_vel_map and f"{backend}_gpu" in lane_vel_map:
            diffs: list[float] = []
            for preset_name in G12_PRESET_ORDER:
                c_sh, c_op = lane_vel_map[f"{backend}_cpu"][preset_name]
                g_sh, g_op = lane_vel_map[f"{backend}_gpu"][preset_name]
                diffs.append(abs(c_sh - g_sh) / c_sh)
                diffs.append(abs(c_op - g_op) / c_op)
            if backend == "fdm" and "cpu" in vac_probe_results and "gpu" in vac_probe_results:
                for preset_name in G12_PRESET_ORDER:
                    mc = vac_probe_results["cpu"]["materials"][preset_name]
                    mg = vac_probe_results["gpu"]["materials"][preset_name]
                    diffs.append(abs(float(mc["v_open_vac_m_s"]) - float(mg["v_open_vac_m_s"])) / float(mc["v_open_vac_m_s"]))
            par = max(diffs)
            assert par < 1.0e-9, f"[G12.2:{backend}] CPU<->GPU parity {par:.3e} >= 1e-9"
            cases.append(
                {
                    "case_id": f"g12_2_saw_cpu_gpu_parity_{backend}",
                    "pillar": "g12_2",
                    "geometry": "All 5 SAW presets",
                    "boundary_conditions": "same as G12.2",
                    "si_parameters": {"presets": list(G12_PRESET_ORDER)},
                    "observable_definition": f"CPU<->GPU SAW dispersion parity (<1e-9) on {backend}",
                    "reference_oracle": 0.0,
                    "measured_value": {"max_rel_diff": par},
                    "error_norm": par,
                    "tolerance": 1.0e-9,
                    "passed": True,
                    "resolved_execution_lane": f"{backend}_cpu + {backend}_gpu",
                    "execution_receipt": {"parity_pair": [f"{backend}_cpu", f"{backend}_gpu"]},
                    "zarr_archive_sha256": archives[f"g12_2_k2_monotonicity_{backend}_gpu"],
                }
            )
            print(f"  PASS G12.2 CPU<->GPU parity ({backend.upper()}): max_rel_diff={par:.2e}")

    return oracles


# ─────────────────────────────────────────────────────────────────────────────
# Sub-gate G12.3: IDT Excitation, Reciprocity, Energy Balance & Ni/YZ-LiNbO3 SAW-FMR
# ─────────────────────────────────────────────────────────────────────────────


def _recover_reciprocity_rx_voltage(
    *,
    out_dir: Path,
    engine: str,
    nodes: np.ndarray | None,
    dims: tuple[int, int, int],
    lx: float,
    rx_port: int,  # 1 (x-) or 2 (x+)
) -> tuple[float, float, dict[str, float]]:
    """Recover exact RX floating-electrode potential V_RX (Q_RX = 0) on FEM nodes or FDM finite-volume face."""
    phi_arr = load_field(out_dir, "phi_e").reshape(-1)
    eps_arr = load_field(out_dir, "eps")
    row = load_table_rows(out_dir)[-1]
    mat = fm.PiezoelectricMaterial.yz_linbo3()
    e_lab_t, eps_lab_t = mat.piezoelectricity.rotated_tensors()
    e_x = np.asarray(e_lab_t[0], dtype=np.float64)  # [1.3, 0.2, 0.2, 0, 0, 0]
    eps_xx = float(eps_lab_t[0][0])

    if engine == "fem":
        assert nodes is not None
        x_target = 0.0 if rx_port == 1 else lx
        # Exclude the z == 0 bottom edge shared with the grounded z- Dirichlet face
        # (explicit Dirichlet potential takes precedence on shared boundary edges in H1 FEM).
        mask = (np.abs(nodes[:, 0] - x_target) <= 1.0e-12 * max(lx, 1.0)) & (
            nodes[:, 2] > 1.0e-12 * max(lx, 1.0)
        )
        v_rx = float(np.mean(phi_arr[mask]))
        equipot_ptp = float(np.ptp(phi_arr[mask]))
    else:
        nx, ny, nz = dims
        dx = lx / nx
        phi_3 = phi_arr.reshape(nz, ny, nx)
        eps_3 = eps_arr.reshape(nz, ny, nx, 6)
        ix = 0 if rx_port == 1 else (nx - 1)
        sign_face = -1.0 if rx_port == 1 else +1.0
        # Exact finite-volume half-cell flux balance on diagonal-permittivity YZ-LiNbO3 (e_{x,3..5} == 0):
        #   V_elec(x+/-) = mean(phi_e) +/- (dx / (2 * eps_xx)) * mean(e_{x,0}*eps_xx + e_{x,1}*eps_yy + e_{x,2}*eps_zz)
        p_face = phi_3[:, :, ix]
        e_dot_eps = (
            e_x[0] * eps_3[:, :, ix, 0]
            + e_x[1] * eps_3[:, :, ix, 1]
            + e_x[2] * eps_3[:, :, ix, 2]
        )
        v_rx = float(np.mean(p_face) + sign_face * (0.5 * dx / eps_xx) * np.mean(e_dot_eps))
        equipot_ptp = float(np.ptp(p_face))
    return v_rx, equipot_ptp, row


def run_g12_3(
    lanes: list[tuple[str, str]],
    work_dir: Path,
    cases: list[dict[str, Any]],
    archives: dict[str, str],
) -> None:
    print("[G12.3] IDT excitation, TX<->RX reciprocity, lossless enthalpy balance & Ni/YZ-LiNbO3 SAW-FMR...")
    orc_ln = solve_stroh_saw("YZ-LiNbO3")
    lam_idt = 400.0e-9
    v_saw_mid = 0.5 * (orc_ln.v_short_m_s + orc_ln.v_open_dn0_m_s)
    f0_sync = v_saw_mid / lam_idt  # ~8.6655 GHz

    # ── (a) Harmonic IDT FrequencyResponse on YZ-LiNbO3 (synchronous peak f_0 = v_SAW / Lambda) ──
    freq_multipliers = [0.80, 0.88, 0.94, 0.97, 1.00, 1.03, 1.06, 1.12, 1.20]
    sweep_freqs = [m * f0_sync for m in freq_multipliers]
    fr_amps_by_lane: dict[str, np.ndarray] = {}
    for engine, device in lanes:
        lane_key = f"{engine}_{device}"
        ir = build_g12_3_idt_fr_ir(engine=engine, device=device, frequencies_hz=sweep_freqs, lam_m=lam_idt)
        out_dir = work_dir / f"g12_3a_idt_fr_{lane_key}"
        summary, out_dir, _, _ = run_problem_direct(ir, until_s=None, out_dir=out_dir)
        lane_name, receipt = extract_lane_and_receipt(
            out_dir, summary, expected_engine=engine, expected_device=device
        )
        sha = zarr_tree_sha256(out_dir)
        archives[f"g12_3a_idt_fr_{lane_key}"] = sha

        sw = _read_response_sweep(out_dir)
        pts = sw["points"]
        assert len(pts) == len(sweep_freqs), f"[G12.3a:{lane_key}] Expected {len(sweep_freqs)} points, got {len(pts)}"
        amps = np.array([float(pt["displacement_amplitude_m"]) for pt in pts], dtype=np.float64)
        powers = np.array([float(pt["absorbed_power_w"]) for pt in pts], dtype=np.float64)
        max_res = max(float(pt.get("max_block_residual", 0.0)) for pt in pts)
        assert max_res <= 1.0e-8, f"[G12.3a:{lane_key}] max_block_residual={max_res:.3e} > 1e-8"
        assert np.all(powers > 0.0) and np.all(np.isfinite(amps)), (
            f"[G12.3a:{lane_key}] Non-positive absorbed power or non-finite amps: {powers}"
        )

        # Verify complex phi_e_complex Zarr export at peak frequency
        pk_idx = int(np.argmax(amps))
        f_peak = sweep_freqs[pk_idx]
        phi_c = _load_response_complex_zarr(out_dir, pts[pk_idx], "phi_e_complex")
        max_phi_c = float(np.max(np.abs(phi_c)))
        assert max_phi_c > 0.1, f"[G12.3a:{lane_key}] Unexpectedly tiny complex phi_e peak {max_phi_c:.3e} V"
        assert amps[pk_idx] > 1.5 * amps[0] and amps[pk_idx] > 1.5 * amps[-1], (
            f"[G12.3a:{lane_key}] IDT synchronous resonance peak not prominent: amps={amps}"
        )
        f_peak_rel_err = abs(f_peak - f0_sync) / f0_sync
        assert f_peak_rel_err < 0.08, (
            f"[G12.3a:{lane_key}] IDT peak {f_peak/1e9:.3f} GHz far from f0={f0_sync/1e9:.3f} GHz"
        )
        fr_amps_by_lane[lane_key] = amps

        cases.append(
            {
                "case_id": f"g12_3a_idt_frequency_response_{lane_key}",
                "pillar": "g12_3",
                "geometry": "Periodic YZ-LiNbO3 IDT unit cell (Lambda=400nm, H=800nm)",
                "boundary_conditions": "z- clamped+grounded, z+ traction_free with 1-pair bipolar IDT (a/p=0.5, V=1V), periodic x/y",
                "si_parameters": {"pitch_m": lam_idt, "f0_sync_hz": f0_sync, "frequencies_hz": sweep_freqs},
                "observable_definition": "Harmonic IDT synchronous peak f_peak ~ v_SAW / Lambda, positive absorbed_power_w, complex phi_e_complex export",
                "reference_oracle": {"f0_sync_hz": f0_sync, "v_saw_mid_m_s": v_saw_mid},
                "measured_value": {
                    "f_peak_hz": f_peak,
                    "peak_displacement_m": float(amps[pk_idx]),
                    "peak_absorbed_power_w": float(powers[pk_idx]),
                    "max_abs_phi_e_complex_v": max_phi_c,
                    "max_block_residual": max_res,
                },
                "error_norm": {"f_peak_rel_err": f_peak_rel_err, "max_block_residual": max_res},
                "tolerance": {"f_peak_rel_err": 0.08, "max_block_residual": 1.0e-8},
                "passed": True,
                "resolved_execution_lane": lane_name,
                "execution_receipt": receipt,
                "zarr_archive_sha256": sha,
            }
        )
        print(
            f"  PASS G12.3a IDT FRF ({lane_name}): f_peak={f_peak/1e9:.3f} GHz vs {f0_sync/1e9:.3f} GHz, "
            f"|u|_pk={amps[pk_idx]:.2e} m, |phi_e|={max_phi_c:.3f} V"
        )

    for backend in ("fdm", "fem"):
        if f"{backend}_cpu" in fr_amps_by_lane and f"{backend}_gpu" in fr_amps_by_lane:
            par = float(
                np.max(
                    np.abs(fr_amps_by_lane[f"{backend}_cpu"] - fr_amps_by_lane[f"{backend}_gpu"])
                    / np.maximum(np.abs(fr_amps_by_lane[f"{backend}_cpu"]), 1.0e-30)
                )
            )
            assert par < 1.0e-9, f"[G12.3a:{backend}] CPU<->GPU parity {par:.3e} >= 1e-9"

    # ── (b) Time-Domain IDT Burst Excitation & Lossless Energy/Enthalpy Balance ──
    td_etot_by_lane: dict[str, np.ndarray] = {}
    for engine, device in lanes:
        lane_key = f"{engine}_{device}"
        ir, t_burst, t_end, dt_s = build_g12_3_idt_burst_ir(
            engine=engine, device=device, f0_hz=f0_sync, lam_m=lam_idt
        )
        out_dir = work_dir / f"g12_3b_idt_td_{lane_key}.zarr"
        summary, out_dir, _, _ = run_problem_direct(ir, until_s=t_end, out_dir=out_dir)
        lane_name, receipt = extract_lane_and_receipt(
            out_dir, summary, expected_engine=engine, expected_device=device
        )
        sha = zarr_tree_sha256(out_dir)
        archives[f"g12_3b_idt_td_{lane_key}"] = sha

        rows = load_table_rows(out_dir)
        assert len(rows) >= 20, f"[G12.3b:{lane_key}] Too few TD table rows: {len(rows)}"
        ts = np.array([r["t"] for r in rows], dtype=np.float64)
        e_kin = np.array([r["e_kin_el"] for r in rows], dtype=np.float64)
        e_el = np.array([r["e_el"] for r in rows], dtype=np.float64)
        e_elec = np.array([r["e_elec"] for r in rows], dtype=np.float64)
        h_piezo = np.array([r["h_piezo"] for r in rows], dtype=np.float64)
        max_gauss = _max_gauss_residual(rows)
        assert max_gauss < 1.0e-10, f"[G12.3b:{lane_key}] max gauss_residual_norm={max_gauss:.3e} >= 1e-10"

        # Free ring-down window strictly after Hann burst returns to V(t) == 0
        free_mask = ts > (t_burst + 4.0 * dt_s)
        assert int(np.sum(free_mask)) >= 8, f"[G12.3b:{lane_key}] Insufficient free-ringdown samples"
        e_tot_free = e_kin[free_mask] + e_el[free_mask] + e_elec[free_mask]
        h_free = h_piezo[free_mask]
        e_sum_free = e_el[free_mask] + e_elec[free_mask]
        e_scale = float(np.max(e_tot_free))
        assert e_scale > 0.0 and float(np.max(e_kin[free_mask])) > 1.0e-3 * e_scale, (
            f"[G12.3b:{lane_key}] IDT burst failed to excite mechanical SAW oscillation: max_E={e_scale:.3e}"
        )
        enthalpy_id_err = float(np.max(np.abs(h_free - e_sum_free)) / e_scale)
        energy_drift = float(np.max(np.abs(e_tot_free - e_tot_free[0])) / e_scale)
        tol_drift = 1.0e-4
        assert enthalpy_id_err < 1.0e-8, (
            f"[G12.3b:{lane_key}] Free-ringdown H_piezo != E_el + E_elec: err={enthalpy_id_err:.3e}"
        )
        assert energy_drift < tol_drift, (
            f"[G12.3b:{lane_key}] Lossless ring-down energy drift {energy_drift:.3e} >= {tol_drift:.1e}"
        )
        td_etot_by_lane[lane_key] = e_kin + e_el + e_elec

        cases.append(
            {
                "case_id": f"g12_3b_idt_burst_and_lossless_enthalpy_{lane_key}",
                "pillar": "g12_3",
                "geometry": "YZ-LiNbO3 IDT slab (Lambda=400nm, H=800nm, lossless)",
                "boundary_conditions": "z- clamped+grounded, z+ bipolar IDT Hann burst [0, 1.5*T0] then V=0 lossless ring-down",
                "si_parameters": {"f0_hz": f0_sync, "t_burst_s": t_burst, "t_end_s": t_end, "dt_s": dt_s},
                "observable_definition": "IDT burst excitation, free-ringdown H_piezo == E_el + E_elec (<1e-8), lossless E_kin + H_piezo drift (<1e-4), gauss_residual_norm < 1e-10",
                "reference_oracle": {"enthalpy_identity_err": 0.0, "energy_drift": 0.0, "gauss_residual_bound": 1.0e-10},
                "measured_value": {
                    "ringdown_energy_J": e_scale,
                    "enthalpy_identity_rel_err": enthalpy_id_err,
                    "ringdown_energy_drift": energy_drift,
                    "max_gauss_residual_norm": max_gauss,
                },
                "error_norm": {
                    "enthalpy_identity_rel_err": enthalpy_id_err,
                    "ringdown_energy_drift": energy_drift,
                    "max_gauss_residual_norm": max_gauss,
                },
                "tolerance": {"enthalpy_identity": 1.0e-8, "energy_drift": tol_drift, "gauss_residual_norm": 1.0e-10},
                "passed": True,
                "resolved_execution_lane": lane_name,
                "execution_receipt": receipt,
                "zarr_archive_sha256": sha,
            }
        )
        print(
            f"  PASS G12.3b IDT TD ({lane_name}): E_ring={e_scale:.2e} J, "
            f"H_id_err={enthalpy_id_err:.2e}, drift={energy_drift:.2e}, gauss={max_gauss:.2e}"
        )

    for backend in ("fdm", "fem"):
        if f"{backend}_cpu" in td_etot_by_lane and f"{backend}_gpu" in td_etot_by_lane:
            ec, eg = td_etot_by_lane[f"{backend}_cpu"], td_etot_by_lane[f"{backend}_gpu"]
            par = float(np.max(np.abs(ec - eg)) / max(float(np.max(np.abs(ec))), 1.0e-30))
            assert par < 1.0e-9, f"[G12.3b:{backend}] CPU<->GPU parity {par:.3e} >= 1e-9"

    # ── (c) TX<->RX Floating-Electrode Reciprocity on YZ-LiNbO3 (< 1e-6) ──
    recip_vrx_by_lane: dict[str, tuple[float, float]] = {}
    lx_r = 160.0e-9
    q0_r = 1.0e-16
    for engine, device in lanes:
        lane_key = f"{engine}_{device}"
        v_rx_vals: dict[int, float] = {}
        rec_pair: dict[str, Any] = {}
        sha_pair: dict[str, str] = {}
        max_gauss = 0.0
        max_energy_id_err = 0.0
        lane_name = lane_key

        for tx_port in (1, 2):
            rx_port = 2 if tx_port == 1 else 1
            ir, nodes, dims = build_g12_3_reciprocity_ir(
                engine=engine, device=device, tx_port=tx_port, q0_c=q0_r, lx=lx_r
            )
            out_dir = work_dir / f"g12_3c_recip_tx{tx_port}_{lane_key}.zarr"
            summary, out_dir, _, _ = run_problem_direct(ir, until_s=1.0e-11, out_dir=out_dir)
            lane_name, receipt = extract_lane_and_receipt(
                out_dir, summary, expected_engine=engine, expected_device=device
            )
            sha = zarr_tree_sha256(out_dir)
            archives[f"g12_3c_recip_tx{tx_port}_{lane_key}"] = sha
            rec_pair[f"tx{tx_port}"] = receipt
            sha_pair[f"tx{tx_port}"] = sha

            v_rx, equipot_ptp, row = _recover_reciprocity_rx_voltage(
                out_dir=out_dir, engine=engine, nodes=nodes, dims=dims, lx=lx_r, rx_port=rx_port
            )
            gauss_res = _extract_gauss_residual(row, receipt, summary)
            assert gauss_res < 1.0e-10, f"[G12.3c:tx{tx_port}:{lane_key}] gauss_res={gauss_res:.3e} >= 1e-10"
            max_gauss = max(max_gauss, gauss_res)
            # Energy-enthalpy identity for zero mechanical tractions: H_piezo == -(E_el + E_elec)
            e_sum = float(row["e_el"]) + float(row["e_elec"])
            e_id_err = abs(float(row["h_piezo"]) + e_sum) / max(abs(e_sum), 1.0e-30)
            assert e_id_err < 1.0e-8, f"[G12.3c:tx{tx_port}:{lane_key}] H_piezo != -(E_el+E_elec): {e_id_err:.3e}"
            max_energy_id_err = max(max_energy_id_err, e_id_err)
            if engine == "fem":
                assert equipot_ptp / max(abs(v_rx), 1.0e-30) < 1.0e-10, (
                    f"[G12.3c:tx{tx_port}:{lane_key}] RX floating electrode not equipotential: ptp={equipot_ptp:.3e}"
                )
            v_rx_vals[tx_port] = v_rx

        v_12 = v_rx_vals[1]
        v_21 = v_rx_vals[2]
        assert abs(v_12) > 1.0e-6 and abs(v_21) > 1.0e-6, (
            f"[G12.3c:{lane_key}] Degenerate RX voltages: V(1->2)={v_12:.3e}, V(2->1)={v_21:.3e}"
        )
        recip_err = abs(v_12 - v_21) / max(abs(v_12), abs(v_21))
        assert recip_err < 1.0e-6, (
            f"[G12.3c:{lane_key}] Floating-electrode reciprocity violated: "
            f"V(1->2)={v_12:.12e} V vs V(2->1)={v_21:.12e} V (rel_err={recip_err:.3e} >= 1e-6)"
        )
        recip_vrx_by_lane[lane_key] = (v_12, v_21)

        cases.append(
            {
                "case_id": f"g12_3c_floating_electrode_reciprocity_{lane_key}",
                "pillar": "g12_3",
                "geometry": "160nm x 40nm x 80nm anisotropic YZ-LiNbO3 2-port resonator",
                "boundary_conditions": "z- clamped+grounded, z+ traction_free+open_circuit, x-/x+ floating electrodes port_1/port_2 (Q_TX=1e-16 C, Q_RX=0)",
                "si_parameters": {"material": "YZ-LiNbO3", "Q0_C": q0_r},
                "observable_definition": "Betti-Rayleigh floating-electrode reciprocity |V_RX(1->2) - V_RX(2->1)| / |V_RX| < 1e-6",
                "reference_oracle": {"reciprocity_rel_diff": 0.0, "gauss_residual_bound": 1.0e-10},
                "measured_value": {
                    "V_RX_1_to_2_V": v_12,
                    "V_RX_2_to_1_V": v_21,
                    "reciprocity_rel_err": recip_err,
                    "max_energy_identity_err": max_energy_id_err,
                    "max_gauss_residual_norm": max_gauss,
                },
                "error_norm": {"reciprocity_rel_err": recip_err, "max_gauss_residual_norm": max_gauss},
                "tolerance": {"reciprocity": 1.0e-6, "gauss_residual_norm": 1.0e-10},
                "passed": True,
                "resolved_execution_lane": lane_name,
                "execution_receipt": rec_pair,
                "zarr_archive_sha256": sha_pair["tx1"],
            }
        )
        print(
            f"  PASS G12.3c Reciprocity ({lane_name}): V(1->2)={v_12:.8f} V, V(2->1)={v_21:.8f} V "
            f"(rel_err={recip_err:.2e}, gauss={max_gauss:.2e})"
        )

    for backend in ("fdm", "fem"):
        if f"{backend}_cpu" in recip_vrx_by_lane and f"{backend}_gpu" in recip_vrx_by_lane:
            c12, c21 = recip_vrx_by_lane[f"{backend}_cpu"]
            g12, g21 = recip_vrx_by_lane[f"{backend}_gpu"]
            par = max(abs(c12 - g12) / abs(c12), abs(c21 - g21) / abs(c21))
            assert par < 1.0e-9, f"[G12.3c:{backend}] CPU<->GPU parity {par:.3e} >= 1e-9"

    # ── (d) Coupled Ni / YZ-LiNbO3 SAW-FMR Hybridization (Eigenmodes Anticrossing + IDT-Driven FRF) ──
    hyb_oracle = solve_ni_yz_linbo3_saw_fmr_oracle(lam_m=lam_idt, h_sub_m=800.0e-9, t_ni_m=40.0e-9)
    k_hyb = hyb_oracle["k_saw_rad_m"]
    gap_by_lane: dict[str, float] = {}
    idt_fmr_by_lane: dict[str, float] = {}

    for engine, device in lanes:
        lane_key = f"{engine}_{device}"
        # (d1) Coupled Ni(40nm) / YZ-LiNbO3(800nm) Eigenmodes anticrossing at Kittel+SAW crossing H0*
        # Step 1: Uncoupled (B1=B2=0) to measure exact discrete SAW frequency f_SAW on this lane
        ir_eq0 = build_g12_3_ni_linbo3_eigen_ir(
            engine=engine,
            device=device,
            stage_kind="relax",
            h0_a_m=hyb_oracle["h0_crossing_a_m"],
            b1_pa=0.0,
            b2_pa=0.0,
            k_saw_rad_m=k_hyb,
        )
        s_eq0, out_eq0, _, _ = run_problem_direct(
            ir_eq0, until_s=1.0e-11, out_dir=work_dir / f"g12_3d1_eq0_{lane_key}"
        )
        assert s_eq0 is not None
        cert_eq0, _ = final_displacement(out_eq0, s_eq0, "cell" if engine == "fdm" else "node")

        ir_eig0 = build_g12_3_ni_linbo3_eigen_ir(
            engine=engine,
            device=device,
            stage_kind="eigenmodes",
            h0_a_m=0.4 * hyb_oracle["h0_crossing_a_m"],  # detune magnon far below SAW to isolate pure SAW!
            b1_pa=0.0,
            b2_pa=0.0,
            k_saw_rad_m=k_hyb,
            certified_eq=cert_eq0,
        )
        _, out_eig0, _, _ = run_problem_direct(
            ir_eig0, until_s=None, out_dir=work_dir / f"g12_3d1_eig0_{lane_key}"
        )
        modes0 = sorted(_read_spectrum_modes(out_eig0), key=lambda m: float(m["frequency_hz"]))
        f_saw_lane = min(
            (float(m["frequency_hz"]) for m in modes0),
            key=lambda f: abs(f - hyb_oracle["f_saw_hz"]),
        )
        f_saw_rel_err = abs(f_saw_lane - hyb_oracle["f_saw_hz"]) / hyb_oracle["f_saw_hz"]
        assert f_saw_rel_err < 0.03, (
            f"[G12.3d1:{lane_key}] Ni/YZ-LiNbO3 SAW f={f_saw_lane/1e9:.3f} GHz vs "
            f"oracle {hyb_oracle['f_saw_hz']/1e9:.3f} GHz (err={f_saw_rel_err:.2%})"
        )
        # Exact Kittel+exchange crossing bias field for this lane's discrete f_SAW
        h_ex_k = (2.0 * NI_AEX / (MU0 * NI_MS)) * (k_hyb**2)
        h0_star_lane = (2.0 * math.pi * f_saw_lane) / GAMMA0 - h_ex_k

        # Step 2: Coupled (B1=6.2 MPa, B2=4.3 MPa) Relax -> Eigenmodes at H0 = H0*
        ir_eq1 = build_g12_3_ni_linbo3_eigen_ir(
            engine=engine,
            device=device,
            stage_kind="relax",
            h0_a_m=h0_star_lane,
            b1_pa=NI_B1,
            b2_pa=NI_B2,
            k_saw_rad_m=k_hyb,
        )
        s_eq1, out_eq1, _, _ = run_problem_direct(
            ir_eq1, until_s=1.0e-11, out_dir=work_dir / f"g12_3d1_eq1_{lane_key}"
        )
        assert s_eq1 is not None
        cert_eq1, _ = final_displacement(out_eq1, s_eq1, "cell" if engine == "fdm" else "node")

        ir_eig1 = build_g12_3_ni_linbo3_eigen_ir(
            engine=engine,
            device=device,
            stage_kind="eigenmodes",
            h0_a_m=h0_star_lane,
            b1_pa=NI_B1,
            b2_pa=NI_B2,
            k_saw_rad_m=k_hyb,
            certified_eq=cert_eq1,
        )
        s_eig1, out_eig1, _, _ = run_problem_direct(
            ir_eig1, until_s=None, out_dir=work_dir / f"g12_3d1_eig1_{lane_key}"
        )
        lane_name_e, rec_e = extract_lane_and_receipt(
            out_eig1, s_eig1, expected_engine=engine, expected_device=device
        )
        sha_e = zarr_tree_sha256(out_eig1)
        archives[f"g12_3d1_ni_linbo3_anticrossing_{lane_key}"] = sha_e

        modes1 = _read_spectrum_modes(out_eig1)
        near = sorted(modes1, key=lambda m: abs(float(m["frequency_hz"]) - f_saw_lane))[:2]
        assert len(near) == 2, f"[G12.3d1:{lane_key}] Expected 2 hybridized modes near {f_saw_lane/1e9:.3f} GHz"
        f_lo, f_hi = sorted(float(m["frequency_hz"]) for m in near)
        gap_mhz = (f_hi - f_lo) / 1.0e6
        # Match against the closer chiral branch (+k or -k depending on phase convention exp(-i k.r) vs exp(+i k.r))
        oracle_gap_mhz = min(
            (hyb_oracle["gap_plus_k_mhz"], hyb_oracle["gap_minus_k_mhz"]),
            key=lambda g: abs(g - gap_mhz),
        )
        gap_rel_err = abs(gap_mhz - oracle_gap_mhz) / oracle_gap_mhz
        assert gap_mhz > 25.0 and gap_rel_err < 0.20, (
            f"[G12.3d1:{lane_key}] Ni/YZ-LiNbO3 SAW-FMR anticrossing gap={gap_mhz:.2f} MHz "
            f"vs oracle {oracle_gap_mhz:.2f} MHz (rel_err={gap_rel_err:.2%})"
        )
        gap_by_lane[lane_key] = gap_mhz

        cases.append(
            {
                "case_id": f"g12_3d1_ni_yz_linbo3_saw_fmr_anticrossing_{lane_key}",
                "pillar": "g12_3",
                "geometry": "Ni(40nm) / YZ-LiNbO3(800nm) periodic heterostructure (Lambda=400nm)",
                "boundary_conditions": "z- clamped+grounded, z+ traction_free, m0=(cos45,sin45,0), B1=6.2MPa, B2=4.3MPa, H0=H0*(Kittel=SAW)",
                "si_parameters": {
                    "k_saw_rad_m": k_hyb,
                    "H0_star_A_m": h0_star_lane,
                    "B1_Pa": NI_B1,
                    "B2_Pa": NI_B2,
                    "Ms_A_m": NI_MS,
                },
                "observable_definition": "Coupled Ni/YZ-LiNbO3 SAW-FMR magnon-polaron anticrossing gap Delta_f = f_+ - f_- matching Kittel+SAW dispersion",
                "reference_oracle": {
                    "f_saw_hz": hyb_oracle["f_saw_hz"],
                    "gap_oracle_mhz": oracle_gap_mhz,
                },
                "measured_value": {
                    "f_saw_uncoupled_hz": f_saw_lane,
                    "f_minus_hz": f_lo,
                    "f_plus_hz": f_hi,
                    "gap_mhz": gap_mhz,
                },
                "error_norm": {"f_saw_rel_err": f_saw_rel_err, "gap_rel_err": gap_rel_err},
                "tolerance": {"f_saw_rel_err": 0.03, "gap_rel_err": 0.20},
                "passed": True,
                "resolved_execution_lane": lane_name_e,
                "execution_receipt": rec_e,
                "zarr_archive_sha256": sha_e,
            }
        )
        print(
            f"  PASS G12.3d1 Ni/YZ-LiNbO3 Anticrossing ({lane_name_e}): "
            f"f_SAW={f_saw_lane/1e9:.3f} GHz, gap={gap_mhz:.2f} MHz (oracle {oracle_gap_mhz:.2f} MHz)"
        )

        # (d2) IDT-Driven SAW-FMR FrequencyResponse on Ni(40nm) / YZ-LiNbO3(240nm)
        f_drive = 9.52e9  # Lowest sagittal SAW mode of clamped Ni(40nm) / YZ-LiNbO3(240nm) at Lambda=400nm
        h_ex_idt = (2.0 * NI_AEX / (MU0 * NI_MS)) * ((2.0 * math.pi / lam_idt) ** 2)
        h0_fmr_res = (2.0 * math.pi * f_drive) / GAMMA0 - h_ex_idt
        h0_fmr_off = 0.5 * h0_fmr_res

        def _run_idt_fmr_point(h0_val: float, b1_v: float, b2_v: float, subtag: str) -> tuple[float, float, dict[str, Any], Path, dict[str, Any] | None]:
            ir_r = build_g12_3_ni_linbo3_idt_fr_ir(
                engine=engine,
                device=device,
                stage_kind="relax",
                h0_a_m=h0_val,
                b1_pa=b1_v,
                b2_pa=b2_v,
                frequencies_hz=[f_drive],
            )
            sr, or_dir, _, _ = run_problem_direct(
                ir_r, until_s=1.0e-11, out_dir=work_dir / f"g12_3d2_eq_{subtag}_{lane_key}"
            )
            assert sr is not None
            ceq, _ = final_displacement(or_dir, sr, "cell" if engine == "fdm" else "node")
            ir_f = build_g12_3_ni_linbo3_idt_fr_ir(
                engine=engine,
                device=device,
                stage_kind="frequency_response",
                h0_a_m=h0_val,
                b1_pa=b1_v,
                b2_pa=b2_v,
                frequencies_hz=[f_drive],
                certified_eq=ceq,
            )
            sf, of_dir, _, _ = run_problem_direct(
                ir_f, until_s=None, out_dir=work_dir / f"g12_3d2_fr_{subtag}_{lane_key}"
            )
            sw_f = _read_response_sweep(of_dir)
            pt = sw_f["points"][0]
            if "delta_m_complex" in pt:
                dm = _load_response_complex_zarr(of_dir, pt, "delta_m_complex")
                m_amp = float(np.max(np.abs(dm)))
            elif "m_complex" in pt:
                mc = np.asarray(pt["m_complex"], dtype=np.float64)
                m_amp = float(np.max(np.hypot(mc[..., 0], mc[..., 1])))
            else:
                m_amp = float(pt.get("magnetic_amplitude", 0.0))
            return m_amp, float(pt["absorbed_power_w"]), pt, of_dir, sf

        m_res, p_res, _, out_res, sum_res = _run_idt_fmr_point(h0_fmr_res, NI_B1, NI_B2, "res")
        m_off, _, _, _, _ = _run_idt_fmr_point(h0_fmr_off, NI_B1, NI_B2, "offres")
        m_abl, _, _, _, _ = _run_idt_fmr_point(h0_fmr_res, 0.0, 0.0, "b0_ablation")
        lane_name_f, rec_f = extract_lane_and_receipt(
            out_res, sum_res, expected_engine=engine, expected_device=device
        )
        sha_f = zarr_tree_sha256(out_res)
        archives[f"g12_3d2_idt_saw_fmr_{lane_key}"] = sha_f

        assert m_abl < 1.0e-12, f"[G12.3d2:{lane_key}] B1=B2=0 ablation nonzero m={m_abl:.3e}"
        assert m_res > 1.0e-8 and p_res > 0.0, (
            f"[G12.3d2:{lane_key}] IDT failed to drive FMR precession: |dm|={m_res:.3e}, P_abs={p_res:.3e}"
        )
        res_enhancement = m_res / max(m_off, 1.0e-30)
        assert res_enhancement > 3.0, (
            f"[G12.3d2:{lane_key}] Expected resonant FMR enhancement > 3x, got {res_enhancement:.2f}x "
            f"(m_res={m_res:.3e}, m_off={m_off:.3e})"
        )
        idt_fmr_by_lane[lane_key] = m_res

        cases.append(
            {
                "case_id": f"g12_3d2_idt_driven_ni_saw_fmr_{lane_key}",
                "pillar": "g12_3",
                "geometry": "Ni(40nm) / YZ-LiNbO3(240nm) IDT-driven heterostructure (Lambda=400nm)",
                "boundary_conditions": "z- clamped Ni, z+ traction_free YZ-LiNbO3 with bipolar IDT (1V), longitudinal H_exc || m0 (zero magnetic torque)",
                "si_parameters": {"f_drive_hz": f_drive, "H0_res_A_m": h0_fmr_res, "H0_off_A_m": h0_fmr_off},
                "observable_definition": "Purely IDT-driven FMR magnetization precession |dm|_res > 3*|dm|_off and B1=B2=0 null ablation < 1e-12",
                "reference_oracle": {"ablation_max_dm": 0.0, "min_resonant_enhancement": 3.0},
                "measured_value": {
                    "dm_resonant": m_res,
                    "dm_off_resonant": m_off,
                    "resonant_enhancement": res_enhancement,
                    "dm_b0_ablation": m_abl,
                    "absorbed_power_w": p_res,
                },
                "error_norm": {"ablation_dm": m_abl},
                "tolerance": {"ablation_dm": 1.0e-12, "min_resonant_enhancement": 3.0},
                "passed": True,
                "resolved_execution_lane": lane_name_f,
                "execution_receipt": rec_f,
                "zarr_archive_sha256": sha_f,
            }
        )
        print(
            f"  PASS G12.3d2 IDT SAW-FMR ({lane_name_f}): |dm|_res={m_res:.2e} "
            f"({res_enhancement:.1f}x off-res), B=0 ablation={m_abl:.2e}"
        )

    for backend in ("fdm", "fem"):
        if f"{backend}_cpu" in gap_by_lane and f"{backend}_gpu" in gap_by_lane:
            p_gap = abs(gap_by_lane[f"{backend}_cpu"] - gap_by_lane[f"{backend}_gpu"]) / gap_by_lane[f"{backend}_cpu"]
            p_fmr = abs(idt_fmr_by_lane[f"{backend}_cpu"] - idt_fmr_by_lane[f"{backend}_gpu"]) / idt_fmr_by_lane[f"{backend}_cpu"]
            p_fr = float(
                np.max(
                    np.abs(fr_amps_by_lane[f"{backend}_cpu"] - fr_amps_by_lane[f"{backend}_gpu"])
                    / np.maximum(np.abs(fr_amps_by_lane[f"{backend}_cpu"]), 1.0e-30)
                )
            )
            ec, eg = td_etot_by_lane[f"{backend}_cpu"], td_etot_by_lane[f"{backend}_gpu"]
            p_td = float(np.max(np.abs(ec - eg)) / max(float(np.max(np.abs(ec))), 1.0e-30))
            c12, c21 = recip_vrx_by_lane[f"{backend}_cpu"]
            g12, g21 = recip_vrx_by_lane[f"{backend}_gpu"]
            p_rec = max(abs(c12 - g12) / abs(c12), abs(c21 - g21) / abs(c21))
            par = max(p_gap, p_fmr, p_fr, p_td, p_rec)
            assert par < 1.0e-9, f"[G12.3:{backend}] CPU<->GPU parity {par:.3e} >= 1e-9"
            cases.append(
                {
                    "case_id": f"g12_3_cpu_gpu_parity_{backend}",
                    "pillar": "g12_3",
                    "geometry": "YZ-LiNbO3 IDT, 2-port reciprocity & Ni/YZ-LiNbO3 heterostructure",
                    "boundary_conditions": "same as G12.3a-d",
                    "si_parameters": {"pitch_m": lam_idt},
                    "observable_definition": f"CPU<->GPU parity (<1e-9) across IDT FRF, TD burst, reciprocity, anticrossing & SAW-FMR on {backend}",
                    "reference_oracle": 0.0,
                    "measured_value": {
                        "idt_fr_rel_diff": p_fr,
                        "idt_td_rel_diff": p_td,
                        "reciprocity_rel_diff": p_rec,
                        "anticrossing_rel_diff": p_gap,
                        "idt_fmr_rel_diff": p_fmr,
                        "max_rel_diff": par,
                    },
                    "error_norm": par,
                    "tolerance": 1.0e-9,
                    "passed": True,
                    "resolved_execution_lane": f"{backend}_cpu + {backend}_gpu",
                    "execution_receipt": {"parity_pair": [f"{backend}_cpu", f"{backend}_gpu"]},
                    "zarr_archive_sha256": archives[f"g12_3d2_idt_saw_fmr_{backend}_gpu"],
                }
            )
            print(f"  PASS G12.3 CPU<->GPU parity ({backend.upper()}): max_rel_diff={par:.2e}")


# ─────────────────────────────────────────────────────────────────────────────
# Sub-gate G12.4: Fail-Closed Negative Gates (Python DSL & Rust Planner/IR)
# ─────────────────────────────────────────────────────────────────────────────


def run_g12_4(
    lanes: list[tuple[str, str]],
    work_dir: Path,
    cases: list[dict[str, Any]],
    archives: dict[str, str],
) -> None:
    print("[G12.4] Fail-closed negative gates (FP32, non-SPD eps^S, missing Elasticity/Piezo, unpinned charge)...")
    neg_dir = work_dir / "g12_4_negative"
    neg_dir.mkdir(parents=True, exist_ok=True)
    checks_passed: dict[str, float] = {}

    # 1. Python DSL fail-closed checks (non-SPD eps^S, Piezoelectricity without Elasticity, ElectricBoundary without Piezo)
    zero_e = ((0.0,) * 6,) * 3
    for label, bad_eps_r in (
        ("neg_diag", (10.0, -1.0, 10.0)),
        ("indef_offdiag", ((1.0, 2.0, 0.0), (2.0, 1.0, 0.0), (0.0, 0.0, 1.0))),
    ):
        rejected = False
        try:
            fm.Piezoelectricity(e_voigt=zero_e, epsilon_r=bad_eps_r)
        except ValueError as exc:
            assert "strictly positive definite" in str(exc).lower(), str(exc)
            rejected = True
        assert rejected, f"[G12.4:dsl] Non-SPD permittivity ({label}) was not rejected!"
        checks_passed[f"dsl_non_spd_{label}"] = 1.0

    # DSL: Piezoelectricity without Elasticity
    solid_bare = fm.NonMagneticSolid(name="bare", geometry=fm.Box(1.0e-6, 1.0e-6, 0.2e-6))
    solid_base = fm.NonMagneticSolid(
        name="base",
        geometry=fm.Box(1.0e-6, 1.0e-6, 0.2e-6).translate((0.0, 0.0, -0.2e-6)),
        material=fm.ElasticMaterial(name="Si", elasticity=fm.Elasticity.isotropic(rho=2330.0, E=160.0e9, nu=0.22)),
    )
    rejected_no_el = False
    try:
        fm.Problem(
            name="g12_4_bad_no_el",
            magnets=(),
            energy=(),
            solids=(solid_bare, solid_base),
            piezoelectric_modules=(
                fm.ObjectPiezoelectricModule(id="bare:piezo", object_id="bare", piezoelectricity=fm.Piezoelectricity.aln()),
            ),
            study=fm.Relaxation(outputs=(fm.SaveField("u", 1.0e-12),), mechanics="quasistatic"),
        )
    except ValueError as exc:
        assert "piezoelectric_requires_object_elasticity" in str(exc), str(exc)
        rejected_no_el = True
    assert rejected_no_el, "[G12.4:dsl] Piezoelectricity without Elasticity was not rejected!"
    checks_passed["dsl_piezo_without_elasticity"] = 1.0

    # DSL: ElectricBoundary without Piezoelectricity
    solid_el_only = fm.NonMagneticSolid(
        name="si_only",
        geometry=fm.Box(1.0e-6, 1.0e-6, 0.2e-6),
        material=fm.ElasticMaterial(name="Si", elasticity=fm.Elasticity.isotropic(rho=2330.0, E=160.0e9, nu=0.22)),
    )
    rejected_ebc = False
    try:
        fm.Problem(
            name="g12_4_bad_ebc",
            magnets=(),
            energy=(),
            solids=(solid_el_only,),
            electric_bcs=(fm.ElectricBoundary.grounded("si_only:z-"),),
            study=fm.Relaxation(outputs=(fm.SaveField("u", 1.0e-12),), mechanics="quasistatic"),
        )
    except ValueError as exc:
        assert "electric_bc_requires_piezoelectric_module" in str(exc), str(exc)
        rejected_ebc = True
    assert rejected_ebc, "[G12.4:dsl] ElectricBoundary without Piezoelectricity was not rejected!"
    checks_passed["dsl_ebc_without_piezo"] = 1.0

    # 2. Rust planner (`plan-json`) fail-closed checks across all selected lanes!
    for engine, device in lanes:
        lane_key = f"{engine}_{device}"
        base_ir, _, _ = build_g12_1_plate_ir(preset_name="AlN", mode="actuator", engine=engine, device=device)

        # (2a) FP32 (`precision="single"`) rejected
        ir_fp32 = copy.deepcopy(base_ir)
        ir_fp32.setdefault("backend_policy", {})["execution_precision"] = "single"
        if isinstance(ir_fp32.get("runtime_metadata"), dict):
            ir_fp32["runtime_metadata"].setdefault("runtime_selection", {})["execution_precision"] = "single"
        if isinstance(ir_fp32.get("problem_meta"), dict) and isinstance(ir_fp32["problem_meta"].get("runtime_metadata"), dict):
            ir_fp32["problem_meta"]["runtime_metadata"].setdefault("runtime_selection", {})["execution_precision"] = "single"
        rc, _, out = plan_problem_json(ir_fp32, neg_dir / f"fp32_{lane_key}.json", expect_ok=False)
        assert rc != 0 and "piezoelectric_requires_fp64_double" in out, (
            f"[G12.4:fp32:{lane_key}] Expected piezoelectric_requires_fp64_double, got rc={rc}:\n{out}"
        )
        checks_passed[f"plan_fp32_{lane_key}"] = 1.0

        # (2b) Non-SPD permittivity rejected in IR/planner
        ir_nonspd = copy.deepcopy(base_ir)
        ir_nonspd["piezoelectric_modules"][0]["epsilon_s_upper_f_per_m"] = [
            1.0e-10, 2.0e-10, 0.0, 1.0e-10, 0.0, 1.0e-10
        ]
        rc, _, out = plan_problem_json(ir_nonspd, neg_dir / f"nonspd_{lane_key}.json", expect_ok=False)
        assert rc != 0 and "invalid_piezoelectric_permittivity_not_spd" in out, (
            f"[G12.4:nonspd:{lane_key}] Expected invalid_piezoelectric_permittivity_not_spd, got rc={rc}:\n{out}"
        )
        checks_passed[f"plan_nonspd_{lane_key}"] = 1.0

        # (2c) Piezoelectricity without Elasticity rejected in IR/planner
        ir_no_el = copy.deepcopy(base_ir)
        ir_no_el["elasticity_modules"] = []
        rc, _, out = plan_problem_json(ir_no_el, neg_dir / f"no_el_{lane_key}.json", expect_ok=False)
        assert rc != 0 and "piezoelectric_requires_object_elasticity" in out, (
            f"[G12.4:no_el:{lane_key}] Expected piezoelectric_requires_object_elasticity, got rc={rc}:\n{out}"
        )
        checks_passed[f"plan_piezo_no_el_{lane_key}"] = 1.0

        # (2d) ElectricBoundary without Piezoelectricity rejected in IR/planner
        ir_no_pz = copy.deepcopy(base_ir)
        ir_no_pz["piezoelectric_modules"] = []
        rc, _, out = plan_problem_json(ir_no_pz, neg_dir / f"no_pz_{lane_key}.json", expect_ok=False)
        assert rc != 0 and "electric_bc_requires_piezoelectric_module" in out, (
            f"[G12.4:no_pz:{lane_key}] Expected electric_bc_requires_piezoelectric_module, got rc={rc}:\n{out}"
        )
        checks_passed[f"plan_ebc_no_piezo_{lane_key}"] = 1.0

        # (2e) Unpinned piezo component with nonzero total charge (floating electrode Q_0 != 0 & no pin) rejected
        ir_unpinned = copy.deepcopy(base_ir)
        ir_unpinned["electric_bcs"] = [
            {"kind": "open_circuit", "surface": "piezo-plate-id:z-"},
            {
                "kind": "floating_electrode",
                "electrode_id": "unpinned_float",
                "surface": "piezo-plate-id:z+",
                "total_charge_c": 1.0e-12,
            },
        ]
        rc, _, out = plan_problem_json(ir_unpinned, neg_dir / f"unpinned_q_{lane_key}.json", expect_ok=False)
        assert rc != 0 and "piezo_unpinned_component_charge_neutrality_violated" in out, (
            f"[G12.4:unpinned:{lane_key}] Expected piezo_unpinned_component_charge_neutrality_violated, "
            f"got rc={rc}:\n{out}"
        )
        checks_passed[f"plan_unpinned_charge_{lane_key}"] = 1.0

        # (2f) Unpinned piezo component with nonzero volume free charge rho_free != 0 rejected
        ir_unpinned_rho = copy.deepcopy(base_ir)
        ir_unpinned_rho["piezoelectric_modules"][0]["free_charge_density_c_per_m3"] = 1.0e3
        ir_unpinned_rho["electric_bcs"] = [
            {"kind": "open_circuit", "surface": "piezo-plate-id:z-"},
            {"kind": "open_circuit", "surface": "piezo-plate-id:z+"},
        ]
        rc, _, out = plan_problem_json(ir_unpinned_rho, neg_dir / f"unpinned_rho_{lane_key}.json", expect_ok=False)
        assert rc != 0 and "piezo_unpinned_component_charge_neutrality_violated" in out, (
            f"[G12.4:unpinned_rho:{lane_key}] Expected piezo_unpinned_component_charge_neutrality_violated, "
            f"got rc={rc}:\n{out}"
        )
        checks_passed[f"plan_unpinned_rho_{lane_key}"] = 1.0

        print(f"  PASS G12.4 fail-closed negative gates ({lane_key}): all 6 planner rejections verified")

    sha_neg = write_measurement_archive(
        work_dir / "g12_4_negative_gates",
        {"lanes": [f"{e}_{d}" for e, d in lanes], "all_rejected_fail_closed": True},
        checks_passed,
    )
    archives["g12_4_negative_gates"] = sha_neg
    cases.append(
        {
            "case_id": "g12_4_fail_closed_negative_gates",
            "pillar": "g12_4",
            "geometry": "AlN parallel plate & synthetic negative IR fixtures",
            "boundary_conditions": "FP32, non-SPD eps^S, Piezo without Elasticity, ElectricBoundary without Piezo, unpinned nonzero Q_0 and rho_free",
            "si_parameters": {"lanes": [f"{e}_{d}" for e, d in lanes]},
            "observable_definition": "All 5+ fail-closed piezoelectric guard conditions reject with canonical diagnostic codes in DSL and Rust planner",
            "reference_oracle": {"all_rejected": True},
            "measured_value": {"checks_verified": len(checks_passed), "checks": checks_passed},
            "error_norm": 0.0,
            "tolerance": 0.0,
            "passed": True,
            "resolved_execution_lane": "+".join(f"{e}_{d}" for e, d in lanes),
            "execution_receipt": {"negative_gate_count": len(checks_passed)},
            "zarr_archive_sha256": sha_neg,
        }
    )


# ─────────────────────────────────────────────────────────────────────────────
# Top-Level Entrypoint
# ─────────────────────────────────────────────────────────────────────────────


def run_g12(
    *,
    work_dir: Path,
    lane: str = "all",
    pillar: str = "all",
    oracles_only: bool = False,
) -> dict[str, Any]:
    work_dir = work_dir.resolve()
    work_dir.mkdir(parents=True, exist_ok=True)
    lanes = parse_lanes(lane)
    cases: list[dict[str, Any]] = []
    archives: dict[str, str] = {}

    saw_oracles = solve_all_preset_saw_oracles()
    hyb_oracle = solve_ni_yz_linbo3_saw_fmr_oracle()
    oracle_payload = {
        "stroh_8x8_saw": {k: v.to_dict() for k, v in saw_oracles.items()},
        "ni_yz_linbo3_saw_fmr": hyb_oracle,
        "g12_1_1d_plates": {
            name: {
                "actuator": piezo_1d_actuator_oracle(
                    fm.PiezoelectricMaterial.preset(name), voltage_v=5.0, thickness_m=80.0e-9, area_m2=1.6e-15
                ),
                "open_circuit_sensor": piezo_1d_open_circuit_sensor_oracle(
                    fm.PiezoelectricMaterial.preset(name), axial_stress_pa=1.0e8, thickness_m=80.0e-9, area_m2=1.6e-15
                ),
                "floating_electrode": piezo_1d_floating_electrode_oracle(
                    fm.PiezoelectricMaterial.preset(name), total_charge_c=1.0e-16, thickness_m=80.0e-9, area_m2=1.6e-15
                ),
            }
            for name in ("AlN", "ZnO")
        },
    }

    if oracles_only:
        sha_o = write_measurement_archive(
            work_dir / "g12_oracles_only",
            {"mode": "oracles_only", "presets": list(G12_PRESET_ORDER)},
            {
                **{f"{n.lower().replace('-', '_')}_v_short": saw_oracles[n].v_short_m_s for n in G12_PRESET_ORDER},
                **{f"{n.lower().replace('-', '_')}_v_open_vac": saw_oracles[n].v_open_vac_m_s for n in G12_PRESET_ORDER},
                **{f"{n.lower().replace('-', '_')}_k2_vac_pct": saw_oracles[n].k2_vac_percent for n in G12_PRESET_ORDER},
            },
        )
        archives["g12_oracles_only"] = sha_o
        cases.append(
            {
                "case_id": "g12_analytical_and_stroh_8x8_oracles",
                "pillar": "oracles",
                "geometry": "Semi-infinite piezoelectric half-spaces (all 5 presets) & 1D AlN/ZnO parallel plates",
                "boundary_conditions": "short-circuit, vacuum half-space, open-circuit D_n=0, floating electrode",
                "si_parameters": {"presets": list(G12_PRESET_ORDER)},
                "observable_definition": "Pure-Python/NumPy Stroh 8x8 SAW dispersion & 1D analytical piezoelectric oracles",
                "reference_oracle": oracle_payload,
                "measured_value": {n: saw_oracles[n].k2_vac_percent for n in G12_PRESET_ORDER},
                "error_norm": max(
                    max(r.det_short, r.det_open_vac, r.det_open_dn0) for r in saw_oracles.values()
                ),
                "tolerance": 1.0e-12,
                "passed": True,
                "resolved_execution_lane": "host_python_oracle",
                "execution_receipt": {"oracles_only": True},
                "zarr_archive_sha256": sha_o,
            }
        )
    else:
        if pillar in ("g12_1", "all"):
            run_g12_1(lanes, work_dir, cases, archives)
        if pillar in ("g12_2", "all"):
            run_g12_2(lanes, work_dir, cases, archives)
        if pillar in ("g12_3", "all"):
            run_g12_3(lanes, work_dir, cases, archives)
        if pillar in ("g12_4", "all"):
            run_g12_4(lanes, work_dir, cases, archives)

    return {
        "gate_id": GATE_ID,
        "script": "examples/validation/magnetoelastic_g12_piezo_saw.py",
        "generated_utc": datetime.now(timezone.utc).isoformat(),
        "lane": lane,
        "pillar": pillar,
        "oracles_only": oracles_only,
        "passed": True,
        "case_count": len(cases),
        "archives_sha256": archives,
        "oracles": oracle_payload,
        "cases": cases,
    }


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="Gate G12: Coupled 2D/3D Piezoelectricity & SAW-IDT Validation Suite"
    )
    parser.add_argument(
        "--lane",
        default="all",
        choices=("all", "fdm", "fem", "cpu", "gpu", "fdm_cpu", "fdm_gpu", "fem_cpu", "fem_gpu"),
        help="Execution lane(s) to qualify (default: all 4 lanes)",
    )
    parser.add_argument(
        "--pillar",
        default="all",
        choices=("g12_1", "g12_2", "g12_3", "g12_4", "all"),
        help="Sub-gate pillar to run (default: all)",
    )
    parser.add_argument(
        "--work-dir",
        "--out-dir",
        dest="work_dir",
        type=Path,
        default=Path("/tmp/fullmag_qualification_g12/g12"),
    )
    parser.add_argument(
        "--json-out",
        type=Path,
        default=Path("/tmp/fullmag_qualification_g12/g12_record.json"),
    )
    parser.add_argument(
        "--oracles-only",
        action="store_true",
        help="Evaluate and export pure-Python/NumPy Stroh 8x8 and 1D analytical oracles without invoking fullmag-bin",
    )
    args = parser.parse_args(argv)
    record = run_g12(
        work_dir=args.work_dir,
        lane=args.lane,
        pillar=args.pillar,
        oracles_only=args.oracles_only,
    )
    args.json_out.parent.mkdir(parents=True, exist_ok=True)
    args.json_out.write_text(json.dumps(record, indent=2), encoding="utf-8")
    print(f"[{GATE_ID}] ALL {record['case_count']} CHECKS PASSED! Record written to {args.json_out}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
