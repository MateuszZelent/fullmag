/*
 * v22_mechanics_gpu.cu — Track B2 (v2.2) CUDA GPU FP64 Elastodynamics Engine:
 *   1. Schoenberg linear-slip compliant interfaces (normal split faces + tangential
 *      edge slip DOFs, full 3x3 lab-frame K_if and viscous D_if, exact series-spring
 *      compliance & interface energy).
 *   2. Green-Lagrange finite-strain Total-Lagrangian nonlinear elasticity
 *      (F = I + grad_0 u, E = 0.5*(F^T F - I), full 21-constant lab Voigt SVK and
 *      Neo-Hookean with fail-closed J <= 0, P = F S, exact SO(3)-invariant Psi_stab,
 *      consistent Newton-Raphson + Jacobi-PCG over load_steps, Total-Lagrangian Verlet
 *      & Implicit HHT-alpha, field readback 14/15/16, v2.2 telemetry & GPU probes).
 *
 * Strict GPU invariants:
 *   - All device allocations occur strictly inside `elasto_set_v22_c` via
 *     `context_gpu_workspace_cuda_malloc` (step_device_allocation_count == 0).
 *   - All host<->device and device<->device copies use `fullmag_fdm_receipt_cuda_memcpy*`.
 *   - Zero hot-loop full-vector D2H transfers (control scalars only).
 *   - Exact FP64 mathematical parity (< 1e-11) with CPU HPC and Rust reference.
 */

#include "elastodynamics_gpu.hpp"

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdio>
#include <cstring>
#include <iomanip>
#include <limits>
#include <sstream>
#include <string>
#include <vector>

namespace fullmag {
namespace fdm {

extern void set_cuda_error(Context &ctx, const char *operation, cudaError_t err);

namespace elastodynamics {

namespace {

static constexpr uint32_t kThreads = 256u;

template <typename T>
bool ws_alloc(Context &ctx, T *&ptr, uint64_t count, const char *label) {
    ptr = nullptr;
    if (count == 0u) return true;
    void *raw = nullptr;
    const size_t bytes = static_cast<size_t>(count) * sizeof(T);
    const cudaError_t err = context_gpu_workspace_cuda_malloc(ctx, &raw, bytes);
    if (err != cudaSuccess) {
        set_cuda_error(ctx, label, err);
        return false;
    }
    const cudaError_t zerr = cudaMemset(raw, 0, bytes);
    if (zerr != cudaSuccess) {
        context_gpu_workspace_cuda_free(ctx, raw);
        set_cuda_error(ctx, label, zerr);
        return false;
    }
    ptr = static_cast<T *>(raw);
    return true;
}

template <typename T>
void ws_free(Context &ctx, T *&ptr) {
    if (ptr != nullptr) {
        (void)context_gpu_workspace_cuda_free(ctx, ptr);
        ptr = nullptr;
    }
}

template <typename T>
bool ws_h2d(Context &ctx, T *dst, const T *src, uint64_t count, const char *label) {
    if (count == 0u) return true;
    const size_t bytes = static_cast<size_t>(count) * sizeof(T);
    const cudaError_t err = fullmag_fdm_receipt_cuda_memcpy(
        ctx, dst, src, bytes, cudaMemcpyHostToDevice);
    if (err != cudaSuccess) {
        set_cuda_error(ctx, label, err);
        return false;
    }
    return true;
}

template <typename T>
bool ws_d2h(Context &ctx, T *dst, const T *src, uint64_t count, const char *label) {
    if (count == 0u) return true;
    const size_t bytes = static_cast<size_t>(count) * sizeof(T);
    const cudaError_t err = fullmag_fdm_receipt_cuda_memcpy(
        ctx, dst, src, bytes, cudaMemcpyDeviceToHost);
    if (err != cudaSuccess) {
        set_cuda_error(ctx, label, err);
        return false;
    }
    return true;
}

template <typename T>
bool ws_d2d_async(
    Context &ctx, T *dst, const T *src, uint64_t count, cudaStream_t stream, const char *label)
{
    if (count == 0u || dst == nullptr || src == nullptr) return true;
    const size_t bytes = static_cast<size_t>(count) * sizeof(T);
    const cudaError_t err = fullmag_fdm_receipt_cuda_memcpy_async(
        ctx, dst, src, bytes, cudaMemcpyDeviceToDevice, stream);
    if (err != cudaSuccess) {
        set_cuda_error(ctx, label, err);
        return false;
    }
    return true;
}

bool read_control_scalars_sync(
    Context &ctx, const double *d_src, double *h_dst, uint32_t count, cudaStream_t stream)
{
    const size_t bytes = static_cast<size_t>(count) * sizeof(double);
    cudaError_t err = fullmag_fdm_receipt_cuda_memcpy_async(
        ctx, h_dst, d_src, bytes, cudaMemcpyDeviceToHost, stream);
    if (err == cudaSuccess) err = cudaStreamSynchronize(stream);
    if (err != cudaSuccess) {
        set_cuda_error(ctx, "elasto.v22.scalar.d2h", err);
        return false;
    }
    fullmag_fdm_record_control_scalar_d2h(ctx, bytes);
    fullmag_fdm_record_control_scalar_host_sync(ctx);
    return true;
}

bool read_control_int_sync(
    Context &ctx, const int *d_src, int &h_dst, cudaStream_t stream)
{
    cudaError_t err = fullmag_fdm_receipt_cuda_memcpy_async(
        ctx, &h_dst, d_src, sizeof(int), cudaMemcpyDeviceToHost, stream);
    if (err == cudaSuccess) err = cudaStreamSynchronize(stream);
    if (err != cudaSuccess) {
        set_cuda_error(ctx, "elasto.v22.flag.d2h", err);
        return false;
    }
    fullmag_fdm_record_control_scalar_d2h(ctx, sizeof(int));
    fullmag_fdm_record_control_scalar_host_sync(ctx);
    return true;
}

inline uint32_t blocks_for(uint64_t n) {
    return (n == 0u) ? 0u : static_cast<uint32_t>((n + kThreads - 1u) / kThreads);
}

/* ── Host SPD/PSD Validation Helpers ── */
void unpack_upper6_3x3_host(const double u6[6], double out[3][3]) {
    out[0][0] = u6[0]; out[0][1] = u6[1]; out[0][2] = u6[2];
    out[1][0] = u6[1]; out[1][1] = u6[3]; out[1][2] = u6[4];
    out[2][0] = u6[2]; out[2][1] = u6[4]; out[2][2] = u6[5];
}

bool check_sym3_spd_psd_host(const double m[3][3], bool strict_spd) {
    for (int i = 0; i < 3; ++i)
        for (int j = 0; j < 3; ++j)
            if (!std::isfinite(m[i][j])) return false;
    const double d1 = m[0][0];
    const double d2 = m[0][0] * m[1][1] - m[0][1] * m[1][0];
    const double d3 = m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
                    - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
                    + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);
    if (strict_spd) return (d1 > 0.0) && (d2 > 0.0) && (d3 > 0.0);
    const double scale = std::max({std::fabs(m[0][0]), std::fabs(m[1][1]), std::fabs(m[2][2]), 1.0});
    const double tol1 = 1.0e-12 * scale;
    const double tol2 = 1.0e-12 * scale * scale;
    const double tol3 = 1.0e-12 * scale * scale * scale;
    const double c02 = m[0][0] * m[2][2] - m[0][2] * m[2][0];
    const double c12 = m[1][1] * m[2][2] - m[1][2] * m[2][1];
    return (d1 >= -tol1) && (m[1][1] >= -tol1) && (m[2][2] >= -tol1) &&
           (d2 >= -tol2) && (c02 >= -tol2) && (c12 >= -tol2) && (d3 >= -tol3);
}

/* ── Device 3x3 & Constitutive Math Primitives (exact 1:1 match with CPU) ── */
__device__ __forceinline__ double det3x3_dev(const double a[3][3]) {
    return a[0][0] * (a[1][1] * a[2][2] - a[1][2] * a[2][1])
         - a[0][1] * (a[1][0] * a[2][2] - a[1][2] * a[2][0])
         + a[0][2] * (a[1][0] * a[2][1] - a[1][1] * a[2][0]);
}

__device__ __forceinline__ bool inv_sym3x3_dev(const double c[3][3], double cinv[3][3], double &det_out) {
    const double c00 = c[1][1] * c[2][2] - c[1][2] * c[2][1];
    const double c01 = c[1][2] * c[2][0] - c[1][0] * c[2][2];
    const double c02 = c[1][0] * c[2][1] - c[1][1] * c[2][0];
    const double det = c[0][0] * c00 + c[0][1] * c01 + c[0][2] * c02;
    det_out = det;
    if (!(det > 0.0) || !isfinite(det)) return false;
    const double inv_d = 1.0 / det;
    cinv[0][0] = c00 * inv_d;
    cinv[0][1] = c01 * inv_d;
    cinv[0][2] = c02 * inv_d;
    cinv[1][0] = cinv[0][1];
    cinv[1][1] = (c[0][0] * c[2][2] - c[0][2] * c[2][0]) * inv_d;
    cinv[1][2] = (c[0][1] * c[2][0] - c[0][0] * c[2][1]) * inv_d;
    cinv[2][0] = cinv[0][2];
    cinv[2][1] = cinv[1][2];
    cinv[2][2] = (c[0][0] * c[1][1] - c[0][1] * c[1][0]) * inv_d;
    return true;
}

__device__ __forceinline__ void mul3x3_dev(const double a[3][3], const double b[3][3], double out[3][3]) {
    for (int i = 0; i < 3; ++i)
        for (int j = 0; j < 3; ++j)
            out[i][j] = a[i][0] * b[0][j] + a[i][1] * b[1][j] + a[i][2] * b[2][j];
}

__device__ __forceinline__ void voigt6_to_sym3_dev(const double v[6], double m[3][3]) {
    m[0][0] = v[0]; m[1][1] = v[1]; m[2][2] = v[2];
    m[1][2] = m[2][1] = v[3];
    m[0][2] = m[2][0] = v[4];
    m[0][1] = m[1][0] = v[5];
}

__device__ __forceinline__ void sym3_to_eng_voigt6_dev(const double m[3][3], double v[6]) {
    v[0] = m[0][0]; v[1] = m[1][1]; v[2] = m[2][2];
    v[3] = 2.0 * m[1][2]; v[4] = 2.0 * m[0][2]; v[5] = 2.0 * m[0][1];
}

__device__ __forceinline__ void gl_strain_from_h_dev(const double h[3][3], double e_voigt[6]) {
    double e[3][3]{};
    for (int i = 0; i < 3; ++i) {
        for (int j = i; j < 3; ++j) {
            const double val = 0.5 * (h[i][j] + h[j][i]
                                    + h[0][i] * h[0][j] + h[1][i] * h[1][j] + h[2][i] * h[2][j]);
            e[i][j] = val;
            e[j][i] = val;
        }
    }
    sym3_to_eng_voigt6_dev(e, e_voigt);
}

__device__ __forceinline__ void gl_dE_from_dH_dev(
    const double f[3][3], const double dh[3][3], double de_voigt[6])
{
    double de[3][3]{};
    for (int i = 0; i < 3; ++i) {
        for (int j = i; j < 3; ++j) {
            double s = 0.0;
            for (int k = 0; k < 3; ++k) s += f[k][i] * dh[k][j] + dh[k][i] * f[k][j];
            de[i][j] = 0.5 * s;
            de[j][i] = 0.5 * s;
        }
    }
    sym3_to_eng_voigt6_dev(de, de_voigt);
}

__device__ __forceinline__ void small_strain_from_h_dev(const double h[3][3], double e_voigt[6]) {
    e_voigt[0] = h[0][0];
    e_voigt[1] = h[1][1];
    e_voigt[2] = h[2][2];
    e_voigt[3] = h[1][2] + h[2][1];
    e_voigt[4] = h[0][2] + h[2][0];
    e_voigt[5] = h[0][1] + h[1][0];
}

__device__ __forceinline__ void extract_lame_dev(
    const DeviceElasticMaterial &mat, double &lam_out, double &mu_out)
{
    const double mu = (mat.c_voigt[3][3] + mat.c_voigt[4][4] + mat.c_voigt[5][5]) / 3.0;
    const double k_bulk = (mat.c_voigt[0][0] + mat.c_voigt[1][1] + mat.c_voigt[2][2]
                         + 2.0 * (mat.c_voigt[0][1] + mat.c_voigt[0][2] + mat.c_voigt[1][2])) / 9.0;
    mu_out = (mu > 0.0) ? mu : 1.0;
    lam_out = k_bulk - (2.0 / 3.0) * mu_out;
}

__device__ bool eval_constitutive_v22_dev(
    const DeviceElasticMaterial &mat,
    uint32_t mat_kin,
    uint32_t mat_con,
    const double e_voigt[6],
    double j_det,
    double &psi_out,
    double s_voigt_out[6],
    double d_mat_out[6][6])
{
    if (mat_kin == FULLMAG_FDM_KINEMATICS_SMALL_STRAIN || mat_con == FULLMAG_FDM_CONSTITUTIVE_SVK) {
        double psi = 0.0;
        for (int i = 0; i < 6; ++i) {
            double si = 0.0;
            for (int j = 0; j < 6; ++j) {
                const double cij = mat.c_voigt[i][j];
                d_mat_out[i][j] = cij;
                si += cij * e_voigt[j];
            }
            s_voigt_out[i] = si;
            psi += 0.5 * e_voigt[i] * si;
        }
        psi_out = psi;
        return isfinite(psi);
    }
    if (!(j_det > 0.0) || !isfinite(j_det)) return false;

    double c_mat[3][3]{};
    c_mat[0][0] = 1.0 + 2.0 * e_voigt[0];
    c_mat[1][1] = 1.0 + 2.0 * e_voigt[1];
    c_mat[2][2] = 1.0 + 2.0 * e_voigt[2];
    c_mat[1][2] = c_mat[2][1] = e_voigt[3];
    c_mat[0][2] = c_mat[2][0] = e_voigt[4];
    c_mat[0][1] = c_mat[1][0] = e_voigt[5];

    double cinv[3][3]{};
    double det_c = 0.0;
    if (!inv_sym3x3_dev(c_mat, cinv, det_c)) return false;

    double lam = 0.0, mu = 0.0;
    extract_lame_dev(mat, lam, mu);
    const double ln_j = (fabs(j_det - 1.0) < 1.0e-4) ? log1p(j_det - 1.0) : log(j_det);
    const double tr_2e = 2.0 * (e_voigt[0] + e_voigt[1] + e_voigt[2]);
    psi_out = 0.5 * mu * tr_2e - mu * ln_j + 0.5 * lam * ln_j * ln_j;

    const double coeff_cinv = lam * ln_j - mu;
    s_voigt_out[0] = mu + coeff_cinv * cinv[0][0];
    s_voigt_out[1] = mu + coeff_cinv * cinv[1][1];
    s_voigt_out[2] = mu + coeff_cinv * cinv[2][2];
    s_voigt_out[3] = coeff_cinv * cinv[1][2];
    s_voigt_out[4] = coeff_cinv * cinv[0][2];
    s_voigt_out[5] = coeff_cinv * cinv[0][1];

    const int vi[6] = {0, 1, 2, 1, 0, 0};
    const int vj[6] = {0, 1, 2, 2, 2, 1};
    const double mu_eff = mu - lam * ln_j;
    for (int p = 0; p < 6; ++p) {
        const int i = vi[p], j = vj[p];
        for (int q = 0; q < 6; ++q) {
            const int k = vi[q], l = vj[q];
            const double val = lam * cinv[i][j] * cinv[k][l]
                             + mu_eff * (cinv[i][k] * cinv[j][l] + cinv[i][l] * cinv[j][k]);
            d_mat_out[p][q] = val;
        }
    }
    return isfinite(psi_out);
}

__device__ __forceinline__ void cell_normal_faces_dev(
    const PaddedGridDims &d, uint8_t axis, uint32_t ix, uint32_t iy, uint32_t iz,
    uint32_t &f0, uint32_t &f1)
{
    if (axis == 0u) {
        const uint32_t ixp = d.periodic[0] ? ((ix + 1u) % d.nx) : (ix + 1u);
        f0 = (iz * d.ny + iy) * d.fx_nx + ix;
        f1 = (iz * d.ny + iy) * d.fx_nx + ixp;
    } else if (axis == 1u) {
        const uint32_t iyp = d.periodic[1] ? ((iy + 1u) % d.ny) : (iy + 1u);
        f0 = (iz * d.fy_ny + iy) * d.nx + ix;
        f1 = (iz * d.fy_ny + iyp) * d.nx + ix;
    } else {
        const uint32_t izp = d.periodic[2] ? ((iz + 1u) % d.nz) : (iz + 1u);
        f0 = (iz * d.ny + iy) * d.nx + ix;
        f1 = (izp * d.ny + iy) * d.nx + ix;
    }
}

__device__ __forceinline__ void cell_four_edges_dev(
    const PaddedGridDims &d, const uint32_t edge_dims[3][3],
    uint8_t fam, uint32_t ix, uint32_t iy, uint32_t iz, uint32_t out[4])
{
    const uint32_t ixp = d.periodic[0] ? ((ix + 1u) % d.nx) : (ix + 1u);
    const uint32_t iyp = d.periodic[1] ? ((iy + 1u) % d.ny) : (iy + 1u);
    const uint32_t izp = d.periodic[2] ? ((iz + 1u) % d.nz) : (iz + 1u);
    if (fam == 0u) {
        const uint32_t ex = edge_dims[0][0], ey = edge_dims[0][1];
        out[0] = (iz * ey + iy) * ex + ix;
        out[1] = (iz * ey + iyp) * ex + ix;
        out[2] = (izp * ey + iy) * ex + ix;
        out[3] = (izp * ey + iyp) * ex + ix;
    } else if (fam == 1u) {
        const uint32_t ex = edge_dims[1][0], ey = edge_dims[1][1];
        out[0] = (iz * ey + iy) * ex + ix;
        out[1] = (iz * ey + iy) * ex + ixp;
        out[2] = (izp * ey + iy) * ex + ix;
        out[3] = (izp * ey + iy) * ex + ixp;
    } else {
        const uint32_t ex = edge_dims[2][0], ey = edge_dims[2][1];
        out[0] = (iz * ey + iy) * ex + ix;
        out[1] = (iz * ey + iy) * ex + ixp;
        out[2] = (iz * ey + iyp) * ex + ix;
        out[3] = (iz * ey + iyp) * ex + ixp;
    }
}

struct V22PackView {
    uint64_t off_ux, off_uy, off_uz, off_usp, off_g, off_w, n_pack;
    uint32_t n_fx, n_fy, n_fz, n_split, n_ghost, n_slip;
    uint32_t edge_dims[3][3];
    bool has_schoenberg;
    bool has_green_lagrange;
    bool has_offdiag_interface;
    bool plane_stress_2d;
};

inline V22PackView make_pack_view(const ElastodynamicsDeviceWorkspace &ws) {
    V22PackView v{};
    v.off_ux = ws.v22.off_ux;
    v.off_uy = ws.v22.off_uy;
    v.off_uz = ws.v22.off_uz;
    v.off_usp = ws.v22.off_usp;
    v.off_g = ws.v22.off_g;
    v.off_w = ws.v22.off_w;
    v.n_pack = ws.v22.n_pack;
    v.n_fx = static_cast<uint32_t>(ws.n_fx);
    v.n_fy = static_cast<uint32_t>(ws.n_fy);
    v.n_fz = static_cast<uint32_t>(ws.n_fz);
    v.n_split = ws.v22.n_split;
    v.n_ghost = ws.n_ghost;
    v.n_slip = ws.v22.n_slip;
    for (int f = 0; f < 3; ++f)
        for (int a = 0; a < 3; ++a)
            v.edge_dims[f][a] = ws.edge_dims[f][a];
    v.has_schoenberg = ws.v22.has_schoenberg;
    v.has_green_lagrange = ws.v22.has_green_lagrange;
    v.has_offdiag_interface = ws.v22.has_offdiag_interface;
    v.plane_stress_2d = ws.plane_stress_2d;
    return v;
}

__device__ __forceinline__ uint64_t pack_face_off_dev(const V22PackView &pv, uint8_t axis) {
    if (axis == 0u) return pv.off_ux;
    if (axis == 1u) return pv.off_uy;
    return pv.off_uz;
}

__device__ __forceinline__ double read_face_avg_dev(
    const double *pack, const V22PackView &pv, uint8_t axis, int32_t f_idx,
    const uint32_t *face_to_split)
{
    const double um = pack[pack_face_off_dev(pv, axis) + static_cast<uint32_t>(f_idx)];
    if (pv.has_schoenberg && face_to_split != nullptr) {
        const uint32_t sp = face_to_split[f_idx];
        if (sp != UINT32_MAX) return 0.5 * (um + pack[pv.off_usp + sp]);
    }
    return um;
}

__device__ __forceinline__ void add_face_or_split_dev(
    double *pack_out, const V22PackView &pv, uint8_t axis, int32_t f_idx, double val,
    const uint32_t *face_to_split)
{
    if (f_idx < 0 || val == 0.0) return;
    if (pv.has_schoenberg && face_to_split != nullptr) {
        const uint32_t sp = face_to_split[f_idx];
        if (sp != UINT32_MAX) {
            atomicAdd(&pack_out[pack_face_off_dev(pv, axis) + static_cast<uint32_t>(f_idx)], 0.5 * val);
            atomicAdd(&pack_out[pv.off_usp + sp], 0.5 * val);
            return;
        }
    }
    atomicAdd(&pack_out[pack_face_off_dev(pv, axis) + static_cast<uint32_t>(f_idx)], val);
}

__device__ __forceinline__ void read_cell_normal_pair_dev(
    const PaddedGridDims &d, const V22PackView &pv, uint8_t axis,
    uint32_t ix, uint32_t iy, uint32_t iz,
    const double *pack, const uint32_t *face_to_split,
    double &u0, double &u1)
{
    uint32_t f0 = 0u, f1 = 0u;
    cell_normal_faces_dev(d, axis, ix, iy, iz, f0, f1);
    const uint64_t off = pack_face_off_dev(pv, axis);
    if (pv.has_schoenberg && face_to_split != nullptr) {
        const uint32_t sp = face_to_split[f0];
        u0 = (sp != UINT32_MAX) ? pack[pv.off_usp + sp] : pack[off + f0];
    } else {
        u0 = pack[off + f0];
    }
    u1 = pack[off + f1];
}

/* ── Host Topology Builder for GPU Schoenberg Interfaces ── */
bool build_v22_schoenberg_topology_gpu_host(
    ElastodynamicsDeviceWorkspace &ws,
    std::vector<uint32_t> h_face_to_split[3],
    std::vector<uint32_t> h_edge_to_slip[3],
    std::string &err_out)
{
    ws.v22.h_split_faces.clear();
    ws.v22.h_slip_edges.clear();
    ws.v22.has_offdiag_interface = false;
    ws.v22.has_normal_dashpot = false;
    ws.v22.has_viscous_slip = false;
    h_face_to_split[0].assign(ws.n_fx, UINT32_MAX);
    h_face_to_split[1].assign(ws.n_fy, UINT32_MAX);
    h_face_to_split[2].assign(ws.n_fz, UINT32_MAX);
    for (int f = 0; f < 3; ++f) h_edge_to_slip[f].assign(ws.n_edges[f], UINT32_MAX);

    if (ws.v22.h_interfaces.empty()) {
        ws.v22.has_schoenberg = false;
        return true;
    }

    auto find_iface = [&](uint16_t ma, uint16_t mb, uint8_t axis) -> int {
        if (ma == 0u || mb == 0u || ma == mb) return -1;
        for (size_t i = 0; i < ws.v22.h_interfaces.size(); ++i) {
            const auto &it = ws.v22.h_interfaces[i];
            if (it.axis != axis) continue;
            if ((it.material_id_a == ma && it.material_id_b == mb) ||
                (it.material_id_a == mb && it.material_id_b == ma)) {
                return static_cast<int>(i);
            }
        }
        return -1;
    };

    const double face_area[3] = {ws.dy * ws.dz, ws.dx * ws.dz, ws.dx * ws.dy};
    const double h_ax[3] = {ws.dx, ws.dy, ws.dz};
    std::vector<DeviceFaceInfo> *face_vecs[3] = {&ws.h_faces_x, &ws.h_faces_y, &ws.h_faces_z};

    for (uint8_t ax = 0u; ax < 3u; ++ax) {
        if (ws.plane_stress_2d && ax == 2u) continue;
        auto &fvec = *face_vecs[ax];
        for (uint64_t f_idx = 0; f_idx < fvec.size(); ++f_idx) {
            auto &fi = fvec[f_idx];
            if (!fi.active || fi.is_dirichlet || fi.c_minus < 0 || fi.c_plus < 0) continue;
            const uint16_t mm = ws.h_material_id_mask[static_cast<size_t>(fi.c_minus)];
            const uint16_t mp = ws.h_material_id_mask[static_cast<size_t>(fi.c_plus)];
            const int if_idx = find_iface(mm, mp, ax);
            if (if_idx < 0) continue;

            const auto &iface = ws.v22.h_interfaces[static_cast<size_t>(if_idx)];
            const auto &mat_m = ws.h_materials[mm];
            const auto &mat_p = ws.h_materials[mp];
            const double mass_m = 0.5 * mat_m.rho * ws.vc;
            const double mass_p = 0.5 * mat_p.rho * ws.vc;
            const double ray_m = mat_m.alpha_m;
            const double ray_p = mat_p.alpha_m;
            const double abl_m = fi.abl_damping;
            const double abl_p = fi.abl_damping;

            fi.mass = mass_m;
            fi.rayleigh_damping = ray_m;
            fi.abl_damping = abl_m;

            DeviceSchoenbergFaceSplit sf{};
            sf.face_idx = static_cast<uint32_t>(f_idx);
            sf.iface_idx = static_cast<uint32_t>(if_idx);
            sf.c_minus = fi.c_minus;
            sf.c_plus = fi.c_plus;
            sf.axis = ax;
            sf.tan_axes[0] = static_cast<uint8_t>((ax + 1u) % 3u);
            sf.tan_axes[1] = static_cast<uint8_t>((ax + 2u) % 3u);
            sf.tan_slip_counts[0] = 0u;
            sf.tan_slip_counts[1] = 0u;
            sf.area = face_area[ax];
            sf.k_nn = iface.k_lab[ax][ax];
            sf.d_nn = iface.d_lab[ax][ax];
            sf.mass_minus = mass_m;
            sf.mass_plus = mass_p;
            sf.rayleigh_minus = ray_m;
            sf.rayleigh_plus = ray_p;
            sf.abl_minus = abl_m;
            sf.abl_plus = abl_p;

            const uint32_t sp_id = static_cast<uint32_t>(ws.v22.h_split_faces.size());
            h_face_to_split[ax][f_idx] = sp_id;
            ws.v22.h_split_faces.push_back(sf);
            if (iface.has_offdiag_k || iface.has_offdiag_d) ws.v22.has_offdiag_interface = true;
            if (sf.d_nn > 0.0) ws.v22.has_normal_dashpot = true;
        }
    }

    constexpr uint8_t p_ax_arr[3] = {1u, 0u, 0u};
    constexpr uint8_t q_ax_arr[3] = {2u, 2u, 1u};
    for (int fam = 0; fam < 3; ++fam) {
        if (ws.plane_stress_2d && fam != 2) continue;
        const uint8_t p_ax = p_ax_arr[fam];
        const uint8_t q_ax = q_ax_arr[fam];
        for (size_t ei = 0; ei < ws.h_edges[fam].size(); ++ei) {
            const auto &e = ws.h_edges[fam][ei];
            if (e.kind == kEdgeAir || e.n_mech == 0u || e.volume <= 0.0) continue;

            int found_if = -1;
            bool normal_is_q = true;
            if (e.f_p_m >= 0 && e.f_p_p >= 0) {
                const int32_t cm0 = e.cells[0], cm1 = e.cells[1], cp0 = e.cells[2], cp1 = e.cells[3];
                auto check_pair = [&](int32_t ca, int32_t cb, uint8_t ax_cand) -> int {
                    if (ca < 0 || cb < 0) return -1;
                    return find_iface(ws.h_material_id_mask[static_cast<size_t>(ca)],
                                      ws.h_material_id_mask[static_cast<size_t>(cb)], ax_cand);
                };
                int if_q = check_pair(cm0, cp0, q_ax);
                if (if_q < 0) if_q = check_pair(cm1, cp1, q_ax);
                if (if_q >= 0) { found_if = if_q; normal_is_q = true; }
            }
            if (found_if < 0 && e.f_q_m >= 0 && e.f_q_p >= 0) {
                const int32_t cm0 = e.cells[0], cp0 = e.cells[1], cm1 = e.cells[2], cp1 = e.cells[3];
                auto check_pair = [&](int32_t ca, int32_t cb, uint8_t ax_cand) -> int {
                    if (ca < 0 || cb < 0) return -1;
                    return find_iface(ws.h_material_id_mask[static_cast<size_t>(ca)],
                                      ws.h_material_id_mask[static_cast<size_t>(cb)], ax_cand);
                };
                int if_p = check_pair(cm0, cp0, p_ax);
                if (if_p < 0) if_p = check_pair(cm1, cp1, p_ax);
                if (if_p >= 0) { found_if = if_p; normal_is_q = false; }
            }
            if (found_if < 0) continue;

            const auto &iface = ws.v22.h_interfaces[static_cast<size_t>(found_if)];
            const uint8_t norm_ax = normal_is_q ? q_ax : p_ax;
            const uint8_t slip_comp = normal_is_q ? p_ax : q_ax;
            DeviceSchoenbergEdgeSlip se{};
            se.edge_idx = static_cast<uint32_t>(ei);
            se.iface_idx = static_cast<uint32_t>(found_if);
            se.family = static_cast<uint8_t>(fam);
            se.normal_is_q = normal_is_q ? 1u : 0u;
            se.slip_comp = slip_comp;
            se.h_axis = h_ax[norm_ax];
            se.area_e = e.volume / se.h_axis;
            se.k_slip = iface.k_lab[slip_comp][slip_comp];
            se.d_slip = iface.d_lab[slip_comp][slip_comp];
            se.bulk_drag = e.eta_eff / se.h_axis;

            const uint32_t se_id = static_cast<uint32_t>(ws.v22.h_slip_edges.size());
            h_edge_to_slip[fam][ei] = se_id;
            ws.v22.h_slip_edges.push_back(se);
            if (se.d_slip > 0.0 || se.bulk_drag > 0.0) ws.v22.has_viscous_slip = true;

            /* Link slip edge to adjacent split faces for off-diagonal K_lab/D_lab */
            const int32_t f_adj[2] = {
                normal_is_q ? e.f_q_m : e.f_p_m,
                normal_is_q ? e.f_q_p : e.f_p_p,
            };
            for (int k = 0; k < 2; ++k) {
                if (f_adj[k] < 0) continue;
                const uint32_t sp_id = h_face_to_split[norm_ax][static_cast<size_t>(f_adj[k])];
                if (sp_id == UINT32_MAX) continue;
                auto &sf = ws.v22.h_split_faces[sp_id];
                const int slot = (sf.tan_axes[0] == slip_comp) ? 0 : 1;
                if (sf.tan_slip_counts[slot] < 4u) {
                    sf.tan_slip_edges[slot][sf.tan_slip_counts[slot]++] = se_id;
                }
            }
        }
    }

    ws.v22.has_schoenberg = !ws.v22.h_split_faces.empty() || !ws.v22.h_slip_edges.empty();
    if (!ws.v22.has_schoenberg && !ws.v22.h_interfaces.empty()) {
        err_out = "elastodynamics_v22: Schoenberg interfaces matched zero internal material faces";
        return false;
    }
    return true;
}

void refine_cfl_for_schoenberg_gpu(ElastodynamicsDeviceWorkspace &ws) {
    if (!ws.v22.has_schoenberg) {
        ws.v22.dt_mech_v22_s = ws.dt_mech_s;
        return;
    }
    double omega_max = 0.0;
    const double h_ax[3] = {ws.dx, ws.dy, ws.dz};
    for (const auto &sf : ws.v22.h_split_faces) {
        const auto &mat_m = ws.h_materials[ws.h_material_id_mask[static_cast<size_t>(sf.c_minus)]];
        const auto &mat_p = ws.h_materials[ws.h_material_id_mask[static_cast<size_t>(sf.c_plus)]];
        const double k_bulk_m = sf.area * mat_m.c_voigt[sf.axis][sf.axis] / h_ax[sf.axis];
        const double k_bulk_p = sf.area * mat_p.c_voigt[sf.axis][sf.axis] / h_ax[sf.axis];
        const double k_if = sf.area * sf.k_nn;
        if (sf.mass_minus > 0.0) {
            omega_max = std::max(omega_max, std::sqrt((k_bulk_m + 2.0 * k_if) / sf.mass_minus));
        }
        if (sf.mass_plus > 0.0) {
            omega_max = std::max(omega_max, std::sqrt((k_bulk_p + 2.0 * k_if) / sf.mass_plus));
        }
    }
    if (omega_max > 0.0) {
        const double dt_if = 0.85 * (1.8 / omega_max);
        if (dt_if < ws.dt_mech_s) ws.dt_mech_s = dt_if;
    }
    ws.v22.dt_mech_v22_s = ws.dt_mech_s;
}

} // namespace

/* ============================================================================
 * Public Setup, Free, Telemetry & Snapshot Copy Entrypoints
 * ============================================================================ */

void elasto_v22_free(Context &ctx) {
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr) return;
    auto &v = ws->v22;
    ws_free(ctx, v.d_mat_kinematics);
    ws_free(ctx, v.d_mat_constitutive);
    ws_free(ctx, v.d_interfaces);
    ws_free(ctx, v.d_split_faces);
    ws_free(ctx, v.d_slip_edges);
    for (int a = 0; a < 3; ++a) {
        ws_free(ctx, v.d_face_to_split[a]);
        ws_free(ctx, v.d_edge_to_slip[a]);
        ws_free(ctx, v.d_edge_g1[a]);
        ws_free(ctx, v.d_edge_g2[a]);
        ws_free(ctx, v.d_edge_g1_dot[a]);
        ws_free(ctx, v.d_edge_g2_dot[a]);
        ws_free(ctx, v.d_edge_g1_force[a]);
        ws_free(ctx, v.d_edge_g2_force[a]);
    }
    ws_free(ctx, v.d_face_free_mask);

    ws_free(ctx, v.d_u_split_plus);
    ws_free(ctx, v.d_v_split_plus);
    ws_free(ctx, v.d_a_split_plus);
    ws_free(ctx, v.d_u_split_plus_pre);
    ws_free(ctx, v.d_v_split_plus_pre);
    ws_free(ctx, v.d_a_split_plus_pre);
    ws_free(ctx, v.d_u_split_plus_pred);
    ws_free(ctx, v.d_v_split_plus_pred);
    ws_free(ctx, v.d_a_split_plus_pred);

    ws_free(ctx, v.d_edge_slip_w);
    ws_free(ctx, v.d_edge_slip_w_dot);
    ws_free(ctx, v.d_edge_slip_w_pre);
    ws_free(ctx, v.d_edge_slip_w_dot_pre);
    ws_free(ctx, v.d_edge_slip_w_pred);
    ws_free(ctx, v.d_edge_slip_w_dot_pred);

    ws_free(ctx, v.d_gl_ghost_g);
    ws_free(ctx, v.d_gl_ghost_g_dot);
    ws_free(ctx, v.d_gl_ghost_g_pre);
    ws_free(ctx, v.d_gl_ghost_g_dot_pre);
    ws_free(ctx, v.d_gl_ghost_g_pred);
    ws_free(ctx, v.d_gl_ghost_g_dot_pred);

    ws_free(ctx, v.d_cell_f_mat);
    ws_free(ctx, v.d_cell_s_tot_mat);
    ws_free(ctx, v.d_cell_d_mat);
    ws_free(ctx, v.d_cell_h_mat);
    ws_free(ctx, v.d_cell_pk1_mat);
    ws_free(ctx, v.d_cell_e_voigt);
    ws_free(ctx, v.d_cell_s_el_voigt);
    ws_free(ctx, v.d_cell_psi);
    ws_free(ctx, v.d_cell_rot_stress);
    ws_free(ctx, v.d_cell_omega_v22);

    ws_free(ctx, v.d_pack_u);
    ws_free(ctx, v.d_pack_v);
    ws_free(ctx, v.d_pack_u_trial);
    ws_free(ctx, v.d_pack_v_trial);
    ws_free(ctx, v.d_pack_res);
    ws_free(ctx, v.d_pack_rhs);
    ws_free(ctx, v.d_pack_du);
    ws_free(ctx, v.d_pack_r);
    ws_free(ctx, v.d_pack_z);
    ws_free(ctx, v.d_pack_p);
    ws_free(ctx, v.d_pack_ap);
    ws_free(ctx, v.d_pack_diag_inv);
    ws_free(ctx, v.d_pack_u_n);
    ws_free(ctx, v.d_pack_v_n);
    ws_free(ctx, v.d_pack_a_n);
    ws_free(ctx, v.d_pack_f0);
    ws_free(ctx, v.d_pack_a_curr);
    ws_free(ctx, v.d_pack_a_pre);
    ws_free(ctx, v.d_pack_a_pred);
    ws_free(ctx, v.d_pack_tmp_dof);
    ws_free(ctx, v.d_scalars);
    ws_free(ctx, v.d_inversion_flag);

    v = DeviceV22State{};
}

bool elasto_set_v22_c(
    Context &ctx,
    const fullmag_fdm_elastodynamics_v22_desc_v1 &desc)
{
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr) {
        ctx.last_error = "elastodynamics_v22: elastodynamics workspace is not bound";
        return false;
    }
    if (desc.abi_version != FULLMAG_FDM_ELASTODYNAMICS_V22_ABI_V1 ||
        desc.struct_size != sizeof(fullmag_fdm_elastodynamics_v22_desc_v1)) {
        ctx.last_error = "elastodynamics_v22: ABI version or struct_size mismatch";
        return false;
    }
    if (ctx.precision != FULLMAG_FDM_PRECISION_DOUBLE) {
        ctx.last_error = "fdm_gpu_v22_requires_fp64: Track B2 v2.2 mechanics requires FP64 double precision";
        return false;
    }
    if (ctx.step_count != 0u || ctx.gpu_workspace_observed_step_count != 0u) {
        ctx.last_error = "elastodynamics_v22: must be configured during setup before step 1";
        return false;
    }
    if (desc.kinematics > FULLMAG_FDM_KINEMATICS_GREEN_LAGRANGE) {
        ctx.last_error = "elastodynamics_v22: unsupported kinematics enum";
        return false;
    }
    if (desc.material_count > 0u && desc.material_count != ws->material_count) {
        ctx.last_error = "elastodynamics_v22: material_count mismatch";
        return false;
    }
    if (desc.interface_count > 0u && desc.interfaces == nullptr) {
        ctx.last_error = "elastodynamics_v22: null interfaces pointer with nonzero interface_count";
        return false;
    }
    if (!std::isfinite(desc.newton_rtol) || desc.newton_rtol < 0.0 ||
        !std::isfinite(desc.newton_atol) || desc.newton_atol < 0.0) {
        ctx.last_error = "elastodynamics_v22: invalid Newton tolerances";
        return false;
    }

    /* Validate per-material kinematics/constitutive and Schoenberg interfaces */
    std::vector<uint32_t> h_mat_kin(ws->material_count + 1u, desc.kinematics);
    std::vector<uint32_t> h_mat_con(ws->material_count + 1u, FULLMAG_FDM_CONSTITUTIVE_SVK);
    bool any_gl = (desc.kinematics == FULLMAG_FDM_KINEMATICS_GREEN_LAGRANGE);
    for (uint32_t i = 0; i < ws->material_count; ++i) {
        const uint32_t k = (desc.mat_kinematics != nullptr && i < desc.material_count)
                           ? desc.mat_kinematics[i] : desc.kinematics;
        const uint32_t c = (desc.mat_constitutive_model != nullptr && i < desc.material_count)
                           ? desc.mat_constitutive_model[i] : FULLMAG_FDM_CONSTITUTIVE_SVK;
        if (k > FULLMAG_FDM_KINEMATICS_GREEN_LAGRANGE || c > FULLMAG_FDM_CONSTITUTIVE_NEO_HOOKEAN) {
            ctx.last_error = "elastodynamics_v22: invalid per-material kinematics or constitutive enum";
            return false;
        }
        if (c == FULLMAG_FDM_CONSTITUTIVE_NEO_HOOKEAN && k != FULLMAG_FDM_KINEMATICS_GREEN_LAGRANGE) {
            ctx.last_error = "elastodynamics_v22: Neo-Hookean constitutive law requires green_lagrange kinematics";
            return false;
        }
        h_mat_kin[i + 1u] = k;
        h_mat_con[i + 1u] = c;
        if (k == FULLMAG_FDM_KINEMATICS_GREEN_LAGRANGE) any_gl = true;
    }

    std::vector<DeviceSchoenbergInterface> h_ifaces;
    h_ifaces.reserve(desc.interface_count);
    for (uint64_t i = 0; i < desc.interface_count; ++i) {
        const auto &src = desc.interfaces[i];
        if (src.material_id_a == 0u || src.material_id_b == 0u ||
            src.material_id_a == src.material_id_b ||
            src.material_id_a > ws->material_count || src.material_id_b > ws->material_count ||
            src.axis > 2u) {
            ctx.last_error = "elastodynamics_v22: invalid Schoenberg interface material IDs or axis";
            return false;
        }
        DeviceSchoenbergInterface dst{};
        dst.material_id_a = src.material_id_a;
        dst.material_id_b = src.material_id_b;
        dst.axis = src.axis;
        unpack_upper6_3x3_host(src.k_lab_upper6_pa_per_m, dst.k_lab);
        unpack_upper6_3x3_host(src.d_lab_upper6_pa_s_per_m, dst.d_lab);
        if (!check_sym3_spd_psd_host(dst.k_lab, true)) {
            ctx.last_error = "elastodynamics_v22: Schoenberg K_lab must be finite and strictly SPD";
            return false;
        }
        if (!check_sym3_spd_psd_host(dst.d_lab, false)) {
            ctx.last_error = "elastodynamics_v22: Schoenberg D_lab must be finite and PSD";
            return false;
        }
        dst.has_offdiag_k = (dst.k_lab[0][1] != 0.0 || dst.k_lab[0][2] != 0.0 || dst.k_lab[1][2] != 0.0) ? 1u : 0u;
        dst.has_offdiag_d = (dst.d_lab[0][1] != 0.0 || dst.d_lab[0][2] != 0.0 || dst.d_lab[1][2] != 0.0) ? 1u : 0u;
        h_ifaces.push_back(dst);
    }

    if (ws->mode == FULLMAG_FDM_MECH_MODE_QUASISTATIC && ws->piezo.active &&
        (any_gl || !h_ifaces.empty())) {
        ctx.last_error = "fdm_gpu_quasistatic_piezo_v22_unsupported: CUDA quasistatic piezoelectricity requires small strain without slip interfaces";
        return false;
    }
    if (!any_gl && h_ifaces.empty()) {
        elasto_v22_free(ctx);
        return true;
    }

    const bool prev_setup_complete = ctx.gpu_workspace_setup_complete;
    ctx.gpu_workspace_setup_complete = false;
    auto reseal = [&]() {
        if (prev_setup_complete) context_mark_gpu_workspace_setup_complete(ctx);
    };

    elasto_v22_free(ctx);
    auto &v = ws->v22;
    v.has_v22 = true;
    v.has_green_lagrange = any_gl;
    v.kinematics = any_gl ? FULLMAG_FDM_KINEMATICS_GREEN_LAGRANGE : FULLMAG_FDM_KINEMATICS_SMALL_STRAIN;
    v.newton_max_iterations = (desc.newton_max_iterations > 0u) ? desc.newton_max_iterations : 25u;
    v.load_steps = (desc.load_steps > 0u) ? desc.load_steps : 1u;
    v.newton_rtol = (desc.newton_rtol > 0.0) ? desc.newton_rtol : 1.0e-10;
    v.newton_atol = desc.newton_atol;
    v.h_mat_kinematics = std::move(h_mat_kin);
    v.h_mat_constitutive = std::move(h_mat_con);
    v.h_interfaces = std::move(h_ifaces);

    std::vector<uint32_t> h_f2s[3], h_e2s[3];
    std::string topo_err;
    if (!build_v22_schoenberg_topology_gpu_host(*ws, h_f2s, h_e2s, topo_err)) {
        elasto_v22_free(ctx);
        ctx.last_error = topo_err;
        reseal();
        return false;
    }
    refine_cfl_for_schoenberg_gpu(*ws);

    v.n_interfaces = static_cast<uint32_t>(v.h_interfaces.size());
    v.n_split = static_cast<uint32_t>(v.h_split_faces.size());
    v.n_slip = static_cast<uint32_t>(v.h_slip_edges.size());
    v.off_ux = 0u;
    v.off_uy = ws->n_fx;
    v.off_uz = ws->n_fx + ws->n_fy;
    v.off_usp = v.off_uz + ws->n_fz;
    v.off_g = v.off_usp + v.n_split;
    v.off_w = v.off_g + ws->n_ghost;
    v.n_pack = v.off_w + v.n_slip;

    std::vector<uint8_t> h_free_mask(ws->n_fx + ws->n_fy + ws->n_fz, 0u);
    for (uint64_t f = 0; f < ws->n_fx; ++f) {
        if (ws->h_faces_x[f].active && !ws->h_faces_x[f].is_dirichlet) h_free_mask[f] = 1u;
    }
    for (uint64_t f = 0; f < ws->n_fy; ++f) {
        if (ws->h_faces_y[f].active && !ws->h_faces_y[f].is_dirichlet) h_free_mask[v.off_uy + f] = 1u;
    }
    if (!ws->plane_stress_2d) {
        for (uint64_t f = 0; f < ws->n_fz; ++f) {
            if (ws->h_faces_z[f].active && !ws->h_faces_z[f].is_dirichlet) h_free_mask[v.off_uz + f] = 1u;
        }
    }

    const uint64_t nc = ws->n_cells;
    const uint64_t np = v.n_pack;
    bool ok = true;
    /* Upload updated faces (with halved minus-side mass/damping on split faces) */
    if (v.has_schoenberg) {
        ok = ok && ws_h2d(ctx, ws->d_faces_x, ws->h_faces_x.data(), ws->n_fx, "v22.faces_x.h2d")
                && ws_h2d(ctx, ws->d_faces_y, ws->h_faces_y.data(), ws->n_fy, "v22.faces_y.h2d")
                && ws_h2d(ctx, ws->d_faces_z, ws->h_faces_z.data(), ws->n_fz, "v22.faces_z.h2d");
    }
    ok = ok && ws_alloc(ctx, v.d_mat_kinematics, v.h_mat_kinematics.size(), "v22.mat_kin")
            && ws_h2d(ctx, v.d_mat_kinematics, v.h_mat_kinematics.data(), v.h_mat_kinematics.size(), "v22.mat_kin.h2d")
            && ws_alloc(ctx, v.d_mat_constitutive, v.h_mat_constitutive.size(), "v22.mat_con")
            && ws_h2d(ctx, v.d_mat_constitutive, v.h_mat_constitutive.data(), v.h_mat_constitutive.size(), "v22.mat_con.h2d")
            && ws_alloc(ctx, v.d_face_free_mask, h_free_mask.size(), "v22.free_mask")
            && ws_h2d(ctx, v.d_face_free_mask, h_free_mask.data(), h_free_mask.size(), "v22.free_mask.h2d");

    if (ok && v.n_interfaces > 0u) {
        ok = ws_alloc(ctx, v.d_interfaces, v.n_interfaces, "v22.interfaces") &&
             ws_h2d(ctx, v.d_interfaces, v.h_interfaces.data(), v.n_interfaces, "v22.interfaces.h2d");
    }
    if (ok && v.n_split > 0u) {
        ok = ws_alloc(ctx, v.d_split_faces, v.n_split, "v22.split_faces") &&
             ws_h2d(ctx, v.d_split_faces, v.h_split_faces.data(), v.n_split, "v22.split_faces.h2d") &&
             ws_alloc(ctx, v.d_u_split_plus, v.n_split, "v22.u_sp") &&
             ws_alloc(ctx, v.d_v_split_plus, v.n_split, "v22.v_sp") &&
             ws_alloc(ctx, v.d_a_split_plus, v.n_split, "v22.a_sp") &&
             ws_alloc(ctx, v.d_u_split_plus_pre, v.n_split, "v22.u_sp_pre") &&
             ws_alloc(ctx, v.d_v_split_plus_pre, v.n_split, "v22.v_sp_pre") &&
             ws_alloc(ctx, v.d_a_split_plus_pre, v.n_split, "v22.a_sp_pre") &&
             ws_alloc(ctx, v.d_u_split_plus_pred, v.n_split, "v22.u_sp_pred") &&
             ws_alloc(ctx, v.d_v_split_plus_pred, v.n_split, "v22.v_sp_pred") &&
             ws_alloc(ctx, v.d_a_split_plus_pred, v.n_split, "v22.a_sp_pred");
    }
    if (ok && v.n_slip > 0u) {
        ok = ws_alloc(ctx, v.d_slip_edges, v.n_slip, "v22.slip_edges") &&
             ws_h2d(ctx, v.d_slip_edges, v.h_slip_edges.data(), v.n_slip, "v22.slip_edges.h2d") &&
             ws_alloc(ctx, v.d_edge_slip_w, v.n_slip, "v22.slip_w") &&
             ws_alloc(ctx, v.d_edge_slip_w_dot, v.n_slip, "v22.slip_w_dot") &&
             ws_alloc(ctx, v.d_edge_slip_w_pre, v.n_slip, "v22.slip_w_pre") &&
             ws_alloc(ctx, v.d_edge_slip_w_dot_pre, v.n_slip, "v22.slip_w_dot_pre") &&
             ws_alloc(ctx, v.d_edge_slip_w_pred, v.n_slip, "v22.slip_w_pred") &&
             ws_alloc(ctx, v.d_edge_slip_w_dot_pred, v.n_slip, "v22.slip_w_dot_pred");
    }
    if (ok && v.has_schoenberg) {
        for (int a = 0; a < 3; ++a) {
            ok = ok && ws_alloc(ctx, v.d_face_to_split[a], h_f2s[a].size(), "v22.f2s")
                    && ws_h2d(ctx, v.d_face_to_split[a], h_f2s[a].data(), h_f2s[a].size(), "v22.f2s.h2d")
                    && ws_alloc(ctx, v.d_edge_to_slip[a], h_e2s[a].size(), "v22.e2s")
                    && ws_h2d(ctx, v.d_edge_to_slip[a], h_e2s[a].data(), h_e2s[a].size(), "v22.e2s.h2d");
        }
    }
    if (ok && ws->n_ghost > 0u) {
        ok = ws_alloc(ctx, v.d_gl_ghost_g, ws->n_ghost, "v22.g") &&
             ws_alloc(ctx, v.d_gl_ghost_g_dot, ws->n_ghost, "v22.g_dot") &&
             ws_alloc(ctx, v.d_gl_ghost_g_pre, ws->n_ghost, "v22.g_pre") &&
             ws_alloc(ctx, v.d_gl_ghost_g_dot_pre, ws->n_ghost, "v22.g_dot_pre") &&
             ws_alloc(ctx, v.d_gl_ghost_g_pred, ws->n_ghost, "v22.g_pred") &&
             ws_alloc(ctx, v.d_gl_ghost_g_dot_pred, ws->n_ghost, "v22.g_dot_pred");
    }
    for (int f = 0; f < 3; ++f) {
        ok = ok && ws_alloc(ctx, v.d_edge_g1[f], ws->n_edges[f], "v22.eg1")
                && ws_alloc(ctx, v.d_edge_g2[f], ws->n_edges[f], "v22.eg2")
                && ws_alloc(ctx, v.d_edge_g1_dot[f], ws->n_edges[f], "v22.eg1_dot")
                && ws_alloc(ctx, v.d_edge_g2_dot[f], ws->n_edges[f], "v22.eg2_dot")
                && ws_alloc(ctx, v.d_edge_g1_force[f], ws->n_edges[f], "v22.eg1_f")
                && ws_alloc(ctx, v.d_edge_g2_force[f], ws->n_edges[f], "v22.eg2_f");
    }
    ok = ok && ws_alloc(ctx, v.d_cell_f_mat, 9u * nc, "v22.cell_f")
            && ws_alloc(ctx, v.d_cell_s_tot_mat, 9u * nc, "v22.cell_s_tot")
            && ws_alloc(ctx, v.d_cell_d_mat, 36u * nc, "v22.cell_d")
            && ws_alloc(ctx, v.d_cell_h_mat, 9u * nc, "v22.cell_h")
            && ws_alloc(ctx, v.d_cell_pk1_mat, 9u * nc, "v22.cell_pk1")
            && ws_alloc(ctx, v.d_cell_e_voigt, 6u * nc, "v22.cell_e")
            && ws_alloc(ctx, v.d_cell_s_el_voigt, 6u * nc, "v22.cell_s_el")
            && ws_alloc(ctx, v.d_cell_psi, nc, "v22.cell_psi")
            && ws_alloc(ctx, v.d_cell_rot_stress, 3u * nc, "v22.cell_rot")
            && ws_alloc(ctx, v.d_cell_omega_v22, 3u * nc, "v22.cell_omega");

    ok = ok && ws_alloc(ctx, v.d_pack_u, np, "v22.pack_u")
            && ws_alloc(ctx, v.d_pack_v, np, "v22.pack_v")
            && ws_alloc(ctx, v.d_pack_u_trial, np, "v22.pack_u_trial")
            && ws_alloc(ctx, v.d_pack_v_trial, np, "v22.pack_v_trial")
            && ws_alloc(ctx, v.d_pack_res, np, "v22.pack_res")
            && ws_alloc(ctx, v.d_pack_rhs, np, "v22.pack_rhs")
            && ws_alloc(ctx, v.d_pack_du, np, "v22.pack_du")
            && ws_alloc(ctx, v.d_pack_r, np, "v22.pack_r")
            && ws_alloc(ctx, v.d_pack_z, np, "v22.pack_z")
            && ws_alloc(ctx, v.d_pack_p, np, "v22.pack_p")
            && ws_alloc(ctx, v.d_pack_ap, np, "v22.pack_ap")
            && ws_alloc(ctx, v.d_pack_diag_inv, np, "v22.pack_diag_inv")
            && ws_alloc(ctx, v.d_pack_u_n, np, "v22.pack_u_n")
            && ws_alloc(ctx, v.d_pack_v_n, np, "v22.pack_v_n")
            && ws_alloc(ctx, v.d_pack_a_n, np, "v22.pack_a_n")
            && ws_alloc(ctx, v.d_pack_f0, np, "v22.pack_f0")
            && ws_alloc(ctx, v.d_pack_a_curr, np, "v22.pack_a_curr")
            && ws_alloc(ctx, v.d_pack_a_pre, np, "v22.pack_a_pre")
            && ws_alloc(ctx, v.d_pack_a_pred, np, "v22.pack_a_pred")
            && ws_alloc(ctx, v.d_pack_tmp_dof, ws->n_dof, "v22.pack_tmp_dof")
            && ws_alloc(ctx, v.d_scalars, 16u, "v22.scalars")
            && ws_alloc(ctx, v.d_inversion_flag, 1u, "v22.inv_flag");

    if (!ok) {
        elasto_v22_free(ctx);
        reseal();
        return false;
    }

    v.min_deformation_jacobian = 1.0;
    v.max_green_lagrange_strain = 0.0;
    v.last_interface_energy_j = 0.0;
    v.last_newton_iterations = 0u;
    v.total_newton_iterations = 0u;
    v.last_newton_rel_residual = 0.0;
    ws->forces_valid = false;
    reseal();
    return true;
}

bool elasto_get_v22_telemetry_c(
    const Context &ctx,
    fullmag_fdm_elastodynamics_v22_telemetry_v1 &out)
{
    if (out.abi_version != FULLMAG_FDM_ELASTODYNAMICS_V22_ABI_V1 ||
        out.struct_size != sizeof(fullmag_fdm_elastodynamics_v22_telemetry_v1)) {
        return false;
    }
    out = {};
    out.abi_version = FULLMAG_FDM_ELASTODYNAMICS_V22_ABI_V1;
    out.struct_size = static_cast<uint32_t>(sizeof(out));
    out.min_deformation_jacobian = 1.0;
    const auto *ws = ctx.elasto_ws;
    if (ws == nullptr || !ws->v22.has_v22) return true;
    out.green_lagrange_active = ws->v22.has_green_lagrange ? 1u : 0u;
    out.schoenberg_interface_count = ws->v22.n_interfaces;
    out.last_newton_iterations = ws->v22.last_newton_iterations;
    out.total_newton_iterations = ws->v22.total_newton_iterations;
    out.last_newton_rel_residual = ws->v22.last_newton_rel_residual;
    out.interface_energy_j = ws->v22.last_interface_energy_j;
    out.min_deformation_jacobian = ws->v22.min_deformation_jacobian;
    out.max_green_lagrange_strain = ws->v22.max_green_lagrange_strain;
    return true;
}

bool elasto_v22_snapshot_copy_async(Context &ctx, int dir, cudaStream_t stream) {
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr || !ws->v22.has_v22) return true;
    auto &v = ws->v22;
    auto sel = [&](double *p, double *pre, double *pred, double *&dst, double *&src) {
        if (dir == 0) { dst = pre; src = p; }
        else if (dir == 1) { dst = p; src = pre; }
        else if (dir == 2) { dst = pred; src = p; }
        else { dst = p; src = pred; }
    };
    double *dst = nullptr, *src = nullptr;
    if (v.n_split > 0u) {
        sel(v.d_u_split_plus, v.d_u_split_plus_pre, v.d_u_split_plus_pred, dst, src);
        if (!ws_d2d_async(ctx, dst, src, v.n_split, stream, "v22.snap.usp")) return false;
        sel(v.d_v_split_plus, v.d_v_split_plus_pre, v.d_v_split_plus_pred, dst, src);
        if (!ws_d2d_async(ctx, dst, src, v.n_split, stream, "v22.snap.vsp")) return false;
        sel(v.d_a_split_plus, v.d_a_split_plus_pre, v.d_a_split_plus_pred, dst, src);
        if (!ws_d2d_async(ctx, dst, src, v.n_split, stream, "v22.snap.asp")) return false;
    }
    if (v.n_slip > 0u) {
        sel(v.d_edge_slip_w, v.d_edge_slip_w_pre, v.d_edge_slip_w_pred, dst, src);
        if (!ws_d2d_async(ctx, dst, src, v.n_slip, stream, "v22.snap.w")) return false;
        sel(v.d_edge_slip_w_dot, v.d_edge_slip_w_dot_pre, v.d_edge_slip_w_dot_pred, dst, src);
        if (!ws_d2d_async(ctx, dst, src, v.n_slip, stream, "v22.snap.wdot")) return false;
    }
    if (ws->n_ghost > 0u) {
        sel(v.d_gl_ghost_g, v.d_gl_ghost_g_pre, v.d_gl_ghost_g_pred, dst, src);
        if (!ws_d2d_async(ctx, dst, src, ws->n_ghost, stream, "v22.snap.g")) return false;
        sel(v.d_gl_ghost_g_dot, v.d_gl_ghost_g_dot_pre, v.d_gl_ghost_g_dot_pred, dst, src);
        if (!ws_d2d_async(ctx, dst, src, ws->n_ghost, stream, "v22.snap.gdot")) return false;
    }
    if (v.n_pack > 0u) {
        sel(v.d_pack_a_curr, v.d_pack_a_pre, v.d_pack_a_pred, dst, src);
        if (!ws_d2d_async(ctx, dst, src, v.n_pack, stream, "v22.snap.acurr")) return false;
    }
    if (dir == 0) { v.ghost_seeded_pre = v.ghost_seeded; v.hht_initialized_pre = v.hht_initialized; }
    else if (dir == 1) { v.ghost_seeded = v.ghost_seeded_pre; v.hht_initialized = v.hht_initialized_pre; }
    else if (dir == 2) { v.ghost_seeded_pred = v.ghost_seeded; v.hht_initialized_pred = v.hht_initialized; }
    else { v.ghost_seeded = v.ghost_seeded_pred; v.hht_initialized = v.hht_initialized_pred; }
    return true;
}

/* ============================================================================
 * Part 2: Core GPU Kernels — Pack/Unpack, Edge Gradients, Forces & Tangent
 * ============================================================================ */

namespace {

__device__ __forceinline__ double avg4_dev(const double *a, const uint32_t ids[4]) {
    return 0.25 * (a[ids[0]] + a[ids[1]] + a[ids[2]] + a[ids[3]]);
}

__device__ __forceinline__ double cell_c_diag_dev(
    const uint16_t *mat_id_mask, const DeviceElasticMaterial *materials, int32_t cell_i, int comp)
{
    if (cell_i < 0) return 0.0;
    const uint16_t mid = mat_id_mask[cell_i];
    if (mid == 0u) return 0.0;
    return materials[mid].c_voigt[comp][comp];
}

__global__ void k_v22_pack_from_padded(
    PaddedGridDims d, V22PackView pv,
    const double *ux_pad, const double *uy_pad, const double *uz_pad,
    const double *u_sp, const double *g_buf, const double *w_buf,
    double *pack_out)
{
    const uint64_t tid = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (tid >= pv.n_pack) return;
    if (tid < pv.off_uy) {
        const uint32_t f = static_cast<uint32_t>(tid);
        pack_out[tid] = ux_pad[d.compact_fx_to_padded(static_cast<int32_t>(f))];
    } else if (tid < pv.off_uz) {
        const uint32_t f = static_cast<uint32_t>(tid - pv.off_uy);
        pack_out[tid] = uy_pad[d.compact_fy_to_padded(static_cast<int32_t>(f))];
    } else if (tid < pv.off_usp) {
        const uint32_t f = static_cast<uint32_t>(tid - pv.off_uz);
        pack_out[tid] = uz_pad[d.compact_fz_to_padded(static_cast<int32_t>(f))];
    } else if (tid < pv.off_g) {
        const uint32_t sp = static_cast<uint32_t>(tid - pv.off_usp);
        pack_out[tid] = (u_sp != nullptr) ? u_sp[sp] : 0.0;
    } else if (tid < pv.off_w) {
        const uint32_t gi = static_cast<uint32_t>(tid - pv.off_g);
        pack_out[tid] = (g_buf != nullptr) ? g_buf[gi] : 0.0;
    } else {
        const uint32_t si = static_cast<uint32_t>(tid - pv.off_w);
        pack_out[tid] = (w_buf != nullptr) ? w_buf[si] : 0.0;
    }
}

__global__ void k_v22_unpack_to_padded(
    PaddedGridDims d, V22PackView pv,
    const double *pack_in,
    double *ux_pad, double *uy_pad, double *uz_pad,
    double *u_sp, double *g_buf, double *w_buf)
{
    const uint64_t tid = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (tid >= pv.n_pack) return;
    const double val = pack_in[tid];
    if (tid < pv.off_uy) {
        const uint32_t f = static_cast<uint32_t>(tid);
        ux_pad[d.compact_fx_to_padded(static_cast<int32_t>(f))] = val;
    } else if (tid < pv.off_uz) {
        const uint32_t f = static_cast<uint32_t>(tid - pv.off_uy);
        uy_pad[d.compact_fy_to_padded(static_cast<int32_t>(f))] = val;
    } else if (tid < pv.off_usp) {
        const uint32_t f = static_cast<uint32_t>(tid - pv.off_uz);
        uz_pad[d.compact_fz_to_padded(static_cast<int32_t>(f))] = val;
    } else if (tid < pv.off_g) {
        if (u_sp != nullptr) u_sp[tid - pv.off_usp] = val;
    } else if (tid < pv.off_w) {
        if (g_buf != nullptr) g_buf[tid - pv.off_g] = val;
    } else {
        if (w_buf != nullptr) w_buf[tid - pv.off_w] = val;
    }
}

__global__ void k_v22_apply_dirichlet_pack(
    V22PackView pv,
    const DeviceFaceInfo *fx, const DeviceFaceInfo *fy, const DeviceFaceInfo *fz,
    double scale, double *pack_u)
{
    const uint64_t tid = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (tid >= pv.off_usp) return;
    if (tid < pv.off_uy) {
        const auto &fi = fx[tid];
        if (!fi.active) pack_u[tid] = 0.0;
        else if (fi.is_dirichlet) pack_u[tid] = scale * fi.dirichlet_value;
    } else if (tid < pv.off_uz) {
        const auto &fi = fy[tid - pv.off_uy];
        if (!fi.active) pack_u[tid] = 0.0;
        else if (fi.is_dirichlet) pack_u[tid] = scale * fi.dirichlet_value;
    } else {
        const auto &fi = fz[tid - pv.off_uz];
        if (pv.plane_stress_2d || !fi.active) pack_u[tid] = 0.0;
        else if (fi.is_dirichlet) pack_u[tid] = scale * fi.dirichlet_value;
    }
}

__global__ void k_v22_axpy(uint64_t n, double alpha, const double *x, double *y) {
    const uint64_t i = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (i < n) y[i] += alpha * x[i];
}

__global__ void k_v22_xpby(uint64_t n, const double *x, double beta, double *y) {
    const uint64_t i = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (i < n) y[i] = x[i] + beta * y[i];
}

__global__ void k_v22_lincomb2(
    uint64_t n, double a, const double *x, double b, const double *y, double *out)
{
    const uint64_t i = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (i < n) out[i] = a * x[i] + b * y[i];
}

__global__ void k_v22_jacobi_apply(
    uint64_t n, const double *r, const double *diag_inv, double *z)
{
    const uint64_t i = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (i < n) z[i] = r[i] * diag_inv[i];
}

__global__ void k_v22_dot_pair(
    uint64_t n, const double *a, const double *b, double *out_slot)
{
    __shared__ double sdata[kThreads];
    const uint32_t ltid = threadIdx.x;
    double sum = 0.0;
    for (uint64_t i = static_cast<uint64_t>(blockIdx.x) * blockDim.x + ltid;
         i < n; i += static_cast<uint64_t>(gridDim.x) * blockDim.x) {
        sum += a[i] * b[i];
    }
    sdata[ltid] = sum;
    __syncthreads();
    for (uint32_t s = kThreads >> 1u; s > 0u; s >>= 1u) {
        if (ltid < s) sdata[ltid] += sdata[ltid + s];
        __syncthreads();
    }
    if (ltid == 0u) atomicAdd(out_slot, sdata[0]);
}

__global__ void k_v22_gather_free_dof(
    V22PackView pv, uint32_t n_dof,
    const uint8_t *dof_axis, const int32_t *dof_face_idx,
    const double *pack_in, double *dof_out)
{
    const uint32_t i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= n_dof) return;
    const uint8_t ax = dof_axis[i];
    const uint32_t f = static_cast<uint32_t>(dof_face_idx[i]);
    dof_out[i] = pack_in[pack_face_off_dev(pv, ax) + f];
}

__global__ void k_v22_scatter_free_dof_with_split(
    V22PackView pv, uint32_t n_dof,
    const uint8_t *dof_axis, const int32_t *dof_face_idx,
    const uint32_t *f2s_x, const uint32_t *f2s_y, const uint32_t *f2s_z,
    const double *dof_in, double *pack_inout)
{
    const uint32_t i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= n_dof) return;
    const uint8_t ax = dof_axis[i];
    const uint32_t f = static_cast<uint32_t>(dof_face_idx[i]);
    const uint64_t idx = pack_face_off_dev(pv, ax) + f;
    const double old_v = pack_inout[idx];
    const double new_v = dof_in[i];
    pack_inout[idx] = new_v;
    if (pv.has_schoenberg) {
        const uint32_t *f2s = (ax == 0u) ? f2s_x : ((ax == 1u) ? f2s_y : f2s_z);
        if (f2s != nullptr) {
            const uint32_t sp = f2s[f];
            if (sp != UINT32_MAX) pack_inout[pv.off_usp + sp] += (new_v - old_v);
        }
    }
}

__global__ void k_v22_edge_gradients(
    PaddedGridDims d, V22PackView pv, uint8_t fam,
    const DeviceEdgeInfo *edges, uint64_t n_edges,
    const double *pack_u,
    const uint32_t *f2s_p, const uint32_t *f2s_q,
    const uint32_t *e2s, const DeviceSchoenbergEdgeSlip *slip_edges,
    double dirichlet_scale, bool subtract_slip,
    double *out_g1, double *out_g2)
{
    const uint64_t ei = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (ei >= n_edges) return;
    const auto &e = edges[ei];
    if (e.kind == kEdgeAir || e.n_mech == 0u) {
        out_g1[ei] = 0.0;
        out_g2[ei] = 0.0;
        return;
    }
    const uint8_t p_ax = (fam == kEdgeYz) ? 1u : 0u;
    const uint8_t q_ax = (fam == kEdgeXy) ? 1u : 2u;
    const double inv_dp = (p_ax == 0u) ? d.inv_dx : ((p_ax == 1u) ? d.inv_dy : d.inv_dz);
    const double inv_dq = (q_ax == 0u) ? d.inv_dx : ((q_ax == 1u) ? d.inv_dy : d.inv_dz);
    const double ud_p = dirichlet_scale * e.u_dirichlet_p;
    const double ud_q = dirichlet_scale * e.u_dirichlet_q;

    const uint32_t se_idx = (pv.has_schoenberg && e2s != nullptr) ? e2s[ei] : UINT32_MAX;
    const bool split_p = (se_idx == UINT32_MAX) || (slip_edges[se_idx].normal_is_q == 0u);
    const bool split_q = (se_idx == UINT32_MAX) || (slip_edges[se_idx].normal_is_q != 0u);
    const uint32_t *f2s_p_eff = split_p ? f2s_p : nullptr;
    const uint32_t *f2s_q_eff = split_q ? f2s_q : nullptr;

    double g1 = 0.0;
    if (e.kind == kEdgeInterior || e.kind == kEdgeDirichletP || e.kind == kEdgeGhostP) {
        if (e.f_p_m >= 0 && e.f_p_p >= 0) {
            g1 = (read_face_avg_dev(pack_u, pv, p_ax, e.f_p_p, f2s_p_eff)
                - read_face_avg_dev(pack_u, pv, p_ax, e.f_p_m, f2s_p_eff)) * inv_dq;
        } else if (e.f_p_m >= 0) {
            g1 = 2.0 * (ud_p - read_face_avg_dev(pack_u, pv, p_ax, e.f_p_m, f2s_p_eff)) * inv_dq;
        } else if (e.f_p_p >= 0) {
            g1 = 2.0 * (read_face_avg_dev(pack_u, pv, p_ax, e.f_p_p, f2s_p_eff) - ud_p) * inv_dq;
        }
    } else if (e.kind == kEdgeDirichletQ || e.kind == kEdgeCornerBothDirichlet) {
        if (e.f_p_m >= 0) g1 = 2.0 * (ud_p - read_face_avg_dev(pack_u, pv, p_ax, e.f_p_m, f2s_p_eff)) * inv_dq;
        else if (e.f_p_p >= 0) g1 = 2.0 * (read_face_avg_dev(pack_u, pv, p_ax, e.f_p_p, f2s_p_eff) - ud_p) * inv_dq;
    }

    double g2 = 0.0;
    if (e.kind == kEdgeInterior || e.kind == kEdgeDirichletQ || e.kind == kEdgeGhostQ) {
        if (e.f_q_m >= 0 && e.f_q_p >= 0) {
            g2 = (read_face_avg_dev(pack_u, pv, q_ax, e.f_q_p, f2s_q_eff)
                - read_face_avg_dev(pack_u, pv, q_ax, e.f_q_m, f2s_q_eff)) * inv_dp;
        } else if (e.f_q_m >= 0) {
            g2 = 2.0 * (ud_q - read_face_avg_dev(pack_u, pv, q_ax, e.f_q_m, f2s_q_eff)) * inv_dp;
        } else if (e.f_q_p >= 0) {
            g2 = 2.0 * (read_face_avg_dev(pack_u, pv, q_ax, e.f_q_p, f2s_q_eff) - ud_q) * inv_dp;
        }
    } else if (e.kind == kEdgeDirichletP || e.kind == kEdgeCornerBothDirichlet) {
        if (e.f_q_m >= 0) g2 = 2.0 * (ud_q - read_face_avg_dev(pack_u, pv, q_ax, e.f_q_m, f2s_q_eff)) * inv_dp;
        else if (e.f_q_p >= 0) g2 = 2.0 * (read_face_avg_dev(pack_u, pv, q_ax, e.f_q_p, f2s_q_eff) - ud_q) * inv_dp;
    }

    if (e.kind == kEdgeGhostQ && e.ghost_idx >= 0) {
        g1 = pack_u[pv.off_g + static_cast<uint32_t>(e.ghost_idx)];
    } else if (e.kind == kEdgeGhostP && e.ghost_idx >= 0) {
        g2 = pack_u[pv.off_g + static_cast<uint32_t>(e.ghost_idx)];
    } else if (e.kind == kEdgeCornerBothFree && e.ghost_idx >= 0) {
        const double s = pack_u[pv.off_g + static_cast<uint32_t>(e.ghost_idx)];
        g1 = s;
        g2 = s;
    }

    if (subtract_slip && se_idx != UINT32_MAX) {
        const auto &se = slip_edges[se_idx];
        const double slip_strain = pack_u[pv.off_w + se_idx] / se.h_axis;
        if (se.normal_is_q != 0u) g1 -= slip_strain;
        else g2 -= slip_strain;
    }
    out_g1[ei] = g1;
    out_g2[ei] = g2;
}

__global__ void k_v22_corner_opp_copy(
    V22PackView pv, const DeviceEdgeInfo *edges, uint64_t n_edges,
    const double *pack_u, double *g1, double *g2)
{
    const uint64_t ei = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (ei >= n_edges) return;
    const auto &e = edges[ei];
    if (e.kind == kEdgeCornerBothFree && e.opp_edge_idx >= 0 && e.ghost_idx >= 0) {
        const uint32_t opp = static_cast<uint32_t>(e.opp_edge_idx);
        const double om = 0.5 * (g1[opp] - g2[opp]);
        const double s = pack_u[pv.off_g + static_cast<uint32_t>(e.ghost_idx)];
        g1[ei] = s + om;
        g2[ei] = s - om;
    }
}

__global__ void k_v22_seed_ghosts_from_interior(
    PaddedGridDims d, V22PackView pv,
    const DeviceGhostEdgeRef *ghost_edges, uint32_t n_ghost,
    const DeviceEdgeInfo *edges_yz, const DeviceEdgeInfo *edges_xz, const DeviceEdgeInfo *edges_xy,
    const double *g1_yz, const double *g1_xz, const double *g1_xy,
    const double *g2_yz, const double *g2_xz, const double *g2_xy,
    double *pack_u)
{
    const uint32_t gi = blockIdx.x * blockDim.x + threadIdx.x;
    if (gi >= n_ghost) return;
    const auto &gr = ghost_edges[gi];
    const uint8_t fam = gr.family;
    const DeviceEdgeInfo *edges = (fam == 0u) ? edges_yz : ((fam == 1u) ? edges_xz : edges_xy);
    const double *eg1 = (fam == 0u) ? g1_yz : ((fam == 1u) ? g1_xz : g1_xy);
    const double *eg2 = (fam == 0u) ? g2_yz : ((fam == 1u) ? g2_xz : g2_xy);
    const auto &e = edges[gr.edge_idx];

    double sum = 0.0;
    int cnt = 0;
    for (int ci = 0; ci < 4; ++ci) {
        const int32_t cell_i = e.cells[ci];
        if (cell_i < 0) continue;
        const uint32_t cu = static_cast<uint32_t>(cell_i);
        const uint32_t ix = cu % d.nx;
        const uint32_t rem = cu / d.nx;
        const uint32_t iy = rem % d.ny;
        const uint32_t iz = rem / d.ny;
        uint32_t eids[4];
        cell_four_edges_dev(d, pv.edge_dims, fam, ix, iy, iz, eids);
        for (int k = 0; k < 4; ++k) {
            const auto &ek = edges[eids[k]];
            if (ek.kind == kEdgeAir) continue;
            if (e.kind == kEdgeGhostQ &&
                (ek.kind == kEdgeInterior || ek.kind == kEdgeDirichletP || ek.kind == kEdgeDirichletQ ||
                 ek.kind == kEdgeCornerBothDirichlet || ek.kind == kEdgeGhostP)) {
                sum += eg1[eids[k]];
                ++cnt;
            } else if (e.kind == kEdgeGhostP &&
                (ek.kind == kEdgeInterior || ek.kind == kEdgeDirichletP || ek.kind == kEdgeDirichletQ ||
                 ek.kind == kEdgeCornerBothDirichlet || ek.kind == kEdgeGhostQ)) {
                sum += eg2[eids[k]];
                ++cnt;
            } else if (e.kind == kEdgeCornerBothFree &&
                (ek.kind == kEdgeInterior || ek.kind == kEdgeDirichletP || ek.kind == kEdgeDirichletQ ||
                 ek.kind == kEdgeCornerBothDirichlet)) {
                sum += 0.5 * (eg1[eids[k]] + eg2[eids[k]]);
                ++cnt;
            }
        }
    }
    if (cnt > 0) {
        pack_u[pv.off_g + gi] = sum / static_cast<double>(cnt);
    } else if (e.kind == kEdgeGhostQ) {
        pack_u[pv.off_g + gi] = -eg2[gr.edge_idx];
    } else if (e.kind == kEdgeGhostP) {
        pack_u[pv.off_g + gi] = -eg1[gr.edge_idx];
    } else {
        pack_u[pv.off_g + gi] = 0.0;
    }
}

__global__ void k_v22_eval_cells(
    PaddedGridDims d, V22PackView pv,
    const uint16_t *mat_id_mask, const DeviceElasticMaterial *materials,
    const double *theta_cell,
    const uint32_t *mat_kin_arr, const uint32_t *mat_con_arr, uint32_t default_kin,
    const double *pack_u, const double *pack_v,
    const uint32_t *f2s_x, const uint32_t *f2s_y, const uint32_t *f2s_z,
    const double *eg1_yz, const double *eg1_xz, const double *eg1_xy,
    const double *eg2_yz, const double *eg2_xz, const double *eg2_xy,
    const double *eg1d_yz, const double *eg1d_xz, const double *eg1d_xy,
    const double *eg2d_yz, const double *eg2d_xz, const double *eg2d_xy,
    const double *m_mech, MagneticQuadrature mag_q,
    const double *drive_stress, const double *static_stress,
    double load_scale, bool include_external_loads, bool eval_h_mel,
    double *cell_f_mat, double *cell_s_tot_mat, double *cell_d_mat,
    double *cell_h_mat, double *cell_pk1_mat,
    double *cell_e_voigt, double *cell_s_el_voigt,
    double *cell_psi, double *cell_rot_stress, double *cell_omega_v22,
    double *cell_eden_mel, double *cell_h_mel_mech,
    double *eg1_force_yz, double *eg1_force_xz, double *eg1_force_xy,
    double *eg2_force_yz, double *eg2_force_xz, double *eg2_force_xy,
    double *pack_res, int *inversion_flag)
{
    const uint64_t c = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    const uint64_t nc = static_cast<uint64_t>(d.nx) * d.ny * d.nz;
    if (c >= nc) return;

    const uint16_t mid = mat_id_mask[c];
    if (mid == 0u) {
        cell_psi[c] = 0.0;
        if (cell_eden_mel != nullptr) cell_eden_mel[c] = 0.0;
        for (int i = 0; i < 6; ++i) {
            cell_e_voigt[6u * c + i] = 0.0;
            cell_s_el_voigt[6u * c + i] = 0.0;
        }
        for (int i = 0; i < 9; ++i) {
            cell_pk1_mat[9u * c + i] = 0.0;
            cell_f_mat[9u * c + i] = (i % 4 == 0) ? 1.0 : 0.0;
            cell_h_mat[9u * c + i] = 0.0;
            cell_s_tot_mat[9u * c + i] = 0.0;
        }
        for (int i = 0; i < 3; ++i) {
            cell_rot_stress[3u * c + i] = 0.0;
            cell_omega_v22[3u * c + i] = 0.0;
        }
        return;
    }

    const uint32_t ix = static_cast<uint32_t>(c % d.nx);
    const uint32_t rem = static_cast<uint32_t>(c / d.nx);
    const uint32_t iy = rem % d.ny;
    const uint32_t iz = rem / d.ny;

    const auto &mat = materials[mid];
    const uint32_t mat_kin = (mat_kin_arr != nullptr) ? mat_kin_arr[mid] : default_kin;
    const uint32_t mat_con = (mat_con_arr != nullptr) ? mat_con_arr[mid] : FULLMAG_FDM_CONSTITUTIVE_SVK;
    const bool is_ps2d = pv.plane_stress_2d;
    const bool use_virieux_split = !pv.has_green_lagrange;

    double ux0 = 0.0, ux1 = 0.0, uy0 = 0.0, uy1 = 0.0, uz0 = 0.0, uz1 = 0.0;
    read_cell_normal_pair_dev(d, pv, 0u, ix, iy, iz, pack_u, f2s_x, ux0, ux1);
    read_cell_normal_pair_dev(d, pv, 1u, ix, iy, iz, pack_u, f2s_y, uy0, uy1);
    if (!is_ps2d) read_cell_normal_pair_dev(d, pv, 2u, ix, iy, iz, pack_u, f2s_z, uz0, uz1);
    const double h00 = (ux1 - ux0) * d.inv_dx;
    const double h11 = (uy1 - uy0) * d.inv_dy;
    const double h22 = is_ps2d ? 0.0 : (uz1 - uz0) * d.inv_dz;

    uint32_t e_yz[4], e_xz[4], e_xy[4];
    cell_four_edges_dev(d, pv.edge_dims, 0u, ix, iy, iz, e_yz);
    cell_four_edges_dev(d, pv.edge_dims, 1u, ix, iy, iz, e_xz);
    cell_four_edges_dev(d, pv.edge_dims, 2u, ix, iy, iz, e_xy);
    const double h12 = is_ps2d ? 0.0 : avg4_dev(eg1_yz, e_yz);
    const double h21 = is_ps2d ? 0.0 : avg4_dev(eg2_yz, e_yz);
    const double h02 = is_ps2d ? 0.0 : avg4_dev(eg1_xz, e_xz);
    const double h20 = is_ps2d ? 0.0 : avg4_dev(eg2_xz, e_xz);
    const double h01 = avg4_dev(eg1_xy, e_xy);
    const double h10 = avg4_dev(eg2_xy, e_xy);

    const double h_mat[3][3] = {{h00, h01, h02}, {h10, h11, h12}, {h20, h21, h22}};
    double f_mat[3][3] = {
        {1.0 + h00, h01, h02},
        {h10, 1.0 + h11, h12},
        {h20, h21, 1.0 + h22},
    };
    double e_v[6]{};
    double j_det = 1.0;
    if (mat_kin == FULLMAG_FDM_KINEMATICS_GREEN_LAGRANGE) {
        gl_strain_from_h_dev(h_mat, e_v);
        j_det = det3x3_dev(f_mat);
        if (!is_ps2d && (!(j_det > 0.0) || !isfinite(j_det))) {
            atomicExch(inversion_flag, 1);
            return;
        }
    } else {
        small_strain_from_h_dev(h_mat, e_v);
    }

    double psi_el = 0.0, s_el_v[6]{}, d_mat[6][6]{};
    if (is_ps2d && mat_kin == FULLMAG_FDM_KINEMATICS_GREEN_LAGRANGE) {
        const double c22_ref = (mat.c_voigt[2][2] > 0.0) ? mat.c_voigt[2][2] : 1.0;
        double ezz = -(mat.c_voigt[2][0] * e_v[0] + mat.c_voigt[2][1] * e_v[1]
                     + mat.c_voigt[2][5] * e_v[5]) / c22_ref;
        const double det2d = f_mat[0][0] * f_mat[1][1] - f_mat[0][1] * f_mat[1][0];
        if (!(det2d > 0.0)) { atomicExch(inversion_flag, 1); return; }
        for (int it = 0; it < 20; ++it) {
            if (1.0 + 2.0 * ezz <= 1.0e-12) ezz = -0.49;
            e_v[2] = ezz;
            const double f22 = sqrt(1.0 + 2.0 * ezz);
            f_mat[2][2] = f22;
            j_det = det2d * f22;
            if (!eval_constitutive_v22_dev(mat, mat_kin, mat_con, e_v, j_det, psi_el, s_el_v, d_mat)) {
                atomicExch(inversion_flag, 1);
                return;
            }
            if (fabs(s_el_v[2]) <= 1.0e-12 * c22_ref) break;
            const double denom = (fabs(d_mat[2][2]) > 1.0e-30) ? d_mat[2][2] : c22_ref;
            ezz -= s_el_v[2] / denom;
        }
        const double d22 = (fabs(d_mat[2][2]) > 1.0e-30) ? d_mat[2][2] : 1.0;
        double d_cond[6][6]{};
        for (int i = 0; i < 6; ++i)
            for (int j = 0; j < 6; ++j)
                d_cond[i][j] = (i == 2 || j == 2) ? 0.0 : (d_mat[i][j] - d_mat[i][2] * d_mat[2][j] / d22);
        for (int i = 0; i < 6; ++i)
            for (int j = 0; j < 6; ++j) d_mat[i][j] = d_cond[i][j];
    } else if (is_ps2d) {
        const double e_in[3] = {e_v[0], e_v[1], e_v[5]};
        double s_in[3]{};
        for (int i = 0; i < 3; ++i)
            for (int j = 0; j < 3; ++j) s_in[i] += mat.ps2d_c_in_eff[i][j] * e_in[j];
        s_el_v[0] = s_in[0]; s_el_v[1] = s_in[1]; s_el_v[5] = s_in[2];
        psi_el = 0.5 * (e_in[0] * s_in[0] + e_in[1] * s_in[1] + e_in[2] * s_in[2]);
        const int idx3[3] = {0, 1, 5};
        for (int i = 0; i < 3; ++i)
            for (int j = 0; j < 3; ++j) d_mat[idx3[i]][idx3[j]] = mat.ps2d_c_in_eff[i][j];
    } else {
        if (!eval_constitutive_v22_dev(mat, mat_kin, mat_con, e_v, j_det, psi_el, s_el_v, d_mat)) {
            atomicExch(inversion_flag, 1);
            return;
        }
    }

    /* Viscous Kelvin-Voigt stress */
    double s_visc[6]{};
    if (pack_v != nullptr && mat.has_kv) {
        double vx0 = 0.0, vx1 = 0.0, vy0 = 0.0, vy1 = 0.0, vz0 = 0.0, vz1 = 0.0;
        read_cell_normal_pair_dev(d, pv, 0u, ix, iy, iz, pack_v, f2s_x, vx0, vx1);
        read_cell_normal_pair_dev(d, pv, 1u, ix, iy, iz, pack_v, f2s_y, vy0, vy1);
        if (!is_ps2d) read_cell_normal_pair_dev(d, pv, 2u, ix, iy, iz, pack_v, f2s_z, vz0, vz1);
        const double hd[3][3] = {
            {(vx1 - vx0) * d.inv_dx, avg4_dev(eg1d_xy, e_xy), is_ps2d ? 0.0 : avg4_dev(eg1d_xz, e_xz)},
            {avg4_dev(eg2d_xy, e_xy), (vy1 - vy0) * d.inv_dy, is_ps2d ? 0.0 : avg4_dev(eg1d_yz, e_yz)},
            {is_ps2d ? 0.0 : avg4_dev(eg2d_xz, e_xz), is_ps2d ? 0.0 : avg4_dev(eg2d_yz, e_yz), is_ps2d ? 0.0 : (vz1 - vz0) * d.inv_dz},
        };
        double edot[6]{};
        if (mat_kin == FULLMAG_FDM_KINEMATICS_GREEN_LAGRANGE) gl_dE_from_dH_dev(f_mat, hd, edot);
        else small_strain_from_h_dev(hd, edot);
        if (use_virieux_split) {
            const double th = theta_cell[c];
            for (int i = 0; i < 3; ++i)
                for (int j = 0; j < 3; ++j) s_visc[i] += mat.eta_voigt[i][j] * edot[j];
            if (mat.has_aniso_kv) {
                for (int i = 0; i < 6; ++i)
                    for (int j = 0; j < 6; ++j) s_visc[i] += th * mat.delta_eta_anis[i][j] * edot[j];
            }
        } else {
            for (int i = 0; i < 6; ++i)
                for (int j = 0; j < 6; ++j) s_visc[i] += mat.eta_voigt[i][j] * edot[j];
        }
    }

    const double omega_vec[3] = {
        0.5 * (h12 - h21),
        0.5 * (h02 - h20),
        0.5 * (h01 - h10),
    };
    for (int k = 0; k < 3; ++k) cell_omega_v22[3u * c + k] = omega_vec[k];

    /* Magnetoelastic + rotational + shape-rotation stresses (and optional H_mel) */
    double s_mel[6]{}, s_rot[3]{};
    double e_mel_c = 0.0;
    if (m_mech != nullptr && mat.is_magnetic) {
        double *h_mel_dst = eval_h_mel ? cell_h_mel_mech : nullptr;
        const auto res_m = evaluate_magnetic_cell(mat, mag_q, c, m_mech, e_v, omega_vec, h_mel_dst, nullptr);
        for (int i = 0; i < 6; ++i) s_mel[i] = res_m.stress[i];
        for (int i = 0; i < 3; ++i) s_rot[i] = res_m.rotation_stress[i];
        e_mel_c += res_m.energy;
        if (mat.include_shape_rotation) {
            double e_sh = 0.0, ss_sh[6]{}, sr_sh[3]{};
            eval_shape_rotation_cell_device(
                mat, mag_q, c, m_mech, e_v, omega_vec, false, e_sh, ss_sh, sr_sh, h_mel_dst);
            for (int i = 0; i < 6; ++i) s_mel[i] += ss_sh[i];
            for (int i = 0; i < 3; ++i) s_rot[i] += sr_sh[i];
            e_mel_c += e_sh;
        }
    }
    if (cell_eden_mel != nullptr) cell_eden_mel[c] = e_mel_c;
    for (int k = 0; k < 3; ++k) cell_rot_stress[3u * c + k] = s_rot[k];

    double s_tot_v[6]{};
    double psi_cell_contrib = psi_el;
    if (use_virieux_split) {
        const double th = theta_cell[c];
        double s_cell_el[6]{};
        for (int i = 0; i < 3; ++i)
            for (int j = 0; j < 3; ++j) s_cell_el[i] += mat.c_voigt[i][j] * e_v[j];
        if (mat.has_aniso_coupling) {
            for (int i = 0; i < 6; ++i)
                for (int j = 0; j < 6; ++j) s_cell_el[i] += th * mat.delta_c_anis[i][j] * e_v[j];
        }
        psi_cell_contrib = 0.0;
        for (int i = 0; i < 6; ++i) psi_cell_contrib += 0.5 * e_v[i] * s_cell_el[i];
        for (int i = 0; i < 6; ++i) {
            const double drv = (include_external_loads && drive_stress != nullptr) ? drive_stress[6u * c + i] : 0.0;
            const double st = (include_external_loads && static_stress != nullptr) ? static_stress[6u * c + i] : 0.0;
            s_tot_v[i] = s_cell_el[i] + s_visc[i] + s_mel[i] + load_scale * (drv + st);
        }
    } else {
        for (int i = 0; i < 6; ++i) {
            const double drv = (include_external_loads && drive_stress != nullptr) ? drive_stress[6u * c + i] : 0.0;
            const double st = (include_external_loads && static_stress != nullptr) ? static_stress[6u * c + i] : 0.0;
            s_tot_v[i] = s_el_v[i] + s_visc[i] + s_mel[i] + load_scale * (drv + st);
        }
    }

    double s_tot_m[3][3]{}, p_mat[3][3]{};
    voigt6_to_sym3_dev(s_tot_v, s_tot_m);
    if (mat_kin == FULLMAG_FDM_KINEMATICS_GREEN_LAGRANGE) mul3x3_dev(f_mat, s_tot_m, p_mat);
    else {
        for (int i = 0; i < 3; ++i)
            for (int j = 0; j < 3; ++j) p_mat[i][j] = s_tot_m[i][j];
    }
    p_mat[1][2] += s_rot[0]; p_mat[2][1] -= s_rot[0];
    p_mat[0][2] += s_rot[1]; p_mat[2][0] -= s_rot[1];
    p_mat[0][1] += s_rot[2]; p_mat[1][0] -= s_rot[2];

    /* Scatter cell shear stress + SO(3)-invariant stabilization to incident edges */
    double psi_stab_c = 0.0;
    double p_stab_diag[3] = {0.0, 0.0, 0.0};
    const uint32_t *e_fams[3] = {e_yz, e_xz, e_xy};
    const double *eg1_ptrs[3] = {eg1_yz, eg1_xz, eg1_xy};
    const double *eg2_ptrs[3] = {eg2_yz, eg2_xz, eg2_xy};
    double *eg1f_ptrs[3] = {eg1_force_yz, eg1_force_xz, eg1_force_xy};
    double *eg2f_ptrs[3] = {eg2_force_yz, eg2_force_xz, eg2_force_xy};
    const uint8_t p_ax_arr[3] = {1u, 0u, 0u};
    const uint8_t q_ax_arr[3] = {2u, 2u, 1u};
    const int v_idx_arr[3] = {3, 4, 5};
    for (int fam_i = 0; fam_i < 3; ++fam_i) {
        if (is_ps2d && fam_i != 2) continue;
        const uint8_t p_ax = p_ax_arr[fam_i];
        const uint8_t q_ax = q_ax_arr[fam_i];
        if (use_virieux_split) {
            const double f1 = 0.25 * d.vc * p_mat[p_ax][q_ax];
            const double f2 = 0.25 * d.vc * p_mat[q_ax][p_ax];
            for (int k = 0; k < 4; ++k) {
                const uint32_t ek = e_fams[fam_i][k];
                atomicAdd(&eg1f_ptrs[fam_i][ek], f1);
                atomicAdd(&eg2f_ptrs[fam_i][ek], f2);
            }
        } else {
            const bool is_gl = (mat_kin == FULLMAG_FDM_KINEMATICS_GREEN_LAGRANGE);
            const double f_pp = is_gl ? f_mat[p_ax][p_ax] : 1.0;
            const double f_qq = is_gl ? f_mat[q_ax][q_ax] : 1.0;
            const double h_pq = h_mat[p_ax][q_ax];
            const double h_qp = h_mat[q_ax][p_ax];
            const double mu_stab = mat.c_voigt[v_idx_arr[fam_i]][v_idx_arr[fam_i]];
            for (int k = 0; k < 4; ++k) {
                const uint32_t ek = e_fams[fam_i][k];
                const double dg1 = eg1_ptrs[fam_i][ek] - h_pq;
                const double dg2 = eg2_ptrs[fam_i][ek] - h_qp;
                const double dk = f_pp * dg1 + f_qq * dg2;
                psi_stab_c += 0.125 * mu_stab * dk * dk;
                const double sk = 0.25 * d.vc * mu_stab * dk;
                atomicAdd(&eg1f_ptrs[fam_i][ek], 0.25 * d.vc * p_mat[p_ax][q_ax] + sk * f_pp);
                atomicAdd(&eg2f_ptrs[fam_i][ek], 0.25 * d.vc * p_mat[q_ax][p_ax] + sk * f_qq);
                if (is_gl) {
                    p_stab_diag[p_ax] += sk * dg1;
                    p_stab_diag[q_ax] += sk * dg2;
                }
            }
        }
    }

    for (int i = 0; i < 3; ++i) {
        for (int j = 0; j < 3; ++j) {
            cell_h_mat[9u * c + 3u * i + j] = h_mat[i][j];
            cell_f_mat[9u * c + 3u * i + j] = f_mat[i][j];
            cell_s_tot_mat[9u * c + 3u * i + j] = s_tot_m[i][j];
        }
    }
    for (int i = 0; i < 6; ++i) {
        cell_e_voigt[6u * c + i] = e_v[i];
        cell_s_el_voigt[6u * c + i] = s_el_v[i];
        for (int j = 0; j < 6; ++j) cell_d_mat[36u * c + 6u * i + j] = d_mat[i][j];
    }
    if (mat_kin != FULLMAG_FDM_KINEMATICS_GREEN_LAGRANGE) {
        if (use_virieux_split) {
            double s_el_m[3][3]{};
            voigt6_to_sym3_dev(s_el_v, s_el_m);
            for (int i = 0; i < 3; ++i)
                for (int j = 0; j < 3; ++j) cell_pk1_mat[9u * c + 3u * i + j] = s_el_m[i][j];
        } else {
            for (int i = 0; i < 3; ++i)
                for (int j = 0; j < 3; ++j) cell_pk1_mat[9u * c + 3u * i + j] = p_mat[i][j];
        }
    }
    cell_psi[c] = psi_cell_contrib + psi_stab_c;

    /* Normal face stress divergence */
    const double p00_eff = d.vc * p_mat[0][0] + p_stab_diag[0];
    const double p11_eff = d.vc * p_mat[1][1] + p_stab_diag[1];
    const double p22_eff = d.vc * p_mat[2][2] + p_stab_diag[2];

    uint32_t fx0 = 0u, fx1 = 0u, fy0 = 0u, fy1 = 0u, fz0 = 0u, fz1 = 0u;
    cell_normal_faces_dev(d, 0u, ix, iy, iz, fx0, fx1);
    const uint32_t sp_x0 = (pv.has_schoenberg && f2s_x != nullptr) ? f2s_x[fx0] : UINT32_MAX;
    if (sp_x0 != UINT32_MAX) atomicAdd(&pack_res[pv.off_usp + sp_x0], p00_eff * d.inv_dx);
    else atomicAdd(&pack_res[pv.off_ux + fx0], p00_eff * d.inv_dx);
    atomicAdd(&pack_res[pv.off_ux + fx1], -p00_eff * d.inv_dx);

    cell_normal_faces_dev(d, 1u, ix, iy, iz, fy0, fy1);
    const uint32_t sp_y0 = (pv.has_schoenberg && f2s_y != nullptr) ? f2s_y[fy0] : UINT32_MAX;
    if (sp_y0 != UINT32_MAX) atomicAdd(&pack_res[pv.off_usp + sp_y0], p11_eff * d.inv_dy);
    else atomicAdd(&pack_res[pv.off_uy + fy0], p11_eff * d.inv_dy);
    atomicAdd(&pack_res[pv.off_uy + fy1], -p11_eff * d.inv_dy);

    if (!is_ps2d) {
        cell_normal_faces_dev(d, 2u, ix, iy, iz, fz0, fz1);
        const uint32_t sp_z0 = (pv.has_schoenberg && f2s_z != nullptr) ? f2s_z[fz0] : UINT32_MAX;
        if (sp_z0 != UINT32_MAX) atomicAdd(&pack_res[pv.off_usp + sp_z0], p22_eff * d.inv_dz);
        else atomicAdd(&pack_res[pv.off_uz + fz0], p22_eff * d.inv_dz);
        atomicAdd(&pack_res[pv.off_uz + fz1], -p22_eff * d.inv_dz);
    }
}

__global__ void k_v22_eval_edges_virieux_and_corner_adj(
    V22PackView pv,
    const DeviceEdgeInfo *edges, uint64_t n_edges,
    const double *eg1, const double *eg2,
    const double *eg1_dot, const double *eg2_dot,
    bool has_vel,
    double *eg1_force, double *eg2_force,
    double *out_edge_el_energy_slot)
{
    const uint64_t ei = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (ei >= n_edges) return;
    const auto &e = edges[ei];
    if (e.kind == kEdgeAir || e.n_mech == 0u || e.volume <= 0.0) return;

    if (!pv.has_green_lagrange) {
        const double gam = eg1[ei] + eg2[ei];
        double sig_e = e.c_eff * gam;
        if (has_vel && e.eta_eff > 0.0 && eg1_dot != nullptr && eg2_dot != nullptr) {
            sig_e += e.eta_eff * (eg1_dot[ei] + eg2_dot[ei]);
        }
        const double fe = e.volume * sig_e;
        eg1_force[ei] += fe;
        eg2_force[ei] += fe;
        if (out_edge_el_energy_slot != nullptr) {
            atomicAdd(out_edge_el_energy_slot, 0.5 * e.volume * e.c_eff * gam * gam);
        }
    }
}

__global__ void k_v22_eval_edges_corner_adjoint(
    const DeviceEdgeInfo *edges, uint64_t n_edges,
    double *eg1_force, double *eg2_force)
{
    const uint64_t ei = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (ei >= n_edges) return;
    const auto &e = edges[ei];
    if (e.kind == kEdgeCornerBothFree && e.opp_edge_idx >= 0) {
        const double om_f = 0.5 * (eg1_force[ei] - eg2_force[ei]);
        if (om_f != 0.0) {
            atomicAdd(&eg1_force[e.opp_edge_idx], om_f);
            atomicAdd(&eg2_force[e.opp_edge_idx], -om_f);
        }
    }
}

__global__ void k_v22_eval_edges_scatter(
    PaddedGridDims d, V22PackView pv, uint8_t fam,
    const DeviceEdgeInfo *edges, uint64_t n_edges,
    const uint32_t *f2s_p, const uint32_t *f2s_q,
    const uint32_t *e2s, const DeviceSchoenbergEdgeSlip *slip_edges,
    const double *eg1_force, const double *eg2_force,
    const double *bdy_dyn_traction, bool has_dyn_traction,
    const double *pack_v, double load_scale, bool include_external_loads,
    double *pack_res)
{
    const uint64_t ei = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (ei >= n_edges) return;
    const auto &e = edges[ei];
    if (e.kind == kEdgeAir || e.n_mech == 0u) return;

    const uint8_t p_ax = (fam == kEdgeYz) ? 1u : 0u;
    const uint8_t q_ax = (fam == kEdgeXy) ? 1u : 2u;
    const double inv_dp = (p_ax == 0u) ? d.inv_dx : ((p_ax == 1u) ? d.inv_dy : d.inv_dz);
    const double inv_dq = (q_ax == 0u) ? d.inv_dx : ((q_ax == 1u) ? d.inv_dy : d.inv_dz);
    const double g1f = eg1_force[ei];
    const double g2f = eg2_force[ei];

    const uint32_t se_idx = (pv.has_schoenberg && e2s != nullptr) ? e2s[ei] : UINT32_MAX;
    const bool split_p = (se_idx == UINT32_MAX) || (slip_edges[se_idx].normal_is_q == 0u);
    const bool split_q = (se_idx == UINT32_MAX) || (slip_edges[se_idx].normal_is_q != 0u);
    const uint32_t *f2s_p_eff = split_p ? f2s_p : nullptr;
    const uint32_t *f2s_q_eff = split_q ? f2s_q : nullptr;

    if (se_idx != UINT32_MAX) {
        const auto &se = slip_edges[se_idx];
        const double force_slip = (se.normal_is_q != 0u) ? (-g1f / se.h_axis) : (-g2f / se.h_axis);
        atomicAdd(&pack_res[pv.off_w + se_idx], force_slip);
    }

    double tp_ext = include_external_loads ? (load_scale * e.static_t_p_on_q) : 0.0;
    double tq_ext = include_external_loads ? (load_scale * e.static_t_q_on_p) : 0.0;
    if (include_external_loads && has_dyn_traction && bdy_dyn_traction != nullptr && e.ghost_idx >= 0) {
        tp_ext += load_scale * bdy_dyn_traction[2u * static_cast<uint32_t>(e.ghost_idx) + 0u];
        tq_ext += load_scale * bdy_dyn_traction[2u * static_cast<uint32_t>(e.ghost_idx) + 1u];
    }
    if (pack_v != nullptr && e.impedance_p > 0.0) {
        const int32_t fp_in = (e.f_p_m >= 0) ? e.f_p_m : e.f_p_p;
        if (fp_in >= 0) {
            const double area_q = 2.0 * e.volume * inv_dq;
            if (area_q > 0.0) {
                tp_ext -= (e.impedance_p / area_q) * read_face_avg_dev(pack_v, pv, p_ax, fp_in, f2s_p_eff);
            }
        }
    }
    if (pack_v != nullptr && e.impedance_q > 0.0) {
        const int32_t fq_in = (e.f_q_m >= 0) ? e.f_q_m : e.f_q_p;
        if (fq_in >= 0) {
            const double area_p = 2.0 * e.volume * inv_dp;
            if (area_p > 0.0) {
                tq_ext -= (e.impedance_q / area_p) * read_face_avg_dev(pack_v, pv, q_ax, fq_in, f2s_q_eff);
            }
        }
    }

    if (e.kind == kEdgeInterior) {
        if (e.f_p_m >= 0 && e.f_p_p >= 0) {
            const double w1 = g1f * inv_dq;
            add_face_or_split_dev(pack_res, pv, p_ax, e.f_p_m, w1, f2s_p_eff);
            add_face_or_split_dev(pack_res, pv, p_ax, e.f_p_p, -w1, f2s_p_eff);
        }
        if (e.f_q_m >= 0 && e.f_q_p >= 0) {
            const double w2 = g2f * inv_dp;
            add_face_or_split_dev(pack_res, pv, q_ax, e.f_q_m, w2, f2s_q_eff);
            add_face_or_split_dev(pack_res, pv, q_ax, e.f_q_p, -w2, f2s_q_eff);
        }
    } else if (e.kind == kEdgeDirichletQ) {
        const double w1 = 2.0 * g1f * inv_dq;
        if (e.f_p_m >= 0) add_face_or_split_dev(pack_res, pv, p_ax, e.f_p_m, w1, f2s_p_eff);
        else if (e.f_p_p >= 0) add_face_or_split_dev(pack_res, pv, p_ax, e.f_p_p, -w1, f2s_p_eff);
        if (e.f_q_m >= 0 && e.f_q_p >= 0) {
            const double w2 = g2f * inv_dp;
            add_face_or_split_dev(pack_res, pv, q_ax, e.f_q_m, w2, f2s_q_eff);
            add_face_or_split_dev(pack_res, pv, q_ax, e.f_q_p, -w2, f2s_q_eff);
        }
    } else if (e.kind == kEdgeDirichletP) {
        if (e.f_p_m >= 0 && e.f_p_p >= 0) {
            const double w1 = g1f * inv_dq;
            add_face_or_split_dev(pack_res, pv, p_ax, e.f_p_m, w1, f2s_p_eff);
            add_face_or_split_dev(pack_res, pv, p_ax, e.f_p_p, -w1, f2s_p_eff);
        }
        const double w2 = 2.0 * g2f * inv_dp;
        if (e.f_q_m >= 0) add_face_or_split_dev(pack_res, pv, q_ax, e.f_q_m, w2, f2s_q_eff);
        else if (e.f_q_p >= 0) add_face_or_split_dev(pack_res, pv, q_ax, e.f_q_p, -w2, f2s_q_eff);
    } else if (e.kind == kEdgeCornerBothDirichlet) {
        const double w1 = 2.0 * g1f * inv_dq;
        if (e.f_p_m >= 0) add_face_or_split_dev(pack_res, pv, p_ax, e.f_p_m, w1, f2s_p_eff);
        else if (e.f_p_p >= 0) add_face_or_split_dev(pack_res, pv, p_ax, e.f_p_p, -w1, f2s_p_eff);
        const double w2 = 2.0 * g2f * inv_dp;
        if (e.f_q_m >= 0) add_face_or_split_dev(pack_res, pv, q_ax, e.f_q_m, w2, f2s_q_eff);
        else if (e.f_q_p >= 0) add_face_or_split_dev(pack_res, pv, q_ax, e.f_q_p, -w2, f2s_q_eff);
    } else if (e.kind == kEdgeGhostQ && e.ghost_idx >= 0) {
        pack_res[pv.off_g + static_cast<uint32_t>(e.ghost_idx)] =
            g1f - e.volume * static_cast<double>(e.sign_q) * tp_ext;
        if (e.f_q_m >= 0 && e.f_q_p >= 0) {
            const double w2 = g2f * inv_dp;
            add_face_or_split_dev(pack_res, pv, q_ax, e.f_q_m, w2, f2s_q_eff);
            add_face_or_split_dev(pack_res, pv, q_ax, e.f_q_p, -w2, f2s_q_eff);
        } else if (e.f_q_m >= 0) {
            add_face_or_split_dev(pack_res, pv, q_ax, e.f_q_m, 2.0 * g2f * inv_dp, f2s_q_eff);
        } else if (e.f_q_p >= 0) {
            add_face_or_split_dev(pack_res, pv, q_ax, e.f_q_p, -2.0 * g2f * inv_dp, f2s_q_eff);
        }
        if (tp_ext != 0.0) {
            const double area_q = 2.0 * e.volume * inv_dq;
            const int32_t fp_in = (e.f_p_m >= 0) ? e.f_p_m : e.f_p_p;
            add_face_or_split_dev(pack_res, pv, p_ax, fp_in, area_q * tp_ext, f2s_p_eff);
        }
    } else if (e.kind == kEdgeGhostP && e.ghost_idx >= 0) {
        pack_res[pv.off_g + static_cast<uint32_t>(e.ghost_idx)] =
            g2f - e.volume * static_cast<double>(e.sign_p) * tq_ext;
        if (e.f_p_m >= 0 && e.f_p_p >= 0) {
            const double w1 = g1f * inv_dq;
            add_face_or_split_dev(pack_res, pv, p_ax, e.f_p_m, w1, f2s_p_eff);
            add_face_or_split_dev(pack_res, pv, p_ax, e.f_p_p, -w1, f2s_p_eff);
        } else if (e.f_p_m >= 0) {
            add_face_or_split_dev(pack_res, pv, p_ax, e.f_p_m, 2.0 * g1f * inv_dq, f2s_p_eff);
        } else if (e.f_p_p >= 0) {
            add_face_or_split_dev(pack_res, pv, p_ax, e.f_p_p, -2.0 * g1f * inv_dq, f2s_p_eff);
        }
        if (tq_ext != 0.0) {
            const double area_p = 2.0 * e.volume * inv_dp;
            const int32_t fq_in = (e.f_q_m >= 0) ? e.f_q_m : e.f_q_p;
            add_face_or_split_dev(pack_res, pv, q_ax, fq_in, area_p * tq_ext, f2s_q_eff);
        }
    } else if (e.kind == kEdgeCornerBothFree && e.ghost_idx >= 0) {
        pack_res[pv.off_g + static_cast<uint32_t>(e.ghost_idx)] =
            (g1f + g2f) - e.volume * (static_cast<double>(e.sign_q) * tp_ext
                                    + static_cast<double>(e.sign_p) * tq_ext);
        if (tp_ext != 0.0) {
            const double area_q = 2.0 * e.volume * inv_dq;
            const int32_t fp_in = (e.f_p_m >= 0) ? e.f_p_m : e.f_p_p;
            add_face_or_split_dev(pack_res, pv, p_ax, fp_in, area_q * tp_ext, f2s_p_eff);
        }
        if (tq_ext != 0.0) {
            const double area_p = 2.0 * e.volume * inv_dp;
            const int32_t fq_in = (e.f_q_m >= 0) ? e.f_q_m : e.f_q_p;
            add_face_or_split_dev(pack_res, pv, q_ax, fq_in, area_p * tq_ext, f2s_q_eff);
        }
    }
}

__global__ void k_v22_eval_schoenberg_faces(
    V22PackView pv,
    const DeviceSchoenbergFaceSplit *split_faces, uint32_t n_split,
    const DeviceSchoenbergInterface *interfaces,
    const double *pack_u, const double *pack_v,
    bool include_dashpot, double *pack_res, double *e_if_slot)
{
    const uint32_t sp = blockIdx.x * blockDim.x + threadIdx.x;
    if (sp >= n_split) return;
    const auto &sf = split_faces[sp];
    const auto &iface = interfaces[sf.iface_idx];
    const uint64_t off_m = pack_face_off_dev(pv, sf.axis) + sf.face_idx;
    const double wn = pack_u[pv.off_usp + sp] - pack_u[off_m];
    double t_n = sf.k_nn * wn;
    double e_loc = 0.5 * sf.area * sf.k_nn * wn * wn;

    if (iface.has_offdiag_k != 0u) {
        double w_avg[2] = {0.0, 0.0};
        for (int slot = 0; slot < 2; ++slot) {
            const int cnt = static_cast<int>(sf.tan_slip_counts[slot]);
            if (cnt == 0) continue;
            const double inv_cnt = 1.0 / static_cast<double>(cnt);
            double s = 0.0;
            for (int k = 0; k < cnt; ++k) s += pack_u[pv.off_w + sf.tan_slip_edges[slot][k]];
            w_avg[slot] = s * inv_cnt;
            const double k_nt = iface.k_lab[sf.axis][sf.tan_axes[slot]];
            if (k_nt != 0.0) {
                t_n += k_nt * w_avg[slot];
                e_loc += sf.area * k_nt * wn * w_avg[slot];
                for (int k = 0; k < cnt; ++k) {
                    atomicAdd(&pack_res[pv.off_w + sf.tan_slip_edges[slot][k]], sf.area * inv_cnt * k_nt * wn);
                }
            }
        }
        const double k_12 = iface.k_lab[sf.tan_axes[0]][sf.tan_axes[1]];
        if (k_12 != 0.0 && sf.tan_slip_counts[0] > 0u && sf.tan_slip_counts[1] > 0u) {
            e_loc += sf.area * k_12 * w_avg[0] * w_avg[1];
            const double inv0 = 1.0 / static_cast<double>(sf.tan_slip_counts[0]);
            const double inv1 = 1.0 / static_cast<double>(sf.tan_slip_counts[1]);
            for (int k = 0; k < static_cast<int>(sf.tan_slip_counts[0]); ++k) {
                atomicAdd(&pack_res[pv.off_w + sf.tan_slip_edges[0][k]], sf.area * inv0 * k_12 * w_avg[1]);
            }
            for (int k = 0; k < static_cast<int>(sf.tan_slip_counts[1]); ++k) {
                atomicAdd(&pack_res[pv.off_w + sf.tan_slip_edges[1][k]], sf.area * inv1 * k_12 * w_avg[0]);
            }
        }
    }
    if (include_dashpot && pack_v != nullptr && sf.d_nn > 0.0) {
        t_n += sf.d_nn * (pack_v[pv.off_usp + sp] - pack_v[off_m]);
    }
    const double fn_if = sf.area * t_n;
    atomicAdd(&pack_res[off_m], fn_if);
    atomicAdd(&pack_res[pv.off_usp + sp], -fn_if);
    if (e_if_slot != nullptr) atomicAdd(e_if_slot, e_loc);
}

__global__ void k_v22_eval_schoenberg_edges(
    V22PackView pv,
    const DeviceSchoenbergEdgeSlip *slip_edges, uint32_t n_slip,
    const double *pack_u, const double *pack_v,
    bool include_dashpot, double *pack_res, double *e_if_slot)
{
    const uint32_t se_idx = blockIdx.x * blockDim.x + threadIdx.x;
    if (se_idx >= n_slip) return;
    const auto &se = slip_edges[se_idx];
    const double w = pack_u[pv.off_w + se_idx];
    double t_s = se.k_slip * w;
    if (include_dashpot && pack_v != nullptr && se.d_slip > 0.0) {
        t_s += se.d_slip * pack_v[pv.off_w + se_idx];
    }
    atomicAdd(&pack_res[pv.off_w + se_idx], se.area_e * t_s);
    if (e_if_slot != nullptr) atomicAdd(e_if_slot, 0.5 * se.area_e * se.k_slip * w * w);
}

__global__ void k_v22_apply_external_and_mask_faces(
    V22PackView pv,
    const DeviceFaceInfo *fx, const DeviceFaceInfo *fy, const DeviceFaceInfo *fz,
    const uint32_t *f2s_x, const uint32_t *f2s_y, const uint32_t *f2s_z,
    const double *dyn_fx, const double *dyn_fy, const double *dyn_fz,
    bool has_dyn_face, double load_scale, bool include_external_loads,
    double *pack_res)
{
    const uint64_t tid = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (tid >= pv.off_usp) return;
    const bool x = tid < pv.off_uy;
    const bool z = tid >= pv.off_uz;
    const uint64_t f = x ? tid : tid - (z ? pv.off_uz : pv.off_uy);
    const auto &face = (x ? fx : (z ? fz : fy))[f];
    if (!face.active || face.is_dirichlet || (z && pv.plane_stress_2d)) {
        pack_res[tid] = 0.0;
        return;
    }
    if (!include_external_loads) return;

    double force = face.static_force_n;
    if (pv.has_schoenberg && force != 0.0) {
        const auto *map = x ? f2s_x : (z ? f2s_z : f2s_y);
        const uint32_t split = map ? map[f] : UINT32_MAX;
        if (split != UINT32_MAX) {
            // One thread owns this interior face and its unique plus-side slot.
            force *= 0.5;
            pack_res[pv.off_usp + split] += load_scale * force;
        }
    }
    if (has_dyn_face) force += (x ? dyn_fx : (z ? dyn_fz : dyn_fy))[f];
    pack_res[tid] += load_scale * force;
}

__global__ void k_v22_reduce_cell_summary(
    PaddedGridDims d, V22PackView pv,
    const uint16_t *mat_id_mask, const DeviceElasticMaterial *materials,
    const double *cell_f_mat, const double *cell_e_voigt, const double *cell_psi,
    const double *cell_eden_mel, const double *pack_u, const double *pack_v,
    const uint32_t *f2s_x, const uint32_t *f2s_y, const uint32_t *f2s_z,
    const DeviceFaceInfo *fx, const DeviceFaceInfo *fy, const DeviceFaceInfo *fz,
    const DeviceSchoenbergFaceSplit *split_faces, uint32_t n_split,
    double *cell_eden_el_out, double *cell_eden_kin_out,
    double *scalars_out)
{
    /* Single-block deterministic reduction -> [0]=e_el_bulk, [2]=e_mel, [3]=max_u, [4]=max_gl_e, [5]=min_j, [6]=e_kin */
    __shared__ double s_eel[kThreads], s_emel[kThreads], s_ekin[kThreads];
    __shared__ double s_maxu[kThreads], s_maxe[kThreads], s_minj[kThreads];
    const uint32_t ltid = threadIdx.x;
    const uint64_t nc = static_cast<uint64_t>(d.nx) * d.ny * d.nz;
    double loc_eel = 0.0, loc_emel = 0.0, loc_ekin = 0.0;
    double loc_maxu = 0.0, loc_maxe = 0.0, loc_minj = 1.0e300;
    bool any_active = false;

    for (uint64_t c = ltid; c < nc; c += kThreads) {
        const uint16_t mid = mat_id_mask[c];
        if (mid == 0u) {
            if (cell_eden_el_out != nullptr) cell_eden_el_out[c] = 0.0;
            if (cell_eden_kin_out != nullptr) cell_eden_kin_out[c] = 0.0;
            continue;
        }
        any_active = true;
        const double psi_c = cell_psi[c];
        if (cell_eden_el_out != nullptr) cell_eden_el_out[c] = psi_c;
        loc_eel += d.vc * psi_c;
        if (cell_eden_mel != nullptr) loc_emel += d.vc * cell_eden_mel[c];

        double f_mat[3][3];
        for (int i = 0; i < 3; ++i)
            for (int j = 0; j < 3; ++j) f_mat[i][j] = cell_f_mat[9u * c + 3u * i + j];
        const double jc = det3x3_dev(f_mat);
        if (jc < loc_minj) loc_minj = jc;
        for (int i = 0; i < 6; ++i) {
            const double val = fabs((i < 3) ? cell_e_voigt[6u * c + i] : (0.5 * cell_e_voigt[6u * c + i]));
            if (val > loc_maxe) loc_maxe = val;
        }

        const uint32_t ix = static_cast<uint32_t>(c % d.nx);
        const uint32_t rem = static_cast<uint32_t>(c / d.nx);
        const uint32_t iy = rem % d.ny;
        const uint32_t iz = rem / d.ny;
        double ux0 = 0.0, ux1 = 0.0, uy0 = 0.0, uy1 = 0.0, uz0 = 0.0, uz1 = 0.0;
        read_cell_normal_pair_dev(d, pv, 0u, ix, iy, iz, pack_u, f2s_x, ux0, ux1);
        read_cell_normal_pair_dev(d, pv, 1u, ix, iy, iz, pack_u, f2s_y, uy0, uy1);
        if (!pv.plane_stress_2d) read_cell_normal_pair_dev(d, pv, 2u, ix, iy, iz, pack_u, f2s_z, uz0, uz1);
        const double uxc = 0.5 * (ux0 + ux1);
        const double uyc = 0.5 * (uy0 + uy1);
        const double uzc = pv.plane_stress_2d ? 0.0 : 0.5 * (uz0 + uz1);
        const double umag = sqrt(uxc * uxc + uyc * uyc + uzc * uzc);
        if (umag > loc_maxu) loc_maxu = umag;

        double ekin_c = 0.0;
        if (pack_v != nullptr) {
            double vx0 = 0.0, vx1 = 0.0, vy0 = 0.0, vy1 = 0.0, vz0 = 0.0, vz1 = 0.0;
            read_cell_normal_pair_dev(d, pv, 0u, ix, iy, iz, pack_v, f2s_x, vx0, vx1);
            read_cell_normal_pair_dev(d, pv, 1u, ix, iy, iz, pack_v, f2s_y, vy0, vy1);
            if (!pv.plane_stress_2d) read_cell_normal_pair_dev(d, pv, 2u, ix, iy, iz, pack_v, f2s_z, vz0, vz1);
            const double rho = materials[mid].rho;
            ekin_c = 0.25 * rho * (vx0 * vx0 + vx1 * vx1 + vy0 * vy0 + vy1 * vy1
                                 + (pv.plane_stress_2d ? 0.0 : (vz0 * vz0 + vz1 * vz1)));
        }
        if (cell_eden_kin_out != nullptr) cell_eden_kin_out[c] = ekin_c;
    }

    /* Exact discrete kinetic energy summed over active faces + split plus faces */
    if (pack_v != nullptr) {
        for (uint64_t f = ltid; f < pv.n_fx; f += kThreads) {
            if (fx[f].active && !fx[f].is_dirichlet) {
                const double vv = pack_v[pv.off_ux + f];
                loc_ekin += 0.5 * fx[f].mass * vv * vv;
            }
        }
        for (uint64_t f = ltid; f < pv.n_fy; f += kThreads) {
            if (fy[f].active && !fy[f].is_dirichlet) {
                const double vv = pack_v[pv.off_uy + f];
                loc_ekin += 0.5 * fy[f].mass * vv * vv;
            }
        }
        if (!pv.plane_stress_2d) {
            for (uint64_t f = ltid; f < pv.n_fz; f += kThreads) {
                if (fz[f].active && !fz[f].is_dirichlet) {
                    const double vv = pack_v[pv.off_uz + f];
                    loc_ekin += 0.5 * fz[f].mass * vv * vv;
                }
            }
        }
        for (uint32_t sp = ltid; sp < n_split; sp += kThreads) {
            const double vv = pack_v[pv.off_usp + sp];
            loc_ekin += 0.5 * split_faces[sp].mass_plus * vv * vv;
        }
    }

    s_eel[ltid] = loc_eel;
    s_emel[ltid] = loc_emel;
    s_ekin[ltid] = loc_ekin;
    s_maxu[ltid] = loc_maxu;
    s_maxe[ltid] = loc_maxe;
    s_minj[ltid] = any_active ? loc_minj : 1.0e300;
    __syncthreads();
    for (uint32_t s = kThreads >> 1u; s > 0u; s >>= 1u) {
        if (ltid < s) {
            s_eel[ltid] += s_eel[ltid + s];
            s_emel[ltid] += s_emel[ltid + s];
            s_ekin[ltid] += s_ekin[ltid + s];
            if (s_maxu[ltid + s] > s_maxu[ltid]) s_maxu[ltid] = s_maxu[ltid + s];
            if (s_maxe[ltid + s] > s_maxe[ltid]) s_maxe[ltid] = s_maxe[ltid + s];
            if (s_minj[ltid + s] < s_minj[ltid]) s_minj[ltid] = s_minj[ltid + s];
        }
        __syncthreads();
    }
    if (ltid == 0u) {
        scalars_out[0] += s_eel[0]; /* adds bulk e_el to Virieux edge e_el already in [0] */
        scalars_out[2] = s_emel[0];
        scalars_out[3] = s_maxu[0];
        scalars_out[4] = s_maxe[0];
        scalars_out[5] = (s_minj[0] < 1.0e299) ? s_minj[0] : 1.0;
        scalars_out[6] = s_ekin[0];
    }
}

/* ── Consistent Tangent Matvec Kernels (K_T * p, plus HHT mass & damping) ── */
__global__ void k_v22_tangent_cells(
    PaddedGridDims d, V22PackView pv,
    const uint16_t *mat_id_mask, const DeviceElasticMaterial *materials,
    const double *theta_cell, const uint32_t *mat_kin_arr, uint32_t default_kin,
    const double *cell_f_mat, const double *cell_s_tot_mat,
    const double *cell_d_mat, const double *cell_h_mat,
    const double *eg1_yz, const double *eg1_xz, const double *eg1_xy,
    const double *eg2_yz, const double *eg2_xz, const double *eg2_xy,
    const double *pack_p,
    const uint32_t *f2s_x, const uint32_t *f2s_y, const uint32_t *f2s_z,
    const double *dg1_yz, const double *dg1_xz, const double *dg1_xy,
    const double *dg2_yz, const double *dg2_xz, const double *dg2_xy,
    double kv_coeff,
    double *deg1_force_yz, double *deg1_force_xz, double *deg1_force_xy,
    double *deg2_force_yz, double *deg2_force_xz, double *deg2_force_xy,
    double *pack_ap)
{
    const uint64_t c = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    const uint64_t nc = static_cast<uint64_t>(d.nx) * d.ny * d.nz;
    if (c >= nc) return;
    const uint16_t mid = mat_id_mask[c];
    if (mid == 0u) return;

    const uint32_t ix = static_cast<uint32_t>(c % d.nx);
    const uint32_t rem = static_cast<uint32_t>(c / d.nx);
    const uint32_t iy = rem % d.ny;
    const uint32_t iz = rem / d.ny;

    const auto &mat = materials[mid];
    const uint32_t mat_kin = (mat_kin_arr != nullptr) ? mat_kin_arr[mid] : default_kin;
    const bool is_ps2d = pv.plane_stress_2d;
    const bool use_virieux_split = !pv.has_green_lagrange;
    const bool is_gl = (mat_kin == FULLMAG_FDM_KINEMATICS_GREEN_LAGRANGE);

    double px0 = 0.0, px1 = 0.0, py0 = 0.0, py1 = 0.0, pz0 = 0.0, pz1 = 0.0;
    read_cell_normal_pair_dev(d, pv, 0u, ix, iy, iz, pack_p, f2s_x, px0, px1);
    read_cell_normal_pair_dev(d, pv, 1u, ix, iy, iz, pack_p, f2s_y, py0, py1);
    if (!is_ps2d) read_cell_normal_pair_dev(d, pv, 2u, ix, iy, iz, pack_p, f2s_z, pz0, pz1);
    const double dh00 = (px1 - px0) * d.inv_dx;
    const double dh11 = (py1 - py0) * d.inv_dy;
    const double dh22 = is_ps2d ? 0.0 : (pz1 - pz0) * d.inv_dz;

    uint32_t e_yz[4], e_xz[4], e_xy[4];
    cell_four_edges_dev(d, pv.edge_dims, 0u, ix, iy, iz, e_yz);
    cell_four_edges_dev(d, pv.edge_dims, 1u, ix, iy, iz, e_xz);
    cell_four_edges_dev(d, pv.edge_dims, 2u, ix, iy, iz, e_xy);
    const double dh[3][3] = {
        {dh00, avg4_dev(dg1_xy, e_xy), is_ps2d ? 0.0 : avg4_dev(dg1_xz, e_xz)},
        {avg4_dev(dg2_xy, e_xy), dh11, is_ps2d ? 0.0 : avg4_dev(dg1_yz, e_yz)},
        {is_ps2d ? 0.0 : avg4_dev(dg2_xz, e_xz), is_ps2d ? 0.0 : avg4_dev(dg2_yz, e_yz), dh22},
    };

    double f_mat[3][3], s_tot_m[3][3], h_mat[3][3];
    for (int i = 0; i < 3; ++i) {
        for (int j = 0; j < 3; ++j) {
            f_mat[i][j] = cell_f_mat[9u * c + 3u * i + j];
            s_tot_m[i][j] = cell_s_tot_mat[9u * c + 3u * i + j];
            h_mat[i][j] = cell_h_mat[9u * c + 3u * i + j];
        }
    }

    double de_v[6]{};
    if (is_gl) gl_dE_from_dH_dev(f_mat, dh, de_v);
    else small_strain_from_h_dev(dh, de_v);

    double ds_v[6]{};
    if (use_virieux_split) {
        const double th = theta_cell[c];
        for (int i = 0; i < 3; ++i)
            for (int j = 0; j < 3; ++j) ds_v[i] += mat.c_voigt[i][j] * de_v[j];
        if (mat.has_aniso_coupling) {
            for (int i = 0; i < 6; ++i)
                for (int j = 0; j < 6; ++j) ds_v[i] += th * mat.delta_c_anis[i][j] * de_v[j];
        }
        if (kv_coeff > 0.0 && mat.has_kv) {
            for (int i = 0; i < 3; ++i)
                for (int j = 0; j < 3; ++j) ds_v[i] += kv_coeff * mat.eta_voigt[i][j] * de_v[j];
            if (mat.has_aniso_kv) {
                for (int i = 0; i < 6; ++i)
                    for (int j = 0; j < 6; ++j) ds_v[i] += kv_coeff * th * mat.delta_eta_anis[i][j] * de_v[j];
            }
        }
    } else {
        for (int i = 0; i < 6; ++i) {
            double s = 0.0;
            for (int j = 0; j < 6; ++j) s += cell_d_mat[36u * c + 6u * i + j] * de_v[j];
            if (kv_coeff > 0.0 && mat.has_kv) {
                for (int j = 0; j < 6; ++j) s += kv_coeff * mat.eta_voigt[i][j] * de_v[j];
            }
            ds_v[i] = s;
        }
    }

    double ds_m[3][3]{}, dp_mat[3][3]{};
    voigt6_to_sym3_dev(ds_v, ds_m);
    if (is_gl) {
        double p1[3][3]{}, p2[3][3]{};
        mul3x3_dev(dh, s_tot_m, p1);
        mul3x3_dev(f_mat, ds_m, p2);
        for (int i = 0; i < 3; ++i)
            for (int j = 0; j < 3; ++j) dp_mat[i][j] = p1[i][j] + p2[i][j];
    } else {
        for (int i = 0; i < 3; ++i)
            for (int j = 0; j < 3; ++j) dp_mat[i][j] = ds_m[i][j];
    }

    double dp_stab_diag[3] = {0.0, 0.0, 0.0};
    const uint32_t *e_fams[3] = {e_yz, e_xz, e_xy};
    const double *eg1_ptrs[3] = {eg1_yz, eg1_xz, eg1_xy};
    const double *eg2_ptrs[3] = {eg2_yz, eg2_xz, eg2_xy};
    const double *dg1_ptrs[3] = {dg1_yz, dg1_xz, dg1_xy};
    const double *dg2_ptrs[3] = {dg2_yz, dg2_xz, dg2_xy};
    double *deg1f_ptrs[3] = {deg1_force_yz, deg1_force_xz, deg1_force_xy};
    double *deg2f_ptrs[3] = {deg2_force_yz, deg2_force_xz, deg2_force_xy};
    const uint8_t p_ax_arr[3] = {1u, 0u, 0u};
    const uint8_t q_ax_arr[3] = {2u, 2u, 1u};
    const int v_idx_arr[3] = {3, 4, 5};
    for (int fam_i = 0; fam_i < 3; ++fam_i) {
        if (is_ps2d && fam_i != 2) continue;
        const uint8_t p_ax = p_ax_arr[fam_i];
        const uint8_t q_ax = q_ax_arr[fam_i];
        if (use_virieux_split) {
            const double df1 = 0.25 * d.vc * dp_mat[p_ax][q_ax];
            const double df2 = 0.25 * d.vc * dp_mat[q_ax][p_ax];
            for (int k = 0; k < 4; ++k) {
                const uint32_t ek = e_fams[fam_i][k];
                atomicAdd(&deg1f_ptrs[fam_i][ek], df1);
                atomicAdd(&deg2f_ptrs[fam_i][ek], df2);
            }
        } else {
            const double f_pp = is_gl ? f_mat[p_ax][p_ax] : 1.0;
            const double f_qq = is_gl ? f_mat[q_ax][q_ax] : 1.0;
            const double df_pp = is_gl ? dh[p_ax][p_ax] : 0.0;
            const double df_qq = is_gl ? dh[q_ax][q_ax] : 0.0;
            const double h_pq = h_mat[p_ax][q_ax];
            const double h_qp = h_mat[q_ax][p_ax];
            const double dh_pq = dh[p_ax][q_ax];
            const double dh_qp = dh[q_ax][p_ax];
            const double mu_stab = mat.c_voigt[v_idx_arr[fam_i]][v_idx_arr[fam_i]];
            for (int k = 0; k < 4; ++k) {
                const uint32_t ek = e_fams[fam_i][k];
                const double dg1 = eg1_ptrs[fam_i][ek] - h_pq;
                const double dg2 = eg2_ptrs[fam_i][ek] - h_qp;
                const double ddg1 = dg1_ptrs[fam_i][ek] - dh_pq;
                const double ddg2 = dg2_ptrs[fam_i][ek] - dh_qp;
                const double dk = f_pp * dg1 + f_qq * dg2;
                const double ddk = df_pp * dg1 + f_pp * ddg1 + df_qq * dg2 + f_qq * ddg2;
                const double sk = 0.25 * d.vc * mu_stab * dk;
                const double dsk = 0.25 * d.vc * mu_stab * ddk;
                atomicAdd(&deg1f_ptrs[fam_i][ek], 0.25 * d.vc * dp_mat[p_ax][q_ax] + dsk * f_pp + sk * df_pp);
                atomicAdd(&deg2f_ptrs[fam_i][ek], 0.25 * d.vc * dp_mat[q_ax][p_ax] + dsk * f_qq + sk * df_qq);
                if (is_gl) {
                    dp_stab_diag[p_ax] += dsk * dg1 + sk * ddg1;
                    dp_stab_diag[q_ax] += dsk * dg2 + sk * ddg2;
                }
            }
        }
    }

    const double dp00 = d.vc * dp_mat[0][0] + dp_stab_diag[0];
    const double dp11 = d.vc * dp_mat[1][1] + dp_stab_diag[1];
    const double dp22 = d.vc * dp_mat[2][2] + dp_stab_diag[2];

    uint32_t fx0 = 0u, fx1 = 0u, fy0 = 0u, fy1 = 0u, fz0 = 0u, fz1 = 0u;
    cell_normal_faces_dev(d, 0u, ix, iy, iz, fx0, fx1);
    const uint32_t sp_x0 = (pv.has_schoenberg && f2s_x != nullptr) ? f2s_x[fx0] : UINT32_MAX;
    if (sp_x0 != UINT32_MAX) atomicAdd(&pack_ap[pv.off_usp + sp_x0], -dp00 * d.inv_dx);
    else atomicAdd(&pack_ap[pv.off_ux + fx0], -dp00 * d.inv_dx);
    atomicAdd(&pack_ap[pv.off_ux + fx1], dp00 * d.inv_dx);

    cell_normal_faces_dev(d, 1u, ix, iy, iz, fy0, fy1);
    const uint32_t sp_y0 = (pv.has_schoenberg && f2s_y != nullptr) ? f2s_y[fy0] : UINT32_MAX;
    if (sp_y0 != UINT32_MAX) atomicAdd(&pack_ap[pv.off_usp + sp_y0], -dp11 * d.inv_dy);
    else atomicAdd(&pack_ap[pv.off_uy + fy0], -dp11 * d.inv_dy);
    atomicAdd(&pack_ap[pv.off_uy + fy1], dp11 * d.inv_dy);

    if (!is_ps2d) {
        cell_normal_faces_dev(d, 2u, ix, iy, iz, fz0, fz1);
        const uint32_t sp_z0 = (pv.has_schoenberg && f2s_z != nullptr) ? f2s_z[fz0] : UINT32_MAX;
        if (sp_z0 != UINT32_MAX) atomicAdd(&pack_ap[pv.off_usp + sp_z0], -dp22 * d.inv_dz);
        else atomicAdd(&pack_ap[pv.off_uz + fz0], -dp22 * d.inv_dz);
        atomicAdd(&pack_ap[pv.off_uz + fz1], dp22 * d.inv_dz);
    }
}

__global__ void k_v22_tangent_edges_virieux(
    V22PackView pv, const DeviceEdgeInfo *edges, uint64_t n_edges,
    const double *dg1, const double *dg2, double kv_coeff,
    double *deg1_force, double *deg2_force)
{
    const uint64_t ei = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (ei >= n_edges || pv.has_green_lagrange) return;
    const auto &e = edges[ei];
    if (e.kind == kEdgeAir || e.n_mech == 0u || e.volume <= 0.0) return;
    const double dfe = e.volume * (e.c_eff + kv_coeff * e.eta_eff) * (dg1[ei] + dg2[ei]);
    deg1_force[ei] += dfe;
    deg2_force[ei] += dfe;
}

__global__ void k_v22_tangent_edges_scatter(
    PaddedGridDims d, V22PackView pv, uint8_t fam,
    const DeviceEdgeInfo *edges, uint64_t n_edges,
    const uint32_t *f2s_p, const uint32_t *f2s_q,
    const uint32_t *e2s, const DeviceSchoenbergEdgeSlip *slip_edges,
    const double *deg1_force, const double *deg2_force,
    const double *pack_p, double damp_coeff, double *pack_ap)
{
    const uint64_t ei = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (ei >= n_edges) return;
    const auto &e = edges[ei];
    if (e.kind == kEdgeAir || e.n_mech == 0u) return;

    const uint8_t p_ax = (fam == kEdgeYz) ? 1u : 0u;
    const uint8_t q_ax = (fam == kEdgeXy) ? 1u : 2u;
    const double inv_dp = (p_ax == 0u) ? d.inv_dx : ((p_ax == 1u) ? d.inv_dy : d.inv_dz);
    const double inv_dq = (q_ax == 0u) ? d.inv_dx : ((q_ax == 1u) ? d.inv_dy : d.inv_dz);
    const double g1f = deg1_force[ei];
    const double g2f = deg2_force[ei];

    const uint32_t se_idx = (pv.has_schoenberg && e2s != nullptr) ? e2s[ei] : UINT32_MAX;
    const bool split_p = (se_idx == UINT32_MAX) || (slip_edges[se_idx].normal_is_q == 0u);
    const bool split_q = (se_idx == UINT32_MAX) || (slip_edges[se_idx].normal_is_q != 0u);
    const uint32_t *f2s_p_eff = split_p ? f2s_p : nullptr;
    const uint32_t *f2s_q_eff = split_q ? f2s_q : nullptr;

    if (se_idx != UINT32_MAX) {
        const auto &se = slip_edges[se_idx];
        const double df_slip = (se.normal_is_q != 0u) ? (-g1f / se.h_axis) : (-g2f / se.h_axis);
        atomicAdd(&pack_ap[pv.off_w + se_idx], df_slip);
    }

    double dtp_lk = 0.0, dtq_lk = 0.0;
    if (damp_coeff > 0.0 && e.impedance_p > 0.0) {
        const int32_t fp_in = (e.f_p_m >= 0) ? e.f_p_m : e.f_p_p;
        const double area_q = 2.0 * e.volume * inv_dq;
        if (fp_in >= 0 && area_q > 0.0) {
            dtp_lk = damp_coeff * (e.impedance_p / area_q) * read_face_avg_dev(pack_p, pv, p_ax, fp_in, f2s_p_eff);
            add_face_or_split_dev(pack_ap, pv, p_ax, fp_in, area_q * dtp_lk, f2s_p_eff);
        }
    }
    if (damp_coeff > 0.0 && e.impedance_q > 0.0) {
        const int32_t fq_in = (e.f_q_m >= 0) ? e.f_q_m : e.f_q_p;
        const double area_p = 2.0 * e.volume * inv_dp;
        if (fq_in >= 0 && area_p > 0.0) {
            dtq_lk = damp_coeff * (e.impedance_q / area_p) * read_face_avg_dev(pack_p, pv, q_ax, fq_in, f2s_q_eff);
            add_face_or_split_dev(pack_ap, pv, q_ax, fq_in, area_p * dtq_lk, f2s_q_eff);
        }
    }

    if (e.kind == kEdgeInterior) {
        if (e.f_p_m >= 0 && e.f_p_p >= 0) {
            const double w1 = g1f * inv_dq;
            add_face_or_split_dev(pack_ap, pv, p_ax, e.f_p_m, -w1, f2s_p_eff);
            add_face_or_split_dev(pack_ap, pv, p_ax, e.f_p_p, +w1, f2s_p_eff);
        }
        if (e.f_q_m >= 0 && e.f_q_p >= 0) {
            const double w2 = g2f * inv_dp;
            add_face_or_split_dev(pack_ap, pv, q_ax, e.f_q_m, -w2, f2s_q_eff);
            add_face_or_split_dev(pack_ap, pv, q_ax, e.f_q_p, +w2, f2s_q_eff);
        }
    } else if (e.kind == kEdgeDirichletQ) {
        const double w1 = 2.0 * g1f * inv_dq;
        if (e.f_p_m >= 0) add_face_or_split_dev(pack_ap, pv, p_ax, e.f_p_m, -w1, f2s_p_eff);
        else if (e.f_p_p >= 0) add_face_or_split_dev(pack_ap, pv, p_ax, e.f_p_p, +w1, f2s_p_eff);
        if (e.f_q_m >= 0 && e.f_q_p >= 0) {
            const double w2 = g2f * inv_dp;
            add_face_or_split_dev(pack_ap, pv, q_ax, e.f_q_m, -w2, f2s_q_eff);
            add_face_or_split_dev(pack_ap, pv, q_ax, e.f_q_p, +w2, f2s_q_eff);
        }
    } else if (e.kind == kEdgeDirichletP) {
        if (e.f_p_m >= 0 && e.f_p_p >= 0) {
            const double w1 = g1f * inv_dq;
            add_face_or_split_dev(pack_ap, pv, p_ax, e.f_p_m, -w1, f2s_p_eff);
            add_face_or_split_dev(pack_ap, pv, p_ax, e.f_p_p, +w1, f2s_p_eff);
        }
        const double w2 = 2.0 * g2f * inv_dp;
        if (e.f_q_m >= 0) add_face_or_split_dev(pack_ap, pv, q_ax, e.f_q_m, -w2, f2s_q_eff);
        else if (e.f_q_p >= 0) add_face_or_split_dev(pack_ap, pv, q_ax, e.f_q_p, +w2, f2s_q_eff);
    } else if (e.kind == kEdgeCornerBothDirichlet) {
        const double w1 = 2.0 * g1f * inv_dq;
        if (e.f_p_m >= 0) add_face_or_split_dev(pack_ap, pv, p_ax, e.f_p_m, -w1, f2s_p_eff);
        else if (e.f_p_p >= 0) add_face_or_split_dev(pack_ap, pv, p_ax, e.f_p_p, +w1, f2s_p_eff);
        const double w2 = 2.0 * g2f * inv_dp;
        if (e.f_q_m >= 0) add_face_or_split_dev(pack_ap, pv, q_ax, e.f_q_m, -w2, f2s_q_eff);
        else if (e.f_q_p >= 0) add_face_or_split_dev(pack_ap, pv, q_ax, e.f_q_p, +w2, f2s_q_eff);
    } else if (e.kind == kEdgeGhostQ && e.ghost_idx >= 0) {
        pack_ap[pv.off_g + static_cast<uint32_t>(e.ghost_idx)] =
            g1f + e.volume * static_cast<double>(e.sign_q) * dtp_lk;
        if (e.f_q_m >= 0 && e.f_q_p >= 0) {
            const double w2 = g2f * inv_dp;
            add_face_or_split_dev(pack_ap, pv, q_ax, e.f_q_m, -w2, f2s_q_eff);
            add_face_or_split_dev(pack_ap, pv, q_ax, e.f_q_p, +w2, f2s_q_eff);
        } else if (e.f_q_m >= 0) {
            add_face_or_split_dev(pack_ap, pv, q_ax, e.f_q_m, -2.0 * g2f * inv_dp, f2s_q_eff);
        } else if (e.f_q_p >= 0) {
            add_face_or_split_dev(pack_ap, pv, q_ax, e.f_q_p, +2.0 * g2f * inv_dp, f2s_q_eff);
        }
    } else if (e.kind == kEdgeGhostP && e.ghost_idx >= 0) {
        pack_ap[pv.off_g + static_cast<uint32_t>(e.ghost_idx)] =
            g2f + e.volume * static_cast<double>(e.sign_p) * dtq_lk;
        if (e.f_p_m >= 0 && e.f_p_p >= 0) {
            const double w1 = g1f * inv_dq;
            add_face_or_split_dev(pack_ap, pv, p_ax, e.f_p_m, -w1, f2s_p_eff);
            add_face_or_split_dev(pack_ap, pv, p_ax, e.f_p_p, +w1, f2s_p_eff);
        } else if (e.f_p_m >= 0) {
            add_face_or_split_dev(pack_ap, pv, p_ax, e.f_p_m, -2.0 * g1f * inv_dq, f2s_p_eff);
        } else if (e.f_p_p >= 0) {
            add_face_or_split_dev(pack_ap, pv, p_ax, e.f_p_p, +2.0 * g1f * inv_dq, f2s_p_eff);
        }
    } else if (e.kind == kEdgeCornerBothFree && e.ghost_idx >= 0) {
        pack_ap[pv.off_g + static_cast<uint32_t>(e.ghost_idx)] =
            (g1f + g2f) + e.volume * (static_cast<double>(e.sign_q) * dtp_lk
                                    + static_cast<double>(e.sign_p) * dtq_lk);
    }
}

__global__ void k_v22_tangent_schoenberg_faces(
    V22PackView pv,
    const DeviceSchoenbergFaceSplit *split_faces, uint32_t n_split,
    const DeviceSchoenbergInterface *interfaces,
    const double *pack_p, double damp_coeff, double *pack_ap)
{
    const uint32_t sp = blockIdx.x * blockDim.x + threadIdx.x;
    if (sp >= n_split) return;
    const auto &sf = split_faces[sp];
    const auto &iface = interfaces[sf.iface_idx];
    const uint64_t off_m = pack_face_off_dev(pv, sf.axis) + sf.face_idx;
    const double dwn = pack_p[pv.off_usp + sp] - pack_p[off_m];
    double dt_n = (sf.k_nn + damp_coeff * sf.d_nn) * dwn;
    if (iface.has_offdiag_k != 0u) {
        double dw_avg[2] = {0.0, 0.0};
        for (int slot = 0; slot < 2; ++slot) {
            const int cnt = static_cast<int>(sf.tan_slip_counts[slot]);
            if (cnt == 0) continue;
            const double inv_cnt = 1.0 / static_cast<double>(cnt);
            double s = 0.0;
            for (int k = 0; k < cnt; ++k) s += pack_p[pv.off_w + sf.tan_slip_edges[slot][k]];
            dw_avg[slot] = s * inv_cnt;
            const double k_nt = iface.k_lab[sf.axis][sf.tan_axes[slot]];
            if (k_nt != 0.0) {
                dt_n += k_nt * dw_avg[slot];
                for (int k = 0; k < cnt; ++k) {
                    atomicAdd(&pack_ap[pv.off_w + sf.tan_slip_edges[slot][k]], sf.area * inv_cnt * k_nt * dwn);
                }
            }
        }
        const double k_12 = iface.k_lab[sf.tan_axes[0]][sf.tan_axes[1]];
        if (k_12 != 0.0 && sf.tan_slip_counts[0] > 0u && sf.tan_slip_counts[1] > 0u) {
            const double inv0 = 1.0 / static_cast<double>(sf.tan_slip_counts[0]);
            const double inv1 = 1.0 / static_cast<double>(sf.tan_slip_counts[1]);
            for (int k = 0; k < static_cast<int>(sf.tan_slip_counts[0]); ++k) {
                atomicAdd(&pack_ap[pv.off_w + sf.tan_slip_edges[0][k]], sf.area * inv0 * k_12 * dw_avg[1]);
            }
            for (int k = 0; k < static_cast<int>(sf.tan_slip_counts[1]); ++k) {
                atomicAdd(&pack_ap[pv.off_w + sf.tan_slip_edges[1][k]], sf.area * inv1 * k_12 * dw_avg[0]);
            }
        }
    }
    const double dfn = sf.area * dt_n;
    atomicAdd(&pack_ap[off_m], -dfn);
    atomicAdd(&pack_ap[pv.off_usp + sp], +dfn);
}

__global__ void k_v22_tangent_schoenberg_edges(
    V22PackView pv,
    const DeviceSchoenbergEdgeSlip *slip_edges, uint32_t n_slip,
    const double *pack_p, double slip_damp_coeff, double *pack_ap)
{
    const uint32_t se_idx = blockIdx.x * blockDim.x + threadIdx.x;
    if (se_idx >= n_slip) return;
    const auto &se = slip_edges[se_idx];
    const double k_eff = se.k_slip + slip_damp_coeff * se.d_slip;
    atomicAdd(&pack_ap[pv.off_w + se_idx], se.area_e * k_eff * pack_p[pv.off_w + se_idx]);
}

__global__ void k_v22_tangent_scale_mass_damp_mask(
    V22PackView pv,
    const DeviceFaceInfo *fx, const DeviceFaceInfo *fy, const DeviceFaceInfo *fz,
    const DeviceSchoenbergFaceSplit *split_faces, uint32_t n_split,
    const double *pack_p, double stiff_scale, double mass_coeff, double damp_coeff,
    double *pack_ap)
{
    const uint64_t tid = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    (void)n_split;
    if (tid >= pv.n_pack) return;
    if (tid < pv.off_uy) {
        const auto &fi = fx[tid];
        if (!fi.active || fi.is_dirichlet) { pack_ap[tid] = 0.0; return; }
        const double d = fi.mass * (fi.rayleigh_damping + fi.abl_damping) + fi.impedance_normal;
        pack_ap[tid] = stiff_scale * pack_ap[tid] + (mass_coeff * fi.mass + damp_coeff * d) * pack_p[tid];
    } else if (tid < pv.off_uz) {
        const auto &fi = fy[tid - pv.off_uy];
        if (!fi.active || fi.is_dirichlet) { pack_ap[tid] = 0.0; return; }
        const double d = fi.mass * (fi.rayleigh_damping + fi.abl_damping) + fi.impedance_normal;
        pack_ap[tid] = stiff_scale * pack_ap[tid] + (mass_coeff * fi.mass + damp_coeff * d) * pack_p[tid];
    } else if (tid < pv.off_usp) {
        const auto &fi = fz[tid - pv.off_uz];
        if (pv.plane_stress_2d || !fi.active || fi.is_dirichlet) { pack_ap[tid] = 0.0; return; }
        const double d = fi.mass * (fi.rayleigh_damping + fi.abl_damping) + fi.impedance_normal;
        pack_ap[tid] = stiff_scale * pack_ap[tid] + (mass_coeff * fi.mass + damp_coeff * d) * pack_p[tid];
    } else if (tid < pv.off_g) {
        const uint32_t sp = static_cast<uint32_t>(tid - pv.off_usp);
        const auto &sf = split_faces[sp];
        const double d = sf.mass_plus * (sf.rayleigh_plus + sf.abl_plus);
        pack_ap[tid] = stiff_scale * pack_ap[tid] + (mass_coeff * sf.mass_plus + damp_coeff * d) * pack_p[tid];
    } else {
        pack_ap[tid] = stiff_scale * pack_ap[tid];
    }
}

__global__ void k_v22_build_diag_precond(
    PaddedGridDims d, V22PackView pv,
    const uint16_t *mat_id_mask, const DeviceElasticMaterial *materials,
    const DeviceFaceInfo *fx, const DeviceFaceInfo *fy, const DeviceFaceInfo *fz,
    const DeviceEdgeInfo *edges_yz, const DeviceEdgeInfo *edges_xz, const DeviceEdgeInfo *edges_xy,
    const DeviceGhostEdgeRef *ghost_edges, uint32_t n_ghost,
    const DeviceSchoenbergFaceSplit *split_faces, uint32_t n_split,
    const DeviceSchoenbergEdgeSlip *slip_edges, uint32_t n_slip,
    double stiff_scale, double mass_coeff, double damp_coeff, double slip_damp_coeff,
    double *diag_inv_out)
{
    const uint64_t tid = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    (void)n_ghost; (void)n_split; (void)n_slip;
    if (tid >= pv.n_pack) return;

    double diag = 0.0;
    if (tid < pv.off_uy) {
        const auto &fi = fx[tid];
        if (!fi.active || fi.is_dirichlet) { diag_inv_out[tid] = 0.0; return; }
        const double cn = cell_c_diag_dev(mat_id_mask, materials, fi.c_minus, 0) + cell_c_diag_dev(mat_id_mask, materials, fi.c_plus, 0);
        const double cs = 0.5 * (cell_c_diag_dev(mat_id_mask, materials, fi.c_minus, 4) + cell_c_diag_dev(mat_id_mask, materials, fi.c_plus, 4)
                               + cell_c_diag_dev(mat_id_mask, materials, fi.c_minus, 5) + cell_c_diag_dev(mat_id_mask, materials, fi.c_plus, 5));
        const double ks = d.vc * (cn * d.inv_dx * d.inv_dx + cs * (d.inv_dy * d.inv_dy + d.inv_dz * d.inv_dz));
        const double dm = fi.mass * (fi.rayleigh_damping + fi.abl_damping) + fi.impedance_normal;
        diag = stiff_scale * ks + mass_coeff * fi.mass + damp_coeff * dm;
    } else if (tid < pv.off_uz) {
        const auto &fi = fy[tid - pv.off_uy];
        if (!fi.active || fi.is_dirichlet) { diag_inv_out[tid] = 0.0; return; }
        const double cn = cell_c_diag_dev(mat_id_mask, materials, fi.c_minus, 1) + cell_c_diag_dev(mat_id_mask, materials, fi.c_plus, 1);
        const double cs = 0.5 * (cell_c_diag_dev(mat_id_mask, materials, fi.c_minus, 3) + cell_c_diag_dev(mat_id_mask, materials, fi.c_plus, 3)
                               + cell_c_diag_dev(mat_id_mask, materials, fi.c_minus, 5) + cell_c_diag_dev(mat_id_mask, materials, fi.c_plus, 5));
        const double ks = d.vc * (cn * d.inv_dy * d.inv_dy + cs * (d.inv_dx * d.inv_dx + d.inv_dz * d.inv_dz));
        const double dm = fi.mass * (fi.rayleigh_damping + fi.abl_damping) + fi.impedance_normal;
        diag = stiff_scale * ks + mass_coeff * fi.mass + damp_coeff * dm;
    } else if (tid < pv.off_usp) {
        const auto &fi = fz[tid - pv.off_uz];
        if (pv.plane_stress_2d || !fi.active || fi.is_dirichlet) { diag_inv_out[tid] = 0.0; return; }
        const double cn = cell_c_diag_dev(mat_id_mask, materials, fi.c_minus, 2) + cell_c_diag_dev(mat_id_mask, materials, fi.c_plus, 2);
        const double cs = 0.5 * (cell_c_diag_dev(mat_id_mask, materials, fi.c_minus, 3) + cell_c_diag_dev(mat_id_mask, materials, fi.c_plus, 3)
                               + cell_c_diag_dev(mat_id_mask, materials, fi.c_minus, 4) + cell_c_diag_dev(mat_id_mask, materials, fi.c_plus, 4));
        const double ks = d.vc * (cn * d.inv_dz * d.inv_dz + cs * (d.inv_dx * d.inv_dx + d.inv_dy * d.inv_dy));
        const double dm = fi.mass * (fi.rayleigh_damping + fi.abl_damping) + fi.impedance_normal;
        diag = stiff_scale * ks + mass_coeff * fi.mass + damp_coeff * dm;
    } else if (tid < pv.off_g) {
        const uint32_t sp = static_cast<uint32_t>(tid - pv.off_usp);
        const auto &sf = split_faces[sp];
        const double inv_h = (sf.axis == 0u) ? d.inv_dx : ((sf.axis == 1u) ? d.inv_dy : d.inv_dz);
        const double cn = cell_c_diag_dev(mat_id_mask, materials, sf.c_plus, sf.axis);
        const double ks = d.vc * cn * inv_h * inv_h + sf.area * sf.k_nn;
        const double dm = sf.mass_plus * (sf.rayleigh_plus + sf.abl_plus) + sf.area * sf.d_nn;
        diag = stiff_scale * ks + mass_coeff * sf.mass_plus + damp_coeff * dm;
    } else if (tid < pv.off_w) {
        const uint32_t gi = static_cast<uint32_t>(tid - pv.off_g);
        const auto &gr = ghost_edges[gi];
        const DeviceEdgeInfo *edges = (gr.family == 0u) ? edges_yz : ((gr.family == 1u) ? edges_xz : edges_xy);
        const auto &e = edges[gr.edge_idx];
        const double c_eff = (e.c_eff > 0.0) ? e.c_eff : 1.0e9;
        const double vol = (e.volume > 0.0) ? e.volume : d.vc;
        diag = stiff_scale * vol * c_eff;
    } else {
        const uint32_t si = static_cast<uint32_t>(tid - pv.off_w);
        const auto &se = slip_edges[si];
        const DeviceEdgeInfo *edges = (se.family == 0u) ? edges_yz : ((se.family == 1u) ? edges_xz : edges_xy);
        const auto &e = edges[se.edge_idx];
        const double k_bulk = e.volume * e.c_eff / (se.h_axis * se.h_axis);
        const double k_if = se.area_e * (se.k_slip + slip_damp_coeff * se.d_slip);
        diag = stiff_scale * (k_bulk + k_if);
    }
    diag_inv_out[tid] = (diag > 1.0e-30) ? (1.0 / diag) : 1.0;
}

/* ── Host Orchestrators for GPU Force Eval & Tangent Matvec ── */
void compute_edge_gradients_gpu(
    ElastodynamicsDeviceWorkspace &ws,
    const double *d_pack_vec,
    double dirichlet_scale,
    bool subtract_slip,
    double *d_out_g1[3],
    double *d_out_g2[3],
    cudaStream_t stream)
{
    const PaddedGridDims dims = make_padded_dims(ws);
    const V22PackView pv = make_pack_view(ws);
    const uint8_t p_ax_arr[3] = {1u, 0u, 0u};
    const uint8_t q_ax_arr[3] = {2u, 2u, 1u};
    for (int fam = 0; fam < 3; ++fam) {
        if (ws.plane_stress_2d && fam != 2) continue;
        if (ws.n_edges[fam] == 0u) continue;
        const uint32_t nb = blocks_for(ws.n_edges[fam]);
        const uint32_t *f2s_p = ws.v22.has_schoenberg ? ws.v22.d_face_to_split[p_ax_arr[fam]] : nullptr;
        const uint32_t *f2s_q = ws.v22.has_schoenberg ? ws.v22.d_face_to_split[q_ax_arr[fam]] : nullptr;
        const uint32_t *e2s = ws.v22.has_schoenberg ? ws.v22.d_edge_to_slip[fam] : nullptr;
        k_v22_edge_gradients<<<nb, kThreads, 0, stream>>>(
            dims, pv, static_cast<uint8_t>(fam), ws.d_edges[fam], ws.n_edges[fam],
            d_pack_vec, f2s_p, f2s_q, e2s, ws.v22.d_slip_edges,
            dirichlet_scale, subtract_slip, d_out_g1[fam], d_out_g2[fam]);
        k_v22_corner_opp_copy<<<nb, kThreads, 0, stream>>>(
            pv, ws.d_edges[fam], ws.n_edges[fam], d_pack_vec, d_out_g1[fam], d_out_g2[fam]);
    }
}

struct GpuV22EvalScalars {
    double e_el_bulk = 0.0;
    double e_if = 0.0;
    double e_mel = 0.0;
    double max_u = 0.0;
    double max_gl_strain = 0.0;
    double min_j = 1.0;
    double e_kin = 0.0;
};

bool eval_v22_forces_and_residuals_gpu(
    Context &ctx,
    const double *d_pack_u,
    const double *d_pack_v,
    const double *d_m_mech,
    double load_scale,
    bool include_external_loads,
    bool include_interface_dashpot,
    bool eval_h_mel,
    double *d_pack_res,
    GpuV22EvalScalars *out_scalars,
    cudaStream_t stream)
{
    auto *ws = ctx.elasto_ws;
    auto &v = ws->v22;
    const PaddedGridDims dims = make_padded_dims(*ws);
    const V22PackView pv = make_pack_view(*ws);

    cudaMemsetAsync(d_pack_res, 0, static_cast<size_t>(v.n_pack) * sizeof(double), stream);
    for (int f = 0; f < 3; ++f) {
        if (ws->n_edges[f] > 0u) {
            cudaMemsetAsync(v.d_edge_g1_force[f], 0, static_cast<size_t>(ws->n_edges[f]) * sizeof(double), stream);
            cudaMemsetAsync(v.d_edge_g2_force[f], 0, static_cast<size_t>(ws->n_edges[f]) * sizeof(double), stream);
        }
    }
    cudaMemsetAsync(v.d_scalars, 0, 16u * sizeof(double), stream);
    cudaMemsetAsync(v.d_inversion_flag, 0, sizeof(int), stream);
    if (eval_h_mel && ws->d_cell_h_mel_mech != nullptr && ws->magnetic_sample_count > 0u) {
        cudaMemsetAsync(ws->d_cell_h_mel_mech, 0, 3u * ws->magnetic_sample_count * sizeof(double), stream);
    }

    compute_edge_gradients_gpu(*ws, d_pack_u, load_scale, true, v.d_edge_g1, v.d_edge_g2, stream);
    if (d_pack_v != nullptr) {
        compute_edge_gradients_gpu(*ws, d_pack_v, 0.0, true, v.d_edge_g1_dot, v.d_edge_g2_dot, stream);
    }

    const uint32_t cblocks = blocks_for(ws->n_cells);
    k_v22_eval_cells<<<cblocks, kThreads, 0, stream>>>(
        dims, pv, ws->d_material_id_mask, ws->d_materials, ws->d_theta_cell,
        v.d_mat_kinematics, v.d_mat_constitutive, v.kinematics,
        d_pack_u, d_pack_v,
        v.d_face_to_split[0], v.d_face_to_split[1], v.d_face_to_split[2],
        v.d_edge_g1[0], v.d_edge_g1[1], v.d_edge_g1[2],
        v.d_edge_g2[0], v.d_edge_g2[1], v.d_edge_g2[2],
        v.d_edge_g1_dot[0], v.d_edge_g1_dot[1], v.d_edge_g1_dot[2],
        v.d_edge_g2_dot[0], v.d_edge_g2_dot[1], v.d_edge_g2_dot[2],
        d_m_mech, ws->magnetic_quadrature(),
        ws->drives.has_cell_stresses ? ws->d_cell_drive_stress : nullptr,
        ws->d_static_cell_stress_voigt,
        load_scale, include_external_loads, eval_h_mel,
        v.d_cell_f_mat, v.d_cell_s_tot_mat, v.d_cell_d_mat,
        v.d_cell_h_mat, v.d_cell_pk1_mat,
        v.d_cell_e_voigt, v.d_cell_s_el_voigt,
        v.d_cell_psi, v.d_cell_rot_stress, v.d_cell_omega_v22,
        ws->d_cell_eden_mel, ws->d_cell_h_mel_mech,
        v.d_edge_g1_force[0], v.d_edge_g1_force[1], v.d_edge_g1_force[2],
        v.d_edge_g2_force[0], v.d_edge_g2_force[1], v.d_edge_g2_force[2],
        d_pack_res, v.d_inversion_flag);

    const uint8_t p_ax_arr[3] = {1u, 0u, 0u};
    const uint8_t q_ax_arr[3] = {2u, 2u, 1u};
    for (int fam = 0; fam < 3; ++fam) {
        if (ws->plane_stress_2d && fam != 2) continue;
        if (ws->n_edges[fam] == 0u) continue;
        const uint32_t nb = blocks_for(ws->n_edges[fam]);
        k_v22_eval_edges_virieux_and_corner_adj<<<nb, kThreads, 0, stream>>>(
            pv, ws->d_edges[fam], ws->n_edges[fam],
            v.d_edge_g1[fam], v.d_edge_g2[fam],
            v.d_edge_g1_dot[fam], v.d_edge_g2_dot[fam], d_pack_v != nullptr,
            v.d_edge_g1_force[fam], v.d_edge_g2_force[fam], &v.d_scalars[0]);
        k_v22_eval_edges_corner_adjoint<<<nb, kThreads, 0, stream>>>(
            ws->d_edges[fam], ws->n_edges[fam], v.d_edge_g1_force[fam], v.d_edge_g2_force[fam]);
        k_v22_eval_edges_scatter<<<nb, kThreads, 0, stream>>>(
            dims, pv, static_cast<uint8_t>(fam), ws->d_edges[fam], ws->n_edges[fam],
            v.has_schoenberg ? v.d_face_to_split[p_ax_arr[fam]] : nullptr,
            v.has_schoenberg ? v.d_face_to_split[q_ax_arr[fam]] : nullptr,
            v.has_schoenberg ? v.d_edge_to_slip[fam] : nullptr,
            v.d_slip_edges, v.d_edge_g1_force[fam], v.d_edge_g2_force[fam],
            ws->d_bdy_dyn_traction, ws->drives.has_ghost_tractions,
            d_pack_v, load_scale, include_external_loads, d_pack_res);
    }

    if (v.has_schoenberg) {
        if (v.n_split > 0u) {
            k_v22_eval_schoenberg_faces<<<blocks_for(v.n_split), kThreads, 0, stream>>>(
                pv, v.d_split_faces, v.n_split, v.d_interfaces,
                d_pack_u, d_pack_v, include_interface_dashpot, d_pack_res, &v.d_scalars[1]);
        }
        if (v.n_slip > 0u) {
            k_v22_eval_schoenberg_edges<<<blocks_for(v.n_slip), kThreads, 0, stream>>>(
                pv, v.d_slip_edges, v.n_slip, d_pack_u, d_pack_v,
                include_interface_dashpot, d_pack_res, &v.d_scalars[1]);
        }
    }

    const bool has_dyn_face = include_external_loads && ws->drives.has_face_forces;
    if (has_dyn_face) {
        cudaMemsetAsync(ws->d_fx, 0, ws->n_fx * sizeof(double), stream);
        cudaMemsetAsync(ws->d_fy, 0, ws->n_fy * sizeof(double), stream);
        cudaMemsetAsync(ws->d_fz, 0, ws->n_fz * sizeof(double), stream);
        if (!elasto_apply_drive_face_forces(ctx, ws->d_fx, ws->d_fy, ws->d_fz, stream)) return false;
    }
    k_v22_apply_external_and_mask_faces<<<blocks_for(v.off_usp), kThreads, 0, stream>>>(
        pv, ws->d_faces_x, ws->d_faces_y, ws->d_faces_z,
        v.d_face_to_split[0], v.d_face_to_split[1], v.d_face_to_split[2],
        ws->d_fx, ws->d_fy, ws->d_fz, has_dyn_face,
        load_scale, include_external_loads, d_pack_res);

    if (out_scalars != nullptr) {
        k_v22_reduce_cell_summary<<<1u, kThreads, 0, stream>>>(
            dims, pv, ws->d_material_id_mask, ws->d_materials,
            v.d_cell_f_mat, v.d_cell_e_voigt, v.d_cell_psi,
            ws->d_cell_eden_mel, d_pack_u, d_pack_v,
            v.d_face_to_split[0], v.d_face_to_split[1], v.d_face_to_split[2],
            ws->d_faces_x, ws->d_faces_y, ws->d_faces_z,
            v.d_split_faces, v.n_split,
            ws->d_cell_eden_el, ws->d_cell_eden_kin, v.d_scalars);
    }

    int inv_flag = 0;
    if (!read_control_int_sync(ctx, v.d_inversion_flag, inv_flag, stream)) return false;
    if (inv_flag != 0) {
        ctx.last_error = "non_positive_deformation_jacobian: cell deformation gradient J <= 0 (element inversion)";
        return false;
    }

    if (out_scalars != nullptr) {
        double h_sc[8]{};
        if (!read_control_scalars_sync(ctx, v.d_scalars, h_sc, 8u, stream)) return false;
        out_scalars->e_el_bulk = h_sc[0];
        out_scalars->e_if = h_sc[1];
        out_scalars->e_mel = h_sc[2];
        out_scalars->max_u = h_sc[3];
        out_scalars->max_gl_strain = h_sc[4];
        out_scalars->min_j = h_sc[5];
        out_scalars->e_kin = h_sc[6];
    }
    return true;
}

void apply_v22_tangent_matvec_gpu(
    ElastodynamicsDeviceWorkspace &ws,
    const double *d_pack_p,
    double dirichlet_scale,
    double stiff_scale,
    double mass_coeff,
    double damp_coeff,
    double kv_coeff,
    double slip_damp_coeff,
    double *d_pack_ap,
    cudaStream_t stream)
{
    auto &v = ws.v22;
    const PaddedGridDims dims = make_padded_dims(ws);
    const V22PackView pv = make_pack_view(ws);

    cudaMemsetAsync(d_pack_ap, 0, static_cast<size_t>(v.n_pack) * sizeof(double), stream);
    for (int f = 0; f < 3; ++f) {
        if (ws.n_edges[f] > 0u) {
            cudaMemsetAsync(v.d_edge_g1_force[f], 0, static_cast<size_t>(ws.n_edges[f]) * sizeof(double), stream);
            cudaMemsetAsync(v.d_edge_g2_force[f], 0, static_cast<size_t>(ws.n_edges[f]) * sizeof(double), stream);
        }
    }

    compute_edge_gradients_gpu(ws, d_pack_p, dirichlet_scale, true, v.d_edge_g1_dot, v.d_edge_g2_dot, stream);

    k_v22_tangent_cells<<<blocks_for(ws.n_cells), kThreads, 0, stream>>>(
        dims, pv, ws.d_material_id_mask, ws.d_materials, ws.d_theta_cell,
        v.d_mat_kinematics, v.kinematics,
        v.d_cell_f_mat, v.d_cell_s_tot_mat, v.d_cell_d_mat, v.d_cell_h_mat,
        v.d_edge_g1[0], v.d_edge_g1[1], v.d_edge_g1[2],
        v.d_edge_g2[0], v.d_edge_g2[1], v.d_edge_g2[2],
        d_pack_p, v.d_face_to_split[0], v.d_face_to_split[1], v.d_face_to_split[2],
        v.d_edge_g1_dot[0], v.d_edge_g1_dot[1], v.d_edge_g1_dot[2],
        v.d_edge_g2_dot[0], v.d_edge_g2_dot[1], v.d_edge_g2_dot[2],
        kv_coeff,
        v.d_edge_g1_force[0], v.d_edge_g1_force[1], v.d_edge_g1_force[2],
        v.d_edge_g2_force[0], v.d_edge_g2_force[1], v.d_edge_g2_force[2],
        d_pack_ap);

    const uint8_t p_ax_arr[3] = {1u, 0u, 0u};
    const uint8_t q_ax_arr[3] = {2u, 2u, 1u};
    const double lk_coeff = (stiff_scale > 0.0) ? (damp_coeff / stiff_scale) : 0.0;
    for (int fam = 0; fam < 3; ++fam) {
        if (ws.plane_stress_2d && fam != 2) continue;
        if (ws.n_edges[fam] == 0u) continue;
        const uint32_t nb = blocks_for(ws.n_edges[fam]);
        k_v22_tangent_edges_virieux<<<nb, kThreads, 0, stream>>>(
            pv, ws.d_edges[fam], ws.n_edges[fam],
            v.d_edge_g1_dot[fam], v.d_edge_g2_dot[fam], kv_coeff,
            v.d_edge_g1_force[fam], v.d_edge_g2_force[fam]);
        k_v22_eval_edges_corner_adjoint<<<nb, kThreads, 0, stream>>>(
            ws.d_edges[fam], ws.n_edges[fam], v.d_edge_g1_force[fam], v.d_edge_g2_force[fam]);
        k_v22_tangent_edges_scatter<<<nb, kThreads, 0, stream>>>(
            dims, pv, static_cast<uint8_t>(fam), ws.d_edges[fam], ws.n_edges[fam],
            v.has_schoenberg ? v.d_face_to_split[p_ax_arr[fam]] : nullptr,
            v.has_schoenberg ? v.d_face_to_split[q_ax_arr[fam]] : nullptr,
            v.has_schoenberg ? v.d_edge_to_slip[fam] : nullptr,
            v.d_slip_edges, v.d_edge_g1_force[fam], v.d_edge_g2_force[fam],
            d_pack_p, lk_coeff, d_pack_ap);
    }

    if (v.has_schoenberg) {
        if (v.n_split > 0u) {
            k_v22_tangent_schoenberg_faces<<<blocks_for(v.n_split), kThreads, 0, stream>>>(
                pv, v.d_split_faces, v.n_split, v.d_interfaces,
                d_pack_p, lk_coeff, d_pack_ap);
        }
        if (v.n_slip > 0u) {
            k_v22_tangent_schoenberg_edges<<<blocks_for(v.n_slip), kThreads, 0, stream>>>(
                pv, v.d_slip_edges, v.n_slip, d_pack_p, slip_damp_coeff, d_pack_ap);
        }
    }

    k_v22_tangent_scale_mass_damp_mask<<<blocks_for(v.n_pack), kThreads, 0, stream>>>(
        pv, ws.d_faces_x, ws.d_faces_y, ws.d_faces_z,
        v.d_split_faces, v.n_split, d_pack_p,
        stiff_scale, mass_coeff, damp_coeff, d_pack_ap);
}

} // namespace

/* ============================================================================
 * Part 3: GPU Solvers (PCG, Quasistatic Newton-Raphson, Verlet, HHT),
 *         Observables/Field Readback (14/15/16), & Built-in GPU Probes
 * ============================================================================ */

namespace {

__global__ void k_v22_build_newton_rhs(V22PackView pv, const double *pack_res, double *pack_rhs) {
    const uint64_t tid = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (tid >= pv.n_pack) return;
    pack_rhs[tid] = (tid < pv.off_g) ? pack_res[tid] : (-pack_res[tid]);
}

__global__ void k_v22_mask_aux_only(
    V22PackView pv, bool solve_g, bool solve_all_w,
    const DeviceSchoenbergEdgeSlip *slip_edges, double *vec)
{
    const uint64_t tid = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (tid >= pv.n_pack) return;
    if (tid < pv.off_g) {
        vec[tid] = 0.0;
    } else if (tid < pv.off_w) {
        if (!solve_g) vec[tid] = 0.0;
    } else {
        if (!solve_all_w) {
            const uint32_t se = static_cast<uint32_t>(tid - pv.off_w);
            if (slip_edges == nullptr || slip_edges[se].d_slip > 0.0 ||
                slip_edges[se].bulk_drag > 0.0) vec[tid] = 0.0;
        }
    }
}

__global__ void k_v22_set_dirichlet_delta_pack(
    V22PackView pv,
    const DeviceFaceInfo *fx, const DeviceFaceInfo *fy, const DeviceFaceInfo *fz,
    const double *pack_u, double lam, double *pack_out)
{
    const uint64_t tid = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (tid >= pv.n_pack) return;
    double val = 0.0;
    if (tid < pv.off_uy) {
        if (fx[tid].active && fx[tid].is_dirichlet) val = lam * fx[tid].dirichlet_value - pack_u[tid];
    } else if (tid < pv.off_uz) {
        const auto &fi = fy[tid - pv.off_uy];
        if (fi.active && fi.is_dirichlet) val = lam * fi.dirichlet_value - pack_u[tid];
    } else if (tid < pv.off_usp) {
        const auto &fi = fz[tid - pv.off_uz];
        if (!pv.plane_stress_2d && fi.active && fi.is_dirichlet) val = lam * fi.dirichlet_value - pack_u[tid];
    }
    pack_out[tid] = val;
}

__global__ void k_v22_scale_vec(uint64_t n, double alpha, double *x) {
    const uint64_t i = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (i < n) x[i] *= alpha;
}

__global__ void k_v22_verlet_kick_and_drift(
    V22PackView pv,
    const DeviceFaceInfo *fx, const DeviceFaceInfo *fy, const DeviceFaceInfo *fz,
    const DeviceSchoenbergFaceSplit *split_faces, uint32_t n_split,
    const double *pack_f, double dt, bool do_drift,
    double *pack_u, double *pack_v)
{
    const uint64_t tid = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    (void)n_split;
    if (tid >= pv.off_g) return;
    double mass = 0.0, damp = 0.0;
    bool active_free = false;
    if (tid < pv.off_uy) {
        const auto &fi = fx[tid];
        active_free = (fi.active && !fi.is_dirichlet && fi.mass > 0.0);
        mass = fi.mass;
        damp = fi.mass * (fi.rayleigh_damping + fi.abl_damping) + fi.impedance_normal;
    } else if (tid < pv.off_uz) {
        const auto &fi = fy[tid - pv.off_uy];
        active_free = (fi.active && !fi.is_dirichlet && fi.mass > 0.0);
        mass = fi.mass;
        damp = fi.mass * (fi.rayleigh_damping + fi.abl_damping) + fi.impedance_normal;
    } else if (tid < pv.off_usp) {
        const auto &fi = fz[tid - pv.off_uz];
        active_free = (!pv.plane_stress_2d && fi.active && !fi.is_dirichlet && fi.mass > 0.0);
        mass = fi.mass;
        damp = fi.mass * (fi.rayleigh_damping + fi.abl_damping) + fi.impedance_normal;
    } else {
        const auto &sf = split_faces[tid - pv.off_usp];
        active_free = (sf.mass_plus > 0.0);
        mass = sf.mass_plus;
        damp = sf.mass_plus * (sf.rayleigh_plus + sf.abl_plus);
    }
    if (!active_free) return;
    const double half_dt = 0.5 * dt;
    const double alpha = (half_dt * damp) / mass;
    double v = pack_v[tid];
    v = ((1.0 - 0.5 * alpha) * v + (half_dt / mass) * pack_f[tid]) / (1.0 + 0.5 * alpha);
    pack_v[tid] = v;
    if (do_drift) pack_u[tid] += dt * v;
}

__global__ void k_v22_verlet_normal_dashpot_kick(
    V22PackView pv,
    const DeviceSchoenbergFaceSplit *split_faces, uint32_t n_split,
    double half_dt, double *pack_v)
{
    const uint32_t sp = blockIdx.x * blockDim.x + threadIdx.x;
    if (sp >= n_split) return;
    const auto &sf = split_faces[sp];
    if (!(sf.d_nn > 0.0) || !(sf.mass_minus > 0.0) || !(sf.mass_plus > 0.0)) return;
    const uint64_t off_m = pack_face_off_dev(pv, sf.axis) + sf.face_idx;
    const double vm = pack_v[off_m];
    const double vp = pack_v[pv.off_usp + sp];
    const double inv_m_red = (1.0 / sf.mass_minus) + (1.0 / sf.mass_plus);
    const double delta_dv = -(vp - vm) * expm1(-half_dt * sf.area * sf.d_nn * inv_m_red);
    const double mass = sf.mass_minus + sf.mass_plus;
    pack_v[off_m] = vm + (sf.mass_plus / mass) * delta_dv;
    pack_v[pv.off_usp + sp] = vp - (sf.mass_minus / mass) * delta_dv;
}

__global__ void k_v22_verlet_viscous_edge_slip(
    V22PackView pv,
    const DeviceSchoenbergEdgeSlip *slip_edges, uint32_t n_slip,
    const DeviceEdgeInfo *edges_yz, const DeviceEdgeInfo *edges_xz, const DeviceEdgeInfo *edges_xy,
    const double *pack_res_no_dash, double dt,
    double *pack_u, double *pack_v)
{
    /* The input residual includes bulk viscous stress at the previous slip rate.
     * Remove that term before solving the implicit equation for the new rate. */
    const uint32_t se_idx = blockIdx.x * blockDim.x + threadIdx.x;
    if (se_idx >= n_slip) return;
    const auto &se = slip_edges[se_idx];
    const double drag = se.d_slip + se.bulk_drag;
    if (!(drag > 0.0) || !(dt > 0.0)) return;
    const DeviceEdgeInfo *edges = (se.family == 0u) ? edges_yz : ((se.family == 1u) ? edges_xz : edges_xy);
    const auto &e = edges[se.edge_idx];
    const double k_bulk = e.volume * e.c_eff / (se.h_axis * se.h_axis);
    const double k_tot = k_bulk + se.area_e * se.k_slip;
    const auto offset = pv.off_w + se_idx;
    const double rhs = se.area_e * se.bulk_drag * pack_v[offset] - pack_res_no_dash[offset];
    const double rate = rhs / (se.area_e * drag + dt * k_tot);
    pack_u[offset] += dt * rate;
    pack_v[offset] = rate;
}

__global__ void k_v22_hht_init_accel(
    V22PackView pv,
    const DeviceFaceInfo *fx, const DeviceFaceInfo *fy, const DeviceFaceInfo *fz,
    const DeviceSchoenbergFaceSplit *split_faces, uint32_t n_split,
    const double *pack_f0, const double *pack_v_n, double *pack_a)
{
    const uint64_t tid = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    (void)n_split;
    if (tid >= pv.n_pack) return;
    if (tid >= pv.off_g) { pack_a[tid] = 0.0; return; }
    double mass = 0.0, damp = 0.0;
    bool active_free = false;
    if (tid < pv.off_uy) {
        const auto &fi = fx[tid];
        active_free = (fi.active && !fi.is_dirichlet && fi.mass > 0.0);
        mass = fi.mass; damp = fi.mass * (fi.rayleigh_damping + fi.abl_damping) + fi.impedance_normal;
    } else if (tid < pv.off_uz) {
        const auto &fi = fy[tid - pv.off_uy];
        active_free = (fi.active && !fi.is_dirichlet && fi.mass > 0.0);
        mass = fi.mass; damp = fi.mass * (fi.rayleigh_damping + fi.abl_damping) + fi.impedance_normal;
    } else if (tid < pv.off_usp) {
        const auto &fi = fz[tid - pv.off_uz];
        active_free = (!pv.plane_stress_2d && fi.active && !fi.is_dirichlet && fi.mass > 0.0);
        mass = fi.mass; damp = fi.mass * (fi.rayleigh_damping + fi.abl_damping) + fi.impedance_normal;
    } else {
        const auto &sf = split_faces[tid - pv.off_usp];
        active_free = (sf.mass_plus > 0.0);
        mass = sf.mass_plus; damp = sf.mass_plus * (sf.rayleigh_plus + sf.abl_plus);
    }
    pack_a[tid] = active_free ? ((pack_f0[tid] - damp * pack_v_n[tid]) / mass) : 0.0;
}

__global__ void k_v22_hht_predict(
    V22PackView pv,
    const DeviceFaceInfo *fx, const DeviceFaceInfo *fy, const DeviceFaceInfo *fz,
    double dt, double beta, double gamma,
    const double *pack_u_n, const double *pack_v_n, const double *pack_a_n,
    double *pack_u_pred, double *pack_v_pred, double *pack_u, double *pack_v)
{
    const uint64_t tid = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (tid >= pv.n_pack) return;
    if (tid >= pv.off_g) {
        pack_u_pred[tid] = pack_u_n[tid];
        pack_v_pred[tid] = pack_v_n[tid];
        pack_u[tid] = pack_u_n[tid];
        pack_v[tid] = pack_v_n[tid];
        return;
    }
    bool active_free = true;
    if (tid < pv.off_uy) active_free = (fx[tid].active && !fx[tid].is_dirichlet);
    else if (tid < pv.off_uz) active_free = (fy[tid - pv.off_uy].active && !fy[tid - pv.off_uy].is_dirichlet);
    else if (tid < pv.off_usp) active_free = (!pv.plane_stress_2d && fz[tid - pv.off_uz].active && !fz[tid - pv.off_uz].is_dirichlet);
    if (!active_free) {
        pack_u_pred[tid] = pack_u_n[tid];
        pack_v_pred[tid] = 0.0;
        pack_u[tid] = pack_u_n[tid];
        pack_v[tid] = 0.0;
        return;
    }
    const double up = pack_u_n[tid] + dt * pack_v_n[tid] + dt * dt * (0.5 - beta) * pack_a_n[tid];
    const double vp = pack_v_n[tid] + dt * (1.0 - gamma) * pack_a_n[tid];
    pack_u_pred[tid] = up;
    pack_v_pred[tid] = vp;
    pack_u[tid] = up;
    pack_v[tid] = vp;
}

__global__ void k_v22_hht_update_vel(
    V22PackView pv,
    const DeviceFaceInfo *fx, const DeviceFaceInfo *fy, const DeviceFaceInfo *fz,
    double c1, double inv_dt_slip,
    const double *pack_u_pred, const double *pack_v_pred,
    const double *pack_u_n, const double *pack_u, double *pack_v)
{
    const uint64_t tid = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (tid >= pv.n_pack) return;
    if (tid < pv.off_g) {
        bool active_free = true;
        if (tid < pv.off_uy) active_free = (fx[tid].active && !fx[tid].is_dirichlet);
        else if (tid < pv.off_uz) active_free = (fy[tid - pv.off_uy].active && !fy[tid - pv.off_uy].is_dirichlet);
        else if (tid < pv.off_usp) active_free = (!pv.plane_stress_2d && fz[tid - pv.off_uz].active && !fz[tid - pv.off_uz].is_dirichlet);
        pack_v[tid] = active_free ? (pack_v_pred[tid] + c1 * (pack_u[tid] - pack_u_pred[tid])) : 0.0;
    } else if (tid >= pv.off_w) {
        pack_v[tid] = (pack_u[tid] - pack_u_n[tid]) * inv_dt_slip;
    } else {
        pack_v[tid] = 0.0;
    }
}

__global__ void k_v22_hht_build_residual(
    V22PackView pv,
    const DeviceFaceInfo *fx, const DeviceFaceInfo *fy, const DeviceFaceInfo *fz,
    const DeviceSchoenbergFaceSplit *split_faces, uint32_t n_split,
    double alpha_hht, double c0,
    const double *pack_u, const double *pack_u_pred,
    const double *pack_v, const double *pack_v_n,
    const double *pack_f0, const double *pack_f1,
    double *pack_rhs_out)
{
    /* Builds RHS = -R_HHT so K_eff * du = RHS! */
    const uint64_t tid = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    (void)n_split;
    if (tid >= pv.n_pack) return;
    const double one_p_a = 1.0 + alpha_hht;
    if (tid >= pv.off_g) {
        pack_rhs_out[tid] = -one_p_a * pack_f1[tid];
        return;
    }
    double mass = 0.0, damp = 0.0;
    bool active_free = false;
    if (tid < pv.off_uy) {
        const auto &fi = fx[tid];
        active_free = (fi.active && !fi.is_dirichlet);
        mass = fi.mass; damp = fi.mass * (fi.rayleigh_damping + fi.abl_damping) + fi.impedance_normal;
    } else if (tid < pv.off_uz) {
        const auto &fi = fy[tid - pv.off_uy];
        active_free = (fi.active && !fi.is_dirichlet);
        mass = fi.mass; damp = fi.mass * (fi.rayleigh_damping + fi.abl_damping) + fi.impedance_normal;
    } else if (tid < pv.off_usp) {
        const auto &fi = fz[tid - pv.off_uz];
        active_free = (!pv.plane_stress_2d && fi.active && !fi.is_dirichlet);
        mass = fi.mass; damp = fi.mass * (fi.rayleigh_damping + fi.abl_damping) + fi.impedance_normal;
    } else {
        const auto &sf = split_faces[tid - pv.off_usp];
        active_free = true;
        mass = sf.mass_plus; damp = sf.mass_plus * (sf.rayleigh_plus + sf.abl_plus);
    }
    if (!active_free) { pack_rhs_out[tid] = 0.0; return; }
    const double a_new = c0 * (pack_u[tid] - pack_u_pred[tid]);
    const double r_hht = mass * a_new
                       + one_p_a * (damp * pack_v[tid] - pack_f1[tid])
                       - alpha_hht * (damp * pack_v_n[tid] - pack_f0[tid]);
    pack_rhs_out[tid] = -r_hht;
}

__global__ void k_v22_hht_finalize(
    V22PackView pv,
    const DeviceFaceInfo *fx, const DeviceFaceInfo *fy, const DeviceFaceInfo *fz,
    double c0, double gamma_dt, double inv_dt_slip,
    const double *pack_u, const double *pack_u_pred, const double *pack_v_pred,
    const double *pack_u_n, double *pack_a_curr, double *pack_v)
{
    const uint64_t tid = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (tid >= pv.n_pack) return;
    if (tid < pv.off_g) {
        bool active_free = true;
        if (tid < pv.off_uy) active_free = (fx[tid].active && !fx[tid].is_dirichlet);
        else if (tid < pv.off_uz) active_free = (fy[tid - pv.off_uy].active && !fy[tid - pv.off_uy].is_dirichlet);
        else if (tid < pv.off_usp) active_free = (!pv.plane_stress_2d && fz[tid - pv.off_uz].active && !fz[tid - pv.off_uz].is_dirichlet);
        if (active_free) {
            const double a = c0 * (pack_u[tid] - pack_u_pred[tid]);
            pack_a_curr[tid] = a;
            pack_v[tid] = pack_v_pred[tid] + gamma_dt * a;
        } else {
            pack_a_curr[tid] = 0.0;
            pack_v[tid] = 0.0;
        }
    } else if (tid >= pv.off_w) {
        pack_v[tid] = (pack_u[tid] - pack_u_n[tid]) * inv_dt_slip;
    }
}

__global__ void k_v22_reconstruct_cell_sigma_virieux(
    PaddedGridDims d, V22PackView pv,
    const uint16_t *mat_id_mask, const DeviceElasticMaterial *materials,
    const double *theta_cell,
    const DeviceEdgeInfo *edges_yz, const DeviceEdgeInfo *edges_xz, const DeviceEdgeInfo *edges_xy,
    const double *eg1_yz, const double *eg1_xz, const double *eg1_xy,
    const double *eg2_yz, const double *eg2_xz, const double *eg2_xy,
    const double *cell_e_voigt, const double *cell_s_el_voigt,
    double *cell_sigma_out)
{
    const uint64_t c = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    const uint64_t nc = static_cast<uint64_t>(d.nx) * d.ny * d.nz;
    if (c >= nc) return;
    const uint16_t mid = mat_id_mask[c];
    if (mid == 0u) {
        for (int i = 0; i < 6; ++i) cell_sigma_out[6u * c + i] = 0.0;
        return;
    }
    if (pv.has_green_lagrange) {
        for (int i = 0; i < 6; ++i) cell_sigma_out[6u * c + i] = cell_s_el_voigt[6u * c + i];
        return;
    }
    const uint32_t ix = static_cast<uint32_t>(c % d.nx);
    const uint32_t rem = static_cast<uint32_t>(c / d.nx);
    const uint32_t iy = rem % d.ny;
    const uint32_t iz = rem / d.ny;
    const auto &mat = materials[mid];
    const double th = theta_cell[c];
    for (int i = 0; i < 3; ++i) {
        double s = 0.0;
        for (int j = 0; j < 3; ++j) s += mat.c_voigt[i][j] * cell_e_voigt[6u * c + j];
        if (mat.has_aniso_coupling) {
            for (int j = 0; j < 6; ++j) s += th * mat.delta_c_anis[i][j] * cell_e_voigt[6u * c + j];
        }
        cell_sigma_out[6u * c + i] = s;
    }
    const DeviceEdgeInfo *e_arr[3] = {edges_yz, edges_xz, edges_xy};
    const double *g1_arr[3] = {eg1_yz, eg1_xz, eg1_xy};
    const double *g2_arr[3] = {eg2_yz, eg2_xz, eg2_xy};
    for (int fam = 0; fam < 3; ++fam) {
        if (pv.plane_stress_2d && fam != 2) { cell_sigma_out[6u * c + 3 + fam] = 0.0; continue; }
        uint32_t eids[4];
        cell_four_edges_dev(d, pv.edge_dims, static_cast<uint8_t>(fam), ix, iy, iz, eids);
        double s_edge = 0.0;
        for (int k = 0; k < 4; ++k) {
            s_edge += 0.25 * e_arr[fam][eids[k]].c_eff * (g1_arr[fam][eids[k]] + g2_arr[fam][eids[k]]);
        }
        if (mat.has_aniso_coupling) {
            for (int j = 0; j < 6; ++j) s_edge += th * mat.delta_c_anis[3 + fam][j] * cell_e_voigt[6u * c + j];
        }
        cell_sigma_out[6u * c + 3 + fam] = s_edge;
    }
}

__global__ void k_v22_reconstruct_cell_u_or_v(
    PaddedGridDims d, V22PackView pv,
    const uint16_t *mat_id_mask, const double *pack_vec,
    const uint32_t *f2s_x, const uint32_t *f2s_y, const uint32_t *f2s_z,
    double *out_xyz)
{
    const uint64_t c = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    const uint64_t nc = static_cast<uint64_t>(d.nx) * d.ny * d.nz;
    if (c >= nc) return;
    if (mat_id_mask[c] == 0u) {
        out_xyz[3u * c + 0u] = out_xyz[3u * c + 1u] = out_xyz[3u * c + 2u] = 0.0;
        return;
    }
    const uint32_t ix = static_cast<uint32_t>(c % d.nx);
    const uint32_t rem = static_cast<uint32_t>(c / d.nx);
    const uint32_t iy = rem % d.ny;
    const uint32_t iz = rem / d.ny;
    double x0 = 0.0, x1 = 0.0, y0 = 0.0, y1 = 0.0, z0 = 0.0, z1 = 0.0;
    read_cell_normal_pair_dev(d, pv, 0u, ix, iy, iz, pack_vec, f2s_x, x0, x1);
    read_cell_normal_pair_dev(d, pv, 1u, ix, iy, iz, pack_vec, f2s_y, y0, y1);
    if (!pv.plane_stress_2d) read_cell_normal_pair_dev(d, pv, 2u, ix, iy, iz, pack_vec, f2s_z, z0, z1);
    out_xyz[3u * c + 0u] = 0.5 * (x0 + x1);
    out_xyz[3u * c + 1u] = 0.5 * (y0 + y1);
    out_xyz[3u * c + 2u] = pv.plane_stress_2d ? 0.0 : 0.5 * (z0 + z1);
}

bool dot_pack_gpu(
    Context &ctx, const double *d_a, const double *d_b, double &out_val, cudaStream_t stream)
{
    auto &v = ctx.elasto_ws->v22;
    cudaMemsetAsync(&v.d_scalars[15], 0, sizeof(double), stream);
    const uint32_t nb = std::min<uint32_t>(blocks_for(v.n_pack), 256u);
    if (nb > 0u) k_v22_dot_pair<<<nb, kThreads, 0, stream>>>(v.n_pack, d_a, d_b, &v.d_scalars[15]);
    return read_control_scalars_sync(ctx, &v.d_scalars[15], &out_val, 1u, stream);
}

bool rbm_project_pack_gpu(Context &ctx, double *d_pack_vec, cudaStream_t stream) {
    auto *ws = ctx.elasto_ws;
    if (!ws->rbm.has_any || ws->n_dof == 0u) return true;
    auto &v = ws->v22;
    const V22PackView pv = make_pack_view(*ws);
    const uint32_t nb = blocks_for(ws->n_dof);
    k_v22_gather_free_dof<<<nb, kThreads, 0, stream>>>(
        pv, ws->n_dof, ws->d_dof_axis, ws->d_dof_face_idx, d_pack_vec, v.d_pack_tmp_dof);
    if (!elasto_rbm_project_dof_vector(ctx, v.d_pack_tmp_dof, stream)) return false;
    k_v22_scatter_free_dof_with_split<<<nb, kThreads, 0, stream>>>(
        pv, ws->n_dof, ws->d_dof_axis, ws->d_dof_face_idx,
        v.d_face_to_split[0], v.d_face_to_split[1], v.d_face_to_split[2],
        v.d_pack_tmp_dof, d_pack_vec);
    return true;
}

bool pcg_solve_v22_gpu(
    Context &ctx,
    const double *d_rhs,
    double *d_x,
    double stiff_scale,
    double mass_coeff,
    double damp_coeff,
    double kv_coeff,
    double slip_damp_coeff,
    bool project_rbm,
    bool aux_only,
    bool aux_solve_g,
    bool aux_solve_w,
    double rtol,
    uint32_t max_iter,
    cudaStream_t stream)
{
    auto *ws = ctx.elasto_ws;
    auto &v = ws->v22;
    const uint64_t np = v.n_pack;
    const uint32_t nb = blocks_for(np);
    const V22PackView pv = make_pack_view(*ws);

    cudaMemsetAsync(d_x, 0, static_cast<size_t>(np) * sizeof(double), stream);
    if (!ws_d2d_async(ctx, v.d_pack_r, d_rhs, np, stream, "v22.pcg.r0")) return false;
    if (aux_only) k_v22_mask_aux_only<<<nb, kThreads, 0, stream>>>(pv, aux_solve_g, aux_solve_w, v.d_slip_edges, v.d_pack_r);
    else if (project_rbm) { if (!rbm_project_pack_gpu(ctx, v.d_pack_r, stream)) return false; }

    double b_norm2 = 0.0;
    if (!dot_pack_gpu(ctx, v.d_pack_r, v.d_pack_r, b_norm2, stream)) return false;
    const double b_norm = std::sqrt(std::max(0.0, b_norm2));
    if (b_norm <= 1.0e-300) return true;

    k_v22_jacobi_apply<<<nb, kThreads, 0, stream>>>(np, v.d_pack_r, v.d_pack_diag_inv, v.d_pack_z);
    if (aux_only) k_v22_mask_aux_only<<<nb, kThreads, 0, stream>>>(pv, aux_solve_g, aux_solve_w, v.d_slip_edges, v.d_pack_z);
    else if (project_rbm) { if (!rbm_project_pack_gpu(ctx, v.d_pack_z, stream)) return false; }

    if (!ws_d2d_async(ctx, v.d_pack_p, v.d_pack_z, np, stream, "v22.pcg.p0")) return false;
    double rz = 0.0;
    if (!dot_pack_gpu(ctx, v.d_pack_r, v.d_pack_z, rz, stream)) return false;
    if (!(rz > 0.0) || !std::isfinite(rz)) return true;

    const double tol_abs = std::max(rtol * b_norm, 1.0e-300);
    for (uint32_t it = 0u; it < max_iter; ++it) {
        apply_v22_tangent_matvec_gpu(
            *ws, v.d_pack_p, 0.0, stiff_scale, mass_coeff, damp_coeff, kv_coeff, slip_damp_coeff,
            v.d_pack_ap, stream);
        if (aux_only) k_v22_mask_aux_only<<<nb, kThreads, 0, stream>>>(pv, aux_solve_g, aux_solve_w, v.d_slip_edges, v.d_pack_ap);
        else if (project_rbm) { if (!rbm_project_pack_gpu(ctx, v.d_pack_ap, stream)) return false; }

        double pap = 0.0;
        if (!dot_pack_gpu(ctx, v.d_pack_p, v.d_pack_ap, pap, stream)) return false;
        if (!(pap > 1.0e-300) || !std::isfinite(pap)) break;

        const double alpha = rz / pap;
        k_v22_axpy<<<nb, kThreads, 0, stream>>>(np, +alpha, v.d_pack_p, d_x);
        k_v22_axpy<<<nb, kThreads, 0, stream>>>(np, -alpha, v.d_pack_ap, v.d_pack_r);
        if (aux_only) k_v22_mask_aux_only<<<nb, kThreads, 0, stream>>>(pv, aux_solve_g, aux_solve_w, v.d_slip_edges, v.d_pack_r);
        else if (project_rbm) { if (!rbm_project_pack_gpu(ctx, v.d_pack_r, stream)) return false; }

        double r_norm2 = 0.0;
        if (!dot_pack_gpu(ctx, v.d_pack_r, v.d_pack_r, r_norm2, stream)) return false;
        if (std::sqrt(std::max(0.0, r_norm2)) <= tol_abs) break;

        k_v22_jacobi_apply<<<nb, kThreads, 0, stream>>>(np, v.d_pack_r, v.d_pack_diag_inv, v.d_pack_z);
        if (aux_only) k_v22_mask_aux_only<<<nb, kThreads, 0, stream>>>(pv, aux_solve_g, aux_solve_w, v.d_slip_edges, v.d_pack_z);
        else if (project_rbm) { if (!rbm_project_pack_gpu(ctx, v.d_pack_z, stream)) return false; }

        double rz_new = 0.0;
        if (!dot_pack_gpu(ctx, v.d_pack_r, v.d_pack_z, rz_new, stream)) return false;
        if (!(rz_new > 0.0) || !std::isfinite(rz_new)) break;
        const double beta = rz_new / rz;
        k_v22_xpby<<<nb, kThreads, 0, stream>>>(np, v.d_pack_z, beta, v.d_pack_p);
        rz = rz_new;
    }
    if (!aux_only && project_rbm) {
        if (!rbm_project_pack_gpu(ctx, d_x, stream)) return false;
    }
    return true;
}

bool solve_v22_auxiliary_closure_gpu(
    Context &ctx,
    double *d_pack_u,
    const double *d_pack_v,
    const double *d_m_mech,
    double load_scale,
    bool include_external_loads,
    bool solve_w,
    bool eval_h_mel,
    double *d_pack_res,
    GpuV22EvalScalars *out_scalars,
    cudaStream_t stream)
{
    auto *ws = ctx.elasto_ws;
    auto &v = ws->v22;
    const bool solve_g = (ws->n_ghost > 0u);
    const bool has_any_w = (v.n_slip > 0u);
    const PaddedGridDims dims = make_padded_dims(*ws);
    const V22PackView pv = make_pack_view(*ws);

    if (solve_g && v.has_green_lagrange && !v.ghost_seeded) {
        compute_edge_gradients_gpu(*ws, d_pack_u, load_scale, true, v.d_edge_g1, v.d_edge_g2, stream);
        k_v22_seed_ghosts_from_interior<<<blocks_for(ws->n_ghost), kThreads, 0, stream>>>(
            dims, pv, ws->d_ghost_edges, ws->n_ghost,
            ws->d_edges[0], ws->d_edges[1], ws->d_edges[2],
            v.d_edge_g1[0], v.d_edge_g1[1], v.d_edge_g1[2],
            v.d_edge_g2[0], v.d_edge_g2[1], v.d_edge_g2[2], d_pack_u);
        v.ghost_seeded = true;
    }

    if (!solve_g && !has_any_w) {
        return eval_v22_forces_and_residuals_gpu(
            ctx, d_pack_u, d_pack_v, d_m_mech, load_scale, include_external_loads,
            false, eval_h_mel, d_pack_res, out_scalars, stream);
    }

    const uint32_t nb = blocks_for(v.n_pack);
    k_v22_build_diag_precond<<<nb, kThreads, 0, stream>>>(
        dims, pv, ws->d_material_id_mask, ws->d_materials,
        ws->d_faces_x, ws->d_faces_y, ws->d_faces_z,
        ws->d_edges[0], ws->d_edges[1], ws->d_edges[2],
        ws->d_ghost_edges, ws->n_ghost,
        v.d_split_faces, v.n_split, v.d_slip_edges, v.n_slip,
        1.0, 0.0, 0.0, 0.0, v.d_pack_diag_inv);

    const uint32_t max_it = v.has_green_lagrange ? 12u : 2u;
    const uint32_t pcg_max = std::max<uint32_t>(64u, 4u * (ws->n_ghost + v.n_slip) + 32u);
    const double aux_abs_floor = 1.0e-28 * std::min(1.0, ws->vc);
    double aux_ref_norm = 0.0;
    for (uint32_t it = 0u; it < max_it; ++it) {
        if (!eval_v22_forces_and_residuals_gpu(
                ctx, d_pack_u, d_pack_v, d_m_mech, load_scale, include_external_loads,
                false, false, d_pack_res, nullptr, stream)) {
            return false;
        }
        k_v22_build_newton_rhs<<<nb, kThreads, 0, stream>>>(pv, d_pack_res, v.d_pack_rhs);
        k_v22_mask_aux_only<<<nb, kThreads, 0, stream>>>(pv, solve_g, solve_w, v.d_slip_edges, v.d_pack_rhs);
        double rn2 = 0.0;
        if (!dot_pack_gpu(ctx, v.d_pack_rhs, v.d_pack_rhs, rn2, stream)) return false;
        const double rn = std::sqrt(std::max(0.0, rn2));
        if (it == 0u) aux_ref_norm = std::max(rn, 1.0e-300);
        if (rn <= aux_abs_floor || (it > 0u && rn <= 1.0e-13 * aux_ref_norm)) break;

        if (!pcg_solve_v22_gpu(
                ctx, v.d_pack_rhs, v.d_pack_du,
                1.0, 0.0, 0.0, 0.0, 0.0, false, true, solve_g, solve_w,
                1.0e-12, pcg_max, stream)) {
            return false;
        }
        k_v22_axpy<<<nb, kThreads, 0, stream>>>(v.n_pack, 1.0, v.d_pack_du, d_pack_u);
    }

    return eval_v22_forces_and_residuals_gpu(
        ctx, d_pack_u, d_pack_v, d_m_mech, load_scale, include_external_loads,
        false, eval_h_mel, d_pack_res, out_scalars, stream);
}

} // namespace

bool elasto_v22_solve_quasistatic_gpu(
    Context &ctx,
    const double *d_m_mech,
    double time_s,
    cudaStream_t stream)
{
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr || !ws->v22.has_v22) return true;
    auto &v = ws->v22;
    const PaddedGridDims dims = make_padded_dims(*ws);
    const V22PackView pv = make_pack_view(*ws);
    const uint32_t nb = blocks_for(v.n_pack);

    if (ws->drives.has_any) {
        if (!elasto_eval_drives_at_time(ctx, time_s, stream)) return false;
        if (ws->drives.has_cell_stresses &&
            !elasto_apply_drive_cell_stresses_voigt(ctx, ws->d_cell_drive_stress, stream)) return false;
        if (ws->drives.has_ghost_tractions &&
            !elasto_apply_drive_ghost_tractions(ctx, ws->d_bdy_dyn_traction, stream)) return false;
    }

    k_v22_pack_from_padded<<<nb, kThreads, 0, stream>>>(
        dims, pv, ws->u.x, ws->u.y, ws->u.z,
        v.d_u_split_plus, v.d_gl_ghost_g, v.d_edge_slip_w, v.d_pack_u);

    k_v22_build_diag_precond<<<nb, kThreads, 0, stream>>>(
        dims, pv, ws->d_material_id_mask, ws->d_materials,
        ws->d_faces_x, ws->d_faces_y, ws->d_faces_z,
        ws->d_edges[0], ws->d_edges[1], ws->d_edges[2],
        ws->d_ghost_edges, ws->n_ghost,
        v.d_split_faces, v.n_split, v.d_slip_edges, v.n_slip,
        1.0, 0.0, 0.0, 0.0, v.d_pack_diag_inv);

    const uint32_t load_steps = std::max(1u, v.load_steps);
    const uint32_t max_newton = std::max(1u, v.newton_max_iterations);
    const double area_min = ws->plane_stress_2d
        ? (ws->dx * ws->dy)
        : std::min({ws->dx * ws->dy, ws->dy * ws->dz, ws->dz * ws->dx});
    const double newton_atol_eff = v.newton_atol * std::min(1.0, area_min);
    const uint32_t pcg_max = static_cast<uint32_t>(std::min<uint64_t>(v.n_pack * 4u + 256u, 8192u));
    uint32_t total_iters = 0u;
    uint32_t last_step_iters = 0u;
    double last_rel_res = 0.0;
    GpuV22EvalScalars last_sc{};

    double lam_prev = 0.0;
    for (uint32_t step = 1u; step <= load_steps; ++step) {
        const double lam = static_cast<double>(step) / static_cast<double>(load_steps);
        const double dlam = lam - lam_prev;
        if (step == 1u) {
            /* Populate reference tangent state at current u before Dirichlet lifting */
            if (!eval_v22_forces_and_residuals_gpu(
                    ctx, v.d_pack_u, nullptr, d_m_mech, 0.0, false, false, false,
                    v.d_pack_res, nullptr, stream)) {
                return false;
            }
        }
        /* Smooth linear Dirichlet-lifting predictor so large prescribed boundary displacements
         * distribute cleanly into interior faces before evaluating nonlinear Jacobian J */
        if (dlam > 0.0) {
            k_v22_set_dirichlet_delta_pack<<<nb, kThreads, 0, stream>>>(
                pv, ws->d_faces_x, ws->d_faces_y, ws->d_faces_z, v.d_pack_u, lam, v.d_pack_u_trial);
            double ddir2 = 0.0;
            if (!dot_pack_gpu(ctx, v.d_pack_u_trial, v.d_pack_u_trial, ddir2, stream)) return false;
            apply_v22_tangent_matvec_gpu(
                *ws, v.d_pack_u_trial, (ddir2 > 0.0 || load_steps > 1u) ? dlam : 0.0,
                1.0, 0.0, 0.0, 0.0, 0.0, v.d_pack_rhs, stream);
            double lift_rhs2 = 0.0;
            if (!dot_pack_gpu(ctx, v.d_pack_rhs, v.d_pack_rhs, lift_rhs2, stream)) return false;
            if (lift_rhs2 > 0.0) {
                k_v22_scale_vec<<<nb, kThreads, 0, stream>>>(v.n_pack, -1.0, v.d_pack_rhs);
                if (!pcg_solve_v22_gpu(
                        ctx, v.d_pack_rhs, v.d_pack_du,
                        1.0, 0.0, 0.0, 0.0, 0.0, ws->rbm.has_any, false, false, false,
                        1.0e-10, pcg_max, stream)) {
                    return false;
                }
                k_v22_axpy<<<nb, kThreads, 0, stream>>>(v.n_pack, 1.0, v.d_pack_du, v.d_pack_u);
            }
        }
        k_v22_apply_dirichlet_pack<<<blocks_for(v.off_usp), kThreads, 0, stream>>>(
            pv, ws->d_faces_x, ws->d_faces_y, ws->d_faces_z, lam, v.d_pack_u);
        if (step == 1u && v.has_green_lagrange && ws->n_ghost > 0u && !v.ghost_seeded) {
            compute_edge_gradients_gpu(*ws, v.d_pack_u, lam, true, v.d_edge_g1, v.d_edge_g2, stream);
            k_v22_seed_ghosts_from_interior<<<blocks_for(ws->n_ghost), kThreads, 0, stream>>>(
                dims, pv, ws->d_ghost_edges, ws->n_ghost,
                ws->d_edges[0], ws->d_edges[1], ws->d_edges[2],
                v.d_edge_g1[0], v.d_edge_g1[1], v.d_edge_g1[2],
                v.d_edge_g2[0], v.d_edge_g2[1], v.d_edge_g2[2], v.d_pack_u);
            v.ghost_seeded = true;
        }
        lam_prev = lam;

        if (!eval_v22_forces_and_residuals_gpu(
                ctx, v.d_pack_u, nullptr, d_m_mech, lam, true, false, false,
                v.d_pack_res, &last_sc, stream)) {
            return false;
        }
        k_v22_build_newton_rhs<<<nb, kThreads, 0, stream>>>(pv, v.d_pack_res, v.d_pack_rhs);
        if (ws->rbm.has_any) {
            if (!rbm_project_pack_gpu(ctx, v.d_pack_rhs, stream)) return false;
        }
        double r0_sq = 0.0;
        if (!dot_pack_gpu(ctx, v.d_pack_rhs, v.d_pack_rhs, r0_sq, stream)) return false;
        const double r0_norm = std::sqrt(std::max(0.0, r0_sq));
        double r_curr = r0_norm;
        const double ref_norm = std::max(r0_norm, 1.0e-300);
        uint32_t step_iters = 0u;
        bool converged = (r_curr <= newton_atol_eff);

        for (uint32_t nit = 0u; !converged && nit < max_newton; ++nit) {
            step_iters = nit + 1u;
            const double pcg_rtol = std::clamp(1.0e-3 * v.newton_rtol, 1.0e-14, 1.0e-11);
            if (!pcg_solve_v22_gpu(
                    ctx, v.d_pack_rhs, v.d_pack_du,
                    1.0, 0.0, 0.0, 0.0, 0.0, ws->rbm.has_any, false, false, false,
                    pcg_rtol, pcg_max, stream)) {
                return false;
            }

            /* Backtracking line search guarding J > 0 and monotonic residual decrease */
            double alpha = 1.0;
            bool accepted = false;
            double trial_norm = r_curr;
            GpuV22EvalScalars trial_sc{};
            for (int ls = 0; ls < 12; ++ls) {
                k_v22_lincomb2<<<nb, kThreads, 0, stream>>>(
                    v.n_pack, 1.0, v.d_pack_u, alpha, v.d_pack_du, v.d_pack_u_trial);
                k_v22_apply_dirichlet_pack<<<blocks_for(v.off_usp), kThreads, 0, stream>>>(
                    pv, ws->d_faces_x, ws->d_faces_y, ws->d_faces_z, lam, v.d_pack_u_trial);
                if (eval_v22_forces_and_residuals_gpu(
                        ctx, v.d_pack_u_trial, nullptr, d_m_mech, lam, true, false, false,
                        v.d_pack_res, &trial_sc, stream)) {
                    k_v22_build_newton_rhs<<<nb, kThreads, 0, stream>>>(pv, v.d_pack_res, v.d_pack_rhs);
                    if (ws->rbm.has_any) {
                        if (!rbm_project_pack_gpu(ctx, v.d_pack_rhs, stream)) return false;
                    }
                    double tn2 = 0.0;
                    if (!dot_pack_gpu(ctx, v.d_pack_rhs, v.d_pack_rhs, tn2, stream)) return false;
                    trial_norm = std::sqrt(std::max(0.0, tn2));
                    if (std::isfinite(trial_norm) &&
                        (trial_norm <= (1.0 - 1.0e-4 * alpha) * r_curr ||
                         trial_norm <= newton_atol_eff ||
                         trial_norm <= v.newton_rtol * ref_norm)) {
                        accepted = true;
                        break;
                    }
                }
                alpha *= 0.5;
            }
            if (!accepted) {
                ctx.last_error = "v22_newton_line_search_failed: could not find positive-Jacobian descent step";
                return false;
            }
            if (!ws_d2d_async(ctx, v.d_pack_u, v.d_pack_u_trial, v.n_pack, stream, "v22.newton.accept")) return false;
            r_curr = trial_norm;
            last_sc = trial_sc;
            last_rel_res = r_curr / ref_norm;
            if (r_curr <= newton_atol_eff || last_rel_res <= v.newton_rtol) {
                converged = true;
            }
        }
        last_step_iters = step_iters;
        total_iters += step_iters;
        if (!converged) {
            ctx.last_error = "v22_newton_not_converged: exceeded newton_max_iterations";
            return false;
        }
    }

    k_v22_unpack_to_padded<<<nb, kThreads, 0, stream>>>(
        dims, pv, v.d_pack_u, ws->u.x, ws->u.y, ws->u.z,
        v.d_u_split_plus, v.d_gl_ghost_g, v.d_edge_slip_w);

    v.last_newton_iterations = last_step_iters;
    v.total_newton_iterations += total_iters;
    v.last_newton_rel_residual = last_rel_res;
    v.last_interface_energy_j = last_sc.e_if;
    v.min_deformation_jacobian = last_sc.min_j;
    v.max_green_lagrange_strain = last_sc.max_gl_strain;
    ws->last_residual_norm = last_rel_res;
    ws->forces_valid = false;

    fullmag_fdm_mark_device_operator(ctx, FULLMAG_FDM_OPERATOR_MECH_ITERATIVE_SOLVE);
    if (ctx.elasto_solver_resolved == FULLMAG_FDM_LINEAR_SOLVER_DIRECT_CUDSS_MKL) {
        fullmag_fdm_mark_device_operator(ctx, FULLMAG_FDM_OPERATOR_MECH_DIRECT_SOLVE);
    }
    return true;
}

bool elasto_v22_verlet_substep_gpu(
    Context &ctx,
    const double *d_m_start,
    const double *d_m_end,
    double t_start,
    double dt_sub,
    cudaStream_t stream)
{
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr || !ws->v22.has_v22 || dt_sub <= 0.0) return true;
    auto &v = ws->v22;
    const PaddedGridDims dims = make_padded_dims(*ws);
    const V22PackView pv = make_pack_view(*ws);
    const uint32_t nb = blocks_for(v.n_pack);
    const uint32_t nb_vel = blocks_for(v.off_g);

    k_v22_pack_from_padded<<<nb, kThreads, 0, stream>>>(
        dims, pv, ws->u.x, ws->u.y, ws->u.z,
        v.d_u_split_plus, v.d_gl_ghost_g, v.d_edge_slip_w, v.d_pack_u);
    k_v22_pack_from_padded<<<nb, kThreads, 0, stream>>>(
        dims, pv, ws->v.x, ws->v.y, ws->v.z,
        v.d_v_split_plus, v.d_gl_ghost_g_dot, v.d_edge_slip_w_dot, v.d_pack_v);

    /* Apply the exact normal damping before evaluating any velocity-dependent force. */
    if (v.has_schoenberg && v.has_normal_dashpot && v.n_split > 0u) {
        k_v22_verlet_normal_dashpot_kick<<<blocks_for(v.n_split), kThreads, 0, stream>>>(
            pv, v.d_split_faces, v.n_split, 0.5 * dt_sub, v.d_pack_v);
    }

    if (ws->drives.has_any) {
        if (!elasto_eval_drives_at_time(ctx, t_start, stream)) return false;
        if (ws->drives.has_cell_stresses &&
            !elasto_apply_drive_cell_stresses_voigt(ctx, ws->d_cell_drive_stress, stream)) return false;
        if (ws->drives.has_ghost_tractions &&
            !elasto_apply_drive_ghost_tractions(ctx, ws->d_bdy_dyn_traction, stream)) return false;
    }
    if (!solve_v22_auxiliary_closure_gpu(
            ctx, v.d_pack_u, v.d_pack_v, d_m_start, 1.0, true,
            !v.has_viscous_slip, false, v.d_pack_res, nullptr, stream)) {
        return false;
    }

    /* First mechanical half-kick and full displacement drift. */
    k_v22_verlet_kick_and_drift<<<nb_vel, kThreads, 0, stream>>>(
        pv, ws->d_faces_x, ws->d_faces_y, ws->d_faces_z,
        v.d_split_faces, v.n_split, v.d_pack_res, dt_sub, true, v.d_pack_u, v.d_pack_v);

    /* Advance viscous edge slip via L-stable Backward-Euler ODE */
    if (v.has_schoenberg && v.has_viscous_slip && v.n_slip > 0u) {
        if (!eval_v22_forces_and_residuals_gpu(
                ctx, v.d_pack_u, v.d_pack_v, d_m_end, 1.0, true, false, false,
                v.d_pack_res, nullptr, stream)) {
            return false;
        }
        k_v22_verlet_viscous_edge_slip<<<blocks_for(v.n_slip), kThreads, 0, stream>>>(
            pv, v.d_slip_edges, v.n_slip,
            ws->d_edges[0], ws->d_edges[1], ws->d_edges[2],
            v.d_pack_res, dt_sub, v.d_pack_u, v.d_pack_v);
    }

    /* Force at t_start + dt_sub */
    if (ws->drives.has_any) {
        if (!elasto_eval_drives_at_time(ctx, t_start + dt_sub, stream)) return false;
        if (ws->drives.has_cell_stresses &&
            !elasto_apply_drive_cell_stresses_voigt(ctx, ws->d_cell_drive_stress, stream)) return false;
        if (ws->drives.has_ghost_tractions &&
            !elasto_apply_drive_ghost_tractions(ctx, ws->d_bdy_dyn_traction, stream)) return false;
    }
    GpuV22EvalScalars end_sc{};
    if (!solve_v22_auxiliary_closure_gpu(
            ctx, v.d_pack_u, v.d_pack_v, d_m_end, 1.0, true,
            !v.has_viscous_slip, false, v.d_pack_res, &end_sc, stream)) {
        return false;
    }

    /* Second mechanical half-kick, followed by the other half of the viscous flow. */
    k_v22_verlet_kick_and_drift<<<nb_vel, kThreads, 0, stream>>>(
        pv, ws->d_faces_x, ws->d_faces_y, ws->d_faces_z,
        v.d_split_faces, v.n_split, v.d_pack_res, dt_sub, false, v.d_pack_u, v.d_pack_v);
    if (v.has_schoenberg && v.has_normal_dashpot && v.n_split > 0u) {
        k_v22_verlet_normal_dashpot_kick<<<blocks_for(v.n_split), kThreads, 0, stream>>>(
            pv, v.d_split_faces, v.n_split, 0.5 * dt_sub, v.d_pack_v);
    }

    k_v22_unpack_to_padded<<<nb, kThreads, 0, stream>>>(
        dims, pv, v.d_pack_u, ws->u.x, ws->u.y, ws->u.z,
        v.d_u_split_plus, v.d_gl_ghost_g, v.d_edge_slip_w);
    k_v22_unpack_to_padded<<<nb, kThreads, 0, stream>>>(
        dims, pv, v.d_pack_v, ws->v.x, ws->v.y, ws->v.z,
        v.d_v_split_plus, v.d_gl_ghost_g_dot, v.d_edge_slip_w_dot);

    v.last_interface_energy_j = end_sc.e_if;
    v.min_deformation_jacobian = end_sc.min_j;
    v.max_green_lagrange_strain = end_sc.max_gl_strain;
    ws->forces_valid = false;
    ++ws->subcycle_step_id;
    fullmag_fdm_note_operator_device_execution(ctx, FULLMAG_FDM_OPERATOR_ELASTODYNAMICS_VERLET);
    return true;
}

bool elasto_v22_hht_substep_gpu(
    Context &ctx,
    const double *d_m_start,
    const double *d_m_end,
    double t_start,
    double dt_sub,
    cudaStream_t stream)
{
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr || !ws->v22.has_v22 || dt_sub <= 0.0) return true;
    auto &v = ws->v22;
    const PaddedGridDims dims = make_padded_dims(*ws);
    const V22PackView pv = make_pack_view(*ws);
    const uint32_t nb = blocks_for(v.n_pack);

    const double alpha = ws->hht.alpha_hht;
    const double beta = ws->hht.beta_nm;
    const double gamma = ws->hht.gamma_nm;
    const double one_p_a = 1.0 + alpha;
    const double c0 = 1.0 / (beta * dt_sub * dt_sub);
    const double c1 = gamma / (beta * dt_sub);
    const double inv_dt_slip = 1.0 / dt_sub;

    k_v22_pack_from_padded<<<nb, kThreads, 0, stream>>>(
        dims, pv, ws->u.x, ws->u.y, ws->u.z,
        v.d_u_split_plus, v.d_gl_ghost_g, v.d_edge_slip_w, v.d_pack_u_n);
    k_v22_pack_from_padded<<<nb, kThreads, 0, stream>>>(
        dims, pv, ws->v.x, ws->v.y, ws->v.z,
        v.d_v_split_plus, v.d_gl_ghost_g_dot, v.d_edge_slip_w_dot, v.d_pack_v_n);

    if (ws->drives.has_any) {
        if (!elasto_eval_drives_at_time(ctx, t_start, stream)) return false;
        if (ws->drives.has_cell_stresses &&
            !elasto_apply_drive_cell_stresses_voigt(ctx, ws->d_cell_drive_stress, stream)) return false;
        if (ws->drives.has_ghost_tractions &&
            !elasto_apply_drive_ghost_tractions(ctx, ws->d_bdy_dyn_traction, stream)) return false;
    }
    if (!eval_v22_forces_and_residuals_gpu(
            ctx, v.d_pack_u_n, v.d_pack_v_n, d_m_start, 1.0, true, true, false,
            v.d_pack_f0, nullptr, stream)) {
        return false;
    }

    if (!v.hht_initialized) {
        k_v22_hht_init_accel<<<nb, kThreads, 0, stream>>>(
            pv, ws->d_faces_x, ws->d_faces_y, ws->d_faces_z,
            v.d_split_faces, v.n_split, v.d_pack_f0, v.d_pack_v_n, v.d_pack_a_curr);
        v.hht_initialized = true;
    }
    if (!ws_d2d_async(ctx, v.d_pack_a_n, v.d_pack_a_curr, v.n_pack, stream, "v22.hht.an")) return false;

    /* Predictor (reuse d_pack_u_trial/v_trial for u_pred/v_pred; d_pack_u/v for current iterate) */
    k_v22_hht_predict<<<nb, kThreads, 0, stream>>>(
        pv, ws->d_faces_x, ws->d_faces_y, ws->d_faces_z,
        dt_sub, beta, gamma,
        v.d_pack_u_n, v.d_pack_v_n, v.d_pack_a_n,
        v.d_pack_u_trial, v.d_pack_v_trial, v.d_pack_u, v.d_pack_v);

    if (ws->drives.has_any) {
        if (!elasto_eval_drives_at_time(ctx, t_start + dt_sub, stream)) return false;
        if (ws->drives.has_cell_stresses &&
            !elasto_apply_drive_cell_stresses_voigt(ctx, ws->d_cell_drive_stress, stream)) return false;
        if (ws->drives.has_ghost_tractions &&
            !elasto_apply_drive_ghost_tractions(ctx, ws->d_bdy_dyn_traction, stream)) return false;
    }

    k_v22_build_diag_precond<<<nb, kThreads, 0, stream>>>(
        dims, pv, ws->d_material_id_mask, ws->d_materials,
        ws->d_faces_x, ws->d_faces_y, ws->d_faces_z,
        ws->d_edges[0], ws->d_edges[1], ws->d_edges[2],
        ws->d_ghost_edges, ws->n_ghost,
        v.d_split_faces, v.n_split, v.d_slip_edges, v.n_slip,
        one_p_a, c0, one_p_a * c1, inv_dt_slip, v.d_pack_diag_inv);

    const uint32_t max_newton = v.has_green_lagrange ? std::max(1u, v.newton_max_iterations) : 2u;
    const double rtol = v.has_green_lagrange ? v.newton_rtol : 1.0e-11;
    const double area_min = ws->plane_stress_2d
        ? (ws->dx * ws->dy)
        : std::min({ws->dx * ws->dy, ws->dy * ws->dz, ws->dz * ws->dx});
    const double newton_atol_eff = v.newton_atol * std::min(1.0, area_min);
    const uint32_t pcg_max = static_cast<uint32_t>(std::min<uint64_t>(v.n_pack * 4u + 256u, 8192u));
    double ref_norm = 1.0;
    GpuV22EvalScalars last_sc{};

    for (uint32_t nit = 0u; nit < max_newton; ++nit) {
        k_v22_hht_update_vel<<<nb, kThreads, 0, stream>>>(
            pv, ws->d_faces_x, ws->d_faces_y, ws->d_faces_z,
            c1, inv_dt_slip, v.d_pack_u_trial, v.d_pack_v_trial,
            v.d_pack_u_n, v.d_pack_u, v.d_pack_v);

        if (!eval_v22_forces_and_residuals_gpu(
                ctx, v.d_pack_u, v.d_pack_v, d_m_end, 1.0, true, true, false,
                v.d_pack_res, &last_sc, stream)) {
            return false;
        }
        k_v22_hht_build_residual<<<nb, kThreads, 0, stream>>>(
            pv, ws->d_faces_x, ws->d_faces_y, ws->d_faces_z,
            v.d_split_faces, v.n_split, alpha, c0,
            v.d_pack_u, v.d_pack_u_trial, v.d_pack_v, v.d_pack_v_n,
            v.d_pack_f0, v.d_pack_res, v.d_pack_rhs);

        double rn2 = 0.0;
        if (!dot_pack_gpu(ctx, v.d_pack_rhs, v.d_pack_rhs, rn2, stream)) return false;
        const double r_norm = std::sqrt(std::max(0.0, rn2));
        if (nit == 0u) ref_norm = std::max(r_norm, 1.0e-300);
        if (r_norm <= newton_atol_eff || r_norm <= rtol * ref_norm) break;

        if (!pcg_solve_v22_gpu(
                ctx, v.d_pack_rhs, v.d_pack_du,
                one_p_a, c0, one_p_a * c1, c1, inv_dt_slip,
                false, false, false, false,
                1.0e-12, pcg_max, stream)) {
            return false;
        }
        k_v22_axpy<<<nb, kThreads, 0, stream>>>(v.n_pack, 1.0, v.d_pack_du, v.d_pack_u);
    }

    k_v22_hht_finalize<<<nb, kThreads, 0, stream>>>(
        pv, ws->d_faces_x, ws->d_faces_y, ws->d_faces_z,
        c0, gamma * dt_sub, inv_dt_slip,
        v.d_pack_u, v.d_pack_u_trial, v.d_pack_v_trial, v.d_pack_u_n,
        v.d_pack_a_curr, v.d_pack_v);

    k_v22_unpack_to_padded<<<nb, kThreads, 0, stream>>>(
        dims, pv, v.d_pack_u, ws->u.x, ws->u.y, ws->u.z,
        v.d_u_split_plus, v.d_gl_ghost_g, v.d_edge_slip_w);
    k_v22_unpack_to_padded<<<nb, kThreads, 0, stream>>>(
        dims, pv, v.d_pack_v, ws->v.x, ws->v.y, ws->v.z,
        v.d_v_split_plus, v.d_gl_ghost_g_dot, v.d_edge_slip_w_dot);

    v.last_interface_energy_j = last_sc.e_if;
    v.min_deformation_jacobian = last_sc.min_j;
    v.max_green_lagrange_strain = last_sc.max_gl_strain;
    ws->forces_valid = false;
    ++ws->subcycle_step_id;
    fullmag_fdm_mark_device_operator(ctx, FULLMAG_FDM_OPERATOR_MECH_ITERATIVE_SOLVE);
    return true;
}

__global__ void k_v22_store_energy_reduce(
    double * __restrict__ d_energy_reduce,
    double e_el_total,
    double e_kin,
    double e_mel,
    double max_u,
    double max_eps)
{
    if (threadIdx.x == 0 && blockIdx.x == 0) {
        d_energy_reduce[0] = e_el_total;
        d_energy_reduce[1] = e_kin;
        d_energy_reduce[2] = e_mel;
        d_energy_reduce[3] = max_u;
        d_energy_reduce[4] = max_eps;
        d_energy_reduce[5] = 0.0;
        d_energy_reduce[6] = 0.0;
        d_energy_reduce[7] = 0.0;
    }
}

bool elasto_v22_eval_h_mel_and_energies_gpu(
    Context &ctx,
    double time_s,
    bool write_mag_h_mel,
    cudaStream_t stream)
{
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr || !ws->v22.has_v22) return true;
    auto &v = ws->v22;
    const PaddedGridDims dims = make_padded_dims(*ws);
    const V22PackView pv = make_pack_view(*ws);
    const uint32_t nb = blocks_for(v.n_pack);

    if (ws->drives.has_any) {
        if (!elasto_eval_drives_at_time(ctx, time_s, stream)) return false;
        if (ws->drives.has_cell_stresses &&
            !elasto_apply_drive_cell_stresses_voigt(ctx, ws->d_cell_drive_stress, stream)) return false;
        if (ws->drives.has_ghost_tractions &&
            !elasto_apply_drive_ghost_tractions(ctx, ws->d_bdy_dyn_traction, stream)) return false;
    }

    const bool has_m = ctx.has_multilayer_plan_v2
        ? !ctx.multilayer_layers.empty()
        : (ctx.cell_count > 0u && ctx.m.x != nullptr);
    if (has_m) {
        if (ctx.has_multilayer_plan_v2) {
            if (!elasto_push_multilayer_m_to_mech(ctx, ws->d_cell_m_mech, stream)) return false;
        } else {
            if (!elasto_push_magnetization_to_mech(ctx, ctx.m, ws->d_cell_m_mech, stream)) return false;
        }
    }

    k_v22_pack_from_padded<<<nb, kThreads, 0, stream>>>(
        dims, pv, ws->u.x, ws->u.y, ws->u.z,
        v.d_u_split_plus, v.d_gl_ghost_g, v.d_edge_slip_w, v.d_pack_u);
    k_v22_pack_from_padded<<<nb, kThreads, 0, stream>>>(
        dims, pv, ws->v.x, ws->v.y, ws->v.z,
        v.d_v_split_plus, v.d_gl_ghost_g_dot, v.d_edge_slip_w_dot, v.d_pack_v);

    GpuV22EvalScalars sc{};
    if (!solve_v22_auxiliary_closure_gpu(
            ctx, v.d_pack_u, v.d_pack_v, has_m ? ws->d_cell_m_mech : nullptr,
            1.0, true, !v.has_viscous_slip, write_mag_h_mel && has_m,
            v.d_pack_res, &sc, stream)) {
        return false;
    }
    /* Persist updated ghost / slip DOFs */
    if (ws->n_ghost > 0u) {
        if (!ws_d2d_async(ctx, v.d_gl_ghost_g, v.d_pack_u + v.off_g, ws->n_ghost, stream, "v22.obs.g")) return false;
    }
    if (v.n_slip > 0u && !v.has_viscous_slip) {
        if (!ws_d2d_async(ctx, v.d_edge_slip_w, v.d_pack_u + v.off_w, v.n_slip, stream, "v22.obs.w")) return false;
    }

    /* Commit observable buffers used by workspace.cu copy paths */
    if (!ws_d2d_async(ctx, ws->d_cell_eps_voigt, v.d_cell_e_voigt, 6u * ws->n_cells, stream, "v22.obs.eps") ||
        !ws_d2d_async(ctx, ws->d_cell_mel_rot, v.d_cell_rot_stress, 3u * ws->n_cells, stream, "v22.obs.rot")) {
        return false;
    }
    k_v22_reconstruct_cell_sigma_virieux<<<blocks_for(ws->n_cells), kThreads, 0, stream>>>(
        dims, pv, ws->d_material_id_mask, ws->d_materials, ws->d_theta_cell,
        ws->d_edges[0], ws->d_edges[1], ws->d_edges[2],
        v.d_edge_g1[0], v.d_edge_g1[1], v.d_edge_g1[2],
        v.d_edge_g2[0], v.d_edge_g2[1], v.d_edge_g2[2],
        v.d_cell_e_voigt, v.d_cell_s_el_voigt, ws->d_cell_sigma_voigt);

    /* Populate ws->d_energy_reduce on device (ZERO hot-loop H2D cudaMemcpy!) */
    k_v22_store_energy_reduce<<<1, 1, 0, stream>>>(
        ws->d_energy_reduce,
        sc.e_el_bulk + sc.e_if,
        sc.e_kin,
        sc.e_mel,
        sc.max_u,
        sc.max_gl_strain);
    const cudaError_t err = cudaGetLastError();
    if (err != cudaSuccess) {
        set_cuda_error(ctx, "v22.obs.energy_reduce.kernel", err);
        return false;
    }

    v.last_interface_energy_j = sc.e_if;
    v.min_deformation_jacobian = sc.min_j;
    v.max_green_lagrange_strain = sc.max_gl_strain;
    ws->last_e_el = sc.e_el_bulk + sc.e_if;
    ws->last_e_kin_el = sc.e_kin;
    ws->last_e_mel = sc.e_mel;
    ws->last_max_disp_m = sc.max_u;
    ws->last_max_strain = sc.max_gl_strain;
    return true;
}

__global__ void k_v22_export_pk1_elastic(
    uint64_t nc,
    const uint16_t *mat_id_mask,
    const uint32_t *mat_kinematics,
    uint32_t default_kinematics,
    const double *cell_f_mat,
    const double *cell_s_el_voigt,
    double *cell_pk1_out)
{
    const uint64_t c = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (c >= nc) return;
    const uint16_t mid = mat_id_mask[c];
    if (mid == 0u) {
        for (int i = 0; i < 9; ++i) cell_pk1_out[9u * c + i] = 0.0;
        return;
    }
    const uint32_t kin = (mat_kinematics != nullptr) ? mat_kinematics[mid] : default_kinematics;
    if (kin != FULLMAG_FDM_KINEMATICS_GREEN_LAGRANGE) return;
    double s_mat[3][3];
    voigt6_to_sym3_dev(cell_s_el_voigt + 6u * c, s_mat);
    const double *f = cell_f_mat + 9u * c;
    for (int i = 0; i < 3; ++i) {
        for (int j = 0; j < 3; ++j) {
            cell_pk1_out[9u * c + 3u * i + j] =
                f[3u * i] * s_mat[0][j] + f[3u * i + 1u] * s_mat[1][j] + f[3u * i + 2u] * s_mat[2][j];
        }
    }
}

bool elasto_v22_reconstruct_and_copy_field_f64(
    Context &ctx,
    uint32_t field_id,
    double *host_out,
    uint64_t host_len,
    cudaStream_t stream)
{
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr || host_out == nullptr) return false;
    const uint64_t nc = ws->n_cells;
    auto &v = ws->v22;

    if (field_id == kMechFieldGlStrain) {
        if (host_len != 6u * nc) return false;
        const double *src = v.has_v22 ? v.d_cell_e_voigt : ws->d_cell_eps_voigt;
        return ws_d2h(ctx, host_out, src, host_len, "v22.copy.gl_strain");
    }
    if (field_id == kMechFieldPk2Stress) {
        if (host_len != 6u * nc) return false;
        const double *src = (v.has_v22 && v.has_green_lagrange) ? v.d_cell_s_el_voigt : ws->d_cell_sigma_voigt;
        return ws_d2h(ctx, host_out, src, host_len, "v22.copy.pk2_stress");
    }
    if (field_id == kMechFieldPk1Stress) {
        if (host_len != 9u * nc) return false;
        if (v.has_v22) {
            if (v.has_green_lagrange) {
                k_v22_export_pk1_elastic<<<blocks_for(nc), kThreads, 0, stream>>>(
                    nc, ws->d_material_id_mask, v.d_mat_kinematics, v.kinematics,
                    v.d_cell_f_mat, v.d_cell_s_el_voigt, v.d_cell_pk1_mat);
                cudaError_t err = cudaGetLastError();
                if (err == cudaSuccess) err = cudaStreamSynchronize(stream);
                if (err != cudaSuccess) {
                    set_cuda_error(ctx, "v22.export.pk1", err);
                    return false;
                }
            }
            return ws_d2h(ctx, host_out, v.d_cell_pk1_mat, host_len, "v22.copy.pk1_stress");
        }
        std::vector<double> s6(6u * nc, 0.0);
        if (!ws_d2h(ctx, s6.data(), ws->d_cell_sigma_voigt, s6.size(), "v22.copy.pk1_from_s6")) return false;
        for (uint64_t c = 0; c < nc; ++c) {
            host_out[9u * c + 0u] = s6[6u * c + 0u];
            host_out[9u * c + 1u] = s6[6u * c + 5u];
            host_out[9u * c + 2u] = s6[6u * c + 4u];
            host_out[9u * c + 3u] = s6[6u * c + 5u];
            host_out[9u * c + 4u] = s6[6u * c + 1u];
            host_out[9u * c + 5u] = s6[6u * c + 3u];
            host_out[9u * c + 6u] = s6[6u * c + 4u];
            host_out[9u * c + 7u] = s6[6u * c + 3u];
            host_out[9u * c + 8u] = s6[6u * c + 2u];
        }
        return true;
    }
    if (!v.has_v22) return false;
    if (field_id == kMechFieldOmegaRot) {
        if (host_len != 3u * nc) return false;
        return ws_d2h(ctx, host_out, v.d_cell_omega_v22, host_len, "v22.copy.omega_rot");
    }
    if (field_id == kMechFieldU || field_id == kMechFieldUDot) {
        if (host_len != 3u * nc) return false;
        const PaddedGridDims dims = make_padded_dims(*ws);
        const V22PackView pv = make_pack_view(*ws);
        const bool is_vel = (field_id == kMechFieldUDot);
        k_v22_pack_from_padded<<<blocks_for(v.n_pack), kThreads, 0, stream>>>(
            dims, pv,
            is_vel ? ws->v.x : ws->u.x, is_vel ? ws->v.y : ws->u.y, is_vel ? ws->v.z : ws->u.z,
            is_vel ? v.d_v_split_plus : v.d_u_split_plus,
            is_vel ? v.d_gl_ghost_g_dot : v.d_gl_ghost_g,
            is_vel ? v.d_edge_slip_w_dot : v.d_edge_slip_w,
            v.d_pack_u_trial);
        k_v22_reconstruct_cell_u_or_v<<<blocks_for(nc), kThreads, 0, stream>>>(
            dims, pv, ws->d_material_id_mask, v.d_pack_u_trial,
            v.d_face_to_split[0], v.d_face_to_split[1], v.d_face_to_split[2],
            ws->d_cell_vector_scratch);
        cudaStreamSynchronize(stream);
        return ws_d2h(ctx, host_out, ws->d_cell_vector_scratch, host_len, "v22.copy.u_or_v");
    }
    return false;
}

/* ============================================================================
 * Built-in GPU v2.2 Probes (`v22_so3_rotation`, `v22_uniaxial_telemetry`)
 * ============================================================================ */

namespace {

void rodrigues_gpu_probe(const double axis[3], double theta_rad, double q[3][3]) {
    const double n = std::sqrt(axis[0] * axis[0] + axis[1] * axis[1] + axis[2] * axis[2]);
    const double kx = axis[0] / n, ky = axis[1] / n, kz = axis[2] / n;
    const double c = std::cos(theta_rad), s = std::sin(theta_rad), omc = 1.0 - c;
    q[0][0] = c + kx * kx * omc;      q[0][1] = kx * ky * omc - kz * s; q[0][2] = kx * kz * omc + ky * s;
    q[1][0] = ky * kx * omc + kz * s; q[1][1] = c + ky * ky * omc;      q[1][2] = ky * kz * omc - kx * s;
    q[2][0] = kz * kx * omc - ky * s; q[2][1] = kz * ky * omc + kx * s; q[2][2] = c + kz * kz * omc;
}

void fill_iso_u21_gpu(double e_young, double nu, double out21[21]) {
    const double lam = e_young * nu / ((1.0 + nu) * (1.0 - 2.0 * nu));
    const double mu = e_young / (2.0 * (1.0 + nu));
    double c[6][6]{};
    for (int i = 0; i < 3; ++i)
        for (int j = 0; j < 3; ++j) c[i][j] = (i == j) ? (lam + 2.0 * mu) : lam;
    c[3][3] = c[4][4] = c[5][5] = mu;
    int idx = 0;
    for (int i = 0; i < 6; ++i)
        for (int j = i; j < 6; ++j) out21[idx++] = c[i][j];
}

void fill_cubic_u21_gpu(double c11, double c12, double c44, double out21[21]) {
    double c[6][6]{};
    c[0][0] = c[1][1] = c[2][2] = c11;
    c[0][1] = c[1][0] = c[0][2] = c[2][0] = c[1][2] = c[2][1] = c12;
    c[3][3] = c[4][4] = c[5][5] = c44;
    int idx = 0;
    for (int i = 0; i < 6; ++i)
        for (int j = i; j < 6; ++j) out21[idx++] = c[i][j];
}

fullmag_fdm_plan_desc_v2 make_v22_gpu_probe_plan(uint32_t nx, uint32_t ny, uint32_t nz, double h) {
    fullmag_fdm_plan_desc_v2 plan{};
    plan.abi_version = FULLMAG_FDM_PLAN_DESC_ABI_V2;
    plan.struct_size = sizeof(plan);
    plan.base.grid = {nx, ny, nz, h, h, h};
    plan.base.material.saturation_magnetisation = 0.0;
    plan.base.material.exchange_stiffness = 0.0;
    plan.base.material.damping = 0.01;
    plan.base.material.gyromagnetic_ratio = 2.211e5;
    plan.base.integrator = FULLMAG_FDM_INTEGRATOR_RK4;
    plan.base.precision = FULLMAG_FDM_PRECISION_DOUBLE;
    plan.base.enable_demag = 0;
    plan.base.enable_exchange = 0;
    plan.base.stats_mode = FULLMAG_FDM_STATS_FULL;
    plan.base.stats_stride = 1u;
    return plan;
}

fullmag_fdm_elastic_material_v1 make_v22_gpu_mat(double rho, const double u21[21]) {
    fullmag_fdm_elastic_material_v1 m{};
    m.density_kg_m3 = rho;
    std::memcpy(m.c_voigt_upper_pa, u21, 21u * sizeof(double));
    m.crystal_rot_row_major[0] = 1.0;
    m.crystal_rot_row_major[4] = 1.0;
    m.crystal_rot_row_major[8] = 1.0;
    return m;
}

__global__ void k_v22_probe_set_rigid_rotation(
    PaddedGridDims d, double dx, double dy, double dz,
    double q00, double q01, double q02,
    double q10, double q11, double q12,
    double q20, double q21, double q22,
    double *ux_pad, double *uy_pad, double *uz_pad)
{
    const uint64_t tid = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    const uint64_t nfx = static_cast<uint64_t>(d.fx_nx) * d.ny * d.nz;
    const uint64_t nfy = static_cast<uint64_t>(d.nx) * d.fy_ny * d.nz;
    const uint64_t nfz = static_cast<uint64_t>(d.nx) * d.ny * d.fz_nz;
    if (tid < nfx) {
        const uint32_t ix = static_cast<uint32_t>(tid % d.fx_nx);
        const uint32_t rem = static_cast<uint32_t>(tid / d.fx_nx);
        const uint32_t iy = rem % d.ny;
        const uint32_t iz = rem / d.ny;
        const double px = static_cast<double>(ix) * dx;
        const double py = (static_cast<double>(iy) + 0.5) * dy;
        const double pz = (static_cast<double>(iz) + 0.5) * dz;
        ux_pad[d.idx_fx_xyz(ix, iy, iz)] = (q00 - 1.0) * px + q01 * py + q02 * pz;
    }
    if (tid < nfy) {
        const uint32_t ix = static_cast<uint32_t>(tid % d.nx);
        const uint32_t rem = static_cast<uint32_t>(tid / d.nx);
        const uint32_t iy = rem % d.fy_ny;
        const uint32_t iz = rem / d.fy_ny;
        const double px = (static_cast<double>(ix) + 0.5) * dx;
        const double py = static_cast<double>(iy) * dy;
        const double pz = (static_cast<double>(iz) + 0.5) * dz;
        uy_pad[d.idx_fy_xyz(ix, iy, iz)] = q10 * px + (q11 - 1.0) * py + q12 * pz;
    }
    if (tid < nfz) {
        const uint32_t ix = static_cast<uint32_t>(tid % d.nx);
        const uint32_t rem = static_cast<uint32_t>(tid / d.nx);
        const uint32_t iy = rem % d.ny;
        const uint32_t iz = rem / d.ny;
        const double px = (static_cast<double>(ix) + 0.5) * dx;
        const double py = (static_cast<double>(iy) + 0.5) * dy;
        const double pz = static_cast<double>(iz) * dz;
        uz_pad[d.idx_fz_xyz(ix, iy, iz)] = q20 * px + q21 * py + (q22 - 1.0) * pz;
    }
}

bool eval_so3_probe_one_gpu(
    const double axis[3], double theta_deg,
    uint32_t kinematics, uint32_t constitutive, const double u21[21],
    double &max_e_out, double &max_s_out, double &e_el_out, double &min_j_out,
    uint64_t &step_allocs_out, std::string &err_out)
{
    const uint32_t nx = 4u, ny = 4u, nz = 4u;
    const uint64_t nc = static_cast<uint64_t>(nx) * ny * nz;
    const double h = 1.0e-8;
    auto plan = make_v22_gpu_probe_plan(nx, ny, nz, h);
    std::vector<double> m0(3u * nc, 0.0);
    for (uint64_t c = 0; c < nc; ++c) m0[3u * c] = 1.0;
    plan.base.initial_magnetization_xyz = m0.data();
    plan.base.initial_magnetization_len = m0.size();
    fullmag_fdm_backend *handle = fullmag_fdm_backend_create_time_policy_v2(&plan);
    if (handle == nullptr) { err_out = "v22 GPU probe: backend create failed"; return false; }
    auto *ctx = reinterpret_cast<Context *>(handle);

    std::vector<uint8_t> dmask(nc, 1u), mid(nc, 1u);
    auto mat = make_v22_gpu_mat(5170.0, u21);
    fullmag_fdm_elastodynamics_desc_v1 desc{};
    desc.abi_version = FULLMAG_FDM_ELASTODYNAMICS_ABI_V1;
    desc.struct_size = sizeof(desc);
    desc.mode = FULLMAG_FDM_MECH_MODE_VERLET_SUBCYC;
    desc.layout = FULLMAG_FDM_MECH_LAYOUT_VIRIEUX_SPLIT_ANIS;
    desc.linear_solver = FULLMAG_FDM_LINEAR_SOLVER_AUTO;
    desc.mech_grid = {nx, ny, nz, h, h, h};
    desc.domain_mask = dmask.data();
    desc.material_id = mid.data();
    desc.cell_count = nc;
    desc.materials = &mat;
    desc.material_count = 1u;
    desc.cfl_safety = 0.85;
    if (fullmag_fdm_context_bind_elastodynamics_ext_v1(handle, &desc, nullptr) != FULLMAG_FDM_OK) {
        err_out = ctx->last_error; fullmag_fdm_backend_destroy(handle); return false;
    }
    if (kinematics == FULLMAG_FDM_KINEMATICS_GREEN_LAGRANGE) {
        fullmag_fdm_elastodynamics_v22_desc_v1 v22{};
        v22.abi_version = FULLMAG_FDM_ELASTODYNAMICS_V22_ABI_V1;
        v22.struct_size = sizeof(v22);
        v22.kinematics = kinematics;
        v22.newton_max_iterations = 25u;
        v22.load_steps = 1u;
        v22.material_count = 1u;
        v22.newton_rtol = 1.0e-11;
        v22.newton_atol = 1.0e-14;
        v22.mat_kinematics = &kinematics;
        v22.mat_constitutive_model = &constitutive;
        if (!elasto_set_v22_c(*ctx, v22)) {
            err_out = ctx->last_error; fullmag_fdm_backend_destroy(handle); return false;
        }
    }

    auto *ws = ctx->elasto_ws;
    double q[3][3];
    rodrigues_gpu_probe(axis, theta_deg * (kPi / 180.0), q);
    const uint64_t max_f = std::max({ws->n_fx, ws->n_fy, ws->n_fz});
    k_v22_probe_set_rigid_rotation<<<blocks_for(max_f), kThreads>>>(
        make_padded_dims(*ws), h, h, h,
        q[0][0], q[0][1], q[0][2], q[1][0], q[1][1], q[1][2], q[2][0], q[2][1], q[2][2],
        ws->u.x, ws->u.y, ws->u.z);
    cudaDeviceSynchronize();

    double e_el = 0.0, e_kin = 0.0, e_mel = 0.0, res = 0.0, max_u = 0.0, max_eps = 0.0;
    std::vector<double> eps(6u * nc, 0.0), sig(6u * nc, 0.0);
    const bool ok = elasto_get_scalars(*ctx, e_el, e_kin, e_mel, res, max_u, max_eps) &&
                    elasto_reconstruct_and_copy_field_f64(*ctx, kMechFieldEps, eps.data(), eps.size()) &&
                    elasto_reconstruct_and_copy_field_f64(*ctx, kMechFieldSigma, sig.data(), sig.size());
    if (!ok) { err_out = ctx->last_error; fullmag_fdm_backend_destroy(handle); return false; }

    max_e_out = 0.0; max_s_out = 0.0;
    for (double val : eps) max_e_out = std::max(max_e_out, std::fabs(val));
    for (double val : sig) max_s_out = std::max(max_s_out, std::fabs(val));
    e_el_out = e_el;
    min_j_out = (kinematics == FULLMAG_FDM_KINEMATICS_GREEN_LAGRANGE) ? ws->v22.min_deformation_jacobian : 1.0;
    fullmag_fdm_gpu_workspace_telemetry_v1 ws_tel{};
    ws_tel.abi_version = FULLMAG_FDM_GPU_WORKSPACE_TELEMETRY_ABI_V1;
    ws_tel.struct_size = sizeof(ws_tel);
    fullmag_fdm_backend_get_gpu_workspace_telemetry_v1(handle, &ws_tel);
    step_allocs_out += ws_tel.step_device_allocation_count;
    fullmag_fdm_backend_destroy(handle);
    return true;
}

} // namespace

bool elasto_v22_run_gpu_probe(
    const char *case_name,
    std::string &out_json,
    std::string &err_out)
{
    const std::string cname(case_name);
    std::ostringstream oss;
    oss << std::setprecision(16);

    if (cname == "v22_so3_rotation") {
        double c_cubic[21], c_iso[21];
        fill_cubic_u21_gpu(269.0e9, 107.7e9, 76.4e9, c_cubic);
        fill_iso_u21_gpu(200.0e9, 0.3, c_iso);
        const double z_axis[3] = {0.0, 0.0, 1.0};
        const double ob_axis[3] = {1.0, 2.0, 3.0};
        const double angles[3] = {30.0, 60.0, 90.0};

        double max_gl_e = 0.0, max_pk2_s = 0.0, max_psi = 0.0, min_j_all = 1.0e30;
        double max_ss_s = 0.0, max_ss_e = 0.0;
        uint64_t step_allocs = 0u;
        std::ostringstream per_ang;
        per_ang << std::setprecision(16);
        for (int i = 0; i < 3; ++i) {
            double ge = 0.0, gs = 0.0, gpsi = 0.0, gj = 1.0;
            double se = 0.0, ss = 0.0, spsi = 0.0, sj = 1.0;
            if (!eval_so3_probe_one_gpu(z_axis, angles[i], FULLMAG_FDM_KINEMATICS_GREEN_LAGRANGE,
                                        FULLMAG_FDM_CONSTITUTIVE_SVK, c_cubic, ge, gs, gpsi, gj, step_allocs, err_out) ||
                !eval_so3_probe_one_gpu(z_axis, angles[i], FULLMAG_FDM_KINEMATICS_SMALL_STRAIN,
                                        FULLMAG_FDM_CONSTITUTIVE_SVK, c_cubic, se, ss, spsi, sj, step_allocs, err_out)) {
                return false;
            }
            max_gl_e = std::max(max_gl_e, ge);
            max_pk2_s = std::max(max_pk2_s, gs);
            max_psi = std::max(max_psi, gpsi);
            min_j_all = std::min(min_j_all, gj);
            max_ss_s = std::max(max_ss_s, ss);
            max_ss_e = std::max(max_ss_e, spsi);
            if (i > 0) per_ang << ",";
            per_ang << "{\"theta_deg\":" << angles[i]
                    << ",\"max_abs_gl_strain\":" << ge
                    << ",\"max_abs_pk2_stress_pa\":" << gs
                    << ",\"strain_energy_j\":" << gpsi
                    << ",\"min_jacobian\":" << gj
                    << ",\"small_strain_max_stress_pa\":" << ss
                    << ",\"small_strain_energy_j\":" << spsi << "}";
        }
        double ob_e = 0.0, ob_s = 0.0, ob_psi = 0.0, ob_j = 1.0;
        double nh_e = 0.0, nh_s = 0.0, nh_psi = 0.0, nh_j = 1.0;
        if (!eval_so3_probe_one_gpu(ob_axis, 60.0, FULLMAG_FDM_KINEMATICS_GREEN_LAGRANGE,
                                    FULLMAG_FDM_CONSTITUTIVE_SVK, c_cubic, ob_e, ob_s, ob_psi, ob_j, step_allocs, err_out) ||
            !eval_so3_probe_one_gpu(ob_axis, 90.0, FULLMAG_FDM_KINEMATICS_GREEN_LAGRANGE,
                                    FULLMAG_FDM_CONSTITUTIVE_NEO_HOOKEAN, c_iso, nh_e, nh_s, nh_psi, nh_j, step_allocs, err_out)) {
            return false;
        }
        min_j_all = std::min({min_j_all, ob_j, nh_j});
        const bool ok = (max_gl_e < 1.0e-12) && (max_psi < 1.0e-22) && (ob_e < 1.0e-12)
                     && (nh_e < 1.0e-12) && (max_ss_s > 1.0e9)
                     && (std::fabs(min_j_all - 1.0) < 1.0e-12) && (step_allocs == 0u);
        oss << "{\"gpu_measured\":true"
            << ",\"max_abs_gl_strain\":" << max_gl_e
            << ",\"max_abs_pk2_stress_pa\":" << max_pk2_s
            << ",\"strain_energy_j\":" << max_psi
            << ",\"small_strain_max_stress_pa\":" << max_ss_s
            << ",\"small_strain_energy_j\":" << max_ss_e
            << ",\"min_jacobian\":" << min_j_all
            << ",\"oblique_max_abs_gl_strain\":" << ob_e
            << ",\"oblique_strain_energy_j\":" << ob_psi
            << ",\"neohookean_max_abs_gl_strain\":" << nh_e
            << ",\"neohookean_strain_energy_j\":" << nh_psi
            << ",\"step_device_allocation_count\":" << step_allocs
            << ",\"angles_deg\":[30.0,60.0,90.0],\"per_angle\":[" << per_ang.str() << "]"
            << ",\"ok\":" << (ok ? "true" : "false") << "}";
        out_json = oss.str();
        return true;
    }

    if (cname == "v22_uniaxial_telemetry") {
        const double e_young = 200.0e9, nu = 0.3, h = 1.0e-8;
        const uint32_t nz = 4u;
        const double lz = static_cast<double>(nz) * h;
        const double lam_stretch = 1.2;
        double c_iso[21];
        fill_iso_u21_gpu(e_young, nu, c_iso);
        uint64_t step_allocs = 0u;

        auto run_uni = [&](uint32_t con, double p_zz,
                           double &szz, double &ezz, double &exx,
                           fullmag_fdm_elastodynamics_v22_telemetry_v1 &tel) -> bool {
            const uint64_t nc = 2u * 2u * nz;
            auto plan = make_v22_gpu_probe_plan(2u, 2u, nz, h);
            std::vector<double> m0(3u * nc, 0.0);
            for (uint64_t c = 0; c < nc; ++c) m0[3u * c] = 1.0;
            plan.base.initial_magnetization_xyz = m0.data();
            plan.base.initial_magnetization_len = m0.size();
            fullmag_fdm_backend *handle = fullmag_fdm_backend_create_time_policy_v2(&plan);
            if (handle == nullptr) { err_out = "v22 GPU uniaxial: backend create failed"; return false; }
            auto *ctx = reinterpret_cast<Context *>(handle);
            std::vector<uint8_t> dmask(nc, 1u), mid(nc, 1u);
            auto mat = make_v22_gpu_mat(7800.0, c_iso);
            fullmag_fdm_mech_bc_desc_v1 bcs[2]{};
            bcs[0].face_id = 4u; bcs[0].kind = FULLMAG_FDM_MECH_BC_ROLLER_SYM;
            bcs[1].face_id = 5u; bcs[1].kind = FULLMAG_FDM_MECH_BC_TRACTION_DRIVE;
            bcs[1].prescribed_value[2] = p_zz;

            fullmag_fdm_elastodynamics_desc_v1 desc{};
            desc.abi_version = FULLMAG_FDM_ELASTODYNAMICS_ABI_V1;
            desc.struct_size = sizeof(desc);
            desc.mode = FULLMAG_FDM_MECH_MODE_QUASISTATIC;
            desc.layout = FULLMAG_FDM_MECH_LAYOUT_VIRIEUX_SPLIT_ANIS;
            desc.linear_solver = FULLMAG_FDM_LINEAR_SOLVER_AUTO;
            desc.mech_grid = {2u, 2u, nz, h, h, h};
            desc.domain_mask = dmask.data();
            desc.material_id = mid.data();
            desc.cell_count = nc;
            desc.materials = &mat;
            desc.material_count = 1u;
            desc.boundary_conditions = bcs;
            desc.boundary_condition_count = 2u;
            desc.linear_tol = 1.0e-12;
            desc.linear_max_iter = 2000u;
            desc.cfl_safety = 0.85;
            if (fullmag_fdm_context_bind_elastodynamics_ext_v1(handle, &desc, nullptr) != FULLMAG_FDM_OK) {
                err_out = ctx->last_error; fullmag_fdm_backend_destroy(handle); return false;
            }
            const uint32_t kin = FULLMAG_FDM_KINEMATICS_GREEN_LAGRANGE;
            fullmag_fdm_elastodynamics_v22_desc_v1 v22{};
            v22.abi_version = FULLMAG_FDM_ELASTODYNAMICS_V22_ABI_V1;
            v22.struct_size = sizeof(v22);
            v22.kinematics = kin;
            v22.newton_max_iterations = 25u;
            v22.load_steps = 2u;
            v22.material_count = 1u;
            v22.newton_rtol = 1.0e-11;
            v22.newton_atol = 1.0e-14;
            v22.mat_kinematics = &kin;
            v22.mat_constitutive_model = &con;
            if (!elasto_set_v22_c(*ctx, v22)) {
                err_out = ctx->last_error; fullmag_fdm_backend_destroy(handle); return false;
            }
            if (!elasto_solve_quasistatic(*ctx, 0.0, false, nullptr)) {
                err_out = ctx->last_error; fullmag_fdm_backend_destroy(handle); return false;
            }
            tel.abi_version = FULLMAG_FDM_ELASTODYNAMICS_V22_ABI_V1;
            tel.struct_size = sizeof(tel);
            elasto_get_v22_telemetry_c(*ctx, tel);
            std::vector<double> eps(6u * nc, 0.0), sig(6u * nc, 0.0);
            const bool ok = elasto_reconstruct_and_copy_field_f64(*ctx, kMechFieldEps, eps.data(), eps.size()) &&
                            elasto_reconstruct_and_copy_field_f64(*ctx, kMechFieldSigma, sig.data(), sig.size());
            fullmag_fdm_gpu_workspace_telemetry_v1 ws_tel{};
            ws_tel.abi_version = FULLMAG_FDM_GPU_WORKSPACE_TELEMETRY_ABI_V1;
            ws_tel.struct_size = sizeof(ws_tel);
            fullmag_fdm_backend_get_gpu_workspace_telemetry_v1(handle, &ws_tel);
            step_allocs += ws_tel.step_device_allocation_count;
            fullmag_fdm_backend_destroy(handle);
            if (!ok) { err_out = "v22 GPU uniaxial: field copy failed"; return false; }
            szz = sig[2]; ezz = eps[2]; exx = eps[0];
            return true;
        };

        const double ezz_ref = 0.5 * (lam_stretch * lam_stretch - 1.0);
        const double svk_szz_ref = e_young * ezz_ref;
        const double svk_pzz_ref = lam_stretch * svk_szz_ref;
        const double svk_exx_ref = -nu * ezz_ref;
        double svk_szz = 0.0, svk_ezz = 0.0, svk_exx = 0.0;
        fullmag_fdm_elastodynamics_v22_telemetry_v1 svk_tel{};
        if (!run_uni(FULLMAG_FDM_CONSTITUTIVE_SVK, svk_pzz_ref, svk_szz, svk_ezz, svk_exx, svk_tel)) return false;
        const double svk_rel_err = std::max({
            std::fabs(svk_szz - svk_szz_ref) / svk_szz_ref,
            std::fabs(svk_ezz - ezz_ref) / ezz_ref,
            std::fabs(svk_exx - svk_exx_ref) / std::fabs(svk_exx_ref)
        });

        const double mu = e_young / (2.0 * (1.0 + nu));
        const double lam_l = e_young * nu / ((1.0 + nu) * (1.0 - 2.0 * nu));
        double lt2 = 1.0;
        for (int k = 0; k < 40; ++k) {
            const double j = lam_stretch * lt2;
            lt2 -= (mu * (lt2 - 1.0) + lam_l * std::log(j)) / (mu + lam_l / lt2);
        }
        const double nh_szz_ref = mu * (1.0 - 1.0 / (lam_stretch * lam_stretch))
                                + lam_l * std::log(lam_stretch * lt2) / (lam_stretch * lam_stretch);
        const double nh_pzz_ref = lam_stretch * nh_szz_ref;
        const double nh_exx_ref = 0.5 * (lt2 - 1.0);
        double nh_szz = 0.0, nh_ezz = 0.0, nh_exx = 0.0;
        fullmag_fdm_elastodynamics_v22_telemetry_v1 nh_tel{};
        if (!run_uni(FULLMAG_FDM_CONSTITUTIVE_NEO_HOOKEAN, nh_pzz_ref, nh_szz, nh_ezz, nh_exx, nh_tel)) return false;
        const double nh_rel_err = std::max({
            std::fabs(nh_szz - nh_szz_ref) / nh_szz_ref,
            std::fabs(nh_ezz - ezz_ref) / ezz_ref,
            std::fabs(nh_exx - nh_exx_ref) / std::fabs(nh_exx_ref)
        });

        /* Fail-closed J <= 0 inversion test */
        bool inverted_rejected = false;
        {
            const uint64_t nc = 2u * 2u * nz;
            auto plan = make_v22_gpu_probe_plan(2u, 2u, nz, h);
            std::vector<double> m0(3u * nc, 0.0);
            for (uint64_t c = 0; c < nc; ++c) m0[3u * c] = 1.0;
            plan.base.initial_magnetization_xyz = m0.data();
            plan.base.initial_magnetization_len = m0.size();
            fullmag_fdm_backend *handle = fullmag_fdm_backend_create_time_policy_v2(&plan);
            if (handle != nullptr) {
                auto *ctx = reinterpret_cast<Context *>(handle);
                std::vector<uint8_t> dmask(nc, 1u), mid(nc, 1u);
                auto mat = make_v22_gpu_mat(7800.0, c_iso);
                fullmag_fdm_mech_bc_desc_v1 bcs[2]{};
                bcs[0].face_id = 4u; bcs[0].kind = FULLMAG_FDM_MECH_BC_CLAMPED;
                bcs[1].face_id = 5u; bcs[1].kind = FULLMAG_FDM_MECH_BC_CLAMPED;
                const uint32_t bc_kinds[2] = {FULLMAG_FDM_MECH_BC_CLAMPED, FULLMAG_FDM_MECH_BC_PRESCRIBED_DISP};
                const double bc_vecs[6] = {0.0, 0.0, 0.0, 0.0, 0.0, -1.1 * lz};
                fullmag_fdm_elastodynamics_desc_v1 desc{};
                desc.abi_version = FULLMAG_FDM_ELASTODYNAMICS_ABI_V1;
                desc.struct_size = sizeof(desc);
                desc.mode = FULLMAG_FDM_MECH_MODE_QUASISTATIC;
                desc.layout = FULLMAG_FDM_MECH_LAYOUT_VIRIEUX_SPLIT_ANIS;
                desc.linear_solver = FULLMAG_FDM_LINEAR_SOLVER_AUTO;
                desc.mech_grid = {2u, 2u, nz, h, h, h};
                desc.domain_mask = dmask.data();
                desc.material_id = mid.data();
                desc.cell_count = nc;
                desc.materials = &mat;
                desc.material_count = 1u;
                desc.boundary_conditions = bcs;
                desc.boundary_condition_count = 2u;
                desc.cfl_safety = 0.85;
                fullmag_fdm_elastodynamics_ext_desc_v1 ext{};
                ext.abi_version = FULLMAG_FDM_ELASTODYNAMICS_ABI_V1;
                ext.struct_size = sizeof(ext);
                ext.bc_kind_override = bc_kinds;
                ext.bc_vec_values = bc_vecs;
                if (fullmag_fdm_context_bind_elastodynamics_ext_v1(handle, &desc, &ext) == FULLMAG_FDM_OK) {
                    const uint32_t kin = FULLMAG_FDM_KINEMATICS_GREEN_LAGRANGE;
                    const uint32_t con = FULLMAG_FDM_CONSTITUTIVE_NEO_HOOKEAN;
                    fullmag_fdm_elastodynamics_v22_desc_v1 v22{};
                    v22.abi_version = FULLMAG_FDM_ELASTODYNAMICS_V22_ABI_V1;
                    v22.struct_size = sizeof(v22);
                    v22.kinematics = kin;
                    v22.newton_max_iterations = 25u;
                    v22.load_steps = 1u;
                    v22.material_count = 1u;
                    v22.newton_rtol = 1.0e-11;
                    v22.newton_atol = 1.0e-14;
                    v22.mat_kinematics = &kin;
                    v22.mat_constitutive_model = &con;
                    if (elasto_set_v22_c(*ctx, v22)) {
                        inverted_rejected = !elasto_solve_quasistatic(*ctx, 0.0, false, nullptr);
                    } else {
                        inverted_rejected = true;
                    }
                }
                fullmag_fdm_backend_destroy(handle);
            }
        }

        /* Schoenberg axial bilayer on GPU */
        const double k_n = 1.0e16, k_t = 5.0e15, sigma0 = 1.0e8;
        double jump_err = 1.0, eif_err = 1.0;
        fullmag_fdm_elastodynamics_v22_telemetry_v1 sp_tel{};
        {
            auto plan = make_v22_gpu_probe_plan(2u, 2u, 4u, h);
            std::vector<double> m0(3u * 16u, 0.0);
            for (uint64_t c = 0; c < 16u; ++c) m0[3u * c] = 1.0;
            plan.base.initial_magnetization_xyz = m0.data();
            plan.base.initial_magnetization_len = m0.size();
            fullmag_fdm_backend *handle = fullmag_fdm_backend_create_time_policy_v2(&plan);
            if (handle == nullptr) { err_out = "v22 GPU Schoenberg: backend create failed"; return false; }
            auto *ctx = reinterpret_cast<Context *>(handle);
            std::vector<uint8_t> sp_dom(16u, 1u), sp_mid(16u, 1u);
            for (size_t i = 8; i < 16; ++i) sp_mid[i] = 2u;
            fullmag_fdm_elastic_material_v1 sp_mats[2] = {
                make_v22_gpu_mat(7800.0, c_iso),
                make_v22_gpu_mat(7800.0, c_iso),
            };
            fullmag_fdm_mech_bc_desc_v1 sp_bcs[6]{};
            for (uint32_t f = 0; f < 4; ++f) { sp_bcs[f].face_id = f; sp_bcs[f].kind = FULLMAG_FDM_MECH_BC_PERIODIC; }
            sp_bcs[4].face_id = 4u; sp_bcs[4].kind = FULLMAG_FDM_MECH_BC_CLAMPED;
            sp_bcs[5].face_id = 5u; sp_bcs[5].kind = FULLMAG_FDM_MECH_BC_TRACTION_DRIVE;
            sp_bcs[5].prescribed_value[2] = sigma0;
            fullmag_fdm_elastodynamics_desc_v1 sp_desc{};
            sp_desc.abi_version = FULLMAG_FDM_ELASTODYNAMICS_ABI_V1;
            sp_desc.struct_size = sizeof(sp_desc);
            sp_desc.mode = FULLMAG_FDM_MECH_MODE_QUASISTATIC;
            sp_desc.layout = FULLMAG_FDM_MECH_LAYOUT_VIRIEUX_SPLIT_ANIS;
            sp_desc.linear_solver = FULLMAG_FDM_LINEAR_SOLVER_AUTO;
            sp_desc.mech_grid = {2u, 2u, 4u, h, h, h};
            sp_desc.domain_mask = sp_dom.data();
            sp_desc.material_id = sp_mid.data();
            sp_desc.cell_count = 16u;
            sp_desc.materials = sp_mats;
            sp_desc.material_count = 2u;
            sp_desc.boundary_conditions = sp_bcs;
            sp_desc.boundary_condition_count = 6u;
            sp_desc.cfl_safety = 0.85;
            if (fullmag_fdm_context_bind_elastodynamics_ext_v1(handle, &sp_desc, nullptr) != FULLMAG_FDM_OK) {
                err_out = ctx->last_error; fullmag_fdm_backend_destroy(handle); return false;
            }
            fullmag_fdm_schoenberg_interface_v1 iface{};
            iface.material_id_a = 1u; iface.material_id_b = 2u; iface.axis = 2u;
            iface.normal_lab[2] = 1.0; iface.tangent1_lab[0] = 1.0; iface.tangent2_lab[1] = 1.0;
            iface.k_principal_pa_per_m[0] = k_n; iface.k_principal_pa_per_m[1] = k_t; iface.k_principal_pa_per_m[2] = k_t;
            iface.k_lab_upper6_pa_per_m[0] = k_t; iface.k_lab_upper6_pa_per_m[3] = k_t; iface.k_lab_upper6_pa_per_m[5] = k_n;
            const uint32_t sp_kin[2] = {FULLMAG_FDM_KINEMATICS_SMALL_STRAIN, FULLMAG_FDM_KINEMATICS_SMALL_STRAIN};
            const uint32_t sp_con[2] = {FULLMAG_FDM_CONSTITUTIVE_SVK, FULLMAG_FDM_CONSTITUTIVE_SVK};
            fullmag_fdm_elastodynamics_v22_desc_v1 sp_v22{};
            sp_v22.abi_version = FULLMAG_FDM_ELASTODYNAMICS_V22_ABI_V1;
            sp_v22.struct_size = sizeof(sp_v22);
            sp_v22.kinematics = FULLMAG_FDM_KINEMATICS_SMALL_STRAIN;
            sp_v22.newton_max_iterations = 25u;
            sp_v22.load_steps = 1u;
            sp_v22.material_count = 2u;
            sp_v22.newton_rtol = 1.0e-12;
            sp_v22.newton_atol = 1.0e-15;
            sp_v22.mat_kinematics = sp_kin;
            sp_v22.mat_constitutive_model = sp_con;
            sp_v22.interfaces = &iface;
            sp_v22.interface_count = 1u;
            if (!elasto_set_v22_c(*ctx, sp_v22) || !elasto_solve_quasistatic(*ctx, 0.0, false, nullptr)) {
                err_out = ctx->last_error; fullmag_fdm_backend_destroy(handle); return false;
            }
            sp_tel.abi_version = FULLMAG_FDM_ELASTODYNAMICS_V22_ABI_V1;
            sp_tel.struct_size = sizeof(sp_tel);
            elasto_get_v22_telemetry_c(*ctx, sp_tel);
            auto *sp_ws = ctx->elasto_ws;
            const auto &sf0 = sp_ws->v22.h_split_faces[0];
            double u_p = 0.0, u_m = 0.0;
            const uint64_t pad_idx = make_padded_dims(*sp_ws).compact_fz_to_padded(static_cast<int32_t>(sf0.face_idx));
            ws_d2h(*ctx, &u_p, sp_ws->v22.d_u_split_plus, 1u, "v22.probe.usp");
            ws_d2h(*ctx, &u_m, sp_ws->u.z + pad_idx, 1u, "v22.probe.um");
            const double area = 4.0 * h * h;
            const double e_if_ref = 0.5 * area * sigma0 * sigma0 / k_n;
            const double jump_ref = sigma0 / k_n;
            jump_err = std::fabs((u_p - u_m) - jump_ref) / jump_ref;
            eif_err = std::fabs(sp_tel.interface_energy_j - e_if_ref) / e_if_ref;
            fullmag_fdm_gpu_workspace_telemetry_v1 ws_tel{};
            ws_tel.abi_version = FULLMAG_FDM_GPU_WORKSPACE_TELEMETRY_ABI_V1;
            ws_tel.struct_size = sizeof(ws_tel);
            fullmag_fdm_backend_get_gpu_workspace_telemetry_v1(handle, &ws_tel);
            step_allocs += ws_tel.step_device_allocation_count;
            fullmag_fdm_backend_destroy(handle);
        }

        const uint32_t last_nit = std::max(svk_tel.last_newton_iterations, nh_tel.last_newton_iterations);
        const double last_rres = std::max(svk_tel.last_newton_rel_residual, nh_tel.last_newton_rel_residual);
        const bool ok = (svk_rel_err < 1.0e-10) && (nh_rel_err < 1.0e-10)
                     && (svk_tel.last_newton_iterations <= 6u) && (nh_tel.last_newton_iterations <= 6u)
                     && inverted_rejected && (jump_err < 1.0e-10) && (eif_err < 1.0e-10)
                     && (step_allocs == 0u);
        oss << "{\"gpu_measured\":true"
            << ",\"last_newton_iterations\":" << last_nit
            << ",\"last_newton_rel_residual\":" << last_rres
            << ",\"svk_szz_pa\":" << svk_szz
            << ",\"svk_ezz\":" << svk_ezz
            << ",\"svk_rel_err\":" << svk_rel_err
            << ",\"svk_newton_iterations\":" << svk_tel.last_newton_iterations
            << ",\"svk_rel_residual\":" << svk_tel.last_newton_rel_residual
            << ",\"svk_min_jacobian\":" << svk_tel.min_deformation_jacobian
            << ",\"svk_max_gl_strain\":" << svk_tel.max_green_lagrange_strain
            << ",\"neohookean_szz_pa\":" << nh_szz
            << ",\"neohookean_rel_err\":" << nh_rel_err
            << ",\"neohookean_newton_iterations\":" << nh_tel.last_newton_iterations
            << ",\"neohookean_rel_residual\":" << nh_tel.last_newton_rel_residual
            << ",\"neohookean_min_jacobian\":" << nh_tel.min_deformation_jacobian
            << ",\"inverted_rejected\":" << (inverted_rejected ? "true" : "false")
            << ",\"schoenberg_interface_count\":" << sp_tel.schoenberg_interface_count
            << ",\"schoenberg_interface_energy_j\":" << sp_tel.interface_energy_j
            << ",\"schoenberg_jump_rel_err\":" << jump_err
            << ",\"schoenberg_e_if_rel_err\":" << eif_err
            << ",\"step_device_allocation_count\":" << step_allocs
            << ",\"ok\":" << (ok ? "true" : "false") << "}";
        out_json = oss.str();
        return true;
    }

    err_out = "unknown GPU v22 probe case: " + cname;
    return false;
}

} // namespace elastodynamics
} // namespace fdm
} // namespace fullmag
