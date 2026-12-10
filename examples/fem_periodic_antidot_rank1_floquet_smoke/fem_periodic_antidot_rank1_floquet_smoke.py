"""Small rank-one periodic antidot relaxation and Floquet-airbox modal smoke.

The cell repeats only along x; y and z remain open. One eigenmode k-path
contains both Gamma and X (q = pi / Lx) so the two samples share the exact
same relaxed state, mesh, airbox, materials, and solver settings.

This input is for managed CPU runtime verification. Source admission is not a
runtime or physics qualification result.
"""

import math

import fullmag as fm


CELL_X_M = 120e-9
CELL_Y_M = 90e-9
FILM_THICKNESS_M = 10e-9
AIRBOX_Z_M = 100e-9
AIR_PADDING_Y_M = 25e-9
AIRBOX_Y_M = CELL_Y_M + 2.0 * AIR_PADDING_Y_M
HOLE_RADIUS_M = 15e-9
Q_X_RAD_PER_M = math.pi / CELL_X_M
MS_A_PER_M = 800e3
AEX_J_PER_M = 13e-12
BIAS_T = 10e-3


study = fm.study("fem_periodic_antidot_rank1_floquet_smoke")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
study.interactive(False)
study.universe(
    mode="manual",
    size=(CELL_X_M, AIRBOX_Y_M, AIRBOX_Z_M),
    center=(0.0, 0.0, 0.0),
    padding=(0.0, 0.0, 0.0),
)
study.universe.mesh(
    minimum_element_size=20e-9,
    maximum_element_size=50e-9,
    growth_rate=1.5,
    grading="linear",
)
study.pbc(x=True, demag="periodic_airbox_k0")
study.objects.mesh.defaults(
    periodic_pair_ids=["x_faces"],
    algorithm_2d=6,
    algorithm_3d=1,
    smoothing_steps=1,
    optimize_iterations=1,
    size_from_curvature=4,
    narrow_regions=1,
)

film = fm.Box(
    size=(CELL_X_M, CELL_Y_M, FILM_THICKNESS_M),
    name="one_hole_film_cell",
)
hole = fm.Cylinder(
    radius=HOLE_RADIUS_M,
    height=FILM_THICKNESS_M,
    name="central_hole",
)
body = study.geometry(film - hole, name="periodic_antidot")
body.Ms = MS_A_PER_M
body.Aex = AEX_J_PER_M
body.alpha = 0.02
body.m = fm.init.UniformMagnetization((1.0, 0.0, 0.0))
body.mesh(
    minimum_element_size=10e-9,
    maximum_element_size=20e-9,
    order=1,
)

study.b_ext(BIAS_T, 0.0, 0.0)
study.exchange()
study.demag(realization="poisson_robin")
study.fem_demag_solver(
    solver="CG",
    preconditioner="AMG",
    rtol=1e-12,
    max_iterations=1000,
)
study.solver(fix_dt=1e-11, g=2.115)
study.build_domain_mesh()
study.save("spectrum")
study.save("mode", indices=(0, 1, 2, 3))
study.save("diagnostics")
study.runtime_metadata(
    "rank1_periodic_floquet_smoke",
    {
        "qualification": "NOT VERIFIED",
        "periodic_axes": ["x"],
        "open_axes": ["y", "z"],
        "demag_pbc": "periodic_airbox_k0",
        "dynamic_modal_demag_bc": "floquet_airbox",
        "periodic_pair_ids": ["x_faces"],
        "cell_size_m": [CELL_X_M, CELL_Y_M, FILM_THICKNESS_M],
        "airbox_size_m": [CELL_X_M, AIRBOX_Y_M, AIRBOX_Z_M],
        "air_padding_y_m_each_side": AIR_PADDING_Y_M,
        "hole_radius_m": HOLE_RADIUS_M,
        "saturation_magnetization_a_per_m": MS_A_PER_M,
        "exchange_stiffness_j_per_m": AEX_J_PER_M,
        "bias_induction_t": [BIAS_T, 0.0, 0.0],
        "k_path_rad_per_m": [[0.0, 0.0, 0.0], [Q_X_RAD_PER_M, 0.0, 0.0]],
        "q_x_rad_per_m": Q_X_RAD_PER_M,
        "expected_k_samples": 2,
    },
)

study.stages.add_relax(
    stage_id="relax",
    algorithm="nonlinear_cg",
    max_steps=5000,
    tolT=1.0e-6,
).tableautosave(every_steps=100, quantities=["step", "max_torque_T", "E_total"])
study.stages.add_eigenmodes(
    stage_id="gamma_to_x_floquet_airbox",
    count=4,
    target="frequency_window",
    frequency_min=0.0,
    frequency_max=40e9,
    operator="full_2x2",
    include_demag=True,
    equilibrium_source="relax",
    normalization="unit_l2",
    damping_policy="ignore",
    k_sampling=fm.KPath(
        points=[
            fm.KPoint("Gamma", (0.0, 0.0, 0.0)),
            fm.KPoint("X", (Q_X_RAD_PER_M, 0.0, 0.0)),
        ],
        samples_per_segment=[1],
    ),
    bc=fm.FloquetBC(["x_faces"]),
    magnetostatic_bc="floquet_airbox",
)
