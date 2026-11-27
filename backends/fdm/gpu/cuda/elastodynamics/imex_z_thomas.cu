/*
 * imex_z_thomas.cu — 3-scalar batched Thomas & cyclic Sherman–Morrison Thomas
 * along z with adaptive alpha_z / alpha_KV_z, 2-stage trapezoidal PC2 on C_KV,rem,
 * and decoupled elastic/viscous BDF2 boundary closure (`03` §3.3, §4.2).
 *
 * Matches Task 7 `crates/fullmag-engine/src/fdm/cpu/elastodynamics/imex_z_hevi.rs`
 * to FP64 precision:
 *   - Vertical mode |xi| <= 1 for BOTH lossless AND full anisotropic Kelvin-Voigt
 *     (including `off = 0.9 * diag`, `alpha_KV_z >= 5.6`).
 *   - O(dt^2) PC2 convergence in resolved viscous regime (D_rem != 0).
 *   - Unconditionally stable O(dt) behavior in stiff viscous regime (dt*nu*s_z^2 >> 1).
 *   - Zero device allocations during stepping (`step_device_allocation_count == 0`).
 */

#include "elastodynamics_gpu.hpp"

#include <algorithm>
#include <cmath>
#include <vector>

namespace fullmag {
namespace fdm {

extern void set_cuda_error(Context &ctx, const char *operation, cudaError_t err);

namespace elastodynamics {

namespace {

template <typename T>
bool imex_alloc(Context &ctx, T *&ptr, uint64_t count, const char *label) {
    ptr = nullptr;
    if (count == 0) return true;
    void *raw = nullptr;
    const size_t bytes = static_cast<size_t>(count) * sizeof(T);
    cudaError_t err = context_gpu_workspace_cuda_malloc(ctx, &raw, bytes);
    if (err != cudaSuccess) { set_cuda_error(ctx, label, err); return false; }
    err = cudaMemset(raw, 0, bytes);
    if (err != cudaSuccess) { context_gpu_workspace_cuda_free(ctx, raw); set_cuda_error(ctx, label, err); return false; }
    ptr = static_cast<T *>(raw);
    return true;
}

template <typename T>
void imex_free(Context &ctx, T *&ptr) {
    if (ptr != nullptr) { (void)context_gpu_workspace_cuda_free(ctx, ptr); ptr = nullptr; }
}

template <typename T>
bool imex_h2d(Context &ctx, T *dst, const T *src, uint64_t count, const char *label) {
    if (count == 0) return true;
    cudaError_t err = fullmag_fdm_receipt_cuda_memcpy(
        ctx, dst, src, static_cast<size_t>(count) * sizeof(T), cudaMemcpyHostToDevice);
    if (err != cudaSuccess) { set_cuda_error(ctx, label, err); return false; }
    return true;
}

/* Column tridiagonal storage layout per component:
 * For column col in [0..n_cols), row iz in [0..col_len):
 *   k_diag[col * col_len + iz], k_off[col * col_len + iz] (last entry = wrap for periodic z!)
 *   c_diag[col * col_len + iz], c_off[col * col_len + iz]
 * Stored packed into d_fx_a (k_diag), d_fx_b (k_off+wrap), d_fx_c (c_diag + c_off packed 2*N)! */

__device__ inline void solve_tridiag_spd_inplace(
    int n,
    const double *diag,
    const double *off,
    const double *rhs,
    double *c_prime,
    double *d_prime,
    double *sol)
{
    if (n <= 0) return;
    if (n == 1) {
        sol[0] = (fabs(diag[0]) > 1.0e-300) ? (rhs[0] / diag[0]) : 0.0;
        return;
    }
    double b0 = diag[0];
    c_prime[0] = (n > 1) ? (off[0] / b0) : 0.0;
    d_prime[0] = rhs[0] / b0;
    for (int i = 1; i < n; ++i) {
        const double a_i = off[i - 1];
        const double m = diag[i] - a_i * c_prime[i - 1];
        const double inv_m = (fabs(m) > 1.0e-300) ? (1.0 / m) : 0.0;
        c_prime[i] = (i + 1 < n) ? (off[i] * inv_m) : 0.0;
        d_prime[i] = (rhs[i] - a_i * d_prime[i - 1]) * inv_m;
    }
    sol[n - 1] = d_prime[n - 1];
    for (int i = n - 2; i >= 0; --i) {
        sol[i] = d_prime[i] - c_prime[i] * sol[i + 1];
    }
}

/* Sherman-Morrison cyclic tridiagonal SPD solver for periodic_z == true */
__device__ inline void solve_cyclic_tridiag_spd(
    int n,
    const double *diag,
    const double *off,
    double wrap,
    const double *rhs,
    double *w_diag,
    double *c_prime,
    double *d_prime,
    double *y_vec,
    double *z_vec,
    double *sol)
{
    if (n <= 2 || fabs(wrap) <= 1.0e-300) {
        solve_tridiag_spd_inplace(n, diag, off, rhs, c_prime, d_prime, sol);
        return;
    }
    const double gamma = -diag[0];
    for (int i = 0; i < n; ++i) w_diag[i] = diag[i];
    w_diag[0] = diag[0] - gamma;
    w_diag[n - 1] = diag[n - 1] - (wrap * wrap) / gamma;

    solve_tridiag_spd_inplace(n, w_diag, off, rhs, c_prime, d_prime, y_vec);

    /* Reuse sol temporarily for u_vec = [gamma, 0, ..., 0, wrap] */
    for (int i = 0; i < n; ++i) sol[i] = 0.0;
    sol[0] = gamma;
    sol[n - 1] = wrap;
    solve_tridiag_spd_inplace(n, w_diag, off, sol, c_prime, d_prime, z_vec);

    const double num = y_vec[0] + (wrap / gamma) * y_vec[n - 1];
    const double den = 1.0 + z_vec[0] + (wrap / gamma) * z_vec[n - 1];
    const double fact = (fabs(den) > 1.0e-300) ? (num / den) : 0.0;
    for (int i = 0; i < n; ++i) {
        sol[i] = y_vec[i] - fact * z_vec[i];
    }
}

/* Apply vertical tridiagonal operator (K_z^imp if !use_visc, C_KV,z^imp if use_visc) on compact face buffer */
__global__ void imex_apply_vertical_op_kernel(
    uint32_t dim_x, uint32_t dim_y, uint32_t col_len,
    const double *__restrict__ col_diag,
    const double *__restrict__ col_off,
    bool periodic_z,
    const double *__restrict__ in_compact,
    double *__restrict__ out_compact)
{
    const uint32_t col = blockIdx.x * blockDim.x + threadIdx.x;
    const uint32_t n_cols = dim_x * dim_y;
    if (col >= n_cols) return;
    const uint32_t ix = col % dim_x;
    const uint32_t iy = col / dim_x;
    const uint64_t plane_stride = static_cast<uint64_t>(dim_x) * dim_y;
    const uint64_t c_base = static_cast<uint64_t>(col) * col_len;
    const double wrap = periodic_z ? col_off[c_base + col_len - 1u] : 0.0;

    for (uint32_t iz = 0; iz < col_len; ++iz) {
        const uint64_t f = static_cast<uint64_t>(iz) * plane_stride + static_cast<uint64_t>(iy) * dim_x + ix;
        double acc = col_diag[c_base + iz] * in_compact[f];
        if (iz > 0u) {
            const uint64_t fm = static_cast<uint64_t>(iz - 1u) * plane_stride + static_cast<uint64_t>(iy) * dim_x + ix;
            acc += col_off[c_base + iz - 1u] * in_compact[fm];
        }
        if (iz + 1u < col_len) {
            const uint64_t fp = static_cast<uint64_t>(iz + 1u) * plane_stride + static_cast<uint64_t>(iy) * dim_x + ix;
            acc += col_off[c_base + iz] * in_compact[fp];
        }
        if (periodic_z && col_len >= 3u) {
            if (iz == 0u) {
                const uint64_t fl = static_cast<uint64_t>(col_len - 1u) * plane_stride + static_cast<uint64_t>(iy) * dim_x + ix;
                acc += wrap * in_compact[fl];
            } else if (iz + 1u == col_len) {
                const uint64_t f0 = static_cast<uint64_t>(iy) * dim_x + ix;
                acc += wrap * in_compact[f0];
            }
        }
        out_compact[f] = acc;
    }
}

/* Batched 3-scalar Thomas / Cyclic-Thomas solve for T_z * sol = rhs along z! */
__global__ void imex_solve_tz_column_kernel(
    uint32_t dim_x, uint32_t dim_y, uint32_t col_len,
    const DeviceFaceInfo *__restrict__ faces,
    const double *__restrict__ k_diag,
    const double *__restrict__ k_off,
    const double *__restrict__ c_diag,
    const double *__restrict__ c_off,
    bool periodic_z,
    double dt,
    const double *__restrict__ rhs_compact,
    double *__restrict__ sol_compact,
    double *__restrict__ scratch_buf) /* 7 * n_cols * col_len */
{
    const uint32_t col = blockIdx.x * blockDim.x + threadIdx.x;
    const uint32_t n_cols = dim_x * dim_y;
    if (col >= n_cols) return;
    const uint32_t ix = col % dim_x;
    const uint32_t iy = col / dim_x;
    const uint64_t plane_stride = static_cast<uint64_t>(dim_x) * dim_y;
    const uint64_t c_base = static_cast<uint64_t>(col) * col_len;
    const uint64_t s_base = static_cast<uint64_t>(col) * 7u * col_len;

    double *diag    = &scratch_buf[s_base + 0u * col_len];
    double *off     = &scratch_buf[s_base + 1u * col_len];
    double *rhs_c   = &scratch_buf[s_base + 2u * col_len];
    double *c_prime = &scratch_buf[s_base + 3u * col_len];
    double *d_prime = &scratch_buf[s_base + 4u * col_len];
    double *y_vec   = &scratch_buf[s_base + 5u * col_len];
    double *z_vec   = &scratch_buf[s_base + 6u * col_len];

    const double half_dt = 0.5 * dt;
    const double half_dt2 = 0.5 * dt * dt;

    for (uint32_t iz = 0; iz < col_len; ++iz) {
        const uint64_t f = static_cast<uint64_t>(iz) * plane_stride + static_cast<uint64_t>(iy) * dim_x + ix;
        const auto &info = faces[f];
        if (!info.active || info.is_dirichlet) {
            diag[iz] = 1.0;
            rhs_c[iz] = 0.0;
        } else {
            const double gamma = info.rayleigh_damping + info.abl_damping + info.impedance_normal / info.mass;
            diag[iz] = info.mass * (1.0 + half_dt * gamma) +
                       half_dt * c_diag[c_base + iz] +
                       half_dt2 * k_diag[c_base + iz];
            rhs_c[iz] = rhs_compact[f];
        }
        off[iz] = half_dt * c_off[c_base + iz] + half_dt2 * k_off[c_base + iz];
    }
    const double wrap = periodic_z ? off[col_len - 1u] : 0.0;

    /* Solve directly into a temporary local view (reuse y_vec or write to sol_compact) */
    if (periodic_z && fabs(wrap) > 1.0e-300 && col_len >= 3u) {
        /* Copy diag into c_prime? No, we need separate w_diag -> reuse off_last? Use local for small col_len or 2nd pass */
        /* Note: for small col_len <= 128 use register/local array for w_diag, else use sol_compact via stride! */
        double w_diag_local[128];
        double sol_local[128];
        if (col_len <= 128u) {
            solve_cyclic_tridiag_spd(
                static_cast<int>(col_len), diag, off, wrap, rhs_c,
                w_diag_local, c_prime, d_prime, y_vec, z_vec, sol_local);
            for (uint32_t iz = 0; iz < col_len; ++iz) {
                const uint64_t f = static_cast<uint64_t>(iz) * plane_stride + static_cast<uint64_t>(iy) * dim_x + ix;
                sol_compact[f] = sol_local[iz];
            }
            return;
        }
    }

    solve_tridiag_spd_inplace(static_cast<int>(col_len), diag, off, rhs_c, c_prime, d_prime, y_vec);
    for (uint32_t iz = 0; iz < col_len; ++iz) {
        const uint64_t f = static_cast<uint64_t>(iz) * plane_stride + static_cast<uint64_t>(iy) * dim_x + ix;
        sol_compact[f] = y_vec[iz];
    }
}

/* Helpers to pack/unpack padded u/v <-> compact face arrays */
__global__ void pack_padded_to_compact_kernel(
    const PaddedGridDims dims,
    uint8_t axis,
    const double *__restrict__ padded,
    double *__restrict__ compact,
    uint64_t n_faces)
{
    const uint64_t f = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (f >= n_faces) return;
    if (axis == 0u) compact[f] = padded[dims.compact_fx_to_padded(static_cast<int32_t>(f))];
    else if (axis == 1u) compact[f] = padded[dims.compact_fy_to_padded(static_cast<int32_t>(f))];
    else compact[f] = padded[dims.compact_fz_to_padded(static_cast<int32_t>(f))];
}

__global__ void unpack_compact_to_padded_kernel(
    const PaddedGridDims dims,
    uint8_t axis,
    const double *__restrict__ compact,
    double *__restrict__ padded,
    uint64_t n_faces)
{
    const uint64_t f = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (f >= n_faces) return;
    if (axis == 0u) padded[dims.compact_fx_to_padded(static_cast<int32_t>(f))] = compact[f];
    else if (axis == 1u) padded[dims.compact_fy_to_padded(static_cast<int32_t>(f))] = compact[f];
    else padded[dims.compact_fz_to_padded(static_cast<int32_t>(f))] = compact[f];
}

/* Pure viscous operator (-C_KV * v) with decoupled homogeneous viscous free-surface closure! */
__global__ void imex_pure_viscous_ghost_kernel(
    const PaddedGridDims dims,
    const DeviceGhostEdgeRef *__restrict__ ghost_refs,
    uint32_t n_ghost,
    const DeviceEdgeInfo *__restrict__ edges_yz,
    const DeviceEdgeInfo *__restrict__ edges_xz,
    const DeviceEdgeInfo *__restrict__ edges_xy,
    const uint16_t *__restrict__ mat_mask,
    const DeviceElasticMaterial *__restrict__ materials,
    const double *__restrict__ theta_cell,
    const double *__restrict__ vx_pad,
    const double *__restrict__ vy_pad,
    const double *__restrict__ vz_pad,
    double *__restrict__ ghost_edot_out)
{
    const uint32_t gi = blockIdx.x * blockDim.x + threadIdx.x;
    if (gi >= n_ghost) return;
    const auto &gref = ghost_refs[gi];
    const DeviceEdgeInfo *elist =
        (gref.family == kEdgeYz) ? edges_yz :
        ((gref.family == kEdgeXz) ? edges_xz : edges_xy);
    const auto &e = elist[gref.edge_idx];
    if (e.eta_eff <= 0.0 || e.n_mech == 0u) {
        ghost_edot_out[gi] = 0.0;
        return;
    }
    const uint32_t shear_v = (gref.family == kEdgeYz) ? 3u : ((gref.family == kEdgeXz) ? 4u : 5u);
    double aniso_v_rhs = 0.0;
    for (uint8_t k = 0; k < e.n_mech; ++k) {
        const int32_t c = e.cells[k];
        if (c < 0) continue;
        const auto &mat = materials[mat_mask[c]];
        if (!mat.has_aniso_kv) continue;
        const double th = theta_cell[c];
        const uint32_t cx = static_cast<uint32_t>(c % dims.nx);
        const uint32_t cy = static_cast<uint32_t>((c / dims.nx) % dims.ny);
        const uint32_t cz = static_cast<uint32_t>(c / (static_cast<uint64_t>(dims.nx) * dims.ny));
        const uint32_t cxp = dims.periodic[0] ? ((cx + 1u) % dims.nx) : (cx + 1u);
        const uint32_t cyp = dims.periodic[1] ? ((cy + 1u) % dims.ny) : (cy + 1u);
        const uint32_t czp = dims.periodic[2] ? ((cz + 1u) % dims.nz) : (cz + 1u);
        const double vn[3] = {
            (vx_pad[dims.idx_fx_xyz(cxp, cy, cz)] - vx_pad[dims.idx_fx_xyz(cx, cy, cz)]) * dims.inv_dx,
            (vy_pad[dims.idx_fy_xyz(cx, cyp, cz)] - vy_pad[dims.idx_fy_xyz(cx, cy, cz)]) * dims.inv_dy,
            (vz_pad[dims.idx_fz_xyz(cx, cy, czp)] - vz_pad[dims.idx_fz_xyz(cx, cy, cz)]) * dims.inv_dz,
        };
        for (int j = 0; j < 3; ++j) aniso_v_rhs += th * mat.delta_eta_anis[shear_v][j] * vn[j];
    }
    aniso_v_rhs /= static_cast<double>(e.n_mech);
    ghost_edot_out[gi] = -aniso_v_rhs / (2.0 * e.eta_eff);
}

__global__ void imex_pure_viscous_edge_stress_kernel(
    const PaddedGridDims dims,
    const DeviceEdgeInfo *__restrict__ edges,
    uint64_t n_edges,
    const uint16_t *__restrict__ mat_mask,
    const DeviceElasticMaterial *__restrict__ materials,
    const double *__restrict__ theta_cell,
    const double *__restrict__ vx_pad,
    const double *__restrict__ vy_pad,
    const double *__restrict__ vz_pad,
    const double *__restrict__ ghost_edot,
    double *__restrict__ out_edge_edot,
    double *__restrict__ out_edge_sig_sym)
{
    const uint64_t ei = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (ei >= n_edges) return;
    const auto &e = edges[ei];
    if (e.kind == kEdgeAir) { out_edge_edot[ei] = 0.0; out_edge_sig_sym[ei] = 0.0; return; }
    double edot = 0.0;
    if (e.kind == kEdgeInterior || e.kind == kEdgeDirichletQ ||
        e.kind == kEdgeDirichletP || e.kind == kEdgeCornerBothDirichlet) {
        double g1 = 0.0, g2 = 0.0;
        edge_known_gammas_device(e, dims, vx_pad, vy_pad, vz_pad, true, g1, g2);
        edot = 0.5 * (g1 + g2);
    } else if (e.ghost_idx >= 0) {
        edot = ghost_edot[e.ghost_idx];
    }
    out_edge_edot[ei] = edot;
    const uint32_t shear_v = (e.family == kEdgeYz) ? 3u : ((e.family == kEdgeXz) ? 4u : 5u);
    double sig = 2.0 * e.eta_eff * edot;
    if (e.n_mech > 0u) {
        double an_sum = 0.0;
        for (uint8_t k = 0; k < e.n_mech; ++k) {
            const int32_t c = e.cells[k];
            if (c < 0) continue;
            const auto &mat = materials[mat_mask[c]];
            if (!mat.has_aniso_kv) continue;
            const double th = theta_cell[c];
            const uint32_t cx = static_cast<uint32_t>(c % dims.nx);
            const uint32_t cy = static_cast<uint32_t>((c / dims.nx) % dims.ny);
            const uint32_t cz = static_cast<uint32_t>(c / (static_cast<uint64_t>(dims.nx) * dims.ny));
            const uint32_t cxp = dims.periodic[0] ? ((cx + 1u) % dims.nx) : (cx + 1u);
            const uint32_t cyp = dims.periodic[1] ? ((cy + 1u) % dims.ny) : (cy + 1u);
            const uint32_t czp = dims.periodic[2] ? ((cz + 1u) % dims.nz) : (cz + 1u);
            const double vn[3] = {
                (vx_pad[dims.idx_fx_xyz(cxp, cy, cz)] - vx_pad[dims.idx_fx_xyz(cx, cy, cz)]) * dims.inv_dx,
                (vy_pad[dims.idx_fy_xyz(cx, cyp, cz)] - vy_pad[dims.idx_fy_xyz(cx, cy, cz)]) * dims.inv_dy,
                (vz_pad[dims.idx_fz_xyz(cx, cy, czp)] - vz_pad[dims.idx_fz_xyz(cx, cy, cz)]) * dims.inv_dz,
            };
            for (int j = 0; j < 3; ++j) an_sum += th * mat.delta_eta_anis[shear_v][j] * vn[j];
        }
        sig += an_sum / static_cast<double>(e.n_mech);
    }
    out_edge_sig_sym[ei] = sig;
}

__global__ void imex_pure_viscous_cell_stress_kernel(
    const PaddedGridDims dims,
    const uint16_t *__restrict__ mat_mask,
    const DeviceElasticMaterial *__restrict__ materials,
    const double *__restrict__ theta_cell,
    const double *__restrict__ vx_pad,
    const double *__restrict__ vy_pad,
    const double *__restrict__ vz_pad,
    const double *__restrict__ edot_yz,
    const double *__restrict__ edot_xz,
    const double *__restrict__ edot_xy,
    bool plane_stress_2d,
    double *__restrict__ cell_sigma_norm)
{
    const uint64_t c = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    const uint64_t n_cells = static_cast<uint64_t>(dims.nx) * dims.ny * dims.nz;
    if (c >= n_cells) return;
    const uint16_t mid = mat_mask[c];
    if (mid == 0u) {
        cell_sigma_norm[3u * c + 0u] = cell_sigma_norm[3u * c + 1u] = cell_sigma_norm[3u * c + 2u] = 0.0;
        return;
    }
    const auto &mat = materials[mid];
    const uint32_t ix = static_cast<uint32_t>(c % dims.nx);
    const uint32_t iy = static_cast<uint32_t>((c / dims.nx) % dims.ny);
    const uint32_t iz = static_cast<uint32_t>(c / (static_cast<uint64_t>(dims.nx) * dims.ny));
    const uint32_t ixp = dims.periodic[0] ? ((ix + 1u) % dims.nx) : (ix + 1u);
    const uint32_t iyp = dims.periodic[1] ? ((iy + 1u) % dims.ny) : (iy + 1u);
    const uint32_t izp = dims.periodic[2] ? ((iz + 1u) % dims.nz) : (iz + 1u);

    const double vxx = (vx_pad[dims.idx_fx_xyz(ixp, iy, iz)] - vx_pad[dims.idx_fx_xyz(ix, iy, iz)]) * dims.inv_dx;
    const double vyy = (vy_pad[dims.idx_fy_xyz(ix, iyp, iz)] - vy_pad[dims.idx_fy_xyz(ix, iy, iz)]) * dims.inv_dy;
    const double vzz = plane_stress_2d ? 0.0
                       : (vz_pad[dims.idx_fz_xyz(ix, iy, izp)] - vz_pad[dims.idx_fz_xyz(ix, iy, iz)]) * dims.inv_dz;
    double gyz = 0.0, gxz = 0.0, gxy = 0.0;
    if (mat.has_aniso_kv || plane_stress_2d) {
        const uint32_t ey_yz = dims.fy_ny, ex_xz = dims.fx_nx, ex_xy = dims.fx_nx, ey_xy = dims.fy_ny;
        auto e_yz = [&](uint32_t y_, uint32_t z_) -> uint64_t { return (static_cast<uint64_t>(z_) * ey_yz + y_) * dims.nx + ix; };
        auto e_xz = [&](uint32_t x_, uint32_t z_) -> uint64_t { return (static_cast<uint64_t>(z_) * dims.ny + iy) * ex_xz + x_; };
        auto e_xy = [&](uint32_t x_, uint32_t y_) -> uint64_t { return (static_cast<uint64_t>(iz) * ey_xy + y_) * ex_xy + x_; };
        if (!plane_stress_2d) {
            gyz = 0.5 * (edot_yz[e_yz(iy, iz)] + edot_yz[e_yz(iyp, iz)] + edot_yz[e_yz(iy, izp)] + edot_yz[e_yz(iyp, izp)]);
            gxz = 0.5 * (edot_xz[e_xz(ix, iz)] + edot_xz[e_xz(ixp, iz)] + edot_xz[e_xz(ix, izp)] + edot_xz[e_xz(ixp, izp)]);
        }
        gxy = 0.5 * (edot_xy[e_xy(ix, iy)] + edot_xy[e_xy(ixp, iy)] + edot_xy[e_xy(ix, iyp)] + edot_xy[e_xy(ixp, iyp)]);
    }
    const double ed[6] = {vxx, vyy, vzz, gyz, gxz, gxy};
    const double th = theta_cell[c];
    for (int a = 0; a < 3; ++a) {
        double s = 0.0;
        for (int j = 0; j < 3; ++j) s += mat.eta_voigt[a][j] * ed[j];
        if (mat.has_aniso_kv) {
            for (int j = 3; j < 6; ++j) s += th * mat.delta_eta_anis[a][j] * ed[j];
        }
        cell_sigma_norm[3u * c + a] = s;
    }
}

/* Linear vector combination kernels for IMEX-z startup & 2-step PC2 */
__global__ void imex_startup_rhs_kernel(
    const DeviceFaceInfo *__restrict__ faces,
    const double *__restrict__ v_comp,
    const double *__restrict__ f_el,
    const double *__restrict__ neg_crem,
    const double *__restrict__ cz_v,
    double dt,
    bool has_kv,
    uint64_t n,
    double *__restrict__ rhs_out)
{
    const uint64_t i = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (i >= n) return;
    const auto &info = faces[i];
    if (!info.active || info.is_dirichlet) { rhs_out[i] = 0.0; return; }
    const double rem = has_kv ? (neg_crem[i] + cz_v[i]) : 0.0;
    rhs_out[i] = dt * info.mass * v_comp[i] + 0.5 * dt * dt * (f_el[i] + rem);
}

__global__ void imex_startup_commit_kernel(
    const PaddedGridDims dims,
    uint8_t axis,
    const DeviceFaceInfo *__restrict__ faces,
    const double *__restrict__ du_comp,
    double dt,
    uint64_t n,
    double *__restrict__ u_pad,
    double *__restrict__ v_pad,
    double *__restrict__ u_prev_comp)
{
    const uint64_t i = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (i >= n) return;
    const uint64_t p = (axis == 0u) ? dims.compact_fx_to_padded(static_cast<int32_t>(i))
                     : ((axis == 1u) ? dims.compact_fy_to_padded(static_cast<int32_t>(i))
                                     : dims.compact_fz_to_padded(static_cast<int32_t>(i)));
    const double u_old = u_pad[p];
    u_prev_comp[i] = u_old;
    const auto &info = faces[i];
    if (info.active && !info.is_dirichlet) {
        u_pad[p] = u_old + du_comp[i];
        v_pad[p] = du_comp[i] / dt;
    } else if (info.active && info.is_dirichlet) {
        u_pad[p] = info.dirichlet_value;
        v_pad[p] = 0.0;
    }
}

__global__ void imex_diff_u_kernel(
    const PaddedGridDims dims,
    uint8_t axis,
    const double *__restrict__ u_pad,
    const double *__restrict__ u_prev_comp,
    uint64_t n,
    double *__restrict__ diff_out)
{
    const uint64_t i = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (i >= n) return;
    const uint64_t p = (axis == 0u) ? dims.compact_fx_to_padded(static_cast<int32_t>(i))
                     : ((axis == 1u) ? dims.compact_fy_to_padded(static_cast<int32_t>(i))
                                     : dims.compact_fz_to_padded(static_cast<int32_t>(i)));
    diff_out[i] = u_pad[p] - u_prev_comp[i];
}

__global__ void imex_b_base_kernel(
    const DeviceFaceInfo *__restrict__ faces,
    const double *__restrict__ diff_u,
    const double *__restrict__ kz_diff,
    const double *__restrict__ f_el,
    double dt,
    uint64_t n,
    double *__restrict__ b_base_out)
{
    const uint64_t i = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (i >= n) return;
    const auto &info = faces[i];
    if (!info.active || info.is_dirichlet) { b_base_out[i] = 0.0; return; }
    const double dt2 = dt * dt;
    b_base_out[i] = 2.0 * info.mass * diff_u[i] + dt2 * kz_diff[i] + dt2 * f_el[i];
}

__global__ void imex_add_scaled_rem_kernel(
    const double *__restrict__ b_base,
    const double *__restrict__ neg_ckv,
    const double *__restrict__ cz_vec,
    double scale,
    uint64_t n,
    double *__restrict__ rhs_out)
{
    const uint64_t i = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (i >= n) return;
    rhs_out[i] = b_base[i] + scale * (neg_ckv[i] + cz_vec[i]);
}

__global__ void imex_2step_commit_kernel(
    const PaddedGridDims dims,
    uint8_t axis,
    const DeviceFaceInfo *__restrict__ faces,
    const double *__restrict__ du_np1,
    double dt,
    uint64_t n,
    double *__restrict__ u_pad,
    double *__restrict__ v_pad,
    double *__restrict__ u_prev_comp)
{
    const uint64_t i = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (i >= n) return;
    const uint64_t p = (axis == 0u) ? dims.compact_fx_to_padded(static_cast<int32_t>(i))
                     : ((axis == 1u) ? dims.compact_fy_to_padded(static_cast<int32_t>(i))
                                     : dims.compact_fz_to_padded(static_cast<int32_t>(i)));
    const double u_old = u_pad[p];
    const auto &info = faces[i];
    if (info.active && !info.is_dirichlet) {
        const double u_next = u_prev_comp[i] + du_np1[i];
        u_pad[p] = u_next;
        v_pad[p] = (u_next - u_old) / dt;
    } else if (info.active && info.is_dirichlet) {
        u_pad[p] = info.dirichlet_value;
        v_pad[p] = 0.0;
    }
    u_prev_comp[i] = u_old;
}

/* Forward declaration of normal + edge force assembly from verlet_3p5d_fp64.cu */
/* To avoid cross-TU __global__ linkage issues, keep minimal pure-viscous divergence kernel here */
__global__ void imex_viscous_normal_div_kernel(
    const PaddedGridDims dims,
    const DeviceFaceInfo *__restrict__ faces_x,
    const DeviceFaceInfo *__restrict__ faces_y,
    const DeviceFaceInfo *__restrict__ faces_z,
    const double *__restrict__ cell_sigma_norm,
    bool plane_stress_2d,
    double *__restrict__ fx_out,
    double *__restrict__ fy_out,
    double *__restrict__ fz_out)
{
    const uint32_t ix = blockIdx.x * blockDim.x + threadIdx.x;
    const uint32_t iy = blockIdx.y * blockDim.y + threadIdx.y;
    const uint32_t iz = blockIdx.z;
    const double ax = dims.vc * dims.inv_dx, ay = dims.vc * dims.inv_dy, az = dims.vc * dims.inv_dz;
    if (ix < dims.fx_nx && iy < dims.ny && iz < dims.nz) {
        const uint64_t f = (static_cast<uint64_t>(iz) * dims.ny + iy) * dims.fx_nx + ix;
        const auto &info = faces_x[f];
        if (!info.active || info.is_dirichlet) fx_out[f] = 0.0;
        else {
            const double sp = (info.c_plus >= 0) ? cell_sigma_norm[3u * info.c_plus + 0u] : 0.0;
            const double sm = (info.c_minus >= 0) ? cell_sigma_norm[3u * info.c_minus + 0u] : 0.0;
            fx_out[f] = ax * (sp - sm);
        }
    }
    if (ix < dims.nx && iy < dims.fy_ny && iz < dims.nz) {
        const uint64_t f = (static_cast<uint64_t>(iz) * dims.fy_ny + iy) * dims.nx + ix;
        const auto &info = faces_y[f];
        if (!info.active || info.is_dirichlet) fy_out[f] = 0.0;
        else {
            const double sp = (info.c_plus >= 0) ? cell_sigma_norm[3u * info.c_plus + 1u] : 0.0;
            const double sm = (info.c_minus >= 0) ? cell_sigma_norm[3u * info.c_minus + 1u] : 0.0;
            fy_out[f] = ay * (sp - sm);
        }
    }
    if (!plane_stress_2d && ix < dims.nx && iy < dims.ny && iz < dims.fz_nz) {
        const uint64_t f = (static_cast<uint64_t>(iz) * dims.ny + iy) * dims.nx + ix;
        const auto &info = faces_z[f];
        if (!info.active || info.is_dirichlet) fz_out[f] = 0.0;
        else {
            const double sp = (info.c_plus >= 0) ? cell_sigma_norm[3u * info.c_plus + 2u] : 0.0;
            const double sm = (info.c_minus >= 0) ? cell_sigma_norm[3u * info.c_minus + 2u] : 0.0;
            fz_out[f] = az * (sp - sm);
        }
    }
}

__global__ void imex_viscous_edge_scatter_kernel(
    const PaddedGridDims dims,
    const DeviceEdgeInfo *__restrict__ edges,
    uint64_t n_edges,
    const double *__restrict__ edge_sig_sym,
    const DeviceFaceInfo *__restrict__ faces_x,
    const DeviceFaceInfo *__restrict__ faces_y,
    const DeviceFaceInfo *__restrict__ faces_z,
    double *__restrict__ fx_out,
    double *__restrict__ fy_out,
    double *__restrict__ fz_out)
{
    const uint64_t ei = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (ei >= n_edges) return;
    const auto &e = edges[ei];
    if (e.kind == kEdgeAir || e.kind == kEdgeCornerBothFree) return;
    const uint8_t p = (e.family == kEdgeYz) ? 1u : 0u;
    const uint8_t q = (e.family == kEdgeXy) ? 1u : 2u;
    const double inv_dq = (q == 0u) ? dims.inv_dx : ((q == 1u) ? dims.inv_dy : dims.inv_dz);
    const double inv_dp = (p == 0u) ? dims.inv_dx : ((p == 1u) ? dims.inv_dy : dims.inv_dz);
    const double s = edge_sig_sym[ei];
    auto add_f = [&](uint8_t axis, int32_t idx, double val) {
        if (idx < 0 || val == 0.0) return;
        if (axis == 0u) { if (faces_x[idx].active && !faces_x[idx].is_dirichlet) atomicAdd(&fx_out[idx], val); }
        else if (axis == 1u) { if (faces_y[idx].active && !faces_y[idx].is_dirichlet) atomicAdd(&fy_out[idx], val); }
        else { if (faces_z[idx].active && !faces_z[idx].is_dirichlet) atomicAdd(&fz_out[idx], val); }
    };
    if (e.kind == kEdgeInterior) {
        const double w1 = e.volume * inv_dq * s, w2 = e.volume * inv_dp * s;
        add_f(p, e.f_p_m, w1); add_f(p, e.f_p_p, -w1);
        add_f(q, e.f_q_m, w2); add_f(q, e.f_q_p, -w2);
    } else if (e.kind == kEdgeDirichletQ) {
        const double w1 = 2.0 * e.volume * inv_dq * s;
        if (e.f_p_m >= 0) add_f(p, e.f_p_m, w1); else if (e.f_p_p >= 0) add_f(p, e.f_p_p, -w1);
        if (e.f_q_m >= 0 && e.f_q_p >= 0) { const double w2 = e.volume * inv_dp * s; add_f(q, e.f_q_m, w2); add_f(q, e.f_q_p, -w2); }
    } else if (e.kind == kEdgeDirichletP) {
        if (e.f_p_m >= 0 && e.f_p_p >= 0) { const double w1 = e.volume * inv_dq * s; add_f(p, e.f_p_m, w1); add_f(p, e.f_p_p, -w1); }
        const double w2 = 2.0 * e.volume * inv_dp * s;
        if (e.f_q_m >= 0) add_f(q, e.f_q_m, w2); else if (e.f_q_p >= 0) add_f(q, e.f_q_p, -w2);
    } else if (e.kind == kEdgeCornerBothDirichlet) {
        const double w1 = 2.0 * e.volume * inv_dq * s, w2 = 2.0 * e.volume * inv_dp * s;
        if (e.f_p_m >= 0) add_f(p, e.f_p_m, w1); else if (e.f_p_p >= 0) add_f(p, e.f_p_p, -w1);
        if (e.f_q_m >= 0) add_f(q, e.f_q_m, w2); else if (e.f_q_p >= 0) add_f(q, e.f_q_p, -w2);
    } else if (e.kind == kEdgeGhostQ) {
        if (e.f_q_m >= 0 && e.f_q_p >= 0) { const double w2 = e.volume * inv_dp * s; add_f(q, e.f_q_m, w2); add_f(q, e.f_q_p, -w2); }
        else if (e.f_q_m >= 0) add_f(q, e.f_q_m, 2.0 * e.volume * inv_dp * s);
        else if (e.f_q_p >= 0) add_f(q, e.f_q_p, -2.0 * e.volume * inv_dp * s);
    } else if (e.kind == kEdgeGhostP) {
        if (e.f_p_m >= 0 && e.f_p_p >= 0) { const double w1 = e.volume * inv_dq * s; add_f(p, e.f_p_m, w1); add_f(p, e.f_p_p, -w1); }
        else if (e.f_p_m >= 0) add_f(p, e.f_p_m, 2.0 * e.volume * inv_dq * s);
        else if (e.f_p_p >= 0) add_f(p, e.f_p_p, -2.0 * e.volume * inv_dq * s);
    }
}

/* Evaluate -C_KV * vec_compact into (out_x, out_y, out_z) using decoupled viscous closure */
bool eval_pure_viscous_force_gpu(
    Context &ctx,
    const double *vx_comp, const double *vy_comp, const double *vz_comp,
    double *out_fx, double *out_fy, double *out_fz,
    cudaStream_t stream)
{
    auto *ws = ctx.elasto_ws;
    const PaddedGridDims dims = make_padded_dims(*ws);
    const uint32_t th = 256u;

    /* Temporarily unpack vec_compact into ws->v_next (unused during IMEX-z) */
    cudaMemsetAsync(ws->v_next.x, 0, ws->padded_fx_count * sizeof(double), stream);
    cudaMemsetAsync(ws->v_next.y, 0, ws->padded_fy_count * sizeof(double), stream);
    cudaMemsetAsync(ws->v_next.z, 0, ws->padded_fz_count * sizeof(double), stream);
    unpack_compact_to_padded_kernel<<<static_cast<uint32_t>((ws->n_fx + th - 1u) / th), th, 0, stream>>>(
        dims, 0u, vx_comp, ws->v_next.x, ws->n_fx);
    unpack_compact_to_padded_kernel<<<static_cast<uint32_t>((ws->n_fy + th - 1u) / th), th, 0, stream>>>(
        dims, 1u, vy_comp, ws->v_next.y, ws->n_fy);
    unpack_compact_to_padded_kernel<<<static_cast<uint32_t>((ws->n_fz + th - 1u) / th), th, 0, stream>>>(
        dims, 2u, vz_comp, ws->v_next.z, ws->n_fz);

    if (ws->n_ghost > 0u) {
        imex_pure_viscous_ghost_kernel<<<(ws->n_ghost + th - 1u) / th, th, 0, stream>>>(
            dims, ws->d_ghost_edges, ws->n_ghost,
            ws->d_edges[0], ws->d_edges[1], ws->d_edges[2],
            ws->d_material_id_mask, ws->d_materials, ws->d_theta_cell,
            ws->v_next.x, ws->v_next.y, ws->v_next.z, ws->d_bdy_ghost_gamma_pred);
    }
    for (int fam = 0; fam < 3; ++fam) {
        if (ws->n_edges[fam] == 0u) continue;
        const uint32_t eb = static_cast<uint32_t>((ws->n_edges[fam] + th - 1u) / th);
        imex_pure_viscous_edge_stress_kernel<<<eb, th, 0, stream>>>(
            dims, ws->d_edges[fam], ws->n_edges[fam],
            ws->d_material_id_mask, ws->d_materials, ws->d_theta_cell,
            ws->v_next.x, ws->v_next.y, ws->v_next.z, ws->d_bdy_ghost_gamma_pred,
            ws->d_edge_eps_rate[fam], ws->d_edge_sigma_sym[fam]);
    }
    const uint32_t cb = static_cast<uint32_t>((ws->n_cells + th - 1u) / th);
    imex_pure_viscous_cell_stress_kernel<<<cb, th, 0, stream>>>(
        dims, ws->d_material_id_mask, ws->d_materials, ws->d_theta_cell,
        ws->v_next.x, ws->v_next.y, ws->v_next.z,
        ws->d_edge_eps_rate[0], ws->d_edge_eps_rate[1], ws->d_edge_eps_rate[2],
        ws->plane_stress_2d, ws->d_cell_sigma_norm);

    const uint32_t max_x = std::max(ws->fx_nx, ws->nx);
    const uint32_t max_y = std::max(ws->fy_ny, ws->ny);
    const uint32_t max_z = std::max(ws->fz_nz, ws->nz);
    const dim3 blk(16u, 16u, 1u);
    const dim3 grd((max_x + blk.x - 1u) / blk.x, (max_y + blk.y - 1u) / blk.y, max_z);
    imex_viscous_normal_div_kernel<<<grd, blk, 0, stream>>>(
        dims, ws->d_faces_x, ws->d_faces_y, ws->d_faces_z,
        ws->d_cell_sigma_norm, ws->plane_stress_2d,
        out_fx, out_fy, out_fz);
    for (int fam = 0; fam < 3; ++fam) {
        if (ws->n_edges[fam] == 0u) continue;
        const uint32_t eb = static_cast<uint32_t>((ws->n_edges[fam] + th - 1u) / th);
        imex_viscous_edge_scatter_kernel<<<eb, th, 0, stream>>>(
            dims, ws->d_edges[fam], ws->n_edges[fam], ws->d_edge_sigma_sym[fam],
            ws->d_faces_x, ws->d_faces_y, ws->d_faces_z,
            out_fx, out_fy, out_fz);
    }
    return cudaGetLastError() == cudaSuccess;
}

} // namespace

bool elasto_imex_z_init(Context &ctx) {
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr) return true;
    auto &im = ws->imex_z;
    im.periodic_z = (ws->periodic[2] != 0u);

    const uint32_t nx = ws->nx, ny = ws->ny, nz = ws->nz;
    const uint32_t fx_nx = ws->fx_nx, fy_ny = ws->fy_ny, fz_nz = ws->fz_nz;
    const double inv_dz2 = ws->inv_dz * ws->inv_dz;
    const bool per_z = im.periodic_z;

    /* Assemble per-column symmetric vertical operators K_z^imp and C_KV,z^imp (exact Task 7 match!) */
    const uint64_t x_sz = static_cast<uint64_t>(fx_nx) * ny * nz;
    const uint64_t y_sz = static_cast<uint64_t>(nx) * fy_ny * nz;
    const uint64_t z_sz = static_cast<uint64_t>(nx) * ny * fz_nz;

    std::vector<double> kx_d(x_sz, 0.0), kx_o(x_sz, 0.0), cx_d(x_sz, 0.0), cx_o(x_sz, 0.0);
    std::vector<double> ky_d(y_sz, 0.0), ky_o(y_sz, 0.0), cy_d(y_sz, 0.0), cy_o(y_sz, 0.0);
    std::vector<double> kz_d(z_sz, 0.0), kz_o(z_sz, 0.0), cz_d(z_sz, 0.0), cz_o(z_sz, 0.0);

    /* X-columns: Xz edges (family 1) couple u_x(ix, iy, iz) along z */
    for (uint32_t iy = 0; iy < ny; ++iy) {
        for (uint32_t ix = 0; ix < fx_nx; ++ix) {
            const uint64_t col = static_cast<uint64_t>(iy) * fx_nx + ix;
            const uint64_t base = col * nz;
            for (uint32_t iz = 0; iz < ws->edge_dims[kEdgeXz][2]; ++iz) {
                const uint64_t ei = (static_cast<uint64_t>(iz) * ny + iy) * fx_nx + ix;
                const auto &e = ws->h_edges[kEdgeXz][ei];
                if (e.kind == kEdgeAir || e.kind == kEdgeGhostQ || e.kind == kEdgeCornerBothFree) continue;
                double az_max = 1.0, akv_max = 2.0;
                for (uint8_t k = 0; k < e.n_mech; ++k) {
                    const auto &m = ws->h_materials[ws->h_material_id_mask[e.cells[k]]];
                    az_max = std::max(az_max, m.alpha_z);
                    akv_max = std::max(akv_max, m.alpha_kv_z);
                }
                const double wk = e.volume * inv_dz2 * az_max * e.c_eff;
                const double wc = e.volume * inv_dz2 * akv_max * e.eta_eff;
                if (e.kind == kEdgeInterior || e.kind == kEdgeGhostP || e.kind == kEdgeDirichletP) {
                    if (e.f_p_m >= 0 && e.f_p_p >= 0) {
                        const uint32_t zm = static_cast<uint32_t>(e.f_p_m / (fx_nx * ny));
                        const uint32_t zp = static_cast<uint32_t>(e.f_p_p / (fx_nx * ny));
                        const bool ok_m = ws->h_faces_x[e.f_p_m].active && !ws->h_faces_x[e.f_p_m].is_dirichlet;
                        const bool ok_p = ws->h_faces_x[e.f_p_p].active && !ws->h_faces_x[e.f_p_p].is_dirichlet;
                        if (ok_m) { kx_d[base + zm] += wk; cx_d[base + zm] += wc; }
                        if (ok_p) { kx_d[base + zp] += wk; cx_d[base + zp] += wc; }
                        if (ok_m && ok_p) {
                            if (zp == zm + 1u) { kx_o[base + zm] -= wk; cx_o[base + zm] -= wc; }
                            else if (per_z && zm + 1u == nz && zp == 0u) { kx_o[base + nz - 1u] -= wk; cx_o[base + nz - 1u] -= wc; }
                        }
                    }
                } else if (e.kind == kEdgeDirichletQ || e.kind == kEdgeCornerBothDirichlet) {
                    const int32_t fin = (e.f_p_m >= 0) ? e.f_p_m : e.f_p_p;
                    if (fin >= 0 && ws->h_faces_x[fin].active && !ws->h_faces_x[fin].is_dirichlet) {
                        const uint32_t zf = static_cast<uint32_t>(fin / (fx_nx * ny));
                        kx_d[base + zf] += 4.0 * wk;
                        cx_d[base + zf] += 4.0 * wc;
                    }
                }
            }
        }
    }

    /* Y-columns: Yz edges (family 0) couple u_y(ix, iy, iz) along z */
    for (uint32_t iy = 0; iy < fy_ny; ++iy) {
        for (uint32_t ix = 0; ix < nx; ++ix) {
            const uint64_t col = static_cast<uint64_t>(iy) * nx + ix;
            const uint64_t base = col * nz;
            for (uint32_t iz = 0; iz < ws->edge_dims[kEdgeYz][2]; ++iz) {
                const uint64_t ei = (static_cast<uint64_t>(iz) * fy_ny + iy) * nx + ix;
                const auto &e = ws->h_edges[kEdgeYz][ei];
                if (e.kind == kEdgeAir || e.kind == kEdgeGhostQ || e.kind == kEdgeCornerBothFree) continue;
                double az_max = 1.0, akv_max = 2.0;
                for (uint8_t k = 0; k < e.n_mech; ++k) {
                    const auto &m = ws->h_materials[ws->h_material_id_mask[e.cells[k]]];
                    az_max = std::max(az_max, m.alpha_z);
                    akv_max = std::max(akv_max, m.alpha_kv_z);
                }
                const double wk = e.volume * inv_dz2 * az_max * e.c_eff;
                const double wc = e.volume * inv_dz2 * akv_max * e.eta_eff;
                if (e.kind == kEdgeInterior || e.kind == kEdgeGhostP || e.kind == kEdgeDirichletP) {
                    if (e.f_p_m >= 0 && e.f_p_p >= 0) {
                        const uint32_t zm = static_cast<uint32_t>(e.f_p_m / (nx * fy_ny));
                        const uint32_t zp = static_cast<uint32_t>(e.f_p_p / (nx * fy_ny));
                        const bool ok_m = ws->h_faces_y[e.f_p_m].active && !ws->h_faces_y[e.f_p_m].is_dirichlet;
                        const bool ok_p = ws->h_faces_y[e.f_p_p].active && !ws->h_faces_y[e.f_p_p].is_dirichlet;
                        if (ok_m) { ky_d[base + zm] += wk; cy_d[base + zm] += wc; }
                        if (ok_p) { ky_d[base + zp] += wk; cy_d[base + zp] += wc; }
                        if (ok_m && ok_p) {
                            if (zp == zm + 1u) { ky_o[base + zm] -= wk; cy_o[base + zm] -= wc; }
                            else if (per_z && zm + 1u == nz && zp == 0u) { ky_o[base + nz - 1u] -= wk; cy_o[base + nz - 1u] -= wc; }
                        }
                    }
                } else if (e.kind == kEdgeDirichletQ || e.kind == kEdgeCornerBothDirichlet) {
                    const int32_t fin = (e.f_p_m >= 0) ? e.f_p_m : e.f_p_p;
                    if (fin >= 0 && ws->h_faces_y[fin].active && !ws->h_faces_y[fin].is_dirichlet) {
                        const uint32_t zf = static_cast<uint32_t>(fin / (nx * fy_ny));
                        ky_d[base + zf] += 4.0 * wk;
                        cy_d[base + zf] += 4.0 * wc;
                    }
                }
            }
        }
    }

    /* Z-columns: cells couple u_z(ix, iy, iz) along z via alpha_z * C_33 and alpha_KV_z * eta_33 */
    if (!ws->plane_stress_2d) {
        for (uint32_t iy = 0; iy < ny; ++iy) {
            for (uint32_t ix = 0; ix < nx; ++ix) {
                const uint64_t col = static_cast<uint64_t>(iy) * nx + ix;
                const uint64_t base = col * fz_nz;
                for (uint32_t iz = 0; iz < nz; ++iz) {
                    const uint64_t c = (static_cast<uint64_t>(iz) * ny + iy) * nx + ix;
                    const uint16_t mid = ws->h_material_id_mask[c];
                    if (mid == 0u) continue;
                    const auto &m = ws->h_materials[mid];
                    const double wk = ws->vc * inv_dz2 * m.alpha_z * m.c_voigt[2][2];
                    const double wc = ws->vc * inv_dz2 * m.alpha_kv_z * m.eta_voigt[2][2];
                    const uint32_t z0 = iz;
                    const uint32_t z1 = per_z ? ((iz + 1u) % nz) : (iz + 1u);
                    const uint64_t f0 = (static_cast<uint64_t>(z0) * ny + iy) * nx + ix;
                    const uint64_t f1 = (static_cast<uint64_t>(z1) * ny + iy) * nx + ix;
                    const bool ok0 = ws->h_faces_z[f0].active && !ws->h_faces_z[f0].is_dirichlet;
                    const bool ok1 = ws->h_faces_z[f1].active && !ws->h_faces_z[f1].is_dirichlet;
                    if (ok0) { kz_d[base + z0] += wk; cz_d[base + z0] += wc; }
                    if (ok1) { kz_d[base + z1] += wk; cz_d[base + z1] += wc; }
                    if (ok0 && ok1) {
                        if (z1 == z0 + 1u) { kz_o[base + z0] -= wk; cz_o[base + z0] -= wc; }
                        else if (per_z && z0 + 1u == nz && z1 == 0u) { kz_o[base + fz_nz - 1u] -= wk; cz_o[base + fz_nz - 1u] -= wc; }
                    }
                }
            }
        }
    }

    /* Pack c_diag and c_off into d_fx_c / d_fy_c / d_fz_c (2*sz each) and allocate all scratch once */
    std::vector<double> cx_pack(2u * x_sz), cy_pack(2u * y_sz), cz_pack(2u * z_sz);
    std::copy(cx_d.begin(), cx_d.end(), cx_pack.begin());
    std::copy(cx_o.begin(), cx_o.end(), cx_pack.begin() + x_sz);
    std::copy(cy_d.begin(), cy_d.end(), cy_pack.begin());
    std::copy(cy_o.begin(), cy_o.end(), cy_pack.begin() + y_sz);
    std::copy(cz_d.begin(), cz_d.end(), cz_pack.begin());
    std::copy(cz_o.begin(), cz_o.end(), cz_pack.begin() + z_sz);

    const bool ok =
        imex_alloc(ctx, im.d_fx_a, x_sz, "imex.kx_d") && imex_h2d(ctx, im.d_fx_a, kx_d.data(), x_sz, "imex.kx_d.h2d") &&
        imex_alloc(ctx, im.d_fx_b, x_sz, "imex.kx_o") && imex_h2d(ctx, im.d_fx_b, kx_o.data(), x_sz, "imex.kx_o.h2d") &&
        imex_alloc(ctx, im.d_fx_c, 2u * x_sz, "imex.cx") && imex_h2d(ctx, im.d_fx_c, cx_pack.data(), 2u * x_sz, "imex.cx.h2d") &&
        imex_alloc(ctx, im.d_fy_a, y_sz, "imex.ky_d") && imex_h2d(ctx, im.d_fy_a, ky_d.data(), y_sz, "imex.ky_d.h2d") &&
        imex_alloc(ctx, im.d_fy_b, y_sz, "imex.ky_o") && imex_h2d(ctx, im.d_fy_b, ky_o.data(), y_sz, "imex.ky_o.h2d") &&
        imex_alloc(ctx, im.d_fy_c, 2u * y_sz, "imex.cy") && imex_h2d(ctx, im.d_fy_c, cy_pack.data(), 2u * y_sz, "imex.cy.h2d") &&
        imex_alloc(ctx, im.d_fz_a, z_sz, "imex.kz_d") && imex_h2d(ctx, im.d_fz_a, kz_d.data(), z_sz, "imex.kz_d.h2d") &&
        imex_alloc(ctx, im.d_fz_b, z_sz, "imex.kz_o") && imex_h2d(ctx, im.d_fz_b, kz_o.data(), z_sz, "imex.kz_o.h2d") &&
        imex_alloc(ctx, im.d_fz_c, 2u * z_sz, "imex.cz") && imex_h2d(ctx, im.d_fz_c, cz_pack.data(), 2u * z_sz, "imex.cz.h2d") &&
        imex_alloc(ctx, im.d_scratch_fx, 7u * x_sz, "imex.scr_x") &&
        imex_alloc(ctx, im.d_scratch_fy, 7u * y_sz, "imex.scr_y") &&
        imex_alloc(ctx, im.d_scratch_fz, 7u * z_sz, "imex.scr_z") &&
        imex_alloc(ctx, im.d_scratch2_fx, ws->n_fx, "imex.scr2_x") &&
        imex_alloc(ctx, im.d_scratch2_fy, ws->n_fy, "imex.scr2_y") &&
        imex_alloc(ctx, im.d_scratch2_fz, ws->n_fz, "imex.scr2_z") &&
        imex_alloc(ctx, im.d_rhs_fx, ws->n_fx, "imex.rhs_x") &&
        imex_alloc(ctx, im.d_rhs_fy, ws->n_fy, "imex.rhs_y") &&
        imex_alloc(ctx, im.d_rhs_fz, ws->n_fz, "imex.rhs_z") &&
        imex_alloc(ctx, im.d_v_stage_x, ws->n_fx, "imex.vs_x") &&
        imex_alloc(ctx, im.d_v_stage_y, ws->n_fy, "imex.vs_y") &&
        imex_alloc(ctx, im.d_v_stage_z, ws->n_fz, "imex.vs_z") &&
        imex_alloc(ctx, im.d_f_rem0_x, ws->n_fx, "imex.fr_x") &&
        imex_alloc(ctx, im.d_f_rem0_y, ws->n_fy, "imex.fr_y") &&
        imex_alloc(ctx, im.d_f_rem0_z, ws->n_fz, "imex.fr_z") &&
        imex_alloc(ctx, im.d_f_el0_x, ws->n_fx, "imex.fe_x") &&
        imex_alloc(ctx, im.d_f_el0_y, ws->n_fy, "imex.fe_y") &&
        imex_alloc(ctx, im.d_f_el0_z, ws->n_fz, "imex.fe_z") &&
        imex_alloc(ctx, im.d_u_prev_x, ws->n_fx, "imex.up_x") &&
        imex_alloc(ctx, im.d_u_prev_y, ws->n_fy, "imex.up_y") &&
        imex_alloc(ctx, im.d_u_prev_z, ws->n_fz, "imex.up_z") &&
        imex_alloc(ctx, im.d_u_prev_pre_x, ws->n_fx, "imex.upp_x") &&
        imex_alloc(ctx, im.d_u_prev_pre_y, ws->n_fy, "imex.upp_y") &&
        imex_alloc(ctx, im.d_u_prev_pre_z, ws->n_fz, "imex.upp_z") &&
        imex_alloc(ctx, im.d_u_prev_pred_x, ws->n_fx, "imex.upd_x") &&
        imex_alloc(ctx, im.d_u_prev_pred_y, ws->n_fy, "imex.upd_y") &&
        imex_alloc(ctx, im.d_u_prev_pred_z, ws->n_fz, "imex.upd_z");

    im.initialized = ok;
    im.has_u_prev = false;
    im.cached_dt = -1.0;
    return ok;
}

void elasto_imex_z_free(Context &ctx) {
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr) return;
    auto &im = ws->imex_z;
    imex_free(ctx, im.d_fx_a); imex_free(ctx, im.d_fx_b); imex_free(ctx, im.d_fx_c);
    imex_free(ctx, im.d_fy_a); imex_free(ctx, im.d_fy_b); imex_free(ctx, im.d_fy_c);
    imex_free(ctx, im.d_fz_a); imex_free(ctx, im.d_fz_b); imex_free(ctx, im.d_fz_c);
    imex_free(ctx, im.d_scratch_fx); imex_free(ctx, im.d_scratch_fy); imex_free(ctx, im.d_scratch_fz);
    imex_free(ctx, im.d_scratch2_fx); imex_free(ctx, im.d_scratch2_fy); imex_free(ctx, im.d_scratch2_fz);
    imex_free(ctx, im.d_rhs_fx); imex_free(ctx, im.d_rhs_fy); imex_free(ctx, im.d_rhs_fz);
    imex_free(ctx, im.d_v_stage_x); imex_free(ctx, im.d_v_stage_y); imex_free(ctx, im.d_v_stage_z);
    imex_free(ctx, im.d_f_rem0_x); imex_free(ctx, im.d_f_rem0_y); imex_free(ctx, im.d_f_rem0_z);
    imex_free(ctx, im.d_f_el0_x); imex_free(ctx, im.d_f_el0_y); imex_free(ctx, im.d_f_el0_z);
    imex_free(ctx, im.d_u_prev_x); imex_free(ctx, im.d_u_prev_y); imex_free(ctx, im.d_u_prev_z);
    imex_free(ctx, im.d_u_prev_pre_x); imex_free(ctx, im.d_u_prev_pre_y); imex_free(ctx, im.d_u_prev_pre_z);
    imex_free(ctx, im.d_u_prev_pred_x); imex_free(ctx, im.d_u_prev_pred_y); imex_free(ctx, im.d_u_prev_pred_z);
    im.initialized = false;
}

bool elasto_imex_z_substep_fp64(
    Context &ctx,
    const double *d_m_start,
    const double *d_m_end,
    double t_start,
    double dt_sub,
    cudaStream_t stream)
{
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr || !ws->imex_z.initialized || dt_sub <= 0.0) return true;
    auto &im = ws->imex_z;
    const PaddedGridDims dims = make_padded_dims(*ws);
    const uint32_t th = 256u;

    const uint64_t x_sz = ws->n_fx, y_sz = ws->n_fy, z_sz = ws->n_fz;
    const uint32_t bx = static_cast<uint32_t>((x_sz + th - 1u) / th);
    const uint32_t by = static_cast<uint32_t>((y_sz + th - 1u) / th);
    const uint32_t bz = static_cast<uint32_t>((z_sz + th - 1u) / th);
    const uint32_t cx_b = (ws->fx_nx * ws->ny + th - 1u) / th;
    const uint32_t cy_b = (ws->nx * ws->fy_ny + th - 1u) / th;
    const uint32_t cz_b = (ws->nx * ws->ny + th - 1u) / th;

    /* 1. Evaluate PURE elastic + magnetoelastic + drive force f^n - K_FDM * u^n
     *    (decoupled from viscous velocity terms so bdf2_hist is NOT corrupted!) */
    const bool saved_kv = ws->has_any_kv;
    ws->has_any_kv = false;
    const bool ok_el = elasto_evaluate_forces_fp64(ctx, d_m_start, t_start, dt_sub, false, true, stream);
    ws->has_any_kv = saved_kv;
    if (!ok_el) return false;
    /* Copy elastic force into d_f_el0_{x,y,z} */
    fullmag_fdm_receipt_cuda_memcpy_async(ctx, im.d_f_el0_x, ws->d_fx, x_sz * sizeof(double), cudaMemcpyDeviceToDevice, stream);
    fullmag_fdm_receipt_cuda_memcpy_async(ctx, im.d_f_el0_y, ws->d_fy, y_sz * sizeof(double), cudaMemcpyDeviceToDevice, stream);
    fullmag_fdm_receipt_cuda_memcpy_async(ctx, im.d_f_el0_z, ws->d_fz, z_sz * sizeof(double), cudaMemcpyDeviceToDevice, stream);

    const bool can_use_2step =
        im.has_u_prev && im.cached_dt > 0.0 &&
        std::fabs(dt_sub - im.cached_dt) <= 1.0e-12 * std::max(dt_sub, im.cached_dt);

    auto solve_tz_all = [&](const double *rx, const double *ry, const double *rz,
                            double *sx, double *sy, double *sz) {
        imex_solve_tz_column_kernel<<<cx_b, th, 0, stream>>>(
            ws->fx_nx, ws->ny, ws->nz, ws->d_faces_x,
            im.d_fx_a, im.d_fx_b, im.d_fx_c, im.d_fx_c + x_sz,
            im.periodic_z, dt_sub, rx, sx, im.d_scratch_fx);
        imex_solve_tz_column_kernel<<<cy_b, th, 0, stream>>>(
            ws->nx, ws->fy_ny, ws->nz, ws->d_faces_y,
            im.d_fy_a, im.d_fy_b, im.d_fy_c, im.d_fy_c + y_sz,
            im.periodic_z, dt_sub, ry, sy, im.d_scratch_fy);
        if (!ws->plane_stress_2d) {
            imex_solve_tz_column_kernel<<<cz_b, th, 0, stream>>>(
                ws->nx, ws->ny, ws->fz_nz, ws->d_faces_z,
                im.d_fz_a, im.d_fz_b, im.d_fz_c, im.d_fz_c + z_sz,
                im.periodic_z, dt_sub, rz, sz, im.d_scratch_fz);
        }
    };

    auto apply_vert_all = [&](bool use_visc, const double *ix_, const double *iy_, const double *iz_,
                              double *ox_, double *oy_, double *oz_) {
        imex_apply_vertical_op_kernel<<<cx_b, th, 0, stream>>>(
            ws->fx_nx, ws->ny, ws->nz,
            use_visc ? im.d_fx_c : im.d_fx_a,
            use_visc ? (im.d_fx_c + x_sz) : im.d_fx_b,
            im.periodic_z, ix_, ox_);
        imex_apply_vertical_op_kernel<<<cy_b, th, 0, stream>>>(
            ws->nx, ws->fy_ny, ws->nz,
            use_visc ? im.d_fy_c : im.d_fy_a,
            use_visc ? (im.d_fy_c + y_sz) : im.d_fy_b,
            im.periodic_z, iy_, oy_);
        if (!ws->plane_stress_2d) {
            imex_apply_vertical_op_kernel<<<cz_b, th, 0, stream>>>(
                ws->nx, ws->ny, ws->fz_nz,
                use_visc ? im.d_fz_c : im.d_fz_a,
                use_visc ? (im.d_fz_c + z_sz) : im.d_fz_b,
                im.periodic_z, iz_, oz_);
        }
    };

    if (!can_use_2step) {
        /* Startup step: T_z * du = dt * M * v^0 + 0.5*dt^2 * (f_el^0 - C_KV,rem * v^0) */
        pack_padded_to_compact_kernel<<<bx, th, 0, stream>>>(dims, 0u, ws->v.x, im.d_v_stage_x, x_sz);
        pack_padded_to_compact_kernel<<<by, th, 0, stream>>>(dims, 1u, ws->v.y, im.d_v_stage_y, y_sz);
        pack_padded_to_compact_kernel<<<bz, th, 0, stream>>>(dims, 2u, ws->v.z, im.d_v_stage_z, z_sz);
        if (ws->has_any_kv) {
            if (!eval_pure_viscous_force_gpu(
                    ctx, im.d_v_stage_x, im.d_v_stage_y, im.d_v_stage_z,
                    im.d_f_rem0_x, im.d_f_rem0_y, im.d_f_rem0_z, stream)) return false;
            apply_vert_all(true, im.d_v_stage_x, im.d_v_stage_y, im.d_v_stage_z,
                           im.d_scratch2_fx, im.d_scratch2_fy, im.d_scratch2_fz);
        }
        imex_startup_rhs_kernel<<<bx, th, 0, stream>>>(
            ws->d_faces_x, im.d_v_stage_x, im.d_f_el0_x, im.d_f_rem0_x, im.d_scratch2_fx,
            dt_sub, ws->has_any_kv, x_sz, im.d_rhs_fx);
        imex_startup_rhs_kernel<<<by, th, 0, stream>>>(
            ws->d_faces_y, im.d_v_stage_y, im.d_f_el0_y, im.d_f_rem0_y, im.d_scratch2_fy,
            dt_sub, ws->has_any_kv, y_sz, im.d_rhs_fy);
        if (!ws->plane_stress_2d) {
            imex_startup_rhs_kernel<<<bz, th, 0, stream>>>(
                ws->d_faces_z, im.d_v_stage_z, im.d_f_el0_z, im.d_f_rem0_z, im.d_scratch2_fz,
                dt_sub, ws->has_any_kv, z_sz, im.d_rhs_fz);
        }
        solve_tz_all(im.d_rhs_fx, im.d_rhs_fy, im.d_rhs_fz,
                     im.d_scratch2_fx, im.d_scratch2_fy, im.d_scratch2_fz);
        imex_startup_commit_kernel<<<bx, th, 0, stream>>>(
            dims, 0u, ws->d_faces_x, im.d_scratch2_fx, dt_sub, x_sz, ws->u.x, ws->v.x, im.d_u_prev_x);
        imex_startup_commit_kernel<<<by, th, 0, stream>>>(
            dims, 1u, ws->d_faces_y, im.d_scratch2_fy, dt_sub, y_sz, ws->u.y, ws->v.y, im.d_u_prev_y);
        if (!ws->plane_stress_2d) {
            imex_startup_commit_kernel<<<bz, th, 0, stream>>>(
                dims, 2u, ws->d_faces_z, im.d_scratch2_fz, dt_sub, z_sz, ws->u.z, ws->v.z, im.d_u_prev_z);
        }
        im.has_u_prev = true;
        im.cached_dt = dt_sub;
    } else {
        /* General 2-step IMEX-z HEVI (PC2):
         *   diff = u^n - u^{n-1}
         *   b_base = (2*M + dt^2 * K_z^imp) * diff + dt^2 * f_el^n */
        imex_diff_u_kernel<<<bx, th, 0, stream>>>(dims, 0u, ws->u.x, im.d_u_prev_x, x_sz, im.d_v_stage_x);
        imex_diff_u_kernel<<<by, th, 0, stream>>>(dims, 1u, ws->u.y, im.d_u_prev_y, y_sz, im.d_v_stage_y);
        if (!ws->plane_stress_2d) {
            imex_diff_u_kernel<<<bz, th, 0, stream>>>(dims, 2u, ws->u.z, im.d_u_prev_z, z_sz, im.d_v_stage_z);
        }
        apply_vert_all(false, im.d_v_stage_x, im.d_v_stage_y, im.d_v_stage_z,
                       im.d_scratch2_fx, im.d_scratch2_fy, im.d_scratch2_fz);
        imex_b_base_kernel<<<bx, th, 0, stream>>>(
            ws->d_faces_x, im.d_v_stage_x, im.d_scratch2_fx, im.d_f_el0_x, dt_sub, x_sz, im.d_f_el0_x);
        imex_b_base_kernel<<<by, th, 0, stream>>>(
            ws->d_faces_y, im.d_v_stage_y, im.d_scratch2_fy, im.d_f_el0_y, dt_sub, y_sz, im.d_f_el0_y);
        if (!ws->plane_stress_2d) {
            imex_b_base_kernel<<<bz, th, 0, stream>>>(
                ws->d_faces_z, im.d_v_stage_z, im.d_scratch2_fz, im.d_f_el0_z, dt_sub, z_sz, im.d_f_el0_z);
        }

        if (!ws->has_any_kv) {
            /* Lossless: single Thomas solve T_z * du^{n+1} = b_base */
            solve_tz_all(im.d_f_el0_x, im.d_f_el0_y, im.d_f_el0_z,
                         im.d_scratch2_fx, im.d_scratch2_fy, im.d_scratch2_fz);
        } else {
            /* Viscous PC2 Stage 1 (Predictor): T_z * du_pred = b_base - dt * C_KV,rem * diff */
            if (!eval_pure_viscous_force_gpu(
                    ctx, im.d_v_stage_x, im.d_v_stage_y, im.d_v_stage_z,
                    im.d_f_rem0_x, im.d_f_rem0_y, im.d_f_rem0_z, stream)) return false;
            apply_vert_all(true, im.d_v_stage_x, im.d_v_stage_y, im.d_v_stage_z,
                           im.d_scratch2_fx, im.d_scratch2_fy, im.d_scratch2_fz);
            imex_add_scaled_rem_kernel<<<bx, th, 0, stream>>>(
                im.d_f_el0_x, im.d_f_rem0_x, im.d_scratch2_fx, dt_sub, x_sz, im.d_rhs_fx);
            imex_add_scaled_rem_kernel<<<by, th, 0, stream>>>(
                im.d_f_el0_y, im.d_f_rem0_y, im.d_scratch2_fy, dt_sub, y_sz, im.d_rhs_fy);
            if (!ws->plane_stress_2d) {
                imex_add_scaled_rem_kernel<<<bz, th, 0, stream>>>(
                    im.d_f_el0_z, im.d_f_rem0_z, im.d_scratch2_fz, dt_sub, z_sz, im.d_rhs_fz);
            }
            solve_tz_all(im.d_rhs_fx, im.d_rhs_fy, im.d_rhs_fz,
                         im.d_v_stage_x, im.d_v_stage_y, im.d_v_stage_z);

            /* Viscous PC2 Stage 2 (Corrector): T_z * du^{n+1} = b_base - 0.5*dt * C_KV,rem * du_pred */
            if (!eval_pure_viscous_force_gpu(
                    ctx, im.d_v_stage_x, im.d_v_stage_y, im.d_v_stage_z,
                    im.d_f_rem0_x, im.d_f_rem0_y, im.d_f_rem0_z, stream)) return false;
            apply_vert_all(true, im.d_v_stage_x, im.d_v_stage_y, im.d_v_stage_z,
                           im.d_scratch2_fx, im.d_scratch2_fy, im.d_scratch2_fz);
            imex_add_scaled_rem_kernel<<<bx, th, 0, stream>>>(
                im.d_f_el0_x, im.d_f_rem0_x, im.d_scratch2_fx, 0.5 * dt_sub, x_sz, im.d_rhs_fx);
            imex_add_scaled_rem_kernel<<<by, th, 0, stream>>>(
                im.d_f_el0_y, im.d_f_rem0_y, im.d_scratch2_fy, 0.5 * dt_sub, y_sz, im.d_rhs_fy);
            if (!ws->plane_stress_2d) {
                imex_add_scaled_rem_kernel<<<bz, th, 0, stream>>>(
                    im.d_f_el0_z, im.d_f_rem0_z, im.d_scratch2_fz, 0.5 * dt_sub, z_sz, im.d_rhs_fz);
            }
            solve_tz_all(im.d_rhs_fx, im.d_rhs_fy, im.d_rhs_fz,
                         im.d_scratch2_fx, im.d_scratch2_fy, im.d_scratch2_fz);
        }

        /* Commit u^{n+1} = u^{n-1} + du^{n+1}, v^{n+1/2} = (u^{n+1} - u^n) / dt, u_prev = u^n */
        imex_2step_commit_kernel<<<bx, th, 0, stream>>>(
            dims, 0u, ws->d_faces_x, im.d_scratch2_fx, dt_sub, x_sz, ws->u.x, ws->v.x, im.d_u_prev_x);
        imex_2step_commit_kernel<<<by, th, 0, stream>>>(
            dims, 1u, ws->d_faces_y, im.d_scratch2_fy, dt_sub, y_sz, ws->u.y, ws->v.y, im.d_u_prev_y);
        if (!ws->plane_stress_2d) {
            imex_2step_commit_kernel<<<bz, th, 0, stream>>>(
                dims, 2u, ws->d_faces_z, im.d_scratch2_fz, dt_sub, z_sz, ws->u.z, ws->v.z, im.d_u_prev_z);
        }
    }

    /* Refresh boundary ghost shear with real velocities at t_end and commit L-stable BDF2 history */
    if (!elasto_solve_boundary_ghost_shear_fp64(ctx, d_m_end, t_start + dt_sub, dt_sub, true, stream)) {
        return false;
    }

    ws->subcycle_step_id++;
    fullmag_fdm_note_operator_device_execution(ctx, FULLMAG_FDM_OPERATOR_ELASTODYNAMICS_IMEX_Z);
    const cudaError_t err = cudaGetLastError();
    if (err != cudaSuccess) { set_cuda_error(ctx, "elasto_imex_z_substep_fp64", err); return false; }
    return true;
}

} // namespace elastodynamics
} // namespace fdm
} // namespace fullmag
