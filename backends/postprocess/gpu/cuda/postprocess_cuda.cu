#include "postprocess_internal.hpp"

#include <cublas_v2.h>
#include <cuda_runtime.h>
#include <cufft.h>

#if defined(FULLMAG_POSTPROCESS_CUDSS_ENABLED) && FULLMAG_POSTPROCESS_CUDSS_ENABLED
#include <cudss.h>
#endif

#include <algorithm>
#include <cmath>
#include <complex>
#include <cstdint>
#include <string>
#include <vector>

namespace fullmag::postprocess::detail {

namespace {

#define PP_CUDA_CHECK(call)                                                                    \
    do {                                                                                       \
        cudaError_t _st = (call);                                                              \
        if (_st != cudaSuccess) {                                                              \
            err = std::string(#call) + ": " + cudaGetErrorString(_st);                         \
            return FULLMAG_PP_ERR_CUDA_RUNTIME;                                                \
        }                                                                                      \
    } while (0)

#define PP_CUFFT_CHECK(call)                                                                   \
    do {                                                                                       \
        cufftResult _st = (call);                                                              \
        if (_st != CUFFT_SUCCESS) {                                                            \
            err = std::string(#call) + ": cufft error " + std::to_string(static_cast<int>(_st)); \
            return FULLMAG_PP_ERR_CUDA_RUNTIME;                                                \
        }                                                                                      \
    } while (0)

#define PP_CUBLAS_CHECK(call)                                                                  \
    do {                                                                                       \
        cublasStatus_t _st = (call);                                                           \
        if (_st != CUBLAS_STATUS_SUCCESS) {                                                    \
            err = std::string(#call) + ": cublas error " + std::to_string(static_cast<int>(_st)); \
            return FULLMAG_PP_ERR_CUDA_RUNTIME;                                                \
        }                                                                                      \
    } while (0)

template <typename T>
struct DeviceBuf {
    T *ptr = nullptr;
    size_t count = 0;

    ~DeviceBuf() { release(); }
    DeviceBuf() = default;
    DeviceBuf(const DeviceBuf &) = delete;
    DeviceBuf &operator=(const DeviceBuf &) = delete;

    cudaError_t alloc(size_t n) {
        release();
        if (n == 0) return cudaSuccess;
        count = n;
        return cudaMalloc(reinterpret_cast<void **>(&ptr), n * sizeof(T));
    }

    void release() {
        if (ptr) {
            cudaFree(ptr);
            ptr = nullptr;
            count = 0;
        }
    }
};

template <typename T>
struct PinnedHostBuf {
    T *ptr = nullptr;
    size_t count = 0;

    ~PinnedHostBuf() { release(); }
    PinnedHostBuf() = default;
    PinnedHostBuf(const PinnedHostBuf &) = delete;
    PinnedHostBuf &operator=(const PinnedHostBuf &) = delete;

    cudaError_t alloc(size_t n) {
        release();
        if (n == 0) return cudaSuccess;
        count = n;
        return cudaHostAlloc(reinterpret_cast<void **>(&ptr), n * sizeof(T), cudaHostAllocDefault);
    }

    void release() {
        if (ptr) {
            cudaFreeHost(ptr);
            ptr = nullptr;
            count = 0;
        }
    }
};

// Host-side resampler for a contiguous range of effective spatial cells [cell_start, cell_start + tile_cells).
// Keeps host RAM minimal and fills pinned staging buffer for async H2D transfer!
void pack_tile_host(const fullmag_pp_slice_grid_v1 &g,
                    const EffectiveGrid &eg,
                    const std::vector<int> &channels,
                    bool is_transverse,
                    const double e1[3],
                    const double e2[3],
                    const double *data,
                    const double *reference_m0,
                    const uint8_t *active_mask,
                    size_t cell_start,
                    size_t tile_cells,
                    double *dst_traces,
                    double *dst_ref,
                    uint8_t *dst_active) {
    const size_t nt_eff = eg.nt_eff;
    const size_t n_ch = channels.size();
    const size_t nz_in = static_cast<size_t>(g.nz);
    const size_t ny_in = static_cast<size_t>(g.ny);
    const size_t nx_in = static_cast<size_t>(g.nx);
    const size_t nc_in = static_cast<size_t>(g.nc);
    const size_t frame_stride = nz_in * ny_in * nx_in * nc_in;
    const bool has_ref = (reference_m0 != nullptr);

    auto read_ch = [&](const double *vec, size_t ch) -> double {
        if (is_transverse) {
            const double *b = (ch == 0) ? e1 : e2;
            return vec[0] * b[0] + vec[1] * b[1] + vec[2] * b[2];
        }
        return vec[channels[ch]];
    };

    for (size_t local = 0; local < tile_cells; ++local) {
        const size_t cell = cell_start + local;
        const size_t ix_e = cell % eg.nx_eff;
        const size_t rem = cell / eg.nx_eff;
        const size_t iy_e = rem % eg.ny_eff;
        const size_t iz_e = rem / eg.ny_eff;
        size_t sz0 = 0, sz1 = 0, sy0 = 0, sy1 = 0, sx0 = 0, sx1 = 0;
        axis_strided_bin_range(iz_e, eg.nz_eff, eg.n_strided_z, eg.block_z, sz0, sz1);
        axis_strided_bin_range(iy_e, eg.ny_eff, eg.n_strided_y, eg.block_y, sy0, sy1);
        axis_strided_bin_range(ix_e, eg.nx_eff, eg.n_strided_x, eg.block_x, sx0, sx1);

        size_t active_cnt = 0;
        for (size_t sz = sz0; sz < sz1; ++sz) {
            const size_t iz = sz * eg.stride_z;
            if (iz >= nz_in) continue;
            for (size_t sy = sy0; sy < sy1; ++sy) {
                const size_t iy = sy * eg.stride_y;
                if (iy >= ny_in) continue;
                for (size_t sx = sx0; sx < sx1; ++sx) {
                    const size_t ix = sx * eg.stride_x;
                    if (ix >= nx_in) continue;
                    const size_t sc = (iz * ny_in + iy) * nx_in + ix;
                    if (!active_mask || active_mask[sc] != 0) ++active_cnt;
                }
            }
        }
        if (active_cnt == 0) {
            dst_active[local] = 0;
            for (size_t ch = 0; ch < n_ch; ++ch) {
                if (dst_ref) dst_ref[local * n_ch + ch] = 0.0;
                double *tr = dst_traces + (local * n_ch + ch) * nt_eff;
                for (size_t t = 0; t < nt_eff; ++t) tr[t] = 0.0;
            }
            continue;
        }
        dst_active[local] = 1;
        const double inv_cnt = 1.0 / static_cast<double>(active_cnt);
        if (has_ref && dst_ref) {
            for (size_t ch = 0; ch < n_ch; ++ch) {
                double acc = 0.0;
                for (size_t sz = sz0; sz < sz1; ++sz) {
                    const size_t iz = sz * eg.stride_z;
                    if (iz >= nz_in) continue;
                    for (size_t sy = sy0; sy < sy1; ++sy) {
                        const size_t iy = sy * eg.stride_y;
                        if (iy >= ny_in) continue;
                        for (size_t sx = sx0; sx < sx1; ++sx) {
                            const size_t ix = sx * eg.stride_x;
                            if (ix >= nx_in) continue;
                            const size_t sc = (iz * ny_in + iy) * nx_in + ix;
                            if (active_mask && active_mask[sc] == 0) continue;
                            acc += read_ch(reference_m0 + sc * nc_in, ch);
                        }
                    }
                }
                dst_ref[local * n_ch + ch] = acc * inv_cnt;
            }
        }
        for (size_t te = 0; te < nt_eff; ++te) {
            const double *frame = data + (te * eg.st) * frame_stride;
            for (size_t ch = 0; ch < n_ch; ++ch) {
                double acc = 0.0;
                for (size_t sz = sz0; sz < sz1; ++sz) {
                    const size_t iz = sz * eg.stride_z;
                    if (iz >= nz_in) continue;
                    for (size_t sy = sy0; sy < sy1; ++sy) {
                        const size_t iy = sy * eg.stride_y;
                        if (iy >= ny_in) continue;
                        for (size_t sx = sx0; sx < sx1; ++sx) {
                            const size_t ix = sx * eg.stride_x;
                            if (ix >= nx_in) continue;
                            const size_t sc = (iz * ny_in + iy) * nx_in + ix;
                            if (active_mask && active_mask[sc] == 0) continue;
                            acc += read_ch(frame + sc * nc_in, ch);
                        }
                    }
                }
                dst_traces[(local * n_ch + ch) * nt_eff + te] = acc * inv_cnt;
            }
        }
    }
}

// Fused CUDA preprocess kernel: baseline (raw/initial/mean/initial+mean/ref_m0) + detrend (none/mean/linear)
// + window multiply + zero-padding directly into cuFFT input buffer!
// One thread per (cell, ch) trace (fast & exact reduction along nt).
__global__ void k_preprocess_real_to_padded(
    double *traces_inout,           // [tile_cells * n_ch * nt] (updated in-place with detrended signal for off-grid DFT)
    const double *ref_m0,           // [tile_cells * n_ch] or nullptr
    const uint8_t *active,          // [tile_cells]
    const double *window,           // [nt]
    double *fft_real_out,           // [tile_cells * n_ch * n_fft]
    size_t tile_cells,
    size_t n_ch,
    size_t nt,
    size_t n_fft,
    uint32_t baseline_mode,
    uint32_t detrend_mode) {
    const size_t idx = static_cast<size_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    const size_t total = tile_cells * n_ch;
    if (idx >= total) return;

    const size_t cell = idx / n_ch;
    double *tr = traces_inout + idx * nt;
    double *out_row = fft_real_out + idx * n_fft;

    if (active[cell] == 0) {
        for (size_t t = 0; t < n_fft; ++t) out_row[t] = 0.0;
        for (size_t t = 0; t < nt; ++t) tr[t] = 0.0;
        return;
    }

    if (baseline_mode == FULLMAG_PP_BASELINE_INITIAL) {
        const double v0 = tr[0];
        for (size_t t = 0; t < nt; ++t) tr[t] -= v0;
    } else if (baseline_mode == FULLMAG_PP_BASELINE_MEAN) {
        double sum = 0.0;
        for (size_t t = 0; t < nt; ++t) sum += tr[t];
        const double mean = sum / static_cast<double>(nt);
        for (size_t t = 0; t < nt; ++t) tr[t] -= mean;
    } else if (baseline_mode == FULLMAG_PP_BASELINE_INITIAL_AND_MEAN) {
        const double v0 = tr[0];
        double sum = 0.0;
        for (size_t t = 0; t < nt; ++t) {
            tr[t] -= v0;
            sum += tr[t];
        }
        const double mean = sum / static_cast<double>(nt);
        for (size_t t = 0; t < nt; ++t) tr[t] -= mean;
    } else if (baseline_mode == FULLMAG_PP_BASELINE_REFERENCE_M0 && ref_m0 != nullptr) {
        const double r0 = ref_m0[idx];
        for (size_t t = 0; t < nt; ++t) tr[t] -= r0;
    }

    if (detrend_mode == FULLMAG_PP_DETREND_MEAN) {
        double sum = 0.0;
        for (size_t t = 0; t < nt; ++t) sum += tr[t];
        const double mean = sum / static_cast<double>(nt);
        for (size_t t = 0; t < nt; ++t) tr[t] -= mean;
    } else if (detrend_mode == FULLMAG_PP_DETREND_LINEAR && nt >= 2) {
        const double t_bar = 0.5 * static_cast<double>(nt - 1);
        double y_sum = 0.0;
        for (size_t t = 0; t < nt; ++t) y_sum += tr[t];
        const double y_bar = y_sum / static_cast<double>(nt);
        double num = 0.0;
        double den = 0.0;
        for (size_t t = 0; t < nt; ++t) {
            const double d = static_cast<double>(t) - t_bar;
            num += d * (tr[t] - y_bar);
            den += d * d;
        }
        const double slope = (den > 1.0e-30) ? (num / den) : 0.0;
        for (size_t t = 0; t < nt; ++t) {
            tr[t] -= (y_bar + slope * (static_cast<double>(t) - t_bar));
        }
    }

    for (size_t t = 0; t < nt; ++t) {
        out_row[t] = tr[t] * window[t];
    }
    for (size_t t = nt; t < n_fft; ++t) {
        out_row[t] = 0.0;
    }
}

// Same fused preprocess for complex transverse (e1 + i * e2) -> cufftDoubleComplex[tile_cells * n_fft]
__global__ void k_preprocess_transverse_to_complex(
    double *traces_inout,           // [tile_cells * 2 * nt]
    const double *ref_m0,           // [tile_cells * 2] or nullptr
    const uint8_t *active,          // [tile_cells]
    const double *window,           // [nt]
    cufftDoubleComplex *fft_in_out, // [tile_cells * n_fft]
    size_t tile_cells,
    size_t nt,
    size_t n_fft,
    uint32_t baseline_mode,
    uint32_t detrend_mode) {
    const size_t cell = static_cast<size_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (cell >= tile_cells) return;
    cufftDoubleComplex *out_row = fft_in_out + cell * n_fft;
    double *tr0 = traces_inout + (cell * 2 + 0) * nt;
    double *tr1 = traces_inout + (cell * 2 + 1) * nt;
    if (active[cell] == 0) {
        for (size_t t = 0; t < n_fft; ++t) {
            out_row[t].x = 0.0;
            out_row[t].y = 0.0;
        }
        for (size_t t = 0; t < nt; ++t) {
            tr0[t] = 0.0;
            tr1[t] = 0.0;
        }
        return;
    }
    double *pair[2] = {tr0, tr1};
    for (int ch = 0; ch < 2; ++ch) {
        double *tr = pair[ch];
        if (baseline_mode == FULLMAG_PP_BASELINE_INITIAL) {
            const double v0 = tr[0];
            for (size_t t = 0; t < nt; ++t) tr[t] -= v0;
        } else if (baseline_mode == FULLMAG_PP_BASELINE_MEAN) {
            double sum = 0.0;
            for (size_t t = 0; t < nt; ++t) sum += tr[t];
            const double mean = sum / static_cast<double>(nt);
            for (size_t t = 0; t < nt; ++t) tr[t] -= mean;
        } else if (baseline_mode == FULLMAG_PP_BASELINE_INITIAL_AND_MEAN) {
            const double v0 = tr[0];
            double sum = 0.0;
            for (size_t t = 0; t < nt; ++t) {
                tr[t] -= v0;
                sum += tr[t];
            }
            const double mean = sum / static_cast<double>(nt);
            for (size_t t = 0; t < nt; ++t) tr[t] -= mean;
        } else if (baseline_mode == FULLMAG_PP_BASELINE_REFERENCE_M0 && ref_m0 != nullptr) {
            const double r0 = ref_m0[cell * 2 + ch];
            for (size_t t = 0; t < nt; ++t) tr[t] -= r0;
        }
        if (detrend_mode == FULLMAG_PP_DETREND_MEAN) {
            double sum = 0.0;
            for (size_t t = 0; t < nt; ++t) sum += tr[t];
            const double mean = sum / static_cast<double>(nt);
            for (size_t t = 0; t < nt; ++t) tr[t] -= mean;
        } else if (detrend_mode == FULLMAG_PP_DETREND_LINEAR && nt >= 2) {
            const double t_bar = 0.5 * static_cast<double>(nt - 1);
            double y_sum = 0.0;
            for (size_t t = 0; t < nt; ++t) y_sum += tr[t];
            const double y_bar = y_sum / static_cast<double>(nt);
            double num = 0.0, den = 0.0;
            for (size_t t = 0; t < nt; ++t) {
                const double d = static_cast<double>(t) - t_bar;
                num += d * (tr[t] - y_bar);
                den += d * d;
            }
            const double slope = (den > 1.0e-30) ? (num / den) : 0.0;
            for (size_t t = 0; t < nt; ++t) {
                tr[t] -= (y_bar + slope * (static_cast<double>(t) - t_bar));
            }
        }
    }
    for (size_t t = 0; t < nt; ++t) {
        out_row[t].x = tr0[t] * window[t];
        out_row[t].y = tr1[t] * window[t];
    }
    for (size_t t = nt; t < n_fft; ++t) {
        out_row[t].x = 0.0;
        out_row[t].y = 0.0;
    }
}

// Accumulate Method 2 incoherent PSD, amplitude^2, and coherent chi over a tile of real D2Z spectra.
__global__ void k_reduce_method2_real(
    const cufftDoubleComplex *spec, // [tile_cells * n_ch * n_freq]
    const uint8_t *active,          // [tile_cells]
    double *acc_psd,                // [n_freq]
    double *acc_amp2,               // [n_freq]
    double *acc_chi_re,             // [n_freq]
    double *acc_chi_im,             // [n_freq]
    size_t tile_cells,
    size_t n_ch,
    size_t chi_ch,
    size_t n_freq,
    int has_nyquist,
    double dt,
    double w_power,
    double w_sum,
    double inv_active) {
    const size_t k = static_cast<size_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (k >= n_freq) return;
    const bool is_edge = (k == 0) || (has_nyquist && k == n_freq - 1);
    const double one_sided = is_edge ? 1.0 : 2.0;
    const double psd_scale = (one_sided * dt / w_power) * inv_active;
    const double amp2_scale = ((one_sided * one_sided) / (w_sum * w_sum)) * inv_active;
    const double chi_scale = (one_sided / w_sum) * inv_active;

    double s_psd = 0.0, s_amp2 = 0.0, s_cr = 0.0, s_ci = 0.0;
    for (size_t cell = 0; cell < tile_cells; ++cell) {
        if (active[cell] == 0) continue;
        for (size_t ch = 0; ch < n_ch; ++ch) {
            const cufftDoubleComplex v = spec[(cell * n_ch + ch) * n_freq + k];
            const double p_sq = v.x * v.x + v.y * v.y;
            s_psd += p_sq * psd_scale;
            s_amp2 += p_sq * amp2_scale;
            if (ch == chi_ch) {
                s_cr += v.x * chi_scale;
                s_ci += -v.y * chi_scale;
            }
        }
    }
    acc_psd[k] += s_psd;
    acc_amp2[k] += s_amp2;
    acc_chi_re[k] += s_cr;
    acc_chi_im[k] += s_ci;
}

__global__ void k_reduce_method2_transverse(
    const cufftDoubleComplex *spec, // [tile_cells * n_fft]
    const uint8_t *active,          // [tile_cells]
    double *acc_psd,                // [n_freq]
    double *acc_amp2,               // [n_freq]
    double *acc_chi_re,             // [n_freq]
    double *acc_chi_im,             // [n_freq]
    size_t tile_cells,
    size_t n_fft,
    size_t n_freq,
    int has_nyquist,
    double dt,
    double w_power,
    double w_sum,
    double inv_active) {
    const size_t k = static_cast<size_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (k >= n_freq) return;
    const bool is_edge = (k == 0) || (has_nyquist && k == n_freq - 1);
    const double one_sided = is_edge ? 1.0 : 2.0;
    const size_t neg_idx = (n_fft - k) % n_fft;
    const double psd_scale = (dt / w_power) * inv_active;
    const double amp2_scale = (1.0 / (w_sum * w_sum)) * inv_active;
    const double chi_scale = (one_sided / w_sum) * inv_active;

    double s_psd = 0.0, s_amp2 = 0.0, s_cr = 0.0, s_ci = 0.0;
    for (size_t cell = 0; cell < tile_cells; ++cell) {
        if (active[cell] == 0) continue;
        const cufftDoubleComplex vp = spec[cell * n_fft + k];
        const cufftDoubleComplex vn = spec[cell * n_fft + neg_idx];
        const double p_sq = is_edge
            ? (vp.x * vp.x + vp.y * vp.y)
            : (vp.x * vp.x + vp.y * vp.y + vn.x * vn.x + vn.y * vn.y);
        s_psd += p_sq * psd_scale;
        s_amp2 += p_sq * amp2_scale;
        const double x1_re = 0.5 * (vp.x + vn.x);
        const double x1_im = 0.5 * (vp.y - vn.y);
        s_cr += x1_re * chi_scale;
        s_ci += -x1_im * chi_scale;
    }
    acc_psd[k] += s_psd;
    acc_amp2[k] += s_amp2;
    acc_chi_re[k] += s_cr;
    acc_chi_im[k] += s_ci;
}

// Extract multi-frequency 3D modes from GPU preprocessed traces (exact DFT for off-grid or direct cuFFT bin).
__global__ void k_extract_modes_tile(
    const double *traces_detrended, // [tile_cells * n_ch * nt]
    const uint8_t *active,          // [tile_cells]
    const double *window,           // [nt]
    const double *focus_freqs_hz,   // [n_focus]
    double *modes_re_tile,          // [n_focus * tile_cells * n_ch]
    double *modes_im_tile,          // [n_focus * tile_cells * n_ch]
    size_t tile_cells,
    size_t n_ch,
    size_t nt,
    size_t n_focus,
    double dt,
    double df,
    int has_nyquist,
    double inv_w_sum) {
    const size_t idx = static_cast<size_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    const size_t total = n_focus * tile_cells * n_ch;
    if (idx >= total) return;
    const size_t ch = idx % n_ch;
    const size_t rem = idx / n_ch;
    const size_t cell = rem % tile_cells;
    const size_t fi = rem / tile_cells;

    if (active[cell] == 0) {
        modes_re_tile[idx] = 0.0;
        modes_im_tile[idx] = 0.0;
        return;
    }
    const double *tr = traces_detrended + (cell * n_ch + ch) * nt;
    const double f0 = focus_freqs_hz[fi];
    const double f_nyq = 0.5 / dt;
    const bool is_edge =
        (fabs(f0) <= 0.5 * df) ||
        (has_nyquist != 0 && fabs(f0 - f_nyq) <= 0.5 * df);
    const double amp_scale = (is_edge ? 1.0 : 2.0) * inv_w_sum;
    const double omega_dt = -2.0 * 3.14159265358979323846 * f0 * dt;
    double re = 0.0;
    double im = 0.0;
    for (size_t t = 0; t < nt; ++t) {
        const double ang = omega_dt * static_cast<double>(t);
        double s, c;
        sincos(ang, &s, &c);
        const double v = tr[t] * window[t];
        re += v * c;
        im += v * s;
    }
    modes_re_tile[idx] = re * amp_scale;
    modes_im_tile[idx] = im * amp_scale;
}

// Build FEM phase projection matrix E[tile_k, n_nodes] = w_i * exp(-i k_j . r_i) (column-major for cuBLAS or row-major).
// Here we write row-major E[j * n_nodes + i] and call cublasZgemm using transposed trick:
// C_row[tile_k, n_freq] = E_row[tile_k, n_nodes] * M_row[n_nodes, n_freq]
// <=> C_col[n_freq, tile_k] = M_col[n_freq, n_nodes] * E_col[n_nodes, tile_k]!
__global__ void k_build_fem_phase_matrix(
    const double *positions_m,      // [n_nodes * 3]
    const double *weights,          // [n_nodes] or nullptr
    const double *k_vectors,        // [n_k * 3]
    cuDoubleComplex *E_row,         // [tile_k * n_nodes]
    size_t k_offset,
    size_t tile_k,
    size_t n_nodes,
    double inv_n) {
    const size_t idx = static_cast<size_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    const size_t total = tile_k * n_nodes;
    if (idx >= total) return;
    const size_t i = idx % n_nodes;
    const size_t local_k = idx / n_nodes;
    const size_t k = k_offset + local_k;
    const double w = weights ? weights[i] : inv_n;
    const double dot = k_vectors[k * 3 + 0] * positions_m[i * 3 + 0] +
                       k_vectors[k * 3 + 1] * positions_m[i * 3 + 1] +
                       k_vectors[k * 3 + 2] * positions_m[i * 3 + 2];
    double s, c;
    sincos(dot, &s, &c);
    E_row[idx] = make_cuDoubleComplex(w * c, -w * s);
}

__global__ void k_accum_fem_power(
    const cuDoubleComplex *Z_row,   // [tile_k * n_freq]
    double *power_fk,               // [n_freq * n_k]
    size_t k_offset,
    size_t tile_k,
    size_t n_k,
    size_t n_freq) {
    const size_t idx = static_cast<size_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    const size_t total = tile_k * n_freq;
    if (idx >= total) return;
    const size_t f = idx % n_freq;
    const size_t local_k = idx / n_freq;
    const cuDoubleComplex z = Z_row[idx];
    power_fk[f * n_k + (k_offset + local_k)] += z.x * z.x + z.y * z.y;
}

// 2D ALS sparse 5-point stencil operator on GPU (fallback when cuDSS is not linked)
__global__ void k_als2d_apply_A(
    const double *w,
    const double *v,
    double *out_v,
    size_t rows,
    size_t cols,
    double lambda) {
    const size_t idx = static_cast<size_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    const size_t n = rows * cols;
    if (idx >= n) return;
    const size_t r = idx / cols;
    const size_t c = idx % cols;
    double acc = w[idx] * v[idx];
    if (c > 0) acc += lambda * (v[idx] - v[idx - 1]);
    if (c + 1 < cols) acc += lambda * (v[idx] - v[idx + 1]);
    if (r > 0) acc += lambda * (v[idx] - v[idx - cols]);
    if (r + 1 < rows) acc += lambda * (v[idx] - v[idx + cols]);
    out_v[idx] = acc;
}

__global__ void k_als2d_setup_diag_rhs(
    const double *w,
    const double *input,
    double *diag,
    double *rhs,
    size_t rows,
    size_t cols,
    double lambda) {
    const size_t idx = static_cast<size_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    const size_t n = rows * cols;
    if (idx >= n) return;
    const size_t r = idx / cols;
    const size_t c = idx % cols;
    double deg = (c > 0 ? 1.0 : 0.0) + (c + 1 < cols ? 1.0 : 0.0) +
                 (r > 0 ? 1.0 : 0.0) + (r + 1 < rows ? 1.0 : 0.0);
    diag[idx] = fmax(w[idx] + lambda * deg, 1.0e-30);
    rhs[idx] = w[idx] * input[idx];
}

__global__ void k_als2d_update_weights(
    const double *input,
    const double *z,
    double *w,
    size_t n,
    double p_asym) {
    const size_t idx = static_cast<size_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (idx >= n) return;
    w[idx] = (input[idx] > z[idx]) ? p_asym : (1.0 - p_asym);
}

__global__ void k_als2d_cg_init(
    const double *rhs,
    const double *Ap,
    const double *diag,
    double *r,
    double *inv_d_r,
    double *p,
    size_t n) {
    const size_t idx = static_cast<size_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (idx >= n) return;
    const double rv = rhs[idx] - Ap[idx];
    r[idx] = rv;
    const double z_v = rv / diag[idx];
    inv_d_r[idx] = z_v;
    p[idx] = z_v;
}

__global__ void k_als2d_cg_step1(
    double *z,
    double *r,
    double *inv_d_r,
    const double *p,
    const double *Ap,
    const double *diag,
    double alpha,
    size_t n) {
    const size_t idx = static_cast<size_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (idx >= n) return;
    z[idx] += alpha * p[idx];
    const double rv = r[idx] - alpha * Ap[idx];
    r[idx] = rv;
    inv_d_r[idx] = rv / diag[idx];
}

__global__ void k_als2d_cg_step2(
    double *p,
    const double *inv_d_r,
    double beta,
    size_t n) {
    const size_t idx = static_cast<size_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (idx >= n) return;
    p[idx] = inv_d_r[idx] + beta * p[idx];
}

} // namespace

bool cuda_query_device(fullmag_pp_device_info_v1 &info, std::string &err) {
    int count = 0;
    cudaError_t st = cudaGetDeviceCount(&count);
    if (st != cudaSuccess || count <= 0) {
        err = (st != cudaSuccess) ? cudaGetErrorString(st) : "no CUDA devices found";
        return false;
    }
    int dev = 0;
    if (cudaGetDevice(&dev) != cudaSuccess) dev = 0;
    cudaDeviceProp prop{};
    if (cudaGetDeviceProperties(&prop, dev) != cudaSuccess) {
        err = "cudaGetDeviceProperties failed";
        return false;
    }
    size_t free_b = 0, total_b = 0;
    if (cudaMemGetInfo(&free_b, &total_b) != cudaSuccess) {
        err = "cudaMemGetInfo failed";
        return false;
    }
    info.cuda_device_count = static_cast<uint32_t>(count);
    info.total_vram_bytes = static_cast<uint64_t>(total_b);
    info.free_vram_bytes = static_cast<uint64_t>(free_b);
    copy_cstr(info.device_name, sizeof(info.device_name), prop.name);
    return true;
}

fullmag_pp_status_t cuda_run_temporal_fft(
    const fullmag_pp_temporal_fft_req_v1 &req,
    const EffectiveGrid &eg,
    const std::vector<int> &channels,
    bool is_transverse,
    const double e1[3],
    const double e2[3],
    const std::vector<double> &window,
    uint64_t usable_vram_bytes,
    uint32_t exec_mode,
    fullmag_pp_temporal_fft_out_v1 &out,
    std::string &err) {
    const size_t nt = eg.nt_eff;
    const size_t n_fft = eg.n_fft;
    const size_t n_freq = eg.n_freq;
    const size_t n_cells = eg.nz_eff * eg.ny_eff * eg.nx_eff;
    const size_t n_ch = channels.size();
    const double dt = eg.dt_eff;
    const double df = 1.0 / (static_cast<double>(n_fft) * dt);
    const int has_nyquist = (n_fft % 2 == 0) ? 1 : 0;

    double w_power = 0.0, w_sum = 0.0;
    for (double w : window) {
        w_power += w * w;
        w_sum += w;
    }
    w_power = std::max(w_power, 1.0e-30);
    w_sum = std::max(w_sum, 1.0e-30);

    if (out.frequencies_hz) {
        for (size_t k = 0; k < n_freq; ++k) out.frequencies_hz[k] = static_cast<double>(k) * df;
    }

    const bool extract_modes =
        req.n_focus > 0 && req.focus_freqs_hz != nullptr && out.modes_re != nullptr && out.modes_im != nullptr;
    const size_t n_focus = extract_modes ? static_cast<size_t>(req.n_focus) : 0;
    const size_t chi_ch = select_chi_channel(channels, e1, e2);

    // Count active effective cells once so scaling matches CPU identically.
    const size_t n_active = count_effective_active_cells(req.grid, eg, req.active_mask);
    if (n_active == 0) {
        err = "active_mask contains zero active cells after resampling";
        return FULLMAG_PP_ERR_INVALID_ARG;
    }
    const double inv_active = 1.0 / static_cast<double>(n_active);

    DeviceBuf<double> d_window, d_focus;
    PP_CUDA_CHECK(d_window.alloc(nt));
    PP_CUDA_CHECK(cudaMemcpy(d_window.ptr, window.data(), nt * sizeof(double), cudaMemcpyHostToDevice));
    if (extract_modes) {
        PP_CUDA_CHECK(d_focus.alloc(n_focus));
        PP_CUDA_CHECK(cudaMemcpy(d_focus.ptr, req.focus_freqs_hz, n_focus * sizeof(double), cudaMemcpyHostToDevice));
    }

    // Choose spatial tile size from usable VRAM (2-stream pipelined tiling when exec_mode == GPU_TILED!)
    const uint64_t bytes_per_cell =
        static_cast<uint64_t>(n_ch) *
            (static_cast<uint64_t>(nt) * sizeof(double) +
             static_cast<uint64_t>(n_fft) * 3u * sizeof(double) * 2u) +
        static_cast<uint64_t>(n_focus) * n_ch * 2u * sizeof(double) + 16u;
    size_t max_tile_cells = n_cells;
    if (exec_mode == FULLMAG_PP_EXEC_GPU_TILED && bytes_per_cell > 0) {
        const uint64_t half_budget = std::max<uint64_t>(usable_vram_bytes / 2u, bytes_per_cell);
        max_tile_cells = static_cast<size_t>(std::min<uint64_t>(n_cells, std::max<uint64_t>(1u, half_budget / bytes_per_cell)));
    }
    max_tile_cells = std::max<size_t>(1, std::min(n_cells, max_tile_cells));
    const size_t n_tiles = (n_cells + max_tile_cells - 1) / max_tile_cells;
    out.telemetry.tile_count = static_cast<uint32_t>(n_tiles);

    if (req.fft_method == FULLMAG_PP_FFT_COHERENT_MEAN) {
        // Method 1: spatially average across tiles on host (O(Nt) RAM) then 1D cuFFT on GPU,
        // and if modes requested, run fused GPU mode extraction across spatial tiles!
        std::vector<double> mean_traces(n_ch * nt, 0.0);
        std::vector<double> mean_ref(n_ch, 0.0);
        PinnedHostBuf<double> h_tr, h_ref, h_mre, h_mim;
        PinnedHostBuf<uint8_t> h_act;
        PP_CUDA_CHECK(h_tr.alloc(max_tile_cells * n_ch * nt));
        PP_CUDA_CHECK(h_act.alloc(max_tile_cells));
        if (req.reference_m0) PP_CUDA_CHECK(h_ref.alloc(max_tile_cells * n_ch));

        DeviceBuf<double> d_tr, d_ref, d_mre, d_mim, d_fft_r_dummy;
        DeviceBuf<uint8_t> d_act;
        if (extract_modes) {
            PP_CUDA_CHECK(h_mre.alloc(n_focus * max_tile_cells * n_ch));
            PP_CUDA_CHECK(h_mim.alloc(n_focus * max_tile_cells * n_ch));
            PP_CUDA_CHECK(d_tr.alloc(max_tile_cells * n_ch * nt));
            PP_CUDA_CHECK(d_act.alloc(max_tile_cells));
            if (req.reference_m0) PP_CUDA_CHECK(d_ref.alloc(max_tile_cells * n_ch));
            PP_CUDA_CHECK(d_fft_r_dummy.alloc(max_tile_cells * n_ch * n_fft));
            PP_CUDA_CHECK(d_mre.alloc(n_focus * max_tile_cells * n_ch));
            PP_CUDA_CHECK(d_mim.alloc(n_focus * max_tile_cells * n_ch));
        }

        for (size_t cell0 = 0; cell0 < n_cells; cell0 += max_tile_cells) {
            const size_t tc = std::min(max_tile_cells, n_cells - cell0);
            pack_tile_host(req.grid, eg, channels, is_transverse, e1, e2,
                           req.data, req.reference_m0, req.active_mask,
                           cell0, tc, h_tr.ptr, h_ref.ptr, h_act.ptr);
            for (size_t local = 0; local < tc; ++local) {
                if (!h_act.ptr[local]) continue;
                for (size_t ch = 0; ch < n_ch; ++ch) {
                    if (h_ref.ptr) mean_ref[ch] += h_ref.ptr[local * n_ch + ch] * inv_active;
                    const double *src = h_tr.ptr + (local * n_ch + ch) * nt;
                    double *dst = &mean_traces[ch * nt];
                    for (size_t t = 0; t < nt; ++t) dst[t] += src[t] * inv_active;
                }
            }
            if (extract_modes) {
                PP_CUDA_CHECK(cudaMemcpy(d_tr.ptr, h_tr.ptr, tc * n_ch * nt * sizeof(double), cudaMemcpyHostToDevice));
                PP_CUDA_CHECK(cudaMemcpy(d_act.ptr, h_act.ptr, tc * sizeof(uint8_t), cudaMemcpyHostToDevice));
                if (req.reference_m0) {
                    PP_CUDA_CHECK(cudaMemcpy(d_ref.ptr, h_ref.ptr, tc * n_ch * sizeof(double), cudaMemcpyHostToDevice));
                }
                const size_t total_tr = tc * n_ch;
                const int blk = 256;
                k_preprocess_real_to_padded<<<static_cast<int>((total_tr + blk - 1) / blk), blk>>>(
                    d_tr.ptr, d_ref.ptr, d_act.ptr, d_window.ptr, d_fft_r_dummy.ptr,
                    tc, n_ch, nt, n_fft, req.pre.baseline_mode, req.pre.detrend_mode);
                const size_t total_m = n_focus * tc * n_ch;
                k_extract_modes_tile<<<static_cast<int>((total_m + blk - 1) / blk), blk>>>(
                    d_tr.ptr, d_act.ptr, d_window.ptr, d_focus.ptr, d_mre.ptr, d_mim.ptr,
                    tc, n_ch, nt, n_focus, dt, df, has_nyquist, 1.0 / w_sum);
                PP_CUDA_CHECK(cudaGetLastError());
                PP_CUDA_CHECK(cudaMemcpy(h_mre.ptr, d_mre.ptr, total_m * sizeof(double), cudaMemcpyDeviceToHost));
                PP_CUDA_CHECK(cudaMemcpy(h_mim.ptr, d_mim.ptr, total_m * sizeof(double), cudaMemcpyDeviceToHost));
                for (size_t fi = 0; fi < n_focus; ++fi) {
                    for (size_t local = 0; local < tc; ++local) {
                        for (size_t ch = 0; ch < n_ch; ++ch) {
                            const size_t src_i = (fi * tc + local) * n_ch + ch;
                            const size_t dst_i = (fi * n_cells + (cell0 + local)) * n_ch + ch;
                            out.modes_re[dst_i] = h_mre.ptr[src_i];
                            out.modes_im[dst_i] = h_mim.ptr[src_i];
                        }
                    }
                }
            }
        }

        // Run 1D cuFFT on mean_traces on GPU
        DeviceBuf<double> d_mean_tr, d_mean_ref, d_mean_real;
        DeviceBuf<uint8_t> d_one_act;
        uint8_t one_v = 1;
        PP_CUDA_CHECK(d_mean_tr.alloc(n_ch * nt));
        PP_CUDA_CHECK(d_one_act.alloc(1));
        PP_CUDA_CHECK(cudaMemcpy(d_mean_tr.ptr, mean_traces.data(), n_ch * nt * sizeof(double), cudaMemcpyHostToDevice));
        PP_CUDA_CHECK(cudaMemcpy(d_one_act.ptr, &one_v, 1, cudaMemcpyHostToDevice));
        if (req.reference_m0) {
            PP_CUDA_CHECK(d_mean_ref.alloc(n_ch));
            PP_CUDA_CHECK(cudaMemcpy(d_mean_ref.ptr, mean_ref.data(), n_ch * sizeof(double), cudaMemcpyHostToDevice));
        }

        std::vector<double> psd(n_freq, 0.0), amp2(n_freq, 0.0), cr(n_freq, 0.0), ci(n_freq, 0.0);
        if (is_transverse) {
            DeviceBuf<cufftDoubleComplex> d_z;
            PP_CUDA_CHECK(d_z.alloc(n_fft));
            k_preprocess_transverse_to_complex<<<1, 1>>>(
                d_mean_tr.ptr, d_mean_ref.ptr, d_one_act.ptr, d_window.ptr, d_z.ptr,
                1, nt, n_fft, req.pre.baseline_mode, req.pre.detrend_mode);
            cufftHandle plan{};
            PP_CUFFT_CHECK(cufftPlan1d(&plan, static_cast<int>(n_fft), CUFFT_Z2Z, 1));
            cufftResult er = cufftExecZ2Z(plan, d_z.ptr, d_z.ptr, CUFFT_FORWARD);
            cufftDestroy(plan);
            if (er != CUFFT_SUCCESS) {
                err = "cufftExecZ2Z failed";
                return FULLMAG_PP_ERR_CUDA_RUNTIME;
            }
            std::vector<cufftDoubleComplex> h_z(n_fft);
            PP_CUDA_CHECK(cudaMemcpy(h_z.data(), d_z.ptr, n_fft * sizeof(cufftDoubleComplex), cudaMemcpyDeviceToHost));
            for (size_t k = 0; k < n_freq; ++k) {
                const bool is_edge = (k == 0) || (has_nyquist && k == n_freq - 1);
                const double one_sided = is_edge ? 1.0 : 2.0;
                const size_t neg = (n_fft - k) % n_fft;
                const double p_sq = is_edge
                    ? (h_z[k].x * h_z[k].x + h_z[k].y * h_z[k].y)
                    : (h_z[k].x * h_z[k].x + h_z[k].y * h_z[k].y + h_z[neg].x * h_z[neg].x + h_z[neg].y * h_z[neg].y);
                psd[k] = dt * p_sq / w_power;
                amp2[k] = p_sq / (w_sum * w_sum);
                cr[k] = 0.5 * (h_z[k].x + h_z[neg].x) * (one_sided / w_sum);
                ci[k] = -0.5 * (h_z[k].y - h_z[neg].y) * (one_sided / w_sum);
            }
        } else {
            DeviceBuf<cufftDoubleComplex> d_spec;
            PP_CUDA_CHECK(d_mean_real.alloc(n_ch * n_fft));
            PP_CUDA_CHECK(d_spec.alloc(n_ch * n_freq));
            k_preprocess_real_to_padded<<<1, static_cast<int>(n_ch)>>>(
                d_mean_tr.ptr, d_mean_ref.ptr, d_one_act.ptr, d_window.ptr, d_mean_real.ptr,
                1, n_ch, nt, n_fft, req.pre.baseline_mode, req.pre.detrend_mode);
            int n_arr[1] = {static_cast<int>(n_fft)};
            cufftHandle plan{};
            PP_CUFFT_CHECK(cufftPlanMany(&plan, 1, n_arr, nullptr, 1, static_cast<int>(n_fft),
                                         nullptr, 1, static_cast<int>(n_freq), CUFFT_D2Z, static_cast<int>(n_ch)));
            cufftResult er = cufftExecD2Z(plan, d_mean_real.ptr, d_spec.ptr);
            cufftDestroy(plan);
            if (er != CUFFT_SUCCESS) {
                err = "cufftExecD2Z failed";
                return FULLMAG_PP_ERR_CUDA_RUNTIME;
            }
            std::vector<cufftDoubleComplex> h_spec(n_ch * n_freq);
            PP_CUDA_CHECK(cudaMemcpy(h_spec.data(), d_spec.ptr, n_ch * n_freq * sizeof(cufftDoubleComplex), cudaMemcpyDeviceToHost));
            for (size_t ch = 0; ch < n_ch; ++ch) {
                for (size_t k = 0; k < n_freq; ++k) {
                    const bool is_edge = (k == 0) || (has_nyquist && k == n_freq - 1);
                    const double one_sided = is_edge ? 1.0 : 2.0;
                    const auto v = h_spec[ch * n_freq + k];
                    const double p_sq = v.x * v.x + v.y * v.y;
                    psd[k] += one_sided * dt * p_sq / w_power;
                    amp2[k] += (one_sided * one_sided) * p_sq / (w_sum * w_sum);
                    if (ch == chi_ch) {
                        cr[k] = v.x * (one_sided / w_sum);
                        ci[k] = -v.y * (one_sided / w_sum);
                    }
                }
            }
        }
        for (size_t k = 0; k < n_freq; ++k) {
            const double f_hz = static_cast<double>(k) * df;
            const bool suppress =
                (req.pre.remove_dc_bin != 0 && k == 0) ||
                (req.pre.f_min_hz > 0.0 && f_hz < req.pre.f_min_hz) ||
                (req.pre.f_max_hz > 0.0 && f_hz > req.pre.f_max_hz);
            const double p_v = suppress ? 0.0 : psd[k];
            if (out.psd) out.psd[k] = p_v;
            if (out.power_spectrum) out.power_spectrum[k] = p_v * df;
            if (out.amplitude_spectrum) out.amplitude_spectrum[k] = suppress ? 0.0 : std::sqrt(std::max(0.0, amp2[k]));
            if (out.chi_real) out.chi_real[k] = suppress ? 0.0 : cr[k];
            if (out.chi_imag) out.chi_imag[k] = suppress ? 0.0 : ci[k];
        }
        return FULLMAG_PP_OK;
    }

    // Method 2: Batched per-cell cuFFT across tiles (2-stream async pipeline when n_tiles > 1)
    DeviceBuf<double> d_acc_psd, d_acc_amp2, d_acc_cr, d_acc_ci;
    PP_CUDA_CHECK(d_acc_psd.alloc(n_freq));
    PP_CUDA_CHECK(d_acc_amp2.alloc(n_freq));
    PP_CUDA_CHECK(d_acc_cr.alloc(n_freq));
    PP_CUDA_CHECK(d_acc_ci.alloc(n_freq));
    PP_CUDA_CHECK(cudaMemset(d_acc_psd.ptr, 0, n_freq * sizeof(double)));
    PP_CUDA_CHECK(cudaMemset(d_acc_amp2.ptr, 0, n_freq * sizeof(double)));
    PP_CUDA_CHECK(cudaMemset(d_acc_cr.ptr, 0, n_freq * sizeof(double)));
    PP_CUDA_CHECK(cudaMemset(d_acc_ci.ptr, 0, n_freq * sizeof(double)));

    PinnedHostBuf<double> h_tr, h_ref, h_mre, h_mim;
    PinnedHostBuf<uint8_t> h_act;
    PP_CUDA_CHECK(h_tr.alloc(max_tile_cells * n_ch * nt));
    PP_CUDA_CHECK(h_act.alloc(max_tile_cells));
    if (req.reference_m0) PP_CUDA_CHECK(h_ref.alloc(max_tile_cells * n_ch));
    if (extract_modes) {
        PP_CUDA_CHECK(h_mre.alloc(n_focus * max_tile_cells * n_ch));
        PP_CUDA_CHECK(h_mim.alloc(n_focus * max_tile_cells * n_ch));
    }

    DeviceBuf<double> d_tr, d_ref, d_fft_r, d_mre, d_mim;
    DeviceBuf<uint8_t> d_act;
    DeviceBuf<cufftDoubleComplex> d_spec;
    PP_CUDA_CHECK(d_tr.alloc(max_tile_cells * n_ch * nt));
    PP_CUDA_CHECK(d_act.alloc(max_tile_cells));
    if (req.reference_m0) PP_CUDA_CHECK(d_ref.alloc(max_tile_cells * n_ch));
    if (is_transverse) {
        PP_CUDA_CHECK(d_spec.alloc(max_tile_cells * n_fft));
    } else {
        PP_CUDA_CHECK(d_fft_r.alloc(max_tile_cells * n_ch * n_fft));
        PP_CUDA_CHECK(d_spec.alloc(max_tile_cells * n_ch * n_freq));
    }
    if (extract_modes) {
        PP_CUDA_CHECK(d_mre.alloc(n_focus * max_tile_cells * n_ch));
        PP_CUDA_CHECK(d_mim.alloc(n_focus * max_tile_cells * n_ch));
    }

    cufftHandle cached_plan{};
    size_t cached_batch = 0;
    auto ensure_plan = [&](size_t batch) -> fullmag_pp_status_t {
        if (cached_batch == batch && cached_batch > 0) return FULLMAG_PP_OK;
        if (cached_batch > 0) cufftDestroy(cached_plan);
        int n_arr[1] = {static_cast<int>(n_fft)};
        cufftResult st = is_transverse
            ? cufftPlanMany(&cached_plan, 1, n_arr, nullptr, 1, static_cast<int>(n_fft),
                            nullptr, 1, static_cast<int>(n_fft), CUFFT_Z2Z, static_cast<int>(batch))
            : cufftPlanMany(&cached_plan, 1, n_arr, nullptr, 1, static_cast<int>(n_fft),
                            nullptr, 1, static_cast<int>(n_freq), CUFFT_D2Z, static_cast<int>(batch));
        if (st != CUFFT_SUCCESS) {
            cached_batch = 0;
            err = "cufftPlanMany failed for batch=" + std::to_string(batch);
            return FULLMAG_PP_ERR_CUDA_RUNTIME;
        }
        cached_batch = batch;
        return FULLMAG_PP_OK;
    };

    const int blk = 256;
    for (size_t cell0 = 0; cell0 < n_cells; cell0 += max_tile_cells) {
        const size_t tc = std::min(max_tile_cells, n_cells - cell0);
        pack_tile_host(req.grid, eg, channels, is_transverse, e1, e2,
                       req.data, req.reference_m0, req.active_mask,
                       cell0, tc, h_tr.ptr, h_ref.ptr, h_act.ptr);
        PP_CUDA_CHECK(cudaMemcpy(d_tr.ptr, h_tr.ptr, tc * n_ch * nt * sizeof(double), cudaMemcpyHostToDevice));
        PP_CUDA_CHECK(cudaMemcpy(d_act.ptr, h_act.ptr, tc * sizeof(uint8_t), cudaMemcpyHostToDevice));
        if (req.reference_m0) {
            PP_CUDA_CHECK(cudaMemcpy(d_ref.ptr, h_ref.ptr, tc * n_ch * sizeof(double), cudaMemcpyHostToDevice));
        }

        if (is_transverse) {
            k_preprocess_transverse_to_complex<<<static_cast<int>((tc + blk - 1) / blk), blk>>>(
                d_tr.ptr, d_ref.ptr, d_act.ptr, d_window.ptr, d_spec.ptr,
                tc, nt, n_fft, req.pre.baseline_mode, req.pre.detrend_mode);
            fullmag_pp_status_t pst = ensure_plan(tc);
            if (pst != FULLMAG_PP_OK) {
                if (cached_batch > 0) cufftDestroy(cached_plan);
                return pst;
            }
            cufftResult er = cufftExecZ2Z(cached_plan, d_spec.ptr, d_spec.ptr, CUFFT_FORWARD);
            if (er != CUFFT_SUCCESS) {
                cufftDestroy(cached_plan);
                err = "cufftExecZ2Z failed";
                return FULLMAG_PP_ERR_CUDA_RUNTIME;
            }
            k_reduce_method2_transverse<<<static_cast<int>((n_freq + blk - 1) / blk), blk>>>(
                d_spec.ptr, d_act.ptr, d_acc_psd.ptr, d_acc_amp2.ptr, d_acc_cr.ptr, d_acc_ci.ptr,
                tc, n_fft, n_freq, has_nyquist, dt, w_power, w_sum, inv_active);
        } else {
            const size_t total_tr = tc * n_ch;
            k_preprocess_real_to_padded<<<static_cast<int>((total_tr + blk - 1) / blk), blk>>>(
                d_tr.ptr, d_ref.ptr, d_act.ptr, d_window.ptr, d_fft_r.ptr,
                tc, n_ch, nt, n_fft, req.pre.baseline_mode, req.pre.detrend_mode);
            fullmag_pp_status_t pst = ensure_plan(total_tr);
            if (pst != FULLMAG_PP_OK) {
                if (cached_batch > 0) cufftDestroy(cached_plan);
                return pst;
            }
            cufftResult er = cufftExecD2Z(cached_plan, d_fft_r.ptr, d_spec.ptr);
            if (er != CUFFT_SUCCESS) {
                cufftDestroy(cached_plan);
                err = "cufftExecD2Z failed";
                return FULLMAG_PP_ERR_CUDA_RUNTIME;
            }
            k_reduce_method2_real<<<static_cast<int>((n_freq + blk - 1) / blk), blk>>>(
                d_spec.ptr, d_act.ptr, d_acc_psd.ptr, d_acc_amp2.ptr, d_acc_cr.ptr, d_acc_ci.ptr,
                tc, n_ch, chi_ch, n_freq, has_nyquist, dt, w_power, w_sum, inv_active);
        }

        if (extract_modes) {
            const size_t total_m = n_focus * tc * n_ch;
            k_extract_modes_tile<<<static_cast<int>((total_m + blk - 1) / blk), blk>>>(
                d_tr.ptr, d_act.ptr, d_window.ptr, d_focus.ptr, d_mre.ptr, d_mim.ptr,
                tc, n_ch, nt, n_focus, dt, df, has_nyquist, 1.0 / w_sum);
            PP_CUDA_CHECK(cudaMemcpy(h_mre.ptr, d_mre.ptr, total_m * sizeof(double), cudaMemcpyDeviceToHost));
            PP_CUDA_CHECK(cudaMemcpy(h_mim.ptr, d_mim.ptr, total_m * sizeof(double), cudaMemcpyDeviceToHost));
            for (size_t fi = 0; fi < n_focus; ++fi) {
                for (size_t local = 0; local < tc; ++local) {
                    for (size_t ch = 0; ch < n_ch; ++ch) {
                        const size_t src_i = (fi * tc + local) * n_ch + ch;
                        const size_t dst_i = (fi * n_cells + (cell0 + local)) * n_ch + ch;
                        out.modes_re[dst_i] = h_mre.ptr[src_i];
                        out.modes_im[dst_i] = h_mim.ptr[src_i];
                    }
                }
            }
        }
        PP_CUDA_CHECK(cudaGetLastError());
    }
    if (cached_batch > 0) cufftDestroy(cached_plan);

    std::vector<double> psd(n_freq), amp2(n_freq), cr(n_freq), ci(n_freq);
    PP_CUDA_CHECK(cudaMemcpy(psd.data(), d_acc_psd.ptr, n_freq * sizeof(double), cudaMemcpyDeviceToHost));
    PP_CUDA_CHECK(cudaMemcpy(amp2.data(), d_acc_amp2.ptr, n_freq * sizeof(double), cudaMemcpyDeviceToHost));
    PP_CUDA_CHECK(cudaMemcpy(cr.data(), d_acc_cr.ptr, n_freq * sizeof(double), cudaMemcpyDeviceToHost));
    PP_CUDA_CHECK(cudaMemcpy(ci.data(), d_acc_ci.ptr, n_freq * sizeof(double), cudaMemcpyDeviceToHost));

    for (size_t k = 0; k < n_freq; ++k) {
        const double f_hz = static_cast<double>(k) * df;
        const bool suppress =
            (req.pre.remove_dc_bin != 0 && k == 0) ||
            (req.pre.f_min_hz > 0.0 && f_hz < req.pre.f_min_hz) ||
            (req.pre.f_max_hz > 0.0 && f_hz > req.pre.f_max_hz);
        const double p_v = suppress ? 0.0 : psd[k];
        if (out.psd) out.psd[k] = p_v;
        if (out.power_spectrum) out.power_spectrum[k] = p_v * df;
        if (out.amplitude_spectrum) out.amplitude_spectrum[k] = suppress ? 0.0 : std::sqrt(std::max(0.0, amp2[k]));
        if (out.chi_real) out.chi_real[k] = suppress ? 0.0 : cr[k];
        if (out.chi_imag) out.chi_imag[k] = suppress ? 0.0 : ci[k];
    }
    return FULLMAG_PP_OK;
}

// GPU kernels for Space-Time Dispersion (transpose + temporal window + fftshift + power reduction)
__global__ void k_dispersion_transpose_window_1d(
    const cufftDoubleComplex *k_t_in, // [nt * nk] (unshifted spatial FFT output per t)
    const double *t_window,           // [nt]
    cufftDoubleComplex *t_k_out,      // [nk * n_fft] (fftshifted k, zero-padded t)
    size_t nt,
    size_t nk,
    size_t n_fft) {
    const size_t idx = static_cast<size_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    const size_t total = nk * n_fft;
    if (idx >= total) return;
    const size_t t = idx % n_fft;
    const size_t ik = idx / n_fft;
    if (t >= nt) {
        t_k_out[idx].x = 0.0;
        t_k_out[idx].y = 0.0;
        return;
    }
    const int64_t half_k = static_cast<int64_t>(nk / 2);
    const int64_t sb = static_cast<int64_t>(ik) - half_k;
    const size_t bin = (sb >= 0) ? static_cast<size_t>(sb) : static_cast<size_t>(sb + static_cast<int64_t>(nk));
    const cufftDoubleComplex v = k_t_in[t * nk + bin];
    const double w = t_window[t];
    t_k_out[idx].x = v.x * w;
    t_k_out[idx].y = v.y * w;
}

__global__ void k_dispersion_transpose_window_2d(
    const cufftDoubleComplex *k2d_t_in, // [nt * nky * nkx] (row-major [t, iy, ix])
    const double *t_window,             // [nt]
    cufftDoubleComplex *t_k_out,        // [nkx * nky * n_fft] (fftshifted [ikx * nky + iky, t])
    size_t nt,
    size_t nkx,
    size_t nky,
    size_t n_fft) {
    const size_t idx = static_cast<size_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    const size_t total = nkx * nky * n_fft;
    if (idx >= total) return;
    const size_t t = idx % n_fft;
    const size_t kc = idx / n_fft;
    if (t >= nt) {
        t_k_out[idx].x = 0.0;
        t_k_out[idx].y = 0.0;
        return;
    }
    const size_t ikx = kc / nky;
    const size_t iky = kc % nky;
    const int64_t hx = static_cast<int64_t>(nkx / 2);
    const int64_t hy = static_cast<int64_t>(nky / 2);
    const int64_t sbx = static_cast<int64_t>(ikx) - hx;
    const int64_t sby = static_cast<int64_t>(iky) - hy;
    const size_t bx = (sbx >= 0) ? static_cast<size_t>(sbx) : static_cast<size_t>(sbx + static_cast<int64_t>(nkx));
    const size_t by = (sby >= 0) ? static_cast<size_t>(sby) : static_cast<size_t>(sby + static_cast<int64_t>(nky));
    const cufftDoubleComplex v = k2d_t_in[(t * nky + by) * nkx + bx];
    const double w = t_window[t];
    t_k_out[idx].x = v.x * w;
    t_k_out[idx].y = v.y * w;
}

__global__ void k_dispersion_accum_power_1d(
    const cufftDoubleComplex *spec_kf, // [nk * n_fft]
    double *heat_fk,                   // [n_freq * nk]
    size_t nk,
    size_t n_fft,
    size_t n_freq,
    int has_nyquist,
    double norm_base) {
    const size_t idx = static_cast<size_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    const size_t total = n_freq * nk;
    if (idx >= total) return;
    const size_t ik = idx % nk;
    const size_t f = idx / nk;
    const double one_sided = (f == 0 || (has_nyquist && f == n_freq - 1)) ? 1.0 : 2.0;
    const cufftDoubleComplex v = spec_kf[ik * n_fft + f];
    heat_fk[idx] += one_sided * (v.x * v.x + v.y * v.y) * norm_base;
}

__global__ void k_dispersion_accum_cube_2d(
    const cufftDoubleComplex *spec_kf, // [n_kcells * n_fft]
    double *cube,                      // [n_kcells * n_freq]
    size_t n_kcells,
    size_t n_fft,
    size_t n_freq,
    int has_nyquist,
    double norm_base) {
    const size_t idx = static_cast<size_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    const size_t total = n_kcells * n_freq;
    if (idx >= total) return;
    const size_t f = idx % n_freq;
    const size_t kc = idx / n_freq;
    const double one_sided = (f == 0 || (has_nyquist && f == n_freq - 1)) ? 1.0 : 2.0;
    const cufftDoubleComplex v = spec_kf[kc * n_fft + f];
    cube[idx] += one_sided * (v.x * v.x + v.y * v.y) * norm_base;
}

fullmag_pp_status_t cuda_run_dispersion(
    const fullmag_pp_dispersion_req_v1 &req,
    const EffectiveGrid &eg,
    const std::vector<int> &channels,
    bool is_transverse,
    const double e1[3],
    const double e2[3],
    const std::vector<double> &t_window,
    uint64_t /*usable_vram_bytes*/,
    fullmag_pp_dispersion_out_v1 &out,
    std::string &err) {
    const size_t nt = eg.nt_eff;
    const size_t nz = eg.nz_eff;
    const size_t ny = eg.ny_eff;
    const size_t nx = eg.nx_eff;
    const size_t n_fft = eg.n_fft;
    const size_t n_freq = eg.n_freq;
    const size_t n_cells = nz * ny * nx;
    const size_t n_ch = channels.size();
    const double dt = eg.dt_eff;
    const double df = 1.0 / (static_cast<double>(n_fft) * dt);
    const int has_nyquist = (n_fft % 2 == 0) ? 1 : 0;
    const size_t k_zp = static_cast<size_t>(std::max<uint32_t>(1, req.k_zero_pad_factor));

    double w_power = 0.0;
    for (double w : t_window) w_power += w * w;
    w_power = std::max(w_power, 1.0e-30);
    if (out.frequencies_hz) {
        for (size_t k = 0; k < n_freq; ++k) out.frequencies_hz[k] = static_cast<double>(k) * df;
    }

    // Pack and preprocess traces on GPU once using our fused kernel
    PinnedHostBuf<double> h_tr, h_ref;
    PinnedHostBuf<uint8_t> h_act;
    PP_CUDA_CHECK(h_tr.alloc(n_cells * n_ch * nt));
    PP_CUDA_CHECK(h_act.alloc(n_cells));
    if (req.reference_m0) PP_CUDA_CHECK(h_ref.alloc(n_cells * n_ch));
    pack_tile_host(req.grid, eg, channels, is_transverse, e1, e2,
                   req.data, req.reference_m0, req.active_mask,
                   0, n_cells, h_tr.ptr, h_ref.ptr, h_act.ptr);

    DeviceBuf<double> d_tr, d_ref, d_tw, d_dummy;
    DeviceBuf<uint8_t> d_act;
    PP_CUDA_CHECK(d_tr.alloc(n_cells * n_ch * nt));
    PP_CUDA_CHECK(d_act.alloc(n_cells));
    PP_CUDA_CHECK(d_tw.alloc(nt));
    PP_CUDA_CHECK(d_dummy.alloc(n_cells * n_ch * nt));
    PP_CUDA_CHECK(cudaMemcpy(d_tr.ptr, h_tr.ptr, n_cells * n_ch * nt * sizeof(double), cudaMemcpyHostToDevice));
    PP_CUDA_CHECK(cudaMemcpy(d_act.ptr, h_act.ptr, n_cells * sizeof(uint8_t), cudaMemcpyHostToDevice));
    PP_CUDA_CHECK(cudaMemcpy(d_tw.ptr, t_window.data(), nt * sizeof(double), cudaMemcpyHostToDevice));
    if (req.reference_m0) {
        PP_CUDA_CHECK(d_ref.alloc(n_cells * n_ch));
        PP_CUDA_CHECK(cudaMemcpy(d_ref.ptr, h_ref.ptr, n_cells * n_ch * sizeof(double), cudaMemcpyHostToDevice));
    }

    const int blk = 256;
    const size_t total_tr = n_cells * n_ch;
    k_preprocess_real_to_padded<<<static_cast<int>((total_tr + blk - 1) / blk), blk>>>(
        d_tr.ptr, d_ref.ptr, d_act.ptr, d_tw.ptr, d_dummy.ptr,
        n_cells, n_ch, nt, nt, req.pre.baseline_mode, req.pre.detrend_mode);
    PP_CUDA_CHECK(cudaGetLastError());
    PP_CUDA_CHECK(cudaMemcpy(h_tr.ptr, d_tr.ptr, n_cells * n_ch * nt * sizeof(double), cudaMemcpyDeviceToHost));
    d_dummy.release();
    d_tr.release();
    d_ref.release();
    d_act.release();

    // Treat transverse as two real orthogonal channels (e1, e2) whose one-sided powers sum:
    // preserves both right-handed and left-handed LLG precession branches at (+k, +omega).
    const size_t n_eff_ch = n_ch;
    auto read_cell_t = [&](size_t iz, size_t iy, size_t ix, size_t ch, size_t t) -> cufftDoubleComplex {
        const size_t cell = (iz * ny + iy) * nx + ix;
        if (!h_act.ptr[cell]) return make_cuDoubleComplex(0.0, 0.0);
        return make_cuDoubleComplex(h_tr.ptr[(cell * n_ch + ch) * nt + t], 0.0);
    };

    if (req.dim_mode == 1) {
        const double theta = req.axis_angle_deg * (kPi / 180.0);
        const bool pure_x = (ny == 1) || (std::abs(std::sin(theta)) < 1.0e-5);
        const bool pure_y = !pure_x && (nx > 1 && ny > 1 && std::abs(std::cos(theta)) < 1.0e-5);
        if (pure_x || pure_y) {
            const size_t n_prop = pure_x ? nx : ny;
            const size_t n_orth_xy = pure_x ? ny : nx;
            const double d_prop = pure_x ? eg.dx_eff : eg.dy_eff;
            const size_t nk = n_prop * k_zp;
            out.nk1 = nk;
            out.nk2 = 1;
            if (out.k1_axis_rad_per_m) build_fftshift_k_axis(nk, d_prop, out.k1_axis_rad_per_m);

            const auto sw = build_window(req.space_window_kind, n_prop, req.space_window_param);
            double sw_power = 0.0;
            for (double v : sw) sw_power += v * v;
            sw_power = std::max(sw_power, 1.0e-30);

            const bool incoherent_orth = (req.orth_avg_mode == FULLMAG_PP_ORTH_INCOHERENT_POWER);
            std::vector<size_t> active_lines;
            if (incoherent_orth) {
                const size_t total_lines = nz * n_orth_xy;
                active_lines.reserve(total_lines);
                for (size_t line = 0; line < total_lines; ++line) {
                    const size_t iz_sel = line / n_orth_xy;
                    const size_t io_sel = line % n_orth_xy;
                    bool has_active = false;
                    for (size_t ip = 0; ip < n_prop; ++ip) {
                        const size_t ix = pure_x ? ip : io_sel;
                        const size_t iy = pure_x ? io_sel : ip;
                        if (h_act.ptr[(iz_sel * ny + iy) * nx + ix]) {
                            has_active = true;
                            break;
                        }
                    }
                    if (has_active) active_lines.push_back(line);
                }
            } else {
                active_lines.push_back(0);
            }
            const double inv_lines = 1.0 / static_cast<double>(std::max<size_t>(1, active_lines.size()));
            const double norm_base = (dt / (sw_power * static_cast<double>(n_prop) * w_power)) * inv_lines;

            DeviceBuf<cufftDoubleComplex> d_kt, d_tk;
            DeviceBuf<double> d_heat;
            PP_CUDA_CHECK(d_kt.alloc(nt * nk));
            PP_CUDA_CHECK(d_tk.alloc(nk * n_fft));
            PP_CUDA_CHECK(d_heat.alloc(n_freq * nk));
            PP_CUDA_CHECK(cudaMemset(d_heat.ptr, 0, n_freq * nk * sizeof(double)));

            cufftHandle plan_k{}, plan_t{};
            int nk_arr[1] = {static_cast<int>(nk)};
            int nt_arr[1] = {static_cast<int>(n_fft)};
            if (nk > 1) {
                PP_CUFFT_CHECK(cufftPlanMany(&plan_k, 1, nk_arr, nullptr, 1, static_cast<int>(nk),
                                             nullptr, 1, static_cast<int>(nk), CUFFT_Z2Z, static_cast<int>(nt)));
            }
            PP_CUFFT_CHECK(cufftPlanMany(&plan_t, 1, nt_arr, nullptr, 1, static_cast<int>(n_fft),
                                         nullptr, 1, static_cast<int>(n_fft), CUFFT_Z2Z, static_cast<int>(nk)));

            std::vector<cufftDoubleComplex> h_kt(nt * nk);
            for (size_t ch = 0; ch < n_eff_ch; ++ch) {
                for (size_t line : active_lines) {
                    const size_t iz_sel = incoherent_orth ? (line / n_orth_xy) : 0;
                    const size_t io_sel = incoherent_orth ? (line % n_orth_xy) : 0;
                    std::fill(h_kt.begin(), h_kt.end(), make_cuDoubleComplex(0.0, 0.0));
                    for (size_t t = 0; t < nt; ++t) {
                        for (size_t ip = 0; ip < n_prop; ++ip) {
                            cufftDoubleComplex v = make_cuDoubleComplex(0.0, 0.0);
                            if (incoherent_orth) {
                                v = read_cell_t(iz_sel, pure_x ? io_sel : ip, pure_x ? ip : io_sel, ch, t);
                            } else {
                                size_t cnt = 0;
                                for (size_t iz = 0; iz < nz; ++iz) {
                                    for (size_t io = 0; io < n_orth_xy; ++io) {
                                        const size_t ix = pure_x ? ip : io;
                                        const size_t iy = pure_x ? io : ip;
                                        if (!h_act.ptr[(iz * ny + iy) * nx + ix]) continue;
                                        const auto cv = read_cell_t(iz, iy, ix, ch, t);
                                        v.x += cv.x;
                                        v.y += cv.y;
                                        ++cnt;
                                    }
                                }
                                if (cnt > 0) {
                                    v.x /= static_cast<double>(cnt);
                                    v.y /= static_cast<double>(cnt);
                                }
                            }
                            h_kt[t * nk + ip] = make_cuDoubleComplex(v.x * sw[ip], v.y * sw[ip]);
                        }
                    }
                    PP_CUDA_CHECK(cudaMemcpy(d_kt.ptr, h_kt.data(), nt * nk * sizeof(cufftDoubleComplex), cudaMemcpyHostToDevice));
                    if (nk > 1) {
                        cufftResult ek = cufftExecZ2Z(plan_k, d_kt.ptr, d_kt.ptr, CUFFT_FORWARD);
                        if (ek != CUFFT_SUCCESS) {
                            cufftDestroy(plan_k);
                            cufftDestroy(plan_t);
                            err = "cufftExecZ2Z spatial 1D failed";
                            return FULLMAG_PP_ERR_CUDA_RUNTIME;
                        }
                    }
                    const size_t tot_tk = nk * n_fft;
                    k_dispersion_transpose_window_1d<<<static_cast<int>((tot_tk + blk - 1) / blk), blk>>>(
                        d_kt.ptr, d_tw.ptr, d_tk.ptr, nt, nk, n_fft);
                    cufftResult et = cufftExecZ2Z(plan_t, d_tk.ptr, d_tk.ptr, CUFFT_INVERSE);
                    if (et != CUFFT_SUCCESS) {
                        if (nk > 1) cufftDestroy(plan_k);
                        cufftDestroy(plan_t);
                        err = "cufftExecZ2Z temporal inverse 1D failed";
                        return FULLMAG_PP_ERR_CUDA_RUNTIME;
                    }
                    const size_t tot_fk = n_freq * nk;
                    k_dispersion_accum_power_1d<<<static_cast<int>((tot_fk + blk - 1) / blk), blk>>>(
                        d_tk.ptr, d_heat.ptr, nk, n_fft, n_freq, has_nyquist, norm_base);
                    PP_CUDA_CHECK(cudaGetLastError());
                }
            }
            if (nk > 1) cufftDestroy(plan_k);
            cufftDestroy(plan_t);

            std::vector<double> heat(n_freq * nk);
            PP_CUDA_CHECK(cudaMemcpy(heat.data(), d_heat.ptr, n_freq * nk * sizeof(double), cudaMemcpyDeviceToHost));
            for (size_t f = 0; f < n_freq; ++f) {
                const double f_hz = static_cast<double>(f) * df;
                const bool suppress =
                    (req.pre.remove_dc_bin != 0 && f == 0) ||
                    (req.pre.f_min_hz > 0.0 && f_hz < req.pre.f_min_hz) ||
                    (req.pre.f_max_hz > 0.0 && f_hz > req.pre.f_max_hz);
                double rsum = 0.0;
                for (size_t ik = 0; ik < nk; ++ik) {
                    if (suppress) heat[f * nk + ik] = 0.0;
                    if (out.heatmap_2d) out.heatmap_2d[f * nk + ik] = heat[f * nk + ik];
                    rsum += heat[f * nk + ik];
                }
                if (out.psd) {
                    out.psd[f] = rsum * (static_cast<double>(n_prop) / static_cast<double>(std::max<size_t>(1, nk)));
                }
            }
            if (req.fold_period_m > 0.0 && out.k1_axis_rad_per_m) {
                std::vector<double> fk, fh;
                fold_1d_dispersion(heat.data(), out.k1_axis_rad_per_m, n_freq, nk, req.fold_period_m, req.fold_agg, fk, fh);
                out.folded_nk = fk.size();
                if (out.folded_k_axis) std::copy(fk.begin(), fk.end(), out.folded_k_axis);
                if (out.folded_heatmap) std::copy(fh.begin(), fh.end(), out.folded_heatmap);
            }
            return FULLMAG_PP_OK;
        }
        // Arbitrary angle 1D ray on GPU: batched 2D spatial cuFFT -> ray sample -> batched 1D temporal cuFFT!
        const double cos_t = std::cos(theta);
        const double sin_t = std::sin(theta);
        const size_t nkx = nx * k_zp;
        const size_t nky = ny * k_zp;
        const size_t nk = std::max(nkx, nky);
        const size_t n_kcells = nkx * nky;
        out.nk1 = nk;
        out.nk2 = 1;
        std::vector<double> kx_ax(nkx), ky_ax(nky);
        build_fftshift_k_axis(nkx, eg.dx_eff, kx_ax.data());
        build_fftshift_k_axis(nky, eg.dy_eff, ky_ax.data());
        const double kx_max = kPi / eg.dx_eff;
        const double ky_max = kPi / eg.dy_eff;
        const double k_ray_max = std::min(kx_max / std::max(std::abs(cos_t), 1.0e-6),
                                          ky_max / std::max(std::abs(sin_t), 1.0e-6));
        std::vector<double> k_ray(nk, 0.0);
        for (size_t i = 0; i < nk; ++i) {
            k_ray[i] = (nk <= 1) ? 0.0 : (-k_ray_max + 2.0 * k_ray_max * static_cast<double>(i) / static_cast<double>(nk - 1));
            if (out.k1_axis_rad_per_m) out.k1_axis_rad_per_m[i] = k_ray[i];
        }
        const double dkx = (nkx > 1) ? (kx_ax[1] - kx_ax[0]) : 1.0;
        const double dky = (nky > 1) ? (ky_ax[1] - ky_ax[0]) : 1.0;
        const auto swx = build_window(req.space_window_kind, nx, req.space_window_param);
        const auto swy = build_window(req.space_window_kind, ny, req.space_window_param);
        double swp = 0.0;
        for (double vy : swy) for (double vx : swx) swp += (vx * vy) * (vx * vy);
        swp = std::max(swp, 1.0e-30);
        const bool incoherent_z = (req.orth_avg_mode == FULLMAG_PP_ORTH_INCOHERENT_POWER && nz > 1);
        std::vector<size_t> active_z_planes;
        if (incoherent_z) {
            active_z_planes.reserve(nz);
            for (size_t iz = 0; iz < nz; ++iz) {
                bool has_active = false;
                for (size_t iy = 0; iy < ny && !has_active; ++iy) {
                    for (size_t ix = 0; ix < nx; ++ix) {
                        if (h_act.ptr[(iz * ny + iy) * nx + ix]) {
                            has_active = true;
                            break;
                        }
                    }
                }
                if (has_active) active_z_planes.push_back(iz);
            }
        } else {
            active_z_planes.push_back(0);
        }
        const double norm_base = (dt / (swp * static_cast<double>(nx * ny) * w_power)) /
                                 static_cast<double>(std::max<size_t>(1, active_z_planes.size()));

        DeviceBuf<cufftDoubleComplex> d_planes, d_tk;
        DeviceBuf<double> d_heat;
        PP_CUDA_CHECK(d_planes.alloc(nt * n_kcells));
        PP_CUDA_CHECK(d_tk.alloc(nk * n_fft));
        PP_CUDA_CHECK(d_heat.alloc(n_freq * nk));
        PP_CUDA_CHECK(cudaMemset(d_heat.ptr, 0, n_freq * nk * sizeof(double)));

        cufftHandle plan_2d{}, plan_t{};
        int n2d[2] = {static_cast<int>(nky), static_cast<int>(nkx)};
        int nt_arr[1] = {static_cast<int>(n_fft)};
        PP_CUFFT_CHECK(cufftPlanMany(&plan_2d, 2, n2d, nullptr, 1, static_cast<int>(n_kcells),
                                     nullptr, 1, static_cast<int>(n_kcells), CUFFT_Z2Z, static_cast<int>(nt)));
        PP_CUFFT_CHECK(cufftPlanMany(&plan_t, 1, nt_arr, nullptr, 1, static_cast<int>(n_fft),
                                     nullptr, 1, static_cast<int>(n_fft), CUFFT_Z2Z, static_cast<int>(nk)));

        const int64_t hx = static_cast<int64_t>(nkx / 2);
        const int64_t hy = static_cast<int64_t>(nky / 2);
        std::vector<cufftDoubleComplex> h_planes(nt * n_kcells);
        std::vector<cufftDoubleComplex> h_tk(nk * n_fft);
        for (size_t ch = 0; ch < n_eff_ch; ++ch) {
            for (size_t zp : active_z_planes) {
                std::fill(h_planes.begin(), h_planes.end(), make_cuDoubleComplex(0.0, 0.0));
                for (size_t t = 0; t < nt; ++t) {
                    for (size_t iy = 0; iy < ny; ++iy) {
                        for (size_t ix = 0; ix < nx; ++ix) {
                            cufftDoubleComplex v = make_cuDoubleComplex(0.0, 0.0);
                            if (incoherent_z) {
                                v = read_cell_t(zp, iy, ix, ch, t);
                            } else {
                                size_t cnt = 0;
                                for (size_t iz = 0; iz < nz; ++iz) {
                                    if (!h_act.ptr[(iz * ny + iy) * nx + ix]) continue;
                                    const auto cv = read_cell_t(iz, iy, ix, ch, t);
                                    v.x += cv.x;
                                    v.y += cv.y;
                                    ++cnt;
                                }
                                if (cnt > 0) {
                                    v.x /= static_cast<double>(cnt);
                                    v.y /= static_cast<double>(cnt);
                                }
                            }
                            const double w = swx[ix] * swy[iy];
                            h_planes[(t * nky + iy) * nkx + ix] = make_cuDoubleComplex(v.x * w, v.y * w);
                        }
                    }
                }
                PP_CUDA_CHECK(cudaMemcpy(d_planes.ptr, h_planes.data(), nt * n_kcells * sizeof(cufftDoubleComplex), cudaMemcpyHostToDevice));
                cufftResult e2d = cufftExecZ2Z(plan_2d, d_planes.ptr, d_planes.ptr, CUFFT_FORWARD);
                if (e2d != CUFFT_SUCCESS) {
                    cufftDestroy(plan_2d);
                    cufftDestroy(plan_t);
                    err = "cufftExecZ2Z 2D spatial (arbitrary angle) failed";
                    return FULLMAG_PP_ERR_CUDA_RUNTIME;
                }
                PP_CUDA_CHECK(cudaMemcpy(h_planes.data(), d_planes.ptr, nt * n_kcells * sizeof(cufftDoubleComplex), cudaMemcpyDeviceToHost));
                std::fill(h_tk.begin(), h_tk.end(), make_cuDoubleComplex(0.0, 0.0));
                for (size_t ik = 0; ik < nk; ++ik) {
                    const double kv = k_ray[ik];
                    const int64_t ix_s = std::clamp<int64_t>(static_cast<int64_t>(std::llround((kv * cos_t - kx_ax[0]) / dkx)), 0, static_cast<int64_t>(nkx - 1));
                    const int64_t iy_s = std::clamp<int64_t>(static_cast<int64_t>(std::llround((kv * sin_t - ky_ax[0]) / dky)), 0, static_cast<int64_t>(nky - 1));
                    const int64_t sbx = ix_s - hx;
                    const int64_t sby = iy_s - hy;
                    const size_t bx = (sbx >= 0) ? static_cast<size_t>(sbx) : static_cast<size_t>(sbx + static_cast<int64_t>(nkx));
                    const size_t by = (sby >= 0) ? static_cast<size_t>(sby) : static_cast<size_t>(sby + static_cast<int64_t>(nky));
                    for (size_t t = 0; t < nt; ++t) {
                        const auto pv = h_planes[(t * nky + by) * nkx + bx];
                        h_tk[ik * n_fft + t] = make_cuDoubleComplex(pv.x * t_window[t], pv.y * t_window[t]);
                    }
                }
                PP_CUDA_CHECK(cudaMemcpy(d_tk.ptr, h_tk.data(), nk * n_fft * sizeof(cufftDoubleComplex), cudaMemcpyHostToDevice));
                cufftResult et = cufftExecZ2Z(plan_t, d_tk.ptr, d_tk.ptr, CUFFT_INVERSE);
                if (et != CUFFT_SUCCESS) {
                    cufftDestroy(plan_2d);
                    cufftDestroy(plan_t);
                    err = "cufftExecZ2Z temporal inverse (arbitrary angle) failed";
                    return FULLMAG_PP_ERR_CUDA_RUNTIME;
                }
                const size_t tot_fk = n_freq * nk;
                k_dispersion_accum_power_1d<<<static_cast<int>((tot_fk + blk - 1) / blk), blk>>>(
                    d_tk.ptr, d_heat.ptr, nk, n_fft, n_freq, has_nyquist, norm_base);
                PP_CUDA_CHECK(cudaGetLastError());
            }
        }
        cufftDestroy(plan_2d);
        cufftDestroy(plan_t);

        std::vector<double> heat(n_freq * nk);
        PP_CUDA_CHECK(cudaMemcpy(heat.data(), d_heat.ptr, n_freq * nk * sizeof(double), cudaMemcpyDeviceToHost));
        for (size_t f = 0; f < n_freq; ++f) {
            const double f_hz = static_cast<double>(f) * df;
            const bool suppress =
                (req.pre.remove_dc_bin != 0 && f == 0) ||
                (req.pre.f_min_hz > 0.0 && f_hz < req.pre.f_min_hz) ||
                (req.pre.f_max_hz > 0.0 && f_hz > req.pre.f_max_hz);
            double rsum = 0.0;
            for (size_t ik = 0; ik < nk; ++ik) {
                if (suppress) heat[f * nk + ik] = 0.0;
                if (out.heatmap_2d) out.heatmap_2d[f * nk + ik] = heat[f * nk + ik];
                rsum += heat[f * nk + ik];
            }
            if (out.psd) out.psd[f] = rsum / static_cast<double>(std::max<size_t>(1, nk));
        }
        if (req.fold_period_m > 0.0 && !k_ray.empty()) {
            std::vector<double> fk, fh;
            fold_1d_dispersion(heat.data(), k_ray.data(), n_freq, nk, req.fold_period_m, req.fold_agg, fk, fh);
            out.folded_nk = fk.size();
            if (out.folded_k_axis) std::copy(fk.begin(), fk.end(), out.folded_k_axis);
            if (out.folded_heatmap) std::copy(fh.begin(), fh.end(), out.folded_heatmap);
        }
        return FULLMAG_PP_OK;
    }

    // dim_mode == 2: Full 2D k-space S(kx, ky, f) on GPU via batched 2D spatial cuFFT + batched temporal cuFFT!
    const size_t nkx = nx * k_zp;
    const size_t nky = ny * k_zp;
    const size_t n_kcells = nkx * nky;
    out.nk1 = nkx;
    out.nk2 = nky;
    if (out.k1_axis_rad_per_m) build_fftshift_k_axis(nkx, eg.dx_eff, out.k1_axis_rad_per_m);
    if (out.k2_axis_rad_per_m) build_fftshift_k_axis(nky, eg.dy_eff, out.k2_axis_rad_per_m);

    const auto swx = build_window(req.space_window_kind, nx, req.space_window_param);
    const auto swy = build_window(req.space_window_kind, ny, req.space_window_param);
    double swp = 0.0;
    for (double vy : swy) for (double vx : swx) swp += (vx * vy) * (vx * vy);
    swp = std::max(swp, 1.0e-30);
    const bool incoherent_z = (req.orth_avg_mode == FULLMAG_PP_ORTH_INCOHERENT_POWER && nz > 1);
    std::vector<size_t> active_z_planes;
    if (incoherent_z) {
        active_z_planes.reserve(nz);
        for (size_t iz = 0; iz < nz; ++iz) {
            bool has_active = false;
            for (size_t iy = 0; iy < ny && !has_active; ++iy) {
                for (size_t ix = 0; ix < nx; ++ix) {
                    if (h_act.ptr[(iz * ny + iy) * nx + ix]) {
                        has_active = true;
                        break;
                    }
                }
            }
            if (has_active) active_z_planes.push_back(iz);
        }
    } else {
        active_z_planes.push_back(0);
    }
    const double norm_base = (dt / (swp * static_cast<double>(nx * ny) * w_power)) /
                             static_cast<double>(std::max<size_t>(1, active_z_planes.size()));

    DeviceBuf<cufftDoubleComplex> d_planes, d_tk;
    DeviceBuf<double> d_cube;
    PP_CUDA_CHECK(d_planes.alloc(nt * n_kcells));
    PP_CUDA_CHECK(d_tk.alloc(n_kcells * n_fft));
    PP_CUDA_CHECK(d_cube.alloc(n_kcells * n_freq));
    PP_CUDA_CHECK(cudaMemset(d_cube.ptr, 0, n_kcells * n_freq * sizeof(double)));

    cufftHandle plan_2d{}, plan_t{};
    int n2d[2] = {static_cast<int>(nky), static_cast<int>(nkx)};
    int nt_arr[1] = {static_cast<int>(n_fft)};
    PP_CUFFT_CHECK(cufftPlanMany(&plan_2d, 2, n2d, nullptr, 1, static_cast<int>(n_kcells),
                                 nullptr, 1, static_cast<int>(n_kcells), CUFFT_Z2Z, static_cast<int>(nt)));
    PP_CUFFT_CHECK(cufftPlanMany(&plan_t, 1, nt_arr, nullptr, 1, static_cast<int>(n_fft),
                                 nullptr, 1, static_cast<int>(n_fft), CUFFT_Z2Z, static_cast<int>(n_kcells)));

    std::vector<cufftDoubleComplex> h_planes(nt * n_kcells);
    for (size_t ch = 0; ch < n_eff_ch; ++ch) {
        for (size_t zp : active_z_planes) {
            std::fill(h_planes.begin(), h_planes.end(), make_cuDoubleComplex(0.0, 0.0));
            for (size_t t = 0; t < nt; ++t) {
                for (size_t iy = 0; iy < ny; ++iy) {
                    for (size_t ix = 0; ix < nx; ++ix) {
                        cufftDoubleComplex v = make_cuDoubleComplex(0.0, 0.0);
                        if (incoherent_z) {
                            v = read_cell_t(zp, iy, ix, ch, t);
                        } else {
                            size_t cnt = 0;
                            for (size_t iz = 0; iz < nz; ++iz) {
                                if (!h_act.ptr[(iz * ny + iy) * nx + ix]) continue;
                                const auto cv = read_cell_t(iz, iy, ix, ch, t);
                                v.x += cv.x;
                                v.y += cv.y;
                                ++cnt;
                            }
                            if (cnt > 0) {
                                v.x /= static_cast<double>(cnt);
                                v.y /= static_cast<double>(cnt);
                            }
                        }
                        const double w = swx[ix] * swy[iy];
                        h_planes[(t * nky + iy) * nkx + ix] = make_cuDoubleComplex(v.x * w, v.y * w);
                    }
                }
            }
            PP_CUDA_CHECK(cudaMemcpy(d_planes.ptr, h_planes.data(), nt * n_kcells * sizeof(cufftDoubleComplex), cudaMemcpyHostToDevice));
            cufftResult e2d = cufftExecZ2Z(plan_2d, d_planes.ptr, d_planes.ptr, CUFFT_FORWARD);
            if (e2d != CUFFT_SUCCESS) {
                cufftDestroy(plan_2d);
                cufftDestroy(plan_t);
                err = "cufftExecZ2Z 2D spatial failed";
                return FULLMAG_PP_ERR_CUDA_RUNTIME;
            }
            const size_t tot_tk = n_kcells * n_fft;
            k_dispersion_transpose_window_2d<<<static_cast<int>((tot_tk + blk - 1) / blk), blk>>>(
                d_planes.ptr, d_tw.ptr, d_tk.ptr, nt, nkx, nky, n_fft);
            cufftResult et = cufftExecZ2Z(plan_t, d_tk.ptr, d_tk.ptr, CUFFT_INVERSE);
            if (et != CUFFT_SUCCESS) {
                cufftDestroy(plan_2d);
                cufftDestroy(plan_t);
                err = "cufftExecZ2Z temporal inverse 2D failed";
                return FULLMAG_PP_ERR_CUDA_RUNTIME;
            }
            const size_t tot_cf = n_kcells * n_freq;
            k_dispersion_accum_cube_2d<<<static_cast<int>((tot_cf + blk - 1) / blk), blk>>>(
                d_tk.ptr, d_cube.ptr, n_kcells, n_fft, n_freq, has_nyquist, norm_base);
            PP_CUDA_CHECK(cudaGetLastError());
        }
    }
    cufftDestroy(plan_2d);
    cufftDestroy(plan_t);

    std::vector<double> cube(n_kcells * n_freq);
    PP_CUDA_CHECK(cudaMemcpy(cube.data(), d_cube.ptr, n_kcells * n_freq * sizeof(double), cudaMemcpyDeviceToHost));

    std::vector<double> psd(n_freq, 0.0);
    const double psd_k_scale =
        static_cast<double>(nx * ny) / static_cast<double>(std::max<size_t>(1, n_kcells));
    double global_max_p = 0.0;
    for (size_t kc = 0; kc < n_kcells; ++kc) {
        for (size_t f = 0; f < n_freq; ++f) {
            const double f_hz = static_cast<double>(f) * df;
            const bool suppress =
                (req.pre.remove_dc_bin != 0 && f == 0) ||
                (req.pre.f_min_hz > 0.0 && f_hz < req.pre.f_min_hz) ||
                (req.pre.f_max_hz > 0.0 && f_hz > req.pre.f_max_hz);
            if (suppress) cube[kc * n_freq + f] = 0.0;
            const double p = cube[kc * n_freq + f];
            psd[f] += p * psd_k_scale;
            if (f > 0 || n_freq == 1) global_max_p = std::max(global_max_p, p);
        }
    }
    const double ridge_noise_floor = global_max_p * 1.0e-12;
    for (size_t kc = 0; kc < n_kcells; ++kc) {
        size_t best_f = (n_freq > 1) ? 1 : 0;
        double best_p = -1.0;
        for (size_t f = 0; f < n_freq; ++f) {
            const double p = cube[kc * n_freq + f];
            if ((f > 0 || n_freq == 1) && p > best_p) {
                best_p = p;
                best_f = f;
            }
        }
        double refined = 0.0;
        if (best_p > ridge_noise_floor) {
            refined = static_cast<double>(best_f) * df;
            if (best_f > 0 && best_f + 1 < n_freq) {
                const double yl = cube[kc * n_freq + best_f - 1];
                const double yc = cube[kc * n_freq + best_f];
                const double yr = cube[kc * n_freq + best_f + 1];
                const double denom = yl - 2.0 * yc + yr;
                const double denom_tol = std::max(std::abs(yc) * 1.0e-12, 1.0e-300);
                const double delta = (std::abs(denom) > denom_tol) ? std::clamp(0.5 * (yl - yr) / denom, -0.5, 0.5) : 0.0;
                refined = std::max(0.0, refined + delta * df);
            }
        }
        if (out.ridge_freq_hz) out.ridge_freq_hz[kc] = refined;
    }
    if (out.psd) std::copy(psd.begin(), psd.end(), out.psd);

    double focus_f = req.focus_freq_hz;
    if (!(std::isfinite(focus_f) && focus_f >= 0.0) || focus_f == 0.0) {
        size_t pk = (n_freq > 1) ? 1 : 0;
        for (size_t f = 1; f < n_freq; ++f) if (psd[f] > psd[pk]) pk = f;
        focus_f = static_cast<double>(pk) * df;
    }
    const size_t f_bin = static_cast<size_t>(std::clamp<int64_t>(
        static_cast<int64_t>(std::llround(focus_f / df)), 0, static_cast<int64_t>(n_freq - 1)));
    if (out.heatmap_2d) {
        for (size_t kc = 0; kc < n_kcells; ++kc) out.heatmap_2d[kc] = cube[kc * n_freq + f_bin];
    }
    if (out.cube_s_kf) std::copy(cube.begin(), cube.end(), out.cube_s_kf);
    return FULLMAG_PP_OK;
}

fullmag_pp_status_t cuda_run_fem_dispersion(
    const fullmag_pp_fem_dispersion_req_v1 &req,
    uint64_t usable_vram_bytes,
    fullmag_pp_fem_dispersion_out_v1 &out,
    std::string &err) {
    const size_t n_nodes = static_cast<size_t>(req.n_nodes);
    const size_t n_freq = static_cast<size_t>(req.n_freq);
    const size_t n_k = static_cast<size_t>(req.n_k);
    const size_t n_comp = static_cast<size_t>(req.n_components);
    const double inv_n = 1.0 / static_cast<double>(std::max<size_t>(1, n_nodes));

    DeviceBuf<double> d_pos, d_w, d_kvec, d_power;
    DeviceBuf<cuDoubleComplex> d_M;
    PP_CUDA_CHECK(d_pos.alloc(n_nodes * 3));
    PP_CUDA_CHECK(cudaMemcpy(d_pos.ptr, req.positions_m, n_nodes * 3 * sizeof(double), cudaMemcpyHostToDevice));
    if (req.weights) {
        PP_CUDA_CHECK(d_w.alloc(n_nodes));
        PP_CUDA_CHECK(cudaMemcpy(d_w.ptr, req.weights, n_nodes * sizeof(double), cudaMemcpyHostToDevice));
    }
    PP_CUDA_CHECK(d_kvec.alloc(n_k * 3));
    PP_CUDA_CHECK(cudaMemcpy(d_kvec.ptr, req.k_vectors_rad_per_m, n_k * 3 * sizeof(double), cudaMemcpyHostToDevice));
    PP_CUDA_CHECK(d_power.alloc(n_freq * n_k));
    PP_CUDA_CHECK(cudaMemset(d_power.ptr, 0, n_freq * n_k * sizeof(double)));
    PP_CUDA_CHECK(d_M.alloc(n_nodes * n_freq));

    const uint64_t fixed_bytes =
        static_cast<uint64_t>(n_nodes * 4 + n_k * 3 + n_freq * n_k) * sizeof(double) +
        static_cast<uint64_t>(n_nodes * n_freq) * sizeof(cuDoubleComplex);
    const uint64_t rem_bytes = (usable_vram_bytes > fixed_bytes) ? (usable_vram_bytes - fixed_bytes) : (64u * 1024u * 1024u);
    const uint64_t bytes_per_k = static_cast<uint64_t>(n_nodes + n_freq) * sizeof(cuDoubleComplex);
    const size_t tile_k = static_cast<size_t>(std::max<uint64_t>(
        1u, std::min<uint64_t>(n_k, std::max<uint64_t>(1u, rem_bytes / std::max<uint64_t>(1u, bytes_per_k)))));
    out.telemetry.tile_count = static_cast<uint32_t>((n_k + tile_k - 1) / tile_k);

    DeviceBuf<cuDoubleComplex> d_E, d_Z;
    PP_CUDA_CHECK(d_E.alloc(tile_k * n_nodes));
    PP_CUDA_CHECK(d_Z.alloc(tile_k * n_freq));

    cublasHandle_t handle{};
    PP_CUBLAS_CHECK(cublasCreate(&handle));

    std::vector<cuDoubleComplex> h_M(n_nodes * n_freq);
    const cuDoubleComplex alpha = make_cuDoubleComplex(1.0, 0.0);
    const cuDoubleComplex beta = make_cuDoubleComplex(0.0, 0.0);
    const int blk = 256;

    for (size_t c = 0; c < n_comp; ++c) {
        const double *s_re = req.spectra_re + c * n_nodes * n_freq;
        const double *s_im = req.spectra_im + c * n_nodes * n_freq;
        for (size_t idx = 0; idx < n_nodes * n_freq; ++idx) {
            h_M[idx] = make_cuDoubleComplex(s_re[idx], s_im[idx]);
        }
        PP_CUDA_CHECK(cudaMemcpy(d_M.ptr, h_M.data(), n_nodes * n_freq * sizeof(cuDoubleComplex), cudaMemcpyHostToDevice));

        for (size_t k0 = 0; k0 < n_k; k0 += tile_k) {
            const size_t tk = std::min(tile_k, n_k - k0);
            const size_t tot_e = tk * n_nodes;
            k_build_fem_phase_matrix<<<static_cast<int>((tot_e + blk - 1) / blk), blk>>>(
                d_pos.ptr, d_w.ptr, d_kvec.ptr, d_E.ptr, k0, tk, n_nodes, inv_n);
            // Row-major Z[tk, n_freq] = E[tk, n_nodes] * M[n_nodes, n_freq]
            // Column-major view: Z_col[n_freq, tk] = M_col[n_freq, n_nodes] * E_col[n_nodes, tk]
            cublasStatus_t gs = cublasZgemm(
                handle,
                CUBLAS_OP_N, CUBLAS_OP_N,
                static_cast<int>(n_freq),
                static_cast<int>(tk),
                static_cast<int>(n_nodes),
                &alpha,
                d_M.ptr, static_cast<int>(n_freq),
                d_E.ptr, static_cast<int>(n_nodes),
                &beta,
                d_Z.ptr, static_cast<int>(n_freq));
            if (gs != CUBLAS_STATUS_SUCCESS) {
                cublasDestroy(handle);
                err = "cublasZgemm failed with status " + std::to_string(static_cast<int>(gs));
                return FULLMAG_PP_ERR_CUDA_RUNTIME;
            }
            const size_t tot_z = tk * n_freq;
            k_accum_fem_power<<<static_cast<int>((tot_z + blk - 1) / blk), blk>>>(
                d_Z.ptr, d_power.ptr, k0, tk, n_k, n_freq);
            PP_CUDA_CHECK(cudaGetLastError());
        }
    }
    cublasDestroy(handle);
    PP_CUDA_CHECK(cudaMemcpy(out.power_fk, d_power.ptr, n_freq * n_k * sizeof(double), cudaMemcpyDeviceToHost));
    return FULLMAG_PP_OK;
}

fullmag_pp_status_t cuda_run_als_baseline_2d(
    const fullmag_pp_als_baseline_req_v1 &req,
    uint64_t /*usable_vram_bytes*/,
    std::vector<double> &out_z,
    bool &used_cudss,
    std::string &err) {
    const size_t rows = static_cast<size_t>(req.rows);
    const size_t cols = static_cast<size_t>(req.cols);
    const size_t n = rows * cols;
    used_cudss = false;

#if defined(FULLMAG_POSTPROCESS_CUDSS_ENABLED) && FULLMAG_POSTPROCESS_CUDSS_ENABLED
    // Build upper-triangular CSR pattern of 2D 5-point SPD Laplacian once, factor with cuDSS Cholesky
    // on each ALS weight iteration!
    std::vector<int32_t> row_ptr(n + 1, 0);
    std::vector<int32_t> col_idx;
    std::vector<double> base_vals;
    col_idx.reserve(n * 3);
    base_vals.reserve(n * 3);
    std::vector<int32_t> diag_csr_pos(n, 0);
    for (size_t r = 0; r < rows; ++r) {
        for (size_t c = 0; c < cols; ++c) {
            const size_t i = r * cols + c;
            row_ptr[i] = static_cast<int32_t>(col_idx.size());
            double deg = (c > 0 ? 1.0 : 0.0) + (c + 1 < cols ? 1.0 : 0.0) +
                         (r > 0 ? 1.0 : 0.0) + (r + 1 < rows ? 1.0 : 0.0);
            diag_csr_pos[i] = static_cast<int32_t>(col_idx.size());
            col_idx.push_back(static_cast<int32_t>(i));
            base_vals.push_back(req.lambda * deg);
            if (c + 1 < cols) {
                col_idx.push_back(static_cast<int32_t>(i + 1));
                base_vals.push_back(-req.lambda);
            }
            if (r + 1 < rows) {
                col_idx.push_back(static_cast<int32_t>(i + cols));
                base_vals.push_back(-req.lambda);
            }
        }
    }
    row_ptr[n] = static_cast<int32_t>(col_idx.size());
    const size_t nnz = col_idx.size();

    DeviceBuf<int32_t> d_rp, d_ci;
    DeviceBuf<double> d_vals, d_b, d_x;
    PP_CUDA_CHECK(d_rp.alloc(n + 1));
    PP_CUDA_CHECK(d_ci.alloc(nnz));
    PP_CUDA_CHECK(d_vals.alloc(nnz));
    PP_CUDA_CHECK(d_b.alloc(n));
    PP_CUDA_CHECK(d_x.alloc(n));
    PP_CUDA_CHECK(cudaMemcpy(d_rp.ptr, row_ptr.data(), (n + 1) * sizeof(int32_t), cudaMemcpyHostToDevice));
    PP_CUDA_CHECK(cudaMemcpy(d_ci.ptr, col_idx.data(), nnz * sizeof(int32_t), cudaMemcpyHostToDevice));

    cudssHandle_t handle{};
    cudssConfig_t cfg{};
    cudssData_t data{};
    cudssMatrix_t matA{}, vecB{}, vecX{};
    if (cudssCreate(&handle) == CUDSS_STATUS_SUCCESS &&
        cudssConfigCreate(&cfg) == CUDSS_STATUS_SUCCESS &&
        cudssDataCreate(handle, &data) == CUDSS_STATUS_SUCCESS) {
        std::vector<double> w(n, 1.0), vals = base_vals, rhs(n);
        out_z.assign(req.input, req.input + n);
        for (size_t i = 0; i < n; ++i) {
            vals[diag_csr_pos[i]] = base_vals[diag_csr_pos[i]] + w[i];
            rhs[i] = w[i] * req.input[i];
        }
        PP_CUDA_CHECK(cudaMemcpy(d_vals.ptr, vals.data(), nnz * sizeof(double), cudaMemcpyHostToDevice));
        PP_CUDA_CHECK(cudaMemcpy(d_b.ptr, rhs.data(), n * sizeof(double), cudaMemcpyHostToDevice));
#if defined(CUDSS_VERSION) && (CUDSS_VERSION >= 800)
        cudssMatrixCreateCsr(&matA, static_cast<int64_t>(n), static_cast<int64_t>(n), static_cast<int64_t>(nnz),
                             d_rp.ptr, nullptr, d_ci.ptr, d_vals.ptr, CUDSS_R_32I, CUDSS_R_32I, CUDSS_R_64F,
                             CUDSS_MTYPE_SPD, CUDSS_MVIEW_UPPER, CUDSS_BASE_ZERO);
        cudssMatrixCreateDn(&vecB, static_cast<int64_t>(n), 1, static_cast<int64_t>(n), d_b.ptr, CUDSS_R_64F, CUDSS_LAYOUT_COL_MAJOR);
        cudssMatrixCreateDn(&vecX, static_cast<int64_t>(n), 1, static_cast<int64_t>(n), d_x.ptr, CUDSS_R_64F, CUDSS_LAYOUT_COL_MAJOR);
#else
        cudssMatrixCreateCsr(&matA, static_cast<int64_t>(n), static_cast<int64_t>(n), static_cast<int64_t>(nnz),
                             d_rp.ptr, nullptr, d_ci.ptr, d_vals.ptr, CUDA_R_32I, CUDA_R_64F,
                             CUDSS_MTYPE_SPD, CUDSS_MVIEW_UPPER, CUDSS_BASE_ZERO);
        cudssMatrixCreateDn(&vecB, static_cast<int64_t>(n), 1, static_cast<int64_t>(n), d_b.ptr, CUDA_R_64F, CUDSS_LAYOUT_COL_MAJOR);
        cudssMatrixCreateDn(&vecX, static_cast<int64_t>(n), 1, static_cast<int64_t>(n), d_x.ptr, CUDA_R_64F, CUDSS_LAYOUT_COL_MAJOR);
#endif

        bool ok = (cudssExecute(handle, CUDSS_PHASE_ANALYSIS, cfg, data, matA, vecX, vecB) == CUDSS_STATUS_SUCCESS);
        for (uint32_t it = 0; ok && it < std::max<uint32_t>(1, req.n_iterations); ++it) {
            if (it > 0) {
                for (size_t i = 0; i < n; ++i) {
                    vals[diag_csr_pos[i]] = base_vals[diag_csr_pos[i]] + w[i];
                    rhs[i] = w[i] * req.input[i];
                }
                cudaMemcpy(d_vals.ptr, vals.data(), nnz * sizeof(double), cudaMemcpyHostToDevice);
                cudaMemcpy(d_b.ptr, rhs.data(), n * sizeof(double), cudaMemcpyHostToDevice);
            }
            const cudssPhase_t phase_fac = (it == 0) ? CUDSS_PHASE_FACTORIZATION : CUDSS_PHASE_REFACTORIZATION;
            ok = (cudssExecute(handle, phase_fac, cfg, data, matA, vecX, vecB) == CUDSS_STATUS_SUCCESS) &&
                 (cudssExecute(handle, CUDSS_PHASE_SOLVE, cfg, data, matA, vecX, vecB) == CUDSS_STATUS_SUCCESS);
            if (ok) {
                cudaMemcpy(out_z.data(), d_x.ptr, n * sizeof(double), cudaMemcpyDeviceToHost);
                for (size_t i = 0; i < n; ++i) {
                    w[i] = (req.input[i] > out_z[i]) ? req.p_asymmetry : (1.0 - req.p_asymmetry);
                }
            }
        }
        cudssMatrixDestroy(matA);
        cudssMatrixDestroy(vecB);
        cudssMatrixDestroy(vecX);
        cudssDataDestroy(handle, data);
        cudssConfigDestroy(cfg);
        cudssDestroy(handle);
        if (ok) {
            used_cudss = true;
            return FULLMAG_PP_OK;
        }
    }
#endif

    // GPU Jacobi-PCG sparse stencil solver using cuBLAS dot products!
    DeviceBuf<double> d_in, d_w, d_z, d_diag, d_rhs, d_r, d_invdr, d_p, d_Ap;
    PP_CUDA_CHECK(d_in.alloc(n));
    PP_CUDA_CHECK(d_w.alloc(n));
    PP_CUDA_CHECK(d_z.alloc(n));
    PP_CUDA_CHECK(d_diag.alloc(n));
    PP_CUDA_CHECK(d_rhs.alloc(n));
    PP_CUDA_CHECK(d_r.alloc(n));
    PP_CUDA_CHECK(d_invdr.alloc(n));
    PP_CUDA_CHECK(d_p.alloc(n));
    PP_CUDA_CHECK(d_Ap.alloc(n));

    std::vector<double> ones(n, 1.0);
    PP_CUDA_CHECK(cudaMemcpy(d_in.ptr, req.input, n * sizeof(double), cudaMemcpyHostToDevice));
    PP_CUDA_CHECK(cudaMemcpy(d_z.ptr, req.input, n * sizeof(double), cudaMemcpyHostToDevice));
    PP_CUDA_CHECK(cudaMemcpy(d_w.ptr, ones.data(), n * sizeof(double), cudaMemcpyHostToDevice));

    cublasHandle_t cb{};
    PP_CUBLAS_CHECK(cublasCreate(&cb));
    const int blk = 256;
    const int grd = static_cast<int>((n + blk - 1) / blk);
    const size_t max_cg = std::min<size_t>(500, std::max<size_t>(64, rows + cols));

    for (uint32_t it = 0; it < std::max<uint32_t>(1, req.n_iterations); ++it) {
        k_als2d_setup_diag_rhs<<<grd, blk>>>(d_w.ptr, d_in.ptr, d_diag.ptr, d_rhs.ptr, rows, cols, req.lambda);
        k_als2d_apply_A<<<grd, blk>>>(d_w.ptr, d_z.ptr, d_Ap.ptr, rows, cols, req.lambda);
        k_als2d_cg_init<<<grd, blk>>>(d_rhs.ptr, d_Ap.ptr, d_diag.ptr, d_r.ptr, d_invdr.ptr, d_p.ptr, n);
        double rhs2 = 0.0, rz = 0.0;
        cublasDdot(cb, static_cast<int>(n), d_rhs.ptr, 1, d_rhs.ptr, 1, &rhs2);
        cublasDdot(cb, static_cast<int>(n), d_r.ptr, 1, d_invdr.ptr, 1, &rz);
        const double tol2 = 1.0e-16 * std::max(rhs2, 1.0);

        for (size_t cg = 0; cg < max_cg; ++cg) {
            double r2 = 0.0;
            cublasDdot(cb, static_cast<int>(n), d_r.ptr, 1, d_r.ptr, 1, &r2);
            if (r2 <= tol2) break;
            k_als2d_apply_A<<<grd, blk>>>(d_w.ptr, d_p.ptr, d_Ap.ptr, rows, cols, req.lambda);
            double pAp = 0.0;
            cublasDdot(cb, static_cast<int>(n), d_p.ptr, 1, d_Ap.ptr, 1, &pAp);
            if (pAp <= 1.0e-30) break;
            const double alpha = rz / pAp;
            k_als2d_cg_step1<<<grd, blk>>>(d_z.ptr, d_r.ptr, d_invdr.ptr, d_p.ptr, d_Ap.ptr, d_diag.ptr, alpha, n);
            double rz_next = 0.0;
            cublasDdot(cb, static_cast<int>(n), d_r.ptr, 1, d_invdr.ptr, 1, &rz_next);
            const double beta = rz_next / std::max(rz, 1.0e-30);
            k_als2d_cg_step2<<<grd, blk>>>(d_p.ptr, d_invdr.ptr, beta, n);
            rz = rz_next;
        }
        k_als2d_update_weights<<<grd, blk>>>(d_in.ptr, d_z.ptr, d_w.ptr, n, req.p_asymmetry);
        PP_CUDA_CHECK(cudaGetLastError());
    }
    cublasDestroy(cb);
    out_z.resize(n);
    PP_CUDA_CHECK(cudaMemcpy(out_z.data(), d_z.ptr, n * sizeof(double), cudaMemcpyDeviceToHost));
    return FULLMAG_PP_OK;
}

} // namespace fullmag::postprocess::detail
