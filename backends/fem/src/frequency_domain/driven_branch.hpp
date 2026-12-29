#pragma once

#include "cpu/frequency_domain/nonlinear/driven_orbit.hpp"

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdio>
#include <exception>
#include <limits>
#include <new>
#include <utility>
#include <vector>

namespace fullmag::fem::fd::driven_branch {

// Common continuation policy only. The caller supplies the complete fixed
// and bordered solvers, including the independent full-vector certificates.
// The state of a device corrector remains resident between these calls.
inline std::size_t coefficient_index(
    std::size_t mode, std::size_t spin, std::size_t component,
    std::size_t spin_count) noexcept
{
    return 2u * (mode * spin_count + spin) + component;
}

inline bool poll_interruption(const DrivenOrbitProblem &problem) noexcept
{
    return problem.should_interrupt != nullptr &&
        problem.should_interrupt(problem.interrupt_user_context);
}

inline int frequency_direction(double delta) noexcept
{
    return delta > 0.0 ? 1 : (delta < 0.0 ? -1 : 0);
}

inline double weighted_branch_distance(
    const DrivenOrbitProblem &problem,
    const DrivenOrbitResult &left,
    const DrivenOrbitResult &right,
    double frequency_scale) noexcept
{
    double total_weight = 0.0;
    for (std::size_t spin = 0u; spin < problem.spin_count; ++spin) {
        total_weight += problem.spin_action_j_s[spin];
    }
    if (!std::isfinite(total_weight) || total_weight <= 0.0 ||
        left.q_coefficients_aos.size() != right.q_coefficients_aos.size()) {
        return std::numeric_limits<double>::infinity();
    }
    double norm_sq = std::pow(
        (right.angular_frequency_rad_s - left.angular_frequency_rad_s) / frequency_scale, 2.0);
    const std::size_t mode_count = 2u * problem.harmonics + 1u;
    for (std::size_t mode = 0u; mode < mode_count; ++mode) {
        for (std::size_t spin = 0u; spin < problem.spin_count; ++spin) {
            const double weight = problem.spin_action_j_s[spin] / total_weight;
            for (std::size_t component = 0u; component < 2u; ++component) {
                const std::size_t index = coefficient_index(
                    mode, spin, component, problem.spin_count);
                const double delta = right.q_coefficients_aos[index] -
                    left.q_coefficients_aos[index];
                norm_sq += weight * delta * delta;
            }
        }
    }
    return norm_sq >= 0.0 && std::isfinite(norm_sq)
        ? std::sqrt(norm_sq)
        : std::numeric_limits<double>::infinity();
}

inline bool branch_cancelled(const DrivenOrbitBranchCallbacks &callbacks) noexcept
{
    return callbacks.cancel_requested != nullptr &&
        callbacks.cancel_requested(callbacks.user_context);
}

inline void set_branch_message(DrivenOrbitBranchResult &result, const char *message) noexcept
{
    std::snprintf(result.message.data(), result.message.size(), "%s",
                  message != nullptr ? message : "");
}

inline void set_branch_solver_message(
    DrivenOrbitBranchResult &result,
    DrivenOrbitStatus status,
    const char *message) noexcept
{
    result.last_solver_status = status;
    std::snprintf(result.message.data(), result.message.size(),
        "solver status %d: %s", static_cast<int>(status),
        message != nullptr && message[0] != '\0'
            ? message : "solver returned no diagnostic");
}

inline bool is_retryable(DrivenOrbitStatus status) noexcept
{
    return status == DrivenOrbitStatus::nonlinear_solve_failed ||
        status == DrivenOrbitStatus::residual_rejected;
}

inline DrivenOrbitBranchStatus branch_status_for_solver(DrivenOrbitStatus status) noexcept
{
    switch (status) {
    case DrivenOrbitStatus::invalid_input: return DrivenOrbitBranchStatus::invalid_input;
    case DrivenOrbitStatus::cancelled: return DrivenOrbitBranchStatus::cancelled;
    case DrivenOrbitStatus::callback_failed: return DrivenOrbitBranchStatus::callback_failed;
    case DrivenOrbitStatus::success:
    case DrivenOrbitStatus::nonlinear_solve_failed:
    case DrivenOrbitStatus::residual_rejected: return DrivenOrbitBranchStatus::incomplete;
    }
    return DrivenOrbitBranchStatus::incomplete;
}

template <class Resolve, class Fixed, class Arc>
DrivenOrbitBranchResult run(
    const DrivenOrbitProblem &problem,
    const DrivenOrbitBranchPolicy &policy,
    const DrivenOrbitBranchCallbacks &callbacks,
    Resolve &&resolve,
    Fixed &&fixed,
    Arc &&arc) noexcept
{
    DrivenOrbitBranchResult result{};
    if (branch_cancelled(callbacks)) {
        result.status = DrivenOrbitBranchStatus::cancelled;
        set_branch_message(result, "driven response branch cancelled before solving any point");
        return result;
    }
    if (callbacks.on_certified_point == nullptr) {
        result.status = DrivenOrbitBranchStatus::invalid_input;
        set_branch_message(result, "driven response branch requires an on_certified_point callback");
        return result;
    }
    if (!std::isfinite(policy.first_frequency_rad_s) || policy.first_frequency_rad_s <= 0.0 ||
        !std::isfinite(policy.second_frequency_rad_s) || policy.second_frequency_rad_s <= 0.0 ||
        policy.second_frequency_rad_s == policy.first_frequency_rad_s ||
        policy.drive_ramp_steps == 0u || policy.drive_ramp_steps > 10000u ||
        !std::isfinite(policy.min_arc_step) || policy.min_arc_step <= 0.0 ||
        !std::isfinite(policy.initial_arc_step) ||
        policy.initial_arc_step < policy.min_arc_step ||
        !std::isfinite(policy.max_arc_step) ||
        policy.max_arc_step < policy.initial_arc_step ||
        policy.max_arc_step > 2.0 || policy.max_steps == 0u ||
        policy.max_steps > 10000u) {
        result.status = DrivenOrbitBranchStatus::invalid_input;
        set_branch_message(result,
            "branch policy requires distinct positive anchors, 1..10000 drive ramp steps, and ordered PALC limits");
        return result;
    }

    DrivenOrbitProblem resolved{};
    std::array<char, 512> solver_error{};
    if (!resolve(
            problem, &resolved,
            solver_error.data(), solver_error.size())) {
        result.status = DrivenOrbitBranchStatus::invalid_input;
        set_branch_message(result, solver_error.data());
        return result;
    }
    const double frequency_scale = std::max(
        policy.first_frequency_rad_s, policy.second_frequency_rad_s);
    result.next_arc_step = policy.initial_arc_step;

    auto publish = [&](const DrivenOrbitResult &orbit,
                       DrivenOrbitBranchPoint point,
                       bool *out_completed) -> bool {
        if (out_completed != nullptr) *out_completed = false;
        if (branch_cancelled(callbacks) || poll_interruption(resolved)) {
            result.status = DrivenOrbitBranchStatus::cancelled;
            set_branch_message(result,
                "driven response branch cancelled before publishing the next certified point");
            return false;
        }
        std::array<char, 512> callback_error{};
        const DrivenOrbitBranchDecision decision = callbacks.on_certified_point(
            callbacks.user_context, point, orbit,
            callback_error.data(), callback_error.size());
        callback_error.back() = '\0';
        if (decision == DrivenOrbitBranchDecision::callback_error) {
            result.status = DrivenOrbitBranchStatus::callback_failed;
            set_branch_message(result, callback_error[0] != '\0'
                ? callback_error.data() : "accepted-point callback reported an error");
            return false;
        }
        if (decision == DrivenOrbitBranchDecision::complete_at_point &&
            !point.caller_may_complete) {
            result.status = DrivenOrbitBranchStatus::callback_failed;
            set_branch_message(result,
                "callback cannot complete before both fixed-frequency full-drive anchors exist");
            return false;
        }
        if (decision != DrivenOrbitBranchDecision::continue_branch &&
            decision != DrivenOrbitBranchDecision::complete_at_point) {
            result.status = DrivenOrbitBranchStatus::callback_failed;
            set_branch_message(result, "accepted-point callback returned an unknown decision");
            return false;
        }
        result.has_certified_point = true;
        ++result.accepted_point_count;
        result.last_angular_frequency_rad_s = orbit.angular_frequency_rad_s;
        result.last_accepted_arc_step = point.accepted_arc_step;
        result.cumulative_arclength = point.cumulative_arclength;
        if (point.has_frequency_fold_bracket) {
            result.frequency_fold_brackets.push_back(point.frequency_fold_bracket);
        }
        if (decision == DrivenOrbitBranchDecision::complete_at_point) {
            result.status = DrivenOrbitBranchStatus::completed;
            set_branch_message(result, "caller completed the branch at a certified point");
            if (out_completed != nullptr) *out_completed = true;
        }
        return true;
    };

    DrivenOrbitResult first_anchor{};
    std::vector<double> ramp_seed;
    const double *seed_pointer = resolved.seed_m_aos;
    std::size_t seed_phase_count = resolved.seed_phase_count;
    try {
        constexpr std::size_t kMaxRampHalvings = 8u;
        const double base_drive_step = 1.0 / static_cast<double>(policy.drive_ramp_steps);
        double current_drive_scale = 0.0;
        for (std::size_t ramp = 0u; ramp <= policy.drive_ramp_steps; ++ramp) {
            const double target_drive_scale = ramp == policy.drive_ramp_steps
                ? 1.0
                : static_cast<double>(ramp) / static_cast<double>(policy.drive_ramp_steps);
            double local_step = ramp == 0u
                ? 0.0
                : std::min(base_drive_step, target_drive_scale - current_drive_scale);
            std::size_t halvings = 0u;
            std::size_t consecutive_successes = 0u;
            std::size_t segment_substeps = 0u;
            constexpr std::size_t kMaxSegmentSubsteps = 128u;
            while (true) {
                if (branch_cancelled(callbacks) || poll_interruption(resolved)) {
                    result.status = DrivenOrbitBranchStatus::cancelled;
                    set_branch_message(result, "branch cancelled during zero-to-full RF startup ramp");
                    return result;
                }
                const bool reaching_final =
                    ramp == policy.drive_ramp_steps &&
                    current_drive_scale + local_step >= target_drive_scale - 1.0e-15;
                const double drive_scale = ramp == 0u
                    ? 0.0
                    : (reaching_final
                           ? 1.0
                           : std::min(target_drive_scale, current_drive_scale + local_step));
                DrivenOrbitProblem ramp_problem = resolved;
                ramp_problem.seed_phase_count = seed_phase_count;
                ramp_problem.seed_m_aos = seed_pointer;
                ramp_problem.output_phase_count = reaching_final
                    ? resolved.output_phase_count
                    : seed_phase_count;
                DrivenOrbitResult ramp_result{};
                solver_error.fill('\0');
                const DrivenOrbitStatus solver_status = fixed(
                    ramp_problem, policy.first_frequency_rad_s, drive_scale,
                    &ramp_result, solver_error.data(), solver_error.size());
                result.last_solver_status = solver_status;
                if (solver_status == DrivenOrbitStatus::success && ramp_result.certified) {
                    const bool advanced = drive_scale > current_drive_scale + 1.0e-15;
                    current_drive_scale = drive_scale;
                    if (reaching_final) {
                        first_anchor = std::move(ramp_result);
                        break;
                    }
                    // Only a sample-seeded corrector needs a host copy. A
                    // resident device stepper carries its Fourier state forward.
                    ramp_seed = std::move(ramp_result.sampled_m_aos);
                    seed_pointer = ramp_seed.data();
                    seed_phase_count = ramp_result.output_phase_count;
                    if (ramp == 0u || current_drive_scale >= target_drive_scale - 1.0e-15) {
                        break;
                    }
                    if (advanced) {
                        halvings = 0u;
                        ++consecutive_successes;
                        ++segment_substeps;
                    }
                    if (segment_substeps >= kMaxSegmentSubsteps) {
                        result.status = DrivenOrbitBranchStatus::incomplete;
                        set_branch_message(
                            result,
                            "RF startup ramp exceeded maximum adaptive substep budget without reaching target drive scale");
                        return result;
                    }
                    const double grown_step = consecutive_successes >= 2u
                        ? std::min(base_drive_step, local_step * 2.0)
                        : local_step;
                    local_step = std::min(target_drive_scale - current_drive_scale, grown_step);
                    continue;
                }
                consecutive_successes = 0u;
                if (ramp > 0u && is_retryable(solver_status) && halvings < kMaxRampHalvings) {
                    const double reduced_step = local_step * 0.5;
                    if (reduced_step > 0.0 && current_drive_scale + reduced_step > current_drive_scale) {
                        local_step = reduced_step;
                        ++halvings;
                        ++result.retry_count;
                        continue;
                    }
                }
                result.status = branch_status_for_solver(solver_status);
                char ramp_diagnostic[sizeof(result.message)]{};
                std::snprintf(ramp_diagnostic, sizeof(ramp_diagnostic),
                    "RF startup ramp point %zu/%zu (drive_scale=%.6e, "
                    "omega=%.9e rad/s): %.350s",
                    ramp, policy.drive_ramp_steps, drive_scale,
                    policy.first_frequency_rad_s,
                    solver_error[0] != '\0' ? solver_error.data()
                                              : "solver returned no diagnostic");
                set_branch_solver_message(result, solver_status, ramp_diagnostic);
                return result;
            }
        }

        first_anchor.frequency_scale_rad_s = frequency_scale;
        DrivenOrbitBranchPoint first_point{};
        first_point.point_index = 0u;
        first_point.kind = DrivenOrbitPointKind::first_fixed_frequency_anchor;
        first_point.cumulative_arclength = 0.0;
        first_point.frequency_direction = 0;
        first_point.caller_may_complete = false;
        bool callback_completed = false;
        if (!publish(first_anchor, first_point, &callback_completed)) return result;
        if (callback_completed) return result;

        if (branch_cancelled(callbacks) || poll_interruption(resolved)) {
            result.status = DrivenOrbitBranchStatus::cancelled;
            set_branch_message(result, "branch cancelled before solving the second frequency anchor");
            return result;
        }
        DrivenOrbitProblem second_problem = resolved;
        second_problem.seed_phase_count = first_anchor.output_phase_count;
        second_problem.seed_m_aos = first_anchor.sampled_m_aos.data();
        DrivenOrbitResult current_anchor{};
        solver_error.fill('\0');
        DrivenOrbitStatus solver_status = fixed(
            second_problem, policy.second_frequency_rad_s, 1.0,
            &current_anchor, solver_error.data(), solver_error.size());
        result.last_solver_status = solver_status;
        if (solver_status != DrivenOrbitStatus::success || !current_anchor.certified) {
            result.status = branch_status_for_solver(solver_status);
            set_branch_solver_message(result, solver_status, solver_error.data());
            return result;
        }
        current_anchor.frequency_scale_rad_s = frequency_scale;
        const double anchor_distance = weighted_branch_distance(
            resolved, first_anchor, current_anchor, frequency_scale);
        if (!std::isfinite(anchor_distance) || anchor_distance <= 0.0) {
            result.status = DrivenOrbitBranchStatus::incomplete;
            set_branch_message(result, "fixed-frequency anchors have a zero or invalid weighted secant");
            return result;
        }
        DrivenOrbitBranchPoint second_point{};
        second_point.point_index = 1u;
        second_point.kind = DrivenOrbitPointKind::second_fixed_frequency_anchor;
        second_point.cumulative_arclength = anchor_distance;
        second_point.frequency_direction = frequency_direction(
            current_anchor.angular_frequency_rad_s - first_anchor.angular_frequency_rad_s);
        second_point.caller_may_complete = true;
        if (!publish(current_anchor, second_point, &callback_completed)) return result;
        if (callback_completed) return result;

        DrivenOrbitResult previous_anchor = std::move(first_anchor);
        double current_frequency = current_anchor.angular_frequency_rad_s;
        double current_arclength = anchor_distance;
        std::size_t current_index = 1u;
        // Preserve the last strictly nonzero frequency step across exact
        // zero-delta plateau steps so turning points are never missed.
        int last_nonzero_dir = second_point.frequency_direction;
        std::size_t last_nonzero_left_index = 0u;
        double last_nonzero_left_frequency = previous_anchor.angular_frequency_rad_s;
        double last_nonzero_left_arclength = 0.0;
        double arc_step = policy.initial_arc_step;
        result.next_arc_step = arc_step;

        while (result.accepted_palc_step_count < policy.max_steps) {
            if (branch_cancelled(callbacks) || poll_interruption(resolved)) {
                result.status = DrivenOrbitBranchStatus::cancelled;
                set_branch_message(result,
                    "branch cancelled between PALC steps; the last published point remains certified");
                return result;
            }
            const double candidate_arclength = current_arclength + arc_step;
            if (!(candidate_arclength > current_arclength) || !std::isfinite(candidate_arclength)) {
                result.status = DrivenOrbitBranchStatus::incomplete;
                set_branch_message(result, "PALC step cannot advance the cumulative arclength in FP64");
                return result;
            }
            DrivenOrbitResult candidate{};
            solver_error.fill('\0');
            solver_status = arc(
                resolved, previous_anchor, current_anchor, arc_step,
                &candidate, solver_error.data(), solver_error.size());
            result.last_solver_status = solver_status;
            if (solver_status == DrivenOrbitStatus::success && candidate.certified) {
                const std::size_t candidate_index = result.accepted_point_count;
                const double candidate_delta = candidate.angular_frequency_rad_s - current_frequency;
                DrivenOrbitBranchPoint point{};
                point.point_index = candidate_index;
                point.kind = DrivenOrbitPointKind::palc_corrector;
                point.accepted_arc_step = arc_step;
                point.cumulative_arclength = candidate_arclength;
                point.frequency_direction = frequency_direction(candidate_delta);
                point.caller_may_complete = true;
                if (last_nonzero_dir * point.frequency_direction < 0) {
                    DrivenOrbitFrequencyFoldBracket fold{};
                    fold.kind = last_nonzero_dir < 0
                        ? DrivenOrbitFoldKind::local_minimum
                        : DrivenOrbitFoldKind::local_maximum;
                    fold.left_point_index = last_nonzero_left_index;
                    fold.turning_point_index = current_index;
                    fold.right_point_index = candidate_index;
                    fold.arclength_lower = last_nonzero_left_arclength;
                    fold.arclength_upper = candidate_arclength;
                    fold.frequency_lower_rad_s = std::min({
                        last_nonzero_left_frequency, current_frequency,
                        candidate.angular_frequency_rad_s});
                    fold.frequency_upper_rad_s = std::max({
                        last_nonzero_left_frequency, current_frequency,
                        candidate.angular_frequency_rad_s});
                    point.has_frequency_fold_bracket = true;
                    point.frequency_fold_bracket = fold;
                }
                if (!publish(candidate, point, &callback_completed)) return result;
                ++result.accepted_palc_step_count;
                if (callback_completed) return result;

                if (point.frequency_direction != 0) {
                    last_nonzero_dir = point.frequency_direction;
                    last_nonzero_left_index = current_index;
                    last_nonzero_left_frequency = current_frequency;
                    last_nonzero_left_arclength = current_arclength;
                }
                previous_anchor = std::move(current_anchor);
                current_anchor = std::move(candidate);
                current_frequency = current_anchor.angular_frequency_rad_s;
                current_arclength = candidate_arclength;
                current_index = candidate_index;
                arc_step = std::min(policy.max_arc_step, arc_step * 1.25);
                result.next_arc_step = arc_step;
                continue;
            }
            if (solver_status == DrivenOrbitStatus::success && !candidate.certified) {
                result.status = DrivenOrbitBranchStatus::incomplete;
                set_branch_message(result, "PALC corrector returned success without full-LLG certification");
                return result;
            }
            if (solver_status == DrivenOrbitStatus::cancelled) {
                result.status = DrivenOrbitBranchStatus::cancelled;
                set_branch_solver_message(result, solver_status, solver_error.data());
                return result;
            }
            if (solver_status == DrivenOrbitStatus::callback_failed) {
                result.status = DrivenOrbitBranchStatus::callback_failed;
                set_branch_solver_message(result, solver_status, solver_error.data());
                return result;
            }
            if (solver_status == DrivenOrbitStatus::invalid_input || !is_retryable(solver_status)) {
                result.status = branch_status_for_solver(solver_status);
                set_branch_solver_message(result, solver_status, solver_error.data());
                return result;
            }
            const double reduced_step = std::max(policy.min_arc_step, arc_step * 0.5);
            if (!(reduced_step < arc_step)) {
                result.status = DrivenOrbitBranchStatus::incomplete;
                set_branch_solver_message(result, solver_status, solver_error.data());
                return result;
            }
            arc_step = reduced_step;
            result.next_arc_step = arc_step;
            ++result.retry_count;
        }
        result.status = DrivenOrbitBranchStatus::incomplete;
        set_branch_message(result, "branch reached its configured PALC step limit before caller completion");
        return result;
    } catch (const std::bad_alloc &) {
        result.status = DrivenOrbitBranchStatus::incomplete;
        set_branch_message(result, "allocation failed while continuing driven response branch");
        return result;
    } catch (const std::exception &exception) {
        result.status = DrivenOrbitBranchStatus::incomplete;
        set_branch_message(result, exception.what());
        return result;
    } catch (...) {
        result.status = DrivenOrbitBranchStatus::incomplete;
        set_branch_message(result, "unknown exception while continuing driven response branch");
        return result;
    }
}

} // namespace fullmag::fem::fd::driven_branch
