#include "fullmag_fem_waveguide_orbit.h"

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <vector>

namespace {

void check(bool condition, const char *reason) {
    if (!condition) {
        std::fprintf(stderr, "%s\n", reason);
        std::abort();
    }
}

void solve_uniform_exchange_cone(double wave_number) {
    constexpr double pi = 3.14159265358979323846;
    constexpr double mu0 = 4e-7 * pi;
    constexpr double length = 20e-9;
    constexpr double ms = 8e5;
    constexpr double exchange = 13e-12;
    constexpr double gamma = 2.211e5;
    constexpr double bias = 2e4;
    constexpr double theta = 0.8;
    constexpr uint32_t phase_count = 24;
    constexpr uint64_t node_count = 3;
    constexpr std::size_t stride = node_count * 3;
    const std::array<double, 6> nodes{0.0, 0.0, length, 0.0, 0.0, length};
    const std::array<uint32_t, 3> triangle{0, 1, 2};
    const std::array<uint8_t, 1> magnetic{1};
    const std::array<double, stride> reference{0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0};

    const double area = length * length / 2.0;
    const double axial_exchange = 2.0 * exchange / (mu0 * ms) * wave_number * wave_number;
    const double expected_frequency = gamma * (bias + axial_exchange * std::cos(theta));
    const double expected_action = mu0 * ms / gamma * area * (1.0 - std::cos(theta));
    std::vector<double> seed(phase_count * stride);
    for (uint32_t p = 0; p < phase_count; ++p) {
        const double phase = 2.0 * pi * p / phase_count;
        const std::array<double, 3> m{
            std::sin(theta) * std::cos(phase),
            std::sin(theta) * std::sin(phase),
            std::cos(theta),
        };
        for (std::size_t node = 0; node < node_count; ++node) {
            std::copy(m.begin(), m.end(), seed.data() + p * stride + 3 * node);
        }
    }

    fullmag_fem_waveguide_orbit_request_v1 request{};
    request.abi_version = FULLMAG_FEM_WAVEGUIDE_ORBIT_ABI_V1;
    request.struct_size = sizeof(request);
    request.harmonics = 3;
    request.seed_phase_count = phase_count;
    request.node_count = node_count;
    request.triangle_count = 1;
    request.nodes_uv_m = nodes.data();
    request.triangle_nodes = triangle.data();
    request.magnetic_element_mask = magnetic.data();
    request.saturation_magnetization_a_per_m_by_element = &ms;
    request.exchange_a_j_per_m_by_element = &exchange;
    request.frame_e_u_xyz[0] = 1;
    request.frame_e_v_xyz[1] = 1;
    request.frame_axis_xyz[2] = 1;
    request.bias_field_a_per_m_xyz[2] = bias;
    request.wave_number_rad_per_m = wave_number;
    request.gamma0_m_per_a_s = gamma;
    request.reference_m_xyz = reference.data();
    request.reference_len = reference.size();
    request.seed_m_xyz = seed.data();
    request.seed_len = seed.size();
    request.frequency_seed_rad_s = 0.95 * expected_frequency;
    request.action_target_j_s_per_m = expected_action;
    request.llg_residual_rtol = 1e-8;

    fullmag_fem_waveguide_orbit_certificate_v1 result{};
    std::array<char, 1024> error{};
    std::vector<double> output(seed.size(), 0.0);
    const int status = fullmag_fem_solve_waveguide_orbit_v1(
        &request, output.data(), output.size(), &result, error.data(), error.size());
    check(status == FULLMAG_FEM_OK, error.data());
    check(result.output_phase_count == phase_count, "Waveguide output phase count mismatch");
    check(result.relative_llg_residual <= request.llg_residual_rtol,
          "Waveguide residual exceeds tolerance");
    check(std::abs(result.angular_frequency_rad_s / expected_frequency - 1.0) < 1e-8,
          "FEM waveguide frequency differs from the full finite-angle exchange cone");
    check(std::abs(result.action_j_s_per_m / expected_action - 1.0) < 1e-8,
          "FEM waveguide action per metre differs from the analytic value");
    check(std::equal(output.begin(), output.end(), seed.begin(),
                     [](double actual, double expected) { return std::abs(actual - expected) < 1e-7; }),
          "FEM waveguide orbit differs from the analytic exchange cone");

    request.interrupt_poll = [](void *) { return 1; };
    const int cancelled = fullmag_fem_solve_waveguide_orbit_v1(
        &request, output.data(), output.size(), &result, error.data(), error.size());
    check(cancelled == FULLMAG_FEM_ERR_INTERRUPTED, "FEM waveguide did not report interruption");
}

} // namespace

int main() {
    solve_uniform_exchange_cone(0.0);
    solve_uniform_exchange_cone(5e7);
    solve_uniform_exchange_cone(-5e7);
    return 0;
}
