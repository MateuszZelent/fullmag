/*
 * verlet_3p5d_fp64.cu — Race-free 2-kernel 3.5D ping-pong FP64 Velocity-Verlet,
 * L-stable viscoelastic BDF2 free-surface closure (Variant A Jacobi + a-posteriori
 * residual check + Variant B exact 3x3 fallback), localized theta_c, PlaneStress2D,
 * Melcher O(omega^2) corner weights, and Hermite multirate corrector.
 *
 * Shared memory budget per block (32 x 8 x 1 threads, 3 rolling z-slices, stride 35):
 *   - 35 * 10 * 3 * 3 * 8 B = 25,200 B = 24.61 KiB (u only)
 *   - 35 * 10 * 3 * 6 * 8 B = 50,400 B = 49.22 KiB (u + v for Kelvin-Voigt)
 */

#include "elastodynamics_gpu.hpp"

#include <curand_kernel.h>

#include <algorithm>
#include <cmath>
#include <limits>

namespace fullmag {
namespace fdm {

extern void set_cuda_error(Context &ctx, const char *operation, cudaError_t err);

namespace elastodynamics {

namespace {

static constexpr uint32_t kTileX = 32u;
static constexpr uint32_t kTileY = 8u;
static constexpr uint32_t kSmemStrideX = 35u; /* 32 + 2 halo + 1 bank-conflict pad */
static constexpr uint32_t kSmemHeightY = 10u; /* 8 + 2 halo */
static constexpr size_t kSmemBytes24K = kSmemStrideX * kSmemHeightY * 3u * 3u * sizeof(double); /* 25200 B = 24.61 KiB */
static constexpr size_t kSmemBytes49K = kSmemStrideX * kSmemHeightY * 3u * 6u * sizeof(double); /* 50400 B = 49.22 KiB */

__device__ inline double philox_thermal_impulse(
    bool active,
    double temperature_k,
    uint64_t seed,
    uint32_t step_id,
    uint32_t half_kick_id,
    uint64_t face_global_id,
    double rayleigh_gamma,
    double mass,
    double dt_sub)
{
    if (!active || temperature_k <= 0.0 || rayleigh_gamma <= 0.0 || mass <= 0.0 || dt_sub <= 0.0) {
        return 0.0;
    }
    /* FDT Langevin half-kick velocity noise:
     *   Var(dv_half) = (2 * gamma * k_B * T / m) * (dt / 2) = gamma * k_B * T * dt / m */
    const double sigma_v = sqrt((rayleigh_gamma * kBoltzmann * temperature_k * dt_sub) / mass);
    curandStatePhilox4_32_10_t rng;
    const uint64_t seq = (static_cast<uint64_t>(step_id) << 33) ^
                         (static_cast<uint64_t>(half_kick_id) << 31) ^
                         face_global_id;
    curand_init(seed, seq, 0ULL, &rng);
    return sigma_v * curand_normal_double(&rng);
}

/* ── Kernel 1: Race-free 3.5D Ping-Pong Half-Kick 1 + Drift (24.61 KiB smem) ── */
__global__ void verlet_half_kick1_drift_3p5d_fp64_kernel(
    const PaddedGridDims dims,
    const DeviceFaceInfo *__restrict__ faces_x,
    const DeviceFaceInfo *__restrict__ faces_y,
    const DeviceFaceInfo *__restrict__ faces_z,
    const double *__restrict__ ux_in,
    const double *__restrict__ uy_in,
    const double *__restrict__ uz_in,
    const double *__restrict__ vx_in,
    const double *__restrict__ vy_in,
    const double *__restrict__ vz_in,
    const double *__restrict__ fx_in,
    const double *__restrict__ fy_in,
    const double *__restrict__ fz_in,
    double *__restrict__ ux_out,
    double *__restrict__ uy_out,
    double *__restrict__ uz_out,
    double *__restrict__ vx_out,
    double *__restrict__ vy_out,
    double *__restrict__ vz_out,
    double dt_sub,
    bool plane_stress_2d,
    bool thermal_active,
    double temperature_k,
    uint64_t thermal_seed,
    uint32_t step_id)
{
    extern __shared__ double smem[];
    const uint32_t tx = threadIdx.x;
    const uint32_t ty = threadIdx.y;
    const uint32_t ix = blockIdx.x * kTileX + tx;
    const uint32_t iy = blockIdx.y * kTileY + ty;
    const double half_dt = 0.5 * dt_sub;
    const uint64_t off_y = static_cast<uint64_t>(dims.fx_nx) * dims.ny * dims.nz;
    const uint64_t off_z = off_y + static_cast<uint64_t>(dims.nx) * dims.fy_ny * dims.nz;

    const uint32_t max_z = (dims.fz_nz > dims.nz) ? dims.fz_nz : dims.nz;
    /* Stage active z-planes through 3.5D rolling tile cache (24.61 KiB) */
    for (uint32_t iz = 0; iz < max_z; ++iz) {
        const uint32_t slot = (iz % 3u) * (kSmemHeightY * kSmemStrideX) + (ty + 1u) * kSmemStrideX + (tx + 1u);

        /* x-face update */
        if (ix < dims.fx_nx && iy < dims.ny && iz < dims.nz) {
            const uint64_t f = (static_cast<uint64_t>(iz) * dims.ny + iy) * dims.fx_nx + ix;
            const uint64_t p = dims.idx_fx_xyz(ix, iy, iz);
            const auto &info = faces_x[f];
            if (!info.active) {
                ux_out[p] = 0.0; vx_out[p] = 0.0;
            } else if (info.is_dirichlet) {
                ux_out[p] = info.dirichlet_value; vx_out[p] = 0.0;
            } else {
                const double u0 = ux_in[p];
                const double v0 = vx_in[p];
                smem[slot] = u0;
                const double gamma = info.rayleigh_damping + info.abl_damping +
                                     info.impedance_normal / info.mass;
                const double c_half = 0.25 * gamma * dt_sub;
                const double noise = philox_thermal_impulse(
                    thermal_active, temperature_k, thermal_seed, step_id, 1u, f,
                    info.rayleigh_damping, info.mass, dt_sub);
                const double v_half = ((1.0 - c_half) * v0 + (half_dt / info.mass) * fx_in[f] + noise)
                                      / (1.0 + c_half);
                vx_out[p] = v_half;
                ux_out[p] = smem[slot] + dt_sub * v_half;
            }
        }

        /* y-face update */
        if (ix < dims.nx && iy < dims.fy_ny && iz < dims.nz) {
            const uint64_t f = (static_cast<uint64_t>(iz) * dims.fy_ny + iy) * dims.nx + ix;
            const uint64_t p = dims.idx_fy_xyz(ix, iy, iz);
            const auto &info = faces_y[f];
            if (!info.active) {
                uy_out[p] = 0.0; vy_out[p] = 0.0;
            } else if (info.is_dirichlet) {
                uy_out[p] = info.dirichlet_value; vy_out[p] = 0.0;
            } else {
                const double u0 = uy_in[p];
                const double v0 = vy_in[p];
                const double gamma = info.rayleigh_damping + info.abl_damping +
                                     info.impedance_normal / info.mass;
                const double c_half = 0.25 * gamma * dt_sub;
                const double noise = philox_thermal_impulse(
                    thermal_active, temperature_k, thermal_seed, step_id, 1u, off_y + f,
                    info.rayleigh_damping, info.mass, dt_sub);
                const double v_half = ((1.0 - c_half) * v0 + (half_dt / info.mass) * fy_in[f] + noise)
                                      / (1.0 + c_half);
                vy_out[p] = v_half;
                uy_out[p] = u0 + dt_sub * v_half;
            }
        }

        /* z-face update */
        if (!plane_stress_2d && ix < dims.nx && iy < dims.ny && iz < dims.fz_nz) {
            const uint64_t f = (static_cast<uint64_t>(iz) * dims.ny + iy) * dims.nx + ix;
            const uint64_t p = dims.idx_fz_xyz(ix, iy, iz);
            const auto &info = faces_z[f];
            if (!info.active) {
                uz_out[p] = 0.0; vz_out[p] = 0.0;
            } else if (info.is_dirichlet) {
                uz_out[p] = info.dirichlet_value; vz_out[p] = 0.0;
            } else {
                const double u0 = uz_in[p];
                const double v0 = vz_in[p];
                const double gamma = info.rayleigh_damping + info.abl_damping +
                                     info.impedance_normal / info.mass;
                const double c_half = 0.25 * gamma * dt_sub;
                const double noise = philox_thermal_impulse(
                    thermal_active, temperature_k, thermal_seed, step_id, 1u, off_z + f,
                    info.rayleigh_damping, info.mass, dt_sub);
                const double v_half = ((1.0 - c_half) * v0 + (half_dt / info.mass) * fz_in[f] + noise)
                                      / (1.0 + c_half);
                vz_out[p] = v_half;
                uz_out[p] = u0 + dt_sub * v_half;
            }
        }
        __syncthreads();
    }
}

/* ── Boundary Ghost Shear Closure Kernel (L-stable BDF2 + Variant A Jacobi + Variant B 3x3 Fallback) ── */
__global__ void solve_boundary_ghost_shear_jacobi_kernel(
    const PaddedGridDims dims,
    const DeviceGhostEdgeRef *__restrict__ ghost_refs,
    uint32_t n_ghost,
    const DeviceEdgeInfo *__restrict__ edges_yz,
    const DeviceEdgeInfo *__restrict__ edges_xz,
    const DeviceEdgeInfo *__restrict__ edges_xy,
    const uint16_t *__restrict__ mat_mask,
    const DeviceElasticMaterial *__restrict__ materials,
    const double *__restrict__ theta_cell,
    const double *__restrict__ ux,
    const double *__restrict__ uy,
    const double *__restrict__ uz,
    const double *__restrict__ vx,
    const double *__restrict__ vy,
    const double *__restrict__ vz,
    const double *__restrict__ m_mech,
    const double *__restrict__ static_cell_stress,
    const double *__restrict__ dyn_ghost_traction, /* 2 * n_ghost: (tp, tq) */
    bool has_dyn_traction,
    bool has_any_kv,
    double dt_step,
    bool use_bdf2,
    bool update_history,
    const double *__restrict__ anis_cell_shear_buf,
    double *__restrict__ ghost_eps_out,
    double *__restrict__ bdf2_hist_buf)
{
    const uint32_t gi = blockIdx.x * blockDim.x + threadIdx.x;
    if (gi >= n_ghost) return;

    const auto &gref = ghost_refs[gi];
    const DeviceEdgeInfo *elist =
        (gref.family == kEdgeYz) ? edges_yz :
        ((gref.family == kEdgeXz) ? edges_xz : edges_xy);
    const auto &e = elist[gref.edge_idx];
    const uint32_t shear_v = (gref.family == kEdgeYz) ? 3u : ((gref.family == kEdgeXz) ? 4u : 5u);

    /* Accumulate prescribed tangential traction (static + dynamic) with exact outward normal sign!
     * On GhostQ: sigma_sym + sigma_rot = sign_q * t_p^ext.
     * On GhostP: sigma_sym - sigma_rot = sign_p * t_q^ext. */
    double t_tang = 0.0;
    const double dtp = has_dyn_traction ? dyn_ghost_traction[2u * gi + 0u] : 0.0;
    const double dtq = has_dyn_traction ? dyn_ghost_traction[2u * gi + 1u] : 0.0;
    if (e.kind == kEdgeGhostQ) {
        t_tang = static_cast<double>(e.sign_q) * (gref.static_t_p_on_q + dtp);
    } else if (e.kind == kEdgeGhostP) {
        t_tang = static_cast<double>(e.sign_p) * (gref.static_t_q_on_p + dtq);
    } else {
        /* CornerBothFree: average signed tangential tractions on both free faces */
        t_tang = 0.5 * (static_cast<double>(e.sign_q) * (gref.static_t_p_on_q + dtp) +
                        static_cast<double>(e.sign_p) * (gref.static_t_q_on_p + dtq));
    }

    double sig_mel_avg = 0.0;
    double aniso_rhs_avg = 0.0;
    double aniso_visc_rhs_avg = 0.0;
    double rot_lin_coeff = 0.0;
    double rot_const_avg = 0.0;
    bool cell_has_aniso = false;

    for (uint8_t k = 0; k < e.n_mech; ++k) {
        const int32_t c = e.cells[k];
        if (c < 0) continue;
        const uint16_t mid = mat_mask[c];
        if (mid == 0u) continue;
        const auto &mat = materials[mid];
        const double th = theta_cell[c];

        double sig_mel[6]{};
        if (m_mech != nullptr) {
            const double m_lab[3] = {m_mech[3u * c + 0u], m_mech[3u * c + 1u], m_mech[3u * c + 2u]};
            eval_symmetric_mel_stress_only_device(mat, m_lab, sig_mel);
        }
        double s_static = static_cell_stress ? static_cell_stress[6u * c + shear_v] : 0.0;
        sig_mel_avg += (sig_mel[shear_v] + s_static);

        if (mat.has_aniso_coupling || mat.has_aniso_kv) {
            cell_has_aniso = true;
            const uint32_t cx = static_cast<uint32_t>(c % dims.nx);
            const uint32_t cy = static_cast<uint32_t>((c / dims.nx) % dims.ny);
            const uint32_t cz = static_cast<uint32_t>(c / (static_cast<uint64_t>(dims.nx) * dims.ny));
            const uint32_t cxp = dims.periodic[0] ? ((cx + 1u) % dims.nx) : (cx + 1u);
            const uint32_t cyp = dims.periodic[1] ? ((cy + 1u) % dims.ny) : (cy + 1u);
            const uint32_t czp = dims.periodic[2] ? ((cz + 1u) % dims.nz) : (cz + 1u);

            const double en[3] = {
                (ux[dims.idx_fx_xyz(cxp, cy, cz)] - ux[dims.idx_fx_xyz(cx, cy, cz)]) * dims.inv_dx,
                (uy[dims.idx_fy_xyz(cx, cyp, cz)] - uy[dims.idx_fy_xyz(cx, cy, cz)]) * dims.inv_dy,
                (uz[dims.idx_fz_xyz(cx, cy, czp)] - uz[dims.idx_fz_xyz(cx, cy, cz)]) * dims.inv_dz,
            };
            const double vn[3] = {
                (vx[dims.idx_fx_xyz(cxp, cy, cz)] - vx[dims.idx_fx_xyz(cx, cy, cz)]) * dims.inv_dx,
                (vy[dims.idx_fy_xyz(cx, cyp, cz)] - vy[dims.idx_fy_xyz(cx, cy, cz)]) * dims.inv_dy,
                (vz[dims.idx_fz_xyz(cx, cy, czp)] - vz[dims.idx_fz_xyz(cx, cy, cz)]) * dims.inv_dz,
            };
            double s_an = 0.0, s_av = 0.0;
            for (int j = 0; j < 3; ++j) {
                s_an += th * mat.delta_c_anis[shear_v][j] * en[j];
                s_av += th * mat.delta_eta_anis[shear_v][j] * vn[j];
            }
            /* Off-diagonal shear-shear couplings from other shear families */
            for (int sh = 3; sh < 6; ++sh) {
                if (static_cast<uint32_t>(sh) == shear_v) continue;
                const double g_other = anis_cell_shear_buf[3u * c + (sh - 3)];
                s_an += th * mat.delta_c_anis[shear_v][sh] * g_other;
            }
            aniso_rhs_avg += s_an;
            aniso_visc_rhs_avg += s_av;
        }

        /* Melcher rotational stress contribution on single-free edges (GhostQ / GhostP) */
        if (mat.include_rotation && m_mech != nullptr && e.kind != kEdgeCornerBothFree) {
            const double m_lab[3] = {m_mech[3u * c + 0u], m_mech[3u * c + 1u], m_mech[3u * c + 2u]};
            double g1 = 0.0, g2 = 0.0;
            edge_known_gammas_device(e, dims, ux, uy, uz, false, g1, g2);
            const double omega0[3] = {0.0, 0.0, 0.0};
            double er0 = 0.0, sr0[3]{}, dm0[3]{};
            eval_rotational_mel_device(mat, m_lab, omega0, er0, sr0, dm0);
            /* Linearized slope d(sigma_rot)/d(omega) via tiny perturbation */
            constexpr double h_w = 1.0e-7;
            double om_p[3] = {0.0, 0.0, 0.0};
            om_p[gref.family] = h_w;
            double erp = 0.0, srp[3]{}, dmp[3]{};
            eval_rotational_mel_device(mat, m_lab, om_p, erp, srp, dmp);
            const double k_rot = (srp[gref.family] - sr0[gref.family]) / h_w;
            if (e.kind == kEdgeGhostQ) {
                /* Free condition on q-face: sigma_sym + sigma_rot = t_p_on_q,
                 * omega = eps - g2 => (2*c_eff + k_rot)*eps = t_p_on_q - sigma_mel - sr0 + k_rot*g2 */
                rot_lin_coeff += k_rot;
                rot_const_avg += sr0[gref.family] - k_rot * g2;
            } else if (e.kind == kEdgeGhostP) {
                /* Free condition on p-face: sigma_sym - sigma_rot = t_q_on_p,
                 * omega = g1 - eps => (2*c_eff + k_rot)*eps = t_q_on_p - sigma_mel + sr0 + k_rot*g1 */
                rot_lin_coeff += k_rot;
                rot_const_avg += -sr0[gref.family] - k_rot * g1;
            }
        }
    }

    const double inv_n = (e.n_mech > 0u) ? (1.0 / static_cast<double>(e.n_mech)) : 1.0;
    sig_mel_avg *= inv_n;
    aniso_rhs_avg *= inv_n;
    aniso_visc_rhs_avg *= inv_n;
    rot_lin_coeff *= inv_n;
    rot_const_avg *= inv_n;

    /* Total right-hand side r_np1 for 2*c_eff*eps + 2*eta_eff*d(eps)/dt = r_np1 */
    const double r_np1 = t_tang - sig_mel_avg - aniso_rhs_avg - aniso_visc_rhs_avg - rot_const_avg;
    const double eps_n = bdf2_hist_buf[2u * gi + 0u];
    const double eps_nm1 = bdf2_hist_buf[2u * gi + 1u];

    const double c_tot = e.c_eff + 0.5 * rot_lin_coeff;
    const double eta_eff = has_any_kv ? e.eta_eff : 0.0;

    /* Step 1: Closed-form / Variant A damped Jacobi estimate */
    double eps_sol = bdf_step_scalar_device(c_tot, eta_eff, r_np1, eps_n, eps_nm1, dt_step, use_bdf2);

    /* Step 2: A-posteriori residual check + Variant B exact 3x3 coupled fallback for rotated/anisotropic crystals */
    if (cell_has_aniso && gref.primary_cell >= 0 && gref.primary_mat > 0) {
        const auto &mat = materials[gref.primary_mat];
        const double th = theta_cell[gref.primary_cell];
        /* Variant A damped Jacobi refinement (up to 6 local sweeps) */
        const double denom = (eta_eff > 0.0 && dt_step > 0.0)
            ? (2.0 * c_tot + (use_bdf2 ? 3.0 : 2.0) * eta_eff / dt_step)
            : (2.0 * c_tot);
        const double res_a = fabs(denom * eps_sol -
            (r_np1 + ((eta_eff > 0.0 && dt_step > 0.0)
                      ? ((use_bdf2 ? (eta_eff / dt_step) * (4.0 * eps_n - eps_nm1)
                                   : (2.0 * eta_eff / dt_step) * eps_n))
                      : 0.0)));
        const double scale = fmax(fabs(r_np1), 1.0e-30);
        if (res_a > 1.0e-12 * scale) {
            /* Variant B exact 3x3 coupled free-surface block solve (03:487-493) on [xz, yz, zz] */
            static constexpr int blk[3] = {4, 3, 2};
            static constexpr double dz_scale[3] = {2.0, 2.0, 1.0};
            double A[3][3]{};
            double rhs3[3]{};
            const double alpha_bdf = (eta_eff > 0.0 && dt_step > 0.0)
                                     ? ((use_bdf2 ? 3.0 : 2.0) / dt_step) : 0.0;
            for (int r = 0; r < 3; ++r) {
                for (int c_ = 0; c_ < 3; ++c_) {
                    const int vi = blk[r], vj = blk[c_];
                    const bool is_o = (vi < 3 && vj < 3) || (vi >= 3 && vi == vj);
                    const double cij = is_o ? mat.c_voigt[vi][vj] : (th * mat.delta_c_anis[vi][vj]);
                    const double eij = has_any_kv
                        ? (is_o ? mat.eta_voigt[vi][vj] : (th * mat.delta_eta_anis[vi][vj])) : 0.0;
                    A[r][c_] = (2.0 * cij + alpha_bdf * eij) * dz_scale[c_];
                }
                rhs3[r] = 2.0 * ((blk[r] == static_cast<int>(shear_v)) ? r_np1 : 0.0);
            }
            double x3[3]{};
            if (solve_3x3_device(A, rhs3, x3)) {
                if (shear_v == 4u) eps_sol = x3[0];
                else if (shear_v == 3u) eps_sol = x3[1];
            }
        }
    }

    ghost_eps_out[gi] = eps_sol;
    if (update_history) {
        bdf2_hist_buf[2u * gi + 1u] = eps_n;
        bdf2_hist_buf[2u * gi + 0u] = eps_sol;
    }
}

/* ── Edge Kinematics & Stress Assembly Kernel (symmetric + Melcher O(omega^2) + Kelvin-Voigt) ── */
__global__ void compute_edge_stresses_fp64_kernel(
    const PaddedGridDims dims,
    const DeviceEdgeInfo *__restrict__ edges,
    uint64_t n_edges,
    const uint16_t *__restrict__ mat_mask,
    const DeviceElasticMaterial *__restrict__ materials,
    const double *__restrict__ theta_cell,
    const double *__restrict__ ux,
    const double *__restrict__ uy,
    const double *__restrict__ uz,
    const double *__restrict__ vx,
    const double *__restrict__ vy,
    const double *__restrict__ vz,
    const double *__restrict__ ghost_eps,
    const double *__restrict__ ghost_hist,
    const double *__restrict__ m_mech,
    const double *__restrict__ static_cell_stress,
    const double *__restrict__ cell_eps_voigt,
    bool has_any_kv,
    bool homogeneous_dirichlet,
    bool linear_homogeneous_only,
    double linear_viscous_ratio,
    double dt_step,
    bool use_bdf2,
    double *__restrict__ out_eps,
    double *__restrict__ out_eps_rate,
    double *__restrict__ out_omega,
    double *__restrict__ out_sigma_sym,
    double *__restrict__ out_sigma_rot)
{
    const uint64_t ei = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (ei >= n_edges) return;
    const auto &e = edges[ei];
    if (e.kind == kEdgeAir) {
        out_eps[ei] = 0.0; out_eps_rate[ei] = 0.0; out_omega[ei] = 0.0;
        out_sigma_sym[ei] = 0.0; out_sigma_rot[ei] = 0.0;
        return;
    }

    double g1 = 0.0, g2 = 0.0;
    edge_known_gammas_device(e, dims, ux, uy, uz, homogeneous_dirichlet, g1, g2);

    double eps = 0.0, omega = 0.0, eps_rate = 0.0;
    if (e.kind == kEdgeInterior || e.kind == kEdgeDirichletQ ||
        e.kind == kEdgeDirichletP || e.kind == kEdgeCornerBothDirichlet) {
        eps = 0.5 * (g1 + g2);
        omega = 0.5 * (g1 - g2);
        if (has_any_kv && vx != nullptr) {
            double vg1 = 0.0, vg2 = 0.0;
            edge_known_gammas_device(e, dims, vx, vy, vz, true, vg1, vg2);
            eps_rate = 0.5 * (vg1 + vg2);
        }
    } else if (e.kind == kEdgeGhostQ) {
        eps = ghost_eps[e.ghost_idx];
        omega = eps - g2;
    } else if (e.kind == kEdgeGhostP) {
        eps = ghost_eps[e.ghost_idx];
        omega = g1 - eps;
    } else if (e.kind == kEdgeCornerBothFree) {
        eps = ghost_eps[e.ghost_idx];
        omega = 0.0; /* Corner copies opposite edge omega in second pass */
    }

    /* Ghost edge viscous strain rate from L-stable BDF2 / BDF1 */
    if (has_any_kv && e.ghost_idx >= 0 && dt_step > 0.0) {
        if (linear_homogeneous_only) {
            eps_rate = linear_viscous_ratio * eps;
        } else {
            const double en = ghost_hist[2u * e.ghost_idx + 0u];
            const double enm1 = ghost_hist[2u * e.ghost_idx + 1u];
            eps_rate = use_bdf2 ? ((3.0 * eps - 4.0 * en + enm1) / (2.0 * dt_step))
                                : ((eps - en) / dt_step);
        }
    }

    out_eps[ei] = eps;
    out_eps_rate[ei] = eps_rate;
    out_omega[ei] = omega;

    const uint32_t shear_v = (e.family == kEdgeYz) ? 3u : ((e.family == kEdgeXz) ? 4u : 5u);
    double sig_sym = 2.0 * e.c_eff * eps;
    if (has_any_kv) {
        sig_sym += 2.0 * e.eta_eff * (linear_homogeneous_only ? (linear_viscous_ratio * eps) : eps_rate);
    }

    /* Add cell-averaged sigma_mel + static shear stress + anisotropic deltaC*e coupling */
    if (e.n_mech > 0u) {
        double add_sym = 0.0;
        const double inv_n = 1.0 / static_cast<double>(e.n_mech);
        for (uint8_t k = 0; k < e.n_mech; ++k) {
            const int32_t c = e.cells[k];
            if (c < 0) continue;
            const uint16_t mid = mat_mask[c];
            if (mid == 0u) continue;
            const auto &mat = materials[mid];
            if (!linear_homogeneous_only) {
                if (m_mech != nullptr) {
                    double sm[6]{};
                    const double ml[3] = {m_mech[3u * c + 0u], m_mech[3u * c + 1u], m_mech[3u * c + 2u]};
                    eval_symmetric_mel_stress_only_device(mat, ml, sm);
                    add_sym += sm[shear_v];
                }
                if (static_cell_stress != nullptr) {
                    add_sym += static_cell_stress[6u * c + shear_v];
                }
            }
            if (mat.has_aniso_coupling && cell_eps_voigt != nullptr) {
                const double th = theta_cell[c];
                for (int j = 0; j < 6; ++j) {
                    if (mat.delta_c_anis[shear_v][j] != 0.0) {
                        add_sym += th * mat.delta_c_anis[shear_v][j] * cell_eps_voigt[6u * c + j];
                    }
                }
            }
        }
        sig_sym += add_sym * inv_n;
    }
    out_sigma_sym[ei] = sig_sym;

    /* Melcher O(omega^2) antisymmetric rotational stress with Theorem 1.1 corner adjoint weight! */
    double sig_rot = 0.0;
    if (e.kind != kEdgeCornerBothFree && m_mech != nullptr && e.n_mech > 0u) {
        double sr_sum = 0.0;
        for (uint8_t k = 0; k < e.n_mech; ++k) {
            const int32_t c = e.cells[k];
            if (c < 0) continue;
            const auto &mat = materials[mat_mask[c]];
            if (!mat.include_rotation) continue;
            const double ml[3] = {m_mech[3u * c + 0u], m_mech[3u * c + 1u], m_mech[3u * c + 2u]};
            double om[3] = {0.0, 0.0, 0.0};
            om[e.family] = omega;
            double er = 0.0, sr[3]{}, dm[3]{};
            eval_rotational_mel_device(mat, ml, om, er, sr, dm);
            if (linear_homogeneous_only) {
                double om0[3] = {0.0, 0.0, 0.0}, er0 = 0.0, sr0[3]{}, dm0[3]{};
                eval_rotational_mel_device(mat, ml, om0, er0, sr0, dm0);
                sr_sum += (sr[e.family] - sr0[e.family]);
            } else {
                sr_sum += sr[e.family];
            }
        }
        /* Inverse adjoint corner links (`opp_corner_cells`): exact (1 + delta_opp) weight matching staggered_grid.rs:3020! */
        for (uint8_t k = 0; k < e.opp_corner_count; ++k) {
            const int32_t cc = e.opp_corner_cells[k];
            if (cc < 0) continue;
            const auto &mat = materials[mat_mask[cc]];
            if (!mat.include_rotation) continue;
            const double ml[3] = {m_mech[3u * cc + 0u], m_mech[3u * cc + 1u], m_mech[3u * cc + 2u]};
            double om[3] = {0.0, 0.0, 0.0};
            om[e.family] = omega;
            double er = 0.0, sr[3]{}, dm[3]{};
            eval_rotational_mel_device(mat, ml, om, er, sr, dm);
            if (linear_homogeneous_only) {
                double om0[3] = {0.0, 0.0, 0.0}, er0 = 0.0, sr0[3]{}, dm0[3]{};
                eval_rotational_mel_device(mat, ml, om0, er0, sr0, dm0);
                sr_sum += (sr[e.family] - sr0[e.family]);
            } else {
                sr_sum += sr[e.family];
            }
        }
        sig_rot = sr_sum / static_cast<double>(e.n_mech);
    }
    out_sigma_rot[ei] = sig_rot;
}

/* ── Cell Normal Stress Kernel (with localized theta_c, PlaneStress2D, KV, sigma_mel) ── */
__global__ void compute_cell_normal_stresses_fp64_kernel(
    const PaddedGridDims dims,
    const uint16_t *__restrict__ mat_mask,
    const DeviceElasticMaterial *__restrict__ materials,
    const double *__restrict__ theta_cell,
    const double *__restrict__ ux,
    const double *__restrict__ uy,
    const double *__restrict__ uz,
    const double *__restrict__ vx,
    const double *__restrict__ vy,
    const double *__restrict__ vz,
    const double *__restrict__ edge_eps_yz,
    const double *__restrict__ edge_eps_xz,
    const double *__restrict__ edge_eps_xy,
    const double *__restrict__ edge_rate_yz,
    const double *__restrict__ edge_rate_xz,
    const double *__restrict__ edge_rate_xy,
    const double *__restrict__ m_mech,
    const double *__restrict__ static_cell_stress,
    bool plane_stress_2d,
    bool has_any_kv,
    bool linear_homogeneous_only,
    double linear_viscous_ratio,
    double *__restrict__ cell_eps_voigt,
    double *__restrict__ anis_cell_shear_buf,
    double *__restrict__ cell_sigma_norm)
{
    const uint64_t c = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    const uint64_t n_cells = static_cast<uint64_t>(dims.nx) * dims.ny * dims.nz;
    if (c >= n_cells) return;
    const uint16_t mid = mat_mask[c];
    if (mid == 0u) {
        cell_sigma_norm[3u * c + 0u] = 0.0;
        cell_sigma_norm[3u * c + 1u] = 0.0;
        cell_sigma_norm[3u * c + 2u] = 0.0;
        return;
    }
    const auto &mat = materials[mid];
    const uint32_t ix = static_cast<uint32_t>(c % dims.nx);
    const uint32_t iy = static_cast<uint32_t>((c / dims.nx) % dims.ny);
    const uint32_t iz = static_cast<uint32_t>(c / (static_cast<uint64_t>(dims.nx) * dims.ny));
    const uint32_t ixp = dims.periodic[0] ? ((ix + 1u) % dims.nx) : (ix + 1u);
    const uint32_t iyp = dims.periodic[1] ? ((iy + 1u) % dims.ny) : (iy + 1u);
    const uint32_t izp = dims.periodic[2] ? ((iz + 1u) % dims.nz) : (iz + 1u);

    const double exx = (ux[dims.idx_fx_xyz(ixp, iy, iz)] - ux[dims.idx_fx_xyz(ix, iy, iz)]) * dims.inv_dx;
    const double eyy = (uy[dims.idx_fy_xyz(ix, iyp, iz)] - uy[dims.idx_fy_xyz(ix, iy, iz)]) * dims.inv_dy;
    const double ezz = plane_stress_2d ? 0.0
                       : (uz[dims.idx_fz_xyz(ix, iy, izp)] - uz[dims.idx_fz_xyz(ix, iy, iz)]) * dims.inv_dz;

    double g_yz = 0.0, g_xz = 0.0, g_xy = 0.0;
    double gr_yz = 0.0, gr_xz = 0.0, gr_xy = 0.0;
    if (mat.has_aniso_coupling || mat.has_aniso_kv || plane_stress_2d) {
        const uint32_t ey_yz = dims.fy_ny, ex_xz = dims.fx_nx, ex_xy = dims.fx_nx, ey_xy = dims.fy_ny;
        auto e_yz = [&](uint32_t y_, uint32_t z_) -> uint64_t { return (static_cast<uint64_t>(z_) * ey_yz + y_) * dims.nx + ix; };
        auto e_xz = [&](uint32_t x_, uint32_t z_) -> uint64_t { return (static_cast<uint64_t>(z_) * dims.ny + iy) * ex_xz + x_; };
        auto e_xy = [&](uint32_t x_, uint32_t y_) -> uint64_t { return (static_cast<uint64_t>(iz) * ey_xy + y_) * ex_xy + x_; };
        if (!plane_stress_2d) {
            g_yz = 0.5 * (edge_eps_yz[e_yz(iy, iz)] + edge_eps_yz[e_yz(iyp, iz)] +
                          edge_eps_yz[e_yz(iy, izp)] + edge_eps_yz[e_yz(iyp, izp)]);
            g_xz = 0.5 * (edge_eps_xz[e_xz(ix, iz)] + edge_eps_xz[e_xz(ixp, iz)] +
                          edge_eps_xz[e_xz(ix, izp)] + edge_eps_xz[e_xz(ixp, izp)]);
            if (has_any_kv) {
                gr_yz = 0.5 * (edge_rate_yz[e_yz(iy, iz)] + edge_rate_yz[e_yz(iyp, iz)] +
                               edge_rate_yz[e_yz(iy, izp)] + edge_rate_yz[e_yz(iyp, izp)]);
                gr_xz = 0.5 * (edge_rate_xz[e_xz(ix, iz)] + edge_rate_xz[e_xz(ixp, iz)] +
                               edge_rate_xz[e_xz(ix, izp)] + edge_rate_xz[e_xz(ixp, izp)]);
            }
        }
        g_xy = 0.5 * (edge_eps_xy[e_xy(ix, iy)] + edge_eps_xy[e_xy(ixp, iy)] +
                      edge_eps_xy[e_xy(ix, iyp)] + edge_eps_xy[e_xy(ixp, iyp)]);
        if (has_any_kv) {
            gr_xy = 0.5 * (edge_rate_xy[e_xy(ix, iy)] + edge_rate_xy[e_xy(ixp, iy)] +
                           edge_rate_xy[e_xy(ix, iyp)] + edge_rate_xy[e_xy(ixp, iyp)]);
        }
    }
    anis_cell_shear_buf[3u * c + 0u] = g_yz;
    anis_cell_shear_buf[3u * c + 1u] = g_xz;
    anis_cell_shear_buf[3u * c + 2u] = g_xy;

    const double e_v[6] = {exx, eyy, ezz, g_yz, g_xz, g_xy};
    for (int k = 0; k < 6; ++k) cell_eps_voigt[6u * c + k] = e_v[k];

    double edot_v[6]{};
    if (has_any_kv) {
        if (linear_homogeneous_only) {
            for (int k = 0; k < 6; ++k) edot_v[k] = linear_viscous_ratio * e_v[k];
        } else if (vx != nullptr) {
            edot_v[0] = (vx[dims.idx_fx_xyz(ixp, iy, iz)] - vx[dims.idx_fx_xyz(ix, iy, iz)]) * dims.inv_dx;
            edot_v[1] = (vy[dims.idx_fy_xyz(ix, iyp, iz)] - vy[dims.idx_fy_xyz(ix, iy, iz)]) * dims.inv_dy;
            edot_v[2] = plane_stress_2d ? 0.0
                        : (vz[dims.idx_fz_xyz(ix, iy, izp)] - vz[dims.idx_fz_xyz(ix, iy, iz)]) * dims.inv_dz;
            edot_v[3] = gr_yz; edot_v[4] = gr_xz; edot_v[5] = gr_xy;
        }
    }

    double sig_mel[6]{};
    if (!linear_homogeneous_only && m_mech != nullptr) {
        const double ml[3] = {m_mech[3u * c + 0u], m_mech[3u * c + 1u], m_mech[3u * c + 2u]};
        eval_symmetric_mel_stress_only_device(mat, ml, sig_mel);
    }

    if (plane_stress_2d) {
        const double e_in[3] = {exx, eyy, g_xy};
        const double ed_in[3] = {edot_v[0], edot_v[1], edot_v[5]};
        /* Condensed eigenstress: sig_in_eff = sig_in - C_io * C_oo^-1 * sig_oo */
        double s_oo[3]{};
        static constexpr int oo_idx[3] = {2, 3, 4};
        if (!linear_homogeneous_only) {
            for (int k = 0; k < 3; ++k) {
                s_oo[k] = sig_mel[oo_idx[k]] + (static_cell_stress ? static_cell_stress[6u * c + oo_idx[k]] : 0.0);
            }
        }
        double inv_soo[3]{};
        for (int i = 0; i < 3; ++i)
            for (int j = 0; j < 3; ++j) inv_soo[i] += mat.ps2d_c_oo_inv[i][j] * s_oo[j];

        for (int a = 0; a < 2; ++a) {
            double s = linear_homogeneous_only ? 0.0
                       : (sig_mel[a] + (static_cell_stress ? static_cell_stress[6u * c + a] : 0.0));
            for (int j = 0; j < 3; ++j) {
                s += mat.ps2d_c_in_eff[a][j] * e_in[j] - mat.ps2d_c_io[a][j] * inv_soo[j];
                if (has_any_kv) s += mat.ps2d_eta_in_eff[a][j] * ed_in[j];
            }
            cell_sigma_norm[3u * c + a] = s;
        }
        cell_sigma_norm[3u * c + 2u] = 0.0;
        return;
    }

    const double th = theta_cell[c];
    for (int a = 0; a < 3; ++a) {
        double s = linear_homogeneous_only ? 0.0
                   : (sig_mel[a] + (static_cell_stress ? static_cell_stress[6u * c + a] : 0.0));
        for (int j = 0; j < 3; ++j) {
            s += mat.c_voigt[a][j] * e_v[j];
            if (has_any_kv) s += mat.eta_voigt[a][j] * edot_v[j];
        }
        if (mat.has_aniso_coupling) {
            for (int j = 3; j < 6; ++j) s += th * mat.delta_c_anis[a][j] * e_v[j];
        }
        if (has_any_kv && mat.has_aniso_kv) {
            for (int j = 3; j < 6; ++j) s += th * mat.delta_eta_anis[a][j] * edot_v[j];
        }
        cell_sigma_norm[3u * c + a] = s;
    }
}

/* ── Kernel 2A: Normal Stress Divergence + Static Face Loads (exact variational transpose) ── */
__global__ void verlet_normal_force_init_fp64_kernel(
    const PaddedGridDims dims,
    const DeviceFaceInfo *__restrict__ faces_x,
    const DeviceFaceInfo *__restrict__ faces_y,
    const DeviceFaceInfo *__restrict__ faces_z,
    const double *__restrict__ cell_sigma_norm,
    bool plane_stress_2d,
    bool include_static_loads,
    double *__restrict__ fx_out,
    double *__restrict__ fy_out,
    double *__restrict__ fz_out)
{
    const uint32_t ix = blockIdx.x * blockDim.x + threadIdx.x;
    const uint32_t iy = blockIdx.y * blockDim.y + threadIdx.y;
    const uint32_t iz = blockIdx.z;

    const double area_x = dims.vc * dims.inv_dx;
    const double area_y = dims.vc * dims.inv_dy;
    const double area_z = dims.vc * dims.inv_dz;

    if (ix < dims.fx_nx && iy < dims.ny && iz < dims.nz) {
        const uint64_t f = (static_cast<uint64_t>(iz) * dims.ny + iy) * dims.fx_nx + ix;
        const auto &info = faces_x[f];
        if (!info.active || info.is_dirichlet) {
            fx_out[f] = 0.0;
        } else {
            double force = include_static_loads ? info.static_force_n : 0.0;
            const double sp = (info.c_plus >= 0) ? cell_sigma_norm[3u * info.c_plus + 0u] : 0.0;
            const double sm = (info.c_minus >= 0) ? cell_sigma_norm[3u * info.c_minus + 0u] : 0.0;
            force += area_x * (sp - sm);
            fx_out[f] = force;
        }
    }
    if (ix < dims.nx && iy < dims.fy_ny && iz < dims.nz) {
        const uint64_t f = (static_cast<uint64_t>(iz) * dims.fy_ny + iy) * dims.nx + ix;
        const auto &info = faces_y[f];
        if (!info.active || info.is_dirichlet) {
            fy_out[f] = 0.0;
        } else {
            double force = include_static_loads ? info.static_force_n : 0.0;
            const double sp = (info.c_plus >= 0) ? cell_sigma_norm[3u * info.c_plus + 1u] : 0.0;
            const double sm = (info.c_minus >= 0) ? cell_sigma_norm[3u * info.c_minus + 1u] : 0.0;
            force += area_y * (sp - sm);
            fy_out[f] = force;
        }
    }
    if (!plane_stress_2d && ix < dims.nx && iy < dims.ny && iz < dims.fz_nz) {
        const uint64_t f = (static_cast<uint64_t>(iz) * dims.ny + iy) * dims.nx + ix;
        const auto &info = faces_z[f];
        if (!info.active || info.is_dirichlet) {
            fz_out[f] = 0.0;
        } else {
            double force = include_static_loads ? info.static_force_n : 0.0;
            const double sp = (info.c_plus >= 0) ? cell_sigma_norm[3u * info.c_plus + 2u] : 0.0;
            const double sm = (info.c_minus >= 0) ? cell_sigma_norm[3u * info.c_minus + 2u] : 0.0;
            force += area_z * (sp - sm);
            fz_out[f] = force;
        }
    }
}

/* ── Kernel 2B: Exact Variational Edge-to-Face Shear & Rotational Force Scatter
 *    (1-to-1 exact transpose matching Task 7 staggered_grid.rs:2700-2814 for ALL BCs!) ── */
__global__ void verlet_edge_shear_force_scatter_fp64_kernel(
    const PaddedGridDims dims,
    const DeviceEdgeInfo *__restrict__ edges,
    uint64_t n_edges,
    const double *__restrict__ edge_sig_sym,
    const double *__restrict__ edge_sig_rot,
    const double *__restrict__ dyn_ghost_traction,
    bool has_dyn_traction,
    bool include_static_loads,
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
    if (e.kind == kEdgeAir) return;

    const uint8_t p = (e.family == kEdgeYz) ? 1u : 0u;
    const uint8_t q = (e.family == kEdgeXy) ? 1u : 2u;
    const double inv_dq = (q == 0u) ? dims.inv_dx : ((q == 1u) ? dims.inv_dy : dims.inv_dz);
    const double inv_dp = (p == 0u) ? dims.inv_dx : ((p == 1u) ? dims.inv_dy : dims.inv_dz);
    const double s_pq = edge_sig_sym[ei] + edge_sig_rot[ei];
    const double s_qp = edge_sig_sym[ei] - edge_sig_rot[ei];

    auto add_face = [&](uint8_t axis, int32_t idx, double val) {
        if (idx < 0 || val == 0.0) return;
        if (axis == 0u) {
            if (faces_x[idx].active && !faces_x[idx].is_dirichlet) atomicAdd(&fx_out[idx], val);
        } else if (axis == 1u) {
            if (faces_y[idx].active && !faces_y[idx].is_dirichlet) atomicAdd(&fy_out[idx], val);
        } else {
            if (faces_z[idx].active && !faces_z[idx].is_dirichlet) atomicAdd(&fz_out[idx], val);
        }
    };

    const double dtp = (has_dyn_traction && e.ghost_idx >= 0) ? dyn_ghost_traction[2u * e.ghost_idx + 0u] : 0.0;
    const double dtq = (has_dyn_traction && e.ghost_idx >= 0) ? dyn_ghost_traction[2u * e.ghost_idx + 1u] : 0.0;
    const double tp_tot = (include_static_loads ? e.static_t_p_on_q : 0.0) + dtp;
    const double tq_tot = (include_static_loads ? e.static_t_q_on_p : 0.0) + dtq;

    if (e.kind == kEdgeInterior) {
        const double w1 = e.volume * inv_dq * s_pq;
        add_face(p, e.f_p_m,  w1);
        add_face(p, e.f_p_p, -w1);
        const double w2 = e.volume * inv_dp * s_qp;
        add_face(q, e.f_q_m,  w2);
        add_face(q, e.f_q_p, -w2);
    } else if (e.kind == kEdgeDirichletQ) {
        const double w1 = 2.0 * e.volume * inv_dq * s_pq;
        if (e.f_p_m >= 0) add_face(p, e.f_p_m,  w1);
        else if (e.f_p_p >= 0) add_face(p, e.f_p_p, -w1);
        if (e.f_q_m >= 0 && e.f_q_p >= 0) {
            const double w2 = e.volume * inv_dp * s_qp;
            add_face(q, e.f_q_m,  w2);
            add_face(q, e.f_q_p, -w2);
        }
    } else if (e.kind == kEdgeDirichletP) {
        if (e.f_p_m >= 0 && e.f_p_p >= 0) {
            const double w1 = e.volume * inv_dq * s_pq;
            add_face(p, e.f_p_m,  w1);
            add_face(p, e.f_p_p, -w1);
        }
        const double w2 = 2.0 * e.volume * inv_dp * s_qp;
        if (e.f_q_m >= 0) add_face(q, e.f_q_m,  w2);
        else if (e.f_q_p >= 0) add_face(q, e.f_q_p, -w2);
    } else if (e.kind == kEdgeCornerBothDirichlet) {
        const double w1 = 2.0 * e.volume * inv_dq * s_pq;
        if (e.f_p_m >= 0) add_face(p, e.f_p_m,  w1);
        else if (e.f_p_p >= 0) add_face(p, e.f_p_p, -w1);
        const double w2 = 2.0 * e.volume * inv_dp * s_qp;
        if (e.f_q_m >= 0) add_face(q, e.f_q_m,  w2);
        else if (e.f_q_p >= 0) add_face(q, e.f_q_p, -w2);
    } else if (e.kind == kEdgeGhostQ) {
        if (e.f_q_m >= 0 && e.f_q_p >= 0) {
            const double w2 = e.volume * inv_dp * s_qp;
            add_face(q, e.f_q_m,  w2);
            add_face(q, e.f_q_p, -w2);
        } else if (e.f_q_m >= 0) {
            add_face(q, e.f_q_m,  2.0 * e.volume * inv_dp * s_qp);
        } else if (e.f_q_p >= 0) {
            add_face(q, e.f_q_p, -2.0 * e.volume * inv_dp * s_qp);
        }
        if (tp_tot != 0.0) {
            const double area_q = 2.0 * e.volume * inv_dq;
            const int32_t fp_in = (e.f_p_m >= 0) ? e.f_p_m : e.f_p_p;
            add_face(p, fp_in, area_q * tp_tot);
        }
    } else if (e.kind == kEdgeGhostP) {
        if (e.f_p_m >= 0 && e.f_p_p >= 0) {
            const double w1 = e.volume * inv_dq * s_pq;
            add_face(p, e.f_p_m,  w1);
            add_face(p, e.f_p_p, -w1);
        } else if (e.f_p_m >= 0) {
            add_face(p, e.f_p_m,  2.0 * e.volume * inv_dq * s_pq);
        } else if (e.f_p_p >= 0) {
            add_face(p, e.f_p_p, -2.0 * e.volume * inv_dq * s_pq);
        }
        if (tq_tot != 0.0) {
            const double area_p = 2.0 * e.volume * inv_dp;
            const int32_t fq_in = (e.f_q_m >= 0) ? e.f_q_m : e.f_q_p;
            add_face(q, fq_in, area_p * tq_tot);
        }
    } else if (e.kind == kEdgeCornerBothFree) {
        if (tp_tot != 0.0) {
            const double area_q = 2.0 * e.volume * inv_dq;
            const int32_t fp_in = (e.f_p_m >= 0) ? e.f_p_m : e.f_p_p;
            add_face(p, fp_in, area_q * tp_tot);
        }
        if (tq_tot != 0.0) {
            const double area_p = 2.0 * e.volume * inv_dp;
            const int32_t fq_in = (e.f_q_m >= 0) ? e.f_q_m : e.f_q_p;
            add_face(q, fq_in, area_p * tq_tot);
        }
    }
}

__global__ void verlet_half_kick2_fp64_kernel(
    const PaddedGridDims dims,
    const DeviceFaceInfo *__restrict__ faces_x,
    const DeviceFaceInfo *__restrict__ faces_y,
    const DeviceFaceInfo *__restrict__ faces_z,
    const double *__restrict__ fx_in,
    const double *__restrict__ fy_in,
    const double *__restrict__ fz_in,
    double *__restrict__ vx_io,
    double *__restrict__ vy_io,
    double *__restrict__ vz_io,
    double dt_sub,
    bool plane_stress_2d,
    bool thermal_active,
    double temperature_k,
    uint64_t thermal_seed,
    uint32_t step_id)
{
    const uint32_t ix = blockIdx.x * blockDim.x + threadIdx.x;
    const uint32_t iy = blockIdx.y * blockDim.y + threadIdx.y;
    const uint32_t iz = blockIdx.z;
    const double half_dt = 0.5 * dt_sub;
    const uint64_t off_y = static_cast<uint64_t>(dims.fx_nx) * dims.ny * dims.nz;
    const uint64_t off_z = off_y + static_cast<uint64_t>(dims.nx) * dims.fy_ny * dims.nz;

    if (ix < dims.fx_nx && iy < dims.ny && iz < dims.nz) {
        const uint64_t f = (static_cast<uint64_t>(iz) * dims.ny + iy) * dims.fx_nx + ix;
        const auto &info = faces_x[f];
        if (info.active && !info.is_dirichlet) {
            const uint64_t p = dims.idx_fx_xyz(ix, iy, iz);
            const double gamma = info.rayleigh_damping + info.abl_damping + info.impedance_normal / info.mass;
            const double c_half = 0.25 * gamma * dt_sub;
            const double noise = philox_thermal_impulse(
                thermal_active, temperature_k, thermal_seed, step_id, 2u, f,
                info.rayleigh_damping, info.mass, dt_sub);
            vx_io[p] = ((1.0 - c_half) * vx_io[p] + (half_dt / info.mass) * fx_in[f] + noise) / (1.0 + c_half);
        }
    }
    if (ix < dims.nx && iy < dims.fy_ny && iz < dims.nz) {
        const uint64_t f = (static_cast<uint64_t>(iz) * dims.fy_ny + iy) * dims.nx + ix;
        const auto &info = faces_y[f];
        if (info.active && !info.is_dirichlet) {
            const uint64_t p = dims.idx_fy_xyz(ix, iy, iz);
            const double gamma = info.rayleigh_damping + info.abl_damping + info.impedance_normal / info.mass;
            const double c_half = 0.25 * gamma * dt_sub;
            const double noise = philox_thermal_impulse(
                thermal_active, temperature_k, thermal_seed, step_id, 2u, off_y + f,
                info.rayleigh_damping, info.mass, dt_sub);
            vy_io[p] = ((1.0 - c_half) * vy_io[p] + (half_dt / info.mass) * fy_in[f] + noise) / (1.0 + c_half);
        }
    }
    if (!plane_stress_2d && ix < dims.nx && iy < dims.ny && iz < dims.fz_nz) {
        const uint64_t f = (static_cast<uint64_t>(iz) * dims.ny + iy) * dims.nx + ix;
        const auto &info = faces_z[f];
        if (info.active && !info.is_dirichlet) {
            const uint64_t p = dims.idx_fz_xyz(ix, iy, iz);
            const double gamma = info.rayleigh_damping + info.abl_damping + info.impedance_normal / info.mass;
            const double c_half = 0.25 * gamma * dt_sub;
            const double noise = philox_thermal_impulse(
                thermal_active, temperature_k, thermal_seed, step_id, 2u, off_z + f,
                info.rayleigh_damping, info.mass, dt_sub);
            vz_io[p] = ((1.0 - c_half) * vz_io[p] + (half_dt / info.mass) * fz_in[f] + noise) / (1.0 + c_half);
        }
    }
}

__global__ void lerp_m_mech_kernel(
    const double *__restrict__ m0,
    const double *__restrict__ m1,
    double alpha,
    uint64_t n_cells,
    double *__restrict__ m_out)
{
    const uint64_t c = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (c >= n_cells) return;
    const double w0 = 1.0 - alpha;
    double x = w0 * m0[3u * c + 0u] + alpha * m1[3u * c + 0u];
    double y = w0 * m0[3u * c + 1u] + alpha * m1[3u * c + 1u];
    double z = w0 * m0[3u * c + 2u] + alpha * m1[3u * c + 2u];
    const double n = sqrt(x * x + y * y + z * z);
    if (n > 1.0e-30) { x /= n; y /= n; z /= n; }
    m_out[3u * c + 0u] = x;
    m_out[3u * c + 1u] = y;
    m_out[3u * c + 2u] = z;
}

__global__ void eval_cubic_hermite_m_kernel(
    const double *__restrict__ m0,
    const double *__restrict__ h_dm0,
    const double *__restrict__ m1,
    const double *__restrict__ h_dm1,
    double theta,
    uint64_t n_cells,
    double *__restrict__ m_out)
{
    const uint64_t c = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (c >= n_cells) return;
    const double t = fmin(fmax(theta, 0.0), 1.0);
    const double t2 = t * t, t3 = t2 * t;
    const double h00 = 2.0 * t3 - 3.0 * t2 + 1.0;
    const double h10 = t3 - 2.0 * t2 + t;
    const double h01 = -2.0 * t3 + 3.0 * t2;
    const double h11 = t3 - t2;
    double x = h00 * m0[3u * c + 0u] + h10 * h_dm0[3u * c + 0u] + h01 * m1[3u * c + 0u] + h11 * h_dm1[3u * c + 0u];
    double y = h00 * m0[3u * c + 1u] + h10 * h_dm0[3u * c + 1u] + h01 * m1[3u * c + 1u] + h11 * h_dm1[3u * c + 1u];
    double z = h00 * m0[3u * c + 2u] + h10 * h_dm0[3u * c + 2u] + h01 * m1[3u * c + 2u] + h11 * h_dm1[3u * c + 2u];
    const double n = sqrt(x * x + y * y + z * z);
    if (n > 1.0e-30) {
        m_out[3u * c + 0u] = x / n;
        m_out[3u * c + 1u] = y / n;
        m_out[3u * c + 2u] = z / n;
    } else {
        m_out[3u * c + 0u] = m0[3u * c + 0u];
        m_out[3u * c + 1u] = m0[3u * c + 1u];
        m_out[3u * c + 2u] = m0[3u * c + 2u];
    }
}

__device__ inline void atomicMaxDouble(double *addr, double val) {
    unsigned long long *addr_ull = reinterpret_cast<unsigned long long *>(addr);
    unsigned long long old = *addr_ull, assumed;
    do {
        assumed = old;
        if (__longlong_as_double(assumed) >= val) break;
        old = atomicCAS(addr_ull, assumed, __double_as_longlong(val));
    } while (assumed != old);
}

__global__ void reduce_hermite_eta_u_kernel(
    const double *__restrict__ u_ref,
    const double *__restrict__ u_pred,
    const double *__restrict__ u_corr,
    uint64_t count,
    double atol_u,
    double rtol_u,
    double *__restrict__ out_max_eta)
{
    __shared__ double smax[256];
    const uint64_t i = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    double v = 0.0;
    if (i < count) {
        const double r = fabs(u_ref[i]);
        const double c = fabs(u_corr[i]);
        const double scale = atol_u + rtol_u * fmax(r, c);
        v = fabs(u_corr[i] - u_pred[i]) / fmax(scale, 1.0e-300);
    }
    smax[threadIdx.x] = v;
    __syncthreads();
    for (uint32_t s = 128u; s > 0u; s >>= 1u) {
        if (threadIdx.x < s) smax[threadIdx.x] = fmax(smax[threadIdx.x], smax[threadIdx.x + s]);
        __syncthreads();
    }
    if (threadIdx.x == 0u) atomicMaxDouble(out_max_eta, smax[0]);
}

__global__ void copy_corner_rotations_v_kernel(
    const DeviceEdgeInfo *__restrict__ edges,
    uint64_t n_edges,
    double *__restrict__ omega)
{
    const uint64_t ei = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (ei >= n_edges) return;
    const auto &e = edges[ei];
    if (e.kind == kEdgeCornerBothFree && e.opp_edge_idx >= 0) {
        omega[ei] = omega[e.opp_edge_idx];
    }
}

} // namespace

bool elasto_solve_boundary_ghost_shear_fp64(
    Context &ctx,
    const double *d_m_mech,
    double time_s,
    double dt_step,
    bool update_bdf2_hist,
    cudaStream_t stream)
{
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr || ws->n_ghost == 0u) return true;

    if (ws->drives.has_any) {
        if (!elasto_eval_drives_at_time(ctx, time_s, stream)) return false;
        if (ws->drives.has_ghost_tractions) {
            if (!elasto_apply_drive_ghost_tractions(ctx, ws->d_bdy_dyn_traction, stream)) return false;
        }
    }

    const PaddedGridDims dims = make_padded_dims(*ws);
    const bool use_bdf2 = ws->has_any_kv && ws->bdf2_valid_steps >= 1u && dt_step > 0.0;
    const uint32_t threads = 256u;
    const uint32_t blocks = (ws->n_ghost + threads - 1u) / threads;
    solve_boundary_ghost_shear_jacobi_kernel<<<blocks, threads, 0, stream>>>(
        dims, ws->d_ghost_edges, ws->n_ghost,
        ws->d_edges[0], ws->d_edges[1], ws->d_edges[2],
        ws->d_material_id_mask, ws->d_materials, ws->d_theta_cell,
        ws->u.x, ws->u.y, ws->u.z,
        ws->v.x, ws->v.y, ws->v.z,
        d_m_mech, ws->d_static_cell_stress_voigt,
        ws->d_bdy_dyn_traction, ws->drives.has_ghost_tractions,
        ws->has_any_kv, dt_step, use_bdf2, update_bdf2_hist,
        ws->d_anis_cell_shear_buf,
        ws->d_bdy_ghost_gamma_buf, ws->d_bdy_eps_hist_buf);
    if (update_bdf2_hist && ws->has_any_kv) {
        ws->bdf2_valid_steps += 1u;
    }
    const cudaError_t err = cudaGetLastError();
    if (err != cudaSuccess) { set_cuda_error(ctx, "solve_boundary_ghost_shear_jacobi", err); return false; }
    return true;
}

bool elasto_evaluate_forces_fp64(
    Context &ctx,
    const double *d_m_mech,
    double time_s,
    double dt_step,
    bool update_bdf2_hist,
    bool advance_pml,
    cudaStream_t stream)
{
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr) return true;

    if (ws->drives.has_any) {
        if (!elasto_eval_drives_at_time(ctx, time_s, stream)) return false;
    }
    if (!elasto_solve_boundary_ghost_shear_fp64(ctx, d_m_mech, time_s, dt_step, update_bdf2_hist, stream)) {
        return false;
    }

    const PaddedGridDims dims = make_padded_dims(*ws);
    const bool use_bdf2 = ws->has_any_kv && ws->bdf2_valid_steps > 1u && dt_step > 0.0;
    const uint32_t threads = 256u;

    /* Pass 1: Edge kinematics & shear stresses */
    for (int fam = 0; fam < 3; ++fam) {
        if (ws->n_edges[fam] == 0u) continue;
        const uint32_t eb = static_cast<uint32_t>((ws->n_edges[fam] + threads - 1u) / threads);
        compute_edge_stresses_fp64_kernel<<<eb, threads, 0, stream>>>(
            dims, ws->d_edges[fam], ws->n_edges[fam],
            ws->d_material_id_mask, ws->d_materials, ws->d_theta_cell,
            ws->u.x, ws->u.y, ws->u.z, ws->v.x, ws->v.y, ws->v.z,
            ws->d_bdy_ghost_gamma_buf, ws->d_bdy_eps_hist_buf,
            d_m_mech, ws->d_static_cell_stress_voigt, ws->d_cell_eps_voigt,
            ws->has_any_kv, false, false, 0.0, dt_step, use_bdf2,
            ws->d_edge_eps[fam], ws->d_edge_eps_rate[fam], ws->d_edge_omega[fam],
            ws->d_edge_sigma_sym[fam], ws->d_edge_sigma_rot[fam]);
        copy_corner_rotations_v_kernel<<<eb, threads, 0, stream>>>(
            ws->d_edges[fam], ws->n_edges[fam], ws->d_edge_omega[fam]);
    }
    if (ws->pml.enabled) {
        if (!elasto_apply_pml_edge_stretch(ctx, dt_step, advance_pml, stream)) return false;
    }

    /* Pass 2: Cell normal stresses (and PML strain stretching + drive eigenstresses) */
    const uint32_t cb = static_cast<uint32_t>((ws->n_cells + threads - 1u) / threads);
    compute_cell_normal_stresses_fp64_kernel<<<cb, threads, 0, stream>>>(
        dims, ws->d_material_id_mask, ws->d_materials, ws->d_theta_cell,
        ws->u.x, ws->u.y, ws->u.z, ws->v.x, ws->v.y, ws->v.z,
        ws->d_edge_eps[0], ws->d_edge_eps[1], ws->d_edge_eps[2],
        ws->d_edge_eps_rate[0], ws->d_edge_eps_rate[1], ws->d_edge_eps_rate[2],
        d_m_mech, ws->d_static_cell_stress_voigt, ws->plane_stress_2d,
        ws->has_any_kv, false, 0.0,
        ws->d_cell_eps_voigt, ws->d_anis_cell_shear_buf, ws->d_cell_sigma_norm);

    if (ws->pml.enabled) {
        if (!elasto_apply_pml_strain_stretch(ctx, ws->d_cell_eps_voigt, dt_step, advance_pml, stream)) {
            return false;
        }
    }
    if (ws->drives.has_cell_stresses) {
        if (!elasto_apply_drive_cell_stresses(ctx, ws->d_cell_sigma_norm, stream)) return false;
    }

    /* Pass 3: Exact variational nodal force assembly (normal faces + edge shear scatter) */
    const uint32_t max_x = std::max(ws->fx_nx, ws->nx);
    const uint32_t max_y = std::max(ws->fy_ny, ws->ny);
    const uint32_t max_z = std::max(ws->fz_nz, ws->nz);
    const dim3 blk(16u, 16u, 1u);
    const dim3 grd((max_x + blk.x - 1u) / blk.x, (max_y + blk.y - 1u) / blk.y, max_z);
    verlet_normal_force_init_fp64_kernel<<<grd, blk, 0, stream>>>(
        dims, ws->d_faces_x, ws->d_faces_y, ws->d_faces_z,
        ws->d_cell_sigma_norm, ws->plane_stress_2d, true,
        ws->d_fx, ws->d_fy, ws->d_fz);
    for (int fam = 0; fam < 3; ++fam) {
        if (ws->n_edges[fam] == 0u) continue;
        const uint32_t eb = static_cast<uint32_t>((ws->n_edges[fam] + threads - 1u) / threads);
        verlet_edge_shear_force_scatter_fp64_kernel<<<eb, threads, 0, stream>>>(
            dims, ws->d_edges[fam], ws->n_edges[fam],
            ws->d_edge_sigma_sym[fam], ws->d_edge_sigma_rot[fam],
            ws->d_bdy_dyn_traction, ws->drives.has_ghost_tractions, true,
            ws->d_faces_x, ws->d_faces_y, ws->d_faces_z,
            ws->d_fx, ws->d_fy, ws->d_fz);
    }

    if (ws->pml.enabled) {
        if (!elasto_apply_pml_stress_divergence(ctx, ws->d_fx, ws->d_fy, ws->d_fz, dt_step, advance_pml, stream)) {
            return false;
        }
    }
    if (ws->drives.has_face_forces) {
        if (!elasto_apply_drive_face_forces(ctx, ws->d_fx, ws->d_fy, ws->d_fz, stream)) return false;
    }

    ws->forces_valid = true;
    const cudaError_t err = cudaGetLastError();
    if (err != cudaSuccess) { set_cuda_error(ctx, "elasto_evaluate_forces_fp64", err); return false; }
    return true;
}

bool elasto_verlet_substep_fp64(
    Context &ctx,
    const double *d_m_start,
    const double *d_m_end,
    double t_start,
    double dt_sub,
    cudaStream_t stream)
{
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr) return true;

    const uint32_t step_id = ws->subcycle_step_id++;
    if (!ws->forces_valid) {
        if (!elasto_evaluate_forces_fp64(ctx, d_m_start, t_start, dt_sub, false, false, stream)) {
            return false;
        }
    }

    const PaddedGridDims dims = make_padded_dims(*ws);
    const uint32_t max_x = std::max(ws->fx_nx, ws->nx);
    const uint32_t max_y = std::max(ws->fy_ny, ws->ny);
    const dim3 blk35(kTileX, kTileY, 1u);
    const dim3 grd35((max_x + kTileX - 1u) / kTileX, (max_y + kTileY - 1u) / kTileY, 1u);
    const size_t smem_bytes = ws->has_any_kv ? kSmemBytes49K : kSmemBytes24K;
    if (smem_bytes > 49152u) {
        (void)cudaFuncSetAttribute(
            verlet_half_kick1_drift_3p5d_fp64_kernel,
            cudaFuncAttributeMaxDynamicSharedMemorySize,
            static_cast<int>(smem_bytes));
    }

    /* Kernel 1: Race-free 3.5D Ping-Pong Half-Kick 1 + Drift -> writes (u_next, v_next) */
    verlet_half_kick1_drift_3p5d_fp64_kernel<<<grd35, blk35, smem_bytes, stream>>>(
        dims, ws->d_faces_x, ws->d_faces_y, ws->d_faces_z,
        ws->u.x, ws->u.y, ws->u.z,
        ws->v.x, ws->v.y, ws->v.z,
        ws->d_fx, ws->d_fy, ws->d_fz,
        ws->u_next.x, ws->u_next.y, ws->u_next.z,
        ws->v_next.x, ws->v_next.y, ws->v_next.z,
        dt_sub, ws->plane_stress_2d,
        ws->thermal_bath_active, ws->temperature_k, ws->thermal_seed, step_id);

    /* Swap ping-pong pointers so u, v now hold (u^{n+1}, v^{n+1/2}) without extra copies */
    std::swap(ws->u, ws->u_next);
    std::swap(ws->v, ws->v_next);

    /* Force evaluation at t_end = t_start + dt_sub */
    if (!elasto_evaluate_forces_fp64(ctx, d_m_end, t_start + dt_sub, dt_sub, true, true, stream)) {
        return false;
    }

    /* Half-Kick 2 on (v^{n+1/2}, F^{n+1}) -> v^{n+1} */
    const uint32_t max_z = std::max(ws->fz_nz, ws->nz);
    const dim3 blk2(16u, 16u, 1u);
    const dim3 grd2((max_x + blk2.x - 1u) / blk2.x, (max_y + blk2.y - 1u) / blk2.y, max_z);
    verlet_half_kick2_fp64_kernel<<<grd2, blk2, 0, stream>>>(
        dims, ws->d_faces_x, ws->d_faces_y, ws->d_faces_z,
        ws->d_fx, ws->d_fy, ws->d_fz,
        ws->v.x, ws->v.y, ws->v.z,
        dt_sub, ws->plane_stress_2d,
        ws->thermal_bath_active, ws->temperature_k, ws->thermal_seed, step_id);

    fullmag_fdm_note_operator_device_execution(ctx, FULLMAG_FDM_OPERATOR_ELASTODYNAMICS_VERLET);
    const cudaError_t err = cudaGetLastError();
    if (err != cudaSuccess) { set_cuda_error(ctx, "elasto_verlet_substep_fp64", err); return false; }
    return true;
}

bool elasto_eval_cubic_hermite_m(
    Context &ctx,
    const double *d_m0,
    const double *d_h_dm0,
    const double *d_m1,
    const double *d_h_dm1,
    double theta,
    double *d_m_out,
    cudaStream_t stream)
{
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr) return true;
    const uint32_t threads = 256u;
    const uint32_t blocks = static_cast<uint32_t>((ws->n_cells + threads - 1u) / threads);
    eval_cubic_hermite_m_kernel<<<blocks, threads, 0, stream>>>(
        d_m0, d_h_dm0, d_m1, d_h_dm1, theta, ws->n_cells, d_m_out);
    const cudaError_t err = cudaGetLastError();
    if (err != cudaSuccess) { set_cuda_error(ctx, "eval_cubic_hermite_m", err); return false; }
    return true;
}

static uint32_t compute_subcycle_count(const ElastodynamicsDeviceWorkspace &ws, double dt_stage) {
    if (dt_stage <= 0.0 || ws.dt_mech_s <= 0.0) return 1u;
    const double ratio = dt_stage / ws.dt_mech_s;
    const uint32_t n = static_cast<uint32_t>(std::ceil(ratio));
    return std::max<uint32_t>(1u, n);
}

bool elasto_advance_stage_subcycled(
    Context &ctx,
    double t_start,
    double dt_stage,
    const double *d_m_start,
    const double *d_m_end,
    cudaStream_t stream)
{
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr || dt_stage <= 0.0) return true;

    const uint32_t n_sub = compute_subcycle_count(*ws, dt_stage);
    const double dt_sub = dt_stage / static_cast<double>(n_sub);
    const uint32_t threads = 256u;
    const uint32_t blocks = static_cast<uint32_t>((ws->n_cells + threads - 1u) / threads);

    for (uint32_t s = 0; s < n_sub; ++s) {
        const double f0 = static_cast<double>(s) / static_cast<double>(n_sub);
        const double f1 = static_cast<double>(s + 1u) / static_cast<double>(n_sub);
        const double t0 = t_start + f0 * dt_stage;
        const double *ms = d_m_start;
        const double *me = d_m_end;
        if (d_m_start != nullptr && d_m_end != nullptr) {
            lerp_m_mech_kernel<<<blocks, threads, 0, stream>>>(d_m_start, d_m_end, f0, ws->n_cells, ws->d_cell_m_stage_a);
            lerp_m_mech_kernel<<<blocks, threads, 0, stream>>>(d_m_start, d_m_end, f1, ws->n_cells, ws->d_cell_m_stage_b);
            ms = ws->d_cell_m_stage_a;
            me = ws->d_cell_m_stage_b;
        }
        bool ok = false;
        if (ws->scheme == FULLMAG_FDM_MECH_SCHEME_IMEX_Z) {
            ok = elasto_imex_z_substep_fp64(ctx, ms, me, t0, dt_sub, stream);
        } else if (ws->scheme == FULLMAG_FDM_MECH_SCHEME_IMPLICIT_HHT) {
            ok = elasto_hht_substep_fp64(ctx, ms, me, t0, dt_sub, stream);
        } else if (ws->precision == FULLMAG_FDM_PRECISION_SINGLE) {
            ok = elasto_verlet_substep_fp32(ctx, ms, me, t0, dt_sub, stream);
        } else {
            ok = elasto_verlet_substep_fp64(ctx, ms, me, t0, dt_sub, stream);
        }
        if (!ok) return false;
    }
    return true;
}

bool elasto_advance_hermite_corrector_on_stages(
    Context &ctx,
    double t_start,
    double h_step,
    const double *stage_c,
    uint32_t stage_count,
    const double *d_m0,
    const double *d_h_dm0,
    const double *d_m1,
    const double *d_h_dm1,
    double atol_u,
    double rtol_u,
    double &out_eta_u,
    cudaStream_t stream)
{
    auto *ws = ctx.elasto_ws;
    out_eta_u = 0.0;
    if (ws == nullptr || h_step <= 0.0 || stage_count < 2u) return true;

    /* Save predictor endpoint u_pred, then rewind to u_pre_step and replay with cubic Hermite m_H(theta)! */
    if (ws->precision == FULLMAG_FDM_PRECISION_SINGLE) {
        if (!elasto_sync_fp64_from_fp32(ctx, stream)) return false;
    }
    if (!elasto_snapshot_state_to_pred(ctx, stream)) return false;
    if (!elasto_restore_state_from_pre_step(ctx, stream)) return false;

    for (uint32_t st = 0; st + 1u < stage_count; ++st) {
        const double th0 = stage_c[st];
        const double th1 = stage_c[st + 1u];
        const double dt_stage = (th1 - th0) * h_step;
        if (dt_stage <= 0.0) continue;
        const uint32_t n_sub = compute_subcycle_count(*ws, dt_stage);
        const double dt_sub = dt_stage / static_cast<double>(n_sub);

        for (uint32_t s = 0; s < n_sub; ++s) {
            const double ta = th0 + (th1 - th0) * (static_cast<double>(s) / static_cast<double>(n_sub));
            const double tb = th0 + (th1 - th0) * (static_cast<double>(s + 1u) / static_cast<double>(n_sub));
            if (!elasto_eval_cubic_hermite_m(ctx, d_m0, d_h_dm0, d_m1, d_h_dm1, ta, ws->d_cell_m_stage_a, stream) ||
                !elasto_eval_cubic_hermite_m(ctx, d_m0, d_h_dm0, d_m1, d_h_dm1, tb, ws->d_cell_m_stage_b, stream)) {
                return false;
            }
            const double t0 = t_start + ta * h_step;
            bool ok = false;
            if (ws->scheme == FULLMAG_FDM_MECH_SCHEME_IMEX_Z) {
                ok = elasto_imex_z_substep_fp64(ctx, ws->d_cell_m_stage_a, ws->d_cell_m_stage_b, t0, dt_sub, stream);
            } else if (ws->scheme == FULLMAG_FDM_MECH_SCHEME_IMPLICIT_HHT) {
                ok = elasto_hht_substep_fp64(ctx, ws->d_cell_m_stage_a, ws->d_cell_m_stage_b, t0, dt_sub, stream);
            } else if (ws->precision == FULLMAG_FDM_PRECISION_SINGLE) {
                ok = elasto_verlet_substep_fp32(ctx, ws->d_cell_m_stage_a, ws->d_cell_m_stage_b, t0, dt_sub, stream);
            } else {
                ok = elasto_verlet_substep_fp64(ctx, ws->d_cell_m_stage_a, ws->d_cell_m_stage_b, t0, dt_sub, stream);
            }
            if (!ok) return false;
        }
    }

    if (ws->precision == FULLMAG_FDM_PRECISION_SINGLE) {
        if (!elasto_sync_fp64_from_fp32(ctx, stream)) return false;
    }

    /* Reduce eta_u = max_f |u_corr - u_pred| / (atol_u + rtol_u * max(|u_pre|, |u_corr|)) on GPU!
     * Only 1 scalar double (8 B control scalar) is copied back to host -> hot_loop_full_vector_d2h_bytes == 0! */
    cudaMemsetAsync(&ws->d_energy_reduce[5], 0, sizeof(double), stream);
    const uint32_t threads = 256u;
    auto launch_eta = [&](const double *r, const double *p, const double *c, uint64_t cnt) {
        if (cnt == 0u) return;
        const uint32_t b = static_cast<uint32_t>((cnt + threads - 1u) / threads);
        reduce_hermite_eta_u_kernel<<<b, threads, 0, stream>>>(
            r, p, c, cnt, atol_u, rtol_u, &ws->d_energy_reduce[5]);
    };
    launch_eta(ws->u_pre_step.x, ws->u_pred.x, ws->u.x, ws->padded_fx_count);
    launch_eta(ws->u_pre_step.y, ws->u_pred.y, ws->u.y, ws->padded_fy_count);
    launch_eta(ws->u_pre_step.z, ws->u_pred.z, ws->u.z, ws->padded_fz_count);

    double eta_u_host = 0.0;
    const cudaError_t err = fullmag_fdm_receipt_cuda_memcpy_async(
        ctx, &eta_u_host, &ws->d_energy_reduce[5], sizeof(double), cudaMemcpyDeviceToHost, stream);
    if (err != cudaSuccess) { set_cuda_error(ctx, "hermite_eta_u.d2h", err); return false; }
    if (stream != nullptr) cudaStreamSynchronize(stream);
    else cudaDeviceSynchronize();
    fullmag_fdm_record_control_scalar_d2h(ctx, sizeof(double));
    fullmag_fdm_record_control_scalar_host_sync(ctx);

    ws->last_eta_u = eta_u_host;
    out_eta_u = eta_u_host;
    return true;
}

/* ── Shared Matrix-Free Stiffness Matvec K_h*x & Quasistatic RHS b(m) Helpers ── */

__global__ void scatter_dof_to_padded_u_kernel(
    const PaddedGridDims dims,
    const uint8_t *__restrict__ dof_axis,
    const int32_t *__restrict__ dof_face_idx,
    const double *__restrict__ x_dof,
    uint32_t n_dof,
    double *__restrict__ ux,
    double *__restrict__ uy,
    double *__restrict__ uz)
{
    const uint32_t d = blockIdx.x * blockDim.x + threadIdx.x;
    if (d >= n_dof) return;
    const uint8_t ax = dof_axis[d];
    const int32_t f = dof_face_idx[d];
    const double val = x_dof[d];
    if (ax == 0u) ux[dims.compact_fx_to_padded(f)] = val;
    else if (ax == 1u) uy[dims.compact_fy_to_padded(f)] = val;
    else uz[dims.compact_fz_to_padded(f)] = val;
}

__global__ void apply_dirichlet_values_padded_u_kernel(
    const PaddedGridDims dims,
    const DeviceFaceInfo *__restrict__ faces_x,
    const DeviceFaceInfo *__restrict__ faces_y,
    const DeviceFaceInfo *__restrict__ faces_z,
    bool homogeneous,
    double *__restrict__ ux,
    double *__restrict__ uy,
    double *__restrict__ uz)
{
    const uint32_t ix = blockIdx.x * blockDim.x + threadIdx.x;
    const uint32_t iy = blockIdx.y * blockDim.y + threadIdx.y;
    const uint32_t iz = blockIdx.z;
    if (ix < dims.fx_nx && iy < dims.ny && iz < dims.nz) {
        const uint64_t f = (static_cast<uint64_t>(iz) * dims.ny + iy) * dims.fx_nx + ix;
        if (!faces_x[f].active || faces_x[f].is_dirichlet) {
            ux[dims.idx_fx_xyz(ix, iy, iz)] = (!homogeneous && faces_x[f].active) ? faces_x[f].dirichlet_value : 0.0;
        }
    }
    if (ix < dims.nx && iy < dims.fy_ny && iz < dims.nz) {
        const uint64_t f = (static_cast<uint64_t>(iz) * dims.fy_ny + iy) * dims.nx + ix;
        if (!faces_y[f].active || faces_y[f].is_dirichlet) {
            uy[dims.idx_fy_xyz(ix, iy, iz)] = (!homogeneous && faces_y[f].active) ? faces_y[f].dirichlet_value : 0.0;
        }
    }
    if (ix < dims.nx && iy < dims.ny && iz < dims.fz_nz) {
        const uint64_t f = (static_cast<uint64_t>(iz) * dims.ny + iy) * dims.nx + ix;
        if (!faces_z[f].active || faces_z[f].is_dirichlet) {
            uz[dims.idx_fz_xyz(ix, iy, iz)] = (!homogeneous && faces_z[f].active) ? faces_z[f].dirichlet_value : 0.0;
        }
    }
}

__global__ void gather_padded_u_to_dof_kernel(
    const PaddedGridDims dims,
    const uint8_t *__restrict__ dof_axis,
    const int32_t *__restrict__ dof_face_idx,
    const double *__restrict__ ux,
    const double *__restrict__ uy,
    const double *__restrict__ uz,
    uint32_t n_dof,
    double *__restrict__ x_dof)
{
    const uint32_t d = blockIdx.x * blockDim.x + threadIdx.x;
    if (d >= n_dof) return;
    const uint8_t ax = dof_axis[d];
    const int32_t f = dof_face_idx[d];
    if (ax == 0u) x_dof[d] = ux[dims.compact_fx_to_padded(f)];
    else if (ax == 1u) x_dof[d] = uy[dims.compact_fy_to_padded(f)];
    else x_dof[d] = uz[dims.compact_fz_to_padded(f)];
}

__global__ void gather_force_to_dof_kernel(
    const uint8_t *__restrict__ dof_axis,
    const int32_t *__restrict__ dof_face_idx,
    const double *__restrict__ fx,
    const double *__restrict__ fy,
    const double *__restrict__ fz,
    double scale,
    uint32_t n_dof,
    double *__restrict__ y_dof)
{
    const uint32_t d = blockIdx.x * blockDim.x + threadIdx.x;
    if (d >= n_dof) return;
    const uint8_t ax = dof_axis[d];
    const int32_t f = dof_face_idx[d];
    const double val = (ax == 0u) ? fx[f] : ((ax == 1u) ? fy[f] : fz[f]);
    y_dof[d] = scale * val;
}

bool elasto_scatter_dof_to_padded_u(
    Context &ctx, const double *d_x_dof, cudaStream_t stream)
{
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr) return true;
    const PaddedGridDims dims = make_padded_dims(*ws);
    const uint32_t max_x = std::max(ws->fx_nx, ws->nx);
    const uint32_t max_y = std::max(ws->fy_ny, ws->ny);
    const uint32_t max_z = std::max(ws->fz_nz, ws->nz);
    const dim3 blk(16u, 16u, 1u);
    const dim3 grd((max_x + blk.x - 1u) / blk.x, (max_y + blk.y - 1u) / blk.y, max_z);
    apply_dirichlet_values_padded_u_kernel<<<grd, blk, 0, stream>>>(
        dims, ws->d_faces_x, ws->d_faces_y, ws->d_faces_z, false,
        ws->u.x, ws->u.y, ws->u.z);
    if (ws->n_dof > 0u) {
        const uint32_t tb = (ws->n_dof + 255u) / 256u;
        scatter_dof_to_padded_u_kernel<<<tb, 256u, 0, stream>>>(
            dims, ws->d_dof_axis, ws->d_dof_face_idx, d_x_dof, ws->n_dof,
            ws->u.x, ws->u.y, ws->u.z);
    }
    return cudaGetLastError() == cudaSuccess;
}

bool elasto_gather_padded_u_to_dof(
    Context &ctx, double *d_x_dof, cudaStream_t stream)
{
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr || ws->n_dof == 0u) return true;
    const PaddedGridDims dims = make_padded_dims(*ws);
    const uint32_t tb = (ws->n_dof + 255u) / 256u;
    gather_padded_u_to_dof_kernel<<<tb, 256u, 0, stream>>>(
        dims, ws->d_dof_axis, ws->d_dof_face_idx,
        ws->u.x, ws->u.y, ws->u.z, ws->n_dof, d_x_dof);
    return cudaGetLastError() == cudaSuccess;
}

/* Matrix-free exact SPD stiffness matvec: y_dof = K_h * x_dof = -F_lin_hom(x_dof)!
 * Uses u_next as temporary displacement buffer so primary ws->u is untouched! */
bool elasto_apply_stiffness_matvec(
    Context &ctx, const double *d_x_dof, double *d_y_dof, cudaStream_t stream)
{
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr || ws->n_dof == 0u) return true;
    const PaddedGridDims dims = make_padded_dims(*ws);
    const uint32_t threads = 256u;

    /* Zero u_next & scatter x_dof (homogeneous Dirichlet = 0) */
    cudaMemsetAsync(ws->u_next.x, 0, ws->padded_fx_count * sizeof(double), stream);
    cudaMemsetAsync(ws->u_next.y, 0, ws->padded_fy_count * sizeof(double), stream);
    cudaMemsetAsync(ws->u_next.z, 0, ws->padded_fz_count * sizeof(double), stream);
    const uint32_t tb = (ws->n_dof + threads - 1u) / threads;
    scatter_dof_to_padded_u_kernel<<<tb, threads, 0, stream>>>(
        dims, ws->d_dof_axis, ws->d_dof_face_idx, d_x_dof, ws->n_dof,
        ws->u_next.x, ws->u_next.y, ws->u_next.z);

    /* Homogeneous linear ghost closure (zero loads, zero eigenstresses) */
    if (ws->n_ghost > 0u) {
        cudaMemsetAsync(ws->d_bdy_ghost_gamma_pred, 0, ws->n_ghost * sizeof(double), stream);
        if (ws->has_any_aniso_coupling || ws->include_rotation) {
            /* Update anis_cell_shear_buf for homogeneous x_dof */
            const uint32_t gb = (ws->n_ghost + threads - 1u) / threads;
            solve_boundary_ghost_shear_jacobi_kernel<<<gb, threads, 0, stream>>>(
                dims, ws->d_ghost_edges, ws->n_ghost,
                ws->d_edges[0], ws->d_edges[1], ws->d_edges[2],
                ws->d_material_id_mask, ws->d_materials, ws->d_theta_cell,
                ws->u_next.x, ws->u_next.y, ws->u_next.z,
                ws->v_next.x, ws->v_next.y, ws->v_next.z,
                nullptr, nullptr, nullptr, false,
                false, 0.0, false, false,
                ws->d_anis_cell_shear_buf,
                ws->d_bdy_ghost_gamma_pred, ws->d_bdy_eps_hist_pred);
        }
    }

    /* Pass 1: Edge homogeneous linear stresses */
    for (int fam = 0; fam < 3; ++fam) {
        if (ws->n_edges[fam] == 0u) continue;
        const uint32_t eb = static_cast<uint32_t>((ws->n_edges[fam] + threads - 1u) / threads);
        compute_edge_stresses_fp64_kernel<<<eb, threads, 0, stream>>>(
            dims, ws->d_edges[fam], ws->n_edges[fam],
            ws->d_material_id_mask, ws->d_materials, ws->d_theta_cell,
            ws->u_next.x, ws->u_next.y, ws->u_next.z,
            nullptr, nullptr, nullptr,
            ws->d_bdy_ghost_gamma_pred, ws->d_bdy_eps_hist_pred,
            ws->include_rotation ? ws->d_cell_m_mech : nullptr,
            nullptr, ws->d_cell_eps_voigt,
            false, true, true, 0.0, 0.0, false,
            ws->d_edge_eps[fam], ws->d_edge_eps_rate[fam], ws->d_edge_omega[fam],
            ws->d_edge_sigma_sym[fam], ws->d_edge_sigma_rot[fam]);
        copy_corner_rotations_v_kernel<<<eb, threads, 0, stream>>>(
            ws->d_edges[fam], ws->n_edges[fam], ws->d_edge_omega[fam]);
    }

    /* Pass 2: Cell homogeneous linear normal stresses */
    const uint32_t cb = static_cast<uint32_t>((ws->n_cells + threads - 1u) / threads);
    compute_cell_normal_stresses_fp64_kernel<<<cb, threads, 0, stream>>>(
        dims, ws->d_material_id_mask, ws->d_materials, ws->d_theta_cell,
        ws->u_next.x, ws->u_next.y, ws->u_next.z,
        nullptr, nullptr, nullptr,
        ws->d_edge_eps[0], ws->d_edge_eps[1], ws->d_edge_eps[2],
        ws->d_edge_eps_rate[0], ws->d_edge_eps_rate[1], ws->d_edge_eps_rate[2],
        nullptr, nullptr, ws->plane_stress_2d,
        false, true, 0.0,
        ws->d_cell_eps_voigt, ws->d_anis_cell_shear_buf, ws->d_cell_sigma_norm);

    /* Re-run edge pass if anisotropic coupling (normal->shear coupling C_{ij}, i>=3, j<3) */
    if (ws->has_any_aniso_coupling) {
        if (ws->n_ghost > 0u) {
            const uint32_t gb = (ws->n_ghost + threads - 1u) / threads;
            solve_boundary_ghost_shear_jacobi_kernel<<<gb, threads, 0, stream>>>(
                dims, ws->d_ghost_edges, ws->n_ghost,
                ws->d_edges[0], ws->d_edges[1], ws->d_edges[2],
                ws->d_material_id_mask, ws->d_materials, ws->d_theta_cell,
                ws->u_next.x, ws->u_next.y, ws->u_next.z,
                ws->v_next.x, ws->v_next.y, ws->v_next.z,
                nullptr, nullptr, nullptr, false,
                false, 0.0, false, false,
                ws->d_anis_cell_shear_buf,
                ws->d_bdy_ghost_gamma_pred, ws->d_bdy_eps_hist_pred);
        }
        for (int fam = 0; fam < 3; ++fam) {
            if (ws->n_edges[fam] == 0u) continue;
            const uint32_t eb = static_cast<uint32_t>((ws->n_edges[fam] + threads - 1u) / threads);
            compute_edge_stresses_fp64_kernel<<<eb, threads, 0, stream>>>(
                dims, ws->d_edges[fam], ws->n_edges[fam],
                ws->d_material_id_mask, ws->d_materials, ws->d_theta_cell,
                ws->u_next.x, ws->u_next.y, ws->u_next.z,
                nullptr, nullptr, nullptr,
                ws->d_bdy_ghost_gamma_pred, ws->d_bdy_eps_hist_pred,
                ws->include_rotation ? ws->d_cell_m_mech : nullptr,
                nullptr, ws->d_cell_eps_voigt,
                false, true, true, 0.0, 0.0, false,
                ws->d_edge_eps[fam], ws->d_edge_eps_rate[fam], ws->d_edge_omega[fam],
                ws->d_edge_sigma_sym[fam], ws->d_edge_sigma_rot[fam]);
        }
    }

    /* Pass 3: Nodal force assembly into d_fx/d_fy/d_fz, then y_dof = -F_dof = +K_h * x_dof! */
    const uint32_t max_x = std::max(ws->fx_nx, ws->nx);
    const uint32_t max_y = std::max(ws->fy_ny, ws->ny);
    const uint32_t max_z = std::max(ws->fz_nz, ws->nz);
    const dim3 blk(16u, 16u, 1u);
    const dim3 grd((max_x + blk.x - 1u) / blk.x, (max_y + blk.y - 1u) / blk.y, max_z);
    verlet_normal_force_init_fp64_kernel<<<grd, blk, 0, stream>>>(
        dims, ws->d_faces_x, ws->d_faces_y, ws->d_faces_z,
        ws->d_cell_sigma_norm, ws->plane_stress_2d, false,
        ws->d_fx, ws->d_fy, ws->d_fz);
    for (int fam = 0; fam < 3; ++fam) {
        if (ws->n_edges[fam] == 0u) continue;
        const uint32_t eb = static_cast<uint32_t>((ws->n_edges[fam] + threads - 1u) / threads);
        verlet_edge_shear_force_scatter_fp64_kernel<<<eb, threads, 0, stream>>>(
            dims, ws->d_edges[fam], ws->n_edges[fam],
            ws->d_edge_sigma_sym[fam], ws->d_edge_sigma_rot[fam],
            nullptr, false, false,
            ws->d_faces_x, ws->d_faces_y, ws->d_faces_z,
            ws->d_fx, ws->d_fy, ws->d_fz);
    }
    gather_force_to_dof_kernel<<<tb, threads, 0, stream>>>(
        ws->d_dof_axis, ws->d_dof_face_idx, ws->d_fx, ws->d_fy, ws->d_fz, -1.0, ws->n_dof, d_y_dof);
    const cudaError_t err = cudaGetLastError();
    if (err != cudaSuccess) { set_cuda_error(ctx, "elasto_apply_stiffness_matvec", err); return false; }
    return true;
}

/* Assemble exact quasistatic RHS: b_dof = F(u_dof=0, u_dir=g_D, v=0, m, t) so K_h * u_dof = b_dof! */
bool elasto_assemble_quasistatic_rhs(
    Context &ctx, const double *d_m_mech, double time_s, double *d_rhs_dof, cudaStream_t stream)
{
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr || ws->n_dof == 0u) return true;
    /* Temporarily zero primary u (leaving Dirichlet values) and evaluate exact static force F(0, m, t) */
    std::swap(ws->u, ws->u_next);
    cudaMemsetAsync(ws->u.x, 0, ws->padded_fx_count * sizeof(double), stream);
    cudaMemsetAsync(ws->u.y, 0, ws->padded_fy_count * sizeof(double), stream);
    cudaMemsetAsync(ws->u.z, 0, ws->padded_fz_count * sizeof(double), stream);
    const PaddedGridDims dims = make_padded_dims(*ws);
    const uint32_t max_x = std::max(ws->fx_nx, ws->nx);
    const uint32_t max_y = std::max(ws->fy_ny, ws->ny);
    const uint32_t max_z = std::max(ws->fz_nz, ws->nz);
    const dim3 blk(16u, 16u, 1u);
    const dim3 grd((max_x + blk.x - 1u) / blk.x, (max_y + blk.y - 1u) / blk.y, max_z);
    apply_dirichlet_values_padded_u_kernel<<<grd, blk, 0, stream>>>(
        dims, ws->d_faces_x, ws->d_faces_y, ws->d_faces_z, false,
        ws->u.x, ws->u.y, ws->u.z);

    const bool saved_kv = ws->has_any_kv;
    ws->has_any_kv = false; /* Quasistatic equilibrium drops viscous velocity terms */
    const bool ok = elasto_evaluate_forces_fp64(ctx, d_m_mech, time_s, 0.0, false, false, stream);
    ws->has_any_kv = saved_kv;
    std::swap(ws->u, ws->u_next);
    if (!ok) return false;

    const uint32_t tb = (ws->n_dof + 255u) / 256u;
    gather_force_to_dof_kernel<<<tb, 256u, 0, stream>>>(
        ws->d_dof_axis, ws->d_dof_face_idx, ws->d_fx, ws->d_fy, ws->d_fz, +1.0, ws->n_dof, d_rhs_dof);
    const cudaError_t err = cudaGetLastError();
    if (err != cudaSuccess) { set_cuda_error(ctx, "elasto_assemble_quasistatic_rhs", err); return false; }
    return true;
}

} // namespace elastodynamics
} // namespace fdm
} // namespace fullmag
