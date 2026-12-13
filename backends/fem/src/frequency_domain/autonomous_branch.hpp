#pragma once

#include "cpu/frequency_domain/nonlinear/autonomous_orbit.hpp"

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdio>

namespace fullmag::fem::fd::autonomous_branch {

inline std::int32_t direction_of(double delta) noexcept
{
    return delta > 0.0 ? 1 : (delta < 0.0 ? -1 : 0);
}

inline void set_branch_message(
    AutonomousOrbitBranchResult &result, const char *message) noexcept
{
    std::snprintf(result.message.data(), result.message.size(), "%s",
        message != nullptr ? message : "");
}

inline void set_branch_solver_message(
    AutonomousOrbitBranchResult &result,
    AutonomousOrbitStatus status,
    const char *message) noexcept
{
    result.last_solver_status = status;
    if (message != nullptr && message[0] != '\0') {
        set_branch_message(result, message);
    } else {
        set_branch_message(result, "autonomous PALC point failed without a diagnostic message");
    }
}

inline bool branch_interrupted(
    const AutonomousOrbitProblem &problem,
    const AutonomousOrbitBranchCallbacks &callbacks) noexcept
{
    return (problem.should_interrupt != nullptr &&
            problem.should_interrupt(problem.interrupt_user_context)) ||
        (callbacks.cancel_requested != nullptr &&
            callbacks.cancel_requested(callbacks.user_context));
}

inline bool valid_policy(const AutonomousOrbitBranchPolicy &p) noexcept {
    return p.min_arc_step > 0.0 && p.min_arc_step <= p.initial_arc_step &&
        p.initial_arc_step <= p.max_arc_step && p.max_arc_step <= 2.0 &&
        p.max_steps > 0 && p.max_steps <= 10000;
}

// Keep the same physical summary, fold brackets and streaming semantics
// for both solvers. Only two scalar points are needed for a discrete turn.
struct Publication {
    const AutonomousOrbitProblem &problem;
    const AutonomousOrbitBranchCallbacks &callbacks;
    AutonomousOrbitBranchResult &result;
    double older_current = 0.0;
    double older_arclength = 0.0;

    bool accept(const AutonomousOrbitResult &orbit, double step, std::size_t retries) {
        if (branch_interrupted(problem, callbacks)) {
            result.status = AutonomousOrbitBranchStatus::cancelled;
            result.last_solver_status = AutonomousOrbitStatus::cancelled;
            set_branch_message(result, "2C continuation was cancelled before publishing a certified point");
            return false;
        }
        const auto i = result.accepted_point_count;
        const double current = orbit.current_density_a_per_m2;
        const double previous = result.last_current_density_a_per_m2;
        const double cumulative = result.cumulative_arclength + step;
        if (i && (!(cumulative > result.cumulative_arclength) || !std::isfinite(cumulative))) {
            result.status = AutonomousOrbitBranchStatus::incomplete;
            set_branch_message(result, "2C PALC step cannot advance cumulative arclength in FP64");
            return false;
        }
        AutonomousOrbitBranchPoint point{};
        point.point_index = i;
        point.accepted_palc_step = i > 1 ? i - 1 : 0;
        point.kind = i == 0 ? AutonomousOrbitPointKind::first_fixed_current_anchor
            : i == 1 ? AutonomousOrbitPointKind::second_fixed_current_anchor
                     : AutonomousOrbitPointKind::palc_corrector;
        point.accepted_arc_step = step;
        point.cumulative_arclength = cumulative;
        point.current_direction = i ? direction_of(current - previous) : 0;
        point.attempt_count = 1u + retries;
        point.retry_count = retries;
        if (i >= 2 && direction_of(previous - older_current) * point.current_direction < 0) {
            point.has_current_fold_bracket = true;
            auto &fold = point.current_fold_bracket;
            fold.kind = previous > older_current
                ? AutonomousOrbitCurrentFoldKind::local_maximum
                : AutonomousOrbitCurrentFoldKind::local_minimum;
            fold.left_point_index = i-2;
            fold.turning_point_index = i-1;
            fold.right_point_index = i;
            fold.arclength_lower = older_arclength;
            fold.arclength_upper = cumulative;
            fold.current_lower_a_per_m2 = std::min({older_current, previous, current});
            fold.current_upper_a_per_m2 = std::max({older_current, previous, current});
        }
        std::array<char, 512> diagnostic{};
        if (callbacks.on_certified_point(callbacks.user_context, point, orbit,
                diagnostic.data(), diagnostic.size()) != AutonomousOrbitBranchDecision::continue_branch) {
            result.status = AutonomousOrbitBranchStatus::callback_failed;
            result.last_solver_status = AutonomousOrbitStatus::callback_failed;
            set_branch_message(result, diagnostic[0] ? diagnostic.data() :
                "2C certified-point callback reported an error");
            return false;
        }
        older_current = previous;
        older_arclength = result.cumulative_arclength;
        result.has_certified_point = true;
        result.last_solver_status = AutonomousOrbitStatus::success;
        ++result.accepted_point_count;
        result.accepted_palc_step_count = point.accepted_palc_step;
        result.last_angular_frequency_rad_s = orbit.angular_frequency_rad_s;
        result.last_current_density_a_per_m2 = current;
        result.cumulative_arclength = cumulative;
        result.last_accepted_arc_step = step;
        if (point.has_current_fold_bracket) {
            result.current_fold_brackets.push_back(point.current_fold_bracket);
        }
        return true;
    }
};

} // namespace fullmag::fem::fd::autonomous_branch
