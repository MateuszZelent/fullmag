"""Finite open-airbox one-hole antidot modal/Fourier smoke.

Magnetization uses P1 on tet4; for open-airbox tet4 the scalar potential uses
the solver's automatic P2 space. The finite-sample resonances are solved at
k=0; five kx values are a post-solve Fourier projection, not periodic
k-resolved eigenproblems.
"""

import math

import fullmag as fm


CELL_X_M = 120e-9
CELL_Y_M = 90e-9
FILM_THICKNESS_M = 10e-9
HOLE_RADIUS_M = 15e-9
AIR_PADDING_X_M = 30e-9
AIR_PADDING_Y_M = 25e-9
AIRBOX_Z_M = 100e-9
AIRBOX_X_M = CELL_X_M + 2.0 * AIR_PADDING_X_M
AIRBOX_Y_M = CELL_Y_M + 2.0 * AIR_PADDING_Y_M
Q_X_RAD_PER_M = math.pi / CELL_X_M
MS_A_PER_M = 800e3
AEX_J_PER_M = 13e-12
BIAS_T = 10e-3

study = fm.study("fem_finite_antidot_p1m_auto_p2phi_offgrid_smoke")
study.engine("fem")
study.device("gpu", precision="double")
study.mode("strict")
study.interactive(False)
study.universe(
    mode="manual",
    size=(AIRBOX_X_M, AIRBOX_Y_M, AIRBOX_Z_M),
    center=(0.0, 0.0, 0.0),
    padding=(0.0, 0.0, 0.0),
)
study.universe.mesh(
    minimum_element_size=20e-9,
    maximum_element_size=50e-9,
    growth_rate=1.5,
    grading="linear",
)
study.objects.mesh.defaults(
    order=1,
    algorithm_2d=6,
    algorithm_3d=1,
    smoothing_steps=1,
    optimize_iterations=1,
    size_from_curvature=4,
    narrow_regions=1,
)

film = fm.Box(
    size=(CELL_X_M, CELL_Y_M, FILM_THICKNESS_M),
    name="one_hole_film_finite",
)
hole = fm.Cylinder(
    radius=HOLE_RADIUS_M,
    height=FILM_THICKNESS_M,
    name="central_hole",
)
body = study.geometry(film - hole, name="finite_antidot")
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
study.solver(fix_dt=1e-13, g=2.115)
study.build_domain_mesh()
study.save(
    "spectrum",
    fourier_projection=fm.FourierProjection.line(
        direction=(1.0, 0.0, 0.0),
        k_min=0.0,
        k_max=Q_X_RAD_PER_M,
        count=5,
        components=("z",),
        include_complex_amplitudes=True,
        observable="delta_M",
        normalization="v2_volume_weighted_mean",
        window="hann",
    ),
)
study.save("mode", indices=(0, 2), profile="qualification")
study.save("diagnostics")
study.runtime_metadata(
    "finite_open_antidot_p1m_auto_p2phi_offgrid_smoke",
    {
        "qualification": "NOT VERIFIED",
        "model_scope": "finite one-hole sample with open air on x, y, and z; no periodic boundaries",
        "mode_interpretation": "finite-sample resonances at k=0 with a post-solve spatial Fourier projection",
    },
)

study.stages.add_relax(
    stage_id="relax",
    algorithm="llg_overdamped",
    relax_alpha=1.0,
    dt=1e-13,
    max_steps=150000,
    tolT=1.0e-6,
).tableautosave(every_steps=100, quantities=["step", "max_torque_T", "E_total"])
study.stages.add_eigenmodes(
    stage_id="finite_sample_resonances_k0_fourier_projection",
    count=3,
    target="frequency_window",
    frequency_min=0.0,
    frequency_max=40e9,
    operator="full_2x2",
    include_demag=True,
    equilibrium_source="relax",
    normalization="unit_l2",
    damping_policy="ignore",
    k_vector=(0.0, 0.0, 0.0),
    bc="free",
    magnetostatic_bc="open_airbox_k0",
)
