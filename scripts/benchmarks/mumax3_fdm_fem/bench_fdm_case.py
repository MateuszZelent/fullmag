"""Parameterised Fullmag FDM benchmark case (CPU FP64, GPU FP32, GPU FP64)."""

from __future__ import annotations

import math
import os
import fullmag as fm


def _env(name: str, default: str) -> str:
    return os.environ.get(name, default).strip()


RAW_DEVICE = _env("BENCH_DEVICE", "gpu").lower()
DEVICE = "cuda:0" if RAW_DEVICE in {"gpu", "cuda", "cuda:0"} else "cpu"
PRECISION = _env("BENCH_PRECISION", "single" if DEVICE.startswith("cuda") else "double").lower()
N = int(_env("BENCH_N", "32"))
STEPS = int(_env("BENCH_STEPS", "104"))
DT = float(_env("BENCH_DT", "3.4e-14"))
CELL = 4e-9
SIZE = (N * CELL, N * CELL, CELL)

study = fm.study(f"bench_fdm_{RAW_DEVICE}_{PRECISION}_n{N}_s{STEPS}")
study.engine("fdm")
study.device(DEVICE, precision=PRECISION)
study.mode("strict")
study.interactive(False)
study.wait_for_solve(False)

study.universe(mode="manual", size=SIZE, center=(0.0, 0.0, 0.0), padding=(0.0, 0.0, 0.0))
study.cell(CELL, CELL, CELL)

body = study.geometry(fm.Box(size=SIZE), name="film")
body.Ms = 800_000.0
body.Aex = 13e-12
body.alpha = 0.01
body.m = fm.texture.uniform(1.0, 0.0, 0.0)

study.demag()
study.b_ext(0.0, 0.01, 0.0)
study.solver(fix_dt=DT, integrator="heun", gamma=175950000000.0 * 4e-7 * math.pi)
study.run(STEPS * DT)
