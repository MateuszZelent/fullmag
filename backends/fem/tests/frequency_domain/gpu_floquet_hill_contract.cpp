#include "backend_handle.hpp"
#include "context.hpp"
#include "cpu/frequency_domain/nonlinear/fem_orbit_field.hpp"
#include "cpu/frequency_domain/nonlinear/floquet_hill.hpp"
#include "gpu/cuda/frequency_domain/nonlinear/workspace.cuh"
#include "gpu/frequency_domain/nonlinear/floquet_hill.hpp"
#include "gpu/frequency_domain/nonlinear/orbit_field.hpp"

#include <algorithm>
#include <array>
#include <cmath>
#include <complex>
#include <cstddef>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <memory>
#include <numeric>
#include <string>
#include <vector>

namespace {
using fullmag::fem::nonlinear::FloquetHillProblem;
using fullmag::fem::nonlinear::FloquetHillResult;
using fullmag::fem::nonlinear::FloquetHillStatus;
constexpr std::size_t kNodes = 5u;
constexpr std::size_t kSpins = 4u;
constexpr std::size_t kStride = 3u * kSpins;
constexpr std::size_t kPhases = 32u;
constexpr double kPi = 3.1415926535897932384626433832795;
constexpr double kMu0 = 1.2566370614359172953850573533118e-6;
constexpr double kGamma = 2.211e5;
constexpr double kMs = 8.0e5;
constexpr double kExchange = 1.3e-11;
constexpr double kCone = 0.65;
constexpr double kEdge = 12.0e-9;
const std::array<double, 3u * kNodes> kCoordinates{
    0.0, 0.0, 0.0,
    kEdge, 0.0, 0.0,
    0.0, kEdge, 0.0,
    0.0, 0.0, kEdge,
    0.0, 0.0, -kEdge,
};
const std::array<std::uint32_t, 8> kCellNodes{0, 1, 2, 3, 0, 2, 1, 4};
const std::array<std::uint32_t, 2> kCellTypes{
    FULLMAG_FEM_CELL_TET4, FULLMAG_FEM_CELL_TET4};
const std::array<std::uint32_t, 3> kCellOffsets{0, 4, 8};
const std::array<std::uint64_t, 2> kCellOrdinals{0, 1};
const std::array<std::uint32_t, 2> kElementMarkers{1, 0};
const std::array<std::uint32_t, 18> kFacetNodes{
    0, 1, 3, 0, 3, 2, 1, 2, 3,
    0, 1, 4, 0, 4, 2, 2, 1, 4,
};
const std::array<std::uint32_t, 6> kFacetMarkers{1, 1, 1, 1, 1, 1};
const std::array<std::uint32_t, 6> kFacetTypes{
    FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_TRI3,
    FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_TRI3};
const std::array<std::uint32_t, 6> kFacetRoles{
    FULLMAG_FEM_FACET_ROLE_EXTERIOR, FULLMAG_FEM_FACET_ROLE_EXTERIOR,
    FULLMAG_FEM_FACET_ROLE_EXTERIOR, FULLMAG_FEM_FACET_ROLE_EXTERIOR,
    FULLMAG_FEM_FACET_ROLE_EXTERIOR, FULLMAG_FEM_FACET_ROLE_EXTERIOR};
const std::array<std::uint32_t, 7> kFacetOffsets{0, 3, 6, 9, 12, 15, 18};
const std::array<std::uint64_t, 6> kFacetOrdinals{0, 1, 2, 3, 4, 5};

void check(bool condition, const char *message)
{
    if (!condition) {
        std::fprintf(stderr, "gpu_floquet_hill_contract: %s\n", message);
        std::exit(1);
    }
}

std::array<double, 3u * kNodes> initial_magnetization(double cone)
{
    std::array<double, 3u * kNodes> initial{};
    const double mx = std::sin(cone);
    const double mz = std::cos(cone);
    for (std::size_t spin = 0u; spin < kSpins; ++spin) {
        initial[3u * spin] = mx;
        initial[3u * spin + 2u] = mz;
    }
    initial[3u * (kNodes - 1u) + 2u] = 1.0;
    return initial;
}

fullmag_fem_plan_desc plan(bool gpu, double exchange_ratio, double cone,
                           const std::array<double, 3u * kNodes> &initial)
{
    fullmag_fem_plan_desc value{};
    value.mesh.abi_version = FULLMAG_FEM_MESH_DESC_ABI_VERSION;
    value.mesh.struct_size = sizeof(fullmag_fem_mesh_desc);
    value.mesh.nodes_xyz = kCoordinates.data();
    value.mesh.nodes_xyz_len = kCoordinates.size();
    value.mesh.cell_types = kCellTypes.data();
    value.mesh.cell_types_len = kCellTypes.size();
    value.mesh.cell_offsets = kCellOffsets.data();
    value.mesh.cell_offsets_len = kCellOffsets.size();
    value.mesh.cell_nodes = kCellNodes.data();
    value.mesh.cell_nodes_len = kCellNodes.size();
    value.mesh.cell_global_ordinals = kCellOrdinals.data();
    value.mesh.cell_global_ordinals_len = kCellOrdinals.size();
    value.mesh.cell_markers = kElementMarkers.data();
    value.mesh.cell_markers_len = kElementMarkers.size();
    value.mesh.facet_types = kFacetTypes.data();
    value.mesh.facet_types_len = kFacetTypes.size();
    value.mesh.facet_roles = kFacetRoles.data();
    value.mesh.facet_roles_len = kFacetRoles.size();
    value.mesh.facet_offsets = kFacetOffsets.data();
    value.mesh.facet_offsets_len = kFacetOffsets.size();
    value.mesh.facet_nodes = kFacetNodes.data();
    value.mesh.facet_nodes_len = kFacetNodes.size();
    value.mesh.facet_global_ordinals = kFacetOrdinals.data();
    value.mesh.facet_global_ordinals_len = kFacetOrdinals.size();
    value.mesh.facet_markers = kFacetMarkers.data();
    value.mesh.facet_markers_len = kFacetMarkers.size();
    value.material.saturation_magnetisation = kMs;
    value.material.exchange_stiffness = kExchange;
    value.material.gyromagnetic_ratio = kGamma;
    value.fe_order = 1;
    value.hmax = kEdge;
    value.precision = FULLMAG_FEM_PRECISION_DOUBLE;
    value.integrator = FULLMAG_FEM_INTEGRATOR_HEUN;
    value.enable_exchange = 1;
    value.enable_demag = 0;
    value.initial_magnetization_xyz = initial.data();
    value.initial_magnetization_len = initial.size();
    value.dt_seconds = 1.0e-14;
    value.gpu_device_index = gpu ? 0 : -1;
    value.mfem_device_string = gpu ? "cuda" : "cpu";
    value.has_external_field = 1;
    value.external_field_am[2] = 8.0 * kExchange /
        (kMu0 * kMs * kEdge * kEdge * exchange_ratio);
    value.precession_enabled = 1;
    value.has_precession_enabled = 1;
    if (cone == 0.5 * kPi) {
        value.has_uniaxial_anisotropy = 1;
        value.uniaxial_anisotropy_k2 = 0.05 * kMu0 * kMs * value.external_field_am[2];
        value.anisotropy_axis[2] = 1.0;
    }
    return value;
}

struct CpuFieldWorkspace {
    fullmag::fem::nonlinear::FemOrbitField &field;
    std::vector<double> input = std::vector<double>(kStride);
    std::vector<double> output = std::vector<double>(kStride);
    std::string error;
};

bool evaluate_cpu_field(void *opaque, double, std::size_t phases, std::size_t spins,
                        const double *, const double *m, double *h, char *error,
                        std::size_t capacity) noexcept
{
    auto &workspace = *static_cast<CpuFieldWorkspace *>(opaque);
    if (spins != kSpins) return false;
    try {
        for (std::size_t phase = 0; phase < phases; ++phase) {
            std::copy_n(m + phase * kStride, kStride, workspace.input.data());
            if (!workspace.field.evaluate(workspace.input, workspace.output, workspace.error)) {
                if (error != nullptr && capacity > 0) {
                    std::snprintf(error, capacity, "%s", workspace.error.c_str());
                }
                return false;
            }
            std::copy_n(workspace.output.data(), kStride, h + phase * kStride);
        }
        return true;
    } catch (const std::exception &exception) {
        if (error != nullptr && capacity > 0) {
            std::snprintf(error, capacity, "%s", exception.what());
        }
        return false;
    }
}

std::vector<std::size_t> multiplicity_signature(const FloquetHillResult &result,
                                                double omega)
{
    std::vector<std::size_t> signature;
    std::vector<bool> used(result.exponents_s_inv.size(), false);
    const double tolerance = 2.0e-7 * omega;
    for (std::size_t i = 0; i < result.exponents_s_inv.size(); ++i) {
        if (used[i]) continue;
        std::size_t count = 0;
        for (std::size_t j = i; j < result.exponents_s_inv.size(); ++j) {
            if (!used[j] && std::abs(result.exponents_s_inv[j] - result.exponents_s_inv[i]) <= tolerance) {
                used[j] = true;
                ++count;
            }
        }
        signature.push_back(count);
    }
    std::sort(signature.begin(), signature.end());
    return signature;
}

std::vector<std::size_t> spectral_order(const FloquetHillResult &result)
{
    std::vector<std::size_t> order(result.exponents_s_inv.size());
    std::iota(order.begin(), order.end(), 0u);
    std::sort(order.begin(), order.end(), [&](std::size_t left, std::size_t right) {
        return result.exponents_s_inv[left].imag() < result.exponents_s_inv[right].imag();
    });
    return order;
}

void compare_2a_device_spectrum_to_cpu_reference(
    double exchange_ratio, bool equatorial_ku2, double phase_origin = 0.0)
{
    const double cone = equatorial_ku2 ? 0.5 * kPi : kCone;
    const double omega = kGamma * 8.0 * kExchange /
        (kMu0 * kMs * kEdge * kEdge * exchange_ratio);
    const auto initial = initial_magnetization(cone);
    auto cpu_plan = plan(false, exchange_ratio, cone, initial);
    auto gpu_plan = plan(true, exchange_ratio, cone, initial);
    std::unique_ptr<fullmag_fem_backend, decltype(&fullmag_fem_backend_destroy)> cpu_backend(
        fullmag_fem_backend_create(&cpu_plan), fullmag_fem_backend_destroy);
    std::unique_ptr<fullmag_fem_backend, decltype(&fullmag_fem_backend_destroy)> gpu_backend(
        fullmag_fem_backend_create(&gpu_plan), fullmag_fem_backend_destroy);
    check(cpu_backend != nullptr, fullmag_fem_backend_last_error(nullptr));
    check(gpu_backend != nullptr, fullmag_fem_backend_last_error(nullptr));

    fullmag::fem::nonlinear::FemOrbitField cpu_field(cpu_backend->context);
    std::string cpu_error;
    check(cpu_field.prepare(cpu_error), cpu_error.c_str());
    CpuFieldWorkspace cpu_workspace{cpu_field};

    auto &gpu_context = gpu_backend->context;
    fullmag::fem::nonlinear::gpu::Workspace workspace(
        gpu_context.mfem_context.selected_device_index);
    fullmag::fem::nonlinear::gpu::OrbitField gpu_field(gpu_context, workspace);
    std::string gpu_error;
    check(gpu_field.prepare(gpu_error), gpu_error.c_str());

    std::array<double, kPhases> phase{};
    std::vector<double> orbit(kPhases * kStride);
    std::vector<double> alpha(kSpins, 0.0);
    for (std::size_t p = 0; p < kPhases; ++p) {
        phase[p] = phase_origin + 2.0 * kPi * static_cast<double>(p) / static_cast<double>(kPhases);
        const double mx = std::sin(cone) * std::cos(phase[p]);
        const double my = std::sin(cone) * std::sin(phase[p]);
        const double mz = std::cos(cone);
        for (std::size_t spin = 0; spin < kSpins; ++spin) {
            double *m = orbit.data() + p * kStride + 3u * spin;
            m[0] = mx;
            m[1] = my;
            m[2] = mz;
        }
    }

    FloquetHillProblem problem{};
    problem.spin_count = kSpins;
    problem.phase_count = kPhases;
    problem.hill_harmonics = 3;
    problem.num_exponents = 2u * kSpins;
    problem.phase_rad = phase.data();
    problem.orbit_m_aos = orbit.data();
    problem.alpha_by_spin = alpha.data();
    problem.gamma0_m_per_a_s = kGamma;
    problem.angular_frequency_rad_s = omega;
    problem.orbit_kind = fullmag::fem::nonlinear::FloquetHillOrbitKind::conservative_2a;
    problem.affine_2a_field = !equatorial_ku2;
    problem.field.user_context = &cpu_workspace;
    problem.field.evaluate_batch = evaluate_cpu_field;

    FloquetHillResult cpu_result{};
    FloquetHillResult gpu_result{};
    std::array<char, 2048> error{};
    check(fullmag::fem::nonlinear::solve_floquet_hill(
              problem, &cpu_result, error.data(), error.size()) == FloquetHillStatus::success,
          error.data());
    error.fill('\0');
    auto gpu_problem = problem;
    gpu_problem.field = {};
    const auto gpu_status = fullmag::fem::nonlinear::gpu::solve_floquet_hill(
        gpu_problem, gpu_field, &gpu_result, error.data(), error.size());
    if (gpu_status != FloquetHillStatus::success) {
        char diagnostic[3072]{};
        std::snprintf(diagnostic, sizeof(diagnostic),
            "GPU 2A ratio=%.17g phase_origin=%.17g phase0=%.17g status=%d: %s",
            exchange_ratio, phase_origin, phase.front(), static_cast<int>(gpu_status), error.data());
        check(false, diagnostic);
    }
    const auto receipt = workspace.finish();
    (void)receipt;

    check(cpu_result.certified && gpu_result.certified, "both spectra must be fully certified");
    check(cpu_result.orbit_residual_valid && gpu_result.orbit_residual_valid,
          "the exact finite-angle Larmor orbit must pass the full LLG residual");
    check(cpu_result.hill_residual_valid && gpu_result.hill_residual_valid,
          "CPU and GPU Hill eigenpairs must pass residual certification");
    check(cpu_result.replica_convergence_valid && gpu_result.replica_convergence_valid,
          "both K and K+1 Hill truncations must converge");
    check(cpu_result.replica_shift_valid && gpu_result.replica_shift_valid,
          "both temporal HBM replicas must be certified");
    check(cpu_result.goldstone_checked && cpu_result.goldstone_valid &&
              gpu_result.goldstone_checked && gpu_result.goldstone_valid,
          "the conservative autonomous phase multiplier must be isolated and certified");
    check(multiplicity_signature(cpu_result, omega) == multiplicity_signature(gpu_result, omega),
          "GPU spectrum must preserve the CPU P1 eigenvalue multiplicities");
    check(multiplicity_signature(gpu_result, omega) ==
              std::vector<std::size_t>({1u, 1u, 2u, 2u, 2u}),
          "the eight P1 Larmor lines must have multiplicities 1,2,2,2,1");

    const double fractional_ratio = std::remainder(exchange_ratio, 1.0);
    const std::array<double, 8> expected_frequency{
        -4.0 * fractional_ratio, -fractional_ratio, -fractional_ratio, 0.0,
        0.0, fractional_ratio, fractional_ratio, 4.0 * fractional_ratio};
    const auto cpu_order = spectral_order(cpu_result);
    const auto gpu_order = spectral_order(gpu_result);
    double maximum_relative_error = 0.0;
    for (std::size_t i = 0u; i < expected_frequency.size(); ++i) {
        const auto cpu_mu = cpu_result.exponents_s_inv[cpu_order[i]];
        const auto gpu_mu = gpu_result.exponents_s_inv[gpu_order[i]];
        check(std::abs(cpu_mu.real()) / omega < 1.0e-8 &&
                  std::abs(gpu_mu.real()) / omega < 1.0e-8,
              "undamped exchange acquired a resolved Floquet growth or decay");
        check(std::abs(cpu_mu.imag() / omega - expected_frequency[i]) < 1.0e-8 &&
                  std::abs(gpu_mu.imag() / omega - expected_frequency[i]) < 1.0e-8,
              "CPU or GPU spectrum differs from the eight analytic Larmor lines");
        const std::complex<double> expected_multiplier = std::polar(
            1.0, 2.0 * kPi * expected_frequency[i]);
        check(std::abs(cpu_result.multipliers[cpu_order[i]] - expected_multiplier) <
                  2.0 * kPi * 1.0e-8 &&
                  std::abs(gpu_result.multipliers[gpu_order[i]] - expected_multiplier) <
                  2.0 * kPi * 1.0e-8,
              "CPU or GPU multiplier disagrees with the rotating-frame solution");
        maximum_relative_error = std::max(maximum_relative_error,
            std::abs(cpu_mu - gpu_mu) / omega);
    }
    check(maximum_relative_error <= 2.0e-7,
          "GPU FP64 Floquet exponents differ from the CPU P1 reference");
    std::fprintf(stdout,
        "PASS: fem_gpu_floquet_hill_contract_2a_larmor_p1 ratio=%.1f equatorial_ku2=%d\n",
        exchange_ratio, equatorial_ku2 ? 1 : 0);
}
} // namespace

int main()
{
    compare_2a_device_spectrum_to_cpu_reference(1000.1, false);
    // Weak-bias regression: preserve the eight Larmor lines and their
    // multiplicities when the Zeeman scale is small relative to exchange.
    compare_2a_device_spectrum_to_cpu_reference(50000.1, false, 0.37);
    compare_2a_device_spectrum_to_cpu_reference(1.1, true);
    return 0;
}
