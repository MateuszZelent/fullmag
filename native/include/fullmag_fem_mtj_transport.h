#ifndef FULLMAG_FEM_MTJ_TRANSPORT_H
#define FULLMAG_FEM_MTJ_TRANSPORT_H

#include "fullmag_fem.h"
#include "fullmag_fem_mtj_interfaces.h"

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/*
 * Milestone 2.2a Native FEM MTJ Broken-H1 Robin Steady Charge Transport ABI.
 *
 * Strictly additive C ABI using the frozen 32-byte `fullmag_abi_prefix_v1`
 * header per §5 of docs/specs/mtj-dynamics-runtime-contract-v1.md.
 */

#define FULLMAG_MTJ_BARRIER_BROKEN_H1_ROBIN UINT32_C(0)
#define FULLMAG_MTJ_BARRIER_VOLUMETRIC_SIGMA UINT32_C(1)

#define FULLMAG_MTJ_REFRESH_PER_RK_STAGE UINT32_C(0)
#define FULLMAG_MTJ_REFRESH_UNIT_BIAS_LINEAR UINT32_C(1)
#define FULLMAG_MTJ_REFRESH_MAG_THRESHOLD UINT32_C(2)

#define FULLMAG_MTJ_BREAKDOWN_ABORT_STAGE UINT32_C(0)
#define FULLMAG_MTJ_BREAKDOWN_WARN_AND_RECORD UINT32_C(1)

typedef struct FULLMAG_MTJ_ALIGN8 fullmag_mtj_tunnel_barrier_desc_v1 {
    fullmag_abi_prefix_v1 prefix;
    uint32_t barrier_formulation;   /* 0=broken_h1_robin (2A), 1=volumetric_effective_sigma (2B) */
    uint32_t refresh_mode;          /* 0=per_rk_stage, 1=unit_bias_linear, 2=mag_threshold */
    uint32_t reaction_on_reference; /* 0 or 1 */
    uint32_t breakdown_policy;      /* 0=abort_stage, 1=warn_and_record */
    double g_p_s_per_m2;
    double g_ap_s_per_m2;
    double v_half_v;                /* <= 0.0 disables Lorentzian roll-off */
    double bdr_c1_p_per_v;
    double bdr_c2_p_per_v2;
    double bdr_c1_ap_per_v;
    double bdr_c2_ap_per_v2;
    double torkance_dl_a1;
    double torkance_dl_a2;
    double torkance_fl_b0;
    double torkance_fl_b1;
    double torkance_fl_b2;
    double v_breakdown_v;
    double refresh_epsilon_m;
    double stack_normal_unit[3];    /* minus -> plus stack unit normal */
} fullmag_mtj_tunnel_barrier_desc_v1; /* MIN_SIZE_V1 = 184 */

#define FULLMAG_MTJ_TUNNEL_BARRIER_DESC_V1_MIN_SIZE_V1 UINT32_C(184)

typedef struct FULLMAG_MTJ_ALIGN8 fullmag_fem_tunnel_robin_problem_v1 {
    fullmag_abi_prefix_v1 prefix;
    const fullmag_fem_mesh_desc *mesh;
    const double *element_sigma_spm;
    uint64_t element_count;
    const double *node_m_xyz;
    uint64_t node_count;
    const uint32_t *minus_facet_nodes;
    const uint32_t *plus_facet_nodes;
    uint64_t facet_count;
    const fullmag_mtj_tunnel_barrier_desc_v1 *barrier;
    const uint32_t *minus_terminal_nodes;
    uint64_t minus_terminal_node_count;
    double minus_terminal_potential_v;
    const uint32_t *plus_terminal_nodes;
    uint64_t plus_terminal_node_count;
    double plus_terminal_potential_v;
    double linear_rel_tol;
    uint32_t linear_max_iters;
    uint32_t newton_max_iters;
    double newton_rel_tol;
} fullmag_fem_tunnel_robin_problem_v1; /* MIN_SIZE_V1 = 176 */

#define FULLMAG_FEM_TUNNEL_ROBIN_PROBLEM_V1_MIN_SIZE_V1 UINT32_C(176)

typedef struct FULLMAG_MTJ_ALIGN8 fullmag_fem_tunnel_robin_result_v1 {
    fullmag_abi_prefix_v1 prefix;
    double *potential_out;
    double current_a;
    double mean_delta_phi_v;
    double max_abs_delta_phi_v;
    double resistance_ohm;
    double terminal_current_a;
    double flux_balance_rel_error;
    double final_residual_norm;
    uint32_t newton_iterations;
    uint32_t linear_iterations_total;
    uint32_t converged;
    uint32_t reserved0;
    char resolved_solver[64];
} fullmag_fem_tunnel_robin_result_v1; /* MIN_SIZE_V1 = 176 */

#define FULLMAG_FEM_TUNNEL_ROBIN_RESULT_V1_MIN_SIZE_V1 UINT32_C(176)

#if defined(__cplusplus)
static_assert(sizeof(fullmag_mtj_tunnel_barrier_desc_v1) == 184,
              "fullmag_mtj_tunnel_barrier_desc_v1 ABI size must stay 184 bytes");
static_assert(sizeof(fullmag_fem_tunnel_robin_problem_v1) == 176,
              "fullmag_fem_tunnel_robin_problem_v1 ABI size must stay 176 bytes");
static_assert(sizeof(fullmag_fem_tunnel_robin_result_v1) == 176,
              "fullmag_fem_tunnel_robin_result_v1 ABI size must stay 176 bytes");
#endif

FULLMAG_FEM_API int fullmag_fem_mtj_tunnel_robin_solve_cpu_v1(
    const fullmag_fem_tunnel_robin_problem_v1 *problem,
    fullmag_fem_tunnel_robin_result_v1 *result,
    char *error,
    size_t error_len);

/*
 * Milestone 3.1b Additive Fiorentini Formulation 2B Volumetric Effective-Sigma Descriptor.
 */
typedef struct FULLMAG_MTJ_ALIGN8 fullmag_fem_mtj_volumetric_barrier_desc_v1 {
    fullmag_abi_prefix_v1 prefix;
    double barrier_thickness_m;
    uint64_t barrier_element_count;
    const uint32_t *barrier_element_indices;
    const uint32_t *barrier_element_facet_indices;
} fullmag_fem_mtj_volumetric_barrier_desc_v1; /* MIN_SIZE_V1 = 64 */

#define FULLMAG_FEM_MTJ_VOLUMETRIC_BARRIER_DESC_V1_MIN_SIZE_V1 UINT32_C(64)

#if defined(__cplusplus)
static_assert(sizeof(fullmag_fem_mtj_volumetric_barrier_desc_v1) == 64,
              "fullmag_fem_mtj_volumetric_barrier_desc_v1 ABI size must stay 64 bytes");
#endif

FULLMAG_FEM_API int fullmag_fem_mtj_tunnel_robin_solve_cpu_v2(
    const fullmag_fem_tunnel_robin_problem_v1 *problem,
    const fullmag_fem_mtj_volumetric_barrier_desc_v1 *volumetric,
    fullmag_fem_tunnel_robin_result_v1 *result,
    char *error,
    size_t error_len);

/*
 * Milestone 2.2c Persistent FEM CPU Coupled Tunnel-Transport + Interface-STT ABI.
 */
typedef struct FULLMAG_MTJ_ALIGN8 fullmag_fem_mtj_tunnel_transport_config_v1 {
    fullmag_abi_prefix_v1 prefix;
    const double *element_sigma_spm;
    uint64_t element_count;
    const uint32_t *minus_facet_nodes;
    const uint32_t *plus_facet_nodes;
    uint64_t facet_count;
    const fullmag_mtj_tunnel_barrier_desc_v1 *barrier;
    const uint32_t *minus_terminal_nodes;
    uint64_t minus_terminal_node_count;
    double minus_terminal_potential_v;
    const uint32_t *plus_terminal_nodes;
    uint64_t plus_terminal_node_count;
    double plus_terminal_potential_v;
    double linear_rel_tol;
    uint32_t linear_max_iters;
    uint32_t newton_max_iters;
    double newton_rel_tol;
    uint32_t enable_interface_stt;
    uint32_t bind_vcma_voltage_view;
    uint32_t refresh_effective_fields;
    uint32_t reserved0;
} fullmag_fem_mtj_tunnel_transport_config_v1; /* MIN_SIZE_V1 = 168 */

#define FULLMAG_FEM_MTJ_TUNNEL_TRANSPORT_CONFIG_V1_MIN_SIZE_V1 UINT32_C(168)

typedef struct FULLMAG_MTJ_ALIGN8 fullmag_fem_mtj_tunnel_transport_state_v1 {
    fullmag_abi_prefix_v1 prefix;
    uint32_t enabled;
    uint32_t interface_stt_enabled;
    uint32_t vcma_bound;
    uint32_t breakdown_triggered;
    uint32_t last_converged;
    uint32_t last_newton_iterations;
    uint32_t last_linear_iterations;
    uint32_t reserved0;
    uint64_t solve_count;
    uint64_t cache_hit_count;
    uint64_t breakdown_warning_count;
    uint64_t voltage_view_revision;
    double current_a;
    double terminal_current_a;
    double mean_delta_phi_v;
    double max_abs_delta_phi_v;
    double resistance_ohm;
    double breakdown_ratio;
    double flux_balance_rel_error;
    double max_stt_torque_per_s;
    char resolved_solver[64];
} fullmag_fem_mtj_tunnel_transport_state_v1; /* MIN_SIZE_V1 = 224 */

#define FULLMAG_FEM_MTJ_TUNNEL_TRANSPORT_STATE_V1_MIN_SIZE_V1 UINT32_C(224)

#if defined(__cplusplus)
static_assert(sizeof(fullmag_fem_mtj_tunnel_transport_config_v1) == 168,
              "fullmag_fem_mtj_tunnel_transport_config_v1 ABI size must stay 168 bytes");
static_assert(sizeof(fullmag_fem_mtj_tunnel_transport_state_v1) == 224,
              "fullmag_fem_mtj_tunnel_transport_state_v1 ABI size must stay 224 bytes");
#endif

FULLMAG_FEM_API int fullmag_fem_mtj_configure_tunnel_transport_v1(
    fullmag_fem_backend *handle,
    const fullmag_fem_mtj_tunnel_transport_config_v1 *config);

FULLMAG_FEM_API int fullmag_fem_mtj_configure_tunnel_transport_v2(
    fullmag_fem_backend *handle,
    const fullmag_fem_mtj_tunnel_transport_config_v1 *config,
    const fullmag_fem_mtj_volumetric_barrier_desc_v1 *volumetric);

FULLMAG_FEM_API int fullmag_fem_mtj_query_tunnel_transport_state_v1(
    fullmag_fem_backend *handle,
    fullmag_fem_mtj_tunnel_transport_state_v1 *out_state);

FULLMAG_FEM_API int fullmag_fem_mtj_copy_tunnel_potential_v1(
    fullmag_fem_backend *handle,
    double *out_potential_v,
    uint64_t potential_len,
    double *out_delta_phi_per_facet,
    uint64_t facet_len);

/*
 * Milestone 2.2d-1 ExternalCircuit DAE, dynamic multi-source Oersted, and
 * electrical/spin-diode observables ABI.
 *
 * Uses the exact §5.1 frozen records from docs/specs/mtj-dynamics-runtime-contract-v1.md
 * plus additive FEM circuit/Oersted configuration descriptor.
 */
#ifndef FULLMAG_MTJ_CIRCUIT_ENUMS_V1_DEFINED
#define FULLMAG_MTJ_CIRCUIT_ENUMS_V1_DEFINED
#define FULLMAG_MTJ_CIRCUIT_FOUR_TERMINAL UINT32_C(0)
#define FULLMAG_MTJ_CIRCUIT_TWO_TERMINAL_WITH_FL UINT32_C(1)
#define FULLMAG_MTJ_CIRCUIT_SERIES_RECTENNA UINT32_C(2)

#define FULLMAG_MTJ_DC_SOURCE_NONE UINT32_C(0)
#define FULLMAG_MTJ_DC_SOURCE_CURRENT UINT32_C(1)
#define FULLMAG_MTJ_DC_SOURCE_VOLTAGE UINT32_C(2)

#define FULLMAG_MTJ_OERSTED_LEAD_CLOSURE_NONE UINT32_C(0)
#define FULLMAG_MTJ_OERSTED_LEAD_CLOSURE_SEMI_INFINITE_Z UINT32_C(1)
#endif

#ifndef FULLMAG_MTJ_CIRCUIT_RECORDS_V1_DEFINED
#define FULLMAG_MTJ_CIRCUIT_RECORDS_V1_DEFINED
typedef struct FULLMAG_MTJ_ALIGN8 fullmag_mtj_circuit_desc_v1 {
    fullmag_abi_prefix_v1 prefix;
    uint32_t topology;
    uint32_t dc_source_kind;
    uint32_t rf_enabled;
    uint32_t has_r_load;
    double z0_ohm;
    double r_series_ohm;
    double r_shunt_ohm;
    double c_pad_f;
    double l_field_line_h;
    double bias_tee_c_f;
    double bias_tee_l_h;
    double r_load_ohm;
    double dc_bias_si;
    double rf_v_th_peak_v;
    double rf_frequency_hz;
    double rf_phase_rad;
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
#endif

#define FULLMAG_MTJ_CIRCUIT_DESC_V1_MIN_SIZE_V1 UINT32_C(144)
#define FULLMAG_MTJ_CIRCUIT_STAGE_STATE_V1_MIN_SIZE_V1 UINT32_C(152)
#define FULLMAG_MTJ_ELECTRICAL_OBSERVABLES_V1_MIN_SIZE_V1 UINT32_C(128)

typedef struct FULLMAG_MTJ_ALIGN8 fullmag_fem_mtj_circuit_config_v1 {
    fullmag_abi_prefix_v1 prefix;
    fullmag_mtj_circuit_desc_v1 base;
    uint32_t ideal_bias_tee;
    uint32_t lockin_enabled;
    uint32_t newton_max_iters;
    uint32_t oersted_enabled;
    uint32_t oersted_lead_closure;
    uint32_t refresh_effective_fields;
    double newton_tol_v;
    double lockin_window_start_s;
    double lockin_window_end_s;
    double fl_ext_current_a;
    double v_dc_baseline_v;
    const double *dc_envelope_program;
    uint64_t dc_envelope_program_len;
    const double *fl_ext_program;
    uint64_t fl_ext_program_len;
    const double *field_line_h_basis_xyz;
    uint64_t field_line_h_basis_len;
} fullmag_fem_mtj_circuit_config_v1; /* MIN_SIZE_V1 = 288 */

#define FULLMAG_FEM_MTJ_CIRCUIT_CONFIG_V1_MIN_SIZE_V1 UINT32_C(288)

#if defined(__cplusplus)
static_assert(sizeof(fullmag_mtj_circuit_desc_v1) == 144,
              "fullmag_mtj_circuit_desc_v1 ABI size must stay 144 bytes");
static_assert(sizeof(fullmag_mtj_circuit_stage_state_v1) == 152,
              "fullmag_mtj_circuit_stage_state_v1 ABI size must stay 152 bytes");
static_assert(sizeof(fullmag_mtj_electrical_observables_v1) == 128,
              "fullmag_mtj_electrical_observables_v1 ABI size must stay 128 bytes");
static_assert(sizeof(fullmag_fem_mtj_circuit_config_v1) == 288,
              "fullmag_fem_mtj_circuit_config_v1 ABI size must stay 288 bytes");
#endif

FULLMAG_FEM_API int fullmag_fem_mtj_configure_circuit_v1(
    fullmag_fem_backend *handle,
    const fullmag_fem_mtj_circuit_config_v1 *config);

FULLMAG_FEM_API int fullmag_fem_mtj_query_electrical_observables_v1(
    fullmag_fem_backend *handle,
    fullmag_mtj_circuit_stage_state_v1 *out_stage_state,
    fullmag_mtj_electrical_observables_v1 *out_observables,
    double *out_r_p_ref_ohm);

#ifdef __cplusplus
}
#endif

#endif /* FULLMAG_FEM_MTJ_TRANSPORT_H */
