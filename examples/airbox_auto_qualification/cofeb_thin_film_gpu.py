"""Prepare the 2300 x 700 x 1.7 nm CoFeB mesh and run one FEM relaxation step.

The initial magnetization is uniform. To initialize a dynamics run from
equilibrium, first relax on this mesh and save that new state.
"""

from math import cos, radians, sin

import fullmag as fm

NM = 1e-9
FIELD_ANGLE = radians(88.)
FIELD_T = 25e-3

study = fm.study("cofeb_thin_film_auto_gpu")
study.engine("fem")
study.device("gpu", precision="double")
study.mode("strict")
study.universe(mode="auto")
study.universe.mesh(maximum_element_size=450 * NM, growth_rate=2.2, grading="geometric")

film = study.geometry(fm.Box(2300 * NM, 700 * NM, 1.7 * NM), name="cofeb", object_id="cofeb")
film.Ms = 521_000.
film.Aex = 15e-12
film.Ku1 = 164_814.
film.anisU = (0., 0., 1.)
film.alpha = 0.045
film.m = fm.init.UniformMagnetization((0., 1., 0.))
film.mesh.thin_film(
    minimum_element_size=6 * NM,
    maximum_element_size=14 * NM,
    interface_maximum_element_size=14 * NM,
    layers=1,
    order=1,
    topology="tetrahedral",
)
film.mesh.auto(True)

study.b_ext(FIELD_T * cos(FIELD_ANGLE), FIELD_T * sin(FIELD_ANGLE), 0.)
study.exchange()
study.demag(realization="poisson_robin")
study.airbox.auto(True, field_atol=1_000., field_rtol=0.02)

study.stages.add_relax(dt=1e-15, max_steps=1, stage_id="thin_film_probe")
