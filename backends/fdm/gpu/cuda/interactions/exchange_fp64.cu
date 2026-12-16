/*
 * exchange_fp64.cu — GPU double-precision exchange field and energy kernels.
 *
 * Matches CPU reference semantics from fullmag-engine:
 *   - 6-point Laplacian stencil
 *   - Clamped-neighbor Neumann boundary conditions for void/inactive
 *   - Per-connection A_f (note 0104, material-fdm-connection-coefficient):
 *     A_xp = face_xp[i], A_xm = face_xp[xm(i)], same for y and z
 *   - prefactor = 2 / (μ₀ · Ms_i), Ms_i from ms_field when present
 *   - Energy: forward-neighbor pair sum: A_f · V · |Δm|² / Δx²
 */

#include "context.hpp"

#include <cuda_runtime.h>
#include <cmath>
#include <cstdio>
namespace fullmag {
namespace fdm {

extern double reduce_exchange_energy_fp64(Context &ctx);
extern void set_cuda_error(Context &ctx, const char *operation, cudaError_t err);

/* ── Exchange field kernel ── */

// Periodic-aware neighbor index: wraps or clamps depending on PBC flag.
__device__ __forceinline__ int pbc_neighbor(int coord, int dim, int stride, int idx, int delta, bool periodic) {
    int nc = coord + delta;
    if (periodic) {
        nc = ((nc % dim) + dim) % dim; // mod with sign fix
        return idx + (nc - coord) * stride;
    } else {
        if (nc < 0 || nc >= dim) return idx; // clamp = Neumann
        return idx + delta * stride;
    }
}

__global__ void exchange_field_fp64_kernel(
    const double * __restrict__ mx,
    const double * __restrict__ my,
    const double * __restrict__ mz,
    const uint8_t * __restrict__ active_mask,
    const double * __restrict__ face_xp,
    const double * __restrict__ face_yp,
    const double * __restrict__ face_zp,
    const double * __restrict__ ms_field,
    double * __restrict__ hx,
    double * __restrict__ hy,
    double * __restrict__ hz,
    int nx, int ny, int nz,
    int has_active_mask,
    int has_faces,
    double inv_dx2, double inv_dy2, double inv_dz2,
    double prefactor,
    double inv_mu0_ms,
    double two_over_mu0,
    double two_a_over_mu0,
    bool periodic_x, bool periodic_y, bool periodic_z)
{
    int idx = blockIdx.x * blockDim.x + threadIdx.x;
    int total = nx * ny * nz;
    if (idx >= total) return;

    // 3D coordinates from flat index (row-major: z * ny*nx + y * nx + x)
    int z = idx / (ny * nx);
    int rem = idx - z * ny * nx;
    int y = rem / nx;
    int x = rem - y * nx;

    if ((has_active_mask && active_mask[idx] == 0) ||
        (ms_field != nullptr && ms_field[idx] <= 0.0)) {
        hx[idx] = 0.0;
        hy[idx] = 0.0;
        hz[idx] = 0.0;
        return;
    }

    // Periodic-aware neighbor indices (wraps at boundaries if PBC enabled,
    // otherwise clamped-neighbor Neumann BC).
    int xm = pbc_neighbor(x, nx, 1, idx, -1, periodic_x);
    int xp = pbc_neighbor(x, nx, 1, idx, +1, periodic_x);
    int ym = pbc_neighbor(y, ny, nx, idx, -1, periodic_y);
    int yp = pbc_neighbor(y, ny, nx, idx, +1, periodic_y);
    int zm = pbc_neighbor(z, nz, nx * ny, idx, -1, periodic_z);
    int zp = pbc_neighbor(z, nz, nx * ny, idx, +1, periodic_z);

    if (has_active_mask) {
        if (active_mask[xm] == 0) xm = idx;
        if (active_mask[xp] == 0) xp = idx;
        if (active_mask[ym] == 0) ym = idx;
        if (active_mask[yp] == 0) yp = idx;
        if (active_mask[zm] == 0) zm = idx;
        if (active_mask[zp] == 0) zp = idx;
    }

    double cx = mx[idx], cy = my[idx], cz = mz[idx];

    if (has_faces) {
        // Per-connection coefficients; the -axis coefficient is the +axis
        // entry of the lower neighbour. A clamped boundary or inactive
        // neighbour (index == idx) contributes (m_i - m_i) = 0.
        double A_xm = face_xp[xm];
        double A_xp = face_xp[idx];
        double A_ym = face_yp[ym];
        double A_yp = face_yp[idx];
        double A_zm = face_zp[zm];
        double A_zp = face_zp[idx];

        double ex = A_xp * (mx[xp] - cx) * inv_dx2 + A_xm * (mx[xm] - cx) * inv_dx2
                  + A_yp * (mx[yp] - cx) * inv_dy2 + A_ym * (mx[ym] - cx) * inv_dy2
                  + A_zp * (mx[zp] - cx) * inv_dz2 + A_zm * (mx[zm] - cx) * inv_dz2;

        double ey = A_xp * (my[xp] - cy) * inv_dx2 + A_xm * (my[xm] - cy) * inv_dx2
                  + A_yp * (my[yp] - cy) * inv_dy2 + A_ym * (my[ym] - cy) * inv_dy2
                  + A_zp * (my[zp] - cy) * inv_dz2 + A_zm * (my[zm] - cy) * inv_dz2;

        double ez = A_xp * (mz[xp] - cz) * inv_dx2 + A_xm * (mz[xm] - cz) * inv_dx2
                  + A_yp * (mz[yp] - cz) * inv_dy2 + A_ym * (mz[ym] - cz) * inv_dy2
                  + A_zp * (mz[zp] - cz) * inv_dz2 + A_zm * (mz[zm] - cz) * inv_dz2;

        const double scale = ms_field ? two_over_mu0 / ms_field[idx] : inv_mu0_ms;
        hx[idx] = scale * ex;
        hy[idx] = scale * ey;
        hz[idx] = scale * ez;
    } else {
        // Fast path: uniform A, classic Laplacian
        double lap_x = (mx[xp] - 2.0 * cx + mx[xm]) * inv_dx2
                     + (mx[yp] - 2.0 * cx + mx[ym]) * inv_dy2
                     + (mx[zp] - 2.0 * cx + mx[zm]) * inv_dz2;

        double lap_y = (my[xp] - 2.0 * cy + my[xm]) * inv_dx2
                     + (my[yp] - 2.0 * cy + my[ym]) * inv_dy2
                     + (my[zp] - 2.0 * cy + my[zm]) * inv_dz2;

        double lap_z = (mz[xp] - 2.0 * cz + mz[xm]) * inv_dx2
                     + (mz[yp] - 2.0 * cz + mz[ym]) * inv_dy2
                     + (mz[zp] - 2.0 * cz + mz[zm]) * inv_dz2;

        const double scale = ms_field ? two_a_over_mu0 / ms_field[idx] : prefactor;
        hx[idx] = scale * lap_x;
        hy[idx] = scale * lap_y;
        hz[idx] = scale * lap_z;
    }
}

/* ── Conservative 18-neighbor curvilinear vdW anisotropic exchange kernel (FP64) ── */

__device__ __forceinline__ int vdw_step_neighbor_fp64(
    int x, int y, int z,
    int sx, int sy, int sz,
    int nx, int ny, int nz,
    int periodic_x, int periodic_y, int periodic_z,
    const uint8_t * __restrict__ active_mask,
    int has_active_mask)
{
    int tx = x + sx;
    if (periodic_x) {
        tx = ((tx % nx) + nx) % nx;
    } else if (tx < 0 || tx >= nx) {
        return -1;
    }
    int ty = y + sy;
    if (periodic_y) {
        ty = ((ty % ny) + ny) % ny;
    } else if (ty < 0 || ty >= ny) {
        return -1;
    }
    int tz = z + sz;
    if (periodic_z) {
        tz = ((tz % nz) + nz) % nz;
    } else if (tz < 0 || tz >= nz) {
        return -1;
    }
    const int nb = (tz * ny + ty) * nx + tx;
    if (has_active_mask && active_mask[nb] == 0) return -1;
    return nb;
}

__device__ __forceinline__ void vdw_tensor_at_fp64(
    int idx,
    const double * __restrict__ a_par_field,
    double a_par_scalar,
    const double * __restrict__ a_perp_field,
    int has_a_perp_scalar,
    double a_perp_scalar,
    const double * __restrict__ norm_x,
    const double * __restrict__ norm_y,
    const double * __restrict__ norm_z,
    double unx, double uny, double unz,
    double A_out[3][3])
{
    const double a_par = a_par_field ? a_par_field[idx] : a_par_scalar;
    const double a_perp = a_perp_field
        ? a_perp_field[idx]
        : (has_a_perp_scalar ? a_perp_scalar : a_par);
    const double n0 = norm_x ? norm_x[idx] : unx;
    const double n1 = norm_y ? norm_y[idx] : uny;
    const double n2 = norm_z ? norm_z[idx] : unz;
    const double diff = a_perp - a_par;
    A_out[0][0] = a_par + diff * n0 * n0;
    A_out[0][1] = diff * n0 * n1;
    A_out[0][2] = diff * n0 * n2;
    A_out[1][0] = A_out[0][1];
    A_out[1][1] = a_par + diff * n1 * n1;
    A_out[1][2] = diff * n1 * n2;
    A_out[2][0] = A_out[0][2];
    A_out[2][1] = A_out[1][2];
    A_out[2][2] = a_par + diff * n2 * n2;
}

__device__ __forceinline__ double vdw_axial_weight_per_vol_fp64(
    const double A_ten[3][3],
    const double deltas[3],
    int axis)
{
    double coeff = A_ten[axis][axis];
    for (int other = 0; other < 3; ++other) {
        if (other != axis) {
            coeff -= fabs(A_ten[axis][other]) * (deltas[axis] / deltas[other]);
        }
    }
    return coeff / (deltas[axis] * deltas[axis]);
}

__global__ void vdw_exchange_field_fp64_kernel(
    const double * __restrict__ mx,
    const double * __restrict__ my,
    const double * __restrict__ mz,
    const uint8_t * __restrict__ active_mask,
    const double * __restrict__ ms_field,
    const double * __restrict__ a_par_field,
    const double * __restrict__ a_perp_field,
    const double * __restrict__ norm_x,
    const double * __restrict__ norm_y,
    const double * __restrict__ norm_z,
    double * __restrict__ hx,
    double * __restrict__ hy,
    double * __restrict__ hz,
    int nx, int ny, int nz,
    int has_active_mask,
    double ms_scalar,
    double a_par_scalar,
    int has_a_perp_scalar,
    double a_perp_scalar,
    double unx, double uny, double unz,
    double dx, double dy, double dz,
    int periodic_x, int periodic_y, int periodic_z)
{
    const int idx = blockIdx.x * blockDim.x + threadIdx.x;
    const int total = nx * ny * nz;
    if (idx >= total) return;

    const double ms_i = ms_field ? ms_field[idx] : ms_scalar;
    if ((has_active_mask && active_mask[idx] == 0) || ms_i <= 0.0) {
        hx[idx] = 0.0;
        hy[idx] = 0.0;
        hz[idx] = 0.0;
        return;
    }

    const int z = idx / (ny * nx);
    const int rem = idx - z * ny * nx;
    const int y = rem / nx;
    const int x = rem - y * nx;

    const double deltas[3] = {dx, dy, dz};
    const double cx = mx[idx];
    const double cy = my[idx];
    const double cz = mz[idx];

    double A_i[3][3];
    vdw_tensor_at_fp64(
        idx, a_par_field, a_par_scalar, a_perp_field, has_a_perp_scalar, a_perp_scalar,
        norm_x, norm_y, norm_z, unx, uny, unz, A_i);

    double sx_acc = 0.0, sy_acc = 0.0, sz_acc = 0.0;

    // 6 axial bonds
    const int axial_axes[6] = {0, 0, 1, 1, 2, 2};
    const int axial_dx[6]   = {1, -1, 0, 0, 0, 0};
    const int axial_dy[6]   = {0, 0, 1, -1, 0, 0};
    const int axial_dz[6]   = {0, 0, 0, 0, 1, -1};
    for (int k = 0; k < 6; ++k) {
        const int nb = vdw_step_neighbor_fp64(
            x, y, z, axial_dx[k], axial_dy[k], axial_dz[k],
            nx, ny, nz, periodic_x, periodic_y, periodic_z,
            active_mask, has_active_mask);
        if (nb < 0 || nb == idx) continue;
        double A_j[3][3];
        vdw_tensor_at_fp64(
            nb, a_par_field, a_par_scalar, a_perp_field, has_a_perp_scalar, a_perp_scalar,
            norm_x, norm_y, norm_z, unx, uny, unz, A_j);
        const int ax = axial_axes[k];
        const double g_bond = 0.5 * (
            vdw_axial_weight_per_vol_fp64(A_i, deltas, ax) +
            vdw_axial_weight_per_vol_fp64(A_j, deltas, ax));
        if (g_bond == 0.0) continue;
        sx_acc += g_bond * (mx[nb] - cx);
        sy_acc += g_bond * (my[nb] - cy);
        sz_acc += g_bond * (mz[nb] - cz);
    }

    // 12 face-diagonal bonds across planes (0,1), (0,2), (1,2)
    const int diag_a[12]    = {0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1};
    const int diag_b[12]    = {1, 1, 1, 1, 2, 2, 2, 2, 2, 2, 2, 2};
    const int diag_dx[12]   = {1, -1, 1, -1, 1, -1, 1, -1, 0, 0, 0, 0};
    const int diag_dy[12]   = {1, -1, -1, 1, 0, 0, 0, 0, 1, -1, 1, -1};
    const int diag_dz[12]   = {0, 0, 0, 0, 1, -1, -1, 1, 1, -1, -1, 1};
    const double diag_s[12] = {1.0, 1.0, -1.0, -1.0, 1.0, 1.0, -1.0, -1.0, 1.0, 1.0, -1.0, -1.0};
    for (int k = 0; k < 12; ++k) {
        const int nb = vdw_step_neighbor_fp64(
            x, y, z, diag_dx[k], diag_dy[k], diag_dz[k],
            nx, ny, nz, periodic_x, periodic_y, periodic_z,
            active_mask, has_active_mask);
        if (nb < 0 || nb == idx) continue;
        const int a = diag_a[k];
        const int b = diag_b[k];
        const double sign_want = diag_s[k];
        const double a_ab_i = A_i[a][b];
        double A_j[3][3];
        vdw_tensor_at_fp64(
            nb, a_par_field, a_par_scalar, a_perp_field, has_a_perp_scalar, a_perp_scalar,
            norm_x, norm_y, norm_z, unx, uny, unz, A_j);
        const double a_ab_j = A_j[a][b];
        const double inv_area = 1.0 / (deltas[a] * deltas[b]);
        const double wi = (a_ab_i * sign_want > 0.0) ? (fabs(a_ab_i) * inv_area) : 0.0;
        const double wj = (a_ab_j * sign_want > 0.0) ? (fabs(a_ab_j) * inv_area) : 0.0;
        const double g_diag = 0.5 * (wi + wj);
        if (g_diag == 0.0) continue;
        sx_acc += g_diag * (mx[nb] - cx);
        sy_acc += g_diag * (my[nb] - cy);
        sz_acc += g_diag * (mz[nb] - cz);
    }

    const double MU0 = 4.0 * kFullmagPi * 1e-7;
    const double scale = 2.0 / (MU0 * ms_i);
    hx[idx] = scale * sx_acc;
    hy[idx] = scale * sy_acc;
    hz[idx] = scale * sz_acc;
}

/* ── Host-side launch wrappers ── */

static const int BLOCK_SIZE = 256;

// T0/T1 boundary-corrected exchange kernels (defined in separate .cu files)
extern "C" __global__ void exchange_field_t0_fp64_kernel(
    double *, double *, double *,
    const double *, const double *, const double *,
    const double *,
    const double *, const double *, const double *, const double *,
    const double *, const double *,
    const double *, const double *, const double *,
    const double *,
    const uint8_t *, int,
    double, double, double, double, double, double,
    uint32_t, uint32_t, uint32_t,
    int, int, int);

extern "C" __global__ void exchange_field_t1_fp64_kernel(
    double *, double *, double *,
    const double *, const double *, const double *,
    const double *,
    const double *, const double *, const double *, const double *,
    const double *, const double *,
    const double *, const double *, const double *,
    double, double, double, double, double, double, double,
    uint32_t, uint32_t, uint32_t);

void launch_exchange_field_fp64(Context &ctx, cudaStream_t stream) {
    // ── Conservative 18-neighbor curvilinear vdW anisotropic exchange (FP64) ──
    if (ctx.has_vdw_exchange) {
        const int n = static_cast<int>(ctx.cell_count);
        const int grid = (n + BLOCK_SIZE - 1) / BLOCK_SIZE;
        const double *nx_ptr = ctx.vdw_normal_x;
        const double *ny_ptr = ctx.vdw_normal_y;
        const double *nz_ptr = ctx.vdw_normal_z;
        double unx = ctx.vdw_uniform_normal[0];
        double uny = ctx.vdw_uniform_normal[1];
        double unz = ctx.vdw_uniform_normal[2];
        if (nx_ptr == nullptr && !ctx.vdw_has_uniform_normal) {
            if (ctx.anisotropy_axis_x != nullptr) {
                nx_ptr = ctx.anisotropy_axis_x;
                ny_ptr = ctx.anisotropy_axis_y;
                nz_ptr = ctx.anisotropy_axis_z;
            } else if (ctx.has_curvilinear_dmi) {
                unx = ctx.dmi_interface_normal[0];
                uny = ctx.dmi_interface_normal[1];
                unz = ctx.dmi_interface_normal[2];
            } else if (ctx.has_uniaxial_anisotropy) {
                const double nrm = std::sqrt(
                    ctx.anisU[0] * ctx.anisU[0] +
                    ctx.anisU[1] * ctx.anisU[1] +
                    ctx.anisU[2] * ctx.anisU[2]);
                if (nrm > 1e-12) {
                    unx = ctx.anisU[0] / nrm;
                    uny = ctx.anisU[1] / nrm;
                    unz = ctx.anisU[2] / nrm;
                }
            }
        }
        vdw_exchange_field_fp64_kernel<<<grid, BLOCK_SIZE, 0, stream>>>(
            static_cast<const double*>(ctx.m.x),
            static_cast<const double*>(ctx.m.y),
            static_cast<const double*>(ctx.m.z),
            ctx.active_mask,
            ctx.ms_field,
            ctx.vdw_a_par_field,
            ctx.vdw_a_perp_field,
            nx_ptr, ny_ptr, nz_ptr,
            static_cast<double*>(ctx.h_ex.x),
            static_cast<double*>(ctx.h_ex.y),
            static_cast<double*>(ctx.h_ex.z),
            static_cast<int>(ctx.nx),
            static_cast<int>(ctx.ny),
            static_cast<int>(ctx.nz),
            ctx.has_active_mask ? 1 : 0,
            ctx.Ms,
            ctx.A,
            ctx.vdw_has_a_perp_scalar ? 1 : 0,
            ctx.vdw_a_perp_scalar,
            unx, uny, unz,
            ctx.dx, ctx.dy, ctx.dz,
            ctx.periodic_x ? 1 : 0,
            ctx.periodic_y ? 1 : 0,
            ctx.periodic_z ? 1 : 0);
        const cudaError_t launch_error = cudaGetLastError();
        if (launch_error != cudaSuccess) {
            set_cuda_error(ctx, "launch_exchange_field_fp64(vdw)", launch_error);
            return;
        }
        fullmag_fdm_note_operator_device_execution(
            ctx, FULLMAG_FDM_OPERATOR_EXCHANGE);
        return;
    }

    // ── T0: face-link-weighted exchange ──
    if (ctx.boundary_tier == 1 && ctx.volume_fraction != nullptr
        && ctx.face_link_xp != nullptr) {
        dim3 block(8, 8, 4);
        dim3 grid_3d(
            (ctx.nx + block.x - 1) / block.x,
            (ctx.ny + block.y - 1) / block.y,
            (ctx.nz + block.z - 1) / block.z);
        double inv_dx2 = 1.0 / (ctx.dx * ctx.dx);
        double inv_dy2 = 1.0 / (ctx.dy * ctx.dy);
        double inv_dz2 = 1.0 / (ctx.dz * ctx.dz);
        exchange_field_t0_fp64_kernel<<<grid_3d, block, 0, stream>>>(
            static_cast<double*>(ctx.h_ex.x),
            static_cast<double*>(ctx.h_ex.y),
            static_cast<double*>(ctx.h_ex.z),
            static_cast<const double*>(ctx.m.x),
            static_cast<const double*>(ctx.m.y),
            static_cast<const double*>(ctx.m.z),
            ctx.volume_fraction,
            ctx.face_link_xp, ctx.face_link_xm,
            ctx.face_link_yp, ctx.face_link_ym,
            ctx.face_link_zp, ctx.face_link_zm,
            ctx.exchange_face_xp, ctx.exchange_face_yp, ctx.exchange_face_zp,
            ctx.ms_field,
            ctx.active_mask, ctx.has_active_mask ? 1 : 0,
            ctx.Ms, ctx.A,
            inv_dx2, inv_dy2, inv_dz2,
            ctx.phi_floor,
            ctx.nx, ctx.ny, ctx.nz,
            ctx.periodic_x ? 1 : 0,
            ctx.periodic_y ? 1 : 0,
            ctx.periodic_z ? 1 : 0);
        const cudaError_t launch_error = cudaGetLastError();
        if (launch_error != cudaSuccess) {
            set_cuda_error(ctx, "launch_exchange_field_fp64(t0)", launch_error);
            return;
        }
        fullmag_fdm_note_operator_device_execution(
            ctx, FULLMAG_FDM_OPERATOR_EXCHANGE);
        fullmag_fdm_note_operator_device_execution(
            ctx, FULLMAG_FDM_OPERATOR_BOUNDARY_CORRECTION);
        return;
    }

    // ── T1: ECB/García boundary stencil ──
    if (ctx.boundary_tier >= 2 && ctx.volume_fraction != nullptr
        && ctx.delta_xp != nullptr) {
        dim3 block(8, 8, 4);
        dim3 grid_3d(
            (ctx.nx + block.x - 1) / block.x,
            (ctx.ny + block.y - 1) / block.y,
            (ctx.nz + block.z - 1) / block.z);
        exchange_field_t1_fp64_kernel<<<grid_3d, block, 0, stream>>>(
            static_cast<double*>(ctx.h_ex.x),
            static_cast<double*>(ctx.h_ex.y),
            static_cast<double*>(ctx.h_ex.z),
            static_cast<const double*>(ctx.m.x),
            static_cast<const double*>(ctx.m.y),
            static_cast<const double*>(ctx.m.z),
            ctx.volume_fraction,
            ctx.delta_xp, ctx.delta_xm,
            ctx.delta_yp, ctx.delta_ym,
            ctx.delta_zp, ctx.delta_zm,
            ctx.exchange_face_xp, ctx.exchange_face_yp, ctx.exchange_face_zp,
            ctx.Ms, ctx.A,
            ctx.dx, ctx.dy, ctx.dz,
            ctx.delta_min,
            ctx.phi_floor,
            ctx.nx, ctx.ny, ctx.nz);
        const cudaError_t launch_error = cudaGetLastError();
        if (launch_error != cudaSuccess) {
            set_cuda_error(ctx, "launch_exchange_field_fp64(t1)", launch_error);
            return;
        }
        fullmag_fdm_note_operator_device_execution(
            ctx, FULLMAG_FDM_OPERATOR_EXCHANGE);
        fullmag_fdm_note_operator_device_execution(
            ctx, FULLMAG_FDM_OPERATOR_BOUNDARY_CORRECTION);
        return;
    }

    // ── Standard binary-mask exchange (no boundary correction) ──
    int n = static_cast<int>(ctx.cell_count);
    int grid = (n + BLOCK_SIZE - 1) / BLOCK_SIZE;

    double MU0 = 4.0 * kFullmagPi * 1e-7;
    double prefactor = 2.0 * ctx.A / (MU0 * ctx.Ms);
    double inv_mu0_ms = 2.0 / (MU0 * ctx.Ms);
    double inv_dx2 = 1.0 / (ctx.dx * ctx.dx);
    double inv_dy2 = 1.0 / (ctx.dy * ctx.dy);
    double inv_dz2 = 1.0 / (ctx.dz * ctx.dz);

    exchange_field_fp64_kernel<<<grid, BLOCK_SIZE, 0, stream>>>(
        static_cast<const double*>(ctx.m.x),
        static_cast<const double*>(ctx.m.y),
        static_cast<const double*>(ctx.m.z),
        ctx.active_mask,
        ctx.exchange_face_xp,
        ctx.exchange_face_yp,
        ctx.exchange_face_zp,
        ctx.ms_field,
        static_cast<double*>(ctx.h_ex.x),
        static_cast<double*>(ctx.h_ex.y),
        static_cast<double*>(ctx.h_ex.z),
        ctx.nx, ctx.ny, ctx.nz,
        ctx.has_active_mask ? 1 : 0,
        ctx.has_exchange_faces ? 1 : 0,
        inv_dx2, inv_dy2, inv_dz2,
        prefactor,
        inv_mu0_ms,
        2.0 / MU0,
        2.0 * ctx.A / MU0,
        ctx.periodic_x, ctx.periodic_y, ctx.periodic_z);
    const cudaError_t launch_error = cudaGetLastError();
    if (launch_error != cudaSuccess) {
        set_cuda_error(ctx, "launch_exchange_field_fp64", launch_error);
        return;
    }
    ++ctx.endpoint_field_cache.exchange_evaluation_count;
    fullmag_fdm_note_operator_device_execution(ctx, FULLMAG_FDM_OPERATOR_EXCHANGE);
}

void launch_exchange_field_fp64(Context &ctx) {
    launch_exchange_field_fp64(ctx, nullptr);
}

double launch_exchange_energy_fp64(Context &ctx) {
    ++ctx.endpoint_field_cache.energy_reduction_count;
    return reduce_exchange_energy_fp64(ctx);
}

} // namespace fdm
} // namespace fullmag
