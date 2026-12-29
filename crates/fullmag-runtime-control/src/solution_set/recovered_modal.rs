//! Explicit GPU/CPU modal publication recovery retaining the failed execution
//! and its immutable `modal_eigen_manifest@v2` generation as a closed failed `SolutionSet`.
use super::*;
use crate::study::StudyOutputPayload;
use fullmag_application::{
    decode_modal_eigen_manifest_v2, AcceptedPreparationReceipt, ModalEigenManifestV2, ResourceKind,
    WorkerEvent, MODAL_EIGEN_MANIFEST_CODEC_ID, MODAL_EIGEN_MANIFEST_CODEC_VERSION,
    MODAL_EIGEN_MANIFEST_MAX_METADATA_BYTES, MODAL_EIGEN_OUTPUT_PORT,
};
use fullmag_authoring::{StudyPortDataKind, StudyPrimitiveStageKind, StudyStepKind};
use fullmag_session::{FmsResourceKind, FmsResourceLeaseState, FmsTaskLifecycle};
use serde_json::{json, Value};

pub const MODAL_PUBLICATION_RECOVERY_SCHEMA: &str = "fullmag.modal_publication_recovery.v1";
const MAX_EVIDENCE_BYTES: usize = 4 * 1024 * 1024;
const VERIFICATION_MODE: &str = "full_sha256_recovery_v1";

/// Publish a verified immutable `modal_eigen_manifest@v2` modal generation from a
/// failed attempt whose GPU or CPU lease has been released, as a closed failed
/// `SolutionSet`. Never alters `run_catalog`, `artifact_catalog`, leases, exit
/// receipts, or coordinator journal.
pub fn publish_recovered_modal_solution(
    store: &SessionStore,
    accepted: &AcceptedStudySnapshot,
    claim: &TaskClaim,
    step_id: &str,
    manifest_output: &StudyOutputPayload,
    evidence: &Value,
) -> Result<SolutionSet> {
    let _transaction = store.write_transaction()?;
    let run_id = claim.run_id.as_str();
    let task_id = claim.task_id.as_str();
    if accepted.run.specification.run_id != claim.run_id
        || store.read_run_intent(run_id)?.as_ref() != Some(&accepted.run.intent)
        || fullmag_session::task_id_for_study_step(run_id, step_id)? != task_id
    {
        bail!("modal publication recovery immutable run or step differs");
    }
    let step = accepted
        .study
        .steps
        .iter()
        .find(|step| step.step_id == step_id)
        .context("modal publication recovery step absent")?;
    if !step.enabled
        || !matches!(
            &step.kind,
            StudyStepKind::Primitive {
                stage_kind: StudyPrimitiveStageKind::Eigenmodes
            }
        )
        || step.outputs.len() != 1
        || step.outputs[0].port_id != MODAL_EIGEN_OUTPUT_PORT
        || step.outputs[0].data_kind != StudyPortDataKind::Artifact
        || manifest_output.port_id != MODAL_EIGEN_OUTPUT_PORT
        || manifest_output.case_id != "default"
        || manifest_output.codec_id != MODAL_EIGEN_MANIFEST_CODEC_ID
        || manifest_output.codec_version != MODAL_EIGEN_MANIFEST_CODEC_VERSION
    {
        bail!("modal publication recovery requires the exact eigenmodes modal_artifacts output");
    }
    let lowered = accepted
        .lowered
        .steps
        .iter()
        .find(|record| record.step_id == step_id)
        .context("modal publication recovery lowered step absent")?;
    let plan = lowered
        .execution_plan
        .as_ref()
        .context("modal publication recovery plan absent")?;
    let problem = accepted
        .catalog
        .entries()
        .iter()
        .find(|entry| entry.step_id() == step_id)
        .context("modal publication recovery ProblemIR absent")?
        .problem();

    let catalog = store
        .read_run_catalog(run_id)?
        .context("modal publication recovery run catalog absent")?;
    let task = catalog
        .tasks
        .iter()
        .find(|task| task.task_id == task_id)
        .context("modal publication recovery task absent")?;
    if task.lifecycle != FmsTaskLifecycle::Failed
        || task.attempt_id.as_deref() != Some(claim.attempt_id.as_str())
        || task.ownership_epoch != Some(claim.ownership_epoch.value())
        || task.resource_id.as_deref() != Some(claim.lease.resource_id.as_str())
        || task.input_fingerprint
            != fullmag_application::study_task_input_fingerprint(
                &accepted.run.specification,
                lowered,
            )?
    {
        bail!("modal publication recovery requires the exact current failed attempt");
    }
    if store.read_task_cancellation_intent(run_id, task_id)?.is_some() {
        bail!("modal publication recovery refuses a task with cancellation intent");
    }
    if let Some(artifact_catalog) = store.read_artifact_catalog(run_id)? {
        if artifact_catalog
            .entries
            .iter()
            .any(|entry| entry.task_id == task_id)
        {
            bail!("modal task already has durable artifact_catalog publication");
        }
    }

    let lease = store
        .read_resource_lease(
            run_id,
            claim.lease.resource_id.as_str(),
            claim.lease.lease_token.as_str(),
        )?
        .context("modal publication recovery released lease absent")?;
    let lease_kind_ok = match (&claim.lease.kind, lease.kind) {
        (ResourceKind::Cpu, FmsResourceKind::Cpu) => lease.budget.gpu_memory_bytes == 0,
        (ResourceKind::Gpu, FmsResourceKind::Gpu) => lease.budget.gpu_memory_bytes > 0,
        _ => false,
    };
    if lease.state != FmsResourceLeaseState::Released
        || lease.released_at.is_none()
        || lease.run_id != run_id
        || lease.task_id != task_id
        || lease.attempt_id != claim.attempt_id.as_str()
        || lease.ownership_epoch != claim.ownership_epoch.value()
        || lease.resource_id != claim.lease.resource_id
        || lease.lease_token != claim.lease.lease_token.as_str()
        || lease.heartbeat_sequence < claim.lease.heartbeat_sequence
        || !lease_kind_ok
        || lease.budget.cpu_millis != claim.lease.budget.cpu_millis
        || lease.budget.memory_bytes != claim.lease.budget.memory_bytes
        || lease.budget.gpu_memory_bytes != claim.lease.budget.gpu_memory_bytes
        || lease.budget.storage_bytes != claim.lease.budget.storage_bytes
    {
        bail!("modal publication recovery requires an exactly matching released CPU or GPU lease");
    }

    let recovered = crate::recover_coordinator_locked(store, claim)?;
    if recovered.coordinator.task().lifecycle != TaskLifecycle::Failed
        || !recovered
            .events
            .iter()
            .any(|event| matches!(&event.event, WorkerEvent::Failed { .. }))
        || recovered
            .events
            .iter()
            .any(|event| matches!(&event.event, WorkerEvent::Completed { .. }))
    {
        bail!("modal publication recovery requires durable failed coordinator history");
    }

    let preparation = accepted.read_task_preparation(store, task_id)?;
    let AcceptedPreparationReceipt::Solver(ref receipt) = preparation else {
        bail!("modal publication recovery requires solver preparation");
    };
    if receipt.preparation_id != format!("prep-{task_id}") {
        bail!("modal publication recovery preparation identity differs");
    }

    let manifest = decode_modal_eigen_manifest_v2(&manifest_output.bytes)?;
    let manifest_ref = fullmag_session::hex_sha256(&manifest_output.bytes);
    let stored_manifest = store
        .cas()
        .get_bounded(&manifest_ref, MODAL_EIGEN_MANIFEST_MAX_METADATA_BYTES as u64)?
        .context("recovered modal manifest CAS object absent")?;
    if stored_manifest != manifest_output.bytes {
        bail!("recovered modal manifest CAS bytes differ");
    }
    drop(stored_manifest);

    validate_manifest_owner_and_members(store, claim, step_id, &manifest)?;
    validate_evidence(
        evidence,
        claim,
        accepted,
        plan,
        receipt,
        &manifest,
        &manifest_ref,
        manifest_output.bytes.len(),
    )?;

    let solution_set_id = format!(
        "recovered-modal-{}",
        fullmag_session::canonical_json_sha256(&json!({
            "run_id": run_id,
            "task_id": task_id,
            "attempt_id": claim.attempt_id.as_str(),
            "ownership_epoch": claim.ownership_epoch.value(),
            "generation_id": manifest.generation_id.as_str(),
        }))
    );
    reject_other_modal_recovery(store, claim, &solution_set_id)?;

    let manifest_artifact = SolutionArtifactRef {
        artifact_id: format!("recovered-modal-manifest-{manifest_ref}"),
        kind: SolutionArtifactKind::Other,
        schema_id: format!("{}@{}", manifest_output.codec_id, manifest_output.codec_version),
        object_ref: manifest_ref,
        byte_length: manifest_output.bytes.len() as u64,
        accepted_state: None,
    };
    let mut pin_scope = store.cas().pin_scope();
    let evidence_bytes = fullmag_session::canonical_json_bytes(evidence);
    let evidence_ref = pin_scope.put(&evidence_bytes)?;
    let diagnostic_id = format!("modal-publication-recovery-{evidence_ref}");
    let diagnostic_artifact = SolutionArtifactRef {
        artifact_id: diagnostic_id.clone(),
        kind: SolutionArtifactKind::Diagnostic,
        schema_id: MODAL_PUBLICATION_RECOVERY_SCHEMA.into(),
        object_ref: evidence_ref,
        byte_length: evidence_bytes.len() as u64,
        accepted_state: None,
    };
    let mut artifacts = vec![manifest_artifact, diagnostic_artifact];
    artifacts.sort_unstable_by(|a, b| a.artifact_id.cmp(&b.artifact_id));

    let provenance = solution_provenance(accepted, step, problem, plan)?;
    let mut assessment = unassessed(
        "modal eigen generation recovered after publication failure; original execution remains failed; no basis or post-recovery certification",
    );
    assessment.evidence_artifact_ids.push(diagnostic_id);
    let solution = SolutionSet {
        schema_version: SOLUTION_SET_SCHEMA_VERSION.into(),
        solution_set_id: solution_set_id.clone(),
        revision: 1,
        run_id: run_id.into(),
        manifest_state: SolutionSetManifestState::Closed,
        execution_status: SolutionExecutionStatus::Failed,
        scientific_assessment: assessment.clone(),
        provenance,
        members: vec![SolutionMember {
            member_id: format!(
                "member-{}",
                fullmag_session::canonical_json_sha256(&json!({
                    "solution_set_id": solution_set_id,
                    "case_id": manifest_output.case_id,
                }))
            ),
            task_id: task_id.into(),
            attempt_id: claim.attempt_id.as_str().into(),
            ownership_epoch: claim.ownership_epoch.value(),
            case_id: Some(manifest_output.case_id.clone()),
            stage_id: step_id.into(),
            execution_status: SolutionExecutionStatus::Failed,
            scientific_assessment: assessment,
            artifacts,
        }],
        coverage: Vec::new(),
    };
    if let Some(existing) = store.solution_sets().read(&solution.solution_set_id)? {
        if existing != solution {
            pin_scope.release_new_pins()?;
            bail!("modal publication recovery collides with a different saved result");
        }
    }
    if let Err(err) = store.publish_solution_set(&solution) {
        let _ = pin_scope.release_pins();
        return Err(err);
    }
    let _ = pin_scope.release_pins();
    Ok(solution)
}

fn validate_manifest_owner_and_members(
    store: &SessionStore,
    claim: &TaskClaim,
    step_id: &str,
    manifest: &ModalEigenManifestV2,
) -> Result<()> {
    if manifest.owner.run_id != claim.run_id.as_str()
        || manifest.owner.step_id != step_id
        || !matches!(
            manifest.owner.stage_kind.as_str(),
            "eigenmodes" | "flat_eigenmodes"
        )
        || manifest.owner.task_id != claim.task_id.as_str()
        || manifest.owner.attempt_id != claim.attempt_id.as_str()
        || manifest.owner.ownership_epoch != claim.ownership_epoch.value()
    {
        bail!("recovered modal manifest owner does not match the failed task attempt");
    }
    let recovery = manifest
        .recovery
        .as_ref()
        .context("recovered modal manifest must carry recovery provenance")?;
    if recovery.source_attempt_id != claim.attempt_id.as_str()
        || recovery.source_ownership_epoch != claim.ownership_epoch.value()
        || recovery.verification_mode != VERIFICATION_MODE
        || recovery.source_exit_receipt_id.trim().is_empty()
        || recovery.recovered_at.trim().is_empty()
    {
        bail!("recovered modal manifest recovery metadata differs from attempt identity");
    }
    let mut verified_refs = std::collections::BTreeMap::new();
    for (relative, member) in &manifest.members {
        if let Some(prev_len) = verified_refs.insert(member.object_ref.as_str(), member.byte_length)
        {
            if prev_len != member.byte_length {
                bail!(
                    "recovered modal manifest member `{relative}` has conflicting byte_length for shared CAS `{}`",
                    member.object_ref
                );
            }
            continue;
        }
        let actual = store
            .cas()
            .verified_length(&member.object_ref)?
            .with_context(|| {
                format!(
                    "recovered modal manifest member `{relative}` CAS `{}` is missing",
                    member.object_ref
                )
            })?;
        if actual != member.byte_length {
            bail!(
                "recovered modal manifest member `{relative}` CAS length mismatch: expected {}, got {actual}",
                member.byte_length
            );
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn validate_evidence(
    evidence: &Value,
    claim: &TaskClaim,
    accepted: &AcceptedStudySnapshot,
    plan: &fullmag_ir::ExecutionPlanIR,
    preparation: &fullmag_application::PreparationReceipt,
    manifest: &ModalEigenManifestV2,
    manifest_ref: &str,
    manifest_byte_length: usize,
) -> Result<()> {
    let encoded_len = serde_json::to_vec(evidence)?.len();
    let expected_resource_kind = match claim.lease.kind {
        ResourceKind::Gpu => "gpu",
        ResourceKind::Cpu => "cpu",
        _ => bail!("modal publication recovery supports only CPU or GPU leases"),
    };
    let recovery = manifest
        .recovery
        .as_ref()
        .context("recovered modal manifest missing recovery field")?;
    let reason = evidence["reason"]
        .as_str()
        .context("modal publication recovery evidence reason absent")?;
    if reason.trim().is_empty()
        || reason.trim() != reason
        || reason.len() > 1024
        || reason.chars().any(char::is_control)
    {
        bail!("modal publication recovery reason is invalid");
    }
    if encoded_len > MAX_EVIDENCE_BYTES
        || evidence["schema_version"] != MODAL_PUBLICATION_RECOVERY_SCHEMA
        || evidence["original_task_status"] != "failed"
        || evidence["action"] != "recover_modal_publication_only"
        || evidence["scientific_assessment"] != "unassessed"
        || evidence["run_id"] != claim.run_id.as_str()
        || evidence["task_id"] != claim.task_id.as_str()
        || evidence["attempt_id"] != claim.attempt_id.as_str()
        || evidence["ownership_epoch"].as_u64() != Some(claim.ownership_epoch.value())
        || evidence["resource_kind"] != expected_resource_kind
        || evidence["resource_id"] != claim.lease.resource_id.as_str()
        || evidence["gpu_memory_bytes"].as_u64() != Some(claim.lease.budget.gpu_memory_bytes)
        || evidence["generation_id"] != manifest.generation_id.as_str()
        || evidence["manifest_object_ref"] != manifest_ref
        || evidence["manifest_byte_length"].as_u64() != Some(manifest_byte_length as u64)
        || evidence["logical_bytes"].as_u64() != Some(manifest.logical_bytes)
        || evidence["unique_cas_bytes"].as_u64() != Some(manifest.unique_cas_bytes)
        || evidence["member_count"].as_u64() != Some(manifest.member_count as u64)
        || evidence["exit_receipt_id"] != recovery.source_exit_receipt_id.as_str()
        || evidence["recovered_at"] != recovery.recovered_at.as_str()
        || evidence["verification_mode"] != recovery.verification_mode.as_str()
    {
        bail!("modal publication recovery evidence metadata or identity differs");
    }
    let verified = evidence["verified_evidence"]
        .as_object()
        .context("modal publication recovery verified_evidence absent")?;
    for (key, expected) in [
        ("run_spec_sha256", accepted.run.specification.fingerprint()?),
        (
            "plan_sha256",
            fullmag_session::canonical_json_sha256(&serde_json::to_value(plan)?),
        ),
        (
            "preparation_sha256",
            fullmag_session::canonical_json_sha256(&serde_json::to_value(preparation)?),
        ),
        ("generation_id", manifest.generation_id.clone()),
        ("manifest_sha256", manifest_ref.to_owned()),
    ] {
        if verified.get(key).and_then(Value::as_str) != Some(expected.as_str()) {
            bail!("modal publication recovery verified digest `{key}` differs");
        }
    }
    Ok(())
}

fn reject_other_modal_recovery(
    store: &SessionStore,
    claim: &TaskClaim,
    expected_id: &str,
) -> Result<()> {
    let mut after = None;
    for _ in 0..64 {
        let page = store
            .solution_sets()
            .list_run_page(claim.run_id.as_str(), after.as_deref(), 50)?;
        for reference in page.items {
            if reference.solution_set_id == expected_id {
                continue;
            }
            let solution = store
                .solution_sets()
                .read_revision(&reference.solution_set_id, reference.revision)?
                .context("modal publication recovery discovery revision absent")?;
            if solution.members.iter().any(|member| {
                member.task_id == claim.task_id.as_str()
                    && member.attempt_id == claim.attempt_id.as_str()
                    && member.ownership_epoch == claim.ownership_epoch.value()
                    && member
                        .artifacts
                        .iter()
                        .any(|artifact| artifact.schema_id == MODAL_PUBLICATION_RECOVERY_SCHEMA)
            }) {
                bail!("this modal attempt already has a publication recovery for a different generation_id");
            }
        }
        let Some(next) = page.next_after_directory else {
            return Ok(());
        };
        after = Some(next);
    }
    bail!("modal publication recovery discovery exceeds its bounded run catalog budget")
}

#[cfg(test)]
mod tests {
    use super::*;
    use fullmag_application::{
        encode_modal_eigen_manifest_v2, AcceptedPreparationReceipt, DurableWorkerCoordinator,
        ModalEigenManifestMember, ModalEigenManifestOwner, ModalEigenManifestRecovery,
        ModalEigenManifestV2, ProjectId, ProjectSnapshot, RequestedExecution,
        RequestedResourceBudget, ResourceBudget, ResourceKind, ResourceLease, RunSpecification,
        StudyId, StudyReference, TaskId, TaskRecord, WorkerCommand, WorkerCoordinator,
        WorkerEvent, WorkerEventEnvelope, MODAL_EIGEN_MANIFEST_CODEC_ID,
        MODAL_EIGEN_MANIFEST_CODEC_VERSION, MODAL_EIGEN_MANIFEST_SCHEMA_V2,
        MODAL_EIGEN_OUTPUT_PORT, WORKER_PROTOCOL_SCHEMA,
    };
    use fullmag_authoring::{StudyPlan, STUDY_PLAN_SCHEMA_VERSION};
    use fullmag_ir::{BackendTarget, ProblemIR};
    use fullmag_plan::{
        lower_study_plan_with_catalog, StudyProblemCatalog, StudyProblemCatalogEntry,
    };
    use fullmag_session::{
        FmsCoordinatorWatermark, FmsResourceBudget, FmsResourceKind, FmsResourceLease,
        FmsResourceLeaseState, FmsRunCatalog, FmsRunIntent, FmsTaskCatalogEntry,
        FmsTaskLifecycle, FmsTaskPreparationReceipt, FmsTaskReadiness,
        FMS_RESOURCE_LEASE_SCHEMA, FMS_RUN_CATALOG_SCHEMA,
    };
    use serde_json::json;
    use std::collections::BTreeMap;

    fn complete_test_airbox_boundaries(mesh: &mut fullmag_ir::MeshIR) {
        let mut topology: BTreeMap<[u32; 3], Vec<bool>> = BTreeMap::new();
        for (index, element) in mesh.require_tet4_elements().unwrap().iter().enumerate() {
            let is_air = mesh.element_markers.get(index).copied().unwrap_or(1) == 0;
            for mut face in [
                [element[0], element[1], element[2]],
                [element[0], element[1], element[3]],
                [element[0], element[2], element[3]],
                [element[1], element[2], element[3]],
            ] {
                face.sort_unstable();
                topology.entry(face).or_default().push(is_air);
            }
        }
        let existing = mesh
            .require_tri3_boundary_faces()
            .unwrap()
            .iter()
            .map(|face| {
                let mut key = *face;
                key.sort_unstable();
                key
            })
            .collect::<std::collections::BTreeSet<_>>();
        let mut next_marker = mesh.boundary_markers.iter().copied().max().unwrap_or(0) + 1;
        let outer_marker = next_marker;
        next_marker += 1;
        let magnetic_marker = next_marker;
        next_marker += 1;
        let interface_marker = next_marker;
        for (face, adjacent) in topology {
            if existing.contains(&face) {
                continue;
            }
            let marker = match adjacent.as_slice() {
                [is_air] if *is_air => outer_marker,
                [is_air] if !*is_air => magnetic_marker,
                [first, second] if first != second => interface_marker,
                _ => continue,
            };
            mesh.push_tri3_facet(face).unwrap();
            mesh.boundary_markers.push(marker);
        }
    }

    fn eigen_problem_ir(gpu: bool) -> ProblemIR {
        let mut ir = ProblemIR::bootstrap_example();
        ir.problem_meta.runtime_metadata.insert(
            "runtime_selection".into(),
            json!({ "device": if gpu { "gpu" } else { "cpu" } }),
        );
        ir.backend_policy.requested_backend = BackendTarget::Fem;
        ir.backend_policy.execution_precision = fullmag_ir::ExecutionPrecision::Double;
        ir.validation_profile.execution_mode = fullmag_ir::ExecutionMode::Strict;
        ir.backend_policy.discretization_hints = Some(fullmag_ir::DiscretizationHintsIR {
            fdm: None,
            fem: Some(fullmag_ir::FemHintsIR {
                geometry_order: None,
                p2_formulation: None,
                gpu_bb_preconditioner: None,
                order: 1,
                hmax: 2e-9,
                mesh: Some("meshes/unit_tet.msh".to_string()),
                demag_solver_policy: None,
            }),
            hybrid: None,
        });
        let mut mesh = fullmag_ir::MeshIR {
            quadratic_geometry: None,
            mesh_name: "strip_air_open".to_string(),
            nodes: vec![
                [0.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, 0.0, 1.0],
                [-2.0, -2.0, -2.0],
                [2.0, -2.0, -2.0],
                [-2.0, 2.0, -2.0],
                [-2.0, -2.0, 2.0],
            ],
            cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3], [4, 5, 6, 7]]),
            element_markers: vec![1, 0],
            facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![]),
            boundary_markers: vec![],
            periodic_boundary_pairs: Vec::new(),
            periodic_node_pairs: Vec::new(),
            per_domain_quality: std::collections::HashMap::new(),
        };
        complete_test_airbox_boundaries(&mut mesh);
        ir.geometry_assets = Some(fullmag_ir::GeometryAssetsIR {
            fdm_grid_assets: vec![],
            fem_mesh_assets: vec![],
            fem_domain_mesh_asset: Some(fullmag_ir::FemDomainMeshAssetIR {
                mesh_source: Some("meshes/unit_tet.msh".to_string()),
                mesh: Some(mesh),
                region_markers: vec![fullmag_ir::FemDomainRegionMarkerIR {
                    geometry_name: "strip".to_string(),
                    marker: 1,
                }],
                object_region_markers: Vec::new(),
                build_report: None,
            }),
        });
        ir.energy_terms = vec![
            fullmag_ir::EnergyTermIR::Exchange,
            fullmag_ir::EnergyTermIR::Demag {
                realization: fullmag_ir::RequestedFemDemagIR::Auto,
            },
        ];
        ir.study = fullmag_ir::StudyIR::Eigenmodes {
            dynamics: ir.study.dynamics().clone(),
            operator: fullmag_ir::EigenOperatorConfigIR {
                kind: fullmag_ir::EigenOperatorIR::Full2x2,
                include_demag: true,
            },
            count: 2,
            target: fullmag_ir::EigenTargetIR::FrequencyWindow {
                frequency_min_hz: 0.0,
                frequency_max_hz: 20.0e9,
            },
            equilibrium: fullmag_ir::EquilibriumSourceIR::RelaxedInitialState,
            k_sampling: Some(fullmag_ir::KSamplingIR::Single {
                k_vector: [0.0, 0.0, 0.0],
            }),
            bias_field_sweep: None,
            normalization: fullmag_ir::EigenNormalizationIR::UnitL2,
            damping_policy: fullmag_ir::EigenDampingPolicyIR::Ignore,
            spin_wave_bc: fullmag_ir::SpinWaveBoundaryConditionIR::default(),
            magnetostatic_bc: fullmag_ir::MagnetostaticBoundaryConditionIR::OpenAirboxK0,
            mode_tracking: None,
            include_mechanics: false,
            equilibrium_mechanics: None,
            mechanical_damping_policy: None,
            sampling: fullmag_ir::SamplingIR {
                table_autosave: None,
                stage_autosave: None,
                outputs: vec![fullmag_ir::OutputIR::EigenMode {
                    field: "mode".to_string(),
                    all_modes: true,
                    indices: vec![],
                    branches: vec![],
                    sample_selector: None,
                    profile: fullmag_ir::ModalStorageProfileIR::Scientific,
                    legacy_export: false,
                }],
            },
        };
        ir
    }

    fn native_fem_evidence_for_mesh(
        mesh: &fullmag_ir::MeshIR,
        fe_order: u32,
    ) -> fullmag_plan::NativeFemMeshSpaceEvidence {
        let fingerprint = |hex: char| format!("sha256:{}", hex.to_string().repeat(64));
        fullmag_plan::NativeFemMeshSpaceEvidence {
            abi_version: fullmag_plan::preparation::NATIVE_FEM_MESH_SPACE_ABI_VERSION,
            producer_id: fullmag_plan::preparation::NATIVE_FEM_MESH_SPACE_PRODUCER_ID.into(),
            schema_version: fullmag_plan::preparation::NATIVE_FEM_MESH_SPACE_SCHEMA_VERSION.into(),
            producer_version: fullmag_plan::preparation::NATIVE_FEM_MESH_SPACE_PRODUCER_VERSION
                .into(),
            mesh_matches_canonical_input: true,
            canonical_mesh_fingerprint: mesh.topology_fingerprint_v6(),
            topology_fingerprint: fingerprint('8'),
            marker_map_fingerprint: fingerprint('9'),
            quality_fingerprint: fingerprint('a'),
            space_fingerprint: fingerprint('b'),
            mesh_dimension: 3,
            fe_family: "H1".into(),
            fe_order,
            node_count: mesh.nodes.len() as u64,
            cell_count: mesh.cells.types.len() as u64,
            boundary_element_count: mesh.facets.len() as u64,
            local_dof_count: mesh.nodes.len() as u64,
            true_dof_count: mesh.nodes.len() as u64,
            quality_sample_count: 4,
            invalid_cell_count: 0,
            min_jacobian_determinant: 1.0e-27,
            max_jacobian_determinant: 2.0e-27,
        }
    }

    struct ModalRecoveryTestFixture {
        _dir: tempfile::TempDir,
        store: SessionStore,
        accepted: AcceptedStudySnapshot,
        claim: TaskClaim,
        step_id: String,
        preparation: fullmag_application::PreparationReceipt,
        plan: fullmag_ir::ExecutionPlanIR,
    }

    fn build_failed_modal_fixture(gpu: bool) -> ModalRecoveryTestFixture {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::open(dir.path().join("store")).unwrap();
        let step_id = "eigen".to_string();
        let study: StudyPlan = serde_json::from_value(json!({
            "schema_version": STUDY_PLAN_SCHEMA_VERSION,
            "study_id": "modal-recovery-study",
            "revision": 1,
            "steps": [{
                "step_id": step_id,
                "label": step_id,
                "kind": {"kind": "primitive", "stage_kind": "eigenmodes"},
                "model": {"model_id": "m", "version": "v1"},
                "solver_config": {"preset_id": "s", "version": "v1"},
                "discretization": {"recipe_id": "d", "version": "v1"},
                "execution_profile": {"profile_id": "e", "version": "v1"},
                "inputs": [],
                "outputs": [{"port_id": MODAL_EIGEN_OUTPUT_PORT, "data_kind": "artifact"}],
                "acceptance": {"kind": "any"},
                "acquisition": "exclusive",
                "completion_dependencies": []
            }]
        }))
        .unwrap();
        let catalog = StudyProblemCatalog::from_entries(
            &study,
            vec![StudyProblemCatalogEntry::from_step(
                &study.steps[0],
                eigen_problem_ir(gpu),
            )],
        )
        .unwrap();
        let _lowered = lower_study_plan_with_catalog(&study, &catalog).unwrap();
        let definition_ref = store.cas().put(b"{}").unwrap();
        let study_ref = store
            .cas()
            .put(&study.canonical_json_bytes().unwrap())
            .unwrap();
        let catalog_ref = store
            .cas()
            .put(&fullmag_session::canonical_json_bytes(
                &serde_json::to_value(&catalog).unwrap(),
            ))
            .unwrap();
        let gpu_mem = if gpu { 256 * 1024 * 1024 } else { 0 };
        let specification = RunSpecification::new(
            ProjectSnapshot {
                project_id: ProjectId::new(),
                definition_revision: 1,
                definition_sha256: definition_ref.clone(),
            },
            StudyReference {
                study_id: StudyId::parse("modal-recovery-study").unwrap(),
                plan_version: STUDY_PLAN_SCHEMA_VERSION.into(),
                plan_sha256: study_ref.clone(),
            },
            catalog_ref.clone(),
            json!({"live_workspace": {"session_id": "sim-modal-recovery"}}),
            RequestedExecution {
                backend: "fem".into(),
                device: if gpu { "gpu" } else { "cpu" }.into(),
                precision: "double".into(),
                mode: "strict".into(),
                minimum_resources: Some(RequestedResourceBudget {
                    cpu_millis: 1000,
                    memory_bytes: 512 * 1024 * 1024,
                    gpu_memory_bytes: gpu_mem,
                    storage_bytes: 512 * 1024 * 1024,
                }),
            },
        );
        let run_id = specification.run_id.as_str().to_owned();
        let mut intent = FmsRunIntent::new(
            &run_id,
            "sim-modal-recovery",
            serde_json::to_value(&specification).unwrap(),
        );
        intent.definition_object_ref = Some(definition_ref);
        intent.study_object_ref = Some(study_ref);
        intent.study_catalog_object_ref = Some(catalog_ref);
        store.commit_run_intent(&intent).unwrap();

        let accepted = crate::load_accepted_study_snapshot(
            &store,
            &specification.run_id,
            &specification.snapshot.project_id,
        )
        .unwrap();
        let mut task = TaskRecord::new(
            specification.run_id.clone(),
            fullmag_application::study_task_input_fingerprint(
                &specification,
                &accepted.lowered.steps[0],
            )
            .unwrap(),
        )
        .unwrap();
        task.task_id =
            TaskId::parse(fullmag_session::task_id_for_study_step(&run_id, &step_id).unwrap())
                .unwrap();
        task.queue().unwrap();
        let resource_id = if gpu { "gpu-0" } else { "cpu-0" };
        let claim = task
            .claim(
                ResourceLease::new(
                    resource_id,
                    if gpu {
                        ResourceKind::Gpu
                    } else {
                        ResourceKind::Cpu
                    },
                    ResourceBudget {
                        cpu_millis: 1000,
                        memory_bytes: 512 * 1024 * 1024,
                        gpu_memory_bytes: gpu_mem,
                        storage_bytes: 512 * 1024 * 1024,
                    },
                )
                .unwrap(),
            )
            .unwrap();
        let now = chrono::Utc::now();
        store
            .commit_run_catalog(&FmsRunCatalog {
                schema_version: FMS_RUN_CATALOG_SCHEMA.into(),
                run_id: run_id.clone(),
                revision: 1,
                updated_at: now,
                tasks: vec![FmsTaskCatalogEntry {
                    task_id: task.task_id.as_str().into(),
                    input_fingerprint: task.input_fingerprint.clone(),
                    lifecycle: FmsTaskLifecycle::Accepted,
                    readiness: FmsTaskReadiness::Blocked {
                        reason: fullmag_session::FMS_TASK_AWAITING_PREPARATION_REASON.into(),
                    },
                    observation: None,
                    attempt_id: None,
                    ownership_epoch: None,
                    resolved_input_fingerprint: None,
                    artifact_ids: vec![],
                    resource_id: None,
                    coordinator_watermark: None,
                    coordinator_genesis: None,
                }],
            })
            .unwrap();
        let plan = accepted.lowered.steps[0]
            .execution_plan
            .clone()
            .unwrap();
        let fullmag_ir::BackendPlanIR::FemEigen(ref fem_eigen) = plan.backend_plan else {
            unreachable!()
        };
        let native = native_fem_evidence_for_mesh(&fem_eigen.mesh, fem_eigen.fe_order);
        let preparation = accepted
            .materialize_fem_eigen_preparation_receipt(
                format!("prep-{}", claim.task_id.as_str()),
                &step_id,
                &native,
            )
            .unwrap();
        let payload = AcceptedPreparationReceipt::Solver(preparation.clone())
            .payload()
            .unwrap();
        store
            .commit_task_preparation_receipt(
                &FmsTaskPreparationReceipt::new(
                    &run_id,
                    &step_id,
                    task.input_fingerprint.clone(),
                    preparation.preparation_id.clone(),
                    preparation.plan_fingerprint.clone(),
                    payload,
                )
                .unwrap(),
            )
            .unwrap();
        store
            .commit_run_catalog(&FmsRunCatalog {
                schema_version: FMS_RUN_CATALOG_SCHEMA.into(),
                run_id: run_id.clone(),
                revision: 2,
                updated_at: now,
                tasks: vec![FmsTaskCatalogEntry {
                    task_id: task.task_id.as_str().into(),
                    input_fingerprint: task.input_fingerprint.clone(),
                    lifecycle: FmsTaskLifecycle::Preparing,
                    readiness: FmsTaskReadiness::Ready,
                    observation: None,
                    attempt_id: Some(claim.attempt_id.as_str().into()),
                    ownership_epoch: Some(claim.ownership_epoch.value()),
                    resolved_input_fingerprint: None,
                    artifact_ids: vec![],
                    resource_id: Some(claim.lease.resource_id.clone()),
                    coordinator_watermark: Some(FmsCoordinatorWatermark::default()),
                    coordinator_genesis: None,
                }],
            })
            .unwrap();
        let lease = FmsResourceLease {
            schema_version: FMS_RESOURCE_LEASE_SCHEMA.into(),
            resource_id: claim.lease.resource_id.clone(),
            kind: if gpu {
                FmsResourceKind::Gpu
            } else {
                FmsResourceKind::Cpu
            },
            budget: FmsResourceBudget {
                cpu_millis: 1000,
                memory_bytes: 512 * 1024 * 1024,
                gpu_memory_bytes: gpu_mem,
                storage_bytes: 512 * 1024 * 1024,
            },
            run_id: run_id.clone(),
            task_id: claim.task_id.as_str().into(),
            attempt_id: claim.attempt_id.as_str().into(),
            ownership_epoch: claim.ownership_epoch.value(),
            lease_token: claim.lease.lease_token.as_str().into(),
            state: FmsResourceLeaseState::Active,
            acquired_at: now,
            heartbeat_at: now,
            heartbeat_sequence: 0,
            released_at: None,
            host_launch_binding: None,
        };
        store.commit_resource_lease(&lease).unwrap();
        let mut coordinator =
            DurableWorkerCoordinator::new(WorkerCoordinator::new(task, claim.clone()).unwrap());
        crate::commit_coordinator_genesis(&store, &coordinator.checkpoint()).unwrap();
        coordinator
            .commit_command(WorkerCommand::Start, None, |transition| {
                crate::commit_transition(&store, transition)
                    .map(|_| ())
                    .map_err(|e| fullmag_application::CoordinatorError::Invalid(format!("{e:#}")))
            })
            .unwrap();
        for (seq, ev) in [
            (1_u64, WorkerEvent::Started),
            (
                2_u64,
                WorkerEvent::Failed {
                    retryable: false,
                    reason: "session store writer is busy: simulated modal failure".into(),
                },
            ),
        ] {
            let envelope = WorkerEventEnvelope {
                schema_version: WORKER_PROTOCOL_SCHEMA.into(),
                message_id: format!("ev-{seq}"),
                sequence: seq,
                claim: coordinator.checkpoint().claim.identity(),
                event: ev,
            };
            coordinator
                .commit_event(envelope, |transition| {
                    crate::commit_transition(&store, transition)
                        .map(|_| ())
                        .map_err(|e| {
                            fullmag_application::CoordinatorError::Invalid(format!("{e:#}"))
                        })
                })
                .unwrap();
        }
        store.release_resource_lease(&lease).unwrap();
        let mut cat = store.read_run_catalog(&run_id).unwrap().unwrap();
        if cat.tasks[0].lifecycle != FmsTaskLifecycle::Failed {
            cat.revision += 1;
            cat.tasks[0].lifecycle = FmsTaskLifecycle::Failed;
            store.commit_run_catalog(&cat).unwrap();
        }
        ModalRecoveryTestFixture {
            _dir: dir,
            store,
            accepted,
            claim,
            step_id,
            preparation,
            plan,
        }
    }

    fn build_manifest_and_evidence(
        fx: &ModalRecoveryTestFixture,
        _tag: &str,
        member_bytes: &[u8],
    ) -> (StudyOutputPayload, Value, String) {
        use fullmag_session::frequency_domain_artifact_generation::{
            generation_id as compute_generation_id, GenerationBody, GenerationCommit,
            GenerationMember, PublicationOwner, IMMUTABLE_SCHEMA,
        };
        let member_ref = fx.store.cas().put(member_bytes).unwrap();
        let runtime_id = format!(
            "runtime:modal:{}:epoch-{}",
            fx.claim.attempt_id.as_str(),
            fx.claim.ownership_epoch.value()
        );
        let manifest_v1_bytes = serde_json::to_vec(&json!({
            "schema_version": "frequency_domain_manifest.v1",
            "study_product": "modal_eigen",
            "session_id": "sim-modal-recovery",
            "run_id": fx.claim.run_id.as_str(),
            "stage_id": fx.step_id,
            "stage_kind": "eigenmodes",
            "runtime_id": runtime_id,
        }))
        .unwrap();
        let manifest_v1_ref = fx.store.cas().put(&manifest_v1_bytes).unwrap();
        let spectrum_bytes = serde_json::to_vec(&json!({
            "schema_version": "eigen_spectrum.v2",
            "samples": [{"sample_index": 0, "k_vector": [0.0, 0.0, 0.0], "modes": [{"mode_index": 0}]}]
        }))
        .unwrap();
        let spectrum_ref = fx.store.cas().put(&spectrum_bytes).unwrap();
        let solver_diag_bytes = serde_json::to_vec(&json!({
            "schema_version": "eigen_solver_diagnostics.v1",
            "converged": true,
        }))
        .unwrap();
        let solver_diag_ref = fx.store.cas().put(&solver_diag_bytes).unwrap();

        let members: BTreeMap<String, ModalEigenManifestMember> = BTreeMap::from([
            (
                "frequency_domain/manifest.v1.json".into(),
                ModalEigenManifestMember {
                    object_ref: manifest_v1_ref.clone(),
                    byte_length: manifest_v1_bytes.len() as u64,
                },
            ),
            (
                "eigen/diagnostics/solver.v1.json".into(),
                ModalEigenManifestMember {
                    object_ref: solver_diag_ref.clone(),
                    byte_length: solver_diag_bytes.len() as u64,
                },
            ),
            (
                "eigen/spectrum.v2.json".into(),
                ModalEigenManifestMember {
                    object_ref: spectrum_ref.clone(),
                    byte_length: spectrum_bytes.len() as u64,
                },
            ),
            (
                "eigen/mode_fields/sample_0000/mode_0000.zarr/0.0.0".into(),
                ModalEigenManifestMember {
                    object_ref: member_ref.clone(),
                    byte_length: member_bytes.len() as u64,
                },
            ),
        ]);
        let body = GenerationBody {
            schema_version: IMMUTABLE_SCHEMA.into(),
            producer: Some(PublicationOwner {
                run_id: fx.claim.run_id.as_str().into(),
                stage_id: fx.step_id.clone(),
                stage_kind: "eigenmodes".into(),
            }),
            members: members
                .iter()
                .map(|(k, v)| {
                    (
                        k.clone(),
                        GenerationMember {
                            byte_length: v.byte_length,
                            sha256: format!("sha256:{}", v.object_ref),
                        },
                    )
                })
                .collect(),
        };
        let generation_id = compute_generation_id(&body).unwrap();
        let commit = GenerationCommit {
            generation_id: generation_id.clone(),
            content: body,
        };
        let logical_bytes: u64 = members.values().map(|m| m.byte_length).sum();
        let unique_cas_bytes = logical_bytes;
        let recovered_at = "2026-12-07T20:00:00Z".to_string();
        let exit_receipt_id = "exit-modal-fail".to_string();
        let verification_mode = "full_sha256_recovery_v1".to_string();
        let manifest = ModalEigenManifestV2 {
            schema_version: MODAL_EIGEN_MANIFEST_SCHEMA_V2.into(),
            generation_id: generation_id.clone(),
            commit: serde_json::to_value(&commit).unwrap(),
            owner: ModalEigenManifestOwner {
                session_id: "sim-modal-recovery".into(),
                run_id: fx.claim.run_id.as_str().into(),
                step_id: fx.step_id.clone(),
                stage_kind: "eigenmodes".into(),
                task_id: fx.claim.task_id.as_str().into(),
                attempt_id: fx.claim.attempt_id.as_str().into(),
                ownership_epoch: fx.claim.ownership_epoch.value(),
                runtime_id,
            },
            logical_bytes,
            unique_cas_bytes,
            member_count: members.len(),
            members,
            recovery: Some(ModalEigenManifestRecovery {
                source_attempt_id: fx.claim.attempt_id.as_str().into(),
                source_ownership_epoch: fx.claim.ownership_epoch.value(),
                source_exit_receipt_id: exit_receipt_id.clone(),
                recovered_at: recovered_at.clone(),
                verification_mode: verification_mode.clone(),
            }),
        };
        let bytes = encode_modal_eigen_manifest_v2(&manifest).unwrap();
        let manifest_ref = fx.store.cas().put(&bytes).unwrap();
        let output = StudyOutputPayload {
            port_id: MODAL_EIGEN_OUTPUT_PORT.into(),
            case_id: "default".into(),
            codec_id: MODAL_EIGEN_MANIFEST_CODEC_ID.into(),
            codec_version: MODAL_EIGEN_MANIFEST_CODEC_VERSION.into(),
            bytes,
        };
        let evidence = json!({
            "schema_version": MODAL_PUBLICATION_RECOVERY_SCHEMA,
            "original_task_status": "failed",
            "action": "recover_modal_publication_only",
            "scientific_assessment": "unassessed",
            "run_id": fx.claim.run_id.as_str(),
            "task_id": fx.claim.task_id.as_str(),
            "attempt_id": fx.claim.attempt_id.as_str(),
            "ownership_epoch": fx.claim.ownership_epoch.value(),
            "reason": "store writer was busy at completion",
            "resource_kind": if fx.claim.lease.kind == ResourceKind::Gpu { "gpu" } else { "cpu" },
            "resource_id": fx.claim.lease.resource_id,
            "gpu_memory_bytes": fx.claim.lease.budget.gpu_memory_bytes,
            "generation_id": generation_id,
            "manifest_object_ref": manifest_ref,
            "manifest_byte_length": output.bytes.len() as u64,
            "logical_bytes": logical_bytes,
            "unique_cas_bytes": unique_cas_bytes,
            "member_count": manifest.member_count,
            "exit_receipt_id": exit_receipt_id,
            "recovered_at": recovered_at,
            "verification_mode": verification_mode,
            "verified_evidence": {
                "run_spec_sha256": fx.accepted.run.specification.fingerprint().unwrap(),
                "plan_sha256": fullmag_session::canonical_json_sha256(&serde_json::to_value(&fx.plan).unwrap()),
                "preparation_sha256": fullmag_session::canonical_json_sha256(&serde_json::to_value(&fx.preparation).unwrap()),
                "generation_id": generation_id,
                "manifest_sha256": manifest_ref,
            }
        });
        (output, evidence, generation_id)
    }

    #[test]
    fn publishes_recovered_gpu_and_cpu_modal_solution_set_and_protects_from_gc() {
        for gpu in [true, false] {
            let fx = build_failed_modal_fixture(gpu);
            let (output, evidence, _gen_id) =
                build_manifest_and_evidence(&fx, "gen-1", b"modal-field-payload");

            let before_catalog = fx
                .store
                .read_run_catalog(fx.claim.run_id.as_str())
                .unwrap()
                .unwrap();
            let solution = publish_recovered_modal_solution(
                &fx.store,
                &fx.accepted,
                &fx.claim,
                &fx.step_id,
                &output,
                &evidence,
            )
            .unwrap();

            assert_eq!(solution.execution_status, SolutionExecutionStatus::Failed);
            assert_eq!(solution.manifest_state, SolutionSetManifestState::Closed);
            assert!(solution
                .solution_set_id
                .starts_with("recovered-modal-"));
            assert_eq!(solution.members.len(), 1);
            assert!(solution.members[0]
                .artifacts
                .iter()
                .any(|a| a.schema_id == "fullmag.study.modal_eigen_manifest@v2"));
            assert!(solution.members[0]
                .artifacts
                .iter()
                .any(|a| a.schema_id == MODAL_PUBLICATION_RECOVERY_SCHEMA));

            // Option B invariant: run_catalog & artifact_catalog stay immutable.
            let after_catalog = fx
                .store
                .read_run_catalog(fx.claim.run_id.as_str())
                .unwrap()
                .unwrap();
            assert_eq!(before_catalog, after_catalog);
            assert!(fx
                .store
                .read_artifact_catalog(fx.claim.run_id.as_str())
                .unwrap()
                .is_none());

            // Transitive reachability: GC finds zero candidates.
            let gc = fx.store.gc_preview().unwrap();
            assert!(
                gc.candidates.is_empty(),
                "recovered modal CAS members must stay reachable: {:?}",
                gc.candidates
            );

            // Idempotent replay succeeds with identical SolutionSet.
            let replay = publish_recovered_modal_solution(
                &fx.store,
                &fx.accepted,
                &fx.claim,
                &fx.step_id,
                &output,
                &evidence,
            )
            .unwrap();
            assert_eq!(replay, solution);

            // Conflicting generation_id for the same attempt is rejected.
            let (other_output, other_evidence, _) =
                build_manifest_and_evidence(&fx, "gen-2", b"other-modal-field");
            assert!(publish_recovered_modal_solution(
                &fx.store,
                &fx.accepted,
                &fx.claim,
                &fx.step_id,
                &other_output,
                &other_evidence,
            )
            .is_err());
        }
    }

    #[test]
    fn rejects_mismatched_gpu_lease_budget_and_non_released_lease() {
        let fx = build_failed_modal_fixture(true);
        let (output, evidence, _) = build_manifest_and_evidence(&fx, "gen-1", b"payload");
        let mut wrong_claim = fx.claim.clone();
        wrong_claim.lease.budget.gpu_memory_bytes += 4096;
        assert!(publish_recovered_modal_solution(
            &fx.store,
            &fx.accepted,
            &wrong_claim,
            &fx.step_id,
            &output,
            &evidence,
        )
        .is_err());

        // Evidence gpu_memory_bytes tamper is also rejected.
        let mut bad_evidence = evidence.clone();
        bad_evidence["gpu_memory_bytes"] = json!(0);
        assert!(publish_recovered_modal_solution(
            &fx.store,
            &fx.accepted,
            &fx.claim,
            &fx.step_id,
            &output,
            &bad_evidence,
        )
        .is_err());

        // Active (unreleased) lease must also be rejected.
        let mut active_lease = fx
            .store
            .read_resource_lease(
                fx.claim.run_id.as_str(),
                fx.claim.lease.resource_id.as_str(),
                fx.claim.lease.lease_token.as_str(),
            )
            .unwrap()
            .unwrap();
        active_lease.state = FmsResourceLeaseState::Active;
        active_lease.released_at = None;
        let lease_path = fx
            .store
            .root()
            .join("runs")
            .join(fx.claim.run_id.as_str())
            .join("resource_leases")
            .join(fx.claim.lease.resource_id.as_str())
            .join(format!("{}.json", fx.claim.lease.lease_token.as_str()));
        std::fs::write(&lease_path, serde_json::to_vec_pretty(&active_lease).unwrap()).unwrap();
        assert!(publish_recovered_modal_solution(
            &fx.store,
            &fx.accepted,
            &fx.claim,
            &fx.step_id,
            &output,
            &evidence,
        )
        .is_err());
    }

    #[test]
    fn rolls_back_evidence_pin_on_failure_and_deduplicates_member_cas_verification() {
        let fx = build_failed_modal_fixture(true);
        let unrelated_active_pin = fx.store.cas().put(b"unrelated-active-pin").unwrap();
        let (output, evidence, _) = build_manifest_and_evidence(&fx, "gen-pin-rollback", b"payload");
        let manifest = decode_modal_eigen_manifest_v2(&output.bytes).unwrap();
        let evidence_bytes = fullmag_session::canonical_json_bytes(&evidence);
        let evidence_ref = fullmag_session::hex_sha256(&evidence_bytes);

        let colliding_id = format!(
            "recovered-modal-{}",
            fullmag_session::canonical_json_sha256(&json!({
                "run_id": fx.claim.run_id.as_str(),
                "task_id": fx.claim.task_id.as_str(),
                "attempt_id": fx.claim.attempt_id.as_str(),
                "ownership_epoch": fx.claim.ownership_epoch.value(),
                "generation_id": manifest.generation_id.as_str(),
            }))
        );
        let problem = &fx.accepted.catalog.entries()[0].problem().clone();
        let step = &fx.accepted.study.steps[0];
        let plan = fx.accepted.lowered.steps[0].execution_plan.as_ref().unwrap();
        let colliding = SolutionSet {
            schema_version: SOLUTION_SET_SCHEMA_VERSION.into(),
            solution_set_id: colliding_id,
            revision: 1,
            run_id: fx.claim.run_id.as_str().into(),
            manifest_state: SolutionSetManifestState::Closed,
            execution_status: SolutionExecutionStatus::Failed,
            scientific_assessment: unassessed("colliding test record"),
            provenance: solution_provenance(&fx.accepted, step, problem, plan).unwrap(),
            members: Vec::new(),
            coverage: Vec::new(),
        };
        fx.store.publish_solution_set(&colliding).unwrap();

        let err = publish_recovered_modal_solution(
            &fx.store,
            &fx.accepted,
            &fx.claim,
            &fx.step_id,
            &output,
            &evidence,
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("collides"), "expected collision error, got: {err}");

        let pins_dir = fx.store.root().join("objects/pins");
        assert!(
            !pins_dir.join(format!("{evidence_ref}.json")).exists(),
            "failed publish_recovered_modal_solution must release its newly created evidence CAS pin"
        );
        assert!(
            pins_dir.join(format!("{unrelated_active_pin}.json")).exists(),
            "unrelated pre-existing CAS pin must remain untouched"
        );
    }
}
