//! Validation and JSON encoding for a single strict nonlinear FEM CUDA call.

use super::ffi;
use crate::types::RunError;
use serde_json::{json, Value};
use std::mem::size_of;

fn invalid(message: impl Into<String>) -> RunError {
    RunError {
        message: format!(
            "invalid native FEM GPU execution receipt: {}",
            message.into()
        ),
    }
}

/// Proof token created only after the native GPU receipt passes strict checks.
#[must_use]
pub(crate) struct ValidatedGpuExecution {
    value: Value,
}

impl ValidatedGpuExecution {
    fn into_json(self) -> Value {
        self.value
    }
}

pub(crate) fn validate_execution(
    receipt: &ffi::fullmag_fem_nonlinear_gpu_receipt_v1,
    requested_device: &str,
    requested_precision: &str,
    requested_mode: &str,
    executor: &str,
    minimum_linear_solve_count: u64,
) -> Result<ValidatedGpuExecution, RunError> {
    if requested_device != "gpu" || requested_precision != "double" || requested_mode != "strict" {
        return Err(invalid(
            "the GPU lane requires an authored strict FP64 request",
        ));
    }
    if receipt.abi_version != ffi::FULLMAG_FEM_NONLINEAR_GPU_RECEIPT_ABI_V1
        || receipt.struct_size as usize != size_of::<ffi::fullmag_fem_nonlinear_gpu_receipt_v1>()
        || receipt.precision != ffi::fullmag_fem_precision::FULLMAG_FEM_PRECISION_DOUBLE as u32
        || receipt.device_ordinal < 0
        || receipt.compute_major == 0
        || receipt.device_uuid == [0; 16]
        || receipt.kernel_count == 0
        || receipt.fallback_count != 0
        || receipt.linear_solve_count < minimum_linear_solve_count
        || [
            receipt.preparation_seconds,
            receipt.assembly_seconds,
            receipt.iteration_seconds,
            receipt.linear_solve_seconds,
            receipt.total_seconds,
        ]
        .iter()
        .any(|value| !value.is_finite() || *value < 0.0)
        || receipt.total_seconds <= 0.0
    {
        return Err(invalid(
            "fields do not attest a strict FP64 device execution",
        ));
    }
    if executor.trim().is_empty() {
        return Err(invalid("executor ID is empty"));
    }
    let device_uuid = receipt
        .device_uuid
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    let (linear_solver, linear_solver_execution) = match executor {
        "mfem_cuda_conservative_orbit_hbm_v1" => {
            ("cusolverDnDgetrf_getrs", "cuda")
        }
        "mfem_cuda_fourier_hill_v1" => {
            ("cusolverDnXgeev", "cuda_with_host_workspace")
        }
        _ => return Err(invalid(format!("unsupported GPU executor ID {executor:?}"))),
    };
    let receipt_json = json!({
        "abi_version": receipt.abi_version,
        "struct_size": receipt.struct_size,
        "precision": "double",
        "compute_major": receipt.compute_major,
        "compute_minor": receipt.compute_minor,
        "device_ordinal": receipt.device_ordinal,
        "device_uuid": device_uuid,
        "kernel_count": receipt.kernel_count,
        "linear_solve_count": receipt.linear_solve_count,
        "h2d_bytes": receipt.h2d_bytes,
        "d2h_bytes": receipt.d2h_bytes,
        "peak_workspace_bytes": receipt.peak_workspace_bytes,
        "fallback_count": receipt.fallback_count,
        "preparation_seconds": receipt.preparation_seconds,
        "assembly_seconds": receipt.assembly_seconds,
        "iteration_seconds": receipt.iteration_seconds,
        "linear_solve_seconds": receipt.linear_solve_seconds,
        "total_seconds": receipt.total_seconds,
    });
    Ok(ValidatedGpuExecution {
        value: json!({
            "requested_execution": {
                "device": requested_device,
                "precision": requested_precision,
                "mode": requested_mode,
            },
            "resolved_execution": {
                "backend": "fem",
                "device": "gpu",
                "precision": "double",
                "executor": executor,
                "linear_solver": linear_solver,
                "linear_solver_execution": linear_solver_execution,
                "host_solver_fallback": false,
                "device_ordinal": receipt.device_ordinal,
                "compute_capability": [receipt.compute_major, receipt.compute_minor],
                "device_uuid": device_uuid,
                "fallback": null,
            },
            "receipt": receipt_json,
        }),
    })
}

pub(crate) fn execution_json(
    receipt: &ffi::fullmag_fem_nonlinear_gpu_receipt_v1,
    requested_device: &str,
    requested_precision: &str,
    requested_mode: &str,
    executor: &str,
    minimum_linear_solve_count: u64,
) -> Result<Value, RunError> {
    validate_execution(
        receipt,
        requested_device,
        requested_precision,
        requested_mode,
        executor,
        minimum_linear_solve_count,
    )
    .map(ValidatedGpuExecution::into_json)
}

#[cfg(test)]
mod tests {
    use super::execution_json;
    use crate::native_fem::ffi;

    fn receipt() -> ffi::fullmag_fem_nonlinear_gpu_receipt_v1 {
        ffi::fullmag_fem_nonlinear_gpu_receipt_v1 {
            abi_version: ffi::FULLMAG_FEM_NONLINEAR_GPU_RECEIPT_ABI_V1,
            struct_size: std::mem::size_of::<ffi::fullmag_fem_nonlinear_gpu_receipt_v1>() as u32,
            precision: ffi::fullmag_fem_precision::FULLMAG_FEM_PRECISION_DOUBLE as u32,
            compute_major: 8,
            compute_minor: 6,
            device_ordinal: 0,
            device_uuid: [1; 16],
            kernel_count: 1,
            linear_solve_count: 0,
            h2d_bytes: 0,
            d2h_bytes: 0,
            peak_workspace_bytes: 0,
            fallback_count: 0,
            preparation_seconds: 0.0,
            assembly_seconds: 0.0,
            iteration_seconds: 0.001,
            linear_solve_seconds: 0.0,
            total_seconds: 0.001,
        }
    }

    #[test]
    fn serializes_an_attested_gpu_call_and_rejects_missing_device_work() {
        let value = execution_json(
            &receipt(),
            "gpu",
            "double",
            "strict",
            "mfem_cuda_conservative_orbit_hbm_v1",
            0,
        )
        .unwrap();
        assert_eq!(value["requested_execution"]["device"], "gpu");
        assert_eq!(
            value["resolved_execution"]["compute_capability"],
            serde_json::json!([8, 6])
        );
        assert_eq!(
            value["receipt"]["device_uuid"],
            "01010101010101010101010101010101"
        );
        assert_eq!(
            value["resolved_execution"]["linear_solver"],
            "cusolverDnDgetrf_getrs"
        );
        assert_eq!(value["resolved_execution"]["linear_solver_execution"], "cuda");

        let mut bad = receipt();
        bad.kernel_count = 0;
        assert!(execution_json(&bad, "gpu", "double", "strict", "executor", 0).is_err());
    }

    #[test]
    fn rejects_non_strict_requests_and_hill_receipts_without_linear_solves() {
        let valid = receipt();
        assert!(execution_json(&valid, "gpu", "double", "extended", "executor", 0).is_err());
        assert!(execution_json(&valid, "gpu", "double", "strict", "executor", 2).is_err());
    }
}
