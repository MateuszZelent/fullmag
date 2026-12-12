#include "cpu/frequency_domain/nonlinear/driven_orbit.hpp"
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
#include <optional>
#include <stdexcept>
#include <utility>
#include <vector>

namespace fullmag::fem::fd {
namespace {

constexpr double kTwoPi = 6.283185307179586476925286766559;
constexpr double kSqrtTwo = 1.414213562373095048801688724210;
constexpr double kValidationPhaseOffset = 0.37;
// Use inexact Newton steps for the finite-difference Jacobian. Tightening
// the Krylov tolerance after a good step can reach the differencing noise
// on stiff FEM exchange before the separate HBM residual test passes.
constexpr double kKspRelativeTolerance = 1.0e-3;
// Small active meshes use a dense central Jacobian and LU solve. Keep the
// matrix-free path for larger Fourier systems, where quadratic storage and
// two residual evaluations per unknown are too costly.
constexpr std::size_t kDenseJacobianMaxUnknowns = 128u;
// A periodic exchange quotient can exhaust unpreconditioned matrix-free GMRES
// in the RF ramp on small cells. Give these cells the centered Jacobian up
// to 1.125 MiB in FP64. A 25-spin cell at K=3 needs 350 coefficients
// and one PALC frequency. Keep the same independent residual gates.
constexpr std::size_t kPeriodicDenseJacobianMaxUnknowns = 384u;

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

bool fingerprint_is_zero(const ConservativeOrbitPhysicsFingerprint &fingerprint) noexcept
{
    return std::all_of(fingerprint.begin(), fingerprint.end(),
                       [](std::uint8_t value) { return value == 0u; });
}

std::size_t vector_index(
    std::size_t phase, std::size_t spin, std::size_t component,
    std::size_t spin_count) noexcept
{
    return 3u * (phase * spin_count + spin) + component;
}

std::size_t q_index(
    std::size_t phase, std::size_t spin, std::size_t component,
    std::size_t spin_count) noexcept
{
    return 2u * (phase * spin_count + spin) + component;
}

std::size_t coefficient_index(
    std::size_t mode, std::size_t spin, std::size_t component,
    std::size_t spin_count) noexcept
{
    return 2u * (mode * spin_count + spin) + component;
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

void make_fourier_basis(
    const std::vector<double> &phases,
    std::size_t harmonics,
    std::vector<double> &basis,
    std::vector<double> &basis_derivative)
{
    const std::size_t mode_count = 2u * harmonics + 1u;
    basis.assign(phases.size() * mode_count, 0.0);
    basis_derivative.assign(phases.size() * mode_count, 0.0);
    for (std::size_t phase = 0u; phase < phases.size(); ++phase) {
        basis[phase * mode_count] = 1.0;
        for (std::size_t harmonic = 1u; harmonic <= harmonics; ++harmonic) {
            const double angle = static_cast<double>(harmonic) * phases[phase];
            const std::size_t cosine_mode = 2u * harmonic - 1u;
            const std::size_t sine_mode = 2u * harmonic;
            basis[phase * mode_count + cosine_mode] = kSqrtTwo * std::cos(angle);
            basis[phase * mode_count + sine_mode] = kSqrtTwo * std::sin(angle);
            basis_derivative[phase * mode_count + cosine_mode] =
                -kSqrtTwo * static_cast<double>(harmonic) * std::sin(angle);
            basis_derivative[phase * mode_count + sine_mode] =
                kSqrtTwo * static_cast<double>(harmonic) * std::cos(angle);
        }
    }
}

using orbit_chart::make_tangent_frames;

struct PalcPlane {
    const std::vector<double> *anchor_coefficients = nullptr;
    const std::vector<double> *tangent_coefficients = nullptr;
    double frequency_scale_rad_s = 0.0;
    double anchor_frequency_scaled = 0.0;
    double tangent_frequency_scaled = 0.0;
    double step = 0.0;
};

struct ResidualWorkspace {
    DrivenOrbitProblem problem;
    std::size_t mode_count = 0;
    std::size_t coefficient_count = 0;
    std::size_t state_count = 0;
    std::size_t phase_count = 0;
    std::size_t validation_count = 0;
    std::size_t output_count = 0;
    double fixed_frequency = 0.0;
    double drive_scale = 0.0;
    double frequency_scale = 0.0;
    const PalcPlane *palc = nullptr;
    double projected_residual = std::numeric_limits<double>::infinity();
    double palc_residual = std::numeric_limits<double>::infinity();
    EvaluationFailure failure = EvaluationFailure::none;
    std::array<char, 512> failure_message{};

    std::vector<double> phase_rad;
    std::vector<double> basis;
    std::vector<double> basis_derivative;
    std::vector<double> reference;
    std::vector<double> tangent_frames;
    std::vector<double> normalized_weights;
    std::vector<double> q;
    std::vector<double> q_derivative;
    std::vector<double> magnetization;
    std::vector<double> magnetization_derivative_q;
    std::vector<double> magnetization_phase_derivative;
    std::vector<double> effective_field;
    std::vector<double> projected_samples;
    std::vector<double> snes_state;
    std::vector<double> snes_residual;
    std::array<char, 512> field_error{};

    ResidualWorkspace(
        const DrivenOrbitProblem &input,
        double angular_frequency_rad_s,
        double scale,
        const std::vector<double> *initial_coefficients,
        const PalcPlane *plane)
        : problem(input),
          mode_count(2u * input.harmonics + 1u),
          phase_count(input.phase_samples),
          validation_count(input.validation_samples),
          output_count(input.output_phase_count),
          fixed_frequency(angular_frequency_rad_s),
          drive_scale(scale),
          frequency_scale(plane == nullptr
              ? angular_frequency_rad_s
              : plane->frequency_scale_rad_s),
          palc(plane),
          reference(input.reference_m_aos, input.reference_m_aos + 3u * input.spin_count)
    {
        std::size_t coefficient_count_checked = 0u;
        if (!checked_product(mode_count, input.spin_count, &coefficient_count_checked) ||
            !checked_product(coefficient_count_checked, 2u, &coefficient_count_checked)) {
            throw std::bad_alloc();
        }
        coefficient_count = coefficient_count_checked;
        state_count = coefficient_count + (palc == nullptr ? 0u : 1u);

        orbit_chart::normalize_reference(reference);
        make_uniform_phases(phase_rad, phase_count);
        make_fourier_basis(phase_rad, input.harmonics, basis, basis_derivative);
        if (!make_tangent_frames(reference.data(), input.spin_count, tangent_frames)) {
            throw std::invalid_argument("failed to construct tangent frames");
        }
        normalized_weights.resize(input.spin_count);
        double total_weight = 0.0;
        for (std::size_t spin = 0u; spin < input.spin_count; ++spin) {
            total_weight += input.spin_action_j_s[spin];
        }
        for (std::size_t spin = 0u; spin < input.spin_count; ++spin) {
            normalized_weights[spin] = input.spin_action_j_s[spin] / total_weight;
        }

        std::vector<double> coefficients;
        if (initial_coefficients != nullptr) {
            if (initial_coefficients->size() != coefficient_count) {
                throw std::invalid_argument("initial Fourier coefficient layout does not match the problem");
            }
            coefficients = *initial_coefficients;
        } else {
            coefficients.assign(coefficient_count, 0.0);
            std::vector<double> seed_phases;
            std::vector<double> seed_basis;
            std::vector<double> seed_basis_derivative;
            make_uniform_phases(seed_phases, input.seed_phase_count);
            make_fourier_basis(
                seed_phases, input.harmonics, seed_basis, seed_basis_derivative);
            std::vector<double> q_seed(input.seed_phase_count * input.spin_count * 2u, 0.0);
            for (std::size_t phase = 0u; phase < input.seed_phase_count; ++phase) {
                for (std::size_t spin = 0u; spin < input.spin_count; ++spin) {
                    const double *m = input.seed_m_aos + 3u *
                        (phase * input.spin_count + spin);
                    const double *m0 = reference.data() + 3u * spin;
                    orbit_chart::inverse_lambert(
                        m, m0, tangent_frames.data() + 6u * spin,
                        q_seed.data() + q_index(phase, spin, 0u, input.spin_count));
                }
            }
            for (std::size_t mode = 0u; mode < mode_count; ++mode) {
                for (std::size_t phase = 0u; phase < input.seed_phase_count; ++phase) {
                    const double weight = seed_basis[phase * mode_count + mode] /
                        static_cast<double>(input.seed_phase_count);
                    for (std::size_t spin = 0u; spin < input.spin_count; ++spin) {
                        for (std::size_t component = 0u; component < 2u; ++component) {
                            coefficients[coefficient_index(
                                mode, spin, component, input.spin_count)] += weight *
                                q_seed[q_index(phase, spin, component, input.spin_count)];
                        }
                    }
                }
            }
        }
        q.assign(phase_count * input.spin_count * 2u, 0.0);
        q_derivative.assign(q.size(), 0.0);
        magnetization.assign(phase_count * input.spin_count * 3u, 0.0);
        magnetization_derivative_q.assign(phase_count * input.spin_count * 6u, 0.0);
        magnetization_phase_derivative.assign(phase_count * input.spin_count * 3u, 0.0);
        effective_field.assign(magnetization.size(), 0.0);
        projected_samples.assign(phase_count * input.spin_count * 2u, 0.0);
        snes_state.assign(state_count, 0.0);
        snes_residual.assign(state_count, 0.0);
        field_error.fill('\0');
        initial_coefficients_storage = std::move(coefficients);
    }

    std::vector<double> initial_coefficients_storage;

    bool interrupted() noexcept
    {
        return problem.should_interrupt != nullptr &&
            problem.should_interrupt(problem.interrupt_user_context);
    }

    bool reconstruct(
        const double *coefficients,
        std::size_t sample_count,
        const std::vector<double> &sample_basis,
        const std::vector<double> &sample_basis_derivative,
        std::vector<double> &q_out,
        std::vector<double> &q_phase_derivative_out,
        std::vector<double> &m_out,
        std::vector<double> &dm_dq_out,
        std::vector<double> &dm_phase_out) const
    {
        const std::size_t spin_count = problem.spin_count;
        q_out.assign(sample_count * spin_count * 2u, 0.0);
        q_phase_derivative_out.assign(q_out.size(), 0.0);
        m_out.assign(sample_count * spin_count * 3u, 0.0);
        dm_dq_out.assign(sample_count * spin_count * 6u, 0.0);
        dm_phase_out.assign(sample_count * spin_count * 3u, 0.0);
        for (std::size_t phase = 0u; phase < sample_count; ++phase) {
            for (std::size_t mode = 0u; mode < mode_count; ++mode) {
                const double value = sample_basis[phase * mode_count + mode];
                const double derivative = sample_basis_derivative[phase * mode_count + mode];
                for (std::size_t spin = 0u; spin < spin_count; ++spin) {
                    for (std::size_t component = 0u; component < 2u; ++component) {
                        const double coefficient = coefficients[
                            coefficient_index(mode, spin, component, spin_count)];
                        const std::size_t qi = q_index(phase, spin, component, spin_count);
                        q_out[qi] += value * coefficient;
                        q_phase_derivative_out[qi] += derivative * coefficient;
                    }
                }
            }
        }
        if (!all_finite(q_out.data(), q_out.size()) ||
            !all_finite(q_phase_derivative_out.data(), q_phase_derivative_out.size())) {
            return false;
        }
        for (std::size_t phase = 0u; phase < sample_count; ++phase) {
            for (std::size_t spin = 0u; spin < spin_count; ++spin) {
                const std::size_t node = phase * spin_count + spin;
                const double q1 = q_out[2u * node];
                const double q2 = q_out[2u * node + 1u];
                const double dq1 = q_phase_derivative_out[2u * node];
                const double dq2 = q_phase_derivative_out[2u * node + 1u];
                const double norm_sq = q1 * q1 + q2 * q2;
                const double margin = 1.0 - norm_sq / 4.0;
                if (!std::isfinite(margin) || margin <= 0.0) {
                    return false;
                }
                const double scale = std::sqrt(margin);
                const double *m0 = reference.data() + 3u * spin;
                const double *frame = tangent_frames.data() + 6u * spin;
                double *m = m_out.data() + 3u * node;
                double *jacobian = dm_dq_out.data() + 6u * node;
                double *m_tau = dm_phase_out.data() + 3u * node;
                for (std::size_t component = 0u; component < 3u; ++component) {
                    const double transverse = frame[component] * q1 + frame[3u + component] * q2;
                    const double dm_dq1 = scale * frame[component] -
                        q1 * transverse / (4.0 * scale) - q1 * m0[component];
                    const double dm_dq2 = scale * frame[3u + component] -
                        q2 * transverse / (4.0 * scale) - q2 * m0[component];
                    jacobian[component] = dm_dq1;
                    jacobian[3u + component] = dm_dq2;
                    m[component] = scale * transverse + (1.0 - norm_sq / 2.0) * m0[component];
                    m_tau[component] = dm_dq1 * dq1 + dm_dq2 * dq2;
                }
            }
        }
        return all_finite(m_out.data(), m_out.size()) &&
            all_finite(dm_dq_out.data(), dm_dq_out.size()) &&
            all_finite(dm_phase_out.data(), dm_phase_out.size());
    }

    bool evaluate_samples(const double *state)
    {
        if (interrupted()) {
            failure = EvaluationFailure::cancelled;
            write_message(failure_message.data(), failure_message.size(), "driven orbit solve was interrupted");
            return false;
        }
        const double omega = palc == nullptr
            ? fixed_frequency
            : state[coefficient_count] * frequency_scale;
        if (!std::isfinite(omega) || omega <= 0.0) {
            failure = EvaluationFailure::nonfinite;
            write_message(failure_message.data(), failure_message.size(), "driven orbit frequency became non-positive or non-finite");
            return false;
        }
        if (!reconstruct(
                state, phase_count, basis, basis_derivative, q, q_derivative,
                magnetization, magnetization_derivative_q, magnetization_phase_derivative)) {
            failure = EvaluationFailure::chart;
            write_message(failure_message.data(), failure_message.size(), "Darboux chart reached its antipode or produced a non-finite orbit");
            return false;
        }
        std::fill(effective_field.begin(), effective_field.end(),
                  std::numeric_limits<double>::quiet_NaN());
        field_error.fill('\0');
        if (problem.field.evaluate_batch == nullptr ||
            !problem.field.evaluate_batch(
                problem.field.user_context, phase_count, problem.spin_count,
                phase_rad.data(), magnetization.data(), effective_field.data(),
                field_error.data(), field_error.size())) {
            failure = EvaluationFailure::callback;
            write_message(failure_message.data(), failure_message.size(),
                field_error[0] != '\0' ? field_error.data() : "effective-field callback failed");
            return false;
        }
        if (interrupted()) {
            failure = EvaluationFailure::cancelled;
            write_message(failure_message.data(), failure_message.size(), "driven orbit solve was interrupted after field evaluation");
            return false;
        }
        if (!all_finite(effective_field.data(), effective_field.size())) {
            failure = EvaluationFailure::nonfinite;
            write_message(failure_message.data(), failure_message.size(), "effective-field callback returned non-finite values");
            return false;
        }
        for (std::size_t phase = 0u; phase < phase_count; ++phase) {
            const double cosine = std::cos(phase_rad[phase]);
            const double sine = std::sin(phase_rad[phase]);
            for (std::size_t spin = 0u; spin < problem.spin_count; ++spin) {
                const std::size_t node = phase * problem.spin_count + spin;
                const std::size_t vector_offset = 3u * node;
                const std::size_t jacobian_offset = 6u * node;
                const double alpha = problem.alpha_by_spin[spin];
                const double *m = magnetization.data() + vector_offset;
                const double *m_tau = magnetization_phase_derivative.data() + vector_offset;
                const double *jacobian = magnetization_derivative_q.data() + jacobian_offset;
                double field[3] = {
                    effective_field[vector_offset] + drive_scale *
                        (problem.drive_cos_a_per_m_xyz[0] * cosine + problem.drive_sin_a_per_m_xyz[0] * sine),
                    effective_field[vector_offset + 1u] + drive_scale *
                        (problem.drive_cos_a_per_m_xyz[1] * cosine + problem.drive_sin_a_per_m_xyz[1] * sine),
                    effective_field[vector_offset + 2u] + drive_scale *
                        (problem.drive_cos_a_per_m_xyz[2] * cosine + problem.drive_sin_a_per_m_xyz[2] * sine),
                };
                const double cross_m_m_tau[3] = {
                    m[1] * m_tau[2] - m[2] * m_tau[1],
                    m[2] * m_tau[0] - m[0] * m_tau[2],
                    m[0] * m_tau[1] - m[1] * m_tau[0],
                };
                const double cross_m_h[3] = {
                    m[1] * field[2] - m[2] * field[1],
                    m[2] * field[0] - m[0] * field[2],
                    m[0] * field[1] - m[1] * field[0],
                };
                double gilbert[3]{};
                for (std::size_t component = 0u; component < 3u; ++component) {
                    gilbert[component] = omega * m_tau[component] -
                        alpha * omega * cross_m_m_tau[component] +
                        problem.gamma0_m_per_a_s * cross_m_h[component];
                }
                const double inverse_omega = 1.0 / omega;
                projected_samples[2u * node] = inverse_omega *
                    (jacobian[0] * gilbert[0] + jacobian[1] * gilbert[1] + jacobian[2] * gilbert[2]);
                projected_samples[2u * node + 1u] = inverse_omega *
                    (jacobian[3] * gilbert[0] + jacobian[4] * gilbert[1] + jacobian[5] * gilbert[2]);
            }
        }
        if (!all_finite(projected_samples.data(), projected_samples.size())) {
            failure = EvaluationFailure::nonfinite;
            write_message(failure_message.data(), failure_message.size(), "projected Gilbert residual contains non-finite values");
            return false;
        }
        return true;
    }

    void project_samples(double *residual) const
    {
        std::fill(residual, residual + coefficient_count, 0.0);
        const double inverse_phase_count = 1.0 / static_cast<double>(phase_count);
        for (std::size_t mode = 0u; mode < mode_count; ++mode) {
            for (std::size_t phase = 0u; phase < phase_count; ++phase) {
                const double weight = basis[phase * mode_count + mode] * inverse_phase_count;
                for (std::size_t spin = 0u; spin < problem.spin_count; ++spin) {
                    for (std::size_t component = 0u; component < 2u; ++component) {
                        residual[coefficient_index(mode, spin, component, problem.spin_count)] +=
                            weight * projected_samples[q_index(
                                phase, spin, component, problem.spin_count)];
                    }
                }
            }
        }
    }

    // The local rate derivative at the unperturbed orbit, in chart coordinates:
    // J^T (I - alpha [m]x) J. It multiplies the derivative of the Fourier basis.
    using RateBlock = std::array<double, 4>;
    std::vector<RateBlock> phase_rate_blocks() const
    {
        std::vector<RateBlock> blocks(phase_count * problem.spin_count);
        for (std::size_t node = 0u; node < blocks.size(); ++node) {
            const double alpha = problem.alpha_by_spin[node % problem.spin_count];
            const double *m = magnetization.data() + 3u * node;
            const double *jac = magnetization_derivative_q.data() + 6u * node;
            for (std::size_t c = 0u; c < 2u; ++c) {
                const double *d = jac + 3u * c;
                const double rate[] = {
                    d[0] - alpha * (m[1] * d[2] - m[2] * d[1]),
                    d[1] - alpha * (m[2] * d[0] - m[0] * d[2]),
                    d[2] - alpha * (m[0] * d[1] - m[1] * d[0]),
                };
                blocks[node][c] = orbit_chart::dot(jac, rate);
                blocks[node][2u + c] = orbit_chart::dot(jac + 3u, rate);
            }
        }
        return blocks;
    }

    // d_q contains the unprojected central difference for a shift of the
    // DC coefficient, which changes q but not q_tau. For phase-local fields
    // the same derivative applies to every harmonic, including all spatial
    // off-diagonal terms. Only the rate term acts on the source spin alone.
    void phase_local_column(
        const std::vector<double> &d_q,
        const std::vector<RateBlock> &rates,
        std::size_t direction, std::size_t mode)
    {
        const std::size_t spin = direction / 2u;
        const std::size_t component = direction % 2u;
        const std::size_t stride = 2u * problem.spin_count;
        for (std::size_t phase = 0u; phase < phase_count; ++phase) {
            const auto idx = phase * mode_count + mode;
            const auto offset = phase * stride;
            for (std::size_t row = 0u; row < stride; ++row) {
                projected_samples[offset + row] = basis[idx] * d_q[offset + row];
            }
            const auto &rate = rates[phase * problem.spin_count + spin];
            for (std::size_t j = 0u; j < 2u; ++j) {
                projected_samples[offset + 2u * spin + j] +=
                    basis_derivative[idx] * rate[2u * j + component];
            }
        }
        project_samples(snes_residual.data());
        if (palc != nullptr) {
            const auto column = mode * stride + direction;
            snes_residual[coefficient_count] = normalized_weights[spin] *
                (*palc->tangent_coefficients)[column];
        }
    }

    double palc_plane(const double *state, double frequency_delta_scaled) const noexcept
    {
        double plane = palc->tangent_frequency_scaled * frequency_delta_scaled - palc->step;
        for (std::size_t mode = 0u; mode < mode_count; ++mode) {
            for (std::size_t spin = 0u; spin < problem.spin_count; ++spin) {
                const double spin_weight = normalized_weights[spin];
                for (std::size_t component = 0u; component < 2u; ++component) {
                    const std::size_t index = coefficient_index(
                        mode, spin, component, problem.spin_count);
                    plane += spin_weight *
                        (*palc->tangent_coefficients)[index] *
                        (state[index] - (*palc->anchor_coefficients)[index]);
                }
            }
        }
        return plane;
    }

    bool evaluate_harmonic_balance(const double *state, double *residual)
    {
        if (!evaluate_samples(state)) return false;
        project_samples(residual);
        projected_residual = 0.0;
        for (std::size_t index = 0u; index < coefficient_count; ++index) {
            projected_residual = std::max(projected_residual, std::abs(residual[index]));
        }
        if (palc != nullptr) {
            residual[coefficient_count] = palc_plane(
                state, state[coefficient_count] - palc->anchor_frequency_scaled);
        }
        if (!all_finite(residual, state_count)) {
            failure = EvaluationFailure::nonfinite;
            write_message(failure_message.data(), failure_message.size(), "driven harmonic-balance residual contains non-finite values");
            return false;
        }
        return true;
    }
};

bool validate_problem(
    const DrivenOrbitProblem &problem,
    std::size_t *out_phase_samples,
    std::size_t *out_validation_samples,
    std::size_t *out_output_count,
    std::size_t *out_state_count,
    char *error,
    std::size_t error_capacity) noexcept
{
    if (out_phase_samples == nullptr || out_validation_samples == nullptr ||
        out_output_count == nullptr || out_state_count == nullptr ||
        problem.spin_count == 0u || problem.seed_phase_count == 0u ||
        problem.harmonics == 0u || problem.seed_m_aos == nullptr ||
        problem.reference_m_aos == nullptr || problem.spin_action_j_s == nullptr ||
        problem.alpha_by_spin == nullptr || problem.field.evaluate_batch == nullptr) {
        write_message(error, error_capacity,
            "driven orbit requires non-empty seed/reference/weight/alpha arrays and a field callback");
        return false;
    }
    if (problem.harmonics > (std::numeric_limits<std::size_t>::max() - 1u) / 8u) {
        write_message(error, error_capacity, "harmonic count overflows Fourier sample layout");
        return false;
    }
    const std::size_t mode_count = 2u * problem.harmonics + 1u;
    if (problem.seed_phase_count < mode_count) {
        write_message(error, error_capacity, "seed grid must contain at least 2K+1 phases");
        return false;
    }
    if (problem.max_iterations == 0u || problem.max_iterations > 200u ||
        !std::isfinite(problem.gamma0_m_per_a_s) || problem.gamma0_m_per_a_s <= 0.0 ||
        !std::isfinite(problem.newton_rtol) || problem.newton_rtol <= 0.0 ||
        problem.newton_rtol >= 1.0 || !std::isfinite(problem.llg_residual_rtol) ||
        problem.llg_residual_rtol <= 0.0 || problem.llg_residual_rtol >= 1.0) {
        write_message(error, error_capacity,
            "iteration limit, gamma, Newton tolerance, or full-LLG tolerance is invalid");
        return false;
    }
    if (fingerprint_is_zero(problem.physics_fingerprint)) {
        write_message(error, error_capacity,
            "driven orbit requires a nonzero fixed-physics SHA-256 fingerprint");
        return false;
    }
    if (!all_finite(problem.drive_cos_a_per_m_xyz.data(), 3u) ||
        !all_finite(problem.drive_sin_a_per_m_xyz.data(), 3u)) {
        write_message(error, error_capacity, "RF cosine and sine vectors must be finite");
        return false;
    }
    double drive_norm_sq = 0.0;
    for (std::size_t component = 0u; component < 3u; ++component) {
        drive_norm_sq += problem.drive_cos_a_per_m_xyz[component] *
                problem.drive_cos_a_per_m_xyz[component] +
            problem.drive_sin_a_per_m_xyz[component] *
                problem.drive_sin_a_per_m_xyz[component];
    }
    if (!std::isfinite(drive_norm_sq) || drive_norm_sq <= 0.0) {
        write_message(error, error_capacity, "2B RF drive must have a nonzero cos or sin component");
        return false;
    }

    std::size_t phase_samples = problem.phase_samples;
    if (phase_samples == 0u) {
        phase_samples = std::max<std::size_t>(8u * problem.harmonics + 1u, 64u);
    }
    if (phase_samples < 4u * problem.harmonics + 1u) {
        write_message(error, error_capacity,
            "AFT/HBM phase grid must contain at least 4K+1 points");
        return false;
    }
    if (phase_samples > (std::numeric_limits<std::size_t>::max() - 1u) / 2u) {
        write_message(error, error_capacity, "validation phase count overflows");
        return false;
    }
    const std::size_t minimum_validation = 2u * phase_samples + 1u;
    const std::size_t validation_samples = problem.validation_samples == 0u
        ? minimum_validation
        : problem.validation_samples;
    if (validation_samples < minimum_validation) {
        write_message(error, error_capacity,
            "independent dense full-LLG grid must contain at least 2M+1 points");
        return false;
    }
    std::size_t minimum_output = 0u;
    if (problem.harmonics > (std::numeric_limits<std::size_t>::max() - 1u) / 2u) {
        write_message(error, error_capacity, "output phase count overflows");
        return false;
    }
    minimum_output = 2u * problem.harmonics + 1u;
    const std::size_t output_count = problem.output_phase_count == 0u
        ? std::max<std::size_t>(64u, minimum_output)
        : problem.output_phase_count;
    if (output_count < minimum_output) {
        write_message(error, error_capacity,
            "output phase count must contain at least 2K+1 points");
        return false;
    }

    std::size_t seed_values = 0u;
    std::size_t reference_values = 0u;
    std::size_t coefficient_count = 0u;
    std::size_t state_count = 0u;
    std::size_t basis_values = 0u;
    std::size_t seed_basis_values = 0u;
    std::size_t validation_basis_values = 0u;
    std::size_t output_basis_values = 0u;
    std::size_t phase_field_values = 0u;
    std::size_t validation_field_values = 0u;
    std::size_t output_field_values = 0u;
    if (!checked_product(problem.seed_phase_count, problem.spin_count, &seed_values) ||
        !checked_product(seed_values, 3u, &seed_values) ||
        !checked_product(problem.spin_count, 3u, &reference_values) ||
        !checked_product(mode_count, problem.spin_count, &coefficient_count) ||
        !checked_product(coefficient_count, 2u, &coefficient_count) ||
        coefficient_count == std::numeric_limits<std::size_t>::max() ||
        !checked_product(phase_samples, mode_count, &basis_values) ||
        !checked_product(problem.seed_phase_count, mode_count, &seed_basis_values) ||
        !checked_product(validation_samples, mode_count, &validation_basis_values) ||
        !checked_product(output_count, mode_count, &output_basis_values) ||
        !checked_product(phase_samples, problem.spin_count, &phase_field_values) ||
        !checked_product(phase_field_values, 6u, &phase_field_values) ||
        !checked_product(validation_samples, problem.spin_count, &validation_field_values) ||
        !checked_product(validation_field_values, 6u, &validation_field_values) ||
        !checked_product(output_count, problem.spin_count, &output_field_values) ||
        !checked_product(output_field_values, 6u, &output_field_values)) {
        write_message(error, error_capacity, "driven orbit dimensions overflow size_t");
        return false;
    }
    (void)basis_values;
    (void)seed_basis_values;
    (void)validation_basis_values;
    (void)output_basis_values;
    (void)phase_field_values;
    (void)validation_field_values;
    (void)output_field_values;
    state_count = coefficient_count + 1u;
    if (state_count > static_cast<std::size_t>(std::numeric_limits<PetscInt>::max()) ||
        problem.max_iterations > static_cast<std::size_t>(std::numeric_limits<PetscInt>::max())) {
        write_message(error, error_capacity, "driven orbit dimensions exceed the PETSc integer range");
        return false;
    }
    if (!all_finite(problem.seed_m_aos, seed_values) ||
        !all_finite(problem.reference_m_aos, reference_values) ||
        !all_finite(problem.spin_action_j_s, problem.spin_count) ||
        !all_finite(problem.alpha_by_spin, problem.spin_count)) {
        write_message(error, error_capacity, "driven orbit inputs contain non-finite values");
        return false;
    }
    double total_weight = 0.0;
    bool any_damping = false;
    for (std::size_t spin = 0u; spin < problem.spin_count; ++spin) {
        const double *m0 = problem.reference_m_aos + 3u * spin;
        const double norm_sq = m0[0] * m0[0] + m0[1] * m0[1] + m0[2] * m0[2];
        if (std::abs(std::sqrt(norm_sq) - 1.0) > 1.0e-10 ||
            problem.spin_action_j_s[spin] <= 0.0 || problem.alpha_by_spin[spin] < 0.0) {
            write_message(error, error_capacity,
                "reference spins must be unit, spin weights positive, and alpha nonnegative");
            return false;
        }
        any_damping = any_damping || problem.alpha_by_spin[spin] > 0.0;
        total_weight += problem.spin_action_j_s[spin];
    }
    if (!any_damping) {
        write_message(error, error_capacity, "2B driven response requires positive Gilbert damping at an active spin");
        return false;
    }
    if (!std::isfinite(total_weight) || total_weight <= 0.0) {
        write_message(error, error_capacity, "sum of spin-action metric weights must be positive and finite");
        return false;
    }
    for (std::size_t index = 0u; index < seed_values; index += 3u) {
        const double norm_sq = problem.seed_m_aos[index] * problem.seed_m_aos[index] +
            problem.seed_m_aos[index + 1u] * problem.seed_m_aos[index + 1u] +
            problem.seed_m_aos[index + 2u] * problem.seed_m_aos[index + 2u];
        if (std::abs(std::sqrt(norm_sq) - 1.0) > 1.0e-10) {
            write_message(error, error_capacity, "seed magnetization must contain unit vectors");
            return false;
        }
    }
    for (std::size_t phase = 0u; phase < problem.seed_phase_count; ++phase) {
        for (std::size_t spin = 0u; spin < problem.spin_count; ++spin) {
            const double *m = problem.seed_m_aos + 3u *
                (phase * problem.spin_count + spin);
            const double *m0 = problem.reference_m_aos + 3u * spin;
            if (orbit_chart::reaches_antipode(m, m0)) {
                write_message(error, error_capacity,
                    "seed magnetization intersects the antipode of its Darboux chart");
                return false;
            }
        }
    }
    *out_phase_samples = phase_samples;
    *out_validation_samples = validation_samples;
    *out_output_count = output_count;
    *out_state_count = state_count;
    return true;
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

    ~PetscErrorHandlerScope() noexcept { (void)pop(); }

private:
    bool active_ = false;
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
    if (initialized == PETSC_FALSE && PetscInitializeNoArguments() != PETSC_SUCCESS) {
        fullmag::fem::runtime::mark_petsc_slepc_process_unsafe_locked();
        write_message(error, error_capacity, "PetscInitializeNoArguments failed");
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
        if (closed) {
            return true;
        }
        closed = true;
        PetscErrorCode first_error = PETSC_SUCCESS;
        if (snes != nullptr) {
            const PetscErrorCode error = SNESDestroy(&snes);
            if (error != PETSC_SUCCESS && first_error == PETSC_SUCCESS) first_error = error;
        }
        if (residual != nullptr) {
            const PetscErrorCode error = VecDestroy(&residual);
            if (error != PETSC_SUCCESS && first_error == PETSC_SUCCESS) first_error = error;
        }
        if (jacobian != nullptr) {
            const PetscErrorCode error = MatDestroy(&jacobian);
            if (error != PETSC_SUCCESS && first_error == PETSC_SUCCESS) first_error = error;
        }
        if (input != nullptr) {
            const PetscErrorCode error = VecDestroy(&input);
            if (error != PETSC_SUCCESS && first_error == PETSC_SUCCESS) first_error = error;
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
    ResidualWorkspace *workspace = nullptr;
};

PetscErrorCode snes_residual_callback(
    SNES, Vec input, Vec output, void *raw_context) noexcept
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
    try {
        for (std::size_t index = 0u; index < context->workspace->state_count; ++index) {
            context->workspace->snes_state[index] =
                static_cast<double>(PetscRealPart(input_values[index]));
        }
        if (!context->workspace->evaluate_harmonic_balance(
                context->workspace->snes_state.data(),
                context->workspace->snes_residual.data())) {
            error = PETSC_ERR_ARG_WRONGSTATE;
        } else {
            for (std::size_t index = 0u; index < context->workspace->state_count; ++index) {
                output_values[index] = static_cast<PetscScalar>(
                    context->workspace->snes_residual[index]);
            }
        }
    } catch (...) {
        context->workspace->failure = EvaluationFailure::nonfinite;
        write_message(context->workspace->failure_message.data(),
                      context->workspace->failure_message.size(),
                      "allocation or exception in driven orbit SNES residual callback");
        error = PETSC_ERR_ARG_WRONGSTATE;
    }
    const PetscErrorCode restore_output = VecRestoreArray(output, &output_values);
    const PetscErrorCode restore_input = VecRestoreArrayRead(input, &input_values);
    if (error == PETSC_SUCCESS) error = restore_output;
    if (error == PETSC_SUCCESS) error = restore_input;
    return error;
}

PetscErrorCode snes_central_difference_jacobian_callback(
    SNES, Vec input, Mat jacobian, Mat preconditioner, void *raw_context) noexcept
{
    auto *context = static_cast<SnesCallbackContext *>(raw_context);
    if (context == nullptr || context->workspace == nullptr || input == nullptr ||
        jacobian == nullptr || preconditioner == nullptr) {
        return PETSC_ERR_ARG_WRONGSTATE;
    }
    ResidualWorkspace &workspace = *context->workspace;
    const PetscInt count = static_cast<PetscInt>(workspace.state_count);
    const PetscScalar *input_values = nullptr;
    PetscErrorCode error = VecGetArrayRead(input, &input_values);
    if (error != PETSC_SUCCESS) return error;

    try {
        std::vector<PetscInt> rows(workspace.state_count);
        std::vector<PetscScalar> column(workspace.state_count);
        std::vector<double> base_state(workspace.state_count);
        std::vector<double> positive_residual(workspace.state_count);
        for (std::size_t index = 0u; index < workspace.state_count; ++index) {
            rows[index] = static_cast<PetscInt>(index);
            base_state[index] = static_cast<double>(PetscRealPart(input_values[index]));
        }
        // Bound each coefficient perturbation by the smallest distance
        // to the Darboux boundary for this spin on the projection grid.
        // This does not require another FEM field evaluation.
        const std::size_t spins = workspace.problem.spin_count;
        std::vector<double> step_limit(spins, std::numeric_limits<double>::infinity());
        if (!workspace.reconstruct(
                base_state.data(), workspace.phase_count, workspace.basis, workspace.basis_derivative,
                workspace.q, workspace.q_derivative, workspace.magnetization,
                workspace.magnetization_derivative_q, workspace.magnetization_phase_derivative)) {
            workspace.failure = EvaluationFailure::chart;
            write_message(workspace.failure_message.data(), workspace.failure_message.size(),
                          "dense Jacobian center leaves the Darboux chart");
            error = PETSC_ERR_ARG_WRONGSTATE;
        } else {
            for (std::size_t node = 0u; node < workspace.q.size() / 2u; ++node) {
                const double x = workspace.q[2u * node];
                const double y = workspace.q[2u * node + 1u];
                const double radius_sq = x * x + y * y;
                const double slack = (4.0 - radius_sq) / (2.0 + std::sqrt(radius_sq));
                // The normalized Fourier basis is bounded by sqrt(2).
                // Limit the relative change of the slack to 1/256.
                double &limit = step_limit[node % spins];
                limit = std::min(limit, slack / (256.0 * kSqrtTwo));
            }
        }
        const bool local = workspace.problem.field_is_phase_local;
        const auto rates = local && error == PETSC_SUCCESS
            ? workspace.phase_rate_blocks() : std::vector<ResidualWorkspace::RateBlock>{};
        const auto set_column = [&](std::size_t index, const std::vector<double> &values) -> PetscErrorCode {
            if (!all_finite(values.data(), values.size())) {
                workspace.failure = EvaluationFailure::nonfinite;
                write_message(workspace.failure_message.data(), workspace.failure_message.size(),
                              "non-finite driven orbit Jacobian column");
                return PETSC_ERR_ARG_WRONGSTATE;
            }
            for (std::size_t row = 0u; row < workspace.state_count; ++row) {
                column[row] = static_cast<PetscScalar>(values[row]);
            }
            const PetscInt petsc_column = static_cast<PetscInt>(index);
            PetscErrorCode status = MatSetValues(
                jacobian, count, rows.data(), 1, &petsc_column, column.data(), INSERT_VALUES);
            if (status == PETSC_SUCCESS && preconditioner != jacobian) {
                status = MatSetValues(preconditioner, count, rows.data(), 1, &petsc_column,
                                      column.data(), INSERT_VALUES);
            }
            return status;
        };
        // A nonlocal-in-phase callback can couple all Fourier inputs. Keep the
        // full column-wise differences in that case and for the PALC frequency.
        const std::size_t directions = local ? 2u * spins : workspace.coefficient_count;
        const std::size_t perturbations = directions + (workspace.palc != nullptr ? 1u : 0u);
        const double relative_step = std::cbrt(std::numeric_limits<double>::epsilon());
        for (std::size_t j = 0u; error == PETSC_SUCCESS && j < perturbations; ++j) {
            const bool grouped = local && j < directions;
            const auto column_index = j < directions ? j : workspace.coefficient_count;
            if (workspace.interrupted()) {
                workspace.failure = EvaluationFailure::cancelled;
                write_message(workspace.failure_message.data(),
                              workspace.failure_message.size(),
                              "driven orbit solve was interrupted during dense Jacobian assembly");
                error = PETSC_ERR_ARG_WRONGSTATE;
                break;
            }
            const double center = base_state[column_index];
            const double limit = column_index < workspace.coefficient_count
                ? step_limit[(column_index / 2u) % spins] : 0.25 * center;
            const double step = std::min(relative_step * std::max(1.0, std::abs(center)), limit);
            const double upper = center + step;
            const double lower = center - step;
            if (!(lower < center && center < upper) || !std::isfinite(upper)) {
                workspace.failure = EvaluationFailure::chart;
                write_message(workspace.failure_message.data(), workspace.failure_message.size(),
                              "no representable central difference within the driven orbit chart");
                error = PETSC_ERR_ARG_WRONGSTATE;
                break;
            }
            workspace.snes_state = base_state;
            const auto evaluate_at = [&](double value) {
                workspace.snes_state[column_index] = value;
                if (grouped) return workspace.evaluate_samples(workspace.snes_state.data());
                return workspace.evaluate_harmonic_balance(
                    workspace.snes_state.data(), workspace.snes_residual.data());
            };
            const auto &values = grouped ? workspace.projected_samples : workspace.snes_residual;
            if (!evaluate_at(upper)) {
                error = PETSC_ERR_ARG_WRONGSTATE;
                break;
            }
            positive_residual = values;
            if (!evaluate_at(lower)) {
                error = PETSC_ERR_ARG_WRONGSTATE;
                break;
            }
            for (std::size_t row = 0u; row < values.size(); ++row) {
                positive_residual[row] = (positive_residual[row] - values[row]) / (upper - lower);
            }
            if (!grouped) {
                error = set_column(column_index, positive_residual);
                continue;
            }
            for (std::size_t mode = 0u; mode < workspace.mode_count && error == PETSC_SUCCESS; ++mode) {
                workspace.phase_local_column(positive_residual, rates, j, mode);
                error = set_column(mode * directions + j, workspace.snes_residual);
            }
        }
        if (error == PETSC_SUCCESS) {
            error = MatAssemblyBegin(jacobian, MAT_FINAL_ASSEMBLY);
        }
        if (error == PETSC_SUCCESS) {
            error = MatAssemblyEnd(jacobian, MAT_FINAL_ASSEMBLY);
        }
        if (error == PETSC_SUCCESS && preconditioner != jacobian) {
            error = MatAssemblyBegin(preconditioner, MAT_FINAL_ASSEMBLY);
            if (error == PETSC_SUCCESS) {
                error = MatAssemblyEnd(preconditioner, MAT_FINAL_ASSEMBLY);
            }
        }
    } catch (...) {
        workspace.failure = EvaluationFailure::nonfinite;
        write_message(workspace.failure_message.data(),
                      workspace.failure_message.size(),
                      "allocation or exception during dense central-difference Jacobian assembly");
        error = PETSC_ERR_ARG_WRONGSTATE;
    }

    const PetscErrorCode restore_error = VecRestoreArrayRead(input, &input_values);
    if (error == PETSC_SUCCESS) error = restore_error;
    return error;
}

struct SnesDiagnostics {
    SNESConvergedReason reason = SNES_CONVERGED_ITERATING;
    KSPConvergedReason linear_reason = KSP_CONVERGED_ITERATING;
    PetscInt iterations = 0;
    bool used_dense_central_jacobian = false;
    double jacobian_difference_step = 0.0;
};

bool run_snes(
    ResidualWorkspace &workspace,
    std::vector<double> &state,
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
        PetscScalar *values = nullptr;
        error = VecGetArray(resources.input, &values);
        if (error == PETSC_SUCCESS) {
            for (std::size_t index = 0u; index < workspace.state_count; ++index) {
                values[index] = static_cast<PetscScalar>(state[index]);
            }
            error = VecRestoreArray(resources.input, &values);
        }
    }
    if (error == PETSC_SUCCESS) {
        error = SNESSetType(resources.snes, SNESNEWTONLS);
    }
    if (error == PETSC_SUCCESS) {
        error = SNESSetFunction(
            resources.snes, resources.residual,
            snes_residual_callback, &callback_context);
    }
    const std::size_t dense_jacobian_limit = workspace.problem.periodic_cell
        ? kPeriodicDenseJacobianMaxUnknowns : kDenseJacobianMaxUnknowns;
    diagnostics.used_dense_central_jacobian = workspace.state_count <= dense_jacobian_limit;
    if (diagnostics.used_dense_central_jacobian) {
        diagnostics.jacobian_difference_step =
            std::cbrt(std::numeric_limits<double>::epsilon());
    }
    if (error == PETSC_SUCCESS && diagnostics.used_dense_central_jacobian) {
        error = MatCreateSeqDense(
            PETSC_COMM_SELF,
            static_cast<PetscInt>(workspace.state_count),
            static_cast<PetscInt>(workspace.state_count),
            nullptr, &resources.jacobian);
        if (error == PETSC_SUCCESS) {
            error = SNESSetJacobian(
                resources.snes, resources.jacobian, resources.jacobian,
                snes_central_difference_jacobian_callback, &callback_context);
        }
    } else if (error == PETSC_SUCCESS) {
        error = SNESSetUseMatrixFree(resources.snes, PETSC_FALSE, PETSC_TRUE);
    }
    if (error == PETSC_SUCCESS) {
        error = SNESSetTolerances(
            resources.snes,
            0.0,
            workspace.problem.newton_rtol,
            1.0e-12,
            static_cast<PetscInt>(workspace.problem.max_iterations),
            PETSC_DEFAULT);
    }
    KSP ksp = nullptr;
    PC pc = nullptr;
    if (error == PETSC_SUCCESS) error = SNESGetKSP(resources.snes, &ksp);
    if (error == PETSC_SUCCESS) {
        error = KSPSetType(ksp,
            diagnostics.used_dense_central_jacobian ? KSPPREONLY : KSPGMRES);
    }
    if (error == PETSC_SUCCESS) error = KSPGetPC(ksp, &pc);
    if (error == PETSC_SUCCESS) {
        error = PCSetType(pc,
            diagnostics.used_dense_central_jacobian ? PCLU : PCNONE);
    }
    if (error == PETSC_SUCCESS) {
        error = KSPSetTolerances(
            ksp, kKspRelativeTolerance,
            PETSC_DEFAULT, PETSC_DEFAULT, PETSC_DEFAULT);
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
        const PetscScalar *values = nullptr;
        error = VecGetArrayRead(resources.input, &values);
        if (error == PETSC_SUCCESS) {
            for (std::size_t index = 0u; index < workspace.state_count; ++index) {
                state[index] = static_cast<double>(PetscRealPart(values[index]));
            }
            error = VecRestoreArrayRead(resources.input, &values);
        }
    }
    if (!resources.close()) {
        write_message(error_message, error_capacity,
            "PETSc SNES cleanup failed; PETSc/SLEPc process is quarantined");
        return false;
    }
    if (error != PETSC_SUCCESS) {
        if (workspace.failure != EvaluationFailure::none) {
            write_message(error_message, error_capacity, workspace.failure_message.data());
        } else {
            char message[128]{};
            std::snprintf(message, sizeof(message),
                "PETSc driven-orbit SNES failed with error %d (%s Jacobian)",
                static_cast<int>(error),
                diagnostics.used_dense_central_jacobian
                    ? "dense central-difference" : "matrix-free");
            write_message(error_message, error_capacity, message);
        }
        return false;
    }
    return true;
}

DrivenOrbitStatus status_for_failure(EvaluationFailure failure) noexcept
{
    switch (failure) {
    case EvaluationFailure::cancelled: return DrivenOrbitStatus::cancelled;
    case EvaluationFailure::callback: return DrivenOrbitStatus::callback_failed;
    case EvaluationFailure::none: return DrivenOrbitStatus::nonlinear_solve_failed;
    case EvaluationFailure::chart:
    case EvaluationFailure::nonfinite:
    case EvaluationFailure::petsc: return DrivenOrbitStatus::nonlinear_solve_failed;
    }
    return DrivenOrbitStatus::nonlinear_solve_failed;
}

bool poll_interruption(const DrivenOrbitProblem &problem) noexcept
{
    return problem.should_interrupt != nullptr &&
        problem.should_interrupt(problem.interrupt_user_context);
}

bool certify_dense_full_gilbert(
    ResidualWorkspace &workspace,
    const double *coefficients,
    double omega,
    double drive_scale,
    double *out_relative_residual,
    char *error,
    std::size_t error_capacity)
{
    std::vector<double> phases;
    make_uniform_phases(phases, workspace.validation_count, kValidationPhaseOffset);
    std::vector<double> basis;
    std::vector<double> basis_derivative;
    make_fourier_basis(phases, workspace.problem.harmonics, basis, basis_derivative);
    std::vector<double> q;
    std::vector<double> q_derivative;
    std::vector<double> m;
    std::vector<double> dm_dq;
    std::vector<double> dm_tau;
    if (!workspace.reconstruct(
            coefficients, workspace.validation_count, basis, basis_derivative,
            q, q_derivative, m, dm_dq, dm_tau)) {
        write_message(error, error_capacity, "dense validation leaves the fixed Darboux chart");
        workspace.failure = EvaluationFailure::chart;
        return false;
    }
    std::vector<double> field(m.size(), std::numeric_limits<double>::quiet_NaN());
    std::array<char, 512> field_error{};
    if (poll_interruption(workspace.problem)) {
        write_message(error, error_capacity, "driven orbit validation was interrupted");
        workspace.failure = EvaluationFailure::cancelled;
        return false;
    }
    if (!workspace.problem.field.evaluate_batch(
            workspace.problem.field.user_context,
            workspace.validation_count, workspace.problem.spin_count,
            phases.data(), m.data(), field.data(), field_error.data(), field_error.size())) {
        write_message(error, error_capacity,
            field_error[0] != '\0' ? field_error.data() : "effective-field callback failed on dense validation grid");
        workspace.failure = EvaluationFailure::callback;
        return false;
    }
    if (poll_interruption(workspace.problem)) {
        write_message(error, error_capacity, "driven orbit validation was interrupted after field evaluation");
        workspace.failure = EvaluationFailure::cancelled;
        return false;
    }
    if (!all_finite(field.data(), field.size())) {
        write_message(error, error_capacity, "effective field is non-finite on the dense validation grid");
        workspace.failure = EvaluationFailure::nonfinite;
        return false;
    }
    ScaledEuclideanNorm residual_norm{};
    ScaledEuclideanNorm precession_norm{};
    ScaledEuclideanNorm damping_norm{};
    ScaledEuclideanNorm torque_norm{};
    ScaledEuclideanNorm roundoff_norm{};
    ScaledEuclideanNorm static_field_norm{};
    ScaledEuclideanNorm static_phase_speed_norm{};
    const double epsilon = std::numeric_limits<double>::epsilon();
    for (std::size_t phase = 0u; phase < workspace.validation_count; ++phase) {
        const double cosine = std::cos(phases[phase]);
        const double sine = std::sin(phases[phase]);
        for (std::size_t spin = 0u; spin < workspace.problem.spin_count; ++spin) {
            const std::size_t node = phase * workspace.problem.spin_count + spin;
            const std::size_t offset = 3u * node;
            const double applied[3] = {
                field[offset] + drive_scale *
                    (workspace.problem.drive_cos_a_per_m_xyz[0] * cosine +
                     workspace.problem.drive_sin_a_per_m_xyz[0] * sine),
                field[offset + 1u] + drive_scale *
                    (workspace.problem.drive_cos_a_per_m_xyz[1] * cosine +
                     workspace.problem.drive_sin_a_per_m_xyz[1] * sine),
                field[offset + 2u] + drive_scale *
                    (workspace.problem.drive_cos_a_per_m_xyz[2] * cosine +
                     workspace.problem.drive_sin_a_per_m_xyz[2] * sine),
            };
            const double *mag = m.data() + offset;
            const double *derivative = dm_tau.data() + offset;
            const double cross_m_derivative[3] = {
                mag[1] * derivative[2] - mag[2] * derivative[1],
                mag[2] * derivative[0] - mag[0] * derivative[2],
                mag[0] * derivative[1] - mag[1] * derivative[0],
            };
            const double cross_m_field[3] = {
                mag[1] * applied[2] - mag[2] * applied[1],
                mag[2] * applied[0] - mag[0] * applied[2],
                mag[0] * applied[1] - mag[1] * applied[0],
            };
            double residual_component[3]{};
            double precession_component[3]{};
            double damping_component[3]{};
            double torque_component[3]{};
            double roundoff_component[3]{};
            for (std::size_t component = 0u; component < 3u; ++component) {
                precession_component[component] = omega * derivative[component];
                damping_component[component] = workspace.problem.alpha_by_spin[spin] *
                    omega * cross_m_derivative[component];
                torque_component[component] =
                    workspace.problem.gamma0_m_per_a_s * cross_m_field[component];
                residual_component[component] = precession_component[component] -
                    damping_component[component] + torque_component[component];

                const std::size_t first = (component + 1u) % 3u;
                const std::size_t second = (component + 2u) % 3u;
                const double cross_product_error = 4.0 * epsilon *
                    workspace.problem.gamma0_m_per_a_s *
                    (std::abs(mag[first] * applied[second]) +
                     std::abs(mag[second] * applied[first]));
                const double sum_error = 4.0 * epsilon *
                    (std::abs(precession_component[component]) +
                     std::abs(damping_component[component]) +
                     std::abs(torque_component[component]));
                roundoff_component[component] = cross_product_error + sum_error;
                if (!std::isfinite(residual_component[component]) ||
                    !std::isfinite(precession_component[component]) ||
                    !std::isfinite(damping_component[component]) ||
                    !std::isfinite(torque_component[component]) ||
                    !std::isfinite(roundoff_component[component])) {
                    write_message(error, error_capacity,
                        "dense Gilbert residual or its FP64 error bound is non-finite");
                    workspace.failure = EvaluationFailure::nonfinite;
                    return false;
                }
            }
            const double weight = std::sqrt(
                workspace.normalized_weights[spin] /
                static_cast<double>(workspace.validation_count));
            for (std::size_t component = 0u; component < 3u; ++component) {
                residual_norm.add(weight * residual_component[component]);
                precession_norm.add(weight * precession_component[component]);
                damping_norm.add(weight * damping_component[component]);
                torque_norm.add(weight * torque_component[component]);
                roundoff_norm.add(weight * roundoff_component[component]);
                if (drive_scale == 0.0) {
                    static_field_norm.add(weight * applied[component]);
                    static_phase_speed_norm.add(weight * derivative[component]);
                }
            }
        }
    }
    const double denominator = std::hypot(
        precession_norm.value(),
        std::hypot(damping_norm.value(), torque_norm.value()));
    const double numerator = residual_norm.value();
    const double roundoff_bound = roundoff_norm.value();
    if (!std::isfinite(denominator) || !std::isfinite(numerator) ||
        !std::isfinite(roundoff_bound)) {
        write_message(error, error_capacity,
            "dense full-vector Gilbert residual norm is non-finite");
        workspace.failure = EvaluationFailure::nonfinite;
        return false;
    }
    if (drive_scale == 0.0) {
        // Only the unpublished, zero-RF ramp seed is an equilibrium. At
        // rest the dynamic ratio is |m x H| / |m x H| for any nonzero
        // roundoff in the field solve. Scale by gamma |H| here and require
        // the rates themselves to vanish, even if they cancel in the LLG.
        const double scale = workspace.problem.gamma0_m_per_a_s * static_field_norm.value();
        const double phase_speed = static_phase_speed_norm.value();
        if (!std::isfinite(scale) || !std::isfinite(phase_speed)) {
            write_message(error, error_capacity, "static Gilbert field or phase speed is non-finite");
            workspace.failure = EvaluationFailure::nonfinite;
            return false;
        }
        const double defect = std::max(numerator, denominator);
        const double relative = scale > 0.0 ? defect / scale :
            (defect == 0.0 ? 0.0 : std::numeric_limits<double>::max());
        *out_relative_residual = std::isfinite(relative)
            ? std::max(relative, phase_speed) : std::numeric_limits<double>::max();
        return true;
    }
    if (denominator <= roundoff_bound && numerator <= roundoff_bound) {
        // A torque-free orbit can have no natural rate scale. Treat only a
        // residual entirely covered by the FP64 arithmetic bound as exact.
        *out_relative_residual = 0.0;
        return true;
    }
    if (denominator == 0.0) {
        *out_relative_residual = std::numeric_limits<double>::max();
        return true;
    }
    const double relative_residual = numerator / denominator;
    *out_relative_residual = std::isfinite(relative_residual)
        ? relative_residual : std::numeric_limits<double>::max();
    return true;
}

bool materialize_result(
    ResidualWorkspace &workspace,
    const std::vector<double> &coefficients,
    double omega,
    double drive_scale,
    double frequency_scale,
    DrivenOrbitResult *out,
    char *error,
    std::size_t error_capacity,
    std::optional<double> certified_seed_residual = std::nullopt)
{
    if (coefficients.size() != workspace.coefficient_count) {
        write_message(error, error_capacity, "solved Fourier coefficient layout is invalid");
        return false;
    }
    std::vector<double> phases;
    make_uniform_phases(phases, workspace.output_count);
    std::vector<double> basis;
    std::vector<double> basis_derivative;
    make_fourier_basis(phases, workspace.problem.harmonics, basis, basis_derivative);
    std::vector<double> q;
    std::vector<double> q_derivative;
    std::vector<double> m;
    std::vector<double> dm_dq;
    std::vector<double> dm_tau;
    if (!workspace.reconstruct(
            coefficients.data(), workspace.output_count, basis, basis_derivative,
            q, q_derivative, m, dm_dq, dm_tau)) {
        write_message(error, error_capacity, "requested output samples leave the fixed Darboux chart");
        return false;
    }
    out->spin_count = workspace.problem.spin_count;
    out->seed_phase_count = workspace.problem.seed_phase_count;
    out->angular_frequency_rad_s = omega;
    out->frequency_scale_rad_s = frequency_scale;
    out->drive_scale = drive_scale;
    out->physics_fingerprint = workspace.problem.physics_fingerprint;
    out->harmonics = workspace.problem.harmonics;
    out->phase_samples = workspace.phase_count;
    out->validation_samples = workspace.validation_count;
    out->output_phase_count = workspace.output_count;
    out->q_coefficients_aos = coefficients;
    out->sampled_m_aos = std::move(m);
    out->reference_m_aos = workspace.reference;
    out->tangent_frame_xyz = workspace.tangent_frames;
    if (certified_seed_residual) {
        // Both independent checks already ran on these exact, unchanged
        // fixed-frequency coefficients before entering the corrector.
        out->relative_gilbert_residual = *certified_seed_residual;
    } else {
        std::copy(coefficients.begin(), coefficients.end(), workspace.snes_state.begin());
        if (workspace.palc != nullptr) {
            workspace.snes_state[workspace.coefficient_count] = omega / frequency_scale;
        }
        if (!workspace.evaluate_harmonic_balance(
                workspace.snes_state.data(), workspace.snes_residual.data())) {
            write_message(error, error_capacity, workspace.failure_message.data());
            return false;
        }
        if (!certify_dense_full_gilbert(
                workspace, coefficients.data(), omega, drive_scale,
                &out->relative_gilbert_residual, error, error_capacity)) {
            return false;
        }
    }
    if (workspace.palc != nullptr) {
        // Use the physical frequency that will be published, not the
        // rounded scaled predictor. A duplicate point has unit step error.
        const double frequency_delta = (omega - workspace.fixed_frequency) / frequency_scale;
        workspace.palc_residual = std::abs(workspace.palc_plane(
            coefficients.data(), frequency_delta)) / std::min(1.0, workspace.palc->step);
    }
    out->projected_residual = workspace.projected_residual;
    out->certified = out->projected_residual <= workspace.problem.newton_rtol &&
        (workspace.palc == nullptr || workspace.palc_residual <= workspace.problem.newton_rtol) &&
        out->relative_gilbert_residual <= workspace.problem.llg_residual_rtol;
    return true;
}

bool resolve_problem(
    const DrivenOrbitProblem &input,
    DrivenOrbitProblem *resolved,
    std::size_t *state_count,
    char *error,
    std::size_t error_capacity) noexcept
{
    if (resolved == nullptr) {
        write_message(error, error_capacity, "driven orbit resolved problem pointer is null");
        return false;
    }
    *resolved = input;
    std::size_t phase_samples = 0u;
    std::size_t validation_samples = 0u;
    std::size_t output_count = 0u;
    if (!validate_problem(
            input, &phase_samples, &validation_samples, &output_count,
            state_count, error, error_capacity)) {
        return false;
    }
    resolved->phase_samples = phase_samples;
    resolved->validation_samples = validation_samples;
    resolved->output_phase_count = output_count;
    return true;
}

DrivenOrbitStatus solve_fixed_frequency_impl(
    const DrivenOrbitProblem &problem,
    double angular_frequency_rad_s,
    double drive_scale,
    DrivenOrbitResult *out_result,
    char *error_message,
    std::size_t error_capacity) noexcept
{
    if (out_result == nullptr) {
        write_message(error_message, error_capacity, "driven orbit result pointer is null");
        return DrivenOrbitStatus::invalid_input;
    }
    *out_result = DrivenOrbitResult{};
    if (error_message != nullptr && error_capacity != 0u) error_message[0] = '\0';
    if (!std::isfinite(angular_frequency_rad_s) || angular_frequency_rad_s <= 0.0 ||
        !std::isfinite(drive_scale) || drive_scale < 0.0 || drive_scale > 1.0) {
        write_message(error_message, error_capacity,
            "fixed frequency must be positive and drive scale must be in [0,1]");
        return DrivenOrbitStatus::invalid_input;
    }
    DrivenOrbitProblem resolved{};
    std::size_t expected_state_count = 0u;
    if (!resolve_problem(
            problem, &resolved, &expected_state_count,
            error_message, error_capacity)) {
        return DrivenOrbitStatus::invalid_input;
    }
    (void)expected_state_count;
    if (poll_interruption(resolved)) {
        write_message(error_message, error_capacity, "driven orbit solve was interrupted before SNES initialization");
        return DrivenOrbitStatus::cancelled;
    }
#if defined(PETSC_USE_COMPLEX)
    write_message(error_message, error_capacity,
        "driven orbit SNES requires a real-scalar PETSc build");
    return DrivenOrbitStatus::nonlinear_solve_failed;
#else
    try {
        std::unique_lock<std::mutex> process_lock(
            fullmag::fem::runtime::petsc_slepc_process_mutex());
        if (!initialize_petsc_locked(error_message, error_capacity)) {
            return DrivenOrbitStatus::nonlinear_solve_failed;
        }
        PetscErrorHandlerScope error_handler{};
        if (!error_handler.push()) {
            write_message(error_message, error_capacity, "PetscPushErrorHandler failed");
            return DrivenOrbitStatus::nonlinear_solve_failed;
        }
        ResidualWorkspace workspace(resolved, angular_frequency_rad_s,
                                    drive_scale, nullptr, nullptr);
        std::vector<double> state = workspace.initial_coefficients_storage;
        SnesDiagnostics diagnostics{};
        std::vector<double> initial_residual(workspace.state_count, 0.0);
        if (!workspace.evaluate_harmonic_balance(
                state.data(), initial_residual.data())) {
            write_message(error_message, error_capacity,
                          workspace.failure_message.data());
            const DrivenOrbitStatus status = status_for_failure(workspace.failure);
            (void)error_handler.pop();
            return status;
        }
        std::optional<double> certified_seed_residual;
        if (workspace.projected_residual <= resolved.newton_rtol) {
            double initial_llg_residual = std::numeric_limits<double>::infinity();
            if (!certify_dense_full_gilbert(
                    workspace, state.data(), angular_frequency_rad_s, drive_scale,
                    &initial_llg_residual, error_message, error_capacity)) {
                const DrivenOrbitStatus status = status_for_failure(workspace.failure);
                (void)error_handler.pop();
                return status;
            }
            if (initial_llg_residual <= resolved.llg_residual_rtol) {
                certified_seed_residual = initial_llg_residual;
            }
        }
        if (!certified_seed_residual &&
            !run_snes(workspace, state, diagnostics, error_message, error_capacity)) {
            const DrivenOrbitStatus status = status_for_failure(workspace.failure);
            (void)error_handler.pop();
            return status;
        }
        if (!materialize_result(
                workspace, state, angular_frequency_rad_s, drive_scale,
                angular_frequency_rad_s, out_result, error_message, error_capacity,
                certified_seed_residual)) {
            const DrivenOrbitStatus status = status_for_failure(workspace.failure);
            (void)error_handler.pop();
            return status;
        }
        if (!error_handler.pop()) {
            write_message(error_message, error_capacity,
                "PETSc error-handler cleanup failed; process is quarantined");
            return DrivenOrbitStatus::nonlinear_solve_failed;
        }
        if (out_result->projected_residual > resolved.newton_rtol) {
            if (error_message != nullptr && error_capacity != 0u) {
                if (diagnostics.used_dense_central_jacobian) {
                    std::snprintf(error_message, error_capacity,
                        "projected driven HBM residual %.6e exceeds Newton tolerance %.6e; "
                        "omega=%.9e rad/s drive_scale=%.6e Jacobian=dense-central-FD/LU "
                        "relative_step=%.3e SNES_reason=%d SNES_iterations=%d KSP_reason=%d",
                        out_result->projected_residual, resolved.newton_rtol,
                        angular_frequency_rad_s, drive_scale,
                        diagnostics.jacobian_difference_step,
                        static_cast<int>(diagnostics.reason),
                        static_cast<int>(diagnostics.iterations),
                        static_cast<int>(diagnostics.linear_reason));
                } else {
                    std::snprintf(error_message, error_capacity,
                        "projected driven HBM residual %.6e exceeds Newton tolerance %.6e; "
                        "omega=%.9e rad/s drive_scale=%.6e Jacobian=matrix-free/GMRES "
                        "KSP_rtol=%.1e SNES_reason=%d SNES_iterations=%d KSP_reason=%d",
                        out_result->projected_residual, resolved.newton_rtol,
                        angular_frequency_rad_s, drive_scale,
                        kKspRelativeTolerance,
                        static_cast<int>(diagnostics.reason),
                        static_cast<int>(diagnostics.iterations),
                        static_cast<int>(diagnostics.linear_reason));
                }
            }
            return DrivenOrbitStatus::nonlinear_solve_failed;
        }
        if (out_result->relative_gilbert_residual > resolved.llg_residual_rtol) {
            write_tolerance_message(error_message, error_capacity,
                "independent full-vector Gilbert residual %.6e exceeds tolerance %.6e",
                out_result->relative_gilbert_residual, resolved.llg_residual_rtol);
            return DrivenOrbitStatus::residual_rejected;
        }
        return DrivenOrbitStatus::success;
    } catch (const std::bad_alloc &) {
        write_message(error_message, error_capacity, "allocation failed while solving driven orbit");
        return DrivenOrbitStatus::nonlinear_solve_failed;
    } catch (const std::exception &exception) {
        write_message(error_message, error_capacity, exception.what());
        return DrivenOrbitStatus::invalid_input;
    } catch (...) {
        write_message(error_message, error_capacity, "unknown exception while solving driven orbit");
        return DrivenOrbitStatus::nonlinear_solve_failed;
    }
#endif
}

bool validate_anchor_pair(
    const DrivenOrbitProblem &problem,
    const DrivenOrbitResult &previous,
    const DrivenOrbitResult &current,
    std::size_t coefficient_count,
    std::size_t phase_samples,
    std::size_t validation_samples,
    std::size_t output_count,
    double *frequency_scale,
    char *error,
    std::size_t error_capacity)
{
    if (!previous.certified || !current.certified) {
        write_message(error, error_capacity, "PALC anchors must both be independently certified driven orbits");
        return false;
    }
    if (fingerprint_is_zero(problem.physics_fingerprint) ||
        previous.physics_fingerprint != problem.physics_fingerprint ||
        current.physics_fingerprint != problem.physics_fingerprint) {
        write_message(error, error_capacity, "PALC anchors must carry the same nonzero physics fingerprint as the request");
        return false;
    }
    if (previous.spin_count != problem.spin_count || current.spin_count != problem.spin_count ||
        previous.harmonics != problem.harmonics || current.harmonics != problem.harmonics ||
        previous.phase_samples != phase_samples || current.phase_samples != phase_samples ||
        previous.validation_samples != validation_samples || current.validation_samples != validation_samples ||
        previous.output_phase_count != output_count || current.output_phase_count != output_count ||
        previous.q_coefficients_aos.size() != coefficient_count ||
        current.q_coefficients_aos.size() != coefficient_count ||
        previous.sampled_m_aos.size() != output_count * problem.spin_count * 3u ||
        current.sampled_m_aos.size() != output_count * problem.spin_count * 3u ||
        previous.reference_m_aos.size() != 3u * problem.spin_count ||
        current.reference_m_aos.size() != 3u * problem.spin_count ||
        !std::isfinite(previous.angular_frequency_rad_s) || previous.angular_frequency_rad_s <= 0.0 ||
        !std::isfinite(current.angular_frequency_rad_s) || current.angular_frequency_rad_s <= 0.0 ||
        previous.drive_scale != 1.0 || current.drive_scale != 1.0) {
        write_message(error, error_capacity, "PALC anchors have incompatible Fourier, phase, or RF layouts");
        return false;
    }
    for (std::size_t spin = 0u; spin < problem.spin_count; ++spin) {
        const double *axis = problem.reference_m_aos + 3u * spin;
        const double length = orbit_chart::norm(axis);
        for (std::size_t component = 0u; component < 3u; ++component) {
            const std::size_t index = 3u * spin + component;
            const double normalized = axis[component] / length;
            if (previous.reference_m_aos[index] != normalized ||
                current.reference_m_aos[index] != normalized) {
                write_message(error, error_capacity, "PALC anchors use a different reference chart");
                return false;
            }
        }
    }
    std::vector<double> expected_frames;
    if (!make_tangent_frames(previous.reference_m_aos.data(), problem.spin_count, expected_frames)) {
        write_message(error, error_capacity, "invalid reference frame on driven PALC branch");
        return false;
    }
    for (const auto *anchor : {&previous, &current}) {
        if (!std::isfinite(anchor->frequency_scale_rad_s) || anchor->frequency_scale_rad_s <= 0.0 ||
            !(anchor->projected_residual >= 0.0 && anchor->projected_residual <= problem.newton_rtol) ||
            !(anchor->relative_gilbert_residual >= 0.0 &&
              anchor->relative_gilbert_residual <= problem.llg_residual_rtol) ||
            anchor->tangent_frame_xyz != expected_frames) {
            write_message(error, error_capacity, "invalid driven PALC anchor scale, residual or tangent frame");
            return false;
        }
        for (std::size_t offset = 0u; offset < anchor->sampled_m_aos.size(); offset += 3u) {
            const double *m = anchor->sampled_m_aos.data() + offset;
            const auto spin = (offset / 3u) % problem.spin_count;
            if (!(std::abs(orbit_chart::norm(m) - 1.0) <= 1.0e-8) ||
                orbit_chart::reaches_antipode(m, anchor->reference_m_aos.data() + 3u * spin)) {
                write_message(error, error_capacity, "driven PALC anchor samples leave the unit sphere or chart");
                return false;
            }
        }
    }
    // A standalone fixed-frequency solve records its own scale. The first
    // pair selects max(omega0,omega1), then every corrector inherits that
    // metric. A larger frequency later on the branch must not rescale ds.
    *frequency_scale = std::max(previous.frequency_scale_rad_s, current.frequency_scale_rad_s);
    return true;
}

DrivenOrbitStatus correct_driven_orbit_palc_impl(
    const DrivenOrbitProblem &problem,
    const DrivenOrbitResult &previous_anchor,
    const DrivenOrbitResult &current_anchor,
    double arclength_step,
    DrivenOrbitResult *out_result,
    char *error_message,
    std::size_t error_capacity) noexcept
{
    if (out_result == nullptr) {
        write_message(error_message, error_capacity, "driven orbit PALC result pointer is null");
        return DrivenOrbitStatus::invalid_input;
    }
    if (out_result == &previous_anchor || out_result == &current_anchor) {
        write_message(error_message, error_capacity, "PALC output must not alias either anchor");
        return DrivenOrbitStatus::invalid_input;
    }
    *out_result = DrivenOrbitResult{};
    if (error_message != nullptr && error_capacity != 0u) error_message[0] = '\0';
    if (!std::isfinite(arclength_step) || arclength_step <= 0.0 || arclength_step > 2.0) {
        write_message(error_message, error_capacity, "PALC arclength step must be in (0,2]");
        return DrivenOrbitStatus::invalid_input;
    }
    DrivenOrbitProblem resolved{};
    std::size_t expected_state_count = 0u;
    if (!resolve_problem(
            problem, &resolved, &expected_state_count,
            error_message, error_capacity)) {
        return DrivenOrbitStatus::invalid_input;
    }
    (void)expected_state_count;
    if (poll_interruption(resolved)) {
        write_message(error_message, error_capacity, "driven orbit PALC was interrupted before SNES initialization");
        return DrivenOrbitStatus::cancelled;
    }
#if defined(PETSC_USE_COMPLEX)
    write_message(error_message, error_capacity,
        "driven orbit SNES requires a real-scalar PETSc build");
    return DrivenOrbitStatus::nonlinear_solve_failed;
#else
    try {
        const std::size_t coefficient_count = (2u * resolved.harmonics + 1u) *
            resolved.spin_count * 2u;
        double frequency_scale = 0.0;
        if (!validate_anchor_pair(
                resolved, previous_anchor, current_anchor, coefficient_count,
                resolved.phase_samples, resolved.validation_samples,
                resolved.output_phase_count, &frequency_scale,
                error_message, error_capacity)) {
            return DrivenOrbitStatus::invalid_input;
        }
        double secant_norm_sq = std::pow(
            (current_anchor.angular_frequency_rad_s - previous_anchor.angular_frequency_rad_s) /
                frequency_scale, 2.0);
        std::vector<double> tangent_coefficients(coefficient_count, 0.0);
        std::vector<double> normalized_weights(resolved.spin_count, 0.0);
        double total_weight = 0.0;
        for (std::size_t spin = 0u; spin < resolved.spin_count; ++spin) {
            total_weight += resolved.spin_action_j_s[spin];
        }
        if (!std::isfinite(total_weight) || total_weight <= 0.0) {
            write_message(error_message, error_capacity, "PALC requires positive spin metric weights");
            return DrivenOrbitStatus::invalid_input;
        }
        for (std::size_t spin = 0u; spin < resolved.spin_count; ++spin) {
            normalized_weights[spin] = resolved.spin_action_j_s[spin] / total_weight;
        }
        for (std::size_t mode = 0u; mode < 2u * resolved.harmonics + 1u; ++mode) {
            for (std::size_t spin = 0u; spin < resolved.spin_count; ++spin) {
                for (std::size_t component = 0u; component < 2u; ++component) {
                    const std::size_t index = coefficient_index(
                        mode, spin, component, resolved.spin_count);
                    const double delta = current_anchor.q_coefficients_aos[index] -
                        previous_anchor.q_coefficients_aos[index];
                    if (!std::isfinite(delta)) {
                        write_message(error_message, error_capacity, "PALC anchor coefficients are non-finite");
                        return DrivenOrbitStatus::invalid_input;
                    }
                    tangent_coefficients[index] = delta;
                    secant_norm_sq += normalized_weights[spin] * delta * delta;
                }
            }
        }
        if (!std::isfinite(secant_norm_sq) || secant_norm_sq <= 0.0) {
            write_message(error_message, error_capacity, "PALC anchor secant has zero or non-finite weighted length");
            return DrivenOrbitStatus::invalid_input;
        }
        const double inverse_norm = 1.0 / std::sqrt(secant_norm_sq);
        for (double &value : tangent_coefficients) value *= inverse_norm;
        const double tangent_frequency =
            ((current_anchor.angular_frequency_rad_s - previous_anchor.angular_frequency_rad_s) /
             frequency_scale) * inverse_norm;
        PalcPlane plane{};
        plane.anchor_coefficients = &current_anchor.q_coefficients_aos;
        plane.tangent_coefficients = &tangent_coefficients;
        plane.frequency_scale_rad_s = frequency_scale;
        plane.anchor_frequency_scaled = current_anchor.angular_frequency_rad_s / frequency_scale;
        plane.tangent_frequency_scaled = tangent_frequency;
        plane.step = arclength_step;
        const double predictor_frequency_scaled = plane.anchor_frequency_scaled +
            arclength_step * plane.tangent_frequency_scaled;
        const double predictor_frequency = predictor_frequency_scaled * frequency_scale;
        if (!(predictor_frequency > 0.0) || !std::isfinite(predictor_frequency)) {
            write_message(error_message, error_capacity,
                "PALC predictor requires a positive finite frequency");
            return DrivenOrbitStatus::nonlinear_solve_failed;
        }

        std::unique_lock<std::mutex> process_lock(
            fullmag::fem::runtime::petsc_slepc_process_mutex());
        if (!initialize_petsc_locked(error_message, error_capacity)) {
            return DrivenOrbitStatus::nonlinear_solve_failed;
        }
        PetscErrorHandlerScope error_handler{};
        if (!error_handler.push()) {
            write_message(error_message, error_capacity, "PetscPushErrorHandler failed");
            return DrivenOrbitStatus::nonlinear_solve_failed;
        }
        ResidualWorkspace workspace(
            resolved, current_anchor.angular_frequency_rad_s, 1.0,
            &current_anchor.q_coefficients_aos, &plane);
        std::vector<double> state(workspace.state_count, 0.0);
        std::copy(current_anchor.q_coefficients_aos.begin(),
                  current_anchor.q_coefficients_aos.end(), state.begin());
        for (std::size_t index = 0u; index < coefficient_count; ++index) {
            state[index] += arclength_step * tangent_coefficients[index];
        }
        state[coefficient_count] = predictor_frequency_scaled;
        SnesDiagnostics diagnostics{};
        if (!run_snes(workspace, state, diagnostics, error_message, error_capacity)) {
            const DrivenOrbitStatus status = status_for_failure(workspace.failure);
            (void)error_handler.pop();
            return status;
        }
        const double omega = state[coefficient_count] * frequency_scale;
        if (!std::isfinite(omega) || omega <= 0.0) {
            (void)error_handler.pop();
            write_message(error_message, error_capacity, "PALC corrector produced a non-positive frequency");
            return DrivenOrbitStatus::nonlinear_solve_failed;
        }
        std::vector<double> coefficients(state.begin(), state.begin() + coefficient_count);
        if (!materialize_result(
                workspace, coefficients, omega, 1.0, frequency_scale,
                out_result, error_message, error_capacity)) {
            const DrivenOrbitStatus status = status_for_failure(workspace.failure);
            (void)error_handler.pop();
            return status;
        }
        if (!error_handler.pop()) {
            write_message(error_message, error_capacity,
                "PETSc error-handler cleanup failed; process is quarantined");
            return DrivenOrbitStatus::nonlinear_solve_failed;
        }
        if (!(workspace.palc_residual <= resolved.newton_rtol)) {
            write_tolerance_message(error_message, error_capacity,
                "scaled PALC step error %.6e exceeds Newton tolerance %.6e",
                workspace.palc_residual, resolved.newton_rtol);
            return DrivenOrbitStatus::residual_rejected;
        }
        if (out_result->projected_residual > resolved.newton_rtol) {
            write_tolerance_message(error_message, error_capacity,
                "projected driven HBM residual %.6e exceeds Newton tolerance %.6e",
                out_result->projected_residual, resolved.newton_rtol);
            return DrivenOrbitStatus::nonlinear_solve_failed;
        }
        if (out_result->relative_gilbert_residual > resolved.llg_residual_rtol) {
            write_tolerance_message(error_message, error_capacity,
                "independent full-vector Gilbert residual %.6e exceeds tolerance %.6e",
                out_result->relative_gilbert_residual, resolved.llg_residual_rtol);
            return DrivenOrbitStatus::residual_rejected;
        }
        return DrivenOrbitStatus::success;
    } catch (const std::bad_alloc &) {
        write_message(error_message, error_capacity, "allocation failed in driven orbit PALC corrector");
        return DrivenOrbitStatus::nonlinear_solve_failed;
    } catch (const std::exception &exception) {
        write_message(error_message, error_capacity, exception.what());
        return DrivenOrbitStatus::invalid_input;
    } catch (...) {
        write_message(error_message, error_capacity, "unknown exception in driven orbit PALC corrector");
        return DrivenOrbitStatus::nonlinear_solve_failed;
    }
#endif
}

int frequency_direction(double delta) noexcept
{
    return delta > 0.0 ? 1 : (delta < 0.0 ? -1 : 0);
}

double weighted_branch_distance(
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

bool branch_cancelled(const DrivenOrbitBranchCallbacks &callbacks) noexcept
{
    return callbacks.cancel_requested != nullptr &&
        callbacks.cancel_requested(callbacks.user_context);
}

void set_branch_message(DrivenOrbitBranchResult &result, const char *message) noexcept
{
    std::snprintf(result.message.data(), result.message.size(), "%s",
                  message != nullptr ? message : "");
}

void set_branch_solver_message(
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

bool is_retryable(DrivenOrbitStatus status) noexcept
{
    return status == DrivenOrbitStatus::nonlinear_solve_failed ||
        status == DrivenOrbitStatus::residual_rejected;
}

DrivenOrbitBranchStatus branch_status_for_solver(DrivenOrbitStatus status) noexcept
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

} // namespace

DrivenOrbitStatus solve_driven_orbit_at_frequency(
    const DrivenOrbitProblem &problem,
    double angular_frequency_rad_s,
    double drive_scale,
    DrivenOrbitResult *out_result,
    char *error_message,
    std::size_t error_capacity) noexcept
{
    return solve_fixed_frequency_impl(
        problem, angular_frequency_rad_s, drive_scale,
        out_result, error_message, error_capacity);
}

DrivenOrbitStatus correct_driven_orbit_palc(
    const DrivenOrbitProblem &problem,
    const DrivenOrbitResult &previous_anchor,
    const DrivenOrbitResult &current_anchor,
    double arclength_step,
    DrivenOrbitResult *out_result,
    char *error_message,
    std::size_t error_capacity) noexcept
{
    return correct_driven_orbit_palc_impl(
        problem, previous_anchor, current_anchor, arclength_step,
        out_result, error_message, error_capacity);
}

DrivenOrbitBranchResult continue_driven_orbit_branch(
    const DrivenOrbitProblem &problem,
    const DrivenOrbitBranchPolicy &policy,
    const DrivenOrbitBranchCallbacks &callbacks) noexcept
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
        policy.drive_ramp_steps == 0u || policy.drive_ramp_steps > 200u ||
        !std::isfinite(policy.min_arc_step) || policy.min_arc_step <= 0.0 ||
        !std::isfinite(policy.initial_arc_step) ||
        policy.initial_arc_step < policy.min_arc_step ||
        !std::isfinite(policy.max_arc_step) ||
        policy.max_arc_step < policy.initial_arc_step ||
        policy.max_arc_step > 2.0 || policy.max_steps == 0u ||
        policy.max_steps > 10000u) {
        result.status = DrivenOrbitBranchStatus::invalid_input;
        set_branch_message(result,
            "branch policy requires distinct positive anchors, 1..200 drive ramp steps, and ordered PALC limits");
        return result;
    }

    DrivenOrbitProblem resolved{};
    std::size_t ignored_state_count = 0u;
    std::array<char, 512> solver_error{};
    if (!resolve_problem(
            problem, &resolved, &ignored_state_count,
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
        for (std::size_t ramp = 0u; ramp <= policy.drive_ramp_steps; ++ramp) {
            if (branch_cancelled(callbacks) || poll_interruption(resolved)) {
                result.status = DrivenOrbitBranchStatus::cancelled;
                set_branch_message(result, "branch cancelled during zero-to-full RF startup ramp");
                return result;
            }
            DrivenOrbitProblem ramp_problem = resolved;
            ramp_problem.seed_phase_count = seed_phase_count;
            ramp_problem.seed_m_aos = seed_pointer;
            ramp_problem.output_phase_count = ramp == policy.drive_ramp_steps
                ? resolved.output_phase_count
                : seed_phase_count;
            const double drive_scale = static_cast<double>(ramp) /
                static_cast<double>(policy.drive_ramp_steps);
            DrivenOrbitResult ramp_result{};
            solver_error.fill('\0');
            const DrivenOrbitStatus solver_status = solve_driven_orbit_at_frequency(
                ramp_problem, policy.first_frequency_rad_s, drive_scale,
                &ramp_result, solver_error.data(), solver_error.size());
            result.last_solver_status = solver_status;
            if (solver_status != DrivenOrbitStatus::success || !ramp_result.certified) {
                result.status = branch_status_for_solver(solver_status);
                char ramp_diagnostic[sizeof(result.message)]{};
                std::snprintf(ramp_diagnostic, sizeof(ramp_diagnostic),
                    "RF startup ramp point %zu/%zu (drive_scale=%.6e, "
                    "omega=%.9e rad/s): %s",
                    ramp, policy.drive_ramp_steps, drive_scale,
                    policy.first_frequency_rad_s,
                    solver_error[0] != '\0' ? solver_error.data()
                                              : "solver returned no diagnostic");
                set_branch_solver_message(result, solver_status, ramp_diagnostic);
                return result;
            }
            if (ramp < policy.drive_ramp_steps) {
                ramp_seed = ramp_result.sampled_m_aos;
                seed_pointer = ramp_seed.data();
                seed_phase_count = ramp_result.output_phase_count;
            } else {
                first_anchor = std::move(ramp_result);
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
        DrivenOrbitStatus solver_status = solve_driven_orbit_at_frequency(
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
        double older_frequency = previous_anchor.angular_frequency_rad_s;
        double current_frequency = current_anchor.angular_frequency_rad_s;
        double older_arclength = 0.0;
        double current_arclength = anchor_distance;
        std::size_t older_index = 0u;
        std::size_t current_index = 1u;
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
            solver_status = correct_driven_orbit_palc(
                resolved, previous_anchor, current_anchor, arc_step,
                &candidate, solver_error.data(), solver_error.size());
            result.last_solver_status = solver_status;
            if (solver_status == DrivenOrbitStatus::success && candidate.certified) {
                const std::size_t candidate_index = result.accepted_point_count;
                const double previous_delta = current_frequency - older_frequency;
                const double candidate_delta = candidate.angular_frequency_rad_s - current_frequency;
                DrivenOrbitBranchPoint point{};
                point.point_index = candidate_index;
                point.kind = DrivenOrbitPointKind::palc_corrector;
                point.accepted_arc_step = arc_step;
                point.cumulative_arclength = candidate_arclength;
                point.frequency_direction = frequency_direction(candidate_delta);
                point.caller_may_complete = true;
                if (frequency_direction(previous_delta) * point.frequency_direction < 0) {
                    DrivenOrbitFrequencyFoldBracket fold{};
                    fold.kind = previous_delta < 0.0
                        ? DrivenOrbitFoldKind::local_minimum
                        : DrivenOrbitFoldKind::local_maximum;
                    fold.left_point_index = older_index;
                    fold.turning_point_index = current_index;
                    fold.right_point_index = candidate_index;
                    fold.arclength_lower = older_arclength;
                    fold.arclength_upper = candidate_arclength;
                    fold.frequency_lower_rad_s = std::min({
                        older_frequency, current_frequency,
                        candidate.angular_frequency_rad_s});
                    fold.frequency_upper_rad_s = std::max({
                        older_frequency, current_frequency,
                        candidate.angular_frequency_rad_s});
                    point.has_frequency_fold_bracket = true;
                    point.frequency_fold_bracket = fold;
                }
                if (!publish(candidate, point, &callback_completed)) return result;
                ++result.accepted_palc_step_count;
                if (callback_completed) return result;

                previous_anchor = std::move(current_anchor);
                current_anchor = std::move(candidate);
                older_frequency = current_frequency;
                current_frequency = current_anchor.angular_frequency_rad_s;
                older_arclength = current_arclength;
                current_arclength = candidate_arclength;
                older_index = current_index;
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

} // namespace fullmag::fem::fd
