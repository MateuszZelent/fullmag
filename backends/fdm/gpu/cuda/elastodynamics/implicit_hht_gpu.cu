/*
 * implicit_hht_gpu.cu — Matrix-Free GPU PCG Implicit Hilber-Hughes-Taylor
 * (`HHT-alpha`, alpha in [-1/3, 0]) Elastodynamics Integrator (`03` §3.3.B).
 *
 * Pre-allocates all acceleration and PCG scratch arrays inside `elasto_hht_init`
 * via `context_gpu_workspace_cuda_malloc` so `step_device_allocation_count == 0`.
 * Uses ONLY `fullmag_fdm_receipt_cuda_memcpy_async` for tiny scalar convergence
 * checks (`hot_loop_full_vector_d2h_bytes == 0`).
 */

#include "elastodynamics_gpu.hpp"
#include "../runtime/thermal_stream.cuh"

#include <curand_kernel.h>

#include <algorithm>
#include <cmath>
#include <cstring>

namespace fullmag {
namespace fdm {
namespace elastodynamics {

namespace {

static void set_hht_cuda_error(Context &ctx, const char *stage, cudaError_t err) {
    ctx.last_error = std::string("fdm_gpu_cuda.implicit_hht.") + stage + ": " + cudaGetErrorString(err);
}

__device__ inline double hht_philox_impulse(
    bool active, double temperature_k, uint64_t seed,
    uint32_t step_id, uint32_t kick_id, uint64_t face_global_id,
    double rayleigh_damping, double mass, double dt_sub)
{
    if (!active || temperature_k <= 0.0 || rayleigh_damping <= 0.0 || mass <= 0.0 || dt_sub <= 0.0) {
        return 0.0;
    }
    curandStatePhilox4_32_10_t st;
    curand_init(thermal_interval_key(thermal_interval_key(seed, kick_id), step_id),
                face_global_id, 0ULL, &st);
    const double z = curand_normal_double(&st);
    return sqrt(rayleigh_damping * kBoltzmann * temperature_k * dt_sub / mass) * z;
}

__global__ void hht_compute_fth_kernel(
    const DeviceFaceInfo *__restrict__ faces_x,
    const DeviceFaceInfo *__restrict__ faces_y,
    const DeviceFaceInfo *__restrict__ faces_z,
    uint64_t n_fx, uint64_t n_fy, uint64_t n_fz,
    bool plane_stress_2d,
    bool thermal_active, double temperature_k, uint64_t seed,
    uint32_t step_id, double dt,
    double *__restrict__ fth_x,
    double *__restrict__ fth_y,
    double *__restrict__ fth_z)
{
    const uint64_t i = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    const double inv_dt = (dt > 0.0) ? (1.0 / dt) : 0.0;
    if (i < n_fx) {
        const auto &info = faces_x[i];
        if (thermal_active && info.active && !info.is_dirichlet && info.mass > 0.0) {
            const double dv1 = hht_philox_impulse(true, temperature_k, seed, step_id, 1u, i, info.thermal_mass_damping, info.mass, dt);
            const double dv2 = hht_philox_impulse(true, temperature_k, seed, step_id, 2u, i, info.thermal_mass_damping, info.mass, dt);
            fth_x[i] = info.mass * inv_dt * (dv1 + dv2);
        } else {
            fth_x[i] = 0.0;
        }
    }
    if (i < n_fy) {
        const auto &info = faces_y[i];
        if (thermal_active && info.active && !info.is_dirichlet && info.mass > 0.0) {
            const double dv1 = hht_philox_impulse(true, temperature_k, seed, step_id, 1u, n_fx + i, info.thermal_mass_damping, info.mass, dt);
            const double dv2 = hht_philox_impulse(true, temperature_k, seed, step_id, 2u, n_fx + i, info.thermal_mass_damping, info.mass, dt);
            fth_y[i] = info.mass * inv_dt * (dv1 + dv2);
        } else {
            fth_y[i] = 0.0;
        }
    }
    if (i < n_fz) {
        const auto &info = faces_z[i];
        if (!plane_stress_2d && thermal_active && info.active && !info.is_dirichlet && info.mass > 0.0) {
            const double dv1 = hht_philox_impulse(true, temperature_k, seed, step_id, 1u, n_fx + n_fy + i, info.thermal_mass_damping, info.mass, dt);
            const double dv2 = hht_philox_impulse(true, temperature_k, seed, step_id, 2u, n_fx + n_fy + i, info.thermal_mass_damping, info.mass, dt);
            fth_z[i] = info.mass * inv_dt * (dv1 + dv2);
        } else {
            fth_z[i] = 0.0;
        }
    }
}

__global__ void hht_subtract_damping_and_init_accel_kernel(
    const PaddedGridDims dims,
    const DeviceFaceInfo *__restrict__ faces_x,
    const DeviceFaceInfo *__restrict__ faces_y,
    const DeviceFaceInfo *__restrict__ faces_z,
    const double *__restrict__ vx_pad,
    const double *__restrict__ vy_pad,
    const double *__restrict__ vz_pad,
    const double *__restrict__ f_in_x,
    const double *__restrict__ f_in_y,
    const double *__restrict__ f_in_z,
    uint64_t n_fx, uint64_t n_fy, uint64_t n_fz,
    bool plane_stress_2d,
    bool init_accel,
    double *__restrict__ fn_x,
    double *__restrict__ fn_y,
    double *__restrict__ fn_z,
    double *__restrict__ ax,
    double *__restrict__ ay,
    double *__restrict__ az)
{
    const uint64_t i = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (i < n_fx) {
        const auto &info = faces_x[i];
        if (info.active && !info.is_dirichlet && info.mass > 0.0) {
            const double gf = info.rayleigh_damping + info.abl_damping + info.impedance_normal / info.mass;
            const double v = vx_pad[dims.compact_fx_to_padded(static_cast<int32_t>(i))];
            const double fval = f_in_x[i] - info.mass * gf * v;
            fn_x[i] = fval;
            if (init_accel) ax[i] = fval / info.mass;
        } else {
            fn_x[i] = 0.0;
            if (init_accel) ax[i] = 0.0;
        }
    }
    if (i < n_fy) {
        const auto &info = faces_y[i];
        if (info.active && !info.is_dirichlet && info.mass > 0.0) {
            const double gf = info.rayleigh_damping + info.abl_damping + info.impedance_normal / info.mass;
            const double v = vy_pad[dims.compact_fy_to_padded(static_cast<int32_t>(i))];
            const double fval = f_in_y[i] - info.mass * gf * v;
            fn_y[i] = fval;
            if (init_accel) ay[i] = fval / info.mass;
        } else {
            fn_y[i] = 0.0;
            if (init_accel) ay[i] = 0.0;
        }
    }
    if (i < n_fz) {
        const auto &info = faces_z[i];
        if (!plane_stress_2d && info.active && !info.is_dirichlet && info.mass > 0.0) {
            const double gf = info.rayleigh_damping + info.abl_damping + info.impedance_normal / info.mass;
            const double v = vz_pad[dims.compact_fz_to_padded(static_cast<int32_t>(i))];
            const double fval = f_in_z[i] - info.mass * gf * v;
            fn_z[i] = fval;
            if (init_accel) az[i] = fval / info.mass;
        } else {
            fn_z[i] = 0.0;
            if (init_accel) az[i] = 0.0;
        }
    }
}

__global__ void hht_build_predictors_kernel(
    const PaddedGridDims dims,
    const DeviceFaceInfo *__restrict__ faces_x,
    const DeviceFaceInfo *__restrict__ faces_y,
    const DeviceFaceInfo *__restrict__ faces_z,
    const double *__restrict__ vx_pad,
    const double *__restrict__ vy_pad,
    const double *__restrict__ vz_pad,
    const double *__restrict__ ax,
    const double *__restrict__ ay,
    const double *__restrict__ az,
    const double *__restrict__ fth_x,
    const double *__restrict__ fth_y,
    const double *__restrict__ fth_z,
    uint64_t n_fx, uint64_t n_fy, uint64_t n_fz,
    bool plane_stress_2d,
    double inv_b_dt, double c_a, double c_v_v, double c_v_a,
    double *__restrict__ at_x,
    double *__restrict__ at_y,
    double *__restrict__ at_z,
    double *__restrict__ vt_x_pad,
    double *__restrict__ vt_y_pad,
    double *__restrict__ vt_z_pad)
{
    const uint64_t i = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (i < n_fx) {
        const auto &info = faces_x[i];
        const uint64_t p = dims.compact_fx_to_padded(static_cast<int32_t>(i));
        const double v = vx_pad[p];
        const double a_eff = (info.active && !info.is_dirichlet && info.mass > 0.0)
                             ? (ax[i] + fth_x[i] / info.mass) : ax[i];
        at_x[i] = -inv_b_dt * v - c_a * a_eff;
        vt_x_pad[p] = c_v_v * v + c_v_a * a_eff;
    }
    if (i < n_fy) {
        const auto &info = faces_y[i];
        const uint64_t p = dims.compact_fy_to_padded(static_cast<int32_t>(i));
        const double v = vy_pad[p];
        const double a_eff = (info.active && !info.is_dirichlet && info.mass > 0.0)
                             ? (ay[i] + fth_y[i] / info.mass) : ay[i];
        at_y[i] = -inv_b_dt * v - c_a * a_eff;
        vt_y_pad[p] = c_v_v * v + c_v_a * a_eff;
    }
    if (i < n_fz) {
        const auto &info = faces_z[i];
        const uint64_t p = dims.compact_fz_to_padded(static_cast<int32_t>(i));
        if (!plane_stress_2d) {
            const double v = vz_pad[p];
            const double a_eff = (info.active && !info.is_dirichlet && info.mass > 0.0)
                                 ? (az[i] + fth_z[i] / info.mass) : az[i];
            at_z[i] = -inv_b_dt * v - c_a * a_eff;
            vt_z_pad[p] = c_v_v * v + c_v_a * a_eff;
        } else {
            at_z[i] = 0.0;
            vt_z_pad[p] = 0.0;
        }
    }
}

__global__ void hht_assemble_rhs_and_diag_kernel(
    const PaddedGridDims dims,
    const uint8_t *__restrict__ dof_axis,
    const int32_t *__restrict__ dof_face_idx,
    const DeviceFaceInfo *__restrict__ faces_x,
    const DeviceFaceInfo *__restrict__ faces_y,
    const DeviceFaceInfo *__restrict__ faces_z,
    const uint16_t *__restrict__ mat_mask,
    const DeviceElasticMaterial *__restrict__ materials,
    const double *__restrict__ fnp1_x,
    const double *__restrict__ fnp1_y,
    const double *__restrict__ fnp1_z,
    const double *__restrict__ fn_x,
    const double *__restrict__ fn_y,
    const double *__restrict__ fn_z,
    const double *__restrict__ vt_x_pad,
    const double *__restrict__ vt_y_pad,
    const double *__restrict__ vt_z_pad,
    const double *__restrict__ at_x,
    const double *__restrict__ at_y,
    const double *__restrict__ at_z,
    const double *__restrict__ fth_x,
    const double *__restrict__ fth_y,
    const double *__restrict__ fth_z,
    uint32_t n_dof,
    double alpha, double inv_b_dt2, double c_k, double c_v,
    bool use_c_al_diag,
    const double *__restrict__ cell_p_shift,
    double *__restrict__ rhs_dof,
    double *__restrict__ diag_inv_dof)
{
    const uint32_t d = blockIdx.x * blockDim.x + threadIdx.x;
    if (d >= n_dof) return;
    const uint8_t ax = dof_axis[d];
    const int32_t f = dof_face_idx[d];
    const DeviceFaceInfo &info = (ax == 0u) ? faces_x[f] : ((ax == 1u) ? faces_y[f] : faces_z[f]);
    const double mass = info.mass;
    const double gf = (mass > 0.0) ? (info.rayleigh_damping + info.abl_damping + info.impedance_normal / mass) : 0.0;
    double f1_raw = (ax == 0u) ? fnp1_x[f] : ((ax == 1u) ? fnp1_y[f] : fnp1_z[f]);
    if (cell_p_shift != nullptr) {
        const double area = dims.vc * ((ax == 0u) ? dims.inv_dx : ((ax == 1u) ? dims.inv_dy : dims.inv_dz));
        const double sp = (info.c_plus >= 0) ? cell_p_shift[info.c_plus] : 0.0;
        const double sm = (info.c_minus >= 0) ? cell_p_shift[info.c_minus] : 0.0;
        f1_raw -= area * (sp - sm);
    }
    const double fn_val = (ax == 0u) ? fn_x[f] : ((ax == 1u) ? fn_y[f] : fn_z[f]);
    const double at_val = (ax == 0u) ? at_x[f] : ((ax == 1u) ? at_y[f] : at_z[f]);
    const double fth_val = (ax == 0u) ? fth_x[f] : ((ax == 1u) ? fth_y[f] : fth_z[f]);
    const double vt_val = (ax == 0u) ? vt_x_pad[dims.compact_fx_to_padded(f)]
                        : ((ax == 1u) ? vt_y_pad[dims.compact_fy_to_padded(f)]
                                      : vt_z_pad[dims.compact_fz_to_padded(f)]);
    const double f1 = f1_raw - mass * gf * vt_val;
    rhs_dof[d] = (1.0 + alpha) * f1 - alpha * fn_val + fth_val - mass * at_val;

    /* Approximate stiffness + KV diagonal for Jacobi preconditioner */
    double c_norm = 0.0;
    double eta_norm = 0.0;
    int cnt = 0;
    if (info.c_minus >= 0 && mat_mask[info.c_minus] != 0u) {
        const auto &m = materials[mat_mask[info.c_minus]];
        c_norm += use_c_al_diag ? m.c_al[ax][ax] : m.c_voigt[ax][ax];
        eta_norm += m.eta_voigt[ax][ax];
        cnt++;
    }
    if (info.c_plus >= 0 && mat_mask[info.c_plus] != 0u) {
        const auto &m = materials[mat_mask[info.c_plus]];
        c_norm += use_c_al_diag ? m.c_al[ax][ax] : m.c_voigt[ax][ax];
        eta_norm += m.eta_voigt[ax][ax];
        cnt++;
    }
    const double inv_h = (ax == 0u) ? dims.inv_dx : ((ax == 1u) ? dims.inv_dy : dims.inv_dz);
    const double k_diag = (cnt > 0) ? (c_norm * dims.vc * inv_h * inv_h * 1.5) : 0.0;
    const double kv_diag = (cnt > 0) ? (eta_norm * dims.vc * inv_h * inv_h * 1.5) : 0.0;
    const double diag = (inv_b_dt2 + c_v * gf) * mass + c_k * k_diag + c_v * kv_diag;
    diag_inv_dof[d] = (diag > 1.0e-30) ? (1.0 / diag) : 0.0;
}

__global__ void hht_add_mass_damping_diag_kernel(
    const uint8_t *__restrict__ dof_axis,
    const int32_t *__restrict__ dof_face_idx,
    const DeviceFaceInfo *__restrict__ faces_x,
    const DeviceFaceInfo *__restrict__ faces_y,
    const DeviceFaceInfo *__restrict__ faces_z,
    const double *__restrict__ p_dof,
    uint32_t n_dof,
    double c_k, double inv_b_dt2, double c_v,
    double *__restrict__ ap_dof)
{
    const uint32_t d = blockIdx.x * blockDim.x + threadIdx.x;
    if (d >= n_dof) return;
    const uint8_t ax = dof_axis[d];
    const int32_t f = dof_face_idx[d];
    const DeviceFaceInfo &info = (ax == 0u) ? faces_x[f] : ((ax == 1u) ? faces_y[f] : faces_z[f]);
    const double gf = (info.mass > 0.0)
                      ? (info.rayleigh_damping + info.abl_damping + info.impedance_normal / info.mass) : 0.0;
    /* ap_dof currently holds K_eff * p (elastic + K_rot). Scale by c_k + add mass + damping diagonal. */
    ap_dof[d] = c_k * ap_dof[d] + (inv_b_dt2 + c_v * gf) * info.mass * p_dof[d];
}

__global__ void hht_dot_reduce_kernel(
    const double *__restrict__ a,
    const double *__restrict__ b,
    uint32_t n,
    double *__restrict__ out_sum)
{
    __shared__ double sdata[256];
    const uint32_t i = blockIdx.x * blockDim.x + threadIdx.x;
    sdata[threadIdx.x] = (i < n) ? (a[i] * b[i]) : 0.0;
    __syncthreads();
    for (uint32_t s = 128u; s > 0u; s >>= 1u) {
        if (threadIdx.x < s) sdata[threadIdx.x] += sdata[threadIdx.x + s];
        __syncthreads();
    }
    if (threadIdx.x == 0u) atomicAdd(out_sum, sdata[0]);
}

__global__ void hht_init_pcg_kernel(
    const double *__restrict__ rhs,
    const double *__restrict__ diag_inv,
    uint32_t n,
    double *__restrict__ du,
    double *__restrict__ r,
    double *__restrict__ z,
    double *__restrict__ p)
{
    const uint32_t i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= n) return;
    const double rv = rhs[i];
    const double zv = diag_inv[i] * rv;
    du[i] = 0.0;
    r[i] = rv;
    z[i] = zv;
    p[i] = zv;
}

__global__ void hht_pcg_axpy_update_kernel(
    const double *__restrict__ p,
    const double *__restrict__ ap,
    const double *__restrict__ diag_inv,
    uint32_t n,
    double alpha_cg,
    double *__restrict__ du,
    double *__restrict__ r,
    double *__restrict__ z,
    double *__restrict__ out_r_norm2,
    double *__restrict__ out_rz_new)
{
    __shared__ double sr2[256];
    __shared__ double srz[256];
    const uint32_t i = blockIdx.x * blockDim.x + threadIdx.x;
    double r2 = 0.0, rz = 0.0;
    if (i < n) {
        du[i] += alpha_cg * p[i];
        const double rn = r[i] - alpha_cg * ap[i];
        r[i] = rn;
        const double zn = diag_inv[i] * rn;
        z[i] = zn;
        r2 = rn * rn;
        rz = rn * zn;
    }
    sr2[threadIdx.x] = r2;
    srz[threadIdx.x] = rz;
    __syncthreads();
    for (uint32_t s = 128u; s > 0u; s >>= 1u) {
        if (threadIdx.x < s) {
            sr2[threadIdx.x] += sr2[threadIdx.x + s];
            srz[threadIdx.x] += srz[threadIdx.x + s];
        }
        __syncthreads();
    }
    if (threadIdx.x == 0u) {
        atomicAdd(out_r_norm2, sr2[0]);
        atomicAdd(out_rz_new, srz[0]);
    }
}

__global__ void hht_pcg_p_update_kernel(
    const double *__restrict__ z,
    uint32_t n,
    double beta_cg,
    double *__restrict__ p)
{
    const uint32_t i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i < n) p[i] = z[i] + beta_cg * p[i];
}

__global__ void hht_commit_newmark_kernel(
    const PaddedGridDims dims,
    const DeviceFaceInfo *__restrict__ faces_x,
    const DeviceFaceInfo *__restrict__ faces_y,
    const DeviceFaceInfo *__restrict__ faces_z,
    const double *__restrict__ du_dof,
    const double *__restrict__ vt_x_pad,
    const double *__restrict__ vt_y_pad,
    const double *__restrict__ vt_z_pad,
    const double *__restrict__ at_x,
    const double *__restrict__ at_y,
    const double *__restrict__ at_z,
    const double *__restrict__ fth_x,
    const double *__restrict__ fth_y,
    const double *__restrict__ fth_z,
    uint64_t n_fx, uint64_t n_fy, uint64_t n_fz,
    bool plane_stress_2d, bool thermal_active,
    double g_over_b_dt, double inv_b_dt2,
    double *__restrict__ ux_pad,
    double *__restrict__ uy_pad,
    double *__restrict__ uz_pad,
    double *__restrict__ vx_pad,
    double *__restrict__ vy_pad,
    double *__restrict__ vz_pad,
    double *__restrict__ ax,
    double *__restrict__ ay,
    double *__restrict__ az)
{
    const uint64_t i = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (i < n_fx) {
        const auto &info = faces_x[i];
        const uint64_t p = dims.compact_fx_to_padded(static_cast<int32_t>(i));
        if (info.active && !info.is_dirichlet && info.dof_idx >= 0) {
            const double du = du_dof[info.dof_idx];
            ux_pad[p] += du;
            vx_pad[p] = vt_x_pad[p] + g_over_b_dt * du;
            double an = at_x[i] + inv_b_dt2 * du;
            if (thermal_active && info.mass > 0.0) an -= fth_x[i] / info.mass;
            ax[i] = an;
        } else if (info.active && info.is_dirichlet) {
            ux_pad[p] = info.dirichlet_value;
            vx_pad[p] = 0.0;
            ax[i] = 0.0;
        }
    }
    if (i < n_fy) {
        const auto &info = faces_y[i];
        const uint64_t p = dims.compact_fy_to_padded(static_cast<int32_t>(i));
        if (info.active && !info.is_dirichlet && info.dof_idx >= 0) {
            const double du = du_dof[info.dof_idx];
            uy_pad[p] += du;
            vy_pad[p] = vt_y_pad[p] + g_over_b_dt * du;
            double an = at_y[i] + inv_b_dt2 * du;
            if (thermal_active && info.mass > 0.0) an -= fth_y[i] / info.mass;
            ay[i] = an;
        } else if (info.active && info.is_dirichlet) {
            uy_pad[p] = info.dirichlet_value;
            vy_pad[p] = 0.0;
            ay[i] = 0.0;
        }
    }
    if (i < n_fz) {
        const auto &info = faces_z[i];
        const uint64_t p = dims.compact_fz_to_padded(static_cast<int32_t>(i));
        if (!plane_stress_2d && info.active && !info.is_dirichlet && info.dof_idx >= 0) {
            const double du = du_dof[info.dof_idx];
            uz_pad[p] += du;
            vz_pad[p] = vt_z_pad[p] + g_over_b_dt * du;
            double an = at_z[i] + inv_b_dt2 * du;
            if (thermal_active && info.mass > 0.0) an -= fth_z[i] / info.mass;
            az[i] = an;
        } else if (info.active && info.is_dirichlet) {
            uz_pad[p] = info.dirichlet_value;
            vz_pad[p] = 0.0;
            az[i] = 0.0;
        }
    }
}

/* ── v2.1 Augmented-Lagrangian Uzawa Mixed u-p Kernels for Implicit HHT ── */

__global__ void hht_init_pressure_from_div_u_kernel(
    const PaddedGridDims dims,
    const uint16_t *__restrict__ mat_mask,
    const DeviceElasticMaterial *__restrict__ materials,
    const double *__restrict__ ux,
    const double *__restrict__ uy,
    const double *__restrict__ uz,
    uint64_t n_cells,
    double *__restrict__ out_p)
{
    const uint64_t c = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (c >= n_cells) return;
    const uint16_t mid = mat_mask[c];
    if (mid == 0u) { out_p[c] = 0.0; return; }
    const uint32_t ix = static_cast<uint32_t>(c % dims.nx);
    const uint32_t iy = static_cast<uint32_t>((c / dims.nx) % dims.ny);
    const uint32_t iz = static_cast<uint32_t>(c / (static_cast<uint64_t>(dims.nx) * dims.ny));
    const uint32_t ixp = dims.periodic[0] ? ((ix + 1u) % dims.nx) : (ix + 1u);
    const uint32_t iyp = dims.periodic[1] ? ((iy + 1u) % dims.ny) : (iy + 1u);
    const uint32_t izp = dims.periodic[2] ? ((iz + 1u) % dims.nz) : (iz + 1u);
    const double div_u =
        (ux[dims.idx_fx_xyz(ixp, iy, iz)] - ux[dims.idx_fx_xyz(ix, iy, iz)]) * dims.inv_dx +
        (uy[dims.idx_fy_xyz(ix, iyp, iz)] - uy[dims.idx_fy_xyz(ix, iy, iz)]) * dims.inv_dy +
        (uz[dims.idx_fz_xyz(ix, iy, izp)] - uz[dims.idx_fz_xyz(ix, iy, iz)]) * dims.inv_dz;
    out_p[c] = -materials[mid].lambda_split * div_u;
}

__global__ void hht_compute_al_p_shift_kernel(
    const uint16_t *__restrict__ mat_mask,
    const DeviceElasticMaterial *__restrict__ materials,
    const double *__restrict__ p_curr,
    uint64_t n_cells,
    double *__restrict__ out_p_shift)
{
    const uint64_t c = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (c >= n_cells) return;
    const uint16_t mid = mat_mask[c];
    if (mid == 0u) { out_p_shift[c] = 0.0; return; }
    const auto &m = materials[mid];
    const double lam = (m.lambda_split > 0.0) ? m.lambda_split : 1.0e30;
    out_p_shift[c] = (1.0 - m.gamma_al / lam) * p_curr[c];
}

/* Exact finite-lambda Uzawa update:
 *   p_new = (p_old - gamma_al * div_h(u^n + du)) / (1 + gamma_al / lambda_split)
 * accumulating [||p_new - p_old||^2, ||p_new||^2, ||div_u + p_new/lam||^2, ||div_u||^2] into red[0..3]. */
__global__ void hht_uzawa_update_pressure_kernel(
    const PaddedGridDims dims,
    const uint16_t *__restrict__ mat_mask,
    const DeviceElasticMaterial *__restrict__ materials,
    const DeviceFaceInfo *__restrict__ faces_x,
    const DeviceFaceInfo *__restrict__ faces_y,
    const DeviceFaceInfo *__restrict__ faces_z,
    const double *__restrict__ ux_n,
    const double *__restrict__ uy_n,
    const double *__restrict__ uz_n,
    const double *__restrict__ du_dof,
    uint64_t n_cells,
    double *__restrict__ p_io,
    double *__restrict__ red4)
{
    __shared__ double s0[256], s1[256], s2[256], s3[256];
    const uint64_t c = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    double dp2 = 0.0, pn2 = 0.0, eq2 = 0.0, dv2 = 0.0;
    if (c < n_cells) {
        const uint16_t mid = mat_mask[c];
        if (mid != 0u) {
            const auto &m = materials[mid];
            const uint32_t ix = static_cast<uint32_t>(c % dims.nx);
            const uint32_t iy = static_cast<uint32_t>((c / dims.nx) % dims.ny);
            const uint32_t iz = static_cast<uint32_t>(c / (static_cast<uint64_t>(dims.nx) * dims.ny));
            const uint32_t ixp = dims.periodic[0] ? ((ix + 1u) % dims.nx) : (ix + 1u);
            const uint32_t iyp = dims.periodic[1] ? ((iy + 1u) % dims.ny) : (iy + 1u);
            const uint32_t izp = dims.periodic[2] ? ((iz + 1u) % dims.nz) : (iz + 1u);

            auto read_ux = [&](uint32_t x_) -> double {
                const uint64_t f = (static_cast<uint64_t>(iz) * dims.ny + iy) * dims.fx_nx + x_;
                const auto &fi = faces_x[f];
                if (fi.active && !fi.is_dirichlet && fi.dof_idx >= 0) {
                    return ux_n[dims.idx_fx_xyz(x_, iy, iz)] + du_dof[fi.dof_idx];
                }
                return fi.active ? fi.dirichlet_value : 0.0;
            };
            auto read_uy = [&](uint32_t y_) -> double {
                const uint64_t f = (static_cast<uint64_t>(iz) * dims.fy_ny + y_) * dims.nx + ix;
                const auto &fi = faces_y[f];
                if (fi.active && !fi.is_dirichlet && fi.dof_idx >= 0) {
                    return uy_n[dims.idx_fy_xyz(ix, y_, iz)] + du_dof[fi.dof_idx];
                }
                return fi.active ? fi.dirichlet_value : 0.0;
            };
            auto read_uz = [&](uint32_t z_) -> double {
                const uint64_t f = (static_cast<uint64_t>(z_) * dims.ny + iy) * dims.nx + ix;
                const auto &fi = faces_z[f];
                if (fi.active && !fi.is_dirichlet && fi.dof_idx >= 0) {
                    return uz_n[dims.idx_fz_xyz(ix, iy, z_)] + du_dof[fi.dof_idx];
                }
                return fi.active ? fi.dirichlet_value : 0.0;
            };

            const double exx = (read_ux(ixp) - read_ux(ix)) * dims.inv_dx;
            const double eyy = (read_uy(iyp) - read_uy(iy)) * dims.inv_dy;
            const double ezz = (read_uz(izp) - read_uz(iz)) * dims.inv_dz;
            const double div_u = exx + eyy + ezz;
            const double lam = (m.lambda_split > 0.0) ? m.lambda_split : 1.0e30;
            const double mu_e = (m.mu_eff > 1.0) ? m.mu_eff : 1.0;
            const double p_old = p_io[c];
            const double p_new = (p_old - m.gamma_al * div_u) / (1.0 + m.gamma_al / lam);
            p_io[c] = p_new;
            const double dp = p_new - p_old;
            const double eq = div_u + p_new / lam;
            const double eps_norm = sqrt(exx * exx + eyy * eyy + ezz * ezz);
            const double s_eps = fmax(fabs(div_u), fmax(fabs(p_new) / mu_e, eps_norm));
            const double s_p = fmax(fabs(p_new), mu_e * s_eps);
            dp2 = dp * dp;
            pn2 = s_p * s_p;
            eq2 = eq * eq;
            dv2 = s_eps * s_eps;
        } else {
            p_io[c] = 0.0;
        }
    }
    s0[threadIdx.x] = dp2; s1[threadIdx.x] = pn2; s2[threadIdx.x] = eq2; s3[threadIdx.x] = dv2;
    __syncthreads();
    for (uint32_t s = 128u; s > 0u; s >>= 1u) {
        if (threadIdx.x < s) {
            s0[threadIdx.x] += s0[threadIdx.x + s];
            s1[threadIdx.x] += s1[threadIdx.x + s];
            s2[threadIdx.x] += s2[threadIdx.x + s];
            s3[threadIdx.x] += s3[threadIdx.x + s];
        }
        __syncthreads();
    }
    if (threadIdx.x == 0u) {
        atomicAdd(&red4[0], s0[0]);
        atomicAdd(&red4[1], s1[0]);
        atomicAdd(&red4[2], s2[0]);
        atomicAdd(&red4[3], s3[0]);
    }
}

} // namespace

bool elasto_hht_init(Context &ctx) {
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr) return true;
    auto &hht = ws->hht;
    hht.n_dof = ws->n_dof;
    hht.alpha_hht = -0.05;
    hht.beta_nm = 0.25 * (1.0 - hht.alpha_hht) * (1.0 - hht.alpha_hht);
    hht.gamma_nm = 0.5 - hht.alpha_hht;
    hht.accel_initialized = false;
    hht.accel_init_pre = false;
    hht.accel_init_pred = false;

    auto alloc_zero = [&](double *&ptr, uint64_t count, const char *label) -> bool {
        const uint64_t n = std::max<uint64_t>(count, 1u);
        const cudaError_t err = context_gpu_workspace_cuda_malloc(ctx, reinterpret_cast<void **>(&ptr), n * sizeof(double));
        if (err != cudaSuccess) { set_hht_cuda_error(ctx, label, err); return false; }
        cudaMemset(ptr, 0, n * sizeof(double));
        return true;
    };

    if (!alloc_zero(hht.d_ax, ws->n_fx, "ax") ||
        !alloc_zero(hht.d_ay, ws->n_fy, "ay") ||
        !alloc_zero(hht.d_az, ws->n_fz, "az") ||
        !alloc_zero(hht.d_ax_pre, ws->n_fx, "ax_pre") ||
        !alloc_zero(hht.d_ay_pre, ws->n_fy, "ay_pre") ||
        !alloc_zero(hht.d_az_pre, ws->n_fz, "az_pre") ||
        !alloc_zero(hht.d_ax_pred, ws->n_fx, "ax_pred") ||
        !alloc_zero(hht.d_ay_pred, ws->n_fy, "ay_pred") ||
        !alloc_zero(hht.d_az_pred, ws->n_fz, "az_pred") ||
        !alloc_zero(hht.d_rhs, ws->n_dof, "rhs") ||
        !alloc_zero(hht.d_du, ws->n_dof, "du") ||
        !alloc_zero(hht.d_r, ws->n_dof, "r") ||
        !alloc_zero(hht.d_z, ws->n_dof, "z") ||
        !alloc_zero(hht.d_p, ws->n_dof, "p") ||
        !alloc_zero(hht.d_ap, ws->n_dof, "ap") ||
        !alloc_zero(hht.d_diag_inv, ws->n_dof, "diag_inv") ||
        !alloc_zero(hht.d_reduce, 4u, "reduce") ||
        !alloc_zero(hht.d_tmp_ux, ws->n_fx, "tmp_ux") ||
        !alloc_zero(hht.d_tmp_uy, ws->n_fy, "tmp_uy") ||
        !alloc_zero(hht.d_tmp_uz, ws->n_fz, "tmp_uz") ||
        !alloc_zero(hht.d_tmp_vx, ws->n_fx, "tmp_vx") ||
        !alloc_zero(hht.d_tmp_vy, ws->n_fy, "tmp_vy") ||
        !alloc_zero(hht.d_tmp_vz, ws->n_fz, "tmp_vz") ||
        !alloc_zero(hht.d_tmp_fx, ws->n_fx, "tmp_fx") ||
        !alloc_zero(hht.d_tmp_fy, ws->n_fy, "tmp_fy") ||
        !alloc_zero(hht.d_tmp_fz, ws->n_fz, "tmp_fz")) {
        return false;
    }
    if (ws->use_mixed_up_incompressible && !ws->plane_stress_2d) {
        if (!alloc_zero(hht.d_p_prev, ws->n_cells, "p_prev") ||
            !alloc_zero(hht.d_p_work, ws->n_cells, "p_work") ||
            !alloc_zero(hht.d_p_stress_shift, ws->n_cells, "p_stress_shift") ||
            !alloc_zero(hht.d_p_reduce, 4u, "p_reduce") ||
            !alloc_zero(hht.d_f0_x, ws->n_fx, "f0_x") ||
            !alloc_zero(hht.d_f0_y, ws->n_fy, "f0_y") ||
            !alloc_zero(hht.d_f0_z, ws->n_fz, "f0_z")) {
            elasto_hht_free(ctx);
            return false;
        }
    }
    hht.initialized = true;
    return true;
}

void elasto_hht_free(Context &ctx) {
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr) return;
    auto &hht = ws->hht;
    auto freep = [&](double *&p) {
        if (p != nullptr) {
            (void)context_gpu_workspace_cuda_free(ctx, p);
            p = nullptr;
        }
    };
    freep(hht.d_ax); freep(hht.d_ay); freep(hht.d_az);
    freep(hht.d_ax_pre); freep(hht.d_ay_pre); freep(hht.d_az_pre);
    freep(hht.d_ax_pred); freep(hht.d_ay_pred); freep(hht.d_az_pred);
    freep(hht.d_rhs); freep(hht.d_du); freep(hht.d_r); freep(hht.d_z);
    freep(hht.d_p); freep(hht.d_ap); freep(hht.d_diag_inv); freep(hht.d_reduce);
    freep(hht.d_tmp_ux); freep(hht.d_tmp_uy); freep(hht.d_tmp_uz);
    freep(hht.d_tmp_vx); freep(hht.d_tmp_vy); freep(hht.d_tmp_vz);
    freep(hht.d_tmp_fx); freep(hht.d_tmp_fy); freep(hht.d_tmp_fz);
    freep(hht.d_p_prev); freep(hht.d_p_work); freep(hht.d_p_stress_shift); freep(hht.d_p_reduce);
    freep(hht.d_f0_x); freep(hht.d_f0_y); freep(hht.d_f0_z);
    hht.initialized = false;
}

bool elasto_hht_substep_fp64(
    Context &ctx,
    const double *d_m_start,
    const double *d_m_end,
    double t_start,
    double dt_sub,
    cudaStream_t stream)
{
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr || dt_sub <= 0.0) return true;
    if (ws->v22.has_v22) {
        return elasto_v22_hht_substep_gpu(ctx, d_m_start, d_m_end, t_start, dt_sub, stream);
    }
    auto &hht = ws->hht;
    if (!hht.initialized) {
        ctx.last_error = "fdm_gpu_cuda.implicit_hht: workspace not initialized during setup";
        return false;
    }

    const double alpha = hht.alpha_hht;
    const double beta = hht.beta_nm;
    const double gamma = hht.gamma_nm;
    const double inv_b_dt = 1.0 / (beta * dt_sub);
    const double inv_b_dt2 = 1.0 / (beta * dt_sub * dt_sub);
    const double c_a = (1.0 - 2.0 * beta) / (2.0 * beta);
    const double c_v_v = 1.0 - gamma / beta;
    const double c_v_a = dt_sub * (1.0 - gamma / (2.0 * beta));
    const double g_over_b_dt = gamma / (beta * dt_sub);
    const double c_k = 1.0 + alpha;
    const double c_v = gamma * (1.0 + alpha) / (beta * dt_sub);

    const PaddedGridDims dims = make_padded_dims(*ws);
    const uint32_t threads = 256u;
    const uint64_t max_faces = std::max(ws->n_fx, std::max(ws->n_fy, ws->n_fz));
    const uint32_t f_blocks = static_cast<uint32_t>((max_faces + threads - 1u) / threads);
    const uint32_t d_blocks = (hht.n_dof + threads - 1u) / threads;
    const uint32_t c_blocks = static_cast<uint32_t>((ws->n_cells + threads - 1u) / threads);
    const bool use_al_uzawa = ws->use_mixed_up_incompressible && !ws->plane_stress_2d &&
                              ws->d_cell_pressure != nullptr && hht.d_p_work != nullptr;
    const double *dm_start = (ws->has_any_barnett && ws->has_dm_dt) ? ws->d_cell_dm_dt : nullptr;
    const double *dm_end = (ws->has_any_barnett && ws->has_dm_dt_end) ? ws->d_cell_dm_dt_end : dm_start;

    if (use_al_uzawa && !ws->cell_pressure_valid) {
        hht_init_pressure_from_div_u_kernel<<<c_blocks, threads, 0, stream>>>(
            dims, ws->d_material_id_mask, ws->d_materials,
            ws->u.x, ws->u.y, ws->u.z, ws->n_cells, ws->d_cell_pressure);
        ws->cell_pressure_valid = true;
    }

    /* 0. Thermal force f_th -> d_tmp_fx/fy/fz */
    hht_compute_fth_kernel<<<f_blocks, threads, 0, stream>>>(
        ws->d_faces_x, ws->d_faces_y, ws->d_faces_z,
        ws->n_fx, ws->n_fy, ws->n_fz, ws->plane_stress_2d,
        ws->thermal_bath_active, ws->temperature_k, ws->thermal_seed,
        ws->subcycle_step_id, dt_sub,
        hht.d_tmp_fx, hht.d_tmp_fy, hht.d_tmp_fz);

    /* 1. Evaluate F^n at (u^n, v^n, m_start, t_start) -> store net damped F^n in d_tmp_vx/vy/vz */
    if (!elasto_evaluate_forces_fp64(
            ctx, d_m_start, t_start, dt_sub, false, false, stream,
            use_al_uzawa ? kStiffReduced : kStiffFull,
            use_al_uzawa ? ws->d_cell_pressure : nullptr,
            dm_start)) {
        return false;
    }
    hht_subtract_damping_and_init_accel_kernel<<<f_blocks, threads, 0, stream>>>(
        dims, ws->d_faces_x, ws->d_faces_y, ws->d_faces_z,
        ws->v.x, ws->v.y, ws->v.z,
        ws->d_fx, ws->d_fy, ws->d_fz,
        ws->n_fx, ws->n_fy, ws->n_fz, ws->plane_stress_2d,
        !hht.accel_initialized,
        hht.d_tmp_vx, hht.d_tmp_vy, hht.d_tmp_vz,
        hht.d_ax, hht.d_ay, hht.d_az);
    hht.accel_initialized = true;

    /* 2. Predictor a_tilde -> d_tmp_ux/uy/uz, v_tilde -> ws->v_next (padded) */
    hht_build_predictors_kernel<<<f_blocks, threads, 0, stream>>>(
        dims, ws->d_faces_x, ws->d_faces_y, ws->d_faces_z,
        ws->v.x, ws->v.y, ws->v.z,
        hht.d_ax, hht.d_ay, hht.d_az,
        hht.d_tmp_fx, hht.d_tmp_fy, hht.d_tmp_fz,
        ws->n_fx, ws->n_fy, ws->n_fz, ws->plane_stress_2d,
        inv_b_dt, c_a, c_v_v, c_v_a,
        hht.d_tmp_ux, hht.d_tmp_uy, hht.d_tmp_uz,
        ws->v_next.x, ws->v_next.y, ws->v_next.z);

    /* 3. Evaluate F^{n+1}(u^n, v_tilde, m_end, t_start + dt_sub) */
    std::swap(ws->v, ws->v_next);
    const bool ok_f1 = elasto_evaluate_forces_fp64(
        ctx, d_m_end, t_start + dt_sub, dt_sub, true, true, stream,
        use_al_uzawa ? kStiffAugmentedLagrangian : kStiffFull,
        nullptr, dm_end);
    std::swap(ws->v, ws->v_next);
    if (!ok_f1) return false;

    /* Save constant AL base force F0^{n+1}(u^n, v_tilde, p_shift=0) before PCG/Uzawa overwrites ws->d_f*! */
    if (use_al_uzawa) {
        if (fullmag_fdm_receipt_cuda_memcpy_async(ctx, hht.d_f0_x, ws->d_fx, ws->n_fx * sizeof(double), cudaMemcpyDeviceToDevice, stream) != cudaSuccess ||
            fullmag_fdm_receipt_cuda_memcpy_async(ctx, hht.d_f0_y, ws->d_fy, ws->n_fy * sizeof(double), cudaMemcpyDeviceToDevice, stream) != cudaSuccess ||
            fullmag_fdm_receipt_cuda_memcpy_async(ctx, hht.d_f0_z, ws->d_fz, ws->n_fz * sizeof(double), cudaMemcpyDeviceToDevice, stream) != cudaSuccess ||
            fullmag_fdm_receipt_cuda_memcpy_async(ctx, hht.d_p_work, ws->d_cell_pressure, ws->n_cells * sizeof(double), cudaMemcpyDeviceToDevice, stream) != cudaSuccess) {
            ctx.last_error = "fdm_gpu_cuda.implicit_hht: failed to copy AL-Uzawa base state";
            return false;
        }
    }

    /* 4. Solve HHT linear system (direct SPD PCG, or exact finite-lambda AL-Uzawa around SPD PCG when mixed u-p!) */
    if (hht.n_dof > 0u) {
        /* Ensure ws->d_cell_m_mech holds d_m_end for K_rot(m), K_shape(m), and D_Barnett(m) inside matvec */
        if (d_m_end != nullptr && d_m_end != ws->d_cell_m_mech &&
            (ws->include_rotation || ws->has_any_shape_rotation || ws->has_any_barnett)) {
            fullmag_fdm_receipt_cuda_memcpy_async(
                ctx, ws->d_cell_m_mech, d_m_end, 3u * ws->magnetic_sample_count * sizeof(double),
                cudaMemcpyDeviceToDevice, stream);
        }

        const uint32_t max_uzawa = use_al_uzawa ? 48u : 1u;
        const double uzawa_tol = std::max(ws->elastic_rtol, 1.0e-11);
        const ElasticStiffnessModeId inner_stiff_mode = use_al_uzawa ? kStiffAugmentedLagrangian : kStiffFull;
        bool uzawa_converged = !use_al_uzawa;
        double last_uzawa_rel = 0.0;

        for (uint32_t uz = 0u; uz < max_uzawa; ++uz) {
            if (use_al_uzawa) {
                hht_compute_al_p_shift_kernel<<<c_blocks, threads, 0, stream>>>(
                    ws->d_material_id_mask, ws->d_materials, hht.d_p_work, ws->n_cells, hht.d_p_stress_shift);
            }
            hht_assemble_rhs_and_diag_kernel<<<d_blocks, threads, 0, stream>>>(
                dims, ws->d_dof_axis, ws->d_dof_face_idx,
                ws->d_faces_x, ws->d_faces_y, ws->d_faces_z,
                ws->d_material_id_mask, ws->d_materials,
                use_al_uzawa ? hht.d_f0_x : ws->d_fx,
                use_al_uzawa ? hht.d_f0_y : ws->d_fy,
                use_al_uzawa ? hht.d_f0_z : ws->d_fz,
                hht.d_tmp_vx, hht.d_tmp_vy, hht.d_tmp_vz,
                ws->v_next.x, ws->v_next.y, ws->v_next.z,
                hht.d_tmp_ux, hht.d_tmp_uy, hht.d_tmp_uz,
                hht.d_tmp_fx, hht.d_tmp_fy, hht.d_tmp_fz,
                hht.n_dof, alpha, inv_b_dt2, c_k, c_v,
                use_al_uzawa, use_al_uzawa ? hht.d_p_stress_shift : nullptr,
                hht.d_rhs, hht.d_diag_inv);

            /* Compute rhs_norm^2 and initial rz_dot */
            hht_init_pcg_kernel<<<d_blocks, threads, 0, stream>>>(
                hht.d_rhs, hht.d_diag_inv, hht.n_dof,
                hht.d_du, hht.d_r, hht.d_z, hht.d_p);
            cudaMemsetAsync(hht.d_reduce, 0, 4u * sizeof(double), stream);
            hht_dot_reduce_kernel<<<d_blocks, threads, 0, stream>>>(hht.d_rhs, hht.d_rhs, hht.n_dof, &hht.d_reduce[0]);
            hht_dot_reduce_kernel<<<d_blocks, threads, 0, stream>>>(hht.d_r, hht.d_z, hht.n_dof, &hht.d_reduce[1]);

            double init_scalars[2] = {0.0, 0.0};
            cudaError_t err = fullmag_fdm_receipt_cuda_memcpy_async(
                ctx, init_scalars, hht.d_reduce, 2u * sizeof(double), cudaMemcpyDeviceToHost, stream);
            if (err != cudaSuccess) { set_hht_cuda_error(ctx, "init_scalars.d2h", err); return false; }
            if (stream != nullptr) cudaStreamSynchronize(stream); else cudaDeviceSynchronize();
            fullmag_fdm_record_control_scalar_d2h(ctx, 2u * sizeof(double));
            fullmag_fdm_record_control_scalar_host_sync(ctx);

            const double rhs_norm = std::sqrt(std::max(init_scalars[0], 0.0));
            double rz_dot = init_scalars[1];

            if (rhs_norm > 1.0e-300) {
                const uint32_t max_it = std::max<uint32_t>(ws->elastic_max_iter, 64u);
                const double rtol = std::max(ws->elastic_rtol, 1.0e-12);
                const double linear_visc_ratio =
                    ((ws->has_any_kv || ws->has_any_barnett) && c_v > 0.0 && c_k > 0.0) ? (c_v / c_k) : 0.0;
                double rel_res = 1.0;
                bool converged = false;

                for (uint32_t it = 1u; it <= max_it; ++it) {
                    /* Unified matrix-free SPD operator:
                     *   hht.d_ap = (K_FDM(+AL) + K_rot(m) + K_shape(m) + (c_v/c_k)*(C_KV + D_Barnett))_elim * p */
                    if (!elasto_apply_stiffness_matvec_ex(
                            ctx, hht.d_p, hht.d_ap, linear_visc_ratio, stream, true, inner_stiff_mode)) {
                        return false;
                    }

                    /* Scale by c_k and add diagonal mass + Rayleigh/ABL/impedance damping */
                    hht_add_mass_damping_diag_kernel<<<d_blocks, threads, 0, stream>>>(
                        ws->d_dof_axis, ws->d_dof_face_idx,
                        ws->d_faces_x, ws->d_faces_y, ws->d_faces_z,
                        hht.d_p, hht.n_dof, c_k, inv_b_dt2, c_v, hht.d_ap);

                    /* p_ap = p^T * ap */
                    cudaMemsetAsync(&hht.d_reduce[0], 0, sizeof(double), stream);
                    hht_dot_reduce_kernel<<<d_blocks, threads, 0, stream>>>(hht.d_p, hht.d_ap, hht.n_dof, &hht.d_reduce[0]);
                    double p_ap = 0.0;
                    err = fullmag_fdm_receipt_cuda_memcpy_async(
                        ctx, &p_ap, &hht.d_reduce[0], sizeof(double), cudaMemcpyDeviceToHost, stream);
                    if (err != cudaSuccess) { set_hht_cuda_error(ctx, "p_ap.d2h", err); return false; }
                    if (stream != nullptr) cudaStreamSynchronize(stream); else cudaDeviceSynchronize();
                    fullmag_fdm_record_control_scalar_d2h(ctx, sizeof(double));
                    fullmag_fdm_record_control_scalar_host_sync(ctx);

                    if (!std::isfinite(p_ap) || p_ap <= 1.0e-300) {
                        if (rel_res <= rtol) { converged = true; }
                        break;
                    }
                    const double alpha_cg = rz_dot / p_ap;

                    cudaMemsetAsync(&hht.d_reduce[1], 0, 2u * sizeof(double), stream);
                    hht_pcg_axpy_update_kernel<<<d_blocks, threads, 0, stream>>>(
                        hht.d_p, hht.d_ap, hht.d_diag_inv, hht.n_dof, alpha_cg,
                        hht.d_du, hht.d_r, hht.d_z, &hht.d_reduce[1], &hht.d_reduce[2]);

                    double upd[2] = {0.0, 0.0};
                    err = fullmag_fdm_receipt_cuda_memcpy_async(
                        ctx, upd, &hht.d_reduce[1], 2u * sizeof(double), cudaMemcpyDeviceToHost, stream);
                    if (err != cudaSuccess) { set_hht_cuda_error(ctx, "upd.d2h", err); return false; }
                    if (stream != nullptr) cudaStreamSynchronize(stream); else cudaDeviceSynchronize();
                    fullmag_fdm_record_control_scalar_d2h(ctx, 2u * sizeof(double));
                    fullmag_fdm_record_control_scalar_host_sync(ctx);

                    rel_res = std::sqrt(std::max(upd[0], 0.0)) / rhs_norm;
                    if (rel_res <= rtol) { converged = true; break; }
                    const double rz_new = upd[1];
                    const double beta_cg = rz_new / std::max(rz_dot, 1.0e-300);
                    rz_dot = rz_new;
                    hht_pcg_p_update_kernel<<<d_blocks, threads, 0, stream>>>(hht.d_z, hht.n_dof, beta_cg, hht.d_p);
                }
                ws->last_residual_norm = rel_res;
                if (!converged && rel_res > std::max(rtol * 100.0, 1.0e-6)) {
                    ctx.last_error = "fdm_gpu_cuda.implicit_hht: PCG failed to converge (rel_res=" +
                                     std::to_string(rel_res) + ", rtol=" + std::to_string(rtol) + ")";
                    return false;
                }
            } else {
                ws->last_residual_norm = 0.0;
            }

            if (use_al_uzawa) {
                cudaMemsetAsync(hht.d_p_reduce, 0, 4u * sizeof(double), stream);
                hht_uzawa_update_pressure_kernel<<<c_blocks, threads, 0, stream>>>(
                    dims, ws->d_material_id_mask, ws->d_materials,
                    ws->d_faces_x, ws->d_faces_y, ws->d_faces_z,
                    ws->u.x, ws->u.y, ws->u.z, hht.d_du, ws->n_cells,
                    hht.d_p_work, hht.d_p_reduce);
                double p_stats[4]{};
                cudaError_t perr = fullmag_fdm_receipt_cuda_memcpy_async(
                    ctx, p_stats, hht.d_p_reduce, sizeof(p_stats), cudaMemcpyDeviceToHost, stream);
                if (perr != cudaSuccess) { set_hht_cuda_error(ctx, "uzawa.d2h", perr); return false; }
                if (stream != nullptr) cudaStreamSynchronize(stream); else cudaDeviceSynchronize();
                fullmag_fdm_record_control_scalar_d2h(ctx, sizeof(p_stats));
                fullmag_fdm_record_control_scalar_host_sync(ctx);
                const double dp_norm = std::sqrt(std::max(p_stats[0], 0.0));
                const double pn_norm = std::sqrt(std::max(p_stats[1], 0.0));
                const double eq_norm = std::sqrt(std::max(p_stats[2], 0.0));
                const double dv_norm = std::sqrt(std::max(p_stats[3], 0.0));
                const double rel_dp = dp_norm / (pn_norm + 1.0e-30);
                const double rel_eq = eq_norm / (dv_norm + 1.0e-30);
                last_uzawa_rel = std::max(rel_dp, rel_eq);
                if (rel_dp <= uzawa_tol && rel_eq <= uzawa_tol) {
                    uzawa_converged = true;
                    break;
                }
            }
        }
        if (use_al_uzawa) {
            ws->last_residual_norm = std::max(ws->last_residual_norm, last_uzawa_rel);
            const double fail_tol = std::max(std::max(ws->elastic_rtol, 1.0e-12) * 1000.0, 1.0e-6);
            if (!uzawa_converged && (!std::isfinite(last_uzawa_rel) || last_uzawa_rel > fail_tol)) {
                ctx.last_error = "fdm_gpu_cuda.implicit_hht: mixed u-p AL-Uzawa failed to converge (rel_uzawa=" +
                                 std::to_string(last_uzawa_rel) + ", tol=" + std::to_string(uzawa_tol) + ")";
                return false;
            }
            if (fullmag_fdm_receipt_cuda_memcpy_async(
                    ctx, ws->d_cell_pressure, hht.d_p_work, ws->n_cells * sizeof(double),
                    cudaMemcpyDeviceToDevice, stream) != cudaSuccess) {
                ctx.last_error = "fdm_gpu_cuda.implicit_hht: failed to commit mixed u-p pressure";
                return false;
            }
            ws->cell_pressure_valid = true;
        }
    }

    /* 5. Commit Newmark/HHT updates */
    hht_commit_newmark_kernel<<<f_blocks, threads, 0, stream>>>(
        dims, ws->d_faces_x, ws->d_faces_y, ws->d_faces_z,
        hht.d_du,
        ws->v_next.x, ws->v_next.y, ws->v_next.z,
        hht.d_tmp_ux, hht.d_tmp_uy, hht.d_tmp_uz,
        hht.d_tmp_fx, hht.d_tmp_fy, hht.d_tmp_fz,
        ws->n_fx, ws->n_fy, ws->n_fz, ws->plane_stress_2d, ws->thermal_bath_active,
        g_over_b_dt, inv_b_dt2,
        ws->u.x, ws->u.y, ws->u.z,
        ws->v.x, ws->v.y, ws->v.z,
        hht.d_ax, hht.d_ay, hht.d_az);

    ws->subcycle_step_id += 1u;
    ws->forces_valid = false;
    fullmag_fdm_mark_device_operator(ctx, FULLMAG_FDM_OPERATOR_MECH_ITERATIVE_SOLVE);
    const cudaError_t err = cudaGetLastError();
    if (err != cudaSuccess) { set_hht_cuda_error(ctx, "substep", err); return false; }
    return true;
}

} // namespace elastodynamics
} // namespace fdm
} // namespace fullmag
