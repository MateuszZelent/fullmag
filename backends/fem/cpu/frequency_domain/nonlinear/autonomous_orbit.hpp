#pragma once

#include "cpu/frequency_domain/nonlinear/conservative_orbit.hpp"

#include <array>
#include <cstddef>
#include <cstdint>
#include <vector>

namespace fullmag::fem::fd {

enum class AutonomousOrbitStatus {
    success,
    invalid_input,
    cancelled,
    callback_failed,
    nonlinear_solve_failed,
    residual_rejected,
};

enum class AutonomousOrbitBranchStatus {
    completed,
    cancelled,
    callback_failed,
    incomplete,
    invalid_input,
};

enum class AutonomousOrbitPointKind {
    first_fixed_current_anchor,
    second_fixed_current_anchor,
    palc_corrector,
};

enum class AutonomousOrbitBranchDecision {
    continue_branch,
    callback_error,
};

enum class AutonomousOrbitCurrentFoldKind {
    local_maximum,
    local_minimum,
};

struct AutonomousOrbitCurrentFoldBracket {
    AutonomousOrbitCurrentFoldKind kind = AutonomousOrbitCurrentFoldKind::local_maximum;
    std::size_t left_point_index = 0;
    std::size_t turning_point_index = 0;
    std::size_t right_point_index = 0;
    double arclength_lower = 0.0;
    double arclength_upper = 0.0;
    // Sampled signed-current envelope; this brackets the observed discrete
    // fold and is not an interval proof of the exact extremum.
    double current_lower_a_per_m2 = 0.0;
    double current_upper_a_per_m2 = 0.0;
};

// The callback returns an already Gilbert-converted dmdt contribution in s^-1.
// Current remains a signed scalar throughout fixed-current solves and PALC.
// Autonomous field/torque callbacks are evaluated with zero phase values; the
// phase array is only a batch layout and cannot encode an RF/time-periodic drive.
// A fixed-current orbit requires finite J_dc != 0 and positive finite omega_seed.
struct AutonomousOrbitTorqueCallback {
    void *user_context = nullptr;
    bool (*evaluate_batch)(
        void *user_context,
        std::size_t phase_count,
        std::size_t spin_count,
        const double *phase_rad,
        const double *magnetization_aos,
        double current_density_a_per_m2,
        double *direct_torque_aos,
        char *error_message,
        std::size_t error_capacity) noexcept = nullptr;
};

struct AutonomousOrbitProblem {
    std::size_t spin_count = 0;
    // Seed grids passed to the public solve/continue functions have this count.
    // Seed and output grids independently resolve at least 2K+1 phases.
    std::size_t seed_phase_count = 0;
    std::size_t harmonics = 0;
    std::size_t phase_samples = 0;
    std::size_t validation_samples = 0;
    std::size_t output_phase_count = 0;
    // SNES iteration limit in [1,200].
    std::size_t max_iterations = 100;

    const double *reference_m_aos = nullptr;
    // Positive spin weights in J s. Normalize once and use consistently for
    // phase gauge, orbit residual RMS, phase alignment, and PALC metric.
    const double *spin_action_j_s = nullptr;
    // 2C requires alpha > 0 on every active spin.
    const double *alpha_by_spin = nullptr;
    double gamma0_m_per_a_s = 0.0;

    double newton_rtol = 1.0e-10;
    double llg_residual_rtol = 1.0e-8;
    double power_balance_rtol = 1.0e-6;

    // Binds mesh, material, conservative field, and current-torque law/profile.
    // It must not include the varying J_dc PALC coordinate.
    ConservativeOrbitPhysicsFingerprint physics_fingerprint{};
    // Must represent a deterministic static conservative field for the power certificate.
    ConservativeOrbitFieldCallback field{};
    // Returns a tangent, time-independent, Gilbert-converted dmdt torque in s^-1.
    AutonomousOrbitTorqueCallback torque{};
    // Opt in only when field and torque at phase p depend exclusively on
    // m[p] and static inputs. Spatial coupling within m[p] is unrestricted.
    bool field_and_torque_are_phase_local = false;

    // Polled between nonlinear residuals, field/torque batches, and PALC steps.
    void *interrupt_user_context = nullptr;
    bool (*should_interrupt)(void *user_context) noexcept = nullptr;
};

struct AutonomousOrbitResult {
    bool certified = false;
    bool fundamental_period_verified = false;
    std::size_t spin_count = 0;
    std::size_t seed_phase_count = 0;
    double angular_frequency_rad_s = 0.0;
    double frequency_scale_rad_s = 0.0;
    double current_density_a_per_m2 = 0.0;
    double current_scale_a_per_m2 = 0.0;

    // Unweighted maximum over all validated phases and active spins of
    // |m dot tau| / ||tau|| for each nonzero, resolvable tau. A dot product
    // within its own FP64 summation error contributes zero; no global floor
    // can mask a radial torque on a low-weight spin.
    double maximum_relative_tangency_tau = 0.0;
    // Larger of the weighted RMS defect and the largest pointwise LLGS
    // defect, with each local scale bounded below by the cycle's RMS speed.
    double relative_llgs_residual = 0.0;
    // Max projected-HB and amplitude-scaled phase defects divided by the
    // weighted RMS speed |omega/omega_scale * dm/dtau|, plus normalized PALC.
    double projected_residual = 0.0;

    double gilbert_work_power_w = 0.0;
    double current_work_power_w = 0.0;
    double relative_power_imbalance = 0.0;

    ConservativeOrbitPhysicsFingerprint physics_fingerprint{};
    std::size_t harmonics = 0;
    std::size_t phase_samples = 0;
    std::size_t validation_samples = 0;
    std::size_t output_phase_count = 0;

    // [Fourier mode][spin][Q1,Q2], with modes 0, cos(1), sin(1), ... .
    std::vector<double> q_coefficients_aos;
    // [phase][spin][xyz] on the requested output grid.
    std::vector<double> sampled_m_aos;
    std::vector<double> reference_m_aos;
    // Per spin: [e1.x,e1.y,e1.z,e2.x,e2.y,e2.z].
    std::vector<double> tangent_frame_xyz;
};

struct AutonomousOrbitBranchPolicy {
    double initial_arc_step = 0.02;
    double min_arc_step = 1.0e-5;
    double max_arc_step = 0.15;
    // Number of accepted PALC correctors requested, in [1,10000].
    std::size_t max_steps = 100;
};

struct AutonomousOrbitBranchPoint {
    // First anchor is (step, cumulative)=(0,0). The second anchor records
    // its weighted q/omega/current distance from the first.
    std::size_t point_index = 0;
    // Zero for both fixed-current anchors; PALC correctors are numbered 1..N.
    std::size_t accepted_palc_step = 0;
    AutonomousOrbitPointKind kind = AutonomousOrbitPointKind::first_fixed_current_anchor;
    double accepted_arc_step = 0.0;
    double cumulative_arclength = 0.0;
    // Sign of the signed-current change from the preceding point; first anchor is 0.
    std::int32_t current_direction = 0;
    std::size_t attempt_count = 1;
    std::size_t retry_count = 0;
    bool has_current_fold_bracket = false;
    AutonomousOrbitCurrentFoldBracket current_fold_bracket{};
};

struct AutonomousOrbitBranchCallbacks {
    void *user_context = nullptr;
    bool (*cancel_requested)(void *user_context) noexcept = nullptr;
    // Called only after independent full-vector LLGS, tangency, and power
    // certification. Result buffers are temporary and must be copied
    // synchronously if retained.
    AutonomousOrbitBranchDecision (*on_certified_point)(
        void *user_context,
        const AutonomousOrbitBranchPoint &point,
        const AutonomousOrbitResult &orbit,
        char *error_message,
        std::size_t error_capacity) noexcept = nullptr;
};

struct AutonomousOrbitBranchResult {
    AutonomousOrbitBranchStatus status = AutonomousOrbitBranchStatus::invalid_input;
    AutonomousOrbitStatus last_solver_status = AutonomousOrbitStatus::success;
    bool has_certified_point = false;
    std::size_t accepted_point_count = 0;
    std::size_t accepted_palc_step_count = 0;
    std::size_t retry_count = 0;
    double last_angular_frequency_rad_s = 0.0;
    double last_current_density_a_per_m2 = 0.0;
    double frequency_scale_rad_s = 0.0;
    double current_scale_a_per_m2 = 0.0;
    double last_accepted_arc_step = 0.0;
    double next_arc_step = 0.0;
    double cumulative_arclength = 0.0;
    std::vector<AutonomousOrbitCurrentFoldBracket> current_fold_brackets;
    std::array<char, 512> message{};
};

AutonomousOrbitStatus solve_autonomous_orbit_at_current(
    const AutonomousOrbitProblem &problem,
    const double *seed_m_aos,
    double current_density_a_per_m2,
    double frequency_seed_rad_s,
    AutonomousOrbitResult *out_result,
    char *error_message,
    std::size_t error_capacity) noexcept;

// Solves both fixed-current anchors independently before publishing either point,
// sets common frequency/current scales from the solved anchors, then phase-aligns
// the second anchor to the first, rebuilds its output samples and repeats full
// independent certification before publication. It follows the branch in the oriented
// normalized state [q, omega/omega_scale, J/current_scale].
// Anchor currents must be finite, nonzero, distinct, and have the same sign.
// Attempts are reported as 1 + retries; branch summary retries are their sum.
// Each branch accepts exactly policy.max_steps PALC correctors or returns a
// non-success status. The callback may continue or report an error; it cannot
// terminate a branch early. Use solve_autonomous_orbit_at_current for max_steps=0.
AutonomousOrbitBranchResult continue_autonomous_current_branch(
    const AutonomousOrbitProblem &problem,
    const double *first_seed_m_aos,
    double first_current_density_a_per_m2,
    double first_frequency_seed_rad_s,
    const double *second_seed_m_aos,
    double second_current_density_a_per_m2,
    double second_frequency_seed_rad_s,
    const AutonomousOrbitBranchPolicy &policy,
    const AutonomousOrbitBranchCallbacks &callbacks) noexcept;

} // namespace fullmag::fem::fd
