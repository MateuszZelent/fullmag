#pragma once

#include "cpu/frequency_domain/nonlinear/conservative_orbit.hpp"

#include <array>
#include <cstddef>

namespace fullmag::fem::fd {

enum class ConservativeOrbitBranchStatus {
    completed,
    cancelled,
    callback_failed,
    incomplete,
    invalid_input,
};

enum class ConservativeOrbitBranchPointKind {
    first_fixed_action_anchor,
    second_fixed_action_anchor,
    palc_corrector,
};

enum class ConservativeOrbitBranchDecision {
    continue_branch,
    complete_at_point,
    callback_error,
};

struct ConservativeOrbitBranchPolicy {
    // The first action is problem.target_action_j_s. Zero retains the existing
    // fixed-action API's seed-derived action behavior.
    double second_action_j_s = 0.0;
    double initial_arc_step = 0.02;
    double min_arc_step = 1.0e-5;
    double max_arc_step = 0.15;
    std::size_t max_steps = 60;
};

struct ConservativeOrbitBranchPoint {
    // Zero-based and assigned only when a certified point is published.
    std::size_t point_index = 0;
    ConservativeOrbitBranchPointKind kind =
        ConservativeOrbitBranchPointKind::first_fixed_action_anchor;
    // Zero for fixed-action anchors; the accepted PALC step for corrector points.
    double accepted_arc_step = 0.0;
    // Completion is enabled after both fixed-action anchors exist.
    bool caller_may_complete = false;
};

struct ConservativeOrbitBranchCallbacks {
    void *user_context = nullptr;
    bool (*cancel_requested)(void *user_context) noexcept = nullptr;
    // Invoked sequentially after certification and only if cancellation is not
    // active. Consume or copy the orbit synchronously; its buffers are temporary.
    ConservativeOrbitBranchDecision (*on_certified_point)(
        void *user_context,
        const ConservativeOrbitBranchPoint &point,
        const ConservativeOrbitResult &orbit,
        char *error_message,
        std::size_t error_capacity) noexcept = nullptr;
};

struct ConservativeOrbitBranchResult {
    ConservativeOrbitBranchStatus status = ConservativeOrbitBranchStatus::invalid_input;
    ConservativeOrbitStatus last_solver_status = ConservativeOrbitStatus::success;
    bool has_certified_point = false;
    std::size_t accepted_point_count = 0;
    std::size_t accepted_palc_step_count = 0;
    std::size_t retry_count = 0;
    double last_action_j_s = 0.0;
    double last_angular_frequency_rad_s = 0.0;
    double last_accepted_arc_step = 0.0;
    double next_arc_step = 0.0;
    std::array<char, 512> message{};
};

// Runs one fixed-k conservative branch without a C ABI for Fourier data.
// It solves and publishes the first problem point and the explicit second
// fixed-action point, then applies PALC correctors. It retains only the two
// current anchors and one candidate; the callback receives every certified
// point sequentially and must persist it if the full branch is needed later.
// Cancellation is polled before work and before publication, but cannot
// interrupt an in-flight fixed-action solve or SNES corrector. The driver does
// not change harmonic count K or re-anchor the Lambert chart; those limits are
// reported through the incomplete status and last solver diagnostic.
ConservativeOrbitBranchResult continue_conservative_orbit_branch(
    const ConservativeOrbitProblem &problem,
    const ConservativeOrbitBranchPolicy &policy,
    const ConservativeOrbitBranchCallbacks &callbacks) noexcept;

} // namespace fullmag::fem::fd
