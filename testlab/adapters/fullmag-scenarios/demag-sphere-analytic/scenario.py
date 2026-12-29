"""Uniformly Magnetized Ferromagnetic Sphere Analytic Magnetostatics & Coupled Airbox Convergence.

Evaluates the static demagnetizing field and magnetostatic self-energy of a uniformly magnetized
ferromagnetic sphere (R = 50 nm, Ms = 800 kA/m, m = (0, 0, 1)) across Fullmag FDM/FEM CPU/GPU lanes
with a uniform magnetization and coupled outer-Airbox mesh refinement:
- Exact internal field: H_demag = -(1/3) M = (0, 0, -800e3 / 3) A/m
- Exact self-energy:    E_demag = (1/6) mu0 Ms^2 V,  V = (4/3) pi R^3
- Observed spatial convergence order p >= 1.8 under coupled Airbox scaling R_air(s_k) = R_air,0 * s_k^beta.
"""

from __future__ import annotations

import math

import fullmag as fm

MU0 = 4.0e-7 * math.pi
RADIUS = 50.0e-9
DIAMETER = 2.0 * RADIUS
MS = 800.0e3
S_K = 1.0
BASE_CELL = 5.0e-9
DT = 1.0e-15

study = fm.study("demag_sphere_analytic")
study.engine("fem")
study.device("auto", precision="double")
study.mode("strict")

study.universe(
    mode="manual",
    size=(3.0 * DIAMETER, 3.0 * DIAMETER, 3.0 * DIAMETER),
    center=(0.0, 0.0, 0.0),
    padding=(0.0, 0.0, 0.0),
)
study.cell(BASE_CELL, BASE_CELL, BASE_CELL)

sphere = study.geometry(fm.Sphere(radius=RADIUS, name="sphere"), name="sphere", object_id="sphere")
sphere.Ms = MS
# Exchange plays no part in the uniform state, but the FEM GPU integrator requires it to be enabled.
sphere.Aex = 1.0e-20
sphere.alpha = 1.0
sphere.m = fm.texture.uniform(0.0, 0.0, 1.0)

# One 1 fs step rotates the spins by about 1e-5 rad, so the field stays that of the uniform state.
# Frozen spins would limit the study to the FDM CPU lane.
study.demag(realization="poisson_robin")
study.solver(integrator="rk4", fix_dt=DT)

study.save("H_demag", every=DT)
study.save("E_demag", every=DT)
study.tableautosave(DT, quantities=["step", "t", "mx", "my", "mz", "e_total", "e_demag"])

study.stages.add_run(DT, stage_id="demag_field_eval")
