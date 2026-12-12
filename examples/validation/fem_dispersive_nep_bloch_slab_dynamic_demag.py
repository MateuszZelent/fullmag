"""Passive FEM P1 magnetoelastic NEP with signed-k dynamic airbox demag.

A uniform hexagonal slab is periodic in x/y, finite in z, and surrounded by a
small shared-domain airbox with certified Dirichlet Gamma_out faces. The same
SHA-pinned, provided zero displacement is consumed by Gamma and +/-k NEP
stages. The checker uses the exact finite-Dirichlet-cap mean-field factors and
an independent Green-function quadrature, then checks the damped hybrid roots.

Run with the managed FEM CPU route after periodic NEP demagnetization is
available:
    FULLMAG_FEM_EXECUTION=cpu fullmag examples/validation/fem_dispersive_nep_bloch_slab_dynamic_demag.py --headless

Qualification remains NOT VERIFIED until the companion checker passes against
the published artifacts from this exact source and runtime.
"""

import hashlib
import json
import math
import os
import tempfile

import fullmag as fm


MU0 = 4.0e-7 * math.pi
GAMMA0_M_PER_A_S = 2.211e5
MS_A_PER_M = 140.0e3
AEX_J_PER_M = 3.7e-12
B1_PA = 0.348e6
C11_PA = 200.0e9
RHO_KG_PER_M3 = 5170.0
ALPHA = 1.0e-3
ETA_M_PER_S = 2.0e7
WIDTH_M = 45.0e-9
THICKNESS_M = 16.0e-9
AIR_CAP_M = 16.0e-9
AIR_HALF_EXTENT_M = 0.5 * THICKNESS_M + AIR_CAP_M
SUPERCELL_CELLS = 18
KX_RAD_PER_M = 2.0 * math.pi / (SUPERCELL_CELLS * WIDTH_M)

# Finite-Dirichlet-cap mean-field demagnetizing factors for a film occupying
# |z| <= d inside the outer Dirichlet planes |z| = L.
d = 0.5 * THICKNESS_M
L = AIR_HALF_EXTENT_M
p = abs(KX_RAD_PER_M)
_pd = p * d
sinh_ratio = math.sinh(_pd) / _pd
N_X = 1.0 - sinh_ratio / (
    math.cosh(_pd) + math.sinh(_pd) * math.tanh(p * (L - d))
)
N_Z = sinh_ratio / (
    math.cosh(_pd) + math.sinh(_pd) / math.tanh(p * (L - d))
)
N_Z_GAMMA = (L - d) / L
HEXCHANGE_A_PER_M = 2.0 * AEX_J_PER_M * KX_RAD_PER_M**2 / (MU0 * MS_A_PER_M)
OMEGA_PHONON_RAD_PER_S = math.sqrt(C11_PA / RHO_KG_PER_M3) * KX_RAD_PER_M
H_TARGET_A_PER_M = OMEGA_PHONON_RAD_PER_S / GAMMA0_M_PER_A_S
H_SUM_A_PER_M = 0.5 * (
    -(MS_A_PER_M * (0.5 * N_X + N_Z))
    + math.sqrt(
        (MS_A_PER_M * (0.5 * N_X - N_Z)) ** 2
        + 4.0 * H_TARGET_A_PER_M**2
    )
)
H0_A_PER_M = H_SUM_A_PER_M - HEXCHANGE_A_PER_M
BIAS_T = MU0 * H0_A_PER_M
OMEGA_M_RAD_PER_S = GAMMA0_M_PER_A_S * math.sqrt(
    (H0_A_PER_M + HEXCHANGE_A_PER_M + 0.5 * MS_A_PER_M * N_X)
    * (H0_A_PER_M + HEXCHANGE_A_PER_M + MS_A_PER_M * N_Z)
)
assert math.isclose(N_X, 0.008866632837511101, rel_tol=2e-14)
assert math.isclose(N_Z, 0.6649608187864287, rel_tol=2e-14)
assert math.isclose(BIAS_T, 0.21823622907004308, rel_tol=1e-12)
assert math.isclose(
    OMEGA_M_RAD_PER_S / (2.0 * math.pi),
    OMEGA_PHONON_RAD_PER_S / (2.0 * math.pi),
    rel_tol=2e-14,
)

study = fm.study("fem_dispersive_nep_bloch_slab_dynamic_demag")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
study.interactive(False)
study.solver(gamma=GAMMA0_M_PER_A_S)
study.pbc(x=True, y=True, demag="periodic_airbox_k0")
study.objects.mesh.defaults(
    maximum_element_size=8.0e-9,
    order=1,
    periodic_pair_ids=["x_faces", "y_faces"],
)
study.universe(
    mode="manual",
    size=(WIDTH_M, WIDTH_M, 2.0 * AIR_HALF_EXTENT_M),
    center=(0.0, 0.0, 0.0),
    padding=(0.0, 0.0, 0.0),
)
study.universe.mesh(maximum_element_size=8.0e-9)

slab = study.geometry(
    fm.Box(WIDTH_M, WIDTH_M, THICKNESS_M),
    name="elastic-slab",
    object_id="elastic-slab",
)
slab.mesh(maximum_element_size=8.0e-9, order=1)
slab.Ms = MS_A_PER_M
slab.Aex = AEX_J_PER_M
slab.alpha = ALPHA
slab.m = fm.texture.uniform(1.0 / math.sqrt(2.0), 1.0 / math.sqrt(2.0), 0.0)
damping = fm.MassProportionalDamping(eta_m_per_s=ETA_M_PER_S)
slab.elasticity = fm.Elasticity(
    symmetry="hexagonal",
    C11=C11_PA,
    C12=0.0,
    C13=0.0,
    C33=C11_PA,
    C44=80.0e9,
    rho=RHO_KG_PER_M3,
    damping=damping,
)
slab.magnetoelastic = fm.MagnetoelasticCoupling(
    kind="hexagonal",
    B1=B1_PA,
    B2=0.0,
    B3=0.0,
    B4=0.0,
    include_rotation=False,
    anisotropy_reference="clamped",
)
slab.mechanical_bc.periodic(pair_id="x_faces")
slab.mechanical_bc.periodic(pair_id="y_faces")
slab.mechanical_bc.traction_free(faces=("z-", "z+"))

# Static in-plane uniform magnetization has zero magnetic charge. Its uniform
# in-plane magnetoelastic stress is divergence-free on the periodic cell, so
# u0=0 is an exact provided mechanical equilibrium for this setup.
study.demag(model="airbox", variant="dirichlet")
study.exchange()
study.fem_demag_solver(
    solver="CG",
    preconditioner="AMG",
    rtol=1.0e-12,
    max_iterations=1000,
)
study.b_ext(BIAS_T / math.sqrt(2.0), BIAS_T / math.sqrt(2.0), 0.0)
study.build_domain_mesh()

# Pin 3N zero displacement values to the exact realized parent mesh and reuse
# one immutable identity for all signed-k stages.
domain_mesh = study.to_ir()["geometry_assets"]["fem_domain_mesh_asset"]["mesh"]
parent_node_count = len(domain_mesh["nodes"])
u0_document = {
    "observable": "u",
    "location": "node",
    "component_count": 3,
    "component_order": "xyz",
    "values": [0.0] * (3 * parent_node_count),
}
u0_bytes = json.dumps(u0_document, separators=(",", ":"), allow_nan=False).encode("ascii")
u0_fd, u0_name = tempfile.mkstemp(prefix="fullmag-nep-demag-u0-", suffix=".json")
with os.fdopen(u0_fd, "wb") as u0_file:
    u0_file.write(u0_bytes)
    u0_file.flush()
    os.fsync(u0_file.fileno())
equilibrium_mechanics = fm.EquilibriumMechanicalState(
    u0_tensor_id=u0_name,
    elastic_residual_norm=0.0,
    u0_sha256=hashlib.sha256(u0_bytes).hexdigest(),
)

study.runtime_metadata(
    "periodic_nep_bloch_dynamic_demag_oracle",
    {
        "qualification": "NOT VERIFIED",
        "demag_model": "airbox_dirichlet",
        "static_k_rad_per_m": [0.0, 0.0, 0.0],
        "dynamic_k_grid_rad_per_m": [
            [0.0, 0.0, 0.0],
            [+KX_RAD_PER_M, 0.0, 0.0],
            [-KX_RAD_PER_M, 0.0, 0.0],
        ],
        "periodic_axes": ["x", "y"],
        "periodic_pair_ids": ["x_faces", "y_faces"],
        "airbox_outer_boundary": "certified_Gamma_out_dirichlet",
        "airbox_half_extent_z_m": AIR_HALF_EXTENT_M,
        "film_half_thickness_m": d,
        "mean_field_factors_at_abs_k": {"N_x": N_X, "N_z": N_Z},
        "gamma_mean_field_factor_N_z": N_Z_GAMMA,
        "expected_uncoupled_magnon_frequency_hz": OMEGA_M_RAD_PER_S / (2.0 * math.pi),
        "independent_oracle": "check_fem_periodic_demag_nep_oracle.py",
    },
)

for stage_id, k_vector in (
    ("slab_demag_gamma", (0.0, 0.0, 0.0)),
    ("slab_demag_plus_k", (+KX_RAD_PER_M, 0.0, 0.0)),
    ("slab_demag_minus_k", (-KX_RAD_PER_M, 0.0, 0.0)),
):
    study.stages.add_dispersive_nep(
        stage_id=stage_id,
        equilibrium_source="provided",
        equilibrium_mechanics=equilibrium_mechanics,
        engine="slepc_real_eps_rational",
        provider="finite_elastic_slab",
        frequency_min_hz=6.0e9,
        frequency_max_hz=8.5e9,
        max_candidates=24,
        k_vector=k_vector,
        backward_error_tol=1.0e-8,
        min_magnetic_participation=1.0e-8,
    )
