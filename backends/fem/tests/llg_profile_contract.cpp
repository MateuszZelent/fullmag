/*
 * Bounded CPU/CUDA FP64 LLG profiling on the same conforming mesh.
 *
 * The readback experiment measures a deliberate full-field observation. It
 * does not claim to isolate the cost of a scalar device reduction.
 */
#include "fullmag_fem.h"
#include "llg_test_mesh.hpp"
#include "context.hpp"
#include "core/fem_material_runtime.hpp"
#include "cpu/mfem/integrators/llg_rhs.hpp"
#include "cpu/mfem/interactions/thermal_brown_sampler.hpp"
#include "cpu/mfem/runtime/step_metrics.hpp"

#include <algorithm>
#include <chrono>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <stdexcept>
#include <string>
#include <utility>
#include <vector>

#if defined(_WIN32)
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>
#else
#include <sys/resource.h>
#endif

#if defined(FULLMAG_FEM_PROFILE_CUDA)
#include <cuda_runtime.h>
#endif

namespace {

using Clock = std::chrono::steady_clock;
constexpr double kDt = 1.0e-15;
constexpr int kPairs = 5;
constexpr int kBatchSteps = 2;
constexpr uint64_t kGpuBudget = UINT64_C(1) << 30;

void require(bool condition, const std::string &message)
{
    if (!condition) throw std::runtime_error(message);
}

void set_cpu_threads()
{
#if defined(_WIN32)
    require(_putenv_s("FULLMAG_CPU_THREADS", "4") == 0, "set FULLMAG_CPU_THREADS");
    require(_putenv_s("OMP_NUM_THREADS", "4") == 0, "set OMP_NUM_THREADS");
#else
    require(setenv("FULLMAG_CPU_THREADS", "4", 1) == 0, "set FULLMAG_CPU_THREADS");
    require(setenv("OMP_NUM_THREADS", "4", 1) == 0, "set OMP_NUM_THREADS");
#endif
}

#if defined(FULLMAG_FEM_PROFILE_CUDA)
void check_cuda(cudaError_t status, const char *operation)
{
    require(status == cudaSuccess, std::string(operation) + ": " + cudaGetErrorString(status));
}

struct MemorySample {
    size_t free_bytes = 0;
    size_t total_bytes = 0;
};

MemorySample sample_gpu_memory(const char *phase, bool gpu)
{
    MemorySample result;
    if (gpu) {
        check_cuda(cudaDeviceSynchronize(), "synchronize GPU memory sample");
        check_cuda(cudaMemGetInfo(&result.free_bytes, &result.total_bytes), "cudaMemGetInfo");
        std::printf("gpu_memory phase=%s free_bytes=%zu total_bytes=%zu\n",
                    phase, result.free_bytes, result.total_bytes);
    }
    return result;
}

void synchronize(bool gpu)
{
    if (gpu) check_cuda(cudaDeviceSynchronize(), "synchronize GPU timing");
}
#else
struct MemorySample { size_t free_bytes = 0; size_t total_bytes = 0; };
MemorySample sample_gpu_memory(const char *, bool) { return {}; }
void synchronize(bool) {}
#endif

struct Backend {
    fullmag_fem_backend *handle = nullptr;
    Backend() = default;
    Backend(const Backend &) = delete;
    Backend &operator=(const Backend &) = delete;
    ~Backend() { if (handle) fullmag_fem_backend_destroy(handle); }
};

std::string native_error(fullmag_fem_backend *handle)
{
    const char *error = fullmag_fem_backend_last_error(handle);
    return error ? error : "unknown native error";
}

void create_backend(Backend &backend, const llg_test::OwnedTetMesh &mesh,
                    const std::vector<double> &initial, bool gpu, bool demag)
{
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
    plan.enable_demag = demag ? 1 : 0;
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
    plan.dt_seconds = kDt;
    plan.gpu_device_index = gpu ? 0 : -1;
    plan.mfem_device_string = gpu ? "cuda" : "cpu";
    plan.gpu_demag_mode = gpu ? FULLMAG_FEM_GPU_DEMAG_DEVICE_HYPRE_POISSON
                              : FULLMAG_FEM_GPU_DEMAG_UNSPECIFIED;
    plan.eager_initial_effective_field = 1;
    backend.handle = fullmag_fem_backend_create(&plan);
    require(backend.handle != nullptr, "create LLG profiling backend");
    fullmag_fem_device_info device{};
    require(fullmag_fem_backend_get_device_info(backend.handle, &device) == FULLMAG_FEM_OK,
            "query device info");
    require((device.is_gpu_enabled != 0) == gpu, "profiling device resolved to wrong lane");
    if (gpu) {
        require(fullmag_fem_backend_set_gpu_execution_request_v1(
                    backend.handle, FULLMAG_FEM_GPU_EXECUTION_REQUEST_STRICT_DEVICE) == FULLMAG_FEM_OK,
                "request strict device execution");
        require(fullmag_fem_backend_validate_strict_gpu_rk_plan(backend.handle) == FULLMAG_FEM_OK,
                "validate strict GPU RK plan");
    }
    require(fullmag_fem_backend_set_step_profile(backend.handle, 1) == FULLMAG_FEM_OK,
            "enable native step profiling");
}

struct Batch {
    uint64_t wall_ns = 0;
    uint64_t demag_ns = 0;
    uint64_t assemble_ns = 0;
    uint64_t solve_ns = 0;
    uint64_t recover_ns = 0;
    uint64_t rhs_ns = 0;
    uint64_t exchange_ns = 0;
    uint64_t demag_solves = 0;
    uint64_t iterations = 0;
};

void copy_m(Backend &backend, std::vector<double> &out)
{
    if (fullmag_fem_backend_copy_field_f64(
            backend.handle, FULLMAG_FEM_OBSERVABLE_M, out.data(), out.size()) != FULLMAG_FEM_OK) {
        throw std::runtime_error("copy magnetization: " + native_error(backend.handle));
    }
}

Batch measure(Backend &backend, bool gpu, bool demag, bool readback,
              std::vector<double> &scratch, int steps)
{
    Batch result;
    synchronize(gpu);
    const auto start = Clock::now();
    for (int step = 0; step < steps; ++step) {
        fullmag_fem_step_stats stats{};
        const int status = fullmag_fem_backend_step(backend.handle, kDt, &stats);
        if (status != FULLMAG_FEM_OK) {
            throw std::runtime_error("LLG profile step: " + native_error(backend.handle));
        }
        require(stats.dt_seconds > 0.0 && std::isfinite(stats.time_seconds), "invalid accepted time");
        if (!demag) require(stats.demag_solve_count == 0u, "disabled demag reported a solve");
        result.demag_solves += stats.demag_solve_count;
        result.iterations += stats.demag_linear_iterations;
        result.demag_ns += stats.demag_wall_time_ns;
        result.assemble_ns += stats.demag_assemble_wall_time_ns;
        result.solve_ns += stats.demag_solve_wall_time_ns;
        result.recover_ns += stats.demag_recover_wall_time_ns;
        result.rhs_ns += stats.rhs_wall_time_ns;
        result.exchange_ns += stats.exchange_wall_time_ns;
        if (readback) copy_m(backend, scratch);
    }
    synchronize(gpu);
    result.wall_ns = static_cast<uint64_t>(
        std::chrono::duration_cast<std::chrono::nanoseconds>(Clock::now() - start).count());
    return result;
}

void print_batch(const char *lane, const char *mode, int pair, const Batch &batch)
{
    std::printf(
        "profile lane=%s mode=%s pair=%d wall_ns=%llu demag_ns=%llu "
        "assemble_ns=%llu solve_ns=%llu recover_ns=%llu rhs_ns=%llu "
        "exchange_ns=%llu demag_solves=%llu iterations=%llu\n",
        lane, mode, pair, static_cast<unsigned long long>(batch.wall_ns),
        static_cast<unsigned long long>(batch.demag_ns),
        static_cast<unsigned long long>(batch.assemble_ns),
        static_cast<unsigned long long>(batch.solve_ns),
        static_cast<unsigned long long>(batch.recover_ns),
        static_cast<unsigned long long>(batch.rhs_ns),
        static_cast<unsigned long long>(batch.exchange_ns),
        static_cast<unsigned long long>(batch.demag_solves),
        static_cast<unsigned long long>(batch.iterations));
}

std::vector<double> initial_m(const llg_test::OwnedTetMesh &mesh)
{
    std::vector<double> m(mesh.nodes_xyz.size());
    for (size_t i = 0; i < m.size() / 3u; ++i) {
        const double x = mesh.nodes_xyz[3u * i] / 50e-9;
        const double y = mesh.nodes_xyz[3u * i + 1u] / 30e-9;
        const double z = mesh.nodes_xyz[3u * i + 2u] / 15e-9;
        const double mx = 0.8;
        const double my = 0.15 * std::sin(3.0 * x + 2.0 * y);
        const double mz = 0.35 + 0.1 * std::cos(2.0 * x - z);
        const double norm = std::sqrt(mx * mx + my * my + mz * mz);
        m[3u * i] = mx / norm;
        m[3u * i + 1u] = my / norm;
        m[3u * i + 2u] = mz / norm;
    }
    return m;
}

double max_difference(const std::vector<double> &a, const std::vector<double> &b)
{
    require(a.size() == b.size(), "field length mismatch");
    double result = 0.0;
    for (size_t i = 0; i < a.size(); ++i) {
        require(std::isfinite(a[i]) && std::isfinite(b[i]), "non-finite field");
        result = std::max(result, std::abs(a[i] - b[i]));
    }
    return result;
}

void require_device_receipt(Backend &backend)
{
    fullmag_fem_gpu_execution_receipt_v1 receipt{};
    receipt.abi_version = FULLMAG_FEM_GPU_EXECUTION_RECEIPT_ABI_V1;
    receipt.struct_size = sizeof(receipt);
    require(fullmag_fem_backend_gpu_execution_receipt_v1(backend.handle, &receipt) == FULLMAG_FEM_OK,
            "query GPU execution receipt");
    require(receipt.execution_class == FULLMAG_FEM_GPU_EXECUTION_DEVICE_RESIDENT &&
            receipt.required_operator_mask != 0 &&
            receipt.executed_device_operator_mask == receipt.required_operator_mask &&
            receipt.executed_host_operator_mask == 0 &&
            receipt.executed_unknown_operator_mask == 0 &&
            receipt.fallback_count == 0 && receipt.accepted_step_count > 0,
            "GPU profiling did not execute all required operators on device");
}

// Time the two local CPU operations on the same input. These measurements
// isolate the operations, and do not estimate whole-solver speedup.
struct LocalTiming {
    uint64_t wall_ns = 0;
    uint64_t cpu_ns = 0;
};

uint64_t process_cpu_ns()
{
#if defined(_WIN32)
    FILETIME creation{}, exit{}, kernel{}, user{};
    require(GetProcessTimes(GetCurrentProcess(), &creation, &exit, &kernel, &user) != 0,
            "query process CPU time");
    const auto ticks = [](const FILETIME &value) {
        return (static_cast<uint64_t>(value.dwHighDateTime) << 32u) | value.dwLowDateTime;
    };
    return (ticks(kernel) + ticks(user)) * UINT64_C(100);
#else
    rusage usage{};
    require(getrusage(RUSAGE_SELF, &usage) == 0, "query process CPU time");
    const auto nanoseconds = [](const timeval &value) {
        return static_cast<uint64_t>(value.tv_sec) * UINT64_C(1000000000) +
               static_cast<uint64_t>(value.tv_usec) * UINT64_C(1000);
    };
    return nanoseconds(usage.ru_utime) + nanoseconds(usage.ru_stime);
#endif
}

template <class Work>
LocalTiming time_local(Work work)
{
    const auto cpu_start = process_cpu_ns();
    const auto wall_start = Clock::now();
    work();
    const auto wall_end = Clock::now();
    const auto cpu_end = process_cpu_ns();
    require(cpu_end > cpu_start, "process CPU clock unavailable or batch too short");
    LocalTiming result;
    result.wall_ns = static_cast<uint64_t>(
        std::chrono::duration_cast<std::chrono::nanoseconds>(wall_end - wall_start).count());
    result.cpu_ns = cpu_end - cpu_start;
    require(result.wall_ns > 0 && result.cpu_ns > 0, "invalid CPU timing");
    return result;
}

void print_local(const char *operation, const char *mode, int pair,
                 const LocalTiming &timing, uint64_t assemblies)
{
    std::printf("local_profile op=%s mode=%s pair=%d wall_ns=%llu cpu_ns=%llu "
                "cpu_per_wall=%.3f moment_assemblies=%llu thread_budget=4\n",
                operation, mode, pair,
                static_cast<unsigned long long>(timing.wall_ns),
                static_cast<unsigned long long>(timing.cpu_ns),
                static_cast<double>(timing.cpu_ns) / timing.wall_ns,
                static_cast<unsigned long long>(assemblies));
}

void profile_cpu_local_operations()
{
    constexpr int thermal_calls = 32;
    constexpr int rhs_calls = 512;
    const auto mesh = llg_test::make_kuhn_cube_mesh(32u, 20u, 10u, 50e-9, 30e-9, 15e-9);
    const auto magnetization = initial_m(mesh);
    fullmag::fem::Context ctx;
    ctx.mesh.n_nodes = static_cast<uint32_t>(mesh.node_count());
    ctx.mesh.n_elements = static_cast<uint32_t>(mesh.cell_types.size());
    ctx.mesh.nodes_xyz = mesh.nodes_xyz;
    ctx.mesh.cell_types = mesh.cell_types;
    ctx.mesh.cell_offsets = mesh.cell_offsets;
    ctx.mesh.cell_nodes = mesh.cell_nodes;
    ctx.mesh.magnetic_node_mask.assign(ctx.mesh.n_nodes, 1u);
    ctx.mesh.magnetic_element_mask.assign(ctx.mesh.n_elements, 1u);
    ctx.state.m_xyz = magnetization;
    ctx.material_fields.material.saturation_magnetisation = 8.0e5;
    ctx.material_fields.material.exchange_stiffness = 1.3e-11;
    ctx.material_fields.material.damping = 0.1;
    ctx.material_fields.material.gyromagnetic_ratio = 2.211e5;
    ctx.material_fields.Ms_element_field.resize(ctx.mesh.n_elements);
    for (size_t i = 0; i < ctx.material_fields.Ms_element_field.size(); ++i)
        ctx.material_fields.Ms_element_field[i] = (i & 1u) ? 7.0e5 : 9.0e5;
    std::string material_error;
    if (!fullmag::fem::initialize_material_runtime(ctx, material_error)) {
        throw std::runtime_error("initialize DG0 material: " + material_error);
    }
    ctx.thermal_brown.temperature = 300.0;
    ctx.thermal_brown.seed = UINT64_C(0x51a7e123456789ab);
    ctx.adaptive_dt.current_dt = kDt;
    fullmag::fem::initialize_thermal_brown_field(ctx);

    auto thermal = [&](bool invalidate) {
        ctx.state.step_count = 0;
        fullmag::fem::invalidate_thermal_brown_moments(ctx);
        fullmag::fem::refresh_thermal_brown_field(ctx); // Prime both modes outside timing.
        require(ctx.thermal_brown.moments_valid, "thermal moment assembly failed");
        const auto before = ctx.thermal_brown.moment_assembly_count;
        const auto timing = time_local([&]() {
            for (int i = 1; i <= thermal_calls; ++i) {
                ctx.state.step_count = static_cast<uint64_t>(i);
                if (invalidate) fullmag::fem::invalidate_thermal_brown_moments(ctx);
                fullmag::fem::refresh_thermal_brown_field(ctx);
            }
        });
        const auto count = ctx.thermal_brown.moment_assembly_count - before;
        require(count == static_cast<uint64_t>(invalidate ? thermal_calls : 0), "unexpected thermal assembly count");
        require(ctx.state.m_xyz == magnetization && ctx.state.step_count == thermal_calls,
                "thermal profiling changed solver state");
        return std::make_pair(timing, count);
    };
    thermal(true);
    thermal(false);
    for (int pair = 0; pair < kPairs; ++pair) {
        std::vector<double> reference;
        auto run = [&](bool invalidate) {
            const auto measured = thermal(invalidate);
            if (reference.empty()) reference = ctx.thermal_brown.h_xyz;
            else require(reference == ctx.thermal_brown.h_xyz, "thermal cache changed sampled field");
            print_local("thermal_moments", invalidate ? "reassemble" : "cached", pair,
                        measured.first, measured.second);
        };
        if ((pair & 1) == 0) { run(true); run(false); }
        else { run(false); run(true); }
    }

    // With no additional torque terms, LLG is the complete RHS. The first
    // mode additionally computes the partial maximum inside llg_rhs_aos.
    std::vector<double> field(magnetization.size()), rhs(magnetization.size());
    for (size_t i = 0; i < field.size() / 3u; ++i) {
        field[3u*i] = 1.0e4 + static_cast<double>(i % 101u) * 100.0;
        field[3u*i + 1u] = 2.0e5;
        field[3u*i + 2u] = 1.0e5;
    }
    const auto original_field = field;
    auto rhs_batch = [&](bool partial) {
        double partial_max = 0.0, final_max = 0.0, checksum = 0.0;
        const auto timing = time_local([&]() {
            for (int i = 0; i < rhs_calls; ++i) {
                fullmag::fem::llg_rhs_aos(magnetization, field, 2.211e5, 0.1, nullptr,
                    true, rhs, partial_max, &ctx.mesh.magnetic_node_mask, partial);
                final_max = fullmag::fem::max_norm_aos_masked(rhs, ctx.mesh.magnetic_node_mask);
                checksum += partial_max + final_max;
            }
        });
        require(std::isfinite(checksum) && final_max > 0.0 &&
                (!partial || std::abs(partial_max - final_max) <= 1.0e-14 * final_max),
                "invalid RHS maximum");
        require(ctx.state.m_xyz == magnetization && field == original_field, "RHS profiling changed inputs");
        return timing;
    };
    rhs_batch(true);
    rhs_batch(false);
    for (int pair = 0; pair < kPairs; ++pair) {
        std::vector<double> reference;
        auto run = [&](bool partial) {
            const auto timing = rhs_batch(partial);
            if (reference.empty()) reference = rhs;
            else require(reference == rhs, "RHS reduction changed field");
            print_local("rhs_maximum", partial ? "partial_and_final" : "final_only", pair, timing, 0);
        };
        if ((pair & 1) == 0) { run(true); run(false); }
        else { run(false); run(true); }
    }
    std::printf("local_profile mesh_nodes=%u tetrahedra=%u thermal_calls=%d rhs_calls=%d\n",
                ctx.mesh.n_nodes, ctx.mesh.n_elements, thermal_calls, rhs_calls);
}

void run_profile(bool gpu, const llg_test::OwnedTetMesh &mesh, const std::vector<double> &initial)
{
    const char *lane = gpu ? "gpu-fp64" : "cpu-fp64";
    const auto before = sample_gpu_memory("before-allocation", gpu);
    Backend demag;
    Backend local;
    create_backend(demag, mesh, initial, gpu, true);
    sample_gpu_memory("after-demag-allocation", gpu);
    create_backend(local, mesh, initial, gpu, false);
    const auto allocated = sample_gpu_memory("after-allocation", gpu);
    if (gpu) {
        const size_t observed = before.free_bytes > allocated.free_bytes
            ? before.free_bytes - allocated.free_bytes : 0;
        require(observed <= kGpuBudget, "observed GPU allocation exceeds 1 GiB budget");
    }
    std::vector<double> scratch(initial.size());
    measure(demag, gpu, true, false, scratch, 1);
    measure(local, gpu, false, false, scratch, 1);
    if (gpu) {
        require_device_receipt(demag);
        require_device_receipt(local);
    }
    for (int pair = 0; pair < kPairs; ++pair) {
        auto run_on = [&]() {
            const auto batch = measure(demag, gpu, true, false, scratch, kBatchSteps);
            print_batch(lane, "demag", pair, batch);
        };
        auto run_off = [&]() {
            const auto batch = measure(local, gpu, false, false, scratch, kBatchSteps);
            print_batch(lane, "no-demag", pair, batch);
        };
        if ((pair & 1) == 0) { run_on(); run_off(); }
        else { run_off(); run_on(); }
    }
    const auto primary = sample_gpu_memory("after-primary-steps", gpu);
    if (gpu) {
        const size_t observed = before.free_bytes > primary.free_bytes ? before.free_bytes - primary.free_bytes : 0;
        require(observed <= kGpuBudget, "observed GPU usage exceeds 1 GiB budget");
    }
    std::vector<double> demag_m(initial.size());
    std::vector<double> local_m(initial.size());
    copy_m(demag, demag_m);
    copy_m(local, local_m);
    auto report_error = [&](const char *mode, const std::vector<double> &m) {
        double norm_error = 0.0;
        for (size_t i = 0; i < m.size(); i += 3u) {
            const double n = std::sqrt(m[i] * m[i] + m[i + 1u] * m[i + 1u] + m[i + 2u] * m[i + 2u]);
            require(std::isfinite(n), "non-finite magnetization norm");
            norm_error = std::max(norm_error, std::abs(n - 1.0));
        }
        const double change = max_difference(initial, m);
        std::printf("accuracy lane=%s mode=%s max_norm_error=%.17g max_change=%.17g\n",
                    lane, mode, norm_error, change);
        require(norm_error <= 5.0e-10 && change > 1.0e-10, "invalid LLG magnetization evolution");
    };
    report_error("demag", demag_m);
    report_error("no-demag", local_m);

    // Explicit readback is a counterfactual observation cost, measured
    // separately on the same evolving trajectory to avoid contaminating
    // the primary demag/no-demag timings.
    for (int pair = 0; pair < kPairs; ++pair) {
        auto run_read = [&](bool read) {
            const auto batch = measure(demag, gpu, true, read, scratch, 1);
            print_batch(lane, read ? "demag-with-field-readback" : "demag-no-field-readback", pair, batch);
        };
        if ((pair & 1) == 0) { run_read(false); run_read(true); }
        else { run_read(true); run_read(false); }
    }
    const auto after = sample_gpu_memory("after-steps", gpu);
    if (gpu) {
        const size_t observed = before.free_bytes > after.free_bytes ? before.free_bytes - after.free_bytes : 0;
        require(observed <= kGpuBudget, "observed GPU usage exceeds 1 GiB budget");
    }
}

bool gpu_available()
{
#if defined(FULLMAG_FEM_PROFILE_CUDA)
    int count = 0;
    const auto status = cudaGetDeviceCount(&count);
    if (status != cudaSuccess || count < 1) return false;
    check_cuda(cudaSetDevice(0), "select GPU");
    return true;
#else
    return false;
#endif
}

} // namespace

int main(int argc, char **argv)
{
    // Keep each measurement intact when Docker merges stdout and solver diagnostics.
    std::setvbuf(stdout, nullptr, _IONBF, 0);
    try {
        const std::string mode = argc > 1 ? argv[1] : "--cpu";
        require(mode == "--cpu" || mode == "--gpu", "use --cpu or --gpu");
#if !defined(FULLMAG_FEM_PROFILE_MFEM)
        std::fprintf(stderr, "SKIP: LLG profiling requires the MFEM build\n");
        return 77;
#endif
        const bool gpu = mode == "--gpu";
        if (gpu && !gpu_available()) {
            std::fprintf(stderr, "SKIP: CUDA device or CUDA profiling build unavailable\n");
            return 77;
        }
        // MFEM and HYPRE own process-wide device policies. Each invocation
        // selects exactly one execution lane.
        set_cpu_threads();
        const auto mesh = llg_test::make_kuhn_cube_mesh(20u, 12u, 6u, 50e-9, 30e-9, 15e-9);
        const auto initial = initial_m(mesh);
        std::printf("mesh nodes=%llu tetrahedra=%zu dt=%.17g pairs=%d steps_per_pair=%d\n",
                    static_cast<unsigned long long>(mesh.node_count()), mesh.cell_types.size(),
                    kDt, kPairs, kBatchSteps);
        if (!gpu) profile_cpu_local_operations();
        run_profile(gpu, mesh, initial);
        return 0;
    } catch (const std::exception &error) {
        std::fprintf(stderr, "FAIL: %s\n", error.what());
        return 1;
    }
}
