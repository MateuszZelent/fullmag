#!/usr/bin/env python3
"""In-process benchmark of Fullmag's native FDM CUDA solver (libfullmag_fdm.so).

Measures pure GPU time-stepping throughput (single/double, Heun, exchange + 2D
thin-film zero-padded Newell FFT demag + uniform Zeeman, STATS_NONE) across
n=32..4096 inside the built Docker DEV backend container.
"""

from __future__ import annotations

import argparse
import ctypes
import gc
import hashlib
import json
import math
import os
import re
import statistics
import subprocess
import time
from pathlib import Path
from typing import Any, Callable


SCRIPT_PATH = Path(__file__).resolve()
DEFAULT_HEADER = os.environ.get("FULLMAG_FDM_HEADER", "/opt/fullmag/source/native/include/fullmag_fdm.h")
DEFAULT_LIB_PATH = os.environ.get("FULLMAG_FDM_LIB", "/opt/fullmag/package/lib/libfullmag_fdm.so")
CUDART_CANDIDATES = ("libcudart.so", "/usr/local/cuda/lib64/libcudart.so")
DEFAULT_OUT_JSON = os.environ.get(
    "FULLMAG_BENCH_ABI_OUT", "/state/runs/docker-all/mumax3-bench/fdm_gpu_abi_results.json"
)

SCHEMA_VERSION = "fullmag.fdm_gpu_abi_benchmark.v2"
DEMAG_KERNEL_KIND = "newell_2d_exact_plus_asymptotic"
WARMUP_POLICY = "20_if_n_le_512_else_4"
ASYMPTOTIC_DISTANCE = 40

MU0 = 4.0e-7 * math.pi
DT_S = 3.4e-14
GAMMA_LL_SI = 175950000000.0 * MU0  # MuMax3 GammaLL=1.7595e11 rad/(s*T) -> mu0*GammaLL

# Reference 32x32x1 parity_128nm outcome from Fullmag FDM CPU FP64 (bench/parity).
PARITY_128NM_REF = {
    "initial_e_demag_j": 1.101563884178097e-18,
    "final_m": (0.3963661253092172, 0.8637211163701952, -0.09912954658967492),
    "e_ex_j": 2.428491008955626e-19,
    "e_demag_j": 1.245269982905796e-18,
    "e_ext_j": -4.528386166594975e-19,
    "e_total_j": 1.035280467141861e-18,
}

SCALARS = {
    "double": ctypes.c_double,
    "float": ctypes.c_float,
    "int": ctypes.c_int,
    "char": ctypes.c_char,
    "uint64_t": ctypes.c_uint64,
    "uint32_t": ctypes.c_uint32,
    "int32_t": ctypes.c_int32,
    "uint8_t": ctypes.c_uint8,
}


def strip_comments(text: str) -> str:
    return re.sub(r"/\*.*?\*/", "", re.sub(r"//[^\n]*", "", text), flags=re.S)


def parse_struct(
    text: str,
    name: str,
    known: dict[str, type],
    *,
    header: Path | str = DEFAULT_HEADER,
) -> type:
    match = re.search(r"typedef struct\s*\{([^{}]*)\}\s*" + name + r"\s*;", text)
    if match is None:
        raise RuntimeError(f"struct {name} not found in {header}")
    fields = []
    for decl in match.group(1).split(";"):
        decl = " ".join(decl.split())
        if not decl:
            continue
        m = re.fullmatch(
            r"(?:const )?([A-Za-z_][\w]*)\s*(\*?)\s*([A-Za-z_]\w*)(?:\[(\d+)\])?",
            decl,
        )
        if m is None:
            raise RuntimeError(f"unparsed field in {name}: {decl!r}")
        ctype_name, pointer, field, count = m.groups()
        if pointer:
            ctype = ctypes.c_void_p
        elif ctype_name in SCALARS:
            ctype = SCALARS[ctype_name]
        elif ctype_name in known:
            ctype = known[ctype_name]
        elif re.search(r"typedef enum\s*\{[^{}]*\}\s*" + ctype_name + r"\s*;", text):
            ctype = ctypes.c_int
        else:
            raise RuntimeError(f"unknown type {ctype_name} in {name}")
        fields.append((field, ctype * int(count) if count else ctype))
    return type(name, (ctypes.Structure,), {"_fields_": fields})


def enum_value(text: str, name: str) -> int:
    match = re.search(r"\b" + name + r"\s*=\s*(\d+)", text)
    if match is None:
        raise RuntimeError(f"enum value {name} not found")
    return int(match.group(1))


def _sha256_file(path: Path | str) -> str:
    p = Path(path)
    if not p.is_file():
        return "missing"
    h = hashlib.sha256()
    with p.open("rb") as handle:
        while True:
            chunk = handle.read(1024 * 1024)
            if not chunk:
                break
            h.update(chunk)
    return h.hexdigest()


def _detect_git_commit() -> str:
    for probe in (SCRIPT_PATH.parent, Path("/opt/fullmag/source")):
        if not probe.exists():
            continue
        res = subprocess.run(
            ["git", "-C", str(probe), "rev-parse", "HEAD"],
            capture_output=True,
            text=True,
            check=False,
        )
        if res.returncode == 0 and res.stdout.strip():
            return res.stdout.strip()
    for env_key in ("FULLMAG_GIT_COMMIT", "FULLMAG_COMMIT"):
        val = os.environ.get(env_key, "").strip()
        if val:
            return val
    return "unknown"


def _check_rc(rc: int, op_name: str, lib: Any = None, handle: Any = None) -> None:
    if int(rc) == 0:
        return
    detail = ""
    if lib is not None and hasattr(lib, "fullmag_fdm_backend_last_error"):
        err = lib.fullmag_fdm_backend_last_error(handle)
        if err:
            detail = f": {err.decode('utf-8', errors='replace')}"
    raise RuntimeError(f"{op_name} failed rc={rc}{detail}")


def _kahan_sum(terms: list[float]) -> float:
    total = 0.0
    comp = 0.0
    for val in terms:
        y = val - comp
        t = total + y
        comp = (t - total) - y
        total = t
    return total


def newell_f(x: float, y: float, z: float) -> float:
    """Diagonal Newell base function f(x, y, z) matching newell.rs:26-63."""
    x2 = x * x
    y2 = y * y
    z2 = z * z
    r2 = x2 + y2 + z2
    if r2 < 1e-300:
        return 0.0
    r = math.sqrt(r2)
    result = (2.0 * x2 - y2 - z2) * r / 6.0

    rxz2 = x2 + z2
    if rxz2 > 1e-300:
        arg = 2.0 * y * (y + r) / rxz2
        if arg > -1.0:
            result += y * (z2 - x2) / 4.0 * math.log1p(arg)

    rxy2 = x2 + y2
    if rxy2 > 1e-300:
        arg = 2.0 * z * (z + r) / rxy2
        if arg > -1.0:
            result += z * (y2 - x2) / 4.0 * math.log1p(arg)

    if abs(x) > 1e-300:
        result -= x * y * z * math.atan(y * z / (x * r))

    return result


def newell_g(x: float, y: float, z: float) -> float:
    """Off-diagonal Newell base function g(x, y, z) matching newell.rs:68-126."""
    x2 = x * x
    y2 = y * y
    z2 = z * z
    r2 = x2 + y2 + z2
    if r2 < 1e-300:
        return 0.0
    r = math.sqrt(r2)
    result = -x * y * r / 3.0

    rxy2 = x2 + y2
    if rxy2 > 1e-300:
        arg = 2.0 * z * (z + r) / rxy2
        if arg > -1.0:
            result += x * y * z * math.log1p(arg) / 2.0

    ryz2 = y2 + z2
    if ryz2 > 1e-300:
        arg = 2.0 * x * (x + r) / ryz2
        if arg > -1.0:
            result += y * (3.0 * z2 - y2) * math.log1p(arg) / 12.0

    rxz2 = x2 + z2
    if rxz2 > 1e-300:
        arg = 2.0 * y * (y + r) / rxz2
        if arg > -1.0:
            result += x * (3.0 * z2 - x2) * math.log1p(arg) / 12.0

    if abs(z) > 1e-300:
        result -= z2 * z / 6.0 * math.atan(x * y / (z * r))
    if abs(y) > 1e-300:
        result -= y2 * z / 2.0 * math.atan(x * z / (y * r))
    if abs(x) > 1e-300:
        result -= x2 * z / 2.0 * math.atan(y * z / (x * r))

    return result


def ldia_direct(
    x: float,
    y: float,
    z: float,
    hx: float,
    hy: float,
    hz: float,
    base: Callable[[float, float, float], float],
) -> float:
    """27-point stencil Newell integration matching newell.rs:230-254."""
    weights = (-1.0, 2.0, -1.0)
    terms: list[float] = []
    for k, wz in enumerate(weights):
        zc = z + (k - 1) * hz
        for j, wy in enumerate(weights):
            yc = y + (j - 1) * hy
            wzy = wy * wz
            for i, wx in enumerate(weights):
                xc = x + (i - 1) * hx
                terms.append(wx * wzy * base(xc, yc, zc))
    return _kahan_sum(terms) / (4.0 * math.pi * hx * hy * hz)


def _first_quadrant_newell_2d(
    nx: int,
    ny: int,
    dx: float,
    dy: float,
    dz: float,
) -> tuple[Any, Any | None, Any, Any]:
    import numpy as np

    vol = dx * dy * dz
    scale = vol / (4.0 * math.pi)
    ii = np.arange(nx, dtype=np.float64)[None, :]
    jj = np.arange(ny, dtype=np.float64)[:, None]
    x = ii * dx
    y = jj * dy
    r2 = x * x + y * y
    exact_mask = (
        (np.arange(nx)[None, :] < ASYMPTOTIC_DISTANCE)
        & (np.arange(ny)[:, None] < ASYMPTOTIC_DISTANCE)
        & ((np.arange(nx)[None, :] ** 2 + np.arange(ny)[:, None] ** 2) < ASYMPTOTIC_DISTANCE ** 2)
    )

    q_xx = np.zeros((ny, nx), dtype=np.float64)
    q_zz = np.zeros((ny, nx), dtype=np.float64)
    q_xy = np.zeros((ny, nx), dtype=np.float64)

    far_mask = ~exact_mask
    if np.any(far_mask):
        r2_far = r2[far_mask]
        inv_r = 1.0 / np.sqrt(r2_far)
        inv_r3 = inv_r / r2_far
        inv_r5 = inv_r3 / r2_far
        xf = x.repeat(ny, axis=0)[far_mask]
        yf = y.repeat(nx, axis=1)[far_mask]
        q_xx[far_mask] = scale * (inv_r3 - 3.0 * xf * xf * inv_r5)
        q_zz[far_mask] = scale * inv_r3
        q_xy[far_mask] = scale * (-3.0 * xf * yf * inv_r5)

    same_sq = nx == ny and math.isclose(dx, dy, rel_tol=0.0, abs_tol=1e-18)
    q_yy = None if same_sq else np.zeros((ny, nx), dtype=np.float64)
    if q_yy is not None and np.any(far_mask):
        r2_far = r2[far_mask]
        inv_r3 = (1.0 / np.sqrt(r2_far)) / r2_far
        inv_r5 = inv_r3 / r2_far
        yf = y.repeat(nx, axis=1)[far_mask]
        q_yy[far_mask] = scale * (inv_r3 - 3.0 * yf * yf * inv_r5)

    lim_x = min(nx, ASYMPTOTIC_DISTANCE)
    lim_y = min(ny, ASYMPTOTIC_DISTANCE)
    r2_lim = ASYMPTOTIC_DISTANCE * ASYMPTOTIC_DISTANCE
    for j in range(lim_y):
        yj = j * dy
        j2 = j * j
        for i in range(lim_x):
            if i * i + j2 >= r2_lim:
                break
            xi = i * dx
            q_xx[j, i] = ldia_direct(xi, yj, 0.0, dx, dy, dz, newell_f)
            q_zz[j, i] = ldia_direct(0.0, yj, xi, dz, dy, dx, newell_f)
            q_xy[j, i] = ldia_direct(xi, yj, 0.0, dx, dy, dz, newell_g)
            if q_yy is not None:
                q_yy[j, i] = ldia_direct(yj, xi, 0.0, dy, dx, dz, newell_f)

    return q_xx, q_yy, q_zz, q_xy


def _wrap_2d_quadrant(q: Any, sx_neg: float, sy_neg: float) -> Any:
    import numpy as np

    ny, nx = q.shape
    px = 2 * nx
    py = 2 * ny
    plane = np.zeros((py, px), dtype=np.float64)
    plane[:ny, :nx] = q
    if nx > 1:
        plane[:ny, px - nx + 1 : px] = sx_neg * q[:, nx - 1 : 0 : -1]
    if ny > 1:
        plane[py - ny + 1 : py, :nx] = sy_neg * q[ny - 1 : 0 : -1, :]
    if nx > 1 and ny > 1:
        plane[py - ny + 1 : py, px - nx + 1 : px] = (sx_neg * sy_neg) * q[ny - 1 : 0 : -1, nx - 1 : 0 : -1]
    return plane


def compute_newell_2d_realspace(
    nx: int,
    ny: int,
    dx: float,
    dy: float,
    dz: float,
) -> dict[str, Any]:
    """Return padded (py, px) float64 unnegated Newell tensor components for 2D nz=1."""
    q_xx, q_yy, q_zz, q_xy = _first_quadrant_newell_2d(nx, ny, dx, dy, dz)
    r_xx = _wrap_2d_quadrant(q_xx, 1.0, 1.0)
    r_yy = r_xx.T.copy() if q_yy is None else _wrap_2d_quadrant(q_yy, 1.0, 1.0)
    r_zz = _wrap_2d_quadrant(q_zz, 1.0, 1.0)
    r_xy = _wrap_2d_quadrant(q_xy, -1.0, -1.0)
    return {"xx": r_xx, "yy": r_yy, "zz": r_zz, "xy": r_xy}


def _rfft2_to_full_complex(plane_2d: Any) -> Any:
    import numpy as np

    py, px = plane_2d.shape
    sx = px // 2 + 1
    half = np.fft.rfft2(plane_2d)
    full = np.empty((py, px), dtype=np.complex128)
    full[:, :sx] = half
    if px > 2:
        ky_neg = (-np.arange(py)) % py
        full[:, px // 2 + 1 :] = np.conj(half[ky_neg, px // 2 - 1 : 0 : -1])
    return full


def build_newell_2d_demag_spectra(
    nx: int,
    ny: int,
    dx: float,
    dy: float,
    dz: float,
) -> dict[str, Any]:
    """Build unnegated, unnormalized full complex spectra laid out as interleaved float64 (X fastest)."""
    import numpy as np

    px = 2 * nx
    py = 2 * ny
    q_xx, q_yy, q_zz, q_xy = _first_quadrant_newell_2d(nx, ny, dx, dy, dz)

    r_xx = _wrap_2d_quadrant(q_xx, 1.0, 1.0)
    del q_xx
    c_xx = _rfft2_to_full_complex(r_xx)
    del r_xx

    if q_yy is None:
        c_yy = np.ascontiguousarray(c_xx.T)
    else:
        r_yy = _wrap_2d_quadrant(q_yy, 1.0, 1.0)
        del q_yy
        c_yy = _rfft2_to_full_complex(r_yy)
        del r_yy

    r_zz = _wrap_2d_quadrant(q_zz, 1.0, 1.0)
    del q_zz
    c_zz = _rfft2_to_full_complex(r_zz)
    del r_zz

    r_xy = _wrap_2d_quadrant(q_xy, -1.0, -1.0)
    del q_xy
    c_xy = _rfft2_to_full_complex(r_xy)
    del r_xy

    spec_zero = np.zeros(2 * px * py, dtype=np.float64)
    return {
        "px": px,
        "py": py,
        "pz": 1,
        "spec_len": 2 * px * py,
        "xx": c_xx.view(np.float64).ravel(),
        "yy": c_yy.view(np.float64).ravel(),
        "zz": c_zz.view(np.float64).ravel(),
        "xy": c_xy.view(np.float64).ravel(),
        "xz": spec_zero,
        "yz": spec_zero,
        "_keepalive": (c_xx, c_yy, c_zz, c_xy, spec_zero),
    }


def load_cudart() -> ctypes.CDLL:
    for cand in CUDART_CANDIDATES:
        try:
            lib = ctypes.CDLL(cand)
            lib.cudaDeviceSynchronize.restype = ctypes.c_int
            lib.cudaDeviceSynchronize.argtypes = []
            return lib
        except OSError:
            continue
    raise RuntimeError("Failed to load libcudart.so")


def gpu0_status() -> dict[str, Any]:
    res = subprocess.run(
        [
            "nvidia-smi",
            "--query-gpu=index,name,utilization.gpu,memory.used,memory.total",
            "--format=csv,noheader,nounits",
        ],
        capture_output=True,
        text=True,
        check=True,
    )
    for line in res.stdout.strip().splitlines():
        parts = [p.strip() for p in line.split(",")]
        if parts and int(parts[0]) == 0:
            return {
                "index": 0,
                "name": parts[1],
                "util_pct": float(parts[2]),
                "mem_used_mib": float(parts[3]),
                "mem_total_mib": float(parts[4]),
            }
    raise RuntimeError("GPU 0 not visible")


def step_count_for_size(n: int) -> int:
    if n <= 128:
        return 2000
    if n == 256:
        return 1000
    if n == 512:
        return 500
    if n == 1024:
        return 200
    return 100


def warmup_for_size(n: int) -> int:
    return 20 if n <= 512 else 4


def upsert_row(results: dict[str, Any], lane_key: str, row: dict[str, Any]) -> None:
    existing = [r for r in results.get(lane_key, []) if r.get("n") != row.get("n")]
    existing.append(row)
    existing.sort(key=lambda r: r["n"])
    results[lane_key] = existing


def _populate_plan(
    *,
    plan_t: type,
    nx: int,
    ny: int,
    dx: float,
    dy: float,
    dz: float,
    precision_code: int,
    integrator_heun: int,
    stats_none: int,
    exch_harmonic: int,
    m0: Any,
    spectra: dict[str, Any],
) -> Any:
    plan = plan_t()
    plan.grid.nx = nx
    plan.grid.ny = ny
    plan.grid.nz = 1
    plan.grid.dx = dx
    plan.grid.dy = dy
    plan.grid.dz = dz
    plan.material.saturation_magnetisation = 800_000.0
    plan.material.exchange_stiffness = 13.0e-12
    plan.material.damping = 0.01
    plan.material.gyromagnetic_ratio = GAMMA_LL_SI
    plan.precision = precision_code
    plan.integrator = integrator_heun
    plan.disable_precession = 0
    plan.enable_exchange = 1
    plan.enable_demag = 1
    plan.has_external_field = 1
    plan.external_field_am[0] = 0.0
    plan.external_field_am[1] = 0.01 / MU0
    plan.external_field_am[2] = 0.0

    plan.demag_kernel_xx_spectrum = spectra["xx"].ctypes.data
    plan.demag_kernel_yy_spectrum = spectra["yy"].ctypes.data
    plan.demag_kernel_zz_spectrum = spectra["zz"].ctypes.data
    plan.demag_kernel_xy_spectrum = spectra["xy"].ctypes.data
    plan.demag_kernel_xz_spectrum = spectra["xz"].ctypes.data
    plan.demag_kernel_yz_spectrum = spectra["yz"].ctypes.data
    plan.demag_kernel_spectrum_len = spectra["spec_len"]
    plan.demag_fft_nx = spectra["px"]
    plan.demag_fft_ny = spectra["py"]
    plan.demag_fft_nz = spectra["pz"]

    plan.initial_magnetization_xyz = m0.ctypes.data
    plan.initial_magnetization_len = m0.size
    plan.stats_mode = stats_none
    plan.stats_stride = 1
    plan.exchange_pair_default = exch_harmonic
    return plan


def run_self_check(
    *,
    lib: Any,
    cudart: Any,
    plan_t: type,
    stats_t: type,
    precision: str,
    precision_code: int,
    integrator_heun: int,
    stats_none: int,
    stats_full: int,
    exch_harmonic: int,
    obs_h_demag: int,
    parity_ref: dict[str, Any],
) -> dict[str, Any]:
    """Verify live GPU H_demag convolution (8x8x1) and 100 ps precession parity (32x32x1)."""
    import numpy as np

    dx = dy = dz = 4.0e-9
    ms = 800_000.0

    # Check 1: 8x8x1 non-uniform texture direct real-space vs GPU FFT H_demag.
    nx1 = ny1 = 8
    n1_cells = nx1 * ny1
    xx = np.arange(nx1, dtype=np.float64)[None, :]
    yy = np.arange(ny1, dtype=np.float64)[:, None]
    theta = 0.4 + 0.35 * np.cos(0.45 * xx + 0.31 * yy)
    phi = 0.55 * np.sin(0.51 * xx - 0.39 * yy) + 0.25
    mx = np.sin(theta) * np.cos(phi)
    my = np.sin(theta) * np.sin(phi)
    mz = np.cos(theta)
    m1 = np.ascontiguousarray(np.stack([mx, my, mz], axis=-1).reshape(n1_cells, 3), dtype=np.float64)

    real_n = compute_newell_2d_realspace(nx1, ny1, dx, dy, dz)
    px1, py1 = 2 * nx1, 2 * ny1
    h_ref = np.zeros((n1_cells, 3), dtype=np.float64)
    for yi in range(ny1):
        for xi in range(nx1):
            ci = yi * nx1 + xi
            sx_sum = 0.0
            sy_sum = 0.0
            sz_sum = 0.0
            for yj in range(ny1):
                dy_idx = (yi - yj) % py1
                for xj in range(nx1):
                    dx_idx = (xi - xj) % px1
                    cj = yj * nx1 + xj
                    mjx, mjy, mjz = m1[cj]
                    nxx = real_n["xx"][dy_idx, dx_idx]
                    nyy = real_n["yy"][dy_idx, dx_idx]
                    nzz = real_n["zz"][dy_idx, dx_idx]
                    nxy = real_n["xy"][dy_idx, dx_idx]
                    sx_sum += nxx * mjx + nxy * mjy
                    sy_sum += nxy * mjx + nyy * mjy
                    sz_sum += nzz * mjz
            h_ref[ci, 0] = -ms * sx_sum
            h_ref[ci, 1] = -ms * sy_sum
            h_ref[ci, 2] = -ms * sz_sum

    spec1 = build_newell_2d_demag_spectra(nx1, ny1, dx, dy, dz)
    plan1 = _populate_plan(
        plan_t=plan_t,
        nx=nx1,
        ny=ny1,
        dx=dx,
        dy=dy,
        dz=dz,
        precision_code=precision_code,
        integrator_heun=integrator_heun,
        stats_none=stats_none,
        exch_harmonic=exch_harmonic,
        m0=m1,
        spectra=spec1,
    )
    handle1 = lib.fullmag_fdm_backend_create(ctypes.byref(plan1))
    if not handle1:
        raise RuntimeError("self-check 8x8x1 create returned NULL")
    try:
        err1 = lib.fullmag_fdm_backend_last_error(handle1)
        if err1:
            raise RuntimeError(err1.decode("utf-8", errors="replace"))
        stats1 = stats_t()
        _check_rc(lib.fullmag_fdm_backend_snapshot_stats(handle1, ctypes.byref(stats1)), "snapshot_stats(8x8)", lib, handle1)
        _check_rc(cudart.cudaDeviceSynchronize(), "cudaDeviceSynchronize(8x8)")
        h_gpu = np.empty(3 * n1_cells, dtype=np.float64)
        _check_rc(
            lib.fullmag_fdm_backend_copy_field_f64(
                handle1, obs_h_demag, h_gpu.ctypes.data, 3 * n1_cells
            ),
            "copy_field_f64(H_DEMAG)",
            lib,
            handle1,
        )
        h_gpu = h_gpu.reshape(n1_cells, 3)
        rel_h_demag_8x8 = float(
            np.linalg.norm(h_gpu - h_ref) / max(np.linalg.norm(h_ref), 1.0e-30)
        )
        max_h_demag_tol = 1.0e-5 if precision == "single" else 1.0e-12
        if rel_h_demag_8x8 >= max_h_demag_tol:
            raise RuntimeError(
                f"self-check 8x8 H_DEMAG rel error {rel_h_demag_8x8:.3e} >= {max_h_demag_tol:.1e}"
            )
    finally:
        lib.fullmag_fdm_backend_destroy(handle1)
    del spec1, m1, h_ref

    # Check 2: 32x32x1 parity_128nm (100 ps, dt=1e-13s).
    nx2 = ny2 = 32
    n2_cells = nx2 * ny2
    m2 = np.zeros((n2_cells, 3), dtype=np.float64)
    m2[:, 0] = 1.0
    spec2 = build_newell_2d_demag_spectra(nx2, ny2, dx, dy, dz)
    plan2 = _populate_plan(
        plan_t=plan_t,
        nx=nx2,
        ny=ny2,
        dx=dx,
        dy=dy,
        dz=dz,
        precision_code=precision_code,
        integrator_heun=integrator_heun,
        stats_none=stats_full,
        exch_harmonic=exch_harmonic,
        m0=m2,
        spectra=spec2,
    )
    handle2 = lib.fullmag_fdm_backend_create(ctypes.byref(plan2))
    if not handle2:
        raise RuntimeError("self-check 32x32x1 create returned NULL")
    try:
        err2 = lib.fullmag_fdm_backend_last_error(handle2)
        if err2:
            raise RuntimeError(err2.decode("utf-8", errors="replace"))
        stats_init = stats_t()
        _check_rc(
            lib.fullmag_fdm_backend_snapshot_stats(handle2, ctypes.byref(stats_init)),
            "snapshot_stats(t=0)",
            lib,
            handle2,
        )
        e0_demag = float(stats_init.demag_energy_joules)
        e0_ref = float(parity_ref["initial_e_demag_j"])
        rel_e0 = abs(e0_demag - e0_ref) / max(abs(e0_ref), 1.0e-30)

        step_stats = stats_t()
        for _ in range(1000):
            _check_rc(lib.fullmag_fdm_backend_step(handle2, 1.0e-13, ctypes.byref(step_stats)), "step(32x32)", lib, handle2)
        _check_rc(cudart.cudaDeviceSynchronize(), "cudaDeviceSynchronize(32x32)")

        stats_end = stats_t()
        _check_rc(
            lib.fullmag_fdm_backend_snapshot_stats(handle2, ctypes.byref(stats_end)),
            "snapshot_stats(100ps)",
            lib,
            handle2,
        )
        avg_m = (ctypes.c_double * 3)()
        _check_rc(
            lib.fullmag_fdm_backend_average_magnetization_f64(handle2, avg_m),
            "average_magnetization_f64(100ps)",
            lib,
            handle2,
        )
        m_final = [float(avg_m[0]), float(avg_m[1]), float(avg_m[2])]
        m_ref = parity_ref["final_m"]
        dm_l2 = math.sqrt(sum((a - b) ** 2 for a, b in zip(m_final, m_ref)))

        etot_fin = float(stats_end.total_energy_joules)
        etot_ref = float(parity_ref["e_total_j"])
        rel_etot = abs(etot_fin - etot_ref) / max(abs(etot_ref), 1.0e-30)

        tol_e = 1.0e-5 if precision == "single" else 1.0e-9
        tol_m = 1.0e-6 if precision == "single" else 1.0e-10
        if rel_e0 >= tol_e:
            raise RuntimeError(f"self-check 32x32 E_demag(0) rel err {rel_e0:.3e} >= {tol_e:.1e}")
        if dm_l2 >= tol_m:
            raise RuntimeError(f"self-check 32x32 m(100ps) ||dm||_2 {dm_l2:.3e} >= {tol_m:.1e}")
        if rel_etot >= tol_e:
            raise RuntimeError(f"self-check 32x32 E_total(100ps) rel err {rel_etot:.3e} >= {tol_e:.1e}")
    finally:
        lib.fullmag_fdm_backend_destroy(handle2)
    del spec2, m2

    check_summary = {
        "passed": True,
        "precision": precision,
        "nonuniform_8x8_rel_h_demag_err": rel_h_demag_8x8,
        "parity_32x32_initial_e_demag_j": e0_demag,
        "parity_32x32_initial_e_demag_rel_err": rel_e0,
        "parity_32x32_final_m": m_final,
        "parity_32x32_final_dm_l2": dm_l2,
        "parity_32x32_final_e_total_j": etot_fin,
        "parity_32x32_final_e_total_rel_err": rel_etot,
    }
    print(
        f"  SELF-CHECK [{precision}] PASSED: 8x8 rel_H_demag={rel_h_demag_8x8:.3e}, "
        f"32x32 rel_E0={rel_e0:.3e}, ||dm(100ps)||_2={dm_l2:.3e}, rel_Etot={rel_etot:.3e}",
        flush=True,
    )
    return check_summary


def _load_parity_ref(parity_ref_path: Path | None) -> dict[str, Any]:
    if parity_ref_path is None:
        return dict(PARITY_128NM_REF)
    raw = json.loads(parity_ref_path.read_text(encoding="utf-8"))
    if "parity_128nm" in raw and "solvers" in raw["parity_128nm"]:
        entry = raw["parity_128nm"]["solvers"]["parity_fdm_cpu_fp64"]
        fin = entry["final"]
        return {
            "initial_e_demag_j": float(entry["aligned_rows"][0]["E_demag"]),
            "final_m": (float(fin["mx"]), float(fin["my"]), float(fin["mz"])),
            "e_ex_j": float(fin["E_ex_J"]),
            "e_demag_j": float(fin["E_demag_J"]),
            "e_ext_j": float(fin["E_Zeeman_J"]),
            "e_total_j": float(fin["E_total_J"]),
        }
    return {
        "initial_e_demag_j": float(raw["initial_e_demag_j"]),
        "final_m": tuple(float(v) for v in raw["final_m"]),
        "e_ex_j": float(raw["e_ex_j"]),
        "e_demag_j": float(raw["e_demag_j"]),
        "e_ext_j": float(raw["e_ext_j"]),
        "e_total_j": float(raw["e_total_j"]),
    }


def _validate_telemetry(
    *,
    precision: str,
    expected_steps: int,
    stats: Any,
    pipe: Any,
    ws: Any,
    ppol: Any,
    pol_full_double: int,
    pol_single_fp64_red: int,
) -> None:
    if int(ws.observed_step_count) != expected_steps:
        raise RuntimeError(f"observed_step_count={ws.observed_step_count} != expected={expected_steps}")
    if int(pipe.direct_fused_field_rhs_launch_count) != 2 * expected_steps:
        raise RuntimeError(
            f"direct_fused_field_rhs_launch_count={pipe.direct_fused_field_rhs_launch_count} != {2 * expected_steps}"
        )
    if int(ws.step_fft_plan_creation_count) != 0:
        raise RuntimeError(f"step_fft_plan_creation_count={ws.step_fft_plan_creation_count} != 0")
    if int(ws.step_device_allocation_count) != 0:
        raise RuntimeError(f"step_device_allocation_count={ws.step_device_allocation_count} != 0")
    if int(stats.hot_loop_d2h_bytes) != 0:
        raise RuntimeError(f"hot_loop_d2h_bytes={stats.hot_loop_d2h_bytes} != 0")
    if int(stats.hot_loop_host_sync_count) != 0:
        raise RuntimeError(f"hot_loop_host_sync_count={stats.hot_loop_host_sync_count} != 0")
    expected_realization = pol_single_fp64_red if precision == "single" else pol_full_double
    if int(ppol.realization) != expected_realization:
        raise RuntimeError(
            f"precision_policy realization={ppol.realization} != expected={expected_realization}"
        )


def run_benchmark(
    *,
    precision: str,
    sizes: list[int],
    header: Path,
    lib_path: str,
    out_json: Path,
    resume: bool = False,
    parity_ref_path: Path | None = None,
    commit: str | None = None,
) -> int:
    import numpy as np

    if out_json.exists() and not resume:
        raise RuntimeError(
            f"Refusing to overwrite/merge existing {out_json} without --resume"
        )

    os.environ["CUDA_VISIBLE_DEVICES"] = "0"
    gpu0 = gpu0_status()
    print(f"GPU 0 status ({precision}): {gpu0}", flush=True)
    if gpu0["util_pct"] > 5.0:
        raise RuntimeError(f"GPU 0 busy: util={gpu0['util_pct']}%")

    text = strip_comments(header.read_text(encoding="utf-8"))
    known: dict[str, type] = {}
    for sname in ("fullmag_fdm_grid_desc", "fullmag_fdm_material_desc"):
        known[sname] = parse_struct(text, sname, known, header=header)
    plan_t = parse_struct(text, "fullmag_fdm_plan_desc", known, header=header)
    stats_t = parse_struct(text, "fullmag_fdm_step_stats", known, header=header)
    devinfo_t = parse_struct(text, "fullmag_fdm_device_info", known, header=header)
    pipe_t = parse_struct(text, "fullmag_fdm_local_pipeline_telemetry_v1", known, header=header)
    ws_t = parse_struct(text, "fullmag_fdm_gpu_workspace_telemetry_v1", known, header=header)
    ppol_t = parse_struct(text, "fullmag_fdm_precision_policy_telemetry_v1", known, header=header)
    epcache_t = parse_struct(text, "fullmag_fdm_endpoint_cache_telemetry_v1", known, header=header)

    assert ctypes.sizeof(pipe_t) == 208
    assert ctypes.sizeof(ws_t) == 160
    assert ctypes.sizeof(ppol_t) == 40
    assert ctypes.sizeof(epcache_t) == 240

    lib = ctypes.CDLL(lib_path)
    cudart = load_cudart()

    lib.fullmag_fdm_is_available.restype = ctypes.c_int
    lib.fullmag_fdm_is_available.argtypes = []
    lib.fullmag_fdm_backend_create.restype = ctypes.c_void_p
    lib.fullmag_fdm_backend_create.argtypes = [ctypes.POINTER(plan_t)]
    lib.fullmag_fdm_backend_last_error.restype = ctypes.c_char_p
    lib.fullmag_fdm_backend_last_error.argtypes = [ctypes.c_void_p]
    lib.fullmag_fdm_backend_destroy.restype = None
    lib.fullmag_fdm_backend_destroy.argtypes = [ctypes.c_void_p]
    lib.fullmag_fdm_backend_step.restype = ctypes.c_int
    lib.fullmag_fdm_backend_step.argtypes = [ctypes.c_void_p, ctypes.c_double, ctypes.POINTER(stats_t)]
    lib.fullmag_fdm_backend_snapshot_stats.restype = ctypes.c_int
    lib.fullmag_fdm_backend_snapshot_stats.argtypes = [ctypes.c_void_p, ctypes.POINTER(stats_t)]
    lib.fullmag_fdm_backend_average_magnetization_f64.restype = ctypes.c_int
    lib.fullmag_fdm_backend_average_magnetization_f64.argtypes = [ctypes.c_void_p, ctypes.c_double * 3]
    lib.fullmag_fdm_backend_copy_field_f64.restype = ctypes.c_int
    lib.fullmag_fdm_backend_copy_field_f64.argtypes = [
        ctypes.c_void_p,
        ctypes.c_int,
        ctypes.c_void_p,
        ctypes.c_uint64,
    ]
    lib.fullmag_fdm_backend_get_device_info.restype = ctypes.c_int
    lib.fullmag_fdm_backend_get_device_info.argtypes = [ctypes.c_void_p, ctypes.POINTER(devinfo_t)]
    lib.fullmag_fdm_backend_get_local_pipeline_telemetry_v1.restype = ctypes.c_int
    lib.fullmag_fdm_backend_get_local_pipeline_telemetry_v1.argtypes = [ctypes.c_void_p, ctypes.POINTER(pipe_t)]
    lib.fullmag_fdm_backend_get_gpu_workspace_telemetry_v1.restype = ctypes.c_int
    lib.fullmag_fdm_backend_get_gpu_workspace_telemetry_v1.argtypes = [ctypes.c_void_p, ctypes.POINTER(ws_t)]
    lib.fullmag_fdm_backend_get_precision_policy_telemetry_v1.restype = ctypes.c_int
    lib.fullmag_fdm_backend_get_precision_policy_telemetry_v1.argtypes = [ctypes.c_void_p, ctypes.POINTER(ppol_t)]
    lib.fullmag_fdm_backend_get_endpoint_cache_telemetry_v1.restype = ctypes.c_int
    lib.fullmag_fdm_backend_get_endpoint_cache_telemetry_v1.argtypes = [ctypes.c_void_p, ctypes.POINTER(epcache_t)]

    if lib.fullmag_fdm_is_available() == 0:
        raise RuntimeError("fullmag_fdm_is_available() == 0")

    prec_enum = {
        "single": enum_value(text, "FULLMAG_FDM_PRECISION_SINGLE"),
        "double": enum_value(text, "FULLMAG_FDM_PRECISION_DOUBLE"),
    }
    integrator_heun = enum_value(text, "FULLMAG_FDM_INTEGRATOR_HEUN")
    stats_full = enum_value(text, "FULLMAG_FDM_STATS_FULL")
    stats_none = enum_value(text, "FULLMAG_FDM_STATS_NONE")
    exch_harmonic = enum_value(text, "FULLMAG_FDM_EXCHANGE_PAIR_HARMONIC_MEAN")
    obs_h_demag = enum_value(text, "FULLMAG_FDM_OBSERVABLE_H_DEMAG")
    pol_full_double = enum_value(text, "FULLMAG_FDM_PRECISION_POLICY_FULL_DOUBLE")
    pol_single_fp64_red = enum_value(text, "FULLMAG_FDM_PRECISION_POLICY_SINGLE_STORAGE_FP64_REDUCTION")

    provenance = {
        "git_commit": commit or _detect_git_commit(),
        "lib_sha256": _sha256_file(lib_path),
        "header_sha256": _sha256_file(header),
        "script_sha256": _sha256_file(SCRIPT_PATH),
        "warmup_policy": WARMUP_POLICY,
        "demag_kernel_kind": DEMAG_KERNEL_KIND,
        "asymptotic_distance": ASYMPTOTIC_DISTANCE,
        "parameters": {
            "ms_a_per_m": 800_000.0,
            "aex_j_per_m": 13.0e-12,
            "alpha": 0.01,
            "gamma_ll_si": GAMMA_LL_SI,
            "bext_t": [0.0, 0.01, 0.0],
            "m0": [1.0, 0.0, 0.0],
            "cell_m": [4.0e-9, 4.0e-9, 4.0e-9],
            "dt_s": DT_S,
        },
    }

    if resume and out_json.is_file():
        results = json.loads(out_json.read_text(encoding="utf-8"))
        if results.get("schema") != SCHEMA_VERSION:
            raise RuntimeError(f"Cannot --resume schema {results.get('schema')!r}; expected {SCHEMA_VERSION}")
        if results.get("demag_kernel_kind") != DEMAG_KERNEL_KIND:
            raise RuntimeError(f"Cannot --resume demag_kernel_kind {results.get('demag_kernel_kind')!r}")
        existing_prov = results.get("provenance") or {}
        for k in ("lib_sha256", "header_sha256", "script_sha256", "warmup_policy", "git_commit"):
            if existing_prov.get(k) != provenance[k]:
                raise RuntimeError(f"Cannot --resume mismatched provenance.{k}: {existing_prov.get(k)!r} != {provenance[k]!r}")
    else:
        results = {
            "schema": SCHEMA_VERSION,
            "demag_kernel_kind": DEMAG_KERNEL_KIND,
            "lib_path": lib_path,
            "header_path": str(header),
            "gpu0": gpu0,
            "dt_s": DT_S,
            "integrator": "heun",
            "stats_mode": "FULLMAG_FDM_STATS_NONE",
            "provenance": provenance,
            "self_check": {},
            "fdm_gpu_fp32": [],
            "fdm_gpu_fp64": [],
        }

    parity_ref = _load_parity_ref(parity_ref_path)
    self_check_res = run_self_check(
        lib=lib,
        cudart=cudart,
        plan_t=plan_t,
        stats_t=stats_t,
        precision=precision,
        precision_code=prec_enum[precision],
        integrator_heun=integrator_heun,
        stats_none=stats_none,
        stats_full=stats_full,
        exch_harmonic=exch_harmonic,
        obs_h_demag=obs_h_demag,
        parity_ref=parity_ref,
    )
    results.setdefault("self_check", {})[precision] = self_check_res
    results["self_check"]["passed"] = all(
        bool(v.get("passed"))
        for k, v in results["self_check"].items()
        if isinstance(v, dict)
    )

    out_json.parent.mkdir(parents=True, exist_ok=True)
    lane_key = "fdm_gpu_fp32" if precision == "single" else "fdm_gpu_fp64"
    repeats = 3

    for n in sizes:
        n_cells = n * n
        n_steps = step_count_for_size(n)
        warmup_steps = warmup_for_size(n)
        px = 2 * n
        py = 2 * n
        pz = 1

        print(
            f"\n>>> [{lane_key}] n={n} ({n_cells} cells, FFT {px}x{py}x{pz}, "
            f"warmup={warmup_steps}, {n_steps} steps x {repeats}, kernel={DEMAG_KERNEL_KIND})",
            flush=True,
        )
        handle = None
        m0 = None
        spectra = None
        failed = False
        try:
            t_k0 = time.perf_counter()
            spectra = build_newell_2d_demag_spectra(n, n, 4.0e-9, 4.0e-9, 4.0e-9)
            kernel_prep_s = time.perf_counter() - t_k0

            m0 = np.zeros((n_cells, 3), dtype=np.float64)
            m0[:, 0] = 1.0

            plan = _populate_plan(
                plan_t=plan_t,
                nx=n,
                ny=n,
                dx=4.0e-9,
                dy=4.0e-9,
                dz=4.0e-9,
                precision_code=prec_enum[precision],
                integrator_heun=integrator_heun,
                stats_none=stats_none,
                exch_harmonic=exch_harmonic,
                m0=m0,
                spectra=spectra,
            )

            t_create0 = time.perf_counter()
            handle = lib.fullmag_fdm_backend_create(ctypes.byref(plan))
            t_create_s = time.perf_counter() - t_create0
            if not handle:
                raise RuntimeError("create returned NULL (OOM/preflight)")
            err = lib.fullmag_fdm_backend_last_error(handle)
            if err:
                raise RuntimeError(err.decode("utf-8", errors="replace"))

            stats = stats_t()
            for _ in range(warmup_steps):
                _check_rc(lib.fullmag_fdm_backend_step(handle, DT_S, ctypes.byref(stats)), "warmup step", lib, handle)
            _check_rc(cudart.cudaDeviceSynchronize(), "cudaDeviceSynchronize after warmup")

            rep_walls: list[float] = []
            for rep in range(repeats):
                _check_rc(cudart.cudaDeviceSynchronize(), f"cudaDeviceSynchronize before rep {rep}")
                t0 = time.perf_counter()
                for _ in range(n_steps):
                    _check_rc(lib.fullmag_fdm_backend_step(handle, DT_S, ctypes.byref(stats)), f"step rep {rep}", lib, handle)
                sync_rc = cudart.cudaDeviceSynchronize()
                t1 = time.perf_counter()
                _check_rc(sync_rc, f"cudaDeviceSynchronize after rep {rep}")
                rep_walls.append(t1 - t0)

            pipe = pipe_t(abi_version=1, struct_size=ctypes.sizeof(pipe_t))
            ws = ws_t(abi_version=1, struct_size=ctypes.sizeof(ws_t))
            ppol = ppol_t(abi_version=1, struct_size=ctypes.sizeof(ppol_t))
            ep = epcache_t(abi_version=1, struct_size=ctypes.sizeof(epcache_t))
            dev = devinfo_t()

            _check_rc(
                lib.fullmag_fdm_backend_get_local_pipeline_telemetry_v1(handle, ctypes.byref(pipe)),
                "get_local_pipeline_telemetry_v1",
                lib,
                handle,
            )
            _check_rc(
                lib.fullmag_fdm_backend_get_gpu_workspace_telemetry_v1(handle, ctypes.byref(ws)),
                "get_gpu_workspace_telemetry_v1",
                lib,
                handle,
            )
            _check_rc(
                lib.fullmag_fdm_backend_get_precision_policy_telemetry_v1(handle, ctypes.byref(ppol)),
                "get_precision_policy_telemetry_v1",
                lib,
                handle,
            )
            _check_rc(
                lib.fullmag_fdm_backend_get_endpoint_cache_telemetry_v1(handle, ctypes.byref(ep)),
                "get_endpoint_cache_telemetry_v1",
                lib,
                handle,
            )
            _check_rc(
                lib.fullmag_fdm_backend_get_device_info(handle, ctypes.byref(dev)),
                "get_device_info",
                lib,
                handle,
            )

            expected_steps = warmup_steps + repeats * n_steps
            _validate_telemetry(
                precision=precision,
                expected_steps=expected_steps,
                stats=stats,
                pipe=pipe,
                ws=ws,
                ppol=ppol,
                pol_full_double=pol_full_double,
                pol_single_fp64_red=pol_single_fp64_red,
            )

            med_wall = statistics.median(rep_walls)
            min_wall = min(rep_walls)
            max_wall = max(rep_walls)
            per_step_s = med_wall / n_steps
            ms_per_step = per_step_s * 1e3
            ms_min = (min_wall / n_steps) * 1e3
            ms_max = (max_wall / n_steps) * 1e3
            throughput = (n_cells * 2.0) / per_step_s

            row = {
                "n": n,
                "n_cells": n_cells,
                "fft_grid": [px, py, pz],
                "demag_kernel_kind": DEMAG_KERNEL_KIND,
                "kernel_prep_wall_s": kernel_prep_s,
                "status": "ok",
                "method": "in_process_ctypes_abi_cudaDeviceSynchronize",
                "create_wall_s": t_create_s,
                "warmup_steps": warmup_steps,
                "timed_steps_per_repeat": n_steps,
                "repeats": repeats,
                "repeat_walls_s": rep_walls,
                "evals_per_step": 2,
                "ms_per_step": ms_per_step,
                "ms_per_step_min": ms_min,
                "ms_per_step_max": ms_max,
                "spread_pct": 100.0 * (max_wall - min_wall) / med_wall,
                "cells_evals_per_s": throughput,
                "m_cells_evals_per_s": throughput / 1e6,
                "telemetry": {
                    "device_name": dev.name.split(b"\x00", 1)[0].decode("utf-8", errors="replace"),
                    "cc": f"{dev.compute_capability_major}.{dev.compute_capability_minor}",
                    "observed_step_count": ws.observed_step_count,
                    "expected_step_count": expected_steps,
                    "direct_fused_field_rhs_launch_count": pipe.direct_fused_field_rhs_launch_count,
                    "executed_realization": pipe.executed_realization,
                    "precision_realization": ppol.realization,
                    "step_fft_plan_creation_count": ws.step_fft_plan_creation_count,
                    "step_device_allocation_count": ws.step_device_allocation_count,
                    "workspace_bytes": ws.workspace_bytes,
                    "peak_vram_bytes": ws.peak_vram_bytes,
                    "demag_forward_fft_count": ep.demag_forward_fft_count,
                    "demag_inverse_fft_count": ep.demag_inverse_fft_count,
                    "last_hot_loop_d2h_bytes": stats.hot_loop_d2h_bytes,
                    "last_hot_loop_host_sync_count": stats.hot_loop_host_sync_count,
                },
            }
            upsert_row(results, lane_key, row)
            print(
                f"  => [{lane_key}] n={n}: {ms_per_step:.4f} ms/step ({ms_min:.4f}..{ms_max:.4f}, spread {row['spread_pct']:.2f}%), "
                f"{throughput/1e6:.2f} M cells*evals/s, vram={ws.peak_vram_bytes/1048576:.1f} MiB, "
                f"fused_launches={pipe.direct_fused_field_rhs_launch_count}/{2*ws.observed_step_count}",
                flush=True,
            )
        except Exception as exc:
            failed = True
            row = {
                "n": n,
                "n_cells": n_cells,
                "demag_kernel_kind": DEMAG_KERNEL_KIND,
                "warmup_steps": warmup_steps,
                "status": "failed",
                "reason": str(exc),
            }
            upsert_row(results, lane_key, row)
            print(f"  FAILED [{lane_key}] n={n}: {exc}", flush=True)
        finally:
            if handle:
                lib.fullmag_fdm_backend_destroy(handle)
            del m0, spectra
            gc.collect()
            out_json.write_text(json.dumps(results, indent=2), encoding="utf-8")
        if failed:
            break

    return 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--precision", choices=("single", "double"), required=True)
    parser.add_argument("--sizes", default="32,64,128,256,512,1024,2048,4096")
    parser.add_argument("--header", type=Path, default=Path(DEFAULT_HEADER))
    parser.add_argument("--lib", dest="lib_path", default=DEFAULT_LIB_PATH)
    parser.add_argument("--out", dest="out_json", type=Path, default=Path(DEFAULT_OUT_JSON))
    parser.add_argument("--resume", action="store_true", help="Resume into existing matching v2 out JSON.")
    parser.add_argument("--parity-ref", type=Path, default=None, help="Optional reference JSON for 32x32 parity self-check.")
    parser.add_argument("--commit", default=None, help="Optional explicit Git commit SHA for container worktrees.")
    args = parser.parse_args(argv)

    sizes = [int(x.strip()) for x in args.sizes.split(",") if x.strip()]
    return run_benchmark(
        precision=args.precision,
        sizes=sizes,
        header=args.header,
        lib_path=args.lib_path,
        out_json=args.out_json,
        resume=args.resume,
        parity_ref_path=args.parity_ref,
        commit=args.commit,
    )


if __name__ == "__main__":
    raise SystemExit(main())
