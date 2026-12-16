use fullmag_fem_sys as ffi;
use fullmag_ir::{StageCompletionIR, StageMetricKind, StageStopReason};

#[cfg(test)]
use crate::fem::execution_receipt::{
    validate_fem_gpu_performance_snapshot, FemGpuPerformanceSnapshotSummary,
    FemGpuPerformanceSnapshotValidationError, FEM_GPU_PERFORMANCE_SNAPSHOT_ABI_V1,
    FEM_GPU_PERFORMANCE_SNAPSHOT_V1_SIZE,
};
use crate::types::{
    FemBemDemagProvenance, FemGpuExecutionClass, FemGpuExecutionReceipt,
    FemGpuMinimizerExecutionReceipt, RunError,
};

use std::ffi::CStr;

#[derive(Debug, Clone)]
pub(crate) struct DeviceInfo {
    pub name: String,
    pub is_gpu_enabled: bool,
    pub compute_capability: String,
    pub driver_version: i32,
    pub runtime_version: i32,
    pub memory_free_bytes: u64,
    pub memory_total_bytes: u64,
}

#[derive(Debug, Clone)]
pub(crate) struct RuntimeBuildInfo {
    pub mfem_version: String,
    pub hypre_version: String,
}

pub(crate) fn runtime_build_info() -> Result<RuntimeBuildInfo, RunError> {
    let mut info = ffi::fullmag_fem_runtime_build_info_v2 {
        abi_version: 0,
        struct_size: 0,
        mfem_version: [0; ffi::FULLMAG_FEM_RUNTIME_BUILD_INFO_MFEM_VERSION_CAPACITY],
        hypre_version: [0; ffi::FULLMAG_FEM_RUNTIME_BUILD_INFO_HYPRE_VERSION_CAPACITY],
    };
    let rc = unsafe { ffi::fullmag_fem_get_runtime_build_info_v2(&mut info) };
    if rc != ffi::FULLMAG_FEM_OK {
        return Err(RunError {
            message: "native FEM runtime build identity is unavailable".to_string(),
        });
    }
    RuntimeBuildInfo::from_ffi(info)
}

pub(crate) fn strict_gpu_runtime_build_info() -> Result<RuntimeBuildInfo, RunError> {
    runtime_build_info()
}

impl RuntimeBuildInfo {
    fn from_ffi(info: ffi::fullmag_fem_runtime_build_info_v2) -> Result<Self, RunError> {
        if info.abi_version != ffi::FULLMAG_FEM_RUNTIME_BUILD_INFO_V2_ABI_VERSION
            || info.struct_size
                != std::mem::size_of::<ffi::fullmag_fem_runtime_build_info_v2>() as u32
        {
            return Err(RunError {
                message: "native FEM runtime build identity ABI is incompatible".to_string(),
            });
        }
        fn parse_version(bytes: &[std::ffi::c_char], library: &str) -> Result<String, RunError> {
            let Some(nul_index) = bytes.iter().position(|byte| *byte == 0) else {
                return Err(RunError {
                    message: format!(
                        "native FEM runtime build identity {library} version is not NUL terminated"
                    ),
                });
            };
            let version = std::str::from_utf8(unsafe {
                std::slice::from_raw_parts(bytes.as_ptr().cast::<u8>(), nul_index)
            })
            .map_err(|_| RunError {
                message: format!(
                    "native FEM runtime build identity {library} version is not UTF-8"
                ),
            })?
            .to_string();
            if version.is_empty() {
                return Err(RunError {
                    message: format!(
                        "native FEM runtime build identity did not publish {library} version"
                    ),
                });
            }
            Ok(version)
        }
        Ok(Self {
            mfem_version: parse_version(&info.mfem_version, "MFEM")?,
            hypre_version: parse_version(&info.hypre_version, "HYPRE")?,
        })
    }
}

#[cfg(test)]
mod runtime_build_info_tests {
    use super::*;

    #[test]
    fn accepts_versioned_mfem_identity_from_loaded_native_abi() {
        let mut info = ffi::fullmag_fem_runtime_build_info_v2 {
            abi_version: ffi::FULLMAG_FEM_RUNTIME_BUILD_INFO_V2_ABI_VERSION,
            struct_size: std::mem::size_of::<ffi::fullmag_fem_runtime_build_info_v2>() as u32,
            mfem_version: [0; ffi::FULLMAG_FEM_RUNTIME_BUILD_INFO_MFEM_VERSION_CAPACITY],
            hypre_version: [0; ffi::FULLMAG_FEM_RUNTIME_BUILD_INFO_HYPRE_VERSION_CAPACITY],
        };
        info.mfem_version[..4].copy_from_slice(&[b'4' as _, b'.' as _, b'9' as _, 0]);
        info.hypre_version[..6]
            .copy_from_slice(&[b'3' as _, b'.' as _, b'1' as _, b'.' as _, b'0' as _, 0]);

        let parsed = RuntimeBuildInfo::from_ffi(info).unwrap();
        assert_eq!(parsed.mfem_version, "4.9");
        assert_eq!(parsed.hypre_version, "3.1.0");
    }

    #[test]
    fn rejects_missing_mfem_identity_from_loaded_native_abi() {
        let info = ffi::fullmag_fem_runtime_build_info_v2 {
            abi_version: ffi::FULLMAG_FEM_RUNTIME_BUILD_INFO_V2_ABI_VERSION,
            struct_size: std::mem::size_of::<ffi::fullmag_fem_runtime_build_info_v2>() as u32,
            mfem_version: [0; ffi::FULLMAG_FEM_RUNTIME_BUILD_INFO_MFEM_VERSION_CAPACITY],
            hypre_version: [0; ffi::FULLMAG_FEM_RUNTIME_BUILD_INFO_HYPRE_VERSION_CAPACITY],
        };

        assert!(RuntimeBuildInfo::from_ffi(info).is_err());
    }

    #[test]
    fn rejects_missing_hypre_identity_from_loaded_native_abi() {
        let mut info = ffi::fullmag_fem_runtime_build_info_v2 {
            abi_version: ffi::FULLMAG_FEM_RUNTIME_BUILD_INFO_V2_ABI_VERSION,
            struct_size: std::mem::size_of::<ffi::fullmag_fem_runtime_build_info_v2>() as u32,
            mfem_version: [0; ffi::FULLMAG_FEM_RUNTIME_BUILD_INFO_MFEM_VERSION_CAPACITY],
            hypre_version: [0; ffi::FULLMAG_FEM_RUNTIME_BUILD_INFO_HYPRE_VERSION_CAPACITY],
        };
        info.mfem_version[..4].copy_from_slice(&[b'4' as _, b'.' as _, b'9' as _, 0]);

        assert!(RuntimeBuildInfo::from_ffi(info).is_err());
    }

    #[test]
    fn rejects_incompatible_runtime_build_identity_abi() {
        let mut info = ffi::fullmag_fem_runtime_build_info_v2 {
            abi_version: 0,
            struct_size: std::mem::size_of::<ffi::fullmag_fem_runtime_build_info_v2>() as u32,
            mfem_version: [0; ffi::FULLMAG_FEM_RUNTIME_BUILD_INFO_MFEM_VERSION_CAPACITY],
            hypre_version: [0; ffi::FULLMAG_FEM_RUNTIME_BUILD_INFO_HYPRE_VERSION_CAPACITY],
        };
        info.mfem_version[..4].copy_from_slice(&[b'4' as _, b'.' as _, b'9' as _, 0]);

        assert!(RuntimeBuildInfo::from_ffi(info).is_err());
    }

    #[test]
    fn rejects_runtime_build_identity_without_bounded_nul_terminator() {
        let info = ffi::fullmag_fem_runtime_build_info_v2 {
            abi_version: ffi::FULLMAG_FEM_RUNTIME_BUILD_INFO_V2_ABI_VERSION,
            struct_size: std::mem::size_of::<ffi::fullmag_fem_runtime_build_info_v2>() as u32,
            mfem_version: [b'4' as _; ffi::FULLMAG_FEM_RUNTIME_BUILD_INFO_MFEM_VERSION_CAPACITY],
            hypre_version: [b'3' as _; ffi::FULLMAG_FEM_RUNTIME_BUILD_INFO_HYPRE_VERSION_CAPACITY],
        };

        assert!(RuntimeBuildInfo::from_ffi(info).is_err());
    }

    #[test]
    fn rejects_nonterminated_hypre_identity_from_loaded_native_abi() {
        let mut info = ffi::fullmag_fem_runtime_build_info_v2 {
            abi_version: ffi::FULLMAG_FEM_RUNTIME_BUILD_INFO_V2_ABI_VERSION,
            struct_size: std::mem::size_of::<ffi::fullmag_fem_runtime_build_info_v2>() as u32,
            mfem_version: [0; ffi::FULLMAG_FEM_RUNTIME_BUILD_INFO_MFEM_VERSION_CAPACITY],
            hypre_version: [b'3' as _; ffi::FULLMAG_FEM_RUNTIME_BUILD_INFO_HYPRE_VERSION_CAPACITY],
        };
        info.mfem_version[..4].copy_from_slice(&[b'4' as _, b'.' as _, b'9' as _, 0]);

        assert!(RuntimeBuildInfo::from_ffi(info).is_err());
    }

    #[test]
    fn rejects_runtime_build_identity_with_struct_size_mismatch() {
        let mut info = ffi::fullmag_fem_runtime_build_info_v2 {
            abi_version: ffi::FULLMAG_FEM_RUNTIME_BUILD_INFO_V2_ABI_VERSION,
            struct_size: std::mem::size_of::<ffi::fullmag_fem_runtime_build_info_v2>() as u32 - 1,
            mfem_version: [0; ffi::FULLMAG_FEM_RUNTIME_BUILD_INFO_MFEM_VERSION_CAPACITY],
            hypre_version: [0; ffi::FULLMAG_FEM_RUNTIME_BUILD_INFO_HYPRE_VERSION_CAPACITY],
        };
        info.mfem_version[..4].copy_from_slice(&[b'4' as _, b'.' as _, b'9' as _, 0]);

        assert!(RuntimeBuildInfo::from_ffi(info).is_err());
    }
}

impl DeviceInfo {
    pub(crate) fn from_ffi(info: ffi::fullmag_fem_device_info) -> Self {
        let name = unsafe { CStr::from_ptr(info.name.as_ptr()) }
            .to_string_lossy()
            .to_string();
        Self {
            name,
            is_gpu_enabled: info.is_gpu_enabled != 0,
            compute_capability: format!(
                "{}.{}",
                info.compute_capability_major, info.compute_capability_minor
            ),
            driver_version: info.driver_version,
            runtime_version: info.runtime_version,
            memory_free_bytes: info.gpu_memory_free_bytes,
            memory_total_bytes: info.gpu_memory_total_bytes,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NativeFemDataResidency {
    HostSourceOfTruth,
    Mixed,
    DeviceSourceOfTruth,
}

impl NativeFemDataResidency {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::HostSourceOfTruth => "host_source_of_truth",
            Self::Mixed => "mixed",
            Self::DeviceSourceOfTruth => "device_source_of_truth",
        }
    }

    fn from_ffi(value: ffi::fullmag_fem_data_residency) -> Self {
        match value {
            ffi::fullmag_fem_data_residency::FULLMAG_FEM_RESIDENCY_MIXED => Self::Mixed,
            ffi::fullmag_fem_data_residency::FULLMAG_FEM_RESIDENCY_DEVICE_SOURCE_OF_TRUTH => {
                Self::DeviceSourceOfTruth
            }
            ffi::fullmag_fem_data_residency::FULLMAG_FEM_RESIDENCY_HOST_SOURCE_OF_TRUTH => {
                Self::HostSourceOfTruth
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct NativeFemDemagFemBemProvenance {
    pub(crate) operator_mode: String,
    pub(crate) operator_fingerprint: String,
    pub(crate) boundary_node_count: u64,
    pub(crate) boundary_triangle_count: u64,
    pub(crate) near_block_count: u64,
    pub(crate) far_block_count: u64,
    pub(crate) near_entry_count: u64,
    pub(crate) far_row_count: u64,
    pub(crate) max_rank: u32,
    pub(crate) relative_error_estimate: f64,
    pub(crate) resident_bytes: u64,
    pub(crate) device_bytes: u64,
    pub(crate) operator_build_count: u64,
    pub(crate) operator_upload_count: u64,
    pub(crate) apply_count: u64,
}

impl NativeFemDemagFemBemProvenance {
    fn is_sha256_fingerprint(value: &str) -> bool {
        let digest = value.strip_prefix("sha256:").unwrap_or(value);
        digest.len() == 64
            && digest.bytes().all(|byte| {
                matches!(
                    byte,
                    b'0'..=b'9' | b'a'..=b'f' | b'A'..=b'F'
                )
            })
    }

    pub(crate) fn from_ffi(
        raw: ffi::fullmag_fem_demag_fem_bem_provenance_v1,
    ) -> Result<Option<Self>, RunError> {
        if raw.abi_version != ffi::FULLMAG_FEM_DEMAG_FEM_BEM_PROVENANCE_V1_ABI_VERSION
            || raw.struct_size
                != std::mem::size_of::<ffi::fullmag_fem_demag_fem_bem_provenance_v1>() as u32
        {
            return Err(receipt_error("demag_fem_bem_provenance_abi_mismatch"));
        }
        if raw.available == 0 {
            return Ok(None);
        }

        fn bounded_string(bytes: &[std::ffi::c_char], label: &str) -> Result<String, RunError> {
            let Some(end) = bytes.iter().position(|byte| *byte == 0) else {
                return Err(receipt_error(&format!(
                    "demag_fem_bem_provenance_{label}_not_terminated"
                )));
            };
            let value = std::str::from_utf8(unsafe {
                std::slice::from_raw_parts(bytes.as_ptr().cast::<u8>(), end)
            })
            .map_err(|_| receipt_error(&format!("demag_fem_bem_provenance_{label}_not_utf8")))?
            .to_string();
            if value.is_empty() {
                return Err(receipt_error(&format!(
                    "demag_fem_bem_provenance_{label}_empty"
                )));
            }
            Ok(value)
        }

        let operator_mode = bounded_string(&raw.operator_mode, "operator_mode")?;
        if !matches!(
            operator_mode.as_str(),
            "hierarchical_h2" | "device_hypre_fem_bem"
        ) {
            return Err(receipt_error(
                "demag_fem_bem_provenance_unknown_operator_mode",
            ));
        }
        let operator_fingerprint = bounded_string(&raw.operator_fingerprint, "fingerprint")?;
        if !Self::is_sha256_fingerprint(&operator_fingerprint) {
            return Err(receipt_error(
                "demag_fem_bem_provenance_fingerprint_not_sha256",
            ));
        }
        if raw.boundary_node_count == 0
            || raw.boundary_triangle_count == 0
            || raw.operator_build_count == 0
            || !raw.relative_error_estimate.is_finite()
            || raw.relative_error_estimate < 0.0
        {
            return Err(receipt_error("demag_fem_bem_provenance_invalid_metrics"));
        }
        Ok(Some(Self {
            operator_mode,
            operator_fingerprint,
            boundary_node_count: raw.boundary_node_count,
            boundary_triangle_count: raw.boundary_triangle_count,
            near_block_count: raw.near_block_count,
            far_block_count: raw.far_block_count,
            near_entry_count: raw.near_entry_count,
            far_row_count: raw.far_row_count,
            max_rank: raw.max_rank,
            relative_error_estimate: raw.relative_error_estimate,
            resident_bytes: raw.resident_bytes,
            device_bytes: raw.device_bytes,
            operator_build_count: raw.operator_build_count,
            operator_upload_count: raw.operator_upload_count,
            apply_count: raw.apply_count,
        }))
    }

    pub(crate) fn into_provenance(self) -> FemBemDemagProvenance {
        FemBemDemagProvenance {
            operator_mode: self.operator_mode,
            operator_fingerprint: self.operator_fingerprint,
            boundary_node_count: self.boundary_node_count,
            boundary_triangle_count: self.boundary_triangle_count,
            near_block_count: self.near_block_count,
            far_block_count: self.far_block_count,
            near_entry_count: self.near_entry_count,
            far_row_count: self.far_row_count,
            max_rank: self.max_rank,
            relative_error_estimate: self.relative_error_estimate,
            resident_bytes: self.resident_bytes,
            device_bytes: self.device_bytes,
            operator_build_count: self.operator_build_count,
            operator_upload_count: self.operator_upload_count,
            apply_count: self.apply_count,
            requested_linear_solver_strategy: None,
            resolved_linear_solver: None,
            linear_solver_fallback_reason: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct NativeFemGpuStateInfo {
    pub(crate) allocated: bool,
    pub(crate) node_count: u64,
    pub(crate) dof_len: u64,
    pub(crate) stage_count: u32,
    pub(crate) device_bytes: u64,
    pub(crate) reduction_workspace_bytes: u64,
    pub(crate) source_of_truth: NativeFemDataResidency,
}

impl NativeFemGpuStateInfo {
    pub(crate) fn from_ffi(info: ffi::fullmag_fem_gpu_state_info) -> Self {
        Self {
            allocated: info.allocated != 0,
            node_count: info.node_count,
            dof_len: info.dof_len,
            stage_count: info.stage_count,
            device_bytes: info.device_bytes,
            reduction_workspace_bytes: info.reduction_workspace_bytes,
            source_of_truth: NativeFemDataResidency::from_ffi(info.source_of_truth),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NativeFemGpuRkPlanInfo {
    pub(crate) exchange_only_enabled: bool,
    pub(crate) stage_count: u32,
    pub(crate) uses_cuda_kernels: bool,
    pub(crate) allows_exchange_host_sync: bool,
    pub(crate) stage_exchange_device_resident: bool,
    pub(crate) uses_gpu_poisson: bool,
    pub(crate) exchange_operator_mode: String,
    pub(crate) demag_operator_mode: String,
    pub(crate) hypre_execution_policy: String,
    pub(crate) demag_residency: String,
    pub(crate) reason: String,
}

const FEM_GPU_KNOWN_OPERATOR_MASK: u64 = ffi::FULLMAG_FEM_GPU_OPERATOR_EXCHANGE
    | ffi::FULLMAG_FEM_GPU_OPERATOR_DEMAG_RHS
    | ffi::FULLMAG_FEM_GPU_OPERATOR_DEMAG_SOLVE
    | ffi::FULLMAG_FEM_GPU_OPERATOR_DEMAG_RECOVERY
    | ffi::FULLMAG_FEM_GPU_OPERATOR_LOCAL_FIELDS
    | ffi::FULLMAG_FEM_GPU_OPERATOR_DIRECT_TORQUES
    | ffi::FULLMAG_FEM_GPU_OPERATOR_LLG_RHS
    | ffi::FULLMAG_FEM_GPU_OPERATOR_RK_STEPPER
    | ffi::FULLMAG_FEM_GPU_OPERATOR_REDUCTIONS
    | ffi::FULLMAG_FEM_GPU_OPERATOR_PRECONDITIONER
    | ffi::FULLMAG_FEM_GPU_OPERATOR_PROJECTED_GRADIENT_BB
    | ffi::FULLMAG_FEM_GPU_OPERATOR_NONLINEAR_CG
    | ffi::FULLMAG_FEM_GPU_OPERATOR_DIRECT_SOLVE
    | ffi::FULLMAG_FEM_GPU_OPERATOR_MECHANICS_RHS_AND_PROJECTION
    | ffi::FULLMAG_FEM_GPU_OPERATOR_MECHANICS_DIRECT_SOLVE
    | ffi::FULLMAG_FEM_GPU_OPERATOR_MECHANICS_FROZEN_FACTOR_PCG
    | ffi::FULLMAG_FEM_GPU_OPERATOR_MECHANICS_KRYLOV_AMG
    | ffi::FULLMAG_FEM_GPU_OPERATOR_PIEZO_GAUSS_SOLVE;

/// One linear-solve realization per demag solve (docs/physics/0997): a
/// preconditioned Krylov solve or a direct factorization, never both, and a
/// direct factorization only as the demag solve. Likewise, a coupled mechanics
/// direct solve excludes mechanics Krylov AMG, and any mechanics linear-solve
/// bit requires `MECHANICS_RHS_AND_PROJECTION`.
fn linear_solve_operator_bits_are_consistent(required_operator_mask: u64) -> bool {
    let krylov = required_operator_mask & ffi::FULLMAG_FEM_GPU_OPERATOR_PRECONDITIONER != 0;
    let direct = required_operator_mask & ffi::FULLMAG_FEM_GPU_OPERATOR_DIRECT_SOLVE != 0;
    let demag_solve = required_operator_mask & ffi::FULLMAG_FEM_GPU_OPERATOR_DEMAG_SOLVE != 0;
    let mech_direct =
        required_operator_mask & ffi::FULLMAG_FEM_GPU_OPERATOR_MECHANICS_DIRECT_SOLVE != 0;
    let mech_frozen =
        required_operator_mask & ffi::FULLMAG_FEM_GPU_OPERATOR_MECHANICS_FROZEN_FACTOR_PCG != 0;
    let mech_krylov =
        required_operator_mask & ffi::FULLMAG_FEM_GPU_OPERATOR_MECHANICS_KRYLOV_AMG != 0;
    let mech_rhs =
        required_operator_mask & ffi::FULLMAG_FEM_GPU_OPERATOR_MECHANICS_RHS_AND_PROJECTION != 0;
    let piezo_gauss =
        required_operator_mask & ffi::FULLMAG_FEM_GPU_OPERATOR_PIEZO_GAUSS_SOLVE != 0;
    let mech_solve = mech_direct || mech_krylov || mech_frozen;
    !(krylov && direct)
        && (!direct || demag_solve)
        && !(mech_direct && mech_krylov)
        && !(mech_frozen && mech_krylov)
        && (!mech_solve || mech_rhs)
        && (!piezo_gauss || mech_rhs)
}

/// Provenance name of the native GPU demag linear-solver realization, or
/// `None` when no device GPU demag workspace is initialized.
pub(crate) fn gpu_demag_linear_solver_name(value: u32) -> Result<Option<&'static str>, RunError> {
    match value {
        ffi::FULLMAG_FEM_GPU_DEMAG_LINEAR_SOLVER_UNAVAILABLE => Ok(None),
        ffi::FULLMAG_FEM_GPU_DEMAG_LINEAR_SOLVER_HYPRE_KRYLOV => Ok(Some("hypre_krylov")),
        ffi::FULLMAG_FEM_GPU_DEMAG_LINEAR_SOLVER_CUDSS_DIRECT => Ok(Some("cudss_direct")),
        ffi::FULLMAG_FEM_GPU_DEMAG_LINEAR_SOLVER_CUDSS_FP32_REFINED => {
            Ok(Some("cudss_fp32_refined"))
        }
        other => Err(RunError {
            message: format!("FEM GPU demag linear-solver query returned unknown value {other}"),
        }),
    }
}

pub(crate) fn gpu_demag_solver_strategy_name(value: u32) -> Result<&'static str, RunError> {
    match value {
        ffi::FULLMAG_FEM_GPU_DEMAG_SOLVER_STRATEGY_AUTO => Ok("auto"),
        ffi::FULLMAG_FEM_GPU_DEMAG_SOLVER_STRATEGY_CG_AMG => Ok("cg_amg"),
        ffi::FULLMAG_FEM_GPU_DEMAG_SOLVER_STRATEGY_CUDSS => Ok("cudss"),
        ffi::FULLMAG_FEM_GPU_DEMAG_SOLVER_STRATEGY_CUDSS_FP32 => Ok("cudss_fp32"),
        other => Err(RunError {
            message: format!("FEM GPU demag solver strategy query returned unknown value {other}"),
        }),
    }
}

pub(crate) fn gpu_demag_fallback_reason_name(
    value: u32,
) -> Result<Option<&'static str>, RunError> {
    match value {
        ffi::FULLMAG_FEM_GPU_DEMAG_FALLBACK_NONE => Ok(None),
        ffi::FULLMAG_FEM_GPU_DEMAG_FALLBACK_CUDSS_UNAVAILABLE => Ok(Some("cudss_unavailable")),
        ffi::FULLMAG_FEM_GPU_DEMAG_FALLBACK_CUDSS_FACTOR_EXCEEDS_VRAM_BUDGET => {
            Ok(Some("cudss_factor_exceeds_vram_budget"))
        }
        ffi::FULLMAG_FEM_GPU_DEMAG_FALLBACK_CUDSS_MEMORY_ESTIMATE_UNAVAILABLE => {
            Ok(Some("cudss_memory_estimate_unavailable"))
        }
        other => Err(RunError {
            message: format!("FEM GPU demag fallback reason query returned unknown value {other}"),
        }),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NativeFemGpuDemagLinearSolverProvenance {
    pub(crate) requested_strategy: &'static str,
    pub(crate) resolved_linear_solver: Option<&'static str>,
    pub(crate) fallback_reason: Option<&'static str>,
    pub(crate) estimated_device_peak_bytes: u64,
    pub(crate) device_budget_bytes: u64,
    pub(crate) factor_nnz: u64,
    pub(crate) factor_device_bytes: u64,
}

impl NativeFemGpuDemagLinearSolverProvenance {
    pub(crate) fn from_ffi(
        raw: ffi::fullmag_fem_gpu_demag_linear_solver_provenance_v1,
    ) -> Result<Self, RunError> {
        if raw.reserved != 0 {
            return Err(RunError {
                message: format!(
                    "FEM GPU demag linear-solver provenance query returned non-zero reserved field {}",
                    raw.reserved
                ),
            });
        }
        Ok(Self {
            requested_strategy: gpu_demag_solver_strategy_name(raw.requested_strategy)?,
            resolved_linear_solver: gpu_demag_linear_solver_name(raw.resolved_linear_solver)?,
            fallback_reason: gpu_demag_fallback_reason_name(raw.fallback_reason)?,
            estimated_device_peak_bytes: raw.estimated_device_peak_bytes,
            device_budget_bytes: raw.device_budget_bytes,
            factor_nnz: raw.factor_nnz,
            factor_device_bytes: raw.factor_device_bytes,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct NativeFemGpuExecutionReceipt {
    execution_class: FemGpuExecutionClass,
    device_ordinal: i32,
    precision: &'static str,
    integrator: &'static str,
    required_operator_mask: u64,
    resolved_device_operator_mask: u64,
    resolved_host_operator_mask: u64,
    resolved_unknown_operator_mask: u64,
    executed_device_operator_mask: u64,
    executed_host_operator_mask: u64,
    executed_unknown_operator_mask: u64,
    fallback_count: u64,
    accepted_step_count: u64,
    rejected_attempt_count: u64,
    failed_attempt_count: u64,
    hot_loop_compute_h2d_bytes: u64,
    hot_loop_compute_d2h_bytes: u64,
    hot_loop_compute_host_sync_count: u64,
}

impl NativeFemGpuExecutionReceipt {
    /// The native minimizer bit is observed on a committed algorithm step.
    /// Keep that workflow separate from the configured auxiliary RK tableau.
    pub(crate) fn into_minimizer_provenance(
        self,
        requested: &str,
    ) -> Result<FemGpuMinimizerExecutionReceipt, RunError> {
        let mask = self.required_operator_mask
            & (ffi::FULLMAG_FEM_GPU_OPERATOR_PROJECTED_GRADIENT_BB
                | ffi::FULLMAG_FEM_GPU_OPERATOR_NONLINEAR_CG);
        let algorithm = match mask {
            ffi::FULLMAG_FEM_GPU_OPERATOR_PROJECTED_GRADIENT_BB => "projected_gradient_bb",
            ffi::FULLMAG_FEM_GPU_OPERATOR_NONLINEAR_CG => "nonlinear_cg",
            _ => return Err(receipt_error("minimizer_algorithm_mismatch")),
        };
        let mut accounting = self.into_provenance(requested);
        accounting.integrator = "not_used".into();
        let field_operator_mask = accounting.required_operator_mask & !mask;
        if accounting.accepted_step_count == 0
            && field_operator_mask != 0
            && accounting.executed_device_operator_mask == field_operator_mask
        {
            accounting.executed = "cuda_fem_initial_equilibrium".into();
        }
        Ok(FemGpuMinimizerExecutionReceipt {
            schema_version: "fullmag.fem.gpu.minimizer-execution-receipt.v1".into(),
            algorithm: algorithm.into(),
            accounting,
        })
    }

    pub(crate) fn from_ffi(
        receipt: ffi::fullmag_fem_gpu_execution_receipt_v1,
    ) -> Result<Self, RunError> {
        if receipt.abi_version != ffi::FULLMAG_FEM_GPU_EXECUTION_RECEIPT_ABI_V1
            || receipt.struct_size
                != std::mem::size_of::<ffi::fullmag_fem_gpu_execution_receipt_v1>() as u32
        {
            return Err(receipt_error("abi_mismatch"));
        }
        let execution_class = match receipt.execution_class {
            value if value
                == ffi::fullmag_fem_gpu_execution_class_v1::FULLMAG_FEM_GPU_EXECUTION_DEVICE_RESIDENT
                    as u32 => FemGpuExecutionClass::DeviceResident,
            value if value
                == ffi::fullmag_fem_gpu_execution_class_v1::FULLMAG_FEM_GPU_EXECUTION_GPU_OPERATOR_HOST_SOLVER
                    as u32 => FemGpuExecutionClass::GpuOperatorHostSolver,
            value if value
                == ffi::fullmag_fem_gpu_execution_class_v1::FULLMAG_FEM_GPU_EXECUTION_HYBRID_CPU_POISSON
                    as u32 => FemGpuExecutionClass::HybridCpuPoisson,
            value if value
                == ffi::fullmag_fem_gpu_execution_class_v1::FULLMAG_FEM_GPU_EXECUTION_CPU as u32 => {
                    FemGpuExecutionClass::Cpu
                }
            _ => return Err(receipt_error("unknown_execution_class")),
        };
        let precision = match receipt.precision {
            value if value == ffi::fullmag_fem_precision::FULLMAG_FEM_PRECISION_SINGLE as u32 => {
                "single"
            }
            value if value == ffi::fullmag_fem_precision::FULLMAG_FEM_PRECISION_DOUBLE as u32 => {
                "double"
            }
            _ => return Err(receipt_error("unknown_precision")),
        };
        let integrator = match receipt.integrator {
            value if value == ffi::fullmag_fem_integrator::FULLMAG_FEM_INTEGRATOR_HEUN as u32 => {
                "heun"
            }
            value if value == ffi::fullmag_fem_integrator::FULLMAG_FEM_INTEGRATOR_RK4 as u32 => {
                "rk4"
            }
            value
                if value == ffi::fullmag_fem_integrator::FULLMAG_FEM_INTEGRATOR_RK23_BS as u32 =>
            {
                "rk23"
            }
            value
                if value
                    == ffi::fullmag_fem_integrator::FULLMAG_FEM_INTEGRATOR_RK45_DP54 as u32 =>
            {
                "rk45"
            }
            _ => return Err(receipt_error("unknown_integrator")),
        };
        let all_masks = receipt.required_operator_mask
            | receipt.resolved_device_operator_mask
            | receipt.resolved_host_operator_mask
            | receipt.resolved_unknown_operator_mask
            | receipt.executed_device_operator_mask
            | receipt.executed_host_operator_mask
            | receipt.executed_unknown_operator_mask;
        if all_masks & !FEM_GPU_KNOWN_OPERATOR_MASK != 0 {
            return Err(receipt_error("unknown_operator_bits"));
        }
        if !linear_solve_operator_bits_are_consistent(receipt.required_operator_mask) {
            return Err(receipt_error("conflicting_linear_solve_operator_bits"));
        }
        Ok(Self {
            execution_class,
            device_ordinal: receipt.device_ordinal,
            precision,
            integrator,
            required_operator_mask: receipt.required_operator_mask,
            resolved_device_operator_mask: receipt.resolved_device_operator_mask,
            resolved_host_operator_mask: receipt.resolved_host_operator_mask,
            resolved_unknown_operator_mask: receipt.resolved_unknown_operator_mask,
            executed_device_operator_mask: receipt.executed_device_operator_mask,
            executed_host_operator_mask: receipt.executed_host_operator_mask,
            executed_unknown_operator_mask: receipt.executed_unknown_operator_mask,
            fallback_count: receipt.fallback_count,
            accepted_step_count: receipt.accepted_step_count,
            rejected_attempt_count: receipt.rejected_attempt_count,
            failed_attempt_count: receipt.failed_attempt_count,
            hot_loop_compute_h2d_bytes: receipt.hot_loop_compute_h2d_bytes,
            hot_loop_compute_d2h_bytes: receipt.hot_loop_compute_d2h_bytes,
            hot_loop_compute_host_sync_count: receipt.hot_loop_compute_host_sync_count,
        })
    }

    pub(crate) fn into_static_probe_provenance(
        self,
        requested: &str,
        quantity: fullmag_ir::StaticFieldQuantityIR,
    ) -> Result<FemGpuExecutionReceipt, RunError> {
        let mut accounting = self.into_provenance(requested);
        accounting.executed = "cuda_fem_static_probe".into();
        accounting.integrator = "not_used".into();
        crate::fem::execution_receipt::validate_static_probe_receipt(&accounting, quantity)
            .map_err(|error| receipt_error(error.token()))?;
        Ok(accounting)
    }

    pub(crate) fn into_provenance(self, requested: &str) -> FemGpuExecutionReceipt {
        let resolved = execution_class_name(self.execution_class);
        let executed = if self.accepted_step_count == 0 {
            "none"
        } else {
            match self.execution_class {
                FemGpuExecutionClass::DeviceResident => "cuda_fem",
                FemGpuExecutionClass::GpuOperatorHostSolver => "cuda_fem_host_solver",
                FemGpuExecutionClass::HybridCpuPoisson => "cuda_fem_hybrid_cpu_poisson",
                FemGpuExecutionClass::Cpu => "cpu_fem",
            }
        };
        FemGpuExecutionReceipt {
            requested: requested.to_string(),
            resolved: resolved.to_string(),
            executed: executed.to_string(),
            execution_class: self.execution_class,
            device_ordinal: self.device_ordinal,
            precision: self.precision.to_string(),
            integrator: self.integrator.to_string(),
            required_operator_mask: self.required_operator_mask,
            resolved_device_operator_mask: self.resolved_device_operator_mask,
            resolved_host_operator_mask: self.resolved_host_operator_mask,
            resolved_unknown_operator_mask: self.resolved_unknown_operator_mask,
            executed_device_operator_mask: self.executed_device_operator_mask,
            executed_host_operator_mask: self.executed_host_operator_mask,
            executed_unknown_operator_mask: self.executed_unknown_operator_mask,
            fallback_count: self.fallback_count,
            accepted_step_count: self.accepted_step_count,
            rejected_attempt_count: self.rejected_attempt_count,
            failed_attempt_count: self.failed_attempt_count,
            hot_loop_compute_h2d_bytes: self.hot_loop_compute_h2d_bytes,
            hot_loop_compute_d2h_bytes: self.hot_loop_compute_d2h_bytes,
            hot_loop_compute_host_sync_count: self.hot_loop_compute_host_sync_count,
            cuda_wait_mode: None,
            // ABI v1 intentionally omits this field. Native query success is
            // fail-closed on both plan_resolved and accounting_valid, so Rust
            // may publish true only after that successful query.
            accounting_valid: true,
        }
    }
}

/// Validated native performance evidence.  The raw append-only ABI is kept
/// alongside the compact summary so diagnostics can expose every counter
/// without inventing a second counter vocabulary in Rust.
#[cfg(test)]
#[derive(Debug, Clone, Copy)]
pub(crate) struct NativeFemGpuPerformanceSnapshot {
    pub(crate) summary: FemGpuPerformanceSnapshotSummary,
    pub(crate) raw: ffi::fullmag_fem_gpu_performance_snapshot_v1,
}

#[cfg(test)]
impl NativeFemGpuPerformanceSnapshot {
    pub(crate) fn from_ffi(
        snapshot: ffi::fullmag_fem_gpu_performance_snapshot_v1,
    ) -> Result<Self, RunError> {
        let execution_class = match snapshot.execution_class {
            value
                if value
                    == ffi::fullmag_fem_gpu_execution_class_v1::
                        FULLMAG_FEM_GPU_EXECUTION_DEVICE_RESIDENT
                        as u32 => FemGpuExecutionClass::DeviceResident,
            value
                if value
                    == ffi::fullmag_fem_gpu_execution_class_v1::
                        FULLMAG_FEM_GPU_EXECUTION_GPU_OPERATOR_HOST_SOLVER
                        as u32 => FemGpuExecutionClass::GpuOperatorHostSolver,
            value
                if value
                    == ffi::fullmag_fem_gpu_execution_class_v1::
                        FULLMAG_FEM_GPU_EXECUTION_HYBRID_CPU_POISSON
                        as u32 => FemGpuExecutionClass::HybridCpuPoisson,
            value
                if value
                    == ffi::fullmag_fem_gpu_execution_class_v1::FULLMAG_FEM_GPU_EXECUTION_CPU
                        as u32 => FemGpuExecutionClass::Cpu,
            _ => return Err(receipt_error("performance_snapshot_unknown_execution_class")),
        };
        let summary = FemGpuPerformanceSnapshotSummary {
            abi_version: snapshot.abi_version,
            struct_size: snapshot.struct_size,
            available: snapshot.available != 0,
            execution_class,
            completed_step: snapshot.completed_step,
            completed_attempt_count: snapshot.completed_attempt_count,
            rejected_attempt_count: snapshot.rejected_attempt_count,
            failed_attempt_count: snapshot.failed_attempt_count,
            physical_rhs_evaluations: snapshot.physical_rhs_evaluations,
            accepted_rhs_evaluations: snapshot.accepted_rhs_evaluations,
            physical_device_to_device_bytes: snapshot.physical_device_to_device_bytes,
            accepted_device_to_device_bytes: snapshot.accepted_device_to_device_bytes,
        };
        validate_fem_gpu_performance_snapshot(&summary).map_err(|error| {
            let token = match error {
                FemGpuPerformanceSnapshotValidationError::AbiMismatch => {
                    "performance_snapshot_abi_mismatch"
                }
                FemGpuPerformanceSnapshotValidationError::Unavailable => {
                    "performance_snapshot_unavailable"
                }
                FemGpuPerformanceSnapshotValidationError::ExecutionClassMismatch => {
                    "performance_snapshot_execution_class_mismatch"
                }
                FemGpuPerformanceSnapshotValidationError::NoCompletedStep => {
                    "performance_snapshot_no_completed_step"
                }
                FemGpuPerformanceSnapshotValidationError::AcceptedCountersExceedPhysical => {
                    "performance_snapshot_accounting_invalid"
                }
            };
            receipt_error(token)
        })?;
        Ok(Self {
            summary,
            raw: snapshot,
        })
    }

    pub(crate) fn abi_is_current(&self) -> bool {
        self.summary.abi_version == FEM_GPU_PERFORMANCE_SNAPSHOT_ABI_V1
            && self.summary.struct_size == FEM_GPU_PERFORMANCE_SNAPSHOT_V1_SIZE
    }
}

fn execution_class_name(class: FemGpuExecutionClass) -> &'static str {
    match class {
        FemGpuExecutionClass::DeviceResident => "device_resident",
        FemGpuExecutionClass::GpuOperatorHostSolver => "gpu_operator_host_solver",
        FemGpuExecutionClass::HybridCpuPoisson => "hybrid_cpu_poisson",
        FemGpuExecutionClass::Cpu => "cpu",
    }
}

fn receipt_error(token: &str) -> RunError {
    RunError {
        message: format!("native FEM GPU execution receipt rejected: {token}"),
    }
}

impl NativeFemGpuRkPlanInfo {
    pub(crate) fn from_ffi(info: ffi::fullmag_fem_gpu_rk_plan_info) -> Self {
        let exchange_operator_mode =
            unsafe { CStr::from_ptr(info.exchange_operator_mode.as_ptr()) }
                .to_string_lossy()
                .to_string();
        let demag_operator_mode = unsafe { CStr::from_ptr(info.demag_operator_mode.as_ptr()) }
            .to_string_lossy()
            .to_string();
        let hypre_execution_policy =
            unsafe { CStr::from_ptr(info.hypre_execution_policy.as_ptr()) }
                .to_string_lossy()
                .to_string();
        let demag_residency = unsafe { CStr::from_ptr(info.demag_residency.as_ptr()) }
            .to_string_lossy()
            .to_string();
        let reason = unsafe { CStr::from_ptr(info.reason.as_ptr()) }
            .to_string_lossy()
            .to_string();
        Self {
            exchange_only_enabled: info.exchange_only_enabled != 0,
            stage_count: info.stage_count,
            uses_cuda_kernels: info.uses_cuda_kernels != 0,
            allows_exchange_host_sync: info.allows_exchange_host_sync != 0,
            stage_exchange_device_resident: info.stage_exchange_device_resident != 0,
            uses_gpu_poisson: info.uses_gpu_poisson != 0,
            exchange_operator_mode,
            demag_operator_mode,
            hypre_execution_policy,
            demag_residency,
            reason,
        }
    }
}

pub(crate) fn stage_completion_from_ffi(
    completion: ffi::fullmag_fem_stage_completion,
) -> Option<StageCompletionIR> {
    if completion.has_reason == 0 {
        return None;
    }

    let reason = match completion.reason {
        x if x
            == ffi::fullmag_fem_stage_stop_reason::FULLMAG_FEM_STAGE_STOP_REASON_TORQUE as i32 =>
        {
            StageStopReason::Torque
        }
        x if x
            == ffi::fullmag_fem_stage_stop_reason::FULLMAG_FEM_STAGE_STOP_REASON_ENERGY as i32 =>
        {
            StageStopReason::Energy
        }
        x if x
            == ffi::fullmag_fem_stage_stop_reason::FULLMAG_FEM_STAGE_STOP_REASON_MAX_STEPS
                as i32 =>
        {
            StageStopReason::MaxSteps
        }
        x if x
            == ffi::fullmag_fem_stage_stop_reason::FULLMAG_FEM_STAGE_STOP_REASON_MAX_PSEUDOTIME
                as i32 =>
        {
            StageStopReason::MaxPseudotime
        }
        x if x
            == ffi::fullmag_fem_stage_stop_reason::FULLMAG_FEM_STAGE_STOP_REASON_MAX_PHYSICAL_TIME
                as i32 =>
        {
            StageStopReason::MaxPhysicalTime
        }
        x if x
            == ffi::fullmag_fem_stage_stop_reason::FULLMAG_FEM_STAGE_STOP_REASON_USER_CANCELLED
                as i32 =>
        {
            StageStopReason::UserCancelled
        }
        x if x
            == ffi::fullmag_fem_stage_stop_reason::FULLMAG_FEM_STAGE_STOP_REASON_BACKEND_ERROR
                as i32 =>
        {
            StageStopReason::BackendError
        }
        x if x
            == ffi::fullmag_fem_stage_stop_reason::FULLMAG_FEM_STAGE_STOP_REASON_GRADIENT
                as i32 =>
        {
            StageStopReason::Gradient
        }
        _ => StageStopReason::BackendError,
    };

    let representability_stationary = stage_completion_is_representability_stationary(&completion);
    let (status, converged, metric) = match reason {
        StageStopReason::Torque => ("completed", true, Some(StageMetricKind::MaxTorqueApm)),
        StageStopReason::Energy => (
            "completed",
            true,
            Some(StageMetricKind::TotalEnergyPlateauRangeJ),
        ),
        StageStopReason::MaxSteps => ("completed", false, Some(StageMetricKind::Steps)),
        StageStopReason::MaxPseudotime | StageStopReason::MaxPhysicalTime => {
            ("completed", false, Some(StageMetricKind::RelaxationTimeS))
        }
        StageStopReason::Gradient if representability_stationary => (
            "completed",
            false,
            Some(StageMetricKind::NumericalStagnation),
        ),
        StageStopReason::Gradient => ("failed", false, Some(StageMetricKind::NumericalStagnation)),
        StageStopReason::UserCancelled => ("cancelled", false, None),
        StageStopReason::BackendError => ("failed", false, None),
    };
    let has_metric_value = completion.has_metric_name != 0 && metric.is_some();
    let metric_name = metric.map(|kind| match kind {
        StageMetricKind::MaxTorqueApm => "max_torque_apm",
        StageMetricKind::TotalEnergyPlateauRangeJ => "total_energy_plateau_range_J",
        StageMetricKind::RelaxationTimeS => "relaxation_time_s",
        StageMetricKind::Steps => "steps",
        StageMetricKind::NumericalStagnation if representability_stationary => {
            "representability_stationary"
        }
        StageMetricKind::NumericalStagnation => "numerical_stagnation",
    });

    Some(StageCompletionIR {
        status: status.to_string(),
        converged,
        reason: Some(reason),
        metric,
        metric_name: metric_name.map(str::to_string),
        metric_value: if has_metric_value {
            Some(completion.metric_value)
        } else {
            None
        },
        threshold: if has_metric_value {
            Some(completion.threshold)
        } else {
            None
        },
    })
}

pub(crate) fn stage_completion_is_representability_stationary(
    completion: &ffi::fullmag_fem_stage_completion,
) -> bool {
    if completion.has_reason == 0
        || completion.reason
            != ffi::fullmag_fem_stage_stop_reason::FULLMAG_FEM_STAGE_STOP_REASON_GRADIENT as i32
        || completion.has_metric_name == 0
    {
        return false;
    }

    let expected = b"representability_stationary";
    completion
        .metric_name
        .iter()
        .map(|byte| *byte as u8)
        .take_while(|byte| *byte != 0)
        .eq(expected.iter().copied())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every known operator with the default Krylov linear solve (excluding direct-solve & frozen-PCG bits).
    const KRYLOV_RECEIPT_MASK: u64 = FEM_GPU_KNOWN_OPERATOR_MASK
        & !(ffi::FULLMAG_FEM_GPU_OPERATOR_DIRECT_SOLVE
            | ffi::FULLMAG_FEM_GPU_OPERATOR_MECHANICS_DIRECT_SOLVE
            | ffi::FULLMAG_FEM_GPU_OPERATOR_MECHANICS_FROZEN_FACTOR_PCG);

    fn execution_receipt_fixture() -> ffi::fullmag_fem_gpu_execution_receipt_v1 {
        ffi::fullmag_fem_gpu_execution_receipt_v1 {
            abi_version: ffi::FULLMAG_FEM_GPU_EXECUTION_RECEIPT_ABI_V1,
            struct_size: std::mem::size_of::<ffi::fullmag_fem_gpu_execution_receipt_v1>() as u32,
            execution_class:
                ffi::fullmag_fem_gpu_execution_class_v1::FULLMAG_FEM_GPU_EXECUTION_DEVICE_RESIDENT
                    as u32,
            precision: ffi::fullmag_fem_precision::FULLMAG_FEM_PRECISION_DOUBLE as u32,
            integrator: ffi::fullmag_fem_integrator::FULLMAG_FEM_INTEGRATOR_HEUN as u32,
            device_ordinal: 0,
            required_operator_mask: KRYLOV_RECEIPT_MASK,
            resolved_device_operator_mask: KRYLOV_RECEIPT_MASK,
            resolved_host_operator_mask: 0,
            resolved_unknown_operator_mask: 0,
            executed_device_operator_mask: KRYLOV_RECEIPT_MASK,
            executed_host_operator_mask: 0,
            executed_unknown_operator_mask: 0,
            fallback_count: 0,
            accepted_step_count: 1,
            rejected_attempt_count: 0,
            failed_attempt_count: 0,
            hot_loop_compute_h2d_bytes: 0,
            hot_loop_compute_d2h_bytes: 0,
            hot_loop_compute_host_sync_count: 0,
        }
    }

    fn bem_provenance_fixture() -> ffi::fullmag_fem_demag_fem_bem_provenance_v1 {
        fn text<const N: usize>(value: &str) -> [std::ffi::c_char; N] {
            let mut output = [0; N];
            for (slot, byte) in output.iter_mut().zip(value.as_bytes()) {
                *slot = *byte as std::ffi::c_char;
            }
            output
        }

        ffi::fullmag_fem_demag_fem_bem_provenance_v1 {
            abi_version: ffi::FULLMAG_FEM_DEMAG_FEM_BEM_PROVENANCE_V1_ABI_VERSION,
            struct_size: std::mem::size_of::<ffi::fullmag_fem_demag_fem_bem_provenance_v1>() as u32,
            available: 1,
            reserved: 0,
            operator_mode: text("hierarchical_h2"),
            operator_fingerprint: text(
                "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
            ),
            boundary_node_count: 128,
            boundary_triangle_count: 252,
            near_block_count: 32,
            far_block_count: 64,
            near_entry_count: 2048,
            far_row_count: 512,
            max_rank: 12,
            reserved2: 0,
            relative_error_estimate: 1.0e-7,
            resident_bytes: 1_048_576,
            device_bytes: 0,
            operator_build_count: 1,
            operator_upload_count: 0,
            apply_count: 4,
        }
    }

    #[test]
    fn demag_fem_bem_provenance_maps_metrics_and_fails_closed() {
        let mut raw = bem_provenance_fixture();
        let parsed = NativeFemDemagFemBemProvenance::from_ffi(raw)
            .unwrap()
            .expect("available BEM provenance should map");
        assert_eq!(parsed.operator_mode, "hierarchical_h2");
        assert_eq!(parsed.boundary_node_count, 128);
        assert_eq!(parsed.boundary_triangle_count, 252);
        assert_eq!(parsed.near_block_count, 32);
        assert_eq!(parsed.far_block_count, 64);
        assert_eq!(parsed.max_rank, 12);
        assert_eq!(parsed.apply_count, 4);

        raw.available = 0;
        assert!(NativeFemDemagFemBemProvenance::from_ffi(raw)
            .unwrap()
            .is_none());

        let mut invalid = bem_provenance_fixture();
        invalid.relative_error_estimate = f64::NAN;
        assert!(NativeFemDemagFemBemProvenance::from_ffi(invalid).is_err());

        let mut invalid_fingerprint = bem_provenance_fixture();
        invalid_fingerprint.operator_fingerprint[0] = b'x' as std::ffi::c_char;
        assert!(NativeFemDemagFemBemProvenance::from_ffi(invalid_fingerprint).is_err());

        let mut unterminated = bem_provenance_fixture();
        unterminated.operator_mode = [b'x' as std::ffi::c_char; 64];
        assert!(NativeFemDemagFemBemProvenance::from_ffi(unterminated).is_err());
    }

    #[test]
    fn static_field_probe_requires_device_operators_and_no_time_advance() {
        use fullmag_ir::StaticFieldQuantityIR::Demag;
        let mut raw = execution_receipt_fixture();
        let fields = ffi::FULLMAG_FEM_GPU_OPERATOR_LLG_RHS
            | ffi::FULLMAG_FEM_GPU_OPERATOR_REDUCTIONS
            | ffi::FULLMAG_FEM_GPU_OPERATOR_DEMAG_RHS
            | ffi::FULLMAG_FEM_GPU_OPERATOR_DEMAG_SOLVE
            | ffi::FULLMAG_FEM_GPU_OPERATOR_DEMAG_RECOVERY
            | ffi::FULLMAG_FEM_GPU_OPERATOR_PRECONDITIONER;
        raw.required_operator_mask = fields;
        raw.resolved_device_operator_mask = fields;
        raw.executed_device_operator_mask = fields;
        raw.accepted_step_count = 0;
        let probe = |raw| NativeFemGpuExecutionReceipt::from_ffi(raw).unwrap()
            .into_static_probe_provenance("strict_device", Demag);
        let receipt = probe(raw).unwrap();
        assert_eq!(receipt.executed, "cuda_fem_static_probe");
        assert!(receipt.validate_strict_device().is_err());
        raw.accepted_step_count = 1;
        assert!(probe(raw).is_err());
        raw.accepted_step_count = 0;
        raw.executed_device_operator_mask &= !ffi::FULLMAG_FEM_GPU_OPERATOR_DEMAG_RECOVERY;
        assert!(probe(raw).is_err());
        raw.resolved_device_operator_mask = raw.executed_device_operator_mask;
        raw.required_operator_mask = raw.executed_device_operator_mask;
        assert!(probe(raw).is_err());
    }

    #[test]
    fn gpu_execution_receipt_maps_only_native_executed_evidence() {
        let parsed = NativeFemGpuExecutionReceipt::from_ffi(execution_receipt_fixture()).unwrap();
        let receipt = parsed.into_provenance("strict_device");
        assert_eq!(receipt.resolved, "device_resident");
        assert_eq!(receipt.executed, "cuda_fem");
        assert_eq!(receipt.executed_device_operator_mask, KRYLOV_RECEIPT_MASK);
        assert!(
            receipt.accounting_valid,
            "the safe wrapper exposes accounting validity only after native query success"
        );
    }

    #[test]
    fn gpu_execution_receipt_preserves_explicit_hybrid_host_evidence() {
        let mut raw = execution_receipt_fixture();
        raw.execution_class =
            ffi::fullmag_fem_gpu_execution_class_v1::FULLMAG_FEM_GPU_EXECUTION_HYBRID_CPU_POISSON
                as u32;
        raw.resolved_device_operator_mask = KRYLOV_RECEIPT_MASK & !0x204;
        raw.resolved_host_operator_mask = 0x204;
        raw.executed_device_operator_mask = KRYLOV_RECEIPT_MASK & !0x204;
        raw.executed_host_operator_mask = 0x204;
        raw.hot_loop_compute_h2d_bytes = 24;
        raw.hot_loop_compute_d2h_bytes = 24;
        raw.hot_loop_compute_host_sync_count = 2;
        let receipt = NativeFemGpuExecutionReceipt::from_ffi(raw)
            .unwrap()
            .into_provenance("hybrid");
        assert_eq!(receipt.resolved, "hybrid_cpu_poisson");
        assert_eq!(receipt.executed, "cuda_fem_hybrid_cpu_poisson");
        assert_eq!(receipt.executed_host_operator_mask, 0x204);
        assert_eq!(receipt.hot_loop_compute_d2h_bytes, 24);
    }

    /// Strict PG-BB relaxation receipt with demag, as the native planner builds
    /// it for one linear-solve realization.
    fn strict_minimizer_receipt(linear_solve_bit: u64) -> ffi::fullmag_fem_gpu_execution_receipt_v1 {
        let mask = ffi::FULLMAG_FEM_GPU_OPERATOR_EXCHANGE
            | ffi::FULLMAG_FEM_GPU_OPERATOR_DEMAG_RHS
            | ffi::FULLMAG_FEM_GPU_OPERATOR_DEMAG_SOLVE
            | ffi::FULLMAG_FEM_GPU_OPERATOR_DEMAG_RECOVERY
            | ffi::FULLMAG_FEM_GPU_OPERATOR_REDUCTIONS
            | ffi::FULLMAG_FEM_GPU_OPERATOR_PROJECTED_GRADIENT_BB
            | linear_solve_bit;
        ffi::fullmag_fem_gpu_execution_receipt_v1 {
            required_operator_mask: mask,
            resolved_device_operator_mask: mask,
            executed_device_operator_mask: mask,
            ..execution_receipt_fixture()
        }
    }

    #[test]
    fn gpu_execution_receipt_distinguishes_krylov_and_direct_linear_solves() {
        let krylov = NativeFemGpuExecutionReceipt::from_ffi(strict_minimizer_receipt(
            ffi::FULLMAG_FEM_GPU_OPERATOR_PRECONDITIONER,
        ))
        .unwrap()
        .into_minimizer_provenance("strict_device")
        .unwrap();
        let direct = NativeFemGpuExecutionReceipt::from_ffi(strict_minimizer_receipt(
            ffi::FULLMAG_FEM_GPU_OPERATOR_DIRECT_SOLVE,
        ))
        .unwrap()
        .into_minimizer_provenance("strict_device")
        .unwrap();
        // The masks of the measured film relaxations (docs/physics/0997).
        assert_eq!(krylov.accounting.required_operator_mask, 0x70f);
        assert_eq!(direct.accounting.required_operator_mask, 0x150f);
        assert_eq!(
            krylov.accounting.executed_device_operator_mask
                & ffi::FULLMAG_FEM_GPU_OPERATOR_DIRECT_SOLVE,
            0
        );
        assert_eq!(
            direct.accounting.executed_device_operator_mask
                & ffi::FULLMAG_FEM_GPU_OPERATOR_PRECONDITIONER,
            0,
            "no preconditioner ran under the direct solve"
        );
        assert!(krylov.validate_strict_device().is_ok());
        assert!(direct.validate_strict_device().is_ok());
    }

    #[test]
    fn gpu_execution_receipt_rejects_conflicting_linear_solve_bits() {
        let both = NativeFemGpuExecutionReceipt::from_ffi(strict_minimizer_receipt(
            ffi::FULLMAG_FEM_GPU_OPERATOR_PRECONDITIONER | ffi::FULLMAG_FEM_GPU_OPERATOR_DIRECT_SOLVE,
        ));
        assert!(both
            .unwrap_err()
            .message
            .contains("conflicting_linear_solve_operator_bits"));

        let mut orphan = strict_minimizer_receipt(ffi::FULLMAG_FEM_GPU_OPERATOR_DIRECT_SOLVE);
        orphan.required_operator_mask &= !ffi::FULLMAG_FEM_GPU_OPERATOR_DEMAG_SOLVE;
        assert!(NativeFemGpuExecutionReceipt::from_ffi(orphan).is_err());
    }

    #[test]
    fn gpu_execution_receipt_validates_mechanics_linear_solve_bits() {
        let base = ffi::FULLMAG_FEM_GPU_OPERATOR_EXCHANGE
            | ffi::FULLMAG_FEM_GPU_OPERATOR_LLG_RHS
            | ffi::FULLMAG_FEM_GPU_OPERATOR_RK_STEPPER;
        let receipt_for = |mech_bits: u64| {
            let mask = base | mech_bits;
            ffi::fullmag_fem_gpu_execution_receipt_v1 {
                required_operator_mask: mask,
                resolved_device_operator_mask: mask,
                executed_device_operator_mask: mask,
                ..execution_receipt_fixture()
            }
        };

        for valid_mech in [
            ffi::FULLMAG_FEM_GPU_OPERATOR_MECHANICS_RHS_AND_PROJECTION
                | ffi::FULLMAG_FEM_GPU_OPERATOR_MECHANICS_DIRECT_SOLVE
                | ffi::FULLMAG_FEM_GPU_OPERATOR_MECHANICS_FROZEN_FACTOR_PCG,
            ffi::FULLMAG_FEM_GPU_OPERATOR_MECHANICS_RHS_AND_PROJECTION
                | ffi::FULLMAG_FEM_GPU_OPERATOR_MECHANICS_KRYLOV_AMG,
            ffi::FULLMAG_FEM_GPU_OPERATOR_MECHANICS_RHS_AND_PROJECTION
                | ffi::FULLMAG_FEM_GPU_OPERATOR_MECHANICS_DIRECT_SOLVE
                | ffi::FULLMAG_FEM_GPU_OPERATOR_PIEZO_GAUSS_SOLVE,
        ] {
            assert!(
                NativeFemGpuExecutionReceipt::from_ffi(receipt_for(valid_mech)).is_ok(),
                "valid mechanics bit mask {valid_mech:#x} must be accepted"
            );
        }

        for invalid_mech in [
            ffi::FULLMAG_FEM_GPU_OPERATOR_MECHANICS_RHS_AND_PROJECTION
                | ffi::FULLMAG_FEM_GPU_OPERATOR_MECHANICS_DIRECT_SOLVE
                | ffi::FULLMAG_FEM_GPU_OPERATOR_MECHANICS_KRYLOV_AMG,
            ffi::FULLMAG_FEM_GPU_OPERATOR_MECHANICS_DIRECT_SOLVE,
            ffi::FULLMAG_FEM_GPU_OPERATOR_MECHANICS_FROZEN_FACTOR_PCG,
            ffi::FULLMAG_FEM_GPU_OPERATOR_MECHANICS_KRYLOV_AMG,
            ffi::FULLMAG_FEM_GPU_OPERATOR_PIEZO_GAUSS_SOLVE,
        ] {
            let err = NativeFemGpuExecutionReceipt::from_ffi(receipt_for(invalid_mech))
                .expect_err("conflicting or orphan mechanics bit mask must be rejected");
            assert!(
                err.message
                    .contains("conflicting_linear_solve_operator_bits"),
                "unexpected error for {invalid_mech:#x}: {}",
                err.message
            );
        }
    }

    #[test]
    fn gpu_demag_linear_solver_maps_native_values() {
        assert_eq!(
            gpu_demag_linear_solver_name(ffi::FULLMAG_FEM_GPU_DEMAG_LINEAR_SOLVER_UNAVAILABLE)
                .unwrap(),
            None
        );
        assert_eq!(
            gpu_demag_linear_solver_name(ffi::FULLMAG_FEM_GPU_DEMAG_LINEAR_SOLVER_HYPRE_KRYLOV)
                .unwrap(),
            Some("hypre_krylov")
        );
        assert_eq!(
            gpu_demag_linear_solver_name(ffi::FULLMAG_FEM_GPU_DEMAG_LINEAR_SOLVER_CUDSS_DIRECT)
                .unwrap(),
            Some("cudss_direct")
        );
        assert_eq!(
            gpu_demag_linear_solver_name(ffi::FULLMAG_FEM_GPU_DEMAG_LINEAR_SOLVER_CUDSS_FP32_REFINED)
                .unwrap(),
            Some("cudss_fp32_refined")
        );
        assert!(gpu_demag_linear_solver_name(4).is_err());

        assert_eq!(
            gpu_demag_solver_strategy_name(ffi::FULLMAG_FEM_GPU_DEMAG_SOLVER_STRATEGY_AUTO)
                .unwrap(),
            "auto"
        );
        assert_eq!(
            gpu_demag_solver_strategy_name(ffi::FULLMAG_FEM_GPU_DEMAG_SOLVER_STRATEGY_CG_AMG)
                .unwrap(),
            "cg_amg"
        );
        assert_eq!(
            gpu_demag_solver_strategy_name(ffi::FULLMAG_FEM_GPU_DEMAG_SOLVER_STRATEGY_CUDSS)
                .unwrap(),
            "cudss"
        );
        assert_eq!(
            gpu_demag_solver_strategy_name(ffi::FULLMAG_FEM_GPU_DEMAG_SOLVER_STRATEGY_CUDSS_FP32)
                .unwrap(),
            "cudss_fp32"
        );
        assert!(gpu_demag_solver_strategy_name(4).is_err());

        assert_eq!(
            gpu_demag_fallback_reason_name(ffi::FULLMAG_FEM_GPU_DEMAG_FALLBACK_NONE).unwrap(),
            None
        );
        assert_eq!(
            gpu_demag_fallback_reason_name(ffi::FULLMAG_FEM_GPU_DEMAG_FALLBACK_CUDSS_UNAVAILABLE)
                .unwrap(),
            Some("cudss_unavailable")
        );
        assert_eq!(
            gpu_demag_fallback_reason_name(
                ffi::FULLMAG_FEM_GPU_DEMAG_FALLBACK_CUDSS_FACTOR_EXCEEDS_VRAM_BUDGET
            )
            .unwrap(),
            Some("cudss_factor_exceeds_vram_budget")
        );
        assert_eq!(
            gpu_demag_fallback_reason_name(
                ffi::FULLMAG_FEM_GPU_DEMAG_FALLBACK_CUDSS_MEMORY_ESTIMATE_UNAVAILABLE
            )
            .unwrap(),
            Some("cudss_memory_estimate_unavailable")
        );
        assert!(gpu_demag_fallback_reason_name(4).is_err());

        let parsed = NativeFemGpuDemagLinearSolverProvenance::from_ffi(
            ffi::fullmag_fem_gpu_demag_linear_solver_provenance_v1 {
                requested_strategy: ffi::FULLMAG_FEM_GPU_DEMAG_SOLVER_STRATEGY_AUTO,
                resolved_linear_solver: ffi::FULLMAG_FEM_GPU_DEMAG_LINEAR_SOLVER_HYPRE_KRYLOV,
                fallback_reason:
                    ffi::FULLMAG_FEM_GPU_DEMAG_FALLBACK_CUDSS_FACTOR_EXCEEDS_VRAM_BUDGET,
                reserved: 0,
                estimated_device_peak_bytes: 1_000_000,
                device_budget_bytes: 500_000,
                factor_nnz: 0,
                factor_device_bytes: 0,
            },
        )
        .unwrap();
        assert_eq!(parsed.requested_strategy, "auto");
        assert_eq!(parsed.resolved_linear_solver, Some("hypre_krylov"));
        assert_eq!(
            parsed.fallback_reason,
            Some("cudss_factor_exceeds_vram_budget")
        );
        assert!(NativeFemGpuDemagLinearSolverProvenance::from_ffi(
            ffi::fullmag_fem_gpu_demag_linear_solver_provenance_v1 {
                reserved: 1,
                ..Default::default()
            },
        )
        .is_err());
    }

    /// The hand-written Rust mirror must match the public C header.
    #[test]
    fn gpu_operator_bits_and_linear_solver_values_mirror_the_c_header() {
        let header = include_str!("../../../../native/include/fullmag_fem.h");
        let mirrored: [(&str, u64); 18] = [
            ("FULLMAG_FEM_GPU_OPERATOR_EXCHANGE", ffi::FULLMAG_FEM_GPU_OPERATOR_EXCHANGE),
            ("FULLMAG_FEM_GPU_OPERATOR_DEMAG_RHS", ffi::FULLMAG_FEM_GPU_OPERATOR_DEMAG_RHS),
            ("FULLMAG_FEM_GPU_OPERATOR_DEMAG_SOLVE", ffi::FULLMAG_FEM_GPU_OPERATOR_DEMAG_SOLVE),
            ("FULLMAG_FEM_GPU_OPERATOR_DEMAG_RECOVERY", ffi::FULLMAG_FEM_GPU_OPERATOR_DEMAG_RECOVERY),
            ("FULLMAG_FEM_GPU_OPERATOR_LOCAL_FIELDS", ffi::FULLMAG_FEM_GPU_OPERATOR_LOCAL_FIELDS),
            ("FULLMAG_FEM_GPU_OPERATOR_DIRECT_TORQUES", ffi::FULLMAG_FEM_GPU_OPERATOR_DIRECT_TORQUES),
            ("FULLMAG_FEM_GPU_OPERATOR_LLG_RHS", ffi::FULLMAG_FEM_GPU_OPERATOR_LLG_RHS),
            ("FULLMAG_FEM_GPU_OPERATOR_RK_STEPPER", ffi::FULLMAG_FEM_GPU_OPERATOR_RK_STEPPER),
            ("FULLMAG_FEM_GPU_OPERATOR_REDUCTIONS", ffi::FULLMAG_FEM_GPU_OPERATOR_REDUCTIONS),
            ("FULLMAG_FEM_GPU_OPERATOR_PRECONDITIONER", ffi::FULLMAG_FEM_GPU_OPERATOR_PRECONDITIONER),
            (
                "FULLMAG_FEM_GPU_OPERATOR_PROJECTED_GRADIENT_BB",
                ffi::FULLMAG_FEM_GPU_OPERATOR_PROJECTED_GRADIENT_BB,
            ),
            ("FULLMAG_FEM_GPU_OPERATOR_NONLINEAR_CG", ffi::FULLMAG_FEM_GPU_OPERATOR_NONLINEAR_CG),
            ("FULLMAG_FEM_GPU_OPERATOR_DIRECT_SOLVE", ffi::FULLMAG_FEM_GPU_OPERATOR_DIRECT_SOLVE),
            (
                "FULLMAG_FEM_GPU_OPERATOR_MECHANICS_RHS_AND_PROJECTION",
                ffi::FULLMAG_FEM_GPU_OPERATOR_MECHANICS_RHS_AND_PROJECTION,
            ),
            (
                "FULLMAG_FEM_GPU_OPERATOR_MECHANICS_DIRECT_SOLVE",
                ffi::FULLMAG_FEM_GPU_OPERATOR_MECHANICS_DIRECT_SOLVE,
            ),
            (
                "FULLMAG_FEM_GPU_OPERATOR_MECHANICS_FROZEN_FACTOR_PCG",
                ffi::FULLMAG_FEM_GPU_OPERATOR_MECHANICS_FROZEN_FACTOR_PCG,
            ),
            (
                "FULLMAG_FEM_GPU_OPERATOR_MECHANICS_KRYLOV_AMG",
                ffi::FULLMAG_FEM_GPU_OPERATOR_MECHANICS_KRYLOV_AMG,
            ),
            (
                "FULLMAG_FEM_GPU_OPERATOR_PIEZO_GAUSS_SOLVE",
                ffi::FULLMAG_FEM_GPU_OPERATOR_PIEZO_GAUSS_SOLVE,
            ),
        ];
        let mut union = 0_u64;
        for (name, value) in mirrored {
            let shift = value.trailing_zeros();
            assert_eq!(value, 1_u64 << shift, "{name} must be one bit");
            let definition = format!("#define {name} (UINT64_C(1) << {shift})");
            assert!(header.contains(&definition), "header must define {definition}");
            union |= value;
        }
        assert_eq!(union, FEM_GPU_KNOWN_OPERATOR_MASK);
        assert_eq!(
            header.matches("#define FULLMAG_FEM_GPU_OPERATOR_").count(),
            mirrored.len(),
            "every public operator bit must be mirrored"
        );
        for (name, value) in [
            (
                "FULLMAG_FEM_GPU_DEMAG_LINEAR_SOLVER_UNAVAILABLE",
                ffi::FULLMAG_FEM_GPU_DEMAG_LINEAR_SOLVER_UNAVAILABLE,
            ),
            (
                "FULLMAG_FEM_GPU_DEMAG_LINEAR_SOLVER_HYPRE_KRYLOV",
                ffi::FULLMAG_FEM_GPU_DEMAG_LINEAR_SOLVER_HYPRE_KRYLOV,
            ),
            (
                "FULLMAG_FEM_GPU_DEMAG_LINEAR_SOLVER_CUDSS_DIRECT",
                ffi::FULLMAG_FEM_GPU_DEMAG_LINEAR_SOLVER_CUDSS_DIRECT,
            ),
            (
                "FULLMAG_FEM_GPU_DEMAG_LINEAR_SOLVER_CUDSS_FP32_REFINED",
                ffi::FULLMAG_FEM_GPU_DEMAG_LINEAR_SOLVER_CUDSS_FP32_REFINED,
            ),
            (
                "FULLMAG_FEM_GPU_DEMAG_SOLVER_STRATEGY_AUTO",
                ffi::FULLMAG_FEM_GPU_DEMAG_SOLVER_STRATEGY_AUTO,
            ),
            (
                "FULLMAG_FEM_GPU_DEMAG_SOLVER_STRATEGY_CG_AMG",
                ffi::FULLMAG_FEM_GPU_DEMAG_SOLVER_STRATEGY_CG_AMG,
            ),
            (
                "FULLMAG_FEM_GPU_DEMAG_SOLVER_STRATEGY_CUDSS",
                ffi::FULLMAG_FEM_GPU_DEMAG_SOLVER_STRATEGY_CUDSS,
            ),
            (
                "FULLMAG_FEM_GPU_DEMAG_SOLVER_STRATEGY_CUDSS_FP32",
                ffi::FULLMAG_FEM_GPU_DEMAG_SOLVER_STRATEGY_CUDSS_FP32,
            ),
            (
                "FULLMAG_FEM_GPU_DEMAG_FALLBACK_NONE",
                ffi::FULLMAG_FEM_GPU_DEMAG_FALLBACK_NONE,
            ),
            (
                "FULLMAG_FEM_GPU_DEMAG_FALLBACK_CUDSS_UNAVAILABLE",
                ffi::FULLMAG_FEM_GPU_DEMAG_FALLBACK_CUDSS_UNAVAILABLE,
            ),
            (
                "FULLMAG_FEM_GPU_DEMAG_FALLBACK_CUDSS_FACTOR_EXCEEDS_VRAM_BUDGET",
                ffi::FULLMAG_FEM_GPU_DEMAG_FALLBACK_CUDSS_FACTOR_EXCEEDS_VRAM_BUDGET,
            ),
            (
                "FULLMAG_FEM_GPU_DEMAG_FALLBACK_CUDSS_MEMORY_ESTIMATE_UNAVAILABLE",
                ffi::FULLMAG_FEM_GPU_DEMAG_FALLBACK_CUDSS_MEMORY_ESTIMATE_UNAVAILABLE,
            ),
        ] {
            let definition = format!("{name} = {value},");
            assert!(header.contains(&definition), "header must define {definition}");
        }
    }

    #[test]
    fn gpu_execution_receipt_rejects_unknown_abi_values_and_operator_bits() {
        for mutation in 0..4 {
            let mut raw = execution_receipt_fixture();
            match mutation {
                0 => raw.execution_class = u32::MAX,
                1 => raw.precision = u32::MAX,
                2 => raw.integrator = u32::MAX,
                3 => raw.executed_unknown_operator_mask = 1 << 63,
                _ => unreachable!(),
            }
            assert!(NativeFemGpuExecutionReceipt::from_ffi(raw).is_err());
        }
    }

    #[test]
    fn performance_snapshot_maps_and_validates_native_evidence() {
        let mut raw = ffi::fullmag_fem_gpu_performance_snapshot_v1 {
            abi_version: FEM_GPU_PERFORMANCE_SNAPSHOT_ABI_V1,
            struct_size: FEM_GPU_PERFORMANCE_SNAPSHOT_V1_SIZE,
            available: 1,
            execution_class:
                ffi::fullmag_fem_gpu_execution_class_v1::FULLMAG_FEM_GPU_EXECUTION_DEVICE_RESIDENT
                    as u32,
            precision: ffi::fullmag_fem_precision::FULLMAG_FEM_PRECISION_DOUBLE as u32,
            integrator: ffi::fullmag_fem_integrator::FULLMAG_FEM_INTEGRATOR_RK23_BS as u32,
            device_ordinal: 0,
            completed_step: 1,
            completed_attempt_count: 1,
            physical_rhs_evaluations: 4,
            accepted_rhs_evaluations: 3,
            physical_device_to_device_bytes: 96,
            accepted_device_to_device_bytes: 72,
            ..Default::default()
        };
        let parsed = NativeFemGpuPerformanceSnapshot::from_ffi(raw).unwrap();
        assert!(parsed.abi_is_current());
        assert_eq!(
            parsed.summary.execution_class,
            FemGpuExecutionClass::DeviceResident
        );
        assert_eq!(parsed.summary.accepted_rhs_evaluations, 3);
        raw.available = 0;
        assert!(NativeFemGpuPerformanceSnapshot::from_ffi(raw).is_err());
    }

    fn metric_name(name: &str) -> [i8; 64] {
        let mut buffer = [0; 64];
        for (slot, byte) in buffer.iter_mut().zip(name.as_bytes()) {
            *slot = *byte as i8;
        }
        buffer
    }

    #[test]
    fn stage_completion_from_ffi_maps_metric_completion() {
        let completion = stage_completion_from_ffi(ffi::fullmag_fem_stage_completion {
            has_reason: 1,
            reason: ffi::fullmag_fem_stage_stop_reason::FULLMAG_FEM_STAGE_STOP_REASON_ENERGY as i32,
            has_metric_name: 1,
            metric_name: metric_name("energy_delta_j"),
            metric_value: 1.0e-21,
            threshold: 1.0e-20,
            ..Default::default()
        })
        .expect("completion should map when reason is present");

        assert_eq!(completion.status, "completed");
        assert!(completion.converged);
        assert_eq!(completion.reason, Some(StageStopReason::Energy));
        assert_eq!(
            completion.metric,
            Some(fullmag_ir::StageMetricKind::TotalEnergyPlateauRangeJ)
        );
        assert_eq!(
            completion.metric_name.as_deref(),
            Some("total_energy_plateau_range_J")
        );
        assert_eq!(completion.metric_value, Some(1.0e-21));
        assert_eq!(completion.threshold, Some(1.0e-20));
    }

    #[test]
    fn stage_completion_from_ffi_maps_max_steps_as_non_converged() {
        let completion = stage_completion_from_ffi(ffi::fullmag_fem_stage_completion {
            has_reason: 1,
            reason: ffi::fullmag_fem_stage_stop_reason::FULLMAG_FEM_STAGE_STOP_REASON_MAX_STEPS
                as i32,
            has_metric_name: 1,
            metric_name: metric_name("steps"),
            metric_value: 50_000.0,
            threshold: 50_000.0,
            ..Default::default()
        })
        .expect("max-steps completion should map");

        assert_eq!(completion.status, "completed");
        assert!(!completion.converged);
        assert_eq!(completion.metric, Some(fullmag_ir::StageMetricKind::Steps));
        assert_eq!(completion.metric_name.as_deref(), Some("steps"));
    }

    #[test]
    fn stage_completion_from_ffi_maps_backend_error_as_failed() {
        let completion = stage_completion_from_ffi(ffi::fullmag_fem_stage_completion {
            has_reason: 1,
            reason: ffi::fullmag_fem_stage_stop_reason::FULLMAG_FEM_STAGE_STOP_REASON_BACKEND_ERROR
                as i32,
            has_metric_name: 0,
            metric_name: [0; 64],
            metric_value: 0.0,
            threshold: 0.0,
            ..Default::default()
        })
        .expect("backend-error completion should map");

        assert_eq!(completion.status, "failed");
        assert!(!completion.converged);
        assert_eq!(completion.reason, Some(StageStopReason::BackendError));
        assert_eq!(completion.metric, None);
    }

    #[test]
    fn stage_completion_from_ffi_maps_torque_as_converged() {
        let completion = stage_completion_from_ffi(ffi::fullmag_fem_stage_completion {
            has_reason: 1,
            reason: ffi::fullmag_fem_stage_stop_reason::FULLMAG_FEM_STAGE_STOP_REASON_TORQUE as i32,
            has_metric_name: 1,
            metric_name: metric_name("max_torque_apm"),
            metric_value: 0.0,
            threshold: 1.0e-4,
            ..Default::default()
        })
        .expect("torque completion should map");

        assert_eq!(completion.status, "completed");
        assert!(completion.converged);
        assert_eq!(
            completion.metric,
            Some(fullmag_ir::StageMetricKind::MaxTorqueApm)
        );
        assert_eq!(completion.metric_value, Some(0.0));
    }

    #[test]
    fn stage_completion_from_ffi_maps_gradient_completion() {
        let completion = stage_completion_from_ffi(ffi::fullmag_fem_stage_completion {
            has_reason: 1,
            reason: ffi::fullmag_fem_stage_stop_reason::FULLMAG_FEM_STAGE_STOP_REASON_GRADIENT
                as i32,
            has_metric_name: 1,
            metric_name: metric_name("tangent_gradient_norm_sq"),
            metric_value: 0.0,
            threshold: 1.0e-30,
            ..Default::default()
        })
        .expect("gradient completion should map when reason is present");

        assert_eq!(completion.status, "failed");
        assert!(!completion.converged);
        assert_eq!(completion.reason, Some(StageStopReason::Gradient));
        assert_eq!(
            completion.metric,
            Some(fullmag_ir::StageMetricKind::NumericalStagnation)
        );
        assert_eq!(
            completion.metric_name.as_deref(),
            Some("numerical_stagnation")
        );
        assert_eq!(completion.metric_value, Some(0.0));
        assert_eq!(completion.threshold, Some(1.0e-30));
    }

    #[test]
    fn stage_completion_from_ffi_maps_representability_stationary_without_convergence() {
        let completion = stage_completion_from_ffi(ffi::fullmag_fem_stage_completion {
            has_reason: 1,
            reason: ffi::fullmag_fem_stage_stop_reason::FULLMAG_FEM_STAGE_STOP_REASON_GRADIENT
                as i32,
            has_metric_name: 1,
            metric_name: metric_name("representability_stationary"),
            metric_value: 1.0,
            threshold: 1.0,
            ..Default::default()
        })
        .expect("representability-stationary completion should map");

        assert_eq!(completion.status, "completed");
        assert!(!completion.converged);
        assert_eq!(completion.reason, Some(StageStopReason::Gradient));
        assert_eq!(
            completion.metric,
            Some(fullmag_ir::StageMetricKind::NumericalStagnation)
        );
        assert_eq!(
            completion.metric_name.as_deref(),
            Some("representability_stationary")
        );
        assert_eq!(completion.metric_value, Some(1.0));
        assert_eq!(completion.threshold, Some(1.0));
    }

    #[test]
    fn stage_completion_from_ffi_omits_empty_completion() {
        let completion = stage_completion_from_ffi(ffi::fullmag_fem_stage_completion {
            has_reason: 0,
            reason: 0,
            has_metric_name: 0,
            metric_name: [0; 64],
            metric_value: 0.0,
            threshold: 0.0,
            ..Default::default()
        });

        assert!(completion.is_none());
    }
}
