"""Uniaxial Anisotropy Energy Conservation & MuMax3 Parity (anisenergy).

Matches MuMax3 ``reference.mx3`` (32 x 10 x 2, 1 x 2 x 3 nm cells):
- Film: 32 x 20 x 6 nm, Ms = 1000 kA/m, Aex = 1e-20 J/m, Ku1 = 1000 kJ/m^3 along +z
- EnableDemag = false (exchange + uniaxial anisotropy only)
- Stage 1: m = uniform(1, 0, 0.1), alpha = 1.0, run 1 ns -> E1_0, E1_1
- Stage 2: explicit reset m = uniform(1, 0, 0.1), alpha = 0.0, run 1 ns -> E2_0, E2_1
- Acceptance metric: energy_ratio_R = |(E2_1 - E2_0) / (E1_1 - E1_0)| <= 1e-6
"""

import math

import fullmag as fm

DT = 20.0e-15

study = fm.study("anisenergy_parity_convergence")
study.engine("fdm")
study.device("auto", precision="double")
study.mode("strict")

study.universe(
    mode="manual",
    size=(32.0e-9, 20.0e-9, 6.0e-9),
    center=(0.0, 0.0, 0.0),
    padding=(0.0, 0.0, 0.0),
)
study.cell(1.0e-9, 2.0e-9, 3.0e-9)

film = study.geometry(fm.Box(32.0e-9, 20.0e-9, 6.0e-9), name="film")
film.Ms = 1.0e6
# The uniform state has no exchange energy, so the reference does not depend on Aex. With a real
# stiffness (10 pJ/m) uniform easy-axis precession is modulationally unstable in this film, and
# round-off on an irregular FEM mesh grows into a spin wave during the undamped stage.
film.Aex = 1.0e-20
film.Ku1 = 1.0e6
film.anisU = (0.0, 0.0, 1.0)
film.alpha = 1.0
film.m = fm.texture.uniform(1.0, 0.0, 0.1)

study.exchange()
study.disable_demag()
# MuMax3 GammaLL is given per tesla. Fullmag uses gamma per A/m.
study.solver(integrator="rk4", fix_dt=DT, gamma=1.7595e11 * 4e-7 * math.pi)

study.save("E_total", every=1.0e-12)
study.save("E_ani", every=1.0e-12)
study.save("m", every=1.0e-12)
study.tableautosave(1e-12, quantities=["step", "t", "mx", "my", "mz", "e_total", "e_ani", "e_ex", "e_demag", "e_ext"])

# Stage 1: strongly damped relaxation (alpha = 1.0)
study.stages.add_run(1.0e-9, stage_id="stage_1_damped")

# Stage 2: explicit magnetization reset & zero damping (alpha = 0.0)
film.m = fm.texture.uniform(1.0, 0.0, 0.1)
film.alpha = 0.0
study.stages.add_run(1.0e-9, stage_id="stage_2_undamped")
