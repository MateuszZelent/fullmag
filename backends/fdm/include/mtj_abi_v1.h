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
#define FULLMAG_MTJ_ALIGN8 alignas(8)
#define FULLMAG_MTJ_ALIGN8_FIELD
#else
#define FULLMAG_MTJ_ALIGN8
#define FULLMAG_MTJ_ALIGN8_FIELD _Alignas(8)
#endif

#define FULLMAG_MTJ_ABI_V1 UINT32_C(1)
#define FULLMAG_FDM_MTJ_ABI_V1 UINT32_C(1)
#define FULLMAG_MTJ_STRUCT_VERSION_V1 UINT32_C(1)

enum {
    FULLMAG_MTJ_POINTER_SPACE_HOST_READ_ONLY = 0,
    FULLMAG_MTJ_POINTER_SPACE_DEVICE_READ_ONLY = 1,
};

enum {
    FULLMAG_MTJ_AF_MODEL_STATIC_UNIDIRECTIONAL = 0,
    FULLMAG_MTJ_AF_MODEL_MAURI_DOMAIN_WALL = 1,
    FULLMAG_MTJ_AF_MODEL_GRANULAR_THERMAL_AF = 2,
};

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
#endif

#endif /* FULLMAG_FDM_MTJ_ABI_V1_H */
