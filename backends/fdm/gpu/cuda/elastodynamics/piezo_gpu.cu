/*
 * piezo_gpu.cu — Native CUDA FP64 Coupled 2D/3D Piezoelectricity & IDT Electrodes
 * (`fdm_gpu_cuda`, Track B1 / Gate G12).
 *
 * Strictly enforces:
 *   1. Fail-closed FP64 double precision (`piezoelectric_requires_fp64_double`).
 *   2. Exact 8-octant finite-volume permittivity quadrature + harmonic interface
 *      weighting + cell-local OpenCircuit Schur elimination (shared `piezo_common.hpp`),
 *      matching `fdm_cpu_reference` and `fdm_cpu_native_hpc` to < 1e-12.
 *   3. Zero per-step device allocations (`step_device_allocation_count == 0`):
 *      all device arrays allocated once in `elasto_set_piezo_v1` via
 *      `context_gpu_workspace_cuda_malloc`.
 *   4. Zero hot-loop full-vector D2H transfers (`hot_loop_full_vector_d2h_bytes == 0`);
 *      every transfer routed through `fullmag_fdm_receipt_cuda_memcpy[_async]`.
 *   5. Pre-factorized cuDSS SPD `K_{phi,phi}` direct solve (`CUDSS_MTYPE_SPD`)
 *      with zero-stall CUDA event stream handoff + device Jacobi-PCG fallback.
 *   6. Records `FULLMAG_FDM_OPERATOR_PIEZO_GAUSS_SOLVE` in the GPU execution receipt!
 */

#include "elastodynamics_gpu.hpp"
#include "../../../core/piezo_common.hpp"

#include <algorithm>
#include <cmath>
#include <cstdint>
#include <limits>
#include <map>
#include <queue>
#include <string>
#include <vector>

namespace fullmag {
namespace fdm {
namespace elastodynamics {

namespace {

inline void set_piezo_cuda_error(Context &ctx, const char *where, cudaError_t err) {
    ctx.last_error = std::string("fdm_gpu_cuda.piezo.") + where + ": " + cudaGetErrorString(err);
}

#if defined(FULLMAG_FDM_CUDSS_ENABLED) && FULLMAG_FDM_CUDSS_ENABLED
inline bool check_piezo_cudss(Context &ctx, const char *where, cudssStatus_t st) {
    if (st == CUDSS_STATUS_SUCCESS) return true;
    ctx.last_error = std::string("fdm_gpu_cuda.piezo.cudss.") + where +
                     ": status=" + std::to_string(static_cast<int>(st));
    return false;
}
#endif

template <typename T>
inline void piezo_free_dev(Context &ctx, T *&ptr) {
    if (ptr != nullptr) {
        context_gpu_workspace_cuda_free(ctx, ptr);
        ptr = nullptr;
    }
}

__global__ void eval_electric_bc_voltages_gpu_kernel(
    const fullmag_fdm_electric_bc_desc_v1 *__restrict__ bcs,
    uint32_t bc_count,
    const double *__restrict__ env_times,
    const double *__restrict__ env_values,
    double time_s,
    bool homogeneous,
    double *__restrict__ out_voltages)
{
    const uint32_t bi = blockIdx.x * blockDim.x + threadIdx.x;
    if (bi >= bc_count) return;
    out_voltages[bi] = homogeneous
        ? 0.0
        : piezo_common::eval_electric_bc_voltage(bcs[bi], env_times, env_values, time_s);
}

__global__ void init_rhs_phi_floating_gpu_kernel(
    uint32_t n_pcell,
    uint32_t n_float,
    const double *__restrict__ floating_charges,
    bool homogeneous,
    double *__restrict__ rhs_phi)
{
    const uint32_t i = blockIdx.x * blockDim.x + threadIdx.x;
    const uint32_t n_dof = n_pcell + n_float;
    if (i >= n_dof) return;
    if (!homogeneous && i >= n_pcell && floating_charges != nullptr) {
        rhs_phi[i] = floating_charges[i - n_pcell];
    } else {
        rhs_phi[i] = 0.0;
    }
}

__global__ void assemble_rhs_phi_cells_gpu_kernel(
    const DevicePiezoCellData *__restrict__ cells,
    uint32_t n_pcell,
    const DevicePiezoMaterial *__restrict__ mats,
    const double *__restrict__ cell_eps_voigt,
    const double *__restrict__ bc_voltages,
    double vc,
    bool homogeneous,
    double *__restrict__ rhs_phi)
{
    const uint32_t pd = blockIdx.x * blockDim.x + threadIdx.x;
    if (pd >= n_pcell) return;
    const auto &cd = cells[pd];
    const double *eps = (cell_eps_voigt != nullptr) ? &cell_eps_voigt[6u * cd.cell_idx] : nullptr;

    if (!homogeneous) {
        const double rho_f = mats[cd.mat_id].free_charge_density;
        if (rho_f != 0.0) {
            atomicAdd(&rhs_phi[cd.phi_dof], vc * rho_f);
        }
    }

    double g_dir[6] = {0.0, 0.0, 0.0, 0.0, 0.0, 0.0};
    if (!homogeneous && bc_voltages != nullptr) {
        for (uint8_t a = 0; a < cd.k_count; ++a) {
            const uint8_t s = cd.k_slots[a];
            if (cd.slot_kind[s] == piezo_common::kSlotDirichlet &&
                cd.slot_bc_idx[s] >= 0 && cd.slot_bc_weight[s] != 0.0) {
                g_dir[s] = cd.slot_dir_scale[s] * cd.slot_bc_weight[s] * bc_voltages[cd.slot_bc_idx[s]];
            }
        }
    }

    for (uint8_t a = 0; a < cd.k_count; ++a) {
        const uint8_t sa = cd.k_slots[a];
        double flux = 0.0;
        if (eps != nullptr) {
            for (int i = 0; i < 6; ++i) flux += cd.p_tilde[sa][i] * eps[i];
        }
        if (!homogeneous) {
            for (uint8_t b = 0; b < cd.k_count; ++b) {
                const uint8_t sb = cd.k_slots[b];
                if (g_dir[sb] != 0.0) flux -= cd.e_tilde[sa][sb] * g_dir[sb];
            }
        }
        const double contrib = vc * flux;
        if (contrib != 0.0) {
            if (cd.slot_d0[sa] >= 0) atomicAdd(&rhs_phi[cd.slot_d0[sa]], cd.slot_w0[sa] * contrib);
            if (cd.slot_d1[sa] >= 0) atomicAdd(&rhs_phi[cd.slot_d1[sa]], cd.slot_w1[sa] * contrib);
        }
    }
}

__global__ void zero_gauge_pinned_gpu_kernel(
    uint32_t n_dof,
    const uint8_t *__restrict__ is_gauge_pinned,
    double *__restrict__ vec)
{
    const uint32_t d = blockIdx.x * blockDim.x + threadIdx.x;
    if (d >= n_dof) return;
    if (is_gauge_pinned[d] != 0u) vec[d] = 0.0;
}

__global__ void spmv_kpp_gpu_kernel(
    uint32_t n_dof,
    const int32_t *__restrict__ row_ptr,
    const int32_t *__restrict__ col_idx,
    const double *__restrict__ vals,
    const double *__restrict__ x,
    double *__restrict__ y)
{
    const uint32_t r = blockIdx.x * blockDim.x + threadIdx.x;
    if (r >= n_dof) return;
    double acc = 0.0;
    const int32_t beg = row_ptr[r];
    const int32_t end = row_ptr[r + 1u];
    for (int32_t p = beg; p < end; ++p) {
        acc += vals[p] * x[col_idx[p]];
    }
    y[r] = acc;
}

__global__ void piezo_dot_gpu_kernel(
    uint32_t n,
    const double *__restrict__ a,
    const double *__restrict__ b,
    double *__restrict__ out_sum)
{
    __shared__ double smem[256];
    const uint32_t tid = threadIdx.x;
    const uint32_t i0 = blockIdx.x * blockDim.x + tid;
    const uint32_t stride = gridDim.x * blockDim.x;
    double loc = 0.0;
    for (uint32_t i = i0; i < n; i += stride) loc += a[i] * b[i];
    smem[tid] = loc;
    __syncthreads();
    for (uint32_t off = 128u; off > 0u; off >>= 1u) {
        if (tid < off) smem[tid] += smem[tid + off];
        __syncthreads();
    }
    if (tid == 0u) atomicAdd(out_sum, smem[0]);
}

__global__ void piezo_pcg_init_gpu_kernel(
    uint32_t n,
    const double *__restrict__ rhs,
    const double *__restrict__ diag_inv,
    double *__restrict__ x,
    double *__restrict__ r,
    double *__restrict__ z,
    double *__restrict__ p)
{
    const uint32_t i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= n) return;
    x[i] = 0.0;
    const double ri = rhs[i];
    const double zi = ri * diag_inv[i];
    r[i] = ri;
    z[i] = zi;
    p[i] = zi;
}

__global__ void piezo_pcg_update_xr_gpu_kernel(
    uint32_t n,
    double alpha,
    const double *__restrict__ p,
    const double *__restrict__ ap,
    const double *__restrict__ diag_inv,
    double *__restrict__ x,
    double *__restrict__ r,
    double *__restrict__ z)
{
    const uint32_t i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= n) return;
    x[i] += alpha * p[i];
    const double ri = r[i] - alpha * ap[i];
    r[i] = ri;
    z[i] = ri * diag_inv[i];
}

__global__ void piezo_pcg_update_p_gpu_kernel(
    uint32_t n,
    double beta,
    const double *__restrict__ z,
    double *__restrict__ p)
{
    const uint32_t i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= n) return;
    p[i] = z[i] + beta * p[i];
}

__global__ void piezo_axpy_gpu_kernel(
    uint32_t n,
    const double *__restrict__ src,
    double scale,
    double *__restrict__ dst)
{
    const uint32_t i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= n) return;
    dst[i] += scale * src[i];
}

__global__ void piezo_residual_gpu_kernel(
    uint32_t n,
    const double *__restrict__ rhs,
    const double *__restrict__ ax,
    double *__restrict__ r_out)
{
    const uint32_t i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= n) return;
    r_out[i] = rhs[i] - ax[i];
}

__global__ void piezo_saddle_gauss_row_gpu_kernel(
    uint32_t n_dof,
    const int32_t *__restrict__ row_ptr,
    const int32_t *__restrict__ col_idx,
    const double *__restrict__ vals,
    const uint8_t *__restrict__ is_gauge_pinned,
    const double *__restrict__ rhs_phi,
    const double *__restrict__ phi_in,
    double phi_scale,
    double out_scale,
    bool homogeneous,
    double *__restrict__ out_vec)
{
    const uint32_t r = blockIdx.x * blockDim.x + threadIdx.x;
    if (r >= n_dof) return;
    if (is_gauge_pinned[r] != 0u) {
        if (homogeneous && phi_in != nullptr) {
            out_vec[r] = -out_scale * phi_scale * phi_in[r];
        } else {
            out_vec[r] = 0.0;
        }
        return;
    }
    double k_phi = 0.0;
    if (phi_in != nullptr) {
        const int32_t beg = row_ptr[r];
        const int32_t end = row_ptr[r + 1u];
        for (int32_t p = beg; p < end; ++p) {
            k_phi += vals[p] * (phi_scale * phi_in[col_idx[p]]);
        }
    }
    out_vec[r] = out_scale * (rhs_phi[r] - k_phi);
}

__global__ void reconstruct_piezo_fields_gpu_kernel(
    const DevicePiezoCellData *__restrict__ cells,
    uint32_t n_pcell,
    const DevicePiezoMaterial *__restrict__ mats,
    const double *__restrict__ cell_eps_voigt,
    const double *__restrict__ phi_dofs,
    double phi_scale,
    const double *__restrict__ bc_voltages,
    double vc,
    bool homogeneous,
    bool write_observables,
    double *__restrict__ cell_phi_e,
    double *__restrict__ cell_e_field,
    double *__restrict__ cell_d_field,
    double *__restrict__ cell_sigma_piezo,
    double *__restrict__ pcell_e_elec,
    double *__restrict__ pcell_e_coup)
{
    const uint32_t pd = blockIdx.x * blockDim.x + threadIdx.x;
    if (pd >= n_pcell) return;
    const auto &cd = cells[pd];
    const uint64_t c = cd.cell_idx;
    const auto &pmat = mats[cd.mat_id];
    const double zero_eps[6] = {0.0, 0.0, 0.0, 0.0, 0.0, 0.0};
    const double *eps = (cell_eps_voigt != nullptr) ? &cell_eps_voigt[6u * c] : zero_eps;

    double g_k[6] = {0.0, 0.0, 0.0, 0.0, 0.0, 0.0};
    for (uint8_t a = 0; a < cd.k_count; ++a) {
        const uint8_t s = cd.k_slots[a];
        double gs = 0.0;
        if (phi_dofs != nullptr) {
            if (cd.slot_d0[s] >= 0) gs += cd.slot_w0[s] * (phi_scale * phi_dofs[cd.slot_d0[s]]);
            if (cd.slot_d1[s] >= 0) gs += cd.slot_w1[s] * (phi_scale * phi_dofs[cd.slot_d1[s]]);
        }
        if (!homogeneous && bc_voltages != nullptr &&
            cd.slot_kind[s] == piezo_common::kSlotDirichlet &&
            cd.slot_bc_idx[s] >= 0 && cd.slot_bc_weight[s] != 0.0) {
            gs += cd.slot_dir_scale[s] * cd.slot_bc_weight[s] * bc_voltages[cd.slot_bc_idx[s]];
        }
        g_k[a] = gs;
    }

    double e_vec[3]{}, d_vec[3]{}, sig_p[6]{};
    double e_elec_c = 0.0, e_coup_c = 0.0;
    piezo_common::reconstruct_cell_piezo_fields(
        pmat.e_voigt, pmat.eps_s, eps,
        cd.k_count, cd.k_slots, cd.oc_count, cd.oc_slots,
        cd.e6, cd.oc_from_k, cd.oc_from_eps,
        g_k, vc, e_vec, d_vec, sig_p, e_elec_c, e_coup_c);

    if (cell_sigma_piezo != nullptr) {
        for (int i = 0; i < 6; ++i) cell_sigma_piezo[6u * c + i] = sig_p[i];
    }
    if (write_observables) {
        if (cell_phi_e != nullptr) {
            cell_phi_e[c] = (phi_dofs != nullptr) ? (phi_scale * phi_dofs[cd.phi_dof]) : 0.0;
        }
        if (cell_e_field != nullptr) {
            cell_e_field[3u * c + 0u] = e_vec[0];
            cell_e_field[3u * c + 1u] = e_vec[1];
            cell_e_field[3u * c + 2u] = e_vec[2];
        }
        if (cell_d_field != nullptr) {
            cell_d_field[3u * c + 0u] = d_vec[0];
            cell_d_field[3u * c + 1u] = d_vec[1];
            cell_d_field[3u * c + 2u] = d_vec[2];
        }
        if (pcell_e_elec != nullptr) pcell_e_elec[pd] = e_elec_c;
        if (pcell_e_coup != nullptr) pcell_e_coup[pd] = e_coup_c;
    }
}

/* Single-block deterministic Kahan-Babuska reduction (zero inter-block race!) */
__global__ void reduce_piezo_scalars_deterministic_gpu_kernel(
    uint32_t n_pcell,
    uint32_t n_dof,
    const double *__restrict__ pcell_e_elec,
    const double *__restrict__ pcell_e_coup,
    const double *__restrict__ phi_dofs,
    const double *__restrict__ rhs_phi,
    const double *__restrict__ k_phi,
    double *__restrict__ out_reduce)
{
    __shared__ double s_ee[256];
    __shared__ double s_ec[256];
    __shared__ double s_maxp[256];
    __shared__ double s_res2[256];
    __shared__ double s_rhs2[256];

    const uint32_t tid = threadIdx.x;
    double ee = 0.0, ee_c = 0.0;
    double ec = 0.0, ec_c = 0.0;
    for (uint32_t i = tid; i < n_pcell; i += 256u) {
        const double v1 = pcell_e_elec[i];
        const double t1 = ee + v1;
        ee_c += (fabs(ee) >= fabs(v1)) ? ((ee - t1) + v1) : ((v1 - t1) + ee);
        ee = t1;

        const double v2 = pcell_e_coup[i];
        const double t2 = ec + v2;
        ec_c += (fabs(ec) >= fabs(v2)) ? ((ec - t2) + v2) : ((v2 - t2) + ec);
        ec = t2;
    }
    s_ee[tid] = ee + ee_c;
    s_ec[tid] = ec + ec_c;

    double mp = 0.0, r2 = 0.0, b2 = 0.0;
    for (uint32_t i = tid; i < n_dof; i += 256u) {
        const double pv = fabs(phi_dofs[i]);
        if (pv > mp) mp = pv;
        const double bi = rhs_phi[i];
        const double ri = bi - k_phi[i];
        r2 += ri * ri;
        b2 += bi * bi;
    }
    s_maxp[tid] = mp;
    s_res2[tid] = r2;
    s_rhs2[tid] = b2;
    __syncthreads();

    for (uint32_t off = 128u; off > 0u; off >>= 1u) {
        if (tid < off) {
            s_ee[tid] += s_ee[tid + off];
            s_ec[tid] += s_ec[tid + off];
            if (s_maxp[tid + off] > s_maxp[tid]) s_maxp[tid] = s_maxp[tid + off];
            s_res2[tid] += s_res2[tid + off];
            s_rhs2[tid] += s_rhs2[tid + off];
        }
        __syncthreads();
    }
    if (tid == 0u) {
        out_reduce[0] = s_ee[0];
        out_reduce[1] = s_ec[0];
        out_reduce[2] = s_maxp[0];
        out_reduce[3] = s_res2[0];
        out_reduce[4] = s_rhs2[0];
    }
}

__global__ void reduce_max_diff_pair_gpu_kernel(
    uint64_t n,
    const double *__restrict__ cur,
    const double *__restrict__ prev,
    double *__restrict__ out_pair)
{
    __shared__ double s_diff[256];
    __shared__ double s_val[256];
    const uint32_t tid = threadIdx.x;
    double md = 0.0, mv = 0.0;
    for (uint64_t i = tid; i < n; i += 256u) {
        const double c = cur[i];
        const double d = fabs(c - prev[i]);
        const double a = fabs(c);
        if (d > md) md = d;
        if (a > mv) mv = a;
    }
    s_diff[tid] = md;
    s_val[tid] = mv;
    __syncthreads();
    for (uint32_t off = 128u; off > 0u; off >>= 1u) {
        if (tid < off) {
            if (s_diff[tid + off] > s_diff[tid]) s_diff[tid] = s_diff[tid + off];
            if (s_val[tid + off] > s_val[tid]) s_val[tid] = s_val[tid + off];
        }
        __syncthreads();
    }
    if (tid == 0u) {
        out_pair[0] = s_diff[0];
        out_pair[1] = s_val[0];
    }
}

bool solve_kpp_device_pcg(
    Context &ctx,
    DevicePiezoWorkspace &pz,
    cudaStream_t stream)
{
    const uint32_t n = pz.n_dof;
    if (n == 0u) return true;
    const uint32_t threads = 256u;
    const uint32_t blocks = (n + threads - 1u) / threads;
    const uint32_t dot_blocks = std::min<uint32_t>(blocks, 128u);

    auto dot_dev = [&](const double *a, const double *b, double &out_val, const char *lbl) -> bool {
        cudaMemsetAsync(&pz.d_piezo_reduce[7], 0, sizeof(double), stream);
        piezo_dot_gpu_kernel<<<dot_blocks, threads, 0, stream>>>(n, a, b, &pz.d_piezo_reduce[7]);
        const cudaError_t ce = fullmag_fdm_receipt_cuda_memcpy_async(
            ctx, &out_val, &pz.d_piezo_reduce[7], sizeof(double), cudaMemcpyDeviceToHost, stream);
        if (ce != cudaSuccess) { set_piezo_cuda_error(ctx, lbl, ce); return false; }
        if (stream != nullptr) cudaStreamSynchronize(stream); else cudaDeviceSynchronize();
        fullmag_fdm_record_control_scalar_d2h(ctx, sizeof(double));
        fullmag_fdm_record_control_scalar_host_sync(ctx);
        return true;
    };

    double b2 = 0.0;
    if (!dot_dev(pz.d_rhs_phi, pz.d_rhs_phi, b2, "pcg.b2")) return false;
    const double rhs_norm = std::sqrt(std::max(b2, 0.0));
    if (!std::isfinite(rhs_norm)) {
        ctx.last_error = "fdm_gpu_cuda.piezo: non-finite electrostatic RHS";
        return false;
    }
    if (rhs_norm == 0.0) {
        cudaMemsetAsync(pz.d_phi_dofs, 0, static_cast<size_t>(n) * sizeof(double), stream);
        return true;
    }

    piezo_pcg_init_gpu_kernel<<<blocks, threads, 0, stream>>>(
        n, pz.d_rhs_phi, pz.d_diag_inv, pz.d_phi_dofs, pz.d_pcg_r, pz.d_pcg_z, pz.d_pcg_p);
    double rz = 0.0;
    if (!dot_dev(pz.d_pcg_r, pz.d_pcg_z, rz, "pcg.rz0")) return false;

    const double tol = std::min(pz.gauss_rel_tol > 0.0 ? pz.gauss_rel_tol : 1.0e-12, 1.0e-13);
    const double abs_tol = pz.gauss_abs_tol > 0.0 ? pz.gauss_abs_tol : 1.0e-15;
    const uint32_t max_iters = std::max<uint32_t>(4u * n + 256u, 2000u);

    for (uint32_t it = 0; it < max_iters; ++it) {
        spmv_kpp_gpu_kernel<<<blocks, threads, 0, stream>>>(
            n, pz.d_full_row_ptr, pz.d_full_col_idx, pz.d_full_vals, pz.d_pcg_p, pz.d_pcg_ap);
        double pap = 0.0;
        if (!dot_dev(pz.d_pcg_p, pz.d_pcg_ap, pap, "pcg.pap")) return false;
        if (!std::isfinite(pap) || pap <= 1.0e-300) break;
        const double alpha = rz / pap;
        piezo_pcg_update_xr_gpu_kernel<<<blocks, threads, 0, stream>>>(
            n, alpha, pz.d_pcg_p, pz.d_pcg_ap, pz.d_diag_inv,
            pz.d_phi_dofs, pz.d_pcg_r, pz.d_pcg_z);
        double r2 = 0.0;
        if (!dot_dev(pz.d_pcg_r, pz.d_pcg_r, r2, "pcg.r2")) return false;
        const double rn = std::sqrt(std::max(r2, 0.0));
        if (rn / std::max(rhs_norm, 1.0e-30) <= tol || rn <= abs_tol) break;
        double rz_new = 0.0;
        if (!dot_dev(pz.d_pcg_r, pz.d_pcg_z, rz_new, "pcg.rz")) return false;
        if (!std::isfinite(rz_new) || rz_new <= 0.0) break;
        const double beta = rz_new / std::max(rz, 1.0e-300);
        piezo_pcg_update_p_gpu_kernel<<<blocks, threads, 0, stream>>>(n, beta, pz.d_pcg_z, pz.d_pcg_p);
        rz = rz_new;
    }
    return cudaGetLastError() == cudaSuccess;
}

bool solve_kpp_device_cudss(
    Context &ctx,
    DevicePiezoWorkspace &pz,
    cudaStream_t stream)
{
#if defined(FULLMAG_FDM_CUDSS_ENABLED) && FULLMAG_FDM_CUDSS_ENABLED
    if (stream != nullptr && !ctx.adaptive_graph_capture_active) {
        cudaError_t ce = cudaEventRecord(pz.ev_pre, stream);
        if (ce == cudaSuccess) ce = cudaStreamWaitEvent(nullptr, pz.ev_pre, 0);
        if (ce != cudaSuccess) {
            set_piezo_cuda_error(ctx, "cudss.event_pre", ce);
            return false;
        }
        if (!check_piezo_cudss(ctx, "set_stream", cudssSetStream(pz.cudss_handle, nullptr)) ||
            !check_piezo_cudss(ctx, "solve", cudssExecute(pz.cudss_handle, CUDSS_PHASE_SOLVE,
                                                          pz.cudss_config, pz.cudss_data,
                                                          pz.cudss_mat_a, pz.cudss_vec_x, pz.cudss_vec_b))) {
            return false;
        }
        ce = cudaEventRecord(pz.ev_post, nullptr);
        if (ce == cudaSuccess) ce = cudaStreamWaitEvent(stream, pz.ev_post, 0);
        if (ce != cudaSuccess) {
            set_piezo_cuda_error(ctx, "cudss.event_post", ce);
            return false;
        }
        return true;
    }
    return check_piezo_cudss(ctx, "set_stream", cudssSetStream(pz.cudss_handle, stream)) &&
           check_piezo_cudss(ctx, "solve", cudssExecute(pz.cudss_handle, CUDSS_PHASE_SOLVE,
                                                        pz.cudss_config, pz.cudss_data,
                                                        pz.cudss_mat_a, pz.cudss_vec_x, pz.cudss_vec_b));
#else
    (void)pz; (void)stream;
    ctx.last_error = "fdm_gpu_cuda.piezo: cuDSS not compiled";
    return false;
#endif
}

} // namespace

void elasto_free_piezo(Context &ctx) {
    ctx.has_piezoelectricity_v1 = false;
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr) return;
    auto &pz = ws->piezo;

#if defined(FULLMAG_FDM_CUDSS_ENABLED) && FULLMAG_FDM_CUDSS_ENABLED
    if (pz.cudss_vec_x) { cudssMatrixDestroy(pz.cudss_vec_x); pz.cudss_vec_x = nullptr; }
    if (pz.cudss_vec_b) { cudssMatrixDestroy(pz.cudss_vec_b); pz.cudss_vec_b = nullptr; }
    if (pz.cudss_mat_a) { cudssMatrixDestroy(pz.cudss_mat_a); pz.cudss_mat_a = nullptr; }
    if (pz.cudss_data && pz.cudss_handle) { cudssDataDestroy(pz.cudss_handle, pz.cudss_data); pz.cudss_data = nullptr; }
    if (pz.cudss_config) { cudssConfigDestroy(pz.cudss_config); pz.cudss_config = nullptr; }
    if (pz.cudss_handle) { cudssDestroy(pz.cudss_handle); pz.cudss_handle = nullptr; }
#endif
    if (pz.ev_pre) { cudaEventDestroy(pz.ev_pre); pz.ev_pre = nullptr; }
    if (pz.ev_post) { cudaEventDestroy(pz.ev_post); pz.ev_post = nullptr; }

    piezo_free_dev(ctx, pz.d_materials);
    piezo_free_dev(ctx, pz.d_bcs);
    piezo_free_dev(ctx, pz.d_env_times);
    piezo_free_dev(ctx, pz.d_env_values);
    piezo_free_dev(ctx, pz.d_floating_charges);
    piezo_free_dev(ctx, pz.d_cells);
    piezo_free_dev(ctx, pz.d_is_gauge_pinned);
    piezo_free_dev(ctx, pz.d_full_row_ptr);
    piezo_free_dev(ctx, pz.d_full_col_idx);
    piezo_free_dev(ctx, pz.d_full_vals);
    piezo_free_dev(ctx, pz.d_diag_inv);
    piezo_free_dev(ctx, pz.d_low_row_ptr);
    piezo_free_dev(ctx, pz.d_low_col_idx);
    piezo_free_dev(ctx, pz.d_low_vals);
    piezo_free_dev(ctx, pz.d_bc_voltages);
    piezo_free_dev(ctx, pz.d_rhs_phi);
    piezo_free_dev(ctx, pz.d_phi_dofs);
    piezo_free_dev(ctx, pz.d_phi_dofs_pre);
    piezo_free_dev(ctx, pz.d_phi_dofs_pred);
    piezo_free_dev(ctx, pz.d_pcg_r);
    piezo_free_dev(ctx, pz.d_pcg_z);
    piezo_free_dev(ctx, pz.d_pcg_p);
    piezo_free_dev(ctx, pz.d_pcg_ap);
    piezo_free_dev(ctx, pz.d_cell_phi_e);
    piezo_free_dev(ctx, pz.d_cell_e_field);
    piezo_free_dev(ctx, pz.d_cell_d_field);
    piezo_free_dev(ctx, pz.d_cell_sigma_piezo);
    piezo_free_dev(ctx, pz.d_cell_sigma_prev);
    piezo_free_dev(ctx, pz.d_pcell_e_elec);
    piezo_free_dev(ctx, pz.d_pcell_e_coup);
    piezo_free_dev(ctx, pz.d_piezo_reduce);
    piezo_free_dev(ctx, pz.d_ghost_prev);

    pz = DevicePiezoWorkspace{};
}

bool elasto_set_piezo_v1(
    Context &ctx,
    const fullmag_fdm_piezo_desc_v1 &desc)
{
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr) {
        ctx.last_error = "elasto_set_piezo_v1: elastodynamics workspace must be bound first";
        return false;
    }
    if (desc.abi_version != FULLMAG_FDM_PIEZOELECTRIC_ABI_V1) {
        ctx.last_error = "elasto_set_piezo_v1: unsupported abi_version";
        return false;
    }
    if (desc.struct_size < sizeof(fullmag_fdm_piezo_desc_v1)) {
        ctx.last_error = "elasto_set_piezo_v1: struct_size too small";
        return false;
    }
    /* Strict fail-closed FP64 double precision guard (Gate G12.4) */
    if (ctx.precision != FULLMAG_FDM_PRECISION_DOUBLE ||
        ws->precision != FULLMAG_FDM_PRECISION_DOUBLE) {
        ctx.last_error = "piezoelectric_requires_fp64_double: CUDA piezoelectricity requires FP64 double precision";
        return false;
    }
    if (desc.material_count > 0u && desc.materials == nullptr) {
        ctx.last_error = "elasto_set_piezo_v1: materials pointer is null";
        return false;
    }
    if (desc.electric_bc_count > 0u && desc.electric_bcs == nullptr) {
        ctx.last_error = "elasto_set_piezo_v1: electric_bcs pointer is null";
        return false;
    }
    if (desc.env_table_len > 0u && (desc.env_times_s == nullptr || desc.env_values == nullptr)) {
        ctx.last_error = "elasto_set_piezo_v1: envelope table pointers are null";
        return false;
    }
    if (ws->h_materials.size() < static_cast<size_t>(desc.material_count) + 1u) {
        ctx.last_error = "elasto_set_piezo_v1: material_count exceeds bound elastic materials";
        return false;
    }
    if (ctx.step_count != 0 || ctx.gpu_workspace_observed_step_count != 0) {
        ctx.last_error = "elasto_set_piezo_v1: must be configured during setup before step 1";
        return false;
    }

    elasto_free_piezo(ctx);

    /* Validate materials */
    std::vector<DevicePiezoMaterial> h_mats(ws->h_materials.size());
    bool any_active_mat = false;
    bool has_shear_coupling = false;
    for (uint32_t m = 0; m < desc.material_count; ++m) {
        const auto &src = desc.materials[m];
        auto &dst = h_mats[static_cast<size_t>(m) + 1u];
        dst.active = 0u;
        if (src.piezo_active == 0u) continue;
        for (int k = 0; k < 18; ++k) {
            if (!std::isfinite(src.e_voigt_lab_c_m2[k])) {
                ctx.last_error = "elasto_set_piezo_v1: non-finite e_voigt_lab_c_m2";
                return false;
            }
            dst.e_voigt[k] = src.e_voigt_lab_c_m2[k];
            if ((k % 6) >= 3 && src.e_voigt_lab_c_m2[k] != 0.0) {
                has_shear_coupling = true;
            }
        }
        if (!std::isfinite(src.free_charge_density_c_m3)) {
            ctx.last_error = "elasto_set_piezo_v1: non-finite free_charge_density_c_m3";
            return false;
        }
        piezo_common::unpack_eps_s_upper(src.epsilon_s_lab_upper, dst.eps_s);
        if (!piezo_common::is_spd_3x3(dst.eps_s)) {
            ctx.last_error = "elasto_set_piezo_v1: clamped permittivity epsilon^S must be strictly SPD";
            return false;
        }
        dst.free_charge_density = src.free_charge_density_c_m3;
        dst.active = 1u;
        any_active_mat = true;
    }
    if (!any_active_mat) {
        return true;
    }

    if (ws->mode == FULLMAG_FDM_MECH_MODE_QUASISTATIC && ws->v22.has_v22) {
        ctx.last_error = "fdm_gpu_quasistatic_piezo_v22_unsupported: CUDA quasistatic piezoelectricity requires small strain without slip interfaces";
        return false;
    }

    /* Validate BCs & collect floating charges */
    const uint32_t n_float = desc.floating_electrode_count;
    std::vector<double> h_floating_charges(n_float, 0.0);
    std::vector<fullmag_fdm_electric_bc_desc_v1> h_bcs;
    h_bcs.reserve(desc.electric_bc_count);
    for (uint32_t bi = 0; bi < desc.electric_bc_count; ++bi) {
        const auto &bc = desc.electric_bcs[bi];
        if (bc.kind > FULLMAG_FDM_ELECTRIC_BC_VACUUM_HALFSPACE) {
            ctx.last_error = "elasto_set_piezo_v1: unknown electric BC kind";
            return false;
        }
        if (bc.env_table_count > 0u &&
            static_cast<uint64_t>(bc.env_table_offset) + static_cast<uint64_t>(bc.env_table_count) >
                desc.env_table_len) {
            ctx.last_error = "elasto_set_piezo_v1: envelope table slice out of bounds";
            return false;
        }
        if (bc.kind == FULLMAG_FDM_ELECTRIC_BC_FLOATING_ELECTRODE) {
            if (bc.electrode_index >= n_float) {
                ctx.last_error = "elasto_set_piezo_v1: floating electrode_index out of range";
                return false;
            }
            if (!std::isfinite(bc.total_charge_c)) {
                ctx.last_error = "elasto_set_piezo_v1: non-finite floating electrode total_charge_c";
                return false;
            }
            h_floating_charges[bc.electrode_index] += bc.total_charge_c;
        }
        h_bcs.push_back(bc);
    }

    /* Map active piezo cells -> contiguous DOFs 0..n_pcell-1 */
    const uint64_t nc = ws->n_cells;
    std::vector<int32_t> cell_to_phi_dof(nc, -1);
    std::vector<uint64_t> piezo_cell_indices;
    piezo_cell_indices.reserve(nc);
    for (uint64_t c = 0; c < nc; ++c) {
        const uint16_t mid = ws->h_material_id_mask[c];
        if (mid > 0u && mid < h_mats.size() && h_mats[mid].active != 0u) {
            cell_to_phi_dof[c] = static_cast<int32_t>(piezo_cell_indices.size());
            piezo_cell_indices.push_back(c);
        }
    }
    const uint32_t n_pcell = static_cast<uint32_t>(piezo_cell_indices.size());
    if (n_pcell == 0u) {
        ctx.last_error = "elasto_set_piezo_v1: piezo_no_active_cells on mechanical grid";
        return false;
    }
    const uint32_t n_dof = n_pcell + n_float;

    std::vector<uint64_t> floating_face_counts(n_float, 0u);
    std::vector<DevicePiezoCellData> h_cells(n_pcell);
    const uint32_t nx = ws->nx, ny = ws->ny, nz = ws->nz;
    const double cell_m[3] = {ws->dx, ws->dy, ws->dz};

    for (uint32_t pd = 0; pd < n_pcell; ++pd) {
        const uint64_t c = piezo_cell_indices[pd];
        const uint32_t ix = static_cast<uint32_t>(c % nx);
        const uint32_t iy = static_cast<uint32_t>((c / nx) % ny);
        const uint32_t iz = static_cast<uint32_t>(c / (static_cast<uint64_t>(nx) * ny));
        const uint16_t mid = ws->h_material_id_mask[c];
        const auto &pmat = h_mats[mid];
        const double cell_pos[3] = {
            ws->origin[0] + (static_cast<double>(ix) + 0.5) * ws->dx,
            ws->origin[1] + (static_cast<double>(iy) + 0.5) * ws->dy,
            ws->origin[2] + (static_cast<double>(iz) + 0.5) * ws->dz,
        };

        auto &cd = h_cells[pd];
        cd = DevicePiezoCellData{};
        cd.cell_idx = c;
        cd.phi_dof = pd;
        cd.mat_id = mid;
        for (int s = 0; s < 6; ++s) {
            cd.slot_bc_idx[s] = -1;
            cd.slot_d0[s] = -1;
            cd.slot_d1[s] = -1;
        }

        for (int slot = 0; slot < 6; ++slot) {
            const int axis = slot / 2;
            const bool is_plus = ((slot & 1) == 1);
            const double outward_sign = is_plus ? 1.0 : -1.0;
            const double h_a = cell_m[axis];
            const double inv_h = 1.0 / h_a;

            int64_t nb_c = -1;
            if (axis == 0) {
                if (!is_plus) {
                    if (ix > 0u) nb_c = static_cast<int64_t>(c - 1u);
                    else if (ws->periodic[0]) nb_c = static_cast<int64_t>(c + (nx - 1u));
                } else {
                    if (ix + 1u < nx) nb_c = static_cast<int64_t>(c + 1u);
                    else if (ws->periodic[0]) nb_c = static_cast<int64_t>(c - (nx - 1u));
                }
            } else if (axis == 1) {
                const uint64_t sy = nx;
                if (!is_plus) {
                    if (iy > 0u) nb_c = static_cast<int64_t>(c - sy);
                    else if (ws->periodic[1]) nb_c = static_cast<int64_t>(c + (ny - 1u) * sy);
                } else {
                    if (iy + 1u < ny) nb_c = static_cast<int64_t>(c + sy);
                    else if (ws->periodic[1]) nb_c = static_cast<int64_t>(c - (ny - 1u) * sy);
                }
            } else {
                const uint64_t sz = static_cast<uint64_t>(nx) * ny;
                if (!is_plus) {
                    if (iz > 0u) nb_c = static_cast<int64_t>(c - sz);
                    else if (ws->periodic[2]) nb_c = static_cast<int64_t>(c + (nz - 1u) * sz);
                } else {
                    if (iz + 1u < nz) nb_c = static_cast<int64_t>(c + sz);
                    else if (ws->periodic[2]) nb_c = static_cast<int64_t>(c - (nz - 1u) * sz);
                }
            }

            if (nb_c >= 0 && cell_to_phi_dof[static_cast<size_t>(nb_c)] >= 0) {
                const int32_t nb_dof = cell_to_phi_dof[static_cast<size_t>(nb_c)];
                const uint16_t nb_mid = ws->h_material_id_mask[static_cast<size_t>(nb_c)];
                const double e_self = pmat.eps_s[axis][axis];
                const double e_nb = h_mats[nb_mid].eps_s[axis][axis];
                const double w_side = (2.0 * e_nb) / (e_self + e_nb);
                cd.slot_kind[slot] = piezo_common::kSlotInterior;
                cd.slot_d0[slot] = static_cast<int32_t>(pd);
                cd.slot_w0[slot] = -outward_sign * w_side * inv_h;
                cd.slot_d1[slot] = nb_dof;
                cd.slot_w1[slot] = outward_sign * w_side * inv_h;
                continue;
            }

            double fpos[3] = {cell_pos[0], cell_pos[1], cell_pos[2]};
            fpos[axis] += 0.5 * outward_sign * h_a;

            uint8_t kind = piezo_common::kSlotOpenCircuit;
            int32_t matched_bc_idx = -1;
            double matched_weight = 0.0;
            int32_t matched_elec_dof = -1;

            for (uint32_t bi = 0; bi < h_bcs.size(); ++bi) {
                const auto &bc = h_bcs[bi];
                if (bc.face_mask != 0u && ((bc.face_mask & (1u << slot)) == 0u)) continue;
                if (bc.material_id != UINT32_MAX && (bc.material_id + 1u) != static_cast<uint32_t>(mid)) {
                    continue;
                }
                if (bc.kind == FULLMAG_FDM_ELECTRIC_BC_OPEN_CIRCUIT) {
                    kind = piezo_common::kSlotOpenCircuit;
                    matched_bc_idx = -1;
                    matched_weight = 0.0;
                    matched_elec_dof = -1;
                } else if (bc.kind == FULLMAG_FDM_ELECTRIC_BC_GROUNDED) {
                    kind = piezo_common::kSlotDirichlet;
                    matched_bc_idx = -1;
                    matched_weight = 0.0;
                    matched_elec_dof = -1;
                } else if (bc.kind == FULLMAG_FDM_ELECTRIC_BC_DIRICHLET_POTENTIAL) {
                    kind = piezo_common::kSlotDirichlet;
                    matched_bc_idx = static_cast<int32_t>(bi);
                    matched_weight = 1.0;
                    matched_elec_dof = -1;
                } else if (bc.kind == FULLMAG_FDM_ELECTRIC_BC_FLOATING_ELECTRODE) {
                    kind = piezo_common::kSlotFloating;
                    matched_bc_idx = -1;
                    matched_weight = 0.0;
                    matched_elec_dof = static_cast<int32_t>(n_pcell + bc.electrode_index);
                } else if (bc.kind == FULLMAG_FDM_ELECTRIC_BC_IDT_VOLTAGE) {
                    double fw = 0.0;
                    if (piezo_common::eval_idt_finger_weight(
                            fpos, axis, bc.center_m, bc.direction_unit, bc.pitch_m,
                            bc.finger_pairs, bc.metallization_ratio, bc.aperture_m,
                            bc.bipolar, fw)) {
                        kind = piezo_common::kSlotDirichlet;
                        matched_bc_idx = static_cast<int32_t>(bi);
                        matched_weight = fw;
                        matched_elec_dof = -1;
                    }
                }
            }

            cd.slot_kind[slot] = kind;
            cd.slot_bc_idx[slot] = matched_bc_idx;
            cd.slot_bc_weight[slot] = matched_weight;
            if (kind == piezo_common::kSlotDirichlet) {
                cd.slot_d0[slot] = static_cast<int32_t>(pd);
                cd.slot_w0[slot] = -2.0 * outward_sign * inv_h;
                cd.slot_dir_scale[slot] = 2.0 * outward_sign * inv_h;
            } else if (kind == piezo_common::kSlotFloating && matched_elec_dof >= 0) {
                floating_face_counts[static_cast<size_t>(matched_elec_dof - static_cast<int32_t>(n_pcell))] += 1u;
                cd.slot_d0[slot] = static_cast<int32_t>(pd);
                cd.slot_w0[slot] = -2.0 * outward_sign * inv_h;
                cd.slot_d1[slot] = matched_elec_dof;
                cd.slot_w1[slot] = 2.0 * outward_sign * inv_h;
            }
        }

        if (!piezo_common::build_cell_piezo_schur(
                pmat.e_voigt, pmat.eps_s, cd.slot_kind,
                cd.k_count, cd.k_slots, cd.oc_count, cd.oc_slots,
                cd.e6, cd.e_tilde, cd.p_tilde, cd.c_oc, cd.oc_from_k, cd.oc_from_eps)) {
            ctx.last_error = "elasto_set_piezo_v1: singular cell-local OpenCircuit permittivity subblock";
            return false;
        }
    }

    /* Assemble sparse symmetric K_{phi,phi} and gauge-pin unpinned components */
    std::vector<std::map<uint32_t, double>> rows(n_dof);
    std::vector<uint8_t> dof_has_dirichlet(n_dof, 0u);
    const double vc = ws->vc;

    for (const auto &cd : h_cells) {
        for (uint8_t a = 0; a < cd.k_count; ++a) {
            const uint8_t sa = cd.k_slots[a];
            if (cd.slot_kind[sa] == piezo_common::kSlotDirichlet) {
                dof_has_dirichlet[cd.phi_dof] = 1u;
            }
            const int32_t da[2] = {cd.slot_d0[sa], cd.slot_d1[sa]};
            const double wa[2] = {cd.slot_w0[sa], cd.slot_w1[sa]};
            for (uint8_t b = 0; b < cd.k_count; ++b) {
                const uint8_t sb = cd.k_slots[b];
                const double coeff = vc * cd.e_tilde[sa][sb];
                if (coeff == 0.0) continue;
                const int32_t db[2] = {cd.slot_d0[sb], cd.slot_d1[sb]};
                const double wb[2] = {cd.slot_w0[sb], cd.slot_w1[sb]};
                for (int ia = 0; ia < 2; ++ia) {
                    if (da[ia] < 0 || wa[ia] == 0.0) continue;
                    const uint32_t r = static_cast<uint32_t>(da[ia]);
                    for (int ib = 0; ib < 2; ++ib) {
                        if (db[ib] < 0 || wb[ib] == 0.0) continue;
                        const uint32_t col = static_cast<uint32_t>(db[ib]);
                        rows[r][col] += coeff * wa[ia] * wb[ib];
                    }
                }
            }
        }
    }

    std::vector<uint8_t> h_is_gauge_pinned(n_dof, 0u);
    std::vector<int32_t> comp_id(n_dof, -1);
    for (uint32_t e = 0; e < n_float; ++e) {
        if (floating_face_counts[e] == 0u) {
            if (std::fabs(h_floating_charges[e]) > 1.0e-24) {
                ctx.last_error = "elasto_set_piezo_v1: FloatingElectrode has zero piezo faces but non-zero total_charge_c";
                return false;
            }
            h_is_gauge_pinned[n_pcell + e] = 1u;
            comp_id[n_pcell + e] = -2;
        }
    }

    int32_t next_comp = 0;
    for (uint32_t start = 0; start < n_dof; ++start) {
        if (comp_id[start] != -1) continue;
        std::queue<uint32_t> q;
        q.push(start);
        comp_id[start] = next_comp;
        bool pinned = (dof_has_dirichlet[start] != 0u);
        uint32_t min_dof = start;
        while (!q.empty()) {
            const uint32_t u = q.front();
            q.pop();
            if (dof_has_dirichlet[u] != 0u) pinned = true;
            if (u < min_dof) min_dof = u;
            for (const auto &kv : rows[u]) {
                const uint32_t v = kv.first;
                if (comp_id[v] == -1) {
                    comp_id[v] = next_comp;
                    q.push(v);
                }
            }
        }
        if (!pinned) h_is_gauge_pinned[min_dof] = 1u;
        ++next_comp;
    }

    for (uint32_t r = 0; r < n_dof; ++r) {
        if (h_is_gauge_pinned[r] != 0u) {
            rows[r].clear();
            rows[r][r] = 1.0;
        } else {
            for (auto it = rows[r].begin(); it != rows[r].end(); ) {
                if (h_is_gauge_pinned[it->first] != 0u) it = rows[r].erase(it);
                else ++it;
            }
            if (rows[r].find(r) == rows[r].end()) rows[r][r] = 0.0;
        }
    }

    /* Build full CSR (SpMV / residual / PCG) and lower-triangular CSR (cuDSS CUDSS_MVIEW_LOWER) */
    std::vector<int32_t> h_full_rp(static_cast<size_t>(n_dof) + 1u, 0);
    std::vector<int32_t> h_full_ci;
    std::vector<double> h_full_v;
    std::vector<double> h_diag_inv(n_dof, 0.0);
    std::vector<int32_t> h_low_rp(static_cast<size_t>(n_dof) + 1u, 0);
    std::vector<int32_t> h_low_ci;
    std::vector<double> h_low_v;

    size_t est_nnz = 0;
    for (uint32_t r = 0; r < n_dof; ++r) est_nnz += rows[r].size();
    h_full_ci.reserve(est_nnz);
    h_full_v.reserve(est_nnz);
    h_low_ci.reserve(est_nnz / 2u + n_dof);
    h_low_v.reserve(est_nnz / 2u + n_dof);

    for (uint32_t r = 0; r < n_dof; ++r) {
        h_full_rp[r] = static_cast<int32_t>(h_full_ci.size());
        h_low_rp[r] = static_cast<int32_t>(h_low_ci.size());
        for (const auto &kv : rows[r]) {
            const uint32_t col = kv.first;
            const double val = kv.second;
            if (col == r || val != 0.0) {
                h_full_ci.push_back(static_cast<int32_t>(col));
                h_full_v.push_back(val);
                if (col == r && val > 1.0e-300) h_diag_inv[r] = 1.0 / val;
                if (col <= r) {
                    h_low_ci.push_back(static_cast<int32_t>(col));
                    h_low_v.push_back(val);
                }
            }
        }
    }
    h_full_rp[n_dof] = static_cast<int32_t>(h_full_ci.size());
    h_low_rp[n_dof] = static_cast<int32_t>(h_low_ci.size());

    auto &pz = ws->piezo;
    pz.active = true;
    pz.has_any_shear_coupling = has_shear_coupling;
    pz.has_prescribed_charge = std::any_of(h_mats.begin(), h_mats.end(), [](const auto &mat) {
        return mat.active != 0u && mat.free_charge_density != 0.0;
    }) || std::any_of(h_floating_charges.begin(), h_floating_charges.end(), [](double q) {
        return q != 0.0;
    });
    pz.n_pcell = n_pcell;
    pz.n_float = n_float;
    pz.n_dof = n_dof;
    pz.bc_count = static_cast<uint32_t>(h_bcs.size());
    pz.gauss_solver_policy = desc.gauss_solver_policy;
    pz.gauss_rel_tol = (std::isfinite(desc.gauss_rel_tol) && desc.gauss_rel_tol > 0.0)
        ? desc.gauss_rel_tol : 1.0e-12;
    pz.gauss_abs_tol = (std::isfinite(desc.gauss_abs_tol) && desc.gauss_abs_tol > 0.0)
        ? desc.gauss_abs_tol : 1.0e-15;
    pz.nnz_full = static_cast<uint64_t>(h_full_ci.size());
    pz.nnz_lower = static_cast<uint64_t>(h_low_ci.size());

    /* Retain host copies for coupled quasistatic cuDSS saddle-point matrix assembly */
    pz.h_materials = h_mats;
    pz.h_cells = h_cells;
    pz.h_is_gauge_pinned = h_is_gauge_pinned;
    pz.h_full_row_ptr = h_full_rp;
    pz.h_full_col_idx = h_full_ci;
    pz.h_full_vals = h_full_v;

    /* Temporarily reopen setup allocation gate so all piezo device buffers count strictly
     * as setup allocations (`step_device_allocation_count == 0`). */
    struct PiezoSetupGateGuard {
        Context &ctx;
        bool prev;
        explicit PiezoSetupGateGuard(Context &c) : ctx(c), prev(c.gpu_workspace_setup_complete) {
            ctx.gpu_workspace_setup_complete = false;
        }
        ~PiezoSetupGateGuard() {
            if (prev) {
                context_mark_gpu_workspace_setup_complete(ctx);
            }
        }
    } setup_gate(ctx);

    auto alloc_dev = [&](auto *&ptr, size_t count, const char *lbl) -> bool {
        using ElemT = std::remove_pointer_t<std::remove_reference_t<decltype(ptr)>>;
        const size_t bytes = std::max<size_t>(count, 1u) * sizeof(ElemT);
        const cudaError_t e = context_gpu_workspace_cuda_malloc(ctx, reinterpret_cast<void **>(&ptr), bytes);
        if (e != cudaSuccess) { set_piezo_cuda_error(ctx, lbl, e); return false; }
        return true;
    };
    auto copy_h2d = [&](void *dst, const void *src, size_t bytes, const char *lbl) -> bool {
        if (bytes == 0u || src == nullptr) return true;
        const cudaError_t e = fullmag_fdm_receipt_cuda_memcpy(ctx, dst, src, bytes, cudaMemcpyHostToDevice);
        if (e != cudaSuccess) { set_piezo_cuda_error(ctx, lbl, e); return false; }
        return true;
    };

    if (!alloc_dev(pz.d_materials, h_mats.size(), "d_materials") ||
        !alloc_dev(pz.d_bcs, std::max<size_t>(h_bcs.size(), 1u), "d_bcs") ||
        !alloc_dev(pz.d_env_times, std::max<size_t>(desc.env_table_len, 1u), "d_env_times") ||
        !alloc_dev(pz.d_env_values, std::max<size_t>(desc.env_table_len, 1u), "d_env_values") ||
        !alloc_dev(pz.d_floating_charges, std::max<size_t>(n_float, 1u), "d_floating_charges") ||
        !alloc_dev(pz.d_cells, n_pcell, "d_cells") ||
        !alloc_dev(pz.d_is_gauge_pinned, n_dof, "d_is_gauge_pinned") ||
        !alloc_dev(pz.d_full_row_ptr, static_cast<size_t>(n_dof) + 1u, "d_full_row_ptr") ||
        !alloc_dev(pz.d_full_col_idx, pz.nnz_full, "d_full_col_idx") ||
        !alloc_dev(pz.d_full_vals, pz.nnz_full, "d_full_vals") ||
        !alloc_dev(pz.d_diag_inv, n_dof, "d_diag_inv") ||
        !alloc_dev(pz.d_low_row_ptr, static_cast<size_t>(n_dof) + 1u, "d_low_row_ptr") ||
        !alloc_dev(pz.d_low_col_idx, pz.nnz_lower, "d_low_col_idx") ||
        !alloc_dev(pz.d_low_vals, pz.nnz_lower, "d_low_vals") ||
        !alloc_dev(pz.d_bc_voltages, std::max<size_t>(h_bcs.size(), 1u), "d_bc_voltages") ||
        !alloc_dev(pz.d_rhs_phi, n_dof, "d_rhs_phi") ||
        !alloc_dev(pz.d_phi_dofs, n_dof, "d_phi_dofs") ||
        !alloc_dev(pz.d_phi_dofs_pre, n_dof, "d_phi_dofs_pre") ||
        !alloc_dev(pz.d_phi_dofs_pred, n_dof, "d_phi_dofs_pred") ||
        !alloc_dev(pz.d_pcg_r, n_dof, "d_pcg_r") ||
        !alloc_dev(pz.d_pcg_z, n_dof, "d_pcg_z") ||
        !alloc_dev(pz.d_pcg_p, n_dof, "d_pcg_p") ||
        !alloc_dev(pz.d_pcg_ap, n_dof, "d_pcg_ap") ||
        !alloc_dev(pz.d_cell_phi_e, nc, "d_cell_phi_e") ||
        !alloc_dev(pz.d_cell_e_field, 3u * nc, "d_cell_e_field") ||
        !alloc_dev(pz.d_cell_d_field, 3u * nc, "d_cell_d_field") ||
        !alloc_dev(pz.d_cell_sigma_piezo, 6u * nc, "d_cell_sigma_piezo") ||
        !alloc_dev(pz.d_cell_sigma_prev, 6u * nc, "d_cell_sigma_prev") ||
        !alloc_dev(pz.d_pcell_e_elec, n_pcell, "d_pcell_e_elec") ||
        !alloc_dev(pz.d_pcell_e_coup, n_pcell, "d_pcell_e_coup") ||
        !alloc_dev(pz.d_piezo_reduce, 8u, "d_piezo_reduce") ||
        !alloc_dev(pz.d_ghost_prev, std::max<size_t>(ws->n_ghost, 1u), "d_ghost_prev")) {
        elasto_free_piezo(ctx);
        return false;
    }

    if (!copy_h2d(pz.d_materials, h_mats.data(), h_mats.size() * sizeof(DevicePiezoMaterial), "mats.h2d") ||
        !copy_h2d(pz.d_bcs, h_bcs.empty() ? nullptr : h_bcs.data(), h_bcs.size() * sizeof(fullmag_fdm_electric_bc_desc_v1), "bcs.h2d") ||
        !copy_h2d(pz.d_env_times, desc.env_times_s, desc.env_table_len * sizeof(double), "env_t.h2d") ||
        !copy_h2d(pz.d_env_values, desc.env_values, desc.env_table_len * sizeof(double), "env_v.h2d") ||
        !copy_h2d(pz.d_floating_charges, h_floating_charges.empty() ? nullptr : h_floating_charges.data(), n_float * sizeof(double), "q0.h2d") ||
        !copy_h2d(pz.d_cells, h_cells.data(), n_pcell * sizeof(DevicePiezoCellData), "cells.h2d") ||
        !copy_h2d(pz.d_is_gauge_pinned, h_is_gauge_pinned.data(), n_dof * sizeof(uint8_t), "gpin.h2d") ||
        !copy_h2d(pz.d_full_row_ptr, h_full_rp.data(), (static_cast<size_t>(n_dof) + 1u) * sizeof(int32_t), "frp.h2d") ||
        !copy_h2d(pz.d_full_col_idx, h_full_ci.data(), pz.nnz_full * sizeof(int32_t), "fci.h2d") ||
        !copy_h2d(pz.d_full_vals, h_full_v.data(), pz.nnz_full * sizeof(double), "fv.h2d") ||
        !copy_h2d(pz.d_diag_inv, h_diag_inv.data(), n_dof * sizeof(double), "dinv.h2d") ||
        !copy_h2d(pz.d_low_row_ptr, h_low_rp.data(), (static_cast<size_t>(n_dof) + 1u) * sizeof(int32_t), "lrp.h2d") ||
        !copy_h2d(pz.d_low_col_idx, h_low_ci.data(), pz.nnz_lower * sizeof(int32_t), "lci.h2d") ||
        !copy_h2d(pz.d_low_vals, h_low_v.data(), pz.nnz_lower * sizeof(double), "lv.h2d")) {
        elasto_free_piezo(ctx);
        return false;
    }

    cudaMemset(pz.d_rhs_phi, 0, static_cast<size_t>(n_dof) * sizeof(double));
    cudaMemset(pz.d_phi_dofs, 0, static_cast<size_t>(n_dof) * sizeof(double));
    cudaMemset(pz.d_phi_dofs_pre, 0, static_cast<size_t>(n_dof) * sizeof(double));
    cudaMemset(pz.d_phi_dofs_pred, 0, static_cast<size_t>(n_dof) * sizeof(double));
    cudaMemset(pz.d_cell_phi_e, 0, nc * sizeof(double));
    cudaMemset(pz.d_cell_e_field, 0, 3u * nc * sizeof(double));
    cudaMemset(pz.d_cell_d_field, 0, 3u * nc * sizeof(double));
    cudaMemset(pz.d_cell_sigma_piezo, 0, 6u * nc * sizeof(double));
    cudaMemset(pz.d_piezo_reduce, 0, 8u * sizeof(double));

    /* Pre-factorize SPD K_{phi,phi} ONCE via cuDSS (unless PCG explicitly requested) */
    pz.use_cudss = false;
#if defined(FULLMAG_FDM_CUDSS_ENABLED) && FULLMAG_FDM_CUDSS_ENABLED
    if (pz.gauss_solver_policy != FULLMAG_FDM_PIEZO_GAUSS_SOLVER_PCG) {
        const int64_t n64 = static_cast<int64_t>(n_dof);
        const int64_t nnz64 = static_cast<int64_t>(pz.nnz_lower);
        bool ok_cudss =
            check_piezo_cudss(ctx, "create", cudssCreate(&pz.cudss_handle)) &&
            check_piezo_cudss(ctx, "config_create", cudssConfigCreate(&pz.cudss_config)) &&
            check_piezo_cudss(ctx, "data_create", cudssDataCreate(pz.cudss_handle, &pz.cudss_data)) &&
            check_piezo_cudss(ctx, "mat_a", cudssMatrixCreateCsr(
                &pz.cudss_mat_a, n64, n64, nnz64,
                pz.d_low_row_ptr, nullptr, pz.d_low_col_idx, pz.d_low_vals,
                CUDSS_R_32I, CUDSS_R_32I, CUDSS_R_64F,
                CUDSS_MTYPE_SPD, CUDSS_MVIEW_LOWER, CUDSS_BASE_ZERO)) &&
            check_piezo_cudss(ctx, "vec_b", cudssMatrixCreateDn(
                &pz.cudss_vec_b, n64, 1, n64, pz.d_rhs_phi, CUDSS_R_64F, CUDSS_LAYOUT_COL_MAJOR)) &&
            check_piezo_cudss(ctx, "vec_x", cudssMatrixCreateDn(
                &pz.cudss_vec_x, n64, 1, n64, pz.d_phi_dofs, CUDSS_R_64F, CUDSS_LAYOUT_COL_MAJOR)) &&
            check_piezo_cudss(ctx, "analysis", cudssExecute(
                pz.cudss_handle, CUDSS_PHASE_ANALYSIS,
                pz.cudss_config, pz.cudss_data,
                pz.cudss_mat_a, pz.cudss_vec_x, pz.cudss_vec_b)) &&
            check_piezo_cudss(ctx, "factorization", cudssExecute(
                pz.cudss_handle, CUDSS_PHASE_FACTORIZATION,
                pz.cudss_config, pz.cudss_data,
                pz.cudss_mat_a, pz.cudss_vec_x, pz.cudss_vec_b));
        if (ok_cudss) {
            cudaError_t se = cudaStreamSynchronize(nullptr);
            if (se == cudaSuccess) se = cudaEventCreateWithFlags(&pz.ev_pre, cudaEventDisableTiming);
            if (se == cudaSuccess) se = cudaEventCreateWithFlags(&pz.ev_post, cudaEventDisableTiming);
            if (se != cudaSuccess) {
                set_piezo_cuda_error(ctx, "cudss.sync_events", se);
                ok_cudss = false;
            }
        }
        if (ok_cudss) {
            pz.use_cudss = true;
        } else if (pz.gauss_solver_policy == FULLMAG_FDM_PIEZO_GAUSS_SOLVER_DIRECT) {
            elasto_free_piezo(ctx);
            return false;
        } else {
            /* Clean up partial cuDSS objects and fall back cleanly to device PCG */
            if (pz.cudss_vec_x) { cudssMatrixDestroy(pz.cudss_vec_x); pz.cudss_vec_x = nullptr; }
            if (pz.cudss_vec_b) { cudssMatrixDestroy(pz.cudss_vec_b); pz.cudss_vec_b = nullptr; }
            if (pz.cudss_mat_a) { cudssMatrixDestroy(pz.cudss_mat_a); pz.cudss_mat_a = nullptr; }
            if (pz.cudss_data && pz.cudss_handle) { cudssDataDestroy(pz.cudss_handle, pz.cudss_data); pz.cudss_data = nullptr; }
            if (pz.cudss_config) { cudssConfigDestroy(pz.cudss_config); pz.cudss_config = nullptr; }
            if (pz.cudss_handle) { cudssDestroy(pz.cudss_handle); pz.cudss_handle = nullptr; }
            ctx.last_error.clear();
        }
    }
#else
    if (pz.gauss_solver_policy == FULLMAG_FDM_PIEZO_GAUSS_SOLVER_DIRECT) {
        ctx.last_error = "elasto_set_piezo_v1: direct cuDSS Gauss solver requested but cuDSS not compiled";
        elasto_free_piezo(ctx);
        return false;
    }
#endif

    ctx.has_piezoelectricity_v1 = true;

    /* Tighten explicit CFL step for piezoelectric acoustic stiffening (C^D = C^E + e^T (eps^S)^-1 e) */
    if (ws->dt_mech_s > 0.0 && ws->scheme != FULLMAG_FDM_MECH_SCHEME_IMPLICIT_HHT) {
        const bool z_implicit = ws->plane_stress_2d || (ws->scheme == FULLMAG_FDM_MECH_SCHEME_IMEX_Z);
        const double inv_h2 = ws->inv_dx * ws->inv_dx + ws->inv_dy * ws->inv_dy +
                              (z_implicit ? 0.0 : (ws->inv_dz * ws->inv_dz));
        const double inv_h = std::sqrt(std::max(inv_h2, 1.0e-30));
        const double safety = 0.8;
        for (size_t mid = 1u; mid < ws->h_materials.size() && mid < pz.h_materials.size(); ++mid) {
            if (pz.h_materials[mid].active == 0u) continue;
            const auto &em = ws->h_materials[mid];
            const auto &pm = pz.h_materials[mid];
            if (!(em.rho > 0.0)) continue;
            double e_frob2 = 0.0;
            for (int k = 0; k < 18; ++k) e_frob2 += pm.e_voigt[k] * pm.e_voigt[k];
            double eps6[6][6]{}, inv6[6][6]{};
            for (int r = 0; r < 3; ++r)
                for (int c = 0; c < 3; ++c) eps6[r][c] = pm.eps_s[r][c];
            double eps_min = std::min(pm.eps_s[0][0], std::min(pm.eps_s[1][1], pm.eps_s[2][2]));
            if (piezo_common::invert_small_spd_6(eps6, 3, inv6)) {
                double inv_frob = 0.0;
                for (int r = 0; r < 3; ++r)
                    for (int c = 0; c < 3; ++c) inv_frob += inv6[r][c] * inv6[r][c];
                if (inv_frob > 0.0) eps_min = std::min(eps_min, 1.0 / std::sqrt(inv_frob));
            }
            if (eps_min > 1.0e-30) {
                const double c_eff = em.rho * em.v_max * em.v_max + e_frob2 / eps_min;
                const double v_stiff = std::sqrt(c_eff / em.rho);
                if (v_stiff > 0.0) {
                    ws->dt_mech_s = std::min(ws->dt_mech_s, safety / (v_stiff * inv_h));
                }
            }
        }
    }

    /* Re-factorize quasistatic cuDSS direct solver as coupled piezoelectric saddle-point (if active) */
    if (ws->mode == FULLMAG_FDM_MECH_MODE_QUASISTATIC && ws->n_dof > 0u) {
        if (ws->solver_requested == FULLMAG_FDM_MECH_SOLVER_AUTO ||
            ws->solver_requested == FULLMAG_FDM_MECH_SOLVER_DIRECT) {
            bool res_limited = false;
            if (elasto_cudss_init(ctx, res_limited)) {
                ws->solver_resolved = FULLMAG_FDM_MECH_SOLVER_DIRECT;
                ctx.elasto_solver_resolved = ws->solver_resolved;
            } else if (ws->solver_requested == FULLMAG_FDM_MECH_SOLVER_DIRECT) {
                elasto_free_piezo(ctx);
                return false;
            }
        }
    }

    /* Rebuild IMEX-z vertical tridiagonal operator with e33^2/eps33 piezoelectric stiffening */
    if (ws->imex_z.initialized) {
        elasto_imex_z_free(ctx);
        if (!elasto_imex_z_init(ctx)) {
            elasto_free_piezo(ctx);
            return false;
        }
    }
    return true;
}

bool elasto_piezo_solve_for_strain_fp64(
    Context &ctx,
    const double *d_cell_eps_voigt,
    double time_s,
    bool homogeneous,
    cudaStream_t stream)
{
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr || !ws->piezo.active) return true;
    auto &pz = ws->piezo;

    const uint32_t threads = 256u;
    const uint32_t dof_blocks = (pz.n_dof + threads - 1u) / threads;
    const uint32_t cell_blocks = (pz.n_pcell + threads - 1u) / threads;

    if (pz.bc_count > 0u) {
        const uint32_t bc_blocks = (pz.bc_count + threads - 1u) / threads;
        eval_electric_bc_voltages_gpu_kernel<<<bc_blocks, threads, 0, stream>>>(
            pz.d_bcs, pz.bc_count, pz.d_env_times, pz.d_env_values, time_s, homogeneous, pz.d_bc_voltages);
    }

    init_rhs_phi_floating_gpu_kernel<<<dof_blocks, threads, 0, stream>>>(
        pz.n_pcell, pz.n_float, pz.d_floating_charges, homogeneous, pz.d_rhs_phi);
    assemble_rhs_phi_cells_gpu_kernel<<<cell_blocks, threads, 0, stream>>>(
        pz.d_cells, pz.n_pcell, pz.d_materials, d_cell_eps_voigt,
        pz.bc_count > 0u ? pz.d_bc_voltages : nullptr, ws->vc, homogeneous, pz.d_rhs_phi);
    zero_gauge_pinned_gpu_kernel<<<dof_blocks, threads, 0, stream>>>(
        pz.n_dof, pz.d_is_gauge_pinned, pz.d_rhs_phi);

    if (pz.use_cudss) {
        if (!solve_kpp_device_cudss(ctx, pz, stream)) return false;
    } else {
        if (!solve_kpp_device_pcg(ctx, pz, stream)) return false;
    }

    fullmag_fdm_mark_device_operator(ctx, FULLMAG_FDM_OPERATOR_PIEZO_GAUSS_SOLVE);

    cudaMemsetAsync(pz.d_cell_sigma_piezo, 0, 6u * ws->n_cells * sizeof(double), stream);
    if (!homogeneous) {
        cudaMemsetAsync(pz.d_cell_phi_e, 0, ws->n_cells * sizeof(double), stream);
        cudaMemsetAsync(pz.d_cell_e_field, 0, 3u * ws->n_cells * sizeof(double), stream);
        cudaMemsetAsync(pz.d_cell_d_field, 0, 3u * ws->n_cells * sizeof(double), stream);
    }

    reconstruct_piezo_fields_gpu_kernel<<<cell_blocks, threads, 0, stream>>>(
        pz.d_cells, pz.n_pcell, pz.d_materials, d_cell_eps_voigt,
        pz.d_phi_dofs, 1.0, pz.bc_count > 0u ? pz.d_bc_voltages : nullptr,
        ws->vc, homogeneous, !homogeneous,
        pz.d_cell_phi_e, pz.d_cell_e_field, pz.d_cell_d_field,
        pz.d_cell_sigma_piezo, pz.d_pcell_e_elec, pz.d_pcell_e_coup);

    if (!homogeneous) {
        spmv_kpp_gpu_kernel<<<dof_blocks, threads, 0, stream>>>(
            pz.n_dof, pz.d_full_row_ptr, pz.d_full_col_idx, pz.d_full_vals, pz.d_phi_dofs, pz.d_pcg_ap);
        reduce_piezo_scalars_deterministic_gpu_kernel<<<1u, 256u, 0, stream>>>(
            pz.n_pcell, pz.n_dof, pz.d_pcell_e_elec, pz.d_pcell_e_coup,
            pz.d_phi_dofs, pz.d_rhs_phi, pz.d_pcg_ap, pz.d_piezo_reduce);
    }

    const cudaError_t err = cudaGetLastError();
    if (err != cudaSuccess) {
        set_piezo_cuda_error(ctx, "solve_for_strain", err);
        return false;
    }
    return true;
}

bool elasto_piezo_eval_given_phi_fp64(
    Context &ctx,
    const double *d_cell_eps_voigt,
    const double *d_phi_dofs_in,
    double phi_scale,
    double time_s,
    bool homogeneous,
    double *d_out_sigma_piezo,
    double *d_out_gauss_res_scaled,
    double gauss_out_scale,
    cudaStream_t stream)
{
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr || !ws->piezo.active) return true;
    auto &pz = ws->piezo;

    const uint32_t threads = 256u;
    const uint32_t dof_blocks = (pz.n_dof + threads - 1u) / threads;
    const uint32_t cell_blocks = (pz.n_pcell + threads - 1u) / threads;

    if (pz.bc_count > 0u) {
        const uint32_t bc_blocks = (pz.bc_count + threads - 1u) / threads;
        eval_electric_bc_voltages_gpu_kernel<<<bc_blocks, threads, 0, stream>>>(
            pz.d_bcs, pz.bc_count, pz.d_env_times, pz.d_env_values, time_s, homogeneous, pz.d_bc_voltages);
    }

    if (d_out_sigma_piezo != nullptr) {
        cudaMemsetAsync(d_out_sigma_piezo, 0, 6u * ws->n_cells * sizeof(double), stream);
        reconstruct_piezo_fields_gpu_kernel<<<cell_blocks, threads, 0, stream>>>(
            pz.d_cells, pz.n_pcell, pz.d_materials, d_cell_eps_voigt,
            d_phi_dofs_in, phi_scale, pz.bc_count > 0u ? pz.d_bc_voltages : nullptr,
            ws->vc, homogeneous, false,
            nullptr, nullptr, nullptr, d_out_sigma_piezo, nullptr, nullptr);
    }

    if (d_out_gauss_res_scaled != nullptr) {
        init_rhs_phi_floating_gpu_kernel<<<dof_blocks, threads, 0, stream>>>(
            pz.n_pcell, pz.n_float, pz.d_floating_charges, homogeneous, pz.d_rhs_phi);
        assemble_rhs_phi_cells_gpu_kernel<<<cell_blocks, threads, 0, stream>>>(
            pz.d_cells, pz.n_pcell, pz.d_materials, d_cell_eps_voigt,
            pz.bc_count > 0u ? pz.d_bc_voltages : nullptr, ws->vc, homogeneous, pz.d_rhs_phi);
        zero_gauge_pinned_gpu_kernel<<<dof_blocks, threads, 0, stream>>>(
            pz.n_dof, pz.d_is_gauge_pinned, pz.d_rhs_phi);
        piezo_saddle_gauss_row_gpu_kernel<<<dof_blocks, threads, 0, stream>>>(
            pz.n_dof, pz.d_full_row_ptr, pz.d_full_col_idx, pz.d_full_vals,
            pz.d_is_gauge_pinned, pz.d_rhs_phi, d_phi_dofs_in, phi_scale,
            gauss_out_scale, homogeneous, d_out_gauss_res_scaled);
    }

    const cudaError_t err = cudaGetLastError();
    if (err != cudaSuccess) {
        set_piezo_cuda_error(ctx, "eval_given_phi", err);
        return false;
    }
    return true;
}

bool elasto_piezo_check_ghost_diff_fp64(
    Context &ctx,
    const double *d_cur,
    const double *d_prev,
    uint32_t n_ghost,
    double &out_max_diff,
    double &out_max_val,
    cudaStream_t stream)
{
    return elasto_piezo_check_vec_diff_fp64(ctx, d_cur, d_prev, n_ghost, out_max_diff, out_max_val, stream);
}

bool elasto_piezo_check_vec_diff_fp64(
    Context &ctx,
    const double *d_cur,
    const double *d_prev,
    uint64_t n_len,
    double &out_max_diff,
    double &out_max_val,
    cudaStream_t stream)
{
    auto *ws = ctx.elasto_ws;
    out_max_diff = 0.0;
    out_max_val = 0.0;
    if (ws == nullptr || !ws->piezo.active || n_len == 0u) return true;
    auto &pz = ws->piezo;
    reduce_max_diff_pair_gpu_kernel<<<1u, 256u, 0, stream>>>(n_len, d_cur, d_prev, &pz.d_piezo_reduce[5]);
    double pair_h[2] = {0.0, 0.0};
    const cudaError_t ce = fullmag_fdm_receipt_cuda_memcpy_async(
        ctx, pair_h, &pz.d_piezo_reduce[5], sizeof(pair_h), cudaMemcpyDeviceToHost, stream);
    if (ce != cudaSuccess) {
        set_piezo_cuda_error(ctx, "check_diff.d2h", ce);
        return false;
    }
    if (stream != nullptr) cudaStreamSynchronize(stream); else cudaDeviceSynchronize();
    fullmag_fdm_record_control_scalar_d2h(ctx, sizeof(pair_h));
    fullmag_fdm_record_control_scalar_host_sync(ctx);
    out_max_diff = pair_h[0];
    out_max_val = pair_h[1];
    return true;
}

bool elasto_get_piezo_scalars(
    Context &ctx,
    fullmag_fdm_piezo_scalars_v1 &out_scalars)
{
    out_scalars.abi_version = FULLMAG_FDM_PIEZOELECTRIC_ABI_V1;
    out_scalars.struct_size = static_cast<uint32_t>(sizeof(fullmag_fdm_piezo_scalars_v1));
    out_scalars.reserved0 = 0u;

    auto *ws = ctx.elasto_ws;
    if (ws == nullptr || !ws->piezo.active) {
        out_scalars.piezo_active = 0u;
        out_scalars.e_elec_j = 0.0;
        out_scalars.h_piezo_j = 0.0;
        out_scalars.gauss_residual_norm = 0.0;
        out_scalars.max_abs_phi_e_v = 0.0;
        return true;
    }

    cudaStream_t cs = context_compute_stream(ctx);
    cudaStream_t os = context_orchestration_stream(ctx);
    if (cs != nullptr) cudaStreamSynchronize(cs);
    if (os != nullptr && os != cs) cudaStreamSynchronize(os);
    cudaStream_t stream = (cs != nullptr) ? cs : os;

    if (!elasto_compute_h_mel_and_energies(ctx, ctx.current_time, false, stream)) {
        return false;
    }

    double host_el_red[8]{};
    double host_pz_red[5]{};
    cudaError_t err = fullmag_fdm_receipt_cuda_memcpy_async(
        ctx, host_el_red, ws->d_energy_reduce, sizeof(host_el_red), cudaMemcpyDeviceToHost, stream);
    if (err == cudaSuccess) {
        err = fullmag_fdm_receipt_cuda_memcpy_async(
            ctx, host_pz_red, ws->piezo.d_piezo_reduce, sizeof(host_pz_red), cudaMemcpyDeviceToHost, stream);
    }
    if (err == cudaSuccess) {
        err = cudaStreamSynchronize(stream);
    }
    if (err != cudaSuccess) {
        set_piezo_cuda_error(ctx, "get_scalars.d2h", err);
        return false;
    }
    fullmag_fdm_record_control_scalar_d2h(ctx, sizeof(host_el_red) + sizeof(host_pz_red));
    fullmag_fdm_record_control_scalar_host_sync(ctx);

    const double e_el = host_el_red[0];
    const double e_elec = host_pz_red[0];
    const double e_coup = host_pz_red[1];
    const double max_phi = host_pz_red[2];
    const double res2 = host_pz_red[3];
    const double rhs2 = host_pz_red[4];
    const double rhs_norm = std::sqrt(std::max(rhs2, 0.0));
    const double gauss_res = (rhs_norm > 0.0)
        ? (std::sqrt(std::max(res2, 0.0)) / std::max(rhs_norm, 1.0e-30))
        : std::sqrt(std::max(res2, 0.0));
    const double h_piezo = e_el + e_coup - e_elec;

    ws->last_e_el = e_el;
    ws->piezo.last_e_elec_j = e_elec;
    ws->piezo.last_e_coup_j = e_coup;
    ws->piezo.last_h_piezo_j = h_piezo;
    ws->piezo.last_gauss_residual_norm = gauss_res;
    ws->piezo.last_max_abs_phi_e_v = max_phi;

    out_scalars.piezo_active = 1u;
    out_scalars.e_elec_j = e_elec;
    out_scalars.h_piezo_j = h_piezo;
    out_scalars.gauss_residual_norm = gauss_res;
    out_scalars.max_abs_phi_e_v = max_phi;
    return true;
}

} // namespace elastodynamics
} // namespace fdm
} // namespace fullmag
