#include "backend_handle.hpp"
#include "forced_bloch_demag_contract.hpp"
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

bool verify_gpu_driven_linearization(fullmag::fem::nonlinear::gpu::OrbitField &field,
                                     const fullmag::fem::fd::DrivenOrbitProblem &problem,
                                     double scale);

bool verify_gpu_driven_cell_seed(fullmag::fem::nonlinear::gpu::OrbitField &field, double omega);

namespace {
using namespace fullmag::fem::test::tetrahedron;
namespace gpu = fullmag::fem::nonlinear::gpu;

constexpr int phases = 32;
constexpr double alpha = 0.02;
constexpr double relative_drive = 0.01;

struct Trace {
    double sense, origin, omega0;
    unsigned points = 0;
    double worst = 0.0;
};

int observe(void *user, const fullmag_fem_driven_orbit_point_v1 *point,
            const double *samples, uint64_t count) {
    auto &trace = *static_cast<Trace *>(user);
    check(point && point->point_index == trace.points && point->drive_scale == 1.0,
          "RF ramp escaped or branch order changed");
    check(count == phases * kFieldLength && samples && point->angular_frequency_rad_s > 0.0 &&
          point->relative_gilbert_residual <= 1.e-8 && point->projected_residual <= 1.e-10 &&
          point->validation_samples >= 2*point->phase_samples + 1,
          "incomplete driven orbit or certificate");
    const double ratio = trace.omega0 / point->angular_frequency_rad_s;
    for (int p = 0; p < phases; ++p) {
        const double theta = trace.origin + trace.sense * 2.0*pi*p/phases;
        const double hx = relative_drive*std::cos(theta), hy = relative_drive*std::sin(theta);
        for (std::size_t j = 0; j < kNodeCount; ++j) {
            const auto *m = samples + p*kFieldLength + 3*j;
            const double x = m[0], y = m[1], z = m[2], radius = std::hypot(x, y);
            check(radius > 1.e-3 && std::abs(std::hypot(radius, z)-1.0) < 1.e-12,
                  "driven response is absent or leaves the sphere");
            // Independent, Cartesian laboratory-frame test. For a circular
            // pump the exact locked orbit obeys m' = +/- e_z cross m.
            const double vx = -trace.sense*y, vy = trace.sense*x;
            const double error = std::hypot(vx + alpha*z*vy + ratio*(y-z*hy),
                                            vy - alpha*z*vx + ratio*(z*hx-x),
                                            -alpha*(x*vy-y*vx) + ratio*(x*hy-y*hx));
            check(error < 2.e-8 * radius, "wrong RF quadrature, damping sign or phase origin");
            trace.worst = std::max(trace.worst, error / radius);
        }
    }
    return ++trace.points == 6 ? FULLMAG_FEM_DRIVEN_ORBIT_CALLBACK_COMPLETE
                               : FULLMAG_FEM_DRIVEN_ORBIT_CALLBACK_CONTINUE;
}

void solve(double sense, double origin) {
    std::array<double, kFieldLength> reference{};
    for (std::size_t node = 0; node < kNodeCount; ++node) reference[3*node+2] = 1.0;
    auto plan = zeeman_tetrahedron(reference);
    plan.enable_exchange = 1;
    plan.precession_enabled = plan.has_precession_enabled = 1;
    plan.material.damping = alpha;
    plan.gpu_device_index = 0;
    plan.mfem_device_string = "cuda";
    std::unique_ptr<fullmag_fem_backend, decltype(&fullmag_fem_backend_destroy)> backend(
        fullmag_fem_backend_create(&plan), fullmag_fem_backend_destroy);
    check(backend != nullptr, fullmag_fem_backend_last_error(nullptr));
    const double omega0 = plan.material.gyromagnetic_ratio * plan.external_field_am[2];
    const double drive = relative_drive * plan.external_field_am[2];
    fullmag_fem_driven_orbit_request_v1 request{};
    request.abi_version = FULLMAG_FEM_DRIVEN_ORBIT_ABI_V1;
    request.struct_size = sizeof(request);
    request.harmonics = 2;
    request.output_phase_count = phases;
    request.max_newton_iterations = 20;
    request.drive_ramp_steps = 4;
    request.max_branch_steps = 12;
    request.node_count = kNodeCount;
    request.newton_rtol = 1.e-10;
    request.llg_residual_rtol = 1.e-8;
    request.drive_cos_a_per_m_xyz[0] = drive*std::cos(origin);
    request.drive_cos_a_per_m_xyz[1] = drive*std::sin(origin);
    request.drive_sin_a_per_m_xyz[0] = -sense*drive*std::sin(origin);
    request.drive_sin_a_per_m_xyz[1] = sense*drive*std::cos(origin);
    request.first_frequency_rad_s = 1.15 * omega0;
    request.second_frequency_rad_s = 1.14 * omega0;
    request.initial_arc_step = 0.005;
    request.min_arc_step = 1.e-5;
    request.max_arc_step = 0.008;
    request.physics_fingerprint[0] = 0x7f;

    if (sense > 0) {
        gpu::Workspace ws(0);
        gpu::OrbitField field(backend->context, ws);
        std::string error;
        const bool ok = field.prepare_driven(error);
        check(ok, error.c_str());
        // Nonuniform, off-solution state to expose moving-frame, exchange
        // and damping derivatives which vanish at a uniform equilibrium.
        std::vector<double> seed(phases*kFieldLength);
        for (int p = 0; p < phases; ++p) {
            for (std::size_t j = 0; j < kNodeCount; ++j) {
                auto *v = seed.data() + p*kFieldLength + 3*j;
                const double t = 2*pi*p/phases + 0.2*j;
                v[0] = 0.3*std::cos(t);
                v[1] = 0.15*std::sin(t) + 0.06*std::cos(2*t);
                v[2] = std::sqrt(1.0 - v[0]*v[0] - v[1]*v[1]);
            }
        }
        fullmag::fem::fd::DrivenOrbitProblem problem{};
        problem.spin_count = kNodeCount;
        problem.harmonics = request.harmonics;
        problem.seed_phase_count = problem.output_phase_count = phases;
        problem.gamma0_m_per_a_s = plan.material.gyromagnetic_ratio;
        problem.physics_fingerprint[0] = request.physics_fingerprint[0];
        problem.reference_m_aos = reference.data();
        problem.seed_m_aos = seed.data();
        problem.spin_action_j_s = field.spin_weights_j_s().data();
        problem.alpha_by_spin = field.alpha_by_spin().data();
        std::copy_n(request.drive_cos_a_per_m_xyz, 3, problem.drive_cos_a_per_m_xyz.begin());
        std::copy_n(request.drive_sin_a_per_m_xyz, 3, problem.drive_sin_a_per_m_xyz.begin());
        check(verify_gpu_driven_linearization(field, problem, omega0), "wrong RF Jacobian, secant or border");
    }

    Trace trace{sense, origin, omega0};
    fullmag_fem_driven_orbit_summary_v1 summary{};
    fullmag_fem_nonlinear_gpu_receipt_v1 receipt{};
    fullmag_fem_nonlinear_gpu_poisson_v1 poisson{};
    static_assert(sizeof(poisson) == 40);
    const auto run = [&] {
        return fullmag_fem_backend_trace_driven_orbit_gpu_v2(
            backend.get(), &request, observe, &trace, &summary, &receipt, &poisson);
    };
    const int status = run();
    check(status == FULLMAG_FEM_OK, fullmag_fem_backend_last_error(backend.get()));
    check(trace.points == 6 && summary.accepted_palc_step_count == 4 &&
          summary.accepted_point_count == trace.points && receipt.linear_solve_count &&
          receipt.kernel_count > receipt.linear_solve_count && !receipt.fallback_count &&
          receipt.precision == FULLMAG_FEM_PRECISION_DOUBLE && receipt.device_ordinal == 0,
          "GPU PALC proof is incomplete");
    check(poisson.abi_version == FULLMAG_FEM_NONLINEAR_GPU_POISSON_ABI_V1 &&
          poisson.struct_size == sizeof(poisson) && !poisson.solver && !poisson.reserved &&
          !poisson.rhs_count && poisson.max_relative_residual == 0.0 &&
          poisson.residual_tolerance == 0.0, "unexpected demag proof on a no-demag branch");
    std::fprintf(stderr, "2B RF sense=%g origin=%g peak=%.12g kernels=%llu solves=%llu\n",
                 sense, origin, trace.worst, static_cast<unsigned long long>(receipt.kernel_count),
                 static_cast<unsigned long long>(receipt.linear_solve_count));
    std::array<double, kFieldLength> after{};
    check(fullmag_fem_backend_copy_field_f64(backend.get(), FULLMAG_FEM_OBSERVABLE_M,
          after.data(), after.size()) == FULLMAG_FEM_OK && after == reference,
          "RF solve changed the accepted magnetization");
    trace.points = 0;
    check(fullmag_fem_backend_trace_driven_orbit_v1(
        backend.get(), &request, observe, &trace, &summary) == FULLMAG_FEM_ERR_UNAVAILABLE,
        "CPU RF entry point admitted a GPU orbit");
    check(fullmag_fem_backend_trace_driven_orbit_gpu_v2(
              backend.get(), &request, observe, &trace, &summary, &receipt, nullptr) ==
              FULLMAG_FEM_ERR_INVALID && !receipt.kernel_count && !trace.points,
          "RF v2 skipped the mandatory Poisson receipt");
    if (sense > 0.0) {
        check(fullmag_fem_backend_trace_driven_orbit_gpu_v1(
                  backend.get(), &request, observe, &trace, &summary, &receipt) ==
                  FULLMAG_FEM_OK && receipt.kernel_count && trace.points == 6,
              "RF v1 compatibility entry point failed");
        trace.points = 0;
    }
    request.initial_arc_step = request.min_arc_step = request.max_arc_step = 1.e-25;
    check(run() != FULLMAG_FEM_OK && trace.points == 2 && summary.accepted_point_count == 2 &&
          !receipt.kernel_count, "GPU PALC accepted a duplicate point at a sub-ulp displacement");
    request.harmonics = 0;
    poisson.abi_version = 1;
    poisson.rhs_count = 19;
    check(run() == FULLMAG_FEM_ERR_INVALID && !receipt.kernel_count &&
          !poisson.abi_version && !poisson.rhs_count && trace.points == 2,
          "invalid RF request published an orbit or a receipt");
}

struct GpuCell {
    static constexpr unsigned samples_per_direction = 1;

    static void configure(fullmag_fem_plan_desc &plan) {
        plan.gpu_device_index = 0;
        plan.mfem_device_string = "cuda";
    }

    static void verify(const fullmag_fem_nonlinear_gpu_receipt_v1 &execution,
                       const fullmag_fem_nonlinear_gpu_poisson_v1 &poisson,
                       bool complex_tangent, unsigned extra_solves) {
        check(execution.abi_version == FULLMAG_FEM_NONLINEAR_GPU_RECEIPT_ABI_V1 &&
              execution.struct_size == sizeof(execution) &&
              execution.precision == FULLMAG_FEM_PRECISION_DOUBLE &&
              execution.compute_major > 0 && execution.device_ordinal == 0 &&
              std::any_of(execution.device_uuid, execution.device_uuid + 16,
                          [](auto byte) { return byte != 0; }) &&
              execution.kernel_count > 0 && execution.fallback_count == 0 &&
              execution.h2d_bytes > 0 && execution.d2h_bytes > 0 &&
              execution.peak_workspace_bytes > 0 && execution.total_seconds > 0,
              "periodic 2B requires an attested FP64 device solve");
        const auto mask = FULLMAG_FEM_GPU_POISSON_DGETRF_GETRS |
            (complex_tangent ? FULLMAG_FEM_GPU_POISSON_ZGETRF_GETRS : 0u);
        check(poisson.abi_version == FULLMAG_FEM_NONLINEAR_GPU_POISSON_ABI_V1 &&
              poisson.struct_size == sizeof(poisson) && !poisson.reserved &&
              poisson.solver == mask && poisson.rhs_count > 0 &&
              poisson.residual_tolerance == FULLMAG_FEM_GPU_POISSON_RESIDUAL_TOLERANCE &&
              poisson.max_relative_residual >= 0.0 &&
              poisson.max_relative_residual <= poisson.residual_tolerance &&
              execution.linear_solve_count >= poisson.rhs_count + extra_solves,
              "periodic 2B requires the real base solve and the correct tangent Poisson solver");
    }

    static int trace(fullmag_fem_backend *backend, const fullmag_fem_driven_orbit_request_v1 *drive,
                     fullmag_fem_driven_orbit_accepted_point_fn_v1 callback, void *data,
                     fullmag_fem_driven_orbit_summary_v1 *summary) {
        fullmag_fem_nonlinear_gpu_receipt_v1 execution{};
        fullmag_fem_nonlinear_gpu_poisson_v1 poisson{};
        {
            gpu::Workspace ws(0);
            gpu::OrbitField field(backend->context, ws);
            std::string error;
            const bool ok = field.prepare_driven(error);
            check(ok, error.c_str());
            check(verify_gpu_driven_cell_seed(field, drive->first_frequency_rad_s),
                  "wrong P1/P2 field or Newton correction at the start of the RF ramp");
        }
        const int status = fullmag_fem_backend_trace_driven_orbit_gpu_v2(
            backend, drive, callback, data, summary, &execution, &poisson);
        if (status == FULLMAG_FEM_OK) verify(execution, poisson, false, 1);
        return status;
    }

    static int solve(fullmag_fem_backend *backend, const fullmag_fem_floquet_hill_request_v1 *hill,
                     const double q[3], double *mu, uint64_t mu_size, double *rho, uint64_t rho_size,
                     fullmag_fem_floquet_hill_certificate_v1 *cert) {
        fullmag_fem_nonlinear_gpu_receipt_v1 execution{};
        fullmag_fem_nonlinear_gpu_poisson_v1 poisson{};
        const int status = fullmag_fem_backend_solve_periodic_floquet_hill_gpu_v2(
            backend, hill, q, mu, mu_size, rho, rho_size, cert, &execution, &poisson);
        if (status != FULLMAG_FEM_OK) return status;
        const bool complex_tangent = q[0] != 0;
        verify(execution, poisson, complex_tangent, 2);
        // Gamma solves the real and imaginary parts separately. Nonzero Q
        // uses one complex RHS per direction. The real source always stays at Gamma.
        const auto expected = cert->operator_phase_count * (1 + (complex_tangent ? 50 : 100));
        check(poisson.rhs_count == expected, "wrong periodic GPU Poisson RHS count");
        std::printf("2B GPU Q=%.17g kernels=%llu Poisson RHS=%llu max_relative_residual=%.12g\n",
                    q[0], static_cast<unsigned long long>(execution.kernel_count),
                    static_cast<unsigned long long>(poisson.rhs_count), poisson.max_relative_residual);
        return status;
    }
};
} // namespace

int main() {
    solve(1.0, 0.43);
    solve(-1.0, -0.91);
    fullmag::fem::test::driven_cell::check_periodic_demag_branch<GpuCell>();
    std::puts("PASS: fem_gpu_driven_bloch_demag_orbit_abi");
    return 0;
}
