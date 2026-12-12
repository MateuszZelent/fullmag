"""Managed FEM CPU regression for driven Bloch–Floquet with a Dirichlet airbox."""

# %% Source cell and magnetic interactions
import math

import fullmag as fm

cell_length = 40e-9
magnetic_width = 8e-9
halo = 8e-9
element_size = 14e-9
q = math.pi / (2 * cell_length)

study = fm.study("fem_forced_2b_bloch_demag")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
study.interactive(False)
study.universe(
    mode="manual",
    size=(cell_length, magnetic_width + 2 * halo, magnetic_width + 2 * halo),
    center=(0.0, 0.0, 0.0),
    padding=(0.0, 0.0, 0.0),
)
study.universe.mesh(maximum_element_size=element_size)
study.pbc(x=True, demag="periodic_airbox_k0")
study.objects.mesh.defaults(maximum_element_size=element_size, order=1, periodic_pair_ids=["x_faces"])
body = study.geometry(
    fm.Box(cell_length, magnetic_width, magnetic_width),
    name="periodic forced cell",
    object_id="periodic-forced-cell",
)
body.mesh(maximum_element_size=element_size, order=1)
body.Ms = 140.0e3
body.Aex = 3.7e-12
body.alpha = 0.024
body.m = fm.init.UniformMagnetization((0.0, 0.0, 1.0))
study.solver(gamma=2.211e5)
study.b_ext(0.0, 0.0, 0.32)
study.exchange()
study.demag(model="airbox", variant="dirichlet")
study.fem_demag_solver(solver="CG", preconditioner="AMG", rtol=1e-12, max_iterations=1000)
study.build_domain_mesh()

# %% A forced orbit and its signed-Q perturbations
study.stages.add_nonlinear_frequency_response(
    stage_id="frc",
    frequency_start_hz=14.0e9,
    frequency_stop_hz=13.9e9,
    excitation_field_a_per_m=(1.0e3, 0.0, 0.0),
    excitation_quadrature_field_a_per_m=(0.0, 1.0e3, 0.0),
    continuation=fm.PalcContinuationPolicy(
        initial_arc_step=0.002, min_arc_step=1.0e-5, max_arc_step=0.005,
        max_steps=64, newton_rtol=1.0e-10, max_newton_iterations=20,
    ),
    harmonics=3,
    phase_samples=17,
    validation_samples=35,
    output_phase_count=32,
    llg_residual_rtol=1e-8,
)
study.stages.add_floquet_stability(
    stage_id="signed_q_stability",
    orbit_stage_id="frc",
    arc_step_selector="last",
    modulation_q_grid=((0.0, 0.0, 0.0), (1e2, 0.0, 0.0), (q, 0.0, 0.0), (-q, 0.0, 0.0)),
    hill_harmonics=3,
    num_exponents=6,
)
