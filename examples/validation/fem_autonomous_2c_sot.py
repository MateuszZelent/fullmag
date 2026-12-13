"""Autonomous FEM CPU SHNO at fixed signed current with a field-like torque."""

# %% Full LLGS on the same thin ferromagnet for every accepted current.
import math

import fullmag as fm

MU0 = 4.0e-7 * math.pi
HBAR = 1.054571817e-34
CHARGE = 1.602176634e-19
GAMMA = 2.211e5
MS = 8.0e5
THICKNESS = 2.0e-9
ALPHA = 0.018
H_BIAS = 6.0e4
H_K = -4.0e4

study = fm.study("fem_autonomous_2c_sot")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
study.interactive(False)
study.universe(
    mode="manual",
    size=(20e-9, 20e-9, 10e-9),
    center=(0.0, 0.0, 0.0),
    padding=(0.0, 0.0, 0.0),
)
study.universe.mesh(maximum_element_size=20e-9)
film = study.geometry(
    fm.Box(8e-9, 8e-9, THICKNESS), name="free layer", object_id="free"
)
film.mesh(maximum_element_size=8e-9, order=1)
film.Ms = MS
film.Aex = 1.3e-11
film.Ku1 = MU0 * MS * H_K / 2.0
film.anisU = (0.0, 0.0, 1.0)
film.alpha = ALPHA
film.m = fm.init.UniformMagnetization((0.0, 0.0, 1.0))
study.solver(gamma=GAMMA)
study.disable_demag()
study.exchange()
study.b_ext(0.0, 0.0, MU0 * H_BIAS)

# %% Balance damping and the Gilbert-converted signed SOT at a 40 degree cone.
xi_dl, xi_fl = 0.18, 0.07
h_z = H_BIAS + H_K * math.cos(math.radians(40.0))
j0 = -2.0 * ALPHA * CHARGE * MU0 * MS * THICKNESS * h_z / (HBAR * (xi_dl - ALPHA * xi_fl))
study.spin_torque(
    fm.PrescribedSpinOrbitTorque(
        name="spin_hall",
        target=fm.RegionRef("free"),
        drive=fm.SignedScalarDrive(current_density_Apm2=j0, sigma=(0.0, 0.0, 1.0)),
        xi_dl=xi_dl,
        xi_fl=xi_fl,
        free_layer_thickness_m=THICKNESS,
    )
)
study.build_domain_mesh()

# %% Only the signed current is fixed. The seed angle is deliberately different.
study.stages.add_nonlinear_auto_oscillator(
    stage_id="sot_anchor",
    current_density_a_per_m2=j0,
    seed_angle_rad=math.radians(43.0),
    frequency_seed_rad_s=0.97 * GAMMA * h_z,
    harmonics=1,
    phase_samples=9,
    validation_samples=19,
    output_phase_count=32,
    llg_residual_rtol=1.0e-8,
    power_balance_rtol=1.0e-10,
)

# %% Perturb the accepted LLGS orbit at the current of each point.
study.stages.add_floquet_stability(
    stage_id="dc_stability",
    orbit_stage_id="sot_anchor",
    arc_step_selector="all",
    hill_harmonics=3,
    num_exponents=8,
)
