/*
 * Contract test for the GPU-resident CUDA-Graph batched PCG + BoomerAMG V-cycle
 * solver (Issue #584 Finding 4).
 *
 * Host environment parsing tests always run. On CUDA + MFEM MPI builds, also
 * builds a 3D SPD Poisson Laplacian, verifies CUDA Graph capture, checks exact
 * FP64 parity against legacy HYPRE PCG (cold start, warm start, zero RHS),
 * verifies bit-identical determinism across repeated solves, and checks the
 * FULLMAG_FEM_DEMAG_GPU_HYPRE_PCG_GRAPH=off opt-out fallback.
 */

#include "gpu/cuda/demag_poisson/hypre_pcg_graph_solver.hpp"

#include <algorithm>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <memory>
#include <string>
#include <vector>

#if FULLMAG_HAS_MFEM_STACK
#include <mfem.hpp>
#endif

#if FULLMAG_HAS_CUDA_RUNTIME && FULLMAG_HAS_MFEM_STACK && defined(MFEM_USE_MPI)
#include "context.hpp"
#include "gpu/cuda/demag_poisson/hypre_device_solver.hpp"
#include "gpu/cuda/demag_poisson/hypre_stream_interop.hpp"
#include "gpu/cuda/demag_poisson/operators.hpp"
#include <cuda_runtime.h>
#endif

namespace {

using namespace fullmag::fem;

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

void env_parsing_and_validation()
{
    bool enabled = false;
    std::string error;

    for (const char *on_val : {static_cast<const char *>(nullptr), "", "  ", "auto", "ON", "1", "true", "Yes"}) {
        enabled = false;
        error.clear();
        check(resolve_demag_gpu_hypre_pcg_graph_mode(on_val, enabled, error) && enabled,
              "unset/auto/on/1/true/yes must enable HYPRE PCG graph path");
    }
    for (const char *off_val : {"off", "OFF", "0", "false", " no "}) {
        enabled = true;
        error.clear();
        check(resolve_demag_gpu_hypre_pcg_graph_mode(off_val, enabled, error) && !enabled,
              "off/0/false/no must disable HYPRE PCG graph path");
    }
    for (const char *bad_val : {"maybe", "2", "graph", "legacy"}) {
        error.clear();
        check(!resolve_demag_gpu_hypre_pcg_graph_mode(bad_val, enabled, error),
              "malformed graph mode env must fail closed");
        check(contains(error, kDemagGpuHyprePcgGraphEnv),
              "malformed graph mode error must name env var");
    }

    int batch = 0;
    check(resolve_demag_gpu_hypre_pcg_graph_batch_size(nullptr, batch, error) &&
              batch == kDefaultDemagGpuPcgGraphBatchSize,
          "unset batch env must default to 8");
    check(resolve_demag_gpu_hypre_pcg_graph_batch_size(" 12 ", batch, error) && batch == 12,
          "valid batch env must parse");
    check(resolve_demag_gpu_hypre_pcg_graph_batch_size("1", batch, error) && batch == 1,
          "batch size 1 must parse");
    check(resolve_demag_gpu_hypre_pcg_graph_batch_size("32", batch, error) && batch == 32,
          "batch size 32 must parse");
    for (const char *bad_batch : {"0", "-1", "33", "abc", "8x"}) {
        error.clear();
        check(!resolve_demag_gpu_hypre_pcg_graph_batch_size(bad_batch, batch, error),
              "out-of-range or malformed batch size must fail closed");
        check(contains(error, kDemagGpuPcgGraphBatchEnv),
              "malformed batch size error must name env var");
    }
}

#if FULLMAG_HAS_CUDA_RUNTIME && FULLMAG_HAS_MFEM_STACK && defined(MFEM_USE_MPI)

void clear_pcg_graph_env()
{
    check(unsetenv(kDemagGpuHyprePcgGraphEnv) == 0, "graph mode env must be clearable");
    check(unsetenv(kDemagGpuPcgGraphBatchEnv) == 0, "graph batch env must be clearable");
    check(unsetenv(kDemagGpuPcgDiagEnv) == 0, "graph diag env must be clearable");
}

// 3D 7-point Dirichlet Laplacian on an nx x ny x nz grid (strictly SPD, multi-level AMG).
std::unique_ptr<mfem::SparseMatrix> laplacian_3d(int nx, int ny, int nz)
{
    const int n = nx * ny * nz;
    auto mat = std::make_unique<mfem::SparseMatrix>(n, n);
    auto idx = [=](int ix, int iy, int iz) {
        return (iz * ny + iy) * nx + ix;
    };
    for (int iz = 0; iz < nz; ++iz) {
        for (int iy = 0; iy < ny; ++iy) {
            for (int ix = 0; ix < nx; ++ix) {
                const int row = idx(ix, iy, iz);
                mat->Add(row, row, 6.0);
                if (ix > 0)      mat->Add(row, idx(ix - 1, iy, iz), -1.0);
                if (ix + 1 < nx) mat->Add(row, idx(ix + 1, iy, iz), -1.0);
                if (iy > 0)      mat->Add(row, idx(ix, iy - 1, iz), -1.0);
                if (iy + 1 < ny) mat->Add(row, idx(ix, iy + 1, iz), -1.0);
                if (iz > 0)      mat->Add(row, idx(ix, iy, iz - 1), -1.0);
                if (iz + 1 < nz) mat->Add(row, idx(ix, iy, iz + 1), -1.0);
            }
        }
    }
    mat->Finalize();
    return mat;
}

double relative_l2_diff(const std::vector<double> &a, const std::vector<double> &b)
{
    double diff_sq = 0.0;
    double norm_sq = 0.0;
    for (size_t i = 0; i < a.size(); ++i) {
        const double d = a[i] - b[i];
        diff_sq += d * d;
        norm_sq += b[i] * b[i];
    }
    return norm_sq > 0.0 ? std::sqrt(diff_sq / norm_sq) : std::sqrt(diff_sq);
}

void gpu_pcg_graph_parity_determinism_and_opt_out()
{
    int device_count = 0;
    if (cudaGetDeviceCount(&device_count) != cudaSuccess || device_count <= 0) {
        std::printf("SKIP: GPU PCG graph parity test requires a CUDA device\n");
        return;
    }

    constexpr int nx = 16;
    constexpr int ny = 16;
    constexpr int nz = 8;
    constexpr int n = nx * ny * nz;
    const auto op = laplacian_3d(nx, ny, nz);

    clear_pcg_graph_env();

    Context ctx;
    ctx.demag.solver.solver = FULLMAG_FEM_LINEAR_SOLVER_CG;
    ctx.demag.solver.preconditioner = FULLMAG_FEM_PRECONDITIONER_AMG;
    ctx.demag.solver.relative_tolerance = 1.0e-12;
    ctx.demag.solver.has_absolute_tolerance = 0;
    ctx.demag.solver.absolute_tolerance = 0.0;
    ctx.demag.solver.max_iterations = 500;
    ctx.demag.solver.print_level = 0;
    ctx.demag.amg_policy.relax_type = 18;
    ctx.demag.amg_policy.coarsening = 8;
    ctx.demag.amg_policy.interpolation = 6;
    ctx.demag.amg_policy.aggressive_coarsening = 1;
    ctx.poisson_demag.gpu_solver_strategy = GpuDemagSolverStrategy::CgAmg;
    ctx.poisson_demag.poisson_bc_op = op.get();
    ctx.gpu_state.device.demag_poisson.scalar_dof_count = static_cast<uint64_t>(n);
    ctx.gpu_state.device.demag_poisson.full_scalar_dof_count = static_cast<uint64_t>(n);

    double *d_b = nullptr;
    double *d_x = nullptr;
    check(cudaMalloc(reinterpret_cast<void **>(&d_b), n * sizeof(double)) == cudaSuccess &&
              cudaMalloc(reinterpret_cast<void **>(&d_x), n * sizeof(double)) == cudaSuccess,
          "GPU PCG graph fixture must allocate device vectors");
    ctx.gpu_state.device.demag_poisson.poisson_rhs = d_b;
    ctx.gpu_state.device.demag_poisson.poisson_solution = d_x;

    // 1. Initialize with graph PCG enabled (default).
    {
        GpuDemagPoissonWorkspace workspace;
        std::string error;
        check(initialize_demag_poisson_hypre_device_solver(ctx, workspace, error),
              ("initialize_demag_poisson_hypre_device_solver failed: " + error).c_str());
        check(initialize_hypre_stream_interop(workspace.stream_interop, error),
              ("initialize_hypre_stream_interop failed: " + error).c_str());
        check(workspace.pcg_graph_solver != nullptr,
              "default CG+AMG setup must activate GPU PCG graph solver");
        check(workspace.pcg_graph_stats.graph_captured,
              "GPU PCG graph solver must capture CUDA Graphs");
        check(workspace.pcg_graph_stats.num_levels >= 2,
              "3D 16x16x8 Laplacian must produce multi-level AMG hierarchy");

        // Construct exact solution x_true and RHS b = A * x_true.
        std::vector<double> x_true(n);
        for (int i = 0; i < n; ++i) {
            x_true[static_cast<size_t>(i)] =
                std::sin(0.013 * static_cast<double>(i + 1)) +
                0.25 * std::cos(0.029 * static_cast<double>(i));
        }
        std::vector<double> b_host(n, 0.0);
        {
            mfem::Vector xv(x_true.data(), n);
            mfem::Vector bv(b_host.data(), n);
            op->Mult(xv, bv);
        }
        check(cudaMemcpy(d_b, b_host.data(), n * sizeof(double), cudaMemcpyHostToDevice) == cudaSuccess,
              "RHS upload must succeed");
        workspace.b_par->HypreWrite();

        // Reference solve via legacy HYPRE PCG.
        check(cudaMemset(d_x, 0, n * sizeof(double)) == cudaSuccess, "zero d_x");
        workspace.x_par->HypreWrite();
        check(prepare_demag_poisson_hypre_device_solver_apply(ctx, workspace, true, error),
              "prepare legacy HYPRE solve");
        workspace.solver->Mult(*workspace.b_par, *workspace.x_par);
        check(cudaStreamSynchronize(workspace.stream_interop.hypre_stream) == cudaSuccess,
              "sync legacy HYPRE solve");
        std::vector<double> x_hypre(n, 0.0);
        check(cudaMemcpy(x_hypre.data(), d_x, n * sizeof(double), cudaMemcpyDeviceToHost) == cudaSuccess,
              "download legacy HYPRE solution");
        int hypre_iters = 0;
        double hypre_res = 0.0;
        bool hypre_conv = false;
        read_demag_poisson_hypre_solver_stats(ctx, workspace, hypre_iters, hypre_res, hypre_conv);
        check(hypre_conv && hypre_iters > 0, "legacy HYPRE PCG must converge");

        // Cold-start graph PCG solve #1 (starting from dirty d_x to prove zero_initial_guess works).
        GpuDemagHyprePcgGraphSolveResult res1{};
        check(solve_demag_hypre_pcg_graph(
                  *workspace.pcg_graph_solver,
                  workspace.stream_interop.hypre_stream,
                  d_b,
                  d_x,
                  1.0e-13,
                  0.0,
                  500,
                  true,
                  res1,
                  error),
              ("graph PCG cold solve #1 failed: " + error).c_str());
        check(res1.converged && res1.iterations > 0 && res1.relative_residual <= 1.0e-13,
              "graph PCG cold solve #1 must converge to 1e-13");
        const uint64_t max_expected_launches =
            static_cast<uint64_t>((res1.iterations + workspace.pcg_graph_stats.batch_size - 1) /
                                      workspace.pcg_graph_stats.batch_size) +
            2u;
        check(res1.graph_launches <= max_expected_launches,
              "graph PCG must launch at most 1 init + ceil(iters/K) batch graphs");

        std::vector<double> x_graph1(n, 0.0);
        check(cudaMemcpy(x_graph1.data(), d_x, n * sizeof(double), cudaMemcpyDeviceToHost) == cudaSuccess,
              "download graph PCG solution #1");

        const double rel_vs_true = relative_l2_diff(x_graph1, x_true);
        const double rel_vs_hypre = relative_l2_diff(x_graph1, x_hypre);
        check(rel_vs_true < 1.0e-11, "graph PCG must match exact solution to < 1e-11");
        check(rel_vs_hypre < 1.0e-11, "graph PCG must match legacy HYPRE PCG to < 1e-11");

        // Cold-start graph PCG solve #2: must be bit-identical to solve #1.
        GpuDemagHyprePcgGraphSolveResult res2{};
        check(solve_demag_hypre_pcg_graph(
                  *workspace.pcg_graph_solver,
                  workspace.stream_interop.hypre_stream,
                  d_b,
                  d_x,
                  1.0e-13,
                  0.0,
                  500,
                  true,
                  res2,
                  error),
              ("graph PCG cold solve #2 failed: " + error).c_str());
        std::vector<double> x_graph2(n, 0.0);
        check(cudaMemcpy(x_graph2.data(), d_x, n * sizeof(double), cudaMemcpyDeviceToHost) == cudaSuccess,
              "download graph PCG solution #2");
        check(res2.iterations == res1.iterations &&
                  std::memcmp(x_graph1.data(), x_graph2.data(), n * sizeof(double)) == 0,
              "repeated graph PCG solves must be bit-identical");

        // Warm-start solve from exact converged iterate must converge in 0 iterations.
        GpuDemagHyprePcgGraphSolveResult res_warm{};
        check(solve_demag_hypre_pcg_graph(
                  *workspace.pcg_graph_solver,
                  workspace.stream_interop.hypre_stream,
                  d_b,
                  d_x,
                  1.0e-13,
                  0.0,
                  500,
                  false,
                  res_warm,
                  error),
              ("graph PCG warm solve failed: " + error).c_str());
        check(res_warm.converged && res_warm.iterations == 0,
              "warm-started graph PCG from converged solution must finish in 0 iterations");

        // Zero-RHS edge case must return exact zero vector in 0 iterations.
        check(cudaMemset(d_b, 0, n * sizeof(double)) == cudaSuccess, "zero d_b");
        GpuDemagHyprePcgGraphSolveResult res_zero{};
        check(solve_demag_hypre_pcg_graph(
                  *workspace.pcg_graph_solver,
                  workspace.stream_interop.hypre_stream,
                  d_b,
                  d_x,
                  1.0e-13,
                  0.0,
                  500,
                  false,
                  res_zero,
                  error),
              ("graph PCG zero-RHS solve failed: " + error).c_str());
        std::vector<double> x_zero(n, 1.0);
        check(cudaMemcpy(x_zero.data(), d_x, n * sizeof(double), cudaMemcpyDeviceToHost) == cudaSuccess,
              "download zero-RHS solution");
        double max_zero_entry = 0.0;
        for (double v : x_zero) {
            max_zero_entry = std::max(max_zero_entry, std::fabs(v));
        }
        check(res_zero.converged && res_zero.iterations == 0 && max_zero_entry == 0.0,
              "zero-RHS graph PCG solve must return exact zero vector in 0 iterations");

        std::printf(
            "GPU PCG graph parity: levels=%d hypre_iters=%d graph_iters=%d "
            "graph_launches=%llu syncs=%llu rel_err_true=%.3e rel_err_hypre=%.3e\n",
            workspace.pcg_graph_stats.num_levels,
            hypre_iters,
            res1.iterations,
            static_cast<unsigned long long>(res1.graph_launches),
            static_cast<unsigned long long>(res1.host_syncs),
            rel_vs_true,
            rel_vs_hypre);

        destroy_demag_poisson_operators(workspace);
    }

    // 2. Opt-out toggle FULLMAG_FEM_DEMAG_GPU_HYPRE_PCG_GRAPH=off must cleanly bypass graph path.
    check(setenv(kDemagGpuHyprePcgGraphEnv, "off", 1) == 0, "set graph opt-out env");
    {
        GpuDemagPoissonWorkspace workspace;
        std::string error;
        check(initialize_demag_poisson_hypre_device_solver(ctx, workspace, error),
              ("opt-out initialize failed: " + error).c_str());
        check(workspace.pcg_graph_solver == nullptr && workspace.solver != nullptr,
              "opt-out toggle must leave pcg_graph_solver null and legacy solver active");
        destroy_demag_poisson_operators(workspace);
    }
    clear_pcg_graph_env();

    cudaFree(d_b);
    cudaFree(d_x);
}
#endif

} // namespace

int main()
{
    env_parsing_and_validation();
#if FULLMAG_HAS_CUDA_RUNTIME && FULLMAG_HAS_MFEM_STACK && defined(MFEM_USE_MPI)
    gpu_pcg_graph_parity_determinism_and_opt_out();
#else
    std::printf("SKIP: GPU PCG graph parity part needs CUDA + MFEM MPI build\n");
#endif
    std::printf("FEM HYPRE PCG graph contract PASS\n");
    return 0;
}
