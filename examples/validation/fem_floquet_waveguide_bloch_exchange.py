"""Independent exchange-dispersion oracle for spatial Floquet sectors of a TW orbit.

This compact 2.5D FEM CPU case reuses the conservative WaveguideOrbit carrier
and checks its fixed-Q Hill spectra against the closed-form exchange result.
The Bloch vector is axial z, in rad/m; the carrier has k0 != 0, so its h-th
sideband is Q + h*k0. Do not compare a nonzero-Q result with a same-Q temporal
Floquet replica.

Expected independent continuum result for the uniform cross-section mode:
    D_omega = 2*gamma0*Aex/(mu0*Ms)                         [m^2/s]
    omega_p = gamma0*B0/mu0 + D_omega*k0^2*cos(theta)        [rad/s]
    sigma = D_omega*abs(Q)*sqrt((sin(theta)*k0)^2 - Q^2)     [1/s]
    drift = 2*D_omega*cos(theta)*k0*Q                         [1/s]
    mu_+(Q) = +sigma + i*drift; mu_-(Q) = -sigma + i*drift
    rho = exp(2*pi*mu/omega_p)
At Q=0 the autonomous phase mode has mu=0 and rho=1. The P1 section is one
triangle, so the uniform transverse mode is exactly represented. For |Q|=2e7 rad/m two different sidebands grow and one raw exponent lies outside the principal Floquet interval. The analytic
values below are independently recomputed by check_fem_bloch_oracles.py.

Run with the managed FEM CPU route after the fixed-Q TW Bloch runner is present:
    FULLMAG_FEM_EXECUTION=cpu fullmag examples/validation/fem_floquet_waveguide_bloch_exchange.py --headless
"""

import math

import fullmag as fm

# SI parameters copied from the conservative exchange waveguide benchmark.
MU0 = 4.0e-7 * math.pi
GAMMA0_M_PER_A_S = 2.211e5
WIDTH_M = 20.0e-9
MS_A_PER_M = 800.0e3
AEX_J_PER_M = 13.0e-12
BIAS_T = 0.018
THETA_RAD = 0.8
K0_RAD_PER_M = -5.0e7
Q_RAD_PER_M = 1.0e7
Q_GRID_RAD_PER_M = (
    (0.0, 0.0, 0.0),
    (0.0, 0.0, +Q_RAD_PER_M),
    (0.0, 0.0, -Q_RAD_PER_M),
    (0.0, 0.0, +2.0 * Q_RAD_PER_M),
    (0.0, 0.0, -2.0 * Q_RAD_PER_M),
)

D_OMEGA_M2_PER_S = 2.0 * GAMMA0_M_PER_A_S * AEX_J_PER_M / (MU0 * MS_A_PER_M)
OMEGA_P_RAD_PER_S = (
    GAMMA0_M_PER_A_S * BIAS_T / MU0
    + D_OMEGA_M2_PER_S * K0_RAD_PER_M**2 * math.cos(THETA_RAD)
)
SIGMA_PER_S = D_OMEGA_M2_PER_S * abs(Q_RAD_PER_M) * math.sqrt(
    (math.sin(THETA_RAD) * K0_RAD_PER_M) ** 2 - Q_RAD_PER_M**2
)
DRIFT_PER_S = (
    2.0 * D_OMEGA_M2_PER_S * math.cos(THETA_RAD) * K0_RAD_PER_M * Q_RAD_PER_M
)
assert math.isclose(D_OMEGA_M2_PER_S, 5.718238161612935e-6, rel_tol=2e-15)
assert math.isclose(OMEGA_P_RAD_PER_S, 1.3126861444687456e10, rel_tol=2e-15)
assert math.isclose(SIGMA_PER_S, 1.969681480317028e9, rel_tol=2e-15)
assert math.isclose(DRIFT_PER_S, -3.983934892840732e9, rel_tol=2e-15)

# %% Build the conservative 2A traveling-wave orbit on one P1 triangle.
study = fm.study("fem_floquet_waveguide_bloch_exchange")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
study.demag(enabled=False)
study.b_ext(0.0, 0.0, BIAS_T)
study.solver(gamma=GAMMA0_M_PER_A_S)

section_nodes_m = ((0.0, 0.0), (WIDTH_M, 0.0), (0.0, WIDTH_M))
core = study.geometry(
    fm.PolygonPrism(vertices_xy=section_nodes_m, thickness=WIDTH_M),
    name="core",
    object_id="waveguide-core",
)
core.Ms = MS_A_PER_M
core.Aex = AEX_J_PER_M
core.alpha = 0.0
core.m = fm.texture.uniform(0.0, 0.0, 1.0)

boundary = [
    {"triangle_index": 0, "local_edge_index": edge}
    for edge in range(3)
]
section = {
    "schema": "fullmag.waveguide-cross-section-mesh.v1",
    "nodes_uv_m": section_nodes_m,
    "triangles": [{"nodes": [0, 1, 2], "region_id": "core"}],
    "edges": [
        {"nodes": [0, 1], "incidences": [boundary[0]]},
        {"nodes": [0, 2], "incidences": [boundary[2]]},
        {"nodes": [1, 2], "incidences": [boundary[1]]},
    ],
    "regions": [
        {
            "kind": "magnetic",
            "region_id": "core",
            "object_id": "waveguide-core",
            "material_id": "mat_core",
        }
    ],
    "boundary_components": [
        {
            "boundary_component_id": "boundary-core-outer",
            "region_id": "core",
            "loop_kind": "outer",
            "half_edges": boundary,
        }
    ],
}
frame = {
    "origin_m": [0.0, 0.0, 0.0],
    "e_u": [1.0, 0.0, 0.0],
    "e_v": [0.0, 1.0, 0.0],
    "axis_unit": [0.0, 0.0, 1.0],
}

# The exact carrier frequency and action are for a finite-angle exchange cone.
frequency_seed_rad_s = 0.95 * OMEGA_P_RAD_PER_S
action_target_j_s_per_m = (
    MU0 * MS_A_PER_M / GAMMA0_M_PER_A_S
    * WIDTH_M**2 / 2.0
    * (1.0 - math.cos(THETA_RAD))
)
study.stages.add_nonlinear_dispersion(
    stage_id="exchange_orbit",
    seed_angle_rad=THETA_RAD,
    frequency_seed_rad_s=frequency_seed_rad_s,
    harmonics=3,
    output_phase_count=24,
    waveguide=fm.WaveguideOrbit(
        frame=frame,
        cross_section_mesh=section,
        k_vector_rad_per_m=(0.0, 0.0, K0_RAD_PER_M),
        reference_m_xyz=((0.0, 0.0, 1.0),) * len(section_nodes_m),
        action_target_j_s_per_m=action_target_j_s_per_m,
    ),
)

# Analyze Gamma and both signed real Bloch sectors in the same fixed-Q stage.
study.stages.add_floquet_stability(
    stage_id="exchange_orbit_bloch_stability",
    orbit_stage_id="exchange_orbit",
    modulation_q_grid=Q_GRID_RAD_PER_M,
    hill_harmonics=3,
    num_exponents=2,
    goldstone_multiplier_tol=1.0e-6,
)
