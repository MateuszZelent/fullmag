#pragma once

#include "cpu/frequency_domain/nonlinear/conservative_orbit.hpp"

#include <array>
#include <cstddef>
#include <vector>

namespace fullmag::fem::fd {

enum class DrivenOrbitStatus {
    success,
    invalid_input,
    cancelled,
    callback_failed,
    nonlinear_solve_failed,
    residual_rejected,
};

// The field callback returns only the static/conservative effective field.
// This solver adds the laboratory-frame uniform RF field to it at each phase.
using DrivenOrbitFieldCallback = ConservativeOrbitFieldCallback;

struct DrivenOrbitProblem {
    std::size_t spin_count = 0;
    std::size_t seed_phase_count = 0;
    std::size_t harmonics = 0;
    std::size_t phase_samples = 0;
    std::size_t validation_samples = 0;
    std::size_t output_phase_count = 0;
    std::size_t max_iterations = 100;
    bool periodic_cell = false;

    // The seed is [phase][spin][xyz] on a uniform grid in [0, 2*pi).
    // Reference directions and alpha values are [spin][xyz] and [spin].
    // Alpha must be nonnegative at every active spin and positive at least
    // once; zero-damping regions are allowed in an otherwise damped sample.
    const double *seed_m_aos = nullptr;
    const double *reference_m_aos = nullptr;
    const double *spin_action_j_s = nullptr;
    const double *alpha_by_spin = nullptr;

    double gamma0_m_per_a_s = 0.0;
    std::array<double, 3> drive_cos_a_per_m_xyz{};
    std::array<double, 3> drive_sin_a_per_m_xyz{};
    double newton_rtol = 1.0e-10;
    double llg_residual_rtol = 1.0e-8;

    // SHA-256 binds both frequency anchors and every PALC corrector to one
    // fixed mesh/material/field problem and one RF quadrature.
    ConservativeOrbitPhysicsFingerprint physics_fingerprint{};
    DrivenOrbitFieldCallback field{};

    // Polled between nonlinear residual evaluations, field batches, and
    // continuation steps so native cancellation can interrupt an in-flight solve.
    void *interrupt_user_context = nullptr;
    bool (*should_interrupt)(void *user_context) noexcept = nullptr;

    // True only when the field at each phase depends on spins at that
    // phase alone. Spatial coupling, including an entire FEM mesh, is fine.
    bool field_is_phase_local = false;
};

struct DrivenOrbitResult {
    bool certified = false;
    std::size_t spin_count = 0;
    std::size_t seed_phase_count = 0;
    double angular_frequency_rad_s = 0.0;
    double frequency_scale_rad_s = 0.0;
    double drive_scale = 0.0;
    // At zero ramp scale this also tests stationarity using gamma ||H||.
    // Every nonzero drive uses the relative three-rate Gilbert residual.
    // Report the larger of the action-weighted and the pointwise defects.
    double relative_gilbert_residual = 0.0;
    double projected_residual = 0.0;
    ConservativeOrbitPhysicsFingerprint physics_fingerprint{};
    std::size_t harmonics = 0;
    std::size_t phase_samples = 0;
    std::size_t validation_samples = 0;
    std::size_t output_phase_count = 0;

    // [Fourier mode][spin][Q1,Q2], with modes 0, cos(1), sin(1), ... and the
    // sqrt(2)-normalized real Fourier basis shared with Tier 2A.
    std::vector<double> q_coefficients_aos;
    // Reconstructed magnetization on the requested output grid: [phase][spin][xyz].
    std::vector<double> sampled_m_aos;
    std::vector<double> reference_m_aos;
    // Per spin: [e1.x,e1.y,e1.z,e2.x,e2.y,e2.z].
    std::vector<double> tangent_frame_xyz;
};

DrivenOrbitStatus solve_driven_orbit_at_frequency(
    const DrivenOrbitProblem &problem,
    double angular_frequency_rad_s,
    double drive_scale,
    DrivenOrbitResult *out_result,
    char *error_message,
    std::size_t error_capacity) noexcept;

// Corrects one predictor on the fixed-RF 2B response branch. Both anchors
// must be certified for the same fixed problem, RF, discretization, chart,
// Fourier convention, and positive frequency scale. No phase, action, or
// unfolding equation is appended; the extra row is the weighted PALC plane.
DrivenOrbitStatus correct_driven_orbit_palc(
    const DrivenOrbitProblem &problem,
    const DrivenOrbitResult &previous_anchor,
    const DrivenOrbitResult &current_anchor,
    double arclength_step,
    DrivenOrbitResult *out_result,
    char *error_message,
    std::size_t error_capacity) noexcept;

enum class DrivenOrbitBranchStatus {
    completed,
    cancelled,
    callback_failed,
    incomplete,
    invalid_input,
};

enum class DrivenOrbitPointKind {
    first_fixed_frequency_anchor,
    second_fixed_frequency_anchor,
    palc_corrector,
};

enum class DrivenOrbitBranchDecision {
    continue_branch,
    complete_at_point,
    callback_error,
};

enum class DrivenOrbitFoldKind {
    local_maximum,
    local_minimum,
};

struct DrivenOrbitFrequencyFoldBracket {
    DrivenOrbitFoldKind kind = DrivenOrbitFoldKind::local_maximum;
    std::size_t left_point_index = 0;
    std::size_t turning_point_index = 0;
    std::size_t right_point_index = 0;
    double arclength_lower = 0.0;
    double arclength_upper = 0.0;
    // Sampled frequency envelope of the three-point arclength bracket. This
    // brackets the observed fold location; it is not an interval proof for an
    // exact extremum between discrete correctors.
    double frequency_lower_rad_s = 0.0;
    double frequency_upper_rad_s = 0.0;
};

struct DrivenOrbitBranchPolicy {
    double first_frequency_rad_s = 0.0;
    double second_frequency_rad_s = 0.0;
    std::size_t drive_ramp_steps = 16;
    double initial_arc_step = 0.02;
    double min_arc_step = 1.0e-5;
    double max_arc_step = 0.15;
    std::size_t max_steps = 100;
};

struct DrivenOrbitBranchPoint {
    std::size_t point_index = 0;
    DrivenOrbitPointKind kind = DrivenOrbitPointKind::first_fixed_frequency_anchor;
    double accepted_arc_step = 0.0;
    double cumulative_arclength = 0.0;
    int frequency_direction = 0;
    bool caller_may_complete = false;
    bool has_frequency_fold_bracket = false;
    DrivenOrbitFrequencyFoldBracket frequency_fold_bracket{};
};

struct DrivenOrbitBranchCallbacks {
    void *user_context = nullptr;
    bool (*cancel_requested)(void *user_context) noexcept = nullptr;
    // Called after independent full-vector Gilbert LLG certification. Orbit
    // buffers are temporary and must be copied synchronously if retained.
    DrivenOrbitBranchDecision (*on_certified_point)(
        void *user_context,
        const DrivenOrbitBranchPoint &point,
        const DrivenOrbitResult &orbit,
        char *error_message,
        std::size_t error_capacity) noexcept = nullptr;
};

struct DrivenOrbitBranchResult {
    DrivenOrbitBranchStatus status = DrivenOrbitBranchStatus::invalid_input;
    DrivenOrbitStatus last_solver_status = DrivenOrbitStatus::success;
    bool has_certified_point = false;
    std::size_t accepted_point_count = 0;
    std::size_t accepted_palc_step_count = 0;
    std::size_t retry_count = 0;
    double last_angular_frequency_rad_s = 0.0;
    double last_accepted_arc_step = 0.0;
    double next_arc_step = 0.0;
    double cumulative_arclength = 0.0;
    std::vector<DrivenOrbitFrequencyFoldBracket> frequency_fold_brackets;
    std::array<char, 512> message{};
};

// Builds a full-drive first anchor by ramping RF from zero at the supplied
// off-resonant frequency, solves the second fixed-frequency full-drive anchor,
// and then follows the branch with adaptive PALC in [q, omega/omega_ref].
// Frequency direction is inherited from the ordered fixed-frequency anchors.
// Exceeding max_steps is reported as incomplete; completion is explicit via
// the accepted-point callback after both full-drive anchors exist.
DrivenOrbitBranchResult continue_driven_orbit_branch(
    const DrivenOrbitProblem &problem,
    const DrivenOrbitBranchPolicy &policy,
    const DrivenOrbitBranchCallbacks &callbacks) noexcept;

} // namespace fullmag::fem::fd
