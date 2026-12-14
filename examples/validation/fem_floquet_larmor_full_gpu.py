"""Check all 28 Larmor multipliers on the 14-spin P1 mesh with a 588-DOF Hill matrix."""

import math

import fullmag as fm

# %% Small FEM P1 model with an exact conservative Larmor orbit.
study = fm.study("fem_floquet_larmor_full_gpu")
study.engine("fem")
study.device("gpu", precision="double")
study.mode("strict")
study.universe(
    mode="manual",
    size=(20e-9, 20e-9, 20e-9),
    center=(0.0, 0.0, 0.0),
    padding=(0.0, 0.0, 0.0),
)
study.universe.mesh(maximum_element_size=20e-9)
body = study.geometry(fm.Box(8e-9, 8e-9, 8e-9), name="macrospin_cube")
body.Ms = 8.0e5
body.Aex = 1.3e-11
body.alpha = 0.0
body.m = fm.texture.uniform(0.0, 0.0, 1.0)
body.mesh(maximum_element_size=8e-9, order=1)
study.disable_demag()
study.exchange()
bias_t = 0.018
study.b_ext(0.0, 0.0, bias_t)
study.build_domain_mesh()

# %% Solve the full periodic orbit, then resolve both polarizations of each spatial mode.
omega = fm.LLG().gamma * bias_t / (4.0e-7 * math.pi)
study.stages.add_nonlinear_dispersion(
    stage_id="larmor_orbit",
    seed_angle_rad=0.65,
    frequency_seed_rad_s=0.98 * omega,
    harmonics=1,
    output_phase_count=24,
)
study.stages.add_floquet_stability(
    stage_id="larmor_stability",
    orbit_stage_id="larmor_orbit",
    hill_harmonics=9,
    num_exponents=28,
)
