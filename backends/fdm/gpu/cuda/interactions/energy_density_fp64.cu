#include "prescribed_mel.cuh"
/* energy_density_fp64.cu - per-cell energy-density materialization. */

#include "context.hpp"
#include "regional_field_drive.cuh"
#include "dmi_bond_moriya.cuh"

#include <cuda_runtime.h>
#include <cmath>

namespace fullmag {
namespace fdm {

extern void set_cuda_error(Context &ctx, const char *operation, cudaError_t err);

namespace {

constexpr double MU0 = 4.0 * kFullmagPi * 1.0e-7;
constexpr int BLOCK_SIZE = 256;

__device__ __forceinline__ int neighbor_index(
    int coordinate,
    int dimension,
    int stride,
    int index,
    int delta,
    int periodic)
{
    const int candidate = coordinate + delta;
    if (periodic) {
        if (dimension <= 1) return index;
        int wrapped = candidate % dimension;
        if (wrapped < 0) wrapped += dimension;
        return index + (wrapped - coordinate) * stride;
    }
    if (candidate < 0 || candidate >= dimension) return index;
    return index + delta * stride;
}

template <typename Scalar>
__global__ void energy_density_kernel(
    const Scalar *mx,
    const Scalar *my,
    const Scalar *mz,
    const Scalar *h_ex_x,
    const Scalar *h_ex_y,
    const Scalar *h_ex_z,
    const Scalar *h_demag_x,
    const Scalar *h_demag_y,
    const Scalar *h_demag_z,
    const Scalar *h_ani_x,
    const Scalar *h_ani_y,
    const Scalar *h_ani_z,
    const Scalar *h_oe_x,
    const Scalar *h_oe_y,
    const Scalar *h_oe_z,
    const uint8_t *active_mask,
    const double *volume_fraction,
    Scalar *out,
    uint64_t cell_count,
    int nx,
    int ny,
    int nz,
    int has_active_mask,
    int has_volume_fraction,
    double exchange_phi_floor,
    int include_exchange,
    int include_demag,
    int include_external,
    int include_static_profile,
    int include_drive,
    int include_regional_field,
    int include_anisotropy,
    int has_uniaxial_anisotropy,
    double ku1,
    double ku2,
    double anis_u_x,
    double anis_u_y,
    double anis_u_z,
    const double *ku1_field,
    const double *ku2_field,
    const double *anis_ux,
    const double *anis_uy,
    const double *anis_uz,
    int has_cubic_anisotropy,
    double kc1,
    double kc2,
    double kc3,
    double cubic_axis1_x,
    double cubic_axis1_y,
    double cubic_axis1_z,
    double cubic_axis2_x,
    double cubic_axis2_y,
    double cubic_axis2_z,
    const double *kc1_field,
    const double *kc2_field,
    const double *kc3_field,
    int include_interfacial_dmi,
    int include_rotated_interfacial_dmi,
    int include_bulk_dmi,
    int kind,
    double ms_scalar,
    const double *ms_field,
    double external_x,
    double external_y,
    double external_z,
    const Scalar *regional_drive_x,
    const Scalar *regional_drive_y,
    const Scalar *regional_drive_z,
    const RegionalFieldDriveParams *regional_drive_params,
    const double *regional_drive_points,
    RegionalFieldDriveHostMultipliers regional_drive_host,
    uint32_t regional_drive_count,
    uint64_t regional_drive_cell_count,
    double evaluation_time_s,
    double drive_scale,
    double d_interfacial,
    double d_rotated_interfacial,
    double d_bulk,
    CurvilinearDmiDeviceParams curvilinear_dmi,
    double inv_2dx,
    double inv_2dy,
    double inv_2dz,
    int periodic_x,
    int periodic_y,
    int periodic_z,
    int include_magnetoelastic,
    DevicePrescribedMagneticEnergy prescribed, double mel_b1,
    double mel_b2,
    double mel_e11,
    double mel_e22,
    double mel_e33,
    double mel_e23,
    double mel_e13,
    double mel_e12)
{
    const uint64_t index = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (index >= cell_count) return;

    if (has_active_mask && active_mask[index] == 0) {
        out[index] = static_cast<Scalar>(0);
        return;
    }

    const double mmx = static_cast<double>(mx[index]);
    const double mmy = static_cast<double>(my[index]);
    const double mmz = static_cast<double>(mz[index]);
    const double phi_i = has_volume_fraction ? volume_fraction[index] : 1.0;
    // T0/T1 exchange fields carry 1/phi_eff, so the exchange density takes
    // phi_eff like the scalar exchange energy (note 0400 §3.1.2).
    const double phi_exchange = has_volume_fraction ? fmax(phi_i, exchange_phi_floor) : 1.0;
    const double ms = ms_field ? ms_field[index] : ms_scalar;
    if (ms <= 0.0) {
        out[index] = static_cast<Scalar>(0);
        return;
    }
    double density = 0.0;
    double exchange_density = 0.0;
    double dmi_density = 0.0;

    const bool wants_total = kind == FULLMAG_FDM_OBSERVABLE_EDEN_TOTAL;
    if ((wants_total || kind == FULLMAG_FDM_OBSERVABLE_EDEN_EX) && include_exchange) {
        exchange_density = -0.5 * MU0 * ms * (
            mmx * static_cast<double>(h_ex_x[index]) +
            mmy * static_cast<double>(h_ex_y[index]) +
            mmz * static_cast<double>(h_ex_z[index]));
    }
    if ((wants_total || kind == FULLMAG_FDM_OBSERVABLE_EDEN_DEMAG) && include_demag) {
        density += -0.5 * MU0 * ms * (
            mmx * static_cast<double>(h_demag_x[index]) +
            mmy * static_cast<double>(h_demag_y[index]) +
            mmz * static_cast<double>(h_demag_z[index]));
    }
    if ((wants_total || kind == FULLMAG_FDM_OBSERVABLE_EDEN_EXT) && include_external) {
        double field_x = external_x;
        double field_y = external_y;
        double field_z = external_z;
        if (include_static_profile && h_oe_x != nullptr) {
            field_x += static_cast<double>(h_oe_x[index]);
            field_y += static_cast<double>(h_oe_y[index]);
            field_z += static_cast<double>(h_oe_z[index]);
        }
        density += -MU0 * ms * (mmx * field_x + mmy * field_y + mmz * field_z);
    }
    if ((wants_total || kind == FULLMAG_FDM_OBSERVABLE_EDEN_DRIVE) &&
        include_regional_field) {
        const double field_x = regional_field_drive_component(
            regional_drive_x, regional_drive_params, regional_drive_points, regional_drive_host,
            regional_drive_count, regional_drive_cell_count, index, evaluation_time_s);
        const double field_y = regional_field_drive_component(
            regional_drive_y, regional_drive_params, regional_drive_points, regional_drive_host,
            regional_drive_count, regional_drive_cell_count, index, evaluation_time_s);
        const double field_z = regional_field_drive_component(
            regional_drive_z, regional_drive_params, regional_drive_points, regional_drive_host,
            regional_drive_count, regional_drive_cell_count, index, evaluation_time_s);
        density += -MU0 * ms * (mmx * field_x + mmy * field_y + mmz * field_z);
    }
    if (kind == FULLMAG_FDM_OBSERVABLE_EDEN_DRIVE && include_drive) {
        density += -MU0 * ms * drive_scale * (
            mmx * static_cast<double>(h_oe_x[index]) +
            mmy * static_cast<double>(h_oe_y[index]) +
            mmz * static_cast<double>(h_oe_z[index]));
    }
    if ((wants_total || kind == FULLMAG_FDM_OBSERVABLE_EDEN_ANI) && include_anisotropy) {
        if (has_uniaxial_anisotropy) {
            const double ku1_value = ku1_field ? ku1_field[index] : ku1;
            const double ku2_value = ku2_field ? ku2_field[index] : ku2;
            const double ux = anis_ux ? anis_ux[index] : anis_u_x;
            const double uy = anis_uy ? anis_uy[index] : anis_u_y;
            const double uz = anis_uz ? anis_uz[index] : anis_u_z;
            const double projection = mmx * ux + mmy * uy + mmz * uz;
            density -= ku1_value * projection * projection +
                ku2_value * projection * projection * projection * projection;
        }
        if (has_cubic_anisotropy) {
            const double c3_x = cubic_axis1_y * cubic_axis2_z - cubic_axis1_z * cubic_axis2_y;
            const double c3_y = cubic_axis1_z * cubic_axis2_x - cubic_axis1_x * cubic_axis2_z;
            const double c3_z = cubic_axis1_x * cubic_axis2_y - cubic_axis1_y * cubic_axis2_x;
            const double m1 = mmx * cubic_axis1_x + mmy * cubic_axis1_y + mmz * cubic_axis1_z;
            const double m2 = mmx * cubic_axis2_x + mmy * cubic_axis2_y + mmz * cubic_axis2_z;
            const double m3 = mmx * c3_x + mmy * c3_y + mmz * c3_z;
            const double m1_sq = m1 * m1;
            const double m2_sq = m2 * m2;
            const double m3_sq = m3 * m3;
            const double sigma = m1_sq * m2_sq + m2_sq * m3_sq + m1_sq * m3_sq;
            const double kc1_value = kc1_field ? kc1_field[index] : kc1;
            const double kc2_value = kc2_field ? kc2_field[index] : kc2;
            const double kc3_value = kc3_field ? kc3_field[index] : kc3;
            density += kc1_value * sigma +
                kc2_value * m1_sq * m2_sq * m3_sq + kc3_value * sigma * sigma;
        }
    }

    // Magnetoelastic density (prescribed strain, tensor shear e_jk) has no
    // separate observable; it belongs to the total like the scalar E_total.
    if (wants_total && include_magnetoelastic) {
        density += prescribed.coefficients ? prescribed_mel_density(prescribed, index, mmx, mmy, mmz) :
            mel_b1 * (mmx * mmx * mel_e11 + mmy * mmy * mel_e22 + mmz * mmz * mel_e33) +
            2.0 * mel_b2 * (mmx * mmy * mel_e12 + mmx * mmz * mel_e13 + mmy * mmz * mel_e23);
    }

    const bool wants_rotated_dmi =
        kind == FULLMAG_FDM_OBSERVABLE_EDEN_ROTATED_DMI;
    if ((wants_total || kind == FULLMAG_FDM_OBSERVABLE_EDEN_DMI || wants_rotated_dmi) &&
        (include_interfacial_dmi || include_rotated_interfacial_dmi || include_bulk_dmi)) {
        const int flat = static_cast<int>(index);
        const int plane = nx * ny;
        const int iz = flat / plane;
        const int remainder = flat - iz * plane;
        const int iy = remainder / nx;
        const int ix = remainder - iy * nx;
        int xm = neighbor_index(ix, nx, 1, flat, -1, periodic_x);
        int xp = neighbor_index(ix, nx, 1, flat, 1, periodic_x);
        int ym = neighbor_index(iy, ny, nx, flat, -1, periodic_y);
        int yp = neighbor_index(iy, ny, nx, flat, 1, periodic_y);
        int zm = neighbor_index(iz, nz, plane, flat, -1, periodic_z);
        int zp = neighbor_index(iz, nz, plane, flat, 1, periodic_z);
        const bool has_xm = (periodic_x || ix > 0) &&
            (!has_active_mask || active_mask[xm] != 0);
        const bool has_xp = (periodic_x || ix + 1 < nx) &&
            (!has_active_mask || active_mask[xp] != 0);
        const bool has_ym = (periodic_y || iy > 0) &&
            (!has_active_mask || active_mask[ym] != 0);
        const bool has_yp = (periodic_y || iy + 1 < ny) &&
            (!has_active_mask || active_mask[yp] != 0);
        if (has_active_mask) {
            if (active_mask[xm] == 0) xm = flat;
            if (active_mask[xp] == 0) xp = flat;
            if (active_mask[ym] == 0) ym = flat;
            if (active_mask[yp] == 0) yp = flat;
            if (active_mask[zm] == 0) zm = flat;
            if (active_mask[zp] == 0) zp = flat;
        }

        if (include_interfacial_dmi && !wants_rotated_dmi) {
            if (sizeof(Scalar) == sizeof(double) && curvilinear_dmi.enabled) {
                double rx = 0.0, ry = 0.0, rz = 0.0, phi_c = 1.0;
                bond_moriya_dmi_residual_fp64(
                    curvilinear_dmi,
                    index,
                    static_cast<uint32_t>(ix),
                    static_cast<uint32_t>(iy),
                    static_cast<uint32_t>(iz),
                    static_cast<uint32_t>(nx),
                    static_cast<uint32_t>(ny),
                    static_cast<uint32_t>(nz),
                    periodic_x, periodic_y, periodic_z,
                    2.0 * inv_2dx, 2.0 * inv_2dy, 2.0 * inv_2dz,
                    mx, my, mz,
                    active_mask, has_active_mask,
                    nullptr, 0u,
                    rx, ry, rz, phi_c);
                dmi_density += 0.5 * (mmx * rx + mmy * ry + mmz * rz);
            } else {
                const double dmx_dx = (static_cast<double>(mx[xp]) - static_cast<double>(mx[xm])) * inv_2dx;
                const double dmy_dy = (static_cast<double>(my[yp]) - static_cast<double>(my[ym])) * inv_2dy;
                const double dmz_dx = (static_cast<double>(mz[xp]) - static_cast<double>(mz[xm])) * inv_2dx;
                const double dmz_dy = (static_cast<double>(mz[yp]) - static_cast<double>(mz[ym])) * inv_2dy;
                dmi_density += d_interfacial * (mmz * (dmx_dx + dmy_dy) - mmx * dmz_dx - mmy * dmz_dy);
            }
        }
        if (include_rotated_interfacial_dmi) {
            if (has_xp) {
                const double right_x = static_cast<double>(mx[xp]);
                const double right_z = static_cast<double>(mz[xp]);
                dmi_density += d_rotated_interfacial * inv_2dx *
                    ((mmz + right_z) * 0.5 * (right_x - mmx) -
                     (mmx + right_x) * 0.5 * (right_z - mmz));
            }
            if (has_xm) {
                const double left_x = static_cast<double>(mx[xm]);
                const double left_z = static_cast<double>(mz[xm]);
                dmi_density += d_rotated_interfacial * inv_2dx *
                    ((left_z + mmz) * 0.5 * (mmx - left_x) -
                     (left_x + mmx) * 0.5 * (mmz - left_z));
            }
            if (has_yp) {
                const double right_x = static_cast<double>(mx[yp]);
                const double right_y = static_cast<double>(my[yp]);
                dmi_density += d_rotated_interfacial * inv_2dy *
                    ((mmx + right_x) * 0.5 * (right_y - mmy) -
                     (mmy + right_y) * 0.5 * (right_x - mmx));
            }
            if (has_ym) {
                const double left_x = static_cast<double>(mx[ym]);
                const double left_y = static_cast<double>(my[ym]);
                dmi_density += d_rotated_interfacial * inv_2dy *
                    ((left_x + mmx) * 0.5 * (mmy - left_y) -
                     (left_y + mmy) * 0.5 * (mmx - left_x));
            }
        }
        if (include_bulk_dmi && !wants_rotated_dmi) {
            const double dmz_dy = (static_cast<double>(mz[yp]) - static_cast<double>(mz[ym])) * inv_2dy;
            const double dmy_dz = (static_cast<double>(my[zp]) - static_cast<double>(my[zm])) * inv_2dz;
            const double dmx_dz = (static_cast<double>(mx[zp]) - static_cast<double>(mx[zm])) * inv_2dz;
            const double dmz_dx = (static_cast<double>(mz[xp]) - static_cast<double>(mz[xm])) * inv_2dx;
            const double dmy_dx = (static_cast<double>(my[xp]) - static_cast<double>(my[xm])) * inv_2dx;
            const double dmx_dy = (static_cast<double>(mx[yp]) - static_cast<double>(mx[ym])) * inv_2dy;
            const double curl_x = dmz_dy - dmy_dz;
            const double curl_y = dmx_dz - dmz_dx;
            const double curl_z = dmy_dx - dmx_dy;
            dmi_density += d_bulk * (mmx * curl_x + mmy * curl_y + mmz * curl_z);
        }
    }

    // Scalar DMI reduction currently uses full cell volume; preserve that
    // measure while applying partial-cell volume to the other energy terms.
    out[index] = static_cast<Scalar>(
        phi_exchange * exchange_density + phi_i * density + dmi_density);
}

bool is_energy_density_observable(fullmag_fdm_observable observable) {
    return (observable >= FULLMAG_FDM_OBSERVABLE_EDEN_EX &&
            observable <= FULLMAG_FDM_OBSERVABLE_EDEN_TOTAL) ||
        observable == FULLMAG_FDM_OBSERVABLE_EDEN_ROTATED_DMI;
}

} // namespace

bool launch_energy_density_observable(
    Context &ctx,
    fullmag_fdm_observable observable)
{
    if (!is_energy_density_observable(observable)) {
        ctx.last_error = "unsupported energy density observable";
        return false;
    }
    if (ctx.energy_density == nullptr) {
        ctx.last_error = "energy_density_buffer_unavailable";
        return false;
    }

    const int block_count = static_cast<int>((ctx.cell_count + BLOCK_SIZE - 1) / BLOCK_SIZE);
    if (!context_begin_compute_stream_work(ctx, "launch_energy_density_observable")) {
        return false;
    }

    const int include_anisotropy =
        (ctx.has_uniaxial_anisotropy || ctx.has_cubic_anisotropy) ? 1 : 0;
    const int include_external =
        (ctx.has_external_field || ctx.has_static_external_field_profile ||
         ctx.regional_field_drive_count != 0) ? 1 : 0;
    const int include_static_profile = ctx.has_static_external_field_profile ? 1 : 0;
    const int include_drive = ctx.has_oersted_field ? 1 : 0;
    const int include_regional_field = ctx.regional_field_drive_count != 0 ? 1 : 0;
    const int has_volume_fraction =
        (ctx.boundary_tier > 0 && ctx.volume_fraction != nullptr) ? 1 : 0;
    const double drive_scale = oersted_field_scale(ctx, ctx.current_time);
    if (ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE) {
        energy_density_kernel<<<block_count, BLOCK_SIZE, 0, context_compute_stream(ctx)>>>(
            static_cast<const double *>(ctx.m.x),
            static_cast<const double *>(ctx.m.y),
            static_cast<const double *>(ctx.m.z),
            static_cast<const double *>(ctx.h_ex.x),
            static_cast<const double *>(ctx.h_ex.y),
            static_cast<const double *>(ctx.h_ex.z),
            static_cast<const double *>(ctx.h_demag.x),
            static_cast<const double *>(ctx.h_demag.y),
            static_cast<const double *>(ctx.h_demag.z),
            static_cast<const double *>(ctx.h_ani.x),
            static_cast<const double *>(ctx.h_ani.y),
            static_cast<const double *>(ctx.h_ani.z),
            static_cast<const double *>(ctx.h_oe_static.x),
            static_cast<const double *>(ctx.h_oe_static.y),
            static_cast<const double *>(ctx.h_oe_static.z),
            ctx.active_mask,
            ctx.volume_fraction,
            static_cast<double *>(ctx.energy_density),
            ctx.cell_count,
            static_cast<int>(ctx.nx), static_cast<int>(ctx.ny), static_cast<int>(ctx.nz),
            ctx.has_active_mask ? 1 : 0,
            has_volume_fraction,
            ctx.phi_floor,
            ctx.enable_exchange ? 1 : 0,
            ctx.enable_demag ? 1 : 0,
            include_external,
            include_static_profile,
            include_drive,
            include_regional_field,
            include_anisotropy,
            ctx.has_uniaxial_anisotropy ? 1 : 0,
            ctx.Ku1,
            ctx.Ku2,
            ctx.anisU[0], ctx.anisU[1], ctx.anisU[2],
            ctx.ku1_field,
            ctx.ku2_field,
            ctx.anisotropy_axis_x,
            ctx.anisotropy_axis_y,
            ctx.anisotropy_axis_z,
            ctx.has_cubic_anisotropy ? 1 : 0,
            ctx.Kc1,
            ctx.Kc2,
            ctx.Kc3,
            ctx.cubic_axis1[0], ctx.cubic_axis1[1], ctx.cubic_axis1[2],
            ctx.cubic_axis2[0], ctx.cubic_axis2[1], ctx.cubic_axis2[2],
            ctx.kc1_field,
            ctx.kc2_field,
            ctx.kc3_field,
            ctx.has_interfacial_dmi ? 1 : 0,
            ctx.has_rotated_interfacial_dmi ? 1 : 0,
            ctx.has_bulk_dmi ? 1 : 0,
            static_cast<int>(observable),
            ctx.Ms,
            ctx.ms_field,
            ctx.has_external_field ? ctx.external_field[0] : 0.0,
            ctx.has_external_field ? ctx.external_field[1] : 0.0,
            ctx.has_external_field ? ctx.external_field[2] : 0.0,
            static_cast<const double *>(ctx.regional_field_drive_x),
            static_cast<const double *>(ctx.regional_field_drive_y),
            static_cast<const double *>(ctx.regional_field_drive_z),
            ctx.regional_field_drive_params,
            ctx.regional_field_drive_points,
            context_regional_field_drive_host_multipliers(ctx, ctx.current_time),
            ctx.regional_field_drive_count,
            ctx.cell_count,
            ctx.current_time,
            drive_scale,
            ctx.D_interfacial, ctx.D_rotated_interfacial, ctx.D_bulk,
            make_single_grid_curvilinear_dmi_params(ctx),
            0.5 / ctx.dx, 0.5 / ctx.dy, 0.5 / ctx.dz,
            ctx.periodic_x ? 1 : 0, ctx.periodic_y ? 1 : 0, ctx.periodic_z ? 1 : 0,
            ctx.has_magnetoelastic ? 1 : 0, ctx.prescribed_mel, ctx.mel_b1, ctx.mel_b2,
            ctx.mel_strain[0], ctx.mel_strain[1], ctx.mel_strain[2],
            0.5 * ctx.mel_strain[3], 0.5 * ctx.mel_strain[4], 0.5 * ctx.mel_strain[5]);
    } else {
        energy_density_kernel<<<block_count, BLOCK_SIZE, 0, context_compute_stream(ctx)>>>(
            static_cast<const float *>(ctx.m.x),
            static_cast<const float *>(ctx.m.y),
            static_cast<const float *>(ctx.m.z),
            static_cast<const float *>(ctx.h_ex.x),
            static_cast<const float *>(ctx.h_ex.y),
            static_cast<const float *>(ctx.h_ex.z),
            static_cast<const float *>(ctx.h_demag.x),
            static_cast<const float *>(ctx.h_demag.y),
            static_cast<const float *>(ctx.h_demag.z),
            static_cast<const float *>(ctx.h_ani.x),
            static_cast<const float *>(ctx.h_ani.y),
            static_cast<const float *>(ctx.h_ani.z),
            static_cast<const float *>(ctx.h_oe_static.x),
            static_cast<const float *>(ctx.h_oe_static.y),
            static_cast<const float *>(ctx.h_oe_static.z),
            ctx.active_mask,
            ctx.volume_fraction,
            static_cast<float *>(ctx.energy_density),
            ctx.cell_count,
            static_cast<int>(ctx.nx), static_cast<int>(ctx.ny), static_cast<int>(ctx.nz),
            ctx.has_active_mask ? 1 : 0,
            has_volume_fraction,
            ctx.phi_floor,
            ctx.enable_exchange ? 1 : 0,
            ctx.enable_demag ? 1 : 0,
            include_external,
            include_static_profile,
            include_drive,
            include_regional_field,
            include_anisotropy,
            ctx.has_uniaxial_anisotropy ? 1 : 0,
            ctx.Ku1,
            ctx.Ku2,
            ctx.anisU[0], ctx.anisU[1], ctx.anisU[2],
            ctx.ku1_field,
            ctx.ku2_field,
            ctx.anisotropy_axis_x,
            ctx.anisotropy_axis_y,
            ctx.anisotropy_axis_z,
            ctx.has_cubic_anisotropy ? 1 : 0,
            ctx.Kc1,
            ctx.Kc2,
            ctx.Kc3,
            ctx.cubic_axis1[0], ctx.cubic_axis1[1], ctx.cubic_axis1[2],
            ctx.cubic_axis2[0], ctx.cubic_axis2[1], ctx.cubic_axis2[2],
            ctx.kc1_field,
            ctx.kc2_field,
            ctx.kc3_field,
            ctx.has_interfacial_dmi ? 1 : 0,
            ctx.has_rotated_interfacial_dmi ? 1 : 0,
            ctx.has_bulk_dmi ? 1 : 0,
            static_cast<int>(observable),
            ctx.Ms,
            ctx.ms_field,
            ctx.has_external_field ? ctx.external_field[0] : 0.0,
            ctx.has_external_field ? ctx.external_field[1] : 0.0,
            ctx.has_external_field ? ctx.external_field[2] : 0.0,
            static_cast<const float *>(ctx.regional_field_drive_x),
            static_cast<const float *>(ctx.regional_field_drive_y),
            static_cast<const float *>(ctx.regional_field_drive_z),
            ctx.regional_field_drive_params,
            ctx.regional_field_drive_points,
            context_regional_field_drive_host_multipliers(ctx, ctx.current_time),
            ctx.regional_field_drive_count,
            ctx.cell_count,
            ctx.current_time,
            drive_scale,
            ctx.D_interfacial, ctx.D_rotated_interfacial, ctx.D_bulk,
            make_disabled_curvilinear_dmi_params(),
            0.5 / ctx.dx, 0.5 / ctx.dy, 0.5 / ctx.dz,
            ctx.periodic_x ? 1 : 0, ctx.periodic_y ? 1 : 0, ctx.periodic_z ? 1 : 0,
            ctx.has_magnetoelastic ? 1 : 0, ctx.prescribed_mel, ctx.mel_b1, ctx.mel_b2,
            ctx.mel_strain[0], ctx.mel_strain[1], ctx.mel_strain[2],
            0.5 * ctx.mel_strain[3], 0.5 * ctx.mel_strain[4], 0.5 * ctx.mel_strain[5]);
    }

    cudaError_t err = cudaGetLastError();
    if (err != cudaSuccess) {
        set_cuda_error(ctx, "launch_energy_density_observable", err);
        context_end_compute_stream_work(ctx, "launch_energy_density_observable");
        return false;
    }
    return context_end_compute_stream_work(ctx, "launch_energy_density_observable");
}

} // namespace fdm
} // namespace fullmag
