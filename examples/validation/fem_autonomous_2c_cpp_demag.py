"""Autonomous finite CPP oscillator with a P1 spin field and a P2 Dirichlet potential."""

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
H_K = 3.86e5
# Used only to choose the starting current and frequency. The field below
# uses the actual anisotropy and solves magnetostatics for every trial.
SEED_H_K = 4.0e4

study = fm.study("fem_autonomous_2c_cpp_demag")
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
film = study.geometry(fm.Box(8e-9, 8e-9, THICKNESS), name="free layer", object_id="free")
film.mesh(maximum_element_size=8e-9, order=1)
film.Ms = MS
film.Aex = 1.3e-11
film.Ku1 = MU0 * MS * H_K / 2.0
film.anisU = (0.0, 0.0, 1.0)
film.alpha = ALPHA
film.m = fm.init.UniformMagnetization((0.0, 0.0, 1.0))
study.solver(gamma=GAMMA)
study.demag(model="airbox", variant="dirichlet")
study.fem_demag_solver(solver="CG", preconditioner="AMG", rtol=1.0e-12, max_iterations=1000)
study.exchange()
study.b_ext(0.0, 0.0, MU0 * H_BIAS)

# %% Choose the signed current of the uniform 30 degree reference.
u0 = math.cos(math.radians(30.0))
prefactor = -ALPHA * CHARGE * MU0 * MS * THICKNESS / HBAR
j0 = prefactor * (H_BIAS + SEED_H_K * u0) * (5.0 - 3.0 * u0) / 1.6

study.spin_torque(
    fm.SlonczewskiSTT(
        id="cpp",
        target=fm.RegionRef("free"),
        current_density=(0.0, 0.0, j0),
        stack_normal=(0.0, 0.0, 1.0),
        spin_polarization=(0.0, 0.0, -1.0),
        degree=0.4,
        lambda_asymmetry=2.0,
        epsilon_prime=0.0,
        free_layer_thickness_m=THICKNESS,
    )
)
study.build_domain_mesh()

# %% Solve for one periodic state with all spatial degrees of freedom free.
study.stages.add_nonlinear_auto_oscillator(
    stage_id="cpp_demag",
    current_density_a_per_m2=j0,
    seed_angle_rad=math.radians(31.0),
    frequency_seed_rad_s=0.98 * GAMMA * (H_BIAS + SEED_H_K * u0),
    harmonics=9,
    phase_samples=37,
    validation_samples=75,
    output_phase_count=32,
    llg_residual_rtol=1.0e-8,
    power_balance_rtol=1.0e-10,
)

# %% Perturb the accepted LLGS orbit at the current of each point.
study.stages.add_floquet_stability(
    stage_id="dc_stability",
    orbit_stage_id="cpp_demag",
    arc_step_selector="all",
    hill_harmonics=9,
    num_exponents=8,
)
