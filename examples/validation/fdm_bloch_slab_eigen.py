"""FDM CPU reference spectrum of a perpendicularly biased film."""

# %% One magnetic cell per period and a single layer
import math

import fullmag as fm

study = fm.study("fdm_bloch_slab_eigen")
study.engine("fdm")
study.device("cpu", precision="double")
study.mode("strict")
study.interactive(False)

dx = 6e-9
dz = 12e-9
study.universe(
    mode="manual", size=(dx, dx, dz), center=(0.0, 0.0, 0.0), padding=(0.0, 0.0, 0.0),
)
study.cell(dx, dx, dz)
study.pbc(x=True, y=True)
film = study.geometry(fm.Box(dx, dx, dz), name="film")
film.Ms = 140.0e3
film.Aex = 3.7e-12
film.m = fm.init.UniformMagnetization((0.0, 0.0, 1.0))
study.b_ext(0.0, 0.0, 0.5)
study.exchange()
study.demag()
study.solver(gamma=2.211e5)

# %% Signed Bloch sectors of the same stable equilibrium
q = math.pi / (8 * dx)
for stage_id, kx in (("gamma", 0.0), ("positive_k", +q), ("negative_k", -q)):
    study.stages.add_eigenmodes(
        stage_id=stage_id, count=1, equilibrium_source="provided", damping_policy="ignore",
        operator="full_2x2", bc="floquet", k_vector=(kx, 0.0, 0.0),
        include_demag=True, include_mechanics=False,
    )
