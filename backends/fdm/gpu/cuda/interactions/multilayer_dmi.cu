/*
 * multilayer_dmi.cu - Layer-local DMI field for staged FDM v2 layers.
 *
 * This owner mirrors the staged v2 RHS DMI stencil so per-layer H_DMI
 * observables can be copied without smuggling DMI through H_eff.
 */

#include "context.hpp"
#include "dmi_boundary.cuh"
#include "dmi_bond_moriya.cuh"

#include <cuda_runtime.h>
#include <limits>
#include <string>

namespace fullmag {
namespace fdm {

extern void set_cuda_error(Context &ctx, const char *operation, cudaError_t err);

namespace {

constexpr int BLOCK_SIZE = 256;
constexpr double MU0 = 4.0 * 3.141592653589793238462643383279502884 * 1.0e-7;

template <typename Scalar>
__device__ __forceinline__ void add_interfacial_dmi_boundary_correction_scalar(
    Scalar mx,
    Scalar my,
    Scalar mz,
    Scalar qx,
    Scalar qy,
    const DmiMissingFaces &missing,
    Scalar &hx,
    Scalar &hy,
    Scalar &hz)
{
    if (missing.xp) {
        hx -= qx * mz;
        hz += qx * mx;
    }
    if (missing.xm) {
        hx += qx * mz;
        hz -= qx * mx;
    }
    if (missing.yp) {
        hy -= qy * mz;
        hz += qy * my;
    }
    if (missing.ym) {
        hy += qy * mz;
        hz -= qy * my;
    }
}

template <typename Scalar>
__device__ __forceinline__ void add_rotated_interfacial_dmi_boundary_correction_scalar(
    Scalar mx,
    Scalar my,
    Scalar mz,
    Scalar qx,
    Scalar qy,
    const DmiMissingFaces &missing,
    Scalar &hx,
    Scalar &hy,
    Scalar &hz)
{
    if (missing.xp) {
        hx -= qx * mz;
        hz += qx * mx;
    }
    if (missing.xm) {
        hx += qx * mz;
        hz -= qx * mx;
    }
    if (missing.yp) {
        hx += qy * my;
        hy -= qy * mx;
    }
    if (missing.ym) {
        hx -= qy * my;
        hy += qy * mx;
    }
}

template <typename Scalar>
__device__ __forceinline__ void add_bulk_dmi_boundary_correction_scalar(
    Scalar mx,
    Scalar my,
    Scalar mz,
    Scalar qx,
    Scalar qy,
    Scalar qz,
    const DmiMissingFaces &missing,
    Scalar &hx,
    Scalar &hy,
    Scalar &hz)
{
    if (missing.xp) {
        hy -= qx * mz;
        hz += qx * my;
    }
    if (missing.xm) {
        hy += qx * mz;
        hz -= qx * my;
    }
    if (missing.yp) {
        hx += qy * mz;
        hz -= qy * mx;
    }
    if (missing.ym) {
        hx -= qy * mz;
        hz += qy * mx;
    }
    if (missing.zp) {
        hx -= qz * my;
        hy += qz * mx;
    }
    if (missing.zm) {
        hx += qz * my;
        hy -= qz * mx;
    }
}

template <typename Scalar>
__global__ void multilayer_dmi_field_kernel(
    const Scalar *__restrict__ mx,
    const Scalar *__restrict__ my,
    const Scalar *__restrict__ mz,
    const uint8_t *__restrict__ active_mask,
    Scalar *__restrict__ hx,
    Scalar *__restrict__ hy,
    Scalar *__restrict__ hz,
    Scalar *__restrict__ rotated_hx,
    Scalar *__restrict__ rotated_hy,
    Scalar *__restrict__ rotated_hz,
    uint64_t n,
    uint32_t nx,
    uint32_t ny,
    uint32_t nz,
    int periodic_x,
    int periodic_y,
    int periodic_z,
    int has_valid_ms,
    int has_interfacial_dmi,
    Scalar qx_i,
    Scalar qy_i,
    int has_rotated_interfacial_dmi,
    Scalar qx_r,
    Scalar qy_r,
    int has_bulk_dmi,
    Scalar qx_b,
    Scalar qy_b,
    Scalar qz_b,
    double ms_scalar,
    const double *__restrict__ ms_field,
    double d_interfacial,
    double d_rotated_interfacial,
    double d_bulk,
    CurvilinearDmiDeviceParams curvilinear_dmi,
    double inv_2dx_d,
    double inv_2dy_d,
    double inv_2dz_d)
{
    const uint64_t idx = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (idx >= n) return;

    const double ms_i =
        (sizeof(Scalar) == sizeof(double) && ms_field != nullptr) ? ms_field[idx] : ms_scalar;
    const bool ms_ok =
        (sizeof(Scalar) == sizeof(double) && ms_field != nullptr)
            ? (ms_i > 0.0)
            : (has_valid_ms != 0);

    if ((active_mask && active_mask[idx] == 0) ||
        !ms_ok ||
        (!has_interfacial_dmi && !has_rotated_interfacial_dmi && !has_bulk_dmi))
    {
        hx[idx] = static_cast<Scalar>(0);
        hy[idx] = static_cast<Scalar>(0);
        hz[idx] = static_cast<Scalar>(0);
        if (rotated_hx) rotated_hx[idx] = static_cast<Scalar>(0);
        if (rotated_hy) rotated_hy[idx] = static_cast<Scalar>(0);
        if (rotated_hz) rotated_hz[idx] = static_cast<Scalar>(0);
        return;
    }

    const uint64_t plane = static_cast<uint64_t>(nx) * ny;
    const uint32_t iz = static_cast<uint32_t>(idx / plane);
    const uint64_t rem = idx - static_cast<uint64_t>(iz) * plane;
    const uint32_t iy = static_cast<uint32_t>(rem / nx);
    const uint32_t ix = static_cast<uint32_t>(rem - static_cast<uint64_t>(iy) * nx);

    uint64_t xm = ix > 0 ? idx - 1 : (periodic_x && nx > 1 ? idx + nx - 1 : idx);
    uint64_t xp = ix + 1 < nx ? idx + 1 : (periodic_x && nx > 1 ? idx - nx + 1 : idx);
    uint64_t ym = iy > 0 ? idx - nx : (periodic_y && ny > 1 ? idx + plane - nx : idx);
    uint64_t yp = iy + 1 < ny ? idx + nx : (periodic_y && ny > 1 ? idx - plane + nx : idx);
    uint64_t zm = iz > 0 ? idx - plane : (periodic_z && nz > 1 ? idx + plane * (nz - 1) : idx);
    uint64_t zp = iz + 1 < nz ? idx + plane : (periodic_z && nz > 1 ? idx - plane * (nz - 1) : idx);

    bool missing_xm = ix == 0 && !periodic_x;
    bool missing_xp = ix + 1 == nx && !periodic_x;
    bool missing_ym = iy == 0 && !periodic_y;
    bool missing_yp = iy + 1 == ny && !periodic_y;
    bool missing_zm = iz == 0 && !periodic_z;
    bool missing_zp = iz + 1 == nz && !periodic_z;

    if (active_mask) {
        missing_xm = missing_xm || active_mask[xm] == 0;
        missing_xp = missing_xp || active_mask[xp] == 0;
        missing_ym = missing_ym || active_mask[ym] == 0;
        missing_yp = missing_yp || active_mask[yp] == 0;
        missing_zm = missing_zm || active_mask[zm] == 0;
        missing_zp = missing_zp || active_mask[zp] == 0;
        if (missing_xm) xm = idx;
        if (missing_xp) xp = idx;
        if (missing_ym) ym = idx;
        if (missing_yp) yp = idx;
        if (missing_zm) zm = idx;
        if (missing_zp) zp = idx;
    }

    const Scalar m0 = mx[idx];
    const Scalar m1 = my[idx];
    const Scalar m2 = mz[idx];
    Scalar h0 = static_cast<Scalar>(0);
    Scalar h1 = static_cast<Scalar>(0);
    Scalar h2 = static_cast<Scalar>(0);
    Scalar rotated_h0 = static_cast<Scalar>(0);
    Scalar rotated_h1 = static_cast<Scalar>(0);
    Scalar rotated_h2 = static_cast<Scalar>(0);
    const DmiMissingFaces missing{
        missing_xp, missing_xm, missing_yp, missing_ym, missing_zp, missing_zm};

    if (has_interfacial_dmi) {
        if (sizeof(Scalar) == sizeof(double) && curvilinear_dmi.enabled) {
            double rx = 0.0, ry = 0.0, rz = 0.0, phi_c = 1.0;
            bond_moriya_dmi_residual_fp64(
                curvilinear_dmi,
                idx, ix, iy, iz, nx, ny, nz,
                periodic_x, periodic_y, periodic_z,
                2.0 * inv_2dx_d, 2.0 * inv_2dy_d, 2.0 * inv_2dz_d,
                mx, my, mz,
                active_mask, active_mask != nullptr ? 1 : 0,
                nullptr, 0u,
                rx, ry, rz, phi_c);
            if (phi_c > 0.0 && ms_i > 0.0) {
                const double inv_bm = -1.0 / (MU0 * ms_i * phi_c);
                h0 += static_cast<Scalar>(inv_bm * rx);
                h1 += static_cast<Scalar>(inv_bm * ry);
                h2 += static_cast<Scalar>(inv_bm * rz);
            }
        } else {
            const Scalar eff_qx_i =
                (sizeof(Scalar) == sizeof(double) && ms_field != nullptr)
                    ? static_cast<Scalar>((2.0 / (MU0 * ms_i)) * d_interfacial * inv_2dx_d)
                    : qx_i;
            const Scalar eff_qy_i =
                (sizeof(Scalar) == sizeof(double) && ms_field != nullptr)
                    ? static_cast<Scalar>((2.0 / (MU0 * ms_i)) * d_interfacial * inv_2dy_d)
                    : qy_i;
            h0 += eff_qx_i * (mz[xp] - mz[xm]);
            h1 += eff_qy_i * (mz[yp] - mz[ym]);
            h2 -= eff_qx_i * (mx[xp] - mx[xm]) + eff_qy_i * (my[yp] - my[ym]);
            add_interfacial_dmi_boundary_correction_scalar(
                m0, m1, m2, eff_qx_i, eff_qy_i, missing, h0, h1, h2);
        }
    }

    if (has_rotated_interfacial_dmi) {
        const Scalar eff_qx_r =
            (sizeof(Scalar) == sizeof(double) && ms_field != nullptr)
                ? static_cast<Scalar>((2.0 / (MU0 * ms_i)) * d_rotated_interfacial * inv_2dx_d)
                : qx_r;
        const Scalar eff_qy_r =
            (sizeof(Scalar) == sizeof(double) && ms_field != nullptr)
                ? static_cast<Scalar>((2.0 / (MU0 * ms_i)) * d_rotated_interfacial * inv_2dy_d)
                : qy_r;
        rotated_h0 += eff_qx_r * (mz[xp] - mz[xm]) - eff_qy_r * (my[yp] - my[ym]);
        rotated_h1 += eff_qy_r * (mx[yp] - mx[ym]);
        rotated_h2 -= eff_qx_r * (mx[xp] - mx[xm]);
        add_rotated_interfacial_dmi_boundary_correction_scalar(
            m0, m1, m2, eff_qx_r, eff_qy_r,
            missing,
            rotated_h0, rotated_h1, rotated_h2);
    }

    if (has_bulk_dmi) {
        const Scalar eff_qx_b =
            (sizeof(Scalar) == sizeof(double) && ms_field != nullptr)
                ? static_cast<Scalar>((2.0 / (MU0 * ms_i)) * d_bulk * inv_2dx_d)
                : qx_b;
        const Scalar eff_qy_b =
            (sizeof(Scalar) == sizeof(double) && ms_field != nullptr)
                ? static_cast<Scalar>((2.0 / (MU0 * ms_i)) * d_bulk * inv_2dy_d)
                : qy_b;
        const Scalar eff_qz_b =
            (sizeof(Scalar) == sizeof(double) && ms_field != nullptr)
                ? static_cast<Scalar>((2.0 / (MU0 * ms_i)) * d_bulk * inv_2dz_d)
                : qz_b;
        h0 -= eff_qy_b * (mz[yp] - mz[ym]) - eff_qz_b * (my[zp] - my[zm]);
        h1 -= eff_qz_b * (mx[zp] - mx[zm]) - eff_qx_b * (mz[xp] - mz[xm]);
        h2 -= eff_qx_b * (my[xp] - my[xm]) - eff_qy_b * (mx[yp] - mx[ym]);
        add_bulk_dmi_boundary_correction_scalar(
            m0, m1, m2, eff_qx_b, eff_qy_b, eff_qz_b, missing, h0, h1, h2);
    }

    hx[idx] = h0;
    hy[idx] = h1;
    hz[idx] = h2;
    if (rotated_hx) rotated_hx[idx] = rotated_h0;
    if (rotated_hy) rotated_hy[idx] = rotated_h1;
    if (rotated_hz) rotated_hz[idx] = rotated_h2;
}

// The single-grid rotated-DMI observable has only one logical output field.
// Keep its kernel signature separate from multilayer_dmi_field_kernel: every
// __restrict__ output must be a distinct allocation at launch time.
template <typename Scalar>
__global__ void rotated_interfacial_dmi_field_kernel(
    const Scalar *__restrict__ mx,
    const Scalar *__restrict__ my,
    const Scalar *__restrict__ mz,
    const uint8_t *__restrict__ active_mask,
    Scalar *__restrict__ rotated_hx,
    Scalar *__restrict__ rotated_hy,
    Scalar *__restrict__ rotated_hz,
    uint64_t n,
    uint32_t nx,
    uint32_t ny,
    uint32_t nz,
    int periodic_x,
    int periodic_y,
    int periodic_z,
    double inv_2dx,
    double inv_2dy,
    double inv_2dz,
    double ms_scalar,
    const double *__restrict__ ms_field,
    int has_rotated_interfacial_dmi,
    double dmi_d_rotated_interfacial)
{
    const uint64_t idx = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (idx >= n) return;
    const double ms = ms_field ? ms_field[idx] : ms_scalar;

    if ((active_mask && active_mask[idx] == 0) ||
        ms <= 0.0 ||
        !has_rotated_interfacial_dmi)
    {
        rotated_hx[idx] = static_cast<Scalar>(0);
        rotated_hy[idx] = static_cast<Scalar>(0);
        rotated_hz[idx] = static_cast<Scalar>(0);
        return;
    }

    const uint64_t plane = static_cast<uint64_t>(nx) * ny;
    const uint32_t iz = static_cast<uint32_t>(idx / plane);
    const uint64_t rem = idx - static_cast<uint64_t>(iz) * plane;
    const uint32_t iy = static_cast<uint32_t>(rem / nx);
    const uint32_t ix = static_cast<uint32_t>(rem - static_cast<uint64_t>(iy) * nx);

    uint64_t xm = ix > 0 ? idx - 1 : (periodic_x && nx > 1 ? idx + nx - 1 : idx);
    uint64_t xp = ix + 1 < nx ? idx + 1 : (periodic_x && nx > 1 ? idx - nx + 1 : idx);
    uint64_t ym = iy > 0 ? idx - nx : (periodic_y && ny > 1 ? idx + plane - nx : idx);
    uint64_t yp = iy + 1 < ny ? idx + nx : (periodic_y && ny > 1 ? idx - plane + nx : idx);
    uint64_t zm = iz > 0 ? idx - plane : (periodic_z && nz > 1 ? idx + plane * (nz - 1) : idx);
    uint64_t zp = iz + 1 < nz ? idx + plane : (periodic_z && nz > 1 ? idx - plane * (nz - 1) : idx);

    bool missing_xm = ix == 0 && !periodic_x;
    bool missing_xp = ix + 1 == nx && !periodic_x;
    bool missing_ym = iy == 0 && !periodic_y;
    bool missing_yp = iy + 1 == ny && !periodic_y;
    bool missing_zm = iz == 0 && !periodic_z;
    bool missing_zp = iz + 1 == nz && !periodic_z;

    if (active_mask) {
        missing_xm = missing_xm || active_mask[xm] == 0;
        missing_xp = missing_xp || active_mask[xp] == 0;
        missing_ym = missing_ym || active_mask[ym] == 0;
        missing_yp = missing_yp || active_mask[yp] == 0;
        missing_zm = missing_zm || active_mask[zm] == 0;
        missing_zp = missing_zp || active_mask[zp] == 0;
        if (missing_xm) xm = idx;
        if (missing_xp) xp = idx;
        if (missing_ym) ym = idx;
        if (missing_yp) yp = idx;
        if (missing_zm) zm = idx;
        if (missing_zp) zp = idx;
    }

    const double dmi_pf = 2.0 / (MU0 * ms);
    double h0 = 0.0;
    double h1 = 0.0;
    double h2 = 0.0;
    const DmiMissingFaces missing{
        missing_xp, missing_xm, missing_yp, missing_ym, missing_zp, missing_zm};
    const double dmz_dx =
        (static_cast<double>(mz[xp]) - static_cast<double>(mz[xm])) * inv_2dx;
    const double dmy_dy =
        (static_cast<double>(my[yp]) - static_cast<double>(my[ym])) * inv_2dy;
    const double dmx_dy =
        (static_cast<double>(mx[yp]) - static_cast<double>(mx[ym])) * inv_2dy;
    const double dmx_dx =
        (static_cast<double>(mx[xp]) - static_cast<double>(mx[xm])) * inv_2dx;
    h0 += dmi_pf * dmi_d_rotated_interfacial * (dmz_dx - dmy_dy);
    h1 += dmi_pf * dmi_d_rotated_interfacial * dmx_dy;
    h2 -= dmi_pf * dmi_d_rotated_interfacial * dmx_dx;
    add_rotated_interfacial_dmi_boundary_correction(
        static_cast<double>(mx[idx]),
        static_cast<double>(my[idx]),
        static_cast<double>(mz[idx]),
        dmi_pf,
        dmi_d_rotated_interfacial,
        inv_2dx,
        inv_2dy,
        missing,
        h0,
        h1,
        h2);

    rotated_hx[idx] = static_cast<Scalar>(h0);
    rotated_hy[idx] = static_cast<Scalar>(h1);
    rotated_hz[idx] = static_cast<Scalar>(h2);
}

bool layer_launch_grid(Context &ctx, uint64_t n, const char *operation, int &grid)
{
    const uint64_t blocks = (n + BLOCK_SIZE - 1) / BLOCK_SIZE;
    if (blocks > static_cast<uint64_t>(std::numeric_limits<int>::max())) {
        ctx.last_error = std::string(operation) + ": CUDA grid dimension exceeds int range";
        return false;
    }
    grid = static_cast<int>(blocks);
    return true;
}

template <typename Scalar>
bool launch_multilayer_dmi_field_impl(Context &ctx, const char *operation)
{
    if (!ctx.has_multilayer_plan_v2) {
        ctx.last_error = std::string(operation) + " requires a staged v2 multilayer plan";
        return false;
    }
    const bool active_dmi = ctx.has_interfacial_dmi ||
        ctx.has_rotated_interfacial_dmi || ctx.has_bulk_dmi;
    if (!active_dmi && ctx.multilayer_dmi_zero_fields_valid) {
        ctx.last_error.clear();
        return true;
    }
    // Clear the marker before any launch, including failed refreshes. On an
    // enabled -> disabled transition, run once to erase the previous field.
    ctx.multilayer_dmi_zero_fields_valid = false;
    if (!context_begin_compute_stream_work(ctx, operation)) {
        return false;
    }

    cudaStream_t stream = context_compute_stream(ctx);
    for (DeviceMultilayerLayer &layer : ctx.multilayer_layers) {
        int grid = 0;
        if (!layer_launch_grid(ctx, layer.cell_count, operation, grid)) {
            context_end_compute_stream_work(ctx, operation);
            return false;
        }

        const double ms = layer.material.saturation_magnetisation;
        const int has_valid_ms = ms > 0.0 ? 1 : 0;
        const double dmi_pf = has_valid_ms ? (2.0 / (MU0 * ms)) : 0.0;
        const double inv_2dx = 0.5 / layer.native_grid.dx;
        const double inv_2dy = 0.5 / layer.native_grid.dy;
        const double inv_2dz = 0.5 / layer.native_grid.dz;

        multilayer_dmi_field_kernel<Scalar><<<grid, BLOCK_SIZE, 0, stream>>>(
            static_cast<const Scalar *>(layer.m.x),
            static_cast<const Scalar *>(layer.m.y),
            static_cast<const Scalar *>(layer.m.z),
            layer.active_mask,
            static_cast<Scalar *>(layer.h_dmi.x),
            static_cast<Scalar *>(layer.h_dmi.y),
            static_cast<Scalar *>(layer.h_dmi.z),
            static_cast<Scalar *>(layer.h_rotated_dmi.x),
            static_cast<Scalar *>(layer.h_rotated_dmi.y),
            static_cast<Scalar *>(layer.h_rotated_dmi.z),
            layer.cell_count,
            layer.native_grid.nx,
            layer.native_grid.ny,
            layer.native_grid.nz,
            layer.periodic_x ? 1 : 0,
            layer.periodic_y ? 1 : 0,
            0,
            has_valid_ms,
            ctx.has_interfacial_dmi ? 1 : 0,
            static_cast<Scalar>(dmi_pf * ctx.D_interfacial * inv_2dx),
            static_cast<Scalar>(dmi_pf * ctx.D_interfacial * inv_2dy),
            layer.has_rotated_interfacial_dmi ? 1 : 0,
            static_cast<Scalar>(dmi_pf * layer.D_rotated_interfacial * inv_2dx),
            static_cast<Scalar>(dmi_pf * layer.D_rotated_interfacial * inv_2dy),
            ctx.has_bulk_dmi ? 1 : 0,
            static_cast<Scalar>(dmi_pf * ctx.D_bulk * inv_2dx),
            static_cast<Scalar>(dmi_pf * ctx.D_bulk * inv_2dy),
            static_cast<Scalar>(dmi_pf * ctx.D_bulk * inv_2dz),
            ms,
            sizeof(Scalar) == sizeof(double) ? layer.ms_field : nullptr,
            ctx.D_interfacial,
            layer.D_rotated_interfacial,
            ctx.D_bulk,
            sizeof(Scalar) == sizeof(double)
                ? make_layer_curvilinear_dmi_params(ctx, layer)
                : make_disabled_curvilinear_dmi_params(),
            inv_2dx,
            inv_2dy,
            inv_2dz);
    }

    cudaError_t err = cudaGetLastError();
    if (err != cudaSuccess) {
        set_cuda_error(ctx, operation, err);
        context_end_compute_stream_work(ctx, operation);
        return false;
    }
    if (!context_end_compute_stream_work(ctx, operation)) return false;
    ctx.multilayer_dmi_zero_fields_valid = !active_dmi;
    if (active_dmi) {
        fullmag_fdm_note_operator_device_execution(ctx, FULLMAG_FDM_OPERATOR_DMI);
    }
    return true;
}

template <typename Scalar>
bool launch_rotated_interfacial_dmi_field_impl(Context &ctx, const char *operation)
{
    if (!ctx.has_rotated_interfacial_dmi) {
        // No dormant output allocation is required for an inactive optional
        // observable; callers return a zero host field in this state.
        ctx.last_error.clear();
        return true;
    }
    if (ctx.h_rotated_dmi.x == nullptr || ctx.h_rotated_dmi.y == nullptr ||
        ctx.h_rotated_dmi.z == nullptr) {
        ctx.last_error = std::string(operation) + " rotated DMI workspace is unavailable";
        return false;
    }
    if (!context_begin_compute_stream_work(ctx, operation)) return false;
    int grid = 0;
    if (!layer_launch_grid(ctx, ctx.cell_count, operation, grid)) {
        context_end_compute_stream_work(ctx, operation);
        return false;
    }
    rotated_interfacial_dmi_field_kernel<Scalar><<<grid, BLOCK_SIZE, 0, context_compute_stream(ctx)>>>(
        static_cast<const Scalar *>(ctx.m.x),
        static_cast<const Scalar *>(ctx.m.y),
        static_cast<const Scalar *>(ctx.m.z),
        ctx.active_mask,
        static_cast<Scalar *>(ctx.h_rotated_dmi.x),
        static_cast<Scalar *>(ctx.h_rotated_dmi.y),
        static_cast<Scalar *>(ctx.h_rotated_dmi.z),
        ctx.cell_count,
        ctx.nx, ctx.ny, ctx.nz,
        ctx.periodic_x ? 1 : 0,
        ctx.periodic_y ? 1 : 0,
        ctx.periodic_z ? 1 : 0,
        0.5 / ctx.dx, 0.5 / ctx.dy, 0.5 / ctx.dz,
        ctx.Ms,
        ctx.ms_field,
        ctx.has_rotated_interfacial_dmi ? 1 : 0,
        ctx.D_rotated_interfacial);
    const cudaError_t err = cudaGetLastError();
    if (err != cudaSuccess) {
        set_cuda_error(ctx, operation, err);
        context_end_compute_stream_work(ctx, operation);
        return false;
    }
    return context_end_compute_stream_work(ctx, operation);
}

} // namespace

bool launch_multilayer_dmi_field_fp64(Context &ctx)
{
    return launch_multilayer_dmi_field_impl<double>(ctx, "launch_multilayer_dmi_field_fp64");
}

bool launch_multilayer_dmi_field_fp32(Context &ctx)
{
    return launch_multilayer_dmi_field_impl<float>(ctx, "launch_multilayer_dmi_field_fp32");
}

bool launch_rotated_interfacial_dmi_field_fp64(Context &ctx)
{
    return launch_rotated_interfacial_dmi_field_impl<double>(
        ctx, "launch_rotated_interfacial_dmi_field_fp64");
}

bool launch_rotated_interfacial_dmi_field_fp32(Context &ctx)
{
    return launch_rotated_interfacial_dmi_field_impl<float>(
        ctx, "launch_rotated_interfacial_dmi_field_fp32");
}

} // namespace fdm
} // namespace fullmag
