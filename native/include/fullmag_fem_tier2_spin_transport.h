#ifndef FULLMAG_FEM_TIER2_SPIN_TRANSPORT_H
#define FULLMAG_FEM_TIER2_SPIN_TRANSPORT_H

#include "fullmag_fem.h"
#include "fullmag_fem_mtj_interfaces.h"

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/*
 * Milestone 3.1c Native FEM Tier-2 3D Coupled (Phi, mu_s) Valet-Fert +
 * Broken-H1 Mortar (MixingConductanceSpinInterface + SpinMemoryLossReservoir)
 * & Optional Tunnel Barrier Coupling (2A Sharp Jump / 2B Volumetric Sigma) ABI.
 *
 * Strictly additive C11/C++17 ABI using `fullmag_abi_prefix_v1`.
 */

#define FULLMAG_FEM_TIER2_SPIN_ABI_VERSION UINT32_C(1)

#define FULLMAG_FEM_TIER2_FEAT_BROKEN_H1_MORTAR (UINT64_C(1) << 0)
#define FULLMAG_FEM_TIER2_FEAT_SML_RESERVOIR    (UINT64_C(1) << 1)
#define FULLMAG_FEM_TIER2_FEAT_TUNNEL_BARRIER   (UINT64_C(1) << 2)
#define FULLMAG_FEM_TIER2_FEAT_STRICT_GPU       (UINT64_C(1) << 3)
#define FULLMAG_FEM_TIER2_KNOWN_FEATURES_V1     ((UINT64_C(1) << 4) - UINT64_C(1))

#define FULLMAG_FEM_TIER2_LANE_CPU_DOUBLE       UINT32_C(0)
#define FULLMAG_FEM_TIER2_LANE_GPU_CUDSS_DOUBLE UINT32_C(1)

#define FULLMAG_FEM_TIER2_TUNNEL_NONE           UINT32_C(0)
#define FULLMAG_FEM_TIER2_TUNNEL_BROKEN_H1_2A   UINT32_C(1)
#define FULLMAG_FEM_TIER2_TUNNEL_VOLUMETRIC_2B  UINT32_C(2)

#define FULLMAG_FEM_TIER2_TUNNEL_SPIN_INSULATING UINT32_C(0)
#define FULLMAG_FEM_TIER2_TUNNEL_SPIN_POLARIZED  UINT32_C(1)

typedef struct FULLMAG_MTJ_ALIGN8 fullmag_fem_tier2_element_material_v1 {
    double sigma_spm;
    double sigma_parallel_spm;
    double sigma_perpendicular_spm;
    double sigma_ahe_spm;
    double sigma_s_spm;
    double polarization_p;
    double theta_sh;
    double inv_2_lambda_sf_sq;
    double inv_2_lambda_j_sq;
    double inv_2_lambda_phi_sq;
    double ms_apm;
    uint32_t is_magnetic;
    uint32_t is_torque_target;
} fullmag_fem_tier2_element_material_v1; /* SIZE = 96 */

#define FULLMAG_FEM_TIER2_ELEMENT_MATERIAL_V1_SIZE UINT32_C(96)

typedef struct FULLMAG_MTJ_ALIGN8 fullmag_fem_tier2_mixing_interface_desc_v1 {
    fullmag_abi_prefix_v1 prefix;
    uint32_t facet_count;
    uint32_t has_sml_reservoir;
    uint32_t is_torque_target_f;
    uint32_t reserved1;
    const uint32_t *minus_facet_nodes;
    const uint32_t *plus_facet_nodes;
    double normal_n_to_f[3];
    double g_up_spm2;
    double g_down_spm2;
    double g_r_spm2;
    double g_i_spm2;
    double sml_g_n_spm2;
    double sml_g_f_spm2;
    double sml_g_lattice_spm2;
} fullmag_fem_tier2_mixing_interface_desc_v1; /* MIN_SIZE_V1 = 144 */

#define FULLMAG_FEM_TIER2_MIXING_INTERFACE_DESC_V1_MIN_SIZE_V1 UINT32_C(144)

typedef struct FULLMAG_MTJ_ALIGN8 fullmag_fem_tier2_tunnel_coupling_desc_v1 {
    fullmag_abi_prefix_v1 prefix;
    uint32_t mode;
    uint32_t facet_count;
    uint32_t barrier_element_count;
    uint32_t spin_coupling_mode;
    const uint32_t *minus_facet_nodes;
    const uint32_t *plus_facet_nodes;
    const uint32_t *barrier_element_indices;
    const uint32_t *barrier_element_to_facet;
    double g_p_spm2;
    double g_ap_spm2;
    double barrier_thickness_m;
    double polarization_t;
} fullmag_fem_tier2_tunnel_coupling_desc_v1; /* MIN_SIZE_V1 = 112 */

#define FULLMAG_FEM_TIER2_TUNNEL_COUPLING_DESC_V1_MIN_SIZE_V1 UINT32_C(112)

typedef struct FULLMAG_MTJ_ALIGN8 fullmag_fem_tier2_spin_config_v1 {
    fullmag_abi_prefix_v1 prefix;
    uint32_t execution_lane;
    uint32_t element_count;
    uint32_t mixing_interface_count;
    uint32_t charge_dirichlet_node_count;
    uint32_t spin_dirichlet_node_count;
    uint32_t apply_torque_in_rk;
    const fullmag_fem_tier2_element_material_v1 *element_materials;
    const fullmag_fem_tier2_mixing_interface_desc_v1 *mixing_interfaces;
    const fullmag_fem_tier2_tunnel_coupling_desc_v1 *tunnel_coupling;
    const uint32_t *charge_dirichlet_nodes;
    const double *charge_dirichlet_values_v;
    const uint32_t *spin_dirichlet_nodes;
    const double *spin_dirichlet_values_v;
    double gamma_e_rad_per_s_t;
    double linear_rel_tol;
    uint32_t linear_max_iters;
    uint32_t reserved_pad;
} fullmag_fem_tier2_spin_config_v1; /* MIN_SIZE_V1 = 136 */

#define FULLMAG_FEM_TIER2_SPIN_CONFIG_V1_MIN_SIZE_V1 UINT32_C(136)

typedef struct FULLMAG_MTJ_ALIGN8 fullmag_fem_tier2_interface_obs_v1 {
    double charge_current_a;
    double incoming_longitudinal_a[3];
    double backflow_longitudinal_a[3];
    double absorbed_transverse_a[3];
    double normal_to_reservoir_a[3];
    double ferromagnet_to_reservoir_a[3];
    double reservoir_to_lattice_a[3];
    double from_side_outgoing_a[3];
    double to_side_transmitted_a[3];
    double sml_surface_power_w;
    double flux_balance_abs_error_a;
    double onsager_matrix_asymmetry;
} fullmag_fem_tier2_interface_obs_v1; /* SIZE = 224 */

#define FULLMAG_FEM_TIER2_INTERFACE_OBS_V1_SIZE UINT32_C(224)

typedef struct FULLMAG_MTJ_ALIGN8 fullmag_fem_tier2_spin_state_v1 {
    fullmag_abi_prefix_v1 prefix;
    uint32_t enabled;
    uint32_t last_converged;
    uint32_t last_linear_iterations;
    uint32_t resolved_on_gpu;
    uint64_t solve_count;
    double relative_residual;
    double max_onsager_asymmetry;
    double total_charge_current_a;
    double max_torque_per_s;
    double torque_balance_rel_error;
    char resolved_solver[96];
} fullmag_fem_tier2_spin_state_v1; /* MIN_SIZE_V1 = 192 */

#define FULLMAG_FEM_TIER2_SPIN_STATE_V1_MIN_SIZE_V1 UINT32_C(192)

#if defined(__cplusplus)
static_assert(sizeof(fullmag_fem_tier2_element_material_v1) == 96,
              "fullmag_fem_tier2_element_material_v1 ABI size must stay 96 bytes");
static_assert(sizeof(fullmag_fem_tier2_mixing_interface_desc_v1) == 144,
              "fullmag_fem_tier2_mixing_interface_desc_v1 ABI size must stay 144 bytes");
static_assert(sizeof(fullmag_fem_tier2_tunnel_coupling_desc_v1) == 112,
              "fullmag_fem_tier2_tunnel_coupling_desc_v1 ABI size must stay 112 bytes");
static_assert(sizeof(fullmag_fem_tier2_spin_config_v1) == 136,
              "fullmag_fem_tier2_spin_config_v1 ABI size must stay 136 bytes");
static_assert(sizeof(fullmag_fem_tier2_interface_obs_v1) == 224,
              "fullmag_fem_tier2_interface_obs_v1 ABI size must stay 224 bytes");
static_assert(sizeof(fullmag_fem_tier2_spin_state_v1) == 192,
              "fullmag_fem_tier2_spin_state_v1 ABI size must stay 192 bytes");
#endif

FULLMAG_FEM_API int fullmag_fem_tier2_configure_spin_transport_v1(
    fullmag_fem_backend *handle,
    const fullmag_fem_tier2_spin_config_v1 *config);

FULLMAG_FEM_API int fullmag_fem_tier2_evaluate_spin_transport_v1(
    fullmag_fem_backend *handle,
    double evaluation_time_s,
    fullmag_fem_tier2_spin_state_v1 *out_state,
    fullmag_fem_tier2_interface_obs_v1 *out_interface_obs,
    uint32_t interface_obs_cap);

FULLMAG_FEM_API int fullmag_fem_tier2_query_spin_transport_state_v1(
    fullmag_fem_backend *handle,
    fullmag_fem_tier2_spin_state_v1 *out_state,
    fullmag_fem_tier2_interface_obs_v1 *out_interface_obs,
    uint32_t interface_obs_cap);

FULLMAG_FEM_API int fullmag_fem_tier2_copy_fields_v1(
    fullmag_fem_backend *handle,
    double *out_potential_v,
    uint64_t potential_len,
    double *out_mu_s_xyz,
    uint64_t mu_s_len,
    double *out_torque_xyz,
    uint64_t torque_len);

#ifdef __cplusplus
}
#endif

#endif /* FULLMAG_FEM_TIER2_SPIN_TRANSPORT_H */
