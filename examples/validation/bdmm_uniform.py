"""One period of a saturated film, with a known dipole-exchange dispersion."""

import math

import fullmag as fm

study = fm.study("bdmm_uniform")
study.engine("fdm")
study.device("cpu", precision="double")
study.mode("strict")
study.interactive(False)

nx, dx, dz = 9, 6e-9, 12e-9
period = nx * dx
size = (period, dx, dz)
study.universe(mode="manual", size=size, center=(0, 0, 0), padding=(0, 0, 0))
study.cell(dx, dx, dz)
study.pbc(x=True, y=True)
film = study.geometry(fm.Box(*size), name="film")
film.Ms = 140.0e3
film.Aex = 3.7e-12
film.m = fm.init.UniformMagnetization((0.0, 0.0, 1.0))
study.b_ext(0.0, 0.0, 0.5)
study.exchange()
study.demag()
study.solver(gamma=2.211e5)
study.save("spectrum")

# Each of the five retained tangent harmonics has a known unfolded k.
q = 0.8 * math.pi / period
study.stages.add_eigenmodes(
    stage_id="uniform",
    method="bdmm",
    basis=fm.BlochBasis(harmonics=2, thickness_modes=1),
    operator="full_2x2",
    bc="floquet",
    count=5,
    equilibrium_source="provided",
    k_sampling=fm.KPath(
        [fm.KPoint("-q", (-q, 0, 0)), fm.KPoint("Gamma", (0, 0, 0)), fm.KPoint("+q", (q, 0, 0))],
        [4, 4],
    ),
)
