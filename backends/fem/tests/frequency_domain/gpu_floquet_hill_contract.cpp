#include "backend_handle.hpp"
#include "context.hpp"
#include "cpu/frequency_domain/nonlinear/fem_orbit_field.hpp"
#include "cpu/frequency_domain/nonlinear/floquet_hill.hpp"
#include "gpu/cuda/frequency_domain/nonlinear/workspace.cuh"
#include "gpu/cuda/frequency_domain/nonlinear/floquet_hill_internal.cuh"
#include "gpu/frequency_domain/nonlinear/floquet_hill.hpp"
#include "gpu/frequency_domain/nonlinear/orbit_field.hpp"
#include "nonlinear_dc_fixture.hpp"
#include "shared/frequency_domain/nonlinear/floquet_hill_refinement.hpp"

#include <algorithm>
#include <array>
#include <cmath>
#include <complex>
#include <cstddef>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <limits>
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
    for (std::size_t i = 0u; i < expected_frequency.size(); ++i) {
        check(std::abs(cpu_result.exponents_s_inv[i] - gpu_result.exponents_s_inv[i]) / omega <= 2.0e-7,
              "CPU and GPU Floquet exponents must share the same canonical output order");
    }
    std::fprintf(stdout,
        "PASS: fem_gpu_floquet_hill_contract_2a_larmor_p1 ratio=%.1f equatorial_ku2=%d\n",
        exchange_ratio, equatorial_ku2 ? 1 : 0);
}

void subharmonic_centered_replicas_do_not_crowd_out_distinct_modes()
{
    using namespace fullmag::fem::nonlinear::gpu;
    constexpr double omega = 1.0e9;
    // Period-doubling/subharmonic mode at -0.01*omega +/- 0.5i*omega produces
    // two centered eigenlines separated by omega in raw Im(mu). A second
    // distinct physical mode at -0.05*omega + 0.1i*omega must still be selected
    // when requested == 2.
    const std::vector<Complex64> eigenvalues{
        {-0.01 * omega, -0.5 * omega},  // 0: centered subharmonic replica (-)
        {-0.01 * omega,  0.5 * omega},  // 1: centered subharmonic replica (+)
        {-0.05 * omega,  0.1 * omega},  // 2: distinct physical mode #2
        {-0.01 * omega, -1.5 * omega},  // 3: -omega replica of 0
        {-0.01 * omega,  1.5 * omega},  // 4: +omega replica of 1
        {-0.05 * omega, -0.9 * omega},  // 5: -omega replica of 2
        {-0.05 * omega,  1.1 * omega},  // 6: +omega replica of 2
        {-0.20 * omega,  0.2 * omega},  // 7: lower-growth mode #3
    };
    const std::vector<std::size_t> valid{0u, 1u, 2u, 3u, 4u, 5u, 6u, 7u};
    const std::vector<std::size_t> centered{0u, 1u, 2u, 7u};
    const auto selected = select_gpu_hill_mode_indices(
        eigenvalues, valid, centered, 2u, omega, 1.0e-4, true);
    const auto has = [&](std::size_t index) {
        return std::find(selected.begin(), selected.end(), index) != selected.end();
    };
    check(has(0u) && has(1u), "both centered subharmonic replicas must be retained for host deduplication");
    check(has(2u), "subharmonic +/-0.5 replicas must not crowd out the second physical mode");
    check(has(5u) && has(6u), "replicas of the second physical mode must be selected");
    check(!has(7u), "modes strictly below the second distinct physical mode should remain excluded");
    std::puts("PASS: GPU subharmonic centered replica selection preserves distinct physical modes");
}

struct SyntheticGpuSpectrum {
    std::size_t dof = 0u;
    std::size_t harmonics = 0u;
    std::vector<std::complex<double>> eigenvalues;
    // cuSOLVER Xgeev stores each eigenvector as one column.
    std::vector<std::complex<double>> eigenvectors;
};

SyntheticGpuSpectrum run_synthetic_periodic_hill_gpu(
    fullmag::fem::nonlinear::gpu::Workspace &workspace,
    double omega, std::size_t harmonics, double pump_rotation_sign,
    std::size_t spins = 1u, std::size_t pumped = 1u)
{
    using namespace fullmag::fem::nonlinear::gpu;
    constexpr std::size_t phases = 32u;
    check(spins >= 1u && spins <= 3u && pumped <= std::min(spins, std::size_t{2}),
          "invalid synthetic oscillator layout");
    const std::size_t dof = 2u * spins;
    constexpr double bias = 1.5e-6;
    constexpr double pump = 3.0e-3;
    constexpr double alpha = 0.02;
    std::vector<double> magnetization(phases * spins * 3u, 0.0);
    std::vector<double> field(phases * spins * 3u, 0.0);
    std::vector<double> e1(phases * spins * 3u, 0.0);
    std::vector<double> e2(phases * spins * 3u, 0.0);
    std::vector<double> damping(spins, alpha);
    // The third spin has the same decay and folded frequency as the
    // unpumped slow pair. Its eigenvector lives 50000 carriers away.
    constexpr double slow = bias / (1.0 + alpha * alpha);
    constexpr double fast = 50000.0 + slow;
    if (spins == 3u) damping[2] = alpha * slow / fast;
    std::vector<double> phase(phases);
    std::vector<double> connection(phases * spins, 0.0);
    std::vector<Complex64> delta_h(phases * dof * spins * 3u, Complex64{0.0, 0.0});
    for (std::size_t p = 0u; p < phases; ++p) {
        phase[p] = 2.0 * kPi * static_cast<double>(p) / static_cast<double>(phases);
        const double c = pump * std::cos(3.0 * phase[p]);
        const double s = pump_rotation_sign * pump * std::sin(3.0 * phase[p]);
        for (std::size_t spin = 0; spin < spins; ++spin) {
            const std::size_t i = 3u * (p * spins + spin);
            magnetization[i + 2u] = 1.0;
            field[i + 2u] = spin == 2u ? fast * (1.0 + damping[spin] * damping[spin]) : bias;
            e1[i] = 1.0;
            e2[i + 1u] = 1.0;
            if (spin >= pumped) continue;
            // Pump rotation changes the temporal generator, not the spatial Q.
            const std::size_t x = ((p * dof + 2u * spin) * spins + spin) * 3u;
            const std::size_t y = x + 3u * spins;
            delta_h[x] = {c, 0.0};
            delta_h[x + 1u] = {-s, 0.0};
            delta_h[y] = {-s, 0.0};
            delta_h[y + 1u] = {-c, 0.0};
        }
    }

    Buffer<double> d_m(workspace, magnetization.size());
    Buffer<double> d_h(workspace, field.size());
    Buffer<double> d_e1(workspace, e1.size());
    Buffer<double> d_e2(workspace, e2.size());
    Buffer<double> d_alpha(workspace, damping.size());
    Buffer<double> d_phase(workspace, phase.size());
    Buffer<double> d_connection(workspace, connection.size());
    Buffer<Complex64> d_dm(workspace, phases * dof * spins * 3u);
    Buffer<Complex64> d_dh(workspace, delta_h.size());
    Buffer<Complex64> d_generators(workspace, phases * dof * dof);
    d_m.upload(magnetization.data(), magnetization.size());
    d_h.upload(field.data(), field.size());
    d_e1.upload(e1.data(), e1.size());
    d_e2.upload(e2.data(), e2.size());
    d_alpha.upload(damping.data(), damping.size());
    d_phase.upload(phase.data(), phase.size());
    d_connection.upload(connection.data(), connection.size());
    d_dh.upload(delta_h.data(), delta_h.size());
    launch_periodic_cell_tangent_directions(
        workspace, d_e1.data(), d_e2.data(), phases, spins, 0u, dof, d_dm.data());
    launch_periodic_cell_generator_chunk(
        workspace, d_m.data(), d_h.data(), d_dm.data(), d_dh.data(),
        d_e1.data(), d_e2.data(), d_alpha.data(), phases, spins, dof,
        0u, dof, omega, d_generators.data());
    launch_periodic_cell_tangent_connection(
        workspace, d_connection.data(), phases, spins, dof, d_generators.data());

    const std::size_t dimension = dof * (2u * harmonics + 1u);
    Buffer<Complex64> d_matrix(workspace, dimension * dimension);
    Buffer<Complex64> d_values(workspace, dimension);
    Buffer<Complex64> d_vectors(workspace, dimension * dimension);
    Buffer<int> d_info(workspace, 1u);
    launch_periodic_cell_hill_matrix(workspace, d_generators.data(), d_phase.data(),
        phases, dof, harmonics, omega, d_matrix.data());
    solve_fp64_hill_xgeev(workspace, static_cast<int>(dimension), d_matrix.data(),
        d_values.data(), d_vectors.data(), d_info.data(), 256u * 1024u * 1024u);
    int info = -1;
    d_info.download(&info, 1u);
    check(info == 0, "synthetic periodic GPU Xgeev returned a nonzero info code");
    std::vector<Complex64> values(dimension), vectors(dimension * dimension);
    d_values.download(values.data(), values.size());
    d_vectors.download(vectors.data(), vectors.size());
    SyntheticGpuSpectrum result;
    result.dof = dof;
    result.harmonics = harmonics;
    result.eigenvalues.resize(dimension);
    result.eigenvectors.resize(dimension * dimension);
    for (std::size_t i = 0u; i < dimension; ++i) {
        result.eigenvalues[i] = {values[i].real, values[i].imag};
    }
    for (std::size_t i = 0u; i < dimension * dimension; ++i) {
        result.eigenvectors[i] = {vectors[i].real, vectors[i].imag};
    }
    return result;
}

fullmag::fem::nonlinear::gpu::HillSpectrum select_and_order_synthetic_spectrum(
    const SyntheticGpuSpectrum &source, std::size_t requested, double omega)
{
    using namespace fullmag::fem::nonlinear::gpu;
    const std::size_t dof = source.dof;
    const std::size_t dimension = source.eigenvalues.size();
    std::vector<Complex64> eigenvalues(dimension);
    std::vector<std::size_t> valid(dimension), centered;
    std::vector<HillHostCandidate> candidates(dimension);
    std::iota(valid.begin(), valid.end(), 0u);
    centered.reserve(dimension);
    for (std::size_t i = 0u; i < dimension; ++i) {
        eigenvalues[i] = {source.eigenvalues[i].real(), source.eigenvalues[i].imag()};
        HillHostCandidate &candidate = candidates[i];
        candidate.raw_mu = source.eigenvalues[i];
        candidate.relative_residual = 0.0;
        candidate.vector.resize(dimension);
        double total = 0.0, outer = 0.0, first = 0.0, second = 0.0;
        for (std::size_t row = 0u; row < dimension; ++row) {
            const auto value = source.eigenvectors[i * dimension + row];
            candidate.vector[row] = value;
            const long long harmonic = static_cast<long long>(row / dof) -
                static_cast<long long>(source.harmonics);
            const double energy = std::norm(value);
            total += energy;
            first += harmonic * energy;
            second += harmonic * harmonic * energy;
            if (row / dof == 0u || row / dof == 2u * source.harmonics) outer += energy;
        }
        candidate.outer_fraction = total > 0.0
            ? std::sqrt(outer / total) : 1.0;
        candidate.harmonic_centroid = total > 0.0
            ? first / total : std::numeric_limits<double>::infinity();
        candidate.harmonic_second_moment = total > 0.0
            ? second / total : std::numeric_limits<double>::infinity();
        if (std::isfinite(candidate.harmonic_centroid) &&
            std::abs(candidate.harmonic_centroid) <= 0.5 + 1.0e-8) {
            centered.push_back(i);
        }
    }
    const auto selected = select_gpu_hill_mode_indices(
        eigenvalues, valid, centered, requested, omega, 1.0e-4, true);
    HillSpectrum spectrum;
    spectrum.dimension = dimension;
    spectrum.dof = dof;
    spectrum.harmonics = source.harmonics;
    spectrum.periodic_cell_bloch = true;
    for (const std::size_t index : selected) {
        spectrum.raw_candidates.push_back(std::move(candidates[index]));
    }
    order_gpu_hill_spectrum(spectrum, omega);
    return spectrum;
}

using SyntheticComplex = std::complex<double>;

std::array<SyntheticComplex, 2u> analytic_synthetic_modes(
    double pump_rotation_sign, bool include_pump)
{
    constexpr double bias = 1.5e-6;
    constexpr double pump = 3.0e-3;
    constexpr double alpha = 0.02;
    constexpr double d = 1.0 + alpha * alpha;
    const double bias_over_d = bias / d;
    double frequency = bias_over_d;
    if (include_pump) {
        const double center = 1.5 * pump_rotation_sign + bias_over_d;
        const double discriminant = center * center - pump * pump / d;
        check(discriminant > 0.0, "synthetic 2x2 polarization discriminant must be positive");
        const double root = std::sqrt(discriminant);
        // Rationalize sqrt(discriminant) - 1.5 to retain the O(1e-6)
        // frequency shift accurately beside the O(1) rotating-frame term.
        frequency = pump_rotation_sign * ((discriminant - 2.25) / (root + 1.5));
    }
    const double growth = -alpha * bias_over_d;
    const double magnitude = std::abs(frequency);
    return {SyntheticComplex(growth, -magnitude),
            SyntheticComplex(growth, magnitude)};
}

double central_polarization_sign(
    const fullmag::fem::nonlinear::gpu::HillHostCandidate &candidate,
    std::size_t dof, std::size_t harmonics)
{
    const std::size_t center = harmonics * dof;
    if (dof < 2u || candidate.vector.size() < center + dof) return 0.0;
    const SyntheticComplex x = candidate.vector[center];
    const SyntheticComplex y = candidate.vector[center + 1u];
    const double norm = std::norm(x) + std::norm(y);
    if (!(norm > 0.0) || !std::isfinite(norm)) return 0.0;
    return 2.0 * (std::conj(x) * y).imag() / norm;
}

void print_synthetic_selection(
    const char *label, double pump_rotation_sign, double omega,
    std::size_t requested,
    const fullmag::fem::nonlinear::gpu::HillSpectrum &spectrum)
{
    std::printf("GPU synthetic %s pump_rotation=%+.0f omega=%.2e requested=%zu "
                "available=%zu\n", label, pump_rotation_sign, omega, requested,
                spectrum.unique_candidates.size());
    const std::size_t count = std::min(requested, spectrum.unique_candidates.size());
    for (std::size_t rank = 0u; rank < count; ++rank) {
        const auto &candidate = spectrum.unique_candidates[rank];
        const double helicity = central_polarization_sign(
            candidate, spectrum.dof, spectrum.harmonics);
        const auto h0 = candidate.vector[spectrum.harmonics * spectrum.dof];
        const auto h0_next = candidate.vector[spectrum.harmonics * spectrum.dof + 1u];
        std::printf("  rank=%zu raw_mu/omega=(%+.15e,%+.15e) "
                    "principal_mu/omega=(%+.15e,%+.15e) "
                    "h0=(%+.9e,%+.9e) helicity=%+.12e\n",
            rank, candidate.raw_mu.real() / omega, candidate.raw_mu.imag() / omega,
            candidate.principal_mu.real() / omega, candidate.principal_mu.imag() / omega,
            h0.real(), h0_next.real(), helicity);
    }
}

bool matches_analytic_synthetic_modes(
    const char *label, double pump_rotation_sign, double omega,
    const fullmag::fem::nonlinear::gpu::HillSpectrum &spectrum,
    bool include_pump)
{
    const auto expected = analytic_synthetic_modes(pump_rotation_sign, include_pump);
    if (spectrum.unique_candidates.size() < expected.size()) {
        std::printf("GPU synthetic %s pump_rotation=%+.0f has only %zu centered modes\n",
            label, pump_rotation_sign, spectrum.unique_candidates.size());
        return false;
    }
    double maximum_error = 0.0;
    for (const SyntheticComplex expected_mode : expected) {
        std::size_t best_rank = spectrum.unique_candidates.size();
        SyntheticComplex best_actual{};
        double error = std::numeric_limits<double>::infinity();
        for (std::size_t rank = 0u; rank < spectrum.unique_candidates.size(); ++rank) {
            const SyntheticComplex actual = spectrum.unique_candidates[rank].principal_mu / omega;
            const double candidate_error = std::abs(actual - expected_mode);
            if (candidate_error < error) {
                best_rank = rank;
                best_actual = actual;
                error = candidate_error;
            }
        }
        maximum_error = std::max(maximum_error, error);
        std::printf("GPU synthetic analytic %s pump_rotation=%+.0f omega=%.2e rank=%zu "
                    "actual=(%+.15e,%+.15e) expected=(%+.15e,%+.15e) "
                    "error=%.12e\n",
            label, pump_rotation_sign, omega, best_rank, best_actual.real(), best_actual.imag(),
            expected_mode.real(), expected_mode.imag(), error);
    }
    return maximum_error <= 1.0e-11;
}

bool periodic_gpu_operator_preserves_polarization_under_time_rescaling()
{
    using namespace fullmag::fem::nonlinear::gpu;
    constexpr double bias = 1.5e-6;
    constexpr double alpha = 0.02;
    const double scaled_bias = bias / (1.0 + alpha * alpha);
    const auto initial = initial_magnetization(kCone);
    auto gpu_plan = plan(true, 1000.1, kCone, initial);
    std::unique_ptr<fullmag_fem_backend, decltype(&fullmag_fem_backend_destroy)> backend(
        fullmag_fem_backend_create(&gpu_plan), fullmag_fem_backend_destroy);
    check(backend != nullptr, fullmag_fem_backend_last_error(nullptr));
    Workspace workspace(backend->context.mfem_context.selected_device_index);
    for (double pump_rotation_sign : {1.0, -1.0}) {
        for (double omega : {1.0e-3, 0.5, 1.0, 1.0e9}) {
            const auto coarse_raw = run_synthetic_periodic_hill_gpu(
                workspace, omega, 2u, pump_rotation_sign);
            const auto refined_raw = run_synthetic_periodic_hill_gpu(
                workspace, omega, 3u, pump_rotation_sign);
            const auto coarse_one = select_and_order_synthetic_spectrum(coarse_raw, 1u, omega);
            const auto refined_one = select_and_order_synthetic_spectrum(refined_raw, 1u, omega);
            print_synthetic_selection("coarse K=2", pump_rotation_sign, omega, 1u, coarse_one);
            print_synthetic_selection("refined K=3", pump_rotation_sign, omega, 1u, refined_one);
            check(matches_analytic_synthetic_modes(
                      "coarse K=2", pump_rotation_sign, omega, coarse_one, false),
                  "coarse GPU synthetic spectrum must match the independent 2x2 roots");
            check(matches_analytic_synthetic_modes(
                      "refined K=3", pump_rotation_sign, omega, refined_one, true),
                  "refined GPU synthetic spectrum must match the independent 2x2 roots");
            double one_mode_error = 0.0;
            const auto one_match = match_gpu_hill_spectra(
                coarse_one, refined_one, 1u, omega, one_mode_error);
            check(one_match.size() == 1u, "production GPU matcher rejected the one-mode spectrum");
            const auto coarse_modes = analytic_synthetic_modes(pump_rotation_sign, false);
            const auto refined_modes = analytic_synthetic_modes(pump_rotation_sign, true);
            const double frequency_drift = std::abs(
                std::abs(refined_modes[0].imag()) - std::abs(coarse_modes[0].imag()));
            const double expected_one_error = pump_rotation_sign > 0.0
                ? 1.0 : frequency_drift;
            const double coarse_helicity = central_polarization_sign(
                coarse_one.unique_candidates.front(), coarse_one.dof, coarse_one.harmonics);
            const double refined_helicity = central_polarization_sign(
                refined_one.unique_candidates.front(), refined_one.dof, refined_one.harmonics);
            std::printf("GPU synthetic pump_rotation=%+.0f omega=%.2e modes=1 "
                        "production_match_error=%.15e expected=%.15e "
                        "helicity_product=%+.12e\n",
                pump_rotation_sign, omega, one_mode_error, expected_one_error,
                coarse_helicity * refined_helicity);
            check(std::abs(coarse_helicity) > 0.9 && std::abs(refined_helicity) > 0.9 &&
                  (pump_rotation_sign > 0.0
                      ? coarse_helicity * refined_helicity < -0.9
                      : coarse_helicity * refined_helicity > 0.9),
                  "K/K+1 one-mode eigenvectors must show the analytic polarization relation");
            if (pump_rotation_sign > 0.0) {
                check(std::abs(one_mode_error - 1.0) < 1.0e-5,
                      "CPU-orientation one-mode control must detect the polarization switch");
            } else {
                check(std::abs(one_mode_error - expected_one_error) <= 1.0e-11,
                      "reversed-pump one-mode control must match the analytic 2x2 frequency drift");
            }

            const auto coarse_two = select_and_order_synthetic_spectrum(coarse_raw, 2u, omega);
            const auto refined_two = select_and_order_synthetic_spectrum(refined_raw, 2u, omega);
            print_synthetic_selection("coarse K=2", pump_rotation_sign, omega, 2u, coarse_two);
            print_synthetic_selection("refined K=3", pump_rotation_sign, omega, 2u, refined_two);
            double two_mode_error = 0.0;
            const auto two_match = match_gpu_hill_spectra(
                coarse_two, refined_two, 2u, omega, two_mode_error);
            check(two_match.size() == 2u, "production GPU matcher rejected the two-mode spectrum");
            const double expected_two_error = pump_rotation_sign > 0.0
                ? 2.0 * scaled_bias : frequency_drift;
            std::printf("GPU synthetic pump_rotation=%+.0f omega=%.2e modes=2 "
                        "production_match_error=%.15e expected=%.15e\n",
                pump_rotation_sign, omega, two_mode_error, expected_two_error);
            check(std::abs(two_mode_error - expected_two_error) <= 1.0e-11,
                  "two requested GPU modes must match the analytic K/K+1 refinement error");
        }
    }
    // Even a single requested line needs every independent polarization at
    // the cutoff. Compare actual GPU eigenvectors, including the remote carrier.
    for (double omega : {1.e-3, 0.5, 1.0, 1.e9}) {
        for (std::size_t spins : {2u, 3u}) {
            for (std::size_t pumped = 0u; pumped <= (spins == 2u ? 2u : 1u); ++pumped) {
                const auto a = run_synthetic_periodic_hill_gpu(workspace, omega, 2u, 1., spins, pumped);
                const auto b = run_synthetic_periodic_hill_gpu(workspace, omega, 3u, 1., spins, pumped);
                for (std::size_t count : {std::size_t{1}, 2u * spins}) {
                    if (count > 1u && pumped && pumped < spins) continue;
                    const auto coarse = select_and_order_synthetic_spectrum(a, count, omega);
                    const auto refined = select_and_order_synthetic_spectrum(b, count, omega);
                    check(coarse.unique_candidates.size() == spins * 2u &&
                              refined.unique_candidates.size() == spins * 2u,
                          "GPU centered modes lost a polarization or retained a duplicate");
                    double error = 0.;
                    const auto match = match_gpu_hill_spectra(coarse, refined, count, omega, error);
                    const double expected = count == 1u
                        ? static_cast<double>(pumped) / spins : (pumped ? 2. * scaled_bias : 0.);
                    std::printf("GPU folded multiplet omega=%.2e spins=%zu pumped=%zu "
                                "requested=%zu error=%.15e expected=%.15e\n",
                                omega, spins, pumped, count, error, expected);
                    check(match.size() == count &&
                              std::abs(error - expected) < (spins == 2u ? 1.e-10 : 1.e-7),
                          "a truncated request did not compare the full folded polarization space");
                }
            }
        }
    }
    const auto receipt = workspace.finish();
    check(receipt.linear_solve_count == 56u,
          "all raw GPU polarization and multiplet spectra must have been solved");
    std::printf("PASS: GPU synthetic periodic operator/Xgeev scales=4 pump_rotations=2 spins=1,2,3 solves=%llu\n",
        static_cast<unsigned long long>(receipt.linear_solve_count));
    return true;
}

// Isospectral K/K+1 truncations can still disagree on the physical span.
// Exercise the same matcher that consumes the device eigenvectors.
void refinement_preserves_complete_eigenspaces()
{
    using namespace fullmag::fem::nonlinear::gpu;
    const auto exercise = [](double omega, bool periodic) {
        const auto make = [omega, periodic](std::size_t k, std::size_t gauge) {
            HillSpectrum result;
            result.periodic_cell_bloch = periodic;
            result.dof = 4;
            result.harmonics = k;
            result.dimension = (2 * k + 1) * result.dof;
            for (std::size_t j = 0; j < 3; ++j) {
                HillHostCandidate candidate;
                // The third mode folds onto the doublet from a distant
                // exchange frequency. Its physical offset must survive.
                candidate.principal_mu = {0.0, 0.125 * omega};
                candidate.raw_mu = {0.0, (0.125 + static_cast<double>(gauge) + (j == 2 ? 50000.0 : 0.0)) * omega};
                candidate.vector.resize(result.dimension);
                candidate.vector[(k - gauge)*result.dof + j] = 1.0;
                result.unique_candidates.push_back(std::move(candidate));
            }
            return result;
        };
        auto coarse = make(2, 0);
        auto rotated = make(3, 1);
        using fullmag::fem::nonlinear::spectral::minimum_cost_spectrum_matching;
        // Only occupied Fourier windows enter the allocation, independent
        // of the size of the gap. A genuinely undersized budget must fail.
        check(minimum_cost_spectrum_matching(coarse, rotated, 3u, omega, true, 4u,
                                              16384u).size() == 3u,
              "an empty carrier gap exhausted the bounded matching workspace");
        for (const std::size_t limit : {128u, 1024u}) {
            bool refused = false;
            try {
                (void)minimum_cost_spectrum_matching(coarse, rotated, 3u, omega, true, 4u, limit);
            } catch (const std::length_error &) {
                refused = true;
            }
            check(refused, "an undersized cost or multiplet workspace was accepted");
        }
        auto &a = rotated.unique_candidates[0].vector;
        auto &b = rotated.unique_candidates[1].vector;
        const double scale = std::sqrt(0.5);
        a[8] = a[9] = scale;
        b[8] = HillHostComplex(0.0, scale);
        b[9] = -b[8];
        const auto error = [&](const HillSpectrum &trial, std::size_t count) {
            double maximum = 0.0;
            const auto pairing = match_gpu_hill_spectra(coarse, trial, count, omega, maximum);
            check(pairing.size() == count, "eigenspace matching lost a leading index");
            return maximum;
        };
        for (const std::size_t count : {1u, 3u}) {
            check(error(rotated, count) < 1.e-12,
                  "refinement must accept a rotated basis and an equivalent temporal gauge");
            auto changed = rotated;
            auto &v = changed.unique_candidates[2].vector;
            v[10] = 0.0;
            v[11] = 1.0;
            check(std::abs(error(changed, count) - 1.0/3.0) < 1.e-12,
                  "unchanged eigenvalues cannot certify a substituted direction beyond the requested cut");
            changed.unique_candidates[2].vector = a;
            changed.unique_candidates[2].raw_mu = changed.unique_candidates[0].raw_mu;
            check(error(changed, count) == 1.0, "a dependent triple must fail the numerical rank test");
        }
        rotated.unique_candidates.pop_back();
        check(error(rotated, 1) == 1.0, "a single request must not hide a change of multiplicity");

        // A single resolved line uses the absolute vector correlation on
        // common support. Select the same gauge in two different zones.
        coarse.unique_candidates.resize(1);
        auto single = make(3, 1);
        single.unique_candidates.resize(1);
        auto &v = single.unique_candidates.front().vector;
        const HillHostComplex phase{0., 1.};
        v[8] = phase;
        v[6 * single.dof] = 0.5; // outside K, but less power than in the common band
        check(error(single, 1) < 1.e-14, "a phase or harmless unmatched edge changed polarization");
        v[8] = 0.6 * phase;
        v[9] = 0.8;
        check(std::abs(error(single, 1) - 0.4) < 1.e-13,
              "an isolated polarization must use one minus absolute correlation");
        v[8] = 0.0;
        check(error(single, 1) == 1.0, "a single orthogonal polarization must be rejected");
        v[8] = 1.0;
        v[9] = 0.0;
        v[6 * single.dof] = 2.0;
        check(error(single, 1) == 1.0, "a dominant tail outside the shared band invalidates a match");
        v[6 * single.dof] = 0.0;
        single.unique_candidates[0].raw_mu += HillHostComplex{0.0, 50000.0 * omega};
        check(error(single, 1) == 1.0, "a far carrier cannot substitute for a singleton");
    };
    for (double omega : {1.e-3, 0.5, 1.0, 1.e9}) {
        exercise(omega, false);
        exercise(omega, true);
    }
    std::puts("PASS: GPU K/K+1 finite and periodic common bands, scales=4, ranks=1,3");
}

void verify_gpu_2c_hill(
    fullmag::fem::test::dc::Current current_kind, double u, double phase_origin,
    std::size_t requested, std::size_t oscillator_count, bool expect_fold_rejection,
    double transverse_field = 0.0)
{
    using namespace fullmag::fem::nonlinear::gpu;
    namespace dc = fullmag::fem::test::dc;
    const double current = dc::density(current_kind, u);
    const double initial_current = 0.97 * current;
    auto descriptor = dc::plan(current_kind, initial_current);
    descriptor.external_field_am[0] = transverse_field;
    if (oscillator_count == kSpins) descriptor.enable_exchange = 0;
    if (oscillator_count == 2u) dc::attach_cpp_pair(descriptor);
    const std::size_t spins = oscillator_count == 2u ? 2u * kSpins : kSpins;
    std::unique_ptr<fullmag_fem_backend, decltype(&fullmag_fem_backend_destroy)> backend(
        fullmag_fem_backend_create(&descriptor), fullmag_fem_backend_destroy);
    check(backend != nullptr, fullmag_fem_backend_last_error(nullptr));

    Workspace workspace(backend->context.mfem_context.selected_device_index);
    OrbitField field(backend->context, workspace);
    std::string prepare_error;
    check(field.prepare_autonomous(prepare_error), prepare_error.c_str());
    check(field.spin_count() == spins, "2C fixture must bind all active GPU spins");
    check(std::abs(field.autonomous_reference_current_a_per_m2() - initial_current) <=
              64.0 * std::numeric_limits<double>::epsilon() * std::abs(current),
          "2C field must retain the signed current from its prepared plan");

    std::array<double, kPhases> phase{};
    std::vector<double> orbit(kPhases * 3u * spins);
    const double radius = std::sqrt(1.0 - u * u);
    for (std::size_t p = 0; p < kPhases; ++p) {
        phase[p] = phase_origin + 2.0 * kPi * static_cast<double>(p) /
            static_cast<double>(kPhases);
        for (std::size_t spin = 0; spin < spins; ++spin) {
            const std::size_t island = spin / (spins / oscillator_count);
            const double local_origin = phase_origin + 1.17 * static_cast<double>(island);
            const double theta = 2.0 * kPi * static_cast<double>(p) /
                static_cast<double>(kPhases) + local_origin;
            double *m = orbit.data() + 3u * (p * spins + spin);
            m[0] = radius * std::cos(theta);
            m[1] = radius * std::sin(theta);
            m[2] = u;
        }
    }
    const std::vector<double> alpha = field.alpha_by_spin();
    FloquetHillProblem problem{};
    problem.spin_count = spins;
    problem.phase_count = kPhases;
    problem.hill_harmonics = 2u;
    problem.num_exponents = requested;
    problem.phase_rad = phase.data();
    problem.orbit_m_aos = orbit.data();
    problem.alpha_by_spin = alpha.data();
    problem.gamma0_m_per_a_s = dc::gamma0;
    problem.angular_frequency_rad_s = dc::frequency(current_kind, u);
    problem.orbit_kind = fullmag::fem::nonlinear::FloquetHillOrbitKind::auto_oscillator_2c;
    problem.current_density_a_per_m2 = current;

    FloquetHillResult result{};
    std::array<char, 2048> error{};
    auto reversed = problem;
    reversed.current_density_a_per_m2 = -current;
    check(solve_floquet_hill(reversed, field, &result, error.data(), error.size()) ==
              FloquetHillStatus::invalid_input && !result.certified,
          "2C current with the sign opposite to the anchor must fail before eigensolving");
    const FloquetHillStatus status = solve_floquet_hill(
        problem, field, &result, error.data(), error.size());
    const auto receipt = workspace.finish();
    if (expect_fold_rejection) {
        if (status != FloquetHillStatus::convergence_rejected ||
            std::string(error.data()).find("2C phase multiplicity unresolved") == std::string::npos) {
            char diagnostic[2304]{};
            std::snprintf(diagnostic, sizeof(diagnostic),
                "2C fold must reject unresolved phase/Jordan multiplicity: kind=%d u=%.12g "
                "J=%+.12e requested=%zu status=%d diagnostic=%s",
                static_cast<int>(current_kind), u, current, requested,
                static_cast<int>(status), error.data());
            check(false, diagnostic);
        }
        check(receipt.linear_solve_count == 2u,
              "2C fold check must run both GPU K and K+1 eigensolves");
        std::printf("GPU 2C fold rejected kind=%d u=%.12g J=%+.12e requested=%zu: %s\n",
            static_cast<int>(current_kind), u, current, requested, error.data());
        return;
    }
    if (status != FloquetHillStatus::success) {
        char diagnostic[2304]{};
        std::snprintf(diagnostic, sizeof(diagnostic),
            "GPU 2C kind=%d u=%.12g phase0=%.12g J=%+.12e requested=%zu status=%d: %s",
            static_cast<int>(current_kind), u, phase_origin, current, requested,
            static_cast<int>(status), error.data());
        check(false, diagnostic);
    }
    check(result.certified && result.orbit_residual_valid && result.hill_residual_valid &&
              result.replica_convergence_valid && result.replica_shift_valid,
          "GPU 2C must certify full LLGS residual, K/K+1 spectrum and both temporal replicas");
    check(result.goldstone_checked && result.goldstone_valid,
          "finite-Q=0 GPU 2C must isolate and certify the autonomous phase multiplier");
    check(result.exponent_count == requested && receipt.linear_solve_count == 2u,
          "GPU 2C must return the requested Hill modes after both device eigensolves");
    check(result.field_sample_count == result.operator_phase_count * (1u + 2u * spins),
          "GPU 2C must evaluate base field and all tangent directions exactly once per phase");
    if (transverse_field != 0.0) {
        check(result.relative_gilbert_residual > 1.e-11,
              "CPP phase projection control must have a measurable orbit defect");
    }
    if (oscillator_count > 1u) {
        const double omega = problem.angular_frequency_rad_s;
        const double predicted = dc::alpha * (1.0 - u*u) / (1.0 + dc::alpha*dc::alpha) *
            (dc::gamma0 * dc::hk - 3.0 * omega / (5.0 - 3.0*u));
        const auto count = [&](double mu) {
            return static_cast<std::size_t>(std::count_if(
                result.exponents_s_inv.begin(), result.exponents_s_inv.end(),
                [=](std::complex<double> value) { return std::abs(value - mu) <= 1.e-8 * omega; }));
        };
        std::printf("GPU 2C independent phases=%zu amplitudes=%zu expected=%zu rate=%.12g\n",
                    count(0.0), count(predicted), oscillator_count, predicted);
        check(count(0.0) == oscillator_count && count(predicted) == oscillator_count,
              "independent CPP oscillators must preserve every phase and amplitude direction");
    }
    std::printf("PASS: GPU 2C Hill kind=%d u=%.12g phase0=%.6g J=%+.9e "
                "modes=%zu field_samples=%zu\n",
        static_cast<int>(current_kind), u, phase_origin, current, requested,
        result.field_sample_count);
}

void finite_gpu_2c_llgs_phase_and_fold_contract()
{
    using fullmag::fem::test::dc::Current;
    verify_gpu_2c_hill(Current::cpp, 0.25, 0.37, 2u * kSpins, 1u, false);
    // The tiny transverse bias leaves a measurable tangent defect below
    // the orbit tolerance. Only the original matrix may identify its phase.
    verify_gpu_2c_hill(Current::cpp, 0.25, -0.81, 2u * kSpins, 1u, false, 7.e-5);
    verify_gpu_2c_hill(Current::reversed_cpp, 0.25, -0.29, 2u * kSpins, 1u, false);
    verify_gpu_2c_hill(Current::sot, 0.7, 0.19, 2u * kSpins, 1u, false);
    // At the exact CPP current fold the phase is still a valid one-mode
    // eigenspace, but the amplitude direction joins its Jordan chain. A
    // complete transverse request must be refused instead of filled by an
    // unrelated damped exchange mode.
    constexpr double fold_u = 1.0 / 12.0;
    verify_gpu_2c_hill(Current::cpp, fold_u, 0.41, 1u, 1u, false);
    verify_gpu_2c_hill(Current::cpp, fold_u, 0.41, 2u * kSpins, 1u, true);
    for (double offset : {-1.e-7, 1.e-7})
        verify_gpu_2c_hill(Current::cpp, fold_u + offset, -0.38, 2u, 1u, true);
    verify_gpu_2c_hill(Current::cpp, 0.25, -0.63, 4u, 2u, false);
    verify_gpu_2c_hill(Current::cpp, 0.25, 0.13, 2u * kSpins, kSpins, false);
}
} // namespace

int main()
{
    subharmonic_centered_replicas_do_not_crowd_out_distinct_modes();
    refinement_preserves_complete_eigenspaces();
    compare_2a_device_spectrum_to_cpu_reference(1000.1, false);
    // Weak-bias regression: preserve the eight Larmor lines and their
    // multiplicities when the Zeeman scale is small relative to exchange.
    compare_2a_device_spectrum_to_cpu_reference(50000.1, false, 0.37);
    compare_2a_device_spectrum_to_cpu_reference(1.1, true);
    check(periodic_gpu_operator_preserves_polarization_under_time_rescaling(),
          "GPU periodic-cell polarization time-rescaling regression failed");
    finite_gpu_2c_llgs_phase_and_fold_contract();
    return 0;
}
