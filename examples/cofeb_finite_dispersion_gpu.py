"""Finite CoFeB rectangle (1600 x 800 x 1.7 nm) open-airbox dispersion study (GPU cuDSS).

Computes the relaxed in-plane equilibrium under B_ext = 25 mT at 88 deg and the
finite-sample spin-wave eigenmodes (`open_airbox_k0`, no PBC) with FEM-volume-weighted
spatial Fourier projection I(k_x, f) across k_x in [-40, +40] rad/um.

Mesh spacing h_xy = 14 nm satisfies h_xy < 2 * l_ex (~18.8 nm) for the 95%-compensated
PMA CoFeB film (Ms = 521 kA/m, Aex = 15 pJ/m, Ku1 = 161.95 kJ/m^3), suppressing the
P1 lumped-anisotropy vs consistent-demag Nyquist checkerboard instability.
"""

from math import cos, pi, radians, sin

import fullmag as fm


MU0 = 4.0e-7 * pi
GAMMA_FULLMAG = 1.7595e11 * MU0
ANGLE_RAD = radians(88.0)
B_EXT_T = 25.0e-3

study = fm.study("cofeb_finite_dispersion_gpu")
study.engine("fem")
study.device("gpu", precision="double")
study.mode("strict")

study.universe(
    mode="manual",
    size=(3.2e-6, 2.4e-6, 1.6e-6),
    center=(0.0, 0.0, 0.0),
    padding=(0.0, 0.0, 0.0),
)
study.universe.mesh(
    maximum_element_size=100e-9,
    growth_rate=1.5,
    grading="geometric",
)

film = study.geometry(fm.Box(1.6e-6, 0.8e-6, 1.7e-9), name="cofeb")
film.Ms = 521e3
film.Aex = 15e-12
film.Ku1 = 161950.0
film.anisU = (0.0, 0.0, 1.0)
film.alpha = 1.0
film.m = fm.init.UniformMagnetization((cos(ANGLE_RAD), sin(ANGLE_RAD), 0.0))
film.mesh.thin_film(
    minimum_element_size=14e-9,
    maximum_element_size=14e-9,
    interface_maximum_element_size=14e-9,
    layers=1,
    order=1,
    topology="tetrahedral",
)

study.b_ext(B_EXT_T * cos(ANGLE_RAD), B_EXT_T * sin(ANGLE_RAD), 0.0)
study.exchange()
study.demag(realization="poisson_robin")
study.fem_demag_solver(solver="CG", preconditioner="AMG", rtol=1e-12, max_iterations=1000)
study.solver(gamma=GAMMA_FULLMAG)
study.build_domain_mesh()

study.save(
    "spectrum",
    fourier_projection={
        "k_grid": {
            "kind": "line",
            "direction": [1.0, 0.0, 0.0],
            "k_min_rad_per_m": -4.0e7,
            "k_max_rad_per_m": 4.0e7,
            "count": 161,
        },
        "components": ["x", "y", "z"],
        "weighting": "fem_volume",
        "include_complex_amplitudes": False,
    },
)
study.save("mode", indices=(0, 1, 2, 3))

study.stages.add_relax(
    stage_id="relax",
    algorithm="projected_gradient_bb",
    max_steps=5000,
    tolT=1e-6,
)
study.stages.add_eigenmodes(
    stage_id="eigenmodes",
    count=32,
    target="frequency_window",
    frequency_min=0.5e9,
    frequency_max=3.5e9,
    operator="full_2x2",
    include_demag=True,
    equilibrium_source="relax",
    normalization="unit_l2",
    damping_policy="ignore",
    k_vector=(0.0, 0.0, 0.0),
    bc="free",
    magnetostatic_bc="open_airbox_k0",
)
