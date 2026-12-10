"""Conservative FEM period solve with an independent Larmor reference."""

import math

import fullmag as fm

# %% Configure the FEM problem.
study = fm.study("fem-conservative-larmor-orbit")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
study.universe(
    mode="auto",
    size=(120e-9, 120e-9, 120e-9),
    center=(0.0, 0.0, 0.0),
    padding=(0.0, 0.0, 0.0),
)
study.universe.mesh(maximum_element_size=45e-9)

magnet = study.geometry(fm.Box(60e-9, 60e-9, 60e-9), name="magnet")
magnet.Ms = 800e3
magnet.Aex = 13e-12
magnet.alpha = 0.0
magnet.m = fm.texture.uniform(0, 0, 1)
magnet.mesh(maximum_element_size=30e-9, order=1)
study.build_domain_mesh()

# %% Solve for a periodic orbit from a finite cone and an approximate frequency.
bias_t = 0.018
study.demag(enabled=False)
study.b_ext(0.0, 0.0, bias_t)
larmor_rad_s = fm.LLG().gamma * bias_t / (4e-7 * math.pi)

study.stages.add_nonlinear_dispersion(
    stage_id="larmor_orbit",
    seed_angle_rad=math.radians(65.0),
    frequency_seed_rad_s=0.96 * larmor_rad_s,
    harmonics=3,
    output_phase_count=24,
)
