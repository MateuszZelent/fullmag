"""Regional Exchange Spatial Convergence (FDM & FEM vs Exact Analytical Decay).

Matches ``scripts/benchmarks/regional_fdm_fem_convergence.py``:
- Two-region rod: L = 64 nm, cross-section W x W = 4 nm x 4 nm, Neumann x, periodic y/z
- Left half  (x < L/2):  Ms1 = 800 kA/m,  A1 = 13 pJ/m
- Right half (x >= L/2): Ms2 = 1600 kA/m, A2 = 26 pJ/m (equal diffusivity D)
- Pure-damping analytical decay: a(t) = 0.2 * exp(-D * k^2 * t), k = 2*pi/L
- Spatial convergence sweep: NX in {8, 16, 32}
- Analytical observables & L2 error evaluation live in companion ``observables.py``.
"""

from math import cos, pi, sin

import fullmag as fm

L = 64.0e-9
W = 4.0e-9
NX = 16
DX = L / NX

MS1, A1 = 800.0e3, 13.0e-12
MS2, A2 = 1_600.0e3, 26.0e-12
ALPHA = 0.5
GAMMA = 2.211e5
DT = 10.0e-15
STEPS = 100
T_END = DT * STEPS
K = 2.0 * pi / L
A0 = 0.2

study = fm.study("regional_exchange_spatial_convergence")
study.engine("fdm")
study.device("gpu", precision="double")
study.mode("strict")

study.universe(
    mode="manual",
    size=(L, W, W),
    center=(0.0, 0.0, 0.0),
    padding=(0.0, 0.0, 0.0),
)
study.cell(DX, W, W)
study.pbc(x=False, y=True, z=True, demag="open")

rod = study.geometry(fm.Box(L, W, W), name="rod")
rod.Ms = MS1
rod.Aex = A1
rod.alpha = ALPHA
rod.m = fm.init.SampledMagnetization(
    [(cos(A0 * cos(K * (i + 0.5) * DX)), sin(A0 * cos(K * (i + 0.5) * DX)), 0.0) for i in range(NX)]
)

right_half = rod.add_region(
    "right_half",
    fm.Box(L / 2.0, W, W).translate((L / 4.0, 0.0, 0.0)),
)
right_half.material.Ms = MS2
right_half.material.Aex = A2

study.exchange()
study.disable_demag()
study.solver(gamma=GAMMA, integrator="rk4", fix_dt=DT)
study.save("E_ex", every=DT)
study.save("m", every=DT)

study.stages.add_run(T_END, stage_id="exchange_decay")
