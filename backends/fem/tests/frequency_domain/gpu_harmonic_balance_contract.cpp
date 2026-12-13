#include "backend_handle.hpp"
#include "fullmag_fem_nonlinear_gpu.h"
#include "gpu/cuda/frequency_domain/nonlinear/workspace.cuh"
#include "gpu/frequency_domain/nonlinear/harmonic_balance.hpp"
#include "gpu/frequency_domain/nonlinear/orbit_field.hpp"
#include "nonlinear_tetrahedron.hpp"

#include <algorithm>
#include <array>
#include <cmath>
#include <memory>
#include <string>
#include <vector>

bool verify_gpu_hbm_linearization(fullmag::fem::nonlinear::gpu::OrbitField &field,
                                  const fullmag::fem::fd::ConservativeOrbitProblem &problem);

namespace {
using namespace fullmag::fem::test::tetrahedron;
namespace gpu = fullmag::fem::nonlinear::gpu;

void solve(double cone, double origin, double ratio, bool perturb_seed, bool change_action,
           unsigned harmonics = 2) {
    constexpr double mu0 = 4.e-7 * pi;
    const int phases = harmonics > 2 ? 257 : 24;
    std::array<double, kFieldLength> reference{};
    for (std::size_t node = 0; node < kNodeCount; ++node) reference[3*node+2] = 1.0;
    auto plan = zeeman_tetrahedron(reference);
    plan.enable_exchange = 1;
    plan.precession_enabled = plan.has_precession_enabled = 1;
    plan.gpu_device_index = 0;
    plan.mfem_device_string = "cuda";
    const auto &material = plan.material;
    const double ms = material.saturation_magnetisation;
    const double gamma = material.gyromagnetic_ratio;
    plan.external_field_am[2] = 8.0 * material.exchange_stiffness / (mu0*ms*kEdge*kEdge*ratio);
    const double expected = gamma * plan.external_field_am[2];
    const double target_angle = change_action ? 1.04 : cone;
    const double action = mu0 * ms * (kEdge*kEdge*kEdge/6.0) * (2.0 * std::pow(std::sin(0.5 * target_angle), 2)) / gamma;
    std::unique_ptr<fullmag_fem_backend, decltype(&fullmag_fem_backend_destroy)> backend(
        fullmag_fem_backend_create(&plan), fullmag_fem_backend_destroy);
    check(backend != nullptr, fullmag_fem_backend_last_error(nullptr));
    std::vector<double> seed(phases*kFieldLength);
    for (int p = 0; p < phases; ++p) {
        const double theta = 2.0*pi*p/phases + origin;
        for (std::size_t j = 0; j < kNodeCount; ++j) {
            const double angle = cone + (perturb_seed ? 0.007*std::cos(theta+j) : 0.0);
            auto *m = seed.data() + p*kFieldLength + 3*j;
            m[0] = std::sin(angle) * std::cos(theta);
            m[1] = std::sin(angle) * std::sin(theta);
            m[2] = std::cos(angle);
        }
    }
    fullmag_fem_conservative_orbit_request_v1 request{};
    request.abi_version = FULLMAG_FEM_CONSERVATIVE_ORBIT_ABI_V1;
    request.struct_size = sizeof(request);
    request.harmonics = harmonics;
    request.seed_phase_count = phases;
    request.reference_m_xyz = reference.data();
    request.reference_len = reference.size();
    request.seed_m_xyz = seed.data();
    request.seed_len = seed.size();
    request.frequency_seed_rad_s = 0.98 * expected;
    request.action_target_j_s = change_action || perturb_seed ? action : 0.0;
    request.llg_residual_rtol = 1.e-8;
    if (perturb_seed) {
        gpu::Workspace ws(0);
        gpu::OrbitField field(backend->context, ws);
        std::string error;
        if (!field.prepare(error)) check(false, error.c_str());
        fullmag::fem::fd::ConservativeOrbitProblem problem{};
        problem.harmonics = request.harmonics;
        problem.spin_count = kNodeCount;
        problem.seed_phase_count = phases;
        problem.seed_m_aos = seed.data();
        problem.reference_m_aos = reference.data();
        problem.spin_action_j_s = field.spin_weights_j_s().data();
        problem.frequency_seed_rad_s = request.frequency_seed_rad_s;
        problem.target_action_j_s = request.action_target_j_s;
        problem.gamma0_m_per_a_s = gamma;
        check(verify_gpu_hbm_linearization(field, problem), "GPU HBM Jacobian fails the directional derivative");
        check(ws.finish().kernel_count > 0, "missing CUDA derivative evaluation");
    }
    std::vector<double> result(seed.size(), -3.0);
    fullmag_fem_conservative_orbit_certificate_v1 cert{};
    fullmag_fem_nonlinear_gpu_receipt_v1 receipt{};
    const auto run = [&] {
        return fullmag_fem_backend_solve_conservative_orbit_gpu_v1(
            backend.get(), &request, result.data(), result.size(), &cert, &receipt);
    };
    const int status = run();
    check(status == FULLMAG_FEM_OK, fullmag_fem_backend_last_error(backend.get()));
    check(receipt.abi_version == FULLMAG_FEM_NONLINEAR_GPU_RECEIPT_ABI_V1 &&
          receipt.struct_size == sizeof(receipt) && receipt.precision == FULLMAG_FEM_PRECISION_DOUBLE &&
          receipt.device_ordinal == 0 && receipt.compute_major > 0 && receipt.kernel_count > 0 &&
          receipt.linear_solve_count > 0 && receipt.fallback_count == 0 &&
          receipt.h2d_bytes && receipt.d2h_bytes && receipt.peak_workspace_bytes &&
          receipt.total_seconds > 0.0 && receipt.linear_solve_seconds > 0.0,
          "invalid or absent GPU HBM execution proof");
    check(std::abs(cert.angular_frequency_rad_s/expected-1.0) < 1.e-8 &&
          std::abs(cert.action_j_s/action-1.0) < 1.e-8 &&
          std::abs(cert.unfolding_parameter) < 1.e-8 &&
          cert.projected_residual <= 1.e-10 && cert.relative_llg_residual <= request.llg_residual_rtol,
          "GPU HBM Larmor certificate disagrees with analytical frequency, action or full defect");
    const double phase0 = std::atan2(result[1], result[0]);
    if (!perturb_seed) {
        check(std::abs(std::remainder(phase0-origin, 2*pi)) < 1.e-8, "HBM phase gauge was not retained");
    }
    for (int p = 0; p < phases; ++p) {
        const double theta = 2.0*pi*p/phases + phase0;
        for (std::size_t j = 0; j < kNodeCount; ++j) {
            const auto *v = result.data() + p*kFieldLength + 3*j;
            check(std::abs(v[0]-std::sin(target_angle)*std::cos(theta)) < 1.e-8 &&
                  std::abs(v[1]-std::sin(target_angle)*std::sin(theta)) < 1.e-8 &&
                  std::abs(v[2]-std::cos(target_angle)) < 1.e-8,
                  "GPU HBM orbit has the wrong phase sign, action or local magnetization");
        }
    }
    std::fprintf(stderr, "GPU HBM angle=%.9g origin=%.9g exchange=%.9g omega=%.12g "
                         "action=%.12g defect=%.8g kernels=%llu solves=%llu\n",
                 target_angle, origin, ratio, cert.angular_frequency_rad_s, cert.action_j_s,
                 cert.relative_llg_residual, static_cast<unsigned long long>(receipt.kernel_count),
                 static_cast<unsigned long long>(receipt.linear_solve_count));
    if (harmonics > 2) {
        const std::size_t rows = 2 * kNodeCount * (2 * harmonics + 1) + 2;
        const auto matrix_bytes = sizeof(double) * rows * rows;
        check(cert.harmonics == harmonics && cert.output_phase_count == static_cast<unsigned>(phases) &&
              cert.phase_samples == 8 * harmonics + 1 &&
              cert.validation_samples == 2 * cert.phase_samples + 1,
              "large HBM solve used a different time grid");
        check(receipt.peak_workspace_bytes >= matrix_bytes &&
              receipt.h2d_bytes + receipt.d2h_bytes < matrix_bytes,
              "HBM workspace or explicit transfers disagree with a device-resident Newton matrix");
        std::fprintf(stderr,
            "GPU HBM scale K=%u rows=%zu phases=%u verification=%u defect=%.12g "
            "peak=%llu upload=%llu download=%llu prepare=%.9g assembly=%.9g "
            "iteration=%.9g solve=%.9g total=%.9g kernels=%llu solves=%llu\n",
            harmonics, rows, cert.phase_samples, cert.validation_samples, cert.relative_llg_residual,
            static_cast<unsigned long long>(receipt.peak_workspace_bytes),
            static_cast<unsigned long long>(receipt.h2d_bytes),
            static_cast<unsigned long long>(receipt.d2h_bytes),
            receipt.preparation_seconds, receipt.assembly_seconds, receipt.iteration_seconds,
            receipt.linear_solve_seconds, receipt.total_seconds,
            static_cast<unsigned long long>(receipt.kernel_count),
            static_cast<unsigned long long>(receipt.linear_solve_count));
    }
    std::array<double, kFieldLength> after{};
    check(fullmag_fem_backend_copy_field_f64(backend.get(), FULLMAG_FEM_OBSERVABLE_M,
          after.data(), after.size()) == FULLMAG_FEM_OK && after == reference,
          "HBM changed the accepted magnetization");
    const auto accepted = result;
    if (perturb_seed) {
        int polls = 0;
        check(fullmag_fem_backend_set_interrupt_poll(backend.get(), [](void *user) -> int {
            return ++*static_cast<int *>(user) == 4;
        }, &polls) == FULLMAG_FEM_OK, "could not install GPU Newton interruption");
        check(run() == FULLMAG_FEM_ERR_INTERRUPTED && polls == 4 &&
              !receipt.kernel_count && result == accepted,
              "an in-flight interrupted GPU Newton step was not discarded");
        check(fullmag_fem_backend_set_interrupt_poll(backend.get(), nullptr, nullptr) == FULLMAG_FEM_OK,
              "could not clear GPU Newton interruption");
    }
    request.phase_samples = 1u << 31u;
    check(run() == FULLMAG_FEM_ERR_INVALID && receipt.kernel_count == 0 && result == accepted,
          "invalid quadrature returned a stale execution receipt or modified the output");
    request.phase_samples = 0;
    check(fullmag_fem_backend_solve_conservative_orbit_v1(
        backend.get(), &request, result.data(), result.size(), &cert) == FULLMAG_FEM_ERR_UNAVAILABLE,
        "CPU entry point admitted a GPU orbit");
    check(fullmag_fem_backend_solve_conservative_orbit_gpu_v1(
        backend.get(), &request, result.data(), result.size(), &cert, nullptr) == FULLMAG_FEM_ERR_INVALID,
        "GPU entry point accepted a missing receipt");
    request.action_target_j_s = 0;
    for (std::size_t i = 1; i < seed.size(); i += 3) seed[i] *= -1.0;
    check(run() == FULLMAG_FEM_ERR_INVALID && !receipt.kernel_count && result == accepted,
          "negative seed action was certified");
}
} // namespace

int main() {
    solve(0.65, 0.0, 7.3, false, false);
    solve(0.65, 0.81, 7.3, true, true);
    solve(0.65, -1.2, 7.3, false, true);
    solve(1.e-9, 0.42, 7.3, false, false);
    solve(0.5 * fullmag::fem::test::tetrahedron::pi, 0.3, 1.1, false, false);
    solve(0.65, 0.71, 50000.1, false, false);
    for (unsigned harmonics : {16u, 32u, 64u}) {
        solve(0.65, -1.2, 7.3, false, true, harmonics);
    }
    return 0;
}
