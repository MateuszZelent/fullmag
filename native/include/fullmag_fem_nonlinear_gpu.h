#ifndef FULLMAG_FEM_NONLINEAR_GPU_H
#define FULLMAG_FEM_NONLINEAR_GPU_H

#include "fullmag_fem_nonlinear_orbit.h"
#include "fullmag_fem_driven_orbit.h"
#include "fullmag_fem_autonomous_orbit.h"
#include "fullmag_fem_floquet_hill.h"

#ifdef __cplusplus
extern "C" {
#endif

#define FULLMAG_FEM_NONLINEAR_GPU_RECEIPT_ABI_V1 1u

/* Additive FP64 entry points. The existing CPU ABI and result layouts remain
 * unchanged. receipt is required and valid only on FULLMAG_FEM_OK. Kernel
 * progress is counted on the selected device and checked after synchronization.
 * Bytes include explicit solver transfers and allocations, excluding CUDA
 * library internals and the pre-existing backend context. Linear solve and
 * assembly times can be part of the iteration time. linear_solve_count
 * includes each successful Newton solve, consistent-mass and Poisson
 * right-hand side, and each dense Hill eigenproblem. */
typedef struct fullmag_fem_nonlinear_gpu_receipt_v1 {
    uint32_t abi_version;
    uint32_t struct_size;
    uint32_t precision;
    uint32_t compute_major;
    uint32_t compute_minor;
    int32_t device_ordinal;
    uint8_t device_uuid[16];
    uint64_t kernel_count;
    uint64_t linear_solve_count;
    uint64_t h2d_bytes;
    uint64_t d2h_bytes;
    uint64_t peak_workspace_bytes;
    uint64_t fallback_count;
    double preparation_seconds;
    double assembly_seconds;
    double iteration_seconds;
    double linear_solve_seconds;
    double total_seconds;
} fullmag_fem_nonlinear_gpu_receipt_v1;

FULLMAG_FEM_API int fullmag_fem_backend_solve_conservative_orbit_gpu_v1(
    fullmag_fem_backend *handle,
    const fullmag_fem_conservative_orbit_request_v1 *request,
    double *out_m_xyz,
    uint64_t out_m_len,
    fullmag_fem_conservative_orbit_certificate_v1 *certificate,
    fullmag_fem_nonlinear_gpu_receipt_v1 *receipt);

FULLMAG_FEM_API int fullmag_fem_backend_trace_driven_orbit_gpu_v1(
    fullmag_fem_backend *handle,
    const fullmag_fem_driven_orbit_request_v1 *request,
    fullmag_fem_driven_orbit_accepted_point_fn_v1 on_accepted_point,
    void *callback_user_data,
    fullmag_fem_driven_orbit_summary_v1 *summary,
    fullmag_fem_nonlinear_gpu_receipt_v1 *receipt);

FULLMAG_FEM_API int fullmag_fem_backend_trace_autonomous_orbit_gpu_v1(
    fullmag_fem_backend *handle,
    const fullmag_fem_autonomous_orbit_request_v1 *request,
    fullmag_fem_autonomous_orbit_accepted_point_fn_v1 on_accepted_point,
    void *callback_user_data,
    fullmag_fem_autonomous_orbit_summary_v1 *summary,
    fullmag_fem_nonlinear_gpu_receipt_v1 *receipt);

FULLMAG_FEM_API int fullmag_fem_backend_solve_floquet_hill_gpu_v1(
    fullmag_fem_backend *handle,
    const fullmag_fem_floquet_hill_request_v1 *request,
    double *out_mu_s_inv_ri,
    uint64_t out_mu_len,
    double *out_multiplier_ri,
    uint64_t out_multiplier_len,
    fullmag_fem_floquet_hill_certificate_v1 *certificate,
    fullmag_fem_nonlinear_gpu_receipt_v1 *receipt);

FULLMAG_FEM_API int fullmag_fem_backend_solve_dc_floquet_hill_gpu_v1(
    fullmag_fem_backend *handle,
    const fullmag_fem_floquet_hill_request_v1 *request,
    double current_density_a_per_m2,
    double *out_mu_s_inv_ri,
    uint64_t out_mu_len,
    double *out_multiplier_ri,
    uint64_t out_multiplier_len,
    fullmag_fem_floquet_hill_certificate_v1 *certificate,
    fullmag_fem_nonlinear_gpu_receipt_v1 *receipt);

FULLMAG_FEM_API int fullmag_fem_backend_solve_periodic_floquet_hill_gpu_v1(
    fullmag_fem_backend *handle,
    const fullmag_fem_floquet_hill_request_v1 *request,
    const double q_xyz_rad_per_m[3],
    double *out_mu_s_inv_ri,
    uint64_t out_mu_len,
    double *out_multiplier_ri,
    uint64_t out_multiplier_len,
    fullmag_fem_floquet_hill_certificate_v1 *certificate,
    fullmag_fem_nonlinear_gpu_receipt_v1 *receipt);

/* These additive v2 entry points keep the v1 execution receipt and
 * report the Poisson operator actually applied by this call. The solver
 * mask records all factorizations used by base-field and JVP batches.
 * Without Poisson, all payload fields after struct_size are zero. */
#define FULLMAG_FEM_NONLINEAR_GPU_POISSON_ABI_V1 1u
#define FULLMAG_FEM_GPU_POISSON_DGETRF_GETRS 1u
#define FULLMAG_FEM_GPU_POISSON_ZGETRF_GETRS 2u
#define FULLMAG_FEM_GPU_POISSON_RESIDUAL_TOLERANCE 1.0e-8

typedef struct fullmag_fem_nonlinear_gpu_poisson_v1 {
    uint32_t abi_version;
    uint32_t struct_size;
    uint32_t solver;
    uint32_t reserved;
    uint64_t rhs_count;
    double max_relative_residual;
    double residual_tolerance;
} fullmag_fem_nonlinear_gpu_poisson_v1;

FULLMAG_FEM_API int fullmag_fem_backend_trace_driven_orbit_gpu_v2(
    fullmag_fem_backend *handle,
    const fullmag_fem_driven_orbit_request_v1 *request,
    fullmag_fem_driven_orbit_accepted_point_fn_v1 on_accepted_point,
    void *callback_user_data,
    fullmag_fem_driven_orbit_summary_v1 *summary,
    fullmag_fem_nonlinear_gpu_receipt_v1 *receipt,
    fullmag_fem_nonlinear_gpu_poisson_v1 *poisson);

FULLMAG_FEM_API int fullmag_fem_backend_trace_autonomous_orbit_gpu_v2(
    fullmag_fem_backend *handle,
    const fullmag_fem_autonomous_orbit_request_v1 *request,
    fullmag_fem_autonomous_orbit_accepted_point_fn_v1 on_accepted_point,
    void *callback_user_data,
    fullmag_fem_autonomous_orbit_summary_v1 *summary,
    fullmag_fem_nonlinear_gpu_receipt_v1 *receipt,
    fullmag_fem_nonlinear_gpu_poisson_v1 *poisson);

FULLMAG_FEM_API int fullmag_fem_backend_solve_floquet_hill_gpu_v2(
    fullmag_fem_backend *handle,
    const fullmag_fem_floquet_hill_request_v1 *request,
    double *out_mu_s_inv_ri,
    uint64_t out_mu_len,
    double *out_multiplier_ri,
    uint64_t out_multiplier_len,
    fullmag_fem_floquet_hill_certificate_v1 *certificate,
    fullmag_fem_nonlinear_gpu_receipt_v1 *receipt,
    fullmag_fem_nonlinear_gpu_poisson_v1 *poisson);

FULLMAG_FEM_API int fullmag_fem_backend_solve_dc_floquet_hill_gpu_v2(
    fullmag_fem_backend *handle,
    const fullmag_fem_floquet_hill_request_v1 *request,
    double current_density_a_per_m2,
    double *out_mu_s_inv_ri,
    uint64_t out_mu_len,
    double *out_multiplier_ri,
    uint64_t out_multiplier_len,
    fullmag_fem_floquet_hill_certificate_v1 *certificate,
    fullmag_fem_nonlinear_gpu_receipt_v1 *receipt,
    fullmag_fem_nonlinear_gpu_poisson_v1 *poisson);

FULLMAG_FEM_API int fullmag_fem_backend_solve_periodic_floquet_hill_gpu_v2(
    fullmag_fem_backend *handle,
    const fullmag_fem_floquet_hill_request_v1 *request,
    const double q_xyz_rad_per_m[3],
    double *out_mu_s_inv_ri,
    uint64_t out_mu_len,
    double *out_multiplier_ri,
    uint64_t out_multiplier_len,
    fullmag_fem_floquet_hill_certificate_v1 *certificate,
    fullmag_fem_nonlinear_gpu_receipt_v1 *receipt,
    fullmag_fem_nonlinear_gpu_poisson_v1 *poisson);

#ifdef __cplusplus
}
#endif

#endif
