#include "gpu/frequency_domain/nonlinear/floquet_hill.hpp"

#include "gpu/cuda/frequency_domain/nonlinear/orbit_field.cuh"
#include "gpu/cuda/frequency_domain/nonlinear/floquet_hill_internal.cuh"
#include "gpu/cuda/frequency_domain/nonlinear/workspace.cuh"
#include "shared/frequency_domain/nonlinear/floquet_hill_spectral.hpp"

#include <cuComplex.h>
#include <cuda_runtime.h>

#include <algorithm>
#include <array>
#include <cfloat>
#include <cmath>
#include <complex>
#include <cstddef>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <limits>
#include <memory>
#include <numeric>
#include <stdexcept>
#include <string>
#include <utility>
#include <vector>

namespace fullmag::fem::nonlinear::gpu {
namespace {

constexpr double kTwoPi = 6.283185307179586476925286766559005768;
constexpr double kSpectralTolerance = 1.0e-8;
constexpr std::size_t kJvpDirectionBatch = 16u;
constexpr std::size_t kHostCertificateByteLimit = std::size_t{256} << 20;

struct Dimensions {
    std::size_t phases = 0;
    std::size_t spins = 0;
    std::size_t dof = 0;
    std::size_t coarse_dimension = 0;
    std::size_t refined_dimension = 0;
    std::size_t refined_harmonics = 0;
    std::size_t orbit_values = 0;
    std::size_t generator_values = 0;
};

void write_error(char *destination, std::size_t capacity, const std::string &message) noexcept
{
    if (destination == nullptr || capacity == 0u) return;
    std::snprintf(destination, capacity, "%s", message.c_str());
}

bool finite_positive(double value) noexcept
{
    return std::isfinite(value) && value > 0.0;
}

bool checked_product_host(std::size_t a, std::size_t b, std::size_t &out) noexcept
{
    if (a != 0u && b > std::numeric_limits<std::size_t>::max() / a) return false;
    out = a * b;
    return true;
}

bool validate_problem(const FloquetHillProblem &problem, const OrbitField &field,
                      Dimensions &dimensions, std::string &error)
{
    if (problem.spin_count == 0u || problem.phase_count < 3u ||
        problem.hill_harmonics == 0u || problem.num_exponents == 0u ||
        problem.phase_rad == nullptr || problem.orbit_m_aos == nullptr ||
        problem.alpha_by_spin == nullptr) {
        error = "GPU Floquet-Hill requires complete phase-major orbit and damping inputs";
        return false;
    }
    if (problem.spin_count != field.spin_count()) {
        error = "GPU Floquet-Hill orbit spin count differs from the prepared GPU field";
        return false;
    }
    if (!finite_positive(problem.gamma0_m_per_a_s) ||
        !finite_positive(problem.angular_frequency_rad_s) ||
        !finite_positive(problem.orbit_residual_rtol) ||
        !finite_positive(problem.hill_residual_rtol) ||
        !finite_positive(problem.replica_convergence_rtol) ||
        !finite_positive(problem.replica_shift_rtol) ||
        !finite_positive(problem.max_outer_harmonic_fraction) ||
        problem.max_outer_harmonic_fraction >= 1.0) {
        error = "GPU Floquet-Hill scales and certification tolerances must be finite and positive";
        return false;
    }
    if (problem.fixed_q_bloch != problem.periodic_cell_bloch ||
        problem.modulation_q_rad_per_m != 0.0 ||
        std::any_of(problem.periodic_cell_modulation_q_xyz_rad_per_m.begin(),
                    problem.periodic_cell_modulation_q_xyz_rad_per_m.end(),
                    [](double q) { return !std::isfinite(q); })) {
        error = "GPU Floquet-Hill supports only a finite signed periodic-cell Q vector";
        return false;
    }
    if (!problem.periodic_cell_bloch &&
        std::any_of(problem.periodic_cell_modulation_q_xyz_rad_per_m.begin(),
                    problem.periodic_cell_modulation_q_xyz_rad_per_m.end(),
                    [](double q) { return q != 0.0; })) {
        error = "GPU Floquet-Hill cannot ignore a nonzero periodic-cell Q request";
        return false;
    }
    const bool conservative = problem.orbit_kind == FloquetHillOrbitKind::conservative_2a;
    const bool driven = problem.orbit_kind == FloquetHillOrbitKind::driven_2b;
    const bool autonomous = problem.orbit_kind == FloquetHillOrbitKind::auto_oscillator_2c;
    if (!conservative && !driven && !autonomous) {
        error = "GPU Floquet-Hill orbit kind must be conservative 2A, phase-locked 2B, or autonomous 2C";
        return false;
    }
    if (problem.periodic_cell_bloch &&
        (!driven ||
         !field.has_periodic_cell() ||
         !field.periodic_cell_q_matches(problem.periodic_cell_modulation_q_xyz_rad_per_m.data()))) {
        error = "GPU periodic-cell 2B requires an OrbitField prepared for the same signed Q vector";
        return false;
    }
    if (problem.affine_2a_field && (!conservative || problem.periodic_cell_bloch)) {
        error = "the affine-field declaration applies only to finite conservative 2A";
        return false;
    }
    // The prepared current identifies the branch sign. Each accepted PALC
    // point supplies its own magnitude for both LLGS and its fixed-J JVP.
    const double current = problem.current_density_a_per_m2;
    const double anchor_current = field.autonomous_reference_current_a_per_m2();
    if ((!autonomous && current != 0.0) ||
        (conservative && std::any_of(problem.alpha_by_spin, problem.alpha_by_spin + problem.spin_count,
                                     [](double alpha) { return alpha != 0.0; })) ||
        (driven && std::none_of(problem.alpha_by_spin, problem.alpha_by_spin + problem.spin_count,
                                [](double alpha) { return alpha > 0.0; })) ||
        (autonomous && (!std::isfinite(current) || current == 0.0 || field.has_periodic_cell() ||
                        !std::isfinite(anchor_current) || anchor_current == 0.0 ||
                        std::signbit(current) != std::signbit(anchor_current)))) {
        error = "GPU Floquet-Hill lane has incompatible damping or current parameters";
        return false;
    }
    if (!driven &&
        (std::any_of(problem.drive_cos_a_per_m_xyz.begin(),
                     problem.drive_cos_a_per_m_xyz.end(), [](double value) { return value != 0.0; }) ||
         std::any_of(problem.drive_sin_a_per_m_xyz.begin(),
                     problem.drive_sin_a_per_m_xyz.end(), [](double value) { return value != 0.0; }))) {
        error = "autonomous GPU Floquet-Hill requires exactly zero RF quadratures";
        return false;
    }
    if (!std::all_of(problem.drive_cos_a_per_m_xyz.begin(),
                     problem.drive_cos_a_per_m_xyz.end(), [](double value) { return std::isfinite(value); }) ||
        !std::all_of(problem.drive_sin_a_per_m_xyz.begin(),
                     problem.drive_sin_a_per_m_xyz.end(), [](double value) { return std::isfinite(value); })) {
        error = "GPU Floquet-Hill RF quadratures must be finite A/m values";
        return false;
    }
    if (problem.num_exponents > 2u * problem.spin_count) {
        error = "requested GPU Floquet exponents exceed the active tangent dimension";
        return false;
    }

    std::size_t source_count = 0u;
    if (!checked_product_host(problem.phase_count, problem.spin_count, source_count) ||
        !checked_product_host(source_count, 3u, source_count)) {
        error = "GPU Floquet-Hill saved orbit extent overflows addressable storage";
        return false;
    }
    const double phase0 = problem.phase_rad[0];
    if (!std::isfinite(phase0)) {
        error = "GPU Floquet-Hill phase origin is non-finite";
        return false;
    }
    const double step = kTwoPi / static_cast<double>(problem.phase_count);
    const double phase_tolerance = 256.0 * std::numeric_limits<double>::epsilon() *
        std::max(1.0, std::abs(phase0) + kTwoPi);
    for (std::size_t phase = 0u; phase < problem.phase_count; ++phase) {
        if (!std::isfinite(problem.phase_rad[phase]) ||
            std::abs(problem.phase_rad[phase] - (phase0 + step * static_cast<double>(phase))) >
                phase_tolerance) {
            error = "GPU Floquet-Hill requires a uniform phase grid without a repeated endpoint";
            return false;
        }
    }
    bool has_positive_damping = false;
    bool has_zero_damping = false;
    for (std::size_t spin = 0u; spin < problem.spin_count; ++spin) {
        const double alpha = problem.alpha_by_spin[spin];
        if (!std::isfinite(alpha) || alpha < 0.0) {
            error = "GPU Floquet-Hill damping must be finite and non-negative";
            return false;
        }
        has_positive_damping = has_positive_damping || alpha > 0.0;
        has_zero_damping = has_zero_damping || alpha == 0.0;
    }
    if (driven && !has_positive_damping) {
        error = "phase-locked GPU 2B Floquet-Hill requires positive damping on an active spin";
        return false;
    }
    if (autonomous) {
        const auto &bound_alpha = field.alpha_by_spin();
        if (has_zero_damping || bound_alpha.size() != problem.spin_count) {
            error = "autonomous GPU 2C Floquet-Hill requires positive damping on every prepared spin";
            return false;
        }
        for (std::size_t spin = 0u; spin < problem.spin_count; ++spin) {
            const double scale = std::max({1.0, std::abs(bound_alpha[spin]),
                                           std::abs(problem.alpha_by_spin[spin])});
            if (std::abs(bound_alpha[spin] - problem.alpha_by_spin[spin]) >
                64.0 * std::numeric_limits<double>::epsilon() * scale) {
                error = "autonomous GPU 2C damping differs from the prepared OrbitField";
                return false;
            }
        }
    }

    if (problem.hill_harmonics > (std::numeric_limits<std::size_t>::max() - 3u) / 2u) {
        error = "GPU Floquet-Hill harmonic count overflows";
        return false;
    }
    const std::size_t high_k = problem.hill_harmonics + 1u;
    if (high_k < problem.hill_harmonics || high_k >
        (std::numeric_limits<std::size_t>::max() - 1u) / 4u) {
        error = "GPU Floquet-Hill harmonic refinement overflows";
        return false;
    }
    std::size_t phases = std::max(problem.phase_count, 4u * high_k + 1u);
    if (phases % 2u == 0u) ++phases;
    std::size_t dof = 0u;
    if (!checked_product_host(problem.spin_count, 2u, dof) ||
        !checked_product_host(problem.hill_harmonics * 2u + 1u, dof,
                              dimensions.coarse_dimension) ||
        !checked_product_host(high_k * 2u + 1u, dof,
                              dimensions.refined_dimension) ||
        !checked_product_host(phases, problem.spin_count, dimensions.orbit_values) ||
        !checked_product_host(dimensions.orbit_values, 3u, dimensions.orbit_values) ||
        !checked_product_host(phases, dof, dimensions.generator_values) ||
        !checked_product_host(dimensions.generator_values, dof,
                              dimensions.generator_values)) {
        error = "GPU Floquet-Hill operator dimensions overflow addressable storage";
        return false;
    }
    dimensions.phases = phases;
    dimensions.spins = problem.spin_count;
    dimensions.dof = dof;
    dimensions.refined_harmonics = high_k;
    if (problem.phase_count < 2u * problem.hill_harmonics + 1u) {
        error = "saved GPU orbit has too few phases for the requested Hill band";
        return false;
    }
    return true;
}

struct DeviceVec3 { double x, y, z; };

__device__ inline DeviceVec3 vec_add(DeviceVec3 a, DeviceVec3 b)
{ return {a.x + b.x, a.y + b.y, a.z + b.z}; }
__device__ inline DeviceVec3 vec_sub(DeviceVec3 a, DeviceVec3 b)
{ return {a.x - b.x, a.y - b.y, a.z - b.z}; }
__device__ inline DeviceVec3 vec_scale(double a, DeviceVec3 b)
{ return {a * b.x, a * b.y, a * b.z}; }
__device__ inline double vec_dot(DeviceVec3 a, DeviceVec3 b)
{ return a.x * b.x + a.y * b.y + a.z * b.z; }
__device__ inline DeviceVec3 vec_cross(DeviceVec3 a, DeviceVec3 b)
{ return {a.y * b.z - a.z * b.y, a.z * b.x - a.x * b.z, a.x * b.y - a.y * b.x}; }
__device__ inline double vec_norm(DeviceVec3 a)
{ return hypot(hypot(a.x, a.y), a.z); }
__device__ inline DeviceVec3 vec_normalize(DeviceVec3 a)
{
    const double length = vec_norm(a);
    return length > 0.0 && isfinite(length) ? vec_scale(1.0 / length, a)
                                             : DeviceVec3{NAN, NAN, NAN};
}
__device__ inline DeviceVec3 load_vec(const double *data, std::size_t index)
{ return {data[3u * index], data[3u * index + 1u], data[3u * index + 2u]}; }
__device__ inline void store_vec(double *data, std::size_t index, DeviceVec3 value)
{
    data[3u * index] = value.x;
    data[3u * index + 1u] = value.y;
    data[3u * index + 2u] = value.z;
}
__device__ inline Complex64 c_add(Complex64 a, Complex64 b)
{ return {a.real + b.real, a.imag + b.imag}; }
__device__ inline Complex64 c_sub(Complex64 a, Complex64 b)
{ return {a.real - b.real, a.imag - b.imag}; }
__device__ inline Complex64 c_scale(double a, Complex64 b)
{ return {a * b.real, a * b.imag}; }
__device__ inline Complex64 c_mul(Complex64 a, Complex64 b)
{ return {a.real * b.real - a.imag * b.imag, a.real * b.imag + a.imag * b.real}; }
__device__ inline Complex64 c_conj(Complex64 a) { return {a.real, -a.imag}; }
__device__ inline double c_abs2(Complex64 a) { return a.real * a.real + a.imag * a.imag; }

__device__ DeviceVec3 rotate_minimal(DeviceVec3 from, DeviceVec3 to,
                                     DeviceVec3 value, int *bad)
{
    const double cosine = fmin(1.0, fmax(-1.0, vec_dot(from, to)));
    const DeviceVec3 cross_value = vec_cross(from, to);
    const double sine = vec_norm(cross_value);
    if (cosine < -1.0 + 1.0e-10) {
        atomicExch(bad, 1);
        return {NAN, NAN, NAN};
    }
    if (sine <= 1.0e-14) {
        return vec_normalize(vec_sub(value, vec_scale(vec_dot(value, to), to)));
    }
    const DeviceVec3 axis = vec_scale(1.0 / sine, cross_value);
    return vec_add(vec_add(vec_scale(cosine, value),
                           vec_scale(sine, vec_cross(axis, value))),
                   vec_scale((1.0 - cosine) * vec_dot(axis, value), axis));
}

__device__ DeviceVec3 rotate_about(DeviceVec3 axis, double angle, DeviceVec3 value)
{
    const double cosine = cos(angle);
    const double sine = sin(angle);
    return vec_add(vec_add(vec_scale(cosine, value), vec_scale(sine, vec_cross(axis, value))),
                   vec_scale((1.0 - cosine) * vec_dot(axis, value), axis));
}

__global__ void orbit_fourier_kernel(
    unsigned long long *counter, const double *source, std::size_t source_phases,
    std::size_t stride, Complex64 *coefficients, std::size_t modes)
{
    mark_kernel(counter);
    const std::size_t index = static_cast<std::size_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    const std::size_t coefficient_count = stride * modes;
    if (index >= coefficient_count) return;
    const std::size_t component = index / modes;
    const std::size_t harmonic = index % modes;
    const double anchor = source[component];
    double real = 0.0;
    double imag = 0.0;
    for (std::size_t phase = 0u; phase < source_phases; ++phase) {
        const double deviation = source[phase * stride + component] - anchor;
        const double angle = kTwoPi * static_cast<double>(phase) *
            static_cast<double>(harmonic) / static_cast<double>(source_phases);
        real = fma(deviation, cos(angle), real);
        imag = fma(-deviation, sin(angle), imag);
    }
    const std::size_t multiplicity = harmonic == 0u ||
        (source_phases % 2u == 0u && harmonic == source_phases / 2u) ? 1u : 2u;
    const double scale = static_cast<double>(multiplicity) / static_cast<double>(source_phases);
    coefficients[index] = {scale * real, scale * imag};
}

__global__ void interpolate_orbit_kernel(
    unsigned long long *counter, const double *source, const Complex64 *coefficients,
    std::size_t source_phases, std::size_t operator_phases, std::size_t stride,
    std::size_t modes, double phase0,
    double *phase_rad, double *magnetization, double *phase_derivative)
{
    mark_kernel(counter);
    const std::size_t index = static_cast<std::size_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    const std::size_t value_count = operator_phases * stride;
    if (index >= value_count) return;
    const std::size_t phase = index / stride;
    const std::size_t component = index % stride;
    if (component == 0u) {
        phase_rad[phase] = phase0 + kTwoPi * static_cast<double>(phase) /
            static_cast<double>(operator_phases);
    }
    double value = source[component] + coefficients[component * modes].real;
    double derivative = 0.0;
    const double theta = kTwoPi * static_cast<double>(phase) /
        static_cast<double>(operator_phases);
    for (std::size_t harmonic = 1u; harmonic < modes; ++harmonic) {
        const Complex64 coefficient = coefficients[component * modes + harmonic];
        const double angle = static_cast<double>(harmonic) * theta;
        const double sine = sin(angle);
        const double cosine = cos(angle);
        value += coefficient.real * cosine - coefficient.imag * sine;
        derivative -= static_cast<double>(harmonic) *
            (coefficient.real * sine + coefficient.imag * cosine);
    }
    magnetization[index] = value;
    phase_derivative[index] = derivative;
}

__global__ void tangent_frame_kernel(
    unsigned long long *counter, const double *magnetization, std::size_t phases,
    std::size_t spins, double *e1_data, double *e2_data, int *bad)
{
    mark_kernel(counter);
    const std::size_t spin = static_cast<std::size_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (spin >= spins) return;
    const DeviceVec3 m0 = load_vec(magnetization, spin);
    const DeviceVec3 absolute{fabs(m0.x), fabs(m0.y), fabs(m0.z)};
    DeviceVec3 axis = absolute.x <= absolute.y && absolute.x <= absolute.z
        ? DeviceVec3{1.0, 0.0, 0.0}
        : (absolute.y <= absolute.z ? DeviceVec3{0.0, 1.0, 0.0}
                                    : DeviceVec3{0.0, 0.0, 1.0});
    DeviceVec3 current = vec_normalize(vec_sub(axis, vec_scale(vec_dot(axis, m0), m0)));
    if (!isfinite(current.x) || !isfinite(current.y) || !isfinite(current.z)) {
        atomicExch(bad, 1);
        return;
    }
    store_vec(e1_data, spin, current);
    for (std::size_t phase = 1u; phase < phases; ++phase) {
        const DeviceVec3 previous_m = load_vec(magnetization, (phase - 1u) * spins + spin);
        const DeviceVec3 current_m = load_vec(magnetization, phase * spins + spin);
        current = rotate_minimal(previous_m, current_m, current, bad);
        if (!isfinite(current.x) || !isfinite(current.y) || !isfinite(current.z)) return;
        store_vec(e1_data, phase * spins + spin, current);
    }
    const DeviceVec3 last_m = load_vec(magnetization, (phases - 1u) * spins + spin);
    const DeviceVec3 closure = rotate_minimal(last_m, m0, current, bad);
    if (!isfinite(closure.x) || !isfinite(closure.y) || !isfinite(closure.z)) return;
    const double holonomy = atan2(vec_dot(m0, vec_cross(closure, load_vec(e1_data, spin))),
                                  vec_dot(closure, load_vec(e1_data, spin)));
    for (std::size_t phase = 0u; phase < phases; ++phase) {
        const std::size_t index = phase * spins + spin;
        const DeviceVec3 m = load_vec(magnetization, index);
        DeviceVec3 e1 = rotate_about(m, holonomy * static_cast<double>(phase) /
            static_cast<double>(phases), load_vec(e1_data, index));
        e1 = vec_normalize(vec_sub(e1, vec_scale(vec_dot(e1, m), m)));
        const DeviceVec3 e2 = vec_normalize(vec_cross(m, e1));
        if (!isfinite(e1.x) || !isfinite(e1.y) || !isfinite(e1.z) ||
            !isfinite(e2.x) || !isfinite(e2.y) || !isfinite(e2.z)) {
            atomicExch(bad, 1);
            return;
        }
        store_vec(e1_data, index, e1);
        store_vec(e2_data, index, e2);
    }
}

__global__ void tangent_connection_kernel(
    unsigned long long *counter, const double *e1_data, const double *e2_data,
    std::size_t phases, std::size_t spins, double omega, double *connection)
{
    mark_kernel(counter);
    const std::size_t index = static_cast<std::size_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (index >= phases * spins) return;
    const std::size_t phase = index / spins;
    const std::size_t spin = index % spins;
    DeviceVec3 de1{0.0, 0.0, 0.0};
    DeviceVec3 de2{0.0, 0.0, 0.0};
    const std::size_t half = phases / 2u;
    for (std::size_t d = 1u; d <= half; ++d) {
        const std::size_t left = ((phase + phases - d) % phases) * spins + spin;
        const std::size_t right = ((phase + d) % phases) * spins + spin;
        const double weight = (d % 2u == 0u ? 0.5 : -0.5) /
            sin(0.5 * kTwoPi * static_cast<double>(d) / static_cast<double>(phases));
        de1 = vec_add(de1, vec_scale(weight,
            vec_sub(load_vec(e1_data, left), load_vec(e1_data, right))));
        de2 = vec_add(de2, vec_scale(weight,
            vec_sub(load_vec(e2_data, left), load_vec(e2_data, right))));
    }
    const DeviceVec3 e1 = load_vec(e1_data, index);
    const DeviceVec3 e2 = load_vec(e2_data, index);
    connection[index] = 0.5 * omega * (vec_dot(e1, de2) - vec_dot(e2, de1));
}

__global__ void add_rf_kernel(
    unsigned long long *counter, const double *phase_rad, std::size_t phases,
    std::size_t spins, double c0, double c1, double c2,
    double s0, double s1, double s2, double *field)
{
    mark_kernel(counter);
    const std::size_t index = static_cast<std::size_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (index >= phases * spins) return;
    const double c = cos(phase_rad[index / spins]);
    const double s = sin(phase_rad[index / spins]);
    const std::size_t offset = 3u * index;
    field[offset] += c0 * c + s0 * s;
    field[offset + 1u] += c1 * c + s1 * s;
    field[offset + 2u] += c2 * c + s2 * s;
}

struct OrbitDiagnostics {
    double maximum_norm_error;
    double relative_residual;
};

__global__ void orbit_diagnostics_kernel(
    unsigned long long *counter, const double *magnetization,
    const double *phase_derivative, const double *effective_field,
    const double *torque, const double *alpha, std::size_t phases, std::size_t spins,
    double gamma, double omega, bool has_torque, OrbitDiagnostics *diagnostics)
{
    mark_kernel(counter);
    if (blockIdx.x != 0u || threadIdx.x != 0u) return;
    double derivative_norm = 0.0;
    double rhs_norm = 0.0;
    double residual_norm = 0.0;
    double peak = 0.0;
    double maximum_unit_error = 0.0;
    const double rms_floor_denominator = sqrt(static_cast<double>(phases * spins));
    for (std::size_t index = 0u; index < phases * spins; ++index) {
        const DeviceVec3 m = load_vec(magnetization, index);
        const DeviceVec3 dm = load_vec(phase_derivative, index);
        const DeviceVec3 dhdt = vec_scale(omega, dm);
        const double unit_error = fabs(vec_norm(m) - 1.0);
        maximum_unit_error = fmax(maximum_unit_error, unit_error);
        if (!isfinite(unit_error) || !isfinite(dhdt.x) || !isfinite(dhdt.y) ||
            !isfinite(dhdt.z)) {
            diagnostics->maximum_norm_error = INFINITY;
            diagnostics->relative_residual = INFINITY;
            return;
        }
        derivative_norm = hypot(derivative_norm, dhdt.x);
        derivative_norm = hypot(derivative_norm, dhdt.y);
        derivative_norm = hypot(derivative_norm, dhdt.z);
    }
    const double rms_speed = derivative_norm / rms_floor_denominator;
    for (std::size_t index = 0u; index < phases * spins; ++index) {
        const DeviceVec3 m = load_vec(magnetization, index);
        const DeviceVec3 dhdt = vec_scale(omega, load_vec(phase_derivative, index));
        const DeviceVec3 h = load_vec(effective_field, index);
        if (!isfinite(h.x) || !isfinite(h.y) || !isfinite(h.z)) {
            diagnostics->maximum_norm_error = INFINITY;
            diagnostics->relative_residual = INFINITY;
            return;
        }
        const DeviceVec3 mxh = vec_cross(m, h);
        if (!has_torque && dhdt.x == 0.0 && dhdt.y == 0.0 && dhdt.z == 0.0) {
            const double eps = 4.0 * DBL_EPSILON;
            const bool x_cancelled = fabs(m.y * h.z - m.z * h.y) <=
                eps * (fabs(m.y * h.z) + fabs(m.z * h.y));
            const bool y_cancelled = fabs(m.z * h.x - m.x * h.z) <=
                eps * (fabs(m.z * h.x) + fabs(m.x * h.z));
            const bool z_cancelled = fabs(m.x * h.y - m.y * h.x) <=
                eps * (fabs(m.x * h.y) + fabs(m.y * h.x));
            if (x_cancelled && y_cancelled && z_cancelled) continue;
        }
        const DeviceVec3 damp = vec_cross(m, mxh);
        const double a = alpha[index % spins];
        DeviceVec3 rhs = vec_scale(-gamma / (1.0 + a * a),
                                   vec_add(mxh, vec_scale(a, damp)));
        if (has_torque) rhs = vec_add(rhs, load_vec(torque, index));
        const DeviceVec3 residual = vec_sub(dhdt, rhs);
        const double dnorm = vec_norm(dhdt);
        const double rnorm = vec_norm(rhs);
        const double defect = vec_norm(residual);
        rhs_norm = hypot(rhs_norm, rnorm);
        residual_norm = hypot(residual_norm, defect);
        const double scale = fmax(fmax(dnorm, rnorm), rms_speed);
        peak = fmax(peak, scale > 0.0 ? defect / scale : (defect == 0.0 ? 0.0 : INFINITY));
    }
    const double global_scale = fmax(derivative_norm, rhs_norm);
    diagnostics->maximum_norm_error = maximum_unit_error;
    diagnostics->relative_residual = fmax(peak,
        global_scale == 0.0 ? 0.0 : residual_norm / global_scale);
}

__global__ void build_tangent_directions_kernel(
    unsigned long long *counter, const double *e1_data, const double *e2_data,
    std::size_t phases, std::size_t spins, std::size_t first_direction,
    std::size_t directions, double *dm)
{
    mark_kernel(counter);
    const std::size_t index = static_cast<std::size_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    const std::size_t count = phases * directions * spins * 3u;
    if (index >= count) return;
    const std::size_t component = index % 3u;
    const std::size_t spin = (index / 3u) % spins;
    const std::size_t direction = (index / (3u * spins)) % directions;
    const std::size_t phase = index / (3u * spins * directions);
    const std::size_t global_direction = first_direction + direction;
    const std::size_t target_spin = global_direction / 2u;
    if (spin != target_spin) {
        dm[index] = 0.0;
        return;
    }
    const std::size_t frame_index = phase * spins + spin;
    const double *basis = ((global_direction & 1u) == 0u ? e1_data : e2_data) +
        3u * frame_index;
    dm[index] = basis[component];
}

__global__ void assemble_generator_chunk_kernel(
    unsigned long long *counter, const double *magnetization, const double *field,
    const double *torque_jvp, const double *delta_m, const double *delta_h,
    const double *delta_tau, const double *e1_data, const double *e2_data,
    const double *alpha, std::size_t phases, std::size_t spins, std::size_t dof,
    std::size_t first_direction, std::size_t directions, double gamma,
    bool has_torque, double *generators)
{
    mark_kernel(counter);
    const std::size_t index = static_cast<std::size_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    const std::size_t count = phases * dof * directions;
    if (index >= count) return;
    const std::size_t local_direction = index % directions;
    const std::size_t row = (index / directions) % dof;
    const std::size_t phase = index / (directions * dof);
    const std::size_t global_direction = first_direction + local_direction;
    const std::size_t spin = row / 2u;
    const bool second_axis = (row & 1u) != 0u;
    const std::size_t sample = phase * spins + spin;
    const std::size_t jvp_sample = (phase * directions + local_direction) * spins + spin;
    const DeviceVec3 m = load_vec(magnetization, sample);
    const DeviceVec3 h = load_vec(field, sample);
    const DeviceVec3 dm = load_vec(delta_m, jvp_sample);
    const DeviceVec3 dh = load_vec(delta_h, jvp_sample);
    const DeviceVec3 mxh = vec_cross(m, h);
    const DeviceVec3 delta_precession = vec_add(vec_cross(dm, h), vec_cross(m, dh));
    const DeviceVec3 delta_damping = vec_add(vec_cross(dm, mxh),
                                              vec_cross(m, delta_precession));
    const double a = alpha[spin];
    DeviceVec3 delta_f = vec_scale(-gamma / (1.0 + a * a),
        vec_add(delta_precession, vec_scale(a, delta_damping)));
    if (has_torque) {
        delta_f = vec_add(delta_f, load_vec(delta_tau, jvp_sample));
    }
    const DeviceVec3 basis = second_axis ? load_vec(e2_data, sample) : load_vec(e1_data, sample);
    generators[(phase * dof + row) * dof + global_direction] = vec_dot(basis, delta_f);
}

__global__ void apply_tangent_connection_kernel(
    unsigned long long *counter, const double *connection,
    std::size_t phases, std::size_t spins, std::size_t dof, double *generators)
{
    mark_kernel(counter);
    const std::size_t index = static_cast<std::size_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (index >= phases * spins) return;
    const std::size_t phase = index / spins;
    const std::size_t spin = index % spins;
    const std::size_t first = 2u * spin;
    double *matrix = generators + phase * dof * dof;
    const double value = connection[index];
    matrix[first * dof + first + 1u] -= value;
    matrix[(first + 1u) * dof + first] += value;
}

__global__ void build_hill_matrix_kernel(
    unsigned long long *counter, const double *generators,
    const double *phase_rad, std::size_t phases, std::size_t dof,
    std::size_t harmonics, double omega, Complex64 *matrix)
{
    mark_kernel(counter);
    const std::size_t dimension = dof * (2u * harmonics + 1u);
    const std::size_t index = static_cast<std::size_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (index >= dimension * dimension) return;
    const std::size_t row = index % dimension;
    const std::size_t column = index / dimension;
    const std::size_t row_mode = row / dof;
    const std::size_t column_mode = column / dof;
    const std::size_t row_component = row % dof;
    const std::size_t column_component = column % dof;
    const long long row_harmonic = static_cast<long long>(row_mode) -
        static_cast<long long>(harmonics);
    const long long column_harmonic = static_cast<long long>(column_mode) -
        static_cast<long long>(harmonics);
    const long long coefficient_harmonic = row_harmonic - column_harmonic;
    const std::size_t coefficient_index = row_component * dof + column_component;
    const double anchor = generators[coefficient_index];
    double real = 0.0;
    double imag = 0.0;
    for (std::size_t phase = 1u; phase < phases; ++phase) {
        const double value = generators[phase * dof * dof + coefficient_index] - anchor;
        const double angle = static_cast<double>(coefficient_harmonic) * phase_rad[phase];
        real = fma(value, cos(angle), real);
        imag = fma(-value, sin(angle), imag);
    }
    real /= static_cast<double>(phases);
    imag /= static_cast<double>(phases);
    if (coefficient_harmonic == 0) real += anchor;
    if (row == column) imag -= static_cast<double>(row_harmonic) * omega;
    matrix[index] = {real, imag};
}

__global__ void extract_center_matrix_kernel(
    unsigned long long *counter, const Complex64 *refined,
    std::size_t refined_dimension, std::size_t coarse_dimension,
    std::size_t block_offset, Complex64 *coarse)
{
    mark_kernel(counter);
    const std::size_t index = static_cast<std::size_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (index >= coarse_dimension * coarse_dimension) return;
    const std::size_t row = index % coarse_dimension;
    const std::size_t column = index / coarse_dimension;
    const std::size_t source_row = block_offset + row;
    const std::size_t source_column = block_offset + column;
    coarse[index] = refined[source_row + source_column * refined_dimension];
}

__global__ void phase_vector_kernel(
    unsigned long long *counter, const double *phase_rad, const double *phase_derivative,
    const double *e1_data, const double *e2_data, std::size_t phases,
    std::size_t spins, std::size_t harmonics, Complex64 *phase_vector,
    double *phase_energy)
{
    mark_kernel(counter);
    const std::size_t dof = 2u * spins;
    const std::size_t dimension = dof * (2u * harmonics + 1u);
    const std::size_t index = static_cast<std::size_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (index < dimension) {
        const std::size_t mode = index / dof;
        const std::size_t component = index % dof;
        const std::size_t spin = component / 2u;
        const bool second = (component & 1u) != 0u;
        const long long harmonic = static_cast<long long>(mode) -
            static_cast<long long>(harmonics);
        double real = 0.0;
        double imag = 0.0;
        for (std::size_t phase = 0u; phase < phases; ++phase) {
            const std::size_t sample = phase * spins + spin;
            const DeviceVec3 velocity = load_vec(phase_derivative, sample);
            const DeviceVec3 basis = second ? load_vec(e2_data, sample) : load_vec(e1_data, sample);
            const double tangent = vec_dot(basis, velocity);
            const double angle = -static_cast<double>(harmonic) * phase_rad[phase];
            real = fma(tangent, cos(angle), real);
            imag = fma(tangent, sin(angle), imag);
        }
        phase_vector[index] = {real, imag};
    }
    if (index == 0u) {
        double energy = 0.0;
        for (std::size_t phase = 0u; phase < phases; ++phase) {
            for (std::size_t spin = 0u; spin < spins; ++spin) {
                const std::size_t sample = phase * spins + spin;
                const DeviceVec3 velocity = load_vec(phase_derivative, sample);
                const double x = vec_dot(load_vec(e1_data, sample), velocity);
                const double y = vec_dot(load_vec(e2_data, sample), velocity);
                energy = fma(x, x, energy);
                energy = fma(y, y, energy);
            }
        }
        *phase_energy = energy;
    }
}

__global__ void phase_residual_kernel(
    unsigned long long *counter, std::size_t phases, const double *phase_energy,
    double vector_norm, double action_norm, double omega, double *diagnostics)
{
    mark_kernel(counter);
    if (blockIdx.x != 0u || threadIdx.x != 0u) return;
    double total_energy = *phase_energy;
    const double band_loss = total_energy > 0.0
        ? fabs(vector_norm * vector_norm / (total_energy * static_cast<double>(phases)) - 1.0)
        : INFINITY;
    diagnostics[0] = band_loss;
    diagnostics[1] = vector_norm > 0.0 ? action_norm / vector_norm / omega : INFINITY;
    diagnostics[2] = vector_norm;
    diagnostics[3] = vector_norm > 0.0 ? action_norm / vector_norm : INFINITY;
}

__global__ void form_reflector_kernel(
    unsigned long long *counter, const Complex64 *vector, std::size_t dimension,
    double vector_length, double reflector_norm, Complex64 *reflector)
{
    mark_kernel(counter);
    const std::size_t index = static_cast<std::size_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (index >= dimension) return;
    const Complex64 first = vector[0];
    const double first_abs = sqrt(c_abs2(first));
    const Complex64 direction = first_abs > 0.0
        ? c_scale(vector_length / first_abs, first)
        : Complex64{vector_length, 0.0};
    Complex64 value = vector[index];
    if (index == 0u) value = c_add(value, direction);
    reflector[index] = c_scale(1.0 / reflector_norm, value);
}

__global__ void isolate_phase_block_kernel(
    unsigned long long *counter, const Complex64 *matrix,
    const Complex64 *reflector, const Complex64 *matrix_times_reflector,
    const Complex64 *reflector_adjoint_times_matrix, Complex64 scalar,
    std::size_t dimension, Complex64 *isolated)
{
    mark_kernel(counter);
    const std::size_t index = static_cast<std::size_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (index >= dimension * dimension) return;
    const std::size_t row = index % dimension;
    const std::size_t column = index / dimension;
    if (column == 0u && row != 0u) {
        isolated[index] = {0.0, 0.0};
        return;
    }
    const Complex64 urow = reflector[row];
    const Complex64 ucolumn_conj = c_conj(reflector[column]);
    Complex64 value = matrix[index];
    value = c_sub(value, c_scale(2.0,
        c_mul(matrix_times_reflector[row], ucolumn_conj)));
    value = c_sub(value, c_scale(2.0,
        c_mul(urow, reflector_adjoint_times_matrix[column])));
    value = c_add(value, c_scale(4.0,
        c_mul(c_mul(urow, scalar), ucolumn_conj)));
    isolated[index] = value;
}

__global__ void apply_reflector_to_columns_kernel(
    unsigned long long *counter, const Complex64 *reflector,
    std::size_t dimension, Complex64 *vectors)
{
    mark_kernel(counter);
    const std::size_t column = static_cast<std::size_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (column >= dimension) return;
    Complex64 projection{0.0, 0.0};
    for (std::size_t row = 0u; row < dimension; ++row) {
        projection = c_add(projection,
            c_mul(c_conj(reflector[row]), vectors[row + column * dimension]));
    }
    for (std::size_t row = 0u; row < dimension; ++row) {
        const std::size_t index = row + column * dimension;
        vectors[index] = c_sub(vectors[index],
            c_scale(2.0, c_mul(reflector[row], projection)));
    }
}

__global__ void conjugate_complex_vector_kernel(
    unsigned long long *counter, std::size_t count, Complex64 *values)
{
    mark_kernel(counter);
    const std::size_t index = static_cast<std::size_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (index < count) values[index].imag = -values[index].imag;
}

struct EigenMetrics {
    double relative_residual;
    double outer_fraction;
    double harmonic_centroid;
    double harmonic_second_moment;
};

__global__ void eigen_metrics_kernel(
    unsigned long long *counter, const Complex64 *matrix_action,
    const Complex64 *vectors, const Complex64 *eigenvalues,
    std::size_t dimension, std::size_t dof, std::size_t harmonics,
    double matrix_norm, EigenMetrics *metrics)
{
    mark_kernel(counter);
    const std::size_t column = static_cast<std::size_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (column >= dimension) return;
    const Complex64 eigenvalue = eigenvalues[column];
    double vector_norm = 0.0;
    double residual_norm = 0.0;
    double total = 0.0;
    double outer = 0.0;
    double first = 0.0;
    double second = 0.0;
    for (std::size_t row = 0u; row < dimension; ++row) {
        const Complex64 value = vectors[row + column * dimension];
        const Complex64 residual = c_sub(matrix_action[row + column * dimension],
                                         c_mul(eigenvalue, value));
        vector_norm = hypot(vector_norm, sqrt(c_abs2(value)));
        residual_norm = hypot(residual_norm, sqrt(c_abs2(residual)));
        const double energy = c_abs2(value);
        const std::size_t mode = row / dof;
        const long long harmonic = static_cast<long long>(mode) -
            static_cast<long long>(harmonics);
        total += energy;
        first += static_cast<double>(harmonic) * energy;
        second += static_cast<double>(harmonic * harmonic) * energy;
        if (mode == 0u || mode == 2u * harmonics) outer += energy;
    }
    const double denominator = matrix_norm * vector_norm +
        hypot(eigenvalue.real, eigenvalue.imag) * vector_norm;
    metrics[column].relative_residual = residual_norm /
        fmax(denominator, DBL_MIN);
    metrics[column].outer_fraction = total > 0.0 ? sqrt(outer / total) : 1.0;
    metrics[column].harmonic_centroid = total > 0.0 ? first / total : INFINITY;
    metrics[column].harmonic_second_moment = total > 0.0 ? second / total : INFINITY;
}

__global__ void gather_eigenvectors_kernel(
    unsigned long long *counter, const Complex64 *vectors,
    const std::uint64_t *indices, std::size_t dimension,
    std::size_t candidate_count, Complex64 *candidate_vectors)
{
    mark_kernel(counter);
    const std::size_t index = static_cast<std::size_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (index >= dimension * candidate_count) return;
    const std::size_t row = index % dimension;
    const std::size_t candidate = index / dimension;
    candidate_vectors[index] = vectors[row +
        static_cast<std::size_t>(indices[candidate]) * dimension];
}

__global__ void phase_eigenvector_kernel(
    unsigned long long *counter, const Complex64 *reflector,
    std::size_t dimension, Complex64 *phase_vector)
{
    mark_kernel(counter);
    const std::size_t row = static_cast<std::size_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (row >= dimension) return;
    const Complex64 u0_conj = c_conj(reflector[0]);
    Complex64 value = row == 0u ? Complex64{1.0, 0.0} : Complex64{0.0, 0.0};
    phase_vector[row] = c_sub(value,
        c_scale(2.0, c_mul(reflector[row], u0_conj)));
}

__global__ void form_isolated_phase_residual_kernel(
    unsigned long long *counter, const Complex64 *action, const Complex64 *phase_vector,
    std::size_t dimension, Complex64 eigenvalue, Complex64 *residual)
{
    mark_kernel(counter);
    const std::size_t row = static_cast<std::size_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (row >= dimension) return;
    residual[row] = c_sub(action[row], c_mul(eigenvalue, phase_vector[row]));
}

// Form the vector difference directly. 1 - |<u,v>|^2 loses the angle
// between almost parallel directions at the scale of sqrt(epsilon).
__global__ void phase_projection_residual_kernel(
    unsigned long long *counter, Complex64 *phase, const Complex64 *mode,
    std::size_t dimension, Complex64 coefficient)
{
    mark_kernel(counter);
    const auto row = static_cast<std::size_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (row < dimension) phase[row] = c_sub(phase[row], c_mul(coefficient, mode[row]));
}

// An approximate tangent must not be imposed as an invariant block. When
// the truncation defect is visible, identify the simple phase eigenline in
// the unmodified matrix before ranking any transverse modes.
bool resolve_physical_phase(
    Workspace &workspace, const FloquetHillProblem &problem,
    const std::vector<Complex64> &roots, const std::vector<std::size_t> &centered,
    Buffer<Complex64> &tangent, double tangent_norm, const Complex64 *vectors,
    std::complex<double> &phase_mu, std::string &error)
{
    const std::size_t dimension = roots.size();
    std::size_t chosen = dimension;
    const double radius = kSpectralTolerance * problem.angular_frequency_rad_s;
    for (std::size_t i = 0u; i < dimension; ++i) {
        const double magnitude = std::hypot(roots[i].real, roots[i].imag);
        if (!std::isfinite(magnitude)) {
            error = "GPU 2C spectrum contains a nonfinite root";
            return false;
        }
        if (magnitude > radius) continue;
        if (chosen != dimension) {
            error = "GPU 2C phase multiplicity unresolved for a non-exact tangent";
            return false;
        }
        chosen = i;
    }
    if (chosen == dimension || !finite_positive(tangent_norm) ||
        std::find(centered.begin(), centered.end(), chosen) == centered.end()) {
        error = "GPU 2C has no resolved central phase eigenpair in the original matrix";
        return false;
    }
    const int n = static_cast<int>(dimension);
    const Complex64 *mode = vectors + chosen * dimension;
    const auto *v = reinterpret_cast<const cuDoubleComplex *>(mode);
    double norm = 0.0;
    cuDoubleComplex product{};
    check_blas(cublasDznrm2(workspace.blas(), n, v, 1, &norm),
               "measure non-deflated phase eigenvector");
    check_blas(cublasZdotc(workspace.blas(), n, v, 1,
        reinterpret_cast<const cuDoubleComplex *>(tangent.data()), 1, &product),
        "project the physical tangent onto the resolved phase direction");
    const double energy = norm * norm;
    if (!finite_positive(energy)) {
        error = "GPU 2C phase eigenvector has zero or invalid norm";
        return false;
    }
    phase_projection_residual_kernel<<<static_cast<unsigned>((dimension + 255u) / 256u),
        256u, 0u, workspace.stream()>>>(
            workspace.counter(), tangent.data(), mode, dimension,
            {cuCreal(product) / energy, cuCimag(product) / energy});
    workspace.launched("GPU 2C phase projection residual");
    double defect = 0.0;
    check_blas(cublasDznrm2(workspace.blas(), n,
        reinterpret_cast<const cuDoubleComplex *>(tangent.data()), 1, &defect),
        "measure phase direction outside the neutral eigenspace");
    const double tolerance = std::min(kSpectralTolerance, problem.hill_residual_rtol);
    if (!(defect / tangent_norm <= tolerance)) {
        char diagnostic[192]{};
        std::snprintf(diagnostic, sizeof(diagnostic),
            "GPU 2C neutral eigenvector disagrees with the physical tangent: %.6e > %.6e",
            defect / tangent_norm, tolerance);
        error = diagnostic;
        return false;
    }
    phase_mu = {roots[chosen].real, roots[chosen].imag};
    return true;
}

using HostComplex = std::complex<double>;
using HostCandidate = HillHostCandidate;
using GpuSpectrum = HillSpectrum;
using spectral::append_independent_column;
using spectral::retain_independent_gamma_modes;
using spectral::same_shifted_hill_vector;
using spectral::shifted_hill_vector_in_subspace;
using spectral::shifted_hill_vector_overlap;

HostComplex canonical_exponent(HostComplex value, double omega) noexcept
{
    double imag = std::remainder(value.imag(), omega);
    if (imag >= 0.5 * omega) imag -= omega;
    if (imag < -0.5 * omega) imag += omega;
    return {value.real(), imag};
}

double floquet_distance(HostComplex left, HostComplex right, double omega) noexcept
{
    return std::hypot(left.real() - right.real(),
                      std::remainder(left.imag() - right.imag(), omega));
}


void sort_spectrum(GpuSpectrum &spectrum, double omega)
{
    spectrum.unique_candidates.clear();
    std::sort(spectrum.raw_candidates.begin(), spectrum.raw_candidates.end(),
        [](const HostCandidate &a, const HostCandidate &b) {
            if (a.principal_mu.real() != b.principal_mu.real())
                return a.principal_mu.real() > b.principal_mu.real();
            return a.principal_mu.imag() < b.principal_mu.imag();
        });
    const double spectral_tolerance = kSpectralTolerance * omega;
    for (const HostCandidate &candidate : spectrum.raw_candidates) {
        if (std::abs(candidate.harmonic_centroid) > 0.5 + 1.0e-8) continue;
        auto found = std::find_if(
            spectrum.unique_candidates.begin(), spectrum.unique_candidates.end(),
            [&](const HostCandidate &current) {
                return floquet_distance(current.principal_mu, candidate.principal_mu, omega) <=
                           spectral_tolerance &&
                    same_shifted_hill_vector(current, candidate, spectrum.dof,
                                             spectrum.harmonics, omega);
            });
        if (found == spectrum.unique_candidates.end()) {
            spectrum.unique_candidates.push_back(candidate);
        } else if (candidate.harmonic_second_moment < found->harmonic_second_moment ||
                   (candidate.harmonic_second_moment == found->harmonic_second_moment &&
                    (candidate.outer_fraction < found->outer_fraction ||
                     (candidate.outer_fraction == found->outer_fraction &&
                      candidate.relative_residual < found->relative_residual)))) {
            *found = candidate;
        }
    }
    retain_independent_gamma_modes(spectrum.unique_candidates, spectrum.dof,
                                   spectrum.harmonics, omega);
    std::sort(spectrum.unique_candidates.begin(), spectrum.unique_candidates.end(),
        [](const HostCandidate &a, const HostCandidate &b) {
            if (a.principal_mu.real() != b.principal_mu.real())
                return a.principal_mu.real() > b.principal_mu.real();
            return a.principal_mu.imag() < b.principal_mu.imag();
        });
    const double growth_tolerance = 1.0e-8 * std::max(omega, 1.0);
    for (std::size_t first = 0u; first < spectrum.unique_candidates.size();) {
        const double max_growth = spectrum.unique_candidates[first].principal_mu.real();
        std::size_t last = first + 1u;
        while (last < spectrum.unique_candidates.size() &&
               max_growth - spectrum.unique_candidates[last].principal_mu.real() <=
                   growth_tolerance) ++last;
        std::sort(spectrum.unique_candidates.begin() + static_cast<std::ptrdiff_t>(first),
                  spectrum.unique_candidates.begin() + static_cast<std::ptrdiff_t>(last),
            [](const HostCandidate &a, const HostCandidate &b) {
                if (a.principal_mu.imag() != b.principal_mu.imag())
                    return a.principal_mu.imag() < b.principal_mu.imag();
                return a.principal_mu.real() > b.principal_mu.real();
            });
        first = last;
    }
}


double replica_shift_error(const GpuSpectrum &spectrum,
                           const HostCandidate &candidate,
                           double omega, double tolerance)
{
    double plus = INFINITY;
    double minus = INFINITY;
    std::vector<const HostCandidate *> plus_span;
    std::vector<const HostCandidate *> minus_span;
    double plus_span_error = 0.0;
    double minus_span_error = 0.0;
    for (const HostCandidate &replica : spectrum.raw_candidates) {
        const double plus_error = std::abs(replica.raw_mu -
            (candidate.raw_mu + HostComplex(0.0, omega))) / omega;
        if (plus_error < plus && shifted_hill_vector_overlap(candidate, replica,
                spectrum.dof, spectrum.harmonics, 1)) plus = plus_error;
        if (plus_error <= tolerance) {
            plus_span.push_back(&replica);
            plus_span_error = std::max(plus_span_error, plus_error);
        }
        const double minus_error = std::abs(replica.raw_mu -
            (candidate.raw_mu - HostComplex(0.0, omega))) / omega;
        if (minus_error < minus && shifted_hill_vector_overlap(candidate, replica,
                spectrum.dof, spectrum.harmonics, -1)) minus = minus_error;
        if (minus_error <= tolerance) {
            minus_span.push_back(&replica);
            minus_span_error = std::max(minus_span_error, minus_error);
        }
    }
    if (plus > tolerance && shifted_hill_vector_in_subspace(candidate, plus_span,
            spectrum.dof, spectrum.harmonics, 1)) plus = plus_span_error;
    if (minus > tolerance && shifted_hill_vector_in_subspace(candidate, minus_span,
            spectrum.dof, spectrum.harmonics, -1)) minus = minus_span_error;
    return std::max(plus, minus);
}

std::vector<std::size_t> spectral_cluster_indices(
    const GpuSpectrum &spectrum, const HostCandidate &center, double omega)
{
    std::vector<std::size_t> indices;
    const double tolerance = kSpectralTolerance * omega;
    for (std::size_t i = 0u; i < spectrum.unique_candidates.size(); ++i) {
        if (floquet_distance(spectrum.unique_candidates[i].principal_mu,
                center.principal_mu, omega) <= tolerance) indices.push_back(i);
    }
    return indices;
}

std::vector<std::vector<HostComplex>> periodic_cluster_basis(
    const GpuSpectrum &spectrum, const std::vector<std::size_t> &indices,
    HostComplex reference_mu, std::size_t common_harmonics, double omega)
{
    const std::size_t common_dimension = spectrum.dof * (2u * common_harmonics + 1u);
    std::vector<std::vector<HostComplex>> basis;
    basis.reserve(indices.size());
    for (const std::size_t index : indices) {
        if (index >= spectrum.unique_candidates.size()) return {};
        const HostCandidate &candidate = spectrum.unique_candidates[index];
        const std::size_t expected_dimension = spectrum.dof * (2u * spectrum.harmonics + 1u);
        if (candidate.vector.size() != expected_dimension) return {};
        const double offset = std::round((candidate.raw_mu.imag() - reference_mu.imag()) / omega);
        if (!std::isfinite(offset) || std::abs(offset) >
                static_cast<double>(spectrum.harmonics + common_harmonics)) return {};
        const long long shift = static_cast<long long>(offset);
        std::vector<HostComplex> aligned(common_dimension, HostComplex{});
        long double full_norm = 0.0L, common_norm = 0.0L;
        for (const HostComplex value : candidate.vector) full_norm += std::norm(value);
        for (long long h = -static_cast<long long>(common_harmonics);
             h <= static_cast<long long>(common_harmonics); ++h) {
            const long long source_h = h - shift;
            if (source_h < -static_cast<long long>(spectrum.harmonics) ||
                source_h > static_cast<long long>(spectrum.harmonics)) continue;
            const std::size_t target = static_cast<std::size_t>(h +
                static_cast<long long>(common_harmonics)) * spectrum.dof;
            const std::size_t source = static_cast<std::size_t>(source_h +
                static_cast<long long>(spectrum.harmonics)) * spectrum.dof;
            for (std::size_t component = 0u; component < spectrum.dof; ++component) {
                aligned[target + component] = candidate.vector[source + component];
                common_norm += std::norm(aligned[target + component]);
            }
        }
        if (!(full_norm > 0.0L) || !(common_norm > 0.0L) || common_norm / full_norm < 0.5L)
            return {};
        basis.push_back(std::move(aligned));
    }
    return basis;
}

double periodic_degenerate_cluster_mismatch(
    const GpuSpectrum &coarse, const std::vector<std::size_t> &coarse_indices,
    const GpuSpectrum &refined, const std::vector<std::size_t> &refined_indices,
    double omega)
{
    if (coarse_indices.empty() || coarse_indices.size() != refined_indices.size() ||
        coarse_indices.front() >= coarse.unique_candidates.size() ||
        refined_indices.front() >= refined.unique_candidates.size()) return 1.0;
    const std::size_t common_harmonics = std::min(coarse.harmonics, refined.harmonics);
    const HostComplex reference_mu = coarse.unique_candidates[coarse_indices.front()].raw_mu;
    const auto left = periodic_cluster_basis(
        coarse, coarse_indices, reference_mu, common_harmonics, omega);
    const auto right = periodic_cluster_basis(
        refined, refined_indices, reference_mu, common_harmonics, omega);
    if (left.size() != coarse_indices.size() || right.size() != refined_indices.size()) return 1.0;
    return spectral::basis_invariant_subspace_mismatch(left, right);
}

// Compare finite-sample multiplicities in a common temporal gauge. Two
// different high exchange frequencies can fold to the same exponent. Their
// Fourier supports may be thousands of periods apart; preserve this distance
// algebraically without allocating rows for all intervening zero coefficients.
double finite_eigenspace_mismatch(
    const GpuSpectrum &coarse, const std::vector<std::size_t> &left,
    const GpuSpectrum &refined, const std::vector<std::size_t> &right,
    double omega)
{
    if (left.empty() || left.size() != right.size() || coarse.dof != refined.dof ||
        !coarse.dof || !(omega > 0) || !std::isfinite(omega)) return 1.0;
    if (left.size() == 1) return 0.0;
    struct Band {
        long long start;
        const std::vector<HostComplex> *vector;
        bool refined;
        std::size_t offset = 0;
    };
    std::vector<Band> bands;
    const auto reference = coarse.unique_candidates.at(left.front()).raw_mu.imag();
    const auto collect = [&](const GpuSpectrum &spectrum,
                             const std::vector<std::size_t> &indices, bool is_refined) {
        const auto size = checked_product(spectrum.dof, 2 * spectrum.harmonics + 1);
        for (const auto i : indices) {
            const auto &candidate = spectrum.unique_candidates.at(i);
            const double shift = std::round((candidate.raw_mu.imag() - reference) / omega);
            // Reject unresolved integer shifts before converting to an index.
            if (!(std::abs(shift) < 0x1p52) || candidate.vector.size() != size) return false;
            bands.push_back({static_cast<long long>(shift) - static_cast<long long>(spectrum.harmonics),
                             &candidate.vector, is_refined});
        }
        return true;
    };
    if (!collect(coarse, left, false) || !collect(refined, right, true)) return 1.0;
    std::sort(bands.begin(), bands.end(), [](const Band &a, const Band &b) { return a.start < b.start; });
    long long end = bands.front().start;
    std::size_t blocks = 0;
    for (auto &band : bands) {
        const auto overlap = static_cast<std::size_t>(std::max(0LL, end - band.start));
        band.offset = blocks - overlap;
        const auto width = band.vector->size() / coarse.dof;
        blocks = std::max(blocks, band.offset + width);
        end = std::max(end, band.start + static_cast<long long>(width));
    }
    const auto dimension = checked_product(blocks, coarse.dof);
    const auto bytes = checked_product(checked_product(dimension, left.size()), sizeof(HostComplex));
    // Include both bases and their two orthonormal copies.
    if (bytes > kHostCertificateByteLimit / 4)
        throw std::length_error("aligned finite Hill cluster exceeds the 256 MiB host certification bound");
    std::vector<std::vector<HostComplex>> a, b;
    for (const auto &band : bands) {
        auto &basis = band.refined ? b : a;
        auto &column = basis.emplace_back(dimension);
        std::copy(band.vector->begin(), band.vector->end(), column.data() + band.offset * coarse.dof);
    }
    return spectral::basis_invariant_subspace_mismatch(a, b);
}

// A request can end inside a multiplet. Keep all centered members for
// certification and reuse the projection cost for the selected rows.
struct LeadingCluster {
    std::vector<std::size_t> members;
    std::vector<std::size_t> rows;
};

std::vector<LeadingCluster> leading_clusters(const GpuSpectrum &spectrum, std::size_t count, double omega)
{
    std::vector<LeadingCluster> groups;
    for (std::size_t i = 0; i < count; ++i) {
        auto members = spectral_cluster_indices(spectrum, spectrum.unique_candidates[i], omega);
        auto it = std::find_if(groups.begin(), groups.end(),
            [&](const LeadingCluster &g) { return g.members == members; });
        if (it == groups.end()) groups.push_back({std::move(members), {i}});
        else it->rows.push_back(i);
    }
    return groups;
}

std::vector<std::size_t> minimum_cost_matching(
    const GpuSpectrum &coarse, const GpuSpectrum &refined,
    std::size_t count, double omega, double &maximum_error)
{
    maximum_error = 0.0;
    if (coarse.unique_candidates.size() < count ||
        refined.unique_candidates.size() < count || count == 0u) return {};
    if (!(omega > 0) || !std::isfinite(omega) ||
        coarse.periodic_cell_bloch != refined.periodic_cell_bloch) return {};
    std::vector<double> cost(checked_product(count, count));
    std::vector<double> refinement(cost.size());
    const auto left = leading_clusters(coarse, count, omega);
    const auto right = leading_clusters(refined, count, omega);
    for (const auto &a : left) {
        for (const auto &b : right) {
            const double mismatch = coarse.periodic_cell_bloch
                ? periodic_degenerate_cluster_mismatch(coarse, a.members, refined, b.members, omega)
                : finite_eigenspace_mismatch(coarse, a.members, refined, b.members, omega);
            for (const std::size_t i : a.rows) {
                for (const std::size_t j : b.rows) {
                    const double distance = floquet_distance(coarse.unique_candidates[i].principal_mu,
                        refined.unique_candidates[j].principal_mu, omega) / omega;
                    cost[i * count + j] = distance + mismatch;
                    refinement[i * count + j] = std::max(distance, mismatch);
                }
            }
        }
    }
    std::vector<double> row_potential(count + 1u, 0.0);
    std::vector<double> column_potential(count + 1u, 0.0);
    std::vector<std::size_t> row_at_column(count + 1u, 0u);
    std::vector<std::size_t> previous_column(count + 1u, 0u);
    for (std::size_t row = 1u; row <= count; ++row) {
        row_at_column[0] = row;
        std::size_t current = 0u;
        std::vector<double> best(count + 1u, INFINITY);
        std::vector<bool> used(count + 1u, false);
        do {
            used[current] = true;
            const std::size_t current_row = row_at_column[current];
            double delta = INFINITY;
            std::size_t next = 0u;
            for (std::size_t column = 1u; column <= count; ++column) {
                if (used[column]) continue;
                const double reduced = cost[(current_row - 1u) * count + column - 1u] -
                    row_potential[current_row] - column_potential[column];
                if (reduced < best[column]) {
                    best[column] = reduced;
                    previous_column[column] = current;
                }
                if (best[column] < delta) {
                    delta = best[column];
                    next = column;
                }
            }
            if (!std::isfinite(delta) || next == 0u) return {};
            for (std::size_t column = 0u; column <= count; ++column) {
                if (used[column]) {
                    row_potential[row_at_column[column]] += delta;
                    column_potential[column] -= delta;
                } else {
                    best[column] -= delta;
                }
            }
            current = next;
        } while (row_at_column[current] != 0u);
        do {
            const std::size_t next = previous_column[current];
            row_at_column[current] = row_at_column[next];
            current = next;
        } while (current != 0u);
    }
    std::vector<std::size_t> matching(count, count);
    for (std::size_t column = 1u; column <= count; ++column) {
        const std::size_t row = row_at_column[column];
        if (row == 0u || row > count || matching[row - 1u] != count) return {};
        matching[row - 1u] = column - 1u;
        maximum_error = std::max(maximum_error, refinement[(row - 1u) * count + column - 1u]);
    }
    return matching;
}

bool run_spectrum(Workspace &workspace, const FloquetHillProblem &problem,
                  const double *phase_rad, const double *phase_derivative,
                  const double *e1_data, const double *e2_data,
                  std::size_t phases, Buffer<Complex64> &original_matrix,
                  std::size_t dimension, std::size_t dof, std::size_t harmonics,
                  GpuSpectrum &spectrum, FloquetHillStatus &status,
                  std::string &error)
{
    if (dimension == 0u || dimension >
        static_cast<std::size_t>(std::numeric_limits<int>::max())) {
        error = "GPU Floquet-Hill dimension exceeds the cuSOLVER integer interface";
        status = FloquetHillStatus::invalid_input;
        return false;
    }
    const int n = static_cast<int>(dimension);
    const std::size_t matrix_values = checked_product(dimension, dimension);
    Buffer<Complex64> solver_matrix(workspace, matrix_values);
    Buffer<Complex64> eigenvalues(workspace, dimension);
    Buffer<Complex64> eigenvectors(workspace, matrix_values);
    Buffer<Complex64> matrix_action(workspace, matrix_values);
    Buffer<int> info(workspace, 1u);
    Buffer<EigenMetrics> metrics(workspace, dimension);

    double matrix_norm = 0.0;
    for (std::size_t offset = 0u; offset < matrix_values;) {
        const std::size_t count = std::min<std::size_t>(
            matrix_values - offset, static_cast<std::size_t>(std::numeric_limits<int>::max()));
        double partial = 0.0;
        check_blas(cublasDznrm2(workspace.blas(), static_cast<int>(count),
            reinterpret_cast<const cuDoubleComplex *>(original_matrix.data()) + offset,
            1, &partial), "measure original GPU Hill matrix norm");
        matrix_norm = hypot(matrix_norm, partial);
        offset += count;
    }

    Buffer<Complex64> reflector;
    Buffer<Complex64> isolated_matrix;
    bool isolated = false;
    Buffer<Complex64> unresolved_phase;
    HostComplex phase_eigenvalue{};
    std::vector<HostComplex> isolated_phase_vector;
    double isolated_phase_relative_residual = INFINITY;
    double phase_diag[4] = {INFINITY, INFINITY, 0.0, INFINITY};
    if (problem.orbit_kind != FloquetHillOrbitKind::driven_2b) {
        Buffer<Complex64> phase_vector(workspace, dimension);
        Buffer<Complex64> phase_action(workspace, dimension);
        Buffer<double> phase_energy(workspace, 1u);
        Buffer<double> phase_quality(workspace, 4u);
        const unsigned int blocks = static_cast<unsigned int>((dimension + 255u) / 256u);
        phase_vector_kernel<<<blocks, 256u, 0u, workspace.stream()>>>(
            workspace.counter(), phase_rad, phase_derivative, e1_data, e2_data,
            phases, dof / 2u, harmonics, phase_vector.data(), phase_energy.data());
        workspace.launched("GPU Floquet phase vector");
        const cuDoubleComplex one = make_cuDoubleComplex(1.0, 0.0);
        const cuDoubleComplex zero = make_cuDoubleComplex(0.0, 0.0);
        check_blas(cublasZgemv(workspace.blas(), CUBLAS_OP_N, n, n, &one,
            reinterpret_cast<const cuDoubleComplex *>(original_matrix.data()), n,
            reinterpret_cast<const cuDoubleComplex *>(phase_vector.data()), 1, &zero,
            reinterpret_cast<cuDoubleComplex *>(phase_action.data()), 1),
            "apply GPU Hill matrix to autonomous phase direction");
        double phase_vector_norm = 0.0;
        double phase_action_norm = 0.0;
        check_blas(cublasDznrm2(workspace.blas(), n,
            reinterpret_cast<const cuDoubleComplex *>(phase_vector.data()), 1,
            &phase_vector_norm), "measure autonomous phase-vector norm");
        check_blas(cublasDznrm2(workspace.blas(), n,
            reinterpret_cast<const cuDoubleComplex *>(phase_action.data()), 1,
            &phase_action_norm), "measure autonomous phase residual norm");
        phase_residual_kernel<<<1u, 1u, 0u, workspace.stream()>>>(
            workspace.counter(), phases, phase_energy.data(), phase_vector_norm,
            phase_action_norm, problem.angular_frequency_rad_s, phase_quality.data());
        workspace.launched("GPU Floquet phase residual");
        phase_quality.download(phase_diag, 4u);
        if (!(phase_diag[0] <= problem.max_outer_harmonic_fraction) ||
            !(phase_diag[1] <= problem.hill_residual_rtol)) {
            char diagnostic[240]{};
            std::snprintf(diagnostic, sizeof(diagnostic),
                "GPU autonomous phase direction failed: band loss=%.6e, residual=%.6e",
                phase_diag[0], phase_diag[1]);
            error = diagnostic;
            status = FloquetHillStatus::residual_rejected;
            return false;
        }
        const double roundoff = 64.0 * std::numeric_limits<double>::epsilon();
        isolated = phase_diag[0] <= roundoff && phase_diag[3] <= roundoff * matrix_norm;
        if (isolated) {
            const double length = phase_diag[2];
            Complex64 first{};
            phase_vector.download(&first, 1u);
            const double reflector_norm = sqrt(2.0 * length *
                (length + hypot(first.real, first.imag)));
            if (!(reflector_norm > 0.0) || !std::isfinite(reflector_norm)) {
                error = "GPU autonomous phase reflector has an invalid norm";
                status = FloquetHillStatus::residual_rejected;
                return false;
            }
            reflector = Buffer<Complex64>(workspace, dimension);
            form_reflector_kernel<<<blocks, 256u, 0u, workspace.stream()>>>(
                workspace.counter(), phase_vector.data(), dimension, length,
                reflector_norm, reflector.data());
            workspace.launched("GPU Floquet phase reflector");
            Buffer<Complex64> matrix_u(workspace, dimension);
            Buffer<Complex64> u_adjoint_matrix(workspace, dimension);
            const cuDoubleComplex one = make_cuDoubleComplex(1.0, 0.0);
            const cuDoubleComplex zero = make_cuDoubleComplex(0.0, 0.0);
            check_blas(cublasZgemv(workspace.blas(), CUBLAS_OP_N, n, n, &one,
                reinterpret_cast<const cuDoubleComplex *>(original_matrix.data()), n,
                reinterpret_cast<const cuDoubleComplex *>(reflector.data()), 1, &zero,
                reinterpret_cast<cuDoubleComplex *>(matrix_u.data()), 1),
                "multiply GPU Hill matrix by phase reflector");
            check_blas(cublasZgemv(workspace.blas(), CUBLAS_OP_C, n, n, &one,
                reinterpret_cast<const cuDoubleComplex *>(original_matrix.data()), n,
                reinterpret_cast<const cuDoubleComplex *>(reflector.data()), 1, &zero,
                reinterpret_cast<cuDoubleComplex *>(u_adjoint_matrix.data()), 1),
                "multiply phase reflector adjoint by GPU Hill matrix");
            conjugate_complex_vector_kernel<<<blocks, 256u, 0u, workspace.stream()>>>(
                workspace.counter(), dimension, u_adjoint_matrix.data());
            workspace.launched("GPU Floquet phase adjoint row");
            cuDoubleComplex scalar{};
            check_blas(cublasZdotc(workspace.blas(), n,
                reinterpret_cast<const cuDoubleComplex *>(reflector.data()), 1,
                reinterpret_cast<const cuDoubleComplex *>(matrix_u.data()), 1, &scalar),
                "form GPU phase block scalar");
            isolated_matrix = Buffer<Complex64>(workspace, matrix_values);
            isolate_phase_block_kernel<<<static_cast<unsigned>((matrix_values + 255u) / 256u),
                256u, 0u, workspace.stream()>>>(
                    workspace.counter(), original_matrix.data(), reflector.data(),
                    matrix_u.data(), u_adjoint_matrix.data(),
                    {cuCreal(scalar), cuCimag(scalar)}, dimension,
                    isolated_matrix.data());
            workspace.launched("GPU Floquet phase block isolation");
            Complex64 diagonal{};
            isolated_matrix.download(&diagonal, 1u);
            phase_eigenvalue = {diagonal.real, diagonal.imag};
            Buffer<Complex64> phase_mode_device(workspace, dimension);
            phase_eigenvector_kernel<<<blocks, 256u, 0u, workspace.stream()>>>(
                workspace.counter(), reflector.data(), dimension, phase_mode_device.data());
            workspace.launched("GPU Floquet isolated phase vector");
            Buffer<Complex64> phase_mode_action(workspace, dimension);
            Buffer<Complex64> phase_eigen_residual(workspace, dimension);
            check_blas(cublasZgemv(workspace.blas(), CUBLAS_OP_N, n, n, &one,
                reinterpret_cast<const cuDoubleComplex *>(original_matrix.data()), n,
                reinterpret_cast<const cuDoubleComplex *>(phase_mode_device.data()), 1, &zero,
                reinterpret_cast<cuDoubleComplex *>(phase_mode_action.data()), 1),
                "apply original GPU Hill matrix to isolated phase eigenvector");
            form_isolated_phase_residual_kernel<<<blocks, 256u, 0u, workspace.stream()>>>(
                workspace.counter(), phase_mode_action.data(), phase_mode_device.data(),
                dimension, {phase_eigenvalue.real(), phase_eigenvalue.imag()},
                phase_eigen_residual.data());
            workspace.launched("form_isolated_phase_residual_kernel");
            double exact_phase_residual = 0.0;
            double isolated_vector_norm = 0.0;
            check_blas(cublasDznrm2(workspace.blas(), n,
                reinterpret_cast<const cuDoubleComplex *>(phase_eigen_residual.data()), 1,
                &exact_phase_residual), "measure isolated phase eigenpair defect");
            check_blas(cublasDznrm2(workspace.blas(), n,
                reinterpret_cast<const cuDoubleComplex *>(phase_mode_device.data()), 1,
                &isolated_vector_norm), "measure isolated phase vector norm");
            exact_phase_residual /= fmax(matrix_norm * isolated_vector_norm +
                hypot(phase_eigenvalue.real(), phase_eigenvalue.imag()) * isolated_vector_norm,
                DBL_MIN);
            isolated_phase_relative_residual = exact_phase_residual;
            if (std::isfinite(exact_phase_residual) &&
                exact_phase_residual <= problem.hill_residual_rtol) {
                std::vector<Complex64> phase_device_host(dimension);
                phase_mode_device.download(phase_device_host.data(), dimension);
                isolated_phase_vector.resize(dimension);
                for (std::size_t i = 0u; i < dimension; ++i)
                    isolated_phase_vector[i] = {phase_device_host[i].real,
                                                phase_device_host[i].imag};
            } else {
                isolated = false;
                isolated_matrix = Buffer<Complex64>();
                reflector = Buffer<Complex64>();
                if (problem.orbit_kind == FloquetHillOrbitKind::auto_oscillator_2c) {
                    error = "GPU 2C failed to recover the phase line in the original matrix";
                    status = FloquetHillStatus::residual_rejected;
                    return false;
                }
                isolated_phase_vector.clear();
            }
        }
        if (!isolated && problem.orbit_kind == FloquetHillOrbitKind::auto_oscillator_2c)
            unresolved_phase = std::move(phase_vector);
    }

    Buffer<Complex64> *matrix_to_solve = isolated ? &isolated_matrix : &original_matrix;
    solver_matrix.copy_from(matrix_to_solve->data(), matrix_values);
    // CUDA 12.6 exposes only Xgeev's default CUSOLVER_ALG_0. It has no ALG_1
    // mixed-precision option; the default parameters therefore pin this solve
    // to the documented FP64 algorithm without a CPU eigensolver fallback.
    solve_fp64_hill_xgeev(workspace, n, solver_matrix.data(), eigenvalues.data(),
                          eigenvectors.data(), info.data(), kHostCertificateByteLimit);
    int info_value = -1;
    info.download(&info_value, 1u);
    if (info_value != 0) {
        error = "FP64 Xgeev did not converge the full GPU Hill spectrum";
        status = FloquetHillStatus::eigenproblem_failed;
        return false;
    }
    if (isolated) {
        apply_reflector_to_columns_kernel<<<static_cast<unsigned>((dimension + 255u) / 256u),
            256u, 0u, workspace.stream()>>>(
                workspace.counter(), reflector.data(), dimension, eigenvectors.data());
        workspace.launched("GPU Floquet transform phase-isolated eigenvectors");
    }
    {
        ScopedTimer timer(workspace, workspace.stats().linear_solve_seconds);
        const cuDoubleComplex one = make_cuDoubleComplex(1.0, 0.0);
        const cuDoubleComplex zero = make_cuDoubleComplex(0.0, 0.0);
        check_blas(cublasZgemm(workspace.blas(), CUBLAS_OP_N, CUBLAS_OP_N,
            n, n, n, &one,
            reinterpret_cast<const cuDoubleComplex *>(original_matrix.data()), n,
            reinterpret_cast<const cuDoubleComplex *>(eigenvectors.data()), n,
            &zero, reinterpret_cast<cuDoubleComplex *>(matrix_action.data()), n),
            "apply original GPU Hill matrix to all eigenvectors");
    }
    eigen_metrics_kernel<<<static_cast<unsigned>((dimension + 255u) / 256u),
        256u, 0u, workspace.stream()>>>(
            workspace.counter(), matrix_action.data(), eigenvectors.data(),
            eigenvalues.data(), dimension, dof, harmonics, matrix_norm, metrics.data());
    workspace.launched("GPU Floquet eigenpair residual and harmonic certificate");

    std::vector<Complex64> host_eigenvalues(dimension);
    std::vector<EigenMetrics> host_metrics(dimension);
    eigenvalues.download(host_eigenvalues.data(), dimension);
    metrics.download(host_metrics.data(), dimension);
    std::vector<std::size_t> valid_indices;
    std::vector<std::size_t> centered_indices;
    valid_indices.reserve(dimension);
    for (std::size_t i = 0u; i < dimension; ++i) {
        const Complex64 mu = host_eigenvalues[i];
        const EigenMetrics metric = host_metrics[i];
        if (std::isfinite(mu.real) && std::isfinite(mu.imag) &&
            std::isfinite(metric.relative_residual) &&
            std::isfinite(metric.harmonic_centroid) &&
            metric.relative_residual <= problem.hill_residual_rtol) {
            valid_indices.push_back(i);
            if (std::abs(metric.harmonic_centroid) <= 0.5 + 1.0e-8) {
                centered_indices.push_back(i);
            }
        }
    }
    if (!isolated && problem.orbit_kind == FloquetHillOrbitKind::auto_oscillator_2c &&
        !resolve_physical_phase(workspace, problem, host_eigenvalues, centered_indices,
                                unresolved_phase, phase_diag[2], eigenvectors.data(),
                                phase_eigenvalue, error)) {
        status = FloquetHillStatus::convergence_rejected;
        return false;
    }
    std::sort(valid_indices.begin(), valid_indices.end(), [&](std::size_t a, std::size_t b) {
        return host_eigenvalues[a].imag < host_eigenvalues[b].imag;
    });
    const std::vector<std::size_t> selected_modes = select_gpu_hill_mode_indices(
        host_eigenvalues, valid_indices, centered_indices, problem.num_exponents,
        problem.angular_frequency_rad_s, problem.replica_shift_rtol,
        problem.orbit_kind == FloquetHillOrbitKind::driven_2b);
    std::vector<std::uint64_t> selected_indices;
    selected_indices.reserve(selected_modes.size());
    for (const std::size_t index : selected_modes)
        selected_indices.push_back(static_cast<std::uint64_t>(index));
    const std::size_t selected_values = checked_product(dimension, selected_indices.size());
    const std::size_t selected_bytes = checked_product(selected_values, sizeof(Complex64));
    if (selected_bytes > kHostCertificateByteLimit) {
        error = "selected GPU Hill eigenvectors exceed the 256 MiB host certification bound";
        status = FloquetHillStatus::eigenproblem_failed;
        return false;
    }
    StorageEstimate selected_estimate;
    selected_estimate.add<std::uint64_t>(selected_indices.size());
    selected_estimate.add<Complex64>(selected_values);
    selected_estimate.require_available("GPU selected Hill eigenvectors");
    Buffer<std::uint64_t> device_indices(workspace, selected_indices.size());
    Buffer<Complex64> selected_vectors(workspace, selected_values);
    if (!selected_indices.empty()) {
        device_indices.upload(selected_indices.data(), selected_indices.size());
        gather_eigenvectors_kernel<<<static_cast<unsigned>((selected_values + 255u) / 256u),
            256u, 0u, workspace.stream()>>>(
                workspace.counter(), eigenvectors.data(), device_indices.data(),
                dimension, selected_indices.size(), selected_vectors.data());
        workspace.launched("GPU Floquet selected-vector gather");
    }
    std::vector<Complex64> host_vectors(selected_values);
    if (!host_vectors.empty()) selected_vectors.download(host_vectors.data(), host_vectors.size());

    spectrum = {};
    spectrum.dimension = dimension;
    spectrum.dof = dof;
    spectrum.harmonics = harmonics;
    spectrum.periodic_cell_bloch = problem.periodic_cell_bloch;
    const double phase_root_tolerance =
        kSpectralTolerance * problem.angular_frequency_rad_s;
    for (const std::size_t index : valid_indices) {
        const Complex64 value = host_eigenvalues[index];
        if (std::hypot(value.real, value.imag) <= phase_root_tolerance)
            ++spectrum.phase_root_count;
    }
    spectrum.phase_band_loss = phase_diag[0];
    spectrum.phase_residual = phase_diag[1];
    spectrum.phase_isolated = isolated;
    spectrum.phase_eigenvalue = phase_eigenvalue;
    if (problem.orbit_kind == FloquetHillOrbitKind::auto_oscillator_2c) {
        const auto rho = std::exp(kTwoPi * spectrum.phase_eigenvalue / problem.angular_frequency_rad_s);
        if (!(std::abs(rho - HostComplex{1.0, 0.0}) <= problem.goldstone_multiplier_tol)) {
            error = "GPU 2C physical phase eigenpair is outside the Goldstone tolerance";
            status = FloquetHillStatus::convergence_rejected;
            return false;
        }
    }
    for (std::size_t candidate_index = 0u; candidate_index < selected_indices.size();
         ++candidate_index) {
        const std::size_t eig_index = static_cast<std::size_t>(selected_indices[candidate_index]);
        const Complex64 mu = host_eigenvalues[eig_index];
        const EigenMetrics metric = host_metrics[eig_index];
        HostCandidate candidate;
        candidate.raw_mu = {mu.real, mu.imag};
        candidate.principal_mu = canonical_exponent(candidate.raw_mu,
                                                     problem.angular_frequency_rad_s);
        candidate.relative_residual = metric.relative_residual;
        candidate.outer_fraction = metric.outer_fraction;
        candidate.harmonic_centroid = metric.harmonic_centroid;
        candidate.harmonic_second_moment = metric.harmonic_second_moment;
        candidate.vector.resize(dimension);
        for (std::size_t row = 0u; row < dimension; ++row) {
            const Complex64 value = host_vectors[candidate_index * dimension + row];
            candidate.vector[row] = {value.real, value.imag};
        }
        spectrum.raw_candidates.push_back(std::move(candidate));
    }
    if (isolated && !isolated_phase_vector.empty()) {
        HostCandidate phase;
        phase.raw_mu = phase_eigenvalue;
        phase.principal_mu = canonical_exponent(phase.raw_mu,
                                                 problem.angular_frequency_rad_s);
        phase.relative_residual = isolated_phase_relative_residual;
        long double total_energy = 0.0L;
        long double outer_energy = 0.0L;
        long double first_moment = 0.0L;
        long double second_moment = 0.0L;
        for (std::size_t row = 0u; row < dimension; ++row) {
            const long long harmonic = static_cast<long long>(row / dof) -
                static_cast<long long>(harmonics);
            const long double energy = std::norm(isolated_phase_vector[row]);
            total_energy += energy;
            first_moment += static_cast<long double>(harmonic) * energy;
            second_moment += static_cast<long double>(harmonic * harmonic) * energy;
            if (row / dof == 0u || row / dof == 2u * harmonics)
                outer_energy += energy;
        }
        phase.outer_fraction = total_energy > 0.0L
            ? std::sqrt(static_cast<double>(outer_energy / total_energy)) : 1.0;
        phase.harmonic_centroid = total_energy > 0.0L
            ? static_cast<double>(first_moment / total_energy) : INFINITY;
        phase.harmonic_second_moment = total_energy > 0.0L
            ? static_cast<double>(second_moment / total_energy) : INFINITY;
        phase.vector = std::move(isolated_phase_vector);
        auto matching = spectrum.raw_candidates.end();
        std::size_t matches = 0u;
        for (auto it = spectrum.raw_candidates.begin();
             it != spectrum.raw_candidates.end(); ++it) {
            if (std::abs(it->raw_mu - phase.raw_mu) <=
                    kSpectralTolerance * problem.angular_frequency_rad_s &&
                shifted_hill_vector_overlap(phase, *it, dof, harmonics, 0)) {
                matching = it;
                ++matches;
            }
        }
        if (matches == 1u) *matching = std::move(phase);
        else if (matches == 0u) spectrum.raw_candidates.push_back(std::move(phase));
    }
    // The isolated phase vector can rotate a degenerate Floquet basis. Always
    // rebuild the centered spectrum and rank shifted Jordan/replica clusters.
    order_gpu_hill_spectrum(spectrum, problem.angular_frequency_rad_s);
    return true;
}

} // namespace

std::vector<std::size_t> select_gpu_hill_mode_indices(
    const std::vector<Complex64> &eigenvalues,
    const std::vector<std::size_t> &valid_indices,
    const std::vector<std::size_t> &centered_indices,
    std::size_t requested, double omega, double replica_shift_rtol,
    bool forced_growth_cut)
{
    std::vector<bool> selected(eigenvalues.size(), false);
    std::vector<std::size_t> valid = valid_indices;
    std::sort(valid.begin(), valid.end(), [&](std::size_t a, std::size_t b) {
        return eigenvalues[a].imag < eigenvalues[b].imag;
    });
    std::vector<std::size_t> centered = centered_indices;
    if (forced_growth_cut && !centered.empty()) {
        std::sort(centered.begin(), centered.end(), [&](std::size_t a, std::size_t b) {
            const HostComplex ap = canonical_exponent(
                HostComplex(eigenvalues[a].real, eigenvalues[a].imag), omega);
            const HostComplex bp = canonical_exponent(
                HostComplex(eigenvalues[b].real, eigenvalues[b].imag), omega);
            if (ap.real() != bp.real()) return ap.real() > bp.real();
            return ap.imag() < bp.imag();
        });
        const std::size_t count = std::min(requested, centered.size());
        if (count != 0u) {
            const double tolerance = 1.0e-8 * std::max(omega, 1.0);
            const double cutoff = eigenvalues[centered[count - 1u]].real;
            for (const std::size_t index : centered)
                if (eigenvalues[index].real >= cutoff - tolerance) selected[index] = true;
        }
    } else {
        for (const std::size_t index : centered) selected[index] = true;
    }
    // Both supported HBM lanes certify +/- replicas. Autonomous 2A/2C keep
    // every centered eigenline, independent of the requested output count,
    // so a phase/Goldstone mode outside the leading cut remains available.
    {
        const double replica_window = replica_shift_rtol * omega;
        for (const std::size_t center : centered) {
            if (!selected[center]) continue;
            const Complex64 base = eigenvalues[center];
            for (const double sign : {-1.0, 1.0}) {
                const double target = base.imag + sign * omega;
                auto it = std::lower_bound(valid.begin(), valid.end(), target - replica_window,
                    [&](std::size_t index, double value) {
                        return eigenvalues[index].imag < value;
                    });
                for (; it != valid.end() && eigenvalues[*it].imag <= target + replica_window; ++it) {
                    const Complex64 candidate = eigenvalues[*it];
                    if (std::hypot(candidate.real - base.real, candidate.imag - target) <=
                        replica_window) selected[*it] = true;
                }
            }
        }
    }
    std::vector<std::size_t> result;
    for (std::size_t i = 0u; i < selected.size(); ++i)
        if (selected[i]) result.push_back(i);
    return result;
}

void order_gpu_hill_spectrum(HillSpectrum &spectrum, double omega)
{
    for (HillHostCandidate &candidate : spectrum.raw_candidates)
        candidate.principal_mu = canonical_exponent(candidate.raw_mu, omega);
    sort_spectrum(spectrum, omega);
}

std::vector<std::size_t> match_gpu_hill_spectra(
    const HillSpectrum &coarse, const HillSpectrum &refined,
    std::size_t count, double omega, double &maximum_error)
{
    return minimum_cost_matching(coarse, refined, count, omega, maximum_error);
}

FloquetHillStatus solve_floquet_hill(const FloquetHillProblem &problem,
                                     OrbitField &field,
                                     FloquetHillResult *out_result,
                                     char *error_message,
                                     std::size_t error_capacity) noexcept
{
    if (out_result == nullptr) {
        write_error(error_message, error_capacity, "GPU Floquet-Hill result pointer is null");
        return FloquetHillStatus::invalid_input;
    }
    *out_result = {};
    if (error_message != nullptr && error_capacity != 0u) error_message[0] = '\0';
    Workspace &workspace = field.workspace();
    const bool conservative_2a = problem.orbit_kind == FloquetHillOrbitKind::conservative_2a;
    const bool driven_2b = problem.orbit_kind == FloquetHillOrbitKind::driven_2b;
    const bool autonomous_2c = problem.orbit_kind == FloquetHillOrbitKind::auto_oscillator_2c;
    const bool autonomous = conservative_2a || autonomous_2c;
    auto interrupted = [&]() noexcept {
        return problem.should_interrupt != nullptr &&
            problem.should_interrupt(problem.interrupt_user_context);
    };
    try {
        Dimensions dimensions{};
        std::string error;
        if (!validate_problem(problem, field, dimensions, error)) {
            write_error(error_message, error_capacity, error);
            return FloquetHillStatus::invalid_input;
        }
        FloquetHillResult result{};
        result.phase_count = problem.phase_count;
        result.operator_phase_count = dimensions.phases;
        result.spin_count = dimensions.spins;
        result.hill_harmonics = problem.hill_harmonics;
        result.refinement_hill_harmonics = dimensions.refined_harmonics;
        result.complex_matrix_dimension = dimensions.refined_dimension;
        result.field_sample_count = checked_product(dimensions.phases,
            checked_product(dimensions.dof, 1u) + 1u);

        const std::size_t stride = checked_product(problem.spin_count, 3u);
        const std::size_t source_values = checked_product(problem.phase_count, stride);
        const std::size_t modes = problem.phase_count / 2u + 1u;
        const std::size_t coefficient_values = checked_product(stride, modes);
        const std::size_t frame_values = dimensions.orbit_values;
        const std::size_t refined_matrix_values = checked_product(
            dimensions.refined_dimension, dimensions.refined_dimension);
        const std::size_t coarse_matrix_values = checked_product(
            dimensions.coarse_dimension, dimensions.coarse_dimension);
        const std::size_t jvp_directions = std::min(kJvpDirectionBatch, dimensions.dof);
        const std::size_t jvp_values = checked_product(
            checked_product(dimensions.phases, jvp_directions), stride);
        StorageEstimate base_estimate;
        base_estimate.add<double>(source_values);
        base_estimate.add<double>(problem.spin_count);
        base_estimate.add<double>(dimensions.phases);
        base_estimate.add<Complex64>(coefficient_values);
        base_estimate.add<double>(checked_product(frame_values, 5u));
        if (autonomous_2c) base_estimate.add<double>(frame_values);
        base_estimate.add<double>(checked_product(dimensions.phases, problem.spin_count));
        if (problem.periodic_cell_bloch) {
            base_estimate.add<Complex64>(dimensions.generator_values);
        } else {
            base_estimate.add<double>(dimensions.generator_values);
        }
        base_estimate.add<OrbitDiagnostics>(1u);
        base_estimate.add<int>(1u);
        StorageEstimate jvp_estimate;
        jvp_estimate.bytes = base_estimate.bytes;
        const std::size_t jvp_buffers = autonomous_2c ? 3u : 2u;
        if (problem.periodic_cell_bloch) {
            jvp_estimate.add<Complex64>(checked_product(jvp_values, 2u));
        } else {
            jvp_estimate.add<double>(checked_product(jvp_values, jvp_buffers));
        }
        StorageEstimate dense_estimate;
        dense_estimate.bytes = base_estimate.bytes;
        dense_estimate.add<Complex64>(refined_matrix_values);
        dense_estimate.add<Complex64>(coarse_matrix_values);
        dense_estimate.add<Complex64>(checked_product(refined_matrix_values, 4u));
        dense_estimate.add<Complex64>(checked_product(dimensions.refined_dimension, 8u));
        dense_estimate.add<EigenMetrics>(dimensions.refined_dimension);
        dense_estimate.add<std::uint64_t>(dimensions.refined_dimension);
        dense_estimate.add<double>(8u);
        dense_estimate.add<unsigned char>(std::min(
            kHostCertificateByteLimit,
            checked_product(refined_matrix_values, sizeof(Complex64))));
        StorageEstimate solve_estimate;
        solve_estimate.bytes = std::max(jvp_estimate.bytes, dense_estimate.bytes);
        solve_estimate.require_available("GPU Floquet-Hill K/K+1 discretization");

        auto assembly_timer = std::make_unique<ScopedTimer>(
            workspace, workspace.stats().assembly_seconds);
        Buffer<double> source_orbit(workspace, source_values);
        Buffer<double> alpha(workspace, problem.spin_count);
        Buffer<double> phase_rad(workspace, dimensions.phases);
        Buffer<Complex64> fourier(workspace, coefficient_values);
        Buffer<double> magnetization(workspace, dimensions.orbit_values);
        Buffer<double> phase_derivative(workspace, dimensions.orbit_values);
        Buffer<double> effective_field(workspace, dimensions.orbit_values);
        Buffer<double> base_torque;
        if (autonomous_2c) base_torque = Buffer<double>(workspace, dimensions.orbit_values);
        Buffer<double> e1(workspace, frame_values);
        Buffer<double> e2(workspace, frame_values);
        Buffer<double> connection(workspace, checked_product(dimensions.phases, problem.spin_count));
        Buffer<double> generators;
        Buffer<Complex64> periodic_generators;
        if (problem.periodic_cell_bloch) {
            periodic_generators = Buffer<Complex64>(workspace, dimensions.generator_values);
        } else {
            generators = Buffer<double>(workspace, dimensions.generator_values);
        }
        Buffer<OrbitDiagnostics> orbit_diagnostics(workspace, 1u);

        source_orbit.upload(problem.orbit_m_aos, source_values);
        alpha.upload(problem.alpha_by_spin, problem.spin_count);
        orbit_fourier_kernel<<<static_cast<unsigned>((coefficient_values + 255u) / 256u),
            256u, 0u, workspace.stream()>>>(
                workspace.counter(), source_orbit.data(), problem.phase_count,
                stride, fourier.data(), modes);
        workspace.launched("GPU Floquet saved-orbit Fourier transform");
        interpolate_orbit_kernel<<<static_cast<unsigned>((dimensions.orbit_values + 255u) / 256u),
            256u, 0u, workspace.stream()>>>(
                workspace.counter(), source_orbit.data(), fourier.data(),
                problem.phase_count, dimensions.phases, stride, modes,
                problem.phase_rad[0], phase_rad.data(), magnetization.data(),
                phase_derivative.data());
        workspace.launched("GPU Floquet periodic-orbit interpolation");

        const unsigned int spin_blocks =
            static_cast<unsigned int>((problem.spin_count + 127u) / 128u);
        const unsigned int sample_blocks =
            static_cast<unsigned int>((dimensions.phases * problem.spin_count + 255u) / 256u);
        int frame_bad = 0;
        Buffer<int> frame_status(workspace, 1u);
        frame_status.zero();
        tangent_frame_kernel<<<spin_blocks, 128u, 0u, workspace.stream()>>>(
            workspace.counter(), magnetization.data(), dimensions.phases,
            problem.spin_count, e1.data(), e2.data(), frame_status.data());
        workspace.launched("GPU Floquet periodic tangent frame");
        frame_status.download(&frame_bad, 1u);
        if (frame_bad != 0) {
            write_error(error_message, error_capacity,
                "GPU Floquet orbit contains unresolved antipodal or non-finite tangent transport");
            return FloquetHillStatus::residual_rejected;
        }
        tangent_connection_kernel<<<sample_blocks, 256u, 0u, workspace.stream()>>>(
            workspace.counter(), e1.data(), e2.data(), dimensions.phases,
            problem.spin_count, problem.angular_frequency_rad_s, connection.data());
        workspace.launched("GPU Floquet tangent-frame connection");

        field.evaluate_batch(magnetization.data(), dimensions.phases,
                             effective_field.data(),
                             autonomous_2c ? base_torque.data() : nullptr,
                             autonomous_2c ? problem.current_density_a_per_m2 : 0.0);
        if (driven_2b) {
            add_rf_kernel<<<sample_blocks, 256u, 0u, workspace.stream()>>>(
                workspace.counter(), phase_rad.data(), dimensions.phases,
                problem.spin_count,
                problem.drive_cos_a_per_m_xyz[0], problem.drive_cos_a_per_m_xyz[1],
                problem.drive_cos_a_per_m_xyz[2], problem.drive_sin_a_per_m_xyz[0],
                problem.drive_sin_a_per_m_xyz[1], problem.drive_sin_a_per_m_xyz[2],
                effective_field.data());
            workspace.launched("GPU Floquet RF quadrature assembly");
        }
        orbit_diagnostics_kernel<<<1u, 1u, 0u, workspace.stream()>>>(
            workspace.counter(), magnetization.data(), phase_derivative.data(),
            effective_field.data(), autonomous_2c ? base_torque.data() : nullptr,
            alpha.data(), dimensions.phases,
            problem.spin_count, problem.gamma0_m_per_a_s,
            problem.angular_frequency_rad_s, autonomous_2c, orbit_diagnostics.data());
        workspace.launched("GPU Floquet full-orbit residual");
        OrbitDiagnostics diagnostics{};
        orbit_diagnostics.download(&diagnostics, 1u);
        result.maximum_unit_norm_error = diagnostics.maximum_norm_error;
        result.relative_gilbert_residual = diagnostics.relative_residual;
        result.orbit_residual_valid = std::isfinite(diagnostics.relative_residual) &&
            diagnostics.relative_residual <= problem.orbit_residual_rtol &&
            diagnostics.maximum_norm_error <= 1.0e-5;
        if (!result.orbit_residual_valid) {
            char diagnostic[240]{};
            std::snprintf(diagnostic, sizeof(diagnostic),
                "GPU full Gilbert orbit rejected: unit error %.6e, residual %.6e (tol %.6e)",
                diagnostics.maximum_norm_error, diagnostics.relative_residual,
                problem.orbit_residual_rtol);
            *out_result = result;
            write_error(error_message, error_capacity, diagnostic);
            return FloquetHillStatus::residual_rejected;
        }

        if (problem.periodic_cell_bloch) periodic_generators.zero();
        else generators.zero();
        for (std::size_t first_direction = 0u;
             first_direction < dimensions.dof;
             first_direction += kJvpDirectionBatch) {
            if (interrupted()) {
                write_error(error_message, error_capacity, "GPU Floquet tangent assembly interrupted");
                return FloquetHillStatus::cancelled;
            }
            const std::size_t directions = std::min(kJvpDirectionBatch,
                dimensions.dof - first_direction);
            const std::size_t jvp_values = checked_product(
                checked_product(dimensions.phases, directions), stride);
            const std::size_t generator_values = checked_product(
                checked_product(dimensions.phases, dimensions.dof), directions);
            if (problem.periodic_cell_bloch) {
                Buffer<Complex64> delta_m(workspace, jvp_values);
                Buffer<Complex64> delta_h(workspace, jvp_values);
                launch_periodic_cell_tangent_directions(
                    workspace, e1.data(), e2.data(), dimensions.phases,
                    problem.spin_count, first_direction, directions, delta_m.data());
                field.evaluate_periodic_cell_bloch_jvp_batch(
                    magnetization.data(), delta_m.data(), dimensions.phases,
                    directions, delta_h.data());
                launch_periodic_cell_generator_chunk(
                    workspace, magnetization.data(), effective_field.data(), delta_m.data(),
                    delta_h.data(), e1.data(), e2.data(), alpha.data(), dimensions.phases,
                    problem.spin_count, dimensions.dof, first_direction, directions,
                    problem.gamma0_m_per_a_s, periodic_generators.data());
            } else {
                Buffer<double> delta_m(workspace, jvp_values);
                Buffer<double> delta_h(workspace, jvp_values);
                Buffer<double> delta_tau;
                if (autonomous_2c) delta_tau = Buffer<double>(workspace, jvp_values);
                build_tangent_directions_kernel<<<
                    static_cast<unsigned>((jvp_values + 255u) / 256u), 256u, 0u,
                    workspace.stream()>>>(
                        workspace.counter(), e1.data(), e2.data(), dimensions.phases,
                        problem.spin_count, first_direction, directions, delta_m.data());
                workspace.launched("GPU Floquet tangent right-hand sides");
                field.evaluate_jvp_batch(magnetization.data(), delta_m.data(),
                    dimensions.phases, directions, delta_h.data(),
                    autonomous_2c ? delta_tau.data() : nullptr,
                    autonomous_2c ? problem.current_density_a_per_m2 : 0.0);
                assemble_generator_chunk_kernel<<<
                    static_cast<unsigned>((generator_values + 255u) / 256u),
                    256u, 0u, workspace.stream()>>>(
                        workspace.counter(), magnetization.data(), effective_field.data(),
                    nullptr, delta_m.data(), delta_h.data(),
                    autonomous_2c ? delta_tau.data() : nullptr, e1.data(), e2.data(),
                        alpha.data(), dimensions.phases, problem.spin_count, dimensions.dof,
                        first_direction, directions, problem.gamma0_m_per_a_s,
                    autonomous_2c, generators.data());
                workspace.launched(autonomous_2c
                    ? "GPU Floquet full LLGS JVP assembly"
                    : "GPU Floquet full LLG JVP assembly");
            }
        }
        if (problem.periodic_cell_bloch) {
            launch_periodic_cell_tangent_connection(
                workspace, connection.data(), dimensions.phases,
                problem.spin_count, dimensions.dof, periodic_generators.data());
        } else {
            apply_tangent_connection_kernel<<<sample_blocks, 256u, 0u, workspace.stream()>>>(
                workspace.counter(), connection.data(), dimensions.phases,
                problem.spin_count, dimensions.dof, generators.data());
            workspace.launched("GPU Floquet covariant tangent generator");
        }

        Buffer<Complex64> refined_matrix(workspace, refined_matrix_values);
        if (problem.periodic_cell_bloch) {
            launch_periodic_cell_hill_matrix(
                workspace, periodic_generators.data(), phase_rad.data(), dimensions.phases,
                dimensions.dof, dimensions.refined_harmonics,
                problem.angular_frequency_rad_s, refined_matrix.data());
        } else {
            build_hill_matrix_kernel<<<
                static_cast<unsigned>((refined_matrix_values + 255u) / 256u), 256u, 0u,
                workspace.stream()>>>(
                    workspace.counter(), generators.data(), phase_rad.data(),
                    dimensions.phases, dimensions.dof, dimensions.refined_harmonics,
                    problem.angular_frequency_rad_s, refined_matrix.data());
            workspace.launched("GPU Floquet K+1 Hill matrix assembly");
        }
        Buffer<Complex64> coarse_matrix(workspace,
            checked_product(dimensions.coarse_dimension, dimensions.coarse_dimension));
        const std::size_t coarse_values = coarse_matrix.size();
        extract_center_matrix_kernel<<<
            static_cast<unsigned>((coarse_values + 255u) / 256u), 256u, 0u,
            workspace.stream()>>>(
                workspace.counter(), refined_matrix.data(), dimensions.refined_dimension,
                dimensions.coarse_dimension, dimensions.dof, coarse_matrix.data());
        workspace.launched("GPU Floquet centered K Hill matrix extraction");
        assembly_timer.reset();

        GpuSpectrum coarse_spectrum{};
        GpuSpectrum refined_spectrum{};
        FloquetHillStatus spectrum_status = FloquetHillStatus::success;
        const auto iteration_start = Workspace::Clock::now();
        if (!run_spectrum(workspace, problem, phase_rad.data(), phase_derivative.data(),
                e1.data(), e2.data(), dimensions.phases, coarse_matrix,
                dimensions.coarse_dimension, dimensions.dof,
                problem.hill_harmonics, coarse_spectrum, spectrum_status, error) ||
            !run_spectrum(workspace, problem, phase_rad.data(), phase_derivative.data(),
                e1.data(), e2.data(), dimensions.phases, refined_matrix,
                dimensions.refined_dimension, dimensions.dof,
                dimensions.refined_harmonics, refined_spectrum, spectrum_status, error)) {
            *out_result = result;
            write_error(error_message, error_capacity, error);
            return spectrum_status;
        }
        workspace.stats().iteration_seconds += Workspace::elapsed(iteration_start);
        if (autonomous_2c) {
            const auto phase_counts = [&](const GpuSpectrum &spectrum) {
                std::array<std::size_t, 3u> counts{};
                const double tolerance = kSpectralTolerance *
                    problem.angular_frequency_rad_s;
                counts[0] = spectrum.phase_root_count;
                for (const HostCandidate &candidate : spectrum.unique_candidates) {
                    if (std::abs(candidate.principal_mu) <= tolerance) ++counts[1];
                    if (candidate.principal_mu.real() >= -tolerance) ++counts[2];
                }
                return counts;
            };
            const auto coarse_phase = phase_counts(coarse_spectrum);
            const auto refined_phase = phase_counts(refined_spectrum);
            const double tolerance = kSpectralTolerance *
                problem.angular_frequency_rad_s;
            const bool coarse_jordan = coarse_phase[0] > coarse_phase[1] &&
                coarse_phase[2] < problem.num_exponents;
            const bool refined_jordan = refined_phase[0] > refined_phase[1] &&
                refined_phase[2] < problem.num_exponents;
            if (coarse_jordan || refined_jordan) {
                char diagnostic[384]{};
                std::snprintf(diagnostic, sizeof(diagnostic),
                    "GPU 2C phase multiplicity unresolved at fold: K=%zu roots=%zu "
                    "independent_neutral=%zu at_or_above=%zu; K+1=%zu roots=%zu "
                    "independent_neutral=%zu at_or_above=%zu; requested=%zu tol=%.6e s^-1",
                    coarse_spectrum.harmonics, coarse_phase[0], coarse_phase[1], coarse_phase[2],
                    refined_spectrum.harmonics, refined_phase[0], refined_phase[1],
                    refined_phase[2], problem.num_exponents, tolerance);
                *out_result = result;
                write_error(error_message, error_capacity, diagnostic);
                return FloquetHillStatus::convergence_rejected;
            }
        }
        if (coarse_spectrum.unique_candidates.size() < problem.num_exponents ||
            refined_spectrum.unique_candidates.size() < problem.num_exponents) {
            char diagnostic[240]{};
            std::snprintf(diagnostic, sizeof(diagnostic),
                "GPU K/K+1 spectra contain too few independent centered modes: %zu/%zu and %zu/%zu",
                coarse_spectrum.unique_candidates.size(), problem.num_exponents,
                refined_spectrum.unique_candidates.size(), problem.num_exponents);
            *out_result = result;
            write_error(error_message, error_capacity, diagnostic);
            return FloquetHillStatus::convergence_rejected;
        }
        double refinement_error = 0.0;
        const std::vector<std::size_t> matching = match_gpu_hill_spectra(
            coarse_spectrum, refined_spectrum, problem.num_exponents,
            problem.angular_frequency_rad_s, refinement_error);
        if (matching.size() != problem.num_exponents) {
            *out_result = result;
            write_error(error_message, error_capacity,
                        "GPU Floquet K+1 spectrum could not be matched one-to-one");
            return FloquetHillStatus::convergence_rejected;
        }
        (void)matching;

        result.maximum_hill_relative_residual = 0.0;
        result.maximum_outer_harmonic_fraction = 0.0;
        result.replica_shift_relative_error = 0.0;
        for (std::size_t i = 0u; i < problem.num_exponents; ++i) {
            const HostCandidate &candidate = refined_spectrum.unique_candidates[i];
            result.maximum_hill_relative_residual = std::max(
                result.maximum_hill_relative_residual, candidate.relative_residual);
            result.maximum_outer_harmonic_fraction = std::max(
                result.maximum_outer_harmonic_fraction, candidate.outer_fraction);
            result.replica_shift_relative_error = std::max(
                result.replica_shift_relative_error,
                replica_shift_error(refined_spectrum, candidate,
                    problem.angular_frequency_rad_s, problem.replica_shift_rtol));
            const HostComplex mu = candidate.principal_mu;
            const HostComplex multiplier = std::exp(kTwoPi * mu /
                problem.angular_frequency_rad_s);
            if (!std::isfinite(multiplier.real()) || !std::isfinite(multiplier.imag())) {
                *out_result = result;
                write_error(error_message, error_capacity,
                            "GPU Floquet multiplier is not representable in FP64");
                return FloquetHillStatus::residual_rejected;
            }
            result.exponents_s_inv.push_back(mu);
            result.multipliers.push_back(multiplier);
        }
        result.spectrum_refinement_relative_error = refinement_error;
        result.exponent_count = result.exponents_s_inv.size();
        result.hill_residual_valid = std::isfinite(result.maximum_hill_relative_residual) &&
            result.maximum_hill_relative_residual <= problem.hill_residual_rtol;
        result.replica_convergence_valid =
            std::isfinite(result.spectrum_refinement_relative_error) &&
            result.spectrum_refinement_relative_error <= problem.replica_convergence_rtol &&
            std::isfinite(result.maximum_outer_harmonic_fraction) &&
            result.maximum_outer_harmonic_fraction <= problem.max_outer_harmonic_fraction;
        result.replica_shift_valid = std::isfinite(result.replica_shift_relative_error) &&
            result.replica_shift_relative_error <= problem.replica_shift_rtol;
        if (autonomous) {
            result.goldstone_checked = true;
            result.goldstone_multiplier_distance = INFINITY;
            for (const HostCandidate &candidate : refined_spectrum.unique_candidates) {
                const HostComplex mu = candidate.principal_mu;
                if (kTwoPi * mu.real() / problem.angular_frequency_rad_s > 700.0) continue;
                const HostComplex multiplier = std::exp(kTwoPi * mu /
                    problem.angular_frequency_rad_s);
                result.goldstone_multiplier_distance = std::min(
                    result.goldstone_multiplier_distance,
                    std::abs(multiplier - HostComplex(1.0, 0.0)));
            }
            if (autonomous_2c) {
                const auto phase = std::exp(kTwoPi * refined_spectrum.phase_eigenvalue /
                                            problem.angular_frequency_rad_s);
                const double distance = std::abs(phase - HostComplex{1.0, 0.0});
                if (result.goldstone_multiplier_distance + 128.0 * std::numeric_limits<double>::epsilon() <
                        distance) {
                    *out_result = result;
                    write_error(error_message, error_capacity,
                                "a different GPU multiplier is closer to one than the verified phase line");
                    return FloquetHillStatus::convergence_rejected;
                }
                result.goldstone_multiplier_distance = distance;
            }
            result.goldstone_valid = std::isfinite(result.goldstone_multiplier_distance) &&
                result.goldstone_multiplier_distance <= problem.goldstone_multiplier_tol;
        }
        if (!result.hill_residual_valid) {
            *out_result = result;
            write_error(error_message, error_capacity,
                "GPU Hill eigenpair residual exceeds its requested tolerance");
            return FloquetHillStatus::residual_rejected;
        }
        if (!result.replica_convergence_valid || !result.replica_shift_valid ||
            (autonomous && !result.goldstone_valid)) {
            char diagnostic[1024]{};
            const HostComplex phase_mu = refined_spectrum.phase_eigenvalue;
            *out_result = result;
            std::snprintf(diagnostic, sizeof(diagnostic),
                "GPU Floquet cert failed: omega=%.9e phase0=%.9e K=%zu K+1=%zu N=%zu "
                "counts=%zu/%zu K/K+1=%.9e/tol %.3e shift=%.9e/tol %.3e "
                "outer=%.9e/tol %.3e goldstone=%.9e/tol %.3e "
                "phase_mu=(%.9e,%.9e) phase_band=%.3e phase_res=%.3e",
                problem.angular_frequency_rad_s, problem.phase_rad[0],
                problem.hill_harmonics, problem.hill_harmonics + 1u,
                problem.num_exponents, coarse_spectrum.unique_candidates.size(),
                refined_spectrum.unique_candidates.size(),
                result.spectrum_refinement_relative_error, problem.replica_convergence_rtol,
                result.replica_shift_relative_error, problem.replica_shift_rtol,
                result.maximum_outer_harmonic_fraction, problem.max_outer_harmonic_fraction,
                result.goldstone_multiplier_distance, problem.goldstone_multiplier_tol,
                phase_mu.real(), phase_mu.imag(), refined_spectrum.phase_band_loss,
                refined_spectrum.phase_residual);
            write_error(error_message, error_capacity, diagnostic);
            return FloquetHillStatus::convergence_rejected;
        }
        result.certified = true;
        *out_result = std::move(result);
        return FloquetHillStatus::success;
    } catch (const std::exception &exception) {
        workspace.synchronize_noexcept();
        write_error(error_message, error_capacity, exception.what());
        return FloquetHillStatus::eigenproblem_failed;
    } catch (...) {
        workspace.synchronize_noexcept();
        write_error(error_message, error_capacity, "GPU Floquet-Hill failed with an unknown exception");
        return FloquetHillStatus::eigenproblem_failed;
    }
}

} // namespace fullmag::fem::nonlinear::gpu
