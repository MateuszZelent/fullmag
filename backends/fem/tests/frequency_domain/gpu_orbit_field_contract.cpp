#include "backend_handle.hpp"
#include "context.hpp"
#include "cpu/frequency_domain/nonlinear/fem_orbit_field.hpp"
#include "gpu/cuda/frequency_domain/nonlinear/workspace.cuh"
#include "gpu/frequency_domain/nonlinear/orbit_field.hpp"
#include "nonlinear_tetrahedron.hpp"

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdio>
#include <initializer_list>
#include <cstdlib>
#include <memory>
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
enum class AnisotropyMode { none, uniaxial, cubic, combined };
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

    fullmag::fem::nonlinear::FemOrbitField cpu_field(cpu_backend->context);
    std::string error;
    if (!cpu_field.prepare(error)) check(false, error.c_str());

    auto &gpu_context = gpu_backend->context;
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
        return 0;
    } catch (const std::exception &exception) {
        std::fprintf(stderr, "gpu_orbit_field_contract: %s\n", exception.what());
        return 2;
    }
}
