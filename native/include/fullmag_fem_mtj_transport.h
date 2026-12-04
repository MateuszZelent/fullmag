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

FULLMAG_FEM_API int fullmag_fem_mtj_query_tunnel_transport_state_v1(
    fullmag_fem_backend *handle,
    fullmag_fem_mtj_tunnel_transport_state_v1 *out_state);

FULLMAG_FEM_API int fullmag_fem_mtj_copy_tunnel_potential_v1(
    fullmag_fem_backend *handle,
    double *out_potential_v,
    uint64_t potential_len,
    double *out_delta_phi_per_facet,
    uint64_t facet_len);

#ifdef __cplusplus
}
#endif

#endif /* FULLMAG_FEM_MTJ_TRANSPORT_H */
