//! Immutable evidence for the static FEM periodic lane that completed a run.
//!
//! The accepted worker uses this record together with the bounded preflight
//! classifier below. It does not treat a capability prediction as evidence:
//! dispatch emits this artifact only after the selected native lane returns a
//! completed result.

use crate::dispatch::{FemStaticPbcDecision, FemStaticPbcLane};
use crate::types::{fem_mesh_topology_fingerprint, AuxiliaryArtifact, FemMeshPayload, RunError};
use fullmag_ir::FemPlanIR;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const FEM_STATIC_PBC_LANE_ATTESTATION_V1: &str = "fullmag.fem.static_pbc_lane_attestation.v1";
pub const FEM_STATIC_PBC_LANE_ATTESTATION_RELATIVE_PATH: &str =
    "diagnostics/fem_static_pbc_lane_attestation.v1.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FemStaticPbcNativeLane {
    NativeExchangeOnly,
    NativeAnisotropy,
    NativeDemagPoisson,
}

/// A completed native dispatch decision bound to the exact FEM plan and mesh.
/// This artifact is absent for nonperiodic runs and for every reference or
/// unsupported periodic lane.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FemStaticPbcLaneAttestationV1 {
    pub schema_version: String,
    pub lane: FemStaticPbcNativeLane,
    pub source_plan_sha256: String,
    pub source_mesh_topology_sha256: String,
    pub periodic_node_pair_count: usize,
    pub execution_engine: String,
    pub precision: String,
    pub native_dispatch_completed: bool,
}

fn run_error(message: impl Into<String>) -> RunError {
    RunError {
        message: message.into(),
    }
}

fn sha256(bytes: &[u8]) -> String {
    format!("sha256:{:x}", Sha256::digest(bytes))
}

fn lane_from_decision(
    decision: &FemStaticPbcDecision,
) -> Result<FemStaticPbcNativeLane, RunError> {
    match decision.lane {
        FemStaticPbcLane::NativeExchangeOnly => Ok(FemStaticPbcNativeLane::NativeExchangeOnly),
        FemStaticPbcLane::NativeAnisotropy => Ok(FemStaticPbcNativeLane::NativeAnisotropy),
        FemStaticPbcLane::NativeDemagPoisson => Ok(FemStaticPbcNativeLane::NativeDemagPoisson),
        FemStaticPbcLane::ReferenceReduction => Err(run_error(
            "accepted_fem_static_pbc_reference_reduction_forbidden",
        )),
        FemStaticPbcLane::Unsupported => Err(run_error(format!(
            "accepted_fem_static_pbc_unsupported: {} ({})",
            decision.reason.as_deref().unwrap_or("unsupported lane"),
            decision.unsupported_interactions.join(", ")
        ))),
        FemStaticPbcLane::None => Err(run_error(
            "accepted_fem_static_pbc_attestation_requires_periodic_pairs",
        )),
    }
}

/// Resolve the same private dispatcher decision used by the active FEM run
/// path. Periodic reference reduction and unsupported terms fail closed.
pub fn accepted_fem_static_pbc_lane(
    plan: &FemPlanIR,
) -> Result<Option<FemStaticPbcNativeLane>, RunError> {
    if plan.mesh.periodic_node_pairs.is_empty() {
        return Ok(None);
    }
    let decision = crate::dispatch::fem_static_periodic_decision(plan);
    lane_from_decision(&decision).map(Some)
}

impl FemStaticPbcLaneAttestationV1 {
    /// Called only from the active native dispatch after it has returned a
    /// completed result. The decision argument is the exact lane selected by
    /// that dispatch invocation.
    pub(crate) fn from_completed_native_dispatch(
        plan: &FemPlanIR,
        decision: &FemStaticPbcDecision,
        execution_engine: &str,
        precision: &str,
    ) -> Result<Self, RunError> {
        if plan.mesh.periodic_node_pairs.is_empty() {
            return Err(run_error(
                "accepted_fem_static_pbc_attestation_requires_periodic_pairs",
            ));
        }
        let lane = lane_from_decision(decision)?;
        if !matches!(execution_engine, "fem_cpu_native" | "fem_native_gpu")
            || !matches!(precision, "double" | "single")
        {
            return Err(run_error(
                "accepted_fem_static_pbc_attestation_runtime_identity_invalid",
            ));
        }
        let plan_bytes = serde_json::to_vec(plan).map_err(|error| {
            run_error(format!("fem_static_pbc_plan_serialization_failed: {error}"))
        })?;
        let mesh = FemMeshPayload::from(plan);
        Ok(Self {
            schema_version: FEM_STATIC_PBC_LANE_ATTESTATION_V1.to_string(),
            lane,
            source_plan_sha256: sha256(&plan_bytes),
            source_mesh_topology_sha256: fem_mesh_topology_fingerprint(&mesh),
            periodic_node_pair_count: plan.mesh.periodic_node_pairs.len(),
            execution_engine: execution_engine.to_string(),
            precision: precision.to_string(),
            native_dispatch_completed: true,
        })
    }

    pub(crate) fn auxiliary_artifact(&self) -> Result<AuxiliaryArtifact, RunError> {
        let bytes = serde_json::to_vec_pretty(self).map_err(|error| {
            run_error(format!("fem_static_pbc_attestation_serialization_failed: {error}"))
        })?;
        Ok(AuxiliaryArtifact {
            relative_path: FEM_STATIC_PBC_LANE_ATTESTATION_RELATIVE_PATH.to_string(),
            bytes,
        })
    }

    pub fn validate_for_plan(
        &self,
        plan: &FemPlanIR,
        expected_execution_engine: &str,
        expected_precision: &str,
    ) -> Result<(), RunError> {
        let expected_lane = accepted_fem_static_pbc_lane(plan)?;
        let Some(expected_lane) = expected_lane else {
            return Err(run_error(
                "fem_static_pbc_attestation_used_for_nonperiodic_plan",
            ));
        };
        let plan_bytes = serde_json::to_vec(plan).map_err(|error| {
            run_error(format!("fem_static_pbc_plan_serialization_failed: {error}"))
        })?;
        let mesh = FemMeshPayload::from(plan);
        if self.schema_version != FEM_STATIC_PBC_LANE_ATTESTATION_V1
            || self.lane != expected_lane
            || self.source_plan_sha256 != sha256(&plan_bytes)
            || self.source_mesh_topology_sha256 != fem_mesh_topology_fingerprint(&mesh)
            || self.periodic_node_pair_count != plan.mesh.periodic_node_pairs.len()
            || self.execution_engine != expected_execution_engine
            || self.precision != expected_precision
            || !self.native_dispatch_completed
        {
            return Err(run_error(
                "fem_static_pbc_attestation_plan_lane_or_runtime_mismatch",
            ));
        }
        Ok(())
    }
}

/// Parse the exact runner artifact, require its canonical JSON representation,
/// and validate that it describes the supplied periodic source plan.
pub fn decode_and_validate_fem_static_pbc_lane_attestation_v1(
    bytes: &[u8],
    plan: &FemPlanIR,
    expected_execution_engine: &str,
    expected_precision: &str,
) -> Result<FemStaticPbcLaneAttestationV1, RunError> {
    let attestation: FemStaticPbcLaneAttestationV1 =
        serde_json::from_slice(bytes).map_err(|error| {
            run_error(format!(
                "fem_static_pbc_attestation_decode_failed: {error}"
            ))
        })?;
    let canonical = serde_json::to_vec_pretty(&attestation).map_err(|error| {
        run_error(format!("fem_static_pbc_attestation_serialization_failed: {error}"))
    })?;
    if canonical != bytes {
        return Err(run_error("fem_static_pbc_attestation_json_not_canonical"));
    }
    attestation.validate_for_plan(plan, expected_execution_engine, expected_precision)?;
    Ok(attestation)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn static_pbc_lane_mapping_fails_closed_for_reference_and_unsupported() {
        let reference = FemStaticPbcDecision {
            lane: FemStaticPbcLane::ReferenceReduction,
            reason: Some("reduction required".into()),
            unsupported_interactions: Vec::new(),
        };
        assert!(lane_from_decision(&reference).is_err());

        let unsupported = FemStaticPbcDecision {
            lane: FemStaticPbcLane::Unsupported,
            reason: Some("thermal noise".into()),
            unsupported_interactions: vec!["thermal_noise".into()],
        };
        assert!(lane_from_decision(&unsupported).is_err());
    }
}
