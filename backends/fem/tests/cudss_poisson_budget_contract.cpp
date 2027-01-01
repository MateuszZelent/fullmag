/*
 * GPU cuDSS strategy resolver, memory preflight, MAX_VRAM_MIB cap,
 * atomic FEM/BEM pair preflight, and singular non-SPD rejection contract
 * (docs/physics/0997, eq-direct-memory-budget).
 */

#include "gpu/cuda/demag_poisson/cudss_direct_solver.hpp"

#include <algorithm>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <limits>
#include <memory>
#include <string>
#include <vector>

#if FULLMAG_FEM_CUDSS_POISSON_ENABLED
#include <cuda_runtime.h>
#include <mfem.hpp>
#ifdef MFEM_USE_MPI
#include "context.hpp"
#include "cpu/mfem/runtime/mpi_init.hpp"
#include "gpu/cuda/demag_poisson/hypre_device_solver.hpp"
#endif
#endif

namespace {

using namespace fullmag::fem;

constexpr uint64_t kMiB = UINT64_C(1024) * 1024;
constexpr uint64_t kGiB = kMiB * 1024;

void check(bool condition, const char *message)
{
    if (!condition) {
        std::fprintf(stderr, "FAIL: %s\n", message);
        std::exit(1);
    }
}

bool contains(const std::string &text, const char *needle)
{
    return text.find(needle) != std::string::npos;
}

void clear_cudss_env()
{
    check(unsetenv(kDemagGpuDirectSolverEnv) == 0, "strategy env must be clearable");
    check(unsetenv(kDemagCudssDeviceBudgetCapEnv) == 0, "byte cap env must be clearable");
    check(unsetenv(kDemagCudssMaxVramMibEnv) == 0, "MiB cap env must be clearable");
    check(unsetenv(kDemagCudssDeterministicEnv) == 0, "deterministic env must be clearable");
}

void budget_keeps_the_larger_margin_and_only_lowers_with_a_cap()
{
    GpuDemagCudssDeviceBudget budget;
    std::string error;
    // 8 GiB device: 5 % is 409.6 MiB, so the 512 MiB floor applies.
    check(resolve_demag_cudss_device_budget(6 * kGiB, 8 * kGiB, nullptr, budget, error),
          "uncapped budget must resolve");
    check(budget.margin_bytes == 512 * kMiB, "8 GiB device must keep the 512 MiB margin");
    check(budget.budget_bytes == 6 * kGiB - 512 * kMiB, "budget must be free minus margin");
    check(budget.cap_bytes == 0, "no cap must be recorded without the variable");

    // 80 GiB device: 5 % (4 GiB) exceeds the floor.
    check(resolve_demag_cudss_device_budget(70 * kGiB, 80 * kGiB, nullptr, budget, error),
          "large-device budget must resolve");
    check(budget.margin_bytes == 4 * kGiB, "large device must keep 5 % of its memory");
    check(budget.budget_bytes == 66 * kGiB, "large-device budget mismatch");

    check(resolve_demag_cudss_device_budget(256 * kMiB, 8 * kGiB, nullptr, budget, error),
          "free memory below the margin must still resolve");
    check(budget.budget_bytes == 0, "free memory below the margin must leave no budget");

    check(resolve_demag_cudss_device_budget(6 * kGiB, 8 * kGiB, " 4096 ", budget, error),
          "a positive cap must resolve");
    check(budget.cap_bytes == 4096 && budget.budget_bytes == 4096, "cap must lower the budget");
    check(resolve_demag_cudss_device_budget(6 * kGiB, 8 * kGiB, "999999999999999", budget, error),
          "a cap above the budget must resolve");
    check(budget.budget_bytes == 6 * kGiB - 512 * kMiB, "a cap must never raise the budget");
    check(resolve_demag_cudss_device_budget(6 * kGiB, 8 * kGiB, "", budget, error) &&
              budget.cap_bytes == 0,
          "an empty cap variable must count as unset");

    for (const char *invalid : {"0", "-1", "1e9", "12 MiB", "12 34", "99999999999999999999999"}) {
        error.clear();
        check(!resolve_demag_cudss_device_budget(6 * kGiB, 8 * kGiB, invalid, budget, error),
              "a malformed byte cap must fail closed");
        check(contains(error, kDemagCudssDeviceBudgetCapEnv),
              "a malformed byte cap error must name the variable");
    }

    // FULLMAG_FEM_DEMAG_CUDSS_MAX_VRAM_MIB conversion and min() combination.
    check(resolve_demag_cudss_device_budget(6 * kGiB, 8 * kGiB, nullptr, " 32 ", budget, error),
          "a positive MiB cap must resolve");
    check(budget.cap_bytes == 32 * kMiB && budget.budget_bytes == 32 * kMiB,
          "MiB cap must convert via MiB * 2^20");
    check(resolve_demag_cudss_device_budget(6 * kGiB, 8 * kGiB, "1000000", "32", budget, error),
          "byte cap < MiB cap must resolve");
    check(budget.cap_bytes == 1000000 && budget.budget_bytes == 1000000,
          "combined cap must use min(bytes_cap, mib_cap_bytes) when bytes cap is smaller");
    check(resolve_demag_cudss_device_budget(
              6 * kGiB, 8 * kGiB, "100000000", "32", budget, error),
          "MiB cap < byte cap must resolve");
    check(budget.cap_bytes == 32 * kMiB && budget.budget_bytes == 32 * kMiB,
          "combined cap must use min(bytes_cap, mib_cap_bytes) when MiB cap is smaller");
    check(resolve_demag_cudss_device_budget(6 * kGiB, 8 * kGiB, "", "  ", budget, error) &&
              budget.cap_bytes == 0 && budget.budget_bytes == 6 * kGiB - 512 * kMiB,
          "empty/whitespace byte and MiB caps must count as unset");

    // 17592186044416 MiB == 2^44 MiB == 2^64 bytes -> overflows uint64_t.
    for (const char *invalid_mib :
         {"0", "-5", "abc", "12 MiB", "17592186044416", "99999999999999999999999"}) {
        error.clear();
        check(!resolve_demag_cudss_device_budget(
                  6 * kGiB, 8 * kGiB, "4096", invalid_mib, budget, error),
              "malformed or overflowing MiB cap must fail closed even when byte cap is valid");
        check(contains(error, kDemagCudssMaxVramMibEnv),
              "malformed MiB cap error must name FULLMAG_FEM_DEMAG_CUDSS_MAX_VRAM_MIB");
    }
    error.clear();
    check(!resolve_demag_cudss_device_budget(6 * kGiB, 8 * kGiB, "abc", "32", budget, error) &&
              contains(error, kDemagCudssDeviceBudgetCapEnv),
          "malformed byte cap must fail closed even when MiB cap is valid");
}

void strategy_env_precedence_and_validation()
{
    GpuDemagSolverStrategy effective = GpuDemagSolverStrategy::Auto;
    std::string error;

    for (const GpuDemagSolverStrategy requested : {
             GpuDemagSolverStrategy::Auto,
             GpuDemagSolverStrategy::CgAmg,
             GpuDemagSolverStrategy::Cudss,
             GpuDemagSolverStrategy::CudssFp32,
         }) {
        check(resolve_demag_gpu_solver_strategy(requested, nullptr, effective, error) &&
                  effective == requested,
              "unset env must preserve requested strategy");
        check(resolve_demag_gpu_solver_strategy(requested, "   ", effective, error) &&
                  effective == requested,
              "whitespace env must preserve requested strategy");
    }

    check(resolve_demag_gpu_solver_strategy(
              GpuDemagSolverStrategy::CgAmg, " cudss ", effective, error) &&
              effective == GpuDemagSolverStrategy::Cudss,
          "env=cudss must override requested strategy to Cudss");
    check(resolve_demag_gpu_solver_strategy(
              GpuDemagSolverStrategy::Cudss, "AUTO", effective, error) &&
              effective == GpuDemagSolverStrategy::Auto,
          "env=auto must override requested strategy to Auto");
    for (const char *off_val : {"cg_amg", "hypre", "off", " HYPRE "}) {
        check(resolve_demag_gpu_solver_strategy(
                  GpuDemagSolverStrategy::Cudss, off_val, effective, error) &&
                  effective == GpuDemagSolverStrategy::CgAmg,
              "env=cg_amg/hypre/off must override requested strategy to CgAmg");
    }
    for (const char *override_value : {"auto", "cg_amg", "cudss", "off"}) {
        check(!resolve_demag_gpu_solver_strategy(
                  GpuDemagSolverStrategy::CudssFp32, override_value, effective, error),
              "an environment override must not change FP32 factor precision");
    }
    for (const char *invalid : {"cudss_fp32", "bogus", "cg amg", "1", "direct"}) {
        error.clear();
        check(!resolve_demag_gpu_solver_strategy(
                  GpuDemagSolverStrategy::Auto, invalid, effective, error),
              "invalid strategy env value must fail closed");
        check(contains(error, kDemagGpuDirectSolverEnv),
              "invalid strategy env error must name FULLMAG_FEM_DEMAG_GPU_DIRECT_SOLVER");
    }
}

void factor_fit_check_names_the_estimate_and_the_budget()
{
    GpuDemagCudssDeviceBudget budget;
    std::string error;
    check(resolve_demag_cudss_device_budget(6 * kGiB, 8 * kGiB, nullptr, budget, error),
          "budget must resolve");
    check(check_demag_cudss_factor_fits(static_cast<int64_t>(budget.budget_bytes), budget,
                                        100, 1000, error),
          "a peak equal to the budget must fit");
    error.clear();
    check(!check_demag_cudss_factor_fits(static_cast<int64_t>(budget.budget_bytes) + 1, budget,
                                         4082076, INT64_C(7430000000), error),
          "a peak above the budget must be rejected");
    check(contains(error, "estimated device peak of") && contains(error, "device budget of") &&
              contains(error, "rows=4082076") &&
              contains(error, "estimated factor nonzeros=7430000000") &&
              contains(error, "factorization was not started"),
          "the rejection must name the estimate, the budget, the size and the outcome");
    error.clear();
    check(!check_demag_cudss_factor_fits(0, budget, 100, -1, error) &&
              contains(error, "no device peak estimate"),
          "a missing estimate must fail closed");
}

void deterministic_mode_env_validation()
{
    bool det = true;
    std::string error;

    for (const char *off_val : {static_cast<const char *>(nullptr), "", "  ", "0", "false", "OFF", " no "}) {
        det = true;
        error.clear();
        check(resolve_demag_cudss_deterministic_mode(off_val, det, error) && !det,
              "unset/0/false/off/no must disable cuDSS deterministic mode");
    }
    for (const char *on_val : {"1", "true", "TRUE", "on", " Yes "}) {
        det = false;
        error.clear();
        check(resolve_demag_cudss_deterministic_mode(on_val, det, error) && det,
              "1/true/on/yes must enable cuDSS deterministic mode");
    }
    for (const char *invalid : {"2", "auto", "deterministic", "maybe", "-1"}) {
        error.clear();
        check(!resolve_demag_cudss_deterministic_mode(invalid, det, error),
              "malformed FULLMAG_FEM_DEMAG_CUDSS_DETERMINISTIC must fail closed");
        check(contains(error, kDemagCudssDeterministicEnv),
              "malformed deterministic mode error must name env var");
    }
}

void always_solve_env_validation()
{
    bool enabled = true;
    std::string error;
    check(resolve_demag_diagnostic_flag(kDemagAlwaysSolveEnv, nullptr, enabled, error) &&
              !enabled,
          "unset FULLMAG_FEM_DEMAG_ALWAYS_SOLVE must keep the default");
    check(resolve_demag_diagnostic_flag(kDemagAlwaysSolveEnv, "1", enabled, error) && enabled,
          "FULLMAG_FEM_DEMAG_ALWAYS_SOLVE=1 must enable the diagnostic");
    check(!resolve_demag_diagnostic_flag(kDemagAlwaysSolveEnv, "maybe", enabled, error) &&
              contains(error, kDemagAlwaysSolveEnv),
          "malformed FULLMAG_FEM_DEMAG_ALWAYS_SOLVE must fail closed and name the variable");
}

#if FULLMAG_FEM_CUDSS_POISSON_ENABLED

// Tridiagonal 1D Dirichlet Laplacian: symmetric positive definite.
std::unique_ptr<mfem::SparseMatrix> laplacian(int n, double diagonal = 2.0)
{
    auto matrix = std::make_unique<mfem::SparseMatrix>(n, n);
    for (int i = 0; i < n; ++i) {
        matrix->Add(i, i, diagonal);
        if (i > 0) {
            matrix->Add(i, i - 1, -1.0);
        }
        if (i + 1 < n) {
            matrix->Add(i, i + 1, -1.0);
        }
    }
    matrix->Finalize();
    return matrix;
}

#ifdef MFEM_USE_MPI
void fp32_factor_refines_against_the_original_fp64_matrix()
{
    clear_cudss_env();
    ensure_mpi_initialized();
    int device = 0;
    check(cudaGetDevice(&device) == cudaSuccess, "select CUDA device");
    mfem::Device cuda_device("cuda", device);
    constexpr int n = 64;
    constexpr size_t bytes = n * sizeof(double);
    // The FP32 factor drops part of the diagonal. Only an FP64 residual
    // against the original matrix can recover the exact solution.
    constexpr double diagonal = 2.000000071;
    auto matrix = laplacian(n, diagonal);
    Context ctx;
    auto &policy = ctx.demag.solver;
    policy.relative_tolerance = 1e-12;
    policy.max_iterations = 12;
    policy.has_absolute_tolerance = 0;
    ctx.poisson_demag.gpu_solver_strategy = GpuDemagSolverStrategy::CudssFp32;
    ctx.poisson_demag.poisson_bc_op = matrix.get();
    auto &buffers = ctx.gpu_state.device.demag_poisson;
    buffers.scalar_dof_count = n;
    buffers.full_scalar_dof_count = n;
    check(cudaMalloc(reinterpret_cast<void **>(&buffers.poisson_rhs), bytes) == cudaSuccess &&
              cudaMalloc(reinterpret_cast<void **>(&buffers.poisson_solution), bytes) == cudaSuccess,
          "allocate Poisson vectors");
    GpuDemagPoissonWorkspace workspace;
    std::string error;
    auto require = [&](bool ok) { check(ok, error.c_str()); };
    require(initialize_demag_poisson_hypre_device_solver(ctx, workspace, error));
    require(initialize_hypre_stream_interop(workspace.stream_interop, error));
    check(fullmag_cuda_demag_validation_scratch_init(workspace.validation_scratch) == cudaSuccess,
          "allocate residual scratch");
    const auto &stats = workspace.direct_solver_stats;
    check(stats.fp32_factor && stats.factorization_started && stats.estimated_device_peak_bytes > 0 &&
              workspace.direct_solver && !workspace.preconditioner && !workspace.solver,
          "FP32 strategy must build only the requested direct solver");
    check(!solve_demag_cudss_direct(*workspace.direct_solver, nullptr, buffers.poisson_rhs,
                                     buffers.poisson_solution, error),
          "FP32 factor must refuse an unrefined solve");

    const auto stream = workspace.stream_interop.hypre_stream;
    std::vector<double> rhs(n), solution(n);
    for (const int exponent : {0, -180, 180}) {
        const double scale = std::ldexp(1.0, exponent);
        for (int i = 0; i < n; ++i) {
            rhs[i] = scale * (diagonal - (i > 0) - (i + 1 < n));
        }
        check(cudaMemcpyAsync(buffers.poisson_rhs, rhs.data(), bytes,
                              cudaMemcpyHostToDevice, stream) == cudaSuccess &&
                  cudaMemsetAsync(buffers.poisson_solution, 0, bytes, stream) == cudaSuccess,
              "initialize mixed solve");
        workspace.b_par->HypreWrite();
        workspace.x_par->HypreWrite();
        error.clear();
        require(solve_demag_cudss_refined(ctx, workspace, error));
        int applications = 0;
        double residual = 0.0;
        require(validate_demag_poisson_hypre_device_solve(
            ctx, workspace, applications, residual, error, false));
        check(applications >= 2 && applications <= 12 && residual <= policy.relative_tolerance,
              "mixed solve must report the actual corrections and FP64 residual");
        check(cudaMemcpy(solution.data(), buffers.poisson_solution, bytes,
                         cudaMemcpyDeviceToHost) == cudaSuccess, "download refined solution");
        double sum = 0.0;
        for (int i = 0; i < n; ++i) {
            const double r = diagonal * solution[i] - (i ? solution[i - 1] : 0.0) -
                             (i + 1 < n ? solution[i + 1] : 0.0) - rhs[i];
            sum += (r / scale) * (r / scale);
            check(std::abs(solution[i] / scale - 1.0) < 1e-9, "check FP64 solution");
        }
        check(std::sqrt(sum / 2.0) <= policy.relative_tolerance, "independent FP64 residual");
        std::printf("cuDSS FP32 scale=2^%d applications=%d relative_residual=%.17g\n",
                    exponent, applications, residual);
        require(solve_demag_cudss_refined(ctx, workspace, error));
        check(workspace.refined_factor_applications == 0, "reuse converged warm start");
    }
    check(cudaMemsetAsync(buffers.poisson_rhs, 0, bytes, stream) == cudaSuccess,
          "clear RHS");
    workspace.b_par->HypreWrite();
    require(solve_demag_cudss_refined(ctx, workspace, error));
    check(cudaStreamSynchronize(stream) == cudaSuccess &&
              cudaMemcpy(solution.data(), buffers.poisson_solution, bytes,
                         cudaMemcpyDeviceToHost) == cudaSuccess &&
              std::all_of(solution.begin(), solution.end(), [](double x) { return x == 0.0; }),
          "zero RHS must clear the warm start exactly");

    policy.max_iterations = 1;
    check(cudaMemcpyAsync(buffers.poisson_rhs, rhs.data(), bytes,
                          cudaMemcpyHostToDevice, stream) == cudaSuccess, "restore RHS");
    workspace.b_par->HypreWrite();
    check(!solve_demag_cudss_refined(ctx, workspace, error) && contains(error, "iteration limit"),
          "one inaccurate FP32 solve must not pass");
    int applications = 0;
    double residual = 0.0;
    check(!validate_demag_poisson_hypre_device_solve(
              ctx, workspace, applications, residual, error, false),
          "a failed solve must invalidate the previous certificate");

    rhs.front() = std::numeric_limits<double>::quiet_NaN();
    check(cudaMemcpyAsync(buffers.poisson_rhs, rhs.data(), bytes,
                          cudaMemcpyHostToDevice, stream) == cudaSuccess, "upload invalid RHS");
    workspace.b_par->HypreWrite();
    check(!solve_demag_cudss_refined(ctx, workspace, error) && contains(error, "RHS norm is nonfinite") &&
              workspace.refined_factor_applications == 0,
          "reject a nonfinite RHS before any correction");
    destroy_demag_poisson_operators(workspace);
    cudaFree(buffers.poisson_rhs);
    cudaFree(buffers.poisson_solution);
    ctx.poisson_demag.poisson_bc_op = nullptr;

    GpuDemagCudssDirectStats capped;
    GpuDemagCudssResolution resolution;
    std::shared_ptr<GpuDemagCudssDirectSolver> solver;
    auto tiny = laplacian(1, 1.0e-42);
    check(!try_initialize_demag_cudss_direct(GpuDemagSolverStrategy::CudssFp32, *tiny,
              solver, capped, resolution, error) && contains(error, "diagonal underflows") &&
              !capped.factorization_started && !solver, "reject a vanishing FP32 diagonal");
    check(setenv(kDemagCudssDeviceBudgetCapEnv, "1", 1) == 0, "cap FP32 budget");
    check(!try_initialize_demag_cudss_direct(GpuDemagSolverStrategy::CudssFp32, *matrix,
              solver, capped, resolution, error) && capped.fp32_factor &&
              capped.estimated_device_peak_bytes > 1 && !capped.factorization_started &&
              !solver && resolution.fallback_reason == GpuDemagFallbackReason::None,
          "reject FP32 memory overrun without fallback or factorization");
    clear_cudss_env();
}
#endif

// Periodic graph Laplacian with zero row sums (exact 1D constant nullspace,
// mimicking a 3D pure-Neumann periodic Poisson operator without a gauge pin).
std::unique_ptr<mfem::SparseMatrix> singular_periodic_neumann_laplacian(int n)
{
    auto matrix = std::make_unique<mfem::SparseMatrix>(n, n);
    for (int i = 0; i < n; ++i) {
        matrix->Add(i, i, 2.0);
        matrix->Add(i, (i + n - 1) % n, -1.0);
        matrix->Add(i, (i + 1) % n, -1.0);
    }
    matrix->Finalize();
    return matrix;
}

void in_budget_factor_solves_and_capped_budget_rejects_after_analysis()
{
    constexpr int n = 200;
    const auto matrix = laplacian(n);
    clear_cudss_env();

    std::shared_ptr<GpuDemagCudssDirectSolver> solver;
    GpuDemagCudssDirectStats stats;
    std::string error;
    check(create_demag_cudss_direct_solver(*matrix, solver, stats, error),
          ("in-budget factorization must succeed: " + error).c_str());
    check(solver != nullptr, "in-budget factorization must return a solver");
    check(stats.estimated_device_peak_bytes > 0, "cuDSS must report a device peak estimate");
    check(static_cast<uint64_t>(stats.estimated_device_peak_bytes) <= stats.budget.budget_bytes,
          "in-budget factor must fit its budget");
    check(stats.factorization_started && stats.factorization_ms > 0.0,
          "in-budget factorization must run");
    check(stats.rows == n, "stats must record the rows");

    // x_true = 1..n, b = K x_true; the solve must reproduce x_true.
    std::vector<double> x_true(n);
    for (int i = 0; i < n; ++i) {
        x_true[static_cast<size_t>(i)] = 1.0 + i;
    }
    std::vector<double> b(n, 0.0);
    {
        mfem::Vector x_vector(x_true.data(), n);
        mfem::Vector b_vector(b.data(), n);
        matrix->Mult(x_vector, b_vector);
    }
    double *d_b = nullptr;
    double *d_x = nullptr;
    check(cudaMalloc(reinterpret_cast<void **>(&d_b), n * sizeof(double)) == cudaSuccess &&
              cudaMalloc(reinterpret_cast<void **>(&d_x), n * sizeof(double)) == cudaSuccess,
          "device vectors must allocate");
    check(cudaMemcpy(d_b, b.data(), n * sizeof(double), cudaMemcpyHostToDevice) == cudaSuccess,
          "right-hand side must upload");
    check(solve_demag_cudss_direct(*solver, nullptr, d_b, d_x, error),
          ("direct solve must succeed: " + error).c_str());
    std::vector<double> x(n, 0.0);
    check(cudaDeviceSynchronize() == cudaSuccess &&
              cudaMemcpy(x.data(), d_x, n * sizeof(double), cudaMemcpyDeviceToHost) ==
                  cudaSuccess,
          "solution must download");
    cudaFree(d_b);
    cudaFree(d_x);
    double max_error = 0.0;
    for (int i = 0; i < n; ++i) {
        max_error = std::fmax(max_error, std::fabs(x[static_cast<size_t>(i)] -
                                                   x_true[static_cast<size_t>(i)]));
    }
    check(max_error < 1.0e-9, "direct solve must reproduce the exact solution");
    std::printf("in-budget factor: rows=%lld peak_estimate=%lld budget=%llu max_error=%.3e\n",
                static_cast<long long>(stats.rows),
                static_cast<long long>(stats.estimated_device_peak_bytes),
                static_cast<unsigned long long>(stats.budget.budget_bytes), max_error);
    solver.reset();

    check(setenv(kDemagCudssDeviceBudgetCapEnv, "1", 1) == 0, "cap variable must be settable");
    GpuDemagCudssDirectStats rejected;
    error.clear();
    check(!create_demag_cudss_direct_solver(*matrix, solver, rejected, error),
          "a factor above the capped budget must be rejected");
    check(solver == nullptr, "a rejected factor must not return a solver");
    check(rejected.analysis_ms > 0.0, "the rejection must come after the analysis");
    check(!rejected.factorization_started && rejected.factorization_ms == 0.0,
          "the rejection must come before the factorization");
    check(rejected.budget.cap_bytes == 1 && rejected.budget.budget_bytes == 1,
          "the cap must set a 1-byte budget");
    check(contains(error, "estimated device peak of") && contains(error, "device budget of") &&
              contains(error, "capped by") && contains(error, "factorization was not started"),
          "the over-budget error must name the estimate, the budget and the cap");
    std::printf("over-budget request: %s\n", error.c_str());
    clear_cudss_env();
}

void three_state_strategy_fallback_and_singular_rejection()
{
    constexpr int n = 200;
    const auto spd = laplacian(n);
    const auto singular = singular_periodic_neumann_laplacian(n);
    clear_cudss_env();

    std::shared_ptr<GpuDemagCudssDirectSolver> solver;
    GpuDemagCudssDirectStats stats;
    GpuDemagCudssResolution resolution;
    std::string error;

    // 1. Explicit CgAmg never initializes cuDSS.
    check(try_initialize_demag_cudss_direct(
              GpuDemagSolverStrategy::CgAmg, *spd, solver, stats, resolution, error),
          ("CgAmg strategy must succeed cleanly: " + error).c_str());
    check(solver == nullptr && !resolution.resolved_direct &&
              resolution.requested_strategy == GpuDemagSolverStrategy::CgAmg &&
              resolution.effective_strategy == GpuDemagSolverStrategy::CgAmg &&
              resolution.fallback_reason == GpuDemagFallbackReason::None &&
              !stats.factorization_started && stats.analysis_ms == 0.0,
          "CgAmg must skip cuDSS completely without fallback");

    // 2. Auto in-budget resolves to cuDSS direct.
    check(try_initialize_demag_cudss_direct(
              GpuDemagSolverStrategy::Auto, *spd, solver, stats, resolution, error),
          ("Auto strategy in-budget must succeed: " + error).c_str());
    check(solver != nullptr && resolution.resolved_direct &&
              resolution.requested_strategy == GpuDemagSolverStrategy::Auto &&
              resolution.effective_strategy == GpuDemagSolverStrategy::Auto &&
              resolution.fallback_reason == GpuDemagFallbackReason::None &&
              stats.factorization_started,
          "Auto in-budget must factorize with cuDSS");
    solver.reset();

    // 3. Auto over-budget falls back cleanly to HYPRE Krylov without starting factorization.
    check(setenv(kDemagCudssDeviceBudgetCapEnv, "1", 1) == 0, "byte cap must set");
    error.clear();
    check(try_initialize_demag_cudss_direct(
              GpuDemagSolverStrategy::Auto, *spd, solver, stats, resolution, error),
          ("Auto over-budget must fall back cleanly: " + error).c_str());
    check(solver == nullptr && !resolution.resolved_direct &&
              resolution.requested_strategy == GpuDemagSolverStrategy::Auto &&
              resolution.fallback_reason == GpuDemagFallbackReason::CudssFactorExceedsVramBudget &&
              !stats.factorization_started && stats.analysis_ms > 0.0 &&
              resolution.estimated_device_peak_bytes > 1 && resolution.device_budget_bytes == 1,
          "Auto over-budget must report CudssFactorExceedsVramBudget before factorization");

    // 4. Forced Cudss over-budget fails hard before factorization.
    error.clear();
    check(!try_initialize_demag_cudss_direct(
              GpuDemagSolverStrategy::Cudss, *spd, solver, stats, resolution, error),
          "Forced Cudss over-budget must fail hard");
    check(solver == nullptr && !stats.factorization_started &&
              contains(error, "estimated device peak of") &&
              contains(error, "device budget of") &&
              contains(error, "factorization was not started"),
          "Forced Cudss over-budget must name estimate and budget without factorizing");
    clear_cudss_env();

    // 5. Malformed MAX_VRAM_MIB fails hard even under Auto and CgAmg.
    for (const char *bad_mib : {"0", "-5", "abc", "17592186044416"}) {
        check(setenv(kDemagCudssMaxVramMibEnv, bad_mib, 1) == 0, "bad MiB cap must set");
        for (const GpuDemagSolverStrategy strategy :
             {GpuDemagSolverStrategy::Auto, GpuDemagSolverStrategy::CgAmg}) {
            error.clear();
            check(!try_initialize_demag_cudss_direct(
                      strategy, *spd, solver, stats, resolution, error),
                  "malformed MAX_VRAM_MIB must fail closed regardless of strategy");
            check(contains(error, kDemagCudssMaxVramMibEnv),
                  "malformed MAX_VRAM_MIB error must name env var");
        }
    }
    clear_cudss_env();

    // 6. Singular 3D-PBC pure-Neumann matrix (zero row sums, no gauge pin) MUST
    // fail closed via CUDSS_DATA_INFO != 0 even under Auto (no silent fallback!).
    error.clear();
    check(!try_initialize_demag_cudss_direct(
              GpuDemagSolverStrategy::Auto, *singular, solver, stats, resolution, error),
          "singular pure-Neumann matrix must fail closed even under Auto");
    check(solver == nullptr && !resolution.resolved_direct &&
              (contains(error, "info=") || contains(error, "not symmetric positive definite")),
          "singular pure-Neumann failure must report non-SPD factorization info");
}

void fem_bem_pair_atomic_budget_and_failure_cleanup()
{
    const auto u1 = laplacian(200);
    const auto u2 = laplacian(220);
    const auto singular = singular_periodic_neumann_laplacian(200);
    clear_cudss_env();

    std::shared_ptr<GpuDemagCudssDirectSolver> u1_solver;
    std::shared_ptr<GpuDemagCudssDirectSolver> u2_solver;
    GpuDemagCudssDirectStats u1_stats;
    GpuDemagCudssDirectStats u2_stats;
    GpuDemagCudssResolution resolution;
    std::string error;

    // 1. In-budget pair factorizes both matrices cleanly.
    check(try_initialize_fem_bem_cudss_pair(
              GpuDemagSolverStrategy::Auto, *u1, *u2, u1_solver, u2_solver,
              u1_stats, u2_stats, resolution, error),
          ("in-budget FEM/BEM pair must succeed: " + error).c_str());
    check(u1_solver != nullptr && u2_solver != nullptr && resolution.resolved_direct &&
              resolution.fallback_reason == GpuDemagFallbackReason::None &&
              u1_stats.factorization_started && u2_stats.factorization_started &&
              u1_stats.estimated_device_peak_bytes > 0 &&
              u2_stats.estimated_device_peak_bytes > 0,
          "in-budget FEM/BEM pair must factorize both u1 and u2");
    const uint64_t peak_1 = static_cast<uint64_t>(u1_stats.estimated_device_peak_bytes);
    const uint64_t stable_1 = u1_stats.estimated_device_stable_bytes > 0
        ? static_cast<uint64_t>(u1_stats.estimated_device_stable_bytes)
        : 0u;
    const uint64_t peak_2 = static_cast<uint64_t>(u2_stats.estimated_device_peak_bytes);
    const uint64_t combined_peak = std::max(peak_1, stable_1 + peak_2);
    check(static_cast<uint64_t>(resolution.estimated_device_peak_bytes) == combined_peak,
          "pair resolution must record max(peak_1, stable_1 + peak_2)");
    u1_solver.reset();
    u2_solver.reset();

    // 2. Boundary cap where u1 fits alone (peak_1 <= budget), but
    //    stable_1 + peak_2 > budget: neither factorization may start!
    check(combined_peak > peak_1,
          "test fixture must have combined pair peak strictly above u1 peak alone");
    const std::string boundary_cap = std::to_string(peak_1);
    check(setenv(kDemagCudssDeviceBudgetCapEnv, boundary_cap.c_str(), 1) == 0,
          "boundary cap must be settable");

    // Sanity check: u1 alone fits under boundary_cap.
    GpuDemagCudssResolution single_resolution;
    check(try_initialize_demag_cudss_direct(
              GpuDemagSolverStrategy::Auto, *u1, u1_solver, u1_stats, single_resolution, error) &&
              u1_solver != nullptr && single_resolution.resolved_direct,
          "u1 alone must fit under the boundary cap");
    u1_solver.reset();

    // Under Auto, the pair must fall back atomically with neither factorization started.
    error.clear();
    check(try_initialize_fem_bem_cudss_pair(
              GpuDemagSolverStrategy::Auto, *u1, *u2, u1_solver, u2_solver,
              u1_stats, u2_stats, resolution, error),
          ("boundary-capped FEM/BEM pair under Auto must fall back cleanly: " + error).c_str());
    check(u1_solver == nullptr && u2_solver == nullptr && !resolution.resolved_direct &&
              resolution.fallback_reason == GpuDemagFallbackReason::CudssFactorExceedsVramBudget &&
              !u1_stats.factorization_started && !u2_stats.factorization_started,
          "boundary-capped FEM/BEM pair under Auto must leave both handles null before factorization");

    // Under forced Cudss, the pair must fail hard with neither factorization started.
    error.clear();
    check(!try_initialize_fem_bem_cudss_pair(
              GpuDemagSolverStrategy::Cudss, *u1, *u2, u1_solver, u2_solver,
              u1_stats, u2_stats, resolution, error),
          "boundary-capped FEM/BEM pair under Cudss must fail hard");
    check(u1_solver == nullptr && u2_solver == nullptr &&
              !u1_stats.factorization_started && !u2_stats.factorization_started &&
              contains(error, "estimated device peak of") &&
              contains(error, "device budget of"),
          "boundary-capped FEM/BEM pair under Cudss must fail without leaking u1");
    clear_cudss_env();

    // 3. Atomic failure cleanup: if u1 factorizes and u2 fails (non-SPD),
    //    u1_solver must be destroyed and returned null.
    error.clear();
    check(!try_initialize_fem_bem_cudss_pair(
              GpuDemagSolverStrategy::Auto, *u1, *singular, u1_solver, u2_solver,
              u1_stats, u2_stats, resolution, error),
          "FEM/BEM pair with non-SPD u2 must fail closed even under Auto");
    check(u1_solver == nullptr && u2_solver == nullptr && !resolution.resolved_direct,
          "FEM/BEM pair failure on u2 must destroy u1_solver atomically");
}

// 2D 5-point Dirichlet Laplacian (nx x ny) with non-trivial Cholesky fill-in.
std::unique_ptr<mfem::SparseMatrix> laplacian_2d(int nx, int ny)
{
    const int n = nx * ny;
    auto matrix = std::make_unique<mfem::SparseMatrix>(n, n);
    for (int iy = 0; iy < ny; ++iy) {
        for (int ix = 0; ix < nx; ++ix) {
            const int row = iy * nx + ix;
            matrix->Add(row, row, 4.0);
            if (ix > 0)      matrix->Add(row, row - 1, -1.0);
            if (ix + 1 < nx) matrix->Add(row, row + 1, -1.0);
            if (iy > 0)      matrix->Add(row, row - nx, -1.0);
            if (iy + 1 < ny) matrix->Add(row, row + nx, -1.0);
        }
    }
    matrix->Finalize();
    return matrix;
}

void deterministic_mode_reproduces_120_solves_bitwise()
{
    if (!demag_cudss_deterministic_mode_supported()) {
        std::printf("SKIP: cuDSS deterministic mode test requires cuDSS >= 0.7\n");
        return;
    }
    constexpr int nx = 20;
    constexpr int ny = 20;
    constexpr int n = nx * ny;
    constexpr int steps = 120;
    const auto matrix = laplacian_2d(nx, ny);
    clear_cudss_env();

    // Malformed deterministic env must fail closed even on CgAmg strategy.
    check(setenv(kDemagCudssDeterministicEnv, "bogus", 1) == 0, "set bad det env");
    {
        std::shared_ptr<GpuDemagCudssDirectSolver> bad_solver;
        GpuDemagCudssDirectStats bad_stats;
        GpuDemagCudssResolution bad_res;
        std::string bad_error;
        check(!try_initialize_demag_cudss_direct(
                  GpuDemagSolverStrategy::CgAmg, *matrix, bad_solver, bad_stats, bad_res, bad_error) &&
                  contains(bad_error, kDemagCudssDeterministicEnv),
              "malformed FULLMAG_FEM_DEMAG_CUDSS_DETERMINISTIC must fail closed on all strategies");
    }

    // Two independent deterministic cuDSS runs across 120 chained solves must match bit-for-bit.
    check(setenv(kDemagCudssDeterministicEnv, "1", 1) == 0, "enable deterministic mode");
    auto run_chain = [&]() -> std::vector<double> {
        std::shared_ptr<GpuDemagCudssDirectSolver> solver;
        GpuDemagCudssDirectStats stats;
        GpuDemagCudssResolution resolution;
        std::string error;
        check(try_initialize_demag_cudss_direct(
                  GpuDemagSolverStrategy::Cudss, *matrix, solver, stats, resolution, error),
              ("deterministic cuDSS init must succeed: " + error).c_str());
        check(solver != nullptr && stats.deterministic_mode && resolution.deterministic_mode,
              "deterministic cuDSS must record deterministic_mode=true");

        double *d_b = nullptr;
        double *d_x = nullptr;
        check(cudaMalloc(reinterpret_cast<void **>(&d_b), n * sizeof(double)) == cudaSuccess &&
                  cudaMalloc(reinterpret_cast<void **>(&d_x), n * sizeof(double)) == cudaSuccess,
              "deterministic test vectors must allocate");

        std::vector<double> b(n, 0.0);
        std::vector<double> x(n, 0.0);
        for (int i = 0; i < n; ++i) {
            b[static_cast<size_t>(i)] = std::sin(0.07 * static_cast<double>(i + 1));
        }

        for (int step = 0; step < steps; ++step) {
            check(cudaMemcpy(d_b, b.data(), n * sizeof(double), cudaMemcpyHostToDevice) == cudaSuccess,
                  "upload RHS");
            check(solve_demag_cudss_direct(*solver, nullptr, d_b, d_x, error),
                  ("deterministic solve must succeed: " + error).c_str());
            check(cudaDeviceSynchronize() == cudaSuccess &&
                      cudaMemcpy(x.data(), d_x, n * sizeof(double), cudaMemcpyDeviceToHost) == cudaSuccess,
                  "download solution");
            double norm = 0.0;
            for (double v : x) {
                norm += v * v;
            }
            norm = std::sqrt(std::max(norm, 1.0e-30));
            for (int i = 0; i < n; ++i) {
                b[static_cast<size_t>(i)] =
                    x[static_cast<size_t>(i)] / norm +
                    0.1 * std::cos(0.03 * static_cast<double>(i + step));
            }
        }
        cudaFree(d_b);
        cudaFree(d_x);
        return x;
    };

    const std::vector<double> run_a = run_chain();
    const std::vector<double> run_b = run_chain();
    check(std::memcmp(run_a.data(), run_b.data(), n * sizeof(double)) == 0,
          "two independent cuDSS deterministic runs must match bit-for-bit after 120 solves");
    std::printf("cuDSS deterministic mode: 120-solve 20x20 chain bit-identical PASS\n");
    clear_cudss_env();
}

#endif

} // namespace

int main()
{
    budget_keeps_the_larger_margin_and_only_lowers_with_a_cap();
    strategy_env_precedence_and_validation();
    factor_fit_check_names_the_estimate_and_the_budget();
    deterministic_mode_env_validation();
    always_solve_env_validation();
#if FULLMAG_FEM_CUDSS_POISSON_ENABLED
    in_budget_factor_solves_and_capped_budget_rejects_after_analysis();
    three_state_strategy_fallback_and_singular_rejection();
    fem_bem_pair_atomic_budget_and_failure_cleanup();
    deterministic_mode_reproduces_120_solves_bitwise();
#endif
#if FULLMAG_FEM_CUDSS_POISSON_ENABLED && defined(MFEM_USE_MPI)
    fp32_factor_refines_against_the_original_fp64_matrix();
#else
    const char *required = std::getenv("FULLMAG_CUDSS_POISSON_REQUIRE_CUDA");
    check(!required || std::strcmp(required, "1") != 0,
          "GPU refinement contract requires cuDSS and MFEM MPI");
    std::printf("SKIP: mixed cuDSS contract needs a FEM GPU build with cuDSS and MFEM MPI\n");
#endif
    std::printf("FEM cuDSS Poisson budget contract PASS\n");
    return 0;
}
