#ifndef FULLMAG_FEM_AUTONOMOUS_ORBIT_H
#define FULLMAG_FEM_AUTONOMOUS_ORBIT_H

#include "fullmag_fem.h"

#ifdef __cplusplus
extern "C" {
#endif
#define FULLMAG_FEM_AUTONOMOUS_ORBIT_ABI_V1 1u
#define FULLMAG_FEM_AUTONOMOUS_ORBIT_POINT_ABI_V1 1u
#define FULLMAG_FEM_AUTONOMOUS_ORBIT_SUMMARY_ABI_V1 1u

enum fullmag_fem_autonomous_orbit_point_kind_v1 {
    FULLMAG_FEM_AUTONOMOUS_ORBIT_POINT_SINGLE_FIXED_CURRENT = 1,
    FULLMAG_FEM_AUTONOMOUS_ORBIT_POINT_FIRST_CURRENT_ANCHOR = 2,
    FULLMAG_FEM_AUTONOMOUS_ORBIT_POINT_SECOND_CURRENT_ANCHOR = 3,
    FULLMAG_FEM_AUTONOMOUS_ORBIT_POINT_PALC_CORRECTOR = 4,
};

enum fullmag_fem_autonomous_orbit_branch_status_v1 {
    FULLMAG_FEM_AUTONOMOUS_ORBIT_BRANCH_COMPLETED = 0,
    FULLMAG_FEM_AUTONOMOUS_ORBIT_BRANCH_CANCELLED = 1,
    FULLMAG_FEM_AUTONOMOUS_ORBIT_BRANCH_CALLBACK_FAILED = 2,
    FULLMAG_FEM_AUTONOMOUS_ORBIT_BRANCH_INCOMPLETE = 3,
    FULLMAG_FEM_AUTONOMOUS_ORBIT_BRANCH_INVALID_INPUT = 4,
};

enum fullmag_fem_autonomous_orbit_solver_status_v1 {
    FULLMAG_FEM_AUTONOMOUS_ORBIT_SOLVER_SUCCESS = 0,
    FULLMAG_FEM_AUTONOMOUS_ORBIT_SOLVER_INVALID_INPUT = 1,
    FULLMAG_FEM_AUTONOMOUS_ORBIT_SOLVER_CANCELLED = 2,
    FULLMAG_FEM_AUTONOMOUS_ORBIT_SOLVER_CALLBACK_FAILED = 3,
    FULLMAG_FEM_AUTONOMOUS_ORBIT_SOLVER_NONLINEAR_FAILED = 4,
    FULLMAG_FEM_AUTONOMOUS_ORBIT_SOLVER_RESIDUAL_REJECTED = 5,
};

enum fullmag_fem_autonomous_orbit_callback_decision_v1 {
    FULLMAG_FEM_AUTONOMOUS_ORBIT_CALLBACK_CONTINUE = 0,
    FULLMAG_FEM_AUTONOMOUS_ORBIT_CALLBACK_ERROR = 1,
};

typedef struct fullmag_fem_autonomous_orbit_request_v1 {
    uint32_t abi_version, struct_size, precision, harmonics;
    uint32_t seed_phase_count, phase_samples, validation_samples, output_phase_count;
    uint32_t max_iterations, max_branch_steps;
    uint64_t node_count;
    const double *reference_m_xyz; uint64_t reference_len;
    const double *first_seed_m_xyz; uint64_t first_seed_len;
    const double *second_seed_m_xyz; uint64_t second_seed_len;
    double first_current_density_a_per_m2, first_frequency_seed_rad_s;
    double second_current_density_a_per_m2, second_frequency_seed_rad_s;
    double newton_rtol, llgs_residual_rtol, power_balance_rtol;
    double initial_arc_step, min_arc_step, max_arc_step;
    uint8_t physics_fingerprint_sha256[32];
} fullmag_fem_autonomous_orbit_request_v1;

typedef struct fullmag_fem_autonomous_orbit_point_v1 {
    uint32_t abi_version, struct_size, point_kind;
    int32_t current_direction;
    uint32_t fundamental_period_verified, harmonics, phase_samples, validation_samples;
    uint32_t output_phase_count, reserved0;
    uint64_t point_index, accepted_palc_step, node_count, active_spin_count;
    uint64_t attempt_count, retry_count;
    double accepted_arc_step, cumulative_arclength;
    double angular_frequency_rad_s, current_density_a_per_m2;
    double frequency_scale_rad_s, current_scale_a_per_m2;
    double relative_llgs_residual, maximum_relative_tangency_tau, projected_residual;
    double gilbert_work_power_w, current_work_power_w, relative_power_imbalance;
} fullmag_fem_autonomous_orbit_point_v1;

typedef struct fullmag_fem_autonomous_orbit_summary_v1 {
    uint32_t abi_version, struct_size, branch_status, last_solver_status;
    uint64_t accepted_point_count, accepted_palc_step_count, retry_count;
    uint32_t has_certified_point, reserved;
    double last_angular_frequency_rad_s, last_current_density_a_per_m2;
    double last_accepted_arc_step, next_arc_step, cumulative_arclength;
} fullmag_fem_autonomous_orbit_summary_v1;

/*
 * Called synchronously in accepted-point order, only after independent full
 * off-grid LLGS, pointwise tangency, projected residual, Gilbert/current power,
 * and fundamental-period certificates pass. sampled_m_xyz is temporary and
 * uses phase-major full-parent-mesh layout
 * [output_phase_count][node_count][xyz], with zero at nonmagnetic nodes.
 * All lengths are counts of doubles. Return CONTINUE or ERROR. Completion is
 * controlled only by max_branch_steps; callbacks cannot accept an early stop.
 */
typedef int (*fullmag_fem_autonomous_orbit_accepted_point_fn_v1)(
    void *user_data,
    const fullmag_fem_autonomous_orbit_point_v1 *point,
    const double *sampled_m_xyz,
    uint64_t sampled_m_len);

/*
 * Trace CPU P1 FP64 autonomous LLGS orbits using static effective-field
 * operators from handle and one fixed DC CPP-v2 current or prescribed-SOT-v1
 * scalar current. precision must be FULLMAG_FEM_PRECISION_DOUBLE. The signed
 * current is dot(J, stack_normal) for CPP v2 or the canonical signed scalar for
 * SOT v1. Exactly one such source must be active and have a unit constant
 * envelope. Request reference/seeds use full parent-mesh layouts.
 * Seed and output phase counts are independent and must each be >= 2K+1.
 * Projection requires M >= 4K+1 and independent validation >= 2M+1.
 *
 * max_branch_steps == 0 requests one fixed-current orbit: second seed must be
 * NULL with length zero, second current/frequency and all arc controls must be
 * zero. Values 1..10000 request two distinct, nonzero, same-sign current
 * anchors and exactly that many accepted PALC correctors. Both anchors are
 * independently solved before point 0 is published; the second is phase
 * aligned, resampled, and recertified before its callback. Branch scales are
 * max(abs(actual anchor omega)) and max(abs(anchor J)). Point 0 has arc 0;
 * point 1 has accepted_arc_step=cumulative_arclength equal to weighted anchor
 * distance. Anchor accepted_palc_step is 0; correctors are numbered 1..N.
 * Single-point scales are its solved omega and abs(J). The 32-byte
 * physics_fingerprint_sha256 is supplied by Rust and excludes varying J.
 *
 * The summary counts a point and updates its last-point fields only after
 * the caller accepts it. A callback error retains the preceding prefix.
 * The call never overwrites the backend's accepted magnetization. Callback
 * buffers are temporary and must be copied by consumers that retain them.
 */
FULLMAG_FEM_API int fullmag_fem_backend_trace_autonomous_orbit_v1(
    fullmag_fem_backend *handle,
    const fullmag_fem_autonomous_orbit_request_v1 *request,
    fullmag_fem_autonomous_orbit_accepted_point_fn_v1 on_accepted_point,
    void *callback_user_data,
    fullmag_fem_autonomous_orbit_summary_v1 *summary);

#ifdef __cplusplus
}
#endif

#endif
