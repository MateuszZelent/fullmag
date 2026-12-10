"""Full CoFeB 2300 x 700 x 1.7 nm P1/P2 Open-Airbox GPU Eigensolve + Dense Fourier v2 Dispersion.

Matches the exact physical parameters of CoFeB 160 Scientific (Phase 1B):
- Film: 2300 x 700 x 1.7 nm inside 3.9 x 2.3 x 1.6 um open airbox (geometric grading 450 nm, growth 2.2)
- Material: Ms = 521 kA/m, Aex = 15 pJ/m, Ku1 = 164,814 J/m^3 along +z, B_ext = 25 mT @ 88 deg
- Mesh: h_xy = 14 nm, 1 layer P1 magnetization + P2 scalar potential (23,134 P1 nodes, 128,654 tets)
- Eigenmodes: up to 160 requested modes in [0.25, 3.25] GHz (open_airbox_k0, lumped nodal LLG + P1/P2; 32 representative 3D mode fields saved, all 160 projected)
- Dense Fourier v2 projection: kx in [-40, +40] rad/um, 321 points (dk = 0.25 rad/um),
  complex amplitudes, delta_m observable, v2_volume_weighted_mean normalization.
"""

from math import cos, pi, radians, sin, sqrt

import fullmag as fm

MU0 = 4.0e-7 * pi
GAMMA_FULLMAG = 1.7595e11 * MU0
ANGLE_RAD = radians(88.0)
B_EXT_T = 25.0e-3
MZ_SEED = 0.03
M_INPLANE = sqrt(1.0 - MZ_SEED * MZ_SEED)

study = fm.study("cofeb_2300x700_p2_dense_dispersion")
study.engine("fem")
study.device("gpu", precision="double")
study.mode("strict")

study.universe(
    mode="manual",
    size=(3.9e-6, 2.3e-6, 1.6e-6),
    center=(0.0, 0.0, 0.0),
    padding=(0.0, 0.0, 0.0),
)
study.universe.mesh(
    maximum_element_size=450.0e-9,
    growth_rate=2.2,
    grading="geometric",
)

film = study.geometry(fm.Box(2.3e-6, 0.7e-6, 1.7e-9), name="cofeb")
film.Ms = 521_000.0
film.Aex = 15.0e-12
film.Ku1 = 164_814.0
film.anisU = (0.0, 0.0, 1.0)
film.alpha = 1.0
film.m = fm.init.UniformMagnetization(
    (M_INPLANE * cos(ANGLE_RAD), M_INPLANE * sin(ANGLE_RAD), MZ_SEED)
)
film.mesh.thin_film(
    minimum_element_size=14.0e-9,
    maximum_element_size=14.0e-9,
    interface_maximum_element_size=14.0e-9,
    layers=1,
    order=1,
    topology="tetrahedral",
)

study.b_ext(B_EXT_T * cos(ANGLE_RAD), B_EXT_T * sin(ANGLE_RAD), 0.0)
study.exchange()
study.demag(realization="poisson_robin")
study.fem_demag_solver(solver="CG", preconditioner="AMG", rtol=1.0e-12, max_iterations=1000)
study.solver(gamma=GAMMA_FULLMAG)
study.build_domain_mesh()

study.save(
    "spectrum",
    fourier_projection=fm.FourierProjection.line(
        direction=(1.0, 0.0, 0.0),
        k_min=-40.0e6,
        k_max=40.0e6,
        count=321,
        components=("x", "y", "z"),
        include_complex_amplitudes=True,
        observable="delta_m",
        normalization="v2_volume_weighted_mean",
        window="uniform",
    ),
)
SAVED_MODE_INDICES = list(range(20)) + [25, 35, 45, 55, 65, 80, 95, 110, 125, 140, 150, 159]
study.save("mode", indices=SAVED_MODE_INDICES)

study.stages.add_relax(
    stage_id="relax",
    algorithm="projected_gradient_bb",
    max_steps=6000,
    tolT=1.0e-6,
)

study.stages.add_eigenmodes(
    stage_id="eigenmodes",
    count=160,
    target="frequency_window",
    frequency_min=0.25e9,
    frequency_max=3.25e9,
    operator="full_2x2",
    include_demag=True,
    equilibrium_source="relax",
    normalization="unit_l2",
    damping_policy="ignore",
    k_vector=(0.0, 0.0, 0.0),
    bc="free",
    magnetostatic_bc="open_airbox_k0",
)
