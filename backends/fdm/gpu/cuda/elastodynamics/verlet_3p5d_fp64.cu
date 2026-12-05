/*
 * verlet_3p5d_fp64.cu — Race-free 2-kernel 3.5D ping-pong FP64 Velocity-Verlet,
 * L-stable viscoelastic BDF2 free-surface closure (Variant A damped Jacobi on
 * coupled K_gg + true a-posteriori residual check + automatic Variant B exact
 * SPD Jacobi-PCG fallback), localized theta_c, PlaneStress2D, Melcher O(omega^2)
 * corner weights, ADE-CFS-PML pre-stress coordinate stretching, matrix-free
 * stiffness/viscous matvec (K_h + ratio * C_KV), and Hermite multirate corrector.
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
#include <string>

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

inline bool can_use_bdf2_now(const ElastodynamicsDeviceWorkspace &ws, double dt_step) {
    return ws.has_any_kv && ws.bdf2_valid_steps >= 1u && dt_step > 0.0 && ws.bdf2_last_dt > 0.0 &&
           std::fabs(dt_step - ws.bdf2_last_dt) <= 1.0e-12 * std::max(dt_step, ws.bdf2_last_dt);
}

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
    const double sigma_v = sqrt((rayleigh_gamma * kBoltzmann * temperature_k * dt_sub) / mass);
    curandStatePhilox4_32_10_t rng;
    const uint64_t seq = (static_cast<uint64_t>(step_id) << 33) ^
                         (static_cast<uint64_t>(half_kick_id) << 31) ^
                         face_global_id;
    curand_init(seed, seq, 0ULL, &rng);
    return sigma_v * curand_normal_double(&rng);
}

__device__ inline void lk_tangential_tractions_device(
    const DeviceEdgeInfo &e,
    const PaddedGridDims &dims,
    const double *vx,
    const double *vy,
    const double *vz,
    double &tp_lk_out,
    double &tq_lk_out)
{
    tp_lk_out = 0.0;
    tq_lk_out = 0.0;
    if (vx == nullptr) return;
    const uint8_t p = (e.family == kEdgeYz) ? 1u : 0u;
    const uint8_t q = (e.family == kEdgeXy) ? 1u : 2u;
    if (e.impedance_p > 0.0 && e.sign_q != 0) {
        const int32_t fp_in = (e.f_p_m >= 0) ? e.f_p_m : e.f_p_p;
        if (fp_in >= 0) {
            const double vp = dims.read_u(p, fp_in, vx, vy, vz);
            tp_lk_out = -static_cast<double>(e.sign_q) * e.impedance_p * vp;
        }
    }
    if (e.impedance_q > 0.0 && e.sign_p != 0) {
        const int32_t fq_in = (e.f_q_m >= 0) ? e.f_q_m : e.f_q_p;
        if (fq_in >= 0) {
            const double vq = dims.read_u(q, fq_in, vx, vy, vz);
            tq_lk_out = -static_cast<double>(e.sign_p) * e.impedance_q * vq;
        }
    }
}

/* ── Kernel 1: Race-free 3.5D Ping-Pong Half-Kick 1 + Drift (24.61 KiB / 49.22 KiB smem) ── */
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
    for (uint32_t iz = 0; iz < max_z; ++iz) {
        const uint32_t slot = (iz % 3u) * (kSmemHeightY * kSmemStrideX) + (ty + 1u) * kSmemStrideX + (tx + 1u);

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
                    info.thermal_mass_damping, info.mass, dt_sub);
                const double v_half = ((1.0 - c_half) * v0 + (half_dt / info.mass) * fx_in[f] + noise)
                                      / (1.0 + c_half);
                vx_out[p] = v_half;
                ux_out[p] = smem[slot] + dt_sub * v_half;
            }
        }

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
                    info.thermal_mass_damping, info.mass, dt_sub);
                const double v_half = ((1.0 - c_half) * v0 + (half_dt / info.mass) * fy_in[f] + noise)
                                      / (1.0 + c_half);
                vy_out[p] = v_half;
                uy_out[p] = u0 + dt_sub * v_half;
            }
        }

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
                    info.thermal_mass_damping, info.mass, dt_sub);
                const double v_half = ((1.0 - c_half) * v0 + (half_dt / info.mass) * fz_in[f] + noise)
                                      / (1.0 + c_half);
                vz_out[p] = v_half;
                uz_out[p] = u0 + dt_sub * v_half;
            }
        }
        __syncthreads();
    }
}

/* ============================================================================
 * Modular Staggered Kinematics & Stress Kernels (1-to-1 match with Task 7)
 * ============================================================================ */

__global__ void compute_edge_kinematics_fp64_kernel(
    const PaddedGridDims dims,
    const DeviceEdgeInfo *__restrict__ edges,
    uint64_t n_edges,
    const double *__restrict__ ux,
    const double *__restrict__ uy,
    const double *__restrict__ uz,
    const double *__restrict__ ghost_eps,
    bool homogeneous_dirichlet,
    double *__restrict__ out_eps,
    double *__restrict__ out_omega)
{
    const uint64_t ei = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (ei >= n_edges) return;
    const auto &e = edges[ei];
    if (e.kind == kEdgeAir) {
        if (out_eps != nullptr) out_eps[ei] = 0.0;
        if (out_omega != nullptr) out_omega[ei] = 0.0;
        return;
    }

    double g1 = 0.0, g2 = 0.0;
    edge_known_gammas_device(e, dims, ux, uy, uz, homogeneous_dirichlet, g1, g2);

    double eps = 0.0, omega = 0.0;
    if (e.kind == kEdgeInterior || e.kind == kEdgeDirichletQ ||
        e.kind == kEdgeDirichletP || e.kind == kEdgeCornerBothDirichlet) {
        eps = 0.5 * (g1 + g2);
        omega = 0.5 * (g1 - g2);
    } else if (e.kind == kEdgeGhostQ) {
        eps = (ghost_eps != nullptr && e.ghost_idx >= 0) ? ghost_eps[e.ghost_idx] : 0.0;
        omega = eps - g2;
    } else if (e.kind == kEdgeGhostP) {
        eps = (ghost_eps != nullptr && e.ghost_idx >= 0) ? ghost_eps[e.ghost_idx] : 0.0;
        omega = g1 - eps;
    } else if (e.kind == kEdgeCornerBothFree) {
        eps = (ghost_eps != nullptr && e.ghost_idx >= 0) ? ghost_eps[e.ghost_idx] : 0.0;
        omega = 0.0;
    }
    if (out_eps != nullptr) out_eps[ei] = eps;
    if (out_omega != nullptr) out_omega[ei] = omega;
}

/* Cell-averaged lattice angular velocity Omega_lat = 0.5 * curl(v) = (-om_dot_yz, +om_dot_xz, -om_dot_xy). */
__global__ void compute_cell_omega_lat_fp64_kernel(
    const PaddedGridDims dims,
    const uint16_t *__restrict__ mat_mask,
    const double *__restrict__ edge_om_dot_yz,
    const double *__restrict__ edge_om_dot_xz,
    const double *__restrict__ edge_om_dot_xy,
    bool plane_stress_2d,
    double *__restrict__ out_omega_lat)
{
    const uint64_t c = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    const uint64_t n_cells = static_cast<uint64_t>(dims.nx) * dims.ny * dims.nz;
    if (c >= n_cells) return;
    if (mat_mask[c] == 0u) {
        out_omega_lat[3u * c + 0u] = 0.0;
        out_omega_lat[3u * c + 1u] = 0.0;
        out_omega_lat[3u * c + 2u] = 0.0;
        return;
    }

    const uint32_t ix = static_cast<uint32_t>(c % dims.nx);
    const uint32_t iy = static_cast<uint32_t>((c / dims.nx) % dims.ny);
    const uint32_t iz = static_cast<uint32_t>(c / (static_cast<uint64_t>(dims.nx) * dims.ny));
    const uint32_t ixp = dims.periodic[0] ? ((ix + 1u) % dims.nx) : (ix + 1u);
    const uint32_t iyp = dims.periodic[1] ? ((iy + 1u) % dims.ny) : (iy + 1u);
    const uint32_t izp = dims.periodic[2] ? ((iz + 1u) % dims.nz) : (iz + 1u);

    const uint32_t ey_yz = dims.fy_ny, ex_xz = dims.fx_nx, ex_xy = dims.fx_nx, ey_xy = dims.fy_ny;
    auto e_yz = [&](uint32_t y_, uint32_t z_) -> uint64_t { return (static_cast<uint64_t>(z_) * ey_yz + y_) * dims.nx + ix; };
    auto e_xz = [&](uint32_t x_, uint32_t z_) -> uint64_t { return (static_cast<uint64_t>(z_) * dims.ny + iy) * ex_xz + x_; };
    auto e_xy = [&](uint32_t x_, uint32_t y_) -> uint64_t { return (static_cast<uint64_t>(iz) * ey_xy + y_) * ex_xy + x_; };

    const double om_xy = 0.25 * (
        edge_om_dot_xy[e_xy(ix, iy)] + edge_om_dot_xy[e_xy(ixp, iy)] +
        edge_om_dot_xy[e_xy(ix, iyp)] + edge_om_dot_xy[e_xy(ixp, iyp)]);
    double om_yz = 0.0, om_xz = 0.0;
    if (!plane_stress_2d) {
        om_yz = 0.25 * (
            edge_om_dot_yz[e_yz(iy, iz)] + edge_om_dot_yz[e_yz(iyp, iz)] +
            edge_om_dot_yz[e_yz(iy, izp)] + edge_om_dot_yz[e_yz(iyp, izp)]);
        om_xz = 0.25 * (
            edge_om_dot_xz[e_xz(ix, iz)] + edge_om_dot_xz[e_xz(ixp, iz)] +
            edge_om_dot_xz[e_xz(ix, izp)] + edge_om_dot_xz[e_xz(ixp, izp)]);
    }

    out_omega_lat[3u * c + 0u] = -om_yz;
    out_omega_lat[3u * c + 1u] = +om_xz;
    out_omega_lat[3u * c + 2u] = -om_xy;
}

struct SingleGridAlphaView {
    const double *alpha_field = nullptr;
    uint32_t mech_nx = 0u;
    uint32_t mech_ny = 0u;
    uint32_t mag_nx = 0u;
    uint32_t mag_ny = 0u;
    uint32_t mag_nz = 0u;
    uint32_t ox = 0u;
    uint32_t oy = 0u;
    uint32_t oz = 0u;
};

static inline SingleGridAlphaView make_single_grid_alpha_view(const Context &ctx, const ElastodynamicsDeviceWorkspace &ws) {
    SingleGridAlphaView view{};
    if (!ctx.has_multilayer_plan_v2 &&
        ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE &&
        ctx.alpha_field != nullptr) {
        view.alpha_field = static_cast<const double *>(ctx.alpha_field);
        view.mech_nx = ws.nx;
        view.mech_ny = ws.ny;
        view.mag_nx = ctx.nx;
        view.mag_ny = ctx.ny;
        view.mag_nz = ctx.nz;
        view.ox = ws.mag_subgrid_offset[0];
        view.oy = ws.mag_subgrid_offset[1];
        view.oz = ws.mag_subgrid_offset[2];
    }
    return view;
}

__device__ __forceinline__ double resolve_alpha_for_mech_cell_device(
    uint64_t c,
    const SingleGridAlphaView &view,
    double fallback_alpha)
{
    if (view.alpha_field == nullptr || view.mech_nx == 0u || view.mech_ny == 0u) {
        return fallback_alpha;
    }
    const uint32_t gx = static_cast<uint32_t>(c % view.mech_nx);
    const uint32_t gy = static_cast<uint32_t>((c / view.mech_nx) % view.mech_ny);
    const uint32_t gz = static_cast<uint32_t>(c / (static_cast<uint64_t>(view.mech_nx) * view.mech_ny));
    if (gx >= view.ox && gy >= view.oy && gz >= view.oz) {
        const uint32_t lx = gx - view.ox;
        const uint32_t ly = gy - view.oy;
        const uint32_t lz = gz - view.oz;
        if (lx < view.mag_nx && ly < view.mag_ny && lz < view.mag_nz) {
            const uint64_t mi = (static_cast<uint64_t>(lz) * view.mag_ny + ly) * view.mag_nx + lx;
            return view.alpha_field[mi];
        }
    }
    return fallback_alpha;
}

/* Reciprocal antisymmetric Einstein-de Haas dissipative stress:
 *   q = (alpha * mu0 * Ms / (2 * gamma0)) * (m x (dm/dt - Omega x m))
 *   sigma_EdH = [+q_x (yz), -q_y (xz), +q_z (xy)]. */
__global__ void compute_cell_sigma_edh_fp64_kernel(
    uint64_t n_cells,
    const uint16_t *__restrict__ mat_mask,
    const DeviceElasticMaterial *__restrict__ materials,
    const double *__restrict__ m_mech,
    const double *__restrict__ dm_dt_mech,
    MagneticQuadrature quadrature,
    const double *__restrict__ omega_lat,
    SingleGridAlphaView alpha_view,
    double *__restrict__ out_sigma_edh)
{
    const uint64_t c = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (c >= n_cells) return;
    const uint16_t mid = mat_mask[c];
    if (mid == 0u || m_mech == nullptr) {
        out_sigma_edh[3u * c + 0u] = 0.0;
        out_sigma_edh[3u * c + 1u] = 0.0;
        out_sigma_edh[3u * c + 2u] = 0.0;
        return;
    }
    const auto &mat = materials[mid];
    const double alpha_eff = resolve_alpha_for_mech_cell_device(c, alpha_view, mat.alpha_llg);
    if (!mat.include_barnett || !mat.is_magnetic || !(alpha_eff > 0.0) || !(mat.gamma0_m_a_s > 0.0)) {
        out_sigma_edh[3u * c + 0u] = 0.0;
        out_sigma_edh[3u * c + 1u] = 0.0;
        out_sigma_edh[3u * c + 2u] = 0.0;
        return;
    }

    const double ox = (omega_lat != nullptr) ? omega_lat[3u * c + 0u] : 0.0;
    const double oy = (omega_lat != nullptr) ? omega_lat[3u * c + 1u] : 0.0;
    const double oz = (omega_lat != nullptr) ? omega_lat[3u * c + 2u] : 0.0;

    double qx = 0.0, qy = 0.0, qz = 0.0;
    const double base_pref = (alpha_eff * mel::vacuum_permeability) / (2.0 * mat.gamma0_m_a_s);
    for (uint64_t k = quadrature.begin(c); k < quadrature.end(c); ++k) {
        const auto *sample = quadrature.samples ? (quadrature.samples + k) : nullptr;
        const double ms = sample ? sample->ms : mat.ms;
        if (!(ms > 0.0)) continue;
        const double w = sample ? sample->cell_weight : 1.0;
        const double mx = m_mech[3u * k + 0u];
        const double my = m_mech[3u * k + 1u];
        const double mz = m_mech[3u * k + 2u];
        const double dmx = (dm_dt_mech != nullptr) ? dm_dt_mech[3u * k + 0u] : 0.0;
        const double dmy = (dm_dt_mech != nullptr) ? dm_dt_mech[3u * k + 1u] : 0.0;
        const double dmz = (dm_dt_mech != nullptr) ? dm_dt_mech[3u * k + 2u] : 0.0;
        /* rel = dm/dt - Omega x m */
        const double rx = dmx - (oy * mz - oz * my);
        const double ry = dmy - (oz * mx - ox * mz);
        const double rz = dmz - (ox * my - oy * mx);
        /* m x rel */
        const double pref = w * base_pref * ms;
        qx += pref * (my * rz - mz * ry);
        qy += pref * (mz * rx - mx * rz);
        qz += pref * (mx * ry - my * rx);
    }

    out_sigma_edh[3u * c + 0u] = +qx; /* yz */
    out_sigma_edh[3u * c + 1u] = -qy; /* xz */
    out_sigma_edh[3u * c + 2u] = +qz; /* xy */
}

/* Direct Barnett rotational Gilbert torque on single magnetic grid (FP64):
 *   tau_Barnett = (alpha * m x (m x Omega) - alpha^2 * (m x Omega)) / (1 + alpha^2). */
__global__ void add_barnett_torque_single_grid_fp64_kernel(
    const double *__restrict__ mx_in,
    const double *__restrict__ my_in,
    const double *__restrict__ mz_in,
    const uint8_t *__restrict__ active_mask,
    int has_active_mask,
    const uint8_t *__restrict__ frozen_mask,
    int has_frozen_mask,
    const double *__restrict__ alpha_field,
    double alpha_scalar,
    uint32_t mag_nx, uint32_t mag_ny, uint32_t mag_nz,
    uint32_t ox, uint32_t oy, uint32_t oz,
    uint32_t mech_nx, uint32_t mech_ny, uint32_t mech_nz,
    const uint16_t *__restrict__ mat_mask,
    const DeviceElasticMaterial *__restrict__ materials,
    const double *__restrict__ omega_lat,
    double *__restrict__ rhs_x,
    double *__restrict__ rhs_y,
    double *__restrict__ rhs_z)
{
    const uint64_t mi = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    const uint64_t n_mag = static_cast<uint64_t>(mag_nx) * mag_ny * mag_nz;
    if (mi >= n_mag) return;
    if (has_active_mask && active_mask != nullptr && active_mask[mi] == 0u) return;
    if (has_frozen_mask && frozen_mask != nullptr && frozen_mask[mi] != 0u) return;

    const uint32_t lx = static_cast<uint32_t>(mi % mag_nx);
    const uint32_t ly = static_cast<uint32_t>((mi / mag_nx) % mag_ny);
    const uint32_t lz = static_cast<uint32_t>(mi / (static_cast<uint64_t>(mag_nx) * mag_ny));
    const uint32_t gx = lx + ox, gy = ly + oy, gz = lz + oz;
    if (gx >= mech_nx || gy >= mech_ny || gz >= mech_nz) return;

    const uint64_t c = (static_cast<uint64_t>(gz) * mech_ny + gy) * mech_nx + gx;
    const uint16_t mid = mat_mask[c];
    if (mid == 0u) return;
    const auto &mat = materials[mid];
    if (!mat.include_barnett) return;

    const double alpha = (alpha_field != nullptr) ? alpha_field[mi] : alpha_scalar;
    if (!(alpha > 0.0)) return;

    const double mx = mx_in[mi];
    const double my = my_in[mi];
    const double mz = mz_in[mi];
    const double wx = omega_lat[3u * c + 0u];
    const double wy = omega_lat[3u * c + 1u];
    const double wz = omega_lat[3u * c + 2u];

    /* c = m x Omega */
    const double cx = my * wz - mz * wy;
    const double cy = mz * wx - mx * wz;
    const double cz = mx * wy - my * wx;
    /* cc = m x (m x Omega) */
    const double ccx = my * cz - mz * cy;
    const double ccy = mz * cx - mx * cz;
    const double ccz = mx * cy - my * cx;

    const double inv = 1.0 / (1.0 + alpha * alpha);
    const double a2 = alpha * alpha;
    rhs_x[mi] += inv * (alpha * ccx - a2 * cx);
    rhs_y[mi] += inv * (alpha * ccy - a2 * cy);
    rhs_z[mi] += inv * (alpha * ccz - a2 * cz);
}

/* Direct Barnett rotational Gilbert torque on one multilayer magnetic layer (FP64):
 * Pulls cell-centered Omega = 0.5*curl(v) from mechanical cells with include_barnett=1
 * using exact volume-weighted pull_map entries, matching Rust multilayer_reference.rs. */
__global__ void add_barnett_torque_multilayer_layer_fp64_kernel(
    const double *__restrict__ mx_in,
    const double *__restrict__ my_in,
    const double *__restrict__ mz_in,
    const uint8_t *__restrict__ active_mask,
    double alpha,
    uint64_t layer_cells,
    const uint32_t *__restrict__ pull_offsets,
    const DeviceOverlapEntry *__restrict__ pull_entries,
    const uint32_t *__restrict__ sample_mech_cell,
    const uint16_t *__restrict__ mat_mask,
    const DeviceElasticMaterial *__restrict__ materials,
    const double *__restrict__ omega_lat,
    double *__restrict__ rhs_x,
    double *__restrict__ rhs_y,
    double *__restrict__ rhs_z)
{
    const uint64_t mi = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (mi >= layer_cells) return;
    if (active_mask != nullptr && active_mask[mi] == 0u) return;
    if (!(alpha > 0.0)) return;

    const uint32_t begin = pull_offsets[mi];
    const uint32_t end = pull_offsets[mi + 1u];
    double wx = 0.0, wy = 0.0, wz = 0.0;
    for (uint32_t p = begin; p < end; ++p) {
        const auto &e = pull_entries[p];
        const uint32_t c = sample_mech_cell[e.src_idx];
        const uint16_t mid = mat_mask[c];
        if (mid == 0u || !materials[mid].include_barnett) continue;
        wx += e.weight * omega_lat[3u * c + 0u];
        wy += e.weight * omega_lat[3u * c + 1u];
        wz += e.weight * omega_lat[3u * c + 2u];
    }
    if (wx == 0.0 && wy == 0.0 && wz == 0.0) return;

    const double mx = mx_in[mi];
    const double my = my_in[mi];
    const double mz = mz_in[mi];
    const double cx = my * wz - mz * wy;
    const double cy = mz * wx - mx * wz;
    const double cz = mx * wy - my * wx;
    const double ccx = my * cz - mz * cy;
    const double ccy = mz * cx - mx * cz;
    const double ccz = mx * cy - my * cx;

    const double inv = 1.0 / (1.0 + alpha * alpha);
    const double a2 = alpha * alpha;
    rhs_x[mi] += inv * (alpha * ccx - a2 * cx);
    rhs_y[mi] += inv * (alpha * ccy - a2 * cy);
    rhs_z[mi] += inv * (alpha * ccz - a2 * cz);
}

__global__ void finite_diff_dm_dt_kernel(
    const double *__restrict__ m_start,
    const double *__restrict__ m_end,
    double inv_dt,
    uint64_t count,
    double *__restrict__ out_dm_dt)
{
    const uint64_t k = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (k >= count) return;
    const double mx = m_end[3u * k + 0u];
    const double my = m_end[3u * k + 1u];
    const double mz = m_end[3u * k + 2u];
    const double dx = (mx - m_start[3u * k + 0u]) * inv_dt;
    const double dy = (my - m_start[3u * k + 1u]) * inv_dt;
    const double dz = (mz - m_start[3u * k + 2u]) * inv_dt;
    const double dot = dx * mx + dy * my + dz * mz;
    out_dm_dt[3u * k + 0u] = dx - dot * mx;
    out_dm_dt[3u * k + 1u] = dy - dot * my;
    out_dm_dt[3u * k + 2u] = dz - dot * mz;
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

__global__ void compute_cell_strains_and_rotations_fp64_kernel(
    const PaddedGridDims dims,
    const uint16_t *__restrict__ mat_mask,
    const double *__restrict__ ux,
    const double *__restrict__ uy,
    const double *__restrict__ uz,
    const double *__restrict__ edge_eps_yz,
    const double *__restrict__ edge_eps_xz,
    const double *__restrict__ edge_eps_xy,
    const double *__restrict__ edge_omg_yz,
    const double *__restrict__ edge_omg_xz,
    const double *__restrict__ edge_omg_xy,
    bool plane_stress_2d,
    double *__restrict__ cell_e_voigt,
    double *__restrict__ cell_omega,
    double *__restrict__ anis_cell_shear_buf)
{
    const uint64_t c = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    const uint64_t n_cells = static_cast<uint64_t>(dims.nx) * dims.ny * dims.nz;
    if (c >= n_cells) return;
    if (mat_mask[c] == 0u) {
        for (int k = 0; k < 6; ++k) cell_e_voigt[6u * c + k] = 0.0;
        if (cell_omega != nullptr) {
            cell_omega[3u * c + 0u] = 0.0;
            cell_omega[3u * c + 1u] = 0.0;
            cell_omega[3u * c + 2u] = 0.0;
        }
        if (anis_cell_shear_buf != nullptr) {
            anis_cell_shear_buf[3u * c + 0u] = 0.0;
            anis_cell_shear_buf[3u * c + 1u] = 0.0;
            anis_cell_shear_buf[3u * c + 2u] = 0.0;
        }
        return;
    }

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

    const uint32_t ey_yz = dims.fy_ny, ex_xz = dims.fx_nx, ex_xy = dims.fx_nx, ey_xy = dims.fy_ny;
    auto e_yz = [&](uint32_t y_, uint32_t z_) -> uint64_t { return (static_cast<uint64_t>(z_) * ey_yz + y_) * dims.nx + ix; };
    auto e_xz = [&](uint32_t x_, uint32_t z_) -> uint64_t { return (static_cast<uint64_t>(z_) * dims.ny + iy) * ex_xz + x_; };
    auto e_xy = [&](uint32_t x_, uint32_t y_) -> uint64_t { return (static_cast<uint64_t>(iz) * ey_xy + y_) * ex_xy + x_; };

    const uint64_t xy0 = e_xy(ix, iy), xy1 = e_xy(ixp, iy), xy2 = e_xy(ix, iyp), xy3 = e_xy(ixp, iyp);
    const double g_xy = 0.5 * (edge_eps_xy[xy0] + edge_eps_xy[xy1] + edge_eps_xy[xy2] + edge_eps_xy[xy3]);

    double g_yz = 0.0, g_xz = 0.0;
    double omg_yz = 0.0, omg_xz = 0.0, omg_xy = 0.0;
    if (cell_omega != nullptr && edge_omg_xy != nullptr) {
        omg_xy = 0.25 * (edge_omg_xy[xy0] + edge_omg_xy[xy1] + edge_omg_xy[xy2] + edge_omg_xy[xy3]);
    }
    if (!plane_stress_2d) {
        const uint64_t yz0 = e_yz(iy, iz), yz1 = e_yz(iyp, iz), yz2 = e_yz(iy, izp), yz3 = e_yz(iyp, izp);
        const uint64_t xz0 = e_xz(ix, iz), xz1 = e_xz(ixp, iz), xz2 = e_xz(ix, izp), xz3 = e_xz(ixp, izp);
        g_yz = 0.5 * (edge_eps_yz[yz0] + edge_eps_yz[yz1] + edge_eps_yz[yz2] + edge_eps_yz[yz3]);
        g_xz = 0.5 * (edge_eps_xz[xz0] + edge_eps_xz[xz1] + edge_eps_xz[xz2] + edge_eps_xz[xz3]);
        if (cell_omega != nullptr && edge_omg_yz != nullptr && edge_omg_xz != nullptr) {
            omg_yz = 0.25 * (edge_omg_yz[yz0] + edge_omg_yz[yz1] + edge_omg_yz[yz2] + edge_omg_yz[yz3]);
            omg_xz = 0.25 * (edge_omg_xz[xz0] + edge_omg_xz[xz1] + edge_omg_xz[xz2] + edge_omg_xz[xz3]);
        }
    }

    cell_e_voigt[6u * c + 0u] = exx;
    cell_e_voigt[6u * c + 1u] = eyy;
    cell_e_voigt[6u * c + 2u] = ezz;
    cell_e_voigt[6u * c + 3u] = g_yz;
    cell_e_voigt[6u * c + 4u] = g_xz;
    cell_e_voigt[6u * c + 5u] = g_xy;

    if (cell_omega != nullptr) {
        cell_omega[3u * c + 0u] = omg_yz;
        cell_omega[3u * c + 1u] = omg_xz;
        cell_omega[3u * c + 2u] = omg_xy;
    }
    if (anis_cell_shear_buf != nullptr) {
        anis_cell_shear_buf[3u * c + 0u] = g_yz;
        anis_cell_shear_buf[3u * c + 1u] = g_xz;
        anis_cell_shear_buf[3u * c + 2u] = g_xy;
    }
}

__global__ void compute_ghost_edot_bdf_kernel(
    const double *__restrict__ ghost_eps,
    const double *__restrict__ ghost_hist,
    uint32_t n_ghost,
    double dt_step,
    bool use_bdf2,
    bool include_hist,
    double *__restrict__ out_ghost_edot)
{
    const uint32_t gi = blockIdx.x * blockDim.x + threadIdx.x;
    if (gi >= n_ghost) return;
    if (dt_step <= 0.0) {
        out_ghost_edot[gi] = 0.0;
        return;
    }
    const double eps = ghost_eps[gi];
    const double alpha_over_dt = (use_bdf2 ? 1.5 : 1.0) / dt_step;
    if (!include_hist) {
        out_ghost_edot[gi] = alpha_over_dt * eps;
        return;
    }
    const double en = ghost_hist[2u * gi + 0u];
    const double enm1 = ghost_hist[2u * gi + 1u];
    out_ghost_edot[gi] = use_bdf2
        ? ((3.0 * eps - 4.0 * en + enm1) / (2.0 * dt_step))
        : ((eps - en) / dt_step);
}

__global__ void commit_bdf2_ghost_history_kernel(
    const double *__restrict__ ghost_eps,
    uint32_t n_ghost,
    double *__restrict__ bdf2_hist_buf)
{
    const uint32_t gi = blockIdx.x * blockDim.x + threadIdx.x;
    if (gi >= n_ghost) return;
    const double eps_n = bdf2_hist_buf[2u * gi + 0u];
    bdf2_hist_buf[2u * gi + 1u] = eps_n;
    bdf2_hist_buf[2u * gi + 0u] = ghost_eps[gi];
}

/* Cell Stress Kernel (exact 1-to-1 match with staggered_grid.rs:2870-2998):
 * Computes cell_sigma_norm[3*c], cell_anis_shear[3*c], and cell_mel_rot[3*c] from
 * ALREADY PML-stretched cell_e_voigt, cell_omega, and cell_edot_voigt! */
__global__ void compute_cell_stresses_fp64_kernel(
    uint64_t n_cells,
    const uint16_t *__restrict__ mat_mask,
    const DeviceElasticMaterial *__restrict__ materials,
    const double *__restrict__ theta_cell,
    const double *__restrict__ cell_e_voigt,
    const double *__restrict__ cell_edot_voigt,
    const double *__restrict__ cell_omega,
    const double *__restrict__ m_mech, MagneticQuadrature quadrature,
    const double *__restrict__ static_cell_stress,
    const double *__restrict__ cell_drive_stress,
    bool plane_stress_2d,
    bool use_viscous,
    bool viscous_only,
    bool linear_homogeneous_only,
    double linear_viscous_ratio,
    bool include_static_loads,
    uint8_t stiff_mode,
    const double *__restrict__ cell_sigma_edh,
    const double *__restrict__ cell_p_shift,
    double *__restrict__ out_cell_sigma_norm,
    double *__restrict__ out_cell_anis_shear,
    double *__restrict__ out_cell_mel_rot,
    SingleGridAlphaView alpha_view = SingleGridAlphaView{},
    const double *__restrict__ extra_cell_stress = nullptr)
{
    const uint64_t c = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (c >= n_cells) return;
    const uint16_t mid = mat_mask[c];
    if (mid == 0u) {
        if (out_cell_sigma_norm != nullptr) {
            out_cell_sigma_norm[3u * c + 0u] = 0.0;
            out_cell_sigma_norm[3u * c + 1u] = 0.0;
            out_cell_sigma_norm[3u * c + 2u] = 0.0;
        }
        if (out_cell_anis_shear != nullptr) {
            out_cell_anis_shear[3u * c + 0u] = 0.0;
            out_cell_anis_shear[3u * c + 1u] = 0.0;
            out_cell_anis_shear[3u * c + 2u] = 0.0;
        }
        if (out_cell_mel_rot != nullptr) {
            out_cell_mel_rot[3u * c + 0u] = 0.0;
            out_cell_mel_rot[3u * c + 1u] = 0.0;
            out_cell_mel_rot[3u * c + 2u] = 0.0;
        }
        return;
    }

    const auto &mat = materials[mid];
    const double th = theta_cell[c];

    double e[6]{};
    if (!viscous_only && cell_e_voigt != nullptr) {
        for (int k = 0; k < 6; ++k) e[k] = cell_e_voigt[6u * c + k];
    }
    double ed[6]{};
    const bool eval_visc = (viscous_only || use_viscous) && mat.has_kv;
    if (eval_visc) {
        if (linear_viscous_ratio > 0.0 && !viscous_only) {
            for (int k = 0; k < 6; ++k) ed[k] = linear_viscous_ratio * e[k];
        } else if (cell_edot_voigt != nullptr) {
            for (int k = 0; k < 6; ++k) ed[k] = cell_edot_voigt[6u * c + k];
        }
    }

    double p_src[6]{};
    if (!viscous_only && !linear_homogeneous_only) {
        if (m_mech != nullptr) {
            magnetic_cell_stress(mat, quadrature, c, m_mech, p_src);
        }
        if (cell_drive_stress != nullptr) {
            for (int k = 0; k < 6; ++k) p_src[k] += cell_drive_stress[6u * c + k];
        }
        if (include_static_loads && static_cell_stress != nullptr) {
            for (int k = 0; k < 6; ++k) p_src[k] += static_cell_stress[6u * c + k];
        }
    }
    if (!viscous_only && extra_cell_stress != nullptr) {
        for (int k = 0; k < 6; ++k) p_src[k] += extra_cell_stress[6u * c + k];
    }

    /* v2.1 Pillar 2: Nanson surface-tilt shape-anisotropy stress (full or linear K_ss^shape part) */
    double sig_shape_rot[3] = {0.0, 0.0, 0.0};
    if (!viscous_only && mat.include_shape_rotation && m_mech != nullptr &&
        cell_e_voigt != nullptr && cell_omega != nullptr) {
        const double om[3] = {cell_omega[3u * c + 0u], cell_omega[3u * c + 1u], cell_omega[3u * c + 2u]};
        double e_sh = 0.0, sig_sh_sym[6]{};
        eval_shape_rotation_cell_device(
            mat, quadrature, c, m_mech, e, om, linear_homogeneous_only,
            e_sh, sig_sh_sym, sig_shape_rot, nullptr);
        for (int k = 0; k < 6; ++k) p_src[k] += sig_sh_sym[k];
    }

    /* Melcher O(omega^2) + Shape Rotation + Einstein-de Haas antisymmetric cell stress */
    if (out_cell_mel_rot != nullptr) {
        double sr_out[3] = {sig_shape_rot[0], sig_shape_rot[1], sig_shape_rot[2]};
        if (!viscous_only && mat.include_rotation && m_mech != nullptr && cell_omega != nullptr) {
            const double om[3] = {cell_omega[3u * c + 0u], cell_omega[3u * c + 1u], cell_omega[3u * c + 2u]};
            double sr[3]{};
            magnetic_cell_rotation(mat, quadrature, c, m_mech, om, sr);
            if (linear_homogeneous_only) {
                const double om0[3] = {0.0, 0.0, 0.0};
                double sr0[3]{};
                magnetic_cell_rotation(mat, quadrature, c, m_mech, om0, sr0);
                for (int k = 0; k < 3; ++k) sr_out[k] += (sr[k] - sr0[k]);
            } else {
                for (int k = 0; k < 3; ++k) sr_out[k] += sr[k];
            }
        }
        if (cell_sigma_edh != nullptr && (!linear_homogeneous_only || linear_viscous_ratio > 0.0)) {
            const double edh_scale = linear_homogeneous_only ? linear_viscous_ratio : 1.0;
            sr_out[0] += edh_scale * cell_sigma_edh[3u * c + 0u];
            sr_out[1] += edh_scale * cell_sigma_edh[3u * c + 1u];
            sr_out[2] += edh_scale * cell_sigma_edh[3u * c + 2u];
        } else if (!viscous_only && linear_homogeneous_only && linear_viscous_ratio > 0.0 &&
                   mat.include_barnett && mat.is_magnetic && mat.gamma0_m_a_s > 0.0 &&
                   m_mech != nullptr && cell_omega != nullptr) {
            /* Exact symmetric linear Barnett drag from cell_omega (includes boundary ghost gamma!) */
            const double alpha_eff = resolve_alpha_for_mech_cell_device(c, alpha_view, mat.alpha_llg);
            if (alpha_eff > 0.0) {
                const double ox = -linear_viscous_ratio * cell_omega[3u * c + 0u];
                const double oy = +linear_viscous_ratio * cell_omega[3u * c + 1u];
                const double oz = -linear_viscous_ratio * cell_omega[3u * c + 2u];
                const double base_pref = (alpha_eff * mel::vacuum_permeability) / (2.0 * mat.gamma0_m_a_s);
                double qx = 0.0, qy = 0.0, qz = 0.0;
                for (uint64_t k = quadrature.begin(c); k < quadrature.end(c); ++k) {
                    const auto *sample = quadrature.samples ? (quadrature.samples + k) : nullptr;
                    const double ms = sample ? sample->ms : mat.ms;
                    if (!(ms > 0.0)) continue;
                    const double w = sample ? sample->cell_weight : 1.0;
                    const double mx = m_mech[3u * k + 0u];
                    const double my = m_mech[3u * k + 1u];
                    const double mz = m_mech[3u * k + 2u];
                    /* rel = -(Omega x m) */
                    const double rx = -(oy * mz - oz * my);
                    const double ry = -(oz * mx - ox * mz);
                    const double rz = -(ox * my - oy * mx);
                    const double pref = w * base_pref * ms;
                    qx += pref * (my * rz - mz * ry);
                    qy += pref * (mz * rx - mx * rz);
                    qz += pref * (mx * ry - my * rx);
                }
                sr_out[0] += +qx;
                sr_out[1] += -qy;
                sr_out[2] += +qz;
            }
        }
        out_cell_mel_rot[3u * c + 0u] = sr_out[0];
        out_cell_mel_rot[3u * c + 1u] = sr_out[1];
        out_cell_mel_rot[3u * c + 2u] = sr_out[2];
    }

    if (plane_stress_2d) {
        const double ea[3] = {e[0], e[1], e[5]};
        const double eda[3] = {ed[0], ed[1], ed[5]};
        double sa[3] = {p_src[0], p_src[1], p_src[5]};
        if (!viscous_only) {
            double inv_soo[3]{};
            if (!linear_homogeneous_only || extra_cell_stress != nullptr) {
                const double s_oo[3] = {p_src[2], p_src[3], p_src[4]};
                for (int i = 0; i < 3; ++i)
                    for (int j = 0; j < 3; ++j) inv_soo[i] += mat.ps2d_c_oo_inv[i][j] * s_oo[j];
            }
            for (int i = 0; i < 3; ++i) {
                if (!linear_homogeneous_only || extra_cell_stress != nullptr) {
                    for (int j = 0; j < 3; ++j) sa[i] -= mat.ps2d_c_io[i][j] * inv_soo[j];
                }
                for (int j = 0; j < 3; ++j) {
                    const double w = ((i == 2 && j < 2) || (i < 2 && j == 2)) ? th : 1.0;
                    sa[i] += w * mat.ps2d_c_in_eff[i][j] * ea[j];
                }
            }
        }
        double shear_anis = sa[2] - (viscous_only ? 0.0 : mat.ps2d_c_in_eff[2][2] * ea[2]);
        if (eval_visc) {
            double sv[3]{};
            for (int i = 0; i < 3; ++i) {
                for (int j = 0; j < 3; ++j) {
                    const double w = ((i == 2 && j < 2) || (i < 2 && j == 2)) ? th : 1.0;
                    sv[i] += w * mat.ps2d_eta_in_eff[i][j] * eda[j];
                }
            }
            sa[0] += sv[0];
            sa[1] += sv[1];
            shear_anis += sv[2] - mat.ps2d_eta_in_eff[2][2] * eda[2];
        }
        if (out_cell_sigma_norm != nullptr) {
            out_cell_sigma_norm[3u * c + 0u] = sa[0];
            out_cell_sigma_norm[3u * c + 1u] = sa[1];
            out_cell_sigma_norm[3u * c + 2u] = 0.0;
        }
        if (out_cell_anis_shear != nullptr) {
            out_cell_anis_shear[3u * c + 0u] = 0.0;
            out_cell_anis_shear[3u * c + 1u] = 0.0;
            out_cell_anis_shear[3u * c + 2u] = shear_anis;
        }
        return;
    }

    /* 3D cell normal stresses */
    if (out_cell_sigma_norm != nullptr) {
        const double (*c_norm)[6] =
            (stiff_mode == kStiffReduced) ? mat.c_red :
            ((stiff_mode == kStiffAugmentedLagrangian) ? mat.c_al : mat.c_voigt);
        const double p_sh = (!viscous_only && !linear_homogeneous_only && cell_p_shift != nullptr)
                            ? cell_p_shift[c] : 0.0;
        for (int a = 0; a < 3; ++a) {
            double s = p_src[a] - p_sh;
            if (!viscous_only) {
                for (int j = 0; j < 3; ++j) s += c_norm[a][j] * e[j];
                if (mat.has_aniso_coupling) {
                    for (int j = 3; j < 6; ++j) s += th * mat.delta_c_anis[a][j] * e[j];
                }
            }
            if (eval_visc) {
                for (int j = 0; j < 3; ++j) s += mat.eta_voigt[a][j] * ed[j];
                if (mat.has_aniso_kv) {
                    for (int j = 3; j < 6; ++j) s += th * mat.delta_eta_anis[a][j] * ed[j];
                }
            }
            out_cell_sigma_norm[3u * c + a] = s;
        }
    }

    /* 3D cell shear anisotropic + mel + drive stresses (ALL 6 Voigt components for BOTH delta_c_anis AND delta_eta_anis!) */
    if (out_cell_anis_shear != nullptr) {
        for (int a = 0; a < 3; ++a) {
            const int row = a + 3;
            double sh = p_src[row];
            if (!viscous_only && mat.has_aniso_coupling) {
                double sum = 0.0;
                for (int j = 0; j < 6; ++j) sum += mat.delta_c_anis[row][j] * e[j];
                sh += th * sum;
            }
            if (eval_visc && mat.has_aniso_kv) {
                double sum = 0.0;
                for (int j = 0; j < 6; ++j) sum += mat.delta_eta_anis[row][j] * ed[j];
                sh += th * sum;
            }
            out_cell_anis_shear[3u * c + a] = sh;
        }
    }
}

/* Edge Stress Assembly Kernel from Cell Stresses (exact 1-to-1 match with staggered_grid.rs:3000-3040) */
__global__ void compute_edge_stresses_from_cells_fp64_kernel(
    const DeviceEdgeInfo *__restrict__ edges,
    uint64_t n_edges,
    const double *__restrict__ edge_eps,
    const double *__restrict__ edge_edot,
    const double *__restrict__ cell_anis_shear,
    const double *__restrict__ cell_mel_rot,
    bool use_viscous,
    bool viscous_only,
    double linear_viscous_ratio,
    double *__restrict__ out_sigma_sym,
    double *__restrict__ out_sigma_rot)
{
    const uint64_t ei = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (ei >= n_edges) return;
    const auto &e = edges[ei];
    if (e.kind == kEdgeAir || e.n_mech == 0u) {
        out_sigma_sym[ei] = 0.0;
        out_sigma_rot[ei] = 0.0;
        return;
    }

    const double inv_n = 1.0 / static_cast<double>(e.n_mech);
    double sum_cell_sym = 0.0;
    double sum_cell_rot = 0.0;
    for (uint8_t k = 0; k < e.n_mech; ++k) {
        const int32_t c = e.cells[k];
        if (c < 0) continue;
        sum_cell_sym += cell_anis_shear[3u * c + e.family];
        if (cell_mel_rot != nullptr) {
            sum_cell_rot += cell_mel_rot[3u * c + e.family];
        }
    }
    if (cell_mel_rot != nullptr) {
        for (uint8_t k = 0; k < e.opp_corner_count; ++k) {
            const int32_t cc = e.opp_corner_cells[k];
            if (cc >= 0) sum_cell_rot += cell_mel_rot[3u * cc + e.family];
        }
    }

    double s_sym = inv_n * sum_cell_sym;
    if (!viscous_only) {
        s_sym += 2.0 * e.c_eff * edge_eps[ei];
    }
    if ((viscous_only || use_viscous) && e.eta_eff > 0.0) {
        const double ed = (linear_viscous_ratio > 0.0 && !viscous_only)
                          ? (linear_viscous_ratio * edge_eps[ei])
                          : ((edge_edot != nullptr) ? edge_edot[ei] : 0.0);
        s_sym += 2.0 * e.eta_eff * ed;
    }
    out_sigma_sym[ei] = s_sym;
    out_sigma_rot[ei] = (e.kind == kEdgeCornerBothFree || cell_mel_rot == nullptr) ? 0.0 : (inv_n * sum_cell_rot);
}

/* ============================================================================
 * Boundary Ghost Closure Kernels (Exact Uncoupled + Coupled Variant A -> B PCG)
 * ============================================================================ */

__global__ void solve_boundary_ghost_uncoupled_fp64_kernel(
    const PaddedGridDims dims,
    const DeviceGhostEdgeRef *__restrict__ ghost_refs,
    uint32_t n_ghost,
    const DeviceEdgeInfo *__restrict__ edges_yz,
    const DeviceEdgeInfo *__restrict__ edges_xz,
    const DeviceEdgeInfo *__restrict__ edges_xy,
    const uint16_t *__restrict__ mat_mask,
    const DeviceElasticMaterial *__restrict__ materials,
    const double *__restrict__ vx,
    const double *__restrict__ vy,
    const double *__restrict__ vz,
    const double *__restrict__ m_mech, MagneticQuadrature quadrature,
    const double *__restrict__ static_cell_stress,
    const double *__restrict__ cell_drive_stress,
    const double *__restrict__ cell_sigma_edh,
    const double *__restrict__ dyn_ghost_traction,
    bool plane_stress_2d,
    bool has_dyn_traction,
    bool include_static_loads,
    bool use_visc_bdf,
    bool viscous_only,
    bool linear_homogeneous_only,
    double dt_step,
    bool use_bdf2,
    const double *__restrict__ bdf2_hist_buf,
    double *__restrict__ ghost_eps_out,
    const double *__restrict__ extra_cell_stress = nullptr,
    double linear_viscous_ratio = 0.0)
{
    const uint32_t gi = blockIdx.x * blockDim.x + threadIdx.x;
    if (gi >= n_ghost) return;
    if (viscous_only || (linear_homogeneous_only && extra_cell_stress == nullptr)) {
        ghost_eps_out[gi] = 0.0;
        return;
    }

    const auto &gref = ghost_refs[gi];
    const DeviceEdgeInfo *elist =
        (gref.family == kEdgeYz) ? edges_yz :
        ((gref.family == kEdgeXz) ? edges_xz : edges_xy);
    const auto &e = elist[gref.edge_idx];
    const uint32_t shear_v = (gref.family == kEdgeYz) ? 3u : ((gref.family == kEdgeXz) ? 4u : 5u);

    double sig_mel_in = 0.0;
    for (uint8_t k = 0; k < e.n_mech; ++k) {
        const int32_t c = e.cells[k];
        if (c < 0) continue;
        const uint16_t mid = mat_mask[c];
        if (mid == 0u) continue;
        const auto &mat = materials[mid];
        double p_src[6]{};
        if (!linear_homogeneous_only) {
            if (m_mech != nullptr) {
                magnetic_cell_stress(mat, quadrature, c, m_mech, p_src);
            }
            if (cell_drive_stress != nullptr) {
                for (int j = 0; j < 6; ++j) p_src[j] += cell_drive_stress[6u * c + j];
            }
            if (include_static_loads && static_cell_stress != nullptr) {
                for (int j = 0; j < 6; ++j) p_src[j] += static_cell_stress[6u * c + j];
            }
        }
        if (extra_cell_stress != nullptr) {
            for (int j = 0; j < 6; ++j) p_src[j] += extra_cell_stress[6u * c + j];
        }
        if (plane_stress_2d && gref.family == kEdgeXy) {
            const double s_oo[3] = {p_src[2], p_src[3], p_src[4]};
            double inv_soo[3]{};
            for (int i = 0; i < 3; ++i)
                for (int j = 0; j < 3; ++j) inv_soo[i] += mat.ps2d_c_oo_inv[i][j] * s_oo[j];
            double corr = 0.0;
            for (int j = 0; j < 3; ++j) corr += mat.ps2d_c_io[2][j] * inv_soo[j];
            sig_mel_in += (p_src[5] - corr);
        } else {
            sig_mel_in += p_src[shear_v];
        }
    }
    const double inv_n = (e.n_mech > 0u) ? (1.0 / static_cast<double>(e.n_mech)) : 1.0;
    sig_mel_in *= inv_n;

    if (linear_homogeneous_only) {
        const double denom = 2.0 * e.c_eff + 2.0 * linear_viscous_ratio * e.eta_eff;
        ghost_eps_out[gi] = (denom > 0.0) ? (-sig_mel_in / denom) : 0.0;
        return;
    }

    double s_rot = 0.0;
    if (cell_sigma_edh != nullptr && e.kind != kEdgeCornerBothFree) {
        double sum_rot = 0.0;
        for (uint8_t k = 0; k < e.n_mech; ++k) {
            const int32_t c = e.cells[k];
            if (c >= 0) sum_rot += cell_sigma_edh[3u * c + gref.family];
        }
        for (uint8_t k = 0; k < e.opp_corner_count; ++k) {
            const int32_t cc = e.opp_corner_cells[k];
            if (cc >= 0) sum_rot += cell_sigma_edh[3u * cc + gref.family];
        }
        s_rot = inv_n * sum_rot;
    }

    double tp_lk = 0.0, tq_lk = 0.0;
    lk_tangential_tractions_device(e, dims, vx, vy, vz, tp_lk, tq_lk);
    const double dtp = has_dyn_traction ? dyn_ghost_traction[2u * gi + 0u] : 0.0;
    const double dtq = has_dyn_traction ? dyn_ghost_traction[2u * gi + 1u] : 0.0;
    const double tp = (include_static_loads ? gref.static_t_p_on_q : 0.0) + dtp + tp_lk;
    const double tq = (include_static_loads ? gref.static_t_q_on_p : 0.0) + dtq + tq_lk;

    double t_target = 0.0;
    double rot_shift = 0.0;
    if (e.kind == kEdgeGhostQ) {
        t_target = static_cast<double>(e.sign_q) * tp;
        rot_shift = +s_rot;
    } else if (e.kind == kEdgeGhostP) {
        t_target = static_cast<double>(e.sign_p) * tq;
        rot_shift = -s_rot;
    } else {
        t_target = 0.5 * (static_cast<double>(e.sign_q) * tp + static_cast<double>(e.sign_p) * tq);
    }

    const double r_np1 = t_target - sig_mel_in - rot_shift;
    if (use_visc_bdf && e.eta_eff > 0.0 && dt_step > 0.0) {
        const double en = bdf2_hist_buf[2u * gi + 0u];
        const double enm1 = bdf2_hist_buf[2u * gi + 1u];
        ghost_eps_out[gi] = bdf_step_scalar_device(e.c_eff, e.eta_eff, r_np1, en, enm1, dt_step, use_bdf2);
    } else {
        ghost_eps_out[gi] = (e.c_eff > 0.0) ? (r_np1 / (2.0 * e.c_eff)) : 0.0;
    }
}

__global__ void eval_ghost_gradient_from_cells_fp64_kernel(
    const PaddedGridDims dims,
    const DeviceGhostEdgeRef *__restrict__ ghost_refs,
    uint32_t n_ghost,
    const DeviceEdgeInfo *__restrict__ edges_yz,
    const DeviceEdgeInfo *__restrict__ edges_xz,
    const DeviceEdgeInfo *__restrict__ edges_xy,
    const double *__restrict__ edge_eps_yz,
    const double *__restrict__ edge_eps_xz,
    const double *__restrict__ edge_eps_xy,
    const double *__restrict__ edge_edot_yz,
    const double *__restrict__ edge_edot_xz,
    const double *__restrict__ edge_edot_xy,
    const double *__restrict__ cell_anis_shear,
    const double *__restrict__ cell_mel_rot,
    const double *__restrict__ vx,
    const double *__restrict__ vy,
    const double *__restrict__ vz,
    const double *__restrict__ dyn_ghost_traction,
    bool has_dyn_traction,
    bool include_rhs,
    bool include_static_loads,
    bool use_viscous,
    bool viscous_only,
    bool linear_homogeneous_only,
    double linear_viscous_ratio,
    double *__restrict__ grad_out)
{
    const uint32_t gi = blockIdx.x * blockDim.x + threadIdx.x;
    if (gi >= n_ghost) return;

    const auto &gref = ghost_refs[gi];
    const DeviceEdgeInfo *elist =
        (gref.family == kEdgeYz) ? edges_yz :
        ((gref.family == kEdgeXz) ? edges_xz : edges_xy);
    const double *eeps =
        (gref.family == kEdgeYz) ? edge_eps_yz :
        ((gref.family == kEdgeXz) ? edge_eps_xz : edge_eps_xy);
    const double *eedot =
        (gref.family == kEdgeYz) ? edge_edot_yz :
        ((gref.family == kEdgeXz) ? edge_edot_xz : edge_edot_xy);
    const auto &e = elist[gref.edge_idx];
    if (e.kind == kEdgeAir || e.n_mech == 0u) {
        grad_out[gi] = 0.0;
        return;
    }

    const double inv_n = 1.0 / static_cast<double>(e.n_mech);
    double sum_cell_sym = 0.0, sum_cell_rot = 0.0;
    for (uint8_t k = 0; k < e.n_mech; ++k) {
        const int32_t c = e.cells[k];
        if (c < 0) continue;
        sum_cell_sym += cell_anis_shear[3u * c + gref.family];
        if (cell_mel_rot != nullptr) {
            sum_cell_rot += cell_mel_rot[3u * c + gref.family];
        }
    }
    if (cell_mel_rot != nullptr) {
        for (uint8_t k = 0; k < e.opp_corner_count; ++k) {
            const int32_t cc = e.opp_corner_cells[k];
            if (cc >= 0) sum_cell_rot += cell_mel_rot[3u * cc + gref.family];
        }
    }

    double s_sym = inv_n * sum_cell_sym;
    if (!viscous_only) s_sym += 2.0 * e.c_eff * eeps[gref.edge_idx];
    if ((viscous_only || use_viscous) && e.eta_eff > 0.0) {
        const double ed = (linear_viscous_ratio > 0.0 && !viscous_only)
                          ? (linear_viscous_ratio * eeps[gref.edge_idx])
                          : ((eedot != nullptr) ? eedot[gref.edge_idx] : 0.0);
        s_sym += 2.0 * e.eta_eff * ed;
    }
    const double s_rot = (e.kind == kEdgeCornerBothFree || cell_mel_rot == nullptr) ? 0.0 : (inv_n * sum_cell_rot);

    double t_target = 0.0;
    if (include_rhs && !viscous_only && !linear_homogeneous_only) {
        double tp_lk = 0.0, tq_lk = 0.0;
        lk_tangential_tractions_device(e, dims, vx, vy, vz, tp_lk, tq_lk);
        const double dtp = has_dyn_traction ? dyn_ghost_traction[2u * gi + 0u] : 0.0;
        const double dtq = has_dyn_traction ? dyn_ghost_traction[2u * gi + 1u] : 0.0;
        const double tp = (include_static_loads ? gref.static_t_p_on_q : 0.0) + dtp + tp_lk;
        const double tq = (include_static_loads ? gref.static_t_q_on_p : 0.0) + dtq + tq_lk;
        if (e.kind == kEdgeGhostQ) {
            t_target = static_cast<double>(e.sign_q) * tp;
        } else if (e.kind == kEdgeGhostP) {
            t_target = static_cast<double>(e.sign_p) * tq;
        } else {
            t_target = 0.5 * (static_cast<double>(e.sign_q) * tp + static_cast<double>(e.sign_p) * tq);
        }
    }

    double lhs_stress = s_sym;
    if (e.kind == kEdgeGhostQ) lhs_stress = s_sym + s_rot;
    else if (e.kind == kEdgeGhostP) lhs_stress = s_sym - s_rot;

    grad_out[gi] = 2.0 * e.volume * (lhs_stress - t_target);
}

__global__ void ghost_init_diag_and_guess_kernel(
    const DeviceGhostEdgeRef *__restrict__ ghost_refs,
    uint32_t n_ghost,
    const DeviceEdgeInfo *__restrict__ edges_yz,
    const DeviceEdgeInfo *__restrict__ edges_xz,
    const DeviceEdgeInfo *__restrict__ edges_xy,
    bool viscous_only,
    double visc_weight,
    double *__restrict__ rhs_io,
    double *__restrict__ diag_out,
    double *__restrict__ gamma_out,
    double *__restrict__ scalars)
{
    __shared__ double ssum[256];
    const uint32_t gi = blockIdx.x * blockDim.x + threadIdx.x;
    double v2 = 0.0;
    if (gi < n_ghost) {
        const auto &gref = ghost_refs[gi];
        const DeviceEdgeInfo *elist =
            (gref.family == kEdgeYz) ? edges_yz :
            ((gref.family == kEdgeXz) ? edges_xz : edges_xy);
        const auto &e = elist[gref.edge_idx];
        const double eff_mod = viscous_only ? e.eta_eff : (e.c_eff + visc_weight * e.eta_eff);
        double d = 4.0 * e.volume * eff_mod;
        if (d <= 0.0) d = 1.0;
        const double r = -rhs_io[gi];
        rhs_io[gi] = r;
        diag_out[gi] = d;
        gamma_out[gi] = r / d;
        v2 = r * r;
    }
    ssum[threadIdx.x] = v2;
    __syncthreads();
    for (uint32_t s = 128u; s > 0u; s >>= 1u) {
        if (threadIdx.x < s) ssum[threadIdx.x] += ssum[threadIdx.x + s];
        __syncthreads();
    }
    if (threadIdx.x == 0u) atomicAdd(&scalars[0], ssum[0]);
}

__global__ void ghost_jacobi_sweep_kernel(
    uint32_t n_ghost,
    double omega,
    const double *__restrict__ rhs,
    const double *__restrict__ ap,
    const double *__restrict__ diag,
    double *__restrict__ gamma_io,
    double *__restrict__ scalars)
{
    __shared__ double ssum[256];
    const uint32_t gi = blockIdx.x * blockDim.x + threadIdx.x;
    double r2 = 0.0;
    if (gi < n_ghost && scalars[7] < 0.5) {
        const double ri = rhs[gi] - ap[gi];
        gamma_io[gi] += omega * ri / diag[gi];
        r2 = ri * ri;
    }
    ssum[threadIdx.x] = r2;
    __syncthreads();
    for (uint32_t s = 128u; s > 0u; s >>= 1u) {
        if (threadIdx.x < s) ssum[threadIdx.x] += ssum[threadIdx.x + s];
        __syncthreads();
    }
    if (threadIdx.x == 0u && scalars[7] < 0.5) atomicAdd(&scalars[1], ssum[0]);
}

__global__ void ghost_init_pcg_from_res_kernel(
    uint32_t n_ghost,
    const double *__restrict__ rhs,
    const double *__restrict__ ap,
    const double *__restrict__ diag,
    double *__restrict__ r_out,
    double *__restrict__ z_out,
    double *__restrict__ p_out,
    double *__restrict__ scalars)
{
    __shared__ double sr2[256];
    __shared__ double srz[256];
    const uint32_t gi = blockIdx.x * blockDim.x + threadIdx.x;
    double r2 = 0.0, rz = 0.0;
    if (gi < n_ghost) {
        const double ri = rhs[gi] - ap[gi];
        const double zi = ri / diag[gi];
        r_out[gi] = ri;
        z_out[gi] = zi;
        p_out[gi] = zi;
        r2 = ri * ri;
        rz = ri * zi;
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
        atomicAdd(&scalars[1], sr2[0]);
        atomicAdd(&scalars[2], srz[0]);
    }
}

__global__ void ghost_check_conv_kernel(double rtol, double atol, double *__restrict__ scalars) {
    if (threadIdx.x == 0u && blockIdx.x == 0u) {
        const double rhs_norm = sqrt(fmax(scalars[0], 0.0));
        const double res_norm = sqrt(fmax(scalars[1], 0.0));
        const double tol = rtol * rhs_norm + atol;
        if (res_norm <= tol) {
            scalars[7] = 1.0;
        }
    }
}

__global__ void ghost_dot_pap_kernel(
    uint32_t n_ghost,
    const double *__restrict__ p,
    const double *__restrict__ ap,
    double *__restrict__ scalars)
{
    __shared__ double ssum[256];
    const uint32_t gi = blockIdx.x * blockDim.x + threadIdx.x;
    double v = 0.0;
    if (gi < n_ghost && scalars[7] < 0.5) {
        v = p[gi] * ap[gi];
    }
    ssum[threadIdx.x] = v;
    __syncthreads();
    for (uint32_t s = 128u; s > 0u; s >>= 1u) {
        if (threadIdx.x < s) ssum[threadIdx.x] += ssum[threadIdx.x + s];
        __syncthreads();
    }
    if (threadIdx.x == 0u && scalars[7] < 0.5) atomicAdd(&scalars[4], ssum[0]);
}

__global__ void ghost_pcg_step_kernel(
    uint32_t n_ghost,
    const double *__restrict__ p,
    const double *__restrict__ ap,
    const double *__restrict__ diag,
    double *__restrict__ gamma_io,
    double *__restrict__ r_io,
    double *__restrict__ z_out,
    double *__restrict__ scalars)
{
    __shared__ double sr2[256];
    __shared__ double srz[256];
    const uint32_t gi = blockIdx.x * blockDim.x + threadIdx.x;
    double r2 = 0.0, rz_new = 0.0;
    const double conv = scalars[7];
    const double pap = scalars[4];
    const double rz = scalars[2];
    const bool active = (conv < 0.5) && isfinite(pap) && (pap > 1.0e-300);
    const double alpha = active ? (rz / pap) : 0.0;
    if (gi < n_ghost && active) {
        gamma_io[gi] += alpha * p[gi];
        const double ri = r_io[gi] - alpha * ap[gi];
        const double zi = ri / diag[gi];
        r_io[gi] = ri;
        z_out[gi] = zi;
        r2 = ri * ri;
        rz_new = ri * zi;
    }
    sr2[threadIdx.x] = r2;
    srz[threadIdx.x] = rz_new;
    __syncthreads();
    for (uint32_t s = 128u; s > 0u; s >>= 1u) {
        if (threadIdx.x < s) {
            sr2[threadIdx.x] += sr2[threadIdx.x + s];
            srz[threadIdx.x] += srz[threadIdx.x + s];
        }
        __syncthreads();
    }
    if (threadIdx.x == 0u && active) {
        atomicAdd(&scalars[1], sr2[0]);
        atomicAdd(&scalars[3], srz[0]);
    }
}

__global__ void ghost_pcg_update_p_kernel(
    uint32_t n_ghost,
    double rtol,
    double atol,
    const double *__restrict__ z,
    double *__restrict__ p_io,
    const double *__restrict__ scalars)
{
    const uint32_t gi = blockIdx.x * blockDim.x + threadIdx.x;
    const double conv = scalars[7];
    const double pap = scalars[4];
    if (conv >= 0.5 || !isfinite(pap) || pap <= 1.0e-300) {
        return;
    }
    const double rhs_norm = sqrt(fmax(scalars[0], 0.0));
    const double res_norm = sqrt(fmax(scalars[1], 0.0));
    const double tol = rtol * rhs_norm + atol;
    if (res_norm <= tol) {
        return;
    }
    const double rz = scalars[2];
    const double rz_new = scalars[3];
    const double beta = (rz > 1.0e-300) ? (rz_new / rz) : 0.0;
    if (gi < n_ghost) {
        p_io[gi] = z[gi] + beta * p_io[gi];
    }
}

__global__ void ghost_pcg_shift_rz_kernel(
    double rtol,
    double atol,
    double *__restrict__ scalars)
{
    if (threadIdx.x == 0u && blockIdx.x == 0u && scalars[7] < 0.5) {
        const double pap = scalars[4];
        const double rhs_norm = sqrt(fmax(scalars[0], 0.0));
        const double res_norm = sqrt(fmax(scalars[1], 0.0));
        const double tol = rtol * rhs_norm + atol;
        if (!isfinite(pap) || pap <= 1.0e-300 || res_norm <= tol) {
            scalars[7] = 1.0;
        } else {
            scalars[2] = scalars[3];
            scalars[1] = 0.0;
            scalars[3] = 0.0;
            scalars[4] = 0.0;
        }
    }
}

__global__ void ghost_eval_true_res2_kernel(
    uint32_t n_ghost,
    const double *__restrict__ rhs,
    const double *__restrict__ ap,
    double *__restrict__ scalars)
{
    __shared__ double sr2[256];
    const uint32_t gi = blockIdx.x * blockDim.x + threadIdx.x;
    double r2 = 0.0;
    if (gi < n_ghost) {
        const double d = rhs[gi] - ap[gi];
        r2 = d * d;
    }
    sr2[threadIdx.x] = r2;
    __syncthreads();
    for (uint32_t s = 128u; s > 0u; s >>= 1u) {
        if (threadIdx.x < s) sr2[threadIdx.x] += sr2[threadIdx.x + s];
        __syncthreads();
    }
    if (threadIdx.x == 0u) atomicAdd(&scalars[1], sr2[0]);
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

/* ── Kernel 2B: Exact Variational Edge-to-Face Shear & Rotational Force Scatter ── */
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
                info.thermal_mass_damping, info.mass, dt_sub);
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
                info.thermal_mass_damping, info.mass, dt_sub);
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
                info.thermal_mass_damping, info.mass, dt_sub);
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

__global__ void eval_cubic_hermite_m_and_dm_dt_kernel(
    const double *__restrict__ m0,
    const double *__restrict__ h_dm0,
    const double *__restrict__ m1,
    const double *__restrict__ h_dm1,
    double theta,
    double h_step,
    uint64_t n_cells,
    double *__restrict__ m_out,
    double *__restrict__ dm_dt_out)
{
    const uint64_t c = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (c >= n_cells) return;
    const double t = fmin(fmax(theta, 0.0), 1.0);
    const double t2 = t * t, t3 = t2 * t;
    const double h00 = 2.0 * t3 - 3.0 * t2 + 1.0;
    const double h10 = t3 - 2.0 * t2 + t;
    const double h01 = -2.0 * t3 + 3.0 * t2;
    const double h11 = t3 - t2;
    const double dh00 = 6.0 * t2 - 6.0 * t;
    const double dh10 = 3.0 * t2 - 4.0 * t + 1.0;
    const double dh01 = -6.0 * t2 + 6.0 * t;
    const double dh11 = 3.0 * t2 - 2.0 * t;

    const double px = h00 * m0[3u * c + 0u] + h10 * h_dm0[3u * c + 0u] + h01 * m1[3u * c + 0u] + h11 * h_dm1[3u * c + 0u];
    const double py = h00 * m0[3u * c + 1u] + h10 * h_dm0[3u * c + 1u] + h01 * m1[3u * c + 1u] + h11 * h_dm1[3u * c + 1u];
    const double pz = h00 * m0[3u * c + 2u] + h10 * h_dm0[3u * c + 2u] + h01 * m1[3u * c + 2u] + h11 * h_dm1[3u * c + 2u];
    const double dpx = dh00 * m0[3u * c + 0u] + dh10 * h_dm0[3u * c + 0u] + dh01 * m1[3u * c + 0u] + dh11 * h_dm1[3u * c + 0u];
    const double dpy = dh00 * m0[3u * c + 1u] + dh10 * h_dm0[3u * c + 1u] + dh01 * m1[3u * c + 1u] + dh11 * h_dm1[3u * c + 1u];
    const double dpz = dh00 * m0[3u * c + 2u] + dh10 * h_dm0[3u * c + 2u] + dh01 * m1[3u * c + 2u] + dh11 * h_dm1[3u * c + 2u];

    const double r = sqrt(px * px + py * py + pz * pz);
    if (r > 1.0e-30) {
        const double mx = px / r;
        const double my = py / r;
        const double mz = pz / r;
        m_out[3u * c + 0u] = mx;
        m_out[3u * c + 1u] = my;
        m_out[3u * c + 2u] = mz;
        if (dm_dt_out != nullptr) {
            if (h_step > 0.0) {
                const double dot = dpx * mx + dpy * my + dpz * mz;
                const double inv_hr = 1.0 / (h_step * r);
                dm_dt_out[3u * c + 0u] = (dpx - dot * mx) * inv_hr;
                dm_dt_out[3u * c + 1u] = (dpy - dot * my) * inv_hr;
                dm_dt_out[3u * c + 2u] = (dpz - dot * mz) * inv_hr;
            } else {
                dm_dt_out[3u * c + 0u] = 0.0;
                dm_dt_out[3u * c + 1u] = 0.0;
                dm_dt_out[3u * c + 2u] = 0.0;
            }
        }
    } else {
        m_out[3u * c + 0u] = m0[3u * c + 0u];
        m_out[3u * c + 1u] = m0[3u * c + 1u];
        m_out[3u * c + 2u] = m0[3u * c + 2u];
        if (dm_dt_out != nullptr) {
            dm_dt_out[3u * c + 0u] = 0.0;
            dm_dt_out[3u * c + 1u] = 0.0;
            dm_dt_out[3u * c + 2u] = 0.0;
        }
    }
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

__global__ void snapshot_ghost_rate_kernel(const double *history, uint32_t count,
    double last_dt, double *rate)
{
    const uint32_t i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i < count) rate[i] = last_dt > 0.0 ? (history[2u*i] - history[2u*i+1u]) / last_dt : 0.0;
}

/* Helper: launch edge + cell kinematics for arbitrary (ux, uy, uz, ghost_eps) */
void launch_kinematics_pass(
    ElastodynamicsDeviceWorkspace &ws,
    const PaddedGridDims &dims,
    const double *ux,
    const double *uy,
    const double *uz,
    const double *ghost_eps,
    bool homogeneous_dirichlet,
    double *edge_eps_out[3],
    double *edge_omg_out[3],
    double *cell_e_out,
    double *cell_omg_out,
    double *anis_shear_out,
    cudaStream_t stream)
{
    const uint32_t threads = 256u;
    for (int fam = 0; fam < 3; ++fam) {
        if (ws.n_edges[fam] == 0u) continue;
        const uint32_t eb = static_cast<uint32_t>((ws.n_edges[fam] + threads - 1u) / threads);
        compute_edge_kinematics_fp64_kernel<<<eb, threads, 0, stream>>>(
            dims, ws.d_edges[fam], ws.n_edges[fam],
            ux, uy, uz, ghost_eps, homogeneous_dirichlet,
            edge_eps_out[fam], edge_omg_out ? edge_omg_out[fam] : nullptr);
        if (edge_omg_out != nullptr && edge_omg_out[fam] != nullptr) {
            copy_corner_rotations_v_kernel<<<eb, threads, 0, stream>>>(
                ws.d_edges[fam], ws.n_edges[fam], edge_omg_out[fam]);
        }
    }
    const uint32_t cb = static_cast<uint32_t>((ws.n_cells + threads - 1u) / threads);
    compute_cell_strains_and_rotations_fp64_kernel<<<cb, threads, 0, stream>>>(
        dims, ws.d_material_id_mask, ux, uy, uz,
        edge_eps_out[0], edge_eps_out[1], edge_eps_out[2],
        edge_omg_out ? edge_omg_out[0] : nullptr,
        edge_omg_out ? edge_omg_out[1] : nullptr,
        edge_omg_out ? edge_omg_out[2] : nullptr,
        ws.plane_stress_2d, cell_e_out, cell_omg_out, anis_shear_out);
}

} // namespace

bool elasto_compute_cell_omega_lat_fp64(
    Context &ctx,
    const double *vx,
    const double *vy,
    const double *vz,
    const double *ghost_edot,
    double *d_out_omega_lat,
    cudaStream_t stream)
{
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr || d_out_omega_lat == nullptr || ws->n_cells == 0u) return true;
    const PaddedGridDims dims = make_padded_dims(*ws);
    const uint32_t threads = 256u;
    double *e_om_dot[3] = {
        ws->d_edge_omega_dot[0] ? ws->d_edge_omega_dot[0] : ws->d_edge_eps_rate[0],
        ws->d_edge_omega_dot[1] ? ws->d_edge_omega_dot[1] : ws->d_edge_eps_rate[1],
        ws->d_edge_omega_dot[2] ? ws->d_edge_omega_dot[2] : ws->d_edge_eps_rate[2],
    };
    for (int fam = 0; fam < 3; ++fam) {
        if (ws->n_edges[fam] == 0u) continue;
        const uint32_t eb = static_cast<uint32_t>((ws->n_edges[fam] + threads - 1u) / threads);
        compute_edge_kinematics_fp64_kernel<<<eb, threads, 0, stream>>>(
            dims, ws->d_edges[fam], ws->n_edges[fam],
            vx, vy, vz, ghost_edot, true,
            nullptr, e_om_dot[fam]);
        copy_corner_rotations_v_kernel<<<eb, threads, 0, stream>>>(
            ws->d_edges[fam], ws->n_edges[fam], e_om_dot[fam]);
    }
    const uint32_t cb = static_cast<uint32_t>((ws->n_cells + threads - 1u) / threads);
    compute_cell_omega_lat_fp64_kernel<<<cb, threads, 0, stream>>>(
        dims, ws->d_material_id_mask,
        e_om_dot[0], e_om_dot[1], e_om_dot[2],
        ws->plane_stress_2d, d_out_omega_lat);
    const cudaError_t err = cudaGetLastError();
    if (err != cudaSuccess) { set_cuda_error(ctx, "elasto_compute_cell_omega_lat_fp64", err); return false; }
    return true;
}

bool elasto_compute_cell_sigma_edh_fp64(
    Context &ctx,
    const double *d_m_mech,
    const double *d_dm_dt,
    const double *d_omega_lat,
    double *d_out_sigma_edh,
    cudaStream_t stream)
{
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr || d_out_sigma_edh == nullptr || ws->n_cells == 0u) return true;
    const uint32_t threads = 256u;
    const uint32_t cb = static_cast<uint32_t>((ws->n_cells + threads - 1u) / threads);
    compute_cell_sigma_edh_fp64_kernel<<<cb, threads, 0, stream>>>(
        ws->n_cells, ws->d_material_id_mask, ws->d_materials,
        d_m_mech, d_dm_dt, ws->magnetic_quadrature(),
        d_omega_lat, make_single_grid_alpha_view(ctx, *ws), d_out_sigma_edh);
    const cudaError_t err = cudaGetLastError();
    if (err != cudaSuccess) { set_cuda_error(ctx, "elasto_compute_cell_sigma_edh_fp64", err); return false; }
    return true;
}

bool elasto_add_barnett_torque_fp64(
    Context &ctx,
    const DeviceVectorField &m_field,
    DeviceVectorField &rhs_out,
    cudaStream_t stream)
{
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr || !ws->has_any_barnett ||
        ctx.disable_precession ||
        ws->mode == FULLMAG_FDM_MECH_MODE_QUASISTATIC ||
        ws->mode == FULLMAG_FDM_MECH_MODE_PRESCRIBED_STRAIN ||
        ctx.cell_count == 0u || ws->d_cell_omega_lat == nullptr ||
        m_field.x == nullptr || rhs_out.x == nullptr) {
        return true;
    }
    if (!elasto_compute_cell_omega_lat_fp64(
            ctx, ws->v.x, ws->v.y, ws->v.z, nullptr, ws->d_cell_omega_lat, stream)) {
        return false;
    }
    const uint32_t threads = 256u;
    const uint32_t blocks = static_cast<uint32_t>((ctx.cell_count + threads - 1u) / threads);
    const double *alpha_f = (ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE)
        ? static_cast<const double *>(ctx.alpha_field)
        : nullptr;
    add_barnett_torque_single_grid_fp64_kernel<<<blocks, threads, 0, stream>>>(
        static_cast<const double *>(m_field.x),
        static_cast<const double *>(m_field.y),
        static_cast<const double *>(m_field.z),
        ctx.active_mask, ctx.has_active_mask ? 1 : 0,
        ctx.frozen_mask, ctx.has_frozen_mask ? 1 : 0,
        alpha_f, ctx.alpha,
        ctx.nx, ctx.ny, ctx.nz,
        ws->mag_subgrid_offset[0], ws->mag_subgrid_offset[1], ws->mag_subgrid_offset[2],
        ws->nx, ws->ny, ws->nz,
        ws->d_material_id_mask, ws->d_materials,
        ws->d_cell_omega_lat,
        static_cast<double *>(rhs_out.x),
        static_cast<double *>(rhs_out.y),
        static_cast<double *>(rhs_out.z));
    const cudaError_t err = cudaGetLastError();
    if (err != cudaSuccess) { set_cuda_error(ctx, "elasto_add_barnett_torque_fp64", err); return false; }
    return true;
}

bool elasto_add_barnett_torque_multilayer_layer_fp64(
    Context &ctx,
    size_t layer_idx,
    const DeviceVectorField &m_field,
    DeviceVectorField &rhs_out,
    bool recompute_omega_lat,
    cudaStream_t stream)
{
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr || !ws->has_any_barnett ||
        ctx.disable_precession ||
        ctx.precision != FULLMAG_FDM_PRECISION_DOUBLE ||
        ws->mode == FULLMAG_FDM_MECH_MODE_QUASISTATIC ||
        ws->mode == FULLMAG_FDM_MECH_MODE_PRESCRIBED_STRAIN ||
        !ws->pull_map.active ||
        layer_idx >= ctx.multilayer_layers.size() ||
        layer_idx >= ws->pull_map.layer_offsets.size() ||
        ws->d_cell_omega_lat == nullptr ||
        ws->d_barnett_sample_mech_cell == nullptr ||
        m_field.x == nullptr || rhs_out.x == nullptr) {
        return true;
    }
    if (recompute_omega_lat) {
        if (!elasto_compute_cell_omega_lat_fp64(
                ctx, ws->v.x, ws->v.y, ws->v.z, nullptr, ws->d_cell_omega_lat, stream)) {
            return false;
        }
    }
    const DeviceMultilayerLayer &layer = ctx.multilayer_layers[layer_idx];
    const uint64_t lc = layer.cell_count;
    if (lc == 0u || ws->pull_map.layer_offsets[layer_idx] == nullptr ||
        ws->pull_map.layer_entries[layer_idx] == nullptr) {
        return true;
    }
    const uint32_t threads = 256u;
    const uint32_t blocks = static_cast<uint32_t>((lc + threads - 1u) / threads);
    add_barnett_torque_multilayer_layer_fp64_kernel<<<blocks, threads, 0, stream>>>(
        static_cast<const double *>(m_field.x),
        static_cast<const double *>(m_field.y),
        static_cast<const double *>(m_field.z),
        layer.active_mask,
        layer.material.damping,
        lc,
        ws->pull_map.layer_offsets[layer_idx],
        ws->pull_map.layer_entries[layer_idx],
        ws->d_barnett_sample_mech_cell,
        ws->d_material_id_mask,
        ws->d_materials,
        ws->d_cell_omega_lat,
        static_cast<double *>(rhs_out.x),
        static_cast<double *>(rhs_out.y),
        static_cast<double *>(rhs_out.z));
    const cudaError_t err = cudaGetLastError();
    if (err != cudaSuccess) { set_cuda_error(ctx, "elasto_add_barnett_torque_multilayer_layer_fp64", err); return false; }
    return true;
}

bool elasto_add_barnett_torque_multilayer_fp64(
    Context &ctx,
    DeviceVectorField DeviceMultilayerLayer::*stage,
    cudaStream_t stream)
{
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr || !ws->has_any_barnett ||
        ctx.disable_precession ||
        ctx.precision != FULLMAG_FDM_PRECISION_DOUBLE ||
        ws->mode == FULLMAG_FDM_MECH_MODE_QUASISTATIC ||
        ws->mode == FULLMAG_FDM_MECH_MODE_PRESCRIBED_STRAIN ||
        !ws->pull_map.active ||
        ws->d_cell_omega_lat == nullptr ||
        ws->d_barnett_sample_mech_cell == nullptr) {
        return true;
    }
    if (!elasto_compute_cell_omega_lat_fp64(
            ctx, ws->v.x, ws->v.y, ws->v.z, nullptr, ws->d_cell_omega_lat, stream)) {
        return false;
    }
    for (size_t li = 0; li < ctx.multilayer_layers.size(); ++li) {
        DeviceMultilayerLayer &layer = ctx.multilayer_layers[li];
        DeviceVectorField &out = layer.*stage;
        if (!elasto_add_barnett_torque_multilayer_layer_fp64(ctx, li, layer.m, out, false, stream)) {
            return false;
        }
    }
    return true;
}

bool elasto_snapshot_strain_rates(Context &ctx, cudaStream_t stream) {
    auto &ws = *ctx.elasto_ws;
    if (!ws.has_any_kv) return true;
    if (ws.n_ghost) {
        snapshot_ghost_rate_kernel<<<(ws.n_ghost + 255) / 256, 256, 0, stream>>>(
            ws.d_bdy_eps_hist_buf, ws.n_ghost, ws.bdf2_valid_steps ? ws.bdf2_last_dt : 0.0,
            ws.d_ghost_edot_buf);
    }
    double *rates[] = {ws.d_edge_eps_rate[0], ws.d_edge_eps_rate[1], ws.d_edge_eps_rate[2]};
    launch_kinematics_pass(ws, make_padded_dims(ws), ws.v.x, ws.v.y, ws.v.z, ws.d_ghost_edot_buf,
                           true, rates, nullptr, ws.d_cell_edot_voigt, nullptr, nullptr, stream);
    const auto err = cudaGetLastError();
    if (err != cudaSuccess) { set_cuda_error(ctx, "snapshot_strain_rates", err); return false; }
    return true;
}

/* ============================================================================
 * Unified Boundary Ghost Closure (Exact Uncoupled + Coupled Variant A -> B PCG)
 * NEVER mutates bdf2_hist_buf — history commit happens strictly AFTER stress!
 * ============================================================================ */
bool elasto_solve_boundary_ghost_closure_ex(
    Context &ctx,
    const double *ux,
    const double *uy,
    const double *uz,
    const double *vx,
    const double *vy,
    const double *vz,
    const double *d_m_mech,
    double dt_step,
    bool use_visc_bdf,
    bool viscous_only,
    bool linear_homogeneous_only,
    double linear_viscous_ratio,
    bool homogeneous_dirichlet,
    bool include_static_loads,
    bool has_dyn_traction,
    bool has_cell_drive,
    double *ghost_eps_out,
    cudaStream_t stream,
    ElasticStiffnessModeId stiff_mode,
    const double *d_cell_sigma_edh,
    const double *d_cell_p_shift,
    const double *d_extra_cell_stress)
{
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr || ws->n_ghost == 0u || ghost_eps_out == nullptr) return true;

    const PaddedGridDims dims = make_padded_dims(*ws);
    const uint32_t threads = 256u;
    const uint32_t gb = (ws->n_ghost + threads - 1u) / threads;
    const uint32_t cb = static_cast<uint32_t>((ws->n_cells + threads - 1u) / threads);

    const bool use_linear_visc = !viscous_only && ws->has_any_kv && linear_viscous_ratio > 0.0;
    const bool use_bdf_visc = !viscous_only && !use_linear_visc && use_visc_bdf && ws->has_any_kv && dt_step > 0.0;
    const bool bdf_use_2 = use_bdf_visc && can_use_bdf2_now(*ws, dt_step);
    const double bdf_alpha_over_dt = use_bdf_visc ? ((bdf_use_2 ? 1.5 : 1.0) / dt_step) : 0.0;
    const bool use_any_visc = viscous_only || use_linear_visc || use_bdf_visc;

    bool has_any_aniso_kv = false;
    for (size_t i = 1; i < ws->h_materials.size(); ++i) {
        if (ws->h_materials[i].has_aniso_kv) { has_any_aniso_kv = true; break; }
    }
    const bool has_linear_barnett_drag =
        !viscous_only && linear_homogeneous_only && linear_viscous_ratio > 0.0 &&
        ws->has_any_barnett && d_m_mech != nullptr;
    const bool has_rot_on_ghost = !viscous_only && (ws->include_rotation || ws->has_any_shape_rotation) && d_m_mech != nullptr;
    const bool has_edh_on_ghost = !viscous_only && !linear_homogeneous_only && d_cell_sigma_edh != nullptr;
    const bool has_aniso_on_ghost = (!viscous_only && ws->has_any_aniso_coupling) ||
                                    (use_any_visc && has_any_aniso_kv) ||
                                    (ws->plane_stress_2d && ws->has_any_aniso_coupling);

    const double *cell_drv_ptr = (has_cell_drive && !viscous_only && !linear_homogeneous_only)
                                 ? ws->d_cell_drive_stress : nullptr;

    /* Fast path: exact closed-form uncoupled ghost closure (0 iterations, 0 host syncs) */
    if (!has_aniso_on_ghost && !has_rot_on_ghost && !has_linear_barnett_drag) {
        solve_boundary_ghost_uncoupled_fp64_kernel<<<gb, threads, 0, stream>>>(
            dims, ws->d_ghost_edges, ws->n_ghost,
            ws->d_edges[0], ws->d_edges[1], ws->d_edges[2],
            ws->d_material_id_mask, ws->d_materials,
            vx, vy, vz,
            d_m_mech, ws->magnetic_quadrature(), ws->d_static_cell_stress_voigt, cell_drv_ptr,
            has_edh_on_ghost ? d_cell_sigma_edh : nullptr,
            ws->d_bdy_dyn_traction, ws->plane_stress_2d,
            has_dyn_traction, include_static_loads,
            use_bdf_visc, viscous_only, linear_homogeneous_only,
            dt_step, bdf_use_2, ws->d_bdy_eps_hist_buf, ghost_eps_out,
            viscous_only ? nullptr : d_extra_cell_stress,
            use_linear_visc ? linear_viscous_ratio : 0.0);
        const cudaError_t err = cudaGetLastError();
        if (err != cudaSuccess) { set_cuda_error(ctx, "solve_boundary_ghost_uncoupled", err); return false; }
        return true;
    }

    /* General coupled surface ghost system:
     *   G(gamma) = K_gg * gamma - r_g = 0
     * Variant A: 8 damped Jacobi sweeps on K_gg -> true a-posteriori residual check ->
     * Variant B: automatic exact SPD Jacobi-PCG fallback on K_gg! */
    auto eval_grad = [&](const double *gamma_in,
                         const double *u_x_in, const double *u_y_in, const double *u_z_in,
                         bool include_rhs,
                         double *grad_out) {
        const bool hom_dir = homogeneous_dirichlet || !include_rhs;
        double *e_eps_arr[3] = {ws->d_edge_eps[0], ws->d_edge_eps[1], ws->d_edge_eps[2]};
        double *e_omg_arr[3] = {ws->d_edge_omega[0], ws->d_edge_omega[1], ws->d_edge_omega[2]};
        const bool need_omega_ghost = has_rot_on_ghost || has_linear_barnett_drag;
        launch_kinematics_pass(
            *ws, dims, u_x_in, u_y_in, u_z_in, gamma_in, hom_dir,
            e_eps_arr, need_omega_ghost ? e_omg_arr : nullptr,
            ws->d_cell_eps_voigt, need_omega_ghost ? ws->d_cell_omega : nullptr,
            nullptr, stream);

        double *edot_edge_ptrs[3] = {nullptr, nullptr, nullptr};
        const double *cell_edot_ptr = nullptr;
        if (viscous_only) {
            edot_edge_ptrs[0] = ws->d_edge_eps[0];
            edot_edge_ptrs[1] = ws->d_edge_eps[1];
            edot_edge_ptrs[2] = ws->d_edge_eps[2];
            cell_edot_ptr = ws->d_cell_eps_voigt;
        } else if (use_bdf_visc) {
            compute_ghost_edot_bdf_kernel<<<gb, threads, 0, stream>>>(
                gamma_in, ws->d_bdy_eps_hist_buf, ws->n_ghost,
                dt_step, bdf_use_2, include_rhs, ws->d_ghost_edot_buf);
            double *ed_arr[3] = {ws->d_edge_eps_rate[0], ws->d_edge_eps_rate[1], ws->d_edge_eps_rate[2]};
            const double *vx_eff = (include_rhs && vx != nullptr) ? vx : ws->u_zero_scratch.x;
            const double *vy_eff = (include_rhs && vy != nullptr) ? vy : ws->u_zero_scratch.y;
            const double *vz_eff = (include_rhs && vz != nullptr) ? vz : ws->u_zero_scratch.z;
            launch_kinematics_pass(
                *ws, dims, vx_eff, vy_eff, vz_eff, ws->d_ghost_edot_buf, true,
                ed_arr, nullptr, ws->d_cell_edot_voigt, nullptr, nullptr, stream);
            edot_edge_ptrs[0] = ws->d_edge_eps_rate[0];
            edot_edge_ptrs[1] = ws->d_edge_eps_rate[1];
            edot_edge_ptrs[2] = ws->d_edge_eps_rate[2];
            cell_edot_ptr = ws->d_cell_edot_voigt;
        }

        const bool lin_hom = !include_rhs || linear_homogeneous_only || viscous_only;
        const bool inc_stat = include_static_loads && include_rhs && !viscous_only && !linear_homogeneous_only;
        const double *drv_eff = (include_rhs && !viscous_only && !linear_homogeneous_only) ? cell_drv_ptr : nullptr;
        const double *edh_eff = (include_rhs && has_edh_on_ghost) ? d_cell_sigma_edh : nullptr;
        const double *psh_eff = (include_rhs && !viscous_only && !linear_homogeneous_only) ? d_cell_p_shift : nullptr;
        const double *extra_eff = (include_rhs && !viscous_only) ? d_extra_cell_stress : nullptr;
        const bool eval_rot_out = has_rot_on_ghost || has_linear_barnett_drag || (edh_eff != nullptr);
        const double lin_visc_for_cell = (use_linear_visc || has_linear_barnett_drag) ? linear_viscous_ratio : 0.0;
        compute_cell_stresses_fp64_kernel<<<cb, threads, 0, stream>>>(
            ws->n_cells, ws->d_material_id_mask, ws->d_materials, ws->d_theta_cell,
            ws->d_cell_eps_voigt, cell_edot_ptr, need_omega_ghost ? ws->d_cell_omega : nullptr,
            d_m_mech, ws->magnetic_quadrature(), ws->d_static_cell_stress_voigt, drv_eff,
            ws->plane_stress_2d, use_any_visc, viscous_only,
            lin_hom, lin_visc_for_cell,
            inc_stat, static_cast<uint8_t>(stiff_mode), edh_eff, psh_eff,
            nullptr, ws->d_cell_anis_shear, eval_rot_out ? ws->d_cell_mel_rot : nullptr,
            make_single_grid_alpha_view(ctx, *ws), extra_eff);

        eval_ghost_gradient_from_cells_fp64_kernel<<<gb, threads, 0, stream>>>(
            dims, ws->d_ghost_edges, ws->n_ghost,
            ws->d_edges[0], ws->d_edges[1], ws->d_edges[2],
            ws->d_edge_eps[0], ws->d_edge_eps[1], ws->d_edge_eps[2],
            edot_edge_ptrs[0], edot_edge_ptrs[1], edot_edge_ptrs[2],
            ws->d_cell_anis_shear, eval_rot_out ? ws->d_cell_mel_rot : nullptr,
            vx, vy, vz, ws->d_bdy_dyn_traction,
            has_dyn_traction, include_rhs, include_static_loads,
            use_any_visc, viscous_only, linear_homogeneous_only,
            use_linear_visc ? linear_viscous_ratio : 0.0,
            grad_out);
    };

    /* 1. Compute exact RHS r_g = -G(0), diag(K_gg), and initial guess gamma = r_g / diag */
    cudaMemsetAsync(ghost_eps_out, 0, ws->n_ghost * sizeof(double), stream);
    cudaMemsetAsync(ws->d_ghost_scalars, 0, 8u * sizeof(double), stream);
    eval_grad(ghost_eps_out, ux, uy, uz, true, ws->d_ghost_rhs);

    const double visc_w = use_linear_visc ? linear_viscous_ratio : bdf_alpha_over_dt;
    ghost_init_diag_and_guess_kernel<<<gb, threads, 0, stream>>>(
        ws->d_ghost_edges, ws->n_ghost,
        ws->d_edges[0], ws->d_edges[1], ws->d_edges[2],
        viscous_only, visc_w,
        ws->d_ghost_rhs, ws->d_ghost_diag, ghost_eps_out, ws->d_ghost_scalars);

    constexpr double kGhostRtol = 1.0e-14;
    constexpr double kGhostAtol = 0.0;
    constexpr double kJacobiOmega = 0.85;

    /* 2. Variant A: 12 damped Jacobi sweeps on K_gg with true residual check (matching Task 7) */
    for (int it = 0; it < 12; ++it) {
        eval_grad(ghost_eps_out, ws->u_zero_scratch.x, ws->u_zero_scratch.y, ws->u_zero_scratch.z,
                  false, ws->d_ghost_ap);
        cudaMemsetAsync(&ws->d_ghost_scalars[1], 0, sizeof(double), stream);
        ghost_jacobi_sweep_kernel<<<gb, threads, 0, stream>>>(
            ws->n_ghost, kJacobiOmega,
            ws->d_ghost_rhs, ws->d_ghost_ap, ws->d_ghost_diag,
            ghost_eps_out, ws->d_ghost_scalars);
        ghost_check_conv_kernel<<<1, 1, 0, stream>>>(kGhostRtol, kGhostAtol, ws->d_ghost_scalars);
    }

    /* True a-posteriori residual check after Variant A (also initializes PCG r0, z0, p0!) */
    eval_grad(ghost_eps_out, ws->u_zero_scratch.x, ws->u_zero_scratch.y, ws->u_zero_scratch.z,
              false, ws->d_ghost_ap);
    cudaMemsetAsync(&ws->d_ghost_scalars[1], 0, 7u * sizeof(double), stream);
    ghost_init_pcg_from_res_kernel<<<gb, threads, 0, stream>>>(
        ws->n_ghost, ws->d_ghost_rhs, ws->d_ghost_ap, ws->d_ghost_diag,
        ws->d_ghost_r, ws->d_ghost_z, ws->d_ghost_p, ws->d_ghost_scalars);
    ghost_check_conv_kernel<<<1, 1, 0, stream>>>(kGhostRtol, kGhostAtol, ws->d_ghost_scalars);

    bool need_variant_b = true;
    if (!ctx.adaptive_graph_capture_active) {
        double h_conv = 0.0;
        const cudaError_t cerr = fullmag_fdm_receipt_cuda_memcpy_async(
            ctx, &h_conv, &ws->d_ghost_scalars[7], sizeof(double), cudaMemcpyDeviceToHost, stream);
        if (cerr != cudaSuccess) { set_cuda_error(ctx, "ghost_var_a.d2h", cerr); return false; }
        if (stream != nullptr) cudaStreamSynchronize(stream); else cudaDeviceSynchronize();
        fullmag_fdm_record_control_scalar_d2h(ctx, sizeof(double));
        fullmag_fdm_record_control_scalar_host_sync(ctx);
        need_variant_b = (h_conv < 0.5);
    }

    /* 3. Variant B: Automatic exact SPD Jacobi-PCG fallback on K_gg! */
    if (need_variant_b) {
        const uint32_t max_b = ctx.adaptive_graph_capture_active
            ? 48u
            : std::min<uint32_t>(std::max<uint32_t>(ws->n_ghost + 32u, 64u), 512u);
        for (uint32_t it = 0; it < max_b; ++it) {
            eval_grad(ws->d_ghost_p, ws->u_zero_scratch.x, ws->u_zero_scratch.y, ws->u_zero_scratch.z,
                      false, ws->d_ghost_ap);
            cudaMemsetAsync(&ws->d_ghost_scalars[1], 0, sizeof(double), stream);
            cudaMemsetAsync(&ws->d_ghost_scalars[3], 0, 2u * sizeof(double), stream);
            ghost_dot_pap_kernel<<<gb, threads, 0, stream>>>(
                ws->n_ghost, ws->d_ghost_p, ws->d_ghost_ap, ws->d_ghost_scalars);
            ghost_pcg_step_kernel<<<gb, threads, 0, stream>>>(
                ws->n_ghost, ws->d_ghost_p, ws->d_ghost_ap, ws->d_ghost_diag,
                ghost_eps_out, ws->d_ghost_r, ws->d_ghost_z, ws->d_ghost_scalars);
            ghost_pcg_update_p_kernel<<<gb, threads, 0, stream>>>(
                ws->n_ghost, kGhostRtol, kGhostAtol, ws->d_ghost_z, ws->d_ghost_p, ws->d_ghost_scalars);
            ghost_pcg_shift_rz_kernel<<<1, 1, 0, stream>>>(
                kGhostRtol, kGhostAtol, ws->d_ghost_scalars);

            if (!ctx.adaptive_graph_capture_active && ((it + 1u) % 8u == 0u || it + 1u == max_b)) {
                double h_conv = 0.0;
                const cudaError_t cerr = fullmag_fdm_receipt_cuda_memcpy_async(
                    ctx, &h_conv, &ws->d_ghost_scalars[7], sizeof(double), cudaMemcpyDeviceToHost, stream);
                if (cerr != cudaSuccess) { set_cuda_error(ctx, "ghost_var_b.d2h", cerr); return false; }
                if (stream != nullptr) cudaStreamSynchronize(stream); else cudaDeviceSynchronize();
                fullmag_fdm_record_control_scalar_d2h(ctx, sizeof(double));
                fullmag_fdm_record_control_scalar_host_sync(ctx);
                if (h_conv >= 0.5) break;
            }
        }

        /* Final true a-posteriori residual check (fail closed if Variant B violated bound!) */
        if (!ctx.adaptive_graph_capture_active) {
            eval_grad(ghost_eps_out, ws->u_zero_scratch.x, ws->u_zero_scratch.y, ws->u_zero_scratch.z,
                      false, ws->d_ghost_ap);
            cudaMemsetAsync(&ws->d_ghost_scalars[1], 0, sizeof(double), stream);
            ghost_eval_true_res2_kernel<<<gb, threads, 0, stream>>>(
                ws->n_ghost, ws->d_ghost_rhs, ws->d_ghost_ap, ws->d_ghost_scalars);
            double h_norms[2] = {0.0, 0.0};
            const cudaError_t cerr = fullmag_fdm_receipt_cuda_memcpy_async(
                ctx, h_norms, ws->d_ghost_scalars, 2u * sizeof(double), cudaMemcpyDeviceToHost, stream);
            if (cerr != cudaSuccess) { set_cuda_error(ctx, "ghost_var_b.res_d2h", cerr); return false; }
            if (stream != nullptr) cudaStreamSynchronize(stream); else cudaDeviceSynchronize();
            fullmag_fdm_record_control_scalar_d2h(ctx, 2u * sizeof(double));
            fullmag_fdm_record_control_scalar_host_sync(ctx);
            const double rhs_norm = std::sqrt(std::max(h_norms[0], 0.0));
            const double res_norm = std::sqrt(std::max(h_norms[1], 0.0));
            const double rel_res = (rhs_norm > 0.0) ? (res_norm / rhs_norm) : res_norm;
            const double tol = kGhostRtol * rhs_norm + kGhostAtol;
            if (res_norm > 10.0 * tol && rel_res > 1.0e-10) {
                ctx.last_error = "boundary_ghost_closure_failed_a_posteriori_bound: GPU Variant B rel_res=" +
                                 std::to_string(rel_res);
                return false;
            }
        }
    }

    const cudaError_t err = cudaGetLastError();
    if (err != cudaSuccess) { set_cuda_error(ctx, "elasto_solve_boundary_ghost_closure_ex", err); return false; }
    return true;
}

bool elasto_commit_bdf2_ghost_history_fp64(
    Context &ctx,
    double dt_step,
    cudaStream_t stream)
{
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr || !ws->has_any_kv || dt_step <= 0.0) return true;
    if (ws->n_ghost > 0u) {
        const uint32_t threads = 256u;
        const uint32_t gb = (ws->n_ghost + threads - 1u) / threads;
        commit_bdf2_ghost_history_kernel<<<gb, threads, 0, stream>>>(
            ws->d_bdy_ghost_gamma_buf, ws->n_ghost, ws->d_bdy_eps_hist_buf);
    }
    ws->bdf2_valid_steps += 1u;
    ws->bdf2_last_dt = dt_step;
    const cudaError_t err = cudaGetLastError();
    if (err != cudaSuccess) { set_cuda_error(ctx, "elasto_commit_bdf2_ghost_history", err); return false; }
    return true;
}

bool elasto_solve_boundary_ghost_shear_fp64(
    Context &ctx,
    const double *d_m_mech,
    double time_s,
    double dt_step,
    bool update_bdf2_hist,
    cudaStream_t stream,
    ElasticStiffnessModeId stiff_mode,
    const double *d_cell_sigma_edh,
    const double *d_cell_p_shift,
    const double *d_extra_cell_stress)
{
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr || ws->n_ghost == 0u) return true;

    if (ws->drives.has_any) {
        if (!elasto_eval_drives_at_time(ctx, time_s, stream)) return false;
        if (ws->drives.has_ghost_tractions) {
            if (!elasto_apply_drive_ghost_tractions(ctx, ws->d_bdy_dyn_traction, stream)) return false;
        }
        if (ws->drives.has_cell_stresses) {
            if (!elasto_apply_drive_cell_stresses_voigt(ctx, ws->d_cell_drive_stress, stream)) return false;
        }
    }
    const bool ok = elasto_solve_boundary_ghost_closure_ex(
        ctx, ws->u.x, ws->u.y, ws->u.z, ws->v.x, ws->v.y, ws->v.z,
        d_m_mech, dt_step, ws->has_any_kv && dt_step > 0.0,
        false, false, 0.0, false, true,
        ws->drives.has_ghost_tractions, ws->drives.has_cell_stresses,
        ws->d_bdy_ghost_gamma_buf, stream, stiff_mode, d_cell_sigma_edh, d_cell_p_shift,
        d_extra_cell_stress);
    if (!ok) return false;
    if (update_bdf2_hist && ws->has_any_kv && dt_step > 0.0) {
        if (!elasto_commit_bdf2_ghost_history_fp64(ctx, dt_step, stream)) return false;
    }
    return true;
}

/* ============================================================================
 * Total Force Evaluation (Exact Task 7 Pass Order:
 *   1. Drives -> 2. Ghost Closure (PRE-UPDATE BDF2!) -> 3. Raw Edge Kinematics ->
 *   4. PML Edge Stretch -> 5. Cell Strains -> 6. PML Normal Strain Stretch ->
 *   7. Velocity/BDF2 Kinematics (PRE-UPDATE!) -> 8. Commit BDF2 History ->
 *   9. Cell & Edge Stresses (from stretched strains!) -> 10. Forces + PML Div)
 * ============================================================================ */
bool elasto_evaluate_forces_fp64(
    Context &ctx,
    const double *d_m_mech,
    double time_s,
    double dt_step,
    bool update_bdf2_hist,
    bool advance_pml,
    cudaStream_t stream,
    ElasticStiffnessModeId stiff_mode,
    const double *d_cell_p_shift,
    const double *d_dm_dt_override,
    bool freeze_zero_phi)
{
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr) return true;

    const PaddedGridDims dims = make_padded_dims(*ws);
    const uint32_t threads = 256u;
    const uint32_t cb = static_cast<uint32_t>((ws->n_cells + threads - 1u) / threads);
    const uint32_t gb = (ws->n_ghost > 0u) ? ((ws->n_ghost + threads - 1u) / threads) : 1u;

    /* 1. Evaluate dynamic drives (cell eigenstresses + ghost tractions) */
    if (ws->drives.has_any) {
        if (!elasto_eval_drives_at_time(ctx, time_s, stream)) return false;
        if (ws->drives.has_ghost_tractions) {
            if (!elasto_apply_drive_ghost_tractions(ctx, ws->d_bdy_dyn_traction, stream)) return false;
        }
        if (ws->drives.has_cell_stresses) {
            if (!elasto_apply_drive_cell_stresses_voigt(ctx, ws->d_cell_drive_stress, stream)) return false;
        }
    }

    /* 1b. Evaluate reciprocal Einstein-de Haas antisymmetric stress sigma_EdH in dynamics */
    const double *sigma_edh_ptr = nullptr;
    if (ws->has_any_barnett &&
        ws->mode != FULLMAG_FDM_MECH_MODE_QUASISTATIC &&
        ws->mode != FULLMAG_FDM_MECH_MODE_PRESCRIBED_STRAIN &&
        d_m_mech != nullptr &&
        ws->d_cell_omega_lat != nullptr && ws->d_cell_sigma_edh != nullptr) {
        const double *dm_dt_ptr = (d_dm_dt_override != nullptr)
            ? d_dm_dt_override
            : (ws->has_dm_dt ? ws->d_cell_dm_dt : nullptr);
        if (!elasto_compute_cell_omega_lat_fp64(
                ctx, ws->v.x, ws->v.y, ws->v.z, nullptr, ws->d_cell_omega_lat, stream) ||
            !elasto_compute_cell_sigma_edh_fp64(
                ctx, d_m_mech, dm_dt_ptr, ws->d_cell_omega_lat, ws->d_cell_sigma_edh, stream)) {
            return false;
        }
        sigma_edh_ptr = ws->d_cell_sigma_edh;
    }

    /* 2. Solve boundary ghost closure WITHOUT mutating bdf2_hist_buf yet! */
    const bool use_bdf_visc = ws->has_any_kv && dt_step > 0.0;
    const bool use_bdf2 = use_bdf_visc && can_use_bdf2_now(*ws, dt_step);
    if (!elasto_solve_boundary_ghost_closure_ex(
            ctx, ws->u.x, ws->u.y, ws->u.z, ws->v.x, ws->v.y, ws->v.z,
            d_m_mech, dt_step, use_bdf_visc,
            false, false, 0.0, false, true,
            ws->drives.has_ghost_tractions, ws->drives.has_cell_stresses,
            ws->d_bdy_ghost_gamma_buf, stream, stiff_mode, sigma_edh_ptr, d_cell_p_shift)) {
        return false;
    }

    /* 3-6. Kinematics + PML + Coupled Piezoelectric Gauss Solve (with deferred PML commit if ghost-piezo iterates) */
    const bool piezo_ghost_coupled =
        ws->piezo.active && ws->n_ghost > 0u && ws->piezo.has_any_shear_coupling;
    const bool defer_pml = ws->pml.enabled && advance_pml && piezo_ghost_coupled;

    auto run_kinematics_and_pml = [&](bool commit_pml) -> bool {
        for (int fam = 0; fam < 3; ++fam) {
            if (ws->n_edges[fam] == 0u) continue;
            const uint32_t eb = static_cast<uint32_t>((ws->n_edges[fam] + threads - 1u) / threads);
            compute_edge_kinematics_fp64_kernel<<<eb, threads, 0, stream>>>(
                dims, ws->d_edges[fam], ws->n_edges[fam],
                ws->u.x, ws->u.y, ws->u.z, ws->d_bdy_ghost_gamma_buf, false,
                ws->d_edge_eps[fam], ws->d_edge_omega[fam]);
            copy_corner_rotations_v_kernel<<<eb, threads, 0, stream>>>(
                ws->d_edges[fam], ws->n_edges[fam], ws->d_edge_omega[fam]);
        }
        if (ws->pml.enabled) {
            if (!elasto_apply_pml_edge_stretch(ctx, dt_step, commit_pml, stream)) return false;
        }
        compute_cell_strains_and_rotations_fp64_kernel<<<cb, threads, 0, stream>>>(
            dims, ws->d_material_id_mask, ws->u.x, ws->u.y, ws->u.z,
            ws->d_edge_eps[0], ws->d_edge_eps[1], ws->d_edge_eps[2],
            ws->d_edge_omega[0], ws->d_edge_omega[1], ws->d_edge_omega[2],
            ws->plane_stress_2d, ws->d_cell_eps_voigt, ws->d_cell_omega, ws->d_cell_vector_scratch);
        if (ws->pml.enabled) {
            if (!elasto_apply_pml_strain_stretch(ctx, ws->d_cell_eps_voigt, dt_step, commit_pml, stream)) {
                return false;
            }
        }
        return true;
    };

    if (!run_kinematics_and_pml(defer_pml ? false : advance_pml)) return false;

    const double *piezo_stress_ptr = nullptr;
    if (ws->piezo.active) {
        auto eval_piezo_now = [&]() -> bool {
            if (freeze_zero_phi) {
                return elasto_piezo_eval_given_phi_fp64(
                    ctx, ws->d_cell_eps_voigt, nullptr, 1.0, time_s, false,
                    ws->piezo.d_cell_sigma_piezo, nullptr, 1.0, stream);
            }
            return elasto_piezo_solve_for_strain_fp64(
                ctx, ws->d_cell_eps_voigt, time_s, false, stream);
        };
        if (!eval_piezo_now()) return false;
        if (piezo_ghost_coupled) {
            const int max_it = ctx.adaptive_graph_capture_active ? 10 : 64;
            for (int it = 0; it < max_it; ++it) {
                const cudaError_t ce = cudaMemcpyAsync(
                    ws->piezo.d_ghost_prev, ws->d_bdy_ghost_gamma_buf,
                    static_cast<size_t>(ws->n_ghost) * sizeof(double),
                    cudaMemcpyDeviceToDevice, stream);
                if (ce != cudaSuccess) { set_cuda_error(ctx, "eval_forces.piezo_ghost_prev", ce); return false; }
                if (!elasto_solve_boundary_ghost_closure_ex(
                        ctx, ws->u.x, ws->u.y, ws->u.z, ws->v.x, ws->v.y, ws->v.z,
                        d_m_mech, dt_step, use_bdf_visc,
                        false, false, 0.0, false, true,
                        ws->drives.has_ghost_tractions, ws->drives.has_cell_stresses,
                        ws->d_bdy_ghost_gamma_buf, stream, stiff_mode, sigma_edh_ptr, d_cell_p_shift,
                        ws->piezo.d_cell_sigma_piezo)) {
                    return false;
                }
                if (!run_kinematics_and_pml(false)) return false;
                if (!eval_piezo_now()) return false;
                if (!ctx.adaptive_graph_capture_active) {
                    double max_diff = 0.0, max_g = 0.0;
                    if (!elasto_piezo_check_ghost_diff_fp64(
                            ctx, ws->d_bdy_ghost_gamma_buf, ws->piezo.d_ghost_prev,
                            ws->n_ghost, max_diff, max_g, stream)) {
                        return false;
                    }
                    if (max_diff <= 1.0e-14 * (max_g + 1.0e-15)) break;
                }
            }
            if (defer_pml) {
                if (!run_kinematics_and_pml(true)) return false;
                if (!eval_piezo_now()) return false;
            }
        }
        piezo_stress_ptr = ws->piezo.d_cell_sigma_piezo;
    }

    /* 7. Velocity kinematics for Kelvin-Voigt (reading PRE-UPDATE bdf2_hist_buf!) */
    if (ws->has_any_kv) {
        if (ws->n_ghost > 0u) {
            compute_ghost_edot_bdf_kernel<<<gb, threads, 0, stream>>>(
                ws->d_bdy_ghost_gamma_buf, ws->d_bdy_eps_hist_buf, ws->n_ghost,
                dt_step, use_bdf2, true, ws->d_ghost_edot_buf);
        }
        double *ed_arr[3] = {ws->d_edge_eps_rate[0], ws->d_edge_eps_rate[1], ws->d_edge_eps_rate[2]};
        launch_kinematics_pass(
            *ws, dims, ws->v.x, ws->v.y, ws->v.z, ws->d_ghost_edot_buf, true,
            ed_arr, nullptr, ws->d_cell_edot_voigt, nullptr, nullptr, stream);
    }

    /* 8. Commit BDF2 ghost history strictly AFTER reading pre-update history! */
    if (update_bdf2_hist && ws->has_any_kv && dt_step > 0.0) {
        if (!elasto_commit_bdf2_ghost_history_fp64(ctx, dt_step, stream)) return false;
    }

    /* 9. Cell & edge stresses from PML-stretched strains and pre-update strain rates! */
    compute_cell_stresses_fp64_kernel<<<cb, threads, 0, stream>>>(
        ws->n_cells, ws->d_material_id_mask, ws->d_materials, ws->d_theta_cell,
        ws->d_cell_eps_voigt, ws->has_any_kv ? ws->d_cell_edot_voigt : nullptr,
        ws->d_cell_omega, d_m_mech, ws->magnetic_quadrature(), ws->d_static_cell_stress_voigt,
        ws->drives.has_cell_stresses ? ws->d_cell_drive_stress : nullptr,
        ws->plane_stress_2d, ws->has_any_kv, false, false, 0.0, true,
        static_cast<uint8_t>(stiff_mode), sigma_edh_ptr, d_cell_p_shift,
        ws->d_cell_sigma_norm, ws->d_cell_anis_shear, ws->d_cell_mel_rot,
        SingleGridAlphaView{}, piezo_stress_ptr);

    for (int fam = 0; fam < 3; ++fam) {
        if (ws->n_edges[fam] == 0u) continue;
        const uint32_t eb = static_cast<uint32_t>((ws->n_edges[fam] + threads - 1u) / threads);
        compute_edge_stresses_from_cells_fp64_kernel<<<eb, threads, 0, stream>>>(
            ws->d_edges[fam], ws->n_edges[fam],
            ws->d_edge_eps[fam], ws->has_any_kv ? ws->d_edge_eps_rate[fam] : nullptr,
            ws->d_cell_anis_shear, ws->d_cell_mel_rot,
            ws->has_any_kv, false, 0.0,
            ws->d_edge_sigma_sym[fam], ws->d_edge_sigma_rot[fam]);
    }

    /* 10. Exact variational nodal force assembly + PML stress divergence + drive face forces */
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

/* ============================================================================
 * Pure Viscous Force Operator (-C_KV * v) for IMEX-z HEVI (ALL 6 Voigt
 * components including delta_eta_anis[3][4]/[4][3], PlaneStress2D ps2d_eta_in_eff,
 * and coupled Variant A -> B pure-viscous ghost closure using scratch buffers!)
 * ============================================================================ */
bool elasto_eval_pure_viscous_forces_fp64(
    Context &ctx,
    const double *vx,
    const double *vy,
    const double *vz,
    double *d_fx_out,
    double *d_fy_out,
    double *d_fz_out,
    cudaStream_t stream)
{
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr) return true;

    const PaddedGridDims dims = make_padded_dims(*ws);
    const uint32_t threads = 256u;
    const uint32_t cb = static_cast<uint32_t>((ws->n_cells + threads - 1u) / threads);

    /* 1. Pure-viscous homogeneous ghost closure into d_bdy_ghost_gamma_scratch (never clobbers pred!) */
    if (ws->n_ghost > 0u) {
        if (!elasto_solve_boundary_ghost_closure_ex(
                ctx, vx, vy, vz, nullptr, nullptr, nullptr,
                nullptr, 0.0, false,
                /*viscous_only=*/true, /*linear_homogeneous_only=*/true, 0.0,
                /*homogeneous_dirichlet=*/true, /*include_static_loads=*/false,
                false, false, ws->d_bdy_ghost_gamma_scratch, stream)) {
            return false;
        }
    }

    /* 2. Edge & cell velocity kinematics (all 6 Voigt components!) */
    double *ed_arr[3] = {ws->d_edge_eps_rate[0], ws->d_edge_eps_rate[1], ws->d_edge_eps_rate[2]};
    launch_kinematics_pass(
        *ws, dims, vx, vy, vz, ws->d_bdy_ghost_gamma_scratch, true,
        ed_arr, nullptr, ws->d_cell_edot_voigt, nullptr, nullptr, stream);

    /* 3. Pure-viscous cell & edge stresses (with PlaneStress2D ps2d_eta_in_eff & full 6x6 delta_eta_anis!) */
    compute_cell_stresses_fp64_kernel<<<cb, threads, 0, stream>>>(
        ws->n_cells, ws->d_material_id_mask, ws->d_materials, ws->d_theta_cell,
        nullptr, ws->d_cell_edot_voigt, nullptr,
        nullptr, ws->magnetic_quadrature(), nullptr, nullptr,
        ws->plane_stress_2d, true, /*viscous_only=*/true,
        /*linear_homogeneous_only=*/true, 0.0, false,
        static_cast<uint8_t>(kStiffFull), nullptr, nullptr,
        ws->d_cell_sigma_norm, ws->d_cell_anis_shear, nullptr);

    for (int fam = 0; fam < 3; ++fam) {
        if (ws->n_edges[fam] == 0u) continue;
        const uint32_t eb = static_cast<uint32_t>((ws->n_edges[fam] + threads - 1u) / threads);
        compute_edge_stresses_from_cells_fp64_kernel<<<eb, threads, 0, stream>>>(
            ws->d_edges[fam], ws->n_edges[fam],
            ws->d_edge_eps_rate[fam], ws->d_edge_eps_rate[fam],
            ws->d_cell_anis_shear, nullptr,
            true, /*viscous_only=*/true, 0.0,
            ws->d_edge_sigma_sym[fam], ws->d_edge_sigma_rot[fam]);
    }

    /* 4. Variational nodal force assembly into d_fx_out / d_fy_out / d_fz_out */
    const uint32_t max_x = std::max(ws->fx_nx, ws->nx);
    const uint32_t max_y = std::max(ws->fy_ny, ws->ny);
    const uint32_t max_z = std::max(ws->fz_nz, ws->nz);
    const dim3 blk(16u, 16u, 1u);
    const dim3 grd((max_x + blk.x - 1u) / blk.x, (max_y + blk.y - 1u) / blk.y, max_z);
    verlet_normal_force_init_fp64_kernel<<<grd, blk, 0, stream>>>(
        dims, ws->d_faces_x, ws->d_faces_y, ws->d_faces_z,
        ws->d_cell_sigma_norm, ws->plane_stress_2d, false,
        d_fx_out, d_fy_out, d_fz_out);
    for (int fam = 0; fam < 3; ++fam) {
        if (ws->n_edges[fam] == 0u) continue;
        const uint32_t eb = static_cast<uint32_t>((ws->n_edges[fam] + threads - 1u) / threads);
        verlet_edge_shear_force_scatter_fp64_kernel<<<eb, threads, 0, stream>>>(
            dims, ws->d_edges[fam], ws->n_edges[fam],
            ws->d_edge_sigma_sym[fam], ws->d_edge_sigma_rot[fam],
            nullptr, false, false,
            ws->d_faces_x, ws->d_faces_y, ws->d_faces_z,
            d_fx_out, d_fy_out, d_fz_out);
    }

    const cudaError_t err = cudaGetLastError();
    if (err != cudaSuccess) { set_cuda_error(ctx, "elasto_eval_pure_viscous_forces_fp64", err); return false; }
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
    if (ws->v22.has_v22) {
        return elasto_v22_verlet_substep_gpu(ctx, d_m_start, d_m_end, t_start, dt_sub, stream);
    }

    const uint32_t step_id = ws->subcycle_step_id++;
    const double *dm_start = (ws->has_any_barnett && ws->has_dm_dt) ? ws->d_cell_dm_dt : nullptr;
    const double *dm_end = (ws->has_any_barnett && ws->has_dm_dt_end)
        ? ws->d_cell_dm_dt_end
        : dm_start;
    if (!ws->forces_valid || ws->has_any_barnett) {
        if (!elasto_evaluate_forces_fp64(
                ctx, d_m_start, t_start, dt_sub, false, false, stream,
                kStiffFull, nullptr, dm_start)) {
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

    verlet_half_kick1_drift_3p5d_fp64_kernel<<<grd35, blk35, smem_bytes, stream>>>(
        dims, ws->d_faces_x, ws->d_faces_y, ws->d_faces_z,
        ws->u.x, ws->u.y, ws->u.z,
        ws->v.x, ws->v.y, ws->v.z,
        ws->d_fx, ws->d_fy, ws->d_fz,
        ws->u_next.x, ws->u_next.y, ws->u_next.z,
        ws->v_next.x, ws->v_next.y, ws->v_next.z,
        dt_sub, ws->plane_stress_2d,
        ws->thermal_bath_active, ws->temperature_k, ws->thermal_seed, step_id);

    std::swap(ws->u, ws->u_next);
    std::swap(ws->v, ws->v_next);

    if (!elasto_evaluate_forces_fp64(
            ctx, d_m_end, t_start + dt_sub, dt_sub, true, true, stream,
            kStiffFull, nullptr, dm_end)) {
        return false;
    }

    const uint32_t max_z = std::max(ws->fz_nz, ws->nz);
    const dim3 blk2(16u, 16u, 1u);
    const dim3 grd2((max_x + blk2.x - 1u) / blk2.x, (max_y + blk2.y - 1u) / blk2.y, max_z);
    verlet_half_kick2_fp64_kernel<<<grd2, blk2, 0, stream>>>(
        dims, ws->d_faces_x, ws->d_faces_y, ws->d_faces_z,
        ws->d_fx, ws->d_fy, ws->d_fz,
        ws->v.x, ws->v.y, ws->v.z,
        dt_sub, ws->plane_stress_2d,
        ws->thermal_bath_active, ws->temperature_k, ws->thermal_seed, step_id);

    if (ws->has_any_barnett) {
        ws->forces_valid = false;
    }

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
    if (ws == nullptr || !ws->magnetic_sample_count) return true;
    const uint32_t threads = 256u;
    const uint32_t blocks = static_cast<uint32_t>((ws->magnetic_sample_count + threads - 1u) / threads);
    eval_cubic_hermite_m_kernel<<<blocks, threads, 0, stream>>>(
        d_m0, d_h_dm0, d_m1, d_h_dm1, theta, ws->magnetic_sample_count, d_m_out);
    const cudaError_t err = cudaGetLastError();
    if (err != cudaSuccess) { set_cuda_error(ctx, "eval_cubic_hermite_m", err); return false; }
    return true;
}

bool elasto_eval_cubic_hermite_m_and_dm_dt(
    Context &ctx,
    const double *d_m0,
    const double *d_h_dm0,
    const double *d_m1,
    const double *d_h_dm1,
    double theta,
    double h_step,
    double *d_m_out,
    double *d_dm_dt_out,
    cudaStream_t stream)
{
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr || !ws->magnetic_sample_count) return true;
    const uint32_t threads = 256u;
    const uint32_t blocks = static_cast<uint32_t>((ws->magnetic_sample_count + threads - 1u) / threads);
    eval_cubic_hermite_m_and_dm_dt_kernel<<<blocks, threads, 0, stream>>>(
        d_m0, d_h_dm0, d_m1, d_h_dm1, theta, h_step, ws->magnetic_sample_count, d_m_out, d_dm_dt_out);
    const cudaError_t err = cudaGetLastError();
    if (err != cudaSuccess) { set_cuda_error(ctx, "eval_cubic_hermite_m_and_dm_dt", err); return false; }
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
    const uint32_t blocks = static_cast<uint32_t>((ws->magnetic_sample_count + threads - 1u) / threads);

    if (ws->has_any_barnett && ws->d_cell_dm_dt != nullptr) {
        if (!ws->has_dm_dt && ws->magnetic_sample_count > 0u && d_m_start != nullptr && d_m_end != nullptr) {
            finite_diff_dm_dt_kernel<<<blocks, threads, 0, stream>>>(
                d_m_start, d_m_end, 1.0 / dt_stage, ws->magnetic_sample_count, ws->d_cell_dm_dt);
            ws->has_dm_dt = true;
        }
        ws->has_dm_dt_end = false;
    }

    for (uint32_t s = 0; s < n_sub; ++s) {
        const double f0 = static_cast<double>(s) / static_cast<double>(n_sub);
        const double f1 = static_cast<double>(s + 1u) / static_cast<double>(n_sub);
        const double t0 = t_start + f0 * dt_stage;
        const double *ms = d_m_start;
        const double *me = d_m_end;
        if (ws->magnetic_sample_count && d_m_start != nullptr && d_m_end != nullptr) {
            lerp_m_mech_kernel<<<blocks, threads, 0, stream>>>(d_m_start, d_m_end, f0, ws->magnetic_sample_count, ws->d_subcycle_m_a);
            lerp_m_mech_kernel<<<blocks, threads, 0, stream>>>(d_m_start, d_m_end, f1, ws->magnetic_sample_count, ws->d_subcycle_m_b);
            ms = ws->d_subcycle_m_a;
            me = ws->d_subcycle_m_b;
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
            if (ws->has_any_barnett && ws->d_cell_dm_dt != nullptr && ws->d_cell_dm_dt_end != nullptr) {
                if (!elasto_eval_cubic_hermite_m_and_dm_dt(
                        ctx, d_m0, d_h_dm0, d_m1, d_h_dm1, ta, h_step,
                        ws->d_subcycle_m_a, ws->d_cell_dm_dt, stream) ||
                    !elasto_eval_cubic_hermite_m_and_dm_dt(
                        ctx, d_m0, d_h_dm0, d_m1, d_h_dm1, tb, h_step,
                        ws->d_subcycle_m_b, ws->d_cell_dm_dt_end, stream)) {
                    return false;
                }
                ws->has_dm_dt = true;
                ws->has_dm_dt_end = true;
            } else {
                if (!elasto_eval_cubic_hermite_m(ctx, d_m0, d_h_dm0, d_m1, d_h_dm1, ta, ws->d_subcycle_m_a, stream) ||
                    !elasto_eval_cubic_hermite_m(ctx, d_m0, d_h_dm0, d_m1, d_h_dm1, tb, ws->d_subcycle_m_b, stream)) {
                    return false;
                }
            }
            const double t0 = t_start + ta * h_step;
            bool ok = false;
            if (ws->scheme == FULLMAG_FDM_MECH_SCHEME_IMEX_Z) {
                ok = elasto_imex_z_substep_fp64(ctx, ws->d_subcycle_m_a, ws->d_subcycle_m_b, t0, dt_sub, stream);
            } else if (ws->scheme == FULLMAG_FDM_MECH_SCHEME_IMPLICIT_HHT) {
                ok = elasto_hht_substep_fp64(ctx, ws->d_subcycle_m_a, ws->d_subcycle_m_b, t0, dt_sub, stream);
            } else if (ws->precision == FULLMAG_FDM_PRECISION_SINGLE) {
                ok = elasto_verlet_substep_fp32(ctx, ws->d_subcycle_m_a, ws->d_subcycle_m_b, t0, dt_sub, stream);
            } else {
                ok = elasto_verlet_substep_fp64(ctx, ws->d_subcycle_m_a, ws->d_subcycle_m_b, t0, dt_sub, stream);
            }
            if (!ok) return false;
        }
    }

    if (ws->has_any_barnett && ws->has_dm_dt_end &&
        ws->d_cell_dm_dt != nullptr && ws->d_cell_dm_dt_end != nullptr && ws->magnetic_sample_count > 0u) {
        const cudaError_t cerr = fullmag_fdm_receipt_cuda_memcpy_async(
            ctx, ws->d_cell_dm_dt, ws->d_cell_dm_dt_end,
            3u * ws->magnetic_sample_count * sizeof(double), cudaMemcpyDeviceToDevice, stream);
        if (cerr != cudaSuccess) { set_cuda_error(ctx, "hermite.dm_dt_end_to_cur", cerr); return false; }
        ws->has_dm_dt = true;
        ws->has_dm_dt_end = false;
    }

    if (ws->precision == FULLMAG_FDM_PRECISION_SINGLE) {
        if (!elasto_sync_fp64_from_fp32(ctx, stream)) return false;
    }

    cudaMemsetAsync(&ws->d_energy_reduce[5], 0, sizeof(double), stream);
    const double eff_atol_u = (atol_u > 0.0)
        ? atol_u
        : ((ws->precision == FULLMAG_FDM_PRECISION_SINGLE) ? 1.0e-15 : 1.0e-18);
    const double eff_rtol_u = (rtol_u > 0.0)
        ? rtol_u
        : ((ws->precision == FULLMAG_FDM_PRECISION_SINGLE) ? 1.0e-5 : 1.0e-12);
    const uint32_t threads = 256u;
    auto launch_eta = [&](const double *r, const double *p, const double *c, uint64_t cnt) {
        if (cnt == 0u) return;
        const uint32_t b = static_cast<uint32_t>((cnt + threads - 1u) / threads);
        reduce_hermite_eta_u_kernel<<<b, threads, 0, stream>>>(
            r, p, c, cnt, eff_atol_u, eff_rtol_u, &ws->d_energy_reduce[5]);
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

/* ── Shared Matrix-Free Stiffness/Viscous Matvec & Quasistatic RHS Helpers ── */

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

/* Matrix-free exact SPD stiffness (+ optional ratio * Kelvin-Voigt) matvec:
 *   y_dof = (K_h + linear_viscous_ratio * C_KV)_elim * x_dof
 * Uses dedicated u_matvec_scratch & d_bdy_ghost_gamma_scratch -> NEVER clobbers
 * ws->u, ws->u_next, or ws->d_bdy_ghost_gamma_pred! Strictly K_h(0) == 0 and
 * strictly symmetric including delta_c_anis, delta_eta_anis, PlaneStress2D, and K_rot(m)! */
bool elasto_apply_stiffness_matvec_ex(
    Context &ctx,
    const double *d_x_dof,
    double *d_y_dof,
    double linear_viscous_ratio,
    cudaStream_t stream,
    bool with_rotation,
    ElasticStiffnessModeId stiff_mode,
    const double *d_extra_cell_stress,
    bool skip_internal_piezo)
{
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr || ws->n_dof == 0u) return true;
    const PaddedGridDims dims = make_padded_dims(*ws);
    const uint32_t threads = 256u;
    const uint32_t tb = (ws->n_dof + threads - 1u) / threads;
    const uint32_t cb = static_cast<uint32_t>((ws->n_cells + threads - 1u) / threads);
    const bool use_visc = ws->has_any_kv && linear_viscous_ratio > 0.0;
    const bool use_barnett_drag = ws->has_any_barnett && linear_viscous_ratio > 0.0 &&
                                  ws->d_cell_m_mech != nullptr;
    const bool use_rotation = with_rotation && (ws->include_rotation || ws->has_any_shape_rotation);
    const double *m_rot_ptr = (use_rotation || use_barnett_drag) ? ws->d_cell_m_mech : nullptr;

    /* 1. Scatter x_dof into dedicated u_matvec_scratch (homogeneous Dirichlet = 0) */
    cudaMemsetAsync(ws->u_matvec_scratch.x, 0, ws->padded_fx_count * sizeof(double), stream);
    cudaMemsetAsync(ws->u_matvec_scratch.y, 0, ws->padded_fy_count * sizeof(double), stream);
    cudaMemsetAsync(ws->u_matvec_scratch.z, 0, ws->padded_fz_count * sizeof(double), stream);
    scatter_dof_to_padded_u_kernel<<<tb, threads, 0, stream>>>(
        dims, ws->d_dof_axis, ws->d_dof_face_idx, d_x_dof, ws->n_dof,
        ws->u_matvec_scratch.x, ws->u_matvec_scratch.y, ws->u_matvec_scratch.z);

    /* 2. Strictly linear homogeneous ghost closure (includes K_rot(m), K_shape(m), KV, Barnett & extra stress!) */
    if (ws->n_ghost > 0u) {
        if (!elasto_solve_boundary_ghost_closure_ex(
                ctx, ws->u_matvec_scratch.x, ws->u_matvec_scratch.y, ws->u_matvec_scratch.z,
                nullptr, nullptr, nullptr, m_rot_ptr, 0.0, false,
                false, /*linear_homogeneous_only=*/true,
                (use_visc || use_barnett_drag) ? linear_viscous_ratio : 0.0,
                /*homogeneous_dirichlet=*/true, /*include_static_loads=*/false,
                false, false, ws->d_bdy_ghost_gamma_scratch, stream, stiff_mode, nullptr, nullptr,
                d_extra_cell_stress)) {
            return false;
        }
    }

    /* 3. Edge + cell kinematics (homogeneous Dirichlet = 0) */
    double *e_eps_arr[3] = {ws->d_edge_eps[0], ws->d_edge_eps[1], ws->d_edge_eps[2]};
    double *e_omg_arr[3] = {ws->d_edge_omega[0], ws->d_edge_omega[1], ws->d_edge_omega[2]};
    launch_kinematics_pass(
        *ws, dims, ws->u_matvec_scratch.x, ws->u_matvec_scratch.y, ws->u_matvec_scratch.z,
        ws->d_bdy_ghost_gamma_scratch, true,
        e_eps_arr, (use_rotation || use_barnett_drag) ? e_omg_arr : nullptr,
        ws->d_cell_eps_voigt, (use_rotation || use_barnett_drag) ? ws->d_cell_omega : nullptr,
        nullptr, stream);

    /* 3b. Homogeneous linear piezoelectric Schur action when internal piezo is active */
    const double *extra_stress_ptr = d_extra_cell_stress;
    if (ws->piezo.active && !skip_internal_piezo) {
        if (!elasto_piezo_solve_for_strain_fp64(ctx, ws->d_cell_eps_voigt, 0.0, true, stream)) {
            return false;
        }
        if (ws->n_ghost > 0u && ws->piezo.has_any_shear_coupling) {
            const int max_it = ctx.adaptive_graph_capture_active ? 10 : 64;
            for (int it = 0; it < max_it; ++it) {
                const cudaError_t ce = cudaMemcpyAsync(
                    ws->piezo.d_ghost_prev, ws->d_bdy_ghost_gamma_scratch,
                    static_cast<size_t>(ws->n_ghost) * sizeof(double),
                    cudaMemcpyDeviceToDevice, stream);
                if (ce != cudaSuccess) { set_cuda_error(ctx, "matvec.piezo_ghost_prev", ce); return false; }
                if (!elasto_solve_boundary_ghost_closure_ex(
                        ctx, ws->u_matvec_scratch.x, ws->u_matvec_scratch.y, ws->u_matvec_scratch.z,
                        nullptr, nullptr, nullptr, m_rot_ptr, 0.0, false,
                        false, true,
                        (use_visc || use_barnett_drag) ? linear_viscous_ratio : 0.0,
                        true, false, false, false,
                        ws->d_bdy_ghost_gamma_scratch, stream, stiff_mode, nullptr, nullptr,
                        ws->piezo.d_cell_sigma_piezo)) {
                    return false;
                }
                launch_kinematics_pass(
                    *ws, dims, ws->u_matvec_scratch.x, ws->u_matvec_scratch.y, ws->u_matvec_scratch.z,
                    ws->d_bdy_ghost_gamma_scratch, true,
                    e_eps_arr, (use_rotation || use_barnett_drag) ? e_omg_arr : nullptr,
                    ws->d_cell_eps_voigt, (use_rotation || use_barnett_drag) ? ws->d_cell_omega : nullptr,
                    nullptr, stream);
                if (!elasto_piezo_solve_for_strain_fp64(ctx, ws->d_cell_eps_voigt, 0.0, true, stream)) {
                    return false;
                }
                if (!ctx.adaptive_graph_capture_active) {
                    double max_diff = 0.0, max_g = 0.0;
                    if (!elasto_piezo_check_ghost_diff_fp64(
                            ctx, ws->d_bdy_ghost_gamma_scratch, ws->piezo.d_ghost_prev,
                            ws->n_ghost, max_diff, max_g, stream)) {
                        return false;
                    }
                    if (max_diff <= 1.0e-14 * (max_g + 1.0e-15)) break;
                }
            }
        }
        extra_stress_ptr = ws->piezo.d_cell_sigma_piezo;
    }

    /* 4. Linear homogeneous cell & edge stresses (linear Barnett drag computed directly from cell_omega!) */
    const bool emit_rot = use_rotation || use_barnett_drag;
    compute_cell_stresses_fp64_kernel<<<cb, threads, 0, stream>>>(
        ws->n_cells, ws->d_material_id_mask, ws->d_materials, ws->d_theta_cell,
        ws->d_cell_eps_voigt, nullptr, emit_rot ? ws->d_cell_omega : nullptr,
        m_rot_ptr, ws->magnetic_quadrature(), nullptr, nullptr,
        ws->plane_stress_2d, use_visc, false,
        /*linear_homogeneous_only=*/true, (use_visc || use_barnett_drag) ? linear_viscous_ratio : 0.0,
        false, static_cast<uint8_t>(stiff_mode), nullptr, nullptr,
        ws->d_cell_sigma_norm, ws->d_cell_anis_shear, emit_rot ? ws->d_cell_mel_rot : nullptr,
        make_single_grid_alpha_view(ctx, *ws), extra_stress_ptr);

    for (int fam = 0; fam < 3; ++fam) {
        if (ws->n_edges[fam] == 0u) continue;
        const uint32_t eb = static_cast<uint32_t>((ws->n_edges[fam] + threads - 1u) / threads);
        compute_edge_stresses_from_cells_fp64_kernel<<<eb, threads, 0, stream>>>(
            ws->d_edges[fam], ws->n_edges[fam],
            ws->d_edge_eps[fam], nullptr,
            ws->d_cell_anis_shear, emit_rot ? ws->d_cell_mel_rot : nullptr,
            use_visc, false, use_visc ? linear_viscous_ratio : 0.0,
            ws->d_edge_sigma_sym[fam], ws->d_edge_sigma_rot[fam]);
    }

    /* 5. Variational nodal forces -> y_dof = -F_dof = +(K_h + ratio * C_KV) * x_dof */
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
    if (err != cudaSuccess) { set_cuda_error(ctx, "elasto_apply_stiffness_matvec_ex", err); return false; }
    return true;
}

bool elasto_apply_stiffness_matvec(
    Context &ctx, const double *d_x_dof, double *d_y_dof, cudaStream_t stream)
{
    return elasto_apply_stiffness_matvec_ex(ctx, d_x_dof, d_y_dof, 0.0, stream);
}

/* Assemble exact quasistatic RHS: b_dof = F(u_dof=0, u_dir=g_D, v=0, m, t) so K_h * u_dof = b_dof! */
bool elasto_assemble_quasistatic_rhs(
    Context &ctx, const double *d_m_mech, double time_s, double *d_rhs_dof, cudaStream_t stream,
    ElasticStiffnessModeId stiff_mode, bool freeze_zero_phi)
{
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr || ws->n_dof == 0u) return true;
    /* Use u_matvec_scratch swapped cleanly into ws->u (leaving u_next untouched!) */
    std::swap(ws->u, ws->u_matvec_scratch);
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
    const bool saved_pml = ws->pml.enabled;
    ws->has_any_kv = false;
    ws->pml.enabled = false;
    const bool ok = elasto_evaluate_forces_fp64(
        ctx, d_m_mech, time_s, 0.0, false, false, stream, stiff_mode, nullptr, nullptr, freeze_zero_phi);
    ws->has_any_kv = saved_kv;
    ws->pml.enabled = saved_pml;
    std::swap(ws->u, ws->u_matvec_scratch);
    if (!ok) return false;

    const uint32_t tb = (ws->n_dof + 255u) / 256u;
    gather_force_to_dof_kernel<<<tb, 256u, 0, stream>>>(
        ws->d_dof_axis, ws->d_dof_face_idx, ws->d_fx, ws->d_fy, ws->d_fz, +1.0, ws->n_dof, d_rhs_dof);
    const cudaError_t err = cudaGetLastError();
    if (err != cudaSuccess) { set_cuda_error(ctx, "elasto_assemble_quasistatic_rhs", err); return false; }
    return elasto_rbm_update_curvature(ctx, stream) && elasto_rbm_check_load(ctx, d_rhs_dof, stream);
}

} // namespace elastodynamics
} // namespace fdm
} // namespace fullmag
