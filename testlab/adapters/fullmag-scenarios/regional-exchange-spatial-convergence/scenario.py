"""Spatial errors of a two-material pure-damping rod against its continuum solution.

The public FEM path uses lumped-moment P1 exchange. The separate native CPU
benchmark in scripts/benchmarks/regional_fdm_fem_convergence.py uses consistent mass.
"""

from math import cos, pi, sin

import fullmag as fm

MU0 = 4.0e-7 * pi
L = 64.0e-9
W = 4.0e-9
NX = 32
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
study.device("auto", precision="double")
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
rod.m = fm.init.UniformMagnetization((1.0, 0.0, 0.0))

right_half = rod.add_region(
    "right_half",
    fm.Box(L / 2.0, W, W).translate((L / 4.0, 0.0, 0.0)),
    realization_policy="conformal",
)
right_half.material_transition(kind="sharp")
right_half.material.Ms = MS2
right_half.material.Aex = A2

study.exchange()
study.disable_demag()
study.solver(gamma=GAMMA, integrator="rk4", fix_dt=DT)

# The variant renderer has installed the selected discretization and FEM mesh here.
authored_mesh = None
if study.to_problem().runtime.backend_target == fm.BackendTarget.FEM:
    domain_asset = study.to_ir()["geometry_assets"]["fem_domain_mesh_asset"]
    authored_mesh = domain_asset["mesh"]
    if not authored_mesh:
        raise ValueError("Regional FEM initialization requires the realized inline domain topology")
    initial_x = [node[0] + L / 2.0 for node in authored_mesh["nodes"]]
else:
    initial_x = [(i + 0.5) * DX for i in range(NX)]

rod.m = fm.init.SampledMagnetization([
    (cos(A0 * cos(K * x)), sin(A0 * cos(K * x)), 0.0) for x in initial_x
])
study.save("E_ex", every=DT)
study.save("H_ex", every=T_END)
study.stages.add_relax(
    stage_id="exchange_decay",
    algorithm="llg_overdamped",
    relax_alpha=ALPHA,
    solver="rk4",
    dt=DT,
    stop=fm.RelaxStop(torque_tolerance_apm=None, energy_tolerance_j=None,
                      max_steps=STEPS, max_physical_time_s=T_END),
)
