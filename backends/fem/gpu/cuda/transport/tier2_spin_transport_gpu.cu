#include "gpu/cuda/transport/tier2_spin_transport_gpu.hpp"

#include "context.hpp"
#include "cpu/mfem/interactions/interlayer_exchange.hpp"
#include "gpu/cuda/state/gpu_state.hpp"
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
constexpr double kHbarJs = 1.054571817e-34;
constexpr double kElementaryChargeC = 1.602176634e-19;
constexpr uint64_t kBytesPerMiB = UINT64_C(1024) * UINT64_C(1024);
constexpr uint64_t kMinVramReserveBytes = UINT64_C(512) * kBytesPerMiB;

bool cuda_ok(cudaError_t rc, const char *op, std::string &error)
{
    if (rc == cudaSuccess) {
        return true;
    }
    error = std::string("CUDA error during ") + op + ": " + cudaGetErrorString(rc);
    return false;
}

bool cudss_ok(cudssStatus_t st, const char *op, std::string &error)
{
    if (st == CUDSS_STATUS_SUCCESS) {
        return true;
    }
    error = std::string("cuDSS error during ") + op + " (status=" + std::to_string(static_cast<int>(st)) + ")";
    return false;
}

template <typename T>
bool alloc_device(T *&ptr, size_t count, uint64_t &byte_acc, const char *label, std::string &error)
{
    ptr = nullptr;
    if (count == 0u) {
        return true;
    }
    const size_t bytes = count * sizeof(T);
    if (!cuda_ok(cudaMalloc(reinterpret_cast<void **>(&ptr), bytes), label, error)) {
        return false;
    }
    byte_acc += static_cast<uint64_t>(bytes);
    return true;
}

template <typename T>
bool upload_device(T *&ptr, const std::vector<T> &host, uint64_t &byte_acc, const char *label, cudaStream_t stream, std::string &error)
{
    if (!alloc_device(ptr, host.size(), byte_acc, label, error)) {
        return false;
    }
    if (!host.empty()) {
        if (!cuda_ok(cudaMemcpyAsync(ptr, host.data(), host.size() * sizeof(T), cudaMemcpyHostToDevice, stream), label, error)) {
            return false;
        }
    }
    return true;
}

template <typename T>
void free_dev(T *&ptr) noexcept
{
    if (ptr != nullptr) {
        cudaFree(ptr);
        ptr = nullptr;
    }
}

__device__ inline double d_levi_civita(int i, int j, int k)
{
    if (i == j || j == k || i == k) {
        return 0.0;
    }
    const int d = (j - i + 3) % 3;
    return (d == 1) ? 1.0 : -1.0;
}

__device__ inline void d_dunavant6_bary(int q, double &l0, double &l1, double &l2, double &wt)
{
    const double a1 = 0.8168475729804585;
    const double b1 = 0.5 * (1.0 - a1);
    const double w1 = 0.10995174365532187;
    const double a2 = 0.10810301816807023;
    const double b2 = 0.5 * (1.0 - a2);
    const double w2 = (1.0 / 3.0) - w1;
    switch (q) {
    case 0: l0 = a1; l1 = b1; l2 = b1; wt = w1; break;
    case 1: l0 = b1; l1 = a1; l2 = b1; wt = w1; break;
    case 2: l0 = b1; l1 = b1; l2 = a1; wt = w1; break;
    case 3: l0 = a2; l1 = b2; l2 = b2; wt = w2; break;
    case 4: l0 = b2; l1 = a2; l2 = b2; wt = w2; break;
    default: l0 = b2; l1 = b2; l2 = a2; wt = w2; break;
    }
}

__device__ inline size_t d_tier2_global_csr_slot(
    uint32_t nnz_nodal,
    const int *node_row_ptr,
    uint32_t row_comp,
    uint32_t node_i,
    uint32_t col_comp,
    uint32_t nodal_pair_p)
{
    const uint32_t r_begin = static_cast<uint32_t>(node_row_ptr[node_i]);
    const uint32_t r_deg = static_cast<uint32_t>(node_row_ptr[node_i + 1u]) - r_begin;
    const uint32_t k = nodal_pair_p - r_begin;
    return static_cast<size_t>(row_comp) * 4u * static_cast<size_t>(nnz_nodal) +
           4u * static_cast<size_t>(r_begin) +
           static_cast<size_t>(col_comp) * static_cast<size_t>(r_deg) +
           static_cast<size_t>(k);
}

struct DeviceMixingIfaceParams {
    double g_up = 0.0;
    double g_down = 0.0;
    double g_r = 0.0;
    double g_i = 0.0;
    double sml_g_n = 0.0;
    double sml_g_f = 0.0;
    double sml_g_lattice = 0.0;
    uint32_t has_sml = 0u;
    uint32_t is_torque_target_f = 0u;
};

__global__ void tier2_assemble_elements_kernel(
    uint32_t active_elem_count,
    const fullmag_fem_tier2_element_material_v1 *__restrict__ materials,
    const uint8_t *__restrict__ ndof_arr,
    const uint32_t *__restrict__ elem_nodes,
    const uint8_t *__restrict__ nq_arr,
    const double *__restrict__ w_det_j,
    const double *__restrict__ shape,
    const double *__restrict__ dshape_xyz,
    const uint32_t *__restrict__ ke_offsets,
    const uint32_t *__restrict__ elem_barrier_facet,
    const uint32_t *__restrict__ tun_m_tri,
    const uint32_t *__restrict__ tun_p_tri,
    uint32_t tunnel_spin_coupling_mode,
    double tunnel_g_p,
    double tunnel_g_ap,
    double tunnel_thickness,
    double tunnel_polarization_t,
    const double *__restrict__ mx,
    const double *__restrict__ my,
    const double *__restrict__ mz,
    double *__restrict__ elem_ke_out,
    uint32_t *__restrict__ bad_flag)
{
    const uint32_t e = blockIdx.x * blockDim.x + threadIdx.x;
    if (e >= active_elem_count) {
        return;
    }
    const fullmag_fem_tier2_element_material_v1 mat = materials[e];
    const uint32_t bar_f = elem_barrier_facet[e];

    double sigma_par = mat.sigma_parallel_spm;
    double sigma_perp = mat.sigma_perpendicular_spm;
    double sigma = mat.sigma_spm;
    double sigma_ahe = (mat.is_magnetic != 0u) ? mat.sigma_ahe_spm : 0.0;
    double sigma_s = mat.sigma_s_spm;
    double p_pol = (mat.is_magnetic != 0u) ? mat.polarization_p : 0.0;
    double theta_sh = mat.theta_sh;
    double c_sf = mat.sigma_s_spm * mat.inv_2_lambda_sf_sq;
    double c_j = (mat.is_magnetic != 0u) ? (mat.sigma_s_spm * mat.inv_2_lambda_j_sq) : 0.0;
    double c_phi = (mat.is_magnetic != 0u) ? (mat.sigma_s_spm * mat.inv_2_lambda_phi_sq) : 0.0;

    bool use_uniform_m = false;
    double umx = 0.0, umy = 0.0, umz = 1.0;

    if (bar_f != UINT32_MAX) {
        double mrx = 0.0, mry = 0.0, mrz = 0.0;
        double mfx = 0.0, mfy = 0.0, mfz = 0.0;
        for (uint32_t a = 0u; a < 3u; ++a) {
            const uint32_t rm = tun_m_tri[bar_f * 3u + a];
            const uint32_t fp = tun_p_tri[bar_f * 3u + a];
            mrx += mx[rm]; mry += my[rm]; mrz += mz[rm];
            mfx += mx[fp]; mfy += my[fp]; mfz += mz[fp];
        }
        const double nr = sqrt(mrx * mrx + mry * mry + mrz * mrz);
        const double nf = sqrt(mfx * mfx + mfy * mfy + mfz * mfz);
        if (!isfinite(nr) || nr <= 1.0e-12 || !isfinite(nf) || nf <= 1.0e-12) {
            atomicOr(bad_flag, 1u);
            return;
        }
        mrx /= nr; mry /= nr; mrz /= nr;
        mfx /= nf; mfy /= nf; mfz /= nf;
        double cos_th = mrx * mfx + mry * mfy + mrz * mfz;
        cos_th = fmax(-1.0, fmin(1.0, cos_th));
        const double g_eff = 0.5 * (tunnel_g_p + tunnel_g_ap) + 0.5 * (tunnel_g_p - tunnel_g_ap) * cos_th;
        const double sigma_eff = tunnel_thickness * g_eff;
        sigma_par = sigma_eff;
        sigma_perp = sigma_eff;
        sigma = sigma_eff;
        sigma_ahe = 0.0;
        theta_sh = 0.0;
        c_sf = 0.0;
        c_j = 0.0;
        c_phi = 0.0;
        use_uniform_m = true;
        if (tunnel_spin_coupling_mode == FULLMAG_FEM_TIER2_TUNNEL_SPIN_POLARIZED) {
            sigma_s = sigma_eff;
            p_pol = tunnel_polarization_t;
            umx = mrx; umy = mry; umz = mrz;
        } else {
            sigma_s = 1.0e-8 * sigma_eff;
            p_pol = 0.0;
        }
    }

    const uint8_t ndof = ndof_arr[e];
    const uint8_t nq = nq_arr[e];
    const uint32_t ke_off = ke_offsets[e];
    const size_t n_ke = static_cast<size_t>(ndof) * static_cast<size_t>(ndof) * 16u;
    for (size_t idx = 0u; idx < n_ke; ++idx) {
        elem_ke_out[ke_off + idx] = 0.0;
    }

    const bool need_q_mag = !use_uniform_m && (mat.is_magnetic != 0u);
    const size_t n_base = static_cast<size_t>(e) * 8u;
    const size_t w_base = static_cast<size_t>(e) * 8u;
    const size_t sh_base = static_cast<size_t>(e) * 64u;
    const size_t dsh_base = static_cast<size_t>(e) * 192u;

    for (uint8_t q = 0u; q < nq; ++q) {
        double mq[3]{umx, umy, umz};
        if (need_q_mag) {
            double rx = 0.0, ry = 0.0, rz = 0.0;
            for (uint8_t a = 0u; a < ndof; ++a) {
                const double s = shape[sh_base + static_cast<size_t>(q) * 8u + a];
                const uint32_t node = elem_nodes[n_base + a];
                rx += s * mx[node];
                ry += s * my[node];
                rz += s * mz[node];
            }
            const double mn = sqrt(rx * rx + ry * ry + rz * rz);
            if (!isfinite(mn) || mn <= 1.0e-12) {
                atomicOr(bad_flag, 1u);
                return;
            }
            mq[0] = rx / mn;
            mq[1] = ry / mn;
            mq[2] = rz / mn;
        }

        double coef[4][4][3][3]{};
        for (int i = 0; i < 3; ++i) {
            for (int j = 0; j < 3; ++j) {
                double c00 = sigma_perp * (i == j ? 1.0 : 0.0) +
                             (sigma_par - sigma_perp) * mq[i] * mq[j];
                for (int k = 0; k < 3; ++k) {
                    c00 += sigma_ahe * d_levi_civita(i, k, j) * mq[k];
                }
                coef[0][0][i][j] = c00;
            }
        }
        for (int s = 0; s < 3; ++s) {
            for (int i = 0; i < 3; ++i) {
                for (int j = 0; j < 3; ++j) {
                    const double e_ijs = d_levi_civita(i, j, s);
                    const double pm_d = p_pol * sigma * mq[s] * (i == j ? 1.0 : 0.0);
                    coef[0][1 + s][i][j] = 0.5 * (pm_d + theta_sh * sigma * e_ijs);
                    coef[1 + s][0][i][j] = pm_d + theta_sh * sigma * e_ijs;
                    coef[1 + s][1 + s][i][j] = 0.5 * sigma_s * (i == j ? 1.0 : 0.0);
                }
            }
        }
        double react[3][3]{};
        for (int r = 0; r < 3; ++r) {
            for (int c = 0; c < 3; ++c) {
                react[r][c] = (r == c ? (c_sf + c_phi) : 0.0) - c_phi * mq[r] * mq[c];
            }
        }
        react[0][1] += c_j * mq[2];
        react[0][2] -= c_j * mq[1];
        react[1][0] -= c_j * mq[2];
        react[1][2] += c_j * mq[0];
        react[2][0] += c_j * mq[1];
        react[2][1] -= c_j * mq[0];

        const double w = w_det_j[w_base + q];
        for (uint8_t a = 0u; a < ndof; ++a) {
            const double sh_a = shape[sh_base + static_cast<size_t>(q) * 8u + a];
            const double *da = &dshape_xyz[dsh_base + (static_cast<size_t>(q) * 8u + a) * 3u];
            for (uint8_t b = 0u; b < ndof; ++b) {
                const double sh_b = shape[sh_base + static_cast<size_t>(q) * 8u + b];
                const double *db = &dshape_xyz[dsh_base + (static_cast<size_t>(q) * 8u + b) * 3u];
                const size_t blk = ke_off + (static_cast<size_t>(a) * ndof + b) * 16u;
                for (int rc = 0; rc < 4; ++rc) {
                    for (int cc = 0; cc < 4; ++cc) {
                        double val = 0.0;
                        for (int i = 0; i < 3; ++i) {
                            for (int j = 0; j < 3; ++j) {
                                val += da[i] * coef[rc][cc][i][j] * db[j];
                            }
                        }
                        if (rc >= 1 && cc >= 1) {
                            val += sh_a * react[rc - 1][cc - 1] * sh_b;
                        }
                        elem_ke_out[blk + rc * 4 + cc] += w * val;
                    }
                }
            }
        }
    }
}

__global__ void tier2_assemble_mixing_facets_kernel(
    uint32_t total_mixing_facets,
    const uint32_t *__restrict__ facet_iface_idx,
    const DeviceMixingIfaceParams *__restrict__ iface_params,
    const uint32_t *__restrict__ m_tri,
    const uint32_t *__restrict__ p_tri,
    const double *__restrict__ facet_areas,
    const double *__restrict__ mx,
    const double *__restrict__ my,
    const double *__restrict__ mz,
    double *__restrict__ mix_mf_out,
    uint32_t *__restrict__ bad_flag)
{
    const uint32_t gf = blockIdx.x * blockDim.x + threadIdx.x;
    if (gf >= total_mixing_facets) {
        return;
    }
    const DeviceMixingIfaceParams ip = iface_params[facet_iface_idx[gf]];
    const double g_sum = ip.g_up + ip.g_down;
    const double g_diff = ip.g_up - ip.g_down;
    const bool has_sml = ip.has_sml != 0u;
    const double g_tot = has_sml ? (ip.sml_g_n + ip.sml_g_f + ip.sml_g_lattice) : 1.0;
    const double s_nn = has_sml ? (ip.sml_g_n * (ip.sml_g_f + ip.sml_g_lattice) / g_tot) : 0.0;
    const double s_nf = has_sml ? (-ip.sml_g_n * ip.sml_g_f / g_tot) : 0.0;
    const double s_ff = has_sml ? (ip.sml_g_f * (ip.sml_g_n + ip.sml_g_lattice) / g_tot) : 0.0;

    const uint32_t pnodes[3]{p_tri[gf * 3u + 0u], p_tri[gf * 3u + 1u], p_tri[gf * 3u + 2u]};
    const double area = facet_areas[gf];
    const size_t base = static_cast<size_t>(gf) * 36u * 16u;
    for (size_t i = 0u; i < 36u * 16u; ++i) {
        mix_mf_out[base + i] = 0.0;
    }

    for (int q = 0; q < 6; ++q) {
        double l0 = 0.0, l1 = 0.0, l2 = 0.0, wt = 0.0;
        d_dunavant6_bary(q, l0, l1, l2, wt);
        const double lam[3]{l0, l1, l2};
        const double wq = wt * area;

        double mrx = 0.0, mry = 0.0, mrz = 0.0;
        for (int a = 0; a < 3; ++a) {
            mrx += lam[a] * mx[pnodes[a]];
            mry += lam[a] * my[pnodes[a]];
            mrz += lam[a] * mz[pnodes[a]];
        }
        const double mn = sqrt(mrx * mrx + mry * mry + mrz * mrz);
        if (!isfinite(mn) || mn <= 1.0e-12) {
            atomicOr(bad_flag, 1u);
            return;
        }
        const double mq[3]{mrx / mn, mry / mn, mrz / mn};

        double b8[8][8]{};
        b8[0][0] = g_sum;
        b8[0][4] = -g_sum;
        b8[4][0] = -g_sum;
        b8[4][4] = g_sum;
        for (int a = 0; a < 3; ++a) {
            b8[0][1 + a] = 0.5 * g_diff * mq[a];
            b8[0][5 + a] = -0.5 * g_diff * mq[a];
            b8[4][1 + a] = -0.5 * g_diff * mq[a];
            b8[4][5 + a] = 0.5 * g_diff * mq[a];

            b8[1 + a][0] = g_diff * mq[a];
            b8[1 + a][4] = -g_diff * mq[a];
            b8[5 + a][0] = -g_diff * mq[a];
            b8[5 + a][4] = g_diff * mq[a];

            for (int b = 0; b < 3; ++b) {
                const double d_ab = (a == b) ? 1.0 : 0.0;
                const double p_par = 0.5 * g_sum * mq[a] * mq[b];
                const double p_perp_sym = ip.g_r * (d_ab - mq[a] * mq[b]);
                double p_perp_skew = 0.0;
                for (int c = 0; c < 3; ++c) {
                    p_perp_skew += ip.g_i * d_levi_civita(a, b, c) * mq[c];
                }
                const double q_abs_ab = p_perp_sym + p_perp_skew;
                b8[1 + a][1 + b] = p_par + q_abs_ab + s_nn * d_ab;
                b8[1 + a][5 + b] = -p_par - q_abs_ab + s_nf * d_ab;
                b8[5 + a][1 + b] = -p_par + s_nf * d_ab;
                b8[5 + a][5 + b] = p_par + s_ff * d_ab;
            }
        }

        for (int la = 0; la < 6; ++la) {
            const int sa = (la < 3) ? 0 : 1;
            const double na = lam[la % 3];
            for (int lb = 0; lb < 6; ++lb) {
                const int sb = (lb < 3) ? 0 : 1;
                const double nb = lam[lb % 3];
                const double w_ab = wq * na * nb;
                const size_t blk = base + (static_cast<size_t>(la) * 6u + lb) * 16u;
                for (int rc = 0; rc < 4; ++rc) {
                    for (int cc = 0; cc < 4; ++cc) {
                        mix_mf_out[blk + rc * 4 + cc] += w_ab * b8[sa * 4 + rc][sb * 4 + cc];
                    }
                }
            }
        }
    }
}

__global__ void tier2_assemble_tunnel_2a_facets_kernel(
    uint32_t total_tunnel_facets,
    const uint32_t *__restrict__ m_tri,
    const uint32_t *__restrict__ p_tri,
    const double *__restrict__ facet_areas,
    uint32_t tunnel_spin_coupling_mode,
    double tunnel_g_p,
    double tunnel_g_ap,
    double tunnel_polarization_t,
    const double *__restrict__ mx,
    const double *__restrict__ my,
    const double *__restrict__ mz,
    double *__restrict__ tun_mf_out,
    uint32_t *__restrict__ bad_flag)
{
    const uint32_t tf = blockIdx.x * blockDim.x + threadIdx.x;
    if (tf >= total_tunnel_facets) {
        return;
    }
    const uint32_t mnodes[3]{m_tri[tf * 3u + 0u], m_tri[tf * 3u + 1u], m_tri[tf * 3u + 2u]};
    const uint32_t pnodes[3]{p_tri[tf * 3u + 0u], p_tri[tf * 3u + 1u], p_tri[tf * 3u + 2u]};
    const double area = facet_areas[tf];
    const size_t base = static_cast<size_t>(tf) * 36u * 16u;
    for (size_t i = 0u; i < 36u * 16u; ++i) {
        tun_mf_out[base + i] = 0.0;
    }

    for (int q = 0; q < 6; ++q) {
        double l0 = 0.0, l1 = 0.0, l2 = 0.0, wt = 0.0;
        d_dunavant6_bary(q, l0, l1, l2, wt);
        const double lam[3]{l0, l1, l2};
        const double wq = wt * area;

        double mrx = 0.0, mry = 0.0, mrz = 0.0;
        double mfx = 0.0, mfy = 0.0, mfz = 0.0;
        for (int a = 0; a < 3; ++a) {
            mrx += lam[a] * mx[mnodes[a]];
            mry += lam[a] * my[mnodes[a]];
            mrz += lam[a] * mz[mnodes[a]];
            mfx += lam[a] * mx[pnodes[a]];
            mfy += lam[a] * my[pnodes[a]];
            mfz += lam[a] * mz[pnodes[a]];
        }
        const double nr = sqrt(mrx * mrx + mry * mry + mrz * mrz);
        const double nf = sqrt(mfx * mfx + mfy * mfy + mfz * mfz);
        if (!isfinite(nr) || nr <= 1.0e-12 || !isfinite(nf) || nf <= 1.0e-12) {
            atomicOr(bad_flag, 1u);
            return;
        }
        const double m_rl[3]{mrx / nr, mry / nr, mrz / nr};
        const double m_fl[3]{mfx / nf, mfy / nf, mfz / nf};
        const double cos_th = fmax(-1.0, fmin(1.0, m_rl[0] * m_fl[0] + m_rl[1] * m_fl[1] + m_rl[2] * m_fl[2]));
        const double g_eff = 0.5 * (tunnel_g_p + tunnel_g_ap) + 0.5 * (tunnel_g_p - tunnel_g_ap) * cos_th;

        double b8[8][8]{};
        b8[0][0] = g_eff;
        b8[0][4] = -g_eff;
        b8[4][0] = -g_eff;
        b8[4][4] = g_eff;
        if (tunnel_spin_coupling_mode == FULLMAG_FEM_TIER2_TUNNEL_SPIN_POLARIZED) {
            for (int a = 0; a < 3; ++a) {
                b8[0][1 + a] = 0.5 * tunnel_polarization_t * g_eff * m_rl[a];
                b8[0][5 + a] = -0.5 * tunnel_polarization_t * g_eff * m_rl[a];
                b8[4][1 + a] = -0.5 * tunnel_polarization_t * g_eff * m_rl[a];
                b8[4][5 + a] = 0.5 * tunnel_polarization_t * g_eff * m_rl[a];

                b8[1 + a][0] = tunnel_polarization_t * g_eff * m_rl[a];
                b8[1 + a][4] = -tunnel_polarization_t * g_eff * m_rl[a];
                b8[5 + a][0] = -tunnel_polarization_t * g_eff * m_rl[a];
                b8[5 + a][4] = tunnel_polarization_t * g_eff * m_rl[a];

                b8[1 + a][1 + a] = 0.5 * g_eff;
                b8[1 + a][5 + a] = -0.5 * g_eff;
                b8[5 + a][1 + a] = -0.5 * g_eff;
                b8[5 + a][5 + a] = 0.5 * g_eff;
            }
        }

        for (int la = 0; la < 6; ++la) {
            const int sa = (la < 3) ? 0 : 1;
            const double na = lam[la % 3];
            for (int lb = 0; lb < 6; ++lb) {
                const int sb = (lb < 3) ? 0 : 1;
                const double nb = lam[lb % 3];
                const double w_ab = wq * na * nb;
                const size_t blk = base + (static_cast<size_t>(la) * 6u + lb) * 16u;
                for (int rc = 0; rc < 4; ++rc) {
                    for (int cc = 0; cc < 4; ++cc) {
                        tun_mf_out[blk + rc * 4 + cc] += w_ab * b8[sa * 4 + rc][sb * 4 + cc];
                    }
                }
            }
        }
    }
}

__global__ void tier2_csr_gather_kernel(
    uint32_t nnz_nodal,
    const int *__restrict__ node_row_ptr,
    const uint32_t *__restrict__ pair_row_node,
    const uint32_t *__restrict__ pair_elem_offsets,
    const Tier2CsrGatherRef *__restrict__ pair_elem_refs,
    const uint8_t *__restrict__ elem_ndof,
    const uint32_t *__restrict__ elem_ke_offsets,
    const double *__restrict__ elem_ke,
    const uint32_t *__restrict__ pair_mix_offsets,
    const Tier2CsrGatherRef *__restrict__ pair_mix_refs,
    const double *__restrict__ mix_mf,
    const uint32_t *__restrict__ pair_tun_offsets,
    const Tier2CsrGatherRef *__restrict__ pair_tun_refs,
    const double *__restrict__ tun_mf,
    double *__restrict__ csr_vals,
    double *__restrict__ charge_csr_unelim)
{
    const uint32_t p = blockIdx.x * blockDim.x + threadIdx.x;
    if (p >= nnz_nodal) {
        return;
    }
    double acc[16]{};

    const uint32_t eb = pair_elem_offsets[p];
    const uint32_t ee = pair_elem_offsets[p + 1u];
    for (uint32_t k = eb; k < ee; ++k) {
        const Tier2CsrGatherRef ref = pair_elem_refs[k];
        const uint8_t ndof = elem_ndof[ref.obj_idx];
        const size_t blk = elem_ke_offsets[ref.obj_idx] +
                           (static_cast<size_t>(ref.local_row) * ndof + ref.local_col) * 16u;
        for (int idx = 0; idx < 16; ++idx) {
            acc[idx] += elem_ke[blk + idx];
        }
    }

    const uint32_t mb = pair_mix_offsets[p];
    const uint32_t me = pair_mix_offsets[p + 1u];
    for (uint32_t k = mb; k < me; ++k) {
        const Tier2CsrGatherRef ref = pair_mix_refs[k];
        const size_t blk = static_cast<size_t>(ref.obj_idx) * 36u * 16u +
                           (static_cast<size_t>(ref.local_row) * 6u + ref.local_col) * 16u;
        for (int idx = 0; idx < 16; ++idx) {
            acc[idx] += mix_mf[blk + idx];
        }
    }

    const uint32_t tb = pair_tun_offsets[p];
    const uint32_t te = pair_tun_offsets[p + 1u];
    for (uint32_t k = tb; k < te; ++k) {
        const Tier2CsrGatherRef ref = pair_tun_refs[k];
        const size_t blk = static_cast<size_t>(ref.obj_idx) * 36u * 16u +
                           (static_cast<size_t>(ref.local_row) * 6u + ref.local_col) * 16u;
        for (int idx = 0; idx < 16; ++idx) {
            acc[idx] += tun_mf[blk + idx];
        }
    }

    const uint32_t node_i = pair_row_node[p];
    const uint32_t r_begin = static_cast<uint32_t>(node_row_ptr[node_i]);
    const uint32_t r_deg = static_cast<uint32_t>(node_row_ptr[node_i + 1u]) - r_begin;
    const uint32_t k_in_row = p - r_begin;
    for (uint32_t rc = 0u; rc < 4u; ++rc) {
        for (uint32_t cc = 0u; cc < 4u; ++cc) {
            const size_t slot =
                static_cast<size_t>(rc) * 4u * static_cast<size_t>(nnz_nodal) +
                4u * static_cast<size_t>(r_begin) +
                static_cast<size_t>(cc) * static_cast<size_t>(r_deg) +
                static_cast<size_t>(k_in_row);
            const double v = acc[rc * 4u + cc];
            csr_vals[slot] = v;
            if (rc == 0u) {
                charge_csr_unelim[slot] = v;
            }
        }
    }
}

__global__ void tier2_diag_reduce_stage1_kernel(
    uint32_t n_nodes,
    uint32_t nnz_nodal,
    const int *__restrict__ node_row_ptr,
    const uint32_t *__restrict__ node_diag_p,
    const uint8_t *__restrict__ dirichlet_mask,
    const double *__restrict__ csr_vals,
    double *__restrict__ block_sums,
    uint32_t *__restrict__ block_counts)
{
    typedef cub::BlockReduce<double, kBlockSize> SumReduce;
    typedef cub::BlockReduce<uint32_t, kBlockSize> CntReduce;
    __shared__ union {
        typename SumReduce::TempStorage s;
        typename CntReduce::TempStorage c;
    } temp;

    const uint32_t n_u = 4u * n_nodes;
    const uint32_t tid = blockIdx.x * blockDim.x + threadIdx.x;
    double val = 0.0;
    uint32_t cnt = 0u;
    if (tid < n_u && dirichlet_mask[tid] == 0u) {
        const uint32_t rc = tid / n_nodes;
        const uint32_t i = tid % n_nodes;
        const size_t slot = d_tier2_global_csr_slot(
            nnz_nodal, node_row_ptr, rc, i, rc, node_diag_p[i]);
        const double d = csr_vals[slot];
        if (isfinite(d) && d > 0.0) {
            val = d;
            cnt = 1u;
        }
    }
    const double bsum = SumReduce(temp.s).Sum(val);
    __syncthreads();
    const uint32_t bcnt = CntReduce(temp.c).Sum(cnt);
    if (threadIdx.x == 0) {
        block_sums[blockIdx.x] = bsum;
        block_counts[blockIdx.x] = bcnt;
    }
}

__global__ void tier2_diag_reduce_stage2_kernel(
    int num_blocks,
    const double *__restrict__ block_sums,
    const uint32_t *__restrict__ block_counts,
    double *__restrict__ out_diag_scale)
{
    if (blockIdx.x != 0 || threadIdx.x != 0) {
        return;
    }
    double sum = 0.0;
    uint32_t cnt = 0u;
    for (int i = 0; i < num_blocks; ++i) {
        sum += block_sums[i];
        cnt += block_counts[i];
    }
    double scale = (cnt > 0u && isfinite(sum) && sum > 0.0) ? (sum / static_cast<double>(cnt)) : 1.0;
    if (!isfinite(scale) || !(scale > 0.0)) {
        scale = 1.0;
    }
    *out_diag_scale = scale;
}

__global__ void tier2_apply_dirichlet_kernel(
    uint32_t n_nodes,
    const uint8_t *__restrict__ active_node,
    const uint8_t *__restrict__ dirichlet_mask,
    const double *__restrict__ dirichlet_values,
    const int *__restrict__ global_row_ptr,
    const int *__restrict__ global_col_idx,
    const double *__restrict__ d_diag_scale,
    double *__restrict__ csr_vals,
    double *__restrict__ rhs)
{
    const uint32_t n_u = 4u * n_nodes;
    const uint32_t dof_r = blockIdx.x * blockDim.x + threadIdx.x;
    if (dof_r >= n_u) {
        return;
    }
    if (dirichlet_mask[dof_r] == 0u) {
        rhs[dof_r] = 0.0;
        return;
    }
    const uint32_t i = dof_r % n_nodes;
    const double scale_val = (active_node[i] != 0u) ? (*d_diag_scale) : 1.0;
    const int r_start = global_row_ptr[dof_r];
    const int r_end = global_row_ptr[dof_r + 1u];
    for (int idx = r_start; idx < r_end; ++idx) {
        csr_vals[idx] = (global_col_idx[idx] == static_cast<int>(dof_r)) ? scale_val : 0.0;
    }
    rhs[dof_r] = scale_val * dirichlet_values[dof_r];
}

__global__ void tier2_eval_elem_torque_kernel(
    uint32_t active_elem_count,
    uint32_t n_nodes,
    const fullmag_fem_tier2_element_material_v1 *__restrict__ materials,
    const uint8_t *__restrict__ ndof_arr,
    const uint32_t *__restrict__ elem_nodes,
    const uint8_t *__restrict__ nq_arr,
    const double *__restrict__ w_det_j,
    const double *__restrict__ shape,
    const uint32_t *__restrict__ elem_barrier_facet,
    const double *__restrict__ mx,
    const double *__restrict__ my,
    const double *__restrict__ mz,
    const double *__restrict__ sol_4n,
    double prefactor,
    double *__restrict__ elem_torque_out)
{
    const uint32_t e = blockIdx.x * blockDim.x + threadIdx.x;
    if (e >= active_elem_count) {
        return;
    }
    const size_t t_base = static_cast<size_t>(e) * 24u;
    for (size_t k = 0u; k < 24u; ++k) {
        elem_torque_out[t_base + k] = 0.0;
    }
    const auto mat = materials[e];
    if (mat.is_torque_target == 0u || mat.is_magnetic == 0u || elem_barrier_facet[e] != UINT32_MAX) {
        return;
    }
    const double c_j = mat.sigma_s_spm * mat.inv_2_lambda_j_sq;
    const double c_phi = mat.sigma_s_spm * mat.inv_2_lambda_phi_sq;
    if (c_j == 0.0 && c_phi == 0.0) {
        return;
    }
    const uint8_t ndof = ndof_arr[e];
    const uint8_t nq = nq_arr[e];
    const size_t n_base = static_cast<size_t>(e) * 8u;
    const size_t sh_base = static_cast<size_t>(e) * 64u;
    for (uint8_t q = 0u; q < nq; ++q) {
        const double w = w_det_j[static_cast<size_t>(e) * 8u + q];
        double mqx = 0.0, mqy = 0.0, mqz = 0.0;
        double mux = 0.0, muy = 0.0, muz = 0.0;
        for (uint8_t a = 0u; a < ndof; ++a) {
            const double sh = shape[sh_base + static_cast<size_t>(q) * 8u + a];
            const uint32_t node = elem_nodes[n_base + a];
            mqx += sh * mx[node]; mqy += sh * my[node]; mqz += sh * mz[node];
            mux += sh * sol_4n[static_cast<size_t>(n_nodes) + node];
            muy += sh * sol_4n[2u * static_cast<size_t>(n_nodes) + node];
            muz += sh * sol_4n[3u * static_cast<size_t>(n_nodes) + node];
        }
        const double mn = sqrt(mqx * mqx + mqy * mqy + mqz * mqz);
        mqx /= mn; mqy /= mn; mqz /= mn;
        const double ux = muy * mqz - muz * mqy;
        const double uy = muz * mqx - mux * mqz;
        const double uz = mux * mqy - muy * mqx;
        const double mxux = mqy * uz - mqz * uy;
        const double mxuy = mqz * ux - mqx * uz;
        const double mxuz = mqx * uy - mqy * ux;
        const double sx = c_j * ux + c_phi * mxux;
        const double sy = c_j * uy + c_phi * mxuy;
        const double sz = c_j * uz + c_phi * mxuz;
        for (uint8_t a = 0u; a < ndof; ++a) {
            const double w_sh = prefactor * w * shape[sh_base + static_cast<size_t>(q) * 8u + a];
            elem_torque_out[t_base + a * 3u + 0u] += w_sh * sx;
            elem_torque_out[t_base + a * 3u + 1u] += w_sh * sy;
            elem_torque_out[t_base + a * 3u + 2u] += w_sh * sz;
        }
    }
}

__global__ void tier2_eval_mix_torque_kernel(
    uint32_t total_mixing_facets,
    uint32_t n_nodes,
    const uint32_t *__restrict__ facet_iface_idx,
    const DeviceMixingIfaceParams *__restrict__ iface_params,
    const uint32_t *__restrict__ m_tri,
    const uint32_t *__restrict__ p_tri,
    const double *__restrict__ facet_areas,
    const double *__restrict__ mx,
    const double *__restrict__ my,
    const double *__restrict__ mz,
    const double *__restrict__ sol_4n,
    double prefactor,
    double *__restrict__ mix_torque_out)
{
    const uint32_t gf = blockIdx.x * blockDim.x + threadIdx.x;
    if (gf >= total_mixing_facets) {
        return;
    }
    const size_t t_base = static_cast<size_t>(gf) * 9u;
    for (size_t k = 0u; k < 9u; ++k) {
        mix_torque_out[t_base + k] = 0.0;
    }
    const DeviceMixingIfaceParams ip = iface_params[facet_iface_idx[gf]];
    if (ip.is_torque_target_f == 0u || (ip.g_r == 0.0 && ip.g_i == 0.0)) {
        return;
    }
    const uint32_t mnodes[3]{m_tri[gf * 3u + 0u], m_tri[gf * 3u + 1u], m_tri[gf * 3u + 2u]};
    const uint32_t pnodes[3]{p_tri[gf * 3u + 0u], p_tri[gf * 3u + 1u], p_tri[gf * 3u + 2u]};
    const double area = facet_areas[gf];

    for (int q = 0; q < 6; ++q) {
        double l0 = 0.0, l1 = 0.0, l2 = 0.0, wt = 0.0;
        d_dunavant6_bary(q, l0, l1, l2, wt);
        const double lam[3]{l0, l1, l2};
        const double wq = wt * area;

        double mrx = 0.0, mry = 0.0, mrz = 0.0;
        double dmx = 0.0, dmy = 0.0, dmz = 0.0;
        for (int a = 0; a < 3; ++a) {
            const uint32_t un = mnodes[a];
            const uint32_t vp = pnodes[a];
            mrx += lam[a] * mx[vp]; mry += lam[a] * my[vp]; mrz += lam[a] * mz[vp];
            dmx += lam[a] * (sol_4n[static_cast<size_t>(n_nodes) + un] - sol_4n[static_cast<size_t>(n_nodes) + vp]);
            dmy += lam[a] * (sol_4n[2u * static_cast<size_t>(n_nodes) + un] - sol_4n[2u * static_cast<size_t>(n_nodes) + vp]);
            dmz += lam[a] * (sol_4n[3u * static_cast<size_t>(n_nodes) + un] - sol_4n[3u * static_cast<size_t>(n_nodes) + vp]);
        }
        const double mn = sqrt(mrx * mrx + mry * mry + mrz * mrz);
        mrx /= mn; mry /= mn; mrz /= mn;
        const double ux = dmy * mrz - dmz * mry;
        const double uy = dmz * mrx - dmx * mrz;
        const double uz = dmx * mry - dmy * mrx;
        const double mxux = mry * uz - mrz * uy;
        const double mxuy = mrz * ux - mrx * uz;
        const double mxuz = mrx * uy - mry * ux;
        const double ax = ip.g_r * mxux + ip.g_i * ux;
        const double ay = ip.g_r * mxuy + ip.g_i * uy;
        const double az = ip.g_r * mxuz + ip.g_i * uz;
        for (int a = 0; a < 3; ++a) {
            const double wl = prefactor * wq * lam[a];
            mix_torque_out[t_base + a * 3u + 0u] += wl * ax;
            mix_torque_out[t_base + a * 3u + 1u] += wl * ay;
            mix_torque_out[t_base + a * 3u + 2u] += wl * az;
        }
    }
}

__global__ void tier2_gather_node_torque_kernel(
    uint32_t n_nodes,
    const uint32_t *__restrict__ node_elem_offsets,
    const uint32_t *__restrict__ node_elem_ids,
    const uint8_t *__restrict__ node_elem_local_a,
    const double *__restrict__ elem_torque,
    const uint32_t *__restrict__ node_mix_offsets,
    const uint32_t *__restrict__ node_mix_ids,
    const uint8_t *__restrict__ node_mix_local_a,
    const double *__restrict__ mix_torque,
    const double *__restrict__ wi_arr,
    const double *__restrict__ mx,
    const double *__restrict__ my,
    const double *__restrict__ mz,
    double *__restrict__ torque_g_xyz_out)
{
    const uint32_t i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= n_nodes) {
        return;
    }
    const double wi = wi_arr[i];
    const size_t b = static_cast<size_t>(i) * 3u;
    if (!(wi > 0.0)) {
        torque_g_xyz_out[b + 0u] = 0.0;
        torque_g_xyz_out[b + 1u] = 0.0;
        torque_g_xyz_out[b + 2u] = 0.0;
        return;
    }

    double tx = 0.0, ty = 0.0, tz = 0.0;
    const uint32_t eb = node_elem_offsets[i];
    const uint32_t ee = node_elem_offsets[i + 1u];
    for (uint32_t k = eb; k < ee; ++k) {
        const size_t idx = static_cast<size_t>(node_elem_ids[k]) * 24u +
                           static_cast<size_t>(node_elem_local_a[k]) * 3u;
        tx += elem_torque[idx + 0u];
        ty += elem_torque[idx + 1u];
        tz += elem_torque[idx + 2u];
    }
    const uint32_t mb = node_mix_offsets[i];
    const uint32_t me = node_mix_offsets[i + 1u];
    for (uint32_t k = mb; k < me; ++k) {
        const size_t idx = static_cast<size_t>(node_mix_ids[k]) * 9u +
                           static_cast<size_t>(node_mix_local_a[k]) * 3u;
        tx += mix_torque[idx + 0u];
        ty += mix_torque[idx + 1u];
        tz += mix_torque[idx + 2u];
    }

    const double inv_wi = 1.0 / wi;
    tx *= inv_wi;
    ty *= inv_wi;
    tz *= inv_wi;

    const double rx = mx[i], ry = my[i], rz = mz[i];
    const double mn = sqrt(rx * rx + ry * ry + rz * rz);
    if (mn > 1.0e-12) {
        const double mhx = rx / mn, mhy = ry / mn, mhz = rz / mn;
        const double td = tx * mhx + ty * mhy + tz * mhz;
        tx -= td * mhx;
        ty -= td * mhy;
        tz -= td * mhz;
    }
    torque_g_xyz_out[b + 0u] = tx;
    torque_g_xyz_out[b + 1u] = ty;
    torque_g_xyz_out[b + 2u] = tz;
}

__global__ void tier2_add_direct_torque_rhs_kernel(
    int n,
    const double *__restrict__ mx,
    const double *__restrict__ my,
    const double *__restrict__ mz,
    const double *__restrict__ torque_g_xyz,
    const double *__restrict__ alpha_field,
    double uniform_alpha,
    const uint8_t *__restrict__ magnetic_node_mask,
    double *__restrict__ rhs_x,
    double *__restrict__ rhs_y,
    double *__restrict__ rhs_z)
{
    const int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= n) {
        return;
    }
    if (magnetic_node_mask != nullptr && magnetic_node_mask[i] == 0u) {
        return;
    }
    const size_t b = static_cast<size_t>(i) * 3u;
    const double tgx = torque_g_xyz[b + 0u];
    const double tgy = torque_g_xyz[b + 1u];
    const double tgz = torque_g_xyz[b + 2u];
    if (tgx == 0.0 && tgy == 0.0 && tgz == 0.0) {
        return;
    }
    const double rx = mx[i], ry = my[i], rz = mz[i];
    const double mn = sqrt(rx * rx + ry * ry + rz * rz);
    if (!(mn > 1.0e-15)) {
        return;
    }
    const double mhx = rx / mn, mhy = ry / mn, mhz = rz / mn;
    const double alpha = (alpha_field != nullptr) ? alpha_field[i] : uniform_alpha;
    const double inv_g = 1.0 / (1.0 + alpha * alpha);
    const double cx = mhy * tgz - mhz * tgy;
    const double cy = mhz * tgx - mhx * tgz;
    const double cz = mhx * tgy - mhy * tgx;
    rhs_x[i] += (tgx + alpha * cx) * inv_g;
    rhs_y[i] += (tgy + alpha * cy) * inv_g;
    rhs_z[i] += (tgz + alpha * cz) * inv_g;
}

} // namespace

struct GpuTier2SpinTransportState {
    Tier2PrecomputedData data;
    uint64_t total_device_bytes = 0u;
    int diag_reduce_blocks = 1;

    cudssHandle_t cudss_handle = nullptr;
    cudssConfig_t cudss_config = nullptr;
    cudssData_t cudss_data = nullptr;
    cudssMatrix_t cudss_matrix = nullptr;
    cudssMatrix_t cudss_rhs = nullptr;
    cudssMatrix_t cudss_sol = nullptr;

    // Device CSR & linear solve buffers
    int *d_node_row_ptr = nullptr;
    int *d_global_row_ptr = nullptr;
    int *d_global_col_idx = nullptr;
    uint32_t *d_pair_row_node = nullptr;
    uint32_t *d_node_diag_p = nullptr;
    double *d_csr_vals = nullptr;
    double *d_charge_csr_unelim = nullptr;
    double *d_charge_csr_unelim_backup = nullptr;
    double *d_rhs = nullptr;
    double *d_solution = nullptr;
    double *d_solution_backup = nullptr;

    // Static element geometry & materials
    fullmag_fem_tier2_element_material_v1 *d_materials = nullptr;
    uint8_t *d_ndof = nullptr;
    uint32_t *d_elem_nodes = nullptr;
    uint8_t *d_nq = nullptr;
    double *d_w_det_j = nullptr;
    double *d_shape = nullptr;
    double *d_dshape_xyz = nullptr;
    uint32_t *d_ke_offsets = nullptr;
    uint32_t *d_elem_barrier_facet = nullptr;
    double *d_elem_ke = nullptr;

    // Mixing interfaces
    uint32_t *d_mix_iface_idx = nullptr;
    DeviceMixingIfaceParams *d_mix_params = nullptr;
    uint32_t *d_mix_m_tri = nullptr;
    uint32_t *d_mix_p_tri = nullptr;
    double *d_mix_area = nullptr;
    double *d_mix_mf = nullptr;

    // Tunnel 2A/2B facets
    uint32_t *d_tun_m_tri = nullptr;
    uint32_t *d_tun_p_tri = nullptr;
    double *d_tun_area = nullptr;
    double *d_tun_mf = nullptr;

    // Gather tables
    uint32_t *d_pair_elem_offsets = nullptr;
    Tier2CsrGatherRef *d_pair_elem_refs = nullptr;
    uint32_t *d_pair_mix_offsets = nullptr;
    Tier2CsrGatherRef *d_pair_mix_refs = nullptr;
    uint32_t *d_pair_tun_offsets = nullptr;
    Tier2CsrGatherRef *d_pair_tun_refs = nullptr;

    // Dirichlet & torque buffers
    uint8_t *d_active_node = nullptr;
    uint8_t *d_dirichlet_mask = nullptr;
    double *d_dirichlet_values = nullptr;
    double *d_wi = nullptr;
    uint32_t *d_node_elem_offsets = nullptr;
    uint32_t *d_node_elem_ids = nullptr;
    uint8_t *d_node_elem_local_a = nullptr;
    uint32_t *d_node_mix_offsets = nullptr;
    uint32_t *d_node_mix_ids = nullptr;
    uint8_t *d_node_mix_local_a = nullptr;
    double *d_elem_torque = nullptr;
    double *d_mix_torque = nullptr;
    double *d_torque_g_xyz = nullptr;
    double *d_torque_g_xyz_backup = nullptr;

    // Scalar device temps
    double *d_reduce_sums = nullptr;
    uint32_t *d_reduce_counts = nullptr;
    double *d_diag_scale = nullptr;
    uint32_t *d_bad_flag = nullptr;

    ~GpuTier2SpinTransportState()
    {
        if (cudss_data != nullptr && cudss_handle != nullptr) {
            cudssDataDestroy(cudss_handle, cudss_data);
            cudss_data = nullptr;
        }
        for (cudssMatrix_t *desc : {&cudss_matrix, &cudss_rhs, &cudss_sol}) {
            if (*desc != nullptr) {
                cudssMatrixDestroy(*desc);
                *desc = nullptr;
            }
        }
        if (cudss_config != nullptr) {
            cudssConfigDestroy(cudss_config);
            cudss_config = nullptr;
        }
        if (cudss_handle != nullptr) {
            cudssDestroy(cudss_handle);
            cudss_handle = nullptr;
        }
        free_dev(d_node_row_ptr); free_dev(d_global_row_ptr); free_dev(d_global_col_idx);
        free_dev(d_pair_row_node); free_dev(d_node_diag_p);
        free_dev(d_csr_vals); free_dev(d_charge_csr_unelim); free_dev(d_charge_csr_unelim_backup);
        free_dev(d_rhs); free_dev(d_solution); free_dev(d_solution_backup);
        free_dev(d_materials); free_dev(d_ndof); free_dev(d_elem_nodes); free_dev(d_nq);
        free_dev(d_w_det_j); free_dev(d_shape); free_dev(d_dshape_xyz);
        free_dev(d_ke_offsets); free_dev(d_elem_barrier_facet); free_dev(d_elem_ke);
        free_dev(d_mix_iface_idx); free_dev(d_mix_params); free_dev(d_mix_m_tri);
        free_dev(d_mix_p_tri); free_dev(d_mix_area); free_dev(d_mix_mf);
        free_dev(d_tun_m_tri); free_dev(d_tun_p_tri); free_dev(d_tun_area); free_dev(d_tun_mf);
        free_dev(d_pair_elem_offsets); free_dev(d_pair_elem_refs);
        free_dev(d_pair_mix_offsets); free_dev(d_pair_mix_refs);
        free_dev(d_pair_tun_offsets); free_dev(d_pair_tun_refs);
        free_dev(d_active_node); free_dev(d_dirichlet_mask); free_dev(d_dirichlet_values);
        free_dev(d_wi); free_dev(d_node_elem_offsets); free_dev(d_node_elem_ids);
        free_dev(d_node_elem_local_a); free_dev(d_node_mix_offsets); free_dev(d_node_mix_ids);
        free_dev(d_node_mix_local_a); free_dev(d_elem_torque); free_dev(d_mix_torque);
        free_dev(d_torque_g_xyz); free_dev(d_torque_g_xyz_backup);
        free_dev(d_reduce_sums); free_dev(d_reduce_counts); free_dev(d_diag_scale); free_dev(d_bad_flag);
    }
};

namespace {

bool run_gpu_stage_solve_kernels(
    Context &ctx,
    GpuTier2SpinTransportState &st,
    const FemGpuComponentField &m,
    cudaStream_t stream,
    std::string &error)
{
    const auto &data = st.data;
    const uint32_t n = data.n_nodes;
    const size_t n_u = static_cast<size_t>(n) * 4u;

    if (!cuda_ok(cudaMemsetAsync(st.d_bad_flag, 0, sizeof(uint32_t), stream), "clear bad_flag", error)) {
        return false;
    }
    const int blocks_elem = std::max(1, static_cast<int>((data.active_elem_count + kBlockSize - 1u) / kBlockSize));
    tier2_assemble_elements_kernel<<<blocks_elem, kBlockSize, 0, stream>>>(
        data.active_elem_count,
        st.d_materials,
        st.d_ndof,
        st.d_elem_nodes,
        st.d_nq,
        st.d_w_det_j,
        st.d_shape,
        st.d_dshape_xyz,
        st.d_ke_offsets,
        st.d_elem_barrier_facet,
        st.d_tun_m_tri,
        st.d_tun_p_tri,
        data.tunnel_spin_coupling_mode,
        data.tunnel_g_p_spm2,
        data.tunnel_g_ap_spm2,
        data.tunnel_barrier_thickness_m,
        data.tunnel_polarization_t,
        m.x, m.y, m.z,
        st.d_elem_ke,
        st.d_bad_flag);
    if (!cuda_ok(cudaPeekAtLastError(), "tier2_assemble_elements_kernel", error)) {
        return false;
    }

    if (data.total_mixing_facets > 0u) {
        const int blocks_mix = std::max(1, static_cast<int>((data.total_mixing_facets + kBlockSize - 1u) / kBlockSize));
        tier2_assemble_mixing_facets_kernel<<<blocks_mix, kBlockSize, 0, stream>>>(
            data.total_mixing_facets,
            st.d_mix_iface_idx,
            st.d_mix_params,
            st.d_mix_m_tri,
            st.d_mix_p_tri,
            st.d_mix_area,
            m.x, m.y, m.z,
            st.d_mix_mf,
            st.d_bad_flag);
        if (!cuda_ok(cudaPeekAtLastError(), "tier2_assemble_mixing_facets_kernel", error)) {
            return false;
        }
    }

    if (data.tunnel_mode == FULLMAG_FEM_TIER2_TUNNEL_BROKEN_H1_2A && data.total_tunnel_facets > 0u) {
        const int blocks_tun = std::max(1, static_cast<int>((data.total_tunnel_facets + kBlockSize - 1u) / kBlockSize));
        tier2_assemble_tunnel_2a_facets_kernel<<<blocks_tun, kBlockSize, 0, stream>>>(
            data.total_tunnel_facets,
            st.d_tun_m_tri,
            st.d_tun_p_tri,
            st.d_tun_area,
            data.tunnel_spin_coupling_mode,
            data.tunnel_g_p_spm2,
            data.tunnel_g_ap_spm2,
            data.tunnel_polarization_t,
            m.x, m.y, m.z,
            st.d_tun_mf,
            st.d_bad_flag);
        if (!cuda_ok(cudaPeekAtLastError(), "tier2_assemble_tunnel_2a_facets_kernel", error)) {
            return false;
        }
    }

    const int blocks_nnz = std::max(1, static_cast<int>((data.nnz_nodal + kBlockSize - 1u) / kBlockSize));
    tier2_csr_gather_kernel<<<blocks_nnz, kBlockSize, 0, stream>>>(
        data.nnz_nodal,
        st.d_node_row_ptr,
        st.d_pair_row_node,
        st.d_pair_elem_offsets,
        st.d_pair_elem_refs,
        st.d_ndof,
        st.d_ke_offsets,
        st.d_elem_ke,
        st.d_pair_mix_offsets,
        st.d_pair_mix_refs,
        st.d_mix_mf,
        st.d_pair_tun_offsets,
        st.d_pair_tun_refs,
        st.d_tun_mf,
        st.d_csr_vals,
        st.d_charge_csr_unelim);
    if (!cuda_ok(cudaPeekAtLastError(), "tier2_csr_gather_kernel", error)) {
        return false;
    }

    tier2_diag_reduce_stage1_kernel<<<st.diag_reduce_blocks, kBlockSize, 0, stream>>>(
        n,
        data.nnz_nodal,
        st.d_node_row_ptr,
        st.d_node_diag_p,
        st.d_dirichlet_mask,
        st.d_csr_vals,
        st.d_reduce_sums,
        st.d_reduce_counts);
    if (!cuda_ok(cudaPeekAtLastError(), "tier2_diag_reduce_stage1_kernel", error)) {
        return false;
    }
    tier2_diag_reduce_stage2_kernel<<<1, 1, 0, stream>>>(
        st.diag_reduce_blocks, st.d_reduce_sums, st.d_reduce_counts, st.d_diag_scale);
    if (!cuda_ok(cudaPeekAtLastError(), "tier2_diag_reduce_stage2_kernel", error)) {
        return false;
    }

    const int blocks_u = std::max(1, static_cast<int>((n_u + kBlockSize - 1u) / kBlockSize));
    tier2_apply_dirichlet_kernel<<<blocks_u, kBlockSize, 0, stream>>>(
        n,
        st.d_active_node,
        st.d_dirichlet_mask,
        st.d_dirichlet_values,
        st.d_global_row_ptr,
        st.d_global_col_idx,
        st.d_diag_scale,
        st.d_csr_vals,
        st.d_rhs);
    if (!cuda_ok(cudaPeekAtLastError(), "tier2_apply_dirichlet_kernel", error)) {
        return false;
    }

    if (!cudss_ok(cudssSetStream(st.cudss_handle, stream), "cudssSetStream", error) ||
        !cudss_ok(cudssMatrixSetValues(st.cudss_matrix, st.d_csr_vals), "set matrix values", error) ||
        !cudss_ok(cudssMatrixSetValues(st.cudss_rhs, st.d_rhs), "set rhs values", error) ||
        !cudss_ok(cudssMatrixSetValues(st.cudss_sol, st.d_solution), "set sol values", error) ||
        !cudss_ok(cudssExecute(st.cudss_handle, CUDSS_PHASE_FACTORIZATION, st.cudss_config,
                               st.cudss_data, st.cudss_matrix, st.cudss_sol, st.cudss_rhs),
                  "factorization", error) ||
        !cudss_ok(cudssExecute(st.cudss_handle, CUDSS_PHASE_SOLVE, st.cudss_config,
                               st.cudss_data, st.cudss_matrix, st.cudss_sol, st.cudss_rhs),
                  "solve", error)) {
        return false;
    }

    const double prefactor = -(data.gamma_e_rad_per_s_t * kHbarJs) / (2.0 * kElementaryChargeC);
    tier2_eval_elem_torque_kernel<<<blocks_elem, kBlockSize, 0, stream>>>(
        data.active_elem_count,
        n,
        st.d_materials,
        st.d_ndof,
        st.d_elem_nodes,
        st.d_nq,
        st.d_w_det_j,
        st.d_shape,
        st.d_elem_barrier_facet,
        m.x, m.y, m.z,
        st.d_solution,
        prefactor,
        st.d_elem_torque);
    if (!cuda_ok(cudaPeekAtLastError(), "tier2_eval_elem_torque_kernel", error)) {
        return false;
    }

    if (data.total_mixing_facets > 0u) {
        const int blocks_mix = std::max(1, static_cast<int>((data.total_mixing_facets + kBlockSize - 1u) / kBlockSize));
        tier2_eval_mix_torque_kernel<<<blocks_mix, kBlockSize, 0, stream>>>(
            data.total_mixing_facets,
            n,
            st.d_mix_iface_idx,
            st.d_mix_params,
            st.d_mix_m_tri,
            st.d_mix_p_tri,
            st.d_mix_area,
            m.x, m.y, m.z,
            st.d_solution,
            prefactor,
            st.d_mix_torque);
        if (!cuda_ok(cudaPeekAtLastError(), "tier2_eval_mix_torque_kernel", error)) {
            return false;
        }
    }

    const int blocks_n = std::max(1, static_cast<int>((n + kBlockSize - 1u) / kBlockSize));
    tier2_gather_node_torque_kernel<<<blocks_n, kBlockSize, 0, stream>>>(
        n,
        st.d_node_elem_offsets,
        st.d_node_elem_ids,
        st.d_node_elem_local_a,
        st.d_elem_torque,
        st.d_node_mix_offsets,
        st.d_node_mix_ids,
        st.d_node_mix_local_a,
        st.d_mix_torque,
        st.d_wi,
        m.x, m.y, m.z,
        st.d_torque_g_xyz);
    if (!cuda_ok(cudaPeekAtLastError(), "tier2_gather_node_torque_kernel", error)) {
        return false;
    }

    (void)ctx;
    return true;
}

} // namespace

bool gpu_tier2_spin_transport_available() noexcept
{
    int count = 0;
    return cudaGetDeviceCount(&count) == cudaSuccess && count > 0;
}

bool gpu_tier2_spin_transport_ready(const Context &ctx) noexcept
{
    const auto &t2 = ctx.tier2_spin_transport;
    return t2.enabled && t2.resolved_on_gpu && t2.gpu != nullptr &&
           t2.gpu->cudss_handle != nullptr;
}

bool gpu_tier2_spin_transport_initialize(
    Context &ctx,
    const Tier2PrecomputedData &data,
    std::string &error,
    int *error_code_out)
{
    auto st = std::make_shared<GpuTier2SpinTransportState>();
    st->data = data;
    cudaStream_t stream = reinterpret_cast<cudaStream_t>(ctx.gpu_state.cuda.compute_stream);

    const uint32_t n = data.n_nodes;
    const size_t n_u = static_cast<size_t>(n) * 4u;
    uint64_t &bytes = st->total_device_bytes;

    std::vector<uint32_t> pair_row_node(data.nnz_nodal, 0u);
    std::vector<uint32_t> node_diag_p(n, 0u);
    for (uint32_t i = 0u; i < n; ++i) {
        for (int p = data.node_row_ptr[i]; p < data.node_row_ptr[i + 1u]; ++p) {
            pair_row_node[static_cast<size_t>(p)] = i;
            if (data.node_col_idx[static_cast<size_t>(p)] == static_cast<int>(i)) {
                node_diag_p[i] = static_cast<uint32_t>(p);
            }
        }
    }

    std::vector<DeviceMixingIfaceParams> mix_params(data.mixing_interfaces.size());
    for (size_t k = 0u; k < data.mixing_interfaces.size(); ++k) {
        const auto &d = data.mixing_interfaces[k].desc;
        mix_params[k] = DeviceMixingIfaceParams{
            d.g_up_spm2,
            d.g_down_spm2,
            d.g_r_spm2,
            d.g_i_spm2,
            d.sml_g_n_spm2,
            d.sml_g_f_spm2,
            d.sml_g_lattice_spm2,
            d.has_sml_reservoir,
            d.is_torque_target_f,
        };
    }

    std::vector<uint32_t> mix_m_tri(static_cast<size_t>(data.total_mixing_facets) * 3u);
    std::vector<uint32_t> mix_p_tri(static_cast<size_t>(data.total_mixing_facets) * 3u);
    for (uint32_t f = 0u; f < data.total_mixing_facets; ++f) {
        for (size_t a = 0u; a < 3u; ++a) {
            mix_m_tri[static_cast<size_t>(f) * 3u + a] = data.mix_minus_facets[f][a];
            mix_p_tri[static_cast<size_t>(f) * 3u + a] = data.mix_plus_facets[f][a];
        }
    }

    std::vector<uint32_t> tun_m_tri(static_cast<size_t>(data.total_tunnel_facets) * 3u);
    std::vector<uint32_t> tun_p_tri(static_cast<size_t>(data.total_tunnel_facets) * 3u);
    for (uint32_t f = 0u; f < data.total_tunnel_facets; ++f) {
        for (size_t a = 0u; a < 3u; ++a) {
            tun_m_tri[static_cast<size_t>(f) * 3u + a] = data.tunnel_minus_facets[f][a];
            tun_p_tri[static_cast<size_t>(f) * 3u + a] = data.tunnel_plus_facets[f][a];
        }
    }

    st->diag_reduce_blocks = std::max(1, static_cast<int>((n_u + kBlockSize - 1u) / kBlockSize));

    const bool up_ok =
        upload_device(st->d_node_row_ptr, data.node_row_ptr, bytes, "d_node_row_ptr", stream, error) &&
        upload_device(st->d_global_row_ptr, data.global_row_ptr, bytes, "d_global_row_ptr", stream, error) &&
        upload_device(st->d_global_col_idx, data.global_col_idx, bytes, "d_global_col_idx", stream, error) &&
        upload_device(st->d_pair_row_node, pair_row_node, bytes, "d_pair_row_node", stream, error) &&
        upload_device(st->d_node_diag_p, node_diag_p, bytes, "d_node_diag_p", stream, error) &&
        alloc_device(st->d_csr_vals, data.nnz_global, bytes, "d_csr_vals", error) &&
        alloc_device(st->d_charge_csr_unelim, 4u * static_cast<size_t>(data.nnz_nodal), bytes, "d_charge_csr_unelim", error) &&
        alloc_device(st->d_charge_csr_unelim_backup, 4u * static_cast<size_t>(data.nnz_nodal), bytes, "d_charge_csr_unelim_backup", error) &&
        alloc_device(st->d_rhs, n_u, bytes, "d_rhs", error) &&
        alloc_device(st->d_solution, n_u, bytes, "d_solution", error) &&
        alloc_device(st->d_solution_backup, n_u, bytes, "d_solution_backup", error) &&
        upload_device(st->d_materials, data.active_elem_materials, bytes, "d_materials", stream, error) &&
        upload_device(st->d_ndof, data.active_elem_ndof, bytes, "d_ndof", stream, error) &&
        upload_device(st->d_elem_nodes, data.active_elem_nodes, bytes, "d_elem_nodes", stream, error) &&
        upload_device(st->d_nq, data.active_elem_nq, bytes, "d_nq", stream, error) &&
        upload_device(st->d_w_det_j, data.active_elem_w_det_j, bytes, "d_w_det_j", stream, error) &&
        upload_device(st->d_shape, data.active_elem_shape, bytes, "d_shape", stream, error) &&
        upload_device(st->d_dshape_xyz, data.active_elem_dshape_xyz, bytes, "d_dshape_xyz", stream, error) &&
        upload_device(st->d_ke_offsets, data.active_elem_ke_offsets, bytes, "d_ke_offsets", stream, error) &&
        upload_device(st->d_elem_barrier_facet, data.active_elem_barrier_facet, bytes, "d_elem_barrier_facet", stream, error) &&
        alloc_device(st->d_elem_ke, data.active_elem_ke_offsets.back(), bytes, "d_elem_ke", error) &&
        upload_device(st->d_mix_iface_idx, data.mix_facet_iface_idx, bytes, "d_mix_iface_idx", stream, error) &&
        upload_device(st->d_mix_params, mix_params, bytes, "d_mix_params", stream, error) &&
        upload_device(st->d_mix_m_tri, mix_m_tri, bytes, "d_mix_m_tri", stream, error) &&
        upload_device(st->d_mix_p_tri, mix_p_tri, bytes, "d_mix_p_tri", stream, error) &&
        upload_device(st->d_mix_area, data.mix_facet_areas_m2, bytes, "d_mix_area", stream, error) &&
        alloc_device(st->d_mix_mf, static_cast<size_t>(data.total_mixing_facets) * 36u * 16u, bytes, "d_mix_mf", error) &&
        upload_device(st->d_tun_m_tri, tun_m_tri, bytes, "d_tun_m_tri", stream, error) &&
        upload_device(st->d_tun_p_tri, tun_p_tri, bytes, "d_tun_p_tri", stream, error) &&
        upload_device(st->d_tun_area, data.tunnel_facet_areas_m2, bytes, "d_tun_area", stream, error) &&
        alloc_device(st->d_tun_mf, (data.tunnel_mode == FULLMAG_FEM_TIER2_TUNNEL_BROKEN_H1_2A) ? (static_cast<size_t>(data.total_tunnel_facets) * 36u * 16u) : 0u, bytes, "d_tun_mf", error) &&
        upload_device(st->d_pair_elem_offsets, data.pair_elem_offsets, bytes, "d_pair_elem_offsets", stream, error) &&
        upload_device(st->d_pair_elem_refs, data.pair_elem_refs, bytes, "d_pair_elem_refs", stream, error) &&
        upload_device(st->d_pair_mix_offsets, data.pair_mix_offsets, bytes, "d_pair_mix_offsets", stream, error) &&
        upload_device(st->d_pair_mix_refs, data.pair_mix_refs, bytes, "d_pair_mix_refs", stream, error) &&
        upload_device(st->d_pair_tun_offsets, data.pair_tun_offsets, bytes, "d_pair_tun_offsets", stream, error) &&
        upload_device(st->d_pair_tun_refs, data.pair_tun_refs, bytes, "d_pair_tun_refs", stream, error) &&
        upload_device(st->d_active_node, data.active_node, bytes, "d_active_node", stream, error) &&
        upload_device(st->d_dirichlet_mask, data.dirichlet_mask, bytes, "d_dirichlet_mask", stream, error) &&
        upload_device(st->d_dirichlet_values, data.dirichlet_values, bytes, "d_dirichlet_values", stream, error) &&
        upload_device(st->d_wi, data.ms_weighted_node_volumes, bytes, "d_wi", stream, error) &&
        upload_device(st->d_node_elem_offsets, data.node_elem_torque_offsets, bytes, "d_node_elem_offsets", stream, error) &&
        upload_device(st->d_node_elem_ids, data.node_elem_torque_elem, bytes, "d_node_elem_ids", stream, error) &&
        upload_device(st->d_node_elem_local_a, data.node_elem_torque_local_a, bytes, "d_node_elem_local_a", stream, error) &&
        upload_device(st->d_node_mix_offsets, data.node_mix_torque_offsets, bytes, "d_node_mix_offsets", stream, error) &&
        upload_device(st->d_node_mix_ids, data.node_mix_torque_facet, bytes, "d_node_mix_ids", stream, error) &&
        upload_device(st->d_node_mix_local_a, data.node_mix_torque_local_a, bytes, "d_node_mix_local_a", stream, error) &&
        alloc_device(st->d_elem_torque, static_cast<size_t>(data.active_elem_count) * 24u, bytes, "d_elem_torque", error) &&
        alloc_device(st->d_mix_torque, static_cast<size_t>(data.total_mixing_facets) * 9u, bytes, "d_mix_torque", error) &&
        alloc_device(st->d_torque_g_xyz, static_cast<size_t>(n) * 3u, bytes, "d_torque_g_xyz", error) &&
        alloc_device(st->d_torque_g_xyz_backup, static_cast<size_t>(n) * 3u, bytes, "d_torque_g_xyz_backup", error) &&
        alloc_device(st->d_reduce_sums, static_cast<size_t>(st->diag_reduce_blocks), bytes, "d_reduce_sums", error) &&
        alloc_device(st->d_reduce_counts, static_cast<size_t>(st->diag_reduce_blocks), bytes, "d_reduce_counts", error) &&
        alloc_device(st->d_diag_scale, 1u, bytes, "d_diag_scale", error) &&
        alloc_device(st->d_bad_flag, 1u, bytes, "d_bad_flag", error);
    if (!up_ok ||
        !cuda_ok(cudaMemsetAsync(st->d_csr_vals, 0, static_cast<size_t>(data.nnz_global) * sizeof(double), stream), "zero csr_vals", error) ||
        !cuda_ok(cudaMemsetAsync(st->d_rhs, 0, n_u * sizeof(double), stream), "zero rhs", error) ||
        !cuda_ok(cudaMemsetAsync(st->d_solution, 0, n_u * sizeof(double), stream), "zero sol", error) ||
        !cuda_ok(cudaMemsetAsync(st->d_torque_g_xyz, 0, static_cast<size_t>(n) * 3u * sizeof(double), stream), "zero torque", error) ||
        !cuda_ok(cudaStreamSynchronize(stream), "sync tier2 GPU uploads", error)) {
        if (error_code_out != nullptr) { *error_code_out = FULLMAG_FEM_ERR_INTERNAL; }
        return false;
    }

    const int64_t n64 = static_cast<int64_t>(n_u);
    const int64_t nnz64 = static_cast<int64_t>(data.nnz_global);
    const int ir_n_steps = 2;
    const double ir_tol = std::min(1.0e-12, std::max(1.0e-14, 0.1 * data.linear_rel_tol));
    if (!cudss_ok(cudssCreate(&st->cudss_handle), "create handle", error) ||
        !cudss_ok(cudssSetStream(st->cudss_handle, stream), "set stream", error) ||
        !cudss_ok(cudssConfigCreate(&st->cudss_config), "create config", error) ||
        !cudss_ok(cudssConfigSet(st->cudss_config, CUDSS_CONFIG_IR_N_STEPS, &ir_n_steps, sizeof(ir_n_steps)), "set IR steps", error) ||
        !cudss_ok(cudssConfigSet(st->cudss_config, CUDSS_CONFIG_IR_TOL, &ir_tol, sizeof(ir_tol)), "set IR tol", error) ||
        !cudss_ok(cudssDataCreate(st->cudss_handle, &st->cudss_data), "create data", error) ||
        !cudss_ok(cudssMatrixCreateCsr(&st->cudss_matrix, n64, n64, nnz64,
                                       st->d_global_row_ptr, nullptr,
                                       st->d_global_col_idx, st->d_csr_vals,
                                       CUDSS_R_32I, CUDSS_R_32I, CUDSS_R_64F,
                                       CUDSS_MTYPE_GENERAL, CUDSS_MVIEW_FULL, CUDSS_BASE_ZERO),
                  "create CSR matrix", error) ||
        !cudss_ok(cudssMatrixCreateDn(&st->cudss_rhs, n64, 1, n64, st->d_rhs,
                                      CUDSS_R_64F, CUDSS_LAYOUT_COL_MAJOR),
                  "create RHS", error) ||
        !cudss_ok(cudssMatrixCreateDn(&st->cudss_sol, n64, 1, n64, st->d_solution,
                                      CUDSS_R_64F, CUDSS_LAYOUT_COL_MAJOR),
                  "create solution", error) ||
        !cudss_ok(cudssExecute(st->cudss_handle, CUDSS_PHASE_ANALYSIS, st->cudss_config,
                               st->cudss_data, st->cudss_matrix, st->cudss_sol, st->cudss_rhs),
                  "analysis", error) ||
        !cuda_ok(cudaStreamSynchronize(stream), "sync analysis", error)) {
        if (error_code_out != nullptr) { *error_code_out = FULLMAG_FEM_ERR_INTERNAL; }
        return false;
    }

    int64_t estimates[16] = {0};
    size_t written = 0u;
    size_t free_bytes = 0u;
    size_t total_bytes = 0u;
    if (cudssDataGet(st->cudss_handle, st->cudss_data, CUDSS_DATA_MEMORY_ESTIMATES,
                     estimates, sizeof(estimates), &written) == CUDSS_STATUS_SUCCESS &&
        cudaMemGetInfo(&free_bytes, &total_bytes) == cudaSuccess) {
        const uint64_t reserve = std::max<uint64_t>(kMinVramReserveBytes, static_cast<uint64_t>(total_bytes) / 20u);
        const uint64_t budget = (static_cast<uint64_t>(free_bytes) > reserve)
            ? (static_cast<uint64_t>(free_bytes) - reserve)
            : 0u;
        if (estimates[1] > 0 && static_cast<uint64_t>(estimates[1]) > budget) {
            error = "FEM GPU Tier-2 cuDSS estimated peak VRAM exceeds device budget";
            if (error_code_out != nullptr) { *error_code_out = FULLMAG_FEM_ERR_UNAVAILABLE; }
            return false;
        }
    }

    record_host_to_device(ctx.transfer_audit.audit, st->total_device_bytes);
    ctx.tier2_spin_transport.resolved_solver = "fem_charge_spin_broken_h1_cudss_cuda_v1";
    ctx.tier2_spin_transport.gpu = std::move(st);
    return true;
}

void gpu_tier2_spin_transport_release(Context &ctx) noexcept
{
    ctx.tier2_spin_transport.gpu.reset();
}

bool gpu_tier2_spin_transport_evaluate_stage(
    Context &ctx,
    const FemGpuComponentField &m,
    void *stream_ptr,
    double /*evaluation_time_s*/,
    std::string &reason)
{
    auto &t2 = ctx.tier2_spin_transport;
    if (!t2.enabled) {
        return true;
    }
    if (!t2.resolved_on_gpu || t2.gpu == nullptr) {
        reason = "GPU Tier-2 spin transport requested without initialized CUDA + cuDSS state (zero CPU fallback)";
        return false;
    }
    cudaStream_t stream = reinterpret_cast<cudaStream_t>(stream_ptr);
    if (!run_gpu_stage_solve_kernels(ctx, *t2.gpu, m, stream, reason)) {
        return false;
    }
    t2.solve_count += 1u;
    t2.last_converged = true;
    t2.has_valid_solution = true;
    return true;
}

bool gpu_rk_add_tier2_spin_transport_torque(
    Context &ctx,
    const FemGpuComponentField &m,
    FemGpuComponentField &rhs,
    void *stream_ptr,
    int n,
    std::string &reason)
{
    const auto &t2 = ctx.tier2_spin_transport;
    if (!t2.enabled || !t2.apply_torque_in_rk) {
        return true;
    }
    if (!t2.resolved_on_gpu || t2.gpu == nullptr) {
        reason = "GPU Tier-2 direct torque requires device-resident CUDA + cuDSS state";
        return false;
    }
    cudaStream_t stream = reinterpret_cast<cudaStream_t>(stream_ptr);
    const int blocks = std::max(1, (n + kBlockSize - 1) / kBlockSize);
    tier2_add_direct_torque_rhs_kernel<<<blocks, kBlockSize, 0, stream>>>(
        n,
        m.x, m.y, m.z,
        t2.gpu->d_torque_g_xyz,
        ctx.gpu_state.device.materials.alpha,
        ctx.material_fields.material.damping,
        ctx.gpu_state.device.mesh_regions.magnetic_node_mask,
        rhs.x, rhs.y, rhs.z);
    return cuda_ok(cudaPeekAtLastError(), "tier2_add_direct_torque_rhs_kernel", reason);
}

bool gpu_tier2_spin_transport_copy_transaction_state(
    Context &ctx,
    bool restore,
    void *stream_ptr,
    std::string &error)
{
    auto &t2 = ctx.tier2_spin_transport;
    if (!t2.enabled || !t2.resolved_on_gpu || t2.gpu == nullptr) {
        return true;
    }
    auto &st = *t2.gpu;
    cudaStream_t stream = reinterpret_cast<cudaStream_t>(stream_ptr);
    const size_t n = st.data.n_nodes;
    const size_t n_u = n * 4u;
    const size_t n_c = 4u * static_cast<size_t>(st.data.nnz_nodal);
    const size_t n_t = n * 3u;
    auto copy_d2d = [&](double *live, double *backup, size_t count, const char *label) {
        if (count == 0u) {
            return true;
        }
        return cuda_ok(
            cudaMemcpyAsync(
                restore ? live : backup,
                restore ? backup : live,
                count * sizeof(double),
                cudaMemcpyDeviceToDevice,
                stream),
            label,
            error);
    };
    return copy_d2d(st.d_solution, st.d_solution_backup, n_u, "tier2 d_solution D2D") &&
           copy_d2d(st.d_charge_csr_unelim, st.d_charge_csr_unelim_backup, n_c, "tier2 d_charge_csr_unelim D2D") &&
           copy_d2d(st.d_torque_g_xyz, st.d_torque_g_xyz_backup, n_t, "tier2 d_torque_g_xyz D2D");
}

bool gpu_tier2_spin_transport_commit_accepted_step(
    Context &,
    double,
    double,
    void *,
    std::string &)
{
    return true;
}

bool gpu_tier2_spin_transport_sync_host_state(
    Context &ctx,
    std::string &error)
{
    auto &t2 = ctx.tier2_spin_transport;
    if (!t2.enabled || !t2.resolved_on_gpu || t2.gpu == nullptr) {
        return true;
    }
    auto &st = *t2.gpu;
    const auto &data = st.data;
    const uint32_t n = data.n_nodes;
    const size_t n_u = static_cast<size_t>(n) * 4u;
    cudaStream_t stream = reinterpret_cast<cudaStream_t>(ctx.gpu_state.cuda.compute_stream);

    if (!cuda_ok(cudaStreamSynchronize(stream), "sync before tier2 host query", error)) {
        return false;
    }

    uint32_t bad_flag = 0u;
    int info = 0;
    size_t written = 0u;
    if (!cuda_ok(cudaMemcpy(&bad_flag, st.d_bad_flag, sizeof(uint32_t), cudaMemcpyDeviceToHost),
                 "read tier2 bad_flag", error) ||
        !cudss_ok(cudssDataGet(st.cudss_handle, st.cudss_data, CUDSS_DATA_INFO, &info, sizeof(info), &written),
                  "query cuDSS info", error)) {
        return false;
    }
    if (bad_flag != 0u) {
        error = "GPU Tier-2 detected zero or non-finite magnetization on magnetic element or interface";
        return false;
    }
    if (info != 0) {
        error = "GPU Tier-2 cuDSS LU factorization reported singular/error info=" + std::to_string(info);
        return false;
    }

    std::vector<double> csr_vals(data.nnz_global, 0.0);
    std::vector<double> rhs_vec(n_u, 0.0);
    std::vector<double> sol_vec(n_u, 0.0);
    std::vector<double> charge_csr_unelim(4u * static_cast<size_t>(data.nnz_nodal), 0.0);
    t2.torque_g_xyz_per_s.resize(static_cast<size_t>(n) * 3u);

    const auto &dev_m = ctx.gpu_state.device.magnetization.m;
    std::vector<double> mx(n, 0.0), my(n, 0.0), mz(n, 0.0);

    if (!cuda_ok(cudaMemcpy(csr_vals.data(), st.d_csr_vals, csr_vals.size() * sizeof(double), cudaMemcpyDeviceToHost), "copy csr_vals", error) ||
        !cuda_ok(cudaMemcpy(rhs_vec.data(), st.d_rhs, rhs_vec.size() * sizeof(double), cudaMemcpyDeviceToHost), "copy rhs", error) ||
        !cuda_ok(cudaMemcpy(sol_vec.data(), st.d_solution, sol_vec.size() * sizeof(double), cudaMemcpyDeviceToHost), "copy sol", error) ||
        !cuda_ok(cudaMemcpy(charge_csr_unelim.data(), st.d_charge_csr_unelim, charge_csr_unelim.size() * sizeof(double), cudaMemcpyDeviceToHost), "copy charge_csr_unelim", error) ||
        !cuda_ok(cudaMemcpy(t2.torque_g_xyz_per_s.data(), st.d_torque_g_xyz, t2.torque_g_xyz_per_s.size() * sizeof(double), cudaMemcpyDeviceToHost), "copy torque_g", error) ||
        !cuda_ok(cudaMemcpy(mx.data(), dev_m.x, n * sizeof(double), cudaMemcpyDeviceToHost), "copy mx", error) ||
        !cuda_ok(cudaMemcpy(my.data(), dev_m.y, n * sizeof(double), cudaMemcpyDeviceToHost), "copy my", error) ||
        !cuda_ok(cudaMemcpy(mz.data(), dev_m.z, n * sizeof(double), cudaMemcpyDeviceToHost), "copy mz", error)) {
        return false;
    }

    std::vector<double> m_xyz(static_cast<size_t>(n) * 3u, 0.0);
    for (uint32_t i = 0u; i < n; ++i) {
        m_xyz[static_cast<size_t>(i) * 3u + 0u] = mx[i];
        m_xyz[static_cast<size_t>(i) * 3u + 1u] = my[i];
        m_xyz[static_cast<size_t>(i) * 3u + 2u] = mz[i];
    }

    // Independent unpreconditioned CSR residual check in extended precision
    long double res_sq = 0.0L;
    long double rhs_sq = 0.0L;
    for (size_t r = 0u; r < n_u; ++r) {
        long double ax = 0.0L;
        for (int idx = data.global_row_ptr[r]; idx < data.global_row_ptr[r + 1u]; ++idx) {
            ax += static_cast<long double>(csr_vals[static_cast<size_t>(idx)]) *
                  static_cast<long double>(sol_vec[static_cast<size_t>(data.global_col_idx[static_cast<size_t>(idx)])]);
        }
        const long double bi = static_cast<long double>(rhs_vec[r]);
        const long double diff = ax - bi;
        res_sq += diff * diff;
        rhs_sq += bi * bi;
    }
    const double rel_res = static_cast<double>(
        std::sqrt(res_sq) / std::max<long double>(std::sqrt(rhs_sq), 1.0e-30L));
    t2.relative_residual = rel_res;
    t2.last_linear_iterations = 1u;
    if (!std::isfinite(rel_res) || rel_res > data.linear_rel_tol) {
        error = "GPU Tier-2 cuDSS independent residual exceeded tolerance (" +
                std::to_string(rel_res) + " > " + std::to_string(data.linear_rel_tol) + ")";
        return false;
    }

    std::vector<double> unelim_flux(n, 0.0);
    for (uint32_t i = 0u; i < n; ++i) {
        double acc = 0.0;
        for (int idx = data.global_row_ptr[i]; idx < data.global_row_ptr[i + 1u]; ++idx) {
            acc += charge_csr_unelim[static_cast<size_t>(idx)] *
                   sol_vec[static_cast<size_t>(data.global_col_idx[static_cast<size_t>(idx)])];
        }
        unelim_flux[i] = acc;
    }

    tier2_compute_post_solve_diagnostics(
        data,
        m_xyz,
        sol_vec,
        unelim_flux,
        t2.potential_v,
        t2.mu_s_xyz,
        t2.interface_obs,
        t2.max_onsager_asymmetry,
        t2.total_charge_current_a,
        t2.max_torque_per_s,
        t2.torque_balance_rel_error,
        t2.torque_g_xyz_per_s);

    const uint64_t dl_bytes = static_cast<uint64_t>(
        (csr_vals.size() + rhs_vec.size() + sol_vec.size() + charge_csr_unelim.size() +
         t2.torque_g_xyz_per_s.size() + n * 3u) * sizeof(double) +
        sizeof(uint32_t));
    record_device_to_host(ctx.transfer_audit.audit, dl_bytes);
    t2.last_converged = true;
    t2.has_valid_solution = true;
    return true;
}

} // namespace fullmag::fem::transport

#elif defined(FULLMAG_HAS_CUDA_RUNTIME) && FULLMAG_HAS_CUDA_RUNTIME

namespace fullmag::fem::transport {

bool gpu_tier2_spin_transport_available() noexcept
{
    return false;
}

bool gpu_tier2_spin_transport_ready(const Context &) noexcept
{
    return false;
}

bool gpu_tier2_spin_transport_initialize(
    Context &,
    const Tier2PrecomputedData &,
    std::string &error,
    int *error_code_out)
{
    error = "FEM GPU Tier-2 spin transport requires CUDA + cuDSS";
    if (error_code_out != nullptr) {
        *error_code_out = FULLMAG_FEM_ERR_UNAVAILABLE;
    }
    return false;
}

void gpu_tier2_spin_transport_release(Context &) noexcept {}

bool gpu_tier2_spin_transport_evaluate_stage(
    Context &,
    const FemGpuComponentField &,
    void *,
    double,
    std::string &reason)
{
    reason = "FEM GPU Tier-2 spin transport requires CUDA + cuDSS";
    return false;
}

bool gpu_rk_add_tier2_spin_transport_torque(
    Context &,
    const FemGpuComponentField &,
    FemGpuComponentField &,
    void *,
    int,
    std::string &reason)
{
    reason = "FEM GPU Tier-2 spin transport requires CUDA + cuDSS";
    return false;
}

bool gpu_tier2_spin_transport_copy_transaction_state(
    Context &,
    bool,
    void *,
    std::string &)
{
    return true;
}

bool gpu_tier2_spin_transport_commit_accepted_step(
    Context &,
    double,
    double,
    void *,
    std::string &)
{
    return true;
}

bool gpu_tier2_spin_transport_sync_host_state(
    Context &,
    std::string &error)
{
    error = "FEM GPU Tier-2 spin transport requires CUDA + cuDSS";
    return false;
}

} // namespace fullmag::fem::transport

#endif
