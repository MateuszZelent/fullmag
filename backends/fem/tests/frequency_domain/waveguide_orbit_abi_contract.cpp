#include "fullmag_fem_waveguide_orbit.h"
#include "fullmag_fem_floquet_hill.h"

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstring>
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

    if (wave_number != 0.0) {
        fullmag_fem_floquet_hill_request_v1 hill{};
        hill.abi_version = FULLMAG_FEM_FLOQUET_HILL_ABI_V1;
        hill.struct_size = sizeof(hill);
        hill.orbit_kind = FULLMAG_FEM_FLOQUET_HILL_ORBIT_CONSERVATIVE_2A;
        hill.hill_harmonics = 3u;
        hill.num_exponents = 1u;
        hill.phase_count = phase_count;
        hill.node_count = node_count;
        hill.active_node_count = node_count;
        hill.orbit_m_xyz = output.data();
        hill.orbit_len = output.size();
        hill.angular_frequency_rad_s = result.angular_frequency_rad_s;
        hill.orbit_residual_rtol = 2.0e-8;
        hill.hill_residual_rtol = 1.0e-8;
        hill.replica_convergence_rtol = 1.0e-3;
        hill.replica_shift_rtol = 1.0e-3;
        hill.max_outer_harmonic_fraction = 0.2;
        hill.goldstone_multiplier_tol = 1.0e-5;
        std::array<double, 2u> mu_gamma{};
        std::array<double, 2u> multiplier_gamma{};
        fullmag_fem_floquet_hill_certificate_v1 gamma_certificate{};
        std::array<char, 1024> hill_error{};
        const int gamma_status = fullmag_fem_solve_waveguide_floquet_hill_v1(
            &request, &hill, 0.0, mu_gamma.data(), mu_gamma.size(),
            multiplier_gamma.data(), multiplier_gamma.size(), &gamma_certificate,
            hill_error.data(), hill_error.size());
        check(gamma_status == FULLMAG_FEM_OK, hill_error.data());
        check((gamma_certificate.flags &
                   FULLMAG_FEM_FLOQUET_HILL_CERT_FIXED_Q_SIDEBANDS) != 0u,
              "Gamma waveguide Hill certificate must identify fixed-Q sidebands");
        check((gamma_certificate.flags &
                   FULLMAG_FEM_FLOQUET_HILL_CERT_GOLDSTONE_CHECKED) != 0u &&
              (gamma_certificate.flags &
                   FULLMAG_FEM_FLOQUET_HILL_CERT_GOLDSTONE_VALID) != 0u,
              "autonomous 2A at Gamma must pass its Goldstone certificate");
        check((gamma_certificate.flags &
                   FULLMAG_FEM_FLOQUET_HILL_CERT_REPLICA_SHIFT_VALID) == 0u &&
              gamma_certificate.replica_shift_relative_error == -1.0,
              "fixed-Q Gamma must mark same-Q replica-shift certification inapplicable");

        const double modulation_q = 0.1 * std::abs(wave_number);
        std::array<double, 2u> mu_finite_q{};
        std::array<double, 2u> multiplier_finite_q{};
        fullmag_fem_floquet_hill_certificate_v1 finite_q_certificate{};
        hill_error.fill('\0');
        const int finite_q_status = fullmag_fem_solve_waveguide_floquet_hill_v1(
            &request, &hill, modulation_q, mu_finite_q.data(), mu_finite_q.size(),
            multiplier_finite_q.data(), multiplier_finite_q.size(), &finite_q_certificate,
            hill_error.data(), hill_error.size());
        check(finite_q_status == FULLMAG_FEM_OK, hill_error.data());
        check((finite_q_certificate.flags &
                   FULLMAG_FEM_FLOQUET_HILL_CERT_FIXED_Q_SIDEBANDS) != 0u,
              "nonzero-Q waveguide Hill certificate must identify fixed-Q sidebands");
        check((finite_q_certificate.flags &
                   (FULLMAG_FEM_FLOQUET_HILL_CERT_GOLDSTONE_CHECKED |
                    FULLMAG_FEM_FLOQUET_HILL_CERT_GOLDSTONE_VALID)) == 0u,
              "nonzero-Q waveguide Hill must not receive the Gamma Goldstone check");
        check((finite_q_certificate.flags &
                   FULLMAG_FEM_FLOQUET_HILL_CERT_REPLICA_SHIFT_VALID) == 0u &&
              finite_q_certificate.replica_shift_relative_error == -1.0,
              "nonzero-Q waveguide Hill must omit same-Q replica-shift certification");

        const double sine = std::sin(theta);
        const double exchange_coefficient = 2.0 * exchange / (mu0 * ms);
        const double growth_radical = wave_number * wave_number * sine * sine -
            modulation_q * modulation_q;
        check(growth_radical > 0.0,
              "analytic fixed-Q exchange-cone fixture must lie in the unstable band");
        const double expected_growth = gamma * exchange_coefficient * modulation_q *
            std::sqrt(growth_radical);
        const double expected_imaginary = 2.0 * gamma * exchange_coefficient *
            modulation_q * wave_number * std::cos(theta);
        const double growth_scale = std::max(1.0, std::abs(expected_growth));
        const double imaginary_scale = std::max(1.0, std::abs(expected_imaginary));
        check(mu_finite_q[0] > 0.0 &&
              std::abs(mu_finite_q[0] - expected_growth) <= 2.0e-3 * growth_scale &&
              std::abs(mu_finite_q[1] - expected_imaginary) <= 2.0e-3 * imaginary_scale,
              "leading fixed-Q FEM exponent must match the analytic complex exchange-cone mode");
    }

    auto oversized = request;
    oversized.phase_samples = 1u << 31u;
    check(fullmag_fem_solve_waveguide_orbit_v1(
              &oversized, output.data(), output.size(), &result, error.data(), error.size()) ==
              FULLMAG_FEM_ERR_INVALID,
          "The derived validation grid must fit the waveguide certificate");

    request.interrupt_poll = [](void *) { return 1; };
    const int cancelled = fullmag_fem_solve_waveguide_orbit_v1(
        &request, output.data(), output.size(), &result, error.data(), error.size());
    check(cancelled == FULLMAG_FEM_ERR_INTERRUPTED, "FEM waveguide did not report interruption");
}

void fixed_q_tw_abi_rejects_zero_carrier_wave_number()
{
    constexpr std::uint64_t node_count = 3u;
    constexpr std::uint64_t phase_count = 4u;
    const std::array<double, 6u> nodes{};
    const std::array<std::uint32_t, 3u> triangle{0u, 1u, 2u};
    const std::array<std::uint8_t, 1u> magnetic{1u};
    const double ms = 8.0e5;
    const double exchange = 0.0;
    std::array<double, phase_count * node_count * 3u> orbit{};
    std::array<double, 2u> exponents{123.25, -456.5};
    std::array<double, 2u> multipliers{789.75, -101.125};
    const auto expected_exponents = exponents;
    const auto expected_multipliers = multipliers;

    fullmag_fem_waveguide_orbit_request_v1 carrier{};
    carrier.abi_version = FULLMAG_FEM_WAVEGUIDE_ORBIT_ABI_V1;
    carrier.struct_size = sizeof(carrier);
    carrier.node_count = node_count;
    carrier.triangle_count = 1u;
    carrier.nodes_uv_m = nodes.data();
    carrier.triangle_nodes = triangle.data();
    carrier.magnetic_element_mask = magnetic.data();
    carrier.saturation_magnetization_a_per_m_by_element = &ms;
    carrier.exchange_a_j_per_m_by_element = &exchange;
    carrier.wave_number_rad_per_m = 0.0;
    carrier.gamma0_m_per_a_s = 2.211e5;

    fullmag_fem_floquet_hill_request_v1 hill{};
    hill.abi_version = FULLMAG_FEM_FLOQUET_HILL_ABI_V1;
    hill.struct_size = sizeof(hill);
    hill.orbit_kind = FULLMAG_FEM_FLOQUET_HILL_ORBIT_CONSERVATIVE_2A;
    hill.hill_harmonics = 1u;
    hill.num_exponents = 1u;
    hill.phase_count = phase_count;
    hill.node_count = node_count;
    hill.active_node_count = 3u;
    hill.orbit_m_xyz = orbit.data();
    hill.orbit_len = orbit.size();
    hill.angular_frequency_rad_s = 1.0;

    fullmag_fem_floquet_hill_certificate_v1 certificate{};
    std::array<unsigned char, sizeof(certificate)> certificate_sentinel{};
    certificate_sentinel.fill(0x5a);
    std::memcpy(&certificate, certificate_sentinel.data(), sizeof(certificate));
    std::array<char, 256> error{};
    const int status = fullmag_fem_solve_waveguide_floquet_hill_v1(
        &carrier, &hill, 0.2, exponents.data(), exponents.size(),
        multipliers.data(), multipliers.size(), &certificate,
        error.data(), error.size());
    check(status == FULLMAG_FEM_ERR_INVALID,
          "fixed-Q TW-Bloch Floquet-Hill must reject zero carrier k0");
    check(std::strstr(error.data(), "nonzero carrier k0") != nullptr,
          "zero k0 rejection must explain the fixed-Q gauge limitation");
    check(exponents == expected_exponents && multipliers == expected_multipliers &&
          std::memcmp(&certificate, certificate_sentinel.data(), sizeof(certificate)) == 0,
          "invalid zero-k0 analysis must leave output buffers and certificate untouched");

    // Even with the invalid carrier, reject a phase grid that cannot encode
    // its band before trying to interpolate or reading any orbit samples.
    hill.hill_harmonics = 2u; // at least five saved phases
    const int short_grid = fullmag_fem_solve_waveguide_floquet_hill_v1(
        &carrier, &hill, 0.2, exponents.data(), exponents.size(),
        multipliers.data(), multipliers.size(), &certificate,
        error.data(), error.size());
    check(short_grid == FULLMAG_FEM_ERR_INVALID &&
          std::strstr(error.data(), "ABI request") != nullptr,
          "an under-resolved phase grid must fail at the ABI boundary");
    check(exponents == expected_exponents && multipliers == expected_multipliers &&
          std::memcmp(&certificate, certificate_sentinel.data(), sizeof(certificate)) == 0,
          "invalid phase grid must leave all outputs untouched");
}

} // namespace

int main() {
    fixed_q_tw_abi_rejects_zero_carrier_wave_number();
    solve_uniform_exchange_cone(0.0);
    solve_uniform_exchange_cone(5e7);
    solve_uniform_exchange_cone(-5e7);
    return 0;
}
