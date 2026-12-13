#include "cpu/frequency_domain/nonlinear/floquet_hill.hpp"
#include "cpu/frequency_domain/nonlinear/orbit_residual.hpp"

#include "core/petsc_slepc_runtime.hpp"

#ifndef FULLMAG_FEM_WITH_SLEPC
#define FULLMAG_FEM_WITH_SLEPC 0
#endif

#if FULLMAG_FEM_WITH_SLEPC
#include <slepceps.h>
#endif

#include <algorithm>
#include <array>
#include <cmath>
#include <complex>
#include <cstdio>
#include <cstring>
#include <limits>
#include <mutex>
#include <string>
#include <utility>
#include <vector>

namespace fullmag::fem::nonlinear {
namespace {

using Complex = std::complex<double>;
constexpr double kTwoPi = 6.283185307179586476925286766559;
constexpr std::size_t kMaximumComplexDimension = 512u;
constexpr std::size_t kMaximumSavedPhases = 128u;
// K=31 needs 4*(K+1)+1 points. Even input grids also round up to odd.
constexpr std::size_t kMaximumOperatorPhases = kMaximumSavedPhases + 1u;
constexpr std::size_t kMaximumCenteredFieldSamples = 2048u;
constexpr std::size_t kMaximumFieldSamples = 4096u;
constexpr double kRealifiedEigenTolerance = 1.0e-12;
constexpr double kRelativeSpectralTolerance = 1.0e-8;

struct Vec3 {
    double x = 0.0;
    double y = 0.0;
    double z = 0.0;
};

struct ComplexVec3 {
    Complex x{};
    Complex y{};
    Complex z{};
};

Vec3 operator+(const Vec3 &a, const Vec3 &b) noexcept
{
    return {a.x + b.x, a.y + b.y, a.z + b.z};
}

Vec3 operator-(const Vec3 &a, const Vec3 &b) noexcept
{
    return {a.x - b.x, a.y - b.y, a.z - b.z};
}

Vec3 operator*(double scale, const Vec3 &value) noexcept
{
    return {scale * value.x, scale * value.y, scale * value.z};
}

double dot(const Vec3 &a, const Vec3 &b) noexcept
{
    return a.x * b.x + a.y * b.y + a.z * b.z;
}

Vec3 cross(const Vec3 &a, const Vec3 &b) noexcept
{
    return {
        a.y * b.z - a.z * b.y,
        a.z * b.x - a.x * b.z,
        a.x * b.y - a.y * b.x,
    };
}

double norm(const Vec3 &value) noexcept
{
    return std::sqrt(dot(value, value));
}

Vec3 normalized(const Vec3 &value) noexcept
{
    const double length = norm(value);
    return length > 0.0 ? (1.0 / length) * value : Vec3{};
}

bool finite(const Vec3 &value) noexcept
{
    return std::isfinite(value.x) && std::isfinite(value.y) && std::isfinite(value.z);
}

Vec3 read_vec3(const double *data) noexcept
{
    return {data[0], data[1], data[2]};
}

void write_vec3(double *data, const Vec3 &value) noexcept
{
    data[0] = value.x;
    data[1] = value.y;
    data[2] = value.z;
}

void write_error(char *destination, std::size_t capacity, const char *message) noexcept
{
    if (destination == nullptr || capacity == 0u) {
        return;
    }
    std::snprintf(destination, capacity, "%s",
                  message == nullptr ? "FEM Floquet-Hill solve failed" : message);
}

void write_error(char *destination, std::size_t capacity, const std::string &message) noexcept
{
    write_error(destination, capacity, message.c_str());
}

bool checked_product(std::size_t left, std::size_t right, std::size_t &out) noexcept
{
    if (left != 0u && right > std::numeric_limits<std::size_t>::max() / left) {
        return false;
    }
    out = left * right;
    return true;
}

bool interrupted(const FloquetHillProblem &problem) noexcept
{
    return problem.should_interrupt != nullptr &&
        problem.should_interrupt(problem.interrupt_user_context);
}

bool finite_positive(double value) noexcept
{
    return std::isfinite(value) && value > 0.0;
}

ComplexVec3 as_complex(const Vec3 &value) noexcept
{
    return {value.x, value.y, value.z};
}

ComplexVec3 operator+(const ComplexVec3 &left, const ComplexVec3 &right) noexcept
{
    return {left.x + right.x, left.y + right.y, left.z + right.z};
}

ComplexVec3 operator*(double scale, const ComplexVec3 &value) noexcept
{
    return {scale * value.x, scale * value.y, scale * value.z};
}

ComplexVec3 operator*(Complex scale, const ComplexVec3 &value) noexcept
{
    return {scale * value.x, scale * value.y, scale * value.z};
}

ComplexVec3 cross(const ComplexVec3 &left, const ComplexVec3 &right) noexcept
{
    return {
        left.y * right.z - left.z * right.y,
        left.z * right.x - left.x * right.z,
        left.x * right.y - left.y * right.x,
    };
}

Complex dot(const Vec3 &left, const ComplexVec3 &right) noexcept
{
    return left.x * right.x + left.y * right.y + left.z * right.z;
}

bool finite(const ComplexVec3 &value) noexcept
{
    return std::isfinite(value.x.real()) && std::isfinite(value.x.imag()) &&
        std::isfinite(value.y.real()) && std::isfinite(value.y.imag()) &&
        std::isfinite(value.z.real()) && std::isfinite(value.z.imag());
}

struct OrbitSamples {
    std::size_t phase_count = 0u;
    std::size_t spin_count = 0u;
    std::vector<double> phase_rad;
    std::vector<double> m_aos;
    std::vector<double> dm_dtheta_aos;
};

struct TangentFrame {
    // Per [phase][spin], columns e1,e2 in global xyz.
    std::vector<Vec3> e1;
    std::vector<Vec3> e2;
};

struct ComplexMode {
    int harmonic = 0;
    Complex coefficient{};
};

struct EigenCandidate {
    Complex raw_mu{};
    Complex principal_mu{};
    std::vector<Complex> vector;
    double relative_residual = std::numeric_limits<double>::infinity();
    double outer_fraction = 1.0;
    double harmonic_centroid = std::numeric_limits<double>::infinity();
    double harmonic_second_moment = std::numeric_limits<double>::infinity();
};

struct Spectrum {
    std::size_t complex_dimension = 0u;
    std::size_t harmonics = 0u;
    std::vector<EigenCandidate> raw_candidates;
    std::vector<EigenCandidate> unique_candidates;
};

bool is_autonomous(const FloquetHillProblem &problem) noexcept
{
    return problem.orbit_kind == FloquetHillOrbitKind::conservative_2a ||
        problem.orbit_kind == FloquetHillOrbitKind::auto_oscillator_2c;
}

bool validate_problem(
    const FloquetHillProblem &problem,
    std::size_t &operator_phase_count,
    std::size_t &active_dof,
    std::string &error)
{
    const bool dc = problem.orbit_kind == FloquetHillOrbitKind::auto_oscillator_2c;
    if (problem.spin_count == 0u || problem.phase_count < 3u ||
        problem.hill_harmonics == 0u || problem.num_exponents == 0u ||
        problem.phase_rad == nullptr || problem.orbit_m_aos == nullptr ||
        problem.alpha_by_spin == nullptr ||
        (dc ? problem.field.evaluate_dc_batch == nullptr : problem.field.evaluate_batch == nullptr)) {
        error = "Floquet-Hill requires complete phase-major orbit, damping, and field inputs";
        return false;
    }
    if (dc ? (!std::isfinite(problem.current_density_a_per_m2) ||
              problem.current_density_a_per_m2 == 0.0 || problem.field.evaluate_batch != nullptr ||
              problem.fixed_q_bloch || problem.periodic_cell_bloch ||
              problem.modulation_q_rad_per_m != 0.0)
           : (problem.current_density_a_per_m2 != 0.0 || problem.field.evaluate_dc_batch != nullptr)) {
        error = "only autonomous 2C at Q=0 can use a DC torque provider and a nonzero signed current";
        return false;
    }
    if (problem.affine_2a_field &&
        (problem.orbit_kind != FloquetHillOrbitKind::conservative_2a || problem.fixed_q_bloch)) {
        error = "An affine field probe requires a finite conservative 2A orbit";
        return false;
    }
    if (problem.fixed_q_bloch && !problem.periodic_cell_bloch &&
        (problem.bloch_field.evaluate_batch == nullptr ||
         !std::isfinite(problem.modulation_q_rad_per_m) ||
         problem.orbit_kind != FloquetHillOrbitKind::conservative_2a)) {
        error = "fixed-Q TW-Bloch Floquet-Hill requires finite Q, a complex field callback, and 2A";
        return false;
    }
    if (problem.periodic_cell_bloch &&
        (!problem.fixed_q_bloch ||
         problem.periodic_cell_bloch_field.evaluate_batch == nullptr ||
         std::any_of(problem.periodic_cell_modulation_q_xyz_rad_per_m.begin(),
                     problem.periodic_cell_modulation_q_xyz_rad_per_m.end(),
                     [](double value) { return !std::isfinite(value); }) ||
         problem.orbit_kind != FloquetHillOrbitKind::driven_2b)) {
        error = "periodic-cell Bloch Floquet-Hill requires a finite signed Q vector, a complex P1 field callback, and phase-locked 2B";
        return false;
    }
    if (!finite_positive(problem.gamma0_m_per_a_s) ||
        !finite_positive(problem.angular_frequency_rad_s)) {
        error = "Floquet-Hill requires positive finite gamma0 and angular frequency";
        return false;
    }
    if (!finite_positive(problem.orbit_residual_rtol) ||
        !finite_positive(problem.hill_residual_rtol) ||
        !finite_positive(problem.replica_convergence_rtol) ||
        ((!problem.fixed_q_bloch || problem.periodic_cell_bloch) &&
         (!finite_positive(problem.replica_shift_rtol) ||
          !finite_positive(problem.field_probe_step()))) ||
        ((is_autonomous(problem) &&
          (!problem.fixed_q_bloch || problem.modulation_q_rad_per_m == 0.0)) &&
         !finite_positive(problem.goldstone_multiplier_tol)) ||
        !finite_positive(problem.max_outer_harmonic_fraction) ||
        problem.max_outer_harmonic_fraction >= 1.0) {
        error = "Floquet-Hill tolerances and applicable field steps must be positive and finite";
        return false;
    }
    if (!is_autonomous(problem) && problem.orbit_kind != FloquetHillOrbitKind::driven_2b) {
        error = "Floquet-Hill orbit kind must be conservative 2A, driven 2B, or autonomous 2C";
        return false;
    }
    if (!finite(read_vec3(problem.drive_cos_a_per_m_xyz.data())) ||
        !finite(read_vec3(problem.drive_sin_a_per_m_xyz.data()))) {
        error = "Floquet-Hill RF quadratures must be finite A/m vectors";
        return false;
    }
    if (is_autonomous(problem) &&
        (std::any_of(problem.drive_cos_a_per_m_xyz.begin(),
                     problem.drive_cos_a_per_m_xyz.end(), [](double value) { return value != 0.0; }) ||
         std::any_of(problem.drive_sin_a_per_m_xyz.begin(),
                     problem.drive_sin_a_per_m_xyz.end(), [](double value) { return value != 0.0; }))) {
        error = "autonomous Floquet-Hill requires exactly zero laboratory RF quadratures";
        return false;
    }
    std::size_t source_value_count = 0u;
    if (!checked_product(problem.phase_count, problem.spin_count, source_value_count) ||
        !checked_product(source_value_count, 3u, source_value_count)) {
        error = "Floquet-Hill orbit dimensions overflow addressable storage";
        return false;
    }
    std::size_t tangent_dof = 0u;
    if (!checked_product(problem.spin_count, 2u, tangent_dof)) {
        error = "Floquet-Hill tangent degree count overflows";
        return false;
    }
    if (problem.num_exponents > tangent_dof) {
        error = "requested Floquet exponent count exceeds the active tangent dimension";
        return false;
    }
    if (problem.phase_count > kMaximumSavedPhases) {
        error = "saved orbit phase count exceeds the Floquet-Hill reference limit of 128";
        return false;
    }
    if (problem.hill_harmonics >= kMaximumOperatorPhases) {
        error = "Floquet-Hill harmonic count exceeds the phase grid capacity";
        return false;
    }
    const std::size_t refinement_harmonics = problem.hill_harmonics + 1u;
    std::size_t required_phase_count = 0u;
    if (!checked_product(refinement_harmonics, 4u, required_phase_count) ||
        required_phase_count == std::numeric_limits<std::size_t>::max()) {
        error = "Floquet-Hill phase refinement size overflows";
        return false;
    }
    ++required_phase_count;
    operator_phase_count = std::max(problem.phase_count, required_phase_count);
    if (operator_phase_count % 2u == 0u) {
        ++operator_phase_count;
    }
    if (operator_phase_count > kMaximumOperatorPhases) {
        error = "K-to-K+1 phase refinement exceeds the Floquet-Hill reference limit of 129";
        return false;
    }
    std::size_t field_samples = 0u;
    std::size_t field_evaluations = 0u;
    if (problem.fixed_q_bloch && problem.periodic_cell_bloch) {
        std::size_t periodic_jvp_samples = 0u;
        if (!checked_product(tangent_dof, 2u, periodic_jvp_samples) ||
            periodic_jvp_samples == std::numeric_limits<std::size_t>::max()) {
            error = "periodic-cell fixed-Q field-work count overflows";
            return false;
        }
        field_evaluations = periodic_jvp_samples + 1u;
        if (!checked_product(field_evaluations, operator_phase_count, field_samples) ||
            field_samples > kMaximumFieldSamples) {
            error = "periodic-cell fixed-Q variational field-JVP work exceeds the 4096 phase-sample reference limit";
            return false;
        }
    } else if (problem.fixed_q_bloch) {
        std::size_t fixed_q_columns = 0u;
        if (!checked_product(tangent_dof, 2u * refinement_harmonics + 1u,
                             fixed_q_columns) ||
            fixed_q_columns == std::numeric_limits<std::size_t>::max()) {
            error = "fixed-Q Cartesian sideband field-work count overflows";
            return false;
        }
        field_evaluations = fixed_q_columns + 1u;
        if (!checked_product(field_evaluations, operator_phase_count, field_samples) ||
            field_samples > kMaximumFieldSamples) {
            error = "fixed-Q Cartesian sideband field work exceeds the 4096 phase-sample reference limit";
            return false;
        }
    } else {
        std::size_t centered_samples = 0u;
        if (!checked_product(4u * problem.spin_count, operator_phase_count, centered_samples) ||
            !checked_product(4u * problem.spin_count + 1u, operator_phase_count, field_samples) ||
            centered_samples > kMaximumCenteredFieldSamples ||
            field_samples > kMaximumFieldSamples) {
            error = "centered FEM field-JVP work exceeds the reference limit of 2048 centered or 4096 total phase samples";
            return false;
        }
    }
    std::size_t requested_complex_dimension = 0u;
    std::size_t refined_complex_dimension = 0u;
    if (!checked_product(tangent_dof, 2u * problem.hill_harmonics + 1u,
                         requested_complex_dimension) ||
        !checked_product(tangent_dof, 2u * refinement_harmonics + 1u,
                         refined_complex_dimension)) {
        error = "Floquet-Hill matrix dimensions overflow addressable storage";
        return false;
    }
    if (refined_complex_dimension > kMaximumComplexDimension) {
        error = "K+1 complex Hill dimension exceeds the dense SLEPc reference cap of 512";
        return false;
    }
    if (problem.phase_count < 2u * problem.hill_harmonics + 1u) {
        error = "saved orbit has too few phases to represent the requested Hill band";
        return false;
    }

    const double phase0 = problem.phase_rad[0];
    if (!std::isfinite(phase0)) {
        error = "Floquet-Hill phase grid contains a non-finite initial phase";
        return false;
    }
    const double source_step = kTwoPi / static_cast<double>(problem.phase_count);
    const double phase_tolerance = 256.0 * std::numeric_limits<double>::epsilon() *
        std::max(1.0, std::abs(phase0) + kTwoPi);
    for (std::size_t phase = 0u; phase < problem.phase_count; ++phase) {
        const double expected = phase0 + source_step * static_cast<double>(phase);
        if (!std::isfinite(problem.phase_rad[phase]) ||
            (phase != 0u && problem.phase_rad[phase] <= problem.phase_rad[phase - 1u]) ||
            std::abs(problem.phase_rad[phase] - expected) > phase_tolerance) {
            error = "Floquet-Hill requires a uniform phase grid on one period without a repeated endpoint";
            return false;
        }
    }
    bool has_positive_damping = false;
    for (std::size_t spin = 0u; spin < problem.spin_count; ++spin) {
        const double alpha = problem.alpha_by_spin[spin];
        if (!std::isfinite(alpha) || alpha < 0.0) {
            error = "Floquet-Hill Gilbert damping must be finite and non-negative";
            return false;
        }
        if (dc && alpha == 0.0) {
            error = "autonomous 2C requires strictly positive damping on every active spin";
            return false;
        }
        has_positive_damping = has_positive_damping || alpha > 0.0;
    }
    if (problem.orbit_kind == FloquetHillOrbitKind::conservative_2a && has_positive_damping) {
        error = "conservative 2A Floquet-Hill requires zero Gilbert damping on every active spin";
        return false;
    }
    if (problem.orbit_kind == FloquetHillOrbitKind::driven_2b && !has_positive_damping) {
        error = "phase-locked 2B Floquet-Hill requires positive Gilbert damping on an active spin";
        return false;
    }
    (void)source_value_count;
    (void)requested_complex_dimension;
    active_dof = tangent_dof;
    return true;
}

bool interpolate_orbit(
    const FloquetHillProblem &problem,
    std::size_t operator_phase_count,
    OrbitSamples &out,
    double &maximum_norm_error,
    std::string &error)
{
    out.phase_count = operator_phase_count;
    out.spin_count = problem.spin_count;
    std::size_t sample_count = 0u;
    std::size_t value_count = 0u;
    if (!checked_product(operator_phase_count, problem.spin_count, sample_count) ||
        !checked_product(sample_count, 3u, value_count)) {
        error = "Floquet-Hill interpolated orbit size overflows";
        return false;
    }
    out.phase_rad.resize(operator_phase_count);
    out.m_aos.resize(value_count);
    out.dm_dtheta_aos.resize(value_count);
    const double phase0 = problem.phase_rad[0];
    for (std::size_t phase = 0u; phase < operator_phase_count; ++phase) {
        out.phase_rad[phase] = phase0 + kTwoPi * static_cast<double>(phase) /
            static_cast<double>(operator_phase_count);
    }

    const std::size_t source_count = problem.phase_count;
    const auto roots = [](std::size_t n) {
        std::vector<Complex> result(n, Complex{1.0, 0.0});
        for (std::size_t j = 1u; 2u * j < n; ++j) {
            result[j] = std::polar(1.0, kTwoPi * static_cast<double>(j) /
                static_cast<double>(n));
            result[n - j] = std::conj(result[j]);
        }
        if (n % 2u == 0u) {
            result[n / 2u] = {-1.0, 0.0};
        }
        return result;
    };
    const auto source_roots = roots(source_count);
    const auto operator_roots = roots(operator_phase_count);
    const std::size_t stride = 3u * problem.spin_count;
    std::vector<Complex> coefficients(source_count / 2u + 1u);
    std::vector<double> deviations(source_count);
    for (std::size_t component = 0u; component < stride; ++component) {
        // Transform changes relative to the first value. The derivative of
        // a constant sequence is then exactly zero, even on an odd grid.
        const double anchor = problem.orbit_m_aos[component];
        for (std::size_t phase = 0u; phase < source_count; ++phase) {
            const double value = problem.orbit_m_aos[phase * stride + component];
            if (!std::isfinite(value)) {
                error = "Floquet-Hill saved orbit contains a non-finite magnetization component";
                return false;
            }
            deviations[phase] = value - anchor;
        }
        for (std::size_t h = 0u; h < coefficients.size(); ++h) {
            Complex sum{};
            for (std::size_t phase = 0u; phase < source_count; ++phase) {
                sum += deviations[phase] * std::conj(source_roots[(phase * h) % source_count]);
            }
            // Real harmonics come in conjugate pairs. DC and the even-grid
            // Nyquist cosine occur once, the latter split equally across ±h.
            const double multiplicity = h == 0u || 2u * h == source_count ? 1.0 : 2.0;
            coefficients[h] = (multiplicity / static_cast<double>(source_count)) * sum;
        }
        for (std::size_t phase = 0u; phase < operator_phase_count; ++phase) {
            double value = anchor + coefficients[0].real();
            double derivative = 0.0;
            for (std::size_t h = 1u; h < coefficients.size(); ++h) {
                const Complex term = coefficients[h] *
                    operator_roots[(phase * h) % operator_phase_count];
                value += term.real();
                derivative -= static_cast<double>(h) * term.imag();
            }
            if (!std::isfinite(value) || !std::isfinite(derivative)) {
                error = "Floquet-Hill periodic orbit interpolation is non-finite";
                return false;
            }
            out.m_aos[phase * stride + component] = value;
            out.dm_dtheta_aos[phase * stride + component] = derivative;
        }
    }
    if (is_autonomous(problem) &&
        std::all_of(out.dm_dtheta_aos.begin(), out.dm_dtheta_aos.end(),
                    [](double x) { return x == 0.0; })) {
        error = "an autonomous orbit must have a nonzero phase tangent";
        return false;
    }

    maximum_norm_error = 0.0;
    for (std::size_t phase = 0u; phase < operator_phase_count; ++phase) {
        for (std::size_t spin = 0u; spin < problem.spin_count; ++spin) {
            const Vec3 m = read_vec3(out.m_aos.data() +
                3u * (phase * problem.spin_count + spin));
            const double error_norm = std::abs(norm(m) - 1.0);
            maximum_norm_error = std::max(maximum_norm_error, error_norm);
        }
    }
    if (!std::isfinite(maximum_norm_error) || maximum_norm_error > 1.0e-5) {
        error = "Floquet-Hill interpolated orbit violates the unit-magnetization constraint";
        return false;
    }
    if (problem.orbit_kind == FloquetHillOrbitKind::auto_oscillator_2c) {
        // Evaluate LLGS on the sphere and differentiate that same normalized
        // interpolant. Retain the independent bound on its raw norm error.
        for (std::size_t i = 0u; i < value_count; i += 3u) {
            const Vec3 raw = read_vec3(out.m_aos.data() + i);
            const Vec3 derivative = read_vec3(out.dm_dtheta_aos.data() + i);
            const double scale = 1.0 / norm(raw);
            const Vec3 m = scale * raw;
            write_vec3(out.m_aos.data() + i, m);
            write_vec3(out.dm_dtheta_aos.data() + i,
                       scale * (derivative - dot(derivative, m) * m));
        }
    }
    return true;
}

Vec3 rotate_minimal(const Vec3 &from, const Vec3 &to, const Vec3 &value, bool &valid) noexcept
{
    const double cosine = std::clamp(dot(from, to), -1.0, 1.0);
    const Vec3 axis_cross = cross(from, to);
    const double sine = norm(axis_cross);
    if (cosine < -1.0 + 1.0e-10) {
        valid = false;
        return {};
    }
    if (sine <= 1.0e-14) {
        const Vec3 projected = value - dot(value, to) * to;
        return normalized(projected);
    }
    const Vec3 axis = (1.0 / sine) * axis_cross;
    return cosine * value + sine * cross(axis, value) +
        (1.0 - cosine) * dot(axis, value) * axis;
}

Vec3 rotate_about(const Vec3 &axis, double angle, const Vec3 &value) noexcept
{
    const double cosine = std::cos(angle);
    const double sine = std::sin(angle);
    return cosine * value + sine * cross(axis, value) +
        (1.0 - cosine) * dot(axis, value) * axis;
}

bool build_periodic_tangent_frame(
    const OrbitSamples &orbit,
    TangentFrame &out,
    std::string &error)
{
    const std::size_t phase_count = orbit.phase_count;
    const std::size_t spin_count = orbit.spin_count;
    out.e1.resize(phase_count * spin_count);
    out.e2.resize(phase_count * spin_count);
    std::vector<Vec3> transported(phase_count);
    for (std::size_t spin = 0u; spin < spin_count; ++spin) {
        const Vec3 m0 = read_vec3(orbit.m_aos.data() + 3u * spin);
        const Vec3 absolute{std::abs(m0.x), std::abs(m0.y), std::abs(m0.z)};
        const Vec3 axis = absolute.x <= absolute.y && absolute.x <= absolute.z
            ? Vec3{1.0, 0.0, 0.0}
            : absolute.y <= absolute.z ? Vec3{0.0, 1.0, 0.0} : Vec3{0.0, 0.0, 1.0};
        transported[0] = normalized(axis - dot(axis, m0) * m0);
        if (!finite(transported[0]) || norm(transported[0]) < 0.5) {
            error = "Floquet-Hill could not construct an initial tangent frame";
            return false;
        }
        bool valid_transport = true;
        for (std::size_t phase = 1u; phase < phase_count; ++phase) {
            const Vec3 previous_m = read_vec3(orbit.m_aos.data() +
                3u * ((phase - 1u) * spin_count + spin));
            const Vec3 current_m = read_vec3(orbit.m_aos.data() +
                3u * (phase * spin_count + spin));
            transported[phase] = rotate_minimal(
                previous_m, current_m, transported[phase - 1u], valid_transport);
            if (!valid_transport || !finite(transported[phase]) ||
                norm(transported[phase]) < 0.5) {
                error = "Floquet-Hill orbit phase sampling contains an unresolved antipodal tangent transport";
                return false;
            }
        }
        const Vec3 last_m = read_vec3(orbit.m_aos.data() +
            3u * ((phase_count - 1u) * spin_count + spin));
        const Vec3 closure = rotate_minimal(last_m, m0, transported.back(), valid_transport);
        if (!valid_transport || !finite(closure) || norm(closure) < 0.5) {
            error = "Floquet-Hill tangent frame cannot close periodically around the orbit";
            return false;
        }
        const Vec3 initial_e1 = transported.front();
        const double holonomy_correction = std::atan2(
            dot(m0, cross(closure, initial_e1)), dot(closure, initial_e1));
        for (std::size_t phase = 0u; phase < phase_count; ++phase) {
            const Vec3 m = read_vec3(orbit.m_aos.data() +
                3u * (phase * spin_count + spin));
            const double correction = holonomy_correction *
                static_cast<double>(phase) / static_cast<double>(phase_count);
            Vec3 e1 = rotate_about(m, correction, transported[phase]);
            e1 = normalized(e1 - dot(e1, m) * m);
            const Vec3 e2 = normalized(cross(m, e1));
            if (!finite(e1) || !finite(e2) || norm(e1) < 0.5 || norm(e2) < 0.5) {
                error = "Floquet-Hill periodic tangent frame is not orthonormal";
                return false;
            }
            out.e1[phase * spin_count + spin] = e1;
            out.e2[phase * spin_count + spin] = e2;
        }
    }
    return true;
}

bool evaluate_field(
    const FloquetHillProblem &problem,
    const std::vector<double> &phase_rad,
    const std::vector<double> &magnetization_aos,
    std::vector<double> &effective_field_aos,
    std::vector<double> &torque_aos,
    std::string &error)
{
    std::size_t sample_count = 0u;
    std::size_t value_count = 0u;
    if (!checked_product(phase_rad.size(), problem.spin_count, sample_count) ||
        !checked_product(sample_count, 3u, value_count) ||
        magnetization_aos.size() != value_count) {
        error = "Floquet-Hill FEM field callback received inconsistent phase-major buffers";
        return false;
    }
    effective_field_aos.assign(value_count, std::numeric_limits<double>::quiet_NaN());
    std::array<char, 1024> callback_error{};
    const bool dc = problem.orbit_kind == FloquetHillOrbitKind::auto_oscillator_2c;
    torque_aos.assign(dc ? value_count : 0u, std::numeric_limits<double>::quiet_NaN());
    const bool ok = dc
        ? problem.field.evaluate_dc_batch(
              problem.field.user_context, problem.current_density_a_per_m2,
              phase_rad.size(), problem.spin_count, magnetization_aos.data(),
              effective_field_aos.data(), torque_aos.data(),
              callback_error.data(), callback_error.size())
        : problem.field.evaluate_batch(
              problem.field.user_context, 0.0, phase_rad.size(), problem.spin_count,
              phase_rad.data(), magnetization_aos.data(), effective_field_aos.data(),
              callback_error.data(), callback_error.size());
    if (!ok) {
        error = callback_error[0] == '\0'
            ? "Floquet-Hill FEM field evaluation failed"
            : callback_error.data();
        return false;
    }
    for (double value : effective_field_aos) {
        if (!std::isfinite(value)) {
            error = "Floquet-Hill FEM effective field contains a non-finite value";
            return false;
        }
    }
    const double limit = std::clamp(problem.orbit_residual_rtol,
        128.0 * std::numeric_limits<double>::epsilon(), 1.0e-10);
    for (std::size_t i = 0u; i < torque_aos.size(); i += 3u) {
        const auto *tau = torque_aos.data() + i;
        if (!finite(read_vec3(tau)) ||
            !(fd::orbit_residual::relative_radial_torque(
                  magnetization_aos.data() + i, tau) <= limit)) {
            error = "Floquet-Hill received a non-finite or non-tangent 2C torque";
            return false;
        }
    }
    return true;
}

bool evaluate_bloch_field(
    const FloquetHillProblem &problem,
    const std::vector<double> &phase_rad,
    const std::vector<double> &base_magnetization_aos,
    const std::vector<Complex> &magnetization_aos,
    std::vector<Complex> &effective_field_aos,
    std::string &error)
{
    std::size_t sample_count = 0u;
    std::size_t value_count = 0u;
    const bool periodic_cell = problem.periodic_cell_bloch;
    if (!problem.fixed_q_bloch ||
        !checked_product(phase_rad.size(), problem.spin_count, sample_count) ||
        !checked_product(sample_count, 3u, value_count) ||
        magnetization_aos.size() != value_count ||
        (periodic_cell && base_magnetization_aos.size() != value_count) ||
        (!periodic_cell && problem.bloch_field.evaluate_batch == nullptr) ||
        (periodic_cell && problem.periodic_cell_bloch_field.evaluate_batch == nullptr)) {
        error = "Floquet-Hill fixed-Q Bloch callback received inconsistent buffers";
        return false;
    }
    const double unset = std::numeric_limits<double>::quiet_NaN();
    effective_field_aos.assign(value_count, Complex(unset, unset));
    std::array<char, 1024> callback_error{};
    const bool callback_ok = periodic_cell
        ? problem.periodic_cell_bloch_field.evaluate_batch(
              problem.periodic_cell_bloch_field.user_context,
              problem.periodic_cell_modulation_q_xyz_rad_per_m.data(),
              phase_rad.size(), problem.spin_count, phase_rad.data(),
              base_magnetization_aos.data(), magnetization_aos.data(),
              effective_field_aos.data(), callback_error.data(), callback_error.size())
        : problem.bloch_field.evaluate_batch(
              problem.bloch_field.user_context, problem.modulation_q_rad_per_m,
              phase_rad.size(), problem.spin_count, phase_rad.data(),
              magnetization_aos.data(), effective_field_aos.data(),
              callback_error.data(), callback_error.size());
    if (!callback_ok) {
        error = callback_error[0] == '\0'
            ? "Floquet-Hill fixed-Q FEM field evaluation failed"
            : callback_error.data();
        return false;
    }
    for (const Complex &value : effective_field_aos) {
        if (!std::isfinite(value.real()) || !std::isfinite(value.imag())) {
            error = "Floquet-Hill fixed-Q FEM effective field contains a non-finite value";
            return false;
        }
    }
    return true;
}

Vec3 rf_field_at(const FloquetHillProblem &problem, double phase) noexcept
{
    const double cosine = std::cos(phase);
    const double sine = std::sin(phase);
    return cosine * read_vec3(problem.drive_cos_a_per_m_xyz.data()) +
        sine * read_vec3(problem.drive_sin_a_per_m_xyz.data());
}

Vec3 gilbert_rhs(
    const Vec3 &m,
    const Vec3 &h,
    double alpha,
    double gamma0_m_per_a_s) noexcept
{
    const Vec3 precessional = cross(m, h);
    const Vec3 damping = cross(m, precessional);
    return (-gamma0_m_per_a_s / (1.0 + alpha * alpha)) *
        (precessional + alpha * damping);
}

bool certify_orbit_residual(
    const FloquetHillProblem &problem,
    const OrbitSamples &orbit,
    const std::vector<double> &effective_field,
    const std::vector<double> &torque,
    double &out_relative_residual)
{
    double residual_norm = 0.0;
    double rhs_norm = 0.0;
    const auto length = [](const Vec3 &v) { return std::hypot(v.x, v.y, v.z); };
    // These are the saved active degrees of freedom. The independent Hill
    // check has no mass weights, so it uses the unweighted grid RMS.
    fd::orbit_residual::ScaledEuclideanNorm speed;
    for (double value : orbit.dm_dtheta_aos) {
        speed.add(problem.angular_frequency_rad_s * value);
    }
    const double derivative_norm = speed.value();
    const double rms_speed = derivative_norm /
        std::sqrt(static_cast<double>(orbit.phase_count * orbit.spin_count));
    double peak = 0.0;
    for (std::size_t phase = 0u; phase < orbit.phase_count; ++phase) {
        const Vec3 drive = rf_field_at(problem, orbit.phase_rad[phase]);
        for (std::size_t spin = 0u; spin < orbit.spin_count; ++spin) {
            const std::size_t index = 3u * (phase * orbit.spin_count + spin);
            const Vec3 m = read_vec3(orbit.m_aos.data() + index);
            const Vec3 h = read_vec3(effective_field.data() + index) + drive;
            const Vec3 derivative = problem.angular_frequency_rad_s *
                read_vec3(orbit.dm_dtheta_aos.data() + index);
            if (!finite(m) || !finite(h) || !finite(derivative)) {
                return false;
            }
            // For a stationary spin, only cancel a cross product covered
            // component by component by FP64 product/subtraction error.
            // A resolved transverse component has no longitudinal floor.
            if (torque.empty() &&
                derivative.x == 0.0 && derivative.y == 0.0 && derivative.z == 0.0) {
                const auto cancelled = [](double a, double b) {
                    return std::abs(a - b) <= 4.0 * std::numeric_limits<double>::epsilon() *
                        (std::abs(a) + std::abs(b));
                };
                if (cancelled(m.y * h.z, m.z * h.y) && cancelled(m.z * h.x, m.x * h.z) &&
                    cancelled(m.x * h.y, m.y * h.x)) {
                    continue;
                }
            }
            Vec3 rhs = gilbert_rhs(
                m, h, problem.alpha_by_spin[spin], problem.gamma0_m_per_a_s);
            if (!torque.empty()) {
                rhs = rhs + read_vec3(torque.data() + index);
            }
            const Vec3 residual = derivative - rhs;
            const double defect = length(residual);
            const double rate = length(rhs);
            residual_norm = std::hypot(residual_norm, defect);
            rhs_norm = std::hypot(rhs_norm, rate);
            peak = std::max(peak, fd::orbit_residual::local_relative_defect(
                defect, std::max(length(derivative), rate), rms_speed));
        }
    }
    const double scale = std::max(derivative_norm, rhs_norm);
    out_relative_residual = std::max(peak, scale == 0.0 ? 0.0 : residual_norm / scale);
    return std::isfinite(out_relative_residual) && std::isfinite(scale);
}

Vec3 gilbert_directional_derivative(
    const Vec3 &m,
    const Vec3 &h,
    const Vec3 &delta_m,
    const Vec3 &delta_h,
    double alpha,
    double gamma0_m_per_a_s) noexcept
{
    const Vec3 m_cross_h = cross(m, h);
    const Vec3 delta_precession = cross(delta_m, h) + cross(m, delta_h);
    const Vec3 delta_damping = cross(delta_m, m_cross_h) +
        cross(m, delta_precession);
    return (-gamma0_m_per_a_s / (1.0 + alpha * alpha)) *
        (delta_precession + alpha * delta_damping);
}

std::vector<double> odd_phase_derivative_weights(std::size_t n)
{
    // The odd-grid Fourier derivative is skew circulant. Pair opposite
    // offsets so a static frame has no numerical connection.
    std::vector<double> weights(n / 2u + 1u);
    for (std::size_t d = 1u; d < weights.size(); ++d) {
        weights[d] = (d % 2u == 0u ? 0.5 : -0.5) /
            std::sin(0.5 * kTwoPi * static_cast<double>(d) / static_cast<double>(n));
    }
    return weights;
}

bool build_tangent_connection(
    const FloquetHillProblem &problem,
    const OrbitSamples &orbit,
    const TangentFrame &frame,
    std::vector<double> &connection01,
    std::string &error)
{
    const std::size_t n = orbit.phase_count;
    if (n < 3u || n % 2u == 0u) {
        error = "Floquet-Hill tangent connection requires an odd periodic phase grid";
        return false;
    }
    const auto weights = odd_phase_derivative_weights(n);
    connection01.resize(frame.e1.size());
    for (std::size_t phase = 0u; phase < n; ++phase) {
        if (interrupted(problem)) {
            error = "Floquet-Hill tangent connection assembly interrupted";
            return false;
        }
        for (std::size_t spin = 0u; spin < orbit.spin_count; ++spin) {
            Vec3 de1{};
            Vec3 de2{};
            for (std::size_t d = 1u; d < weights.size(); ++d) {
                const std::size_t left = ((phase + n - d) % n) * orbit.spin_count + spin;
                const std::size_t right = ((phase + d) % n) * orbit.spin_count + spin;
                de1 = de1 + weights[d] * (frame.e1[left] - frame.e1[right]);
                de2 = de2 + weights[d] * (frame.e2[left] - frame.e2[right]);
            }
            const std::size_t index = phase * orbit.spin_count + spin;
            // Keep the skew part of W^T Wdot to avoid an artificial dilation.
            connection01[index] = 0.5 * problem.angular_frequency_rad_s *
                (dot(frame.e1[index], de2) - dot(frame.e2[index], de1));
            if (!std::isfinite(connection01[index])) {
                error = "Floquet-Hill spectral tangent derivative is non-finite";
                return false;
            }
        }
    }
    return true;
}

// For an instantaneous autonomous H(m), the measured base field supplies
// a second derivative estimate in ONE direction: DH(m) m' = dH/dtheta.
// In 2C the same chain rule applies to the explicit DC torque at fixed J.
// A centered probe can lose enough digits here to split a neutral Jordan
// pair. Use the spectral derivative only if the independent probe agrees
// within its truncation/roundoff scale. All orthogonal JVPs are unchanged.
bool refine_autonomous_phase_jvp(
    const FloquetHillProblem &problem,
    const OrbitSamples &orbit,
    const TangentFrame &frame,
    const std::vector<double> &base_field,
    const std::vector<double> &base_torque,
    std::vector<double> &generators)
{
    const std::size_t n = orbit.phase_count;
    const std::size_t dof = 2u * orbit.spin_count;
    const auto weights = odd_phase_derivative_weights(n);
    const double h = problem.field_probe_step();
    const double probe_roundoff = std::min(problem.hill_residual_rtol,
        8.0 * std::numeric_limits<double>::epsilon() / h);
    const double truncation = problem.affine_2a_field ? 0.0 : 8.0 * h * h;
    const double tolerance = std::min(problem.hill_residual_rtol,
        truncation + probe_roundoff);
    std::vector<double> direction(dof);
    std::vector<double> correction(dof);
    for (std::size_t phase = 0u; phase < n; ++phase) {
        if (interrupted(problem)) {
            return false;
        }
        const std::size_t first = phase * orbit.spin_count;
        double speed = 0.0;
        for (std::size_t spin = 0u; spin < orbit.spin_count; ++spin) {
            const std::size_t i = first + spin;
            const Vec3 velocity = read_vec3(orbit.dm_dtheta_aos.data() + 3u * i);
            direction[2u * spin] = dot(frame.e1[i], velocity);
            direction[2u * spin + 1u] = dot(frame.e2[i], velocity);
            speed = std::hypot(speed, direction[2u * spin], direction[2u * spin + 1u]);
        }
        if (!finite_positive(speed) || !std::isfinite(1.0 / speed)) {
            continue;
        }
        for (double &value : direction) {
            value /= speed;
        }
        for (std::size_t spin = 0u; spin < orbit.spin_count; ++spin) {
            Vec3 dh{};
            Vec3 dtau{};
            for (std::size_t d = 1u; d < weights.size(); ++d) {
                const std::size_t left = ((phase + n - d) % n) * orbit.spin_count + spin;
                const std::size_t right = ((phase + d) % n) * orbit.spin_count + spin;
                dh = dh + weights[d] * (read_vec3(base_field.data() + 3u * left) -
                                       read_vec3(base_field.data() + 3u * right));
                if (!base_torque.empty()) {
                    dtau = dtau + weights[d] * (read_vec3(base_torque.data() + 3u * left) -
                                                read_vec3(base_torque.data() + 3u * right));
                }
            }
            const std::size_t i = first + spin;
            const Vec3 dm = direction[2u * spin] * frame.e1[i] +
                direction[2u * spin + 1u] * frame.e2[i];
            Vec3 df = gilbert_directional_derivative(
                read_vec3(orbit.m_aos.data() + 3u * i), read_vec3(base_field.data() + 3u * i),
                dm, (1.0 / speed) * dh, problem.alpha_by_spin[spin], problem.gamma0_m_per_a_s);
            if (!base_torque.empty()) {
                df = df + (1.0 / speed) * dtau;
            }
            correction[2u * spin] = dot(frame.e1[i], df);
            correction[2u * spin + 1u] = dot(frame.e2[i], df);
        }

        double *matrix = generators.data() + phase * dof * dof;
        double scale = problem.angular_frequency_rad_s;
        double defect = 0.0;
        for (std::size_t row = 0u; row < dof; ++row) {
            scale = std::hypot(scale, correction[row]);
            // On a stiff exchange stencil the large directional columns
            // nearly cancel for a rigid rotation. Their centered-difference
            // errors scale with |J| |v|, not the small net result |J v|.
            // Charge only the roundoff of this row's contributing columns.
            double column_scale = 0.0;
            for (std::size_t col = 0u; col < dof; ++col) {
                const double entry = matrix[row * dof + col];
                column_scale += std::abs(entry * direction[col]);
                correction[row] = std::fma(-entry, direction[col], correction[row]);
            }
            if (!std::isfinite(column_scale) || !std::isfinite(correction[row])) {
                defect = std::numeric_limits<double>::infinity();
                break;
            }
            const double excess = std::max(
                0.0, std::abs(correction[row]) - probe_roundoff * column_scale);
            defect = std::hypot(defect, excess);
        }
        if (std::isfinite(scale) && defect <= tolerance * scale) {
            for (std::size_t row = 0u; row < dof; ++row) {
                for (std::size_t col = 0u; col < dof; ++col) {
                    matrix[row * dof + col] += correction[row] * direction[col];
                }
            }
        }
    }
    return true;
}

bool assemble_tangent_generators(
    const FloquetHillProblem &problem,
    const OrbitSamples &orbit,
    const TangentFrame &frame,
    const std::vector<double> &base_field,
    const std::vector<double> &base_torque,
    std::vector<double> &out_generators,
    std::string &error)
{
    const std::size_t phase_count = orbit.phase_count;
    const std::size_t spin_count = orbit.spin_count;
    const std::size_t dof = 2u * spin_count;
    std::size_t matrix_size = 0u;
    std::size_t all_matrices = 0u;
    std::size_t orbit_value_count = 0u;
    if (!checked_product(dof, dof, matrix_size) ||
        !checked_product(phase_count, matrix_size, all_matrices) ||
        !checked_product(phase_count * spin_count, 3u, orbit_value_count)) {
        error = "Floquet-Hill variational matrix dimensions overflow";
        return false;
    }
    out_generators.assign(all_matrices, 0.0);
    std::vector<double> plus = orbit.m_aos;
    std::vector<double> minus = orbit.m_aos;
    std::vector<double> field_plus;
    std::vector<double> field_minus;
    std::vector<double> torque_plus;
    std::vector<double> torque_minus;
    std::vector<double> delta_field(orbit_value_count, 0.0);
    // For affine H, [H(m+v)-H(m-v)]/2 is exactly DH v. Avoid
    // amplifying exchange roundoff by a small difference denominator.
    const double step = problem.field_probe_step();
    for (std::size_t column = 0u; column < dof; ++column) {
        if (interrupted(problem)) {
            error = "Floquet-Hill tangent assembly interrupted";
            return false;
        }
        const std::size_t column_spin = column / 2u;
        const bool second_axis = column % 2u != 0u;
        plus = orbit.m_aos;
        minus = orbit.m_aos;
        for (std::size_t phase = 0u; phase < phase_count; ++phase) {
            const Vec3 basis = second_axis
                ? frame.e2[phase * spin_count + column_spin]
                : frame.e1[phase * spin_count + column_spin];
            double *plus_spin = plus.data() +
                3u * (phase * spin_count + column_spin);
            double *minus_spin = minus.data() +
                3u * (phase * spin_count + column_spin);
            plus_spin[0] += step * basis.x;
            plus_spin[1] += step * basis.y;
            plus_spin[2] += step * basis.z;
            minus_spin[0] -= step * basis.x;
            minus_spin[1] -= step * basis.y;
            minus_spin[2] -= step * basis.z;
            if (!base_torque.empty()) {
                // Both probes evaluate the same current and unit-spin model.
                write_vec3(plus_spin, normalized(read_vec3(plus_spin)));
                write_vec3(minus_spin, normalized(read_vec3(minus_spin)));
            }
        }
        if (!evaluate_field(problem, orbit.phase_rad, plus, field_plus, torque_plus, error) ||
            !evaluate_field(problem, orbit.phase_rad, minus, field_minus, torque_minus, error)) {
            return false;
        }
        for (std::size_t index = 0u; index < orbit_value_count; ++index) {
            delta_field[index] = (field_plus[index] - field_minus[index]) /
                (2.0 * step);
            if (!std::isfinite(delta_field[index])) {
                error = "Floquet-Hill centered effective-field JVP is non-finite";
                return false;
            }
        }
        for (std::size_t phase = 0u; phase < phase_count; ++phase) {
            const Vec3 drive = rf_field_at(problem, orbit.phase_rad[phase]);
            for (std::size_t row_spin = 0u; row_spin < spin_count; ++row_spin) {
                const std::size_t index = 3u * (phase * spin_count + row_spin);
                const Vec3 m = read_vec3(orbit.m_aos.data() + index);
                const Vec3 h = read_vec3(base_field.data() + index) + drive;
                const Vec3 delta_h = read_vec3(delta_field.data() + index);
                const Vec3 delta_m = row_spin == column_spin
                    ? (second_axis
                        ? frame.e2[phase * spin_count + row_spin]
                        : frame.e1[phase * spin_count + row_spin])
                    : Vec3{};
                Vec3 delta_f = gilbert_directional_derivative(
                    m, h, delta_m, delta_h, problem.alpha_by_spin[row_spin],
                    problem.gamma0_m_per_a_s);
                if (!base_torque.empty()) {
                    const Vec3 delta_tau = (0.5 / step) *
                        (read_vec3(torque_plus.data() + index) -
                         read_vec3(torque_minus.data() + index));
                    if (!finite(delta_tau)) {
                        error = "Floquet-Hill centered 2C torque derivative is non-finite";
                        return false;
                    }
                    delta_f = delta_f + delta_tau;
                }
                const Vec3 row_e1 = frame.e1[phase * spin_count + row_spin];
                const Vec3 row_e2 = frame.e2[phase * spin_count + row_spin];
                const std::size_t row = 2u * row_spin;
                const std::size_t offset = phase * matrix_size;
                out_generators[offset + row * dof + column] = dot(row_e1, delta_f);
                out_generators[offset + (row + 1u) * dof + column] = dot(row_e2, delta_f);
            }
        }
    }

    if (is_autonomous(problem) &&
        !refine_autonomous_phase_jvp(
            problem, orbit, frame, base_field, base_torque, out_generators)) {
        error = "Floquet-Hill phase derivative interrupted";
        return false;
    }
    std::vector<double> connection01;
    if (!build_tangent_connection(problem, orbit, frame, connection01, error)) {
        return false;
    }
    for (std::size_t phase = 0u; phase < phase_count; ++phase) {
        const std::size_t offset = phase * matrix_size;
        for (std::size_t spin = 0u; spin < spin_count; ++spin) {
            const std::size_t first = 2u * spin;
            const double value = connection01[phase * spin_count + spin];
            out_generators[offset + first * dof + first + 1u] -= value;
            out_generators[offset + (first + 1u) * dof + first] += value;
        }
    }
    return true;
}


bool assemble_periodic_cell_generator(
    const FloquetHillProblem &problem,
    const OrbitSamples &orbit,
    const TangentFrame &frame,
    const std::vector<double> &base_field,
    std::vector<Complex> &out_generator_by_phase,
    std::string &error)
{
    const std::size_t phase_count = orbit.phase_count;
    const std::size_t spin_count = orbit.spin_count;
    const std::size_t dof = 2u * spin_count;
    std::size_t matrix_size = 0u;
    std::size_t all_matrices = 0u;
    std::size_t orbit_value_count = 0u;
    if (!checked_product(dof, dof, matrix_size) ||
        !checked_product(phase_count, matrix_size, all_matrices) ||
        !checked_product(phase_count * spin_count, 3u, orbit_value_count) ||
        base_field.size() != orbit_value_count) {
        error = "periodic-cell Floquet generator dimensions overflow or disagree";
        return false;
    }
    out_generator_by_phase.assign(all_matrices, Complex{});
    std::vector<double> connection01;
    if (!build_tangent_connection(problem, orbit, frame, connection01, error)) {
        return false;
    }

    std::vector<Complex> perturbation(orbit_value_count, Complex{});
    std::vector<Complex> delta_field;
    for (std::size_t column = 0u; column < dof; ++column) {
        if (interrupted(problem)) {
            error = "periodic-cell tangent generator assembly interrupted";
            return false;
        }
        const std::size_t column_spin = column / 2u;
        const bool second_axis = column % 2u != 0u;
        std::fill(perturbation.begin(), perturbation.end(), Complex{});
        for (std::size_t phase = 0u; phase < phase_count; ++phase) {
            const Vec3 basis = second_axis
                ? frame.e2[phase * spin_count + column_spin]
                : frame.e1[phase * spin_count + column_spin];
            Complex *sample = perturbation.data() +
                3u * (phase * spin_count + column_spin);
            sample[0] = basis.x;
            sample[1] = basis.y;
            sample[2] = basis.z;
        }
        // Q is independent of temporal harmonic in the periodic-cell 2B lane.
        // One complex-linear JVP per tangent column therefore supplies every
        // Hill block and is shared by the K and K+1 matrices.
        if (!evaluate_bloch_field(problem, orbit.phase_rad, orbit.m_aos,
                                  perturbation, delta_field, error)) {
            return false;
        }
        for (std::size_t phase = 0u; phase < phase_count; ++phase) {
            const Vec3 drive = rf_field_at(problem, orbit.phase_rad[phase]);
            for (std::size_t row_spin = 0u; row_spin < spin_count; ++row_spin) {
                const std::size_t index = 3u * (phase * spin_count + row_spin);
                const Vec3 m = read_vec3(orbit.m_aos.data() + index);
                const Vec3 h = read_vec3(base_field.data() + index) + drive;
                const ComplexVec3 delta_h{
                    delta_field[index], delta_field[index + 1u], delta_field[index + 2u]};
                const Vec3 delta_m = row_spin == column_spin
                    ? (second_axis
                        ? frame.e2[phase * spin_count + row_spin]
                        : frame.e1[phase * spin_count + row_spin])
                    : Vec3{};
                const ComplexVec3 delta_m_complex = as_complex(delta_m);
                const ComplexVec3 m_complex = as_complex(m);
                const ComplexVec3 h_complex = as_complex(h);
                const ComplexVec3 m_cross_h = cross(m_complex, h_complex);
                const ComplexVec3 delta_precession =
                    cross(delta_m_complex, h_complex) + cross(m_complex, delta_h);
                const ComplexVec3 delta_damping =
                    cross(delta_m_complex, m_cross_h) +
                    cross(m_complex, delta_precession);
                const double alpha = problem.alpha_by_spin[row_spin];
                const ComplexVec3 delta_f = (-problem.gamma0_m_per_a_s /
                    (1.0 + alpha * alpha)) *
                    (delta_precession + alpha * delta_damping);
                if (!finite(delta_f)) {
                    error = "periodic-cell full Gilbert JVP is non-finite";
                    return false;
                }
                Complex first = dot(
                    frame.e1[phase * spin_count + row_spin], delta_f);
                Complex second = dot(
                    frame.e2[phase * spin_count + row_spin], delta_f);
                if (row_spin == column_spin) {
                    const double connection = connection01[phase * spin_count + row_spin];
                    if (second_axis) {
                        first -= connection;
                    } else {
                        second += connection;
                    }
                }
                const std::size_t matrix_offset = phase * matrix_size +
                    2u * row_spin * dof + column;
                out_generator_by_phase[matrix_offset] = first;
                out_generator_by_phase[matrix_offset + dof] = second;
            }
        }
    }
    return true;
}


bool assemble_fixed_q_hill_matrix(
    const FloquetHillProblem &problem,
    const OrbitSamples &orbit,
    const TangentFrame &frame,
    const std::vector<double> &base_field,
    std::size_t harmonics,
    std::vector<Complex> &out_matrix,
    std::string &error)
{
    const std::size_t phase_count = orbit.phase_count;
    const std::size_t spin_count = orbit.spin_count;
    const std::size_t dof = 2u * spin_count;
    const std::size_t mode_count = 2u * harmonics + 1u;
    std::size_t dimension = 0u;
    std::size_t matrix_size = 0u;
    std::size_t orbit_value_count = 0u;
    if (!checked_product(dof, mode_count, dimension) ||
        !checked_product(dimension, dimension, matrix_size) ||
        !checked_product(phase_count * spin_count, 3u, orbit_value_count) ||
        base_field.size() != orbit_value_count) {
        error = "fixed-Q Floquet-Hill matrix dimensions overflow or disagree";
        return false;
    }
    out_matrix.assign(matrix_size, Complex{});
    const double inverse_phase_count = 1.0 / static_cast<double>(phase_count);
    std::vector<double> connection01;
    if (!build_tangent_connection(problem, orbit, frame, connection01, error)) {
        return false;
    }

    std::vector<Complex> perturbation(orbit_value_count, Complex{});
    std::vector<Complex> delta_field;
    std::vector<Complex> phase_tangent(phase_count * dof, Complex{});
    // The global phase origin is arbitrary. Use the same signed Fourier
    // basis in trial and test functions and across tangent columns.
    std::vector<Complex> temporal_basis(mode_count * phase_count);
    for (std::size_t mode = 0u; mode < mode_count; ++mode) {
        const double h = static_cast<double>(mode) - static_cast<double>(harmonics);
        for (std::size_t phase = 0u; phase < phase_count; ++phase) {
            temporal_basis[mode * phase_count + phase] =
                std::polar(1.0, h * orbit.phase_rad[phase]);
        }
    }
    for (int input_harmonic = -static_cast<int>(harmonics);
         input_harmonic <= static_cast<int>(harmonics); ++input_harmonic) {
        const std::size_t input_mode = static_cast<std::size_t>(
            input_harmonic + static_cast<int>(harmonics));
        for (std::size_t column = 0u; column < dof; ++column) {
            if (interrupted(problem)) {
                error = "fixed-Q Floquet-Hill tangent assembly interrupted";
                return false;
            }
            const std::size_t column_spin = column / 2u;
            const bool second_axis = column % 2u != 0u;
            std::fill(perturbation.begin(), perturbation.end(), Complex{});
            for (std::size_t phase = 0u; phase < phase_count; ++phase) {
                const Vec3 basis = second_axis
                    ? frame.e2[phase * spin_count + column_spin]
                    : frame.e1[phase * spin_count + column_spin];
                const Complex temporal_mode = temporal_basis[input_mode * phase_count + phase];
                Complex *sample = perturbation.data() +
                    3u * (phase * spin_count + column_spin);
                sample[0] = temporal_mode * basis.x;
                sample[1] = temporal_mode * basis.y;
                sample[2] = temporal_mode * basis.z;
            }
            if (!evaluate_bloch_field(problem, orbit.phase_rad, orbit.m_aos,
                                      perturbation, delta_field, error)) {
                return false;
            }
            std::fill(phase_tangent.begin(), phase_tangent.end(), Complex{});
            for (std::size_t phase = 0u; phase < phase_count; ++phase) {
                const Vec3 drive = rf_field_at(problem, orbit.phase_rad[phase]);
                const Complex temporal_mode = temporal_basis[input_mode * phase_count + phase];
                for (std::size_t row_spin = 0u; row_spin < spin_count; ++row_spin) {
                    const std::size_t index = 3u * (phase * spin_count + row_spin);
                    const Vec3 m = read_vec3(orbit.m_aos.data() + index);
                    const Vec3 h = read_vec3(base_field.data() + index) + drive;
                    const ComplexVec3 delta_h{
                        delta_field[index], delta_field[index + 1u], delta_field[index + 2u]};
                    const Vec3 delta_m = row_spin == column_spin
                        ? (second_axis
                            ? frame.e2[phase * spin_count + row_spin]
                            : frame.e1[phase * spin_count + row_spin])
                        : Vec3{};
                    const ComplexVec3 delta_m_complex =
                        temporal_mode * as_complex(delta_m);
                    const ComplexVec3 m_complex = as_complex(m);
                    const ComplexVec3 h_complex = as_complex(h);
                    const ComplexVec3 m_cross_h = cross(m_complex, h_complex);
                    const ComplexVec3 delta_precession =
                        cross(delta_m_complex, h_complex) + cross(m_complex, delta_h);
                    const ComplexVec3 delta_damping =
                        cross(delta_m_complex, m_cross_h) +
                        cross(m_complex, delta_precession);
                    const double alpha = problem.alpha_by_spin[row_spin];
                    const ComplexVec3 delta_f = (-problem.gamma0_m_per_a_s /
                        (1.0 + alpha * alpha)) *
                        (delta_precession + alpha * delta_damping);
                    if (!finite(delta_f)) {
                        error = "fixed-Q Floquet-Hill Gilbert JVP is non-finite";
                        return false;
                    }
                    const Complex connection = connection01[
                        phase * spin_count + row_spin] * temporal_mode;
                    Complex first = dot(
                        frame.e1[phase * spin_count + row_spin], delta_f);
                    Complex second = dot(
                        frame.e2[phase * spin_count + row_spin], delta_f);
                    if (row_spin == column_spin) {
                        if (second_axis) {
                            first -= connection;
                        } else {
                            second += connection;
                        }
                    }
                    phase_tangent[phase * dof + 2u * row_spin] = first;
                    phase_tangent[phase * dof + 2u * row_spin + 1u] = second;
                }
            }

            for (int output_harmonic = -static_cast<int>(harmonics);
                 output_harmonic <= static_cast<int>(harmonics); ++output_harmonic) {
                const std::size_t output_mode = static_cast<std::size_t>(
                    output_harmonic + static_cast<int>(harmonics));
                const std::size_t matrix_row_base = output_mode * dof;
                const std::size_t matrix_column = input_mode * dof + column;
                for (std::size_t row = 0u; row < dof; ++row) {
                    Complex coefficient{};
                    for (std::size_t phase = 0u; phase < phase_count; ++phase) {
                        const Complex twiddle =
                            std::conj(temporal_basis[output_mode * phase_count + phase]);
                        coefficient += inverse_phase_count * twiddle *
                            phase_tangent[phase * dof + row];
                    }
                    if (output_harmonic == input_harmonic && row == column) {
                        coefficient += Complex(0.0,
                            -static_cast<double>(input_harmonic) *
                                problem.angular_frequency_rad_s);
                    }
                    if (!std::isfinite(coefficient.real()) ||
                        !std::isfinite(coefficient.imag())) {
                        error = "fixed-Q Floquet-Hill matrix contains a non-finite coefficient";
                        return false;
                    }
                    out_matrix[(matrix_row_base + row) * dimension +
                               matrix_column] = coefficient;
                }
            }
        }
    }
    return true;
}

Complex canonical_exponent(Complex value, double omega) noexcept
{
    const double shifted = std::remainder(value.imag(), omega);
    double principal = shifted;
    if (principal >= 0.5 * omega) {
        principal -= omega;
    }
    if (principal < -0.5 * omega) {
        principal += omega;
    }
    return {value.real(), principal};
}

double floquet_distance(Complex left, Complex right, double omega) noexcept
{
    return std::hypot(left.real() - right.real(),
        std::remainder(left.imag() - right.imag(), omega));
}

double relative_complex_distance(Complex left, Complex right, double scale) noexcept
{
    return std::abs(left - right) / std::max(scale, std::numeric_limits<double>::min());
}

bool shifted_hill_vector_overlap(
    const EigenCandidate &reference,
    const EigenCandidate &candidate,
    std::size_t dof,
    std::size_t harmonics,
    long long shift)
{
    const std::size_t mode_count = 2u * harmonics + 1u;
    if (reference.vector.size() != dof * mode_count ||
        candidate.vector.size() != dof * mode_count) {
        return false;
    }
    long double reference_full_norm_squared = 0.0L;
    long double candidate_full_norm_squared = 0.0L;
    for (std::size_t index = 0u; index < reference.vector.size(); ++index) {
        reference_full_norm_squared += std::norm(reference.vector[index]);
        candidate_full_norm_squared += std::norm(candidate.vector[index]);
    }

    Complex overlap{};
    long double reference_overlap_norm_squared = 0.0L;
    long double candidate_overlap_norm_squared = 0.0L;
    const int first_harmonic = -static_cast<int>(harmonics);
    const int last_harmonic = static_cast<int>(harmonics);
    for (int reference_harmonic = first_harmonic;
         reference_harmonic <= last_harmonic; ++reference_harmonic) {
        const long long candidate_harmonic =
            static_cast<long long>(reference_harmonic) - shift;
        if (candidate_harmonic < first_harmonic || candidate_harmonic > last_harmonic) {
            continue;
        }
        const std::size_t reference_mode = static_cast<std::size_t>(
            reference_harmonic - first_harmonic);
        const std::size_t candidate_mode = static_cast<std::size_t>(
            candidate_harmonic - first_harmonic);
        for (std::size_t component = 0u; component < dof; ++component) {
            const Complex reference_value = reference.vector[reference_mode * dof + component];
            const Complex candidate_value = candidate.vector[candidate_mode * dof + component];
            overlap += std::conj(reference_value) * candidate_value;
            reference_overlap_norm_squared += std::norm(reference_value);
            candidate_overlap_norm_squared += std::norm(candidate_value);
        }
    }
    if (reference_full_norm_squared <= 0.0L || candidate_full_norm_squared <= 0.0L ||
        reference_overlap_norm_squared <= 0.0L || candidate_overlap_norm_squared <= 0.0L) {
        return false;
    }
    const long double coverage = std::min(
        reference_overlap_norm_squared / reference_full_norm_squared,
        candidate_overlap_norm_squared / candidate_full_norm_squared);
    const long double correlation_squared = std::norm(overlap) /
        (reference_overlap_norm_squared * candidate_overlap_norm_squared);
    // Require high overlap after the requested Fourier shift and enough shared
    // support so unrelated edge-localized eigenvectors cannot count as replicas.
    const long double correlation_tolerance = shift == 0 ? 1.0e-12L : 1.0e-8L;
    return coverage >= 0.5L &&
        correlation_squared >= 1.0L - correlation_tolerance;
}

// Two passes of modified Gram-Schmidt. A squared residual below the
// zero-shift overlap tolerance carries no resolved independent direction.
bool append_independent_column(
    std::vector<std::vector<Complex>> &basis,
    std::vector<Complex> column)
{
    constexpr long double minimum_fraction_squared = 1.0e-12L;
    long double norm_squared = 0.0L;
    for (const Complex &value : column) {
        norm_squared += std::norm(value);
    }
    if (!std::isfinite(norm_squared) || !(norm_squared > 0.0L)) {
        return false;
    }
    for (int pass = 0; pass < 2; ++pass) {
        for (const auto &direction : basis) {
            Complex coefficient{};
            for (std::size_t i = 0u; i < column.size(); ++i) {
                coefficient += std::conj(direction[i]) * column[i];
            }
            for (std::size_t i = 0u; i < column.size(); ++i) {
                column[i] -= coefficient * direction[i];
            }
        }
    }
    long double residual_squared = 0.0L;
    for (const Complex &value : column) {
        residual_squared += std::norm(value);
    }
    if (!std::isfinite(residual_squared) ||
        residual_squared <= minimum_fraction_squared * norm_squared) {
        return false;
    }
    const double scale = 1.0 / std::sqrt(static_cast<double>(residual_squared));
    if (!finite_positive(scale)) {
        return false;
    }
    for (Complex &value : column) {
        value *= scale;
        if (!std::isfinite(value.real()) || !std::isfinite(value.imag())) {
            return false;
        }
    }
    basis.push_back(std::move(column));
    return true;
}

bool shifted_hill_vector_in_subspace(
    const EigenCandidate &reference,
    const std::vector<const EigenCandidate *> &candidates,
    std::size_t dof,
    std::size_t harmonics,
    long long shift)
{
    const std::size_t mode_count = 2u * harmonics + 1u;
    if (reference.vector.size() != dof * mode_count || candidates.empty()) {
        return false;
    }
    long double reference_full_norm_squared = 0.0L;
    for (const Complex &value : reference.vector) {
        reference_full_norm_squared += std::norm(value);
    }

    std::vector<std::size_t> reference_indices;
    std::vector<std::size_t> candidate_indices;
    reference_indices.reserve(reference.vector.size());
    candidate_indices.reserve(reference.vector.size());
    const int first_harmonic = -static_cast<int>(harmonics);
    const int last_harmonic = static_cast<int>(harmonics);
    for (int reference_harmonic = first_harmonic;
         reference_harmonic <= last_harmonic; ++reference_harmonic) {
        const long long candidate_harmonic =
            static_cast<long long>(reference_harmonic) - shift;
        if (candidate_harmonic < first_harmonic || candidate_harmonic > last_harmonic) {
            continue;
        }
        const std::size_t reference_mode = static_cast<std::size_t>(
            reference_harmonic - first_harmonic);
        const std::size_t candidate_mode = static_cast<std::size_t>(
            candidate_harmonic - first_harmonic);
        for (std::size_t component = 0u; component < dof; ++component) {
            reference_indices.push_back(reference_mode * dof + component);
            candidate_indices.push_back(candidate_mode * dof + component);
        }
    }
    std::vector<Complex> target;
    target.reserve(reference_indices.size());
    long double target_norm_squared = 0.0L;
    for (std::size_t index : reference_indices) {
        target.push_back(reference.vector[index]);
        target_norm_squared += std::norm(reference.vector[index]);
    }
    if (reference_full_norm_squared <= 0.0L || target_norm_squared <= 0.0L ||
        target_norm_squared / reference_full_norm_squared < 0.5L) {
        return false;
    }

    // At an exactly degenerate exponent, EPS may return different bases for
    // the same shifted invariant subspace. Re-orthogonalize only certified raw
    // vectors near the requested replica and require the shifted reference to
    // lie almost entirely in their shared-harmonic span.
    std::vector<std::vector<Complex>> orthonormal_basis;
    orthonormal_basis.reserve(candidates.size());
    for (const EigenCandidate *candidate : candidates) {
        if (candidate == nullptr || candidate->vector.size() != dof * mode_count) {
            continue;
        }
        long double full_norm_squared = 0.0L;
        for (const Complex &value : candidate->vector) {
            full_norm_squared += std::norm(value);
        }
        std::vector<Complex> column;
        column.reserve(candidate_indices.size());
        long double overlap_norm_squared = 0.0L;
        for (std::size_t index : candidate_indices) {
            column.push_back(candidate->vector[index]);
            overlap_norm_squared += std::norm(candidate->vector[index]);
        }
        if (full_norm_squared <= 0.0L || overlap_norm_squared <= 0.0L ||
            overlap_norm_squared / full_norm_squared < 0.5L) {
            continue;
        }
        append_independent_column(orthonormal_basis, std::move(column));
        if (orthonormal_basis.size() >= target.size()) {
            break;
        }
    }
    if (orthonormal_basis.empty()) {
        return false;
    }

    long double projected_norm_squared = 0.0L;
    for (const std::vector<Complex> &basis_vector : orthonormal_basis) {
        Complex coefficient{};
        for (std::size_t index = 0u; index < target.size(); ++index) {
            coefficient += std::conj(basis_vector[index]) * target[index];
        }
        projected_norm_squared += std::norm(coefficient);
    }
    constexpr long double kSubspaceResidualSquaredTolerance = 1.0e-8L;
    return projected_norm_squared / target_norm_squared >=
        1.0L - kSubspaceResidualSquaredTolerance;
}

bool same_shifted_hill_vector(
    const EigenCandidate &reference,
    const EigenCandidate &candidate,
    std::size_t dof,
    std::size_t harmonics,
    double omega)
{
    // Equivalent Floquet representatives have raw exponents separated by
    // i*n*omega and Fourier coefficients shifted by n harmonic slots. The
    // zero-shift case also removes duplicate eigenvectors introduced by
    // realifying a complex Hill matrix. Independent vectors at a repeated
    // value remain separate; this does not certify algebraic multiplicity or
    // Jordan structure.
    const double shift_value =
        (candidate.raw_mu.imag() - reference.raw_mu.imag()) / omega;
    const double maximum_shift = static_cast<double>(2u * harmonics);
    if (!std::isfinite(shift_value) || std::abs(shift_value) > maximum_shift + 0.25) {
        return false;
    }
    const long long shift = std::llround(shift_value);
    const Complex aligned_exponent = candidate.raw_mu -
        Complex(0.0, static_cast<double>(shift) * omega);
    if (std::abs(aligned_exponent - reference.raw_mu) > kRelativeSpectralTolerance * omega) {
        return false;
    }
    return shifted_hill_vector_overlap(reference, candidate, dof, harmonics, shift);
}

// Realification at Gamma may give several rotated bases of the same
// eigenspace. Pairwise overlap misses a linear combination of two or more
// independent vectors. Count their rank after aligning temporal replicas;
// never replace a certified eigenvector by an orthogonalized combination.
void retain_independent_gamma_modes(
    std::vector<EigenCandidate> &modes,
    std::size_t dof,
    std::size_t harmonics,
    double omega,
    bool temporal_replicas)
{
    if (modes.size() < 3u) {
        return;
    }
    const auto max_shift = static_cast<long long>(temporal_replicas ? 2u * harmonics : 0u);
    const double tolerance = kRelativeSpectralTolerance * omega;
    std::vector<bool> assigned(modes.size(), false);
    std::vector<bool> redundant(modes.size(), false);
    std::vector<std::pair<std::size_t, long long>> cluster;
    for (std::size_t first = 0u; first < modes.size(); ++first) {
        if (assigned[first]) {
            continue;
        }
        cluster.clear();
        for (std::size_t j = first; j < modes.size(); ++j) {
            if (assigned[j]) {
                continue;
            }
            const Complex delta = modes[j].raw_mu - modes[first].raw_mu;
            const double offset = delta.imag() / omega;
            if (!(std::abs(offset) <= static_cast<double>(max_shift) + 0.25)) {
                continue;
            }
            const long long shift = std::llround(offset);
            if (std::abs(delta - Complex(0.0, static_cast<double>(shift) * omega)) <= tolerance) {
                assigned[j] = true;
                cluster.emplace_back(j, shift);
            }
        }
        if (cluster.size() < 3u) {
            continue; // Collinear pairs were already compared directly.
        }
        // Zero-extend both ends. Truncating a shifted vector to the original
        // band can hide its only independent component at the edge.
        const std::size_t dimension = dof * (2u * harmonics + 1u +
            2u * static_cast<std::size_t>(max_shift));
        std::vector<std::vector<Complex>> basis;
        basis.reserve(cluster.size());
        for (const auto &[index, shift] : cluster) {
            std::vector<Complex> column(dimension);
            const auto offset = static_cast<std::size_t>(max_shift + shift) * dof;
            const auto &v = modes[index].vector;
            std::copy(v.begin(), v.end(), column.begin() + static_cast<std::ptrdiff_t>(offset));
            redundant[index] = !append_independent_column(basis, std::move(column));
        }
    }
    std::size_t kept = 0u;
    for (std::size_t i = 0u; i < modes.size(); ++i) {
        if (!redundant[i]) {
            if (kept != i) {
                modes[kept] = std::move(modes[i]);
            }
            ++kept;
        }
    }
    modes.resize(kept);
}

double vector_norm(const std::vector<Complex> &values) noexcept
{
    long double sum = 0.0L;
    for (const Complex &value : values) {
        sum += static_cast<long double>(std::norm(value));
    }
    return std::sqrt(static_cast<double>(sum));
}

double matrix_frobenius_norm(const std::vector<Complex> &matrix) noexcept
{
    return vector_norm(matrix);
}

double hill_residual_norm(
    const std::vector<Complex> &matrix,
    std::size_t dimension,
    const std::vector<Complex> &vector,
    Complex eigenvalue,
    std::vector<Complex> *unshifted_action = nullptr)
{
    if (matrix.size() != dimension * dimension || vector.size() != dimension) {
        return std::numeric_limits<double>::infinity();
    }
    if (unshifted_action != nullptr) {
        unshifted_action->resize(dimension);
    }
    long double residual_squared = 0.0L;
    for (std::size_t row = 0u; row < dimension; ++row) {
        Complex action{};
        for (std::size_t column = 0u; column < dimension; ++column) {
            action += matrix[row * dimension + column] * vector[column];
        }
        if (unshifted_action != nullptr) {
            (*unshifted_action)[row] = action;
        }
        const Complex residual = action - eigenvalue * vector[row];
        residual_squared += static_cast<long double>(std::norm(residual));
    }
    return std::sqrt(static_cast<double>(residual_squared));
}

double normalized_hill_residual(
    double residual_norm,
    double matrix_norm,
    double length,
    Complex eigenvalue) noexcept
{
    const double scale = matrix_norm * length + std::abs(eigenvalue) * length;
    if (!std::isfinite(scale)) {
        return std::numeric_limits<double>::infinity();
    }
    return residual_norm / std::max(scale, std::numeric_limits<double>::min());
}

double hill_relative_residual(
    const std::vector<Complex> &matrix,
    double matrix_norm,
    std::size_t dimension,
    const std::vector<Complex> &vector,
    Complex eigenvalue,
    std::vector<Complex> *unshifted_action = nullptr)
{
    const double residual_norm = hill_residual_norm(
        matrix, dimension, vector, eigenvalue, unshifted_action);
    return normalized_hill_residual(residual_norm, matrix_norm, vector_norm(vector), eigenvalue);
}

double outer_harmonic_fraction(
    const std::vector<Complex> &vector,
    std::size_t dof,
    std::size_t harmonics)
{
    const std::size_t expected = dof * (2u * harmonics + 1u);
    if (vector.size() != expected) {
        return 1.0;
    }
    long double total = 0.0L;
    long double outer = 0.0L;
    for (std::size_t mode = 0u; mode < 2u * harmonics + 1u; ++mode) {
        for (std::size_t component = 0u; component < dof; ++component) {
            const double energy = std::norm(vector[mode * dof + component]);
            total += energy;
            if (mode == 0u || mode == 2u * harmonics) {
                outer += energy;
            }
        }
    }
    return total > 0.0L
        ? std::sqrt(static_cast<double>(outer / total))
        : 1.0;
}

struct HarmonicMoments {
    double centroid = std::numeric_limits<double>::infinity();
    double second_moment = std::numeric_limits<double>::infinity();
};

HarmonicMoments harmonic_moments(
    const std::vector<Complex> &vector,
    std::size_t dof,
    std::size_t harmonics)
{
    HarmonicMoments moments{};
    const std::size_t mode_count = 2u * harmonics + 1u;
    if (vector.size() != dof * mode_count) {
        return moments;
    }
    long double total = 0.0L;
    long double first = 0.0L;
    long double second = 0.0L;
    for (int harmonic = -static_cast<int>(harmonics);
         harmonic <= static_cast<int>(harmonics); ++harmonic) {
        const std::size_t mode = static_cast<std::size_t>(
            harmonic + static_cast<int>(harmonics));
        long double energy = 0.0L;
        for (std::size_t component = 0u; component < dof; ++component) {
            energy += std::norm(vector[mode * dof + component]);
        }
        total += energy;
        first += static_cast<long double>(harmonic) * energy;
        second += static_cast<long double>(harmonic) * harmonic * energy;
    }
    if (total > 0.0L) {
        moments.centroid = static_cast<double>(first / total);
        moments.second_moment = static_cast<double>(second / total);
    }
    return moments;
}

#if FULLMAG_FEM_WITH_SLEPC
class PetscErrorHandlerScope {
public:
    bool push() noexcept
    {
        if (active_) {
            return true;
        }
        if (PetscPushErrorHandler(PetscReturnErrorHandler, nullptr) != PETSC_SUCCESS) {
            fullmag::fem::runtime::mark_petsc_slepc_process_unsafe_locked();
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

struct DensePetscResources {
    Mat matrix = nullptr;
    EPS eps = nullptr;
    Vec eigenvector_real = nullptr;
    Vec eigenvector_imag = nullptr;
    bool closed = false;

    bool close() noexcept
    {
        if (closed) {
            return true;
        }
        closed = true;
        PetscErrorCode first_error = PETSC_SUCCESS;
        if (eigenvector_imag != nullptr) {
            const PetscErrorCode code = VecDestroy(&eigenvector_imag);
            if (code != PETSC_SUCCESS && first_error == PETSC_SUCCESS) {
                first_error = code;
            }
        }
        if (eigenvector_real != nullptr) {
            const PetscErrorCode code = VecDestroy(&eigenvector_real);
            if (code != PETSC_SUCCESS && first_error == PETSC_SUCCESS) {
                first_error = code;
            }
        }
        if (eps != nullptr) {
            const PetscErrorCode code = EPSDestroy(&eps);
            if (code != PETSC_SUCCESS && first_error == PETSC_SUCCESS) {
                first_error = code;
            }
        }
        if (matrix != nullptr) {
            const PetscErrorCode code = MatDestroy(&matrix);
            if (code != PETSC_SUCCESS && first_error == PETSC_SUCCESS) {
                first_error = code;
            }
        }
        if (first_error != PETSC_SUCCESS) {
            fullmag::fem::runtime::mark_petsc_slepc_process_unsafe_locked();
            return false;
        }
        return true;
    }

    ~DensePetscResources() noexcept { (void)close(); }
};

bool initialize_slepc_locked(std::string &error)
{
    if (fullmag::fem::runtime::petsc_slepc_process_is_unsafe_locked()) {
        error = "PETSc/SLEPc process state is quarantined after an earlier failure";
        return false;
    }
    PetscBool finalized = PETSC_FALSE;
    if (PetscFinalized(&finalized) != PETSC_SUCCESS) {
        error = "PETSc finalized state could not be queried";
        return false;
    }
    if (finalized == PETSC_TRUE) {
        error = "PETSc was already finalized before Floquet-Hill EPS";
        return false;
    }
    PetscBool initialized = PETSC_FALSE;
    if (SlepcInitialized(&initialized) != PETSC_SUCCESS) {
        error = "SLEPc initialization state could not be queried";
        return false;
    }
    if (initialized == PETSC_FALSE && SlepcInitializeNoArguments() != PETSC_SUCCESS) {
        fullmag::fem::runtime::mark_petsc_slepc_process_unsafe_locked();
        error = "real SLEPc initialization failed for Floquet-Hill EPS";
        return false;
    }
    return true;
}
#endif

template <typename GeneratorScalar>
bool build_hill_matrix(
    const std::vector<GeneratorScalar> &generators,
    const std::vector<double> &phase_rad,
    std::size_t dof,
    double omega,
    std::size_t harmonics,
    std::vector<Complex> &out_matrix,
    std::string &error)
{
    const std::size_t phase_count = phase_rad.size();
    std::size_t dof_squared = 0u;
    if (!checked_product(dof, dof, dof_squared) ||
        generators.size() != phase_count * dof_squared) {
        error = "Floquet-Hill generator samples have an inconsistent shape";
        return false;
    }
    std::size_t dimension = 0u;
    std::size_t matrix_count = 0u;
    if (!checked_product(dof, 2u * harmonics + 1u, dimension) ||
        !checked_product(dimension, dimension, matrix_count)) {
        error = "Floquet-Hill matrix allocation size overflows";
        return false;
    }
    out_matrix.assign(matrix_count, Complex{});
    const std::size_t coefficient_limit = 2u * harmonics;
    std::vector<Complex> coefficients((2u * coefficient_limit + 1u) * dof_squared);
    for (std::size_t index = 0u; index <= 2u * coefficient_limit; ++index) {
        const double harmonic = static_cast<double>(index) - static_cast<double>(coefficient_limit);
        Complex *block = coefficients.data() + index * dof_squared;
        // Transform changes relative to phase zero so a constant generator
        // has exactly zero off-diagonal Fourier blocks. One exponential
        // serves the entire tangent matrix at this frequency and phase.
        for (std::size_t phase = 1u; phase < phase_count; ++phase) {
            const Complex weight = std::polar(1.0, -harmonic * phase_rad[phase]);
            const auto *sample = generators.data() + phase * dof_squared;
            for (std::size_t i = 0u; i < dof_squared; ++i) {
                block[i] += (sample[i] - generators[i]) * weight;
            }
        }
        for (std::size_t i = 0u; i < dof_squared; ++i) {
            block[i] /= static_cast<double>(phase_count);
            if (index == coefficient_limit) {
                block[i] += generators[i];
            }
        }
    }
    for (int row_harmonic = -static_cast<int>(harmonics);
         row_harmonic <= static_cast<int>(harmonics);
         ++row_harmonic) {
        const std::size_t row_mode = static_cast<std::size_t>(
            row_harmonic + static_cast<int>(harmonics));
        for (int column_harmonic = -static_cast<int>(harmonics);
             column_harmonic <= static_cast<int>(harmonics);
             ++column_harmonic) {
            const std::size_t column_mode = static_cast<std::size_t>(
                column_harmonic + static_cast<int>(harmonics));
            const int coefficient_harmonic = row_harmonic - column_harmonic;
            const std::size_t coefficient_index = static_cast<std::size_t>(
                coefficient_harmonic + static_cast<int>(coefficient_limit));
            for (std::size_t row = 0u; row < dof; ++row) {
                for (std::size_t column = 0u; column < dof; ++column) {
                    Complex value = coefficients[
                        (coefficient_index * dof + row) * dof + column];
                    if (row_harmonic == column_harmonic && row == column) {
                        value += Complex(0.0,
                            -static_cast<double>(row_harmonic) * omega);
                    }
                    const std::size_t matrix_row = row_mode * dof + row;
                    const std::size_t matrix_column = column_mode * dof + column;
                    out_matrix[matrix_row * dimension + matrix_column] = value;
                }
            }
        }
    }
    for (const Complex &value : out_matrix) {
        if (!std::isfinite(value.real()) || !std::isfinite(value.imag())) {
            error = "Floquet-Hill Fourier matrix contains a non-finite coefficient";
            return false;
        }
    }
    return true;
}

// At Gamma the phase tangent of an autonomous orbit is a nullvector.
// Its multiplier can have a Jordan chain. Dense QR on an unstructured
// matrix can split that neutral pair by O(sqrt(epsilon)) and change which
// modes make a leading-growth cut. Isolate only a numerically exact tangent.
std::vector<Complex> phase_reflector(
    const OrbitSamples &orbit,
    const TangentFrame &frame,
    const std::vector<Complex> &matrix,
    double matrix_norm,
    double omega,
    std::size_t harmonics,
    double &band_loss,
    double &phase_residual)
{
    const std::size_t dof = 2u * orbit.spin_count;
    const std::size_t dimension = dof * (2u * harmonics + 1u);
    std::vector<Complex> phase_mode(dimension);
    double total_energy = 0.0;
    for (std::size_t phase = 0u; phase < orbit.phase_count; ++phase) {
        for (std::size_t spin = 0u; spin < orbit.spin_count; ++spin) {
            const std::size_t i = phase * orbit.spin_count + spin;
            const Vec3 velocity = read_vec3(orbit.dm_dtheta_aos.data() + 3u * i);
            const double x = dot(frame.e1[i], velocity);
            const double y = dot(frame.e2[i], velocity);
            total_energy += x * x + y * y;
            for (std::size_t mode = 0u; mode <= 2u * harmonics; ++mode) {
                const double h = static_cast<double>(mode) - static_cast<double>(harmonics);
                const Complex weight = std::polar(1.0, -h * orbit.phase_rad[phase]);
                phase_mode[mode * dof + 2u * spin] += weight * x;
                phase_mode[mode * dof + 2u * spin + 1u] += weight * y;
            }
        }
    }
    const double length = vector_norm(phase_mode);
    constexpr double roundoff = 64.0 * std::numeric_limits<double>::epsilon();
    // Parseval for an unnormalized DFT. Never deflate a projection that
    // lost part of the tangent outside this harmonic band.
    if (!finite_positive(length) || !finite_positive(total_energy)) {
        return {};
    }
    band_loss = std::abs(length * length / (total_energy * orbit.phase_count) - 1.0);
    // The -i*h*omega diagonal grows with K even for an h=0 tangent.
    // Certify its physical rate on the orbit scale. Only the roundoff
    // test for isolating the block uses the matrix backward error.
    const double defect_rate = hill_residual_norm(matrix, dimension, phase_mode, {}) / length;
    phase_residual = defect_rate / omega;
    if (!(band_loss <= roundoff) || !(defect_rate <= roundoff * matrix_norm)) {
        return {};
    }
    const double first = std::abs(phase_mode.front());
    phase_mode.front() += length * (first > 0.0 ? phase_mode.front() / first : Complex{1.0, 0.0});
    const double inverse_norm = 1.0 / vector_norm(phase_mode);
    for (Complex &entry : phase_mode) {
        entry *= inverse_norm;
    }
    return phase_mode;
}

void apply_reflector(const std::vector<Complex> &u, Complex *x)
{
    Complex dot_product{};
    for (std::size_t i = 0u; i < u.size(); ++i) {
        dot_product += std::conj(u[i]) * x[i];
    }
    for (std::size_t i = 0u; i < u.size(); ++i) {
        x[i] -= 2.0 * u[i] * dot_product;
    }
}

std::vector<Complex> isolate_phase_mode(
    const std::vector<Complex> &matrix,
    const std::vector<Complex> &u)
{
    // B = H A H with H = I - 2 u u*. The first column below B00
    // consists solely of roundoff by the independent checks above.
    // Keep the computed diagonal. Do not prescribe an eigenvalue.
    const std::size_t n = u.size();
    std::vector<Complex> result = matrix;
    for (std::size_t row = 0u; row < n; ++row) {
        Complex product{};
        for (std::size_t j = 0u; j < n; ++j) {
            product += result[row * n + j] * u[j];
        }
        for (std::size_t j = 0u; j < n; ++j) {
            result[row * n + j] -= 2.0 * product * std::conj(u[j]);
        }
    }
    std::vector<Complex> column(n);
    for (std::size_t j = 0u; j < n; ++j) {
        for (std::size_t i = 0u; i < n; ++i) {
            column[i] = result[i * n + j];
        }
        apply_reflector(u, column.data());
        for (std::size_t i = 0u; i < n; ++i) {
            result[i * n + j] = j == 0u && i != 0u ? Complex{} : column[i];
        }
    }
    return result;
}

// In a conservative HBM orbit the phase line can have a Jordan chain.
// The isolated scalar block already gives its eigenpair (B00, H e0).
// Rediagonalizing the realified matrix and ranking nearly parallel copies
// by Fourier moments can lose O(sqrt(epsilon)) in the exponent even when
// the backward errors are tiny. Recover that block only for a unique match
// to an existing EPS line. Leave all raw replicas and other lines intact.
void recover_isolated_phase_line(
    const std::vector<Complex> &matrix,
    double matrix_norm,
    const std::vector<Complex> &reflector,
    Complex diagonal,
    double omega,
    double grouping_tolerance,
    double residual_tolerance,
    std::size_t dof,
    std::size_t harmonics,
    std::vector<EigenCandidate> &representatives)
{
    EigenCandidate phase{};
    phase.raw_mu = diagonal;
    phase.principal_mu = canonical_exponent(diagonal, omega);
    phase.vector.assign(reflector.size(), Complex{});
    phase.vector.front() = 1.0;
    apply_reflector(reflector, phase.vector.data());
    EigenCandidate *match = nullptr;
    for (auto &candidate : representatives) {
        if (std::abs(candidate.raw_mu - diagonal) <= grouping_tolerance &&
            shifted_hill_vector_overlap(phase, candidate, dof, harmonics, 0)) {
            if (match != nullptr) {
                return;
            }
            match = &candidate;
        }
    }
    if (match == nullptr) {
        return;
    }
    phase.relative_residual = hill_relative_residual(
        matrix, matrix_norm, reflector.size(), phase.vector, diagonal);
    if (!(phase.relative_residual <= residual_tolerance)) {
        return;
    }
    phase.outer_fraction = outer_harmonic_fraction(phase.vector, dof, harmonics);
    const HarmonicMoments moments = harmonic_moments(phase.vector, dof, harmonics);
    phase.harmonic_centroid = moments.centroid;
    phase.harmonic_second_moment = moments.second_moment;
    *match = std::move(phase);
}

// Separate the two realification channels with a large imaginary shift,
// then recover the slow frequency on the unshifted operator. The original
// EPS pair must already have passed the residual and projection checks.
void refine_separated_exponent(
    const std::vector<Complex> &action,
    const std::vector<Complex> &vector,
    double length,
    double matrix_norm,
    Complex &eigenvalue,
    double &relative_residual) noexcept
{
    Complex correction{};
    for (std::size_t i = 0u; i < vector.size(); ++i) {
        correction += std::conj(vector[i]) * (action[i] - eigenvalue * vector[i]);
    }
    const Complex proposed = eigenvalue + correction / (length * length);
    if (!std::isfinite(proposed.real()) || !std::isfinite(proposed.imag())) {
        return;
    }

    // Reuse L*v. A smaller absolute residual in exact arithmetic does not
    // guarantee a smaller measured relative residual for a non-normal L.
    long double squared = 0.0L;
    for (std::size_t i = 0u; i < vector.size(); ++i) {
        squared += std::norm(action[i] - proposed * vector[i]);
    }
    const double refined = normalized_hill_residual(
        std::sqrt(static_cast<double>(squared)), matrix_norm, length, proposed);
    if (std::isfinite(refined) && refined <= relative_residual) {
        eigenvalue = proposed;
        relative_residual = refined;
    }
}

#if FULLMAG_FEM_WITH_SLEPC && !defined(PETSC_USE_COMPLEX)
// Column j of the unitary map from the real Fourier basis to exp(i h theta)
// has entries only at j and its opposite harmonic. Keep zero in the middle,
// cosines in the negative slots and sines in the positive slots.
struct RealHarmonicColumn {
    std::size_t opposite;
    Complex diagonal;
    Complex reflected;
};

std::vector<RealHarmonicColumn> real_harmonic_basis(
    std::size_t harmonics, std::size_t dof)
{
    const double scale = std::sqrt(0.5);
    std::vector<RealHarmonicColumn> basis;
    basis.reserve((2u * harmonics + 1u) * dof);
    for (std::size_t mode = 0u; mode <= 2u * harmonics; ++mode) {
        for (std::size_t component = 0u; component < dof; ++component) {
            const std::size_t opposite = (2u * harmonics - mode) * dof + component;
            if (mode < harmonics) {
                basis.push_back({opposite, scale, scale});
            } else if (mode > harmonics) {
                basis.push_back({opposite, Complex(0.0, -scale), Complex(0.0, scale)});
            } else {
                basis.push_back({opposite, 1.0, 0.0});
            }
        }
    }
    return basis;
}

// S* L S is real at Gamma because L(-h,-k) = conj(L(h,k)). Check this
// before passing the real part to EPS. Test each entry on its local scale
// so an unrelated stiff spin cannot mask a complex field at Gamma.
bool write_real_harmonic_matrix(
    const std::vector<Complex> &matrix,
    const std::vector<RealHarmonicColumn> &basis,
    double omega,
    std::vector<PetscScalar> &column_major)
{
    const std::size_t n = basis.size();
    constexpr double tolerance = 64.0 * std::numeric_limits<double>::epsilon();
    for (std::size_t j = 0u; j < n; ++j) {
        const auto &column = basis[j];
        const auto mapped = [&](std::size_t row) {
            return matrix[row * n + j] * column.diagonal +
                matrix[row * n + column.opposite] * column.reflected;
        };
        for (std::size_t i = 0u; i < n; ++i) {
            const auto &row = basis[i];
            const Complex a = std::conj(row.diagonal) * mapped(i);
            const Complex b = std::conj(row.reflected) * mapped(row.opposite);
            const Complex value = a + b;
            if (!std::isfinite(value.real()) || !std::isfinite(value.imag()) ||
                std::abs(value.imag()) > tolerance * std::max({omega, std::abs(a), std::abs(b)})) {
                return false;
            }
            column_major[j * n + i] = value.real();
        }
    }
    return true;
}
#endif

FloquetHillStatus solve_dense_spectrum(
    const std::vector<Complex> &hill_matrix,
    std::size_t complex_dimension,
    std::size_t dof,
    std::size_t harmonics,
    double omega,
    const FloquetHillProblem &problem,
    const OrbitSamples &orbit,
    const TangentFrame &frame,
    Spectrum &out,
    std::string &error)
{
#if !FULLMAG_FEM_WITH_SLEPC
    (void)hill_matrix;
    (void)complex_dimension;
    (void)dof;
    (void)harmonics;
    (void)omega;
    (void)problem;
    error = "FEM Floquet-Hill requires the managed real PETSc/SLEPc build";
    return FloquetHillStatus::eigenproblem_failed;
#elif defined(PETSC_USE_COMPLEX)
    (void)hill_matrix;
    (void)complex_dimension;
    (void)dof;
    (void)harmonics;
    (void)omega;
    (void)problem;
    error = "FEM Floquet-Hill reference EPS requires real PETSc/SLEPc scalars";
    return FloquetHillStatus::eigenproblem_failed;
#else
    if (complex_dimension == 0u || complex_dimension > kMaximumComplexDimension ||
        hill_matrix.size() != complex_dimension * complex_dimension) {
        error = "dense realified Hill matrix exceeds its validated dimension";
        return FloquetHillStatus::eigenproblem_failed;
    }
    if (interrupted(problem)) {
        error = "Floquet-Hill solve interrupted before dense EPS initialization";
        return FloquetHillStatus::cancelled;
    }
    std::unique_lock<std::mutex> process_lock(
        fullmag::fem::runtime::petsc_slepc_process_mutex());
    if (!initialize_slepc_locked(error)) {
        return FloquetHillStatus::eigenproblem_failed;
    }
    PetscErrorHandlerScope error_handler{};
    if (!error_handler.push()) {
        error = "failed to install the non-terminating PETSc error handler";
        return FloquetHillStatus::eigenproblem_failed;
    }
    const double matrix_norm = matrix_frobenius_norm(hill_matrix);
    // At exactly Gamma the two channels describe the same real problem:
    // reversing the Fourier blocks maps conj(L_0) back to L_0. A large
    // imaginary shift here needlessly perturbs a defective neutral pair.
    // Use exact zero so arbitrarily small *signed* sectors stay distinct.
    const auto &cell_q = problem.periodic_cell_modulation_q_xyz_rad_per_m;
    const bool split_channels = problem.fixed_q_bloch &&
        (problem.periodic_cell_bloch
            ? std::any_of(cell_q.begin(), cell_q.end(), [](double q) { return q != 0.0; })
            : problem.modulation_q_rad_per_m != 0.0);
    // A real driven generator needs one copy of each physical mode.
    // Autonomous problems keep their phase-isolated realification.
    const bool real_driven = !split_channels &&
        problem.orbit_kind == FloquetHillOrbitKind::driven_2b;
    const std::size_t mode_count = 2u * harmonics + 1u;
    if (complex_dimension != dof * mode_count) {
        error = "Hill matrix has an inconsistent harmonic layout";
        return FloquetHillStatus::eigenproblem_failed;
    }
    const std::size_t real_dimension_size = real_driven ? complex_dimension : 2u * complex_dimension;
    if (real_dimension_size > static_cast<std::size_t>(std::numeric_limits<PetscInt>::max())) {
        error = "realified Hill matrix dimension exceeds PETSc integer range";
        return FloquetHillStatus::eigenproblem_failed;
    }
    const PetscInt real_dimension = static_cast<PetscInt>(real_dimension_size);
    std::vector<PetscScalar> realified(real_dimension_size * real_dimension_size, 0.0);
    const auto set_realified = [&](std::size_t row, std::size_t column, double value) {
        realified[row + column * real_dimension_size] = static_cast<PetscScalar>(value);
    };
    std::vector<Complex> reflector;
    std::vector<Complex> reversed_reflector;
    if (is_autonomous(problem) &&
        (!problem.fixed_q_bloch || problem.modulation_q_rad_per_m == 0.0)) {
        double band_loss = std::numeric_limits<double>::infinity();
        double phase_residual = std::numeric_limits<double>::infinity();
        reflector = phase_reflector(
            orbit, frame, hill_matrix, matrix_norm, omega, harmonics, band_loss, phase_residual);
        // An unrelated neutral direction can hide a nonzero phase defect.
        // Check the physical tangent in both bands, even without deflation.
        if (!(band_loss <= problem.max_outer_harmonic_fraction) ||
            !(phase_residual <= problem.hill_residual_rtol)) {
            char diagnostic[256]{};
            std::snprintf(diagnostic, sizeof(diagnostic),
                "%s phase direction failed at K=%zu: band loss=%.6e, residual=%.6e",
                problem.orbit_kind == FloquetHillOrbitKind::conservative_2a ? "2A" : "2C",
                harmonics, band_loss, phase_residual);
            error = diagnostic;
            return FloquetHillStatus::residual_rejected;
        }
        if (!reflector.empty() && !split_channels) {
            // The second channel of the realification is already stored
            // in reverse harmonic order P. Its inverse map is P conj(H) P.
            reversed_reflector.resize(complex_dimension);
            for (std::size_t j = 0u; j < complex_dimension; ++j) {
                const std::size_t reversed = (2u * harmonics - j / dof) * dof + j % dof;
                reversed_reflector[reversed] = std::conj(reflector[j]);
            }
        }
    }
    const std::vector<Complex> isolated = reflector.empty()
        ? std::vector<Complex>{} : isolate_phase_mode(hill_matrix, reflector);
    const auto &solve_matrix = reflector.empty() ? hill_matrix : isolated;
    // Realification includes both L_Q and conj(L_Q). Near Gamma their nearly
    // coincident eigenvalues can mix, leaving a tiny projection of the wrong
    // sector which still passes a residual check after normalization. Shift
    // the two channels into disjoint half-planes, including at a degeneracy.
    double separation = 0.0;
    if (split_channels) {
        double bound = omega;
        for (std::size_t row = 0u; row < complex_dimension; ++row) {
            double row_sum = 0.0;
            for (std::size_t column = 0u; column < complex_dimension; ++column) {
                row_sum += std::abs(solve_matrix[row * complex_dimension + column]);
            }
            if (!std::isfinite(row_sum)) {
                error = "fixed-Q Hill matrix has a non-finite row norm";
                return FloquetHillStatus::eigenproblem_failed;
            }
            bound = std::max(bound, row_sum);
        }
        // |Im(mu)| <= ||L_Q||_inf. Each shifted channel has a gap >= bound
        // from the real axis. No physical exponent or Fourier index changes.
        separation = 2.0 * bound;
        if (!std::isfinite(separation + bound)) {
            error = "fixed-Q Hill realification exceeds the spectral range";
            return FloquetHillStatus::eigenproblem_failed;
        }
    }
    std::vector<RealHarmonicColumn> real_basis;
    if (real_driven) {
        real_basis = real_harmonic_basis(harmonics, dof);
        if (!write_real_harmonic_matrix(solve_matrix, real_basis, omega, realified)) {
            error = "Gamma driven Hill operator is not real in the real Fourier basis";
            return FloquetHillStatus::residual_rejected;
        }
    } else {
        for (std::size_t row = 0u; row < complex_dimension; ++row) {
            for (std::size_t column = 0u; column < complex_dimension; ++column) {
                Complex value = solve_matrix[row * complex_dimension + column];
                if (row == column) {
                    value += Complex(0.0, separation);
                }
                set_realified(row, column, value.real());
                set_realified(row, column + complex_dimension, -value.imag());
                set_realified(row + complex_dimension, column, value.imag());
                set_realified(row + complex_dimension, column + complex_dimension, value.real());
            }
        }
    }

    DensePetscResources resources{};
    if (MatCreateSeqDense(PETSC_COMM_SELF, real_dimension, real_dimension,
                          realified.data(), &resources.matrix) != PETSC_SUCCESS ||
        EPSCreate(PETSC_COMM_SELF, &resources.eps) != PETSC_SUCCESS ||
        EPSSetOperators(resources.eps, resources.matrix, nullptr) != PETSC_SUCCESS ||
        EPSSetProblemType(resources.eps, EPS_NHEP) != PETSC_SUCCESS ||
        EPSSetType(resources.eps, EPSLAPACK) != PETSC_SUCCESS ||
        EPSSetTolerances(resources.eps, kRealifiedEigenTolerance, PETSC_DEFAULT) != PETSC_SUCCESS ||
        EPSSetTrueResidual(resources.eps, PETSC_TRUE) != PETSC_SUCCESS ||
        EPSSetDimensions(resources.eps, real_dimension, PETSC_DEFAULT, PETSC_DEFAULT) != PETSC_SUCCESS ||
        VecCreateSeq(PETSC_COMM_SELF, real_dimension, &resources.eigenvector_real) != PETSC_SUCCESS ||
        VecCreateSeq(PETSC_COMM_SELF, real_dimension, &resources.eigenvector_imag) != PETSC_SUCCESS) {
        error = "SLEPc EPSLAPACK setup failed for the realified non-Hermitian Hill matrix";
        return FloquetHillStatus::eigenproblem_failed;
    }
    if (interrupted(problem)) {
        error = "Floquet-Hill solve interrupted before dense EPS solve";
        return FloquetHillStatus::cancelled;
    }
    if (EPSSolve(resources.eps) != PETSC_SUCCESS) {
        error = "SLEPc EPSLAPACK failed to solve the realified non-Hermitian Hill matrix";
        return FloquetHillStatus::eigenproblem_failed;
    }
    if (interrupted(problem)) {
        error = "Floquet-Hill solve interrupted after dense EPS solve";
        return FloquetHillStatus::cancelled;
    }
    PetscInt converged = 0;
    EPSConvergedReason reason = EPS_CONVERGED_ITERATING;
    if (EPSGetConverged(resources.eps, &converged) != PETSC_SUCCESS ||
        EPSGetConvergedReason(resources.eps, &reason) != PETSC_SUCCESS ||
        reason <= EPS_CONVERGED_ITERATING || converged != real_dimension) {
        error = "SLEPc EPSLAPACK did not converge the full bounded Hill spectrum";
        return FloquetHillStatus::eigenproblem_failed;
    }
    out = {};
    out.complex_dimension = complex_dimension;
    out.harmonics = harmonics;
    out.raw_candidates.reserve(split_channels ? complex_dimension :
                               static_cast<std::size_t>(converged));
    const auto centered = [](const EigenCandidate &candidate) {
        return std::abs(candidate.harmonic_centroid) <= 0.5 + 1.0e-8;
    };
    const double spectral_tolerance = kRelativeSpectralTolerance * omega;
    std::size_t realified_phase_count = 0u;
    std::vector<Complex> unshifted_action;
    for (PetscInt index = 0; index < converged; ++index) {
        if (interrupted(problem)) {
            error = "Floquet-Hill solve interrupted while extracting dense EPS eigenpairs";
            return FloquetHillStatus::cancelled;
        }
        PetscScalar kr = 0.0;
        PetscScalar ki = 0.0;
        if (EPSGetEigenpair(resources.eps, index, &kr, &ki,
                            resources.eigenvector_real,
                            resources.eigenvector_imag) != PETSC_SUCCESS) {
            error = "SLEPc failed to return a realified Hill eigenpair";
            return FloquetHillStatus::eigenproblem_failed;
        }
        const double eigen_imag = static_cast<double>(PetscRealPart(ki));
        if (split_channels) {
            if (!std::isfinite(eigen_imag) || std::abs(eigen_imag) < 0.25 * separation) {
                error = "fixed-Q Hill realification failed to separate the two channels";
                return FloquetHillStatus::eigenproblem_failed;
            }
            if (eigen_imag < 0.0) {
                continue;
            }
        }
        Complex eigenvalue(static_cast<double>(PetscRealPart(kr)), eigen_imag - separation);
        const PetscScalar *real_values = nullptr;
        const PetscScalar *imag_values = nullptr;
        if (VecGetArrayRead(resources.eigenvector_real, &real_values) != PETSC_SUCCESS ||
            VecGetArrayRead(resources.eigenvector_imag, &imag_values) != PETSC_SUCCESS) {
            error = "SLEPc eigenvector data could not be read";
            if (real_values != nullptr) {
                VecRestoreArrayRead(resources.eigenvector_real, &real_values);
            }
            return FloquetHillStatus::eigenproblem_failed;
        }
        std::vector<Complex> z(real_dimension_size);
        for (std::size_t component = 0u; component < real_dimension_size; ++component) {
            z[component] = Complex(
                static_cast<double>(PetscRealPart(real_values[component])),
                static_cast<double>(PetscRealPart(imag_values[component])));
        }
        const PetscErrorCode restore_imag =
            VecRestoreArrayRead(resources.eigenvector_imag, &imag_values);
        const PetscErrorCode restore_real =
            VecRestoreArrayRead(resources.eigenvector_real, &real_values);
        if (restore_imag != PETSC_SUCCESS || restore_real != PETSC_SUCCESS) {
            fullmag::fem::runtime::mark_petsc_slepc_process_unsafe_locked();
            error = "SLEPc eigenvector data could not be restored after reading";
            return FloquetHillStatus::eigenproblem_failed;
        }

        const double realified_norm = vector_norm(z);
        if (!std::isfinite(realified_norm) ||
            realified_norm <= std::numeric_limits<double>::min()) {
            char diagnostic[256]{};
            std::snprintf(diagnostic, sizeof(diagnostic),
                "Floquet-Hill EPS eigenpair residual rejection: mu=(%.6e, %.6e), "
                "realified eigenvector norm=%.6e is unusable",
                eigenvalue.real(), eigenvalue.imag(), realified_norm);
            error = diagnostic;
            return FloquetHillStatus::residual_rejected;
        }
        const double projection_floor = 64.0 *
            std::numeric_limits<double>::epsilon() * realified_norm;
        // The projection floor rejects only numerically null channels. The
        // unchanged Hill residual guard below is the admission criterion; this
        // allows independent vectors in a degenerate eigenspace even when one
        // valid projection has substantially smaller norm than the other.
        std::vector<Complex> mode_plus(complex_dimension);
        std::vector<Complex> mode_minus(real_driven || split_channels ? 0u : complex_dimension);
        for (std::size_t mode = 0u; mode < mode_count; ++mode) {
            const std::size_t reversed_mode = mode_count - 1u - mode;
            for (std::size_t component = 0u; component < dof; ++component) {
                const std::size_t index = mode * dof + component;
                if (real_driven) {
                    // z can be complex. Apply S, without imposing conjugacy
                    // on the eigenvector, before testing the original L.
                    const auto &column = real_basis[index];
                    mode_plus[index] = column.diagonal * z[index] +
                        real_basis[column.opposite].reflected * z[column.opposite];
                    continue;
                }
                const Complex upper = z[index];
                const Complex lower = z[index + complex_dimension];
                mode_plus[index] = 0.5 * (upper + Complex(0.0, 1.0) * lower);
                // The second realification channel belongs to conjugate(L).
                // For a real phase-domain generator L=P*conj(L)*P, so reverse
                // its Fourier blocks before testing it against L at this same μ.
                if (!split_channels) {
                    mode_minus[reversed_mode * dof + component] =
                        0.5 * (upper - Complex(0.0, 1.0) * lower);
                }
            }
        }
        if (!reflector.empty()) {
            // Validate and publish only in the original Fourier coordinates.
            apply_reflector(reflector, mode_plus.data());
        }
        if (!reversed_reflector.empty()) {
            apply_reflector(reversed_reflector, mode_minus.data());
        }
        const double plus_norm = vector_norm(mode_plus);
        const double minus_norm = mode_minus.empty() ? 0.0 : vector_norm(mode_minus);
        double plus_residual = std::numeric_limits<double>::infinity();
        double minus_residual = std::numeric_limits<double>::infinity();
        if (plus_norm > projection_floor) {
            plus_residual = hill_relative_residual(
                hill_matrix, matrix_norm, complex_dimension, mode_plus, eigenvalue,
                split_channels ? &unshifted_action : nullptr);
        }
        if (minus_norm > projection_floor) {
            minus_residual = hill_relative_residual(
                hill_matrix, matrix_norm, complex_dimension, mode_minus, eigenvalue);
        }
        if (!std::isfinite(eigenvalue.real()) || !std::isfinite(eigenvalue.imag())) {
            continue;
        }
        const bool plus_valid = plus_norm > projection_floor &&
            std::isfinite(plus_residual) &&
            plus_residual <= problem.hill_residual_rtol;
        const bool minus_valid = minus_norm > projection_floor &&
            std::isfinite(minus_residual) &&
            minus_residual <= problem.hill_residual_rtol;
        const auto append_projected_candidate = [&](std::vector<Complex> eigenvector,
                                                    double eigenvector_norm,
                                                    double relative_residual) {
            for (Complex &value : eigenvector) {
                value /= eigenvector_norm;
            }
            EigenCandidate candidate{};
            candidate.raw_mu = eigenvalue;
            candidate.principal_mu = problem.fixed_q_bloch &&
                !problem.periodic_cell_bloch
                ? eigenvalue : canonical_exponent(eigenvalue, omega);
            candidate.vector = std::move(eigenvector);
            candidate.relative_residual = relative_residual;
            candidate.outer_fraction = outer_harmonic_fraction(
                candidate.vector, dof, harmonics);
            const HarmonicMoments moments = harmonic_moments(
                candidate.vector, dof, harmonics);
            candidate.harmonic_centroid = moments.centroid;
            candidate.harmonic_second_moment = moments.second_moment;
            out.raw_candidates.push_back(std::move(candidate));
        };
        if (split_channels) {
            // The retained eigenspace has lower = -i*upper, so its physical
            // projection must have norm ||z||/sqrt(2), well above the floor.
            if (!plus_valid || plus_norm < 0.5 * realified_norm) {
                char diagnostic[384]{};
                std::snprintf(diagnostic, sizeof(diagnostic),
                    "fixed-Q Hill projection rejected: mu=(%.6e, %.6e), "
                    "||z||=%.6e, ||p+||=%.6e, residual=%.6e (tol %.6e)",
                    eigenvalue.real(), eigenvalue.imag(), realified_norm,
                    plus_norm, plus_residual, problem.hill_residual_rtol);
                error = diagnostic;
                return FloquetHillStatus::residual_rejected;
            }
            refine_separated_exponent(unshifted_action, mode_plus, plus_norm, matrix_norm,
                                      eigenvalue, plus_residual);
            append_projected_candidate(std::move(mode_plus), plus_norm, plus_residual);
            continue;
        }
        if (!plus_valid && !minus_valid) {
            char diagnostic[512]{};
            std::snprintf(diagnostic, sizeof(diagnostic),
                "Floquet-Hill EPS eigenpair residual rejection: mu=(%.6e, %.6e), "
                "||z||=%.6e, ||p+||=%.6e residual+=%.6e, "
                "||Pq-||=%.6e residual-=%.6e, null-projection floor=%.6e, "
                "residual tolerance=%.6e",
                eigenvalue.real(), eigenvalue.imag(), realified_norm,
                plus_norm, plus_residual, minus_norm, minus_residual,
                projection_floor, problem.hill_residual_rtol);
            error = diagnostic;
            return FloquetHillStatus::residual_rejected;
        }
        const std::size_t first_projection = out.raw_candidates.size();
        if (plus_valid) {
            append_projected_candidate(
                std::move(mode_plus), plus_norm, plus_residual);
        }
        if (minus_valid) {
            append_projected_candidate(
                std::move(mode_minus), minus_norm, minus_residual);
        }
        // Count an EPS eigenvalue once, even if both projections survived.
        // Use the raw frequency so temporal copies at +/-i*omega cannot
        // inflate the algebraic count around the autonomous phase.
        if (problem.orbit_kind == FloquetHillOrbitKind::auto_oscillator_2c &&
            std::abs(eigenvalue) <= spectral_tolerance &&
            std::all_of(out.raw_candidates.begin() +
                            static_cast<std::ptrdiff_t>(first_projection),
                        out.raw_candidates.end(), centered)) {
            ++realified_phase_count;
        }
    }
    if (!resources.close()) {
        error = "PETSc/SLEPc cleanup failed after Floquet-Hill eigensolve";
        return FloquetHillStatus::eigenproblem_failed;
    }
    if (!error_handler.pop()) {
        error = "PETSc error-handler cleanup failed after Floquet-Hill eigensolve";
        return FloquetHillStatus::eigenproblem_failed;
    }
    if ((split_channels || real_driven) && out.raw_candidates.size() != complex_dimension) {
        error = "Hill solver did not recover a complete physical spectrum";
        return FloquetHillStatus::eigenproblem_failed;
    }
    if (out.raw_candidates.empty()) {
        error = "SLEPc EPSLAPACK returned no finite Hill eigenpairs";
        return FloquetHillStatus::eigenproblem_failed;
    }

    std::sort(out.raw_candidates.begin(), out.raw_candidates.end(),
        [](const EigenCandidate &left, const EigenCandidate &right) {
            if (left.principal_mu.real() != right.principal_mu.real()) {
                return left.principal_mu.real() > right.principal_mu.real();
            }
            return left.principal_mu.imag() < right.principal_mu.imag();
        });
    // Only growth ordering uses the runner's 1/s floor. Equal decay
    // rates need not imply equal frequencies or a common eigenspace.
    const double growth_tolerance = 1.0e-8 * std::max(omega, 1.0);
    if (problem.fixed_q_bloch && !problem.periodic_cell_bloch) {
        for (const EigenCandidate &candidate : out.raw_candidates) {
            const auto found = std::find_if(out.unique_candidates.begin(),
                out.unique_candidates.end(), [&](const EigenCandidate &current) {
                    return std::abs(current.raw_mu - candidate.raw_mu) <= spectral_tolerance &&
                        shifted_hill_vector_overlap(
                            current, candidate, dof, harmonics, 0);
                });
            if (found == out.unique_candidates.end()) {
                out.unique_candidates.push_back(candidate);
            }
        }
        if (!split_channels) {
            retain_independent_gamma_modes(out.unique_candidates, dof, harmonics, omega, false);
        }
        std::sort(out.unique_candidates.begin(), out.unique_candidates.end(),
            [](const EigenCandidate &left, const EigenCandidate &right) {
                if (left.raw_mu.real() != right.raw_mu.real()) {
                    return left.raw_mu.real() > right.raw_mu.real();
                }
                return left.raw_mu.imag() < right.raw_mu.imag();
            });
        for (std::size_t cluster_begin = 0u;
             cluster_begin < out.unique_candidates.size();) {
            const double cluster_max_growth =
                out.unique_candidates[cluster_begin].raw_mu.real();
            std::size_t cluster_end = cluster_begin + 1u;
            while (cluster_end < out.unique_candidates.size() &&
                   cluster_max_growth -
                       out.unique_candidates[cluster_end].raw_mu.real() <=
                       growth_tolerance) {
                ++cluster_end;
            }
            std::sort(out.unique_candidates.begin() +
                          static_cast<std::ptrdiff_t>(cluster_begin),
                      out.unique_candidates.begin() +
                          static_cast<std::ptrdiff_t>(cluster_end),
                [omega](
                    const EigenCandidate &left, const EigenCandidate &right) {
                    // Ignore roundoff in the harmonic moments when comparing
                    // growth ties at K and K+1.
                    const auto rank = [omega](
                        const EigenCandidate &candidate) {
                        constexpr double harmonic_resolution = 1.0e-8;
                        return std::array<double, 6>{
                            std::round(candidate.harmonic_second_moment / harmonic_resolution),
                            std::round(candidate.outer_fraction / harmonic_resolution),
                            std::round(std::abs(candidate.harmonic_centroid) / harmonic_resolution),
                            std::round(std::abs(candidate.raw_mu.imag()) / omega /
                                       kRelativeSpectralTolerance),
                            candidate.raw_mu.imag(), -candidate.raw_mu.real()};
                    };
                    return rank(left) < rank(right);
                });
            cluster_begin = cluster_end;
        }
        if (out.unique_candidates.empty()) {
            error = "SLEPc EPSLAPACK returned no fixed-Q Hill eigenpairs for the requested operator";
            return FloquetHillStatus::eigenproblem_failed;
        }
        return FloquetHillStatus::success;
    }
    for (const EigenCandidate &candidate : out.raw_candidates) {
        // Integer Floquet shifts move the energy centroid by an integer. Rank
        // only representatives in the centered cell |<h>| <= 1/2; retain all
        // raw candidates above for the separate +/- replica certification.
        if (!centered(candidate)) {
            continue;
        }
        auto found = std::find_if(out.unique_candidates.begin(), out.unique_candidates.end(),
            [&](const EigenCandidate &current) {
                return floquet_distance(current.principal_mu, candidate.principal_mu, omega) <=
                           spectral_tolerance &&
                    same_shifted_hill_vector(current, candidate, dof, harmonics, omega);
            });
        if (found == out.unique_candidates.end()) {
            // Preserve repeated values with independent eigenvectors. Collapse
            // only the same line after Fourier-shift alignment, including
            // duplicate realification eigenvectors and spectral replicas.
            out.unique_candidates.push_back(candidate);
        } else if (candidate.harmonic_second_moment < found->harmonic_second_moment ||
                   (candidate.harmonic_second_moment == found->harmonic_second_moment &&
                    (candidate.outer_fraction < found->outer_fraction ||
                     (candidate.outer_fraction == found->outer_fraction &&
                      candidate.relative_residual < found->relative_residual)))) {
            *found = candidate;
        }
    }
    if (!split_channels) {
        retain_independent_gamma_modes(out.unique_candidates, dof, harmonics, omega, true);
    }
    if (realified_phase_count > 2u) {
        // A second multiplier can coalesce with the neutral phase at a
        // fold of cycles. Realification contributes two copies per root.
        // If the rank test lost a direction, never substitute a faster
        // decaying mode and thereby certify transverse stability.
        std::size_t phase_modes = 0u;
        std::size_t at_or_above_phase = 0u;
        for (const auto &candidate : out.unique_candidates) {
            if (std::abs(candidate.principal_mu) <= spectral_tolerance) {
                ++phase_modes;
            }
            if (candidate.principal_mu.real() >= -spectral_tolerance) {
                ++at_or_above_phase;
            }
        }
        if (realified_phase_count > 2u * phase_modes &&
            at_or_above_phase < problem.num_exponents) {
            char diagnostic[256]{};
            std::snprintf(diagnostic, sizeof(diagnostic),
                "2C phase multiplicity unresolved at K=%zu: %zu realified roots, "
                "%zu independent modes within %.6e s^-1 of zero",
                harmonics, realified_phase_count, phase_modes, spectral_tolerance);
            error = diagnostic;
            return FloquetHillStatus::convergence_rejected;
        }
    }
    if (problem.orbit_kind == FloquetHillOrbitKind::conservative_2a && !reflector.empty()) {
        recover_isolated_phase_line(
            hill_matrix, matrix_norm, reflector, isolated.front(), omega,
            spectral_tolerance, problem.hill_residual_rtol, dof, harmonics,
            out.unique_candidates);
    }
    std::sort(out.unique_candidates.begin(), out.unique_candidates.end(),
        [](const EigenCandidate &left, const EigenCandidate &right) {
            if (left.principal_mu.real() != right.principal_mu.real()) {
                return left.principal_mu.real() > right.principal_mu.real();
            }
            return left.principal_mu.imag() < right.principal_mu.imag();
        });
    for (std::size_t cluster_begin = 0u;
         cluster_begin < out.unique_candidates.size();) {
        const double cluster_max_growth =
            out.unique_candidates[cluster_begin].principal_mu.real();
        std::size_t cluster_end = cluster_begin + 1u;
        while (cluster_end < out.unique_candidates.size() &&
               cluster_max_growth -
                   out.unique_candidates[cluster_end].principal_mu.real() <=
                   growth_tolerance) {
            ++cluster_end;
        }
        // Within a numerical growth tie, avoid privileging tiny raw-Re noise
        // as a physical rank. Principal Im(mu) is the deterministic tie-break;
        // exact ties then use descending Re(mu).
        std::sort(out.unique_candidates.begin() +
                      static_cast<std::ptrdiff_t>(cluster_begin),
                  out.unique_candidates.begin() + static_cast<std::ptrdiff_t>(cluster_end),
            [](const EigenCandidate &left, const EigenCandidate &right) {
                if (left.principal_mu.imag() != right.principal_mu.imag()) {
                    return left.principal_mu.imag() < right.principal_mu.imag();
                }
                return left.principal_mu.real() > right.principal_mu.real();
            });
        cluster_begin = cluster_end;
    }
    return FloquetHillStatus::success;
#endif
}

double replica_shift_error(
    const Spectrum &spectrum,
    const EigenCandidate &candidate,
    std::size_t dof,
    std::size_t harmonics,
    double omega,
    double relative_tolerance)
{
    double best_plus = std::numeric_limits<double>::infinity();
    double best_minus = std::numeric_limits<double>::infinity();
    const Complex plus_target = candidate.raw_mu + Complex(0.0, omega);
    const Complex minus_target = candidate.raw_mu - Complex(0.0, omega);
    double plus_span_error = 0.0;
    double minus_span_error = 0.0;
    std::vector<const EigenCandidate *> plus_span_candidates;
    std::vector<const EigenCandidate *> minus_span_candidates;
    for (const EigenCandidate &replica : spectrum.raw_candidates) {
        const double plus_error = relative_complex_distance(replica.raw_mu, plus_target, omega);
        if (plus_error < best_plus &&
            shifted_hill_vector_overlap(candidate, replica, dof, harmonics, 1)) {
            best_plus = plus_error;
        }
        if (plus_error <= relative_tolerance) {
            plus_span_candidates.push_back(&replica);
            plus_span_error = std::max(plus_span_error, plus_error);
        }
        const double minus_error = relative_complex_distance(replica.raw_mu, minus_target, omega);
        if (minus_error < best_minus &&
            shifted_hill_vector_overlap(candidate, replica, dof, harmonics, -1)) {
            best_minus = minus_error;
        }
        if (minus_error <= relative_tolerance) {
            minus_span_candidates.push_back(&replica);
            minus_span_error = std::max(minus_span_error, minus_error);
        }
    }
    if (best_plus > relative_tolerance &&
        shifted_hill_vector_in_subspace(
            candidate, plus_span_candidates, dof, harmonics, 1)) {
        best_plus = std::min(best_plus, plus_span_error);
    }
    if (best_minus > relative_tolerance &&
        shifted_hill_vector_in_subspace(
            candidate, minus_span_candidates, dof, harmonics, -1)) {
        best_minus = std::min(best_minus, minus_span_error);
    }
    return std::max(best_plus, best_minus);
}

double polarization_vector_mismatch(
    const EigenCandidate &coarse,
    const EigenCandidate &refined,
    std::size_t dof,
    std::size_t coarse_harmonics,
    std::size_t refined_harmonics,
    long long harmonic_shift = 0)
{
    const std::size_t coarse_modes = 2u * coarse_harmonics + 1u;
    const std::size_t refined_modes = 2u * refined_harmonics + 1u;
    if (coarse.vector.size() != dof * coarse_modes ||
        refined.vector.size() != dof * refined_modes) {
        return 1.0;
    }
    long double coarse_norm = 0.0L;
    long double refined_norm = 0.0L;
    long double coarse_common_norm = 0.0L;
    long double refined_common_norm = 0.0L;
    Complex overlap{};
    for (int harmonic = -static_cast<int>(coarse_harmonics);
         harmonic <= static_cast<int>(coarse_harmonics); ++harmonic) {
        const long long refined_harmonic = static_cast<long long>(harmonic) - harmonic_shift;
        if (refined_harmonic < -static_cast<long long>(refined_harmonics) ||
            refined_harmonic > static_cast<long long>(refined_harmonics)) {
            continue;
        }
        const std::size_t coarse_mode = static_cast<std::size_t>(
            harmonic + static_cast<int>(coarse_harmonics));
        const std::size_t refined_mode = static_cast<std::size_t>(
            refined_harmonic + static_cast<long long>(refined_harmonics));
        for (std::size_t component = 0u; component < dof; ++component) {
            const Complex a = coarse.vector[coarse_mode * dof + component];
            const Complex b = refined.vector[refined_mode * dof + component];
            overlap += std::conj(a) * b;
            coarse_common_norm += std::norm(a);
            refined_common_norm += std::norm(b);
        }
    }
    for (const Complex &value : coarse.vector) {
        coarse_norm += std::norm(value);
    }
    for (const Complex &value : refined.vector) {
        refined_norm += std::norm(value);
    }
    if (!std::isfinite(coarse_norm) || !std::isfinite(refined_norm) ||
        !std::isfinite(coarse_common_norm) || !std::isfinite(refined_common_norm) ||
        !std::isfinite(overlap.real()) || !std::isfinite(overlap.imag()) ||
        coarse_norm <= 0.0L || refined_norm <= 0.0L ||
        coarse_common_norm <= 0.0L || refined_common_norm <= 0.0L ||
        coarse_common_norm / coarse_norm < 0.5L ||
        refined_common_norm / refined_norm < 0.5L) {
        return 1.0;
    }
    const long double correlation_squared = std::norm(overlap) /
        (coarse_common_norm * refined_common_norm);
    if (!std::isfinite(correlation_squared) || correlation_squared < 0.0L) {
        return 1.0;
    }
    const long double correlation = std::sqrt(correlation_squared);
    if (!std::isfinite(correlation)) {
        return 1.0;
    }
    return std::clamp(1.0 - static_cast<double>(correlation), 0.0, 1.0);
}

double basis_invariant_subspace_mismatch(
    const std::vector<std::vector<Complex>> &left_basis,
    const std::vector<std::vector<Complex>> &right_basis)
{
    if (left_basis.empty() || left_basis.size() != right_basis.size() ||
        left_basis.front().empty()) {
        return 1.0;
    }
    const std::size_t dimension = left_basis.front().size();
    const auto orthonormalize = [dimension](
        const std::vector<std::vector<Complex>> &basis) {
        std::vector<std::vector<Complex>> orthonormal;
        orthonormal.reserve(basis.size());
        for (const auto &input : basis) {
            // Every previously selected direction must remain independent
            // after restriction to the common K and K+1 Fourier band.
            if (input.size() != dimension ||
                !append_independent_column(orthonormal, input)) {
                return std::vector<std::vector<Complex>>{};
            }
        }
        return orthonormal;
    };
    const std::vector<std::vector<Complex>> left = orthonormalize(left_basis);
    const std::vector<std::vector<Complex>> right = orthonormalize(right_basis);
    if (left.empty() || left.size() != left_basis.size() ||
        right.size() != right_basis.size() || left.size() != right.size()) {
        return 1.0;
    }

    // ||P_left - P_right||_F^2 / (2 * rank) = 1 - tr(P_left P_right) / rank.
    // The overlap trace is the sum of squared cross-basis inner products and is
    // invariant to unitary rotations within either degenerate eigenspace.
    long double overlap_norm_squared = 0.0L;
    for (const std::vector<Complex> &left_vector : left) {
        for (const std::vector<Complex> &right_vector : right) {
            Complex coefficient{};
            for (std::size_t index = 0u; index < dimension; ++index) {
                coefficient += std::conj(left_vector[index]) * right_vector[index];
            }
            if (!std::isfinite(coefficient.real()) || !std::isfinite(coefficient.imag())) {
                return 1.0;
            }
            overlap_norm_squared += std::norm(coefficient);
        }
    }
    if (!std::isfinite(overlap_norm_squared)) {
        return 1.0;
    }
    const double overlap_fraction = std::clamp(
        static_cast<double>(overlap_norm_squared / left.size()), 0.0, 1.0);
    if (!std::isfinite(overlap_fraction)) {
        return 1.0;
    }
    return 1.0 - overlap_fraction;
}

std::vector<std::size_t> spectral_cluster_indices(
    const Spectrum &spectrum,
    const EigenCandidate &center,
    double omega,
    bool temporal_replicas)
{
    const double spectral_tolerance = kRelativeSpectralTolerance * omega;
    std::vector<std::size_t> indices;
    for (std::size_t index = 0u; index < spectrum.unique_candidates.size(); ++index) {
        const EigenCandidate &candidate = spectrum.unique_candidates[index];
        const bool same_cluster = temporal_replicas
            ? floquet_distance(candidate.principal_mu, center.principal_mu, omega) <=
                spectral_tolerance
            : std::abs(candidate.raw_mu - center.raw_mu) <= spectral_tolerance;
        if (same_cluster) {
            indices.push_back(index);
        }
    }
    return indices;
}

// Only shifts that leave a common harmonic can contribute to the
// overlap. Check the bound before converting an arbitrary frequency
// difference to an integer, including for very small drive frequencies.
bool common_harmonic_shift(
    Complex reference,
    Complex candidate,
    double omega,
    std::size_t maximum,
    long long &shift)
{
    const double offset = std::round((candidate.imag() - reference.imag()) / omega);
    if (!(std::abs(offset) <= static_cast<double>(maximum))) {
        return false;
    }
    shift = static_cast<long long>(offset);
    return true;
}

double polarization_cluster_mismatch(
    const Spectrum &coarse,
    const std::vector<std::size_t> &coarse_indices,
    const Spectrum &refined,
    const std::vector<std::size_t> &refined_indices,
    std::size_t dof,
    double omega,
    bool temporal_replicas)
{
    if (coarse_indices.empty() || coarse_indices.size() != refined_indices.size() ||
        coarse_indices.front() >= coarse.unique_candidates.size() ||
        refined_indices.front() >= refined.unique_candidates.size()) {
        return 1.0;
    }
    const auto &first = coarse.unique_candidates[coarse_indices.front()];
    const auto &second = refined.unique_candidates[refined_indices.front()];
    if (coarse_indices.size() == 1u) {
        long long shift = 0;
        if (temporal_replicas && !common_harmonic_shift(first.raw_mu, second.raw_mu,
                omega, coarse.harmonics + refined.harmonics, shift)) {
            return 1.0;
        }
        return polarization_vector_mismatch(
            first, second, dof, coarse.harmonics, refined.harmonics, shift);
    }

    // Each raw representative is a finite Fourier window. Align the two
    // folded centers before rounding inter-window shifts, so all members
    // of a multiplet use the same branch even at a zone boundary.
    struct Band {
        const EigenCandidate *mode;
        double frequency;
        std::size_t harmonics;
        bool refined;
        std::size_t center;
    };
    const double offset = temporal_replicas
        ? std::remainder(second.principal_mu.imag() - first.principal_mu.imag(), omega)
        : 0.0;
    std::vector<Band> bands;
    bands.reserve(2u * coarse_indices.size());
    const auto add_bands = [&](const Spectrum &spectrum,
                               const std::vector<std::size_t> &indices, bool is_refined) {
        for (const std::size_t index : indices) {
            if (index >= spectrum.unique_candidates.size()) {
                return false;
            }
            const auto &mode = spectrum.unique_candidates[index];
            const double frequency = temporal_replicas
                ? mode.raw_mu.imag() - (is_refined ? offset : 0.0) : 0.0;
            if (!std::isfinite(frequency) ||
                mode.vector.size() != dof * (2u * spectrum.harmonics + 1u)) {
                return false;
            }
            bands.push_back({&mode, frequency, spectrum.harmonics, is_refined, 0u});
        }
        return true;
    };
    if (!add_bands(coarse, coarse_indices, false) || !add_bands(refined, refined_indices, true)) {
        return 1.0;
    }
    std::sort(bands.begin(), bands.end(), [](const Band &a, const Band &b) {
        return a.frequency < b.frequency;
    });
    // Clamp only empty gaps. Coordinates count occupied slots, never an
    // unbounded Floquet zone index, even for arbitrarily slow orbits.
    const std::size_t radius = std::max(coarse.harmonics, refined.harmonics);
    bands.front().center = radius;
    for (std::size_t i = 1u; i < bands.size(); ++i) {
        const double gap = std::round((bands[i].frequency - bands[i - 1u].frequency) / omega);
        bands[i].center = bands[i - 1u].center + static_cast<std::size_t>(
            std::min(gap, static_cast<double>(2u * radius + 1u)));
    }

    // Intersect the two unions of windows. Overlapping bands share each
    // physical harmonic exactly once. Disjoint carriers remain orthogonal.
    std::vector<std::size_t> slots(bands.back().center + radius + 1u, 0u);
    for (const auto &band : bands) {
        for (std::size_t slot = band.center - band.harmonics;
             slot <= band.center + band.harmonics; ++slot) {
            slots[slot] |= band.refined ? 2u : 1u;
        }
    }
    std::size_t common_modes = 0u;
    for (auto &slot : slots) {
        slot = slot == 3u ? ++common_modes : 0u;
    }
    if (common_modes == 0u) {
        return 1.0;
    }
    std::vector<std::vector<Complex>> coarse_basis;
    std::vector<std::vector<Complex>> refined_basis;
    for (const auto &band : bands) {
        const auto &input = band.mode->vector;
        std::vector<Complex> aligned(common_modes * dof);
        long double full_norm_squared = 0.0L;
        long double common_norm_squared = 0.0L;
        for (std::size_t i = 0u; i < input.size(); ++i) {
            const auto slot = slots[band.center - band.harmonics + i / dof];
            const double power = std::norm(input[i]);
            full_norm_squared += power;
            if (slot != 0u) {
                aligned[(slot - 1u) * dof + i % dof] = input[i];
                common_norm_squared += power;
            }
        }
        if (!std::isfinite(full_norm_squared) || !(full_norm_squared > 0.0L) ||
            common_norm_squared < 0.5L * full_norm_squared) {
            return 1.0;
        }
        (band.refined ? refined_basis : coarse_basis).push_back(std::move(aligned));
    }
    return basis_invariant_subspace_mismatch(coarse_basis, refined_basis);
}

struct SpectralCluster {
    // All neighbors enter the subspace comparison, including the rest of
    // a multiplet cut by the leading-N boundary. Only leading modes can
    // participate in the assignment.
    std::vector<std::size_t> members;
    std::vector<std::size_t> leading;
};

std::vector<SpectralCluster> leading_spectral_clusters(
    const Spectrum &spectrum,
    std::size_t count,
    double omega,
    bool temporal_replicas)
{
    std::vector<SpectralCluster> clusters;
    clusters.reserve(count);
    for (std::size_t i = 0u; i < count; ++i) {
        auto members = spectral_cluster_indices(spectrum,
            spectrum.unique_candidates[i], omega, temporal_replicas);
        // Tolerance neighborhoods can overlap without being identical.
        // Reuse a result only when both index sets agree exactly.
        auto found = std::find_if(clusters.begin(), clusters.end(),
            [&](const SpectralCluster &cluster) { return cluster.members == members; });
        if (found == clusters.end()) {
            clusters.push_back({std::move(members), {i}});
        } else {
            found->leading.push_back(i);
        }
    }
    return clusters;
}

struct SpectrumMatch {
    std::size_t refined_index;
    double refinement_error;
};

std::vector<SpectrumMatch> minimum_cost_spectrum_matching(
    const Spectrum &coarse,
    const Spectrum &refined,
    std::size_t count,
    double omega,
    bool temporal_replicas)
{
    // Each augmenting path can revisit many pairs. Evaluate the physical
    // costs once. The assignment uses a sum, the certificate a maximum.
    // The refined dense limit (2*K+3)*dof <= 512 bounds count by 102.
    struct Cost {
        double total;
        double refinement_error;
    };
    std::vector<Cost> costs(count * count);
    for (std::size_t i = 0u; i < count; ++i) {
        const auto &a = coarse.unique_candidates[i];
        for (std::size_t j = 0u; j < count; ++j) {
            const auto &b = refined.unique_candidates[j];
            const double distance = temporal_replicas
                ? floquet_distance(a.principal_mu, b.principal_mu, omega)
                : std::abs(a.raw_mu - b.raw_mu);
            // Compare rates and polarizations on the same dimensionless
            // scale in finite samples, periodic cells and traveling waves.
            const double relative = distance / omega;
            costs[i * count + j] = {relative, relative};
        }
    }
    const auto left = leading_spectral_clusters(coarse, count, omega, temporal_replicas);
    const auto right = leading_spectral_clusters(refined, count, omega, temporal_replicas);
    const std::size_t dof = coarse.complex_dimension / (2u * coarse.harmonics + 1u);
    for (const auto &a : left) {
        for (const auto &b : right) {
            const double mismatch = polarization_cluster_mismatch(
                coarse, a.members, refined, b.members, dof, omega, temporal_replicas);
            for (std::size_t i : a.leading) {
                for (std::size_t j : b.leading) {
                    auto &cost = costs[i * count + j];
                    cost.total += mismatch;
                    cost.refinement_error = std::max(cost.refinement_error, mismatch);
                }
            }
        }
    }

    // Hungarian assignment over the same leading-N sets. This permits
    // numerical ordering changes inside a close cluster without allowing a
    // coarse mode to match a refined candidate below the requested boundary.
    std::vector<double> row_potential(count + 1u, 0.0);
    std::vector<double> column_potential(count + 1u, 0.0);
    std::vector<std::size_t> row_at_column(count + 1u, 0u);
    std::vector<std::size_t> previous_column(count + 1u, 0u);
    for (std::size_t row = 1u; row <= count; ++row) {
        row_at_column[0] = row;
        std::size_t current_column = 0u;
        std::vector<double> best_delta(count + 1u,
                                       std::numeric_limits<double>::infinity());
        std::vector<bool> column_used(count + 1u, false);
        do {
            column_used[current_column] = true;
            const std::size_t current_row = row_at_column[current_column];
            double delta = std::numeric_limits<double>::infinity();
            std::size_t next_column = 0u;
            for (std::size_t column = 1u; column <= count; ++column) {
                if (column_used[column]) {
                    continue;
                }
                const auto &cost = costs[(current_row - 1u) * count + column - 1u];
                const double reduced_cost = cost.total - row_potential[current_row] -
                    column_potential[column];
                if (reduced_cost < best_delta[column]) {
                    best_delta[column] = reduced_cost;
                    previous_column[column] = current_column;
                }
                if (best_delta[column] < delta) {
                    delta = best_delta[column];
                    next_column = column;
                }
            }
            if (!std::isfinite(delta) || next_column == 0u) {
                return {};
            }
            for (std::size_t column = 0u; column <= count; ++column) {
                if (column_used[column]) {
                    row_potential[row_at_column[column]] += delta;
                    column_potential[column] -= delta;
                } else {
                    best_delta[column] -= delta;
                }
            }
            current_column = next_column;
        } while (row_at_column[current_column] != 0u);

        do {
            const std::size_t next_column = previous_column[current_column];
            row_at_column[current_column] = row_at_column[next_column];
            current_column = next_column;
        } while (current_column != 0u);
    }

    std::vector<SpectrumMatch> matching(count, {count, 0.0});
    for (std::size_t column = 1u; column <= count; ++column) {
        const std::size_t row = row_at_column[column];
        if (row == 0u || row > count || matching[row - 1u].refined_index != count) {
            return {};
        }
        const auto &cost = costs[(row - 1u) * count + column - 1u];
        matching[row - 1u] = {column - 1u, cost.refinement_error};
    }
    return matching;
}

struct GoldstoneDiagnostic {
    double multiplier_distance = std::numeric_limits<double>::infinity();
    Complex closest_principal_mu{};
};

GoldstoneDiagnostic goldstone_distance(
    const Spectrum &spectrum,
    double omega,
    bool fixed_q_raw_cell = false)
{
    GoldstoneDiagnostic diagnostic{};
    for (const EigenCandidate &candidate : spectrum.unique_candidates) {
        if (fixed_q_raw_cell && !(std::abs(candidate.raw_mu.imag()) < 0.5 * omega)) {
            continue;
        }
        const Complex mu = fixed_q_raw_cell
            ? candidate.raw_mu : candidate.principal_mu;
        const double log_magnitude = kTwoPi * mu.real() / omega;
        if (log_magnitude > 700.0) {
            continue;
        }
        const Complex multiplier = std::exp(kTwoPi * mu / omega);
        const double distance = std::abs(multiplier - Complex(1.0, 0.0));
        if (distance < diagnostic.multiplier_distance) {
            diagnostic.multiplier_distance = distance;
            diagnostic.closest_principal_mu = mu;
        }
    }
    return diagnostic;
}

} // namespace

double detail::floquet_hill_subspace_mismatch(
    const std::vector<std::vector<std::complex<double>>> &left_basis,
    const std::vector<std::vector<std::complex<double>>> &right_basis)
{
    return basis_invariant_subspace_mismatch(left_basis, right_basis);
}

FloquetHillStatus solve_floquet_hill(
    const FloquetHillProblem &problem,
    FloquetHillResult *out_result,
    char *error_message,
    std::size_t error_capacity) noexcept
{
    if (out_result == nullptr) {
        write_error(error_message, error_capacity,
                    "Floquet-Hill requires a result object");
        return FloquetHillStatus::invalid_input;
    }
    *out_result = {};
    try {
        if (interrupted(problem)) {
            write_error(error_message, error_capacity, "Floquet-Hill solve interrupted");
            return FloquetHillStatus::cancelled;
        }
        std::size_t operator_phase_count = 0u;
        std::size_t dof = 0u;
        std::string error;
        if (!validate_problem(problem, operator_phase_count, dof, error)) {
            write_error(error_message, error_capacity, error);
            return FloquetHillStatus::invalid_input;
        }
#if !FULLMAG_FEM_WITH_SLEPC
        write_error(error_message, error_capacity,
                    "FEM Floquet-Hill requires the managed real PETSc/SLEPc build");
        return FloquetHillStatus::eigenproblem_failed;
#elif defined(PETSC_USE_COMPLEX)
        write_error(error_message, error_capacity,
                    "FEM Floquet-Hill reference EPS requires real PETSc/SLEPc scalars");
        return FloquetHillStatus::eigenproblem_failed;
#else
        FloquetHillResult result{};
        result.phase_count = problem.phase_count;
        result.operator_phase_count = operator_phase_count;
        result.spin_count = problem.spin_count;
        result.hill_harmonics = problem.hill_harmonics;
        result.refinement_hill_harmonics = problem.hill_harmonics + 1u;
        result.exponent_count = problem.num_exponents;
        result.complex_matrix_dimension = dof *
            (2u * result.refinement_hill_harmonics + 1u);
        result.field_sample_count = problem.periodic_cell_bloch
            ? (1u + 2u * dof) * operator_phase_count
            : problem.fixed_q_bloch
                ? (1u + result.complex_matrix_dimension) *
                    operator_phase_count
                : (4u * problem.spin_count + 1u) * operator_phase_count;
        if (problem.fixed_q_bloch) {
            result.replica_shift_relative_error = -1.0;
        }

        OrbitSamples orbit{};
        if (!interpolate_orbit(problem, operator_phase_count, orbit,
                               result.maximum_unit_norm_error, error)) {
            write_error(error_message, error_capacity, error);
            return FloquetHillStatus::residual_rejected;
        }
        std::vector<double> base_field;
        std::vector<double> base_torque;
        if (!evaluate_field(
                problem, orbit.phase_rad, orbit.m_aos, base_field, base_torque, error)) {
            write_error(error_message, error_capacity, error);
            return FloquetHillStatus::callback_failed;
        }
        if (!certify_orbit_residual(
                problem, orbit, base_field, base_torque, result.relative_gilbert_residual)) {
            write_error(error_message, error_capacity,
                        "Floquet-Hill full Gilbert orbit residual is non-finite");
            return FloquetHillStatus::residual_rejected;
        }
        result.orbit_residual_valid = result.relative_gilbert_residual <=
            problem.orbit_residual_rtol;
        if (!result.orbit_residual_valid) {
            char diagnostic[192]{};
            std::snprintf(diagnostic, sizeof(diagnostic),
                "saved FEM orbit fails independent full Gilbert residual certification: "
                "%.6e exceeds %.6e", result.relative_gilbert_residual, problem.orbit_residual_rtol);
            write_error(error_message, error_capacity, diagnostic);
            return FloquetHillStatus::residual_rejected;
        }

        TangentFrame frame{};
        if (!build_periodic_tangent_frame(orbit, frame, error)) {
            write_error(error_message, error_capacity, error);
            return FloquetHillStatus::residual_rejected;
        }
        std::vector<Complex> periodic_generator_by_phase;
        if (problem.periodic_cell_bloch &&
            !assemble_periodic_cell_generator(
                problem, orbit, frame, base_field,
                periodic_generator_by_phase, error)) {
            write_error(error_message, error_capacity, error);
            if (error.find("interrupted") != std::string::npos) {
                return FloquetHillStatus::cancelled;
            }
            return FloquetHillStatus::callback_failed;
        }

        std::vector<double> generators;
        if (!problem.fixed_q_bloch &&
            !assemble_tangent_generators(
                problem, orbit, frame, base_field, base_torque, generators, error)) {
            write_error(error_message, error_capacity, error);
            if (error.find("interrupted") != std::string::npos) {
                return FloquetHillStatus::cancelled;
            }
            return FloquetHillStatus::callback_failed;
        }
        if (interrupted(problem)) {
            write_error(error_message, error_capacity, "Floquet-Hill solve interrupted");
            return FloquetHillStatus::cancelled;
        }

        Spectrum requested_spectrum{};
        Spectrum refined_spectrum{};
        // Both truncations use identical field operators and the same
        // phase grid. The coarse Galerkin matrix is the central principal
        // block of the refined matrix in all three formulations.
        const std::size_t high = result.refinement_hill_harmonics;
        const double omega = problem.angular_frequency_rad_s;
        std::vector<Complex> refined_matrix;
        bool assembled = false;
        if (problem.periodic_cell_bloch) {
            assembled = build_hill_matrix(periodic_generator_by_phase, orbit.phase_rad,
                                          dof, omega, high, refined_matrix, error);
        } else if (problem.fixed_q_bloch) {
            assembled = assemble_fixed_q_hill_matrix(
                problem, orbit, frame, base_field, high, refined_matrix, error);
        } else {
            assembled = build_hill_matrix(
                generators, orbit.phase_rad, dof, omega, high, refined_matrix, error);
        }
        if (!assembled) {
            write_error(error_message, error_capacity, error);
            return error.find("interrupted") != std::string::npos
                ? FloquetHillStatus::cancelled : FloquetHillStatus::eigenproblem_failed;
        }
        FloquetHillStatus status;
        {
            const std::size_t n = result.complex_matrix_dimension;
            const std::size_t m = n - 2u * dof;
            std::vector<Complex> coarse(m * m);
            for (std::size_t row = 0u; row < m; ++row) {
                std::copy_n(refined_matrix.data() + (row + dof) * n + dof, m,
                            coarse.data() + row * m);
            }
            status = solve_dense_spectrum(coarse, m, dof, problem.hill_harmonics,
                omega, problem, orbit, frame, requested_spectrum, error);
        }
        if (status == FloquetHillStatus::success) {
            status = solve_dense_spectrum(refined_matrix, result.complex_matrix_dimension,
                dof, high, omega, problem, orbit, frame, refined_spectrum, error);
        }
        if (status != FloquetHillStatus::success) {
            write_error(error_message, error_capacity, error);
            if (status == FloquetHillStatus::residual_rejected ||
                status == FloquetHillStatus::convergence_rejected) {
                *out_result = result;
            }
            return status;
        }
        if (requested_spectrum.unique_candidates.size() < problem.num_exponents ||
            refined_spectrum.unique_candidates.size() < problem.num_exponents) {
            char diagnostic[256]{};
            std::snprintf(diagnostic, sizeof(diagnostic),
                problem.fixed_q_bloch
                    ? "fixed-Q Floquet-Hill raw spectrum has insufficient independent modes: K=%zu/%zu, K+1=%zu/%zu"
                    : "Floquet-Hill centered spectrum has insufficient independent modes: K=%zu/%zu, K+1=%zu/%zu",
                requested_spectrum.unique_candidates.size(), problem.num_exponents,
                refined_spectrum.unique_candidates.size(), problem.num_exponents);
            write_error(error_message, error_capacity, diagnostic);
            *out_result = result;
            return FloquetHillStatus::convergence_rejected;
        }
        // Both spectra group near-equal growth rates using the same numeric
        // tolerance and order each whole cluster by principal Im(mu), then Re
        // for exact ties. One-to-one K+1 assignment uses only these leading-N
        // candidates, so modes from lower growth clusters cannot substitute.
        result.maximum_hill_relative_residual = 0.0;
        result.maximum_outer_harmonic_fraction = 0.0;
        result.spectrum_refinement_relative_error = 0.0;
        const bool raw_q_bloch = problem.fixed_q_bloch && !problem.periodic_cell_bloch;
        result.replica_shift_relative_error = raw_q_bloch ? -1.0 : 0.0;
        const auto refined_matching = minimum_cost_spectrum_matching(
            requested_spectrum, refined_spectrum, problem.num_exponents,
            omega, !raw_q_bloch);
        if (refined_matching.size() != problem.num_exponents) {
            write_error(error_message, error_capacity,
                        "Floquet-Hill K+1 leading spectrum could not be matched one-to-one");
            return FloquetHillStatus::convergence_rejected;
        }
        std::vector<bool> refined_candidate_used(problem.num_exponents, false);
        for (std::size_t index = 0u; index < problem.num_exponents; ++index) {
            const std::size_t refined_index = refined_matching[index].refined_index;
            if (refined_index >= problem.num_exponents ||
                refined_candidate_used[refined_index]) {
                write_error(error_message, error_capacity,
                            "Floquet-Hill K+1 leading candidate was unmatched or reused");
                return FloquetHillStatus::convergence_rejected;
            }
            refined_candidate_used[refined_index] = true;
            const EigenCandidate &refined =
                refined_spectrum.unique_candidates[refined_index];
            result.spectrum_refinement_relative_error = std::max(
                result.spectrum_refinement_relative_error,
                refined_matching[index].refinement_error);
            result.maximum_hill_relative_residual = std::max(
                result.maximum_hill_relative_residual, refined.relative_residual);
            result.maximum_outer_harmonic_fraction = std::max(
                result.maximum_outer_harmonic_fraction, refined.outer_fraction);
            if (!raw_q_bloch) {
                result.replica_shift_relative_error = std::max(
                    result.replica_shift_relative_error,
                    replica_shift_error(refined_spectrum, refined,
                                        2u * orbit.spin_count,
                                        refined_spectrum.harmonics,
                                        problem.angular_frequency_rad_s,
                                        problem.replica_shift_rtol));
            }
            const Complex output_mu = raw_q_bloch
                ? refined.raw_mu : refined.principal_mu;
            const Complex multiplier = std::exp(
                kTwoPi * output_mu / problem.angular_frequency_rad_s);
            if (!std::isfinite(multiplier.real()) || !std::isfinite(multiplier.imag())) {
                write_error(error_message, error_capacity,
                            "Floquet-Hill multiplier is not representable in FP64");
                return FloquetHillStatus::residual_rejected;
            }
            result.exponents_s_inv.push_back(output_mu);
            result.multipliers.push_back(multiplier);
        }
        if (std::find(refined_candidate_used.begin(), refined_candidate_used.end(), false) !=
            refined_candidate_used.end()) {
            write_error(error_message, error_capacity,
                        "Floquet-Hill K+1 leading spectrum contains an unmatched candidate");
            return FloquetHillStatus::convergence_rejected;
        }
        result.hill_residual_valid =
            std::isfinite(result.maximum_hill_relative_residual) &&
            result.maximum_hill_relative_residual <= problem.hill_residual_rtol;
        result.replica_convergence_valid =
            std::isfinite(result.spectrum_refinement_relative_error) &&
            result.spectrum_refinement_relative_error <= problem.replica_convergence_rtol &&
            std::isfinite(result.maximum_outer_harmonic_fraction) &&
            result.maximum_outer_harmonic_fraction <= problem.max_outer_harmonic_fraction;
        result.replica_shift_valid = !raw_q_bloch &&
            std::isfinite(result.replica_shift_relative_error) &&
            result.replica_shift_relative_error <= problem.replica_shift_rtol;
        if (is_autonomous(problem) &&
            (!problem.fixed_q_bloch || problem.modulation_q_rad_per_m == 0.0)) {
            result.goldstone_checked = true;
            const GoldstoneDiagnostic goldstone = goldstone_distance(
                refined_spectrum, problem.angular_frequency_rad_s,
                problem.fixed_q_bloch);
            result.goldstone_multiplier_distance = goldstone.multiplier_distance;
            result.goldstone_valid = std::isfinite(result.goldstone_multiplier_distance) &&
                result.goldstone_multiplier_distance <= problem.goldstone_multiplier_tol;
        }
        if (!result.hill_residual_valid) {
            char diagnostic[256]{};
            std::snprintf(diagnostic, sizeof(diagnostic),
                "Floquet-Hill eigenpair residual %.6e exceeds tolerance %.6e "
                "(K=%zu K+1=%zu requested=%zu)",
                result.maximum_hill_relative_residual, problem.hill_residual_rtol,
                result.hill_harmonics, result.refinement_hill_harmonics,
                problem.num_exponents);
            write_error(error_message, error_capacity, diagnostic);
            *out_result = result;
            return FloquetHillStatus::residual_rejected;
        }
        if (!result.replica_convergence_valid ||
            (!raw_q_bloch && !result.replica_shift_valid)) {
            char diagnostic[320]{};
            std::snprintf(diagnostic, sizeof(diagnostic),
                "Floquet-Hill spectrum certification failed: K/K+1 relative error=%.6e "
                "(tol %.6e), replica shift=%.6e (tol %.6e), edge fraction=%.6e (tol %.6e)",
                result.spectrum_refinement_relative_error,
                problem.replica_convergence_rtol,
                result.replica_shift_relative_error, problem.replica_shift_rtol,
                result.maximum_outer_harmonic_fraction,
                problem.max_outer_harmonic_fraction);
            write_error(error_message, error_capacity, diagnostic);
            *out_result = result;
            return FloquetHillStatus::convergence_rejected;
        }
        if (result.goldstone_checked && !result.goldstone_valid) {
            const GoldstoneDiagnostic goldstone = goldstone_distance(
                refined_spectrum, problem.angular_frequency_rad_s,
                problem.fixed_q_bloch);
            char diagnostic[320]{};
            std::snprintf(diagnostic, sizeof(diagnostic),
                "autonomous Goldstone check failed: nearest principal mu=(%.6e, %.6e) s^-1, "
                "unit-multiplier distance=%.6e, tolerance=%.6e",
                goldstone.closest_principal_mu.real(),
                goldstone.closest_principal_mu.imag(),
                goldstone.multiplier_distance,
                problem.goldstone_multiplier_tol);
            write_error(error_message, error_capacity, diagnostic);
            *out_result = result;
            return FloquetHillStatus::convergence_rejected;
        }
        result.certified = true;
        *out_result = std::move(result);
        if (error_message != nullptr && error_capacity != 0u) {
            error_message[0] = '\0';
        }
        return FloquetHillStatus::success;
#endif
    } catch (const std::exception &exception) {
        write_error(error_message, error_capacity, exception.what());
        return FloquetHillStatus::eigenproblem_failed;
    } catch (...) {
        write_error(error_message, error_capacity,
                    "FEM Floquet-Hill solve failed with an unknown exception");
        return FloquetHillStatus::eigenproblem_failed;
    }
}

} // namespace fullmag::fem::nonlinear
