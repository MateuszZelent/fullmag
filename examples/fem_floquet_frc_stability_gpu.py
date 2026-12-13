# %% FEM GPU setup and reference parameters
"""Exact rotating-macrospin reference for the FEM GPU Driven-FRC solver.

Run from the selected Fullmag checkout through its managed Docker DEV group with strict GPU execution.
The model is an 8 nm cube with a tetrahedral P1 carrier, uniform uniaxial
magnetization, and no demagnetization. Its exact full-LLG rotating-frame oracle
is documented in docs/physics/0843-driven-nonlinear-frequency-response-frc.md.
"""

import math

import fullmag as fm


MU0_T_M_PER_A = 4.0e-7 * math.pi
GAMMA0_M_PER_A_S = 2.211e5
H_REF_A_PER_M = 1.0e5
H_BIAS_A_PER_M = 6.0e4
H_K_A_PER_M = 4.0e4
ALPHA = 0.018
DRIVE_A_PER_M = 9.0e2
OMEGA_REF_RAD_PER_S = GAMMA0_M_PER_A_S * H_REF_A_PER_M

study = fm.study("fem_driven_frc_exact_rotating_macrospin")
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

# %% Uniform uniaxial model and P1 mesh
body = study.geometry(
    fm.Box(size=(8e-9, 8e-9, 8e-9), name="macrospin_cube"),
    name="macrospin_cube",
)
body.Ms = 8.0e5
body.Aex = 1.3e-11
body.Ku1 = MU0_T_M_PER_A * body.Ms * H_K_A_PER_M / 2.0
body.anisU = (0.0, 0.0, 1.0)
body.alpha = ALPHA
body.m = fm.init.UniformMagnetization((0.0, 0.0, 1.0))
body.mesh(maximum_element_size=8e-9, order=1)

# Fullmag enables demagnetization by default. The oracle omits it.
study.disable_demag()
study.exchange()
# b_ext is specified in tesla.
study.b_ext(0.0, 0.0, MU0_T_M_PER_A * H_BIAS_A_PER_M)
study.build_domain_mesh()

# %% Static reference followed by driven continuation
study.stages.add_relax(
    stage_id="static_seed",
    algorithm="projected_gradient_bb",
    max_steps=1000,
    tolT=1e-8,
)

study.stages.add_nonlinear_frequency_response(
    stage_id="frc_foldover",
    frequency_start_hz=1.05 * OMEGA_REF_RAD_PER_S / (2.0 * math.pi),
    frequency_stop_hz=0.90 * OMEGA_REF_RAD_PER_S / (2.0 * math.pi),
    excitation_field_a_per_m=(DRIVE_A_PER_M, 0.0, 0.0),
    excitation_quadrature_field_a_per_m=(0.0, DRIVE_A_PER_M, 0.0),
    excitation_phase_rad=0.0,
    continuation=fm.PalcContinuationPolicy(
        initial_arc_step=0.003,
        min_arc_step=1.0e-5,
        max_arc_step=0.003,
        max_steps=650,
        newton_rtol=1.0e-10,
        max_newton_iterations=20,
    ),
    harmonics=1,
    phase_samples=9,
    validation_samples=19,
    output_phase_count=24,
    llg_residual_rtol=1.0e-8,
)


# %% Analyze orbits on both outer branches and between the two folds.
study.stages.add_floquet_stability(
    stage_id="frc_stability",
    orbit_stage_id="frc_foldover",
    arc_step_selector=[32, 320, 460],
    modulation_q_grid=[(0.0, 0.0, 0.0)],
    hill_harmonics=5,
    num_exponents=6,
)
