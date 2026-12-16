#pragma once
/*
 * dmi_bond_moriya.cuh — Conservative arithmetic-averaged Bond-Moriya
 * interfacial DMI operator for FDM GPU FP64 kernels (single-grid & multilayer).
 *
 * Energy functional:
 *   E_iDMI = (1/2) sum_{i in Omega} sum_{j in N_act(i)} m_i . (D_{i->j} x m_j)
 * where
 *   d_ij    = 0.5 * (d_i + d_j),   d_i = D_i * n_hat_i  [J/m^2]
 *   D_{i->j} = f_{i->j} * A_b * (e_{i->j} x d_ij)       [J]
 *
 * Exact skew-symmetry D_{j->i} = -D_{i->j} guarantees:
 *   r_i = dE/dm_i / V_0 = sum_{j in N_act(i)} (f_{i->j} / dx_b) * (e_{i->j} x d_ij) x m_j  [J/m^3]
 *   H_i = -r_i / (mu0 * Ms_i * phi_i)                                                       [A/m]
 *   u_i = 0.5 * (m_i . r_i)                                                                 [J/m^3]
 *   E   = sum_i V_0 * u_i = -(1/2) sum_i mu0 * Ms_i * (phi_i * V_0) * (m_i . H_i)           [J]
 *
 * For uniform d_i = (0, 0, D) and f_{i->j} = phi_i = 1, this reduces
 * algebraically to the canonical central-difference + Rohart-Thiaville free
 * boundary condition on both interior and boundary cells.
 */

#include <cstdint>

namespace fullmag {
namespace fdm {

struct CurvilinearDmiDeviceParams {
    int enabled;
    double uniform_dx;
    double uniform_dy;
    double uniform_dz;
    const double *dmi_vec_x;
    const double *dmi_vec_y;
    const double *dmi_vec_z;
    const double *volume_fraction;
    const double *face_link_xp;
    const double *face_link_xm;
    const double *face_link_yp;
    const double *face_link_ym;
    const double *face_link_zp;
    const double *face_link_zm;
};

inline CurvilinearDmiDeviceParams make_disabled_curvilinear_dmi_params() {
    CurvilinearDmiDeviceParams p{};
    p.enabled = 0;
    return p;
}

template <typename ContextT>
inline CurvilinearDmiDeviceParams make_single_grid_curvilinear_dmi_params(const ContextT &ctx) {
    CurvilinearDmiDeviceParams p{};
    const bool has_cut_cell =
        (ctx.boundary_tier > 0 && ctx.volume_fraction != nullptr &&
         ctx.face_link_xp != nullptr && ctx.face_link_xm != nullptr &&
         ctx.face_link_yp != nullptr && ctx.face_link_ym != nullptr &&
         ctx.face_link_zp != nullptr && ctx.face_link_zm != nullptr);
    const bool use_bond =
        ctx.has_interfacial_dmi && (ctx.has_curvilinear_dmi || has_cut_cell);
    p.enabled = use_bond ? 1 : 0;
    p.uniform_dx = ctx.D_interfacial * ctx.dmi_interface_normal[0];
    p.uniform_dy = ctx.D_interfacial * ctx.dmi_interface_normal[1];
    p.uniform_dz = ctx.D_interfacial * ctx.dmi_interface_normal[2];
    p.dmi_vec_x = ctx.dmi_vec_x;
    p.dmi_vec_y = ctx.dmi_vec_y;
    p.dmi_vec_z = ctx.dmi_vec_z;
    if (has_cut_cell) {
        p.volume_fraction = ctx.volume_fraction;
        p.face_link_xp = ctx.face_link_xp;
        p.face_link_xm = ctx.face_link_xm;
        p.face_link_yp = ctx.face_link_yp;
        p.face_link_ym = ctx.face_link_ym;
        p.face_link_zp = ctx.face_link_zp;
        p.face_link_zm = ctx.face_link_zm;
    }
    return p;
}

template <typename ContextT, typename LayerT>
inline CurvilinearDmiDeviceParams make_layer_curvilinear_dmi_params(
    const ContextT &ctx,
    const LayerT &layer)
{
    CurvilinearDmiDeviceParams p{};
    const bool use_bond = ctx.has_interfacial_dmi && layer.has_curvilinear_dmi;
    p.enabled = use_bond ? 1 : 0;
    p.uniform_dx = ctx.D_interfacial * layer.dmi_interface_normal[0];
    p.uniform_dy = ctx.D_interfacial * layer.dmi_interface_normal[1];
    p.uniform_dz = ctx.D_interfacial * layer.dmi_interface_normal[2];
    p.dmi_vec_x = layer.dmi_vec_x;
    p.dmi_vec_y = layer.dmi_vec_y;
    p.dmi_vec_z = layer.dmi_vec_z;
    return p;
}

#ifdef __CUDACC__
__device__ __forceinline__ void bond_moriya_load_d_vec(
    const CurvilinearDmiDeviceParams &p,
    uint64_t idx,
    double &dx,
    double &dy,
    double &dz)
{
    if (p.dmi_vec_x != nullptr) {
        dx = p.dmi_vec_x[idx];
        dy = p.dmi_vec_y[idx];
        dz = p.dmi_vec_z[idx];
    } else {
        dx = p.uniform_dx;
        dy = p.uniform_dy;
        dz = p.uniform_dz;
    }
}

template <typename Scalar>
__device__ __forceinline__ void bond_moriya_accum_neighbor(
    const CurvilinearDmiDeviceParams &p,
    uint64_t idx,
    uint64_t nb,
    int axis,
    double sign,
    double face_link,
    double inv_step,
    double di_x,
    double di_y,
    double di_z,
    const Scalar *mx,
    const Scalar *my,
    const Scalar *mz,
    const uint8_t *active_mask,
    int has_active_mask,
    const uint32_t *region_mask,
    uint32_t target_region,
    double &rx,
    double &ry,
    double &rz)
{
    if (nb == idx || face_link <= 0.0) return;
    if (has_active_mask && active_mask[nb] == 0) return;
    if (region_mask != nullptr && region_mask[nb] != target_region) return;
    if (p.volume_fraction != nullptr && p.volume_fraction[nb] <= 0.0) return;

    double dj_x, dj_y, dj_z;
    bond_moriya_load_d_vec(p, nb, dj_x, dj_y, dj_z);
    const double dij_x = 0.5 * (di_x + dj_x);
    const double dij_y = 0.5 * (di_y + dj_y);
    const double dij_z = 0.5 * (di_z + dj_z);
    const double w = face_link * inv_step;

    double dvx = 0.0, dvy = 0.0, dvz = 0.0;
    if (axis == 0) {
        dvy = -sign * w * dij_z;
        dvz =  sign * w * dij_y;
    } else if (axis == 1) {
        dvx =  sign * w * dij_z;
        dvz = -sign * w * dij_x;
    } else {
        dvx = -sign * w * dij_y;
        dvy =  sign * w * dij_x;
    }

    const double mjx = static_cast<double>(mx[nb]);
    const double mjy = static_cast<double>(my[nb]);
    const double mjz = static_cast<double>(mz[nb]);
    rx += dvy * mjz - dvz * mjy;
    ry += dvz * mjx - dvx * mjz;
    rz += dvx * mjy - dvy * mjx;
}

template <typename Scalar>
__device__ __forceinline__ void bond_moriya_dmi_residual_fp64(
    const CurvilinearDmiDeviceParams &p,
    uint64_t idx,
    uint32_t ix,
    uint32_t iy,
    uint32_t iz,
    uint32_t nx,
    uint32_t ny,
    uint32_t nz,
    int periodic_x,
    int periodic_y,
    int periodic_z,
    double inv_dx,
    double inv_dy,
    double inv_dz,
    const Scalar *mx,
    const Scalar *my,
    const Scalar *mz,
    const uint8_t *active_mask,
    int has_active_mask,
    const uint32_t *region_mask,
    uint32_t target_region,
    double &rx,
    double &ry,
    double &rz,
    double &phi_i)
{
    rx = 0.0;
    ry = 0.0;
    rz = 0.0;
    phi_i = (p.volume_fraction != nullptr) ? p.volume_fraction[idx] : 1.0;
    if (phi_i <= 0.0) return;
    if (has_active_mask && active_mask[idx] == 0) return;

    const uint64_t plane = static_cast<uint64_t>(nx) * static_cast<uint64_t>(ny);
    double di_x, di_y, di_z;
    bond_moriya_load_d_vec(p, idx, di_x, di_y, di_z);

    if (periodic_x || ix + 1u < nx) {
        const uint64_t nb = (ix + 1u < nx) ? (idx + 1ULL) : (idx - static_cast<uint64_t>(nx - 1u));
        const double f = p.face_link_xp != nullptr ? p.face_link_xp[idx] : 1.0;
        bond_moriya_accum_neighbor(
            p, idx, nb, 0, 1.0, f, inv_dx, di_x, di_y, di_z,
            mx, my, mz, active_mask, has_active_mask, region_mask, target_region,
            rx, ry, rz);
    }
    if (periodic_x || ix > 0u) {
        const uint64_t nb = (ix > 0u) ? (idx - 1ULL) : (idx + static_cast<uint64_t>(nx - 1u));
        const double f = p.face_link_xm != nullptr ? p.face_link_xm[idx] : 1.0;
        bond_moriya_accum_neighbor(
            p, idx, nb, 0, -1.0, f, inv_dx, di_x, di_y, di_z,
            mx, my, mz, active_mask, has_active_mask, region_mask, target_region,
            rx, ry, rz);
    }
    if (periodic_y || iy + 1u < ny) {
        const uint64_t nb = (iy + 1u < ny) ? (idx + static_cast<uint64_t>(nx)) : (idx - plane + static_cast<uint64_t>(nx));
        const double f = p.face_link_yp != nullptr ? p.face_link_yp[idx] : 1.0;
        bond_moriya_accum_neighbor(
            p, idx, nb, 1, 1.0, f, inv_dy, di_x, di_y, di_z,
            mx, my, mz, active_mask, has_active_mask, region_mask, target_region,
            rx, ry, rz);
    }
    if (periodic_y || iy > 0u) {
        const uint64_t nb = (iy > 0u) ? (idx - static_cast<uint64_t>(nx)) : (idx + plane - static_cast<uint64_t>(nx));
        const double f = p.face_link_ym != nullptr ? p.face_link_ym[idx] : 1.0;
        bond_moriya_accum_neighbor(
            p, idx, nb, 1, -1.0, f, inv_dy, di_x, di_y, di_z,
            mx, my, mz, active_mask, has_active_mask, region_mask, target_region,
            rx, ry, rz);
    }
    if (periodic_z || iz + 1u < nz) {
        const uint64_t nb = (iz + 1u < nz) ? (idx + plane) : (idx - plane * static_cast<uint64_t>(nz - 1u));
        const double f = p.face_link_zp != nullptr ? p.face_link_zp[idx] : 1.0;
        bond_moriya_accum_neighbor(
            p, idx, nb, 2, 1.0, f, inv_dz, di_x, di_y, di_z,
            mx, my, mz, active_mask, has_active_mask, region_mask, target_region,
            rx, ry, rz);
    }
    if (periodic_z || iz > 0u) {
        const uint64_t nb = (iz > 0u) ? (idx - plane) : (idx + plane * static_cast<uint64_t>(nz - 1u));
        const double f = p.face_link_zm != nullptr ? p.face_link_zm[idx] : 1.0;
        bond_moriya_accum_neighbor(
            p, idx, nb, 2, -1.0, f, inv_dz, di_x, di_y, di_z,
            mx, my, mz, active_mask, has_active_mask, region_mask, target_region,
            rx, ry, rz);
    }
}
#endif // __CUDACC__

} // namespace fdm
} // namespace fullmag
