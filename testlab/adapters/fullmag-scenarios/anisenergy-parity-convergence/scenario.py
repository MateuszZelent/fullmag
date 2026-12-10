"""Uniaxial Anisotropy Energy Conservation & MuMax3 Parity (anisenergy).

Matches MuMax3 ``reference.mx3`` (32 x 32 x 1, 4 nm cells):
- Film: 128 x 128 x 4 nm, Ms = 800 kA/m, Aex = 13 pJ/m, Ku1 = 500 kJ/m^3 along +z
- EnableDemag = false (exchange + uniaxial anisotropy only)
- Stage 1: m = uniform(1, 0, 0.1), alpha = 1.0, run 1 ns -> E1_0, E1_1
- Stage 2: explicit reset m = uniform(1, 0, 0.1), alpha = 0.0, run 1 ns -> E2_0, E2_1
- Acceptance metric: energy_ratio_R = |(E2_1 - E2_0) / (E1_1 - E1_0)| <= 1e-6
"""

import fullmag as fm

DT = 20.0e-15

study = fm.study("anisenergy_parity_convergence")
study.engine("fdm")
study.device("auto", precision="double")
study.mode("strict")

study.universe(
    mode="manual",
    size=(128.0e-9, 128.0e-9, 4.0e-9),
    center=(0.0, 0.0, 0.0),
    padding=(0.0, 0.0, 0.0),
)
study.cell(4.0e-9, 4.0e-9, 4.0e-9)

film = study.geometry(fm.Box(128.0e-9, 128.0e-9, 4.0e-9), name="film")
film.Ms = 800.0e3
film.Aex = 13.0e-12
film.Ku1 = 500.0e3
film.anisU = (0.0, 0.0, 1.0)
film.alpha = 1.0
film.m = fm.init.UniformMagnetization((1.0, 0.0, 0.1))

study.exchange()
study.disable_demag()
study.solver(integrator="rk4", fix_dt=DT)

study.save("E_total", every=20.0e-12)
study.save("E_ani", every=20.0e-12)
study.save("m", every=20.0e-12)

# Stage 1: strongly damped relaxation (alpha = 1.0)
study.stages.add_run(1.0e-9, stage_id="stage_1_damped")

# Stage 2: explicit magnetization reset & zero damping (alpha = 0.0)
film.m = fm.init.UniformMagnetization((1.0, 0.0, 0.1))
film.alpha = 0.0
study.stages.add_run(1.0e-9, stage_id="stage_2_undamped")
