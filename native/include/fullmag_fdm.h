/*
 * fullmag_fdm.h — Concrete C ABI for the Fullmag FDM backend.
 *
 * This header defines the stable interface between the Rust runner and the
 * native CUDA/FDM implementation. It is intentionally non-generic: it speaks
 * FDM grid semantics, not abstract backend patterns.
 *
 * The Rust runner owns:
 *   - output scheduling,
 *   - artifact writing,
 *   - provenance serialization.
 *
 * The native backend owns:
 *   - one-step execution,
 *   - field access,
 *   - per-step diagnostics,
 *   - device metadata.
 *
 * ABI stability rules:
 *   - The ABI exposes explicit f32 and f64 transfer entrypoints.
 *   - Callers that care about avoiding host-side casts should pick the entrypoint
 *     matching the requested execution precision.
 *   - Error codes map cleanly to Rust RunError.
 */

#ifndef FULLMAG_FDM_H
#define FULLMAG_FDM_H

#include <stddef.h>
#include <stdint.h>
#include "fullmag_cuda_wait_mode.h"
#include "fullmag/fdm/transport/gpu_abi_v1.h"
#include "mtj_abi_v1.h"
#include "mtj_tier2_abi_v1.h"

#ifdef __cplusplus
extern "C" {
#endif

/* ── Return codes ── */

#define FULLMAG_FDM_OK            0
#define FULLMAG_FDM_ERR_INVALID  -1
#define FULLMAG_FDM_ERR_CUDA     -2
#define FULLMAG_FDM_ERR_INTERNAL -3
#define FULLMAG_FDM_ERR_INTERRUPTED -4
#define FULLMAG_FDM_ERR_DT_MIN_EXHAUSTED -5
#define FULLMAG_FDM_ERR_ABI -6
#define FULLMAG_FDM_ERR_MTJ_BREAKDOWN -7
#define FULLMAG_FDM_ERR_MTJ_NUMERICAL -8
#define FULLMAG_FDM_ERR_UNSUPPORTED -9

/*
 * Region ids are unbounded uint32 values. Exchange between regions is carried
 * by per-connection face coefficients (fullmag_fdm_plan_desc_v2 tail); the
 * former 256x256 pair table and its region-id limit are retired.
 */

/* Append-only frozen-spin plan extension. Support is advertised separately. */
#define FULLMAG_FDM_FROZEN_SPINS_ABI_V1 1u
#define FULLMAG_FDM_CAPABILITY_FROZEN_SPINS_V1 (UINT64_C(1) << 0)
/* Regional field drives accept HOST_MULTIPLIER terms (descriptor v3). */
#define FULLMAG_FDM_CAPABILITY_HOST_MULTIPLIER_DRIVES_V1 (UINT64_C(1) << 1)
/* Multilayer MTJ FVM charge, MgO Robin barrier, VCMA, STT, Oersted, and circuit DAE v1. */
#define FULLMAG_FDM_CAPABILITY_MTJ_TRANSPORT_CIRCUIT_V1 (UINT64_C(1) << 2)
/* Append-only elastodynamics / coupled magnetoelastic ABI v1. */
#define FULLMAG_FDM_ELASTODYNAMICS_ABI_V1 UINT32_C(1)
#define FULLMAG_FDM_CAPABILITY_ELASTODYNAMICS_V1 (UINT64_C(1) << 3)
/* Append-only coupled 2D/3D piezoelectricity & IDT electrodes ABI v1. */
#define FULLMAG_FDM_PIEZOELECTRIC_ABI_V1 UINT32_C(1)
#define FULLMAG_FDM_CAPABILITY_PIEZOELECTRIC_V1 (UINT64_C(1) << 4)
/* Variable-dz multilayer Tier-2 3D coupled (Phi, mu_s) Valet-Fert + cuDSS v1. */
#define FULLMAG_FDM_CAPABILITY_TIER2_SPIN_TRANSPORT_V1 (UINT64_C(1) << 5)
/* Cellwise FP64 spatial material fields & anisotropy axes (single-grid + multilayer) v1. */
#define FULLMAG_FDM_CAPABILITY_SPATIAL_MATERIAL_FIELDS_V1 (UINT64_C(1) << 6)
/* FP64 curvilinear Bond-Moriya interfacial DMI (uniform non-+z normal or per-cell d_i vector). */
#define FULLMAG_FDM_CAPABILITY_CURVILINEAR_DMI_V1 (UINT64_C(1) << 7)
/* FP64 curvilinear vdW 18-neighbor exchange, zero-Ms paramagnetic masking, and Brillouin-Landau LLB v1. */
#define FULLMAG_FDM_CAPABILITY_VDW_THERMO_LLB_V1 (UINT64_C(1) << 8)
#define FULLMAG_FDM_VDW_THERMO_LLB_ABI_V1 UINT32_C(1)
#define FULLMAG_FDM_SPATIAL_MATERIAL_FIELDS_ABI_V1 UINT32_C(1)
#define FULLMAG_FDM_MULTILAYER_SPATIAL_MATERIAL_FIELDS_ABI_V1 UINT32_C(1)
#define FULLMAG_FDM_MULTILAYER_THERMAL_ABI_V1 UINT32_C(1)
#define FULLMAG_FDM_PLAN_DESC_ABI_V2 UINT32_C(2)
#define FULLMAG_FDM_ROTATED_INTERFACIAL_DMI_ABI_V1 UINT32_C(1)
#define FULLMAG_FDM_ROTATED_INTERFACIAL_DMI_LAYERS_ABI_V1 UINT32_C(1)
#define FULLMAG_FDM_REGIONAL_FIELD_DRIVES_ABI_V1 UINT32_C(1)
#define FULLMAG_FDM_REGIONAL_FIELD_DRIVES_ABI_V2 UINT32_C(2)
#define FULLMAG_FDM_REGIONAL_FIELD_DRIVES_ABI_V3 UINT32_C(3)
/* At most this many HOST_MULTIPLIER drives per backend. */
#define FULLMAG_FDM_MAX_HOST_MULTIPLIER_DRIVES 8u

/* ── Enums ── */

typedef enum {
    FULLMAG_FDM_PRECISION_SINGLE = 1,
    FULLMAG_FDM_PRECISION_DOUBLE = 2,
} fullmag_fdm_precision;

typedef enum {
    FULLMAG_FDM_PLAN_UNIFORM_GRID = 0,
    FULLMAG_FDM_PLAN_MULTILAYER_CONV = 1,
} fullmag_fdm_plan_kind;

typedef enum {
    FULLMAG_FDM_TRANSFER_IDENTITY = 0,
    FULLMAG_FDM_TRANSFER_PUSH_PULL = 1,
    /* Exact same-cell embed/crop with a centered XY native-grid offset. */
    FULLMAG_FDM_TRANSFER_CENTERED_ALIGNED = 2,
} fullmag_fdm_transfer_kind;

typedef enum {
    FULLMAG_FDM_INTEGRATOR_HEUN = 1,
    FULLMAG_FDM_INTEGRATOR_DP45 = 2,
    FULLMAG_FDM_INTEGRATOR_ABM3 = 3,
    FULLMAG_FDM_INTEGRATOR_RK4  = 4,
    FULLMAG_FDM_INTEGRATOR_RK23 = 5,
} fullmag_fdm_integrator;

typedef enum {
    FULLMAG_FDM_OBSERVABLE_M        = 1,
    FULLMAG_FDM_OBSERVABLE_H_EX     = 2,
    FULLMAG_FDM_OBSERVABLE_H_DEMAG  = 3,
    FULLMAG_FDM_OBSERVABLE_H_EXT    = 4,
    FULLMAG_FDM_OBSERVABLE_H_EFF    = 5,
    FULLMAG_FDM_OBSERVABLE_H_OE     = 6,
    FULLMAG_FDM_OBSERVABLE_H_DMI    = 7,
    FULLMAG_FDM_OBSERVABLE_H_ANI    = 8,
    /* Per-cell energy densities [J/m^3]; values are append-only ABI IDs. */
    FULLMAG_FDM_OBSERVABLE_EDEN_EX    = 9,
    FULLMAG_FDM_OBSERVABLE_EDEN_DEMAG = 10,
    FULLMAG_FDM_OBSERVABLE_EDEN_EXT   = 11,
    FULLMAG_FDM_OBSERVABLE_EDEN_DRIVE = 12,
    FULLMAG_FDM_OBSERVABLE_EDEN_ANI   = 13,
    FULLMAG_FDM_OBSERVABLE_EDEN_DMI   = 14,
    FULLMAG_FDM_OBSERVABLE_EDEN_TOTAL = 15,
    FULLMAG_FDM_OBSERVABLE_H_ROTATED_DMI = 16,
    FULLMAG_FDM_OBSERVABLE_EDEN_ROTATED_DMI = 17,
} fullmag_fdm_observable;

typedef enum {
    FULLMAG_FDM_SNAPSHOT_SCALAR_F32 = 1,
    FULLMAG_FDM_SNAPSHOT_SCALAR_F64 = 2,
} fullmag_fdm_snapshot_scalar_type;

typedef enum {
    /* Zero preserves the historical unversioned ABI behavior. */
    FULLMAG_FDM_PRESCRIBED_SOT_LEGACY_V0 = 0,
    FULLMAG_FDM_PRESCRIBED_SOT_V1 = 1,
} fullmag_fdm_prescribed_sot_formula;

typedef enum {
    /* Zero preserves the historical upwind Zhang-Li ABI behavior. */
    FULLMAG_FDM_ZHANG_LI_LEGACY_FULLMAG_V0 = 0,
    /* MuMax3 addzhanglitorque2: central clamped/PBC stencil. */
    FULLMAG_FDM_ZHANG_LI_MUMAX3_CENTRAL_V1 = 1,
} fullmag_fdm_zhang_li_formula;

typedef enum {
    /* Zero preserves the historical hbar/(2e) Slonczewski ABI behavior. */
    FULLMAG_FDM_SLONCZEWSKI_LEGACY_FULLMAG_V0 = 0,
    /* Canonical SI evaluator: signed J_n and hbar/e Omega_J. */
    FULLMAG_FDM_SLONCZEWSKI_FULLMAG_V2 = 1,
} fullmag_fdm_slonczewski_formula;

typedef enum {
    FULLMAG_FDM_BOUNDARY_NONE   = 0,  /* binary active_mask (current) */
    FULLMAG_FDM_BOUNDARY_VOLUME = 1,  /* T0: face-link + φ weighting */
    FULLMAG_FDM_BOUNDARY_FULL   = 2,  /* T1: ECB stencil + H_corr    */
} fullmag_fdm_boundary_correction;

typedef enum {
    /*
     * Retired region-pair table modes, kept for layout stability. Only
     * UNSPECIFIED (zero-initialized callers) and HARMONIC_MEAN are accepted as
     * exchange_pair_default. HARMONIC_MEAN means the uniform exchange operator
     * unless the v2 tail carries FACES. UNSPECIFIED with a region_mask
     * historically decoupled regions (A_ij = 0); with active exchange and
     * without FACES it is rejected (fdm_exchange_pair_unspecified_retired)
     * instead of re-coupling them.
     */
    FULLMAG_FDM_EXCHANGE_PAIR_UNSPECIFIED   = 0,
    FULLMAG_FDM_EXCHANGE_PAIR_HARMONIC_MEAN = 1,
    FULLMAG_FDM_EXCHANGE_PAIR_EXPLICIT      = 2,
    FULLMAG_FDM_EXCHANGE_PAIR_DISABLED      = 3,
} fullmag_fdm_exchange_pair_mode;

typedef struct {
    uint32_t region_i;
    uint32_t region_j;
    fullmag_fdm_exchange_pair_mode mode;
    double scale;
    double inter_exchange;
} fullmag_fdm_exchange_pair_desc;

typedef enum {
    FULLMAG_FDM_STATS_FULL = 0,  /* default: preserve existing per-step diagnostics */
    FULLMAG_FDM_STATS_NONE = 1,  /* step returns only step/time/dt metadata */
    FULLMAG_FDM_STATS_CONTROL = 2, /* step-control metadata; no full observation */
    FULLMAG_FDM_STATS_REQUESTED = 3, /* on-demand masked scalar observation */
} fullmag_fdm_stats_mode;

#define FULLMAG_FDM_STATS_QUANTITY_E_EX          (UINT64_C(1) << 0)
#define FULLMAG_FDM_STATS_QUANTITY_E_DEMAG       (UINT64_C(1) << 1)
#define FULLMAG_FDM_STATS_QUANTITY_E_EXT         (UINT64_C(1) << 2)
#define FULLMAG_FDM_STATS_QUANTITY_E_ANI         (UINT64_C(1) << 3)
#define FULLMAG_FDM_STATS_QUANTITY_E_DMI         (UINT64_C(1) << 4)
#define FULLMAG_FDM_STATS_QUANTITY_E_TOTAL       (UINT64_C(1) << 5)
#define FULLMAG_FDM_STATS_QUANTITY_MAX_H_EFF     (UINT64_C(1) << 6)
#define FULLMAG_FDM_STATS_QUANTITY_MAX_H_DEMAG   (UINT64_C(1) << 7)
#define FULLMAG_FDM_STATS_QUANTITY_MAX_TORQUE    (UINT64_C(1) << 8)
#define FULLMAG_FDM_STATS_QUANTITY_MAX_RHS       (UINT64_C(1) << 9)
#define FULLMAG_FDM_STATS_QUANTITY_ALL           ((UINT64_C(1) << 10) - 1)
#define FULLMAG_FDM_STATS_QUANTITY_CONTROL       \
    (FULLMAG_FDM_STATS_QUANTITY_MAX_TORQUE | \
     FULLMAG_FDM_STATS_QUANTITY_MAX_RHS)

#define FULLMAG_FDM_STATS_POLICY_ABI_V1 1u
typedef struct {
    uint32_t abi_version;
    uint32_t struct_size;
    fullmag_fdm_stats_mode mode;
    uint32_t stride;
    uint64_t quantity_mask;
} fullmag_fdm_stats_policy_v1;

#if defined(__cplusplus)
static_assert(sizeof(fullmag_fdm_stats_policy_v1) == 24,
              "stats policy v1 ABI size changed");
#endif

#define FULLMAG_FDM_LLG_CHECKPOINT_SCHEMA_V1 UINT32_C(1)
#define FULLMAG_FDM_LLG_CHECKPOINT_SCHEMA_V2 UINT32_C(2)
#define FULLMAG_FDM_LLG_CHECKPOINT_SCHEMA_V3 UINT32_C(3)
#define FULLMAG_FDM_LLG_CHECKPOINT_SCHEMA_V4 UINT32_C(4)
#define FULLMAG_FDM_CHECKPOINT_EXECUTION_IDENTITY_ABI_V3 UINT32_C(3)
#define FULLMAG_FDM_WORKSPACE_DEPENDENCY_IDENTITY_ABI_V1 UINT32_C(1)
#define FULLMAG_FDM_CHECKPOINT_BACKEND_FDM UINT32_C(1)
#define FULLMAG_FDM_CHECKPOINT_BACKEND_AUTO UINT32_C(2)
#define FULLMAG_FDM_CHECKPOINT_POLICY_GPU_REQUIRED UINT32_C(1)
#define FULLMAG_FDM_CHECKPOINT_REALIZATION_CUDA_FDM UINT32_C(1)
#define FULLMAG_FDM_CHECKPOINT_POLICY_STRICT UINT32_C(1)
#define FULLMAG_FDM_CHECKPOINT_POLICY_EXTENDED UINT32_C(2)
#define FULLMAG_FDM_CHECKPOINT_DEVICE_AUTO UINT32_C(1)
#define FULLMAG_FDM_CHECKPOINT_DEVICE_GPU UINT32_C(2)
#define FULLMAG_FDM_CHECKPOINT_RNG_NONE UINT32_C(0)
#define FULLMAG_FDM_CHECKPOINT_RNG_CURAND_PHILOX4X32_10 UINT32_C(1)
#define FULLMAG_FDM_CHECKPOINT_RNG_REALIZATION_DISABLED UINT32_C(0)
#define FULLMAG_FDM_CHECKPOINT_RNG_REALIZATION_CUDA_FP32 UINT32_C(1)
#define FULLMAG_FDM_CHECKPOINT_RNG_REALIZATION_CUDA_FP64 UINT32_C(2)

typedef struct {
    uint32_t schema_version;
    uint32_t integrator;
    uint32_t precision;
    uint32_t array_mask;
    uint64_t cell_count;
    uint64_t payload_bytes;
    uint64_t step_count;
    double current_time;
    double current_dt;
    uint64_t transport_attempt_generation;
    uint32_t fsal_valid;
    uint32_t abm_startup;
    double abm_last_dt;
    uint32_t adaptive_has_previous_error;
    uint32_t reserved0;
    double adaptive_previous_error;
} fullmag_fdm_llg_checkpoint_info_v1;

typedef struct {
    uint32_t schema_version;
    uint32_t struct_size;
    uint32_t integrator;
    uint32_t precision;
    uint32_t requested_backend;
    uint32_t resolved_backend;
    uint32_t executed_backend;
    uint32_t requested_policy;
    uint32_t resolved_policy;
    uint32_t execution_realization;
    int32_t device_ordinal;
    uint32_t array_mask;
    uint64_t cell_count;
    uint64_t payload_bytes;
    uint64_t step_count;
    uint64_t accepted_step_index;
    uint64_t accepted_state_revision;
    double current_time;
    double current_dt;
    uint64_t transport_attempt_generation;
    uint64_t rhs_source_revision;
    uint64_t rhs_field_revision;
    uint64_t rhs_transport_revision;
    uint64_t projection_policy_identity;
    uint32_t fsal_valid;
    uint32_t abm_startup;
    double abm_last_dt;
    uint32_t adaptive_enabled;
    uint32_t adaptive_has_previous_error;
    double adaptive_previous_error;
    uint64_t fsal_accepted_state_revision;
    uint64_t fsal_accepted_time_bits;
    uint64_t fsal_accepted_dt_bits;
    uint64_t fsal_source_revision;
    uint64_t fsal_field_revision;
    uint64_t fsal_transport_revision;
    uint64_t fsal_transport_state_identity;
    uint64_t fsal_projection_policy_identity;
    uint32_t fsal_integrator_identity;
    uint32_t fsal_precision_identity;
} fullmag_fdm_llg_checkpoint_info_v2;

typedef struct {
    uint32_t abi_version;
    uint32_t struct_size;
    uint32_t requested_backend;
    uint32_t resolved_backend;
    uint32_t executed_backend;
    uint32_t requested_policy;
    uint32_t resolved_policy;
    uint32_t executed_policy;
    uint32_t requested_realization;
    uint32_t resolved_realization;
    uint32_t executed_realization;
    uint32_t requested_device;
    uint32_t resolved_device;
    uint32_t executed_device;
    uint32_t requested_precision;
    uint32_t resolved_precision;
    uint32_t executed_precision;
    uint32_t requested_integrator;
    uint32_t resolved_integrator;
    uint32_t executed_integrator;
    int32_t device_ordinal;
    uint32_t reserved0;
} fullmag_fdm_checkpoint_execution_identity_v3;

typedef struct {
    uint32_t abi_version;
    uint32_t struct_size;
    uint32_t grid_nx;
    uint32_t grid_ny;
    uint32_t grid_nz;
    uint32_t fft_nx;
    uint32_t fft_ny;
    uint32_t fft_nz;
    uint32_t precision;
    uint32_t integrator;
    uint32_t periodic_axis_mask;
    uint32_t reserved0;
    double grid_dx;
    double grid_dy;
    double grid_dz;
    uint8_t mask_topology_sha256[32];
    uint8_t material_layout_sha256[32];
    uint8_t spectra_sha256[32];
    uint8_t dependency_sha256[32];
} fullmag_fdm_workspace_dependency_identity_v1;

typedef struct {
    uint32_t schema_version;
    uint32_t struct_size;
    fullmag_fdm_checkpoint_execution_identity_v3 execution_identity;
    uint32_t array_mask;
    uint32_t reserved0;
    uint64_t cell_count;
    uint64_t payload_bytes;
    uint64_t step_count;
    uint64_t accepted_step_index;
    uint64_t accepted_state_revision;
    double current_time;
    double current_dt;
    uint64_t thermal_seed;
    uint32_t rng_algorithm;
    uint32_t rng_realization;
    uint64_t transport_attempt_generation;
    uint64_t rhs_source_revision;
    uint64_t rhs_field_revision;
    uint64_t rhs_transport_revision;
    uint64_t projection_policy_identity;
    uint32_t fsal_valid;
    uint32_t abm_startup;
    double abm_last_dt;
    uint32_t adaptive_enabled;
    uint32_t adaptive_has_previous_error;
    double adaptive_previous_error;
    uint64_t fsal_accepted_state_revision;
    uint64_t fsal_accepted_time_bits;
    uint64_t fsal_accepted_dt_bits;
    uint64_t fsal_source_revision;
    uint64_t fsal_field_revision;
    uint64_t fsal_transport_revision;
    uint64_t fsal_transport_state_identity;
    uint64_t fsal_projection_policy_identity;
    uint32_t fsal_integrator_identity;
    uint32_t fsal_precision_identity;
} fullmag_fdm_llg_checkpoint_info_v3;

typedef struct {
    uint32_t schema_version;
    uint32_t struct_size;
    fullmag_fdm_checkpoint_execution_identity_v3 execution_identity;
    fullmag_fdm_workspace_dependency_identity_v1 workspace_dependency_identity;
    uint32_t array_mask;
    uint32_t reserved0;
    uint64_t cell_count;
    uint64_t payload_bytes;
    uint64_t step_count;
    uint64_t accepted_step_index;
    uint64_t accepted_state_revision;
    double current_time;
    double current_dt;
    uint64_t thermal_seed;
    uint32_t rng_algorithm;
    uint32_t rng_realization;
    uint64_t transport_attempt_generation;
    uint64_t rhs_source_revision;
    uint64_t rhs_field_revision;
    uint64_t rhs_transport_revision;
    uint64_t projection_policy_identity;
    uint32_t fsal_valid;
    uint32_t abm_startup;
    double abm_last_dt;
    uint32_t adaptive_enabled;
    uint32_t adaptive_has_previous_error;
    double adaptive_previous_error;
    uint64_t fsal_accepted_state_revision;
    uint64_t fsal_accepted_time_bits;
    uint64_t fsal_accepted_dt_bits;
    uint64_t fsal_source_revision;
    uint64_t fsal_field_revision;
    uint64_t fsal_transport_revision;
    uint64_t fsal_transport_state_identity;
    uint64_t fsal_projection_policy_identity;
    uint32_t fsal_integrator_identity;
    uint32_t fsal_precision_identity;
} fullmag_fdm_llg_checkpoint_info_v4;

typedef int (*fullmag_fdm_interrupt_poll_fn)(void *user_data);

/* ── Plan descriptor ── */

typedef struct {
    uint32_t nx;
    uint32_t ny;
    uint32_t nz;
    double   dx;
    double   dy;
    double   dz;
} fullmag_fdm_grid_desc;

typedef struct {
    double saturation_magnetisation;   /* A/m */
    double exchange_stiffness;         /* J/m */
    double damping;                    /* dimensionless */
    double gyromagnetic_ratio;         /* m/(A·s), Gilbert form */
} fullmag_fdm_material_desc;

typedef struct {
    double re;
    double im;
} fullmag_fdm_complex64;

typedef struct {
    float re;
    float im;
} fullmag_fdm_complex32;

typedef struct {
    fullmag_fdm_grid_desc      native_grid;
    fullmag_fdm_grid_desc      convolution_grid;
    fullmag_fdm_transfer_kind  transfer_kind;
    uint32_t                   layer_index;
    int32_t                    z_offset_cells;
    fullmag_fdm_material_desc  material;
    int                        has_uniaxial_anisotropy;
    double                     uniaxial_anisotropy_constant; /* K_u1 (J/m^3) */
    double                     uniaxial_anisotropy_k2;       /* K_u2 (J/m^3) */
    double                     anisotropy_axis[3];           /* Normalized axis */
    int                        has_cubic_anisotropy;
    double                     cubic_Kc1;                    /* 1st-order cubic (J/m^3) */
    double                     cubic_Kc2;                    /* 2nd-order cubic (J/m^3) */
    double                     cubic_Kc3;                    /* 3rd-order cubic (J/m^3) */
    double                     cubic_axis1[3];               /* Normalized 1st crystal axis */
    double                     cubic_axis2[3];               /* Normalized 2nd crystal axis; c3 = c1×c2 */
    const double              *initial_magnetization_xyz;
    uint64_t                   initial_magnetization_len;
    const uint8_t             *active_mask;
    uint64_t                   active_mask_len;
} fullmag_fdm_layer_desc_v2;

typedef struct {
    fullmag_fdm_grid_desc      fft_grid;
    uint32_t                   dst_layer;
    uint32_t                   src_layer;
    double                     z_shift_meters;
    const fullmag_fdm_complex64 *kernel_xx;
    const fullmag_fdm_complex64 *kernel_yy;
    const fullmag_fdm_complex64 *kernel_zz;
    const fullmag_fdm_complex64 *kernel_xy;
    const fullmag_fdm_complex64 *kernel_xz;
    const fullmag_fdm_complex64 *kernel_yz;
    uint64_t                   kernel_len;
} fullmag_fdm_tensor_kernel_desc_v2;

typedef struct {
    fullmag_fdm_plan_kind      kind;
    fullmag_fdm_precision      precision;
    fullmag_fdm_integrator     integrator;
    int                        disable_precession;
    int                        enable_exchange;
    int                        enable_demag;
    int                        has_external_field;
    double                     external_field_am[3]; /* uniform H_ext in A/m */
    int                        has_interfacial_dmi;
    double                     dmi_D_interfacial;     /* D_ind (J/m^2) */
    int                        has_bulk_dmi;
    double                     dmi_D_bulk;            /* D_bulk (J/m^2) */
    const fullmag_fdm_layer_desc_v2 *layers;
    uint32_t                   layer_count;
    const fullmag_fdm_tensor_kernel_desc_v2 *kernels;
    uint32_t                   kernel_count;
    double                     adaptive_max_error;
    double                     adaptive_dt_min;
    double                     adaptive_dt_max;
    double                     adaptive_headroom;
    fullmag_fdm_stats_mode     stats_mode;
    uint32_t                   stats_stride;
} fullmag_fdm_multilayer_plan_desc_v2;

/*
 * Versioned multilayer rDMI extension.  The v2 descriptor above is a frozen
 * 160-byte ABI used by existing clients; rotated interfacial DMI is carried by
 * the separate setter below so it cannot change the v2 wire layout.
 */
typedef struct {
    uint32_t                         abi_version;
    uint32_t                         struct_size;
    int                              has_rotated_interfacial_dmi;
    uint32_t                         reserved0;
    double                           dmi_D_rotated_interfacial; /* D_21 = D_32 (J/m^2) */
} fullmag_fdm_rotated_interfacial_dmi_desc_v1;

/* Sparse per-layer overrides; omitted layers retain their current coefficient. */
typedef struct {
    uint32_t                         layer_index;
    int32_t                          has_rotated_interfacial_dmi;
    uint32_t                         reserved0;
    double                           dmi_D_rotated_interfacial; /* J/m^2 */
} fullmag_fdm_rotated_interfacial_dmi_layer_v1;

typedef struct {
    uint32_t                         abi_version;
    uint32_t                         struct_size;
    const fullmag_fdm_rotated_interfacial_dmi_layer_v1 *layers;
    uint32_t                         entry_count;
    uint32_t                         reserved0;
} fullmag_fdm_rotated_interfacial_dmi_layers_desc_v1;

/*
 * Versioned FP64 spatial material field extensions (single-grid & multilayer).
 * Keeps frozen v2 descriptors unchanged. Callers must check
 * FULLMAG_FDM_CAPABILITY_SPATIAL_MATERIAL_FIELDS_V1 before use.
 */
typedef struct {
    uint32_t      abi_version;         /* FULLMAG_FDM_SPATIAL_MATERIAL_FIELDS_ABI_V1 */
    uint32_t      struct_size;         /* sizeof(fullmag_fdm_spatial_material_fields_desc_v1) */
    const double *anisotropy_axis_xyz; /* optional; 3 * cell_count interleaved [ux,uy,uz] */
    uint64_t      anisotropy_axis_len; /* 0 or 3 * cell_count */
    uint64_t      reserved0;           /* must be 0 */
} fullmag_fdm_spatial_material_fields_desc_v1;

typedef struct {
    uint32_t      layer_index;
    uint32_t      reserved0;             /* must be 0 */
    uint64_t      cell_count;            /* must match layer native cell_count */
    const double *ms_field;              /* optional; cell_count */
    const double *a_field;               /* optional; cell_count (harmonic if faces NULL) */
    const double *alpha_field;           /* optional; cell_count */
    const double *ku1_field;             /* optional; cell_count */
    const double *ku2_field;             /* optional; cell_count */
    const double *anisotropy_axis_xyz;   /* optional; 3 * cell_count */
    const double *exchange_face_x_plus;  /* optional; cell_count (all 3 non-NULL or all NULL) */
    const double *exchange_face_y_plus;  /* optional; cell_count */
    const double *exchange_face_z_plus;  /* optional; cell_count */
} fullmag_fdm_layer_spatial_material_v1;

typedef struct {
    uint32_t                                     abi_version; /* FULLMAG_FDM_MULTILAYER_SPATIAL_MATERIAL_FIELDS_ABI_V1 */
    uint32_t                                     struct_size; /* sizeof(fullmag_fdm_multilayer_spatial_material_fields_desc_v1) */
    const fullmag_fdm_layer_spatial_material_v1 *layers;
    uint32_t                                     entry_count;
    uint32_t                                     reserved0;   /* must be 0 */
} fullmag_fdm_multilayer_spatial_material_fields_desc_v1;

typedef struct {
    uint32_t abi_version;  /* FULLMAG_FDM_MULTILAYER_THERMAL_ABI_V1 */
    uint32_t struct_size;  /* sizeof(fullmag_fdm_multilayer_thermal_desc_v1) */
    double   temperature;  /* Temperature in K (0 = disabled) */
    uint64_t thermal_seed; /* Resolved non-zero base seed (0 -> backend derives entropy) */
    uint32_t flags;        /* Reserved; must be 0 */
    uint32_t reserved0;    /* Reserved; must be 0 */
} fullmag_fdm_multilayer_thermal_desc_v1;

#define FULLMAG_FDM_CURVILINEAR_DMI_ABI_V1 1u
#define FULLMAG_FDM_MULTILAYER_CURVILINEAR_DMI_ABI_V1 1u

/*
 * Versioned FP64 curvilinear Bond-Moriya interfacial DMI extensions
 * (single-grid & multilayer). Keeps frozen v2 descriptors unchanged.
 * Callers must check FULLMAG_FDM_CAPABILITY_CURVILINEAR_DMI_V1 before use.
 */
typedef struct {
    uint32_t      abi_version;           /* FULLMAG_FDM_CURVILINEAR_DMI_ABI_V1 */
    uint32_t      struct_size;           /* sizeof(fullmag_fdm_curvilinear_dmi_desc_v1) */
    uint32_t      has_uniform_normal;    /* 1 => uniform_normal_xyz overrides +z */
    uint32_t      reserved0;             /* must be 0 */
    double        uniform_normal_xyz[3]; /* unit interface normal when has_uniform_normal != 0 */
    const double *dmi_vector_xyz;        /* optional; 3 * cell_count interleaved [dx,dy,dz] [J/m^2] */
    uint64_t      dmi_vector_len;        /* 0 or 3 * cell_count */
} fullmag_fdm_curvilinear_dmi_desc_v1;

typedef struct {
    uint32_t      layer_index;
    uint32_t      has_uniform_normal;    /* 1 => uniform_normal_xyz overrides +z */
    uint64_t      cell_count;            /* must match layer native cell_count */
    double        uniform_normal_xyz[3]; /* unit interface normal when has_uniform_normal != 0 */
    const double *dmi_vector_xyz;        /* optional; 3 * cell_count interleaved [dx,dy,dz] [J/m^2] */
    uint64_t      dmi_vector_len;        /* 0 or 3 * cell_count */
} fullmag_fdm_layer_curvilinear_dmi_v1;

typedef struct {
    uint32_t                                    abi_version; /* FULLMAG_FDM_MULTILAYER_CURVILINEAR_DMI_ABI_V1 */
    uint32_t                                    struct_size; /* sizeof(fullmag_fdm_multilayer_curvilinear_dmi_desc_v1) */
    const fullmag_fdm_layer_curvilinear_dmi_v1 *layers;
    uint32_t                                    entry_count;
    uint32_t                                    reserved0;   /* must be 0 */
} fullmag_fdm_multilayer_curvilinear_dmi_desc_v1;

/*
 * Versioned FP64 extension for curvilinear 18-neighbor vdW anisotropic exchange,
 * zero-Ms paramagnetic cell masking, and singularity-free Brillouin-Landau LLB
 * dynamics in R^3 (physics note 1070). Keeps frozen v1/v2 plan descriptors unchanged.
 * Callers must check FULLMAG_FDM_CAPABILITY_VDW_THERMO_LLB_V1 before use.
 */
typedef struct {
    uint32_t      abi_version;                   /* FULLMAG_FDM_VDW_THERMO_LLB_ABI_V1 */
    uint32_t      struct_size;                   /* sizeof(fullmag_fdm_vdw_thermo_llb_desc_v1) */
    int32_t       has_exchange_stiffness_perp;   /* 1 => use exchange_stiffness_perp */
    int32_t       has_exchange_normal;           /* 1 => use exchange_normal_xyz */
    double        exchange_stiffness_perp;       /* uniform A_perp [J/m] when has_exchange_stiffness_perp != 0 */
    double        exchange_normal_xyz[3];        /* uniform unit layer normal when has_exchange_normal != 0 */
    const double *a_perp_field;                  /* optional cellwise A_perp [J/m], len = cell_count */
    uint64_t      a_perp_field_len;              /* 0 or cell_count */
    const double *exchange_normal_xyz_field;     /* optional interleaved [nx,ny,nz], len = 3 * cell_count */
    uint64_t      exchange_normal_xyz_field_len; /* 0 or 3 * cell_count */
    int32_t       allow_zero_ms;                 /* 1 => allow Ms_i == 0.0 on active paramagnetic cells */
    int32_t       enable_llb;                    /* 1 => enable unprojected R^3 Brillouin-Landau LLB */
    double        llb_temperature_k;             /* bath temperature T [K] (>= 0) */
    double        llb_spin_s;                    /* atomic spin quantum number S (> 0) */
    double        llb_lambda_damp;               /* microscopic bath coupling lambda (> 0) */
    double        llb_mu_at_j_per_t;             /* atomic magnetic moment mu_at [J/T] (> 0) */
    double        llb_curie_temperature_k;       /* uniform Tc fallback [K] (> 0 when enable_llb != 0) */
    double        llb_m_reg;                     /* regularization m_reg (> 0; e.g. 1e-12) */
    int32_t       llb_enable_thermal_noise;      /* 1 => enable FDT transverse + longitudinal noise */
    uint32_t      reserved0;                     /* must be 0 */
    uint64_t      llb_thermal_seed;              /* counter-based RNG seed */
    const double *tc_field;                      /* optional spatial Tc(r) [K], len = cell_count */
    uint64_t      tc_field_len;                  /* 0 or cell_count */
    const double *ms_field_override;             /* optional Ms(r) >= 0 [A/m] override, len = cell_count */
    uint64_t      ms_field_override_len;         /* 0 or cell_count */
} fullmag_fdm_vdw_thermo_llb_desc_v1;

#if defined(__cplusplus)
static_assert(sizeof(fullmag_fdm_spatial_material_fields_desc_v1) == 32,
              "spatial material fields v1 ABI size changed");
static_assert(sizeof(fullmag_fdm_layer_spatial_material_v1) == 88,
              "layer spatial material v1 ABI size changed");
static_assert(sizeof(fullmag_fdm_multilayer_spatial_material_fields_desc_v1) == 24,
              "multilayer spatial material fields v1 ABI size changed");
static_assert(sizeof(fullmag_fdm_multilayer_thermal_desc_v1) == 32,
              "multilayer thermal v1 ABI size changed");
static_assert(sizeof(fullmag_fdm_curvilinear_dmi_desc_v1) == 56,
              "curvilinear DMI v1 ABI size changed");
static_assert(sizeof(fullmag_fdm_layer_curvilinear_dmi_v1) == 56,
              "layer curvilinear DMI v1 ABI size changed");
static_assert(sizeof(fullmag_fdm_multilayer_curvilinear_dmi_desc_v1) == 24,
              "multilayer curvilinear DMI v1 ABI size changed");
static_assert(sizeof(fullmag_fdm_vdw_thermo_llb_desc_v1) == 184,
              "vdw thermo llb v1 ABI size changed");
#endif

typedef struct {
    fullmag_fdm_grid_desc      grid;
    fullmag_fdm_material_desc  material;
    fullmag_fdm_precision      precision;
    fullmag_fdm_integrator     integrator;
    int                        disable_precession; /* 1 = pure-damping relax RHS */
    int                        enable_exchange;
    int                        enable_demag;
    int                        has_external_field;
    double                     external_field_am[3]; /* H_ext in A/m */

    const double              *ms_field;         /* optional f64[cell_count], Ms(x) [A/m] */
    uint64_t                   ms_field_len;
    const double              *a_field;          /* optional f64[cell_count], A(x) [J/m] */
    uint64_t                   a_field_len;
    const double              *alpha_field;      /* optional f64[cell_count], alpha(x) */
    uint64_t                   alpha_field_len;

    int                        has_uniaxial_anisotropy;
    double                     uniaxial_anisotropy_constant; /* K_u1 (J/m^3) */
    double                     uniaxial_anisotropy_k2;       /* K_u2 (J/m^3) */
    double                     anisotropy_axis[3];           /* Normalized axis */

    const double              *ku1_field;        /* optional f64[cell_count] */
    const double              *ku2_field;        /* optional f64[cell_count] */

    int                        has_cubic_anisotropy;
    double                     cubic_Kc1;             /* 1st-order cubic (J/m^3) */
    double                     cubic_Kc2;             /* 2nd-order cubic (J/m^3) */
    double                     cubic_Kc3;             /* 3rd-order cubic (J/m^3) */
    double                     cubic_axis1[3];        /* Normalized 1st crystal axis */
    double                     cubic_axis2[3];        /* Normalized 2nd crystal axis; c3 = c1×c2 */

    const double              *kc1_field;        /* optional f64[cell_count] */
    const double              *kc2_field;        /* optional f64[cell_count] */
    const double              *kc3_field;        /* optional f64[cell_count] */

    int                        has_interfacial_dmi;
    double                     dmi_D_interfacial;     /* D_ind (J/m^2) */
    int                        has_bulk_dmi;
    double                     dmi_D_bulk;            /* D_bulk (J/m^2) */
    const double              *dind_field;            /* optional f64[cell_count], D_ind(x) */
    uint64_t                   dind_field_len;
    const double              *dbulk_field;           /* optional f64[cell_count], D_bulk(x) */
    uint64_t                   dbulk_field_len;

    /* Magnetoelastic coupling — prescribed strain B1/B2 model */
    int                        has_magnetoelastic;    /* 1 = enabled */
    double                     mel_b1;                /* B1 coupling constant [Pa] */
    double                     mel_b2;                /* B2 coupling constant [Pa] */
    /* Uniform strain in Voigt order: [e11, e22, e33, 2e23, 2e13, 2e12] */
    double                     mel_strain[6];

    double                     temperature;            /* Temperature in K (0 = no thermal noise) */
    /* Fixed Brown-noise seed. Zero requests a backend-resolved entropy seed. */
    uint64_t                   thermal_seed;

    /* Zhang-Li Spin-Transfer Torque (CIP) */
    double                     current_density_x;      /* j_x (A/m^2) */
    double                     current_density_y;      /* j_y (A/m^2) */
    double                     current_density_z;      /* j_z (A/m^2) */
    double                     stt_degree;             /* P (dimensionless) */
    double                     stt_beta;               /* beta (dimensionless) */
    fullmag_fdm_zhang_li_formula zhang_li_formula;    /* explicit Zhang-Li realization */
    
    /* Slonczewski Spin-Transfer Torque (CPP / SOT) */
    double                     stt_p_x;                /* p_x (polarization direction) */
    double                     stt_p_y;                /* p_y */
    double                     stt_p_z;                /* p_z */
    double                     stt_lambda;             /* Lambda (asymmetry parameter) */
    double                     stt_epsilon_prime;      /* epsilon' (secondary spin-transfer term) */
    double                     stt_free_layer_thickness; /* free layer thickness [m]; 0 = use dz */
    double                     stt_current_sign;       /* +1 top/default, -1 bottom fixed layer */
    fullmag_fdm_slonczewski_formula slonczewski_formula;
    double                     stt_stack_normal[3];    /* canonical signed-current normal */
    const uint8_t              *slonczewski_active_mask; /* canonical target mask */
    uint64_t                   slonczewski_active_mask_len;

    /* Spin-Orbit Torque (SOT) — Manchon-Zhang damping-like + field-like model */
    int                        has_sot;                /* 1 = enabled */
    fullmag_fdm_prescribed_sot_formula sot_formula;   /* explicit formula discriminator */
    double                     sot_je;                 /* v1: signed conventional J; legacy v0: historical |J| */
    double                     sot_xi_dl;              /* damping-like SOT efficiency (≈ θ_SH) */
    double                     sot_xi_fl;              /* field-like SOT efficiency (Rashba term) */
    double                     sot_sigma[3];           /* σ̂ spin polarisation unit vector */
    double                     sot_thickness;          /* t_F ferromagnet layer thickness [m] */
    const uint8_t             *sot_active_mask;        /* target mask: 1 = prescribed SOT applies */
    uint64_t                   sot_active_mask_len;    /* = cell_count when has_sot */

    /* Oersted field from cylindrical conductor (STNO / MTJ) */
    int                        has_oersted_cylinder;   /* 1 = enabled */
    double                     oersted_current;        /* DC current [A] */
    double                     oersted_radius;         /* cylinder radius [m] */
    double                     oersted_center[3];      /* cross-section centre [m] */
    double                     oersted_axis[3];        /* current-flow axis (unit vector) */
    uint32_t                   oersted_time_dep_kind;  /* 0=constant, 1=sinusoidal, 2=pulse */
    double                     oersted_time_dep_freq;  /* sinusoidal: frequency [Hz] */
    double                     oersted_time_dep_phase; /* sinusoidal: phase [rad] */
    double                     oersted_time_dep_offset;/* sinusoidal: offset */
    double                     oersted_time_dep_t_on;  /* pulse: t_on [s] */
    double                     oersted_time_dep_t_off; /* pulse: t_off [s] */
    const double              *oersted_field_xyz;      /* optional precomputed AoS H_OE [A/m] */
    uint64_t                   oersted_field_len;      /* = cell_count * 3 when present */

    /*
     * Optional precomputed Newell tensor spectra, interleaved as
     * [re0, im0, re1, im1, ...] in host-side f64 for each component.
     * If absent, the backend falls back to the legacy spectral projection path.
     */
    const double              *demag_kernel_xx_spectrum;
    const double              *demag_kernel_yy_spectrum;
    const double              *demag_kernel_zz_spectrum;
    const double              *demag_kernel_xy_spectrum;
    const double              *demag_kernel_xz_spectrum;
    const double              *demag_kernel_yz_spectrum;
    uint64_t                   demag_kernel_spectrum_len; /* = 2 * fft_cell_count */
    uint32_t                   demag_fft_nx; /* optional explicit FFT X dimension */
    uint32_t                   demag_fft_ny; /* optional explicit FFT Y dimension */
    uint32_t                   demag_fft_nz; /* optional explicit FFT Z dimension */

    /* Optional active geometry mask: 1 = active cell, 0 = inactive cell. */
    const uint8_t             *active_mask;
    uint64_t                   active_mask_len; /* = cell_count when present */

    /*
     * Optional region ids (unbounded uint32) used for region observables.
     * Exchange does not read them: per-connection coefficients arrive through
     * the fullmag_fdm_plan_desc_v2 exchange-operator tail.
     * Length must equal cell_count when present.
     */
    const uint32_t            *region_mask;
    uint64_t                   region_mask_len;

    /*
     * Retired region-pair exchange table. Kept for layout stability only:
     * exchange_lut/exchange_pairs must be NULL/0, and exchange_pair_default
     * must be UNSPECIFIED or HARMONIC_MEAN. HARMONIC_MEAN means every
     * connection uses material.exchange_stiffness unless the v2 face tail says
     * otherwise. UNSPECIFIED with a region_mask and active exchange requires
     * the FACES tail (fdm_exchange_pair_unspecified_retired), because it
     * historically decoupled regions. Other values fail with
     * fdm_exchange_lut_retired.
     */
    const double              *exchange_lut;
    uint64_t                   exchange_lut_len;
    fullmag_fdm_exchange_pair_mode exchange_pair_default;
    const fullmag_fdm_exchange_pair_desc *exchange_pairs;
    uint64_t                   exchange_pair_count;

    /*
     * Boundary correction tier:
     *   NONE   (0) = binary active_mask, current behavior
     *   VOLUME (1) = T0: face-link-weighted exchange + φ-weighted demag
     *   FULL   (2) = T1: ECB stencil (intersection distances) + sparse H_corr
     */
    fullmag_fdm_boundary_correction boundary_correction;
    double                     boundary_phi_floor;  /* 0 → use default 0.05 */
    double                     boundary_delta_min;   /* 0 → use default 0.1*min(dx,dy,dz) */

    /* T0+T1: per-cell volume fraction φ ∈ [0,1], f64[cell_count] */
    const double              *volume_fraction;
    uint64_t                   volume_fraction_len;

    /* T0+T1: per-cell face link fractions f64[cell_count] each */
    const double              *face_link_xp;
    const double              *face_link_xm;
    const double              *face_link_yp;
    const double              *face_link_ym;
    const double              *face_link_zp;
    const double              *face_link_zm;

    /* T1 only: intersection distances δ (center-to-boundary along axis), f64[cell_count] each */
    const double              *delta_xp;
    const double              *delta_xm;
    const double              *delta_yp;
    const double              *delta_ym;
    const double              *delta_zp;
    const double              *delta_zm;

    /* Reserved for a future qualified T1 near-field operator. T0 uses
     * only volume-weighted FFT sources. Leave these fields zero/null. */
    int                        has_demag_boundary_corr;
    const int32_t             *demag_corr_target_idx; /* int32[target_count] */
    const int32_t             *demag_corr_source_idx; /* int32[target_count × stencil_size] */
    const double              *demag_corr_tensor;     /* f64[target_count × stencil_size × 6] */
    uint32_t                   demag_corr_target_count;
    uint32_t                   demag_corr_stencil_size;

    /* Initial m in AoS layout: [m0x, m0y, m0z, m1x, m1y, m1z, ...] */
    const double              *initial_magnetization_xyz;
    uint64_t                   initial_magnetization_len; /* = 3 * cell_count */

    /* Periodic boundary conditions per axis (exchange wrapping) */
    int                        periodic_x;
    int                        periodic_y;
    int                        periodic_z;

    /* Adaptive step configuration (DP45 and RK23) */
    double                     adaptive_max_error;   /* 0 → use default 1e-5 */
    double                     adaptive_dt_min;      /* 0 → use default 1e-18 */
    double                     adaptive_dt_max;      /* 0 → use default 1e-10 */
    double                     adaptive_headroom;    /* 0 → use default 0.8 */

    /*
     * Step-end scalar diagnostics.  FULL preserves legacy behavior.  NONE
     * avoids expensive energy/norm reductions inside the step path; callers can
     * use fullmag_fdm_backend_snapshot_stats when full diagnostics are needed.
     * stats_stride = 0 is treated as 1.
     */
    fullmag_fdm_stats_mode     stats_mode;
    uint32_t                   stats_stride;

    /*
     * Frozen-spin ABI v1. NULL/zero preserves the unconstrained fast path.
     * The reference is AoS f64 xyz and must contain 3 * frozen_mask_len values.
     * Callers must check FULLMAG_FDM_CAPABILITY_FROZEN_SPINS_V1 before use.
     */
    const uint8_t             *frozen_mask;
    uint64_t                   frozen_mask_len;
    const double              *frozen_reference_xyz;
    uint64_t                   frozen_reference_len;
} fullmag_fdm_plan_desc;

typedef enum {
    FULLMAG_FDM_ADAPTIVE_MAX_ERROR = 1,
    FULLMAG_FDM_ADAPTIVE_ADVANCED = 2,
} fullmag_fdm_adaptive_tolerance_mode;

/* Complete single-grid LLG timestep policy. No field uses zero as a sentinel. */
typedef struct {
    int adaptive_enabled;
    fullmag_fdm_adaptive_tolerance_mode adaptive_tolerance_mode;
    double adaptive_atol;
    double adaptive_rtol;
    double adaptive_dt_min;
    double adaptive_dt_max;
    double adaptive_safety;
    double adaptive_growth_limit;
    double adaptive_shrink_limit;
    int has_adaptive_max_spin_rotation;
    double adaptive_max_spin_rotation;
    int has_adaptive_norm_tolerance;
    double adaptive_norm_tolerance;
} fullmag_fdm_time_policy_desc_v2;

typedef enum {
    FULLMAG_FDM_FSAL_INVALIDATION_NONE = 0,
    FULLMAG_FDM_FSAL_INVALIDATION_CACHE_EMPTY = 1,
    FULLMAG_FDM_FSAL_INVALIDATION_UNKNOWN_IDENTITY = 2,
    FULLMAG_FDM_FSAL_INVALIDATION_THERMAL_ACTIVE = 3,
    FULLMAG_FDM_FSAL_INVALIDATION_WAVEFORM_DISCONTINUITY = 4,
    FULLMAG_FDM_FSAL_INVALIDATION_STATE_MISMATCH = 5,
    FULLMAG_FDM_FSAL_INVALIDATION_TIME_MISMATCH = 6,
    FULLMAG_FDM_FSAL_INVALIDATION_SOURCE_MISMATCH = 7,
    FULLMAG_FDM_FSAL_INVALIDATION_FIELD_MISMATCH = 8,
    FULLMAG_FDM_FSAL_INVALIDATION_TRANSPORT_STATE_MISMATCH = 9,
    FULLMAG_FDM_FSAL_INVALIDATION_PROJECTION_MISMATCH = 10,
    FULLMAG_FDM_FSAL_INVALIDATION_REALIZATION_MISMATCH = 11,
    FULLMAG_FDM_FSAL_INVALIDATION_REJECTED_STEP = 12,
    FULLMAG_FDM_FSAL_INVALIDATION_STEP_ERROR = 13,
    FULLMAG_FDM_FSAL_INVALIDATION_CHECKPOINT_RESTORE = 14,
    FULLMAG_FDM_FSAL_INVALIDATION_STALE_PUBLICATION = 15,
} fullmag_fdm_fsal_invalidation_reason;

#define FULLMAG_FDM_FSAL_INVALIDATION_REASON_COUNT 16u

typedef struct {
    uint32_t abi_version;
    uint32_t struct_size;
    fullmag_fdm_plan_desc base;
    fullmag_fdm_time_policy_desc_v2 time_policy;
    /* Optional append-only extension; absent when struct_size is the legacy 1384 bytes. */
    int has_rotated_interfacial_dmi;
    double dmi_D_rotated_interfacial; /* D_21 = D_32 (J/m^2) */
    /*
     * Optional append-only exchange-operator extension; absent (UNIFORM) when
     * struct_size is 1384 or 1400 bytes. FACES carries the exchange stiffness
     * [J/m] of every +x/+y/+z connection (0 where no connection exists); the
     * -x coefficient of cell i is exchange_face_x_plus of its -x neighbour.
     * UNIFORM runs the scalar-A Laplacian with or without region_mask. In
     * fp64 it is bit-identical to the pre-v2 uniform path; in fp32 with a
     * region_mask (formerly the region-pair table kernel) it is held to the
     * documented tolerance against the fp64 reference, not to bit identity.
     */
    uint32_t exchange_operator_mode;   /* fullmag_fdm_exchange_operator_mode */
    uint32_t reserved_exchange_operator;
    const double *exchange_face_x_plus;
    const double *exchange_face_y_plus;
    const double *exchange_face_z_plus;
    uint64_t exchange_face_len;        /* cell_count for FACES, 0 for UNIFORM */
} fullmag_fdm_plan_desc_v2;

#define FULLMAG_FDM_HYSTERESIS_STAGE_CONFIG_V1_ABI_VERSION 1u

typedef struct {
    uint32_t abi_version;
    uint32_t struct_size;
    int32_t has_external_field;
    int32_t disable_precession;
    int32_t has_time_policy;
    uint32_t reserved0;
    double external_field_am[3];
    double dt_seconds;
    fullmag_fdm_time_policy_desc_v2 time_policy;
} fullmag_fdm_hysteresis_stage_config_v1;

typedef enum {
    FULLMAG_FDM_EXCHANGE_OPERATOR_UNIFORM = 0,
    FULLMAG_FDM_EXCHANGE_OPERATOR_FACES = 1,
} fullmag_fdm_exchange_operator_mode;

/* Append-only native CUDA extension for resolved regional field drives. */
typedef enum {
    FULLMAG_FDM_REGIONAL_FIELD_DRIVE_CONSTANT = 0,
    FULLMAG_FDM_REGIONAL_FIELD_DRIVE_SINUSOIDAL = 1,
    FULLMAG_FDM_REGIONAL_FIELD_DRIVE_PULSE = 2,
    FULLMAG_FDM_REGIONAL_FIELD_DRIVE_PIECEWISE_LINEAR = 3,
    FULLMAG_FDM_REGIONAL_FIELD_DRIVE_SINC_PULSE = 4,
    /* The host evaluates the descriptor's time program (fullmag_time_expr.v1,
     * native/include/fullmag_time_expression.h) once per field build and the
     * kernels read that value; v3 descriptors only. */
    FULLMAG_FDM_REGIONAL_FIELD_DRIVE_HOST_MULTIPLIER = 5,
} fullmag_fdm_regional_field_drive_waveform;

typedef enum {
    FULLMAG_FDM_REGIONAL_FIELD_DRIVE_STAGE_LOCAL = 0,
    FULLMAG_FDM_REGIONAL_FIELD_DRIVE_ABSOLUTE = 1,
} fullmag_fdm_regional_field_drive_time_origin;

typedef struct {
    uint32_t abi_version;
    uint32_t struct_size;
    const double *field_xyz;       /* resolved H0 basis, AoS f64, A/m */
    uint64_t field_len;            /* exactly 3 * cell_count */
    fullmag_fdm_regional_field_drive_waveform waveform;
    fullmag_fdm_regional_field_drive_time_origin time_origin;
    double stage_start_time_s;     /* absolute segment start; used for ABSOLUTE */
    double frequency_hz;
    double phase_rad;
    double offset;
    double t_on_s;
    double t_off_s;
    double cutoff_hz;
    double t0_s;
    double amplitude;
    const double *piecewise_points; /* AoS [time_s, value], if PWL */
    uint64_t piecewise_point_count;
} fullmag_fdm_regional_field_drive_desc_v1;

/* Separate descriptor preserves the v1 array stride and binary contract.
 * Both times are absolute seconds; 0 <= waveform_origin_time_s <=
 * drive.stage_start_time_s. The v1 adapter sets them equal.
 */
typedef struct {
    fullmag_fdm_regional_field_drive_desc_v1 drive;
    double waveform_origin_time_s; /* original stage start for STAGE_LOCAL */
} fullmag_fdm_regional_field_drive_desc_v2;

/* v3 adds the time program of a HOST_MULTIPLIER drive (mask terms, ADR 0081).
 * The program is evaluated at the local time of the v2 clock rules; other
 * waveforms carry no program (null, length 0). The backend copies it.
 */
typedef struct {
    fullmag_fdm_regional_field_drive_desc_v2 drive;
    const double *time_program;    /* fullmag_time_expr.v1 words */
    uint64_t time_program_len;
} fullmag_fdm_regional_field_drive_desc_v3;

#if defined(__cplusplus)
static_assert(sizeof(fullmag_fdm_regional_field_drive_desc_v1) == 120,
              "regional field-drive v1 ABI size changed");
static_assert(sizeof(fullmag_fdm_regional_field_drive_desc_v2) == 128,
              "regional field-drive v2 ABI size changed");
static_assert(sizeof(fullmag_fdm_regional_field_drive_desc_v3) == 144,
              "regional field-drive v3 ABI size changed");
#endif

/* ── Per-step diagnostics ── */

typedef struct {
    uint64_t step;
    double   time_seconds;
    double   dt_seconds;
    double   exchange_energy_joules;
    double   demag_energy_joules;
    double   external_energy_joules;
    double   anisotropy_energy_joules;
    double   cubic_energy_joules;
    double   dmi_energy_joules;
    double   total_energy_joules;
    double   max_effective_field_amplitude;  /* max |H_eff| */
    double   max_demag_field_amplitude;      /* max |H_demag| */
    double   max_rhs_amplitude;              /* max |dm/dt| */
    double   max_torque_Apm;                 /* max |m × H_eff|  (A/m) */
    double   suggested_next_dt;               /* adaptive optimal dt for next call */
    uint64_t wall_time_ns;
    uint64_t hot_loop_d2h_bytes;
    uint64_t hot_loop_host_sync_count;
    uint64_t hot_loop_control_scalar_d2h_bytes;
    uint64_t hot_loop_control_scalar_host_sync_count;
    uint64_t multilayer_refresh_count;
    uint64_t multilayer_forward_fft_count;
    uint64_t multilayer_inverse_fft_count;
    uint64_t multilayer_pair_accumulation_count;
} fullmag_fdm_step_stats;

#define FULLMAG_FDM_ADAPTIVE_ATTEMPT_ABI_V1 1u
#define FULLMAG_FDM_ADAPTIVE_ATTEMPT_CAPACITY_V1 51u

typedef enum {
    FULLMAG_FDM_ADAPTIVE_ATTEMPT_ACCEPTED = 1,
    FULLMAG_FDM_ADAPTIVE_ATTEMPT_RETRY = 2,
    FULLMAG_FDM_ADAPTIVE_ATTEMPT_FAILED = 3,
} fullmag_fdm_adaptive_attempt_decision_v1;

typedef enum {
    FULLMAG_FDM_ADAPTIVE_ATTEMPT_WITHIN_TOLERANCE = 1,
    FULLMAG_FDM_ADAPTIVE_ATTEMPT_ERROR_ABOVE_TOLERANCE = 2,
    FULLMAG_FDM_ADAPTIVE_ATTEMPT_DT_MIN_EXHAUSTED = 3,
    FULLMAG_FDM_ADAPTIVE_ATTEMPT_INVALID_TIMESTEP = 4,
    FULLMAG_FDM_ADAPTIVE_ATTEMPT_INVALID_CURRENT_ERROR = 5,
    FULLMAG_FDM_ADAPTIVE_ATTEMPT_INVALID_PREVIOUS_ERROR = 6,
    FULLMAG_FDM_ADAPTIVE_ATTEMPT_RETRY_LIMIT_EXHAUSTED = 7,
} fullmag_fdm_adaptive_attempt_reason_v1;

typedef struct {
    uint32_t abi_version;
    uint32_t struct_size;
    uint32_t attempt_index;
    fullmag_fdm_adaptive_attempt_decision_v1 decision;
    fullmag_fdm_adaptive_attempt_reason_v1 reason;
    uint32_t reserved0;
    double dt_attempt_seconds;
    double normalized_error;
    double ratio;
    double dt_next_seconds;
} fullmag_fdm_adaptive_attempt_v1;

#define FULLMAG_FDM_ADAPTIVE_BATCH_STEP_ABI_V1 1u
#define FULLMAG_FDM_ADAPTIVE_BATCH_STEP_CAPACITY_V1 64u

typedef struct {
    uint32_t abi_version;
    uint32_t struct_size;
    fullmag_fdm_adaptive_attempt_decision_v1 decision;
    fullmag_fdm_adaptive_attempt_reason_v1 reason;
    uint64_t step;
    double time_seconds;
    double dt_seconds;
    double suggested_next_dt_seconds;
    double normalized_error;
    uint32_t rejected_attempts;
    uint32_t reserved0;
} fullmag_fdm_adaptive_batch_step_v1;

#if defined(__cplusplus)
static_assert(sizeof(fullmag_fdm_adaptive_batch_step_v1) == 64,
              "adaptive batch step v1 ABI size changed");
#endif

#define FULLMAG_FDM_FSAL_TELEMETRY_ABI_V1 1u
typedef struct {
    uint32_t abi_version;
    uint32_t struct_size;
    uint32_t fsal_reused;
    fullmag_fdm_fsal_invalidation_reason fsal_invalidation_reason;
    uint64_t fsal_invalidation_count;
    uint64_t rhs_evaluations_saved;
    uint64_t thermal_rng_draws;
    uint64_t accepted_step_index;
    uint64_t stale_publication_count;
    uint64_t transaction_commit_count;
} fullmag_fdm_fsal_telemetry_v1;

#define FULLMAG_FDM_FSAL_TELEMETRY_ABI_V2 2u
typedef struct {
    uint32_t abi_version;
    uint32_t struct_size;
    uint32_t fsal_reused;
    fullmag_fdm_fsal_invalidation_reason fsal_invalidation_reason;
    uint64_t fsal_invalidation_count;
    uint64_t rhs_evaluations_saved;
    uint64_t thermal_rng_draws;
    uint64_t accepted_step_index;
    uint64_t stale_publication_count;
    uint64_t transaction_commit_count;
    uint64_t invalidation_reason_counts[FULLMAG_FDM_FSAL_INVALIDATION_REASON_COUNT];
} fullmag_fdm_fsal_telemetry_v2;

#define FULLMAG_FDM_STEP_TRANSACTION_TELEMETRY_ABI_V1 1u
typedef struct {
    uint32_t abi_version;
    uint32_t struct_size;
    uint32_t accounting_valid;
    uint32_t reserved0;
    uint64_t capture_count;
    uint64_t rollback_count;
    uint64_t capture_d2d_bytes;
    uint64_t rollback_d2d_bytes;
    uint64_t rollback_latency_total_ns;
    uint64_t rollback_latency_max_ns;
    uint64_t accepted_step_index;
    uint64_t attempt_generation;
    uint64_t thermal_rng_draws;
    uint64_t stale_publication_count;
} fullmag_fdm_step_transaction_telemetry_v1;

#define FULLMAG_FDM_ENDPOINT_CACHE_TELEMETRY_ABI_V1 1u
typedef struct {
    uint32_t abi_version;
    uint32_t struct_size;
    uint32_t cache_identity_valid;
    uint32_t stats_valid;
    uint64_t accepted_state_revision;
    uint64_t accepted_time_bits;
    uint64_t source_revision;
    uint64_t field_revision;
    uint64_t transport_revision;
    uint64_t projection_policy_identity;
    uint64_t valid_field_mask;
    uint64_t refresh_request_count;
    uint64_t refresh_execution_count;
    uint64_t refresh_cache_hit_count;
    uint64_t invalidation_count;
    uint64_t stats_snapshot_request_count;
    uint64_t stats_snapshot_cache_hit_count;
    uint64_t field_snapshot_request_count;
    uint64_t field_snapshot_latency_total_ns;
    uint64_t field_snapshot_latency_max_ns;
    uint64_t exchange_evaluation_count;
    uint64_t demag_evaluation_count;
    uint64_t demag_forward_fft_count;
    uint64_t demag_inverse_fft_count;
    uint64_t effective_field_evaluation_count;
    uint64_t energy_reduction_count;
    uint64_t last_step_exchange_evaluation_count;
    uint64_t last_step_demag_evaluation_count;
    uint64_t last_step_demag_forward_fft_count;
    uint64_t last_step_demag_inverse_fft_count;
    uint64_t last_step_effective_field_evaluation_count;
    uint64_t last_step_energy_reduction_count;
} fullmag_fdm_endpoint_cache_telemetry_v1;

#if defined(__cplusplus)
static_assert(sizeof(fullmag_fdm_endpoint_cache_telemetry_v1) == 240,
              "endpoint cache telemetry v1 ABI size changed");
#endif

#define FULLMAG_FDM_ADAPTIVE_EXECUTION_TELEMETRY_ABI_V1 1u

typedef enum {
    FULLMAG_FDM_ADAPTIVE_CONTROL_NOT_APPLICABLE = 0,
    FULLMAG_FDM_ADAPTIVE_CONTROL_LEGACY_HOST_READBACK = 1,
    FULLMAG_FDM_ADAPTIVE_CONTROL_CUDA_CONDITIONAL_GRAPH = 2,
    FULLMAG_FDM_ADAPTIVE_CONTROL_CUDA_CONDITIONAL_GRAPH_BATCHED = 3,
} fullmag_fdm_adaptive_control_realization_v1;

typedef struct {
    uint32_t abi_version;
    uint32_t struct_size;
    fullmag_fdm_adaptive_control_realization_v1 realization;
    uint32_t accounting_valid;
    uint64_t graph_build_count;
    uint64_t graph_launch_count;
    uint64_t terminal_control_d2h_bytes;
    uint64_t terminal_control_host_sync_count;
    uint64_t step_completion_host_sync_count;
    uint64_t stats_none_host_sync_count;
} fullmag_fdm_adaptive_execution_telemetry_v1;

#if defined(__cplusplus)
static_assert(sizeof(fullmag_fdm_adaptive_execution_telemetry_v1) == 64,
              "adaptive execution telemetry v1 ABI size changed");
#endif

#define FULLMAG_FDM_PRECISION_POLICY_TELEMETRY_ABI_V1 1u

typedef enum {
    FULLMAG_FDM_PRECISION_POLICY_FULL_DOUBLE = 1,
    FULLMAG_FDM_PRECISION_POLICY_SINGLE_STORAGE_FP64_REDUCTION = 2,
} fullmag_fdm_precision_policy_realization_v1;

#define FULLMAG_FDM_PRECISION_POLICY_METRIC_IDENTITY (UINT64_C(1) << 0)

typedef struct {
    uint32_t abi_version;
    uint32_t struct_size;
    uint32_t accounting_valid;
    fullmag_fdm_precision storage_precision;
    fullmag_fdm_precision compute_precision;
    fullmag_fdm_precision fft_precision;
    fullmag_fdm_precision reduction_precision;
    fullmag_fdm_precision_policy_realization_v1 realization;
    uint64_t metric_valid_mask;
} fullmag_fdm_precision_policy_telemetry_v1;

#if defined(__cplusplus)
static_assert(sizeof(fullmag_fdm_precision_policy_telemetry_v1) == 40,
              "precision policy telemetry v1 ABI size changed");
#endif

#define FULLMAG_FDM_LOCAL_PIPELINE_TELEMETRY_ABI_V1 1u

typedef enum {
    FULLMAG_FDM_LOCAL_PIPELINE_POLICY_AUTO_SAFE = 1,
} fullmag_fdm_local_pipeline_policy_v1;

typedef enum {
    FULLMAG_FDM_LOCAL_PIPELINE_REALIZATION_NONE = 0,
    FULLMAG_FDM_LOCAL_PIPELINE_REALIZATION_DIRECT_FUSED = 1,
    FULLMAG_FDM_LOCAL_PIPELINE_REALIZATION_DIRECT_UNFUSED = 2,
    FULLMAG_FDM_LOCAL_PIPELINE_REALIZATION_CUDA_GRAPH_FUSED = 3,
    FULLMAG_FDM_LOCAL_PIPELINE_REALIZATION_CUDA_GRAPH_UNFUSED = 4,
    FULLMAG_FDM_LOCAL_PIPELINE_REALIZATION_MIXED = 5,
} fullmag_fdm_local_pipeline_realization_v1;

#define FULLMAG_FDM_LOCAL_PIPELINE_METRIC_IDENTITY (UINT64_C(1) << 0)
#define FULLMAG_FDM_LOCAL_PIPELINE_METRIC_DIRECT_SUBMISSIONS (UINT64_C(1) << 1)
#define FULLMAG_FDM_LOCAL_PIPELINE_METRIC_CAPTURED_NODES (UINT64_C(1) << 2)
#define FULLMAG_FDM_LOCAL_PIPELINE_METRIC_GRAPH_LIFECYCLE (UINT64_C(1) << 3)
#define FULLMAG_FDM_LOCAL_PIPELINE_METRIC_GRAPH_EXECUTIONS (UINT64_C(1) << 4)
#define FULLMAG_FDM_LOCAL_PIPELINE_METRIC_PROFILED_DRAM_BYTES (UINT64_C(1) << 5)
#define FULLMAG_FDM_LOCAL_PIPELINE_METRIC_PROFILED_LAUNCH_TIME (UINT64_C(1) << 6)
#define FULLMAG_FDM_LOCAL_PIPELINE_METRIC_PROFILED_OCCUPANCY (UINT64_C(1) << 7)

#define FULLMAG_FDM_LOCAL_PIPELINE_FEATURE_EXCHANGE_INPUT (UINT64_C(1) << 0)
#define FULLMAG_FDM_LOCAL_PIPELINE_FEATURE_DEMAG_INPUT (UINT64_C(1) << 1)
#define FULLMAG_FDM_LOCAL_PIPELINE_FEATURE_UNIFORM_ZEEMAN (UINT64_C(1) << 2)
#define FULLMAG_FDM_LOCAL_PIPELINE_FEATURE_STATIC_FIELD_PROFILE (UINT64_C(1) << 3)
#define FULLMAG_FDM_LOCAL_PIPELINE_FEATURE_OERSTED (UINT64_C(1) << 4)
#define FULLMAG_FDM_LOCAL_PIPELINE_FEATURE_ANISOTROPY (UINT64_C(1) << 5)
#define FULLMAG_FDM_LOCAL_PIPELINE_FEATURE_MAGNETOELASTIC (UINT64_C(1) << 6)
#define FULLMAG_FDM_LOCAL_PIPELINE_FEATURE_THERMAL (UINT64_C(1) << 7)
#define FULLMAG_FDM_LOCAL_PIPELINE_FEATURE_ZHANG_LI_STT (UINT64_C(1) << 8)
#define FULLMAG_FDM_LOCAL_PIPELINE_FEATURE_SLONCZEWSKI_STT (UINT64_C(1) << 9)
#define FULLMAG_FDM_LOCAL_PIPELINE_FEATURE_SOT (UINT64_C(1) << 10)
#define FULLMAG_FDM_LOCAL_PIPELINE_FEATURE_REGIONAL_FIELD_DRIVE (UINT64_C(1) << 11)

typedef struct {
    uint32_t abi_version;
    uint32_t struct_size;
    fullmag_fdm_local_pipeline_policy_v1 requested_policy;
    fullmag_fdm_local_pipeline_realization_v1 resolved_realization;
    fullmag_fdm_local_pipeline_realization_v1 executed_realization;
    uint32_t accounting_valid;
    fullmag_fdm_precision precision;
    fullmag_fdm_integrator integrator;
    uint64_t metric_valid_mask;
    uint64_t required_operator_mask;
    uint64_t active_feature_mask;
    uint64_t source_revision;
    uint64_t field_revision;
    uint64_t direct_fused_field_rhs_launch_count;
    uint64_t direct_unfused_effective_field_launch_count;
    uint64_t direct_unfused_rhs_launch_count;
    uint64_t captured_fused_field_rhs_node_count;
    uint64_t captured_unfused_effective_field_node_count;
    uint64_t captured_unfused_rhs_node_count;
    uint64_t graph_build_count;
    uint64_t graph_replay_count;
    uint64_t graph_recapture_count;
    uint64_t graph_attempt_execution_count;
    uint64_t graph_fused_field_rhs_execution_count;
    uint64_t graph_unfused_effective_field_execution_count;
    uint64_t graph_unfused_rhs_execution_count;
    uint64_t profiled_dram_read_bytes;
    uint64_t profiled_dram_write_bytes;
    uint64_t profiled_launch_time_ns;
    uint64_t profiled_achieved_occupancy_permyriad;
} fullmag_fdm_local_pipeline_telemetry_v1;

#if defined(__cplusplus)
static_assert(sizeof(fullmag_fdm_local_pipeline_telemetry_v1) == 208,
              "local pipeline telemetry v1 ABI size changed");
#endif

#define FULLMAG_FDM_GPU_WORKSPACE_TELEMETRY_ABI_V1 1u

#define FULLMAG_FDM_GPU_WORKSPACE_METRIC_IDENTITY (UINT64_C(1) << 0)
#define FULLMAG_FDM_GPU_WORKSPACE_METRIC_ALLOCATIONS (UINT64_C(1) << 1)
#define FULLMAG_FDM_GPU_WORKSPACE_METRIC_FFT_PLANS (UINT64_C(1) << 2)
#define FULLMAG_FDM_GPU_WORKSPACE_METRIC_FOOTPRINT (UINT64_C(1) << 3)
#define FULLMAG_FDM_GPU_WORKSPACE_METRIC_REVISIONS (UINT64_C(1) << 4)

/* Allocation and footprint metrics cover the LLG context workspace. The
 * separately owned GPU transport context accounts for its own memory. */
typedef struct {
    uint32_t abi_version;
    uint32_t struct_size;
    uint32_t accounting_valid;
    uint32_t setup_complete;
    fullmag_fdm_precision precision;
    fullmag_fdm_integrator integrator;
    uint64_t metric_valid_mask;
    uint64_t workspace_revision;
    uint64_t source_revision;
    uint64_t field_revision;
    uint64_t setup_device_allocation_count;
    uint64_t setup_device_allocation_bytes;
    uint64_t total_device_allocation_count;
    uint64_t total_device_allocation_bytes;
    uint64_t step_device_allocation_count;
    uint64_t step_device_allocation_bytes;
    uint64_t setup_fft_plan_creation_count;
    uint64_t total_fft_plan_creation_count;
    uint64_t step_fft_plan_creation_count;
    uint64_t prepared_fft_workspace_count;
    uint64_t workspace_bytes;
    uint64_t peak_vram_bytes;
    uint64_t observed_step_count;
} fullmag_fdm_gpu_workspace_telemetry_v1;

#if defined(__cplusplus)
static_assert(sizeof(fullmag_fdm_gpu_workspace_telemetry_v1) == 160,
              "GPU workspace telemetry v1 ABI size changed");
#endif

#define FULLMAG_FDM_ADAPTIVE_NUMERICS_TELEMETRY_ABI_V1 1u

typedef enum {
    FULLMAG_FDM_EMBEDDED_ERROR_PRE_PROJECTION_DIFFERENCE = 1,
} fullmag_fdm_embedded_error_semantics_v1;

typedef enum {
    FULLMAG_FDM_NORM_DEFECT_POST_PROJECTION_ABS_UNIT = 1,
    FULLMAG_FDM_NORM_DEFECT_PRE_PROJECTION_ABS_UNIT = 2,
} fullmag_fdm_norm_defect_semantics_v1;

typedef enum {
    FULLMAG_FDM_SPIN_ROTATION_ATTEMPT_GEODESIC_RADIANS = 1,
} fullmag_fdm_spin_rotation_semantics_v1;

typedef struct {
    uint32_t abi_version;
    uint32_t struct_size;
    fullmag_fdm_embedded_error_semantics_v1 embedded_error_semantics;
    fullmag_fdm_norm_defect_semantics_v1 norm_defect_semantics;
    fullmag_fdm_spin_rotation_semantics_v1 spin_rotation_semantics;
    uint32_t accounting_valid;
    uint64_t terminal_observation_count;
    uint64_t decision_comparison_count;
    uint64_t decision_divergence_count;
    double last_terminal_normalized_error;
    double last_terminal_max_norm_defect;
    double last_terminal_max_spin_rotation_radians;
    double max_attempt_normalized_error;
    double max_attempt_norm_defect;
    double max_attempt_spin_rotation_radians;
} fullmag_fdm_adaptive_numerics_telemetry_v1;

#if defined(__cplusplus)
static_assert(sizeof(fullmag_fdm_adaptive_numerics_telemetry_v1) == 96,
              "adaptive numerics telemetry v1 ABI size changed");
#endif

/* ── Device info ── */

typedef struct {
    char name[128];
    int  compute_capability_major;
    int  compute_capability_minor;
    int  driver_version;
    int  runtime_version;
} fullmag_fdm_device_info;

#define FULLMAG_FDM_EXECUTION_RECEIPT_ABI_V1 1u
#define FULLMAG_FDM_EXECUTION_RECEIPT_ABI_V2 2u

typedef enum {
#define FULLMAG_FDM_EXECUTION_CLASS_VALUE(name, value) name = value,
#define FULLMAG_FDM_EXECUTED_BACKEND_VALUE(name, value)
#define FULLMAG_FDM_OPERATOR_LOCATION_VALUE(name, value)
#define FULLMAG_FDM_OPERATOR_MASK_VALUE(name, value)
#include "fullmag_fdm_execution_receipt_v1_values.def"
#undef FULLMAG_FDM_OPERATOR_MASK_VALUE
#undef FULLMAG_FDM_OPERATOR_LOCATION_VALUE
#undef FULLMAG_FDM_EXECUTED_BACKEND_VALUE
#undef FULLMAG_FDM_EXECUTION_CLASS_VALUE
} fullmag_fdm_execution_class_v1;

typedef enum {
#define FULLMAG_FDM_EXECUTION_CLASS_VALUE(name, value)
#define FULLMAG_FDM_EXECUTED_BACKEND_VALUE(name, value) name = value,
#define FULLMAG_FDM_OPERATOR_LOCATION_VALUE(name, value)
#define FULLMAG_FDM_OPERATOR_MASK_VALUE(name, value)
#include "fullmag_fdm_execution_receipt_v1_values.def"
#undef FULLMAG_FDM_OPERATOR_MASK_VALUE
#undef FULLMAG_FDM_OPERATOR_LOCATION_VALUE
#undef FULLMAG_FDM_EXECUTED_BACKEND_VALUE
#undef FULLMAG_FDM_EXECUTION_CLASS_VALUE
} fullmag_fdm_executed_backend_v1;

typedef enum {
#define FULLMAG_FDM_EXECUTION_CLASS_VALUE(name, value)
#define FULLMAG_FDM_EXECUTED_BACKEND_VALUE(name, value)
#define FULLMAG_FDM_OPERATOR_LOCATION_VALUE(name, value) name = value,
#define FULLMAG_FDM_OPERATOR_MASK_VALUE(name, value)
#include "fullmag_fdm_execution_receipt_v1_values.def"
#undef FULLMAG_FDM_OPERATOR_MASK_VALUE
#undef FULLMAG_FDM_OPERATOR_LOCATION_VALUE
#undef FULLMAG_FDM_EXECUTED_BACKEND_VALUE
#undef FULLMAG_FDM_EXECUTION_CLASS_VALUE
} fullmag_fdm_operator_location_v1;

enum {
#define FULLMAG_FDM_EXECUTION_CLASS_VALUE(name, value)
#define FULLMAG_FDM_EXECUTED_BACKEND_VALUE(name, value)
#define FULLMAG_FDM_OPERATOR_LOCATION_VALUE(name, value)
#define FULLMAG_FDM_OPERATOR_MASK_VALUE(name, value) name = value,
#include "fullmag_fdm_execution_receipt_v1_values.def"
#undef FULLMAG_FDM_OPERATOR_MASK_VALUE
#undef FULLMAG_FDM_OPERATOR_LOCATION_VALUE
#undef FULLMAG_FDM_EXECUTED_BACKEND_VALUE
#undef FULLMAG_FDM_EXECUTION_CLASS_VALUE
};

typedef struct {
#define FULLMAG_FDM_EXECUTION_RECEIPT_FIELD(type, name, offset) type name;
#define FULLMAG_FDM_EXECUTION_RECEIPT_SIZE(size)
#include "fullmag_fdm_execution_receipt_v1_layout.def"
#undef FULLMAG_FDM_EXECUTION_RECEIPT_SIZE
#undef FULLMAG_FDM_EXECUTION_RECEIPT_FIELD
} fullmag_fdm_execution_receipt_v1;

typedef struct {
#define FULLMAG_FDM_EXECUTION_RECEIPT_FIELD(type, name, offset) type name;
#define FULLMAG_FDM_EXECUTION_RECEIPT_SIZE(size)
#include "fullmag_fdm_execution_receipt_v2_layout.def"
#undef FULLMAG_FDM_EXECUTION_RECEIPT_SIZE
#undef FULLMAG_FDM_EXECUTION_RECEIPT_FIELD
} fullmag_fdm_execution_receipt_v2;

typedef struct {
    uint64_t cell_count;
    uint32_t component_count; /* 3 for vectors, 1 for scalar fields */
    uint32_t scalar_bytes;    /* 4 for f32, 8 for f64 */
    fullmag_fdm_snapshot_scalar_type scalar_type;
} fullmag_fdm_snapshot_desc;

/* ── Opaque handle ── */

typedef struct fullmag_fdm_backend fullmag_fdm_backend;
typedef struct fullmag_fdm_plan_ingestion_v2 fullmag_fdm_plan_ingestion_v2;
typedef struct fullmag_fdm_field_snapshot fullmag_fdm_field_snapshot;
typedef struct fullmag_fdm_preview_snapshot fullmag_fdm_preview_snapshot;

/*
 * Append-only binding between a single-grid FP64 LLG context and an accepted
 * GPU M1 charge snapshot.  The record contains registry identities and solver
 * policy only: CUDA pointers, streams, and transport buffers remain owned by
 * the native GPU transport context.
 */
#if defined(__cplusplus)
#define FULLMAG_FDM_BINDING_ALIGN8 alignas(8)
#define FULLMAG_FDM_BINDING_ALIGN8_FIELD
#else
#define FULLMAG_FDM_BINDING_ALIGN8
#define FULLMAG_FDM_BINDING_ALIGN8_FIELD _Alignas(8)
#endif
typedef struct FULLMAG_FDM_BINDING_ALIGN8 fullmag_fdm_gpu_transport_llg_binding_v1 {
    FULLMAG_FDM_BINDING_ALIGN8_FIELD uint32_t abi_version;
    uint32_t struct_version;
    uint32_t struct_size;
    uint32_t reserved_flags;
    uint64_t required_features;
    uint64_t reserved0;
    fullmag_fdm_gpu_transport_context_handle_v1 transport_context;
    fullmag_fdm_gpu_charge_snapshot_handle_v1 charge_snapshot;
    uint64_t accepted_sequence;
    uint64_t source_revision;
    uint64_t operator_revision;
    double relative_tolerance;
    uint64_t max_iterations;
    uint64_t reserved1;
} fullmag_fdm_gpu_transport_llg_binding_v1;
#undef FULLMAG_FDM_BINDING_ALIGN8_FIELD
#undef FULLMAG_FDM_BINDING_ALIGN8

/* ── Functions ── */

/**
 * Check whether the CUDA FDM backend is compiled and a valid GPU is available.
 * Returns 1 if available, 0 otherwise.
 */
int fullmag_fdm_is_available(void);

/**
 * Configure a thread-local CUDA device ordinal override for FDM backend
 * availability probes and handle creation on the calling thread.
 * Explicit environment variables (`FULLMAG_FDM_GPU_INDEX`,
 * `FULLMAG_CUDA_DEVICE_INDEX`) take precedence over the thread-local override.
 * Passing a negative ordinal clears the thread-local override.
 */
void fullmag_fdm_set_thread_cuda_device(int32_t ordinal);

/** Return supported append-only FDM feature bits for ABI v1. */
uint64_t fullmag_fdm_capability_bits_v1(void);

/**
 * Legacy unversioned v1 compatibility entrypoint.
 * Create a backend handle from an executable plan.
 * Allocates device memory and uploads initial magnetization.
 * Returns NULL on failure; call fullmag_fdm_backend_last_error for details.
 */
fullmag_fdm_backend *fullmag_fdm_backend_create(
    const fullmag_fdm_plan_desc *plan);

/* Canonical versioned single-grid entrypoint preserving complete LLG policy. */
fullmag_fdm_backend *fullmag_fdm_backend_create_time_policy_v2(
    const fullmag_fdm_plan_desc_v2 *plan);

/*
 * Validate and ingest the exact supported v2 descriptor into a short-lived
 * ABI owner.  The owner stores plan-input fields only, owns no pointed-to
 * buffers, and must not outlive those caller-owned buffers.
 */
int fullmag_fdm_plan_ingestion_v2_create_checked(
    const fullmag_fdm_plan_desc_v2 *plan,
    fullmag_fdm_plan_ingestion_v2 **out_ingestion);

/*
 * Copy the ingested semantic fields into a caller-owned legacy receipt.  This
 * symbol is permanently limited to the historical 1384-byte prefix and never
 * writes the append-only extension.  Use the explicit sized form below when
 * a complete 1400-byte receipt is available.
 */
int fullmag_fdm_plan_ingestion_v2_receipt(
    const fullmag_fdm_plan_ingestion_v2 *ingestion,
    fullmag_fdm_plan_desc_v2 *out_receipt);

/* Explicit capacity form for callers that cannot initialize the output header. */
int fullmag_fdm_plan_ingestion_v2_receipt_sized(
    const fullmag_fdm_plan_ingestion_v2 *ingestion,
    fullmag_fdm_plan_desc_v2 *out_receipt,
    uint32_t out_receipt_size);

/* Destroy the plan-input owner.  No backend or hot-loop state is affected. */
void fullmag_fdm_plan_ingestion_v2_destroy(
    fullmag_fdm_plan_ingestion_v2 *ingestion);

/* Typed constructor. ABI rejection happens before backend allocation. */
int fullmag_fdm_backend_create_time_policy_v2_checked(
    const fullmag_fdm_plan_desc_v2 *plan,
    fullmag_fdm_backend **out_handle);

/* Same single-grid plan without the asynchronous live-preview pool.
 * Full field snapshots and synchronous preview reads remain available. */
int fullmag_fdm_backend_create_time_policy_v2_without_async_preview_checked(
    const fullmag_fdm_plan_desc_v2 *plan,
    fullmag_fdm_backend **out_handle);

/* Typed single-grid constructor with optional FP64 vdW/thermo/LLB extension.
 * Allows Ms_i == 0.0 on active paramagnetic cells at create time when
 * vdw_ext != NULL && vdw_ext->allow_zero_ms != 0. Rejects FP32 fail-closed
 * whenever any vdW/thermo/LLB feature is requested. */
int fullmag_fdm_backend_create_v3_checked(
    const fullmag_fdm_plan_desc_v2 *plan,
    const fullmag_fdm_vdw_thermo_llb_desc_v1 *vdw_ext,
    fullmag_fdm_backend **out_handle);

/* Same v3 single-grid constructor without the asynchronous live-preview pool. */
int fullmag_fdm_backend_create_v3_without_async_preview_checked(
    const fullmag_fdm_plan_desc_v2 *plan,
    const fullmag_fdm_vdw_thermo_llb_desc_v1 *vdw_ext,
    fullmag_fdm_backend **out_handle);

/* Single-grid initial-state observation. Requires full statistics. Call
 * snapshot_stats to evaluate the configured fields and reductions on CUDA,
 * then copy_field for the solver field. This handle cannot advance time. */
int fullmag_fdm_backend_create_static_probe_v1_checked(
    const fullmag_fdm_plan_desc_v2 *plan,
    fullmag_fdm_backend **out_handle);

/**
 * Create a backend handle from the v2 executable FDM plan descriptor.
 *
 * This entrypoint stages multilayer convolution plans without overloading the
 * legacy single-grid plan.  Supported staged v2 handles execute native CUDA
 * multilayer fixed-step Heun/RK4/RK23 slices with explicit per-layer field copy/upload and
 * demag-refresh entrypoints; unsupported v2 variants fail explicitly rather
 * than silently falling back to single-grid execution.
 */
fullmag_fdm_backend *fullmag_fdm_backend_create_v2(
    const fullmag_fdm_multilayer_plan_desc_v2 *plan);

/**
 * Enable periodic local XY seams for an aligned FP64 multilayer PG-BB plan.
 * Call immediately after create_v2, before configuring interactions or
 * evaluating fields. The supplied pair spectra must use the common XY
 * dimensions and twice the common Z dimension (open Z).
 * Each native axis wraps only when it spans the corresponding period.
 */
int fullmag_fdm_backend_set_multilayer_xy_periodic_v1(
    fullmag_fdm_backend *handle);

/*
 * Upload exact pre-normalized volume-weighted push CSR (P) and volume-adjoint
 * pull CSR (P*) for one v2 multilayer layer before the first evaluation.
 * Pull indices directly address the real-pitched FFT inverse output buffer.
 */
int fullmag_fdm_backend_set_multilayer_layer_volume_transfer_v1(
    fullmag_fdm_backend *handle,
    uint32_t layer_index,
    const uint64_t *push_offsets,
    const uint64_t *push_indices,
    const double *push_weights,
    uint64_t push_cell_count,
    uint64_t push_entry_count,
    const uint64_t *pull_offsets,
    const uint64_t *pull_indices,
    const double *pull_weights,
    uint64_t pull_cell_count,
    uint64_t pull_entry_count);

/*
 * Configure rotated interfacial DMI on a v2 multilayer handle.  This must be
 * called after fullmag_fdm_backend_create_v2 and before the first step.  The
 * operation is versioned and self-describing; the v2 multilayer descriptor
 * remains the historical 160-byte ABI.
 */
int fullmag_fdm_backend_set_rotated_interfacial_dmi_v1(
    fullmag_fdm_backend *handle,
    const fullmag_fdm_rotated_interfacial_dmi_desc_v1 *descriptor);

/* Apply sparse overrides by upload-order layer index, before the first step. */
int fullmag_fdm_backend_set_rotated_interfacial_dmi_layers_v1(
    fullmag_fdm_backend *handle,
    const fullmag_fdm_rotated_interfacial_dmi_layers_desc_v1 *descriptor);

/**
 * Configure single-grid FP64 spatial anisotropy axes before step 0.
 */
int fullmag_fdm_backend_set_spatial_material_fields_v1(
    fullmag_fdm_backend *handle,
    const fullmag_fdm_spatial_material_fields_desc_v1 *descriptor);

/**
 * Configure per-layer FP64 spatial material fields (Ms, A, alpha, Ku1, Ku2,
 * anisotropy axes, and exchange face stiffnesses) on a staged v2 multilayer
 * handle before step 0.
 */
int fullmag_fdm_backend_set_multilayer_spatial_material_fields_v1(
    fullmag_fdm_backend *handle,
    const fullmag_fdm_multilayer_spatial_material_fields_desc_v1 *descriptor);

/**
 * Configure single-grid FP64 curvilinear vdW 18-neighbor anisotropic exchange,
 * zero-Ms paramagnetic cell masking (including optional ms_field_override), and
 * singularity-free Brillouin-Landau LLB dynamics in R^3 before step 0.
 * Rejects FP32 fail-closed with FULLMAG_FDM_ERR_UNSUPPORTED.
 */
int fullmag_fdm_backend_set_vdw_thermo_llb_v1(
    fullmag_fdm_backend *handle,
    const fullmag_fdm_vdw_thermo_llb_desc_v1 *descriptor);

/**
 * Configure single-grid FP64 curvilinear Bond-Moriya interfacial DMI
 * (uniform arbitrary interface normal and/or per-cell d_i vector field)
 * before step 0. Rejects FP32 fail-closed.
 */
int fullmag_fdm_backend_set_curvilinear_dmi_v1(
    fullmag_fdm_backend *handle,
    const fullmag_fdm_curvilinear_dmi_desc_v1 *descriptor);

/**
 * Configure per-layer FP64 curvilinear Bond-Moriya interfacial DMI on a
 * staged v2 multilayer handle before step 0. Rejects FP32 fail-closed.
 */
int fullmag_fdm_backend_set_multilayer_curvilinear_dmi_v1(
    fullmag_fdm_backend *handle,
    const fullmag_fdm_multilayer_curvilinear_dmi_desc_v1 *descriptor);

/**
 * Configure Brown stochastic thermal sLLG (temperature and resolved seed) on a
 * staged FP64 v2 multilayer handle before step 0.
 */
int fullmag_fdm_backend_set_multilayer_thermal_v1(
    fullmag_fdm_backend *handle,
    const fullmag_fdm_multilayer_thermal_desc_v1 *descriptor);

/**
 * Configure MTJ multilayer interfaces (interlayer exchange, exchange bias,
 * interfacial PMA) on a v2 multilayer handle before the first step or energy
 * evaluation. All pointer fields inside descriptors must use host_read_only.
 */
int fullmag_fdm_backend_set_multilayer_mtj_v1(
    fullmag_fdm_backend *handle,
    const fullmag_fdm_mtj_iec_desc_v1 *iecs,
    uint32_t iec_count,
    const fullmag_fdm_mtj_eb_desc_v1 *ebs,
    uint32_t eb_count,
    const fullmag_fdm_mtj_ipma_desc_v1 *ipmas,
    uint32_t ipma_count);

/** Per-overlap IEC in descriptor-major, pair-major order. Both host arrays
 * contain exactly sum(iecs[i].base.pair_count) finite entries. The scalar
 * coefficients are replaced on every pair. Non-IEC terms retain v1 semantics.
 */
int fullmag_fdm_backend_set_multilayer_mtj_v2(
    fullmag_fdm_backend *handle,
    const fullmag_fdm_mtj_iec_desc_v1 *iecs,
    uint32_t iec_count,
    const fullmag_fdm_mtj_eb_desc_v1 *ebs,
    uint32_t eb_count,
    const fullmag_fdm_mtj_ipma_desc_v1 *ipmas,
    uint32_t ipma_count,
    uint64_t iec_pair_count,
    const double *iec_j1_j_per_m2,
    const double *iec_j2_j_per_m2);

/**
 * Configure multilayer MTJ FVM charge transport, MgO Robin tunnel barrier(s),
 * live VCMA bindings, InterfaceCppSTT, and dynamic multilayer Oersted kernels
 * + elevated field-line basis on a v2 FP64 multilayer handle before step 0.
 * All workspace and kernel buffers remain device-resident across warm steps.
 */
int fullmag_fdm_backend_set_multilayer_mtj_transport_v1(
    fullmag_fdm_backend *handle,
    const fullmag_fdm_mtj_transport_stack_desc_v1 *desc);

/**
 * Attach a stage-coupled ExternalCircuit index-1 DAE to a multilayer handle
 * that already has MTJ transport configured (called before step 0).
 */
int fullmag_fdm_backend_set_multilayer_mtj_circuit_v1(
    fullmag_fdm_backend *handle,
    const fullmag_fdm_mtj_circuit_attach_desc_v1 *desc);

/**
 * Reconfigure scalar circuit parameters, drive programs, lock-in window, and
 * optional uniform H_ext on a persistent multilayer handle between sweep points
 * without reallocating CUDA buffers or rebuilding cuFFT plans.
 */
int fullmag_fdm_backend_reconfigure_multilayer_mtj_circuit_v1(
    fullmag_fdm_backend *handle,
    const fullmag_fdm_mtj_circuit_attach_desc_v1 *desc,
    const double *external_field_am_opt,
    int reset_lockin,
    int reset_reactive_state);

/**
 * Copy bounded MTJ electrical stage state, derived electrical observables,
 * and dielectric breakdown telemetry at observation/checkpoint cadences.
 * Any output pointer may be NULL if not requested.
 */
int fullmag_fdm_backend_get_multilayer_mtj_electrical_v1(
    fullmag_fdm_backend *handle,
    fullmag_mtj_circuit_stage_state_v1 *out_stage_state,
    fullmag_mtj_electrical_observables_v1 *out_observables,
    fullmag_fdm_mtj_breakdown_info_v1 *out_breakdown);

/**
 * Restore the device-resident ExternalCircuit stage state (including lock-in
 * accumulators) from a checkpoint record.
 */
int fullmag_fdm_backend_set_multilayer_mtj_circuit_state_v1(
    fullmag_fdm_backend *handle,
    const fullmag_mtj_circuit_stage_state_v1 *state);

/**
 * Copy a v2 multilayer layer's non-variational total Oersted field H_oe [A/m]
 * from device to host as f64 AoS (length == 3 * layer native cell count).
 */
int fullmag_fdm_backend_copy_layer_h_oersted_f64(
    fullmag_fdm_backend *handle,
    uint32_t layer_index,
    double *out_xyz,
    uint64_t out_len);

/**
 * Configure device-resident MTJ electrical & online polarity-agnostic vortex
 * core observable reductions on a prepared v2 multilayer handle before step 0.
 * Allocates all bounded reduction & pinned scalar bounce buffers once at setup.
 */
int fullmag_fdm_backend_configure_mtj_observables_v1(
    fullmag_fdm_backend *handle,
    const fullmag_mtj_vortex_tracker_config_v1 *config);

/**
 * Execute device-resident FP64 reductions and copy bounded scalar records
 * (128 B electrical and/or 80 B vortex core state + core-local energy) from
 * device to host with zero full-vector transfers. Either output pointer may be
 * NULL, but not both.
 */
int fullmag_fdm_backend_snapshot_mtj_observables_v1(
    fullmag_fdm_backend *handle,
    fullmag_mtj_electrical_observables_v1 *out_electrical,
    fullmag_vortex_core_state_v1 *out_vortex);

/**
 * Configure variable-dz multilayer Tier-2 3D coupled (Phi, mu_s) Valet-Fert
 * + MixingConductance + SML + Broken-H1 Robin tunnel barrier spin transport
 * (cuDSS direct LU) on a staged FP64 v2 multilayer handle before step 0.
 */
int fullmag_fdm_backend_set_multilayer_tier2_transport_v1(
    fullmag_fdm_backend *handle,
    const fullmag_fdm_tier2_transport_desc_v1 *desc);

/**
 * Solve or evaluate the attached multilayer Tier-2 transport problem at
 * `evaluation_time_s` using the current device magnetization fields and
 * copy observation-cadence potentials/torques/observables/telemetry to host.
 */
int fullmag_fdm_backend_evaluate_multilayer_tier2_transport_v1(
    fullmag_fdm_backend *handle,
    double evaluation_time_s,
    double *out_potential_v,
    uint64_t potential_len,
    double *out_mu_s_xyz,
    uint64_t mu_s_len,
    double *out_torque_g_xyz,
    uint64_t torque_len,
    fullmag_fdm_tier2_interface_obs_v1 *out_iface_obs,
    uint64_t iface_obs_len,
    fullmag_fdm_tier2_telemetry_v1 *out_telemetry);

/**
 * Compute and copy multilayer Tier-2 diagnostics and execution telemetry
 * from the latest stage solve without triggering warm-step transfers.
 */
int fullmag_fdm_backend_get_multilayer_tier2_telemetry_v1(
    fullmag_fdm_backend *handle,
    fullmag_fdm_tier2_interface_obs_v1 *out_iface_obs,
    uint64_t iface_obs_len,
    fullmag_fdm_tier2_telemetry_v1 *out_telemetry);

int fullmag_fdm_backend_set_stats_policy_v1(
    fullmag_fdm_backend *handle,
    const fullmag_fdm_stats_policy_v1 *policy);

/** Upload a cell-wise profile as static external H_ext [A/m].
 * The legacy descriptor keeps the wire layout stable; this role setter is
 * intentionally a separate versioned operation and is valid only for a
 * non-cylindrical single-grid profile. It does not set the Oersted role.
 */
int fullmag_fdm_backend_set_static_external_field_f64(
    fullmag_fdm_backend *handle,
    const double *field_xyz,
    uint64_t field_len);

/* Reconfigure uniform H_ext, precession, and stage/adaptive timestep controls
 * on a persistent single-grid or non-circuit multilayer v2 handle between
 * hysteresis field points / settle steps without tearing down CUDA allocations,
 * cuFFT plans, or demag kernels. Invalidates FSAL, BB, integrator, and
 * observable caches while keeping the resident device magnetization `m` intact.
 */
int fullmag_fdm_backend_reconfigure_hysteresis_stage_v1(
    fullmag_fdm_backend *handle,
    const fullmag_fdm_hysteresis_stage_config_v1 *config);

/* Update uniform Gilbert damping `alpha` in-place on a persistent single-grid
 * handle without tearing down CUDA allocations or cuFFT plans. Rejects handles
 * configured with a per-cell `alpha_field`. No-op when `alpha` is unchanged.
 */
int fullmag_fdm_backend_set_uniform_damping_v1(
    fullmag_fdm_backend *handle,
    double alpha);

/* Update per-layer uniform Gilbert damping `alphas[0..layer_count]` in-place on
 * a persistent multilayer v2 handle without tearing down CUDA allocations or
 * cuFFT plans. Rejects layers configured with a per-cell `alpha_field`.
 */
int fullmag_fdm_backend_set_multilayer_layer_damping_v1(
    fullmag_fdm_backend *handle,
    const double *alphas,
    uint32_t layer_count);

/* ── Hysteresis Supervisor (Zero-Rebuild GPU Ring Buffer, Perturbation & Thermal Toggle) ── */

#define FULLMAG_FDM_SUPERVISOR_MAX_RING_SLOTS 5u
#define FULLMAG_FDM_SUPERVISOR_PERTURB_RANDOM_TRANSVERSE (1u << 0)
#define FULLMAG_FDM_SUPERVISOR_PERTURB_LOW_K_PERIODIC    (1u << 1)

/* Pre-allocate `slot_count` device ring-buffer slots ONCE during session setup
 * (0..=FULLMAG_FDM_SUPERVISOR_MAX_RING_SLOTS; 0 is a clean no-op). Supports
 * both single-grid (FP32/FP64) and multilayer v2 handles. Counts allocated
 * VRAM under setup allocations so step_device_allocation_count stays 0.
 */
int fullmag_fdm_backend_supervisor_alloc_ring_v1(
    fullmag_fdm_backend *handle,
    uint32_t slot_count);

/* Async D2D copy of current device magnetization `d_m` into `ring[slot]`
 * (single-grid or all layers of a multilayer v2 handle). Zero host transfers.
 */
int fullmag_fdm_backend_supervisor_save_slot_v1(
    fullmag_fdm_backend *handle,
    uint32_t slot);

/* Async D2D copy of `ring[slot]` back into `d_m`, resetting BB/FSAL/ABM/adaptive
 * integrator history and invalidating cached endpoint/observable state.
 */
int fullmag_fdm_backend_supervisor_restore_slot_v1(
    fullmag_fdm_backend *handle,
    uint32_t slot);

/* Fused in-place CUDA kernel applying deterministic Philox-4x32-10 transverse
 * perturbation `(e1, e2) ⊥ m` (mode_flags & 1) and/or low-k PBC-compatible
 * spatial modes (mode_flags & 2) directly on `d_m`. Strictly skips inactive
 * (`active_mask == 0`), zero-Ms, and frozen (`frozen_mask != 0`) cells, then
 * re-normalizes `m` in matching storage precision and invalidates caches.
 */
int fullmag_fdm_backend_supervisor_perturb_v1(
    fullmag_fdm_backend *handle,
    double angle_rad,
    uint32_t mode_flags,
    uint64_t seed);

/* Pre-allocate `thermal_noise` device buffer(s) ONCE during setup while keeping
 * `temperature == 0.0`, so subsequent runtime `set_thermal_v1` toggles perform
 * zero device allocations inside the hysteresis sweep.
 */
int fullmag_fdm_backend_supervisor_prepare_thermal_v1(
    fullmag_fdm_backend *handle);

/* In-place runtime thermal bath toggle (single-grid FP32/FP64 & multilayer FP64).
 * `temperature_k == 0.0` disables thermal kernel launches with 0 runtime cost
 * while retaining pre-allocated buffers. `temperature_k > 0.0` activates Brown
 * noise on the pre-allocated buffer(s) with `thermal_seed` (zero allocations).
 */
int fullmag_fdm_backend_set_thermal_v1(
    fullmag_fdm_backend *handle,
    double temperature_k,
    uint64_t thermal_seed);

/* Bind the first thermal interval before stepping, independently of local time. */
int fullmag_fdm_backend_set_thermal_interval_offset_v1(
    fullmag_fdm_backend *handle, uint64_t interval_offset);

/* In-place integrator switch without reallocating stage buffers or cuFFT plans.
 * Always permits switching to FULLMAG_FDM_INTEGRATOR_HEUN (for fixed-step sLLG
 * thermal kicks) or to any integrator whose stage buffers were pre-allocated
 * during session creation. Resets integrator/FSAL/BB history and caches.
 */
int fullmag_fdm_backend_set_integrator_v1(
    fullmag_fdm_backend *handle,
    fullmag_fdm_integrator integrator);

/* Upload resolved cell-wise regional H-field bases and their time envelopes.
 * The operation is valid before the first solver step and owns device copies
 * after return. It is intentionally separate from the legacy plan descriptor.
 */
int fullmag_fdm_backend_set_regional_field_drives_v1(
    fullmag_fdm_backend *handle,
    const fullmag_fdm_regional_field_drive_desc_v1 *drives,
    uint32_t drive_count);
int fullmag_fdm_backend_set_regional_field_drives_v2(
    fullmag_fdm_backend *handle,
    const fullmag_fdm_regional_field_drive_desc_v2 *drives,
    uint32_t drive_count);
/* v3 also accepts HOST_MULTIPLIER drives; check
 * FULLMAG_FDM_CAPABILITY_HOST_MULTIPLIER_DRIVES_V1 first. */
int fullmag_fdm_backend_set_regional_field_drives_v3(
    fullmag_fdm_backend *handle,
    const fullmag_fdm_regional_field_drive_desc_v3 *drives,
    uint32_t drive_count);
/* The library's interpreter of fullmag_time_expr.v1 (for cross-checks with
 * the Rust interpreter); NaN for a malformed program. */
double fullmag_fdm_time_expression_eval_v1(const double *code, uint64_t len, double t_s);

/**
 * Execute one time step of length dt_seconds using the configured integrator.
 * For DP45: dt_seconds is the initial step size; adaptive stepping may adjust it.
 * On success, writes diagnostics to *out_stats and returns FULLMAG_FDM_OK.
 */
int fullmag_fdm_backend_step(
    fullmag_fdm_backend    *handle,
    double                  dt_seconds,
    fullmag_fdm_step_stats *out_stats);

/*
 * Interruptible single-step RK45 for a prescribed-strain stage end below
 * dt_min. Accepts a normal controller proposal and a stage-local end, never
 * an output time or an interior drive event. The stats remain untouched on
 * failure. Time-dependent drives retain ordinary per-stage evaluation.
 */
int fullmag_fdm_backend_step_rk45_single_stage_end_v1(
    fullmag_fdm_backend *handle,
    double proposed_dt_seconds,
    double stage_end_time_seconds,
    fullmag_fdm_step_stats *out_stats);

/*
 * Execute a bounded, atomic batch of adaptive CUDA steps through one terminal
 * D2H/synchronization boundary. This API is valid only for stats-none,
 * single-grid RK23/RK45 configurations accepted by device-loop preflight.
 * On failure the complete batch is rolled back and *out_count remains zero.
 */
int fullmag_fdm_backend_step_adaptive_batch_v1(
    fullmag_fdm_backend *handle,
    double initial_dt_seconds,
    double target_time_seconds,
    uint32_t max_steps,
    fullmag_fdm_adaptive_batch_step_v1 *out_steps,
    uint32_t capacity,
    uint32_t *out_count);

/*
 * One physical RK45 endpoint, for static prescribed strain on a single CUDA
 * grid. The proposal must satisfy the original policy and the strictly
 * positive remainder must be below dt_min. No retry or extension is allowed.
 * The accepted record is written only on success. A failure leaves earlier
 * batches committed. Never use an output deadline as the stage end.
 */
int fullmag_fdm_backend_step_rk45_stage_end_v1(
    fullmag_fdm_backend *handle,
    double proposed_dt_seconds,
    double stage_end_time_seconds,
    fullmag_fdm_adaptive_batch_step_v1 *out_step);

/*
 * Copy the completed adaptive-attempt trace in one observation-time D2H batch.
 * A NULL output with capacity zero queries the required record count. The trace
 * belongs to the most recent public step and is empty for fixed-step methods.
 */
int fullmag_fdm_backend_copy_adaptive_attempts_v1(
    fullmag_fdm_backend *handle,
    fullmag_fdm_adaptive_attempt_v1 *out_attempts,
    uint32_t capacity,
    uint32_t *out_count);

/* Caller initializes abi_version and struct_size. Invalid headers leave output unchanged. */
int fullmag_fdm_backend_get_fsal_telemetry_v1(
    fullmag_fdm_backend *handle,
    fullmag_fdm_fsal_telemetry_v1 *out_telemetry);

int fullmag_fdm_backend_get_fsal_telemetry_v2(
    fullmag_fdm_backend *handle,
    fullmag_fdm_fsal_telemetry_v2 *out_telemetry);

int fullmag_fdm_backend_get_step_transaction_telemetry_v1(
    fullmag_fdm_backend *handle,
    fullmag_fdm_step_transaction_telemetry_v1 *out_telemetry);

int fullmag_fdm_backend_get_endpoint_cache_telemetry_v1(
    fullmag_fdm_backend *handle,
    fullmag_fdm_endpoint_cache_telemetry_v1 *out_telemetry);

/* Caller initializes abi_version and struct_size. */
int fullmag_fdm_backend_get_adaptive_execution_telemetry_v1(
    fullmag_fdm_backend *handle,
    fullmag_fdm_adaptive_execution_telemetry_v1 *out_telemetry);

int fullmag_fdm_backend_get_precision_policy_telemetry_v1(
    fullmag_fdm_backend *handle,
    fullmag_fdm_precision_policy_telemetry_v1 *out_telemetry);

int fullmag_fdm_backend_get_local_pipeline_telemetry_v1(
    fullmag_fdm_backend *handle,
    fullmag_fdm_local_pipeline_telemetry_v1 *out_telemetry);

int fullmag_fdm_backend_get_gpu_workspace_telemetry_v1(
    fullmag_fdm_backend *handle,
    fullmag_fdm_gpu_workspace_telemetry_v1 *out_telemetry);

int fullmag_fdm_backend_get_adaptive_numerics_telemetry_v1(
    fullmag_fdm_backend *handle,
    fullmag_fdm_adaptive_numerics_telemetry_v1 *out_telemetry);

/* Bind/unbind the stage-wise GPU transport torque source for Heun or RK4. */
int fullmag_fdm_context_bind_gpu_transport_v1(
    fullmag_fdm_backend *handle,
    const fullmag_fdm_gpu_transport_llg_binding_v1 *binding);

/* An authenticated idle binding is released even if its final audit import
 * fails. In that case the function returns FULLMAG_FDM_ERR_INVALID. */
int fullmag_fdm_context_unbind_gpu_transport_v1(
    fullmag_fdm_backend *handle);

int fullmag_fdm_backend_set_interrupt_poll(
    fullmag_fdm_backend *handle,
    fullmag_fdm_interrupt_poll_fn poll_fn,
    void *user_data);

/**
 * Copy a field observable from device to host as f64.
 * out_xyz must point to at least out_len doubles (= 3 * cell_count).
 */
int fullmag_fdm_backend_copy_field_f64(
    fullmag_fdm_backend   *handle,
    fullmag_fdm_observable observable,
    double                *out_xyz,
    uint64_t               out_len);

/**
 * Copy a field observable from device to host as f32.
 * out_xyz must point to at least out_len floats (= 3 * cell_count).
 */
int fullmag_fdm_backend_copy_field_f32(
    fullmag_fdm_backend   *handle,
    fullmag_fdm_observable observable,
    float                 *out_xyz,
    uint64_t               out_len);

/**
 * Copy a per-cell scalar energy-density observable from device to host as f64.
 * `out_len` must equal the backend cell count. Only EDEN_* observables are
 * valid; scalar values use the canonical unit J/m^3.
 */
int fullmag_fdm_backend_copy_scalar_field_f64(
    fullmag_fdm_backend   *handle,
    fullmag_fdm_observable observable,
    double                *out_values,
    uint64_t               out_len);

/** Copy a per-cell scalar energy-density observable from device to host as f32. */
int fullmag_fdm_backend_copy_scalar_field_f32(
    fullmag_fdm_backend   *handle,
    fullmag_fdm_observable observable,
    float                 *out_values,
    uint64_t               out_len);

/**
 * Copy a v2 multilayer layer field observable from device to host as f64.
 * Supports FULLMAG_FDM_OBSERVABLE_M, FULLMAG_FDM_OBSERVABLE_H_EX,
 * FULLMAG_FDM_OBSERVABLE_H_DEMAG, FULLMAG_FDM_OBSERVABLE_H_DMI,
 * FULLMAG_FDM_OBSERVABLE_H_ANI, FULLMAG_FDM_OBSERVABLE_H_EXT,
 * and FULLMAG_FDM_OBSERVABLE_H_EFF.
 * out_xyz length must be 3 * the selected layer native cell count.
 */
int fullmag_fdm_backend_copy_layer_field_f64(
    fullmag_fdm_backend   *handle,
    uint32_t               layer_index,
    fullmag_fdm_observable observable,
    double                *out_xyz,
    uint64_t               out_len);

/**
 * Copy a v2 multilayer layer field observable from device to host as f32.
 * Supports FULLMAG_FDM_OBSERVABLE_M, FULLMAG_FDM_OBSERVABLE_H_EX,
 * FULLMAG_FDM_OBSERVABLE_H_DEMAG, FULLMAG_FDM_OBSERVABLE_H_DMI,
 * FULLMAG_FDM_OBSERVABLE_H_ANI, FULLMAG_FDM_OBSERVABLE_H_EXT,
 * and FULLMAG_FDM_OBSERVABLE_H_EFF.
 * out_xyz length must be 3 * the selected layer native cell count.
 */
int fullmag_fdm_backend_copy_layer_field_f32(
    fullmag_fdm_backend   *handle,
    uint32_t               layer_index,
    fullmag_fdm_observable observable,
    float                 *out_xyz,
    uint64_t               out_len);

/**
 * Copy a downsampled preview of a field observable from device to host as f64.
 * The preview grid is defined by preview_nx * preview_ny * preview_nz bins.
 * For each preview bin the backend returns the arithmetic average of the source
 * cells that fall into that bin, matching the runner/UI preview semantics.
 */
int fullmag_fdm_backend_copy_field_preview_f64(
    fullmag_fdm_backend   *handle,
    fullmag_fdm_observable observable,
    uint32_t               preview_nx,
    uint32_t               preview_ny,
    uint32_t               preview_nz,
    uint32_t               z_origin,
    uint32_t               z_stride,
    double                *out_xyz,
    uint64_t               out_len);

/**
 * Copy a downsampled preview of a field observable from device to host as f32.
 * The preview grid is defined by preview_nx * preview_ny * preview_nz bins.
 */
int fullmag_fdm_backend_copy_field_preview_f32(
    fullmag_fdm_backend   *handle,
    fullmag_fdm_observable observable,
    uint32_t               preview_nx,
    uint32_t               preview_ny,
    uint32_t               preview_nz,
    uint32_t               z_origin,
    uint32_t               z_stride,
    float                 *out_xyz,
    uint64_t               out_len);

/**
 * Begin an asynchronous binary field snapshot.
 *
 * The snapshot owns its own device staging buffers and pinned host buffer.
 * The payload layout exposed by `fullmag_fdm_field_snapshot_wait` is
 * component-major SoA for vector observables:
 *   [x0..xN-1, y0..yN-1, z0..zN-1]
 * Scalar EDEN_* observables contain one component: [value0..valueN-1].
 *
 * This call schedules:
 *   1. device-to-device snapshot staging on the backend compute/default stream,
 *   2. device-to-host transfer to pinned memory on a dedicated snapshot stream.
 *
 * The returned snapshot handle can be waited on and consumed from another
 * host thread without needing any further backend interaction.
 */
fullmag_fdm_field_snapshot *fullmag_fdm_backend_begin_field_snapshot(
    fullmag_fdm_backend   *handle,
    fullmag_fdm_observable observable);

/**
 * Begin an asynchronous downsampled preview snapshot.
 *
 * The payload layout exposed by `fullmag_fdm_preview_snapshot_wait` matches
 * `fullmag_fdm_backend_copy_field_preview_*`:
 *   [x0,y0,z0, x1,y1,z1, ...]
 *
 * The snapshot owns a private device preview buffer plus pinned host storage.
 * Device downsampling is scheduled on the backend compute/default stream,
 * then the device-to-host transfer continues on a dedicated preview stream.
 */
fullmag_fdm_preview_snapshot *fullmag_fdm_backend_begin_preview_snapshot(
    fullmag_fdm_backend   *handle,
    fullmag_fdm_observable observable,
    uint32_t               preview_nx,
    uint32_t               preview_ny,
    uint32_t               preview_nz,
    uint32_t               z_origin,
    uint32_t               z_stride);

/**
 * Wait for an asynchronous snapshot to complete and expose the pinned payload.
 *
 * On success:
 *   - `*out_data` points to the SoA payload owned by `snapshot`,
 *   - `*out_len_bytes` is the total payload byte length,
 *   - `*out_desc` describes dtype and logical vector shape.
 *
 * The returned pointer stays valid until `fullmag_fdm_field_snapshot_destroy`.
 */
int fullmag_fdm_field_snapshot_wait(
    fullmag_fdm_field_snapshot *snapshot,
    const void               **out_data,
    uint64_t                  *out_len_bytes,
    fullmag_fdm_snapshot_desc *out_desc);

/**
 * Wait for an asynchronous preview snapshot to complete and expose the payload.
 */
int fullmag_fdm_preview_snapshot_wait(
    fullmag_fdm_preview_snapshot *snapshot,
    const void                 **out_data,
    uint64_t                    *out_len_bytes,
    fullmag_fdm_snapshot_desc   *out_desc);

/**
 * Destroy an asynchronous field snapshot handle.
 * Safe to call with NULL.
 */
void fullmag_fdm_field_snapshot_destroy(
    fullmag_fdm_field_snapshot *snapshot);

/**
 * Destroy an asynchronous preview snapshot handle.
 * Safe to call with NULL.
 */
void fullmag_fdm_preview_snapshot_destroy(
    fullmag_fdm_preview_snapshot *snapshot);

/**
 * Replace the backend magnetization state from host-side f64 AoS storage.
 * This does not advance time; call `fullmag_fdm_backend_refresh_observables`
 * afterwards to recompute H_ex / H_demag / H_eff for the uploaded state.
 */
int fullmag_fdm_backend_upload_magnetization_f64(
    fullmag_fdm_backend   *handle,
    const double          *m_xyz,
    uint64_t               len);

/**
 * Replace the backend magnetization state from host-side f32 AoS storage.
 * This does not advance time; call `fullmag_fdm_backend_refresh_observables`
 * afterwards to recompute H_ex / H_demag / H_eff for the uploaded state.
 */
int fullmag_fdm_backend_upload_magnetization_f32(
    fullmag_fdm_backend   *handle,
    const float           *m_xyz,
    uint64_t               len);

/**
 * Query/export/import an exact FP64 single-grid LLG continuation checkpoint.
 *
 * These calls are explicit checkpoint boundaries and may perform synchronous
 * device/host transfers. Import is accepted only by a fresh, matching context.
 * The opaque payload includes the accepted magnetization and all integrator
 * history needed for bitwise continuation.
 */
int fullmag_fdm_backend_llg_checkpoint_query_size_v1(
    fullmag_fdm_backend *handle,
    uint64_t *out_required_bytes);

int fullmag_fdm_backend_llg_checkpoint_export_v1(
    fullmag_fdm_backend *handle,
    void *destination,
    uint64_t exact_capacity,
    fullmag_fdm_llg_checkpoint_info_v1 *out_info);

int fullmag_fdm_backend_llg_checkpoint_import_v1(
    fullmag_fdm_backend *handle,
    const void *source,
    uint64_t exact_bytes,
    const fullmag_fdm_llg_checkpoint_info_v1 *expected_info);

int fullmag_fdm_backend_llg_checkpoint_query_size_v2(
    fullmag_fdm_backend *handle,
    uint64_t *out_required_bytes);

int fullmag_fdm_backend_llg_checkpoint_export_v2(
    fullmag_fdm_backend *handle,
    void *destination,
    uint64_t exact_capacity,
    fullmag_fdm_llg_checkpoint_info_v2 *out_info);

int fullmag_fdm_backend_llg_checkpoint_import_v2(
    fullmag_fdm_backend *handle,
    const void *source,
    uint64_t exact_bytes,
    const fullmag_fdm_llg_checkpoint_info_v2 *expected_info);

int fullmag_fdm_backend_set_checkpoint_execution_identity_v3(
    fullmag_fdm_backend *handle,
    const fullmag_fdm_checkpoint_execution_identity_v3 *identity);

int fullmag_fdm_backend_get_workspace_dependency_identity_v1(
    fullmag_fdm_backend *handle,
    fullmag_fdm_workspace_dependency_identity_v1 *out_identity);

int fullmag_fdm_backend_llg_checkpoint_query_size_v3(
    fullmag_fdm_backend *handle,
    uint64_t *out_required_bytes);

int fullmag_fdm_backend_llg_checkpoint_export_v3(
    fullmag_fdm_backend *handle,
    void *destination,
    uint64_t exact_capacity,
    fullmag_fdm_llg_checkpoint_info_v3 *out_info);

int fullmag_fdm_backend_llg_checkpoint_import_v3(
    fullmag_fdm_backend *handle,
    const void *source,
    uint64_t exact_bytes,
    const fullmag_fdm_llg_checkpoint_info_v3 *expected_info);

int fullmag_fdm_backend_llg_checkpoint_query_size_v4(
    fullmag_fdm_backend *handle,
    uint64_t *out_required_bytes);

int fullmag_fdm_backend_llg_checkpoint_export_v4(
    fullmag_fdm_backend *handle,
    void *destination,
    uint64_t exact_capacity,
    fullmag_fdm_llg_checkpoint_info_v4 *out_info);

int fullmag_fdm_backend_llg_checkpoint_import_v4(
    fullmag_fdm_backend *handle,
    const void *source,
    uint64_t exact_bytes,
    const fullmag_fdm_llg_checkpoint_info_v4 *expected_info);

/**
 * Replace one v2 multilayer layer magnetization from host-side f64 AoS storage.
 * This does not advance time; refresh native multilayer demag before copying
 * H_DEMAG for the uploaded state.
 */
int fullmag_fdm_backend_upload_layer_magnetization_f64(
    fullmag_fdm_backend   *handle,
    uint32_t               layer_index,
    const double          *m_xyz,
    uint64_t               len);

/**
 * Replace one v2 multilayer layer magnetization from host-side f32 AoS storage.
 * This does not advance time; refresh native multilayer demag before copying
 * H_DEMAG for the uploaded state.
 */
int fullmag_fdm_backend_upload_layer_magnetization_f32(
    fullmag_fdm_backend   *handle,
    uint32_t               layer_index,
    const float           *m_xyz,
    uint64_t               len);

/** FP64 resident multilayer PG-BB scalar/vector operation. 20 doubles/layer.
 * op: 0 refresh/evaluate, 1 capture accepted, 2 normalized trial, 3 restore.
 * op 2 returns changed/invalid cell counts in slots 18/19 (others zero);
 * invalid normalization is a backtrack request and never reaches field evaluation.
 * No operation advances physical time or publishes an accepted solver step.
 */
int fullmag_fdm_backend_multilayer_bb(
    fullmag_fdm_backend *handle, uint32_t op, double lambda,
    double *layer_scalars, uint64_t scalar_count);

/**
 * Per-layer scalar observable summary reduced directly on GPU without
 * downloading full 3D vector fields to the host.
 *
 * Fixed 128-byte POD layout (15 IEEE-754 doubles + 1 uint64_t).
 */
typedef struct fullmag_fdm_multilayer_layer_scalars_v1 {
    double   e_ex;              /* Exchange energy [J] */
    double   e_demag;           /* Demagnetization energy [J] */
    double   e_ext;             /* External/Zeeman energy [J] */
    double   e_ani;             /* Anisotropy energy [J] (uniaxial + cubic) */
    double   e_dmi;             /* Total DMI energy [J] (interfacial + bulk + rotated) */
    double   e_rotated_dmi;     /* Rotated interfacial DMI energy [J] */
    double   e_total;           /* Total energy [J] = e_ex + e_demag + e_ext + e_ani + e_dmi */
    double   mx;                /* Mean mx over active cells */
    double   my;                /* Mean my over active cells */
    double   mz;                /* Mean mz over active cells */
    double   m_weight;          /* Sum(V_cell * Ms) over active cells [A*m^2] */
    double   max_torque_apm;    /* max |m x H_eff| over active cells [A/m] */
    double   max_rhs_per_s;     /* max |dm/dt| over active (non-frozen) cells [1/s] */
    double   max_h_eff;         /* max |H_eff| over active cells [A/m] */
    double   max_h_demag;       /* max |H_demag| over active cells [A/m] */
    uint64_t active_cell_count; /* Active cell count in this layer/region */
} fullmag_fdm_multilayer_layer_scalars_v1;

/**
 * Reduce per-layer scalar metrics (average m, energies, max_torque, max_rhs,
 * max_h_eff, max_h_demag) directly on GPU into `out_layers[0..layer_count)`.
 *
 * Supports both staged v2 multilayer handles (`layer_count == plan.layer_count`)
 * and single-grid native-stacked handles with `region_mask` (`region_id = 1..layer_count`).
 * Reuses cached endpoint fields when already fresh; downloads only `layer_count * 128` bytes.
 */
int fullmag_fdm_multilayer_snapshot_scalars_v1(
    fullmag_fdm_backend                     *handle,
    fullmag_fdm_multilayer_layer_scalars_v1 *out_layers,
    uint32_t                                 layer_count);

/** Also write each layer's magnetoelastic energy in J to out_e_mel[0..layer_count). */
int fullmag_fdm_multilayer_snapshot_scalars_v2(
    fullmag_fdm_backend                     *handle,
    fullmag_fdm_multilayer_layer_scalars_v1 *out_layers,
    uint32_t                                 layer_count,
    double                                  *out_e_mel);

#define FULLMAG_FDM_SINGLE_LAYER_BB_OP_EVALUATE 0u
#define FULLMAG_FDM_SINGLE_LAYER_BB_OP_CAPTURE  1u
#define FULLMAG_FDM_SINGLE_LAYER_BB_OP_TRIAL    2u
#define FULLMAG_FDM_SINGLE_LAYER_BB_OP_RESTORE  3u
#define FULLMAG_FDM_SINGLE_LAYER_BB_OP_NCG_RESET  4u
#define FULLMAG_FDM_SINGLE_LAYER_BB_OP_NCG_TRIAL  5u
#define FULLMAG_FDM_SINGLE_LAYER_BB_OP_NCG_UPDATE 6u
#define FULLMAG_FDM_SINGLE_LAYER_BB_SCALAR_COUNT_V1 22u

/** Resident single-layer PG-BB scalar/vector operation (FP64 and FP32).
 * Packed output holds FULLMAG_FDM_SINGLE_LAYER_BB_SCALAR_COUNT_V1 (22) doubles:
 *   [0..6]   e_ex, e_demag, e_ext, e_ani_uniaxial, e_ani_cubic, e_dmi, e_mel
 *            With mechanics, [6] includes elastic energy (electric enthalpy
 *            for quasistatic piezoelectricity) but excludes external loads.
 *   [7..10]  max_torque, max_h_eff, max_h_demag, max_grad
 *   [11..14] m_sum_x, m_sum_y, m_sum_z, m_weight_sum
 *   [15..19] weighted_g_norm_sq, chord_increment, s_dot_s, s_dot_y, y_dot_y
 *   [20..21] changed_count, invalid_count
 * op: 0 refresh/evaluate, 1 capture accepted m/g/H, 2 normalized trial, 3 restore.
 * op 2 writes changed/invalid cell counts in slots 20/21 (others zero).
 * No operation advances physical time or publishes an accepted LLG step.
 */
int fullmag_fdm_backend_single_layer_bb_v1(
    fullmag_fdm_backend *handle, uint32_t op, double lambda,
    double *out_scalars, uint64_t scalar_count);

/**
 * Recompute staged v2 multilayer H_DEMAG without taking a time step.
 *
 * This entrypoint is valid only for handles created with
 * fullmag_fdm_backend_create_v2.
 */
int fullmag_fdm_backend_refresh_multilayer_demag(
    fullmag_fdm_backend   *handle);

/**
 * Recompute observables for the current magnetization state without taking a
 * time step.
 */
int fullmag_fdm_backend_refresh_observables(
    fullmag_fdm_backend   *handle);

/**
 * Recompute only H_demag for the current magnetization state without taking a
 * time step.
 */
int fullmag_fdm_backend_refresh_demag_observable(
    fullmag_fdm_backend   *handle);

/**
 * Snapshot scalar diagnostics for the current state without advancing time.
 *
 * The backend recomputes derived observables first, then fills `out_stats`
 * using the current magnetization / field state and the current accumulated
 * step/time counters.
 */
int fullmag_fdm_backend_snapshot_stats(
    fullmag_fdm_backend   *handle,
    fullmag_fdm_step_stats *out_stats);

/**
 * Compute the moment-weighted average magnetization (<mx>, <my>, <mz>) over
 * active cells directly on the GPU without transferring the full m field.
 */
int fullmag_fdm_backend_average_magnetization_f64(
    fullmag_fdm_backend   *handle,
    double                 out_avg_m[3]);

/**
 * Query GPU device metadata.
 */
int fullmag_fdm_backend_get_device_info(
    fullmag_fdm_backend   *handle,
    fullmag_fdm_device_info *out_info);

/** Query the execution and residency receipt owned by the created Context. */
int fullmag_fdm_backend_execution_receipt_v1(
    fullmag_fdm_backend *handle,
    fullmag_fdm_execution_receipt_v1 *out_receipt);
int fullmag_fdm_backend_execution_receipt_v2(
    fullmag_fdm_backend *handle,
    fullmag_fdm_execution_receipt_v2 *out_receipt);

/** Query the effective CUDA wait scheduling mode captured at backend creation. */
int fullmag_fdm_backend_get_cuda_wait_mode_provenance_v1(
    fullmag_fdm_backend *handle,
    fullmag_cuda_wait_mode_provenance_v1 *out_provenance);

/**
 * Return the last error message, or NULL if no error.
 * The pointer is valid until the next API call on this handle.
 */
int fullmag_fdm_backend_set_slonczewski_time_expression_v1(
    fullmag_fdm_backend *handle,
    const double *program, uint64_t program_words,
    double stage_origin_s, const double *events_s, uint64_t event_count);

const char *fullmag_fdm_backend_last_error(
    fullmag_fdm_backend *handle);

/**
 * Destroy a backend handle and free all device memory.
 * Safe to call with NULL.
 */
void fullmag_fdm_backend_destroy(
    fullmag_fdm_backend *handle);

/* ── FDM CPU steady charge + one-way spin transport ABI v1 ── */

/*
 * Every non-null result pointer passed to the transport solve/destroy
 * entrypoints must reference at least the readable 8-byte ABI header
 * `{abi_version, struct_size}`.  The implementation reads that header with
 * memcpy and must not read or write any later field unless `struct_size`
 * declares the complete field.  Result storage shorter than the declared
 * `struct_size` remains a caller contract violation.
 */

#define FULLMAG_FDM_CPU_TRANSPORT_ABI_V1 1u
#define FULLMAG_FDM_CPU_TRANSPORT_VERSION_TEXT_CAPACITY 64u
#define FULLMAG_FDM_CPU_TRANSPORT_ERROR_CAPACITY 512u

typedef enum {
    FULLMAG_FDM_CPU_TRANSPORT_OK = 0,
    FULLMAG_FDM_CPU_TRANSPORT_ERR_NULL = -100,
    FULLMAG_FDM_CPU_TRANSPORT_ERR_ABI = -101,
    FULLMAG_FDM_CPU_TRANSPORT_ERR_INVALID = -102,
    FULLMAG_FDM_CPU_TRANSPORT_ERR_BUFFER = -103,
    FULLMAG_FDM_CPU_TRANSPORT_ERR_UNSUPPORTED = -104,
    FULLMAG_FDM_CPU_TRANSPORT_ERR_CONVERGENCE = -105,
    FULLMAG_FDM_CPU_TRANSPORT_ERR_BALANCE = -106,
    FULLMAG_FDM_CPU_TRANSPORT_ERR_NUMERICAL = -107,
    FULLMAG_FDM_CPU_TRANSPORT_ERR_INTERNAL = -108,
} fullmag_fdm_cpu_transport_status_v1;

typedef enum {
    FULLMAG_FDM_CPU_TRANSPORT_DEVICE_CPU = 1,
    FULLMAG_FDM_CPU_TRANSPORT_DEVICE_GPU = 2,
} fullmag_fdm_cpu_transport_device_v1;

typedef enum {
    FULLMAG_FDM_CPU_TRANSPORT_PRECISION_F32 = 1,
    FULLMAG_FDM_CPU_TRANSPORT_PRECISION_F64 = 2,
} fullmag_fdm_cpu_transport_precision_v1;

typedef enum {
    FULLMAG_FDM_CPU_CHARGE_BC_UNSET = 0,
    FULLMAG_FDM_CPU_CHARGE_BC_INSULATING = 1,
    FULLMAG_FDM_CPU_CHARGE_BC_VOLTAGE = 2,
    FULLMAG_FDM_CPU_CHARGE_BC_TOTAL_CURRENT = 3,
    FULLMAG_FDM_CPU_CHARGE_BC_SPECIFIED_OUTWARD_CURRENT_DENSITY = 4,
} fullmag_fdm_cpu_charge_boundary_kind_v1;

typedef enum {
    FULLMAG_FDM_CPU_CHARGE_GAUGE_NONE = 0,
    FULLMAG_FDM_CPU_CHARGE_GAUGE_ZERO_MEAN = 1,
} fullmag_fdm_cpu_charge_gauge_v1;

typedef enum {
    FULLMAG_FDM_CPU_SPIN_BC_UNSET = 0,
    FULLMAG_FDM_CPU_SPIN_BC_INSULATING = 1,
    FULLMAG_FDM_CPU_SPIN_BC_SINK = 2,
    FULLMAG_FDM_CPU_SPIN_BC_SPECIFIED_POTENTIAL = 3,
    FULLMAG_FDM_CPU_SPIN_BC_SPECIFIED_OUTWARD_FLUX = 4,
    FULLMAG_FDM_CPU_SPIN_BC_PERIODIC = 5,
} fullmag_fdm_cpu_spin_boundary_kind_v1;

typedef enum {
    FULLMAG_FDM_CPU_SPIN_INTERFACE_TRANSPARENT = 0,
    FULLMAG_FDM_CPU_SPIN_INTERFACE_MIXING_CONDUCTANCE_V2 = 1,
    FULLMAG_FDM_CPU_SPIN_INTERFACE_SML_RESERVOIR_V2 = 2,
} fullmag_fdm_cpu_spin_interface_kind_v1;

typedef struct {
    uint64_t nx;
    uint64_t ny;
    uint64_t nz;
    double dx_m;
    double dy_m;
    double dz_m;
} fullmag_fdm_cpu_transport_grid_v1;

typedef struct {
    double *data;
    uint64_t capacity;
    uint64_t length;
} fullmag_fdm_cpu_f64_buffer_v1;

typedef struct {
    uint32_t kind;
    uint32_t reserved;
    double value;
} fullmag_fdm_cpu_charge_boundary_v1;

typedef struct {
    uint32_t kind;
    uint32_t reserved;
    double potential_v[3];
} fullmag_fdm_cpu_spin_boundary_v1;

typedef struct {
    uint32_t axis;
    int32_t outward_normal_sign;
    uint64_t face_index;
    uint64_t adjacent_cell;
    double area_m2;
    double outward_current_density_a_per_m2;
} fullmag_fdm_cpu_specified_current_face_v1;

typedef struct {
    uint64_t source_cut_index;
    uint32_t axis;
    int32_t normal_sign;
    uint64_t negative_cell;
    uint64_t positive_cell;
    double potential_jump_v;
} fullmag_fdm_cpu_impressed_potential_jump_face_v1;

typedef struct {
    uint64_t interface_id;
    uint32_t axis;
    uint32_t kind;
    uint64_t negative_cell;
    uint64_t positive_cell;
    uint64_t from_cell;
    uint64_t to_cell;
    double g_up_s_per_m2;
    double g_down_s_per_m2;
    double g_r_s_per_m2;
    double g_i_s_per_m2;
    double magnetization[3];
} fullmag_fdm_cpu_transport_interface_v1;

typedef struct {
    uint64_t interface_id;
    uint32_t axis;
    uint32_t reserved;
    uint64_t negative_cell;
    uint64_t positive_cell;
    uint64_t from_cell;
    uint64_t to_cell;
    double g_up_s_per_m2;
    double g_down_s_per_m2;
    double from_potential_trace_v;
    double to_potential_trace_v;
    double delta_potential_trace_v;
    double from_to_current_density_a_per_m2;
    double global_face_current_density_a_per_m2;
} fullmag_fdm_cpu_charge_interface_observation_v1;

typedef struct {
    fullmag_fdm_cpu_charge_interface_observation_v1 *data;
    uint64_t capacity;
    uint64_t length;
} fullmag_fdm_cpu_charge_interface_observation_buffer_v1;

typedef struct {
    uint64_t interface_id;
    uint32_t axis;
    uint32_t reserved;
    uint64_t negative_cell;
    uint64_t positive_cell;
    uint64_t from_cell;
    uint64_t to_cell;
    double incoming_longitudinal_a_per_m2[3];
    double backflow_longitudinal_a_per_m2[3];
    double absorbed_transverse_a_per_m2[3];
    double negative_cell_flux_positive_axis_a_per_m2[3];
    double positive_cell_flux_positive_axis_a_per_m2[3];
    double from_side_outgoing_a_per_m2[3];
    double to_side_transmitted_a_per_m2[3];
} fullmag_fdm_cpu_spin_interface_observation_v1;

typedef struct {
    fullmag_fdm_cpu_spin_interface_observation_v1 *data;
    uint64_t capacity;
    uint64_t length;
} fullmag_fdm_cpu_spin_interface_observation_buffer_v1;

typedef struct {
    double spin_flip_m;
    double exchange_m;
    double dephasing_m;
} fullmag_fdm_cpu_spin_reaction_lengths_v1;

typedef struct fullmag_fdm_cpu_charge_snapshot_v1
    fullmag_fdm_cpu_charge_snapshot_v1;

typedef struct {
    uint32_t abi_version;
    uint32_t struct_size;
    uint64_t reserved_flags;
    fullmag_fdm_cpu_transport_grid_v1 grid;
    uint32_t device;
    uint32_t precision;
    const double *conductivity_s_per_m;
    uint64_t conductivity_len;
    const uint8_t *active_cells;
    uint64_t active_cells_len;
    fullmag_fdm_cpu_charge_boundary_v1 boundaries[6];
    const fullmag_fdm_cpu_specified_current_face_v1 *specified_current_faces;
    uint64_t specified_current_face_count;
    const fullmag_fdm_cpu_transport_interface_v1 *interfaces;
    uint64_t interface_count;
    uint32_t gauge;
    uint32_t reserved0;
    double relative_tolerance;
    double absolute_tolerance_a_per_m3;
    uint64_t max_iterations;
    char api_version[FULLMAG_FDM_CPU_TRANSPORT_VERSION_TEXT_CAPACITY];
    char operator_version[FULLMAG_FDM_CPU_TRANSPORT_VERSION_TEXT_CAPACITY];
    char solver_version[FULLMAG_FDM_CPU_TRANSPORT_VERSION_TEXT_CAPACITY];
    char residual_version[FULLMAG_FDM_CPU_TRANSPORT_VERSION_TEXT_CAPACITY];
    const fullmag_fdm_cpu_impressed_potential_jump_face_v1
        *impressed_potential_jump_faces;
    uint64_t impressed_potential_jump_face_count;
} fullmag_fdm_cpu_charge_request_v1;

/*
 * Result storage is caller-owned, but `accepted_snapshot` is a unique native
 * owner after a successful solve.  Initialise the full v1 record with a null
 * handle before solve.  Do not bitwise-copy a successful result, and do not
 * call spin solve concurrently with destroy.  Destroy transfers the result
 * back to the empty state, clears both owner fields, and is idempotent for an
 * already-empty, full-size v1 result.  A result may be reused only after
 * destroy has completed.
 */
typedef struct {
    uint32_t abi_version;
    uint32_t struct_size;
    uint64_t reserved_flags;
    int32_t status;
    uint32_t reserved0;
    fullmag_fdm_cpu_f64_buffer_v1 potential_v;
    fullmag_fdm_cpu_f64_buffer_v1 jc_x_a_per_m2;
    fullmag_fdm_cpu_f64_buffer_v1 jc_y_a_per_m2;
    fullmag_fdm_cpu_f64_buffer_v1 jc_z_a_per_m2;
    fullmag_fdm_cpu_f64_buffer_v1 jc_cell_xyz_a_per_m2;
    fullmag_fdm_cpu_charge_interface_observation_buffer_v1 interface_observations;
    uint64_t iterations;
    double algebraic_residual_l2_a_per_m3;
    double recomputed_algebraic_residual_l2_a_per_m3;
    double physical_balance_integrated_l2_a;
    double max_cell_current_imbalance_a;
    double max_abs_divergence_a_per_m3;
    double boundary_outward_current_a[6];
    double net_boundary_current_a;
    uint64_t accepted_snapshot_identity;
    fullmag_fdm_cpu_charge_snapshot_v1 *accepted_snapshot;
    char api_version[FULLMAG_FDM_CPU_TRANSPORT_VERSION_TEXT_CAPACITY];
    char operator_version[FULLMAG_FDM_CPU_TRANSPORT_VERSION_TEXT_CAPACITY];
    char interface_operator_version[FULLMAG_FDM_CPU_TRANSPORT_VERSION_TEXT_CAPACITY];
    char solver_version[FULLMAG_FDM_CPU_TRANSPORT_VERSION_TEXT_CAPACITY];
    char residual_version[FULLMAG_FDM_CPU_TRANSPORT_VERSION_TEXT_CAPACITY];
    char runtime_owner[FULLMAG_FDM_CPU_TRANSPORT_VERSION_TEXT_CAPACITY];
    char error_message[FULLMAG_FDM_CPU_TRANSPORT_ERROR_CAPACITY];
} fullmag_fdm_cpu_charge_result_v1;

typedef struct {
    uint32_t abi_version;
    uint32_t struct_size;
    uint64_t reserved_flags;
    fullmag_fdm_cpu_transport_grid_v1 grid;
    uint32_t device;
    uint32_t precision;
    const double *spin_conductivity_s_per_m;
    uint64_t spin_conductivity_len;
    const double *polarization;
    uint64_t polarization_len;
    const double *spin_hall_angle;
    uint64_t spin_hall_angle_len;
    const double *magnetization_xyz;
    uint64_t magnetization_xyz_len;
    const fullmag_fdm_cpu_spin_reaction_lengths_v1 *reactions;
    uint64_t reaction_count;
    const uint8_t *active_cells;
    uint64_t active_cells_len;
    const uint32_t *region_ids;
    uint64_t region_id_count;
    fullmag_fdm_cpu_spin_boundary_v1 boundaries[6];
    const fullmag_fdm_cpu_transport_interface_v1 *interfaces;
    uint64_t interface_count;
    const uint8_t *torque_target_cells;
    uint64_t torque_target_cells_len;
    const double *saturation_magnetization_a_per_m;
    uint64_t saturation_magnetization_len;
    double gamma_e_rad_per_s_t;
    double relative_tolerance;
    double absolute_tolerance_a;
    double local_relative_tolerance;
    double local_absolute_tolerance_a_per_m3;
    uint64_t max_iterations;
    uint64_t gmres_restart;
    char api_version[FULLMAG_FDM_CPU_TRANSPORT_VERSION_TEXT_CAPACITY];
    char formula_version[FULLMAG_FDM_CPU_TRANSPORT_VERSION_TEXT_CAPACITY];
    char operator_version[FULLMAG_FDM_CPU_TRANSPORT_VERSION_TEXT_CAPACITY];
    char electric_reconstruction_version[FULLMAG_FDM_CPU_TRANSPORT_VERSION_TEXT_CAPACITY];
    char solver_version[FULLMAG_FDM_CPU_TRANSPORT_VERSION_TEXT_CAPACITY];
    char residual_version[FULLMAG_FDM_CPU_TRANSPORT_VERSION_TEXT_CAPACITY];
    char local_residual_version[FULLMAG_FDM_CPU_TRANSPORT_VERSION_TEXT_CAPACITY];
    char interface_version[FULLMAG_FDM_CPU_TRANSPORT_VERSION_TEXT_CAPACITY];
    char torque_operator_version[FULLMAG_FDM_CPU_TRANSPORT_VERSION_TEXT_CAPACITY];
} fullmag_fdm_cpu_steady_spin_request_v1;

typedef struct {
    uint32_t abi_version;
    uint32_t struct_size;
    uint64_t reserved_flags;
    int32_t status;
    uint32_t reserved0;
    fullmag_fdm_cpu_f64_buffer_v1 spin_potential_xyz_v;
    fullmag_fdm_cpu_f64_buffer_v1 q_x_xyz_a_per_m2;
    fullmag_fdm_cpu_f64_buffer_v1 q_y_xyz_a_per_m2;
    fullmag_fdm_cpu_f64_buffer_v1 q_z_xyz_a_per_m2;
    fullmag_fdm_cpu_f64_buffer_v1 q_cell_ia_a_per_m2;
    fullmag_fdm_cpu_f64_buffer_v1 reaction_spin_flip_xyz_a_per_m3;
    fullmag_fdm_cpu_f64_buffer_v1 reaction_exchange_xyz_a_per_m3;
    fullmag_fdm_cpu_f64_buffer_v1 reaction_dephasing_xyz_a_per_m3;
    fullmag_fdm_cpu_f64_buffer_v1 reaction_total_xyz_a_per_m3;
    fullmag_fdm_cpu_f64_buffer_v1 transport_torque_xyz_per_s;
    fullmag_fdm_cpu_spin_interface_observation_buffer_v1 interface_observations;
    uint64_t iterations;
    uint64_t gmres_restart;
    double initial_rhs_integrated_l2_a;
    double recursive_residual_integrated_l2_a;
    double recomputed_balance_integrated_l2_a;
    double balance_tolerance_integrated_l2_a;
    double boundary_outward_current_a[18];
    double global_balance_closure_a[3];
    double relative_global_balance;
    double max_abs_residual_a_per_m3;
    char api_version[FULLMAG_FDM_CPU_TRANSPORT_VERSION_TEXT_CAPACITY];
    char formula_version[FULLMAG_FDM_CPU_TRANSPORT_VERSION_TEXT_CAPACITY];
    char operator_version[FULLMAG_FDM_CPU_TRANSPORT_VERSION_TEXT_CAPACITY];
    char electric_reconstruction_version[FULLMAG_FDM_CPU_TRANSPORT_VERSION_TEXT_CAPACITY];
    char solver_version[FULLMAG_FDM_CPU_TRANSPORT_VERSION_TEXT_CAPACITY];
    char residual_version[FULLMAG_FDM_CPU_TRANSPORT_VERSION_TEXT_CAPACITY];
    char local_residual_version[FULLMAG_FDM_CPU_TRANSPORT_VERSION_TEXT_CAPACITY];
    char interface_version[FULLMAG_FDM_CPU_TRANSPORT_VERSION_TEXT_CAPACITY];
    char torque_operator_version[FULLMAG_FDM_CPU_TRANSPORT_VERSION_TEXT_CAPACITY];
    char runtime_owner[FULLMAG_FDM_CPU_TRANSPORT_VERSION_TEXT_CAPACITY];
    char convergence_reason[FULLMAG_FDM_CPU_TRANSPORT_VERSION_TEXT_CAPACITY];
    char error_message[FULLMAG_FDM_CPU_TRANSPORT_ERROR_CAPACITY];
} fullmag_fdm_cpu_steady_spin_result_v1;

/* Read-only diagnostic manifest for exact C/Rust transport ABI verification. */
typedef struct {
    const char *field_name;
    uint64_t offset;
} fullmag_fdm_cpu_transport_abi_layout_field_v1;

typedef struct {
    const char *record_name;
    uint64_t size;
    uint64_t alignment;
    uint64_t field_count;
    const fullmag_fdm_cpu_transport_abi_layout_field_v1 *fields;
} fullmag_fdm_cpu_transport_abi_layout_record_v1;

typedef struct {
    uint32_t abi_version;
    uint32_t struct_size;
    uint64_t reserved_flags;
    uint64_t record_count;
    const fullmag_fdm_cpu_transport_abi_layout_record_v1 *records;
} fullmag_fdm_cpu_transport_abi_layout_manifest_v1;

int fullmag_fdm_cpu_transport_is_available_v1(void);
const fullmag_fdm_cpu_transport_abi_layout_manifest_v1 *
fullmag_fdm_cpu_transport_abi_layout_manifest_get_v1(void);
int fullmag_fdm_cpu_charge_solve_v1(
    const fullmag_fdm_cpu_charge_request_v1 *request,
    fullmag_fdm_cpu_charge_result_v1 *result);
int fullmag_fdm_cpu_steady_spin_solve_v1(
    const fullmag_fdm_cpu_steady_spin_request_v1 *request,
    const fullmag_fdm_cpu_charge_result_v1 *charge,
    fullmag_fdm_cpu_steady_spin_result_v1 *result);
/* See fullmag_fdm_cpu_charge_result_v1 ownership rules above. */
void fullmag_fdm_cpu_charge_result_destroy_v1(
    fullmag_fdm_cpu_charge_result_v1 *result);

/* ── FDM CPU/FP64 solved-current open-boundary Oersted ABI v1 ── */

#define FULLMAG_FDM_CPU_OERSTED_ABI_V1 1u
#define FULLMAG_FDM_CPU_OERSTED_TEXT_CAPACITY 96u
#define FULLMAG_FDM_CPU_OERSTED_DIGEST_CAPACITY 80u
#define FULLMAG_FDM_CPU_OERSTED_ERROR_CAPACITY 512u

typedef enum {
    FULLMAG_FDM_CPU_OERSTED_OK = 0,
    FULLMAG_FDM_CPU_OERSTED_ERR_NULL = -200,
    FULLMAG_FDM_CPU_OERSTED_ERR_ABI = -201,
    FULLMAG_FDM_CPU_OERSTED_ERR_INVALID = -202,
    FULLMAG_FDM_CPU_OERSTED_ERR_BUFFER = -203,
    FULLMAG_FDM_CPU_OERSTED_ERR_PERIODIC = -204,
    FULLMAG_FDM_CPU_OERSTED_ERR_MISSING_CERTIFICATE = -205,
    FULLMAG_FDM_CPU_OERSTED_ERR_STALE_CERTIFICATE = -206,
    FULLMAG_FDM_CPU_OERSTED_ERR_OPEN_CIRCUIT = -207,
    FULLMAG_FDM_CPU_OERSTED_ERR_CLOSURE = -208,
    FULLMAG_FDM_CPU_OERSTED_ERR_NUMERICAL = -209,
    FULLMAG_FDM_CPU_OERSTED_ERR_INTERNAL = -210,
} fullmag_fdm_cpu_oersted_status_v1;

typedef enum {
    FULLMAG_FDM_CPU_OERSTED_BOUNDARY_OPEN = 0,
    FULLMAG_FDM_CPU_OERSTED_BOUNDARY_PERIODIC = 1,
} fullmag_fdm_cpu_oersted_boundary_v1;

typedef enum {
    FULLMAG_FDM_CPU_OERSTED_CLOSURE_CLOSED_GEOMETRY = 0,
    FULLMAG_FDM_CPU_OERSTED_CLOSURE_CERTIFIED_IMPORT = 1,
} fullmag_fdm_cpu_oersted_closure_kind_v1;

typedef struct {
    const double *data;
    uint64_t length;
} fullmag_fdm_cpu_oersted_const_f64_buffer_v1;

typedef struct {
    const uint64_t *data;
    uint64_t length;
} fullmag_fdm_cpu_oersted_const_u64_buffer_v1;

typedef struct {
    const int8_t *data;
    uint64_t length;
} fullmag_fdm_cpu_oersted_const_i8_buffer_v1;

typedef struct {
    const char *stable_id;
    uint64_t component_label;
    fullmag_fdm_cpu_oersted_const_u64_buffer_v1 ordered_internal_face_ids;
    fullmag_fdm_cpu_oersted_const_i8_buffer_v1 ordered_normals;
    const char *drive_id;
    const char *drive_kind;
    double drive_value;
    const char *drive_si_unit;
    uint64_t revision;
    const char *digest;
} fullmag_fdm_cpu_oersted_source_cut_v1;

typedef struct {
    uint32_t abi_version;
    uint32_t struct_size;
    uint64_t reserved_flags;
    uint32_t closure_kind;
    uint32_t global_continuity_passed;
    uint32_t exterior_flux_passed;
    uint32_t component_flux_passed;
    uint32_t return_path_complete;
    uint32_t reserved0;
    uint64_t revision;
    const char *version;
    const char *digest;
    const char *geometry_digest;
    uint64_t conductor_mask_revision;
    const char *conductor_mask_digest;
    uint64_t face_current_revision;
    const char *face_current_digest;
    fullmag_fdm_cpu_oersted_const_u64_buffer_v1 component_labels;
    uint64_t component_count;
    double divergence_tolerance_a_per_m3;
    double exterior_current_tolerance_a;
    double measured_max_abs_divergence_a_per_m3;
    fullmag_fdm_cpu_oersted_const_f64_buffer_v1 measured_component_exterior_current_a;
    const fullmag_fdm_cpu_oersted_source_cut_v1 *source_cuts;
    uint64_t source_cut_count;
    const char *imported_certification_method;
    const char *imported_field_digest;
} fullmag_fdm_cpu_oersted_certificate_v1;

typedef struct {
    uint32_t abi_version;
    uint32_t struct_size;
    uint64_t reserved_flags;
    fullmag_fdm_cpu_transport_grid_v1 grid;
    double origin_m[3];
    uint32_t boundaries[3];
    uint32_t reserved0;
    const uint8_t *conductor_mask;
    uint64_t conductor_mask_len;
    const uint8_t *target_mask;
    uint64_t target_mask_len;
    fullmag_fdm_cpu_oersted_const_f64_buffer_v1 jc_x_a_per_m2;
    fullmag_fdm_cpu_oersted_const_f64_buffer_v1 jc_y_a_per_m2;
    fullmag_fdm_cpu_oersted_const_f64_buffer_v1 jc_z_a_per_m2;
    uint64_t geometry_revision;
    const char *geometry_digest;
    uint64_t conductor_mask_revision;
    const char *conductor_mask_digest;
    uint64_t target_mask_revision;
    const char *target_mask_digest;
    uint64_t face_current_revision;
    const char *face_current_digest;
    const char *source_identity;
    uint64_t envelope_revision;
    const char *envelope_digest;
    uint64_t stage_identity;
    double evaluation_time_s;
    double evaluated_envelope_multiplier;
    uint64_t trusted_snapshot_revision;
    const char *trusted_snapshot_digest;
    const fullmag_fdm_cpu_oersted_certificate_v1 *certificate;
} fullmag_fdm_cpu_oersted_request_v1;

typedef struct {
    uint32_t abi_version;
    uint32_t struct_size;
    uint64_t reserved_flags;
    int32_t status;
    uint32_t reserved0;
    fullmag_fdm_cpu_f64_buffer_v1 field_xyz_a_per_m;
    uint64_t face_current_revision;
    uint64_t certificate_revision;
    uint64_t trusted_snapshot_revision;
    uint64_t envelope_revision;
    uint64_t stage_identity;
    double evaluation_time_s;
    double evaluated_envelope_multiplier;
    uint64_t plan_build_count;
    uint64_t kernel_build_count;
    uint64_t numerical_buffer_allocation_count;
    uint64_t resolved_field_hit_count;
    uint64_t resolved_field_miss_count;
    uint64_t resolved_field_invalidation_count;
    uint64_t trusted_fast_path_hit_count;
    uint32_t resolved_field_reused;
    uint32_t diagnostics_available;
    double divergence_current_rms_a_per_m3;
    double divergence_field_rms_a_per_m2;
    double curl_h_minus_j_rms_a_per_m2;
    char api_version[FULLMAG_FDM_CPU_OERSTED_TEXT_CAPACITY];
    char formula_version[FULLMAG_FDM_CPU_OERSTED_TEXT_CAPACITY];
    char reconstruction_version[FULLMAG_FDM_CPU_OERSTED_TEXT_CAPACITY];
    char operator_version[FULLMAG_FDM_CPU_OERSTED_TEXT_CAPACITY];
    char realization_version[FULLMAG_FDM_CPU_OERSTED_TEXT_CAPACITY];
    char engine_version[FULLMAG_FDM_CPU_OERSTED_TEXT_CAPACITY];
    char certificate_version[FULLMAG_FDM_CPU_OERSTED_TEXT_CAPACITY];
    char face_current_digest[FULLMAG_FDM_CPU_OERSTED_DIGEST_CAPACITY];
    char certificate_digest[FULLMAG_FDM_CPU_OERSTED_DIGEST_CAPACITY];
    char trusted_snapshot_digest[FULLMAG_FDM_CPU_OERSTED_DIGEST_CAPACITY];
    char resolved_field_cache_key_digest[FULLMAG_FDM_CPU_OERSTED_DIGEST_CAPACITY];
    char kernel_plan_cache_key_digest[FULLMAG_FDM_CPU_OERSTED_DIGEST_CAPACITY];
    char source_identity[FULLMAG_FDM_CPU_OERSTED_TEXT_CAPACITY];
    char error_message[FULLMAG_FDM_CPU_OERSTED_ERROR_CAPACITY];
} fullmag_fdm_cpu_oersted_result_v1;

typedef struct {
    uint32_t abi_version;
    uint32_t struct_size;
    uint64_t reserved_flags;
    uint64_t source_cut_size;
    uint64_t source_cut_alignment;
    uint64_t certificate_size;
    uint64_t certificate_alignment;
    uint64_t request_size;
    uint64_t request_alignment;
    uint64_t result_size;
    uint64_t result_alignment;
} fullmag_fdm_cpu_oersted_abi_layout_v1;

const fullmag_fdm_cpu_oersted_abi_layout_v1 *
fullmag_fdm_cpu_oersted_abi_layout_get_v1(void);
const fullmag_fdm_cpu_transport_abi_layout_manifest_v1 *
fullmag_fdm_cpu_oersted_abi_layout_manifest_get_v1(void);
int fullmag_fdm_cpu_oersted_solve_v1(
    const fullmag_fdm_cpu_oersted_request_v1 *request,
    fullmag_fdm_cpu_oersted_result_v1 *result);

/* ── Append-only FDM Elastodynamics, Floquet 1D & CPU HPC ABI v1 ── */

typedef enum {
    FULLMAG_FDM_MECH_MODE_DISABLED       = 0,
    FULLMAG_FDM_MECH_MODE_PRESCRIBED     = 1, /* Mode 1: prescribed strain */
    FULLMAG_FDM_MECH_MODE_QUASISTATIC    = 2, /* Mode 2: div(sigma_tot) = 0 (cuDSS / PARDISO / GMG) */
    FULLMAG_FDM_MECH_MODE_VERLET_SUBCYC  = 3, /* Mode 3a: explicit Velocity-Verlet + Hermite FSAL multirate */
    FULLMAG_FDM_MECH_MODE_IMEX_Z_HEVI    = 4, /* Mode 3b: IMEX-z (beta_z=1/2) with scalar Thomas */
    FULLMAG_FDM_MECH_MODE_IMPLICIT_HHT   = 5, /* Mode 3c: 3D HHT-alpha / Newmark-beta */
} fullmag_fdm_mech_mode;

typedef enum {
    FULLMAG_FDM_MECH_LAYOUT_VIRIEUX_SPLIT_ANIS = 1, /* Default production staggered grid (Nz >= 2) */
    FULLMAG_FDM_MECH_LAYOUT_LEBEDEV_4GRID      = 2, /* Optional 4-subgrid for strong contrasts */
    FULLMAG_FDM_MECH_LAYOUT_PLANE_STRESS_2D    = 3, /* 2D membrane reduction for Nz == 1 monolayers */
} fullmag_fdm_mech_layout;

typedef enum {
    FULLMAG_FDM_LINEAR_SOLVER_AUTO             = 0,
    FULLMAG_FDM_LINEAR_SOLVER_DIRECT_CUDSS_MKL = 1, /* cuDSS Cholesky on GPU / MKL PARDISO on CPU */
    FULLMAG_FDM_LINEAR_SOLVER_SPECTRAL_Z_PCG   = 2, /* Only for PBC/Roller without Omega_air voids */
    FULLMAG_FDM_LINEAR_SOLVER_GEOMETRIC_MG     = 3, /* Matrix-free GMG with z-line smoother */
} fullmag_fdm_mech_linear_solver;

typedef struct fullmag_fdm_elastic_material_v1 {
    double density_kg_m3;               /* Mass density rho [kg/m^3] */
    double c_voigt_upper_pa[21];        /* Upper triangle of 6x6 stiffness C' row-major [Pa] */
    double eta_voigt_upper_pas[21];     /* Upper triangle of 6x6 Kelvin-Voigt viscosity [Pa*s] */
    double rayleigh_gamma_inv_s;        /* Mass-proportional Rayleigh damping [1/s] */
    double b_mel_sym_pa[6];             /* Magnetoelastic constants (B1, B2 or B1..B4 hex) [Pa] */
    double crystal_rot_row_major[9];    /* Crystal axis rotation matrix R_c 3x3 */
    uint32_t symmetry_class;            /* Isotropic / Cubic / Hexagonal / Trigonal / Triclinic */
    uint32_t reserved0;
} fullmag_fdm_elastic_material_v1;

typedef enum {
    FULLMAG_FDM_MECH_BC_TRACTION_FREE  = 0,
    FULLMAG_FDM_MECH_BC_CLAMPED        = 1,
    FULLMAG_FDM_MECH_BC_ROLLER_SYM     = 2,
    FULLMAG_FDM_MECH_BC_PERIODIC       = 3,
    FULLMAG_FDM_MECH_BC_TRACTION_DRIVE = 4,
    FULLMAG_FDM_MECH_BC_SPONGE_ABL     = 5,
    FULLMAG_FDM_MECH_BC_ADE_CFS_PML    = 6,
} fullmag_fdm_mech_bc_kind;

typedef struct fullmag_fdm_mech_bc_desc_v1 {
    uint32_t face_id;                   /* 0=-X, 1=+X, 2=-Y, 3=+Y, 4=-Z, 5=+Z */
    fullmag_fdm_mech_bc_kind kind;
    uint32_t absorber_cells;            /* ABL / ADE-CFS-PML width in cells */
    uint32_t drive_expr_id;             /* Time-drive identifier (e.g. IDT SAW) */
    double target_reflection;           /* Target R_0 (e.g. 1e-4 for ABL, 1e-6 for PML) */
    double cfs_f0_hz;                   /* Reference frequency f_0 for ADE-CFS-PML [Hz] */
    double prescribed_value[3];         /* Constant u_D [m] or traction amplitude t_0 [Pa] */
} fullmag_fdm_mech_bc_desc_v1;

typedef struct fullmag_fdm_acoustic_drive_desc_v1 {
    uint32_t drive_kind;                /* 1=IdtSurface, 2=PicosecondLaserStrain, 3=HarmonicTraction */
    uint32_t face_id;                   /* 0=-X..5=+Z */
    double geometry_params[8];          /* center[3], dir[3], pitch_m, aperture_m or depth_m, spot_r */
    double waveform_params[8];          /* amp[3], freq_hz, phase_rad, t0_s, tau_rise_s, tau_cool_s */
} fullmag_fdm_acoustic_drive_desc_v1;

typedef struct fullmag_fdm_mech_checkpoint_v1 {
    uint32_t abi_version;
    uint32_t struct_size;
    uint64_t pitched_element_count;
    void *u_xyz_host;                   /* Face displacement buffer (f32 or f64 per context) */
    void *v_xyz_host;                   /* Face velocity buffer */
    void *pml_psi_host;                 /* Optional ADE-CFS-PML memory + BDF2 boundary history */
    uint64_t pml_psi_bytes;
} fullmag_fdm_mech_checkpoint_v1;

typedef struct fullmag_fdm_elastodynamics_desc_v1 {
    uint32_t abi_version;               /* FULLMAG_FDM_ELASTODYNAMICS_ABI_V1 */
    uint32_t struct_size;               /* sizeof(fullmag_fdm_elastodynamics_desc_v1) */
    fullmag_fdm_mech_mode mode;
    fullmag_fdm_mech_layout layout;
    fullmag_fdm_mech_linear_solver linear_solver;
    fullmag_fdm_grid_desc mech_grid;
    uint32_t mag_subgrid_offset[3];
    uint32_t include_rotational_mel;
    double hht_alpha;
    double cfl_safety;
    double linear_tol;
    double adaptive_u_atol_m;
    double adaptive_u_rtol;
    double thermal_temperature_k;
    uint64_t thermal_rng_seed;
    uint32_t linear_max_iter;
    uint32_t material_count;
    const fullmag_fdm_elastic_material_v1 *materials;
    const uint8_t *domain_mask;
    const uint8_t *material_id;
    uint64_t cell_count;
    const fullmag_fdm_mech_bc_desc_v1 *boundary_conditions;
    uint32_t boundary_condition_count;
    uint32_t acoustic_drive_count;
    const fullmag_fdm_acoustic_drive_desc_v1 *acoustic_drives;
} fullmag_fdm_elastodynamics_desc_v1;

typedef struct fullmag_fdm_floquet_1d_desc_v1 {
    uint32_t abi_version;
    uint32_t struct_size;
    const fullmag_fdm_elastodynamics_desc_v1 *elastodynamics;
    const double *m0_layers_xyz;        /* 3 * nz_mag */
    const double *u0_layers_xyz;        /* 3 * (nz_mech + 1) */
    const double *k_xy_rad_per_m;       /* 2 * k_point_count */
    double gyromagnetic_ratio;
    double gilbert_alpha;
    double external_field_a_per_m[3];
    uint32_t nz_mag;
    uint32_t nz_mech;
    uint32_t k_point_count;
    uint32_t requested_mode_count;
} fullmag_fdm_floquet_1d_desc_v1;

typedef struct fullmag_fdm_floquet_1d_result_v1 {
    double *out_omega_re_rad_s;         /* k_point_count * requested_mode_count */
    double *out_omega_im_rad_s;         /* k_point_count * requested_mode_count */
    double *out_hybridization_chi_ph;   /* k_point_count * requested_mode_count */
    double *out_eigenvectors_re_im;     /* optional z-profiles (NULL when omitted) */
} fullmag_fdm_floquet_1d_result_v1;

#if defined(__cplusplus)
static_assert(static_cast<uint64_t>(FULLMAG_FDM_OPERATOR_ELASTODYNAMICS_VERLET) == (UINT64_C(1) << 19),
              "FDM elastodynamics Verlet operator bit mismatch");
static_assert(static_cast<uint64_t>(FULLMAG_FDM_OPERATOR_ELASTODYNAMICS_IMEX_Z) == (UINT64_C(1) << 20),
              "FDM elastodynamics IMEX-z operator bit mismatch");
static_assert(static_cast<uint64_t>(FULLMAG_FDM_OPERATOR_MECH_DIRECT_SOLVE) == (UINT64_C(1) << 21),
              "FDM mechanics direct solve operator bit mismatch");
static_assert(static_cast<uint64_t>(FULLMAG_FDM_OPERATOR_MECH_ITERATIVE_SOLVE) == (UINT64_C(1) << 22),
              "FDM mechanics iterative solve operator bit mismatch");
static_assert(static_cast<uint64_t>(FULLMAG_FDM_OPERATOR_PIEZO_GAUSS_SOLVE) == (UINT64_C(1) << 23),
              "FDM piezoelectric Gauss solve operator bit mismatch");

static_assert(sizeof(fullmag_fdm_mech_mode) == 4, "fullmag_fdm_mech_mode size mismatch");
static_assert(sizeof(fullmag_fdm_mech_layout) == 4, "fullmag_fdm_mech_layout size mismatch");
static_assert(sizeof(fullmag_fdm_mech_linear_solver) == 4, "fullmag_fdm_mech_linear_solver size mismatch");
static_assert(sizeof(fullmag_fdm_mech_bc_kind) == 4, "fullmag_fdm_mech_bc_kind size mismatch");

static_assert(sizeof(fullmag_fdm_elastic_material_v1) == 480, "fullmag_fdm_elastic_material_v1 size mismatch");
static_assert(alignof(fullmag_fdm_elastic_material_v1) == 8, "fullmag_fdm_elastic_material_v1 align mismatch");
static_assert(offsetof(fullmag_fdm_elastic_material_v1, density_kg_m3) == 0, "density_kg_m3 offset");
static_assert(offsetof(fullmag_fdm_elastic_material_v1, c_voigt_upper_pa) == 8, "c_voigt_upper_pa offset");
static_assert(offsetof(fullmag_fdm_elastic_material_v1, eta_voigt_upper_pas) == 176, "eta_voigt_upper_pas offset");
static_assert(offsetof(fullmag_fdm_elastic_material_v1, rayleigh_gamma_inv_s) == 344, "rayleigh_gamma_inv_s offset");
static_assert(offsetof(fullmag_fdm_elastic_material_v1, b_mel_sym_pa) == 352, "b_mel_sym_pa offset");
static_assert(offsetof(fullmag_fdm_elastic_material_v1, crystal_rot_row_major) == 400, "crystal_rot_row_major offset");
static_assert(offsetof(fullmag_fdm_elastic_material_v1, symmetry_class) == 472, "symmetry_class offset");
static_assert(offsetof(fullmag_fdm_elastic_material_v1, reserved0) == 476, "reserved0 offset");

static_assert(sizeof(fullmag_fdm_mech_bc_desc_v1) == 56, "fullmag_fdm_mech_bc_desc_v1 size mismatch");
static_assert(alignof(fullmag_fdm_mech_bc_desc_v1) == 8, "fullmag_fdm_mech_bc_desc_v1 align mismatch");
static_assert(offsetof(fullmag_fdm_mech_bc_desc_v1, face_id) == 0, "face_id offset");
static_assert(offsetof(fullmag_fdm_mech_bc_desc_v1, kind) == 4, "kind offset");
static_assert(offsetof(fullmag_fdm_mech_bc_desc_v1, absorber_cells) == 8, "absorber_cells offset");
static_assert(offsetof(fullmag_fdm_mech_bc_desc_v1, drive_expr_id) == 12, "drive_expr_id offset");
static_assert(offsetof(fullmag_fdm_mech_bc_desc_v1, target_reflection) == 16, "target_reflection offset");
static_assert(offsetof(fullmag_fdm_mech_bc_desc_v1, cfs_f0_hz) == 24, "cfs_f0_hz offset");
static_assert(offsetof(fullmag_fdm_mech_bc_desc_v1, prescribed_value) == 32, "prescribed_value offset");

static_assert(sizeof(fullmag_fdm_acoustic_drive_desc_v1) == 136, "fullmag_fdm_acoustic_drive_desc_v1 size mismatch");
static_assert(alignof(fullmag_fdm_acoustic_drive_desc_v1) == 8, "fullmag_fdm_acoustic_drive_desc_v1 align mismatch");
static_assert(offsetof(fullmag_fdm_acoustic_drive_desc_v1, drive_kind) == 0, "drive_kind offset");
static_assert(offsetof(fullmag_fdm_acoustic_drive_desc_v1, face_id) == 4, "face_id offset");
static_assert(offsetof(fullmag_fdm_acoustic_drive_desc_v1, geometry_params) == 8, "geometry_params offset");
static_assert(offsetof(fullmag_fdm_acoustic_drive_desc_v1, waveform_params) == 72, "waveform_params offset");

static_assert(sizeof(fullmag_fdm_mech_checkpoint_v1) == 48, "fullmag_fdm_mech_checkpoint_v1 size mismatch");
static_assert(alignof(fullmag_fdm_mech_checkpoint_v1) == 8, "fullmag_fdm_mech_checkpoint_v1 align mismatch");
static_assert(offsetof(fullmag_fdm_mech_checkpoint_v1, abi_version) == 0, "abi_version offset");
static_assert(offsetof(fullmag_fdm_mech_checkpoint_v1, struct_size) == 4, "struct_size offset");
static_assert(offsetof(fullmag_fdm_mech_checkpoint_v1, pitched_element_count) == 8, "pitched_element_count offset");
static_assert(offsetof(fullmag_fdm_mech_checkpoint_v1, u_xyz_host) == 16, "u_xyz_host offset");
static_assert(offsetof(fullmag_fdm_mech_checkpoint_v1, v_xyz_host) == 24, "v_xyz_host offset");
static_assert(offsetof(fullmag_fdm_mech_checkpoint_v1, pml_psi_host) == 32, "pml_psi_host offset");
static_assert(offsetof(fullmag_fdm_mech_checkpoint_v1, pml_psi_bytes) == 40, "pml_psi_bytes offset");

static_assert(sizeof(fullmag_fdm_elastodynamics_desc_v1) == 200, "fullmag_fdm_elastodynamics_desc_v1 size mismatch");
static_assert(alignof(fullmag_fdm_elastodynamics_desc_v1) == 8, "fullmag_fdm_elastodynamics_desc_v1 align mismatch");
static_assert(offsetof(fullmag_fdm_elastodynamics_desc_v1, abi_version) == 0, "abi_version offset");
static_assert(offsetof(fullmag_fdm_elastodynamics_desc_v1, struct_size) == 4, "struct_size offset");
static_assert(offsetof(fullmag_fdm_elastodynamics_desc_v1, mode) == 8, "mode offset");
static_assert(offsetof(fullmag_fdm_elastodynamics_desc_v1, layout) == 12, "layout offset");
static_assert(offsetof(fullmag_fdm_elastodynamics_desc_v1, linear_solver) == 16, "linear_solver offset");
static_assert(offsetof(fullmag_fdm_elastodynamics_desc_v1, mech_grid) == 24, "mech_grid offset");
static_assert(offsetof(fullmag_fdm_elastodynamics_desc_v1, mag_subgrid_offset) == 64, "mag_subgrid_offset offset");
static_assert(offsetof(fullmag_fdm_elastodynamics_desc_v1, include_rotational_mel) == 76, "include_rotational_mel offset");
static_assert(offsetof(fullmag_fdm_elastodynamics_desc_v1, hht_alpha) == 80, "hht_alpha offset");
static_assert(offsetof(fullmag_fdm_elastodynamics_desc_v1, cfl_safety) == 88, "cfl_safety offset");
static_assert(offsetof(fullmag_fdm_elastodynamics_desc_v1, linear_tol) == 96, "linear_tol offset");
static_assert(offsetof(fullmag_fdm_elastodynamics_desc_v1, adaptive_u_atol_m) == 104, "adaptive_u_atol_m offset");
static_assert(offsetof(fullmag_fdm_elastodynamics_desc_v1, adaptive_u_rtol) == 112, "adaptive_u_rtol offset");
static_assert(offsetof(fullmag_fdm_elastodynamics_desc_v1, thermal_temperature_k) == 120, "thermal_temperature_k offset");
static_assert(offsetof(fullmag_fdm_elastodynamics_desc_v1, thermal_rng_seed) == 128, "thermal_rng_seed offset");
static_assert(offsetof(fullmag_fdm_elastodynamics_desc_v1, linear_max_iter) == 136, "linear_max_iter offset");
static_assert(offsetof(fullmag_fdm_elastodynamics_desc_v1, material_count) == 140, "material_count offset");
static_assert(offsetof(fullmag_fdm_elastodynamics_desc_v1, materials) == 144, "materials offset");
static_assert(offsetof(fullmag_fdm_elastodynamics_desc_v1, domain_mask) == 152, "domain_mask offset");
static_assert(offsetof(fullmag_fdm_elastodynamics_desc_v1, material_id) == 160, "material_id offset");
static_assert(offsetof(fullmag_fdm_elastodynamics_desc_v1, cell_count) == 168, "cell_count offset");
static_assert(offsetof(fullmag_fdm_elastodynamics_desc_v1, boundary_conditions) == 176, "boundary_conditions offset");
static_assert(offsetof(fullmag_fdm_elastodynamics_desc_v1, boundary_condition_count) == 184, "boundary_condition_count offset");
static_assert(offsetof(fullmag_fdm_elastodynamics_desc_v1, acoustic_drive_count) == 188, "acoustic_drive_count offset");
static_assert(offsetof(fullmag_fdm_elastodynamics_desc_v1, acoustic_drives) == 192, "acoustic_drives offset");

static_assert(sizeof(fullmag_fdm_floquet_1d_desc_v1) == 96, "fullmag_fdm_floquet_1d_desc_v1 size mismatch");
static_assert(alignof(fullmag_fdm_floquet_1d_desc_v1) == 8, "fullmag_fdm_floquet_1d_desc_v1 align mismatch");
static_assert(offsetof(fullmag_fdm_floquet_1d_desc_v1, abi_version) == 0, "abi_version offset");
static_assert(offsetof(fullmag_fdm_floquet_1d_desc_v1, struct_size) == 4, "struct_size offset");
static_assert(offsetof(fullmag_fdm_floquet_1d_desc_v1, elastodynamics) == 8, "elastodynamics offset");
static_assert(offsetof(fullmag_fdm_floquet_1d_desc_v1, m0_layers_xyz) == 16, "m0_layers_xyz offset");
static_assert(offsetof(fullmag_fdm_floquet_1d_desc_v1, u0_layers_xyz) == 24, "u0_layers_xyz offset");
static_assert(offsetof(fullmag_fdm_floquet_1d_desc_v1, k_xy_rad_per_m) == 32, "k_xy_rad_per_m offset");
static_assert(offsetof(fullmag_fdm_floquet_1d_desc_v1, gyromagnetic_ratio) == 40, "gyromagnetic_ratio offset");
static_assert(offsetof(fullmag_fdm_floquet_1d_desc_v1, gilbert_alpha) == 48, "gilbert_alpha offset");
static_assert(offsetof(fullmag_fdm_floquet_1d_desc_v1, external_field_a_per_m) == 56, "external_field_a_per_m offset");
static_assert(offsetof(fullmag_fdm_floquet_1d_desc_v1, nz_mag) == 80, "nz_mag offset");
static_assert(offsetof(fullmag_fdm_floquet_1d_desc_v1, nz_mech) == 84, "nz_mech offset");
static_assert(offsetof(fullmag_fdm_floquet_1d_desc_v1, k_point_count) == 88, "k_point_count offset");
static_assert(offsetof(fullmag_fdm_floquet_1d_desc_v1, requested_mode_count) == 92, "requested_mode_count offset");

static_assert(sizeof(fullmag_fdm_floquet_1d_result_v1) == 32, "fullmag_fdm_floquet_1d_result_v1 size mismatch");
static_assert(alignof(fullmag_fdm_floquet_1d_result_v1) == 8, "fullmag_fdm_floquet_1d_result_v1 align mismatch");
static_assert(offsetof(fullmag_fdm_floquet_1d_result_v1, out_omega_re_rad_s) == 0, "out_omega_re_rad_s offset");
static_assert(offsetof(fullmag_fdm_floquet_1d_result_v1, out_omega_im_rad_s) == 8, "out_omega_im_rad_s offset");
static_assert(offsetof(fullmag_fdm_floquet_1d_result_v1, out_hybridization_chi_ph) == 16, "out_hybridization_chi_ph offset");
static_assert(offsetof(fullmag_fdm_floquet_1d_result_v1, out_eigenvectors_re_im) == 24, "out_eigenvectors_re_im offset");
#endif

typedef struct fullmag_fdm_cpu_hpc_backend fullmag_fdm_cpu_hpc_backend;

int fullmag_fdm_context_bind_elastodynamics_v1(
    fullmag_fdm_backend *handle,
    const fullmag_fdm_elastodynamics_desc_v1 *desc);
int fullmag_fdm_get_mech_checkpoint_v1(
    const fullmag_fdm_backend *handle,
    fullmag_fdm_mech_checkpoint_v1 *out_ckpt);
int fullmag_fdm_set_mech_checkpoint_v1(
    fullmag_fdm_backend *handle,
    const fullmag_fdm_mech_checkpoint_v1 *ckpt);
int fullmag_fdm_solve_floquet_1d_v1(
    const fullmag_fdm_floquet_1d_desc_v1 *desc,
    fullmag_fdm_floquet_1d_result_v1 *out);
int fullmag_fdm_cpu_hpc_backend_create_v1(
    const fullmag_fdm_elastodynamics_desc_v1 *desc,
    fullmag_fdm_cpu_hpc_backend **out_handle);
int fullmag_fdm_cpu_hpc_solve_quasistatic_v1(
    fullmag_fdm_cpu_hpc_backend *handle,
    const double *m_soa,
    double *out_u_soa,
    double *out_rel_residual);
int fullmag_fdm_cpu_hpc_step_elastodynamics_v1(
    fullmag_fdm_cpu_hpc_backend *handle,
    const double *m_start_soa,
    const double *dm_dt_soa,
    double t0_s,
    double dt_stage_s,
    double *out_h_mel_soa,
    double *out_eta_u);
void fullmag_fdm_cpu_hpc_backend_destroy_v1(
    fullmag_fdm_cpu_hpc_backend *handle);

/* ============================================================================
 * Append-only FDM GPU Elastodynamics Extended Binding & Runtime Helpers (v1)
 * ============================================================================ */

#define FULLMAG_FDM_MECH_FIELD_U 0u
#define FULLMAG_FDM_MECH_FIELD_U_DOT 1u
#define FULLMAG_FDM_MECH_FIELD_EPS 2u
#define FULLMAG_FDM_MECH_FIELD_SIGMA 3u
#define FULLMAG_FDM_MECH_FIELD_EDEN_EL 4u
#define FULLMAG_FDM_MECH_FIELD_EDEN_MEL 5u
#define FULLMAG_FDM_MECH_FIELD_EDEN_KIN_EL 6u
#define FULLMAG_FDM_MECH_FIELD_OMEGA_ROT 7u
#define FULLMAG_FDM_MECH_FIELD_SIGMA_ROT 8u
#define FULLMAG_FDM_MECH_FIELD_H_MEL 9u
/* With magnetic extension v2, CPU HPC exposes the unweighted density per
 * intersection in cell_offsets order. H_MEL uses the same sample order (xyz). */
#define FULLMAG_FDM_MECH_FIELD_EDEN_MEL_SAMPLE 10u

typedef struct fullmag_fdm_drive_face_entry_v1 {
    uint8_t axis;
    uint8_t pad0;
    uint16_t pad1;
    uint32_t drive_idx;
    uint32_t face_idx;
    uint32_t pad2;
    double re_force_n;
    double im_force_n;
} fullmag_fdm_drive_face_entry_v1;

typedef struct fullmag_fdm_drive_ghost_entry_v1 {
    uint32_t drive_idx;
    uint32_t ghost_idx;
    double re_tp;
    double im_tp;
    double re_tq;
    double im_tq;
} fullmag_fdm_drive_ghost_entry_v1;

typedef struct fullmag_fdm_drive_cell_entry_v1 {
    uint32_t drive_idx;
    uint32_t cell_idx;
    double peak_iso_stress_pa;
} fullmag_fdm_drive_cell_entry_v1;

typedef struct fullmag_fdm_drive_meta_v1 {
    uint32_t kind;
    uint32_t env_kind;
    uint32_t interp_mode;
    uint32_t extrap_mode;
    double frequency_hz;
    double phase_rad;
    double t0_s;
    double tau_rise_s;
    double tau_cool_s;
    double env_p0;
    double env_p1;
    double env_p2;
    double env_p3;
    uint32_t table_offset;
    uint32_t table_count;
} fullmag_fdm_drive_meta_v1;

typedef struct fullmag_fdm_elastodynamics_ext_desc_v1 {
    uint32_t abi_version;
    uint32_t struct_size;
    double mech_origin_m[3];
    uint32_t mag_subgrid_offset[3];
    uint32_t solver_override;
    double dt_mech_s;
    uint8_t periodic_override[3];
    uint8_t has_periodic_override;
    uint8_t plane_stress_2d;
    uint8_t include_rotation;
    uint8_t thermal_bath;
    uint8_t pad0;
    double temperature_k;
    uint64_t thermal_seed;
    const uint16_t *material_id_u16;
    const double *theta_cell_override;
    const double *mat_ms;
    const double *mat_beta_k;
    const double *mat_alpha_z;
    const double *mat_alpha_kv_z;
    const double *mat_delta_kc1_ms;
    const double *mat_theta_c;
    const double *mat_crystal_rot;
    const uint8_t *mat_mel_law_kind;
    const double *mat_b3;
    const double *mat_b4;
    const double *mat_iso_b;
    const uint8_t *mat_include_rotation;
    const uint8_t *mat_is_ferromagnet;
    const uint8_t *mat_aniso_ref_stress_free;
    const uint8_t *mat_thermal_bath;
    const double *mat_ku1;
    const double *mat_ku2;
    const double *mat_u_axis;
    const double *mat_kc1;
    const double *mat_kc2;
    const double *mat_kc3;
    const double *mat_c1;
    const double *mat_c2;
    const double *mat_c3;
    const uint8_t *mat_has_uniaxial;
    const uint8_t *mat_has_cubic;
    const uint32_t *bc_kind_override;
    const double *bc_pml_width_m;
    const double *bc_vec_values;
    const double *bc_impedance_vals;
    const uint8_t *bc_faces_mask;
    const uint32_t *bc_owner_material_id;
    const double *abl_face_x;
    const double *abl_face_y;
    const double *abl_face_z;
    const double *static_cell_stress_voigt;
    const double *static_face_force_x;
    const double *static_face_force_y;
    const double *static_face_force_z;
    uint32_t push_entry_count;
    uint32_t pull_layer_count;
    const uint32_t *push_offsets;
    const uint32_t *push_layer_idx;
    const uint32_t *push_mag_cell;
    const double *push_weights;
    const uint32_t *const *pull_offsets;
    const uint32_t *const *pull_mech_cell;
    const double *const *pull_weights;
    const uint64_t *pull_layer_cell_counts;
    uint32_t drive_meta_count;
    uint32_t drive_table_count;
    uint32_t drive_face_count;
    uint32_t drive_ghost_count;
    uint32_t drive_cell_count;
    uint32_t pad1;
    const fullmag_fdm_drive_meta_v1 *drive_meta;
    const double *drive_table_t;
    const double *drive_table_v;
    const fullmag_fdm_drive_face_entry_v1 *drive_face_entries;
    const fullmag_fdm_drive_ghost_entry_v1 *drive_ghost_entries;
    const fullmag_fdm_drive_cell_entry_v1 *drive_cell_entries;
} fullmag_fdm_elastodynamics_ext_desc_v1;

/* Each entry describes one magnetic native cell intersecting a mechanical cell.
 * cell_weight = intersection volume / mechanical volume. AoS spin/field arrays
 * on a CPU handle created with this extension have sample_count triples in CSR order.
 * Layer field assembly uses the separate transpose weights intersection/native volume. */
/* Magnetic extension v2 only: bit on a nonzero mat_is_ferromagnet entry
 * certifies that all magnetic samples of this material are fixed during the run. */
#define FULLMAG_FDM_MAGNETIC_MATERIAL_STATIONARY 0x80u

typedef struct fullmag_fdm_magnetic_sample_v1 {
    double cell_weight;
    double ms;
    double ku1;
    double u_axis[3];
    double kc1;
    double c1[3];
    double c2[3];
    double c3[3];
} fullmag_fdm_magnetic_sample_v1;

typedef struct fullmag_fdm_elastodynamics_magnetic_ext_v2 {
    fullmag_fdm_elastodynamics_ext_desc_v1 base;
    uint64_t sample_count;
    const uint32_t *cell_offsets; /* n_mechanical_cells + 1 */
    const fullmag_fdm_magnetic_sample_v1 *samples; /* sample_count */
} fullmag_fdm_elastodynamics_magnetic_ext_v2;


/* Fixed deformation on a native magnetic grid. Each 7-tuple gives the xx,yy,zz,
 * yz,xz,xy monomial coefficients and the constant energy density in J/m3.
 * Select UINT32_MAX for a single grid. Count is one (uniform) or the layer size. */
int fullmag_fdm_context_set_prescribed_mel_v2(fullmag_fdm_backend *handle,
    uint32_t layer, const double *coefficients, uint64_t count);

int fullmag_fdm_context_bind_elastodynamics_ext_v1(
    fullmag_fdm_backend *handle,
    const fullmag_fdm_elastodynamics_desc_v1 *desc,
    const fullmag_fdm_elastodynamics_ext_desc_v1 *ext);
/* Signed load potential (-W_stat plus prescribed charge work, J) from the last successful mechanical
 * scalar evaluation, including a resident single-layer BB evaluation.
 * Returns zero outside quasistatic mechanics. This getter does not evaluate
 * a new state. The scalar vector and reported internal energies are unchanged. */
int fullmag_fdm_backend_last_quasistatic_load_potential_v1(
    const fullmag_fdm_backend *handle,
    double *out_load_potential_j);
int fullmag_fdm_backend_get_mech_scalars_v1(
    const fullmag_fdm_backend *handle,
    double *out_e_el,
    double *out_e_kin_el,
    double *out_e_mel,
    double *out_residual_norm,
    double *out_max_disp_m,
    double *out_max_strain);
int fullmag_fdm_backend_copy_mech_field_f64_v1(
    const fullmag_fdm_backend *handle,
    uint32_t field_id,
    double *out_host,
    uint64_t out_len);
int fullmag_fdm_backend_solve_mech_quasistatic_v1(
    fullmag_fdm_backend *handle,
    double time_s);
int fullmag_fdm_context_create_elastic_only_v1(
    uint32_t precision,
    fullmag_fdm_backend **out_handle);
int fullmag_fdm_backend_step_mech_only_v1(
    fullmag_fdm_backend *handle,
    double start_time_s,
    double dt_s);
int fullmag_fdm_gpu_mechanics_probe_v1(
    const char *case_name,
    char *out_json,
    uint64_t out_cap);

/* ============================================================================
 * Append-only ADR-0032 Native CPU HPC Elastodynamics Helpers (v1)
 * (`fdm_cpu_native_hpc`: AVX-512 64x8x8 + OpenMP + MKL PARDISO + OpenMPI)
 * ============================================================================ */

int fullmag_fdm_cpu_hpc_backend_create_ext_v1(
    const fullmag_fdm_elastodynamics_desc_v1 *desc,
    const fullmag_fdm_elastodynamics_ext_desc_v1 *ext,
    fullmag_fdm_cpu_hpc_backend **out_handle);
int fullmag_fdm_cpu_hpc_solve_quasistatic_at_v1(
    fullmag_fdm_cpu_hpc_backend *handle,
    const double *m_mech_aos,
    double time_s,
    double *out_rel_residual);
/* On a solver failure, out_error receives the workspace diagnostic when available.
 * The caller may pass NULL. Copy the borrowed string before reusing or destroying the handle. */
int fullmag_fdm_cpu_hpc_solve_quasistatic_at_v2(
    fullmag_fdm_cpu_hpc_backend *handle,
    const double *m_mech_aos,
    double time_s,
    double *out_rel_residual,
    const char **out_error);
int fullmag_fdm_cpu_hpc_advance_stage_v1(
    fullmag_fdm_cpu_hpc_backend *handle,
    double t_start_s,
    double dt_stage_s,
    const double *m_start_aos,
    const double *m_end_aos);
int fullmag_fdm_cpu_hpc_advance_hermite_v1(
    fullmag_fdm_cpu_hpc_backend *handle,
    double t_start_s,
    double h_step_s,
    const double *m0_aos,
    const double *h_dm0_aos,
    const double *m1_aos,
    const double *h_dm1_aos,
    double atol_u,
    double rtol_u,
    double *out_eta_u);
int fullmag_fdm_cpu_hpc_eval_h_mel_and_energies_v1(
    fullmag_fdm_cpu_hpc_backend *handle,
    const double *m_mech_aos,
    double time_s,
    double *out_h_mel_aos,
    double *out_e_el,
    double *out_e_kin_el,
    double *out_e_mel,
    double *out_residual_norm,
    double *out_max_disp_m,
    double *out_max_strain);
int fullmag_fdm_cpu_hpc_snapshot_save_v1(
    fullmag_fdm_cpu_hpc_backend *handle);
int fullmag_fdm_cpu_hpc_snapshot_restore_v1(
    fullmag_fdm_cpu_hpc_backend *handle);
int fullmag_fdm_cpu_hpc_quasistatic_load_potential_j_v1(
    const fullmag_fdm_cpu_hpc_backend *handle, double *out_load_potential_j);
int fullmag_fdm_cpu_hpc_copy_mech_field_f64_v1(
    const fullmag_fdm_cpu_hpc_backend *handle,
    uint32_t field_id,
    double *out_host,
    uint64_t out_len);
int fullmag_fdm_cpu_hpc_get_runtime_info_v1(
    const fullmag_fdm_cpu_hpc_backend *handle,
    char *out_json,
    uint64_t out_cap);
int fullmag_fdm_cpu_hpc_run_mpi_parity_check_v1(
    const fullmag_fdm_cpu_hpc_backend *handle,
    const double *m_mech_aos,
    uint32_t n_steps,
    double dt_sub_s,
    char *out_json,
    uint64_t out_cap);
int fullmag_fdm_cpu_hpc_probe_v1(
    const char *case_name,
    char *out_json,
    uint64_t out_cap);
int fullmag_fdm_cpu_hpc_advance_hermite_stages_v1(
    fullmag_fdm_cpu_hpc_backend *handle,
    double t_start_s,
    double h_step_s,
    const double *stage_nodes,
    uint32_t stage_node_count,
    const double *m0_aos,
    const double *h_dm0_aos,
    const double *m1_aos,
    const double *h_dm1_aos,
    double atol_u,
    double rtol_u,
    double *out_eta_u);

/* ============================================================================
 * Append-only Task 14 FDM Spectral Solvers ABI (v1)
 *   - 1D-in-z Virieux Floquet-Bloch multilayer eigensolver (MKL zgeev / cusolverDnXgeev)
 *   - 3D Virieux Harmonic Balance driven response (MKL PARDISO mtype=13 / cuDSS CUDSS_C_64F)
 * ============================================================================ */

#define FULLMAG_FDM_FLOQUET_1D_EXT_ABI_V1 1u
#define FULLMAG_FDM_HARMONIC_BALANCE_3D_ABI_V1 1u

typedef struct fullmag_fdm_floquet_1d_layer_v1 {
    double m0[3];
    double eps0_voigt[6];
    double rot0_xyz[3];
    double ms_a_m;
    double aex_j_m;
    double aex_z_plus;
    double alpha_llg;
    double h_ext[3];
    double ku1_j_m3;
    double ku2_j_m3;
    double anis_u[3];
    double kc1_j_m3;
    double kc2_j_m3;
    double kc3_j_m3;
    double cubic_c1[3];
    double cubic_c2[3];
    double cubic_c3[3];
    double c_voigt_lab[36];
    double eta_kv_voigt_lab[36];
    double rho_kg_m3;
    double eta_mass_1_s;
    double beta_k_s;
    double b1_pa;
    double b2_pa;
    double b3_pa;
    double b4_pa;
    double iso_b_pa;
    double delta_kc1_ms_j_m3;
    double crystal_rot_row_major[9];
    uint32_t mel_law_kind;
    uint32_t is_ferromagnet;
    uint32_t include_rotation;
    uint32_t aniso_ref_stress_free;
    uint32_t has_uniaxial;
    uint32_t has_cubic;
} fullmag_fdm_floquet_1d_layer_v1;

typedef struct fullmag_fdm_floquet_1d_ext_desc_v1 {
    uint32_t abi_version;
    uint32_t struct_size;
    uint32_t nz;
    uint32_t use_gpu;
    uint32_t include_demag;
    uint32_t include_exchange;
    uint32_t include_mechanics;
    uint32_t periodic_z;
    uint32_t bc_z_minus;
    uint32_t bc_z_plus;
    uint32_t target_kind;
    uint32_t requested_mode_count;
    uint32_t k_point_count;
    uint32_t include_k_rot_uu;
    double dx_m;
    double dy_m;
    double dz_m;
    double gamma0_m_a_s;
    double lk_impedance_z_minus[3];
    double lk_impedance_z_plus[3];
    double target_omega_rad_s;
    double omega_min_rad_s;
    double omega_max_rad_s;
    double modal_residual_tol;
    const fullmag_fdm_floquet_1d_layer_v1 *layers;
    const double *k_vectors_rad_per_m;
} fullmag_fdm_floquet_1d_ext_desc_v1;

typedef struct fullmag_fdm_floquet_1d_ext_result_v1 {
    uint32_t abi_version;
    uint32_t struct_size;
    uint32_t capacity_modes_per_k;
    uint32_t mode_stride_doubles;
    double *out_omega_re_rad_s;
    double *out_omega_im_rad_s;
    double *out_chi_ph;
    double *out_eps_q;
    double *out_eps_u;
    double *out_eps_v;
    double *out_max_block_residual;
    uint32_t *out_branch_id;
    uint32_t *out_modes_found_per_k;
    double *out_modes_q_u_re_im;
    uint32_t out_used_gpu;
    uint32_t out_n_q_dof;
    uint32_t out_n_u_dof;
    uint32_t out_total_modes_found;
    double out_raw_si_scale_ratio;
    double out_scaled_scale_ratio;
} fullmag_fdm_floquet_1d_ext_result_v1;

typedef struct fullmag_fdm_harmonic_balance_3d_desc_v1 {
    uint32_t abi_version;
    uint32_t struct_size;
    const fullmag_fdm_elastodynamics_desc_v1 *mech_desc;
    const fullmag_fdm_elastodynamics_ext_desc_v1 *mech_ext;
    uint32_t use_gpu;
    uint32_t include_demag;
    uint32_t include_exchange;
    uint32_t include_mechanics;
    uint32_t include_mag_damping;
    uint32_t include_mech_damping;
    uint32_t freq_count;
    uint32_t pad0;
    double gamma0_m_a_s;
    double k_vector_rad_per_m[3];
    double h_ext_a_m[3];
    double h_rf_re_a_m[3];
    double h_rf_im_a_m[3];
    const double *m0_aos;
    const double *u0_cell_aos;
    const double *ms_cell;
    const double *aex_cell;
    const double *alpha_cell;
    const double *h_ext_cell_aos;
    const double *h_rf_cell_re_im;
    const double *ku1_cell;
    const double *ku2_cell;
    const double *anis_u_cell_aos;
    const double *kc1_cell;
    const double *kc2_cell;
    const double *kc3_cell;
    const double *cubic_c1_cell_aos;
    const double *cubic_c2_cell_aos;
    const double *cubic_c3_cell_aos;
    const double *frequencies_hz;
} fullmag_fdm_harmonic_balance_3d_desc_v1;

/* Optional, size-tagged extension. Each frequency writes 22 doubles:
 * 3x3 Cartesian chi [response, drive, real/imag], 3 SI block residuals and magnetic volume [m^3].
 * The base prefix keeps the original descriptor and all v1 entrypoints ABI compatible. */
typedef struct fullmag_fdm_harmonic_balance_3d_desc_susceptibility_v1 {
    fullmag_fdm_harmonic_balance_3d_desc_v1 base;
    double *out_susceptibility;
    uint64_t susceptibility_double_count;
} fullmag_fdm_harmonic_balance_3d_desc_susceptibility_v1;

typedef struct fullmag_fdm_harmonic_balance_3d_result_v1 {
    uint32_t abi_version;
    uint32_t struct_size;
    uint32_t freq_count;
    uint32_t n_cells;
    double *out_m_complex_re_im;
    double *out_q_complex_re_im; /* optional tangent components */
    double *out_mean_delta_u_re_im;
    double *out_disp_amplitude_m;
    double *out_absorbed_power_w;
    double *out_eps_q;
    double *out_eps_u;
    double *out_max_block_residual;
    uint64_t out_cudss_npivots_total; /* UINT64_MAX when cuDSS cannot report a count, GPU only. */
    uint32_t out_used_gpu;
    uint32_t out_n_q_dof;
    uint32_t out_n_u_dof;
    uint32_t out_n_ghost_dof;
} fullmag_fdm_harmonic_balance_3d_result_v1;

int fullmag_fdm_solve_floquet_1d_ext_v1(
    const fullmag_fdm_floquet_1d_ext_desc_v1 *desc,
    fullmag_fdm_floquet_1d_ext_result_v1 *out,
    char *err_buf,
    uint64_t err_cap);

int fullmag_fdm_solve_harmonic_balance_3d_v1(
    const fullmag_fdm_harmonic_balance_3d_desc_v1 *desc,
    fullmag_fdm_harmonic_balance_3d_result_v1 *out,
    char *err_buf,
    uint64_t err_cap);

/* Optional Gamma-point cell-center displacement, [frequency,z,y,x,xyz,re/im] in m.
 * A null output with zero capacity skips the spatial field. */
int fullmag_fdm_solve_harmonic_balance_3d_fields_v1(
    const fullmag_fdm_harmonic_balance_3d_desc_v1 *desc,
    fullmag_fdm_harmonic_balance_3d_result_v1 *out,
    double *out_u_cell_re_im,
    uint64_t u_double_count,
    char *err_buf,
    uint64_t err_cap);

/* Optional engineering-operator tensor outputs, collocated to mechanical cells.
 * Both arrays are [frequency,z,y,x,xx/yy/zz/yz/xz/xy,real/imag], with tensor
 * shear (no factor two) for strain and symmetric physical stress in Pa.
 * tensor_double_count is the capacity in doubles of EACH non-null tensor. */
int fullmag_fdm_solve_harmonic_balance_3d_tensors_v1(
    const fullmag_fdm_harmonic_balance_3d_desc_v1 *desc,
    fullmag_fdm_harmonic_balance_3d_result_v1 *out,
    double *out_u_cell_re_im, uint64_t u_double_count,
    double *out_strain, double *out_stress, uint64_t tensor_double_count,
    char *err_buf, uint64_t err_cap);

int fullmag_fdm_spectral_probe_v1(
    const char *case_name,
    char *out_json,
    uint64_t out_cap);

/* ============================================================================
 * Append-only PR 2 (v2.1) Magnetoelastic Physics Extensions (Barnett/EdH,
 * Nanson Shape Rotation, Staggered Mixed u-p Incompressibility)
 * ============================================================================ */

#define FULLMAG_FDM_ELASTODYNAMICS_V21_PHYSICS_ABI_V1 UINT32_C(1)
#define FULLMAG_FDM_MECH_FIELD_OMEGA_LAT_DOT 11u /* cell-avg 0.5*curl(v) [rad/s], 3 doubles/cell */
#define FULLMAG_FDM_MECH_FIELD_SIGMA_EDH     12u /* cell-avg sigma_EdH [yz,xz,xy] [Pa], 3 doubles/cell */
#define FULLMAG_FDM_MECH_FIELD_PRESSURE      13u /* mixed u-p cell pressure p_c [Pa], 1 double/cell */

typedef struct fullmag_fdm_elastodynamics_v21_physics_desc_v1 {
    uint32_t abi_version;                      /* FULLMAG_FDM_ELASTODYNAMICS_V21_PHYSICS_ABI_V1 */
    uint32_t struct_size;                      /* sizeof(fullmag_fdm_elastodynamics_v21_physics_desc_v1) */
    uint32_t material_count;
    uint32_t use_mixed_up_incompressible;      /* 0 or 1: staggered u-p saddle point */
    const uint8_t *mat_include_barnett_gyromagnetic; /* [material_count], 0 or 1 */
    const uint8_t *mat_include_shape_rotation;       /* [material_count], 0 or 1 */
    const double  *mat_shape_normal_xyz;             /* [3 * material_count], unit vectors */
    const double  *mat_gamma0_m_a_s;                 /* [material_count], Gilbert gamma_0 */
    const double  *mat_alpha_llg;                    /* [material_count], Gilbert alpha */
} fullmag_fdm_elastodynamics_v21_physics_desc_v1;

/* Called after bind_elastodynamics_ext_v1 / cpu_hpc_backend_create_ext_v1, before first step/solve. */
int fullmag_fdm_context_set_elastodynamics_v21_physics_v1(
    fullmag_fdm_backend *handle,
    const fullmag_fdm_elastodynamics_v21_physics_desc_v1 *desc);

int fullmag_fdm_cpu_hpc_set_v21_physics_v1(
    fullmag_fdm_cpu_hpc_backend *handle,
    const fullmag_fdm_elastodynamics_v21_physics_desc_v1 *desc);

int fullmag_fdm_cpu_hpc_set_dm_dt_v1(
    fullmag_fdm_cpu_hpc_backend *handle,
    const double *dm_dt_mech_aos,
    uint64_t len);

/* Append-only spectral v2.1 entrypoints (reusing frozen v1 descriptors + separate v21 struct). */
typedef struct fullmag_fdm_spectral_v21_physics_desc_v1 {
    uint32_t abi_version;
    uint32_t struct_size;
    uint32_t entry_count;                      /* nz (Floquet 1D) or material_count (HB 3D) */
    uint32_t reserved0;
    const uint8_t *include_barnett_gyromagnetic;
    const uint8_t *include_shape_rotation;
    const double  *shape_normal_xyz;           /* [3 * entry_count] */
} fullmag_fdm_spectral_v21_physics_desc_v1;

int fullmag_fdm_solve_floquet_1d_v21_v1(
    const fullmag_fdm_floquet_1d_ext_desc_v1 *desc,
    const fullmag_fdm_spectral_v21_physics_desc_v1 *v21,
    fullmag_fdm_floquet_1d_ext_result_v1 *out,
    char *err_buf, uint64_t err_cap);

int fullmag_fdm_solve_harmonic_balance_3d_v21_v1(
    const fullmag_fdm_harmonic_balance_3d_desc_v1 *desc,
    const fullmag_fdm_spectral_v21_physics_desc_v1 *v21,
    fullmag_fdm_harmonic_balance_3d_result_v1 *out,
    double *out_u_cell_re_im, uint64_t u_double_count,
    double *out_strain, double *out_stress, uint64_t tensor_double_count,
    char *err_buf, uint64_t err_cap);

#if defined(__cplusplus)
static_assert(sizeof(fullmag_fdm_elastodynamics_v21_physics_desc_v1) == 56,
              "fullmag_fdm_elastodynamics_v21_physics_desc_v1 size mismatch");
static_assert(alignof(fullmag_fdm_elastodynamics_v21_physics_desc_v1) == 8,
              "fullmag_fdm_elastodynamics_v21_physics_desc_v1 align mismatch");
static_assert(offsetof(fullmag_fdm_elastodynamics_v21_physics_desc_v1, mat_include_barnett_gyromagnetic) == 16,
              "mat_include_barnett_gyromagnetic offset mismatch");
static_assert(offsetof(fullmag_fdm_elastodynamics_v21_physics_desc_v1, mat_alpha_llg) == 48,
              "mat_alpha_llg offset mismatch");
static_assert(sizeof(fullmag_fdm_spectral_v21_physics_desc_v1) == 40,
              "fullmag_fdm_spectral_v21_physics_desc_v1 size mismatch");
static_assert(alignof(fullmag_fdm_spectral_v21_physics_desc_v1) == 8,
              "fullmag_fdm_spectral_v21_physics_desc_v1 align mismatch");
static_assert(offsetof(fullmag_fdm_spectral_v21_physics_desc_v1, include_barnett_gyromagnetic) == 16,
              "include_barnett_gyromagnetic offset mismatch");
static_assert(offsetof(fullmag_fdm_spectral_v21_physics_desc_v1, shape_normal_xyz) == 32,
              "shape_normal_xyz offset mismatch");
#endif

/* ============================================================================
 * Append-only Track B2 (v2.2) Magnetoelastic Mechanics Extensions
 *   - Compliant Schoenberg Linear-Slip Acoustic Interfaces
 *   - Finite-Strain Green-Lagrange Total-Lagrangian Nonlinear Elasticity
 * ============================================================================ */

#define FULLMAG_FDM_ELASTODYNAMICS_V22_ABI_V1 UINT32_C(1)
#define FULLMAG_FDM_KINEMATICS_SMALL_STRAIN   UINT32_C(0)
#define FULLMAG_FDM_KINEMATICS_GREEN_LAGRANGE UINT32_C(1)
#define FULLMAG_FDM_CONSTITUTIVE_SVK          UINT32_C(0)
#define FULLMAG_FDM_CONSTITUTIVE_NEO_HOOKEAN  UINT32_C(1)
/* Append-only field_id values for fullmag_fdm_backend_copy_mech_field_f64_v1 /
 * fullmag_fdm_cpu_hpc_copy_mech_field_f64_v1:
 *   14 = Green-Lagrange strain E [E11,E22,E33,2E23,2E13,2E12] (6 doubles/cell)
 *   15 = 2nd Piola-Kirchhoff stress S [S11,S22,S33,S23,S13,S12] [Pa] (6 doubles/cell)
 *   16 = 1st Piola-Kirchhoff stress P (9 row-major doubles/cell) [Pa]. */
#define FULLMAG_FDM_MECH_FIELD_GL_STRAIN      14u
#define FULLMAG_FDM_MECH_FIELD_PK2_STRESS     15u
#define FULLMAG_FDM_MECH_FIELD_PK1_STRESS     16u

typedef struct fullmag_fdm_schoenberg_interface_v1 {
    uint32_t material_id_a;             /* 1-based elastic material ID on side A */
    uint32_t material_id_b;             /* 1-based elastic material ID on side B */
    uint32_t axis;                      /* 0=x, 1=y, 2=z, UINT32_MAX=general */
    uint32_t reserved0;
    double   normal_lab[3];             /* unit normal pointing A -> B */
    double   tangent1_lab[3];           /* orthonormal tangent t1 */
    double   tangent2_lab[3];           /* orthonormal tangent t2 = n x t1 */
    double   k_principal_pa_per_m[3];   /* [K_n, K_t1, K_t2] > 0 [N/m^3] */
    double   d_principal_pa_s_per_m[3]; /* [D_n, D_t1, D_t2] >= 0 [Pa*s/m] */
    double   k_lab_upper6_pa_per_m[6];  /* SPD K_if upper6 [Kxx,Kxy,Kxz,Kyy,Kyz,Kzz] */
    double   d_lab_upper6_pa_s_per_m[6];/* PSD D_if upper6 [Dxx,Dxy,Dxz,Dyy,Dyz,Dzz] */
} fullmag_fdm_schoenberg_interface_v1;

typedef struct fullmag_fdm_elastodynamics_v22_desc_v1 {
    uint32_t abi_version;               /* FULLMAG_FDM_ELASTODYNAMICS_V22_ABI_V1 */
    uint32_t struct_size;               /* sizeof(fullmag_fdm_elastodynamics_v22_desc_v1) */
    uint32_t kinematics;                /* 0=SmallStrain, 1=GreenLagrange */
    uint32_t newton_max_iterations;     /* default 25 */
    uint32_t load_steps;                /* default 1 */
    uint32_t material_count;
    double   newton_rtol;               /* default 1e-10 */
    double   newton_atol;               /* default 1e-12 */
    const uint32_t *mat_kinematics;     /* [material_count], 0=SmallStrain, 1=GreenLagrange */
    const uint32_t *mat_constitutive_model; /* [material_count], 0=SVK, 1=NeoHookean */
    const fullmag_fdm_schoenberg_interface_v1 *interfaces;
    uint64_t interface_count;
} fullmag_fdm_elastodynamics_v22_desc_v1;

typedef struct fullmag_fdm_elastodynamics_v22_telemetry_v1 {
    uint32_t abi_version;               /* FULLMAG_FDM_ELASTODYNAMICS_V22_ABI_V1 */
    uint32_t struct_size;               /* sizeof(fullmag_fdm_elastodynamics_v22_telemetry_v1) */
    uint32_t green_lagrange_active;
    uint32_t schoenberg_interface_count;
    uint32_t last_newton_iterations;
    uint32_t total_newton_iterations;
    double   last_newton_rel_residual;
    double   interface_energy_j;
    double   min_deformation_jacobian;
    double   max_green_lagrange_strain;
} fullmag_fdm_elastodynamics_v22_telemetry_v1;

typedef struct fullmag_fdm_spectral_v22_interfaces_desc_v1 {
    uint32_t abi_version;               /* FULLMAG_FDM_ELASTODYNAMICS_V22_ABI_V1 */
    uint32_t struct_size;               /* sizeof(fullmag_fdm_spectral_v22_interfaces_desc_v1) */
    uint32_t interface_count;
    uint32_t reserved0;
    const fullmag_fdm_schoenberg_interface_v1 *interfaces;
    const uint32_t *floquet_layer_z_index; /* optional [interface_count] z-seam index k between layer k and k+1 */
} fullmag_fdm_spectral_v22_interfaces_desc_v1;

/* Called after bind_elastodynamics_ext_v1 / cpu_hpc_backend_create_ext_v1, before first step/solve. */
int fullmag_fdm_context_set_elastodynamics_v22_v1(
    fullmag_fdm_backend *handle,
    const fullmag_fdm_elastodynamics_v22_desc_v1 *desc);

int fullmag_fdm_context_get_elastodynamics_v22_telemetry_v1(
    const fullmag_fdm_backend *handle,
    fullmag_fdm_elastodynamics_v22_telemetry_v1 *out_telemetry);

int fullmag_fdm_cpu_hpc_set_v22_v1(
    fullmag_fdm_cpu_hpc_backend *handle,
    const fullmag_fdm_elastodynamics_v22_desc_v1 *desc);

int fullmag_fdm_cpu_hpc_get_v22_telemetry_v1(
    const fullmag_fdm_cpu_hpc_backend *handle,
    fullmag_fdm_elastodynamics_v22_telemetry_v1 *out_telemetry);

int fullmag_fdm_solve_floquet_1d_v22_v1(
    const fullmag_fdm_floquet_1d_ext_desc_v1 *desc,
    const fullmag_fdm_spectral_v21_physics_desc_v1 *v21,
    const fullmag_fdm_spectral_v22_interfaces_desc_v1 *v22,
    fullmag_fdm_floquet_1d_ext_result_v1 *out,
    char *err_buf, uint64_t err_cap);

int fullmag_fdm_solve_harmonic_balance_3d_v22_v1(
    const fullmag_fdm_harmonic_balance_3d_desc_v1 *desc,
    const fullmag_fdm_spectral_v21_physics_desc_v1 *v21,
    const fullmag_fdm_spectral_v22_interfaces_desc_v1 *v22,
    fullmag_fdm_harmonic_balance_3d_result_v1 *out,
    double *out_u_cell_re_im, uint64_t u_double_count,
    double *out_strain, double *out_stress, uint64_t tensor_double_count,
    char *err_buf, uint64_t err_cap);

#if defined(__cplusplus)
static_assert(sizeof(fullmag_fdm_schoenberg_interface_v1) == 232,
              "fullmag_fdm_schoenberg_interface_v1 size mismatch");
static_assert(alignof(fullmag_fdm_schoenberg_interface_v1) == 8,
              "fullmag_fdm_schoenberg_interface_v1 align mismatch");
static_assert(offsetof(fullmag_fdm_schoenberg_interface_v1, normal_lab) == 16,
              "fullmag_fdm_schoenberg_interface_v1.normal_lab offset mismatch");
static_assert(offsetof(fullmag_fdm_schoenberg_interface_v1, k_principal_pa_per_m) == 88,
              "fullmag_fdm_schoenberg_interface_v1.k_principal_pa_per_m offset mismatch");
static_assert(offsetof(fullmag_fdm_schoenberg_interface_v1, k_lab_upper6_pa_per_m) == 136,
              "fullmag_fdm_schoenberg_interface_v1.k_lab_upper6_pa_per_m offset mismatch");
static_assert(offsetof(fullmag_fdm_schoenberg_interface_v1, d_lab_upper6_pa_s_per_m) == 184,
              "fullmag_fdm_schoenberg_interface_v1.d_lab_upper6_pa_s_per_m offset mismatch");

static_assert(sizeof(fullmag_fdm_elastodynamics_v22_desc_v1) == 72,
              "fullmag_fdm_elastodynamics_v22_desc_v1 size mismatch");
static_assert(alignof(fullmag_fdm_elastodynamics_v22_desc_v1) == 8,
              "fullmag_fdm_elastodynamics_v22_desc_v1 align mismatch");
static_assert(offsetof(fullmag_fdm_elastodynamics_v22_desc_v1, newton_rtol) == 24,
              "fullmag_fdm_elastodynamics_v22_desc_v1.newton_rtol offset mismatch");
static_assert(offsetof(fullmag_fdm_elastodynamics_v22_desc_v1, mat_kinematics) == 40,
              "fullmag_fdm_elastodynamics_v22_desc_v1.mat_kinematics offset mismatch");
static_assert(offsetof(fullmag_fdm_elastodynamics_v22_desc_v1, interfaces) == 56,
              "fullmag_fdm_elastodynamics_v22_desc_v1.interfaces offset mismatch");
static_assert(offsetof(fullmag_fdm_elastodynamics_v22_desc_v1, interface_count) == 64,
              "fullmag_fdm_elastodynamics_v22_desc_v1.interface_count offset mismatch");

static_assert(sizeof(fullmag_fdm_elastodynamics_v22_telemetry_v1) == 56,
              "fullmag_fdm_elastodynamics_v22_telemetry_v1 size mismatch");
static_assert(alignof(fullmag_fdm_elastodynamics_v22_telemetry_v1) == 8,
              "fullmag_fdm_elastodynamics_v22_telemetry_v1 align mismatch");
static_assert(offsetof(fullmag_fdm_elastodynamics_v22_telemetry_v1, last_newton_rel_residual) == 24,
              "fullmag_fdm_elastodynamics_v22_telemetry_v1.last_newton_rel_residual offset mismatch");
static_assert(offsetof(fullmag_fdm_elastodynamics_v22_telemetry_v1, max_green_lagrange_strain) == 48,
              "fullmag_fdm_elastodynamics_v22_telemetry_v1.max_green_lagrange_strain offset mismatch");

static_assert(sizeof(fullmag_fdm_spectral_v22_interfaces_desc_v1) == 32,
              "fullmag_fdm_spectral_v22_interfaces_desc_v1 size mismatch");
static_assert(alignof(fullmag_fdm_spectral_v22_interfaces_desc_v1) == 8,
              "fullmag_fdm_spectral_v22_interfaces_desc_v1 align mismatch");
static_assert(offsetof(fullmag_fdm_spectral_v22_interfaces_desc_v1, interfaces) == 16,
              "fullmag_fdm_spectral_v22_interfaces_desc_v1.interfaces offset mismatch");
static_assert(offsetof(fullmag_fdm_spectral_v22_interfaces_desc_v1, floquet_layer_z_index) == 24,
              "fullmag_fdm_spectral_v22_interfaces_desc_v1.floquet_layer_z_index offset mismatch");
#endif

/* ============================================================================
 * Append-only Track B1 Coupled 2D/3D Piezoelectricity & IDT Electrodes ABI (v1)
 *   Constitutive (exact SI):
 *     T_ij = C^E_{ijkl} eps_{kl} - e_{kij} E_k
 *     D_i  = e_{ikl} eps_{kl} + eps^S_{ik} E_k,   E = -grad(phi_e)
 *     div(D) = rho_free
 * ============================================================================ */

/* Reserve 14..16 for Track B2 v2.2 finite-strain tensors so Track B1/B2 field IDs are disjoint. */
#define FULLMAG_FDM_MECH_FIELD_PHI_E   17u /* cell-center electric potential phi_e [V], 1 double/cell */
#define FULLMAG_FDM_MECH_FIELD_E_FIELD 18u /* cell-center electric field E = -grad(phi_e) [V/m], 3 doubles/cell */
#define FULLMAG_FDM_MECH_FIELD_D_FIELD 19u /* cell-center electric displacement D [C/m^2], 3 doubles/cell */

#define FULLMAG_FDM_ELECTRIC_BC_OPEN_CIRCUIT        0u /* D_n = 0 */
#define FULLMAG_FDM_ELECTRIC_BC_GROUNDED            1u /* phi_e = 0 (short-circuit) */
#define FULLMAG_FDM_ELECTRIC_BC_DIRICHLET_POTENTIAL 2u /* phi_e = V(t) or V_phasor */
#define FULLMAG_FDM_ELECTRIC_BC_FLOATING_ELECTRODE  3u /* equipotential phi_e = V_elec, -int D.n_out dS = Q_0 */
#define FULLMAG_FDM_ELECTRIC_BC_IDT_VOLTAGE         4u /* alternating-finger IDT voltage drive */
#define FULLMAG_FDM_ELECTRIC_BC_VACUUM_HALFSPACE    5u /* 1D Floquet vacuum half-space D_n = eps_0 |k| phi_e */

#define FULLMAG_FDM_PIEZO_GAUSS_SOLVER_AUTO   0u
#define FULLMAG_FDM_PIEZO_GAUSS_SOLVER_DIRECT 1u /* MKL PARDISO / cuDSS */
#define FULLMAG_FDM_PIEZO_GAUSS_SOLVER_PCG    2u /* PCG / AMG iterative */

typedef struct fullmag_fdm_piezo_material_v1 {
    uint32_t piezo_active;             /* 0 = non-piezoelectric, 1 = active piezoelectric */
    uint32_t reserved0;
    double   e_voigt_lab_c_m2[18];     /* row-major 3x6 lab-frame e_{kI} [C/m^2], Voigt [11,22,33,23,13,12] */
    double   epsilon_s_lab_upper[6];   /* lab-frame SPD clamped permittivity row-major upper triangle [xx,xy,xz,yy,yz,zz] [F/m] */
    double   free_charge_density_c_m3; /* prescribed rho_free [C/m^3] */
} fullmag_fdm_piezo_material_v1;

typedef struct fullmag_fdm_electric_bc_desc_v1 {
    uint32_t kind;                     /* FULLMAG_FDM_ELECTRIC_BC_* */
    uint32_t face_mask;                /* low 6 bits: x-,x+,y-,y+,z-,z+ */
    uint32_t material_id;              /* UINT32_MAX = all piezo regions, else 0-based material slot */
    uint32_t electrode_index;          /* 0-based floating electrode index, or UINT32_MAX */
    uint32_t finger_pairs;             /* for IDT_VOLTAGE */
    uint32_t bipolar;                  /* 1 = alternating +/-V/2, 0 = unipolar 0/+V */
    uint32_t env_kind;                 /* 0=None, 1=Constant, 2=Sinusoidal, 3=Pulse, 4=PiecewiseLinear, 5=Sinc, 6=Tabulated */
    uint32_t env_table_offset;
    uint32_t env_table_count;
    uint32_t env_interp_extrap;        /* low 16 bits = interp_mode, high 16 bits = extrap_mode */
    double   voltage_v;                /* DC / real amplitude [V] */
    double   voltage_phasor_re_im[2];  /* harmonic complex phasor [Re(V), Im(V)] [V] */
    double   total_charge_c;           /* prescribed Q_0 = -int D.n_out dS [C] */
    double   center_m[3];              /* IDT center [x, y, z] [m] */
    double   direction_unit[3];        /* IDT wavevector unit direction [dx, dy, dz] */
    double   pitch_m;                  /* IDT spatial period Lambda [m] */
    double   metallization_ratio;      /* finger width / half-pitch ratio a/p in (0, 1) */
    double   aperture_m;               /* IDT transverse aperture W [m] (<= 0 => full width) */
    double   frequency_hz;             /* carrier frequency f_0 [Hz] */
    double   phase_rad;                /* carrier phase [rad] */
    double   env_params[4];            /* envelope parameters [p0, p1, p2, p3] */
} fullmag_fdm_electric_bc_desc_v1;

typedef struct fullmag_fdm_piezo_desc_v1 {
    uint32_t abi_version;              /* FULLMAG_FDM_PIEZOELECTRIC_ABI_V1 */
    uint32_t struct_size;              /* sizeof(fullmag_fdm_piezo_desc_v1) */
    uint32_t material_count;
    uint32_t electric_bc_count;
    uint32_t floating_electrode_count;
    uint32_t gauss_solver_policy;      /* FULLMAG_FDM_PIEZO_GAUSS_SOLVER_* */
    double   gauss_rel_tol;
    double   gauss_abs_tol;
    const fullmag_fdm_piezo_material_v1 *materials;       /* [material_count] */
    const fullmag_fdm_electric_bc_desc_v1 *electric_bcs;  /* [electric_bc_count] */
    const double *env_times_s;         /* [env_table_len] */
    const double *env_values;          /* [env_table_len] */
    uint64_t env_table_len;
} fullmag_fdm_piezo_desc_v1;

typedef struct fullmag_fdm_piezo_scalars_v1 {
    uint32_t abi_version;              /* FULLMAG_FDM_PIEZOELECTRIC_ABI_V1 */
    uint32_t struct_size;              /* sizeof(fullmag_fdm_piezo_scalars_v1) */
    uint32_t piezo_active;
    uint32_t reserved0;
    double   e_elec_j;                 /* 0.5 * int E . eps^S . E dV [J] */
    double   h_piezo_j;                /* int (0.5*eps:C^E:eps - E.e:eps - 0.5*E.eps^S.E) dV [J] */
    double   gauss_residual_norm;      /* relative residual of div(D) - rho_free */
    double   max_abs_phi_e_v;          /* max |phi_e| [V] */
} fullmag_fdm_piezo_scalars_v1;

typedef struct fullmag_fdm_floquet_1d_piezo_layer_v1 {
    uint32_t piezo_active;
    uint32_t reserved0;
    double   e_voigt_lab_c_m2[18];     /* row-major 3x6 lab-frame e_{kI} [C/m^2] */
    double   epsilon_s_lab_upper[6];   /* lab-frame SPD permittivity row-major upper triangle [xx,xy,xz,yy,yz,zz] [F/m] */
} fullmag_fdm_floquet_1d_piezo_layer_v1;

typedef struct fullmag_fdm_floquet_1d_piezo_desc_v1 {
    uint32_t abi_version;              /* FULLMAG_FDM_PIEZOELECTRIC_ABI_V1 */
    uint32_t struct_size;              /* sizeof(fullmag_fdm_floquet_1d_piezo_desc_v1) */
    uint32_t layer_count;              /* must match desc->nz */
    uint32_t electric_bc_z_minus;      /* FULLMAG_FDM_ELECTRIC_BC_* */
    uint32_t electric_bc_z_plus;       /* FULLMAG_FDM_ELECTRIC_BC_* */
    uint32_t reserved0;
    const fullmag_fdm_floquet_1d_piezo_layer_v1 *layers; /* [layer_count] */
} fullmag_fdm_floquet_1d_piezo_desc_v1;

/* Called after bind_elastodynamics_ext_v1 / cpu_hpc_backend_create_ext_v1, before first step/solve. */
int fullmag_fdm_context_set_piezo_v1(
    fullmag_fdm_backend *handle,
    const fullmag_fdm_piezo_desc_v1 *desc);

int fullmag_fdm_cpu_hpc_set_piezo_v1(
    fullmag_fdm_cpu_hpc_backend *handle,
    const fullmag_fdm_piezo_desc_v1 *desc);

int fullmag_fdm_backend_get_piezo_scalars_v1(
    const fullmag_fdm_backend *handle,
    fullmag_fdm_piezo_scalars_v1 *out_scalars);

int fullmag_fdm_cpu_hpc_get_piezo_scalars_v1(
    const fullmag_fdm_cpu_hpc_backend *handle,
    fullmag_fdm_piezo_scalars_v1 *out_scalars);

int fullmag_fdm_solve_floquet_1d_piezo_v1(
    const fullmag_fdm_floquet_1d_ext_desc_v1 *desc,
    const fullmag_fdm_floquet_1d_piezo_desc_v1 *piezo,
    fullmag_fdm_floquet_1d_ext_result_v1 *out,
    char *err_buf,
    uint64_t err_cap);

int fullmag_fdm_solve_harmonic_balance_3d_piezo_v1(
    const fullmag_fdm_harmonic_balance_3d_desc_v1 *desc,
    const fullmag_fdm_piezo_desc_v1 *piezo,
    fullmag_fdm_harmonic_balance_3d_result_v1 *out,
    double *out_u_cell_re_im,
    uint64_t u_double_count,
    double *out_phi_e_re_im,
    uint64_t phi_e_double_count,
    double *out_strain,
    double *out_stress,
    uint64_t tensor_double_count,
    char *err_buf,
    uint64_t err_cap);

#if defined(__cplusplus)
static_assert(sizeof(fullmag_fdm_piezo_material_v1) == 208,
              "fullmag_fdm_piezo_material_v1 size mismatch");
static_assert(alignof(fullmag_fdm_piezo_material_v1) == 8,
              "fullmag_fdm_piezo_material_v1 align mismatch");
static_assert(offsetof(fullmag_fdm_piezo_material_v1, e_voigt_lab_c_m2) == 8,
              "e_voigt_lab_c_m2 offset mismatch");
static_assert(offsetof(fullmag_fdm_piezo_material_v1, epsilon_s_lab_upper) == 152,
              "epsilon_s_lab_upper offset mismatch");
static_assert(offsetof(fullmag_fdm_piezo_material_v1, free_charge_density_c_m3) == 200,
              "free_charge_density_c_m3 offset mismatch");

static_assert(sizeof(fullmag_fdm_electric_bc_desc_v1) == 192,
              "fullmag_fdm_electric_bc_desc_v1 size mismatch");
static_assert(alignof(fullmag_fdm_electric_bc_desc_v1) == 8,
              "fullmag_fdm_electric_bc_desc_v1 align mismatch");
static_assert(offsetof(fullmag_fdm_electric_bc_desc_v1, voltage_v) == 40,
              "voltage_v offset mismatch");
static_assert(offsetof(fullmag_fdm_electric_bc_desc_v1, total_charge_c) == 64,
              "total_charge_c offset mismatch");
static_assert(offsetof(fullmag_fdm_electric_bc_desc_v1, pitch_m) == 120,
              "pitch_m offset mismatch");
static_assert(offsetof(fullmag_fdm_electric_bc_desc_v1, env_params) == 160,
              "env_params offset mismatch");

static_assert(sizeof(fullmag_fdm_piezo_desc_v1) == 80,
              "fullmag_fdm_piezo_desc_v1 size mismatch");
static_assert(alignof(fullmag_fdm_piezo_desc_v1) == 8,
              "fullmag_fdm_piezo_desc_v1 align mismatch");
static_assert(offsetof(fullmag_fdm_piezo_desc_v1, gauss_rel_tol) == 24,
              "gauss_rel_tol offset mismatch");
static_assert(offsetof(fullmag_fdm_piezo_desc_v1, materials) == 40,
              "materials offset mismatch");
static_assert(offsetof(fullmag_fdm_piezo_desc_v1, env_table_len) == 72,
              "env_table_len offset mismatch");

static_assert(sizeof(fullmag_fdm_piezo_scalars_v1) == 48,
              "fullmag_fdm_piezo_scalars_v1 size mismatch");
static_assert(alignof(fullmag_fdm_piezo_scalars_v1) == 8,
              "fullmag_fdm_piezo_scalars_v1 align mismatch");
static_assert(offsetof(fullmag_fdm_piezo_scalars_v1, e_elec_j) == 16,
              "e_elec_j offset mismatch");
static_assert(offsetof(fullmag_fdm_piezo_scalars_v1, max_abs_phi_e_v) == 40,
              "max_abs_phi_e_v offset mismatch");

static_assert(sizeof(fullmag_fdm_floquet_1d_piezo_layer_v1) == 200,
              "fullmag_fdm_floquet_1d_piezo_layer_v1 size mismatch");
static_assert(alignof(fullmag_fdm_floquet_1d_piezo_layer_v1) == 8,
              "fullmag_fdm_floquet_1d_piezo_layer_v1 align mismatch");
static_assert(offsetof(fullmag_fdm_floquet_1d_piezo_layer_v1, epsilon_s_lab_upper) == 152,
              "floquet epsilon_s_lab_upper offset mismatch");

static_assert(sizeof(fullmag_fdm_floquet_1d_piezo_desc_v1) == 32,
              "fullmag_fdm_floquet_1d_piezo_desc_v1 size mismatch");
static_assert(alignof(fullmag_fdm_floquet_1d_piezo_desc_v1) == 8,
              "fullmag_fdm_floquet_1d_piezo_desc_v1 align mismatch");
static_assert(offsetof(fullmag_fdm_floquet_1d_piezo_desc_v1, layers) == 24,
              "floquet layers offset mismatch");
#endif

#ifdef __cplusplus
}
#endif

#endif /* FULLMAG_FDM_H */
