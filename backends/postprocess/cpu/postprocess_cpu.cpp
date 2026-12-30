#include "fullmag_postprocess.h"

#include "fft1d.hpp"
#include "postprocess_internal.hpp"

#include <algorithm>
#include <chrono>
#include <cmath>
#include <complex>
#include <cstring>
#include <string>
#include <vector>

#if defined(FULLMAG_POSTPROCESS_HAS_OPENMP) && FULLMAG_POSTPROCESS_HAS_OPENMP
#include <omp.h>
#endif

namespace {

using namespace fullmag::postprocess::detail;
using fullmag::postprocess::cpu::Complex;
using fullmag::postprocess::cpu::Fft1dPlan;

inline uint32_t current_cpu_threads() noexcept {
#if defined(FULLMAG_POSTPROCESS_HAS_OPENMP) && FULLMAG_POSTPROCESS_HAS_OPENMP
    int t = omp_get_max_threads();
    return t > 0 ? static_cast<uint32_t>(t) : 1u;
#else
    return 1u;
#endif
}

inline double elapsed_ms_since(std::chrono::steady_clock::time_point t0) noexcept {
    using namespace std::chrono;
    return duration<double, std::milli>(steady_clock::now() - t0).count();
}

// Compute effective resampled (strided / block-mean downsampled) scalar or multi-channel
// array of shape [n_cells_eff * n_ch * nt_eff] in cell-major order:
//   cell_idx = (iz * ny_eff + iy) * nx_eff + ix
//   offset   = ((cell_idx * n_ch + ch) * nt_eff + t_eff)
// Also returns active_eff[n_cells_eff] (1 if at least one active input cell contributed).
void resample_to_cell_major(const fullmag_pp_slice_grid_v1 &g,
                            const EffectiveGrid &eg,
                            const std::vector<int> &channels,
                            bool is_transverse,
                            const double e1[3],
                            const double e2[3],
                            const double *data,
                            const double *reference_m0,
                            const uint8_t *active_mask,
                            std::vector<double> &out_traces,
                            std::vector<double> &out_ref_m0,
                            std::vector<uint8_t> &out_active) {
    const size_t n_cells_eff = eg.nz_eff * eg.ny_eff * eg.nx_eff;
    const size_t n_ch = channels.size();
    const size_t nt_eff = eg.nt_eff;
    out_traces.assign(n_cells_eff * n_ch * nt_eff, 0.0);
    out_active.assign(n_cells_eff, 0);
    const bool has_ref = (reference_m0 != nullptr);
    if (has_ref) {
        out_ref_m0.assign(n_cells_eff * n_ch, 0.0);
    } else {
        out_ref_m0.clear();
    }

    const size_t nz_in = static_cast<size_t>(g.nz);
    const size_t ny_in = static_cast<size_t>(g.ny);
    const size_t nx_in = static_cast<size_t>(g.nx);
    const size_t nc_in = static_cast<size_t>(g.nc);
    const size_t frame_stride = nz_in * ny_in * nx_in * nc_in;

    auto read_channel = [&](const double *vec, size_t ch_idx) -> double {
        if (is_transverse) {
            const double *b = (ch_idx == 0) ? e1 : e2;
            return vec[0] * b[0] + vec[1] * b[1] + vec[2] * b[2];
        }
        return vec[channels[ch_idx]];
    };

#if defined(FULLMAG_POSTPROCESS_HAS_OPENMP) && FULLMAG_POSTPROCESS_HAS_OPENMP
#pragma omp parallel for schedule(static)
#endif
    for (int64_t cell_i = 0; cell_i < static_cast<int64_t>(n_cells_eff); ++cell_i) {
        const size_t cell = static_cast<size_t>(cell_i);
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
                    const size_t src_cell = (iz * ny_in + iy) * nx_in + ix;
                    if (!active_mask || active_mask[src_cell] != 0) {
                        ++active_cnt;
                    }
                }
            }
        }
        if (active_cnt == 0) {
            out_active[cell] = 0;
            continue;
        }
        out_active[cell] = 1;
        const double inv_cnt = 1.0 / static_cast<double>(active_cnt);

        if (has_ref) {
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
                            const size_t src_cell = (iz * ny_in + iy) * nx_in + ix;
                            if (active_mask && active_mask[src_cell] == 0) continue;
                            acc += read_channel(reference_m0 + src_cell * nc_in, ch);
                        }
                    }
                }
                out_ref_m0[cell * n_ch + ch] = acc * inv_cnt;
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
                            const size_t src_cell = (iz * ny_in + iy) * nx_in + ix;
                            if (active_mask && active_mask[src_cell] == 0) continue;
                            acc += read_channel(frame + src_cell * nc_in, ch);
                        }
                    }
                }
                out_traces[(cell * n_ch + ch) * nt_eff + te] = acc * inv_cnt;
            }
        }
    }
}

inline void preprocess_trace_1d(double *trace,
                                size_t nt,
                                uint32_t baseline_mode,
                                uint32_t detrend_mode,
                                double ref_m0_val) noexcept {
    if (nt == 0) return;
    switch (baseline_mode) {
        case FULLMAG_PP_BASELINE_RAW:
            break;
        case FULLMAG_PP_BASELINE_INITIAL: {
            const double v0 = trace[0];
            for (size_t t = 0; t < nt; ++t) trace[t] -= v0;
            break;
        }
        case FULLMAG_PP_BASELINE_MEAN: {
            double sum = 0.0;
            for (size_t t = 0; t < nt; ++t) sum += trace[t];
            const double mean = sum / static_cast<double>(nt);
            for (size_t t = 0; t < nt; ++t) trace[t] -= mean;
            break;
        }
        case FULLMAG_PP_BASELINE_INITIAL_AND_MEAN: {
            const double v0 = trace[0];
            double sum = 0.0;
            for (size_t t = 0; t < nt; ++t) {
                trace[t] -= v0;
                sum += trace[t];
            }
            const double mean = sum / static_cast<double>(nt);
            for (size_t t = 0; t < nt; ++t) trace[t] -= mean;
            break;
        }
        case FULLMAG_PP_BASELINE_REFERENCE_M0: {
            for (size_t t = 0; t < nt; ++t) trace[t] -= ref_m0_val;
            break;
        }
        default:
            break;
    }

    if (detrend_mode == FULLMAG_PP_DETREND_MEAN) {
        double sum = 0.0;
        for (size_t t = 0; t < nt; ++t) sum += trace[t];
        const double mean = sum / static_cast<double>(nt);
        for (size_t t = 0; t < nt; ++t) trace[t] -= mean;
    } else if (detrend_mode == FULLMAG_PP_DETREND_LINEAR && nt >= 2) {
        const double t_bar = 0.5 * static_cast<double>(nt - 1);
        double y_sum = 0.0;
        for (size_t t = 0; t < nt; ++t) y_sum += trace[t];
        const double y_bar = y_sum / static_cast<double>(nt);
        double num = 0.0;
        double den = 0.0;
        for (size_t t = 0; t < nt; ++t) {
            const double dt_i = static_cast<double>(t) - t_bar;
            num += dt_i * (trace[t] - y_bar);
            den += dt_i * dt_i;
        }
        const double slope = (den > 1.0e-30) ? (num / den) : 0.0;
        for (size_t t = 0; t < nt; ++t) {
            const double dt_i = static_cast<double>(t) - t_bar;
            trace[t] -= (y_bar + slope * dt_i);
        }
    }
}

void cpu_run_temporal_fft(const fullmag_pp_temporal_fft_req_v1 &req,
                          const EffectiveGrid &eg,
                          const std::vector<int> &channels,
                          bool is_transverse,
                          const double e1[3],
                          const double e2[3],
                          const std::vector<double> &window,
                          fullmag_pp_temporal_fft_out_v1 &out) {
    const size_t nt = eg.nt_eff;
    const size_t n_fft = eg.n_fft;
    const size_t n_freq = eg.n_freq;
    const size_t n_cells = eg.nz_eff * eg.ny_eff * eg.nx_eff;
    const size_t n_ch = channels.size();
    const double dt = eg.dt_eff;
    const double df = 1.0 / (static_cast<double>(n_fft) * dt);
    const bool has_nyquist = (n_fft % 2 == 0);

    double w_power = 0.0;
    double w_sum = 0.0;
    for (double w : window) {
        w_power += w * w;
        w_sum += w;
    }
    w_power = std::max(w_power, 1.0e-30);
    w_sum = std::max(w_sum, 1.0e-30);

    std::vector<double> traces;
    std::vector<double> ref_m0;
    std::vector<uint8_t> active;
    resample_to_cell_major(req.grid, eg, channels, is_transverse, e1, e2,
                           req.data, req.reference_m0, req.active_mask,
                           traces, ref_m0, active);

    size_t n_active = 0;
    for (uint8_t a : active) n_active += (a != 0 ? 1 : 0);
    const double inv_active = 1.0 / static_cast<double>(std::max<size_t>(1, n_active));

    Fft1dPlan plan(n_fft);
    out.telemetry.used_mkl_dfti = plan.uses_mkl() ? 1u : 0u;

    if (out.frequencies_hz) {
        for (size_t k = 0; k < n_freq; ++k) {
            out.frequencies_hz[k] = static_cast<double>(k) * df;
        }
    }

    std::vector<double> psd(n_freq, 0.0);
    std::vector<double> power_spec(n_freq, 0.0);
    std::vector<double> amp_spec(n_freq, 0.0);
    std::vector<double> chi_re(n_freq, 0.0);
    std::vector<double> chi_im(n_freq, 0.0);

    const bool extract_modes =
        req.n_focus > 0 && req.focus_freqs_hz != nullptr && out.modes_re != nullptr && out.modes_im != nullptr;
    const size_t n_focus = extract_modes ? static_cast<size_t>(req.n_focus) : 0;
    const size_t chi_ch = select_chi_channel(channels, e1, e2);

    if (req.fft_method == FULLMAG_PP_FFT_COHERENT_MEAN) {
        // Method 1: average spatially first, then 1D FFT.
        std::vector<double> mean_traces(n_ch * nt, 0.0);
        std::vector<double> mean_ref(n_ch, 0.0);
        for (size_t cell = 0; cell < n_cells; ++cell) {
            if (!active[cell]) continue;
            for (size_t ch = 0; ch < n_ch; ++ch) {
                if (!ref_m0.empty()) mean_ref[ch] += ref_m0[cell * n_ch + ch] * inv_active;
                const double *src = &traces[(cell * n_ch + ch) * nt];
                double *dst = &mean_traces[ch * nt];
                for (size_t t = 0; t < nt; ++t) {
                    dst[t] += src[t] * inv_active;
                }
            }
        }
        for (size_t ch = 0; ch < n_ch; ++ch) {
            preprocess_trace_1d(&mean_traces[ch * nt], nt, req.pre.baseline_mode, req.pre.detrend_mode,
                                mean_ref[ch]);
        }

        std::vector<Complex> buf(n_fft, Complex(0.0, 0.0));
        std::vector<Complex> scratch(plan.scratch_size());
        if (is_transverse) {
            for (size_t t = 0; t < nt; ++t) {
                buf[t] = Complex(mean_traces[0 * nt + t] * window[t], mean_traces[1 * nt + t] * window[t]);
            }
            plan.transform(buf.data(), scratch, false);
            for (size_t k = 0; k < n_freq; ++k) {
                const bool is_edge = (k == 0) || (has_nyquist && k == n_freq - 1);
                const double one_sided = is_edge ? 1.0 : 2.0;
                const size_t neg_idx = (n_fft - k) % n_fft;
                const double p_sq = is_edge ? std::norm(buf[k]) : (std::norm(buf[k]) + std::norm(buf[neg_idx]));
                const double p_hz = dt * p_sq / w_power;
                psd[k] = p_hz;
                power_spec[k] = p_hz * df;
                amp_spec[k] = std::sqrt(p_sq) / w_sum;
                const Complex x1 = (buf[k] + std::conj(buf[neg_idx])) * 0.5;
                chi_re[k] = x1.real() * (one_sided / w_sum);
                chi_im[k] = -x1.imag() * (one_sided / w_sum);
            }
        } else {
            for (size_t ch = 0; ch < n_ch; ++ch) {
                std::fill(buf.begin(), buf.end(), Complex(0.0, 0.0));
                for (size_t t = 0; t < nt; ++t) {
                    buf[t] = Complex(mean_traces[ch * nt + t] * window[t], 0.0);
                }
                plan.transform(buf.data(), scratch, false);
                for (size_t k = 0; k < n_freq; ++k) {
                    const bool is_edge = (k == 0) || (has_nyquist && k == n_freq - 1);
                    const double one_sided = is_edge ? 1.0 : 2.0;
                    const double p_sq = std::norm(buf[k]);
                    const double p_hz = one_sided * dt * p_sq / w_power;
                    psd[k] += p_hz;
                    power_spec[k] += p_hz * df;
                    amp_spec[k] += (one_sided * one_sided) * p_sq / (w_sum * w_sum);
                    if (ch == chi_ch) {
                        chi_re[k] = buf[k].real() * (one_sided / w_sum);
                        chi_im[k] = -buf[k].imag() * (one_sided / w_sum);
                    }
                }
            }
            for (size_t k = 0; k < n_freq; ++k) {
                amp_spec[k] = std::sqrt(std::max(0.0, amp_spec[k]));
            }
        }

        // Exact multi-frequency 3D mode extraction (OpenMP parallel across spatial cells).
        if (extract_modes) {
            const double f_nyq = 0.5 / dt;
            std::vector<double> amp_scales(n_focus, 2.0 / w_sum);
            std::vector<Complex> phase_table(n_focus * nt);
            for (size_t fi = 0; fi < n_focus; ++fi) {
                const double f0 = req.focus_freqs_hz[fi];
                const bool is_edge =
                    (std::abs(f0) <= 0.5 * df) ||
                    (has_nyquist && std::abs(f0 - f_nyq) <= 0.5 * df);
                amp_scales[fi] = (is_edge ? 1.0 : 2.0) / w_sum;
                for (size_t t = 0; t < nt; ++t) {
                    const double ang = -2.0 * kPi * f0 * (static_cast<double>(t) * dt);
                    phase_table[fi * nt + t] = Complex(std::cos(ang), std::sin(ang)) * window[t];
                }
            }
#if defined(FULLMAG_POSTPROCESS_HAS_OPENMP) && FULLMAG_POSTPROCESS_HAS_OPENMP
#pragma omp parallel for schedule(static)
#endif
            for (int64_t cell_i = 0; cell_i < static_cast<int64_t>(n_cells); ++cell_i) {
                const size_t cell = static_cast<size_t>(cell_i);
                if (!active[cell]) {
                    for (size_t fi = 0; fi < n_focus; ++fi) {
                        for (size_t ch = 0; ch < n_ch; ++ch) {
                            const size_t oidx = (fi * n_cells + cell) * n_ch + ch;
                            out.modes_re[oidx] = 0.0;
                            out.modes_im[oidx] = 0.0;
                        }
                    }
                    continue;
                }
                for (size_t ch = 0; ch < n_ch; ++ch) {
                    double *tr = &traces[(cell * n_ch + ch) * nt];
                    const double r0 = ref_m0.empty() ? 0.0 : ref_m0[cell * n_ch + ch];
                    preprocess_trace_1d(tr, nt, req.pre.baseline_mode, req.pre.detrend_mode, r0);
                    for (size_t fi = 0; fi < n_focus; ++fi) {
                        Complex acc(0.0, 0.0);
                        const Complex *ph = &phase_table[fi * nt];
                        for (size_t t = 0; t < nt; ++t) {
                            acc += ph[t] * tr[t];
                        }
                        acc *= amp_scales[fi];
                        const size_t oidx = (fi * n_cells + cell) * n_ch + ch;
                        out.modes_re[oidx] = acc.real();
                        out.modes_im[oidx] = acc.imag();
                    }
                }
            }
        }
    } else {
        // Method 2: per-cell temporal FFT -> spatial mean of |FFT|^2 (incoherent power sum)
        // + simultaneous multi-peak 3D mode extraction in the SAME pass!
        const double f_nyq = 0.5 / dt;
        std::vector<double> amp_scales;
        std::vector<Complex> phase_table;
        std::vector<int64_t> focus_exact_bins;
        if (extract_modes) {
            amp_scales.assign(n_focus, 2.0 / w_sum);
            phase_table.resize(n_focus * nt);
            focus_exact_bins.assign(n_focus, -1);
            for (size_t fi = 0; fi < n_focus; ++fi) {
                const double f0 = req.focus_freqs_hz[fi];
                const bool is_edge =
                    (std::abs(f0) <= 0.5 * df) ||
                    (has_nyquist && std::abs(f0 - f_nyq) <= 0.5 * df);
                amp_scales[fi] = (is_edge ? 1.0 : 2.0) / w_sum;
                const double bin_f = f0 / df;
                const int64_t nearest = static_cast<int64_t>(std::llround(bin_f));
                if (nearest >= 0 && static_cast<size_t>(nearest) < n_freq &&
                    std::abs(bin_f - static_cast<double>(nearest)) < 1.0e-7) {
                    focus_exact_bins[fi] = nearest;
                }
                for (size_t t = 0; t < nt; ++t) {
                    const double ang = -2.0 * kPi * f0 * (static_cast<double>(t) * dt);
                    phase_table[fi * nt + t] = Complex(std::cos(ang), std::sin(ang)) * window[t];
                }
            }
        }

        const int n_threads = static_cast<int>(current_cpu_threads());
        std::vector<std::vector<double>> tls_psd(n_threads, std::vector<double>(n_freq, 0.0));
        std::vector<std::vector<double>> tls_amp2(n_threads, std::vector<double>(n_freq, 0.0));
        std::vector<std::vector<double>> tls_chi_re(n_threads, std::vector<double>(n_freq, 0.0));
        std::vector<std::vector<double>> tls_chi_im(n_threads, std::vector<double>(n_freq, 0.0));

#if defined(FULLMAG_POSTPROCESS_HAS_OPENMP) && FULLMAG_POSTPROCESS_HAS_OPENMP
#pragma omp parallel
#endif
        {
#if defined(FULLMAG_POSTPROCESS_HAS_OPENMP) && FULLMAG_POSTPROCESS_HAS_OPENMP
            const int tid = omp_get_thread_num();
#else
            const int tid = 0;
#endif
            std::vector<Complex> buf(n_fft);
            std::vector<Complex> scratch(plan.scratch_size());
            auto &l_psd = tls_psd[tid];
            auto &l_amp2 = tls_amp2[tid];
            auto &l_chi_re = tls_chi_re[tid];
            auto &l_chi_im = tls_chi_im[tid];

#if defined(FULLMAG_POSTPROCESS_HAS_OPENMP) && FULLMAG_POSTPROCESS_HAS_OPENMP
#pragma omp for schedule(static)
#endif
            for (int64_t cell_i = 0; cell_i < static_cast<int64_t>(n_cells); ++cell_i) {
                const size_t cell = static_cast<size_t>(cell_i);
                if (!active[cell]) {
                    if (extract_modes) {
                        for (size_t fi = 0; fi < n_focus; ++fi) {
                            for (size_t ch = 0; ch < n_ch; ++ch) {
                                const size_t oidx = (fi * n_cells + cell) * n_ch + ch;
                                out.modes_re[oidx] = 0.0;
                                out.modes_im[oidx] = 0.0;
                            }
                        }
                    }
                    continue;
                }
                for (size_t ch = 0; ch < n_ch; ++ch) {
                    double *tr = &traces[(cell * n_ch + ch) * nt];
                    const double r0 = ref_m0.empty() ? 0.0 : ref_m0[cell * n_ch + ch];
                    preprocess_trace_1d(tr, nt, req.pre.baseline_mode, req.pre.detrend_mode, r0);
                }

                if (is_transverse) {
                    std::fill(buf.begin(), buf.end(), Complex(0.0, 0.0));
                    const double *tr0 = &traces[(cell * n_ch + 0) * nt];
                    const double *tr1 = &traces[(cell * n_ch + 1) * nt];
                    for (size_t t = 0; t < nt; ++t) {
                        buf[t] = Complex(tr0[t] * window[t], tr1[t] * window[t]);
                    }
                    plan.transform(buf.data(), scratch, false);
                    for (size_t k = 0; k < n_freq; ++k) {
                        const bool is_edge = (k == 0) || (has_nyquist && k == n_freq - 1);
                        const double one_sided = is_edge ? 1.0 : 2.0;
                        const size_t neg_idx = (n_fft - k) % n_fft;
                        const double p_sq = is_edge ? std::norm(buf[k]) : (std::norm(buf[k]) + std::norm(buf[neg_idx]));
                        l_psd[k] += (dt * p_sq / w_power) * inv_active;
                        l_amp2[k] += (p_sq / (w_sum * w_sum)) * inv_active;
                        const Complex x1 = (buf[k] + std::conj(buf[neg_idx])) * 0.5;
                        l_chi_re[k] += x1.real() * (one_sided / w_sum) * inv_active;
                        l_chi_im[k] += -x1.imag() * (one_sided / w_sum) * inv_active;
                    }
                    if (extract_modes) {
                        for (size_t fi = 0; fi < n_focus; ++fi) {
                            const int64_t eb = focus_exact_bins[fi];
                            const double sc = amp_scales[fi];
                            Complex m1(0.0, 0.0), m2(0.0, 0.0);
                            if (eb >= 0) {
                                const size_t k = static_cast<size_t>(eb);
                                const size_t neg_idx = (n_fft - k) % n_fft;
                                m1 = (buf[k] + std::conj(buf[neg_idx])) * (0.5 * sc);
                                m2 = (buf[k] - std::conj(buf[neg_idx])) * Complex(0.0, -0.5 * sc);
                            } else {
                                const Complex *ph = &phase_table[fi * nt];
                                for (size_t t = 0; t < nt; ++t) {
                                    m1 += ph[t] * tr0[t];
                                    m2 += ph[t] * tr1[t];
                                }
                                m1 *= sc;
                                m2 *= sc;
                            }
                            const size_t oidx0 = (fi * n_cells + cell) * n_ch + 0;
                            const size_t oidx1 = (fi * n_cells + cell) * n_ch + 1;
                            out.modes_re[oidx0] = m1.real();
                            out.modes_im[oidx0] = m1.imag();
                            out.modes_re[oidx1] = m2.real();
                            out.modes_im[oidx1] = m2.imag();
                        }
                    }
                } else {
                    for (size_t ch = 0; ch < n_ch; ++ch) {
                        const double *tr = &traces[(cell * n_ch + ch) * nt];
                        std::fill(buf.begin(), buf.end(), Complex(0.0, 0.0));
                        for (size_t t = 0; t < nt; ++t) {
                            buf[t] = Complex(tr[t] * window[t], 0.0);
                        }
                        plan.transform(buf.data(), scratch, false);
                        for (size_t k = 0; k < n_freq; ++k) {
                            const bool is_edge = (k == 0) || (has_nyquist && k == n_freq - 1);
                            const double one_sided = is_edge ? 1.0 : 2.0;
                            const double p_sq = std::norm(buf[k]);
                            l_psd[k] += (one_sided * dt * p_sq / w_power) * inv_active;
                            l_amp2[k] += ((one_sided * one_sided) * p_sq / (w_sum * w_sum)) * inv_active;
                            if (ch == chi_ch) {
                                l_chi_re[k] += buf[k].real() * (one_sided / w_sum) * inv_active;
                                l_chi_im[k] += -buf[k].imag() * (one_sided / w_sum) * inv_active;
                            }
                        }
                        if (extract_modes) {
                            for (size_t fi = 0; fi < n_focus; ++fi) {
                                const int64_t eb = focus_exact_bins[fi];
                                const double sc = amp_scales[fi];
                                Complex mc(0.0, 0.0);
                                if (eb >= 0) {
                                    mc = buf[static_cast<size_t>(eb)] * sc;
                                } else {
                                    const Complex *ph = &phase_table[fi * nt];
                                    for (size_t t = 0; t < nt; ++t) mc += ph[t] * tr[t];
                                    mc *= sc;
                                }
                                const size_t oidx = (fi * n_cells + cell) * n_ch + ch;
                                out.modes_re[oidx] = mc.real();
                                out.modes_im[oidx] = mc.imag();
                            }
                        }
                    }
                }
            }
        }

        for (int t = 0; t < n_threads; ++t) {
            for (size_t k = 0; k < n_freq; ++k) {
                psd[k] += tls_psd[t][k];
                amp_spec[k] += tls_amp2[t][k];
                chi_re[k] += tls_chi_re[t][k];
                chi_im[k] += tls_chi_im[t][k];
            }
        }
        for (size_t k = 0; k < n_freq; ++k) {
            power_spec[k] = psd[k] * df;
            amp_spec[k] = std::sqrt(std::max(0.0, amp_spec[k]));
        }
    }

    // Apply optional DC bin zeroing and frequency window mask
    for (size_t k = 0; k < n_freq; ++k) {
        const double f_hz = static_cast<double>(k) * df;
        const bool suppress =
            (req.pre.remove_dc_bin != 0 && k == 0) ||
            (req.pre.f_min_hz > 0.0 && f_hz < req.pre.f_min_hz) ||
            (req.pre.f_max_hz > 0.0 && f_hz > req.pre.f_max_hz);
        if (suppress) {
            psd[k] = 0.0;
            power_spec[k] = 0.0;
            amp_spec[k] = 0.0;
            chi_re[k] = 0.0;
            chi_im[k] = 0.0;
        }
        if (out.psd) out.psd[k] = psd[k];
        if (out.power_spectrum) out.power_spectrum[k] = power_spec[k];
        if (out.amplitude_spectrum) out.amplitude_spectrum[k] = amp_spec[k];
        if (out.chi_real) out.chi_real[k] = chi_re[k];
        if (out.chi_imag) out.chi_imag[k] = chi_im[k];
    }
}

void cpu_run_dispersion(const fullmag_pp_dispersion_req_v1 &req,
                        const EffectiveGrid &eg,
                        const std::vector<int> &channels,
                        bool is_transverse,
                        const double e1[3],
                        const double e2[3],
                        const std::vector<double> &t_window,
                        fullmag_pp_dispersion_out_v1 &out) {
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
    const bool has_nyquist = (n_fft % 2 == 0);
    const size_t k_zp = static_cast<size_t>(std::max<uint32_t>(1, req.k_zero_pad_factor));

    double w_power = 0.0;
    for (double w : t_window) w_power += w * w;
    w_power = std::max(w_power, 1.0e-30);

    std::vector<double> traces;
    std::vector<double> ref_m0;
    std::vector<uint8_t> active;
    resample_to_cell_major(req.grid, eg, channels, is_transverse, e1, e2,
                           req.data, req.reference_m0, req.active_mask,
                           traces, ref_m0, active);

    // Preprocess every active cell along time
#if defined(FULLMAG_POSTPROCESS_HAS_OPENMP) && FULLMAG_POSTPROCESS_HAS_OPENMP
#pragma omp parallel for schedule(static)
#endif
    for (int64_t cell_i = 0; cell_i < static_cast<int64_t>(n_cells); ++cell_i) {
        const size_t cell = static_cast<size_t>(cell_i);
        if (!active[cell]) continue;
        for (size_t ch = 0; ch < n_ch; ++ch) {
            double *tr = &traces[(cell * n_ch + ch) * nt];
            const double r0 = ref_m0.empty() ? 0.0 : ref_m0[cell * n_ch + ch];
            preprocess_trace_1d(tr, nt, req.pre.baseline_mode, req.pre.detrend_mode, r0);
        }
    }

    if (out.frequencies_hz) {
        for (size_t k = 0; k < n_freq; ++k) out.frequencies_hz[k] = static_cast<double>(k) * df;
    }

    // Treat transverse as two real orthogonal channels (e1, e2) whose one-sided powers sum:
    // preserves BOTH right-handed and left-handed LLG precession branches at (+k, +omega) without
    // discarding the physical negative-frequency complex branch.
    const size_t n_eff_ch = n_ch;
    Fft1dPlan ifft_t(n_fft);
    out.telemetry.used_mkl_dfti = ifft_t.uses_mkl() ? 1u : 0u;

    auto read_cell_t = [&](size_t iz, size_t iy, size_t ix, size_t ch, size_t t) -> Complex {
        const size_t cell = (iz * ny + iy) * nx + ix;
        if (!active[cell]) return Complex(0.0, 0.0);
        return Complex(traces[(cell * n_ch + ch) * nt + t], 0.0);
    };

    if (req.dim_mode == 1) {
        const double theta = req.axis_angle_deg * (kPi / 180.0);
        const double cos_t = std::cos(theta);
        const double sin_t = std::sin(theta);
        const bool pure_x = (ny == 1) || (std::abs(sin_t) < 1.0e-5);
        const bool pure_y = !pure_x && (nx > 1 && ny > 1 && std::abs(cos_t) < 1.0e-5);

        if (pure_x || pure_y) {
            const size_t n_prop = pure_x ? nx : ny;
            const size_t n_orth_xy = pure_x ? ny : nx;
            const double d_prop = pure_x ? eg.dx_eff : eg.dy_eff;
            const size_t nk = n_prop * k_zp;
            out.nk1 = nk;
            out.nk2 = 1;
            if (out.k1_axis_rad_per_m) build_fftshift_k_axis(nk, d_prop, out.k1_axis_rad_per_m);
            const std::vector<double> sw = build_window(req.space_window_kind, n_prop, req.space_window_param);
            double sw_power = 0.0;
            for (double v : sw) sw_power += v * v;
            sw_power = std::max(sw_power, 1.0e-30);
            const double norm_base = dt / (sw_power * static_cast<double>(n_prop) * w_power);

            std::vector<double> heat(n_freq * nk, 0.0);
            Fft1dPlan fft_k(nk);
            const int64_t half_k = static_cast<int64_t>(nk / 2);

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
                        if (active[(iz_sel * ny + iy) * nx + ix]) {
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

            for (size_t ch = 0; ch < n_eff_ch; ++ch) {
                for (size_t line : active_lines) {
                    const size_t iz_sel = incoherent_orth ? (line / n_orth_xy) : 0;
                    const size_t io_sel = incoherent_orth ? (line % n_orth_xy) : 0;
                    // Spatial FFT per timestep -> k_ts[ik * nt + t]
                    std::vector<Complex> k_ts(nk * nt, Complex(0.0, 0.0));
#if defined(FULLMAG_POSTPROCESS_HAS_OPENMP) && FULLMAG_POSTPROCESS_HAS_OPENMP
#pragma omp parallel
#endif
                    {
                        std::vector<Complex> sbuf(nk);
                        std::vector<Complex> sscr(fft_k.scratch_size());
#if defined(FULLMAG_POSTPROCESS_HAS_OPENMP) && FULLMAG_POSTPROCESS_HAS_OPENMP
#pragma omp for schedule(static)
#endif
                        for (int64_t ti = 0; ti < static_cast<int64_t>(nt); ++ti) {
                            const size_t t = static_cast<size_t>(ti);
                            std::fill(sbuf.begin(), sbuf.end(), Complex(0.0, 0.0));
                            for (size_t ip = 0; ip < n_prop; ++ip) {
                                Complex val(0.0, 0.0);
                                if (incoherent_orth) {
                                    const size_t ix = pure_x ? ip : io_sel;
                                    const size_t iy = pure_x ? io_sel : ip;
                                    val = read_cell_t(iz_sel, iy, ix, ch, t);
                                } else {
                                    size_t cnt = 0;
                                    for (size_t iz = 0; iz < nz; ++iz) {
                                        for (size_t io = 0; io < n_orth_xy; ++io) {
                                            const size_t ix = pure_x ? ip : io;
                                            const size_t iy = pure_x ? io : ip;
                                            const size_t c_idx = (iz * ny + iy) * nx + ix;
                                            if (!active[c_idx]) continue;
                                            val += read_cell_t(iz, iy, ix, ch, t);
                                            ++cnt;
                                        }
                                    }
                                    if (cnt > 0) val /= static_cast<double>(cnt);
                                }
                                sbuf[ip] = val * sw[ip];
                            }
                            if (nk > 1) fft_k.transform(sbuf.data(), sscr, false);
                            for (size_t ik = 0; ik < nk; ++ik) {
                                const int64_t sb = static_cast<int64_t>(ik) - half_k;
                                const size_t bin = (sb >= 0) ? static_cast<size_t>(sb) : static_cast<size_t>(sb + static_cast<int64_t>(nk));
                                k_ts[ik * nt + t] = sbuf[bin];
                            }
                        }
                    }

                    // Temporal inverse FFT exp(+i*omega*t) per k
#if defined(FULLMAG_POSTPROCESS_HAS_OPENMP) && FULLMAG_POSTPROCESS_HAS_OPENMP
#pragma omp parallel
#endif
                    {
                        std::vector<Complex> tbuf(n_fft);
                        std::vector<Complex> tscr(ifft_t.scratch_size());
#if defined(FULLMAG_POSTPROCESS_HAS_OPENMP) && FULLMAG_POSTPROCESS_HAS_OPENMP
#pragma omp for schedule(static)
#endif
                        for (int64_t iki = 0; iki < static_cast<int64_t>(nk); ++iki) {
                            const size_t ik = static_cast<size_t>(iki);
                            std::fill(tbuf.begin(), tbuf.end(), Complex(0.0, 0.0));
                            for (size_t t = 0; t < nt; ++t) {
                                tbuf[t] = k_ts[ik * nt + t] * t_window[t];
                            }
                            ifft_t.transform(tbuf.data(), tscr, true);
                            for (size_t f = 0; f < n_freq; ++f) {
                                const double one_sided = (f == 0 || (has_nyquist && f == n_freq - 1)) ? 1.0 : 2.0;
                                const double p = one_sided * std::norm(tbuf[f]) * norm_base * inv_lines;
                                heat[f * nk + ik] += p;
                            }
                        }
                    }
                }
            }

            // DC / frequency filter + write output + optional BZ folding
            for (size_t f = 0; f < n_freq; ++f) {
                const double f_hz = static_cast<double>(f) * df;
                const bool suppress =
                    (req.pre.remove_dc_bin != 0 && f == 0) ||
                    (req.pre.f_min_hz > 0.0 && f_hz < req.pre.f_min_hz) ||
                    (req.pre.f_max_hz > 0.0 && f_hz > req.pre.f_max_hz);
                double row_sum = 0.0;
                for (size_t ik = 0; ik < nk; ++ik) {
                    if (suppress) heat[f * nk + ik] = 0.0;
                    if (out.heatmap_2d) out.heatmap_2d[f * nk + ik] = heat[f * nk + ik];
                    row_sum += heat[f * nk + ik];
                }
                if (out.psd) {
                    // Parseval-consistent spatially averaged temporal PSD [1/Hz]
                    out.psd[f] = row_sum * (static_cast<double>(n_prop) / static_cast<double>(std::max<size_t>(1, nk)));
                }
            }
            if (req.fold_period_m > 0.0 && out.k1_axis_rad_per_m) {
                std::vector<double> fk, fh;
                fold_1d_dispersion(heat.data(), out.k1_axis_rad_per_m, n_freq, nk, req.fold_period_m, req.fold_agg, fk, fh);
                out.folded_nk = fk.size();
                if (out.folded_k_axis) std::copy(fk.begin(), fk.end(), out.folded_k_axis);
                if (out.folded_heatmap) std::copy(fh.begin(), fh.end(), out.folded_heatmap);
            }
            return;
        }

        // Arbitrary propagation angle in XY plane: 2D spatial FFT then ray interpolation + temporal IFFT.
        const size_t nkx = nx * k_zp;
        const size_t nky = ny * k_zp;
        const size_t nk = std::max(nkx, nky);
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
        const std::vector<double> swx = build_window(req.space_window_kind, nx, req.space_window_param);
        const std::vector<double> swy = build_window(req.space_window_kind, ny, req.space_window_param);
        double swp = 0.0;
        for (double vy : swy) for (double vx : swx) swp += (vx * vy) * (vx * vy);
        swp = std::max(swp, 1.0e-30);
        const double norm_base = dt / (swp * static_cast<double>(nx * ny) * w_power);

        Fft1dPlan fft_x(nkx), fft_y(nky);
        const int64_t hx = static_cast<int64_t>(nkx / 2);
        const int64_t hy = static_cast<int64_t>(nky / 2);
        std::vector<double> heat(n_freq * nk, 0.0);
        const bool incoherent_z = (req.orth_avg_mode == FULLMAG_PP_ORTH_INCOHERENT_POWER && nz > 1);
        std::vector<size_t> active_z_planes;
        if (incoherent_z) {
            active_z_planes.reserve(nz);
            for (size_t iz = 0; iz < nz; ++iz) {
                bool has_active = false;
                for (size_t iy = 0; iy < ny && !has_active; ++iy) {
                    for (size_t ix = 0; ix < nx; ++ix) {
                        if (active[(iz * ny + iy) * nx + ix]) {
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
        const double inv_zp = 1.0 / static_cast<double>(std::max<size_t>(1, active_z_planes.size()));

        for (size_t ch = 0; ch < n_eff_ch; ++ch) {
            for (size_t zp : active_z_planes) {
                std::vector<Complex> k_ts(nk * nt, Complex(0.0, 0.0));
#if defined(FULLMAG_POSTPROCESS_HAS_OPENMP) && FULLMAG_POSTPROCESS_HAS_OPENMP
#pragma omp parallel
#endif
                {
                    std::vector<Complex> plane(nky * nkx);
                    std::vector<Complex> col(nky);
                    std::vector<Complex> sx(fft_x.scratch_size()), sy(fft_y.scratch_size());
#if defined(FULLMAG_POSTPROCESS_HAS_OPENMP) && FULLMAG_POSTPROCESS_HAS_OPENMP
#pragma omp for schedule(static)
#endif
                    for (int64_t ti = 0; ti < static_cast<int64_t>(nt); ++ti) {
                        const size_t t = static_cast<size_t>(ti);
                        std::fill(plane.begin(), plane.end(), Complex(0.0, 0.0));
                        for (size_t iy = 0; iy < ny; ++iy) {
                            for (size_t ix = 0; ix < nx; ++ix) {
                                Complex val(0.0, 0.0);
                                if (incoherent_z) {
                                    val = read_cell_t(zp, iy, ix, ch, t);
                                } else {
                                    size_t cnt = 0;
                                    for (size_t iz = 0; iz < nz; ++iz) {
                                        if (!active[(iz * ny + iy) * nx + ix]) continue;
                                        val += read_cell_t(iz, iy, ix, ch, t);
                                        ++cnt;
                                    }
                                    if (cnt > 0) val /= static_cast<double>(cnt);
                                }
                                plane[iy * nkx + ix] = val * (swx[ix] * swy[iy]);
                            }
                        }
                        if (nkx > 1) {
                            for (size_t iy = 0; iy < ny; ++iy) fft_x.transform(&plane[iy * nkx], sx, false);
                        }
                        if (nky > 1) {
                            for (size_t ix = 0; ix < nkx; ++ix) {
                                for (size_t iy = 0; iy < nky; ++iy) col[iy] = plane[iy * nkx + ix];
                                fft_y.transform(col.data(), sy, false);
                                for (size_t iy = 0; iy < nky; ++iy) plane[iy * nkx + ix] = col[iy];
                            }
                        }
                        for (size_t ik = 0; ik < nk; ++ik) {
                            const double kv = k_ray[ik];
                            const int64_t ix_s = std::clamp<int64_t>(static_cast<int64_t>(std::llround((kv * cos_t - kx_ax[0]) / dkx)), 0, static_cast<int64_t>(nkx - 1));
                            const int64_t iy_s = std::clamp<int64_t>(static_cast<int64_t>(std::llround((kv * sin_t - ky_ax[0]) / dky)), 0, static_cast<int64_t>(nky - 1));
                            const int64_t sbx = ix_s - hx;
                            const int64_t sby = iy_s - hy;
                            const size_t bx = (sbx >= 0) ? static_cast<size_t>(sbx) : static_cast<size_t>(sbx + static_cast<int64_t>(nkx));
                            const size_t by = (sby >= 0) ? static_cast<size_t>(sby) : static_cast<size_t>(sby + static_cast<int64_t>(nky));
                            k_ts[ik * nt + t] = plane[by * nkx + bx];
                        }
                    }
                }
#if defined(FULLMAG_POSTPROCESS_HAS_OPENMP) && FULLMAG_POSTPROCESS_HAS_OPENMP
#pragma omp parallel
#endif
                {
                    std::vector<Complex> tbuf(n_fft), tscr(ifft_t.scratch_size());
#if defined(FULLMAG_POSTPROCESS_HAS_OPENMP) && FULLMAG_POSTPROCESS_HAS_OPENMP
#pragma omp for schedule(static)
#endif
                    for (int64_t iki = 0; iki < static_cast<int64_t>(nk); ++iki) {
                        const size_t ik = static_cast<size_t>(iki);
                        std::fill(tbuf.begin(), tbuf.end(), Complex(0.0, 0.0));
                        for (size_t t = 0; t < nt; ++t) tbuf[t] = k_ts[ik * nt + t] * t_window[t];
                        ifft_t.transform(tbuf.data(), tscr, true);
                        for (size_t f = 0; f < n_freq; ++f) {
                            const double one_sided = (f == 0 || (has_nyquist && f == n_freq - 1)) ? 1.0 : 2.0;
                            heat[f * nk + ik] += one_sided * std::norm(tbuf[f]) * norm_base * inv_zp;
                        }
                    }
                }
            }
        }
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
        return;
    }

    // dim_mode == 2: Full 2D k-space S(kx, ky, f) (NO 64x64 truncation!)
    const size_t nkx = nx * k_zp;
    const size_t nky = ny * k_zp;
    out.nk1 = nkx;
    out.nk2 = nky;
    if (out.k1_axis_rad_per_m) build_fftshift_k_axis(nkx, eg.dx_eff, out.k1_axis_rad_per_m);
    if (out.k2_axis_rad_per_m) build_fftshift_k_axis(nky, eg.dy_eff, out.k2_axis_rad_per_m);

    const std::vector<double> swx = build_window(req.space_window_kind, nx, req.space_window_param);
    const std::vector<double> swy = build_window(req.space_window_kind, ny, req.space_window_param);
    double swp = 0.0;
    for (double vy : swy) for (double vx : swx) swp += (vx * vy) * (vx * vy);
    swp = std::max(swp, 1.0e-30);
    const double norm_base = dt / (swp * static_cast<double>(nx * ny) * w_power);

    Fft1dPlan fft_x(nkx), fft_y(nky);
    const int64_t hx = static_cast<int64_t>(nkx / 2);
    const int64_t hy = static_cast<int64_t>(nky / 2);
    const size_t n_kcells = nkx * nky;

    std::vector<double> cube(n_kcells * n_freq, 0.0);
    const bool incoherent_z = (req.orth_avg_mode == FULLMAG_PP_ORTH_INCOHERENT_POWER && nz > 1);
    std::vector<size_t> active_z_planes;
    if (incoherent_z) {
        active_z_planes.reserve(nz);
        for (size_t iz = 0; iz < nz; ++iz) {
            bool has_active = false;
            for (size_t iy = 0; iy < ny && !has_active; ++iy) {
                for (size_t ix = 0; ix < nx; ++ix) {
                    if (active[(iz * ny + iy) * nx + ix]) {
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
    const double inv_zp = 1.0 / static_cast<double>(std::max<size_t>(1, active_z_planes.size()));

    for (size_t ch = 0; ch < n_eff_ch; ++ch) {
        for (size_t zp : active_z_planes) {
            std::vector<Complex> k_vol(n_kcells * nt, Complex(0.0, 0.0));
#if defined(FULLMAG_POSTPROCESS_HAS_OPENMP) && FULLMAG_POSTPROCESS_HAS_OPENMP
#pragma omp parallel
#endif
            {
                std::vector<Complex> plane(nky * nkx);
                std::vector<Complex> col(nky);
                std::vector<Complex> sx(fft_x.scratch_size()), sy(fft_y.scratch_size());
#if defined(FULLMAG_POSTPROCESS_HAS_OPENMP) && FULLMAG_POSTPROCESS_HAS_OPENMP
#pragma omp for schedule(static)
#endif
                for (int64_t ti = 0; ti < static_cast<int64_t>(nt); ++ti) {
                    const size_t t = static_cast<size_t>(ti);
                    std::fill(plane.begin(), plane.end(), Complex(0.0, 0.0));
                    for (size_t iy = 0; iy < ny; ++iy) {
                        for (size_t ix = 0; ix < nx; ++ix) {
                            Complex val(0.0, 0.0);
                            if (incoherent_z) {
                                val = read_cell_t(zp, iy, ix, ch, t);
                            } else {
                                size_t cnt = 0;
                                for (size_t iz = 0; iz < nz; ++iz) {
                                    if (!active[(iz * ny + iy) * nx + ix]) continue;
                                    val += read_cell_t(iz, iy, ix, ch, t);
                                    ++cnt;
                                }
                                if (cnt > 0) val /= static_cast<double>(cnt);
                            }
                            plane[iy * nkx + ix] = val * (swx[ix] * swy[iy]);
                        }
                    }
                    if (nkx > 1) {
                        for (size_t iy = 0; iy < ny; ++iy) fft_x.transform(&plane[iy * nkx], sx, false);
                    }
                    if (nky > 1) {
                        for (size_t ix = 0; ix < nkx; ++ix) {
                            for (size_t iy = 0; iy < nky; ++iy) col[iy] = plane[iy * nkx + ix];
                            fft_y.transform(col.data(), sy, false);
                            for (size_t iy = 0; iy < nky; ++iy) plane[iy * nkx + ix] = col[iy];
                        }
                    }
                    for (size_t ikx = 0; ikx < nkx; ++ikx) {
                        const int64_t sbx = static_cast<int64_t>(ikx) - hx;
                        const size_t bx = (sbx >= 0) ? static_cast<size_t>(sbx) : static_cast<size_t>(sbx + static_cast<int64_t>(nkx));
                        for (size_t iky = 0; iky < nky; ++iky) {
                            const int64_t sby = static_cast<int64_t>(iky) - hy;
                            const size_t by = (sby >= 0) ? static_cast<size_t>(sby) : static_cast<size_t>(sby + static_cast<int64_t>(nky));
                            k_vol[(ikx * nky + iky) * nt + t] = plane[by * nkx + bx];
                        }
                    }
                }
            }

#if defined(FULLMAG_POSTPROCESS_HAS_OPENMP) && FULLMAG_POSTPROCESS_HAS_OPENMP
#pragma omp parallel
#endif
            {
                std::vector<Complex> tbuf(n_fft), tscr(ifft_t.scratch_size());
#if defined(FULLMAG_POSTPROCESS_HAS_OPENMP) && FULLMAG_POSTPROCESS_HAS_OPENMP
#pragma omp for schedule(static)
#endif
                for (int64_t kc_i = 0; kc_i < static_cast<int64_t>(n_kcells); ++kc_i) {
                    const size_t kc = static_cast<size_t>(kc_i);
                    std::fill(tbuf.begin(), tbuf.end(), Complex(0.0, 0.0));
                    for (size_t t = 0; t < nt; ++t) tbuf[t] = k_vol[kc * nt + t] * t_window[t];
                    ifft_t.transform(tbuf.data(), tscr, true);
                    for (size_t f = 0; f < n_freq; ++f) {
                        const double one_sided = (f == 0 || (has_nyquist && f == n_freq - 1)) ? 1.0 : 2.0;
                        cube[kc * n_freq + f] += one_sided * std::norm(tbuf[f]) * norm_base * inv_zp;
                    }
                }
            }
        }
    }

    // Frequency filter + global PSD (Parseval-consistent 1/Hz) + parabolic ridge f(kx, ky) + IFC slice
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
    if (out.cube_s_kf) {
        std::copy(cube.begin(), cube.end(), out.cube_s_kf);
    }
}

void cpu_run_fem_dispersion(const fullmag_pp_fem_dispersion_req_v1 &req,
                            fullmag_pp_fem_dispersion_out_v1 &out) {
    const size_t n_nodes = static_cast<size_t>(req.n_nodes);
    const size_t n_freq = static_cast<size_t>(req.n_freq);
    const size_t n_k = static_cast<size_t>(req.n_k);
    const size_t n_comp = static_cast<size_t>(req.n_components);
    std::fill(out.power_fk, out.power_fk + n_freq * n_k, 0.0);
    const double inv_n = 1.0 / static_cast<double>(std::max<size_t>(1, n_nodes));

#if defined(FULLMAG_POSTPROCESS_HAS_OPENMP) && FULLMAG_POSTPROCESS_HAS_OPENMP
#pragma omp parallel for schedule(static)
#endif
    for (int64_t ki = 0; ki < static_cast<int64_t>(n_k); ++ki) {
        const size_t k = static_cast<size_t>(ki);
        const double kx = req.k_vectors_rad_per_m[k * 3 + 0];
        const double ky = req.k_vectors_rad_per_m[k * 3 + 1];
        const double kz = req.k_vectors_rad_per_m[k * 3 + 2];
        std::vector<double> e_re(n_nodes), e_im(n_nodes);
        for (size_t i = 0; i < n_nodes; ++i) {
            const double w = req.weights ? req.weights[i] : inv_n;
            const double dot = kx * req.positions_m[i * 3 + 0] +
                               ky * req.positions_m[i * 3 + 1] +
                               kz * req.positions_m[i * 3 + 2];
            e_re[i] = w * std::cos(dot);
            e_im[i] = -w * std::sin(dot);
        }
        for (size_t c = 0; c < n_comp; ++c) {
            const double *s_re = req.spectra_re + c * n_nodes * n_freq;
            const double *s_im = req.spectra_im + c * n_nodes * n_freq;
            for (size_t f = 0; f < n_freq; ++f) {
                double acc_re = 0.0;
                double acc_im = 0.0;
                for (size_t i = 0; i < n_nodes; ++i) {
                    const double mr = s_re[i * n_freq + f];
                    const double mi = s_im[i * n_freq + f];
                    acc_re += e_re[i] * mr - e_im[i] * mi;
                    acc_im += e_re[i] * mi + e_im[i] * mr;
                }
                out.power_fk[f * n_k + k] += acc_re * acc_re + acc_im * acc_im;
            }
        }
    }
}

// Exact O(N) symmetric positive-definite pentadiagonal Cholesky solve for 1D ALS:
//   (diag(w) + lambda * D2^T D2) z = w * y
void solve_pentadiagonal_spd(size_t n,
                             const std::vector<double> &d0,
                             const std::vector<double> &d1,
                             const std::vector<double> &d2,
                             const std::vector<double> &rhs,
                             std::vector<double> &x) {
    std::vector<double> l0(n, 0.0), l1(n, 0.0), l2(n, 0.0), y(n, 0.0);
    for (size_t i = 0; i < n; ++i) {
        double s = d0[i];
        if (i >= 1) s -= l1[i - 1] * l1[i - 1];
        if (i >= 2) s -= l2[i - 2] * l2[i - 2];
        l0[i] = std::sqrt(std::max(s, 1.0e-30));
        if (i + 1 < n) {
            double s1 = d1[i];
            if (i >= 1) s1 -= l1[i - 1] * l2[i - 1];
            l1[i] = s1 / l0[i];
        }
        if (i + 2 < n) {
            l2[i] = d2[i] / l0[i];
        }
    }
    for (size_t i = 0; i < n; ++i) {
        double s = rhs[i];
        if (i >= 1) s -= l1[i - 1] * y[i - 1];
        if (i >= 2) s -= l2[i - 2] * y[i - 2];
        y[i] = s / l0[i];
    }
    x.resize(n);
    for (int64_t ii = static_cast<int64_t>(n) - 1; ii >= 0; --ii) {
        const size_t i = static_cast<size_t>(ii);
        double s = y[i];
        if (i + 1 < n) s -= l1[i] * x[i + 1];
        if (i + 2 < n) s -= l2[i] * x[i + 2];
        x[i] = s / l0[i];
    }
}

void cpu_als_1d(const double *input, size_t n, double lambda, double p_asym, uint32_t n_iter, std::vector<double> &z) {
    z.assign(input, input + n);
    if (n < 3) return;
    std::vector<double> w(n, 1.0), d0(n), d1(n, 0.0), d2(n, 0.0), rhs(n);
    for (uint32_t it = 0; it < std::max<uint32_t>(1, n_iter); ++it) {
        std::fill(d0.begin(), d0.end(), 0.0);
        std::fill(d1.begin(), d1.end(), 0.0);
        std::fill(d2.begin(), d2.end(), 0.0);
        for (size_t i = 0; i < n; ++i) {
            d0[i] = w[i];
            rhs[i] = w[i] * input[i];
        }
        // Accumulate lambda * D2^T D2 where row k of D2 is [1, -2, 1] on (k, k+1, k+2)
        for (size_t k = 0; k + 2 < n; ++k) {
            d0[k] += lambda;
            d0[k + 1] += 4.0 * lambda;
            d0[k + 2] += lambda;
            d1[k] += -2.0 * lambda;
            d1[k + 1] += -2.0 * lambda;
            d2[k] += lambda;
        }
        solve_pentadiagonal_spd(n, d0, d1, d2, rhs, z);
        for (size_t i = 0; i < n; ++i) {
            w[i] = (input[i] > z[i]) ? p_asym : (1.0 - p_asym);
        }
    }
}

// OpenMP Jacobi-preconditioned Conjugate Gradient for 2D ALS SPD system:
//   (diag(w) + lambda * (Dx^T Dx + Dy^T Dy)) z = w * y
void cpu_als_2d(const double *input, size_t rows, size_t cols, double lambda, double p_asym, uint32_t n_iter, std::vector<double> &z) {
    const size_t n = rows * cols;
    z.assign(input, input + n);
    if (rows < 2 || cols < 2) {
        cpu_als_1d(input, n, lambda, p_asym, n_iter, z);
        return;
    }
    std::vector<double> w(n, 1.0), diag(n), rhs(n), r(n), p(n), Ap(n), inv_d_r(n);

    auto apply_A = [&](const std::vector<double> &v, std::vector<double> &out_v) {
#if defined(FULLMAG_POSTPROCESS_HAS_OPENMP) && FULLMAG_POSTPROCESS_HAS_OPENMP
#pragma omp parallel for schedule(static)
#endif
        for (int64_t ri = 0; ri < static_cast<int64_t>(rows); ++ri) {
            const size_t row = static_cast<size_t>(ri);
            for (size_t col = 0; col < cols; ++col) {
                const size_t idx = row * cols + col;
                double acc = w[idx] * v[idx];
                // 1st-order Laplacian D1^T D1 along row & col (SPD, 5-point stencil)
                if (col > 0) acc += lambda * (v[idx] - v[idx - 1]);
                if (col + 1 < cols) acc += lambda * (v[idx] - v[idx + 1]);
                if (row > 0) acc += lambda * (v[idx] - v[idx - cols]);
                if (row + 1 < rows) acc += lambda * (v[idx] - v[idx + cols]);
                out_v[idx] = acc;
            }
        }
    };

    for (uint32_t it = 0; it < std::max<uint32_t>(1, n_iter); ++it) {
        for (size_t row = 0; row < rows; ++row) {
            for (size_t col = 0; col < cols; ++col) {
                const size_t idx = row * cols + col;
                double deg = 0.0;
                if (col > 0) deg += 1.0;
                if (col + 1 < cols) deg += 1.0;
                if (row > 0) deg += 1.0;
                if (row + 1 < rows) deg += 1.0;
                diag[idx] = std::max(w[idx] + lambda * deg, 1.0e-30);
                rhs[idx] = w[idx] * input[idx];
            }
        }
        apply_A(z, Ap);
        double rhs_norm2 = 0.0;
        double rz = 0.0;
        for (size_t i = 0; i < n; ++i) {
            r[i] = rhs[i] - Ap[i];
            inv_d_r[i] = r[i] / diag[i];
            p[i] = inv_d_r[i];
            rz += r[i] * inv_d_r[i];
            rhs_norm2 += rhs[i] * rhs[i];
        }
        const double tol2 = 1.0e-16 * std::max(rhs_norm2, 1.0);
        const size_t max_cg = std::min<size_t>(500, std::max<size_t>(64, rows + cols));
        for (size_t cg = 0; cg < max_cg; ++cg) {
            double r_norm2 = 0.0;
            for (size_t i = 0; i < n; ++i) r_norm2 += r[i] * r[i];
            if (r_norm2 <= tol2) break;
            apply_A(p, Ap);
            double pAp = 0.0;
            for (size_t i = 0; i < n; ++i) pAp += p[i] * Ap[i];
            if (pAp <= 1.0e-30) break;
            const double alpha = rz / pAp;
            double rz_next = 0.0;
            for (size_t i = 0; i < n; ++i) {
                z[i] += alpha * p[i];
                r[i] -= alpha * Ap[i];
                inv_d_r[i] = r[i] / diag[i];
                rz_next += r[i] * inv_d_r[i];
            }
            const double beta = rz_next / std::max(rz, 1.0e-30);
            for (size_t i = 0; i < n; ++i) p[i] = inv_d_r[i] + beta * p[i];
            rz = rz_next;
        }
        for (size_t i = 0; i < n; ++i) {
            w[i] = (input[i] > z[i]) ? p_asym : (1.0 - p_asym);
        }
    }
}

} // namespace

extern "C" {

FULLMAG_PP_API fullmag_pp_status_t fullmag_pp_device_info(
    fullmag_pp_device_info_v1 *out_info,
    char *err_buf,
    size_t err_buf_len) {
    if (!out_info) {
        set_err(err_buf, err_buf_len, "out_info must not be null");
        return FULLMAG_PP_ERR_INVALID_ARG;
    }
    std::memset(out_info, 0, sizeof(*out_info));
    out_info->cpu_threads = current_cpu_threads();
#if defined(FULLMAG_POSTPROCESS_HAS_OPENMP) && FULLMAG_POSTPROCESS_HAS_OPENMP
    out_info->has_openmp = 1;
#endif
#if defined(FULLMAG_POSTPROCESS_HAS_MKL_DFTI) && FULLMAG_POSTPROCESS_HAS_MKL_DFTI
    out_info->has_mkl_dfti = 1;
#endif
#if defined(FULLMAG_POSTPROCESS_HAS_CUDA) && FULLMAG_POSTPROCESS_HAS_CUDA
    std::string cuda_err;
    if (cuda_query_device(*out_info, cuda_err)) {
        out_info->has_cuda = 1;
        out_info->has_cufft = 1;
        out_info->has_cublas = 1;
#if defined(FULLMAG_POSTPROCESS_CUDSS_ENABLED) && FULLMAG_POSTPROCESS_CUDSS_ENABLED
        out_info->has_cudss = 1;
#endif
    } else {
        copy_cstr(out_info->device_name, sizeof(out_info->device_name), "CPU (no active CUDA device)");
    }
#else
    copy_cstr(out_info->device_name, sizeof(out_info->device_name), "CPU (built without CUDA)");
#endif
    return FULLMAG_PP_OK;
}

FULLMAG_PP_API fullmag_pp_status_t fullmag_pp_resolve_effective_dims(
    const fullmag_pp_slice_grid_v1 *grid,
    const fullmag_pp_preprocess_v1 *pre,
    uint32_t dim_mode,
    double axis_angle_deg,
    uint32_t k_zero_pad_factor,
    uint64_t *out_nt_eff,
    uint64_t *out_nz_eff,
    uint64_t *out_ny_eff,
    uint64_t *out_nx_eff,
    uint64_t *out_n_fft,
    uint64_t *out_n_freq,
    uint64_t *out_nk1,
    uint64_t *out_nk2,
    double *out_dt_eff,
    double *out_dx_eff,
    double *out_dy_eff,
    double *out_dz_eff,
    char *err_buf,
    size_t err_buf_len) {
    if (!grid || !pre) {
        set_err(err_buf, err_buf_len, "grid and pre must not be null");
        return FULLMAG_PP_ERR_INVALID_ARG;
    }
    EffectiveGrid eg;
    std::string err;
    if (!resolve_effective_grid(*grid, *pre, eg, err)) {
        set_err(err_buf, err_buf_len, err);
        return FULLMAG_PP_ERR_INVALID_ARG;
    }
    const size_t k_zp = static_cast<size_t>(std::max<uint32_t>(1, k_zero_pad_factor));
    size_t nk1 = 0, nk2 = 1;
    if (dim_mode == 1) {
        const double theta = axis_angle_deg * (kPi / 180.0);
        const bool pure_x = (eg.ny_eff == 1) || (std::abs(std::sin(theta)) < 1.0e-5);
        const bool pure_y = !pure_x && (eg.nx_eff > 1 && eg.ny_eff > 1 && std::abs(std::cos(theta)) < 1.0e-5);
        if (pure_x) nk1 = eg.nx_eff * k_zp;
        else if (pure_y) nk1 = eg.ny_eff * k_zp;
        else nk1 = std::max(eg.nx_eff, eg.ny_eff) * k_zp;
        nk2 = 1;
    } else if (dim_mode == 2) {
        nk1 = eg.nx_eff * k_zp;
        nk2 = eg.ny_eff * k_zp;
    }
    if (out_nt_eff) *out_nt_eff = eg.nt_eff;
    if (out_nz_eff) *out_nz_eff = eg.nz_eff;
    if (out_ny_eff) *out_ny_eff = eg.ny_eff;
    if (out_nx_eff) *out_nx_eff = eg.nx_eff;
    if (out_n_fft) *out_n_fft = eg.n_fft;
    if (out_n_freq) *out_n_freq = eg.n_freq;
    if (out_nk1) *out_nk1 = nk1;
    if (out_nk2) *out_nk2 = nk2;
    if (out_dt_eff) *out_dt_eff = eg.dt_eff;
    if (out_dx_eff) *out_dx_eff = eg.dx_eff;
    if (out_dy_eff) *out_dy_eff = eg.dy_eff;
    if (out_dz_eff) *out_dz_eff = eg.dz_eff;
    return FULLMAG_PP_OK;
}

FULLMAG_PP_API fullmag_pp_status_t fullmag_pp_plan_memory(
    uint64_t required_full_bytes,
    uint64_t required_tile_bytes,
    uint32_t device_policy,
    uint64_t vram_budget_override_bytes,
    fullmag_pp_telemetry_v1 *out_plan,
    char *err_buf,
    size_t err_buf_len) {
    if (!out_plan) {
        set_err(err_buf, err_buf_len, "out_plan must not be null");
        return FULLMAG_PP_ERR_INVALID_ARG;
    }
    std::memset(out_plan, 0, sizeof(*out_plan));
    out_plan->requested_policy = device_policy;
    out_plan->estimated_vram_bytes = required_full_bytes;

    if (device_policy == FULLMAG_PP_DEVICE_CPU) {
        out_plan->executed_mode = FULLMAG_PP_EXEC_CPU;
        copy_cstr(out_plan->fallback_reason, sizeof(out_plan->fallback_reason), "requested_cpu");
        copy_cstr(out_plan->backend_label, sizeof(out_plan->backend_label),
                  (FULLMAG_POSTPROCESS_HAS_MKL_DFTI ? "cpu_mkl_dfti_openmp" : "cpu_stockham_openmp"));
        return FULLMAG_PP_OK;
    }

    fullmag_pp_device_info_v1 info{};
    fullmag_pp_device_info(&info, nullptr, 0);
    out_plan->free_vram_bytes = info.free_vram_bytes;

    if (!info.has_cuda) {
        if (device_policy == FULLMAG_PP_DEVICE_GPU) {
            set_err(err_buf, err_buf_len, "GPU postprocessing requested but no CUDA device is available");
            return FULLMAG_PP_ERR_CUDA_UNAVAILABLE;
        }
        out_plan->executed_mode = FULLMAG_PP_EXEC_CPU;
        copy_cstr(out_plan->fallback_reason, sizeof(out_plan->fallback_reason), "cuda_unavailable");
        copy_cstr(out_plan->backend_label, sizeof(out_plan->backend_label),
                  (FULLMAG_POSTPROCESS_HAS_MKL_DFTI ? "cpu_mkl_dfti_openmp" : "cpu_stockham_openmp"));
        return FULLMAG_PP_OK;
    }

    const uint64_t reserve = std::max(kMinVramReserveBytes, info.total_vram_bytes / UINT64_C(20));
    const uint64_t natural_usable = (info.free_vram_bytes > reserve) ? (info.free_vram_bytes - reserve) : 0;
    const uint64_t usable = (vram_budget_override_bytes > 0)
        ? std::min(natural_usable, vram_budget_override_bytes)
        : natural_usable;
    out_plan->usable_vram_bytes = usable;

    if (required_full_bytes <= usable) {
        out_plan->executed_mode = FULLMAG_PP_EXEC_GPU_FULL;
        out_plan->tile_count = 1;
        copy_cstr(out_plan->backend_label, sizeof(out_plan->backend_label), "cuda_cufft_full");
        return FULLMAG_PP_OK;
    }
    if (required_tile_bytes > 0 && required_tile_bytes <= usable) {
        out_plan->executed_mode = FULLMAG_PP_EXEC_GPU_TILED;
        copy_cstr(out_plan->fallback_reason, sizeof(out_plan->fallback_reason), "gpu_tiled_streaming");
        copy_cstr(out_plan->backend_label, sizeof(out_plan->backend_label), "cuda_cufft_tiled");
        return FULLMAG_PP_OK;
    }
    if (device_policy == FULLMAG_PP_DEVICE_GPU) {
        set_err(err_buf, err_buf_len,
                "GPU VRAM budget exceeded: required=" + std::to_string(required_full_bytes) +
                    "B, tile_min=" + std::to_string(required_tile_bytes) +
                    "B, usable=" + std::to_string(usable) + "B");
        return FULLMAG_PP_ERR_VRAM_EXCEEDED;
    }
    out_plan->executed_mode = FULLMAG_PP_EXEC_CPU;
    copy_cstr(out_plan->fallback_reason, sizeof(out_plan->fallback_reason), "vram_budget_exceeded");
    copy_cstr(out_plan->backend_label, sizeof(out_plan->backend_label),
              (FULLMAG_POSTPROCESS_HAS_MKL_DFTI ? "cpu_mkl_dfti_openmp" : "cpu_stockham_openmp"));
    return FULLMAG_PP_OK;
}

FULLMAG_PP_API fullmag_pp_status_t fullmag_pp_temporal_fft(
    const fullmag_pp_temporal_fft_req_v1 *req,
    fullmag_pp_temporal_fft_out_v1 *out,
    char *err_buf,
    size_t err_buf_len) {
    const auto t0 = std::chrono::steady_clock::now();
    if (!req || !out || !req->data) {
        set_err(err_buf, err_buf_len, "req, out, and req->data must not be null");
        return FULLMAG_PP_ERR_INVALID_ARG;
    }
    EffectiveGrid eg;
    std::string err;
    if (!resolve_effective_grid(req->grid, req->pre, eg, err)) {
        set_err(err_buf, err_buf_len, err);
        return FULLMAG_PP_ERR_INVALID_ARG;
    }
    if (req->active_mask && count_effective_active_cells(req->grid, eg, req->active_mask) == 0) {
        set_err(err_buf, err_buf_len, "active_mask contains zero active cells after resampling");
        return FULLMAG_PP_ERR_INVALID_ARG;
    }
    bool is_transverse = false;
    const auto channels = resolve_component_channels(req->pre.component_mask, req->grid.nc, is_transverse);
    double e1[3] = {0.0, 0.0, 0.0}, e2[3] = {0.0, 0.0, 0.0};
    if (is_transverse) {
        resolve_transverse_basis(req->grid, req->pre, req->data, req->reference_m0, req->active_mask, e1, e2);
    }
    const auto window = build_window(req->pre.window_kind, eg.nt_eff, req->pre.window_param);

    out->nt_eff = eg.nt_eff;
    out->nz_eff = eg.nz_eff;
    out->ny_eff = eg.ny_eff;
    out->nx_eff = eg.nx_eff;
    out->n_fft = eg.n_fft;
    out->n_freq = eg.n_freq;
    out->n_out_components = channels.size();
    out->dt_eff_s = eg.dt_eff;
    out->dx_eff_m = eg.dx_eff;
    out->dy_eff_m = eg.dy_eff;
    out->dz_eff_m = eg.dz_eff;

    // Estimate GPU VRAM for full resident vs minimum spatial tile (256 cells on 2 streams)
    const uint64_t n_cells_eff = static_cast<uint64_t>(eg.nz_eff) * eg.ny_eff * eg.nx_eff;
    const uint64_t n_ch = static_cast<uint64_t>(channels.size());
    // Per cell: input trace (nt * 8B) + padded complex FFT (n_fft * 16B) + cuFFT work area (~2x)
    const uint64_t bytes_per_cell =
        n_ch * (static_cast<uint64_t>(eg.nt_eff) * sizeof(double) +
                static_cast<uint64_t>(eg.n_fft) * 3u * sizeof(double) * 2u);
    const uint64_t full_bytes =
        n_cells_eff * bytes_per_cell + static_cast<uint64_t>(eg.n_freq) * 8u * sizeof(double);
    const uint64_t min_tile_cells = std::min<uint64_t>(n_cells_eff, 256u);
    // For Method 1 without mode extraction, only 1D trace lives on GPU; tiling applies to Method 2 / modes.
    const uint64_t raw_tile_bytes =
        min_tile_cells * bytes_per_cell + static_cast<uint64_t>(eg.n_freq) * 8u * sizeof(double);
    const uint64_t tile_bytes =
        (req->fft_method == FULLMAG_PP_FFT_INCOHERENT_POWER || req->n_focus > 0)
            ? std::min(full_bytes, raw_tile_bytes)
            : full_bytes;

    fullmag_pp_status_t pst = fullmag_pp_plan_memory(
        full_bytes, tile_bytes, req->device_policy, req->vram_budget_override_bytes,
        &out->telemetry, err_buf, err_buf_len);
    if (pst != FULLMAG_PP_OK) return pst;

#if defined(FULLMAG_POSTPROCESS_HAS_CUDA) && FULLMAG_POSTPROCESS_HAS_CUDA
    if (out->telemetry.executed_mode == FULLMAG_PP_EXEC_GPU_FULL ||
        out->telemetry.executed_mode == FULLMAG_PP_EXEC_GPU_TILED) {
        std::string gpu_err;
        fullmag_pp_status_t gst = cuda_run_temporal_fft(
            *req, eg, channels, is_transverse, e1, e2, window,
            out->telemetry.usable_vram_bytes, out->telemetry.executed_mode, *out, gpu_err);
        if (gst == FULLMAG_PP_OK) {
            out->telemetry.elapsed_ms = elapsed_ms_since(t0);
            return FULLMAG_PP_OK;
        }
        if (req->device_policy == FULLMAG_PP_DEVICE_GPU) {
            set_err(err_buf, err_buf_len, gpu_err);
            return gst;
        }
        // Explicit fallback on AUTO if CUDA runtime failed unexpectedly
        out->telemetry.executed_mode = FULLMAG_PP_EXEC_CPU;
        copy_cstr(out->telemetry.fallback_reason, sizeof(out->telemetry.fallback_reason),
                  ("cuda_runtime_fallback:" + gpu_err).c_str());
        copy_cstr(out->telemetry.backend_label, sizeof(out->telemetry.backend_label),
                  (FULLMAG_POSTPROCESS_HAS_MKL_DFTI ? "cpu_mkl_dfti_openmp" : "cpu_stockham_openmp"));
    }
#endif

    cpu_run_temporal_fft(*req, eg, channels, is_transverse, e1, e2, window, *out);
    out->telemetry.elapsed_ms = elapsed_ms_since(t0);
    return FULLMAG_PP_OK;
}

FULLMAG_PP_API fullmag_pp_status_t fullmag_pp_dispersion(
    const fullmag_pp_dispersion_req_v1 *req,
    fullmag_pp_dispersion_out_v1 *out,
    char *err_buf,
    size_t err_buf_len) {
    const auto t0 = std::chrono::steady_clock::now();
    if (!req || !out || !req->data) {
        set_err(err_buf, err_buf_len, "req, out, and req->data must not be null");
        return FULLMAG_PP_ERR_INVALID_ARG;
    }
    if (req->dim_mode != 1 && req->dim_mode != 2) {
        set_err(err_buf, err_buf_len, "dim_mode must be 1 (1D S(k,f)) or 2 (2D S(kx,ky,f))");
        return FULLMAG_PP_ERR_INVALID_ARG;
    }
    EffectiveGrid eg;
    std::string err;
    if (!resolve_effective_grid(req->grid, req->pre, eg, err)) {
        set_err(err_buf, err_buf_len, err);
        return FULLMAG_PP_ERR_INVALID_ARG;
    }
    if (req->active_mask && count_effective_active_cells(req->grid, eg, req->active_mask) == 0) {
        set_err(err_buf, err_buf_len, "active_mask contains zero active cells after resampling");
        return FULLMAG_PP_ERR_INVALID_ARG;
    }
    bool is_transverse = false;
    const auto channels = resolve_component_channels(req->pre.component_mask, req->grid.nc, is_transverse);
    double e1[3] = {0.0, 0.0, 0.0}, e2[3] = {0.0, 0.0, 0.0};
    if (is_transverse) {
        resolve_transverse_basis(req->grid, req->pre, req->data, req->reference_m0, req->active_mask, e1, e2);
    }
    const auto t_window = build_window(req->pre.window_kind, eg.nt_eff, req->pre.window_param);

    out->nt_eff = eg.nt_eff;
    out->nz_eff = eg.nz_eff;
    out->ny_eff = eg.ny_eff;
    out->nx_eff = eg.nx_eff;
    out->n_fft = eg.n_fft;
    out->n_freq = eg.n_freq;
    out->dt_eff_s = eg.dt_eff;
    out->dx_eff_m = eg.dx_eff;
    out->dy_eff_m = eg.dy_eff;
    out->dz_eff_m = eg.dz_eff;

    const uint64_t k_zp = std::max<uint32_t>(1, req->k_zero_pad_factor);
    const uint64_t nkx = static_cast<uint64_t>(eg.nx_eff) * k_zp;
    const uint64_t nky = static_cast<uint64_t>(eg.ny_eff) * k_zp;
    const uint64_t space_time_elems =
        (req->dim_mode == 2)
            ? (nkx * nky * static_cast<uint64_t>(eg.n_fft))
            : (std::max(nkx, nky) * static_cast<uint64_t>(eg.n_fft));
    // Spatial planes + temporal FFT complex buffers + workspace (~3x complex double)
    const uint64_t full_bytes =
        space_time_elems * 3u * sizeof(double) * 2u +
        static_cast<uint64_t>(eg.nz_eff) * eg.ny_eff * eg.nx_eff * eg.nt_eff * sizeof(double);

    fullmag_pp_status_t pst = fullmag_pp_plan_memory(
        full_bytes, 0, req->device_policy, req->vram_budget_override_bytes,
        &out->telemetry, err_buf, err_buf_len);
    if (pst != FULLMAG_PP_OK) return pst;

#if defined(FULLMAG_POSTPROCESS_HAS_CUDA) && FULLMAG_POSTPROCESS_HAS_CUDA
    if (out->telemetry.executed_mode == FULLMAG_PP_EXEC_GPU_FULL) {
        std::string gpu_err;
        fullmag_pp_status_t gst = cuda_run_dispersion(
            *req, eg, channels, is_transverse, e1, e2, t_window,
            out->telemetry.usable_vram_bytes, *out, gpu_err);
        if (gst == FULLMAG_PP_OK) {
            out->telemetry.elapsed_ms = elapsed_ms_since(t0);
            return FULLMAG_PP_OK;
        }
        if (req->device_policy == FULLMAG_PP_DEVICE_GPU) {
            set_err(err_buf, err_buf_len, gpu_err);
            return gst;
        }
        out->telemetry.executed_mode = FULLMAG_PP_EXEC_CPU;
        copy_cstr(out->telemetry.fallback_reason, sizeof(out->telemetry.fallback_reason),
                  ("cuda_runtime_fallback:" + gpu_err).c_str());
        copy_cstr(out->telemetry.backend_label, sizeof(out->telemetry.backend_label),
                  (FULLMAG_POSTPROCESS_HAS_MKL_DFTI ? "cpu_mkl_dfti_openmp" : "cpu_stockham_openmp"));
    }
#endif

    cpu_run_dispersion(*req, eg, channels, is_transverse, e1, e2, t_window, *out);
    out->telemetry.elapsed_ms = elapsed_ms_since(t0);
    return FULLMAG_PP_OK;
}

FULLMAG_PP_API fullmag_pp_status_t fullmag_pp_fem_dispersion(
    const fullmag_pp_fem_dispersion_req_v1 *req,
    fullmag_pp_fem_dispersion_out_v1 *out,
    char *err_buf,
    size_t err_buf_len) {
    const auto t0 = std::chrono::steady_clock::now();
    if (!req || !out || !req->positions_m || !req->k_vectors_rad_per_m ||
        !req->spectra_re || !req->spectra_im || !out->power_fk) {
        set_err(err_buf, err_buf_len, "invalid null pointer in fem_dispersion request");
        return FULLMAG_PP_ERR_INVALID_ARG;
    }
    if (req->n_nodes == 0 || req->n_freq == 0 || req->n_k == 0 || req->n_components == 0) {
        set_err(err_buf, err_buf_len, "n_nodes, n_freq, n_k, and n_components must be > 0");
        return FULLMAG_PP_ERR_INVALID_ARG;
    }
    const uint64_t m_bytes = req->n_nodes * req->n_freq * sizeof(double) * 2u;
    const uint64_t pos_bytes = req->n_nodes * 4u * sizeof(double);
    const uint64_t full_e_bytes = req->n_k * req->n_nodes * sizeof(double) * 2u;
    const uint64_t out_bytes = req->n_freq * req->n_k * sizeof(double) * 3u;
    const uint64_t full_bytes = m_bytes + pos_bytes + full_e_bytes + out_bytes;
    const uint64_t tile_k = std::min<uint64_t>(req->n_k, 32u);
    const uint64_t tile_bytes =
        m_bytes + pos_bytes + tile_k * req->n_nodes * sizeof(double) * 2u +
        tile_k * req->n_freq * sizeof(double) * 2u + req->n_freq * req->n_k * sizeof(double);

    fullmag_pp_status_t pst = fullmag_pp_plan_memory(
        full_bytes, tile_bytes, req->device_policy, req->vram_budget_override_bytes,
        &out->telemetry, err_buf, err_buf_len);
    if (pst != FULLMAG_PP_OK) return pst;

#if defined(FULLMAG_POSTPROCESS_HAS_CUDA) && FULLMAG_POSTPROCESS_HAS_CUDA
    if (out->telemetry.executed_mode == FULLMAG_PP_EXEC_GPU_FULL ||
        out->telemetry.executed_mode == FULLMAG_PP_EXEC_GPU_TILED) {
        std::string gpu_err;
        fullmag_pp_status_t gst = cuda_run_fem_dispersion(
            *req, out->telemetry.usable_vram_bytes, *out, gpu_err);
        if (gst == FULLMAG_PP_OK) {
            copy_cstr(out->telemetry.backend_label, sizeof(out->telemetry.backend_label), "cuda_cublas_zgemm");
            out->telemetry.elapsed_ms = elapsed_ms_since(t0);
            return FULLMAG_PP_OK;
        }
        if (req->device_policy == FULLMAG_PP_DEVICE_GPU) {
            set_err(err_buf, err_buf_len, gpu_err);
            return gst;
        }
        out->telemetry.executed_mode = FULLMAG_PP_EXEC_CPU;
        copy_cstr(out->telemetry.fallback_reason, sizeof(out->telemetry.fallback_reason),
                  ("cuda_runtime_fallback:" + gpu_err).c_str());
    }
#endif

    copy_cstr(out->telemetry.backend_label, sizeof(out->telemetry.backend_label), "cpu_openmp_fem_gemm");
    cpu_run_fem_dispersion(*req, *out);
    out->telemetry.elapsed_ms = elapsed_ms_since(t0);
    return FULLMAG_PP_OK;
}

FULLMAG_PP_API fullmag_pp_status_t fullmag_pp_als_baseline(
    const fullmag_pp_als_baseline_req_v1 *req,
    fullmag_pp_als_baseline_out_v1 *out,
    char *err_buf,
    size_t err_buf_len) {
    const auto t0 = std::chrono::steady_clock::now();
    if (!req || !out || !req->input || req->rows == 0 || req->cols == 0) {
        set_err(err_buf, err_buf_len, "invalid als_baseline arguments");
        return FULLMAG_PP_ERR_INVALID_ARG;
    }
    if (!std::isfinite(req->lambda) || req->lambda <= 0.0 ||
        !std::isfinite(req->p_asymmetry) || req->p_asymmetry <= 0.0 || req->p_asymmetry >= 1.0) {
        set_err(err_buf, err_buf_len, "lambda must be > 0 and p_asymmetry in (0, 1)");
        return FULLMAG_PP_ERR_INVALID_ARG;
    }

    const size_t rows = static_cast<size_t>(req->rows);
    const size_t cols = static_cast<size_t>(req->cols);
    const size_t n = rows * cols;
    std::vector<double> z;

    std::memset(&out->telemetry, 0, sizeof(out->telemetry));
    out->telemetry.requested_policy = req->device_policy;

    if (rows == 1) {
        // 1D banded Cholesky is O(N) and microseconds on CPU.
        out->telemetry.executed_mode = FULLMAG_PP_EXEC_CPU;
        copy_cstr(out->telemetry.backend_label, sizeof(out->telemetry.backend_label), "cpu_banded_cholesky_1d");
        cpu_als_1d(req->input, cols, req->lambda, req->p_asymmetry, req->n_iterations, z);
    } else {
        const uint64_t est_bytes = static_cast<uint64_t>(n) * 64u * sizeof(double);
        fullmag_pp_status_t pst = fullmag_pp_plan_memory(
            est_bytes, 0, req->device_policy, req->vram_budget_override_bytes,
            &out->telemetry, err_buf, err_buf_len);
        if (pst != FULLMAG_PP_OK) return pst;

        bool solved_gpu = false;
#if defined(FULLMAG_POSTPROCESS_HAS_CUDA) && FULLMAG_POSTPROCESS_HAS_CUDA
        if (out->telemetry.executed_mode == FULLMAG_PP_EXEC_GPU_FULL) {
            bool used_cudss = false;
            std::string gpu_err;
            fullmag_pp_status_t gst = cuda_run_als_baseline_2d(
                *req, out->telemetry.usable_vram_bytes, z, used_cudss, gpu_err);
            if (gst == FULLMAG_PP_OK) {
                solved_gpu = true;
                copy_cstr(out->telemetry.backend_label, sizeof(out->telemetry.backend_label),
                          used_cudss ? "cuda_cudss_spd_2d" : "cuda_jacobi_pcg_2d");
            } else if (req->device_policy == FULLMAG_PP_DEVICE_GPU) {
                set_err(err_buf, err_buf_len, gpu_err);
                return gst;
            } else {
                out->telemetry.executed_mode = FULLMAG_PP_EXEC_CPU;
                copy_cstr(out->telemetry.fallback_reason, sizeof(out->telemetry.fallback_reason),
                          ("cuda_runtime_fallback:" + gpu_err).c_str());
            }
        }
#endif
        if (!solved_gpu) {
            copy_cstr(out->telemetry.backend_label, sizeof(out->telemetry.backend_label), "cpu_openmp_jacobi_pcg_2d");
            cpu_als_2d(req->input, rows, cols, req->lambda, req->p_asymmetry, req->n_iterations, z);
        }
    }

    for (size_t i = 0; i < n; ++i) {
        if (out->baseline) out->baseline[i] = z[i];
        if (out->corrected) out->corrected[i] = req->input[i] - z[i];
    }
    out->telemetry.elapsed_ms = elapsed_ms_since(t0);
    return FULLMAG_PP_OK;
}

} // extern "C"
