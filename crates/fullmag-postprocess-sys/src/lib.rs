#![allow(non_camel_case_types)]

use std::ffi::CStr;
use std::os::raw::c_char;

pub const FULLMAG_PP_OK: i32 = 0;
pub const FULLMAG_PP_ERR_INVALID_ARG: i32 = 1;
pub const FULLMAG_PP_ERR_OUT_OF_MEMORY: i32 = 2;
pub const FULLMAG_PP_ERR_VRAM_EXCEEDED: i32 = 3;
pub const FULLMAG_PP_ERR_CUDA_UNAVAILABLE: i32 = 4;
pub const FULLMAG_PP_ERR_CUDA_RUNTIME: i32 = 5;
pub const FULLMAG_PP_ERR_INTERNAL: i32 = 6;

pub const FULLMAG_PP_DEVICE_AUTO: u32 = 0;
pub const FULLMAG_PP_DEVICE_GPU: u32 = 1;
pub const FULLMAG_PP_DEVICE_CPU: u32 = 2;

pub const FULLMAG_PP_EXEC_CPU: u32 = 0;
pub const FULLMAG_PP_EXEC_GPU_FULL: u32 = 1;
pub const FULLMAG_PP_EXEC_GPU_TILED: u32 = 2;

pub const FULLMAG_PP_BASELINE_RAW: u32 = 0;
pub const FULLMAG_PP_BASELINE_INITIAL: u32 = 1;
pub const FULLMAG_PP_BASELINE_MEAN: u32 = 2;
pub const FULLMAG_PP_BASELINE_INITIAL_AND_MEAN: u32 = 3;
pub const FULLMAG_PP_BASELINE_REFERENCE_M0: u32 = 4;

pub const FULLMAG_PP_DETREND_NONE: u32 = 0;
pub const FULLMAG_PP_DETREND_MEAN: u32 = 1;
pub const FULLMAG_PP_DETREND_LINEAR: u32 = 2;

pub const FULLMAG_PP_WINDOW_RECT: u32 = 0;
pub const FULLMAG_PP_WINDOW_HANN: u32 = 1;
pub const FULLMAG_PP_WINDOW_HAMMING: u32 = 2;
pub const FULLMAG_PP_WINDOW_BLACKMAN_HARRIS: u32 = 3;
pub const FULLMAG_PP_WINDOW_KAISER: u32 = 4;
pub const FULLMAG_PP_WINDOW_TUKEY: u32 = 5;
pub const FULLMAG_PP_WINDOW_FLATTOP: u32 = 6;

pub const FULLMAG_PP_FFT_COHERENT_MEAN: u32 = 1;
pub const FULLMAG_PP_FFT_INCOHERENT_POWER: u32 = 2;

pub const FULLMAG_PP_ORTH_COHERENT_MAGNETIZATION: u32 = 0;
pub const FULLMAG_PP_ORTH_INCOHERENT_POWER: u32 = 1;

pub const FULLMAG_PP_FOLD_SUM: u32 = 0;
pub const FULLMAG_PP_FOLD_MAX: u32 = 1;

pub const FULLMAG_PP_COMP_MX: u32 = 1 << 0;
pub const FULLMAG_PP_COMP_MY: u32 = 1 << 1;
pub const FULLMAG_PP_COMP_MZ: u32 = 1 << 2;
pub const FULLMAG_PP_COMP_TRANSVERSE: u32 = 1 << 3;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_pp_device_info_v1 {
    pub has_cuda: u32,
    pub has_cufft: u32,
    pub has_cublas: u32,
    pub has_cudss: u32,
    pub has_mkl_dfti: u32,
    pub has_openmp: u32,
    pub cpu_threads: u32,
    pub cuda_device_count: u32,
    pub total_vram_bytes: u64,
    pub free_vram_bytes: u64,
    pub device_name: [c_char; 128],
}

impl Default for fullmag_pp_device_info_v1 {
    fn default() -> Self {
        Self {
            has_cuda: 0,
            has_cufft: 0,
            has_cublas: 0,
            has_cudss: 0,
            has_mkl_dfti: 0,
            has_openmp: 0,
            cpu_threads: 1,
            cuda_device_count: 0,
            total_vram_bytes: 0,
            free_vram_bytes: 0,
            device_name: [0; 128],
        }
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_pp_telemetry_v1 {
    pub requested_policy: u32,
    pub executed_mode: u32,
    pub used_mkl_dfti: u32,
    pub tile_count: u32,
    pub estimated_vram_bytes: u64,
    pub free_vram_bytes: u64,
    pub usable_vram_bytes: u64,
    pub elapsed_ms: f64,
    pub fallback_reason: [c_char; 128],
    pub backend_label: [c_char; 64],
}

impl Default for fullmag_pp_telemetry_v1 {
    fn default() -> Self {
        Self {
            requested_policy: 0,
            executed_mode: 0,
            used_mkl_dfti: 0,
            tile_count: 0,
            estimated_vram_bytes: 0,
            free_vram_bytes: 0,
            usable_vram_bytes: 0,
            elapsed_ms: 0.0,
            fallback_reason: [0; 128],
            backend_label: [0; 64],
        }
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct fullmag_pp_slice_grid_v1 {
    pub nt: u64,
    pub nz: u64,
    pub ny: u64,
    pub nx: u64,
    pub nc: u64,
    pub dt_s: f64,
    pub dx_m: f64,
    pub dy_m: f64,
    pub dz_m: f64,
    pub stride_t: u64,
    pub stride_z: u64,
    pub stride_y: u64,
    pub stride_x: u64,
    pub downsample_z: u64,
    pub downsample_y: u64,
    pub downsample_x: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct fullmag_pp_preprocess_v1 {
    pub component_mask: u32,
    pub baseline_mode: u32,
    pub detrend_mode: u32,
    pub window_kind: u32,
    pub window_param: f64,
    pub remove_dc_bin: u32,
    pub zero_pad_factor: u32,
    pub explicit_n_fft: u64,
    pub f_min_hz: f64,
    pub f_max_hz: f64,
    pub e1: [f64; 3],
    pub e2: [f64; 3],
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_pp_temporal_fft_req_v1 {
    pub grid: fullmag_pp_slice_grid_v1,
    pub pre: fullmag_pp_preprocess_v1,
    pub fft_method: u32,
    pub device_policy: u32,
    pub vram_budget_override_bytes: u64,
    pub data: *const f64,
    pub reference_m0: *const f64,
    pub active_mask: *const u8,
    pub focus_freqs_hz: *const f64,
    pub n_focus: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_pp_temporal_fft_out_v1 {
    pub nt_eff: u64,
    pub nz_eff: u64,
    pub ny_eff: u64,
    pub nx_eff: u64,
    pub n_fft: u64,
    pub n_freq: u64,
    pub n_out_components: u64,
    pub dt_eff_s: f64,
    pub dx_eff_m: f64,
    pub dy_eff_m: f64,
    pub dz_eff_m: f64,
    pub frequencies_hz: *mut f64,
    pub psd: *mut f64,
    pub power_spectrum: *mut f64,
    pub amplitude_spectrum: *mut f64,
    pub chi_real: *mut f64,
    pub chi_imag: *mut f64,
    pub modes_re: *mut f64,
    pub modes_im: *mut f64,
    pub telemetry: fullmag_pp_telemetry_v1,
}

impl Default for fullmag_pp_temporal_fft_out_v1 {
    fn default() -> Self {
        Self {
            nt_eff: 0,
            nz_eff: 0,
            ny_eff: 0,
            nx_eff: 0,
            n_fft: 0,
            n_freq: 0,
            n_out_components: 0,
            dt_eff_s: 0.0,
            dx_eff_m: 0.0,
            dy_eff_m: 0.0,
            dz_eff_m: 0.0,
            frequencies_hz: std::ptr::null_mut(),
            psd: std::ptr::null_mut(),
            power_spectrum: std::ptr::null_mut(),
            amplitude_spectrum: std::ptr::null_mut(),
            chi_real: std::ptr::null_mut(),
            chi_imag: std::ptr::null_mut(),
            modes_re: std::ptr::null_mut(),
            modes_im: std::ptr::null_mut(),
            telemetry: fullmag_pp_telemetry_v1::default(),
        }
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_pp_dispersion_req_v1 {
    pub grid: fullmag_pp_slice_grid_v1,
    pub pre: fullmag_pp_preprocess_v1,
    pub dim_mode: u32,
    pub axis_angle_deg: f64,
    pub space_window_kind: u32,
    pub space_window_param: f64,
    pub k_zero_pad_factor: u32,
    pub orth_avg_mode: u32,
    pub fold_period_m: f64,
    pub fold_agg: u32,
    pub focus_freq_hz: f64,
    pub device_policy: u32,
    pub vram_budget_override_bytes: u64,
    pub data: *const f64,
    pub reference_m0: *const f64,
    pub active_mask: *const u8,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_pp_dispersion_out_v1 {
    pub nt_eff: u64,
    pub nz_eff: u64,
    pub ny_eff: u64,
    pub nx_eff: u64,
    pub n_fft: u64,
    pub n_freq: u64,
    pub nk1: u64,
    pub nk2: u64,
    pub dt_eff_s: f64,
    pub dx_eff_m: f64,
    pub dy_eff_m: f64,
    pub dz_eff_m: f64,
    pub frequencies_hz: *mut f64,
    pub psd: *mut f64,
    pub k1_axis_rad_per_m: *mut f64,
    pub k2_axis_rad_per_m: *mut f64,
    pub heatmap_2d: *mut f64,
    pub ridge_freq_hz: *mut f64,
    pub cube_s_kf: *mut f64,
    pub folded_nk: u64,
    pub folded_k_axis: *mut f64,
    pub folded_heatmap: *mut f64,
    pub telemetry: fullmag_pp_telemetry_v1,
}

impl Default for fullmag_pp_dispersion_out_v1 {
    fn default() -> Self {
        Self {
            nt_eff: 0,
            nz_eff: 0,
            ny_eff: 0,
            nx_eff: 0,
            n_fft: 0,
            n_freq: 0,
            nk1: 0,
            nk2: 0,
            dt_eff_s: 0.0,
            dx_eff_m: 0.0,
            dy_eff_m: 0.0,
            dz_eff_m: 0.0,
            frequencies_hz: std::ptr::null_mut(),
            psd: std::ptr::null_mut(),
            k1_axis_rad_per_m: std::ptr::null_mut(),
            k2_axis_rad_per_m: std::ptr::null_mut(),
            heatmap_2d: std::ptr::null_mut(),
            ridge_freq_hz: std::ptr::null_mut(),
            cube_s_kf: std::ptr::null_mut(),
            folded_nk: 0,
            folded_k_axis: std::ptr::null_mut(),
            folded_heatmap: std::ptr::null_mut(),
            telemetry: fullmag_pp_telemetry_v1::default(),
        }
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_pp_fem_dispersion_req_v1 {
    pub n_nodes: u64,
    pub n_freq: u64,
    pub n_k: u64,
    pub n_components: u64,
    pub device_policy: u32,
    pub vram_budget_override_bytes: u64,
    pub positions_m: *const f64,
    pub weights: *const f64,
    pub k_vectors_rad_per_m: *const f64,
    pub spectra_re: *const f64,
    pub spectra_im: *const f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_pp_fem_dispersion_out_v1 {
    pub power_fk: *mut f64,
    pub telemetry: fullmag_pp_telemetry_v1,
}

impl Default for fullmag_pp_fem_dispersion_out_v1 {
    fn default() -> Self {
        Self {
            power_fk: std::ptr::null_mut(),
            telemetry: fullmag_pp_telemetry_v1::default(),
        }
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_pp_als_baseline_req_v1 {
    pub rows: u64,
    pub cols: u64,
    pub lambda: f64,
    pub p_asymmetry: f64,
    pub n_iterations: u32,
    pub device_policy: u32,
    pub vram_budget_override_bytes: u64,
    pub input: *const f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct fullmag_pp_als_baseline_out_v1 {
    pub baseline: *mut f64,
    pub corrected: *mut f64,
    pub telemetry: fullmag_pp_telemetry_v1,
}

impl Default for fullmag_pp_als_baseline_out_v1 {
    fn default() -> Self {
        Self {
            baseline: std::ptr::null_mut(),
            corrected: std::ptr::null_mut(),
            telemetry: fullmag_pp_telemetry_v1::default(),
        }
    }
}

pub fn c_char_buf_to_string(buf: &[c_char]) -> String {
    let nul_pos = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let bytes: Vec<u8> = buf[..nul_pos].iter().map(|&c| c as u8).collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

pub fn err_buf_to_string(buf: &[c_char]) -> String {
    if buf.is_empty() || buf[0] == 0 {
        return String::new();
    }
    unsafe { CStr::from_ptr(buf.as_ptr()) }
        .to_string_lossy()
        .into_owned()
}

pub const fn is_native_linked() -> bool {
    cfg!(fullmag_postprocess_linked)
}

#[cfg(fullmag_postprocess_linked)]
extern "C" {
    pub fn fullmag_pp_device_info(
        out_info: *mut fullmag_pp_device_info_v1,
        err_buf: *mut c_char,
        err_buf_len: usize,
    ) -> i32;

    pub fn fullmag_pp_resolve_effective_dims(
        grid: *const fullmag_pp_slice_grid_v1,
        pre: *const fullmag_pp_preprocess_v1,
        dim_mode: u32,
        axis_angle_deg: f64,
        k_zero_pad_factor: u32,
        out_nt_eff: *mut u64,
        out_nz_eff: *mut u64,
        out_ny_eff: *mut u64,
        out_nx_eff: *mut u64,
        out_n_fft: *mut u64,
        out_n_freq: *mut u64,
        out_nk1: *mut u64,
        out_nk2: *mut u64,
        out_dt_eff: *mut f64,
        out_dx_eff: *mut f64,
        out_dy_eff: *mut f64,
        out_dz_eff: *mut f64,
        err_buf: *mut c_char,
        err_buf_len: usize,
    ) -> i32;

    pub fn fullmag_pp_plan_memory(
        required_full_bytes: u64,
        required_tile_bytes: u64,
        device_policy: u32,
        vram_budget_override_bytes: u64,
        out_plan: *mut fullmag_pp_telemetry_v1,
        err_buf: *mut c_char,
        err_buf_len: usize,
    ) -> i32;

    pub fn fullmag_pp_temporal_fft(
        req: *const fullmag_pp_temporal_fft_req_v1,
        out: *mut fullmag_pp_temporal_fft_out_v1,
        err_buf: *mut c_char,
        err_buf_len: usize,
    ) -> i32;

    pub fn fullmag_pp_dispersion(
        req: *const fullmag_pp_dispersion_req_v1,
        out: *mut fullmag_pp_dispersion_out_v1,
        err_buf: *mut c_char,
        err_buf_len: usize,
    ) -> i32;

    pub fn fullmag_pp_fem_dispersion(
        req: *const fullmag_pp_fem_dispersion_req_v1,
        out: *mut fullmag_pp_fem_dispersion_out_v1,
        err_buf: *mut c_char,
        err_buf_len: usize,
    ) -> i32;

    pub fn fullmag_pp_als_baseline(
        req: *const fullmag_pp_als_baseline_req_v1,
        out: *mut fullmag_pp_als_baseline_out_v1,
        err_buf: *mut c_char,
        err_buf_len: usize,
    ) -> i32;
}

#[cfg(not(fullmag_postprocess_linked))]
pub unsafe fn fullmag_pp_device_info(
    out_info: *mut fullmag_pp_device_info_v1,
    _err_buf: *mut c_char,
    _err_buf_len: usize,
) -> i32 {
    if !out_info.is_null() {
        *out_info = fullmag_pp_device_info_v1::default();
        (*out_info).cpu_threads = std::thread::available_parallelism()
            .map(|n| n.get() as u32)
            .unwrap_or(1);
    }
    FULLMAG_PP_ERR_CUDA_UNAVAILABLE
}

#[cfg(not(fullmag_postprocess_linked))]
#[allow(clippy::too_many_arguments)]
pub unsafe fn fullmag_pp_resolve_effective_dims(
    _grid: *const fullmag_pp_slice_grid_v1,
    _pre: *const fullmag_pp_preprocess_v1,
    _dim_mode: u32,
    _axis_angle_deg: f64,
    _k_zero_pad_factor: u32,
    _out_nt_eff: *mut u64,
    _out_nz_eff: *mut u64,
    _out_ny_eff: *mut u64,
    _out_nx_eff: *mut u64,
    _out_n_fft: *mut u64,
    _out_n_freq: *mut u64,
    _out_nk1: *mut u64,
    _out_nk2: *mut u64,
    _out_dt_eff: *mut f64,
    _out_dx_eff: *mut f64,
    _out_dy_eff: *mut f64,
    _out_dz_eff: *mut f64,
    _err_buf: *mut c_char,
    _err_buf_len: usize,
) -> i32 {
    FULLMAG_PP_ERR_CUDA_UNAVAILABLE
}

#[cfg(not(fullmag_postprocess_linked))]
pub unsafe fn fullmag_pp_plan_memory(
    _required_full_bytes: u64,
    _required_tile_bytes: u64,
    _device_policy: u32,
    _vram_budget_override_bytes: u64,
    _out_plan: *mut fullmag_pp_telemetry_v1,
    _err_buf: *mut c_char,
    _err_buf_len: usize,
) -> i32 {
    FULLMAG_PP_ERR_CUDA_UNAVAILABLE
}

#[cfg(not(fullmag_postprocess_linked))]
pub unsafe fn fullmag_pp_temporal_fft(
    _req: *const fullmag_pp_temporal_fft_req_v1,
    _out: *mut fullmag_pp_temporal_fft_out_v1,
    _err_buf: *mut c_char,
    _err_buf_len: usize,
) -> i32 {
    FULLMAG_PP_ERR_CUDA_UNAVAILABLE
}

#[cfg(not(fullmag_postprocess_linked))]
pub unsafe fn fullmag_pp_dispersion(
    _req: *const fullmag_pp_dispersion_req_v1,
    _out: *mut fullmag_pp_dispersion_out_v1,
    _err_buf: *mut c_char,
    _err_buf_len: usize,
) -> i32 {
    FULLMAG_PP_ERR_CUDA_UNAVAILABLE
}

#[cfg(not(fullmag_postprocess_linked))]
pub unsafe fn fullmag_pp_fem_dispersion(
    _req: *const fullmag_pp_fem_dispersion_req_v1,
    _out: *mut fullmag_pp_fem_dispersion_out_v1,
    _err_buf: *mut c_char,
    _err_buf_len: usize,
) -> i32 {
    FULLMAG_PP_ERR_CUDA_UNAVAILABLE
}

#[cfg(not(fullmag_postprocess_linked))]
pub unsafe fn fullmag_pp_als_baseline(
    _req: *const fullmag_pp_als_baseline_req_v1,
    _out: *mut fullmag_pp_als_baseline_out_v1,
    _err_buf: *mut c_char,
    _err_buf_len: usize,
) -> i32 {
    FULLMAG_PP_ERR_CUDA_UNAVAILABLE
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_ffi_smoke_when_linked() {
        let mut info = fullmag_pp_device_info_v1::default();
        let mut err = [0 as c_char; 256];
        let st = unsafe { fullmag_pp_device_info(&mut info, err.as_mut_ptr(), err.len()) };
        if is_native_linked() {
            assert_eq!(st, FULLMAG_PP_OK, "device_info failed: {}", err_buf_to_string(&err));
            assert!(info.cpu_threads >= 1);
            let name = c_char_buf_to_string(&info.device_name);
            assert!(!name.is_empty());

            // Run a small temporal FFT through FFI (AUTO policy) to prove full ABI layout parity!
            let nt = 64usize;
            let dt = 10.0e-12f64;
            let f0 = 6.0 / (nt as f64 * dt);
            let mut data = vec![0.0f64; nt * 4 * 3];
            for t in 0..nt {
                let v = (2.0 * std::f64::consts::PI * f0 * (t as f64) * dt).cos();
                for c in 0..4 {
                    data[(t * 4 + c) * 3 + 2] = v;
                }
            }
            let req = fullmag_pp_temporal_fft_req_v1 {
                grid: fullmag_pp_slice_grid_v1 {
                    nt: nt as u64,
                    nz: 1,
                    ny: 2,
                    nx: 2,
                    nc: 3,
                    dt_s: dt,
                    dx_m: 5.0e-9,
                    dy_m: 5.0e-9,
                    dz_m: 5.0e-9,
                    stride_t: 1,
                    stride_z: 1,
                    stride_y: 1,
                    stride_x: 1,
                    downsample_z: 0,
                    downsample_y: 0,
                    downsample_x: 0,
                },
                pre: fullmag_pp_preprocess_v1 {
                    component_mask: FULLMAG_PP_COMP_MZ,
                    baseline_mode: FULLMAG_PP_BASELINE_MEAN,
                    detrend_mode: FULLMAG_PP_DETREND_NONE,
                    window_kind: FULLMAG_PP_WINDOW_RECT,
                    window_param: 0.0,
                    remove_dc_bin: 1,
                    zero_pad_factor: 1,
                    explicit_n_fft: 0,
                    f_min_hz: 0.0,
                    f_max_hz: 0.0,
                    e1: [0.0; 3],
                    e2: [0.0; 3],
                },
                fft_method: FULLMAG_PP_FFT_INCOHERENT_POWER,
                device_policy: FULLMAG_PP_DEVICE_AUTO,
                vram_budget_override_bytes: 0,
                data: data.as_ptr(),
                reference_m0: std::ptr::null(),
                active_mask: std::ptr::null(),
                focus_freqs_hz: std::ptr::null(),
                n_focus: 0,
            };
            let n_freq = nt / 2 + 1;
            let mut freqs = vec![0.0; n_freq];
            let mut psd = vec![0.0; n_freq];
            let mut out = fullmag_pp_temporal_fft_out_v1 {
                frequencies_hz: freqs.as_mut_ptr(),
                psd: psd.as_mut_ptr(),
                ..Default::default()
            };
            let st2 = unsafe { fullmag_pp_temporal_fft(&req, &mut out, err.as_mut_ptr(), err.len()) };
            assert_eq!(st2, FULLMAG_PP_OK, "temporal_fft failed: {}", err_buf_to_string(&err));
            assert_eq!(out.n_freq as usize, n_freq);
            let peak_bin = psd
                .iter()
                .enumerate()
                .max_by(|a, b| a.1.total_cmp(b.1))
                .map(|(i, _)| i)
                .unwrap();
            assert_eq!(peak_bin, 6);
            assert_eq!(psd[0], 0.0, "remove_dc_bin must zero f=0");
        } else {
            assert_eq!(st, FULLMAG_PP_ERR_CUDA_UNAVAILABLE);
        }
    }
}
