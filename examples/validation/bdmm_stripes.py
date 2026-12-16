"""Relax a 116 nm stripe period and compute the signed Bloch dispersion.

This single-layer benchmark uses illustrative SI material parameters. The
full Fourier basis is the reference for tests with a smaller BlochBasis.
"""

import math

import fullmag as fm

study = fm.study("bdmm_stripes")
study.engine("fdm")
study.device("cpu", precision="double")
study.mode("strict")
study.interactive(False)

period = 116e-9
nx = 41
dx = period / nx
thickness = 8e-9
size = (period, dx, thickness)
study.universe(mode="manual", size=size, center=(0, 0, 0), padding=(0, 0, 0))
study.cell(dx, dx, thickness)
study.pbc(x=True, y=True)
film = study.geometry(fm.Box(*size), name="film")
film.Ms = 800e3
film.Aex = 10e-12
film.Ku1 = 650e3
film.anisU = (0, 0, 1)
film.Dind = -1.82387e-3

# Start at +z in the first cell and rotate once in the xz plane. The
# serializable preset survives scene export. Relaxation forms the walls.
film.m = fm.init.texture.spiral(
    wavelength=period, spiral_kind="cycloidal", phase_rad=math.pi * (0.5 - 1.0 / nx),
)
study.exchange()
study.demag()
study.solver(gamma=2.211e5)
study.save("spectrum")

q = math.pi / period
study.stages.add_eigenmodes(
    stage_id="stripes",
    method="bdmm",
    basis=fm.BlochBasis(),
    operator="full_2x2",
    bc="floquet",
    count=8,
    equilibrium_source="relax",
    k_sampling=fm.KPath(
        [fm.KPoint("-X", (-q, 0, 0)), fm.KPoint("Gamma", (0, 0, 0)), fm.KPoint("X", (q, 0, 0))],
        [20, 20],
    ),
)
