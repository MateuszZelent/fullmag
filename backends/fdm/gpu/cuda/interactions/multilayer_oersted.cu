/*
 * multilayer_oersted.cu - Device-resident variable-dz 2D-XY batched cuFFT
 * Biot-Savart pillar Oersted solver with semi-infinite vertical terminal lead
 * closure and 0950 elevated field-line superposition (1020 §2.8, 1030 §2.6).
 *
 * Strictly non-variational: writes ONLY into layer.h_oersted and NEVER enters
 * conservative energy totals E_total.
 */

#include "context.hpp"
#include "multilayer_tunnel_solver.cuh"

#include <cuda_runtime.h>
#include <cufft.h>
#include <algorithm>
#include <cmath>
#include <cstring>
#include <limits>
#include <string>
#include <vector>

namespace fullmag {
namespace fdm {

extern void set_cuda_error(Context &ctx, const char *operation, cudaError_t err);
extern void set_cufft_error(Context &ctx, const char *operation, cufftResult err);

struct MultilayerMtjOerstedState {
    bool pillar_oersted_enabled = false;
    uint32_t lead_closure = FULLMAG_MTJ_OERSTED_LEAD_CLOSURE_NONE;

    uint32_t nx = 0;
    uint32_t ny = 0;
    uint32_t fft_nx = 0;
    uint32_t fft_ny = 0;
    uint32_t fft_half_nx = 0;
    uint64_t fft_half_plane = 0;
    uint64_t fft_real_plane_stride = 0; // 2 * fft_half_plane doubles

    uint32_t total_cond_planes = 0;
    uint32_t total_mag_planes = 0;
    std::vector<uint32_t> mag_layer_plane_offsets;

    cufftHandle fft_plan_fwd = 0;
    cufftHandle fft_plan_inv = 0;
    bool fft_plan_fwd_valid = false;
    bool fft_plan_inv_valid = false;
    void *d_fft_work_area = nullptr;
    size_t fft_work_area_bytes = 0;

    // Batched 2D in-place D2Z / Z2D buffers:
    // layout: [plane][component (0=x,1=y,2=z)][fft_half_plane] (complex)
    // and as real: [plane][component][py][2*fft_half_nx]
    cufftDoubleComplex *d_src_fft = nullptr;
    cufftDoubleComplex *d_dst_fft = nullptr;

    // Flat device tables of volume kernel pairs (sorted by dst_plane -> CSR-like ranges).
    uint32_t *d_dst_vol_offsets = nullptr;   // len = total_mag_planes + 1
    uint32_t *d_vol_src_planes = nullptr;    // len = vol_pair_count
    cufftDoubleComplex *d_vol_gx = nullptr;  // len = vol_pair_count * fft_half_plane
    cufftDoubleComplex *d_vol_gy = nullptr;
    cufftDoubleComplex *d_vol_gz = nullptr;
    uint64_t vol_pair_count = 0;

    // Flat device tables of 2D semi-infinite lead closure pairs per dst_plane.
    uint32_t *d_dst_lead_offsets = nullptr;  // len = total_mag_planes + 1
    uint32_t *d_lead_src_planes = nullptr;   // len = lead_pair_count
    cufftDoubleComplex *d_lead_gx = nullptr; // len = lead_pair_count * fft_half_plane
    cufftDoubleComplex *d_lead_gy = nullptr;
    uint64_t lead_pair_count = 0;

    // Per-magnetic-layer static elevated field-line basis h_FL(r) [m^-1] (SoA).
    std::vector<DeviceVectorField> field_line_basis;
};

namespace {

constexpr int OE_BLOCK_SIZE = 256;

template <typename T>
static bool alloc_oe_dev(Context &ctx, T *&ptr, size_t count, const char *label) {
    ptr = nullptr;
    if (count == 0) return true;
    const cudaError_t err = context_gpu_workspace_cuda_malloc(ctx, &ptr, count * sizeof(T));
    if (err != cudaSuccess) {
        set_cuda_error(ctx, label, err);
        ptr = nullptr;
        return false;
    }
    return true;
}

template <typename T>
static void free_oe_dev(Context &ctx, T *&ptr) {
    if (ptr != nullptr) {
        context_gpu_workspace_cuda_free(ctx, ptr);
        ptr = nullptr;
    }
}

static bool extract_half_spectrum_2d(
    const fullmag_mtj_complex64_v1 *src,
    uint32_t fft_nx,
    uint32_t fft_ny,
    uint64_t src_len,
    cufftDoubleComplex *dst_half)
{
    const uint32_t half_nx = fft_nx / 2u + 1u;
    const uint64_t full_len = static_cast<uint64_t>(fft_nx) * fft_ny;
    const uint64_t half_len = static_cast<uint64_t>(half_nx) * fft_ny;
    if (src == nullptr) {
        std::memset(dst_half, 0, static_cast<size_t>(half_len) * sizeof(cufftDoubleComplex));
        return true;
    }
    if (src_len == half_len) {
        for (uint64_t i = 0; i < half_len; ++i) {
            if (!std::isfinite(src[i].re) || !std::isfinite(src[i].im)) return false;
            dst_half[i].x = src[i].re;
            dst_half[i].y = src[i].im;
        }
        return true;
    }
    if (src_len == full_len) {
        for (uint32_t y = 0; y < fft_ny; ++y) {
            const uint64_t srow = static_cast<uint64_t>(y) * fft_nx;
            const uint64_t drow = static_cast<uint64_t>(y) * half_nx;
            for (uint32_t x = 0; x < half_nx; ++x) {
                const fullmag_mtj_complex64_v1 c = src[srow + x];
                if (!std::isfinite(c.re) || !std::isfinite(c.im)) return false;
                dst_half[drow + x].x = c.re;
                dst_half[drow + x].y = c.im;
            }
        }
        return true;
    }
    return false;
}

__device__ inline cufftDoubleComplex cmul(cufftDoubleComplex a, cufftDoubleComplex b) {
    return make_cuDoubleComplex(a.x * b.x - a.y * b.y, a.x * b.y + a.y * b.x);
}

__device__ inline cufftDoubleComplex cadd(cufftDoubleComplex a, cufftDoubleComplex b) {
    return make_cuDoubleComplex(a.x + b.x, a.y + b.y);
}

__device__ inline cufftDoubleComplex csub(cufftDoubleComplex a, cufftDoubleComplex b) {
    return make_cuDoubleComplex(a.x - b.x, a.y - b.y);
}

/// Pack stacked conducting J_c(x, y, z) into zero-padded 2D batched D2Z real buffer.
__global__ void pack_cond_jc_to_fft_kernel(
    uint32_t nx,
    uint32_t ny,
    uint32_t nz_total,
    uint32_t fft_half_nx,
    uint64_t fft_real_plane_stride,
    const uint8_t *__restrict__ active,
    const double *__restrict__ jc_x,
    const double *__restrict__ jc_y,
    const double *__restrict__ jc_z,
    double *__restrict__ dst_real)
{
    const uint64_t nxy = static_cast<uint64_t>(nx) * ny;
    const uint64_t total = nxy * nz_total;
    const uint64_t gid = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (gid >= total) return;
    if (active != nullptr && active[gid] == 0) return;

    const uint32_t plane = static_cast<uint32_t>(gid / nxy);
    const uint64_t rem = gid - static_cast<uint64_t>(plane) * nxy;
    const uint32_t iy = static_cast<uint32_t>(rem / nx);
    const uint32_t ix = static_cast<uint32_t>(rem - static_cast<uint64_t>(iy) * nx);

    const uint64_t pitch_x = static_cast<uint64_t>(2u * fft_half_nx);
    const uint64_t dst_xy = static_cast<uint64_t>(iy) * pitch_x + ix;
    const uint64_t base_plane = static_cast<uint64_t>(plane) * 3u * fft_real_plane_stride;

    dst_real[base_plane + 0u * fft_real_plane_stride + dst_xy] = jc_x[gid];
    dst_real[base_plane + 1u * fft_real_plane_stride + dst_xy] = jc_y[gid];
    dst_real[base_plane + 2u * fft_real_plane_stride + dst_xy] = jc_z[gid];
}

/// Spectral Biot-Savart cross-product convolution H_hat = sum_src (J_hat x G_hat)
/// plus 2D semi-infinite vertical lead closure (0, 0, J_z_hat) x (G_lead_x, G_lead_y, 0).
__global__ void oersted_spectral_convolve_kernel(
    uint32_t total_mag_planes,
    uint64_t fft_half_plane,
    const cufftDoubleComplex *__restrict__ src_fft,
    const uint32_t *__restrict__ dst_vol_offsets,
    const uint32_t *__restrict__ vol_src_planes,
    const cufftDoubleComplex *__restrict__ vol_gx,
    const cufftDoubleComplex *__restrict__ vol_gy,
    const cufftDoubleComplex *__restrict__ vol_gz,
    const uint32_t *__restrict__ dst_lead_offsets,
    const uint32_t *__restrict__ lead_src_planes,
    const cufftDoubleComplex *__restrict__ lead_gx,
    const cufftDoubleComplex *__restrict__ lead_gy,
    cufftDoubleComplex *__restrict__ dst_fft)
{
    const uint64_t total_work = static_cast<uint64_t>(total_mag_planes) * fft_half_plane;
    const uint64_t idx = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (idx >= total_work) return;

    const uint32_t dst_plane = static_cast<uint32_t>(idx / fft_half_plane);
    const uint64_t freq = idx - static_cast<uint64_t>(dst_plane) * fft_half_plane;

    cufftDoubleComplex hx = make_cuDoubleComplex(0.0, 0.0);
    cufftDoubleComplex hy = make_cuDoubleComplex(0.0, 0.0);
    cufftDoubleComplex hz = make_cuDoubleComplex(0.0, 0.0);

    if (dst_vol_offsets != nullptr) {
        const uint32_t begin = dst_vol_offsets[dst_plane];
        const uint32_t end = dst_vol_offsets[dst_plane + 1];
        for (uint32_t p = begin; p < end; ++p) {
            const uint32_t sp = vol_src_planes[p];
            const uint64_t sbase = static_cast<uint64_t>(sp) * 3u * fft_half_plane + freq;
            const cufftDoubleComplex jx = src_fft[sbase];
            const cufftDoubleComplex jy = src_fft[sbase + fft_half_plane];
            const cufftDoubleComplex jz = src_fft[sbase + 2u * fft_half_plane];

            const uint64_t kidx = static_cast<uint64_t>(p) * fft_half_plane + freq;
            const cufftDoubleComplex gx = vol_gx[kidx];
            const cufftDoubleComplex gy = vol_gy[kidx];
            const cufftDoubleComplex gz = vol_gz[kidx];

            // H = J x G
            hx = cadd(hx, csub(cmul(jy, gz), cmul(jz, gy)));
            hy = cadd(hy, csub(cmul(jz, gx), cmul(jx, gz)));
            hz = cadd(hz, csub(cmul(jx, gy), cmul(jy, gx)));
        }
    }

    if (dst_lead_offsets != nullptr) {
        const uint32_t lbegin = dst_lead_offsets[dst_plane];
        const uint32_t lend = dst_lead_offsets[dst_plane + 1];
        for (uint32_t p = lbegin; p < lend; ++p) {
            const uint32_t sp = lead_src_planes[p];
            const uint64_t sbase = static_cast<uint64_t>(sp) * 3u * fft_half_plane + freq;
            const cufftDoubleComplex jz = src_fft[sbase + 2u * fft_half_plane];
            const uint64_t kidx = static_cast<uint64_t>(p) * fft_half_plane + freq;
            const cufftDoubleComplex gx = lead_gx[kidx];
            const cufftDoubleComplex gy = lead_gy[kidx];
            // (0, 0, J_z) x (G_x, G_y, 0) = (-J_z * G_y, +J_z * G_x, 0)
            hx = csub(hx, cmul(jz, gy));
            hy = cadd(hy, cmul(jz, gx));
        }
    }

    const uint64_t dbase = static_cast<uint64_t>(dst_plane) * 3u * fft_half_plane + freq;
    dst_fft[dbase] = hx;
    dst_fft[dbase + fft_half_plane] = hy;
    dst_fft[dbase + 2u * fft_half_plane] = hz;
}

/// Crop inverse 2D FFT planes into layer.h_oersted, scale by 1/(fft_nx*fft_ny),
/// mask inactive cells, and superpose I_FL(t) * h_FL(r) on device.
__global__ void unpack_oersted_and_superpose_fl_kernel(
    uint32_t nx,
    uint32_t ny,
    uint32_t nz,
    uint32_t plane_offset,
    uint32_t fft_half_nx,
    uint64_t fft_real_plane_stride,
    double inv_fft_scale,
    const double *__restrict__ dst_real, // nullable if pillar Oersted disabled
    const uint8_t *__restrict__ active_mask,
    const double *__restrict__ fl_bx,
    const double *__restrict__ fl_by,
    const double *__restrict__ fl_bz,
    const mtj_circuit::CircuitRuntimePod *__restrict__ circ_rt,
    double *__restrict__ hoe_x,
    double *__restrict__ hoe_y,
    double *__restrict__ hoe_z)
{
    const uint64_t nxy = static_cast<uint64_t>(nx) * ny;
    const uint64_t total = nxy * nz;
    const uint64_t cell = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (cell >= total) return;

    if (active_mask != nullptr && active_mask[cell] == 0) {
        hoe_x[cell] = 0.0;
        hoe_y[cell] = 0.0;
        hoe_z[cell] = 0.0;
        return;
    }

    double hx = 0.0;
    double hy = 0.0;
    double hz = 0.0;
    if (dst_real != nullptr) {
        const uint32_t iz = static_cast<uint32_t>(cell / nxy);
        const uint64_t rem = cell - static_cast<uint64_t>(iz) * nxy;
        const uint32_t iy = static_cast<uint32_t>(rem / nx);
        const uint32_t ix = static_cast<uint32_t>(rem - static_cast<uint64_t>(iy) * nx);
        const uint32_t plane = plane_offset + iz;
        const uint64_t pitch_x = static_cast<uint64_t>(2u * fft_half_nx);
        const uint64_t src_xy = static_cast<uint64_t>(iy) * pitch_x + ix;
        const uint64_t base_plane = static_cast<uint64_t>(plane) * 3u * fft_real_plane_stride;
        hx = dst_real[base_plane + 0u * fft_real_plane_stride + src_xy] * inv_fft_scale;
        hy = dst_real[base_plane + 1u * fft_real_plane_stride + src_xy] * inv_fft_scale;
        hz = dst_real[base_plane + 2u * fft_real_plane_stride + src_xy] * inv_fft_scale;
    }

    if (fl_bx != nullptr && circ_rt != nullptr) {
        const double i_fl = circ_rt->stage.i_field_line_a;
        if (i_fl != 0.0) {
            hx += i_fl * fl_bx[cell];
            hy += i_fl * fl_by[cell];
            hz += i_fl * fl_bz[cell];
        }
    }

    hoe_x[cell] = hx;
    hoe_y[cell] = hy;
    hoe_z[cell] = hz;
}

} // namespace

void context_destroy_multilayer_mtj_oersted(Context &ctx) {
    if (ctx.mtj_oersted == nullptr) {
        return;
    }
    MultilayerMtjOerstedState *oe = ctx.mtj_oersted;
    if (oe->fft_plan_fwd_valid) {
        cufftDestroy(oe->fft_plan_fwd);
        oe->fft_plan_fwd_valid = false;
    }
    if (oe->fft_plan_inv_valid) {
        cufftDestroy(oe->fft_plan_inv);
        oe->fft_plan_inv_valid = false;
    }
    free_oe_dev(ctx, oe->d_fft_work_area);
    free_oe_dev(ctx, oe->d_src_fft);
    free_oe_dev(ctx, oe->d_dst_fft);
    free_oe_dev(ctx, oe->d_dst_vol_offsets);
    free_oe_dev(ctx, oe->d_vol_src_planes);
    free_oe_dev(ctx, oe->d_vol_gx);
    free_oe_dev(ctx, oe->d_vol_gy);
    free_oe_dev(ctx, oe->d_vol_gz);
    free_oe_dev(ctx, oe->d_dst_lead_offsets);
    free_oe_dev(ctx, oe->d_lead_src_planes);
    free_oe_dev(ctx, oe->d_lead_gx);
    free_oe_dev(ctx, oe->d_lead_gy);
    for (DeviceVectorField &basis : oe->field_line_basis) {
        free_oe_dev(ctx, basis.x);
        free_oe_dev(ctx, basis.y);
        free_oe_dev(ctx, basis.z);
    }
    delete oe;
    ctx.mtj_oersted = nullptr;
}

bool context_configure_multilayer_mtj_oersted_v1(
    Context &ctx,
    const fullmag_fdm_mtj_transport_stack_desc_v1 &desc)
{
    context_destroy_multilayer_mtj_oersted(ctx);
    if (ctx.mtj_transport == nullptr) {
        ctx.last_error = "mtj_oersted requires configured mtj_transport";
        return false;
    }

    const MultilayerMtjTransportState &tr = *ctx.mtj_transport;
    const uint32_t mag_layer_count = static_cast<uint32_t>(ctx.multilayer_layers.size());
    auto *oe = new MultilayerMtjOerstedState();
    ctx.mtj_oersted = oe;

    auto fail = [&]() {
        context_destroy_multilayer_mtj_oersted(ctx);
        return false;
    };

    oe->nx = tr.nx;
    oe->ny = tr.ny;
    oe->total_cond_planes = tr.nz_total;
    oe->lead_closure = desc.oersted_lead_closure;
    oe->mag_layer_plane_offsets.resize(mag_layer_count, 0u);
    uint32_t mag_z_cursor = 0;
    for (uint32_t li = 0; li < mag_layer_count; ++li) {
        oe->mag_layer_plane_offsets[li] = mag_z_cursor;
        mag_z_cursor += ctx.multilayer_layers[li].native_grid.nz;
    }
    oe->total_mag_planes = mag_z_cursor;
    oe->field_line_basis.resize(mag_layer_count);

    // 1. Upload optional per-magnetic-layer static elevated field-line basis h_FL(r) [m^-1].
    if (desc.field_line_basis_xyz_per_mag_layer != nullptr &&
        desc.field_line_basis_layer_count > 0) {
        if (desc.field_line_basis_layer_count != mag_layer_count) {
            ctx.last_error = "mtj_oersted field_line_basis_layer_count must equal multilayer layer_count";
            return fail();
        }
        for (uint32_t li = 0; li < mag_layer_count; ++li) {
            const double *aos = desc.field_line_basis_xyz_per_mag_layer[li];
            if (aos == nullptr) continue;
            const uint64_t n = ctx.multilayer_layers[li].cell_count;
            std::vector<double> bx(static_cast<size_t>(n));
            std::vector<double> by(static_cast<size_t>(n));
            std::vector<double> bz(static_cast<size_t>(n));
            for (uint64_t i = 0; i < n; ++i) {
                bx[static_cast<size_t>(i)] = aos[3 * i + 0];
                by[static_cast<size_t>(i)] = aos[3 * i + 1];
                bz[static_cast<size_t>(i)] = aos[3 * i + 2];
                if (!std::isfinite(bx[static_cast<size_t>(i)]) ||
                    !std::isfinite(by[static_cast<size_t>(i)]) ||
                    !std::isfinite(bz[static_cast<size_t>(i)])) {
                    ctx.last_error = "mtj_oersted field_line_basis contains non-finite value";
                    return fail();
                }
            }
            DeviceVectorField &dst = oe->field_line_basis[li];
            if (!alloc_oe_dev(ctx, reinterpret_cast<double *&>(dst.x), static_cast<size_t>(n), "mtj_fl_bx") ||
                !alloc_oe_dev(ctx, reinterpret_cast<double *&>(dst.y), static_cast<size_t>(n), "mtj_fl_by") ||
                !alloc_oe_dev(ctx, reinterpret_cast<double *&>(dst.z), static_cast<size_t>(n), "mtj_fl_bz")) {
                return fail();
            }
            const size_t bytes = static_cast<size_t>(n) * sizeof(double);
            if (fullmag_fdm_receipt_cuda_memcpy(ctx, dst.x, bx.data(), bytes, cudaMemcpyHostToDevice) != cudaSuccess ||
                fullmag_fdm_receipt_cuda_memcpy(ctx, dst.y, by.data(), bytes, cudaMemcpyHostToDevice) != cudaSuccess ||
                fullmag_fdm_receipt_cuda_memcpy(ctx, dst.z, bz.data(), bytes, cudaMemcpyHostToDevice) != cudaSuccess) {
                ctx.last_error = "mtj_oersted H2D(field_line_basis) failed";
                return fail();
            }
        }
    }

    // 2. Configure 2D-XY batched cuFFT Biot-Savart pillar kernels if enabled.
    if (desc.oersted_enabled == 0 || desc.oersted_kernel_count == 0) {
        oe->pillar_oersted_enabled = false;
        return true;
    }

    oe->pillar_oersted_enabled = true;
    oe->fft_nx = desc.oersted_kernels[0].fft_nx;
    oe->fft_ny = desc.oersted_kernels[0].fft_ny;
    if (oe->fft_nx < oe->nx || oe->fft_ny < oe->ny || oe->fft_nx == 0 || oe->fft_ny == 0) {
        ctx.last_error = "mtj_oersted invalid FFT XY dimensions";
        return fail();
    }
    oe->fft_half_nx = oe->fft_nx / 2u + 1u;
    oe->fft_half_plane = static_cast<uint64_t>(oe->fft_half_nx) * oe->fft_ny;
    oe->fft_real_plane_stride = uint64_t{2} * oe->fft_half_plane;

    // Group kernel entries by destination magnetic plane.
    std::vector<std::vector<const fullmag_fdm_mtj_oersted_kernel_pair_v1 *>> vol_by_dst(oe->total_mag_planes);
    std::vector<std::vector<const fullmag_fdm_mtj_oersted_kernel_pair_v1 *>> lead_by_dst(oe->total_mag_planes);
    for (uint32_t ki = 0; ki < desc.oersted_kernel_count; ++ki) {
        const fullmag_fdm_mtj_oersted_kernel_pair_v1 &kp = desc.oersted_kernels[ki];
        if (kp.fft_nx != oe->fft_nx || kp.fft_ny != oe->fft_ny || kp.fft_nz != 1u) {
            ctx.last_error = "mtj_oersted kernel FFT grid must be uniform 2D-XY (fft_nz == 1)";
            return fail();
        }
        if (kp.dst_mag_layer >= mag_layer_count ||
            kp.dst_iz >= ctx.multilayer_layers[kp.dst_mag_layer].native_grid.nz ||
            kp.src_cond_layer >= tr.charge_layers.size() ||
            kp.src_iz >= tr.charge_layers[kp.src_cond_layer].nz) {
            ctx.last_error = "mtj_oersted kernel layer or iz index out of range";
            return fail();
        }
        const uint32_t dst_plane = oe->mag_layer_plane_offsets[kp.dst_mag_layer] + kp.dst_iz;
        if (kp.kernel_kind == FULLMAG_MTJ_OERSTED_KERNEL_VOLUME_3D) {
            if (kp.gx == nullptr || kp.gy == nullptr || kp.gz == nullptr) {
                ctx.last_error = "mtj_oersted VOLUME_3D kernel requires non-null gx, gy, gz";
                return fail();
            }
            vol_by_dst[dst_plane].push_back(&kp);
        } else if (kp.kernel_kind == FULLMAG_MTJ_OERSTED_KERNEL_LEAD_BOTTOM_2D ||
                   kp.kernel_kind == FULLMAG_MTJ_OERSTED_KERNEL_LEAD_TOP_2D) {
            if (kp.gx == nullptr || kp.gy == nullptr) {
                ctx.last_error = "mtj_oersted LEAD_*_2D kernel requires non-null gx, gy";
                return fail();
            }
            lead_by_dst[dst_plane].push_back(&kp);
        } else {
            ctx.last_error = "mtj_oersted unknown kernel_kind";
            return fail();
        }
    }

    std::vector<uint32_t> h_vol_offsets(oe->total_mag_planes + 1, 0u);
    std::vector<uint32_t> h_vol_src_planes;
    for (uint32_t dp = 0; dp < oe->total_mag_planes; ++dp) {
        for (const auto *kp : vol_by_dst[dp]) {
            h_vol_src_planes.push_back(tr.charge_layers[kp->src_cond_layer].z_offset + kp->src_iz);
        }
        h_vol_offsets[dp + 1] = static_cast<uint32_t>(h_vol_src_planes.size());
    }
    oe->vol_pair_count = h_vol_src_planes.size();

    if (oe->vol_pair_count > 0) {
        const size_t total_elems = static_cast<size_t>(oe->vol_pair_count * oe->fft_half_plane);
        std::vector<cufftDoubleComplex> h_gx(total_elems);
        std::vector<cufftDoubleComplex> h_gy(total_elems);
        std::vector<cufftDoubleComplex> h_gz(total_elems);
        uint64_t p_idx = 0;
        for (uint32_t dp = 0; dp < oe->total_mag_planes; ++dp) {
            for (const auto *kp : vol_by_dst[dp]) {
                const uint64_t off = p_idx * oe->fft_half_plane;
                if (!extract_half_spectrum_2d(kp->gx, oe->fft_nx, oe->fft_ny, kp->kernel_len, h_gx.data() + off) ||
                    !extract_half_spectrum_2d(kp->gy, oe->fft_nx, oe->fft_ny, kp->kernel_len, h_gy.data() + off) ||
                    !extract_half_spectrum_2d(kp->gz, oe->fft_nx, oe->fft_ny, kp->kernel_len, h_gz.data() + off)) {
                    ctx.last_error = "mtj_oersted invalid VOLUME_3D spectrum length or non-finite value";
                    return fail();
                }
                ++p_idx;
            }
        }
        if (!alloc_oe_dev(ctx, oe->d_dst_vol_offsets, h_vol_offsets.size(), "mtj_oe_voff") ||
            !alloc_oe_dev(ctx, oe->d_vol_src_planes, h_vol_src_planes.size(), "mtj_oe_vsrc") ||
            !alloc_oe_dev(ctx, oe->d_vol_gx, total_elems, "mtj_oe_vgx") ||
            !alloc_oe_dev(ctx, oe->d_vol_gy, total_elems, "mtj_oe_vgy") ||
            !alloc_oe_dev(ctx, oe->d_vol_gz, total_elems, "mtj_oe_vgz")) {
            return fail();
        }
        if (fullmag_fdm_receipt_cuda_memcpy(ctx, oe->d_dst_vol_offsets, h_vol_offsets.data(), h_vol_offsets.size() * sizeof(uint32_t), cudaMemcpyHostToDevice) != cudaSuccess ||
            fullmag_fdm_receipt_cuda_memcpy(ctx, oe->d_vol_src_planes, h_vol_src_planes.data(), h_vol_src_planes.size() * sizeof(uint32_t), cudaMemcpyHostToDevice) != cudaSuccess ||
            fullmag_fdm_receipt_cuda_memcpy(ctx, oe->d_vol_gx, h_gx.data(), total_elems * sizeof(cufftDoubleComplex), cudaMemcpyHostToDevice) != cudaSuccess ||
            fullmag_fdm_receipt_cuda_memcpy(ctx, oe->d_vol_gy, h_gy.data(), total_elems * sizeof(cufftDoubleComplex), cudaMemcpyHostToDevice) != cudaSuccess ||
            fullmag_fdm_receipt_cuda_memcpy(ctx, oe->d_vol_gz, h_gz.data(), total_elems * sizeof(cufftDoubleComplex), cudaMemcpyHostToDevice) != cudaSuccess) {
            ctx.last_error = "mtj_oersted H2D(volume kernels) failed";
            return fail();
        }
    }

    std::vector<uint32_t> h_lead_offsets(oe->total_mag_planes + 1, 0u);
    std::vector<uint32_t> h_lead_src_planes;
    for (uint32_t dp = 0; dp < oe->total_mag_planes; ++dp) {
        for (const auto *kp : lead_by_dst[dp]) {
            h_lead_src_planes.push_back(tr.charge_layers[kp->src_cond_layer].z_offset + kp->src_iz);
        }
        h_lead_offsets[dp + 1] = static_cast<uint32_t>(h_lead_src_planes.size());
    }
    oe->lead_pair_count = h_lead_src_planes.size();

    if (oe->lead_pair_count > 0) {
        const size_t total_elems = static_cast<size_t>(oe->lead_pair_count * oe->fft_half_plane);
        std::vector<cufftDoubleComplex> h_gx(total_elems);
        std::vector<cufftDoubleComplex> h_gy(total_elems);
        uint64_t p_idx = 0;
        for (uint32_t dp = 0; dp < oe->total_mag_planes; ++dp) {
            for (const auto *kp : lead_by_dst[dp]) {
                const uint64_t off = p_idx * oe->fft_half_plane;
                if (!extract_half_spectrum_2d(kp->gx, oe->fft_nx, oe->fft_ny, kp->kernel_len, h_gx.data() + off) ||
                    !extract_half_spectrum_2d(kp->gy, oe->fft_nx, oe->fft_ny, kp->kernel_len, h_gy.data() + off)) {
                    ctx.last_error = "mtj_oersted invalid LEAD_2D spectrum length or non-finite value";
                    return fail();
                }
                ++p_idx;
            }
        }
        if (!alloc_oe_dev(ctx, oe->d_dst_lead_offsets, h_lead_offsets.size(), "mtj_oe_loff") ||
            !alloc_oe_dev(ctx, oe->d_lead_src_planes, h_lead_src_planes.size(), "mtj_oe_lsrc") ||
            !alloc_oe_dev(ctx, oe->d_lead_gx, total_elems, "mtj_oe_lgx") ||
            !alloc_oe_dev(ctx, oe->d_lead_gy, total_elems, "mtj_oe_lgy")) {
            return fail();
        }
        if (fullmag_fdm_receipt_cuda_memcpy(ctx, oe->d_dst_lead_offsets, h_lead_offsets.data(), h_lead_offsets.size() * sizeof(uint32_t), cudaMemcpyHostToDevice) != cudaSuccess ||
            fullmag_fdm_receipt_cuda_memcpy(ctx, oe->d_lead_src_planes, h_lead_src_planes.data(), h_lead_src_planes.size() * sizeof(uint32_t), cudaMemcpyHostToDevice) != cudaSuccess ||
            fullmag_fdm_receipt_cuda_memcpy(ctx, oe->d_lead_gx, h_gx.data(), total_elems * sizeof(cufftDoubleComplex), cudaMemcpyHostToDevice) != cudaSuccess ||
            fullmag_fdm_receipt_cuda_memcpy(ctx, oe->d_lead_gy, h_gy.data(), total_elems * sizeof(cufftDoubleComplex), cudaMemcpyHostToDevice) != cudaSuccess) {
            ctx.last_error = "mtj_oersted H2D(lead kernels) failed";
            return fail();
        }
    }

    // 3. Allocate batched 2D cuFFT plans & shared work area ONCE at setup.
    const size_t src_elems = static_cast<size_t>(oe->total_cond_planes) * 3u * static_cast<size_t>(oe->fft_half_plane);
    const size_t dst_elems = static_cast<size_t>(oe->total_mag_planes) * 3u * static_cast<size_t>(oe->fft_half_plane);
    if (!alloc_oe_dev(ctx, oe->d_src_fft, src_elems, "mtj_oe_src_fft") ||
        !alloc_oe_dev(ctx, oe->d_dst_fft, dst_elems, "mtj_oe_dst_fft")) {
        return fail();
    }

    int dims[2] = {static_cast<int>(oe->fft_ny), static_cast<int>(oe->fft_nx)};
    int real_nembed[2] = {static_cast<int>(oe->fft_ny), static_cast<int>(2u * oe->fft_half_nx)};
    int complex_nembed[2] = {static_cast<int>(oe->fft_ny), static_cast<int>(oe->fft_half_nx)};
    const int real_dist = static_cast<int>(oe->fft_real_plane_stride);
    const int complex_dist = static_cast<int>(oe->fft_half_plane);

    cufftResult fft_status = context_gpu_workspace_cufft_create(ctx, &oe->fft_plan_fwd);
    if (fft_status != CUFFT_SUCCESS) {
        set_cufft_error(ctx, "cufftCreate(mtj_oersted_fwd)", fft_status);
        return fail();
    }
    oe->fft_plan_fwd_valid = true;
    size_t fwd_work = 0;
    if ((fft_status = cufftSetAutoAllocation(oe->fft_plan_fwd, 0)) != CUFFT_SUCCESS ||
        (fft_status = cufftMakePlanMany(
            oe->fft_plan_fwd, 2, dims,
            real_nembed, 1, real_dist,
            complex_nembed, 1, complex_dist,
            CUFFT_D2Z, static_cast<int>(3u * oe->total_cond_planes), &fwd_work)) != CUFFT_SUCCESS) {
        set_cufft_error(ctx, "cufftMakePlanMany(mtj_oersted_fwd)", fft_status);
        return fail();
    }

    fft_status = context_gpu_workspace_cufft_create(ctx, &oe->fft_plan_inv);
    if (fft_status != CUFFT_SUCCESS) {
        set_cufft_error(ctx, "cufftCreate(mtj_oersted_inv)", fft_status);
        return fail();
    }
    oe->fft_plan_inv_valid = true;
    size_t inv_work = 0;
    if ((fft_status = cufftSetAutoAllocation(oe->fft_plan_inv, 0)) != CUFFT_SUCCESS ||
        (fft_status = cufftMakePlanMany(
            oe->fft_plan_inv, 2, dims,
            complex_nembed, 1, complex_dist,
            real_nembed, 1, real_dist,
            CUFFT_Z2D, static_cast<int>(3u * oe->total_mag_planes), &inv_work)) != CUFFT_SUCCESS) {
        set_cufft_error(ctx, "cufftMakePlanMany(mtj_oersted_inv)", fft_status);
        return fail();
    }

    oe->fft_work_area_bytes = std::max(fwd_work, inv_work);
    if (oe->fft_work_area_bytes > 0) {
        const cudaError_t err = context_gpu_workspace_cuda_malloc(
            ctx, &oe->d_fft_work_area, oe->fft_work_area_bytes);
        if (err != cudaSuccess) {
            set_cuda_error(ctx, "cudaMalloc(mtj_oersted_fft_work_area)", err);
            return fail();
        }
    }
    if ((fft_status = cufftSetWorkArea(oe->fft_plan_fwd, oe->d_fft_work_area)) != CUFFT_SUCCESS ||
        (fft_status = cufftSetWorkArea(oe->fft_plan_inv, oe->d_fft_work_area)) != CUFFT_SUCCESS ||
        (fft_status = cufftSetStream(oe->fft_plan_fwd, context_compute_stream(ctx))) != CUFFT_SUCCESS ||
        (fft_status = cufftSetStream(oe->fft_plan_inv, context_compute_stream(ctx))) != CUFFT_SUCCESS) {
        set_cufft_error(ctx, "cufftSetWorkArea/Stream(mtj_oersted)", fft_status);
        return fail();
    }

    return true;
}

bool launch_multilayer_oersted_fp64(Context &ctx) {
    if (ctx.mtj_oersted == nullptr) {
        return true;
    }
    if (ctx.mtj_transport == nullptr) {
        ctx.last_error = "launch_multilayer_oersted_fp64 requires configured mtj_transport";
        return false;
    }
    if (!context_begin_compute_stream_work(ctx, "launch_multilayer_oersted_fp64")) {
        return false;
    }

    const MultilayerMtjOerstedState &oe = *ctx.mtj_oersted;
    const MultilayerMtjTransportState &tr = *ctx.mtj_transport;
    const cudaStream_t stream = context_compute_stream(ctx);

    const double *dst_real_ptr = nullptr;
    double inv_fft_scale = 0.0;
    if (oe.pillar_oersted_enabled) {
        const size_t src_bytes =
            static_cast<size_t>(oe.total_cond_planes) * 3u *
            static_cast<size_t>(oe.fft_half_plane) * sizeof(cufftDoubleComplex);
        cudaMemsetAsync(oe.d_src_fft, 0, src_bytes, stream);

        const int pack_grid = static_cast<int>((tr.total_cells + OE_BLOCK_SIZE - 1) / OE_BLOCK_SIZE);
        pack_cond_jc_to_fft_kernel<<<pack_grid, OE_BLOCK_SIZE, 0, stream>>>(
            tr.nx, tr.ny, tr.nz_total,
            oe.fft_half_nx, oe.fft_real_plane_stride,
            tr.d_active, tr.d_jc_x, tr.d_jc_y, tr.d_jc_z,
            reinterpret_cast<double *>(oe.d_src_fft));

        cufftResult fft_status = cufftExecD2Z(
            oe.fft_plan_fwd,
            reinterpret_cast<cufftDoubleReal *>(oe.d_src_fft),
            oe.d_src_fft);
        if (fft_status != CUFFT_SUCCESS) {
            set_cufft_error(ctx, "cufftExecD2Z(mtj_oersted)", fft_status);
            context_end_compute_stream_work(ctx, "launch_multilayer_oersted_fp64");
            return false;
        }

        const uint64_t total_work = static_cast<uint64_t>(oe.total_mag_planes) * oe.fft_half_plane;
        const int conv_grid = static_cast<int>((total_work + OE_BLOCK_SIZE - 1) / OE_BLOCK_SIZE);
        oersted_spectral_convolve_kernel<<<conv_grid, OE_BLOCK_SIZE, 0, stream>>>(
            oe.total_mag_planes, oe.fft_half_plane,
            oe.d_src_fft,
            oe.d_dst_vol_offsets, oe.d_vol_src_planes,
            oe.d_vol_gx, oe.d_vol_gy, oe.d_vol_gz,
            oe.d_dst_lead_offsets, oe.d_lead_src_planes,
            oe.d_lead_gx, oe.d_lead_gy,
            oe.d_dst_fft);

        fft_status = cufftExecZ2D(
            oe.fft_plan_inv,
            oe.d_dst_fft,
            reinterpret_cast<cufftDoubleReal *>(oe.d_dst_fft));
        if (fft_status != CUFFT_SUCCESS) {
            set_cufft_error(ctx, "cufftExecZ2D(mtj_oersted)", fft_status);
            context_end_compute_stream_work(ctx, "launch_multilayer_oersted_fp64");
            return false;
        }
        dst_real_ptr = reinterpret_cast<const double *>(oe.d_dst_fft);
        inv_fft_scale = 1.0 / (static_cast<double>(oe.fft_nx) * static_cast<double>(oe.fft_ny));
    }

    const mtj_circuit::CircuitRuntimePod *d_circ_rt =
        (ctx.mtj_circuit != nullptr) ? ctx.mtj_circuit->d_runtime : nullptr;

    for (uint32_t li = 0; li < ctx.multilayer_layers.size(); ++li) {
        DeviceMultilayerLayer &layer = ctx.multilayer_layers[li];
        if (layer.h_oersted.x == nullptr || layer.h_oersted.y == nullptr || layer.h_oersted.z == nullptr) {
            continue;
        }
        const DeviceVectorField &flb = oe.field_line_basis[li];
        const int lgrid = static_cast<int>((layer.cell_count + OE_BLOCK_SIZE - 1) / OE_BLOCK_SIZE);
        unpack_oersted_and_superpose_fl_kernel<<<lgrid, OE_BLOCK_SIZE, 0, stream>>>(
            layer.native_grid.nx, layer.native_grid.ny, layer.native_grid.nz,
            oe.mag_layer_plane_offsets[li],
            oe.fft_half_nx, oe.fft_real_plane_stride,
            inv_fft_scale,
            dst_real_ptr,
            layer.active_mask,
            static_cast<const double *>(flb.x),
            static_cast<const double *>(flb.y),
            static_cast<const double *>(flb.z),
            d_circ_rt,
            static_cast<double *>(layer.h_oersted.x),
            static_cast<double *>(layer.h_oersted.y),
            static_cast<double *>(layer.h_oersted.z));
    }

    const cudaError_t err = cudaGetLastError();
    if (err != cudaSuccess) {
        set_cuda_error(ctx, "launch_multilayer_oersted_fp64", err);
        context_end_compute_stream_work(ctx, "launch_multilayer_oersted_fp64");
        return false;
    }
    if (!context_end_compute_stream_work(ctx, "launch_multilayer_oersted_fp64")) {
        return false;
    }
    fullmag_fdm_note_operator_device_execution(ctx, FULLMAG_FDM_OPERATOR_OERSTED);
    return true;
}

} // namespace fdm
} // namespace fullmag
