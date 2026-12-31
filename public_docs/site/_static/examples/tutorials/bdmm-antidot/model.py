"""Bloch modes of a 3D antidot bar with dynamic dipolar fields.

The perforated bar repeats in x and is open in y and z. A shared-domain
magnetic/air mesh supplies both the static field and the Bloch potential.
The small P1 mesh is a demonstration. Refine the magnetic mesh and enlarge
the airbox to assess convergence before interpreting absolute frequencies.
"""

# %% Imports
import math

import fullmag as fm


# %% Geometry and mesh parameters
PERIOD_M = 80e-9
WIDTH_M = 60e-9
THICKNESS_M = 8e-9
HOLE_RADIUS_M = 11e-9
AIR_PADDING_M = 16e-9
Q_MAX = math.pi / (2 * PERIOD_M)
STEPS_PER_SEGMENT = 8

# %% Study and periodic mesh
study = fm.study("bdmm_fem_antidot")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
study.interactive(True)
study.wait_for_solve(True)
study.universe(
    mode="manual", size=(PERIOD_M, WIDTH_M + 2 * AIR_PADDING_M, THICKNESS_M + 2 * AIR_PADDING_M),
    center=(0.0, 0.0, 0.0), padding=(0.0, 0.0, 0.0),
)
study.universe.mesh(minimum_element_size=6e-9, maximum_element_size=14e-9, growth_rate=1.5)
study.pbc(x=True, demag="periodic_airbox_k0")
study.objects.mesh.defaults(
    order=1, periodic_pair_ids=["x_faces"], algorithm_2d=6, algorithm_3d=1,
    smoothing_steps=1, optimize_iterations=1, size_from_curvature=6, narrow_regions=1,
)

# %% Magnetic material and initial state
film = fm.Box(PERIOD_M, WIDTH_M, THICKNESS_M, name="bar")
hole = fm.Cylinder(radius=HOLE_RADIUS_M, height=THICKNESS_M, name="hole")
bar = study.geometry(film - hole, name="antidot bar", object_id="antidot-bar")
bar.Ms = 8.0e5
bar.Aex = 13.0e-12
bar.alpha = 0.02
bar.m = fm.init.UniformMagnetization((1.0, 0.0, 0.0))
bar.mesh(minimum_element_size=4e-9, maximum_element_size=6e-9, order=1)

# %% Interactions and outputs
study.b_ext(0.03, 0.0, 0.0)
study.exchange()
study.demag(model="airbox", variant="dirichlet")
study.fem_demag_solver(solver="CG", preconditioner="AMG", rtol=1e-12, max_iterations=1000)
study.solver(gamma=2.211e5)
study.build_domain_mesh()
study.save("spectrum")
study.save("dispersion", include_branch_table=True)
study.save("diagnostics")
study.save(
    "mode", indices=(0, 1), sample_indices=(0, STEPS_PER_SEGMENT, 2 * STEPS_PER_SEGMENT),
    profile="qualification",
)

# %% Relaxation and Bloch modes
# The relaxed texture and the dynamic scalar potential use the same mesh.
study.stages.add_relax(
    stage_id="relax", algorithm="nonlinear_cg", max_steps=30_000, tolT=1e-6,
)
study.stages.add_eigenmodes(
    stage_id="antidot_bloch", method="bdmm", operator="full_2x2",
    count=2, target="frequency_window", frequency_min=0.1e9, frequency_max=20e9,
    include_demag=True, equilibrium_source="relax", damping_policy="ignore",
    k_sampling=fm.KPath(
        [fm.KPoint("-q", (-Q_MAX, 0.0, 0.0)), fm.KPoint("Gamma", (0.0, 0.0, 0.0)),
         fm.KPoint("+q", (Q_MAX, 0.0, 0.0))], [STEPS_PER_SEGMENT, STEPS_PER_SEGMENT],
    ),
    bc=fm.FloquetBC(["x_faces"], phase_convention="exp_minus_i_k_dot_delta_r"),
    magnetostatic_bc="floquet_airbox",
)
