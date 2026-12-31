#include "fullmag_postprocess.h"

#include <algorithm>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <iostream>
#include <string>
#include <vector>

namespace {

constexpr double kPi = 3.141592653589793238462643383279502884;

void require(bool cond, const std::string &msg) {
    if (!cond) {
        std::cerr << "FAIL: " << msg << "\n";
        std::exit(1);
    }
}

double max_abs_diff(const std::vector<double> &a, const std::vector<double> &b) {
    require(a.size() == b.size(), "size mismatch in max_abs_diff");
    double m = 0.0;
    for (size_t i = 0; i < a.size(); ++i) {
        m = std::max(m, std::abs(a[i] - b[i]));
    }
    return m;
}

fullmag_pp_preprocess_v1 default_pre() {
    fullmag_pp_preprocess_v1 pre{};
    pre.component_mask = FULLMAG_PP_COMP_MZ;
    pre.baseline_mode = FULLMAG_PP_BASELINE_INITIAL_AND_MEAN;
    pre.detrend_mode = FULLMAG_PP_DETREND_NONE;
    pre.window_kind = FULLMAG_PP_WINDOW_HANN;
    pre.window_param = 6.0;
    pre.remove_dc_bin = 1;
    pre.zero_pad_factor = 1;
    return pre;
}

void test_device_info() {
    fullmag_pp_device_info_v1 info{};
    char err[256] = {};
    require(fullmag_pp_device_info(&info, err, sizeof(err)) == FULLMAG_PP_OK,
            std::string("device_info failed: ") + err);
    require(info.cpu_threads >= 1, "cpu_threads >= 1");
    std::cout << "[INFO] device=" << info.device_name
              << " has_cuda=" << info.has_cuda
              << " free_vram_mib=" << (info.free_vram_bytes / (1024 * 1024))
              << " cpu_threads=" << info.cpu_threads
              << " has_mkl_dfti=" << info.has_mkl_dfti
              << " has_cudss=" << info.has_cudss << "\n";
}

void test_method1_vs_method2_and_gpu_parity() {
    // Antisymmetric standing mode: m_z(t, x) = +cos(2*pi*f0*t) on left half, -cos(2*pi*f0*t) on right half!
    // Method 1 (coherent spatial mean) MUST cancel to ~0; Method 2 (incoherent power) MUST peak sharply at f0!
    const size_t nt = 128, nz = 2, ny = 8, nx = 8, nc = 3;
    const double dt = 10.0e-12; // f_Nyq = 50 GHz
    const double f0 = 10.15625e9; // exact bin 13 (13 / (128 * 10ps) = 10.15625 GHz)
    std::vector<double> data(nt * nz * ny * nx * nc, 0.0);
    std::vector<double> ref_m0(nz * ny * nx * nc, 0.0);

    for (size_t iz = 0; iz < nz; ++iz) {
        for (size_t iy = 0; iy < ny; ++iy) {
            for (size_t ix = 0; ix < nx; ++ix) {
                const size_t cell = (iz * ny + iy) * nx + ix;
                ref_m0[cell * nc + 2] = 0.85; // static relaxation background
            }
        }
    }
    for (size_t t = 0; t < nt; ++t) {
        const double osc = std::cos(2.0 * kPi * f0 * (static_cast<double>(t) * dt));
        for (size_t iz = 0; iz < nz; ++iz) {
            for (size_t iy = 0; iy < ny; ++iy) {
                for (size_t ix = 0; ix < nx; ++ix) {
                    const size_t cell = (iz * ny + iy) * nx + ix;
                    const double sign = (ix < nx / 2) ? 1.0 : -1.0;
                    const size_t base = (t * nz * ny * nx + cell) * nc;
                    data[base + 0] = 0.2 * osc;          // symmetric mx
                    data[base + 1] = 0.1 * sign * osc;   // antisymmetric my
                    data[base + 2] = 0.85 + 0.3 * sign * osc; // static + antisymmetric mz
                }
            }
        }
    }

    fullmag_pp_temporal_fft_req_v1 req{};
    req.grid.nt = nt;
    req.grid.nz = nz;
    req.grid.ny = ny;
    req.grid.nx = nx;
    req.grid.nc = nc;
    req.grid.dt_s = dt;
    req.grid.dx_m = 5.0e-9;
    req.grid.dy_m = 5.0e-9;
    req.grid.dz_m = 5.0e-9;
    req.grid.stride_t = 1;
    req.grid.stride_z = 1;
    req.grid.stride_y = 1;
    req.grid.stride_x = 1;
    req.pre = default_pre();
    req.pre.baseline_mode = FULLMAG_PP_BASELINE_REFERENCE_M0;
    req.pre.detrend_mode = FULLMAG_PP_DETREND_MEAN;
    req.pre.component_mask = FULLMAG_PP_COMP_MZ;
    req.pre.remove_dc_bin = 1;
    req.data = data.data();
    req.reference_m0 = ref_m0.data();

    const size_t n_freq = nt / 2 + 1;
    double focus_freqs[1] = {f0};
    req.focus_freqs_hz = focus_freqs;
    req.n_focus = 1;

    auto run_once = [&](uint32_t method, uint32_t policy, uint64_t vram_override,
                        std::vector<double> &psd, std::vector<double> &amp,
                        std::vector<double> &mre, std::vector<double> &mim,
                        fullmag_pp_telemetry_v1 &tel) -> fullmag_pp_status_t {
        req.fft_method = method;
        req.device_policy = policy;
        req.vram_budget_override_bytes = vram_override;
        psd.assign(n_freq, 0.0);
        amp.assign(n_freq, 0.0);
        mre.assign(nz * ny * nx, 0.0);
        mim.assign(nz * ny * nx, 0.0);
        std::vector<double> freqs(n_freq, 0.0), pwr(n_freq, 0.0), cr(n_freq, 0.0), ci(n_freq, 0.0);
        fullmag_pp_temporal_fft_out_v1 out{};
        out.frequencies_hz = freqs.data();
        out.psd = psd.data();
        out.power_spectrum = pwr.data();
        out.amplitude_spectrum = amp.data();
        out.chi_real = cr.data();
        out.chi_imag = ci.data();
        out.modes_re = mre.data();
        out.modes_im = mim.data();
        char err[256] = {};
        fullmag_pp_status_t st = fullmag_pp_temporal_fft(&req, &out, err, sizeof(err));
        tel = out.telemetry;
        return st;
    };

    std::vector<double> m1_psd, m1_amp, m1_re, m1_im;
    std::vector<double> m2_cpu_psd, m2_cpu_amp, m2_cpu_re, m2_cpu_im;
    fullmag_pp_telemetry_v1 tel_m1{}, tel_cpu{};

    require(run_once(FULLMAG_PP_FFT_COHERENT_MEAN, FULLMAG_PP_DEVICE_CPU, 0,
                     m1_psd, m1_amp, m1_re, m1_im, tel_m1) == FULLMAG_PP_OK,
            "Method 1 CPU failed");
    require(run_once(FULLMAG_PP_FFT_INCOHERENT_POWER, FULLMAG_PP_DEVICE_CPU, 0,
                     m2_cpu_psd, m2_cpu_amp, m2_cpu_re, m2_cpu_im, tel_cpu) == FULLMAG_PP_OK,
            "Method 2 CPU failed");

    // Method 1 cancels antisymmetric mode to ~0; Method 2 peaks cleanly at bin 13 with amplitude ~0.3
    require(m1_psd[13] < 1.0e-20, "Method 1 should cancel antisymmetric mode");
    require(m2_cpu_psd[13] > 1.0e-12, "Method 2 should preserve antisymmetric mode power");
    require(std::abs(m2_cpu_amp[13] - 0.3) < 0.02, "Method 2 amplitude should match 0.3");
    require(m2_cpu_psd[0] == 0.0, "remove_dc_bin should zero DC bin");
    // Mode sign flips across x = nx/2!
    require(m2_cpu_re[0] > 0.25 && m2_cpu_re[nx - 1] < -0.25, "3D mode map should recover antisymmetric phase");

    // GPU full, GPU tiled, AUTO fallback, and GPU fail-closed checks
    fullmag_pp_device_info_v1 info{};
    fullmag_pp_device_info(&info, nullptr, 0);
    if (info.has_cuda) {
        std::vector<double> g_psd, g_amp, g_re, g_im;
        fullmag_pp_telemetry_v1 tel_gpu{};
        require(run_once(FULLMAG_PP_FFT_INCOHERENT_POWER, FULLMAG_PP_DEVICE_GPU, 0,
                         g_psd, g_amp, g_re, g_im, tel_gpu) == FULLMAG_PP_OK,
                "Method 2 GPU full failed");
        require(tel_gpu.executed_mode == FULLMAG_PP_EXEC_GPU_FULL, "expected GPU_FULL");
        require(max_abs_diff(m2_cpu_psd, g_psd) < 1.0e-11, "GPU vs CPU PSD parity failed");
        require(max_abs_diff(m2_cpu_re, g_re) < 1.0e-11, "GPU vs CPU mode_re parity failed");
        require(max_abs_diff(m2_cpu_im, g_im) < 1.0e-11, "GPU vs CPU mode_im parity failed");

        // Forced tiny VRAM budget with AUTO -> MUST fall back cleanly to CPU with explicit reason!
        std::vector<double> fb_psd, fb_amp, fb_re, fb_im;
        fullmag_pp_telemetry_v1 tel_fb{};
        require(run_once(FULLMAG_PP_FFT_INCOHERENT_POWER, FULLMAG_PP_DEVICE_AUTO, 64,
                         fb_psd, fb_amp, fb_re, fb_im, tel_fb) == FULLMAG_PP_OK,
                "AUTO VRAM fallback failed");
        require(tel_fb.executed_mode == FULLMAG_PP_EXEC_CPU, "AUTO should fall back to CPU on tiny VRAM");
        require(std::string(tel_fb.fallback_reason) == "vram_budget_exceeded",
                std::string("unexpected fallback reason: ") + tel_fb.fallback_reason);
        require(max_abs_diff(m2_cpu_psd, fb_psd) < 1.0e-12, "AUTO fallback parity failed");

        // Forced tiny VRAM budget with GPU -> MUST fail closed!
        fullmag_pp_telemetry_v1 tel_fail{};
        require(run_once(FULLMAG_PP_FFT_INCOHERENT_POWER, FULLMAG_PP_DEVICE_GPU, 64,
                         fb_psd, fb_amp, fb_re, fb_im, tel_fail) == FULLMAG_PP_ERR_VRAM_EXCEEDED,
                "Forced GPU should fail closed on tiny VRAM");
        std::cout << "[PASS] Method 1/2 + GPU/CPU parity (diff=" << max_abs_diff(m2_cpu_psd, g_psd)
                  << ") + VRAM AUTO fallback & GPU fail-closed\n";
    } else {
        std::cout << "[PASS] Method 1/2 CPU (CUDA unavailable on host)\n";
    }
}

void test_gpu_tiled_streaming_parity() {
    fullmag_pp_device_info_v1 info{};
    fullmag_pp_device_info(&info, nullptr, 0);
    if (!info.has_cuda) return;

    // 32x32x1 = 1024 cells (> min_tile_cells=256) so half-VRAM forces multi-tile GPU streaming!
    const size_t nt = 64, nz = 1, ny = 32, nx = 32, nc = 3;
    const double dt = 10.0e-12;
    const double f0 = 7.0 / (static_cast<double>(nt) * dt);
    std::vector<double> data(nt * nz * ny * nx * nc, 0.0);
    for (size_t t = 0; t < nt; ++t) {
        const double tv = static_cast<double>(t) * dt;
        for (size_t iy = 0; iy < ny; ++iy) {
            for (size_t ix = 0; ix < nx; ++ix) {
                const double sgn = (ix < nx / 2) ? 1.0 : -1.0;
                const size_t idx = ((t * ny + iy) * nx + ix) * nc;
                data[idx + 2] = sgn * std::cos(2.0 * kPi * f0 * tv + 0.1 * static_cast<double>(iy));
            }
        }
    }
    const size_t n_freq = nt / 2 + 1;
    const size_t n_cells = nz * ny * nx;
    double focus[1] = {f0};

    auto exec = [&](uint32_t policy, uint64_t budget,
                    std::vector<double> &psd, std::vector<double> &mre, std::vector<double> &mim,
                    fullmag_pp_telemetry_v1 &tel) {
        fullmag_pp_temporal_fft_req_v1 req{};
        req.grid.nt = nt;
        req.grid.nz = nz;
        req.grid.ny = ny;
        req.grid.nx = nx;
        req.grid.nc = nc;
        req.grid.dt_s = dt;
        req.grid.dx_m = 5.0e-9;
        req.grid.dy_m = 5.0e-9;
        req.grid.dz_m = 5.0e-9;
        req.pre = default_pre();
        req.fft_method = FULLMAG_PP_FFT_INCOHERENT_POWER;
        req.device_policy = policy;
        req.vram_budget_override_bytes = budget;
        req.data = data.data();
        req.focus_freqs_hz = focus;
        req.n_focus = 1;

        psd.assign(n_freq, 0.0);
        mre.assign(n_cells, 0.0);
        mim.assign(n_cells, 0.0);
        fullmag_pp_temporal_fft_out_v1 out{};
        out.psd = psd.data();
        out.modes_re = mre.data();
        out.modes_im = mim.data();
        char err[256] = {};
        fullmag_pp_status_t st = fullmag_pp_temporal_fft(&req, &out, err, sizeof(err));
        tel = out.telemetry;
        require(st == FULLMAG_PP_OK, std::string("tiled streaming run failed: ") + err);
    };

    std::vector<double> cpu_psd, cpu_re, cpu_im;
    std::vector<double> full_psd, full_re, full_im;
    std::vector<double> tile_psd, tile_re, tile_im;
    fullmag_pp_telemetry_v1 t_cpu{}, t_full{}, t_tile{};

    exec(FULLMAG_PP_DEVICE_CPU, 0, cpu_psd, cpu_re, cpu_im, t_cpu);
    exec(FULLMAG_PP_DEVICE_GPU, 0, full_psd, full_re, full_im, t_full);
    require(t_full.executed_mode == FULLMAG_PP_EXEC_GPU_FULL, "expected GPU_FULL baseline");

    // Pick a VRAM budget strictly half of estimated full VRAM -> forces GPU_TILED with tile_count >= 2!
    const uint64_t half_budget = t_full.estimated_vram_bytes / 2;
    exec(FULLMAG_PP_DEVICE_AUTO, half_budget, tile_psd, tile_re, tile_im, t_tile);
    require(t_tile.executed_mode == FULLMAG_PP_EXEC_GPU_TILED && t_tile.tile_count >= 2,
            "expected GPU_TILED with tile_count >= 2 (got mode=" + std::to_string(t_tile.executed_mode) +
                ", tiles=" + std::to_string(t_tile.tile_count) + ")");
    require(max_abs_diff(cpu_psd, tile_psd) < 1.0e-11, "GPU_TILED vs CPU PSD parity failed");
    require(max_abs_diff(cpu_re, tile_re) < 1.0e-11, "GPU_TILED vs CPU mode_re parity failed");
    require(max_abs_diff(cpu_im, tile_im) < 1.0e-11, "GPU_TILED vs CPU mode_im parity failed");
    std::cout << "[PASS] GPU Tiled Streaming (1024 cells, tiles=" << t_tile.tile_count
              << ", diff=" << max_abs_diff(cpu_psd, tile_psd) << ", backend=" << t_tile.backend_label << ")\n";
}

void test_striding_and_block_mean_downsampling() {
    // 64x64x1 grid downsampled to 16x16x1 (4x4 block-mean) AND temporal stride 2!
    const size_t nt = 128, nz = 1, ny = 32, nx = 32, nc = 3;
    const double dt = 5.0e-12;
    const double f0 = 12.5e9; // exact bin 8 after stride_t=2 (nt_eff=64, dt_eff=10ps, df=1.5625 GHz -> 8*df = 12.5 GHz)
    std::vector<double> data(nt * nz * ny * nx * nc, 0.0);
    for (size_t t = 0; t < nt; ++t) {
        const double v = std::sin(2.0 * kPi * f0 * static_cast<double>(t) * dt);
        for (size_t iy = 0; iy < ny; ++iy) {
            for (size_t ix = 0; ix < nx; ++ix) {
                const size_t idx = ((t * ny + iy) * nx + ix) * nc;
                // Add high-frequency spatial checkerboard noise that block-mean cancels cleanly!
                const double checker = ((ix + iy) % 2 == 0) ? 0.2 : -0.2;
                data[idx + 2] = v + checker;
            }
        }
    }
    fullmag_pp_temporal_fft_req_v1 req{};
    req.grid.nt = nt;
    req.grid.nz = nz;
    req.grid.ny = ny;
    req.grid.nx = nx;
    req.grid.nc = nc;
    req.grid.dt_s = dt;
    req.grid.dx_m = 5.0e-9;
    req.grid.dy_m = 5.0e-9;
    req.grid.dz_m = 5.0e-9;
    req.grid.stride_t = 2;
    req.grid.downsample_x = 8;
    req.grid.downsample_y = 8;
    req.pre = default_pre();
    req.pre.window_kind = FULLMAG_PP_WINDOW_RECT;
    req.pre.baseline_mode = FULLMAG_PP_BASELINE_MEAN;
    req.fft_method = FULLMAG_PP_FFT_INCOHERENT_POWER;
    req.device_policy = FULLMAG_PP_DEVICE_AUTO;
    req.data = data.data();

    uint64_t nt_e = 0, nz_e = 0, ny_e = 0, nx_e = 0, n_fft = 0, n_freq = 0;
    double dt_e = 0.0, dx_e = 0.0, dy_e = 0.0, dz_e = 0.0;
    require(fullmag_pp_resolve_effective_dims(&req.grid, &req.pre, 0, 0.0, 1,
                                              &nt_e, &nz_e, &ny_e, &nx_e, &n_fft, &n_freq,
                                              nullptr, nullptr, &dt_e, &dx_e, &dy_e, &dz_e,
                                              nullptr, 0) == FULLMAG_PP_OK,
            "resolve_effective_dims failed");
    require(nt_e == 64 && nx_e == 8 && ny_e == 8, "effective dims mismatch");
    require(std::abs(dt_e - 10.0e-12) < 1e-18 && std::abs(dx_e - 20.0e-9) < 1e-18, "effective spacing mismatch");

    std::vector<double> freqs(n_freq), psd(n_freq), amp(n_freq);
    fullmag_pp_temporal_fft_out_v1 out{};
    out.frequencies_hz = freqs.data();
    out.psd = psd.data();
    out.amplitude_spectrum = amp.data();
    char err[256] = {};
    require(fullmag_pp_temporal_fft(&req, &out, err, sizeof(err)) == FULLMAG_PP_OK,
            std::string("downsample fft failed: ") + err);
    size_t pk = 1;
    for (size_t k = 1; k < n_freq; ++k) if (psd[k] > psd[pk]) pk = k;
    require(pk == 8, "strided+downsampled peak bin must be 8 (12.5 GHz)");
    require(std::abs(amp[8] - 1.0) < 1e-6, "block-mean downsampled amplitude must be 1.0");
    std::cout << "[PASS] Striding (::2) + block-mean downsampling (32x32 -> 8x8) backend=" << out.telemetry.backend_label << "\n";
}

void test_dispersion_y_only_grid() {
    const size_t nt = 64, ny = 32, nc = 3, nf = nt / 2 + 1;
    const double dt = 2.0e-12, dy = 5.0e-9;
    const double f0 = 5.0 / (nt * dt), k0 = 2.0 * kPi * 4.0 / (ny * dy);
    std::vector<double> data(nt * ny * nc, 0.0);
    for (size_t t = 0; t < nt; ++t) {
        for (size_t y = 0; y < ny; ++y) {
            data[(t * ny + y) * nc + 2] = std::cos(k0 * dy * y - 2.0 * kPi * f0 * dt * t);
        }
    }
    fullmag_pp_dispersion_req_v1 req{};
    req.grid.nt = nt;
    req.grid.nz = 1;
    req.grid.ny = ny;
    req.grid.nx = 1;
    req.grid.nc = nc;
    req.grid.dt_s = dt;
    req.grid.dx_m = 2.0e-9;
    req.grid.dy_m = dy;
    req.grid.dz_m = 3.0e-9;
    req.pre = default_pre();
    req.dim_mode = 1;
    req.axis_angle_deg = 90.0;
    req.space_window_kind = FULLMAG_PP_WINDOW_HANN;
    req.k_zero_pad_factor = 1;
    req.orth_avg_mode = FULLMAG_PP_ORTH_INCOHERENT_POWER;
    req.data = data.data();
    fullmag_pp_device_info_v1 info{};
    fullmag_pp_device_info(&info, nullptr, 0);
    std::vector<double> reference;
    for (auto device : {FULLMAG_PP_DEVICE_CPU, FULLMAG_PP_DEVICE_GPU}) {
        if (device == FULLMAG_PP_DEVICE_GPU && !info.has_cuda) continue;
        req.device_policy = device;
        std::vector<double> freqs(nf), psd(nf), k(ny), heat(nf * ny);
        fullmag_pp_dispersion_out_v1 out{};
        out.frequencies_hz = freqs.data();
        out.psd = psd.data();
        out.k1_axis_rad_per_m = k.data();
        out.heatmap_2d = heat.data();
        char error[256] = {};
        const auto status = fullmag_pp_dispersion(&req, &out, error, sizeof(error));
        require(status == FULLMAG_PP_OK, std::string("Y-only dispersion failed: ") + error);
        require(out.nk1 == ny, "Y-only grid must retain all spatial bins");
        const auto peak = std::max_element(heat.begin(), heat.end());
        const size_t index = static_cast<size_t>(peak - heat.begin());
        require(*peak > 0.0 && std::abs(freqs[index / ny] - f0) < 1.0, "Incorrect +f bin");
        require(std::abs(k[index % ny] - k0) < 1.0, "Incorrect signed +ky bin");
        if (device == FULLMAG_PP_DEVICE_CPU) reference = heat;
        else require(max_abs_diff(reference, heat) < 1.0e-8 * *peak, "Y-only CUDA parity failed");
    }
}

void test_dispersion_1d_2d_and_folding() {
    // Right-propagating spin wave cos(k0*x - 2*pi*f0*t) -> MUST peak at (+k0, +f0)!
    const size_t nt = 64, nz = 1, ny = 8, nx = 32, nc = 3;
    const double dt = 10.0e-12;
    const double dx = 10.0e-9;
    const double f0 = 8.0 / (static_cast<double>(nt) * dt);       // bin 8
    const double k0 = 2.0 * kPi * 5.0 / (static_cast<double>(nx) * dx); // +5 bins from k=0
    std::vector<double> data(nt * nz * ny * nx * nc, 0.0);
    for (size_t t = 0; t < nt; ++t) {
        const double tv = static_cast<double>(t) * dt;
        for (size_t iy = 0; iy < ny; ++iy) {
            for (size_t ix = 0; ix < nx; ++ix) {
                const double xv = static_cast<double>(ix) * dx;
                const size_t idx = ((t * ny + iy) * nx + ix) * nc;
                data[idx + 2] = std::cos(k0 * xv - 2.0 * kPi * f0 * tv);
            }
        }
    }

    fullmag_pp_dispersion_req_v1 req{};
    req.grid.nt = nt;
    req.grid.nz = nz;
    req.grid.ny = ny;
    req.grid.nx = nx;
    req.grid.nc = nc;
    req.grid.dt_s = dt;
    req.grid.dx_m = dx;
    req.grid.dy_m = dx;
    req.grid.dz_m = dx;
    req.pre = default_pre();
    req.pre.window_kind = FULLMAG_PP_WINDOW_HANN;
    req.dim_mode = 1;
    req.axis_angle_deg = 0.0;
    req.space_window_kind = FULLMAG_PP_WINDOW_HANN;
    req.k_zero_pad_factor = 1;
    req.orth_avg_mode = FULLMAG_PP_ORTH_INCOHERENT_POWER;
    req.fold_period_m = 4.0 * dx; // Brillouin zone folding test
    req.fold_agg = FULLMAG_PP_FOLD_SUM;
    req.data = data.data();

    const size_t n_freq = nt / 2 + 1;
    std::vector<double> freqs_cpu(n_freq), psd_cpu(n_freq), k_cpu(nx), heat_cpu(n_freq * nx);
    std::vector<double> fk_cpu(nx), fh_cpu(n_freq * nx);
    fullmag_pp_dispersion_out_v1 out_cpu{};
    out_cpu.frequencies_hz = freqs_cpu.data();
    out_cpu.psd = psd_cpu.data();
    out_cpu.k1_axis_rad_per_m = k_cpu.data();
    out_cpu.heatmap_2d = heat_cpu.data();
    out_cpu.folded_k_axis = fk_cpu.data();
    out_cpu.folded_heatmap = fh_cpu.data();

    req.device_policy = FULLMAG_PP_DEVICE_CPU;
    char err[256] = {};
    require(fullmag_pp_dispersion(&req, &out_cpu, err, sizeof(err)) == FULLMAG_PP_OK,
            std::string("1D dispersion CPU failed: ") + err);
    require(out_cpu.folded_nk >= 2, "BZ folding should produce folded_nk >= 2");

    // Verify peak is strictly at (+k0, +f0), NOT (-k0, +f0)
    size_t best_f = 0, best_k = 0;
    double best_v = -1.0;
    for (size_t f = 0; f < n_freq; ++f) {
        for (size_t ik = 0; ik < nx; ++ik) {
            if (heat_cpu[f * nx + ik] > best_v) {
                best_v = heat_cpu[f * nx + ik];
                best_f = f;
                best_k = ik;
            }
        }
    }
    require(best_f == 8, "1D dispersion peak frequency bin must be 8");
    require(std::abs(k_cpu[best_k] - k0) < 1.0, "1D dispersion peak must be at +k0");

    fullmag_pp_device_info_v1 info{};
    fullmag_pp_device_info(&info, nullptr, 0);
    if (info.has_cuda) {
        std::vector<double> freqs_g(n_freq), psd_g(n_freq), k_g(nx), heat_g(n_freq * nx);
        fullmag_pp_dispersion_out_v1 out_g{};
        out_g.frequencies_hz = freqs_g.data();
        out_g.psd = psd_g.data();
        out_g.k1_axis_rad_per_m = k_g.data();
        out_g.heatmap_2d = heat_g.data();
        req.device_policy = FULLMAG_PP_DEVICE_GPU;
        require(fullmag_pp_dispersion(&req, &out_g, err, sizeof(err)) == FULLMAG_PP_OK,
                std::string("1D dispersion GPU failed: ") + err);
        require(max_abs_diff(heat_cpu, heat_g) < 1.0e-11, "1D dispersion GPU/CPU parity failed");

        // Also verify 2D k-space S(kx, ky, f) GPU/CPU parity
        req.dim_mode = 2;
        req.fold_period_m = 0.0;
        std::vector<double> k2_c(ny), ridge_c(nx * ny), ifc_c(nx * ny), cube_c(nx * ny * n_freq);
        std::vector<double> k2_g(ny), ridge_g(nx * ny), ifc_g(nx * ny), cube_g(nx * ny * n_freq);
        fullmag_pp_dispersion_out_v1 d2c{}, d2g{};
        d2c.frequencies_hz = freqs_cpu.data();
        d2c.psd = psd_cpu.data();
        d2c.k1_axis_rad_per_m = k_cpu.data();
        d2c.k2_axis_rad_per_m = k2_c.data();
        d2c.heatmap_2d = ifc_c.data();
        d2c.ridge_freq_hz = ridge_c.data();
        d2c.cube_s_kf = cube_c.data();
        req.device_policy = FULLMAG_PP_DEVICE_CPU;
        require(fullmag_pp_dispersion(&req, &d2c, err, sizeof(err)) == FULLMAG_PP_OK, "2D dispersion CPU failed");

        d2g.frequencies_hz = freqs_g.data();
        d2g.psd = psd_g.data();
        d2g.k1_axis_rad_per_m = k_g.data();
        d2g.k2_axis_rad_per_m = k2_g.data();
        d2g.heatmap_2d = ifc_g.data();
        d2g.ridge_freq_hz = ridge_g.data();
        d2g.cube_s_kf = cube_g.data();
        req.device_policy = FULLMAG_PP_DEVICE_GPU;
        require(fullmag_pp_dispersion(&req, &d2g, err, sizeof(err)) == FULLMAG_PP_OK, "2D dispersion GPU failed");
        double cube_max = 0.0;
        for (double v : cube_c) cube_max = std::max(cube_max, std::abs(v));
        const double cube_diff = max_abs_diff(cube_c, cube_g);
        const double cube_rel = cube_diff / std::max(cube_max, 1.0e-300);
        const double ridge_diff = max_abs_diff(ridge_c, ridge_g);
        require(cube_rel < 1.0e-11,
                "2D dispersion GPU/CPU cube parity failed: rel=" + std::to_string(cube_rel) +
                    " abs=" + std::to_string(cube_diff) + " max=" + std::to_string(cube_max));
        require(ridge_diff < 1.0, // < 1 Hz on ~12.5 GHz = 1e-10 relative
                "2D dispersion GPU/CPU ridge parity failed: diff_hz=" + std::to_string(ridge_diff));
        std::cout << "[PASS] 1D & 2D Space-Time Dispersion + BZ folding + GPU/CPU parity (cube rel="
                  << cube_rel << ", ridge diff_hz=" << ridge_diff << ")\n";
    } else {
        std::cout << "[PASS] 1D Dispersion + BZ folding CPU\n";
    }
}

void test_fem_dispersion_cublas_parity() {
    const size_t n_nodes = 256, n_freq = 16, n_k = 41;
    const double k_target = 1.2e7;
    std::vector<double> pos(n_nodes * 3, 0.0), weights(n_nodes, 1.0 / static_cast<double>(n_nodes));
    std::vector<double> kvecs(n_k * 3, 0.0), sre(n_nodes * n_freq, 0.0), sim(n_nodes * n_freq, 0.0);
    for (size_t i = 0; i < n_nodes; ++i) {
        const double x = static_cast<double>(i) * 5.0e-9;
        pos[i * 3 + 0] = x;
        // Plane wave exp(+i * k_target * x) at frequency bin 5 -> peak at k = +k_target!
        sre[i * n_freq + 5] = std::cos(k_target * x);
        sim[i * n_freq + 5] = std::sin(k_target * x);
    }
    for (size_t k = 0; k < n_k; ++k) {
        kvecs[k * 3 + 0] = -2.0e7 + 4.0e7 * static_cast<double>(k) / static_cast<double>(n_k - 1);
    }
    fullmag_pp_fem_dispersion_req_v1 req{};
    req.n_nodes = n_nodes;
    req.n_freq = n_freq;
    req.n_k = n_k;
    req.n_components = 1;
    req.positions_m = pos.data();
    req.weights = weights.data();
    req.k_vectors_rad_per_m = kvecs.data();
    req.spectra_re = sre.data();
    req.spectra_im = sim.data();

    std::vector<double> p_cpu(n_freq * n_k), p_gpu(n_freq * n_k);
    fullmag_pp_fem_dispersion_out_v1 out_c{}, out_g{};
    out_c.power_fk = p_cpu.data();
    out_g.power_fk = p_gpu.data();
    char err[256] = {};

    req.device_policy = FULLMAG_PP_DEVICE_CPU;
    require(fullmag_pp_fem_dispersion(&req, &out_c, err, sizeof(err)) == FULLMAG_PP_OK, "FEM dispersion CPU failed");
    // Bin k=32 corresponds to k_x = +1.2e7 rad/m -> power = 1.0!
    require(std::abs(p_cpu[5 * n_k + 32] - 1.0) < 1.0e-10, "FEM dispersion peak should be 1.0 at +k_target");

    fullmag_pp_device_info_v1 info{};
    fullmag_pp_device_info(&info, nullptr, 0);
    if (info.has_cuda) {
        req.device_policy = FULLMAG_PP_DEVICE_GPU;
        require(fullmag_pp_fem_dispersion(&req, &out_g, err, sizeof(err)) == FULLMAG_PP_OK,
                std::string("FEM dispersion GPU failed: ") + err);
        require(max_abs_diff(p_cpu, p_gpu) < 1.0e-11, "FEM cuBLAS ZGEMM vs CPU parity failed");
        std::cout << "[PASS] FEM Unstructured Dispersion (cuBLAS ZGEMM parity="
                  << max_abs_diff(p_cpu, p_gpu) << ", backend=" << out_g.telemetry.backend_label << ")\n";
    }
}

void test_als_baseline_1d_and_2d() {
    // 1D spectrum: smooth quadratic background + sharp Gaussian peak
    const size_t n = 128;
    std::vector<double> sig(n), base(n), corr(n);
    for (size_t i = 0; i < n; ++i) {
        const double x = static_cast<double>(i) / static_cast<double>(n - 1);
        const double bg = 2.0 + 1.5 * x - 0.5 * x * x;
        const double pk = 10.0 * std::exp(-0.5 * std::pow((static_cast<double>(i) - 64.0) / 3.0, 2.0));
        sig[i] = bg + pk;
    }
    fullmag_pp_als_baseline_req_v1 req{};
    req.rows = 1;
    req.cols = n;
    req.lambda = 1.0e4;
    req.p_asymmetry = 0.01;
    req.n_iterations = 10;
    req.device_policy = FULLMAG_PP_DEVICE_AUTO;
    req.input = sig.data();
    fullmag_pp_als_baseline_out_v1 out{};
    out.baseline = base.data();
    out.corrected = corr.data();
    char err[256] = {};
    require(fullmag_pp_als_baseline(&req, &out, err, sizeof(err)) == FULLMAG_PP_OK, "1D ALS failed");
    // Background at peak center should be close to ~2.625 (well below peak 12.6), corrected peak > 9.0
    require(corr[64] > 9.0 && std::abs(corr[10]) < 0.15, "1D ALS should preserve peak and zero background");

    // 2D spectral map ALS (CPU vs GPU parity)
    const size_t rows = 24, cols = 24;
    std::vector<double> img(rows * cols), b_cpu(rows * cols), b_gpu(rows * cols);
    for (size_t r = 0; r < rows; ++r) {
        for (size_t c = 0; c < cols; ++c) {
            const double bg = 1.0 + 0.02 * static_cast<double>(r + c);
            const double d2 = std::pow(static_cast<double>(r) - 12.0, 2.0) + std::pow(static_cast<double>(c) - 12.0, 2.0);
            img[r * cols + c] = bg + 8.0 * std::exp(-0.5 * d2 / 2.5);
        }
    }
    req.rows = rows;
    req.cols = cols;
    req.lambda = 10.0;
    req.input = img.data();
    req.device_policy = FULLMAG_PP_DEVICE_CPU;
    out.baseline = b_cpu.data();
    out.corrected = nullptr;
    require(fullmag_pp_als_baseline(&req, &out, err, sizeof(err)) == FULLMAG_PP_OK, "2D ALS CPU failed");
    require(img[12 * cols + 12] - b_cpu[12 * cols + 12] > 6.5, "2D ALS should preserve 2D peak");

    fullmag_pp_device_info_v1 info{};
    fullmag_pp_device_info(&info, nullptr, 0);
    if (info.has_cuda) {
        req.device_policy = FULLMAG_PP_DEVICE_GPU;
        out.baseline = b_gpu.data();
        require(fullmag_pp_als_baseline(&req, &out, err, sizeof(err)) == FULLMAG_PP_OK, "2D ALS GPU failed");
        require(max_abs_diff(b_cpu, b_gpu) < 1.0e-6, "2D ALS GPU/CPU parity failed");
        std::cout << "[PASS] 1D & 2D ALS Baseline (2D backend=" << out.telemetry.backend_label
                  << ", diff=" << max_abs_diff(b_cpu, b_gpu) << ")\n";
    }
}

void test_audit_regressions() {
    // 1. Right-handed LLG circular spin wave under FULLMAG_PP_COMP_TRANSVERSE:
    //    m0 = +z, e1 = +x, e2 = +y -> m_x = cos(w*t - k*x), m_y = sin(w*t - k*x)
    //    MUST preserve peak at (+k0, +f0) (not drop -w branch) AND Parseval out.psd must match 1/Hz!
    const size_t nt = 64, nz = 1, ny = 4, nx = 20, nc = 3;
    const double dt = 10.0e-12;
    const double dx = 10.0e-9;
    const double f0 = 8.0 / (static_cast<double>(nt) * dt);
    const double k0 = 2.0 * kPi * 3.0 / (static_cast<double>(nx) * dx);
    std::vector<double> data(nt * nz * ny * nx * nc, 0.0);
    for (size_t t = 0; t < nt; ++t) {
        const double tv = static_cast<double>(t) * dt;
        for (size_t iy = 0; iy < ny; ++iy) {
            for (size_t ix = 0; ix < nx; ++ix) {
                const double xv = static_cast<double>(ix) * dx;
                const double ph = 2.0 * kPi * f0 * tv - k0 * xv;
                const size_t idx = ((t * ny + iy) * nx + ix) * nc;
                data[idx + 0] = 0.2 * std::cos(ph);
                data[idx + 1] = 0.2 * std::sin(ph);
                data[idx + 2] = 0.98;
            }
        }
    }

    fullmag_pp_dispersion_req_v1 req{};
    req.grid.nt = nt;
    req.grid.nz = nz;
    req.grid.ny = ny;
    req.grid.nx = nx;
    req.grid.nc = nc;
    req.grid.dt_s = dt;
    req.grid.dx_m = dx;
    req.grid.dy_m = dx;
    req.grid.dz_m = dx;
    req.pre = default_pre();
    req.pre.component_mask = FULLMAG_PP_COMP_TRANSVERSE;
    req.pre.window_kind = FULLMAG_PP_WINDOW_RECT;
    req.pre.window_param = -1.0; // default sentinel
    req.pre.baseline_mode = FULLMAG_PP_BASELINE_MEAN;
    req.dim_mode = 1;
    req.axis_angle_deg = 0.0;
    req.space_window_kind = FULLMAG_PP_WINDOW_RECT;
    req.space_window_param = -1.0;
    req.k_zero_pad_factor = 1;
    req.orth_avg_mode = FULLMAG_PP_ORTH_COHERENT_MAGNETIZATION;
    // Deliberately smaller than dx_eff -> MUST clamp folded_nk <= nk (ZERO heap overflow!)
    req.fold_period_m = 0.5 * dx;
    req.fold_agg = FULLMAG_PP_FOLD_SUM;
    req.data = data.data();

    const size_t n_freq = nt / 2 + 1;
    std::vector<double> f_c(n_freq), psd_c(n_freq), k_c(nx), h_c(n_freq * nx), fk_c(nx), fh_c(n_freq * nx);
    fullmag_pp_dispersion_out_v1 out_c{};
    out_c.frequencies_hz = f_c.data();
    out_c.psd = psd_c.data();
    out_c.k1_axis_rad_per_m = k_c.data();
    out_c.heatmap_2d = h_c.data();
    out_c.folded_k_axis = fk_c.data();
    out_c.folded_heatmap = fh_c.data();
    req.device_policy = FULLMAG_PP_DEVICE_CPU;
    char err[256] = {};
    require(fullmag_pp_dispersion(&req, &out_c, err, sizeof(err)) == FULLMAG_PP_OK,
            std::string("transverse dispersion CPU failed: ") + err);
    require(out_c.folded_nk >= 2 && out_c.folded_nk <= nx, "folded_nk must stay clamped <= nk");

    size_t best_f = 0, best_k = 0;
    double best_v = -1.0;
    for (size_t f = 0; f < n_freq; ++f) {
        for (size_t ik = 0; ik < nx; ++ik) {
            if (h_c[f * nx + ik] > best_v) {
                best_v = h_c[f * nx + ik];
                best_f = f;
                best_k = ik;
            }
        }
    }
    require(best_f == 8 && std::abs(k_c[best_k] - k0) < 1.0,
            "transverse LLG right-handed spin wave must peak at (+k0, +f0)");
    // Exact Parseval PSD for m_x=0.2*cos, m_y=0.2*sin -> total power = 0.04, PSD = 0.04 * nt * dt
    const double expected_psd = 0.04 * static_cast<double>(nt) * dt;
    require(std::abs(psd_c[8] - expected_psd) / expected_psd < 1.0e-6,
            "dispersion out.psd must satisfy Parseval 1/Hz scaling");

    // 2. Arbitrary-angle 1D ray on GPU + BZ folding + non-divisible block-mean downsampling (nx=20 -> 6)
    fullmag_pp_device_info_v1 info{};
    fullmag_pp_device_info(&info, nullptr, 0);
    if (info.has_cuda) {
        std::vector<double> f_g(n_freq), psd_g(n_freq), k_g(nx), h_g(n_freq * nx), fk_g(nx), fh_g(n_freq * nx);
        fullmag_pp_dispersion_out_v1 out_g{};
        out_g.frequencies_hz = f_g.data();
        out_g.psd = psd_g.data();
        out_g.k1_axis_rad_per_m = k_g.data();
        out_g.heatmap_2d = h_g.data();
        out_g.folded_k_axis = fk_g.data();
        out_g.folded_heatmap = fh_g.data();
        req.device_policy = FULLMAG_PP_DEVICE_GPU;
        require(fullmag_pp_dispersion(&req, &out_g, err, sizeof(err)) == FULLMAG_PP_OK,
                std::string("transverse dispersion GPU failed: ") + err);
        require(max_abs_diff(h_c, h_g) < 1.0e-18, "transverse 1D dispersion GPU/CPU parity failed");

        // Arbitrary angle 35 deg on GPU vs CPU
        req.axis_angle_deg = 35.0;
        req.fold_period_m = 4.0 * dx;
        req.device_policy = FULLMAG_PP_DEVICE_CPU;
        require(fullmag_pp_dispersion(&req, &out_c, err, sizeof(err)) == FULLMAG_PP_OK,
                std::string("arbitrary-angle CPU failed: ") + err);
        req.device_policy = FULLMAG_PP_DEVICE_GPU;
        require(fullmag_pp_dispersion(&req, &out_g, err, sizeof(err)) == FULLMAG_PP_OK,
                std::string("arbitrary-angle GPU failed: ") + err);
        require(out_c.folded_nk >= 2 && out_g.folded_nk == out_c.folded_nk,
                "arbitrary-angle GPU/CPU BZ folding mismatch");
        require(max_abs_diff(h_c, h_g) < 1.0e-18, "arbitrary-angle GPU/CPU parity failed");
    }

    // 3. Non-divisible block-mean downsampling (nx=20 -> 6, dx_eff = dx * 20/6) + default Tukey (-1.0)
    fullmag_pp_slice_grid_v1 g2{};
    g2.nt = nt; g2.nz = 1; g2.ny = 4; g2.nx = 20; g2.nc = 3;
    g2.dt_s = dt; g2.dx_m = dx; g2.dy_m = dx; g2.dz_m = dx;
    g2.stride_x = 1; g2.downsample_x = 6;
    fullmag_pp_preprocess_v1 p2 = default_pre();
    p2.window_kind = FULLMAG_PP_WINDOW_TUKEY;
    p2.window_param = -1.0; // default alpha=0.5 (must NOT become Rect!)
    uint64_t nx_e = 0; double dx_e = 0.0;
    require(fullmag_pp_resolve_effective_dims(&g2, &p2, 0, 0.0, 1,
                                              nullptr, nullptr, nullptr, &nx_e, nullptr, nullptr,
                                              nullptr, nullptr, nullptr, &dx_e, nullptr, nullptr,
                                              nullptr, 0) == FULLMAG_PP_OK,
            "resolve_effective_dims non-divisible failed");
    require(nx_e == 6 && std::abs(dx_e - dx * (20.0 / 6.0)) < 1.0e-18,
            "non-divisible block-mean dx_eff must equal dx * (n_strided / target)");
    std::cout << "[PASS] Audit regressions (BZ clamp, transverse LLG branch, Parseval PSD, GPU arbitrary-angle, non-divisible downsample)\n";
}

} // namespace

int main() {
    test_device_info();
    test_method1_vs_method2_and_gpu_parity();
    test_gpu_tiled_streaming_parity();
    test_striding_and_block_mean_downsampling();
    test_dispersion_y_only_grid();
    test_dispersion_1d_2d_and_folding();
    test_fem_dispersion_cublas_parity();
    test_als_baseline_1d_and_2d();
    test_audit_regressions();
    std::cout << "ALL fullmag_postprocess CONTRACT TESTS PASSED.\n";
    return 0;
}
