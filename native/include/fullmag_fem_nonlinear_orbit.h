#ifndef FULLMAG_FEM_NONLINEAR_ORBIT_H
#define FULLMAG_FEM_NONLINEAR_ORBIT_H

#include "fullmag_fem.h"

#ifdef __cplusplus
extern "C" {
#endif

#define FULLMAG_FEM_CONSERVATIVE_ORBIT_ABI_V1 1

typedef struct fullmag_fem_conservative_orbit_request_v1 {
    uint32_t abi_version;
    uint32_t struct_size;
    uint32_t harmonics;
    uint32_t phase_samples;
    uint32_t validation_samples;
    uint32_t seed_phase_count;
    const double *reference_m_xyz;
    uint64_t reference_len;
    const double *seed_m_xyz;
    uint64_t seed_len;
    double frequency_seed_rad_s;
    double action_target_j_s;
    double llg_residual_rtol;
} fullmag_fem_conservative_orbit_request_v1;

typedef struct fullmag_fem_conservative_orbit_certificate_v1 {
    uint32_t abi_version;
    uint32_t struct_size;
    uint32_t harmonics;
    uint32_t phase_samples;
    uint32_t validation_samples;
    uint32_t output_phase_count;
    double angular_frequency_rad_s;
    double action_j_s;
    double relative_llg_residual;
    /* Max norm of the normalized projected HBM/phase/action system. This is
     * a solver metric; relative_llg_residual is the independent full-LLG cert. */
    double projected_residual;
    double unfolding_parameter;
} fullmag_fem_conservative_orbit_certificate_v1;

/*
 * Solve a conservative k=0 orbit on a dedicated, fully configured FEM CPU
 * P1 context. Inputs and output magnetization are phase-major dense mesh
 * AoS-3 (reference_m_xyz has one frame). Inactive mesh nodes are carried
 * through from the context. The caller must exclusively own the handle.
 * Positive frequency is in rad/s. An action target of zero derives the
 * action from the projected seed. A zero phase count for either quadrature
 * selects the core default. out_m_len equals seed_len.
 *
 * The arrays and certificate are written only after full LLG residual
 * certification. The accepted step/time/magnetization are not advanced.
 */
FULLMAG_FEM_API int fullmag_fem_backend_solve_conservative_orbit_v1(
    fullmag_fem_backend *handle,
    const fullmag_fem_conservative_orbit_request_v1 *request,
    double *out_m_xyz,
    uint64_t out_m_len,
    fullmag_fem_conservative_orbit_certificate_v1 *certificate
);

#ifdef __cplusplus
}
#endif

#endif
