/*
 * mtj_tier2_abi_v1.h — Binary-stable C11/C++17 ABI v1 records for Fullmag
 * variable-dz multilayer FDM Tier-2 3D coupled (Phi, mu_s) Valet-Fert
 * + MixingConductance + SML + Broken-H1 Robin tunnel barrier spin transport.
 */

#ifndef FULLMAG_FDM_MTJ_TIER2_ABI_V1_H
#define FULLMAG_FDM_MTJ_TIER2_ABI_V1_H

#include <stddef.h>
#include <stdint.h>
#include "mtj_abi_v1.h"

#ifdef __cplusplus
extern "C" {
#endif

#define FULLMAG_FDM_MTJ_TIER2_ABI_V1 UINT32_C(1)
#define FULLMAG_FDM_TIER2_FEAT_VALET_FERT (UINT64_C(1) << 10)
#define FULLMAG_FDM_TIER2_KNOWN_FEATURES_V1 \
    (FULLMAG_MTJ_KNOWN_FEATURES_V1 | FULLMAG_FDM_TIER2_FEAT_VALET_FERT)

enum {
    FULLMAG_FDM_TIER2_TUNNEL_SPIN_INSULATING = 0,
    FULLMAG_FDM_TIER2_TUNNEL_SPIN_POLARIZED = 1,
};

typedef struct FULLMAG_MTJ_ALIGN8 fullmag_fdm_tier2_cell_material_v1 {
    FULLMAG_MTJ_ALIGN8_FIELD double sigma_spm;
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
} fullmag_fdm_tier2_cell_material_v1; /* 96 bytes */

typedef struct FULLMAG_MTJ_ALIGN8 fullmag_fdm_tier2_layer_desc_v1 {
    FULLMAG_MTJ_ALIGN8_FIELD uint32_t nx;
    uint32_t ny;
    uint32_t nz;
    uint32_t magnetic_layer_index; /* UINT32_MAX when non-magnetic */
    double dx_m;
    double dy_m;
    double dz_m;
    double origin_z_m;
    uint64_t cell_count; /* must equal (uint64_t)nx * ny * nz */
    const uint8_t *active_mask;
    const fullmag_fdm_tier2_cell_material_v1 *cell_materials;
} fullmag_fdm_tier2_layer_desc_v1; /* 72 bytes */

typedef struct FULLMAG_MTJ_ALIGN8 fullmag_fdm_tier2_transparent_iface_desc_v1 {
    FULLMAG_MTJ_ALIGN8_FIELD uint32_t minus_layer_index;
    uint32_t plus_layer_index;
    uint32_t axis;
    uint32_t pair_count;
    const uint32_t *minus_cell_ids;
    const uint32_t *plus_cell_ids;
    const double *face_areas_m2;
} fullmag_fdm_tier2_transparent_iface_desc_v1; /* 40 bytes */

typedef struct FULLMAG_MTJ_ALIGN8 fullmag_fdm_tier2_mixing_iface_desc_v1 {
    FULLMAG_MTJ_ALIGN8_FIELD uint32_t normal_layer_index;
    uint32_t ferromagnet_layer_index;
    uint32_t pair_count;
    uint32_t has_sml_reservoir;
    uint32_t is_torque_target_f;
    uint32_t reserved0;
    double normal_n_to_f[3];
    double g_up_spm2;
    double g_down_spm2;
    double g_r_spm2;
    double g_i_spm2;
    double sml_g_n_spm2;
    double sml_g_f_spm2;
    double sml_g_lattice_spm2;
    const uint32_t *normal_cell_ids;
    const uint32_t *ferromagnet_cell_ids;
    const double *face_areas_m2;
} fullmag_fdm_tier2_mixing_iface_desc_v1; /* 128 bytes */

typedef struct FULLMAG_MTJ_ALIGN8 fullmag_fdm_tier2_tunnel_iface_desc_v1 {
    FULLMAG_MTJ_ALIGN8_FIELD uint32_t minus_layer_index;
    uint32_t plus_layer_index;
    uint32_t pair_count;
    uint32_t spin_coupling_mode; /* FULLMAG_FDM_TIER2_TUNNEL_SPIN_* */
    double g_p_spm2;
    double g_ap_spm2;
    double polarization_t;
    const uint32_t *minus_cell_ids;
    const uint32_t *plus_cell_ids;
    const double *face_areas_m2;
} fullmag_fdm_tier2_tunnel_iface_desc_v1; /* 64 bytes */

typedef struct FULLMAG_MTJ_ALIGN8 fullmag_fdm_tier2_charge_dirichlet_face_v1 {
    FULLMAG_MTJ_ALIGN8_FIELD uint32_t layer_index;
    uint32_t cell_id;
    uint32_t axis;
    uint32_t positive_face;
    double face_area_m2;
    double half_thickness_m;
    double potential_v;
} fullmag_fdm_tier2_charge_dirichlet_face_v1; /* 40 bytes */

typedef struct FULLMAG_MTJ_ALIGN8 fullmag_fdm_tier2_spin_dirichlet_face_v1 {
    FULLMAG_MTJ_ALIGN8_FIELD uint32_t layer_index;
    uint32_t cell_id;
    uint32_t axis;
    uint32_t positive_face;
    double face_area_m2;
    double half_thickness_m;
    double spin_potential_v[3];
} fullmag_fdm_tier2_spin_dirichlet_face_v1; /* 56 bytes */

typedef struct FULLMAG_MTJ_ALIGN8 fullmag_fdm_tier2_transport_desc_v1 {
    fullmag_abi_prefix_v1 prefix;
    uint32_t layer_count;
    uint32_t transparent_iface_count;
    uint32_t mixing_iface_count;
    uint32_t tunnel_iface_count;
    uint32_t charge_dirichlet_count;
    uint32_t spin_dirichlet_count;
    uint32_t apply_torque_in_rk;
    uint32_t linear_max_iters;
    double gamma_e_rad_per_s_t;
    double linear_rel_tol;
    const fullmag_fdm_tier2_layer_desc_v1 *layers;
    const fullmag_fdm_tier2_transparent_iface_desc_v1 *transparent_ifaces;
    const fullmag_fdm_tier2_mixing_iface_desc_v1 *mixing_ifaces;
    const fullmag_fdm_tier2_tunnel_iface_desc_v1 *tunnel_ifaces;
    const fullmag_fdm_tier2_charge_dirichlet_face_v1 *charge_dirichlet_faces;
    const fullmag_fdm_tier2_spin_dirichlet_face_v1 *spin_dirichlet_faces;
    const double *envelope_program;
    uint64_t envelope_program_len;
    uint64_t reserved0;
} fullmag_fdm_tier2_transport_desc_v1; /* 152 bytes */

typedef struct FULLMAG_MTJ_ALIGN8 fullmag_fdm_tier2_interface_obs_v1 {
    FULLMAG_MTJ_ALIGN8_FIELD double charge_current_a;
    double incoming_longitudinal_a[3];
    double backflow_longitudinal_a[3];
    double absorbed_transverse_a[3];
    double normal_to_reservoir_a[3];
    double ferromagnet_to_reservoir_a[3];
    double reservoir_to_lattice_a[3];
    double from_side_outgoing_a[3];
    double to_side_transmitted_a[3];
    double sml_surface_power_w;
    double onsager_matrix_asymmetry;
    double flux_balance_abs_error_a;
} fullmag_fdm_tier2_interface_obs_v1; /* 224 bytes */

typedef struct FULLMAG_MTJ_ALIGN8 fullmag_fdm_tier2_telemetry_v1 {
    fullmag_abi_prefix_v1 prefix;
    uint64_t solve_count;
    uint64_t warm_step_h2d_bytes;
    uint64_t warm_step_d2h_bytes;
    uint64_t linear_iterations;
    double relative_residual;
    double max_onsager_asymmetry;
    double max_sml_flux_balance_err_a;
    double total_sml_power_w;
    double total_charge_current_a;
    double max_torque_per_s;
    double torque_balance_rel_error;
} fullmag_fdm_tier2_telemetry_v1; /* 120 bytes */

#ifdef __cplusplus
static_assert(sizeof(fullmag_fdm_tier2_cell_material_v1) == 96, "tier2 cell material size");
static_assert(alignof(fullmag_fdm_tier2_cell_material_v1) == 8, "tier2 cell material align");
static_assert(sizeof(fullmag_fdm_tier2_layer_desc_v1) == 72, "tier2 layer desc size");
static_assert(alignof(fullmag_fdm_tier2_layer_desc_v1) == 8, "tier2 layer desc align");
static_assert(sizeof(fullmag_fdm_tier2_transparent_iface_desc_v1) == 40, "tier2 transparent size");
static_assert(sizeof(fullmag_fdm_tier2_mixing_iface_desc_v1) == 128, "tier2 mixing size");
static_assert(sizeof(fullmag_fdm_tier2_tunnel_iface_desc_v1) == 64, "tier2 tunnel size");
static_assert(sizeof(fullmag_fdm_tier2_charge_dirichlet_face_v1) == 40, "tier2 charge bc size");
static_assert(sizeof(fullmag_fdm_tier2_spin_dirichlet_face_v1) == 56, "tier2 spin bc size");
static_assert(sizeof(fullmag_fdm_tier2_transport_desc_v1) == 152, "tier2 transport desc size");
static_assert(offsetof(fullmag_fdm_tier2_transport_desc_v1, gamma_e_rad_per_s_t) == 64, "gamma_e offset");
static_assert(offsetof(fullmag_fdm_tier2_transport_desc_v1, layers) == 80, "layers offset");
static_assert(offsetof(fullmag_fdm_tier2_transport_desc_v1, envelope_program_len) == 136, "env len offset");
static_assert(sizeof(fullmag_fdm_tier2_interface_obs_v1) == 224, "tier2 iface obs size");
static_assert(sizeof(fullmag_fdm_tier2_telemetry_v1) == 120, "tier2 telemetry size");
static_assert(offsetof(fullmag_fdm_tier2_telemetry_v1, solve_count) == 32, "solve_count offset");
static_assert(offsetof(fullmag_fdm_tier2_telemetry_v1, relative_residual) == 64, "rel_res offset");
#elif defined(__STDC_VERSION__) && (__STDC_VERSION__ >= 201112L)
_Static_assert(sizeof(fullmag_fdm_tier2_cell_material_v1) == 96, "tier2 cell material size");
_Static_assert(_Alignof(fullmag_fdm_tier2_cell_material_v1) == 8, "tier2 cell material align");
_Static_assert(sizeof(fullmag_fdm_tier2_layer_desc_v1) == 72, "tier2 layer desc size");
_Static_assert(_Alignof(fullmag_fdm_tier2_layer_desc_v1) == 8, "tier2 layer desc align");
_Static_assert(sizeof(fullmag_fdm_tier2_transparent_iface_desc_v1) == 40, "tier2 transparent size");
_Static_assert(sizeof(fullmag_fdm_tier2_mixing_iface_desc_v1) == 128, "tier2 mixing size");
_Static_assert(sizeof(fullmag_fdm_tier2_tunnel_iface_desc_v1) == 64, "tier2 tunnel size");
_Static_assert(sizeof(fullmag_fdm_tier2_charge_dirichlet_face_v1) == 40, "tier2 charge bc size");
_Static_assert(sizeof(fullmag_fdm_tier2_spin_dirichlet_face_v1) == 56, "tier2 spin bc size");
_Static_assert(sizeof(fullmag_fdm_tier2_transport_desc_v1) == 152, "tier2 transport desc size");
_Static_assert(offsetof(fullmag_fdm_tier2_transport_desc_v1, gamma_e_rad_per_s_t) == 64, "gamma_e offset");
_Static_assert(offsetof(fullmag_fdm_tier2_transport_desc_v1, layers) == 80, "layers offset");
_Static_assert(offsetof(fullmag_fdm_tier2_transport_desc_v1, envelope_program_len) == 136, "env len offset");
_Static_assert(sizeof(fullmag_fdm_tier2_interface_obs_v1) == 224, "tier2 iface obs size");
_Static_assert(sizeof(fullmag_fdm_tier2_telemetry_v1) == 120, "tier2 telemetry size");
_Static_assert(offsetof(fullmag_fdm_tier2_telemetry_v1, solve_count) == 32, "solve_count offset");
_Static_assert(offsetof(fullmag_fdm_tier2_telemetry_v1, relative_residual) == 64, "rel_res offset");
#endif

#ifdef __cplusplus
}
#endif

#endif /* FULLMAG_FDM_MTJ_TIER2_ABI_V1_H */
