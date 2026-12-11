"""Finite-thickness FEM CPU Bloch slab with an independent analytic oracle.

The homogeneous hexagonal slab is periodic in x/y and finite, traction-free in
z. It uses nonzero B1hex magnetoelastic coupling with B2hex=B3hex=B4hex=0 and
the material axes coincide with the global axes. The bias and equilibrium
magnetization point along (1,1,0)/sqrt(2). The canonical hexagonal energy has
no epsilon_zz term for this law, so u0=0 is an exact static elastic equilibrium.
Its uniform static stress is in-plane and has zero divergence. For k along x,
the tangent q1=(1,-1,0)/sqrt(2) couples to longitudinal ux; q2=z has no linear
magnetoelastic stress. With C12=C13=0, ux uniform in z has no sigma_xz or
sigma_zz on either free z face. The coupled continuum block is therefore an
independent finite-thickness slab oracle; the P1 result is compared within the
declared mesh-discretization tolerance.

The independent 2x2 oscillator determinant is
  (omega_m^2 - omega^2) (omega_p^2 - omega^2) - C = 0,
  omega_m = gamma0 * (H0 + 2*Aex*k^2/(mu0*Ms)),
  omega_p = sqrt(C11/rho) * abs(k),
  C = omega_m * gamma0 * B1^2 * k^2/(mu0*Ms*rho).
Its two undamped positive roots at the crossing are 7.663383939 and
7.693879944 GHz. With the
specified Gilbert and mass-proportional elastic damping, the exact damped
quartic shifts the hybrid roots to 7.663686859 and 7.693569181 GHz, with
Im(omega) approximately 2.907908e7 and 2.916724e7 s^-1 under exp(+i*omega*t).
At Gamma, the analytic macrospin root is gamma0*H0*(1+i*alpha)/(1+alpha^2),
with frequency 7.589585091 GHz. Both signed Bloch sectors have the same
positive-frequency spectrum because this reciprocal, DMI-free plane-wave
pencil depends on k^2.

Run with the managed FEM CPU route after periodic DispersiveNep is available:
    FULLMAG_FEM_EXECUTION=cpu fullmag examples/validation/fem_dispersive_nep_bloch_slab.py --headless
The three NEP stages consume one byte-identical, SHA-pinned provided Gamma
equilibrium displacement generated from the realized parent mesh. The helper
check_fem_bloch_oracles.py independently checks the Gamma root, both damped
coupled roots, signed-sector equality, and each published Schur/acoustic/pole
certificate.
"""

import hashlib
import json
import math
import os
import tempfile

import fullmag as fm

# SI material and cell parameters for the independent uniform-through-z mode.
MU0 = 4.0e-7 * math.pi
GAMMA0_M_PER_A_S = 2.211e5
MS_A_PER_M = 140.0e3
AEX_J_PER_M = 3.7e-12
B1_PA = 0.348e6
B2_PA = 0.0
C11_PA = 200.0e9
C12_PA = 0.0
C44_PA = 80.0e9
RHO_KG_PER_M3 = 5170.0
ALPHA = 1.0e-3
ETA_M_PER_S = 2.0e7
WIDTH_M = 45.0e-9
THICKNESS_M = 16.0e-9
SUPERCELL_CELLS = 18
KX_RAD_PER_M = 2.0 * math.pi / (SUPERCELL_CELLS * WIDTH_M)
LONGITUDINAL_SPEED_M_PER_S = math.sqrt(C11_PA / RHO_KG_PER_M3)
OMEGA_PHONON_RAD_PER_S = LONGITUDINAL_SPEED_M_PER_S * KX_RAD_PER_M
D_OMEGA_M2_PER_S = 2.0 * GAMMA0_M_PER_A_S * AEX_J_PER_M / (MU0 * MS_A_PER_M)
OMEGA_EXCHANGE_RAD_PER_S = D_OMEGA_M2_PER_S * KX_RAD_PER_M**2
H0_A_PER_M = (
    OMEGA_PHONON_RAD_PER_S - OMEGA_EXCHANGE_RAD_PER_S
) / GAMMA0_M_PER_A_S
BIAS_T = MU0 * H0_A_PER_M
OMEGA_M_RAD_PER_S = GAMMA0_M_PER_A_S * H0_A_PER_M + OMEGA_EXCHANGE_RAD_PER_S
COUPLING_OMEGA4_PER_S4 = (
    OMEGA_M_RAD_PER_S
    * GAMMA0_M_PER_A_S
    * B1_PA**2
    * KX_RAD_PER_M**2
    / (MU0 * MS_A_PER_M * RHO_KG_PER_M3)
)
ROOT_CENTER_SQUARED = 0.5 * (
    OMEGA_M_RAD_PER_S**2 + OMEGA_PHONON_RAD_PER_S**2
)
ROOT_SPLIT_SQUARED = math.sqrt(
    0.25 * (OMEGA_M_RAD_PER_S**2 - OMEGA_PHONON_RAD_PER_S**2) ** 2
    + COUPLING_OMEGA4_PER_S4
)
OMEGA_UNDAMPED_RAD_PER_S = (
    math.sqrt(ROOT_CENTER_SQUARED - ROOT_SPLIT_SQUARED),
    math.sqrt(ROOT_CENTER_SQUARED + ROOT_SPLIT_SQUARED),
)
assert math.isclose(BIAS_T, 0.2710310354445035, rel_tol=2e-15)
assert math.isclose(KX_RAD_PER_M, 7.757018897752576e6, rel_tol=2e-15)
assert math.isclose(
    OMEGA_UNDAMPED_RAD_PER_S[0] / (2.0 * math.pi),
    7.663383939361128e9,
    rel_tol=2e-14,
)
assert math.isclose(
    OMEGA_UNDAMPED_RAD_PER_S[1] / (2.0 * math.pi),
    7.693879943882676e9,
    rel_tol=2e-14,
)

# %% Assemble a small homogeneous cell with a finite, free top/bottom thickness.
study = fm.study("fem_dispersive_nep_bloch_slab")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
study.disable_demag()
study.exchange()
study.solver(gamma=GAMMA0_M_PER_A_S)
study.universe(
    mode="manual",
    # Keep the lateral period exact. The extra space in z belongs to the
    # mesh domain and carries neither magnetic nor elastic material.
    size=(WIDTH_M, WIDTH_M, THICKNESS_M + 16.0e-9),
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
    C12=C12_PA,
    C13=0.0,
    C33=C11_PA,
    C44=C44_PA,
    rho=RHO_KG_PER_M3,
    damping=damping,
)
slab.magnetoelastic = fm.MagnetoelasticCoupling(
    kind="hexagonal",
    B1=B1_PA,
    B2=B2_PA,
    B3=0.0,
    B4=0.0,
    include_rotation=False,
    anisotropy_reference="clamped",
)
# The explicit x/y mechanical pairs must match the study's magnetic seams.
study.pbc(x=True, y=True)
slab.mechanical_bc.periodic(pair_id="x_faces")
slab.mechanical_bc.periodic(pair_id="y_faces")
slab.mechanical_bc.traction_free(faces=("z-", "z+"))
study.build_domain_mesh()
study.b_ext(BIAS_T / math.sqrt(2.0), BIAS_T / math.sqrt(2.0), 0.0)

# %% Pin a provided exact Gamma displacement to the realized parent mesh.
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
u0_fd, u0_name = tempfile.mkstemp(prefix="fullmag-nep-bloch-u0-", suffix=".json")
with os.fdopen(u0_fd, "wb") as u0_file:
    u0_file.write(u0_bytes)
    u0_file.flush()
    os.fsync(u0_file.fileno())
equilibrium_mechanics = fm.EquilibriumMechanicalState(
    u0_tensor_id=u0_name,
    elastic_residual_norm=0.0,
    u0_sha256=hashlib.sha256(u0_bytes).hexdigest(),
)

study.stages.add_dispersive_nep(
    stage_id="slab_nep_gamma",
    equilibrium_source="provided",
    equilibrium_mechanics=equilibrium_mechanics,
    engine="slepc_real_eps_rational",
    provider="finite_elastic_slab",
    frequency_min_hz=6.5e9,
    frequency_max_hz=8.5e9,
    max_candidates=24,
    k_vector=(0.0, 0.0, 0.0),
    backward_error_tol=1.0e-8,
    min_magnetic_participation=1.0e-8,
)
study.stages.add_dispersive_nep(
    stage_id="slab_nep_plus_k",
    equilibrium_source="provided",
    equilibrium_mechanics=equilibrium_mechanics,
    engine="slepc_real_eps_rational",
    provider="finite_elastic_slab",
    frequency_min_hz=6.5e9,
    frequency_max_hz=8.5e9,
    max_candidates=24,
    k_vector=(+KX_RAD_PER_M, 0.0, 0.0),
    backward_error_tol=1.0e-8,
    min_magnetic_participation=1.0e-8,
)
study.stages.add_dispersive_nep(
    stage_id="slab_nep_minus_k",
    equilibrium_source="provided",
    equilibrium_mechanics=equilibrium_mechanics,
    engine="slepc_real_eps_rational",
    provider="finite_elastic_slab",
    frequency_min_hz=6.5e9,
    frequency_max_hz=8.5e9,
    max_candidates=24,
    k_vector=(-KX_RAD_PER_M, 0.0, 0.0),
    backward_error_tol=1.0e-8,
    min_magnetic_participation=1.0e-8,
)
