#include "gpu/cuda/transport/tunnel_barrier_robin_gpu.hpp"

#include "context.hpp"
#include "cpu/mfem/interactions/interface_stt.hpp"
#include "cpu/mfem/transport/tunnel_barrier_conductance.hpp"
#include "cpu/mfem/transport/tunnel_barrier_robin.hpp"
#include "gpu/cuda/transport/interface_stt_gpu.hpp"
#include "gpu/cuda/transport/mtj_circuit_gpu_bridge.hpp"
#include "gpu/cuda/transfer/transfer_audit.hpp"

#if defined(FULLMAG_HAS_CUDA_RUNTIME) && FULLMAG_HAS_CUDA_RUNTIME && \
    defined(FULLMAG_FEM_CUDSS_ENABLED) && FULLMAG_FEM_CUDSS_ENABLED

#include <cub/cub.cuh>
#include <cuda_runtime.h>
#include <cudss.h>

#include <algorithm>
#include <array>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <limits>
#include <memory>
#include <string>
#include <utility>
#include <vector>

namespace fullmag::fem::transport {
namespace {

constexpr int kBlockSize = 256;
constexpr double kPiConst = 3.141592653589793238462643383279502884;
constexpr double kInvFourPi = 1.0 / (4.0 * kPiConst);
constexpr uint64_t kBytesPerMiB = UINT64_C(1024) * UINT64_C(1024);
constexpr uint64_t kMinVramReserveBytes = UINT64_C(512) * kBytesPerMiB;

constexpr uint32_t kAbortBreakdownBit = 1u << 0u;
constexpr uint32_t kAbortBadMagBit = 1u << 1u;
constexpr uint32_t kAbortCircuitBit = 1u << 2u;
constexpr uint32_t kAbortSolverBit = 1u << 3u;

struct GpuUnitScalars {
    double current_a = 0.0;
    double terminal_current_a = 0.0;
    double mean_delta_phi_v = 0.0;
    double max_abs_delta_phi_v = 0.0;
    double resistance_ohm = 0.0;
    double flux_balance_rel_error = 0.0;
};

struct GpuTunnelScalars {
    double current_a = 0.0;
    double terminal_current_a = 0.0;
    double mean_delta_phi_v = 0.0;
    double max_abs_delta_phi_v = 0.0;
    double resistance_ohm = 0.0;
    double flux_balance_rel_error = 0.0;
    double breakdown_ratio = 0.0;
    double minus_terminal_potential_v = 0.0;
    double plus_terminal_potential_v = 0.0;
    uint64_t solve_count = 0u;
    uint64_t cache_hit_count = 0u;
    uint64_t breakdown_warning_count = 0u;
    uint32_t has_valid_solution = 0u;
    uint32_t unit_potential_valid = 0u;
    uint32_t breakdown_triggered = 0u;
    uint32_t last_converged = 0u;
    uint32_t last_newton_iterations = 0u;
    uint32_t last_linear_iterations = 0u;
    uint32_t abort_flag = 0u;
    uint32_t reserved0 = 0u;
};

struct Tri7DeviceConstants {
    double a1;
    double b1;
    double w1;
    double a2;
    double b2;
    double w2;
    double w0;
};

__device__ __forceinline__ void tri7_bary(int q, double &l0, double &l1, double &l2, double &w)
{
    // Exact constants matching tunnel_barrier_robin.cpp::make_tri7_quadrature()
    constexpr double s15 = 3.8729833462074168851792653997824;
    constexpr double a1 = (6.0 - s15) / 21.0;
    constexpr double b1 = 1.0 - 2.0 * a1;
    constexpr double w1 = (155.0 - s15) / 1200.0;
    constexpr double a2 = (6.0 + s15) / 21.0;
    constexpr double b2 = 1.0 - 2.0 * a2;
    constexpr double w2 = (155.0 + s15) / 1200.0;
    constexpr double w0 = 9.0 / 40.0;

    if (q == 0) {
        l0 = 1.0 / 3.0; l1 = 1.0 / 3.0; l2 = 1.0 / 3.0; w = w0;
    } else if (q == 1) {
        l0 = a1; l1 = a1; l2 = b1; w = w1;
    } else if (q == 2) {
        l0 = a1; l1 = b1; l2 = a1; w = w1;
    } else if (q == 3) {
        l0 = b1; l1 = a1; l2 = a1; w = w1;
    } else if (q == 4) {
        l0 = a2; l1 = a2; l2 = b2; w = w2;
    } else if (q == 5) {
        l0 = a2; l1 = b2; l2 = a2; w = w2;
    } else {
        l0 = b2; l1 = a2; l2 = a2; w = w2;
    }
}

bool is_linear_barrier(const fullmag_mtj_tunnel_barrier_desc_v1 &barrier) noexcept
{
    return barrier.v_half_v <= 0.0 &&
           barrier.bdr_c1_p_per_v == 0.0 &&
           barrier.bdr_c2_p_per_v2 == 0.0 &&
           barrier.bdr_c1_ap_per_v == 0.0 &&
           barrier.bdr_c2_ap_per_v2 == 0.0;
}

bool cuda_ok(cudaError_t rc, const char *what, std::string &error)
{
    if (rc == cudaSuccess) {
        return true;
    }
    error = std::string("FEM GPU MTJ tunnel Robin ") + what + " failed: " +
            cudaGetErrorString(rc);
    return false;
}

bool cudss_ok(cudssStatus_t st, const char *what, std::string &error)
{
    if (st == CUDSS_STATUS_SUCCESS) {
        return true;
    }
    error = std::string("FEM GPU MTJ tunnel Robin cuDSS ") + what +
            " failed with status " + std::to_string(static_cast<int>(st));
    return false;
}

template <typename T>
void free_dev(T *&ptr) noexcept
{
    if (ptr != nullptr) {
        cudaFree(ptr);
        ptr = nullptr;
    }
}

template <typename T>
void free_pinned(T *&ptr) noexcept
{
    if (ptr != nullptr) {
        cudaFreeHost(ptr);
        ptr = nullptr;
    }
}

template <typename T>
bool alloc_upload(
    const std::vector<T> &host_vec,
    T *&device_ptr,
    uint64_t &bytes_counter,
    const char *label,
    std::string &error)
{
    if (host_vec.empty()) {
        device_ptr = nullptr;
        return true;
    }
    const size_t bytes = host_vec.size() * sizeof(T);
    if (!cuda_ok(cudaMalloc(reinterpret_cast<void **>(&device_ptr), bytes), label, error) ||
        !cuda_ok(cudaMemcpy(device_ptr, host_vec.data(), bytes, cudaMemcpyHostToDevice),
                 label, error)) {
        return false;
    }
    bytes_counter += static_cast<uint64_t>(bytes);
    return true;
}

template <typename T>
bool alloc_zero(
    size_t count,
    T *&device_ptr,
    uint64_t &bytes_counter,
    const char *label,
    std::string &error)
{
    if (count == 0u) {
        device_ptr = nullptr;
        return true;
    }
    const size_t bytes = count * sizeof(T);
    if (!cuda_ok(cudaMalloc(reinterpret_cast<void **>(&device_ptr), bytes), label, error) ||
        !cuda_ok(cudaMemset(device_ptr, 0, bytes), label, error)) {
        return false;
    }
    bytes_counter += static_cast<uint64_t>(bytes);
    return true;
}

// ---------- GPU Kernels ----------

__global__ void validate_and_extract_unit_m_kernel(
    const double *__restrict__ mx,
    const double *__restrict__ my,
    const double *__restrict__ mz,
    const uint8_t *__restrict__ active_dof,
    double *__restrict__ out_unit_mx,
    double *__restrict__ out_unit_my,
    double *__restrict__ out_unit_mz,
    uint32_t *__restrict__ d_bad_mag_flag,
    int n_nodes)
{
    const int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= n_nodes) {
        return;
    }
    const double x = mx[i];
    const double y = my[i];
    const double z = mz[i];
    const double nrm = sqrt(x * x + y * y + z * z);
    if (!isfinite(x) || !isfinite(y) || !isfinite(z) || nrm <= 1.0e-12) {
        if (active_dof[i] != 0u && d_bad_mag_flag != nullptr) {
            *d_bad_mag_flag = 1u;
        }
        out_unit_mx[i] = 0.0;
        out_unit_my[i] = 0.0;
        out_unit_mz[i] = 1.0;
    } else {
        const double inv = 1.0 / nrm;
        out_unit_mx[i] = x * inv;
        out_unit_my[i] = y * inv;
        out_unit_mz[i] = z * inv;
    }
}

__global__ void facet_robin_assemble_kernel(
    int n_facets,
    const uint32_t *__restrict__ m0,
    const uint32_t *__restrict__ m1,
    const uint32_t *__restrict__ m2,
    const uint32_t *__restrict__ p0,
    const uint32_t *__restrict__ p1,
    const uint32_t *__restrict__ p2,
    const double *__restrict__ area_arr,
    const double *__restrict__ umx,
    const double *__restrict__ umy,
    const double *__restrict__ umz,
    const double *__restrict__ phi_eval,
    const double *__restrict__ phi_dir_rhs,
    fullmag_mtj_tunnel_barrier_desc_v1 barrier,
    bool assemble_m6,
    bool assemble_res,
    bool assemble_dir_rhs,
    double *__restrict__ out_facet_m6,
    double *__restrict__ out_facet_r3,
    double *__restrict__ out_facet_current,
    double *__restrict__ out_facet_weighted_dphi,
    double *__restrict__ out_facet_max_abs_dphi,
    double *__restrict__ out_facet_mean_dphi)
{
    const int f = blockIdx.x * blockDim.x + threadIdx.x;
    if (f >= n_facets) {
        return;
    }

    const uint32_t ma[3] = {m0[f], m1[f], m2[f]};
    const uint32_t pa[3] = {p0[f], p1[f], p2[f]};
    const double area = area_arr[f];

    double m6[6] = {0.0, 0.0, 0.0, 0.0, 0.0, 0.0};
    double r3[3] = {0.0, 0.0, 0.0};
    double f_cur = 0.0;
    double f_wdphi = 0.0;
    double f_max_dphi = 0.0;

    for (int q = 0; q < 7; ++q) {
        double l0 = 0.0, l1 = 0.0, l2 = 0.0, wt = 0.0;
        tri7_bary(q, l0, l1, l2, wt);
        const double lam[3] = {l0, l1, l2};
        const double wq_area = wt * area;

        const double mmx = l0 * umx[ma[0]] + l1 * umx[ma[1]] + l2 * umx[ma[2]];
        const double mmy = l0 * umy[ma[0]] + l1 * umy[ma[1]] + l2 * umy[ma[2]];
        const double mmz = l0 * umz[ma[0]] + l1 * umz[ma[1]] + l2 * umz[ma[2]];
        const double mpx = l0 * umx[pa[0]] + l1 * umx[pa[1]] + l2 * umx[pa[2]];
        const double mpy = l0 * umy[pa[0]] + l1 * umy[pa[1]] + l2 * umy[pa[2]];
        const double mpz = l0 * umz[pa[0]] + l1 * umz[pa[1]] + l2 * umz[pa[2]];

        const double norm_m = sqrt(mmx * mmx + mmy * mmy + mmz * mmz);
        const double norm_p = sqrt(mpx * mpx + mpy * mpy + mpz * mpz);
        double cos_theta = 1.0;
        if (norm_m > 1.0e-15 && norm_p > 1.0e-15) {
            cos_theta = (mmx * mpx + mmy * mpy + mmz * mpz) / (norm_m * norm_p);
        }

        double dphi_eval = 0.0;
        if (phi_eval != nullptr) {
            const double pm = l0 * phi_eval[ma[0]] + l1 * phi_eval[ma[1]] + l2 * phi_eval[ma[2]];
            const double pp = l0 * phi_eval[pa[0]] + l1 * phi_eval[pa[1]] + l2 * phi_eval[pa[2]];
            dphi_eval = pm - pp;
        }

        const BdrConductanceEval bdr = eval_bdr_conductance(
            barrier.g_p_s_per_m2,
            barrier.g_ap_s_per_m2,
            barrier.v_half_v,
            barrier.bdr_c1_p_per_v,
            barrier.bdr_c2_p_per_v2,
            barrier.bdr_c1_ap_per_v,
            barrier.bdr_c2_ap_per_v2,
            cos_theta,
            dphi_eval);

        if (phi_eval != nullptr) {
            const double flux_wq = wq_area * bdr.g_chord * dphi_eval;
            f_cur += flux_wq;
            f_wdphi += wq_area * dphi_eval;
            f_max_dphi = fmax(f_max_dphi, fabs(dphi_eval));
            if (assemble_res) {
                r3[0] += flux_wq * l0;
                r3[1] += flux_wq * l1;
                r3[2] += flux_wq * l2;
            }
        }

        const double g_jac =
            (isfinite(bdr.g_diff) && bdr.g_diff > 0.0) ? bdr.g_diff : bdr.g_chord;
        const double k_wq = wq_area * g_jac;

        if (assemble_dir_rhs && phi_dir_rhs != nullptr) {
            const double pm =
                l0 * phi_dir_rhs[ma[0]] + l1 * phi_dir_rhs[ma[1]] + l2 * phi_dir_rhs[ma[2]];
            const double pp =
                l0 * phi_dir_rhs[pa[0]] + l1 * phi_dir_rhs[pa[1]] + l2 * phi_dir_rhs[pa[2]];
            const double rhs_wq = k_wq * (pm - pp);
            r3[0] += rhs_wq * l0;
            r3[1] += rhs_wq * l1;
            r3[2] += rhs_wq * l2;
        }

        if (assemble_m6) {
            m6[0] += k_wq * lam[0] * lam[0];
            m6[1] += k_wq * lam[0] * lam[1];
            m6[2] += k_wq * lam[0] * lam[2];
            m6[3] += k_wq * lam[1] * lam[1];
            m6[4] += k_wq * lam[1] * lam[2];
            m6[5] += k_wq * lam[2] * lam[2];
        }
    }

    if (assemble_m6 && out_facet_m6 != nullptr) {
        const int base = f * 6;
        for (int k = 0; k < 6; ++k) {
            out_facet_m6[base + k] = m6[k];
        }
    }
    if ((assemble_res || assemble_dir_rhs) && out_facet_r3 != nullptr) {
        const int base = f * 3;
        for (int k = 0; k < 3; ++k) {
            out_facet_r3[base + k] = r3[k];
        }
    }
    if (phi_eval != nullptr) {
        if (out_facet_current != nullptr) {
            out_facet_current[f] = f_cur;
        }
        if (out_facet_weighted_dphi != nullptr) {
            out_facet_weighted_dphi[f] = f_wdphi;
        }
        if (out_facet_max_abs_dphi != nullptr) {
            out_facet_max_abs_dphi[f] = f_max_dphi;
        }
        if (out_facet_mean_dphi != nullptr) {
            const double mean_df =
                ((phi_eval[ma[0]] - phi_eval[pa[0]]) +
                 (phi_eval[ma[1]] - phi_eval[pa[1]]) +
                 (phi_eval[ma[2]] - phi_eval[pa[2]])) / 3.0;
            out_facet_mean_dphi[f] = mean_df;
        }
    }
}

__global__ void facet_gtan_assemble_kernel(
    int n_facets,
    const uint32_t *__restrict__ m0,
    const uint32_t *__restrict__ m1,
    const uint32_t *__restrict__ m2,
    const uint32_t *__restrict__ p0,
    const uint32_t *__restrict__ p1,
    const uint32_t *__restrict__ p2,
    const double *__restrict__ area_arr,
    const double *__restrict__ umx,
    const double *__restrict__ umy,
    const double *__restrict__ umz,
    const double *__restrict__ phi_eval,
    const double *__restrict__ psi,
    fullmag_mtj_tunnel_barrier_desc_v1 barrier,
    double *__restrict__ out_facet_gtan)
{
    const int f = blockIdx.x * blockDim.x + threadIdx.x;
    if (f >= n_facets) {
        return;
    }
    const uint32_t ma[3] = {m0[f], m1[f], m2[f]};
    const uint32_t pa[3] = {p0[f], p1[f], p2[f]};
    const double area = area_arr[f];

    double g_sum = 0.0;
    for (int q = 0; q < 7; ++q) {
        double l0 = 0.0, l1 = 0.0, l2 = 0.0, wt = 0.0;
        tri7_bary(q, l0, l1, l2, wt);
        const double wq_area = wt * area;

        const double mmx = l0 * umx[ma[0]] + l1 * umx[ma[1]] + l2 * umx[ma[2]];
        const double mmy = l0 * umy[ma[0]] + l1 * umy[ma[1]] + l2 * umy[ma[2]];
        const double mmz = l0 * umz[ma[0]] + l1 * umz[ma[1]] + l2 * umz[ma[2]];
        const double mpx = l0 * umx[pa[0]] + l1 * umx[pa[1]] + l2 * umx[pa[2]];
        const double mpy = l0 * umy[pa[0]] + l1 * umy[pa[1]] + l2 * umy[pa[2]];
        const double mpz = l0 * umz[pa[0]] + l1 * umz[pa[1]] + l2 * umz[pa[2]];

        const double norm_m = sqrt(mmx * mmx + mmy * mmy + mmz * mmz);
        const double norm_p = sqrt(mpx * mpx + mpy * mpy + mpz * mpz);
        double cos_theta = 1.0;
        if (norm_m > 1.0e-15 && norm_p > 1.0e-15) {
            cos_theta = (mmx * mpx + mmy * mpy + mmz * mpz) / (norm_m * norm_p);
        }

        double dphi_eval = 0.0;
        if (phi_eval != nullptr) {
            const double pm = l0 * phi_eval[ma[0]] + l1 * phi_eval[ma[1]] + l2 * phi_eval[ma[2]];
            const double pp = l0 * phi_eval[pa[0]] + l1 * phi_eval[pa[1]] + l2 * phi_eval[pa[2]];
            dphi_eval = pm - pp;
        }
        const double psim = l0 * psi[ma[0]] + l1 * psi[ma[1]] + l2 * psi[ma[2]];
        const double psip = l0 * psi[pa[0]] + l1 * psi[pa[1]] + l2 * psi[pa[2]];

        const BdrConductanceEval bdr = eval_bdr_conductance(
            barrier.g_p_s_per_m2,
            barrier.g_ap_s_per_m2,
            barrier.v_half_v,
            barrier.bdr_c1_p_per_v,
            barrier.bdr_c2_p_per_v2,
            barrier.bdr_c1_ap_per_v,
            barrier.bdr_c2_ap_per_v2,
            cos_theta,
            dphi_eval);
        g_sum += wq_area * bdr.g_diff * (psim - psip);
    }
    out_facet_gtan[f] = g_sum;
}

__global__ void csr_gather_lower_vals_kernel(
    int lower_nnz,
    const double *__restrict__ base_vals,
    const uint32_t *__restrict__ csr_bar_offsets,
    const uint32_t *__restrict__ csr_bar_facet,
    const uint8_t *__restrict__ csr_bar_pair_sign,
    const double *__restrict__ facet_m6,
    double *__restrict__ out_lower_vals)
{
    const int idx = blockIdx.x * blockDim.x + threadIdx.x;
    if (idx >= lower_nnz) {
        return;
    }
    double val = base_vals[idx];
    const uint32_t begin = csr_bar_offsets[idx];
    const uint32_t end = csr_bar_offsets[idx + 1];
    for (uint32_t k = begin; k < end; ++k) {
        const uint32_t f = csr_bar_facet[k];
        const uint8_t ps = csr_bar_pair_sign[k];
        const int pair_idx = static_cast<int>(ps & 7u);
        const double sgn = ((ps & 0x80u) != 0u) ? -1.0 : 1.0;
        val += sgn * facet_m6[static_cast<size_t>(f) * 6u + pair_idx];
    }
    out_lower_vals[idx] = val;
}

__global__ void residual_and_rhs_gather_kernel(
    int n_nodes,
    const int32_t *__restrict__ k_row_ptr,
    const int32_t *__restrict__ k_col_idx,
    const double *__restrict__ k_vals,
    const uint32_t *__restrict__ node_bar_offsets,
    const uint32_t *__restrict__ node_bar_facet,
    const uint8_t *__restrict__ node_bar_side_corner,
    const double *__restrict__ facet_r3,
    const uint8_t *__restrict__ is_essential,
    const double *__restrict__ phi_in,
    double *__restrict__ out_res_total,
    double *__restrict__ out_sys_rhs,
    double *__restrict__ out_free_res_sq)
{
    const int d = blockIdx.x * blockDim.x + threadIdx.x;
    if (d >= n_nodes) {
        return;
    }
    double k_phi = 0.0;
    const int32_t k_begin = k_row_ptr[d];
    const int32_t k_end = k_row_ptr[d + 1];
    for (int32_t j = k_begin; j < k_end; ++j) {
        k_phi += k_vals[j] * phi_in[k_col_idx[j]];
    }
    double r_val = 0.0;
    const uint32_t b_begin = node_bar_offsets[d];
    const uint32_t b_end = node_bar_offsets[d + 1];
    for (uint32_t k = b_begin; k < b_end; ++k) {
        const uint32_t f = node_bar_facet[k];
        const uint8_t sc = node_bar_side_corner[k];
        const double sgn = ((sc >> 2u) == 0u) ? 1.0 : -1.0;
        const uint32_t corner = static_cast<uint32_t>(sc & 3u);
        r_val += sgn * facet_r3[static_cast<size_t>(f) * 3u + corner];
    }
    const double total = k_phi + r_val;
    if (out_res_total != nullptr) {
        out_res_total[d] = total;
    }
    const bool ess = (is_essential[d] != 0u);
    if (out_sys_rhs != nullptr) {
        out_sys_rhs[d] = ess ? 0.0 : -total;
    }
    if (out_free_res_sq != nullptr) {
        out_free_res_sq[d] = ess ? 0.0 : (total * total);
    }
}

__global__ void volumetric_2b_facet_eval_kernel(
    int n_facets,
    const uint32_t *__restrict__ m0,
    const uint32_t *__restrict__ m1,
    const uint32_t *__restrict__ m2,
    const uint32_t *__restrict__ p0,
    const uint32_t *__restrict__ p1,
    const uint32_t *__restrict__ p2,
    const double *__restrict__ area_arr,
    const double *__restrict__ umx,
    const double *__restrict__ umy,
    const double *__restrict__ umz,
    const double *__restrict__ phi_eval,
    fullmag_mtj_tunnel_barrier_desc_v1 barrier,
    double barrier_thickness_m,
    bool write_jac,
    double *__restrict__ out_facet_sigma_eff,
    double *__restrict__ out_facet_sigma_jac,
    double *__restrict__ out_facet_weighted_dphi,
    double *__restrict__ out_facet_max_abs_dphi,
    double *__restrict__ out_facet_mean_dphi)
{
    const int f = blockIdx.x * blockDim.x + threadIdx.x;
    if (f >= n_facets) {
        return;
    }
    const uint32_t ma[3] = {m0[f], m1[f], m2[f]};
    const uint32_t pa[3] = {p0[f], p1[f], p2[f]};

    const double mmx = umx[ma[0]] + umx[ma[1]] + umx[ma[2]];
    const double mmy = umy[ma[0]] + umy[ma[1]] + umy[ma[2]];
    const double mmz = umz[ma[0]] + umz[ma[1]] + umz[ma[2]];
    const double mpx = umx[pa[0]] + umx[pa[1]] + umx[pa[2]];
    const double mpy = umy[pa[0]] + umy[pa[1]] + umy[pa[2]];
    const double mpz = umz[pa[0]] + umz[pa[1]] + umz[pa[2]];

    const double norm_m = sqrt(mmx * mmx + mmy * mmy + mmz * mmz);
    const double norm_p = sqrt(mpx * mpx + mpy * mpy + mpz * mpz);
    double cos_theta = 1.0;
    if (norm_m > 1.0e-15 && norm_p > 1.0e-15) {
        cos_theta = (mmx * mpx + mmy * mpy + mmz * mpz) / (norm_m * norm_p);
        cos_theta = fmin(1.0, fmax(-1.0, cos_theta));
    }

    double delta_phi = 0.0;
    if (phi_eval != nullptr) {
        delta_phi =
            ((phi_eval[ma[0]] + phi_eval[ma[1]] + phi_eval[ma[2]]) -
             (phi_eval[pa[0]] + phi_eval[pa[1]] + phi_eval[pa[2]])) / 3.0;
    }

    const BdrConductanceEval bdr = eval_bdr_conductance(
        barrier.g_p_s_per_m2,
        barrier.g_ap_s_per_m2,
        barrier.v_half_v,
        barrier.bdr_c1_p_per_v,
        barrier.bdr_c2_p_per_v2,
        barrier.bdr_c1_ap_per_v,
        barrier.bdr_c2_ap_per_v2,
        cos_theta,
        delta_phi);

    if (out_facet_sigma_eff != nullptr) {
        out_facet_sigma_eff[f] = barrier_thickness_m * bdr.g_chord;
    }
    if (write_jac && out_facet_sigma_jac != nullptr) {
        const double g_jac =
            (isfinite(bdr.g_diff) && bdr.g_diff > 0.0) ? bdr.g_diff : bdr.g_chord;
        out_facet_sigma_jac[f] = barrier_thickness_m * g_jac;
    }
    if (phi_eval != nullptr) {
        if (out_facet_weighted_dphi != nullptr) {
            out_facet_weighted_dphi[f] = area_arr[f] * delta_phi;
        }
        if (out_facet_max_abs_dphi != nullptr) {
            out_facet_max_abs_dphi[f] = fabs(delta_phi);
        }
        if (out_facet_mean_dphi != nullptr) {
            out_facet_mean_dphi[f] = delta_phi;
        }
    }
}

__global__ void volumetric_2b_elem_res_kernel(
    int n_bar_elems,
    const uint32_t *__restrict__ bar_elem_dofs,
    const uint32_t *__restrict__ bar_elem_facet_idx,
    const double *__restrict__ bar_elem_k_unit,
    const double *__restrict__ bar_elem_flux_vec,
    const double *__restrict__ facet_sigma_eff,
    const double *__restrict__ facet_sigma_jac,
    const double *__restrict__ phi_eval,
    const double *__restrict__ phi_dir_rhs,
    bool assemble_res,
    bool assemble_dir_rhs,
    double *__restrict__ out_bar_elem_r6,
    double *__restrict__ out_bar_elem_cur)
{
    const int e = blockIdx.x * blockDim.x + threadIdx.x;
    if (e >= n_bar_elems) {
        return;
    }
    const int base_d = e * 6;
    const int base_k = e * 36;
    uint32_t d[6];
    for (int a = 0; a < 6; ++a) {
        d[a] = bar_elem_dofs[base_d + a];
    }
    const uint32_t f = bar_elem_facet_idx[e];
    const double sigma_eff = facet_sigma_eff[f];
    const double sigma_jac = facet_sigma_jac[f];

    double r[6] = {0.0, 0.0, 0.0, 0.0, 0.0, 0.0};
    if (assemble_res && phi_eval != nullptr) {
        double pe[6];
        double i_e = 0.0;
        for (int a = 0; a < 6; ++a) {
            pe[a] = phi_eval[d[a]];
            i_e += bar_elem_flux_vec[base_d + a] * pe[a];
        }
        if (out_bar_elem_cur != nullptr) {
            out_bar_elem_cur[e] = sigma_eff * i_e;
        }
        for (int a = 0; a < 6; ++a) {
            double kphi = 0.0;
            const int row = base_k + a * 6;
            for (int b = 0; b < 6; ++b) {
                kphi += bar_elem_k_unit[row + b] * pe[b];
            }
            r[a] += sigma_eff * kphi;
        }
    }
    if (assemble_dir_rhs && phi_dir_rhs != nullptr) {
        double pd[6];
        for (int a = 0; a < 6; ++a) {
            pd[a] = phi_dir_rhs[d[a]];
        }
        for (int a = 0; a < 6; ++a) {
            double kphi = 0.0;
            const int row = base_k + a * 6;
            for (int b = 0; b < 6; ++b) {
                kphi += bar_elem_k_unit[row + b] * pd[b];
            }
            r[a] += sigma_jac * kphi;
        }
    }
    if (out_bar_elem_r6 != nullptr) {
        for (int a = 0; a < 6; ++a) {
            out_bar_elem_r6[base_d + a] = r[a];
        }
    }
}

__global__ void volumetric_2b_elem_gtan_kernel(
    int n_bar_elems,
    const uint32_t *__restrict__ bar_elem_dofs,
    const uint32_t *__restrict__ bar_elem_facet_idx,
    const double *__restrict__ bar_elem_flux_vec,
    const double *__restrict__ facet_sigma_jac,
    const double *__restrict__ psi,
    double *__restrict__ out_bar_elem_gtan)
{
    const int e = blockIdx.x * blockDim.x + threadIdx.x;
    if (e >= n_bar_elems) {
        return;
    }
    const int base_d = e * 6;
    const double sigma_jac = facet_sigma_jac[bar_elem_facet_idx[e]];
    double dot = 0.0;
    for (int a = 0; a < 6; ++a) {
        dot += bar_elem_flux_vec[base_d + a] * psi[bar_elem_dofs[base_d + a]];
    }
    out_bar_elem_gtan[e] = sigma_jac * dot;
}

__global__ void volumetric_2b_facet_sum_kernel(
    int n_facets,
    const uint32_t *__restrict__ facet_2b_offsets,
    const uint32_t *__restrict__ facet_2b_elems,
    const double *__restrict__ elem_scalars,
    double *__restrict__ out_facet_scalars)
{
    const int f = blockIdx.x * blockDim.x + threadIdx.x;
    if (f >= n_facets) {
        return;
    }
    double sum = 0.0;
    const uint32_t begin = facet_2b_offsets[f];
    const uint32_t end = facet_2b_offsets[f + 1];
    for (uint32_t k = begin; k < end; ++k) {
        sum += elem_scalars[facet_2b_elems[k]];
    }
    out_facet_scalars[f] = sum;
}

__global__ void csr_gather_lower_vals_2b_kernel(
    int lower_nnz,
    const double *__restrict__ base_vals,
    const uint32_t *__restrict__ csr_2b_offsets,
    const uint32_t *__restrict__ csr_2b_facet,
    const double *__restrict__ csr_2b_kunit,
    const double *__restrict__ facet_sigma_jac,
    double *__restrict__ out_lower_vals)
{
    const int idx = blockIdx.x * blockDim.x + threadIdx.x;
    if (idx >= lower_nnz) {
        return;
    }
    double val = base_vals[idx];
    const uint32_t begin = csr_2b_offsets[idx];
    const uint32_t end = csr_2b_offsets[idx + 1];
    for (uint32_t k = begin; k < end; ++k) {
        val += csr_2b_kunit[k] * facet_sigma_jac[csr_2b_facet[k]];
    }
    out_lower_vals[idx] = val;
}

__global__ void residual_and_rhs_gather_2b_kernel(
    int n_nodes,
    const int32_t *__restrict__ k_row_ptr,
    const int32_t *__restrict__ k_col_idx,
    const double *__restrict__ k_vals,
    const uint32_t *__restrict__ node_2b_offsets,
    const uint32_t *__restrict__ node_2b_elem_slot,
    const double *__restrict__ bar_elem_r6,
    const uint8_t *__restrict__ is_essential,
    const double *__restrict__ phi_in,
    double *__restrict__ out_res_total,
    double *__restrict__ out_sys_rhs,
    double *__restrict__ out_free_res_sq)
{
    const int d = blockIdx.x * blockDim.x + threadIdx.x;
    if (d >= n_nodes) {
        return;
    }
    double k_phi = 0.0;
    const int32_t k_begin = k_row_ptr[d];
    const int32_t k_end = k_row_ptr[d + 1];
    for (int32_t j = k_begin; j < k_end; ++j) {
        k_phi += k_vals[j] * phi_in[k_col_idx[j]];
    }
    double r_val = 0.0;
    const uint32_t b_begin = node_2b_offsets[d];
    const uint32_t b_end = node_2b_offsets[d + 1];
    for (uint32_t k = b_begin; k < b_end; ++k) {
        r_val += bar_elem_r6[node_2b_elem_slot[k]];
    }
    const double total = k_phi + r_val;
    if (out_res_total != nullptr) {
        out_res_total[d] = total;
    }
    const bool ess = (is_essential[d] != 0u);
    if (out_sys_rhs != nullptr) {
        out_sys_rhs[d] = ess ? 0.0 : -total;
    }
    if (out_free_res_sq != nullptr) {
        out_free_res_sq[d] = ess ? 0.0 : (total * total);
    }
}

__global__ void gather_terminal_current_terms_kernel(
    int m_count,
    const uint32_t *__restrict__ minus_term_nodes,
    const double *__restrict__ res_total,
    double *__restrict__ out_terms)
{
    const int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i < m_count) {
        out_terms[i] = res_total[minus_term_nodes[i]];
    }
}

__global__ void init_phi_dirichlet_kernel(
    int n_nodes,
    const uint8_t *__restrict__ node_role,
    double v_minus,
    double v_plus,
    double *__restrict__ out_phi)
{
    // node_role: 0 = free/active non-terminal, 1 = minus terminal, 2 = plus terminal, 3 = inactive
    const int d = blockIdx.x * blockDim.x + threadIdx.x;
    if (d >= n_nodes) {
        return;
    }
    const uint8_t r = node_role[d];
    if (r == 1u) {
        out_phi[d] = v_minus;
    } else if (r == 2u) {
        out_phi[d] = v_plus;
    } else {
        out_phi[d] = 0.0;
    }
}

__global__ void fill_active_phi_kernel(
    int n_nodes,
    const uint8_t *__restrict__ active_dof,
    double val,
    double *__restrict__ out_phi)
{
    const int d = blockIdx.x * blockDim.x + threadIdx.x;
    if (d < n_nodes) {
        out_phi[d] = (active_dof[d] != 0u) ? val : 0.0;
    }
}

__global__ void add_and_clamp_solution_kernel(
    int n_nodes,
    const uint8_t *__restrict__ node_role,
    const double *__restrict__ phi_a,
    double alpha,
    const double *__restrict__ phi_b,
    double v_minus,
    double v_plus,
    double *__restrict__ out_phi)
{
    const int d = blockIdx.x * blockDim.x + threadIdx.x;
    if (d >= n_nodes) {
        return;
    }
    const uint8_t r = node_role[d];
    if (r == 1u) {
        out_phi[d] = v_minus;
    } else if (r == 2u) {
        out_phi[d] = v_plus;
    } else if (r == 3u) {
        out_phi[d] = 0.0;
    } else {
        out_phi[d] = phi_a[d] + alpha * phi_b[d];
    }
}

__global__ void clamp_existing_phi_kernel(
    int n_nodes,
    const uint8_t *__restrict__ node_role,
    double v_minus,
    double v_plus,
    double *__restrict__ phi)
{
    const int d = blockIdx.x * blockDim.x + threadIdx.x;
    if (d >= n_nodes) {
        return;
    }
    const uint8_t r = node_role[d];
    if (r == 1u) {
        phi[d] = v_minus;
    } else if (r == 2u) {
        phi[d] = v_plus;
    } else if (r == 3u) {
        phi[d] = 0.0;
    }
}

__global__ void sq_vector_kernel(
    int n,
    const double *__restrict__ x,
    double *__restrict__ out_sq)
{
    const int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i < n) {
        const double v = x[i];
        out_sq[i] = v * v;
    }
}

__global__ void compute_barrier_dm_sq_kernel(
    int n_bn,
    const uint32_t *__restrict__ barrier_nodes,
    const double *__restrict__ mx,
    const double *__restrict__ my,
    const double *__restrict__ mz,
    const double *__restrict__ ref_m,
    double *__restrict__ out_dm_sq)
{
    const int k = blockIdx.x * blockDim.x + threadIdx.x;
    if (k < n_bn) {
        const uint32_t nid = barrier_nodes[k];
        const size_t rb = static_cast<size_t>(k) * 3u;
        const double dx = mx[nid] - ref_m[rb + 0u];
        const double dy = my[nid] - ref_m[rb + 1u];
        const double dz = mz[nid] - ref_m[rb + 2u];
        out_dm_sq[k] = dx * dx + dy * dy + dz * dz;
    }
}

__global__ void update_barrier_ref_m_kernel(
    int n_bn,
    const uint32_t *__restrict__ barrier_nodes,
    const double *__restrict__ mx,
    const double *__restrict__ my,
    const double *__restrict__ mz,
    double *__restrict__ out_ref_m)
{
    const int k = blockIdx.x * blockDim.x + threadIdx.x;
    if (k < n_bn) {
        const uint32_t nid = barrier_nodes[k];
        const size_t rb = static_cast<size_t>(k) * 3u;
        out_ref_m[rb + 0u] = mx[nid];
        out_ref_m[rb + 1u] = my[nid];
        out_ref_m[rb + 2u] = mz[nid];
    }
}

template <bool IsMax>
__global__ void reduce_stage1_kernel(
    const double *__restrict__ in,
    int count,
    double *__restrict__ block_out)
{
    typedef cub::BlockReduce<double, kBlockSize> BlockReduce;
    __shared__ typename BlockReduce::TempStorage temp_storage;
    const int i = blockIdx.x * blockDim.x + threadIdx.x;
    const double v = (i < count) ? in[i] : 0.0;
    const double agg = IsMax
        ? BlockReduce(temp_storage).Reduce(v, cub::Max())
        : BlockReduce(temp_storage).Sum(v);
    if (threadIdx.x == 0) {
        block_out[blockIdx.x] = agg;
    }
}

template <bool IsMax>
__global__ void reduce_stage2_kernel(
    const double *__restrict__ block_in,
    int block_count,
    double *__restrict__ out)
{
    typedef cub::BlockReduce<double, kBlockSize> BlockReduce;
    __shared__ typename BlockReduce::TempStorage temp_storage;
    double v = 0.0;
    for (int i = threadIdx.x; i < block_count; i += kBlockSize) {
        v = IsMax ? fmax(v, block_in[i]) : (v + block_in[i]);
    }
    const double total = IsMax
        ? BlockReduce(temp_storage).Reduce(v, cub::Max())
        : BlockReduce(temp_storage).Sum(v);
    if (threadIdx.x == 0) {
        *out = total;
    }
}

__global__ void divide_scalar_kernel(const double *num, double denom, double *out)
{
    if (blockIdx.x == 0 && threadIdx.x == 0) {
        *out = *num / denom;
    }
}

__global__ void finalize_unit_scalars_kernel(
    const double *__restrict__ d_current_a,
    const double *__restrict__ d_term_current_a,
    const double *__restrict__ d_weighted_dphi_sum,
    const double *__restrict__ d_max_abs_dphi,
    double total_area,
    GpuUnitScalars *__restrict__ out_unit)
{
    if (blockIdx.x != 0 || threadIdx.x != 0) {
        return;
    }
    const double cur = *d_current_a;
    const double tcur = *d_term_current_a;
    out_unit->current_a = cur;
    out_unit->terminal_current_a = tcur;
    out_unit->mean_delta_phi_v = (total_area > 0.0) ? (*d_weighted_dphi_sum / total_area) : 0.0;
    out_unit->max_abs_delta_phi_v = *d_max_abs_dphi;
    out_unit->resistance_ohm = (fabs(cur) > 1.0e-30) ? (1.0 / cur) : 0.0;
    out_unit->flux_balance_rel_error =
        (fabs(cur) > 1.0e-30) ? (fabs(tcur - cur) / fabs(cur)) : fabs(tcur);
}

__global__ void scale_unit_potential_and_facets_kernel(
    int n_nodes,
    int n_facets,
    const uint8_t *__restrict__ active_dof,
    const double *__restrict__ unit_phi,
    const double *__restrict__ unit_facet_dphi,
    const double *__restrict__ unit_facet_current,
    const double *__restrict__ d_v_minus_ptr,
    double v_minus_scalar,
    double v_plus_scalar,
    double *__restrict__ out_phi,
    double *__restrict__ out_facet_dphi,
    double *__restrict__ out_facet_current)
{
    const double vm = (d_v_minus_ptr != nullptr) ? *d_v_minus_ptr : v_minus_scalar;
    const double vp = (d_v_minus_ptr != nullptr) ? 0.0 : v_plus_scalar;
    const double dv = vm - vp;
    const bool zero_bias = (fabs(dv) <= 1.0e-30);

    const int tid = blockIdx.x * blockDim.x + threadIdx.x;
    if (tid < n_nodes) {
        if (active_dof[tid] == 0u) {
            out_phi[tid] = 0.0;
        } else {
            out_phi[tid] = zero_bias ? vp : (vp + dv * unit_phi[tid]);
        }
    }
    if (tid < n_facets) {
        out_facet_dphi[tid] = zero_bias ? 0.0 : (dv * unit_facet_dphi[tid]);
        if (out_facet_current != nullptr && unit_facet_current != nullptr) {
            out_facet_current[tid] = zero_bias ? 0.0 : (dv * unit_facet_current[tid]);
        }
    }
}

__global__ void publish_vcma_delta_phi_kernel(
    int vcma_count,
    int n_facets,
    const uint32_t *__restrict__ vcma_map,
    const double *__restrict__ facet_dphi,
    double *__restrict__ out_vcma_dphi)
{
    const int k = blockIdx.x * blockDim.x + threadIdx.x;
    if (k < vcma_count) {
        const uint32_t f_idx = vcma_map[k];
        out_vcma_dphi[k] = (f_idx < static_cast<uint32_t>(n_facets)) ? facet_dphi[f_idx] : 0.0;
    }
}

__global__ void publish_linear_stage_scalars_kernel(
    const GpuUnitScalars *__restrict__ unit,
    const double *__restrict__ d_v_minus_ptr,
    double v_minus_scalar,
    double v_plus_scalar,
    bool unit_valid,
    bool count_solve,
    bool count_cache_hit,
    double v_breakdown_v,
    uint32_t breakdown_policy,
    const uint32_t *__restrict__ d_circuit_converged_ptr,
    const uint32_t *__restrict__ d_bad_mag_ptr,
    GpuTunnelScalars *__restrict__ s)
{
    if (blockIdx.x != 0 || threadIdx.x != 0) {
        return;
    }
    const double vm = (d_v_minus_ptr != nullptr) ? *d_v_minus_ptr : v_minus_scalar;
    const double vp = (d_v_minus_ptr != nullptr) ? 0.0 : v_plus_scalar;
    const double dv = vm - vp;
    const bool zero_bias = (fabs(dv) <= 1.0e-30);

    s->abort_flag = 0u;
    s->minus_terminal_potential_v = vm;
    s->plus_terminal_potential_v = vp;
    s->unit_potential_valid = unit_valid ? 1u : 0u;
    s->has_valid_solution = 1u;
    s->last_newton_iterations = 0u;
    s->last_linear_iterations = (zero_bias && d_v_minus_ptr == nullptr) ? 0u : 1u;
    s->last_converged = 1u;
    if (count_solve) {
        s->solve_count += 1u;
    }
    if (count_cache_hit) {
        s->cache_hit_count += 1u;
    }

    if (zero_bias) {
        s->current_a = 0.0;
        s->terminal_current_a = 0.0;
        s->mean_delta_phi_v = 0.0;
        s->max_abs_delta_phi_v = 0.0;
        s->resistance_ohm =
            (d_v_minus_ptr != nullptr && unit->resistance_ohm > 0.0) ? unit->resistance_ohm : 0.0;
        s->flux_balance_rel_error = 0.0;
    } else {
        s->current_a = dv * unit->current_a;
        s->terminal_current_a = dv * unit->terminal_current_a;
        s->mean_delta_phi_v = dv * unit->mean_delta_phi_v;
        s->max_abs_delta_phi_v = fabs(dv) * unit->max_abs_delta_phi_v;
        s->resistance_ohm = unit->resistance_ohm;
        s->flux_balance_rel_error = unit->flux_balance_rel_error;
    }

    s->breakdown_ratio = (v_breakdown_v > 0.0) ? (s->max_abs_delta_phi_v / v_breakdown_v) : 0.0;
    if (s->max_abs_delta_phi_v > v_breakdown_v) {
        s->breakdown_triggered = 1u;
        if (breakdown_policy == FULLMAG_MTJ_BREAKDOWN_ABORT_STAGE) {
            s->abort_flag |= kAbortBreakdownBit;
        } else {
            s->breakdown_warning_count += 1u;
        }
    }
    if (d_circuit_converged_ptr != nullptr && *d_circuit_converged_ptr == 0u) {
        s->abort_flag |= kAbortCircuitBit;
    }
    if (d_bad_mag_ptr != nullptr && *d_bad_mag_ptr != 0u) {
        s->abort_flag |= kAbortBadMagBit;
    }
}

__global__ void finalize_nonlinear_stage_scalars_kernel(
    const double *__restrict__ d_current_a,
    const double *__restrict__ d_term_current_a,
    const double *__restrict__ d_weighted_dphi_sum,
    const double *__restrict__ d_max_abs_dphi,
    double total_area,
    double v_minus,
    double v_plus,
    uint32_t newton_iters,
    uint32_t lin_iters,
    uint64_t add_solves,
    bool converged,
    double v_breakdown_v,
    uint32_t breakdown_policy,
    const uint32_t *__restrict__ d_bad_mag_ptr,
    GpuTunnelScalars *__restrict__ s)
{
    if (blockIdx.x != 0 || threadIdx.x != 0) {
        return;
    }
    const double dv = v_minus - v_plus;
    const double cur = *d_current_a;
    const double tcur = *d_term_current_a;

    s->abort_flag = 0u;
    s->minus_terminal_potential_v = v_minus;
    s->plus_terminal_potential_v = v_plus;
    s->current_a = cur;
    s->terminal_current_a = tcur;
    s->mean_delta_phi_v = (total_area > 0.0) ? (*d_weighted_dphi_sum / total_area) : 0.0;
    s->max_abs_delta_phi_v = *d_max_abs_dphi;
    s->resistance_ohm = (fabs(cur) > 1.0e-30) ? (dv / cur) : 0.0;
    s->flux_balance_rel_error =
        (fabs(cur) > 1.0e-30) ? (fabs(tcur - cur) / fabs(cur)) : fabs(tcur);
    s->last_newton_iterations = newton_iters;
    s->last_linear_iterations = lin_iters;
    s->last_converged = converged ? 1u : 0u;
    s->has_valid_solution = 1u;
    s->solve_count += add_solves;

    s->breakdown_ratio = (v_breakdown_v > 0.0) ? (s->max_abs_delta_phi_v / v_breakdown_v) : 0.0;
    if (s->max_abs_delta_phi_v > v_breakdown_v) {
        s->breakdown_triggered = 1u;
        if (breakdown_policy == FULLMAG_MTJ_BREAKDOWN_ABORT_STAGE) {
            s->abort_flag |= kAbortBreakdownBit;
        } else {
            s->breakdown_warning_count += 1u;
        }
    }
    if (!converged) {
        s->abort_flag |= kAbortSolverBit;
    }
    if (d_bad_mag_ptr != nullptr && *d_bad_mag_ptr != 0u) {
        s->abort_flag |= kAbortBadMagBit;
    }
}

__global__ void finalize_zero_bias_scalars_kernel(
    double v_plus,
    const double *__restrict__ d_g_tan,
    double v_minus,
    uint32_t lin_iters,
    uint64_t add_solves,
    double v_breakdown_v,
    const uint32_t *__restrict__ d_bad_mag_ptr,
    GpuTunnelScalars *__restrict__ s)
{
    if (blockIdx.x != 0 || threadIdx.x != 0) {
        return;
    }
    (void)v_breakdown_v;
    const double g_tan = (d_g_tan != nullptr) ? *d_g_tan : 0.0;
    s->abort_flag = 0u;
    s->minus_terminal_potential_v = v_minus;
    s->plus_terminal_potential_v = v_plus;
    s->current_a = 0.0;
    s->terminal_current_a = 0.0;
    s->mean_delta_phi_v = 0.0;
    s->max_abs_delta_phi_v = 0.0;
    s->resistance_ohm = (g_tan > 0.0) ? (1.0 / g_tan) : 0.0;
    s->flux_balance_rel_error = 0.0;
    s->last_newton_iterations = 0u;
    s->last_linear_iterations = lin_iters;
    s->last_converged = 1u;
    s->has_valid_solution = 1u;
    s->solve_count += add_solves;
    s->breakdown_ratio = 0.0;
    if (d_bad_mag_ptr != nullptr && *d_bad_mag_ptr != 0u) {
        s->abort_flag |= kAbortBadMagBit;
    }
}

__global__ void increment_cache_hit_and_check_breakdown_kernel(
    double v_breakdown_v,
    uint32_t breakdown_policy,
    const uint32_t *__restrict__ d_bad_mag_ptr,
    GpuTunnelScalars *__restrict__ s)
{
    if (blockIdx.x != 0 || threadIdx.x != 0) {
        return;
    }
    s->abort_flag = 0u;
    s->cache_hit_count += 1u;
    s->breakdown_ratio =
        (v_breakdown_v > 0.0) ? (s->max_abs_delta_phi_v / v_breakdown_v) : 0.0;
    if (s->max_abs_delta_phi_v > v_breakdown_v) {
        s->breakdown_triggered = 1u;
        if (breakdown_policy == FULLMAG_MTJ_BREAKDOWN_ABORT_STAGE) {
            s->abort_flag |= kAbortBreakdownBit;
        } else {
            s->breakdown_warning_count += 1u;
        }
    }
    if (d_bad_mag_ptr != nullptr && *d_bad_mag_ptr != 0u) {
        s->abort_flag |= kAbortBadMagBit;
    }
}

// ----- Oersted GPU Kernels -----

__global__ void oersted_elem_center_jz_kernel(
    int elem_count,
    const double *__restrict__ elem_sigma,
    const uint32_t *__restrict__ elem_dof_offsets,
    const int32_t *__restrict__ elem_dofs,
    const double *__restrict__ elem_center_dshape_xyz,
    const double *__restrict__ potential_v,
    double *__restrict__ out_elem_center_jz)
{
    const int ei = blockIdx.x * blockDim.x + threadIdx.x;
    if (ei >= elem_count) {
        return;
    }
    const uint32_t begin = elem_dof_offsets[ei];
    const uint32_t end = elem_dof_offsets[ei + 1];
    double gz = 0.0;
    for (uint32_t a = begin; a < end; ++a) {
        gz += elem_center_dshape_xyz[static_cast<size_t>(a) * 3u + 2u] *
              potential_v[elem_dofs[a]];
    }
    out_elem_center_jz[ei] = -elem_sigma[ei] * gz;
}

__global__ void oersted_vol_qpt_src_kernel(
    int qpt_count,
    const double *__restrict__ elem_sigma,
    const uint32_t *__restrict__ elem_dof_offsets,
    const int32_t *__restrict__ elem_dofs,
    const uint32_t *__restrict__ qpt_elem_idx,
    const double *__restrict__ qpt_w_det_j,
    const uint32_t *__restrict__ qpt_dshape_offsets,
    const double *__restrict__ qpt_dshape_xyz,
    const double *__restrict__ potential_v,
    double *__restrict__ out_src_jw_x,
    double *__restrict__ out_src_jw_y,
    double *__restrict__ out_src_jw_z)
{
    const int q = blockIdx.x * blockDim.x + threadIdx.x;
    if (q >= qpt_count) {
        return;
    }
    const uint32_t ei = qpt_elem_idx[q];
    const uint32_t d_begin = elem_dof_offsets[ei];
    const uint32_t d_end = elem_dof_offsets[ei + 1];
    const uint32_t ds_base = qpt_dshape_offsets[q];
    const uint32_t ndof = d_end - d_begin;
    double gx = 0.0, gy = 0.0, gz = 0.0;
    for (uint32_t a = 0u; a < ndof; ++a) {
        const double phi_a = potential_v[elem_dofs[d_begin + a]];
        const size_t base = static_cast<size_t>(ds_base + a) * 3u;
        gx += qpt_dshape_xyz[base + 0u] * phi_a;
        gy += qpt_dshape_xyz[base + 1u] * phi_a;
        gz += qpt_dshape_xyz[base + 2u] * phi_a;
    }
    const double scale = -elem_sigma[ei] * qpt_w_det_j[q];
    out_src_jw_x[q] = scale * gx;
    out_src_jw_y[q] = scale * gy;
    out_src_jw_z[q] = scale * gz;
}

__global__ void oersted_gap_src_kernel(
    int gap_count,
    int vol_qpt_offset,
    const uint32_t *__restrict__ gap_facet_idx,
    const double *__restrict__ gap_dx,
    const double *__restrict__ gap_dy,
    const double *__restrict__ gap_dz,
    const double *__restrict__ facet_current,
    double *__restrict__ out_src_jw_x,
    double *__restrict__ out_src_jw_y,
    double *__restrict__ out_src_jw_z)
{
    const int g = blockIdx.x * blockDim.x + threadIdx.x;
    if (g >= gap_count) {
        return;
    }
    const double i_f = facet_current[gap_facet_idx[g]];
    const int out = vol_qpt_offset + g;
    out_src_jw_x[out] = i_f * gap_dx[g];
    out_src_jw_y[out] = i_f * gap_dy[g];
    out_src_jw_z[out] = i_f * gap_dz[g];
}

__global__ void oersted_biot_savart_nodes_kernel(
    int n_nodes,
    const uint8_t *__restrict__ magnetic_node_mask,
    const double *__restrict__ node_x,
    const double *__restrict__ node_y,
    const double *__restrict__ node_z,
    int src_count,
    const double *__restrict__ src_x,
    const double *__restrict__ src_y,
    const double *__restrict__ src_z,
    const double *__restrict__ src_jw_x,
    const double *__restrict__ src_jw_y,
    const double *__restrict__ src_jw_z,
    bool use_leads,
    int lead_count,
    const double *__restrict__ lead_x,
    const double *__restrict__ lead_y,
    const double *__restrict__ lead_z,
    const double *__restrict__ lead_wq_area,
    const uint32_t *__restrict__ lead_elem_idx,
    const uint8_t *__restrict__ lead_is_top,
    const double *__restrict__ elem_center_jz,
    const double *__restrict__ d_i_field_line_ptr,
    const double *__restrict__ fl_h_x,
    const double *__restrict__ fl_h_y,
    const double *__restrict__ fl_h_z,
    double *__restrict__ out_h_x,
    double *__restrict__ out_h_y,
    double *__restrict__ out_h_z)
{
    const int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= n_nodes) {
        return;
    }
    if (magnetic_node_mask != nullptr && magnetic_node_mask[i] == 0u) {
        out_h_x[i] = 0.0;
        out_h_y[i] = 0.0;
        out_h_z[i] = 0.0;
        return;
    }
    const double rx = node_x[i];
    const double ry = node_y[i];
    const double rz = node_z[i];
    double hx = 0.0;
    double hy = 0.0;
    double hz = 0.0;

    for (int s = 0; s < src_count; ++s) {
        const double dx = rx - src_x[s];
        const double dy = ry - src_y[s];
        const double dz = rz - src_z[s];
        const double r2 = dx * dx + dy * dy + dz * dz;
        if (r2 <= 1.0e-34) {
            continue;
        }
        const double inv_r3 = kInvFourPi / (r2 * sqrt(r2));
        const double jx = src_jw_x[s];
        const double jy = src_jw_y[s];
        const double jz = src_jw_z[s];
        hx += inv_r3 * (jy * dz - jz * dy);
        hy += inv_r3 * (jz * dx - jx * dz);
        hz += inv_r3 * (jx * dy - jy * dx);
    }

    if (use_leads) {
        for (int l = 0; l < lead_count; ++l) {
            const double dx = rx - lead_x[l];
            const double dy = ry - lead_y[l];
            const double rho2 = dx * dx + dy * dy;
            if (rho2 <= 1.0e-32) {
                continue;
            }
            const double s = (lead_is_top[l] != 0u) ? (lead_z[l] - rz) : (rz - lead_z[l]);
            const double r = sqrt(rho2 + s * s);
            const double jz = elem_center_jz[lead_elem_idx[l]];
            const double factor = (jz * lead_wq_area[l] * kInvFourPi / rho2) * (1.0 - s / r);
            hx -= factor * dy;
            hy += factor * dx;
        }
    }

    if (d_i_field_line_ptr != nullptr && fl_h_x != nullptr) {
        const double i_fl = *d_i_field_line_ptr;
        hx += i_fl * fl_h_x[i];
        hy += i_fl * fl_h_y[i];
        hz += i_fl * fl_h_z[i];
    }

    out_h_x[i] = hx;
    out_h_y[i] = hy;
    out_h_z[i] = hz;
}

__global__ void accumulate_heff_add_kernel(
    int n,
    const double *__restrict__ hx,
    const double *__restrict__ hy,
    const double *__restrict__ hz,
    double *__restrict__ h_eff_x,
    double *__restrict__ h_eff_y,
    double *__restrict__ h_eff_z)
{
    const int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i < n) {
        h_eff_x[i] += hx[i];
        h_eff_y[i] += hy[i];
        h_eff_z[i] += hz[i];
    }
}

} // namespace

struct GpuTunnelTransportState {
    uint32_t n_nodes = 0u;
    uint32_t n_facets = 0u;
    uint32_t lower_nnz = 0u;
    uint32_t minus_term_count = 0u;
    uint32_t barrier_node_count = 0u;
    uint32_t vcma_count = 0u;
    double total_area = 0.0;
    uint64_t total_device_bytes = 0u;

    // Fixed lower-triangle SPD CSR + cuDSS handles
    int32_t *d_lower_row_ptr = nullptr;
    int32_t *d_lower_col_idx = nullptr;
    double *d_lower_base_vals = nullptr;
    double *d_lower_vals = nullptr;

    uint32_t *d_csr_bar_offsets = nullptr;
    uint32_t *d_csr_bar_facet = nullptr;
    uint8_t *d_csr_bar_pair_sign = nullptr;

    // Full K_bulk CSR + node-to-barrier-facet gather
    int32_t *d_kbulk_row_ptr = nullptr;
    int32_t *d_kbulk_col_idx = nullptr;
    double *d_kbulk_vals = nullptr;

    uint32_t *d_node_bar_offsets = nullptr;
    uint32_t *d_node_bar_facet = nullptr;
    uint8_t *d_node_bar_side_corner = nullptr;

    // Facet topology + node metadata
    uint32_t *d_m0 = nullptr;
    uint32_t *d_m1 = nullptr;
    uint32_t *d_m2 = nullptr;
    uint32_t *d_p0 = nullptr;
    uint32_t *d_p1 = nullptr;
    uint32_t *d_p2 = nullptr;
    double *d_area = nullptr;

    uint8_t *d_active_dof = nullptr;
    uint8_t *d_m_validation_dof = nullptr;
    uint8_t *d_is_essential = nullptr;
    uint8_t *d_node_role = nullptr; // 0=free,1=minus,2=plus,3=inactive
    uint32_t *d_minus_term_nodes = nullptr;
    uint32_t *d_barrier_nodes = nullptr;
    uint32_t *d_vcma_map = nullptr;

    // Physical-spacer 2B volumetric barrier topology + gather tables (zeroed/null in 2A)
    bool is_volumetric_2b = false;
    uint32_t n_bar_elems = 0u;
    double barrier_thickness_m = 0.0;
    uint32_t *d_bar_elem_dofs = nullptr;
    uint32_t *d_bar_elem_facet_idx = nullptr;
    double *d_bar_elem_k_unit = nullptr;
    double *d_bar_elem_flux_vec = nullptr;
    double *d_bar_elem_r6 = nullptr;
    double *d_bar_elem_scalar = nullptr;
    double *d_facet_sigma_eff = nullptr;
    double *d_facet_sigma_jac = nullptr;
    uint32_t *d_csr_2b_offsets = nullptr;
    uint32_t *d_csr_2b_facet = nullptr;
    double *d_csr_2b_kunit = nullptr;
    uint32_t *d_node_2b_offsets = nullptr;
    uint32_t *d_node_2b_elem_slot = nullptr;
    uint32_t *d_facet_2b_offsets = nullptr;
    uint32_t *d_facet_2b_elems = nullptr;

    // Device vectors for solve & state
    double *d_unit_mx = nullptr;
    double *d_unit_my = nullptr;
    double *d_unit_mz = nullptr;
    double *d_phi = nullptr;
    double *d_phi_backup = nullptr;
    double *d_unit_phi = nullptr;
    double *d_unit_phi_backup = nullptr;
    double *d_phi_dir = nullptr;
    double *d_phi_dir_unit = nullptr;
    double *d_delta_phi = nullptr;
    double *d_phi_cand = nullptr;
    double *d_sys_rhs = nullptr;
    double *d_res_total = nullptr;
    double *d_free_res_sq = nullptr;
    double *d_term_curr_buf = nullptr;

    double *d_facet_m6 = nullptr;
    double *d_facet_r3 = nullptr;
    double *d_facet_current = nullptr;
    double *d_facet_current_backup = nullptr;
    double *d_unit_facet_current = nullptr;
    double *d_unit_facet_current_backup = nullptr;
    double *d_facet_weighted_dphi = nullptr;
    double *d_facet_max_abs_dphi = nullptr;
    double *d_facet_dphi = nullptr;
    double *d_facet_dphi_backup = nullptr;
    double *d_unit_facet_dphi = nullptr;
    double *d_unit_facet_dphi_backup = nullptr;
    double *d_facet_gtan = nullptr;

    double *d_vcma_dphi = nullptr;
    double *d_vcma_dphi_backup = nullptr;
    double *d_refresh_ref_m = nullptr;
    double *d_refresh_ref_m_backup = nullptr;
    double *d_dm_sq = nullptr;

    // Reduction scratch & scalar readbacks
    double *d_reduce_partials = nullptr;
    int reduce_capacity = 0;
    double *d_scalar_tmp = nullptr;
    double *d_term_curr_scalar = nullptr;
    double *d_wdphi_scalar = nullptr;
    double *d_max_dphi_scalar = nullptr;
    double *d_gtan_scalar = nullptr;
    double *d_res_sq_scalar = nullptr;
    uint32_t *d_bad_mag_flag = nullptr;

    GpuUnitScalars *d_unit_scalars = nullptr;
    GpuUnitScalars *d_unit_scalars_backup = nullptr;
    GpuTunnelScalars *d_stage_scalars = nullptr;
    GpuTunnelScalars *d_stage_scalars_backup = nullptr;

    // Pinned host bounce slots for audited control-scalar readbacks
    double *h_ctrl_doubles_pinned = nullptr; // 4 doubles
    GpuTunnelScalars *h_scalars_pinned = nullptr;

    // cuDSS persistent objects
    cudssHandle_t cudss_handle = nullptr;
    cudssConfig_t cudss_config = nullptr;
    cudssData_t cudss_data = nullptr;
    cudssMatrix_t cudss_matrix = nullptr;
    cudssMatrix_t cudss_rhs = nullptr;
    cudssMatrix_t cudss_sol = nullptr;

    // Oersted geometry + dynamic state
    int oersted_elem_count = 0;
    int oersted_vol_qpt_count = 0;
    int oersted_gap_count = 0;
    int oersted_lead_qpt_count = 0;
    double *d_node_x = nullptr;
    double *d_node_y = nullptr;
    double *d_node_z = nullptr;
    double *d_elem_sigma = nullptr;
    uint32_t *d_elem_dof_offsets = nullptr;
    int32_t *d_elem_dofs = nullptr;
    double *d_elem_center_dshape_xyz = nullptr;
    double *d_elem_center_jz = nullptr;
    double *d_qpt_w_det_j = nullptr;
    uint32_t *d_qpt_elem_idx = nullptr;
    uint32_t *d_qpt_dshape_offsets = nullptr;
    double *d_qpt_dshape_xyz = nullptr;
    double *d_src_pos_x = nullptr;
    double *d_src_pos_y = nullptr;
    double *d_src_pos_z = nullptr;
    double *d_src_jw_x = nullptr;
    double *d_src_jw_y = nullptr;
    double *d_src_jw_z = nullptr;
    uint32_t *d_gap_facet_idx = nullptr;
    double *d_gap_dx = nullptr;
    double *d_gap_dy = nullptr;
    double *d_gap_dz = nullptr;
    double *d_lead_pos_x = nullptr;
    double *d_lead_pos_y = nullptr;
    double *d_lead_pos_z = nullptr;
    double *d_lead_wq_area = nullptr;
    uint32_t *d_lead_elem_idx = nullptr;
    uint8_t *d_lead_is_top = nullptr;

    double *d_fl_h_basis_x = nullptr;
    double *d_fl_h_basis_y = nullptr;
    double *d_fl_h_basis_z = nullptr;
    double *d_oersted_h_x = nullptr;
    double *d_oersted_h_y = nullptr;
    double *d_oersted_h_z = nullptr;
    double *d_oersted_h_x_backup = nullptr;
    double *d_oersted_h_y_backup = nullptr;
    double *d_oersted_h_z_backup = nullptr;

    std::shared_ptr<GpuInterfaceSttState> stt_gpu;
    std::shared_ptr<MtjCircuitGpuBridge> circuit_gpu;
    bool has_valid_solution_mirror = false;
    bool unit_potential_valid_mirror = false;
    bool has_valid_solution_backup = false;
    bool unit_potential_valid_backup = false;

    ~GpuTunnelTransportState()
    {
        release();
    }

    void release() noexcept
    {
        if (cudss_sol != nullptr) { cudssMatrixDestroy(cudss_sol); cudss_sol = nullptr; }
        if (cudss_rhs != nullptr) { cudssMatrixDestroy(cudss_rhs); cudss_rhs = nullptr; }
        if (cudss_matrix != nullptr) { cudssMatrixDestroy(cudss_matrix); cudss_matrix = nullptr; }
        if (cudss_data != nullptr) { cudssDataDestroy(cudss_handle, cudss_data); cudss_data = nullptr; }
        if (cudss_config != nullptr) { cudssConfigDestroy(cudss_config); cudss_config = nullptr; }
        if (cudss_handle != nullptr) { cudssDestroy(cudss_handle); cudss_handle = nullptr; }

        stt_gpu.reset();
        circuit_gpu.reset();

        free_dev(d_lower_row_ptr); free_dev(d_lower_col_idx);
        free_dev(d_lower_base_vals); free_dev(d_lower_vals);
        free_dev(d_csr_bar_offsets); free_dev(d_csr_bar_facet); free_dev(d_csr_bar_pair_sign);
        free_dev(d_kbulk_row_ptr); free_dev(d_kbulk_col_idx); free_dev(d_kbulk_vals);
        free_dev(d_node_bar_offsets); free_dev(d_node_bar_facet); free_dev(d_node_bar_side_corner);
        free_dev(d_m0); free_dev(d_m1); free_dev(d_m2);
        free_dev(d_p0); free_dev(d_p1); free_dev(d_p2); free_dev(d_area);
        free_dev(d_active_dof); free_dev(d_m_validation_dof); free_dev(d_is_essential); free_dev(d_node_role);
        free_dev(d_minus_term_nodes); free_dev(d_barrier_nodes); free_dev(d_vcma_map);
        free_dev(d_bar_elem_dofs); free_dev(d_bar_elem_facet_idx);
        free_dev(d_bar_elem_k_unit); free_dev(d_bar_elem_flux_vec);
        free_dev(d_bar_elem_r6); free_dev(d_bar_elem_scalar);
        free_dev(d_facet_sigma_eff); free_dev(d_facet_sigma_jac);
        free_dev(d_csr_2b_offsets); free_dev(d_csr_2b_facet); free_dev(d_csr_2b_kunit);
        free_dev(d_node_2b_offsets); free_dev(d_node_2b_elem_slot);
        free_dev(d_facet_2b_offsets); free_dev(d_facet_2b_elems);
        free_dev(d_unit_mx); free_dev(d_unit_my); free_dev(d_unit_mz);
        free_dev(d_phi); free_dev(d_phi_backup);
        free_dev(d_unit_phi); free_dev(d_unit_phi_backup);
        free_dev(d_phi_dir); free_dev(d_phi_dir_unit);
        free_dev(d_delta_phi); free_dev(d_phi_cand);
        free_dev(d_sys_rhs); free_dev(d_res_total);
        free_dev(d_free_res_sq); free_dev(d_term_curr_buf);
        free_dev(d_facet_m6); free_dev(d_facet_r3);
        free_dev(d_facet_current); free_dev(d_facet_current_backup);
        free_dev(d_unit_facet_current); free_dev(d_unit_facet_current_backup);
        free_dev(d_facet_weighted_dphi); free_dev(d_facet_max_abs_dphi);
        free_dev(d_facet_dphi); free_dev(d_facet_dphi_backup);
        free_dev(d_unit_facet_dphi); free_dev(d_unit_facet_dphi_backup);
        free_dev(d_facet_gtan);
        free_dev(d_vcma_dphi); free_dev(d_vcma_dphi_backup);
        free_dev(d_refresh_ref_m); free_dev(d_refresh_ref_m_backup);
        free_dev(d_dm_sq);
        free_dev(d_reduce_partials);
        free_dev(d_scalar_tmp); free_dev(d_term_curr_scalar);
        free_dev(d_wdphi_scalar); free_dev(d_max_dphi_scalar);
        free_dev(d_gtan_scalar); free_dev(d_res_sq_scalar); free_dev(d_bad_mag_flag);
        free_dev(d_unit_scalars); free_dev(d_unit_scalars_backup);
        free_dev(d_stage_scalars); free_dev(d_stage_scalars_backup);
        free_pinned(h_ctrl_doubles_pinned);
        free_pinned(h_scalars_pinned);

        free_dev(d_node_x); free_dev(d_node_y); free_dev(d_node_z);
        free_dev(d_elem_sigma); free_dev(d_elem_dof_offsets);
        free_dev(d_elem_dofs); free_dev(d_elem_center_dshape_xyz); free_dev(d_elem_center_jz);
        free_dev(d_qpt_w_det_j); free_dev(d_qpt_elem_idx);
        free_dev(d_qpt_dshape_offsets); free_dev(d_qpt_dshape_xyz);
        free_dev(d_src_pos_x); free_dev(d_src_pos_y); free_dev(d_src_pos_z);
        free_dev(d_src_jw_x); free_dev(d_src_jw_y); free_dev(d_src_jw_z);
        free_dev(d_gap_facet_idx); free_dev(d_gap_dx); free_dev(d_gap_dy); free_dev(d_gap_dz);
        free_dev(d_lead_pos_x); free_dev(d_lead_pos_y); free_dev(d_lead_pos_z);
        free_dev(d_lead_wq_area); free_dev(d_lead_elem_idx); free_dev(d_lead_is_top);
        free_dev(d_fl_h_basis_x); free_dev(d_fl_h_basis_y); free_dev(d_fl_h_basis_z);
        free_dev(d_oersted_h_x); free_dev(d_oersted_h_y); free_dev(d_oersted_h_z);
        free_dev(d_oersted_h_x_backup); free_dev(d_oersted_h_y_backup); free_dev(d_oersted_h_z_backup);
    }
};

namespace {

bool launch_reduce_scalar(
    const double *d_in,
    int count,
    bool is_max,
    double *d_partials,
    int partials_cap,
    double *d_out,
    cudaStream_t stream,
    std::string &error)
{
    if (count <= 0) {
        return cuda_ok(cudaMemsetAsync(d_out, 0, sizeof(double), stream),
                       "zero empty scalar reduction", error);
    }
    const int blocks = std::max(1, (count + kBlockSize - 1) / kBlockSize);
    if (blocks > partials_cap) {
        error = "GPU MTJ tunnel Robin reduction workspace exceeded";
        return false;
    }
    if (is_max) {
        reduce_stage1_kernel<true><<<blocks, kBlockSize, 0, stream>>>(d_in, count, d_partials);
        if (!cuda_ok(cudaPeekAtLastError(), "reduce_stage1_kernel(max)", error)) {
            return false;
        }
        reduce_stage2_kernel<true><<<1, kBlockSize, 0, stream>>>(d_partials, blocks, d_out);
        return cuda_ok(cudaPeekAtLastError(), "reduce_stage2_kernel(max)", error);
    }
    reduce_stage1_kernel<false><<<blocks, kBlockSize, 0, stream>>>(d_in, count, d_partials);
    if (!cuda_ok(cudaPeekAtLastError(), "reduce_stage1_kernel(sum)", error)) {
        return false;
    }
    reduce_stage2_kernel<false><<<1, kBlockSize, 0, stream>>>(d_partials, blocks, d_out);
    return cuda_ok(cudaPeekAtLastError(), "reduce_stage2_kernel(sum)", error);
}

bool read_control_doubles(
    Context &ctx,
    GpuTunnelTransportState &gpu_tt,
    const double *d_src,
    size_t count,
    cudaStream_t stream,
    double *out_vals,
    std::string &error)
{
    if (count == 0u) {
        return true;
    }
    const size_t bytes = count * sizeof(double);
    if (!cuda_ok(cudaMemcpyAsync(
                     gpu_tt.h_ctrl_doubles_pinned,
                     d_src,
                     bytes,
                     cudaMemcpyDeviceToHost,
                     stream),
                 "copy tunnel control scalars", error) ||
        !cuda_ok(cudaStreamSynchronize(stream), "sync tunnel control scalars", error)) {
        return false;
    }
    std::copy_n(gpu_tt.h_ctrl_doubles_pinned, count, out_vals);
    record_device_control_scalar_to_host(ctx.transfer_audit.audit, static_cast<uint64_t>(bytes));
    return true;
}

bool launch_assemble_barrier_gpu(
    GpuTunnelTransportState &gpu_tt,
    const double *phi_eval,
    const double *phi_dir_rhs,
    const fullmag_mtj_tunnel_barrier_desc_v1 &barrier,
    bool assemble_jac,
    bool assemble_res,
    bool assemble_dir_rhs,
    double *out_facet_current,
    double *out_facet_weighted_dphi,
    double *out_facet_max_abs_dphi,
    double *out_facet_mean_dphi,
    const char *label,
    cudaStream_t stream,
    std::string &error)
{
    const int n_facets = static_cast<int>(gpu_tt.n_facets);
    const int blocks_facets = std::max(1, (n_facets + kBlockSize - 1) / kBlockSize);
    if (!gpu_tt.is_volumetric_2b) {
        facet_robin_assemble_kernel<<<blocks_facets, kBlockSize, 0, stream>>>(
            n_facets,
            gpu_tt.d_m0, gpu_tt.d_m1, gpu_tt.d_m2,
            gpu_tt.d_p0, gpu_tt.d_p1, gpu_tt.d_p2,
            gpu_tt.d_area,
            gpu_tt.d_unit_mx, gpu_tt.d_unit_my, gpu_tt.d_unit_mz,
            phi_eval,
            phi_dir_rhs,
            barrier,
            assemble_jac,
            assemble_res,
            assemble_dir_rhs,
            assemble_jac ? gpu_tt.d_facet_m6 : nullptr,
            (assemble_res || assemble_dir_rhs) ? gpu_tt.d_facet_r3 : nullptr,
            out_facet_current,
            out_facet_weighted_dphi,
            out_facet_max_abs_dphi,
            out_facet_mean_dphi);
        return cuda_ok(cudaPeekAtLastError(), label, error);
    }

    if (assemble_jac || assemble_res || out_facet_weighted_dphi != nullptr ||
        out_facet_max_abs_dphi != nullptr || out_facet_mean_dphi != nullptr) {
        volumetric_2b_facet_eval_kernel<<<blocks_facets, kBlockSize, 0, stream>>>(
            n_facets,
            gpu_tt.d_m0, gpu_tt.d_m1, gpu_tt.d_m2,
            gpu_tt.d_p0, gpu_tt.d_p1, gpu_tt.d_p2,
            gpu_tt.d_area,
            gpu_tt.d_unit_mx, gpu_tt.d_unit_my, gpu_tt.d_unit_mz,
            phi_eval,
            barrier,
            gpu_tt.barrier_thickness_m,
            assemble_jac,
            gpu_tt.d_facet_sigma_eff,
            gpu_tt.d_facet_sigma_jac,
            out_facet_weighted_dphi,
            out_facet_max_abs_dphi,
            out_facet_mean_dphi);
        if (!cuda_ok(cudaPeekAtLastError(), label, error)) {
            return false;
        }
    }

    if (assemble_res || assemble_dir_rhs) {
        const int n_bar = static_cast<int>(gpu_tt.n_bar_elems);
        const int blocks_bar = std::max(1, (n_bar + kBlockSize - 1) / kBlockSize);
        const bool need_cur = (phi_eval != nullptr && out_facet_current != nullptr && assemble_res);
        volumetric_2b_elem_res_kernel<<<blocks_bar, kBlockSize, 0, stream>>>(
            n_bar,
            gpu_tt.d_bar_elem_dofs,
            gpu_tt.d_bar_elem_facet_idx,
            gpu_tt.d_bar_elem_k_unit,
            gpu_tt.d_bar_elem_flux_vec,
            gpu_tt.d_facet_sigma_eff,
            gpu_tt.d_facet_sigma_jac,
            phi_eval,
            phi_dir_rhs,
            assemble_res,
            assemble_dir_rhs,
            gpu_tt.d_bar_elem_r6,
            need_cur ? gpu_tt.d_bar_elem_scalar : nullptr);
        if (!cuda_ok(cudaPeekAtLastError(), label, error)) {
            return false;
        }
        if (need_cur) {
            volumetric_2b_facet_sum_kernel<<<blocks_facets, kBlockSize, 0, stream>>>(
                n_facets,
                gpu_tt.d_facet_2b_offsets,
                gpu_tt.d_facet_2b_elems,
                gpu_tt.d_bar_elem_scalar,
                out_facet_current);
            if (!cuda_ok(cudaPeekAtLastError(), label, error)) {
                return false;
            }
        }
    }
    return true;
}

bool launch_gather_csr_vals_gpu(
    GpuTunnelTransportState &gpu_tt,
    cudaStream_t stream,
    std::string &error)
{
    const int nnz = static_cast<int>(gpu_tt.lower_nnz);
    const int blocks_nnz = std::max(1, (nnz + kBlockSize - 1) / kBlockSize);
    if (!gpu_tt.is_volumetric_2b) {
        csr_gather_lower_vals_kernel<<<blocks_nnz, kBlockSize, 0, stream>>>(
            nnz,
            gpu_tt.d_lower_base_vals,
            gpu_tt.d_csr_bar_offsets,
            gpu_tt.d_csr_bar_facet,
            gpu_tt.d_csr_bar_pair_sign,
            gpu_tt.d_facet_m6,
            gpu_tt.d_lower_vals);
        return cuda_ok(cudaPeekAtLastError(), "csr_gather_lower_vals_kernel", error);
    }
    csr_gather_lower_vals_2b_kernel<<<blocks_nnz, kBlockSize, 0, stream>>>(
        nnz,
        gpu_tt.d_lower_base_vals,
        gpu_tt.d_csr_2b_offsets,
        gpu_tt.d_csr_2b_facet,
        gpu_tt.d_csr_2b_kunit,
        gpu_tt.d_facet_sigma_jac,
        gpu_tt.d_lower_vals);
    return cuda_ok(cudaPeekAtLastError(), "csr_gather_lower_vals_2b_kernel", error);
}

bool launch_gather_residual_rhs_gpu(
    GpuTunnelTransportState &gpu_tt,
    const double *phi_in,
    double *out_res_total,
    double *out_sys_rhs,
    double *out_free_res_sq,
    const char *label,
    cudaStream_t stream,
    std::string &error)
{
    const int n_nodes = static_cast<int>(gpu_tt.n_nodes);
    const int blocks_nodes = std::max(1, (n_nodes + kBlockSize - 1) / kBlockSize);
    if (!gpu_tt.is_volumetric_2b) {
        residual_and_rhs_gather_kernel<<<blocks_nodes, kBlockSize, 0, stream>>>(
            n_nodes,
            gpu_tt.d_kbulk_row_ptr, gpu_tt.d_kbulk_col_idx, gpu_tt.d_kbulk_vals,
            gpu_tt.d_node_bar_offsets, gpu_tt.d_node_bar_facet, gpu_tt.d_node_bar_side_corner,
            gpu_tt.d_facet_r3,
            gpu_tt.d_is_essential,
            phi_in,
            out_res_total,
            out_sys_rhs,
            out_free_res_sq);
        return cuda_ok(cudaPeekAtLastError(), label, error);
    }
    residual_and_rhs_gather_2b_kernel<<<blocks_nodes, kBlockSize, 0, stream>>>(
        n_nodes,
        gpu_tt.d_kbulk_row_ptr, gpu_tt.d_kbulk_col_idx, gpu_tt.d_kbulk_vals,
        gpu_tt.d_node_2b_offsets, gpu_tt.d_node_2b_elem_slot,
        gpu_tt.d_bar_elem_r6,
        gpu_tt.d_is_essential,
        phi_in,
        out_res_total,
        out_sys_rhs,
        out_free_res_sq);
    return cuda_ok(cudaPeekAtLastError(), label, error);
}

bool launch_facet_gtan_gpu(
    GpuTunnelTransportState &gpu_tt,
    const double *phi_eval,
    const double *psi,
    const fullmag_mtj_tunnel_barrier_desc_v1 &barrier,
    const char *label,
    cudaStream_t stream,
    std::string &error)
{
    const int n_facets = static_cast<int>(gpu_tt.n_facets);
    const int blocks_facets = std::max(1, (n_facets + kBlockSize - 1) / kBlockSize);
    if (!gpu_tt.is_volumetric_2b) {
        facet_gtan_assemble_kernel<<<blocks_facets, kBlockSize, 0, stream>>>(
            n_facets,
            gpu_tt.d_m0, gpu_tt.d_m1, gpu_tt.d_m2,
            gpu_tt.d_p0, gpu_tt.d_p1, gpu_tt.d_p2,
            gpu_tt.d_area,
            gpu_tt.d_unit_mx, gpu_tt.d_unit_my, gpu_tt.d_unit_mz,
            phi_eval,
            psi,
            barrier,
            gpu_tt.d_facet_gtan);
        return cuda_ok(cudaPeekAtLastError(), label, error);
    }
    const int n_bar = static_cast<int>(gpu_tt.n_bar_elems);
    const int blocks_bar = std::max(1, (n_bar + kBlockSize - 1) / kBlockSize);
    volumetric_2b_elem_gtan_kernel<<<blocks_bar, kBlockSize, 0, stream>>>(
        n_bar,
        gpu_tt.d_bar_elem_dofs,
        gpu_tt.d_bar_elem_facet_idx,
        gpu_tt.d_bar_elem_flux_vec,
        gpu_tt.d_facet_sigma_jac,
        psi,
        gpu_tt.d_bar_elem_scalar);
    if (!cuda_ok(cudaPeekAtLastError(), label, error)) {
        return false;
    }
    volumetric_2b_facet_sum_kernel<<<blocks_facets, kBlockSize, 0, stream>>>(
        n_facets,
        gpu_tt.d_facet_2b_offsets,
        gpu_tt.d_facet_2b_elems,
        gpu_tt.d_bar_elem_scalar,
        gpu_tt.d_facet_gtan);
    return cuda_ok(cudaPeekAtLastError(), label, error);
}

bool cudss_refactor_and_solve(
    GpuTunnelTransportState &gpu_tt,
    const double *d_rhs,
    double *d_sol,
    cudaStream_t stream,
    std::string &error)
{
    const int n_nodes = static_cast<int>(gpu_tt.n_nodes);
    if (!launch_gather_csr_vals_gpu(gpu_tt, stream, error)) {
        return false;
    }

    // Clamp essential DOFs to zero in sys_rhs before solve (already 0 from residual_and_rhs_gather_kernel).
    (void)n_nodes;
    if (!cudss_ok(cudssSetStream(gpu_tt.cudss_handle, stream), "set stream", error) ||
        !cudss_ok(cudssMatrixSetValues(gpu_tt.cudss_matrix, gpu_tt.d_lower_vals), "set values", error) ||
        !cudss_ok(cudssMatrixSetValues(gpu_tt.cudss_rhs, d_rhs), "set rhs", error) ||
        !cudss_ok(cudssMatrixSetValues(gpu_tt.cudss_sol, d_sol), "set sol", error) ||
        !cudss_ok(cudssExecute(gpu_tt.cudss_handle, CUDSS_PHASE_REFACTORIZATION, gpu_tt.cudss_config,
                               gpu_tt.cudss_data, gpu_tt.cudss_matrix, gpu_tt.cudss_sol,
                               gpu_tt.cudss_rhs), "refactorization", error) ||
        !cudss_ok(cudssExecute(gpu_tt.cudss_handle, CUDSS_PHASE_SOLVE, gpu_tt.cudss_config,
                               gpu_tt.cudss_data, gpu_tt.cudss_matrix, gpu_tt.cudss_sol,
                               gpu_tt.cudss_rhs), "solve", error)) {
        return false;
    }
    return true;
}

bool solve_unit_linear_gpu(
    GpuTunnelTransportState &gpu_tt,
    const fullmag_mtj_tunnel_barrier_desc_v1 &barrier,
    cudaStream_t stream,
    std::string &error)
{
    const int n_nodes = static_cast<int>(gpu_tt.n_nodes);
    const int n_facets = static_cast<int>(gpu_tt.n_facets);
    const int blocks_nodes = std::max(1, (n_nodes + kBlockSize - 1) / kBlockSize);

    if (!launch_assemble_barrier_gpu(
            gpu_tt, nullptr, gpu_tt.d_phi_dir_unit, barrier,
            true, false, true,
            nullptr, nullptr, nullptr, nullptr,
            "assemble(unit_linear)", stream, error) ||
        !launch_gather_residual_rhs_gpu(
            gpu_tt, gpu_tt.d_phi_dir_unit, nullptr, gpu_tt.d_sys_rhs, nullptr,
            "residual_rhs(unit_linear)", stream, error)) {
        return false;
    }

    if (!cudss_refactor_and_solve(gpu_tt, gpu_tt.d_sys_rhs, gpu_tt.d_delta_phi, stream, error)) {
        return false;
    }

    add_and_clamp_solution_kernel<<<blocks_nodes, kBlockSize, 0, stream>>>(
        n_nodes, gpu_tt.d_node_role,
        gpu_tt.d_phi_dir_unit, 1.0, gpu_tt.d_delta_phi,
        1.0, 0.0, gpu_tt.d_unit_phi);
    if (!cuda_ok(cudaPeekAtLastError(), "add_and_clamp_solution_kernel(unit_linear)", error)) {
        return false;
    }

    if (!launch_assemble_barrier_gpu(
            gpu_tt, gpu_tt.d_unit_phi, nullptr, barrier,
            false, true, false,
            gpu_tt.d_unit_facet_current,
            gpu_tt.d_facet_weighted_dphi,
            gpu_tt.d_facet_max_abs_dphi,
            gpu_tt.d_unit_facet_dphi,
            "assemble(unit_post)", stream, error) ||
        !launch_gather_residual_rhs_gpu(
            gpu_tt, gpu_tt.d_unit_phi, gpu_tt.d_res_total, nullptr, nullptr,
            "residual_rhs(unit_post)", stream, error)) {
        return false;
    }

    const int m_count = static_cast<int>(gpu_tt.minus_term_count);
    const int blocks_m = std::max(1, (m_count + kBlockSize - 1) / kBlockSize);
    gather_terminal_current_terms_kernel<<<blocks_m, kBlockSize, 0, stream>>>(
        m_count, gpu_tt.d_minus_term_nodes, gpu_tt.d_res_total, gpu_tt.d_term_curr_buf);
    if (!cuda_ok(cudaPeekAtLastError(), "gather_terminal_current_terms_kernel(unit)", error)) {
        return false;
    }

    if (!launch_reduce_scalar(gpu_tt.d_unit_facet_current, n_facets, false,
                              gpu_tt.d_reduce_partials, gpu_tt.reduce_capacity,
                              gpu_tt.d_scalar_tmp, stream, error) ||
        !launch_reduce_scalar(gpu_tt.d_term_curr_buf, m_count, false,
                              gpu_tt.d_reduce_partials, gpu_tt.reduce_capacity,
                              gpu_tt.d_term_curr_scalar, stream, error) ||
        !launch_reduce_scalar(gpu_tt.d_facet_weighted_dphi, n_facets, false,
                              gpu_tt.d_reduce_partials, gpu_tt.reduce_capacity,
                              gpu_tt.d_wdphi_scalar, stream, error) ||
        !launch_reduce_scalar(gpu_tt.d_facet_max_abs_dphi, n_facets, true,
                              gpu_tt.d_reduce_partials, gpu_tt.reduce_capacity,
                              gpu_tt.d_max_dphi_scalar, stream, error)) {
        return false;
    }

    finalize_unit_scalars_kernel<<<1, 1, 0, stream>>>(
        gpu_tt.d_scalar_tmp,
        gpu_tt.d_term_curr_scalar,
        gpu_tt.d_wdphi_scalar,
        gpu_tt.d_max_dphi_scalar,
        gpu_tt.total_area,
        gpu_tt.d_unit_scalars);
    if (!cuda_ok(cudaPeekAtLastError(), "finalize_unit_scalars_kernel", error)) {
        return false;
    }
    gpu_tt.unit_potential_valid_mirror = true;
    return true;
}

struct NonlinearSolveMetrics {
    double current_a = 0.0;
    double g_tan_s = 0.0;
    double max_abs_delta_phi_v = 0.0;
    uint32_t newton_iters = 0u;
    uint32_t lin_iters = 0u;
    uint64_t robin_calls = 0u;
    bool converged = false;
};

bool run_newton_loop_gpu(
    Context &ctx,
    GpuTunnelTransportState &gpu_tt,
    const fullmag_mtj_tunnel_barrier_desc_v1 &barrier,
    double v_minus,
    double v_plus,
    double newton_rel_tol,
    uint32_t newton_max_iters,
    double ref_scale,
    cudaStream_t stream,
    uint32_t &newton_iters_out,
    uint32_t &lin_iters_total,
    bool &converged_out,
    std::string &error)
{
    const int n_nodes = static_cast<int>(gpu_tt.n_nodes);
    const int n_facets = static_cast<int>(gpu_tt.n_facets);
    const int blocks_nodes = std::max(1, (n_nodes + kBlockSize - 1) / kBlockSize);

    converged_out = false;
    newton_iters_out = 0u;

    for (uint32_t it = 0u; it <= newton_max_iters; ++it) {
        const bool need_jac = (it < newton_max_iters);
        if (!launch_assemble_barrier_gpu(
                gpu_tt, gpu_tt.d_phi, nullptr, barrier,
                need_jac, true, false,
                gpu_tt.d_facet_current, nullptr, nullptr, nullptr,
                "assemble(newton)", stream, error) ||
            !launch_gather_residual_rhs_gpu(
                gpu_tt, gpu_tt.d_phi,
                gpu_tt.d_res_total, gpu_tt.d_sys_rhs, gpu_tt.d_free_res_sq,
                "residual_rhs(newton)", stream, error)) {
            return false;
        }

        if (!launch_reduce_scalar(gpu_tt.d_free_res_sq, n_nodes, false,
                                  gpu_tt.d_reduce_partials, gpu_tt.reduce_capacity,
                                  gpu_tt.d_scalar_tmp, stream, error) ||
            !launch_reduce_scalar(gpu_tt.d_facet_current, n_facets, false,
                                  gpu_tt.d_reduce_partials, gpu_tt.reduce_capacity,
                                  gpu_tt.d_term_curr_scalar, stream, error)) {
            return false;
        }
        // Pack d_scalar_tmp (res_sq) and d_term_curr_scalar (current_a) — read 2 scalars separately.
        double cur_res_sq = 0.0;
        double cur_i_a = 0.0;
        if (!read_control_doubles(ctx, gpu_tt, gpu_tt.d_scalar_tmp, 1u, stream, &cur_res_sq, error) ||
            !read_control_doubles(ctx, gpu_tt, gpu_tt.d_term_curr_scalar, 1u, stream, &cur_i_a, error)) {
            return false;
        }
        const double cur_free_res = std::sqrt(std::max(0.0, cur_res_sq));
        const double cur_tol = std::min(
            newton_rel_tol * ref_scale,
            std::max(1.0e-15 * ref_scale, newton_rel_tol * std::max(1.0e-30, std::abs(cur_i_a))));
        if (cur_free_res <= cur_tol) {
            newton_iters_out = it;
            converged_out = true;
            return true;
        }
        if (it == newton_max_iters) {
            newton_iters_out = it;
            return true;
        }

        if (!cudss_refactor_and_solve(gpu_tt, gpu_tt.d_sys_rhs, gpu_tt.d_delta_phi, stream, error)) {
            return false;
        }
        lin_iters_total += 1u;

        // Note: essential DOFs in d_delta_phi are already 0 (identity rows in A_sys and 0 in sys_rhs),
        // but clamp/zero essential DOFs just to be safe before norm.
        sq_vector_kernel<<<blocks_nodes, kBlockSize, 0, stream>>>(
            n_nodes, gpu_tt.d_delta_phi, gpu_tt.d_free_res_sq);
        if (!cuda_ok(cudaPeekAtLastError(), "sq_vector_kernel(newton step)", error) ||
            !launch_reduce_scalar(gpu_tt.d_free_res_sq, n_nodes, false,
                                  gpu_tt.d_reduce_partials, gpu_tt.reduce_capacity,
                                  gpu_tt.d_scalar_tmp, stream, error)) {
            return false;
        }
        double step_sq = 0.0;
        if (!read_control_doubles(ctx, gpu_tt, gpu_tt.d_scalar_tmp, 1u, stream, &step_sq, error)) {
            return false;
        }
        if (std::sqrt(std::max(0.0, step_sq)) == 0.0) {
            newton_iters_out = it + 1u;
            converged_out = true;
            return true;
        }

        double alpha = 1.0;
        bool accepted = false;
        for (int ls = 0; ls < 12; ++ls) {
            add_and_clamp_solution_kernel<<<blocks_nodes, kBlockSize, 0, stream>>>(
                n_nodes, gpu_tt.d_node_role,
                gpu_tt.d_phi, alpha, gpu_tt.d_delta_phi,
                v_minus, v_plus, gpu_tt.d_phi_cand);
            if (!cuda_ok(cudaPeekAtLastError(), "add_and_clamp_solution_kernel(line_search)", error) ||
                !launch_assemble_barrier_gpu(
                    gpu_tt, gpu_tt.d_phi_cand, nullptr, barrier,
                    false, true, false,
                    nullptr, nullptr, nullptr, nullptr,
                    "assemble(newton line search)", stream, error) ||
                !launch_gather_residual_rhs_gpu(
                    gpu_tt, gpu_tt.d_phi_cand,
                    nullptr, nullptr, gpu_tt.d_free_res_sq,
                    "residual_rhs(newton line search)", stream, error) ||
                !launch_reduce_scalar(gpu_tt.d_free_res_sq, n_nodes, false,
                                      gpu_tt.d_reduce_partials, gpu_tt.reduce_capacity,
                                      gpu_tt.d_scalar_tmp, stream, error)) {
                return false;
            }
            double cand_sq = 0.0;
            if (!read_control_doubles(ctx, gpu_tt, gpu_tt.d_scalar_tmp, 1u, stream, &cand_sq, error)) {
                return false;
            }
            const double cand_norm = std::sqrt(std::max(0.0, cand_sq));
            if (cand_norm < cur_free_res || cand_norm <= newton_rel_tol * ref_scale) {
                if (!cuda_ok(cudaMemcpyAsync(
                                 gpu_tt.d_phi, gpu_tt.d_phi_cand,
                                 static_cast<size_t>(n_nodes) * sizeof(double),
                                 cudaMemcpyDeviceToDevice, stream),
                             "accept line search phi", error)) {
                    return false;
                }
                accepted = true;
                break;
            }
            alpha *= 0.5;
        }
        if (!accepted) {
            add_and_clamp_solution_kernel<<<blocks_nodes, kBlockSize, 0, stream>>>(
                n_nodes, gpu_tt.d_node_role,
                gpu_tt.d_phi, alpha, gpu_tt.d_delta_phi,
                v_minus, v_plus, gpu_tt.d_phi);
            if (!cuda_ok(cudaPeekAtLastError(), "fallback alpha step", error)) {
                return false;
            }
        }
    }
    return true;
}

bool solve_nonlinear_robin_gpu(
    Context &ctx,
    GpuTunnelTransportState &gpu_tt,
    const fullmag_mtj_tunnel_barrier_desc_v1 &barrier,
    double v_minus,
    double v_plus,
    double newton_rel_tol,
    uint32_t newton_max_iters,
    bool force_linear_picard_only,
    bool try_warm_start,
    bool compute_g_tan,
    cudaStream_t stream,
    NonlinearSolveMetrics &out_metrics,
    std::string &error)
{
    out_metrics = {};
    if (!std::isfinite(v_minus) || !std::isfinite(v_plus)) {
        error = "FEM GPU MTJ tunnel Robin terminal potentials must be finite";
        return false;
    }
    const int n_nodes = static_cast<int>(gpu_tt.n_nodes);
    const int n_facets = static_cast<int>(gpu_tt.n_facets);
    const int blocks_nodes = std::max(1, (n_nodes + kBlockSize - 1) / kBlockSize);
    const double applied_dv = v_minus - v_plus;

    if (std::abs(applied_dv) <= 1.0e-30) {
        fill_active_phi_kernel<<<blocks_nodes, kBlockSize, 0, stream>>>(
            n_nodes, gpu_tt.d_active_dof, v_plus, gpu_tt.d_phi);
        if (!cuda_ok(cudaPeekAtLastError(), "fill_active_phi_kernel(zero_bias)", error)) {
            return false;
        }
        if (!cuda_ok(cudaMemsetAsync(gpu_tt.d_facet_dphi, 0,
                                     static_cast<size_t>(n_facets) * sizeof(double), stream),
                     "zero delta_phi", error) ||
            !cuda_ok(cudaMemsetAsync(gpu_tt.d_facet_current, 0,
                                     static_cast<size_t>(n_facets) * sizeof(double), stream),
                     "zero facet_current", error) ||
            !cuda_ok(cudaMemsetAsync(gpu_tt.d_scalar_tmp, 0, sizeof(double), stream),
                     "zero scalar_tmp", error) ||
            !cuda_ok(cudaMemsetAsync(gpu_tt.d_term_curr_scalar, 0, sizeof(double), stream),
                     "zero term_curr", error) ||
            !cuda_ok(cudaMemsetAsync(gpu_tt.d_wdphi_scalar, 0, sizeof(double), stream),
                     "zero wdphi", error) ||
            !cuda_ok(cudaMemsetAsync(gpu_tt.d_max_dphi_scalar, 0, sizeof(double), stream),
                     "zero max_dphi", error)) {
            return false;
        }
        if (compute_g_tan) {
            if (!launch_assemble_barrier_gpu(
                    gpu_tt, nullptr, gpu_tt.d_phi_dir_unit, barrier,
                    true, false, true,
                    nullptr, nullptr, nullptr, nullptr,
                    "assemble(zero_bias gtan)", stream, error) ||
                !launch_gather_residual_rhs_gpu(
                    gpu_tt, gpu_tt.d_phi_dir_unit,
                    nullptr, gpu_tt.d_sys_rhs, nullptr,
                    "residual_rhs(zero_bias gtan)", stream, error) ||
                !cudss_refactor_and_solve(gpu_tt, gpu_tt.d_sys_rhs, gpu_tt.d_delta_phi, stream, error)) {
                return false;
            }
            out_metrics.lin_iters += 1u;
            add_and_clamp_solution_kernel<<<blocks_nodes, kBlockSize, 0, stream>>>(
                n_nodes, gpu_tt.d_node_role,
                gpu_tt.d_phi_dir_unit, 1.0, gpu_tt.d_delta_phi,
                1.0, 0.0, gpu_tt.d_phi_cand);
            if (!cuda_ok(cudaPeekAtLastError(), "add_and_clamp(zero_bias gtan)", error) ||
                !launch_facet_gtan_gpu(
                    gpu_tt, nullptr, gpu_tt.d_phi_cand, barrier,
                    "zero bias gtan kernel", stream, error) ||
                !launch_reduce_scalar(gpu_tt.d_facet_gtan, n_facets, false,
                                      gpu_tt.d_reduce_partials, gpu_tt.reduce_capacity,
                                      gpu_tt.d_gtan_scalar, stream, error) ||
                !read_control_doubles(ctx, gpu_tt, gpu_tt.d_gtan_scalar, 1u, stream,
                                      &out_metrics.g_tan_s, error)) {
                return false;
            }
        }
        out_metrics.converged = true;
        out_metrics.robin_calls = 1u;
        return true;
    }

    init_phi_dirichlet_kernel<<<blocks_nodes, kBlockSize, 0, stream>>>(
        n_nodes, gpu_tt.d_node_role, v_minus, v_plus, gpu_tt.d_phi_dir);
    if (!cuda_ok(cudaPeekAtLastError(), "init_phi_dirichlet_kernel", error) ||
        !launch_assemble_barrier_gpu(
            gpu_tt, nullptr, gpu_tt.d_phi_dir, barrier,
            true, false, true,
            nullptr, nullptr, nullptr, nullptr,
            "assemble(picard init)", stream, error) ||
        !launch_gather_residual_rhs_gpu(
            gpu_tt, gpu_tt.d_phi_dir,
            nullptr, gpu_tt.d_sys_rhs, gpu_tt.d_free_res_sq,
            "residual_rhs(picard init)", stream, error) ||
        !launch_reduce_scalar(gpu_tt.d_free_res_sq, n_nodes, false,
                              gpu_tt.d_reduce_partials, gpu_tt.reduce_capacity,
                              gpu_tt.d_scalar_tmp, stream, error)) {
        return false;
    }
    double ref_sq = 0.0;
    if (!read_control_doubles(ctx, gpu_tt, gpu_tt.d_scalar_tmp, 1u, stream, &ref_sq, error)) {
        return false;
    }
    const double ref_scale = std::max(1.0e-30, std::sqrt(std::max(0.0, ref_sq)));

    bool newton_converged = false;
    if (!force_linear_picard_only && try_warm_start) {
        clamp_existing_phi_kernel<<<blocks_nodes, kBlockSize, 0, stream>>>(
            n_nodes, gpu_tt.d_node_role, v_minus, v_plus, gpu_tt.d_phi);
        if (!cuda_ok(cudaPeekAtLastError(), "warm start clamp", error)) {
            return false;
        }
        std::string warm_err;
        if (!run_newton_loop_gpu(
                ctx, gpu_tt, barrier, v_minus, v_plus, newton_rel_tol, newton_max_iters,
                ref_scale, stream, out_metrics.newton_iters, out_metrics.lin_iters,
                newton_converged, warm_err)) {
            newton_converged = false;
        }
    }

    if (!newton_converged) {
        // Re-assemble Picard RHS/matrix cleanly if warm-start modified d_facet_m6 / d_sys_rhs
        if (try_warm_start && !force_linear_picard_only) {
            if (!launch_assemble_barrier_gpu(
                    gpu_tt, nullptr, gpu_tt.d_phi_dir, barrier,
                    true, false, true,
                    nullptr, nullptr, nullptr, nullptr,
                    "assemble(picard fallback)", stream, error) ||
                !launch_gather_residual_rhs_gpu(
                    gpu_tt, gpu_tt.d_phi_dir,
                    nullptr, gpu_tt.d_sys_rhs, nullptr,
                    "residual_rhs(picard fallback)", stream, error)) {
                return false;
            }
        }
        if (!cudss_refactor_and_solve(gpu_tt, gpu_tt.d_sys_rhs, gpu_tt.d_delta_phi, stream, error)) {
            return false;
        }
        out_metrics.lin_iters += 1u;
        add_and_clamp_solution_kernel<<<blocks_nodes, kBlockSize, 0, stream>>>(
            n_nodes, gpu_tt.d_node_role,
            gpu_tt.d_phi_dir, 1.0, gpu_tt.d_delta_phi,
            v_minus, v_plus, gpu_tt.d_phi);
        if (!cuda_ok(cudaPeekAtLastError(), "picard add and clamp", error)) {
            return false;
        }
        if (force_linear_picard_only) {
            out_metrics.newton_iters = 0u;
            newton_converged = true;
        } else {
            if (!run_newton_loop_gpu(
                    ctx, gpu_tt, barrier, v_minus, v_plus, newton_rel_tol, newton_max_iters,
                    ref_scale, stream, out_metrics.newton_iters, out_metrics.lin_iters,
                    newton_converged, error)) {
                return false;
            }
        }
    }

    // Final post-solve evaluation at converged d_phi
    if (!launch_assemble_barrier_gpu(
            gpu_tt, gpu_tt.d_phi, nullptr, barrier,
            compute_g_tan, true, false,
            gpu_tt.d_facet_current,
            gpu_tt.d_facet_weighted_dphi,
            gpu_tt.d_facet_max_abs_dphi,
            gpu_tt.d_facet_dphi,
            "assemble(nonlinear post)", stream, error) ||
        !launch_gather_residual_rhs_gpu(
            gpu_tt, gpu_tt.d_phi,
            gpu_tt.d_res_total, nullptr, gpu_tt.d_free_res_sq,
            "residual_rhs(nonlinear post)", stream, error)) {
        return false;
    }
    const int m_count = static_cast<int>(gpu_tt.minus_term_count);
    const int blocks_m = std::max(1, (m_count + kBlockSize - 1) / kBlockSize);
    gather_terminal_current_terms_kernel<<<blocks_m, kBlockSize, 0, stream>>>(
        m_count, gpu_tt.d_minus_term_nodes, gpu_tt.d_res_total, gpu_tt.d_term_curr_buf);
    if (!cuda_ok(cudaPeekAtLastError(), "nonlinear final post kernels", error) ||
        !launch_reduce_scalar(gpu_tt.d_facet_current, n_facets, false,
                              gpu_tt.d_reduce_partials, gpu_tt.reduce_capacity,
                              gpu_tt.d_scalar_tmp, stream, error) ||
        !launch_reduce_scalar(gpu_tt.d_term_curr_buf, m_count, false,
                              gpu_tt.d_reduce_partials, gpu_tt.reduce_capacity,
                              gpu_tt.d_term_curr_scalar, stream, error) ||
        !launch_reduce_scalar(gpu_tt.d_facet_weighted_dphi, n_facets, false,
                              gpu_tt.d_reduce_partials, gpu_tt.reduce_capacity,
                              gpu_tt.d_wdphi_scalar, stream, error) ||
        !launch_reduce_scalar(gpu_tt.d_facet_max_abs_dphi, n_facets, true,
                              gpu_tt.d_reduce_partials, gpu_tt.reduce_capacity,
                              gpu_tt.d_max_dphi_scalar, stream, error) ||
        !launch_reduce_scalar(gpu_tt.d_free_res_sq, n_nodes, false,
                              gpu_tt.d_reduce_partials, gpu_tt.reduce_capacity,
                              gpu_tt.d_res_sq_scalar, stream, error)) {
        return false;
    }

    double final_res_sq = 0.0;
    if (!read_control_doubles(ctx, gpu_tt, gpu_tt.d_res_sq_scalar, 1u, stream, &final_res_sq, error) ||
        !read_control_doubles(ctx, gpu_tt, gpu_tt.d_scalar_tmp, 1u, stream, &out_metrics.current_a, error) ||
        !read_control_doubles(ctx, gpu_tt, gpu_tt.d_max_dphi_scalar, 1u, stream, &out_metrics.max_abs_delta_phi_v, error)) {
        return false;
    }
    const double final_res_norm = std::sqrt(std::max(0.0, final_res_sq));
    const bool residual_ok =
        newton_converged &&
        (force_linear_picard_only
             ? (final_res_norm <= std::max(1.0e-12 * ref_scale, newton_rel_tol * ref_scale))
             : true);
    out_metrics.converged = residual_ok || (final_res_norm <= newton_rel_tol * ref_scale);
    out_metrics.robin_calls = 1u;

    if (!out_metrics.converged) {
        error = "FEM MTJ tunnel Robin cuDSS Newton solver failed to reach newton_rel_tol";
        return false;
    }

    if (compute_g_tan) {
        if (force_linear_picard_only || is_linear_barrier(barrier)) {
            out_metrics.g_tan_s = out_metrics.current_a / applied_dv;
            divide_scalar_kernel<<<1, 1, 0, stream>>>(
                gpu_tt.d_scalar_tmp, applied_dv, gpu_tt.d_gtan_scalar);
            if (!cuda_ok(cudaPeekAtLastError(), "divide_scalar_kernel(linear g_tan)", error)) {
                return false;
            }
        } else {
            // Jacobian matrix terms (d_facet_m6 in 2A / d_facet_sigma_jac in 2B) are already populated at d_phi!
            if (!launch_assemble_barrier_gpu(
                    gpu_tt, gpu_tt.d_phi, gpu_tt.d_phi_dir_unit, barrier,
                    false, false, true,
                    nullptr, nullptr, nullptr, nullptr,
                    "assemble(tangent rhs)", stream, error) ||
                !launch_gather_residual_rhs_gpu(
                    gpu_tt, gpu_tt.d_phi_dir_unit,
                    nullptr, gpu_tt.d_sys_rhs, nullptr,
                    "residual_rhs(tangent rhs)", stream, error) ||
                !cudss_refactor_and_solve(gpu_tt, gpu_tt.d_sys_rhs, gpu_tt.d_delta_phi, stream, error)) {
                return false;
            }
            out_metrics.lin_iters += 1u;
            add_and_clamp_solution_kernel<<<blocks_nodes, kBlockSize, 0, stream>>>(
                n_nodes, gpu_tt.d_node_role,
                gpu_tt.d_phi_dir_unit, 1.0, gpu_tt.d_delta_phi,
                1.0, 0.0, gpu_tt.d_phi_cand);
            if (!cuda_ok(cudaPeekAtLastError(), "add_and_clamp(nonlinear gtan)", error) ||
                !launch_facet_gtan_gpu(
                    gpu_tt, gpu_tt.d_phi, gpu_tt.d_phi_cand, barrier,
                    "tangent gtan kernel", stream, error) ||
                !launch_reduce_scalar(gpu_tt.d_facet_gtan, n_facets, false,
                                      gpu_tt.d_reduce_partials, gpu_tt.reduce_capacity,
                                      gpu_tt.d_gtan_scalar, stream, error) ||
                !read_control_doubles(ctx, gpu_tt, gpu_tt.d_gtan_scalar, 1u, stream,
                                      &out_metrics.g_tan_s, error)) {
                return false;
            }
        }
    }
    return true;
}

bool build_lower_csr_and_gather_tables(
    const TunnelBarrierGpuBuildInput &in,
    std::vector<int32_t> &out_row_ptr,
    std::vector<int32_t> &out_col_idx,
    std::vector<double> &out_base_vals,
    std::vector<uint32_t> &out_bar_offsets,
    std::vector<uint32_t> &out_bar_facet,
    std::vector<uint8_t> &out_bar_pair_sign,
    std::string &error)
{
    const uint32_t n = in.n_nodes;
    const size_t n_facets = in.minus_facets->size();

    std::vector<std::vector<int32_t>> row_cols(n);

    // 1. Collect sparsity pattern (lower triangle: row >= col, with essential rows/cols eliminated to DIAG_ONE)
    for (uint32_t r = 0u; r < n; ++r) {
        if (in.is_essential[r] != 0u) {
            row_cols[r].push_back(static_cast<int32_t>(r));
            continue;
        }
        const int32_t k_begin = in.k_bulk_row_ptr[r];
        const int32_t k_end = in.k_bulk_row_ptr[r + 1u];
        for (int32_t idx = k_begin; idx < k_end; ++idx) {
            const int32_t c = in.k_bulk_col_idx[idx];
            if (c >= 0 && c <= static_cast<int32_t>(r) && in.is_essential[static_cast<size_t>(c)] == 0u) {
                row_cols[r].push_back(c);
            }
        }
        // Always include own diagonal on active non-essential row
        row_cols[r].push_back(static_cast<int32_t>(r));
    }

    for (size_t f = 0u; f < n_facets; ++f) {
        const auto &mt = (*in.minus_facets)[f];
        const auto &pt = (*in.plus_facets)[f];
        const uint32_t d[6] = {mt[0], mt[1], mt[2], pt[0], pt[1], pt[2]};
        for (int i = 0; i < 6; ++i) {
            if (in.is_essential[d[i]] != 0u) {
                continue;
            }
            for (int j = i; j < 6; ++j) {
                if (in.is_essential[d[j]] != 0u) {
                    continue;
                }
                const int32_t r = static_cast<int32_t>(std::max(d[i], d[j]));
                const int32_t c = static_cast<int32_t>(std::min(d[i], d[j]));
                row_cols[static_cast<size_t>(r)].push_back(c);
            }
        }
    }

    out_row_ptr.assign(static_cast<size_t>(n) + 1u, 0);
    for (uint32_t r = 0u; r < n; ++r) {
        auto &cols = row_cols[r];
        std::sort(cols.begin(), cols.end());
        cols.erase(std::unique(cols.begin(), cols.end()), cols.end());
        if (cols.empty() || cols.back() != static_cast<int32_t>(r)) {
            error = "lower CSR construction missing diagonal on row " + std::to_string(r);
            return false;
        }
        const size_t next_sz = static_cast<size_t>(out_row_ptr[r]) + cols.size();
        if (next_sz > static_cast<size_t>(std::numeric_limits<int32_t>::max())) {
            error = "tunnel Robin lower CSR exceeds int32 nnz";
            return false;
        }
        out_row_ptr[r + 1u] = static_cast<int32_t>(next_sz);
    }

    const size_t nnz = static_cast<size_t>(out_row_ptr[n]);
    out_col_idx.resize(nnz);
    out_base_vals.assign(nnz, 0.0);
    for (uint32_t r = 0u; r < n; ++r) {
        const auto &cols = row_cols[r];
        const int32_t base_idx = out_row_ptr[r];
        for (size_t k = 0u; k < cols.size(); ++k) {
            out_col_idx[static_cast<size_t>(base_idx) + k] = cols[k];
        }
        if (in.is_essential[r] != 0u) {
            out_base_vals[static_cast<size_t>(base_idx)] = 1.0;
        } else {
            const int32_t k_begin = in.k_bulk_row_ptr[r];
            const int32_t k_end = in.k_bulk_row_ptr[r + 1u];
            for (int32_t j = k_begin; j < k_end; ++j) {
                const int32_t c = in.k_bulk_col_idx[j];
                if (c < 0 || c > static_cast<int32_t>(r) || in.is_essential[static_cast<size_t>(c)] != 0u) {
                    continue;
                }
                const auto it = std::lower_bound(cols.begin(), cols.end(), c);
                if (it != cols.end() && *it == c) {
                    const size_t pos = static_cast<size_t>(base_idx) +
                                       static_cast<size_t>(it - cols.begin());
                    out_base_vals[pos] += in.k_bulk_vals[j];
                }
            }
        }
    }

    // 2. Build CSR-entry -> barrier-facet gather table (zero atomicAdd, each unordered pair ONCE)
    out_bar_offsets.assign(nnz + 1u, 0u);
    std::vector<uint32_t> bar_counts(nnz, 0u);

    auto find_entry = [&](uint32_t r, int32_t c) -> size_t {
        const auto &cols = row_cols[r];
        const auto it = std::lower_bound(cols.begin(), cols.end(), c);
        return static_cast<size_t>(out_row_ptr[r]) + static_cast<size_t>(it - cols.begin());
    };

    for (size_t f = 0u; f < n_facets; ++f) {
        const auto &mt = (*in.minus_facets)[f];
        const auto &pt = (*in.plus_facets)[f];
        const uint32_t d[6] = {mt[0], mt[1], mt[2], pt[0], pt[1], pt[2]};
        for (int i = 0; i < 6; ++i) {
            if (in.is_essential[d[i]] != 0u) {
                continue;
            }
            for (int j = i; j < 6; ++j) {
                if (in.is_essential[d[j]] != 0u) {
                    continue;
                }
                const uint32_t r = std::max(d[i], d[j]);
                const int32_t c = static_cast<int32_t>(std::min(d[i], d[j]));
                bar_counts[find_entry(r, c)] += 1u;
            }
        }
    }
    for (size_t idx = 0u; idx < nnz; ++idx) {
        out_bar_offsets[idx + 1u] = out_bar_offsets[idx] + bar_counts[idx];
    }
    const size_t bar_total = static_cast<size_t>(out_bar_offsets[nnz]);
    out_bar_facet.assign(bar_total, 0u);
    out_bar_pair_sign.assign(bar_total, 0);
    std::vector<uint32_t> cursor = out_bar_offsets;
    for (size_t f = 0u; f < n_facets; ++f) {
        const auto &mt = (*in.minus_facets)[f];
        const auto &pt = (*in.plus_facets)[f];
        const uint32_t d[6] = {mt[0], mt[1], mt[2], pt[0], pt[1], pt[2]};
        for (int i = 0; i < 6; ++i) {
            if (in.is_essential[d[i]] != 0u) {
                continue;
            }
            const int ca = (i < 3) ? i : (i - 3);
            for (int j = i; j < 6; ++j) {
                if (in.is_essential[d[j]] != 0u) {
                    continue;
                }
                const int cb = (j < 3) ? j : (j - 3);
                const uint32_t r = std::max(d[i], d[j]);
                const int32_t c = static_cast<int32_t>(std::min(d[i], d[j]));
                const int pmin = std::min(ca, cb);
                const int pmax = std::max(ca, cb);
                int pidx = 5;
                if (pmin == 0) { pidx = pmax; }
                else if (pmin == 1) { pidx = 2 + pmax; }
                const bool same_side = ((i < 3) == (j < 3));
                const uint32_t slot = cursor[find_entry(r, c)]++;
                out_bar_facet[slot] = static_cast<uint32_t>(f);
                out_bar_pair_sign[slot] = static_cast<uint8_t>(
                    (same_side ? 0u : 0x80u) | static_cast<uint8_t>(pidx));
            }
        }
    }
    return true;
}

bool build_lower_csr_and_gather_tables_2b(
    const TunnelBarrierGpuBuildInput &in,
    std::vector<int32_t> &out_row_ptr,
    std::vector<int32_t> &out_col_idx,
    std::vector<double> &out_base_vals,
    std::vector<uint32_t> &out_csr_2b_offsets,
    std::vector<uint32_t> &out_csr_2b_facet,
    std::vector<double> &out_csr_2b_kunit,
    std::vector<uint32_t> &out_node_2b_offsets,
    std::vector<uint32_t> &out_node_2b_elem_slot,
    std::vector<uint32_t> &out_facet_2b_offsets,
    std::vector<uint32_t> &out_facet_2b_elems,
    std::string &error)
{
    const uint32_t n = in.n_nodes;
    const size_t n_facets = in.minus_facets->size();
    const size_t n_bar = in.bar_elem_facet_idx.size();
    if (n_bar == 0u || !(in.barrier_thickness_m > 0.0) ||
        in.bar_elem_dofs.size() != n_bar * 6u ||
        in.bar_elem_k_unit.size() != n_bar * 36u ||
        in.bar_elem_flux_vec.size() != n_bar * 6u) {
        error = "GPU 2B tunnel transport build input has invalid barrier element tables";
        return false;
    }

    std::vector<std::vector<int32_t>> row_cols(n);
    for (uint32_t r = 0u; r < n; ++r) {
        if (in.is_essential[r] != 0u) {
            row_cols[r].push_back(static_cast<int32_t>(r));
            continue;
        }
        const int32_t k_begin = in.k_bulk_row_ptr[r];
        const int32_t k_end = in.k_bulk_row_ptr[r + 1u];
        for (int32_t idx = k_begin; idx < k_end; ++idx) {
            const int32_t c = in.k_bulk_col_idx[idx];
            if (c >= 0 && c <= static_cast<int32_t>(r) && in.is_essential[static_cast<size_t>(c)] == 0u) {
                row_cols[r].push_back(c);
            }
        }
        row_cols[r].push_back(static_cast<int32_t>(r));
    }

    for (size_t e = 0u; e < n_bar; ++e) {
        const size_t base = e * 6u;
        for (int a = 0; a < 6; ++a) {
            const uint32_t ra = in.bar_elem_dofs[base + a];
            if (ra >= n || in.is_essential[ra] != 0u) {
                continue;
            }
            for (int b = 0; b < 6; ++b) {
                const uint32_t cb = in.bar_elem_dofs[base + b];
                if (cb >= n || in.is_essential[cb] != 0u || cb > ra) {
                    continue;
                }
                row_cols[ra].push_back(static_cast<int32_t>(cb));
            }
        }
    }

    out_row_ptr.assign(static_cast<size_t>(n) + 1u, 0);
    for (uint32_t r = 0u; r < n; ++r) {
        auto &cols = row_cols[r];
        std::sort(cols.begin(), cols.end());
        cols.erase(std::unique(cols.begin(), cols.end()), cols.end());
        if (cols.empty() || cols.back() != static_cast<int32_t>(r)) {
            error = "2B lower CSR construction missing diagonal on row " + std::to_string(r);
            return false;
        }
        const size_t next_sz = static_cast<size_t>(out_row_ptr[r]) + cols.size();
        if (next_sz > static_cast<size_t>(std::numeric_limits<int32_t>::max())) {
            error = "tunnel 2B lower CSR exceeds int32 nnz";
            return false;
        }
        out_row_ptr[r + 1u] = static_cast<int32_t>(next_sz);
    }

    const size_t nnz = static_cast<size_t>(out_row_ptr[n]);
    out_col_idx.resize(nnz);
    out_base_vals.assign(nnz, 0.0);
    for (uint32_t r = 0u; r < n; ++r) {
        const auto &cols = row_cols[r];
        const int32_t base_idx = out_row_ptr[r];
        for (size_t k = 0u; k < cols.size(); ++k) {
            out_col_idx[static_cast<size_t>(base_idx) + k] = cols[k];
        }
        if (in.is_essential[r] != 0u) {
            out_base_vals[static_cast<size_t>(base_idx)] = 1.0;
        } else {
            const int32_t k_begin = in.k_bulk_row_ptr[r];
            const int32_t k_end = in.k_bulk_row_ptr[r + 1u];
            for (int32_t j = k_begin; j < k_end; ++j) {
                const int32_t c = in.k_bulk_col_idx[j];
                if (c < 0 || c > static_cast<int32_t>(r) || in.is_essential[static_cast<size_t>(c)] != 0u) {
                    continue;
                }
                const auto it = std::lower_bound(cols.begin(), cols.end(), c);
                if (it != cols.end() && *it == c) {
                    const size_t pos = static_cast<size_t>(base_idx) +
                                       static_cast<size_t>(it - cols.begin());
                    out_base_vals[pos] += in.k_bulk_vals[j];
                }
            }
        }
    }

    auto find_entry = [&](uint32_t r, int32_t c) -> size_t {
        const auto &cols = row_cols[r];
        const auto it = std::lower_bound(cols.begin(), cols.end(), c);
        return static_cast<size_t>(out_row_ptr[r]) + static_cast<size_t>(it - cols.begin());
    };

    std::vector<std::vector<std::pair<uint32_t, double>>> slot_terms(nnz);
    for (size_t e = 0u; e < n_bar; ++e) {
        const uint32_t f = in.bar_elem_facet_idx[e];
        if (f >= n_facets) {
            error = "2B barrier element facet index out of range";
            return false;
        }
        const size_t base_d = e * 6u;
        const size_t base_k = e * 36u;
        for (int a = 0; a < 6; ++a) {
            const uint32_t ra = in.bar_elem_dofs[base_d + a];
            if (in.is_essential[ra] != 0u) {
                continue;
            }
            for (int b = 0; b < 6; ++b) {
                const uint32_t cb = in.bar_elem_dofs[base_d + b];
                if (in.is_essential[cb] != 0u || cb > ra) {
                    continue;
                }
                const double k_ab = in.bar_elem_k_unit[base_k + static_cast<size_t>(a * 6 + b)];
                const size_t slot = find_entry(ra, static_cast<int32_t>(cb));
                auto &vec = slot_terms[slot];
                bool merged = false;
                for (auto &kv : vec) {
                    if (kv.first == f) {
                        kv.second += k_ab;
                        merged = true;
                        break;
                    }
                }
                if (!merged) {
                    vec.emplace_back(f, k_ab);
                }
            }
        }
    }

    out_csr_2b_offsets.assign(nnz + 1u, 0u);
    size_t total_csr_terms = 0u;
    for (size_t s = 0u; s < nnz; ++s) {
        total_csr_terms += slot_terms[s].size();
        out_csr_2b_offsets[s + 1u] = static_cast<uint32_t>(total_csr_terms);
    }
    out_csr_2b_facet.reserve(total_csr_terms);
    out_csr_2b_kunit.reserve(total_csr_terms);
    for (size_t s = 0u; s < nnz; ++s) {
        for (const auto &kv : slot_terms[s]) {
            out_csr_2b_facet.push_back(kv.first);
            out_csr_2b_kunit.push_back(kv.second);
        }
    }

    out_node_2b_offsets.assign(static_cast<size_t>(n) + 1u, 0u);
    for (size_t e = 0u; e < n_bar; ++e) {
        const size_t base_d = e * 6u;
        for (int a = 0; a < 6; ++a) {
            out_node_2b_offsets[in.bar_elem_dofs[base_d + a] + 1u] += 1u;
        }
    }
    for (uint32_t i = 0u; i < n; ++i) {
        out_node_2b_offsets[i + 1u] += out_node_2b_offsets[i];
    }
    out_node_2b_elem_slot.assign(out_node_2b_offsets.back(), 0u);
    {
        std::vector<uint32_t> cur = out_node_2b_offsets;
        for (size_t e = 0u; e < n_bar; ++e) {
            const size_t base_d = e * 6u;
            for (int a = 0; a < 6; ++a) {
                const uint32_t dof = in.bar_elem_dofs[base_d + a];
                out_node_2b_elem_slot[cur[dof]++] = static_cast<uint32_t>(base_d + a);
            }
        }
    }

    out_facet_2b_offsets.assign(n_facets + 1u, 0u);
    for (size_t e = 0u; e < n_bar; ++e) {
        out_facet_2b_offsets[in.bar_elem_facet_idx[e] + 1u] += 1u;
    }
    for (size_t f = 0u; f < n_facets; ++f) {
        out_facet_2b_offsets[f + 1u] += out_facet_2b_offsets[f];
    }
    out_facet_2b_elems.assign(out_facet_2b_offsets.back(), 0u);
    {
        std::vector<uint32_t> cur = out_facet_2b_offsets;
        for (size_t e = 0u; e < n_bar; ++e) {
            const uint32_t f = in.bar_elem_facet_idx[e];
            out_facet_2b_elems[cur[f]++] = static_cast<uint32_t>(e);
        }
    }
    return true;
}

} // namespace

bool gpu_tunnel_transport_available() noexcept
{
    return true;
}

bool gpu_tunnel_transport_ready(const Context &ctx) noexcept
{
    const auto &tt = ctx.tunnel_transport;
    if (!tt.enabled || tt.gpu == nullptr || tt.gpu->cudss_handle == nullptr) {
        return false;
    }
    if (tt.circuit_enabled && tt.gpu->circuit_gpu == nullptr) {
        return false;
    }
    if (tt.interface_stt_enabled && tt.gpu->stt_gpu == nullptr) {
        return false;
    }
    if (tt.oersted_enabled && tt.gpu->d_oersted_h_x == nullptr) {
        return false;
    }
    if (tt.vcma_bound && ctx.interfacial_anisotropy.barrier_voltage_view.device_delta_phi == nullptr) {
        return false;
    }
    return true;
}

bool gpu_tunnel_transport_initialize(
    Context &ctx,
    const TunnelBarrierGpuBuildInput &in,
    std::string &error,
    int *error_code_out)
{
    error.clear();
    if (error_code_out != nullptr) {
        *error_code_out = FULLMAG_FEM_OK;
    }
    auto &tt = ctx.tunnel_transport;
    const auto &gpu = ctx.gpu_state.device;
    if (!gpu.lifecycle.allocated || in.n_nodes == 0u ||
        in.minus_facets == nullptr || in.plus_facets == nullptr || in.facet_areas == nullptr) {
        error = "GPU tunnel transport initialize requires allocated FemGpuState and valid barrier topology";
        if (error_code_out != nullptr) { *error_code_out = FULLMAG_FEM_ERR_INVALID; }
        return false;
    }

    auto state = std::make_shared<GpuTunnelTransportState>();
    state->n_nodes = in.n_nodes;
    state->n_facets = static_cast<uint32_t>(in.minus_facets->size());
    state->minus_term_count = static_cast<uint32_t>(in.minus_term_node_count);
    state->barrier_node_count = static_cast<uint32_t>(in.barrier_node_count);
    state->vcma_count = (in.vcma_facet_to_barrier_facet != nullptr)
        ? static_cast<uint32_t>(in.vcma_facet_to_barrier_facet->size())
        : 0u;
    state->total_area = in.total_area;
    state->is_volumetric_2b = in.is_volumetric_2b;
    state->barrier_thickness_m = in.barrier_thickness_m;
    state->n_bar_elems = static_cast<uint32_t>(in.bar_elem_facet_idx.size());

    std::vector<int32_t> lower_row_ptr;
    std::vector<int32_t> lower_col_idx;
    std::vector<double> lower_base_vals;
    std::vector<uint32_t> csr_bar_offsets;
    std::vector<uint32_t> csr_bar_facet;
    std::vector<uint8_t> csr_bar_pair_sign;
    std::vector<uint32_t> csr_2b_offsets;
    std::vector<uint32_t> csr_2b_facet;
    std::vector<double> csr_2b_kunit;
    std::vector<uint32_t> node_2b_offsets;
    std::vector<uint32_t> node_2b_elem_slot;
    std::vector<uint32_t> facet_2b_offsets;
    std::vector<uint32_t> facet_2b_elems;
    if (in.is_volumetric_2b) {
        if (!build_lower_csr_and_gather_tables_2b(
                in, lower_row_ptr, lower_col_idx, lower_base_vals,
                csr_2b_offsets, csr_2b_facet, csr_2b_kunit,
                node_2b_offsets, node_2b_elem_slot,
                facet_2b_offsets, facet_2b_elems, error)) {
            if (error_code_out != nullptr) { *error_code_out = FULLMAG_FEM_ERR_INVALID; }
            return false;
        }
    } else if (!build_lower_csr_and_gather_tables(
            in, lower_row_ptr, lower_col_idx, lower_base_vals,
            csr_bar_offsets, csr_bar_facet, csr_bar_pair_sign, error)) {
        if (error_code_out != nullptr) { *error_code_out = FULLMAG_FEM_ERR_INTERNAL; }
        return false;
    }
    state->lower_nnz = static_cast<uint32_t>(lower_col_idx.size());

    // Build full K_bulk CSR copy on host
    const int32_t k_nnz = in.k_bulk_row_ptr[in.n_nodes];
    std::vector<int32_t> k_row_ptr(in.k_bulk_row_ptr, in.k_bulk_row_ptr + in.n_nodes + 1u);
    std::vector<int32_t> k_col_idx(in.k_bulk_col_idx, in.k_bulk_col_idx + k_nnz);
    std::vector<double> k_vals(in.k_bulk_vals, in.k_bulk_vals + k_nnz);

    // Node-to-barrier-facet gather CSR (used for 2A; empty offsets in 2B)
    std::vector<uint32_t> node_bar_offsets;
    std::vector<uint32_t> node_bar_facet;
    std::vector<uint8_t> node_bar_sc;
    std::vector<uint32_t> m0(state->n_facets), m1(state->n_facets), m2(state->n_facets);
    std::vector<uint32_t> p0(state->n_facets), p1(state->n_facets), p2(state->n_facets);
    for (size_t f = 0u; f < state->n_facets; ++f) {
        const auto &mt = (*in.minus_facets)[f];
        const auto &pt = (*in.plus_facets)[f];
        m0[f] = mt[0]; m1[f] = mt[1]; m2[f] = mt[2];
        p0[f] = pt[0]; p1[f] = pt[1]; p2[f] = pt[2];
    }
    if (!in.is_volumetric_2b) {
        node_bar_offsets.assign(static_cast<size_t>(in.n_nodes) + 1u, 0u);
        for (size_t f = 0u; f < state->n_facets; ++f) {
            const auto &mt = (*in.minus_facets)[f];
            const auto &pt = (*in.plus_facets)[f];
            for (size_t c = 0u; c < 3u; ++c) {
                node_bar_offsets[mt[c] + 1u] += 1u;
                node_bar_offsets[pt[c] + 1u] += 1u;
            }
        }
        for (uint32_t i = 0u; i < in.n_nodes; ++i) {
            node_bar_offsets[i + 1u] += node_bar_offsets[i];
        }
        node_bar_facet.assign(node_bar_offsets.back(), 0u);
        node_bar_sc.assign(node_bar_offsets.back(), 0u);
        std::vector<uint32_t> cur = node_bar_offsets;
        for (size_t f = 0u; f < state->n_facets; ++f) {
            for (size_t c = 0u; c < 3u; ++c) {
                const uint32_t mu = cur[(*in.minus_facets)[f][c]]++;
                node_bar_facet[mu] = static_cast<uint32_t>(f);
                node_bar_sc[mu] = static_cast<uint8_t>(c); // side=0
                const uint32_t pu = cur[(*in.plus_facets)[f][c]]++;
                node_bar_facet[pu] = static_cast<uint32_t>(f);
                node_bar_sc[pu] = static_cast<uint8_t>((1u << 2u) | c); // side=1
            }
        }
    }

    // Node role array for fast clamp/Dirichlet
    std::vector<uint8_t> node_role(in.n_nodes, 0u);
    for (uint32_t d = 0u; d < in.n_nodes; ++d) {
        if (in.active_dof[d] == 0u) {
            node_role[d] = 3u;
        }
    }
    for (size_t k = 0u; k < in.minus_term_node_count; ++k) {
        node_role[in.minus_term_nodes[k]] = 1u;
    }
    for (size_t k = 0u; k < in.plus_term_node_count; ++k) {
        node_role[in.plus_term_nodes[k]] = 2u;
    }

    std::vector<uint32_t> minus_terms(in.minus_term_nodes, in.minus_term_nodes + in.minus_term_node_count);
    std::vector<uint32_t> barrier_nodes;
    if (in.barrier_node_count > 0u && in.barrier_node_indices != nullptr) {
        barrier_nodes.assign(in.barrier_node_indices, in.barrier_node_indices + in.barrier_node_count);
    }

    const int max_reduce_elems = std::max({
        static_cast<int>(in.n_nodes),
        static_cast<int>(state->n_facets),
        static_cast<int>(state->minus_term_count),
        static_cast<int>(state->barrier_node_count),
        1
    });
    state->reduce_capacity = std::max(1, (max_reduce_elems + kBlockSize - 1) / kBlockSize);

    const std::vector<uint8_t> &m_validation_vec =
        in.m_validation_dof.empty() ? in.active_dof : in.m_validation_dof;

    // Upload matrix/topology/workspace arrays
    if (!alloc_upload(lower_row_ptr, state->d_lower_row_ptr, state->total_device_bytes, "lower_row_ptr", error) ||
        !alloc_upload(lower_col_idx, state->d_lower_col_idx, state->total_device_bytes, "lower_col_idx", error) ||
        !alloc_upload(lower_base_vals, state->d_lower_base_vals, state->total_device_bytes, "lower_base_vals", error) ||
        !alloc_zero<double>(state->lower_nnz, state->d_lower_vals, state->total_device_bytes, "lower_vals", error) ||
        !alloc_upload(csr_bar_offsets, state->d_csr_bar_offsets, state->total_device_bytes, "csr_bar_offsets", error) ||
        !alloc_upload(csr_bar_facet, state->d_csr_bar_facet, state->total_device_bytes, "csr_bar_facet", error) ||
        !alloc_upload(csr_bar_pair_sign, state->d_csr_bar_pair_sign, state->total_device_bytes, "csr_bar_pair_sign", error) ||
        !alloc_upload(k_row_ptr, state->d_kbulk_row_ptr, state->total_device_bytes, "kbulk_row_ptr", error) ||
        !alloc_upload(k_col_idx, state->d_kbulk_col_idx, state->total_device_bytes, "kbulk_col_idx", error) ||
        !alloc_upload(k_vals, state->d_kbulk_vals, state->total_device_bytes, "kbulk_vals", error) ||
        !alloc_upload(node_bar_offsets, state->d_node_bar_offsets, state->total_device_bytes, "node_bar_offsets", error) ||
        !alloc_upload(node_bar_facet, state->d_node_bar_facet, state->total_device_bytes, "node_bar_facet", error) ||
        !alloc_upload(node_bar_sc, state->d_node_bar_side_corner, state->total_device_bytes, "node_bar_sc", error) ||
        !alloc_upload(m0, state->d_m0, state->total_device_bytes, "m0", error) ||
        !alloc_upload(m1, state->d_m1, state->total_device_bytes, "m1", error) ||
        !alloc_upload(m2, state->d_m2, state->total_device_bytes, "m2", error) ||
        !alloc_upload(p0, state->d_p0, state->total_device_bytes, "p0", error) ||
        !alloc_upload(p1, state->d_p1, state->total_device_bytes, "p1", error) ||
        !alloc_upload(p2, state->d_p2, state->total_device_bytes, "p2", error) ||
        !alloc_upload(*in.facet_areas, state->d_area, state->total_device_bytes, "facet_areas", error) ||
        !alloc_upload(in.active_dof, state->d_active_dof, state->total_device_bytes, "active_dof", error) ||
        !alloc_upload(m_validation_vec, state->d_m_validation_dof, state->total_device_bytes, "m_validation_dof", error) ||
        !alloc_upload(in.is_essential, state->d_is_essential, state->total_device_bytes, "is_essential", error) ||
        !alloc_upload(node_role, state->d_node_role, state->total_device_bytes, "node_role", error) ||
        !alloc_upload(minus_terms, state->d_minus_term_nodes, state->total_device_bytes, "minus_term_nodes", error) ||
        !alloc_upload(barrier_nodes, state->d_barrier_nodes, state->total_device_bytes, "barrier_nodes", error) ||
        (in.is_volumetric_2b &&
         (!alloc_upload(in.bar_elem_dofs, state->d_bar_elem_dofs, state->total_device_bytes, "bar_elem_dofs", error) ||
          !alloc_upload(in.bar_elem_facet_idx, state->d_bar_elem_facet_idx, state->total_device_bytes, "bar_elem_facet_idx", error) ||
          !alloc_upload(in.bar_elem_k_unit, state->d_bar_elem_k_unit, state->total_device_bytes, "bar_elem_k_unit", error) ||
          !alloc_upload(in.bar_elem_flux_vec, state->d_bar_elem_flux_vec, state->total_device_bytes, "bar_elem_flux_vec", error) ||
          !alloc_zero<double>(static_cast<size_t>(state->n_bar_elems) * 6u, state->d_bar_elem_r6, state->total_device_bytes, "bar_elem_r6", error) ||
          !alloc_zero<double>(state->n_bar_elems, state->d_bar_elem_scalar, state->total_device_bytes, "bar_elem_scalar", error) ||
          !alloc_zero<double>(state->n_facets, state->d_facet_sigma_eff, state->total_device_bytes, "facet_sigma_eff", error) ||
          !alloc_zero<double>(state->n_facets, state->d_facet_sigma_jac, state->total_device_bytes, "facet_sigma_jac", error) ||
          !alloc_upload(csr_2b_offsets, state->d_csr_2b_offsets, state->total_device_bytes, "csr_2b_offsets", error) ||
          !alloc_upload(csr_2b_facet, state->d_csr_2b_facet, state->total_device_bytes, "csr_2b_facet", error) ||
          !alloc_upload(csr_2b_kunit, state->d_csr_2b_kunit, state->total_device_bytes, "csr_2b_kunit", error) ||
          !alloc_upload(node_2b_offsets, state->d_node_2b_offsets, state->total_device_bytes, "node_2b_offsets", error) ||
          !alloc_upload(node_2b_elem_slot, state->d_node_2b_elem_slot, state->total_device_bytes, "node_2b_elem_slot", error) ||
          !alloc_upload(facet_2b_offsets, state->d_facet_2b_offsets, state->total_device_bytes, "facet_2b_offsets", error) ||
          !alloc_upload(facet_2b_elems, state->d_facet_2b_elems, state->total_device_bytes, "facet_2b_elems", error))) ||
        (in.vcma_facet_to_barrier_facet != nullptr &&
         !alloc_upload(*in.vcma_facet_to_barrier_facet, state->d_vcma_map, state->total_device_bytes, "vcma_map", error)) ||
        !alloc_zero<double>(in.n_nodes, state->d_unit_mx, state->total_device_bytes, "unit_mx", error) ||
        !alloc_zero<double>(in.n_nodes, state->d_unit_my, state->total_device_bytes, "unit_my", error) ||
        !alloc_zero<double>(in.n_nodes, state->d_unit_mz, state->total_device_bytes, "unit_mz", error) ||
        !alloc_zero<double>(in.n_nodes, state->d_phi, state->total_device_bytes, "phi", error) ||
        !alloc_zero<double>(in.n_nodes, state->d_phi_backup, state->total_device_bytes, "phi_backup", error) ||
        !alloc_zero<double>(in.n_nodes, state->d_unit_phi, state->total_device_bytes, "unit_phi", error) ||
        !alloc_zero<double>(in.n_nodes, state->d_unit_phi_backup, state->total_device_bytes, "unit_phi_backup", error) ||
        !alloc_zero<double>(in.n_nodes, state->d_phi_dir, state->total_device_bytes, "phi_dir", error) ||
        !alloc_zero<double>(in.n_nodes, state->d_phi_dir_unit, state->total_device_bytes, "phi_dir_unit", error) ||
        !alloc_zero<double>(in.n_nodes, state->d_delta_phi, state->total_device_bytes, "delta_phi", error) ||
        !alloc_zero<double>(in.n_nodes, state->d_phi_cand, state->total_device_bytes, "phi_cand", error) ||
        !alloc_zero<double>(in.n_nodes, state->d_sys_rhs, state->total_device_bytes, "sys_rhs", error) ||
        !alloc_zero<double>(in.n_nodes, state->d_res_total, state->total_device_bytes, "res_total", error) ||
        !alloc_zero<double>(in.n_nodes, state->d_free_res_sq, state->total_device_bytes, "free_res_sq", error) ||
        !alloc_zero<double>(std::max<size_t>(1u, in.minus_term_node_count), state->d_term_curr_buf, state->total_device_bytes, "term_curr_buf", error) ||
        !alloc_zero<double>(static_cast<size_t>(state->n_facets) * 6u, state->d_facet_m6, state->total_device_bytes, "facet_m6", error) ||
        !alloc_zero<double>(static_cast<size_t>(state->n_facets) * 3u, state->d_facet_r3, state->total_device_bytes, "facet_r3", error) ||
        !alloc_zero<double>(state->n_facets, state->d_facet_current, state->total_device_bytes, "facet_current", error) ||
        !alloc_zero<double>(state->n_facets, state->d_facet_current_backup, state->total_device_bytes, "facet_current_backup", error) ||
        !alloc_zero<double>(state->n_facets, state->d_unit_facet_current, state->total_device_bytes, "unit_facet_current", error) ||
        !alloc_zero<double>(state->n_facets, state->d_unit_facet_current_backup, state->total_device_bytes, "unit_facet_current_backup", error) ||
        !alloc_zero<double>(state->n_facets, state->d_facet_weighted_dphi, state->total_device_bytes, "facet_wdphi", error) ||
        !alloc_zero<double>(state->n_facets, state->d_facet_max_abs_dphi, state->total_device_bytes, "facet_max_dphi", error) ||
        !alloc_zero<double>(state->n_facets, state->d_facet_dphi, state->total_device_bytes, "facet_dphi", error) ||
        !alloc_zero<double>(state->n_facets, state->d_facet_dphi_backup, state->total_device_bytes, "facet_dphi_backup", error) ||
        !alloc_zero<double>(state->n_facets, state->d_unit_facet_dphi, state->total_device_bytes, "unit_facet_dphi", error) ||
        !alloc_zero<double>(state->n_facets, state->d_unit_facet_dphi_backup, state->total_device_bytes, "unit_facet_dphi_backup", error) ||
        !alloc_zero<double>(state->n_facets, state->d_facet_gtan, state->total_device_bytes, "facet_gtan", error) ||
        !alloc_zero<double>(state->vcma_count, state->d_vcma_dphi, state->total_device_bytes, "vcma_dphi", error) ||
        !alloc_zero<double>(state->vcma_count, state->d_vcma_dphi_backup, state->total_device_bytes, "vcma_dphi_backup", error) ||
        !alloc_zero<double>(static_cast<size_t>(state->barrier_node_count) * 3u, state->d_refresh_ref_m, state->total_device_bytes, "refresh_ref_m", error) ||
        !alloc_zero<double>(static_cast<size_t>(state->barrier_node_count) * 3u, state->d_refresh_ref_m_backup, state->total_device_bytes, "refresh_ref_m_backup", error) ||
        !alloc_zero<double>(std::max<size_t>(1u, state->barrier_node_count), state->d_dm_sq, state->total_device_bytes, "dm_sq", error) ||
        !alloc_zero<double>(static_cast<size_t>(state->reduce_capacity), state->d_reduce_partials, state->total_device_bytes, "reduce_partials", error) ||
        !alloc_zero<double>(1u, state->d_scalar_tmp, state->total_device_bytes, "scalar_tmp", error) ||
        !alloc_zero<double>(1u, state->d_term_curr_scalar, state->total_device_bytes, "term_curr_scalar", error) ||
        !alloc_zero<double>(1u, state->d_wdphi_scalar, state->total_device_bytes, "wdphi_scalar", error) ||
        !alloc_zero<double>(1u, state->d_max_dphi_scalar, state->total_device_bytes, "max_dphi_scalar", error) ||
        !alloc_zero<double>(1u, state->d_gtan_scalar, state->total_device_bytes, "gtan_scalar", error) ||
        !alloc_zero<double>(1u, state->d_res_sq_scalar, state->total_device_bytes, "res_sq_scalar", error) ||
        !alloc_zero<uint32_t>(1u, state->d_bad_mag_flag, state->total_device_bytes, "bad_mag_flag", error) ||
        !alloc_zero<GpuUnitScalars>(1u, state->d_unit_scalars, state->total_device_bytes, "unit_scalars", error) ||
        !alloc_zero<GpuUnitScalars>(1u, state->d_unit_scalars_backup, state->total_device_bytes, "unit_scalars_backup", error) ||
        !alloc_zero<GpuTunnelScalars>(1u, state->d_stage_scalars, state->total_device_bytes, "stage_scalars", error) ||
        !alloc_zero<GpuTunnelScalars>(1u, state->d_stage_scalars_backup, state->total_device_bytes, "stage_scalars_backup", error) ||
        !cuda_ok(cudaMallocHost(reinterpret_cast<void **>(&state->h_ctrl_doubles_pinned), 4u * sizeof(double)),
                 "alloc pinned ctrl doubles", error) ||
        !cuda_ok(cudaMallocHost(reinterpret_cast<void **>(&state->h_scalars_pinned), sizeof(GpuTunnelScalars)),
                 "alloc pinned stage scalars", error)) {
        if (error_code_out != nullptr) { *error_code_out = FULLMAG_FEM_ERR_INTERNAL; }
        return false;
    }

    // Upload flattened Oersted geometry
    state->oersted_elem_count = static_cast<int>(in.elem_sigma.size());
    state->oersted_vol_qpt_count = static_cast<int>(in.qpt_w_det_j.size());
    state->oersted_gap_count = static_cast<int>(in.gap_facets.size());
    state->oersted_lead_qpt_count = static_cast<int>(in.lead_wq_area.size());

    std::vector<double> node_x(in.n_nodes), node_y(in.n_nodes), node_z(in.n_nodes);
    if (in.node_coords_xyz != nullptr) {
        for (uint32_t i = 0u; i < in.n_nodes; ++i) {
            node_x[i] = in.node_coords_xyz[static_cast<size_t>(i) * 3u + 0u];
            node_y[i] = in.node_coords_xyz[static_cast<size_t>(i) * 3u + 1u];
            node_z[i] = in.node_coords_xyz[static_cast<size_t>(i) * 3u + 2u];
        }
    }
    const size_t total_src_count =
        static_cast<size_t>(state->oersted_vol_qpt_count + state->oersted_gap_count);
    std::vector<double> src_x(total_src_count, 0.0), src_y(total_src_count, 0.0), src_z(total_src_count, 0.0);
    for (int q = 0; q < state->oersted_vol_qpt_count; ++q) {
        src_x[static_cast<size_t>(q)] = in.qpt_pos_x[static_cast<size_t>(q)];
        src_y[static_cast<size_t>(q)] = in.qpt_pos_y[static_cast<size_t>(q)];
        src_z[static_cast<size_t>(q)] = in.qpt_pos_z[static_cast<size_t>(q)];
    }
    std::vector<uint32_t> gap_f(state->oersted_gap_count);
    std::vector<double> gap_dx(state->oersted_gap_count), gap_dy(state->oersted_gap_count), gap_dz(state->oersted_gap_count);
    for (int g = 0; g < state->oersted_gap_count; ++g) {
        const auto &gf = in.gap_facets[static_cast<size_t>(g)];
        const size_t sidx = static_cast<size_t>(state->oersted_vol_qpt_count + g);
        src_x[sidx] = gf.cx; src_y[sidx] = gf.cy; src_z[sidx] = gf.cz;
        gap_f[static_cast<size_t>(g)] = gf.facet_idx;
        gap_dx[static_cast<size_t>(g)] = gf.dx;
        gap_dy[static_cast<size_t>(g)] = gf.dy;
        gap_dz[static_cast<size_t>(g)] = gf.dz;
    }

    if (!alloc_upload(node_x, state->d_node_x, state->total_device_bytes, "oersted node_x", error) ||
        !alloc_upload(node_y, state->d_node_y, state->total_device_bytes, "oersted node_y", error) ||
        !alloc_upload(node_z, state->d_node_z, state->total_device_bytes, "oersted node_z", error) ||
        !alloc_upload(in.elem_sigma, state->d_elem_sigma, state->total_device_bytes, "oersted elem_sigma", error) ||
        !alloc_upload(in.elem_dof_offsets, state->d_elem_dof_offsets, state->total_device_bytes, "oersted elem_dof_offsets", error) ||
        !alloc_upload(in.elem_dofs, state->d_elem_dofs, state->total_device_bytes, "oersted elem_dofs", error) ||
        !alloc_upload(in.elem_center_dshape_xyz, state->d_elem_center_dshape_xyz, state->total_device_bytes, "oersted center_dshape", error) ||
        !alloc_zero<double>(std::max<size_t>(1u, in.elem_sigma.size()), state->d_elem_center_jz, state->total_device_bytes, "oersted center_jz", error) ||
        !alloc_upload(in.qpt_w_det_j, state->d_qpt_w_det_j, state->total_device_bytes, "oersted qpt_w_det_j", error) ||
        !alloc_upload(in.qpt_elem_idx, state->d_qpt_elem_idx, state->total_device_bytes, "oersted qpt_elem_idx", error) ||
        !alloc_upload(in.qpt_dshape_offsets, state->d_qpt_dshape_offsets, state->total_device_bytes, "oersted qpt_dshape_offsets", error) ||
        !alloc_upload(in.qpt_dshape_xyz, state->d_qpt_dshape_xyz, state->total_device_bytes, "oersted qpt_dshape", error) ||
        !alloc_upload(src_x, state->d_src_pos_x, state->total_device_bytes, "oersted src_x", error) ||
        !alloc_upload(src_y, state->d_src_pos_y, state->total_device_bytes, "oersted src_y", error) ||
        !alloc_upload(src_z, state->d_src_pos_z, state->total_device_bytes, "oersted src_z", error) ||
        !alloc_zero<double>(std::max<size_t>(1u, total_src_count), state->d_src_jw_x, state->total_device_bytes, "oersted src_jw_x", error) ||
        !alloc_zero<double>(std::max<size_t>(1u, total_src_count), state->d_src_jw_y, state->total_device_bytes, "oersted src_jw_y", error) ||
        !alloc_zero<double>(std::max<size_t>(1u, total_src_count), state->d_src_jw_z, state->total_device_bytes, "oersted src_jw_z", error) ||
        !alloc_upload(gap_f, state->d_gap_facet_idx, state->total_device_bytes, "oersted gap_f", error) ||
        !alloc_upload(gap_dx, state->d_gap_dx, state->total_device_bytes, "oersted gap_dx", error) ||
        !alloc_upload(gap_dy, state->d_gap_dy, state->total_device_bytes, "oersted gap_dy", error) ||
        !alloc_upload(gap_dz, state->d_gap_dz, state->total_device_bytes, "oersted gap_dz", error) ||
        !alloc_upload(in.lead_pos_x, state->d_lead_pos_x, state->total_device_bytes, "oersted lead_x", error) ||
        !alloc_upload(in.lead_pos_y, state->d_lead_pos_y, state->total_device_bytes, "oersted lead_y", error) ||
        !alloc_upload(in.lead_pos_z, state->d_lead_pos_z, state->total_device_bytes, "oersted lead_z", error) ||
        !alloc_upload(in.lead_wq_area, state->d_lead_wq_area, state->total_device_bytes, "oersted lead_wq_area", error) ||
        !alloc_upload(in.lead_elem_idx, state->d_lead_elem_idx, state->total_device_bytes, "oersted lead_elem_idx", error) ||
        !alloc_upload(in.lead_is_top, state->d_lead_is_top, state->total_device_bytes, "oersted lead_is_top", error)) {
        if (error_code_out != nullptr) { *error_code_out = FULLMAG_FEM_ERR_INTERNAL; }
        return false;
    }

    if (in.stt != nullptr && in.stt->enabled) {
        if (!gpu_interface_stt_initialize(ctx, *in.stt, state->stt_gpu, error)) {
            if (error_code_out != nullptr) { *error_code_out = FULLMAG_FEM_ERR_INTERNAL; }
            return false;
        }
        state->total_device_bytes += state->stt_gpu->total_device_bytes;
    }

    // Initialize constant d_phi_dir_unit (V_minus=1, V_plus=0)
    auto stream = static_cast<cudaStream_t>(ctx.gpu_state.cuda.compute_stream);
    const int n_nodes = static_cast<int>(in.n_nodes);
    const int n_facets = static_cast<int>(state->n_facets);
    const int blocks_nodes = std::max(1, (n_nodes + kBlockSize - 1) / kBlockSize);
    const int blocks_facets = std::max(1, (n_facets + kBlockSize - 1) / kBlockSize);
    init_phi_dirichlet_kernel<<<blocks_nodes, kBlockSize, 0, stream>>>(
        n_nodes, state->d_node_role, 1.0, 0.0, state->d_phi_dir_unit);
    if (!cuda_ok(cudaPeekAtLastError(), "init d_phi_dir_unit", error)) {
        if (error_code_out != nullptr) { *error_code_out = FULLMAG_FEM_ERR_INTERNAL; }
        return false;
    }

    // Populate initial matrix values using m_parallel = (0, 0, 1) and linear barrier_p0 so cuDSS
    // performs symbolic CUDSS_PHASE_ANALYSIS + initial CUDSS_PHASE_FACTORIZATION cleanly!
    fullmag_mtj_tunnel_barrier_desc_v1 barrier_p0 = tt.barrier;
    barrier_p0.v_half_v = 0.0;
    barrier_p0.bdr_c1_p_per_v = 0.0;
    barrier_p0.bdr_c2_p_per_v2 = 0.0;
    barrier_p0.bdr_c1_ap_per_v = 0.0;
    barrier_p0.bdr_c2_ap_per_v2 = 0.0;

    std::vector<double> ones_z(in.n_nodes, 1.0);
    if (!cuda_ok(cudaMemcpyAsync(state->d_unit_mz, ones_z.data(),
                                 static_cast<size_t>(in.n_nodes) * sizeof(double),
                                 cudaMemcpyHostToDevice, stream), "upload initial parallel mz", error)) {
        if (error_code_out != nullptr) { *error_code_out = FULLMAG_FEM_ERR_INTERNAL; }
        return false;
    }
    if (!launch_assemble_barrier_gpu(
            *state, nullptr, state->d_phi_dir_unit, barrier_p0,
            true, false, true,
            nullptr, nullptr, nullptr, nullptr,
            "initial parallel barrier assembly", stream, error) ||
        !launch_gather_csr_vals_gpu(*state, stream, error) ||
        !launch_gather_residual_rhs_gpu(
            *state, state->d_phi_dir_unit,
            nullptr, state->d_sys_rhs, nullptr,
            "initial parallel matrix assembly", stream, error) ||
        !cuda_ok(cudaStreamSynchronize(stream), "sync initial parallel assembly", error)) {
        if (error_code_out != nullptr) { *error_code_out = FULLMAG_FEM_ERR_INTERNAL; }
        return false;
    }

    const int64_t n64 = static_cast<int64_t>(in.n_nodes);
    const int64_t nnz64 = static_cast<int64_t>(state->lower_nnz);
    if (!cudss_ok(cudssCreate(&state->cudss_handle), "create handle", error) ||
        !cudss_ok(cudssSetStream(state->cudss_handle, stream), "set stream", error) ||
        !cudss_ok(cudssConfigCreate(&state->cudss_config), "create config", error) ||
        !cudss_ok(cudssDataCreate(state->cudss_handle, &state->cudss_data), "create data", error) ||
        !cudss_ok(cudssMatrixCreateCsr(&state->cudss_matrix, n64, n64, nnz64,
                                       state->d_lower_row_ptr, nullptr,
                                       state->d_lower_col_idx, state->d_lower_vals,
                                       CUDSS_R_32I, CUDSS_R_32I, CUDSS_R_64F,
                                       CUDSS_MTYPE_SPD, CUDSS_MVIEW_LOWER, CUDSS_BASE_ZERO),
                  "create CSR matrix", error) ||
        !cudss_ok(cudssMatrixCreateDn(&state->cudss_rhs, n64, 1, n64, state->d_sys_rhs,
                                      CUDSS_R_64F, CUDSS_LAYOUT_COL_MAJOR),
                  "create RHS", error) ||
        !cudss_ok(cudssMatrixCreateDn(&state->cudss_sol, n64, 1, n64, state->d_delta_phi,
                                      CUDSS_R_64F, CUDSS_LAYOUT_COL_MAJOR),
                  "create solution", error) ||
        !cudss_ok(cudssExecute(state->cudss_handle, CUDSS_PHASE_ANALYSIS, state->cudss_config,
                               state->cudss_data, state->cudss_matrix, state->cudss_sol,
                               state->cudss_rhs), "analysis", error) ||
        !cuda_ok(cudaStreamSynchronize(stream), "sync analysis", error)) {
        if (error_code_out != nullptr) { *error_code_out = FULLMAG_FEM_ERR_INTERNAL; }
        return false;
    }

    int64_t estimates[16] = {0};
    size_t written = 0u;
    size_t free_bytes = 0u;
    size_t total_bytes = 0u;
    if (!cudss_ok(cudssDataGet(state->cudss_handle, state->cudss_data, CUDSS_DATA_MEMORY_ESTIMATES,
                               estimates, sizeof(estimates), &written), "memory estimate", error) ||
        !cuda_ok(cudaMemGetInfo(&free_bytes, &total_bytes), "memory query", error)) {
        if (error_code_out != nullptr) { *error_code_out = FULLMAG_FEM_ERR_INTERNAL; }
        return false;
    }
    const uint64_t reserve = std::max<uint64_t>(kMinVramReserveBytes, static_cast<uint64_t>(total_bytes) / 20u);
    const uint64_t budget = (static_cast<uint64_t>(free_bytes) > reserve)
        ? (static_cast<uint64_t>(free_bytes) - reserve)
        : 0u;
    if (estimates[1] > 0 && static_cast<uint64_t>(estimates[1]) > budget) {
        error = "FEM GPU MTJ tunnel Robin cuDSS estimated peak VRAM exceeds device budget";
        if (error_code_out != nullptr) { *error_code_out = FULLMAG_FEM_ERR_UNAVAILABLE; }
        return false;
    }

    int info = -1;
    if (!cudss_ok(cudssExecute(state->cudss_handle, CUDSS_PHASE_FACTORIZATION, state->cudss_config,
                               state->cudss_data, state->cudss_matrix, state->cudss_sol,
                               state->cudss_rhs), "initial factorization", error) ||
        !cuda_ok(cudaStreamSynchronize(stream), "sync factorization", error) ||
        !cudss_ok(cudssDataGet(state->cudss_handle, state->cudss_data, CUDSS_DATA_INFO,
                               &info, sizeof(info), &written), "query CUDSS_DATA_INFO", error)) {
        if (error_code_out != nullptr) { *error_code_out = FULLMAG_FEM_ERR_INTERNAL; }
        return false;
    }
    if (info != 0) {
        error = "FEM GPU MTJ tunnel Robin initial cuDSS factorization reported non-SPD info=" +
                std::to_string(info);
        if (error_code_out != nullptr) { *error_code_out = FULLMAG_FEM_ERR_INTERNAL; }
        return false;
    }

    // Solve parallel reference at (V-=1, V+=0) to compute R_{P,ref,4T}
    if (!cudss_ok(cudssExecute(state->cudss_handle, CUDSS_PHASE_SOLVE, state->cudss_config,
                               state->cudss_data, state->cudss_matrix, state->cudss_sol,
                               state->cudss_rhs), "initial parallel solve", error)) {
        if (error_code_out != nullptr) { *error_code_out = FULLMAG_FEM_ERR_INTERNAL; }
        return false;
    }
    add_and_clamp_solution_kernel<<<blocks_nodes, kBlockSize, 0, stream>>>(
        n_nodes, state->d_node_role,
        state->d_phi_dir_unit, 1.0, state->d_delta_phi,
        1.0, 0.0, state->d_unit_phi);
    if (!cuda_ok(cudaPeekAtLastError(), "add_and_clamp_solution(parallel ref)", error) ||
        !launch_assemble_barrier_gpu(
            *state, state->d_unit_phi, nullptr, barrier_p0,
            false, true, false,
            state->d_unit_facet_current, nullptr, nullptr, nullptr,
            "parallel reference post kernels", stream, error) ||
        !launch_reduce_scalar(state->d_unit_facet_current, n_facets, false,
                              state->d_reduce_partials, state->reduce_capacity,
                              state->d_scalar_tmp, stream, error) ||
        !cuda_ok(cudaStreamSynchronize(stream), "sync parallel reference", error)) {
        if (error_code_out != nullptr) { *error_code_out = FULLMAG_FEM_ERR_INTERNAL; }
        return false;
    }
    double i_p_ref = 0.0;
    if (!cuda_ok(cudaMemcpy(&i_p_ref, state->d_scalar_tmp, sizeof(double), cudaMemcpyDeviceToHost),
                 "copy parallel reference current", error)) {
        if (error_code_out != nullptr) { *error_code_out = FULLMAG_FEM_ERR_INTERNAL; }
        return false;
    }

    tt.r_p_ref_4t_ohm = (i_p_ref > 0.0) ? (1.0 / i_p_ref) : 0.0;
    tt.resolved_solver = in.is_volumetric_2b
        ? "fem_charge_tunnel_volumetric_cudss_cuda_v1"
        : "fem_charge_tunnel_robin_cudss_cuda_v1";
    tt.gpu = std::move(state);
    record_host_to_device(ctx.transfer_audit.audit, tt.gpu->total_device_bytes);
    return true;
}

namespace {

bool invalidate_stage_scalars_and_mirrors(
    Context &ctx,
    GpuTunnelTransportState &gpu_tt,
    std::string &error)
{
    gpu_tt.has_valid_solution_mirror = false;
    gpu_tt.unit_potential_valid_mirror = false;
    if (gpu_tt.d_stage_scalars == nullptr) {
        return true;
    }
    GpuTunnelScalars tmp_scalars{};
    auto stream = static_cast<cudaStream_t>(ctx.gpu_state.cuda.compute_stream);
    if (!cuda_ok(cudaStreamSynchronize(stream), "sync before tunnel scalar validity reset", error) ||
        !cuda_ok(cudaMemcpy(&tmp_scalars, gpu_tt.d_stage_scalars, sizeof(tmp_scalars),
                            cudaMemcpyDeviceToHost),
                 "read stage scalars before tunnel validity reset", error)) {
        return false;
    }
    tmp_scalars.has_valid_solution = 0u;
    tmp_scalars.unit_potential_valid = 0u;
    tmp_scalars.breakdown_triggered = 0u;
    tmp_scalars.abort_flag = 0u;
    if (!cuda_ok(cudaMemcpy(gpu_tt.d_stage_scalars, &tmp_scalars, sizeof(tmp_scalars),
                            cudaMemcpyHostToDevice),
                 "write stage scalars after tunnel validity reset", error)) {
        return false;
    }
    return true;
}

} // namespace

bool gpu_tunnel_transport_invalidate_solution(
    Context &ctx,
    std::string &error)
{
    error.clear();
    auto &tt = ctx.tunnel_transport;
    if (tt.gpu == nullptr) {
        return true;
    }
    return invalidate_stage_scalars_and_mirrors(ctx, *tt.gpu, error);
}

bool gpu_tunnel_transport_configure_circuit(
    Context &ctx,
    const MtjCircuitBridgeConfig *circuit_cfg_or_null,
    bool oersted_enabled,
    uint32_t oersted_lead_closure,
    const std::vector<double> &field_line_h_basis_xyz,
    std::string &error,
    int *error_code_out)
{
    error.clear();
    if (error_code_out != nullptr) {
        *error_code_out = FULLMAG_FEM_OK;
    }
    auto &tt = ctx.tunnel_transport;
    if (tt.gpu == nullptr) {
        error = "GPU tunnel transport circuit config called without initialized GPU transport";
        if (error_code_out != nullptr) { *error_code_out = FULLMAG_FEM_ERR_INVALID; }
        return false;
    }
    auto &gpu_tt = *tt.gpu;

    std::shared_ptr<MtjCircuitGpuBridge> next_circuit;
    if (circuit_cfg_or_null != nullptr) {
        next_circuit = std::make_shared<MtjCircuitGpuBridge>();
        if (!next_circuit->initialize(*circuit_cfg_or_null, error)) {
            if (error_code_out != nullptr) { *error_code_out = FULLMAG_FEM_ERR_INVALID; }
            return false;
        }
    }

    gpu_tt.circuit_gpu = std::move(next_circuit);

    free_dev(gpu_tt.d_fl_h_basis_x);
    free_dev(gpu_tt.d_fl_h_basis_y);
    free_dev(gpu_tt.d_fl_h_basis_z);
    if (!field_line_h_basis_xyz.empty() &&
        field_line_h_basis_xyz.size() == static_cast<size_t>(gpu_tt.n_nodes) * 3u) {
        std::vector<double> fx(gpu_tt.n_nodes), fy(gpu_tt.n_nodes), fz(gpu_tt.n_nodes);
        for (uint32_t i = 0u; i < gpu_tt.n_nodes; ++i) {
            fx[i] = field_line_h_basis_xyz[static_cast<size_t>(i) * 3u + 0u];
            fy[i] = field_line_h_basis_xyz[static_cast<size_t>(i) * 3u + 1u];
            fz[i] = field_line_h_basis_xyz[static_cast<size_t>(i) * 3u + 2u];
        }
        uint64_t upload_bytes = 0u;
        if (!alloc_upload(fx, gpu_tt.d_fl_h_basis_x, upload_bytes, "fl_basis_x", error) ||
            !alloc_upload(fy, gpu_tt.d_fl_h_basis_y, upload_bytes, "fl_basis_y", error) ||
            !alloc_upload(fz, gpu_tt.d_fl_h_basis_z, upload_bytes, "fl_basis_z", error)) {
            if (error_code_out != nullptr) { *error_code_out = FULLMAG_FEM_ERR_INTERNAL; }
            return false;
        }
        gpu_tt.total_device_bytes += upload_bytes;
        record_host_to_device(ctx.transfer_audit.audit, upload_bytes);
    }

    if (oersted_enabled && gpu_tt.d_oersted_h_x == nullptr) {
        uint64_t oe_bytes = 0u;
        if (!alloc_zero<double>(gpu_tt.n_nodes, gpu_tt.d_oersted_h_x, oe_bytes, "oersted_h_x", error) ||
            !alloc_zero<double>(gpu_tt.n_nodes, gpu_tt.d_oersted_h_y, oe_bytes, "oersted_h_y", error) ||
            !alloc_zero<double>(gpu_tt.n_nodes, gpu_tt.d_oersted_h_z, oe_bytes, "oersted_h_z", error) ||
            !alloc_zero<double>(gpu_tt.n_nodes, gpu_tt.d_oersted_h_x_backup, oe_bytes, "oersted_h_x_backup", error) ||
            !alloc_zero<double>(gpu_tt.n_nodes, gpu_tt.d_oersted_h_y_backup, oe_bytes, "oersted_h_y_backup", error) ||
            !alloc_zero<double>(gpu_tt.n_nodes, gpu_tt.d_oersted_h_z_backup, oe_bytes, "oersted_h_z_backup", error)) {
            if (error_code_out != nullptr) { *error_code_out = FULLMAG_FEM_ERR_INTERNAL; }
            return false;
        }
        gpu_tt.total_device_bytes += oe_bytes;
    } else if (!oersted_enabled && gpu_tt.d_oersted_h_x != nullptr) {
        const size_t bytes = static_cast<size_t>(gpu_tt.n_nodes) * sizeof(double);
        cudaMemset(gpu_tt.d_oersted_h_x, 0, bytes);
        cudaMemset(gpu_tt.d_oersted_h_y, 0, bytes);
        cudaMemset(gpu_tt.d_oersted_h_z, 0, bytes);
    }

    // Reset solution state mirrors matching CPU configure_tunnel_circuit while preserving counters
    if (!invalidate_stage_scalars_and_mirrors(ctx, gpu_tt, error)) {
        if (error_code_out != nullptr) { *error_code_out = FULLMAG_FEM_ERR_INTERNAL; }
        return false;
    }
    (void)oersted_lead_closure;
    return true;
}

void gpu_tunnel_transport_clear_circuit_and_oersted(Context &ctx) noexcept
{
    auto &tt = ctx.tunnel_transport;
    if (tt.gpu == nullptr) {
        return;
    }
    tt.gpu->circuit_gpu.reset();
    free_dev(tt.gpu->d_fl_h_basis_x);
    free_dev(tt.gpu->d_fl_h_basis_y);
    free_dev(tt.gpu->d_fl_h_basis_z);
    if (tt.gpu->d_oersted_h_x != nullptr) {
        const size_t bytes = static_cast<size_t>(tt.gpu->n_nodes) * sizeof(double);
        cudaMemset(tt.gpu->d_oersted_h_x, 0, bytes);
        cudaMemset(tt.gpu->d_oersted_h_y, 0, bytes);
        cudaMemset(tt.gpu->d_oersted_h_z, 0, bytes);
    }
}

bool gpu_tunnel_transport_evaluate_stage(
    Context &ctx,
    const FemGpuComponentField &m,
    void *raw_stream,
    double evaluation_time_s,
    double dt_stage_s,
    bool is_configure_initial_eval,
    std::string &reason)
{
    auto &tt = ctx.tunnel_transport;
    if (!tt.enabled) {
        return true;
    }
    if (tt.gpu == nullptr || tt.gpu->cudss_handle == nullptr) {
        reason = "GPU tunnel transport evaluate_stage called without initialized GPU state";
        return false;
    }
    auto &gpu_tt = *tt.gpu;
    auto stream = static_cast<cudaStream_t>(raw_stream);
    const int n_nodes = static_cast<int>(gpu_tt.n_nodes);
    const int n_facets = static_cast<int>(gpu_tt.n_facets);
    const int blocks_nodes = std::max(1, (n_nodes + kBlockSize - 1) / kBlockSize);
    const int blocks_facets = std::max(1, (n_facets + kBlockSize - 1) / kBlockSize);
    const int n_bn = static_cast<int>(gpu_tt.barrier_node_count);
    const int blocks_bn = std::max(1, (n_bn + kBlockSize - 1) / kBlockSize);

    if (!cuda_ok(cudaMemsetAsync(gpu_tt.d_bad_mag_flag, 0, sizeof(uint32_t), stream),
                 "zero bad_mag_flag", reason)) {
        return false;
    }
    validate_and_extract_unit_m_kernel<<<blocks_nodes, kBlockSize, 0, stream>>>(
        m.x, m.y, m.z,
        (gpu_tt.d_m_validation_dof != nullptr) ? gpu_tt.d_m_validation_dof : gpu_tt.d_active_dof,
        gpu_tt.d_unit_mx, gpu_tt.d_unit_my, gpu_tt.d_unit_mz,
        gpu_tt.d_bad_mag_flag, n_nodes);
    if (!cuda_ok(cudaPeekAtLastError(), "validate_and_extract_unit_m_kernel", reason)) {
        return false;
    }

    tt.last_stage_time_s = evaluation_time_s;

    auto mag_within_threshold_gpu = [&](bool &hit) -> bool {
        hit = false;
        if (tt.barrier.refresh_mode != FULLMAG_MTJ_REFRESH_MAG_THRESHOLD ||
            !gpu_tt.has_valid_solution_mirror || n_bn <= 0) {
            return true;
        }
        compute_barrier_dm_sq_kernel<<<blocks_bn, kBlockSize, 0, stream>>>(
            n_bn, gpu_tt.d_barrier_nodes, m.x, m.y, m.z, gpu_tt.d_refresh_ref_m, gpu_tt.d_dm_sq);
        if (!cuda_ok(cudaPeekAtLastError(), "compute_barrier_dm_sq_kernel", reason) ||
            !launch_reduce_scalar(gpu_tt.d_dm_sq, n_bn, true,
                                  gpu_tt.d_reduce_partials, gpu_tt.reduce_capacity,
                                  gpu_tt.d_scalar_tmp, stream, reason)) {
            return false;
        }
        double max_dm_sq = 0.0;
        if (!read_control_doubles(ctx, gpu_tt, gpu_tt.d_scalar_tmp, 1u, stream, &max_dm_sq, reason)) {
            return false;
        }
        hit = (std::sqrt(std::max(0.0, max_dm_sq)) < tt.barrier.refresh_epsilon_m);
        return true;
    };

    auto update_refresh_ref_m_gpu = [&]() -> bool {
        if (tt.barrier.refresh_mode == FULLMAG_MTJ_REFRESH_MAG_THRESHOLD && n_bn > 0) {
            update_barrier_ref_m_kernel<<<blocks_bn, kBlockSize, 0, stream>>>(
                n_bn, gpu_tt.d_barrier_nodes, m.x, m.y, m.z, gpu_tt.d_refresh_ref_m);
            return cuda_ok(cudaPeekAtLastError(), "update_barrier_ref_m_kernel", reason);
        }
        return true;
    };

    const bool linear_bar = is_linear_barrier(tt.barrier);

    if (linear_bar) {
        // Linear barrier fast path (both with and without ExternalCircuit DAE; zero host sync on PER_RK_STAGE / UNIT_BIAS_LINEAR!)
        bool cache_hit = false;
        if (tt.barrier.refresh_mode == FULLMAG_MTJ_REFRESH_MAG_THRESHOLD) {
            if (!mag_within_threshold_gpu(cache_hit)) {
                return false;
            }
            if (tt.circuit_enabled && !gpu_tt.unit_potential_valid_mirror) {
                cache_hit = false;
            }
        }

        const bool skip_unit_solve =
            cache_hit ||
            (!tt.circuit_enabled &&
             tt.barrier.refresh_mode != FULLMAG_MTJ_REFRESH_MAG_THRESHOLD &&
             std::abs(tt.minus_terminal_potential_v - tt.plus_terminal_potential_v) <= 1.0e-30);

        bool solved_unit_this_stage = false;
        if (!skip_unit_solve) {
            if (!solve_unit_linear_gpu(gpu_tt, tt.barrier, stream, reason) ||
                !update_refresh_ref_m_gpu()) {
                return false;
            }
            solved_unit_this_stage = true;
        }

        const double *d_v_minus_ptr = nullptr;
        const uint32_t *d_circ_conv_ptr = nullptr;
        if (tt.circuit_enabled) {
            if (gpu_tt.circuit_gpu == nullptr) {
                reason = "GPU tunnel transport circuit_enabled without active MtjCircuitGpuBridge";
                return false;
            }
            if (!gpu_tt.circuit_gpu->launch_linear_stage_solve(
                    evaluation_time_s, dt_stage_s,
                    &gpu_tt.d_unit_scalars->current_a,
                    &gpu_tt.d_unit_scalars->max_abs_delta_phi_v,
                    stream, reason)) {
                return false;
            }
            d_v_minus_ptr = gpu_tt.circuit_gpu->device_stage_v_junc_ptr();
            d_circ_conv_ptr = gpu_tt.circuit_gpu->device_last_converged_ptr();
        }

        const int max_nf = std::max(n_nodes, n_facets);
        const int blocks_nf = std::max(1, (max_nf + kBlockSize - 1) / kBlockSize);
        scale_unit_potential_and_facets_kernel<<<blocks_nf, kBlockSize, 0, stream>>>(
            n_nodes, n_facets, gpu_tt.d_active_dof,
            gpu_tt.d_unit_phi, gpu_tt.d_unit_facet_dphi, gpu_tt.d_unit_facet_current,
            d_v_minus_ptr, tt.minus_terminal_potential_v, tt.plus_terminal_potential_v,
            gpu_tt.d_phi, gpu_tt.d_facet_dphi, gpu_tt.d_facet_current);
        if (!cuda_ok(cudaPeekAtLastError(), "scale_unit_potential_and_facets_kernel", reason)) {
            return false;
        }

        const bool count_solve =
            tt.circuit_enabled
                ? solved_unit_this_stage
                : !cache_hit;
        publish_linear_stage_scalars_kernel<<<1, 1, 0, stream>>>(
            gpu_tt.d_unit_scalars,
            d_v_minus_ptr,
            tt.minus_terminal_potential_v,
            tt.plus_terminal_potential_v,
            gpu_tt.unit_potential_valid_mirror,
            count_solve,
            cache_hit,
            tt.barrier.v_breakdown_v,
            tt.barrier.breakdown_policy,
            d_circ_conv_ptr,
            gpu_tt.d_bad_mag_flag,
            gpu_tt.d_stage_scalars);
        if (!cuda_ok(cudaPeekAtLastError(), "publish_linear_stage_scalars_kernel", reason)) {
            return false;
        }
        gpu_tt.has_valid_solution_mirror = true;
    } else if (tt.circuit_enabled) {
        // Nonlinear BDR barrier coupled to ExternalCircuit DAE on GPU
        if (gpu_tt.circuit_gpu == nullptr) {
            reason = "GPU tunnel transport circuit_enabled without active MtjCircuitGpuBridge";
            return false;
        }
        auto &circ = *gpu_tt.circuit_gpu;
        uint64_t add_solves = 0u;
        uint32_t newton_sum = 0u;
        uint32_t lin_sum = 0u;
        const bool just_initialized = !circ.is_initialized_host_mirror();
        NonlinearSolveMetrics last_metrics{};
        double last_v_junc = 0.0;
        bool has_last = false;

        if (just_initialized) {
            NonlinearSolveMetrics m0_sol{};
            if (!solve_nonlinear_robin_gpu(
                    ctx, gpu_tt, tt.barrier, 0.0, 0.0, tt.newton_rel_tol, tt.newton_max_iters,
                    false, false, true, stream, m0_sol, reason)) {
                return false;
            }
            add_solves += m0_sol.robin_calls;
            newton_sum += m0_sol.newton_iters;
            lin_sum += m0_sol.lin_iters;

            double v_guess = 0.0;
            uint64_t d2h_b = 0u;
            if (!circ.launch_prepare_stage(evaluation_time_s, gpu_tt.d_gtan_scalar, stream,
                                           v_guess, d2h_b, reason)) {
                return false;
            }
            record_device_control_scalar_to_host(ctx.transfer_audit.audit, d2h_b);

            bool dc_conv = false;
            double v_cur = v_guess;
            const uint32_t max_c_iters = circ.newton_max_iters();
            const double tol_v = circ.newton_tol_v();
            for (uint32_t it = 0u; it < max_c_iters; ++it) {
                NonlinearSolveMetrics dc_sol{};
                if (!solve_nonlinear_robin_gpu(
                        ctx, gpu_tt, tt.barrier, v_cur, 0.0, tt.newton_rel_tol, tt.newton_max_iters,
                        false, gpu_tt.has_valid_solution_mirror || has_last, true, stream, dc_sol, reason)) {
                    return false;
                }
                add_solves += dc_sol.robin_calls;
                newton_sum += dc_sol.newton_iters;
                lin_sum += dc_sol.lin_iters;
                gpu_tt.has_valid_solution_mirror = true;
                last_metrics = dc_sol;
                last_v_junc = v_cur;
                has_last = true;

                MtjGpuCircuitStepStatus cst{};
                if (!circ.launch_nonlinear_newton_step(
                        evaluation_time_s, 0.0, gpu_tt.d_scalar_tmp, gpu_tt.d_gtan_scalar,
                        gpu_tt.d_max_dphi_scalar, it, true, stream, cst, d2h_b, reason)) {
                    return false;
                }
                record_device_control_scalar_to_host(ctx.transfer_audit.audit, d2h_b);
                if (cst.singular != 0u) {
                    reason = "FEM GPU MTJ external circuit DC equilibrium Newton step became singular";
                    return false;
                }
                v_cur = cst.v_junc_v;
                if (cst.dv_junc_v <= tol_v && cst.max_residual <= 1.0e-12) {
                    dc_conv = true;
                    break;
                }
            }
            if (!dc_conv) {
                reason = "FEM GPU MTJ external circuit DC equilibrium failed to converge";
                return false;
            }
            if (!has_last || std::abs(last_v_junc - v_cur) > 1.0e-13 * std::max(1.0, std::abs(v_cur))) {
                if (!solve_nonlinear_robin_gpu(
                        ctx, gpu_tt, tt.barrier, v_cur, 0.0, tt.newton_rel_tol, tt.newton_max_iters,
                        false, true, true, stream, last_metrics, reason)) {
                    return false;
                }
                add_solves += last_metrics.robin_calls;
                newton_sum += last_metrics.newton_iters;
                lin_sum += last_metrics.lin_iters;
                last_v_junc = v_cur;
                has_last = true;
            }
            if (!circ.launch_commit_dc_equilibrium(
                    evaluation_time_s, gpu_tt.d_scalar_tmp, gpu_tt.d_gtan_scalar,
                    gpu_tt.d_max_dphi_scalar, stream, reason)) {
                return false;
            }
        }

        // Live stage solve
        double v_cur = 0.0;
        uint64_t d2h_b = 0u;
        if (!circ.launch_prepare_stage(evaluation_time_s, nullptr, stream, v_cur, d2h_b, reason)) {
            return false;
        }
        record_device_control_scalar_to_host(ctx.transfer_audit.audit, d2h_b);

        bool stage_conv = false;
        const uint32_t max_c_iters = circ.newton_max_iters();
        const double tol_v = circ.newton_tol_v();
        for (uint32_t it = 0u; it < max_c_iters; ++it) {
            NonlinearSolveMetrics st_sol{};
            if (!solve_nonlinear_robin_gpu(
                    ctx, gpu_tt, tt.barrier, v_cur, 0.0, tt.newton_rel_tol, tt.newton_max_iters,
                    false, gpu_tt.has_valid_solution_mirror || has_last, true, stream, st_sol, reason)) {
                return false;
            }
            add_solves += st_sol.robin_calls;
            newton_sum += st_sol.newton_iters;
            lin_sum += st_sol.lin_iters;
            gpu_tt.has_valid_solution_mirror = true;
            last_metrics = st_sol;
            last_v_junc = v_cur;
            has_last = true;

            MtjGpuCircuitStepStatus cst{};
            if (!circ.launch_nonlinear_newton_step(
                    evaluation_time_s, dt_stage_s, gpu_tt.d_scalar_tmp, gpu_tt.d_gtan_scalar,
                    gpu_tt.d_max_dphi_scalar, it, false, stream, cst, d2h_b, reason)) {
                return false;
            }
            record_device_control_scalar_to_host(ctx.transfer_audit.audit, d2h_b);
            if (cst.singular != 0u) {
                reason = "FEM GPU MTJ external circuit stage Newton step became singular";
                return false;
            }
            v_cur = cst.v_junc_v;
            if (cst.dv_junc_v <= tol_v && cst.max_residual <= 1.0e-12) {
                stage_conv = true;
                break;
            }
        }
        if (!stage_conv) {
            reason = "FEM GPU MTJ external circuit stage Newton solve failed to converge";
            return false;
        }
        if (!has_last || std::abs(last_v_junc - v_cur) > 1.0e-13 * std::max(1.0, std::abs(v_cur))) {
            if (!solve_nonlinear_robin_gpu(
                    ctx, gpu_tt, tt.barrier, v_cur, 0.0, tt.newton_rel_tol, tt.newton_max_iters,
                    false, gpu_tt.has_valid_solution_mirror || has_last, true, stream,
                    last_metrics, reason)) {
                return false;
            }
            add_solves += last_metrics.robin_calls;
            newton_sum += last_metrics.newton_iters;
            lin_sum += last_metrics.lin_iters;
        }

        if (!circ.launch_sync_nonlinear_stage_record(
                evaluation_time_s, just_initialized && dt_stage_s <= 0.0,
                gpu_tt.d_scalar_tmp, gpu_tt.d_gtan_scalar, gpu_tt.d_max_dphi_scalar,
                stream, reason) ||
            !update_refresh_ref_m_gpu()) {
            return false;
        }
        tt.minus_terminal_potential_v = v_cur;
        tt.plus_terminal_potential_v = 0.0;

        if (std::abs(v_cur) <= 1.0e-30) {
            finalize_zero_bias_scalars_kernel<<<1, 1, 0, stream>>>(
                0.0,
                gpu_tt.d_gtan_scalar,
                v_cur,
                lin_sum,
                add_solves,
                tt.barrier.v_breakdown_v,
                gpu_tt.d_bad_mag_flag,
                gpu_tt.d_stage_scalars);
        } else {
            finalize_nonlinear_stage_scalars_kernel<<<1, 1, 0, stream>>>(
                gpu_tt.d_scalar_tmp, gpu_tt.d_term_curr_scalar, gpu_tt.d_wdphi_scalar,
                gpu_tt.d_max_dphi_scalar, gpu_tt.total_area,
                v_cur, 0.0, newton_sum, lin_sum, add_solves, true,
                tt.barrier.v_breakdown_v, tt.barrier.breakdown_policy,
                gpu_tt.d_bad_mag_flag, gpu_tt.d_stage_scalars);
        }
        if (!cuda_ok(cudaPeekAtLastError(), "finalize nonlinear stage scalars (circuit)", reason)) {
            return false;
        }
    } else {
        // Nonlinear BDR barrier without external circuit
        bool cache_hit = false;
        if (!mag_within_threshold_gpu(cache_hit)) {
            return false;
        }
        if (!cache_hit) {
            NonlinearSolveMetrics nl_sol{};
            if (!solve_nonlinear_robin_gpu(
                    ctx, gpu_tt, tt.barrier,
                    tt.minus_terminal_potential_v, tt.plus_terminal_potential_v,
                    tt.newton_rel_tol, tt.newton_max_iters,
                    false, gpu_tt.has_valid_solution_mirror, false,
                    stream, nl_sol, reason) ||
                !update_refresh_ref_m_gpu()) {
                return false;
            }
            gpu_tt.has_valid_solution_mirror = true;
            if (std::abs(tt.minus_terminal_potential_v - tt.plus_terminal_potential_v) <= 1.0e-30) {
                finalize_zero_bias_scalars_kernel<<<1, 1, 0, stream>>>(
                    tt.plus_terminal_potential_v, nullptr, tt.minus_terminal_potential_v,
                    nl_sol.lin_iters, nl_sol.robin_calls, tt.barrier.v_breakdown_v,
                    gpu_tt.d_bad_mag_flag, gpu_tt.d_stage_scalars);
            } else {
                finalize_nonlinear_stage_scalars_kernel<<<1, 1, 0, stream>>>(
                    gpu_tt.d_scalar_tmp, gpu_tt.d_term_curr_scalar, gpu_tt.d_wdphi_scalar,
                    gpu_tt.d_max_dphi_scalar, gpu_tt.total_area,
                    tt.minus_terminal_potential_v, tt.plus_terminal_potential_v,
                    nl_sol.newton_iters, nl_sol.lin_iters, nl_sol.robin_calls, nl_sol.converged,
                    tt.barrier.v_breakdown_v, tt.barrier.breakdown_policy,
                    gpu_tt.d_bad_mag_flag, gpu_tt.d_stage_scalars);
            }
            if (!cuda_ok(cudaPeekAtLastError(), "finalize_nonlinear_stage_scalars_kernel", reason)) {
                return false;
            }
        } else {
            increment_cache_hit_and_check_breakdown_kernel<<<1, 1, 0, stream>>>(
                tt.barrier.v_breakdown_v,
                tt.barrier.breakdown_policy,
                gpu_tt.d_bad_mag_flag,
                gpu_tt.d_stage_scalars);
            if (!cuda_ok(cudaPeekAtLastError(), "increment_cache_hit_and_check_breakdown_kernel", reason)) {
                return false;
            }
        }
    }

    // Publish dynamic VCMA BarrierVoltageView on GPU
    if (tt.vcma_bound && gpu_tt.vcma_count > 0u && gpu_tt.d_vcma_dphi != nullptr) {
        const int vc_cnt = static_cast<int>(gpu_tt.vcma_count);
        const int vc_blocks = std::max(1, (vc_cnt + kBlockSize - 1) / kBlockSize);
        publish_vcma_delta_phi_kernel<<<vc_blocks, kBlockSize, 0, stream>>>(
            vc_cnt, n_facets, gpu_tt.d_vcma_map, gpu_tt.d_facet_dphi, gpu_tt.d_vcma_dphi);
        if (!cuda_ok(cudaPeekAtLastError(), "publish_vcma_delta_phi_kernel", reason)) {
            return false;
        }
        ctx.interfacial_anisotropy.barrier_voltage_view.revision += 1u;
    }

    // Dynamic Pillar + Semi-infinite Lead + Field-line Oersted on GPU
    if (tt.oersted_enabled && gpu_tt.d_oersted_h_x != nullptr && gpu_tt.oersted_elem_count > 0) {
        const auto &gpu = ctx.gpu_state.device;
        const int el_blocks = std::max(1, (gpu_tt.oersted_elem_count + kBlockSize - 1) / kBlockSize);
        oersted_elem_center_jz_kernel<<<el_blocks, kBlockSize, 0, stream>>>(
            gpu_tt.oersted_elem_count,
            gpu_tt.d_elem_sigma, gpu_tt.d_elem_dof_offsets, gpu_tt.d_elem_dofs,
            gpu_tt.d_elem_center_dshape_xyz, gpu_tt.d_phi, gpu_tt.d_elem_center_jz);
        if (gpu_tt.oersted_vol_qpt_count > 0) {
            const int q_blocks = std::max(1, (gpu_tt.oersted_vol_qpt_count + kBlockSize - 1) / kBlockSize);
            oersted_vol_qpt_src_kernel<<<q_blocks, kBlockSize, 0, stream>>>(
                gpu_tt.oersted_vol_qpt_count,
                gpu_tt.d_elem_sigma, gpu_tt.d_elem_dof_offsets, gpu_tt.d_elem_dofs,
                gpu_tt.d_qpt_elem_idx, gpu_tt.d_qpt_w_det_j, gpu_tt.d_qpt_dshape_offsets,
                gpu_tt.d_qpt_dshape_xyz, gpu_tt.d_phi,
                gpu_tt.d_src_jw_x, gpu_tt.d_src_jw_y, gpu_tt.d_src_jw_z);
        }
        if (gpu_tt.oersted_gap_count > 0) {
            const int g_blocks = std::max(1, (gpu_tt.oersted_gap_count + kBlockSize - 1) / kBlockSize);
            oersted_gap_src_kernel<<<g_blocks, kBlockSize, 0, stream>>>(
                gpu_tt.oersted_gap_count, gpu_tt.oersted_vol_qpt_count,
                gpu_tt.d_gap_facet_idx, gpu_tt.d_gap_dx, gpu_tt.d_gap_dy, gpu_tt.d_gap_dz,
                gpu_tt.d_facet_current,
                gpu_tt.d_src_jw_x, gpu_tt.d_src_jw_y, gpu_tt.d_src_jw_z);
        }
        const int src_count = gpu_tt.oersted_vol_qpt_count + gpu_tt.oersted_gap_count;
        const bool use_leads =
            (tt.oersted_lead_closure == FULLMAG_MTJ_OERSTED_LEAD_CLOSURE_SEMI_INFINITE_Z) &&
            (gpu_tt.oersted_lead_qpt_count > 0);
        const double *d_fl_i_ptr =
            (tt.circuit_enabled && gpu_tt.circuit_gpu != nullptr)
                ? gpu_tt.circuit_gpu->device_stage_i_field_line_ptr()
                : nullptr;
        oersted_biot_savart_nodes_kernel<<<blocks_nodes, kBlockSize, 0, stream>>>(
            n_nodes,
            gpu.mesh_regions.magnetic_node_mask,
            gpu_tt.d_node_x, gpu_tt.d_node_y, gpu_tt.d_node_z,
            src_count,
            gpu_tt.d_src_pos_x, gpu_tt.d_src_pos_y, gpu_tt.d_src_pos_z,
            gpu_tt.d_src_jw_x, gpu_tt.d_src_jw_y, gpu_tt.d_src_jw_z,
            use_leads,
            gpu_tt.oersted_lead_qpt_count,
            gpu_tt.d_lead_pos_x, gpu_tt.d_lead_pos_y, gpu_tt.d_lead_pos_z,
            gpu_tt.d_lead_wq_area, gpu_tt.d_lead_elem_idx, gpu_tt.d_lead_is_top,
            gpu_tt.d_elem_center_jz,
            d_fl_i_ptr,
            gpu_tt.d_fl_h_basis_x, gpu_tt.d_fl_h_basis_y, gpu_tt.d_fl_h_basis_z,
            gpu_tt.d_oersted_h_x, gpu_tt.d_oersted_h_y, gpu_tt.d_oersted_h_z);
        if (!cuda_ok(cudaPeekAtLastError(), "GPU pillar Oersted kernels", reason)) {
            return false;
        }
    }

    if (is_configure_initial_eval && tt.interface_stt_enabled && gpu_tt.stt_gpu != nullptr) {
        if (!gpu_interface_stt_refresh_diagnostic(
                ctx, *gpu_tt.stt_gpu, m, gpu_tt.d_facet_dphi, stream, reason)) {
            return false;
        }
    }

    return true;
}

bool gpu_tunnel_transport_accumulate_oersted_heff(
    const Context &ctx,
    void *raw_stream,
    int n,
    std::string &reason)
{
    const auto &tt = ctx.tunnel_transport;
    if (!tt.enabled || !tt.oersted_enabled || n <= 0) {
        return true;
    }
    if (tt.gpu == nullptr || tt.gpu->d_oersted_h_x == nullptr) {
        reason = "GPU tunnel transport Oersted enabled without initialized device buffers";
        return false;
    }
    const auto &gpu = ctx.gpu_state.device;
    auto stream = static_cast<cudaStream_t>(raw_stream);
    const int blocks = std::max(1, (n + kBlockSize - 1) / kBlockSize);
    accumulate_heff_add_kernel<<<blocks, kBlockSize, 0, stream>>>(
        n,
        tt.gpu->d_oersted_h_x, tt.gpu->d_oersted_h_y, tt.gpu->d_oersted_h_z,
        gpu.fields.h_eff.x, gpu.fields.h_eff.y, gpu.fields.h_eff.z);
    return cuda_ok(cudaPeekAtLastError(), "accumulate tunnel Oersted into h_eff", reason);
}

bool gpu_tunnel_transport_check_step_abort(
    Context &ctx,
    void *raw_stream,
    std::string &reason)
{
    auto &tt = ctx.tunnel_transport;
    if (!tt.enabled || tt.gpu == nullptr) {
        return true;
    }
    auto &gpu_tt = *tt.gpu;
    auto stream = static_cast<cudaStream_t>(raw_stream);
    if (!cuda_ok(cudaMemcpyAsync(
                     gpu_tt.h_scalars_pinned,
                     gpu_tt.d_stage_scalars,
                     sizeof(GpuTunnelScalars),
                     cudaMemcpyDeviceToHost,
                     stream),
                 "copy tunnel abort status", reason) ||
        !cuda_ok(cudaStreamSynchronize(stream), "sync tunnel abort status", reason)) {
        return false;
    }
    record_device_control_scalar_to_host(
        ctx.transfer_audit.audit, static_cast<uint64_t>(sizeof(GpuTunnelScalars)));

    const auto &s = *gpu_tt.h_scalars_pinned;
    tt.current_a = s.current_a;
    tt.terminal_current_a = s.terminal_current_a;
    tt.mean_delta_phi_v = s.mean_delta_phi_v;
    tt.max_abs_delta_phi_v = s.max_abs_delta_phi_v;
    tt.resistance_ohm = s.resistance_ohm;
    tt.flux_balance_rel_error = s.flux_balance_rel_error;
    tt.breakdown_ratio = s.breakdown_ratio;
    tt.minus_terminal_potential_v = s.minus_terminal_potential_v;
    tt.plus_terminal_potential_v = s.plus_terminal_potential_v;
    tt.solve_count = s.solve_count;
    tt.cache_hit_count = s.cache_hit_count;
    tt.breakdown_warning_count = s.breakdown_warning_count;
    tt.has_valid_solution = s.has_valid_solution != 0u;
    tt.unit_potential_valid = s.unit_potential_valid != 0u;
    tt.breakdown_triggered = s.breakdown_triggered != 0u;
    tt.last_converged = s.last_converged != 0u;
    tt.last_newton_iterations = s.last_newton_iterations;
    tt.last_linear_iterations = s.last_linear_iterations;

    if ((s.abort_flag & kAbortBreakdownBit) != 0u) {
        reason = "mtj_barrier_breakdown_exceeded: max |DeltaPhi| (" +
                 std::to_string(s.max_abs_delta_phi_v) + " V) exceeds v_breakdown (" +
                 std::to_string(tt.barrier.v_breakdown_v) + " V)";
        return false;
    }
    if ((s.abort_flag & kAbortBadMagBit) != 0u) {
        reason = "node_m_xyz contains non-finite or zero-length vector on conducting node";
        return false;
    }
    if ((s.abort_flag & kAbortCircuitBit) != 0u) {
        reason = "FEM GPU MTJ external circuit linear solve did not converge";
        return false;
    }
    if ((s.abort_flag & kAbortSolverBit) != 0u) {
        reason = "FEM GPU MTJ tunnel Robin solver did not converge";
        return false;
    }
    return true;
}

bool gpu_tunnel_transport_commit_accepted_step(
    Context &ctx,
    double t_n,
    double dt,
    void *raw_stream,
    std::string &reason)
{
    auto &tt = ctx.tunnel_transport;
    if (!tt.enabled || !tt.circuit_enabled || tt.gpu == nullptr || tt.gpu->circuit_gpu == nullptr) {
        return true;
    }
    return tt.gpu->circuit_gpu->launch_commit_accepted_step(t_n, dt, raw_stream, reason);
}

bool gpu_tunnel_transport_copy_transaction_state(
    Context &ctx,
    bool restore,
    void *raw_stream,
    std::string &reason)
{
    auto &tt = ctx.tunnel_transport;
    if (!tt.enabled || tt.gpu == nullptr) {
        return true;
    }
    auto &gpu_tt = *tt.gpu;
    auto stream = static_cast<cudaStream_t>(raw_stream);

    auto copy_buf = [&](double *live, double *backup, size_t count, const char *label) -> bool {
        if (live == nullptr || backup == nullptr || count == 0u) {
            return true;
        }
        return cuda_ok(cudaMemcpyAsync(
                           restore ? live : backup,
                           restore ? backup : live,
                           count * sizeof(double),
                           cudaMemcpyDeviceToDevice,
                           stream),
                       label, reason);
    };

    if (!copy_buf(gpu_tt.d_phi, gpu_tt.d_phi_backup, gpu_tt.n_nodes, "tx d_phi") ||
        !copy_buf(gpu_tt.d_unit_phi, gpu_tt.d_unit_phi_backup, gpu_tt.n_nodes, "tx d_unit_phi") ||
        !copy_buf(gpu_tt.d_facet_current, gpu_tt.d_facet_current_backup, gpu_tt.n_facets, "tx d_facet_current") ||
        !copy_buf(gpu_tt.d_unit_facet_current, gpu_tt.d_unit_facet_current_backup, gpu_tt.n_facets, "tx d_unit_facet_current") ||
        !copy_buf(gpu_tt.d_facet_dphi, gpu_tt.d_facet_dphi_backup, gpu_tt.n_facets, "tx d_facet_dphi") ||
        !copy_buf(gpu_tt.d_unit_facet_dphi, gpu_tt.d_unit_facet_dphi_backup, gpu_tt.n_facets, "tx d_unit_facet_dphi") ||
        !copy_buf(gpu_tt.d_vcma_dphi, gpu_tt.d_vcma_dphi_backup, gpu_tt.vcma_count, "tx d_vcma_dphi") ||
        !copy_buf(gpu_tt.d_refresh_ref_m, gpu_tt.d_refresh_ref_m_backup,
                  static_cast<size_t>(gpu_tt.barrier_node_count) * 3u, "tx refresh_ref_m") ||
        !copy_buf(gpu_tt.d_oersted_h_x, gpu_tt.d_oersted_h_x_backup, gpu_tt.n_nodes, "tx oersted_x") ||
        !copy_buf(gpu_tt.d_oersted_h_y, gpu_tt.d_oersted_h_y_backup, gpu_tt.n_nodes, "tx oersted_y") ||
        !copy_buf(gpu_tt.d_oersted_h_z, gpu_tt.d_oersted_h_z_backup, gpu_tt.n_nodes, "tx oersted_z") ||
        !cuda_ok(cudaMemcpyAsync(
                     restore ? gpu_tt.d_unit_scalars : gpu_tt.d_unit_scalars_backup,
                     restore ? gpu_tt.d_unit_scalars_backup : gpu_tt.d_unit_scalars,
                     sizeof(GpuUnitScalars), cudaMemcpyDeviceToDevice, stream),
                 "tx unit_scalars", reason) ||
        !cuda_ok(cudaMemcpyAsync(
                     restore ? gpu_tt.d_stage_scalars : gpu_tt.d_stage_scalars_backup,
                     restore ? gpu_tt.d_stage_scalars_backup : gpu_tt.d_stage_scalars,
                     sizeof(GpuTunnelScalars), cudaMemcpyDeviceToDevice, stream),
                 "tx stage_scalars", reason)) {
        return false;
    }

    if (gpu_tt.circuit_gpu != nullptr) {
        if (!gpu_tt.circuit_gpu->copy_transaction_state(restore, raw_stream, reason)) {
            return false;
        }
    }

    if (restore) {
        gpu_tt.has_valid_solution_mirror = gpu_tt.has_valid_solution_backup;
        gpu_tt.unit_potential_valid_mirror = gpu_tt.unit_potential_valid_backup;
    } else {
        gpu_tt.has_valid_solution_backup = gpu_tt.has_valid_solution_mirror;
        gpu_tt.unit_potential_valid_backup = gpu_tt.unit_potential_valid_mirror;
    }
    return true;
}

bool gpu_tunnel_transport_sync_host_state(
    Context &ctx,
    std::string &error)
{
    auto &tt = ctx.tunnel_transport;
    if (!tt.enabled || tt.gpu == nullptr) {
        return true;
    }
    auto &gpu_tt = *tt.gpu;
    auto stream = static_cast<cudaStream_t>(ctx.gpu_state.cuda.compute_stream);
    GpuUnitScalars unit_s{};
    GpuTunnelScalars stage_s{};
    if (!cuda_ok(cudaStreamSynchronize(stream), "sync for tunnel host state", error) ||
        !cuda_ok(cudaMemcpy(&unit_s, gpu_tt.d_unit_scalars, sizeof(unit_s), cudaMemcpyDeviceToHost),
                 "copy unit scalars", error) ||
        !cuda_ok(cudaMemcpy(&stage_s, gpu_tt.d_stage_scalars, sizeof(stage_s), cudaMemcpyDeviceToHost),
                 "copy stage scalars", error)) {
        return false;
    }

    tt.unit_current_a = unit_s.current_a;
    tt.unit_terminal_current_a = unit_s.terminal_current_a;
    tt.unit_mean_delta_phi_v = unit_s.mean_delta_phi_v;
    tt.unit_max_abs_delta_phi_v = unit_s.max_abs_delta_phi_v;
    tt.unit_resistance_ohm = unit_s.resistance_ohm;
    tt.unit_flux_balance_rel_error = unit_s.flux_balance_rel_error;

    tt.current_a = stage_s.current_a;
    tt.terminal_current_a = stage_s.terminal_current_a;
    tt.mean_delta_phi_v = stage_s.mean_delta_phi_v;
    tt.max_abs_delta_phi_v = stage_s.max_abs_delta_phi_v;
    tt.resistance_ohm = stage_s.resistance_ohm;
    tt.flux_balance_rel_error = stage_s.flux_balance_rel_error;
    tt.breakdown_ratio = stage_s.breakdown_ratio;
    tt.minus_terminal_potential_v = stage_s.minus_terminal_potential_v;
    tt.plus_terminal_potential_v = stage_s.plus_terminal_potential_v;
    tt.solve_count = stage_s.solve_count;
    tt.cache_hit_count = stage_s.cache_hit_count;
    tt.breakdown_warning_count = stage_s.breakdown_warning_count;
    tt.has_valid_solution = stage_s.has_valid_solution != 0u;
    tt.unit_potential_valid = stage_s.unit_potential_valid != 0u;
    tt.breakdown_triggered = stage_s.breakdown_triggered != 0u;
    tt.last_converged = stage_s.last_converged != 0u;
    tt.last_newton_iterations = stage_s.last_newton_iterations;
    tt.last_linear_iterations = stage_s.last_linear_iterations;

    if (tt.interface_stt_enabled && gpu_tt.stt_gpu != nullptr) {
        if (!gpu_interface_stt_download_max_torque(
                *gpu_tt.stt_gpu, stream, tt.stt.max_torque_per_s, error)) {
            return false;
        }
    }
    return true;
}

bool gpu_tunnel_transport_copy_potential_to_host(
    Context &ctx,
    double *out_potential_v,
    uint64_t potential_len,
    double *out_delta_phi_per_facet,
    uint64_t facet_len,
    std::string &error)
{
    auto &tt = ctx.tunnel_transport;
    if (!tt.enabled || tt.gpu == nullptr) {
        error = "GPU tunnel_transport is not initialized";
        return false;
    }
    auto &gpu_tt = *tt.gpu;
    auto stream = static_cast<cudaStream_t>(ctx.gpu_state.cuda.compute_stream);
    if (!cuda_ok(cudaStreamSynchronize(stream), "sync for copy_potential", error)) {
        return false;
    }
    if (out_potential_v != nullptr) {
        if (potential_len != gpu_tt.n_nodes) {
            error = "fullmag_fem_mtj_copy_tunnel_potential_v1 potential_len mismatch";
            return false;
        }
        tt.potential_v.resize(gpu_tt.n_nodes);
        if (gpu_tt.n_nodes > 0u &&
            !cuda_ok(cudaMemcpy(tt.potential_v.data(), gpu_tt.d_phi,
                                static_cast<size_t>(gpu_tt.n_nodes) * sizeof(double),
                                cudaMemcpyDeviceToHost),
                     "download potential_v", error)) {
            return false;
        }
        if (!tt.potential_v.empty()) {
            std::memcpy(out_potential_v, tt.potential_v.data(),
                        tt.potential_v.size() * sizeof(double));
        }
    }
    if (out_delta_phi_per_facet != nullptr) {
        if (facet_len != gpu_tt.n_facets) {
            error = "fullmag_fem_mtj_copy_tunnel_potential_v1 facet_len mismatch";
            return false;
        }
        tt.delta_phi_per_facet.resize(gpu_tt.n_facets);
        if (gpu_tt.n_facets > 0u &&
            !cuda_ok(cudaMemcpy(tt.delta_phi_per_facet.data(), gpu_tt.d_facet_dphi,
                                static_cast<size_t>(gpu_tt.n_facets) * sizeof(double),
                                cudaMemcpyDeviceToHost),
                     "download delta_phi_per_facet", error)) {
            return false;
        }
        if (!tt.delta_phi_per_facet.empty()) {
            std::memcpy(out_delta_phi_per_facet, tt.delta_phi_per_facet.data(),
                        tt.delta_phi_per_facet.size() * sizeof(double));
        }
    }
    return true;
}

bool gpu_tunnel_transport_query_electrical_observables(
    const Context &ctx,
    fullmag_mtj_circuit_stage_state_v1 *out_stage_state,
    fullmag_mtj_electrical_observables_v1 *out_observables,
    double *out_r_p_ref_ohm,
    std::string &error)
{
    const auto &tt = ctx.tunnel_transport;
    if (!tt.enabled || tt.gpu == nullptr) {
        error = "GPU tunnel_transport is not initialized";
        return false;
    }
    auto &gpu_tt = *tt.gpu;
    auto stream = static_cast<cudaStream_t>(ctx.gpu_state.cuda.compute_stream);

    if (tt.circuit_enabled && gpu_tt.circuit_gpu != nullptr) {
        MtjCircuitStageStateData st{};
        MtjElectricalObservablesData obs{};
        if (!gpu_tt.circuit_gpu->sync_to_host_observables(
                stream,
                out_stage_state != nullptr ? &st : nullptr,
                out_observables != nullptr ? &obs : nullptr,
                out_r_p_ref_ohm,
                error)) {
            return false;
        }
        if (out_stage_state != nullptr) {
            out_stage_state->time_s = st.time_s;
            out_stage_state->v_c_pad_v = st.v_c_pad_v;
            out_stage_state->v_c_bias_tee_v = st.v_c_bias_tee_v;
            out_stage_state->i_l_bias_tee_a = st.i_l_bias_tee_a;
            out_stage_state->i_l_field_line_a = st.i_l_field_line_a;
            out_stage_state->v_mtj_v = st.v_mtj_v;
            out_stage_state->i_mtj_a = st.i_mtj_a;
            out_stage_state->i_field_line_a = st.i_field_line_a;
            out_stage_state->r_mtj_ohm = st.r_mtj_ohm;
            out_stage_state->g_mtj_s = st.g_mtj_s;
            out_stage_state->max_barrier_voltage_v = st.max_barrier_voltage_v;
            out_stage_state->lockin_v_dc_acc = st.lockin_v_dc_acc;
            out_stage_state->lockin_in_phase_acc = st.lockin_in_phase_acc;
            out_stage_state->lockin_quad_acc = st.lockin_quad_acc;
            out_stage_state->lockin_weight_s = st.lockin_weight_s;
        }
        if (out_observables != nullptr) {
            out_observables->time_s = obs.time_s;
            out_observables->mtj_resistance_ohm = obs.mtj_resistance_ohm;
            out_observables->mtj_conductance_s = obs.mtj_conductance_s;
            out_observables->mtj_voltage_v = obs.mtj_voltage_v;
            out_observables->mtj_current_a = obs.mtj_current_a;
            out_observables->mtj_tmr_ratio = obs.mtj_tmr_ratio;
            out_observables->mtj_joule_power_w = obs.mtj_joule_power_w;
            out_observables->mtj_breakdown_ratio = obs.mtj_breakdown_ratio;
            out_observables->spin_diode_rectified_voltage_v = obs.spin_diode_rectified_voltage_v;
            out_observables->spin_diode_in_phase_v = obs.spin_diode_in_phase_v;
            out_observables->spin_diode_quadrature_v = obs.spin_diode_quadrature_v;
            out_observables->spin_diode_sensitivity_v_per_w = obs.spin_diode_sensitivity_v_per_w;
        }
        return true;
    }

    GpuTunnelScalars s{};
    if (!cuda_ok(cudaStreamSynchronize(stream), "sync for observables", error) ||
        !cuda_ok(cudaMemcpy(&s, gpu_tt.d_stage_scalars, sizeof(s), cudaMemcpyDeviceToHost),
                 "download stage scalars", error)) {
        return false;
    }

    const double dv = s.minus_terminal_potential_v - s.plus_terminal_potential_v;
    const double r_p_ref = tt.r_p_ref_4t_ohm;
    const double r_mtj = (s.resistance_ohm > 0.0) ? s.resistance_ohm : r_p_ref;
    const double g_mtj = (r_mtj > 0.0) ? (1.0 / r_mtj) : 0.0;
    const double tmr = (r_p_ref > 0.0 && r_mtj > 0.0) ? ((r_mtj - r_p_ref) / r_p_ref) : 0.0;
    const double joule = dv * s.current_a;

    if (out_stage_state != nullptr) {
        out_stage_state->time_s = tt.last_stage_time_s;
        out_stage_state->v_c_pad_v = dv;
        out_stage_state->v_c_bias_tee_v = 0.0;
        out_stage_state->i_l_bias_tee_a = 0.0;
        out_stage_state->i_l_field_line_a = s.current_a;
        out_stage_state->v_mtj_v = dv;
        out_stage_state->i_mtj_a = s.current_a;
        out_stage_state->i_field_line_a = 0.0;
        out_stage_state->r_mtj_ohm = r_mtj;
        out_stage_state->g_mtj_s = g_mtj;
        out_stage_state->max_barrier_voltage_v = s.max_abs_delta_phi_v;
        out_stage_state->lockin_v_dc_acc = 0.0;
        out_stage_state->lockin_in_phase_acc = 0.0;
        out_stage_state->lockin_quad_acc = 0.0;
        out_stage_state->lockin_weight_s = 0.0;
    }
    if (out_observables != nullptr) {
        out_observables->time_s = tt.last_stage_time_s;
        out_observables->mtj_resistance_ohm = r_mtj;
        out_observables->mtj_conductance_s = g_mtj;
        out_observables->mtj_voltage_v = dv;
        out_observables->mtj_current_a = s.current_a;
        out_observables->mtj_tmr_ratio = tmr;
        out_observables->mtj_joule_power_w = joule;
        out_observables->mtj_breakdown_ratio = s.breakdown_ratio;
        out_observables->spin_diode_rectified_voltage_v = 0.0;
        out_observables->spin_diode_in_phase_v = 0.0;
        out_observables->spin_diode_quadrature_v = 0.0;
        out_observables->spin_diode_sensitivity_v_per_w = 0.0;
    }
    if (out_r_p_ref_ohm != nullptr) {
        *out_r_p_ref_ohm = r_p_ref;
    }
    return true;
}

const double *gpu_tunnel_transport_device_delta_phi_ptr(const Context &ctx) noexcept
{
    const auto &tt = ctx.tunnel_transport;
    return (tt.gpu != nullptr) ? tt.gpu->d_facet_dphi : nullptr;
}

const double *gpu_tunnel_transport_device_vcma_delta_phi_ptr(const Context &ctx) noexcept
{
    const auto &tt = ctx.tunnel_transport;
    return (tt.gpu != nullptr) ? tt.gpu->d_vcma_dphi : nullptr;
}

std::shared_ptr<GpuInterfaceSttState> gpu_tunnel_transport_interface_stt_state(
    const Context &ctx) noexcept
{
    const auto &tt = ctx.tunnel_transport;
    return (tt.gpu != nullptr) ? tt.gpu->stt_gpu : nullptr;
}

} // namespace fullmag::fem::transport

#else

namespace fullmag::fem::transport {

struct GpuTunnelTransportState {};

bool gpu_tunnel_transport_available() noexcept
{
    return false;
}

bool gpu_tunnel_transport_ready(const Context &) noexcept
{
    return false;
}

bool gpu_tunnel_transport_initialize(
    Context &,
    const TunnelBarrierGpuBuildInput &,
    std::string &error,
    int *error_code_out)
{
    error = "FEM GPU MTJ broken-H1 tunnel transport requires CUDA + cuDSS";
    if (error_code_out != nullptr) {
        *error_code_out = FULLMAG_FEM_ERR_UNAVAILABLE;
    }
    return false;
}

bool gpu_tunnel_transport_configure_circuit(
    Context &,
    const MtjCircuitBridgeConfig *,
    bool,
    uint32_t,
    const std::vector<double> &,
    std::string &error,
    int *error_code_out)
{
    error = "FEM GPU MTJ ExternalCircuit DAE requires CUDA + cuDSS";
    if (error_code_out != nullptr) {
        *error_code_out = FULLMAG_FEM_ERR_UNAVAILABLE;
    }
    return false;
}

void gpu_tunnel_transport_clear_circuit_and_oersted(Context &) noexcept {}

bool gpu_tunnel_transport_invalidate_solution(
    Context &,
    std::string &)
{
    return true;
}

bool gpu_tunnel_transport_evaluate_stage(
    Context &,
    const FemGpuComponentField &,
    void *,
    double,
    double,
    bool,
    std::string &reason)
{
    reason = "FEM GPU MTJ broken-H1 tunnel transport requires CUDA + cuDSS";
    return false;
}

bool gpu_tunnel_transport_accumulate_oersted_heff(
    const Context &,
    void *,
    int,
    std::string &reason)
{
    reason = "FEM GPU MTJ Oersted requires CUDA + cuDSS";
    return false;
}

bool gpu_tunnel_transport_check_step_abort(
    Context &,
    void *,
    std::string &reason)
{
    reason = "FEM GPU MTJ broken-H1 tunnel transport requires CUDA + cuDSS";
    return false;
}

bool gpu_tunnel_transport_commit_accepted_step(
    Context &,
    double,
    double,
    void *,
    std::string &reason)
{
    reason = "FEM GPU MTJ ExternalCircuit DAE requires CUDA + cuDSS";
    return false;
}

bool gpu_tunnel_transport_copy_transaction_state(
    Context &,
    bool,
    void *,
    std::string &reason)
{
    reason = "FEM GPU MTJ broken-H1 tunnel transport requires CUDA + cuDSS";
    return false;
}

bool gpu_tunnel_transport_sync_host_state(
    Context &,
    std::string &error)
{
    error = "FEM GPU MTJ broken-H1 tunnel transport requires CUDA + cuDSS";
    return false;
}

bool gpu_tunnel_transport_copy_potential_to_host(
    Context &,
    double *,
    uint64_t,
    double *,
    uint64_t,
    std::string &error)
{
    error = "FEM GPU MTJ broken-H1 tunnel transport requires CUDA + cuDSS";
    return false;
}

bool gpu_tunnel_transport_query_electrical_observables(
    const Context &,
    fullmag_mtj_circuit_stage_state_v1 *,
    fullmag_mtj_electrical_observables_v1 *,
    double *,
    std::string &error)
{
    error = "FEM GPU MTJ electrical observables query requires CUDA + cuDSS";
    return false;
}

const double *gpu_tunnel_transport_device_delta_phi_ptr(const Context &) noexcept
{
    return nullptr;
}

const double *gpu_tunnel_transport_device_vcma_delta_phi_ptr(const Context &) noexcept
{
    return nullptr;
}

std::shared_ptr<GpuInterfaceSttState> gpu_tunnel_transport_interface_stt_state(
    const Context &) noexcept
{
    return nullptr;
}

} // namespace fullmag::fem::transport

#endif
