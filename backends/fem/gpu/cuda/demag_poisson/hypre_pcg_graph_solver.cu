/*
 * GPU-resident CUDA-Graph batched PCG + BoomerAMG V-cycle kernels and executor
 * for strict FEM GPU Poisson demag (Issue #584 Finding 4).
 *
 * Pure CUDA translation unit (no HYPRE/MPI/MFEM headers). All FP64 reductions
 * and CSR operations use strictly deterministic per-row/per-block ordering and
 * run in device pointer mode inside captured CUDA Graphs (init + K-iter batch),
 * reducing ~16k-18k/step host-submitted CUDA launches to ~20 graph launches/step.
 */

#include "gpu/cuda/demag_poisson/hypre_pcg_graph_solver.hpp"

#include <cub/cub.cuh>
#include <cuda_runtime.h>

#include <algorithm>
#include <cfloat>
#include <cmath>
#include <cstdio>
#include <cstring>
#include <limits>
#include <new>
#include <string>
#include <utility>
#include <vector>

namespace fullmag::fem {

namespace {

constexpr int kPcgBlockSize = 256;
constexpr int kPcgMaxRedBlocks = 256;
static_assert(
    kPcgMaxRedBlocks <= kPcgBlockSize,
    "Finalize reduction block must cover every partial reduction block");

struct PcgDeviceState {
    const double *d_b = nullptr;
    double *d_x = nullptr;
    double rtol = 0.0;
    double atol = 0.0;
    double bi_prod = 0.0;
    double thresh_sq = 0.0;
    double gamma = 0.0;
    double sdotp = 0.0;
    double rr = 0.0;
    double alpha = 0.0;
    double beta = 0.0;
    int max_iter = 0;
    int iter = 0;
    int zero_initial_guess = 0;
    int zero_rhs_flag = 0;
    // 0 = running, 1 = converged, 2 = max_iter reached, -1 = breakdown/non-finite
    int status = 0;
};

struct LevelScratch {
    double *u_a = nullptr;
    double *u_b = nullptr;
    double *v = nullptr;
    double *f = nullptr;
};

bool cuda_check(cudaError_t rc, const char *what, std::string &error)
{
    if (rc == cudaSuccess) {
        return true;
    }
    error = std::string("GpuDemagHyprePcgGraphSolver ") + what + " failed: " +
            cudaGetErrorString(rc);
    return false;
}

int reduction_block_count(int n)
{
    const int blocks = (n + kPcgBlockSize - 1) / kPcgBlockSize;
    return std::max(1, std::min(kPcgMaxRedBlocks, blocks));
}

int row_block_count(int rows)
{
    return std::max(1, (rows + kPcgBlockSize - 1) / kPcgBlockSize);
}

// ── Deterministic FP64 Guarded CSR & AMG Kernels ────────────────────────────

__global__ void csr_spmv_guarded_kernel(
    const int *__restrict__ row_offsets,
    const int *__restrict__ col_indices,
    const double *__restrict__ values,
    const double *__restrict__ x,
    double *__restrict__ y,
    int rows,
    const PcgDeviceState *__restrict__ state)
{
    if (state->status != 0) {
        return;
    }
    const int row = blockIdx.x * blockDim.x + threadIdx.x;
    if (row >= rows) {
        return;
    }
    double acc = 0.0;
    const int begin = row_offsets[row];
    const int end = row_offsets[row + 1];
    for (int p = begin; p < end; ++p) {
        acc += values[p] * x[col_indices[p]];
    }
    y[row] = acc;
}

__global__ void csr_residual_guarded_kernel(
    const int *__restrict__ row_offsets,
    const int *__restrict__ col_indices,
    const double *__restrict__ values,
    const double *__restrict__ f,
    const double *__restrict__ u,
    double *__restrict__ v,
    int rows,
    const PcgDeviceState *__restrict__ state)
{
    if (state->status != 0) {
        return;
    }
    const int row = blockIdx.x * blockDim.x + threadIdx.x;
    if (row >= rows) {
        return;
    }
    double au = 0.0;
    const int begin = row_offsets[row];
    const int end = row_offsets[row + 1];
    for (int p = begin; p < end; ++p) {
        au += values[p] * u[col_indices[p]];
    }
    v[row] = f[row] - au;
}

__global__ void csr_prolong_add_inplace_guarded_kernel(
    const int *__restrict__ row_offsets,
    const int *__restrict__ col_indices,
    const double *__restrict__ values,
    const double *__restrict__ u_coarse,
    double *__restrict__ u_fine,
    int rows,
    const PcgDeviceState *__restrict__ state)
{
    if (state->status != 0) {
        return;
    }
    const int row = blockIdx.x * blockDim.x + threadIdx.x;
    if (row >= rows) {
        return;
    }
    double corr = 0.0;
    const int begin = row_offsets[row];
    const int end = row_offsets[row + 1];
    for (int p = begin; p < end; ++p) {
        corr += values[p] * u_coarse[col_indices[p]];
    }
    u_fine[row] += corr;
}

__global__ void csr_prolong_add_out_guarded_kernel(
    const int *__restrict__ row_offsets,
    const int *__restrict__ col_indices,
    const double *__restrict__ values,
    const double *__restrict__ u_coarse,
    const double *__restrict__ u_fine_in,
    double *__restrict__ u_fine_out,
    int rows,
    const PcgDeviceState *__restrict__ state)
{
    if (state->status != 0) {
        return;
    }
    const int row = blockIdx.x * blockDim.x + threadIdx.x;
    if (row >= rows) {
        return;
    }
    double corr = 0.0;
    const int begin = row_offsets[row];
    const int end = row_offsets[row + 1];
    for (int p = begin; p < end; ++p) {
        corr += values[p] * u_coarse[col_indices[p]];
    }
    u_fine_out[row] = u_fine_in[row] + corr;
}

__global__ void l1_jacobi_zero_guarded_kernel(
    const double *__restrict__ f,
    const double *__restrict__ l1_norms,
    double relax_weight,
    double *__restrict__ u_out,
    int rows,
    const PcgDeviceState *__restrict__ state)
{
    if (state->status != 0) {
        return;
    }
    const int row = blockIdx.x * blockDim.x + threadIdx.x;
    if (row >= rows) {
        return;
    }
    const double d = l1_norms[row];
    u_out[row] = (d != 0.0) ? ((relax_weight * f[row]) / d) : 0.0;
}

__global__ void l1_jacobi_step_guarded_kernel(
    const int *__restrict__ row_offsets,
    const int *__restrict__ col_indices,
    const double *__restrict__ values,
    const double *__restrict__ f,
    const double *__restrict__ l1_norms,
    double relax_weight,
    const double *__restrict__ u_in,
    double *__restrict__ u_out,
    int rows,
    const PcgDeviceState *__restrict__ state)
{
    if (state->status != 0) {
        return;
    }
    const int row = blockIdx.x * blockDim.x + threadIdx.x;
    if (row >= rows) {
        return;
    }
    double au = 0.0;
    const int begin = row_offsets[row];
    const int end = row_offsets[row + 1];
    for (int p = begin; p < end; ++p) {
        au += values[p] * u_in[col_indices[p]];
    }
    const double d = l1_norms[row];
    u_out[row] = (d != 0.0) ? (u_in[row] + (relax_weight * (f[row] - au)) / d) : u_in[row];
}

__global__ void zero_vec_guarded_kernel(
    double *__restrict__ u,
    int rows,
    const PcgDeviceState *__restrict__ state)
{
    if (state->status != 0) {
        return;
    }
    const int row = blockIdx.x * blockDim.x + threadIdx.x;
    if (row < rows) {
        u[row] = 0.0;
    }
}

// ── Deterministic FP64 PCG Init & Iteration Kernels ─────────────────────────

__global__ void pcg_init_r_norms_blocks_kernel(
    const int *__restrict__ row_offsets,
    const int *__restrict__ col_indices,
    const double *__restrict__ values,
    double *__restrict__ d_r,
    double *__restrict__ partials_bb,
    double *__restrict__ partials_rr,
    int n,
    const PcgDeviceState *__restrict__ state)
{
    const double *__restrict__ b = state->d_b;
    double *__restrict__ x = state->d_x;
    const int zero_guess = state->zero_initial_guess;

    double local_bb = 0.0;
    double local_rr = 0.0;
    const int stride = gridDim.x * blockDim.x;
    for (int row = blockIdx.x * blockDim.x + threadIdx.x; row < n; row += stride) {
        const double bi = b[row];
        double ri = bi;
        if (zero_guess != 0) {
            x[row] = 0.0;
        } else {
            double ax = 0.0;
            const int begin = row_offsets[row];
            const int end = row_offsets[row + 1];
            for (int p = begin; p < end; ++p) {
                ax += values[p] * x[col_indices[p]];
            }
            ri = bi - ax;
        }
        d_r[row] = ri;
        local_bb += bi * bi;
        local_rr += ri * ri;
    }

    using BlockReduce = cub::BlockReduce<double, kPcgBlockSize>;
    __shared__ typename BlockReduce::TempStorage storage;
    const double block_bb = BlockReduce(storage).Sum(local_bb);
    __syncthreads();
    const double block_rr = BlockReduce(storage).Sum(local_rr);
    if (threadIdx.x == 0) {
        partials_bb[blockIdx.x] = block_bb;
        partials_rr[blockIdx.x] = block_rr;
    }
}

__global__ void pcg_init_norms_finalize_kernel(
    const double *__restrict__ partials_bb,
    const double *__restrict__ partials_rr,
    int num_blocks,
    PcgDeviceState *__restrict__ state)
{
    const double local_bb = (threadIdx.x < num_blocks) ? partials_bb[threadIdx.x] : 0.0;
    const double local_rr = (threadIdx.x < num_blocks) ? partials_rr[threadIdx.x] : 0.0;

    using BlockReduce = cub::BlockReduce<double, kPcgBlockSize>;
    __shared__ typename BlockReduce::TempStorage storage;
    const double bi_prod = BlockReduce(storage).Sum(local_bb);
    __syncthreads();
    const double rr = BlockReduce(storage).Sum(local_rr);

    if (threadIdx.x == 0) {
        state->bi_prod = bi_prod;
        state->rr = rr;
        state->iter = 0;
        state->zero_rhs_flag = 0;
        if (!isfinite(bi_prod) || !isfinite(rr)) {
            state->status = -1;
            return;
        }
        if (bi_prod == 0.0) {
            state->rr = 0.0;
            state->zero_rhs_flag = 1;
            state->status = 1;
            return;
        }
        const double rel_sq = state->rtol * state->rtol * bi_prod;
        const double abs_sq = state->atol * state->atol;
        state->thresh_sq = (rel_sq >= abs_sq) ? rel_sq : abs_sq;
        if (rr <= state->thresh_sq) {
            state->status = 1;
            return;
        }
        if (state->max_iter <= 0) {
            state->status = 2;
            return;
        }
        state->status = 0;
    }
}

__global__ void pcg_zero_x_on_zero_rhs_kernel(
    int n,
    const PcgDeviceState *__restrict__ state)
{
    if (state->zero_rhs_flag == 0) {
        return;
    }
    const int row = blockIdx.x * blockDim.x + threadIdx.x;
    if (row < n) {
        state->d_x[row] = 0.0;
    }
}

__global__ void pcg_init_p_gamma_blocks_kernel(
    const double *__restrict__ d_r,
    const double *__restrict__ d_z,
    double *__restrict__ d_p,
    double *__restrict__ partials,
    int n,
    const PcgDeviceState *__restrict__ state)
{
    if (state->status != 0) {
        return;
    }
    double local = 0.0;
    const int stride = gridDim.x * blockDim.x;
    for (int row = blockIdx.x * blockDim.x + threadIdx.x; row < n; row += stride) {
        const double zi = d_z[row];
        d_p[row] = zi;
        local += d_r[row] * zi;
    }
    using BlockReduce = cub::BlockReduce<double, kPcgBlockSize>;
    __shared__ typename BlockReduce::TempStorage storage;
    const double block_sum = BlockReduce(storage).Sum(local);
    if (threadIdx.x == 0) {
        partials[blockIdx.x] = block_sum;
    }
}

__global__ void pcg_init_gamma_finalize_kernel(
    const double *__restrict__ partials,
    int num_blocks,
    PcgDeviceState *__restrict__ state)
{
    if (state->status != 0) {
        return;
    }
    const double local = (threadIdx.x < num_blocks) ? partials[threadIdx.x] : 0.0;
    using BlockReduce = cub::BlockReduce<double, kPcgBlockSize>;
    __shared__ typename BlockReduce::TempStorage storage;
    const double gamma = BlockReduce(storage).Sum(local);
    if (threadIdx.x == 0) {
        if (!isfinite(gamma) || !(gamma > 0.0)) {
            state->status = -1;
            return;
        }
        state->gamma = gamma;
    }
}

__global__ void pcg_dot_blocks_kernel(
    const double *__restrict__ a,
    const double *__restrict__ b,
    double *__restrict__ partials,
    int n,
    const PcgDeviceState *__restrict__ state)
{
    if (state->status != 0) {
        return;
    }
    double local = 0.0;
    const int stride = gridDim.x * blockDim.x;
    for (int row = blockIdx.x * blockDim.x + threadIdx.x; row < n; row += stride) {
        local += a[row] * b[row];
    }
    using BlockReduce = cub::BlockReduce<double, kPcgBlockSize>;
    __shared__ typename BlockReduce::TempStorage storage;
    const double block_sum = BlockReduce(storage).Sum(local);
    if (threadIdx.x == 0) {
        partials[blockIdx.x] = block_sum;
    }
}

__global__ void pcg_alpha_finalize_kernel(
    const double *__restrict__ partials,
    int num_blocks,
    PcgDeviceState *__restrict__ state)
{
    if (state->status != 0) {
        return;
    }
    const double local = (threadIdx.x < num_blocks) ? partials[threadIdx.x] : 0.0;
    using BlockReduce = cub::BlockReduce<double, kPcgBlockSize>;
    __shared__ typename BlockReduce::TempStorage storage;
    const double sdotp = BlockReduce(storage).Sum(local);
    if (threadIdx.x == 0) {
        if (!isfinite(sdotp) || !(sdotp > 0.0)) {
            state->status = -1;
            return;
        }
        const double alpha = state->gamma / sdotp;
        if (!isfinite(alpha) || !(alpha >= DBL_MIN)) {
            state->status = -1;
            return;
        }
        state->sdotp = sdotp;
        state->alpha = alpha;
    }
}

__global__ void pcg_update_x_r_rr_blocks_kernel(
    const double *__restrict__ d_p,
    const double *__restrict__ d_s,
    double *__restrict__ d_r,
    double *__restrict__ partials_rr,
    int n,
    const PcgDeviceState *__restrict__ state)
{
    if (state->status != 0) {
        return;
    }
    double *__restrict__ x = state->d_x;
    const double alpha = state->alpha;
    double local_rr = 0.0;
    const int stride = gridDim.x * blockDim.x;
    for (int row = blockIdx.x * blockDim.x + threadIdx.x; row < n; row += stride) {
        x[row] += alpha * d_p[row];
        const double ri = d_r[row] - alpha * d_s[row];
        d_r[row] = ri;
        local_rr += ri * ri;
    }
    using BlockReduce = cub::BlockReduce<double, kPcgBlockSize>;
    __shared__ typename BlockReduce::TempStorage storage;
    const double block_rr = BlockReduce(storage).Sum(local_rr);
    if (threadIdx.x == 0) {
        partials_rr[blockIdx.x] = block_rr;
    }
}

__global__ void pcg_rr_check_finalize_kernel(
    const double *__restrict__ partials_rr,
    int num_blocks,
    PcgDeviceState *__restrict__ state)
{
    if (state->status != 0) {
        return;
    }
    const double local = (threadIdx.x < num_blocks) ? partials_rr[threadIdx.x] : 0.0;
    using BlockReduce = cub::BlockReduce<double, kPcgBlockSize>;
    __shared__ typename BlockReduce::TempStorage storage;
    const double rr = BlockReduce(storage).Sum(local);
    if (threadIdx.x == 0) {
        state->rr = rr;
        state->iter += 1;
        if (!isfinite(rr)) {
            state->status = -1;
            return;
        }
        if (rr <= state->thresh_sq) {
            state->status = 1;
            return;
        }
        if (state->iter >= state->max_iter) {
            state->status = 2;
            return;
        }
    }
}

__global__ void pcg_beta_finalize_kernel(
    const double *__restrict__ partials,
    int num_blocks,
    PcgDeviceState *__restrict__ state)
{
    if (state->status != 0) {
        return;
    }
    const double local = (threadIdx.x < num_blocks) ? partials[threadIdx.x] : 0.0;
    using BlockReduce = cub::BlockReduce<double, kPcgBlockSize>;
    __shared__ typename BlockReduce::TempStorage storage;
    const double gamma_new = BlockReduce(storage).Sum(local);
    if (threadIdx.x == 0) {
        if (!isfinite(gamma_new) || !(gamma_new > 0.0)) {
            state->status = -1;
            return;
        }
        const double beta = gamma_new / state->gamma;
        if (!isfinite(beta)) {
            state->status = -1;
            return;
        }
        state->gamma = gamma_new;
        state->beta = beta;
    }
}

__global__ void pcg_update_p_kernel(
    const double *__restrict__ d_z,
    double *__restrict__ d_p,
    int n,
    const PcgDeviceState *__restrict__ state)
{
    if (state->status != 0) {
        return;
    }
    const double beta = state->beta;
    const int row = blockIdx.x * blockDim.x + threadIdx.x;
    if (row < n) {
        d_p[row] = d_z[row] + beta * d_p[row];
    }
}

} // namespace

struct GpuDemagHyprePcgGraphSolver {
    GpuDemagAmgHierarchyView hierarchy;
    std::vector<LevelScratch> level_scratch;
    double *d_r = nullptr;
    double *d_p = nullptr;
    double *d_s = nullptr;
    double *d_z = nullptr;
    double *d_partials_a = nullptr;
    double *d_partials_b = nullptr;
    PcgDeviceState *d_state = nullptr;
    PcgDeviceState *h_state = nullptr;
    bool host_pinned = false;

    int num_red_blocks = 1;
    int batch_size = kDefaultDemagGpuPcgGraphBatchSize;
    bool graph_captured = false;
    cudaGraphExec_t init_graph_exec = nullptr;
    cudaGraphExec_t batch_graph_exec = nullptr;

    GpuDemagHyprePcgGraphStats stats{};

    GpuDemagHyprePcgGraphSolver() = default;
    GpuDemagHyprePcgGraphSolver(const GpuDemagHyprePcgGraphSolver &) = delete;
    GpuDemagHyprePcgGraphSolver &operator=(const GpuDemagHyprePcgGraphSolver &) = delete;

    ~GpuDemagHyprePcgGraphSolver()
    {
        if (init_graph_exec != nullptr) {
            cudaGraphExecDestroy(init_graph_exec);
        }
        if (batch_graph_exec != nullptr) {
            cudaGraphExecDestroy(batch_graph_exec);
        }
        if (h_state != nullptr) {
            if (host_pinned) {
                cudaFreeHost(h_state);
            } else {
                delete h_state;
            }
        }
        cudaFree(d_state);
        cudaFree(d_partials_a);
        cudaFree(d_partials_b);
        cudaFree(d_r);
        cudaFree(d_p);
        cudaFree(d_s);
        cudaFree(d_z);
        for (auto &lvl : level_scratch) {
            cudaFree(lvl.u_a);
            cudaFree(lvl.u_b);
            cudaFree(lvl.v);
            cudaFree(lvl.f);
        }
    }
};

namespace {

void enqueue_amg_vcycle(
    const GpuDemagHyprePcgGraphSolver &solver,
    cudaStream_t stream)
{
    const auto &h = solver.hierarchy;
    const int num_levels = static_cast<int>(h.levels.size());
    const auto *d_state = solver.d_state;

    if (num_levels == 1) {
        const auto &lvl = h.levels[0];
        const auto &sc = solver.level_scratch[0];
        const int rows = lvl.A.rows;
        const int blocks = row_block_count(rows);
        const int sweeps = std::max(1, h.coarse_sweeps);
        double *first_dst = (sweeps == 1) ? solver.d_z : sc.u_a;
        l1_jacobi_zero_guarded_kernel<<<blocks, kPcgBlockSize, 0, stream>>>(
            solver.d_r, lvl.d_l1_norms, lvl.relax_weight, first_dst, rows, d_state);
        double *u_cur = first_dst;
        for (int s = 1; s < sweeps; ++s) {
            double *u_dst = (s + 1 == sweeps)
                ? solver.d_z
                : (u_cur == sc.u_a ? sc.u_b : sc.u_a);
            l1_jacobi_step_guarded_kernel<<<blocks, kPcgBlockSize, 0, stream>>>(
                lvl.A.d_i, lvl.A.d_j, lvl.A.d_a,
                solver.d_r, lvl.d_l1_norms, lvl.relax_weight,
                u_cur, u_dst, rows, d_state);
            u_cur = u_dst;
        }
        return;
    }

    std::vector<double *> u_cur(static_cast<size_t>(num_levels), nullptr);
    std::vector<double *> u_alt(static_cast<size_t>(num_levels), nullptr);

    // Down-cycle: l = 0 .. num_levels - 2
    for (int l = 0; l + 1 < num_levels; ++l) {
        const auto &lvl = h.levels[static_cast<size_t>(l)];
        const auto &sc = solver.level_scratch[static_cast<size_t>(l)];
        const auto &sc_next = solver.level_scratch[static_cast<size_t>(l + 1)];
        const int rows = lvl.A.rows;
        const int blocks = row_block_count(rows);
        const double *f_l = (l == 0) ? solver.d_r : sc.f;

        if (h.down_sweeps <= 0) {
            zero_vec_guarded_kernel<<<blocks, kPcgBlockSize, 0, stream>>>(
                sc.u_a, rows, d_state);
            u_cur[static_cast<size_t>(l)] = sc.u_a;
            u_alt[static_cast<size_t>(l)] = sc.u_b;
            const int coarse_rows = lvl.R.rows;
            csr_spmv_guarded_kernel<<<row_block_count(coarse_rows), kPcgBlockSize, 0, stream>>>(
                lvl.R.d_i, lvl.R.d_j, lvl.R.d_a, f_l, sc_next.f, coarse_rows, d_state);
        } else {
            l1_jacobi_zero_guarded_kernel<<<blocks, kPcgBlockSize, 0, stream>>>(
                f_l, lvl.d_l1_norms, lvl.relax_weight, sc.u_a, rows, d_state);
            double *cur = sc.u_a;
            double *alt = sc.u_b;
            for (int s = 1; s < h.down_sweeps; ++s) {
                l1_jacobi_step_guarded_kernel<<<blocks, kPcgBlockSize, 0, stream>>>(
                    lvl.A.d_i, lvl.A.d_j, lvl.A.d_a,
                    f_l, lvl.d_l1_norms, lvl.relax_weight,
                    cur, alt, rows, d_state);
                std::swap(cur, alt);
            }
            u_cur[static_cast<size_t>(l)] = cur;
            u_alt[static_cast<size_t>(l)] = alt;

            csr_residual_guarded_kernel<<<blocks, kPcgBlockSize, 0, stream>>>(
                lvl.A.d_i, lvl.A.d_j, lvl.A.d_a, f_l, cur, sc.v, rows, d_state);
            const int coarse_rows = lvl.R.rows;
            csr_spmv_guarded_kernel<<<row_block_count(coarse_rows), kPcgBlockSize, 0, stream>>>(
                lvl.R.d_i, lvl.R.d_j, lvl.R.d_a, sc.v, sc_next.f, coarse_rows, d_state);
        }
    }

    // Coarsest level: c = num_levels - 1
    {
        const int c = num_levels - 1;
        const auto &lvl = h.levels[static_cast<size_t>(c)];
        const auto &sc = solver.level_scratch[static_cast<size_t>(c)];
        const int rows = lvl.A.rows;
        const int blocks = row_block_count(rows);
        const int cs = std::max(1, h.coarse_sweeps);
        l1_jacobi_zero_guarded_kernel<<<blocks, kPcgBlockSize, 0, stream>>>(
            sc.f, lvl.d_l1_norms, lvl.relax_weight, sc.u_a, rows, d_state);
        double *cur = sc.u_a;
        double *alt = sc.u_b;
        for (int s = 1; s < cs; ++s) {
            l1_jacobi_step_guarded_kernel<<<blocks, kPcgBlockSize, 0, stream>>>(
                lvl.A.d_i, lvl.A.d_j, lvl.A.d_a,
                sc.f, lvl.d_l1_norms, lvl.relax_weight,
                cur, alt, rows, d_state);
            std::swap(cur, alt);
        }
        u_cur[static_cast<size_t>(c)] = cur;
    }

    // Up-cycle: l = num_levels - 2 .. 0
    for (int l = num_levels - 2; l >= 0; --l) {
        const auto &lvl = h.levels[static_cast<size_t>(l)];
        const auto &sc = solver.level_scratch[static_cast<size_t>(l)];
        const int rows = lvl.A.rows;
        const int blocks = row_block_count(rows);
        const double *f_l = (l == 0) ? solver.d_r : sc.f;
        double *cur = u_cur[static_cast<size_t>(l)];
        double *alt = u_alt[static_cast<size_t>(l)];
        const double *coarse_u = u_cur[static_cast<size_t>(l + 1)];

        if (l == 0 && h.up_sweeps <= 0) {
            csr_prolong_add_out_guarded_kernel<<<blocks, kPcgBlockSize, 0, stream>>>(
                lvl.P.d_i, lvl.P.d_j, lvl.P.d_a,
                coarse_u, cur, solver.d_z, rows, d_state);
            continue;
        }
        csr_prolong_add_inplace_guarded_kernel<<<blocks, kPcgBlockSize, 0, stream>>>(
            lvl.P.d_i, lvl.P.d_j, lvl.P.d_a, coarse_u, cur, rows, d_state);
        for (int s = 0; s < h.up_sweeps; ++s) {
            double *dst = (l == 0 && s + 1 == h.up_sweeps) ? solver.d_z : alt;
            l1_jacobi_step_guarded_kernel<<<blocks, kPcgBlockSize, 0, stream>>>(
                lvl.A.d_i, lvl.A.d_j, lvl.A.d_a,
                f_l, lvl.d_l1_norms, lvl.relax_weight,
                cur, dst, rows, d_state);
            cur = dst;
            alt = (cur == sc.u_a) ? sc.u_b : sc.u_a;
        }
        u_cur[static_cast<size_t>(l)] = cur;
    }
}

void enqueue_pcg_init_sequence(
    const GpuDemagHyprePcgGraphSolver &solver,
    cudaStream_t stream)
{
    const auto &A0 = solver.hierarchy.levels[0].A;
    const int n = solver.hierarchy.fine_rows;
    const int n_blocks = row_block_count(n);
    const int r_blocks = solver.num_red_blocks;

    pcg_init_r_norms_blocks_kernel<<<r_blocks, kPcgBlockSize, 0, stream>>>(
        A0.d_i, A0.d_j, A0.d_a,
        solver.d_r, solver.d_partials_a, solver.d_partials_b, n, solver.d_state);
    pcg_init_norms_finalize_kernel<<<1, kPcgBlockSize, 0, stream>>>(
        solver.d_partials_a, solver.d_partials_b, r_blocks, solver.d_state);
    pcg_zero_x_on_zero_rhs_kernel<<<n_blocks, kPcgBlockSize, 0, stream>>>(
        n, solver.d_state);

    enqueue_amg_vcycle(solver, stream);

    pcg_init_p_gamma_blocks_kernel<<<r_blocks, kPcgBlockSize, 0, stream>>>(
        solver.d_r, solver.d_z, solver.d_p, solver.d_partials_a, n, solver.d_state);
    pcg_init_gamma_finalize_kernel<<<1, kPcgBlockSize, 0, stream>>>(
        solver.d_partials_a, r_blocks, solver.d_state);
}

void enqueue_pcg_batch_sequence(
    const GpuDemagHyprePcgGraphSolver &solver,
    cudaStream_t stream)
{
    const auto &A0 = solver.hierarchy.levels[0].A;
    const int n = solver.hierarchy.fine_rows;
    const int n_blocks = row_block_count(n);
    const int r_blocks = solver.num_red_blocks;

    for (int k = 0; k < solver.batch_size; ++k) {
        csr_spmv_guarded_kernel<<<n_blocks, kPcgBlockSize, 0, stream>>>(
            A0.d_i, A0.d_j, A0.d_a, solver.d_p, solver.d_s, n, solver.d_state);
        pcg_dot_blocks_kernel<<<r_blocks, kPcgBlockSize, 0, stream>>>(
            solver.d_s, solver.d_p, solver.d_partials_a, n, solver.d_state);
        pcg_alpha_finalize_kernel<<<1, kPcgBlockSize, 0, stream>>>(
            solver.d_partials_a, r_blocks, solver.d_state);

        pcg_update_x_r_rr_blocks_kernel<<<r_blocks, kPcgBlockSize, 0, stream>>>(
            solver.d_p, solver.d_s, solver.d_r, solver.d_partials_a, n, solver.d_state);
        pcg_rr_check_finalize_kernel<<<1, kPcgBlockSize, 0, stream>>>(
            solver.d_partials_a, r_blocks, solver.d_state);

        enqueue_amg_vcycle(solver, stream);

        pcg_dot_blocks_kernel<<<r_blocks, kPcgBlockSize, 0, stream>>>(
            solver.d_r, solver.d_z, solver.d_partials_a, n, solver.d_state);
        pcg_beta_finalize_kernel<<<1, kPcgBlockSize, 0, stream>>>(
            solver.d_partials_a, r_blocks, solver.d_state);
        pcg_update_p_kernel<<<n_blocks, kPcgBlockSize, 0, stream>>>(
            solver.d_z, solver.d_p, n, solver.d_state);
    }
}

bool instantiate_cuda_graph(cudaGraph_t graph, cudaGraphExec_t &exec)
{
#if defined(CUDART_VERSION) && CUDART_VERSION >= 12000
    return cudaGraphInstantiate(&exec, graph, 0) == cudaSuccess;
#else
    return cudaGraphInstantiate(&exec, graph, nullptr, nullptr, 0) == cudaSuccess;
#endif
}

template <typename Fn>
bool capture_sequence_to_graph(cudaStream_t stream, Fn &&enqueue_fn, cudaGraphExec_t &exec)
{
    exec = nullptr;
    if (cudaStreamBeginCapture(stream, cudaStreamCaptureModeThreadLocal) != cudaSuccess) {
        (void)cudaGetLastError();
        return false;
    }
    enqueue_fn(stream);
    cudaGraph_t graph = nullptr;
    const cudaError_t end_rc = cudaStreamEndCapture(stream, &graph);
    if (end_rc != cudaSuccess || graph == nullptr) {
        if (graph != nullptr) {
            cudaGraphDestroy(graph);
        }
        (void)cudaGetLastError();
        return false;
    }
    const bool ok = instantiate_cuda_graph(graph, exec);
    cudaGraphDestroy(graph);
    if (!ok) {
        exec = nullptr;
        (void)cudaGetLastError();
    }
    return ok;
}

template <typename T>
bool alloc_device(T *&ptr, size_t count, uint64_t &device_bytes, const char *what, std::string &error)
{
    ptr = nullptr;
    if (count == 0) {
        return true;
    }
    const size_t bytes = count * sizeof(T);
    if (!cuda_check(cudaMalloc(reinterpret_cast<void **>(&ptr), bytes), what, error)) {
        ptr = nullptr;
        return false;
    }
    device_bytes += static_cast<uint64_t>(bytes);
    return true;
}

} // namespace

bool create_demag_hypre_pcg_graph_solver_from_hierarchy(
    const GpuDemagAmgHierarchyView &hierarchy,
    int batch_size,
    std::shared_ptr<GpuDemagHyprePcgGraphSolver> &solver,
    GpuDemagHyprePcgGraphStats &stats,
    std::string &error)
{
    solver.reset();
    stats = GpuDemagHyprePcgGraphStats{};

    if (hierarchy.fine_rows <= 0 || hierarchy.levels.empty()) {
        error = "GpuDemagHyprePcgGraphSolver requires a non-empty hierarchy";
        return false;
    }
    if (batch_size < 1 || batch_size > kMaxDemagGpuPcgGraphBatchSize) {
        error = "GpuDemagHyprePcgGraphSolver batch size out of range";
        return false;
    }

    auto owned = std::make_shared<GpuDemagHyprePcgGraphSolver>();
    owned->hierarchy = hierarchy;
    owned->batch_size = batch_size;
    owned->num_red_blocks = reduction_block_count(hierarchy.fine_rows);

    uint64_t device_bytes = 0;
    const size_t fine_n = static_cast<size_t>(hierarchy.fine_rows);
    if (!alloc_device(owned->d_r, fine_n, device_bytes, "cudaMalloc d_r", error) ||
        !alloc_device(owned->d_p, fine_n, device_bytes, "cudaMalloc d_p", error) ||
        !alloc_device(owned->d_s, fine_n, device_bytes, "cudaMalloc d_s", error) ||
        !alloc_device(owned->d_z, fine_n, device_bytes, "cudaMalloc d_z", error) ||
        !alloc_device(owned->d_partials_a, static_cast<size_t>(kPcgMaxRedBlocks),
                      device_bytes, "cudaMalloc d_partials_a", error) ||
        !alloc_device(owned->d_partials_b, static_cast<size_t>(kPcgMaxRedBlocks),
                      device_bytes, "cudaMalloc d_partials_b", error) ||
        !alloc_device(owned->d_state, 1u, device_bytes, "cudaMalloc d_state", error)) {
        return false;
    }

    const size_t num_levels = hierarchy.levels.size();
    owned->level_scratch.resize(num_levels);
    for (size_t l = 0; l < num_levels; ++l) {
        const size_t rows = static_cast<size_t>(hierarchy.levels[l].A.rows);
        auto &sc = owned->level_scratch[l];
        if (!alloc_device(sc.u_a, rows, device_bytes, "cudaMalloc level u_a", error) ||
            !alloc_device(sc.u_b, rows, device_bytes, "cudaMalloc level u_b", error)) {
            return false;
        }
        if (l + 1 < num_levels) {
            if (!alloc_device(sc.v, rows, device_bytes, "cudaMalloc level v", error)) {
                return false;
            }
        }
        if (l > 0) {
            if (!alloc_device(sc.f, rows, device_bytes, "cudaMalloc level f", error)) {
                return false;
            }
        }
    }

    const cudaError_t host_rc = cudaHostAlloc(
        reinterpret_cast<void **>(&owned->h_state),
        sizeof(PcgDeviceState),
        cudaHostAllocDefault);
    if (host_rc == cudaSuccess) {
        owned->host_pinned = true;
        *owned->h_state = PcgDeviceState{};
    } else if (host_rc == cudaErrorMemoryAllocation) {
        (void)cudaGetLastError();
        owned->h_state = new (std::nothrow) PcgDeviceState{};
        if (owned->h_state == nullptr) {
            error = "GpuDemagHyprePcgGraphSolver host state allocation failed";
            return false;
        }
        owned->host_pinned = false;
    } else {
        return cuda_check(host_rc, "cudaHostAlloc h_state", error);
    }

    // Capture init and K-iter batch sequences on a dedicated non-blocking stream.
    // If graph capture is unavailable, fall back seamlessly to direct kernel launch.
    cudaStream_t capture_stream = nullptr;
    if (cudaStreamCreateWithFlags(&capture_stream, cudaStreamNonBlocking) == cudaSuccess) {
        const bool init_ok = capture_sequence_to_graph(
            capture_stream,
            [&](cudaStream_t s) { enqueue_pcg_init_sequence(*owned, s); },
            owned->init_graph_exec);
        const bool batch_ok = init_ok && capture_sequence_to_graph(
            capture_stream,
            [&](cudaStream_t s) { enqueue_pcg_batch_sequence(*owned, s); },
            owned->batch_graph_exec);
        cudaStreamDestroy(capture_stream);
        if (init_ok && batch_ok) {
            owned->graph_captured = true;
        } else {
            if (owned->init_graph_exec != nullptr) {
                cudaGraphExecDestroy(owned->init_graph_exec);
                owned->init_graph_exec = nullptr;
            }
            if (owned->batch_graph_exec != nullptr) {
                cudaGraphExecDestroy(owned->batch_graph_exec);
                owned->batch_graph_exec = nullptr;
            }
            owned->graph_captured = false;
        }
    } else {
        (void)cudaGetLastError();
        owned->graph_captured = false;
    }

    owned->stats.num_levels = static_cast<int>(num_levels);
    owned->stats.fine_rows = hierarchy.fine_rows;
    owned->stats.coarse_rows = hierarchy.levels.back().A.rows;
    owned->stats.batch_size = batch_size;
    owned->stats.graph_captured = owned->graph_captured;
    owned->stats.device_bytes = device_bytes;

    stats = owned->stats;
    solver = std::move(owned);
    return true;
}

bool solve_demag_hypre_pcg_graph(
    GpuDemagHyprePcgGraphSolver &solver,
    void *raw_stream,
    const double *d_b,
    double *d_x,
    double rtol,
    double atol,
    int max_iter,
    bool zero_initial_guess,
    GpuDemagHyprePcgGraphSolveResult &result,
    std::string &error)
{
    result = GpuDemagHyprePcgGraphSolveResult{};
    if (d_b == nullptr || d_x == nullptr) {
        error = "GpuDemagHyprePcgGraphSolver requires non-null device RHS and solution buffers";
        return false;
    }
    cudaStream_t stream = static_cast<cudaStream_t>(raw_stream);

    PcgDeviceState &hs = *solver.h_state;
    hs = PcgDeviceState{};
    hs.d_b = d_b;
    hs.d_x = d_x;
    hs.rtol = std::max(0.0, rtol);
    hs.atol = std::max(0.0, atol);
    hs.max_iter = std::max(0, max_iter);
    hs.zero_initial_guess = zero_initial_guess ? 1 : 0;
    hs.status = 0;

    if (!cuda_check(
            cudaMemcpyAsync(
                solver.d_state,
                solver.h_state,
                sizeof(PcgDeviceState),
                cudaMemcpyHostToDevice,
                stream),
            "upload PCG state",
            error)) {
        return false;
    }
    result.control_h2d_bytes += sizeof(PcgDeviceState);

    // Enqueue init + first K-iteration batch back-to-back before the first sync;
    // if init already converged (zero RHS or converged warm start), every kernel
    // in the batch short-circuits immediately on state->status != 0.
    if (solver.graph_captured) {
        if (!cuda_check(cudaGraphLaunch(solver.init_graph_exec, stream),
                        "launch PCG init graph", error)) {
            return false;
        }
        result.graph_launches += 1;
    } else {
        enqueue_pcg_init_sequence(solver, stream);
        if (!cuda_check(cudaGetLastError(), "enqueue PCG init sequence", error)) {
            return false;
        }
    }

    const int max_batches = (hs.max_iter <= 0)
        ? 1
        : ((hs.max_iter + solver.batch_size - 1) / solver.batch_size + 1);

    for (int batch = 0; batch < max_batches; ++batch) {
        if (solver.graph_captured) {
            if (!cuda_check(cudaGraphLaunch(solver.batch_graph_exec, stream),
                            "launch PCG batch graph", error)) {
                return false;
            }
            result.graph_launches += 1;
        } else {
            enqueue_pcg_batch_sequence(solver, stream);
            if (!cuda_check(cudaGetLastError(), "enqueue PCG batch sequence", error)) {
                return false;
            }
        }
        if (!cuda_check(
                cudaMemcpyAsync(
                    solver.h_state,
                    solver.d_state,
                    sizeof(PcgDeviceState),
                    cudaMemcpyDeviceToHost,
                    stream),
                "readback PCG state",
                error) ||
            !cuda_check(cudaStreamSynchronize(stream), "synchronize PCG batch", error)) {
            return false;
        }
        result.host_syncs += 1;
        result.control_d2h_bytes += sizeof(PcgDeviceState);

        if (hs.status != 0) {
            break;
        }
    }

    result.iterations = hs.iter;
    result.converged = (hs.status == 1);
    result.breakdown = (hs.status < 0);
    if (hs.status < 0 || !std::isfinite(hs.bi_prod) || !std::isfinite(hs.rr)) {
        result.relative_residual = std::numeric_limits<double>::quiet_NaN();
    } else if (hs.bi_prod == 0.0) {
        result.relative_residual = 0.0;
    } else {
        result.relative_residual = std::sqrt(std::max(0.0, hs.rr) / hs.bi_prod);
    }

    solver.stats.total_solves += 1;
    solver.stats.total_iterations += static_cast<uint64_t>(std::max(0, result.iterations));
    solver.stats.total_graph_launches += result.graph_launches;
    solver.stats.total_host_syncs += result.host_syncs;

    if (demag_gpu_pcg_diag_requested() &&
        (solver.stats.total_solves <= 5u || (solver.stats.total_solves % 50u) == 0u)) {
        std::fprintf(
            stderr,
            "fullmag: FEM GPU PCG graph solve #%llu: iters=%d rel_res=%.3e "
            "converged=%d graph_launches=%llu syncs=%llu h2d=%lluB d2h=%lluB\n",
            static_cast<unsigned long long>(solver.stats.total_solves),
            result.iterations,
            result.relative_residual,
            result.converged ? 1 : 0,
            static_cast<unsigned long long>(result.graph_launches),
            static_cast<unsigned long long>(result.host_syncs),
            static_cast<unsigned long long>(result.control_h2d_bytes),
            static_cast<unsigned long long>(result.control_d2h_bytes));
    }
    return true;
}

GpuDemagHyprePcgGraphStats read_demag_hypre_pcg_graph_stats(
    const GpuDemagHyprePcgGraphSolver &solver)
{
    return solver.stats;
}

} // namespace fullmag::fem
