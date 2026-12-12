#include "cpu/frequency_domain/nonlinear/autonomous_orbit.hpp"
#include "cpu/frequency_domain/nonlinear/orbit_chart.hpp"
#include "cpu/frequency_domain/nonlinear/orbit_phase_alignment.hpp"

#include "core/petsc_slepc_runtime.hpp"

#include <petscsnes.h>

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdio>
#include <cstring>
#include <limits>
#include <mutex>
#include <numeric>
#include <new>
#include <stdexcept>
#include <utility>
#include <vector>

namespace fullmag::fem::fd {
namespace {

constexpr double kTwoPi = 6.283185307179586476925286766559;
constexpr double kSqrtTwo = 1.414213562373095048801688724210;
constexpr double kValidationOffset = 0.37;
// Small FEM auto-oscillator systems use a dense central Jacobian. At 384
// unknowns this is 1.125 MiB in FP64; it avoids unpreconditioned GMRES for
// strongly coupled cases such as N=10, K=5 while keeping larger systems matrix-free.
constexpr std::size_t kDenseJacobianMaxUnknowns = 384u;
constexpr double kKspRelativeTolerance = 1.0e-3;

enum class EvaluationFailure {
    none,
    cancelled,
    callback,
    chart,
    nonfinite,
    petsc,
};

void write_message(char *out, std::size_t capacity, const char *message) noexcept
{
    if (out != nullptr && capacity != 0u) {
        std::snprintf(out, capacity, "%s", message != nullptr ? message : "");
    }
}

void write_tolerance_message(
    char *out, std::size_t capacity, const char *format, double value, double tolerance) noexcept
{
    if (out != nullptr && capacity != 0u) {
        std::snprintf(out, capacity, format, value, tolerance);
    }
}

bool checked_product(std::size_t a, std::size_t b, std::size_t *out) noexcept
{
    if (out == nullptr ||
        (b != 0u && a > std::numeric_limits<std::size_t>::max() / b)) {
        return false;
    }
    *out = a * b;
    return true;
}

bool checked_sum(std::size_t a, std::size_t b, std::size_t *out) noexcept
{
    if (out == nullptr || a > std::numeric_limits<std::size_t>::max() - b) {
        return false;
    }
    *out = a + b;
    return true;
}

bool all_finite(const double *values, std::size_t count) noexcept
{
    if (values == nullptr) return false;
    for (std::size_t i = 0u; i < count; ++i) {
        if (!std::isfinite(values[i])) return false;
    }
    return true;
}

double norm3(const double *v) noexcept
{
    return std::hypot(v[0], v[1], v[2]);
}

double dot3(const double *a, const double *b) noexcept
{
    return a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
}

void cross3(const double *a, const double *b, double *out) noexcept
{
    out[0] = a[1] * b[2] - a[2] * b[1];
    out[1] = a[2] * b[0] - a[0] * b[2];
    out[2] = a[0] * b[1] - a[1] * b[0];
}

void gilbert_factors(double alpha, double *inverse, double *damping) noexcept
{
    if (alpha <= 1.0) {
        const double denominator = 1.0 + alpha * alpha;
        *inverse = 1.0 / denominator;
        *damping = alpha / denominator;
    } else {
        const double reciprocal = 1.0 / alpha;
        const double denominator = 1.0 + reciprocal * reciprocal;
        *inverse = reciprocal * reciprocal / denominator;
        *damping = reciprocal / denominator;
    }
}

bool fingerprint_is_zero(const ConservativeOrbitPhysicsFingerprint &fingerprint) noexcept
{
    return std::all_of(
        fingerprint.begin(), fingerprint.end(),
        [](std::uint8_t value) { return value == 0u; });
}

std::size_t q_index(
    std::size_t phase, std::size_t spin, std::size_t component,
    std::size_t spin_count) noexcept
{
    return 2u * (phase * spin_count + spin) + component;
}

void make_uniform_phases(
    std::vector<double> &phases, std::size_t count, double offset = 0.0)
{
    phases.resize(count);
    for (std::size_t i = 0u; i < count; ++i) {
        phases[i] = kTwoPi *
            (static_cast<double>(i) + offset) / static_cast<double>(count);
    }
}

void make_fourier_basis(
    const std::vector<double> &phases,
    std::size_t harmonics,
    std::vector<double> &basis,
    std::vector<double> &basis_derivative)
{
    const std::size_t modes = 2u * harmonics + 1u;
    basis.assign(phases.size() * modes, 0.0);
    basis_derivative.assign(phases.size() * modes, 0.0);
    for (std::size_t p = 0u; p < phases.size(); ++p) {
        basis[p * modes] = 1.0;
        for (std::size_t h = 1u; h <= harmonics; ++h) {
            const double angle = static_cast<double>(h) * phases[p];
            const std::size_t cosine_mode = 2u * h - 1u;
            const std::size_t sine_mode = 2u * h;
            basis[p * modes + cosine_mode] = kSqrtTwo * std::cos(angle);
            basis[p * modes + sine_mode] = kSqrtTwo * std::sin(angle);
            basis_derivative[p * modes + cosine_mode] =
                -kSqrtTwo * static_cast<double>(h) * std::sin(angle);
            basis_derivative[p * modes + sine_mode] =
                kSqrtTwo * static_cast<double>(h) * std::cos(angle);
        }
    }
}

struct ScaledEuclideanNorm {
    double scale = 0.0;
    double sum_squares = 1.0;

    void add(double value) noexcept
    {
        const double magnitude = std::abs(value);
        if (magnitude == 0.0) return;
        if (scale < magnitude) {
            const double ratio = scale / magnitude;
            sum_squares = 1.0 + sum_squares * ratio * ratio;
            scale = magnitude;
        } else {
            const double ratio = magnitude / scale;
            sum_squares += ratio * ratio;
        }
    }

    double value() const noexcept
    {
        return scale == 0.0 ? 0.0 : scale * std::sqrt(sum_squares);
    }
};

bool resolve_problem(
    const AutonomousOrbitProblem &input,
    const double *seed_m_aos,
    AutonomousOrbitProblem *resolved,
    std::size_t *coefficient_count,
    std::size_t *fixed_state_count,
    char *error,
    std::size_t error_capacity) noexcept
{
    if (resolved == nullptr || coefficient_count == nullptr || fixed_state_count == nullptr) {
        write_message(error, error_capacity, "autonomous orbit resolved output is null");
        return false;
    }
    if (input.spin_count == 0u || input.seed_phase_count == 0u ||
        input.output_phase_count == 0u ||
        input.harmonics == 0u || input.reference_m_aos == nullptr ||
        input.spin_action_j_s == nullptr || input.alpha_by_spin == nullptr ||
        input.field.evaluate_batch == nullptr || input.torque.evaluate_batch == nullptr ||
        seed_m_aos == nullptr) {
        write_message(error, error_capacity,
            "autonomous orbit requires explicit seed/output grids, reference, action, alpha, field, and torque");
        return false;
    }
    if (input.max_iterations == 0u || input.max_iterations > 200u) {
        write_message(error, error_capacity,
            "autonomous orbit max_iterations must be in [1,200]");
        return false;
    }
    if (!std::isfinite(input.gamma0_m_per_a_s) || input.gamma0_m_per_a_s <= 0.0 ||
        !std::isfinite(input.newton_rtol) || input.newton_rtol <= 0.0 || input.newton_rtol >= 1.0 ||
        !std::isfinite(input.llg_residual_rtol) || input.llg_residual_rtol <= 0.0 ||
        input.llg_residual_rtol >= 1.0 ||
        !std::isfinite(input.power_balance_rtol) || input.power_balance_rtol <= 0.0 ||
        input.power_balance_rtol >= 1.0) {
        write_message(error, error_capacity,
            "autonomous orbit gamma and relative tolerances must be finite and positive");
        return false;
    }
    if (fingerprint_is_zero(input.physics_fingerprint)) {
        write_message(error, error_capacity,
            "autonomous orbit requires a nonzero fixed-physics fingerprint");
        return false;
    }
    *resolved = input;
    const std::size_t minimum_samples =
        input.harmonics > (std::numeric_limits<std::size_t>::max() - 1u) / 4u
            ? 0u : 4u * input.harmonics + 1u;
    if (minimum_samples == 0u) {
        write_message(error, error_capacity, "autonomous orbit harmonic count overflows phase layout");
        return false;
    }
    const std::size_t mode_count = 2u * input.harmonics + 1u;
    if (input.seed_phase_count < mode_count || input.output_phase_count < mode_count) {
        write_message(error, error_capacity,
            "seed and output phase counts must resolve every retained Fourier mode");
        return false;
    }
    const std::size_t default_samples =
        input.harmonics > (std::numeric_limits<std::size_t>::max() - 1u) / 8u
            ? 0u : std::max<std::size_t>(8u * input.harmonics + 1u, 64u);
    if (minimum_samples == 0u || default_samples == 0u) {
        write_message(error, error_capacity, "autonomous orbit harmonic count overflows phase layout");
        return false;
    }
    resolved->phase_samples = input.phase_samples == 0u
        ? default_samples : input.phase_samples;
    if (resolved->phase_samples < minimum_samples) {
        write_message(error, error_capacity,
            "autonomous orbit phase_samples must be at least 4K+1");
        return false;
    }
    std::size_t default_validation = 0u;
    if (!checked_product(resolved->phase_samples, 2u, &default_validation) ||
        !checked_sum(default_validation, 1u, &default_validation)) {
        write_message(error, error_capacity,
            "autonomous orbit validation grid overflows phase layout");
        return false;
    }
    resolved->validation_samples = input.validation_samples == 0u
        ? default_validation : input.validation_samples;
    if (resolved->validation_samples < default_validation) {
        write_message(error, error_capacity,
            "autonomous orbit validation_samples must be at least 2M+1");
        return false;
    }

    std::size_t modes = 0u;
    if (!checked_product(input.harmonics, 2u, &modes) ||
        !checked_sum(modes, 1u, &modes) ||
        !checked_product(modes, input.spin_count, coefficient_count) ||
        !checked_product(*coefficient_count, 2u, coefficient_count) ||
        !checked_sum(*coefficient_count, 1u, fixed_state_count)) {
        write_message(error, error_capacity,
            "autonomous orbit Fourier state size overflows");
        return false;
    }
    std::size_t phase_spin = 0u;
    std::size_t output_values = 0u;
    if (!checked_product(resolved->phase_samples, input.spin_count, &phase_spin) ||
        !checked_product(phase_spin, 6u, &output_values) ||
        !checked_product(resolved->validation_samples, input.spin_count, &phase_spin) ||
        !checked_product(phase_spin, 6u, &output_values) ||
        !checked_product(resolved->output_phase_count, input.spin_count, &phase_spin) ||
        !checked_product(phase_spin, 6u, &output_values)) {
        write_message(error, error_capacity,
            "autonomous orbit sample layout overflows size_t");
        return false;
    }
    if (*fixed_state_count > static_cast<std::size_t>(std::numeric_limits<PetscInt>::max()) ||
        input.max_iterations > static_cast<std::size_t>(std::numeric_limits<PetscInt>::max())) {
        write_message(error, error_capacity,
            "autonomous orbit state exceeds the PETSc integer range");
        return false;
    }

    std::size_t reference_values = 0u;
    std::size_t seed_basis_values = 0u;
    std::size_t phase_basis_values = 0u;
    std::size_t validation_basis_values = 0u;
    std::size_t output_basis_values = 0u;
    if (!checked_product(input.spin_count, 6u, &reference_values) ||
        !checked_product(input.seed_phase_count, mode_count, &seed_basis_values) ||
        !checked_product(resolved->phase_samples, mode_count, &phase_basis_values) ||
        !checked_product(resolved->validation_samples, mode_count, &validation_basis_values) ||
        !checked_product(resolved->output_phase_count, mode_count, &output_basis_values)) {
        write_message(error, error_capacity,
            "autonomous orbit chart or Fourier basis layout overflows size_t");
        return false;
    }
    (void)reference_values;
    (void)seed_basis_values;
    (void)phase_basis_values;
    (void)validation_basis_values;
    (void)output_basis_values;
    if (!all_finite(input.reference_m_aos, 3u * input.spin_count)) {
        write_message(error, error_capacity, "autonomous orbit reference contains non-finite values");
        return false;
    }
    for (std::size_t spin = 0u; spin < input.spin_count; ++spin) {
        const double *m0 = input.reference_m_aos + 3u * spin;
        const double norm = norm3(m0);
        if (!std::isfinite(norm) || std::abs(norm - 1.0) > 1.0e-10) {
            write_message(error, error_capacity,
                "autonomous orbit reference spins must be finite unit vectors");
            return false;
        }
        const double weight = input.spin_action_j_s[spin];
        const double alpha = input.alpha_by_spin[spin];
        if (!std::isfinite(weight) || weight <= 0.0 ||
            !std::isfinite(alpha) || alpha <= 0.0) {
            write_message(error, error_capacity,
                "autonomous orbit requires positive finite action and damping on every active spin");
            return false;
        }
    }
    double weight_scale = 0.0;
    for (std::size_t i = 0u; i < input.spin_count; ++i) {
        weight_scale = std::max(weight_scale, input.spin_action_j_s[i]);
    }
    long double scaled_weight_sum = 0.0L;
    for (std::size_t i = 0u; i < input.spin_count; ++i) {
        scaled_weight_sum += static_cast<long double>(input.spin_action_j_s[i] / weight_scale);
    }
    if (!std::isfinite(static_cast<double>(scaled_weight_sum)) || scaled_weight_sum <= 0.0L) {
        write_message(error, error_capacity, "autonomous orbit action sum is invalid");
        return false;
    }
    for (std::size_t i = 0u; i < input.spin_count; ++i) {
        if (input.spin_action_j_s[i] / weight_scale == 0.0) {
            write_message(error, error_capacity,
                "spin-action ratio underflows; weighted orbit metrics are not representable");
            return false;
        }
    }

    // Validate all seed samples before the first callback or PETSc call.
    std::size_t seed_values = 0u;
    if (!checked_product(input.seed_phase_count, input.spin_count, &seed_values) ||
        !checked_product(seed_values, 3u, &seed_values) ||
        !all_finite(seed_m_aos, seed_values)) {
        write_message(error, error_capacity,
            "autonomous orbit seed is null, overflowing, or non-finite");
        return false;
    }
    for (std::size_t phase = 0u; phase < input.seed_phase_count; ++phase) {
        for (std::size_t spin = 0u; spin < input.spin_count; ++spin) {
            const double *m = seed_m_aos + 3u * (phase * input.spin_count + spin);
            const double *m0 = input.reference_m_aos + 3u * spin;
            if (std::abs(norm3(m) - 1.0) > 1.0e-10) {
                write_message(error, error_capacity,
                    "autonomous orbit seed samples must contain unit vectors");
                return false;
            }
            if (orbit_chart::reaches_antipode(m, m0)) {
                write_message(error, error_capacity,
                    "autonomous orbit seed intersects the antipode of its Lambert chart");
                return false;
            }
        }
    }
    return true;
}

std::vector<double> spin_weights(const AutonomousOrbitProblem &problem)
{
    // All weights were checked for positivity before constructing the workspace.
    const auto *raw = problem.spin_action_j_s;
    const auto n = problem.spin_count;
    const long double peak = *std::max_element(raw, raw + n);
    long double sum = 0.0L;
    for (std::size_t i = 0u; i < n; ++i) sum += raw[i] / peak;
    std::vector<double> weights(n);
    for (std::size_t i = 0u; i < n; ++i) {
        weights[i] = static_cast<double>((raw[i] / peak) / sum);
    }
    return weights;
}

// PALC uses the same weighted root-mean-square coefficient metric for
// anchor normalization, the corrector plane and orientation. The current
// and frequency coordinates are already dimensionless.
struct PalcMetric {
    const std::vector<double> &weights;
    std::size_t mode_count;

    long double increment_product(
        const double *state, const double *anchor, const double *tangent) const noexcept
    {
        const auto term = [&](std::size_t i) -> long double {
            const long double delta = static_cast<long double>(state[i]) - anchor[i];
            return delta * (tangent == nullptr ? delta : tangent[i]);
        };
        long double value = 0.0L;
        const std::size_t spins = weights.size();
        for (std::size_t mode = 0u; mode < mode_count; ++mode) {
            for (std::size_t spin = 0u; spin < spins; ++spin) {
                const auto i = orbit_chart::coefficient_index(mode, spin, 0u, spins);
                value += static_cast<long double>(weights[spin]) * (term(i) + term(i + 1u));
            }
        }
        const auto count = 2u * spins * mode_count;
        return value / mode_count + term(count) + term(count + 1u);
    }

    double distance(const double *state, const double *anchor) const noexcept
    {
        return static_cast<double>(std::sqrt(increment_product(state, anchor, nullptr)));
    }
};

struct PalcPlane {
    const PalcMetric &metric;
    const double *anchor;
    const double *tangent;
    double step;

    double residual(const double *state) const noexcept
    {
        return static_cast<double>(metric.increment_product(state, anchor, tangent) - step);
    }
};

struct AutonomousWorkspace {
    AutonomousOrbitProblem problem;
    std::size_t mode_count = 0u;
    std::size_t coefficient_count = 0u;
    std::size_t state_count = 0u;
    std::size_t output_count = 0u;
    double fixed_current = 0.0;
    double frequency_scale = 0.0;
    double current_scale = 0.0;
    const PalcPlane *palc = nullptr;
    void *additional_interrupt_context = nullptr;
    bool (*additional_should_interrupt)(void *user_context) noexcept = nullptr;
    double projected_residual = std::numeric_limits<double>::infinity();
    double hb_residual = std::numeric_limits<double>::infinity();
    double phase_residual = std::numeric_limits<double>::infinity();
    double plane_residual = 0.0;
    EvaluationFailure failure = EvaluationFailure::none;
    std::array<char, 512> failure_message{};
    std::array<char, 512> field_error{};
    std::array<char, 512> torque_error{};

    std::vector<double> phase_rad;
    std::vector<double> zero_phase_rad;
    std::vector<double> basis;
    std::vector<double> basis_derivative;
    std::vector<double> validation_phase_rad;
    std::vector<double> validation_basis;
    std::vector<double> validation_basis_derivative;
    std::vector<double> output_phase_rad;
    std::vector<double> output_basis;
    std::vector<double> output_basis_derivative;
    std::vector<double> reference;
    std::vector<double> frames;
    std::vector<double> normalized_weights;
    std::vector<double> phase_reference_coefficients;
    std::vector<double> phase_tangent_coefficients;
    double phase_reference_norm = 0.0;

    std::vector<double> q;
    std::vector<double> q_derivative;
    std::vector<double> m;
    std::vector<double> jacobian;
    std::vector<double> m_tau;
    std::vector<double> field;
    std::vector<double> torque;
    std::vector<double> projected_samples;

    std::vector<double> snes_state;
    std::vector<double> snes_residual;
    std::vector<double> finite_difference_state;
    std::vector<double> finite_difference_plus;
    std::vector<double> finite_difference_minus;
    std::vector<double> phase_local_positive;

    AutonomousWorkspace(
        const AutonomousOrbitProblem &input,
        const double *seed_m_aos,
        double current,
        double omega_scale,
        double branch_current_scale,
        const std::vector<double> *initial_coefficients,
        const std::vector<double> *phase_reference,
        const PalcPlane *plane,
        void *additional_cancel_context = nullptr,
        bool (*additional_cancel_requested)(void *user_context) noexcept = nullptr)
        : problem(input),
          mode_count(2u * input.harmonics + 1u),
          output_count(input.output_phase_count),
          fixed_current(current),
          frequency_scale(omega_scale),
          current_scale(branch_current_scale),
          palc(plane),
          additional_interrupt_context(additional_cancel_context),
          additional_should_interrupt(additional_cancel_requested),
          reference(input.reference_m_aos, input.reference_m_aos + 3u * input.spin_count)
    {
        if (!checked_product(mode_count, input.spin_count, &coefficient_count) ||
            !checked_product(coefficient_count, 2u, &coefficient_count)) {
            throw std::bad_alloc();
        }
        state_count = coefficient_count + (palc == nullptr ? 1u : 2u);
        orbit_chart::normalize_reference(reference);
        if (!orbit_chart::make_tangent_frames(reference.data(), input.spin_count, frames)) {
            throw std::invalid_argument("failed to construct autonomous orbit tangent frames");
        }

        normalized_weights = spin_weights(input);

        make_uniform_phases(phase_rad, input.phase_samples);
        zero_phase_rad.assign(input.phase_samples, 0.0);
        make_fourier_basis(phase_rad, input.harmonics, basis, basis_derivative);
        make_uniform_phases(validation_phase_rad, input.validation_samples, kValidationOffset);
        make_fourier_basis(
            validation_phase_rad, input.harmonics, validation_basis,
            validation_basis_derivative);
        make_uniform_phases(output_phase_rad, output_count);
        make_fourier_basis(
            output_phase_rad, input.harmonics, output_basis, output_basis_derivative);

        std::vector<double> seed_coefficients;
        if (initial_coefficients != nullptr) {
            if (initial_coefficients->size() != coefficient_count ||
                !all_finite(initial_coefficients->data(), coefficient_count)) {
                throw std::invalid_argument("initial autonomous Fourier coefficient layout is invalid");
            }
            seed_coefficients = *initial_coefficients;
        } else {
            seed_coefficients.assign(coefficient_count, 0.0);
            std::vector<double> seed_phases;
            std::vector<double> seed_basis;
            std::vector<double> seed_basis_derivative;
            make_uniform_phases(seed_phases, input.seed_phase_count);
            make_fourier_basis(
                seed_phases, input.harmonics, seed_basis, seed_basis_derivative);
            std::vector<double> q_seed(input.seed_phase_count * input.spin_count * 2u, 0.0);
            for (std::size_t phase = 0u; phase < input.seed_phase_count; ++phase) {
                for (std::size_t spin = 0u; spin < input.spin_count; ++spin) {
                    const double *sample = seed_m_aos +
                        3u * (phase * input.spin_count + spin);
                    orbit_chart::inverse_lambert(
                        sample, reference.data() + 3u * spin,
                        frames.data() + 6u * spin,
                        q_seed.data() + q_index(phase, spin, 0u, input.spin_count));
                }
            }
            for (std::size_t mode = 0u; mode < mode_count; ++mode) {
                for (std::size_t phase = 0u; phase < input.seed_phase_count; ++phase) {
                    const double factor = seed_basis[phase * mode_count + mode] /
                        static_cast<double>(input.seed_phase_count);
                    for (std::size_t spin = 0u; spin < input.spin_count; ++spin) {
                        for (std::size_t component = 0u; component < 2u; ++component) {
                            seed_coefficients[orbit_chart::coefficient_index(
                                mode, spin, component, input.spin_count)] += factor *
                                q_seed[q_index(phase, spin, component, input.spin_count)];
                        }
                    }
                }
            }
        }

        phase_reference_coefficients = phase_reference == nullptr
            ? seed_coefficients : *phase_reference;
        if (phase_reference_coefficients.size() != coefficient_count ||
            !all_finite(phase_reference_coefficients.data(), coefficient_count)) {
            throw std::invalid_argument("autonomous phase reference coefficient layout is invalid");
        }
        phase_tangent_coefficients.assign(coefficient_count, 0.0);
        for (std::size_t h = 1u; h <= input.harmonics; ++h) {
            const std::size_t cosine_mode = 2u * h - 1u;
            const std::size_t sine_mode = 2u * h;
            for (std::size_t spin = 0u; spin < input.spin_count; ++spin) {
                for (std::size_t component = 0u; component < 2u; ++component) {
                    const std::size_t ci = orbit_chart::coefficient_index(
                        cosine_mode, spin, component, input.spin_count);
                    const std::size_t si = orbit_chart::coefficient_index(
                        sine_mode, spin, component, input.spin_count);
                    phase_tangent_coefficients[ci] =
                        static_cast<double>(h) * phase_reference_coefficients[si];
                    phase_tangent_coefficients[si] =
                        -static_cast<double>(h) * phase_reference_coefficients[ci];
                }
            }
        }
        long double phase_norm_sq = 0.0L;
        double coefficient_scale = 0.0;
        for (std::size_t i = 0u; i < coefficient_count; ++i) {
            coefficient_scale = std::max(
                coefficient_scale, std::abs(phase_reference_coefficients[i]));
        }
        for (std::size_t mode = 0u; mode < mode_count; ++mode) {
            for (std::size_t spin = 0u; spin < input.spin_count; ++spin) {
                for (std::size_t component = 0u; component < 2u; ++component) {
                    const std::size_t index = orbit_chart::coefficient_index(
                        mode, spin, component, input.spin_count);
                    const long double tangent = phase_tangent_coefficients[index];
                    phase_norm_sq += static_cast<long double>(normalized_weights[spin]) *
                        tangent * tangent;
                }
            }
        }
        phase_reference_norm = std::sqrt(static_cast<double>(phase_norm_sq));
        const double phase_resolution_floor = 64.0 *
            std::numeric_limits<double>::epsilon() * std::max(1.0, coefficient_scale);
        if (!std::isfinite(phase_reference_norm) ||
            phase_reference_norm <= phase_resolution_floor) {
            throw std::invalid_argument(
                "autonomous phase anchor must have resolvable nonstationary motion");
        }

        q.resize(input.phase_samples * input.spin_count * 2u);
        q_derivative.resize(q.size());
        m.resize(input.phase_samples * input.spin_count * 3u);
        jacobian.resize(input.phase_samples * input.spin_count * 6u);
        m_tau.resize(m.size());
        field.resize(m.size());
        torque.resize(m.size());
        projected_samples.resize(q.size());
        snes_state.assign(state_count, 0.0);
        snes_residual.assign(state_count, 0.0);
        finite_difference_state.assign(state_count, 0.0);
        finite_difference_plus.assign(state_count, 0.0);
        finite_difference_minus.assign(state_count, 0.0);
        if (input.field_and_torque_are_phase_local && state_count <= kDenseJacobianMaxUnknowns) {
            phase_local_positive.resize(projected_samples.size());
        }
        initial_coefficients_storage = std::move(seed_coefficients);
    }

    std::vector<double> initial_coefficients_storage;

    bool interrupted() noexcept
    {
        return (problem.should_interrupt != nullptr &&
                problem.should_interrupt(problem.interrupt_user_context)) ||
            (additional_should_interrupt != nullptr &&
             additional_should_interrupt(additional_interrupt_context));
    }

    bool reconstruct(
        const double *coefficients,
        std::size_t sample_count,
        const std::vector<double> &sample_basis,
        const std::vector<double> &sample_basis_derivative,
        std::vector<double> &q_out,
        std::vector<double> &qprime_out,
        std::vector<double> &m_out,
        std::vector<double> &jacobian_out,
        std::vector<double> &mtau_out) const
    {
        q_out.assign(sample_count * problem.spin_count * 2u, 0.0);
        qprime_out.assign(q_out.size(), 0.0);
        m_out.assign(sample_count * problem.spin_count * 3u, 0.0);
        jacobian_out.assign(sample_count * problem.spin_count * 6u, 0.0);
        mtau_out.assign(m_out.size(), 0.0);
        for (std::size_t phase = 0u; phase < sample_count; ++phase) {
            for (std::size_t mode = 0u; mode < mode_count; ++mode) {
                const double b = sample_basis[phase * mode_count + mode];
                const double bp = sample_basis_derivative[phase * mode_count + mode];
                for (std::size_t spin = 0u; spin < problem.spin_count; ++spin) {
                    for (std::size_t component = 0u; component < 2u; ++component) {
                        const std::size_t ci = orbit_chart::coefficient_index(
                            mode, spin, component, problem.spin_count);
                        const std::size_t qi = q_index(
                            phase, spin, component, problem.spin_count);
                        q_out[qi] += b * coefficients[ci];
                        qprime_out[qi] += bp * coefficients[ci];
                    }
                }
            }
        }
        if (!all_finite(q_out.data(), q_out.size()) ||
            !all_finite(qprime_out.data(), qprime_out.size())) return false;
        for (std::size_t phase = 0u; phase < sample_count; ++phase) {
            for (std::size_t spin = 0u; spin < problem.spin_count; ++spin) {
                const std::size_t node = phase * problem.spin_count + spin;
                const double q1 = q_out[2u * node];
                const double q2 = q_out[2u * node + 1u];
                const double dq1 = qprime_out[2u * node];
                const double dq2 = qprime_out[2u * node + 1u];
                const double norm_sq = q1 * q1 + q2 * q2;
                const double margin = 1.0 - norm_sq / 4.0;
                if (!std::isfinite(margin) || margin <= 0.0) return false;
                const double scale = std::sqrt(margin);
                const double *m0 = reference.data() + 3u * spin;
                const double *frame = frames.data() + 6u * spin;
                double *mag = m_out.data() + 3u * node;
                double *jac = jacobian_out.data() + 6u * node;
                double *mtau = mtau_out.data() + 3u * node;
                for (std::size_t c = 0u; c < 3u; ++c) {
                    const double transverse = frame[c] * q1 + frame[3u + c] * q2;
                    const double j0 = scale * frame[c] -
                        q1 * transverse / (4.0 * scale) - q1 * m0[c];
                    const double j1 = scale * frame[3u + c] -
                        q2 * transverse / (4.0 * scale) - q2 * m0[c];
                    jac[c] = j0;
                    jac[3u + c] = j1;
                    mag[c] = scale * transverse + (1.0 - norm_sq / 2.0) * m0[c];
                    mtau[c] = j0 * dq1 + j1 * dq2;
                }
            }
        }
        return all_finite(m_out.data(), m_out.size()) &&
            all_finite(jacobian_out.data(), jacobian_out.size()) &&
            all_finite(mtau_out.data(), mtau_out.size());
    }

    double scaled_orbit_motion(const double *state) const noexcept
    {
        if (state == nullptr || m_tau.size() !=
                problem.phase_samples * problem.spin_count * 3u ||
            !std::isfinite(state[coefficient_count])) {
            return std::numeric_limits<double>::quiet_NaN();
        }
        const long double scaled_omega =
            std::abs(static_cast<long double>(state[coefficient_count]));
        const long double inverse_phase_count =
            1.0L / static_cast<long double>(problem.phase_samples);
        long double motion_sq = 0.0L;
        for (std::size_t phase = 0u; phase < problem.phase_samples; ++phase) {
            for (std::size_t spin = 0u; spin < problem.spin_count; ++spin) {
                const std::size_t offset = 3u * (phase * problem.spin_count + spin);
                const long double mx = m_tau[offset];
                const long double my = m_tau[offset + 1u];
                const long double mz = m_tau[offset + 2u];
                const long double speed_sq = mx * mx + my * my + mz * mz;
                motion_sq += static_cast<long double>(normalized_weights[spin]) *
                    inverse_phase_count * scaled_omega * scaled_omega * speed_sq;
            }
        }
        const double motion = static_cast<double>(std::sqrt(motion_sq));
        return std::isfinite(motion) ? motion
                                     : std::numeric_limits<double>::quiet_NaN();
    }

    bool phase_motion_resolvable(
        const double *state, double scaled_motion) const noexcept
    {
        if (state == nullptr || !std::isfinite(scaled_motion) ||
            !std::isfinite(state[coefficient_count])) {
            return false;
        }
        double coefficient_scale = 0.0;
        for (std::size_t i = 0u; i < coefficient_count; ++i) {
            coefficient_scale = std::max(coefficient_scale, std::abs(state[i]));
        }
        const double motion_floor = 64.0 * std::numeric_limits<double>::epsilon() *
            std::max(1.0, coefficient_scale) *
            std::abs(state[coefficient_count]);
        return scaled_motion > motion_floor;
    }

    bool evaluate_physics(
        const std::vector<double> &magnetization,
        std::size_t phase_count,
        const std::vector<double> &zero_phases,
        double current,
        std::vector<double> &effective_field,
        std::vector<double> &direct_torque)
    {
        if (interrupted()) {
            failure = EvaluationFailure::cancelled;
            write_message(failure_message.data(), failure_message.size(),
                "autonomous orbit solve was cancelled before field evaluation");
            return false;
        }
        std::fill(effective_field.begin(), effective_field.end(),
                  std::numeric_limits<double>::quiet_NaN());
        std::fill(direct_torque.begin(), direct_torque.end(),
                  std::numeric_limits<double>::quiet_NaN());
        field_error.fill('\0');
        torque_error.fill('\0');
        if (!problem.field.evaluate_batch(
                problem.field.user_context, phase_count, problem.spin_count,
                zero_phases.data(), magnetization.data(), effective_field.data(),
                field_error.data(), field_error.size())) {
            failure = EvaluationFailure::callback;
            write_message(failure_message.data(), failure_message.size(),
                field_error[0] != '\0' ? field_error.data() : "autonomous effective-field callback failed");
            return false;
        }
        if (interrupted()) {
            failure = EvaluationFailure::cancelled;
            write_message(failure_message.data(), failure_message.size(),
                "autonomous orbit solve was cancelled after field evaluation");
            return false;
        }
        if (!all_finite(effective_field.data(), effective_field.size())) {
            failure = EvaluationFailure::nonfinite;
            write_message(failure_message.data(), failure_message.size(),
                "autonomous effective-field callback returned non-finite values");
            return false;
        }
        if (!problem.torque.evaluate_batch(
                problem.torque.user_context, phase_count, problem.spin_count,
                zero_phases.data(), magnetization.data(), current, direct_torque.data(),
                torque_error.data(), torque_error.size())) {
            failure = EvaluationFailure::callback;
            write_message(failure_message.data(), failure_message.size(),
                torque_error[0] != '\0' ? torque_error.data() : "autonomous direct-torque callback failed");
            return false;
        }
        if (interrupted()) {
            failure = EvaluationFailure::cancelled;
            write_message(failure_message.data(), failure_message.size(),
                "autonomous orbit solve was cancelled after torque evaluation");
            return false;
        }
        if (!all_finite(direct_torque.data(), direct_torque.size())) {
            failure = EvaluationFailure::nonfinite;
            write_message(failure_message.data(), failure_message.size(),
                "autonomous direct-torque callback returned non-finite values");
            return false;
        }
        return true;
    }

    // In a phase-local field and torque, perturbing the constant coefficient
    // of one chart coordinate probes its response at every sample. Reuse
    // that derivative for every Fourier column of the same coordinate.
    // The frequency-scaled time derivative, gauge and PALC row are analytic.
    void phase_local_column(
        std::size_t component, std::size_t mode, double inverse_delta) noexcept
    {
        const auto width = 2u * problem.spin_count;
        const auto column = mode * width + component;
        auto *out = finite_difference_plus.data();
        std::fill_n(out, coefficient_count, 0.0);
        const double ratio = finite_difference_state[coefficient_count];
        const double mean = 1.0 / static_cast<double>(problem.phase_samples);
        for (std::size_t p = 0u; p < problem.phase_samples; ++p) {
            const auto offset = p * mode_count;
            const double trial = basis[offset + mode] * inverse_delta;
            const double velocity = ratio * basis_derivative[offset + mode];
            for (std::size_t test = 0u; test < mode_count; ++test) {
                const double factor = mean * basis[offset + test];
                auto *row = out + width * test;
                for (std::size_t k = 0u; k < width; ++k) {
                    const auto i = p * width + k;
                    row[k] += factor * trial *
                        (phase_local_positive[i] - projected_samples[i]);
                }
                row[component] += factor * velocity;
            }
        }
        const double weight = normalized_weights[component / 2u];
        out[coefficient_count] =
            weight * phase_tangent_coefficients[column] / phase_reference_norm;
        if (palc != nullptr) {
            out[coefficient_count + 1u] = weight * palc->tangent[column] /
                (static_cast<double>(mode_count) * palc->step);
        }
    }

    double phase_condition(const double *coefficients) const noexcept
    {
        long double value = 0.0L;
        for (std::size_t mode = 0u; mode < mode_count; ++mode) {
            for (std::size_t spin = 0u; spin < problem.spin_count; ++spin) {
                for (std::size_t component = 0u; component < 2u; ++component) {
                    const std::size_t index = orbit_chart::coefficient_index(
                        mode, spin, component, problem.spin_count);
                    value += static_cast<long double>(normalized_weights[spin]) *
                        (coefficients[index] - phase_reference_coefficients[index]) *
                        phase_tangent_coefficients[index];
                }
            }
        }
        const double result = static_cast<double>(value / phase_reference_norm);
        return std::isfinite(result) ? result : std::numeric_limits<double>::quiet_NaN();
    }

    // At fixed coefficients and DC current, the projected residual is
    // affine in omega / frequency_scale, with slope d(q_seed)/d(tau).
    // Remove its weighted least-squares component along that tangent once.
    // A frequency error must not drive a weak orbit into the stationary root.
    // Only the subsequent full LLGS and work tests can certify a point.
    double fitted_seed_frequency_ratio() const noexcept
    {
        long double slope_residual = 0.0L;
        for (std::size_t mode = 0u; mode < mode_count; ++mode) {
            for (std::size_t spin = 0u; spin < problem.spin_count; ++spin) {
                for (std::size_t axis = 0u; axis < 2u; ++axis) {
                    const auto i = orbit_chart::coefficient_index(
                        mode, spin, axis, problem.spin_count);
                    slope_residual += static_cast<long double>(normalized_weights[spin]) *
                        phase_tangent_coefficients[i] * snes_residual[i];
                }
            }
        }
        const long double slope_norm = phase_reference_norm;
        return static_cast<double>(1.0L - slope_residual / (slope_norm * slope_norm));
    }

    bool evaluate_harmonic_balance(const double *state, double *residual)
    {
        failure = EvaluationFailure::none;
        failure_message.fill('\0');
        if (interrupted()) {
            failure = EvaluationFailure::cancelled;
            write_message(failure_message.data(), failure_message.size(),
                "autonomous orbit solve was cancelled during a residual evaluation");
            return false;
        }
        const double omega = state[coefficient_count] * frequency_scale;
        const double current = palc == nullptr
            ? fixed_current : state[coefficient_count + 1u] * current_scale;
        if (!std::isfinite(omega) || omega <= 0.0 || !std::isfinite(current) ||
            (palc != nullptr && current == 0.0)) {
            failure = EvaluationFailure::nonfinite;
            write_message(failure_message.data(), failure_message.size(),
                "autonomous trial frequency or signed current is invalid");
            return false;
        }
        if (!reconstruct(
                state, problem.phase_samples, basis, basis_derivative,
                q, q_derivative, m, jacobian, m_tau)) {
            failure = EvaluationFailure::chart;
            write_message(failure_message.data(), failure_message.size(),
                "autonomous corrector reached the antipode of its Lambert chart");
            return false;
        }
        if (!evaluate_physics(m, problem.phase_samples, zero_phase_rad, current, field, torque)) return false;

        for (std::size_t phase = 0u; phase < problem.phase_samples; ++phase) {
            for (std::size_t spin = 0u; spin < problem.spin_count; ++spin) {
                const std::size_t node = phase * problem.spin_count + spin;
                const std::size_t vo = 3u * node;
                const std::size_t jo = 6u * node;
                const double *mag = m.data() + vo;
                const double *h = field.data() + vo;
                const double *tau = torque.data() + vo;
                const double *j0 = jacobian.data() + jo;
                const double *j1 = jacobian.data() + jo + 3u;
                double cross_m_h[3]{};
                double double_cross[3]{};
                double rhs[3]{};
                cross3(mag, h, cross_m_h);
                cross3(mag, cross_m_h, double_cross);
                double inverse = 0.0;
                double damping = 0.0;
                gilbert_factors(problem.alpha_by_spin[spin], &inverse, &damping);
                for (std::size_t c = 0u; c < 3u; ++c) {
                    rhs[c] = -problem.gamma0_m_per_a_s *
                        (inverse * cross_m_h[c] + damping * double_cross[c]) + tau[c];
                }
                const double radial = dot3(mag, rhs);
                double tangent_rhs[3] = {
                    rhs[0] - radial * mag[0],
                    rhs[1] - radial * mag[1],
                    rhs[2] - radial * mag[2],
                };
                double b0 = dot3(j0, tangent_rhs);
                double b1 = dot3(j1, tangent_rhs);
                const double g00 = dot3(j0, j0);
                const double g01 = dot3(j0, j1);
                const double g11 = dot3(j1, j1);
                const double determinant = g00 * g11 - g01 * g01;
                if (!std::isfinite(determinant) || determinant <= 0.0) {
                    failure = EvaluationFailure::chart;
                    write_message(failure_message.data(), failure_message.size(),
                        "autonomous chart metric is singular");
                    return false;
                }
                const double q_rhs0 = (g11 * b0 - g01 * b1) / determinant;
                const double q_rhs1 = (g00 * b1 - g01 * b0) / determinant;
                const double inverse_rate = 1.0 / frequency_scale;
                const std::size_t qi = 2u * node;
                projected_samples[qi] =
                    (omega * q_derivative[qi] - q_rhs0) * inverse_rate;
                projected_samples[qi + 1u] =
                    (omega * q_derivative[qi + 1u] - q_rhs1) * inverse_rate;
            }
        }
        if (!all_finite(projected_samples.data(), projected_samples.size())) {
            failure = EvaluationFailure::nonfinite;
            write_message(failure_message.data(), failure_message.size(),
                "autonomous chart residual contains non-finite values");
            return false;
        }

        std::fill(residual, residual + state_count, 0.0);
        const double inverse_phase_count = 1.0 /
            static_cast<double>(problem.phase_samples);
        hb_residual = 0.0;
        for (std::size_t mode = 0u; mode < mode_count; ++mode) {
            for (std::size_t phase = 0u; phase < problem.phase_samples; ++phase) {
                const double factor = basis[phase * mode_count + mode] * inverse_phase_count;
                for (std::size_t spin = 0u; spin < problem.spin_count; ++spin) {
                    for (std::size_t component = 0u; component < 2u; ++component) {
                        const std::size_t ci = orbit_chart::coefficient_index(
                            mode, spin, component, problem.spin_count);
                        residual[ci] += factor * projected_samples[
                            q_index(phase, spin, component, problem.spin_count)];
                    }
                }
            }
        }
        for (std::size_t i = 0u; i < coefficient_count; ++i) {
            hb_residual = std::max(hb_residual, std::abs(residual[i]));
        }
        const double scaled_motion = scaled_orbit_motion(state);
        if (!phase_motion_resolvable(state, scaled_motion)) {
            failure = EvaluationFailure::chart;
            write_message(failure_message.data(), failure_message.size(),
                "autonomous orbit motion is below the resolvable phase-gauge floor");
            return false;
        }
        phase_residual = phase_condition(state);
        if (!std::isfinite(phase_residual)) {
            failure = EvaluationFailure::chart;
            write_message(failure_message.data(), failure_message.size(),
                "autonomous phase condition is non-finite");
            return false;
        }
        residual[coefficient_count] = phase_residual;
        projected_residual = std::max(
            hb_residual / scaled_motion,
            std::abs(phase_residual) / scaled_motion);
        if (palc != nullptr) {
            plane_residual = palc->residual(state);
            if (!std::isfinite(plane_residual)) {
                failure = EvaluationFailure::nonfinite;
                write_message(failure_message.data(), failure_message.size(),
                    "autonomous PALC hyperplane residual is non-finite");
                return false;
            }
            const double normalized_plane = plane_residual / palc->step;
            residual[coefficient_count + 1u] = normalized_plane;
            projected_residual = std::max(projected_residual, std::abs(normalized_plane));
        }
        if (!all_finite(residual, state_count) || !std::isfinite(projected_residual)) {
            failure = EvaluationFailure::nonfinite;
            write_message(failure_message.data(), failure_message.size(),
                "autonomous projected residual is non-finite");
            return false;
        }
        return true;
    }
};



class PetscErrorHandlerScope {
public:
    bool push() noexcept
    {
        if (active_) return true;
        if (PetscPushErrorHandler(PetscReturnErrorHandler, nullptr) != PETSC_SUCCESS) return false;
        active_ = true;
        return true;
    }

    bool pop() noexcept
    {
        if (!active_) return true;
        active_ = false;
        if (PetscPopErrorHandler() != PETSC_SUCCESS) {
            fullmag::fem::runtime::mark_petsc_slepc_process_unsafe_locked();
            return false;
        }
        return true;
    }

    ~PetscErrorHandlerScope() noexcept { (void)pop(); }

private:
    bool active_ = false;
};

bool initialize_petsc_locked(char *error, std::size_t capacity) noexcept
{
    if (fullmag::fem::runtime::petsc_slepc_process_is_unsafe_locked()) {
        write_message(error, capacity,
            "PETSc/SLEPc process state is quarantined after an earlier cleanup failure");
        return false;
    }
    PetscBool initialized = PETSC_FALSE;
    if (PetscInitialized(&initialized) != PETSC_SUCCESS) {
        write_message(error, capacity, "PetscInitialized failed");
        return false;
    }
    if (initialized == PETSC_FALSE && PetscInitializeNoArguments() != PETSC_SUCCESS) {
        fullmag::fem::runtime::mark_petsc_slepc_process_unsafe_locked();
        write_message(error, capacity, "PetscInitializeNoArguments failed");
        return false;
    }
    return true;
}

struct PetscResources {
    SNES snes = nullptr;
    Vec input = nullptr;
    Vec residual = nullptr;
    Mat jacobian = nullptr;
    bool closed = false;

    bool close() noexcept
    {
        if (closed) return true;
        closed = true;
        PetscErrorCode first_error = PETSC_SUCCESS;
        if (snes != nullptr) {
            const PetscErrorCode e = SNESDestroy(&snes);
            if (e != PETSC_SUCCESS && first_error == PETSC_SUCCESS) first_error = e;
        }
        if (residual != nullptr) {
            const PetscErrorCode e = VecDestroy(&residual);
            if (e != PETSC_SUCCESS && first_error == PETSC_SUCCESS) first_error = e;
        }
        if (jacobian != nullptr) {
            const PetscErrorCode e = MatDestroy(&jacobian);
            if (e != PETSC_SUCCESS && first_error == PETSC_SUCCESS) first_error = e;
        }
        if (input != nullptr) {
            const PetscErrorCode e = VecDestroy(&input);
            if (e != PETSC_SUCCESS && first_error == PETSC_SUCCESS) first_error = e;
        }
        if (first_error != PETSC_SUCCESS) {
            fullmag::fem::runtime::mark_petsc_slepc_process_unsafe_locked();
            return false;
        }
        return true;
    }

    ~PetscResources() noexcept { (void)close(); }
};

struct SnesCallbackContext {
    AutonomousWorkspace *workspace = nullptr;
    double projected_tolerance = 0.0;
};

PetscErrorCode snes_residual_callback(
    SNES, Vec input, Vec output, void *raw_context) noexcept
{
    auto *context = static_cast<SnesCallbackContext *>(raw_context);
    if (context == nullptr || context->workspace == nullptr ||
        input == nullptr || output == nullptr) return PETSC_ERR_ARG_WRONGSTATE;
    const PetscScalar *in = nullptr;
    PetscScalar *out = nullptr;
    PetscErrorCode error = VecGetArrayRead(input, &in);
    if (error != PETSC_SUCCESS) return error;
    error = VecGetArray(output, &out);
    if (error != PETSC_SUCCESS) {
        (void)VecRestoreArrayRead(input, &in);
        return error;
    }
    AutonomousWorkspace &w = *context->workspace;
    try {
        for (std::size_t i = 0u; i < w.state_count; ++i) {
            w.snes_state[i] = static_cast<double>(PetscRealPart(in[i]));
        }
        if (!w.evaluate_harmonic_balance(w.snes_state.data(), w.snes_residual.data())) {
            error = PETSC_ERR_ARG_WRONGSTATE;
        } else {
            for (std::size_t i = 0u; i < w.state_count; ++i) {
                out[i] = static_cast<PetscScalar>(w.snes_residual[i]);
            }
        }
    } catch (const std::exception &exception) {
        w.failure = EvaluationFailure::nonfinite;
        write_message(w.failure_message.data(), w.failure_message.size(), exception.what());
        error = PETSC_ERR_ARG_WRONGSTATE;
    } catch (...) {
        w.failure = EvaluationFailure::nonfinite;
        write_message(w.failure_message.data(), w.failure_message.size(),
            "exception during autonomous SNES residual evaluation");
        error = PETSC_ERR_ARG_WRONGSTATE;
    }
    const PetscErrorCode restore_out = VecRestoreArray(output, &out);
    const PetscErrorCode restore_in = VecRestoreArrayRead(input, &in);
    if (error == PETSC_SUCCESS) error = restore_out;
    if (error == PETSC_SUCCESS) error = restore_in;
    return error;
}

PetscErrorCode snes_projected_convergence_test(
    SNES snes,
    PetscInt,
    PetscReal,
    PetscReal,
    PetscReal function_norm,
    SNESConvergedReason *reason,
    void *raw_context) noexcept
{
    auto *context = static_cast<SnesCallbackContext *>(raw_context);
    if (context == nullptr || context->workspace == nullptr || reason == nullptr ||
        !std::isfinite(context->projected_tolerance) ||
        context->projected_tolerance <= 0.0) {
        return PETSC_ERR_ARG_WRONGSTATE;
    }
    AutonomousWorkspace &w = *context->workspace;
    *reason = SNES_CONVERGED_ITERATING;
    if (!std::isfinite(static_cast<double>(function_norm))) {
        w.failure = EvaluationFailure::nonfinite;
        write_message(w.failure_message.data(), w.failure_message.size(),
            "autonomous SNES residual norm is non-finite");
        return PETSC_ERR_ARG_WRONGSTATE;
    }

    Vec solution = nullptr;
    Vec function = nullptr;
    PetscErrorCode error = SNESGetSolution(snes, &solution);
    if (error == PETSC_SUCCESS) {
        error = SNESGetFunction(snes, &function, nullptr, nullptr);
    }
    if (error != PETSC_SUCCESS || solution == nullptr || function == nullptr) {
        return error != PETSC_SUCCESS ? error : PETSC_ERR_ARG_WRONGSTATE;
    }
    const PetscScalar *state_values = nullptr;
    error = VecGetArrayRead(solution, &state_values);
    if (error != PETSC_SUCCESS) return error;
    for (std::size_t i = 0u; i < w.state_count; ++i) {
        w.snes_state[i] = static_cast<double>(PetscRealPart(state_values[i]));
    }
    error = VecRestoreArrayRead(solution, &state_values);
    if (error != PETSC_SUCCESS) return error;
    if (!all_finite(w.snes_state.data(), w.snes_state.size())) {
        w.failure = EvaluationFailure::nonfinite;
        write_message(w.failure_message.data(), w.failure_message.size(),
            "accepted autonomous SNES iterate is non-finite");
        return PETSC_ERR_ARG_WRONGSTATE;
    }
    if (!w.reconstruct(
            w.snes_state.data(), w.problem.phase_samples,
            w.basis, w.basis_derivative, w.q, w.q_derivative,
            w.m, w.jacobian, w.m_tau)) {
        w.failure = EvaluationFailure::chart;
        write_message(w.failure_message.data(), w.failure_message.size(),
            "accepted autonomous SNES iterate is outside the Lambert chart");
        return PETSC_ERR_ARG_WRONGSTATE;
    }
    const double motion = w.scaled_orbit_motion(w.snes_state.data());
    if (!w.phase_motion_resolvable(w.snes_state.data(), motion)) {
        w.failure = EvaluationFailure::chart;
        write_message(w.failure_message.data(), w.failure_message.size(),
            "accepted autonomous SNES iterate has no resolvable phase motion");
        return PETSC_ERR_ARG_WRONGSTATE;
    }

    // Check components directly: the public projected residual is an
    // infinity norm, while PETSc's function_norm is an L2 norm that changes
    // with the number of modes and active spins.
    const PetscScalar *function_values = nullptr;
    error = VecGetArrayRead(function, &function_values);
    if (error != PETSC_SUCCESS) return error;
    double candidate_projected = 0.0;
    bool finite_components = true;
    for (std::size_t i = 0u; i < w.state_count; ++i) {
        const double value = static_cast<double>(PetscRealPart(function_values[i]));
        if (!std::isfinite(value)) {
            finite_components = false;
            continue;
        }
        const double normalized = i <= w.coefficient_count
            ? std::abs(value) / motion : std::abs(value);
        candidate_projected = std::max(candidate_projected, normalized);
    }
    error = VecRestoreArrayRead(function, &function_values);
    if (error != PETSC_SUCCESS) return error;
    if (!finite_components || !std::isfinite(candidate_projected)) {
        w.failure = EvaluationFailure::nonfinite;
        write_message(w.failure_message.data(), w.failure_message.size(),
            "autonomous SNES projected residual is non-finite");
        return PETSC_ERR_ARG_WRONGSTATE;
    }
    if (candidate_projected > context->projected_tolerance) {
        return PETSC_SUCCESS;
    }

    // Re-evaluate the residual at SNES's current accepted solution before
    // declaring convergence. A line-search trial or Jacobian probe is not a
    // certificate of the accepted iterate.
    error = SNESComputeFunction(snes, solution, function);
    if (error != PETSC_SUCCESS) return error;
    if (w.projected_residual <= context->projected_tolerance) {
        *reason = SNES_CONVERGED_FNORM_ABS;
    }
    return PETSC_SUCCESS;
}

PetscErrorCode snes_central_jacobian_callback(
    SNES, Vec input, Mat jacobian, Mat preconditioner, void *raw_context) noexcept
{
    auto *context = static_cast<SnesCallbackContext *>(raw_context);
    if (context == nullptr || context->workspace == nullptr ||
        input == nullptr || jacobian == nullptr || preconditioner == nullptr) {
        return PETSC_ERR_ARG_WRONGSTATE;
    }
    AutonomousWorkspace &w = *context->workspace;
    const auto safe_evaluate = [&w](
        const double *state, double *residual) noexcept {
        try {
            return w.evaluate_harmonic_balance(state, residual);
        } catch (const std::exception &exception) {
            w.failure = EvaluationFailure::nonfinite;
            write_message(w.failure_message.data(), w.failure_message.size(), exception.what());
            return false;
        } catch (...) {
            w.failure = EvaluationFailure::nonfinite;
            write_message(w.failure_message.data(), w.failure_message.size(),
                "exception during autonomous dense Jacobian evaluation");
            return false;
        }
    };
    const PetscScalar *in = nullptr;
    PetscErrorCode error = VecGetArrayRead(input, &in);
    if (error != PETSC_SUCCESS) return error;
    for (std::size_t i = 0u; i < w.state_count; ++i) {
        w.finite_difference_state[i] = static_cast<double>(PetscRealPart(in[i]));
    }
    const PetscErrorCode restore = VecRestoreArrayRead(input, &in);
    if (restore != PETSC_SUCCESS) return restore;

    const double epsilon_step = std::cbrt(std::numeric_limits<double>::epsilon());
    for (std::size_t column = 0u; column < w.state_count; ++column) {
        const bool local = w.problem.field_and_torque_are_phase_local &&
            column < w.coefficient_count;
        const auto width = 2u * w.problem.spin_count;
        if (local && column >= width) continue;
        const double base = w.finite_difference_state[column];
        double step = epsilon_step * std::max(1.0, std::abs(base));
        bool formed = false;
        for (unsigned int attempt = 0u; attempt < 24u; ++attempt) {
            w.finite_difference_state[column] = base + step;
            const bool plus_ok = safe_evaluate(
                w.finite_difference_state.data(), w.finite_difference_plus.data());
            if (!plus_ok && w.failure != EvaluationFailure::chart) {
                w.finite_difference_state[column] = base;
                return PETSC_ERR_ARG_WRONGSTATE;
            }
            if (!plus_ok) w.failure = EvaluationFailure::none;
            if (local && plus_ok) {
                std::copy(w.projected_samples.begin(), w.projected_samples.end(),
                          w.phase_local_positive.begin());
            }

            w.finite_difference_state[column] = base - step;
            const bool minus_ok = safe_evaluate(
                w.finite_difference_state.data(), w.finite_difference_minus.data());
            if (!minus_ok && w.failure != EvaluationFailure::chart) {
                w.finite_difference_state[column] = base;
                return PETSC_ERR_ARG_WRONGSTATE;
            }
            if (!minus_ok) w.failure = EvaluationFailure::none;
            w.finite_difference_state[column] = base;

            if (plus_ok && minus_ok) {
                formed = true;
                break;
            }
            step *= 0.5;
            if (step == 0.0 || base + step == base || base - step == base) break;
        }
        if (!formed) {
            w.failure = EvaluationFailure::chart;
            write_message(w.failure_message.data(), w.failure_message.size(),
                "cannot form a central Jacobian column inside the autonomous Lambert chart");
            return PETSC_ERR_ARG_WRONGSTATE;
        }
        const auto modes = local ? w.mode_count : 1u;
        for (std::size_t mode = 0u; mode < modes; ++mode) {
            const auto destination = column + mode * width;
            if (local) w.phase_local_column(column, mode, 0.5 / step);
            for (std::size_t row = 0u; row < w.state_count; ++row) {
                const double value = local ? w.finite_difference_plus[row] :
                    (w.finite_difference_plus[row] - w.finite_difference_minus[row]) / (2.0 * step);
                if (!std::isfinite(value)) {
                    w.failure = EvaluationFailure::nonfinite;
                    write_message(w.failure_message.data(), w.failure_message.size(),
                        "autonomous dense finite-difference Jacobian is non-finite");
                    return PETSC_ERR_ARG_WRONGSTATE;
                }
                error = MatSetValue(
                    jacobian, static_cast<PetscInt>(row), static_cast<PetscInt>(destination),
                    static_cast<PetscScalar>(value), INSERT_VALUES);
                if (error != PETSC_SUCCESS) return error;
            }
        }
    }
    error = MatAssemblyBegin(jacobian, MAT_FINAL_ASSEMBLY);
    if (error == PETSC_SUCCESS) error = MatAssemblyEnd(jacobian, MAT_FINAL_ASSEMBLY);
    if (error == PETSC_SUCCESS && preconditioner != jacobian) {
        error = MatAssemblyBegin(preconditioner, MAT_FINAL_ASSEMBLY);
        if (error == PETSC_SUCCESS) error = MatAssemblyEnd(preconditioner, MAT_FINAL_ASSEMBLY);
    }
    if (error != PETSC_SUCCESS) return error;

    // Each probe restored its base value. Rebuild the unperturbed residual.
    if (!safe_evaluate(
            w.finite_difference_state.data(), w.snes_residual.data())) {
        return PETSC_ERR_ARG_WRONGSTATE;
    }
    return PETSC_SUCCESS;
}

struct SnesDiagnostics {
    SNESConvergedReason reason = SNES_CONVERGED_ITERATING;
    KSPConvergedReason linear_reason = KSP_CONVERGED_ITERATING;
    PetscInt iterations = 0;
    bool dense = false;
};

bool run_snes_locked(
    AutonomousWorkspace &workspace,
    std::vector<double> &state,
    double tolerance,
    SnesDiagnostics *diagnostics,
    char *error_message,
    std::size_t error_capacity) noexcept
{
#if defined(PETSC_USE_COMPLEX)
    write_message(error_message, error_capacity,
        "autonomous orbit SNES requires a real-scalar PETSc build");
    return false;
#else
    if (diagnostics == nullptr || state.size() != workspace.state_count ||
        !std::isfinite(tolerance) || tolerance <= 0.0) {
        write_message(error_message, error_capacity,
            "autonomous orbit SNES state or tolerance is invalid");
        return false;
    }
    if (!initialize_petsc_locked(error_message, error_capacity)) return false;
    PetscErrorHandlerScope handler{};
    if (!handler.push()) {
        fullmag::fem::runtime::mark_petsc_slepc_process_unsafe_locked();
        write_message(error_message, error_capacity, "PetscPushErrorHandler failed");
        return false;
    }

    PetscResources resources{};
    SnesCallbackContext callback_context{&workspace, tolerance};
    PetscErrorCode error = SNESCreate(PETSC_COMM_SELF, &resources.snes);
    if (error == PETSC_SUCCESS) {
        error = VecCreateSeq(
            PETSC_COMM_SELF, static_cast<PetscInt>(workspace.state_count), &resources.input);
    }
    if (error == PETSC_SUCCESS) error = VecDuplicate(resources.input, &resources.residual);
    if (error == PETSC_SUCCESS) {
        PetscScalar *values = nullptr;
        error = VecGetArray(resources.input, &values);
        if (error == PETSC_SUCCESS) {
            for (std::size_t i = 0u; i < state.size(); ++i) {
                values[i] = static_cast<PetscScalar>(state[i]);
            }
            error = VecRestoreArray(resources.input, &values);
        }
    }
    if (error == PETSC_SUCCESS) error = SNESSetType(resources.snes, SNESNEWTONLS);
    if (error == PETSC_SUCCESS) {
        error = SNESSetFunction(
            resources.snes, resources.residual,
            snes_residual_callback, &callback_context);
    }
    if (error == PETSC_SUCCESS) {
        error = SNESSetConvergenceTest(
            resources.snes, snes_projected_convergence_test,
            &callback_context, nullptr);
    }

    diagnostics->dense = workspace.state_count <= kDenseJacobianMaxUnknowns;
    if (error == PETSC_SUCCESS && diagnostics->dense) {
        error = MatCreateSeqDense(
            PETSC_COMM_SELF, static_cast<PetscInt>(workspace.state_count),
            static_cast<PetscInt>(workspace.state_count), nullptr, &resources.jacobian);
        if (error == PETSC_SUCCESS) {
            error = SNESSetJacobian(
                resources.snes, resources.jacobian, resources.jacobian,
                snes_central_jacobian_callback, &callback_context);
        }
    } else if (error == PETSC_SUCCESS) {
        error = SNESSetUseMatrixFree(resources.snes, PETSC_FALSE, PETSC_TRUE);
    }
    if (error == PETSC_SUCCESS) {
        // The custom test checks the projected infinity norm relative to the
        // orbit's weighted movement scale, then the solve applies full LLGS.
        error = SNESSetTolerances(
            resources.snes, 0.0, 0.0, 0.0,
            static_cast<PetscInt>(workspace.problem.max_iterations), PETSC_DEFAULT);
    }
    KSP ksp = nullptr;
    PC pc = nullptr;
    if (error == PETSC_SUCCESS) error = SNESGetKSP(resources.snes, &ksp);
    if (error == PETSC_SUCCESS) {
        error = KSPSetType(ksp, diagnostics->dense ? KSPPREONLY : KSPGMRES);
    }
    if (error == PETSC_SUCCESS) error = KSPGetPC(ksp, &pc);
    if (error == PETSC_SUCCESS) {
        error = PCSetType(pc, diagnostics->dense ? PCLU : PCNONE);
    }
    if (error == PETSC_SUCCESS) {
        error = KSPSetTolerances(
            ksp, kKspRelativeTolerance,
            PETSC_DEFAULT, PETSC_DEFAULT, PETSC_DEFAULT);
    }
    if (error == PETSC_SUCCESS) error = SNESSolve(resources.snes, nullptr, resources.input);
    if (error == PETSC_SUCCESS) {
        error = SNESGetConvergedReason(resources.snes, &diagnostics->reason);
    }
    if (error == PETSC_SUCCESS) {
        error = SNESGetIterationNumber(resources.snes, &diagnostics->iterations);
    }
    if (error == PETSC_SUCCESS) error = KSPGetConvergedReason(ksp, &diagnostics->linear_reason);
    if (error == PETSC_SUCCESS) {
        const PetscScalar *values = nullptr;
        error = VecGetArrayRead(resources.input, &values);
        if (error == PETSC_SUCCESS) {
            for (std::size_t i = 0u; i < state.size(); ++i) {
                state[i] = static_cast<double>(PetscRealPart(values[i]));
            }
            error = VecRestoreArrayRead(resources.input, &values);
        }
    }

    const bool resources_closed = resources.close();
    const bool handler_closed = handler.pop();
    if (!resources_closed || !handler_closed) {
        write_message(error_message, error_capacity,
            "PETSc SNES cleanup failed; PETSc/SLEPc process is quarantined");
        return false;
    }
    if (error != PETSC_SUCCESS) {
        if (workspace.failure != EvaluationFailure::none) {
            write_message(error_message, error_capacity, workspace.failure_message.data());
        } else {
            char detail[160]{};
            std::snprintf(detail, sizeof(detail),
                "PETSc autonomous-orbit SNES failed with error %d (%s Jacobian)",
                static_cast<int>(error),
                diagnostics->dense ? "dense central-difference" : "matrix-free");
            write_message(error_message, error_capacity, detail);
        }
        return false;
    }
    if (diagnostics->reason <= 0) {
        char detail[200]{};
        std::snprintf(detail, sizeof(detail),
            "autonomous-orbit SNES did not converge (reason=%d iterations=%d)",
            static_cast<int>(diagnostics->reason),
            static_cast<int>(diagnostics->iterations));
        write_message(error_message, error_capacity, detail);
        return false;
    }
    return true;
#endif
}

AutonomousOrbitStatus status_for_failure(EvaluationFailure failure) noexcept
{
    switch (failure) {
    case EvaluationFailure::cancelled: return AutonomousOrbitStatus::cancelled;
    case EvaluationFailure::callback: return AutonomousOrbitStatus::callback_failed;
    case EvaluationFailure::none:
    case EvaluationFailure::chart:
    case EvaluationFailure::nonfinite:
    case EvaluationFailure::petsc:
        return AutonomousOrbitStatus::nonlinear_solve_failed;
    }
    return AutonomousOrbitStatus::nonlinear_solve_failed;
}

double projected_tolerance(const AutonomousOrbitProblem &problem) noexcept
{
    return std::min({
        problem.newton_rtol,
        0.01 * problem.llg_residual_rtol,
        0.01 * problem.power_balance_rtol,
    });
}

bool check_fundamental_period(
    const std::vector<double> &coefficients,
    std::size_t harmonics,
    std::size_t spin_count)
{
    std::vector<long double> powers(harmonics, 0.0L);
    long double maximum = 0.0L;
    for (std::size_t harmonic = 1u; harmonic <= harmonics; ++harmonic) {
        const std::size_t cmode = 2u * harmonic - 1u;
        const std::size_t smode = 2u * harmonic;
        long double power = 0.0L;
        for (std::size_t spin = 0u; spin < spin_count; ++spin) {
            for (std::size_t component = 0u; component < 2u; ++component) {
                const double c = coefficients[orbit_chart::coefficient_index(
                    cmode, spin, component, spin_count)];
                const double s = coefficients[orbit_chart::coefficient_index(
                    smode, spin, component, spin_count)];
                power += static_cast<long double>(c) * c +
                    static_cast<long double>(s) * s;
            }
        }
        powers[harmonic - 1u] = power;
        maximum = std::max(maximum, power);
    }
    if (!std::isfinite(maximum) || maximum <= 0.0L) return false;
    std::size_t divisor = 0u;
    for (std::size_t harmonic = 1u; harmonic <= harmonics; ++harmonic) {
        if (powers[harmonic - 1u] / maximum > 1.0e-20L) {
            divisor = std::gcd(divisor, harmonic);
        }
    }
    return divisor == 1u;
}

bool materialize_and_certify(
    AutonomousWorkspace &workspace,
    const std::vector<double> &coefficients,
    double omega,
    double current,
    double omega_scale_for_result,
    double current_scale_for_result,
    double projected_error,
    AutonomousOrbitResult *out,
    char *error,
    std::size_t error_capacity)
{
    if (out == nullptr || coefficients.size() != workspace.coefficient_count ||
        !std::isfinite(omega) || omega <= 0.0 ||
        !std::isfinite(current) || !std::isfinite(omega_scale_for_result) ||
        omega_scale_for_result <= 0.0 || !std::isfinite(current_scale_for_result) ||
        current_scale_for_result <= 0.0) {
        write_message(error, error_capacity,
            "autonomous orbit result has invalid coefficients, scales, frequency, or current");
        return false;
    }
    const bool fundamental_period = check_fundamental_period(
        coefficients, workspace.problem.harmonics, workspace.problem.spin_count);

    std::vector<double> qv;
    std::vector<double> qpv;
    std::vector<double> mv;
    std::vector<double> jv;
    std::vector<double> mtauv;
    if (!workspace.reconstruct(
            coefficients.data(), workspace.problem.validation_samples,
            workspace.validation_basis, workspace.validation_basis_derivative,
            qv, qpv, mv, jv, mtauv)) {
        workspace.failure = EvaluationFailure::chart;
        write_message(error, error_capacity,
            "autonomous validation orbit leaves the fixed Lambert chart");
        return false;
    }
    std::vector<double> zero_validation(workspace.problem.validation_samples, 0.0);
    std::vector<double> field(mv.size(), std::numeric_limits<double>::quiet_NaN());
    std::vector<double> torque(mv.size(), std::numeric_limits<double>::quiet_NaN());
    if (!workspace.evaluate_physics(
            mv, workspace.problem.validation_samples, zero_validation,
            current, field, torque)) {
        write_message(error, error_capacity, workspace.failure_message.data());
        return false;
    }

    const std::size_t phases = workspace.problem.validation_samples;
    const std::size_t spins = workspace.problem.spin_count;
    ScaledEuclideanNorm defect_norm;
    ScaledEuclideanNorm velocity_norm;
    ScaledEuclideanNorm rhs_norm;
    ScaledEuclideanNorm roundoff_norm;
    // The RMS speed of the whole cycle regularizes a momentarily stationary
    // spin. It is independent of the torque being tested. Do not let a small
    // action weight hide a local violation on a moving spin.
    for (std::size_t spin = 0u; spin < spins; ++spin) {
        const double weight = std::sqrt(
            workspace.normalized_weights[spin] / static_cast<double>(phases));
        for (std::size_t phase = 0u; phase < phases; ++phase) {
            const auto offset = 3u * (phase * spins + spin);
            for (std::size_t c = 0u; c < 3u; ++c) {
                velocity_norm.add(weight * (omega * mtauv[offset + c]));
            }
        }
    }
    const double velocity_value = velocity_norm.value();
    double maximum_local_llgs = 0.0;
    double maximum_tangency = 0.0;
    long double gilbert_power = 0.0L;
    long double current_power = 0.0L;
    const double eps = std::numeric_limits<double>::epsilon();
    for (std::size_t phase = 0u; phase < phases; ++phase) {
        for (std::size_t spin = 0u; spin < spins; ++spin) {
            const std::size_t node = phase * spins + spin;
            const std::size_t offset = 3u * node;
            const double *mag = mv.data() + offset;
            const double *h = field.data() + offset;
            const double *tau = torque.data() + offset;
            const double *mtau = mtauv.data() + offset;
            const double alpha = workspace.problem.alpha_by_spin[spin];
            double inverse = 0.0;
            double damping = 0.0;
            gilbert_factors(alpha, &inverse, &damping);
            double cross_m_h[3]{};
            double double_cross[3]{};
            cross3(mag, h, cross_m_h);
            cross3(mag, cross_m_h, double_cross);
            double velocity[3]{};
            double precession[3]{};
            double damping_rhs[3]{};
            double rhs[3]{};
            double defect[3]{};
            double local_error[3]{};
            const double weight = std::sqrt(
                workspace.normalized_weights[spin] / static_cast<double>(phases));
            for (std::size_t c = 0u; c < 3u; ++c) {
                velocity[c] = omega * mtau[c];
                precession[c] = -workspace.problem.gamma0_m_per_a_s *
                    inverse * cross_m_h[c];
                damping_rhs[c] = -workspace.problem.gamma0_m_per_a_s *
                    damping * double_cross[c];
                rhs[c] = precession[c] + damping_rhs[c] + tau[c];
                defect[c] = velocity[c] - rhs[c];
                local_error[c] = 64.0 * eps *
                    (std::abs(velocity[c]) + std::abs(precession[c]) +
                     std::abs(damping_rhs[c]) + std::abs(tau[c]));
                if (!std::isfinite(velocity[c]) || !std::isfinite(rhs[c]) ||
                    !std::isfinite(defect[c]) || !std::isfinite(local_error[c])) {
                    workspace.failure = EvaluationFailure::nonfinite;
                    write_message(error, error_capacity,
                        "full-vector autonomous LLGS or its roundoff bound is non-finite");
                    return false;
                }
                defect_norm.add(weight * defect[c]);
                rhs_norm.add(weight * rhs[c]);
                roundoff_norm.add(weight * local_error[c]);
            }
            const double local_defect = norm3(defect);
            const double local_scale = std::max({velocity_value, norm3(velocity), norm3(rhs)});
            if (!std::isfinite(local_scale) || !std::isfinite(local_defect)) {
                workspace.failure = EvaluationFailure::nonfinite;
                write_message(error, error_capacity,
                    "autonomous local full-vector LLGS norm is non-finite");
                return false;
            }
            if (local_defect > norm3(local_error)) {
                // A zero scale implies both vectors (hence the defect) vanish.
                maximum_local_llgs = std::max(maximum_local_llgs, local_defect / local_scale);
            }

            // Scale tau before the dot product so radial components remain
            // measurable even for subnormal torques. Only its local FP64 dot
            // accumulation error is exempted from the relative tangency test.
            const double torque_scale = std::max({
                std::abs(tau[0]), std::abs(tau[1]), std::abs(tau[2])});
            if (torque_scale > 0.0) {
                const double scaled_tau[3] = {
                    tau[0] / torque_scale, tau[1] / torque_scale, tau[2] / torque_scale};
                const double scaled_norm = norm3(scaled_tau);
                const double dot_value = dot3(mag, scaled_tau);
                const double dot_bound = 8.0 * eps *
                    (std::abs(mag[0] * scaled_tau[0]) +
                     std::abs(mag[1] * scaled_tau[1]) +
                     std::abs(mag[2] * scaled_tau[2]));
                const double relative = std::abs(dot_value) <= dot_bound
                    ? 0.0 : std::abs(dot_value) / scaled_norm;
                maximum_tangency = std::max(maximum_tangency, relative);
            }

            const long double cross_sq =
                static_cast<long double>(cross_m_h[0]) * cross_m_h[0] +
                static_cast<long double>(cross_m_h[1]) * cross_m_h[1] +
                static_cast<long double>(cross_m_h[2]) * cross_m_h[2];
            const long double h_dot_tau =
                static_cast<long double>(h[0]) * tau[0] +
                static_cast<long double>(h[1]) * tau[1] +
                static_cast<long double>(h[2]) * tau[2];
            const long double spin_action =
                static_cast<long double>(workspace.problem.spin_action_j_s[spin]);
            gilbert_power -=
                static_cast<long double>(workspace.problem.gamma0_m_per_a_s) *
                workspace.problem.gamma0_m_per_a_s * spin_action *
                damping * cross_sq / static_cast<long double>(phases);
            current_power -=
                static_cast<long double>(workspace.problem.gamma0_m_per_a_s) *
                spin_action * h_dot_tau / static_cast<long double>(phases);
        }
    }

    const double defect_value = defect_norm.value();
    const double rhs_value = rhs_norm.value();
    const double arithmetic_bound = roundoff_norm.value();
    const double llgs_denominator = std::max(velocity_value, rhs_value);
    double relative_llgs = 0.0;
    if (llgs_denominator == 0.0) {
        relative_llgs = defect_value == 0.0 ? 0.0 : std::numeric_limits<double>::max();
    } else if (defect_value <= arithmetic_bound) {
        relative_llgs = 0.0;
    } else {
        relative_llgs = defect_value / llgs_denominator;
    }
    relative_llgs = std::max(relative_llgs, maximum_local_llgs);
    const double pg = static_cast<double>(gilbert_power);
    const double pj = static_cast<double>(current_power);
    const long double power_scale = std::max(std::abs(gilbert_power), std::abs(current_power));
    const double power_imbalance = power_scale == 0.0L
        ? std::numeric_limits<double>::max()
        : static_cast<double>(std::abs(gilbert_power + current_power) / power_scale);
    if (!std::isfinite(relative_llgs) || !std::isfinite(maximum_tangency) ||
        !std::isfinite(pg) || !std::isfinite(pj) || !std::isfinite(power_imbalance)) {
        workspace.failure = EvaluationFailure::nonfinite;
        write_message(error, error_capacity,
            "autonomous orbit validation metrics are non-finite");
        return false;
    }

    if (!workspace.reconstruct(
            coefficients.data(), workspace.output_count,
            workspace.output_basis, workspace.output_basis_derivative,
            qv, qpv, mv, jv, mtauv)) {
        workspace.failure = EvaluationFailure::chart;
        write_message(error, error_capacity,
            "requested autonomous output samples leave the fixed Lambert chart");
        return false;
    }
    out->spin_count = spins;
    out->seed_phase_count = workspace.problem.seed_phase_count;
    out->angular_frequency_rad_s = omega;
    out->frequency_scale_rad_s = omega_scale_for_result;
    out->current_density_a_per_m2 = current;
    out->current_scale_a_per_m2 = current_scale_for_result;
    out->maximum_relative_tangency_tau = maximum_tangency;
    out->relative_llgs_residual = relative_llgs;
    out->projected_residual = projected_error;
    out->gilbert_work_power_w = pg;
    out->current_work_power_w = pj;
    out->relative_power_imbalance = power_imbalance;
    out->physics_fingerprint = workspace.problem.physics_fingerprint;
    out->harmonics = workspace.problem.harmonics;
    out->phase_samples = workspace.problem.phase_samples;
    out->validation_samples = workspace.problem.validation_samples;
    out->output_phase_count = workspace.output_count;
    out->q_coefficients_aos = coefficients;
    out->sampled_m_aos = std::move(mv);
    out->reference_m_aos = workspace.reference;
    out->tangent_frame_xyz = workspace.frames;

    out->fundamental_period_verified = fundamental_period;
    const double tangency_tolerance = std::max(
        128.0 * std::numeric_limits<double>::epsilon(),
        std::min(1.0e-10, workspace.problem.llg_residual_rtol));
    const bool accepted = fundamental_period &&
        projected_error <= projected_tolerance(workspace.problem) &&
        relative_llgs <= workspace.problem.llg_residual_rtol &&
        maximum_tangency <= tangency_tolerance && pg < 0.0 && pj > 0.0 &&
        power_imbalance <= workspace.problem.power_balance_rtol;
    out->certified = accepted;
    if (!accepted) {
        if (!fundamental_period) {
            write_message(error, error_capacity,
                "computed autonomous interval is not a resolved fundamental period");
        } else if (projected_error > projected_tolerance(workspace.problem)) {
            write_tolerance_message(error, error_capacity,
                "projected autonomous residual %.6e exceeds tolerance %.6e",
                projected_error, projected_tolerance(workspace.problem));
        } else if (relative_llgs > workspace.problem.llg_residual_rtol) {
            write_tolerance_message(error, error_capacity,
                "independent full-vector LLGS defect %.6e exceeds tolerance %.6e",
                relative_llgs, workspace.problem.llg_residual_rtol);
        } else if (maximum_tangency > tangency_tolerance) {
            write_tolerance_message(error, error_capacity,
                "relative radial torque %.6e exceeds tolerance %.6e",
                maximum_tangency, tangency_tolerance);
        } else if (!(pg < 0.0 && pj > 0.0)) {
            write_message(error, error_capacity,
                "cycle requires negative Gilbert work and positive signed-current work");
        } else {
            write_tolerance_message(error, error_capacity,
                "autonomous power imbalance %.6e exceeds tolerance %.6e",
                power_imbalance, workspace.problem.power_balance_rtol);
        }
    }
    return true;
}

AutonomousOrbitStatus solve_fixed_resolved(
    const AutonomousOrbitProblem &problem,
    const double *seed_m_aos,
    double current,
    double frequency_seed,
    AutonomousOrbitResult *out,
    char *error,
    std::size_t error_capacity,
    void *additional_cancel_context = nullptr,
    bool (*additional_cancel_requested)(void *user_context) noexcept = nullptr) noexcept
{
    if (out == nullptr) {
        write_message(error, error_capacity, "autonomous orbit result pointer is null");
        return AutonomousOrbitStatus::invalid_input;
    }
    *out = AutonomousOrbitResult{};
    if (error != nullptr && error_capacity != 0u) error[0] = '\0';
    if (!std::isfinite(current) || current == 0.0 ||
        !std::isfinite(frequency_seed) || frequency_seed <= 0.0) {
        write_message(error, error_capacity,
            "fixed-current autonomous solve requires nonzero signed current and positive frequency seed");
        return AutonomousOrbitStatus::invalid_input;
    }
    if ((problem.should_interrupt != nullptr &&
         problem.should_interrupt(problem.interrupt_user_context)) ||
        (additional_cancel_requested != nullptr &&
         additional_cancel_requested(additional_cancel_context))) {
        write_message(error, error_capacity,
            "autonomous fixed-current solve was cancelled before initialization");
        return AutonomousOrbitStatus::cancelled;
    }
#if defined(PETSC_USE_COMPLEX)
    write_message(error, error_capacity,
        "autonomous orbit SNES requires a real-scalar PETSc build");
    return AutonomousOrbitStatus::nonlinear_solve_failed;
#else
    try {
        std::size_t coefficient_count = 0u;
        std::size_t fixed_state_count = 0u;
        AutonomousOrbitProblem resolved{};
        if (!resolve_problem(
                problem, seed_m_aos, &resolved, &coefficient_count,
                &fixed_state_count, error, error_capacity)) {
            return AutonomousOrbitStatus::invalid_input;
        }
        (void)fixed_state_count;

        std::unique_lock<std::mutex> process_lock(
            fullmag::fem::runtime::petsc_slepc_process_mutex());
        AutonomousWorkspace workspace(
            resolved, seed_m_aos, current, frequency_seed, std::abs(current),
            nullptr, nullptr, nullptr,
            additional_cancel_context, additional_cancel_requested);
        std::vector<double> state(workspace.state_count, 0.0);
        std::copy(
            workspace.initial_coefficients_storage.begin(),
            workspace.initial_coefficients_storage.end(), state.begin());
        state[coefficient_count] = 1.0;
        if (!workspace.evaluate_harmonic_balance(
                state.data(), workspace.snes_residual.data())) {
            write_message(error, error_capacity, workspace.failure_message.data());
            return status_for_failure(workspace.failure);
        }

        const double solve_tolerance = projected_tolerance(resolved);
        if (workspace.projected_residual > solve_tolerance) {
            const double fitted = workspace.fitted_seed_frequency_ratio();
            if (std::isfinite(fitted) && fitted > 0.0 && fitted != 1.0 &&
                std::isfinite(fitted * frequency_seed) && fitted * frequency_seed > 0.0) {
                state[coefficient_count] = fitted;
                if (!workspace.evaluate_harmonic_balance(
                        state.data(), workspace.snes_residual.data())) {
                    write_message(error, error_capacity, workspace.failure_message.data());
                    return status_for_failure(workspace.failure);
                }
            }
        }
        if (workspace.projected_residual <= solve_tolerance) {
            AutonomousOrbitResult seed_candidate{};
            char seed_error[512]{};
            const double omega = state[coefficient_count] * frequency_seed;
            if (!materialize_and_certify(
                    workspace, workspace.initial_coefficients_storage, omega, current,
                    std::abs(omega), std::abs(current), workspace.projected_residual,
                    &seed_candidate, seed_error, sizeof(seed_error))) {
                write_message(error, error_capacity, seed_error);
                return status_for_failure(workspace.failure);
            }
            if (seed_candidate.certified) {
                *out = std::move(seed_candidate);
                return AutonomousOrbitStatus::success;
            }
            // If the seed already solves the full vector equation, a failed
            // tangency, fundamental-period, or power certificate is a physical
            // model rejection; do not let Newton perturb an exact uncertifiable
            // orbit into a different branch. A weak but incorrect frequency
            // still has a large relative full-LLGS defect and reaches SNES.
            const double tangent_limit = std::max(
                128.0 * std::numeric_limits<double>::epsilon(),
                std::min(1.0e-10, resolved.llg_residual_rtol));
            if (seed_candidate.projected_residual <= solve_tolerance &&
                seed_candidate.relative_llgs_residual <= resolved.llg_residual_rtol) {
                *out = std::move(seed_candidate);
                if (error != nullptr && error_capacity != 0u && seed_error[0] != '\0') {
                    write_message(error, error_capacity, seed_error);
                }
                return AutonomousOrbitStatus::residual_rejected;
            }
            if (seed_candidate.maximum_relative_tangency_tau > tangent_limit) {
                *out = std::move(seed_candidate);
                write_message(error, error_capacity,
                    "direct torque fails pointwise relative tangency; projected HBM cannot correct a radial component");
                return AutonomousOrbitStatus::residual_rejected;
            }
            if (seed_candidate.projected_residual == 0.0) {
                *out = std::move(seed_candidate);
                write_message(error, error_capacity,
                    "projected HBM is at machine zero but independent full LLGS still fails");
                return AutonomousOrbitStatus::residual_rejected;
            }
        }

        SnesDiagnostics diagnostics{};
        if (!run_snes_locked(
                workspace, state, solve_tolerance, &diagnostics,
                error, error_capacity)) {
            return status_for_failure(workspace.failure);
        }
        if (!workspace.evaluate_harmonic_balance(
                state.data(), workspace.snes_residual.data())) {
            write_message(error, error_capacity, workspace.failure_message.data());
            return status_for_failure(workspace.failure);
        }
        const double omega = state[coefficient_count] * frequency_seed;
        if (!std::isfinite(omega) || omega <= 0.0) {
            write_message(error, error_capacity,
                "autonomous fixed-current solve produced a non-positive frequency");
            return AutonomousOrbitStatus::nonlinear_solve_failed;
        }
        std::vector<double> coefficients(
            state.begin(), state.begin() + static_cast<std::ptrdiff_t>(coefficient_count));
        if (!materialize_and_certify(
                workspace, coefficients, omega, current, std::abs(omega), std::abs(current),
                workspace.projected_residual, out, error, error_capacity)) {
            return status_for_failure(workspace.failure);
        }
        if (!out->certified) {
            if (out->projected_residual > solve_tolerance) {
                write_tolerance_message(error, error_capacity,
                    "projected autonomous residual %.6e exceeds tolerance %.6e",
                    out->projected_residual, solve_tolerance);
                return AutonomousOrbitStatus::nonlinear_solve_failed;
            }
            return AutonomousOrbitStatus::residual_rejected;
        }
        return AutonomousOrbitStatus::success;
    } catch (const std::bad_alloc &) {
        write_message(error, error_capacity,
            "allocation failed while solving autonomous current orbit");
        return AutonomousOrbitStatus::nonlinear_solve_failed;
    } catch (const std::exception &exception) {
        write_message(error, error_capacity, exception.what());
        return AutonomousOrbitStatus::invalid_input;
    } catch (...) {
        write_message(error, error_capacity,
            "unknown exception while solving autonomous current orbit");
        return AutonomousOrbitStatus::nonlinear_solve_failed;
    }
#endif
}

std::int32_t direction_of(double delta) noexcept
{
    return delta > 0.0 ? 1 : (delta < 0.0 ? -1 : 0);
}

void set_branch_message(
    AutonomousOrbitBranchResult &result, const char *message) noexcept
{
    std::snprintf(result.message.data(), result.message.size(), "%s",
        message != nullptr ? message : "");
}

void set_branch_solver_message(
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

bool branch_interrupted(
    const AutonomousOrbitProblem &problem,
    const AutonomousOrbitBranchCallbacks &callbacks) noexcept
{
    return (problem.should_interrupt != nullptr &&
            problem.should_interrupt(problem.interrupt_user_context)) ||
        (callbacks.cancel_requested != nullptr &&
            callbacks.cancel_requested(callbacks.user_context));
}

AutonomousOrbitStatus refresh_anchor(
    const AutonomousOrbitProblem &problem,
    const double *seed_m_aos,
    double current,
    double omega_scale,
    double current_scale,
    const std::vector<double> &coefficients,
    const std::vector<double> &phase_reference,
    AutonomousOrbitResult *out,
    char *error,
    std::size_t error_capacity,
    void *additional_cancel_context = nullptr,
    bool (*additional_cancel_requested)(void *user_context) noexcept = nullptr) noexcept
{
    try {
        AutonomousWorkspace workspace(
            problem, seed_m_aos, current, omega_scale, current_scale,
            &coefficients, &phase_reference, nullptr,
            additional_cancel_context, additional_cancel_requested);
        const double omega = out->angular_frequency_rad_s;
        const double scaled_omega = omega / omega_scale;
        std::vector<double> state(workspace.state_count, 0.0);
        std::copy(coefficients.begin(), coefficients.end(), state.begin());
        state[workspace.coefficient_count] = scaled_omega;
        if (!workspace.evaluate_harmonic_balance(
                state.data(), workspace.snes_residual.data())) {
            write_message(error, error_capacity, workspace.failure_message.data());
            return status_for_failure(workspace.failure);
        }
        AutonomousOrbitResult refreshed{};
        if (!materialize_and_certify(
                workspace, coefficients, omega, current, omega_scale, current_scale,
                workspace.projected_residual, &refreshed, error, error_capacity)) {
            return status_for_failure(workspace.failure);
        }
        if (!refreshed.certified) return AutonomousOrbitStatus::residual_rejected;
        *out = std::move(refreshed);
        return AutonomousOrbitStatus::success;
    } catch (const std::bad_alloc &) {
        write_message(error, error_capacity, "allocation failed while revalidating an autonomous anchor");
        return AutonomousOrbitStatus::nonlinear_solve_failed;
    } catch (const std::exception &exception) {
        write_message(error, error_capacity, exception.what());
        return AutonomousOrbitStatus::invalid_input;
    } catch (...) {
        write_message(error, error_capacity, "unknown exception while revalidating an autonomous anchor");
        return AutonomousOrbitStatus::nonlinear_solve_failed;
    }
}

} // namespace

AutonomousOrbitStatus solve_autonomous_orbit_at_current(
    const AutonomousOrbitProblem &problem,
    const double *seed_m_aos,
    double current_density_a_per_m2,
    double frequency_seed_rad_s,
    AutonomousOrbitResult *out_result,
    char *error_message,
    std::size_t error_capacity) noexcept
{
    return solve_fixed_resolved(
        problem, seed_m_aos, current_density_a_per_m2, frequency_seed_rad_s,
        out_result, error_message, error_capacity);
}

AutonomousOrbitBranchResult continue_autonomous_current_branch(
    const AutonomousOrbitProblem &problem,
    const double *first_seed_m_aos,
    double first_current_density_a_per_m2,
    double first_frequency_seed_rad_s,
    const double *second_seed_m_aos,
    double second_current_density_a_per_m2,
    double second_frequency_seed_rad_s,
    const AutonomousOrbitBranchPolicy &policy,
    const AutonomousOrbitBranchCallbacks &callbacks) noexcept
{
    AutonomousOrbitBranchResult result{};
    result.status = AutonomousOrbitBranchStatus::invalid_input;
    result.last_solver_status = AutonomousOrbitStatus::invalid_input;
    result.next_arc_step = policy.initial_arc_step;
    char error[512]{};
    try {
        if (first_seed_m_aos == nullptr || second_seed_m_aos == nullptr ||
            first_seed_m_aos == second_seed_m_aos ||
            callbacks.on_certified_point == nullptr) {
            set_branch_message(result,
                "2C continuation requires separate seed buffers and a certified-point callback");
            return result;
        }
        if (!std::isfinite(first_current_density_a_per_m2) ||
            !std::isfinite(second_current_density_a_per_m2) ||
            first_current_density_a_per_m2 == 0.0 ||
            second_current_density_a_per_m2 == 0.0 ||
            first_current_density_a_per_m2 == second_current_density_a_per_m2 ||
            std::signbit(first_current_density_a_per_m2) !=
                std::signbit(second_current_density_a_per_m2)) {
            set_branch_message(result,
                "2C anchor currents must be distinct, nonzero, finite, and have the same sign");
            return result;
        }
        const double current_scale = std::max(
            std::abs(first_current_density_a_per_m2),
            std::abs(second_current_density_a_per_m2));
        if (first_current_density_a_per_m2 / current_scale == 0.0 ||
            second_current_density_a_per_m2 / current_scale == 0.0) {
            set_branch_message(result, "2C anchor current vanishes in the common PALC scale");
            return result;
        }
        if (!std::isfinite(first_frequency_seed_rad_s) || first_frequency_seed_rad_s <= 0.0 ||
            !std::isfinite(second_frequency_seed_rad_s) || second_frequency_seed_rad_s <= 0.0) {
            set_branch_message(result,
                "both 2C anchor frequency seeds must be positive and finite");
            return result;
        }
        if (!std::isfinite(policy.min_arc_step) ||
            !std::isfinite(policy.initial_arc_step) ||
            !std::isfinite(policy.max_arc_step) ||
            policy.min_arc_step <= 0.0 ||
            policy.initial_arc_step < policy.min_arc_step ||
            policy.max_arc_step < policy.initial_arc_step ||
            policy.max_arc_step > 2.0 ||
            policy.max_steps == 0u || policy.max_steps > 10000u) {
            set_branch_message(result,
                "2C PALC requires 0 < min_step <= initial_step <= max_step <= 2 and 1..10000 steps");
            return result;
        }

        std::size_t coefficient_count = 0u;
        std::size_t fixed_state_count = 0u;
        AutonomousOrbitProblem resolved{};
        if (!resolve_problem(
                problem, first_seed_m_aos, &resolved, &coefficient_count,
                &fixed_state_count, error, sizeof(error))) {
            set_branch_message(result, error);
            return result;
        }
        std::size_t second_coefficient_count = 0u;
        std::size_t second_state_count = 0u;
        AutonomousOrbitProblem second_resolved{};
        if (!resolve_problem(
                problem, second_seed_m_aos, &second_resolved,
                &second_coefficient_count, &second_state_count, error, sizeof(error)) ||
            second_coefficient_count != coefficient_count ||
            second_resolved.phase_samples != resolved.phase_samples ||
            second_resolved.validation_samples != resolved.validation_samples ||
            second_state_count != fixed_state_count) {
            set_branch_message(result, error[0] != '\0'
                ? error : "2C anchor seed layouts are incompatible");
            return result;
        }
        std::size_t branch_state_count = 0u;
        if (!checked_sum(coefficient_count, 2u, &branch_state_count) ||
            branch_state_count > static_cast<std::size_t>(
                std::numeric_limits<PetscInt>::max())) {
            set_branch_message(result, "2C PALC state exceeds the PETSc integer range");
            return result;
        }

        if (branch_interrupted(resolved, callbacks)) {
            result.status = AutonomousOrbitBranchStatus::cancelled;
            result.last_solver_status = AutonomousOrbitStatus::cancelled;
            set_branch_message(result, "2C continuation was cancelled before solving its anchors");
            return result;
        }

        AutonomousOrbitResult first{};
        AutonomousOrbitResult second{};
        error[0] = '\0';
        AutonomousOrbitStatus solver_status = solve_fixed_resolved(
            resolved, first_seed_m_aos, first_current_density_a_per_m2,
            first_frequency_seed_rad_s, &first, error, sizeof(error),
            callbacks.user_context, callbacks.cancel_requested);
        result.last_solver_status = solver_status;
        if (solver_status != AutonomousOrbitStatus::success || !first.certified) {
            result.status = solver_status == AutonomousOrbitStatus::cancelled
                ? AutonomousOrbitBranchStatus::cancelled
                : solver_status == AutonomousOrbitStatus::callback_failed
                    ? AutonomousOrbitBranchStatus::callback_failed
                    : solver_status == AutonomousOrbitStatus::invalid_input
                        ? AutonomousOrbitBranchStatus::invalid_input
                        : AutonomousOrbitBranchStatus::incomplete;
            set_branch_solver_message(result, solver_status, error);
            return result;
        }
        if (branch_interrupted(resolved, callbacks)) {
            result.status = AutonomousOrbitBranchStatus::cancelled;
            result.last_solver_status = AutonomousOrbitStatus::cancelled;
            set_branch_message(result, "2C continuation was cancelled between independent anchors");
            return result;
        }
        error[0] = '\0';
        solver_status = solve_fixed_resolved(
            resolved, second_seed_m_aos, second_current_density_a_per_m2,
            second_frequency_seed_rad_s, &second, error, sizeof(error),
            callbacks.user_context, callbacks.cancel_requested);
        result.last_solver_status = solver_status;
        if (solver_status != AutonomousOrbitStatus::success || !second.certified) {
            result.status = solver_status == AutonomousOrbitStatus::cancelled
                ? AutonomousOrbitBranchStatus::cancelled
                : solver_status == AutonomousOrbitStatus::callback_failed
                    ? AutonomousOrbitBranchStatus::callback_failed
                    : solver_status == AutonomousOrbitStatus::invalid_input
                        ? AutonomousOrbitBranchStatus::invalid_input
                        : AutonomousOrbitBranchStatus::incomplete;
            set_branch_solver_message(result, solver_status, error);
            return result;
        }

        const double omega_scale = std::max(
            std::abs(first.angular_frequency_rad_s),
            std::abs(second.angular_frequency_rad_s));
        if (!std::isfinite(omega_scale) || omega_scale <= 0.0 ||
            first.angular_frequency_rad_s / omega_scale == 0.0 ||
            second.angular_frequency_rad_s / omega_scale == 0.0) {
            result.last_solver_status = AutonomousOrbitStatus::invalid_input;
            set_branch_message(result, "2C anchor frequencies require a representable common PALC scale");
            return result;
        }

        const auto weights = spin_weights(problem);

        std::vector<double> aligned_second;
        if (!orbit_chart::align_orbit_phase(
                first.q_coefficients_aos, second.q_coefficients_aos,
                problem.harmonics, problem.spin_count, weights, aligned_second) ||
            aligned_second.size() != coefficient_count ||
            !all_finite(aligned_second.data(), aligned_second.size())) {
            result.status = AutonomousOrbitBranchStatus::incomplete;
            set_branch_message(result, "failed to phase-align the second independent 2C anchor");
            return result;
        }

        // Both independently solved anchors are re-evaluated in the common
        // frequency/current scales and the first anchor's phase section before
        // either is exposed to the caller.
        error[0] = '\0';
        solver_status = refresh_anchor(
            resolved, first_seed_m_aos, first_current_density_a_per_m2,
            omega_scale, current_scale, first.q_coefficients_aos,
            first.q_coefficients_aos, &first, error, sizeof(error),
            callbacks.user_context, callbacks.cancel_requested);
        result.last_solver_status = solver_status;
        if (solver_status != AutonomousOrbitStatus::success) {
            result.status = solver_status == AutonomousOrbitStatus::cancelled
                ? AutonomousOrbitBranchStatus::cancelled
                : solver_status == AutonomousOrbitStatus::callback_failed
                    ? AutonomousOrbitBranchStatus::callback_failed
                    : AutonomousOrbitBranchStatus::incomplete;
            set_branch_solver_message(result, solver_status, error);
            return result;
        }
        error[0] = '\0';
        solver_status = refresh_anchor(
            resolved, second_seed_m_aos, second_current_density_a_per_m2,
            omega_scale, current_scale, aligned_second,
            first.q_coefficients_aos, &second, error, sizeof(error),
            callbacks.user_context, callbacks.cancel_requested);
        result.last_solver_status = solver_status;
        if (solver_status != AutonomousOrbitStatus::success) {
            result.status = solver_status == AutonomousOrbitStatus::cancelled
                ? AutonomousOrbitBranchStatus::cancelled
                : solver_status == AutonomousOrbitStatus::callback_failed
                    ? AutonomousOrbitBranchStatus::callback_failed
                    : AutonomousOrbitBranchStatus::incomplete;
            set_branch_solver_message(result, solver_status, error);
            return result;
        }

        auto make_state = [&](const AutonomousOrbitResult &orbit) {
            std::vector<double> state(branch_state_count, 0.0);
            std::copy(
                orbit.q_coefficients_aos.begin(), orbit.q_coefficients_aos.end(),
                state.begin());
            state[coefficient_count] = orbit.angular_frequency_rad_s / omega_scale;
            state[coefficient_count + 1u] =
                orbit.current_density_a_per_m2 / current_scale;
            return state;
        };
        std::vector<double> older_state = make_state(first);
        std::vector<double> current_state = make_state(second);
        const std::size_t mode_count = 2u * resolved.harmonics + 1u;
        const PalcMetric metric{weights, mode_count};
        const double anchor_distance = metric.distance(current_state.data(), older_state.data());
        if (!std::isfinite(anchor_distance) || anchor_distance <= 0.0) {
            set_branch_message(result,
                "phase-aligned 2C anchors do not define a finite oriented PALC secant");
            return result;
        }
        std::vector<double> tangent(branch_state_count, 0.0);
        for (std::size_t i = 0u; i < branch_state_count; ++i) {
            tangent[i] = (current_state[i] - older_state[i]) / anchor_distance;
        }
        if (!all_finite(tangent.data(), tangent.size())) {
            set_branch_message(result, "2C anchor tangent is non-finite");
            return result;
        }

        result.frequency_scale_rad_s = omega_scale;
        result.current_scale_a_per_m2 = current_scale;
        result.has_certified_point = false;
        result.accepted_point_count = 0u;
        result.accepted_palc_step_count = 0u;
        result.retry_count = 0u;
        result.cumulative_arclength = 0.0;
        result.last_accepted_arc_step = 0.0;
        result.next_arc_step = policy.initial_arc_step;

        struct PointHistory {
            double current = 0.0;
            double arclength = 0.0;
            std::size_t index = 0u;
        };
        std::vector<PointHistory> history;
        history.reserve(policy.max_steps + 2u);

        auto publish = [&](const AutonomousOrbitResult &orbit,
                           const AutonomousOrbitBranchPoint &point) -> bool {
            if (branch_interrupted(resolved, callbacks)) {
                result.status = AutonomousOrbitBranchStatus::cancelled;
                result.last_solver_status = AutonomousOrbitStatus::cancelled;
                set_branch_message(result,
                    "2C continuation was cancelled before publishing a certified point");
                return false;
            }
            std::array<char, 512> callback_error{};
            const AutonomousOrbitBranchDecision decision =
                callbacks.on_certified_point(
                    callbacks.user_context, point, orbit,
                    callback_error.data(), callback_error.size());
            if (decision != AutonomousOrbitBranchDecision::continue_branch) {
                result.status = AutonomousOrbitBranchStatus::callback_failed;
                result.last_solver_status = AutonomousOrbitStatus::callback_failed;
                set_branch_message(result, callback_error[0] != '\0'
                    ? callback_error.data()
                    : "2C certified-point callback reported an error");
                return false;
            }
            result.has_certified_point = true;
            ++result.accepted_point_count;
            result.last_angular_frequency_rad_s = orbit.angular_frequency_rad_s;
            result.last_current_density_a_per_m2 = orbit.current_density_a_per_m2;
            result.cumulative_arclength = point.cumulative_arclength;
            result.last_accepted_arc_step = point.accepted_arc_step;
            history.push_back(PointHistory{
                orbit.current_density_a_per_m2,
                point.cumulative_arclength,
                point.point_index});
            return true;
        };

        AutonomousOrbitBranchPoint first_point{};
        first_point.point_index = 0u;
        first_point.kind = AutonomousOrbitPointKind::first_fixed_current_anchor;
        first_point.accepted_arc_step = 0.0;
        first_point.cumulative_arclength = 0.0;
        first_point.current_direction = 0;
        first_point.attempt_count = 1u;
        if (!publish(first, first_point)) return result;

        AutonomousOrbitBranchPoint second_point{};
        second_point.point_index = 1u;
        second_point.kind = AutonomousOrbitPointKind::second_fixed_current_anchor;
        second_point.accepted_arc_step = anchor_distance;
        second_point.cumulative_arclength = anchor_distance;
        second_point.current_direction = direction_of(
            second.current_density_a_per_m2 - first.current_density_a_per_m2);
        second_point.attempt_count = 1u;
        if (!publish(second, second_point)) return result;

        double next_step = policy.initial_arc_step;
        for (std::size_t palc_step = 1u; palc_step <= policy.max_steps; ++palc_step) {
            if (branch_interrupted(resolved, callbacks)) {
                result.status = AutonomousOrbitBranchStatus::cancelled;
                result.last_solver_status = AutonomousOrbitStatus::cancelled;
                set_branch_message(result,
                    "2C continuation was cancelled between accepted PALC points");
                return result;
            }
            double trial_step = next_step;
            std::size_t retries_for_point = 0u;
            bool accepted = false;
            AutonomousOrbitResult candidate{};
            std::vector<double> accepted_state;
            std::array<char, 512> solver_error{};
            AutonomousOrbitStatus attempt_status =
                AutonomousOrbitStatus::nonlinear_solve_failed;

            while (trial_step >= policy.min_arc_step) {
                if (branch_interrupted(resolved, callbacks)) {
                    result.status = AutonomousOrbitBranchStatus::cancelled;
                    result.last_solver_status = AutonomousOrbitStatus::cancelled;
                    set_branch_message(result, "2C continuation was cancelled during a PALC retry");
                    return result;
                }
                std::vector<double> predictor(branch_state_count, 0.0);
                for (std::size_t i = 0u; i < branch_state_count; ++i) {
                    predictor[i] = current_state[i] + trial_step * tangent[i];
                }
                if (!all_finite(predictor.data(), predictor.size())) {
                    attempt_status = AutonomousOrbitStatus::nonlinear_solve_failed;
                    std::snprintf(solver_error.data(), solver_error.size(),
                        "2C PALC predictor is non-finite");
                } else {
                    try {
                        std::vector<double> anchor_coefficients(
                            current_state.begin(),
                            current_state.begin() + static_cast<std::ptrdiff_t>(coefficient_count));
                        const PalcPlane plane{
                            metric, current_state.data(), tangent.data(), trial_step};

                        std::unique_lock<std::mutex> process_lock(
                            fullmag::fem::runtime::petsc_slepc_process_mutex());
                        AutonomousWorkspace workspace(
                            resolved, first_seed_m_aos,
                            current_state[coefficient_count + 1u] * current_scale,
                            omega_scale, current_scale,
                            &anchor_coefficients, &anchor_coefficients, &plane,
                            callbacks.user_context, callbacks.cancel_requested);
                        std::vector<double> state = predictor;
                        if (!workspace.evaluate_harmonic_balance(
                                state.data(), workspace.snes_residual.data())) {
                            attempt_status = status_for_failure(workspace.failure);
                            std::snprintf(solver_error.data(), solver_error.size(),
                                "%s", workspace.failure_message.data());
                        } else {
                            SnesDiagnostics diagnostics{};
                            if (!run_snes_locked(
                                    workspace, state, projected_tolerance(resolved),
                                    &diagnostics, solver_error.data(), solver_error.size())) {
                                attempt_status = status_for_failure(workspace.failure);
                            } else if (!workspace.evaluate_harmonic_balance(
                                           state.data(), workspace.snes_residual.data())) {
                                attempt_status = status_for_failure(workspace.failure);
                                std::snprintf(solver_error.data(), solver_error.size(),
                                    "%s", workspace.failure_message.data());
                            } else {
                                const double omega =
                                    state[coefficient_count] * omega_scale;
                                const double current =
                                    state[coefficient_count + 1u] * current_scale;
                                const int anchor_sign = std::signbit(first_current_density_a_per_m2)
                                    ? -1 : 1;
                                if (!std::isfinite(omega) || omega <= 0.0 ||
                                    !std::isfinite(current) ||
                                    (anchor_sign < 0 && current >= 0.0) ||
                                    (anchor_sign > 0 && current <= 0.0)) {
                                    attempt_status = AutonomousOrbitStatus::residual_rejected;
                                    std::snprintf(solver_error.data(), solver_error.size(),
                                        "2C PALC corrector left the positive-frequency, signed-current branch");
                                } else {
                                    AutonomousOrbitResult trial_orbit{};
                                    if (!materialize_and_certify(
                                            workspace, std::vector<double>(
                                                state.begin(), state.begin() +
                                                    static_cast<std::ptrdiff_t>(coefficient_count)),
                                            omega, current, omega_scale, current_scale,
                                            workspace.projected_residual, &trial_orbit,
                                            solver_error.data(), solver_error.size())) {
                                        attempt_status = status_for_failure(workspace.failure);
                                    } else if (!trial_orbit.certified) {
                                        attempt_status = trial_orbit.projected_residual >
                                                projected_tolerance(resolved)
                                            ? AutonomousOrbitStatus::nonlinear_solve_failed
                                            : AutonomousOrbitStatus::residual_rejected;
                                    } else {
                                        candidate = std::move(trial_orbit);
                                        accepted_state = std::move(state);
                                        accepted = true;
                                        attempt_status = AutonomousOrbitStatus::success;
                                    }
                                }
                            }
                        }
                    } catch (const std::bad_alloc &) {
                        attempt_status = AutonomousOrbitStatus::nonlinear_solve_failed;
                        std::snprintf(solver_error.data(), solver_error.size(),
                            "allocation failed in 2C PALC corrector");
                    } catch (const std::exception &exception) {
                        attempt_status = AutonomousOrbitStatus::invalid_input;
                        std::snprintf(solver_error.data(), solver_error.size(), "%s", exception.what());
                    } catch (...) {
                        attempt_status = AutonomousOrbitStatus::nonlinear_solve_failed;
                        std::snprintf(solver_error.data(), solver_error.size(),
                            "unknown exception in 2C PALC corrector");
                    }
                }

                result.last_solver_status = attempt_status;
                if (accepted) break;
                if (attempt_status == AutonomousOrbitStatus::cancelled) {
                    result.status = AutonomousOrbitBranchStatus::cancelled;
                    result.last_solver_status = AutonomousOrbitStatus::cancelled;
                    set_branch_solver_message(result, attempt_status, solver_error.data());
                    return result;
                }
                if (attempt_status == AutonomousOrbitStatus::callback_failed) {
                    result.status = AutonomousOrbitBranchStatus::callback_failed;
                    set_branch_solver_message(result, attempt_status, solver_error.data());
                    return result;
                }
                if (attempt_status == AutonomousOrbitStatus::invalid_input) {
                    result.status = AutonomousOrbitBranchStatus::invalid_input;
                    set_branch_solver_message(result, attempt_status, solver_error.data());
                    return result;
                }
                if (trial_step <= policy.min_arc_step) break;
                const double reduced_step = std::max(
                    policy.min_arc_step, trial_step * 0.5);
                if (!(reduced_step < trial_step)) break;
                trial_step = reduced_step;
                ++retries_for_point;
                ++result.retry_count;
            }
            if (!accepted) {
                result.status = AutonomousOrbitBranchStatus::incomplete;
                result.last_solver_status = attempt_status;
                set_branch_solver_message(result, attempt_status,
                    solver_error[0] != '\0' ? solver_error.data()
                    : "2C PALC corrector failed at the minimum arc step");
                return result;
            }

            // Reject a reversed or degenerate step before exposing any data
            // to the persistence callback. A certified step has positive
            // projection onto the same secant used by the predictor.
            const double accepted_distance = metric.distance(
                accepted_state.data(), current_state.data());
            const long double direction = metric.increment_product(
                accepted_state.data(), current_state.data(), tangent.data());
            if (!std::isfinite(direction) || direction <= 0.0L ||
                !std::isfinite(accepted_distance) || accepted_distance <= 0.0) {
                result.status = AutonomousOrbitBranchStatus::incomplete;
                set_branch_message(result,
                    "2C PALC lost the positive orientation of its weighted secant");
                return result;
            }
            const double cumulative = result.cumulative_arclength + trial_step;
            if (!(cumulative > result.cumulative_arclength) || !std::isfinite(cumulative)) {
                result.status = AutonomousOrbitBranchStatus::incomplete;
                set_branch_message(result,
                    "2C PALC step cannot advance cumulative arclength in FP64");
                return result;
            }
            const double previous_current = history.back().current;
            AutonomousOrbitBranchPoint point{};
            point.point_index = result.accepted_point_count;
            point.accepted_palc_step = palc_step;
            point.kind = AutonomousOrbitPointKind::palc_corrector;
            point.accepted_arc_step = trial_step;
            point.cumulative_arclength = cumulative;
            point.current_direction = direction_of(
                candidate.current_density_a_per_m2 - previous_current);
            point.attempt_count = 1u + retries_for_point;
            point.retry_count = retries_for_point;

            if (history.size() >= 2u) {
                const PointHistory &left = history[history.size() - 2u];
                const PointHistory &middle = history.back();
                const std::int32_t left_direction = direction_of(middle.current - left.current);
                if (left_direction * point.current_direction < 0) {
                    AutonomousOrbitCurrentFoldBracket fold{};
                    fold.kind = left_direction > 0
                        ? AutonomousOrbitCurrentFoldKind::local_maximum
                        : AutonomousOrbitCurrentFoldKind::local_minimum;
                    fold.left_point_index = left.index;
                    fold.turning_point_index = middle.index;
                    fold.right_point_index = point.point_index;
                    fold.arclength_lower = left.arclength;
                    fold.arclength_upper = cumulative;
                    fold.current_lower_a_per_m2 = std::min({
                        left.current, middle.current, candidate.current_density_a_per_m2});
                    fold.current_upper_a_per_m2 = std::max({
                        left.current, middle.current, candidate.current_density_a_per_m2});
                    point.has_current_fold_bracket = true;
                    point.current_fold_bracket = fold;
                }
            }

            result.last_solver_status = AutonomousOrbitStatus::success;
            if (!publish(candidate, point)) return result;
            ++result.accepted_palc_step_count;
            if (point.has_current_fold_bracket) {
                result.current_fold_brackets.push_back(point.current_fold_bracket);
            }

            for (std::size_t i = 0u; i < branch_state_count; ++i) {
                tangent[i] = (accepted_state[i] - current_state[i]) / accepted_distance;
            }
            current_state = std::move(accepted_state);
            next_step = std::min(policy.max_arc_step, trial_step * 1.25);
            result.next_arc_step = next_step;
        }

        result.status = AutonomousOrbitBranchStatus::completed;
        set_branch_message(result,
            "2C PALC completed exactly the requested number of accepted correctors");
        return result;
    } catch (const std::bad_alloc &) {
        result.status = AutonomousOrbitBranchStatus::incomplete;
        set_branch_message(result,
            "allocation failed while continuing autonomous current branch");
        return result;
    } catch (const std::exception &exception) {
        result.status = AutonomousOrbitBranchStatus::incomplete;
        set_branch_message(result, exception.what());
        return result;
    } catch (...) {
        result.status = AutonomousOrbitBranchStatus::incomplete;
        set_branch_message(result,
            "unknown exception while continuing autonomous current branch");
        return result;
    }
}

} // namespace fullmag::fem::fd
