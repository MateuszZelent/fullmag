"""Ni-28 in air. Choose LEVEL = 0, 1, 2 or 3 before building the mesh.

Run on a high-memory CPU. Each level builds the entire domain from the
geometry below, then relaxes it and measures the driven response at 14.263 GHz.
No mesh file, previous state or COMSOL installation is required.
"""

# %% Model and material
import math

import fullmag as fm


LEVEL = 0
FIELD_T = 0.7734693876390623
ANGLE_DEG = 45.0
if type(LEVEL) is not int or LEVEL not in range(4):
    raise ValueError("LEVEL must be an integer from 0 to 3")

fm.reset()
study = fm.study(f"ni28_n{LEVEL}")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
study.threads(8)
study.fem_geometry_order("quadratic")
study.fem_magnetization_order(2)
study.fem_p2_formulation("lagrange_consistent")
study.universe(mode="manual", size=(40e-6, 40e-6, 40e-6 * math.sqrt(2.0)))
study.universe.mesh(maximum_element_size=18e-6, maximum_element_growth_rate=1.95)

# The parametric coordinate system and rod dimensions match the archived CAD.
nm = 1e-9


def stack(coating):
    radius = 125.0 + coating
    half_height = 350.0 + coating

    def layer(pair, direction):
        body = fm.Woodpile(
            name=f"layer_{2 * pair + direction}_{int(coating)}",
            layers=1, rods_per_layer=4 - pair % 2, length=(4000.0 + 2.0 * radius) * nm,
            radius=radius * nm, half_height=half_height * nm, pitch=1000.0 * nm,
        )
        z_nm = (pair - 1.5) * 500.0 * math.sqrt(2.0) + (direction - 0.5) * 350.0
        offset = (0.0, 0.0, z_nm * nm)
        if direction == 1:
            return body.translate(offset)
        return body.transform(translation=offset, rotation_quat=(0.0, 0.0, 0.5**0.5, 0.5**0.5))

    pairs = [layer(i, 0).union(layer(i, 1)) for i in range(4)]
    return pairs[0].union(pairs[1]).union(pairs[2].union(pairs[3]))


shape = fm.Difference(stack(30.0), stack(0.0), name="Ni")
body = study.geometry(shape, name="Ni 30 nm", object_id="woodpile-ni", geometry_name="Ni")
body.Ms = 400e3
body.Aex = 8e-12
body.alpha = 0.008
azimuth = math.radians(ANGLE_DEG)
direction = (math.cos(azimuth), math.sin(azimuth), 0.0)
body.m = fm.texture.uniform(*direction)
study.b_ext(*(FIELD_T * component for component in direction))
study.exchange()
study.demag(realization="poisson_dirichlet")
study.fem_demag_solver(rtol=1e-12, newton_workspace_bytes=32 * (1 << 30))
study.solver(fix_dt=1e-13, gamma=193.6e9 * 4e-7 * math.pi)

# %% Mesh resolution
# N0 builds a conforming nickel shell with air on both sides.
body.mesh(maximum_element_size=136e-9, minimum_element_size=25e-9)
body.mesh.woodpile_shell(
    cap_start=1900e-9,
    cap_maximum_element_size=100e-9,
    transition_distance=160e-9,
    grading_half_size=(2155e-9, 2155e-9, 1616e-9),
    interface_tolerance=4e-9,
)
# N1 and N2 each start from N0. Split full edge stars across the interface.
if LEVEL >= 1:
    body.mesh.refine_region(
        splits=6500 if LEVEL == 1 else 14500,
        outside_xy=1900e-9,
        priority_ramp=(1975e-9, 2125e-9),
    )
if LEVEL == 3:
    # N3 adds a second pass around the negative Y end of the first L3 rod.
    z0 = (-250.0 * math.sqrt(2.0) - 175.0) * nm
    body.mesh.refine_region(
        splits=1000,
        bounds=((-1160e-9, -2200e-9, z0 - 381e-9), (-840e-9, -1900e-9, z0 + 381e-9)),
        priority_ramp=(1975e-9, 2125e-9),
    )
study.build_mesh()

# %% Equilibrium and driven response
study.save_response("m_complex")
study.stages.add_relax(
    stage_id="relax", max_steps=40, tolA=1e-3,
).autosave(
    fm.StageAutosave(
        table=fm.TableAutosave(
            every_steps=1,
            quantities=["step", "mx", "my", "mz", "e_ex", "e_demag", "E_total", "max_torque_T"],
        ),
    )
)
study.stages.add_frequency_response(
    stage_id="rf", frequencies_hz=[14.263e9],
    excitation_field_t=(0.0, 0.0, 1e-3), equilibrium_source="relax",
    include_demag=True, damping_policy="include", bc="free",
    magnetostatic_bc="open", solver_rtol=1e-9,
    solver_preconditioner_workspace_bytes=32 * (1 << 30),
)
study.interactive(False)
