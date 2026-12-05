/*
 * mtj_abi_v1.h — Binary-stable C11/C++17 ABI v1 records for Fullmag MTJ physics.
 *
 * Implements the §5.1 frozen records in docs/specs/mtj-dynamics-runtime-contract-v1.md
 * plus layer-bound multilayer FDM v2 attachment wrappers.
 */

#ifndef FULLMAG_FDM_MTJ_ABI_V1_H
#define FULLMAG_FDM_MTJ_ABI_V1_H

#include <stdint.h>

#if defined(__cplusplus)
#ifndef FULLMAG_MTJ_ALIGN8
#define FULLMAG_MTJ_ALIGN8 alignas(8)
#define FULLMAG_MTJ_ALIGN8_FIELD
#endif
#else
#ifndef FULLMAG_MTJ_ALIGN8
#define FULLMAG_MTJ_ALIGN8
#define FULLMAG_MTJ_ALIGN8_FIELD _Alignas(8)
#endif
#endif

#ifndef FULLMAG_MTJ_ABI_V1
#define FULLMAG_MTJ_ABI_V1 UINT32_C(1)
#endif
#define FULLMAG_FDM_MTJ_ABI_V1 UINT32_C(1)
#ifndef FULLMAG_MTJ_STRUCT_VERSION_V1
#define FULLMAG_MTJ_STRUCT_VERSION_V1 UINT32_C(1)
#endif
#ifndef FULLMAG_MTJ_PREFIX_V1_MIN_SIZE
#define FULLMAG_MTJ_PREFIX_V1_MIN_SIZE UINT32_C(32)
#endif

enum {
    FULLMAG_MTJ_POINTER_SPACE_HOST_READ_ONLY = 0,
    FULLMAG_MTJ_POINTER_SPACE_DEVICE_READ_ONLY = 1,
};

enum {
    FULLMAG_MTJ_AF_MODEL_STATIC_UNIDIRECTIONAL = 0,
    FULLMAG_MTJ_AF_MODEL_MAURI_DOMAIN_WALL = 1,
    FULLMAG_MTJ_AF_MODEL_GRANULAR_THERMAL_AF = 2,
};

#ifndef FULLMAG_ABI_PREFIX_V1_DEFINED
#define FULLMAG_ABI_PREFIX_V1_DEFINED
typedef struct FULLMAG_MTJ_ALIGN8 fullmag_abi_prefix_v1 {
    FULLMAG_MTJ_ALIGN8_FIELD uint32_t abi_version;
    uint32_t struct_version;
    uint32_t struct_size;
    uint32_t reserved_flags;
    uint64_t required_features;
    uint64_t reserved0;
} fullmag_abi_prefix_v1; /* MIN_SIZE_V1 = 32 */

typedef uint64_t fullmag_mtj_feature_bits_v1;
#define FULLMAG_MTJ_FEAT_STRICT_RESIDENCY     (UINT64_C(1) << 0)
#define FULLMAG_MTJ_FEAT_INTERLAYER_EXCHANGE  (UINT64_C(1) << 1)
#define FULLMAG_MTJ_FEAT_EXCHANGE_BIAS        (UINT64_C(1) << 2)
#define FULLMAG_MTJ_FEAT_IPMA_VCMA            (UINT64_C(1) << 3)
#define FULLMAG_MTJ_FEAT_TUNNEL_BARRIER_ROBIN (UINT64_C(1) << 4)
#define FULLMAG_MTJ_FEAT_DYNAMIC_RL_STT       (UINT64_C(1) << 5)
#define FULLMAG_MTJ_FEAT_EXTERNAL_CIRCUIT_DAE (UINT64_C(1) << 6)
#define FULLMAG_MTJ_FEAT_MULTI_OERSTED_SUPER  (UINT64_C(1) << 7)
#define FULLMAG_MTJ_FEAT_VORONOI_GRANULAR     (UINT64_C(1) << 8)
#define FULLMAG_MTJ_FEAT_CHECKPOINT_V1        (UINT64_C(1) << 9)
#define FULLMAG_MTJ_KNOWN_FEATURES_V1         ((UINT64_C(1) << 10) - UINT64_C(1))
#endif

typedef struct FULLMAG_MTJ_ALIGN8 fullmag_mtj_interlayer_exchange_desc_v1 {
    fullmag_abi_prefix_v1 prefix;
    uint32_t pair_count;
    uint32_t pointer_space;
    uint64_t reserved1;
    const uint32_t *lower_cell_or_node_ids;
    const uint32_t *upper_cell_or_node_ids;
    const double   *face_area_m2;
    double          j1_j_per_m2;
    double          j2_j_per_m2;
} fullmag_mtj_interlayer_exchange_desc_v1; /* MIN_SIZE_V1 = 88 */

typedef struct FULLMAG_MTJ_ALIGN8 fullmag_mtj_exchange_bias_desc_v1 {
    fullmag_abi_prefix_v1 prefix;
    uint32_t af_model;
    uint32_t face_count;
    uint32_t pointer_space;
    uint32_t reserved1;
    double   j_eb_j_per_m2;
    double   k_rot_j_per_m2;
    double   direction_unit[3];
    double   af_thickness_m;
    double   af_anisotropy_j_per_m3;
    const uint32_t *target_cell_or_node_ids;
    const double   *face_area_m2;
} fullmag_mtj_exchange_bias_desc_v1; /* MIN_SIZE_V1 = 120 */

typedef struct FULLMAG_MTJ_ALIGN8 fullmag_mtj_interfacial_anisotropy_desc_v1 {
    fullmag_abi_prefix_v1 prefix;
    uint32_t face_count;
    uint32_t vcma_enabled;
    uint32_t pointer_space;
    uint32_t reserved1;
    double   k_s_j_per_m2;
    double   vcma_xi_j_per_v_m;
    double   barrier_thickness_m;
    double   normal_unit[3];
    const uint32_t *target_cell_or_node_ids;
    const double   *face_area_m2;
} fullmag_mtj_interfacial_anisotropy_desc_v1; /* MIN_SIZE_V1 = 112 */

typedef struct FULLMAG_MTJ_ALIGN8 fullmag_mtj_tunnel_barrier_desc_v1 {
    fullmag_abi_prefix_v1 prefix;
    uint32_t barrier_formulation;
    uint32_t refresh_mode;
    uint32_t reaction_on_reference;
    uint32_t breakdown_policy;
    double   g_p_s_per_m2;
    double   g_ap_s_per_m2;
    double   v_half_v;
    double   bdr_c1_p_per_v;
    double   bdr_c2_p_per_v2;
    double   bdr_c1_ap_per_v;
    double   bdr_c2_ap_per_v2;
    double   torkance_dl_a1;
    double   torkance_dl_a2;
    double   torkance_fl_b0;
    double   torkance_fl_b1;
    double   torkance_fl_b2;
    double   v_breakdown_v;
    double   refresh_epsilon_m;
    double   stack_normal_unit[3];
} fullmag_mtj_tunnel_barrier_desc_v1; /* MIN_SIZE_V1 = 184 */

typedef struct FULLMAG_MTJ_ALIGN8 fullmag_mtj_circuit_desc_v1 {
    fullmag_abi_prefix_v1 prefix;
    uint32_t topology;
    uint32_t dc_source_kind;
    uint32_t rf_enabled;
    uint32_t has_r_load;
    double   z0_ohm;
    double   r_series_ohm;
    double   r_shunt_ohm;
    double   c_pad_f;
    double   l_field_line_h;
    double   bias_tee_c_f;
    double   bias_tee_l_h;
    double   r_load_ohm;
    double   dc_bias_si;
    double   rf_v_th_peak_v;
    double   rf_frequency_hz;
    double   rf_phase_rad;
} fullmag_mtj_circuit_desc_v1; /* MIN_SIZE_V1 = 144 */

typedef struct FULLMAG_MTJ_ALIGN8 fullmag_mtj_circuit_stage_state_v1 {
    fullmag_abi_prefix_v1 prefix;
    double time_s;
    double v_c_pad_v;
    double v_c_bias_tee_v;
    double i_l_bias_tee_a;
    double i_l_field_line_a;
    double v_mtj_v;
    double i_mtj_a;
    double i_field_line_a;
    double r_mtj_ohm;
    double g_mtj_s;
    double max_barrier_voltage_v;
    double lockin_v_dc_acc;
    double lockin_in_phase_acc;
    double lockin_quad_acc;
    double lockin_weight_s;
} fullmag_mtj_circuit_stage_state_v1; /* MIN_SIZE_V1 = 152 */

typedef struct FULLMAG_MTJ_ALIGN8 fullmag_mtj_electrical_observables_v1 {
    fullmag_abi_prefix_v1 prefix;
    double time_s;
    double mtj_resistance_ohm;
    double mtj_conductance_s;
    double mtj_voltage_v;
    double mtj_current_a;
    double mtj_tmr_ratio;
    double mtj_joule_power_w;
    double mtj_breakdown_ratio;
    double spin_diode_rectified_voltage_v;
    double spin_diode_in_phase_v;
    double spin_diode_quadrature_v;
    double spin_diode_sensitivity_v_per_w;
} fullmag_mtj_electrical_observables_v1; /* MIN_SIZE_V1 = 128 */

typedef struct FULLMAG_MTJ_ALIGN8 fullmag_vortex_core_state_v1 {
    fullmag_abi_prefix_v1 prefix;
    double  time_s;
    double  x_core_m;
    double  y_core_m;
    double  core_radius_m;
    double  core_local_energy_j;
    int32_t polarity;
    int32_t chirality;
} fullmag_vortex_core_state_v1; /* MIN_SIZE_V1 = 80 */

/* Layer-bound multilayer FDM v2 wrappers preserving the exact §5.1 records as `base`. */
typedef struct FULLMAG_MTJ_ALIGN8 fullmag_fdm_mtj_iec_desc_v1 {
    fullmag_mtj_interlayer_exchange_desc_v1 base;
    uint32_t lower_layer_index;
    uint32_t upper_layer_index;
} fullmag_fdm_mtj_iec_desc_v1; /* 96 bytes */

typedef struct FULLMAG_MTJ_ALIGN8 fullmag_fdm_mtj_eb_desc_v1 {
    fullmag_mtj_exchange_bias_desc_v1 base;
    uint32_t target_layer_index;
    uint32_t reserved0;
} fullmag_fdm_mtj_eb_desc_v1; /* 128 bytes */

typedef struct FULLMAG_MTJ_ALIGN8 fullmag_fdm_mtj_ipma_desc_v1 {
    fullmag_mtj_interfacial_anisotropy_desc_v1 base;
    uint32_t target_layer_index;
    uint32_t reserved0;
} fullmag_fdm_mtj_ipma_desc_v1; /* 120 bytes */

/* ── Slice M1.2 additive enums and multilayer transport/circuit ABI v1 records ── */

enum {
    FULLMAG_MTJ_BARRIER_BROKEN_H1_ROBIN = 0,
    FULLMAG_MTJ_BARRIER_VOLUMETRIC_SIGMA = 1,
};

enum {
    FULLMAG_MTJ_REFRESH_PER_RK_STAGE = 0,
    FULLMAG_MTJ_REFRESH_UNIT_BIAS_LINEAR = 1,
    FULLMAG_MTJ_REFRESH_MAG_THRESHOLD = 2,
};

enum {
    FULLMAG_MTJ_BREAKDOWN_ABORT_STAGE = 0,
    FULLMAG_MTJ_BREAKDOWN_WARN_AND_RECORD = 1,
};

enum {
    FULLMAG_MTJ_CIRCUIT_FOUR_TERMINAL = 0,
    FULLMAG_MTJ_CIRCUIT_TWO_TERMINAL_WITH_FL = 1,
    FULLMAG_MTJ_CIRCUIT_SERIES_RECTENNA = 2,
};

enum {
    FULLMAG_MTJ_DC_SOURCE_NONE = 0,
    FULLMAG_MTJ_DC_SOURCE_CURRENT = 1,
    FULLMAG_MTJ_DC_SOURCE_VOLTAGE = 2,
};

enum {
    FULLMAG_MTJ_OERSTED_LEAD_CLOSURE_NONE = 0,
    FULLMAG_MTJ_OERSTED_LEAD_CLOSURE_SEMI_INFINITE_Z = 1,
};

enum {
    FULLMAG_MTJ_OERSTED_KERNEL_VOLUME_3D = 0,
    FULLMAG_MTJ_OERSTED_KERNEL_LEAD_BOTTOM_2D = 1,
    FULLMAG_MTJ_OERSTED_KERNEL_LEAD_TOP_2D = 2,
};

typedef struct FULLMAG_MTJ_ALIGN8 fullmag_mtj_complex64_v1 {
    FULLMAG_MTJ_ALIGN8_FIELD double re;
    double im;
} fullmag_mtj_complex64_v1; /* 16 bytes */

typedef struct FULLMAG_MTJ_ALIGN8 fullmag_fdm_mtj_charge_layer_desc_v1 {
    FULLMAG_MTJ_ALIGN8_FIELD uint32_t is_magnetic_layer;
    uint32_t magnetic_layer_index; /* UINT32_MAX when is_magnetic_layer == 0 */
    uint32_t nx;
    uint32_t ny;
    uint32_t nz;
    uint32_t reserved0;
    double   dx_m;
    double   dy_m;
    double   dz_m;
    double   origin_z_m;
    double   sigma_scalar_spm;
    const double  *sigma_cell_spm; /* nullable; if non-null, length == cell_count */
    const uint8_t *active_mask;    /* nullable; if non-null, length == cell_count */
    uint64_t cell_count;           /* must equal (uint64_t)nx * ny * nz */
} fullmag_fdm_mtj_charge_layer_desc_v1; /* 88 bytes */

typedef struct FULLMAG_MTJ_ALIGN8 fullmag_fdm_mtj_tunnel_barrier_desc_v1 {
    fullmag_mtj_tunnel_barrier_desc_v1 base;
    uint32_t lower_charge_layer_index;
    uint32_t upper_charge_layer_index;
    uint32_t lower_mag_layer_index;
    uint32_t upper_mag_layer_index;
    uint32_t pair_count;
    uint32_t pointer_space;
    uint32_t enable_stt;
    uint32_t reserved0;
    const uint32_t *lower_cell_ids;
    const uint32_t *upper_cell_ids;
    const double   *face_area_m2;
    double          barrier_thickness_m;
} fullmag_fdm_mtj_tunnel_barrier_desc_v1; /* 248 bytes */

typedef struct FULLMAG_MTJ_ALIGN8 fullmag_fdm_mtj_vcma_binding_v1 {
    FULLMAG_MTJ_ALIGN8_FIELD uint32_t ipma_index;
    uint32_t tunnel_barrier_index;
    uint32_t face_count;
    uint32_t reserved0;
    const uint32_t *ipma_to_barrier_face_map;
} fullmag_fdm_mtj_vcma_binding_v1; /* 24 bytes */

typedef struct FULLMAG_MTJ_ALIGN8 fullmag_fdm_mtj_oersted_kernel_pair_v1 {
    FULLMAG_MTJ_ALIGN8_FIELD uint32_t dst_mag_layer;
    uint32_t src_cond_layer;
    uint32_t dst_iz;
    uint32_t src_iz;
    uint32_t fft_nx;
    uint32_t fft_ny;
    uint32_t fft_nz;      /* 1 for 2D-XY plane-pair kernels */
    uint32_t kernel_kind; /* FULLMAG_MTJ_OERSTED_KERNEL_* */
    const fullmag_mtj_complex64_v1 *gx;
    const fullmag_mtj_complex64_v1 *gy;
    const fullmag_mtj_complex64_v1 *gz; /* nullable for 2D vertical lead kernels */
    uint64_t kernel_len; /* complex count: fft_nx*fft_ny (full) or (fft_nx/2+1)*fft_ny (half) */
} fullmag_fdm_mtj_oersted_kernel_pair_v1; /* 64 bytes */

typedef struct FULLMAG_MTJ_ALIGN8 fullmag_fdm_mtj_transport_stack_desc_v1 {
    fullmag_abi_prefix_v1 prefix;
    const fullmag_fdm_mtj_charge_layer_desc_v1 *charge_layers;
    uint32_t charge_layer_count;
    uint32_t barrier_count;
    const fullmag_fdm_mtj_tunnel_barrier_desc_v1 *barriers;
    const fullmag_fdm_mtj_vcma_binding_v1 *vcma_bindings;
    uint32_t vcma_binding_count;
    uint32_t bottom_terminal_layer_index;
    uint32_t top_terminal_layer_index;
    uint32_t bottom_terminal_cell_count;
    const uint32_t *bottom_terminal_cells;
    const uint32_t *top_terminal_cells;
    uint32_t top_terminal_cell_count;
    uint32_t cg_max_iters;
    const double *interlayer_contact_resistance_ohm_m2; /* nullable; len = charge_layer_count - 1 */
    double   cg_rel_tol;
    double   flux_balance_tol;
    uint32_t newton_max_iters;
    uint32_t oersted_enabled;
    uint32_t oersted_lead_closure;
    uint32_t oersted_kernel_count;
    const fullmag_fdm_mtj_oersted_kernel_pair_v1 *oersted_kernels;
    const double *const *field_line_basis_xyz_per_mag_layer; /* nullable; array of mag_layer_count ptrs */
    uint32_t field_line_basis_layer_count;
    uint32_t reserved0;
} fullmag_fdm_mtj_transport_stack_desc_v1; /* 168 bytes */

typedef struct FULLMAG_MTJ_ALIGN8 fullmag_fdm_mtj_circuit_attach_desc_v1 {
    fullmag_mtj_circuit_desc_v1 base;
    uint32_t tunnel_barrier_index;
    uint32_t ideal_bias_tee;
    uint32_t lockin_enabled;
    uint32_t newton_max_iters;
    double   newton_tol_v;
    double   lockin_window_start_s;
    double   lockin_window_end_s;
    const double *dc_envelope_program;
    uint64_t dc_envelope_program_len;
    const double *fl_ext_program;
    uint64_t fl_ext_program_len;
    const fullmag_mtj_circuit_stage_state_v1 *initial_state;
    double   fl_ext_current_a;
    double   v_dc_baseline_v;
} fullmag_fdm_mtj_circuit_attach_desc_v1; /* 240 bytes */

typedef struct FULLMAG_MTJ_ALIGN8 fullmag_fdm_mtj_breakdown_info_v1 {
    fullmag_abi_prefix_v1 prefix;
    uint32_t triggered;
    uint32_t barrier_index;
    uint32_t peak_face_index;
    uint32_t peak_lower_cell;
    uint32_t peak_upper_cell;
    uint32_t reserved0;
    double   time_s;
    double   peak_voltage_v;
    double   v_breakdown_v;
    double   breakdown_ratio;
} fullmag_fdm_mtj_breakdown_info_v1; /* 88 bytes */

/*
 * Slice M1.2C — Online MTJ electrical & polarity-agnostic vortex core
 * observable configuration (append-only; preserves all frozen v1 layouts above).
 *
 * FULLMAG_VORTEX_FLAG_MULTI_CORE_DETECTED is reported in
 * fullmag_vortex_core_state_v1::prefix.reserved_flags when a secondary
 * |m_z| >= min_abs_mz core exists beyond max(3 * core_radius_m, 2 * chirality_r_in_m).
 */
#define FULLMAG_VORTEX_FLAG_MULTI_CORE_DETECTED (UINT32_C(1) << 0)

typedef struct FULLMAG_MTJ_ALIGN8 fullmag_mtj_vortex_tracker_config_v1 {
    fullmag_abi_prefix_v1 prefix;       /* offset 0, size 32 */
    uint32_t target_layer_index;        /* offset 32: target magnetic layer index */
    uint32_t enabled;                   /* offset 36: 0=electrical only, 1=electrical+vortex */
    double   min_abs_mz;                /* offset 40: default 0.5 (1040 Eq. 100) */
    double   weight_power;              /* offset 48: default 4.0 (1040 Eq. 102) */
    double   chirality_r_in_m;          /* offset 56: default 15e-9 (1040 Eq. 111) */
    double   local_energy_aperture_m;   /* offset 64: default 16e-9 (1040 Eq. 119) */
    double   origin_x_m;                /* offset 72: layer native_origin[0] [m] */
    double   origin_y_m;                /* offset 80: layer native_origin[1] [m] */
} fullmag_mtj_vortex_tracker_config_v1; /* 88 bytes */

#ifdef __cplusplus
static_assert(sizeof(fullmag_abi_prefix_v1) == 32, "prefix size must be 32");
static_assert(alignof(fullmag_abi_prefix_v1) == 8, "prefix align must be 8");
static_assert(sizeof(fullmag_mtj_interlayer_exchange_desc_v1) == 88, "iec size must be 88");
static_assert(sizeof(fullmag_mtj_exchange_bias_desc_v1) == 120, "eb size must be 120");
static_assert(sizeof(fullmag_mtj_interfacial_anisotropy_desc_v1) == 112, "ipma size must be 112");
static_assert(sizeof(fullmag_mtj_tunnel_barrier_desc_v1) == 184, "tb size must be 184");
static_assert(sizeof(fullmag_mtj_circuit_desc_v1) == 144, "circuit size must be 144");
static_assert(sizeof(fullmag_mtj_circuit_stage_state_v1) == 152, "state size must be 152");
static_assert(sizeof(fullmag_mtj_electrical_observables_v1) == 128, "obs size must be 128");
static_assert(sizeof(fullmag_vortex_core_state_v1) == 80, "vortex core size must be 80");
static_assert(sizeof(fullmag_fdm_mtj_iec_desc_v1) == 96, "fdm iec size must be 96");
static_assert(sizeof(fullmag_fdm_mtj_eb_desc_v1) == 128, "fdm eb size must be 128");
static_assert(sizeof(fullmag_fdm_mtj_ipma_desc_v1) == 120, "fdm ipma size must be 120");
static_assert(sizeof(fullmag_mtj_complex64_v1) == 16, "mtj complex64 size must be 16");
static_assert(alignof(fullmag_mtj_complex64_v1) == 8, "mtj complex64 align must be 8");
static_assert(sizeof(fullmag_fdm_mtj_charge_layer_desc_v1) == 88, "fdm charge layer size must be 88");
static_assert(sizeof(fullmag_fdm_mtj_tunnel_barrier_desc_v1) == 248, "fdm tunnel barrier size must be 248");
static_assert(sizeof(fullmag_fdm_mtj_vcma_binding_v1) == 24, "fdm vcma binding size must be 24");
static_assert(sizeof(fullmag_fdm_mtj_oersted_kernel_pair_v1) == 64, "fdm oersted kernel pair size must be 64");
static_assert(sizeof(fullmag_fdm_mtj_transport_stack_desc_v1) == 168, "fdm transport stack size must be 168");
static_assert(sizeof(fullmag_fdm_mtj_circuit_attach_desc_v1) == 240, "fdm circuit attach size must be 240");
static_assert(sizeof(fullmag_fdm_mtj_breakdown_info_v1) == 88, "fdm breakdown info size must be 88");
static_assert(sizeof(fullmag_mtj_vortex_tracker_config_v1) == 88, "vortex tracker config size must be 88");
static_assert(alignof(fullmag_mtj_vortex_tracker_config_v1) == 8, "vortex tracker config align must be 8");
#elif defined(__STDC_VERSION__) && (__STDC_VERSION__ >= 201112L)
_Static_assert(sizeof(fullmag_abi_prefix_v1) == 32, "prefix size must be 32");
_Static_assert(_Alignof(fullmag_abi_prefix_v1) == 8, "prefix align must be 8");
_Static_assert(sizeof(fullmag_mtj_interlayer_exchange_desc_v1) == 88, "iec size must be 88");
_Static_assert(sizeof(fullmag_mtj_exchange_bias_desc_v1) == 120, "eb size must be 120");
_Static_assert(sizeof(fullmag_mtj_interfacial_anisotropy_desc_v1) == 112, "ipma size must be 112");
_Static_assert(sizeof(fullmag_mtj_tunnel_barrier_desc_v1) == 184, "tb size must be 184");
_Static_assert(sizeof(fullmag_mtj_circuit_desc_v1) == 144, "circuit size must be 144");
_Static_assert(sizeof(fullmag_mtj_circuit_stage_state_v1) == 152, "state size must be 152");
_Static_assert(sizeof(fullmag_mtj_electrical_observables_v1) == 128, "obs size must be 128");
_Static_assert(sizeof(fullmag_vortex_core_state_v1) == 80, "vortex core size must be 80");
_Static_assert(sizeof(fullmag_fdm_mtj_iec_desc_v1) == 96, "fdm iec size must be 96");
_Static_assert(sizeof(fullmag_fdm_mtj_eb_desc_v1) == 128, "fdm eb size must be 128");
_Static_assert(sizeof(fullmag_fdm_mtj_ipma_desc_v1) == 120, "fdm ipma size must be 120");
_Static_assert(sizeof(fullmag_mtj_complex64_v1) == 16, "mtj complex64 size must be 16");
_Static_assert(_Alignof(fullmag_mtj_complex64_v1) == 8, "mtj complex64 align must be 8");
_Static_assert(sizeof(fullmag_fdm_mtj_charge_layer_desc_v1) == 88, "fdm charge layer size must be 88");
_Static_assert(sizeof(fullmag_fdm_mtj_tunnel_barrier_desc_v1) == 248, "fdm tunnel barrier size must be 248");
_Static_assert(sizeof(fullmag_fdm_mtj_vcma_binding_v1) == 24, "fdm vcma binding size must be 24");
_Static_assert(sizeof(fullmag_fdm_mtj_oersted_kernel_pair_v1) == 64, "fdm oersted kernel pair size must be 64");
_Static_assert(sizeof(fullmag_fdm_mtj_transport_stack_desc_v1) == 168, "fdm transport stack size must be 168");
_Static_assert(sizeof(fullmag_fdm_mtj_circuit_attach_desc_v1) == 240, "fdm circuit attach size must be 240");
_Static_assert(sizeof(fullmag_fdm_mtj_breakdown_info_v1) == 88, "fdm breakdown info size must be 88");
_Static_assert(sizeof(fullmag_mtj_vortex_tracker_config_v1) == 88, "vortex tracker config size must be 88");
_Static_assert(_Alignof(fullmag_mtj_vortex_tracker_config_v1) == 8, "vortex tracker config align must be 8");
#endif

#endif /* FULLMAG_FDM_MTJ_ABI_V1_H */
