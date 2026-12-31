//! Safe Rust bridge over `fullmag-postprocess-sys` (C++/CUDA cuFFT/cuBLAS/cuDSS/OpenMP)
//! with Rayon multi-threaded Rust fallbacks when built without the native library.

use std::os::raw::c_char;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use axum::http::StatusCode;
use rayon::prelude::*;

use crate::error::ApiError;
use crate::schemas::trajectory_postprocessing::{
    AlsBaselineRequest, AlsBaselineResponse, FemDispersionRequest, FemDispersionResponse,
    PostprocessComputeTelemetry, PostprocessDeviceInfo, TrajectoryBaseline, TrajectoryComponent,
    TrajectoryComputeDevice, TrajectoryDetrend, TrajectoryFftMethod, TrajectoryFoldAgg,
    TrajectoryOrthAvgMode, TrajectoryWindow,
};

static CACHED_DEVICE_INFO: OnceLock<Mutex<Option<PostprocessDeviceInfo>>> = OnceLock::new();

/// Non-blocking snapshot of cached device info for latency-critical metadata-only `inspect` calls
/// (avoids paying a cold ~3s CUDA driver context initialization when merely listing/inspecting `.zarr`).
pub fn cached_postprocess_device_info() -> Option<PostprocessDeviceInfo> {
    if !fullmag_postprocess_sys::is_native_linked() {
        return Some(query_postprocess_device_info());
    }
    CACHED_DEVICE_INFO
        .get()
        .and_then(|m| m.lock().ok())
        .and_then(|guard| guard.clone())
}

pub fn query_postprocess_device_info() -> PostprocessDeviceInfo {
    let mut info = fullmag_postprocess_sys::fullmag_pp_device_info_v1::default();
    let mut err = [0 as c_char; 256];
    let linked = fullmag_postprocess_sys::is_native_linked();
    let st = unsafe {
        fullmag_postprocess_sys::fullmag_pp_device_info(&mut info, err.as_mut_ptr(), err.len())
    };
    let result = if linked && st == fullmag_postprocess_sys::FULLMAG_PP_OK {
        PostprocessDeviceInfo {
            native_linked: true,
            has_cuda: info.has_cuda != 0,
            has_cufft: info.has_cufft != 0,
            has_cublas: info.has_cublas != 0,
            has_cudss: info.has_cudss != 0,
            has_mkl_dfti: info.has_mkl_dfti != 0,
            has_openmp: info.has_openmp != 0,
            cpu_threads: info.cpu_threads.max(1),
            cuda_device_count: info.cuda_device_count,
            total_vram_bytes: info.total_vram_bytes,
            free_vram_bytes: info.free_vram_bytes,
            device_name: fullmag_postprocess_sys::c_char_buf_to_string(&info.device_name),
        }
    } else {
        let threads = std::thread::available_parallelism()
            .map(|n| n.get() as u32)
            .unwrap_or(1);
        PostprocessDeviceInfo {
            native_linked: false,
            has_cuda: false,
            has_cufft: false,
            has_cublas: false,
            has_cudss: false,
            has_mkl_dfti: false,
            has_openmp: false,
            cpu_threads: threads,
            cuda_device_count: 0,
            total_vram_bytes: 0,
            free_vram_bytes: 0,
            device_name: format!("CPU (Rust Rayon, {threads} threads)"),
        }
    };
    let cache = CACHED_DEVICE_INFO.get_or_init(|| Mutex::new(None));
    if let Ok(mut guard) = cache.lock() {
        *guard = Some(result.clone());
    }
    result
}

pub fn device_policy_to_ffi(policy: TrajectoryComputeDevice) -> u32 {
    match policy {
        TrajectoryComputeDevice::Auto => fullmag_postprocess_sys::FULLMAG_PP_DEVICE_AUTO,
        TrajectoryComputeDevice::Gpu => fullmag_postprocess_sys::FULLMAG_PP_DEVICE_GPU,
        TrajectoryComputeDevice::Cpu => fullmag_postprocess_sys::FULLMAG_PP_DEVICE_CPU,
    }
}

pub fn device_policy_label(policy: TrajectoryComputeDevice) -> &'static str {
    match policy {
        TrajectoryComputeDevice::Auto => "auto",
        TrajectoryComputeDevice::Gpu => "gpu",
        TrajectoryComputeDevice::Cpu => "cpu",
    }
}

pub fn baseline_to_ffi(b: TrajectoryBaseline) -> u32 {
    match b {
        TrajectoryBaseline::Raw => fullmag_postprocess_sys::FULLMAG_PP_BASELINE_RAW,
        TrajectoryBaseline::Initial => fullmag_postprocess_sys::FULLMAG_PP_BASELINE_INITIAL,
        TrajectoryBaseline::Mean => fullmag_postprocess_sys::FULLMAG_PP_BASELINE_MEAN,
        TrajectoryBaseline::InitialAndMean => {
            fullmag_postprocess_sys::FULLMAG_PP_BASELINE_INITIAL_AND_MEAN
        }
        TrajectoryBaseline::ReferenceM0 => fullmag_postprocess_sys::FULLMAG_PP_BASELINE_REFERENCE_M0,
    }
}

pub fn detrend_to_ffi(d: TrajectoryDetrend) -> u32 {
    match d {
        TrajectoryDetrend::None => fullmag_postprocess_sys::FULLMAG_PP_DETREND_NONE,
        TrajectoryDetrend::Mean => fullmag_postprocess_sys::FULLMAG_PP_DETREND_MEAN,
        TrajectoryDetrend::Linear => fullmag_postprocess_sys::FULLMAG_PP_DETREND_LINEAR,
    }
}

pub fn window_to_ffi(w: TrajectoryWindow) -> u32 {
    match w {
        TrajectoryWindow::Rect => fullmag_postprocess_sys::FULLMAG_PP_WINDOW_RECT,
        TrajectoryWindow::Hann => fullmag_postprocess_sys::FULLMAG_PP_WINDOW_HANN,
        TrajectoryWindow::Hamming => fullmag_postprocess_sys::FULLMAG_PP_WINDOW_HAMMING,
        TrajectoryWindow::BlackmanHarris => {
            fullmag_postprocess_sys::FULLMAG_PP_WINDOW_BLACKMAN_HARRIS
        }
        TrajectoryWindow::Kaiser => fullmag_postprocess_sys::FULLMAG_PP_WINDOW_KAISER,
        TrajectoryWindow::Tukey => fullmag_postprocess_sys::FULLMAG_PP_WINDOW_TUKEY,
        TrajectoryWindow::Flattop => fullmag_postprocess_sys::FULLMAG_PP_WINDOW_FLATTOP,
    }
}

pub fn component_mask_to_ffi(c: TrajectoryComponent) -> u32 {
    use fullmag_postprocess_sys::*;
    match c {
        TrajectoryComponent::Mx => FULLMAG_PP_COMP_MX,
        TrajectoryComponent::My => FULLMAG_PP_COMP_MY,
        TrajectoryComponent::Mz => FULLMAG_PP_COMP_MZ,
        TrajectoryComponent::Transverse => FULLMAG_PP_COMP_TRANSVERSE,
        TrajectoryComponent::All => FULLMAG_PP_COMP_MX | FULLMAG_PP_COMP_MY | FULLMAG_PP_COMP_MZ,
        TrajectoryComponent::MxMy => FULLMAG_PP_COMP_MX | FULLMAG_PP_COMP_MY,
        TrajectoryComponent::MxMz => FULLMAG_PP_COMP_MX | FULLMAG_PP_COMP_MZ,
        TrajectoryComponent::MyMz => FULLMAG_PP_COMP_MY | FULLMAG_PP_COMP_MZ,
    }
}

pub fn component_channel_names(c: TrajectoryComponent, nc: usize) -> Vec<String> {
    if nc <= 1 {
        return vec!["scalar".to_string()];
    }
    match c {
        TrajectoryComponent::Mx => vec!["mx".to_string()],
        TrajectoryComponent::My => vec!["my".to_string()],
        TrajectoryComponent::Mz => vec!["mz".to_string()],
        TrajectoryComponent::Transverse => vec!["e1".to_string(), "e2".to_string()],
        TrajectoryComponent::All => {
            if nc >= 3 {
                vec!["mx".to_string(), "my".to_string(), "mz".to_string()]
            } else {
                vec!["mx".to_string(), "my".to_string()]
            }
        }
        TrajectoryComponent::MxMy => vec!["mx".to_string(), "my".to_string()],
        TrajectoryComponent::MxMz => vec!["mx".to_string(), "mz".to_string()],
        TrajectoryComponent::MyMz => vec!["my".to_string(), "mz".to_string()],
    }
}

pub fn fft_method_to_ffi(m: TrajectoryFftMethod) -> u32 {
    match m {
        TrajectoryFftMethod::CoherentMean => fullmag_postprocess_sys::FULLMAG_PP_FFT_COHERENT_MEAN,
        TrajectoryFftMethod::IncoherentPower => {
            fullmag_postprocess_sys::FULLMAG_PP_FFT_INCOHERENT_POWER
        }
    }
}

pub fn orth_avg_to_ffi(m: TrajectoryOrthAvgMode) -> u32 {
    match m {
        TrajectoryOrthAvgMode::CoherentMagnetization => {
            fullmag_postprocess_sys::FULLMAG_PP_ORTH_COHERENT_MAGNETIZATION
        }
        TrajectoryOrthAvgMode::IncoherentPower => {
            fullmag_postprocess_sys::FULLMAG_PP_ORTH_INCOHERENT_POWER
        }
    }
}

pub fn fold_agg_to_ffi(f: TrajectoryFoldAgg) -> u32 {
    match f {
        TrajectoryFoldAgg::Sum => fullmag_postprocess_sys::FULLMAG_PP_FOLD_SUM,
        TrajectoryFoldAgg::Max => fullmag_postprocess_sys::FULLMAG_PP_FOLD_MAX,
    }
}

pub fn telemetry_from_ffi(
    t: &fullmag_postprocess_sys::fullmag_pp_telemetry_v1,
) -> PostprocessComputeTelemetry {
    let requested_device = match t.requested_policy {
        fullmag_postprocess_sys::FULLMAG_PP_DEVICE_GPU => "gpu",
        fullmag_postprocess_sys::FULLMAG_PP_DEVICE_CPU => "cpu",
        _ => "auto",
    }
    .to_string();
    let (resolved_device, executed_mode) = match t.executed_mode {
        fullmag_postprocess_sys::FULLMAG_PP_EXEC_GPU_FULL => ("gpu", "gpu_full"),
        fullmag_postprocess_sys::FULLMAG_PP_EXEC_GPU_TILED => ("gpu", "gpu_tiled"),
        _ => ("cpu", "cpu"),
    };
    let fb = fullmag_postprocess_sys::c_char_buf_to_string(&t.fallback_reason);
    let backend_label = fullmag_postprocess_sys::c_char_buf_to_string(&t.backend_label);
    PostprocessComputeTelemetry {
        requested_device,
        resolved_device: Some(resolved_device.to_string()),
        executed_mode: executed_mode.to_string(),
        backend_label: if backend_label.is_empty() {
            "native_postprocess".to_string()
        } else {
            backend_label
        },
        precision: Some("f64".to_string()),
        fallback_reason: if fb.is_empty() { None } else { Some(fb) },
        estimated_vram_bytes: t.estimated_vram_bytes,
        free_vram_bytes: t.free_vram_bytes,
        usable_vram_bytes: t.usable_vram_bytes,
        tile_count: t.tile_count,
        elapsed_ms: t.elapsed_ms,
    }
}

fn map_ffi_error(status: i32, err_buf: &[c_char], context: &str) -> ApiError {
    let msg = fullmag_postprocess_sys::err_buf_to_string(err_buf);
    let detail = if msg.is_empty() {
        format!("{context} failed with native status {status}")
    } else {
        format!("{context}: {msg}")
    };
    match status {
        fullmag_postprocess_sys::FULLMAG_PP_ERR_INVALID_ARG => ApiError::bad_request(detail),
        fullmag_postprocess_sys::FULLMAG_PP_ERR_VRAM_EXCEEDED => ApiError::with_status_and_code(
            StatusCode::INSUFFICIENT_STORAGE,
            "gpu_vram_exceeded",
            detail,
        ),
        fullmag_postprocess_sys::FULLMAG_PP_ERR_CUDA_UNAVAILABLE => ApiError::with_status_and_code(
            StatusCode::SERVICE_UNAVAILABLE,
            "cuda_unavailable",
            detail,
        ),
        _ => ApiError::internal(detail),
    }
}

pub struct NativeTemporalFftParams {
    pub grid: fullmag_postprocess_sys::fullmag_pp_slice_grid_v1,
    pub pre: fullmag_postprocess_sys::fullmag_pp_preprocess_v1,
    pub fft_method: TrajectoryFftMethod,
    pub compute_device: TrajectoryComputeDevice,
    pub vram_budget_override_bytes: u64,
}

pub struct NativeTemporalFftOutput {
    pub nt_eff: usize,
    pub nz_eff: usize,
    pub ny_eff: usize,
    pub nx_eff: usize,
    pub n_fft: usize,
    pub n_out_components: usize,
    pub dt_eff_s: f64,
    pub cell_size_eff_m: [f64; 3],
    pub frequencies_hz: Vec<f64>,
    pub psd: Vec<f64>,
    pub power_spectrum: Vec<f64>,
    pub amplitude_spectrum: Vec<f64>,
    pub chi_real: Vec<f64>,
    pub chi_imag: Vec<f64>,
    pub modes_re: Vec<f64>,
    pub modes_im: Vec<f64>,
    pub telemetry: PostprocessComputeTelemetry,
}

pub fn try_native_temporal_fft(
    params: &NativeTemporalFftParams,
    data: &[f64],
    reference_m0: Option<&[f64]>,
    active_mask: Option<&[u8]>,
    focus_freqs_hz: &[f64],
) -> Result<Option<NativeTemporalFftOutput>, ApiError> {
    let expected_spatial = (params.grid.nz as usize)
        .saturating_mul(params.grid.ny as usize)
        .saturating_mul(params.grid.nx as usize);
    if let Some(mask) = active_mask {
        if mask.len() != expected_spatial {
            return Err(ApiError::bad_request(format!(
                "active_mask length {} does not match ROI spatial cell count {}",
                mask.len(),
                expected_spatial
            )));
        }
        if !mask.iter().any(|&v| v != 0) {
            return Err(ApiError::with_status_and_code(
                StatusCode::BAD_REQUEST,
                "empty_target_mask",
                "Selected target scope contains zero active cells.",
            ));
        }
    }
    if !fullmag_postprocess_sys::is_native_linked() {
        if params.compute_device == TrajectoryComputeDevice::Gpu {
            return Err(ApiError::with_status_and_code(
                StatusCode::SERVICE_UNAVAILABLE,
                "cuda_unavailable",
                "GPU postprocessing requested, but fullmag-api was built without native CUDA postprocessing (enable `--features postprocess-native-cuda` or `--features cuda`).",
            ));
        }
        return Ok(None);
    }

    let mut nt_e = 0u64;
    let mut nz_e = 0u64;
    let mut ny_e = 0u64;
    let mut nx_e = 0u64;
    let mut n_fft = 0u64;
    let mut n_freq = 0u64;
    let mut dt_e = 0.0f64;
    let mut dx_e = 0.0f64;
    let mut dy_e = 0.0f64;
    let mut dz_e = 0.0f64;
    let mut err = [0 as c_char; 512];

    let st_dim = unsafe {
        fullmag_postprocess_sys::fullmag_pp_resolve_effective_dims(
            &params.grid,
            &params.pre,
            0,
            0.0,
            1,
            &mut nt_e,
            &mut nz_e,
            &mut ny_e,
            &mut nx_e,
            &mut n_fft,
            &mut n_freq,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut dt_e,
            &mut dx_e,
            &mut dy_e,
            &mut dz_e,
            err.as_mut_ptr(),
            err.len(),
        )
    };
    if st_dim != fullmag_postprocess_sys::FULLMAG_PP_OK {
        return Err(map_ffi_error(
            st_dim,
            &err,
            "native resolve_effective_dims",
        ));
    }

    let n_freq_u = n_freq as usize;
    let n_cells_eff = (nz_e as usize)
        .saturating_mul(ny_e as usize)
        .saturating_mul(nx_e as usize);
    let n_ch = resolve_mask_channel_count(params.pre.component_mask, params.grid.nc as usize);

    let mut frequencies_hz = vec![0.0f64; n_freq_u];
    let mut psd = vec![0.0f64; n_freq_u];
    let mut power_spectrum = vec![0.0f64; n_freq_u];
    let mut amplitude_spectrum = vec![0.0f64; n_freq_u];
    let mut chi_real = vec![0.0f64; n_freq_u];
    let mut chi_imag = vec![0.0f64; n_freq_u];

    let mode_len = focus_freqs_hz
        .len()
        .saturating_mul(n_cells_eff)
        .saturating_mul(n_ch);
    let mut modes_re = vec![0.0f64; mode_len];
    let mut modes_im = vec![0.0f64; mode_len];

    let req = fullmag_postprocess_sys::fullmag_pp_temporal_fft_req_v1 {
        grid: params.grid,
        pre: params.pre,
        fft_method: fft_method_to_ffi(params.fft_method),
        device_policy: device_policy_to_ffi(params.compute_device),
        vram_budget_override_bytes: params.vram_budget_override_bytes,
        data: data.as_ptr(),
        reference_m0: reference_m0.map_or(std::ptr::null(), |s| s.as_ptr()),
        active_mask: active_mask.map_or(std::ptr::null(), |m| m.as_ptr()),
        focus_freqs_hz: if focus_freqs_hz.is_empty() {
            std::ptr::null()
        } else {
            focus_freqs_hz.as_ptr()
        },
        n_focus: focus_freqs_hz.len() as u64,
    };

    let mut out = fullmag_postprocess_sys::fullmag_pp_temporal_fft_out_v1 {
        frequencies_hz: frequencies_hz.as_mut_ptr(),
        psd: psd.as_mut_ptr(),
        power_spectrum: power_spectrum.as_mut_ptr(),
        amplitude_spectrum: amplitude_spectrum.as_mut_ptr(),
        chi_real: chi_real.as_mut_ptr(),
        chi_imag: chi_imag.as_mut_ptr(),
        modes_re: if mode_len > 0 {
            modes_re.as_mut_ptr()
        } else {
            std::ptr::null_mut()
        },
        modes_im: if mode_len > 0 {
            modes_im.as_mut_ptr()
        } else {
            std::ptr::null_mut()
        },
        ..Default::default()
    };

    let st = unsafe {
        fullmag_postprocess_sys::fullmag_pp_temporal_fft(
            &req,
            &mut out,
            err.as_mut_ptr(),
            err.len(),
        )
    };
    if st != fullmag_postprocess_sys::FULLMAG_PP_OK {
        return Err(map_ffi_error(st, &err, "native temporal_fft"));
    }

    Ok(Some(NativeTemporalFftOutput {
        nt_eff: out.nt_eff as usize,
        nz_eff: out.nz_eff as usize,
        ny_eff: out.ny_eff as usize,
        nx_eff: out.nx_eff as usize,
        n_fft: out.n_fft as usize,
        n_out_components: out.n_out_components as usize,
        dt_eff_s: out.dt_eff_s,
        cell_size_eff_m: [out.dx_eff_m, out.dy_eff_m, out.dz_eff_m],
        frequencies_hz,
        psd,
        power_spectrum,
        amplitude_spectrum,
        chi_real,
        chi_imag,
        modes_re,
        modes_im,
        telemetry: telemetry_from_ffi(&out.telemetry),
    }))
}

pub struct NativeDispersionParams {
    pub grid: fullmag_postprocess_sys::fullmag_pp_slice_grid_v1,
    pub pre: fullmag_postprocess_sys::fullmag_pp_preprocess_v1,
    pub dim_mode: u32,
    pub axis_angle_deg: f64,
    pub space_window: TrajectoryWindow,
    pub space_window_param: f64,
    pub k_zero_pad_factor: u32,
    pub orth_avg_mode: TrajectoryOrthAvgMode,
    pub fold_period_m: f64,
    pub fold_agg: TrajectoryFoldAgg,
    pub focus_freq_hz: f64,
    pub compute_device: TrajectoryComputeDevice,
    pub vram_budget_override_bytes: u64,
}

pub struct NativeDispersionOutput {
    pub nt_eff: usize,
    pub nz_eff: usize,
    pub ny_eff: usize,
    pub nx_eff: usize,
    pub n_fft: usize,
    pub nk1: usize,
    pub nk2: usize,
    pub dt_eff_s: f64,
    pub cell_size_eff_m: [f64; 3],
    pub frequencies_hz: Vec<f64>,
    pub psd: Vec<f64>,
    pub k1_axis: Vec<f64>,
    pub k2_axis: Vec<f64>,
    pub heatmap_2d: Vec<f64>,
    pub ridge_freq_hz: Vec<f64>,
    pub folded_k_axis: Option<Vec<f64>>,
    pub folded_heatmap: Option<Vec<f64>>,
    pub telemetry: PostprocessComputeTelemetry,
}

pub fn try_native_dispersion(
    params: &NativeDispersionParams,
    data: &[f64],
    reference_m0: Option<&[f64]>,
    active_mask: Option<&[u8]>,
) -> Result<Option<NativeDispersionOutput>, ApiError> {
    let expected_spatial = (params.grid.nz as usize)
        .saturating_mul(params.grid.ny as usize)
        .saturating_mul(params.grid.nx as usize);
    if let Some(mask) = active_mask {
        if mask.len() != expected_spatial {
            return Err(ApiError::bad_request(format!(
                "active_mask length {} does not match ROI spatial cell count {}",
                mask.len(),
                expected_spatial
            )));
        }
        if !mask.iter().any(|&v| v != 0) {
            return Err(ApiError::with_status_and_code(
                StatusCode::BAD_REQUEST,
                "empty_target_mask",
                "Selected target scope contains zero active cells.",
            ));
        }
    }
    if !fullmag_postprocess_sys::is_native_linked() {
        if params.compute_device == TrajectoryComputeDevice::Gpu {
            return Err(ApiError::with_status_and_code(
                StatusCode::SERVICE_UNAVAILABLE,
                "cuda_unavailable",
                "GPU dispersion requested, but fullmag-api was built without native CUDA postprocessing.",
            ));
        }
        return Ok(None);
    }

    let mut nt_e = 0u64;
    let mut nz_e = 0u64;
    let mut ny_e = 0u64;
    let mut nx_e = 0u64;
    let mut n_fft = 0u64;
    let mut n_freq = 0u64;
    let mut nk1 = 0u64;
    let mut nk2 = 0u64;
    let mut dt_e = 0.0f64;
    let mut dx_e = 0.0f64;
    let mut dy_e = 0.0f64;
    let mut dz_e = 0.0f64;
    let mut err = [0 as c_char; 512];

    let st_dim = unsafe {
        fullmag_postprocess_sys::fullmag_pp_resolve_effective_dims(
            &params.grid,
            &params.pre,
            params.dim_mode,
            params.axis_angle_deg,
            params.k_zero_pad_factor,
            &mut nt_e,
            &mut nz_e,
            &mut ny_e,
            &mut nx_e,
            &mut n_fft,
            &mut n_freq,
            &mut nk1,
            &mut nk2,
            &mut dt_e,
            &mut dx_e,
            &mut dy_e,
            &mut dz_e,
            err.as_mut_ptr(),
            err.len(),
        )
    };
    if st_dim != fullmag_postprocess_sys::FULLMAG_PP_OK {
        return Err(map_ffi_error(
            st_dim,
            &err,
            "native dispersion resolve_effective_dims",
        ));
    }

    let n_freq_u = n_freq as usize;
    let nk1_u = nk1 as usize;
    let nk2_u = nk2 as usize;

    let mut frequencies_hz = vec![0.0f64; n_freq_u];
    let mut psd = vec![0.0f64; n_freq_u];
    let mut k1_axis = vec![0.0f64; nk1_u];
    let mut k2_axis = if params.dim_mode == 2 {
        vec![0.0f64; nk2_u]
    } else {
        Vec::new()
    };
    let heat_len = if params.dim_mode == 1 {
        n_freq_u.saturating_mul(nk1_u)
    } else {
        nk1_u.saturating_mul(nk2_u)
    };
    let mut heatmap_2d = vec![0.0f64; heat_len];
    let mut ridge_freq_hz = if params.dim_mode == 2 {
        vec![0.0f64; nk1_u.saturating_mul(nk2_u)]
    } else {
        Vec::new()
    };
    let want_fold = params.dim_mode == 1 && params.fold_period_m > 0.0;
    let mut folded_k = if want_fold {
        vec![0.0f64; nk1_u]
    } else {
        Vec::new()
    };
    let mut folded_heat = if want_fold {
        vec![0.0f64; n_freq_u.saturating_mul(nk1_u)]
    } else {
        Vec::new()
    };

    let req = fullmag_postprocess_sys::fullmag_pp_dispersion_req_v1 {
        grid: params.grid,
        pre: params.pre,
        dim_mode: params.dim_mode,
        axis_angle_deg: params.axis_angle_deg,
        space_window_kind: window_to_ffi(params.space_window),
        space_window_param: params.space_window_param,
        k_zero_pad_factor: params.k_zero_pad_factor,
        orth_avg_mode: orth_avg_to_ffi(params.orth_avg_mode),
        fold_period_m: params.fold_period_m,
        fold_agg: fold_agg_to_ffi(params.fold_agg),
        focus_freq_hz: params.focus_freq_hz,
        device_policy: device_policy_to_ffi(params.compute_device),
        vram_budget_override_bytes: params.vram_budget_override_bytes,
        data: data.as_ptr(),
        reference_m0: reference_m0.map_or(std::ptr::null(), |s| s.as_ptr()),
        active_mask: active_mask.map_or(std::ptr::null(), |m| m.as_ptr()),
    };

    let mut out = fullmag_postprocess_sys::fullmag_pp_dispersion_out_v1 {
        frequencies_hz: frequencies_hz.as_mut_ptr(),
        psd: psd.as_mut_ptr(),
        k1_axis_rad_per_m: k1_axis.as_mut_ptr(),
        k2_axis_rad_per_m: if k2_axis.is_empty() {
            std::ptr::null_mut()
        } else {
            k2_axis.as_mut_ptr()
        },
        heatmap_2d: heatmap_2d.as_mut_ptr(),
        ridge_freq_hz: if ridge_freq_hz.is_empty() {
            std::ptr::null_mut()
        } else {
            ridge_freq_hz.as_mut_ptr()
        },
        cube_s_kf: std::ptr::null_mut(),
        folded_nk: 0,
        folded_k_axis: if folded_k.is_empty() {
            std::ptr::null_mut()
        } else {
            folded_k.as_mut_ptr()
        },
        folded_heatmap: if folded_heat.is_empty() {
            std::ptr::null_mut()
        } else {
            folded_heat.as_mut_ptr()
        },
        ..Default::default()
    };

    let st = unsafe {
        fullmag_postprocess_sys::fullmag_pp_dispersion(&req, &mut out, err.as_mut_ptr(), err.len())
    };
    if st != fullmag_postprocess_sys::FULLMAG_PP_OK {
        return Err(map_ffi_error(st, &err, "native dispersion"));
    }

    let (folded_k_axis, folded_heatmap) = if want_fold && out.folded_nk > 0 {
        let fnk = (out.folded_nk as usize).min(nk1_u);
        folded_k.truncate(fnk);
        folded_heat.truncate(n_freq_u.saturating_mul(fnk));
        (Some(folded_k), Some(folded_heat))
    } else {
        (None, None)
    };

    Ok(Some(NativeDispersionOutput {
        nt_eff: out.nt_eff as usize,
        nz_eff: out.nz_eff as usize,
        ny_eff: out.ny_eff as usize,
        nx_eff: out.nx_eff as usize,
        n_fft: out.n_fft as usize,
        nk1: out.nk1 as usize,
        nk2: out.nk2 as usize,
        dt_eff_s: out.dt_eff_s,
        cell_size_eff_m: [out.dx_eff_m, out.dy_eff_m, out.dz_eff_m],
        frequencies_hz,
        psd,
        k1_axis,
        k2_axis,
        heatmap_2d,
        ridge_freq_hz,
        folded_k_axis,
        folded_heatmap,
        telemetry: telemetry_from_ffi(&out.telemetry),
    }))
}

fn resolve_mask_channel_count(mask: u32, nc: usize) -> usize {
    use fullmag_postprocess_sys::*;
    if nc <= 1 {
        return 1;
    }
    if (mask & FULLMAG_PP_COMP_TRANSVERSE) != 0 && nc >= 3 {
        return 2;
    }
    let mut cnt = 0usize;
    if (mask & FULLMAG_PP_COMP_MX) != 0 {
        cnt += 1;
    }
    if (mask & FULLMAG_PP_COMP_MY) != 0 && nc >= 2 {
        cnt += 1;
    }
    if (mask & FULLMAG_PP_COMP_MZ) != 0 && nc >= 3 {
        cnt += 1;
    }
    cnt.max(1)
}

pub fn execute_fem_dispersion(
    req: &FemDispersionRequest,
) -> Result<FemDispersionResponse, ApiError> {
    if req.n_nodes == 0 || req.n_freq == 0 || req.n_components == 0 || req.n_components > 3 {
        return Err(ApiError::bad_request(
            "n_nodes > 0, n_freq > 0, and 1 <= n_components <= 3 are required",
        ));
    }
    if req.positions_m.len() != req.n_nodes * 3 {
        return Err(ApiError::bad_request(
            "positions_m length must equal n_nodes * 3",
        ));
    }
    if req.k_vectors_rad_per_m.is_empty() || req.k_vectors_rad_per_m.len() % 3 != 0 {
        return Err(ApiError::bad_request(
            "k_vectors_rad_per_m length must be a positive multiple of 3",
        ));
    }
    let n_k = req.k_vectors_rad_per_m.len() / 3;
    let spec_len = req.n_components * req.n_nodes * req.n_freq;
    if req.spectra_re.len() != spec_len || req.spectra_im.len() != spec_len {
        return Err(ApiError::bad_request(
            "spectra_re and spectra_im lengths must equal n_components * n_nodes * n_freq",
        ));
    }
    if let Some(w) = req.weights.as_ref() {
        if w.len() != req.n_nodes {
            return Err(ApiError::bad_request("weights length must equal n_nodes"));
        }
    }

    if fullmag_postprocess_sys::is_native_linked() {
        let mut power_fk = vec![0.0f64; req.n_freq * n_k];
        let mut err = [0 as c_char; 512];
        let ffi_req = fullmag_postprocess_sys::fullmag_pp_fem_dispersion_req_v1 {
            n_nodes: req.n_nodes as u64,
            n_freq: req.n_freq as u64,
            n_k: n_k as u64,
            n_components: req.n_components as u64,
            device_policy: device_policy_to_ffi(req.compute_device),
            vram_budget_override_bytes: req
                .vram_budget_mb
                .map_or(0, |mb| mb.saturating_mul(1024 * 1024)),
            positions_m: req.positions_m.as_ptr(),
            weights: req
                .weights
                .as_ref()
                .map_or(std::ptr::null(), |w| w.as_ptr()),
            k_vectors_rad_per_m: req.k_vectors_rad_per_m.as_ptr(),
            spectra_re: req.spectra_re.as_ptr(),
            spectra_im: req.spectra_im.as_ptr(),
        };
        let mut ffi_out = fullmag_postprocess_sys::fullmag_pp_fem_dispersion_out_v1 {
            power_fk: power_fk.as_mut_ptr(),
            ..Default::default()
        };
        let st = unsafe {
            fullmag_postprocess_sys::fullmag_pp_fem_dispersion(
                &ffi_req,
                &mut ffi_out,
                err.as_mut_ptr(),
                err.len(),
            )
        };
        if st != fullmag_postprocess_sys::FULLMAG_PP_OK {
            return Err(map_ffi_error(st, &err, "native fem_dispersion"));
        }
        return Ok(FemDispersionResponse {
            power_fk,
            shape: [req.n_freq, n_k],
            compute_telemetry: telemetry_from_ffi(&ffi_out.telemetry),
        });
    }

    if req.compute_device == TrajectoryComputeDevice::Gpu {
        return Err(ApiError::with_status_and_code(
            StatusCode::SERVICE_UNAVAILABLE,
            "cuda_unavailable",
            "GPU FEM dispersion requested, but fullmag-api was built without native CUDA postprocessing.",
        ));
    }

    // Rayon parallel Rust GEMM fallback: S(f, k) = sum_c | sum_i w_i * exp(-i k . r_i) * M_c(r_i, f) |^2
    let t0 = Instant::now();
    let inv_n = 1.0 / (req.n_nodes as f64);
    let n_freq = req.n_freq;
    let n_nodes = req.n_nodes;
    let n_comp = req.n_components;
    let per_k: Vec<Vec<f64>> = (0..n_k)
        .into_par_iter()
        .map(|k| {
            let kx = req.k_vectors_rad_per_m[k * 3];
            let ky = req.k_vectors_rad_per_m[k * 3 + 1];
            let kz = req.k_vectors_rad_per_m[k * 3 + 2];
            let mut e_re = vec![0.0f64; n_nodes];
            let mut e_im = vec![0.0f64; n_nodes];
            for i in 0..n_nodes {
                let w = req.weights.as_ref().map_or(inv_n, |ws| ws[i]);
                let dot = kx * req.positions_m[i * 3]
                    + ky * req.positions_m[i * 3 + 1]
                    + kz * req.positions_m[i * 3 + 2];
                e_re[i] = w * dot.cos();
                e_im[i] = -w * dot.sin();
            }
            let mut col = vec![0.0f64; n_freq];
            for c in 0..n_comp {
                let base_c = c * n_nodes * n_freq;
                for f in 0..n_freq {
                    let mut sr = 0.0f64;
                    let mut si = 0.0f64;
                    for i in 0..n_nodes {
                        let idx = base_c + i * n_freq + f;
                        let mr = req.spectra_re[idx];
                        let mi = req.spectra_im[idx];
                        sr += e_re[i] * mr - e_im[i] * mi;
                        si += e_re[i] * mi + e_im[i] * mr;
                    }
                    col[f] += sr * sr + si * si;
                }
            }
            col
        })
        .collect();

    let mut power_fk = vec![0.0f64; n_freq * n_k];
    for (k, col) in per_k.iter().enumerate() {
        for f in 0..n_freq {
            power_fk[f * n_k + k] = col[f];
        }
    }
    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
    Ok(FemDispersionResponse {
        power_fk,
        shape: [n_freq, n_k],
        compute_telemetry: PostprocessComputeTelemetry {
            requested_device: device_policy_label(req.compute_device).to_string(),
            resolved_device: Some("cpu".to_string()),
            executed_mode: "cpu".to_string(),
            backend_label: "rust_rayon_fem_gemm".to_string(),
            precision: Some("f64".to_string()),
            fallback_reason: (req.compute_device == TrajectoryComputeDevice::Auto)
                .then(|| "native_postprocess_unlinked".to_string()),
            estimated_vram_bytes: 0,
            free_vram_bytes: 0,
            usable_vram_bytes: 0,
            tile_count: 1,
            elapsed_ms,
        },
    })
}

pub fn execute_als_baseline(req: &AlsBaselineRequest) -> Result<AlsBaselineResponse, ApiError> {
    if req.rows == 0 || req.cols == 0 || req.values.len() != req.rows * req.cols {
        return Err(ApiError::bad_request(
            "rows > 0, cols > 0, and values.len() == rows * cols are required",
        ));
    }
    if !req.lambda.is_finite() || req.lambda < 0.0 {
        return Err(ApiError::bad_request(
            "lambda must be finite and non-negative",
        ));
    }
    if !req.p_asymmetry.is_finite() || req.p_asymmetry <= 0.0 || req.p_asymmetry >= 1.0 {
        return Err(ApiError::bad_request("p_asymmetry must lie in (0, 1)"));
    }

    let n = req.rows * req.cols;
    if fullmag_postprocess_sys::is_native_linked() {
        let mut baseline = vec![0.0f64; n];
        let mut corrected = vec![0.0f64; n];
        let mut err = [0 as c_char; 512];
        let ffi_req = fullmag_postprocess_sys::fullmag_pp_als_baseline_req_v1 {
            rows: req.rows as u64,
            cols: req.cols as u64,
            lambda: req.lambda,
            p_asymmetry: req.p_asymmetry,
            n_iterations: req.n_iterations.max(1),
            device_policy: device_policy_to_ffi(req.compute_device),
            vram_budget_override_bytes: req
                .vram_budget_mb
                .map_or(0, |mb| mb.saturating_mul(1024 * 1024)),
            input: req.values.as_ptr(),
        };
        let mut ffi_out = fullmag_postprocess_sys::fullmag_pp_als_baseline_out_v1 {
            baseline: baseline.as_mut_ptr(),
            corrected: corrected.as_mut_ptr(),
            ..Default::default()
        };
        let st = unsafe {
            fullmag_postprocess_sys::fullmag_pp_als_baseline(
                &ffi_req,
                &mut ffi_out,
                err.as_mut_ptr(),
                err.len(),
            )
        };
        if st != fullmag_postprocess_sys::FULLMAG_PP_OK {
            return Err(map_ffi_error(st, &err, "native als_baseline"));
        }
        return Ok(AlsBaselineResponse {
            baseline,
            corrected,
            shape: [req.rows, req.cols],
            compute_telemetry: telemetry_from_ffi(&ffi_out.telemetry),
        });
    }

    if req.compute_device == TrajectoryComputeDevice::Gpu {
        return Err(ApiError::with_status_and_code(
            StatusCode::SERVICE_UNAVAILABLE,
            "cuda_unavailable",
            "GPU ALS baseline requested, but fullmag-api was built without native CUDA postprocessing.",
        ));
    }

    let t0 = Instant::now();
    let baseline = if req.rows == 1 || req.cols == 1 {
        rust_als_1d(
            &req.values,
            req.lambda,
            req.p_asymmetry,
            req.n_iterations.max(1),
        )
    } else {
        rust_als_2d(
            &req.values,
            req.rows,
            req.cols,
            req.lambda,
            req.p_asymmetry,
            req.n_iterations.max(1),
        )
    };
    let corrected: Vec<f64> = req
        .values
        .iter()
        .zip(baseline.iter())
        .map(|(&y, &b)| y - b)
        .collect();
    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
    Ok(AlsBaselineResponse {
        baseline,
        corrected,
        shape: [req.rows, req.cols],
        compute_telemetry: PostprocessComputeTelemetry {
            requested_device: device_policy_label(req.compute_device).to_string(),
            resolved_device: Some("cpu".to_string()),
            executed_mode: "cpu".to_string(),
            backend_label: if req.rows == 1 || req.cols == 1 {
                "rust_als_pentadiagonal_1d".to_string()
            } else {
                "rust_als_jacobi_pcg_2d".to_string()
            },
            precision: Some("f64".to_string()),
            fallback_reason: (req.compute_device == TrajectoryComputeDevice::Auto)
                .then(|| "native_postprocess_unlinked".to_string()),
            estimated_vram_bytes: 0,
            free_vram_bytes: 0,
            usable_vram_bytes: 0,
            tile_count: 1,
            elapsed_ms,
        },
    })
}

/// Exact O(N) symmetric pentadiagonal Cholesky ALS for 1D spectra.
pub fn rust_als_1d(y: &[f64], lambda: f64, p_asym: f64, n_iter: u32) -> Vec<f64> {
    let n = y.len();
    if n < 3 {
        return y.to_vec();
    }
    let mut w = vec![1.0f64; n];
    let mut z = y.to_vec();
    let mut d0 = vec![0.0f64; n];
    let mut d1 = vec![0.0f64; n];
    let mut d2 = vec![0.0f64; n];
    let mut rhs = vec![0.0f64; n];

    for _ in 0..n_iter {
        d0.fill(0.0);
        d1.fill(0.0);
        d2.fill(0.0);
        for i in 0..n {
            d0[i] = w[i];
            rhs[i] = w[i] * y[i];
        }
        for i in 0..(n - 2) {
            d0[i] += lambda;
            d0[i + 1] += 4.0 * lambda;
            d0[i + 2] += lambda;
            d1[i] -= 2.0 * lambda;
            d1[i + 1] -= 2.0 * lambda;
            d2[i] += lambda;
        }
        // LDL^T banded Cholesky factorization (bandwidth 2)
        let mut l1 = vec![0.0f64; n];
        let mut l2 = vec![0.0f64; n];
        let mut diag = vec![0.0f64; n];
        for i in 0..n {
            let mut sum = d0[i];
            if i >= 1 {
                sum -= l1[i - 1] * l1[i - 1] * diag[i - 1];
            }
            if i >= 2 {
                sum -= l2[i - 2] * l2[i - 2] * diag[i - 2];
            }
            diag[i] = sum.max(1.0e-30);
            if i + 1 < n {
                let mut s1 = d1[i];
                if i >= 1 {
                    s1 -= l1[i - 1] * l2[i - 1] * diag[i - 1];
                }
                l1[i] = s1 / diag[i];
            }
            if i + 2 < n {
                l2[i] = d2[i] / diag[i];
            }
        }
        // Forward substitution
        let mut tmp = vec![0.0f64; n];
        for i in 0..n {
            let mut v = rhs[i];
            if i >= 1 {
                v -= l1[i - 1] * tmp[i - 1];
            }
            if i >= 2 {
                v -= l2[i - 2] * tmp[i - 2];
            }
            tmp[i] = v;
        }
        for i in 0..n {
            tmp[i] /= diag[i];
        }
        // Backward substitution
        for i in (0..n).rev() {
            let mut v = tmp[i];
            if i + 1 < n {
                v -= l1[i] * z[i + 1];
            }
            if i + 2 < n {
                v -= l2[i] * z[i + 2];
            }
            z[i] = v;
        }
        for i in 0..n {
            w[i] = if y[i] > z[i] { p_asym } else { 1.0 - p_asym };
        }
    }
    z
}

fn rust_als_2d(
    input: &[f64],
    rows: usize,
    cols: usize,
    lambda: f64,
    p_asym: f64,
    n_iter: u32,
) -> Vec<f64> {
    let n = rows * cols;
    let mut w = vec![1.0f64; n];
    let mut z = input.to_vec();
    let mut rhs = vec![0.0f64; n];
    let mut diag = vec![0.0f64; n];
    let mut r = vec![0.0f64; n];
    let mut inv_d_r = vec![0.0f64; n];
    let mut p = vec![0.0f64; n];
    let mut ap = vec![0.0f64; n];

    let apply_a = |w_ref: &[f64], v: &[f64], out: &mut [f64]| {
        for row in 0..rows {
            for col in 0..cols {
                let idx = row * cols + col;
                let mut acc = w_ref[idx] * v[idx];
                if col > 0 {
                    acc += lambda * (v[idx] - v[idx - 1]);
                }
                if col + 1 < cols {
                    acc += lambda * (v[idx] - v[idx + 1]);
                }
                if row > 0 {
                    acc += lambda * (v[idx] - v[idx - cols]);
                }
                if row + 1 < rows {
                    acc += lambda * (v[idx] - v[idx + cols]);
                }
                out[idx] = acc;
            }
        }
    };

    for _ in 0..n_iter {
        for row in 0..rows {
            for col in 0..cols {
                let idx = row * cols + col;
                let deg = (col > 0) as u8 as f64
                    + (col + 1 < cols) as u8 as f64
                    + (row > 0) as u8 as f64
                    + (row + 1 < rows) as u8 as f64;
                diag[idx] = (w[idx] + lambda * deg).max(1.0e-30);
                rhs[idx] = w[idx] * input[idx];
            }
        }
        apply_a(&w, &z, &mut ap);
        let mut rhs_norm2 = 0.0f64;
        let mut rz = 0.0f64;
        for i in 0..n {
            r[i] = rhs[i] - ap[i];
            inv_d_r[i] = r[i] / diag[i];
            p[i] = inv_d_r[i];
            rz += r[i] * inv_d_r[i];
            rhs_norm2 += rhs[i] * rhs[i];
        }
        let tol2 = 1.0e-16 * rhs_norm2.max(1.0);
        let max_cg = (rows + cols).clamp(64, 500);
        for _ in 0..max_cg {
            let r_norm2: f64 = r.iter().map(|&v| v * v).sum();
            if r_norm2 <= tol2 {
                break;
            }
            apply_a(&w, &p, &mut ap);
            let p_ap: f64 = p.iter().zip(ap.iter()).map(|(&a, &b)| a * b).sum();
            if p_ap <= 1.0e-30 {
                break;
            }
            let alpha = rz / p_ap;
            let mut rz_next = 0.0f64;
            for i in 0..n {
                z[i] += alpha * p[i];
                r[i] -= alpha * ap[i];
                inv_d_r[i] = r[i] / diag[i];
                rz_next += r[i] * inv_d_r[i];
            }
            let beta = rz_next / rz.max(1.0e-30);
            for i in 0..n {
                p[i] = inv_d_r[i] + beta * p[i];
            }
            rz = rz_next;
        }
        for i in 0..n {
            w[i] = if input[i] > z[i] {
                p_asym
            } else {
                1.0 - p_asym
            };
        }
    }
    z
}
