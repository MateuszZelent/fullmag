"""3D Ferromagnetic Cube Flower-State Demagnetization & 4-Lane Parity (mx3-demagcube-flower-state).

Canonical Fullmag Python DSL translation via `fullmag.importers.mx3.valid_bridge` of `reference.mx3`:
- Cube: 30 x 30 x 30 nm (20 x 20 x 20 cells of 1.5 nm on FDM), Ms = 800 kA/m, Aex = 13 pJ/m.
  Every tested initial state relaxes to the flower state here. At 100 nm it is an unstable saddle point.
- Initial magnetization m = (0, 0, 1) relaxed to the symmetric 3D flower state (tolT = 1e-6 T)
- Validated across 6 Fullmag variants (FDM CPU FP64, FDM GPU FP64/FP32, FEM CPU Poisson-Robin & Fredkin-Koehler,
  FEM GPU Poisson-Robin) against MuMax3 Oracle on e_demag_final, e_total_final, e_ex_final, mz_final, and 3D field m.
"""

from __future__ import annotations

import math

import fullmag as fm

study = fm.study("mx3_demagcube")
study.engine("fdm")
study.device("auto", precision="double")
study.mode("strict")

study.universe(
    mode="manual",
    size=(3.0e-8, 3.0e-8, 3.0e-8),
    center=(0.0, 0.0, 0.0),
    padding=(0.0, 0.0, 0.0),
)
study.cell(1.5e-9, 1.5e-9, 1.5e-9)

body = study.geometry(fm.Box(3.0e-8, 3.0e-8, 3.0e-8), name="body", object_id="body")
body.Ms = 800000.0
body.Aex = 1.3e-11
body.alpha = 1.0
body.m = fm.texture.uniform(0.0, 0.0, 1.0)

study.exchange()
study.demag()
study.solver(
    integrator="rk45",
    gamma=1.7595e11 * 4e-7 * math.pi,
    max_err=1.0e-5,
    dt_max=1.0e-12,
)

study.stages.add_relax(
    stage_id="flower_relax",
    tolT=1.0e-6,
    max_steps=100000,
    relax_alpha=1.0,
    max_err=1.0e-7,
    dt_min=1.0e-15,
    dt_max=8.23904846219424e-14,
)
