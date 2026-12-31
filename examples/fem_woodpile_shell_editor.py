"""Two crossed rods in a shared air domain, with editable cap and joint rules."""
import math

import fullmag as fm

# %% Model and material
fm.reset()
study = fm.study("Shell editor")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
study.threads(2)
study.fem_geometry_order("quadratic")
study.fem_magnetization_order(2)
study.fem_p2_formulation("lagrange_consistent")
study.universe(mode="manual", size=(5e-6,) * 3)
study.universe.mesh(maximum_element_size=1e-6, maximum_element_growth_rate=1.95)


def stack(coating):
    r = 125 + coating
    rod = fm.Woodpile(
        layers=1, rods_per_layer=1, length=(1600 + 2 * r) * 1e-9,
        radius=r * 1e-9, half_height=(350 + coating) * 1e-9, pitch=1000e-9,
    )
    return rod.transform(
        translation=(0, 0, -175e-9), rotation_quat=(0, 0, math.sqrt(0.5), math.sqrt(0.5))
    ).union(rod.translate((0, 0, 175e-9)))


shape = fm.Difference(stack(30), stack(0), name="Ni")
body = study.geometry(shape, name="Ni 30 nm", object_id="woodpile-ni", geometry_name="Ni")
body.Ms = 400e3
body.Aex = 8e-12
body.alpha = 0.008
body.m = fm.texture.uniform(1, 0, 0)
study.b_ext(0.8, 0.0, 0.0)
study.exchange()
study.demag(realization="poisson_dirichlet")

# %% Shared domain, end caps and the joint
body.mesh(maximum_element_size=115e-9, minimum_element_size=20e-9)
body.mesh.woodpile_shell(
    cap_start=720e-9, cap_maximum_element_size=85e-9, transition_distance=150e-9,
    grading_half_size=(955e-9, 955e-9, 555e-9), interface_tolerance=10e-9,
)
body.mesh.refine_region(splits=4, outside_xy=720e-9, priority_ramp=(750e-9, 940e-9))
body.mesh.refine_region(splits=5, bounds=((-200e-9, -200e-9, -120e-9), (200e-9, 200e-9, 120e-9)))
study.build_mesh()

# %% Optional equilibrium
study.stages.add_relax(stage_id="relax", max_steps=40, tolA=1e-3)
study.interactive(True)
study.wait_for_solve(True)
