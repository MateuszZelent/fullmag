#!/usr/bin/env python3
"""Check the exported full-grid H_demag of the native FDM CUDA solver against a sphere.

A uniformly magnetized sphere (R = 50 nm, Ms = 800 kA/m) sits in a 300 nm universe, so
the solver uses the active Z-slab and rebuilds H_demag on the full grid for output. The
relative L2 error in the core r <= 0.6 R is measured against H = -M/3 in FP32 and FP64.
Run inside the Docker DEV backend container; exits 1 when FP32 does not follow FP64.
"""

from __future__ import annotations

import argparse
import ctypes
import json
import sys
import threading
import time
from pathlib import Path
from typing import Any

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent / "mumax3_fdm_fem"))
from bench_fdm_gpu_abi import (  # noqa: E402
    DEFAULT_HEADER,
    DEFAULT_LIB_PATH,
    _check_rc,
    _sha256_file,
    enum_value,
    load_cudart,
    parse_struct,
    strip_comments,
)

RADIUS = 50.0e-9
MS = 800.0e3
UNIVERSE = 300.0e-9
CORE_FRACTION = 0.6
GRIDS = (60, 72, 90, 120)  # cells of 5, 4.17, 3.33 and 2.5 nm
MAX_FP32_EXCESS = 5.0e-5  # allowed FP32 - FP64 difference of the relative core error


class PeakMemory:
    """Sample the lowest free device memory while a call runs."""

    def __init__(self, cudart: Any) -> None:
        self._cudart = cudart
        self._stop = threading.Event()
        self._thread = threading.Thread(target=self._poll)
        self.lowest = self.start = self._free()

    def _free(self) -> int:
        free, total = ctypes.c_size_t(), ctypes.c_size_t()
        _check_rc(self._cudart.cudaMemGetInfo(ctypes.byref(free), ctypes.byref(total)), "cudaMemGetInfo")
        return free.value

    def _poll(self) -> None:
        while not self._stop.is_set():
            self.lowest = min(self.lowest, self._free())

    def __enter__(self) -> "PeakMemory":
        self._thread.start()
        return self

    def __exit__(self, *_: object) -> None:
        self._stop.set()
        self._thread.join()

    @property
    def peak_bytes(self) -> int:
        return self.start - self.lowest


def load_library(lib_path: str, plan_t: type) -> Any:
    lib = ctypes.CDLL(lib_path)
    handle, pointer, u64 = ctypes.c_void_p, ctypes.c_void_p, ctypes.c_uint64
    lib.fullmag_fdm_backend_create.restype = handle
    lib.fullmag_fdm_backend_create.argtypes = [ctypes.POINTER(plan_t)]
    lib.fullmag_fdm_backend_last_error.restype = ctypes.c_char_p
    lib.fullmag_fdm_backend_last_error.argtypes = [handle]
    lib.fullmag_fdm_backend_destroy.restype = None
    lib.fullmag_fdm_backend_destroy.argtypes = [handle]
    lib.fullmag_fdm_backend_copy_field_f64.argtypes = [handle, ctypes.c_int, pointer, u64]
    lib.fullmag_fdm_backend_upload_magnetization_f64.argtypes = [handle, pointer, u64]
    return lib


def measure(
    lib: Any, cudart: Any, plan_t: type, enums: dict[str, int], n: int, precision: str, repeats: int
) -> tuple[dict[str, float], np.ndarray]:
    h = UNIVERSE / n
    centers = (np.arange(n) + 0.5) * h - 0.5 * UNIVERSE
    z, y, x = np.meshgrid(centers, centers, centers, indexing="ij")
    radius = np.sqrt(x * x + y * y + z * z)
    mask = (radius <= RADIUS).astype(np.uint8)
    core = radius <= CORE_FRACTION * RADIUS
    m = np.zeros((n, n, n, 3))
    m[..., 2] = 1.0
    span = int(np.count_nonzero(mask.any(axis=(1, 2))))
    # Only the solver field uses the uploaded spectra. The full-grid output field
    # assembles its own Newell kernel, so zero spectra are enough here.
    spectrum = np.zeros((2 * n) * (2 * n) * (2 * span) * 2)

    plan = plan_t()
    plan.grid.nx = plan.grid.ny = plan.grid.nz = n
    plan.grid.dx = plan.grid.dy = plan.grid.dz = h
    plan.material.saturation_magnetisation = MS
    plan.material.exchange_stiffness = 1.0e-20
    plan.material.damping = 1.0
    plan.material.gyromagnetic_ratio = 2.211e5
    plan.precision = enums[precision]
    plan.integrator = enums["heun"]
    plan.enable_demag = 1
    plan.stats_mode = enums["stats_none"]
    plan.active_mask = mask.ctypes.data
    plan.active_mask_len = mask.size
    for component in ("xx", "yy", "zz", "xy", "xz", "yz"):
        setattr(plan, f"demag_kernel_{component}_spectrum", spectrum.ctypes.data)
    plan.demag_kernel_spectrum_len = spectrum.size
    plan.demag_fft_nx = plan.demag_fft_ny = 2 * n
    plan.demag_fft_nz = 2 * span
    plan.initial_magnetization_xyz = m.ctypes.data
    plan.initial_magnetization_len = m.size

    backend = lib.fullmag_fdm_backend_create(ctypes.byref(plan))
    try:
        error = lib.fullmag_fdm_backend_last_error(backend)
        if error:
            raise RuntimeError(f"backend create failed: {error.decode()}")
        field = np.empty((n, n, n, 3))

        def export() -> float:
            _check_rc(
                lib.fullmag_fdm_backend_upload_magnetization_f64(backend, m.ctypes.data, m.size),
                "upload_magnetization", lib, backend)
            start = time.perf_counter()
            _check_rc(
                lib.fullmag_fdm_backend_copy_field_f64(
                    backend, enums["h_demag"], field.ctypes.data, field.size),
                "copy H_demag", lib, backend)
            return time.perf_counter() - start

        export()
        seconds = [export() for _ in range(repeats)]
        with PeakMemory(cudart) as memory:
            export()
    finally:
        lib.fullmag_fdm_backend_destroy(backend)

    exact = np.array([0.0, 0.0, -MS / 3.0])
    core_error = np.sqrt(((field[core] - exact) ** 2).sum(axis=1).mean()) / (MS / 3.0)
    return {
        "n": n,
        "cell_nm": h * 1e9,
        "precision": precision,
        "core_rel_l2_error": float(core_error),
        "export_ms_min": min(seconds) * 1e3,
        "export_peak_mib": memory.peak_bytes / 2**20,
    }, field


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--header", type=Path, default=Path(DEFAULT_HEADER))
    parser.add_argument("--lib", default=DEFAULT_LIB_PATH)
    parser.add_argument(
        "--grids", type=int, nargs="+", default=list(GRIDS), help="cells per axis, coarsest first")
    parser.add_argument("--repeats", type=int, default=3)
    parser.add_argument("--out", type=Path, help="write the JSON report here")
    args = parser.parse_args()

    text = strip_comments(args.header.read_text(encoding="utf-8"))
    known: dict[str, type] = {}
    for name in ("fullmag_fdm_grid_desc", "fullmag_fdm_material_desc"):
        known[name] = parse_struct(text, name, known, header=args.header)
    plan_t = parse_struct(text, "fullmag_fdm_plan_desc", known, header=args.header)
    enums = {
        "single": enum_value(text, "FULLMAG_FDM_PRECISION_SINGLE"),
        "double": enum_value(text, "FULLMAG_FDM_PRECISION_DOUBLE"),
        "heun": enum_value(text, "FULLMAG_FDM_INTEGRATOR_HEUN"),
        "stats_none": enum_value(text, "FULLMAG_FDM_STATS_NONE"),
        "h_demag": enum_value(text, "FULLMAG_FDM_OBSERVABLE_H_DEMAG"),
    }
    lib, cudart = load_library(args.lib, plan_t), load_cudart()

    rows = []
    passed = True
    previous = float("inf")
    for n in args.grids:
        double, field64 = measure(lib, cudart, plan_t, enums, n, "double", args.repeats)
        single, field32 = measure(lib, cudart, plan_t, enums, n, "single", args.repeats)
        single["max_abs_diff_vs_fp64_over_ms"] = float(np.abs(field32 - field64).max() / MS)
        rows += [double, single]
        excess = single["core_rel_l2_error"] - double["core_rel_l2_error"]
        ok = excess <= MAX_FP32_EXCESS and single["core_rel_l2_error"] < previous
        previous = single["core_rel_l2_error"]
        passed &= ok
        print(
            f"n={n:4d} cell={double['cell_nm']:.2f} nm  core error FP64 {double['core_rel_l2_error']:.4%}"
            f"  FP32 {single['core_rel_l2_error']:.4%}  max|dH|/Ms {single['max_abs_diff_vs_fp64_over_ms']:.1e}"
            f"  export FP32 {single['export_ms_min']:.1f} ms, peak {single['export_peak_mib']:.0f} MiB"
            f"  {'ok' if ok else 'FAIL'}",
            flush=True,
        )
    report = {"lib_sha256": _sha256_file(args.lib), "rows": rows, "passed": passed}
    if args.out:
        args.out.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    return 0 if passed else 1


if __name__ == "__main__":
    raise SystemExit(main())
