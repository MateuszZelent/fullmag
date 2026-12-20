#include "gpu/frequency_domain/modal_augmented_window.hpp"

#include "gpu/frequency_domain/modal_augmented_ritz.hpp"
#include "gpu/frequency_domain/modal_augmented_window_count.hpp"

#include <algorithm>
#include <chrono>
#include <cmath>
#include <cstring>
#include <limits>
#include <memory>

namespace fullmag::fem::frequency_domain::gpu {
namespace {

constexpr int projection_capacity = max_augmented_projected_dimension;
constexpr int preferred_single_shift_width = 8;
constexpr double two_pi = 6.283185307179586476925286766559;

struct SearchInterval {
    double lower;
    double upper;
    int negative_lower;
    int negative_upper;
    int depth;

    int mode_count() const noexcept { return negative_upper - negative_lower; }
};

double interior_guard(double edge, double backward_error)
{
    return std::max(backward_error, 64.0 * std::numeric_limits<double>::epsilon()) * edge;
}

bool vectors_are_collinear(
    const std::vector<std::complex<double>> &lhs,
    const std::vector<std::complex<double>> &rhs) noexcept
{
    if (lhs.size() != rhs.size() || lhs.empty()) {
        return false;
    }
    std::complex<double> dot{0.0, 0.0};
    double norm_l = 0.0;
    double norm_r = 0.0;
    for (std::size_t i = 0; i < lhs.size(); ++i) {
        dot += std::conj(lhs[i]) * rhs[i];
        norm_l += std::norm(lhs[i]);
        norm_r += std::norm(rhs[i]);
    }
    if (!(norm_l > 0.0 && norm_r > 0.0) || !std::isfinite(norm_l) || !std::isfinite(norm_r)) {
        return false;
    }
    const double cosine = std::abs(dot) / std::sqrt(norm_l * norm_r);
    return std::isfinite(cosine) && cosine > 0.999;
}

std::vector<PoissonAirboxModalEigenResult::AcceptedMode> accept_block(
    AugmentedRitzBlock &block, const SearchInterval &interval, double angular_scale,
    double residual_tol, std::size_t dimension)
{
    using Mode = PoissonAirboxModalEigenResult::AcceptedMode;
    std::vector<Mode> modes;
    if (dimension == 0 || block.vectors.size() % dimension != 0 ||
        block.vectors.size() / dimension != block.candidates.size()) {
        return modes;
    }
    const double width = std::max(0.0, interval.upper - interval.lower);
    for (std::size_t index = 0; index < block.candidates.size(); ++index) {
        const auto &candidate = block.candidates[index];
        if (!std::isfinite(candidate.inverse_scaled_eigenvalue) || candidate.inverse_scaled_eigenvalue <= 0.0 ||
            !std::isfinite(candidate.magnetic_relative_residual) || candidate.magnetic_relative_residual < 0.0 ||
            !std::isfinite(candidate.poisson_relative_residual) || candidate.poisson_relative_residual < 0.0 ||
            !std::isfinite(candidate.magnetic_residual_l2) || !std::isfinite(candidate.poisson_residual_l2)) {
            continue;
        }
        const double omega = angular_scale / candidate.inverse_scaled_eigenvalue;
        const double frequency = omega / two_pi;
        const double residual = std::max(candidate.magnetic_relative_residual, candidate.poisson_relative_residual);
        // Scale edge guard by the candidate's actual certified backward residual
        // (and cap at 5% of subinterval width) so tight high-frequency intervals
        // do not collapse into empty dead zones when residual << residual_tol.
        const double lower_guard = std::min(0.05 * width, interior_guard(interval.lower, residual));
        const double upper_guard = std::min(0.05 * width, interior_guard(interval.upper, residual));
        if (!std::isfinite(frequency) || frequency <= interval.lower + lower_guard ||
            frequency >= interval.upper - upper_guard || residual > residual_tol) {
            continue;
        }
        const auto begin = block.vectors.begin() + static_cast<std::ptrdiff_t>(index * dimension);
        if (!std::all_of(begin, begin + dimension, [](const auto &entry) {
                return std::isfinite(entry.real()) && std::isfinite(entry.imag());
            })) {
            continue;
        }
        Mode mode;
        mode.eigenvalue_imag = mode.omega_rad_s = omega;
        mode.frequency_hz = frequency;
        mode.relative_residual = residual;
        mode.full_residual_reconstruction_relative_error = residual;
        mode.magnetic_block_backward_error = candidate.magnetic_relative_residual;
        mode.poisson_block_backward_error = candidate.poisson_relative_residual;
        mode.magnetic_residual_l2 = candidate.magnetic_residual_l2;
        mode.poisson_residual_l2 = candidate.poisson_residual_l2;
        mode.gauge_mean_abs = candidate.gauge_mean_abs;
        mode.gauge_constraint_backward_error = candidate.gauge_mean_abs;
        mode.full_vector.assign(begin, begin + dimension);
        bool duplicate = false;
        for (auto &existing : modes) {
            const double freq_tol = 1.0e-6 * std::max(1.0, std::max(existing.frequency_hz, mode.frequency_hz));
            if (std::abs(existing.frequency_hz - mode.frequency_hz) <= freq_tol &&
                vectors_are_collinear(existing.full_vector, mode.full_vector)) {
                if (mode.relative_residual < existing.relative_residual) {
                    existing = std::move(mode);
                }
                duplicate = true;
                break;
            }
        }
        if (!duplicate) {
            modes.push_back(std::move(mode));
        }
    }
    std::stable_sort(modes.begin(), modes.end(), [](const Mode &lhs, const Mode &rhs) {
        return lhs.frequency_hz < rhs.frequency_hz;
    });
    return modes;
}

struct AugmentedWindowSolves {
    double operator_scale;
    double mass_scale;
    double angular_frequency_scale;
    double mu0;
    const FloquetAirboxAugmentedPencilView *floquet = nullptr;
    bool allow_periodic_robin = false;
    AugmentedWindowInertiaCache inertia_cache{};
    std::unique_ptr<AugmentedModalGpuSession> owned_session;
    AugmentedModalGpuSession *external_session = nullptr;
    std::size_t baseline_analyses = 0;
    std::size_t baseline_factorizations = 0;
    std::size_t baseline_warm_solves = 0;

    AugmentedModalGpuSession *active_session() const noexcept
    {
        return external_session != nullptr ? external_session : owned_session.get();
    }

    void snapshot_baseline() noexcept
    {
        if (auto *s = active_session()) {
            baseline_analyses = s->analysis_count();
            baseline_factorizations = s->factorization_count();
            baseline_warm_solves = s->warm_solve_count();
        }
    }

    bool ensure_session(const char **failure)
    {
        if (active_session() != nullptr) {
            return true;
        }
        owned_session = AugmentedModalGpuSession::create(failure);
        return static_cast<bool>(owned_session);
    }

    std::optional<AugmentedWindowCount> count(
        const PoissonAirboxEigenBlockProblem &problem, double low, double high,
        const char **failure)
    {
        if (!ensure_session(failure)) {
            return std::nullopt;
        }
        auto *s = active_session();
        if (floquet != nullptr) {
            return count_floquet_airbox_augmented_window(
                problem, *floquet, operator_scale, mass_scale, angular_frequency_scale,
                mu0, low, high, inertia_cache, failure, s);
        }
        if (allow_periodic_robin) {
            return count_k0_airbox_augmented_window(
                problem, operator_scale, mass_scale, angular_frequency_scale, mu0,
                low, high, inertia_cache, failure, s);
        }
        return count_open_airbox_augmented_window(
            problem, operator_scale, mass_scale, angular_frequency_scale, mu0,
            low, high, inertia_cache, failure, s);
    }

    std::optional<AugmentedRitzBlock> ritz(
        const PoissonAirboxEigenBlockProblem &problem, double shift, int columns,
        const AugmentedRitzEarlyStop &early_stop, const char **failure)
    {
        if (!ensure_session(failure)) {
            return std::nullopt;
        }
        auto *s = active_session();
        if (floquet != nullptr) {
            return solve_floquet_airbox_augmented_ritz_with_session(
                *s, problem, *floquet, operator_scale, mass_scale, shift, mu0,
                columns, early_stop, failure);
        }
        return solve_k0_airbox_augmented_ritz_with_session(
            *s, problem, operator_scale, mass_scale, shift, mu0,
            columns, early_stop, failure, allow_periodic_robin);
    }

    bool finalize_session_and_record(
        std::optional<CertifiedOpenAirboxWindow> &result, const char **failure)
    {
        auto *s = active_session();
        if (s == nullptr) {
            return true;
        }
        const std::size_t analyses_after = s->analysis_count();
        const std::size_t factorizations_after = s->factorization_count();
        const std::size_t warm_solves_after = s->warm_solve_count();
        const std::size_t analyses_delta = analyses_after >= baseline_analyses
            ? (analyses_after - baseline_analyses) : analyses_after;
        const std::size_t factorizations_delta = factorizations_after >= baseline_factorizations
            ? (factorizations_after - baseline_factorizations) : factorizations_after;
        const std::size_t warm_solves_delta = warm_solves_after >= baseline_warm_solves
            ? (warm_solves_after - baseline_warm_solves) : warm_solves_after;
        const bool reused_prior_analysis = (external_session != nullptr) &&
            (baseline_analyses > 0u) && (analyses_delta == 0u) && (factorizations_delta > 0u);

        if (owned_session != nullptr) {
            const bool closed = owned_session->close();
            owned_session.reset();
            if (!closed) {
                if (result.has_value()) {
                    result.reset();
                }
                if (failure && *failure == nullptr) {
                    *failure = "cudss_ritz_resource_release_failed";
                }
                return false;
            }
        }
        if (result.has_value()) {
            result->cudss_analysis_count = analyses_delta;
            result->cudss_factorization_count = factorizations_delta;
            result->cudss_warm_solve_count = warm_solves_delta;
            result->cudss_analysis_reused = reused_prior_analysis;
            std::uint64_t after_bytes = 0;
            if (!result->subsolves.empty() &&
                AugmentedModalGpuSession::sample_device_memory_bytes(after_bytes)) {
                result->subsolves.back().measurements.memory_after_release_bytes = after_bytes;
            }
        }
        return true;
    }
};

bool is_factor_memory_admission_failure(const char *reason)
{
    return reason != nullptr &&
        (std::strcmp(reason, "cudss_peak_memory_estimate_unavailable") == 0 ||
         std::strcmp(reason, "cudss_device_memory_budget_unavailable") == 0 ||
         std::strcmp(reason, "cudss_peak_memory_budget_exceeded") == 0);
}

bool is_retryable_shift_factor_failure(const char *reason)
{
    return reason != nullptr &&
        (std::strcmp(reason, "cudss_cuda_factorization_failed") == 0 ||
         std::strcmp(reason, "cudss_factorization_info_failed") == 0 ||
         std::strcmp(reason, "cudss_window_inertia_unavailable_or_perturbed") == 0);
}

std::optional<CertifiedOpenAirboxWindow> solve_airbox_augmented_window(
    const PoissonAirboxEigenBlockProblem &problem, AugmentedWindowSolves &backend,
    const char **failure)
{
    if (!failure) {
        return std::nullopt;
    }
    *failure = nullptr;
    if (!problem.target_kind || std::strcmp(problem.target_kind, "frequency_window") != 0 ||
        problem.requested_mode_count == 0 || problem.max_outer_iterations == 0 ||
        problem.q_dof_count > std::numeric_limits<int>::max()) {
        *failure = "cudss_ritz_window_invalid_request";
        return std::nullopt;
    }

    const auto count = [&](double low, double high, const char **reason) {
        return backend.count(problem, low, high, reason);
    };
    const auto root = count(problem.frequency_min_hz, problem.frequency_max_hz, failure);
    if (!root) {
        return std::nullopt;
    }

    const auto capacity = std::min(static_cast<int>(problem.q_dof_count), projection_capacity);
    const auto dimension = static_cast<std::size_t>(problem.q_dof_count + problem.phi_dof_count);
    const auto started = std::chrono::steady_clock::now();
    std::vector<SearchInterval> pending{{problem.frequency_min_hz, problem.frequency_max_hz,
                                         root->negative_at_lower, root->negative_at_upper, 0}};
    CertifiedOpenAirboxWindow result;
    result.negative_at_origin = root->negative_at_origin;
    result.negative_at_lower = root->negative_at_lower;
    result.negative_at_upper = root->negative_at_upper;

    // R-4: Separate window-subdivision budget from subspace-iteration budget
    // (problem.max_outer_iterations controls per-shift Krylov sweeps, NOT the
    // number of sub-intervals a dense finite-layer window may subdivide into).
    const std::uint64_t expected_total =
        static_cast<std::uint64_t>(root->negative_at_upper - root->negative_at_lower);
    const std::uint32_t expected_capped = static_cast<std::uint32_t>(
        std::min<std::uint64_t>(expected_total, 2048u));
    const std::uint32_t subdivision_budget = std::max<std::uint32_t>({
        64u,
        4u * problem.max_outer_iterations,
        4u * expected_capped,
    });
    std::uint32_t solves = 0;

    while (!pending.empty()) {
        if (poisson_airbox_modal_cancel_requested(problem)) {
            *failure = "cudss_ritz_window_cancelled";
            return std::nullopt;
        }
        const auto interval = pending.back();
        pending.pop_back();
        const int expected = interval.mode_count();
        if (expected == 0) {
            result.certified_intervals.push_back(
                {interval.lower, interval.upper, interval.negative_lower, interval.negative_upper, 0});
            continue;
        }
        if (solves >= subdivision_budget || interval.depth > std::numeric_limits<double>::digits) {
            *failure = "cudss_ritz_window_search_budget_exhausted";
            return std::nullopt;
        }

        const double width = interval.upper - interval.lower;
        const char *local_failure = nullptr;
        // Prefer compact shifts (<= preferred_single_shift_width = 8) when subdividing
        // is still easy so cuDSS RHS blocks stay small and every leaf gets a 3- or 4-block
        // Hermitian shift-invert Krylov subspace (<= 64 projected dim) on consumer GPUs,
        // while allowing up to projection_capacity (512) for deeply degenerate clusters.
        const int shift_cap = (interval.depth >= 12) ? capacity : std::min(capacity, preferred_single_shift_width);
        if (expected <= shift_cap) {
            const int width_columns = (interval.depth >= 12)
                ? std::clamp(2 * expected + 6, 16, shift_cap)
                : std::clamp(2 * expected + 4, 8, 20);
            const int columns = std::min(capacity, width_columns);
            const double lower_guard = std::min(
                0.05 * width,
                interior_guard(interval.lower, problem.residual_tolerance));
            const double upper_guard = std::min(
                0.05 * width,
                interior_guard(interval.upper, problem.residual_tolerance));
            const AugmentedRitzEarlyStop early_stop{
                /*enabled=*/problem.max_outer_iterations >= 4,
                /*expected_in_window_count=*/expected,
                /*lower_hz_guarded=*/interval.lower + lower_guard,
                /*upper_hz_guarded=*/interval.upper - upper_guard,
                /*angular_frequency_scale=*/backend.angular_frequency_scale,
                /*residual_tolerance=*/problem.residual_tolerance,
            };

            bool accepted_interval = false;
            // R-4: Try midpoint first; if cuDSS hits a pole/perturbed pivot on a
            // stretched mesh, try small jitters (0.47, 0.53) before subdividing.
            constexpr double shift_fractions[3] = {0.5, 0.47, 0.53};
            for (double frac : shift_fractions) {
                if (solves >= subdivision_budget) {
                    break;
                }
                ++solves;
                const double shift_hz = interval.lower + frac * width;
                const double shift = (shift_hz / backend.angular_frequency_scale) * two_pi;
                auto child = poisson_airbox_modal_progress_with_elapsed(
                    problem, std::chrono::duration<double>(std::chrono::steady_clock::now() - started).count());
                child.progress_current_subwindow = solves;
                poisson_airbox_modal_emit_progress(
                    child, "frequency_window_base_subwindow", "production_gpu", 0, 0, 0, 0,
                    std::numeric_limits<double>::quiet_NaN());
                local_failure = nullptr;
                auto block = backend.ritz(child, shift, columns, early_stop, &local_failure);
                if (block) {
                    auto modes = accept_block(*block, interval, backend.angular_frequency_scale,
                                              problem.residual_tolerance, dimension);
                    result.subsolves.push_back({interval.lower, interval.upper, shift_hz, expected,
                        static_cast<int>(modes.size()), columns, block->completed_sweeps,
                        block->native_trace, block->measurements});
                    if (modes.size() == static_cast<std::size_t>(expected)) {
                        result.certified_intervals.push_back(
                            {interval.lower, interval.upper, interval.negative_lower, interval.negative_upper, expected});
                        result.certified_mode_count += modes.size();
                        for (auto &mode : modes) {
                            if (result.modes.size() >= problem.requested_mode_count) {
                                break;
                            }
                            mode.eigenpair_index = static_cast<std::uint32_t>(result.modes.size());
                            result.modes.push_back(std::move(mode));
                        }
                        accepted_interval = true;
                    }
                    // A completed Ritz solve that found fewer than expected modes
                    // should subdivide rather than retry near-identical midpoint jitters.
                    break;
                }
                if (!is_retryable_shift_factor_failure(local_failure)) {
                    *failure = local_failure ? local_failure : "cudss_ritz_unknown_failure";
                    return std::nullopt;
                }
            }
            if (accepted_interval) {
                if (result.modes.size() >= problem.requested_mode_count) {
                    // Pending intervals are visited in strictly ascending frequency order, so
                    // the requested lowest-frequency prefix is already completely certified.
                    // Record remaining upper intervals with their exact Sylvester inertia counts
                    // and stop early instead of solving unneeded upper modes.
                    while (!pending.empty()) {
                        const auto tail = pending.back();
                        pending.pop_back();
                        result.certified_intervals.push_back(
                            {tail.lower, tail.upper, tail.negative_lower, tail.negative_upper, 0});
                        result.certified_mode_count += static_cast<std::uint64_t>(tail.mode_count());
                    }
                    break;
                }
                continue;
            }
        }

        bool split = false;
        for (const double fraction : {0.5, 0.375, 0.625, 0.25, 0.75}) {
            if (solves >= subdivision_budget) {
                break;
            }
            const double boundary = interval.lower + fraction * width;
            if (boundary <= interval.lower || boundary >= interval.upper) {
                continue;
            }
            ++solves;
            const char *split_failure = nullptr;
            const auto left = count(interval.lower, boundary, &split_failure);
            if (!left) {
                if (poisson_airbox_modal_cancel_requested(problem) ||
                    is_factor_memory_admission_failure(split_failure)) {
                    *failure = split_failure;
                    return std::nullopt;
                }
                continue;
            }
            if (left->negative_at_lower != interval.negative_lower ||
                left->negative_at_upper < interval.negative_lower ||
                left->negative_at_upper > interval.negative_upper) {
                *failure = "cudss_ritz_window_inconsistent_interval_counts";
                return std::nullopt;
            }
            // Push right before left to maintain ascending frequency ordering.
            pending.push_back({boundary, interval.upper, left->negative_at_upper,
                               interval.negative_upper, interval.depth + 1});
            pending.push_back({interval.lower, boundary, interval.negative_lower,
                               left->negative_at_upper, interval.depth + 1});
            split = true;
            break;
        }
        if (!split) {
            *failure = local_failure ? local_failure : "cudss_ritz_window_no_certified_subdivision";
            return std::nullopt;
        }
    }
    if (result.certified_mode_count != expected_total) {
        *failure = "cudss_ritz_window_incomplete";
        return std::nullopt;
    }
    result.certified_inertia_factorizations = backend.inertia_cache.negative_by_scaled_shift.size();
    result.reused_inertia_probes = backend.inertia_cache.reused_probes;
    result.truncated_by_requested_count = result.modes.size() < result.certified_mode_count;
    return result;
}

std::optional<CertifiedOpenAirboxWindow> solve_airbox_augmented_nearest(
    const PoissonAirboxEigenBlockProblem &problem, AugmentedWindowSolves &backend,
    const char **failure)
{
    if (!failure) {
        return std::nullopt;
    }
    *failure = nullptr;
    const auto target = problem.target_frequency_hz;
    const auto angular_frequency_scale = backend.angular_frequency_scale;
    if (!problem.target_kind || std::strcmp(problem.target_kind, "nearest_frequency") != 0 ||
        !std::isfinite(target) || target < 0.0 || problem.requested_mode_count == 0 ||
        problem.requested_mode_count > problem.q_dof_count ||
        !std::isfinite(angular_frequency_scale) || angular_frequency_scale <= 0.0) {
        *failure = "cudss_ritz_nearest_invalid_request";
        return std::nullopt;
    }
    auto bracket = problem;
    bracket.target_kind = "frequency_window";

    // Separate bracket expansion budget from per-shift Krylov sweeps (R-4).
    const std::uint32_t expand_budget = std::max<std::uint32_t>(32u, problem.max_outer_iterations);
    const std::uint32_t target_cap = std::max<std::uint32_t>(
        2u * problem.requested_mode_count, problem.requested_mode_count + 4u);

    double width = std::max(target / 16.0, angular_frequency_scale / (1024.0 * two_pi));
    double width_too_small = 0.0;
    double best_width = 0.0;
    std::uint32_t best_inside = 0;
    bool found_enclosing = false;

    for (std::uint32_t index = 0; index < expand_budget; ++index, width *= 2.0) {
        const double lo = std::max(0.0, target - width);
        const double hi = target + width;
        if (!std::isfinite(hi)) {
            break;
        }
        const auto count = backend.count(bracket, lo, hi, failure);
        if (!count) {
            if (*failure && std::strcmp(*failure, "cudss_window_endpoint_indeterminate") == 0) {
                continue;
            }
            return std::nullopt;
        }
        const auto inside = static_cast<std::uint32_t>(count->negative_at_upper - count->negative_at_lower);
        if (inside < problem.requested_mode_count) {
            width_too_small = width;
            continue;
        }
        best_width = width;
        best_inside = inside;
        found_enclosing = true;
        break;
    }

    if (!found_enclosing) {
        *failure = "cudss_ritz_nearest_bracket_exhausted";
        return std::nullopt;
    }

    // R-4: Inertia bisection to narrow overly dense brackets down to ~2*requested
    // modes BEFORE running Ritz solves, avoiding certifying hundreds of unneeded
    // modes on dense finite-layer spectra!
    double w_lo = width_too_small;
    double w_hi = best_width;
    const double min_width_gap = std::max(problem.residual_tolerance, 1.0e-11) * std::max(target, best_width);
    for (int bisect = 0; bisect < 16 && best_inside > target_cap && (w_hi - w_lo) > min_width_gap; ++bisect) {
        const double w_mid = (w_lo > 0.0 && w_hi > 4.0 * w_lo)
            ? std::sqrt(w_lo * w_hi)
            : 0.5 * (w_lo + w_hi);
        if (!(w_mid > w_lo && w_mid < w_hi)) {
            break;
        }
        const double lo = std::max(0.0, target - w_mid);
        const double hi = target + w_mid;
        const char *probe_fail = nullptr;
        const auto mid_count = backend.count(bracket, lo, hi, &probe_fail);
        if (!mid_count) {
            if (probe_fail && std::strcmp(probe_fail, "cudss_window_endpoint_indeterminate") == 0) {
                // Perturb midpoint slightly away from the eigenvalue boundary.
                const double w_nudged = 0.5 * (w_mid + w_hi);
                const auto nudged = backend.count(
                    bracket, std::max(0.0, target - w_nudged), target + w_nudged, &probe_fail);
                if (nudged) {
                    const auto n_inside = static_cast<std::uint32_t>(
                        nudged->negative_at_upper - nudged->negative_at_lower);
                    if (n_inside >= problem.requested_mode_count) {
                        w_hi = w_nudged;
                        best_width = w_nudged;
                        best_inside = n_inside;
                    } else {
                        w_lo = w_nudged;
                    }
                    continue;
                }
                break;
            }
            if (poisson_airbox_modal_cancel_requested(problem) ||
                is_factor_memory_admission_failure(probe_fail)) {
                *failure = probe_fail;
                return std::nullopt;
            }
            break;
        }
        const auto mid_inside = static_cast<std::uint32_t>(
            mid_count->negative_at_upper - mid_count->negative_at_lower);
        if (mid_inside >= problem.requested_mode_count) {
            w_hi = w_mid;
            best_width = w_mid;
            best_inside = mid_inside;
        } else {
            w_lo = w_mid;
        }
    }

    bracket.frequency_min_hz = std::max(0.0, target - best_width);
    bracket.frequency_max_hz = target + best_width;
    // Every positive mode outside the symmetric bracket [max(0, t-w), t+w] is
    // strictly farther from `target` than every positive mode inside it.
    bracket.requested_mode_count = best_inside;
    auto result = solve_airbox_augmented_window(bracket, backend, failure);
    if (!result) {
        return std::nullopt;
    }
    std::stable_sort(result->modes.begin(), result->modes.end(), [target](const auto &lhs, const auto &rhs) {
        return std::abs(lhs.frequency_hz - target) < std::abs(rhs.frequency_hz - target);
    });
    if (result->modes.size() > problem.requested_mode_count) {
        result->modes.resize(problem.requested_mode_count);
    }
    for (std::size_t mode = 0; mode < result->modes.size(); ++mode) {
        result->modes[mode].eigenpair_index = static_cast<std::uint32_t>(mode);
    }
    result->truncated_by_requested_count = result->modes.size() < result->certified_mode_count;
    return result;
}

} // namespace

std::optional<CertifiedOpenAirboxWindow> solve_open_airbox_augmented_window(
    const PoissonAirboxEigenBlockProblem &problem, double operator_scale,
    double mass_scale, double angular_frequency_scale, double mu0, const char **failure)
{
    AugmentedWindowSolves backend{operator_scale, mass_scale, angular_frequency_scale, mu0};
    auto result = solve_airbox_augmented_window(problem, backend, failure);
    backend.finalize_session_and_record(result, failure);
    return result;
}

std::optional<CertifiedOpenAirboxWindow> solve_open_airbox_augmented_nearest(
    const PoissonAirboxEigenBlockProblem &problem, double operator_scale,
    double mass_scale, double angular_frequency_scale, double mu0, const char **failure)
{
    AugmentedWindowSolves backend{operator_scale, mass_scale, angular_frequency_scale, mu0};
    auto result = solve_airbox_augmented_nearest(problem, backend, failure);
    backend.finalize_session_and_record(result, failure);
    return result;
}

std::optional<CertifiedOpenAirboxWindow> solve_k0_airbox_augmented_window(
    const PoissonAirboxEigenBlockProblem &problem, double operator_scale,
    double mass_scale, double angular_frequency_scale, double mu0, const char **failure)
{
    AugmentedWindowSolves backend{
        operator_scale, mass_scale, angular_frequency_scale, mu0, nullptr, /*allow_periodic_robin=*/true};
    auto result = solve_airbox_augmented_window(problem, backend, failure);
    backend.finalize_session_and_record(result, failure);
    return result;
}

std::optional<CertifiedOpenAirboxWindow> solve_k0_airbox_augmented_nearest(
    const PoissonAirboxEigenBlockProblem &problem, double operator_scale,
    double mass_scale, double angular_frequency_scale, double mu0, const char **failure)
{
    AugmentedWindowSolves backend{
        operator_scale, mass_scale, angular_frequency_scale, mu0, nullptr, /*allow_periodic_robin=*/true};
    auto result = solve_airbox_augmented_nearest(problem, backend, failure);
    backend.finalize_session_and_record(result, failure);
    return result;
}

std::optional<CertifiedOpenAirboxWindow> solve_floquet_airbox_augmented_window(
    const PoissonAirboxEigenBlockProblem &problem, const FloquetAirboxAugmentedPencilView &blocks,
    double operator_scale, double mass_scale, double angular_frequency_scale, double mu0,
    const char **failure)
{
    AugmentedWindowSolves backend{operator_scale, mass_scale, angular_frequency_scale, mu0, &blocks};
    auto result = solve_airbox_augmented_window(problem, backend, failure);
    backend.finalize_session_and_record(result, failure);
    return result;
}

std::optional<CertifiedOpenAirboxWindow> solve_floquet_airbox_augmented_nearest(
    const PoissonAirboxEigenBlockProblem &problem, const FloquetAirboxAugmentedPencilView &blocks,
    double operator_scale, double mass_scale, double angular_frequency_scale, double mu0,
    const char **failure)
{
    AugmentedWindowSolves backend{operator_scale, mass_scale, angular_frequency_scale, mu0, &blocks};
    auto result = solve_airbox_augmented_nearest(problem, backend, failure);
    backend.finalize_session_and_record(result, failure);
    return result;
}

std::optional<CertifiedOpenAirboxWindow> solve_k0_airbox_augmented_window_with_session(
    AugmentedModalGpuSession &session,
    const PoissonAirboxEigenBlockProblem &problem, double operator_scale,
    double mass_scale, double angular_frequency_scale, double mu0, const char **failure,
    bool allow_periodic_k0)
{
    AugmentedWindowSolves backend{
        operator_scale, mass_scale, angular_frequency_scale, mu0, nullptr, allow_periodic_k0};
    backend.external_session = &session;
    backend.snapshot_baseline();
    auto result = solve_airbox_augmented_window(problem, backend, failure);
    backend.finalize_session_and_record(result, failure);
    return result;
}

std::optional<CertifiedOpenAirboxWindow> solve_k0_airbox_augmented_nearest_with_session(
    AugmentedModalGpuSession &session,
    const PoissonAirboxEigenBlockProblem &problem, double operator_scale,
    double mass_scale, double angular_frequency_scale, double mu0, const char **failure,
    bool allow_periodic_k0)
{
    AugmentedWindowSolves backend{
        operator_scale, mass_scale, angular_frequency_scale, mu0, nullptr, allow_periodic_k0};
    backend.external_session = &session;
    backend.snapshot_baseline();
    auto result = solve_airbox_augmented_nearest(problem, backend, failure);
    backend.finalize_session_and_record(result, failure);
    return result;
}

std::optional<CertifiedOpenAirboxWindow> solve_floquet_airbox_augmented_window_with_session(
    AugmentedModalGpuSession &session,
    const PoissonAirboxEigenBlockProblem &problem, const FloquetAirboxAugmentedPencilView &blocks,
    double operator_scale, double mass_scale, double angular_frequency_scale, double mu0,
    const char **failure)
{
    AugmentedWindowSolves backend{operator_scale, mass_scale, angular_frequency_scale, mu0, &blocks};
    backend.external_session = &session;
    backend.snapshot_baseline();
    auto result = solve_airbox_augmented_window(problem, backend, failure);
    backend.finalize_session_and_record(result, failure);
    return result;
}

std::optional<CertifiedOpenAirboxWindow> solve_floquet_airbox_augmented_nearest_with_session(
    AugmentedModalGpuSession &session,
    const PoissonAirboxEigenBlockProblem &problem, const FloquetAirboxAugmentedPencilView &blocks,
    double operator_scale, double mass_scale, double angular_frequency_scale, double mu0,
    const char **failure)
{
    AugmentedWindowSolves backend{operator_scale, mass_scale, angular_frequency_scale, mu0, &blocks};
    backend.external_session = &session;
    backend.snapshot_baseline();
    auto result = solve_airbox_augmented_nearest(problem, backend, failure);
    backend.finalize_session_and_record(result, failure);
    return result;
}

} // namespace fullmag::fem::frequency_domain::gpu
