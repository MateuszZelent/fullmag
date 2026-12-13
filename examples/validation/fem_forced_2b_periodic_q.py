"""FEM CPU forced 2B Bloch-Floquet regression for a rotating-field macrospin.

A small P1 magnetic cell with an explicit y/z air halo is periodic only along
x. The real nonlinear driven FRC orbit is solved on the same mesh before its
Gamma and signed nonzero-Q stability spectra. The longer modulation detects a
spatial instability on a branch that is stable to a homogeneous perturbation. The post-run checker reads the
saved FRC phase samples and independently reconstructs the rotating-frame
full-LLG tangent and reduced P1 Bloch exchange pencil.

Run through the managed FEM CPU route after periodic driven 2B Floquet is
available:
    FULLMAG_FEM_EXECUTION=cpu fullmag examples/validation/fem_forced_2b_periodic_q.py --headless

This input defines a source-bound regression case; it is not runtime or physics
qualification evidence until the companion checker passes on its artifacts.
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

# Modes 1 and 3 of a 12-cell ring have wavelengths 480 and 160 nm. The
# unit-cell computation retains their signed complex seam factors. The body
# is 8 nm across y/z with an 8 nm nonmagnetic halo.
CELL_X_M = 40.0e-9
CELL_Y_M = 8.0e-9
CELL_Z_M = 8.0e-9
AIR_HALO_Y_M = 8.0e-9
AIR_HALO_Z_M = 8.0e-9
Q_X_RAD_PER_M = math.pi / (2.0 * CELL_X_M)
Q_LONG_RAD_PER_M = math.pi / (6.0 * CELL_X_M)
Q_GRID_RAD_PER_M = (
    (0.0, 0.0, 0.0),
    (+Q_X_RAD_PER_M, 0.0, 0.0),
    (-Q_X_RAD_PER_M, 0.0, 0.0),
    (+Q_LONG_RAD_PER_M, 0.0, 0.0),
    (-Q_LONG_RAD_PER_M, 0.0, 0.0),
)
assert math.isclose(Q_X_RAD_PER_M * CELL_X_M, math.pi / 2.0, rel_tol=0.0, abs_tol=1e-15)

study = fm.study("fem_forced_2b_periodic_q")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
study.interactive(False)
study.universe(
    mode="manual",
    # Keep one full period in x, but leave a thin air halo around the
    # magnetic object in y/z so OCC produces a shared-domain air region.
    size=(CELL_X_M, CELL_Y_M + 2.0 * AIR_HALO_Y_M, CELL_Z_M + 2.0 * AIR_HALO_Z_M),
    center=(0.0, 0.0, 0.0),
    padding=(0.0, 0.0, 0.0),
)
study.universe.mesh(maximum_element_size=14.0e-9)
study.pbc(x=True)
study.objects.mesh.defaults(
    maximum_element_size=14.0e-9,
    order=1,
    periodic_pair_ids=["x_faces"],
)

body = study.geometry(
    fm.Box(size=(CELL_X_M, CELL_Y_M, CELL_Z_M), name="periodic_forced_cell"),
    name="periodic_forced_cell",
    object_id="periodic-forced-cell",
)
body.Ms = 8.0e5
body.Aex = 13.0e-12
body.Ku1 = MU0_T_M_PER_A * body.Ms * H_K_A_PER_M / 2.0
body.anisU = (0.0, 0.0, 1.0)
body.alpha = ALPHA
body.m = fm.init.UniformMagnetization((0.0, 0.0, 1.0))
body.mesh(maximum_element_size=14.0e-9, order=1)

# The uniform rotating pump and uniaxial law retain the exact macrospin
# rotating-frame oracle. Demagnetization is deliberately absent in this case.
study.disable_demag()
study.exchange()
study.solver(gamma=GAMMA0_M_PER_A_S)
study.b_ext(0.0, 0.0, MU0_T_M_PER_A * H_BIAS_A_PER_M)
study.build_domain_mesh()

study.runtime_metadata(
    "periodic_forced_2b_signed_q_oracle",
    {
        "qualification": "NOT VERIFIED",
        "source_orbit_kind": "driven_frc_hbm_s2",
        "pump": "uniform co-rotating x/y field in laboratory frame",
        "periodic_axes": ["x"],
        "periodic_pair_ids": ["x_faces"],
        "cell_size_m": [CELL_X_M, CELL_Y_M, CELL_Z_M],
        "air_halo_yz_m": [AIR_HALO_Y_M, AIR_HALO_Z_M],
        "maximum_K3_refinement_complex_dimension": 512,
        "q_grid_rad_per_m": [list(q) for q in Q_GRID_RAD_PER_M],
        "q_phase_convention": "u_b=exp(-i*Q*R_ab)u_a",
        "q_seam_factors": {
            "+Q": [0.0, -1.0], "-Q": [0.0, 1.0],
            "+Q_long": [math.sqrt(3.0) / 2.0, -0.5],
            "-Q_long": [math.sqrt(3.0) / 2.0, 0.5],
        },
        "expected_goldstone_policy": "not_applicable_for_driven_2b_at_all_Q_including_Gamma",
        "independent_oracle": "check_fem_forced_2b_oracle.py",
    },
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

# At point 140, perturbations decay at Gamma and at the shorter wavelength.
# Perturbations at both signs of the longer modulation grow.
study.stages.add_floquet_stability(
    stage_id="forced_2b_bloch_stability",
    orbit_stage_id="frc_foldover",
    arc_step_selector=[32, 140, 320, 460],
    modulation_q_grid=Q_GRID_RAD_PER_M,
    hill_harmonics=3,
    num_exponents=6,
    goldstone_multiplier_tol=1.0e-6,
)
