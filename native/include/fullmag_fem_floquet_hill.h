#ifndef FULLMAG_FEM_FLOQUET_HILL_H
#define FULLMAG_FEM_FLOQUET_HILL_H

#include "fullmag_fem.h"

#ifdef __cplusplus
extern "C" {
#endif

#define FULLMAG_FEM_FLOQUET_HILL_ABI_V1 1u

typedef enum fullmag_fem_floquet_hill_orbit_kind_v1 {
    FULLMAG_FEM_FLOQUET_HILL_ORBIT_CONSERVATIVE_2A = 1,
    FULLMAG_FEM_FLOQUET_HILL_ORBIT_DRIVEN_2B = 2,
} fullmag_fem_floquet_hill_orbit_kind_v1;

typedef struct fullmag_fem_floquet_hill_request_v1 {
    uint32_t abi_version;
    uint32_t struct_size;
    uint32_t orbit_kind;
    uint32_t hill_harmonics;
    uint32_t num_exponents;
    uint32_t reserved;
    uint64_t phase_count;
    uint64_t node_count;
    uint64_t active_node_count;
    const double *orbit_m_xyz; /* full dense [phase][node][xyz], dimensionless */
    uint64_t orbit_len;
    double angular_frequency_rad_s;
    double drive_cos_a_per_m_xyz[3];
    double drive_sin_a_per_m_xyz[3];
    double orbit_residual_rtol;
    double hill_residual_rtol;
    double replica_convergence_rtol;
    double replica_shift_rtol;
    double max_outer_harmonic_fraction;
    double goldstone_multiplier_tol;
    fullmag_fem_interrupt_poll_fn interrupt_poll;
    void *interrupt_user_data;
} fullmag_fem_floquet_hill_request_v1;

typedef struct fullmag_fem_floquet_hill_certificate_v1 {
    uint32_t abi_version;
    uint32_t struct_size;
    uint32_t flags;
    uint32_t exponent_count;
    uint32_t operator_phase_count;
    uint32_t hill_harmonics;
    uint32_t refinement_hill_harmonics;
    uint32_t reserved;
    uint64_t active_node_count;
    uint64_t complex_matrix_dimension;
    uint64_t field_sample_count;
    double maximum_unit_norm_error;
    double relative_gilbert_residual;
    double maximum_hill_relative_residual;
    double spectrum_refinement_relative_error;
    double replica_shift_relative_error;
    double maximum_outer_harmonic_fraction;
    /* -1 when no autonomous 2A Goldstone check is applicable. */
    double goldstone_multiplier_distance;
} fullmag_fem_floquet_hill_certificate_v1;

enum {
    FULLMAG_FEM_FLOQUET_HILL_CERT_ORBIT_RESIDUAL_VALID = 1u << 0,
    FULLMAG_FEM_FLOQUET_HILL_CERT_HILL_RESIDUAL_VALID = 1u << 1,
    FULLMAG_FEM_FLOQUET_HILL_CERT_REPLICA_CONVERGENCE_VALID = 1u << 2,
    FULLMAG_FEM_FLOQUET_HILL_CERT_REPLICA_SHIFT_VALID = 1u << 3,
    FULLMAG_FEM_FLOQUET_HILL_CERT_GOLDSTONE_CHECKED = 1u << 4,
    FULLMAG_FEM_FLOQUET_HILL_CERT_GOLDSTONE_VALID = 1u << 5,
};

/*
 * Solve the real FEM P1 full-orbit Hill problem on an exclusively owned
 * backend handle. orbit_m_xyz is the complete saved period, with no duplicated
 * endpoint, and uses dense mesh order [phase][node][xyz]. The solver checks
 * node_count and active_node_count against the prepared FEM context, compacts
 * its magnetic nodes, and independently certifies the full Gilbert residual.
 * RF quadratures are laboratory-frame vectors in A/m and must be zero for 2A.
 *
 * Each output buffer contains `2*num_exponents` doubles arranged as
 * [real(mu_0),imag(mu_0),...] in s^-1 and [real(rho_0),imag(rho_0),...] in
 * dimensionless units. Both arrays and the certificate are committed only
 * after orbit, Hill, K-refinement, replica-shift, and (for 2A only) Goldstone
 * checks pass. This ABI is the bounded Q=0 dense reference path; finite-Q
 * traveling-wave stability requires its separate sideband-shifted operator.
 */
FULLMAG_FEM_API int fullmag_fem_backend_solve_floquet_hill_v1(
    fullmag_fem_backend *handle,
    const fullmag_fem_floquet_hill_request_v1 *request,
    double *out_mu_s_inv_ri,
    uint64_t out_mu_len,
    double *out_multiplier_ri,
    uint64_t out_multiplier_len,
    fullmag_fem_floquet_hill_certificate_v1 *certificate
);

#ifdef __cplusplus
}
#endif

#endif
