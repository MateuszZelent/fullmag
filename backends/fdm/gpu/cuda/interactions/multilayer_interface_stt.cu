/*
 * multilayer_interface_stt.cu - Device-resident InterfaceCppSTT Gilbert torque
 * assembly for multilayer MTJ stacks (docs/physics/1020 §2.4-2.5, 0960).
 *
 * Writes direct unconverted Gilbert torque source T_G [s^-1] into layer.t_mtj.
 * The single Gilbert conversion (T_G + alpha * (m x T_G)) / (1 + alpha^2) is
 * applied strictly once inside the LLG RHS kernel.
 */

#include "context.hpp"
#include "multilayer_tunnel_solver.cuh"

#include <cuda_runtime.h>
#include <limits>
#include <string>

namespace fullmag {
namespace fdm {

extern void set_cuda_error(Context &ctx, const char *operation, cudaError_t err);

namespace {

constexpr int STT_BLOCK_SIZE = 256;
constexpr double STT_MU0 = 4.0 * 3.141592653589793238462643383279502884 * 1.0e-7;

__device__ inline double stt_atomicAdd_f64(double *addr, double val) {
#if defined(__CUDA_ARCH__) && (__CUDA_ARCH__ >= 600)
    return atomicAdd(addr, val);
#else
    unsigned long long *uaddr = reinterpret_cast<unsigned long long *>(addr);
    unsigned long long old = *uaddr;
    unsigned long long assumed;
    do {
        assumed = old;
        old = atomicCAS(
            uaddr,
            assumed,
            __double_as_longlong(val + __longlong_as_double(assumed)));
    } while (assumed != old);
    return __longlong_as_double(old);
#endif
}

__global__ void multilayer_interface_stt_kernel(
    TunnelBarrierParamsDevice bp,
    const uint32_t *__restrict__ rl_cells,
    const uint32_t *__restrict__ fl_cells,
    const double *__restrict__ face_areas,
    const double *__restrict__ delta_phi,
    const double *__restrict__ rl_mx,
    const double *__restrict__ rl_my,
    const double *__restrict__ rl_mz,
    const uint8_t *__restrict__ rl_mask,
    const double *__restrict__ fl_mx,
    const double *__restrict__ fl_my,
    const double *__restrict__ fl_mz,
    const uint8_t *__restrict__ fl_mask,
    double fl_pref_base, // (gamma_e_fl / Ms_fl) / vol_fl
    double rl_pref_base, // (gamma_e_rl / Ms_rl) / vol_rl
    const double *__restrict__ fl_ms_field,
    double fl_gamma_e_over_vol,
    const double *__restrict__ rl_ms_field,
    double rl_gamma_e_over_vol,
    double *__restrict__ fl_tx,
    double *__restrict__ fl_ty,
    double *__restrict__ fl_tz,
    double *__restrict__ rl_tx,
    double *__restrict__ rl_ty,
    double *__restrict__ rl_tz)
{
    const uint32_t f = blockIdx.x * blockDim.x + threadIdx.x;
    if (f >= bp.pair_count) return;

    const uint32_t cl = rl_cells[f];
    const uint32_t cu = fl_cells[f];
    if ((rl_mask != nullptr && rl_mask[cl] == 0) ||
        (fl_mask != nullptr && fl_mask[cu] == 0)) {
        return;
    }

    const double v = delta_phi[f];
    const double tau_dl = bp.dl_a1 * v + bp.dl_a2 * v * v;
    const double tau_fl = bp.fl_b0 + bp.fl_b1 * v + bp.fl_b2 * v * v;
    if (tau_dl == 0.0 && tau_fl == 0.0) {
        return;
    }

    const double rl0 = rl_mx[cl];
    const double rl1 = rl_my[cl];
    const double rl2 = rl_mz[cl];
    const double fl0 = fl_mx[cu];
    const double fl1 = fl_my[cu];
    const double fl2 = fl_mz[cu];
    const double area = face_areas[f];

    double fl_pref_cell = fl_pref_base;
    if (fl_ms_field != nullptr) {
        const double ms_fl = fl_ms_field[cu];
        fl_pref_cell = (ms_fl > 0.0 && fl_gamma_e_over_vol > 0.0)
            ? (fl_gamma_e_over_vol / ms_fl)
            : 0.0;
    }
    double rl_pref_cell = rl_pref_base;
    if (rl_ms_field != nullptr) {
        const double ms_rl = rl_ms_field[cl];
        rl_pref_cell = (ms_rl > 0.0 && rl_gamma_e_over_vol > 0.0)
            ? (rl_gamma_e_over_vol / ms_rl)
            : 0.0;
    }

    if (fl_pref_cell > 0.0) {
        // m_fl x m_rl
        const double c0 = fl1 * rl2 - fl2 * rl1;
        const double c1 = fl2 * rl0 - fl0 * rl2;
        const double c2 = fl0 * rl1 - fl1 * rl0;
        // m_fl x (m_fl x m_rl)
        const double d0 = fl1 * c2 - fl2 * c1;
        const double d1 = fl2 * c0 - fl0 * c2;
        const double d2 = fl0 * c1 - fl1 * c0;

        const double pref = fl_pref_cell * area;
        stt_atomicAdd_f64(&fl_tx[cu], pref * (tau_dl * d0 + tau_fl * c0));
        stt_atomicAdd_f64(&fl_ty[cu], pref * (tau_dl * d1 + tau_fl * c1));
        stt_atomicAdd_f64(&fl_tz[cu], pref * (tau_dl * d2 + tau_fl * c2));
    }

    if (bp.reaction_on_reference != 0 && rl_pref_cell > 0.0) {
        // m_rl x m_fl == -(m_fl x m_rl)
        const double r0 = rl1 * fl2 - rl2 * fl1;
        const double r1 = rl2 * fl0 - rl0 * fl2;
        const double r2 = rl0 * fl1 - rl1 * fl0;
        // m_rl x (m_rl x m_fl)
        const double rd0 = rl1 * r2 - rl2 * r1;
        const double rd1 = rl2 * r0 - rl0 * r2;
        const double rd2 = rl0 * r1 - rl1 * r0;

        // +tau_fl guarantees tau_FL^FL + tau_FL^RL == 0 identically.
        const double pref = rl_pref_cell * area;
        stt_atomicAdd_f64(&rl_tx[cl], pref * (-tau_dl * rd0 + tau_fl * r0));
        stt_atomicAdd_f64(&rl_ty[cl], pref * (-tau_dl * rd1 + tau_fl * r1));
        stt_atomicAdd_f64(&rl_tz[cl], pref * (-tau_dl * rd2 + tau_fl * r2));
    }
}

} // namespace

bool launch_multilayer_interface_stt_fp64(Context &ctx) {
    if (ctx.mtj_transport == nullptr || !ctx.mtj_transport->any_stt) {
        return true;
    }
    if (ctx.precision != FULLMAG_FDM_PRECISION_DOUBLE) {
        ctx.last_error = "launch_multilayer_interface_stt_fp64 requires FP64 precision";
        return false;
    }
    if (!context_begin_compute_stream_work(ctx, "launch_multilayer_interface_stt_fp64")) {
        return false;
    }

    const cudaStream_t stream = context_compute_stream(ctx);
    for (DeviceMultilayerLayer &layer : ctx.multilayer_layers) {
        if (layer.t_mtj.x == nullptr || layer.t_mtj.y == nullptr || layer.t_mtj.z == nullptr) {
            continue;
        }
        const size_t bytes = static_cast<size_t>(layer.cell_count) * sizeof(double);
        cudaMemsetAsync(layer.t_mtj.x, 0, bytes, stream);
        cudaMemsetAsync(layer.t_mtj.y, 0, bytes, stream);
        cudaMemsetAsync(layer.t_mtj.z, 0, bytes, stream);
    }

    const MultilayerMtjTransportState &tr = *ctx.mtj_transport;
    for (const TunnelBarrierRuntime &b : tr.barriers) {
        if (b.params.enable_stt == 0 || b.params.pair_count == 0) {
            continue;
        }
        if (b.lower_mag_layer >= ctx.multilayer_layers.size() ||
            b.upper_mag_layer >= ctx.multilayer_layers.size() ||
            b.lower_mag_layer == b.upper_mag_layer) {
            continue;
        }
        DeviceMultilayerLayer &rl = ctx.multilayer_layers[b.lower_mag_layer];
        DeviceMultilayerLayer &fl = ctx.multilayer_layers[b.upper_mag_layer];
        const double fl_vol = fl.native_grid.dx * fl.native_grid.dy * fl.native_grid.dz;
        const double rl_vol = rl.native_grid.dx * rl.native_grid.dy * rl.native_grid.dz;
        const double fl_gamma_e = fl.material.gyromagnetic_ratio / STT_MU0;
        const double rl_gamma_e = rl.material.gyromagnetic_ratio / STT_MU0;
        const double fl_gamma_e_over_vol = fl_vol > 0.0 ? (fl_gamma_e / fl_vol) : 0.0;
        const double rl_gamma_e_over_vol = rl_vol > 0.0 ? (rl_gamma_e / rl_vol) : 0.0;
        const double fl_pref_base = (fl.material.saturation_magnetisation > 0.0 && fl_vol > 0.0)
            ? (fl_gamma_e_over_vol / fl.material.saturation_magnetisation)
            : 0.0;
        const double rl_pref_base = (rl.material.saturation_magnetisation > 0.0 && rl_vol > 0.0)
            ? (rl_gamma_e_over_vol / rl.material.saturation_magnetisation)
            : 0.0;

        const uint64_t blocks = (b.params.pair_count + STT_BLOCK_SIZE - 1) / STT_BLOCK_SIZE;
        if (blocks > static_cast<uint64_t>(std::numeric_limits<int>::max())) {
            ctx.last_error = "launch_multilayer_interface_stt_fp64: grid exceeds int range";
            context_end_compute_stream_work(ctx, "launch_multilayer_interface_stt_fp64");
            return false;
        }

        multilayer_interface_stt_kernel<<<static_cast<int>(blocks), STT_BLOCK_SIZE, 0, stream>>>(
            b.params,
            b.d_lower_local_cells,
            b.d_upper_local_cells,
            b.d_face_areas,
            b.d_delta_phi,
            static_cast<const double *>(rl.m.x),
            static_cast<const double *>(rl.m.y),
            static_cast<const double *>(rl.m.z),
            rl.active_mask,
            static_cast<const double *>(fl.m.x),
            static_cast<const double *>(fl.m.y),
            static_cast<const double *>(fl.m.z),
            fl.active_mask,
            fl_pref_base,
            rl_pref_base,
            fl.ms_field,
            fl_gamma_e_over_vol,
            rl.ms_field,
            rl_gamma_e_over_vol,
            static_cast<double *>(fl.t_mtj.x),
            static_cast<double *>(fl.t_mtj.y),
            static_cast<double *>(fl.t_mtj.z),
            static_cast<double *>(rl.t_mtj.x),
            static_cast<double *>(rl.t_mtj.y),
            static_cast<double *>(rl.t_mtj.z));
    }

    const cudaError_t err = cudaGetLastError();
    if (err != cudaSuccess) {
        set_cuda_error(ctx, "launch_multilayer_interface_stt_fp64", err);
        context_end_compute_stream_work(ctx, "launch_multilayer_interface_stt_fp64");
        return false;
    }
    if (!context_end_compute_stream_work(ctx, "launch_multilayer_interface_stt_fp64")) {
        return false;
    }
    fullmag_fdm_note_operator_device_execution(ctx, FULLMAG_FDM_OPERATOR_SLONCZEWSKI_STT);
    return true;
}

} // namespace fdm
} // namespace fullmag
