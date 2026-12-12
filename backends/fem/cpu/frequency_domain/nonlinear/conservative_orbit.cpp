#include "cpu/frequency_domain/nonlinear/conservative_orbit.hpp"
#include "cpu/frequency_domain/nonlinear/orbit_chart.hpp"

#include "core/petsc_slepc_runtime.hpp"

#include <petscsnes.h>

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdio>
#include <limits>
#include <mutex>
#include <new>
#include <numeric>
#include <stdexcept>
#include <utility>
#include <vector>

namespace fullmag::fem::fd {
namespace {

constexpr double kTwoPi = 6.283185307179586476925286766559;
constexpr double kSqrtTwo = 1.414213562373095048801688724210;

enum class EvaluationFailure {
    none,
    callback,
    chart,
    nonfinite,
    petsc,
};

void write_message(char *out, std::size_t capacity, const char *message) noexcept
{
    if (out == nullptr || capacity == 0u) {
        return;
    }
    std::snprintf(out, capacity, "%s", message != nullptr ? message : "");
}

void write_integer_message(
    char *out, std::size_t capacity, const char *format, int value) noexcept
{
    if (out == nullptr || capacity == 0u) {
        return;
    }
    std::snprintf(out, capacity, format, value);
}

void write_two_real_message(
    char *out,
    std::size_t capacity,
    const char *format,
    double first,
    double second) noexcept
{
    if (out == nullptr || capacity == 0u) {
        return;
    }
    std::snprintf(out, capacity, format, first, second);
}

bool checked_product(std::size_t left, std::size_t right, std::size_t *out) noexcept
{
    if (out == nullptr || (right != 0u && left >
            std::numeric_limits<std::size_t>::max() / right)) {
        return false;
    }
    *out = left * right;
    return true;
}

bool all_finite(const double *values, std::size_t count) noexcept
{
    if (values == nullptr) {
        return false;
    }
    for (std::size_t index = 0u; index < count; ++index) {
        if (!std::isfinite(values[index])) {
            return false;
        }
    }
    return true;
}

std::size_t q_index(std::size_t phase, std::size_t spin, std::size_t component,
                    std::size_t spin_count) noexcept
{
    return (phase * spin_count + spin) * 2u + component;
}

std::size_t coefficient_index(std::size_t mode, std::size_t spin,
                              std::size_t component,
                              std::size_t spin_count) noexcept
{
    return (mode * spin_count + spin) * 2u + component;
}

void make_uniform_phases(
    std::vector<double> &phases, std::size_t count, double offset = 0.0)
{
    phases.resize(count);
    for (std::size_t phase = 0u; phase < count; ++phase) {
        phases[phase] = kTwoPi *
            (static_cast<double>(phase) + offset) / static_cast<double>(count);
    }
}

void make_basis(
    const std::vector<double> &phases,
    std::size_t harmonics,
    std::vector<double> &basis,
    std::vector<double> &derivative)
{
    const std::size_t mode_count = 2u * harmonics + 1u;
    basis.assign(phases.size() * mode_count, 0.0);
    derivative.assign(phases.size() * mode_count, 0.0);
    for (std::size_t phase = 0u; phase < phases.size(); ++phase) {
        basis[phase * mode_count] = 1.0;
        for (std::size_t harmonic = 1u; harmonic <= harmonics; ++harmonic) {
            const double angle = static_cast<double>(harmonic) * phases[phase];
            const double cosine = std::cos(angle);
            const double sine = std::sin(angle);
            const std::size_t cosine_mode = 2u * harmonic - 1u;
            const std::size_t sine_mode = 2u * harmonic;
            basis[phase * mode_count + cosine_mode] = kSqrtTwo * cosine;
            basis[phase * mode_count + sine_mode] = kSqrtTwo * sine;
            derivative[phase * mode_count + cosine_mode] =
                -kSqrtTwo * static_cast<double>(harmonic) * sine;
            derivative[phase * mode_count + sine_mode] =
                kSqrtTwo * static_cast<double>(harmonic) * cosine;
        }
    }
}

using orbit_chart::make_tangent_frames;

bool synthesize_coordinates(
    const double *coefficients,
    const std::vector<double> &basis,
    const std::vector<double> &basis_derivative,
    std::size_t phase_count,
    std::size_t spin_count,
    std::size_t harmonics,
    std::vector<double> &q,
    std::vector<double> &q_derivative)
{
    const std::size_t mode_count = 2u * harmonics + 1u;
    q.assign(phase_count * spin_count * 2u, 0.0);
    q_derivative.assign(phase_count * spin_count * 2u, 0.0);
    for (std::size_t phase = 0u; phase < phase_count; ++phase) {
        for (std::size_t mode = 0u; mode < mode_count; ++mode) {
            const double value = basis[phase * mode_count + mode];
            const double derivative = basis_derivative[phase * mode_count + mode];
            for (std::size_t spin = 0u; spin < spin_count; ++spin) {
                for (std::size_t component = 0u; component < 2u; ++component) {
                    const double coefficient = coefficients[
                        coefficient_index(mode, spin, component, spin_count)];
                    const std::size_t index = q_index(phase, spin, component, spin_count);
                    q[index] += value * coefficient;
                    q_derivative[index] += derivative * coefficient;
                }
            }
        }
    }
    return all_finite(q.data(), q.size()) &&
        all_finite(q_derivative.data(), q_derivative.size());
}

bool map_to_sphere(
    const std::vector<double> &q,
    const double *reference,
    const std::vector<double> &frames,
    std::size_t phase_count,
    std::size_t spin_count,
    std::vector<double> &scale,
    std::vector<double> &transverse,
    std::vector<double> &magnetization)
{
    scale.assign(phase_count * spin_count, 0.0);
    transverse.assign(phase_count * spin_count * 3u, 0.0);
    magnetization.assign(phase_count * spin_count * 3u, 0.0);
    for (std::size_t phase = 0u; phase < phase_count; ++phase) {
        for (std::size_t spin = 0u; spin < spin_count; ++spin) {
            const double q1 = q[q_index(phase, spin, 0u, spin_count)];
            const double q2 = q[q_index(phase, spin, 1u, spin_count)];
            const double norm_sq = q1 * q1 + q2 * q2;
            const double margin = 1.0 - norm_sq / 4.0;
            if (!std::isfinite(margin) || margin <= 0.0) {
                return false;
            }
            const double local_scale = std::sqrt(margin);
            const double *frame = frames.data() + 6u * spin;
            const double *m0 = reference + 3u * spin;
            const std::size_t node_index = phase * spin_count + spin;
            scale[node_index] = local_scale;
            const double projection = 1.0 - norm_sq / 2.0;
            for (std::size_t component = 0u; component < 3u; ++component) {
                const double tangent = frame[component] * q1 + frame[3u + component] * q2;
                transverse[3u * node_index + component] = tangent;
                magnetization[3u * node_index + component] =
                    local_scale * tangent + projection * m0[component];
            }
        }
    }
    return all_finite(scale.data(), scale.size()) &&
        all_finite(transverse.data(), transverse.size()) &&
        all_finite(magnetization.data(), magnetization.size());
}

struct ContinuationRequest {
    const ConservativeOrbitResult *previous_anchor = nullptr;
    const ConservativeOrbitResult *current_anchor = nullptr;
    double arclength_step = 0.0;
};

bool fingerprint_is_zero(
    const ConservativeOrbitPhysicsFingerprint &fingerprint) noexcept
{
    return std::all_of(fingerprint.begin(), fingerprint.end(),
                       [](std::uint8_t value) { return value == 0u; });
}

bool close_relative(double left, double right, double tolerance) noexcept
{
    if (!std::isfinite(left) || !std::isfinite(right)) {
        return false;
    }
    const double scale = std::max(std::abs(left), std::abs(right));
    return scale == 0.0 || std::abs(left - right) <= tolerance * scale;
}

bool align_orbit_phase(
    const std::vector<double> &reference,
    const std::vector<double> &input,
    std::size_t harmonics,
    std::size_t spin_count,
    const std::vector<double> &normalized_weights,
    std::vector<double> &aligned)
{
    if (reference.size() != input.size() || harmonics == 0u || spin_count == 0u ||
        harmonics > std::numeric_limits<std::size_t>::max() / 32u) {
        return false;
    }
    std::vector<double> cosine_terms(harmonics + 1u, 0.0);
    std::vector<double> sine_terms(harmonics + 1u, 0.0);
    for (std::size_t spin = 0u; spin < spin_count; ++spin) {
        for (std::size_t harmonic = 1u; harmonic <= harmonics; ++harmonic) {
            const std::size_t cosine_mode = 2u * harmonic - 1u;
            const std::size_t sine_mode = 2u * harmonic;
            for (std::size_t component = 0u; component < 2u; ++component) {
                const double reference_cosine = reference[coefficient_index(
                    cosine_mode, spin, component, spin_count)];
                const double reference_sine = reference[coefficient_index(
                    sine_mode, spin, component, spin_count)];
                const double input_cosine = input[coefficient_index(
                    cosine_mode, spin, component, spin_count)];
                const double input_sine = input[coefficient_index(
                    sine_mode, spin, component, spin_count)];
                cosine_terms[harmonic] += normalized_weights[spin] *
                    (reference_cosine * input_cosine + reference_sine * input_sine);
                sine_terms[harmonic] += normalized_weights[spin] *
                    (reference_cosine * input_sine - reference_sine * input_cosine);
            }
        }
    }
    const std::size_t sample_count = std::max<std::size_t>(128u, 32u * harmonics);
    const double phase_step = kTwoPi / static_cast<double>(sample_count);
    std::size_t best_index = 0u;
    double best_value = -std::numeric_limits<double>::infinity();
    for (std::size_t index = 0u; index < sample_count; ++index) {
        // A DC offset cannot locate the maximum and can bury the oscillatory part.
        double value = 0.0;
        for (std::size_t h = 1u; h <= harmonics; ++h) {
            const double angle = static_cast<double>(h) * (phase_step * static_cast<double>(index));
            value += cosine_terms[h] * std::cos(angle) + sine_terms[h] * std::sin(angle);
        }
        if (value > best_value) {
            best_value = value;
            best_index = index;
        }
    }
    if (!std::isfinite(best_value)) {
        return false;
    }

    // Compare the correlation at mid +/- offset using the sine addition
    // identities. Subtracting the two near-maximal values loses the last
    // sqrt(epsilon) radians and creates a spurious secant for equal orbits.
    const double center = best_index <= sample_count / 2u
        ? phase_step * static_cast<double>(best_index)
        : -phase_step * static_cast<double>(sample_count - best_index);
    double left = center - phase_step;
    double right = center + phase_step;
    constexpr double golden_ratio_conjugate = 0.6180339887498948482;
    for (std::size_t iteration = 0u; iteration < 100u; ++iteration) {
        const double mid = 0.5 * (left + right);
        if (mid == left || mid == right) break;
        const double offset = (golden_ratio_conjugate - 0.5) * (right - left);
        double gain = 0.0;
        for (std::size_t h = 1u; h <= harmonics; ++h) {
            const double k = static_cast<double>(h);
            gain += std::sin(k * offset) *
                (sine_terms[h] * std::cos(k * mid) - cosine_terms[h] * std::sin(k * mid));
        }
        if (!std::isfinite(gain)) return false;
        if (gain >= 0.0) left = mid - offset;
        if (gain <= 0.0) right = mid + offset;
    }
    const double phase_shift = 0.5 * (left + right);
    aligned = input;
    for (std::size_t harmonic = 1u; harmonic <= harmonics; ++harmonic) {
        const std::size_t cosine_mode = 2u * harmonic - 1u;
        const std::size_t sine_mode = 2u * harmonic;
        const double angle = static_cast<double>(harmonic) * phase_shift;
        const double cosine = std::cos(angle);
        const double sine = std::sin(angle);
        for (std::size_t spin = 0u; spin < spin_count; ++spin) {
            for (std::size_t component = 0u; component < 2u; ++component) {
                const std::size_t cosine_index = coefficient_index(
                    cosine_mode, spin, component, spin_count);
                const std::size_t sine_index = coefficient_index(
                    sine_mode, spin, component, spin_count);
                const double old_cosine = input[cosine_index];
                const double old_sine = input[sine_index];
                aligned[cosine_index] = old_cosine * cosine + old_sine * sine;
                aligned[sine_index] = -old_cosine * sine + old_sine * cosine;
            }
        }
    }
    return all_finite(aligned.data(), aligned.size());
}

struct ResidualWorkspace {
    const ConservativeOrbitProblem &problem;
    std::size_t mode_count = 0u;
    std::size_t state_count = 0u;
    std::size_t phase_count = 0u;
    std::vector<double> phases;
    std::vector<double> basis;
    std::vector<double> basis_derivative;
    std::vector<double> normalized_weights;
    std::vector<double> reference;
    std::vector<double> frames;
    std::vector<double> q_seed_coefficients;
    std::vector<double> q_seed;
    std::vector<double> q_seed_derivative;
    std::vector<double> q;
    std::vector<double> q_derivative;
    std::vector<double> scale;
    std::vector<double> transverse;
    std::vector<double> magnetization;
    std::vector<double> effective_field;
    std::vector<double> canonical_residual;
    std::vector<double> snes_state;
    std::vector<double> snes_residual;
    bool palc_mode = false;
    std::vector<double> palc_tangent_q;
    std::vector<double> palc_predictor_q;
    double palc_tangent_frequency = 0.0;
    double palc_predictor_frequency = 0.0;
    double palc_tangent_action = 0.0;
    double palc_predictor_action = 0.0;
    double total_spin_action = 0.0;
    double target_action_normalized = 0.0;
    double phase_speed = 0.0;
    double orbit_scale = 1.0;
    EvaluationFailure failure = EvaluationFailure::none;
    std::array<char, 512> failure_message{};

    explicit ResidualWorkspace(const ConservativeOrbitProblem &input)
        : problem(input),
          mode_count(2u * input.harmonics + 1u),
          phase_count(input.phase_samples),
          phases(phase_count),
          reference(input.reference_m_aos, input.reference_m_aos + 3u * input.spin_count)
    {
        for (std::size_t spin = 0u; spin < input.spin_count; ++spin) {
            total_spin_action += input.spin_action_j_s[spin];
        }
        orbit_chart::normalize_reference(reference);
        make_uniform_phases(phases, phase_count);
        make_basis(phases, input.harmonics, basis, basis_derivative);
        if (!make_tangent_frames(reference.data(), input.spin_count, frames)) {
            throw std::invalid_argument("failed to construct tangent frames");
        }
        normalized_weights.resize(input.spin_count);
        for (std::size_t spin = 0u; spin < input.spin_count; ++spin) {
            normalized_weights[spin] = input.spin_action_j_s[spin] / total_spin_action;
        }
        std::size_t seed_modes_count = 0u;
        if (!checked_product(mode_count, input.spin_count, &seed_modes_count) ||
            !checked_product(seed_modes_count, 2u, &seed_modes_count)) {
            throw std::bad_alloc();
        }
        q_seed_coefficients.assign(seed_modes_count, 0.0);
        std::vector<double> seed_phases(input.seed_phase_count);
        std::vector<double> seed_basis;
        std::vector<double> seed_derivative;
        make_uniform_phases(seed_phases, input.seed_phase_count);
        make_basis(seed_phases, input.harmonics, seed_basis, seed_derivative);
        std::vector<double> q_seed_samples(
            input.seed_phase_count * input.spin_count * 2u, 0.0);
        for (std::size_t phase = 0u; phase < input.seed_phase_count; ++phase) {
            for (std::size_t spin = 0u; spin < input.spin_count; ++spin) {
                const double *m = input.seed_m_aos + 3u *
                    (phase * input.spin_count + spin);
                const double *m0 = reference.data() + 3u * spin;
                orbit_chart::inverse_lambert(
                    m, m0, frames.data() + 6u * spin,
                    q_seed_samples.data() + q_index(phase, spin, 0u, input.spin_count));
            }
        }
        for (std::size_t mode = 0u; mode < mode_count; ++mode) {
            for (std::size_t phase = 0u; phase < input.seed_phase_count; ++phase) {
                const double value = seed_basis[phase * mode_count + mode] /
                    static_cast<double>(input.seed_phase_count);
                for (std::size_t spin = 0u; spin < input.spin_count; ++spin) {
                    for (std::size_t component = 0u; component < 2u; ++component) {
                        q_seed_coefficients[coefficient_index(
                            mode, spin, component, input.spin_count)] +=
                                value * q_seed_samples[q_index(
                                    phase, spin, component, input.spin_count)];
                    }
                }
            }
        }
        synthesize_coordinates(
            q_seed_coefficients.data(), basis, basis_derivative, phase_count,
            input.spin_count, input.harmonics, q_seed, q_seed_derivative);
        double speed_sq = 0.0;
        for (std::size_t phase = 0u; phase < phase_count; ++phase) {
            double weighted_speed_sq = 0.0;
            for (std::size_t spin = 0u; spin < input.spin_count; ++spin) {
                const double dq1 = q_seed_derivative[
                    q_index(phase, spin, 0u, input.spin_count)];
                const double dq2 = q_seed_derivative[
                    q_index(phase, spin, 1u, input.spin_count)];
                weighted_speed_sq += normalized_weights[spin] *
                    (dq1 * dq1 + dq2 * dq2);
            }
            speed_sq += weighted_speed_sq / static_cast<double>(phase_count);
        }
        phase_speed = std::sqrt(speed_sq);
        double seed_action = 0.0;
        for (std::size_t phase = 0u; phase < phase_count; ++phase) {
            double weighted_cross = 0.0;
            for (std::size_t spin = 0u; spin < input.spin_count; ++spin) {
                const double q1 = q_seed[q_index(phase, spin, 0u, input.spin_count)];
                const double q2 = q_seed[q_index(phase, spin, 1u, input.spin_count)];
                const double dq1 = q_seed_derivative[
                    q_index(phase, spin, 0u, input.spin_count)];
                const double dq2 = q_seed_derivative[
                    q_index(phase, spin, 1u, input.spin_count)];
                weighted_cross += normalized_weights[spin] * (q1 * dq2 - q2 * dq1);
            }
            seed_action += weighted_cross /
                (2.0 * static_cast<double>(phase_count));
        }
        target_action_normalized = input.target_action_j_s == 0.0
            ? seed_action
            : input.target_action_j_s / total_spin_action;
        if (input.target_action_j_s > 0.0 && std::isfinite(seed_action) &&
            seed_action > 0.0 && std::isfinite(target_action_normalized) &&
            target_action_normalized > 0.0) {
            // The action is quadratic in the nonzero Fourier modes of Q. A
            // global amplitude update gives Newton a seed on the requested
            // action surface, including when both actions are near FP64's
            // absolute residual floor.
            const double amplitude_scale = std::sqrt(target_action_normalized) /
                std::sqrt(seed_action);
            if (std::isfinite(amplitude_scale) && amplitude_scale > 0.0) {
                std::vector<double> candidate = q_seed_coefficients;
                for (std::size_t mode = 1u; mode < mode_count; ++mode) {
                    for (std::size_t spin = 0u; spin < input.spin_count; ++spin) {
                        for (std::size_t component = 0u; component < 2u; ++component) {
                            candidate[coefficient_index(
                                mode, spin, component, input.spin_count)] *= amplitude_scale;
                        }
                    }
                }
                std::vector<double> candidate_q;
                std::vector<double> candidate_q_derivative;
                bool chart_safe = synthesize_coordinates(
                    candidate.data(), basis, basis_derivative, phase_count,
                    input.spin_count, input.harmonics,
                    candidate_q, candidate_q_derivative);
                if (chart_safe) {
                    for (std::size_t node = 0u;
                         node < phase_count * input.spin_count; ++node) {
                        const double q1 = candidate_q[2u * node];
                        const double q2 = candidate_q[2u * node + 1u];
                        if (q1 * q1 + q2 * q2 >= 4.0 * (1.0 - 1.0e-12)) {
                            chart_safe = false;
                            break;
                        }
                    }
                }
                if (chart_safe) {
                    q_seed_coefficients = std::move(candidate);
                    q_seed = std::move(candidate_q);
                    q_seed_derivative = std::move(candidate_q_derivative);
                    double corrected_speed_sq = 0.0;
                    for (std::size_t phase = 0u; phase < phase_count; ++phase) {
                        double weighted_speed_sq = 0.0;
                        for (std::size_t spin = 0u; spin < input.spin_count; ++spin) {
                            const double dq1 = q_seed_derivative[
                                q_index(phase, spin, 0u, input.spin_count)];
                            const double dq2 = q_seed_derivative[
                                q_index(phase, spin, 1u, input.spin_count)];
                            weighted_speed_sq += normalized_weights[spin] *
                                (dq1 * dq1 + dq2 * dq2);
                        }
                        corrected_speed_sq += weighted_speed_sq /
                            static_cast<double>(phase_count);
                    }
                    phase_speed = std::sqrt(corrected_speed_sq);
                }
            }
        }
        orbit_scale = std::min(phase_speed, 1.0);
        std::size_t coefficient_count = 0u;
        if (!checked_product(mode_count, input.spin_count, &coefficient_count) ||
            !checked_product(coefficient_count, 2u, &coefficient_count) ||
            coefficient_count > std::numeric_limits<std::size_t>::max() - 2u) {
            throw std::bad_alloc();
        }
        state_count = coefficient_count + 2u;
        scale.resize(phase_count * input.spin_count);
        transverse.resize(phase_count * input.spin_count * 3u);
        magnetization.resize(phase_count * input.spin_count * 3u);
        effective_field.resize(phase_count * input.spin_count * 3u);
        canonical_residual.resize(phase_count * input.spin_count * 2u);
        snes_state.resize(state_count);
        snes_residual.resize(state_count);
    }
};

double projected_action_normalized(
    const double *coefficients,
    std::size_t harmonics,
    std::size_t spin_count,
    const std::vector<double> &normalized_weights) noexcept
{
    double action = 0.0;
    for (std::size_t harmonic = 1u; harmonic <= harmonics; ++harmonic) {
        const std::size_t cosine_mode = 2u * harmonic - 1u;
        const std::size_t sine_mode = 2u * harmonic;
        for (std::size_t spin = 0u; spin < spin_count; ++spin) {
            const double q1_cosine = coefficients[coefficient_index(
                cosine_mode, spin, 0u, spin_count)];
            const double q1_sine = coefficients[coefficient_index(
                sine_mode, spin, 0u, spin_count)];
            const double q2_cosine = coefficients[coefficient_index(
                cosine_mode, spin, 1u, spin_count)];
            const double q2_sine = coefficients[coefficient_index(
                sine_mode, spin, 1u, spin_count)];
            action += normalized_weights[spin] * static_cast<double>(harmonic) *
                (q1_cosine * q2_sine - q1_sine * q2_cosine);
        }
    }
    return action;
}

double phase_speed_from_coefficients(
    const double *coefficients,
    std::size_t harmonics,
    std::size_t spin_count,
    const std::vector<double> &normalized_weights) noexcept
{
    double speed_sq = 0.0;
    for (std::size_t harmonic = 1u; harmonic <= harmonics; ++harmonic) {
        const std::size_t cosine_mode = 2u * harmonic - 1u;
        const std::size_t sine_mode = 2u * harmonic;
        const double harmonic_value = static_cast<double>(harmonic);
        const double harmonic_sq = harmonic_value * harmonic_value;
        for (std::size_t spin = 0u; spin < spin_count; ++spin) {
            for (std::size_t component = 0u; component < 2u; ++component) {
                const double cosine = coefficients[coefficient_index(
                    cosine_mode, spin, component, spin_count)];
                const double sine = coefficients[coefficient_index(
                    sine_mode, spin, component, spin_count)];
                speed_sq += normalized_weights[spin] * harmonic_sq *
                    (cosine * cosine + sine * sine);
            }
        }
    }
    return std::sqrt(speed_sq);
}

bool validate_palc_anchors(
    const ConservativeOrbitProblem &problem,
    const ConservativeOrbitResult &previous,
    const ConservativeOrbitResult &current,
    std::size_t expected_phase_samples,
    std::size_t expected_validation_samples,
    char *error,
    std::size_t error_capacity)
{
    if (fingerprint_is_zero(problem.physics_fingerprint) ||
        previous.physics_fingerprint != problem.physics_fingerprint ||
        current.physics_fingerprint != problem.physics_fingerprint) {
        write_message(error, error_capacity,
                      "PALC requires matching nonzero physics fingerprints on both certified anchors");
        return false;
    }
    if (previous.certified == false || current.certified == false) {
        write_message(error, error_capacity,
                      "PALC anchors must be positively certified conservative orbits");
        return false;
    }
    std::size_t mode_count = 0u;
    std::size_t coefficient_count = 0u;
    std::size_t sampled_count = 0u;
    if (problem.harmonics > (std::numeric_limits<std::size_t>::max() - 1u) / 2u ||
        !checked_product(2u, problem.harmonics, &mode_count) ||
        mode_count == std::numeric_limits<std::size_t>::max() ||
        !checked_product(problem.spin_count, mode_count + 1u, &coefficient_count) ||
        !checked_product(coefficient_count, 2u, &coefficient_count) ||
        !checked_product(problem.spin_count, current.seed_phase_count, &sampled_count) ||
        !checked_product(sampled_count, 3u, &sampled_count)) {
        write_message(error, error_capacity, "PALC anchor dimensions overflow");
        return false;
    }
    std::vector<double> reference(problem.reference_m_aos,
                                  problem.reference_m_aos + 3u * problem.spin_count);
    orbit_chart::normalize_reference(reference);
    const ConservativeOrbitResult *anchors[2] = {&previous, &current};
    for (const ConservativeOrbitResult *anchor : anchors) {
        if (anchor->spin_count != problem.spin_count ||
            anchor->harmonics != problem.harmonics ||
            anchor->seed_phase_count == 0u ||
            anchor->seed_phase_count != current.seed_phase_count ||
            anchor->phase_samples != expected_phase_samples ||
            anchor->validation_samples != expected_validation_samples ||
            anchor->q_coefficients_aos.size() != coefficient_count ||
            anchor->sampled_m_aos.size() != sampled_count ||
            anchor->reference_m_aos.size() != 3u * problem.spin_count ||
            anchor->tangent_frame_xyz.size() != 6u * problem.spin_count) {
            write_message(error, error_capacity,
                          "PALC anchors have incompatible spin, Fourier, phase, or chart layouts");
            return false;
        }
        if (!all_finite(anchor->q_coefficients_aos.data(), coefficient_count) ||
            !all_finite(anchor->sampled_m_aos.data(), sampled_count) ||
            !all_finite(anchor->reference_m_aos.data(), 3u * problem.spin_count) ||
            !all_finite(anchor->tangent_frame_xyz.data(), 6u * problem.spin_count) ||
            !std::isfinite(anchor->angular_frequency_rad_s) ||
            anchor->angular_frequency_rad_s <= 0.0 ||
            !close_relative(anchor->frequency_reference_rad_s,
                            problem.frequency_seed_rad_s, 1.0e-12) ||
            !std::isfinite(anchor->action_j_s) || anchor->action_j_s <= 0.0 ||
            !std::isfinite(anchor->projected_residual) || anchor->projected_residual < 0.0 ||
            anchor->projected_residual > problem.residual_rtol ||
            !std::isfinite(anchor->relative_llg_residual) || anchor->relative_llg_residual < 0.0 ||
            anchor->relative_llg_residual > problem.residual_rtol ||
            !std::isfinite(anchor->unfolding_parameter)) {
            write_message(error, error_capacity,
                          "PALC anchor is not finite or does not meet the requested orbit tolerances");
            return false;
        }
        for (std::size_t index = 0u; index < 3u * problem.spin_count; ++index) {
            if (std::abs(anchor->reference_m_aos[index] - reference[index]) >
                1.0e-12) {
                write_message(error, error_capacity,
                              "PALC anchors do not share the current Lambert chart reference");
                return false;
            }
        }
        for (std::size_t index = 0u; index < sampled_count; index += 3u) {
            const double *magnetization = anchor->sampled_m_aos.data() + index;
            const double norm = std::sqrt(
                magnetization[0] * magnetization[0] +
                magnetization[1] * magnetization[1] +
                magnetization[2] * magnetization[2]);
            const double *axis = reference.data() + 3u * ((index / 3u) % problem.spin_count);
            if (!std::isfinite(norm) || std::abs(norm - 1.0) > 1.0e-8 ||
                orbit_chart::reaches_antipode(magnetization, axis)) {
                write_message(error, error_capacity,
                              "PALC anchor samples leave the unit sphere or Lambert chart");
                return false;
            }
        }
    }
    std::vector<double> expected_frames;
    if (!make_tangent_frames(reference.data(), problem.spin_count, expected_frames)) {
        write_message(error, error_capacity,
                      "failed to construct the PALC Lambert chart tangent frame");
        return false;
    }
    for (const ConservativeOrbitResult *anchor : anchors) {
        for (std::size_t index = 0u; index < expected_frames.size(); ++index) {
            if (std::abs(anchor->tangent_frame_xyz[index] - expected_frames[index]) > 1.0e-12) {
                write_message(error, error_capacity,
                              "PALC anchors use incompatible Lambert chart tangent frames");
                return false;
            }
        }
    }
    return true;
}

ConservativeOrbitStatus configure_palc(
    ResidualWorkspace &workspace,
    const ConservativeOrbitResult &previous,
    const ConservativeOrbitResult &current,
    double arclength_step,
    char *error,
    std::size_t error_capacity)
{
    if (!std::isfinite(arclength_step) || arclength_step <= 0.0) {
        write_message(error, error_capacity,
                      "PALC arclength step must be positive and finite");
        return ConservativeOrbitStatus::invalid_input;
    }
    const std::size_t coefficient_count = workspace.state_count - 2u;
    std::vector<double> aligned_previous;
    if (!align_orbit_phase(
            current.q_coefficients_aos, previous.q_coefficients_aos,
            workspace.problem.harmonics, workspace.problem.spin_count,
            workspace.normalized_weights, aligned_previous)) {
        write_message(error, error_capacity,
                      "failed to phase-align the two PALC orbit anchors");
        return ConservativeOrbitStatus::invalid_input;
    }
    const double previous_projected_action = projected_action_normalized(
        aligned_previous.data(), workspace.problem.harmonics,
        workspace.problem.spin_count, workspace.normalized_weights);
    const double current_projected_action = projected_action_normalized(
        current.q_coefficients_aos.data(), workspace.problem.harmonics,
        workspace.problem.spin_count, workspace.normalized_weights);
    const double previous_stored_action = previous.action_j_s / workspace.total_spin_action;
    const double current_stored_action = current.action_j_s / workspace.total_spin_action;
    const double previous_action_error = std::abs(
        previous_projected_action - previous_stored_action) /
        std::max(std::abs(previous_projected_action), std::abs(previous_stored_action));
    const double current_action_error = std::abs(
        current_projected_action - current_stored_action) /
        std::max(std::abs(current_projected_action), std::abs(current_stored_action));
    if (!std::isfinite(previous_action_error) ||
        previous_action_error > workspace.problem.residual_rtol ||
        !std::isfinite(current_action_error) ||
        current_action_error > workspace.problem.residual_rtol) {
        write_message(error, error_capacity,
                      "PALC anchor dense action does not match its projected Fourier action");
        return ConservativeOrbitStatus::invalid_input;
    }

    workspace.q_seed_coefficients = current.q_coefficients_aos;
    if (!synthesize_coordinates(
            workspace.q_seed_coefficients.data(), workspace.basis,
            workspace.basis_derivative, workspace.phase_count,
            workspace.problem.spin_count, workspace.problem.harmonics,
            workspace.q_seed, workspace.q_seed_derivative)) {
        write_message(error, error_capacity,
                      "current PALC anchor has non-finite Fourier coordinates");
        return ConservativeOrbitStatus::invalid_input;
    }
    workspace.phase_speed = phase_speed_from_coefficients(
        workspace.q_seed_coefficients.data(), workspace.problem.harmonics,
        workspace.problem.spin_count, workspace.normalized_weights);
    workspace.orbit_scale = std::min(workspace.phase_speed, 1.0);
    workspace.target_action_normalized = current_projected_action;
    if (!std::isfinite(workspace.phase_speed) || workspace.phase_speed <= 1.0e-12 ||
        !std::isfinite(workspace.target_action_normalized) ||
        workspace.target_action_normalized <= 0.0) {
        write_message(error, error_capacity,
                      "PALC current anchor must be nonstationary with positive action");
        return ConservativeOrbitStatus::invalid_input;
    }

    const double frequency_scale = workspace.problem.frequency_seed_rad_s;
    const double current_frequency = current.angular_frequency_rad_s / frequency_scale;
    const double frequency_delta =
        (current.angular_frequency_rad_s - previous.angular_frequency_rad_s) / frequency_scale;
    const double action_delta =
        (current.action_j_s - previous.action_j_s) / workspace.total_spin_action;
    double secant_norm_sq = frequency_delta * frequency_delta + action_delta * action_delta;
    workspace.palc_tangent_q.assign(coefficient_count, 0.0);
    for (std::size_t mode = 0u; mode < workspace.mode_count; ++mode) {
        for (std::size_t spin = 0u; spin < workspace.problem.spin_count; ++spin) {
            for (std::size_t component = 0u; component < 2u; ++component) {
                const std::size_t index = coefficient_index(
                    mode, spin, component, workspace.problem.spin_count);
                const double difference =
                    current.q_coefficients_aos[index] - aligned_previous[index];
                workspace.palc_tangent_q[index] = difference;
                secant_norm_sq += workspace.normalized_weights[spin] *
                    difference * difference;
            }
        }
    }
    // Resolve the secant relative to the anchors. A fixed absolute floor
    // can discard two distinct small cones before the corrector is tried.
    const double secant_floor = 64.0 * std::numeric_limits<double>::epsilon() *
        std::max({1.0, current_frequency, current_stored_action, workspace.phase_speed});
    if (!std::isfinite(secant_norm_sq) || secant_norm_sq <= secant_floor * secant_floor) {
        write_message(error, error_capacity,
                      "PALC anchors do not define a nonstationary oriented branch tangent");
        return ConservativeOrbitStatus::invalid_input;
    }
    const double inverse_norm = 1.0 / std::sqrt(secant_norm_sq);
    for (double &component : workspace.palc_tangent_q) {
        component *= inverse_norm;
    }
    workspace.palc_tangent_frequency = frequency_delta * inverse_norm;
    workspace.palc_tangent_action = action_delta * inverse_norm;
    workspace.palc_predictor_q = current.q_coefficients_aos;
    for (std::size_t index = 0u; index < coefficient_count; ++index) {
        workspace.palc_predictor_q[index] +=
            arclength_step * workspace.palc_tangent_q[index];
    }
    workspace.palc_predictor_frequency =
        current_frequency + arclength_step * workspace.palc_tangent_frequency;
    workspace.palc_predictor_action =
        current_stored_action + arclength_step * workspace.palc_tangent_action;
    if (!all_finite(workspace.palc_predictor_q.data(), coefficient_count) ||
        !std::isfinite(workspace.palc_predictor_frequency) ||
        workspace.palc_predictor_frequency <= 0.0 ||
        !std::isfinite(workspace.palc_predictor_action)) {
        write_message(error, error_capacity,
                      "PALC predictor is non-finite or has nonpositive frequency");
        return ConservativeOrbitStatus::nonlinear_solve_failed;
    }
    workspace.palc_mode = true;
    return ConservativeOrbitStatus::success;
}

double palc_projection(
    const ResidualWorkspace &workspace,
    const double *state,
    const std::vector<double> &origin_q,
    double frequency_delta,
    double action_delta) noexcept
{
    double hyperplane = 0.0;
    for (std::size_t mode = 0u; mode < workspace.mode_count; ++mode) {
        for (std::size_t spin = 0u; spin < workspace.problem.spin_count; ++spin) {
            for (std::size_t component = 0u; component < 2u; ++component) {
                const std::size_t index = coefficient_index(
                    mode, spin, component, workspace.problem.spin_count);
                hyperplane += workspace.normalized_weights[spin] *
                    workspace.palc_tangent_q[index] *
                    (state[index] - origin_q[index]);
            }
        }
    }
    hyperplane += workspace.palc_tangent_frequency * frequency_delta;
    hyperplane += workspace.palc_tangent_action * action_delta;
    return hyperplane;
}

bool evaluate_residual(
    ResidualWorkspace &workspace,
    const double *state,
    double *residual)
{
    workspace.failure = EvaluationFailure::none;
    workspace.failure_message[0] = '\0';
    const std::size_t spin_count = workspace.problem.spin_count;
    const std::size_t harmonic_count = workspace.problem.harmonics;
    const std::size_t coefficient_count = workspace.state_count - 2u;
    if (!synthesize_coordinates(
            state, workspace.basis, workspace.basis_derivative,
            workspace.phase_count, spin_count, harmonic_count,
            workspace.q, workspace.q_derivative)) {
        workspace.failure = EvaluationFailure::nonfinite;
        write_message(workspace.failure_message.data(), workspace.failure_message.size(),
                      "Lambert-Darboux coordinates contain non-finite values");
        return false;
    }
    if (!map_to_sphere(
            workspace.q, workspace.reference.data(), workspace.frames,
            workspace.phase_count, spin_count, workspace.scale,
            workspace.transverse, workspace.magnetization)) {
        workspace.failure = EvaluationFailure::chart;
        write_message(workspace.failure_message.data(), workspace.failure_message.size(),
                      "Lambert-Darboux chart reached its antipode during the solve");
        return false;
    }
    std::fill(
        workspace.effective_field.begin(), workspace.effective_field.end(),
        std::numeric_limits<double>::quiet_NaN());
    if (!workspace.problem.field.evaluate_batch(
            workspace.problem.field.user_context,
            workspace.phase_count,
            spin_count,
            workspace.phases.data(),
            workspace.magnetization.data(),
            workspace.effective_field.data(),
            workspace.failure_message.data(),
            workspace.failure_message.size())) {
        workspace.failure = EvaluationFailure::callback;
        if (workspace.failure_message[0] == '\0') {
            write_message(workspace.failure_message.data(), workspace.failure_message.size(),
                          "effective-field batch callback failed");
        }
        return false;
    }
    if (!all_finite(workspace.effective_field.data(), workspace.effective_field.size())) {
        workspace.failure = EvaluationFailure::nonfinite;
        write_message(workspace.failure_message.data(), workspace.failure_message.size(),
                      "effective-field callback returned non-finite A/m values");
        return false;
    }

    const double field_scale = workspace.problem.gamma0_m_per_a_s /
        workspace.problem.frequency_seed_rad_s;
    const double frequency_scale = state[coefficient_count];
    const double unfolding = state[coefficient_count + 1u];
    const double inverse_phase_count = 1.0 /
        static_cast<double>(workspace.phase_count);
    std::fill(residual, residual + workspace.state_count, 0.0);

    for (std::size_t phase = 0u; phase < workspace.phase_count; ++phase) {
        for (std::size_t spin = 0u; spin < spin_count; ++spin) {
            const std::size_t node = phase * spin_count + spin;
            const std::size_t q_offset = 2u * node;
            const std::size_t m_offset = 3u * node;
            const double q1 = workspace.q[q_offset];
            const double q2 = workspace.q[q_offset + 1u];
            const double dq1 = workspace.q_derivative[q_offset];
            const double dq2 = workspace.q_derivative[q_offset + 1u];
            const double scale = workspace.scale[node];
            const double *m0 = workspace.reference.data() + 3u * spin;
            const double *frame = workspace.frames.data() + 6u * spin;
            const double *transverse = workspace.transverse.data() + m_offset;
            const double *field = workspace.effective_field.data() + m_offset;
            const double h0 = field_scale * field[0];
            const double h1 = field_scale * field[1];
            const double h2 = field_scale * field[2];
            const double field_dot_reference = h0 * m0[0] + h1 * m0[1] + h2 * m0[2];
            const double field_dot_transverse =
                h0 * transverse[0] + h1 * transverse[1] + h2 * transverse[2];
            const double common = field_dot_reference +
                field_dot_transverse / (4.0 * scale);
            const double field_q1 = scale *
                (h0 * frame[0] + h1 * frame[1] + h2 * frame[2]) - q1 * common;
            const double field_q2 = scale *
                (h0 * frame[3] + h1 * frame[4] + h2 * frame[5]) - q2 * common;

            // This is the exact cotangent pullback of H through the fixed
            // Lambert-Darboux map. The one auxiliary unknown unfolds phase.
            workspace.canonical_residual[q_offset] =
                -field_q1 - frequency_scale * dq2 + unfolding * dq1;
            workspace.canonical_residual[q_offset + 1u] =
                -field_q2 + frequency_scale * dq1 + unfolding * dq2;

            const double q_seed1 = workspace.q_seed[q_offset];
            const double q_seed2 = workspace.q_seed[q_offset + 1u];
            const double dq_seed1 = workspace.q_seed_derivative[q_offset];
            const double dq_seed2 = workspace.q_seed_derivative[q_offset + 1u];
            residual[coefficient_count] += inverse_phase_count *
                workspace.normalized_weights[spin] *
                ((q1 - q_seed1) * dq_seed1 + (q2 - q_seed2) * dq_seed2) /
                workspace.phase_speed;
            residual[coefficient_count + 1u] += inverse_phase_count *
                workspace.normalized_weights[spin] *
                (q1 * dq2 - q2 * dq1) / 2.0;
        }
    }
    if (workspace.palc_mode) {
        residual[coefficient_count + 1u] = palc_projection(
            workspace, state, workspace.palc_predictor_q,
            state[coefficient_count] - workspace.palc_predictor_frequency,
            residual[coefficient_count + 1u] - workspace.palc_predictor_action);
    } else {
        residual[coefficient_count + 1u] =
            (residual[coefficient_count + 1u] - workspace.target_action_normalized) /
            workspace.target_action_normalized;
    }
    residual[coefficient_count] /= workspace.orbit_scale;

    for (std::size_t mode = 0u; mode < workspace.mode_count; ++mode) {
        for (std::size_t phase = 0u; phase < workspace.phase_count; ++phase) {
            const double weight = workspace.basis[
                phase * workspace.mode_count + mode] * inverse_phase_count;
            for (std::size_t spin = 0u; spin < spin_count; ++spin) {
                for (std::size_t component = 0u; component < 2u; ++component) {
                    residual[coefficient_index(
                        mode, spin, component, spin_count)] += weight *
                        workspace.canonical_residual[
                            q_index(phase, spin, component, spin_count)] /
                        workspace.orbit_scale;
                }
            }
        }
    }
    if (!all_finite(residual, workspace.state_count)) {
        workspace.failure = EvaluationFailure::nonfinite;
        write_message(workspace.failure_message.data(), workspace.failure_message.size(),
                      "harmonic-balance residual contains non-finite values");
        return false;
    }
    return true;
}

double fit_seed_frequency(const ResidualWorkspace &workspace) noexcept
{
    double numerator = 0.0;
    double denominator = 0.0;
    for (std::size_t phase = 0u; phase < workspace.phase_count; ++phase) {
        for (std::size_t spin = 0u; spin < workspace.problem.spin_count; ++spin) {
            const std::size_t index = 2u * (phase * workspace.problem.spin_count + spin);
            const double tangent_1 = -workspace.q_derivative[index + 1u];
            const double tangent_2 = workspace.q_derivative[index];
            const double weight = workspace.normalized_weights[spin];
            numerator += weight *
                (workspace.canonical_residual[index] * tangent_1 +
                 workspace.canonical_residual[index + 1u] * tangent_2);
            denominator += weight * (tangent_1 * tangent_1 + tangent_2 * tangent_2);
        }
    }
    return denominator > 0.0 ? 1.0 - numerator / denominator : 1.0;
}

struct SnesCallbackContext {
    ResidualWorkspace *workspace = nullptr;
};

PetscErrorCode snes_residual_callback(
    SNES,
    Vec input,
    Vec output,
    void *raw_context) noexcept
{
    auto *context = static_cast<SnesCallbackContext *>(raw_context);
    if (context == nullptr || context->workspace == nullptr || input == nullptr || output == nullptr) {
        return PETSC_ERR_ARG_WRONGSTATE;
    }
    const PetscScalar *input_values = nullptr;
    PetscScalar *output_values = nullptr;
    PetscErrorCode error = VecGetArrayRead(input, &input_values);
    if (error != PETSC_SUCCESS) {
        return error;
    }
    error = VecGetArray(output, &output_values);
    if (error != PETSC_SUCCESS) {
        (void)VecRestoreArrayRead(input, &input_values);
        return error;
    }
    for (std::size_t index = 0u; index < context->workspace->state_count; ++index) {
        context->workspace->snes_state[index] =
            static_cast<double>(PetscRealPart(input_values[index]));
    }
    bool evaluated = false;
    try {
        evaluated = evaluate_residual(
            *context->workspace,
            context->workspace->snes_state.data(),
            context->workspace->snes_residual.data());
    } catch (...) {
        context->workspace->failure = EvaluationFailure::nonfinite;
        write_message(context->workspace->failure_message.data(),
                      context->workspace->failure_message.size(),
                      "allocation or exception in matrix-free SNES residual callback");
    }
    if (evaluated) {
        for (std::size_t index = 0u; index < context->workspace->state_count; ++index) {
            output_values[index] = static_cast<PetscScalar>(
                context->workspace->snes_residual[index]);
        }
    }
    const PetscErrorCode output_restore = VecRestoreArray(output, &output_values);
    const PetscErrorCode input_restore = VecRestoreArrayRead(input, &input_values);
    if (output_restore != PETSC_SUCCESS) {
        return output_restore;
    }
    if (input_restore != PETSC_SUCCESS) {
        return input_restore;
    }
    return evaluated ? PETSC_SUCCESS : PETSC_ERR_USER;
}

class PetscErrorHandlerScope {
public:
    bool push() noexcept
    {
        if (active_) {
            return true;
        }
        if (PetscPushErrorHandler(PetscReturnErrorHandler, nullptr) != PETSC_SUCCESS) {
            return false;
        }
        active_ = true;
        return true;
    }

    bool pop() noexcept
    {
        if (!active_) {
            return true;
        }
        active_ = false;
        if (PetscPopErrorHandler() != PETSC_SUCCESS) {
            fullmag::fem::runtime::mark_petsc_slepc_process_unsafe_locked();
            return false;
        }
        return true;
    }

    ~PetscErrorHandlerScope() noexcept
    {
        (void)pop();
    }

private:
    bool active_ = false;
};

struct PetscResources {
    SNES snes = nullptr;
    Vec input = nullptr;
    Vec residual = nullptr;
    bool cleanup_failed = false;
    bool closed = false;

    bool close() noexcept
    {
        if (closed) {
            return !cleanup_failed;
        }
        closed = true;
        PetscErrorCode first_error = PETSC_SUCCESS;
        if (snes != nullptr) {
            const PetscErrorCode error = SNESDestroy(&snes);
            if (error != PETSC_SUCCESS && first_error == PETSC_SUCCESS) {
                first_error = error;
            }
        }
        if (residual != nullptr) {
            const PetscErrorCode error = VecDestroy(&residual);
            if (error != PETSC_SUCCESS && first_error == PETSC_SUCCESS) {
                first_error = error;
            }
        }
        if (input != nullptr) {
            const PetscErrorCode error = VecDestroy(&input);
            if (error != PETSC_SUCCESS && first_error == PETSC_SUCCESS) {
                first_error = error;
            }
        }
        cleanup_failed = first_error != PETSC_SUCCESS;
        if (cleanup_failed) {
            fullmag::fem::runtime::mark_petsc_slepc_process_unsafe_locked();
            return false;
        }
        return true;
    }

    ~PetscResources() noexcept
    {
        (void)close();
    }
};

bool initialize_petsc_locked(char *error, std::size_t error_capacity) noexcept
{
    if (fullmag::fem::runtime::petsc_slepc_process_is_unsafe_locked()) {
        write_message(error, error_capacity,
                      "PETSc/SLEPc process state is quarantined after an earlier cleanup failure");
        return false;
    }
    PetscBool initialized = PETSC_FALSE;
    if (PetscInitialized(&initialized) != PETSC_SUCCESS) {
        write_message(error, error_capacity, "PetscInitialized failed");
        return false;
    }
    if (initialized == PETSC_FALSE &&
        PetscInitializeNoArguments() != PETSC_SUCCESS) {
        fullmag::fem::runtime::mark_petsc_slepc_process_unsafe_locked();
        write_message(error, error_capacity, "PetscInitializeNoArguments failed");
        return false;
    }
    return true;
}

struct SnesDiagnostics {
    SNESConvergedReason reason = SNES_CONVERGED_ITERATING;
    KSPConvergedReason linear_reason = KSP_CONVERGED_ITERATING;
    PetscInt iterations = 0;
};

bool run_snes(
    ResidualWorkspace &workspace,
    std::vector<double> &state,
    PetscInt max_iterations,
    SnesDiagnostics &diagnostics,
    char *error_message,
    std::size_t error_capacity) noexcept
{
    PetscResources resources{};
    SnesCallbackContext callback_context{&workspace};
    PetscErrorCode error = SNESCreate(PETSC_COMM_SELF, &resources.snes);
    if (error == PETSC_SUCCESS) {
        error = VecCreateSeq(
            PETSC_COMM_SELF, static_cast<PetscInt>(workspace.state_count), &resources.input);
    }
    if (error == PETSC_SUCCESS) {
        error = VecDuplicate(resources.input, &resources.residual);
    }
    if (error == PETSC_SUCCESS) {
        PetscScalar *initial_values = nullptr;
        error = VecGetArray(resources.input, &initial_values);
        if (error == PETSC_SUCCESS) {
            for (std::size_t index = 0u; index < workspace.state_count; ++index) {
                initial_values[index] = static_cast<PetscScalar>(state[index]);
            }
            error = VecRestoreArray(resources.input, &initial_values);
        }
    }
    if (error == PETSC_SUCCESS) {
        error = SNESSetType(resources.snes, SNESNEWTONLS);
    }
    if (error == PETSC_SUCCESS) {
        error = SNESSetFunction(
            resources.snes, resources.residual, snes_residual_callback, &callback_context);
    }
    if (error == PETSC_SUCCESS) {
        // The global Jacobian remains a PETSc matrix-free operator.  No dense
        // coefficient Jacobian or linearized mode basis is materialized.
        error = SNESSetUseMatrixFree(resources.snes, PETSC_FALSE, PETSC_TRUE);
    }
    const double projected_tolerance = std::min(
        1.0e-10, 0.01 * workspace.problem.residual_rtol);
    if (error == PETSC_SUCCESS) {
        error = SNESSetTolerances(
            resources.snes, 0.0, projected_tolerance, 1.0e-12,
            max_iterations, PETSC_DEFAULT);
    }
    KSP ksp = nullptr;
    PC pc = nullptr;
    if (error == PETSC_SUCCESS) {
        error = SNESGetKSP(resources.snes, &ksp);
    }
    if (error == PETSC_SUCCESS) {
        error = KSPSetType(ksp, KSPGMRES);
    }
    if (error == PETSC_SUCCESS) {
        error = KSPGetPC(ksp, &pc);
    }
    if (error == PETSC_SUCCESS) {
        error = PCSetType(pc, PCNONE);
    }
    if (error == PETSC_SUCCESS) {
        error = KSPSetTolerances(
            ksp, 1.0e-8, PETSC_DEFAULT, PETSC_DEFAULT, PETSC_DEFAULT);
    }
    if (error == PETSC_SUCCESS) {
        error = SNESSolve(resources.snes, nullptr, resources.input);
    }
    if (error == PETSC_SUCCESS) {
        error = SNESGetConvergedReason(resources.snes, &diagnostics.reason);
    }
    if (error == PETSC_SUCCESS) {
        error = SNESGetIterationNumber(resources.snes, &diagnostics.iterations);
    }
    if (error == PETSC_SUCCESS) {
        error = KSPGetConvergedReason(ksp, &diagnostics.linear_reason);
    }
    if (error == PETSC_SUCCESS) {
        const PetscScalar *solved = nullptr;
        error = VecGetArrayRead(resources.input, &solved);
        if (error == PETSC_SUCCESS) {
            for (std::size_t index = 0u; index < workspace.state_count; ++index) {
                state[index] = static_cast<double>(PetscRealPart(solved[index]));
            }
            error = VecRestoreArrayRead(resources.input, &solved);
        }
    }
    const bool cleaned = resources.close();
    if (!cleaned) {
        write_message(error_message, error_capacity,
                      "PETSc SNES cleanup failed; PETSc/SLEPc process is quarantined");
        return false;
    }
    if (error != PETSC_SUCCESS) {
        if (workspace.failure != EvaluationFailure::none) {
            write_message(error_message, error_capacity,
                          workspace.failure_message.data());
        } else {
            write_integer_message(
                error_message, error_capacity,
                "PETSc matrix-free SNES failed with error %d", static_cast<int>(error));
        }
        return false;
    }
    return true;
}

double max_abs(const double *values, std::size_t count) noexcept
{
    double maximum = 0.0;
    for (std::size_t index = 0u; index < count; ++index) {
        maximum = std::max(maximum, std::abs(values[index]));
    }
    return maximum;
}

bool validate_problem(
    const ConservativeOrbitProblem &problem,
    std::size_t *out_phase_samples,
    std::size_t *out_validation_samples,
    std::size_t *out_state_count,
    char *error,
    std::size_t error_capacity) noexcept
{
    if (problem.spin_count == 0u || problem.seed_phase_count == 0u ||
        problem.harmonics == 0u || problem.seed_m_aos == nullptr ||
        problem.reference_m_aos == nullptr || problem.spin_action_j_s == nullptr ||
        problem.field.evaluate_batch == nullptr || out_phase_samples == nullptr ||
        out_validation_samples == nullptr || out_state_count == nullptr) {
        write_message(error, error_capacity,
                      "conservative orbit requires non-empty seeds, references, weights, and field callback");
        return false;
    }
    if (problem.harmonics > (std::numeric_limits<std::size_t>::max() - 1u) / 2u) {
        write_message(error, error_capacity, "harmonic count overflows Fourier mode layout");
        return false;
    }
    const std::size_t mode_count = 2u * problem.harmonics + 1u;
    if (problem.seed_phase_count < mode_count) {
        write_message(error, error_capacity,
                      "seed grid must contain at least 2K+1 phases");
        return false;
    }
    if (!std::isfinite(problem.gamma0_m_per_a_s) || problem.gamma0_m_per_a_s <= 0.0 ||
        !std::isfinite(problem.frequency_seed_rad_s) || problem.frequency_seed_rad_s <= 0.0 ||
        !std::isfinite(problem.residual_rtol) || problem.residual_rtol <= 0.0 ||
        problem.residual_rtol >= 1.0 || problem.max_iterations == 0u ||
        !std::isfinite(problem.target_action_j_s) || problem.target_action_j_s < 0.0) {
        write_message(error, error_capacity,
                      "frequency, gamma, residual tolerance, iteration limit, or action target is invalid");
        return false;
    }
    std::size_t phase_samples = problem.phase_samples;
    if (phase_samples == 0u) {
        if (problem.harmonics > (std::numeric_limits<std::size_t>::max() - 1u) / 8u) {
            write_message(error, error_capacity, "default phase sample count overflows");
            return false;
        }
        phase_samples = std::max<std::size_t>(8u * problem.harmonics + 1u, 64u);
    }
    if (problem.harmonics > (std::numeric_limits<std::size_t>::max() - 1u) / 4u ||
        phase_samples < 4u * problem.harmonics + 1u) {
        write_message(error, error_capacity,
                      "harmonic-balance phase grid must contain at least 4K+1 points");
        return false;
    }
    std::size_t minimum_validation_samples = 0u;
    if (phase_samples > (std::numeric_limits<std::size_t>::max() - 1u) / 2u) {
        write_message(error, error_capacity, "validation phase count overflows");
        return false;
    }
    minimum_validation_samples = 2u * phase_samples + 1u;
    const std::size_t validation_samples = problem.validation_samples == 0u
        ? minimum_validation_samples
        : problem.validation_samples;
    if (validation_samples < minimum_validation_samples) {
        write_message(error, error_capacity,
                      "independent full-LLG validation grid must be at least 2N+1 points");
        return false;
    }
    std::size_t seed_values = 0u;
    std::size_t reference_values = 0u;
    std::size_t frame_values = 0u;
    std::size_t coefficient_count = 0u;
    std::size_t state_count = 0u;
    std::size_t phase_basis_values = 0u;
    std::size_t seed_basis_values = 0u;
    std::size_t validation_basis_values = 0u;
    if (!checked_product(problem.seed_phase_count, problem.spin_count, &seed_values) ||
        !checked_product(seed_values, 3u, &seed_values) ||
        !checked_product(problem.spin_count, 3u, &reference_values) ||
        !checked_product(problem.spin_count, 6u, &frame_values) ||
        !checked_product(mode_count, problem.spin_count, &coefficient_count) ||
        !checked_product(coefficient_count, 2u, &coefficient_count) ||
        coefficient_count > std::numeric_limits<std::size_t>::max() - 2u ||
        !checked_product(phase_samples, mode_count, &phase_basis_values) ||
        !checked_product(problem.seed_phase_count, mode_count, &seed_basis_values) ||
        !checked_product(validation_samples, mode_count, &validation_basis_values)) {
        write_message(error, error_capacity, "conservative orbit input dimensions overflow");
        return false;
    }
    (void)frame_values;
    (void)phase_basis_values;
    (void)seed_basis_values;
    (void)validation_basis_values;
    state_count = coefficient_count + 2u;
    std::size_t field_values = 0u;
    if (!checked_product(phase_samples, problem.spin_count, &field_values) ||
        !checked_product(field_values, 3u, &field_values) ||
        !checked_product(validation_samples, problem.spin_count, &field_values) ||
        !checked_product(field_values, 3u, &field_values)) {
        write_message(error, error_capacity, "conservative orbit field batch dimensions overflow");
        return false;
    }
    if (!all_finite(problem.reference_m_aos, reference_values) ||
        !all_finite(problem.seed_m_aos, seed_values) ||
        !all_finite(problem.spin_action_j_s, problem.spin_count)) {
        write_message(error, error_capacity, "conservative orbit inputs contain non-finite values");
        return false;
    }
    for (std::size_t spin = 0u; spin < problem.spin_count; ++spin) {
        double reference_norm_sq = 0.0;
        for (std::size_t component = 0u; component < 3u; ++component) {
            const double value = problem.reference_m_aos[3u * spin + component];
            reference_norm_sq += value * value;
        }
        if (std::abs(std::sqrt(reference_norm_sq) - 1.0) > 1.0e-10 ||
            problem.spin_action_j_s[spin] <= 0.0) {
            write_message(error, error_capacity,
                          "reference spins must be unit vectors and action weights positive");
            return false;
        }
    }
    for (std::size_t index = 0u; index < seed_values; index += 3u) {
        const double norm = std::sqrt(
            problem.seed_m_aos[index] * problem.seed_m_aos[index] +
            problem.seed_m_aos[index + 1u] * problem.seed_m_aos[index + 1u] +
            problem.seed_m_aos[index + 2u] * problem.seed_m_aos[index + 2u]);
        if (std::abs(norm - 1.0) > 1.0e-10) {
            write_message(error, error_capacity,
                          "seed magnetization must contain unit vectors");
            return false;
        }
    }
    double total_weight = 0.0;
    for (std::size_t spin = 0u; spin < problem.spin_count; ++spin) {
        total_weight += problem.spin_action_j_s[spin];
    }
    if (!std::isfinite(total_weight) || total_weight <= 0.0) {
        write_message(error, error_capacity, "sum of spin action weights must be positive and finite");
        return false;
    }
    for (std::size_t phase = 0u; phase < problem.seed_phase_count; ++phase) {
        for (std::size_t spin = 0u; spin < problem.spin_count; ++spin) {
            const double *m = problem.seed_m_aos + 3u *
                (phase * problem.spin_count + spin);
            const double *m0 = problem.reference_m_aos + 3u * spin;
            if (orbit_chart::reaches_antipode(m, m0)) {
                write_message(error, error_capacity,
                              "seed magnetization intersects the antipode of its Lambert chart");
                return false;
            }
        }
    }
    if (state_count > static_cast<std::size_t>(std::numeric_limits<PetscInt>::max()) ||
        problem.max_iterations > static_cast<std::size_t>(std::numeric_limits<PetscInt>::max())) {
        write_message(error, error_capacity,
                      "conservative orbit dimensions exceed the PETSc integer range");
        return false;
    }
    *out_phase_samples = phase_samples;
    *out_validation_samples = validation_samples;
    *out_state_count = state_count;
    return true;
}

} // namespace

static ConservativeOrbitStatus solve_conservative_orbit_impl(
    const ConservativeOrbitProblem &problem,
    ConservativeOrbitResult *out_result,
    char *error_message,
    std::size_t error_capacity,
    const ContinuationRequest *continuation) noexcept
{
    if (out_result == nullptr) {
        write_message(error_message, error_capacity, "conservative orbit result pointer is null");
        return ConservativeOrbitStatus::invalid_input;
    }
    if (continuation != nullptr &&
        (out_result == continuation->previous_anchor ||
         out_result == continuation->current_anchor)) {
        write_message(error_message, error_capacity,
                      "PALC output must not alias either input anchor");
        return ConservativeOrbitStatus::invalid_input;
    }
    *out_result = ConservativeOrbitResult{};
    const auto mark_retryable_palc_failure = [&]() noexcept {
        if (continuation != nullptr) {
            out_result->retryable_palc_failure = true;
        }
    };
    if (error_message != nullptr && error_capacity != 0u) {
        error_message[0] = '\0';
    }
    ConservativeOrbitProblem resolved = problem;
    if (continuation != nullptr) {
        if (continuation->previous_anchor == nullptr ||
            continuation->current_anchor == nullptr ||
            !std::isfinite(continuation->arclength_step) ||
            continuation->arclength_step <= 0.0 ||
            problem.spin_count == 0u ||
            continuation->current_anchor->seed_phase_count == 0u) {
            write_message(error_message, error_capacity,
                          "PALC requires two anchors, a positive step, and a non-empty phase layout");
            return ConservativeOrbitStatus::invalid_input;
        }
        std::size_t sample_values = 0u;
        if (!checked_product(
                continuation->current_anchor->seed_phase_count,
                problem.spin_count, &sample_values) ||
            !checked_product(sample_values, 3u, &sample_values) ||
            continuation->current_anchor->sampled_m_aos.size() != sample_values) {
            write_message(error_message, error_capacity,
                          "current PALC anchor has an incompatible sampled orbit layout");
            return ConservativeOrbitStatus::invalid_input;
        }
        resolved.seed_phase_count = continuation->current_anchor->seed_phase_count;
        resolved.seed_m_aos = continuation->current_anchor->sampled_m_aos.data();
        resolved.target_action_j_s = 0.0;
    }
    std::size_t phase_samples = 0u;
    std::size_t validation_samples = 0u;
    std::size_t state_count = 0u;
    if (!validate_problem(
            resolved, &phase_samples, &validation_samples, &state_count,
            error_message, error_capacity)) {
        return ConservativeOrbitStatus::invalid_input;
    }
    resolved.phase_samples = phase_samples;
    resolved.validation_samples = validation_samples;
#if defined(PETSC_USE_COMPLEX)
    write_message(error_message, error_capacity,
                  "conservative orbit SNES requires a real-scalar PETSc build");
    return ConservativeOrbitStatus::nonlinear_solve_failed;
#else
    try {
        if (continuation != nullptr && !validate_palc_anchors(
                resolved, *continuation->previous_anchor,
                *continuation->current_anchor, phase_samples,
                validation_samples, error_message, error_capacity)) {
            return ConservativeOrbitStatus::invalid_input;
        }
        ResidualWorkspace workspace(resolved);
        if (continuation != nullptr) {
            const auto configuration = configure_palc(
                workspace, *continuation->previous_anchor,
                *continuation->current_anchor, continuation->arclength_step,
                error_message, error_capacity);
            if (configuration != ConservativeOrbitStatus::success) {
                if (configuration == ConservativeOrbitStatus::nonlinear_solve_failed) {
                    mark_retryable_palc_failure();
                }
                return configuration;
            }
        }
        if (workspace.state_count != state_count ||
            !std::isfinite(workspace.phase_speed) || workspace.phase_speed <= 1.0e-12 ||
            !std::isfinite(workspace.target_action_normalized) ||
            workspace.target_action_normalized <= 0.0) {
            write_message(error_message, error_capacity,
                          "seed must define a nonstationary orbit with positive finite action");
            return ConservativeOrbitStatus::invalid_input;
        }
        std::vector<double> state(state_count, 0.0);
        const std::size_t coefficient_count = state_count - 2u;
        if (continuation == nullptr) {
            std::copy(
                workspace.q_seed_coefficients.begin(),
                workspace.q_seed_coefficients.end(), state.begin());
            state[coefficient_count] = 1.0;
            state[coefficient_count + 1u] = 0.0;
        } else {
            std::copy(
                workspace.palc_predictor_q.begin(),
                workspace.palc_predictor_q.end(), state.begin());
            state[coefficient_count] = workspace.palc_predictor_frequency;
            state[coefficient_count + 1u] =
                continuation->current_anchor->unfolding_parameter;
        }
        std::vector<double> residual(state_count, 0.0);

        std::unique_lock<std::mutex> runtime_lock(
            fullmag::fem::runtime::petsc_slepc_process_mutex());
        if (!initialize_petsc_locked(error_message, error_capacity)) {
            return ConservativeOrbitStatus::nonlinear_solve_failed;
        }
        PetscErrorHandlerScope error_handler{};
        if (!error_handler.push()) {
            write_message(error_message, error_capacity,
                          "failed to install the non-terminating PETSc error handler");
            fullmag::fem::runtime::mark_petsc_slepc_process_unsafe_locked();
            return ConservativeOrbitStatus::nonlinear_solve_failed;
        }
        if (!evaluate_residual(workspace, state.data(), residual.data())) {
            const EvaluationFailure failure = workspace.failure;
            write_message(error_message, error_capacity, workspace.failure_message.data());
            (void)error_handler.pop();
            if (failure == EvaluationFailure::chart ||
                failure == EvaluationFailure::nonfinite) {
                mark_retryable_palc_failure();
            }
            return failure == EvaluationFailure::callback
                ? ConservativeOrbitStatus::callback_failed
                : ConservativeOrbitStatus::nonlinear_solve_failed;
        }
        const double projected_tolerance = std::min(
            1.0e-10, 0.01 * problem.residual_rtol);
        double projected_error = max_abs(residual.data(), residual.size());
        // For a fixed-action loop the residual is affine in frequency, so fit
        // the scalar even when a small-amplitude orbit makes the absolute
        // projected residual look converged. PALC must retain its secant predictor.
        if (continuation == nullptr) {
            const double fitted_frequency = fit_seed_frequency(workspace);
            if (std::isfinite(fitted_frequency) && fitted_frequency > 0.0 &&
                fitted_frequency != state[coefficient_count]) {
                state[coefficient_count] = fitted_frequency;
                if (!evaluate_residual(workspace, state.data(), residual.data())) {
                    const EvaluationFailure failure = workspace.failure;
                    write_message(error_message, error_capacity, workspace.failure_message.data());
                    (void)error_handler.pop();
                    return failure == EvaluationFailure::callback
                        ? ConservativeOrbitStatus::callback_failed
                        : ConservativeOrbitStatus::nonlinear_solve_failed;
                }
                projected_error = max_abs(residual.data(), residual.size());
            }
        }
        SnesDiagnostics diagnostics{};
        if (projected_error > projected_tolerance) {
            const bool solved = run_snes(
                workspace, state,
                static_cast<PetscInt>(problem.max_iterations), diagnostics,
                error_message, error_capacity);
            if (!solved) {
                const EvaluationFailure failure = workspace.failure;
                if (failure != EvaluationFailure::none) {
                    write_message(error_message, error_capacity,
                                  workspace.failure_message.data());
                }
                (void)error_handler.pop();
                if (failure == EvaluationFailure::chart ||
                    failure == EvaluationFailure::nonfinite) {
                    mark_retryable_palc_failure();
                }
                return failure == EvaluationFailure::callback
                    ? ConservativeOrbitStatus::callback_failed
                    : ConservativeOrbitStatus::nonlinear_solve_failed;
            }
            if (!evaluate_residual(workspace, state.data(), residual.data())) {
                const EvaluationFailure failure = workspace.failure;
                write_message(error_message, error_capacity, workspace.failure_message.data());
                (void)error_handler.pop();
                if (failure == EvaluationFailure::chart ||
                    failure == EvaluationFailure::nonfinite) {
                    mark_retryable_palc_failure();
                }
                return failure == EvaluationFailure::callback
                    ? ConservativeOrbitStatus::callback_failed
                    : ConservativeOrbitStatus::nonlinear_solve_failed;
            }
            projected_error = max_abs(residual.data(), residual.size());
        }
        if (!std::isfinite(projected_error) || projected_error > projected_tolerance ||
            !std::isfinite(state[coefficient_count]) || state[coefficient_count] <= 0.0) {
            if (error_message != nullptr && error_capacity != 0u) {
                std::snprintf(
                    error_message, error_capacity,
                    "projected harmonic-balance residual %.6e (tolerance %.6e), frequency scale %.6e;"
                    " SNES reason %d, KSP reason %d, nonlinear iterations %lld",
                    projected_error, projected_tolerance, state[coefficient_count],
                    static_cast<int>(diagnostics.reason),
                    static_cast<int>(diagnostics.linear_reason),
                    static_cast<long long>(diagnostics.iterations));
            }
            (void)error_handler.pop();
            mark_retryable_palc_failure();
            return ConservativeOrbitStatus::nonlinear_solve_failed;
        }

        out_result->harmonics = problem.harmonics;
        out_result->phase_samples = phase_samples;
        out_result->validation_samples = validation_samples;
        out_result->projected_residual = projected_error;
        out_result->unfolding_parameter = state[coefficient_count + 1u];
        out_result->angular_frequency_rad_s =
            state[coefficient_count] * problem.frequency_seed_rad_s;
        if (!std::isfinite(out_result->angular_frequency_rad_s) ||
            out_result->angular_frequency_rad_s <= 0.0) {
            write_message(error_message, error_capacity,
                          "solved angular frequency is non-finite or nonpositive");
            (void)error_handler.pop();
            mark_retryable_palc_failure();
            return ConservativeOrbitStatus::nonlinear_solve_failed;
        }
        out_result->q_coefficients_aos.assign(state.begin(), state.begin() +
            static_cast<std::ptrdiff_t>(coefficient_count));
        out_result->reference_m_aos = workspace.reference;
        out_result->tangent_frame_xyz = workspace.frames;

        std::vector<double> validation_phases;
        std::vector<double> validation_basis;
        std::vector<double> validation_basis_derivative;
        make_uniform_phases(validation_phases, validation_samples, 0.37);
        make_basis(
            validation_phases, problem.harmonics,
            validation_basis, validation_basis_derivative);
        std::vector<double> validation_q;
        std::vector<double> validation_q_derivative;
        std::vector<double> validation_scale;
        std::vector<double> validation_transverse;
        std::vector<double> validation_m;
        if (!synthesize_coordinates(
                state.data(), validation_basis, validation_basis_derivative,
                validation_samples, problem.spin_count, problem.harmonics,
                validation_q, validation_q_derivative) ||
            !map_to_sphere(
                validation_q, workspace.reference.data(), workspace.frames,
                validation_samples, problem.spin_count, validation_scale,
                validation_transverse, validation_m)) {
            write_message(error_message, error_capacity,
                          "independent validation grid leaves the fixed Lambert-Darboux chart");
            (void)error_handler.pop();
            mark_retryable_palc_failure();
            return ConservativeOrbitStatus::residual_rejected;
        }
        std::vector<double> validation_field(
            validation_m.size(), std::numeric_limits<double>::quiet_NaN());
        workspace.failure_message[0] = '\0';
        if (!problem.field.evaluate_batch(
                problem.field.user_context, validation_samples, problem.spin_count,
                validation_phases.data(), validation_m.data(), validation_field.data(),
                workspace.failure_message.data(), workspace.failure_message.size())) {
            if (workspace.failure_message[0] == '\0') {
                write_message(workspace.failure_message.data(),
                              workspace.failure_message.size(),
                              "effective-field callback failed on independent validation grid");
            }
            write_message(error_message, error_capacity, workspace.failure_message.data());
            (void)error_handler.pop();
            return ConservativeOrbitStatus::callback_failed;
        }
        if (!all_finite(validation_field.data(), validation_field.size())) {
            write_message(error_message, error_capacity,
                          "effective-field callback returned non-finite validation A/m values");
            (void)error_handler.pop();
            return ConservativeOrbitStatus::callback_failed;
        }

        double defect_norm_sq = 0.0;
        double velocity_norm_sq = 0.0;
        double validation_action = 0.0;
        for (std::size_t phase = 0u; phase < validation_samples; ++phase) {
            for (std::size_t spin = 0u; spin < problem.spin_count; ++spin) {
                const std::size_t node = phase * problem.spin_count + spin;
                const std::size_t q_offset = 2u * node;
                const std::size_t m_offset = 3u * node;
                const double q1 = validation_q[q_offset];
                const double q2 = validation_q[q_offset + 1u];
                const double dq1 = validation_q_derivative[q_offset];
                const double dq2 = validation_q_derivative[q_offset + 1u];
                const double qqp = q1 * dq1 + q2 * dq2;
                const double *m0 = workspace.reference.data() + 3u * spin;
                const double *frame = workspace.frames.data() + 6u * spin;
                const double *transverse = validation_transverse.data() + m_offset;
                const double scale = validation_scale[node];
                const double mp[3] = {
                    scale * (frame[0] * dq1 + frame[3] * dq2) -
                        transverse[0] * qqp / (4.0 * scale) - m0[0] * qqp,
                    scale * (frame[1] * dq1 + frame[4] * dq2) -
                        transverse[1] * qqp / (4.0 * scale) - m0[1] * qqp,
                    scale * (frame[2] * dq1 + frame[5] * dq2) -
                        transverse[2] * qqp / (4.0 * scale) - m0[2] * qqp,
                };
                const double *m = validation_m.data() + m_offset;
                const double *h = validation_field.data() + m_offset;
                const double mxh[3] = {
                    m[1] * h[2] - m[2] * h[1],
                    m[2] * h[0] - m[0] * h[2],
                    m[0] * h[1] - m[1] * h[0],
                };
                double weighted_defect_sq = 0.0;
                double weighted_velocity_sq = 0.0;
                const double weight = workspace.normalized_weights[spin];
                for (std::size_t component = 0u; component < 3u; ++component) {
                    const double velocity = out_result->angular_frequency_rad_s * mp[component];
                    const double defect = velocity +
                        problem.gamma0_m_per_a_s * mxh[component];
                    weighted_defect_sq += weight * defect * defect;
                    weighted_velocity_sq += weight * velocity * velocity;
                }
                defect_norm_sq += weighted_defect_sq /
                    static_cast<double>(validation_samples);
                velocity_norm_sq += weighted_velocity_sq /
                    static_cast<double>(validation_samples);
                validation_action += weight * (q1 * dq2 - q2 * dq1) /
                    (2.0 * static_cast<double>(validation_samples));
            }
        }
        out_result->relative_llg_residual = velocity_norm_sq > 0.0
            ? std::sqrt(defect_norm_sq / velocity_norm_sq)
            : std::numeric_limits<double>::infinity();
        out_result->action_j_s = validation_action * workspace.total_spin_action;
        if (!std::isfinite(out_result->action_j_s) || out_result->action_j_s <= 0.0) {
            write_message(error_message, error_capacity,
                          "computed spin action is non-finite or nonpositive");
            (void)error_handler.pop();
            mark_retryable_palc_failure();
            return ConservativeOrbitStatus::residual_rejected;
        }
        if (continuation == nullptr) {
            const double action_relative_error = std::abs(
                validation_action / workspace.target_action_normalized - 1.0);
            if (!std::isfinite(action_relative_error) ||
                action_relative_error > problem.residual_rtol) {
                write_two_real_message(
                    error_message, error_capacity,
                    "independently evaluated action relative error %.6e exceeds %.6e",
                    action_relative_error, problem.residual_rtol);
                (void)error_handler.pop();
                return ConservativeOrbitStatus::residual_rejected;
            }
        } else {
            const double projected_action = projected_action_normalized(
                state.data(), problem.harmonics, problem.spin_count,
                workspace.normalized_weights);
            const double action_scale = std::max(
                std::abs(projected_action), std::abs(validation_action));
            const double action_projection_error = action_scale > 0.0
                ? std::abs(validation_action - projected_action) / action_scale
                : std::numeric_limits<double>::infinity();
            if (!std::isfinite(action_projection_error) ||
                action_projection_error > problem.residual_rtol) {
                write_two_real_message(
                    error_message, error_capacity,
                    "dense action differs from projected action by %.6e (tolerance %.6e)",
                    action_projection_error, problem.residual_rtol);
                (void)error_handler.pop();
                mark_retryable_palc_failure();
                return ConservativeOrbitStatus::residual_rejected;
            }
            // Certify the actual displacement in the published quantities.
            // Subtracting a rounded predictor can report zero error even
            // when the entire step disappeared in FP64.
            const auto &anchor = *continuation->current_anchor;
            const double advance = palc_projection(
                workspace, state.data(), anchor.q_coefficients_aos,
                (out_result->angular_frequency_rad_s - anchor.angular_frequency_rad_s) /
                    problem.frequency_seed_rad_s,
                (out_result->action_j_s - anchor.action_j_s) / workspace.total_spin_action);
            const double dense_hyperplane_error =
                (advance - continuation->arclength_step) /
                std::min(1.0, continuation->arclength_step);
            if (!std::isfinite(dense_hyperplane_error) ||
                std::abs(dense_hyperplane_error) > problem.residual_rtol) {
                write_two_real_message(
                    error_message, error_capacity,
                    "scaled PALC step error with dense action %.6e exceeds %.6e",
                    dense_hyperplane_error, problem.residual_rtol);
                (void)error_handler.pop();
                mark_retryable_palc_failure();
                return ConservativeOrbitStatus::residual_rejected;
            }
            out_result->projected_residual = std::max(
                projected_error, std::abs(dense_hyperplane_error));
        }

        std::vector<double> seed_phases;
        std::vector<double> seed_basis;
        std::vector<double> seed_basis_derivative;
        make_uniform_phases(seed_phases, resolved.seed_phase_count);
        make_basis(
            seed_phases, problem.harmonics,
            seed_basis, seed_basis_derivative);
        std::vector<double> seed_q;
        std::vector<double> seed_q_derivative;
        std::vector<double> seed_scale;
        std::vector<double> seed_transverse;
        if (!synthesize_coordinates(
                state.data(), seed_basis, seed_basis_derivative,
                resolved.seed_phase_count, problem.spin_count, problem.harmonics,
                seed_q, seed_q_derivative) ||
            !map_to_sphere(
                seed_q, workspace.reference.data(), workspace.frames,
                resolved.seed_phase_count, problem.spin_count, seed_scale,
                seed_transverse, out_result->sampled_m_aos)) {
            write_message(error_message, error_capacity,
                          "sampled orbit leaves the fixed Lambert-Darboux chart");
            (void)error_handler.pop();
            mark_retryable_palc_failure();
            return ConservativeOrbitStatus::residual_rejected;
        }

        if (!std::isfinite(out_result->relative_llg_residual) ||
            out_result->relative_llg_residual > problem.residual_rtol) {
            write_two_real_message(
                error_message, error_capacity,
                "unprojected LLG residual %.6e exceeds %.6e; increase harmonics or phase quadrature",
                out_result->relative_llg_residual, problem.residual_rtol);
            (void)error_handler.pop();
            mark_retryable_palc_failure();
            return ConservativeOrbitStatus::residual_rejected;
        }

        std::vector<double> harmonic_amplitude(problem.harmonics, 0.0);
        double maximum_amplitude = 0.0;
        for (std::size_t harmonic = 1u; harmonic <= problem.harmonics; ++harmonic) {
            const std::size_t cosine_mode = 2u * harmonic - 1u;
            const std::size_t sine_mode = 2u * harmonic;
            for (std::size_t spin = 0u; spin < problem.spin_count; ++spin) {
                for (std::size_t component = 0u; component < 2u; ++component) {
                    const double cosine = state[coefficient_index(
                        cosine_mode, spin, component, problem.spin_count)];
                    const double sine = state[coefficient_index(
                        sine_mode, spin, component, problem.spin_count)];
                    harmonic_amplitude[harmonic - 1u] +=
                        workspace.normalized_weights[spin] *
                        (cosine * cosine + sine * sine);
                }
            }
            maximum_amplitude = std::max(
                maximum_amplitude, harmonic_amplitude[harmonic - 1u]);
        }
        std::size_t fundamental_gcd = 0u;
        for (std::size_t harmonic = 1u; harmonic <= problem.harmonics; ++harmonic) {
            if (harmonic_amplitude[harmonic - 1u] > maximum_amplitude * 1.0e-20) {
                fundamental_gcd = std::gcd(fundamental_gcd, harmonic);
            }
        }
        if (fundamental_gcd != 1u) {
            mark_retryable_palc_failure();
            write_message(error_message, error_capacity,
                          "computed interval is not a fundamental period");
            (void)error_handler.pop();
            return ConservativeOrbitStatus::residual_rejected;
        }
        if (!error_handler.pop()) {
            write_message(error_message, error_capacity,
                          "failed to restore the PETSc error handler");
            return ConservativeOrbitStatus::nonlinear_solve_failed;
        }
        out_result->spin_count = problem.spin_count;
        out_result->seed_phase_count = resolved.seed_phase_count;
        out_result->frequency_reference_rad_s = problem.frequency_seed_rad_s;
        out_result->physics_fingerprint = problem.physics_fingerprint;
        out_result->certified = true;
        return ConservativeOrbitStatus::success;
    } catch (const std::bad_alloc &) {
        write_message(error_message, error_capacity,
                      "conservative orbit workspace allocation failed");
        return ConservativeOrbitStatus::nonlinear_solve_failed;
    } catch (...) {
        write_message(error_message, error_capacity,
                      "unexpected exception while preparing conservative orbit solve");
        return ConservativeOrbitStatus::nonlinear_solve_failed;
    }
#endif
}

ConservativeOrbitStatus solve_conservative_orbit(
    const ConservativeOrbitProblem &problem,
    ConservativeOrbitResult *out_result,
    char *error_message,
    std::size_t error_capacity) noexcept
{
    return solve_conservative_orbit_impl(
        problem, out_result, error_message, error_capacity, nullptr);
}

ConservativeOrbitStatus correct_conservative_orbit_palc(
    const ConservativeOrbitProblem &problem,
    const ConservativeOrbitResult &previous_anchor,
    const ConservativeOrbitResult &current_anchor,
    double arclength_step,
    ConservativeOrbitResult *out_result,
    char *error_message,
    std::size_t error_capacity) noexcept
{
    const ContinuationRequest continuation{
        &previous_anchor, &current_anchor, arclength_step};
    return solve_conservative_orbit_impl(
        problem, out_result, error_message, error_capacity, &continuation);
}

} // namespace fullmag::fem::fd
