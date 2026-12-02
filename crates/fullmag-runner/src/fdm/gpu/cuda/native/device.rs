use super::{ffi, NativeFdmBackend};
use crate::types::{CudaWaitModeProvenance, FdmGpuExecutionReceipt, RunError};
use std::ffi::CStr;

/// Parsed device info.
#[derive(Debug, Clone)]
pub(crate) struct DeviceInfo {
    pub name: String,
    pub compute_capability: String,
    pub driver_version: i32,
    pub runtime_version: i32,
}

impl NativeFdmBackend {
    pub(crate) fn cuda_wait_mode_provenance(
        &self,
    ) -> Result<CudaWaitModeProvenance, RunError> {
        let mut native = ffi::fullmag_cuda_wait_mode_provenance_v1 {
            abi_version: ffi::FULLMAG_CUDA_WAIT_MODE_PROVENANCE_ABI_V1,
            struct_size: std::mem::size_of::<ffi::fullmag_cuda_wait_mode_provenance_v1>() as u32,
            requested_mode: 0,
            resolution: 0,
            effective_mode: 0,
            effective_schedule_flags: 0,
        };
        let status = unsafe {
            ffi::fullmag_fdm_backend_get_cuda_wait_mode_provenance_v1(
                self.handle as *mut _,
                &mut native,
            )
        };
        if status != ffi::FULLMAG_FDM_OK {
            return Err(self.last_error_or("FDM CUDA wait-mode provenance query failed"));
        }
        if native.abi_version != ffi::FULLMAG_CUDA_WAIT_MODE_PROVENANCE_ABI_V1
            || native.struct_size
                != std::mem::size_of::<ffi::fullmag_cuda_wait_mode_provenance_v1>() as u32
        {
            return Err(RunError {
                message: "native FDM CUDA wait-mode provenance ABI mismatch".to_string(),
            });
        }
        CudaWaitModeProvenance::from_native_codes(
            native.requested_mode,
            native.resolution,
            native.effective_mode,
            native.effective_schedule_flags,
        )
        .map_err(|error| RunError {
            message: format!("invalid native FDM CUDA wait-mode provenance: {error}"),
        })
    }

    /// Query device info.
    pub fn device_info(&self) -> Result<DeviceInfo, RunError> {
        let mut info = ffi::fullmag_fdm_device_info {
            name: [0; 128],
            compute_capability_major: 0,
            compute_capability_minor: 0,
            driver_version: 0,
            runtime_version: 0,
        };

        let rc =
            unsafe { ffi::fullmag_fdm_backend_get_device_info(self.handle as *mut _, &mut info) };
        if rc != ffi::FULLMAG_FDM_OK {
            return Err(self.last_error_or("get_device_info failed"));
        }

        let name = unsafe { CStr::from_ptr(info.name.as_ptr()) }
            .to_string_lossy()
            .to_string();

        Ok(DeviceInfo {
            name,
            compute_capability: format!(
                "{}.{}",
                info.compute_capability_major, info.compute_capability_minor
            ),
            driver_version: info.driver_version,
            runtime_version: info.runtime_version,
        })
    }

    pub(crate) fn execution_receipt(
        &self,
        requested_device: &str,
        requested_mode: fullmag_ir::ExecutionMode,
    ) -> Result<FdmGpuExecutionReceipt, RunError> {
        let device = self.device_info()?;
        super::residency::query_execution_receipt(
            self,
            requested_device,
            requested_mode,
            &device.name,
        )
    }
}
