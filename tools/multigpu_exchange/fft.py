"""Time one global FP64 FFT pair for the FDM demag feasibility study.

This is not a demag evaluation or a Fullmag step benchmark. Each trial uses
the same padded array on one GPU and on the requested cuFFT Xt device sets.
"""
from __future__ import annotations

import argparse
from contextlib import ExitStack
import ctypes as C
import json
from statistics import median
import sys
from time import perf_counter_ns

from .cuda import Cuda, D2H, H2D, Int, Ptr, Size, _bind

D2Z, Z2D = 0x6A, 0x6C
XT_INPLACE, XT_H2D, XT_D2H = 2, 0, 1
PAIRS = 5
TRIALS = 9


def _plans(lib, stack, count: int, n: int):
    create = _bind(lib, "cufftCreate", C.POINTER(Int))
    destroy = _bind(lib, "cufftDestroy", Int)
    make = _bind(lib, "cufftMakePlan2d", Int, Int, Int, Int, C.POINTER(Size))
    set_devices = _bind(lib, "cufftXtSetGPUs", Int, Int, C.POINTER(Int))
    devices = (Int * count)(*range(count))
    plans = []
    for kind in (D2Z, Z2D):
        plan = Int()
        create(C.byref(plan))
        stack.callback(destroy, plan)
        if count > 1:
            set_devices(plan, count, devices)
        work = (Size * count)()
        make(plan, n, n, kind, work)
        plans.append(plan)
    return plans


def _one_size(cuda, lib, count: int, n: int) -> dict:
    import numpy as np

    if n not in (256, 512, 1024, 2048, 4096):
        raise ValueError("use a supported power-of-two transform size")
    # D2Z in-place requires room for n/2+1 complex values on each row.
    original = np.zeros((n, n + 2), dtype=np.float64)
    # Exercise both sides of each 4-way slab boundary and the end of the row.
    for i in range(4):
        original[i*n//4, (17*i + 3) % n] = i + 0.25
        original[(i+1)*n//4 - 1, n-1] = -1.0 / (i + 1)
    result = np.empty_like(original)
    cuda.select(0)
    with ExitStack() as stack:
        forward, inverse = _plans(lib, stack, count, n)
        ptr = Ptr()
        if count == 1:
            cuda.malloc(C.byref(ptr), original.nbytes)
            stack.callback(cuda.free, ptr)
            run_forward = _bind(lib, "cufftExecD2Z", Int, Ptr, Ptr)
            run_inverse = _bind(lib, "cufftExecZ2D", Int, Ptr, Ptr)

            def upload():
                cuda.copy(ptr, original.ctypes.data, original.nbytes, H2D)

            def download():
                cuda.copy(result.ctypes.data, ptr, result.nbytes, D2H)
        else:
            _bind(lib, "cufftXtMalloc", Int, C.POINTER(Ptr), Int)(forward, C.byref(ptr), XT_INPLACE)
            stack.callback(_bind(lib, "cufftXtFree", Ptr), ptr)
            run_forward = _bind(lib, "cufftXtExecDescriptorD2Z", Int, Ptr, Ptr)
            run_inverse = _bind(lib, "cufftXtExecDescriptorZ2D", Int, Ptr, Ptr)
            copy = _bind(lib, "cufftXtMemcpy", Int, Ptr, Ptr, Int)

            def upload():
                copy(forward, ptr, original.ctypes.data, XT_H2D)

            def download():
                copy(inverse, result.ctypes.data, ptr, XT_D2H)

        def finish():
            for dev in range(count):
                cuda.select(dev)
                cuda.barrier()
            cuda.select(0)

        stack.callback(finish)
        samples = []
        worst = 0.0
        for trial in range(TRIALS + 2):
            upload()
            finish()
            start = perf_counter_ns()
            for _ in range(PAIRS):
                run_forward(forward, ptr, ptr)
                run_inverse(inverse, ptr, ptr)
            finish()
            elapsed = (perf_counter_ns() - start) / PAIRS
            # cuFFT is unnormalised. Bounded repeats cannot overflow FP64 here.
            download()
            result[:, :n] /= float((n * n)**PAIRS)
            error = float(np.max(np.abs(result[:, :n] - original[:, :n])))
            if not np.isfinite(error) or error > 1e-10:
                raise RuntimeError(f"cuFFT round-trip error {error} on {count} GPUs at {n}")
            worst = max(worst, error)
            if trial >= 2:
                samples.append(elapsed / 1e6)
        return {"gpus": count, "fft_side": n, "median_ms": median(samples),
                "samples_ms": samples, "max_abs_error": worst}


def benchmark(max_gpus: int, sizes: list[int]) -> dict:
    cuda = Cuda(max_gpus)
    lib = C.CDLL("libcufft.so.11")
    version = Int()
    _bind(lib, "cufftGetVersion", C.POINTER(Int))(C.byref(version))
    cuda.versions["cufft"] = version.value
    measurements = []
    for n in sizes:
        baseline = None
        for count in (1, 2, 4):
            if count > max_gpus:
                break
            row = _one_size(cuda, lib, count, n)
            if count == 1:
                baseline = row["median_ms"]
            row["speedup_vs_one"] = baseline / row["median_ms"]
            row["gpu_time_vs_one"] = count / row["speedup_vs_one"]
            measurements.append(row)
    return {"schema": "fullmag.fft_pair_probe.v1", "status": "passed",
            "scope": "one global 2D D2Z + Z2D, FP64, no tensor product or LLG",
            "device_policy": "first N visible CUDA devices in order",
            "devices": cuda.devices, "versions": cuda.versions,
            "pairs_per_sample": PAIRS, "measurements": measurements}


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--max-gpus", type=int, required=True, choices=(1, 2, 4))
    parser.add_argument("--sizes", type=int, nargs="+", default=[256, 512, 1024, 2048, 4096])
    args = parser.parse_args()
    try:
        print(json.dumps(benchmark(args.max_gpus, args.sizes), allow_nan=False, sort_keys=True))
    except (AttributeError, ImportError, OSError, RuntimeError, ValueError) as error:
        print(json.dumps({"status": "failed", "error": str(error)}), file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
