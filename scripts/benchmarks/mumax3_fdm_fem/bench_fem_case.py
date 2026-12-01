"""Parameterised Fullmag FEM benchmark case (GPU FP64, CPU FP64)."""

from __future__ import annotations

import math
import os
import fullmag as fm


def _env(name: str, default: str) -> str:
    return os.environ.get(name, default).strip()


RAW_DEVICE = _env("BENCH_DEVICE", "gpu").lower()
DEVICE = "gpu" if RAW_DEVICE in {"gpu", "cuda", "cuda:0"} else "cpu"
L_NM = int(_env("BENCH_L_NM", "64"))
STEPS = int(_env("BENCH_STEPS", "24"))
DT = float(_env("BENCH_DT", "3.4e-14"))

L = L_NM * 1e-9
T = 4e-9
H = 4e-9
AIR_SIZE = (3.0 * L, 3.0 * L, max(32.0 * T, L))
AIR_H_MIN = max(4.0 * H, L / 16.0)
AIR_H_MAX = max(8.0 * H, L / 8.0)

study = fm.study(f"bench_fem_{RAW_DEVICE}_fp64_L{L_NM}_s{STEPS}")
study.engine("fem")
study.device(DEVICE, precision="double")
study.mode("strict")
study.interactive(False)
study.wait_for_solve(False)

study.universe(mode="manual", size=AIR_SIZE, center=(0.0, 0.0, 0.0), padding=(0.0, 0.0, 0.0))
study.universe.mesh(
    minimum_element_size=AIR_H_MIN,
    maximum_element_size=AIR_H_MAX,
    growth_rate=1.5,
)

body = study.geometry(fm.Box(size=(L, L, T)), name="film")
body.Ms = 800_000.0
body.Aex = 13e-12
body.alpha = 0.01
body.m = fm.texture.uniform(1.0, 0.0, 0.0)
body.mesh(
    maximum_element_size=H,
    minimum_element_size=H,
    order=1,
    mesh_strategy="swept_prism",
    topology="prismatic",
    through_thickness_elements=1,
    through_thickness_distribution="fixed",
    sweep_face_meshing="triangular",
    sweep_direction="auto",
    element_family="prism",
    transition_policy="pyramid_to_tetrahedra",
    exact_layer_count=True,
)

study.demag(realization="poisson_robin")
study.fem_demag_solver(
    solver="CG",
    preconditioner="AMG",
    rtol=1e-8,
    max_iterations=500,
    print_level=0,
)
study.build_domain_mesh()
study.b_ext(0.0, 0.01, 0.0)
study.solver(fix_dt=DT, integrator="heun", gamma=175950000000.0 * 4e-7 * math.pi)
study.run(STEPS * DT)
