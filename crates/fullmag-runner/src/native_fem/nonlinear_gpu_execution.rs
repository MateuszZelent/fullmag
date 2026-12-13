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
    pub(super) fn attests_executor(&self, executor: &str) -> bool {
        self.value["resolved_execution"]["executor"].as_str() == Some(executor)
    }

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
        "mfem_cuda_conservative_orbit_hbm_v1"
        | "mfem_cuda_driven_orbit_hbm_v1"
        | "mfem_cuda_autonomous_orbit_hbm_v1" => ("cusolverDnDgetrf_getrs", "cuda"),
        "mfem_cuda_fourier_hill_v1"
        | "mfem_cuda_periodic_fourier_hill_v1"
        | "mfem_cuda_dc_fourier_hill_v1" => ("cusolverDnXgeev", "cuda_with_host_workspace"),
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

pub(crate) fn attach_poisson_receipt(
    execution: &mut Value,
    receipt: &ffi::fullmag_fem_nonlinear_gpu_poisson_v1,
    expected_solver: u32,
    requested_policy: Option<&fullmag_ir::FemLinearSolverPolicy>,
) -> Result<(), RunError> {
    let bad = || invalid("Poisson receipt does not attest the requested operator solve");
    if receipt.abi_version != ffi::FULLMAG_FEM_NONLINEAR_GPU_POISSON_ABI_V1
        || receipt.struct_size as usize != size_of::<ffi::fullmag_fem_nonlinear_gpu_poisson_v1>()
        || receipt.reserved != 0
        || receipt.solver != expected_solver
    {
        return Err(bad());
    }
    if expected_solver == ffi::FULLMAG_FEM_GPU_POISSON_NONE {
        if receipt.rhs_count != 0
            || receipt.max_relative_residual != 0.0
            || receipt.residual_tolerance != 0.0
        {
            return Err(bad());
        }
    } else if !matches!(expected_solver, 1..=3)
        || receipt.rhs_count == 0
        || !receipt.max_relative_residual.is_finite()
        || receipt.max_relative_residual < 0.0
        || receipt.residual_tolerance != 1.0e-8
        || receipt.max_relative_residual > receipt.residual_tolerance
    {
        return Err(bad());
    }
    let solver = match expected_solver {
        0 => Value::Null,
        1 => json!("cusolverDnDgetrf_getrs"),
        2 => json!("cusolverDnZgetrf_getrs"),
        3 => json!(["cusolverDnDgetrf_getrs", "cusolverDnZgetrf_getrs"]),
        _ => return Err(bad()),
    };
    let requested = execution["requested_execution"]
        .as_object_mut()
        .ok_or_else(bad)?;
    if let Some(policy) = requested_policy {
        requested.insert("demag_solver".into(), json!(policy.solver));
        requested.insert("demag_preconditioner".into(), json!(policy.preconditioner));
        requested.insert("demag_relative_tolerance".into(), json!(policy.rtol));
        requested.insert(
            "demag_has_absolute_tolerance".into(),
            json!(policy.atol.is_some()),
        );
        requested.insert("demag_absolute_tolerance".into(), json!(policy.atol));
        requested.insert("demag_max_iterations".into(), json!(policy.max_iterations));
    }
    let resolved = execution["resolved_execution"]
        .as_object_mut()
        .ok_or_else(bad)?;
    resolved.insert("poisson_solver".into(), solver);
    resolved.insert(
        "poisson_solver_execution".into(),
        json!(if expected_solver == 0 { "none" } else { "cuda" }),
    );
    resolved.insert(
        "poisson_solver_kind".into(),
        json!(if expected_solver == 0 {
            "none"
        } else {
            "dense_direct"
        }),
    );
    resolved.insert(
        "poisson_requested_policy_honored".into(),
        json!(requested_policy.is_none_or(|_| expected_solver == 0)),
    );
    resolved.insert("poisson_rhs_count".into(), json!(receipt.rhs_count));
    resolved.insert(
        "poisson_max_relative_residual".into(),
        json!(receipt.max_relative_residual),
    );
    resolved.insert(
        "poisson_residual_tolerance".into(),
        json!(receipt.residual_tolerance),
    );
    Ok(())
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

/// Bind both records from one v2 call to its admitted source and operator.
/// A nonzero Bloch perturbation uses Z in addition to the real base field.
pub(crate) fn execution_with_poisson(
    requested_device: &str,
    executor: &str,
    receipt: Option<&ffi::fullmag_fem_nonlinear_gpu_receipt_v1>,
    poisson: Option<&ffi::fullmag_fem_nonlinear_gpu_poisson_v1>,
    policy: Option<&fullmag_ir::FemLinearSolverPolicy>,
    bloch_demag: bool,
) -> Result<Option<Value>, RunError> {
    if matches!(requested_device, "auto" | "cpu") {
        return if receipt.is_some() || poisson.is_some() {
            Err(invalid("unexpected GPU records on a CPU stage"))
        } else {
            Ok(None)
        };
    }
    let receipt = receipt.ok_or_else(|| invalid("missing GPU device receipt"))?;
    let poisson = poisson.ok_or_else(|| invalid("missing Poisson diagnostics"))?;
    let eigensolves: u64 = match executor {
        "mfem_cuda_driven_orbit_hbm_v1" | "mfem_cuda_autonomous_orbit_hbm_v1" => 0,
        "mfem_cuda_fourier_hill_v1"
        | "mfem_cuda_periodic_fourier_hill_v1"
        | "mfem_cuda_dc_fourier_hill_v1" => 2,
        _ => return Err(invalid("unsupported GPU v2 executor")),
    };
    let minimum = eigensolves
        .checked_add(poisson.rhs_count)
        .ok_or_else(|| invalid("inconsistent aggregate linear solve count"))?;
    let mut execution = execution_json(
        receipt,
        requested_device,
        "double",
        "strict",
        executor,
        minimum,
    )?;
    let expected = match (policy.is_some(), bloch_demag) {
        (false, false) => ffi::FULLMAG_FEM_GPU_POISSON_NONE,
        (true, false) => ffi::FULLMAG_FEM_GPU_POISSON_DGETRF_GETRS,
        (true, true) if executor == "mfem_cuda_periodic_fourier_hill_v1" => {
            ffi::FULLMAG_FEM_GPU_POISSON_DGETRF_GETRS | ffi::FULLMAG_FEM_GPU_POISSON_ZGETRF_GETRS
        }
        _ => return Err(invalid("Bloch demag requires a periodic Poisson source")),
    };
    attach_poisson_receipt(&mut execution, poisson, expected, policy)?;
    Ok(Some(execution))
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
        assert_eq!(
            value["resolved_execution"]["linear_solver_execution"],
            "cuda"
        );
        let driven = execution_json(
            &receipt(),
            "gpu",
            "double",
            "strict",
            "mfem_cuda_driven_orbit_hbm_v1",
            0,
        )
        .unwrap();
        assert_eq!(
            driven["resolved_execution"]["executor"],
            "mfem_cuda_driven_orbit_hbm_v1"
        );
        assert_eq!(
            driven["resolved_execution"]["linear_solver"],
            "cusolverDnDgetrf_getrs"
        );
        let mut hill = receipt();
        hill.linear_solve_count = 2;
        let periodic = execution_json(
            &hill,
            "gpu",
            "double",
            "strict",
            "mfem_cuda_periodic_fourier_hill_v1",
            2,
        )
        .unwrap();
        assert_eq!(
            periodic["resolved_execution"]["linear_solver"],
            "cusolverDnXgeev"
        );

        let mut bad = receipt();
        bad.kernel_count = 0;
        assert!(execution_json(
            &bad,
            "gpu",
            "double",
            "strict",
            "mfem_cuda_conservative_orbit_hbm_v1",
            0,
        )
        .is_err());
    }

    #[test]
    fn gpu_hill_counts_both_eigensolves_in_addition_to_poisson() {
        let executor = "mfem_cuda_periodic_fourier_hill_v1";
        let policy = fullmag_ir::FemLinearSolverPolicy::default();
        let mut main = receipt();
        let mut poisson = ffi::fullmag_fem_nonlinear_gpu_poisson_v1 {
            abi_version: ffi::FULLMAG_FEM_NONLINEAR_GPU_POISSON_ABI_V1,
            struct_size: std::mem::size_of::<ffi::fullmag_fem_nonlinear_gpu_poisson_v1>() as u32,
            solver: ffi::FULLMAG_FEM_GPU_POISSON_DGETRF_GETRS
                | ffi::FULLMAG_FEM_GPU_POISSON_ZGETRF_GETRS,
            rhs_count: 7,
            residual_tolerance: 1.0e-8,
            ..Default::default()
        };
        let report = |device: &str,
                      m: Option<&ffi::fullmag_fem_nonlinear_gpu_receipt_v1>,
                      p: Option<&ffi::fullmag_fem_nonlinear_gpu_poisson_v1>| {
            super::execution_with_poisson(device, executor, m, p, Some(&policy), true)
        };
        assert!(report("gpu", None, Some(&poisson)).is_err());
        assert!(report("cpu", None, Some(&poisson)).is_err());
        assert!(report("auto", None, None).unwrap().is_none());
        main.linear_solve_count = 8;
        assert!(report("gpu", Some(&main), Some(&poisson)).is_err());
        main.linear_solve_count = 9;
        assert!(report("gpu", Some(&main), None).is_err());
        assert!(report("gpu", Some(&main), Some(&poisson))
            .unwrap()
            .is_some());
        poisson.rhs_count = u64::MAX;
        main.linear_solve_count = u64::MAX;
        assert!(report("gpu", Some(&main), Some(&poisson)).is_err());
    }

    #[test]
    fn autonomous_source_and_dc_hill_receipts_require_their_gpu_work_and_poisson_counts() {
        let none = ffi::fullmag_fem_nonlinear_gpu_poisson_v1 {
            abi_version: ffi::FULLMAG_FEM_NONLINEAR_GPU_POISSON_ABI_V1,
            struct_size: std::mem::size_of::<ffi::fullmag_fem_nonlinear_gpu_poisson_v1>() as u32,
            solver: ffi::FULLMAG_FEM_GPU_POISSON_NONE,
            ..Default::default()
        };
        let mut source = receipt();
        let source_report = super::execution_with_poisson(
            "gpu",
            "mfem_cuda_autonomous_orbit_hbm_v1",
            Some(&source),
            Some(&none),
            None,
            false,
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            source_report["resolved_execution"]["linear_solver"],
            "cusolverDnDgetrf_getrs"
        );
        assert_eq!(
            source_report["resolved_execution"]["poisson_solver"],
            serde_json::Value::Null
        );
        assert_eq!(source_report["resolved_execution"]["poisson_rhs_count"], 0);

        let policy = fullmag_ir::FemLinearSolverPolicy::default();
        let poisson = ffi::fullmag_fem_nonlinear_gpu_poisson_v1 {
            solver: ffi::FULLMAG_FEM_GPU_POISSON_DGETRF_GETRS,
            rhs_count: 7,
            max_relative_residual: 5.0e-9,
            residual_tolerance: 1.0e-8,
            ..none
        };
        source.linear_solve_count = 6;
        assert!(super::execution_with_poisson(
            "gpu",
            "mfem_cuda_autonomous_orbit_hbm_v1",
            Some(&source),
            Some(&poisson),
            Some(&policy),
            false,
        )
        .is_err());
        source.linear_solve_count = 7;
        let source_report = super::execution_with_poisson(
            "gpu",
            "mfem_cuda_autonomous_orbit_hbm_v1",
            Some(&source),
            Some(&poisson),
            Some(&policy),
            false,
        )
        .unwrap()
        .unwrap();
        assert_eq!(source_report["resolved_execution"]["poisson_rhs_count"], 7);

        let mut hill = receipt();
        let decode = |call: &ffi::fullmag_fem_nonlinear_gpu_receipt_v1, demag: bool| {
            super::execution_with_poisson(
                "gpu",
                "mfem_cuda_dc_fourier_hill_v1",
                Some(call),
                Some(if demag { &poisson } else { &none }),
                demag.then_some(&policy),
                false,
            )
        };
        // One eigensolve per band, plus one solve per Poisson right-hand side.
        hill.linear_solve_count = 1;
        assert!(decode(&hill, false).is_err());
        hill.linear_solve_count = 2;
        let plain = decode(&hill, false).unwrap().unwrap();
        assert_eq!(plain["resolved_execution"]["poisson_rhs_count"], 0);
        hill.linear_solve_count = 8;
        assert!(decode(&hill, true).is_err());
        hill.linear_solve_count = 9;
        let hill_report = decode(&hill, true).unwrap().unwrap();
        assert_eq!(
            hill_report["resolved_execution"]["executor"],
            "mfem_cuda_dc_fourier_hill_v1"
        );
        assert_eq!(
            hill_report["resolved_execution"]["linear_solver"],
            "cusolverDnXgeev"
        );
        assert_eq!(hill_report["resolved_execution"]["poisson_rhs_count"], 7);
    }

    #[test]
    fn poisson_receipt_requires_matching_solver_mask_and_residual_gate() {
        let mut execution = execution_json(
            &receipt(),
            "gpu",
            "double",
            "strict",
            "mfem_cuda_driven_orbit_hbm_v1",
            0,
        )
        .unwrap();
        let policy = fullmag_ir::FemLinearSolverPolicy::default();
        let valid = ffi::fullmag_fem_nonlinear_gpu_poisson_v1 {
            abi_version: ffi::FULLMAG_FEM_NONLINEAR_GPU_POISSON_ABI_V1,
            struct_size: std::mem::size_of::<ffi::fullmag_fem_nonlinear_gpu_poisson_v1>() as u32,
            solver: ffi::FULLMAG_FEM_GPU_POISSON_DGETRF_GETRS,
            rhs_count: 7,
            max_relative_residual: 5.0e-9,
            residual_tolerance: 1.0e-8,
            ..Default::default()
        };
        super::attach_poisson_receipt(
            &mut execution,
            &valid,
            ffi::FULLMAG_FEM_GPU_POISSON_DGETRF_GETRS,
            Some(&policy),
        )
        .unwrap();
        assert_eq!(
            execution["requested_execution"]["demag_solver"],
            policy.solver
        );
        assert_eq!(
            execution["resolved_execution"]["poisson_solver"],
            "cusolverDnDgetrf_getrs"
        );
        assert_eq!(execution["resolved_execution"]["poisson_rhs_count"], 7);
        let z_valid = ffi::fullmag_fem_nonlinear_gpu_poisson_v1 {
            solver: ffi::FULLMAG_FEM_GPU_POISSON_ZGETRF_GETRS,
            ..valid
        };
        super::attach_poisson_receipt(
            &mut execution,
            &z_valid,
            ffi::FULLMAG_FEM_GPU_POISSON_ZGETRF_GETRS,
            Some(&policy),
        )
        .unwrap();
        let both = valid.solver | z_valid.solver;
        for partial in [&valid, &z_valid] {
            assert!(
                super::attach_poisson_receipt(&mut execution, partial, both, Some(&policy))
                    .is_err()
            );
        }
        let signed_q = ffi::fullmag_fem_nonlinear_gpu_poisson_v1 {
            solver: both,
            ..valid
        };
        super::attach_poisson_receipt(&mut execution, &signed_q, both, Some(&policy)).unwrap();
        assert_eq!(
            execution["resolved_execution"]["poisson_solver"],
            serde_json::json!(["cusolverDnDgetrf_getrs", "cusolverDnZgetrf_getrs"])
        );
        let mut bad = valid;
        bad.solver = ffi::FULLMAG_FEM_GPU_POISSON_ZGETRF_GETRS;
        assert!(super::attach_poisson_receipt(
            &mut execution,
            &bad,
            ffi::FULLMAG_FEM_GPU_POISSON_DGETRF_GETRS,
            Some(&policy)
        )
        .is_err());
        bad = valid;
        bad.rhs_count = 0;
        assert!(super::attach_poisson_receipt(
            &mut execution,
            &bad,
            ffi::FULLMAG_FEM_GPU_POISSON_DGETRF_GETRS,
            Some(&policy)
        )
        .is_err());
        bad = valid;
        bad.max_relative_residual = 2.0e-8;
        assert!(super::attach_poisson_receipt(
            &mut execution,
            &bad,
            ffi::FULLMAG_FEM_GPU_POISSON_DGETRF_GETRS,
            Some(&policy)
        )
        .is_err());
    }

    #[test]
    fn rejects_non_strict_requests_and_hill_receipts_without_linear_solves() {
        let mut valid = receipt();
        let executor = "mfem_cuda_periodic_fourier_hill_v1";
        valid.linear_solve_count = 2;
        assert!(execution_json(&valid, "gpu", "double", "extended", executor, 2).is_err());
        valid.linear_solve_count = 1;
        assert!(execution_json(&valid, "gpu", "double", "strict", executor, 2).is_err());
    }
}
