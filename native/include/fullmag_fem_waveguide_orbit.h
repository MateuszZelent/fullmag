#ifndef FULLMAG_FEM_WAVEGUIDE_ORBIT_H
#define FULLMAG_FEM_WAVEGUIDE_ORBIT_H

#include "fullmag_fem.h"

#ifdef __cplusplus
extern "C" {
#endif

#define FULLMAG_FEM_WAVEGUIDE_ORBIT_ABI_V1 1

typedef struct fullmag_fem_waveguide_orbit_request_v1 {
    uint32_t abi_version;
    uint32_t struct_size;
    uint32_t harmonics;
    uint32_t phase_samples;
    uint32_t validation_samples;
    uint32_t seed_phase_count;
    uint64_t node_count;
    uint64_t triangle_count;
    uint64_t outer_dirichlet_edge_count;
    const double *nodes_uv_m;
    const uint32_t *triangle_nodes;
    const uint8_t *magnetic_element_mask;
    const uint32_t *outer_dirichlet_edges;
    const double *saturation_magnetization_a_per_m_by_element;
    const double *exchange_a_j_per_m_by_element;
    const double *uniaxial_k1_j_per_m3_by_element;
    const double *uniaxial_axis_xyz_by_element;
    double frame_e_u_xyz[3];
    double frame_e_v_xyz[3];
    double frame_axis_xyz[3];
    double bias_field_a_per_m_xyz[3];
    double wave_number_rad_per_m;
    double gamma0_m_per_a_s;
    int32_t demag_enabled;
    const double *reference_m_xyz;
    uint64_t reference_len;
    const double *seed_m_xyz;
    uint64_t seed_len;
    double frequency_seed_rad_s;
    double action_target_j_s_per_m;
    double llg_residual_rtol;
    fullmag_fem_interrupt_poll_fn interrupt_poll;
    void *interrupt_user_data;
} fullmag_fem_waveguide_orbit_request_v1;

typedef struct fullmag_fem_waveguide_orbit_certificate_v1 {
    uint32_t abi_version;
    uint32_t struct_size;
    uint32_t harmonics;
    uint32_t phase_samples;
    uint32_t validation_samples;
    uint32_t output_phase_count;
    double angular_frequency_rad_s;
    double action_j_s_per_m;
    double relative_llg_residual;
    double projected_residual;
    double unfolding_parameter;
} fullmag_fem_waveguide_orbit_certificate_v1;

/*
 * Solve a conservative periodic wave on a native FEM CPU P1 cross section.
 *
 * The request borrows all input arrays for the duration of this call. Triangles
 * have three node indices, edges have two. Material arrays have one row per
 * triangle. The optional K1 axis array has three global components per row.
 * The frame has orthonormal right-handed axes (u, v, propagation direction).
 * Demagnetization solves a finite-air Dirichlet problem on the declared outer
 * edges. The signed wave number is the projection onto the propagation axis.
 *
 * Reference/output use dense nodal global xyz, and the seed/output are
 * phase-major. Reference and seed vectors at inactive nodes are zero.
 * out_m_len equals seed_len. The action is per longitudinal metre. A zero
 * action target uses the Fourier-projected seed action. Zero quadrature counts
 * select the native default for the corresponding grid.
 *
 * Success writes the certificate and all certified orbit samples. Errors and
 * cancellation leave both output buffers untouched and report a reason in the
 * caller-provided error buffer when available.
 */
FULLMAG_FEM_API int fullmag_fem_solve_waveguide_orbit_v1(
    const fullmag_fem_waveguide_orbit_request_v1 *request,
    double *out_m_xyz,
    uint64_t out_m_len,
    fullmag_fem_waveguide_orbit_certificate_v1 *certificate,
    char *error_message,
    uint64_t error_capacity
);

#ifdef __cplusplus
}
#endif

#endif
