#include "backend_handle.hpp"
#include "context.hpp"
#include "cpu/frequency_domain/nonlinear/fem_orbit_field.hpp"
#include "gpu/cuda/frequency_domain/nonlinear/workspace.cuh"
#include "gpu/frequency_domain/nonlinear/orbit_field.hpp"
#include "nonlinear_tetrahedron.hpp"

#include <algorithm>
#include <array>
#include <cmath>
#include <complex>
#include <cstdio>
#include <initializer_list>
#include <cstdlib>
#include <memory>
#include <mfem.hpp>
#include <stdexcept>
#include <string>
#include <utility>
#include <vector>

namespace {
constexpr std::size_t kNodes = 4u;
constexpr std::size_t kSpins = kNodes;
constexpr std::size_t kStride = 3u * kSpins;
constexpr std::size_t kPhases = 7u;
constexpr std::size_t kDirections = 2u;
constexpr double kPi = 3.1415926535897932384626433832795;

const std::array<double, kStride> kInitial{
    0.0, 0.0, 1.0, 0.0, 0.0, 1.0,
    0.0, 0.0, 1.0, 0.0, 0.0, 1.0};
const std::array<double, kNodes> kNodalMs{5.6e5, 6.1e5, 6.7e5, 7.2e5};
const std::array<double, 1> kElementMs{6.4e5};
enum class MsMode { uniform, nodal, elementwise };
enum class AnisotropyMode {
    none, uniaxial, cubic, combined, uniform_uniaxial, nodal_uniform_uniaxial, uniform_cubic
};
constexpr double kMu0 = 1.2566370614359173e-6;
constexpr double kUniformKu1 = 0.5 * kMu0 * 8.0e5 * 4.0e4;
constexpr std::array<double, kNodes> kNodalUniformKu1{
    kUniformKu1, kUniformKu1, kUniformKu1, kUniformKu1};
const std::array<double, kNodes> kKu1{1.1e4, -0.8e4, 1.7e4, 0.6e4};
const std::array<double, kNodes> kKu2{0.4e4, 1.0e4, -0.5e4, 0.2e4};
constexpr double kInvSqrt3 = 0.57735026918962576451;
const std::array<double, kNodes> kAxisX{0.0, 0.6, 0.0, kInvSqrt3};
const std::array<double, kNodes> kAxisY{0.0, 0.0, 0.8, kInvSqrt3};
const std::array<double, kNodes> kAxisZ{1.0, 0.8, 0.6, kInvSqrt3};
const std::array<double, kNodes> kKc1{0.8e4, -0.3e4, 1.2e4, 0.5e4};
const std::array<double, kNodes> kKc2{-0.2e4, 0.4e4, 0.7e4, -0.6e4};
const std::array<double, kNodes> kKc3{0.1e4, -0.5e4, 0.3e4, 0.9e4};

void check(bool condition, const char *message)
{
    if (!condition) {
        std::fprintf(stderr, "gpu_orbit_field_contract: %s\n", message);
        std::exit(1);
    }
}

fullmag_fem_plan_desc make_plan(bool gpu, MsMode ms_mode, AnisotropyMode anisotropy)
{
    auto value = fullmag::fem::test::tetrahedron::zeeman_tetrahedron(kInitial);
    value.material.saturation_magnetisation = 8.0e5;
    if (ms_mode == MsMode::nodal) {
        value.ms_field = kNodalMs.data();
        value.ms_field_len = kNodalMs.size();
    } else if (ms_mode == MsMode::elementwise) {
        value.ms_element_field = kElementMs.data();
        value.ms_element_field_len = kElementMs.size();
    }
    value.enable_exchange = 1;
    value.gpu_device_index = gpu ? 0 : -1;
    value.mfem_device_string = gpu ? "cuda" : "cpu";
    value.external_field_am[0] = 2.5e4;
    value.external_field_am[2] = 1.2e5;
    value.precession_enabled = 1;
    value.has_precession_enabled = 1;
    if (anisotropy == AnisotropyMode::uniform_uniaxial ||
        anisotropy == AnisotropyMode::nodal_uniform_uniaxial) {
        value.external_field_am[0] = 0.0;
        value.external_field_am[2] = 6.0e4;
        value.has_uniaxial_anisotropy = 1;
        value.uniaxial_anisotropy_constant = kUniformKu1;
        value.anisotropy_axis[2] = 1.0;
        if (anisotropy == AnisotropyMode::nodal_uniform_uniaxial) {
            value.ku_field = kNodalUniformKu1.data();
            value.ku_field_len = kNodalUniformKu1.size();
        }
    }
    if (anisotropy == AnisotropyMode::uniaxial || anisotropy == AnisotropyMode::combined) {
        value.has_uniaxial_anisotropy = 1;
        value.ku_field = kKu1.data();
        value.ku_field_len = kKu1.size();
        value.ku2_field = kKu2.data();
        value.ku2_field_len = kKu2.size();
        value.anisotropy_axis_x_field = kAxisX.data();
        value.anisotropy_axis_x_field_len = kAxisX.size();
        value.anisotropy_axis_y_field = kAxisY.data();
        value.anisotropy_axis_y_field_len = kAxisY.size();
        value.anisotropy_axis_z_field = kAxisZ.data();
        value.anisotropy_axis_z_field_len = kAxisZ.size();
    }
    if (anisotropy == AnisotropyMode::cubic || anisotropy == AnisotropyMode::combined) {
        value.has_cubic_anisotropy = 1;
        value.kc1_field = kKc1.data();
        value.kc1_field_len = kKc1.size();
        value.kc2_field = kKc2.data();
        value.kc2_field_len = kKc2.size();
        value.kc3_field = kKc3.data();
        value.kc3_field_len = kKc3.size();
        value.cubic_axis1[0] = 1.0;
        value.cubic_axis2[1] = 0.8;
        value.cubic_axis2[2] = 0.6;
    } else if (anisotropy == AnisotropyMode::uniform_cubic) {
        value.has_cubic_anisotropy = 1;
        value.cubic_kc1 = 1.2e4;
        value.cubic_kc2 = -0.7e4;
        value.cubic_kc3 = 0.4e4;
        value.cubic_axis1[0] = 1.0;
        value.cubic_axis2[1] = 0.8;
        value.cubic_axis2[2] = 0.6;
    }
    return value;
}

bool run_contract(MsMode ms_mode, AnisotropyMode anisotropy)
{
    // Keep plan storage alive throughout backend construction and field preparation.
    const auto cpu_plan = make_plan(false, ms_mode, anisotropy);
    std::unique_ptr<fullmag_fem_backend, decltype(&fullmag_fem_backend_destroy)> cpu_backend(
        fullmag_fem_backend_create(&cpu_plan), fullmag_fem_backend_destroy);
    check(cpu_backend != nullptr, fullmag_fem_backend_last_error(nullptr));
    const auto gpu_plan = make_plan(true, ms_mode, anisotropy);
    std::unique_ptr<fullmag_fem_backend, decltype(&fullmag_fem_backend_destroy)> gpu_backend(
        fullmag_fem_backend_create(&gpu_plan), fullmag_fem_backend_destroy);
    check(gpu_backend != nullptr, fullmag_fem_backend_last_error(nullptr));

    auto &cpu_context = cpu_backend->context;
    auto &gpu_context = gpu_backend->context;
    if (anisotropy == AnisotropyMode::uniform_uniaxial) {
        check(cpu_context.material_fields.Ku_field.empty() && gpu_context.material_fields.Ku_field.empty(),
              "uniform Ku1 regression must bind the scalar plan value without a nodal Ku field");
        check(cpu_context.anisotropy.uniaxial_Ku == kUniformKu1 &&
                  gpu_context.anisotropy.uniaxial_Ku == kUniformKu1,
              "uniform Ku1 regression did not preserve the scalar anisotropy coefficient");
    } else if (anisotropy == AnisotropyMode::nodal_uniform_uniaxial) {
        check(cpu_context.material_fields.Ku_field.size() == kNodes &&
                  gpu_context.material_fields.Ku_field.size() == kNodes,
              "nodal Ku1 regression must retain all four nodal coefficients");
        check(std::all_of(cpu_context.material_fields.Ku_field.begin(), cpu_context.material_fields.Ku_field.end(),
                          [](double value) { return value == kUniformKu1; }) &&
                  std::all_of(gpu_context.material_fields.Ku_field.begin(), gpu_context.material_fields.Ku_field.end(),
                              [](double value) { return value == kUniformKu1; }),
              "nodal Ku1 regression values differ from the uniform scalar coefficient");
    }

    fullmag::fem::nonlinear::FemOrbitField cpu_field(cpu_context);
    std::string error;
    if (!cpu_field.prepare(error)) check(false, error.c_str());

    fullmag::fem::nonlinear::gpu::Workspace workspace(gpu_context.mfem_context.selected_device_index);
    fullmag::fem::nonlinear::gpu::OrbitField gpu_field(gpu_context, workspace);
    error.clear();
    if (!gpu_field.prepare(error)) check(false, error.c_str());
    check(gpu_field.spin_count() == kSpins, "P1 magnetic-node compaction changed tetrahedron ordering");
    check(gpu_field.magnetic_nodes().size() == kSpins && gpu_field.orbit_nodes().size() == kSpins,
          "P1 node getters do not match the magnetic mesh");
    check(gpu_field.spin_weights_j_s().size() == kSpins && gpu_field.reference_m_xyz().size() == kStride,
          "P1 host metadata getters have incorrect extents");

    std::vector<double> m(kPhases * kStride);
    std::vector<double> dm(kPhases * kDirections * kStride);
    for (std::size_t phase = 0u; phase < kPhases; ++phase) {
        const double theta = 2.0 * kPi * static_cast<double>(phase) / kPhases;
        for (std::size_t spin = 0u; spin < kSpins; ++spin) {
            const double angle = theta + 0.035 * static_cast<double>(spin);
            const double cone = 0.42 + 0.012 * static_cast<double>(spin);
            double *v = m.data() + phase * kStride + 3u * spin;
            v[0] = std::sin(cone) * std::cos(angle);
            v[1] = std::sin(cone) * std::sin(angle);
            v[2] = std::cos(cone);
            for (std::size_t direction = 0u; direction < kDirections; ++direction) {
                double *dv = dm.data() + (phase * kDirections + direction) * kStride + 3u * spin;
                dv[0] = 0.09 * (1.0 + 0.2 * spin) * std::cos(angle + direction);
                dv[1] = -0.07 * (1.0 + 0.1 * spin) * std::sin(angle - 0.2 * direction);
                dv[2] = 0.05 * (static_cast<double>(spin) - 1.5 + direction);
            }
        }
    }

    using fullmag::fem::nonlinear::gpu::Buffer;
    Buffer<double> d_m(workspace, m.size());
    Buffer<double> d_dm(workspace, dm.size());
    Buffer<double> d_h(workspace, m.size());
    Buffer<double> d_dh(workspace, dm.size());
    d_m.upload(m.data(), m.size());
    d_dm.upload(dm.data(), dm.size());
    gpu_field.evaluate_batch(d_m.data(), kPhases, d_h.data(), nullptr, 0.0);
    gpu_field.evaluate_jvp_batch(d_m.data(), d_dm.data(), kPhases, kDirections,
                                 d_dh.data(), nullptr, 0.0);
    std::vector<double> h_gpu(m.size());
    std::vector<double> dh_gpu(dm.size());
    d_h.download(h_gpu.data(), h_gpu.size());
    d_dh.download(dh_gpu.data(), dh_gpu.size());

    std::vector<double> input(kStride), h_cpu;
    double max_h_error = 0.0;
    double max_h_scale = 0.0;
    for (std::size_t phase = 0u; phase < kPhases; ++phase) {
        std::copy_n(m.data() + phase * kStride, kStride, input.data());
        check(cpu_field.evaluate(input, h_cpu, error), error.c_str());
        for (std::size_t i = 0u; i < kStride; ++i) {
            const double actual = h_gpu[phase * kStride + i];
            max_h_error = std::max(max_h_error, std::abs(actual - h_cpu[i]));
            max_h_scale = std::max(max_h_scale, std::abs(h_cpu[i]));
        }
    }
    check(max_h_error <= 2.0e-10 * std::max(1.0, max_h_scale),
          "device batch H differs from the CPU P1 field oracle");

    constexpr double epsilon = 2.0e-6;
    double max_jvp_error = 0.0;
    double max_jvp_scale = 0.0;
    std::vector<double> plus(kStride), minus(kStride), h_plus, h_minus;
    for (std::size_t phase = 0u; phase < kPhases; ++phase) {
        for (std::size_t direction = 0u; direction < kDirections; ++direction) {
            const double *base = m.data() + phase * kStride;
            const double *delta = dm.data() + (phase * kDirections + direction) * kStride;
            for (std::size_t i = 0u; i < kStride; ++i) {
                plus[i] = base[i] + epsilon * delta[i];
                minus[i] = base[i] - epsilon * delta[i];
            }
            check(cpu_field.evaluate(plus, h_plus, error), error.c_str());
            check(cpu_field.evaluate(minus, h_minus, error), error.c_str());
            for (std::size_t i = 0u; i < kStride; ++i) {
                const double expected = (h_plus[i] - h_minus[i]) / (2.0 * epsilon);
                const double actual = dh_gpu[(phase * kDirections + direction) * kStride + i];
                max_jvp_error = std::max(max_jvp_error, std::abs(actual - expected));
                max_jvp_scale = std::max(max_jvp_scale, std::abs(expected));
            }
        }
    }
    check(max_jvp_error <= 2.0e-7 * std::max(1.0, max_jvp_scale),
          "device H JVP, including local anisotropy away from the equator, differs from centered CPU field differences");

    auto moved_field = std::move(gpu_field);
    bool moved_from_workspace_rejected = false;
    try {
        (void)gpu_field.workspace();
    } catch (const std::runtime_error &) {
        moved_from_workspace_rejected = true;
    }
    check(moved_from_workspace_rejected,
          "workspace() must reject access through a moved-from OrbitField");
    check(moved_field.spin_count() == kSpins,
          "moving OrbitField must preserve its prepared device binding");

    const auto receipt = workspace.finish();
    check(receipt.kernel_count >= 2u, "field and JVP CUDA kernels were not counted");
    check(receipt.h2d_bytes >= (m.size() + dm.size()) * sizeof(double),
          "field probe uploads were not counted as setup/explicit transfers");
    return true;
}

struct PeriodicPoissonPlan {
    std::array<double, 15> nodes{};
    std::array<uint32_t, 2> seam{1u, 2u};
    std::array<uint32_t, 2> cell_types{FULLMAG_FEM_CELL_TET4, FULLMAG_FEM_CELL_TET4};
    std::array<uint32_t, 3> cell_offsets{0u, 4u, 8u};
    std::array<uint32_t, 8> elements{0u, 1u, 2u, 3u, 1u, 2u, 3u, 4u};
    std::array<uint64_t, 2> cell_ordinals{0u, 1u};
    std::array<uint32_t, 2> cell_markers{1u, 0u};
    std::array<uint32_t, 6> facet_types{};
    std::array<uint32_t, 6> facet_roles{};
    std::array<uint32_t, 7> facet_offsets{0u, 3u, 6u, 9u, 12u, 15u, 18u};
    std::array<uint32_t, 18> facet_nodes{
        0u, 2u, 1u, 0u, 1u, 3u, 0u, 3u, 2u,
        1u, 2u, 4u, 1u, 4u, 3u, 2u, 3u, 4u};
    std::array<uint64_t, 6> facet_ordinals{0u, 1u, 2u, 3u, 4u, 5u};
    std::array<uint32_t, 6> facet_markers{1u, 1u, 1u, 2u, 2u, 2u};
    std::array<double, 15> initial{};
    fullmag_fem_plan_desc plan{};

    explicit PeriodicPoissonPlan(bool gpu, bool periodic = true)
    {
        std::copy(fullmag::fem::test::tetrahedron::kNodes.begin(),
                  fullmag::fem::test::tetrahedron::kNodes.end(), nodes.begin());
        std::fill(nodes.begin() + kStride, nodes.end(), fullmag::fem::test::tetrahedron::kEdge);
        facet_types.fill(FULLMAG_FEM_FACET_TRI3);
        facet_roles.fill(FULLMAG_FEM_FACET_ROLE_EXTERIOR);
        for (std::size_t node = 0; node < kNodes; ++node) initial[3u * node + 2u] = 1.0;
        plan = fullmag::fem::test::tetrahedron::zeeman_tetrahedron(kInitial);
        auto &mesh = plan.mesh;
        mesh.nodes_xyz = nodes.data();
        mesh.nodes_xyz_len = nodes.size();
        mesh.cell_types = cell_types.data();
        mesh.cell_types_len = cell_types.size();
        mesh.cell_offsets = cell_offsets.data();
        mesh.cell_offsets_len = cell_offsets.size();
        mesh.cell_nodes = elements.data();
        mesh.cell_nodes_len = elements.size();
        mesh.cell_global_ordinals = cell_ordinals.data();
        mesh.cell_global_ordinals_len = cell_ordinals.size();
        mesh.cell_markers = cell_markers.data();
        mesh.cell_markers_len = cell_markers.size();
        mesh.facet_types = facet_types.data();
        mesh.facet_types_len = facet_types.size();
        mesh.facet_roles = facet_roles.data();
        mesh.facet_roles_len = facet_roles.size();
        mesh.facet_offsets = facet_offsets.data();
        mesh.facet_offsets_len = facet_offsets.size();
        mesh.facet_nodes = facet_nodes.data();
        mesh.facet_nodes_len = facet_nodes.size();
        mesh.facet_global_ordinals = facet_ordinals.data();
        mesh.facet_global_ordinals_len = facet_ordinals.size();
        mesh.facet_markers = facet_markers.data();
        mesh.facet_markers_len = facet_markers.size();
        mesh.periodic_node_pairs = periodic ? seam.data() : nullptr;
        mesh.periodic_node_pairs_len = periodic ? seam.size() : 0u;
        plan.material.saturation_magnetisation = 6.0e5;
        plan.material.exchange_stiffness = 1.3e-11;
        plan.material.damping = 0.025;
        plan.material.gyromagnetic_ratio = 2.211e5;
        plan.enable_exchange = 1;
        plan.enable_demag = 1;
        plan.use_consistent_mass = 1;
        plan.air_box_factor = 1.0;
        plan.demag_realization = FULLMAG_FEM_DEMAG_AIRBOX_DIRICHLET;
        plan.poisson_boundary_marker = 2;
        plan.demag_solver.solver = FULLMAG_FEM_LINEAR_SOLVER_CG;
        plan.demag_solver.preconditioner = FULLMAG_FEM_PRECONDITIONER_AMG;
        plan.demag_solver.relative_tolerance = 1e-12;
        plan.demag_solver.max_iterations = 1000;
        plan.has_uniaxial_anisotropy = 0;
        plan.has_external_field = 1;
        plan.external_field_am[2] = 1.3e5;
        plan.initial_magnetization_xyz = initial.data();
        plan.initial_magnetization_len = initial.size();
        plan.gpu_device_index = gpu ? 0 : -1;
        plan.mfem_device_string = gpu ? "cuda" : "cpu";
    }
};

void run_periodic_poisson_contract(bool dg0_ms)
{
    using Backend = std::unique_ptr<fullmag_fem_backend, decltype(&fullmag_fem_backend_destroy)>;
    using fullmag::fem::nonlinear::gpu::Buffer;
    constexpr double edge = fullmag::fem::test::tetrahedron::kEdge;
    const std::array<std::array<double, 3>, 5> q_values{{
        {0.0, 0.0, 0.0},
        {-100.0 / std::sqrt(2.0), 100.0 / std::sqrt(2.0), 0.0},
        {100.0 / std::sqrt(2.0), -100.0 / std::sqrt(2.0), 0.0},
        {-0.5 * 0.74 / edge, 0.5 * 0.74 / edge, 0.0},
        {0.5 * 0.74 / edge, -0.5 * 0.74 / edge, 0.0},
    }};
    const std::array<double, 9> base{
        0.22, -0.11, 0.968,
        -0.13, 0.19, 0.973,
        0.08, 0.17, 0.982};
    const std::array<fullmag::fem::nonlinear::gpu::Complex64, 9> delta{{
        {0.3, -0.2}, {0.0, 0.5}, {-0.1, 0.25},
        {-0.2, 0.35}, {0.6, -0.1}, {0.0, -0.4},
        {0.4, 0.15}, {-0.3, -0.25}, {0.2, 0.0}}};
    constexpr double phase = 0.37;
    for (std::size_t sector = 0; sector < q_values.size(); ++sector) {
        PeriodicPoissonPlan cpu_storage(false), gpu_storage(true);
        // Keep the CPU reference scalar. The magnetic DG0 element describes
        // the same material; neither the air cell nor the unused GPU scalar
        // determines Ms on the periodic cell.
        const std::array<double, 2> element_ms{6.0e5, 0.0};
        if (dg0_ms) {
            cpu_storage.plan.use_consistent_mass = 0;
            gpu_storage.plan.use_consistent_mass = 0;
            gpu_storage.plan.material.saturation_magnetisation = 8.0e5;
            gpu_storage.plan.ms_element_field = element_ms.data();
            gpu_storage.plan.ms_element_field_len = element_ms.size();
        }
        Backend cpu_backend(fullmag_fem_backend_create(&cpu_storage.plan), fullmag_fem_backend_destroy);
        Backend gpu_backend(fullmag_fem_backend_create(&gpu_storage.plan), fullmag_fem_backend_destroy);
        check(cpu_backend != nullptr, fullmag_fem_backend_last_error(nullptr));
        check(gpu_backend != nullptr, fullmag_fem_backend_last_error(nullptr));
        fullmag::fem::nonlinear::FemOrbitField cpu_field(cpu_backend->context);
        std::string error;
        if (!cpu_field.prepare_driven(error)) check(false, error.c_str());
        auto &context = gpu_backend->context;
        fullmag::fem::nonlinear::gpu::Workspace workspace(context.mfem_context.selected_device_index);
        fullmag::fem::nonlinear::gpu::OrbitField gpu_field(context, workspace);
        if (!gpu_field.prepare_driven(error)) check(false, error.c_str());
        check(cpu_field.orbit_nodes() == std::vector<std::size_t>({0u, 1u, 3u}),
              "periodic P2 fixture must have three independent magnetic representatives");
        check(gpu_field.orbit_nodes() == cpu_field.orbit_nodes() && gpu_field.spin_count() == 3u,
              "GPU periodic compaction differs from the CPU representative ordering");
        const auto &q = q_values[sector];
        if (!cpu_field.prepare_periodic_cell_bloch(q.data(), error)) check(false, error.c_str());
        if (!gpu_field.prepare_periodic_cell_bloch(q.data(), error)) check(false, error.c_str());
        check(gpu_field.periodic_cell_q_matches(q.data()), "prepared signed Q must match exactly");
        const bool gamma = q[0] == 0.0 && q[1] == 0.0 && q[2] == 0.0;
        check(gpu_field.uses_periodic_bloch_demag() == !gamma,
              "periodic Bloch demag certificate must exclude Gamma and follow nonzero signed Q");
        auto opposite = q;
        for (double &x : opposite) x = -x;
        if (!gamma) {
            check(!gpu_field.periodic_cell_q_matches(opposite.data()),
                  "signed Q matcher must reject the opposite prepared sector");
        }
        auto invalid_q = q;
        invalid_q[2] += 1.0;
        check(!gpu_field.prepare_periodic_cell_bloch(invalid_q.data(), error) &&
                  !gpu_field.uses_periodic_bloch_demag() &&
                  !gpu_field.periodic_cell_q_matches(q.data()),
              "failed Bloch preflight must clear its prepared-Q certificate");
        if (!gpu_field.prepare_periodic_cell_bloch(q.data(), error)) check(false, error.c_str());
        check(gpu_field.periodic_cell_q_matches(q.data()),
              "Bloch preparation must succeed again after a rejected transverse Q");

        Buffer<double> d_base(workspace, base.size());
        Buffer<double> d_h(workspace, base.size());
        Buffer<fullmag::fem::nonlinear::gpu::Complex64> d_delta(workspace, delta.size());
        Buffer<fullmag::fem::nonlinear::gpu::Complex64> d_dh(workspace, delta.size());
        d_base.upload(base.data(), base.size());
        d_delta.upload(delta.data(), delta.size());
        gpu_field.evaluate_batch(d_base.data(), 1u, d_h.data(), nullptr, 0.0);
        std::vector<double> h_gpu(base.size());
        d_h.download(h_gpu.data(), h_gpu.size());
        std::vector<double> base_vector(base.begin(), base.end()), h_cpu;
        if (!cpu_field.evaluate(base_vector, h_cpu, error)) check(false, error.c_str());
        double h_scale = 0.0, h_error = 0.0;
        for (std::size_t i = 0; i < base.size(); ++i) {
            h_scale = std::max(h_scale, std::abs(h_cpu[i]));
            h_error = std::max(h_error, std::abs(h_gpu[i] - h_cpu[i]));
        }
        check(h_error <= 3.0e-7 * std::max(1.0, h_scale),
              "GPU periodic Gamma field differs from the CPU P1/P2 airbox field");

        gpu_field.evaluate_periodic_cell_bloch_jvp_batch(
            d_base.data(), d_delta.data(), 1u, 1u, d_dh.data());
        std::array<std::complex<double>, 9> cpu_delta{}, cpu_dh{};
        for (std::size_t i = 0; i < delta.size(); ++i)
            cpu_delta[i] = {delta[i].real, delta[i].imag};
        if (!cpu_field.evaluate_periodic_cell_bloch(q.data(), 1u, &phase,
                base.data(), cpu_delta.data(), cpu_dh.data(), error)) check(false, error.c_str());
        std::array<fullmag::fem::nonlinear::gpu::Complex64, 9> h_gpu_complex{};
        d_dh.download(h_gpu_complex.data(), h_gpu_complex.size());
        double jvp_scale = 0.0, jvp_error = 0.0;
        for (std::size_t i = 0; i < delta.size(); ++i) {
            const std::complex<double> actual{h_gpu_complex[i].real, h_gpu_complex[i].imag};
            jvp_scale = std::max(jvp_scale, std::abs(cpu_dh[i]));
            jvp_error = std::max(jvp_error, std::abs(actual - cpu_dh[i]));
        }
        check(jvp_error <= 4.0e-7 * std::max(1.0, jvp_scale),
              "GPU signed-Q M_Q/K_Q and P2 Poisson JVP differs from the CPU operator");
        const std::uint64_t expected_rhs = gamma ? 3u : 2u;
        const std::uint32_t expected_mask = gamma
            ? FULLMAG_FEM_GPU_POISSON_DGETRF_GETRS
            : (FULLMAG_FEM_GPU_POISSON_DGETRF_GETRS | FULLMAG_FEM_GPU_POISSON_ZGETRF_GETRS);
        check(gpu_field.poisson_rhs_count() == expected_rhs,
              "GPU accepted-Poisson RHS count must include base and all real/complex JVP columns");
        check(gpu_field.poisson_solver_mask() == expected_mask,
              "GPU Poisson solver mask must identify the real Gamma and signed-Q direct solves");
        check(gpu_field.poisson_max_relative_residual() <= FULLMAG_FEM_GPU_POISSON_RESIDUAL_TOLERANCE,
              "GPU P2 Poisson RHS residual exceeded the public tolerance");
        const auto receipt = workspace.finish();
        check(receipt.linear_solve_count >= expected_rhs,
              "GPU receipt must count every accepted P2 Poisson RHS");
    }
}

void negate_consistent_exchange_mass(fullmag::fem::Context &context)
{
    auto *form = context.exchange.mfem.mass_form;
    check(form != nullptr && form->SpMat().Finalized(),
          "consistent-mass negative fixture requires the assembled P1 mass form");
    auto &matrix = form->SpMat();
    const int *row_offsets = matrix.GetI();
    auto *values = const_cast<double *>(matrix.GetData());
    check(row_offsets != nullptr && values != nullptr,
          "consistent-mass negative fixture requires finalized CSR storage");
    const int entries = row_offsets[matrix.Height()];
    check(entries > 0, "consistent-mass negative fixture requires nonempty matrix entries");
    for (int entry = 0; entry < entries; ++entry) values[entry] = -values[entry];
}

void run_periodic_consistent_mass_without_demag_contract()
{
    using Backend = std::unique_ptr<fullmag_fem_backend, decltype(&fullmag_fem_backend_destroy)>;
    using fullmag::fem::nonlinear::gpu::Buffer;
    constexpr double edge = fullmag::fem::test::tetrahedron::kEdge;
    const std::array<double, 3> q{-0.5 * 0.74 / edge, 0.5 * 0.74 / edge, 0.0};
    const std::array<double, 9> base{
        0.22, -0.11, 0.968,
        -0.13, 0.19, 0.973,
        0.08, 0.17, 0.982};
    const std::array<fullmag::fem::nonlinear::gpu::Complex64, 9> delta{{
        {0.3, -0.2}, {0.0, 0.5}, {-0.1, 0.25},
        {-0.2, 0.35}, {0.6, -0.1}, {0.0, -0.4},
        {0.4, 0.15}, {-0.3, -0.25}, {0.2, 0.0}}};
    constexpr double phase = 0.37;
    PeriodicPoissonPlan cpu_storage(false), gpu_storage(true);
    cpu_storage.plan.enable_demag = 0;
    gpu_storage.plan.enable_demag = 0;
    Backend cpu_backend(fullmag_fem_backend_create(&cpu_storage.plan), fullmag_fem_backend_destroy);
    Backend gpu_backend(fullmag_fem_backend_create(&gpu_storage.plan), fullmag_fem_backend_destroy);
    check(cpu_backend != nullptr, fullmag_fem_backend_last_error(nullptr));
    check(gpu_backend != nullptr, fullmag_fem_backend_last_error(nullptr));
    fullmag::fem::nonlinear::FemOrbitField cpu_field(cpu_backend->context);
    std::string error;
    if (!cpu_field.prepare_driven(error)) check(false, error.c_str());
    auto &context = gpu_backend->context;
    fullmag::fem::nonlinear::gpu::Workspace workspace(context.mfem_context.selected_device_index);
    fullmag::fem::nonlinear::gpu::OrbitField gpu_field(context, workspace);
    if (!gpu_field.prepare_driven(error)) check(false, error.c_str());
    if (!cpu_field.prepare_periodic_cell_bloch(q.data(), error)) check(false, error.c_str());
    if (!gpu_field.prepare_periodic_cell_bloch(q.data(), error)) check(false, error.c_str());

    Buffer<double> d_base(workspace, base.size()), d_h(workspace, base.size());
    Buffer<fullmag::fem::nonlinear::gpu::Complex64> d_delta(workspace, delta.size());
    Buffer<fullmag::fem::nonlinear::gpu::Complex64> d_dh(workspace, delta.size());
    d_base.upload(base.data(), base.size());
    d_delta.upload(delta.data(), delta.size());
    gpu_field.evaluate_batch(d_base.data(), 1u, d_h.data(), nullptr, 0.0);
    std::vector<double> h_gpu(base.size()), h_cpu;
    d_h.download(h_gpu.data(), h_gpu.size());
    const std::vector<double> base_vector(base.begin(), base.end());
    if (!cpu_field.evaluate(base_vector, h_cpu, error)) check(false, error.c_str());
    double h_error = 0.0, h_scale = 0.0;
    for (std::size_t i = 0; i < base.size(); ++i) {
        h_error = std::max(h_error, std::abs(h_gpu[i] - h_cpu[i]));
        h_scale = std::max(h_scale, std::abs(h_cpu[i]));
    }
    check(h_error <= 3.0e-7 * std::max(1.0, h_scale),
          "P1 consistent-mass periodic exchange without demag differs from the CPU field");

    gpu_field.evaluate_periodic_cell_bloch_jvp_batch(
        d_base.data(), d_delta.data(), 1u, 1u, d_dh.data());
    std::array<std::complex<double>, 9> cpu_delta{}, cpu_dh{};
    for (std::size_t i = 0; i < delta.size(); ++i)
        cpu_delta[i] = {delta[i].real, delta[i].imag};
    if (!cpu_field.evaluate_periodic_cell_bloch(q.data(), 1u, &phase,
            base.data(), cpu_delta.data(), cpu_dh.data(), error)) check(false, error.c_str());
    std::array<fullmag::fem::nonlinear::gpu::Complex64, 9> gpu_dh{};
    d_dh.download(gpu_dh.data(), gpu_dh.size());
    double jvp_error = 0.0, jvp_scale = 0.0;
    for (std::size_t i = 0; i < delta.size(); ++i) {
        const std::complex<double> actual{gpu_dh[i].real, gpu_dh[i].imag};
        jvp_error = std::max(jvp_error, std::abs(actual - cpu_dh[i]));
        jvp_scale = std::max(jvp_scale, std::abs(cpu_dh[i]));
    }
    check(jvp_error <= 4.0e-7 * std::max(1.0, jvp_scale),
          "P1 consistent-mass signed-Q exchange JVP without demag differs from CPU");
    check(!gpu_field.uses_periodic_bloch_demag() && gpu_field.poisson_rhs_count() == 0u &&
              gpu_field.poisson_solver_mask() == 0u &&
              workspace.stats().linear_solve_count == 2u * gpu_field.spin_count(),
          "no-demag consistent mass must count D/Z exchange solves outside Poisson telemetry");
    const auto receipt = workspace.finish();
    check(receipt.linear_solve_count == 2u * gpu_field.spin_count(),
          "no-demag receipt must include both real and complex consistent-mass solves");
}

void run_consistent_mass_positive_definite_rejection_contract()
{
    using Backend = std::unique_ptr<fullmag_fem_backend, decltype(&fullmag_fem_backend_destroy)>;
    constexpr double edge = fullmag::fem::test::tetrahedron::kEdge;
    const std::array<double, 3> q{-0.5 * 0.74 / edge, 0.5 * 0.74 / edge, 0.0};

    {
        PeriodicPoissonPlan storage(true);
        storage.plan.enable_demag = 0;
        Backend backend(fullmag_fem_backend_create(&storage.plan), fullmag_fem_backend_destroy);
        check(backend != nullptr, fullmag_fem_backend_last_error(nullptr));
        auto &context = backend->context;
        fullmag::fem::nonlinear::gpu::Workspace workspace(context.mfem_context.selected_device_index);
        fullmag::fem::nonlinear::gpu::OrbitField field(context, workspace);
        negate_consistent_exchange_mass(context);
        std::string error;
        const bool prepared = field.prepare_driven(error);
        check(!prepared && error.find("not positive definite") != std::string::npos,
              "GPU Dpotrf must reject an indefinite Gamma consistent-mass matrix");
    }
    {
        PeriodicPoissonPlan storage(true);
        storage.plan.enable_demag = 0;
        Backend backend(fullmag_fem_backend_create(&storage.plan), fullmag_fem_backend_destroy);
        check(backend != nullptr, fullmag_fem_backend_last_error(nullptr));
        auto &context = backend->context;
        fullmag::fem::nonlinear::gpu::Workspace workspace(context.mfem_context.selected_device_index);
        fullmag::fem::nonlinear::gpu::OrbitField field(context, workspace);
        std::string error;
        if (!field.prepare_driven(error)) check(false, error.c_str());
        negate_consistent_exchange_mass(context);
        const bool prepared = field.prepare_periodic_cell_bloch(q.data(), error);
        check(!prepared && error.find("not positive definite") != std::string::npos,
              "GPU Zpotrf must reject an indefinite signed-Q consistent-mass matrix");
    }
}

void run_scalar_potential_tie_rejection_contract(bool periodic)
{
    using Backend = std::unique_ptr<fullmag_fem_backend, decltype(&fullmag_fem_backend_destroy)>;
    PeriodicPoissonPlan storage(true, periodic);
    if (!periodic) storage.plan.use_consistent_mass = 0;
    Backend backend(fullmag_fem_backend_create(&storage.plan), fullmag_fem_backend_destroy);
    check(backend != nullptr, fullmag_fem_backend_last_error(nullptr));
    auto &context = backend->context;
    context.mesh.scalar_potential_tie_pairs = {0u, 1u};
    fullmag::fem::nonlinear::gpu::Workspace workspace(context.mfem_context.selected_device_index);
    fullmag::fem::nonlinear::gpu::OrbitField field(context, workspace);
    std::string error;
    const bool prepared = field.prepare_driven(error);
    const std::string expected_branch = periodic ? "periodic GPU P2 demag" : "finite GPU P2 demag";
    check(!prepared && error.find(expected_branch) != std::string::npos &&
              error.find("scalar-potential tie") != std::string::npos,
          "GPU finite and periodic P2 demag must identify and reject unsupported scalar-potential ties");
    if (periodic) {
        check(!field.uses_periodic_bloch_demag(),
              "failed tied-potential preflight must not expose a Bloch demag certificate");
    }
}

} // namespace

int main()
{
    try {
        if (!run_contract(MsMode::uniform, AnisotropyMode::none)) return 1;
        if (!run_contract(MsMode::nodal, AnisotropyMode::none)) return 1;
        if (!run_contract(MsMode::elementwise, AnisotropyMode::none)) return 1;
        if (!run_contract(MsMode::nodal, AnisotropyMode::uniaxial)) return 1;
        if (!run_contract(MsMode::nodal, AnisotropyMode::cubic)) return 1;
        if (!run_contract(MsMode::nodal, AnisotropyMode::combined)) return 1;
        if (!run_contract(MsMode::uniform, AnisotropyMode::uniform_uniaxial)) return 1;
        if (!run_contract(MsMode::uniform, AnisotropyMode::nodal_uniform_uniaxial)) return 1;
        if (!run_contract(MsMode::uniform, AnisotropyMode::uniform_cubic)) return 1;
        run_periodic_poisson_contract(false);
        run_periodic_poisson_contract(true);
        run_periodic_consistent_mass_without_demag_contract();
        run_consistent_mass_positive_definite_rejection_contract();
        run_scalar_potential_tie_rejection_contract(false);
        run_scalar_potential_tie_rejection_contract(true);
        return 0;
    } catch (const std::exception &exception) {
        std::fprintf(stderr, "gpu_orbit_field_contract: %s\n", exception.what());
        return 2;
    }
}
