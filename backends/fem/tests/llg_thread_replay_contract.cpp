/*
 * CPU thread replay qualification for the adaptive FEM LLG stepper.
 *
 * The same conforming tetrahedral mesh, exchange, demagnetizing field and
 * external drive are used in each run. This measures the published controller
 * state as well as every nodal magnetization component at accepted steps.
 */
#include "fullmag_fem.h"
#include "llg_test_mesh.hpp"

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <string>
#include <utility>
#include <vector>

#if defined(FULLMAG_FEM_EXPECTS_OPENMP)
#ifndef _OPENMP
#error "Thread replay qualification must compile with OpenMP"
#endif
#include <omp.h>
#endif

namespace {

[[noreturn]] void fail(const std::string &message)
{
    std::fprintf(stderr, "FAIL: %s\n", message.c_str());
    std::exit(1);
}

void require(bool condition, const std::string &message)
{
    if (!condition) fail(message);
}

using llg_test::OwnedTetMesh;
using llg_test::make_kuhn_cube_mesh;

void set_thread_request(int threads)
{
    const std::string value = std::to_string(threads);
#if defined(_WIN32)
    require(_putenv_s("FULLMAG_CPU_THREADS", value.c_str()) == 0, "set FULLMAG_CPU_THREADS");
    require(_putenv_s("OMP_NUM_THREADS", value.c_str()) == 0, "set OMP_NUM_THREADS");
#else
    require(setenv("FULLMAG_CPU_THREADS", value.c_str(), 1) == 0, "set FULLMAG_CPU_THREADS");
    require(setenv("OMP_NUM_THREADS", value.c_str(), 1) == 0, "set OMP_NUM_THREADS");
#endif
}

struct Sample {
    std::vector<double> m;
    fullmag_fem_step_stats stats{};
};

constexpr double kInitialDt = 1.0e-14;

fullmag_fem_backend *create_backend(
    const OwnedTetMesh &mesh, const std::vector<double> &initial, int threads)
{
    set_thread_request(threads);
    fullmag_fem_plan_desc plan{};
    plan.mesh = mesh.to_desc();
    plan.material.saturation_magnetisation = 8.0e5;
    plan.material.exchange_stiffness = 1.3e-11;
    plan.material.damping = 0.1;
    plan.material.gyromagnetic_ratio = 2.211e5;
    plan.fe_order = 1u;
    plan.hmax = 2.5e-9;
    plan.precision = FULLMAG_FEM_PRECISION_DOUBLE;
    plan.integrator = FULLMAG_FEM_INTEGRATOR_RK45_DP54;
    plan.enable_exchange = 1;
    plan.enable_demag = 1;
    plan.has_external_field = 1;
    plan.external_field_am[1] = 2.0e5;
    plan.external_field_am[2] = 1.0e5;
    plan.demag_solver.solver = FULLMAG_FEM_LINEAR_SOLVER_CG;
    plan.demag_solver.preconditioner = FULLMAG_FEM_PRECONDITIONER_AMG;
    plan.demag_solver.relative_tolerance = 1.0e-11;
    plan.demag_solver.max_iterations = 500u;
    plan.air_box_factor = 1.0;
    plan.demag_realization = FULLMAG_FEM_DEMAG_AIRBOX_ROBIN;
    plan.poisson_boundary_marker = 99;
    plan.robin_beta_mode = 2;
    plan.robin_beta_factor = 2.0;
    plan.initial_magnetization_xyz = initial.data();
    plan.initial_magnetization_len = initial.size();
    plan.dt_seconds = kInitialDt;
    plan.gpu_device_index = -1;
    plan.mfem_device_string = "cpu";
    plan.gpu_demag_mode = FULLMAG_FEM_GPU_DEMAG_UNSPECIFIED;
    plan.eager_initial_effective_field = 1;

    fullmag_fem_adaptive_config_v2 adaptive{};
    adaptive.abi_version = FULLMAG_FEM_ADAPTIVE_CONFIG_V2_ABI_VERSION;
    adaptive.struct_size = sizeof(adaptive);
    adaptive.base.atol = 1.0e-9;
    adaptive.base.rtol = 1.0e-8;
    adaptive.base.dt_initial = plan.dt_seconds;
    adaptive.base.dt_min = 1.0e-18;
    adaptive.base.dt_max = 2.0e-14;
    adaptive.base.safety = 0.9;
    adaptive.base.growth_limit = 2.0;
    adaptive.base.shrink_limit = 0.2;
    adaptive.base.max_reject = 30u;
    adaptive.has_max_spin_rotation = 1;
    adaptive.max_spin_rotation = 0.05;
    adaptive.has_norm_tolerance = 1;
    adaptive.norm_tolerance = 5.0e-11;

    auto *backend = fullmag_fem_backend_create_v2(&plan, &adaptive);
    require(backend != nullptr, "create CPU FEM replay backend");
    fullmag_fem_device_info device{};
    require(fullmag_fem_backend_get_device_info(backend, &device) == FULLMAG_FEM_OK &&
            device.is_gpu_enabled == 0, "replay must execute on CPU");

#if defined(FULLMAG_FEM_EXPECTS_OPENMP)
    int actual_threads = 0;
#pragma omp parallel
    {
#pragma omp single
        { actual_threads = omp_get_num_threads(); }
    }
    require(actual_threads == threads, "OpenMP team does not match requested threads");
#endif

    return backend;
}

std::vector<Sample> run(
    const OwnedTetMesh &mesh, const std::vector<double> &initial, int threads)
{
    auto *backend = create_backend(mesh, initial, threads);
    std::vector<Sample> samples;
    double dt = kInitialDt;
    for (unsigned step = 0; step < 3; ++step) {
        Sample sample;
        const int status = fullmag_fem_backend_step(backend, dt, &sample.stats);
        const char *error = fullmag_fem_backend_last_error(backend);
        require(status == FULLMAG_FEM_OK, std::string("CPU FEM replay step: ") +
                (error ? error : "unknown error"));
        require(sample.stats.requested_omp_threads == threads &&
                sample.stats.effective_omp_threads == threads, "native thread policy mismatch");
        require(sample.stats.step == step + 1u && sample.stats.dt_seconds > 0.0 &&
                std::isfinite(sample.stats.time_seconds) && sample.stats.time_seconds > 0.0 &&
                std::isfinite(sample.stats.dt_seconds) && std::isfinite(sample.stats.dt_suggested) &&
                sample.stats.dt_suggested > 0.0 && std::isfinite(sample.stats.error_estimate),
                "invalid accepted step or controller telemetry");
        sample.m.resize(initial.size());
        require(fullmag_fem_backend_copy_field_f64(
                    backend, FULLMAG_FEM_OBSERVABLE_M, sample.m.data(), sample.m.size()) ==
                    FULLMAG_FEM_OK, "copy accepted magnetization");
        for (double value : sample.m) require(std::isfinite(value), "non-finite magnetization");
        dt = sample.stats.dt_suggested;
        samples.push_back(std::move(sample));
    }
    fullmag_fem_backend_destroy(backend);
    return samples;
}

bool same_bits(double a, double b)
{
    return std::memcmp(&a, &b, sizeof(double)) == 0;
}

struct InitialFields {
    std::vector<double> m;
    std::vector<double> h_ex;
    std::vector<double> h_demag;
    std::vector<double> h_eff;
    int rhs_transfer = -1;
    int recovery_transfer = -1;
};

// Use a separate backend so the static probe cannot affect the replay history.
InitialFields probe_initial_fields(
    const OwnedTetMesh &mesh, const std::vector<double> &initial, int threads)
{
    auto *backend = create_backend(mesh, initial, threads);
    fullmag_fem_step_stats stats{};
    require(fullmag_fem_backend_static_field_probe_v1(backend, &stats) == FULLMAG_FEM_OK &&
            stats.step == 0, "probe initial fields without advancing");

    InitialFields fields;
    fields.m.resize(initial.size());
    fields.h_ex.resize(initial.size());
    fields.h_demag.resize(initial.size());
    fields.h_eff.resize(initial.size());
    require(fullmag_fem_backend_copy_field_f64(
                backend, FULLMAG_FEM_OBSERVABLE_M, fields.m.data(), fields.m.size()) ==
                FULLMAG_FEM_OK, "copy initial magnetization");
    const auto copy = [backend](fullmag_fem_observable observable, std::vector<double> &out) {
        require(fullmag_fem_backend_copy_linearization_field_f64(
                    backend, observable, out.data(), out.size()) == FULLMAG_FEM_OK,
                "copy initial linearization field");
        for (double value : out) require(std::isfinite(value), "non-finite initial field");
    };
    copy(FULLMAG_FEM_OBSERVABLE_H_EX, fields.h_ex);
    copy(FULLMAG_FEM_OBSERVABLE_H_DEMAG, fields.h_demag);
    copy(FULLMAG_FEM_OBSERVABLE_H_EFF, fields.h_eff);
    fullmag_fem_cpu_fixed_coupling_v1 coupling{};
    if (fullmag_fem_backend_snapshot_cpu_fixed_coupling_v1(backend, &coupling) ==
            FULLMAG_FEM_OK && coupling.available) {
        fields.rhs_transfer = static_cast<int>(coupling.rhs.state);
        fields.recovery_transfer = static_cast<int>(coupling.recovery.state);
    }
    fullmag_fem_backend_destroy(backend);
    return fields;
}

double max_absolute_difference(const std::vector<double> &a, const std::vector<double> &b)
{
    require(a.size() == b.size(), "field size mismatch");
    double result = 0.0;
    for (size_t i = 0; i < a.size(); ++i) {
        require(std::isfinite(a[i]) && std::isfinite(b[i]), "non-finite field");
        result = std::max(result, std::abs(a[i] - b[i]));
    }
    return result;
}

double relative_difference(double a, double b)
{
    return std::abs(a - b) / std::max(std::abs(a), 1.0e-30);
}

struct Difference {
    double max_m = 0.0;
    double max_time_relative = 0.0;
    double max_dt_relative = 0.0;
    double max_controller_relative = 0.0;
    bool exact = true;
    bool counters_equal = true;
};

Difference compare(const std::vector<Sample> &ref, const std::vector<Sample> &actual)
{
    require(ref.size() == actual.size(), "sample count mismatch");
    Difference diff;
    for (size_t step = 0; step < ref.size(); ++step) {
        const auto &a = ref[step];
        const auto &b = actual[step];
        require(a.m.size() == b.m.size(), "magnetization size mismatch");
        for (size_t i = 0; i < a.m.size(); ++i) {
            diff.max_m = std::max(diff.max_m, std::abs(a.m[i] - b.m[i]));
            diff.exact = diff.exact && same_bits(a.m[i], b.m[i]);
        }
        diff.max_time_relative = std::max(
            diff.max_time_relative, relative_difference(a.stats.time_seconds, b.stats.time_seconds));
        diff.max_dt_relative = std::max(
            diff.max_dt_relative, relative_difference(a.stats.dt_seconds, b.stats.dt_seconds));
        diff.max_controller_relative = std::max(
            diff.max_controller_relative, relative_difference(a.stats.dt_suggested, b.stats.dt_suggested));
        diff.max_controller_relative = std::max(
            diff.max_controller_relative,
            std::abs(a.stats.error_estimate - b.stats.error_estimate) /
                std::max(1.0, std::abs(a.stats.error_estimate)));
        diff.exact = diff.exact && same_bits(a.stats.time_seconds, b.stats.time_seconds) &&
            same_bits(a.stats.dt_seconds, b.stats.dt_seconds) &&
            same_bits(a.stats.dt_suggested, b.stats.dt_suggested) &&
            same_bits(a.stats.error_estimate, b.stats.error_estimate);
        diff.counters_equal = diff.counters_equal &&
            a.stats.step == b.stats.step && a.stats.rejected_attempts == b.stats.rejected_attempts &&
            a.stats.rhs_evaluations == b.stats.rhs_evaluations &&
            a.stats.fsal_reused == b.stats.fsal_reused;
    }
    diff.exact = diff.exact && diff.counters_equal;
    return diff;
}

// Report the first bitwise difference in published state or controller data.
unsigned first_different_step(const std::vector<Sample> &ref, const std::vector<Sample> &actual)
{
    require(ref.size() == actual.size(), "sample count mismatch");
    for (size_t i = 0; i < ref.size(); ++i) {
        const auto &a = ref[i];
        const auto &b = actual[i];
        require(a.m.size() == b.m.size(), "magnetization size mismatch");
        if (!std::equal(a.m.begin(), a.m.end(), b.m.begin(), same_bits) ||
            !same_bits(a.stats.time_seconds, b.stats.time_seconds) ||
            !same_bits(a.stats.dt_seconds, b.stats.dt_seconds) ||
            !same_bits(a.stats.dt_suggested, b.stats.dt_suggested) ||
            !same_bits(a.stats.error_estimate, b.stats.error_estimate) ||
            a.stats.step != b.stats.step ||
            a.stats.rejected_attempts != b.stats.rejected_attempts ||
            a.stats.rhs_evaluations != b.stats.rhs_evaluations ||
            a.stats.fsal_reused != b.stats.fsal_reused) {
            return b.stats.step;
        }
    }
    return 0u;
}

} // namespace

int main()
{
    // Keep each measurement intact when Docker merges stdout and solver diagnostics.
    std::setvbuf(stdout, nullptr, _IONBF, 0);
#if !defined(FULLMAG_FEM_EXPECTS_OPENMP)
    std::fprintf(stderr, "SKIP: FEM thread replay requires the OpenMP-enabled MFEM build\n");
    return 77;
#else
    const auto mesh = make_kuhn_cube_mesh(12u, 8u, 4u, 30e-9, 20e-9, 10e-9);
    std::vector<double> initial(mesh.nodes_xyz.size());
    for (size_t i = 0; i < initial.size() / 3u; ++i) {
        const double x = mesh.nodes_xyz[3u * i] / 30e-9;
        const double y = mesh.nodes_xyz[3u * i + 1u] / 20e-9;
        const double z = mesh.nodes_xyz[3u * i + 2u] / 10e-9;
        const double mx = 0.8;
        const double my = 0.15 * std::sin(3.0 * x + 2.0 * y);
        const double mz = 0.35 + 0.1 * std::cos(2.0 * x - z);
        const double norm = std::sqrt(mx * mx + my * my + mz * mz);
        initial[3u * i] = mx / norm;
        initial[3u * i + 1u] = my / norm;
        initial[3u * i + 2u] = mz / norm;
    }
    const auto reference = run(mesh, initial, 1);
    const auto reference_fields = probe_initial_fields(mesh, initial, 1);
    bool passed = true;
    for (const int threads : {1, 2, 4}) {
        const auto fields = threads == 1 ? reference_fields : probe_initial_fields(mesh, initial, threads);
        const auto same_policy = threads == 1 ? reference : run(mesh, initial, threads);
        for (int repeat = 0; repeat < 3; ++repeat) {
            const auto samples = run(mesh, initial, threads);
            const auto replay = compare(same_policy, samples);
            std::printf(
                "replay threads=%d repeat=%d exact=%s counters_equal=%s max_m=%.17g "
                "max_time_rel=%.17g max_dt_rel=%.17g max_controller=%.17g\n",
                threads, repeat, replay.exact ? "yes" : "no", replay.counters_equal ? "yes" : "no",
                replay.max_m, replay.max_time_relative, replay.max_dt_relative, replay.max_controller_relative);
            passed = passed && replay.counters_equal && replay.max_m <= 1.0e-10 &&
                replay.max_time_relative <= 1.0e-8 && replay.max_dt_relative <= 1.0e-8 &&
                replay.max_controller_relative <= 1.0e-7;
            const auto diff = compare(reference, samples);
            if (repeat == 0) {
                std::printf(
                    "thread_fields threads=%d max_initial_m=%.17g max_h_ex=%.17g "
                    "max_h_demag=%.17g max_h_eff=%.17g rhs_transfer=%d recovery_transfer=%d "
                    "first_different_step=%u\n",
                    threads, max_absolute_difference(reference_fields.m, fields.m),
                    max_absolute_difference(reference_fields.h_ex, fields.h_ex),
                    max_absolute_difference(reference_fields.h_demag, fields.h_demag),
                    max_absolute_difference(reference_fields.h_eff, fields.h_eff),
                    fields.rhs_transfer, fields.recovery_transfer,
                    first_different_step(reference, samples));
            }
            std::printf(
                "threads=%d repeat=%d exact=%s counters_equal=%s max_m=%.17g "
                "max_time_rel=%.17g max_dt_rel=%.17g max_controller=%.17g\n",
                threads, repeat, diff.exact ? "yes" : "no", diff.counters_equal ? "yes" : "no",
                diff.max_m, diff.max_time_relative, diff.max_dt_relative, diff.max_controller_relative);
            passed = passed && diff.counters_equal && diff.max_m <= 1.0e-10 &&
                diff.max_time_relative <= 1.0e-8 && diff.max_dt_relative <= 1.0e-8 &&
                diff.max_controller_relative <= 1.0e-7;
        }
    }
    require(passed, "thread replay exceeds numerical tolerances or changes controller decisions");
    return 0;
#endif
}
