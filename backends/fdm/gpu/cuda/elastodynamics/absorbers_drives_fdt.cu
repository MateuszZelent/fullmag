/*
 * absorbers_drives_fdt.cu — Displacement-form ADE-CFS-PML, per-object SpongeAbl,
 * Lysmer-Kuhlemeyer impedance, AcousticDriveIR evaluators (IDT with .cos(),
 * PicosecondLaserStrain, HarmonicSurfaceTraction, Tabulated), and deterministic
 * curand Philox FDT Langevin thermostat (`03` §6, `0710` §4–§5).
 *
 * All memory allocations happen strictly inside `elasto_absorbers_drives_init`
 * via `context_gpu_workspace_cuda_malloc`. Drive time envelopes are evaluated
 * directly on device -> 0 bytes H2D during stepping.
 */

#include "elastodynamics_gpu.hpp"

#include <curand_kernel.h>

#include <algorithm>
#include <cmath>
#include <cstring>

namespace fullmag {
namespace fdm {
namespace elastodynamics {

namespace {

static void set_abs_cuda_error(Context &ctx, const char *stage, cudaError_t err) {
    ctx.last_error = std::string("fdm_gpu_cuda.absorbers_drives.") + stage + ": " + cudaGetErrorString(err);
}

__device__ inline void eval_pml_axis_device(const DevicePmlAxis &axis, double coordinate,
    PmlOwners owners, double &d, double &kappa, double &alpha)
{
    eval_pml_profiles(axis.profiles, axis.count, coordinate, owners, d, kappa, alpha);
}

__device__ inline void pml_update_coeffs_device(
    double d, double kappa, double alpha_cfs, double dt,
    double &b_out, double &c_out)
{
    if (d <= 0.0 || dt <= 0.0) {
        b_out = 1.0; c_out = 0.0;
        return;
    }
    const double lambda = d / kappa + alpha_cfs;
    const double b = exp(-lambda * dt);
    const double c = (lambda > 1.0e-300)
                     ? ((d / (kappa * (d + kappa * alpha_cfs))) * (b - 1.0))
                     : (-(d / (kappa * kappa)) * dt);
    b_out = b;
    c_out = c;
}

__device__ inline double eval_envelope_device(
    const DeviceAcousticDriveMeta &m,
    const double *table_t,
    const double *table_v,
    double t_s)
{
    switch (m.env_kind) {
        case 0u: /* None */
            return 1.0;
        case 1u: /* Constant */
            return m.env_p0;
        case 2u: /* Sinusoidal: offset + amp * sin(2*pi*f*t + phi) */
            return m.env_p3 + m.env_p0 * sin(2.0 * kPi * m.env_p1 * t_s + m.env_p2);
        case 3u: /* Pulse: [t_on, t_off] */
            return (t_s >= m.env_p1 && t_s <= m.env_p2) ? m.env_p0 : 0.0;
        case 4u: /* PiecewiseLinear (uses table) */
        case 6u: /* Tabulated */ {
            if (m.table_count == 0u || table_t == nullptr || table_v == nullptr) return 0.0;
            const uint32_t off = m.table_offset;
            const uint32_t cnt = m.table_count;
            const double t_first = table_t[off];
            const double t_last = table_t[off + cnt - 1u];
            if (t_s < t_first) {
                if (m.env_kind == 4u || m.extrap_mode == 1u) return table_v[off];
                return 0.0;
            }
            if (t_s > t_last) {
                if (m.env_kind == 4u || m.extrap_mode == 1u) return table_v[off + cnt - 1u];
                return 0.0;
            }
            if (t_s == t_first) return table_v[off];
            if (t_s == t_last) return table_v[off + cnt - 1u];
            /* Binary search for upper index */
            uint32_t lo = 0u, hi = cnt - 1u;
            while (lo + 1u < hi) {
                const uint32_t mid = lo + ((hi - lo) >> 1u);
                if (table_t[off + mid] <= t_s) lo = mid; else hi = mid;
            }
            if (m.env_kind == 6u && m.interp_mode == 1u) {
                return table_v[off + lo]; /* Previous */
            }
            const double dt = fmax(table_t[off + hi] - table_t[off + lo], 1.0e-300);
            const double frac = (t_s - table_t[off + lo]) / dt;
            return table_v[off + lo] + frac * (table_v[off + hi] - table_v[off + lo]);
        }
        case 5u: /* Sinc: offset + amp * sinc(2*pi*bw*(t - center)) */ {
            const double x = 2.0 * kPi * m.env_p2 * (t_s - m.env_p1);
            const double s = (fabs(x) < 1.0e-12) ? 1.0 : (sin(x) / x);
            return m.env_p3 + m.env_p0 * s;
        }
        default:
            return 1.0;
    }
}

__global__ void eval_drive_time_factors_kernel(
    const DeviceAcousticDriveMeta *__restrict__ metas,
    uint32_t count,
    const double *__restrict__ table_t,
    const double *__restrict__ table_v,
    double time_s,
    double *__restrict__ out_factors)
{
    const uint32_t d = blockIdx.x * blockDim.x + threadIdx.x;
    if (d >= count) return;
    const auto &m = metas[d];
    double re_f = 0.0, im_f = 0.0;
    if (m.kind == 0u) {
        /* IdtSurfaceTraction: cos(2*pi*f*t + phi) * envelope(t) (matches 0700:257!) */
        const double env = eval_envelope_device(m, table_t, table_v, time_s);
        re_f = cos(2.0 * kPi * m.frequency_hz * time_s + m.phase_rad) * env;
        im_f = 0.0;
    } else if (m.kind == 1u) {
        /* PicosecondLaserStrain (Thomsen) */
        if (time_s >= m.t0_s) {
            const double dt = time_s - m.t0_s;
            re_f = (1.0 - exp(-dt / fmax(m.tau_rise_s, 1.0e-30))) * exp(-dt / fmax(m.tau_cool_s, 1.0e-30));
        }
        im_f = 0.0;
    } else if (m.kind == 2u) {
        /* HarmonicSurfaceTraction: Re(phasor * exp(i*(2*pi*f*t + phi))) */
        if (m.frequency_hz == 0.0 && m.phase_rad == 0.0) {
            re_f = 1.0; im_f = 0.0;
        } else {
            const double ang = 2.0 * kPi * m.frequency_hz * time_s + m.phase_rad;
            re_f = cos(ang);
            im_f = -sin(ang);
        }
    }
    out_factors[2u * d + 0u] = re_f;
    out_factors[2u * d + 1u] = im_f;
}

__global__ void apply_drive_cell_stresses_kernel(
    const DeviceDriveCellStressEntry *__restrict__ entries,
    uint32_t count,
    const double *__restrict__ factors,
    double *__restrict__ cell_sigma_norm)
{
    const uint32_t i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= count) return;
    const auto &e = entries[i];
    const double g = factors[2u * e.drive_idx + 0u];
    if (g != 0.0) {
        const double s = g * e.peak_iso_stress_pa;
        atomicAdd(&cell_sigma_norm[3u * e.cell_idx + 0u], s);
        atomicAdd(&cell_sigma_norm[3u * e.cell_idx + 1u], s);
        atomicAdd(&cell_sigma_norm[3u * e.cell_idx + 2u], s);
    }
}

__global__ void apply_drive_cell_stresses_voigt_kernel(
    const DeviceDriveCellStressEntry *__restrict__ entries,
    uint32_t count,
    const double *__restrict__ factors,
    double *__restrict__ cell_drive_stress_voigt)
{
    const uint32_t i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= count) return;
    const auto &e = entries[i];
    const double g = factors[2u * e.drive_idx + 0u];
    if (g != 0.0) {
        const double s = g * e.peak_iso_stress_pa;
        atomicAdd(&cell_drive_stress_voigt[6u * e.cell_idx + 0u], s);
        atomicAdd(&cell_drive_stress_voigt[6u * e.cell_idx + 1u], s);
        atomicAdd(&cell_drive_stress_voigt[6u * e.cell_idx + 2u], s);
    }
}

__global__ void apply_drive_face_forces_kernel(
    const DeviceDriveFaceEntry *__restrict__ entries,
    uint32_t count,
    const double *__restrict__ factors,
    double *__restrict__ fx,
    double *__restrict__ fy,
    double *__restrict__ fz)
{
    const uint32_t i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= count) return;
    const auto &e = entries[i];
    const double re_f = factors[2u * e.drive_idx + 0u];
    const double im_f = factors[2u * e.drive_idx + 1u];
    const double val = re_f * e.re_force_n + im_f * e.im_force_n;
    if (val != 0.0) {
        if (e.axis == 0u) atomicAdd(&fx[e.face_idx], val);
        else if (e.axis == 1u) atomicAdd(&fy[e.face_idx], val);
        else atomicAdd(&fz[e.face_idx], val);
    }
}

__global__ void apply_drive_ghost_tractions_kernel(
    const DeviceDriveGhostEntry *__restrict__ entries,
    uint32_t count,
    const double *__restrict__ factors,
    double *__restrict__ bdy_dyn_traction)
{
    const uint32_t i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= count) return;
    const auto &e = entries[i];
    const double re_f = factors[2u * e.drive_idx + 0u];
    const double im_f = factors[2u * e.drive_idx + 1u];
    const double tp = re_f * e.re_tp + im_f * e.im_tp;
    const double tq = re_f * e.re_tq + im_f * e.im_tq;
    if (tp != 0.0) atomicAdd(&bdy_dyn_traction[2u * e.ghost_idx + 0u], tp);
    if (tq != 0.0) atomicAdd(&bdy_dyn_traction[2u * e.ghost_idx + 1u], tq);
}

/* ── Displacement-Form ADE-CFS-PML Kernels (exact match with absorbers_and_drives.rs:920-1280) ── */

__global__ void pml_stretch_cell_strains_kernel(
    uint32_t nx, uint32_t ny, uint32_t nz,
    double ox, double oy, double oz,
    double dx, double dy, double dz,
    DevicePmlAxis ax0, DevicePmlAxis ax1, DevicePmlAxis ax2,
    const uint16_t *__restrict__ mat_mask,
    double dt_step, bool advance_memory,
    double *__restrict__ psi_cell_eps,
    double *__restrict__ cell_eps_voigt)
{
    const uint64_t c = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    const uint64_t n_cells = static_cast<uint64_t>(nx) * ny * nz;
    if (c >= n_cells || mat_mask[c] == 0u) return;
    const uint32_t ix = static_cast<uint32_t>(c % nx);
    const uint32_t iy = static_cast<uint32_t>((c / nx) % ny);
    const uint32_t iz = static_cast<uint32_t>(c / (static_cast<uint64_t>(nx) * ny));
    const double pos[3] = {ox + (ix + 0.5) * dx, oy + (iy + 0.5) * dy, oz + (iz + 0.5) * dz};
    const DevicePmlAxis axes[3] = {ax0, ax1, ax2};
    for (int a = 0; a < 3; ++a) {
        double d = 0.0, kappa = 1.0, alpha = 0.0;
        eval_pml_axis_device(axes[a], pos[a], PmlOwners{{mat_mask[c]}}, d, kappa, alpha);
        if (d <= 0.0 && fabs(kappa - 1.0) <= 1.0e-15) continue;
        const double raw = cell_eps_voigt[6u * c + a];
        double psi = psi_cell_eps[3u * c + a];
        if (advance_memory && dt_step > 0.0) {
            double b = 1.0, cc = 0.0;
            pml_update_coeffs_device(d, kappa, alpha, dt_step, b, cc);
            psi = b * psi + cc * raw;
            psi_cell_eps[3u * c + a] = psi;
        }
        cell_eps_voigt[6u * c + a] = raw / kappa + psi;
    }
}

__global__ void pml_stretch_edge_kinematics_kernel(
    const PaddedGridDims dims,
    uint8_t fam,
    uint32_t ex, uint32_t ey, uint32_t ez,
    double ox, double oy, double oz,
    double dx, double dy, double dz,
    DevicePmlAxis ax_p, DevicePmlAxis ax_q,
    const DeviceEdgeInfo *__restrict__ edges,
    const uint16_t *__restrict__ mat_mask,
    const double *__restrict__ ux,
    const double *__restrict__ uy,
    const double *__restrict__ uz,
    double dt_step, bool advance_memory,
    double *__restrict__ psi_edge_gamma,
    double *__restrict__ edge_eps,
    double *__restrict__ edge_omega)
{
    const uint64_t ei = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    const uint64_t total = static_cast<uint64_t>(ex) * ey * ez;
    if (ei >= total) return;
    const auto &e = edges[ei];
    if (e.kind != kEdgeInterior) return;

    const uint32_t ix = static_cast<uint32_t>(ei % ex);
    const uint32_t iy = static_cast<uint32_t>((ei / ex) % ey);
    const uint32_t iz = static_cast<uint32_t>(ei / (static_cast<uint64_t>(ex) * ey));
    const double pos[3] = {
        ox + (ix + ((fam == kEdgeYz) ? 0.5 : 0.0)) * dx,
        oy + (iy + ((fam == kEdgeXz) ? 0.5 : 0.0)) * dy,
        oz + (iz + ((fam == kEdgeXy) ? 0.5 : 0.0)) * dz,
    };
    const uint8_t p = (fam == kEdgeYz) ? 1u : 0u;
    const uint8_t q = (fam == kEdgeXy) ? 1u : 2u;
    double dq = 0.0, kq = 1.0, aq = 0.0;
    double dp = 0.0, kp = 1.0, ap = 0.0;
    eval_pml_axis_device(ax_q, pos[q], pml_edge_owners(e, mat_mask), dq, kq, aq);
    eval_pml_axis_device(ax_p, pos[p], pml_edge_owners(e, mat_mask), dp, kp, ap);
    if (dq <= 0.0 && dp <= 0.0 && fabs(kq - 1.0) <= 1.0e-15 && fabs(kp - 1.0) <= 1.0e-15) return;

    double g1_raw = 0.0, g2_raw = 0.0;
    edge_known_gammas_device(e, dims, ux, uy, uz, false, g1_raw, g2_raw);

    double psi1 = 0.0;
    if (dq > 0.0) {
        psi1 = psi_edge_gamma[2u * ei + 0u];
        if (advance_memory && dt_step > 0.0) {
            double b = 1.0, cc = 0.0;
            pml_update_coeffs_device(dq, kq, aq, dt_step, b, cc);
            psi1 = b * psi1 + cc * g1_raw;
            psi_edge_gamma[2u * ei + 0u] = psi1;
        }
    }
    double psi2 = 0.0;
    if (dp > 0.0) {
        psi2 = psi_edge_gamma[2u * ei + 1u];
        if (advance_memory && dt_step > 0.0) {
            double b = 1.0, cc = 0.0;
            pml_update_coeffs_device(dp, kp, ap, dt_step, b, cc);
            psi2 = b * psi2 + cc * g2_raw;
            psi_edge_gamma[2u * ei + 1u] = psi2;
        }
    }
    const double g1 = g1_raw / kq + psi1;
    const double g2 = g2_raw / kp + psi2;
    edge_eps[ei] = 0.5 * (g1 + g2);
    edge_omega[ei] = 0.5 * (g1 - g2);
}

__global__ void pml_stress_divergence_kernel(
    const PaddedGridDims dims,
    double ox, double oy, double oz,
    double dx, double dy, double dz,
    DevicePmlAxis ax0, DevicePmlAxis ax1, DevicePmlAxis ax2,
    const uint16_t *__restrict__ mat_mask,
    const DeviceFaceInfo *__restrict__ faces_x,
    const DeviceFaceInfo *__restrict__ faces_y,
    const DeviceFaceInfo *__restrict__ faces_z,
    const double *__restrict__ cell_sigma_norm,
    const double *__restrict__ sig_sym_yz,
    const double *__restrict__ sig_sym_xz,
    const double *__restrict__ sig_sym_xy,
    const double *__restrict__ sig_rot_yz,
    const double *__restrict__ sig_rot_xz,
    const double *__restrict__ sig_rot_xy,
    bool plane_stress_2d,
    double dt_step, bool advance_memory,
    double *__restrict__ psi_fx,
    double *__restrict__ psi_fy,
    double *__restrict__ psi_fz,
    double *__restrict__ fx,
    double *__restrict__ fy,
    double *__restrict__ fz)
{
    const uint32_t ix = blockIdx.x * blockDim.x + threadIdx.x;
    const uint32_t iy = blockIdx.y * blockDim.y + threadIdx.y;
    const uint32_t iz = blockIdx.z;

    auto update_axis = [&](double d, double kappa, double alpha, double d_raw, double &psi_slot) -> double {
        double psi = psi_slot;
        if (advance_memory && dt_step > 0.0) {
            double b = 1.0, cc = 0.0;
            pml_update_coeffs_device(d, kappa, alpha, dt_step, b, cc);
            psi = b * psi + cc * d_raw;
            psi_slot = psi;
        }
        return (1.0 / kappa - 1.0) * d_raw + psi;
    };

    /* x-faces */
    if (ix < dims.fx_nx && iy < dims.ny && iz < dims.nz) {
        const uint64_t f = (static_cast<uint64_t>(iz) * dims.ny + iy) * dims.fx_nx + ix;
        const auto &info = faces_x[f];
        if (info.active && !info.is_dirichlet) {
            const double px = ox + ix * dx, py = oy + (iy + 0.5) * dy, pz = oz + (iz + 0.5) * dz;
            double dx_d, dx_k, dx_a, dy_d, dy_k, dy_a, dz_d, dz_k, dz_a;
            eval_pml_axis_device(ax0, px, pml_face_owners(info, mat_mask), dx_d, dx_k, dx_a);
            eval_pml_axis_device(ax1, py, pml_face_owners(info, mat_mask), dy_d, dy_k, dy_a);
            eval_pml_axis_device(ax2, pz, pml_face_owners(info, mat_mask), dz_d, dz_k, dz_a);
            if (dx_d > 0.0 || dy_d > 0.0 || dz_d > 0.0) {
                const double vf = info.control_volume;
                double delta_f = 0.0;
                if (dx_d > 0.0 && info.c_minus >= 0 && info.c_plus >= 0) {
                    const double d_raw = (cell_sigma_norm[3u * info.c_plus + 0u] - cell_sigma_norm[3u * info.c_minus + 0u]) * dims.inv_dx;
                    delta_f += vf * update_axis(dx_d, dx_k, dx_a, d_raw, psi_fx[3u * f + 0u]);
                }
                if (dy_d > 0.0) {
                    const uint32_t iyp = dims.periodic[1] ? ((iy + 1u) % dims.ny) : (iy + 1u);
                    const uint64_t em = (static_cast<uint64_t>(iz) * dims.fy_ny + iy) * dims.fx_nx + ix;
                    const uint64_t ep = (static_cast<uint64_t>(iz) * dims.fy_ny + iyp) * dims.fx_nx + ix;
                    const double d_raw = ((sig_sym_xy[ep] + sig_rot_xy[ep]) - (sig_sym_xy[em] + sig_rot_xy[em])) * dims.inv_dy;
                    delta_f += vf * update_axis(dy_d, dy_k, dy_a, d_raw, psi_fx[3u * f + 1u]);
                }
                if (dz_d > 0.0 && !plane_stress_2d) {
                    const uint32_t izp = dims.periodic[2] ? ((iz + 1u) % dims.nz) : (iz + 1u);
                    const uint64_t em = (static_cast<uint64_t>(iz) * dims.ny + iy) * dims.fx_nx + ix;
                    const uint64_t ep = (static_cast<uint64_t>(izp) * dims.ny + iy) * dims.fx_nx + ix;
                    const double d_raw = ((sig_sym_xz[ep] + sig_rot_xz[ep]) - (sig_sym_xz[em] + sig_rot_xz[em])) * dims.inv_dz;
                    delta_f += vf * update_axis(dz_d, dz_k, dz_a, d_raw, psi_fx[3u * f + 2u]);
                }
                fx[f] += delta_f;
            }
        }
    }

    /* y-faces */
    if (ix < dims.nx && iy < dims.fy_ny && iz < dims.nz) {
        const uint64_t f = (static_cast<uint64_t>(iz) * dims.fy_ny + iy) * dims.nx + ix;
        const auto &info = faces_y[f];
        if (info.active && !info.is_dirichlet) {
            const double px = ox + (ix + 0.5) * dx, py = oy + iy * dy, pz = oz + (iz + 0.5) * dz;
            double dx_d, dx_k, dx_a, dy_d, dy_k, dy_a, dz_d, dz_k, dz_a;
            eval_pml_axis_device(ax0, px, pml_face_owners(info, mat_mask), dx_d, dx_k, dx_a);
            eval_pml_axis_device(ax1, py, pml_face_owners(info, mat_mask), dy_d, dy_k, dy_a);
            eval_pml_axis_device(ax2, pz, pml_face_owners(info, mat_mask), dz_d, dz_k, dz_a);
            if (dx_d > 0.0 || dy_d > 0.0 || dz_d > 0.0) {
                const double vf = info.control_volume;
                double delta_f = 0.0;
                if (dx_d > 0.0) {
                    const uint32_t ixp = dims.periodic[0] ? ((ix + 1u) % dims.nx) : (ix + 1u);
                    const uint64_t em = (static_cast<uint64_t>(iz) * dims.fy_ny + iy) * dims.fx_nx + ix;
                    const uint64_t ep = (static_cast<uint64_t>(iz) * dims.fy_ny + iy) * dims.fx_nx + ixp;
                    const double d_raw = ((sig_sym_xy[ep] - sig_rot_xy[ep]) - (sig_sym_xy[em] - sig_rot_xy[em])) * dims.inv_dx;
                    delta_f += vf * update_axis(dx_d, dx_k, dx_a, d_raw, psi_fy[3u * f + 0u]);
                }
                if (dy_d > 0.0 && info.c_minus >= 0 && info.c_plus >= 0) {
                    const double d_raw = (cell_sigma_norm[3u * info.c_plus + 1u] - cell_sigma_norm[3u * info.c_minus + 1u]) * dims.inv_dy;
                    delta_f += vf * update_axis(dy_d, dy_k, dy_a, d_raw, psi_fy[3u * f + 1u]);
                }
                if (dz_d > 0.0 && !plane_stress_2d) {
                    const uint32_t izp = dims.periodic[2] ? ((iz + 1u) % dims.nz) : (iz + 1u);
                    const uint64_t em = (static_cast<uint64_t>(iz) * dims.fy_ny + iy) * dims.nx + ix;
                    const uint64_t ep = (static_cast<uint64_t>(izp) * dims.fy_ny + iy) * dims.nx + ix;
                    const double d_raw = ((sig_sym_yz[ep] + sig_rot_yz[ep]) - (sig_sym_yz[em] + sig_rot_yz[em])) * dims.inv_dz;
                    delta_f += vf * update_axis(dz_d, dz_k, dz_a, d_raw, psi_fy[3u * f + 2u]);
                }
                fy[f] += delta_f;
            }
        }
    }

    /* z-faces */
    if (!plane_stress_2d && ix < dims.nx && iy < dims.ny && iz < dims.fz_nz) {
        const uint64_t f = (static_cast<uint64_t>(iz) * dims.ny + iy) * dims.nx + ix;
        const auto &info = faces_z[f];
        if (info.active && !info.is_dirichlet) {
            const double px = ox + (ix + 0.5) * dx, py = oy + (iy + 0.5) * dy, pz = oz + iz * dz;
            double dx_d, dx_k, dx_a, dy_d, dy_k, dy_a, dz_d, dz_k, dz_a;
            eval_pml_axis_device(ax0, px, pml_face_owners(info, mat_mask), dx_d, dx_k, dx_a);
            eval_pml_axis_device(ax1, py, pml_face_owners(info, mat_mask), dy_d, dy_k, dy_a);
            eval_pml_axis_device(ax2, pz, pml_face_owners(info, mat_mask), dz_d, dz_k, dz_a);
            if (dx_d > 0.0 || dy_d > 0.0 || dz_d > 0.0) {
                const double vf = info.control_volume;
                double delta_f = 0.0;
                if (dx_d > 0.0) {
                    const uint32_t ixp = dims.periodic[0] ? ((ix + 1u) % dims.nx) : (ix + 1u);
                    const uint64_t em = (static_cast<uint64_t>(iz) * dims.ny + iy) * dims.fx_nx + ix;
                    const uint64_t ep = (static_cast<uint64_t>(iz) * dims.ny + iy) * dims.fx_nx + ixp;
                    const double d_raw = ((sig_sym_xz[ep] - sig_rot_xz[ep]) - (sig_sym_xz[em] - sig_rot_xz[em])) * dims.inv_dx;
                    delta_f += vf * update_axis(dx_d, dx_k, dx_a, d_raw, psi_fz[3u * f + 0u]);
                }
                if (dy_d > 0.0) {
                    const uint32_t iyp = dims.periodic[1] ? ((iy + 1u) % dims.ny) : (iy + 1u);
                    const uint64_t em = (static_cast<uint64_t>(iz) * dims.fy_ny + iy) * dims.nx + ix;
                    const uint64_t ep = (static_cast<uint64_t>(iz) * dims.fy_ny + iyp) * dims.nx + ix;
                    const double d_raw = ((sig_sym_yz[ep] - sig_rot_yz[ep]) - (sig_sym_yz[em] - sig_rot_yz[em])) * dims.inv_dy;
                    delta_f += vf * update_axis(dy_d, dy_k, dy_a, d_raw, psi_fz[3u * f + 1u]);
                }
                if (dz_d > 0.0 && info.c_minus >= 0 && info.c_plus >= 0) {
                    const double d_raw = (cell_sigma_norm[3u * info.c_plus + 2u] - cell_sigma_norm[3u * info.c_minus + 2u]) * dims.inv_dz;
                    delta_f += vf * update_axis(dz_d, dz_k, dz_a, d_raw, psi_fz[3u * f + 2u]);
                }
                fz[f] += delta_f;
            }
        }
    }
}

__global__ void fdt_langevin_half_kick_kernel(
    const PaddedGridDims dims,
    const DeviceFaceInfo *__restrict__ faces_x,
    const DeviceFaceInfo *__restrict__ faces_y,
    const DeviceFaceInfo *__restrict__ faces_z,
    uint64_t n_fx, uint64_t n_fy, uint64_t n_fz,
    bool plane_stress_2d,
    double temperature_k, uint64_t seed,
    uint32_t step_id, uint32_t half_kick_id, double dt_sub,
    double *__restrict__ vx_pad,
    double *__restrict__ vy_pad,
    double *__restrict__ vz_pad)
{
    const uint64_t i = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    const uint64_t seed_mix = seed ^ (static_cast<uint64_t>(half_kick_id) * 0x9e3779b97f4a7c15ULL);
    if (i < n_fx) {
        const auto &info = faces_x[i];
        if (info.active && !info.is_dirichlet && info.thermal_mass_damping > 0.0 && info.mass > 0.0) {
            curandStatePhilox4_32_10_t st;
            curand_init(seed_mix, i, static_cast<unsigned long long>(step_id), &st);
            const double z = curand_normal_double(&st);
            const double dv = sqrt(info.thermal_mass_damping * kBoltzmann * temperature_k * dt_sub / info.mass) * z;
            vx_pad[dims.compact_fx_to_padded(static_cast<int32_t>(i))] += dv;
        }
    }
    if (i < n_fy) {
        const auto &info = faces_y[i];
        if (info.active && !info.is_dirichlet && info.thermal_mass_damping > 0.0 && info.mass > 0.0) {
            curandStatePhilox4_32_10_t st;
            curand_init(seed_mix, n_fx + i, static_cast<unsigned long long>(step_id), &st);
            const double z = curand_normal_double(&st);
            const double dv = sqrt(info.thermal_mass_damping * kBoltzmann * temperature_k * dt_sub / info.mass) * z;
            vy_pad[dims.compact_fy_to_padded(static_cast<int32_t>(i))] += dv;
        }
    }
    if (!plane_stress_2d && i < n_fz) {
        const auto &info = faces_z[i];
        if (info.active && !info.is_dirichlet && info.thermal_mass_damping > 0.0 && info.mass > 0.0) {
            curandStatePhilox4_32_10_t st;
            curand_init(seed_mix, n_fx + n_fy + i, static_cast<unsigned long long>(step_id), &st);
            const double z = curand_normal_double(&st);
            const double dv = sqrt(info.thermal_mass_damping * kBoltzmann * temperature_k * dt_sub / info.mass) * z;
            vz_pad[dims.compact_fz_to_padded(static_cast<int32_t>(i))] += dv;
        }
    }
}

} // namespace

bool elasto_absorbers_drives_init(
    Context &ctx,
    const fullmag_fdm_elastodynamics_desc_v1 &desc,
    const ElastodynamicsExtendedBinding *ext)
{
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr) return true;

    /* 1. Configure ADE-CFS-PML axes (skipping periodic axes!) */
    ws->pml.enabled = false;
    std::vector<PmlFaceProfile> profiles[3];
    std::vector<PmlBounds> pml_extents;

    double v_max = 1.0;
    for (size_t i = 1; i < ws->h_materials.size(); ++i) {
        v_max = std::max(v_max, ws->h_materials[i].v_max);
    }

    for (uint32_t i = 0; i < desc.boundary_condition_count; ++i) {
        const auto &bc = desc.boundary_conditions[i];
        const uint32_t bkind = (ext && ext->bc_kind_override) ? ext->bc_kind_override[i] : static_cast<uint32_t>(bc.kind);
        if (bkind != FULLMAG_FDM_MECH_BC_ADE_CFS_PML) continue;
        const double r0 = std::min(std::max(bc.target_reflection, 1.0e-12), 0.5);
        const double p = 3.0;
        const double alpha_max = 2.0 * kPi * std::max(bc.cfs_f0_hz, 0.0);

        for (int fc = 0; fc < 6; ++fc) {
            bool active_fc = false;
            if (ext != nullptr && ext->bc_faces_mask != nullptr) {
                active_fc = (ext->bc_faces_mask[6u * i + fc] != 0u);
            } else {
                active_fc = (bc.face_id == static_cast<uint32_t>(fc));
            }
            if (!active_fc) continue;
            const int axis = fc / 2;
            if (ws->periodic[axis]) continue; /* Strictly skip periodic axes! */
            const double h_axis = (axis == 0) ? ws->dx : ((axis == 1) ? ws->dy : ws->dz);
            const double width = (ext && ext->bc_pml_width_m && ext->bc_pml_width_m[i] > 0.0)
                                 ? ext->bc_pml_width_m[i]
                                 : std::max(static_cast<double>(bc.absorber_cells) * h_axis, 1.0e-15);
            const double d_max = -(p + 1.0) * v_max * std::log(r0) / (2.0 * width);
            const bool is_plus = (fc % 2) == 1;
            ws->pml.enabled = true;
            if (pml_extents.empty()) {
                pml_extents = pml_bounds(ws->h_material_id_mask, ws->h_materials.size() - 1, ws->origin,
                    {ws->nx, ws->ny, ws->nz}, {ws->dx, ws->dy, ws->dz}, ext && ext->bc_owner_material_id);
            }
            const uint32_t owner = ext && ext->bc_owner_material_id ? ext->bc_owner_material_id[i] : 0;
            if (owner >= pml_extents.size() || !std::isfinite(pml_extents[owner][is_plus][axis])) {
                ctx.last_error = "fdm_gpu_cuda: empty or unknown PML material";
                return false;
            }
            profiles[axis].push_back({owner, is_plus, pml_extents[owner][is_plus][axis], width, d_max, alpha_max});
        }
    }

    if (ws->pml.enabled) {
        for (int a = 0; a < 3; ++a) {
            if (profiles[a].empty()) continue;
            auto &axis = ws->pml.axes[a];
            const size_t bytes = profiles[a].size() * sizeof(PmlFaceProfile);
            auto err = context_gpu_workspace_cuda_malloc(ctx, reinterpret_cast<void **>(&axis.profiles), bytes);
            if (err == cudaSuccess)
                err = fullmag_fdm_receipt_cuda_memcpy(ctx, axis.profiles, profiles[a].data(), bytes, cudaMemcpyHostToDevice);
            if (err != cudaSuccess) { set_abs_cuda_error(ctx, "pml_profiles", err); return false; }
            axis.count = static_cast<uint32_t>(profiles[a].size());
        }
        auto alloc_pml = [&](double *&ptr, uint64_t count, const char *label) -> bool {
            const uint64_t n = std::max<uint64_t>(count, 1u);
            const cudaError_t err = context_gpu_workspace_cuda_malloc(ctx, reinterpret_cast<void **>(&ptr), n * sizeof(double));
            if (err != cudaSuccess) { set_abs_cuda_error(ctx, label, err); return false; }
            cudaMemset(ptr, 0, n * sizeof(double));
            return true;
        };
        if (!alloc_pml(ws->pml.psi_cell_eps, 3u * ws->n_cells, "pml.cell") ||
            !alloc_pml(ws->pml.psi_cell_eps_pre, 3u * ws->n_cells, "pml.cell_pre") ||
            !alloc_pml(ws->pml.psi_cell_eps_pred, 3u * ws->n_cells, "pml.cell_pred") ||
            !alloc_pml(ws->pml.psi_face_x, 3u * ws->n_fx, "pml.fx") ||
            !alloc_pml(ws->pml.psi_face_y, 3u * ws->n_fy, "pml.fy") ||
            !alloc_pml(ws->pml.psi_face_z, 3u * ws->n_fz, "pml.fz") ||
            !alloc_pml(ws->pml.psi_face_x_pre, 3u * ws->n_fx, "pml.fx_pre") ||
            !alloc_pml(ws->pml.psi_face_y_pre, 3u * ws->n_fy, "pml.fy_pre") ||
            !alloc_pml(ws->pml.psi_face_z_pre, 3u * ws->n_fz, "pml.fz_pre") ||
            !alloc_pml(ws->pml.psi_face_x_pred, 3u * ws->n_fx, "pml.fx_pred") ||
            !alloc_pml(ws->pml.psi_face_y_pred, 3u * ws->n_fy, "pml.fy_pred") ||
            !alloc_pml(ws->pml.psi_face_z_pred, 3u * ws->n_fz, "pml.fz_pred")) {
            return false;
        }
        for (int fam = 0; fam < 3; ++fam) {
            if (!alloc_pml(ws->pml.psi_edge_gamma[fam], 2u * ws->n_edges[fam], "pml.edge") ||
                !alloc_pml(ws->pml.psi_edge_gamma_pre[fam], 2u * ws->n_edges[fam], "pml.edge_pre") ||
                !alloc_pml(ws->pml.psi_edge_gamma_pred[fam], 2u * ws->n_edges[fam], "pml.edge_pred")) {
                return false;
            }
        }
    }

    /* 2. Upload compiled acoustic drives (if provided via extended binding) */
    auto &drv = ws->drives;
    drv.has_any = false;
    drv.has_cell_stresses = false;
    drv.has_ghost_tractions = false;
    drv.has_face_forces = false;
    if (ext != nullptr && ext->drive_meta_count > 0u && ext->drive_meta != nullptr) {
        drv.meta_count = ext->drive_meta_count;
        drv.host_meta.assign(ext->drive_meta, ext->drive_meta + ext->drive_meta_count);
        if (ext->drive_table_count > 0u && ext->drive_table_t != nullptr && ext->drive_table_v != nullptr) {
            drv.host_table_t.assign(ext->drive_table_t, ext->drive_table_t + ext->drive_table_count);
            drv.host_table_v.assign(ext->drive_table_v, ext->drive_table_v + ext->drive_table_count);
        }
        cudaError_t err = context_gpu_workspace_cuda_malloc(
            ctx, reinterpret_cast<void **>(&drv.d_meta), drv.meta_count * sizeof(DeviceAcousticDriveMeta));
        if (err != cudaSuccess) { set_abs_cuda_error(ctx, "drives.meta", err); return false; }
        err = fullmag_fdm_receipt_cuda_memcpy(
            ctx, drv.d_meta, drv.host_meta.data(), drv.meta_count * sizeof(DeviceAcousticDriveMeta),
            cudaMemcpyHostToDevice);
        if (err != cudaSuccess) { set_abs_cuda_error(ctx, "drives.meta.h2d", err); return false; }

        if (!drv.host_table_t.empty()) {
            const size_t tbytes = drv.host_table_t.size() * sizeof(double);
            err = context_gpu_workspace_cuda_malloc(ctx, reinterpret_cast<void **>(&drv.d_table_t), tbytes);
            if (err != cudaSuccess) { set_abs_cuda_error(ctx, "drives.table_t", err); return false; }
            err = fullmag_fdm_receipt_cuda_memcpy(ctx, drv.d_table_t, drv.host_table_t.data(), tbytes, cudaMemcpyHostToDevice);
            if (err != cudaSuccess) { set_abs_cuda_error(ctx, "drives.table_t.h2d", err); return false; }
            err = context_gpu_workspace_cuda_malloc(ctx, reinterpret_cast<void **>(&drv.d_table_v), tbytes);
            if (err != cudaSuccess) { set_abs_cuda_error(ctx, "drives.table_v", err); return false; }
            err = fullmag_fdm_receipt_cuda_memcpy(ctx, drv.d_table_v, drv.host_table_v.data(), tbytes, cudaMemcpyHostToDevice);
            if (err != cudaSuccess) { set_abs_cuda_error(ctx, "drives.table_v.h2d", err); return false; }
        }

        err = context_gpu_workspace_cuda_malloc(
            ctx, reinterpret_cast<void **>(&drv.d_drive_factors), 2u * drv.meta_count * sizeof(double));
        if (err != cudaSuccess) { set_abs_cuda_error(ctx, "drives.factors", err); return false; }
        cudaMemset(drv.d_drive_factors, 0, 2u * drv.meta_count * sizeof(double));

        if (ext->drive_face_count > 0u && ext->drive_face_entries != nullptr) {
            drv.face_entry_count = ext->drive_face_count;
            const size_t bytes = drv.face_entry_count * sizeof(DeviceDriveFaceEntry);
            err = context_gpu_workspace_cuda_malloc(ctx, reinterpret_cast<void **>(&drv.d_face_entries), bytes);
            if (err != cudaSuccess) { set_abs_cuda_error(ctx, "drives.faces", err); return false; }
            err = fullmag_fdm_receipt_cuda_memcpy(ctx, drv.d_face_entries, ext->drive_face_entries, bytes, cudaMemcpyHostToDevice);
            if (err != cudaSuccess) { set_abs_cuda_error(ctx, "drives.faces.h2d", err); return false; }
            drv.has_face_forces = true;
        }
        if (ext->drive_ghost_count > 0u && ext->drive_ghost_entries != nullptr) {
            drv.ghost_entry_count = ext->drive_ghost_count;
            const size_t bytes = drv.ghost_entry_count * sizeof(DeviceDriveGhostEntry);
            err = context_gpu_workspace_cuda_malloc(ctx, reinterpret_cast<void **>(&drv.d_ghost_entries), bytes);
            if (err != cudaSuccess) { set_abs_cuda_error(ctx, "drives.ghosts", err); return false; }
            err = fullmag_fdm_receipt_cuda_memcpy(ctx, drv.d_ghost_entries, ext->drive_ghost_entries, bytes, cudaMemcpyHostToDevice);
            if (err != cudaSuccess) { set_abs_cuda_error(ctx, "drives.ghosts.h2d", err); return false; }
            drv.has_ghost_tractions = true;
        }
        if (ext->drive_cell_count > 0u && ext->drive_cell_entries != nullptr) {
            drv.cell_entry_count = ext->drive_cell_count;
            const size_t bytes = drv.cell_entry_count * sizeof(DeviceDriveCellStressEntry);
            err = context_gpu_workspace_cuda_malloc(ctx, reinterpret_cast<void **>(&drv.d_cell_entries), bytes);
            if (err != cudaSuccess) { set_abs_cuda_error(ctx, "drives.cells", err); return false; }
            err = fullmag_fdm_receipt_cuda_memcpy(ctx, drv.d_cell_entries, ext->drive_cell_entries, bytes, cudaMemcpyHostToDevice);
            if (err != cudaSuccess) { set_abs_cuda_error(ctx, "drives.cells.h2d", err); return false; }
            drv.has_cell_stresses = true;
        }
        drv.has_any = drv.has_face_forces || drv.has_ghost_tractions || drv.has_cell_stresses;
    }

    return true;
}

void elasto_absorbers_drives_free(Context &ctx) {
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr) return;
    auto freep = [&](auto *&p) {
        if (p != nullptr) {
            (void)context_gpu_workspace_cuda_free(ctx, p);
            p = nullptr;
        }
    };
    for (auto &axis : ws->pml.axes) { freep(axis.profiles); axis.count = 0; }
    freep(ws->pml.psi_cell_eps); freep(ws->pml.psi_cell_eps_pre); freep(ws->pml.psi_cell_eps_pred);
    freep(ws->pml.psi_face_x); freep(ws->pml.psi_face_y); freep(ws->pml.psi_face_z);
    freep(ws->pml.psi_face_x_pre); freep(ws->pml.psi_face_y_pre); freep(ws->pml.psi_face_z_pre);
    freep(ws->pml.psi_face_x_pred); freep(ws->pml.psi_face_y_pred); freep(ws->pml.psi_face_z_pred);
    for (int fam = 0; fam < 3; ++fam) {
        freep(ws->pml.psi_edge_gamma[fam]);
        freep(ws->pml.psi_edge_gamma_pre[fam]);
        freep(ws->pml.psi_edge_gamma_pred[fam]);
    }
    ws->pml.enabled = false;

    auto &drv = ws->drives;
    freep(drv.d_meta); freep(drv.d_table_t); freep(drv.d_table_v);
    freep(drv.d_face_entries); freep(drv.d_ghost_entries); freep(drv.d_cell_entries);
    freep(drv.d_drive_factors);
    drv.host_meta.clear(); drv.host_table_t.clear(); drv.host_table_v.clear();
    drv.has_any = false;
}

bool elasto_eval_drives_at_time(Context &ctx, double time_s, cudaStream_t stream) {
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr || !ws->drives.has_any || ws->drives.meta_count == 0u) return true;

    /* Fail-closed domain validation for Tabulated envelopes with Extrapolation::Error (0 H2D bytes!) */
    for (const auto &m : ws->drives.host_meta) {
        if (m.env_kind == 6u && m.extrap_mode == 2u && m.table_count > 0u) {
            const double t0 = ws->drives.host_table_t[m.table_offset];
            const double t1 = ws->drives.host_table_t[m.table_offset + m.table_count - 1u];
            if (time_s < t0 || time_s > t1) {
                ctx.last_error = "fdm_gpu_cuda.drives: tabulated time envelope evaluated outside domain with extrapolation=error";
                return false;
            }
        }
    }

    const uint32_t threads = 64u;
    const uint32_t blocks = (ws->drives.meta_count + threads - 1u) / threads;
    eval_drive_time_factors_kernel<<<blocks, threads, 0, stream>>>(
        ws->drives.d_meta, ws->drives.meta_count,
        ws->drives.d_table_t, ws->drives.d_table_v,
        time_s, ws->drives.d_drive_factors);
    const cudaError_t err = cudaGetLastError();
    if (err != cudaSuccess) { set_abs_cuda_error(ctx, "eval_drives", err); return false; }
    return true;
}

bool elasto_apply_drive_cell_stresses(Context &ctx, double *d_cell_sigma_norm, cudaStream_t stream) {
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr || !ws->drives.has_cell_stresses || ws->drives.cell_entry_count == 0u) return true;
    const uint32_t threads = 256u;
    const uint32_t blocks = (ws->drives.cell_entry_count + threads - 1u) / threads;
    apply_drive_cell_stresses_kernel<<<blocks, threads, 0, stream>>>(
        ws->drives.d_cell_entries, ws->drives.cell_entry_count,
        ws->drives.d_drive_factors, d_cell_sigma_norm);
    const cudaError_t err = cudaGetLastError();
    if (err != cudaSuccess) { set_abs_cuda_error(ctx, "drive_cells", err); return false; }
    return true;
}

bool elasto_apply_drive_cell_stresses_voigt(
    Context &ctx, double *d_cell_drive_stress_voigt, cudaStream_t stream)
{
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr || d_cell_drive_stress_voigt == nullptr) return true;
    if (!ws->drives.has_cell_stresses || ws->drives.cell_entry_count == 0u) return true;
    cudaMemsetAsync(d_cell_drive_stress_voigt, 0, 6u * ws->n_cells * sizeof(double), stream);
    const uint32_t threads = 256u;
    const uint32_t blocks = (ws->drives.cell_entry_count + threads - 1u) / threads;
    apply_drive_cell_stresses_voigt_kernel<<<blocks, threads, 0, stream>>>(
        ws->drives.d_cell_entries, ws->drives.cell_entry_count,
        ws->drives.d_drive_factors, d_cell_drive_stress_voigt);
    const cudaError_t err = cudaGetLastError();
    if (err != cudaSuccess) { set_abs_cuda_error(ctx, "drive_cells_voigt", err); return false; }
    return true;
}

bool elasto_apply_drive_face_forces(
    Context &ctx, double *d_fx, double *d_fy, double *d_fz, cudaStream_t stream)
{
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr || !ws->drives.has_face_forces || ws->drives.face_entry_count == 0u) return true;
    const uint32_t threads = 256u;
    const uint32_t blocks = (ws->drives.face_entry_count + threads - 1u) / threads;
    apply_drive_face_forces_kernel<<<blocks, threads, 0, stream>>>(
        ws->drives.d_face_entries, ws->drives.face_entry_count,
        ws->drives.d_drive_factors, d_fx, d_fy, d_fz);
    const cudaError_t err = cudaGetLastError();
    if (err != cudaSuccess) { set_abs_cuda_error(ctx, "drive_faces", err); return false; }
    return true;
}

bool elasto_apply_drive_ghost_tractions(Context &ctx, double *d_bdy_dyn_traction, cudaStream_t stream) {
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr || !ws->drives.has_ghost_tractions || ws->n_ghost == 0u) return true;
    cudaMemsetAsync(d_bdy_dyn_traction, 0, 2u * ws->n_ghost * sizeof(double), stream);
    const uint32_t threads = 256u;
    const uint32_t blocks = (ws->drives.ghost_entry_count + threads - 1u) / threads;
    apply_drive_ghost_tractions_kernel<<<blocks, threads, 0, stream>>>(
        ws->drives.d_ghost_entries, ws->drives.ghost_entry_count,
        ws->drives.d_drive_factors, d_bdy_dyn_traction);
    const cudaError_t err = cudaGetLastError();
    if (err != cudaSuccess) { set_abs_cuda_error(ctx, "drive_ghosts", err); return false; }
    return true;
}

bool elasto_apply_pml_strain_stretch(
    Context &ctx, double *d_cell_eps_voigt, double dt_step, bool advance_memory, cudaStream_t stream)
{
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr || !ws->pml.enabled) return true;
    const uint32_t threads = 256u;
    const uint32_t blocks = static_cast<uint32_t>((ws->n_cells + threads - 1u) / threads);
    pml_stretch_cell_strains_kernel<<<blocks, threads, 0, stream>>>(
        ws->nx, ws->ny, ws->nz,
        ws->origin[0], ws->origin[1], ws->origin[2],
        ws->dx, ws->dy, ws->dz,
        ws->pml.axes[0], ws->pml.axes[1], ws->pml.axes[2],
        ws->d_material_id_mask, dt_step, advance_memory,
        ws->pml.psi_cell_eps, d_cell_eps_voigt);
    const cudaError_t err = cudaGetLastError();
    if (err != cudaSuccess) { set_abs_cuda_error(ctx, "pml_strain", err); return false; }
    return true;
}

bool elasto_apply_pml_edge_stretch(
    Context &ctx, double dt_step, bool advance_memory, cudaStream_t stream)
{
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr || !ws->pml.enabled) return true;
    const PaddedGridDims dims = make_padded_dims(*ws);
    const uint32_t threads = 256u;
    for (uint8_t fam = 0u; fam < 3u; ++fam) {
        if (ws->n_edges[fam] == 0u) continue;
        const uint8_t p = (fam == kEdgeYz) ? 1u : 0u;
        const uint8_t q = (fam == kEdgeXy) ? 1u : 2u;
        const uint32_t blocks = static_cast<uint32_t>((ws->n_edges[fam] + threads - 1u) / threads);
        pml_stretch_edge_kinematics_kernel<<<blocks, threads, 0, stream>>>(
            dims, fam, ws->edge_dims[fam][0], ws->edge_dims[fam][1], ws->edge_dims[fam][2],
            ws->origin[0], ws->origin[1], ws->origin[2], ws->dx, ws->dy, ws->dz,
            ws->pml.axes[p], ws->pml.axes[q], ws->d_edges[fam], ws->d_material_id_mask,
            ws->u.x, ws->u.y, ws->u.z, dt_step, advance_memory,
            ws->pml.psi_edge_gamma[fam], ws->d_edge_eps[fam], ws->d_edge_omega[fam]);
    }
    const cudaError_t err = cudaGetLastError();
    if (err != cudaSuccess) { set_abs_cuda_error(ctx, "pml_edge", err); return false; }
    return true;
}

bool elasto_apply_pml_stress_divergence(
    Context &ctx, double *d_fx, double *d_fy, double *d_fz,
    double dt_step, bool advance_memory, cudaStream_t stream)
{
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr || !ws->pml.enabled) return true;
    const PaddedGridDims dims = make_padded_dims(*ws);
    const uint32_t max_x = std::max(ws->fx_nx, ws->nx);
    const uint32_t max_y = std::max(ws->fy_ny, ws->ny);
    const uint32_t max_z = std::max(ws->fz_nz, ws->nz);
    const dim3 blk(16u, 16u, 1u);
    const dim3 grd((max_x + blk.x - 1u) / blk.x, (max_y + blk.y - 1u) / blk.y, max_z);
    pml_stress_divergence_kernel<<<grd, blk, 0, stream>>>(
        dims, ws->origin[0], ws->origin[1], ws->origin[2], ws->dx, ws->dy, ws->dz,
        ws->pml.axes[0], ws->pml.axes[1], ws->pml.axes[2], ws->d_material_id_mask,
        ws->d_faces_x, ws->d_faces_y, ws->d_faces_z,
        ws->d_cell_sigma_norm,
        ws->d_edge_sigma_sym[0], ws->d_edge_sigma_sym[1], ws->d_edge_sigma_sym[2],
        ws->d_edge_sigma_rot[0], ws->d_edge_sigma_rot[1], ws->d_edge_sigma_rot[2],
        ws->plane_stress_2d, dt_step, advance_memory,
        ws->pml.psi_face_x, ws->pml.psi_face_y, ws->pml.psi_face_z,
        d_fx, d_fy, d_fz);
    const cudaError_t err = cudaGetLastError();
    if (err != cudaSuccess) { set_abs_cuda_error(ctx, "pml_div", err); return false; }
    return true;
}

bool elasto_add_fdt_langevin_half_kick(
    Context &ctx, double dt_sub, uint32_t step_id, uint32_t half_kick_id, cudaStream_t stream)
{
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr || !ws->thermal_bath_active || ws->temperature_k <= 0.0 || dt_sub <= 0.0) return true;
    const PaddedGridDims dims = make_padded_dims(*ws);
    const uint64_t max_faces = std::max(ws->n_fx, std::max(ws->n_fy, ws->n_fz));
    const uint32_t threads = 256u;
    const uint32_t blocks = static_cast<uint32_t>((max_faces + threads - 1u) / threads);
    fdt_langevin_half_kick_kernel<<<blocks, threads, 0, stream>>>(
        dims, ws->d_faces_x, ws->d_faces_y, ws->d_faces_z,
        ws->n_fx, ws->n_fy, ws->n_fz, ws->plane_stress_2d,
        ws->temperature_k, ws->thermal_seed, step_id, half_kick_id, dt_sub,
        ws->v.x, ws->v.y, ws->v.z);
    const cudaError_t err = cudaGetLastError();
    if (err != cudaSuccess) { set_abs_cuda_error(ctx, "fdt_half_kick", err); return false; }
    return true;
}

} // namespace elastodynamics
} // namespace fdm
} // namespace fullmag
