# %% [markdown]
# CoFeB 2300 x 700 x 1.7 nm Finite-Layer Qualification Study (Audit Stage 6/6)
#
# Parameterized via environment variables for convergence & linearity sweeps:
# - COFEB_MESH_H_NM: in-plane target mesh size in nm (14, 10, or 7; default 14)
# - COFEB_Z_LAYERS: thickness element layers (1 or 2; default 1)
# - COFEB_DEVICE: "gpu" or "cpu" (default "gpu")
# - COFEB_SPOT_POSITION: "interior" or "edge" (default "interior")
# - COFEB_RF_SCALE: 1.0 or 0.5 for h_0 vs h_0/2 linearity check (default 1.0)
# - COFEB_AIRBOX_SCALE: airbox outer-dimension multiplier >= 1.0 (default 1.0)
# - COFEB_MODE_COUNT: requested eigenmode cap in window (default 64)
# - COFEB_INCLUDE_RF_STAGE: "1" to append localized Gaussian RF FrequencyResponse stage (default "0" for closed-loop relax+eigenmodes pipeline)
# - COFEB_BUILD_MESH: "1" (default) to realize shared-domain mesh eagerly, "0" to defer

# %% Imports and parameters
import math
import os

import fullmag as fm

MU0 = 4.0e-7 * math.pi
LX_M = 2300.0e-9
LY_M = 700.0e-9
LZ_M = 1.7e-9
MS_A_PER_M = 521_000.0
AEX_J_PER_M = 15.0e-12
KU1_J_PER_M3 = 161_950.0
ALPHA = 0.01
B_EXT_T = 25.0e-3
ANGLE_DEG = 88.0
ANGLE_RAD = math.radians(ANGLE_DEG)
GAMMA_FULLMAG = 1.7595e11 * MU0

MESH_H_NM = float(os.environ.get("COFEB_MESH_H_NM", "14"))
Z_LAYERS = int(os.environ.get("COFEB_Z_LAYERS", "1"))
DEVICE = os.environ.get("COFEB_DEVICE", "gpu").strip().lower()
SPOT_POSITION = os.environ.get("COFEB_SPOT_POSITION", "interior").strip().lower()
RF_SCALE = float(os.environ.get("COFEB_RF_SCALE", "1.0"))
AIRBOX_SCALE = float(os.environ.get("COFEB_AIRBOX_SCALE", "1.0"))
MODE_COUNT = int(os.environ.get("COFEB_MODE_COUNT", "64"))
INCLUDE_RF_STAGE = os.environ.get("COFEB_INCLUDE_RF_STAGE", "0").strip().lower() in ("1", "true", "yes")
BUILD_MESH = os.environ.get("COFEB_BUILD_MESH", "1").strip().lower() not in ("0", "false", "no")

if MESH_H_NM not in (14.0, 10.0, 7.0):
    raise ValueError(f"COFEB_MESH_H_NM must be one of 14, 10, 7; got {MESH_H_NM}")
if Z_LAYERS not in (1, 2):
    raise ValueError(f"COFEB_Z_LAYERS must be 1 or 2; got {Z_LAYERS}")
if DEVICE not in ("cpu", "gpu"):
    raise ValueError(f"COFEB_DEVICE must be 'cpu' or 'gpu'; got {DEVICE!r}")
if SPOT_POSITION not in ("interior", "edge"):
    raise ValueError(f"COFEB_SPOT_POSITION must be 'interior' or 'edge'; got {SPOT_POSITION!r}")
if RF_SCALE <= 0.0 or not math.isfinite(RF_SCALE):
    raise ValueError(f"COFEB_RF_SCALE must be positive and finite; got {RF_SCALE}")
if AIRBOX_SCALE < 1.0 or not math.isfinite(AIRBOX_SCALE):
    raise ValueError(f"COFEB_AIRBOX_SCALE must be >= 1.0 and finite; got {AIRBOX_SCALE}")

# %% Study, geometry, material, and open-airbox mesh
study = fm.study(f"cofeb_2300x700_h{int(MESH_H_NM)}nm_z{Z_LAYERS}_{DEVICE}_{SPOT_POSITION}")
study.engine("fem")
study.device(DEVICE, precision="double")
study.mode("strict")

study.universe(
    mode="manual",
    size=(4.6e-6 * AIRBOX_SCALE, 2.4e-6 * AIRBOX_SCALE, 1.6e-6 * AIRBOX_SCALE),
    center=(0.0, 0.0, 0.0),
    padding=(0.0, 0.0, 0.0),
)
study.universe.mesh(
    maximum_element_size=float(os.environ.get("COFEB_AIRBOX_HMAX_NM", "450")) * 1.0e-9,
    growth_rate=float(os.environ.get("COFEB_AIRBOX_GROWTH", "2.2")),
    grading="geometric",
)

film = study.geometry(
    fm.Box(size=(LX_M, LY_M, LZ_M), name="cofeb_film"),
    name="cofeb_film",
)
film.Ms = MS_A_PER_M
film.Aex = AEX_J_PER_M
film.alpha = ALPHA
film.Ku1 = KU1_J_PER_M3
film.anisU = (0.0, 0.0, 1.0)
film.m = fm.init.UniformMagnetization((math.cos(ANGLE_RAD), math.sin(ANGLE_RAD), 0.0))

h_m = MESH_H_NM * 1.0e-9
film.mesh.thin_film(
    minimum_element_size=h_m,
    maximum_element_size=h_m,
    interface_maximum_element_size=h_m,
    layers=Z_LAYERS,
    order=1,
    topology="tetrahedral",
)

study.b_ext(B_EXT_T * math.cos(ANGLE_RAD), B_EXT_T * math.sin(ANGLE_RAD), 0.0)
study.exchange()
study.demag(realization="poisson_robin", robin_beta_mode="local_dipole")
study.fem_demag_solver(solver="CG", preconditioner="AMG", rtol=1.0e-12, max_iterations=1000)
study.solver(gamma=GAMMA_FULLMAG)
if BUILD_MESH:
    study.build_domain_mesh()

# %% Modal Fourier v2 projection & full-field retention
study.save(
    "spectrum",
    fourier_projection=fm.FourierProjection.line(
        direction=(1.0, 0.0, 0.0),
        k_min=-40.0e6,
        k_max=40.0e6,
        count=161,
        components=("x", "y", "z"),
        include_complex_amplitudes=True,
        observable="delta_m",
        normalization="v2_volume_weighted_mean",
        window="uniform",
    ),
)
study.save("mode", all_modes=True)

# %% Stage 1: Certified equilibrium relaxation (shared P2 Poisson airbox)
study.stages.add_relax(
    stage_id="relax",
    algorithm="projected_gradient_bb",
    max_steps=5000,
    tolT=1.0e-6,
)

# %% Stage 2: Finite-sample open_airbox_k0 P1/P2 eigenmodes
study.stages.add_eigenmodes(
    stage_id="finite-modes",
    count=MODE_COUNT,
    target="frequency_window",
    frequency_min=0.25e9,
    frequency_max=3.25e9,
    operator="full_2x2",
    include_demag=True,
    equilibrium_source="relax",
    normalization="unit_l2",
    damping_policy="ignore",
    k_vector=(0.0, 0.0, 0.0),
    bc="free",
    magnetostatic_bc="open_airbox_k0",
)

# %% Stage 3 (opt-in): Localized Gaussian RF spot (interior vs edge; h_0 vs h_0/2 linearity)
# Place the edge spot ~1*sigma (50 nm) inside the corner so edge-localized modes and
# boundary reflections are strongly excited rather than buried 3.5*sigma from the edge.
SPOT_SIGMA_M = 50.0e-9
spot_center_m = (
    (0.0, 0.0, 0.0)
    if SPOT_POSITION == "interior"
    else (0.5 * LX_M - SPOT_SIGMA_M, 0.5 * LY_M - SPOT_SIGMA_M, 0.0)
)
spot_profile = fm.SpatialRfProfile.gaussian_spot(
    center_m=spot_center_m,
    sigma_m=SPOT_SIGMA_M,
    k_src_rad_per_m=(0.0, 0.0, 0.0),
)
if INCLUDE_RF_STAGE:
    study.stages.add_frequency_response(
        frequencies_hz=[0.96e9, 1.20e9, 1.60e9, 2.20e9],
        excitation_field_t=(0.0, 0.0, 1.0e-5 * RF_SCALE),
        excitation_spatial_profile=spot_profile,
        include_demag=True,
        equilibrium_source="relax",
        damping_policy="include",
        bc="free",
        magnetostatic_bc="open",
    )
