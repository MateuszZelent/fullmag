//! Host spectra and FFT shape admission for the native single-grid CUDA lane.

use super::ffi;
use crate::types::RunError;
use fullmag_engine::{DemagKernelSpectra, FdmDemagBoundary};
use fullmag_fdm_demag::{newell, self_kernel, TensorDemagKernel};
use fullmag_ir::{ExecutionPrecision, FdmPlanIR};
use std::ffi::CStr;
use std::mem::size_of;

const MAX_EXTRA_HOST_SPECTRUM_BYTES: usize = 64 * 1024 * 1024;
const HOST_SPECTRUM_BYTES_PER_FFT_CELL: usize = 6 * 2 * size_of::<f64>();
const MAX_GROWTH_DIVISOR: usize = 20;

fn next_cufft_length(length: usize) -> usize {
    let limit = length + length / MAX_GROWTH_DIVISOR;
    (length..=limit)
        .step_by(2)
        .find(|&candidate| {
            let mut remainder = candidate;
            for factor in [2, 3, 5, 7] {
                while remainder % factor == 0 {
                    remainder /= factor;
                }
            }
            remainder == 1
        })
        .unwrap_or(length)
}

fn preferred_open_fft_shape(cells: [u32; 3]) -> Option<[usize; 3]> {
    if cells.contains(&0) {
        return None;
    }
    let [nx, ny, nz] = cells.map(|count| count as usize);
    let base = [
        nx.checked_mul(2)?,
        ny.checked_mul(2)?,
        if nz == 1 { 1 } else { nz.checked_mul(2)? },
    ];
    let count = |shape: [usize; 3]| shape.into_iter().try_fold(1, usize::checked_mul);
    let base_count = count(base)?;
    let max_cells =
        usize::try_from(fullmag_plan::FDM_GRID_MAX_BYTES / HOST_SPECTRUM_BYTES_PER_FFT_CELL as u64)
            .ok()?;
    if base_count >= max_cells {
        return None;
    }
    let preferred = base.map(next_cufft_length);
    let preferred_count = count(preferred)?;
    let extra_cells = preferred_count - base_count;
    let growth_budget = (base_count / MAX_GROWTH_DIVISOR)
        .min(MAX_EXTRA_HOST_SPECTRUM_BYTES / HOST_SPECTRUM_BYTES_PER_FFT_CELL);
    let [px, py, pz] = preferred;
    let real_stride = count([px + 2, py, pz])?;
    // The CUDA preflight additionally admits the exact cuFFT work area,
    // resident spectra and all other device allocations together.
    if extra_cells == 0
        || extra_cells > growth_budget
        || preferred_count > max_cells
        || real_stride > i32::MAX as usize
    {
        return None;
    }
    Some(preferred)
}

fn open_fft_shape_for_plan(
    plan: &FdmPlanIR,
    boundary: FdmDemagBoundary,
    has_special_layout: bool,
) -> Option<[usize; 3]> {
    if !plan.enable_demag
        || plan.precision != ExecutionPrecision::Double
        || !matches!(boundary, FdmDemagBoundary::Open)
        || has_special_layout
    {
        return None;
    }
    preferred_open_fft_shape(plan.grid.cells)
}

fn flatten_tensor(kernel: TensorDemagKernel) -> DemagKernelSpectra {
    let [px, py, pz] = kernel.fft_shape;
    let flatten = |values: Vec<num_complex::Complex<f64>>| {
        values
            .into_iter()
            .flat_map(|value| [value.re, value.im])
            .collect()
    };
    DemagKernelSpectra {
        px,
        py,
        pz,
        n_xx: flatten(kernel.k_xx),
        n_yy: flatten(kernel.k_yy),
        n_zz: flatten(kernel.k_zz),
        n_xy: flatten(kernel.k_xy),
        n_xz: flatten(kernel.k_xz),
        n_yz: flatten(kernel.k_yz),
    }
}

fn permits_baseline_retry(message: &str) -> bool {
    // The native ABI exposes the budget marker and CUDA/cuFFT error codes
    // through last_error. Code 2 is memory allocation failure in both APIs.
    message.starts_with("fdm_gpu_workspace_oom_preflight:")
        || (message.starts_with("CUDA error in ") && message.ends_with(" (2)"))
        || (message.starts_with("cuFFT error in ") && message.ends_with(": 2"))
        || message == "workspace dependency identity construction exhausted host memory"
}

fn try_preferred_shape<T>(
    preferred: Option<[usize; 3]>,
    mut create: impl FnMut(Option<[usize; 3]>) -> Result<T, RunError>,
) -> Result<T, RunError> {
    match create(preferred) {
        Err(error) if preferred.is_some() && permits_baseline_retry(&error.message) => create(None),
        result => result,
    }
}

pub(super) fn create_single_grid(
    mut descriptor: ffi::fullmag_fdm_plan_desc_v2,
    vdw_ext: Option<&ffi::fullmag_fdm_vdw_thermo_llb_desc_v1>,
    plan: &FdmPlanIR,
    boundary: FdmDemagBoundary,
    centered_periodic_xy_images: Option<[u32; 2]>,
    active_z_span: Option<u32>,
    allow_smooth_fft_padding: bool,
    enable_async_preview_pool: bool,
) -> Result<*mut ffi::fullmag_fdm_backend, RunError> {
    let preferred = open_fft_shape_for_plan(
        plan,
        boundary,
        !allow_smooth_fft_padding
            || centered_periodic_xy_images.is_some()
            || active_z_span.is_some(),
    );
    try_preferred_shape(preferred, |shape| {
        let spectra = build_spectra(
            plan,
            boundary,
            centered_periodic_xy_images,
            active_z_span,
            shape,
        )?;
        if let Some(spectra) = spectra.as_ref() {
            let base = &mut descriptor.base;
            base.demag_kernel_xx_spectrum = spectra.n_xx.as_ptr();
            base.demag_kernel_yy_spectrum = spectra.n_yy.as_ptr();
            base.demag_kernel_zz_spectrum = spectra.n_zz.as_ptr();
            base.demag_kernel_xy_spectrum = spectra.n_xy.as_ptr();
            base.demag_kernel_xz_spectrum = spectra.n_xz.as_ptr();
            base.demag_kernel_yz_spectrum = spectra.n_yz.as_ptr();
            base.demag_kernel_spectrum_len = spectra.n_xx.len() as u64;
            base.demag_fft_nx = spectra.px as u32;
            base.demag_fft_ny = spectra.py as u32;
            base.demag_fft_nz = spectra.pz as u32;
        }
        // All borrowed spectrum pointers are live through native construction.
        // A failed attempt destroys the handle and drops spectra before retrying.
        create_handle(
            &descriptor,
            vdw_ext,
            enable_async_preview_pool,
            plan.time_stage.static_field_probe.is_some(),
        )
    })
}

fn build_spectra(
    plan: &FdmPlanIR,
    boundary: FdmDemagBoundary,
    centered_periodic_xy_images: Option<[u32; 2]>,
    active_z_span: Option<u32>,
    preferred_shape: Option<[usize; 3]>,
) -> Result<Option<DemagKernelSpectra>, RunError> {
    if !plan.enable_demag {
        return Ok(None);
    }
    let [nx, ny, nz] = plan.grid.cells.map(|count| count as usize);
    let [dx, dy, dz] = plan.cell_size;
    let demag_nz = active_z_span.map_or(nz, |span| span as usize);
    let spectra = if let Some(images) = centered_periodic_xy_images {
        let kernel = fullmag_fdm_demag::try_compute_periodic_xy_kernel(
            [nx, ny, nz],
            plan.cell_size,
            0.0,
            images,
        )
        .map_err(|error| RunError {
            message: format!("centered periodic XY Newell kernel: {error}"),
        })?;
        flatten_tensor(kernel)
    } else if let FdmDemagBoundary::PeriodicTruncatedImages { image_counts } = boundary {
        fullmag_engine::try_compute_periodic_newell_kernel_spectra(
            nx,
            ny,
            nz,
            dx,
            dy,
            dz,
            plan.periodicity
                .as_ref()
                .map(|pbc| [pbc.is_periodic(0), pbc.is_periodic(1), pbc.is_periodic(2)])
                .unwrap_or([false; 3]),
            image_counts,
        )
        .map_err(|message| RunError { message })?
    } else if let Some([px, py, pz]) = preferred_shape {
        let real_kernel =
            newell::compute_newell_kernels_with_fft_shape(nx, ny, nz, dx, dy, dz, px, py, pz);
        flatten_tensor(self_kernel::fft_newell_to_kernel(real_kernel, px, py, pz))
    } else if demag_nz == 1 {
        fullmag_engine::compute_newell_kernel_spectra_thin_film_2d(nx, ny, dx, dy, dz)
    } else {
        fullmag_engine::compute_newell_kernel_spectra(nx, ny, demag_nz, dx, dy, dz)
    };
    Ok(Some(spectra))
}

fn create_handle(
    plan_desc_v2: &ffi::fullmag_fdm_plan_desc_v2,
    vdw_ext: Option<&ffi::fullmag_fdm_vdw_thermo_llb_desc_v1>,
    enable_async_preview_pool: bool,
    static_field_probe: bool,
) -> Result<*mut ffi::fullmag_fdm_backend, RunError> {
    let mut handle = std::ptr::null_mut();
    let create_status = unsafe {
        if static_field_probe {
            ffi::fullmag_fdm_backend_create_static_probe_v1_checked(plan_desc_v2, &mut handle)
        } else if let Some(ext) = vdw_ext {
            if enable_async_preview_pool {
                ffi::fullmag_fdm_backend_create_v3_checked(plan_desc_v2, ext, &mut handle)
            } else {
                ffi::fullmag_fdm_backend_create_v3_without_async_preview_checked(
                    plan_desc_v2,
                    ext,
                    &mut handle,
                )
            }
        } else if enable_async_preview_pool {
            ffi::fullmag_fdm_backend_create_time_policy_v2_checked(plan_desc_v2, &mut handle)
        } else {
            ffi::fullmag_fdm_backend_create_time_policy_v2_without_async_preview_checked(
                plan_desc_v2, &mut handle,
            )
        }
    };
    if create_status != ffi::FULLMAG_FDM_OK {
        let message = match create_status {
            ffi::FULLMAG_FDM_ERR_INVALID => "CUDA FDM plan descriptor is invalid",
            ffi::FULLMAG_FDM_ERR_CUDA => "CUDA FDM backend initialization failed",
            ffi::FULLMAG_FDM_ERR_INTERNAL => "CUDA FDM backend initialization failed internally",
            ffi::FULLMAG_FDM_ERR_INTERRUPTED => "CUDA FDM backend initialization was interrupted",
            ffi::FULLMAG_FDM_ERR_DT_MIN_EXHAUSTED => {
                "CUDA FDM backend exhausted dt_min during initialization"
            }
            ffi::FULLMAG_FDM_ERR_ABI => "CUDA FDM plan descriptor ABI mismatch",
            _ => "CUDA FDM backend returned an unknown initialization status",
        };
        return Err(RunError {
            message: format!("{message} (status {create_status})"),
        });
    }
    if handle.is_null() {
        return Err(RunError {
            message: "CUDA FDM backend_create returned null".to_string(),
        });
    }

    // Check for deferred creation errors
    let err = unsafe { ffi::fullmag_fdm_backend_last_error(handle) };
    if !err.is_null() {
        let msg = unsafe { CStr::from_ptr(err) }.to_string_lossy().to_string();
        unsafe { ffi::fullmag_fdm_backend_destroy(handle) };
        return Err(RunError { message: msg });
    }
    Ok(handle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fdm_cuda_fft_padding_selects_even_smooth_lengths_within_growth_budget() {
        assert_eq!(
            preferred_open_fft_shape([509, 509, 1]),
            Some([1024, 1024, 1])
        );
        assert_eq!(
            preferred_open_fft_shape([127, 125, 63]),
            Some([256, 250, 126])
        );
        assert_eq!(preferred_open_fft_shape([512, 504, 1]), None);
        assert_eq!(preferred_open_fft_shape([13, 13, 1]), None);
        assert_eq!(preferred_open_fft_shape([1907, 1907, 2]), None);
        assert_eq!(preferred_open_fft_shape([2039, 2039, 3]), None);
        assert_eq!(preferred_open_fft_shape([u32::MAX, u32::MAX, 1]), None);
        assert_eq!(preferred_open_fft_shape([0, 509, 1]), None);
    }

    #[test]
    fn fdm_cuda_fft_padding_is_scoped_to_open_single_grid_fp64_demag() {
        let mut plan = FdmPlanIR::default();
        plan.grid.cells = [509, 509, 1];
        plan.enable_demag = true;
        plan.precision = ExecutionPrecision::Double;
        assert!(open_fft_shape_for_plan(&plan, FdmDemagBoundary::Open, false).is_some());
        assert!(open_fft_shape_for_plan(&plan, FdmDemagBoundary::Open, true).is_none());
        assert!(open_fft_shape_for_plan(
            &plan,
            FdmDemagBoundary::PeriodicTruncatedImages {
                image_counts: [2, 0, 0]
            },
            false,
        )
        .is_none());
        plan.precision = ExecutionPrecision::Single;
        assert!(open_fft_shape_for_plan(&plan, FdmDemagBoundary::Open, false).is_none());
        plan.precision = ExecutionPrecision::Double;
        plan.enable_demag = false;
        assert!(open_fft_shape_for_plan(&plan, FdmDemagBoundary::Open, false).is_none());
    }

    #[test]
    fn fdm_cuda_fft_padding_retries_only_memory_failure_and_preserves_baseline_error() {
        let preferred = Some([1024, 1024, 1]);
        for reason in [
            "fdm_gpu_workspace_oom_preflight: required_aggregate_workspace_bytes=100",
            "cuFFT error in cufftMakePlanMany(single-grid demag forward, batch=3): 2",
            "CUDA error in cudaMalloc(fft): out of memory (2)",
        ] {
            let mut attempts = Vec::new();
            let result = try_preferred_shape(preferred, |shape| {
                attempts.push(shape);
                match shape {
                    Some(_) => Err(RunError {
                        message: reason.into(),
                    }),
                    None => Ok([1018, 1018, 1]),
                }
            });
            assert_eq!(attempts, [preferred, None]);
            assert_eq!(result.unwrap(), [1018, 1018, 1]);
        }
        let mut attempts = Vec::new();
        let result = try_preferred_shape::<()>(preferred, |shape| {
            attempts.push(shape);
            Err(RunError {
                message: "invalid CUDA descriptor".into(),
            })
        });
        assert_eq!(attempts, [preferred]);
        assert_eq!(result.unwrap_err().message, "invalid CUDA descriptor");

        let result = try_preferred_shape::<()>(preferred, |shape| {
            let message = if shape.is_some() {
                "fdm_gpu_workspace_oom_preflight: preferred allocation rejected"
            } else {
                "fdm_gpu_workspace_oom_preflight: baseline allocation rejected"
            };
            Err(RunError {
                message: message.into(),
            })
        });
        assert_eq!(
            result.unwrap_err().message,
            "fdm_gpu_workspace_oom_preflight: baseline allocation rejected"
        );
    }
}
