/*
 * tier2_multilayer_solver.cu — CUDA + cuDSS GPU realization for variable-dz
 * multilayer Tier-2 3D coupled (Phi, mu_s) Valet-Fert + MixingConductance +
 * SML + Broken-H1 Robin tunnel barrier spin transport.
 *
 * Notice: all device allocations use context_gpu_workspace_cuda_malloc and all
 * host<->device transfers (setup and observation only) use
 * fullmag_fdm_receipt_cuda_memcpy[_async]. Warm RK stage evaluations perform
 * ZERO host<->device transfers (warm_step_h2d_bytes == 0, warm_step_d2h_bytes == 0).
 */

#include "tier2_multilayer_solver.cuh"
#include "context.hpp"
#include "fullmag_time_expression.h"

#include <algorithm>
#include <array>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <limits>
#include <set>
#include <string>
#include <tuple>
#include <unordered_map>
#include <utility>
#include <vector>

#if FULLMAG_HAS_CUDA && defined(FULLMAG_FDM_CUDSS_ENABLED) && FULLMAG_FDM_CUDSS_ENABLED
#include <cuda_runtime.h>
#include <cudss.h>
#endif

namespace fullmag {
namespace fdm {

namespace {

constexpr double kTier2HbarJs = 1.054571817e-34;
constexpr double kTier2ElementaryChargeC = 1.602176634e-19;
constexpr double kTier2SmallDenom = 1.0e-30;
constexpr uint64_t kTier2BytesPerMiB = UINT64_C(1024) * UINT64_C(1024);
constexpr uint64_t kTier2MinVramReserveBytes = UINT64_C(256) * kTier2BytesPerMiB;
constexpr int kTier2BlockSize = 256;

struct HostDerivTerm {
    uint32_t dof = 0;
    double weight = 0.0;
};

struct HostDerivStencil {
    uint32_t charge_count = 0;
    uint32_t charge_dof[2]{0u, 0u};
    double charge_weight[2]{0.0, 0.0};
    double const_charge = 0.0;
    uint32_t spin_count = 0;
    uint32_t spin_dof[2]{0u, 0u};
    double spin_weight[2]{0.0, 0.0};
};

struct HostBoundaryFace {
    uint32_t dof = 0;
    uint32_t axis = 0;
    uint32_t positive_face = 0;
    uint32_t has_charge = 0;
    uint32_t has_spin = 0;
    double area_m2 = 0.0;
    double half_thickness_m = 0.0;
    double charge_v = 0.0;
    double spin_mu[3]{0.0, 0.0, 0.0};
    HostDerivStencil trans_derivs[3]{};
};

struct GpuStencilTerm {
    uint32_t left_base = 0;
    uint32_t left_stride = 0;
    uint32_t right_base = 0;
    uint32_t right_stride = 0;
    uint32_t dof = 0;
    double weight = 0.0;
};

struct GpuDerivStencil {
    uint32_t charge_count = 0;
    uint32_t spin_count = 0;
    GpuStencilTerm charge_terms[2]{};
    GpuStencilTerm spin_terms[2]{};
    double const_charge = 0.0;
};

struct GpuConformalFace {
    uint32_t left_dof = 0;
    uint32_t right_dof = 0;
    uint32_t axis = 0;
    uint32_t base_ll = 0;
    uint32_t stride_l = 0;
    uint32_t base_rr = 0;
    uint32_t stride_r = 0;
    uint32_t base_lr = 0;
    uint32_t base_rl = 0;
    double area_m2 = 0.0;
    double half_left_m = 0.0;
    double half_right_m = 0.0;
    GpuDerivStencil left_trans[2]{};  // ordered for b in 0..3 skipping axis
    GpuDerivStencil right_trans[2]{};
};

struct GpuMixingPair {
    uint32_t u_dof = 0;
    uint32_t v_dof = 0;
    uint32_t mixing_iface_idx = 0;
    uint32_t is_torque_target_f = 0;
    uint32_t base_nn = 0;
    uint32_t base_nf = 0;
    uint32_t base_fn = 0;
    uint32_t base_ff = 0;
    uint32_t stride_n = 0;
    uint32_t stride_f = 0;
    double area_m2 = 0.0;
    double g_sum = 0.0;
    double g_diff = 0.0;
    double g_r = 0.0;
    double g_i = 0.0;
    double s_nn = 0.0;
    double s_nf = 0.0;
    double s_ff = 0.0;
};

struct GpuTunnelPair {
    uint32_t u_dof = 0;
    uint32_t v_dof = 0;
    uint32_t spin_coupling_mode = 0;
    uint32_t base_mm = 0;
    uint32_t base_mp = 0;
    uint32_t base_pm = 0;
    uint32_t base_pp = 0;
    uint32_t stride_m = 0;
    uint32_t stride_p = 0;
    double area_m2 = 0.0;
    double g_p_spm2 = 0.0;
    double g_ap_spm2 = 0.0;
    double polarization_t = 0.0;
};

struct GpuBoundaryFace {
    uint32_t dof = 0;
    uint32_t axis = 0;
    uint32_t positive_face = 0;
    uint32_t has_charge = 0;
    uint32_t has_spin = 0;
    uint32_t diag_base = 0;
    uint32_t row_stride = 0;
    double area_m2 = 0.0;
    double half_thickness_m = 0.0;
    double charge_v = 0.0;
    double spin_mu[3]{0.0, 0.0, 0.0};
    GpuDerivStencil all_derivs[3]{}; // normal axis + both tangential axes
};

inline double host_levi_civita(int i, int j, int k) {
    if (i == j || j == k || i == k) return 0.0;
    return ((j + 3 - i) % 3 == 1) ? 1.0 : -1.0;
}

inline std::array<double, 3> host_cross3(const std::array<double, 3> &a, const std::array<double, 3> &b) {
    return {
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    };
}

} // namespace

struct Tier2MultilayerTransportState {
    uint32_t n_active = 0;
    uint32_t nnz_scalar = 0;
    uint32_t n_mag_layers = 0;
    uint64_t total_layer_cells = 0;
    uint64_t total_mag_cells = 0;
    bool apply_torque_in_rk = false;
    double gamma_e_rad_per_s_t = 0.0;
    double linear_rel_tol = 1.0e-12;
    uint32_t linear_max_iters = 2000;
    double v_mid_charge_dirichlet = 0.0;
    double v_max_charge_dirichlet = 0.0;
    double last_envelope_scale = 1.0;
    uint64_t solve_count = 0;
    bool factorized_once = false;
    std::vector<double> envelope_program;

    // Layer shapes & host caches for observation diagnostics
    std::vector<uint64_t> layer_cell_counts;
    std::vector<uint32_t> layer_mag_index;
    std::vector<uint64_t> mag_layer_cell_counts;
    std::vector<uint32_t> dof_layer_index;
    std::vector<uint32_t> dof_local_cell_id;
    std::vector<uint32_t> dof_mag_layer_index;
    std::vector<double> cell_volumes_m3;
    std::vector<fullmag_fdm_tier2_cell_material_v1> active_materials;
    std::vector<int32_t> scalar_row_ptr;
    std::vector<int32_t> scalar_col_idx;
    std::vector<HostBoundaryFace> host_boundary_faces;

    struct HostMixingIfaceMeta {
        uint32_t is_torque_target_f = 0;
        uint32_t has_sml = 0;
        double g_up = 0.0;
        double g_down = 0.0;
        double g_r = 0.0;
        double g_i = 0.0;
        double sml_g_n = 0.0;
        double sml_g_f = 0.0;
        double sml_g_lattice = 0.0;
        std::vector<uint32_t> n_dofs;
        std::vector<uint32_t> f_dofs;
        std::vector<double> areas;
    };
    std::vector<HostMixingIfaceMeta> host_mixing_ifaces;

    // Device arrays
    int32_t *d_scalar_row_ptr = nullptr;
    int32_t *d_scalar_col_idx = nullptr;
    double *d_csr_vals = nullptr;
    double *d_rhs = nullptr;
    double *d_solution = nullptr;
    double *d_m_active = nullptr;
    double *d_tensors = nullptr;
    double *d_torque_g_active = nullptr;
    uint32_t *d_bad_flag = nullptr;

    fullmag_fdm_tier2_cell_material_v1 *d_active_materials = nullptr;
    uint32_t *d_dof_mag_layer = nullptr;
    uint32_t *d_dof_local_cell = nullptr;
    uint32_t *d_diag_base = nullptr;
    uint32_t *d_row_stride = nullptr;
    double *d_cell_volumes = nullptr;

    GpuConformalFace *d_conformal_faces = nullptr;
    uint32_t n_conformal_faces = 0;
    GpuMixingPair *d_mixing_pairs = nullptr;
    uint32_t n_mixing_pairs = 0;
    GpuTunnelPair *d_tunnel_pairs = nullptr;
    uint32_t n_tunnel_pairs = 0;
    GpuBoundaryFace *d_boundary_faces = nullptr;
    uint32_t n_boundary_faces = 0;

    const double **d_mag_mx = nullptr;
    const double **d_mag_my = nullptr;
    const double **d_mag_mz = nullptr;
    double **d_mag_tx = nullptr;
    double **d_mag_ty = nullptr;
    double **d_mag_tz = nullptr;

#if FULLMAG_HAS_CUDA && defined(FULLMAG_FDM_CUDSS_ENABLED) && FULLMAG_FDM_CUDSS_ENABLED
    cudssHandle_t cudss_handle = nullptr;
    cudssConfig_t cudss_config = nullptr;
    cudssData_t cudss_data = nullptr;
    cudssMatrix_t cudss_matrix = nullptr;
    cudssMatrix_t cudss_rhs = nullptr;
    cudssMatrix_t cudss_sol = nullptr;
#endif
};

bool context_tier2_has_torque(const Context &ctx) {
    return ctx.tier2_transport != nullptr && ctx.tier2_transport->apply_torque_in_rk;
}

#if FULLMAG_HAS_CUDA && defined(FULLMAG_FDM_CUDSS_ENABLED) && FULLMAG_FDM_CUDSS_ENABLED

namespace {

template <typename T>
bool tier2_alloc_dev(Context &ctx, T *&ptr, size_t count, const char *label) {
    ptr = nullptr;
    if (count == 0u) return true;
    cudaError_t err = context_gpu_workspace_cuda_malloc(ctx, &ptr, count * sizeof(T));
    if (err != cudaSuccess) {
        ctx.last_error = std::string("tier2 ") + label + " cudaMalloc: " + cudaGetErrorString(err);
        ptr = nullptr;
        return false;
    }
    return true;
}

template <typename T>
bool tier2_upload_dev(
    Context &ctx,
    T *&ptr,
    const std::vector<T> &src,
    const char *label)
{
    if (!tier2_alloc_dev(ctx, ptr, src.size(), label)) return false;
    if (src.empty()) return true;
    cudaError_t err = fullmag_fdm_receipt_cuda_memcpy(
        ctx,
        const_cast<void *>(reinterpret_cast<const void *>(ptr)),
        reinterpret_cast<const void *>(src.data()),
        src.size() * sizeof(T),
        cudaMemcpyHostToDevice);
    if (err != cudaSuccess) {
        ctx.last_error = std::string("tier2 ") + label + " H2D: " + cudaGetErrorString(err);
        context_gpu_workspace_cuda_free(ctx, ptr);
        ptr = nullptr;
        return false;
    }
    return true;
}

template <typename T>
void tier2_free_dev(Context &ctx, T *&ptr) noexcept {
    if (ptr != nullptr) {
        context_gpu_workspace_cuda_free(ctx, ptr);
        ptr = nullptr;
    }
}

bool tier2_cudss_ok(Context &ctx, cudssStatus_t st, const char *op) {
    if (st == CUDSS_STATUS_SUCCESS) return true;
    ctx.last_error = std::string("FDM GPU Tier-2 cuDSS error during ") + op +
                     " (status=" + std::to_string(static_cast<int>(st)) + ")";
    return false;
}

__device__ inline void d_atomicAdd_f64(double *address, double val) {
#if __CUDA_ARCH__ >= 600
    atomicAdd(address, val);
#else
    unsigned long long *uaddr = reinterpret_cast<unsigned long long *>(address);
    unsigned long long old = *uaddr;
    unsigned long long assumed;
    do {
        assumed = old;
        old = atomicCAS(
            uaddr,
            assumed,
            __double_as_longlong(val + __longlong_as_double(assumed)));
    } while (assumed != old);
#endif
}

__device__ inline double d_levi_civita(int i, int j, int k) {
    if (i == j || j == k || i == k) return 0.0;
    return ((j + 3 - i) % 3 == 1) ? 1.0 : -1.0;
}

__device__ inline bool d_inverse4(const double a_in[4][4], double out[4][4]) {
    double a[4][4];
    for (int i = 0; i < 4; ++i) {
        for (int j = 0; j < 4; ++j) {
            a[i][j] = a_in[i][j];
            out[i][j] = (i == j) ? 1.0 : 0.0;
        }
    }
    for (int col = 0; col < 4; ++col) {
        int piv = col;
        double best = fabs(a[col][col]);
        for (int r = col + 1; r < 4; ++r) {
            const double v = fabs(a[r][col]);
            if (v > best) {
                best = v;
                piv = r;
            }
        }
        if (!isfinite(best) || best <= 1.0e-30) {
            return false;
        }
        if (piv != col) {
            for (int c = 0; c < 4; ++c) {
                double t1 = a[col][c]; a[col][c] = a[piv][c]; a[piv][c] = t1;
                double t2 = out[col][c]; out[col][c] = out[piv][c]; out[piv][c] = t2;
            }
        }
        const double inv_d = 1.0 / a[col][col];
        for (int c = 0; c < 4; ++c) {
            a[col][c] *= inv_d;
            out[col][c] *= inv_d;
        }
        for (int r = 0; r < 4; ++r) {
            if (r == col) continue;
            const double f = a[r][col];
            if (f == 0.0) continue;
            for (int c = 0; c < 4; ++c) {
                a[r][c] -= f * a[col][c];
                out[r][c] -= f * out[col][c];
            }
        }
    }
    return true;
}

__device__ inline void d_multiply4(const double a[4][4], const double b[4][4], double out[4][4]) {
    for (int i = 0; i < 4; ++i) {
        for (int j = 0; j < 4; ++j) {
            double s = 0.0;
            for (int k = 0; k < 4; ++k) {
                s += a[i][k] * b[k][j];
            }
            out[i][j] = s;
        }
    }
}

__device__ inline void d_load_block4(
    const double *__restrict__ tensors,
    uint32_t dof,
    int axis,
    int b,
    double out[4][4])
{
    const size_t off = (static_cast<size_t>(dof) * 9u + static_cast<size_t>(axis * 3 + b)) * 16u;
    for (int rc = 0; rc < 4; ++rc) {
        for (int cc = 0; cc < 4; ++cc) {
            out[rc][cc] = tensors[off + static_cast<size_t>(rc * 4 + cc)];
        }
    }
}

__device__ inline void d_atomic_add_block4(
    double *__restrict__ csr_vals,
    uint32_t base,
    uint32_t stride,
    const double blk[4][4],
    double scale)
{
    for (int rc = 0; rc < 4; ++rc) {
        const size_t row_off = static_cast<size_t>(base) + static_cast<size_t>(rc) * stride;
        for (int cc = 0; cc < 4; ++cc) {
            const double v = scale * blk[rc][cc];
            if (v != 0.0) {
                d_atomicAdd_f64(&csr_vals[row_off + cc], v);
            }
        }
    }
}

__global__ void tier2_extract_m_tensor_react_kernel(
    uint32_t n_active,
    const fullmag_fdm_tier2_cell_material_v1 *__restrict__ materials,
    const uint32_t *__restrict__ dof_mag_layer,
    const uint32_t *__restrict__ dof_local_cell,
    const double *const *__restrict__ mag_mx,
    const double *const *__restrict__ mag_my,
    const double *const *__restrict__ mag_mz,
    const double *__restrict__ cell_volumes,
    const uint32_t *__restrict__ diag_base,
    const uint32_t *__restrict__ row_stride,
    double *__restrict__ m_active,
    double *__restrict__ tensors,
    double *__restrict__ csr_vals,
    uint32_t *__restrict__ bad_flag)
{
    const uint32_t dof = blockIdx.x * blockDim.x + threadIdx.x;
    if (dof >= n_active) return;
    const auto mat = materials[dof];
    double m[3]{0.0, 0.0, 0.0};
    if (mat.is_magnetic != 0u) {
        const uint32_t ml = dof_mag_layer[dof];
        const uint32_t cid = dof_local_cell[dof];
        const double rx = mag_mx[ml][cid];
        const double ry = mag_my[ml][cid];
        const double rz = mag_mz[ml][cid];
        const double nrm = sqrt(rx * rx + ry * ry + rz * rz);
        if (!isfinite(nrm) || nrm <= 1.0e-12) {
            atomicOr(bad_flag, 1u);
            return;
        }
        m[0] = rx / nrm;
        m[1] = ry / nrm;
        m[2] = rz / nrm;
    }
    m_active[static_cast<size_t>(dof) * 3u + 0u] = m[0];
    m_active[static_cast<size_t>(dof) * 3u + 1u] = m[1];
    m_active[static_cast<size_t>(dof) * 3u + 2u] = m[2];

    const double sigma = mat.sigma_spm;
    const double sigma_par = mat.sigma_parallel_spm;
    const double sigma_perp = mat.sigma_perpendicular_spm;
    const double sigma_ahe = (mat.is_magnetic != 0u) ? mat.sigma_ahe_spm : 0.0;
    const double sigma_s = mat.sigma_s_spm;
    const double p_pol = (mat.is_magnetic != 0u) ? mat.polarization_p : 0.0;
    const double theta_sh = mat.theta_sh;

    const size_t t_base = static_cast<size_t>(dof) * 144u;
    for (int a = 0; a < 3; ++a) {
        for (int b = 0; b < 3; ++b) {
            const double d_ab = (a == b) ? 1.0 : 0.0;
            double c[4][4]{};
            double c00 = sigma_perp * d_ab + (sigma_par - sigma_perp) * m[a] * m[b];
            for (int k = 0; k < 3; ++k) {
                c00 += sigma_ahe * d_levi_civita(a, k, b) * m[k];
            }
            c[0][0] = c00;
            for (int s = 0; s < 3; ++s) {
                const double e_abs = d_levi_civita(a, b, s);
                const double pm_d = p_pol * sigma * m[s] * d_ab;
                c[0][1 + s] = 0.5 * (pm_d + theta_sh * sigma * e_abs);
                c[1 + s][0] = pm_d + theta_sh * sigma * e_abs;
                c[1 + s][1 + s] = 0.5 * sigma_s * d_ab;
            }
            const size_t blk_off = t_base + static_cast<size_t>(a * 3 + b) * 16u;
            for (int rc = 0; rc < 4; ++rc) {
                for (int cc = 0; cc < 4; ++cc) {
                    tensors[blk_off + static_cast<size_t>(rc * 4 + cc)] = c[rc][cc];
                }
            }
        }
    }

    const double c_sf = sigma_s * mat.inv_2_lambda_sf_sq;
    const double c_j = (mat.is_magnetic != 0u) ? (sigma_s * mat.inv_2_lambda_j_sq) : 0.0;
    const double c_phi = (mat.is_magnetic != 0u) ? (sigma_s * mat.inv_2_lambda_phi_sq) : 0.0;
    if (c_sf != 0.0 || c_j != 0.0 || c_phi != 0.0) {
        const double vol = cell_volumes[dof];
        double blk[4][4]{};
        for (int r = 0; r < 3; ++r) {
            for (int col = 0; col < 3; ++col) {
                blk[1 + r][1 + col] = ((r == col) ? (c_sf + c_phi) : 0.0) - c_phi * m[r] * m[col];
            }
        }
        blk[1][2] += c_j * m[2];
        blk[1][3] -= c_j * m[1];
        blk[2][1] -= c_j * m[2];
        blk[2][3] += c_j * m[0];
        blk[3][1] += c_j * m[1];
        blk[3][2] -= c_j * m[0];
        const uint32_t d_base = diag_base[dof];
        const uint32_t stride = row_stride[dof];
        for (int rc = 1; rc < 4; ++rc) {
            const size_t row_off = static_cast<size_t>(d_base) + static_cast<size_t>(rc) * stride;
            for (int cc = 1; cc < 4; ++cc) {
                d_atomicAdd_f64(&csr_vals[row_off + cc], vol * blk[rc][cc]);
            }
        }
    }
}

__global__ void tier2_assemble_conformal_faces_kernel(
    uint32_t n_faces,
    const GpuConformalFace *__restrict__ faces,
    const double *__restrict__ tensors,
    double envelope_scale,
    double *__restrict__ csr_vals,
    double *__restrict__ rhs,
    uint32_t *__restrict__ bad_flag)
{
    const uint32_t fi = blockIdx.x * blockDim.x + threadIdx.x;
    if (fi >= n_faces) return;
    const GpuConformalFace f = faces[fi];
    double cnn_l[4][4], cnn_r[4][4];
    d_load_block4(tensors, f.left_dof, static_cast<int>(f.axis), static_cast<int>(f.axis), cnn_l);
    d_load_block4(tensors, f.right_dof, static_cast<int>(f.axis), static_cast<int>(f.axis), cnn_r);
    double inv_l[4][4], inv_r[4][4], denom[4][4], inv_denom[4][4], tmp4[4][4], k_nn[4][4];
    if (!d_inverse4(cnn_l, inv_l) || !d_inverse4(cnn_r, inv_r)) {
        atomicOr(bad_flag, 2u);
        return;
    }
    for (int r = 0; r < 4; ++r) {
        for (int c = 0; c < 4; ++c) {
            denom[r][c] = f.half_left_m * cnn_r[r][c] + f.half_right_m * cnn_l[r][c];
        }
    }
    if (!d_inverse4(denom, inv_denom)) {
        atomicOr(bad_flag, 2u);
        return;
    }
    d_multiply4(inv_denom, cnn_r, tmp4);
    d_multiply4(cnn_l, tmp4, k_nn);
    double w_l[4][4], w_r[4][4];
    d_multiply4(k_nn, inv_l, w_l);
    d_multiply4(k_nn, inv_r, w_r);
    for (int r = 0; r < 4; ++r) {
        for (int c = 0; c < 4; ++c) {
            w_l[r][c] *= f.half_left_m;
            w_r[r][c] *= f.half_right_m;
        }
    }

    d_atomic_add_block4(csr_vals, f.base_ll, f.stride_l, k_nn, +f.area_m2);
    d_atomic_add_block4(csr_vals, f.base_rr, f.stride_r, k_nn, +f.area_m2);
    d_atomic_add_block4(csr_vals, f.base_lr, f.stride_l, k_nn, -f.area_m2);
    d_atomic_add_block4(csr_vals, f.base_rl, f.stride_r, k_nn, -f.area_m2);

    int t_idx = 0;
    for (int b = 0; b < 3; ++b) {
        if (b == static_cast<int>(f.axis)) continue;
        double cab_l[4][4], cab_r[4][4], wc_l[4][4], wc_r[4][4];
        d_load_block4(tensors, f.left_dof, static_cast<int>(f.axis), b, cab_l);
        d_load_block4(tensors, f.right_dof, static_cast<int>(f.axis), b, cab_r);
        d_multiply4(w_l, cab_l, wc_l);
        d_multiply4(w_r, cab_r, wc_r);
        for (int side = 0; side < 2; ++side) {
            const GpuDerivStencil &st = (side == 0) ? f.left_trans[t_idx] : f.right_trans[t_idx];
            const double (*wc)[4] = (side == 0) ? wc_l : wc_r;
            for (int cc = 0; cc < 4; ++cc) {
                const uint32_t cnt = (cc == 0) ? st.charge_count : st.spin_count;
                const GpuStencilTerm *terms = (cc == 0) ? st.charge_terms : st.spin_terms;
                for (uint32_t k = 0; k < cnt; ++k) {
                    const GpuStencilTerm &tm = terms[k];
                    for (int rc = 0; rc < 4; ++rc) {
                        const double val = wc[rc][cc] * tm.weight * f.area_m2;
                        if (val != 0.0) {
                            d_atomicAdd_f64(
                                &csr_vals[static_cast<size_t>(tm.left_base) + static_cast<size_t>(rc) * tm.left_stride + cc],
                                -val);
                            d_atomicAdd_f64(
                                &csr_vals[static_cast<size_t>(tm.right_base) + static_cast<size_t>(rc) * tm.right_stride + cc],
                                +val);
                        }
                    }
                }
                if (cc == 0 && st.const_charge != 0.0) {
                    const double c_val = st.const_charge * envelope_scale * f.area_m2;
                    for (int rc = 0; rc < 4; ++rc) {
                        const double d_rhs = wc[rc][0] * c_val;
                        if (d_rhs != 0.0) {
                            d_atomicAdd_f64(&rhs[static_cast<size_t>(f.left_dof) * 4u + rc], +d_rhs);
                            d_atomicAdd_f64(&rhs[static_cast<size_t>(f.right_dof) * 4u + rc], -d_rhs);
                        }
                    }
                }
            }
        }
        ++t_idx;
    }
}

__global__ void tier2_assemble_mixing_pairs_kernel(
    uint32_t n_pairs,
    const GpuMixingPair *__restrict__ pairs,
    const double *__restrict__ m_active,
    double *__restrict__ csr_vals)
{
    const uint32_t pi = blockIdx.x * blockDim.x + threadIdx.x;
    if (pi >= n_pairs) return;
    const GpuMixingPair p = pairs[pi];
    const double mq[3]{
        m_active[static_cast<size_t>(p.v_dof) * 3u + 0u],
        m_active[static_cast<size_t>(p.v_dof) * 3u + 1u],
        m_active[static_cast<size_t>(p.v_dof) * 3u + 2u],
    };
    double b_nn[4][4]{}, b_nf[4][4]{}, b_fn[4][4]{}, b_ff[4][4]{};
    b_nn[0][0] = p.g_sum;
    b_nf[0][0] = -p.g_sum;
    b_fn[0][0] = -p.g_sum;
    b_ff[0][0] = p.g_sum;
    for (int a = 0; a < 3; ++a) {
        b_nn[0][1 + a] = 0.5 * p.g_diff * mq[a];
        b_nf[0][1 + a] = -0.5 * p.g_diff * mq[a];
        b_fn[0][1 + a] = -0.5 * p.g_diff * mq[a];
        b_ff[0][1 + a] = 0.5 * p.g_diff * mq[a];

        b_nn[1 + a][0] = p.g_diff * mq[a];
        b_nf[1 + a][0] = -p.g_diff * mq[a];
        b_fn[1 + a][0] = -p.g_diff * mq[a];
        b_ff[1 + a][0] = p.g_diff * mq[a];

        for (int b = 0; b < 3; ++b) {
            const double d_ab = (a == b) ? 1.0 : 0.0;
            const double p_par = 0.5 * p.g_sum * mq[a] * mq[b];
            const double p_perp_sym = p.g_r * (d_ab - mq[a] * mq[b]);
            double p_perp_skew = 0.0;
            for (int c = 0; c < 3; ++c) {
                p_perp_skew += p.g_i * d_levi_civita(a, b, c) * mq[c];
            }
            const double q_abs = p_perp_sym + p_perp_skew;
            b_nn[1 + a][1 + b] = p_par + q_abs + p.s_nn * d_ab;
            b_nf[1 + a][1 + b] = -p_par - q_abs + p.s_nf * d_ab;
            b_fn[1 + a][1 + b] = -p_par + p.s_nf * d_ab;
            b_ff[1 + a][1 + b] = p_par + p.s_ff * d_ab;
        }
    }
    d_atomic_add_block4(csr_vals, p.base_nn, p.stride_n, b_nn, p.area_m2);
    d_atomic_add_block4(csr_vals, p.base_nf, p.stride_n, b_nf, p.area_m2);
    d_atomic_add_block4(csr_vals, p.base_fn, p.stride_f, b_fn, p.area_m2);
    d_atomic_add_block4(csr_vals, p.base_ff, p.stride_f, b_ff, p.area_m2);
}

__global__ void tier2_assemble_tunnel_pairs_kernel(
    uint32_t n_pairs,
    const GpuTunnelPair *__restrict__ pairs,
    const double *__restrict__ m_active,
    double *__restrict__ csr_vals)
{
    const uint32_t pi = blockIdx.x * blockDim.x + threadIdx.x;
    if (pi >= n_pairs) return;
    const GpuTunnelPair p = pairs[pi];
    const double m_rl[3]{
        m_active[static_cast<size_t>(p.u_dof) * 3u + 0u],
        m_active[static_cast<size_t>(p.u_dof) * 3u + 1u],
        m_active[static_cast<size_t>(p.u_dof) * 3u + 2u],
    };
    const double m_fl[3]{
        m_active[static_cast<size_t>(p.v_dof) * 3u + 0u],
        m_active[static_cast<size_t>(p.v_dof) * 3u + 1u],
        m_active[static_cast<size_t>(p.v_dof) * 3u + 2u],
    };
    double cos_th = m_rl[0] * m_fl[0] + m_rl[1] * m_fl[1] + m_rl[2] * m_fl[2];
    cos_th = fmax(-1.0, fmin(1.0, cos_th));
    const double g_eff = 0.5 * (p.g_p_spm2 + p.g_ap_spm2) +
                         0.5 * (p.g_p_spm2 - p.g_ap_spm2) * cos_th;
    double b_mm[4][4]{}, b_mp[4][4]{}, b_pm[4][4]{}, b_pp[4][4]{};
    b_mm[0][0] = g_eff;
    b_mp[0][0] = -g_eff;
    b_pm[0][0] = -g_eff;
    b_pp[0][0] = g_eff;
    if (p.spin_coupling_mode == FULLMAG_FDM_TIER2_TUNNEL_SPIN_POLARIZED) {
        const double pt = p.polarization_t;
        for (int a = 0; a < 3; ++a) {
            b_mm[0][1 + a] = 0.5 * pt * g_eff * m_rl[a];
            b_mp[0][1 + a] = -0.5 * pt * g_eff * m_rl[a];
            b_pm[0][1 + a] = -0.5 * pt * g_eff * m_rl[a];
            b_pp[0][1 + a] = 0.5 * pt * g_eff * m_rl[a];

            b_mm[1 + a][0] = pt * g_eff * m_rl[a];
            b_mp[1 + a][0] = -pt * g_eff * m_rl[a];
            b_pm[1 + a][0] = -pt * g_eff * m_rl[a];
            b_pp[1 + a][0] = pt * g_eff * m_rl[a];

            b_mm[1 + a][1 + a] = 0.5 * g_eff;
            b_mp[1 + a][1 + a] = -0.5 * g_eff;
            b_pm[1 + a][1 + a] = -0.5 * g_eff;
            b_pp[1 + a][1 + a] = 0.5 * g_eff;
        }
    }
    d_atomic_add_block4(csr_vals, p.base_mm, p.stride_m, b_mm, p.area_m2);
    d_atomic_add_block4(csr_vals, p.base_mp, p.stride_m, b_mp, p.area_m2);
    d_atomic_add_block4(csr_vals, p.base_pm, p.stride_p, b_pm, p.area_m2);
    d_atomic_add_block4(csr_vals, p.base_pp, p.stride_p, b_pp, p.area_m2);
}

__global__ void tier2_assemble_boundary_faces_kernel(
    uint32_t n_faces,
    const GpuBoundaryFace *__restrict__ faces,
    const double *__restrict__ tensors,
    double envelope_scale,
    double *__restrict__ csr_vals,
    double *__restrict__ rhs)
{
    const uint32_t bi = blockIdx.x * blockDim.x + threadIdx.x;
    if (bi >= n_faces) return;
    const GpuBoundaryFace bf = faces[bi];
    double cnn[4][4];
    d_load_block4(tensors, bf.dof, static_cast<int>(bf.axis), static_cast<int>(bf.axis), cnn);
    const double inv_d = 1.0 / bf.half_thickness_m;
    const double sign = (bf.positive_face != 0u) ? 1.0 : -1.0;

    bool active_comp[4]{false, false, false, false};
    double u_b[4]{0.0, 0.0, 0.0, 0.0};
    if (bf.has_charge != 0u) {
        active_comp[0] = true;
        u_b[0] = envelope_scale * bf.charge_v;
    }
    if (bf.has_spin != 0u) {
        active_comp[1] = true;
        active_comp[2] = true;
        active_comp[3] = true;
        u_b[1] = envelope_scale * bf.spin_mu[0];
        u_b[2] = envelope_scale * bf.spin_mu[1];
        u_b[3] = envelope_scale * bf.spin_mu[2];
    }

    double diag_b[4][4]{};
    const bool spin_all_bc = active_comp[1];
    for (int rc = 0; rc < 4; ++rc) {
        if (!active_comp[rc]) continue;
        for (int cc = 0; cc < 4; ++cc) {
            if (cc == 0 && active_comp[0]) {
                const double coeff = bf.area_m2 * cnn[rc][0] * inv_d;
                diag_b[rc][0] += coeff;
                d_atomicAdd_f64(&rhs[static_cast<size_t>(bf.dof) * 4u + rc], coeff * u_b[0]);
            } else if (cc >= 1 && spin_all_bc) {
                const double coeff = bf.area_m2 * cnn[rc][cc] * inv_d;
                diag_b[rc][cc] += coeff;
                d_atomicAdd_f64(&rhs[static_cast<size_t>(bf.dof) * 4u + rc], coeff * u_b[cc]);
            } else if (cnn[rc][cc] != 0.0) {
                const GpuDerivStencil &st = bf.all_derivs[bf.axis];
                const uint32_t cnt = (cc == 0) ? st.charge_count : st.spin_count;
                const GpuStencilTerm *terms = (cc == 0) ? st.charge_terms : st.spin_terms;
                for (uint32_t k = 0; k < cnt; ++k) {
                    const GpuStencilTerm &tm = terms[k];
                    const double v = -sign * bf.area_m2 * cnn[rc][cc] * tm.weight;
                    if (v != 0.0) {
                        d_atomicAdd_f64(
                            &csr_vals[static_cast<size_t>(tm.left_base) + static_cast<size_t>(rc) * tm.left_stride + cc],
                            v);
                    }
                }
                if (cc == 0 && st.const_charge != 0.0) {
                    d_atomicAdd_f64(
                        &rhs[static_cast<size_t>(bf.dof) * 4u + rc],
                        sign * bf.area_m2 * cnn[rc][0] * st.const_charge * envelope_scale);
                }
            }
        }
        for (int b = 0; b < 3; ++b) {
            if (b == static_cast<int>(bf.axis)) continue;
            double c_ab[4][4];
            d_load_block4(tensors, bf.dof, static_cast<int>(bf.axis), b, c_ab);
            const GpuDerivStencil &st = bf.all_derivs[b];
            for (int cc = 0; cc < 4; ++cc) {
                if (c_ab[rc][cc] == 0.0) continue;
                const uint32_t cnt = (cc == 0) ? st.charge_count : st.spin_count;
                const GpuStencilTerm *terms = (cc == 0) ? st.charge_terms : st.spin_terms;
                for (uint32_t k = 0; k < cnt; ++k) {
                    const GpuStencilTerm &tm = terms[k];
                    const double v = -sign * bf.area_m2 * c_ab[rc][cc] * tm.weight;
                    if (v != 0.0) {
                        d_atomicAdd_f64(
                            &csr_vals[static_cast<size_t>(tm.left_base) + static_cast<size_t>(rc) * tm.left_stride + cc],
                            v);
                    }
                }
                if (cc == 0 && st.const_charge != 0.0) {
                    d_atomicAdd_f64(
                        &rhs[static_cast<size_t>(bf.dof) * 4u + rc],
                        sign * bf.area_m2 * c_ab[rc][0] * st.const_charge * envelope_scale);
                }
            }
        }
    }
    d_atomic_add_block4(csr_vals, bf.diag_base, bf.row_stride, diag_b, 1.0);
}

__global__ void tier2_eval_bulk_torque_kernel(
    uint32_t n_active,
    const fullmag_fdm_tier2_cell_material_v1 *__restrict__ materials,
    const double *__restrict__ m_active,
    const double *__restrict__ solution,
    double prefactor,
    double *__restrict__ torque_g_active)
{
    const uint32_t dof = blockIdx.x * blockDim.x + threadIdx.x;
    if (dof >= n_active) return;
    const auto mat = materials[dof];
    double out[3]{0.0, 0.0, 0.0};
    if (mat.is_torque_target != 0u && mat.is_magnetic != 0u) {
        const double c_j = mat.sigma_s_spm * mat.inv_2_lambda_j_sq;
        const double c_phi = mat.sigma_s_spm * mat.inv_2_lambda_phi_sq;
        if (c_j != 0.0 || c_phi != 0.0) {
            const double m[3]{
                m_active[static_cast<size_t>(dof) * 3u + 0u],
                m_active[static_cast<size_t>(dof) * 3u + 1u],
                m_active[static_cast<size_t>(dof) * 3u + 2u],
            };
            const double mu[3]{
                solution[static_cast<size_t>(dof) * 4u + 1u],
                solution[static_cast<size_t>(dof) * 4u + 2u],
                solution[static_cast<size_t>(dof) * 4u + 3u],
            };
            const double muxm[3]{
                mu[1] * m[2] - mu[2] * m[1],
                mu[2] * m[0] - mu[0] * m[2],
                mu[0] * m[1] - mu[1] * m[0],
            };
            const double mxmuxm[3]{
                m[1] * muxm[2] - m[2] * muxm[1],
                m[2] * muxm[0] - m[0] * muxm[2],
                m[0] * muxm[1] - m[1] * muxm[0],
            };
            const double factor = prefactor / mat.ms_apm;
            for (int c = 0; c < 3; ++c) {
                out[c] = factor * (c_j * muxm[c] + c_phi * mxmuxm[c]);
            }
        }
    }
    torque_g_active[static_cast<size_t>(dof) * 3u + 0u] = out[0];
    torque_g_active[static_cast<size_t>(dof) * 3u + 1u] = out[1];
    torque_g_active[static_cast<size_t>(dof) * 3u + 2u] = out[2];
}

__global__ void tier2_add_mixing_torque_kernel(
    uint32_t n_pairs,
    const GpuMixingPair *__restrict__ pairs,
    const fullmag_fdm_tier2_cell_material_v1 *__restrict__ materials,
    const double *__restrict__ cell_volumes,
    const double *__restrict__ m_active,
    const double *__restrict__ solution,
    double prefactor,
    double *__restrict__ torque_g_active)
{
    const uint32_t pi = blockIdx.x * blockDim.x + threadIdx.x;
    if (pi >= n_pairs) return;
    const GpuMixingPair p = pairs[pi];
    if (p.is_torque_target_f == 0u) return;
    const auto mat_f = materials[p.v_dof];
    if (mat_f.is_torque_target == 0u || mat_f.is_magnetic == 0u) return;
    const double vol_f = cell_volumes[p.v_dof];
    const double mq[3]{
        m_active[static_cast<size_t>(p.v_dof) * 3u + 0u],
        m_active[static_cast<size_t>(p.v_dof) * 3u + 1u],
        m_active[static_cast<size_t>(p.v_dof) * 3u + 2u],
    };
    const double dmu[3]{
        solution[static_cast<size_t>(p.u_dof) * 4u + 1u] - solution[static_cast<size_t>(p.v_dof) * 4u + 1u],
        solution[static_cast<size_t>(p.u_dof) * 4u + 2u] - solution[static_cast<size_t>(p.v_dof) * 4u + 2u],
        solution[static_cast<size_t>(p.u_dof) * 4u + 3u] - solution[static_cast<size_t>(p.v_dof) * 4u + 3u],
    };
    const double dmuxm[3]{
        dmu[1] * mq[2] - dmu[2] * mq[1],
        dmu[2] * mq[0] - dmu[0] * mq[2],
        dmu[0] * mq[1] - dmu[1] * mq[0],
    };
    const double mxdmuxm[3]{
        mq[1] * dmuxm[2] - mq[2] * dmuxm[1],
        mq[2] * dmuxm[0] - mq[0] * dmuxm[2],
        mq[0] * dmuxm[1] - mq[1] * dmuxm[0],
    };
    const double factor = (prefactor / mat_f.ms_apm) * (p.area_m2 / vol_f);
    for (int c = 0; c < 3; ++c) {
        const double abs_perp_c = p.g_r * mxdmuxm[c] + p.g_i * dmuxm[c];
        d_atomicAdd_f64(&torque_g_active[static_cast<size_t>(p.v_dof) * 3u + c], factor * abs_perp_c);
    }
}

__global__ void tier2_scatter_torque_to_layers_kernel(
    uint32_t n_active,
    const fullmag_fdm_tier2_cell_material_v1 *__restrict__ materials,
    const uint32_t *__restrict__ dof_mag_layer,
    const uint32_t *__restrict__ dof_local_cell,
    const double *__restrict__ torque_g_active,
    double *const *__restrict__ mag_tx,
    double *const *__restrict__ mag_ty,
    double *const *__restrict__ mag_tz)
{
    const uint32_t dof = blockIdx.x * blockDim.x + threadIdx.x;
    if (dof >= n_active) return;
    const auto mat = materials[dof];
    if (mat.is_magnetic == 0u) return;
    const uint32_t ml = dof_mag_layer[dof];
    const uint32_t cid = dof_local_cell[dof];
    const double tx = (mat.is_torque_target != 0u) ? torque_g_active[static_cast<size_t>(dof) * 3u + 0u] : 0.0;
    const double ty = (mat.is_torque_target != 0u) ? torque_g_active[static_cast<size_t>(dof) * 3u + 1u] : 0.0;
    const double tz = (mat.is_torque_target != 0u) ? torque_g_active[static_cast<size_t>(dof) * 3u + 2u] : 0.0;
    mag_tx[ml][cid] = tx;
    mag_ty[ml][cid] = ty;
    mag_tz[ml][cid] = tz;
}

bool compute_host_diagnostics_from_device(
    Context &ctx,
    Tier2MultilayerTransportState &st,
    double *out_potential_v,
    uint64_t potential_len,
    double *out_mu_s_xyz,
    uint64_t mu_s_len,
    double *out_torque_g_xyz,
    uint64_t torque_len,
    fullmag_fdm_tier2_interface_obs_v1 *out_iface_obs,
    uint64_t iface_obs_len,
    fullmag_fdm_tier2_telemetry_v1 *out_telemetry)
{
    const cudaStream_t stream = context_compute_stream(ctx);
    if (cudaStreamSynchronize(stream) != cudaSuccess) {
        ctx.last_error = "tier2 cudaStreamSynchronize failed during diagnostics";
        return false;
    }

    uint32_t bad_flag = 0u;
    int info = 0;
    size_t written = 0u;
    if (fullmag_fdm_receipt_cuda_memcpy(ctx, &bad_flag, st.d_bad_flag, sizeof(uint32_t), cudaMemcpyDeviceToHost) != cudaSuccess ||
        !tier2_cudss_ok(ctx, cudssDataGet(st.cudss_handle, st.cudss_data, CUDSS_DATA_INFO, &info, sizeof(info), &written), "CUDSS_DATA_INFO")) {
        return false;
    }
    if ((bad_flag & 1u) != 0u) {
        ctx.last_error = "FDM GPU Tier-2 encountered zero or non-finite magnetization";
        return false;
    }
    if ((bad_flag & 2u) != 0u) {
        ctx.last_error = "FDM GPU Tier-2 encountered singular constitutive normal block or harmonic denominator";
        return false;
    }
    if (info != 0) {
        ctx.last_error = "FDM GPU Tier-2 cuDSS LU factorization reported singular/error info=" + std::to_string(info);
        return false;
    }

    const size_t n_scalar = static_cast<size_t>(st.n_active) * 4u;
    std::vector<double> csr_vals(st.nnz_scalar, 0.0);
    std::vector<double> rhs(n_scalar, 0.0);
    std::vector<double> sol(n_scalar, 0.0);
    std::vector<double> m_active(static_cast<size_t>(st.n_active) * 3u, 0.0);
    std::vector<double> tg_active(static_cast<size_t>(st.n_active) * 3u, 0.0);

    if (fullmag_fdm_receipt_cuda_memcpy(ctx, csr_vals.data(), st.d_csr_vals, st.nnz_scalar * sizeof(double), cudaMemcpyDeviceToHost) != cudaSuccess ||
        fullmag_fdm_receipt_cuda_memcpy(ctx, rhs.data(), st.d_rhs, n_scalar * sizeof(double), cudaMemcpyDeviceToHost) != cudaSuccess ||
        fullmag_fdm_receipt_cuda_memcpy(ctx, sol.data(), st.d_solution, n_scalar * sizeof(double), cudaMemcpyDeviceToHost) != cudaSuccess ||
        fullmag_fdm_receipt_cuda_memcpy(ctx, m_active.data(), st.d_m_active, m_active.size() * sizeof(double), cudaMemcpyDeviceToHost) != cudaSuccess ||
        fullmag_fdm_receipt_cuda_memcpy(ctx, tg_active.data(), st.d_torque_g_active, tg_active.size() * sizeof(double), cudaMemcpyDeviceToHost) != cudaSuccess) {
        ctx.last_error = "tier2 D2H observation copy failed";
        return false;
    }

    for (double v : sol) {
        if (!std::isfinite(v)) {
            ctx.last_error = "FDM GPU Tier-2 solution contains non-finite entries";
            return false;
        }
    }

    // True CSR unpreconditioned residual
    double res_sq = 0.0;
    double rhs_sq = 0.0;
    for (size_t r = 0; r < n_scalar; ++r) {
        double ax = 0.0;
        for (int32_t idx = st.scalar_row_ptr[r]; idx < st.scalar_row_ptr[r + 1]; ++idx) {
            ax += csr_vals[idx] * sol[st.scalar_col_idx[idx]];
        }
        const double d = rhs[r] - ax;
        res_sq += d * d;
        rhs_sq += rhs[r] * rhs[r];
    }
    const double rel_res = std::sqrt(res_sq) / std::max(std::sqrt(rhs_sq), kTier2SmallDenom);
    if (!std::isfinite(rel_res) || rel_res > st.linear_rel_tol) {
        ctx.last_error = "FDM GPU Tier-2 cuDSS residual exceeded linear_rel_tol: rel_res=" + std::to_string(rel_res);
        return false;
    }

    // Build cell tensors on host for boundary current check (observation cadence only)
    auto eval_tensor = [&](uint32_t dof, int axis, int b) -> std::array<std::array<double, 4>, 4> {
        const auto &mat = st.active_materials[dof];
        const std::array<double, 3> m{
            m_active[static_cast<size_t>(dof) * 3u + 0u],
            m_active[static_cast<size_t>(dof) * 3u + 1u],
            m_active[static_cast<size_t>(dof) * 3u + 2u],
        };
        const double sigma = mat.sigma_spm;
        const double sigma_par = mat.sigma_parallel_spm;
        const double sigma_perp = mat.sigma_perpendicular_spm;
        const double sigma_ahe = (mat.is_magnetic != 0u) ? mat.sigma_ahe_spm : 0.0;
        const double sigma_s = mat.sigma_s_spm;
        const double p_pol = (mat.is_magnetic != 0u) ? mat.polarization_p : 0.0;
        const double theta_sh = mat.theta_sh;
        const double d_ab = (axis == b) ? 1.0 : 0.0;
        std::array<std::array<double, 4>, 4> blk{};
        double c00 = sigma_perp * d_ab + (sigma_par - sigma_perp) * m[axis] * m[b];
        for (int k = 0; k < 3; ++k) {
            c00 += sigma_ahe * host_levi_civita(axis, k, b) * m[k];
        }
        blk[0][0] = c00;
        for (int s = 0; s < 3; ++s) {
            const double e_abs = host_levi_civita(axis, b, s);
            const double pm_d = p_pol * sigma * m[s] * d_ab;
            blk[0][1 + s] = 0.5 * (pm_d + theta_sh * sigma * e_abs);
            blk[1 + s][0] = pm_d + theta_sh * sigma * e_abs;
            blk[1 + s][1 + s] = 0.5 * sigma_s * d_ab;
        }
        return blk;
    };

    auto eval_host_stencil = [&](const HostDerivStencil &st_h, bool is_charge, int comp) -> double {
        double acc = is_charge ? (st_h.const_charge * st.last_envelope_scale) : 0.0;
        const uint32_t cnt = is_charge ? st_h.charge_count : st_h.spin_count;
        const uint32_t *dofs = is_charge ? st_h.charge_dof : st_h.spin_dof;
        const double *wts = is_charge ? st_h.charge_weight : st_h.spin_weight;
        for (uint32_t k = 0; k < cnt; ++k) {
            acc += wts[k] * sol[static_cast<size_t>(dofs[k]) * 4u + comp];
        }
        return acc;
    };

    double total_charge_current_a = 0.0;
    for (const auto &bf : st.host_boundary_faces) {
        if (bf.has_charge == 0u) continue;
        const double v_bc = st.last_envelope_scale * bf.charge_v;
        if (bf.charge_v > st.v_mid_charge_dirichlet ||
            std::fabs(st.v_max_charge_dirichlet - st.v_mid_charge_dirichlet) <= 1.0e-30) {
            const auto cnn = eval_tensor(bf.dof, static_cast<int>(bf.axis), static_cast<int>(bf.axis));
            const double sign = (bf.positive_face != 0u) ? 1.0 : -1.0;
            const double u_i[4]{
                sol[static_cast<size_t>(bf.dof) * 4u + 0u],
                sol[static_cast<size_t>(bf.dof) * 4u + 1u],
                sol[static_cast<size_t>(bf.dof) * 4u + 2u],
                sol[static_cast<size_t>(bf.dof) * 4u + 3u],
            };
            double u_b[4]{v_bc, 0.0, 0.0, 0.0};
            if (bf.has_spin != 0u) {
                u_b[1] = st.last_envelope_scale * bf.spin_mu[0];
                u_b[2] = st.last_envelope_scale * bf.spin_mu[1];
                u_b[3] = st.last_envelope_scale * bf.spin_mu[2];
            }
            double flux_out = 0.0;
            for (int cc = 0; cc < 4; ++cc) {
                if (cc == 0 || bf.has_spin != 0u) {
                    flux_out += bf.area_m2 * cnn[0][cc] * (u_i[cc] - u_b[cc]) / bf.half_thickness_m;
                } else if (cnn[0][cc] != 0.0) {
                    const double dn = eval_host_stencil(bf.trans_derivs[bf.axis], false, cc);
                    flux_out -= sign * bf.area_m2 * cnn[0][cc] * dn;
                }
            }
            for (int b = 0; b < 3; ++b) {
                if (b == static_cast<int>(bf.axis)) continue;
                const auto cab = eval_tensor(bf.dof, static_cast<int>(bf.axis), b);
                for (int cc = 0; cc < 4; ++cc) {
                    if (cab[0][cc] != 0.0) {
                        const double db = eval_host_stencil(bf.trans_derivs[b], cc == 0, cc);
                        flux_out -= sign * bf.area_m2 * cab[0][cc] * db;
                    }
                }
            }
            total_charge_current_a += -flux_out;
        }
    }

    const double prefactor = -(st.gamma_e_rad_per_s_t * kTier2HbarJs) / (2.0 * kTier2ElementaryChargeC);
    std::array<double, 3> integral_wt{0.0, 0.0, 0.0};
    std::array<double, 3> integral_expected_wt{0.0, 0.0, 0.0};
    double abs_wt_scale = 0.0;
    double max_torque_sq = 0.0;

    for (uint32_t dof = 0; dof < st.n_active; ++dof) {
        const auto &mat = st.active_materials[dof];
        if (mat.is_magnetic == 0u || mat.is_torque_target == 0u) continue;
        const double vol = st.cell_volumes_m3[dof];
        const double w_vol = mat.ms_apm * vol;
        const double tx = tg_active[static_cast<size_t>(dof) * 3u + 0u];
        const double ty = tg_active[static_cast<size_t>(dof) * 3u + 1u];
        const double tz = tg_active[static_cast<size_t>(dof) * 3u + 2u];
        const double tg_sq = tx * tx + ty * ty + tz * tz;
        max_torque_sq = std::max(max_torque_sq, tg_sq);
        abs_wt_scale += w_vol * std::sqrt(tg_sq);
        integral_wt[0] += w_vol * tx;
        integral_wt[1] += w_vol * ty;
        integral_wt[2] += w_vol * tz;

        const double c_j = mat.sigma_s_spm * mat.inv_2_lambda_j_sq;
        const double c_phi = mat.sigma_s_spm * mat.inv_2_lambda_phi_sq;
        if (c_j != 0.0 || c_phi != 0.0) {
            const std::array<double, 3> m{
                m_active[static_cast<size_t>(dof) * 3u + 0u],
                m_active[static_cast<size_t>(dof) * 3u + 1u],
                m_active[static_cast<size_t>(dof) * 3u + 2u],
            };
            const std::array<double, 3> mu{
                sol[static_cast<size_t>(dof) * 4u + 1u],
                sol[static_cast<size_t>(dof) * 4u + 2u],
                sol[static_cast<size_t>(dof) * 4u + 3u],
            };
            const auto muxm = host_cross3(mu, m);
            const auto mxmuxm = host_cross3(m, muxm);
            for (int c = 0; c < 3; ++c) {
                integral_expected_wt[c] += prefactor * vol * (c_j * muxm[c] + c_phi * mxmuxm[c]);
            }
        }
    }

    std::vector<fullmag_fdm_tier2_interface_obs_v1> obs_vec(st.host_mixing_ifaces.size());
    double max_onsager_asym = 0.0;
    double max_sml_err = 0.0;
    double total_sml_power = 0.0;

    for (size_t mi = 0; mi < st.host_mixing_ifaces.size(); ++mi) {
        const auto &ms = st.host_mixing_ifaces[mi];
        auto &obs = obs_vec[mi];
        std::memset(&obs, 0, sizeof(obs));
        const double g_sum = ms.g_up + ms.g_down;
        const double g_diff = ms.g_up - ms.g_down;
        const double g_tot = (ms.has_sml != 0u) ? (ms.sml_g_n + ms.sml_g_f + ms.sml_g_lattice) : 1.0;
        const double s_nn = (ms.has_sml != 0u) ? (ms.sml_g_n * (ms.sml_g_f + ms.sml_g_lattice) / g_tot) : 0.0;
        const double s_nf = (ms.has_sml != 0u) ? (-ms.sml_g_n * ms.sml_g_f / g_tot) : 0.0;
        const double s_ff = (ms.has_sml != 0u) ? (ms.sml_g_f * (ms.sml_g_n + ms.sml_g_lattice) / g_tot) : 0.0;

        for (size_t p = 0; p < ms.n_dofs.size(); ++p) {
            const uint32_t u = ms.n_dofs[p];
            const uint32_t v = ms.f_dofs[p];
            const double area = ms.areas[p];
            const std::array<double, 3> mq{
                m_active[static_cast<size_t>(v) * 3u + 0u],
                m_active[static_cast<size_t>(v) * 3u + 1u],
                m_active[static_cast<size_t>(v) * 3u + 2u],
            };
            double b8[8][8]{};
            b8[0][0] = g_sum; b8[0][4] = -g_sum; b8[4][0] = -g_sum; b8[4][4] = g_sum;
            for (int a = 0; a < 3; ++a) {
                b8[0][1 + a] = 0.5 * g_diff * mq[a];
                b8[0][5 + a] = -0.5 * g_diff * mq[a];
                b8[4][1 + a] = -0.5 * g_diff * mq[a];
                b8[4][5 + a] = 0.5 * g_diff * mq[a];
                b8[1 + a][0] = 0.5 * g_diff * mq[a];
                b8[5 + a][0] = -0.5 * g_diff * mq[a];
                b8[1 + a][4] = -0.5 * g_diff * mq[a];
                b8[5 + a][4] = 0.5 * g_diff * mq[a];
                for (int b = 0; b < 3; ++b) {
                    const double p_ab = 0.25 * g_sum * mq[a] * mq[b];
                    const double d_ab = (a == b) ? 1.0 : 0.0;
                    b8[1 + a][1 + b] = p_ab + 0.5 * s_nn * d_ab;
                    b8[1 + a][5 + b] = -p_ab + 0.5 * s_nf * d_ab;
                    b8[5 + a][1 + b] = -p_ab + 0.5 * s_nf * d_ab;
                    b8[5 + a][5 + b] = p_ab + 0.5 * s_ff * d_ab;
                }
            }
            double max_entry = 1.0e-30;
            double max_asym = 0.0;
            for (int r = 0; r < 8; ++r) {
                for (int c = 0; c < 8; ++c) {
                    max_entry = std::max(max_entry, std::fabs(b8[r][c]));
                    max_asym = std::max(max_asym, std::fabs(b8[r][c] - b8[c][r]));
                }
            }
            obs.onsager_matrix_asymmetry = std::max(obs.onsager_matrix_asymmetry, max_asym / max_entry);

            const double vn = sol[static_cast<size_t>(u) * 4u + 0u];
            const double vf = sol[static_cast<size_t>(v) * 4u + 0u];
            const std::array<double, 3> mu_n{
                sol[static_cast<size_t>(u) * 4u + 1u],
                sol[static_cast<size_t>(u) * 4u + 2u],
                sol[static_cast<size_t>(u) * 4u + 3u],
            };
            const std::array<double, 3> mu_f{
                sol[static_cast<size_t>(v) * 4u + 1u],
                sol[static_cast<size_t>(v) * 4u + 2u],
                sol[static_cast<size_t>(v) * 4u + 3u],
            };
            const double dv = vn - vf;
            const std::array<double, 3> dmu{mu_n[0] - mu_f[0], mu_n[1] - mu_f[1], mu_n[2] - mu_f[2]};
            const double m_dot_dmu = mq[0] * dmu[0] + mq[1] * dmu[1] + mq[2] * dmu[2];

            obs.charge_current_a += area * (g_sum * dv + 0.5 * g_diff * m_dot_dmu);
            const auto dmu_x_m = host_cross3(dmu, mq);
            const auto m_x_dmuxm = host_cross3(mq, dmu_x_m);
            std::array<double, 3> abs_perp{};
            for (int c = 0; c < 3; ++c) {
                abs_perp[c] = ms.g_r * m_x_dmuxm[c] + ms.g_i * dmu_x_m[c];
            }
            std::array<double, 3> q_nr{}, q_fr{}, q_rl{};
            double p_surf = 0.0;
            if (ms.has_sml != 0u) {
                for (int c = 0; c < 3; ++c) {
                    const double mu_res = (ms.sml_g_n * mu_n[c] + ms.sml_g_f * mu_f[c]) / g_tot;
                    q_nr[c] = ms.sml_g_n * (mu_n[c] - mu_res);
                    q_fr[c] = ms.sml_g_f * (mu_f[c] - mu_res);
                    q_rl[c] = ms.sml_g_lattice * mu_res;
                    const double dn = mu_n[c] - mu_res;
                    const double df = mu_f[c] - mu_res;
                    p_surf += 0.5 * (ms.sml_g_n * dn * dn + ms.sml_g_f * df * df + ms.sml_g_lattice * mu_res * mu_res);
                }
            }
            for (int c = 0; c < 3; ++c) {
                const double inc = g_diff * dv * mq[c];
                const double back = 0.5 * g_sum * m_dot_dmu * mq[c];
                const double q_out = inc + back + abs_perp[c] + q_nr[c];
                const double q_to = inc + back - q_fr[c];
                obs.incoming_longitudinal_a[c] += area * inc;
                obs.backflow_longitudinal_a[c] += area * back;
                obs.absorbed_transverse_a[c] += area * abs_perp[c];
                obs.normal_to_reservoir_a[c] += area * q_nr[c];
                obs.ferromagnet_to_reservoir_a[c] += area * q_fr[c];
                obs.reservoir_to_lattice_a[c] += area * q_rl[c];
                obs.from_side_outgoing_a[c] += area * q_out;
                obs.to_side_transmitted_a[c] += area * q_to;
            }
            obs.sml_surface_power_w += area * p_surf;
            if (ms.is_torque_target_f != 0u && st.active_materials[v].is_torque_target != 0u) {
                for (int c = 0; c < 3; ++c) {
                    integral_expected_wt[c] += prefactor * area * abs_perp[c];
                }
            }
        }
        for (int c = 0; c < 3; ++c) {
            const double err = std::fabs(
                obs.from_side_outgoing_a[c] -
                (obs.to_side_transmitted_a[c] + obs.absorbed_transverse_a[c] + obs.reservoir_to_lattice_a[c]));
            obs.flux_balance_abs_error_a = std::max(obs.flux_balance_abs_error_a, err);
        }
        max_onsager_asym = std::max(max_onsager_asym, obs.onsager_matrix_asymmetry);
        max_sml_err = std::max(max_sml_err, obs.flux_balance_abs_error_a);
        total_sml_power += obs.sml_surface_power_w;
    }

    const double exp_wt_norm = std::sqrt(
        integral_expected_wt[0] * integral_expected_wt[0] +
        integral_expected_wt[1] * integral_expected_wt[1] +
        integral_expected_wt[2] * integral_expected_wt[2]);
    const double diff_wt_norm = std::sqrt(
        (integral_wt[0] - integral_expected_wt[0]) * (integral_wt[0] - integral_expected_wt[0]) +
        (integral_wt[1] - integral_expected_wt[1]) * (integral_wt[1] - integral_expected_wt[1]) +
        (integral_wt[2] - integral_expected_wt[2]) * (integral_wt[2] - integral_expected_wt[2]));
    const double torque_balance_rel_error =
        diff_wt_norm / std::max(std::max(exp_wt_norm, abs_wt_scale), kTier2SmallDenom);

    if (out_potential_v != nullptr) {
        if (potential_len != st.total_layer_cells) {
            ctx.last_error = "tier2 out_potential_v length mismatch";
            return false;
        }
        std::fill_n(out_potential_v, potential_len, 0.0);
        std::vector<uint64_t> layer_offsets(st.layer_cell_counts.size(), 0u);
        for (size_t i = 1; i < st.layer_cell_counts.size(); ++i) {
            layer_offsets[i] = layer_offsets[i - 1] + st.layer_cell_counts[i - 1];
        }
        for (uint32_t dof = 0; dof < st.n_active; ++dof) {
            const size_t dst = layer_offsets[st.dof_layer_index[dof]] + st.dof_local_cell_id[dof];
            out_potential_v[dst] = sol[static_cast<size_t>(dof) * 4u + 0u];
        }
    }

    if (out_mu_s_xyz != nullptr) {
        if (mu_s_len != 3u * st.total_layer_cells) {
            ctx.last_error = "tier2 out_mu_s_xyz length mismatch";
            return false;
        }
        std::fill_n(out_mu_s_xyz, mu_s_len, 0.0);
        std::vector<uint64_t> layer_offsets(st.layer_cell_counts.size(), 0u);
        for (size_t i = 1; i < st.layer_cell_counts.size(); ++i) {
            layer_offsets[i] = layer_offsets[i - 1] + st.layer_cell_counts[i - 1];
        }
        for (uint32_t dof = 0; dof < st.n_active; ++dof) {
            const size_t dst = (layer_offsets[st.dof_layer_index[dof]] + st.dof_local_cell_id[dof]) * 3u;
            out_mu_s_xyz[dst + 0u] = sol[static_cast<size_t>(dof) * 4u + 1u];
            out_mu_s_xyz[dst + 1u] = sol[static_cast<size_t>(dof) * 4u + 2u];
            out_mu_s_xyz[dst + 2u] = sol[static_cast<size_t>(dof) * 4u + 3u];
        }
    }

    if (out_torque_g_xyz != nullptr) {
        if (torque_len != 3u * st.total_mag_cells) {
            ctx.last_error = "tier2 out_torque_g_xyz length mismatch";
            return false;
        }
        std::fill_n(out_torque_g_xyz, torque_len, 0.0);
        std::vector<uint64_t> mag_offsets(st.mag_layer_cell_counts.size(), 0u);
        for (size_t i = 1; i < st.mag_layer_cell_counts.size(); ++i) {
            mag_offsets[i] = mag_offsets[i - 1] + st.mag_layer_cell_counts[i - 1];
        }
        for (uint32_t dof = 0; dof < st.n_active; ++dof) {
            if (st.active_materials[dof].is_magnetic == 0u) continue;
            const uint32_t ml = st.dof_mag_layer_index[dof];
            const size_t dst = (mag_offsets[ml] + st.dof_local_cell_id[dof]) * 3u;
            out_torque_g_xyz[dst + 0u] = tg_active[static_cast<size_t>(dof) * 3u + 0u];
            out_torque_g_xyz[dst + 1u] = tg_active[static_cast<size_t>(dof) * 3u + 1u];
            out_torque_g_xyz[dst + 2u] = tg_active[static_cast<size_t>(dof) * 3u + 2u];
        }
    }

    if (out_iface_obs != nullptr) {
        if (iface_obs_len != obs_vec.size()) {
            ctx.last_error = "tier2 out_iface_obs length mismatch";
            return false;
        }
        if (!obs_vec.empty()) {
            std::memcpy(out_iface_obs, obs_vec.data(), obs_vec.size() * sizeof(fullmag_fdm_tier2_interface_obs_v1));
        }
    }

    if (out_telemetry != nullptr) {
        fullmag_fdm_tier2_telemetry_v1 t{};
        t.prefix = out_telemetry->prefix;
        t.prefix.abi_version = FULLMAG_FDM_MTJ_TIER2_ABI_V1;
        t.prefix.struct_version = FULLMAG_MTJ_STRUCT_VERSION_V1;
        t.prefix.struct_size = sizeof(fullmag_fdm_tier2_telemetry_v1);
        t.solve_count = st.solve_count;
        t.linear_iterations = 1u;
        t.relative_residual = rel_res;
        t.max_onsager_asymmetry = max_onsager_asym;
        t.max_sml_flux_balance_err_a = max_sml_err;
        t.total_sml_power_w = total_sml_power;
        t.total_charge_current_a = total_charge_current_a;
        t.max_torque_per_s = std::sqrt(max_torque_sq);
        t.torque_balance_rel_error = torque_balance_rel_error;
        if (ctx.execution_receipt != nullptr) {
            std::lock_guard<std::mutex> lock(ctx.execution_receipt->accounting_mutex);
            t.warm_step_h2d_bytes = ctx.execution_receipt->hot_loop_full_vector_h2d_bytes;
            t.warm_step_d2h_bytes = ctx.execution_receipt->hot_loop_full_vector_d2h_bytes;
        }
        *out_telemetry = t;
    }

    return true;
}

} // namespace

void context_destroy_multilayer_tier2_transport(Context &ctx) {
    if (ctx.tier2_transport == nullptr) {
        return;
    }
    Tier2MultilayerTransportState *st = ctx.tier2_transport;
    if (st->cudss_sol != nullptr) { cudssMatrixDestroy(st->cudss_sol); st->cudss_sol = nullptr; }
    if (st->cudss_rhs != nullptr) { cudssMatrixDestroy(st->cudss_rhs); st->cudss_rhs = nullptr; }
    if (st->cudss_matrix != nullptr) { cudssMatrixDestroy(st->cudss_matrix); st->cudss_matrix = nullptr; }
    if (st->cudss_data != nullptr) { cudssDataDestroy(st->cudss_handle, st->cudss_data); st->cudss_data = nullptr; }
    if (st->cudss_config != nullptr) { cudssConfigDestroy(st->cudss_config); st->cudss_config = nullptr; }
    if (st->cudss_handle != nullptr) { cudssDestroy(st->cudss_handle); st->cudss_handle = nullptr; }

    tier2_free_dev(ctx, st->d_scalar_row_ptr);
    tier2_free_dev(ctx, st->d_scalar_col_idx);
    tier2_free_dev(ctx, st->d_csr_vals);
    tier2_free_dev(ctx, st->d_rhs);
    tier2_free_dev(ctx, st->d_solution);
    tier2_free_dev(ctx, st->d_m_active);
    tier2_free_dev(ctx, st->d_tensors);
    tier2_free_dev(ctx, st->d_torque_g_active);
    tier2_free_dev(ctx, st->d_bad_flag);
    tier2_free_dev(ctx, st->d_active_materials);
    tier2_free_dev(ctx, st->d_dof_mag_layer);
    tier2_free_dev(ctx, st->d_dof_local_cell);
    tier2_free_dev(ctx, st->d_diag_base);
    tier2_free_dev(ctx, st->d_row_stride);
    tier2_free_dev(ctx, st->d_cell_volumes);
    tier2_free_dev(ctx, st->d_conformal_faces);
    tier2_free_dev(ctx, st->d_mixing_pairs);
    tier2_free_dev(ctx, st->d_tunnel_pairs);
    tier2_free_dev(ctx, st->d_boundary_faces);
    tier2_free_dev(ctx, st->d_mag_mx);
    tier2_free_dev(ctx, st->d_mag_my);
    tier2_free_dev(ctx, st->d_mag_mz);
    tier2_free_dev(ctx, st->d_mag_tx);
    tier2_free_dev(ctx, st->d_mag_ty);
    tier2_free_dev(ctx, st->d_mag_tz);

    delete st;
    ctx.tier2_transport = nullptr;

    if (ctx.mtj_transport == nullptr) {
        for (DeviceMultilayerLayer &layer : ctx.multilayer_layers) {
            tier2_free_dev(ctx, layer.t_mtj.x);
            tier2_free_dev(ctx, layer.t_mtj.y);
            tier2_free_dev(ctx, layer.t_mtj.z);
        }
    }
}

bool context_configure_multilayer_tier2_transport_v1(
    Context &ctx,
    const fullmag_fdm_tier2_transport_desc_v1 *desc,
    bool &out_abi_error)
{
    out_abi_error = false;
    if (!ctx.has_multilayer_plan_v2 || ctx.multilayer_layers.empty() || !ctx.gpu_workspace_setup_complete) {
        ctx.last_error = "set_multilayer_tier2_transport_v1 requires prepared v2 multilayer handle";
        return false;
    }
    if (ctx.precision != FULLMAG_FDM_PRECISION_DOUBLE) {
        ctx.last_error = "set_multilayer_tier2_transport_v1 requires FP64 precision";
        return false;
    }
    if (ctx.accepted_step_pending || ctx.step_count != 0 || ctx.current_time != 0.0) {
        ctx.last_error = "set_multilayer_tier2_transport_v1 must be called before the first step";
        return false;
    }
    if (ctx.mtj_transport != nullptr || ctx.tier2_transport != nullptr) {
        ctx.last_error = "cannot combine Tier-2 spin transport with M1.2 mtj_transport or reconfigure twice";
        return false;
    }
    if (desc == nullptr) {
        out_abi_error = true;
        ctx.last_error = "tier2_transport_desc_v1 pointer is null";
        return false;
    }
    if (desc->prefix.abi_version != FULLMAG_FDM_MTJ_TIER2_ABI_V1 ||
        desc->prefix.struct_version != FULLMAG_MTJ_STRUCT_VERSION_V1 ||
        desc->prefix.struct_size < sizeof(fullmag_fdm_tier2_transport_desc_v1) ||
        desc->prefix.reserved_flags != 0u ||
        desc->prefix.reserved0 != 0u ||
        desc->reserved0 != 0u) {
        out_abi_error = true;
        ctx.last_error = "tier2_transport_desc_v1 ABI prefix mismatch";
        return false;
    }
    if ((desc->prefix.required_features & ~FULLMAG_FDM_TIER2_KNOWN_FEATURES_V1) != 0u) {
        out_abi_error = true;
        ctx.last_error = "tier2_transport_desc_v1 requests unknown feature bits";
        return false;
    }
    if (desc->layer_count == 0u || desc->layers == nullptr ||
        desc->charge_dirichlet_count == 0u || desc->charge_dirichlet_faces == nullptr ||
        !std::isfinite(desc->gamma_e_rad_per_s_t) || !(desc->gamma_e_rad_per_s_t > 0.0) ||
        !std::isfinite(desc->linear_rel_tol) || !(desc->linear_rel_tol > 0.0) ||
        desc->linear_max_iters == 0u) {
        ctx.last_error = "tier2_transport_desc_v1 invalid layer/BC/tolerance configuration";
        return false;
    }
    if (desc->envelope_program_len > 0u) {
        if (desc->envelope_program == nullptr ||
            desc->envelope_program_len > FULLMAG_TIME_EXPRESSION_MAX_WORDS) {
            ctx.last_error = "tier2_transport_desc_v1 invalid envelope_program";
            return false;
        }
        const double t0_val = fullmag_time_expression_eval(desc->envelope_program, desc->envelope_program_len, 0.0);
        if (!std::isfinite(t0_val)) {
            ctx.last_error = "tier2_transport_desc_v1 envelope_program failed validation at t=0";
            return false;
        }
    }

    auto st_ptr = new Tier2MultilayerTransportState();
    Tier2MultilayerTransportState &st = *st_ptr;
    auto fail_setup = [&](const char *msg) {
        if (ctx.last_error.empty() && msg != nullptr) {
            ctx.last_error = msg;
        }
        ctx.tier2_transport = st_ptr;
        context_destroy_multilayer_tier2_transport(ctx);
        return false;
    };

    st.n_mag_layers = static_cast<uint32_t>(ctx.multilayer_layers.size());
    st.apply_torque_in_rk = (desc->apply_torque_in_rk != 0u);
    st.gamma_e_rad_per_s_t = desc->gamma_e_rad_per_s_t;
    st.linear_rel_tol = desc->linear_rel_tol;
    st.linear_max_iters = desc->linear_max_iters;
    if (desc->envelope_program_len > 0u) {
        st.envelope_program.assign(desc->envelope_program, desc->envelope_program + desc->envelope_program_len);
    }

    st.mag_layer_cell_counts.reserve(st.n_mag_layers);
    for (const auto &ml : ctx.multilayer_layers) {
        st.mag_layer_cell_counts.push_back(ml.cell_count);
        st.total_mag_cells += ml.cell_count;
    }

    // 1. Validate layers & build active DOF maps
    std::vector<std::vector<int32_t>> layer_cell_to_dof(desc->layer_count);
    for (uint32_t l_idx = 0; l_idx < desc->layer_count; ++l_idx) {
        const auto &ld = desc->layers[l_idx];
        const uint64_t expected = static_cast<uint64_t>(ld.nx) * ld.ny * ld.nz;
        if (ld.nx == 0u || ld.ny == 0u || ld.nz == 0u || ld.cell_count != expected ||
            ld.active_mask == nullptr || ld.cell_materials == nullptr ||
            !(ld.dx_m > 0.0) || !(ld.dy_m > 0.0) || !(ld.dz_m > 0.0) ||
            !std::isfinite(ld.dx_m) || !std::isfinite(ld.dy_m) || !std::isfinite(ld.dz_m)) {
            return fail_setup("tier2 layer descriptor invalid");
        }
        if (ld.magnetic_layer_index != UINT32_MAX) {
            if (ld.magnetic_layer_index >= st.n_mag_layers ||
                ctx.multilayer_layers[ld.magnetic_layer_index].cell_count != expected) {
                return fail_setup("tier2 magnetic_layer_index cell count mismatch");
            }
        }
        const double vol = ld.dx_m * ld.dy_m * ld.dz_m;
        st.layer_cell_counts.push_back(expected);
        st.layer_mag_index.push_back(ld.magnetic_layer_index);
        st.total_layer_cells += expected;
        auto &map = layer_cell_to_dof[l_idx];
        map.assign(expected, -1);
        for (uint64_t cid = 0; cid < expected; ++cid) {
            if (ld.active_mask[cid] != 0u) {
                const uint32_t dof = st.n_active++;
                map[cid] = static_cast<int32_t>(dof);
                st.dof_layer_index.push_back(l_idx);
                st.dof_local_cell_id.push_back(static_cast<uint32_t>(cid));
                st.dof_mag_layer_index.push_back(ld.magnetic_layer_index);
                st.cell_volumes_m3.push_back(vol);
                st.active_materials.push_back(ld.cell_materials[cid]);
            }
        }
    }
    if (st.n_active == 0u) {
        return fail_setup("tier2 has zero active cells");
    }

    // 2. Index charge Dirichlet faces for transverse derivative stencils
    struct BcKeyHash {
        size_t operator()(const std::tuple<uint32_t, uint32_t, uint32_t, uint32_t> &t) const noexcept {
            size_t h = std::get<0>(t);
            h = h * 1315423911u ^ std::get<1>(t);
            h = h * 2654435761u ^ (std::get<2>(t) * 2u + std::get<3>(t));
            return h;
        }
    };
    std::unordered_map<std::tuple<uint32_t, uint32_t, uint32_t, uint32_t>, double, BcKeyHash> charge_bc_lookup;
    double v_min = std::numeric_limits<double>::infinity();
    double v_max = -std::numeric_limits<double>::infinity();
    for (uint32_t k = 0; k < desc->charge_dirichlet_count; ++k) {
        const auto &f = desc->charge_dirichlet_faces[k];
        if (f.layer_index >= desc->layer_count || f.axis >= 3u ||
            f.cell_id >= st.layer_cell_counts[f.layer_index] ||
            layer_cell_to_dof[f.layer_index][f.cell_id] < 0 ||
            !std::isfinite(f.face_area_m2) || !(f.face_area_m2 > 0.0) ||
            !std::isfinite(f.half_thickness_m) || !(f.half_thickness_m > 0.0) ||
            !std::isfinite(f.potential_v)) {
            return fail_setup("tier2 charge Dirichlet face invalid");
        }
        v_min = std::min(v_min, f.potential_v);
        v_max = std::max(v_max, f.potential_v);
        charge_bc_lookup[{f.layer_index, f.cell_id, f.axis, f.positive_face ? 1u : 0u}] = f.potential_v;
    }
    st.v_mid_charge_dirichlet = 0.5 * (v_min + v_max);
    st.v_max_charge_dirichlet = v_max;

    // 3. Build host derivative stencils per active cell (confining derivatives within each layer)
    std::vector<std::array<HostDerivStencil, 3>> cell_stencils(st.n_active);
    for (uint32_t dof = 0; dof < st.n_active; ++dof) {
        const uint32_t l_idx = st.dof_layer_index[dof];
        const uint32_t cid = st.dof_local_cell_id[dof];
        const auto &ld = desc->layers[l_idx];
        const uint32_t nx = ld.nx, ny = ld.ny, nz = ld.nz;
        const uint32_t x = cid % nx;
        const uint32_t yz = cid / nx;
        const uint32_t y = yz % ny;
        const uint32_t z = yz / ny;
        const uint32_t coords[3]{x, y, z};
        const uint32_t extents[3]{nx, ny, nz};
        const double spacings[3]{ld.dx_m, ld.dy_m, ld.dz_m};
        auto idx_of = [&](uint32_t cx, uint32_t cy, uint32_t cz) -> uint32_t {
            return cx + nx * (cy + ny * cz);
        };
        for (uint32_t axis = 0; axis < 3u; ++axis) {
            const double h = spacings[axis];
            int32_t neg_dof = -1, pos_dof = -1;
            if (coords[axis] > 0u) {
                uint32_t nc[3]{coords[0], coords[1], coords[2]};
                nc[axis] -= 1u;
                neg_dof = layer_cell_to_dof[l_idx][idx_of(nc[0], nc[1], nc[2])];
            }
            if (coords[axis] + 1u < extents[axis]) {
                uint32_t pc[3]{coords[0], coords[1], coords[2]};
                pc[axis] += 1u;
                pos_dof = layer_cell_to_dof[l_idx][idx_of(pc[0], pc[1], pc[2])];
            }
            auto &ds = cell_stencils[dof][axis];
            if (neg_dof >= 0 && pos_dof >= 0) {
                ds.spin_count = 2u;
                ds.spin_dof[0] = static_cast<uint32_t>(neg_dof);
                ds.spin_weight[0] = -0.5 / h;
                ds.spin_dof[1] = static_cast<uint32_t>(pos_dof);
                ds.spin_weight[1] = 0.5 / h;
            } else if (neg_dof < 0 && pos_dof >= 0) {
                ds.spin_count = 2u;
                ds.spin_dof[0] = dof;
                ds.spin_weight[0] = -1.0 / h;
                ds.spin_dof[1] = static_cast<uint32_t>(pos_dof);
                ds.spin_weight[1] = 1.0 / h;
            } else if (neg_dof >= 0 && pos_dof < 0) {
                ds.spin_count = 2u;
                ds.spin_dof[0] = static_cast<uint32_t>(neg_dof);
                ds.spin_weight[0] = -1.0 / h;
                ds.spin_dof[1] = dof;
                ds.spin_weight[1] = 1.0 / h;
            }
            auto it_n = charge_bc_lookup.find({l_idx, cid, axis, 0u});
            auto it_p = charge_bc_lookup.find({l_idx, cid, axis, 1u});
            const bool has_nv = (it_n != charge_bc_lookup.end());
            const bool has_pv = (it_p != charge_bc_lookup.end());
            if (neg_dof < 0 && pos_dof < 0) {
                if (has_nv && has_pv) {
                    ds.charge_count = 0u;
                    ds.const_charge = (it_p->second - it_n->second) / h;
                } else if (has_nv) {
                    ds.charge_count = 1u;
                    ds.charge_dof[0] = dof;
                    ds.charge_weight[0] = 2.0 / h;
                    ds.const_charge = -2.0 * it_n->second / h;
                } else if (has_pv) {
                    ds.charge_count = 1u;
                    ds.charge_dof[0] = dof;
                    ds.charge_weight[0] = -2.0 / h;
                    ds.const_charge = 2.0 * it_p->second / h;
                }
            } else if (neg_dof < 0 && has_nv) {
                ds.charge_count = 1u;
                ds.charge_dof[0] = dof;
                ds.charge_weight[0] = 2.0 / h;
                ds.const_charge = -2.0 * it_n->second / h;
            } else if (pos_dof < 0 && has_pv) {
                ds.charge_count = 1u;
                ds.charge_dof[0] = dof;
                ds.charge_weight[0] = -2.0 / h;
                ds.const_charge = 2.0 * it_p->second / h;
            } else {
                ds.charge_count = ds.spin_count;
                ds.charge_dof[0] = ds.spin_dof[0];
                ds.charge_dof[1] = ds.spin_dof[1];
                ds.charge_weight[0] = ds.spin_weight[0];
                ds.charge_weight[1] = ds.spin_weight[1];
            }
        }
    }

    // 4. Collect host representations of all faces and seams
    struct HostConformalFace {
        uint32_t left_dof, right_dof, axis;
        double area_m2, half_left_m, half_right_m;
    };
    std::vector<HostConformalFace> host_conformal_faces;
    for (uint32_t l_idx = 0; l_idx < desc->layer_count; ++l_idx) {
        const auto &ld = desc->layers[l_idx];
        const uint32_t nx = ld.nx, ny = ld.ny, nz = ld.nz;
        const double spacings[3]{ld.dx_m, ld.dy_m, ld.dz_m};
        const double area_axis[3]{ld.dy_m * ld.dz_m, ld.dx_m * ld.dz_m, ld.dx_m * ld.dy_m};
        const uint32_t extents[3]{nx, ny, nz};
        for (uint32_t z = 0; z < nz; ++z) {
            for (uint32_t y = 0; y < ny; ++y) {
                for (uint32_t x = 0; x < nx; ++x) {
                    const uint32_t c_id = x + nx * (y + ny * z);
                    const int32_t l_dof = layer_cell_to_dof[l_idx][c_id];
                    if (l_dof < 0) continue;
                    const uint32_t coords[3]{x, y, z};
                    for (uint32_t axis = 0; axis < 3u; ++axis) {
                        if (coords[axis] + 1u >= extents[axis]) continue;
                        uint32_t rc[3]{coords[0], coords[1], coords[2]};
                        rc[axis] += 1u;
                        const uint32_t r_id = rc[0] + nx * (rc[1] + ny * rc[2]);
                        const int32_t r_dof = layer_cell_to_dof[l_idx][r_id];
                        if (r_dof < 0) continue;
                        host_conformal_faces.push_back(HostConformalFace{
                            static_cast<uint32_t>(l_dof),
                            static_cast<uint32_t>(r_dof),
                            axis,
                            area_axis[axis],
                            0.5 * spacings[axis],
                            0.5 * spacings[axis],
                        });
                    }
                }
            }
        }
    }

    for (uint32_t si = 0; si < desc->transparent_iface_count; ++si) {
        const auto &ts = desc->transparent_ifaces[si];
        if (ts.minus_layer_index >= desc->layer_count || ts.plus_layer_index >= desc->layer_count ||
            ts.axis >= 3u ||
            (ts.pair_count > 0u && (!ts.minus_cell_ids || !ts.plus_cell_ids || !ts.face_areas_m2))) {
            return fail_setup("tier2 transparent seam invalid");
        }
        const double hm = 0.5 * (&desc->layers[ts.minus_layer_index].dx_m)[ts.axis];
        const double hp = 0.5 * (&desc->layers[ts.plus_layer_index].dx_m)[ts.axis];
        for (uint32_t p = 0; p < ts.pair_count; ++p) {
            const uint32_t mc = ts.minus_cell_ids[p];
            const uint32_t pc = ts.plus_cell_ids[p];
            if (mc >= st.layer_cell_counts[ts.minus_layer_index] ||
                pc >= st.layer_cell_counts[ts.plus_layer_index]) {
                return fail_setup("tier2 transparent seam cell ID out of range");
            }
            const int32_t md = layer_cell_to_dof[ts.minus_layer_index][mc];
            const int32_t pd = layer_cell_to_dof[ts.plus_layer_index][pc];
            if (md < 0 || pd < 0) return fail_setup("tier2 transparent seam inactive cell");
            host_conformal_faces.push_back(HostConformalFace{
                static_cast<uint32_t>(md),
                static_cast<uint32_t>(pd),
                ts.axis,
                ts.face_areas_m2[p],
                hm,
                hp,
            });
        }
    }

    std::vector<GpuMixingPair> gpu_mix_pairs;
    for (uint32_t mi = 0; mi < desc->mixing_iface_count; ++mi) {
        const auto &ms = desc->mixing_ifaces[mi];
        if (ms.normal_layer_index >= desc->layer_count ||
            ms.ferromagnet_layer_index >= desc->layer_count ||
            (ms.pair_count > 0u && (!ms.normal_cell_ids || !ms.ferromagnet_cell_ids || !ms.face_areas_m2))) {
            return fail_setup("tier2 mixing seam invalid");
        }
        Tier2MultilayerTransportState::HostMixingIfaceMeta meta;
        meta.is_torque_target_f = ms.is_torque_target_f;
        meta.has_sml = ms.has_sml_reservoir;
        meta.g_up = ms.g_up_spm2;
        meta.g_down = ms.g_down_spm2;
        meta.g_r = ms.g_r_spm2;
        meta.g_i = ms.g_i_spm2;
        meta.sml_g_n = ms.sml_g_n_spm2;
        meta.sml_g_f = ms.sml_g_f_spm2;
        meta.sml_g_lattice = ms.sml_g_lattice_spm2;

        const double g_sum = ms.g_up_spm2 + ms.g_down_spm2;
        const double g_diff = ms.g_up_spm2 - ms.g_down_spm2;
        const double g_tot = (ms.has_sml_reservoir != 0u) ? (ms.sml_g_n_spm2 + ms.sml_g_f_spm2 + ms.sml_g_lattice_spm2) : 1.0;
        const double s_nn = (ms.has_sml_reservoir != 0u) ? (ms.sml_g_n_spm2 * (ms.sml_g_f_spm2 + ms.sml_g_lattice_spm2) / g_tot) : 0.0;
        const double s_nf = (ms.has_sml_reservoir != 0u) ? (-ms.sml_g_n_spm2 * ms.sml_g_f_spm2 / g_tot) : 0.0;
        const double s_ff = (ms.has_sml_reservoir != 0u) ? (ms.sml_g_f_spm2 * (ms.sml_g_n_spm2 + ms.sml_g_lattice_spm2) / g_tot) : 0.0;

        for (uint32_t p = 0; p < ms.pair_count; ++p) {
            const uint32_t nc = ms.normal_cell_ids[p];
            const uint32_t fc = ms.ferromagnet_cell_ids[p];
            if (nc >= st.layer_cell_counts[ms.normal_layer_index] ||
                fc >= st.layer_cell_counts[ms.ferromagnet_layer_index]) {
                return fail_setup("tier2 mixing cell ID out of range");
            }
            const int32_t nd = layer_cell_to_dof[ms.normal_layer_index][nc];
            const int32_t fd = layer_cell_to_dof[ms.ferromagnet_layer_index][fc];
            if (nd < 0 || fd < 0) return fail_setup("tier2 mixing inactive cell");
            meta.n_dofs.push_back(static_cast<uint32_t>(nd));
            meta.f_dofs.push_back(static_cast<uint32_t>(fd));
            meta.areas.push_back(ms.face_areas_m2[p]);
            GpuMixingPair gp{};
            gp.u_dof = static_cast<uint32_t>(nd);
            gp.v_dof = static_cast<uint32_t>(fd);
            gp.mixing_iface_idx = mi;
            gp.is_torque_target_f = ms.is_torque_target_f;
            gp.area_m2 = ms.face_areas_m2[p];
            gp.g_sum = g_sum;
            gp.g_diff = g_diff;
            gp.g_r = ms.g_r_spm2;
            gp.g_i = ms.g_i_spm2;
            gp.s_nn = s_nn;
            gp.s_nf = s_nf;
            gp.s_ff = s_ff;
            gpu_mix_pairs.push_back(gp);
        }
        st.host_mixing_ifaces.push_back(std::move(meta));
    }

    std::vector<GpuTunnelPair> gpu_tun_pairs;
    for (uint32_t ti = 0; ti < desc->tunnel_iface_count; ++ti) {
        const auto &tb = desc->tunnel_ifaces[ti];
        if (tb.minus_layer_index >= desc->layer_count ||
            tb.plus_layer_index >= desc->layer_count ||
            (tb.pair_count > 0u && (!tb.minus_cell_ids || !tb.plus_cell_ids || !tb.face_areas_m2))) {
            return fail_setup("tier2 tunnel seam invalid");
        }
        for (uint32_t p = 0; p < tb.pair_count; ++p) {
            const uint32_t mc = tb.minus_cell_ids[p];
            const uint32_t pc = tb.plus_cell_ids[p];
            if (mc >= st.layer_cell_counts[tb.minus_layer_index] ||
                pc >= st.layer_cell_counts[tb.plus_layer_index]) {
                return fail_setup("tier2 tunnel cell ID out of range");
            }
            const int32_t md = layer_cell_to_dof[tb.minus_layer_index][mc];
            const int32_t pd = layer_cell_to_dof[tb.plus_layer_index][pc];
            if (md < 0 || pd < 0) return fail_setup("tier2 tunnel inactive cell");
            GpuTunnelPair gp{};
            gp.u_dof = static_cast<uint32_t>(md);
            gp.v_dof = static_cast<uint32_t>(pd);
            gp.spin_coupling_mode = tb.spin_coupling_mode;
            gp.area_m2 = tb.face_areas_m2[p];
            gp.g_p_spm2 = tb.g_p_spm2;
            gp.g_ap_spm2 = tb.g_ap_spm2;
            gp.polarization_t = tb.polarization_t;
            gpu_tun_pairs.push_back(gp);
        }
    }

    // Merge charge & spin boundary faces keyed by (layer_index, cell_id, axis, positive_face)
    std::unordered_map<std::tuple<uint32_t, uint32_t, uint32_t, uint32_t>, size_t, BcKeyHash> bf_map;
    for (uint32_t k = 0; k < desc->charge_dirichlet_count; ++k) {
        const auto &f = desc->charge_dirichlet_faces[k];
        const auto key = std::make_tuple(f.layer_index, f.cell_id, f.axis, f.positive_face ? 1u : 0u);
        const uint32_t dof = static_cast<uint32_t>(layer_cell_to_dof[f.layer_index][f.cell_id]);
        HostBoundaryFace entry{};
        entry.dof = dof;
        entry.axis = f.axis;
        entry.positive_face = f.positive_face ? 1u : 0u;
        entry.has_charge = 1u;
        entry.area_m2 = f.face_area_m2;
        entry.half_thickness_m = f.half_thickness_m;
        entry.charge_v = f.potential_v;
        entry.trans_derivs[0] = cell_stencils[dof][0];
        entry.trans_derivs[1] = cell_stencils[dof][1];
        entry.trans_derivs[2] = cell_stencils[dof][2];
        bf_map[key] = st.host_boundary_faces.size();
        st.host_boundary_faces.push_back(entry);
    }
    for (uint32_t k = 0; k < desc->spin_dirichlet_count; ++k) {
        const auto &f = desc->spin_dirichlet_faces[k];
        if (f.layer_index >= desc->layer_count || f.axis >= 3u ||
            f.cell_id >= st.layer_cell_counts[f.layer_index] ||
            layer_cell_to_dof[f.layer_index][f.cell_id] < 0) {
            return fail_setup("tier2 spin Dirichlet face invalid");
        }
        const auto key = std::make_tuple(f.layer_index, f.cell_id, f.axis, f.positive_face ? 1u : 0u);
        auto it = bf_map.find(key);
        if (it != bf_map.end()) {
            auto &e = st.host_boundary_faces[it->second];
            e.has_spin = 1u;
            e.spin_mu[0] = f.spin_potential_v[0];
            e.spin_mu[1] = f.spin_potential_v[1];
            e.spin_mu[2] = f.spin_potential_v[2];
        } else {
            const uint32_t dof = static_cast<uint32_t>(layer_cell_to_dof[f.layer_index][f.cell_id]);
            HostBoundaryFace entry{};
            entry.dof = dof;
            entry.axis = f.axis;
            entry.positive_face = f.positive_face ? 1u : 0u;
            entry.has_spin = 1u;
            entry.area_m2 = f.face_area_m2;
            entry.half_thickness_m = f.half_thickness_m;
            entry.spin_mu[0] = f.spin_potential_v[0];
            entry.spin_mu[1] = f.spin_potential_v[1];
            entry.spin_mu[2] = f.spin_potential_v[2];
            entry.trans_derivs[0] = cell_stencils[dof][0];
            entry.trans_derivs[1] = cell_stencils[dof][1];
            entry.trans_derivs[2] = cell_stencils[dof][2];
            bf_map[key] = st.host_boundary_faces.size();
            st.host_boundary_faces.push_back(entry);
        }
    }

    // 5. Build exact block CSR sparsity graph matching MultilayerTier2SpinTransportSolver
    std::vector<std::set<uint32_t>> neighbors(st.n_active);
    for (uint32_t i = 0; i < st.n_active; ++i) {
        neighbors[i].insert(i);
    }
    auto add_stencil_cols = [&](uint32_t ra, uint32_t rb, const HostDerivStencil &ds) {
        for (uint32_t k = 0; k < ds.charge_count; ++k) {
            neighbors[ra].insert(ds.charge_dof[k]);
            neighbors[rb].insert(ds.charge_dof[k]);
        }
        for (uint32_t k = 0; k < ds.spin_count; ++k) {
            neighbors[ra].insert(ds.spin_dof[k]);
            neighbors[rb].insert(ds.spin_dof[k]);
        }
    };
    for (const auto &cf : host_conformal_faces) {
        neighbors[cf.left_dof].insert(cf.right_dof);
        neighbors[cf.right_dof].insert(cf.left_dof);
        for (uint32_t b = 0; b < 3u; ++b) {
            if (b == cf.axis) continue;
            add_stencil_cols(cf.left_dof, cf.right_dof, cell_stencils[cf.left_dof][b]);
            add_stencil_cols(cf.left_dof, cf.right_dof, cell_stencils[cf.right_dof][b]);
        }
    }
    for (const auto &gp : gpu_mix_pairs) {
        neighbors[gp.u_dof].insert(gp.v_dof);
        neighbors[gp.v_dof].insert(gp.u_dof);
    }
    for (const auto &gp : gpu_tun_pairs) {
        neighbors[gp.u_dof].insert(gp.v_dof);
        neighbors[gp.v_dof].insert(gp.u_dof);
    }
    for (const auto &bf : st.host_boundary_faces) {
        for (uint32_t b = 0; b < 3u; ++b) {
            add_stencil_cols(bf.dof, bf.dof, bf.trans_derivs[b]);
        }
    }

    std::vector<uint32_t> block_row_ptr(st.n_active + 1u, 0u);
    std::vector<uint32_t> block_col_idx;
    for (uint32_t r = 0; r < st.n_active; ++r) {
        for (uint32_t c : neighbors[r]) {
            block_col_idx.push_back(c);
        }
        block_row_ptr[r + 1u] = static_cast<uint32_t>(block_col_idx.size());
    }

    const uint32_t n_scalar = 4u * st.n_active;
    st.scalar_row_ptr.assign(n_scalar + 1u, 0);
    for (uint32_t br = 0; br < st.n_active; ++br) {
        const uint32_t cols_begin = block_row_ptr[br];
        const uint32_t cols_end = block_row_ptr[br + 1u];
        for (uint32_t rc = 0; rc < 4u; ++rc) {
            for (uint32_t idx = cols_begin; idx < cols_end; ++idx) {
                const uint32_t bc = block_col_idx[idx];
                for (uint32_t cc = 0; cc < 4u; ++cc) {
                    st.scalar_col_idx.push_back(static_cast<int32_t>(4u * bc + cc));
                }
            }
            st.scalar_row_ptr[4u * br + rc + 1u] = static_cast<int32_t>(st.scalar_col_idx.size());
        }
    }
    st.nnz_scalar = static_cast<uint32_t>(st.scalar_col_idx.size());

    auto block_slot_info = [&](uint32_t block_row, uint32_t block_col) -> std::pair<uint32_t, uint32_t> {
        const uint32_t begin = block_row_ptr[block_row];
        const uint32_t end = block_row_ptr[block_row + 1u];
        auto it = std::lower_bound(block_col_idx.begin() + begin, block_col_idx.begin() + end, block_col);
        const uint32_t off_in_row = static_cast<uint32_t>(it - (block_col_idx.begin() + begin));
        const uint32_t row_scalar_base = static_cast<uint32_t>(st.scalar_row_ptr[4u * block_row]);
        const uint32_t stride = 4u * (end - begin);
        return {row_scalar_base + 4u * off_in_row, stride};
    };

    std::vector<uint32_t> h_diag_base(st.n_active, 0u);
    std::vector<uint32_t> h_row_stride(st.n_active, 0u);
    for (uint32_t dof = 0; dof < st.n_active; ++dof) {
        const auto info_d = block_slot_info(dof, dof);
        h_diag_base[dof] = info_d.first;
        h_row_stride[dof] = info_d.second;
    }

    auto convert_stencil = [&](uint32_t l_dof, uint32_t r_dof, const HostDerivStencil &hs) -> GpuDerivStencil {
        GpuDerivStencil gs{};
        gs.charge_count = hs.charge_count;
        gs.spin_count = hs.spin_count;
        gs.const_charge = hs.const_charge;
        for (uint32_t k = 0; k < hs.charge_count; ++k) {
            const auto bl = block_slot_info(l_dof, hs.charge_dof[k]);
            const auto br = block_slot_info(r_dof, hs.charge_dof[k]);
            gs.charge_terms[k] = GpuStencilTerm{bl.first, bl.second, br.first, br.second, hs.charge_dof[k], hs.charge_weight[k]};
        }
        for (uint32_t k = 0; k < hs.spin_count; ++k) {
            const auto bl = block_slot_info(l_dof, hs.spin_dof[k]);
            const auto br = block_slot_info(r_dof, hs.spin_dof[k]);
            gs.spin_terms[k] = GpuStencilTerm{bl.first, bl.second, br.first, br.second, hs.spin_dof[k], hs.spin_weight[k]};
        }
        return gs;
    };

    std::vector<GpuConformalFace> gpu_conf_faces;
    gpu_conf_faces.reserve(host_conformal_faces.size());
    for (const auto &cf : host_conformal_faces) {
        const auto s_ll = block_slot_info(cf.left_dof, cf.left_dof);
        const auto s_rr = block_slot_info(cf.right_dof, cf.right_dof);
        const auto s_lr = block_slot_info(cf.left_dof, cf.right_dof);
        const auto s_rl = block_slot_info(cf.right_dof, cf.left_dof);
        GpuConformalFace gf{};
        gf.left_dof = cf.left_dof;
        gf.right_dof = cf.right_dof;
        gf.axis = cf.axis;
        gf.base_ll = s_ll.first; gf.stride_l = s_ll.second;
        gf.base_rr = s_rr.first; gf.stride_r = s_rr.second;
        gf.base_lr = s_lr.first;
        gf.base_rl = s_rl.first;
        gf.area_m2 = cf.area_m2;
        gf.half_left_m = cf.half_left_m;
        gf.half_right_m = cf.half_right_m;
        int ti = 0;
        for (uint32_t b = 0; b < 3u; ++b) {
            if (b == cf.axis) continue;
            gf.left_trans[ti] = convert_stencil(cf.left_dof, cf.right_dof, cell_stencils[cf.left_dof][b]);
            gf.right_trans[ti] = convert_stencil(cf.left_dof, cf.right_dof, cell_stencils[cf.right_dof][b]);
            ++ti;
        }
        gpu_conf_faces.push_back(gf);
    }

    for (auto &gp : gpu_mix_pairs) {
        const auto snn = block_slot_info(gp.u_dof, gp.u_dof);
        const auto snf = block_slot_info(gp.u_dof, gp.v_dof);
        const auto sfn = block_slot_info(gp.v_dof, gp.u_dof);
        const auto sff = block_slot_info(gp.v_dof, gp.v_dof);
        gp.base_nn = snn.first; gp.stride_n = snn.second;
        gp.base_nf = snf.first;
        gp.base_fn = sfn.first; gp.stride_f = sfn.second;
        gp.base_ff = sff.first;
    }

    for (auto &gp : gpu_tun_pairs) {
        const auto smm = block_slot_info(gp.u_dof, gp.u_dof);
        const auto smp = block_slot_info(gp.u_dof, gp.v_dof);
        const auto spm = block_slot_info(gp.v_dof, gp.u_dof);
        const auto spp = block_slot_info(gp.v_dof, gp.v_dof);
        gp.base_mm = smm.first; gp.stride_m = smm.second;
        gp.base_mp = smp.first;
        gp.base_pm = spm.first; gp.stride_p = spm.second;
        gp.base_pp = spp.first;
    }

    std::vector<GpuBoundaryFace> gpu_b_faces;
    gpu_b_faces.reserve(st.host_boundary_faces.size());
    for (const auto &bf : st.host_boundary_faces) {
        const auto sd = block_slot_info(bf.dof, bf.dof);
        GpuBoundaryFace gbf{};
        gbf.dof = bf.dof;
        gbf.axis = bf.axis;
        gbf.positive_face = bf.positive_face;
        gbf.has_charge = bf.has_charge;
        gbf.has_spin = bf.has_spin;
        gbf.diag_base = sd.first;
        gbf.row_stride = sd.second;
        gbf.area_m2 = bf.area_m2;
        gbf.half_thickness_m = bf.half_thickness_m;
        gbf.charge_v = bf.charge_v;
        gbf.spin_mu[0] = bf.spin_mu[0];
        gbf.spin_mu[1] = bf.spin_mu[1];
        gbf.spin_mu[2] = bf.spin_mu[2];
        for (uint32_t b = 0; b < 3u; ++b) {
            gbf.all_derivs[b] = convert_stencil(bf.dof, bf.dof, bf.trans_derivs[b]);
        }
        gpu_b_faces.push_back(gbf);
    }

    // 6. Upload fixed setup tables + allocate device work buffers & per-layer t_mtj
    st.n_conformal_faces = static_cast<uint32_t>(gpu_conf_faces.size());
    st.n_mixing_pairs = static_cast<uint32_t>(gpu_mix_pairs.size());
    st.n_tunnel_pairs = static_cast<uint32_t>(gpu_tun_pairs.size());
    st.n_boundary_faces = static_cast<uint32_t>(gpu_b_faces.size());

    if (!tier2_upload_dev(ctx, st.d_scalar_row_ptr, st.scalar_row_ptr, "row_ptr") ||
        !tier2_upload_dev(ctx, st.d_scalar_col_idx, st.scalar_col_idx, "col_idx") ||
        !tier2_alloc_dev(ctx, st.d_csr_vals, st.nnz_scalar, "csr_vals") ||
        !tier2_alloc_dev(ctx, st.d_rhs, n_scalar, "rhs") ||
        !tier2_alloc_dev(ctx, st.d_solution, n_scalar, "solution") ||
        !tier2_alloc_dev(ctx, st.d_m_active, static_cast<size_t>(st.n_active) * 3u, "m_active") ||
        !tier2_alloc_dev(ctx, st.d_tensors, static_cast<size_t>(st.n_active) * 144u, "tensors") ||
        !tier2_alloc_dev(ctx, st.d_torque_g_active, static_cast<size_t>(st.n_active) * 3u, "torque_g_active") ||
        !tier2_alloc_dev(ctx, st.d_bad_flag, 1u, "bad_flag") ||
        !tier2_upload_dev(ctx, st.d_active_materials, st.active_materials, "active_materials") ||
        !tier2_upload_dev(ctx, st.d_dof_mag_layer, st.dof_mag_layer_index, "dof_mag_layer") ||
        !tier2_upload_dev(ctx, st.d_dof_local_cell, st.dof_local_cell_id, "dof_local_cell") ||
        !tier2_upload_dev(ctx, st.d_diag_base, h_diag_base, "diag_base") ||
        !tier2_upload_dev(ctx, st.d_row_stride, h_row_stride, "row_stride") ||
        !tier2_upload_dev(ctx, st.d_cell_volumes, st.cell_volumes_m3, "cell_volumes") ||
        !tier2_upload_dev(ctx, st.d_conformal_faces, gpu_conf_faces, "conformal_faces") ||
        !tier2_upload_dev(ctx, st.d_mixing_pairs, gpu_mix_pairs, "mixing_pairs") ||
        !tier2_upload_dev(ctx, st.d_tunnel_pairs, gpu_tun_pairs, "tunnel_pairs") ||
        !tier2_upload_dev(ctx, st.d_boundary_faces, gpu_b_faces, "boundary_faces")) {
        return fail_setup(nullptr);
    }

    if (st.apply_torque_in_rk) {
        for (DeviceMultilayerLayer &ml : ctx.multilayer_layers) {
            if (!tier2_alloc_dev(ctx, reinterpret_cast<double *&>(ml.t_mtj.x), ml.cell_count, "layer.t_mtj.x") ||
                !tier2_alloc_dev(ctx, reinterpret_cast<double *&>(ml.t_mtj.y), ml.cell_count, "layer.t_mtj.y") ||
                !tier2_alloc_dev(ctx, reinterpret_cast<double *&>(ml.t_mtj.z), ml.cell_count, "layer.t_mtj.z")) {
                return fail_setup(nullptr);
            }
            const size_t lb = static_cast<size_t>(ml.cell_count) * sizeof(double);
            cudaMemset(ml.t_mtj.x, 0, lb);
            cudaMemset(ml.t_mtj.y, 0, lb);
            cudaMemset(ml.t_mtj.z, 0, lb);
        }
    }

    std::vector<const double *> h_mx(st.n_mag_layers, nullptr), h_my(st.n_mag_layers, nullptr), h_mz(st.n_mag_layers, nullptr);
    std::vector<double *> h_tx(st.n_mag_layers, nullptr), h_ty(st.n_mag_layers, nullptr), h_tz(st.n_mag_layers, nullptr);
    for (uint32_t m = 0; m < st.n_mag_layers; ++m) {
        const auto &ml = ctx.multilayer_layers[m];
        h_mx[m] = static_cast<const double *>(ml.m.x);
        h_my[m] = static_cast<const double *>(ml.m.y);
        h_mz[m] = static_cast<const double *>(ml.m.z);
        h_tx[m] = static_cast<double *>(ml.t_mtj.x);
        h_ty[m] = static_cast<double *>(ml.t_mtj.y);
        h_tz[m] = static_cast<double *>(ml.t_mtj.z);
    }
    if (!tier2_upload_dev(ctx, st.d_mag_mx, h_mx, "mag_mx") ||
        !tier2_upload_dev(ctx, st.d_mag_my, h_my, "mag_my") ||
        !tier2_upload_dev(ctx, st.d_mag_mz, h_mz, "mag_mz") ||
        !tier2_upload_dev(ctx, st.d_mag_tx, h_tx, "mag_tx") ||
        !tier2_upload_dev(ctx, st.d_mag_ty, h_ty, "mag_ty") ||
        !tier2_upload_dev(ctx, st.d_mag_tz, h_tz, "mag_tz")) {
        return fail_setup(nullptr);
    }

    cudaMemset(st.d_solution, 0, static_cast<size_t>(n_scalar) * sizeof(double));

    // 7. Create cuDSS handle, CSR matrix (GENERAL LU), symbolic analysis, and VRAM preflight
    const cudaStream_t stream = context_compute_stream(ctx);
    const int64_t n64 = static_cast<int64_t>(n_scalar);
    const int64_t nnz64 = static_cast<int64_t>(st.nnz_scalar);
    const int ir_steps = 2;
    const double ir_tol = std::min(1.0e-12, std::max(1.0e-14, 0.1 * st.linear_rel_tol));
    if (!tier2_cudss_ok(ctx, cudssCreate(&st.cudss_handle), "cudssCreate") ||
        !tier2_cudss_ok(ctx, cudssSetStream(st.cudss_handle, stream), "cudssSetStream") ||
        !tier2_cudss_ok(ctx, cudssConfigCreate(&st.cudss_config), "cudssConfigCreate") ||
        !tier2_cudss_ok(ctx, cudssConfigSet(st.cudss_config, CUDSS_CONFIG_IR_N_STEPS, &ir_steps, sizeof(ir_steps)), "IR_N_STEPS") ||
        !tier2_cudss_ok(ctx, cudssConfigSet(st.cudss_config, CUDSS_CONFIG_IR_TOL, &ir_tol, sizeof(ir_tol)), "IR_TOL") ||
        !tier2_cudss_ok(ctx, cudssDataCreate(st.cudss_handle, &st.cudss_data), "cudssDataCreate") ||
        !tier2_cudss_ok(ctx, cudssMatrixCreateCsr(
                                 &st.cudss_matrix, n64, n64, nnz64,
                                 st.d_scalar_row_ptr, nullptr, st.d_scalar_col_idx, st.d_csr_vals,
                                 CUDSS_R_32I, CUDSS_R_32I, CUDSS_R_64F,
                                 CUDSS_MTYPE_GENERAL, CUDSS_MVIEW_FULL, CUDSS_BASE_ZERO),
                        "cudssMatrixCreateCsr") ||
        !tier2_cudss_ok(ctx, cudssMatrixCreateDn(&st.cudss_rhs, n64, 1, n64, st.d_rhs, CUDSS_R_64F, CUDSS_LAYOUT_COL_MAJOR), "cudssMatrixCreateDn(rhs)") ||
        !tier2_cudss_ok(ctx, cudssMatrixCreateDn(&st.cudss_sol, n64, 1, n64, st.d_solution, CUDSS_R_64F, CUDSS_LAYOUT_COL_MAJOR), "cudssMatrixCreateDn(sol)") ||
        !tier2_cudss_ok(ctx, cudssExecute(st.cudss_handle, CUDSS_PHASE_ANALYSIS, st.cudss_config, st.cudss_data, st.cudss_matrix, st.cudss_sol, st.cudss_rhs), "CUDSS_PHASE_ANALYSIS") ||
        cudaStreamSynchronize(stream) != cudaSuccess) {
        return fail_setup(nullptr);
    }

    int64_t estimates[16]{};
    size_t written = 0u;
    size_t free_bytes = 0u;
    size_t total_bytes = 0u;
    if (cudssDataGet(st.cudss_handle, st.cudss_data, CUDSS_DATA_MEMORY_ESTIMATES, estimates, sizeof(estimates), &written) == CUDSS_STATUS_SUCCESS &&
        cudaMemGetInfo(&free_bytes, &total_bytes) == cudaSuccess) {
        const uint64_t reserve = std::min(kTier2MinVramReserveBytes, static_cast<uint64_t>(total_bytes) / 20u);
        const uint64_t budget = (static_cast<uint64_t>(free_bytes) > reserve) ? (static_cast<uint64_t>(free_bytes) - reserve) : 0u;
        if (estimates[1] > 0 && static_cast<uint64_t>(estimates[1]) > budget) {
            return fail_setup("FDM GPU Tier-2 cuDSS estimated peak VRAM exceeds device budget");
        }
    }

    ctx.tier2_transport = st_ptr;
    ctx.last_error.clear();
    return true;
}

bool launch_multilayer_tier2_stage_eval_fp64(
    Context &ctx,
    double t_stage,
    double /*dt_stage*/,
    unsigned int /*stage_idx*/)
{
    if (ctx.tier2_transport == nullptr) return true;
    if (ctx.precision != FULLMAG_FDM_PRECISION_DOUBLE) {
        ctx.last_error = "multilayer Tier-2 transport requires FP64 precision";
        return false;
    }
    Tier2MultilayerTransportState &st = *ctx.tier2_transport;
    double env_scale = 1.0;
    if (!st.envelope_program.empty()) {
        env_scale = fullmag_time_expression_eval(
            st.envelope_program.data(), st.envelope_program.size(), t_stage);
        if (!std::isfinite(env_scale)) {
            ctx.last_error = "tier2 envelope_program evaluated non-finite value";
            return false;
        }
    }
    st.last_envelope_scale = env_scale;

    if (!context_begin_compute_stream_work(ctx, "multilayer_tier2_stage_eval_fp64")) {
        return false;
    }
    const cudaStream_t stream = context_compute_stream(ctx);
    auto finish_err = [&]() {
        context_end_compute_stream_work(ctx, "multilayer_tier2_stage_eval_fp64");
        return false;
    };

    const size_t n_scalar = static_cast<size_t>(st.n_active) * 4u;
    if (cudaMemsetAsync(st.d_csr_vals, 0, static_cast<size_t>(st.nnz_scalar) * sizeof(double), stream) != cudaSuccess ||
        cudaMemsetAsync(st.d_rhs, 0, n_scalar * sizeof(double), stream) != cudaSuccess ||
        cudaMemsetAsync(st.d_bad_flag, 0, sizeof(uint32_t), stream) != cudaSuccess ||
        cudaMemsetAsync(st.d_torque_g_active, 0, static_cast<size_t>(st.n_active) * 3u * sizeof(double), stream) != cudaSuccess) {
        ctx.last_error = "tier2 device buffer zeroing failed";
        return finish_err();
    }

    const int blocks_active = std::max(1, static_cast<int>((st.n_active + kTier2BlockSize - 1u) / kTier2BlockSize));
    tier2_extract_m_tensor_react_kernel<<<blocks_active, kTier2BlockSize, 0, stream>>>(
        st.n_active,
        st.d_active_materials,
        st.d_dof_mag_layer,
        st.d_dof_local_cell,
        st.d_mag_mx,
        st.d_mag_my,
        st.d_mag_mz,
        st.d_cell_volumes,
        st.d_diag_base,
        st.d_row_stride,
        st.d_m_active,
        st.d_tensors,
        st.d_csr_vals,
        st.d_bad_flag);

    if (st.n_conformal_faces > 0u) {
        const int blocks_cf = std::max(1, static_cast<int>((st.n_conformal_faces + kTier2BlockSize - 1u) / kTier2BlockSize));
        tier2_assemble_conformal_faces_kernel<<<blocks_cf, kTier2BlockSize, 0, stream>>>(
            st.n_conformal_faces, st.d_conformal_faces, st.d_tensors, env_scale, st.d_csr_vals, st.d_rhs, st.d_bad_flag);
    }
    if (st.n_mixing_pairs > 0u) {
        const int blocks_mp = std::max(1, static_cast<int>((st.n_mixing_pairs + kTier2BlockSize - 1u) / kTier2BlockSize));
        tier2_assemble_mixing_pairs_kernel<<<blocks_mp, kTier2BlockSize, 0, stream>>>(
            st.n_mixing_pairs, st.d_mixing_pairs, st.d_m_active, st.d_csr_vals);
    }
    if (st.n_tunnel_pairs > 0u) {
        const int blocks_tp = std::max(1, static_cast<int>((st.n_tunnel_pairs + kTier2BlockSize - 1u) / kTier2BlockSize));
        tier2_assemble_tunnel_pairs_kernel<<<blocks_tp, kTier2BlockSize, 0, stream>>>(
            st.n_tunnel_pairs, st.d_tunnel_pairs, st.d_m_active, st.d_csr_vals);
    }
    if (st.n_boundary_faces > 0u) {
        const int blocks_bf = std::max(1, static_cast<int>((st.n_boundary_faces + kTier2BlockSize - 1u) / kTier2BlockSize));
        tier2_assemble_boundary_faces_kernel<<<blocks_bf, kTier2BlockSize, 0, stream>>>(
            st.n_boundary_faces, st.d_boundary_faces, st.d_tensors, env_scale, st.d_csr_vals, st.d_rhs);
    }

    cudaError_t launch_err = cudaPeekAtLastError();
    if (launch_err != cudaSuccess) {
        ctx.last_error = std::string("tier2 assembly kernel failed: ") + cudaGetErrorString(launch_err);
        return finish_err();
    }

    if (!tier2_cudss_ok(ctx, cudssSetStream(st.cudss_handle, stream), "cudssSetStream") ||
        !tier2_cudss_ok(ctx, cudssMatrixSetValues(st.cudss_matrix, st.d_csr_vals), "cudssMatrixSetValues(A)") ||
        !tier2_cudss_ok(ctx, cudssMatrixSetValues(st.cudss_rhs, st.d_rhs), "cudssMatrixSetValues(b)") ||
        !tier2_cudss_ok(ctx, cudssMatrixSetValues(st.cudss_sol, st.d_solution), "cudssMatrixSetValues(x)")) {
        return finish_err();
    }
    const int phase = st.factorized_once ? CUDSS_PHASE_REFACTORIZATION : CUDSS_PHASE_FACTORIZATION;
    cudssStatus_t fstat = cudssExecute(
        st.cudss_handle, phase, st.cudss_config, st.cudss_data, st.cudss_matrix, st.cudss_sol, st.cudss_rhs);
    if (fstat != CUDSS_STATUS_SUCCESS && phase == CUDSS_PHASE_REFACTORIZATION) {
        fstat = cudssExecute(
            st.cudss_handle, CUDSS_PHASE_FACTORIZATION, st.cudss_config, st.cudss_data, st.cudss_matrix, st.cudss_sol, st.cudss_rhs);
    }
    if (!tier2_cudss_ok(ctx, fstat, "factorize/refactorize") ||
        !tier2_cudss_ok(
            ctx,
            cudssExecute(st.cudss_handle, CUDSS_PHASE_SOLVE, st.cudss_config, st.cudss_data, st.cudss_matrix, st.cudss_sol, st.cudss_rhs),
            "CUDSS_PHASE_SOLVE")) {
        return finish_err();
    }
    st.factorized_once = true;

    const double prefactor = -(st.gamma_e_rad_per_s_t * kTier2HbarJs) / (2.0 * kTier2ElementaryChargeC);
    tier2_eval_bulk_torque_kernel<<<blocks_active, kTier2BlockSize, 0, stream>>>(
        st.n_active, st.d_active_materials, st.d_m_active, st.d_solution, prefactor, st.d_torque_g_active);
    if (st.n_mixing_pairs > 0u) {
        const int blocks_mp = std::max(1, static_cast<int>((st.n_mixing_pairs + kTier2BlockSize - 1u) / kTier2BlockSize));
        tier2_add_mixing_torque_kernel<<<blocks_mp, kTier2BlockSize, 0, stream>>>(
            st.n_mixing_pairs, st.d_mixing_pairs, st.d_active_materials, st.d_cell_volumes, st.d_m_active, st.d_solution, prefactor, st.d_torque_g_active);
    }
    if (st.apply_torque_in_rk) {
        tier2_scatter_torque_to_layers_kernel<<<blocks_active, kTier2BlockSize, 0, stream>>>(
            st.n_active, st.d_active_materials, st.d_dof_mag_layer, st.d_dof_local_cell, st.d_torque_g_active,
            st.d_mag_tx, st.d_mag_ty, st.d_mag_tz);
    }
    launch_err = cudaPeekAtLastError();
    if (launch_err != cudaSuccess) {
        ctx.last_error = std::string("tier2 torque kernel failed: ") + cudaGetErrorString(launch_err);
        return finish_err();
    }

    st.solve_count += 1u;
    return context_end_compute_stream_work(ctx, "multilayer_tier2_stage_eval_fp64");
}

bool context_evaluate_multilayer_tier2_transport_v1(
    Context &ctx,
    double evaluation_time_s,
    double *out_potential_v,
    uint64_t potential_len,
    double *out_mu_s_xyz,
    uint64_t mu_s_len,
    double *out_torque_g_xyz,
    uint64_t torque_len,
    fullmag_fdm_tier2_interface_obs_v1 *out_iface_obs,
    uint64_t iface_obs_len,
    fullmag_fdm_tier2_telemetry_v1 *out_telemetry,
    bool &out_abi_error)
{
    out_abi_error = false;
    if (ctx.tier2_transport == nullptr) {
        ctx.last_error = "evaluate_multilayer_tier2_transport_v1 requires configured tier2_transport";
        return false;
    }
    if (!std::isfinite(evaluation_time_s)) {
        ctx.last_error = "evaluate_multilayer_tier2_transport_v1 requires finite evaluation_time_s";
        return false;
    }
    if (out_telemetry != nullptr &&
        ((out_telemetry->prefix.abi_version != 0u &&
          out_telemetry->prefix.abi_version != FULLMAG_FDM_MTJ_TIER2_ABI_V1) ||
         (out_telemetry->prefix.struct_size != 0u &&
          out_telemetry->prefix.struct_size < sizeof(fullmag_fdm_tier2_telemetry_v1)))) {
        out_abi_error = true;
        ctx.last_error = "tier2_telemetry_v1 ABI prefix mismatch";
        return false;
    }
    if (!launch_multilayer_tier2_stage_eval_fp64(ctx, evaluation_time_s, 0.0, 0u)) {
        return false;
    }
    return compute_host_diagnostics_from_device(
        ctx, *ctx.tier2_transport,
        out_potential_v, potential_len,
        out_mu_s_xyz, mu_s_len,
        out_torque_g_xyz, torque_len,
        out_iface_obs, iface_obs_len,
        out_telemetry);
}

bool context_get_multilayer_tier2_telemetry_v1(
    Context &ctx,
    fullmag_fdm_tier2_interface_obs_v1 *out_iface_obs,
    uint64_t iface_obs_len,
    fullmag_fdm_tier2_telemetry_v1 *out_telemetry,
    bool &out_abi_error)
{
    out_abi_error = false;
    if (ctx.tier2_transport == nullptr) {
        ctx.last_error = "get_multilayer_tier2_telemetry_v1 requires configured tier2_transport";
        return false;
    }
    if (out_telemetry != nullptr &&
        ((out_telemetry->prefix.abi_version != 0u &&
          out_telemetry->prefix.abi_version != FULLMAG_FDM_MTJ_TIER2_ABI_V1) ||
         (out_telemetry->prefix.struct_size != 0u &&
          out_telemetry->prefix.struct_size < sizeof(fullmag_fdm_tier2_telemetry_v1)))) {
        out_abi_error = true;
        ctx.last_error = "tier2_telemetry_v1 ABI prefix mismatch";
        return false;
    }
    if (ctx.tier2_transport->solve_count == 0u) {
        ctx.last_error = "get_multilayer_tier2_telemetry_v1 called before any solve";
        return false;
    }
    return compute_host_diagnostics_from_device(
        ctx, *ctx.tier2_transport,
        nullptr, 0u,
        nullptr, 0u,
        nullptr, 0u,
        out_iface_obs, iface_obs_len,
        out_telemetry);
}

#else

void context_destroy_multilayer_tier2_transport(Context &ctx) {
    if (ctx.tier2_transport != nullptr) {
        delete ctx.tier2_transport;
        ctx.tier2_transport = nullptr;
    }
}

bool context_configure_multilayer_tier2_transport_v1(
    Context &ctx,
    const fullmag_fdm_tier2_transport_desc_v1 *,
    bool &out_abi_error)
{
    out_abi_error = false;
    ctx.last_error = "FDM GPU Tier-2 spin transport requires CUDA + cuDSS (FULLMAG_FDM_CUDSS_ENABLED=1)";
    return false;
}

bool launch_multilayer_tier2_stage_eval_fp64(
    Context &ctx,
    double,
    double,
    unsigned int)
{
    if (ctx.tier2_transport == nullptr) return true;
    ctx.last_error = "FDM GPU Tier-2 spin transport requires CUDA + cuDSS (FULLMAG_FDM_CUDSS_ENABLED=1)";
    return false;
}

bool context_evaluate_multilayer_tier2_transport_v1(
    Context &ctx,
    double,
    double *,
    uint64_t,
    double *,
    uint64_t,
    double *,
    uint64_t,
    fullmag_fdm_tier2_interface_obs_v1 *,
    uint64_t,
    fullmag_fdm_tier2_telemetry_v1 *,
    bool &out_abi_error)
{
    out_abi_error = false;
    ctx.last_error = "FDM GPU Tier-2 spin transport requires CUDA + cuDSS (FULLMAG_FDM_CUDSS_ENABLED=1)";
    return false;
}

bool context_get_multilayer_tier2_telemetry_v1(
    Context &ctx,
    fullmag_fdm_tier2_interface_obs_v1 *,
    uint64_t,
    fullmag_fdm_tier2_telemetry_v1 *,
    bool &out_abi_error)
{
    out_abi_error = false;
    ctx.last_error = "FDM GPU Tier-2 spin transport requires CUDA + cuDSS (FULLMAG_FDM_CUDSS_ENABLED=1)";
    return false;
}

#endif

} // namespace fdm
} // namespace fullmag
