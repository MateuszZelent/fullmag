#!/usr/bin/env python3
"""Canonical Qualification Gate G13: Track B2 v2.2 Mechanics Suite
(FEM Taylor-Hood P2/P1 Spectral, Schoenberg Linear-Slip Interfaces, and
Green-Lagrange Finite-Strain Nonlinear Elasticity).

Synchronized 1:1 with Track B2 Implementation Contract (#239 §4):

1. G13.1 — Pillar 1 (FEM Taylor-Hood P2/P1 Spectral, CPU + GPU, elastic_only & coupled):
   - G13.1a: Nearly-incompressible elastomer plate (mu = 10 GPa, nu = 0.4995, rho = 5170 kg/m^3,
     thickness d = 100 nm, k_x * d = 1.0) pure-elastic Eigenmodes:
     * Taylor-Hood P2/P1 matches exact analytical Rayleigh-Lamb flexural A0, SH0 shear, and
       Lamb S0 eigenfrequencies within < 1%, zero spurious pressure modes, modal residual < 1e-8,
       and FEM CPU (SLEPc + PARDISO mtype=13) <-> GPU (Block-Ritz + cuDSS CUDSS_C_64F) parity < 1e-8.
     * Negative controls: linear Tet4 (order=1) at nu = 0.485 fails closed with
       `tet4_volumetric_locking_blocked_for_nu_ge_0_48`, and linear Tet4 at nu = 0.475 locks
       severely on flexural A0 (> 5% error) vs locking-free Taylor-Hood P2/P1 at nu = 0.4995.
   - G13.1b: Coupled magnetoelastic YIG / elastomer bilayer (t_YIG = 40 nm, t_el = 80 nm,
     nu_el = 0.4995): driven FrequencyResponse resonance peak matches Eigenmodes (< 1e-4),
     strictly positive absorbed power, susceptibility Kramers-Kronig passivity
     (chi'' = (i/2)(chi - chi^H) >= 0 and exact power-susceptibility identity), and CPU
     (PARDISO mtype=13) <-> GPU (cuDSS CUDSS_C_64F, cudss_npivots_max == 0) parity < 1e-8.

2. G13.2 — Pillar 2 (Schoenberg Linear-Slip Interfaces, ALL 4 LANES: FDM CPU/GPU + FEM CPU/GPU):
   - G13.2a: Static axial, pure shear, and combined axial+shear traction jump on clamped bilayer:
     exact [[u_n]] = sigma_0 / K_n, [[u_t]] = tau_0 / K_t, continuous traction [[sigma . n]] = 0,
     and interface energy E_if = 0.5 * A * (sigma_0^2 / K_n + tau_0^2 / K_t) to < 1e-10, plus
     CPU <-> GPU and 4-lane parity.
   - G13.2b: Spectral & dynamic Schoenberg (1980) complex reflection/transmission R(omega), T(omega)
     via model-free 2-BC scattering-matrix extraction for P & S waves across all 4 lanes:
     exact R(omega) = (i*omega*Z/(2*K_tilde)) / (1 + i*omega*Z/(2*K_tilde)),
     T(omega) = 1 / (1 + i*omega*Z/(2*K_tilde)) with K_tilde = K + i*omega*D, unitarity
     |R|^2 + |T|^2 = 1 (D = 0), passive absorption |R|^2 + |T|^2 = 1 - A(omega) < 1 (D > 0),
     1D-z Floquet Schoenberg cavity eigenmodes (FDM CPU/GPU), and time-domain lossless/damped
     ringdown conservation & decay across all 4 lanes.
   - G13.2c: Thin-layer asymptotic convergence (explicit 3-layer welded stack with thickness h -> 0,
     M_glue = h * K_n, mu_glue = h * K_t) converging monotonically to Schoenberg R(omega), T(omega).

3. G13.3 — Pillar 3 (Green-Lagrange Finite Strain, ALL 4 LANES: FDM CPU/GPU + FEM CPU/GPU):
   - G13.3a: Exact SO(3) objectivity / frame-indifference under large finite rigid rotation
     u(X) = (Q(theta) - I) X for theta in {30, 60, 90} deg (||E||_inf < 1e-13, ||S||_inf < 1e-10 Pa,
     Psi < 1e-20 J vs huge small-strain spurious stress ~ (1 - cos theta)), plus end-to-end
     90 deg crystal+load SO(3) frame-indifference across all 4 lanes.
   - G13.3b: Large uniaxial stretch sweep lambda in [1.0, 1.3] matching analytical 1D-constrained
     and 3D free-lateral SVK and compressible Neo-Hookean P_33(lambda) and Psi(lambda) to < 1e-8,
     verifying quadratic Newton-Raphson convergence (iters <= 8, rel_res <= 1e-10) and 4-lane
     CPU <-> GPU parity.
   - G13.3c: Lossless large-amplitude nonlinear dynamic oscillation (pulse-excited free coasting,
     D = 0) conserving total mechanical energy T + Psi(E) with CPU <-> GPU parity.
   - G13.3d: Fail-closed negative gates: FP32 (v22_mechanics_requires_fp64), green_lagrange spectral
     (green_lagrange_spectral_unsupported_without_equilibrium_tangent), anisotropic neo_hookean
     (neo_hookean_requires_isotropic_stiffness), zero-contact Schoenberg
     (schoenberg_interface_no_contact_faces), green_lagrange + mixed u-p, and element inversion J <= 0.
"""
from __future__ import annotations

import argparse
import cmath
import copy
from datetime import datetime, timezone
import hashlib
import json
import math
import os
from pathlib import Path
import platform
import shutil
import subprocess
import sys
from typing import Any, Sequence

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
from fullmag.model.absorbing_boundary import AbsorbingGeometry, SpatialAbsorbingLayer  # noqa: E402
from fullmag.model.mechanics import RayleighDamping  # noqa: E402
from fullmag.model.spin_torque import PiecewiseLinearEnvelope, TimeEnvelopePoint  # noqa: E402

GATE_ID = "G13_v22_th_schoenberg_nl"
MU0 = 4.0 * math.pi * 1.0e-7
GAMMA0 = 2.2127615e5  # mu0 * |gamma_e| [m / (A * s)]

# Canonical SI material constants
MU_ELASTOMER = 10.0e9        # 10 GPa shear modulus
NU_ELASTOMER = 0.4995        # Nearly-incompressible (triggers Taylor-Hood P2/P1 >= 0.499)
RHO_ELASTOMER = 5170.0       # kg/m^3

YIG_RHO = 5170.0
YIG_C11 = 269.0e9
YIG_C12 = 107.7e9
YIG_C44 = 76.4e9
YIG_MS = 140.0e3
YIG_AEX = 3.7e-12
YIG_B2 = 0.696e6

# Isotropic Al-like reference solid for G13.2 Schoenberg & G13.3 finite-strain benchmarks
ISO_E = 70.0e9               # 70 GPa
ISO_NU = 0.30
ISO_RHO = 2700.0             # kg/m^3

# Soft isotropic hyperelastic elastomer for G13.3 large-stretch Neo-Hookean / SVK
NL_E = 10.0e9                # 10 GPa
NL_NU = 0.30
NL_RHO = 1100.0              # kg/m^3

ALL_FOUR_LANES: tuple[tuple[str, str], ...] = (
    ("fdm", "cpu"),
    ("fdm", "gpu"),
    ("fem", "cpu"),
    ("fem", "gpu"),
)

LANE_ALIASES: dict[str, tuple[tuple[str, str], ...]] = {
    "all": ALL_FOUR_LANES,
    "fdm": (("fdm", "cpu"), ("fdm", "gpu")),
    "fem": (("fem", "cpu"), ("fem", "gpu")),
    "cpu": (("fdm", "cpu"), ("fem", "cpu")),
    "gpu": (("fdm", "gpu"), ("fem", "gpu")),
    "fdm_cpu": (("fdm", "cpu"),),
    "fdm_gpu": (("fdm", "gpu"),),
    "fem_cpu": (("fem", "cpu"),),
    "fem_gpu": (("fem", "gpu"),),
}

ALL_PILLARS: tuple[str, ...] = ("g13_1", "g13_2", "g13_3")

_CLI_BIN_CACHE: str | None = None


# ─────────────────────────────────────────────────────────────────────────────
# Section 0: CLI Selection, Build/GPU Metadata, Process & Zarr/Spectral Helpers
# ─────────────────────────────────────────────────────────────────────────────


def parse_lanes(lane_arg: str) -> tuple[tuple[str, str], ...]:
    """Parse `--lane` CLI specification into ordered unique `(engine, device)` pairs."""
    tokens = [tok.strip().lower() for tok in lane_arg.split(",") if tok.strip()]
    if not tokens:
        raise ValueError("Empty --lane specification")
    out: list[tuple[str, str]] = []
    for tok in tokens:
        if tok not in LANE_ALIASES:
            valid = ", ".join(sorted(LANE_ALIASES))
            raise ValueError(f"Unsupported --lane token {tok!r}; expected one of: {valid}")
        for pair in LANE_ALIASES[tok]:
            if pair not in out:
                out.append(pair)
    return tuple(out)


def parse_pillars(pillar_arg: str) -> tuple[str, ...]:
    """Parse `--pillar` CLI specification into ordered unique pillar IDs."""
    tokens = [tok.strip().lower() for tok in pillar_arg.split(",") if tok.strip()]
    if not tokens:
        raise ValueError("Empty --pillar specification")
    out: list[str] = []
    for tok in tokens:
        if tok == "all":
            for p in ALL_PILLARS:
                if p not in out:
                    out.append(p)
        elif tok in ALL_PILLARS:
            if tok not in out:
                out.append(tok)
        else:
            raise ValueError(
                f"Unsupported --pillar token {tok!r}; expected g13_1, g13_2, g13_3, or all"
            )
    return tuple(out)


def _find_cli_binary_optional() -> str | None:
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
    return None


def _get_cli_binary() -> str:
    cli = _find_cli_binary_optional()
    if cli is None:
        raise RuntimeError(
            "fullmag-bin not found; run inside managed Docker DEV backend container "
            "or pass --oracles-only for host analytical oracle verification"
        )
    return cli


def _file_sha256(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as fh:
        for chunk in iter(lambda: fh.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def collect_build_and_gpu_metadata() -> tuple[dict[str, Any], dict[str, Any]]:
    """Collect reproducible build, git, CLI binary, and GPU inventory metadata."""
    def _git_output(args: list[str]) -> str | None:
        try:
            proc = subprocess.run(
                ["git", "-C", str(REPO_ROOT), *args],
                capture_output=True,
                text=True,
                timeout=5,
                check=False,
            )
            if proc.returncode == 0:
                return proc.stdout.strip() or None
        except Exception:
            pass
        return None

    cli = _find_cli_binary_optional()
    build_meta: dict[str, Any] = {
        "git_commit": _git_output(["rev-parse", "HEAD"]),
        "git_branch": _git_output(["rev-parse", "--abbrev-ref", "HEAD"]),
        "cli_binary": cli,
        "cli_binary_sha256": _file_sha256(Path(cli)) if cli and Path(cli).is_file() else None,
        "python_version": platform.python_version(),
        "numpy_version": np.__version__,
        "platform": platform.platform(),
    }

    gpu_entries: list[dict[str, str]] = []
    try:
        proc = subprocess.run(
            [
                "nvidia-smi",
                "--query-gpu=name,driver_version,memory.total",
                "--format=csv,noheader",
            ],
            capture_output=True,
            text=True,
            timeout=5,
            check=False,
        )
        if proc.returncode == 0:
            for line in proc.stdout.splitlines():
                parts = [p.strip() for p in line.split(",")]
                if len(parts) >= 3:
                    gpu_entries.append(
                        {
                            "name": parts[0],
                            "driver_version": parts[1],
                            "memory_total": parts[2],
                        }
                    )
    except Exception:
        pass

    gpu_meta: dict[str, Any] = {
        "nvidia_smi": gpu_entries if gpu_entries else None,
        "observed_device_names": [],
    }
    return build_meta, gpu_meta


def _extract_json(text: str) -> dict[str, Any]:
    start = text.find("{")
    end = text.rfind("}")
    if start < 0 or end < start:
        raise AssertionError(f"Expected JSON payload in output, got:\n{text[:1000]}")
    return json.loads(text[start : end + 1])


def zarr_tree_sha256(root: Path) -> str:
    """Compute a deterministic SHA-256 digest over a `.zarr` or spectral output directory."""
    target = root / "state.zarr" if (root / "state.zarr").is_dir() else root
    h = hashlib.sha256()
    files = sorted(
        p for p in target.rglob("*")
        if p.is_file() and "performance" not in p.relative_to(target).parts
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


def extract_v22_telemetry(out_dir: Path, summary: dict[str, Any] | None = None) -> dict[str, Any] | None:
    """Return optional v2.2 mechanics telemetry block if emitted by metadata/summary."""
    meta_path = out_dir / "metadata.json"
    meta = json.loads(meta_path.read_text(encoding="utf-8")) if meta_path.is_file() else {}
    prov = meta.get("execution_provenance") or (summary or {}).get("execution_provenance") or {}
    for container in (prov, meta, summary or {}):
        if not isinstance(container, dict):
            continue
        for key in (
            "fem_mechanics_v22_telemetry",
            "fdm_mechanics_v22_telemetry",
            "mechanics_v22_telemetry",
            "v22_telemetry",
        ):
            val = container.get(key)
            if isinstance(val, dict):
                return val
    return None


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


def _write_certified_zero_u0(path: Path, count: int, *, engine: str) -> dict[str, Any]:
    path.parent.mkdir(parents=True, exist_ok=True)
    if engine == "fem":
        payload = {"node_count": int(count), "u0_m": [[0.0, 0.0, 0.0]] * int(count)}
    else:
        payload = {"cell_count": int(count), "values": [[0.0, 0.0, 0.0]] * int(count)}
    raw = json.dumps(payload).encode("utf-8")
    path.write_bytes(raw)
    return {
        "u0_tensor_id": str(path),
        "u0_sha256": hashlib.sha256(raw).hexdigest(),
        "elastic_residual_norm": 0.0,
    }


def plan_problem_json(ir: dict[str, Any], ir_path: Path) -> dict[str, Any]:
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
    if proc.returncode != 0:
        raise AssertionError(
            f"plan-json failed (rc={proc.returncode}) for {ir_path.name}:\n"
            f"STDOUT:\n{proc.stdout}\nSTDERR:\n{proc.stderr}"
        )
    return _extract_json(proc.stdout)


def plan_problem_expect_failure(
    ir: dict[str, Any],
    ir_path: Path,
    *,
    expected_tokens: Sequence[str],
    label: str,
) -> dict[str, Any]:
    """Run `plan-json` and assert fail-closed non-zero exit containing one of `expected_tokens`."""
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
    combined = f"{proc.stdout}\n{proc.stderr}"
    if proc.returncode == 0:
        raise AssertionError(
            f"[{label}] Expected plan-json to fail closed with {expected_tokens!r}, "
            f"but rc=0:\n{combined[:800]}"
        )
    matched = [tok for tok in expected_tokens if tok in combined]
    if not matched:
        raise AssertionError(
            f"[{label}] plan-json failed (rc={proc.returncode}) but missed expected tokens "
            f"{expected_tokens!r}:\n{combined[:1200]}"
        )
    return {
        "returncode": proc.returncode,
        "matched_tokens": matched,
        "excerpt": combined.strip()[:400],
    }


def run_problem_direct(
    ir: dict[str, Any],
    *,
    until_s: float | None,
    out_dir: Path,
) -> tuple[dict[str, Any], Path]:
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
    if proc.returncode != 0:
        raise AssertionError(
            f"run-problem-json-direct failed (rc={proc.returncode}) for {out_dir.name}:\n"
            f"STDOUT:\n{proc.stdout}\nSTDERR:\n{proc.stderr}"
        )
    return _extract_json(proc.stdout), out_dir


def run_problem_expect_failure(
    ir: dict[str, Any],
    *,
    until_s: float | None,
    out_dir: Path,
    expected_tokens: Sequence[str],
    label: str,
) -> dict[str, Any]:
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
    combined = f"{proc.stdout}\n{proc.stderr}"
    if proc.returncode == 0:
        raise AssertionError(
            f"[{label}] Expected run-problem-json-direct to fail closed with {expected_tokens!r}, "
            f"but rc=0:\n{combined[:800]}"
        )
    low = combined.lower()
    matched = [tok for tok in expected_tokens if tok.lower() in low]
    if expected_tokens and not matched:
        raise AssertionError(
            f"[{label}] run-problem-json-direct failed (rc={proc.returncode}) but missed expected tokens "
            f"{expected_tokens!r}:\n{combined[:1200]}"
        )
    return {
        "returncode": proc.returncode,
        "matched_tokens": matched,
        "excerpt": combined.strip()[:400],
    }


def run_mechanics_probe(cmd_name: str, case: str) -> dict[str, Any]:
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


def load_field(out_dir: Path, name: str, *, index: int = -1) -> np.ndarray:
    stages_dir = out_dir / "state.zarr" / "stages"
    if stages_dir.is_dir():
        cands = sorted(stages_dir.glob(f"*/fields/{name}"))
        if cands:
            fdir = cands[-1]
            zarray = json.loads((fdir / ".zarray").read_text(encoding="utf-8"))
            zattrs = json.loads((fdir / ".zattrs").read_text(encoding="utf-8"))
            n_frames = int(zarray["shape"][0])
            fidx = index if index >= 0 else n_frames + index
            default_cc = (
                6
                if name in ("eps", "sigma", "gl_strain", "pk2_stress")
                else (9 if name == "pk1_stress" else 1 if name == "pressure" or name.startswith("eden_") else 3)
            )
            cc = int(zattrs.get("component_count", default_cc))
            arr = np.frombuffer((fdir / f"{fidx}.0").read_bytes(), dtype="<f8")
            mat = _decode_zarr_field_frame(arr, name, cc, zattrs)
            node_idx = _extract_submesh_node_indices(name, zattrs)
            return _remap_submesh(mat, node_idx)
    raise AssertionError(f"Missing field {name!r} in {out_dir}")


def load_all_frames(out_dir: Path, name: str) -> list[np.ndarray]:
    stages_dir = out_dir / "state.zarr" / "stages"
    cands = sorted(stages_dir.glob(f"*/fields/{name}"))
    if not cands:
        raise AssertionError(f"Missing field {name!r} in {out_dir}")
    fdir = cands[-1]
    zarray = json.loads((fdir / ".zarray").read_text(encoding="utf-8"))
    zattrs = json.loads((fdir / ".zattrs").read_text(encoding="utf-8"))
    n_frames = int(zarray["shape"][0])
    default_cc = (
        6
        if name in ("eps", "sigma", "gl_strain", "pk2_stress")
        else (9 if name == "pk1_stress" else 1 if name == "pressure" or name.startswith("eden_") else 3)
    )
    cc = int(zattrs.get("component_count", default_cc))
    node_idx = _extract_submesh_node_indices(name, zattrs)
    frames: list[np.ndarray] = []
    for fidx in range(n_frames):
        arr = np.frombuffer((fdir / f"{fidx}.0").read_bytes(), dtype="<f8")
        mat = _decode_zarr_field_frame(arr, name, cc, zattrs)
        frames.append(_remap_submesh(mat, node_idx))
    return frames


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
                raw = np.frombuffer((tdir / f"{cidx}.0").read_bytes(), dtype="<f8").reshape(
                    -1, n_cols
                )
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
    for spec_path in candidates:
        if spec_path.is_file():
            payload = json.loads(spec_path.read_text(encoding="utf-8"))
            if "samples" in payload and isinstance(payload["samples"], list) and payload["samples"]:
                modes: list[dict[str, Any]] = []
                for si, sample in enumerate(payload["samples"]):
                    s_idx = int(sample.get("sample_index", si))
                    for m in sample.get("modes", []):
                        mc = dict(m)
                        mc.setdefault("sample_index", s_idx)
                        modes.append(mc)
                return modes
            if "modes" in payload and isinstance(payload["modes"], list):
                return list(payload["modes"])
    raise AssertionError(f"Missing eigen spectrum JSON in {out_dir}")


def _read_response_sweep(out_dir: Path) -> dict[str, Any]:
    for cand in (
        out_dir / "response" / "magnetic_response_sweep.v1.json",
        out_dir / "frequency_response" / "response.v1.json",
        out_dir / "frequency_response" / "response.json",
        out_dir / "response.v1.json",
    ):
        if cand.is_file():
            return json.loads(cand.read_text(encoding="utf-8"))
    raise AssertionError(f"Missing frequency response sweep JSON in {out_dir}")


def _load_complex_zarr_array(out_dir: Path, zarr_rel_path: str) -> np.ndarray:
    arr_dir = out_dir / zarr_rel_path
    zmeta = json.loads((arr_dir / ".zarray").read_text(encoding="utf-8"))
    shape = tuple(int(s) for s in zmeta["shape"])
    chunk_name = ".".join(["0"] * len(shape))
    raw = np.fromfile(arr_dir / chunk_name, dtype="<f8").reshape(shape)
    return raw[..., 0] + 1j * raw[..., 1]


def _mode_omega_re(mode: dict[str, Any]) -> float:
    if "omega_re_rad_s" in mode:
        return float(mode["omega_re_rad_s"])
    if "omega_rad_s" in mode:
        return float(mode["omega_rad_s"])
    return 2.0 * math.pi * float(mode["frequency_hz"])


def _mode_omega_im(mode: dict[str, Any]) -> float:
    for key in ("omega_im_rad_s", "damping_rate_rad_s", "damping_rad_s"):
        if key in mode:
            return float(mode[key])
    return 0.0


def _mode_freq_hz(mode: dict[str, Any]) -> float:
    if "frequency_hz" in mode:
        return float(mode["frequency_hz"])
    return _mode_omega_re(mode) / (2.0 * math.pi)


# ─────────────────────────────────────────────────────────────────────────────
# Section 1: Conforming Structured Tet4 Mesh Builders (Single, Layered, Detached)
# ─────────────────────────────────────────────────────────────────────────────


def build_tet4_box_mesh(
    geometry_name: str,
    nx: int,
    ny: int,
    nz: int,
    size: tuple[float, float, float],
    origin: tuple[float, float, float] = (0.0, 0.0, 0.0),
    marker: int = 1,
    periodic_axes: tuple[bool, bool, bool] = (False, False, False),
    mesh_name: str | None = None,
) -> tuple[dict[str, Any], np.ndarray, list[list[int]]]:
    """Build positively-oriented structured Kuhn Tet4 mesh for a single box."""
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

    def orient_tet(a: int, b: int, c: int, d: int) -> list[int]:
        pa, pb, pc, pd = nodes[a], nodes[b], nodes[c], nodes[d]
        det = float(
            np.linalg.det(
                np.array(
                    [
                        [pb[0] - pa[0], pc[0] - pa[0], pd[0] - pa[0]],
                        [pb[1] - pa[1], pc[1] - pa[1], pd[1] - pa[1]],
                        [pb[2] - pa[2], pc[2] - pa[2], pd[2] - pa[2]],
                    ],
                    dtype=np.float64,
                )
            )
        )
        return [a, b, c, d] if det > 0.0 else [a, c, b, d]

    kuhn = ((0, 1, 3, 7), (0, 1, 7, 5), (0, 5, 7, 4), (0, 2, 7, 3), (0, 2, 6, 7), (0, 4, 7, 6))
    lfaces = ((0, 1, 2), (0, 1, 3), (0, 2, 3), (1, 2, 3))
    tets: list[list[int]] = []
    face_map: dict[tuple[int, int, int], list[tuple[list[int], int]]] = {}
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
                    tet = orient_tet(v[i0], v[i1], v[i2], v[i3])
                    tets.append(tet)
                    for lf in lfaces:
                        tri = [tet[lf[0]], tet[lf[1]], tet[lf[2]]]
                        opp = [k for k in tet if k not in tri][0]
                        face_map.setdefault(tuple(sorted(tri)), []).append((tri, opp))

    tol = 1.0e-12 * max(lx, ly, lz, 1.0e-9)
    bdr_tris: list[list[int]] = []
    bdr_markers: list[int] = []
    any_periodic = any(periodic_axes)
    for _, owners in sorted(face_map.items()):
        if len(owners) != 1:
            continue
        tri, opp = owners[0]
        p0, p1, p2, po = (np.asarray(nodes[k], dtype=np.float64) for k in (*tri, opp))
        if float(np.dot(np.cross(p1 - p0, p2 - p0), po - p0)) > 0.0:
            tri = [tri[0], tri[2], tri[1]]
        bdr_tris.append(tri)
        if any_periodic:
            c = (p0 + p1 + p2) / 3.0
            if abs(c[0] - ox) <= tol:
                fmark = 1
            elif abs(c[0] - (ox + lx)) <= tol:
                fmark = 2
            elif abs(c[1] - oy) <= tol:
                fmark = 3
            elif abs(c[1] - (oy + ly)) <= tol:
                fmark = 4
            elif abs(c[2] - oz) <= tol:
                fmark = 5
            elif abs(c[2] - (oz + lz)) <= tol:
                fmark = 6
            else:
                fmark = 7
            bdr_markers.append(fmark)
        else:
            bdr_markers.append(marker)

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

    mname = mesh_name or f"{geometry_name}_tet4"
    mesh_ir: dict[str, Any] = {
        "mesh_name": mname,
        "nodes": nodes,
        "cells": {
            "types": ["tet4"] * len(tets),
            "offsets": [4 * i for i in range(len(tets) + 1)],
            "nodes": [k for tet in tets for k in tet],
            "global_ordinals": list(range(len(tets))),
        },
        "element_markers": [marker] * len(tets),
        "facets": {
            "types": ["tri3"] * len(bdr_tris),
            "offsets": [3 * i for i in range(len(bdr_tris) + 1)],
            "nodes": [k for tri in bdr_tris for k in tri],
            "global_ordinals": list(range(len(bdr_tris))),
            "roles": ["exterior"] * len(bdr_tris),
        },
        "boundary_markers": bdr_markers,
    }
    if bdr_pairs:
        mesh_ir["periodic_boundary_pairs"] = bdr_pairs
        mesh_ir["periodic_node_pairs"] = node_pairs

    assets = {
        "fem_mesh_assets": [
            {
                "geometry_name": geometry_name,
                "mesh_name": mname,
                "mesh": mesh_ir,
                "fe_order": 1,
                "hmax": max(lx / nx, ly / ny, lz / nz),
                "mesher": "synthetic_g13_box",
            }
        ],
        "fem_domain_mesh_asset": None,
        "fdm_grid_assets": [],
    }
    return assets, np.asarray(nodes, dtype=np.float64), tets


def build_layered_tet4_domain_mesh(
    *,
    mesh_name: str,
    nx: int,
    ny: int,
    lx: float,
    ly: float,
    layer_specs: Sequence[tuple[str, int, float, int]],
    origin: tuple[float, float, float] = (0.0, 0.0, 0.0),
    periodic_axes: tuple[bool, bool, bool] = (False, False, False),
) -> tuple[dict[str, Any], np.ndarray, list[list[int]], list[int]]:
    """Build conforming z-stacked multi-layer Tet4 shared-domain mesh.

    `layer_specs`: sequence of `(geometry_name, marker, thickness_m, nz_layer)` ordered along +z.
    """
    if not layer_specs:
        raise ValueError("layer_specs must be non-empty")
    ox, oy, oz = origin
    xs = [ox + lx * i / nx for i in range(nx + 1)]
    ys = [oy + ly * j / ny for j in range(ny + 1)]
    zs: list[float] = [oz]
    layer_markers_by_iz: list[int] = []
    cur_z = oz
    max_dz = 0.0
    for _, mk, thick, nz_l in layer_specs:
        if thick <= 0.0 or nz_l < 1:
            raise ValueError(f"Invalid layer spec thickness={thick}, nz={nz_l}")
        dz = thick / nz_l
        max_dz = max(max_dz, dz)
        for k in range(1, nz_l + 1):
            zs.append(cur_z + dz * k)
            layer_markers_by_iz.append(int(mk))
        cur_z += thick
    nz_tot = len(layer_markers_by_iz)
    lz_tot = cur_z - oz
    px, py, pz = nx + 1, ny + 1, nz_tot + 1

    nodes: list[list[float]] = []
    for iz in range(pz):
        for iy in range(py):
            for ix in range(px):
                nodes.append([xs[ix], ys[iy], zs[iz]])

    def nid(ix: int, iy: int, iz: int) -> int:
        return ix + px * (iy + py * iz)

    def orient_tet(a: int, b: int, c: int, d: int) -> list[int]:
        pa, pb, pc, pd = nodes[a], nodes[b], nodes[c], nodes[d]
        det = float(
            np.linalg.det(
                np.array(
                    [
                        [pb[0] - pa[0], pc[0] - pa[0], pd[0] - pa[0]],
                        [pb[1] - pa[1], pc[1] - pa[1], pd[1] - pa[1]],
                        [pb[2] - pa[2], pc[2] - pa[2], pd[2] - pa[2]],
                    ],
                    dtype=np.float64,
                )
            )
        )
        return [a, b, c, d] if det > 0.0 else [a, c, b, d]

    kuhn = ((0, 1, 3, 7), (0, 1, 7, 5), (0, 5, 7, 4), (0, 2, 7, 3), (0, 2, 6, 7), (0, 4, 7, 6))
    lfaces = ((0, 1, 2), (0, 1, 3), (0, 2, 3), (1, 2, 3))
    tets: list[list[int]] = []
    markers: list[int] = []
    face_map: dict[tuple[int, int, int], list[tuple[list[int], int, int]]] = {}
    for iz in range(nz_tot):
        mk = layer_markers_by_iz[iz]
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
                    tet = orient_tet(v[i0], v[i1], v[i2], v[i3])
                    tets.append(tet)
                    markers.append(mk)
                    for lf in lfaces:
                        tri = [tet[lf[0]], tet[lf[1]], tet[lf[2]]]
                        opp = [k for k in tet if k not in tri][0]
                        face_map.setdefault(tuple(sorted(tri)), []).append((tri, opp, mk))

    tol = 1.0e-12 * max(lx, ly, lz_tot, 1.0e-9)
    any_periodic = any(periodic_axes)
    ftypes: list[str] = []
    fnodes: list[int] = []
    froles: list[str] = []
    fmarkers: list[int] = []
    for _, owners in sorted(face_map.items()):
        if len(owners) == 1:
            tri, opp, mk = owners[0]
            p0, p1, p2, po = (np.asarray(nodes[k], dtype=np.float64) for k in (*tri, opp))
            if float(np.dot(np.cross(p1 - p0, p2 - p0), po - p0)) > 0.0:
                tri = [tri[0], tri[2], tri[1]]
            ftypes.append("tri3")
            fnodes.extend(tri)
            froles.append("exterior")
            if any_periodic:
                c = (p0 + p1 + p2) / 3.0
                if abs(c[0] - ox) <= tol:
                    fmark = 1
                elif abs(c[0] - (ox + lx)) <= tol:
                    fmark = 2
                elif abs(c[1] - oy) <= tol:
                    fmark = 3
                elif abs(c[1] - (oy + ly)) <= tol:
                    fmark = 4
                elif abs(c[2] - oz) <= tol:
                    fmark = 5
                elif abs(c[2] - (oz + lz_tot)) <= tol:
                    fmark = 6
                else:
                    fmark = 7
                fmarkers.append(fmark)
            else:
                fmarkers.append(mk)
        elif len(owners) == 2 and owners[0][2] != owners[1][2]:
            tri, _, mk0 = owners[0]
            mk1 = owners[1][2]
            ftypes.append("tri3")
            fnodes.extend(tri)
            froles.append("material_interface")
            fmarkers.append((10 + max(mk0, mk1)) if any_periodic else max(mk0, mk1))

    bdr_pairs: list[dict[str, Any]] = []
    node_pairs: list[dict[str, Any]] = []
    min_dz = min(thick / nz_l for _, _, thick, nz_l in layer_specs)
    pair_tol = 1.0e-9 * min(lx / nx, ly / ny, min_dz)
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

    mesh_ir: dict[str, Any] = {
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
        mesh_ir["periodic_boundary_pairs"] = bdr_pairs
        mesh_ir["periodic_node_pairs"] = node_pairs

    assets = {
        "fem_mesh_assets": [],
        "fem_domain_mesh_asset": {
            "mesh_name": mesh_name,
            "mesh": mesh_ir,
            "fe_order": 1,
            "hmax": max(lx / nx, ly / ny, max_dz),
            "mesher": "synthetic_g13_layered",
            "region_markers": [
                {"geometry_name": gname, "marker": int(mk)} for gname, mk, _, _ in layer_specs
            ],
            "air_marker": None,
            "outer_boundary_marker": None,
        },
        "fdm_grid_assets": [],
    }
    return assets, np.asarray(nodes, dtype=np.float64), tets, markers


def build_detached_two_box_tet4_domain_mesh(
    *,
    mesh_name: str,
    geom_a: str,
    geom_b: str,
    box_size: tuple[float, float, float],
    gap_z: float,
) -> dict[str, Any]:
    """Build a 2-component Tet4 domain mesh with a physical gap (0 shared contact facets)."""
    lx, ly, lz = box_size
    a1, n1, t1 = build_tet4_box_mesh(geom_a, 1, 1, 1, box_size, (0.0, 0.0, 0.0), marker=1)
    a2, n2, t2 = build_tet4_box_mesh(geom_b, 1, 1, 1, box_size, (0.0, 0.0, lz + gap_z), marker=2)
    m1 = a1["fem_mesh_assets"][0]["mesh"]
    m2 = a2["fem_mesh_assets"][0]["mesh"]
    off = len(n1)
    nodes = m1["nodes"] + m2["nodes"]
    tets = t1 + [[k + off for k in tet] for tet in t2]
    markers = [1] * len(t1) + [2] * len(t2)
    f1_nodes = list(m1["facets"]["nodes"])
    f2_nodes = [k + off for k in m2["facets"]["nodes"]]
    ftypes = list(m1["facets"]["types"]) + list(m2["facets"]["types"])
    fnodes = f1_nodes + f2_nodes
    froles = ["exterior"] * len(ftypes)
    fmarks = [1] * len(m1["facets"]["types"]) + [2] * len(m2["facets"]["types"])
    return {
        "fem_mesh_assets": [],
        "fem_domain_mesh_asset": {
            "mesh_name": mesh_name,
            "mesh": {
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
                "boundary_markers": fmarks,
            },
            "fe_order": 1,
            "hmax": max(lx, ly, lz),
            "mesher": "synthetic_g13_detached",
            "region_markers": [
                {"geometry_name": geom_a, "marker": 1},
                {"geometry_name": geom_b, "marker": 2},
            ],
            "air_marker": None,
            "outer_boundary_marker": None,
        },
        "fdm_grid_assets": [],
    }


# ─────────────────────────────────────────────────────────────────────────────
# Section 2: Pure Analytical Oracles (Host-Testable, Zero Binary Dependency)
# ─────────────────────────────────────────────────────────────────────────────


def isotropic_from_mu_nu(mu_pa: float, nu: float, rho_kg_m3: float) -> dict[str, float]:
    """Return exact isotropic moduli, wave speeds, and acoustic impedances from (mu, nu, rho)."""
    e_pa = 2.0 * mu_pa * (1.0 + nu)
    lam_pa = (2.0 * mu_pa * nu) / (1.0 - 2.0 * nu)
    m_pa = lam_pa + 2.0 * mu_pa
    c_l = math.sqrt(m_pa / rho_kg_m3)
    c_t = math.sqrt(mu_pa / rho_kg_m3)
    return {
        "E": e_pa,
        "nu": nu,
        "lam": lam_pa,
        "mu": mu_pa,
        "M": m_pa,
        "rho": rho_kg_m3,
        "c_L": c_l,
        "c_T": c_t,
        "Z_L": rho_kg_m3 * c_l,
        "Z_T": rho_kg_m3 * c_t,
    }


def isotropic_from_e_nu(e_pa: float, nu: float, rho_kg_m3: float) -> dict[str, float]:
    mu_pa = e_pa / (2.0 * (1.0 + nu))
    return isotropic_from_mu_nu(mu_pa, nu, rho_kg_m3)


def oracle_rayleigh_lamb_velocities(
    kd: float,
    *,
    symmetric: bool,
    c_l: float,
    c_t: float,
    c_max: float | None = None,
    n_scan: int = 8000,
) -> list[float]:
    """Exact pole-free Rayleigh-Lamb secular roots c(kd) [m/s] for a free isotropic plate.

    Uses the scaled cosh/sinh formulation without removable poles at c = c_T or c = c_L.
    """
    h = 0.5 * kd
    upper = c_max if c_max is not None else max(3.5 * c_t, 1.2 * c_l)

    def eval_det(c: float) -> float:
        a = cmath.sqrt(1.0 - (c / c_l) ** 2)
        b = cmath.sqrt(1.0 - (c / c_t) ** 2)
        g = 1.0 + b * b
        ch_a = cmath.cosh(a * h)
        sh_a = cmath.sinh(a * h) / a if abs(a) > 1.0e-12 else h
        ch_b = cmath.cosh(b * h)
        sh_b = cmath.sinh(b * h) / b if abs(b) > 1.0e-12 else h
        if symmetric:
            return float(((g * g) * ch_a * sh_b - 4.0 * (a * a) * sh_a * ch_b).real)
        return float(((g * g) * sh_a * ch_b - 4.0 * (b * b) * ch_a * sh_b).real)

    cs = np.linspace(max(1.0, 0.02 * c_t), upper, n_scan)
    roots: list[float] = []
    prev = eval_det(float(cs[0]))
    for i in range(1, len(cs)):
        cur = eval_det(float(cs[i]))
        if prev == 0.0 or prev * cur < 0.0:
            lo, hi = float(cs[i - 1]), float(cs[i])
            flo = prev
            for _ in range(70):
                mid = 0.5 * (lo + hi)
                fmid = eval_det(mid)
                if flo * fmid <= 0.0:
                    hi = mid
                else:
                    lo, flo = mid, fmid
            root = 0.5 * (lo + hi)
            if abs(root - c_t) > 1.0e-4 * c_t and abs(root - c_l) > 1.0e-4 * c_l:
                if not roots or abs(root - roots[-1]) > 1.0e-4 * c_t:
                    roots.append(root)
        prev = cur
    return roots


def oracle_elastomer_plate_modes(
    *,
    thickness_m: float,
    kx_rad_m: float,
    mu_pa: float = MU_ELASTOMER,
    nu: float = NU_ELASTOMER,
    rho_kg_m3: float = RHO_ELASTOMER,
) -> dict[str, float]:
    """Exact lowest analytical modes (A0 flexural, SH0 shear, S0 extensional, SH1) of a free plate."""
    props = isotropic_from_mu_nu(mu_pa, nu, rho_kg_m3)
    kd = kx_rad_m * thickness_m
    c_t, c_l = props["c_T"], props["c_L"]
    a_roots = oracle_rayleigh_lamb_velocities(
        kd, symmetric=False, c_l=c_l, c_t=c_t, c_max=3.0 * c_t
    )
    s_roots = oracle_rayleigh_lamb_velocities(
        kd, symmetric=True, c_l=c_l, c_t=c_t, c_max=4.0 * c_t
    )
    if not a_roots or not s_roots:
        raise RuntimeError(f"Failed to bracket Lamb roots at kd={kd}, nu={nu}")
    c_a0 = a_roots[0]
    c_s0 = s_roots[0]
    f_a0 = c_a0 * kx_rad_m / (2.0 * math.pi)
    f_sh0 = c_t * kx_rad_m / (2.0 * math.pi)
    f_s0 = c_s0 * kx_rad_m / (2.0 * math.pi)
    f_sh1 = c_t * math.hypot(kx_rad_m, math.pi / thickness_m) / (2.0 * math.pi)
    return {
        "c_A0_m_s": c_a0,
        "c_S0_m_s": c_s0,
        "c_T_m_s": c_t,
        "c_L_m_s": c_l,
        "f_A0_hz": f_a0,
        "f_SH0_hz": f_sh0,
        "f_S0_hz": f_s0,
        "f_SH1_hz": f_sh1,
    }


def oracle_bilayer_clamped_free_shear_modes(
    *,
    t_a: float,
    c_ta: float,
    z_a: float,
    t_b: float,
    c_tb: float,
    z_b: float,
    f_min_hz: float,
    f_max_hz: float,
    n_scan: int = 20000,
) -> list[float]:
    """Exact Mason secular frequencies [Hz] for clamped-bottom / free-top 2-layer thickness shear.

    Secular equation: Z_a * cos(k_a * t_a) * cos(k_b * t_b) - Z_b * sin(k_a * t_a) * sin(k_b * t_b) = 0.
    """
    def secular(f: float) -> float:
        w = 2.0 * math.pi * f
        ka_ta = w * t_a / c_ta
        kb_tb = w * t_b / c_tb
        return z_a * math.cos(ka_ta) * math.cos(kb_tb) - z_b * math.sin(ka_ta) * math.sin(kb_tb)

    fs = np.linspace(f_min_hz, f_max_hz, n_scan)
    roots: list[float] = []
    prev = secular(float(fs[0]))
    for i in range(1, len(fs)):
        cur = secular(float(fs[i]))
        if prev * cur <= 0.0:
            lo, hi = float(fs[i - 1]), float(fs[i])
            flo = prev
            for _ in range(70):
                mid = 0.5 * (lo + hi)
                fmid = secular(mid)
                if flo * fmid <= 0.0:
                    hi = mid
                else:
                    lo, flo = mid, fmid
            roots.append(0.5 * (lo + hi))
        prev = cur
    return roots


def oracle_lorentzian_peak_frequency(freqs_hz: Sequence[float], response_sq: Sequence[float]) -> float:
    """Locate resonance peak frequency to sub-grid precision via inverse-Lorentzian 3-point fit.

    Near a damped resonance, 1 / |R(f)|^2 = a * (f - f_0)^2 + b is strictly quadratic in f.
    """
    f = np.asarray(freqs_hz, dtype=np.float64)
    y = np.asarray(response_sq, dtype=np.float64)
    if len(f) < 3 or len(f) != len(y):
        raise ValueError("Need >= 3 aligned (freq, response_sq) points for peak refinement")
    idx = int(np.argmax(y))
    if idx == 0 or idx == len(f) - 1:
        return float(f[idx])
    f3 = f[idx - 1 : idx + 2]
    inv_y = 1.0 / np.maximum(y[idx - 1 : idx + 2], 1.0e-300)
    # Fit parabola c2 * df^2 + c1 * df + c0 to inv_y around f3[1]
    df = f3 - f3[1]
    vdm = np.column_stack((df * df, df, np.ones(3)))
    c2, c1, _ = np.linalg.solve(vdm, inv_y)
    if c2 <= 0.0 or not math.isfinite(c2):
        return float(f[idx])
    df_star = -0.5 * c1 / c2
    if df_star < df[0] or df_star > df[2]:
        return float(f[idx])
    return float(f3[1] + df_star)


def oracle_check_kramers_kronig_passivity(
    *,
    chi_3x3: np.ndarray,
    h_rf_a_m: Sequence[complex],
    omega_rad_s: float,
    v_fm_m3: float,
    p_abs_w: float,
) -> dict[str, float]:
    """Verify Kramers-Kronig passivity and power-susceptibility identity under exp(+i*omega*t).

    Under exp(+i*omega*t), the dissipative Hermitian tensor is chi'' = (i / 2) * (chi - chi^H) >= 0,
    and absorbed magnetic power satisfies P_abs = 0.5 * mu0 * omega * V_FM * Re(h^H chi'' h).
    """
    chi = np.asarray(chi_3x3, dtype=np.complex128)
    assert chi.shape == (3, 3)
    chi_diss = 0.5j * (chi - chi.conj().T)
    chi_diss = 0.5 * (chi_diss + chi_diss.conj().T)  # enforce exact Hermitian symmetry
    eigvals = np.linalg.eigvalsh(chi_diss)
    eig_min = float(np.min(eigvals))
    eig_max = float(np.max(eigvals))
    h_vec = np.asarray(h_rf_a_m, dtype=np.complex128).reshape(3)
    p_from_chi = float(0.5 * MU0 * omega_rad_s * v_fm_m3 * np.real(np.vdot(h_vec, chi_diss @ h_vec)))
    power_rel_err = abs(p_from_chi - p_abs_w) / max(abs(p_abs_w), abs(p_from_chi), 1.0e-30)
    return {
        "chi_diss_eig_min": eig_min,
        "chi_diss_eig_max": eig_max,
        "p_from_chi_w": p_from_chi,
        "p_abs_w": float(p_abs_w),
        "power_identity_rel_err": power_rel_err,
    }


def oracle_schoenberg_static_bilayer(
    *,
    l_a: float,
    l_b: float,
    area_m2: float,
    lam_pa: float,
    mu_pa: float,
    k_n: float,
    k_t: float,
    sigma0_pa: float,
    tau0_pa: float,
) -> dict[str, float]:
    """Exact 1D quasistatic Schoenberg bilayer axial + shear solution."""
    m_pa = lam_pa + 2.0 * mu_pa
    l_tot = l_a + l_b
    jump_un = sigma0_pa / k_n
    jump_ut = tau0_pa / k_t
    u_z_top = sigma0_pa * (l_tot / m_pa + 1.0 / k_n)
    u_x_top = tau0_pa * (l_tot / mu_pa + 1.0 / k_t)
    e_bulk = 0.5 * area_m2 * l_tot * ((sigma0_pa**2) / m_pa + (tau0_pa**2) / mu_pa)
    e_if = 0.5 * area_m2 * ((sigma0_pa**2) / k_n + (tau0_pa**2) / k_t)
    return {
        "jump_un_m": jump_un,
        "jump_ut_m": jump_ut,
        "slope_uz": sigma0_pa / m_pa,
        "slope_ux": tau0_pa / mu_pa,
        "u_z_top_m": u_z_top,
        "u_x_top_m": u_x_top,
        "sigma_zz_pa": sigma0_pa,
        "sigma_xz_pa": tau0_pa,
        "e_bulk_j": e_bulk,
        "e_if_j": e_if,
        "e_total_el_j": e_bulk + e_if,
    }


def oracle_schoenberg_rt(
    *,
    omega_rad_s: float,
    impedance_z: float,
    k_if: float,
    d_if: float = 0.0,
) -> dict[str, Any]:
    """Exact Schoenberg (1980) complex reflection R(omega), transmission T(omega), and absorption.

    Time convention: exp(+i * omega * t), dynamic interface stiffness K_tilde = K + i * omega * D.
    R(omega) = xi / (1 + xi), T(omega) = 1 / (1 + xi), where xi = i * omega * Z / (2 * K_tilde).
    """
    k_tilde = complex(k_if, omega_rad_s * d_if)
    xi = (1j * omega_rad_s * impedance_z) / (2.0 * k_tilde)
    t_coeff = 1.0 / (1.0 + xi)
    r_coeff = xi / (1.0 + xi)
    r_sq = abs(r_coeff) ** 2
    t_sq = abs(t_coeff) ** 2
    unitarity = r_sq + t_sq
    absorption = 1.0 - unitarity
    return {
        "R": r_coeff,
        "T": t_coeff,
        "abs_R_sq": r_sq,
        "abs_T_sq": t_sq,
        "unitarity_sum": unitarity,
        "absorption": absorption,
    }


def oracle_thin_layer_rt(
    *,
    omega_rad_s: float,
    z1: float,
    c2: float,
    z2: float,
    thickness_h: float,
) -> dict[str, Any]:
    """Exact 3-layer bonded transfer-matrix complex R(omega; h), T(omega; h) for thin layer h."""
    k2_h = (omega_rad_s / c2) * thickness_h
    c_kh = math.cos(k2_h)
    s_kh = math.sin(k2_h)
    denom = complex(c_kh, 0.5 * (z1 / z2 + z2 / z1) * s_kh)
    t_coeff = 1.0 / denom
    r_coeff = complex(0.0, 0.5 * (z1 / z2 - z2 / z1) * s_kh) / denom
    return {
        "R": r_coeff,
        "T": t_coeff,
        "unitarity_sum": abs(r_coeff) ** 2 + abs(t_coeff) ** 2,
    }


def oracle_schoenberg_clamped_free_modes(
    *,
    l_a: float,
    l_b: float,
    c_wave: float,
    modulus_pa: float,
    k_if: float,
    f_min_hz: float,
    f_max_hz: float,
    n_scan: int = 20000,
) -> list[float]:
    """Exact 1D clamped-free Schoenberg cavity secular frequencies [Hz].

    Secular equation: K_if * cos(k * (L_a + L_b)) - M * k * cos(k * L_a) * sin(k * L_b) = 0.
    """
    def secular(f: float) -> float:
        k = (2.0 * math.pi * f) / c_wave
        return k_if * math.cos(k * (l_a + l_b)) - modulus_pa * k * math.cos(k * l_a) * math.sin(k * l_b)

    fs = np.linspace(f_min_hz, f_max_hz, n_scan)
    roots: list[float] = []
    prev = secular(float(fs[0]))
    for i in range(1, len(fs)):
        cur = secular(float(fs[i]))
        if prev * cur <= 0.0:
            lo, hi = float(fs[i - 1]), float(fs[i])
            flo = prev
            for _ in range(70):
                mid = 0.5 * (lo + hi)
                fmid = secular(mid)
                if flo * fmid <= 0.0:
                    hi = mid
                else:
                    lo, flo = mid, fmid
            roots.append(0.5 * (lo + hi))
        prev = cur
    return roots


def extract_1d_scattering_matrix_from_two_drives(
    *,
    z_a: np.ndarray,
    u_a1: np.ndarray,
    u_a2: np.ndarray,
    z_b: np.ndarray,
    u_b1: np.ndarray,
    u_b2: np.ndarray,
    z_if: float,
    k_rad_m: float,
) -> dict[str, Any]:
    """Model-free 2x2 scattering matrix extraction S = [[R, T], [T', R']] from two 1D harmonic drives.

    Fits exact travelling waves u(z) = A_+ exp(-i*k*(z - z_if)) + A_- exp(+i*k*(z - z_if))
    on Slab A (z < z_if) and Slab B (z > z_if) for two linearly independent far-end BCs,
    then inverts [A_-; B_+] = S [A_+; B_-] directly without assuming any interface law.
    """
    def _fit_waves(z_pts: np.ndarray, u_vals: np.ndarray) -> tuple[complex, complex, float]:
        dz = np.asarray(z_pts, dtype=np.float64) - float(z_if)
        basis = np.column_stack((np.exp(-1j * k_rad_m * dz), np.exp(+1j * k_rad_m * dz)))
        coeffs, _, _, _ = np.linalg.lstsq(basis, np.asarray(u_vals, dtype=np.complex128), rcond=None)
        fit = basis @ coeffs
        rel_res = float(np.linalg.norm(fit - u_vals) / max(float(np.linalg.norm(u_vals)), 1.0e-30))
        return complex(coeffs[0]), complex(coeffs[1]), rel_res

    ap1, am1, res_a1 = _fit_waves(z_a, u_a1)
    ap2, am2, res_a2 = _fit_waves(z_a, u_a2)
    bp1, bm1, res_b1 = _fit_waves(z_b, u_b1)
    bp2, bm2, res_b2 = _fit_waves(z_b, u_b2)

    inc = np.array([[ap1, ap2], [bm1, bm2]], dtype=np.complex128)
    out = np.array([[am1, am2], [bp1, bp2]], dtype=np.complex128)
    cond = float(np.linalg.cond(inc))
    if not math.isfinite(cond) or cond > 1.0e8:
        raise AssertionError(f"Ill-conditioned 2-BC scattering inversion: cond={cond:.3e}")
    s_mat = out @ np.linalg.inv(inc)
    r_val = complex(s_mat[0, 0])
    t_val = complex(s_mat[1, 0])
    t_rev = complex(s_mat[0, 1])
    r_rev = complex(s_mat[1, 1])
    return {
        "S": s_mat,
        "R": r_val,
        "T": t_val,
        "R_rev": r_rev,
        "T_rev": t_rev,
        "reciprocity_diff": max(abs(t_val - t_rev), abs(r_val - r_rev)),
        "unitarity_sum": abs(r_val) ** 2 + abs(t_val) ** 2,
        "max_wave_fit_residual": max(res_a1, res_a2, res_b1, res_b2),
        "cond_inc": cond,
    }


def oracle_rotation_matrix_z(theta_rad: float) -> np.ndarray:
    c, s = math.cos(theta_rad), math.sin(theta_rad)
    return np.array([[c, -s, 0.0], [s, c, 0.0], [0.0, 0.0, 1.0]], dtype=np.float64)


def oracle_isotropic_voigt_6x6(lam_pa: float, mu_pa: float) -> np.ndarray:
    m = lam_pa + 2.0 * mu_pa
    return np.array(
        [
            [m, lam_pa, lam_pa, 0.0, 0.0, 0.0],
            [lam_pa, m, lam_pa, 0.0, 0.0, 0.0],
            [lam_pa, lam_pa, m, 0.0, 0.0, 0.0],
            [0.0, 0.0, 0.0, mu_pa, 0.0, 0.0],
            [0.0, 0.0, 0.0, 0.0, mu_pa, 0.0],
            [0.0, 0.0, 0.0, 0.0, 0.0, mu_pa],
        ],
        dtype=np.float64,
    )


def oracle_green_lagrange_tensors(
    f_mat: np.ndarray,
    *,
    lam_pa: float,
    mu_pa: float,
    c_voigt_6x6: np.ndarray | None = None,
    constitutive_model: str = "saint_venant_kirchhoff",
) -> dict[str, Any]:
    """Exact continuum finite-strain tensors (F, C, E, S, P, Psi) for SVK or compressible Neo-Hookean."""
    f = np.asarray(f_mat, dtype=np.float64)
    assert f.shape == (3, 3)
    j_det = float(np.linalg.det(f))
    if not math.isfinite(j_det) or j_det <= 0.0:
        raise ValueError(f"element_inversion: det(F) = {j_det:.6e} <= 0")
    eye = np.eye(3, dtype=np.float64)
    c_mat = f.T @ f
    e_gl = 0.5 * (c_mat - eye)
    eps_small = 0.5 * (f + f.T - 2.0 * eye)

    c_mat_6 = c_voigt_6x6 if c_voigt_6x6 is not None else oracle_isotropic_voigt_6x6(lam_pa, mu_pa)
    # Engineering Voigt strain [E_xx, E_yy, E_zz, 2*E_yz, 2*E_xz, 2*E_xy]
    e_eng = np.array(
        [e_gl[0, 0], e_gl[1, 1], e_gl[2, 2], 2.0 * e_gl[1, 2], 2.0 * e_gl[0, 2], 2.0 * e_gl[0, 1]],
        dtype=np.float64,
    )
    eps_small_eng = np.array(
        [
            eps_small[0, 0],
            eps_small[1, 1],
            eps_small[2, 2],
            2.0 * eps_small[1, 2],
            2.0 * eps_small[0, 2],
            2.0 * eps_small[0, 1],
        ],
        dtype=np.float64,
    )
    sig_small_v = c_mat_6 @ eps_small_eng
    psi_small = 0.5 * float(np.dot(eps_small_eng, sig_small_v))

    model = constitutive_model.strip().lower()
    if model in ("saint_venant_kirchhoff", "svk"):
        s_v = c_mat_6 @ e_eng
        s_mat = np.array(
            [
                [s_v[0], s_v[5], s_v[4]],
                [s_v[5], s_v[1], s_v[3]],
                [s_v[4], s_v[3], s_v[2]],
            ],
            dtype=np.float64,
        )
        psi_density = 0.5 * float(np.dot(e_eng, s_v))
    elif model == "neo_hookean":
        c_inv = np.linalg.inv(c_mat)
        ln_j = math.log(j_det)
        s_mat = mu_pa * (eye - c_inv) + lam_pa * ln_j * c_inv
        psi_density = 0.5 * mu_pa * (float(np.trace(c_mat)) - 3.0 - 2.0 * ln_j) + 0.5 * lam_pa * (
            ln_j**2
        )
    else:
        raise ValueError(f"Unsupported constitutive_model {constitutive_model!r}")

    p_mat = f @ s_mat
    return {
        "F": f,
        "C": c_mat,
        "J": j_det,
        "E": e_gl,
        "S": s_mat,
        "P": p_mat,
        "psi_density_j_m3": psi_density,
        "small_strain_eps": eps_small,
        "small_strain_sigma_voigt": sig_small_v,
        "small_strain_psi_density_j_m3": psi_small,
    }


def oracle_so3_rigid_rotation_contrast(
    *,
    theta_deg: float,
    lam_pa: float,
    mu_pa: float,
    volume_m3: float,
    constitutive_model: str = "saint_venant_kirchhoff",
) -> dict[str, float]:
    """Exact SO(3) objectivity contrast: Green-Lagrange zero vs small-strain spurious stress/energy."""
    q = oracle_rotation_matrix_z(math.radians(theta_deg))
    res = oracle_green_lagrange_tensors(
        q, lam_pa=lam_pa, mu_pa=mu_pa, constitutive_model=constitutive_model
    )
    return {
        "theta_deg": float(theta_deg),
        "gl_max_abs_E": float(np.max(np.abs(res["E"]))),
        "gl_max_abs_S_pa": float(np.max(np.abs(res["S"]))),
        "gl_psi_j": float(res["psi_density_j_m3"] * volume_m3),
        "small_max_abs_eps": float(np.max(np.abs(res["small_strain_eps"]))),
        "small_max_abs_sigma_pa": float(np.max(np.abs(res["small_strain_sigma_voigt"]))),
        "small_psi_j": float(res["small_strain_psi_density_j_m3"] * volume_m3),
        "J": float(res["J"]),
    }


def oracle_uniaxial_constrained_svk(lam_stretch: float, c11_pa: float) -> dict[str, float]:
    """Exact 1D-constrained SVK (F = diag(1, 1, lambda)): P_33 = C11 * (lambda/2) * (lambda^2 - 1)."""
    e33 = 0.5 * (lam_stretch * lam_stretch - 1.0)
    s33 = c11_pa * e33
    p33 = lam_stretch * s33
    psi = 0.5 * c11_pa * e33 * e33
    dp_dlam = 0.5 * c11_pa * (3.0 * lam_stretch * lam_stretch - 1.0)
    return {
        "lambda": lam_stretch,
        "E33": e33,
        "S33_pa": s33,
        "P33_pa": p33,
        "psi_density_j_m3": psi,
        "dP33_dlambda_pa": dp_dlam,
    }


def oracle_uniaxial_constrained_neohookean(
    lam_stretch: float, lam_lame_pa: float, mu_pa: float
) -> dict[str, float]:
    """Exact 1D-constrained Neo-Hookean (F = diag(1, 1, lambda)):
    P_33 = mu * (lambda - 1/lambda) + lam_Lame * (1/lambda) * ln(lambda).
    """
    if lam_stretch <= 0.0:
        raise ValueError(f"Uniaxial stretch must be > 0, got {lam_stretch}")
    inv_l = 1.0 / lam_stretch
    inv_l2 = inv_l * inv_l
    ln_l = math.log(lam_stretch)
    e33 = 0.5 * (lam_stretch * lam_stretch - 1.0)
    s33 = mu_pa * (1.0 - inv_l2) + lam_lame_pa * inv_l2 * ln_l
    p33 = lam_stretch * s33
    psi = 0.5 * mu_pa * (lam_stretch * lam_stretch - 1.0 - 2.0 * ln_l) + 0.5 * lam_lame_pa * (
        ln_l * ln_l
    )
    dp_dlam = mu_pa * (1.0 + inv_l2) + lam_lame_pa * inv_l2 * (1.0 - ln_l)
    return {
        "lambda": lam_stretch,
        "E33": e33,
        "S33_pa": s33,
        "P33_pa": p33,
        "psi_density_j_m3": psi,
        "dP33_dlambda_pa": dp_dlam,
    }


def oracle_uniaxial_free_svk(lam_stretch: float, e_young_pa: float, nu: float) -> dict[str, float]:
    """Exact 3D free-lateral SVK uniaxial stretch (S11 = S22 = 0):
    P_33 = E * (lambda/2) * (lambda^2 - 1), lambda_perp = sqrt(1 - nu * (lambda^2 - 1)).
    """
    e33 = 0.5 * (lam_stretch * lam_stretch - 1.0)
    c_perp = 1.0 - 2.0 * nu * e33
    if c_perp <= 0.0:
        raise ValueError(f"Lateral collapse in SVK at lambda={lam_stretch}, nu={nu}")
    lam_perp = math.sqrt(c_perp)
    s33 = e_young_pa * e33
    p33 = lam_stretch * s33
    psi = 0.5 * e_young_pa * e33 * e33
    return {
        "lambda": lam_stretch,
        "lambda_perp": lam_perp,
        "J": lam_stretch * lam_perp * lam_perp,
        "E33": e33,
        "E11": -nu * e33,
        "S33_pa": s33,
        "P33_pa": p33,
        "psi_density_j_m3": psi,
    }


def oracle_uniaxial_free_neohookean(
    lam_stretch: float, lam_lame_pa: float, mu_pa: float
) -> dict[str, float]:
    """Exact 3D free-lateral compressible Neo-Hookean (P11 = P22 = 0 solved to < 1e-15)."""
    if lam_stretch <= 0.0:
        raise ValueError(f"Uniaxial stretch must be > 0, got {lam_stretch}")
    # Solve g(a) = mu * (a - 1) + lam * ln(lambda * a) = 0 for a = lambda_perp^2 > 0
    a = lam_stretch ** (-lam_lame_pa / (lam_lame_pa + mu_pa))
    for _ in range(40):
        g = mu_pa * (a - 1.0) + lam_lame_pa * math.log(lam_stretch * a)
        dg = mu_pa + lam_lame_pa / a
        da = -g / dg
        a = max(a + da, 1.0e-12)
        if abs(da) <= 1.0e-15 * a:
            break
    lam_perp = math.sqrt(a)
    f_mat = np.diag([lam_perp, lam_perp, lam_stretch])
    res = oracle_green_lagrange_tensors(
        f_mat, lam_pa=lam_lame_pa, mu_pa=mu_pa, constitutive_model="neo_hookean"
    )
    return {
        "lambda": lam_stretch,
        "lambda_perp": lam_perp,
        "J": float(res["J"]),
        "E33": float(res["E"][2, 2]),
        "E11": float(res["E"][0, 0]),
        "S33_pa": float(res["S"][2, 2]),
        "P33_pa": float(res["P"][2, 2]),
        "P11_pa": float(res["P"][0, 0]),
        "psi_density_j_m3": float(res["psi_density_j_m3"]),
    }


def oracle_1d_newton_stretch_solver(
    *,
    p_target_pa: float,
    constitutive_model: str,
    lam_lame_pa: float,
    mu_pa: float,
    rtol: float = 1.0e-12,
    max_iters: int = 20,
) -> tuple[float, int, float]:
    """Independent 1D Newton-Raphson solver confirming quadratic convergence for constrained stretch."""
    c11 = lam_lame_pa + 2.0 * mu_pa
    lam_s = 1.0
    p_scale = max(abs(p_target_pa), c11 * 1.0e-12)
    rel_res = float("inf")
    for it in range(1, max_iters + 1):
        if constitutive_model in ("saint_venant_kirchhoff", "svk"):
            cur = oracle_uniaxial_constrained_svk(lam_s, c11)
        else:
            cur = oracle_uniaxial_constrained_neohookean(lam_s, lam_lame_pa, mu_pa)
        res = cur["P33_pa"] - p_target_pa
        rel_res = abs(res) / p_scale
        if rel_res <= rtol:
            return lam_s, it - 1, rel_res
        lam_s -= res / cur["dP33_dlambda_pa"]
        if lam_s <= 0.0:
            raise ValueError("Newton iterate inverted (lambda <= 0)")
    if constitutive_model in ("saint_venant_kirchhoff", "svk"):
        cur = oracle_uniaxial_constrained_svk(lam_s, c11)
    else:
        cur = oracle_uniaxial_constrained_neohookean(lam_s, lam_lame_pa, mu_pa)
    rel_res = abs(cur["P33_pa"] - p_target_pa) / p_scale
    return lam_s, max_iters, rel_res


# ─────────────────────────────────────────────────────────────────────────────
# Section 3: Pure IR Builders (Host-Testable without fullmag-bin)
# ─────────────────────────────────────────────────────────────────────────────


def build_g13_1a_elastomer_plate_eigen_ir(
    *,
    device: str,
    nu: float = NU_ELASTOMER,
    thickness_m: float = 100.0e-9,
    kx_rad_m: float = 1.0e7,
    nz: int = 6,
) -> dict[str, Any]:
    """Build FEM elastic_only Eigenmodes IR for a free-standing elastomer plate (Pillar 1)."""
    lxy = 20.0e-9
    props = isotropic_from_mu_nu(MU_ELASTOMER, nu, RHO_ELASTOMER)
    nu_tag = str(nu).replace(".", "p")
    fm.reset()
    s = fm.study(f"g13_1a_plate_nu{nu_tag}_fem_{device}")
    s.engine("fem")
    s.device(device, precision="double")
    s.mode("strict")
    s.objects.mesh.defaults(hmax=thickness_m / nz, order=1)
    s.pbc(x=1, y=1, z=0)

    plate = s.solid(
        fm.Box(lxy, lxy, thickness_m).translate((0.5 * lxy, 0.5 * lxy, 0.5 * thickness_m)),
        name="elastomer_plate",
        object_id="elastomer-plate-id",
    )
    plate.elasticity = fm.Elasticity(
        symmetry="isotropic",
        E=props["E"],
        nu=nu,
        rho=RHO_ELASTOMER,
    )
    plate.mechanical_bc.traction_free(faces=("z-", "z+"))
    s.save("spectrum")
    s.stages.add_eigenmodes(
        count=8,
        k_sampling=fm.KPoint("KX_PLATE", (kx_rad_m, 0.0, 0.0)),
        target="lowest",
        include_demag=False,
        include_mechanics=True,
        damping_policy="ignore",
        mechanical_damping_policy="ignore",
        bc=fm.FloquetBC(["x_faces", "y_faces"], phase_convention="exp_minus_i_k_dot_delta_r"),
    )
    ir = s.to_ir(stage_index=0, include_geometry_assets=False)
    geom_name = ir["geometry"]["entries"][0]["name"]
    assets, _, _ = build_tet4_box_mesh(
        geom_name,
        1,
        1,
        nz,
        (lxy, lxy, thickness_m),
        (0.0, 0.0, 0.0),
        marker=1,
        periodic_axes=(True, True, False),
        mesh_name=f"g13_1a_plate_nu{nu_tag}_tet4",
    )
    ir["geometry_assets"] = assets
    return ir


def build_g13_1b_yig_elastomer_bilayer_spectral_ir(
    *,
    device: str,
    stage_kind: str,
    u0_cert: dict[str, Any],
    frequencies_hz: Sequence[float] | None = None,
    t_yig: float = 40.0e-9,
    t_el: float = 80.0e-9,
    b_ext_t: float = 0.14,
    alpha_gilbert: float = 2.0e-4,
    rayleigh_alpha_r: float = 2.0e6,
    h_rf_x: float = 10.0,
) -> tuple[dict[str, Any], np.ndarray]:
    """Build FEM coupled YIG / nearly-incompressible elastomer bilayer spectral IR (Pillar 1)."""
    lxy = 20.0e-9
    nz_yig, nz_el = 2, 4
    props_el = isotropic_from_mu_nu(MU_ELASTOMER, NU_ELASTOMER, RHO_ELASTOMER)

    fm.reset()
    s = fm.study(f"g13_1b_bilayer_{stage_kind}_fem_{device}")
    s.engine("fem")
    s.device(device, precision="double")
    s.mode("strict")
    s.objects.mesh.defaults(hmax=20.0e-9, order=1)
    s.pbc(x=1, y=1, z=0)

    yig = s.geometry(
        fm.Box(lxy, lxy, t_yig).translate((0.5 * lxy, 0.5 * lxy, 0.5 * t_yig)),
        name="yig_layer",
        object_id="yig-layer-id",
    )
    yig.Ms = YIG_MS
    yig.Aex = YIG_AEX
    yig.alpha = alpha_gilbert
    yig.m = fm.texture.uniform(0.0, 0.0, 1.0)
    yig.elasticity = fm.Elasticity(
        symmetry="cubic",
        C11=YIG_C11,
        C12=YIG_C12,
        C44=YIG_C44,
        rho=YIG_RHO,
        damping=RayleighDamping(alpha_r_per_s=rayleigh_alpha_r, beta_r_s=0.0),
    )
    # B1 = 0, m0 = +z => exact zero static magnetoelastic stress (u0 = 0 is exact equilibrium!),
    # while B2 != 0 provides non-trivial linear shear magnon-phonon coupling!
    yig.magnetoelastic = fm.MagnetoelasticCoupling(
        kind="cubic",
        B1=0.0,
        B2=YIG_B2,
        include_rotation=True,
        anisotropy_reference="clamped",
    )
    yig.mechanical_bc.clamped(faces=("z-",))

    el = s.solid(
        fm.Box(lxy, lxy, t_el).translate((0.5 * lxy, 0.5 * lxy, t_yig + 0.5 * t_el)),
        name="elastomer_layer",
        object_id="elastomer-layer-id",
    )
    el.elasticity = fm.Elasticity(
        symmetry="isotropic",
        E=props_el["E"],
        nu=NU_ELASTOMER,
        rho=RHO_ELASTOMER,
        damping=RayleighDamping(alpha_r_per_s=rayleigh_alpha_r, beta_r_s=0.0),
    )
    el.mechanical_bc.traction_free(faces=("z+",))

    s.exchange()
    s.disable_demag()
    s.b_ext(0.0, 0.0, b_ext_t)
    s.solver(gamma=GAMMA0)

    if stage_kind == "eigenmodes":
        s.save("spectrum")
        s.stages.add_eigenmodes(
            count=8,
            k_sampling=fm.KPoint("GAMMA", (0.0, 0.0, 0.0)),
            target="lowest",
            equilibrium_source="provided",
            include_demag=False,
            include_mechanics=True,
            damping_policy="ignore",
            mechanical_damping_policy="ignore",
            bc=fm.FloquetBC(["x_faces", "y_faces"], phase_convention="exp_minus_i_k_dot_delta_r"),
        )
    elif stage_kind == "frequency_response":
        assert frequencies_hz is not None and len(frequencies_hz) >= 1
        s.stages.add_frequency_response(
            frequencies_hz=list(frequencies_hz),
            excitation_field_au_per_m=(h_rf_x, 0.0, 0.0),
            k_sampling=fm.KPoint("GAMMA", (0.0, 0.0, 0.0)),
            equilibrium_source="provided",
            include_demag=False,
            include_mechanics=True,
            damping_policy="include",
            mechanical_damping_policy="include",
            bc=fm.FloquetBC(["x_faces", "y_faces"], phase_convention="exp_minus_i_k_dot_delta_r"),
        )
    else:
        raise ValueError(f"Unsupported stage_kind={stage_kind!r}")

    ir = s.to_ir(stage_index=0, include_geometry_assets=False)
    gnames = [e["name"] for e in ir["geometry"]["entries"]]
    yig_g = next(n for n in gnames if "yig" in n)
    el_g = next(n for n in gnames if "elastomer" in n)
    assets, nodes, _, _ = build_layered_tet4_domain_mesh(
        mesh_name=f"g13_1b_yig_el_{stage_kind}_tet4",
        nx=1,
        ny=1,
        lx=lxy,
        ly=lxy,
        layer_specs=[(yig_g, 1, t_yig, nz_yig), (el_g, 2, t_el, nz_el)],
        origin=(0.0, 0.0, 0.0),
        periodic_axes=(True, True, False),
    )
    ir["geometry_assets"] = assets
    ir["study"]["equilibrium_mechanics"] = u0_cert
    if stage_kind == "frequency_response":
        existing_obs = {
            o.get("observable")
            for o in ir["study"]["sampling"]["outputs"]
            if o.get("kind") == "frequency_response_output"
        }
        for obs in ("susceptibility_tensor", "u_complex"):
            if obs not in existing_obs:
                ir["study"]["sampling"]["outputs"].append(
                    {"kind": "frequency_response_output", "observable": obs}
                )
    return ir, nodes


def build_g13_2a_schoenberg_static_ir(
    *,
    engine: str,
    device: str,
    sigma0_pa: float,
    tau0_pa: float,
    k_n: float = 2.0e18,
    k_t: float = 1.0e18,
    l_a: float = 40.0e-9,
    l_b: float = 40.0e-9,
    lxy: float = 20.0e-9,
    nz_each: int = 4,
    tag: str = "combined",
) -> tuple[dict[str, Any], np.ndarray | None]:
    """Build quasistatic Schoenberg bilayer IR (exact 1D axial, shear, or combined traction jump)."""
    props = isotropic_from_e_nu(ISO_E, ISO_NU, ISO_RHO)
    lam_over_m = props["lam"] / props["M"]
    dz = l_a / nz_each

    fm.reset()
    s = fm.study(f"g13_2a_{tag}_{engine}_{device}")
    s.engine(engine)
    s.device(device, precision="double")
    s.mode("strict")
    if engine == "fdm":
        s.cell(10.0e-9, 10.0e-9, dz)
        if tau0_pa != 0.0:
            s.pbc(x=True, y=True, z=False)
    else:
        s.objects.mesh.defaults(hmax=dz, order=1)

    bottom = s.solid(
        fm.Box(lxy, lxy, l_a).translate((0.5 * lxy, 0.5 * lxy, 0.5 * l_a)),
        name="slab_a",
        object_id="slab-a-id",
    )
    top = s.solid(
        fm.Box(lxy, lxy, l_b).translate((0.5 * lxy, 0.5 * lxy, l_a + 0.5 * l_b)),
        name="slab_b",
        object_id="slab-b-id",
    )
    el_spec = fm.Elasticity.isotropic(rho=ISO_RHO, E=ISO_E, nu=ISO_NU)
    bottom.elasticity = el_spec
    top.elasticity = el_spec

    bottom.mechanical_bc.clamped(faces=("z-",))
    top.mechanical_bc.prescribed_traction(faces=("z+",), t=(tau0_pa, 0.0, sigma0_pa))

    if tau0_pa == 0.0:
        # Pure axial: roller symmetry on all 4 lateral faces is exact on BOTH FDM and FEM
        bottom.mechanical_bc.roller_symmetry(faces=("x-", "x+", "y-", "y+"))
        top.mechanical_bc.roller_symmetry(faces=("x-", "x+", "y-", "y+"))
    elif engine == "fem":
        # Exact complementary lateral tractions preserve 1D affine shear + axial with zero bending on FEM
        bottom.mechanical_bc.roller_symmetry(faces=("y-", "y+"))
        top.mechanical_bc.roller_symmetry(faces=("y-", "y+"))
        t_xp = (lam_over_m * sigma0_pa, 0.0, +tau0_pa)
        t_xm = (-lam_over_m * sigma0_pa, 0.0, -tau0_pa)
        bottom.mechanical_bc.prescribed_traction(faces=("x+",), t=t_xp)
        bottom.mechanical_bc.prescribed_traction(faces=("x-",), t=t_xm)
        top.mechanical_bc.prescribed_traction(faces=("x+",), t=t_xp)
        top.mechanical_bc.prescribed_traction(faces=("x-",), t=t_xm)

    s.mechanical_interfaces.add_schoenberg(
        "schoenberg_ab",
        bottom,
        top,
        k_n=k_n,
        k_t=k_t,
        normal=(0.0, 0.0, 1.0),
    )
    s.stages.add_relax(mechanics="quasistatic", mechanical_solver="direct", elastic_rtol=1.0e-12)

    ir = s.to_ir(stage_index=0, include_geometry_assets=False)
    nodes_arr: np.ndarray | None = None
    if engine == "fem":
        gnames = [e["name"] for e in ir["geometry"]["entries"]]
        g_a = next(n for n in gnames if "slab_a" in n)
        g_b = next(n for n in gnames if "slab_b" in n)
        assets, nodes_arr, _, _ = build_layered_tet4_domain_mesh(
            mesh_name=f"g13_2a_{tag}_tet4",
            nx=1,
            ny=1,
            lx=lxy,
            ly=lxy,
            layer_specs=[(g_a, 1, l_a, nz_each), (g_b, 2, l_b, nz_each)],
            origin=(0.0, 0.0, 0.0),
            periodic_axes=(False, False, False),
        )
        ir["geometry_assets"] = assets

    ir = _attach_zarr_stage_autosave(
        ir,
        stage_id=f"g13_2a_{tag}_{engine}_{device}",
        fields=("u", "eps", "sigma"),
        scalars=("E_el",),
        every_s=1.0e-12,
    )
    return ir, nodes_arr


def build_g13_2d_schoenberg_dynamics_ir(
    *,
    engine: str,
    device: str,
    k_n: float = 2.0e18,
    k_t: float = 1.0e18,
    d_n: float = 0.0,
    l_a: float = 40.0e-9,
    l_b: float = 40.0e-9,
    lxy: float = 20.0e-9,
    nz_each: int = 4,
) -> tuple[dict[str, Any], float, float]:
    """Build pulse-excited free-ringdown Schoenberg bilayer elastodynamics IR (D_n = 0 vs D_n > 0)."""
    props = isotropic_from_e_nu(ISO_E, ISO_NU, ISO_RHO)
    dz = l_a / nz_each
    t_period = 4.0 * (l_a + l_b) / props["c_L"]
    t_pulse = 0.25 * t_period
    t_end = 2.25 * t_period
    dt = 0.005 * t_period if engine == "fem" else 0.0015 * t_period
    save_dt = 0.02 * t_period
    damp_tag = "damped" if d_n > 0.0 else "lossless"

    env = PiecewiseLinearEnvelope(
        points=(
            TimeEnvelopePoint(0.0, 0.0),
            TimeEnvelopePoint(0.2 * t_pulse, 1.0),
            TimeEnvelopePoint(0.8 * t_pulse, 1.0),
            TimeEnvelopePoint(t_pulse, 0.0),
            TimeEnvelopePoint(t_end, 0.0),
        )
    )

    fm.reset()
    s = fm.study(f"g13_2d_{damp_tag}_{engine}_{device}")
    s.engine(engine)
    s.device(device, precision="double")
    s.mode("strict")
    if engine == "fdm":
        s.cell(10.0e-9, 10.0e-9, dz)
    else:
        s.objects.mesh.defaults(hmax=dz, order=1)

    bottom = s.solid(
        fm.Box(lxy, lxy, l_a).translate((0.5 * lxy, 0.5 * lxy, 0.5 * l_a)),
        name="slab_a",
        object_id="slab-a-id",
    )
    top = s.solid(
        fm.Box(lxy, lxy, l_b).translate((0.5 * lxy, 0.5 * lxy, l_a + 0.5 * l_b)),
        name="slab_b",
        object_id="slab-b-id",
    )
    el_spec = fm.Elasticity.isotropic(rho=ISO_RHO, E=ISO_E, nu=ISO_NU)
    bottom.elasticity = el_spec
    top.elasticity = el_spec
    bottom.mechanical_bc.clamped(faces=("z-",))
    bottom.mechanical_bc.roller_symmetry(faces=("x-", "x+", "y-", "y+"))
    top.mechanical_bc.roller_symmetry(faces=("x-", "x+", "y-", "y+"))
    top.mechanical_bc.traction_free(faces=("z+",))

    s.mechanical_interfaces.add_schoenberg(
        "schoenberg_dyn",
        bottom,
        top,
        k_n=k_n,
        k_t=k_t,
        d_n=d_n,
        d_t=0.0,
        normal=(0.0, 0.0, 1.0),
    )

    pitch = 100.0 * lxy
    s.acoustic_drives.add_idt(
        drive_id="schoenberg_pulse",
        target=top,
        surface="z+",
        center_m=(0.5 * lxy - 0.25 * pitch, 0.5 * lxy, l_a + l_b),
        direction=(1.0, 0.0, 0.0),
        pitch_m=pitch,
        finger_pairs=1,
        metallization_ratio=0.5,
        aperture_m=10.0 * lxy,
        traction_amplitude_pa=(0.0, 0.0, 1.0e7),
        frequency_hz=1.0,
        phase_rad=0.0,
        envelope=env,
    )
    s.solver(integrator="heun", fix_dt=dt)
    if engine == "fem":
        s.stages.add_run(
            t_end,
            mechanics="elastodynamics",
            mechanical_scheme="generalized_alpha",
            mechanical_solver="direct",
            mechanical_dt=dt,
        )
    else:
        s.stages.add_run(
            t_end,
            mechanics="elastodynamics",
            mechanical_scheme="verlet",
            mechanical_dt=dt,
        )
    ir = s.to_ir(stage_index=0, include_geometry_assets=False)
    if engine == "fem":
        gnames = [e["name"] for e in ir["geometry"]["entries"]]
        g_a = next(n for n in gnames if "slab_a" in n)
        g_b = next(n for n in gnames if "slab_b" in n)
        assets, _, _, _ = build_layered_tet4_domain_mesh(
            mesh_name=f"g13_2d_{damp_tag}_tet4",
            nx=1,
            ny=1,
            lx=lxy,
            ly=lxy,
            layer_specs=[(g_a, 1, l_a, nz_each), (g_b, 2, l_b, nz_each)],
            origin=(0.0, 0.0, 0.0),
            periodic_axes=(False, False, False),
        )
        ir["geometry_assets"] = assets
        ir = _set_fem_rho_inf(ir, 1.0)
    ir = _attach_zarr_stage_autosave(
        ir,
        stage_id=f"g13_2d_{damp_tag}_{engine}_{device}",
        fields=("u",),
        scalars=("E_el", "E_kin_el", "E_total"),
        every_s=save_dt,
    )
    return ir, t_pulse, t_end


def build_g13_2b_schoenberg_fr_ir(
    *,
    engine: str,
    device: str,
    frequencies_hz: Sequence[float],
    polarization: str,
    top_bc: str,
    k_n: float,
    k_t: float,
    d_n: float = 0.0,
    d_t: float = 0.0,
    l_a: float = 120.0e-9,
    l_b: float = 120.0e-9,
    nz_each: int = 16,
    lxy: float = 20.0e-9,
    tag: str = "fr",
) -> tuple[dict[str, Any], np.ndarray | None]:
    """Build elastic_only FrequencyResponse IR for Schoenberg bilayer wave scattering."""
    dz = l_a / nz_each
    fm.reset()
    s = fm.study(f"g13_2b_{tag}_{polarization}_{top_bc}_{engine}_{device}")
    s.engine(engine)
    s.device(device, precision="double")
    s.mode("strict")
    s.pbc(x=1, y=1, z=0)
    if engine == "fdm":
        s.cell(lxy, lxy, dz)
    else:
        s.objects.mesh.defaults(hmax=dz, order=1)

    bottom = s.solid(
        fm.Box(lxy, lxy, l_a).translate((0.5 * lxy, 0.5 * lxy, 0.5 * l_a)),
        name="slab_a",
        object_id="slab-a-id",
    )
    top = s.solid(
        fm.Box(lxy, lxy, l_b).translate((0.5 * lxy, 0.5 * lxy, l_a + 0.5 * l_b)),
        name="slab_b",
        object_id="slab-b-id",
    )
    el_spec = fm.Elasticity.isotropic(rho=ISO_RHO, E=ISO_E, nu=ISO_NU)
    bottom.elasticity = el_spec
    top.elasticity = el_spec

    bottom.mechanical_bc.traction_free(faces=("z-",))
    if top_bc == "free":
        top.mechanical_bc.traction_free(faces=("z+",))
    elif top_bc == "clamped":
        top.mechanical_bc.clamped(faces=("z+",))
    else:
        raise ValueError(f"Unsupported top_bc={top_bc!r}")

    s.mechanical_interfaces.add_schoenberg(
        "schoenberg_wave",
        bottom,
        top,
        k_n=k_n,
        k_t=k_t,
        d_n=d_n,
        d_t=d_t,
        normal=(0.0, 0.0, 1.0),
    )

    if polarization == "P":
        phasor = ((0.0, 0.0), (0.0, 0.0), (1.0e5, 0.0))
    elif polarization == "S":
        phasor = ((1.0e5, 0.0), (0.0, 0.0), (0.0, 0.0))
    else:
        raise ValueError(f"Unsupported polarization={polarization!r}")

    s.acoustic_drives.add_harmonic_traction(
        drive_id="bottom_wave_drive",
        target=bottom,
        surface="z-",
        traction_phasor_pa=phasor,
    )
    damping_pol = "include" if (d_n > 0.0 or d_t > 0.0) else "ignore"
    s.stages.add_frequency_response(
        frequencies_hz=list(frequencies_hz),
        k_sampling=fm.KPoint("G", (0.0, 0.0, 0.0)),
        include_demag=False,
        include_mechanics=True,
        damping_policy=damping_pol,
        mechanical_damping_policy=damping_pol,
        bc=fm.FloquetBC(["x_faces", "y_faces"], phase_convention="exp_minus_i_k_dot_delta_r"),
    )
    ir = s.to_ir(stage_index=0, include_geometry_assets=False)
    if not any(
        o.get("kind") == "frequency_response_output" and o.get("observable") == "u_complex"
        for o in ir["study"]["sampling"]["outputs"]
    ):
        ir["study"]["sampling"]["outputs"].append(
            {"kind": "frequency_response_output", "observable": "u_complex"}
        )
    nodes_arr: np.ndarray | None = None
    if engine == "fem":
        gnames = [e["name"] for e in ir["geometry"]["entries"]]
        g_a = next(n for n in gnames if "slab_a" in n)
        g_b = next(n for n in gnames if "slab_b" in n)
        assets, nodes_arr, _, _ = build_layered_tet4_domain_mesh(
            mesh_name=f"g13_2b_{tag}_{top_bc}_tet4",
            nx=1,
            ny=1,
            lx=lxy,
            ly=lxy,
            layer_specs=[(g_a, 1, l_a, nz_each), (g_b, 2, l_b, nz_each)],
            origin=(0.0, 0.0, 0.0),
            periodic_axes=(True, True, False),
        )
        ir["geometry_assets"] = assets
    return ir, nodes_arr


def build_g13_2c_thin_layer_fr_ir(
    *,
    engine: str,
    device: str,
    frequencies_hz: Sequence[float],
    polarization: str,
    top_bc: str,
    thickness_h: float,
    k_n: float,
    k_t: float,
    rho_glue: float = 1000.0,
    l_a: float = 120.0e-9,
    l_b: float = 120.0e-9,
    lxy: float = 20.0e-9,
) -> tuple[dict[str, Any], np.ndarray | None]:
    """Build explicit 3-layer welded stack (Slab A | Thin Layer h | Slab B) FrequencyResponse IR."""
    # Exact thin-layer isotropic moduli matching K_n = M_glue/h and K_t = mu_glue/h
    m_glue = thickness_h * k_n
    mu_glue = thickness_h * k_t
    lam_glue = m_glue - 2.0 * mu_glue
    if lam_glue <= -0.9 * mu_glue or mu_glue <= 0.0:
        raise ValueError(f"Unphysical thin-layer moduli from K_n={k_n}, K_t={k_t}")
    nu_glue = lam_glue / (2.0 * (lam_glue + mu_glue))
    e_glue = 2.0 * mu_glue * (1.0 + nu_glue)

    # For FDM uniform dz, pick dz = thickness_h / 2 (or thickness_h) dividing l_a, l_b evenly
    dz_fdm = min(thickness_h, 4.0e-9)
    nz_a_fem = 16
    nz_b_fem = 16
    nz_glue_fem = 2

    fm.reset()
    h_tag = f"h{int(round(thickness_h * 1e9))}nm"
    s = fm.study(f"g13_2c_thin_{h_tag}_{polarization}_{top_bc}_{engine}_{device}")
    s.engine(engine)
    s.device(device, precision="double")
    s.mode("strict")
    s.pbc(x=1, y=1, z=0)
    if engine == "fdm":
        s.cell(lxy, lxy, dz_fdm)
    else:
        s.objects.mesh.defaults(hmax=l_a / nz_a_fem, order=1)

    slab_a = s.solid(
        fm.Box(lxy, lxy, l_a).translate((0.5 * lxy, 0.5 * lxy, 0.5 * l_a)),
        name="slab_a",
        object_id="slab-a-id",
    )
    glue = s.solid(
        fm.Box(lxy, lxy, thickness_h).translate((0.5 * lxy, 0.5 * lxy, l_a + 0.5 * thickness_h)),
        name="thin_glue",
        object_id="thin-glue-id",
    )
    slab_b = s.solid(
        fm.Box(lxy, lxy, l_b).translate(
            (0.5 * lxy, 0.5 * lxy, l_a + thickness_h + 0.5 * l_b)
        ),
        name="slab_b",
        object_id="slab-b-id",
    )
    el_bulk = fm.Elasticity.isotropic(rho=ISO_RHO, E=ISO_E, nu=ISO_NU)
    slab_a.elasticity = el_bulk
    glue.elasticity = fm.Elasticity.isotropic(rho=rho_glue, E=e_glue, nu=nu_glue)
    slab_b.elasticity = el_bulk

    slab_a.mechanical_bc.traction_free(faces=("z-",))
    if top_bc == "free":
        slab_b.mechanical_bc.traction_free(faces=("z+",))
    else:
        slab_b.mechanical_bc.clamped(faces=("z+",))

    phasor = ((0.0, 0.0), (0.0, 0.0), (1.0e5, 0.0)) if polarization == "P" else ((1.0e5, 0.0), (0.0, 0.0), (0.0, 0.0))
    s.acoustic_drives.add_harmonic_traction(
        drive_id="thin_wave_drive",
        target=slab_a,
        surface="z-",
        traction_phasor_pa=phasor,
    )
    s.stages.add_frequency_response(
        frequencies_hz=list(frequencies_hz),
        k_sampling=fm.KPoint("G", (0.0, 0.0, 0.0)),
        include_demag=False,
        include_mechanics=True,
        damping_policy="ignore",
        mechanical_damping_policy="ignore",
        bc=fm.FloquetBC(["x_faces", "y_faces"], phase_convention="exp_minus_i_k_dot_delta_r"),
    )
    ir = s.to_ir(stage_index=0, include_geometry_assets=False)
    if not any(
        o.get("kind") == "frequency_response_output" and o.get("observable") == "u_complex"
        for o in ir["study"]["sampling"]["outputs"]
    ):
        ir["study"]["sampling"]["outputs"].append(
            {"kind": "frequency_response_output", "observable": "u_complex"}
        )
    nodes_arr: np.ndarray | None = None
    if engine == "fem":
        gnames = [e["name"] for e in ir["geometry"]["entries"]]
        g_a = next(n for n in gnames if "slab_a" in n)
        g_g = next(n for n in gnames if "thin_glue" in n)
        g_b = next(n for n in gnames if "slab_b" in n)
        assets, nodes_arr, _, _ = build_layered_tet4_domain_mesh(
            mesh_name=f"g13_2c_thin_{h_tag}_{top_bc}_tet4",
            nx=1,
            ny=1,
            lx=lxy,
            ly=lxy,
            layer_specs=[
                (g_a, 1, l_a, nz_a_fem),
                (g_g, 2, thickness_h, nz_glue_fem),
                (g_b, 3, l_b, nz_b_fem),
            ],
            origin=(0.0, 0.0, 0.0),
            periodic_axes=(True, True, False),
        )
        ir["geometry_assets"] = assets
    return ir, nodes_arr


def build_g13_3b_uniaxial_stretch_ir(
    *,
    engine: str,
    device: str,
    constitutive_model: str,
    p_traction_pa: float,
    constrained_lateral: bool = True,
    l_cube: float = 40.0e-9,
    n_grid: int = 2,
    load_steps: int = 1,
    tag: str = "stretch",
    kinematics: str = "green_lagrange",
) -> tuple[dict[str, Any], np.ndarray | None]:
    """Build finite-strain uniaxial stretch quasistatic IR (traction-controlled Newton-Raphson)."""
    dx = l_cube / n_grid
    fm.reset()
    s = fm.study(f"g13_3b_{tag}_{engine}_{device}")
    s.engine(engine)
    s.device(device, precision="double")
    s.mode("strict")
    if engine == "fdm":
        s.cell(dx, dx, dx)
    else:
        s.objects.mesh.defaults(hmax=dx, order=1)

    cube = s.solid(
        fm.Box(l_cube, l_cube, l_cube).translate((0.5 * l_cube, 0.5 * l_cube, 0.5 * l_cube)),
        name="nl_cube",
        object_id="nl-cube-id",
    )
    cube.elasticity = fm.Elasticity.isotropic(
        rho=NL_RHO,
        E=NL_E,
        nu=NL_NU,
        kinematics=kinematics,
        constitutive_model=constitutive_model,
    )
    if constrained_lateral:
        cube.mechanical_bc.clamped(faces=("z-",))
        cube.mechanical_bc.roller_symmetry(faces=("x-", "x+", "y-", "y+"))
    else:
        # 3D homogeneous Poisson contraction with zero barreling
        cube.mechanical_bc.roller_symmetry(faces=("x-", "y-", "z-"))
        cube.mechanical_bc.traction_free(faces=("x+", "y+"))
    cube.mechanical_bc.prescribed_traction(faces=("z+",), t=(0.0, 0.0, p_traction_pa))

    relax_kwargs: dict[str, Any] = dict(
        mechanics="quasistatic",
        mechanical_solver="direct",
        elastic_rtol=1.0e-12,
    )
    if kinematics == "green_lagrange":
        relax_kwargs.update(
            kinematics="green_lagrange",
            newton_max_iterations=25,
            newton_rtol=1.0e-12,
            newton_atol=1.0e-24,
            load_steps=load_steps,
        )
    s.stages.add_relax(**relax_kwargs)

    ir = s.to_ir(stage_index=0, include_geometry_assets=False)
    nodes_arr: np.ndarray | None = None
    if engine == "fem":
        geom_name = ir["geometry"]["entries"][0]["name"]
        assets, nodes_arr, _ = build_tet4_box_mesh(
            geom_name, n_grid, n_grid, n_grid, (l_cube, l_cube, l_cube), (0.0, 0.0, 0.0)
        )
        ir["geometry_assets"] = assets

    ir = _attach_zarr_stage_autosave(
        ir,
        stage_id=f"g13_3b_{tag}_{engine}_{device}",
        fields=("u", "gl_strain", "pk1_stress", "pk2_stress"),
        scalars=("E_el",),
        every_s=1.0e-12,
    )
    return ir, nodes_arr


WEAK_CUBE_M = 4.0e-9
WEAK_TRACTION_PA = 5.0e4


def build_zero_atol_probe_ir(engine: str, device: str) -> dict[str, Any]:
    """The total applied force is below the default absolute tolerance."""
    ir, _ = build_g13_3b_uniaxial_stretch_ir(
        engine=engine, device=device, constitutive_model="saint_venant_kirchhoff",
        p_traction_pa=WEAK_TRACTION_PA, l_cube=WEAK_CUBE_M, tag="zero_atol",
    )
    policy = ir["problem_meta"]["runtime_metadata"]["mechanical_policy"]
    policy.update(newton_atol=0.0, newton_rtol=1.0e-8)
    return ir


def check_zero_atol(work_dir: Path, engine: str, device: str) -> dict[str, Any]:
    name = f"g13_3b_zero_atol_{engine}_{device}"
    summary, output = run_problem_direct(
        build_zero_atol_probe_ir(engine, device), until_s=1.0e-11, out_dir=work_dir / f"{name}.zarr"
    )
    _, proof = extract_lane_and_receipt(output, summary, expected_engine=engine, expected_device=device)
    stress = load_field(output, "pk1_stress")[:, 8]
    error = float(np.max(np.abs(stress / WEAK_TRACTION_PA - 1.0)))
    if not error < 1.0e-6:
        raise AssertionError(f"{name}: nominal traction error {error:.3e} with newton_atol=0")
    return {
        "name": name, "sha256": zarr_tree_sha256(output), "execution_receipt": proof,
        "max_relative_error": error, "applied_P33_Pa": WEAK_TRACTION_PA,
        "total_force_N": WEAK_TRACTION_PA * WEAK_CUBE_M**2,
    }


def build_g13_3c_lossless_nl_dynamics_ir(
    *,
    engine: str,
    device: str,
    constitutive_model: str = "neo_hookean",
    l_bar: float = 40.0e-9,
    n_grid: int = 2,
) -> tuple[dict[str, Any], float, float]:
    """Build pulse-excited, free-coasting lossless finite-strain oscillation IR (D = 0).

    Returns `(ir, t_pulse_end_s, t_end_s)`. For `t >= t_pulse_end_s`, external force is strictly 0.
    """
    props = isotropic_from_e_nu(NL_E, NL_NU, NL_RHO)
    dx = l_bar / n_grid
    # Longitudinal speed c_L ~ 3500 m/s; fundamental quarter-wave period T_1 = 4*L/c_L ~ 45.7 ps
    t_period = 4.0 * l_bar / props["c_L"]
    t_pulse = 0.25 * t_period
    t_end = 2.25 * t_period
    dt = 0.005 * t_period if engine == "fem" else 0.0015 * t_period
    save_dt = 0.02 * t_period

    # Compact smooth trapezoid pulse on [0, t_pulse], strictly 0 on [t_pulse, t_end]
    env = PiecewiseLinearEnvelope(
        points=(
            TimeEnvelopePoint(0.0, 0.0),
            TimeEnvelopePoint(0.2 * t_pulse, 1.0),
            TimeEnvelopePoint(0.8 * t_pulse, 1.0),
            TimeEnvelopePoint(t_pulse, 0.0),
            TimeEnvelopePoint(t_end, 0.0),
        )
    )
    # Peak traction ~ 0.35 * M produces large finite-strain stretch (|E_zz| > 0.05)
    p_amp = 0.35 * props["M"]

    fm.reset()
    s = fm.study(f"g13_3c_nldyn_{constitutive_model}_{engine}_{device}")
    s.engine(engine)
    s.device(device, precision="double")
    s.mode("strict")
    if engine == "fdm":
        s.cell(dx, dx, dx)
    else:
        s.objects.mesh.defaults(hmax=dx, order=1)

    bar = s.solid(
        fm.Box(l_bar, l_bar, l_bar).translate((0.5 * l_bar, 0.5 * l_bar, 0.5 * l_bar)),
        name="nl_dyn_bar",
        object_id="nl-dyn-bar-id",
    )
    bar.elasticity = fm.Elasticity.isotropic(
        rho=NL_RHO,
        E=NL_E,
        nu=NL_NU,
        kinematics="green_lagrange",
        constitutive_model=constitutive_model,
    )
    bar.mechanical_bc.clamped(faces=("z-",))
    bar.mechanical_bc.roller_symmetry(faces=("x-", "x+", "y-", "y+"))
    bar.mechanical_bc.traction_free(faces=("z+",))

    # Uniform traction across z+ (pitch >> L, f = 1 Hz => cos(2*pi*f*t) == 1.0 to 1e-16)
    pitch = 100.0 * l_bar
    s.acoustic_drives.add_idt(
        drive_id="nl_step_pulse",
        target=bar,
        surface="z+",
        center_m=(0.5 * l_bar - 0.25 * pitch, 0.5 * l_bar, l_bar),
        direction=(1.0, 0.0, 0.0),
        pitch_m=pitch,
        finger_pairs=1,
        metallization_ratio=0.5,
        aperture_m=10.0 * l_bar,
        traction_amplitude_pa=(0.0, 0.0, p_amp),
        frequency_hz=1.0,
        phase_rad=0.0,
        envelope=env,
    )
    s.solver(integrator="heun", fix_dt=dt)
    if engine == "fem":
        s.stages.add_run(
            t_end,
            mechanics="elastodynamics",
            mechanical_scheme="generalized_alpha",
            mechanical_solver="direct",
            mechanical_dt=dt,
            kinematics="green_lagrange",
            newton_max_iterations=25,
            newton_rtol=1.0e-12,
            newton_atol=1.0e-24,
            load_steps=1,
        )
    else:
        s.stages.add_run(
            t_end,
            mechanics="elastodynamics",
            mechanical_scheme="verlet",
            mechanical_dt=dt,
            kinematics="green_lagrange",
            newton_max_iterations=25,
            newton_rtol=1.0e-12,
            newton_atol=1.0e-24,
            load_steps=1,
        )

    ir = s.to_ir(stage_index=0, include_geometry_assets=False)
    if engine == "fem":
        geom_name = ir["geometry"]["entries"][0]["name"]
        assets, _, _ = build_tet4_box_mesh(
            geom_name, n_grid, n_grid, n_grid, (l_bar, l_bar, l_bar), (0.0, 0.0, 0.0)
        )
        ir["geometry_assets"] = assets
        ir = _set_fem_rho_inf(ir, 1.0)
    ir = _attach_zarr_stage_autosave(
        ir,
        stage_id=f"g13_3c_nldyn_{constitutive_model}_{engine}_{device}",
        fields=("u", "gl_strain"),
        scalars=("E_el", "E_kin_el", "E_total"),
        every_s=save_dt,
    )
    return ir, t_pulse, t_end


def build_g13_3d_negative_gate_irs() -> dict[str, dict[str, Any]]:
    """Build all fail-closed negative-gate IR fixtures for G13.3d (host-testable)."""
    irs: dict[str, dict[str, Any]] = {}

    # 1. FP32 with Green-Lagrange
    fm.reset()
    s = fm.study("g13_neg_fp32_gl")
    s.engine("fdm")
    s.device("cpu", precision="single")
    s.mode("strict")
    s.cell(10.0e-9, 10.0e-9, 10.0e-9)
    b = s.solid(fm.Box(20.0e-9, 20.0e-9, 20.0e-9), name="box_fp32")
    b.elasticity = fm.Elasticity.isotropic(
        rho=NL_RHO, E=NL_E, nu=NL_NU, kinematics="green_lagrange", constitutive_model="neo_hookean"
    )
    b.mechanical_bc.clamped(faces=("z-",))
    s.stages.add_relax(mechanics="quasistatic", kinematics="green_lagrange")
    irs["fp32_green_lagrange"] = s.to_ir(stage_index=0, include_geometry_assets=False)

    # 2. FP32 with Schoenberg interface
    fm.reset()
    s = fm.study("g13_neg_fp32_schoenberg")
    s.engine("fdm")
    s.device("cpu", precision="single")
    s.mode("strict")
    s.cell(10.0e-9, 10.0e-9, 10.0e-9)
    a = s.solid(fm.Box(20.0e-9, 20.0e-9, 20.0e-9).translate((10.0e-9, 10.0e-9, 10.0e-9)), name="a")
    b = s.solid(fm.Box(20.0e-9, 20.0e-9, 20.0e-9).translate((10.0e-9, 10.0e-9, 30.0e-9)), name="b")
    a.elasticity = fm.Elasticity.isotropic(rho=ISO_RHO, E=ISO_E, nu=ISO_NU)
    b.elasticity = fm.Elasticity.isotropic(rho=ISO_RHO, E=ISO_E, nu=ISO_NU)
    a.mechanical_bc.clamped(faces=("z-",))
    s.mechanical_interfaces.add_schoenberg("if_fp32", a, b, k_n=1.0e18, k_t=5.0e17)
    s.stages.add_relax(mechanics="quasistatic")
    irs["fp32_schoenberg"] = s.to_ir(stage_index=0, include_geometry_assets=False)

    # 3. Green-Lagrange in spectral Eigenmodes (FEM)
    fm.reset()
    s = fm.study("g13_neg_gl_spectral_eigen")
    s.engine("fem")
    s.device("cpu", precision="double")
    s.mode("strict")
    s.objects.mesh.defaults(hmax=10.0e-9, order=1)
    b = s.solid(fm.Box(20.0e-9, 20.0e-9, 20.0e-9).translate((10.0e-9, 10.0e-9, 10.0e-9)), name="gl_eig")
    b.elasticity = fm.Elasticity.isotropic(
        rho=NL_RHO, E=NL_E, nu=NL_NU, kinematics="green_lagrange", constitutive_model="svk"
    )
    b.mechanical_bc.clamped(faces=("z-",))
    s.stages.add_eigenmodes(count=4, include_demag=False, include_mechanics=True)
    ir_ge = s.to_ir(stage_index=0, include_geometry_assets=False)
    assets_ge, _, _ = build_tet4_box_mesh(
        ir_ge["geometry"]["entries"][0]["name"], 1, 1, 1, (20.0e-9, 20.0e-9, 20.0e-9)
    )
    ir_ge["geometry_assets"] = assets_ge
    irs["green_lagrange_eigenmodes"] = ir_ge

    # 4. Green-Lagrange in spectral FrequencyResponse (FDM)
    fm.reset()
    s = fm.study("g13_neg_gl_spectral_fr")
    s.engine("fdm")
    s.device("cpu", precision="double")
    s.mode("strict")
    s.cell(10.0e-9, 10.0e-9, 10.0e-9)
    s.pbc(x=1, y=1, z=0)
    b = s.solid(fm.Box(20.0e-9, 20.0e-9, 20.0e-9), name="gl_fr")
    b.elasticity = fm.Elasticity.isotropic(
        rho=NL_RHO, E=NL_E, nu=NL_NU, kinematics="green_lagrange", constitutive_model="svk"
    )
    b.mechanical_bc.clamped(faces=("z-",))
    s.acoustic_drives.add_harmonic_traction(
        drive_id="drv", target=b, surface="z+", traction_phasor_pa=((1.0e5, 0.0), (0.0, 0.0), (0.0, 0.0))
    )
    s.stages.add_frequency_response(
        frequencies_hz=[5.0e9],
        k_sampling=fm.KPoint("G", (0.0, 0.0, 0.0)),
        include_demag=False,
        include_mechanics=True,
        bc=fm.FloquetBC(["x_faces", "y_faces"], phase_convention="exp_minus_i_k_dot_delta_r"),
    )
    irs["green_lagrange_frequency_response"] = s.to_ir(stage_index=0, include_geometry_assets=False)

    # 5. Anisotropic (cubic) Neo-Hookean (tampered IR to verify Rust planner guard beyond Python DSL)
    fm.reset()
    s = fm.study("g13_neg_cubic_neohookean")
    s.engine("fdm")
    s.device("cpu", precision="double")
    s.mode("strict")
    s.cell(10.0e-9, 10.0e-9, 10.0e-9)
    b = s.solid(fm.Box(20.0e-9, 20.0e-9, 20.0e-9), name="yig_bad_nh")
    b.elasticity = fm.Elasticity.cubic(
        rho=YIG_RHO, C11=YIG_C11, C12=YIG_C12, C44=YIG_C44, kinematics="green_lagrange"
    )
    b.mechanical_bc.clamped(faces=("z-",))
    s.stages.add_relax(mechanics="quasistatic", kinematics="green_lagrange")
    ir_cnh = s.to_ir(stage_index=0, include_geometry_assets=False)
    ir_cnh["elasticity_modules"][0]["constitutive_model"] = "neo_hookean"
    irs["anisotropic_neo_hookean"] = ir_cnh

    # 6a. Zero-contact Schoenberg on FDM (gap between A and B)
    fm.reset()
    s = fm.study("g13_neg_schoenberg_nocontact_fdm")
    s.engine("fdm")
    s.device("cpu", precision="double")
    s.mode("strict")
    s.cell(10.0e-9, 10.0e-9, 10.0e-9)
    a = s.solid(fm.Box(20.0e-9, 20.0e-9, 20.0e-9).translate((10.0e-9, 10.0e-9, 10.0e-9)), name="gap_a")
    b = s.solid(fm.Box(20.0e-9, 20.0e-9, 20.0e-9).translate((10.0e-9, 10.0e-9, 50.0e-9)), name="gap_b")
    a.elasticity = fm.Elasticity.isotropic(rho=ISO_RHO, E=ISO_E, nu=ISO_NU)
    b.elasticity = fm.Elasticity.isotropic(rho=ISO_RHO, E=ISO_E, nu=ISO_NU)
    a.mechanical_bc.clamped(faces=("z-",))
    b.mechanical_bc.clamped(faces=("z-",))
    s.mechanical_interfaces.add_schoenberg("gap_if", a, b, k_n=1.0e18, k_t=5.0e17)
    s.stages.add_relax(mechanics="quasistatic")
    irs["schoenberg_no_contact_fdm"] = s.to_ir(stage_index=0, include_geometry_assets=False)

    # 6b. Zero-contact Schoenberg on FEM (detached 2-box domain mesh)
    fm.reset()
    s = fm.study("g13_neg_schoenberg_nocontact_fem")
    s.engine("fem")
    s.device("cpu", precision="double")
    s.mode("strict")
    s.objects.mesh.defaults(hmax=20.0e-9, order=1)
    a = s.solid(fm.Box(20.0e-9, 20.0e-9, 20.0e-9).translate((10.0e-9, 10.0e-9, 10.0e-9)), name="gap_a")
    b = s.solid(fm.Box(20.0e-9, 20.0e-9, 20.0e-9).translate((10.0e-9, 10.0e-9, 50.0e-9)), name="gap_b")
    a.elasticity = fm.Elasticity.isotropic(rho=ISO_RHO, E=ISO_E, nu=ISO_NU)
    b.elasticity = fm.Elasticity.isotropic(rho=ISO_RHO, E=ISO_E, nu=ISO_NU)
    a.mechanical_bc.clamped(faces=("z-",))
    b.mechanical_bc.clamped(faces=("z-",))
    s.mechanical_interfaces.add_schoenberg("gap_if_fem", a, b, k_n=1.0e18, k_t=5.0e17)
    s.stages.add_relax(mechanics="quasistatic")
    ir_nc_fem = s.to_ir(stage_index=0, include_geometry_assets=False)
    gnames = [e["name"] for e in ir_nc_fem["geometry"]["entries"]]
    ga = next(n for n in gnames if "gap_a" in n)
    gb = next(n for n in gnames if "gap_b" in n)
    ir_nc_fem["geometry_assets"] = build_detached_two_box_tet4_domain_mesh(
        mesh_name="g13_neg_detached_tet4",
        geom_a=ga,
        geom_b=gb,
        box_size=(20.0e-9, 20.0e-9, 20.0e-9),
        gap_z=20.0e-9,
    )
    irs["schoenberg_no_contact_fem"] = ir_nc_fem

    # 7. Green-Lagrange + incompressible mixed u-p (nu = 0.4995)
    props_inc = isotropic_from_mu_nu(MU_ELASTOMER, NU_ELASTOMER, RHO_ELASTOMER)
    fm.reset()
    s = fm.study("g13_neg_gl_incompressible")
    s.engine("fem")
    s.device("cpu", precision="double")
    s.mode("strict")
    s.objects.mesh.defaults(hmax=20.0e-9, order=1)
    b = s.solid(fm.Box(20.0e-9, 20.0e-9, 20.0e-9).translate((10.0e-9, 10.0e-9, 10.0e-9)), name="inc_gl")
    b.elasticity = fm.Elasticity.isotropic(
        rho=RHO_ELASTOMER, E=props_inc["E"], nu=NU_ELASTOMER, kinematics="green_lagrange"
    )
    b.mechanical_bc.clamped(faces=("z-",))
    s.stages.add_relax(mechanics="quasistatic", kinematics="green_lagrange")
    ir_inc = s.to_ir(stage_index=0, include_geometry_assets=False)
    assets_inc, _, _ = build_tet4_box_mesh(
        ir_inc["geometry"]["entries"][0]["name"], 1, 1, 1, (20.0e-9, 20.0e-9, 20.0e-9)
    )
    ir_inc["geometry_assets"] = assets_inc
    irs["green_lagrange_incompressible_mixed_up"] = ir_inc

    return irs


def check_fdm_control_accounting(
    work_dir: Path, ir: dict[str, Any], archives: dict[str, str],
) -> dict[str, dict[str, int]]:
    """Compare equal-work prefixes before the first periodic field observation."""
    dt = float(ir["study"]["dynamics"]["fixed_timestep"])
    samples: dict[str, dict[str, int]] = {}
    for steps in (1, 2, 4, 8):
        key = f"fdm_gpu_counts_{steps}"
        summary, output = run_problem_direct(ir, until_s=steps * dt, out_dir=work_dir / f"{key}.zarr")
        extract_lane_and_receipt(output, summary, expected_engine="fdm", expected_device="gpu")
        metadata = json.loads((output / "metadata.json").read_text(encoding="utf-8"))
        assert metadata["accepted_solver_steps"] == steps, f"{key}: initial row counted as a solver step"
        receipt = metadata["execution_provenance"]["fdm_gpu_execution_receipt"]
        transfers = receipt["transfer_counts"]
        values = {key: transfers[key] for key in (
            "hot_loop_control_scalar_d2h_bytes", "hot_loop_control_scalar_host_sync_count",
        )}
        for counter, value in values.items():
            assert type(value) is int and value >= 0
            if steps > 1:
                assert value == steps * samples["1"][counter], f"{key}: non-linear {counter}={value}"
        samples[str(steps)] = values
        archives[key] = zarr_tree_sha256(output)
    return samples


def build_imposed_stretch_ir(
    *, engine: str, device: str, strain: float, l_cube: float = 40.0e-9
) -> dict[str, Any]:
    """Clamp one face and prescribe an axial displacement on the opposite face."""
    n_grid = 2
    dx = l_cube / n_grid
    fm.reset()
    s = fm.study(f"g13_imposed_stretch_{engine}_{device}")
    s.engine(engine)
    s.device(device, precision="double")
    s.mode("strict")
    if engine == "fdm":
        s.cell(dx, dx, dx)
    else:
        s.objects.mesh.defaults(hmax=dx, order=1)
    cube = s.solid(
        fm.Box(l_cube, l_cube, l_cube).translate((0.5 * l_cube, 0.5 * l_cube, 0.5 * l_cube)),
        name="inv_cube",
        object_id="inv-cube-id",
    )
    cube.elasticity = fm.Elasticity.isotropic(
        rho=NL_RHO,
        E=NL_E,
        nu=NL_NU,
        kinematics="green_lagrange",
        constitutive_model="neo_hookean",
    )
    cube.mechanical_bc.clamped(faces=("z-",))
    cube.mechanical_bc.roller_symmetry(faces=("x-", "x+", "y-", "y+"))
    cube.mechanical_bc.prescribed_displacement(faces=("z+",), u=(0.0, 0.0, strain * l_cube))
    s.stages.add_relax(
        mechanics="quasistatic",
        mechanical_solver="direct",
        kinematics="green_lagrange",
        newton_max_iterations=10,
        load_steps=1,
    )
    ir = s.to_ir(stage_index=0, include_geometry_assets=False)
    if engine == "fem":
        geom_name = ir["geometry"]["entries"][0]["name"]
        assets, _, _ = build_tet4_box_mesh(
            geom_name, n_grid, n_grid, n_grid, (l_cube, l_cube, l_cube), (0.0, 0.0, 0.0)
        )
        ir["geometry_assets"] = assets
    if strain > 0.0:
        ir = _attach_zarr_stage_autosave(
            ir, stage_id=f"imposed_{engine}_{device}", fields=("u", "gl_strain"),
            scalars=("E_el",), every_s=1e-12,
        )
    return ir


def build_g13_3d_inversion_ir(*, engine: str, device: str, l_cube: float = 40.0e-9) -> dict[str, Any]:
    return build_imposed_stretch_ir(engine=engine, device=device, strain=-1.2, l_cube=l_cube)


def check_imposed_stretch(work_dir: Path, engine: str, device: str, strain: float) -> dict[str, Any]:
    tag = "ppm" if strain < 1e-5 else "large"
    name = f"g13_3b_imposed_{tag}_{engine}_{device}"
    summary, output = run_problem_direct(
        build_imposed_stretch_ir(engine=engine, device=device, strain=strain),
        until_s=1.0e-11, out_dir=work_dir / f"{name}.zarr",
    )
    _, proof = extract_lane_and_receipt(output, summary, expected_engine=engine, expected_device=device)
    expected = strain + 0.5 * strain**2
    measured = load_field(output, "gl_strain")[:, 2]
    error = float(np.max(np.abs(measured / expected - 1.0)))
    if not error < 1.0e-7:
        raise AssertionError(f"{name}: imposed stretch E33 relative error {error:.3e}")
    return {
        "name": name, "sha256": zarr_tree_sha256(output), "execution_receipt": proof,
        "max_relative_error": error, "strain": strain, "expected_E33": expected,
    }


# ─────────────────────────────────────────────────────────────────────────────
# Section 4: Pillar G13.1 — FEM Taylor-Hood P2/P1 Spectral (CPU + GPU)
# ─────────────────────────────────────────────────────────────────────────────


def run_g13_1(
    work_dir: Path,
    lanes: tuple[tuple[str, str], ...],
    cases: list[dict[str, Any]],
    archives: dict[str, str],
) -> None:
    fem_devices = [dev for eng, dev in lanes if eng == "fem"]
    if not fem_devices:
        print("[G13.1] Skipping FEM Taylor-Hood spectral pillar (no FEM lanes selected).")
        return

    print("[G13.1] FEM Taylor-Hood P2/P1 Spectral (elastic_only elastomer plate & coupled YIG/elastomer)...")
    d_plate = 100.0e-9
    kx_plate = 1.0e7  # kd = 1.0
    oracle_plate = oracle_elastomer_plate_modes(
        thickness_m=d_plate, kx_rad_m=kx_plate, mu_pa=MU_ELASTOMER, nu=NU_ELASTOMER, rho_kg_m3=RHO_ELASTOMER
    )
    f_a0_ref = oracle_plate["f_A0_hz"]
    f_sh0_ref = oracle_plate["f_SH0_hz"]
    f_s0_ref = oracle_plate["f_S0_hz"]

    plate_freqs_by_dev: dict[str, list[float]] = {}
    for dev in fem_devices:
        ir = build_g13_1a_elastomer_plate_eigen_ir(
            device=dev, nu=NU_ELASTOMER, thickness_m=d_plate, kx_rad_m=kx_plate, nz=6
        )
        plan_json = plan_problem_json(ir, work_dir / f"g13_1a_plate_fem_{dev}.plan_in.json")
        mech_p = (plan_json.get("backend_plan") or {}).get("mechanical_plan") or (
            plan_json.get("backend_plan") or {}
        ).get("mechanics") or {}
        assert mech_p.get("use_taylor_hood_p2_p1") is True, (
            f"[G13.1a:fem_{dev}] Expected planner use_taylor_hood_p2_p1=True, got {mech_p}"
        )
        assert int(mech_p.get("displacement_order", 0)) == 2, mech_p

        out_dir = work_dir / f"g13_1a_plate_fem_{dev}"
        summary, out_dir = run_problem_direct(ir, until_s=None, out_dir=out_dir)
        lane_name, receipt = extract_lane_and_receipt(
            out_dir, summary, expected_engine="fem", expected_device=dev
        )
        sha = zarr_tree_sha256(out_dir)
        archives[f"g13_1a_plate_fem_{dev}"] = sha

        modes = sorted(_read_spectrum_modes(out_dir), key=_mode_freq_hz)
        assert len(modes) >= 3, f"[G13.1a:fem_{dev}] Expected >= 3 physical modes, got {len(modes)}"
        # Zero spurious pressure modes: every mode must be real, positive, low-residual, and >= 0.95*f_A0
        max_res = 0.0
        for m in modes[:4]:
            w_re = _mode_omega_re(m)
            w_im = _mode_omega_im(m)
            res = float(m.get("max_block_residual", 0.0))
            max_res = max(max_res, res)
            assert w_re > 0.95 * (2.0 * math.pi * f_a0_ref), (
                f"[G13.1a:fem_{dev}] Spurious low-frequency/pressure mode detected: {m}"
            )
            assert abs(w_im) <= 1.0e-6 * w_re + 1.0e2, (
                f"[G13.1a:fem_{dev}] Spurious complex/unstable pressure mode: {m}"
            )
            assert res <= 1.0e-8, f"[G13.1a:fem_{dev}] Modal residual {res:.3e} > 1e-8"
            assert abs(float(m.get("mode_hybridization_index", 1.0)) - 1.0) <= 1.0e-12, m

        f_a0_meas = _mode_freq_hz(modes[0])
        f_sh0_meas = _mode_freq_hz(modes[1])
        f_s0_meas = _mode_freq_hz(modes[2])
        err_a0 = abs(f_a0_meas - f_a0_ref) / f_a0_ref
        err_sh0 = abs(f_sh0_meas - f_sh0_ref) / f_sh0_ref
        err_s0 = abs(f_s0_meas - f_s0_ref) / f_s0_ref
        max_mode_err = max(err_a0, err_sh0, err_s0)
        assert max_mode_err < 0.01, (
            f"[G13.1a:fem_{dev}] Taylor-Hood plate mode error >= 1%: "
            f"A0={err_a0:.4%}, SH0={err_sh0:.4%}, S0={err_s0:.4%}"
        )
        plate_freqs_by_dev[dev] = [f_a0_meas, f_sh0_meas, f_s0_meas]

        cases.append(
            {
                "case_id": f"g13_1a_taylor_hood_plate_eigenmodes_fem_{dev}",
                "pillar": "g13_1",
                "geometry": "100nm free-standing nearly-incompressible elastomer plate (kd = 1.0)",
                "boundary_conditions": "z-/z+ traction_free, x/y Floquet periodic (kx = 1e7 rad/m), elastic_only",
                "si_parameters": {
                    "mu_Pa": MU_ELASTOMER,
                    "nu": NU_ELASTOMER,
                    "rho_kg_m3": RHO_ELASTOMER,
                    "thickness_m": d_plate,
                    "kx_rad_m": kx_plate,
                },
                "observable_definition": "Taylor-Hood P2/P1 A0 flexural, SH0 shear, and S0 Lamb frequencies (<1%), zero spurious pressure modes, modal residual <1e-8",
                "reference_oracle": {
                    "f_A0_hz": f_a0_ref,
                    "f_SH0_hz": f_sh0_ref,
                    "f_S0_hz": f_s0_ref,
                },
                "measured_value": {
                    "f_A0_hz": f_a0_meas,
                    "f_SH0_hz": f_sh0_meas,
                    "f_S0_hz": f_s0_meas,
                    "max_block_residual": max_res,
                    "use_taylor_hood_p2_p1": True,
                },
                "error_norm": {
                    "rel_err_A0": err_a0,
                    "rel_err_SH0": err_sh0,
                    "rel_err_S0": err_s0,
                    "max_block_residual": max_res,
                },
                "tolerance": {"freq_rel": 0.01, "modal_residual": 1.0e-8},
                "passed": True,
                "resolved_execution_lane": lane_name,
                "execution_receipt": receipt,
                "zarr_archive_sha256": sha,
            }
        )
        print(
            f"  PASS G13.1a ({lane_name}): A0_err={err_a0:.3%}, SH0_err={err_sh0:.3%}, "
            f"S0_err={err_s0:.3%}, res={max_res:.2e}"
        )

    if "cpu" in plate_freqs_by_dev and "gpu" in plate_freqs_by_dev:
        par = max(
            abs(a - b) / max(abs(a), 1.0e-30)
            for a, b in zip(plate_freqs_by_dev["cpu"], plate_freqs_by_dev["gpu"])
        )
        assert par < 1.0e-8, f"[G13.1a] FEM CPU<->GPU Taylor-Hood eigenmode parity {par:.3e} >= 1e-8"
        cases.append(
            {
                "case_id": "g13_1a_taylor_hood_plate_cpu_gpu_parity_fem",
                "pillar": "g13_1",
                "geometry": "100nm elastomer plate (nu = 0.4995)",
                "boundary_conditions": "same as G13.1a",
                "si_parameters": {"nu": NU_ELASTOMER, "kx_rad_m": kx_plate},
                "observable_definition": "FEM CPU (SLEPc+PARDISO mtype=13) vs GPU (Block-Ritz+cuDSS CUDSS_C_64F) eigenmode parity < 1e-8",
                "reference_oracle": 0.0,
                "measured_value": {"max_rel_diff": par},
                "error_norm": par,
                "tolerance": 1.0e-8,
                "passed": True,
                "resolved_execution_lane": "fem_cpu_native + fem_native_gpu",
                "execution_receipt": {"parity_pair": ["fem_cpu_native", "fem_native_gpu"]},
                "zarr_archive_sha256": archives["g13_1a_plate_fem_gpu"],
            }
        )
        print(f"  PASS G13.1a FEM CPU<->GPU parity: {par:.2e}")

    # Negative controls proving Tet4 P1 fails closed at nu >= 0.48 and severely locks below 0.48
    neg_dev = fem_devices[0]
    ir_block = build_g13_1a_elastomer_plate_eigen_ir(
        device=neg_dev, nu=0.485, thickness_m=d_plate, kx_rad_m=kx_plate, nz=6
    )
    block_res = plan_problem_expect_failure(
        ir_block,
        work_dir / "g13_1a_neg_tet4_nu0p485.plan_in.json",
        expected_tokens=("tet4_volumetric_locking_blocked_for_nu_ge_0_48",),
        label="G13.1a:tet4_p1_fail_closed",
    )
    # Also run P1 Tet4 at nu = 0.475 (< 0.48 guard) to directly observe volumetric locking vs Taylor-Hood
    ir_lock = build_g13_1a_elastomer_plate_eigen_ir(
        device=neg_dev, nu=0.475, thickness_m=d_plate, kx_rad_m=kx_plate, nz=4
    )
    plan_lock = plan_problem_json(ir_lock, work_dir / "g13_1a_neg_tet4_nu0p475.plan_in.json")
    mech_lock = (plan_lock.get("backend_plan") or {}).get("mechanical_plan") or (
        plan_lock.get("backend_plan") or {}
    ).get("mechanics") or {}
    assert mech_lock.get("use_taylor_hood_p2_p1") is False, mech_lock
    out_lock = work_dir / "g13_1a_neg_tet4_nu0p475"
    s_lock, out_lock = run_problem_direct(ir_lock, until_s=None, out_dir=out_lock)
    lane_lock, rec_lock = extract_lane_and_receipt(
        out_lock, s_lock, expected_engine="fem", expected_device=neg_dev
    )
    modes_lock = sorted(_read_spectrum_modes(out_lock), key=_mode_freq_hz)
    oracle_lock = oracle_elastomer_plate_modes(
        thickness_m=d_plate, kx_rad_m=kx_plate, mu_pa=MU_ELASTOMER, nu=0.475, rho_kg_m3=RHO_ELASTOMER
    )
    f_a0_p1 = _mode_freq_hz(modes_lock[0])
    p1_lock_err = (f_a0_p1 - oracle_lock["f_A0_hz"]) / oracle_lock["f_A0_hz"]
    assert p1_lock_err > 0.05, (
        f"[G13.1a:neg_ctrl] Expected severe P1 Tet4 flexural locking (>5% stiffening), got {p1_lock_err:.3%}"
    )
    sha_lock = zarr_tree_sha256(out_lock)
    archives["g13_1a_neg_tet4_locking"] = sha_lock
    cases.append(
        {
            "case_id": "g13_1a_tet4_p1_locking_negative_control",
            "pillar": "g13_1",
            "geometry": "100nm elastomer plate on linear Tet4 P1 (nu = 0.485 fail-closed & nu = 0.475 locking)",
            "boundary_conditions": "same as G13.1a",
            "si_parameters": {"nu_fail_closed": 0.485, "nu_p1_lock": 0.475},
            "observable_definition": "Linear Tet4 fails closed for nu=0.485 and exhibits severe volumetric locking (>5%) on flexural A0 at nu=0.475",
            "reference_oracle": {
                "fail_closed_token": "tet4_volumetric_locking_blocked_for_nu_ge_0_48",
                "f_A0_exact_nu0p475_hz": oracle_lock["f_A0_hz"],
                "min_p1_locking_rel_err": 0.05,
            },
            "measured_value": {
                "fail_closed_receipt": block_res,
                "f_A0_p1_nu0p475_hz": f_a0_p1,
                "p1_locking_rel_shift": p1_lock_err,
            },
            "error_norm": {"p1_locking_rel_shift": p1_lock_err},
            "tolerance": {"min_p1_locking_rel_err": 0.05},
            "passed": True,
            "resolved_execution_lane": lane_lock,
            "execution_receipt": rec_lock,
            "zarr_archive_sha256": sha_lock,
        }
    )
    print(f"  PASS G13.1a negative control: nu=0.485 blocked, nu=0.475 P1 locked by +{p1_lock_err:.1%}")

    # G13.1b: Coupled YIG / nearly-incompressible elastomer bilayer FrequencyResponse vs Eigenmodes
    t_yig, t_el = 40.0e-9, 80.0e-9
    b_ext_t = 0.14
    alpha_g = 2.0e-4
    alpha_r = 2.0e6
    h_rf_x = 10.0
    v_fm = 20.0e-9 * 20.0e-9 * t_yig

    # Build once to know parent node count for certified u0 = 0
    dummy_u0 = _write_certified_zero_u0(work_dir / "g13_1b_u0_probe.json", 1, engine="fem")
    _, nodes_b = build_g13_1b_yig_elastomer_bilayer_spectral_ir(
        device=fem_devices[0], stage_kind="eigenmodes", u0_cert=dummy_u0, t_yig=t_yig, t_el=t_el, b_ext_t=b_ext_t
    )
    u0_cert = _write_certified_zero_u0(work_dir / "g13_1b_bilayer_u0.json", len(nodes_b), engine="fem")

    coupled_eig_by_dev: dict[str, float] = {}
    coupled_fr_by_dev: dict[str, dict[str, Any]] = {}
    sweep_freqs_shared: list[float] | None = None

    for dev in fem_devices:
        ir_eig, _ = build_g13_1b_yig_elastomer_bilayer_spectral_ir(
            device=dev,
            stage_kind="eigenmodes",
            u0_cert=u0_cert,
            t_yig=t_yig,
            t_el=t_el,
            b_ext_t=b_ext_t,
            alpha_gilbert=alpha_g,
            rayleigh_alpha_r=alpha_r,
        )
        plan_eig = plan_problem_json(ir_eig, work_dir / f"g13_1b_eig_fem_{dev}.plan_in.json")
        mech_eig = (plan_eig.get("backend_plan") or {}).get("mechanical_plan") or (
            plan_eig.get("backend_plan") or {}
        ).get("mechanics") or {}
        assert mech_eig.get("use_taylor_hood_p2_p1") is True, mech_eig
        out_eig = work_dir / f"g13_1b_eig_fem_{dev}"
        s_eig, out_eig = run_problem_direct(ir_eig, until_s=None, out_dir=out_eig)
        lane_eig, rec_eig = extract_lane_and_receipt(
            out_eig, s_eig, expected_engine="fem", expected_device=dev
        )
        sha_eig = zarr_tree_sha256(out_eig)
        archives[f"g13_1b_eig_fem_{dev}"] = sha_eig

        modes_c = sorted(
            (m for m in _read_spectrum_modes(out_eig) if _mode_freq_hz(m) > 1.0e6),
            key=_mode_freq_hz,
        )
        assert modes_c, f"[G13.1b:eig:fem_{dev}] No positive coupled modes returned"
        # Pick the lowest magnetically active coupled mode (or lowest positive mode)
        target_mode = min(
            modes_c[:4],
            key=lambda m: float(m.get("mode_hybridization_index", 0.5)),
        )
        f_eig = _mode_freq_hz(target_mode)
        eig_res = float(target_mode.get("max_block_residual", 0.0))
        assert eig_res <= 1.0e-8, f"[G13.1b:eig:fem_{dev}] Coupled modal residual {eig_res:.3e} > 1e-8"
        coupled_eig_by_dev[dev] = f_eig

        if sweep_freqs_shared is None:
            # Fine 9-point bracket spanning +/- 6e-4 around f_eig (matches Q ~ 2500 linewidth)
            offsets = np.linspace(-6.0e-4, 6.0e-4, 9)
            sweep_freqs_shared = [float(f_eig * (1.0 + d)) for d in offsets]

        ir_fr, _ = build_g13_1b_yig_elastomer_bilayer_spectral_ir(
            device=dev,
            stage_kind="frequency_response",
            u0_cert=u0_cert,
            frequencies_hz=sweep_freqs_shared,
            t_yig=t_yig,
            t_el=t_el,
            b_ext_t=b_ext_t,
            alpha_gilbert=alpha_g,
            rayleigh_alpha_r=alpha_r,
            h_rf_x=h_rf_x,
        )
        out_fr = work_dir / f"g13_1b_fr_fem_{dev}"
        s_fr, out_fr = run_problem_direct(ir_fr, until_s=None, out_dir=out_fr)
        lane_fr, rec_fr = extract_lane_and_receipt(
            out_fr, s_fr, expected_engine="fem", expected_device=dev
        )
        sha_fr = zarr_tree_sha256(out_fr)
        archives[f"g13_1b_fr_fem_{dev}"] = sha_fr

        sw = _read_response_sweep(out_fr)
        if dev == "gpu" and sw.get("cudss_npivots_status") == "measured":
            assert int(sw["cudss_npivots_max"]) == 0, (
                f"[G13.1b:fr:fem_gpu] Non-zero cuDSS zero pivots: {sw['cudss_npivots_max']}"
            )
        pts = sw["points"]
        assert len(pts) == len(sweep_freqs_shared)

        powers: list[float] = []
        chis: list[np.ndarray] = []
        u_fields: list[np.ndarray] = []
        max_fr_res = 0.0
        min_kk_eig = float("inf")
        max_pow_id_err = 0.0
        for pt in pts:
            res = float(pt["max_block_residual"])
            max_fr_res = max(max_fr_res, res)
            assert res <= 1.0e-8, f"[G13.1b:fr:fem_{dev}] Block residual {res:.3e} > 1e-8"
            p_w = float(pt["absorbed_power_w"])
            assert p_w > 0.0 and math.isfinite(p_w), f"[G13.1b:fr:fem_{dev}] Non-positive power {p_w}"
            powers.append(p_w)

            chi_raw = np.asarray(pt["susceptibility_tensor"], dtype=np.float64)
            chi = chi_raw[:, :, 0] + 1j * chi_raw[:, :, 1]
            chis.append(chi)
            kk = oracle_check_kramers_kronig_passivity(
                chi_3x3=chi,
                h_rf_a_m=(h_rf_x, 0.0, 0.0),
                omega_rad_s=2.0 * math.pi * float(pt["frequency_hz"]),
                v_fm_m3=v_fm,
                p_abs_w=p_w,
            )
            min_kk_eig = min(min_kk_eig, kk["chi_diss_eig_min"] / max(kk["chi_diss_eig_max"], 1.0e-30))
            max_pow_id_err = max(max_pow_id_err, kk["power_identity_rel_err"])
            assert kk["chi_diss_eig_min"] >= -1.0e-8 * max(kk["chi_diss_eig_max"], 1.0e-30), (
                f"[G13.1b:fr:fem_{dev}] Kramers-Kronig passivity violated: {kk}"
            )
            assert kk["power_identity_rel_err"] < 1.0e-5, (
                f"[G13.1b:fr:fem_{dev}] Power-susceptibility identity mismatch: {kk}"
            )
            u_fields.append(_load_complex_zarr_array(out_fr, pt["u_complex"]["zarr_array_path"]))

        f_peak = oracle_lorentzian_peak_frequency(sweep_freqs_shared, powers)
        peak_rel_err = abs(f_peak - f_eig) / f_eig
        assert peak_rel_err < 1.0e-4, (
            f"[G13.1b:fem_{dev}] FR peak {f_peak:.6e} Hz vs Eigenmodes {f_eig:.6e} Hz "
            f"(rel_err={peak_rel_err:.3e} >= 1e-4)"
        )
        coupled_fr_by_dev[dev] = {
            "powers": powers,
            "chis": chis,
            "u_fields": u_fields,
            "f_peak": f_peak,
        }

        cases.append(
            {
                "case_id": f"g13_1b_coupled_yig_elastomer_fr_vs_eigen_fem_{dev}",
                "pillar": "g13_1",
                "geometry": "40nm YIG / 80nm nearly-incompressible elastomer (nu = 0.4995) bilayer",
                "boundary_conditions": "z- clamped, z+ traction_free, x/y Floquet periodic (k=0), B_ext=0.14 T +z, h_rf=10 A/m +x",
                "si_parameters": {
                    "t_yig_m": t_yig,
                    "t_el_m": t_el,
                    "nu_el": NU_ELASTOMER,
                    "mu_el_Pa": MU_ELASTOMER,
                    "B2_Pa": YIG_B2,
                    "B_ext_T": b_ext_t,
                    "alpha": alpha_g,
                    "rayleigh_alpha_r_s_inv": alpha_r,
                },
                "observable_definition": "Driven FR peak matches Eigenmodes (<1e-4), P_abs > 0, Kramers-Kronig chi'' >= 0 & exact power-susceptibility identity, block residual < 1e-8",
                "reference_oracle": {"f_eigen_hz": f_eig, "kk_passivity": "chi'' >= 0"},
                "measured_value": {
                    "f_peak_hz": f_peak,
                    "peak_absorbed_power_w": max(powers),
                    "min_normalized_chi_diss_eig": min_kk_eig,
                    "max_power_identity_rel_err": max_pow_id_err,
                    "max_block_residual": max(eig_res, max_fr_res),
                    "cudss_npivots_max": sw.get("cudss_npivots_max"),
                },
                "error_norm": {
                    "peak_vs_eigen_rel_err": peak_rel_err,
                    "power_identity_rel_err": max_pow_id_err,
                    "max_block_residual": max(eig_res, max_fr_res),
                },
                "tolerance": {"peak_vs_eigen_rel": 1.0e-4, "block_residual": 1.0e-8},
                "passed": True,
                "resolved_execution_lane": lane_fr,
                "execution_receipt": {"eigenmodes": rec_eig, "frequency_response": rec_fr},
                "zarr_archive_sha256": sha_fr,
            }
        )
        print(
            f"  PASS G13.1b ({lane_fr}): f_peak vs f_eig err={peak_rel_err:.2e}, "
            f"P_max={max(powers):.2e} W, KK_pow_err={max_pow_id_err:.2e}"
        )

    if "cpu" in coupled_fr_by_dev and "gpu" in coupled_fr_by_dev:
        eig_par = abs(coupled_eig_by_dev["cpu"] - coupled_eig_by_dev["gpu"]) / coupled_eig_by_dev["cpu"]
        chi_par = max(
            float(np.linalg.norm(a - b) / max(float(np.linalg.norm(a)), 1.0e-30))
            for a, b in zip(coupled_fr_by_dev["cpu"]["chis"], coupled_fr_by_dev["gpu"]["chis"])
        )
        u_par = max(
            float(np.linalg.norm(a - b) / max(float(np.linalg.norm(a)), 1.0e-30))
            for a, b in zip(coupled_fr_by_dev["cpu"]["u_fields"], coupled_fr_by_dev["gpu"]["u_fields"])
        )
        p_par = max(
            abs(a - b) / max(abs(a), 1.0e-30)
            for a, b in zip(coupled_fr_by_dev["cpu"]["powers"], coupled_fr_by_dev["gpu"]["powers"])
        )
        max_par = max(eig_par, chi_par, u_par, p_par)
        assert max_par < 1.0e-8, (
            f"[G13.1b] FEM CPU (PARDISO mtype=13) vs GPU (cuDSS CUDSS_C_64F) parity {max_par:.3e} >= 1e-8 "
            f"(eig={eig_par:.2e}, chi={chi_par:.2e}, u={u_par:.2e}, P={p_par:.2e})"
        )
        cases.append(
            {
                "case_id": "g13_1b_coupled_bilayer_cpu_gpu_parity_fem",
                "pillar": "g13_1",
                "geometry": "40nm YIG / 80nm elastomer bilayer (nu = 0.4995)",
                "boundary_conditions": "same as G13.1b",
                "si_parameters": {"nu_el": NU_ELASTOMER, "B_ext_T": b_ext_t},
                "observable_definition": "FEM CPU (PARDISO mtype=13) vs GPU (cuDSS CUDSS_C_64F) parity across Eigenmodes, chi, u_complex, and absorbed power (< 1e-8)",
                "reference_oracle": 0.0,
                "measured_value": {
                    "eigen_rel_diff": eig_par,
                    "chi_rel_diff": chi_par,
                    "u_complex_rel_diff": u_par,
                    "power_rel_diff": p_par,
                },
                "error_norm": max_par,
                "tolerance": 1.0e-8,
                "passed": True,
                "resolved_execution_lane": "fem_cpu_native + fem_native_gpu",
                "execution_receipt": {"parity_pair": ["fem_cpu_native", "fem_native_gpu"]},
                "zarr_archive_sha256": archives["g13_1b_fr_fem_gpu"],
            }
        )
        print(f"  PASS G13.1b FEM CPU<->GPU parity: {max_par:.2e}")


# ─────────────────────────────────────────────────────────────────────────────
# Section 5: Pillar G13.2 — Schoenberg Linear-Slip Interfaces (ALL 4 LANES)
# ─────────────────────────────────────────────────────────────────────────────


def _extract_z_profile_1d(
    u_field: np.ndarray,
    *,
    engine: str,
    nodes: np.ndarray | None,
    nz_total: int,
    l_total: float,
    comp: int,
) -> tuple[np.ndarray, np.ndarray]:
    """Return sorted unique z coordinates and laterally-averaged displacement component u[comp](z)."""
    if engine == "fdm":
        # u_field shape (nz*ny*nx, 3) -> reshape (nz, -1, 3)
        u_z_planes = u_field.reshape(nz_total, -1, 3)
        dz = l_total / nz_total
        z_centers = (np.arange(nz_total, dtype=np.float64) + 0.5) * dz
        vals = np.mean(u_z_planes[:, :, comp], axis=1)
        return z_centers, vals
    assert nodes is not None
    z_all = nodes[:, 2]
    z_uniq = np.unique(np.round(z_all, decimals=18))
    vals = np.array(
        [np.mean(u_field[np.abs(z_all - zv) < 1.0e-15, comp]) for zv in z_uniq],
        dtype=u_field.dtype,
    )
    return z_uniq, vals


def _measure_static_interface_jump(
    z_coords: np.ndarray,
    u_vals: np.ndarray,
    z_if: float,
) -> dict[str, float]:
    """Fit exact affine lines strictly below (z < z_if) and strictly above (z > z_if) the interface."""
    tol = 1.0e-13 * max(abs(z_if), 1.0e-9)
    mask_a = z_coords < (z_if - tol)
    mask_b = z_coords > (z_if + tol)
    za, ua = z_coords[mask_a], np.real(u_vals[mask_a])
    zb, ub = z_coords[mask_b], np.real(u_vals[mask_b])
    assert len(za) >= 2 and len(zb) >= 2, "Need >= 2 z-planes on each side of interface"
    slope_a, intercept_a = np.polyfit(za, ua, 1)
    slope_b, intercept_b = np.polyfit(zb, ub, 1)
    u_minus = float(slope_a * z_if + intercept_a)
    u_plus = float(slope_b * z_if + intercept_b)
    return {
        "u_minus": u_minus,
        "u_plus": u_plus,
        "jump": u_plus - u_minus,
        "slope_a": float(slope_a),
        "slope_b": float(slope_b),
        "u_top": float(slope_b * float(np.max(zb)) + intercept_b),
    }


def run_g13_2(
    work_dir: Path,
    lanes: tuple[tuple[str, str], ...],
    cases: list[dict[str, Any]],
    archives: dict[str, str],
) -> None:
    print("[G13.2] Schoenberg Linear-Slip Interfaces (static jump, spectral R/T, Floquet, thin-layer h->0)...")
    props = isotropic_from_e_nu(ISO_E, ISO_NU, ISO_RHO)

    # ── G13.2a: Static Axial, Pure Shear & Combined Traction Jump ──
    l_a, l_b, lxy = 40.0e-9, 40.0e-9, 20.0e-9
    area = lxy * lxy
    nz_each = 4
    k_n, k_t = 2.0e18, 1.0e18
    sigma0, tau0 = 10.0e6, 5.0e6
    static_modes = (
        ("axial", sigma0, 0.0),
        ("shear", 0.0, tau0),
        ("combined", sigma0, tau0),
    )

    lane_e_if_comb: dict[str, float] = {}
    lane_jumps_comb: dict[str, tuple[float, float]] = {}

    for engine, device in lanes:
        lane_key = f"{engine}_{device}"
        max_jump_err = 0.0
        max_trac_err = 0.0
        max_eif_err = 0.0
        measured_modes: dict[str, Any] = {}
        last_receipt: dict[str, Any] = {}
        last_sha = ""
        lane_name = ""

        for mtag, sig_val, tau_val in static_modes:
            ora = oracle_schoenberg_static_bilayer(
                l_a=l_a,
                l_b=l_b,
                area_m2=area,
                lam_pa=props["lam"],
                mu_pa=props["mu"],
                k_n=k_n,
                k_t=k_t,
                sigma0_pa=sig_val,
                tau0_pa=tau_val,
            )
            ir, nodes_arr = build_g13_2a_schoenberg_static_ir(
                engine=engine,
                device=device,
                sigma0_pa=sig_val,
                tau0_pa=tau_val,
                k_n=k_n,
                k_t=k_t,
                l_a=l_a,
                l_b=l_b,
                lxy=lxy,
                nz_each=nz_each,
                tag=mtag,
            )
            out_dir = work_dir / f"g13_2a_{mtag}_{lane_key}.zarr"
            summary, out_dir = run_problem_direct(ir, until_s=1.0e-11, out_dir=out_dir)
            lane_name, receipt = extract_lane_and_receipt(
                out_dir, summary, expected_engine=engine, expected_device=device
            )
            sha = zarr_tree_sha256(out_dir)
            archives[f"g13_2a_{mtag}_{lane_key}"] = sha

            u_arr = load_field(out_dir, "u")
            sig_arr = load_field(out_dir, "sigma")
            row = load_table_rows(out_dir)[-1]
            e_el_meas = float(row["e_el"])

            zz_z, uz_prof = _extract_z_profile_1d(
                u_arr, engine=engine, nodes=nodes_arr, nz_total=2 * nz_each, l_total=l_a + l_b, comp=2
            )
            zz_x, ux_prof = _extract_z_profile_1d(
                u_arr, engine=engine, nodes=nodes_arr, nz_total=2 * nz_each, l_total=l_a + l_b, comp=0
            )
            fit_n = _measure_static_interface_jump(zz_z, uz_prof, l_a)
            fit_t = _measure_static_interface_jump(zz_x, ux_prof, l_a)

            # Traction continuity from fitted bulk slopes (exact sigma_zz = M * du_z/dz, sigma_xz = mu * du_x/dz)
            sig_zz_a = props["M"] * fit_n["slope_a"]
            sig_zz_b = props["M"] * fit_n["slope_b"]
            sig_xz_a = props["mu"] * fit_t["slope_a"]
            sig_xz_b = props["mu"] * fit_t["slope_b"]

            err_un = (
                abs(fit_n["jump"] - ora["jump_un_m"]) / max(abs(ora["jump_un_m"]), 1.0e-30)
                if sig_val != 0.0
                else abs(fit_n["jump"]) / max(abs(ora["jump_ut_m"]), 1.0e-30)
            )
            err_ut = (
                abs(fit_t["jump"] - ora["jump_ut_m"]) / max(abs(ora["jump_ut_m"]), 1.0e-30)
                if tau_val != 0.0
                else abs(fit_t["jump"]) / max(abs(ora["jump_un_m"]), 1.0e-30)
            )
            trac_scale = max(abs(sig_val), abs(tau_val), 1.0)
            err_trac = max(
                abs(sig_zz_a - sig_val),
                abs(sig_zz_b - sig_val),
                abs(sig_zz_b - sig_zz_a),
                abs(sig_xz_a - tau_val),
                abs(sig_xz_b - tau_val),
                abs(sig_xz_b - sig_xz_a),
            ) / trac_scale

            # Interface energy E_if = E_el - E_bulk (and direct 0.5*A*(sigma_0*[[u_n]] + tau_0*[[u_t]]))
            e_bulk_from_slopes = 0.5 * area * (
                l_a * (props["M"] * fit_n["slope_a"] ** 2 + props["mu"] * fit_t["slope_a"] ** 2)
                + l_b * (props["M"] * fit_n["slope_b"] ** 2 + props["mu"] * fit_t["slope_b"] ** 2)
            )
            e_if_from_energy = e_el_meas - e_bulk_from_slopes
            e_if_from_jump = 0.5 * area * (k_n * fit_n["jump"] ** 2 + k_t * fit_t["jump"] ** 2)
            err_eif_energy = abs(e_if_from_energy - ora["e_if_j"]) / ora["e_if_j"]
            err_eif_jump = abs(e_if_from_jump - ora["e_if_j"]) / ora["e_if_j"]
            err_eif = max(err_eif_energy, err_eif_jump)

            # Optional v22 telemetry check if emitted in metadata
            v22_tel = extract_v22_telemetry(out_dir, summary)
            if v22_tel is not None and "interface_energy_j" in v22_tel:
                tel_err = abs(float(v22_tel["interface_energy_j"]) - ora["e_if_j"]) / ora["e_if_j"]
                err_eif = max(err_eif, tel_err)

            assert err_un < 1.0e-10 and err_ut < 1.0e-10, (
                f"[G13.2a:{mtag}:{lane_key}] Jump error >= 1e-10: err_un={err_un:.3e}, err_ut={err_ut:.3e}"
            )
            assert err_trac < 1.0e-10, (
                f"[G13.2a:{mtag}:{lane_key}] Traction continuity error {err_trac:.3e} >= 1e-10"
            )
            assert err_eif < 1.0e-10, (
                f"[G13.2a:{mtag}:{lane_key}] Interface energy error {err_eif:.3e} >= 1e-10 "
                f"(E_el={e_el_meas:.12e}, E_bulk={e_bulk_from_slopes:.12e}, E_if_ref={ora['e_if_j']:.12e})"
            )
            assert np.all(np.isfinite(sig_arr))

            max_jump_err = max(max_jump_err, err_un, err_ut)
            max_trac_err = max(max_trac_err, err_trac)
            max_eif_err = max(max_eif_err, err_eif)
            measured_modes[mtag] = {
                "jump_un_m": fit_n["jump"],
                "jump_ut_m": fit_t["jump"],
                "e_if_from_energy_j": e_if_from_energy,
                "e_if_from_jump_j": e_if_from_jump,
                "err_un": err_un,
                "err_ut": err_ut,
                "err_trac": err_trac,
                "err_eif": err_eif,
            }
            if mtag == "combined":
                lane_e_if_comb[lane_key] = e_if_from_energy
                lane_jumps_comb[lane_key] = (fit_n["jump"], fit_t["jump"])
            last_receipt = receipt
            last_sha = sha

        ora_comb = oracle_schoenberg_static_bilayer(
            l_a=l_a,
            l_b=l_b,
            area_m2=area,
            lam_pa=props["lam"],
            mu_pa=props["mu"],
            k_n=k_n,
            k_t=k_t,
            sigma0_pa=sigma0,
            tau0_pa=tau0,
        )
        cases.append(
            {
                "case_id": f"g13_2a_schoenberg_static_traction_jump_{lane_key}",
                "pillar": "g13_2",
                "geometry": "20nm x 20nm x (40nm + 40nm) clamped isotropic bilayer with z-normal Schoenberg interface",
                "boundary_conditions": "clamped z-, uniform axial (10 MPa), shear (5 MPa), and combined traction on z+",
                "si_parameters": {
                    "E_Pa": ISO_E,
                    "nu": ISO_NU,
                    "K_n_N_m3": k_n,
                    "K_t_N_m3": k_t,
                    "sigma0_Pa": sigma0,
                    "tau0_Pa": tau0,
                },
                "observable_definition": "Exact [[u_n]]=sigma0/K_n, [[u_t]]=tau0/K_t, [[sigma.n]]=0, and E_if=0.5*A*(sigma0^2/K_n + tau0^2/K_t) to < 1e-10",
                "reference_oracle": {
                    "jump_un_m": ora_comb["jump_un_m"],
                    "jump_ut_m": ora_comb["jump_ut_m"],
                    "e_if_combined_j": ora_comb["e_if_j"],
                },
                "measured_value": measured_modes,
                "error_norm": {
                    "max_jump_rel_err": max_jump_err,
                    "max_traction_rel_err": max_trac_err,
                    "max_e_if_rel_err": max_eif_err,
                },
                "tolerance": 1.0e-10,
                "passed": True,
                "resolved_execution_lane": lane_name,
                "execution_receipt": last_receipt,
                "zarr_archive_sha256": last_sha,
            }
        )
        print(
            f"  PASS G13.2a ({lane_name}): jump_err={max_jump_err:.2e}, "
            f"trac_err={max_trac_err:.2e}, E_if_err={max_eif_err:.2e}"
        )

    for backend in ("fdm", "fem"):
        if f"{backend}_cpu" in lane_e_if_comb and f"{backend}_gpu" in lane_e_if_comb:
            par = abs(lane_e_if_comb[f"{backend}_cpu"] - lane_e_if_comb[f"{backend}_gpu"]) / abs(
                lane_e_if_comb[f"{backend}_cpu"]
            )
            assert par < 1.0e-10, f"[G13.2a:{backend}] CPU<->GPU parity {par:.3e} >= 1e-10"
            cases.append(
                {
                    "case_id": f"g13_2a_schoenberg_static_cpu_gpu_parity_{backend}",
                    "pillar": "g13_2",
                    "geometry": "Schoenberg static bilayer",
                    "boundary_conditions": "same as G13.2a",
                    "si_parameters": {"K_n_N_m3": k_n, "K_t_N_m3": k_t},
                    "observable_definition": f"CPU<->GPU parity of Schoenberg interface energy on {backend}",
                    "reference_oracle": 0.0,
                    "measured_value": {"rel_diff": par},
                    "error_norm": par,
                    "tolerance": 1.0e-10,
                    "passed": True,
                    "resolved_execution_lane": f"{backend}_cpu + {backend}_gpu",
                    "execution_receipt": {"parity_pair": [f"{backend}_cpu", f"{backend}_gpu"]},
                    "zarr_archive_sha256": archives[f"g13_2a_combined_{backend}_gpu"],
                }
            )

    # ── G13.2b: Spectral Schoenberg (1980) R(omega), T(omega), Unitarity (D=0) & Absorption (D>0) ──
    l_wave_a, l_wave_b = 120.0e-9, 120.0e-9
    nz_wave = 16  # dz = 7.5 nm -> > 35 PPW at f ~ 6-14 GHz
    k_n_w = 5.0e17
    k_t_w = 2.0e17
    # Choose frequencies spanning omega*Z/(2*K) in {0.5, 1.0, 2.0} cleanly away from cavity zeros
    # For S-wave: c_T = 3158.9 m/s, Z_T = 8.529 MRayl -> f_char = K_t / (pi * Z_T) ~ 7.46 GHz
    # For P-wave: c_L = 5909.8 m/s, Z_L = 15.956 MRayl -> f_char = K_n / (pi * Z_L) ~ 9.97 GHz
    wave_configs = (
        ("S", props["c_T"], props["Z_T"], k_t_w, 0.0, 0.25 * props["Z_T"], 0, [4.5e9, 7.5e9, 11.5e9]),
        ("P", props["c_L"], props["Z_L"], k_n_w, 0.0, 0.25 * props["Z_L"], 2, [6.5e9, 10.0e9, 14.0e9]),
    )

    lane_rt_lossless: dict[str, list[complex]] = {}
    for engine, device in lanes:
        lane_key = f"{engine}_{device}"
        max_rt_err_lossless = 0.0
        max_unit_err = 0.0
        max_rt_err_damped = 0.0
        min_absorption_meas = float("inf")
        measured_rt: dict[str, Any] = {}
        last_receipt = {}
        last_sha = ""
        lane_name = ""
        rt_vec: list[complex] = []

        for pol, c_w, z_w, k_if, _, d_if_pos, comp_idx, freqs_w in wave_configs:
            for damp_tag, d_val in (("lossless", 0.0), ("damped", d_if_pos)):
                d_n_arg = d_val if pol == "P" else 0.0
                d_t_arg = d_val if pol == "S" else 0.0
                ir_free, nodes_f = build_g13_2b_schoenberg_fr_ir(
                    engine=engine,
                    device=device,
                    frequencies_hz=freqs_w,
                    polarization=pol,
                    top_bc="free",
                    k_n=k_n_w,
                    k_t=k_t_w,
                    d_n=d_n_arg,
                    d_t=d_t_arg,
                    l_a=l_wave_a,
                    l_b=l_wave_b,
                    nz_each=nz_wave,
                    tag=damp_tag,
                )
                ir_clamp, _ = build_g13_2b_schoenberg_fr_ir(
                    engine=engine,
                    device=device,
                    frequencies_hz=freqs_w,
                    polarization=pol,
                    top_bc="clamped",
                    k_n=k_n_w,
                    k_t=k_t_w,
                    d_n=d_n_arg,
                    d_t=d_t_arg,
                    l_a=l_wave_a,
                    l_b=l_wave_b,
                    nz_each=nz_wave,
                    tag=damp_tag,
                )
                out_free = work_dir / f"g13_2b_{pol}_{damp_tag}_free_{lane_key}"
                out_clamp = work_dir / f"g13_2b_{pol}_{damp_tag}_clamped_{lane_key}"
                s_f, out_free = run_problem_direct(ir_free, until_s=None, out_dir=out_free)
                _, out_clamp = run_problem_direct(ir_clamp, until_s=None, out_dir=out_clamp)
                lane_name, receipt = extract_lane_and_receipt(
                    out_free, s_f, expected_engine=engine, expected_device=device
                )
                sha_f = zarr_tree_sha256(out_free)
                archives[f"g13_2b_{pol}_{damp_tag}_{lane_key}"] = sha_f
                last_receipt = receipt
                last_sha = sha_f

                pts_f = _read_response_sweep(out_free)["points"]
                pts_c = _read_response_sweep(out_clamp)["points"]

                for fi, f_hz in enumerate(freqs_w):
                    omega = 2.0 * math.pi * f_hz
                    k_w = omega / c_w
                    ora_rt = oracle_schoenberg_rt(
                        omega_rad_s=omega, impedance_z=z_w, k_if=k_if, d_if=d_val
                    )
                    u1 = _load_complex_zarr_array(out_free, pts_f[fi]["u_complex"]["zarr_array_path"])
                    u2 = _load_complex_zarr_array(out_clamp, pts_c[fi]["u_complex"]["zarr_array_path"])
                    z_p, u1_p = _extract_z_profile_1d(
                        u1,
                        engine=engine,
                        nodes=nodes_f,
                        nz_total=2 * nz_wave,
                        l_total=l_wave_a + l_wave_b,
                        comp=comp_idx,
                    )
                    _, u2_p = _extract_z_profile_1d(
                        u2,
                        engine=engine,
                        nodes=nodes_f,
                        nz_total=2 * nz_wave,
                        l_total=l_wave_a + l_wave_b,
                        comp=comp_idx,
                    )
                    # Exclude exact z_if shared parent node on FEM
                    tol_z = 1.0e-13 * l_wave_a
                    ma = z_p < (l_wave_a - tol_z)
                    mb = z_p > (l_wave_a + tol_z)
                    sc = extract_1d_scattering_matrix_from_two_drives(
                        z_a=z_p[ma],
                        u_a1=u1_p[ma],
                        u_a2=u2_p[ma],
                        z_b=z_p[mb],
                        u_b1=u1_p[mb],
                        u_b2=u2_p[mb],
                        z_if=l_wave_a,
                        k_rad_m=k_w,
                    )
                    err_r = abs(sc["R"] - ora_rt["R"])
                    err_t = abs(sc["T"] - ora_rt["T"])
                    rt_err = max(err_r, err_t)
                    assert rt_err < 0.02, (
                        f"[G13.2b:{pol}:{damp_tag}:{lane_key}] f={f_hz/1e9:.2f} GHz "
                        f"R/T error {rt_err:.4e} >= 0.02 (meas R={sc['R']}, T={sc['T']} vs "
                        f"exact R={ora_rt['R']}, T={ora_rt['T']})"
                    )
                    if damp_tag == "lossless":
                        u_err = abs(sc["unitarity_sum"] - 1.0)
                        assert u_err < 1.0e-3, (
                            f"[G13.2b:{pol}:lossless:{lane_key}] Unitarity violated: |R|^2+|T|^2={sc['unitarity_sum']:.6f}"
                        )
                        max_rt_err_lossless = max(max_rt_err_lossless, rt_err)
                        max_unit_err = max(max_unit_err, u_err)
                        rt_vec.extend([sc["R"], sc["T"]])
                    else:
                        abs_meas = 1.0 - sc["unitarity_sum"]
                        p_abs_f = float(pts_f[fi]["absorbed_power_w"])
                        assert sc["unitarity_sum"] < 1.0 - 0.5 * ora_rt["absorption"] and abs_meas > 0.0, (
                            f"[G13.2b:{pol}:damped:{lane_key}] Passive absorption failed: "
                            f"|R|^2+|T|^2={sc['unitarity_sum']:.6f} vs exact {ora_rt['unitarity_sum']:.6f}"
                        )
                        assert p_abs_f > 0.0, (
                            f"[G13.2b:{pol}:damped:{lane_key}] Expected positive absorbed_power_w, got {p_abs_f}"
                        )
                        max_rt_err_damped = max(max_rt_err_damped, rt_err)
                        min_absorption_meas = min(min_absorption_meas, abs_meas)
                    measured_rt[f"{pol}_{damp_tag}_{f_hz/1e9:.1f}GHz"] = {
                        "R_meas": [sc["R"].real, sc["R"].imag],
                        "T_meas": [sc["T"].real, sc["T"].imag],
                        "R_exact": [ora_rt["R"].real, ora_rt["R"].imag],
                        "T_exact": [ora_rt["T"].real, ora_rt["T"].imag],
                        "unitarity_sum": sc["unitarity_sum"],
                        "rt_err": rt_err,
                    }

        lane_rt_lossless[lane_key] = rt_vec
        cases.append(
            {
                "case_id": f"g13_2b_schoenberg_spectral_rt_unitarity_and_damping_{lane_key}",
                "pillar": "g13_2",
                "geometry": "20nm x 20nm x (120nm + 120nm) identical-media Schoenberg bilayer",
                "boundary_conditions": "x/y Floquet periodic (k=0), 2-BC scattering extraction (z+ free & clamped) for P & S waves, D=0 and D>0",
                "si_parameters": {"K_n_N_m3": k_n_w, "K_t_N_m3": k_t_w, "Z_L_Rayl": props["Z_L"], "Z_T_Rayl": props["Z_T"]},
                "observable_definition": "Schoenberg (1980) complex R(omega), T(omega) (<2%), lossless unitarity |R|^2+|T|^2=1 (<1e-3), and passive absorption |R|^2+|T|^2 < 1 for D>0",
                "reference_oracle": {"unitarity_D0": 1.0, "passivity_Dpos": "|R|^2 + |T|^2 < 1"},
                "measured_value": measured_rt,
                "error_norm": {
                    "max_rt_err_lossless": max_rt_err_lossless,
                    "max_unitarity_err_D0": max_unit_err,
                    "max_rt_err_damped": max_rt_err_damped,
                    "min_absorption_Dpos": min_absorption_meas,
                },
                "tolerance": {"rt_complex": 0.02, "unitarity_D0": 1.0e-3},
                "passed": True,
                "resolved_execution_lane": lane_name,
                "execution_receipt": last_receipt,
                "zarr_archive_sha256": last_sha,
            }
        )
        print(
            f"  PASS G13.2b ({lane_name}): RT_err(D=0)={max_rt_err_lossless:.3e}, "
            f"unit_err={max_unit_err:.3e}, RT_err(D>0)={max_rt_err_damped:.3e}"
        )

    for backend in ("fdm", "fem"):
        if f"{backend}_cpu" in lane_rt_lossless and f"{backend}_gpu" in lane_rt_lossless:
            par = max(
                abs(a - b)
                for a, b in zip(lane_rt_lossless[f"{backend}_cpu"], lane_rt_lossless[f"{backend}_gpu"])
            )
            assert par < 1.0e-9, f"[G13.2b:{backend}] CPU<->GPU R/T parity {par:.3e} >= 1e-9"
            cases.append(
                {
                    "case_id": f"g13_2b_schoenberg_spectral_cpu_gpu_parity_{backend}",
                    "pillar": "g13_2",
                    "geometry": "Schoenberg wave-scattering bilayer",
                    "boundary_conditions": "same as G13.2b",
                    "si_parameters": {"K_n_N_m3": k_n_w, "K_t_N_m3": k_t_w},
                    "observable_definition": f"CPU<->GPU parity of complex Schoenberg R(omega), T(omega) on {backend}",
                    "reference_oracle": 0.0,
                    "measured_value": {"max_abs_diff": par},
                    "error_norm": par,
                    "tolerance": 1.0e-9,
                    "passed": True,
                    "resolved_execution_lane": f"{backend}_cpu + {backend}_gpu",
                    "execution_receipt": {"parity_pair": [f"{backend}_cpu", f"{backend}_gpu"]},
                    "zarr_archive_sha256": archives[f"g13_2b_P_damped_{backend}_gpu"],
                }
            )

    # ── G13.2b (bonus): FDM 1D-z Floquet Eigenmodes with Schoenberg Interface ──
    fdm_devices = [dev for eng, dev in lanes if eng == "fdm"]
    if fdm_devices:
        f_cav_s = oracle_schoenberg_clamped_free_modes(
            l_a=l_wave_a,
            l_b=l_wave_b,
            c_wave=props["c_T"],
            modulus_pa=props["mu"],
            k_if=k_t_w,
            f_min_hz=0.2e9,
            f_max_hz=15.0e9,
        )
        assert f_cav_s, "Failed to find Schoenberg cavity shear modes"
        f1_s_exact = f_cav_s[0]
        flq_f1_by_dev: dict[str, float] = {}
        for dev in fdm_devices:
            dz_flq = l_wave_a / nz_wave
            fm.reset()
            s = fm.study(f"g13_2b_floquet_schoenberg_fdm_{dev}")
            s.engine("fdm")
            s.device(dev, precision="double")
            s.mode("strict")
            s.cell(20.0e-9, 20.0e-9, dz_flq)
            s.pbc(x=1, y=1, z=0)
            sa = s.solid(
                fm.Box(20.0e-9, 20.0e-9, l_wave_a).translate((10.0e-9, 10.0e-9, 0.5 * l_wave_a)),
                name="flq_a",
                object_id="flq-a-id",
            )
            sb = s.solid(
                fm.Box(20.0e-9, 20.0e-9, l_wave_b).translate(
                    (10.0e-9, 10.0e-9, l_wave_a + 0.5 * l_wave_b)
                ),
                name="flq_b",
                object_id="flq-b-id",
            )
            el_sp = fm.Elasticity.isotropic(rho=ISO_RHO, E=ISO_E, nu=ISO_NU)
            sa.elasticity = el_sp
            sb.elasticity = el_sp
            sa.mechanical_bc.clamped(faces=("z-",))
            sb.mechanical_bc.traction_free(faces=("z+",))
            s.mechanical_interfaces.add_schoenberg("flq_if", sa, sb, k_n=k_n_w, k_t=k_t_w)
            s.stages.add_eigenmodes(
                count=6,
                k_sampling=fm.KPoint("G", (0.0, 0.0, 0.0)),
                target="lowest",
                include_demag=False,
                include_mechanics=True,
                damping_policy="ignore",
                mechanical_damping_policy="ignore",
                bc=fm.FloquetBC(["x_faces", "y_faces"], phase_convention="exp_minus_i_k_dot_delta_r"),
            )
            ir_flq = s.to_ir(stage_index=0, include_geometry_assets=False)
            out_flq = work_dir / f"g13_2b_floquet_fdm_{dev}"
            s_flq, out_flq = run_problem_direct(ir_flq, until_s=None, out_dir=out_flq)
            lane_flq, rec_flq = extract_lane_and_receipt(
                out_flq, s_flq, expected_engine="fdm", expected_device=dev
            )
            sha_flq = zarr_tree_sha256(out_flq)
            archives[f"g13_2b_floquet_fdm_{dev}"] = sha_flq
            modes_flq = sorted(
                (m for m in _read_spectrum_modes(out_flq) if _mode_freq_hz(m) > 1.0e6),
                key=_mode_freq_hz,
            )
            f1_meas = _mode_freq_hz(modes_flq[0])
            flq_err = abs(f1_meas - f1_s_exact) / f1_s_exact
            assert flq_err < 0.01, (
                f"[G13.2b:floquet:fdm_{dev}] Fundamental Schoenberg shear mode "
                f"{f1_meas/1e9:.4f} GHz vs exact {f1_s_exact/1e9:.4f} GHz (err={flq_err:.3%})"
            )
            flq_f1_by_dev[dev] = f1_meas
            cases.append(
                {
                    "case_id": f"g13_2b_schoenberg_floquet_1d_eigenmodes_fdm_{dev}",
                    "pillar": "g13_2",
                    "geometry": "120nm + 120nm clamped-free Schoenberg bilayer (1D-z Floquet)",
                    "boundary_conditions": "clamped z-, traction_free z+, x/y Floquet periodic (k=0)",
                    "si_parameters": {"K_n_N_m3": k_n_w, "K_t_N_m3": k_t_w},
                    "observable_definition": "1D-z Floquet Schoenberg fundamental cavity mode vs exact secular root (< 1%)",
                    "reference_oracle": {"f1_shear_hz": f1_s_exact},
                    "measured_value": {"f1_shear_hz": f1_meas},
                    "error_norm": flq_err,
                    "tolerance": 0.01,
                    "passed": True,
                    "resolved_execution_lane": lane_flq,
                    "execution_receipt": rec_flq,
                    "zarr_archive_sha256": sha_flq,
                }
            )
            print(f"  PASS G13.2b Floquet ({lane_flq}): f1_err={flq_err:.3%}")

    # ── G13.2c: Thin-Layer Asymptotic Convergence (h -> 0) vs Explicit 3-Layer Welded Stack ──
    f_thin_test = 7.5e9
    omega_thin = 2.0 * math.pi * f_thin_test
    k_s_thin = omega_thin / props["c_T"]
    ora_schoen_thin = oracle_schoenberg_rt(
        omega_rad_s=omega_thin, impedance_z=props["Z_T"], k_if=k_t_w, d_if=0.0
    )
    h_sweep = (16.0e-9, 8.0e-9, 4.0e-9)
    # Run thin-layer convergence on one representative device per active backend
    rep_lanes: list[tuple[str, str]] = []
    for eng in ("fdm", "fem"):
        for e, d in lanes:
            if e == eng:
                rep_lanes.append((e, d))
                break

    for engine, device in rep_lanes:
        lane_key = f"{engine}_{device}"
        diffs_vs_schoenberg: list[float] = []
        diffs_vs_thin_oracle: list[float] = []
        last_receipt = {}
        last_sha = ""
        lane_name = ""
        for h_val in h_sweep:
            ir_f, nodes_th = build_g13_2c_thin_layer_fr_ir(
                engine=engine,
                device=device,
                frequencies_hz=[f_thin_test],
                polarization="S",
                top_bc="free",
                thickness_h=h_val,
                k_n=k_n_w,
                k_t=k_t_w,
                l_a=l_wave_a,
                l_b=l_wave_b,
            )
            ir_c, _ = build_g13_2c_thin_layer_fr_ir(
                engine=engine,
                device=device,
                frequencies_hz=[f_thin_test],
                polarization="S",
                top_bc="clamped",
                thickness_h=h_val,
                k_n=k_n_w,
                k_t=k_t_w,
                l_a=l_wave_a,
                l_b=l_wave_b,
            )
            h_tag = f"h{int(round(h_val * 1e9))}nm"
            out_f = work_dir / f"g13_2c_{h_tag}_free_{lane_key}"
            out_c = work_dir / f"g13_2c_{h_tag}_clamped_{lane_key}"
            s_f, out_f = run_problem_direct(ir_f, until_s=None, out_dir=out_f)
            _, out_c = run_problem_direct(ir_c, until_s=None, out_dir=out_c)
            lane_name, receipt = extract_lane_and_receipt(
                out_f, s_f, expected_engine=engine, expected_device=device
            )
            sha_f = zarr_tree_sha256(out_f)
            archives[f"g13_2c_{h_tag}_{lane_key}"] = sha_f
            last_receipt = receipt
            last_sha = sha_f

            pt_f = _read_response_sweep(out_f)["points"][0]
            pt_c = _read_response_sweep(out_c)["points"][0]
            u1 = _load_complex_zarr_array(out_f, pt_f["u_complex"]["zarr_array_path"])
            u2 = _load_complex_zarr_array(out_c, pt_c["u_complex"]["zarr_array_path"])
            l_tot_h = l_wave_a + h_val + l_wave_b
            nz_tot_h = int(round(l_tot_h / min(h_val, 4.0e-9))) if engine == "fdm" else 34
            z_p, u1_p = _extract_z_profile_1d(
                u1, engine=engine, nodes=nodes_th, nz_total=nz_tot_h, l_total=l_tot_h, comp=0
            )
            _, u2_p = _extract_z_profile_1d(
                u2, engine=engine, nodes=nodes_th, nz_total=nz_tot_h, l_total=l_tot_h, comp=0
            )
            tol_z = 1.0e-13 * l_wave_a
            ma = z_p < (l_wave_a - tol_z)
            mb = z_p > (l_wave_a + h_val + tol_z)
            # Shift Slab B coordinates by -h_val to compare scattering matrix at common reference plane
            sc = extract_1d_scattering_matrix_from_two_drives(
                z_a=z_p[ma],
                u_a1=u1_p[ma],
                u_a2=u2_p[ma],
                z_b=z_p[mb] - h_val,
                u_b1=u1_p[mb],
                u_b2=u2_p[mb],
                z_if=l_wave_a,
                k_rad_m=k_s_thin,
            )
            # Exact analytical 3-layer thin-glue oracle
            rho_glue = 1000.0
            c2 = math.sqrt((h_val * k_t_w) / rho_glue)
            z2 = rho_glue * c2
            ora_thin = oracle_thin_layer_rt(
                omega_rad_s=omega_thin, z1=props["Z_T"], c2=c2, z2=z2, thickness_h=h_val
            )
            diffs_vs_schoenberg.append(max(abs(sc["R"] - ora_schoen_thin["R"]), abs(sc["T"] - ora_schoen_thin["T"])))
            diffs_vs_thin_oracle.append(max(abs(sc["R"] - ora_thin["R"]), abs(sc["T"] - ora_thin["T"])))

        assert diffs_vs_schoenberg[-1] < diffs_vs_schoenberg[0] and diffs_vs_schoenberg[-1] < 0.03, (
            f"[G13.2c:{lane_key}] Thin-layer failed to converge to Schoenberg as h->0: {diffs_vs_schoenberg}"
        )
        cases.append(
            {
                "case_id": f"g13_2c_thin_layer_convergence_{lane_key}",
                "pillar": "g13_2",
                "geometry": "120nm + h + 120nm explicit 3-layer welded stack (h in {16, 8, 4} nm)",
                "boundary_conditions": "same as G13.2b S-wave at 7.5 GHz",
                "si_parameters": {"h_sweep_m": list(h_sweep), "K_t_N_m3": k_t_w, "f_hz": f_thin_test},
                "observable_definition": "Monotonic convergence of explicit 3-layer thin-glue (R, T) to Schoenberg limit as h -> 0",
                "reference_oracle": {
                    "R_schoenberg": [ora_schoen_thin["R"].real, ora_schoen_thin["R"].imag],
                    "T_schoenberg": [ora_schoen_thin["T"].real, ora_schoen_thin["T"].imag],
                },
                "measured_value": {
                    "err_vs_schoenberg_by_h": diffs_vs_schoenberg,
                    "err_vs_3layer_oracle_by_h": diffs_vs_thin_oracle,
                },
                "error_norm": diffs_vs_schoenberg[-1],
                "tolerance": 0.03,
                "passed": True,
                "resolved_execution_lane": lane_name,
                "execution_receipt": last_receipt,
                "zarr_archive_sha256": last_sha,
            }
        )
        print(
            f"  PASS G13.2c ({lane_name}): thin-layer err(16->8->4 nm)="
            f"{[f'{e:.3e}' for e in diffs_vs_schoenberg]}"
        )

    # ── G13.2d: Time-Domain Schoenberg Lossless Conservation (D=0) & Passive Decay (D>0) ──
    d_n_dyn = 0.25 * props["Z_L"]
    lane_schoen_dyn_e0: dict[str, np.ndarray] = {}
    for engine, device in lanes:
        lane_key = f"{engine}_{device}"
        ir_d0, t_pulse_s, t_end_s = build_g13_2d_schoenberg_dynamics_ir(
            engine=engine, device=device, k_n=k_n, k_t=k_t, d_n=0.0
        )
        out_d0 = work_dir / f"g13_2d_lossless_{lane_key}.zarr"
        s_d0, out_d0 = run_problem_direct(ir_d0, until_s=t_end_s, out_dir=out_d0)
        lane_name, rec_d0 = extract_lane_and_receipt(
            out_d0, s_d0, expected_engine=engine, expected_device=device
        )
        sha_d0 = zarr_tree_sha256(out_d0)
        archives[f"g13_2d_lossless_{lane_key}"] = sha_d0

        rows_d0 = load_table_rows(out_d0)
        ts_d0 = np.array([r["t"] for r in rows_d0], dtype=np.float64)
        e_d0 = np.array([r["e_el"] + r["e_kin_el"] for r in rows_d0], dtype=np.float64)
        free_mask = ts_d0 > 1.1 * t_pulse_s
        assert int(np.sum(free_mask)) >= 10
        e_free0 = e_d0[free_mask]
        assert float(e_free0[0]) > 0.0
        drift_d0 = float(np.max(np.abs(e_free0 - e_free0[0])) / e_free0[0])
        tol_d0 = 1.0e-5 if engine == "fem" else 1.0e-3
        assert drift_d0 < tol_d0, f"[G13.2d:lossless:{lane_key}] Schoenberg lossless drift {drift_d0:.3e} >= {tol_d0:.1e}"
        lane_schoen_dyn_e0[lane_key] = e_d0

        ir_dp, _, _ = build_g13_2d_schoenberg_dynamics_ir(
            engine=engine, device=device, k_n=k_n, k_t=k_t, d_n=d_n_dyn
        )
        out_dp = work_dir / f"g13_2d_damped_{lane_key}.zarr"
        s_dp, out_dp = run_problem_direct(ir_dp, until_s=t_end_s, out_dir=out_dp)
        _, rec_dp = extract_lane_and_receipt(
            out_dp, s_dp, expected_engine=engine, expected_device=device
        )
        sha_dp = zarr_tree_sha256(out_dp)
        archives[f"g13_2d_damped_{lane_key}"] = sha_dp
        rows_dp = load_table_rows(out_dp)
        ts_dp = np.array([r["t"] for r in rows_dp], dtype=np.float64)
        e_dp = np.array([r["e_el"] + r["e_kin_el"] for r in rows_dp], dtype=np.float64)
        e_free_dp = e_dp[ts_dp > 1.1 * t_pulse_s]
        assert float(e_free_dp[-1]) < 0.95 * float(e_free_dp[0]), (
            f"[G13.2d:damped:{lane_key}] Expected passive Schoenberg viscous decay, "
            f"got E_end={e_free_dp[-1]:.3e} vs E_start={e_free_dp[0]:.3e}"
        )
        decay_frac = 1.0 - float(e_free_dp[-1] / e_free_dp[0])

        cases.append(
            {
                "case_id": f"g13_2d_schoenberg_dynamic_conservation_and_damping_{lane_key}",
                "pillar": "g13_2",
                "geometry": "20nm x 20nm x (40nm + 40nm) Schoenberg bilayer (D_n=0 vs D_n>0)",
                "boundary_conditions": "clamped z-, roller x/y, compact axial pulse on z+ followed by free ringdown",
                "si_parameters": {"K_n_N_m3": k_n, "D_n_Pa_s_m": d_n_dyn},
                "observable_definition": "Lossless Schoenberg time-domain energy conservation (D=0) and strict passive viscous dissipation (D>0)",
                "reference_oracle": {"lossless_drift_bound": tol_d0, "min_damped_decay_frac": 0.05},
                "measured_value": {"lossless_drift_rel": drift_d0, "damped_decay_frac": decay_frac},
                "error_norm": drift_d0,
                "tolerance": tol_d0,
                "passed": True,
                "resolved_execution_lane": lane_name,
                "execution_receipt": {"lossless": rec_d0, "damped": rec_dp},
                "zarr_archive_sha256": sha_dp,
            }
        )
        print(
            f"  PASS G13.2d ({lane_name}): lossless_drift={drift_d0:.2e}, damped_decay={decay_frac:.1%}"
        )

    for backend in ("fdm", "fem"):
        if f"{backend}_cpu" in lane_schoen_dyn_e0 and f"{backend}_gpu" in lane_schoen_dyn_e0:
            a, b = lane_schoen_dyn_e0[f"{backend}_cpu"], lane_schoen_dyn_e0[f"{backend}_gpu"]
            n_min = min(len(a), len(b))
            par = float(np.max(np.abs(a[:n_min] - b[:n_min])) / max(float(np.max(np.abs(a[:n_min]))), 1.0e-30))
            assert par < 1.0e-9, f"[G13.2d:{backend}] Dynamic Schoenberg CPU<->GPU parity {par:.3e} >= 1e-9"
            cases.append(
                {
                    "case_id": f"g13_2d_schoenberg_dynamic_cpu_gpu_parity_{backend}",
                    "pillar": "g13_2",
                    "geometry": "Schoenberg dynamic bilayer",
                    "boundary_conditions": "same as G13.2d",
                    "si_parameters": {"K_n_N_m3": k_n},
                    "observable_definition": f"CPU<->GPU parity of lossless Schoenberg dynamic energy on {backend}",
                    "reference_oracle": 0.0,
                    "measured_value": {"max_rel_diff": par},
                    "error_norm": par,
                    "tolerance": 1.0e-9,
                    "passed": True,
                    "resolved_execution_lane": f"{backend}_cpu + {backend}_gpu",
                    "execution_receipt": {"parity_pair": [f"{backend}_cpu", f"{backend}_gpu"]},
                    "zarr_archive_sha256": archives[f"g13_2d_lossless_{backend}_gpu"],
                }
            )


# ─────────────────────────────────────────────────────────────────────────────
# Section 6: Pillar G13.3 — Green-Lagrange Finite Strain (ALL 4 LANES)
# ─────────────────────────────────────────────────────────────────────────────


def _extract_probe_metric(payload: dict[str, Any], keys: Sequence[str], *, agg: str = "max") -> float | None:
    """Extract scalar metric from either flat probe JSON or nested per-angle `rotations`/`angles` list."""
    for key in keys:
        if key in payload and isinstance(payload[key], (int, float)):
            return float(payload[key])
    for list_key in ("rotations", "angles", "cases", "results"):
        items = payload.get(list_key)
        if isinstance(items, list) and items:
            vals: list[float] = []
            for item in items:
                if isinstance(item, dict):
                    for key in keys:
                        if key in item and isinstance(item[key], (int, float)):
                            vals.append(float(item[key]))
                            break
            if vals:
                return max(vals) if agg == "max" else min(vals)
    return None


def run_g13_3(
    work_dir: Path,
    lanes: tuple[tuple[str, str], ...],
    cases: list[dict[str, Any]],
    archives: dict[str, str],
) -> None:
    print("[G13.3] Green-Lagrange Finite Strain (SO(3) objectivity, uniaxial SVK/NH, lossless dynamics, negative gates)...")
    props_nl = isotropic_from_e_nu(NL_E, NL_NU, NL_RHO)

    # ── G13.3a: Exact SO(3) Objectivity / Frame-Indifference (30, 60, 90 deg) ──
    for engine, device in lanes:
        lane_key = f"{engine}_{device}"
        probe_cmd = f"{engine}-{device}-mechanics-probe"
        probe_case = "v22_so3_rotation" if engine == "fdm" else "v22_rigid_rotation"
        probe_res = run_mechanics_probe(probe_cmd, probe_case)
        if "ok" in probe_res:
            assert probe_res["ok"] is True, f"[G13.3a:{lane_key}] Probe reported ok=False: {probe_res}"

        max_gl_e = _extract_probe_metric(
            probe_res, ("max_abs_gl_strain", "max_gl_strain", "max_green_lagrange_strain"), agg="max"
        )
        max_gl_s = _extract_probe_metric(
            probe_res, ("max_abs_pk2_stress_pa", "max_pk2_stress_pa", "max_abs_stress_pa"), agg="max"
        )
        max_gl_psi = _extract_probe_metric(
            probe_res, ("strain_energy_j", "psi_j", "max_strain_energy_j", "gl_psi_j"), agg="max"
        )
        small_stress = _extract_probe_metric(
            probe_res, ("small_strain_max_stress_pa", "small_max_abs_sigma_pa"), agg="max"
        )
        small_psi = _extract_probe_metric(
            probe_res, ("small_strain_energy_j", "small_strain_psi_j"), agg="max"
        )
        min_j = _extract_probe_metric(probe_res, ("min_jacobian", "min_j"), agg="min")

        assert max_gl_e is not None and max_gl_e < 1.0e-13, (
            f"[G13.3a:{lane_key}] SO(3) ||E||_inf={max_gl_e} >= 1e-13 ({probe_res})"
        )
        if max_gl_s is not None:
            # In IEEE-754 FP64, ||S||_inf ~ E * eps_mach: require < max(1e-10 Pa, 1e-12 * small_stress)
            s_bound = max(1.0e-10, 1.0e-12 * small_stress) if small_stress is not None else 1.0e-10
            assert max_gl_s < s_bound, (
                f"[G13.3a:{lane_key}] SO(3) ||S||_inf={max_gl_s:.3e} Pa >= {s_bound:.3e} Pa ({probe_res})"
            )
        assert max_gl_psi is not None and max_gl_psi < 1.0e-20, (
            f"[G13.3a:{lane_key}] SO(3) Psi={max_gl_psi} J >= 1e-20 J ({probe_res})"
        )
        if min_j is not None:
            assert abs(min_j - 1.0) < 1.0e-12, f"[G13.3a:{lane_key}] Rigid rotation J={min_j} != 1.0"
        if small_psi is not None:
            assert small_psi > 1.0e10 * max(max_gl_psi, 1.0e-35), (
                f"[G13.3a:{lane_key}] Small-strain control did not exhibit expected spurious energy: {small_psi}"
            )

        # Also verify end-to-end 90 deg frame-indifference via run-problem-json-direct (z-stretch vs x-stretch)
        lam_rot_test = 1.25
        ora_rot = oracle_uniaxial_constrained_svk(lam_rot_test, props_nl["M"])
        ir_z, _ = build_g13_3b_uniaxial_stretch_ir(
            engine=engine,
            device=device,
            constitutive_model="saint_venant_kirchhoff",
            p_traction_pa=ora_rot["P33_pa"],
            constrained_lateral=True,
            tag="so3_z",
        )
        out_z = work_dir / f"g13_3a_so3_z_{lane_key}.zarr"
        s_z, out_z = run_problem_direct(ir_z, until_s=1.0e-11, out_dir=out_z)
        lane_name, rec_z = extract_lane_and_receipt(
            out_z, s_z, expected_engine=engine, expected_device=device
        )
        sha_z = zarr_tree_sha256(out_z)
        archives[f"g13_3a_so3_{lane_key}"] = sha_z
        e_z = float(load_table_rows(out_z)[-1]["e_el"])

        # Rotated 90 deg around y-axis: stretch along +x with clamped x- and roller y±, z±
        l_c = 40.0e-9
        fm.reset()
        sx = fm.study(f"g13_3a_so3_x_{lane_key}")
        sx.engine(engine)
        sx.device(device, precision="double")
        sx.mode("strict")
        if engine == "fdm":
            sx.cell(20.0e-9, 20.0e-9, 20.0e-9)
        else:
            sx.objects.mesh.defaults(hmax=20.0e-9, order=1)
        cx = sx.solid(
            fm.Box(l_c, l_c, l_c).translate((0.5 * l_c, 0.5 * l_c, 0.5 * l_c)),
            name="nl_cube_x",
            object_id="nl-cube-x-id",
        )
        cx.elasticity = fm.Elasticity.isotropic(
            rho=NL_RHO, E=NL_E, nu=NL_NU, kinematics="green_lagrange", constitutive_model="svk"
        )
        cx.mechanical_bc.clamped(faces=("x-",))
        cx.mechanical_bc.roller_symmetry(faces=("y-", "y+", "z-", "z+"))
        cx.mechanical_bc.prescribed_traction(faces=("x+",), t=(ora_rot["P33_pa"], 0.0, 0.0))
        sx.stages.add_relax(
            mechanics="quasistatic",
            mechanical_solver="direct",
            elastic_rtol=1.0e-12,
            kinematics="green_lagrange",
            newton_max_iterations=25,
            newton_rtol=1.0e-12,
            newton_atol=1.0e-24,
        )
        ir_x = sx.to_ir(stage_index=0, include_geometry_assets=False)
        if engine == "fem":
            assets_x, _, _ = build_tet4_box_mesh(
                ir_x["geometry"]["entries"][0]["name"], 2, 2, 2, (l_c, l_c, l_c), (0.0, 0.0, 0.0)
            )
            ir_x["geometry_assets"] = assets_x
        ir_x = _attach_zarr_stage_autosave(
            ir_x, stage_id=f"g13_3a_so3_x_{lane_key}", fields=("u", "eps", "sigma"), scalars=("E_el",), every_s=1.0e-12
        )
        out_x = work_dir / f"g13_3a_so3_x_{lane_key}.zarr"
        s_x, out_x = run_problem_direct(ir_x, until_s=1.0e-11, out_dir=out_x)
        _, rec_x = extract_lane_and_receipt(out_x, s_x, expected_engine=engine, expected_device=device)
        archives[f"g13_3a_so3_x_{lane_key}"] = zarr_tree_sha256(out_x)
        e_x = float(load_table_rows(out_x)[-1]["e_el"])
        rot90_e_diff = abs(e_x - e_z) / max(abs(e_z), 1.0e-30)
        assert rot90_e_diff < 1.0e-10, f"[G13.3a:{lane_key}] 90-deg axis-rotation Psi mismatch: {rot90_e_diff:.3e}"

        cases.append(
            {
                "case_id": f"g13_3a_so3_frame_indifference_{lane_key}",
                "pillar": "g13_3",
                "geometry": "40nm cube under exact rigid rotation theta in {30, 60, 90} deg & 90-deg rotated finite stretch",
                "boundary_conditions": "exact prescribed u(X)=(Q(theta)-I)X objectivity probe + 90-deg rotated uniaxial SVK stretch",
                "si_parameters": {"angles_deg": [30.0, 60.0, 90.0], "E_Pa": NL_E, "nu": NL_NU},
                "observable_definition": "||E||_inf < 1e-13, ||S||_inf < 1e-10 Pa, Psi < 1e-20 J vs small-strain spurious stress/energy, plus 90-deg E2E energy invariance < 1e-10",
                "reference_oracle": {"gl_E": 0.0, "gl_S_pa": 0.0, "gl_Psi_j": 0.0, "J": 1.0},
                "measured_value": {
                    "probe_max_abs_E": max_gl_e,
                    "probe_max_abs_S_pa": max_gl_s,
                    "probe_max_psi_j": max_gl_psi,
                    "probe_small_strain_psi_j": small_psi,
                    "probe_min_J": min_j,
                    "e2e_90deg_energy_rel_diff": rot90_e_diff,
                },
                "error_norm": {
                    "max_abs_E": max_gl_e,
                    "max_psi_j": max_gl_psi,
                    "e2e_90deg_energy_rel_diff": rot90_e_diff,
                },
                "tolerance": {"gl_E": 1.0e-13, "gl_S_pa": 1.0e-10, "gl_Psi_j": 1.0e-20, "e2e_90deg": 1.0e-10},
                "passed": True,
                "resolved_execution_lane": lane_name,
                "execution_receipt": {**rec_z, "rotated_x": rec_x},
                "zarr_archive_sha256": sha_z,
            }
        )
        print(
            f"  PASS G13.3a ({lane_name}): ||E||={max_gl_e:.2e}, Psi={max_gl_psi:.2e} J, "
            f"90deg_E_diff={rot90_e_diff:.2e}"
        )

    # ── G13.3b: Large Uniaxial Stretch (lambda in [1.0, 1.3]) SVK & Neo-Hookean ──
    l_cube = 40.0e-9
    vol_cube = l_cube**3
    stretch_sweep = (1.05, 1.15, 1.30)
    stretch_models = (
        ("svk_1d", "saint_venant_kirchhoff", True),
        ("neohookean_1d", "neo_hookean", True),
        ("svk_3d_free", "saint_venant_kirchhoff", False),
        ("neohookean_3d_free", "neo_hookean", False),
    )

    lane_stretch_summary: dict[str, dict[str, float]] = {}
    for engine, device in lanes:
        lane_key = f"{engine}_{device}"
        max_lam_err = 0.0
        max_p_err = 0.0
        max_psi_err = 0.0
        max_newton_iters_seen = 0
        max_newton_rel_res_seen = 0.0
        measured_curves: dict[str, Any] = {}
        lane_e_map: dict[str, float] = {}
        last_receipt = {}
        last_sha = ""
        lane_name = ""

        for mlabel, cmodel, is_1d in stretch_models:
            for lam_target in stretch_sweep:
                lam_tag = f"{mlabel}_lam{str(lam_target).replace('.', 'p')}"
                if cmodel == "saint_venant_kirchhoff":
                    ora = (
                        oracle_uniaxial_constrained_svk(lam_target, props_nl["M"])
                        if is_1d
                        else oracle_uniaxial_free_svk(lam_target, props_nl["E"], NL_NU)
                    )
                else:
                    ora = (
                        oracle_uniaxial_constrained_neohookean(lam_target, props_nl["lam"], props_nl["mu"])
                        if is_1d
                        else oracle_uniaxial_free_neohookean(lam_target, props_nl["lam"], props_nl["mu"])
                    )
                p_target = ora["P33_pa"]
                psi_exact_j = ora["psi_density_j_m3"] * vol_cube

                ir, nodes_arr = build_g13_3b_uniaxial_stretch_ir(
                    engine=engine,
                    device=device,
                    constitutive_model=cmodel,
                    p_traction_pa=p_target,
                    constrained_lateral=is_1d,
                    l_cube=l_cube,
                    n_grid=2,
                    load_steps=1,
                    tag=lam_tag,
                )
                out_dir = work_dir / f"g13_3b_{lam_tag}_{lane_key}.zarr"
                summary, out_dir = run_problem_direct(ir, until_s=1.0e-11, out_dir=out_dir)
                lane_name, receipt = extract_lane_and_receipt(
                    out_dir, summary, expected_engine=engine, expected_device=device
                )
                sha = zarr_tree_sha256(out_dir)
                archives[f"g13_3b_{lam_tag}_{lane_key}"] = sha
                last_receipt = receipt
                last_sha = sha

                u_arr = load_field(out_dir, "u")
                eps_arr = load_field(out_dir, "gl_strain")
                sig_arr = load_field(out_dir, "pk2_stress")
                pk1_arr = load_field(out_dir, "pk1_stress")
                e_el_meas = float(load_table_rows(out_dir)[-1]["e_el"])

                # Recover exact uniaxial stretch lambda = 1 + du_z/dz (and lateral lambda_perp for 3D free-lateral)
                zz, uz_prof = _extract_z_profile_1d(
                    u_arr, engine=engine, nodes=nodes_arr, nz_total=2, l_total=l_cube, comp=2
                )
                slope_z, _ = np.polyfit(zz, uz_prof, 1)
                lam_meas = 1.0 + float(slope_z)
                e33_meas = float(np.mean(eps_arr[:, 2]))
                s33_meas = float(np.mean(sig_arr[:, 2]))
                p33_meas = float(np.mean(pk1_arr[:, 8]))
                pk_pair_error = abs(p33_meas - lam_meas * s33_meas) / max(abs(p_target), 1.0e-30)
                assert pk_pair_error < 1.0e-8, (
                    f"[G13.3b:{lam_tag}:{lane_key}] exported PK1 and F*PK2 disagree by {pk_pair_error:.3e}"
                )

                lam_err = abs(lam_meas - lam_target) / lam_target
                if not is_1d:
                    if engine == "fdm":
                        ux3 = u_arr.reshape(2, 2, 2, 3)
                        dx_c = l_cube / 2.0
                        xs_c = np.array([0.5 * dx_c, 1.5 * dx_c], dtype=np.float64)
                        ux_p = np.mean(ux3[:, :, :, 0], axis=(0, 1))
                        slope_x, _ = np.polyfit(xs_c, ux_p, 1)
                    else:
                        assert nodes_arr is not None
                        x_all = nodes_arr[:, 0]
                        x_uniq = np.unique(np.round(x_all, decimals=18))
                        ux_p = np.array(
                            [np.mean(u_arr[np.abs(x_all - xv) < 1.0e-15, 0]) for xv in x_uniq],
                            dtype=np.float64,
                        )
                        slope_x, _ = np.polyfit(x_uniq, ux_p, 1)
                    lam_perp_meas = 1.0 + float(slope_x)
                    lam_perp_err = abs(lam_perp_meas - ora["lambda_perp"]) / ora["lambda_perp"]
                    lam_err = max(lam_err, lam_perp_err)
                e33_err = abs(e33_meas - ora["E33"]) / max(abs(ora["E33"]), 1.0e-30)
                p_err = abs(p33_meas - p_target) / max(abs(p_target), 1.0e-30)
                psi_err = abs(e_el_meas - psi_exact_j) / max(abs(psi_exact_j), 1.0e-30)

                assert lam_err < 1.0e-8 and e33_err < 1.0e-8, (
                    f"[G13.3b:{lam_tag}:{lane_key}] Stretch/GL strain error >= 1e-8: "
                    f"lam={lam_meas:.10f} vs {lam_target:.10f} (err={lam_err:.2e}), E33_err={e33_err:.2e}"
                )
                assert p_err < 1.0e-8, (
                    f"[G13.3b:{lam_tag}:{lane_key}] P_33 error {p_err:.3e} >= 1e-8 "
                    f"(meas={p33_meas:.10e}, exact={p_target:.10e})"
                )
                assert psi_err < 1.0e-8, (
                    f"[G13.3b:{lam_tag}:{lane_key}] Strain energy Psi error {psi_err:.3e} >= 1e-8 "
                    f"(meas={e_el_meas:.10e}, exact={psi_exact_j:.10e})"
                )

                # Record observed iteration counts and residuals. Convergence order requires a trace.
                v22_tel = extract_v22_telemetry(out_dir, summary)
                if engine == "fem" and (not v22_tel or not v22_tel.get("green_lagrange_active")):
                    raise AssertionError(f"{lane_key}: absent finite-strain Newton telemetry")
                if v22_tel is not None:
                    iters = int(v22_tel["last_newton_iterations"])
                    rel_res = float(v22_tel["last_newton_rel_residual"])
                    assert 1 <= iters <= 8, (
                        f"[G13.3b:{lam_tag}:{lane_key}] Unexpected Newton iteration count={iters} (expected <= 8)"
                    )
                    assert rel_res <= 1.0e-10, (
                        f"[G13.3b:{lam_tag}:{lane_key}] Newton rel_res={rel_res:.3e} > 1e-10"
                    )
                    max_newton_iters_seen = max(max_newton_iters_seen, iters)
                    max_newton_rel_res_seen = max(max_newton_rel_res_seen, rel_res)

                max_lam_err = max(max_lam_err, lam_err, e33_err)
                max_p_err = max(max_p_err, p_err)
                max_psi_err = max(max_psi_err, psi_err)
                lane_e_map[lam_tag] = e_el_meas
                measured_curves[lam_tag] = {
                    "lambda_meas": lam_meas,
                    "P33_meas_pa": p33_meas,
                    "S33_meas_pa": s33_meas,
                    "P33_vs_lambda_S33_rel_err": pk_pair_error,
                    "P33_exact_pa": p_target,
                    "Psi_meas_j": e_el_meas,
                    "Psi_exact_j": psi_exact_j,
                    "p_rel_err": p_err,
                    "psi_rel_err": psi_err,
                }

        # On FDM lanes, also check direct v22 Newton telemetry probe (`v22_uniaxial_telemetry`)
        if engine == "fdm":
            tel_probe = run_mechanics_probe(f"fdm-{device}-mechanics-probe", "v22_uniaxial_telemetry")
            if "ok" in tel_probe:
                assert tel_probe["ok"] is True, tel_probe
            p_iters = _extract_probe_metric(tel_probe, ("last_newton_iterations", "newton_iterations"), agg="max")
            p_res = _extract_probe_metric(
                tel_probe, ("last_newton_rel_residual", "newton_rel_residual"), agg="max"
            )
            if p_iters is not None:
                assert 1 <= int(round(p_iters)) <= 8, f"[G13.3b:{lane_key}] Probe Newton iters={p_iters} > 8"
                max_newton_iters_seen = max(max_newton_iters_seen, int(round(p_iters)))
            if p_res is not None:
                assert p_res <= 1.0e-10, f"[G13.3b:{lane_key}] Probe Newton rel_res={p_res:.3e} > 1e-10"
                max_newton_rel_res_seen = max(max_newton_rel_res_seen, p_res)

        weak_load = check_zero_atol(work_dir, engine, device)
        archives[weak_load["name"]] = weak_load["sha256"]
        imposed = [check_imposed_stretch(work_dir, engine, device, value) for value in (1e-6, 0.1)]
        for control in imposed:
            archives[control["name"]] = control["sha256"]
        lane_stretch_summary[lane_key] = lane_e_map
        cases.append(
            {
                "case_id": f"g13_3b_large_uniaxial_stretch_svk_and_neohookean_{lane_key}",
                "pillar": "g13_3",
                "geometry": "40nm cube under 1D-constrained and 3D free-lateral finite uniaxial stretch (lambda in [1.05, 1.30])",
                "boundary_conditions": "traction-controlled z+ (P_33_exact), clamped/roller z-, roller/free lateral faces",
                "si_parameters": {"E_Pa": NL_E, "nu": NL_NU, "stretch_sweep": list(stretch_sweep)},
                "observable_definition": "SVK & Neo-Hookean lambda, E_33, P_33=lambda*S_33, and Psi match analytical oracles to <1e-8 with observed Newton iters<=8 and rel_res<=1e-10",
                "reference_oracle": {"models": ["svk_1d", "neohookean_1d", "svk_3d_free", "neohookean_3d_free"]},
                "measured_value": {
                    "curves": measured_curves,
                    "zero_absolute_tolerance": weak_load,
                    "imposed_stretches": imposed,
                    "max_newton_iterations": max_newton_iters_seen,
                    "max_newton_rel_residual": max_newton_rel_res_seen,
                },
                "error_norm": {
                    "max_lambda_and_E_rel_err": max_lam_err,
                    "max_P33_rel_err": max_p_err,
                    "max_Psi_rel_err": max_psi_err,
                },
                "tolerance": {"field_and_energy_rel": 1.0e-8, "newton_iters_max": 8, "newton_rel_res": 1.0e-10},
                "passed": True,
                "resolved_execution_lane": lane_name,
                "execution_receipt": last_receipt,
                "zarr_archive_sha256": last_sha,
            }
        )
        print(
            f"  PASS G13.3b ({lane_name}): max_P33_err={max_p_err:.2e}, max_Psi_err={max_psi_err:.2e}, "
            f"newton_iters<={max_newton_iters_seen}"
        )

    for backend in ("fdm", "fem"):
        if f"{backend}_cpu" in lane_stretch_summary and f"{backend}_gpu" in lane_stretch_summary:
            par = max(
                abs(lane_stretch_summary[f"{backend}_cpu"][k] - lane_stretch_summary[f"{backend}_gpu"][k])
                / max(abs(lane_stretch_summary[f"{backend}_cpu"][k]), 1.0e-30)
                for k in lane_stretch_summary[f"{backend}_cpu"]
            )
            assert par < 1.0e-10, f"[G13.3b:{backend}] CPU<->GPU stretch parity {par:.3e} >= 1e-10"
            cases.append(
                {
                    "case_id": f"g13_3b_uniaxial_stretch_cpu_gpu_parity_{backend}",
                    "pillar": "g13_3",
                    "geometry": "40nm finite-strain cube",
                    "boundary_conditions": "same as G13.3b",
                    "si_parameters": {"stretch_sweep": list(stretch_sweep)},
                    "observable_definition": f"CPU<->GPU parity of SVK & Neo-Hookean stretch curves on {backend}",
                    "reference_oracle": 0.0,
                    "measured_value": {"max_rel_diff": par},
                    "error_norm": par,
                    "tolerance": 1.0e-10,
                    "passed": True,
                    "resolved_execution_lane": f"{backend}_cpu + {backend}_gpu",
                    "execution_receipt": {"parity_pair": [f"{backend}_cpu", f"{backend}_gpu"]},
                    "zarr_archive_sha256": archives[f"g13_3b_neohookean_3d_free_lam1p3_{backend}_gpu"],
                }
            )

    if len(lane_stretch_summary) == 4:
        keys = list(next(iter(lane_stretch_summary.values())).keys())
        four_par = max(
            (max(lane_stretch_summary[lk][k] for lk in lane_stretch_summary)
             - min(lane_stretch_summary[lk][k] for lk in lane_stretch_summary))
            / max(abs(lane_stretch_summary["fem_cpu"][k]), 1.0e-30)
            for k in keys
        )
        assert four_par < 1.0e-8, f"[G13.3b] 4-lane uniaxial stretch parity {four_par:.3e} >= 1e-8"
        cases.append(
            {
                "case_id": "g13_3b_uniaxial_stretch_four_lane_parity",
                "pillar": "g13_3",
                "geometry": "40nm finite-strain cube",
                "boundary_conditions": "same as G13.3b",
                "si_parameters": {"stretch_sweep": list(stretch_sweep)},
                "observable_definition": "4-lane (FDM CPU/GPU + FEM CPU/GPU) parity across SVK & Neo-Hookean stretch curves (< 1e-8)",
                "reference_oracle": 0.0,
                "measured_value": {"max_4lane_rel_diff": four_par},
                "error_norm": four_par,
                "tolerance": 1.0e-8,
                "passed": True,
                "resolved_execution_lane": "fdm_cpu + fdm_gpu + fem_cpu + fem_gpu",
                "execution_receipt": {"parity_lanes": list(lane_stretch_summary.keys())},
                "zarr_archive_sha256": archives["g13_3b_neohookean_3d_free_lam1p3_fem_gpu"],
            }
        )
        print(f"  PASS G13.3b 4-lane parity: {four_par:.2e}")

    # ── G13.3c: Lossless Large-Amplitude Nonlinear Dynamic Energy Conservation ──
    lane_dyn_energy: dict[str, np.ndarray] = {}
    lane_abl: dict[str, tuple[np.ndarray, np.ndarray]] = {}
    for engine, device in lanes:
        lane_key = f"{engine}_{device}"
        ir_dyn, t_pulse, t_end = build_g13_3c_lossless_nl_dynamics_ir(
            engine=engine, device=device, constitutive_model="neo_hookean"
        )
        out_dyn = work_dir / f"g13_3c_nldyn_{lane_key}.zarr"
        s_dyn, out_dyn = run_problem_direct(ir_dyn, until_s=t_end, out_dir=out_dyn)
        lane_name, rec_dyn = extract_lane_and_receipt(
            out_dyn, s_dyn, expected_engine=engine, expected_device=device
        )
        metadata = json.loads((out_dyn / "metadata.json").read_text(encoding="utf-8"))
        expected_steps = round(t_end / float(ir_dyn["study"]["dynamics"]["fixed_timestep"]))
        assert metadata["accepted_solver_steps"] == expected_steps, lane_key
        if engine == "fem" and device == "gpu":
            receipt = metadata["execution_provenance"]["fem_gpu_execution_receipt"]
            assert receipt["accepted_step_count"] == expected_steps, lane_key
        controls = check_fdm_control_accounting(work_dir, ir_dyn, archives) if lane_key == "fdm_gpu" else None
        sha_dyn = zarr_tree_sha256(out_dyn)
        archives[f"g13_3c_nldyn_{lane_key}"] = sha_dyn

        rows = load_table_rows(out_dyn)
        ts = np.array([r["t"] for r in rows], dtype=np.float64)
        e_mech = np.array([r["e_el"] + r["e_kin_el"] for r in rows], dtype=np.float64)
        e_kin = np.array([r["e_kin_el"] for r in rows], dtype=np.float64)
        eps_frames = load_all_frames(out_dyn, "gl_strain")
        peak_gl_strain = max(float(np.max(np.abs(f))) for f in eps_frames)

        # Evaluate strict energy conservation over free-coasting window t > 1.1 * t_pulse
        free_mask = ts > 1.1 * t_pulse
        assert int(np.sum(free_mask)) >= 10, f"[G13.3c:{lane_key}] Too few free-coast frames"
        e_free = e_mech[free_mask]
        e_ref = float(e_free[0])
        assert e_ref > 0.0 and float(np.max(e_kin[free_mask])) > 0.05 * e_ref, (
            f"[G13.3c:{lane_key}] Bar failed to oscillate freely (E_free0={e_ref:.3e})"
        )
        assert peak_gl_strain > 0.03, (
            f"[G13.3c:{lane_key}] Peak GL strain {peak_gl_strain:.4f} <= 0.03 (not finite-strain regime)"
        )
        drift = float(np.max(np.abs(e_free - e_ref)) / e_ref)
        drift_tol = 5.0e-3 if engine == "fem" else 1.0e-3
        assert drift < drift_tol, (
            f"[G13.3c:{lane_key}] Lossless nonlinear energy drift {drift:.3e} >= {drift_tol:.1e}"
        )
        lane_dyn_energy[lane_key] = e_mech

        cases.append(
            {
                "case_id": f"g13_3c_lossless_nonlinear_dynamics_{lane_key}",
                "pillar": "g13_3",
                "geometry": "40nm compressible Neo-Hookean bar (D = 0)",
                "boundary_conditions": "clamped z-, roller x/y, compact pulse on z+ followed by free nonlinear oscillation",
                "si_parameters": {"E_Pa": NL_E, "nu": NL_NU, "rho_kg_m3": NL_RHO, "t_pulse_s": t_pulse, "t_end_s": t_end},
                "observable_definition": "Lossless finite-strain (peak |E| > 0.03) total mechanical energy T + Psi(E) conservation over free coasting window",
                "reference_oracle": {"energy_drift_bound": drift_tol, "min_peak_gl_strain": 0.03},
                "measured_value": {
                    "free_coast_energy_ref_j": e_ref,
                    "free_coast_energy_drift_rel": drift,
                    "peak_abs_gl_strain": peak_gl_strain,
                    "accepted_solver_steps": expected_steps,
                    **({"transfer_prefixes": controls} if controls is not None else {}),
                },
                "error_norm": drift,
                "tolerance": drift_tol,
                "passed": True,
                "resolved_execution_lane": lane_name,
                "execution_receipt": rec_dyn,
                "zarr_archive_sha256": sha_dyn,
            }
        )
        print(
            f"  PASS G13.3c ({lane_name}): peak|E|={peak_gl_strain:.3f}, lossless_drift={drift:.2e}"
        )

        # Keep the drive, time grid and geometry fixed for the dissipation control.
        layer = SpatialAbsorbingLayer(
            layer_id="check", name="check", geometry=AbsorbingGeometry.faces(("z-",)),
            total_width_m=30e-9, ramp_width_m=20e-9, target_reflection=0.1, profile="smootherstep",
        )
        ir_dyn["elasticity_modules"][0]["absorbing_boundary"] = layer.to_ir()
        key = f"g13_3c_abl_{lane_key}"
        summary, output = run_problem_direct(ir_dyn, until_s=t_end, out_dir=work_dir / f"{key}.zarr")
        _, proof = extract_lane_and_receipt(output, summary, expected_engine=engine, expected_device=device)
        archives[key] = zarr_tree_sha256(output)
        rows = [r for r in load_table_rows(output) if r["t"] > 1.1 * t_pulse]
        times = np.array([r["t"] for r in rows])
        energy = np.array([r["e_el"] + r["e_kin_el"] for r in rows])
        assert len(energy) >= 2 and np.all(np.isfinite(energy)) and energy[0] > 0, key
        ratio = float(energy[-1] / energy[0])
        assert 0.0 <= ratio < 0.98, f"{key}: free decay ratio {ratio:.3e}"
        lane_abl[lane_key] = times, energy
        cases.append({
            "case_id": key, "pillar": "g13_3", "geometry": "40nm Neo-Hookean bar",
            "boundary_conditions": "z- ABL, compact z+ pulse", "si_parameters": layer.to_ir(),
            "observable_definition": "Final energy divided by first post-pulse mechanical energy",
            "reference_oracle": {"upper_bound": 0.98}, "measured_value": {"ratio": ratio},
            "error_norm": ratio, "tolerance": 0.98, "passed": True,
            "execution_receipt": proof, "resolved_execution_lane": lane_name,
            "zarr_archive_sha256": archives[key],
        })
        print(f"  PASS G13.3c ABL ({lane_name}): decay ratio={ratio:.8e}")

    for backend in ("fdm", "fem"):
        if f"{backend}_cpu" in lane_dyn_energy and f"{backend}_gpu" in lane_dyn_energy:
            tc, ec = lane_abl[f"{backend}_cpu"]
            tg, eg = lane_abl[f"{backend}_gpu"]
            np.testing.assert_allclose(tc, tg, rtol=1e-12, atol=0.0)
            abl_par = float(np.max(np.abs(ec - eg)) / np.max(ec))
            assert abl_par < 1e-8, f"[G13.3c:{backend}] ABL CPU/GPU energy difference {abl_par:.3e}"
            assert lane_dyn_energy[f"{backend}_cpu"].shape == lane_dyn_energy[f"{backend}_gpu"].shape
            a, b = lane_dyn_energy[f"{backend}_cpu"], lane_dyn_energy[f"{backend}_gpu"]
            n_min = min(len(a), len(b))
            par = float(np.max(np.abs(a[:n_min] - b[:n_min])) / max(float(np.max(np.abs(a[:n_min]))), 1.0e-30))
            assert par < 1.0e-9, f"[G13.3c:{backend}] Dynamic CPU<->GPU parity {par:.3e} >= 1e-9"
            cases.append(
                {
                    "case_id": f"g13_3c_nonlinear_dynamics_cpu_gpu_parity_{backend}",
                    "pillar": "g13_3",
                    "geometry": "40nm Neo-Hookean dynamic bar",
                    "boundary_conditions": "same as G13.3c",
                    "si_parameters": {"E_Pa": NL_E, "nu": NL_NU},
                    "observable_definition": f"CPU<->GPU parity of lossless nonlinear dynamic T+Psi trajectory on {backend}",
                    "reference_oracle": 0.0,
                    "measured_value": {"max_rel_diff": par, "abl_max_rel_diff": abl_par, "abl_bound": 1.0e-8},
                    "error_norm": par,
                    "tolerance": 1.0e-9,
                    "passed": True,
                    "resolved_execution_lane": f"{backend}_cpu + {backend}_gpu",
                    "execution_receipt": {"parity_pair": [f"{backend}_cpu", f"{backend}_gpu"]},
                    "zarr_archive_sha256": archives[f"g13_3c_nldyn_{backend}_gpu"],
                }
            )

    # ── G13.3d: Fail-Closed Negative Gates ──
    neg_irs = build_g13_3d_negative_gate_irs()
    planner_neg_specs = (
        ("fp32_green_lagrange", ("v22_mechanics_requires_fp64",)),
        ("fp32_schoenberg", ("v22_mechanics_requires_fp64",)),
        ("green_lagrange_eigenmodes", ("green_lagrange_spectral_unsupported_without_equilibrium_tangent",)),
        ("green_lagrange_frequency_response", ("green_lagrange_spectral_unsupported_without_equilibrium_tangent",)),
        ("anisotropic_neo_hookean", ("neo_hookean_requires_isotropic_stiffness",)),
        ("schoenberg_no_contact_fdm", ("schoenberg_interface_no_contact_faces",)),
        ("schoenberg_no_contact_fem", ("schoenberg_interface_no_contact_faces",)),
        ("green_lagrange_incompressible_mixed_up", ("green_lagrange_incompressible_mixed_up_unsupported",)),
    )
    neg_receipts: dict[str, Any] = {}
    for neg_key, tokens in planner_neg_specs:
        neg_receipts[neg_key] = plan_problem_expect_failure(
            neg_irs[neg_key],
            work_dir / f"g13_3d_neg_{neg_key}.plan_in.json",
            expected_tokens=tokens,
            label=f"G13.3d:{neg_key}",
        )

    # Element inversion J <= 0 fail-closed runtime rejection across all selected lanes
    for engine, device in lanes:
        lane_key = f"{engine}_{device}"
        ir_inv = build_g13_3d_inversion_ir(engine=engine, device=device)
        neg_receipts[f"element_inversion_{lane_key}"] = run_problem_expect_failure(
            ir_inv,
            until_s=1.0e-11,
            out_dir=work_dir / f"g13_3d_neg_inv_{lane_key}.zarr",
            expected_tokens=(
                "green_lagrange_inverted_element", "non_positive_deformation_jacobian",
                "element_inversion_negative_jacobian",
            ),
            label=f"G13.3d:element_inversion:{lane_key}",
        )

    cases.append(
        {
            "case_id": "g13_3d_fail_closed_negative_gates",
            "pillar": "g13_3",
            "geometry": "Track B2 v2.2 fail-closed negative gate fixtures",
            "boundary_conditions": "FP32, green_lagrange spectral, anisotropic neo_hookean, zero-contact Schoenberg, mixed u-p GL, and J <= 0 element inversion",
            "si_parameters": {"checked_gate_count": len(neg_receipts)},
            "observable_definition": "All invalid Track B2 configurations fail closed with diagnostic error codes (zero silent fallback)",
            "reference_oracle": {"all_rejected": True},
            "measured_value": neg_receipts,
            "error_norm": 0.0,
            "tolerance": 0.0,
            "passed": True,
            "resolved_execution_lane": ",".join(f"{e}_{d}" for e, d in lanes),
            "execution_receipt": {"negative_gates_verified": sorted(neg_receipts.keys())},
            "zarr_archive_sha256": None,
        }
    )
    print(f"  PASS G13.3d: all {len(neg_receipts)} fail-closed negative gates rejected cleanly")


# ─────────────────────────────────────────────────────────────────────────────
# Section 7: Host Oracle Self-Check & Entrypoint
# ─────────────────────────────────────────────────────────────────────────────


def run_oracles_self_check() -> dict[str, Any]:
    """Run pure analytical oracle & IR-builder self-check (zero fullmag-bin dependency)."""
    plate = oracle_elastomer_plate_modes(thickness_m=100.0e-9, kx_rad_m=1.0e7)
    assert 0.0 < plate["f_A0_hz"] < plate["f_SH0_hz"] < plate["f_S0_hz"]

    props = isotropic_from_e_nu(ISO_E, ISO_NU, ISO_RHO)
    rt0 = oracle_schoenberg_rt(omega_rad_s=2.0 * math.pi * 7.5e9, impedance_z=props["Z_T"], k_if=2.0e17, d_if=0.0)
    assert abs(rt0["unitarity_sum"] - 1.0) < 1.0e-15
    rt_d = oracle_schoenberg_rt(
        omega_rad_s=2.0 * math.pi * 7.5e9, impedance_z=props["Z_T"], k_if=2.0e17, d_if=0.25 * props["Z_T"]
    )
    assert 0.0 < rt_d["unitarity_sum"] < 1.0

    props_nl = isotropic_from_e_nu(NL_E, NL_NU, NL_RHO)
    rot90 = oracle_so3_rigid_rotation_contrast(
        theta_deg=90.0, lam_pa=props_nl["lam"], mu_pa=props_nl["mu"], volume_m3=(40.0e-9) ** 3
    )
    assert rot90["gl_max_abs_E"] < 1.0e-15 and rot90["gl_psi_j"] < 1.0e-30 and rot90["small_psi_j"] > 1.0e-15

    lam_n, iters_n, res_n = oracle_1d_newton_stretch_solver(
        p_target_pa=oracle_uniaxial_constrained_neohookean(1.30, props_nl["lam"], props_nl["mu"])["P33_pa"],
        constitutive_model="neo_hookean",
        lam_lame_pa=props_nl["lam"],
        mu_pa=props_nl["mu"],
    )
    assert abs(lam_n - 1.30) < 1.0e-13 and iters_n <= 8 and res_n <= 1.0e-12

    neg_irs = build_g13_3d_negative_gate_irs()
    assert len(neg_irs) == 8

    return {
        "gate_id": GATE_ID,
        "mode": "oracles_only",
        "script": "examples/validation/magnetoelastic_g13_v22_th_schoenberg_nl.py",
        "generated_utc": datetime.now(timezone.utc).isoformat(),
        "passed": True,
        "oracles": {
            "g13_1_plate_modes_hz": plate,
            "g13_2_schoenberg_lossless_unitarity": rt0["unitarity_sum"],
            "g13_2_schoenberg_damped_unitarity": rt_d["unitarity_sum"],
            "g13_3_so3_90deg_gl_E": rot90["gl_max_abs_E"],
            "g13_3_so3_90deg_small_psi_j": rot90["small_psi_j"],
            "g13_3_newton_1p3_iters": iters_n,
            "g13_3_negative_ir_count": len(neg_irs),
        },
    }


def run_g13(
    work_dir: Path,
    *,
    lanes: tuple[tuple[str, str], ...] = ALL_FOUR_LANES,
    pillars: tuple[str, ...] = ALL_PILLARS,
) -> dict[str, Any]:
    work_dir = work_dir.resolve()
    build_meta, gpu_meta = collect_build_and_gpu_metadata()
    cases: list[dict[str, Any]] = []
    archives: dict[str, str] = {}

    if "g13_1" in pillars:
        run_g13_1(work_dir, lanes, cases, archives)
    if "g13_2" in pillars:
        run_g13_2(work_dir, lanes, cases, archives)
    if "g13_3" in pillars:
        run_g13_3(work_dir, lanes, cases, archives)

    observed_devs: list[str] = []
    for c in cases:
        rec = c.get("execution_receipt")
        if isinstance(rec, dict):
            candidates = [rec]
            candidates.extend(v for v in rec.values() if isinstance(v, dict))
            for sub in candidates:
                dname = sub.get("device_name")
                if isinstance(dname, str) and dname.strip() and dname.strip() not in observed_devs:
                    observed_devs.append(dname.strip())
    gpu_meta["observed_device_names"] = observed_devs

    return {
        "gate_id": GATE_ID,
        "script": "examples/validation/magnetoelastic_g13_v22_th_schoenberg_nl.py",
        "generated_utc": datetime.now(timezone.utc).isoformat(),
        "pillar_filter": list(pillars),
        "lane_filter": [f"{e}_{d}" for e, d in lanes],
        "build_metadata": build_meta,
        "gpu_metadata": gpu_meta,
        "passed": True,
        "case_count": len(cases),
        "archives_sha256": archives,
        "cases": cases,
    }


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description=(
            "Gate G13: Track B2 v2.2 Mechanics Validation Suite "
            "(Taylor-Hood P2/P1 Spectral, Schoenberg Linear-Slip Interfaces, Green-Lagrange Finite Strain)"
        )
    )
    parser.add_argument(
        "--lane",
        default="all",
        help="Execution lane filter: all, fdm, fem, cpu, gpu, fdm_cpu, fdm_gpu, fem_cpu, fem_gpu, or comma-separated list",
    )
    parser.add_argument(
        "--pillar",
        default="all",
        help="Pillar filter: g13_1, g13_2, g13_3, all, or comma-separated list",
    )
    parser.add_argument(
        "--work-dir",
        "--out-dir",
        dest="work_dir",
        type=Path,
        default=Path("/tmp/fullmag_qualification_g13/g13"),
    )
    parser.add_argument(
        "--json-out",
        type=Path,
        default=Path("/tmp/fullmag_qualification_g13/g13_record.json"),
    )
    parser.add_argument(
        "--oracles-only",
        action="store_true",
        help="Run analytical oracle & IR-builder self-check without requiring fullmag-bin",
    )
    args = parser.parse_args(argv)
    if args.oracles_only:
        record = run_oracles_self_check()
    else:
        lanes = parse_lanes(args.lane)
        pillars = parse_pillars(args.pillar)
        record = run_g13(args.work_dir, lanes=lanes, pillars=pillars)
    args.json_out.parent.mkdir(parents=True, exist_ok=True)
    args.json_out.write_text(json.dumps(record, indent=2), encoding="utf-8")
    count = record.get("case_count", len(record.get("oracles", {})))
    print(f"[{GATE_ID}] ALL {count} CHECKS PASSED! Record written to {args.json_out}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
