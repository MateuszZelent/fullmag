#include "cpu/frequency_domain/nonlinear/conservative_orbit_branch.hpp"

#include <algorithm>
#include <cmath>
#include <cstdio>
#include <new>
#include <utility>

namespace fullmag::fem::fd {
namespace {

constexpr double kMaximumPolicyArcStep = 2.0;
constexpr double kAcceptedStepGrowth = 1.25;
constexpr double kRetryStepReduction = 0.5;

void set_message(ConservativeOrbitBranchResult &result, const char *message) noexcept
{
    std::snprintf(result.message.data(), result.message.size(), "%s",
                  message != nullptr ? message : "");
}

void set_solver_message(
    ConservativeOrbitBranchResult &result,
    ConservativeOrbitStatus status,
    const char *message) noexcept
{
    result.last_solver_status = status;
    std::snprintf(
        result.message.data(), result.message.size(),
        "solver status %d: %s", static_cast<int>(status),
        message != nullptr && message[0] != '\0'
            ? message
            : "solver returned no diagnostic");
}

bool fingerprint_is_zero(
    const ConservativeOrbitPhysicsFingerprint &fingerprint) noexcept
{
    return std::all_of(fingerprint.begin(), fingerprint.end(),
                       [](std::uint8_t value) { return value == 0u; });
}

bool cancellation_requested(
    const ConservativeOrbitBranchCallbacks &callbacks) noexcept
{
    return callbacks.cancel_requested != nullptr &&
        callbacks.cancel_requested(callbacks.user_context);
}

bool retryable_solver_status(
    ConservativeOrbitStatus status,
    const ConservativeOrbitResult &candidate) noexcept
{
    return candidate.retryable_palc_failure &&
        (status == ConservativeOrbitStatus::nonlinear_solve_failed ||
         status == ConservativeOrbitStatus::residual_rejected);
}

bool solver_failure_is_callback(ConservativeOrbitStatus status) noexcept
{
    return status == ConservativeOrbitStatus::callback_failed;
}

bool solver_failure_is_input(ConservativeOrbitStatus status) noexcept
{
    return status == ConservativeOrbitStatus::invalid_input;
}

bool valid_policy(const ConservativeOrbitBranchPolicy &policy) noexcept
{
    return std::isfinite(policy.second_action_j_s) && policy.second_action_j_s > 0.0 &&
        std::isfinite(policy.min_arc_step) && policy.min_arc_step > 0.0 &&
        std::isfinite(policy.initial_arc_step) &&
        policy.initial_arc_step >= policy.min_arc_step &&
        std::isfinite(policy.max_arc_step) &&
        policy.max_arc_step >= policy.initial_arc_step &&
        policy.max_arc_step <= kMaximumPolicyArcStep &&
        policy.max_steps > 0u && policy.max_steps <= 10000u;
}

bool action_targets_are_distinct(double first, double second) noexcept
{
    if (!std::isfinite(first) || first <= 0.0 || !std::isfinite(second) || second <= 0.0) {
        return false;
    }
    const double scale = std::max(std::abs(first), std::abs(second));
    return std::abs(first - second) > 1.0e-12 * scale;
}

} // namespace

ConservativeOrbitBranchResult continue_conservative_orbit_branch(
    const ConservativeOrbitProblem &problem,
    const ConservativeOrbitBranchPolicy &policy,
    const ConservativeOrbitBranchCallbacks &callbacks) noexcept
{
    ConservativeOrbitBranchResult result{};
    if (cancellation_requested(callbacks)) {
        result.status = ConservativeOrbitBranchStatus::cancelled;
        set_message(result, "branch cancelled before solving or publishing any point");
        return result;
    }
    if (callbacks.on_certified_point == nullptr) {
        result.status = ConservativeOrbitBranchStatus::invalid_input;
        set_message(result, "branch driver requires an on_certified_point callback");
        return result;
    }
    if (!valid_policy(policy)) {
        result.status = ConservativeOrbitBranchStatus::invalid_input;
        set_message(result,
                    "branch policy requires a positive second action and ordered finite arc-step bounds");
        return result;
    }
    if (fingerprint_is_zero(problem.physics_fingerprint)) {
        result.status = ConservativeOrbitBranchStatus::invalid_input;
        set_message(result,
                    "branch driver requires a nonzero fixed-physics SHA-256 fingerprint");
        return result;
    }

    result.next_arc_step = policy.initial_arc_step;
    try {
        auto publish = [&](const ConservativeOrbitResult &orbit,
                           ConservativeOrbitBranchPointKind kind,
                           double accepted_arc_step,
                           bool caller_may_complete,
                           bool *out_complete) noexcept -> bool {
            if (out_complete != nullptr) {
                *out_complete = false;
            }
            if (cancellation_requested(callbacks)) {
                result.status = ConservativeOrbitBranchStatus::cancelled;
                set_message(result, result.accepted_point_count == 0u
                    ? "branch cancelled before publishing the first certified point"
                    : "branch cancelled before publishing the next certified point");
                return false;
            }
            ConservativeOrbitBranchPoint point{};
            point.point_index = result.accepted_point_count;
            point.kind = kind;
            point.accepted_arc_step = accepted_arc_step;
            point.caller_may_complete = caller_may_complete;
            std::array<char, 512> callback_error{};
            const ConservativeOrbitBranchDecision decision =
                callbacks.on_certified_point(
                    callbacks.user_context, point, orbit,
                    callback_error.data(), callback_error.size());
            callback_error.back() = '\0';
            if (decision == ConservativeOrbitBranchDecision::callback_error) {
                result.status = ConservativeOrbitBranchStatus::callback_failed;
                set_message(result, callback_error[0] != '\0'
                    ? callback_error.data()
                    : "on_certified_point callback reported an error");
                return false;
            }
            if (decision == ConservativeOrbitBranchDecision::complete_at_point &&
                !caller_may_complete) {
                result.status = ConservativeOrbitBranchStatus::callback_failed;
                set_message(result,
                            "callback cannot complete the branch before the second fixed-action anchor");
                return false;
            }
            if (decision != ConservativeOrbitBranchDecision::continue_branch &&
                decision != ConservativeOrbitBranchDecision::complete_at_point) {
                result.status = ConservativeOrbitBranchStatus::callback_failed;
                set_message(result, "on_certified_point callback returned an unknown decision");
                return false;
            }
            result.has_certified_point = true;
            ++result.accepted_point_count;
            result.last_action_j_s = orbit.action_j_s;
            result.last_angular_frequency_rad_s = orbit.angular_frequency_rad_s;
            result.last_accepted_arc_step = accepted_arc_step;
            if (decision == ConservativeOrbitBranchDecision::complete_at_point) {
                result.status = ConservativeOrbitBranchStatus::completed;
                set_message(result, "caller completed the branch at a certified point");
                if (out_complete != nullptr) {
                    *out_complete = true;
                }
            }
            return true;
        };

        ConservativeOrbitResult first_anchor{};
        std::array<char, 512> solver_error{};
        ConservativeOrbitStatus solver_status = solve_conservative_orbit(
            problem, &first_anchor, solver_error.data(), solver_error.size());
        result.last_solver_status = solver_status;
        if (solver_status != ConservativeOrbitStatus::success || !first_anchor.certified) {
            result.status = solver_failure_is_input(solver_status)
                ? ConservativeOrbitBranchStatus::invalid_input
                : (solver_failure_is_callback(solver_status)
                    ? ConservativeOrbitBranchStatus::callback_failed
                    : ConservativeOrbitBranchStatus::incomplete);
            set_solver_message(result, solver_status, solver_error.data());
            return result;
        }
        bool caller_completed = false;
        if (!publish(first_anchor,
                     ConservativeOrbitBranchPointKind::first_fixed_action_anchor,
                     0.0, false, &caller_completed)) {
            return result;
        }

        if (cancellation_requested(callbacks)) {
            result.status = ConservativeOrbitBranchStatus::cancelled;
            set_message(result, "branch cancelled before solving the second fixed-action anchor");
            return result;
        }
        if (!action_targets_are_distinct(first_anchor.action_j_s, policy.second_action_j_s)) {
            result.status = ConservativeOrbitBranchStatus::invalid_input;
            set_message(result,
                        "second_action_j_s must differ from the certified first action");
            return result;
        }

        ConservativeOrbitProblem second_problem = problem;
        second_problem.seed_phase_count = first_anchor.seed_phase_count;
        second_problem.seed_m_aos = first_anchor.sampled_m_aos.data();
        second_problem.target_action_j_s = policy.second_action_j_s;
        ConservativeOrbitResult second_anchor{};
        solver_error.fill('\0');
        solver_status = solve_conservative_orbit(
            second_problem, &second_anchor, solver_error.data(), solver_error.size());
        result.last_solver_status = solver_status;
        if (solver_status != ConservativeOrbitStatus::success || !second_anchor.certified) {
            result.status = solver_failure_is_input(solver_status)
                ? ConservativeOrbitBranchStatus::invalid_input
                : (solver_failure_is_callback(solver_status)
                    ? ConservativeOrbitBranchStatus::callback_failed
                    : ConservativeOrbitBranchStatus::incomplete);
            set_solver_message(result, solver_status, solver_error.data());
            return result;
        }
        if (!action_targets_are_distinct(first_anchor.action_j_s, second_anchor.action_j_s)) {
            result.status = ConservativeOrbitBranchStatus::incomplete;
            set_message(result,
                        "second fixed-action solve did not produce an action distinct from the first anchor");
            return result;
        }
        solver_error.fill('\0');
        if (!publish(second_anchor,
                     ConservativeOrbitBranchPointKind::second_fixed_action_anchor,
                     0.0, true, &caller_completed)) {
            return result;
        }
        if (caller_completed) {
            return result;
        }

        ConservativeOrbitResult previous_anchor = std::move(first_anchor);
        ConservativeOrbitResult current_anchor = std::move(second_anchor);
        double arc_step = policy.initial_arc_step;
        result.next_arc_step = arc_step;
        while (result.accepted_palc_step_count < policy.max_steps) {
            if (cancellation_requested(callbacks)) {
                result.status = ConservativeOrbitBranchStatus::cancelled;
                set_message(result,
                            "branch cancelled between PALC steps; the last published point remains certified");
                return result;
            }
            ConservativeOrbitResult candidate{};
            solver_error.fill('\0');
            solver_status = correct_conservative_orbit_palc(
                problem, previous_anchor, current_anchor, arc_step,
                &candidate, solver_error.data(), solver_error.size());
            result.last_solver_status = solver_status;
            if (solver_status == ConservativeOrbitStatus::success && candidate.certified) {
                if (!publish(candidate,
                             ConservativeOrbitBranchPointKind::palc_corrector,
                             arc_step, true, &caller_completed)) {
                    return result;
                }
                ++result.accepted_palc_step_count;
                if (caller_completed) {
                    return result;
                }
                previous_anchor = std::move(current_anchor);
                current_anchor = std::move(candidate);
                arc_step = std::min(policy.max_arc_step,
                                    arc_step * kAcceptedStepGrowth);
                result.next_arc_step = arc_step;
                continue;
            }
            if (solver_status == ConservativeOrbitStatus::success && !candidate.certified) {
                result.status = ConservativeOrbitBranchStatus::incomplete;
                set_message(result,
                            "PALC corrector returned success without a certified orbit");
                return result;
            }
            if (!retryable_solver_status(solver_status, candidate)) {
                result.status = solver_failure_is_input(solver_status)
                    ? ConservativeOrbitBranchStatus::invalid_input
                    : (solver_failure_is_callback(solver_status)
                        ? ConservativeOrbitBranchStatus::callback_failed
                        : ConservativeOrbitBranchStatus::incomplete);
                set_solver_message(result, solver_status, solver_error.data());
                return result;
            }

            const double reduced_step = std::max(
                policy.min_arc_step, arc_step * kRetryStepReduction);
            if (arc_step <= policy.min_arc_step || reduced_step >= arc_step) {
                result.status = ConservativeOrbitBranchStatus::incomplete;
                result.next_arc_step = arc_step;
                result.last_solver_status = solver_status;
                std::snprintf(
                    result.message.data(), result.message.size(),
                    "PALC reached min_arc_step %.6g after solver status %d: %s",
                    policy.min_arc_step, static_cast<int>(solver_status),
                    solver_error[0] != '\0'
                        ? solver_error.data()
                        : "solver returned no diagnostic");
                return result;
            }
            arc_step = reduced_step;
            result.next_arc_step = arc_step;
            ++result.retry_count;
            // Both anchors remain unchanged: retry this continuation segment
            // with only a shorter pseudo-arclength translation.
        }
        result.status = ConservativeOrbitBranchStatus::incomplete;
        result.next_arc_step = arc_step;
        std::snprintf(
            result.message.data(), result.message.size(),
            "PALC reached max_steps=%zu without caller completion after solver status %d: %s",
            policy.max_steps, static_cast<int>(result.last_solver_status),
            solver_error[0] != '\0'
                ? solver_error.data()
                : "last correction was certified successfully");
        return result;
    } catch (const std::bad_alloc &) {
        result.status = ConservativeOrbitBranchStatus::incomplete;
        set_message(result, "allocation failed while advancing the streamed PALC branch");
        return result;
    } catch (...) {
        result.status = ConservativeOrbitBranchStatus::incomplete;
        set_message(result, "unexpected failure while advancing the streamed PALC branch");
        return result;
    }
}

} // namespace fullmag::fem::fd
