#include "prescribed_mel.cuh"
/*
 * multilayer_effective_field.cu - Effective field assembly for staged FDM v2 layers.
 *
 * This owner assembles per-layer H_EFF from already-owned staged local fields.
 * The output uses the layer tmp scratch buffer, matching the single-grid
 * backend pattern where H_EFF is an observable scratch field, not persistent
 * solver state.
 */

#include "context.hpp"
#include "../elastodynamics/elastodynamics_gpu.hpp"

#include <cuda_runtime.h>
#include <limits>
#include <string>

namespace fullmag {
namespace fdm {

extern void set_cuda_error(Context &ctx, const char *operation, cudaError_t err);

namespace {

constexpr int BLOCK_SIZE = 256;

template <typename Scalar>
__global__ void multilayer_effective_field_kernel(
    const Scalar *__restrict__ h_ex_x,
    const Scalar *__restrict__ h_ex_y,
    const Scalar *__restrict__ h_ex_z,
    const Scalar *__restrict__ h_demag_x,
    const Scalar *__restrict__ h_demag_y,
    const Scalar *__restrict__ h_demag_z,
    const Scalar *__restrict__ h_dmi_x,
    const Scalar *__restrict__ h_dmi_y,
    const Scalar *__restrict__ h_dmi_z,
    const Scalar *__restrict__ h_rotated_dmi_x,
    const Scalar *__restrict__ h_rotated_dmi_y,
    const Scalar *__restrict__ h_rotated_dmi_z,
    const Scalar *__restrict__ h_ani_x,
    const Scalar *__restrict__ h_ani_y,
    const Scalar *__restrict__ h_ani_z,
    DevicePrescribedMagneticEnergy prescribed, const Scalar *mx, const Scalar *my, const Scalar *mz,
    double ms,
    const double *__restrict__ ms_field,
    const Scalar *__restrict__ h_mel_x,
    const Scalar *__restrict__ h_mel_y,
    const Scalar *__restrict__ h_mel_z,
    const Scalar *__restrict__ h_mtj_x,
    const Scalar *__restrict__ h_mtj_y,
    const Scalar *__restrict__ h_mtj_z,
    const Scalar *__restrict__ h_oe_x,
    const Scalar *__restrict__ h_oe_y,
    const Scalar *__restrict__ h_oe_z,
    const uint8_t *__restrict__ active_mask,
    Scalar *__restrict__ h_eff_x,
    Scalar *__restrict__ h_eff_y,
    Scalar *__restrict__ h_eff_z,
    uint64_t n,
    int has_external_field,
    Scalar h_ext_x,
    Scalar h_ext_y,
    Scalar h_ext_z)
{
    const uint64_t idx = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (idx >= n) return;

    if (active_mask && active_mask[idx] == 0) {
        h_eff_x[idx] = static_cast<Scalar>(0);
        h_eff_y[idx] = static_cast<Scalar>(0);
        h_eff_z[idx] = static_cast<Scalar>(0);
        return;
    }

    Scalar hx = h_ex_x[idx] +
                h_demag_x[idx] +
                h_dmi_x[idx] +
                (h_rotated_dmi_x != nullptr ? h_rotated_dmi_x[idx] : static_cast<Scalar>(0)) +
                h_ani_x[idx] +
                (h_mel_x != nullptr ? h_mel_x[idx] : static_cast<Scalar>(0)) +
                (h_mtj_x != nullptr ? h_mtj_x[idx] : static_cast<Scalar>(0)) +
                (h_oe_x != nullptr ? h_oe_x[idx] : static_cast<Scalar>(0));
    Scalar hy = h_ex_y[idx] +
                h_demag_y[idx] +
                h_dmi_y[idx] +
                (h_rotated_dmi_y != nullptr ? h_rotated_dmi_y[idx] : static_cast<Scalar>(0)) +
                h_ani_y[idx] +
                (h_mel_y != nullptr ? h_mel_y[idx] : static_cast<Scalar>(0)) +
                (h_mtj_y != nullptr ? h_mtj_y[idx] : static_cast<Scalar>(0)) +
                (h_oe_y != nullptr ? h_oe_y[idx] : static_cast<Scalar>(0));
    Scalar hz = h_ex_z[idx] +
                h_demag_z[idx] +
                h_dmi_z[idx] +
                (h_rotated_dmi_z != nullptr ? h_rotated_dmi_z[idx] : static_cast<Scalar>(0)) +
                h_ani_z[idx] +
                (h_mel_z != nullptr ? h_mel_z[idx] : static_cast<Scalar>(0)) +
                (h_mtj_z != nullptr ? h_mtj_z[idx] : static_cast<Scalar>(0)) +
                (h_oe_z != nullptr ? h_oe_z[idx] : static_cast<Scalar>(0));

    if (prescribed.coefficients) {
        const double ms_i =
            (sizeof(Scalar) == sizeof(double) && ms_field != nullptr) ? ms_field[idx] : ms;
        add_prescribed_mel_field(prescribed, idx, mx[idx], my[idx], mz[idx], ms_i, hx, hy, hz);
    }
    if (has_external_field) {
        hx += h_ext_x;
        hy += h_ext_y;
        hz += h_ext_z;
    }

    h_eff_x[idx] = hx;
    h_eff_y[idx] = hy;
    h_eff_z[idx] = hz;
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
bool launch_multilayer_effective_field_impl(Context &ctx, const char *operation)
{
    if (!ctx.has_multilayer_plan_v2) {
        ctx.last_error = std::string(operation) + " requires a staged v2 multilayer plan";
        return false;
    }
    if (!context_begin_compute_stream_work(ctx, operation)) {
        return false;
    }

    cudaStream_t stream = context_compute_stream(ctx);
    if (ctx.elasto_ws != nullptr) {
        if (ctx.elasto_ws->mode == FULLMAG_FDM_MECH_MODE_QUASISTATIC) {
            if (!elastodynamics::elasto_solve_quasistatic(ctx, ctx.current_time, true, stream)) {
                context_end_compute_stream_work(ctx, operation);
                return false;
            }
        } else {
            if (!elastodynamics::elasto_push_multilayer_m_to_mech(
                    ctx, ctx.elasto_ws->d_cell_m_mech, stream) ||
                !elastodynamics::elasto_compute_h_mel_and_energies(
                    ctx, ctx.current_time, true, stream)) {
                context_end_compute_stream_work(ctx, operation);
                return false;
            }
        }
    }
    for (size_t li = 0; li < ctx.multilayer_layers.size(); ++li) {
        DeviceMultilayerLayer &layer = ctx.multilayer_layers[li];
        int grid = 0;
        if (!layer_launch_grid(ctx, layer.cell_count, operation, grid)) {
            context_end_compute_stream_work(ctx, operation);
            return false;
        }
        const Scalar *h_mel_x = nullptr;
        const Scalar *h_mel_y = nullptr;
        const Scalar *h_mel_z = nullptr;
        if (ctx.elasto_ws != nullptr && li < ctx.elasto_ws->d_layer_h_mel_x.size()) {
            h_mel_x = static_cast<const Scalar *>(ctx.elasto_ws->d_layer_h_mel_x[li]);
            h_mel_y = static_cast<const Scalar *>(ctx.elasto_ws->d_layer_h_mel_y[li]);
            h_mel_z = static_cast<const Scalar *>(ctx.elasto_ws->d_layer_h_mel_z[li]);
        }

        multilayer_effective_field_kernel<Scalar><<<grid, BLOCK_SIZE, 0, stream>>>(
            static_cast<const Scalar *>(layer.h_ex.x),
            static_cast<const Scalar *>(layer.h_ex.y),
            static_cast<const Scalar *>(layer.h_ex.z),
            static_cast<const Scalar *>(layer.h_demag.x),
            static_cast<const Scalar *>(layer.h_demag.y),
            static_cast<const Scalar *>(layer.h_demag.z),
            static_cast<const Scalar *>(layer.h_dmi.x),
            static_cast<const Scalar *>(layer.h_dmi.y),
            static_cast<const Scalar *>(layer.h_dmi.z),
            static_cast<const Scalar *>(layer.h_rotated_dmi.x),
            static_cast<const Scalar *>(layer.h_rotated_dmi.y),
            static_cast<const Scalar *>(layer.h_rotated_dmi.z),
            static_cast<const Scalar *>(layer.h_ani.x),
            static_cast<const Scalar *>(layer.h_ani.y),
            static_cast<const Scalar *>(layer.h_ani.z),
            layer.prescribed_mel, static_cast<const Scalar *>(layer.m.x),
            static_cast<const Scalar *>(layer.m.y), static_cast<const Scalar *>(layer.m.z),
            layer.material.saturation_magnetisation,
            sizeof(Scalar) == sizeof(double) ? layer.ms_field : nullptr,
            h_mel_x,
            h_mel_y,
            h_mel_z,
            ctx.has_multilayer_mtj ? static_cast<const Scalar *>(layer.h_mtj.x) : nullptr,
            ctx.has_multilayer_mtj ? static_cast<const Scalar *>(layer.h_mtj.y) : nullptr,
            ctx.has_multilayer_mtj ? static_cast<const Scalar *>(layer.h_mtj.z) : nullptr,
            ctx.mtj_oersted != nullptr ? static_cast<const Scalar *>(layer.h_oersted.x) : nullptr,
            ctx.mtj_oersted != nullptr ? static_cast<const Scalar *>(layer.h_oersted.y) : nullptr,
            ctx.mtj_oersted != nullptr ? static_cast<const Scalar *>(layer.h_oersted.z) : nullptr,
            layer.active_mask,
            static_cast<Scalar *>(layer.tmp.x),
            static_cast<Scalar *>(layer.tmp.y),
            static_cast<Scalar *>(layer.tmp.z),
            layer.cell_count,
            ctx.has_external_field ? 1 : 0,
            static_cast<Scalar>(ctx.external_field[0]),
            static_cast<Scalar>(ctx.external_field[1]),
            static_cast<Scalar>(ctx.external_field[2]));
    }

    cudaError_t err = cudaGetLastError();
    if (err != cudaSuccess) {
        set_cuda_error(ctx, operation, err);
        context_end_compute_stream_work(ctx, operation);
        return false;
    }
    if (!context_end_compute_stream_work(ctx, operation)) return false;
    fullmag_fdm_note_operator_device_execution(
        ctx, FULLMAG_FDM_OPERATOR_MULTILAYER_INTERACTIONS);
    if (ctx.elasto_ws != nullptr || ctx.has_magnetoelastic) {
        fullmag_fdm_note_operator_device_execution(ctx, FULLMAG_FDM_OPERATOR_MAGNETOELASTIC);
    }
    if (ctx.has_external_field) {
        fullmag_fdm_note_operator_device_execution(
            ctx, FULLMAG_FDM_OPERATOR_EXTERNAL_FIELD);
    }
    if (ctx.has_active_mask || ctx.has_frozen_mask || ctx.has_region_mask) {
        fullmag_fdm_note_operator_device_execution(ctx, FULLMAG_FDM_OPERATOR_MASKS);
    }
    return true;
}

} // namespace

bool launch_multilayer_effective_field_fp64(Context &ctx)
{
    return launch_multilayer_effective_field_impl<double>(
        ctx,
        "launch_multilayer_effective_field_fp64");
}

bool launch_multilayer_effective_field_fp32(Context &ctx)
{
    return launch_multilayer_effective_field_impl<float>(
        ctx,
        "launch_multilayer_effective_field_fp32");
}

} // namespace fdm
} // namespace fullmag
