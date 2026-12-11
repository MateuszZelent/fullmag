#ifndef FULLMAG_FEM_DRIVEN_ORBIT_H
#define FULLMAG_FEM_DRIVEN_ORBIT_H

#include "fullmag_fem.h"

#ifdef __cplusplus
extern "C" {
#endif

#define FULLMAG_FEM_DRIVEN_ORBIT_ABI_V1 1u
#define FULLMAG_FEM_DRIVEN_ORBIT_POINT_ABI_V1 1u
#define FULLMAG_FEM_DRIVEN_ORBIT_SUMMARY_ABI_V1 1u

enum fullmag_fem_driven_orbit_point_kind_v1 {
    FULLMAG_FEM_DRIVEN_ORBIT_POINT_FIRST_FIXED_FREQUENCY = 1,
    FULLMAG_FEM_DRIVEN_ORBIT_POINT_SECOND_FIXED_FREQUENCY = 2,
    FULLMAG_FEM_DRIVEN_ORBIT_POINT_PALC_CORRECTOR = 3,
};

enum fullmag_fem_driven_orbit_fold_kind_v1 {
    FULLMAG_FEM_DRIVEN_ORBIT_FOLD_NONE = 0,
    FULLMAG_FEM_DRIVEN_ORBIT_FOLD_LOCAL_MAXIMUM = 1,
    FULLMAG_FEM_DRIVEN_ORBIT_FOLD_LOCAL_MINIMUM = 2,
};

enum fullmag_fem_driven_orbit_branch_status_v1 {
    FULLMAG_FEM_DRIVEN_ORBIT_BRANCH_COMPLETED = 0,
    FULLMAG_FEM_DRIVEN_ORBIT_BRANCH_CANCELLED = 1,
    FULLMAG_FEM_DRIVEN_ORBIT_BRANCH_CALLBACK_FAILED = 2,
    FULLMAG_FEM_DRIVEN_ORBIT_BRANCH_INCOMPLETE = 3,
    FULLMAG_FEM_DRIVEN_ORBIT_BRANCH_INVALID_INPUT = 4,
};

enum fullmag_fem_driven_orbit_solver_status_v1 {
    FULLMAG_FEM_DRIVEN_ORBIT_SOLVER_SUCCESS = 0,
    FULLMAG_FEM_DRIVEN_ORBIT_SOLVER_INVALID_INPUT = 1,
    FULLMAG_FEM_DRIVEN_ORBIT_SOLVER_CANCELLED = 2,
    FULLMAG_FEM_DRIVEN_ORBIT_SOLVER_CALLBACK_FAILED = 3,
    FULLMAG_FEM_DRIVEN_ORBIT_SOLVER_NONLINEAR_FAILED = 4,
    FULLMAG_FEM_DRIVEN_ORBIT_SOLVER_RESIDUAL_REJECTED = 5,
};

enum fullmag_fem_driven_orbit_callback_decision_v1 {
    FULLMAG_FEM_DRIVEN_ORBIT_CALLBACK_CONTINUE = 0,
    FULLMAG_FEM_DRIVEN_ORBIT_CALLBACK_COMPLETE = 1,
    FULLMAG_FEM_DRIVEN_ORBIT_CALLBACK_ERROR = 2,
};

typedef struct fullmag_fem_driven_orbit_request_v1 {
    uint32_t abi_version;
    uint32_t struct_size;
    uint32_t harmonics;
    uint32_t phase_samples;
    uint32_t validation_samples;
    uint32_t output_phase_count;
    uint32_t max_newton_iterations;
    uint32_t drive_ramp_steps;
    uint32_t max_branch_steps;
    uint64_t node_count;
    double newton_rtol;
    double llg_residual_rtol;
    double drive_cos_a_per_m_xyz[3];
    double drive_sin_a_per_m_xyz[3];
    double first_frequency_rad_s;
    double second_frequency_rad_s;
    double initial_arc_step;
    double min_arc_step;
    double max_arc_step;
    uint8_t physics_fingerprint[32];
} fullmag_fem_driven_orbit_request_v1;

typedef struct fullmag_fem_driven_orbit_point_v1 {
    uint32_t abi_version;
    uint32_t struct_size;
    uint64_t point_index;
    uint32_t point_kind;
    int32_t frequency_direction;
    uint32_t caller_may_complete;
    uint32_t has_frequency_fold_bracket;
    uint32_t fold_kind;
    uint32_t reserved0;
    uint64_t fold_left_point_index;
    uint64_t fold_turning_point_index;
    uint64_t fold_right_point_index;
    double accepted_arc_step;
    double cumulative_arclength;
    double fold_arclength_lower;
    double fold_arclength_upper;
    double fold_frequency_lower_rad_s;
    double fold_frequency_upper_rad_s;
    double angular_frequency_rad_s;
    double drive_scale;
    double relative_gilbert_residual;
    double projected_residual;
    uint32_t harmonics;
    uint32_t phase_samples;
    uint32_t validation_samples;
    uint32_t output_phase_count;
    uint64_t node_count;
} fullmag_fem_driven_orbit_point_v1;

typedef struct fullmag_fem_driven_orbit_summary_v1 {
    uint32_t abi_version;
    uint32_t struct_size;
    uint32_t branch_status;
    uint32_t last_solver_status;
    uint64_t accepted_point_count;
    uint64_t accepted_palc_step_count;
    uint64_t retry_count;
    uint64_t frequency_fold_count;
    double last_angular_frequency_rad_s;
    double last_accepted_arc_step;
    double next_arc_step;
    double cumulative_arclength;
} fullmag_fem_driven_orbit_summary_v1;

/*
 * The callback runs synchronously, in increasing point_index order, after each
 * point passes the independent Gilbert-LLG residual certificate. The sample
 * pointer is temporary and uses full parent-mesh layout
 * [output_phase_count][node_count][xyz] with zero at nonmagnetic nodes.
 * Return CONTINUE to keep tracing,
 * COMPLETE only when caller_may_complete is set, or ERROR to fail the trace.
 */
typedef int (*fullmag_fem_driven_orbit_accepted_point_fn_v1)(
    void *user_data,
    const fullmag_fem_driven_orbit_point_v1 *point,
    const double *sampled_m_xyz,
    uint64_t sampled_m_len);

/*
 * Trace a CPU P1 FP64 FEM driven-FRC branch using the current backend state as
 * an immutable reference and a repeated-phase initial seed. The request owns
 * the explicit uniform cosine/quadrature RF vectors, all solver controls, and
 * caller-supplied SHA-256 identity of the fixed plan and RF problem. Damping and
 * gamma are read from the current FEM material fields. No accepted magnetization
 * state is uploaded or changed. Zero phase_samples selects max(8*harmonics+1, 64);
 * zero validation_samples selects 2*resolved_phase_samples+1.
 * Both RF vectors are in A/m and the drive is cos(tau)*cos_vector +
 * sin(tau)*sin_vector, tau = omega_rf*t. Frequencies are rad/s.
 */
FULLMAG_FEM_API int fullmag_fem_backend_trace_driven_orbit_v1(
    fullmag_fem_backend *handle,
    const fullmag_fem_driven_orbit_request_v1 *request,
    fullmag_fem_driven_orbit_accepted_point_fn_v1 on_accepted_point,
    void *callback_user_data,
    fullmag_fem_driven_orbit_summary_v1 *summary);

#ifdef __cplusplus
}
#endif

#endif
