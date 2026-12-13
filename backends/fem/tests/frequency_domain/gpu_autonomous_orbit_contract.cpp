#include "backend_handle.hpp"
#include "gpu/cuda/frequency_domain/nonlinear/workspace.cuh"
#include "gpu/frequency_domain/nonlinear/harmonic_balance.hpp"
#include "gpu/frequency_domain/nonlinear/orbit_field.hpp"
#include "nonlinear_dc_fixture.hpp"

#include <algorithm>
#include <memory>
#include <string>
#include <vector>

bool verify_gpu_autonomous_linearization(
    fullmag::fem::nonlinear::gpu::OrbitField &field,
    const fullmag::fem::fd::AutonomousOrbitProblem &problem, const double *seed,
    double j, double omega);

namespace {
using namespace fullmag::fem::test::dc;
namespace gpu = fullmag::fem::nonlinear::gpu;
using Point = fullmag_fem_autonomous_orbit_point_v1;

struct Trace {
    Current kind;
    double initial_mz, origin;
    bool branch;
    std::vector<Point> points;
    double worst = 0.0;
    int reject = -1;
};

// On this uniform CPP branch the orthonormal Fourier basis contributes
// (2 - 2 u)/3 to the squared PALC norm. Check the actual secant plane at
// each step, independently of the GPU chart coordinates and gradients.
void verify_cpp_step(const std::vector<Point> &points, const Point &next, double u) {
    const auto unit = [](double z, const Point &p) {
        return std::array<double, 3>{
            std::sqrt((2.0-2.0*z)/3.0),
            p.angular_frequency_rad_s/frequency(Current::cpp, 0.25),
            p.current_density_a_per_m2/std::abs(density(Current::cpp, 0.20))};
    };
    const auto previous = [&](const Point &p) {
        return unit((p.angular_frequency_rad_s/gamma0-bias)/hk, p);
    };
    const auto difference = [](const auto &a, const auto &b) {
        return std::array<double, 3>{a[0]-b[0], a[1]-b[1], a[2]-b[2]};
    };
    const auto dot = [](const auto &a, const auto &b) {
        return a[0]*b[0] + a[1]*b[1] + a[2]*b[2];
    };
    const auto b = previous(points.back());
    const auto step = difference(unit(u, next), b);
    double expected = std::sqrt(dot(step,step));
    if (points.size() > 1) {
        const auto tangent = difference(b, previous(points[points.size()-2]));
        expected = dot(step, tangent)/std::sqrt(dot(tangent,tangent));
    }
    check(std::abs(expected/next.accepted_arc_step-1.0) < 1.e-8 &&
          std::abs(next.cumulative_arclength-points.back().cumulative_arclength-
                   next.accepted_arc_step) < 1.e-14,
          "incorrect metric, arc length or signed orientation in the CPP secant plane");
}

int observe(void *user, const Point *point, const double *m, uint64_t count) {
    auto &trace = *static_cast<Trace *>(user);
    const auto i = trace.points.size();
    check(point && point->abi_version == FULLMAG_FEM_AUTONOMOUS_ORBIT_POINT_ABI_V1 &&
          point->struct_size == sizeof(Point) && point->point_index == i && m &&
          count == phases*kFieldLength && point->active_spin_count == kNodeCount &&
          point->output_phase_count == phases, "unexpected autonomous GPU sample layout");
    check(point->fundamental_period_verified && point->projected_residual <= 1.e-11 &&
          point->relative_llgs_residual <= 1.e-8 && point->maximum_relative_tangency_tau <= 1.e-10 &&
          point->relative_power_imbalance <= 1.e-10 && point->gilbert_work_power_w < 0 &&
          point->current_work_power_w > 0, "missing 2C LLGS, tangency or power certificate");
    const double u = m[2], j = point->current_density_a_per_m2;
    check(std::abs(j/density(trace.kind,u)-1.0) < 1.e-9 &&
          std::abs(point->angular_frequency_rad_s/frequency(trace.kind,u)-1.0) < 1.e-9,
          "CPP efficiency, signed-current conversion or SOT field-like term is wrong");
    const auto expected = orbit(u, trace.origin);
    for (std::size_t k = 0; k < count; ++k) {
        const double difference = std::abs(m[k]-expected[k]);
        check(difference <= 2.e-8, "2C rotation, spin synchronization or phase section drifted");
        trace.worst = std::max(trace.worst, difference);
    }
    if (i < 2) {
        check(std::abs(u - (i ? 0.20 : trace.initial_mz)) <= 2.e-8,
              "fixed-current anchor converged to the wrong cone");
    }
    if (trace.branch) {
        const auto kind = i == 0 ? FULLMAG_FEM_AUTONOMOUS_ORBIT_POINT_FIRST_CURRENT_ANCHOR
            : i == 1 ? FULLMAG_FEM_AUTONOMOUS_ORBIT_POINT_SECOND_CURRENT_ANCHOR
                     : FULLMAG_FEM_AUTONOMOUS_ORBIT_POINT_PALC_CORRECTOR;
        check(point->point_kind == kind && point->accepted_palc_step == (i > 1 ? i-1 : 0) &&
              point->attempt_count == 1+point->retry_count &&
              std::abs(point->frequency_scale_rad_s/frequency(trace.kind,0.25)-1) <= 1.e-9 &&
              std::abs(point->current_scale_a_per_m2/std::abs(density(trace.kind,0.20))-1) <= 1.e-12,
              "incorrect 2C branch policy or scales");
        if (i) {
            verify_cpp_step(trace.points, *point, u);
            const double delta = j-trace.points.back().current_density_a_per_m2;
            check(point->current_direction == ((delta > 0) - (delta < 0)) &&
                  point->cumulative_arclength > trace.points.back().cumulative_arclength &&
                  point->accepted_arc_step > 0, "2C PALC did not advance");
        }
    } else {
        check(point->point_kind == FULLMAG_FEM_AUTONOMOUS_ORBIT_POINT_SINGLE_FIXED_CURRENT &&
              point->frequency_scale_rad_s == point->angular_frequency_rad_s &&
              point->current_scale_a_per_m2 == std::abs(j), "incorrect single-point scales");
    }
    if (static_cast<int>(i) == trace.reject) return FULLMAG_FEM_AUTONOMOUS_ORBIT_CALLBACK_ERROR;
    trace.points.push_back(*point);
    return FULLMAG_FEM_AUTONOMOUS_ORBIT_CALLBACK_CONTINUE;
}

void solve(Current kind, double origin, bool branch) {
    const double u = kind == Current::sot ? 0.7 : 0.25;
    const double j = density(kind,u);
    const auto descriptor = plan(kind,j);
    std::unique_ptr<fullmag_fem_backend, decltype(&fullmag_fem_backend_destroy)> backend(
        fullmag_fem_backend_create(&descriptor), fullmag_fem_backend_destroy);
    check(backend != nullptr, fullmag_fem_backend_last_error(nullptr));
    auto first = orbit(u+0.01, origin);
    const auto second = orbit(0.21, origin+2.7);
    fullmag_fem_autonomous_orbit_request_v1 request{};
    request.abi_version = FULLMAG_FEM_AUTONOMOUS_ORBIT_ABI_V1;
    request.struct_size = sizeof(request);
    request.precision = FULLMAG_FEM_PRECISION_DOUBLE;
    request.harmonics = 1;
    request.seed_phase_count = request.output_phase_count = phases;
    request.phase_samples = 9;
    request.validation_samples = 19;
    request.node_count = kNodeCount;
    request.reference_m_xyz = reference.data();
    request.reference_len = reference.size();
    request.first_seed_m_xyz = first.data();
    request.first_seed_len = first.size();
    request.first_current_density_a_per_m2 = j;
    request.first_frequency_seed_rad_s = 0.987*frequency(kind,u);
    request.max_iterations = 30;
    request.newton_rtol = 1.e-11;
    request.llgs_residual_rtol = 1.e-8;
    request.power_balance_rtol = 1.e-10;
    request.physics_fingerprint_sha256[0] = 0x2c;
    if (branch) {
        request.second_seed_m_xyz = second.data();
        request.second_seed_len = second.size();
        request.second_current_density_a_per_m2 = density(kind,0.20);
        request.second_frequency_seed_rad_s = 1.015*frequency(kind,0.20);
        request.max_branch_steps = 16;
        request.initial_arc_step = request.max_arc_step = 0.015;
        request.min_arc_step = 1.e-5;
    }
    {
        gpu::Workspace ws(0);
        gpu::OrbitField field(backend->context, ws);
        std::string error;
        if (!field.prepare_autonomous(error)) check(false, error.c_str());
        fullmag::fem::fd::AutonomousOrbitProblem problem{};
        problem.spin_count = kNodeCount;
        problem.harmonics = 2;
        problem.seed_phase_count = problem.output_phase_count = phases;
        problem.phase_samples = 13;
        problem.validation_samples = 27;
        problem.reference_m_aos = reference.data();
        problem.alpha_by_spin = field.alpha_by_spin().data();
        problem.spin_action_j_s = field.spin_weights_j_s().data();
        problem.gamma0_m_per_a_s = gamma0;
        problem.physics_fingerprint[0] = 0x2c;
        check(verify_gpu_autonomous_linearization(field, problem, first.data(), j, frequency(kind,u)),
              "LLGS, phase section or signed-current derivative differs from central differences");
    }
    Trace trace{kind, u, origin, branch, {}};
    fullmag_fem_autonomous_orbit_summary_v1 summary{};
    fullmag_fem_nonlinear_gpu_receipt_v1 receipt{};
    fullmag_fem_nonlinear_gpu_poisson_v1 poisson{};
    const auto run = [&] {
        trace.points.clear();
        return fullmag_fem_backend_trace_autonomous_orbit_gpu_v2(
            backend.get(), &request, observe, &trace, &summary, &receipt, &poisson);
    };
    const int status = run();
    check(status == FULLMAG_FEM_OK, fullmag_fem_backend_last_error(backend.get()));
    check(summary.branch_status == FULLMAG_FEM_AUTONOMOUS_ORBIT_BRANCH_COMPLETED &&
          summary.accepted_point_count == trace.points.size() &&
          summary.accepted_palc_step_count == request.max_branch_steps &&
          trace.points.size() == (branch ? 18u : 1u) &&
          receipt.kernel_count && receipt.linear_solve_count && !receipt.fallback_count &&
          receipt.precision == FULLMAG_FEM_PRECISION_DOUBLE && receipt.device_ordinal == 0 &&
          poisson.abi_version == FULLMAG_FEM_NONLINEAR_GPU_POISSON_ABI_V1 &&
          !poisson.solver && !poisson.rhs_count, "incomplete 2C device or continuation record");
    std::fprintf(stderr,
        "2C GPU kind=%d points=%zu origin=%.4g worst=%.12g kernels=%llu solves=%llu\n",
        static_cast<int>(kind), trace.points.size(), origin, trace.worst,
        static_cast<unsigned long long>(receipt.kernel_count),
        static_cast<unsigned long long>(receipt.linear_solve_count));
    std::array<double, kFieldLength> after{};
    check(fullmag_fem_backend_copy_field_f64(backend.get(), FULLMAG_FEM_OBSERVABLE_M,
          after.data(), after.size()) == FULLMAG_FEM_OK && after == reference,
          "2C mutated the accepted backend state");

    if (branch) {
        const auto &p = trace.points;
        check(p[6].current_direction < 0 && p[7].current_direction < 0 && p[8].current_direction > 0 &&
              p[6].angular_frequency_rad_s > frequency(kind, 1.0/12.0) &&
              p[7].angular_frequency_rad_s < frequency(kind, 1.0/12.0),
              "2C PALC current turn and stability interval must be resolved separately");
        trace.reject = 2;
        check(run() != FULLMAG_FEM_OK && summary.accepted_point_count == 2 &&
              summary.accepted_palc_step_count == 0 && !receipt.kernel_count &&
              summary.branch_status == FULLMAG_FEM_AUTONOMOUS_ORBIT_BRANCH_CALLBACK_FAILED,
              "callback rejection must retain only the accepted prefix");
        trace.reject = -1;
        request.initial_arc_step = request.max_arc_step = request.min_arc_step = 1.e-25;
        check(run() != FULLMAG_FEM_OK && trace.points.size() == 2 && !receipt.kernel_count,
              "sub-ulp autonomous step was published as a new point");
        request.second_current_density_a_per_m2 *= -1.0;
        check(run() == FULLMAG_FEM_ERR_INVALID && trace.points.empty() && !poisson.abi_version &&
              !receipt.kernel_count, "2C crossed the signed-current branch or left a stale receipt");
    } else {
        trace.points.clear();
        check(fullmag_fem_backend_trace_autonomous_orbit_v1(
              backend.get(), &request, observe, &trace, &summary) == FULLMAG_FEM_ERR_UNAVAILABLE &&
              trace.points.empty(), "CPU 2C entry accepted a GPU handle");
        check(fullmag_fem_backend_trace_autonomous_orbit_gpu_v1(
              backend.get(), &request, observe, &trace, &summary, &receipt) == FULLMAG_FEM_OK &&
              receipt.kernel_count && trace.points.size() == 1, "2C v1 compatibility failed");
        trace.points.clear();
        check(fullmag_fem_backend_trace_autonomous_orbit_gpu_v2(
              backend.get(), &request, observe, &trace, &summary, &receipt, nullptr) ==
              FULLMAG_FEM_ERR_INVALID && trace.points.empty() && !receipt.kernel_count,
              "2C v2 allowed a missing Poisson record");
        request.first_current_density_a_per_m2 *= -1.0;
        check(run() == FULLMAG_FEM_ERR_INVALID && trace.points.empty() && !receipt.kernel_count,
              "2C accepted a current inconsistent with the source");
        request.first_current_density_a_per_m2 = j;
        first = orbit(1.0, origin);
        check(run() != FULLMAG_FEM_OK && trace.points.empty() && !receipt.kernel_count,
              "2C accepted an equilibrium as an oscillation");
        request.harmonics = 2;
        first = orbit(u, origin, 2);
        request.first_frequency_seed_rad_s = 0.5 * frequency(kind,u);
        check(run() != FULLMAG_FEM_OK && trace.points.empty() && !receipt.kernel_count,
              "2C accepted a repeated period as fundamental");
    }
}
} // namespace

int main() {
    solve(Current::cpp, 0.31, true);
    solve(Current::cpp, -1.21, true);
    solve(Current::reversed_cpp, -0.63, false);
    solve(Current::sot, 1.13, false);
    return 0;
}
