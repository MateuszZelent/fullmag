//! Accepted FEM GPU state identity.
//!
//! This envelope is deliberately separate from the FEM CPU accepted state.
//! It consumes the application-decoded native snapshot, the typed native GPU
//! execution receipt, and the host allocation's already validated device UUID.
//! It never infers device identity from a plan or from a CPU-compatible field.

use fullmag_application::MagnetizationStateArtifact;
use fullmag_quantities::{
    accepted_state_digests, AcceptedPrimaryCarrier, AcceptedStateGeneration, AcceptedStateId,
    AcceptedStateRef, ObservationClock,
};
use fullmag_runner::{FemGpuExecutionReceipt, FemGpuMinimizerExecutionReceipt};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

pub const FEM_GPU_ACCEPTED_STATE_SNAPSHOT_SCHEMA: &str =
    "fullmag.fem.gpu.accepted-state-snapshot.v1";
pub const FEM_GPU_ACCEPTED_STATE_SNAPSHOT_FILE: &str =
    "solver/fem_gpu_accepted_state_snapshot.v1.json";

pub const FEM_GPU_NATIVE_LOCAL_NODE_VALUES_CARRIER: &str =
    "fem.gpu.native-local-node-values-f64le.v1";
pub const FEM_GPU_NATIVE_LOCAL_NODE_MAP_CARRIER: &str = "fem.gpu.native-local-node-map.v1";
pub const FEM_GPU_NATIVE_INDEXED_GEOMETRY_CARRIER: &str = "fem.gpu.native-indexed-geometry.v1";
pub const FEM_GPU_EXECUTION_RECEIPT_CARRIER: &str = "fem.gpu.execution-receipt.v1";

const FEM_GPU_PRIMARY_CARRIERS: [&str; 4] = [
    FEM_GPU_NATIVE_LOCAL_NODE_VALUES_CARRIER,
    FEM_GPU_NATIVE_LOCAL_NODE_MAP_CARRIER,
    FEM_GPU_NATIVE_INDEXED_GEOMETRY_CARRIER,
    FEM_GPU_EXECUTION_RECEIPT_CARRIER,
];
const FEM_GPU_EXECUTION_IDENTITY_FORMAT: &[u8] = b"fullmag.fem.gpu.execution-identity.v1";
const MAX_GPU_UUID_BYTES: usize = 256;

/// Accepted-state identity for one completed native FEM GPU endpoint.
///
/// The payload remains in the typed study artifact. This compact envelope
/// binds its native values, node map, indexed geometry, and the exact device
/// execution evidence without duplicating the state-sized payload.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct FemGpuAcceptedStateSnapshotV1 {
    pub schema_version: String,
    pub clock: ObservationClock,
    pub values_sha256: String,
    pub native_node_map_sha256: String,
    pub native_indexed_geometry_sha256: String,
    pub gpu_uuid: String,
    pub gpu_execution_receipt_sha256: String,
    pub gpu_execution_identity_sha256: String,
    pub clock_digest: String,
    pub state_digest: String,
    pub primary_carrier_ids: Vec<String>,
}

impl FemGpuAcceptedStateSnapshotV1 {
    /// Build the accepted state only from a native GPU FEM field and a device
    /// UUID already validated by the host allocation boundary.
    pub(crate) fn from_magnetization_state(
        state: &MagnetizationStateArtifact,
        gpu_uuid: &str,
        probe: Option<&crate::accepted_fem_state::AcceptedFemStaticProbe>,
    ) -> Result<Self, String> {
        validate_gpu_uuid(gpu_uuid)?;
        if state.layout.get("backend").and_then(Value::as_str) != Some("fem")
            || state.layout.get("fe_order").and_then(Value::as_u64) != Some(1)
            || state
                .layout
                .get("n_nodes")
                .and_then(Value::as_u64)
                .and_then(|count| usize::try_from(count).ok())
                != Some(state.values.len())
        {
            return Err("accepted FEM GPU state requires H1/P1 nodal layout".into());
        }
        if fullmag_application::decode_magnetization_field_semantics(state)
            .map_err(|error| error.to_string())?
            .is_none()
        {
            return Err(
                "accepted FEM GPU state requires explicit H1/P1 field_semantics metadata".into(),
            );
        }

        let provenance = &state.provenance;
        if provenance.get("execution_engine").and_then(Value::as_str) != Some("fem_native_gpu")
            || provenance
                .get("resolved_execution_engine")
                .and_then(Value::as_str)
                .is_some_and(|engine| engine != "fem_native_gpu")
            || provenance.get("execution_mode").and_then(Value::as_str) != Some("strict")
            || provenance
                .get("resolved_fallback")
                .is_some_and(|fallback| !fallback.is_null())
            || provenance
                .get("lossy_fallback_used")
                .and_then(Value::as_bool)
                .unwrap_or(false)
        {
            return Err(
                "accepted FEM GPU state has non-native, non-strict, or fallback provenance".into(),
            );
        }

        let gpu_execution_receipt_sha256 = if let Some(value) = provenance
            .get("fem_gpu_minimizer_execution_receipt")
            .filter(|value| !value.is_null())
        {
            let receipt: FemGpuMinimizerExecutionReceipt =
                serde_json::from_value(value.clone()).map_err(|error| error.to_string())?;
            if provenance.get("requested_energy_minimizer").and_then(Value::as_str)
                != Some(receipt.algorithm.as_str())
                || provenance.get("resolved_energy_minimizer").and_then(Value::as_str)
                    != Some(receipt.algorithm.as_str())
                || provenance.get("fem_gpu_execution_receipt").is_some_and(|value| !value.is_null())
            {
                return Err("accepted FEM GPU minimizer receipt differs from its algorithm provenance".into());
            }
            receipt.validate_strict_device()
                .map_err(|error| format!("native FEM GPU minimizer receipt rejected: {error}"))?;
            canonical_receipt_sha256(&receipt)?
        } else {
            if matches!(
                provenance.get("resolved_energy_minimizer").and_then(Value::as_str),
                Some("projected_gradient_bb" | "nonlinear_cg")
            ) {
                return Err("accepted FEM GPU minimizer has no native minimizer execution receipt".into());
            }
            let receipt: FemGpuExecutionReceipt = provenance
                .get("fem_gpu_execution_receipt")
                .ok_or_else(|| "accepted FEM GPU state has no native GPU execution receipt".to_string())
                .and_then(|value| {
                    serde_json::from_value(value.clone()).map_err(|error| error.to_string())
                })?;
            if receipt.requested != "strict_device"
                || receipt.precision != "double"
                || receipt.device_ordinal != 0
            {
                return Err("accepted FEM GPU state requires strict_device double precision on device ordinal 0".into());
            }
            match probe {
                Some(probe) => receipt.validate_strict_static_probe(probe.quantity),
                None => receipt.validate_strict_device(),
            }
            .map_err(|error| format!("native FEM GPU receipt rejected: {error}"))?;
            canonical_receipt_sha256(&receipt)?
        };

        let native_snapshot = state
            .native_state_snapshot
            .as_ref()
            .ok_or_else(|| "accepted FEM GPU state has no native snapshot receipt".to_string())?;
        let map = state
            .native_node_map
            .as_ref()
            .ok_or_else(|| "accepted FEM GPU state has no native node map".to_string())?;
        native_snapshot.validate_snapshot(
            state.step,
            state.time_s,
            state.solver_dt_s,
            &state.values,
        )?;
        native_snapshot.validate_node_map(Some(map))?;
        let native_node_map_sha256 = native_snapshot
            .native_node_map_sha256
            .as_deref()
            .ok_or_else(|| "native snapshot receipt has no node-map digest".to_string())?;
        let native_indexed_geometry_sha256 = native_snapshot
            .native_indexed_geometry_sha256
            .as_deref()
            .ok_or_else(|| "native snapshot receipt has no indexed-geometry digest".to_string())?;
        let dt_seconds = crate::accepted_fem_state::accepted_fem_clock_dt_seconds(state, probe)?;
        if !native_snapshot.snapshot_time_s.is_finite()
            || native_snapshot.snapshot_time_s < 0.0
            || !native_snapshot.snapshot_solver_dt_s.is_finite()
            || !fullmag_quantities::is_canonical_sha256(&native_snapshot.values_sha256)
            || !fullmag_quantities::is_canonical_sha256(native_node_map_sha256)
            || !fullmag_quantities::is_canonical_sha256(native_indexed_geometry_sha256)
        {
            return Err(
                "accepted FEM GPU final state requires a valid native time and canonical native digests".into(),
            );
        }
        if map.content_sha256()? != native_node_map_sha256 {
            return Err("native node map differs from its snapshot receipt".into());
        }

        let gpu_execution_identity =
            execution_identity_carrier_bytes(&gpu_execution_receipt_sha256, gpu_uuid);
        let gpu_execution_identity_sha256 = sha256_bytes(&gpu_execution_identity);
        let clock = ObservationClock {
            accepted_step: native_snapshot.snapshot_step,
            time_seconds: native_snapshot.snapshot_time_s,
            dt_seconds,
        };
        let digests = accepted_state_digests(
            clock,
            &[
                AcceptedPrimaryCarrier {
                    carrier_id: FEM_GPU_NATIVE_LOCAL_NODE_VALUES_CARRIER,
                    canonical_bytes: native_snapshot.values_sha256.as_bytes(),
                },
                AcceptedPrimaryCarrier {
                    carrier_id: FEM_GPU_NATIVE_LOCAL_NODE_MAP_CARRIER,
                    canonical_bytes: native_node_map_sha256.as_bytes(),
                },
                AcceptedPrimaryCarrier {
                    carrier_id: FEM_GPU_NATIVE_INDEXED_GEOMETRY_CARRIER,
                    canonical_bytes: native_indexed_geometry_sha256.as_bytes(),
                },
                AcceptedPrimaryCarrier {
                    carrier_id: FEM_GPU_EXECUTION_RECEIPT_CARRIER,
                    canonical_bytes: &gpu_execution_identity,
                },
            ],
        )
        .map_err(|error| error.to_string())?;
        let snapshot = Self {
            schema_version: FEM_GPU_ACCEPTED_STATE_SNAPSHOT_SCHEMA.into(),
            clock,
            values_sha256: native_snapshot.values_sha256.clone(),
            native_node_map_sha256: native_node_map_sha256.into(),
            native_indexed_geometry_sha256: native_indexed_geometry_sha256.into(),
            gpu_uuid: gpu_uuid.into(),
            gpu_execution_receipt_sha256,
            gpu_execution_identity_sha256,
            clock_digest: digests.clock_digest,
            state_digest: digests.state_digest,
            primary_carrier_ids: FEM_GPU_PRIMARY_CARRIERS
                .iter()
                .map(|carrier| (*carrier).to_owned())
                .collect(),
        };
        snapshot.validate()?;
        Ok(snapshot)
    }

    pub(crate) fn validate(&self) -> Result<(), String> {
        if self.schema_version != FEM_GPU_ACCEPTED_STATE_SNAPSHOT_SCHEMA
            || !fullmag_quantities::is_canonical_sha256(&self.values_sha256)
            || !fullmag_quantities::is_canonical_sha256(&self.native_node_map_sha256)
            || !fullmag_quantities::is_canonical_sha256(&self.native_indexed_geometry_sha256)
            || !fullmag_quantities::is_canonical_sha256(&self.gpu_execution_receipt_sha256)
            || !fullmag_quantities::is_canonical_sha256(&self.gpu_execution_identity_sha256)
            || self.primary_carrier_ids
                != FEM_GPU_PRIMARY_CARRIERS
                    .iter()
                    .map(|carrier| (*carrier).to_owned())
                    .collect::<Vec<_>>()
        {
            return Err("invalid accepted FEM GPU state snapshot identity".into());
        }
        validate_gpu_uuid(&self.gpu_uuid)?;
        let execution_identity =
            execution_identity_carrier_bytes(&self.gpu_execution_receipt_sha256, &self.gpu_uuid);
        if sha256_bytes(&execution_identity) != self.gpu_execution_identity_sha256 {
            return Err(
                "accepted FEM GPU execution identity digest does not match its receipt or device UUID".into(),
            );
        }
        let digests = accepted_state_digests(
            self.clock,
            &[
                AcceptedPrimaryCarrier {
                    carrier_id: FEM_GPU_NATIVE_LOCAL_NODE_VALUES_CARRIER,
                    canonical_bytes: self.values_sha256.as_bytes(),
                },
                AcceptedPrimaryCarrier {
                    carrier_id: FEM_GPU_NATIVE_LOCAL_NODE_MAP_CARRIER,
                    canonical_bytes: self.native_node_map_sha256.as_bytes(),
                },
                AcceptedPrimaryCarrier {
                    carrier_id: FEM_GPU_NATIVE_INDEXED_GEOMETRY_CARRIER,
                    canonical_bytes: self.native_indexed_geometry_sha256.as_bytes(),
                },
                AcceptedPrimaryCarrier {
                    carrier_id: FEM_GPU_EXECUTION_RECEIPT_CARRIER,
                    canonical_bytes: &execution_identity,
                },
            ],
        )
        .map_err(|error| error.to_string())?;
        if self.clock_digest != digests.clock_digest || self.state_digest != digests.state_digest {
            return Err("accepted FEM GPU state digest does not match its carriers".into());
        }
        Ok(())
    }

    pub(crate) fn to_accepted_state_ref(
        &self,
        run_id: &str,
        stage_id: &str,
        runtime_epoch: u64,
        domain_digest: &str,
        plan_digest: &str,
    ) -> Result<AcceptedStateRef, String> {
        self.validate()?;
        if domain_digest.is_empty() || plan_digest.is_empty() {
            return Err("accepted FEM GPU state requires domain and plan digests".into());
        }
        let execution_identity =
            execution_identity_carrier_bytes(&self.gpu_execution_receipt_sha256, &self.gpu_uuid);
        let identity = AcceptedStateId::from_canonical_state(
            run_id.to_owned(),
            Some(stage_id.to_owned()),
            self.clock,
            &[
                AcceptedPrimaryCarrier {
                    carrier_id: FEM_GPU_NATIVE_LOCAL_NODE_VALUES_CARRIER,
                    canonical_bytes: self.values_sha256.as_bytes(),
                },
                AcceptedPrimaryCarrier {
                    carrier_id: FEM_GPU_NATIVE_LOCAL_NODE_MAP_CARRIER,
                    canonical_bytes: self.native_node_map_sha256.as_bytes(),
                },
                AcceptedPrimaryCarrier {
                    carrier_id: FEM_GPU_NATIVE_INDEXED_GEOMETRY_CARRIER,
                    canonical_bytes: self.native_indexed_geometry_sha256.as_bytes(),
                },
                AcceptedPrimaryCarrier {
                    carrier_id: FEM_GPU_EXECUTION_RECEIPT_CARRIER,
                    canonical_bytes: &execution_identity,
                },
            ],
            domain_digest.to_owned(),
            plan_digest.to_owned(),
        )
        .map_err(|error| error.to_string())?;
        Ok(AcceptedStateRef {
            id: identity,
            generation: AcceptedStateGeneration {
                runtime_epoch,
                accepted_revision: self.clock.accepted_step,
            },
        })
    }
}

fn validate_gpu_uuid(gpu_uuid: &str) -> Result<(), String> {
    if gpu_uuid.is_empty()
        || gpu_uuid.len() > MAX_GPU_UUID_BYTES
        || gpu_uuid
            .bytes()
            .any(|byte| byte.is_ascii_control() || byte.is_ascii_whitespace())
    {
        return Err("accepted FEM GPU state requires a canonical non-empty device UUID".into());
    }
    Ok(())
}

fn canonical_receipt_sha256(receipt: &impl Serialize) -> Result<String, String> {
    let value = serde_json::to_value(receipt).map_err(|error| error.to_string())?;
    Ok(format!(
        "sha256:{}",
        fullmag_session::canonical_json_sha256(&value)
    ))
}

fn execution_identity_carrier_bytes(receipt_sha256: &str, gpu_uuid: &str) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(
        FEM_GPU_EXECUTION_IDENTITY_FORMAT.len() + receipt_sha256.len() + gpu_uuid.len() + 24,
    );
    push_length_prefixed(&mut bytes, FEM_GPU_EXECUTION_IDENTITY_FORMAT);
    push_length_prefixed(&mut bytes, receipt_sha256.as_bytes());
    push_length_prefixed(&mut bytes, gpu_uuid.as_bytes());
    bytes
}

fn push_length_prefixed(bytes: &mut Vec<u8>, value: &[u8]) {
    bytes.extend_from_slice(&(value.len() as u64).to_be_bytes());
    bytes.extend_from_slice(value);
}

fn sha256_bytes(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("sha256:{:x}", hasher.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;
    use fullmag_runner::FemGpuExecutionClass;
    use serde_json::json;

    fn digest(ch: char) -> String {
        format!("sha256:{}", ch.to_string().repeat(64))
    }

    fn strict_gpu_receipt() -> FemGpuExecutionReceipt {
        FemGpuExecutionReceipt {
            requested: "strict_device".into(),
            resolved: "device_resident".into(),
            executed: "cuda_fem".into(),
            execution_class: FemGpuExecutionClass::DeviceResident,
            device_ordinal: 0,
            precision: "double".into(),
            integrator: "heun".into(),
            required_operator_mask: 0x3ff,
            resolved_device_operator_mask: 0x3ff,
            resolved_host_operator_mask: 0,
            resolved_unknown_operator_mask: 0,
            executed_device_operator_mask: 0x3ff,
            executed_host_operator_mask: 0,
            executed_unknown_operator_mask: 0,
            fallback_count: 0,
            accepted_step_count: 4,
            rejected_attempt_count: 0,
            failed_attempt_count: 0,
            hot_loop_compute_h2d_bytes: 0,
            hot_loop_compute_d2h_bytes: 0,
            hot_loop_compute_host_sync_count: 0,
            cuda_wait_mode: None,
            accounting_valid: true,
        }
    }

    fn gpu_artifact_fixture() -> MagnetizationStateArtifact {
        use fullmag_quantities::fem_local_node_map::{
            FemLocalNodeIndexMap, FEM_LOCAL_NODE_MAP_SCHEMA,
        };
        use fullmag_quantities::fem_native_indexed_geometry::FemNativeIndexedGeometryHasher;
        use fullmag_quantities::fem_state_field::FemP1MagnetizationFieldSemantics;
        use fullmag_quantities::fem_state_snapshot_receipt::FemLocalNodeSnapshotReceipt;
        use fullmag_quantities::{
            FemMaterialFieldLocation, FemRepresentationReceipt, FemStateRepresentation,
        };

        let values = vec![
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
            [1.0, 1.0, 0.0],
        ];
        let topology_fingerprint = format!("sha256:{}", "c".repeat(64));
        let semantics = FemP1MagnetizationFieldSemantics::new(
            &topology_fingerprint,
            values.len(),
            vec![true; values.len()],
        )
        .expect("canonical FEM P1 semantics");
        let mut layout = json!({
            "backend": "fem",
            "fe_order": 1,
            "n_nodes": values.len(),
            "n_elements": 1,
            "topology_fingerprint": topology_fingerprint,
        });
        layout["field_semantics"] = serde_json::to_value(semantics).unwrap();

        let map = FemLocalNodeIndexMap {
            schema_version: FEM_LOCAL_NODE_MAP_SCHEMA.into(),
            local_node_count: values.len() as u64,
            mfem_local_dof_count: values.len() as u64,
            mfem_true_dof_count: values.len() as u64,
            core_periodic_class_count: values.len() as u64,
            core_periodic_map_revision: 0,
            canonical_node_to_mfem_local_dof: vec![0, 1, 2, 3],
            local_node_to_core_class: vec![0, 1, 2, 3],
            core_class_representatives: vec![0, 1, 2, 3],
        };
        map.validate().expect("canonical native node map");

        let representation = FemRepresentationReceipt {
            schema_version: 1,
            state_space: FemStateRepresentation::LocalNodeAos,
            ms_location: FemMaterialFieldLocation::Scalar,
            a_location: FemMaterialFieldLocation::Scalar,
            local_node_count: values.len() as u64,
            true_node_count: values.len() as u64,
            periodic_map_revision: 0,
            representation_copy_count: 0,
            gather_scatter_bytes: 0,
            invalid_space_assertion_count: 0,
            hot_loop_representation_copy_count: 0,
            hot_loop_gather_scatter_bytes: 0,
        };
        let mut native_snapshot =
            FemLocalNodeSnapshotReceipt::capture(4, 4.0e-12, 1.0e-12, &values, representation)
                .expect("native snapshot receipt");
        native_snapshot.native_node_map_sha256 = Some(map.content_sha256().unwrap());

        let mut geometry = FemNativeIndexedGeometryHasher::new(4, 1).unwrap();
        geometry
            .append_nodes(&[
                [0.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, 0.0, 1.0],
            ])
            .unwrap();
        geometry
            .append_cells(&[[1, 0, 1, 2, 3, 0, 0, 0, 0]])
            .unwrap();
        native_snapshot.native_indexed_geometry_sha256 = Some(geometry.finish().unwrap());

        MagnetizationStateArtifact {
            step: 4,
            time_s: 4.0e-12,
            solver_dt_s: 1.0e-12,
            space_fingerprint: fullmag_application::study_state_layout_sha256(&layout).unwrap(),
            layout,
            provenance: json!({
                "execution_engine": "fem_native_gpu",
                "execution_mode": "strict",
                "fem_gpu_execution_receipt": serde_json::to_value(strict_gpu_receipt()).unwrap(),
            }),
            values,
            native_state_snapshot: Some(native_snapshot),
            native_node_map: Some(map),
        }
    }

    #[test]
    fn bdmm_cpu_relax_at_step_zero_requires_the_certified_initial_endpoint() {
        use crate::accepted_fem_state::FemCpuAcceptedStateSnapshotV1;
        let mut state = gpu_artifact_fixture();
        state.step = 0;
        state.solver_dt_s = 0.0;
        let native = state.native_state_snapshot.as_mut().unwrap();
        native.snapshot_step = 0;
        native.snapshot_solver_dt_s = 0.0;
        state.provenance = json!({
            "execution_engine": "fem_cpu_native", "execution_mode": "strict",
            "requested_energy_minimizer": "nonlinear_cg",
            "resolved_energy_minimizer": "nonlinear_cg",
            "energy_minimizer_realization": "native_mfem_nonlinear_cg",
        });
        let mut plan = fullmag_ir::FemPlanIR::default();
        plan.fe_order = 1;
        plan.time_stage.study_kind = fullmag_ir::StudyKindIR::Relaxation;
        plan.time_stage.start_time_s = state.time_s;
        plan.initial_magnetization = state.values.clone();
        plan.mesh.nodes = vec![[0., 0., 0.], [1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];
        plan.mesh.cells = fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3]]);
        plan.relaxation = Some(serde_json::from_value(json!({
            "algorithm": "nonlinear_cg", "stop": {"torque_tolerance_apm": 0.5, "max_steps": 10}
        })).unwrap());
        let completion: fullmag_ir::StageCompletionIR = serde_json::from_value(json!({
            "status":"completed", "converged":true, "reason":"torque", "metric":"max_torque_apm",
            "metric_name":"max_torque_apm", "metric_value":0.0, "threshold":0.5,
        })).unwrap();
        let admit = FemCpuAcceptedStateSnapshotV1::from_stationary_relax;
        assert!(FemCpuAcceptedStateSnapshotV1::from_magnetization_state(&state, None).is_err());
        let snapshot = admit(&state, &plan, &completion).unwrap();
        assert_eq!(snapshot.clock.accepted_step, 0);
        assert_eq!(snapshot.clock.dt_seconds, None);
        snapshot.validate().unwrap();
        let mut invalid = completion.clone();
        invalid.converged = false;
        assert!(admit(&state, &plan, &invalid).is_err());
        invalid = completion.clone();
        invalid.metric_value = Some(0.6);
        assert!(admit(&state, &plan, &invalid).is_err());
        invalid.threshold = Some(0.7);
        assert!(admit(&state, &plan, &invalid).is_err());
        let mut advanced = state.clone();
        advanced.time_s += 1.0e-12;
        advanced.native_state_snapshot.as_mut().unwrap().snapshot_time_s = advanced.time_s;
        assert!(admit(&advanced, &plan, &completion).is_err());
        let mut forged = state.clone();
        forged.provenance["requested_energy_minimizer"] = json!("projected_gradient_bb");
        assert!(admit(&forged, &plan, &completion).is_err());
        // The ordinary final_state path has no modal output. Reproduce
        // the Ni-28 case where the full native torque check finished at 0.
        let mut pg = state.clone();
        pg.provenance["requested_energy_minimizer"] = json!("projected_gradient_bb");
        pg.provenance["resolved_energy_minimizer"] = json!("projected_gradient_bb");
        pg.provenance["energy_minimizer_realization"] = json!("native_mfem_pgbb");
        let mut resolved = plan.clone();
        let control = resolved.relaxation.as_mut().unwrap();
        control.algorithm = fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb;
        control.stop.torque_tolerance_apm = Some(0.003);
        let study = fullmag_ir::StudyIR::Relaxation {
            algorithm: control.algorithm,
            stop: control.stop.clone(),
            dynamics: None,
            sampling: fullmag_ir::ProblemIR::bootstrap_example().study.sampling().clone(),
            mechanics: None,
        };
        let mut receipt = completion.clone();
        receipt.metric_value = Some(0.0005109673473644455);
        receipt.threshold = Some(0.003);
        let endpoint = crate::accepted_fem_study_worker::cpu_endpoint_snapshot;
        let backend = fullmag_ir::BackendPlanIR::Fem(resolved.clone());
        let published = endpoint(&pg, None, &study, &backend, Some(&receipt)).unwrap();
        assert_eq!(published.clock.accepted_step, 0);
        assert_eq!(published.clock.dt_seconds, None);
        // Replay with the same resolved plan. The pre-overlay input cannot
        // serve as proof for an endpoint that used the predecessor state.
        let persisted = serde_json::to_vec(&published).unwrap();
        let restored: FemCpuAcceptedStateSnapshotV1 = serde_json::from_slice(&persisted).unwrap();
        restored.validate().unwrap();
        let wire = serde_json::to_vec(&receipt).unwrap();
        let recovered = serde_json::from_slice(&wire).unwrap();
        let replayed = endpoint(&pg, None, &study, &backend, Some(&recovered)).unwrap();
        assert_eq!(restored, replayed);
        let mut changed_budget = study.clone();
        let fullmag_ir::StudyIR::Relaxation { stop, .. } = &mut changed_budget else {
            unreachable!()
        };
        stop.max_steps = Some(11);
        assert!(endpoint(&pg, None, &changed_budget, &backend, Some(&receipt)).is_err());
        resolved.initial_magnetization.swap(0, 1);
        let stale = fullmag_ir::BackendPlanIR::Fem(resolved);
        assert!(endpoint(&pg, None, &study, &stale, Some(&receipt)).is_err());
        assert!(endpoint(&pg, None, &study, &backend, None).is_err());
        assert!(endpoint(&pg, None, &study, &backend, Some(&completion)).is_err());
        assert!(endpoint(&state, None, &study, &backend, Some(&receipt)).is_err());
        let other = fullmag_ir::StudyIR::FieldOnly { sampling: study.sampling().clone() };
        assert!(endpoint(&pg, None, &other, &backend, Some(&receipt)).is_err());
        receipt.metric_value = Some(0.027710261982223303);
        assert!(endpoint(&pg, None, &study, &backend, Some(&receipt)).is_err());

        let mut shifted = plan.clone();
        shifted.initial_magnetization.swap(0, 1);
        assert!(admit(&state, &shifted, &completion).is_err());
        plan.mesh.nodes.swap(1, 2);
        assert!(admit(&state, &plan, &completion).is_err());
    }

    #[test]
    fn static_fem_state_requires_a_matching_plan_sample_clock_and_native_proofs() {
        use crate::accepted_fem_state::{AcceptedFemStaticProbe, FemCpuAcceptedStateSnapshotV1};
        let mut problem = fullmag_ir::ProblemIR::bootstrap_example();
        problem.study.sampling_mut().outputs.clear();
        let metadata = &mut problem.problem_meta.runtime_metadata;
        metadata.insert("static_field_probe".into(), json!({"quantity": "H_ex"}));
        metadata.insert("stage_start_time_s".into(), json!(4.0e-12));
        let mut plan = fullmag_ir::FemPlanIR::default();
        plan.fe_order = 1;
        plan.enable_exchange = true;
        plan.mesh.nodes = vec![[0., 0., 0.], [1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];
        plan.mesh.cells = fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3]]);
        plan.time_stage.study_kind = problem.study.kind();
        plan.time_stage.start_time_s = 4.0e-12;
        assert!(AcceptedFemStaticProbe::from_plan(&problem, &plan, None).is_err());
        plan.time_stage.static_field_probe = problem.static_field_probe().unwrap();
        assert!(AcceptedFemStaticProbe::from_plan(&problem, &plan, Some(0.0)).is_err());
        let probe = AcceptedFemStaticProbe::from_plan(&problem, &plan, None).unwrap().unwrap();
        let observation = json!({
            "quantity": "H_ex", "average": [0., 1., 2.], "unit": "A/m",
            "magnetic_volume_m3": 3.2e-24, "time_s": 4.0e-12, "step": 0,
        });
        assert!(probe.validate_sample(&serde_json::to_vec(&observation).unwrap()).is_ok());
        for (key, value) in [
            ("quantity", json!("H_demag")), ("step", json!(1)), ("unit", json!("T")),
            ("magnetic_volume_m3", json!(0.0)), ("time_s", json!(0.0)), ("average", json!([1., 2.])),
        ] {
            let mut invalid = observation.clone();
            invalid[key] = value;
            assert!(probe.validate_sample(&serde_json::to_vec(&invalid).unwrap()).is_err());
        }

        let mut state = gpu_artifact_fixture();
        state.step = 0;
        state.solver_dt_s = 0.0;
        let native = state.native_state_snapshot.as_mut().unwrap();
        native.snapshot_step = 0;
        native.snapshot_solver_dt_s = 0.0;
        let mut receipt = strict_gpu_receipt();
        receipt.executed = "cuda_fem_static_probe".into();
        receipt.integrator = "not_used".into();
        receipt.accepted_step_count = 0;
        receipt.required_operator_mask = 0x141;
        receipt.resolved_device_operator_mask = 0x141;
        receipt.executed_device_operator_mask = 0x141;
        state.provenance["fem_gpu_execution_receipt"] = json!(receipt);
        let gpu = |artifact: &MagnetizationStateArtifact, request: Option<&AcceptedFemStaticProbe>| {
            FemGpuAcceptedStateSnapshotV1::from_magnetization_state(artifact, "GPU-test-0", request)
        };
        assert!(gpu(&state, None).is_err());
        let snapshot = gpu(&state, Some(&probe)).unwrap();
        assert_eq!(snapshot.clock.accepted_step, 0);
        assert_eq!(snapshot.clock.time_seconds, 4.0e-12);
        assert_eq!(snapshot.clock.dt_seconds, None);
        snapshot.validate().unwrap();
        let mut advanced = state.clone();
        advanced.provenance["fem_gpu_execution_receipt"]["accepted_step_count"] = json!(1);
        assert!(gpu(&advanced, Some(&probe)).is_err());

        let cpu = FemCpuAcceptedStateSnapshotV1::from_magnetization_state;
        state.provenance["execution_engine"] = json!("fem_cpu_native");
        assert!(cpu(&state, Some(&probe)).is_err());
        state.provenance = json!({"execution_engine": "fem_cpu_native", "execution_mode": "strict"});
        assert!(cpu(&state, None).is_err());
        let snapshot = cpu(&state, Some(&probe)).unwrap();
        assert_eq!(snapshot.clock.dt_seconds, None);
        snapshot.validate().unwrap();
        for dt in [-0.0, 1.0e-12] {
            let mut advanced = state.clone();
            advanced.solver_dt_s = dt;
            advanced.native_state_snapshot.as_mut().unwrap().snapshot_solver_dt_s = dt;
            assert!(cpu(&advanced, Some(&probe)).is_err());
        }
        let mut hidden_minimizer = state.clone();
        hidden_minimizer.provenance["requested_energy_minimizer"] = json!("nonlinear_cg");
        assert!(cpu(&hidden_minimizer, Some(&probe)).is_err());
        plan.mesh.nodes.swap(1, 2);
        let reordered = AcceptedFemStaticProbe::from_plan(&problem, &plan, None).unwrap().unwrap();
        assert!(cpu(&state, Some(&reordered)).is_err());
        state.time_s = 0.0;
        state.native_state_snapshot.as_mut().unwrap().snapshot_time_s = 0.0;
        assert!(cpu(&state, Some(&probe)).is_err());
    }

    #[test]
    fn constructor_accepts_canonical_native_gpu_artifact_and_binds_clock() {
        let state = gpu_artifact_fixture();
        let snapshot =
            FemGpuAcceptedStateSnapshotV1::from_magnetization_state(&state, "GPU-test-0", None)
                .expect("native GPU artifact is accepted");
        assert_eq!(snapshot.clock.accepted_step, state.step);
        assert_eq!(
            snapshot.clock.time_seconds.to_bits(),
            state.time_s.to_bits()
        );
        assert_eq!(snapshot.clock.dt_seconds, Some(state.solver_dt_s));
        assert!(snapshot
            .to_accepted_state_ref("run-1", "stage-1", 9, &digest('e'), &digest('f'))
            .is_ok());
    }

    #[test]
    fn constructor_rejects_cpu_hybrid_fallback_missing_proofs_and_unknown_receipt_fields() {
        let mut cpu = gpu_artifact_fixture();
        cpu.provenance["execution_engine"] = json!("fem_cpu_native");
        assert!(
            FemGpuAcceptedStateSnapshotV1::from_magnetization_state(&cpu, "GPU-test-0", None).is_err()
        );

        let mut hybrid = gpu_artifact_fixture();
        let hybrid_receipt = hybrid.provenance["fem_gpu_execution_receipt"]
            .as_object_mut()
            .unwrap();
        hybrid_receipt.insert("requested".into(), json!("hybrid"));
        hybrid_receipt.insert("resolved".into(), json!("hybrid_cpu_poisson"));
        hybrid_receipt.insert("executed".into(), json!("cuda_fem_hybrid_cpu_poisson"));
        hybrid_receipt.insert("execution_class".into(), json!("hybrid_cpu_poisson"));
        assert!(
            FemGpuAcceptedStateSnapshotV1::from_magnetization_state(&hybrid, "GPU-test-0", None).is_err()
        );

        let mut fallback = gpu_artifact_fixture();
        fallback.provenance["resolved_fallback"] = json!({"occurred": true});
        assert!(
            FemGpuAcceptedStateSnapshotV1::from_magnetization_state(&fallback, "GPU-test-0", None)
                .is_err()
        );

        let mut missing_map = gpu_artifact_fixture();
        missing_map.native_node_map = None;
        assert!(FemGpuAcceptedStateSnapshotV1::from_magnetization_state(
            &missing_map,
            "GPU-test-0",
            None,
        )
        .is_err());

        let mut missing_geometry = gpu_artifact_fixture();
        missing_geometry
            .native_state_snapshot
            .as_mut()
            .unwrap()
            .native_indexed_geometry_sha256 = None;
        assert!(FemGpuAcceptedStateSnapshotV1::from_magnetization_state(
            &missing_geometry,
            "GPU-test-0",
            None,
        )
        .is_err());

        let mut unknown_receipt = gpu_artifact_fixture();
        unknown_receipt.provenance["fem_gpu_execution_receipt"]["future_field"] = json!(true);
        assert!(FemGpuAcceptedStateSnapshotV1::from_magnetization_state(
            &unknown_receipt,
            "GPU-test-0",
            None,
        )
        .is_err());
    }

    fn snapshot_fixture() -> FemGpuAcceptedStateSnapshotV1 {
        let clock = ObservationClock {
            accepted_step: 7,
            time_seconds: 7.0e-12,
            dt_seconds: Some(1.0e-12),
        };
        let gpu_uuid = "GPU-test-0";
        let receipt_sha256 = digest('a');
        let values_sha256 = digest('b');
        let node_map_sha256 = digest('c');
        let geometry_sha256 = digest('d');
        let execution_identity = execution_identity_carrier_bytes(&receipt_sha256, gpu_uuid);
        let digests = accepted_state_digests(
            clock,
            &[
                AcceptedPrimaryCarrier {
                    carrier_id: FEM_GPU_NATIVE_LOCAL_NODE_VALUES_CARRIER,
                    canonical_bytes: values_sha256.as_bytes(),
                },
                AcceptedPrimaryCarrier {
                    carrier_id: FEM_GPU_NATIVE_LOCAL_NODE_MAP_CARRIER,
                    canonical_bytes: node_map_sha256.as_bytes(),
                },
                AcceptedPrimaryCarrier {
                    carrier_id: FEM_GPU_NATIVE_INDEXED_GEOMETRY_CARRIER,
                    canonical_bytes: geometry_sha256.as_bytes(),
                },
                AcceptedPrimaryCarrier {
                    carrier_id: FEM_GPU_EXECUTION_RECEIPT_CARRIER,
                    canonical_bytes: &execution_identity,
                },
            ],
        )
        .expect("fixture digests");
        FemGpuAcceptedStateSnapshotV1 {
            schema_version: FEM_GPU_ACCEPTED_STATE_SNAPSHOT_SCHEMA.into(),
            clock,
            values_sha256,
            native_node_map_sha256: node_map_sha256,
            native_indexed_geometry_sha256: geometry_sha256,
            gpu_uuid: gpu_uuid.into(),
            gpu_execution_receipt_sha256: receipt_sha256,
            gpu_execution_identity_sha256: sha256_bytes(&execution_identity),
            clock_digest: digests.clock_digest,
            state_digest: digests.state_digest,
            primary_carrier_ids: FEM_GPU_PRIMARY_CARRIERS
                .iter()
                .map(|carrier| (*carrier).to_owned())
                .collect(),
        }
    }

    #[test]
    fn gpu_snapshot_round_trip_binds_uuid_and_receipt_identity() {
        let snapshot = snapshot_fixture();
        snapshot.validate().expect("valid GPU snapshot");
        let wire = serde_json::to_value(&snapshot).expect("serialize snapshot");
        assert_eq!(
            serde_json::from_value::<FemGpuAcceptedStateSnapshotV1>(wire).unwrap(),
            snapshot
        );

        let mut changed_uuid = snapshot.clone();
        changed_uuid.gpu_uuid = "GPU-other-0".into();
        assert!(changed_uuid.validate().is_err());

        let mut changed_receipt = snapshot.clone();
        changed_receipt.gpu_execution_receipt_sha256 = digest('e');
        assert!(changed_receipt.validate().is_err());
    }

    #[test]
    fn gpu_snapshot_rejects_unknown_fields_and_wrong_carrier_set() {
        let snapshot = snapshot_fixture();
        let mut wire = serde_json::to_value(&snapshot).expect("serialize snapshot");
        wire["future_field"] = json!(true);
        assert!(serde_json::from_value::<FemGpuAcceptedStateSnapshotV1>(wire).is_err());

        let mut wrong = snapshot;
        wrong.primary_carrier_ids.swap(0, 1);
        assert!(wrong.validate().is_err());
    }
}
