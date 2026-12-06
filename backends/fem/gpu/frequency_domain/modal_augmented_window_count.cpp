#include "gpu/frequency_domain/modal_augmented_window_count.hpp"

#include "gpu/frequency_domain/modal_augmented_pencil.hpp"
#include "gpu/frequency_domain/modal_augmented_ritz.hpp"

#include <cmath>
#include <cstring>
#include <limits>
#include <memory>

namespace fullmag::fem::frequency_domain::gpu {

namespace {

template <typename Assemble>
std::optional<AugmentedWindowCount> count_airbox_augmented_window(
    const PoissonAirboxEigenBlockProblem &problem, double mass_scale,
    double angular_frequency_scale, double lower_hz, double upper_hz,
    Assemble assemble, AugmentedWindowInertiaCache &inertia_cache, const char **failure,
    AugmentedModalGpuSession *external_session)
{
    if (!failure) {
        return std::nullopt;
    }
    *failure = nullptr;
    if (!std::isfinite(lower_hz) || lower_hz < 0.0 || !std::isfinite(upper_hz) || upper_hz <= lower_hz ||
        !std::isfinite(angular_frequency_scale) || angular_frequency_scale <= 0.0 ||
        !std::isfinite(mass_scale) || mass_scale <= 0.0 ||
        !std::isfinite(problem.residual_tolerance) || problem.residual_tolerance <= 0.0 ||
        problem.phi_dof_count > std::numeric_limits<int>::max()) {
        *failure = "cudss_window_invalid_configuration";
        return std::nullopt;
    }
    constexpr double tau = 6.283185307179586476925286766559;
    const auto cancelled = [&] {
        return problem.cancel_requested && problem.cancel_requested(problem.cancel_user_data) != 0;
    };
    std::unique_ptr<AugmentedModalGpuSession> owned_session;
    AugmentedModalGpuSession *active_session = external_session;
    const auto sync_session_counts = [&] {
        if (active_session != nullptr) {
            inertia_cache.analysis_count = active_session->analysis_count();
            inertia_cache.factorization_count = active_session->factorization_count();
            inertia_cache.warm_solve_count = active_session->warm_solve_count();
        }
    };
    const auto close_owned_session = [&]() -> bool {
        sync_session_counts();
        if (owned_session != nullptr) {
            const bool closed = owned_session->close();
            owned_session.reset();
            active_session = nullptr;
            if (!closed) {
                *failure = "cudss_window_factor_release_failed";
                return false;
            }
        }
        return true;
    };
    const auto negative = [&](double frequency_hz) -> std::optional<int> {
        if (cancelled()) {
            *failure = "cudss_window_cancelled";
            return std::nullopt;
        }
        const double coefficient = (frequency_hz / angular_frequency_scale) * tau * mass_scale;
        if (!std::isfinite(coefficient)) {
            *failure = "cudss_window_invalid_pencil";
            return std::nullopt;
        }
        const auto cached = inertia_cache.negative_by_scaled_shift.find(coefficient);
        if (cached != inertia_cache.negative_by_scaled_shift.end()) {
            ++inertia_cache.reused_probes;
            return cached->second;
        }
        auto pencil = assemble(coefficient);
        if (!pencil) {
            *failure = "cudss_window_invalid_pencil";
            return std::nullopt;
        }
        if (active_session == nullptr) {
            owned_session = AugmentedModalGpuSession::create(failure);
            if (!owned_session) {
                if (*failure == nullptr) {
                    *failure = "cudss_window_inertia_stream_failed";
                }
                return std::nullopt;
            }
            active_session = owned_session.get();
        }
        // Inertia-only probe: persists cudssHandle + CUDSS_PHASE_ANALYSIS and
        // skips warm_solve completely.
        const auto result = active_session->factor_inertia_probe(*pencil, failure);
        sync_session_counts();
        if (!result) {
            if (*failure == nullptr) {
                *failure = "cudss_window_inertia_unavailable_or_perturbed";
            }
            return std::nullopt;
        }
        inertia_cache.negative_by_scaled_shift.emplace(coefficient, *result);
        return result;
    };

    const auto is_perturbed_or_singular = [](const char *reason) noexcept {
        return reason != nullptr &&
            (std::strcmp(reason, "cudss_window_inertia_unavailable_or_perturbed") == 0 ||
             std::strcmp(reason, "cudss_factorization_info_failed") == 0);
    };

    const auto probe_with_jitter = [&](double base_hz, double guard_hz, int direction) -> std::optional<int> {
        // Try exact point first; if cuDSS reports a perturbed pivot or singular
        // factor (e.g. stretched thin-film+airbox mesh or pole proximity), jitter
        // slightly inside the guard band before giving up (R-4).
        constexpr double jitter_factors[4] = {1.0, 1.5, 2.0, 0.75};
        for (double factor : jitter_factors) {
            const double probe_hz = std::max(0.0, base_hz + static_cast<double>(direction) * factor * guard_hz);
            const char *probe_fail = nullptr;
            const auto value = negative(probe_hz);
            if (value) {
                return value;
            }
            probe_fail = *failure;
            if (!is_perturbed_or_singular(probe_fail)) {
                return std::nullopt;
            }
            *failure = nullptr;
        }
        *failure = "cudss_window_inertia_unavailable_or_perturbed";
        return std::nullopt;
    };

    const int phi_count = static_cast<int>(problem.phi_dof_count);
    const auto guarded = [&](double edge_hz) -> std::optional<int> {
        const double relative_guard = std::max(problem.residual_tolerance,
                                                64.0 * std::numeric_limits<double>::epsilon());
        if (edge_hz == 0.0) {
            const auto at_zero = negative(0.0);
            if (at_zero) {
                return at_zero;
            }
            if (!is_perturbed_or_singular(*failure)) {
                return std::nullopt;
            }
            // Goldstone zero-mode singularity at exact f=0: probe tiny positive
            // floor to skip the zero mode and count strictly positive modes (R-2).
            *failure = nullptr;
            const double floor_hz = std::max(
                1.0e-12 * upper_hz,
                64.0 * std::numeric_limits<double>::epsilon() * angular_frequency_scale / tau);
            return probe_with_jitter(floor_hz, 0.25 * floor_hz, +1);
        }
        const double guard_hz = relative_guard * edge_hz;
        const auto below = probe_with_jitter(edge_hz, guard_hz, -1);
        if (!below) {
            return std::nullopt;
        }
        const auto above = probe_with_jitter(edge_hz, guard_hz, +1);
        if (!above) {
            return std::nullopt;
        }
        if (*below != *above) {
            *failure = "cudss_window_endpoint_indeterminate";
            return std::nullopt;
        }
        return below;
    };

    // R-2: Never require n_-(H_0) == N_phi for windows with f_lo > 0.
    // Computing counts relative to n_-(H_{f_lo}) skips a redundant f=0 probe and
    // prevents Goldstone zero modes or soft slightly-negative modes at f=0 from
    // aborting high-frequency windows (critical for near-compensated CoFeB!).
    const auto lower = guarded(lower_hz);
    if (!lower) {
        (void)close_owned_session();
        return std::nullopt;
    }
    const auto upper = guarded(upper_hz);
    if (!upper) {
        (void)close_owned_session();
        return std::nullopt;
    }
    if (!close_owned_session()) {
        return std::nullopt;
    }
    const int baseline_origin = lower_hz == 0.0 ? *lower : phi_count;
    if (*lower < phi_count || *upper < *lower ||
        static_cast<std::uint64_t>(*upper - *lower) > problem.q_dof_count) {
        *failure = "cudss_window_inertia_not_monotonic";
        return std::nullopt;
    }
    return AugmentedWindowCount{baseline_origin, *lower, *upper};
}

} // namespace

std::optional<AugmentedWindowCount> count_open_airbox_augmented_window(
    const PoissonAirboxEigenBlockProblem &problem, double operator_scale, double mass_scale,
    double angular_frequency_scale, double mu0, double lower_hz, double upper_hz,
    AugmentedWindowInertiaCache &inertia_cache, const char **failure,
    AugmentedModalGpuSession *session)
{
    return count_airbox_augmented_window(
        problem, mass_scale, angular_frequency_scale, lower_hz, upper_hz,
        [&](double coefficient) {
            return assemble_open_airbox_augmented_pencil(problem, operator_scale, coefficient, mu0);
        }, inertia_cache, failure, session);
}

std::optional<AugmentedWindowCount> count_k0_airbox_augmented_window(
    const PoissonAirboxEigenBlockProblem &problem, double operator_scale, double mass_scale,
    double angular_frequency_scale, double mu0, double lower_hz, double upper_hz,
    AugmentedWindowInertiaCache &inertia_cache, const char **failure,
    AugmentedModalGpuSession *session)
{
    return count_airbox_augmented_window(
        problem, mass_scale, angular_frequency_scale, lower_hz, upper_hz,
        [&](double coefficient) {
            return assemble_k0_airbox_augmented_pencil(problem, operator_scale, coefficient, mu0);
        }, inertia_cache, failure, session);
}

std::optional<AugmentedWindowCount> count_floquet_airbox_augmented_window(
    const PoissonAirboxEigenBlockProblem &problem, const FloquetAirboxAugmentedPencilView &blocks,
    double operator_scale, double mass_scale, double angular_frequency_scale, double mu0,
    double lower_hz, double upper_hz, AugmentedWindowInertiaCache &inertia_cache, const char **failure,
    AugmentedModalGpuSession *session)
{
    return count_airbox_augmented_window(
        problem, mass_scale, angular_frequency_scale, lower_hz, upper_hz,
        [&](double coefficient) {
            return assemble_floquet_airbox_augmented_pencil(blocks, operator_scale, coefficient, mu0);
        }, inertia_cache, failure, session);
}

} // namespace fullmag::fem::frequency_domain::gpu
