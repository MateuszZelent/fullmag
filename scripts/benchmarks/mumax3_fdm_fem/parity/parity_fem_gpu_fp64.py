"""100 ps precession parity benchmark: Fullmag FEM GPU FP64."""

from __future__ import annotations

import math
import fullmag as fm

L = 128e-9
T = 4e-9
H = 4e-9

study = fm.study("parity_fem_gpu_fp64")
study.engine("fem")
study.device("gpu", precision="double")
study.mode("strict")
study.interactive(False)
study.wait_for_solve(False)

study.universe(mode="manual", size=(3.0 * L, 3.0 * L, max(32.0 * T, L)), center=(0.0, 0.0, 0.0), padding=(0.0, 0.0, 0.0))
study.universe.mesh(
    minimum_element_size=max(4.0 * H, L / 16.0),
    maximum_element_size=max(8.0 * H, L / 8.0),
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
study.solver(fix_dt=1e-13, integrator="heun", gamma=175950000000.0 * 4e-7 * math.pi)
study.stages.add_run(100e-12).autosave(
    fm.StageAutosave(
        target="parity_table",
        layout="continuous",
        format="zarr",
        table=fm.TableAutosave(
            t_sampl=1e-12,
            quantities=["step", "t", "mx", "my", "mz", "e_ex", "e_demag", "e_ext", "e_total"],
        ),
    )
)
