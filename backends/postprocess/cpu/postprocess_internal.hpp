#pragma once

#include "fullmag_postprocess.h"

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <string>
#include <vector>

namespace fullmag::postprocess::detail {

constexpr double kPi = 3.141592653589793238462643383279502884;
constexpr uint64_t kMinVramReserveBytes = UINT64_C(512) * 1024 * 1024;

inline void set_err(char *buf, size_t len, const std::string &msg) noexcept {
    if (!buf || len == 0) return;
    const size_t n = std::min(len - 1, msg.size());
    std::memcpy(buf, msg.data(), n);
    buf[n] = '\0';
}

inline void copy_cstr(char *dst, size_t dst_len, const char *src) noexcept {
    if (!dst || dst_len == 0) return;
    if (!src) {
        dst[0] = '\0';
        return;
    }
    const size_t n = std::min(dst_len - 1, std::strlen(src));
    std::memcpy(dst, src, n);
    dst[n] = '\0';
}

inline double bessel_i0(double x) noexcept {
    const double half_sq = 0.25 * x * x;
    double sum = 1.0;
    double term = 1.0;
    for (int k = 1; k <= 32; ++k) {
        term *= half_sq / static_cast<double>(k * k);
        sum += term;
        if (term < 1.0e-16 * sum) break;
    }
    return sum;
}

inline std::vector<double> build_window(uint32_t kind, size_t n, double param) {
    std::vector<double> w(n, 1.0);
    if (n <= 1) return w;
    const double denom = static_cast<double>(n - 1);
    switch (kind) {
        case FULLMAG_PP_WINDOW_RECT:
            return w;
        case FULLMAG_PP_WINDOW_HANN:
            for (size_t i = 0; i < n; ++i) {
                w[i] = 0.5 * (1.0 - std::cos(2.0 * kPi * static_cast<double>(i) / denom));
            }
            return w;
        case FULLMAG_PP_WINDOW_HAMMING:
            for (size_t i = 0; i < n; ++i) {
                w[i] = 0.54 - 0.46 * std::cos(2.0 * kPi * static_cast<double>(i) / denom);
            }
            return w;
        case FULLMAG_PP_WINDOW_BLACKMAN_HARRIS:
            for (size_t i = 0; i < n; ++i) {
                const double a = 2.0 * kPi * static_cast<double>(i) / denom;
                w[i] = 0.35875 - 0.48829 * std::cos(a) + 0.14128 * std::cos(2.0 * a) -
                       0.01168 * std::cos(3.0 * a);
            }
            return w;
        case FULLMAG_PP_WINDOW_KAISER: {
            const double beta = (std::isfinite(param) && param >= 0.0) ? param : 6.0;
            const double inv_i0 = 1.0 / bessel_i0(beta);
            for (size_t i = 0; i < n; ++i) {
                const double r = 2.0 * static_cast<double>(i) / denom - 1.0;
                const double arg = beta * std::sqrt(std::max(0.0, 1.0 - r * r));
                w[i] = bessel_i0(arg) * inv_i0;
            }
            return w;
        }
        case FULLMAG_PP_WINDOW_TUKEY: {
            // Negative or non-finite param is the sentinel for "use default alpha = 0.5";
            // explicit 0.0 <= param <= 1.0 is honored verbatim.
            const double alpha = (std::isfinite(param) && param >= 0.0 && param <= 1.0) ? param : 0.5;
            if (alpha <= 1.0e-12) return w;
            const double edge = 0.5 * alpha * denom;
            for (size_t i = 0; i < n; ++i) {
                const double x = static_cast<double>(i);
                if (x < edge) {
                    w[i] = 0.5 * (1.0 - std::cos(kPi * x / edge));
                } else if (x > denom - edge) {
                    w[i] = 0.5 * (1.0 - std::cos(kPi * (denom - x) / edge));
                } else {
                    w[i] = 1.0;
                }
            }
            return w;
        }
        case FULLMAG_PP_WINDOW_FLATTOP:
            for (size_t i = 0; i < n; ++i) {
                const double a = 2.0 * kPi * static_cast<double>(i) / denom;
                w[i] = 0.21557895 - 0.41663158 * std::cos(a) + 0.277263158 * std::cos(2.0 * a) -
                       0.083578947 * std::cos(3.0 * a) + 0.006947368 * std::cos(4.0 * a);
            }
            return w;
        default:
            return w;
    }
}

struct EffectiveGrid {
    size_t nt_eff = 0;
    size_t nz_eff = 0;
    size_t ny_eff = 0;
    size_t nx_eff = 0;
    size_t st = 1;
    // Per spatial axis: stride is applied first -> n_strided = ceil(n_in / stride),
    // then optional block-mean partitions [0..n_strided) into n_eff uniform-span bins.
    size_t stride_z = 1;
    size_t stride_y = 1;
    size_t stride_x = 1;
    size_t n_strided_z = 0;
    size_t n_strided_y = 0;
    size_t n_strided_x = 0;
    bool block_z = false;
    bool block_y = false;
    bool block_x = false;
    double dt_eff = 1.0e-12;
    double dx_eff = 5.0e-9;
    double dy_eff = 5.0e-9;
    double dz_eff = 5.0e-9;
    size_t n_fft = 1;
    size_t n_freq = 1;
};

inline bool resolve_axis(uint64_t n_in, uint64_t stride_req, uint64_t downsample_target,
                         size_t &n_out, size_t &stride_out, size_t &n_strided, bool &is_block,
                         double &eff_scale) {
    if (n_in == 0) return false;
    stride_out = static_cast<size_t>(std::max<uint64_t>(1, stride_req));
    n_strided = static_cast<size_t>((n_in + stride_out - 1) / stride_out);
    if (n_strided == 0) return false;
    if (downsample_target > 0 && downsample_target < n_strided) {
        n_out = static_cast<size_t>(downsample_target);
        is_block = true;
        eff_scale = static_cast<double>(stride_out) *
                    (static_cast<double>(n_strided) / static_cast<double>(n_out));
        return n_out > 0;
    }
    n_out = n_strided;
    is_block = false;
    eff_scale = static_cast<double>(stride_out);
    return n_out > 0;
}

inline size_t select_chi_channel(const std::vector<int> &channels,
                                 const double e1[3],
                                 const double e2[3]) noexcept {
    if (channels.size() <= 1) return 0;
    const double e1_n2 = e1[0] * e1[0] + e1[1] * e1[1] + e1[2] * e1[2];
    const double e2_n2 = e2[0] * e2[0] + e2[1] * e2[1] + e2[2] * e2[2];
    if (e1_n2 < 1.0e-12 || e2_n2 < 1.0e-12) return 0;
    size_t best_idx = 0;
    double best_score = -1.0;
    for (size_t i = 0; i < channels.size(); ++i) {
        const int ax = channels[i];
        if (ax < 0 || ax >= 3) continue;
        // Prefer the component most orthogonal to equilibrium m0 (1 - m0_ax^2 = e1_ax^2 + e2_ax^2).
        const double score = (e1[ax] * e1[ax] + e2[ax] * e2[ax]) + 1.0e-6 * (e1[ax] * e1[ax]);
        if (score > best_score + 1.0e-12) {
            best_score = score;
            best_idx = i;
        }
    }
    return best_idx;
}

/// Returns strided index range `[s0, s1)` (in strided coordinates, where source index = `s * stride`).
inline void axis_strided_bin_range(size_t out_idx, size_t n_out, size_t n_strided,
                                   bool is_block, size_t &s0, size_t &s1) noexcept {
    if (!is_block) {
        s0 = out_idx;
        s1 = out_idx + 1;
        return;
    }
    s0 = (out_idx * n_strided) / n_out;
    s1 = ((out_idx + 1) * n_strided) / n_out;
    if (s1 <= s0) s1 = std::min(n_strided, s0 + 1);
}

inline bool resolve_effective_grid(const fullmag_pp_slice_grid_v1 &g,
                                   const fullmag_pp_preprocess_v1 &pre,
                                   EffectiveGrid &out,
                                   std::string &err) {
    if (g.nt == 0 || g.nz == 0 || g.ny == 0 || g.nx == 0 || g.nc == 0) {
        err = "grid dimensions (nt, nz, ny, nx, nc) must all be > 0";
        return false;
    }
    if (!std::isfinite(g.dt_s) || g.dt_s <= 0.0) {
        err = "dt_s must be finite and positive";
        return false;
    }
    out.st = static_cast<size_t>(std::max<uint64_t>(1, g.stride_t));
    out.nt_eff = static_cast<size_t>((g.nt + out.st - 1) / out.st);
    if (out.nt_eff == 0) {
        err = "effective time length after striding is zero";
        return false;
    }
    double scale_z = 1.0, scale_y = 1.0, scale_x = 1.0;
    if (!resolve_axis(g.nz, g.stride_z, g.downsample_z, out.nz_eff, out.stride_z, out.n_strided_z, out.block_z, scale_z) ||
        !resolve_axis(g.ny, g.stride_y, g.downsample_y, out.ny_eff, out.stride_y, out.n_strided_y, out.block_y, scale_y) ||
        !resolve_axis(g.nx, g.stride_x, g.downsample_x, out.nx_eff, out.stride_x, out.n_strided_x, out.block_x, scale_x)) {
        err = "invalid spatial stride or downsample target";
        return false;
    }
    out.dt_eff = g.dt_s * static_cast<double>(out.st);
    out.dx_eff = (g.dx_m > 0.0 ? g.dx_m : 5.0e-9) * scale_x;
    out.dy_eff = (g.dy_m > 0.0 ? g.dy_m : 5.0e-9) * scale_y;
    out.dz_eff = (g.dz_m > 0.0 ? g.dz_m : 5.0e-9) * scale_z;
    if (pre.explicit_n_fft > 0) {
        out.n_fft = std::max(out.nt_eff, static_cast<size_t>(pre.explicit_n_fft));
    } else {
        const size_t zp = static_cast<size_t>(std::max<uint32_t>(1, pre.zero_pad_factor));
        out.n_fft = out.nt_eff * zp;
    }
    out.n_freq = out.n_fft / 2 + 1;
    return true;
}

inline size_t count_effective_active_cells(const fullmag_pp_slice_grid_v1 &g,
                                           const EffectiveGrid &eg,
                                           const uint8_t *active_mask) noexcept {
    const size_t n_cells = eg.nz_eff * eg.ny_eff * eg.nx_eff;
    if (!active_mask) return n_cells;
    const size_t nz_in = static_cast<size_t>(g.nz);
    const size_t ny_in = static_cast<size_t>(g.ny);
    const size_t nx_in = static_cast<size_t>(g.nx);
    size_t n_active = 0;
    for (size_t cell = 0; cell < n_cells; ++cell) {
        const size_t ix_e = cell % eg.nx_eff;
        const size_t rem = cell / eg.nx_eff;
        const size_t iy_e = rem % eg.ny_eff;
        const size_t iz_e = rem / eg.ny_eff;
        size_t sz0 = 0, sz1 = 0, sy0 = 0, sy1 = 0, sx0 = 0, sx1 = 0;
        axis_strided_bin_range(iz_e, eg.nz_eff, eg.n_strided_z, eg.block_z, sz0, sz1);
        axis_strided_bin_range(iy_e, eg.ny_eff, eg.n_strided_y, eg.block_y, sy0, sy1);
        axis_strided_bin_range(ix_e, eg.nx_eff, eg.n_strided_x, eg.block_x, sx0, sx1);
        bool any = false;
        for (size_t s_z = sz0; s_z < sz1 && !any; ++s_z) {
            const size_t iz = s_z * eg.stride_z;
            if (iz >= nz_in) continue;
            for (size_t s_y = sy0; s_y < sy1 && !any; ++s_y) {
                const size_t iy = s_y * eg.stride_y;
                if (iy >= ny_in) continue;
                for (size_t s_x = sx0; s_x < sx1 && !any; ++s_x) {
                    const size_t ix = s_x * eg.stride_x;
                    if (ix < nx_in && active_mask[(iz * ny_in + iy) * nx_in + ix] != 0) {
                        any = true;
                    }
                }
            }
        }
        if (any) ++n_active;
    }
    return n_active;
}

inline std::vector<int> resolve_component_channels(uint32_t mask, uint64_t nc, bool &is_transverse) {
    is_transverse = (mask & FULLMAG_PP_COMP_TRANSVERSE) != 0 && nc >= 3;
    std::vector<int> channels;
    if (is_transverse) {
        channels.push_back(0); // e1
        channels.push_back(1); // e2
        return channels;
    }
    if (nc == 1) {
        channels.push_back(0);
        return channels;
    }
    if (mask & FULLMAG_PP_COMP_MX) channels.push_back(0);
    if ((mask & FULLMAG_PP_COMP_MY) && nc > 1) channels.push_back(1);
    if ((mask & FULLMAG_PP_COMP_MZ) && nc > 2) channels.push_back(2);
    if (channels.empty()) {
        channels.push_back(nc > 2 ? 2 : 0);
    }
    return channels;
}

inline void resolve_transverse_basis(const fullmag_pp_slice_grid_v1 &g,
                                     const fullmag_pp_preprocess_v1 &pre,
                                     const double *data,
                                     const double *reference_m0,
                                     const uint8_t *active_mask,
                                     double e1[3],
                                     double e2[3]) {
    const double n1 = std::sqrt(pre.e1[0] * pre.e1[0] + pre.e1[1] * pre.e1[1] + pre.e1[2] * pre.e1[2]);
    const double n2 = std::sqrt(pre.e2[0] * pre.e2[0] + pre.e2[1] * pre.e2[1] + pre.e2[2] * pre.e2[2]);
    if (n1 > 1.0e-9 && n2 > 1.0e-9) {
        for (int i = 0; i < 3; ++i) {
            e1[i] = pre.e1[i] / n1;
            e2[i] = pre.e2[i] / n2;
        }
        return;
    }
    const double *src = reference_m0 ? reference_m0 : data;
    const size_t n_cells = static_cast<size_t>(g.nz * g.ny * g.nx);
    double sum[3] = {0.0, 0.0, 0.0};
    size_t count = 0;
    if (src && g.nc >= 3) {
        for (size_t idx = 0; idx < n_cells; ++idx) {
            if (active_mask && active_mask[idx] == 0) continue;
            const size_t b = idx * static_cast<size_t>(g.nc);
            sum[0] += src[b + 0];
            sum[1] += src[b + 1];
            sum[2] += src[b + 2];
            ++count;
        }
    }
    double m0[3] = {0.0, 0.0, 1.0};
    if (count > 0) {
        const double norm = std::sqrt(sum[0] * sum[0] + sum[1] * sum[1] + sum[2] * sum[2]);
        if (norm > 1.0e-12) {
            m0[0] = sum[0] / norm;
            m0[1] = sum[1] / norm;
            m0[2] = sum[2] / norm;
        }
    }
    const double ref[3] = {std::abs(m0[2]) < 0.9 ? 0.0 : 1.0, 0.0, std::abs(m0[2]) < 0.9 ? 1.0 : 0.0};
    auto cross = [](const double a[3], const double b[3], double r[3]) {
        r[0] = a[1] * b[2] - a[2] * b[1];
        r[1] = a[2] * b[0] - a[0] * b[2];
        r[2] = a[0] * b[1] - a[1] * b[0];
    };
    auto normalize = [](double v[3]) {
        const double nm = std::sqrt(v[0] * v[0] + v[1] * v[1] + v[2] * v[2]);
        if (nm > 1.0e-15) {
            v[0] /= nm;
            v[1] /= nm;
            v[2] /= nm;
        }
    };
    cross(ref, m0, e1);
    normalize(e1);
    cross(m0, e1, e2);
    normalize(e2);
}

inline void build_fftshift_k_axis(size_t n, double dx, double *out_k) {
    const int64_t half = static_cast<int64_t>(n / 2);
    const double denom = static_cast<double>(n) * std::max(dx, 1.0e-18);
    for (size_t j = 0; j < n; ++j) {
        const int64_t signed_bin = static_cast<int64_t>(j) - half;
        out_k[j] = 2.0 * kPi * static_cast<double>(signed_bin) / denom;
    }
}

inline void fold_1d_dispersion(const double *heatmap_fk,
                               const double *k_axis,
                               size_t n_freq,
                               size_t nk,
                               double fold_period_m,
                               uint32_t fold_agg,
                               std::vector<double> &out_k_folded,
                               std::vector<double> &out_heat_folded) {
    out_k_folded.clear();
    out_heat_folded.clear();
    if (fold_period_m <= 0.0 || nk == 0 || n_freq == 0) return;
    const double g_bz = 2.0 * kPi / fold_period_m;
    const double k_bz_half = 0.5 * g_bz;
    const double dk = (nk > 1) ? std::abs(k_axis[1] - k_axis[0]) : g_bz;
    const size_t raw_folded = static_cast<size_t>(std::max<long long>(2LL, std::llround(g_bz / std::max(dk, 1.0e-12))));
    const size_t n_folded = std::clamp<size_t>(raw_folded, 2, std::max<size_t>(2, nk));
    out_k_folded.resize(n_folded);
    for (size_t j = 0; j < n_folded; ++j) {
        out_k_folded[j] = -k_bz_half + g_bz * (static_cast<double>(j) + 0.5) / static_cast<double>(n_folded);
    }
    out_heat_folded.assign(n_freq * n_folded, 0.0);
    for (size_t ik = 0; ik < nk; ++ik) {
        double kf = std::fmod(k_axis[ik] + k_bz_half, g_bz);
        if (kf < 0.0) kf += g_bz;
        kf -= k_bz_half;
        double frac = (kf + k_bz_half) / g_bz;
        size_t dst_k = static_cast<size_t>(std::floor(frac * static_cast<double>(n_folded)));
        if (dst_k >= n_folded) dst_k = n_folded - 1;
        for (size_t f = 0; f < n_freq; ++f) {
            const double val = heatmap_fk[f * nk + ik];
            double &dst = out_heat_folded[f * n_folded + dst_k];
            if (fold_agg == FULLMAG_PP_FOLD_MAX) {
                dst = std::max(dst, val);
            } else {
                dst += val;
            }
        }
    }
}

// Internal CUDA backend hooks (defined in gpu/cuda/postprocess_cuda.cu when FULLMAG_POSTPROCESS_HAS_CUDA=1)
#if defined(FULLMAG_POSTPROCESS_HAS_CUDA) && FULLMAG_POSTPROCESS_HAS_CUDA
bool cuda_query_device(fullmag_pp_device_info_v1 &info, std::string &err);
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
    std::string &err);
fullmag_pp_status_t cuda_run_dispersion(
    const fullmag_pp_dispersion_req_v1 &req,
    const EffectiveGrid &eg,
    const std::vector<int> &channels,
    bool is_transverse,
    const double e1[3],
    const double e2[3],
    const std::vector<double> &t_window,
    uint64_t usable_vram_bytes,
    fullmag_pp_dispersion_out_v1 &out,
    std::string &err);
fullmag_pp_status_t cuda_run_fem_dispersion(
    const fullmag_pp_fem_dispersion_req_v1 &req,
    uint64_t usable_vram_bytes,
    fullmag_pp_fem_dispersion_out_v1 &out,
    std::string &err);
fullmag_pp_status_t cuda_run_als_baseline_2d(
    const fullmag_pp_als_baseline_req_v1 &req,
    uint64_t usable_vram_bytes,
    std::vector<double> &out_z,
    bool &used_cudss,
    std::string &err);
#endif

} // namespace fullmag::postprocess::detail
