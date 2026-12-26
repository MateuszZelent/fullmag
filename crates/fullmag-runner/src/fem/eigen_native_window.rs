use super::eigen_capability::{
    native_cpu_modal_window_has_floquet_dynamic_demag_path,
    native_gpu_modal_window_has_floquet_dynamic_demag_path,
    native_shared_domain_cpu_modal_supported,
};
use super::eigen_constants::{
    NATIVE_CPU_MODAL_WINDOW_SOLVER_KIND, NATIVE_GPU_MODAL_SHARED_DOMAIN_SOLVER_KIND,
};
use super::eigen_digest::shared_domain_content_digest;
use super::eigen_equilibrium::bind_stage_continuation_artifacts;
use super::eigen_equilibrium_contract::{
    AcceptedFemEigenEquilibriumHandoff, AcceptedFemRelaxStageHandoff, LoadedEquilibriumArtifact,
};
use super::eigen_execution_resolution::PlannedFemEigenExecution;
use super::eigen_execution::interrupted_fem_eigen_run;
use super::eigen_path::EigenPathPotentialPublication;
use super::eigen_mass_metric::{
    canonical_shared_domain_phases, validate_shared_domain_phase_anchors, SharedDomainSparseMass,
};
use super::eigen_operator::assemble_bdmm_gyrotropic;
use super::eigen_solve::native_bdmm_bloch_floquet_dense_payload;
use super::eigen_native_artifacts::{
    native_gpu_modal_shared_domain_execution_provenance,
    native_modal_artifacts_with_typed_bundle, native_modal_execution_provenance,
};
use super::eigen_nonshared_domain::{
    build_nonshared_floquet_provenance, NonSharedFloquetProvenance,
};
use super::eigen_native_result::{
    diagnostics_number, is_native_poisson_airbox_modal_adapter,
    merge_poisson_airbox_modal_result_diagnostics, native_bloch_floquet_modes_from_typed_result,
    native_modal_modes_from_result_json, native_modal_modes_from_typed_result,
    normalize_native_window_subwindows, validate_native_floquet_gpu_result_identity,
};
use super::eigen_output::{
    json_artifact, k_vector_json, requested_mode_indices_for_result,
    resolve_modal_storage_profile, WrittenTypedEigenV2Bundle,
};
use super::eigen_physical_potential::{
    doubled_real_split_to_complex, physical_potential_artifacts_for_profile,
    physical_potential_artifacts_for_profile_with_p2,
};
use super::eigen_policy::{
    native_cpu_modal_window_has_bloch_floquet_payload_path, native_modal_damping_policy,
    native_modal_effective_alpha,
    native_modal_equilibrium_source_kind, native_modal_floquet_periodic_pairs,
    native_modal_frequency_max_hz, native_modal_frequency_min_hz, native_modal_k_vector,
    native_modal_solver_policy, native_modal_spin_wave_bc_kind, native_modal_target_frequency_hz,
    native_modal_target_kind, open_airbox_k0_modal_requested, resolved_demag_realization,
    shared_domain_k0_modal_requested,
};
use super::eigen_progress::{
    emit_fem_eigen_progress, native_modal_progress_event, FemEigenProgress,
    FemEigenProgressCallback,
};
use super::eigen_reduction::ReductionMap;
#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
use super::eigen_shared_domain::{ModalMtjEigenExtensionConfig, OwnedModalMtjExtensionV1};
use super::eigen_shared_domain::{
    build_native_shared_domain_modal_problem, build_shared_domain_linearization_state,
    full_physical_magnetic_reduction_map, mtj_interfaces_require_modal_extension,
};
use super::eigen_shared_domain_geometry::modal_shared_domain_equivalence_classes;
use super::eigen_solve::{
    native_bloch_floquet_dense_payload_from_complex_pair, regularize_periodic_mass_if_needed,
};
use super::eigen_types::{NativeBlochFloquetDensePayload, SharedDomainModeContext};
use crate::native_fem;
use crate::types::AuxiliaryArtifact;
use crate::types::ExecutedRun;
use crate::types::RunError;
use crate::types::RunResult;
use crate::types::RunStatus;
use crate::types::StepAction;
use crate::types::StepStats;
use fullmag_engine::fem::FemLlgProblem;
use fullmag_engine::fem::MeshTopology;
use fullmag_engine::EffectiveFieldObservables;
use fullmag_engine::Vector3;
use fullmag_engine::MU0;
use fullmag_ir::FemEigenPlanIR;
use fullmag_ir::OutputIR;
use nalgebra::DMatrix;
use nalgebra::SymmetricEigen;
use num_complex::Complex64;
use sha2::{Digest, Sha256};
use std::cell::RefCell;
use std::sync::atomic::AtomicU8;
use std::sync::atomic::Ordering;
use std::time::Duration;
use std::time::Instant;

fn bdmm_gyrotropic_row_major(
    topology: &MeshTopology,
    reduction: &ReductionMap,
    equilibrium: &[Vector3],
    bases: &[(Vector3, Vector3)],
) -> Result<Vec<f64>, RunError> {
    let gyro = assemble_bdmm_gyrotropic(topology, reduction, equilibrium, bases)?;
    let mut result = Vec::with_capacity(gyro.len() * gyro.len());
    for value in gyro.into_iter().flatten() {
        if !value.re.is_finite() || !value.im.is_finite()
            || value.im.abs() > 1.0e-12 * value.norm().max(1.0e-30)
        {
            return Err(RunError {
                message: "FEM BDMM real pencil requires finite real gyrotropic entries".into(),
            });
        }
        result.push(value.re);
    }
    Ok(result)
}

const NATIVE_MODAL_COMPLETENESS_BEST_EFFORT: i32 = 0;
const NATIVE_MODAL_COMPLETENESS_CERTIFIED_COUNT: i32 = 1;

/// Select the completeness policy for the production modal-window adapter.
///
/// The shared-domain sparse CPU Floquet operator validates each returned
/// candidate and its residual, but does not produce an independent count
/// certificate for the requested interval. Its best-effort policy therefore
/// permits a residual-validated result without claiming that the returned
/// modes exhaust the interval. A magnetic-only BDMM scan uses the same
/// best-effort policy across Gamma and signed k. Other K0 operators, GPU,
/// nearest-target and ordinary dense modal solves retain their own policy.
pub(super) fn native_modal_window_completeness_policy(
    plan: &FemEigenPlanIR,
    execution_target: native_fem::NativeModalExecutionTarget,
    shared_domain_operator: bool,
) -> i32 {
    let bounded_cpu_sparse_floquet_window = shared_domain_operator
        && execution_target == native_fem::NativeModalExecutionTarget::ProductionCpu
        && plan.precision == fullmag_ir::ExecutionPrecision::Double
        && matches!(
            &plan.target,
            fullmag_ir::EigenTargetIR::FrequencyWindow { .. }
        )
        && native_cpu_modal_window_has_floquet_dynamic_demag_path(plan);
    let magnetic_bdmm_window = !shared_domain_operator
        && execution_target == native_fem::NativeModalExecutionTarget::ProductionCpu
        && plan.precision == fullmag_ir::ExecutionPrecision::Double
        && super::eigen_capability::bdmm_magnetic_only(plan);
    if bounded_cpu_sparse_floquet_window || magnetic_bdmm_window {
        NATIVE_MODAL_COMPLETENESS_BEST_EFFORT
    } else {
        NATIVE_MODAL_COMPLETENESS_CERTIFIED_COUNT
    }
}

fn physical_potential_artifacts_for_path_selector<F>(
    mesh: Option<&fullmag_ir::MeshIR>,
    topology: &MeshTopology,
    potential_payloads: &[(&[Complex64], &[Complex64])],
    scalar_class_count: usize,
    scalar_classes: &[u32],
    phases: &[Complex64],
    fallback_outputs: &[OutputIR],
    publication: Option<&EigenPathPotentialPublication>,
    sample_index: usize,
    written_bundle: Option<&WrittenTypedEigenV2Bundle>,
    provenance: F,
) -> Result<Vec<crate::types::AuxiliaryArtifact>, RunError>
where
    F: FnOnce() -> Result<serde_json::Value, RunError>,
{
    let profile_outputs = publication.map_or(fallback_outputs, |p| p.outputs.as_slice());
    let (profile, _) = resolve_modal_storage_profile(profile_outputs);
    let selected = if let Some(publication) = publication {
        if publication.sample_index != sample_index {
            return Err(RunError {
                message: "path potential selector sample index does not match its artifact sample"
                    .to_string(),
            });
        }
        publication.pretracking_mode_indices(potential_payloads.len())?
    } else {
        requested_mode_indices_for_result(fallback_outputs, potential_payloads.len())?
    };
    if selected.is_empty() || profile == fullmag_ir::ModalStorageProfileIR::Visualization {
        return Ok(Vec::new());
    }

    let mut provenance = provenance()?;
    let potential_order = provenance
        .get("potential_order")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(1);
    let mut p2_gradient_workspace: Option<native_fem::P2VolumeAverageGradientWorkspace> = None;
    let mut p2_periodic_map: Option<native_fem::P2PeriodicDofMap> = None;
    let mut artifacts = Vec::new();
    for raw_mode_index in selected {
        let mode_index = raw_mode_index as usize;
        let Some((phi_vector, floquet_potential_real_split)) =
            potential_payloads.get(mode_index).copied()
        else {
            continue;
        };
        let phi_reduced_all = if !phi_vector.is_empty() {
            if potential_order == 2 && phi_vector.len() > scalar_class_count {
                phi_vector.to_vec()
            } else if potential_order >= 2 {
                return Err(RunError {
                    message: format!(
                        "native potential order {potential_order} is not exportable as H1(P2), or its phi payload has {} coefficients instead of a complete vector larger than {} scalar classes",
                        phi_vector.len(), scalar_class_count
                    ),
                });
            } else if phi_vector.len() == scalar_class_count {
                phi_vector.to_vec()
            } else {
                return Err(RunError {
                    message: format!(
                        "native shared-domain phi payload has {} coefficients; expected {} scalar classes (potential_order={potential_order})",
                        phi_vector.len(), scalar_class_count
                    ),
                });
            }
        } else if !floquet_potential_real_split.is_empty() {
            if potential_order == 2
                && floquet_potential_real_split.len() % 2 == 0
                && floquet_potential_real_split.len() / 2 > scalar_class_count
            {
                doubled_real_split_to_complex(
                    floquet_potential_real_split,
                    floquet_potential_real_split.len() / 2,
                )?
            } else if potential_order >= 2 {
                return Err(RunError {
                    message: "P2 physical potential export requires the full native H1(P2) coefficient vector".to_string(),
                });
            } else {
                doubled_real_split_to_complex(floquet_potential_real_split, scalar_class_count)?
            }
        } else {
            return Err(RunError {
                message: format!(
                    "requested shared-domain mode {mode_index} has no scalar potential payload"
                ),
            });
        };

        let mut p2_element_fields: Option<Vec<[Complex64; 3]>> = None;
        let mut p2_coefficients_owned: Option<Vec<Complex64>> = None;
        let reduced = if potential_order == 2 {
            let is_identity_open_map = scalar_class_count == topology.n_nodes
                && topology.periodic_node_pairs.is_empty()
                && scalar_classes.len() == topology.n_nodes
                && phases.len() == topology.n_nodes
                && scalar_classes
                    .iter()
                    .enumerate()
                    .all(|(idx, &cls)| cls as usize == idx)
                && phases.iter().all(|p| {
                    p.re.to_bits() == 1.0_f64.to_bits() && p.im.to_bits() == 0.0_f64.to_bits()
                });
            if p2_gradient_workspace.is_none() {
                let source_mesh = mesh.ok_or_else(|| RunError {
                    message: "P2 physical potential export requires the source mesh for MFEM element-gradient recovery".to_string(),
                })?;
                let workspace = native_fem::P2VolumeAverageGradientWorkspace::new(source_mesh)?;
                if workspace.element_count() != topology.n_elements {
                    return Err(RunError {
                        message: format!(
                            "MFEM P2 recovery workspace element count {} does not match mesh topology element count {}",
                            workspace.element_count(),
                            topology.n_elements
                        ),
                    });
                }
                if !is_identity_open_map {
                    p2_periodic_map = Some(workspace.periodic_dof_map(
                        source_mesh,
                        scalar_classes,
                        scalar_class_count,
                    )?);
                }
                p2_gradient_workspace = Some(workspace);
            }
            let workspace = p2_gradient_workspace
                .as_mut()
                .expect("P2 workspace is initialized above");
            let lifted_full = if is_identity_open_map {
                if phi_reduced_all.len() != workspace.phi_dof_count() {
                    return Err(RunError {
                        message: format!(
                            "native P2 phi payload length {} does not match MFEM H1(P2) DOF count {}",
                            phi_reduced_all.len(),
                            workspace.phi_dof_count()
                        ),
                    });
                }
                phi_reduced_all.clone()
            } else {
                p2_periodic_map
                    .as_ref()
                    .expect("periodic P2 DOF map is initialized above")
                    .lift_reduced(&phi_reduced_all, phases)?
            };
            if let Some(object) = provenance.as_object_mut() {
                object.insert(
                    "potential_export_projection".to_string(),
                    serde_json::json!("h1_p2_vertex_nodal_trace"),
                );
                object.insert(
                    "potential_dof_count".to_string(),
                    serde_json::json!(phi_reduced_all.len()),
                );
            }
            if profile == fullmag_ir::ModalStorageProfileIR::Qualification {
                let phi_re = lifted_full.iter().map(|value| value.re).collect::<Vec<_>>();
                let phi_im = lifted_full.iter().map(|value| value.im).collect::<Vec<_>>();
                let recovered = workspace.evaluate(&phi_re, &phi_im)?;
                p2_element_fields = Some(
                    recovered
                        .into_iter()
                        .map(|field| {
                            [
                                Complex64::new(field[0], field[1]),
                                Complex64::new(field[2], field[3]),
                                Complex64::new(field[4], field[5]),
                            ]
                        })
                        .collect(),
                );
            }
            p2_coefficients_owned = Some(lifted_full);
            phi_reduced_all[..scalar_class_count].to_vec()
        } else {
            phi_reduced_all
        };
        let open_k0_phi_zarr_ref =
            written_bundle.and_then(|bundle| bundle.phi_zarr_ref(sample_index, raw_mode_index as u64));
        if let Some(p2_coefficients) = p2_coefficients_owned.as_deref() {
            artifacts.extend(physical_potential_artifacts_for_profile_with_p2(
                topology,
                &reduced,
                scalar_class_count,
                scalar_classes,
                phases,
                p2_coefficients,
                p2_element_fields.as_deref(),
                sample_index,
                mode_index,
                &provenance,
                profile,
                open_k0_phi_zarr_ref,
            )?);
        } else {
            artifacts.extend(physical_potential_artifacts_for_profile(
                topology,
                &reduced,
                scalar_class_count,
                scalar_classes,
                phases,
                sample_index,
                mode_index,
                &provenance,
                profile,
                open_k0_phi_zarr_ref,
            )?);
        }
    }
    Ok(artifacts)
}

#[cfg(test)]
mod path_potential_publication_tests {
    use super::*;

    fn output(
        all_modes: bool,
        indices: Vec<u32>,
        branches: Vec<u32>,
        sample_selector: Option<fullmag_ir::SampleSelectorIR>,
    ) -> OutputIR {
        OutputIR::EigenMode {
            field: "mode".into(),
            all_modes,
            indices,
            branches,
            sample_selector,
            profile: fullmag_ir::ModalStorageProfileIR::Scientific,
            legacy_export: false,
        }
    }

    fn emit_for_path_publication(
        outputs: Vec<OutputIR>,
        sample_index: usize,
        sample_label: Option<String>,
    ) -> Vec<crate::types::AuxiliaryArtifact> {
        let plan = crate::fem::eigen_tests::minimal_native_modal_plan();
        let topology = MeshTopology::from_ir(&plan.mesh).expect("fixture topology is valid");
        let classes = vec![0; topology.n_nodes];
        let phases = vec![Complex64::new(1.0, 0.0); topology.n_nodes];
        let phi_zero = [Complex64::new(1.0, 2.0)];
        let phi_one = [Complex64::new(3.0, 4.0)];
        let empty: [Complex64; 0] = [];
        let payloads = [
            (phi_zero.as_slice(), empty.as_slice()),
            (phi_one.as_slice(), empty.as_slice()),
        ];
        let tracking_outputs = super::super::eigen_path::eigen_path_tracking_outputs(&[], 2);
        assert!(tracking_outputs.iter().any(|output| matches!(
            output,
            OutputIR::EigenMode {
                all_modes: true,
                ..
            }
        )));
        let publication = EigenPathPotentialPublication {
            outputs,
            sample_index,
            sample_label,
        };
        let mut provenance_called = false;
        let artifacts = physical_potential_artifacts_for_path_selector(
            None,
            &topology,
            &payloads,
            1,
            &classes,
            &phases,
            &tracking_outputs,
            Some(&publication),
            sample_index,
            None,
            || {
                provenance_called = true;
                Ok(serde_json::json!({
                    "source_mesh_topology_sha256": "sha256:fixture-mesh",
                    "operator_input_signature_sha256": "sha256:fixture-operator",
                    "phase_constraint_sha256": "sha256:fixture-phase",
                }))
            },
        )
        .expect("selected physical potential artifacts are generated");
        assert_eq!(provenance_called, !artifacts.is_empty());
        assert_eq!(phi_zero, [Complex64::new(1.0, 2.0)]);
        assert_eq!(phi_one, [Complex64::new(3.0, 4.0)]);
        artifacts
    }

    #[test]
    fn path_potential_sidecars_follow_public_sample_and_mode_selection_before_expansion() {
        assert!(emit_for_path_publication(vec![], 5, Some("X".into())).is_empty());

        let explicit = output(
            false,
            vec![1],
            vec![],
            Some(fullmag_ir::SampleSelectorIR {
                sample_indices: vec![5],
                sample_labels: vec!["X".into()],
            }),
        );
        let selected = emit_for_path_publication(vec![explicit], 5, Some("X".into()));
        assert_eq!(selected.len(), 2);
        assert!(selected.iter().all(|artifact| artifact
            .relative_path
            .contains("sample_0005/mode_0001/")));
        assert!(selected
            .iter()
            .any(|a| a.relative_path.ends_with("physical_potential.v2.json")));
        assert!(selected
            .iter()
            .any(|a| a.relative_path.ends_with("potential_full.bin")));

        let wrong_sample = output(
            false,
            vec![1],
            vec![],
            Some(fullmag_ir::SampleSelectorIR {
                sample_indices: vec![6],
                sample_labels: vec!["Y".into()],
            }),
        );
        assert!(emit_for_path_publication(vec![wrong_sample], 5, Some("X".into())).is_empty());

        let all_modes = emit_for_path_publication(vec![output(true, vec![], vec![], None)], 5, None);
        assert_eq!(all_modes.len(), 4);
        assert!(all_modes.iter().any(|artifact| artifact
            .relative_path
            .contains("sample_0005/mode_0000/")));
        assert!(all_modes.iter().any(|artifact| artifact
            .relative_path
            .contains("sample_0005/mode_0001/")));

        let branch_candidates =
            emit_for_path_publication(vec![output(false, vec![], vec![7], None)], 5, None);
        assert!(branch_candidates.is_empty());

        let plan = crate::fem::eigen_tests::minimal_native_modal_plan();
        let topology = MeshTopology::from_ir(&plan.mesh).unwrap();
        let classes = vec![0; topology.n_nodes];
        let phases = vec![Complex64::new(1.0, 0.0); topology.n_nodes];
        let phi = [Complex64::new(1.0, 2.0)];
        let empty: [Complex64; 0] = [];
        let payloads = [(phi.as_slice(), empty.as_slice()), (phi.as_slice(), empty.as_slice())];
        let legacy_single_k = physical_potential_artifacts_for_path_selector(
            None,
            &topology,
            &payloads,
            1,
            &classes,
            &phases,
            &[output(true, vec![], vec![], None)],
            None,
            5,
            None,
            || {
                Ok(serde_json::json!({
                    "source_mesh_topology_sha256": "sha256:fixture-mesh",
                    "operator_input_signature_sha256": "sha256:fixture-operator",
                    "phase_constraint_sha256": "sha256:fixture-phase",
                }))
            },
        )
        .unwrap();
        assert_eq!(legacy_single_k.len(), 4);
    }

    #[test]
    fn native_window_profile_wiring_aliases_open_k0_scientific_and_honors_all_profiles() {
        use super::super::eigen_native_artifacts::native_modal_artifacts_with_typed_bundle;
        use super::super::eigen_physical_potential::reconstruct_element_demag_field_from_full_potential;
        use fullmag_ir::ModalStorageProfileIR;

        let plan = crate::fem::eigen_tests::bounded_open_airbox_k0_execution_plan();
        let topology = MeshTopology::from_ir(&plan.mesh).expect("open airbox topology");
        let n_nodes = topology.n_nodes;
        let classes: Vec<u32> = (0..n_nodes as u32).collect();
        let phases = vec![Complex64::new(1.0, 0.0); n_nodes];
        let equilibrium = plan.equilibrium_magnetization.clone();
        let reduction = super::super::eigen_shared_domain::full_physical_magnetic_reduction_map(&topology);
        let bases = super::super::eigen_projection::tangent_bases(&equilibrium);
        let n_dof = 2 * reduction.active_nodes.len();
        let q: Vec<Complex64> = (0..n_dof)
            .map(|idx| Complex64::new(0.25 + idx as f64 * 0.05, -0.1 * idx as f64))
            .collect();
        let phi: Vec<Complex64> = (0..n_nodes)
            .map(|idx| Complex64::new(0.5 + idx as f64 * 0.125, -0.25 + idx as f64 * 0.0625))
            .collect();
        let mode = crate::fem::eigen_native_result::NativeModalEigenpair {
            cluster_id: 0,
            frequency_hz: 1.5e9,
            omega_rad_s: std::f64::consts::TAU * 1.5e9,
            eigenvalue_real: 0.0,
            eigenvalue_imag: std::f64::consts::TAU * 1.5e9,
            residual_absolute_l2: Some(1.0e-11),
            residual_relative_l2: 1.0e-11,
            residual_linf: Some(1.0e-11),
            mass_norm: 1.0,
            block_residual_q: 1.0e-11,
            block_residual_phi: 1.0e-11,
            block_residual_gauge: None,
            backend_reported_residual: Some(1.0e-11),
            q_vector: q.clone(),
            vector: q,
            phi_vector: phi.clone(),
            floquet_descriptor_certified: false,
            floquet_full_descriptor_certified: false,
            floquet_seam_frame_certified: false,
            floquet_gauge_policy_satisfied: false,
            floquet_geometric_bc_certified: false,
            floquet_poisson_boundary_kind: None,
            floquet_poisson_gauge_policy: None,
            floquet_potential_representation: None,
            floquet_magnetic_relative_residual: None,
            floquet_potential_relative_residual: None,
            floquet_full_magnetic_relative_residual: None,
            floquet_full_potential_relative_residual: None,
            floquet_scalar_phase_seam_relative_residual: None,
            floquet_tangent_frame_seam_relative_residual: None,
            floquet_cartesian_magnetic_seam_relative_residual: None,
            floquet_equilibrium_pair_relative_residual: None,
            floquet_potential_real_split: Vec::new(),
        };
        let mass_weights = vec![1.0; reduction.active_nodes.len()];
        let diag = serde_json::json!({
            "solver_adapter": "k0_poisson_airbox_cpu_schur_slepc",
            "engine_id": "native_fem.frequency_domain.k0_poisson_airbox_cpu_schur_slepc.v1",
            "demag_kind": "open_airbox_k0",
            "execution_lane": "production_cpu",
            "solve_succeeded": true,
            "fields_available": true,
            "equilibrium_artifact_sha256": format!("sha256:{}", "1".repeat(64)),
            "source_mesh_topology_sha256": plan.mesh.mixed_topology_fingerprint_v3().unwrap(),
            "operator_input_signature_sha256": format!("sha256:{}", "a".repeat(64)),
            "phase_constraint_sha256": format!("sha256:{}", "b".repeat(64)),
            "window_complete": true,
            "spectrum_completeness": "certified_window",
        });
        let provenance = serde_json::json!({
            "source_mesh_topology_sha256": plan.mesh.mixed_topology_fingerprint_v3().unwrap(),
            "operator_input_signature_sha256": format!("sha256:{}", "a".repeat(64)),
            "phase_constraint_sha256": format!("sha256:{}", "b".repeat(64)),
        });
        let empty: [Complex64; 0] = [];
        let payloads = [(phi.as_slice(), empty.as_slice())];

        let run_profile = |profile: ModalStorageProfileIR| {
            let outputs = vec![OutputIR::EigenMode {
                field: "mode".into(),
                all_modes: true,
                indices: Vec::new(),
                branches: Vec::new(),
                sample_selector: None,
                profile,
                legacy_export: false,
            }];
            let (mut artifacts, bundle) = native_modal_artifacts_with_typed_bundle(
                &plan,
                &outputs,
                &equilibrium,
                &reduction,
                &bases,
                std::slice::from_ref(&mode),
                Some(&mass_weights),
                diag.clone(),
                0,
                None,
                None,
                None,
                None,
                0,
                None,
                false,
            )
            .unwrap();
            let pot_artifacts = physical_potential_artifacts_for_path_selector(
                Some(&plan.mesh),
                &topology,
                &payloads,
                n_nodes,
                &classes,
                &phases,
                &outputs,
                None,
                0,
                Some(&bundle),
                || Ok(provenance.clone()),
            )
            .unwrap();
            artifacts.extend(pot_artifacts);
            (artifacts, bundle)
        };

        let (qual_artifacts, _) = run_profile(ModalStorageProfileIR::Qualification);
        let qual_demag = &qual_artifacts
            .iter()
            .find(|a| a.relative_path == "eigen/mode_fields/sample_0000/mode_0000/demag_element_full.bin")
            .expect("Qualification emits demag_element_full.bin")
            .bytes;
        assert!(qual_artifacts
            .iter()
            .any(|a| a.relative_path == "eigen/mode_fields/sample_0000/mode_0000/physical_potential.v1.json"));
        assert!(qual_artifacts
            .iter()
            .any(|a| a.relative_path == "eigen/mode_fields/sample_0000/mode_0000/potential_full.bin"));

        let (viz_artifacts, _) = run_profile(ModalStorageProfileIR::Visualization);
        assert!(viz_artifacts.iter().all(|a| {
            !a.relative_path.contains("physical_potential")
                && !a.relative_path.ends_with("potential_full.bin")
                && !a.relative_path.ends_with("demag_element_full.bin")
        }));

        let (sci_artifacts, sci_bundle) = run_profile(ModalStorageProfileIR::Scientific);
        let (expected_zarr_path, expected_zarr_sha) =
            sci_bundle.phi_zarr_ref(0, 0).expect("Scientific emits phi_reduced_complex");
        assert!(sci_artifacts
            .iter()
            .all(|a| !a.relative_path.ends_with("potential_full.bin")
                && !a.relative_path.ends_with("demag_element_full.bin")
                && !a.relative_path.ends_with("physical_potential.v1.json")));
        let v2_bytes = &sci_artifacts
            .iter()
            .find(|a| a.relative_path == "eigen/mode_fields/sample_0000/mode_0000/physical_potential.v2.json")
            .expect("Scientific open-k0 emits physical_potential.v2.json")
            .bytes;
        let v2: serde_json::Value = serde_json::from_slice(v2_bytes).unwrap();
        assert_eq!(v2["schema_version"], "fem_modal_physical_potential.v2");
        assert_eq!(v2["potential"]["path"], expected_zarr_path);
        assert_eq!(v2["potential"]["sha256"], expected_zarr_sha);
        assert_eq!(v2["potential"]["storage_format"], "zarr_chunk");
        assert_eq!(
            v2["potential"]["representation_identity"],
            "open_k0_identity_map"
        );
        assert_eq!(v2["demag_field"]["storage"], "on_demand_p1_gradient");

        let chunk_bytes = &sci_artifacts
            .iter()
            .find(|a| a.relative_path == expected_zarr_path)
            .expect("referenced Zarr chunk exists")
            .bytes;
        let phi_from_zarr: Vec<Complex64> = chunk_bytes
            .chunks_exact(16)
            .map(|c| {
                Complex64::new(
                    f64::from_le_bytes(c[0..8].try_into().unwrap()),
                    f64::from_le_bytes(c[8..16].try_into().unwrap()),
                )
            })
            .collect();
        let reconstructed =
            reconstruct_element_demag_field_from_full_potential(&topology, &phi_from_zarr).unwrap();
        let reconstructed_bytes: Vec<u8> = reconstructed
            .iter()
            .flatten()
            .flat_map(|c| c.re.to_le_bytes().into_iter().chain(c.im.to_le_bytes()))
            .collect();
        assert_eq!(reconstructed_bytes.len(), qual_demag.len());
        for (a, b) in reconstructed_bytes.chunks_exact(8).zip(qual_demag.chunks_exact(8)) {
            assert_eq!(
                f64::from_le_bytes(a.try_into().unwrap()).to_bits(),
                f64::from_le_bytes(b.try_into().unwrap()).to_bits()
            );
        }
    }

    #[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
    #[test]
    fn path_selector_keeps_full_h1_p2_zarr_for_scientific_and_exact_fields_for_qualification() {
        use fullmag_ir::ModalStorageProfileIR;
        use sha2::{Digest, Sha256};

        let mesh = fullmag_ir::MeshIR {
            quadratic_geometry: None,
            mesh_name: "selector_p2_prism".to_string(),
            nodes: vec![
                [0.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, 0.0, 1.0],
                [1.0, 0.0, 1.0],
                [0.0, 1.0, 1.0],
            ],
            cells: fullmag_ir::FemConnectivityIR {
                types: vec![fullmag_ir::FemCellTypeIR::Prism6],
                offsets: vec![0, 6],
                nodes: vec![0, 1, 2, 3, 4, 5],
                global_ordinals: vec![0],
                mesh_parts: Vec::new(),
            },
            element_markers: vec![1],
            facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![[0, 1, 2]]),
            boundary_markers: vec![1],
            periodic_boundary_pairs: Vec::new(),
            periodic_node_pairs: Vec::new(),
            per_domain_quality: std::collections::HashMap::new(),
        };
        fullmag_ir::validate_mesh_for_execution(&mesh).unwrap();
        let topology = MeshTopology::from_ir(&mesh).unwrap();
        let mut workspace = native_fem::P2VolumeAverageGradientWorkspace::new(&mesh).unwrap();
        assert_eq!(workspace.element_count(), topology.n_elements);
        let classes = (0..topology.n_nodes as u32).collect::<Vec<_>>();
        let phases = vec![Complex64::new(1.0, 0.0); topology.n_nodes];
        let vertex_trace = (0..topology.n_nodes)
            .map(|node| Complex64::new(mesh.nodes[node][0], 0.25 * node as f64))
            .collect::<Vec<_>>();
        let phi = vertex_trace
            .iter()
            .copied()
            .chain((0..workspace.phi_dof_count() - topology.n_nodes)
                .map(|dof| Complex64::new(10.0 + dof as f64, -0.5 * dof as f64)))
            .collect::<Vec<_>>();
        let phi_bytes = phi
            .iter()
            .flat_map(|value| {
                value
                    .re
                    .to_le_bytes()
                    .into_iter()
                    .chain(value.im.to_le_bytes())
            })
            .collect::<Vec<_>>();
        let zarr_path =
            "eigen/coefficients.zarr/sample_0000/mode_0000/phi_reduced_complex/0.0";
        let zarr_sha = format!("sha256:{:x}", Sha256::digest(&phi_bytes));
        let mut bundle = WrittenTypedEigenV2Bundle::default();
        bundle
            .phi_zarr_refs
            .insert((0, 0), (zarr_path.to_string(), zarr_sha));
        let empty: [Complex64; 0] = [];
        let payloads = [(phi.as_slice(), empty.as_slice())];
        let provenance = || {
            Ok(serde_json::json!({
                "source_mesh_topology_sha256": "sha256:mesh",
                "operator_input_signature_sha256": "sha256:operator",
                "phase_constraint_sha256": "sha256:phase",
                "potential_order": 2,
            }))
        };

        let outputs = |profile| {
            vec![OutputIR::EigenMode {
                field: "mode".into(),
                all_modes: true,
                indices: Vec::new(),
                branches: Vec::new(),
                sample_selector: None,
                profile,
                legacy_export: false,
            }]
        };
        let scientific = physical_potential_artifacts_for_path_selector(
            Some(&mesh),
            &topology,
            &payloads,
            topology.n_nodes,
            &classes,
            &phases,
            &outputs(ModalStorageProfileIR::Scientific),
            None,
            0,
            Some(&bundle),
            provenance,
        )
        .unwrap();
        assert_eq!(scientific.len(), 1);
        let manifest: serde_json::Value = serde_json::from_slice(&scientific[0].bytes).unwrap();
        assert_eq!(manifest["potential"]["path"], zarr_path);
        assert_eq!(manifest["potential"]["basis"], "native_mfem_h1_p2");
        assert_eq!(
            manifest["potential"]["dof_layout"],
            "native_mfem_h1_p2_true_dof_order"
        );
        assert_eq!(
            manifest["demag_field"]["storage"],
            "on_demand_mfem_h1_p2_volume_average_gradient"
        );

        let qualification = physical_potential_artifacts_for_path_selector(
            Some(&mesh),
            &topology,
            &payloads,
            topology.n_nodes,
            &classes,
            &phases,
            &outputs(ModalStorageProfileIR::Qualification),
            None,
            0,
            Some(&bundle),
            provenance,
        )
        .unwrap();
        assert!(qualification
            .iter()
            .any(|artifact| artifact.relative_path.ends_with("demag_element_full.bin")));

        // A P2 provenance record with only the P1 trace must fail closed instead
        // of silently exporting it as a valid P1 potential.
        let truncated_payloads = [(vertex_trace.as_slice(), empty.as_slice())];
        assert!(physical_potential_artifacts_for_path_selector(
            Some(&mesh),
            &topology,
            &truncated_payloads,
            topology.n_nodes,
            &classes,
            &phases,
            &outputs(ModalStorageProfileIR::Scientific),
            None,
            0,
            Some(&bundle),
            provenance,
        )
        .is_err());
    }
}

#[derive(Debug, Clone)]
pub(super) struct NativeModalMagneticPencilPayload {
    pub(super) dependency_digest: String,
    pub(super) gamma0_m_per_a_s: f64,
}

pub(super) fn native_modal_run_result(
    status: RunStatus,
    stats: StepStats,
    final_magnetization: Vec<Vector3>,
) -> RunResult {
    RunResult {
        status,
        steps: vec![stats],
        final_magnetization,
        completion: Some(crate::relaxation::resolve_stage_completion(
            status,
            None,
            crate::relaxation::RelaxationCompletionMetrics::default(),
        )),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
// The numeric order is terminal priority; Stop wins if both callback actions
// are observed, without allowing a later Pause to undo cancellation.
#[repr(u8)]
pub(super) enum NativeModalControlRequest {
    None = 0,
    Pause = 1,
    Stop = 2,
}

pub(super) fn record_native_modal_control_request(
    requested_control: &AtomicU8,
    action: StepAction,
) {
    let value = match action {
        StepAction::Continue => NativeModalControlRequest::None as u8,
        StepAction::Pause => NativeModalControlRequest::Pause as u8,
        StepAction::Stop => NativeModalControlRequest::Stop as u8,
    };
    if value != NativeModalControlRequest::None as u8 {
        requested_control.fetch_max(value, Ordering::Relaxed);
    }
}

impl NativeModalControlRequest {
    pub(super) fn from_atomic_value(value: u8) -> Self {
        match value {
            value if value == Self::Pause as u8 => Self::Pause,
            value if value == Self::Stop as u8 => Self::Stop,
            _ => Self::None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum NativeModalTerminalState {
    Completed,
    Cancelled,
    Paused,
}

impl NativeModalTerminalState {
    pub(super) fn resolve(
        interrupted: bool,
        requested_control: NativeModalControlRequest,
    ) -> Self {
        if !interrupted {
            Self::Completed
        } else if requested_control == NativeModalControlRequest::Pause {
            Self::Paused
        } else {
            Self::Cancelled
        }
    }

    pub(super) fn is_interrupted(self) -> bool {
        self != Self::Completed
    }

    pub(super) fn run_status(self) -> RunStatus {
        match self {
            Self::Completed => RunStatus::Completed,
            Self::Cancelled => RunStatus::Cancelled,
            Self::Paused => RunStatus::Paused,
        }
    }

    pub(super) fn diagnostics_stop_reason(self) -> Option<&'static str> {
        match self {
            Self::Completed => None,
            Self::Cancelled => Some("cancel_requested"),
            Self::Paused => Some("pause_requested"),
        }
    }

    pub(super) fn partial_stop_reason(self) -> Option<&'static str> {
        match self {
            Self::Completed => None,
            Self::Cancelled => Some("cancelled"),
            Self::Paused => Some("pause_requested"),
        }
    }
}

fn record_bdmm_selection(
    plan: &FemEigenPlanIR,
    diagnostics: &mut serde_json::Value,
    result: &serde_json::Value,
    physical_modes: usize,
) {
    if !plan.enable_demag && matches!(plan.operator.kind, fullmag_ir::EigenOperatorIR::Bdmm(_)) {
        diagnostics["bdmm_selection"] = serde_json::json!({
            "physical_mode_cap": plan.count,
            "candidate_count": result["modes"].as_array().map(Vec::len),
            "physical_mode_count": physical_modes,
            "window_certified": false,
        });
    }
}

pub(super) fn apply_native_modal_terminal_diagnostics(
    diagnostics: &mut serde_json::Value,
    terminal_state: NativeModalTerminalState,
) -> Result<(), RunError> {
    if !terminal_state.is_interrupted() {
        return Ok(());
    }
    let stop_reason = terminal_state
        .diagnostics_stop_reason()
        .ok_or_else(|| RunError {
            message: "interrupted native modal state is missing a stop reason".to_string(),
        })?;
    let object = diagnostics.as_object_mut().ok_or_else(|| RunError {
        message: "native modal solver diagnostics must be a JSON object".to_string(),
    })?;
    object.insert("status".to_string(), serde_json::json!("interrupted"));
    object.insert("complete".to_string(), serde_json::json!(false));
    object.insert("stop_reason".to_string(), serde_json::json!(stop_reason));
    object.insert(
        "partial_artifacts_available".to_string(),
        serde_json::json!(true),
    );
    Ok(())
}

pub(super) fn build_native_modal_artifacts_after_progress<T>(
    action: StepAction,
    terminal_state: &mut NativeModalTerminalState,
    solver_diagnostics: &mut serde_json::Value,
    build: impl FnOnce(&serde_json::Value) -> Result<T, RunError>,
) -> Result<T, RunError> {
    if *terminal_state == NativeModalTerminalState::Completed {
        let requested_control = match action {
            StepAction::Continue => NativeModalControlRequest::None,
            StepAction::Stop => NativeModalControlRequest::Stop,
            StepAction::Pause => NativeModalControlRequest::Pause,
        };
        if requested_control != NativeModalControlRequest::None {
            *terminal_state = NativeModalTerminalState::resolve(true, requested_control);
        }
    }
    apply_native_modal_terminal_diagnostics(solver_diagnostics, *terminal_state)?;
    build(solver_diagnostics)
}

pub(super) fn append_native_modal_partial_artifact(
    auxiliary_artifacts: &mut Vec<AuxiliaryArtifact>,
    terminal_state: NativeModalTerminalState,
    preserved_mode_count: usize,
) -> Result<(), RunError> {
    let Some(stop_reason) = terminal_state.partial_stop_reason() else {
        return Ok(());
    };
    auxiliary_artifacts.push(json_artifact(
        "eigen/partial.v1.json",
        &serde_json::json!({
            "schema_version": "fem_k0_modal_partial.v1",
            "complete": false,
            "stop_reason": stop_reason,
            "preserved_mode_count": preserved_mode_count,
        }),
    )?);
    Ok(())
}

pub(super) fn append_native_modal_terminal_artifacts(
    auxiliary_artifacts: &mut Vec<AuxiliaryArtifact>,
    terminal_state: NativeModalTerminalState,
    sample_index: usize,
    preserved_mode_count: usize,
) -> Result<(), RunError> {
    if !terminal_state.is_interrupted() {
        return Ok(());
    }
    let partial_stop_reason = terminal_state
        .partial_stop_reason()
        .ok_or_else(|| RunError {
            message: "interrupted native modal state is missing a partial stop reason".to_string(),
        })?;
    let manifest_artifact = auxiliary_artifacts
        .iter_mut()
        .find(|artifact| artifact.relative_path == "frequency_domain/manifest.v1.json")
        .ok_or_else(|| RunError {
            message: "native Floquet interruption is missing its frequency-domain manifest"
                .to_string(),
        })?;
    let mut manifest = serde_json::from_slice::<serde_json::Value>(&manifest_artifact.bytes)
        .map_err(|error| RunError {
            message: format!(
                "native Floquet interruption frequency-domain manifest is invalid JSON: {error}"
            ),
        })?;
    let manifest_object = manifest.as_object_mut().ok_or_else(|| RunError {
        message: "native Floquet frequency-domain manifest must be a JSON object".to_string(),
    })?;
    manifest_object.insert("status".to_string(), serde_json::json!("interrupted"));
    manifest_object.insert("complete".to_string(), serde_json::json!(false));
    manifest_artifact.bytes = serde_json::to_vec_pretty(&manifest).map_err(|error| RunError {
        message: format!("failed to serialize native Floquet interruption manifest: {error}"),
    })?;
    auxiliary_artifacts.push(json_artifact(
        "eigen/partial.v1.json",
        &serde_json::json!({
            "schema_version": "fem_floquet_modal_partial.v1",
            "complete": false,
            "stop_reason": partial_stop_reason,
            "sample_index": sample_index,
            "preserved_mode_count": preserved_mode_count,
        }),
    )?);
    Ok(())
}

pub(super) fn execute_native_modal_window(
    plan: &FemEigenPlanIR,
    outputs: &[OutputIR],
    initial_magnetization: Vec<Vector3>,
    equilibrium: Vec<Vector3>,
    observables: EffectiveFieldObservables,
    relaxation_steps: u64,
    problem: &FemLlgProblem,
    source_artifact: Option<&LoadedEquilibriumArtifact>,
    source_relax_handoff: Option<&AcceptedFemRelaxStageHandoff>,
    topology: &MeshTopology,
    reduction: &ReductionMap,
    bases: &[(Vector3, Vector3)],
    runner_operator: Option<(&DMatrix<f64>, &DMatrix<f64>)>,
    mut progress: Option<&mut FemEigenProgressCallback<'_>>,
    active_nodes: usize,
    effective_dof: usize,
    artifact_sample_index: usize,
    state_artifact_sample_index: Option<usize>,
    execution_target: native_fem::NativeModalExecutionTarget,
    planned_execution: Option<PlannedFemEigenExecution<'_>>,
    expected_handoff: Option<&AcceptedFemEigenEquilibriumHandoff>,
    potential_publication: Option<&EigenPathPotentialPublication>,
) -> Result<ExecutedRun, RunError> {
    let solver_kind = match execution_target {
        native_fem::NativeModalExecutionTarget::ProductionGpu => {
            NATIVE_GPU_MODAL_SHARED_DOMAIN_SOLVER_KIND
        }
        _ => NATIVE_CPU_MODAL_WINDOW_SOLVER_KIND,
    };
    let defer_mode_output_selection_binding = potential_publication.is_some();
    let action = emit_fem_eigen_progress(
        &mut progress,
        FemEigenProgress {
            phase: "solving_native_shift_invert",
            phase_index: 3,
            phase_count: 5,
            percent: 35.0,
            solver_kind,
            active_nodes,
            effective_dof,
            requested_modes: plan.count as usize,
            candidate_modes: plan.count as usize,
            computed_modes: 0,
            iteration: Some(0),
            // The native adapter reports its resolved EPS budget through the
            // callback. Do not publish a guessed outer-iteration cap before
            // that callback has supplied the configured value.
            max_iterations: None,
            residual: None,
            warning: None,
            ..Default::default()
        },
    );
    if action != StepAction::Continue {
        let provenance = if execution_target == native_fem::NativeModalExecutionTarget::ProductionGpu {
            native_gpu_modal_shared_domain_execution_provenance(plan, None)
        } else {
            native_modal_execution_provenance(plan)
        };
        return interrupted_fem_eigen_run(
            action,
            "solving_native_shift_invert",
            initial_magnetization.clone(),
            equilibrium.clone(),
            Vec::new(),
            provenance,
        );
    }

    let shared_domain_requested = shared_domain_k0_modal_requested(plan)
        || native_cpu_modal_window_has_floquet_dynamic_demag_path(plan)
        || native_gpu_modal_window_has_floquet_dynamic_demag_path(plan);
    let shared_domain_linearization_state = if shared_domain_requested {
        Some(build_shared_domain_linearization_state(
            plan,
            topology,
            problem,
            source_artifact,
            source_relax_handoff,
            &equilibrium,
            &observables,
        )?)
    } else {
        None
    };
    let relax_to_eigen_handoff =
        match (expected_handoff, shared_domain_linearization_state.as_ref()) {
            (Some(handoff), Some(state)) => {
                handoff.validate_consumed_linearization(plan, &equilibrium, state)?;
                Some(handoff.clone())
            }
            // The runner-provided non-shared pencil has its own provenance
            // transport below.  It must not be forced through the shared
            // Poisson linearization state merely because a caller carried an
            // optional handoff token.
            (Some(_), None) if runner_operator.is_some() => None,
            (Some(_), None) => {
                return Err(RunError {
                    message: "relax_to_eigen_handoff_requires_linearization_state".to_string(),
                });
            }
            (None, Some(state))
                if matches!(
                    plan.equilibrium,
                    fullmag_ir::EquilibriumSourceIR::RelaxedInitialState
                ) =>
            {
                Some(
                    AcceptedFemEigenEquilibriumHandoff::from_accepted_linearization(
                        plan,
                        equilibrium.clone(),
                        state.equilibrium_artifact_digest.clone(),
                        state.linearization_state_digest.clone(),
                    )?,
                )
            }
            (None, _) => None,
        };
    let shared_domain_problem = if shared_domain_requested {
        Some(build_native_shared_domain_modal_problem(
            plan,
            topology,
            &equilibrium,
            &observables,
            shared_domain_linearization_state.as_ref(),
            artifact_sample_index,
        )?)
    } else {
        None
    };
    let open_airbox_boundary_identity = if open_airbox_k0_modal_requested(plan) {
        Some(native_open_airbox_boundary_identity(
            shared_domain_problem.as_ref().ok_or_else(|| RunError {
                message: "open_airbox_k0 requires the certified shared-domain payload".to_string(),
            })?,
        )?)
    } else {
        None
    };
    if shared_domain_problem.is_some() && runner_operator.is_some() {
        return Err(RunError {
            message: "native shared-domain modal production must not assemble or transport a runner operator"
                .to_string(),
        });
    }
    if shared_domain_problem.is_none() && runner_operator.is_none() {
        return Err(RunError {
            message: "native non-shared-domain modal production requires the explicit runner operator payload"
                .to_string(),
        });
    }
    let mut operator_diagnostics_value = if let Some((stiffness_field, mass)) = runner_operator {
        full_2x2_native_operator_diagnostics_json(plan, stiffness_field, mass, active_nodes)
    } else {
        serde_json::json!({
            "schema_version": "frequency_domain_operator_diagnostics.v1",
            "payload_kind": "certified_shared_domain",
            "assembly_owner": "native_mfem",
            "runner_operator_transport": "disabled",
        })
    };
    if let (Some(identity), Some(object)) = (
        open_airbox_boundary_identity.as_ref(),
        operator_diagnostics_value.as_object_mut(),
    ) {
        object.insert("demag_kind".to_string(), serde_json::json!("open_airbox_k0"));
        object.insert(
            "magnetostatic_bc".to_string(),
            serde_json::json!("open_airbox_k0"),
        );
        object.insert(
            "outer_boundary_kind".to_string(),
            serde_json::json!(identity.outer_boundary_kind),
        );
        object.insert(
            "boundary_kind".to_string(),
            serde_json::json!(identity.boundary_kind),
        );
        object.insert(
            "boundary_marker".to_string(),
            serde_json::json!(identity.boundary_marker),
        );
        object.insert(
            "robin_beta".to_string(),
            serde_json::json!(identity.robin_beta),
        );
        object.insert(
            "boundary_gauge_digest".to_string(),
            serde_json::json!(identity.boundary_gauge_digest),
        );
    }
    // The explicit runner operator is also used by real non-Floquet lanes
    // (free, pinned and ordinary periodic boundaries).  This provenance
    // record is intentionally scoped to the actual Floquet boundary kind;
    // otherwise those lanes would publish a false Floquet identity while
    // their solver path remains valid.
    let bdmm_gyro = if runner_operator.is_some()
        && matches!(plan.operator.kind, fullmag_ir::EigenOperatorIR::Bdmm(_))
    {
        Some(bdmm_gyrotropic_row_major(topology, reduction, &equilibrium, bases)?)
    } else {
        None
    };
    let mut nonshared_floquet_provenance = runner_operator
        .filter(|_| {
            matches!(
                plan.spin_wave_bc.kind(),
                fullmag_ir::SpinWaveBoundaryKindIR::Floquet
            )
        })
        .map(|(stiffness_field, mass)| {
            build_nonshared_floquet_provenance(
                plan,
                topology,
                source_artifact,
                source_relax_handoff,
                &equilibrium,
                &observables,
                stiffness_field,
                mass,
                &match &bdmm_gyro {
                    Some(gyro) => gyro.clone(),
                    None => gyrotropic_matrix_row_major_from_tangent_mass(mass, active_nodes)?,
                },
                active_nodes,
                artifact_sample_index,
                &operator_diagnostics_value,
            )
        })
        .transpose()?;
    if let Some(provenance) = nonshared_floquet_provenance.as_ref() {
        if let Some(object) = operator_diagnostics_value.as_object_mut() {
            if let Some(fields) = provenance.native_input_diagnostics().as_object() {
                for (key, value) in fields {
                    object.insert(key.clone(), value.clone());
                }
            }
        }
    }
    let operator_diagnostics_json = if let Some(provenance) = nonshared_floquet_provenance.as_mut()
    {
        provenance.finalize_native_input_diagnostics(
            &mut operator_diagnostics_value,
            artifact_sample_index,
        )?
    } else {
        operator_diagnostics_value.to_string()
    };
    let shared_domain_identity = shared_domain_problem
        .as_ref()
        .map(|problem| -> Result<serde_json::Value, RunError> {
            let magnetic_reduced_node_sha256 = shared_domain_content_digest(
                "operator_input_magnetic_reduced_node_map",
                &problem.magnetic_reduced_node,
            )?;
            let scalar_reduced_node_sha256 = shared_domain_content_digest(
                "operator_input_scalar_reduced_node_map",
                &problem.scalar_reduced_node,
            )?;
            let saturation_magnetisation_sha256 = shared_domain_content_digest(
                "operator_input_saturation_magnetisation",
                &problem.saturation_magnetisation_a_per_m,
            )?;
            let phase_constraint = serde_json::json!({
                "phase_convention": format!("{:?}", plan.spin_wave_bc.phase_convention()),
                "k_vector": k_vector_json(plan.k_sampling.as_ref()),
                "periodic_node_pairs": plan.mesh.periodic_node_pairs,
                "periodic_boundary_pairs": plan.mesh.periodic_boundary_pairs,
                "magnetic_reduced_node": problem.magnetic_reduced_node,
                "scalar_reduced_node": problem.scalar_reduced_node,
                "tangent_bases": bases,
            });
            // This signature is deliberately independent of the lane-specific
            // floating-point equilibrium, tangent-frame and linearization
            // artifacts.  It identifies the physical/operator inputs that CPU
            // and GPU must receive for the same sample; those state artifacts
            // remain separate provenance identities below and are compared by
            // their accepted physical state, not by bitwise hash equality.
            let operator_input_signature = serde_json::json!({
                "schema_version": "frequency_domain_operator_input_signature.v1",
                "assembly_kind": "mfem_weak_form_shared_domain",
                "demag_kind": if reduction.complex_reduction {
                    "floquet_airbox"
                } else if open_airbox_k0_modal_requested(plan) {
                    "open_airbox_k0"
                } else {
                    "periodic_airbox_k0"
                },
                "matrix_equation": "L_eff q = lambda B_qq q; phi(q) = -P^-1 A_phiq q",
                "physics_contract_version": "micromagnetics_frequency_domain_v5",
                "operator_dictionary_version": "FrequencyOperatorDictionary.v1",
                "phasor_convention": "exp_plus_i_omega_t",
                "eigenvalue_mapping": "lambda_imag_positive_frequency",
                "phase_convention": format!("{:?}", plan.spin_wave_bc.phase_convention()),
                "k_vector": k_vector_json(plan.k_sampling.as_ref()),
                "periodic_mesh_certificate_sha256": problem.mesh_certificate_digest,
                "periodic_modal_equivalence_map_binding_sha256":
                    problem.mesh_certificate_map_binding_digest,
                "magnetic_reduced_node_sha256": magnetic_reduced_node_sha256,
                "scalar_reduced_node_sha256": scalar_reduced_node_sha256,
                "magnetic_reduced_node_count": problem.magnetic_reduced_node_count,
                "scalar_reduced_node_count": problem.scalar_reduced_node_count,
                "q_dof_count": problem.magnetic_reduced_node_count.saturating_mul(2),
                "phi_dof_count": problem.scalar_reduced_node_count,
                "magnetic_pair_count": problem.magnetic_pair_count,
                "airbox_pair_count": problem.airbox_pair_count,
                "boundary_kind": problem.boundary_kind,
                "boundary_marker": problem.boundary_marker,
                "robin_beta": problem.robin_beta,
                "mesh_snapshot_id": problem.mesh_snapshot_id,
                "material_snapshot_id": problem.material_snapshot_id,
                "physics_snapshot_id": problem.physics_snapshot_id,
                "boundary_snapshot_id": problem.boundary_snapshot_id,
                "demag_model": problem.demag_model,
                "saturation_magnetisation_sha256": saturation_magnetisation_sha256,
                "uniform_saturation_magnetisation_a_per_m":
                    problem.uniform_saturation_magnetisation_a_per_m,
                "gamma0_m_per_a_s": problem.gamma0_m_per_a_s,
            });
            let operator_input_signature_sha256 = shared_domain_content_digest(
                "operator_input_signature",
                &operator_input_signature,
            )?;
            let linearization_state =
                if let Some(state) = shared_domain_linearization_state.as_ref() {
                    serde_json::json!({
                        "linearization_state": state.linearization_state_digest,
                        "equilibrium_artifact": state.equilibrium_artifact_digest,
                        "periodic_mesh_certificate": state.periodic_mesh_certificate_digest,
                    })
                } else {
                    serde_json::json!({
                        "equilibrium": equilibrium,
                        "operator_diagnostics": operator_diagnostics_json,
                    })
                };
            Ok(serde_json::json!({
                "operator_input_signature_sha256": operator_input_signature_sha256,
                "phase_constraint_sha256": shared_domain_content_digest(
                    "phase_constraint",
                    &phase_constraint,
                )?,
                "equilibrium_artifact_sha256": problem.equilibrium_digest,
                "linearization_state_sha256": shared_domain_content_digest(
                    "linearization_state",
                    &linearization_state,
                )?,
                "periodic_mesh_certificate_sha256": problem.mesh_certificate_digest,
                "periodic_modal_equivalence_map_binding_sha256":
                    problem.mesh_certificate_map_binding_digest,
            }))
        })
        .transpose()?;
    let requested_control = AtomicU8::new(NativeModalControlRequest::None as u8);
    // Managed qualification can exercise the same native cancellation path as
    // an interactive stop without introducing a second solver implementation.
    // The deadline is opt-in and is intentionally read only by the modal
    // production path used by the cancellation gate.
    let cancellation_deadline = std::env::var("FULLMAG_FEM_EIGEN_CANCEL_AFTER_MS")
        .ok()
        .and_then(|raw| raw.parse::<u64>().ok())
        .map(|milliseconds| Instant::now() + Duration::from_millis(milliseconds));
    let live_progress_sink = RefCell::new(progress.take());
    let cancel_callback = || {
        requested_control.load(Ordering::Relaxed) != NativeModalControlRequest::None as u8
            || cancellation_deadline.is_some_and(|deadline| Instant::now() >= deadline)
    };
    let progress_callback = |progress_json: &str| {
        let Some(event) = native_modal_progress_event(
            progress_json,
            solver_kind,
            active_nodes,
            effective_dof,
            plan.count as usize,
        ) else {
            return;
        };
        if let Some(callback) = live_progress_sink.borrow_mut().as_deref_mut() {
            record_native_modal_control_request(&requested_control, callback(event));
        }
    };
    let runner_stiffness_omega =
        runner_operator.map(|(stiffness_field, _)| stiffness_field * plan.gyromagnetic_ratio);
    let runner_stiffness_row_major = runner_stiffness_omega
        .as_ref()
        .map(dmatrix_to_row_major)
        .unwrap_or_default();
    let runner_gyrotropic_row_major = match bdmm_gyro {
        Some(gyro) => gyro,
        None => runner_operator
            .map(|(_, mass)| gyrotropic_matrix_row_major_from_tangent_mass(mass, active_nodes))
            .transpose()?
            .unwrap_or_default(),
    };
    let runner_tangent_mass_row_major = runner_operator
        .map(|(_, mass)| dmatrix_to_row_major(mass))
        .unwrap_or_default();
    // The production SLEPc adapter has a sparse CSR route, but the runner
    // still keeps the dense matrices for modal-vector reconstruction and
    // diagnostics.  Transporting CSR as well lets the native solve use the
    // sparse operator instead of materialising another PETSc dense matrix.
    // This is intentionally limited to the non-shared-domain owner: the
    // shared-domain path already owns its sparse operator in native MFEM.
    let runner_sparse_storage = if runner_operator.is_some() {
        let tangent_dof = runner_stiffness_omega
            .as_ref()
            .map(|matrix| matrix.nrows())
            .unwrap_or(0);
        Some((
            csr_matrix_from_row_major(
                &runner_stiffness_row_major,
                tangent_dof,
                tangent_dof,
                "stiffness",
            )?,
            csr_matrix_from_row_major(
                &runner_gyrotropic_row_major,
                tangent_dof,
                tangent_dof,
                "gyrotropic",
            )?,
            csr_matrix_from_row_major(
                &runner_tangent_mass_row_major,
                tangent_dof,
                tangent_dof,
                "mass",
            )?,
        ))
    } else {
        None
    };
    let runner_sparse_operator =
        runner_sparse_storage
            .as_ref()
            .map(|(stiffness, gyrotropic, mass)| {
                native_fem::NativeModalEigenSparseOperatorProblem {
                    stiffness_csr: stiffness.view(),
                    gyrotropic_csr: gyrotropic.view(),
                    mass_csr: mass.view(),
                }
            });
    let runner_native_modal_topology = runner_operator
        .map(|_| {
            MeshTopology::from_ir(&plan.mesh).map_err(|error| RunError {
                message: format!("failed to build native modal Floquet pair topology: {error}"),
            })
        })
        .transpose()?;
    let runner_floquet_periodic_pairs = runner_native_modal_topology
        .as_ref()
        .map(|topology| native_modal_floquet_periodic_pairs(plan, topology))
        .transpose()?
        .unwrap_or_default();
    let runner_magnetic_pencil = runner_operator.map(|_| {
        native_modal_magnetic_pencil_payload(
            plan,
            &runner_stiffness_row_major,
            &runner_gyrotropic_row_major,
            &runner_tangent_mass_row_major,
            &runner_floquet_periodic_pairs,
        )
    });
    let runner_mfem_operator_problem = runner_stiffness_omega
        .as_ref()
        .zip(runner_magnetic_pencil.as_ref())
        .map(|(stiffness_omega, magnetic_pencil)| {
            native_modal_mfem_operator_problem(
                stiffness_omega.nrows() as u64,
                &runner_stiffness_row_major,
                &runner_gyrotropic_row_major,
                &runner_tangent_mass_row_major,
                None,
                magnetic_pencil,
                &runner_floquet_periodic_pairs,
            )
        });
    let shared_domain_mode = shared_domain_problem.is_some();
    let shared_domain_pairs = if shared_domain_mode {
        native_modal_floquet_periodic_pairs(plan, topology)?
    } else {
        Vec::new()
    };
    let solver_policy = native_modal_solver_policy(plan);
    let mtj_modal_needed = shared_domain_mode && mtj_interfaces_require_modal_extension(plan);
    #[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
    let owned_mtj_ext = if mtj_modal_needed {
        let shared_problem = shared_domain_problem.as_ref().ok_or_else(|| RunError {
            message: "MTJ shared-domain modal solve requires shared_domain_problem".to_string(),
        })?;
        let surface_terms_active =
            crate::types::plan_has_mtj_surface_terms(plan.mtj_interfaces.as_ref());
        let (volume_only_h_eff0_xyz, h_eff0_excludes_surface) = if surface_terms_active {
            let Some(h_mtj) = source_relax_handoff
                .and_then(|handoff| handoff.certified_fields.h_mtj_a_per_m.as_ref())
            else {
                return Err(RunError {
                    message: "mtj_surface_double_counting_risk: missing certified h_mtj_a_per_m handoff for MTJ surface linearization"
                        .to_string(),
                });
            };
            if h_mtj.len() != topology.n_nodes
                || shared_problem.linearization_h_eff0_xyz.len() != topology.n_nodes * 3
            {
                return Err(RunError {
                    message: "MTJ modal handoff h_mtj_a_per_m length mismatch with mesh"
                        .to_string(),
                });
            }
            let mut volume_only = Vec::with_capacity(shared_problem.linearization_h_eff0_xyz.len());
            for (node, mtj_vec) in h_mtj.iter().enumerate() {
                let base = node * 3;
                volume_only.push(shared_problem.linearization_h_eff0_xyz[base] - mtj_vec[0]);
                volume_only.push(shared_problem.linearization_h_eff0_xyz[base + 1] - mtj_vec[1]);
                volume_only.push(shared_problem.linearization_h_eff0_xyz[base + 2] - mtj_vec[2]);
            }
            (Some(volume_only), false)
        } else {
            (None, false)
        };
        let use_lumped_mass = plan
            .mtj_interfaces
            .as_ref()
            .is_none_or(|mtj| mtj.use_consistent_mass != Some(true));
        if surface_terms_active && !use_lumped_mass {
            return Err(RunError {
                message: "mtj_consistent_mass_surface_unsupported: FEM MTJ surface Eigenmodes require lumped mass (use_consistent_mass != true)".to_string(),
            });
        }
        let mtj_config = ModalMtjEigenExtensionConfig {
            volume_only_h_eff0_xyz,
            h_eff0_excludes_surface,
            include_gilbert_damping: false,
            require_cudss_general: false,
            use_lumped_mass,
            stt_facets: Vec::new(),
        };
        Some(OwnedModalMtjExtensionV1::from_inputs(
            plan,
            topology,
            &shared_problem.linearization_h_eff0_xyz,
            &mtj_config,
        )?)
    } else {
        None
    };
    let native_request = native_fem::NativeModalEigenRequest {
        mesh_asset_id: &plan.mesh_name,
        equilibrium_source_kind: native_modal_equilibrium_source_kind(&plan.equilibrium),
        gamma_rad_s_t: plan.gyromagnetic_ratio / MU0,
        mu0_t_m_a: MU0,
        alpha: native_modal_effective_alpha(plan),
        include_exchange: plan.enable_exchange,
        include_demag: plan.enable_demag,
        demag_realization: resolved_demag_realization(plan).map(|value| value.provenance_name()),
        damping_policy: native_modal_damping_policy(plan.damping_policy),
        spin_wave_bc_kind: native_modal_spin_wave_bc_kind(&plan.spin_wave_bc),
        k_vector_rad_m: native_modal_k_vector(plan.k_sampling.as_ref()),
        operator_diagnostics_json: Some(operator_diagnostics_json.as_str()),
        requested_mode_count: plan.count as i32,
        target_kind: native_modal_target_kind(&plan.target),
        target_frequency_hz: native_modal_target_frequency_hz(&plan.target),
        frequency_min_hz: native_modal_frequency_min_hz(&plan.target),
        frequency_max_hz: native_modal_frequency_max_hz(&plan.target),
        residual_tolerance: solver_policy.residual_tolerance,
        max_outer_iterations: solver_policy.max_outer_iterations,
        max_linear_iterations: solver_policy.max_linear_iterations,
        output_directory: None,
        // The native production solver currently returns modal payloads to the
        // runner; its optional native diagnostic writer is reserved for the
        // explicit artifact-action contracts below.
        write_partial_artifacts: false,
        completeness_policy: native_modal_window_completeness_policy(
            plan,
            execution_target,
            shared_domain_problem.is_some(),
        ),
        eigensolver_family: 1,
        spectral_transform_kind: 1,
        execution_target,
        cancel_requested: Some(&cancel_callback),
        progress_callback: Some(&progress_callback),
        tiny_validation_problem: None,
        mfem_operator_problem: runner_mfem_operator_problem,
        mfem_sparse_operator_problem: runner_sparse_operator,
        poisson_airbox_block_problem: None,
        shared_domain_problem,
        shared_domain_floquet_periodic_pairs: &shared_domain_pairs,
    };
    let native_result = if mtj_modal_needed {
        #[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
        {
            let owned_ext = owned_mtj_ext.as_ref().ok_or_else(|| RunError {
                message: "MTJ shared-domain modal extension was not built".to_string(),
            })?;
            let ext_ffi = owned_ext.as_ffi();
            native_fem::solve_native_modal_eigen_with_mtj_extension(
                native_request,
                Some((&ext_ffi, owned_ext.digest_str())),
            )
            .map_err(|message| RunError { message })?
        }
        #[cfg(not(any(feature = "fem-gpu", feature = "fem-native")))]
        {
            return Err(RunError {
                message: "MTJ shared-domain modal solve requires the fem-native or fem-gpu feature"
                    .to_string(),
            });
        }
    } else {
        native_fem::solve_native_modal_eigen(native_request).map_err(|message| RunError { message })?
    };
    progress = live_progress_sink.into_inner();

    let native_interrupted =
        native_result.status == native_fem::NativeFrequencyDomainStatus::Interrupted;
    if native_result.status != native_fem::NativeFrequencyDomainStatus::Ok && !native_interrupted {
        return Err(RunError {
            message: format!(
                "native FEM modal_eigen production {} solve failed: {} (diagnostics_json={})",
                if matches!(
                    execution_target,
                    native_fem::NativeModalExecutionTarget::ProductionGpu
                ) {
                    "GPU"
                } else {
                    "CPU"
                },
                native_result.error_message,
                native_result.diagnostics_json
            ),
        });
    }
    if execution_target == native_fem::NativeModalExecutionTarget::ProductionGpu
        && native_gpu_modal_window_has_floquet_dynamic_demag_path(plan)
        && native_interrupted
    {
        let native_diagnostics =
            serde_json::from_str::<serde_json::Value>(&native_result.diagnostics_json).map_err(
                |error| RunError {
                    message: format!(
                        "failed to parse interrupted native Floquet GPU diagnostics JSON: {error}"
                    ),
                },
            )?;
        if native_diagnostics.get("status").and_then(|value| value.as_str())
            != Some("interrupted")
            || native_diagnostics
                .get("complete")
                .and_then(serde_json::Value::as_bool)
                != Some(false)
        {
            return Err(RunError {
                message: "native_gpu_floquet_interruption_status_mismatch".to_string(),
            });
        }


        let terminal_state = NativeModalTerminalState::resolve(
            true,
            NativeModalControlRequest::from_atomic_value(requested_control.load(Ordering::Relaxed)),
        );
        let mut solver_diagnostics = native_solver_diagnostics_json_with_expected_digest(
            plan,
            &native_result.diagnostics_json,
            None,
            None,
            None,
        )?;
        solver_diagnostics["solver_model"] =
            serde_json::json!("floquet_airbox_gpu_augmented_cudss");
        solver_diagnostics["resolved_solver_family"] =
            serde_json::json!("device_resident_block_ritz_shift_invert");
        solver_diagnostics["spectral_transform"] = serde_json::json!("shift_invert");
        solver_diagnostics["algebraic_form"] = serde_json::json!("full_coupled_descriptor");
        solver_diagnostics["matrix_equation"] =
            serde_json::json!("A x = lambda B x; x = [q, phi]");
        if let Some(execution) = planned_execution {
            let resolution = execution.resolution().ok_or_else(|| RunError {
                message: "planned_fem_eigen_resolution_missing_at_native_boundary".to_string(),
            })?;
            let resolved_target = native_result
                .modal_eigen
                .as_ref()
                .map(|result| result.resolved_execution_target);
            native_fem::validate_planned_modal_execution_attestation(
                resolution.resolved_engine,
                execution_target,
                resolved_target,
                native_result.resolved_fallback_state,
                &native_result.resolved_engine_id,
            )
            .map_err(|message| RunError { message })?;
            let attestation = execution.native_attestation(
                resolved_target,
                &native_result.resolved_engine_id,
                native_result.resolved_fallback_state,
                &native_result.resolved_fallback_reason,
            );
            bind_planned_execution_diagnostics(
                &mut solver_diagnostics,
                plan,
                execution,
                &attestation,
            )?;
        }
        apply_native_modal_terminal_diagnostics(&mut solver_diagnostics, terminal_state)?;
        let stop_reason = terminal_state.partial_stop_reason().ok_or_else(|| RunError {
            message: "interrupted native Floquet GPU state is missing a partial stop reason"
                .to_string(),
        })?;
        let auxiliary_artifacts = vec![
            json_artifact("eigen/diagnostics/solver.v1.json", &solver_diagnostics)?,
            json_artifact(
                "eigen/partial.v1.json",
                &serde_json::json!({
                    "schema_version": "fem_floquet_modal_partial.v1",
                    "complete": false,
                    "stop_reason": stop_reason,
                    "sample_index": artifact_sample_index,
                    "preserved_mode_count": 0,
                }),
            )?,
        ];
        let stats = StepStats {
            step: relaxation_steps,
            time: 0.0,
            dt: 0.0,
            e_ex: observables.exchange_energy_joules,
            e_demag: observables.demag_energy_joules,
            e_ext: observables.external_energy_joules,
            e_total: observables.total_energy_joules,
            max_dm_dt: observables.max_rhs_amplitude,
            max_h_eff: observables.max_effective_field_amplitude,
            max_h_demag: observables.max_demag_field_amplitude,
            ..StepStats::default()
        };
        let mut provenance = native_gpu_modal_shared_domain_execution_provenance(plan, None);
        if let Some(execution) = planned_execution {
            execution.bind_execution_provenance(&mut provenance);
        }
        return Ok(ExecutedRun {
            result: native_modal_run_result(terminal_state.run_status(), stats, equilibrium),
            initial_magnetization,
            field_snapshots: Vec::new(),
            field_snapshot_count: 0,
            auxiliary_artifacts,
            provenance,
        });
    }
    if execution_target == native_fem::NativeModalExecutionTarget::ProductionGpu
        && native_gpu_modal_window_has_floquet_dynamic_demag_path(plan)
        && !native_interrupted
    {
        validate_native_floquet_gpu_result_identity(
            plan,
            &native_result.result_json,
            Some(&native_result.diagnostics_json),
            native_result.modal_gpu_attestation.as_ref(),
        )?;
    }
    if let Some(identity) = open_airbox_boundary_identity.as_ref() {
        let gpu_attestation = native_result.modal_gpu_attestation.as_ref();
        if execution_target == native_fem::NativeModalExecutionTarget::ProductionGpu
            && gpu_attestation.is_none()
        {
            return Err(RunError {
                message: "k0_poisson_airbox_gpu_attestation_missing".to_string(),
            });
        }
        super::eigen_native_result::validate_native_open_airbox_k0_result_identity_with_kind(
            &native_result.result_json,
            Some(&native_result.diagnostics_json),
            &identity.boundary_kind,
            &identity.boundary_gauge_digest,
            identity.boundary_marker,
            identity.robin_beta,
            gpu_attestation,
        )?;
    }
    let native_diagnostics_json = match open_airbox_boundary_identity.as_ref() {
        Some(identity) => {
            verified_open_airbox_diagnostics_json(&native_result.diagnostics_json, identity)?
        }
        None => native_result.diagnostics_json.clone(),
    };
    let mut terminal_state = NativeModalTerminalState::resolve(
        native_interrupted,
        NativeModalControlRequest::from_atomic_value(requested_control.load(Ordering::Relaxed)),
    );
    let interrupted = terminal_state.is_interrupted();
    let native_execution_attestation = if let Some(execution) = planned_execution {
        let resolution = execution.resolution().ok_or_else(|| RunError {
            message: "planned_fem_eigen_resolution_missing_at_native_boundary".to_string(),
        })?;
        native_fem::validate_planned_modal_execution_attestation(
            resolution.resolved_engine,
            execution_target,
            native_result
                .modal_eigen
                .as_ref()
                .map(|result| result.resolved_execution_target),
            native_result.resolved_fallback_state,
            &native_result.resolved_engine_id,
        )
        .map_err(|message| RunError { message })?;
        Some(
            execution.native_attestation(
                native_result
                    .modal_eigen
                    .as_ref()
                    .map(|result| result.resolved_execution_target),
                &native_result.resolved_engine_id,
                native_result.resolved_fallback_state,
                &native_result.resolved_fallback_reason,
            ),
        )
    } else {
        None
    };
    let mut solver_diagnostics = native_solver_diagnostics_json_with_expected_digest(
        plan,
        &native_diagnostics_json,
        Some(&native_result.result_json),
        native_result.modal_gpu_attestation.as_ref(),
        runner_magnetic_pencil
            .as_ref()
            .map(|pencil| pencil.dependency_digest.as_str()),
    )?;
    if let (Some(execution), Some(attestation)) =
        (planned_execution, native_execution_attestation.as_ref())
    {
        bind_planned_execution_diagnostics(&mut solver_diagnostics, plan, execution, attestation)?;
    }
    if let (Some(identity), Some(diagnostics)) = (
        shared_domain_identity.as_ref(),
        solver_diagnostics.as_object_mut(),
    ) {
        if let Some(identity_object) = identity.as_object() {
            for (key, value) in identity_object {
                diagnostics.insert(key.clone(), value.clone());
            }
        }
    }
    if let (Some(provenance), Some(diagnostics)) = (
        nonshared_floquet_provenance.as_ref(),
        solver_diagnostics.as_object_mut(),
    ) {
        if let Some(fields) = provenance.artifact_diagnostics().as_object() {
            for (key, value) in fields {
                diagnostics.insert(key.clone(), value.clone());
            }
        }
    }
    apply_native_modal_terminal_diagnostics(&mut solver_diagnostics, terminal_state)?;
    let shared_domain_full_reduction =
        shared_domain_mode.then(|| full_physical_magnetic_reduction_map(topology));
    let shared_domain_phases = if shared_domain_mode {
        Some(canonical_shared_domain_phases(topology, plan)?)
    } else {
        None
    };
    let shared_mode_context_data = if shared_domain_mode {
        let (scalar_classes, scalar_count, magnetic_classes, magnetic_count) =
            modal_shared_domain_equivalence_classes(topology)?;
        let scalar_count = usize::try_from(scalar_count).map_err(|_| RunError {
            message: "shared-domain scalar class count exceeds host dimensions".to_string(),
        })?;
        let magnetic_count = usize::try_from(magnetic_count).map_err(|_| RunError {
            message: "shared-domain magnetic class count exceeds host dimensions".to_string(),
        })?;
        let phases = shared_domain_phases.as_deref().ok_or_else(|| RunError {
            message: "shared-domain phase map was not constructed".to_string(),
        })?;
        validate_shared_domain_phase_anchors(&scalar_classes, scalar_count, phases)?;
        let metric = SharedDomainSparseMass::from_topology(
            topology,
            &magnetic_classes,
            magnetic_count,
            phases,
        )?;
        Some((
            metric,
            magnetic_classes,
            magnetic_count,
            scalar_classes,
            scalar_count,
        ))
    } else {
        None
    };
    let shared_mode_context = shared_mode_context_data.as_ref().map(
        |(metric, magnetic_classes, magnetic_class_count, _, _)| SharedDomainModeContext {
            reduced_tangent_mass: metric,
            active_nodes: &metric.active_nodes,
            magnetic_classes,
            magnetic_class_count: *magnetic_class_count,
            node_phases: shared_domain_phases.as_deref(),
        },
    );
    let result_value = serde_json::from_str::<serde_json::Value>(&native_result.result_json)
        .map_err(|error| RunError {
            message: format!("failed to parse native modal result JSON: {error}"),
        })?;
    let has_modes_payload = result_value
        .get("modes")
        .and_then(serde_json::Value::as_array)
        .is_some();
    let modes = if has_modes_payload {
        let runner_operator = runner_stiffness_omega.as_ref().and_then(|stiffness_omega| {
            runner_operator.map(|(_, mass)| {
                (
                    stiffness_omega,
                    runner_gyrotropic_row_major.as_slice(),
                    mass,
                )
            })
        });
        if execution_target == native_fem::NativeModalExecutionTarget::ProductionCpu
            || native_gpu_modal_window_has_floquet_dynamic_demag_path(plan)
            || (execution_target == native_fem::NativeModalExecutionTarget::ProductionGpu
                && shared_domain_k0_modal_requested(plan))
        {
            native_modal_modes_from_typed_result(
                plan,
                &native_result.result_json,
                native_result.modal_eigen.as_ref(),
                runner_operator,
                shared_mode_context.as_ref(),
            )?
        } else {
            native_modal_modes_from_result_json(
                plan,
                &native_result.result_json,
                runner_operator,
                shared_mode_context.as_ref(),
            )?
        }
    } else if interrupted {
        Vec::new()
    } else {
        return Err(RunError {
            message: "native modal result JSON is missing complete modes[] payload".to_string(),
        });
    };
    record_bdmm_selection(plan, &mut solver_diagnostics, &result_value, modes.len());
    if modes.is_empty() && !interrupted {
        return Err(RunError {
            message: format!(
                "native FEM modal_eigen production {solver_kind} solve returned no modes"
            ),
        });
    }

    let write_action = if !interrupted {
        emit_fem_eigen_progress(
            &mut progress,
            FemEigenProgress {
                phase: "writing_artifacts",
                phase_index: 4,
                phase_count: 5,
                percent: 85.0,
                solver_kind,
                active_nodes,
                effective_dof,
                requested_modes: plan.count as usize,
                candidate_modes: modes.len(),
                computed_modes: modes.len(),
                iteration: None,
                max_iterations: None,
                residual: modes
                    .iter()
                    .map(|mode| mode.residual_relative_l2)
                    .reduce(f64::max),
                warning: None,
                ..Default::default()
            },
        )
    } else {
        StepAction::Continue
    };

    let artifact_reduction = shared_domain_full_reduction.as_ref().unwrap_or(reduction);
    let artifact_node_mass_weights = shared_mode_context_data
        .as_ref()
        .map(|(metric, _, _, _, _)| metric.node_diagonal_weights.clone())
        .or_else(|| {
            runner_operator
                .and_then(|(_, mass)| node_mass_weights_from_tangent_mass(mass, active_nodes))
        });
    let (mut auxiliary_artifacts, written_bundle) = build_native_modal_artifacts_after_progress(
        write_action,
        &mut terminal_state,
        &mut solver_diagnostics,
        |solver_diagnostics| {
            native_modal_artifacts_with_typed_bundle(
                plan,
                outputs,
                &equilibrium,
                artifact_reduction,
                bases,
                &modes,
                artifact_node_mass_weights.as_deref(),
                solver_diagnostics.clone(),
                relaxation_steps,
                shared_domain_linearization_state.as_ref(),
                source_relax_handoff,
                relax_to_eigen_handoff.as_ref(),
                nonshared_floquet_provenance.as_ref(),
                artifact_sample_index,
                state_artifact_sample_index,
                defer_mode_output_selection_binding,
            )
        },
    )?;
    let interrupted = terminal_state.is_interrupted();
    if shared_domain_mode
        && !interrupted
        && plan.enable_demag
        && plan.operator.include_demag
        && modes
            .iter()
            .any(|mode| !mode.phi_vector.is_empty() || !mode.floquet_potential_real_split.is_empty())
    {
        let (_, _, _, scalar_classes, scalar_class_count) =
            shared_mode_context_data.as_ref().ok_or_else(|| RunError {
                message: "shared-domain scalar class map was not constructed".to_string(),
            })?;
        let phases = shared_domain_phases.as_deref().ok_or_else(|| RunError {
            message: "shared-domain phase map was not constructed".to_string(),
        })?;
        let potential_payloads = modes
            .iter()
            .map(|mode| {
                (
                    mode.phi_vector.as_slice(),
                    mode.floquet_potential_real_split.as_slice(),
                )
            })
            .collect::<Vec<_>>();
        auxiliary_artifacts.extend(physical_potential_artifacts_for_path_selector(
            Some(&plan.mesh),
            topology,
            &potential_payloads,
            *scalar_class_count,
            scalar_classes,
            phases,
            outputs,
            potential_publication,
            artifact_sample_index,
            Some(&written_bundle),
            || {
                let mut potential_provenance =
                    shared_domain_identity.clone().ok_or_else(|| RunError {
                        message: "shared-domain physical potential export is missing solver identity"
                            .to_string(),
                    })?;
                if let Some(object) = potential_provenance.as_object_mut() {
                    for key in [
                        "potential_order",
                        "magnetization_order",
                        "phi_dof_count",
                    ] {
                        if let Some(value) = solver_diagnostics.get(key) {
                            object.insert(key.to_string(), value.clone());
                        }
                    }
                    object.insert(
                        "source_mesh_topology_sha256".to_string(),
                        serde_json::json!(plan.mesh.mixed_topology_fingerprint_v3().map_err(
                            |error| RunError {
                                message: format!("modal source mesh identity is invalid: {error}"),
                            }
                        )?),
                    );
                }
                Ok(potential_provenance)
            },
        )?);
    }
    if interrupted {
        append_native_modal_partial_artifact(
            &mut auxiliary_artifacts,
            terminal_state,
            modes.len(),
        )?;
    }

    let stats = StepStats {
        step: relaxation_steps,
        time: 0.0,
        dt: 0.0,
        e_ex: observables.exchange_energy_joules,
        e_demag: observables.demag_energy_joules,
        e_ext: observables.external_energy_joules,
        e_total: observables.total_energy_joules,
        max_dm_dt: observables.max_rhs_amplitude,
        max_h_eff: observables.max_effective_field_amplitude,
        max_h_demag: observables.max_demag_field_amplitude,
        ..StepStats::default()
    };

    if !interrupted {
        let _ = emit_fem_eigen_progress(
            &mut progress,
            FemEigenProgress {
                phase: "completed",
                phase_index: 5,
                phase_count: 5,
                percent: 100.0,
                solver_kind,
                active_nodes,
                effective_dof,
                requested_modes: plan.count as usize,
                candidate_modes: modes.len(),
                computed_modes: modes.len(),
                iteration: None,
                max_iterations: None,
                residual: None,
                warning: None,
                ..Default::default()
            },
        );
    }

    let status = terminal_state.run_status();

    let mut provenance = match execution_target {
        native_fem::NativeModalExecutionTarget::ProductionGpu => {
            native_gpu_modal_shared_domain_execution_provenance(
                plan,
                native_result.modal_gpu_attestation.as_ref(),
            )
        }
        _ => native_modal_execution_provenance(plan),
    };
    if let Some(execution) = planned_execution {
        execution.bind_execution_provenance(&mut provenance);
        provenance.fem_eigen_native_execution_attestation = native_execution_attestation;
    }

    let mut run = ExecutedRun {
        result: native_modal_run_result(status, stats, equilibrium),
        initial_magnetization,
        field_snapshots: Vec::new(),
        field_snapshot_count: 0,
        auxiliary_artifacts,
        provenance,
    };
    // Bias-field sweeps execute one accepted Relax stage per sample.  The
    // native modal builder reports zero additional relaxation steps, so bind
    // the published summaries to that explicit stage-continuation handoff;
    // otherwise the physical periodic-airbox validator would interpret the
    // zero step count as an unproven equilibrium source.
    if let Some(handoff) = source_relax_handoff {
        bind_stage_continuation_artifacts(&mut run, plan, handoff)?;
    }
    Ok(run)
}

pub(super) fn bind_planned_execution_diagnostics(
    diagnostics: &mut serde_json::Value,
    plan: &FemEigenPlanIR,
    execution: PlannedFemEigenExecution<'_>,
    native_attestation: &crate::types::FemEigenNativeExecutionAttestation,
) -> Result<(), RunError> {
    let resolution = execution.resolution().ok_or_else(|| RunError {
        message: "planned_fem_eigen_resolution_missing_at_diagnostics_boundary".to_string(),
    })?;
    let object = diagnostics.as_object_mut().ok_or_else(|| RunError {
        message: "native modal diagnostics JSON must be an object".to_string(),
    })?;
    let requested = object
        .entry("requested_execution".to_string())
        .or_insert_with(|| serde_json::json!({}));
    let requested = requested.as_object_mut().ok_or_else(|| RunError {
        message: "native requested_execution diagnostics must be an object".to_string(),
    })?;
    requested.insert("backend".to_string(), serde_json::json!("fem"));
    requested.insert(
        "device".to_string(),
        serde_json::to_value(resolution.requested_device).map_err(|error| RunError {
            message: format!("failed to serialize requested FEM eigen device: {error}"),
        })?,
    );
    requested.insert(
        "precision".to_string(),
        serde_json::to_value(resolution.requested_precision).map_err(|error| RunError {
            message: format!("failed to serialize requested FEM eigen precision: {error}"),
        })?,
    );
    requested.insert(
        "engine".to_string(),
        serde_json::to_value(resolution.requested_engine).map_err(|error| RunError {
            message: format!("failed to serialize requested FEM eigen engine: {error}"),
        })?,
    );
    requested.insert(
        "include_demag".to_string(),
        serde_json::json!(plan.operator.include_demag),
    );
    requested.insert(
        "magnetostatic_bc".to_string(),
        serde_json::json!(planned_magnetostatic_bc(plan)),
    );

    let resolved = object
        .entry("resolved_execution".to_string())
        .or_insert_with(|| serde_json::json!({}));
    let resolved = resolved.as_object_mut().ok_or_else(|| RunError {
        message: "native resolved_execution diagnostics must be an object".to_string(),
    })?;
    resolved.insert("backend".to_string(), serde_json::json!("fem"));
    resolved.insert(
        "device".to_string(),
        serde_json::to_value(resolution.resolved_device).map_err(|error| RunError {
            message: format!("failed to serialize resolved FEM eigen device: {error}"),
        })?,
    );
    resolved.insert(
        "precision".to_string(),
        serde_json::to_value(resolution.resolved_precision).map_err(|error| RunError {
            message: format!("failed to serialize resolved FEM eigen precision: {error}"),
        })?,
    );
    resolved.insert(
        "engine".to_string(),
        serde_json::to_value(resolution.resolved_engine).map_err(|error| RunError {
            message: format!("failed to serialize resolved FEM eigen engine: {error}"),
        })?,
    );
    resolved.insert(
        "fallback_used".to_string(),
        serde_json::json!(resolution.fallback_used),
    );
    resolved.insert(
        "fallback_reason".to_string(),
        serde_json::to_value(&resolution.fallback_reason).map_err(|error| RunError {
            message: format!("failed to serialize FEM eigen fallback reason: {error}"),
        })?,
    );
    resolved.insert(
        "fallback_from_engine".to_string(),
        serde_json::to_value(resolution.requested_engine).map_err(|error| RunError {
            message: format!("failed to serialize FEM eigen fallback source: {error}"),
        })?,
    );
    resolved.insert(
        "fallback_to_engine".to_string(),
        serde_json::to_value(resolution.resolved_engine).map_err(|error| RunError {
            message: format!("failed to serialize FEM eigen fallback target: {error}"),
        })?,
    );
    resolved.insert(
        "selection_reason".to_string(),
        serde_json::json!(resolution.selection_reason),
    );
    object.insert(
        "fem_eigen_execution_resolution".to_string(),
        serde_json::to_value(resolution).map_err(|error| RunError {
            message: format!("failed to serialize FEM eigen execution resolution: {error}"),
        })?,
    );
    object.insert(
        "native_execution_attestation".to_string(),
        serde_json::to_value(native_attestation).map_err(|error| RunError {
            message: format!("failed to serialize native execution attestation: {error}"),
        })?,
    );
    Ok(())
}

/// Resolve the magnetostatic boundary label from the actual FEM eigen plan.
///
/// The planned execution envelope is shared by the Gamma/K0 and nonzero-k
/// lanes.  It must therefore never use the historical K0 label as a default:
/// a Floquet dynamic-demag request carries `floquet_airbox` even when its
/// pair/target capability gate will reject execution.  The requested envelope
/// records physical intent; the native adapter contract below decides whether
/// that intent is executable.  Plans without a requested periodic-airbox
/// demag model remain explicitly open.
pub(super) fn planned_magnetostatic_bc(plan: &FemEigenPlanIR) -> &'static str {
    let requested_floquet_dynamic_demag = plan.enable_demag
        && plan.operator.include_demag
        && plan.spin_wave_bc.kind() == fullmag_ir::SpinWaveBoundaryKindIR::Floquet;
    if requested_floquet_dynamic_demag
        || native_cpu_modal_window_has_floquet_dynamic_demag_path(plan)
    {
        "floquet_airbox"
    } else if open_airbox_k0_modal_requested(plan) {
        "open_airbox_k0"
    } else if shared_domain_k0_modal_requested(plan) {
        "periodic_airbox_k0"
    } else {
        "open"
    }
}

pub(super) fn execute_native_cpu_modal_window_from_bloch_floquet_complex(
    plan: &FemEigenPlanIR,
    outputs: &[OutputIR],
    initial_magnetization: Vec<Vector3>,
    equilibrium: Vec<Vector3>,
    observables: EffectiveFieldObservables,
    relaxation_steps: u64,
    reduction: &ReductionMap,
    bases: &[(Vector3, Vector3)],
    stiffness: &[Vec<Complex64>],
    mass: &[Vec<Complex64>],
    progress: Option<&mut FemEigenProgressCallback<'_>>,
    active_nodes: usize,
    effective_dof: usize,
    artifact_sample_index: usize,
    state_artifact_sample_index: Option<usize>,
    planned_execution: Option<PlannedFemEigenExecution<'_>>,
    shared_domain_problem: Option<native_fem::NativeModalEigenSharedDomainProblem<'_>>,
) -> Result<ExecutedRun, RunError> {
    execute_native_cpu_modal_window_from_bloch_floquet_complex_with_provenance(
        plan,
        outputs,
        initial_magnetization,
        equilibrium,
        observables,
        relaxation_steps,
        reduction,
        bases,
        stiffness,
        mass,
        progress,
        active_nodes,
        effective_dof,
        artifact_sample_index,
        state_artifact_sample_index,
        planned_execution,
        shared_domain_problem,
        None,
        false,
    )
}

fn magnetic_gyrotropic_form(plan: &FemEigenPlanIR, legacy: &'static str) -> &'static str {
    if matches!(plan.operator.kind, fullmag_ir::EigenOperatorIR::Bdmm(_)) {
        "pencil_B=consistent_P1_m0_dot_tangent_cross"
    } else {
        legacy
    }
}

fn complex_bloch_floquet_operator_diagnostics(plan: &FemEigenPlanIR) -> serde_json::Value {
    serde_json::json!({
        "schema_version": "frequency_domain_operator_diagnostics.v1",
        "payload_kind": "bloch_floquet_tangent_operator",
        "stiffness_field_units": "A_per_m_mass_weighted",
        "stiffness_omega_units": "rad_s_inv",
        "native_stiffness_input_units": "rad_s_inv",
        "stiffness_units": "rad_s_inv",
        "gyrotropic_form": magnetic_gyrotropic_form(plan, "pencil_B=-G=[[0,-M],[M,0]]"),
        "operator_embedding": "complex_bloch_floquet_to_real_gyrotropic_pencil",
    })
}

/// Prepare the provenance object needed by the complex Bloch/Floquet entry
/// point.  The execution owner calls this before invoking the `_with_provenance`
/// variant; keeping conversion here avoids a second, potentially different,
/// matrix-to-pencil implementation in the execution layer.
pub(super) fn build_nonshared_floquet_provenance_from_complex(
    plan: &FemEigenPlanIR,
    topology: &MeshTopology,
    source_artifact: Option<&LoadedEquilibriumArtifact>,
    source_relax_handoff: Option<&AcceptedFemRelaxStageHandoff>,
    equilibrium: &[Vector3],
    observables: &EffectiveFieldObservables,
    stiffness: &[Vec<Complex64>],
    mass: &[Vec<Complex64>],
    active_nodes: usize,
    sample_index: usize,
) -> Result<NonSharedFloquetProvenance, RunError> {
    if !matches!(
        plan.spin_wave_bc.kind(),
        fullmag_ir::SpinWaveBoundaryKindIR::Floquet
    ) {
        return Err(RunError {
            message: "nonshared_floquet_provenance_requires_floquet_boundary".to_string(),
        });
    }
    let payload = if matches!(plan.operator.kind, fullmag_ir::EigenOperatorIR::Bdmm(_)) {
        let reduction = super::eigen_reduction::build_reduction_map(
            topology, &plan.spin_wave_bc, plan.k_sampling.as_ref(),
        )?;
        let bases = super::eigen_projection::tangent_bases(equilibrium);
        let gyro = assemble_bdmm_gyrotropic(topology, &reduction, equilibrium, &bases)?;
        native_bdmm_bloch_floquet_dense_payload(stiffness, mass, &gyro)?
    } else {
        native_bloch_floquet_dense_payload_from_complex_pair(stiffness, mass)?
    };
    // `build_nonshared_floquet_provenance` records the field-unit stiffness
    // and applies gamma exactly once when it creates `stiffness_omega`.  The
    // native execution path performs that same conversion only when it builds
    // the MFEM payload below; passing an already scaled matrix here would make
    // the provenance matrix pencil carry gamma^2.
    let stiffness = payload.stiffness;
    let diagnostics = complex_bloch_floquet_operator_diagnostics(plan);
    build_nonshared_floquet_provenance(
        plan,
        topology,
        source_artifact,
        source_relax_handoff,
        equilibrium,
        observables,
        &stiffness,
        &payload.tangent_mass,
        &payload.gyrotropic_row_major,
        active_nodes,
        sample_index,
        &diagnostics,
    )
}

/// Variant used by the execution owner once it has built the non-shared
/// source handoff. Selection binding is deferred only when an enclosing path
/// execution will resolve and publish the final per-field selections.
pub(super) fn execute_native_cpu_modal_window_from_bloch_floquet_complex_with_provenance(
    plan: &FemEigenPlanIR,
    outputs: &[OutputIR],
    initial_magnetization: Vec<Vector3>,
    equilibrium: Vec<Vector3>,
    observables: EffectiveFieldObservables,
    relaxation_steps: u64,
    reduction: &ReductionMap,
    bases: &[(Vector3, Vector3)],
    stiffness: &[Vec<Complex64>],
    mass: &[Vec<Complex64>],
    mut progress: Option<&mut FemEigenProgressCallback<'_>>,
    active_nodes: usize,
    effective_dof: usize,
    artifact_sample_index: usize,
    state_artifact_sample_index: Option<usize>,
    planned_execution: Option<PlannedFemEigenExecution<'_>>,
    shared_domain_problem: Option<native_fem::NativeModalEigenSharedDomainProblem<'_>>,
    mut nonshared_floquet_provenance: Option<NonSharedFloquetProvenance>,
    defer_mode_output_selection_binding: bool,
) -> Result<ExecutedRun, RunError> {
    let action = emit_fem_eigen_progress(
        &mut progress,
        FemEigenProgress {
            phase: "solving_native_shift_invert",
            phase_index: 3,
            phase_count: 5,
            percent: 35.0,
            solver_kind: NATIVE_CPU_MODAL_WINDOW_SOLVER_KIND,
            active_nodes,
            effective_dof,
            requested_modes: plan.count as usize,
            candidate_modes: plan.count as usize,
            computed_modes: 0,
            iteration: Some(0),
            // The native adapter reports its resolved EPS budget through the
            // callback. Do not publish a guessed outer-iteration cap before
            // that callback has supplied the configured value.
            max_iterations: None,
            residual: None,
            warning: None,
            ..Default::default()
        },
    );
    if action != StepAction::Continue {
        return interrupted_fem_eigen_run(
            action,
            "solving_native_shift_invert",
            initial_magnetization.clone(),
            equilibrium.clone(),
            Vec::new(),
            native_modal_execution_provenance(plan),
        );
    }

    let is_bdmm = matches!(plan.operator.kind, fullmag_ir::EigenOperatorIR::Bdmm(_));
    let native_modal_topology = MeshTopology::from_ir(&plan.mesh).map_err(|error| RunError {
        message: format!("failed to build native modal Bloch/Floquet pair topology: {error}"),
    })?;
    let payload = if is_bdmm {
        let gyro = assemble_bdmm_gyrotropic(&native_modal_topology, reduction, &equilibrium, bases)?;
        native_bdmm_bloch_floquet_dense_payload(stiffness, mass, &gyro)?
    } else {
        native_bloch_floquet_dense_payload_from_complex_pair(stiffness, mass)?
    };
    let payload = NativeBlochFloquetDensePayload {
        physical_complex_dof: payload.physical_complex_dof,
        stiffness: payload.stiffness * plan.gyromagnetic_ratio,
        gyrotropic_row_major: payload.gyrotropic_row_major,
        tangent_mass: payload.tangent_mass,
        physical_mass: payload.physical_mass,
    };
    let stiffness_row_major = dmatrix_to_row_major(&payload.stiffness);
    let tangent_mass_row_major = dmatrix_to_row_major(&payload.tangent_mass);
    let native_floquet_periodic_pairs =
        native_modal_floquet_periodic_pairs(plan, &native_modal_topology)?;
    let magnetic_pencil = native_modal_magnetic_pencil_payload(
        plan,
        &stiffness_row_major,
        &payload.gyrotropic_row_major,
        &tangent_mass_row_major,
        &native_floquet_periodic_pairs,
    );
    let mut operator_diagnostics_value = complex_bloch_floquet_operator_diagnostics(plan);
    if let Some(provenance) = nonshared_floquet_provenance.as_ref() {
        if let Some(fields) = provenance.native_input_diagnostics().as_object() {
            if let Some(object) = operator_diagnostics_value.as_object_mut() {
                for (key, value) in fields {
                    object.insert(key.clone(), value.clone());
                }
            }
        }
    }
    let operator_diagnostics_json = if let Some(provenance) = nonshared_floquet_provenance.as_mut()
    {
        provenance.finalize_native_input_diagnostics(
            &mut operator_diagnostics_value,
            artifact_sample_index,
        )?
    } else {
        operator_diagnostics_value.to_string()
    };
    let requested_control = AtomicU8::new(NativeModalControlRequest::None as u8);
    // Keep the phase-reduced Floquet path interruptible for the same two
    // control sources as the shared-domain native path: runtime callbacks and
    // the opt-in managed cancellation deadline used by qualification tests.
    let cancellation_deadline = std::env::var("FULLMAG_FEM_EIGEN_CANCEL_AFTER_MS")
        .ok()
        .and_then(|raw| raw.parse::<u64>().ok())
        .map(|milliseconds| Instant::now() + Duration::from_millis(milliseconds));
    let live_progress_sink = RefCell::new(progress.take());
    let cancel_callback = || {
        requested_control.load(Ordering::Relaxed) != NativeModalControlRequest::None as u8
            || cancellation_deadline.is_some_and(|deadline| Instant::now() >= deadline)
    };
    let progress_callback = |progress_json: &str| {
        let Some(event) = native_modal_progress_event(
            progress_json,
            NATIVE_CPU_MODAL_WINDOW_SOLVER_KIND,
            active_nodes,
            effective_dof,
            plan.count as usize,
        ) else {
            return;
        };
        if let Some(callback) = live_progress_sink.borrow_mut().as_deref_mut() {
            record_native_modal_control_request(&requested_control, callback(event));
        }
    };
    let solver_policy = native_modal_solver_policy(plan);
    let native_result = native_fem::solve_native_modal_eigen(native_fem::NativeModalEigenRequest {
        mesh_asset_id: &plan.mesh_name,
        equilibrium_source_kind: native_modal_equilibrium_source_kind(&plan.equilibrium),
        gamma_rad_s_t: plan.gyromagnetic_ratio / MU0,
        mu0_t_m_a: MU0,
        alpha: native_modal_effective_alpha(plan),
        include_exchange: plan.enable_exchange,
        include_demag: plan.enable_demag,
        demag_realization: resolved_demag_realization(plan).map(|value| value.provenance_name()),
        damping_policy: native_modal_damping_policy(plan.damping_policy),
        spin_wave_bc_kind: native_modal_spin_wave_bc_kind(&plan.spin_wave_bc),
        k_vector_rad_m: native_modal_k_vector(plan.k_sampling.as_ref()),
        operator_diagnostics_json: Some(operator_diagnostics_json.as_str()),
        // Reserve room for conjugate sectors, the rotated real pencil and
        // two overlapping shifts. Their bases in a degenerate eigenspace
        // need not be pairwise collinear. Apply the physical cap after
        // projection and rank selection in the magnetic mass metric.
        requested_mode_count: if is_bdmm {
            (plan.count as usize).saturating_mul(8)
                .min(payload.physical_complex_dof).min(i32::MAX as usize) as i32
        } else { plan.count as i32 },
        target_kind: native_modal_target_kind(&plan.target),
        target_frequency_hz: native_modal_target_frequency_hz(&plan.target),
        frequency_min_hz: native_modal_frequency_min_hz(&plan.target),
        frequency_max_hz: native_modal_frequency_max_hz(&plan.target),
        residual_tolerance: solver_policy.residual_tolerance,
        max_outer_iterations: solver_policy.max_outer_iterations,
        max_linear_iterations: solver_policy.max_linear_iterations,
        output_directory: None,
        write_partial_artifacts: false,
        completeness_policy: native_modal_window_completeness_policy(
            plan,
            native_fem::NativeModalExecutionTarget::ProductionCpu,
            false,
        ),
        eigensolver_family: 1,
        spectral_transform_kind: 1,
        execution_target: native_fem::NativeModalExecutionTarget::ProductionCpu,
        cancel_requested: Some(&cancel_callback),
        progress_callback: Some(&progress_callback),
        tiny_validation_problem: None,
        mfem_operator_problem: Some(native_modal_mfem_operator_problem(
            payload.stiffness.nrows() as u64,
            &stiffness_row_major,
            &payload.gyrotropic_row_major,
            &tangent_mass_row_major,
            None,
            &magnetic_pencil,
            &native_floquet_periodic_pairs,
        )),
        mfem_sparse_operator_problem: None,
        poisson_airbox_block_problem: None,
        shared_domain_problem,
        shared_domain_floquet_periodic_pairs: &[],
    })
    .map_err(|message| RunError { message })?;
    progress = live_progress_sink.into_inner();

    let native_interrupted =
        native_result.status == native_fem::NativeFrequencyDomainStatus::Interrupted;
    if native_result.status != native_fem::NativeFrequencyDomainStatus::Ok && !native_interrupted {
        return Err(RunError {
            message: format!(
                "native FEM modal_eigen Bloch/Floquet production CPU solve failed: {} (diagnostics_json={})",
                native_result.error_message, native_result.diagnostics_json
            ),
        });
    }
    let mut terminal_state = NativeModalTerminalState::resolve(
        native_interrupted,
        NativeModalControlRequest::from_atomic_value(requested_control.load(Ordering::Relaxed)),
    );
    let interrupted = terminal_state.is_interrupted();
    let native_execution_attestation = if let Some(execution) = planned_execution {
        let resolution = execution.resolution().ok_or_else(|| RunError {
            message: "planned_fem_eigen_resolution_missing_at_native_boundary".to_string(),
        })?;
        native_fem::validate_planned_modal_execution_attestation(
            resolution.resolved_engine,
            native_fem::NativeModalExecutionTarget::ProductionCpu,
            native_result
                .modal_eigen
                .as_ref()
                .map(|result| result.resolved_execution_target),
            native_result.resolved_fallback_state,
            &native_result.resolved_engine_id,
        )
        .map_err(|message| RunError { message })?;
        Some(
            execution.native_attestation(
                native_result
                    .modal_eigen
                    .as_ref()
                    .map(|result| result.resolved_execution_target),
                &native_result.resolved_engine_id,
                native_result.resolved_fallback_state,
                &native_result.resolved_fallback_reason,
            ),
        )
    } else {
        None
    };
    let mut solver_diagnostics = native_solver_diagnostics_json_with_expected_digest(
        plan,
        &native_result.diagnostics_json,
        Some(&native_result.result_json),
        None,
        Some(magnetic_pencil.dependency_digest.as_str()),
    )?;
    if let (Some(execution), Some(attestation)) =
        (planned_execution, native_execution_attestation.as_ref())
    {
        bind_planned_execution_diagnostics(&mut solver_diagnostics, plan, execution, attestation)?;
    }
    if let Some(provenance) = nonshared_floquet_provenance.as_ref() {
        if let Some(object) = solver_diagnostics.as_object_mut() {
            if let Some(fields) = provenance.artifact_diagnostics().as_object() {
                for (key, value) in fields {
                    object.insert(key.clone(), value.clone());
                }
            }
        }
    }
    apply_native_modal_terminal_diagnostics(&mut solver_diagnostics, terminal_state)?;
    let result_value = serde_json::from_str::<serde_json::Value>(&native_result.result_json)
        .map_err(|error| RunError {
            message: format!("failed to parse native modal result JSON: {error}"),
        })?;
    let has_modes_payload = result_value
        .get("modes")
        .and_then(serde_json::Value::as_array)
        .is_some();
    let modes = if has_modes_payload {
        native_bloch_floquet_modes_from_typed_result(
            plan,
            &native_result.result_json,
            native_result.modal_eigen.as_ref(),
            &payload,
        )?
    } else if interrupted {
        Vec::new()
    } else {
        return Err(RunError {
            message: "native Bloch/Floquet modal result JSON is missing complete modes[] payload"
                .to_string(),
        });
    };
    record_bdmm_selection(plan, &mut solver_diagnostics, &result_value, modes.len());
    if modes.is_empty() && !interrupted {
        return Err(RunError {
            message: "native FEM modal_eigen Bloch/Floquet production CPU solve returned no modes"
                .to_string(),
        });
    }

    let write_action = if !interrupted {
        emit_fem_eigen_progress(
            &mut progress,
            FemEigenProgress {
                phase: "writing_artifacts",
                phase_index: 4,
                phase_count: 5,
                percent: 85.0,
                solver_kind: NATIVE_CPU_MODAL_WINDOW_SOLVER_KIND,
                active_nodes,
                effective_dof,
                requested_modes: plan.count as usize,
                candidate_modes: modes.len(),
                computed_modes: modes.len(),
                iteration: None,
                max_iterations: None,
                residual: modes
                    .iter()
                    .map(|mode| mode.residual_relative_l2)
                    .reduce(f64::max),
                warning: None,
                ..Default::default()
            },
        )
    } else {
        StepAction::Continue
    };

    let mut auxiliary_artifacts = build_native_modal_artifacts_after_progress(
        write_action,
        &mut terminal_state,
        &mut solver_diagnostics,
        |solver_diagnostics| {
            native_modal_artifacts_with_typed_bundle(
                plan,
                outputs,
                &equilibrium,
                reduction,
                bases,
                &modes,
                None,
                solver_diagnostics.clone(),
                relaxation_steps,
                None,
                None,
                None,
                nonshared_floquet_provenance.as_ref(),
                artifact_sample_index,
                state_artifact_sample_index,
                defer_mode_output_selection_binding,
            )
            .map(|(artifacts, _)| artifacts)
        },
    )?;
    let interrupted = terminal_state.is_interrupted();
    append_native_modal_terminal_artifacts(
        &mut auxiliary_artifacts,
        terminal_state,
        artifact_sample_index,
        modes.len(),
    )?;

    let stats = StepStats {
        step: relaxation_steps,
        time: 0.0,
        dt: 0.0,
        e_ex: observables.exchange_energy_joules,
        e_demag: observables.demag_energy_joules,
        e_ext: observables.external_energy_joules,
        e_total: observables.total_energy_joules,
        max_dm_dt: observables.max_rhs_amplitude,
        max_h_eff: observables.max_effective_field_amplitude,
        max_h_demag: observables.max_demag_field_amplitude,
        ..StepStats::default()
    };

    if !interrupted {
        let _ = emit_fem_eigen_progress(
            &mut progress,
            FemEigenProgress {
                phase: "completed",
                phase_index: 5,
                phase_count: 5,
                percent: 100.0,
                solver_kind: NATIVE_CPU_MODAL_WINDOW_SOLVER_KIND,
                active_nodes,
                effective_dof,
                requested_modes: plan.count as usize,
                candidate_modes: modes.len(),
                computed_modes: modes.len(),
                iteration: None,
                max_iterations: None,
                residual: None,
                warning: None,
                ..Default::default()
            },
        );
    }

    let status = terminal_state.run_status();

    Ok(ExecutedRun {
        result: native_modal_run_result(status, stats, equilibrium),
        initial_magnetization,
        field_snapshots: Vec::new(),
        field_snapshot_count: 0,
        auxiliary_artifacts,
        provenance: {
            let mut provenance = native_modal_execution_provenance(plan);
            if let Some(execution) = planned_execution {
                execution.bind_execution_provenance(&mut provenance);
                provenance.fem_eigen_native_execution_attestation = native_execution_attestation;
            }
            provenance
        },
    })
}

fn dmatrix_to_row_major(matrix: &DMatrix<f64>) -> Vec<f64> {
    let mut values = Vec::with_capacity(matrix.nrows() * matrix.ncols());
    for row in 0..matrix.nrows() {
        for col in 0..matrix.ncols() {
            values.push(matrix[(row, col)]);
        }
    }
    values
}

struct OwnedCsrMatrix {
    row_count: usize,
    column_count: usize,
    row_offsets: Vec<u32>,
    column_indices: Vec<u32>,
    values: Vec<f64>,
}

impl OwnedCsrMatrix {
    fn view(&self) -> native_fem::NativeModalEigenCsrMatrixView<'_> {
        native_fem::NativeModalEigenCsrMatrixView {
            row_count: self.row_count as u64,
            column_count: self.column_count as u64,
            row_offsets: &self.row_offsets,
            column_indices: &self.column_indices,
            values: &self.values,
        }
    }
}

fn csr_matrix_from_row_major(
    values: &[f64],
    row_count: usize,
    column_count: usize,
    label: &str,
) -> Result<OwnedCsrMatrix, RunError> {
    if row_count > u32::MAX as usize || column_count > u32::MAX as usize {
        return Err(RunError {
            message: format!(
                "native modal {label} CSR dimensions exceed the adapter ABI: {row_count}x{column_count}"
            ),
        });
    }
    let expected_len = row_count
        .checked_mul(column_count)
        .ok_or_else(|| RunError {
            message: format!("native modal {label} CSR dimension overflow"),
        })?;
    if values.len() != expected_len {
        return Err(RunError {
            message: format!(
                "native modal {label} CSR source has {} values, expected {expected_len}",
                values.len()
            ),
        });
    }

    let mut row_offsets = Vec::with_capacity(row_count.saturating_add(1));
    let mut column_indices = Vec::new();
    let mut csr_values = Vec::new();
    row_offsets.push(0);
    for row in 0..row_count {
        let row_start = row * column_count;
        for column in 0..column_count {
            let value = values[row_start + column];
            if value == 0.0 {
                continue;
            }
            if !value.is_finite() {
                return Err(RunError {
                    message: format!(
                        "native modal {label} CSR contains a non-finite value at ({row},{column})"
                    ),
                });
            }
            column_indices.push(column as u32);
            csr_values.push(value);
        }
        if column_indices.len() > u32::MAX as usize {
            return Err(RunError {
                message: format!("native modal {label} CSR nonzero count exceeds the adapter ABI"),
            });
        }
        row_offsets.push(column_indices.len() as u32);
    }

    Ok(OwnedCsrMatrix {
        row_count,
        column_count,
        row_offsets,
        column_indices,
        values: csr_values,
    })
}

fn matrix_abs_max(matrix: &DMatrix<f64>) -> f64 {
    matrix
        .iter()
        .fold(0.0_f64, |acc, value| acc.max(value.abs()))
}

// Byte-for-byte Rust implementation of the native CanonicalDigestBuilder
// protocol. Keep field tags and normalized IEEE-754 encoding in lockstep with
// backends/fem/src/frequency_domain/canonical_digest.cpp.
// Stream directly into Sha256 so large non-shared modal pencils (e.g. COMSOL C0
// at 14 848 DOFs -> 661M dense entries) use O(1) memory instead of tens of GB.
pub(super) struct CanonicalDigestBuilder {
    hasher: Sha256,
}

impl CanonicalDigestBuilder {
    pub(super) fn new(schema: &str) -> Self {
        let mut digest = Self {
            hasher: Sha256::new(),
        };
        digest.add_string("schema", schema);
        digest
    }

    pub(super) fn add_field(&mut self, name: &str, field_type: u8, value: &[u8]) {
        self.hasher.update(&(name.len() as u64).to_be_bytes());
        self.hasher.update(name.as_bytes());
        self.hasher.update(&[field_type]);
        self.hasher.update(&(value.len() as u64).to_be_bytes());
        self.hasher.update(value);
    }

    pub(super) fn add_string(&mut self, name: &str, value: &str) {
        self.add_field(name, 1, value.as_bytes());
    }

    pub(super) fn add_u64(&mut self, name: &str, value: u64) {
        self.add_field(name, 2, &value.to_be_bytes());
    }

    pub(super) fn add_bytes(&mut self, name: &str, value: &[u8]) {
        self.add_field(name, 3, value);
    }

    pub(super) fn add_double(&mut self, name: &str, value: f64) {
        let normalized_bits = if value == 0.0 {
            0
        } else if value.is_nan() {
            0x7ff8_0000_0000_0000
        } else {
            value.to_bits()
        };
        self.add_field(name, 4, &normalized_bits.to_be_bytes());
    }

    pub(super) fn add_double_slice(&mut self, name: &str, values: &[f64]) {
        use std::fmt::Write as _;

        let mut key = String::with_capacity(name.len() + 24);
        key.push_str(name);
        key.push_str(".count");
        self.add_u64(&key, values.len() as u64);
        let prefix_len = name.len() + 1;
        key.truncate(name.len());
        key.push('[');
        for (index, value) in values.iter().enumerate() {
            key.truncate(prefix_len);
            let _ = write!(&mut key, "{index}]");
            self.add_double(&key, *value);
        }
    }

    pub(super) fn sha256_hex(self) -> String {
        format!("{:x}", self.hasher.finalize())
    }
}

pub(super) fn native_modal_magnetic_pencil_payload(
    plan: &FemEigenPlanIR,
    stiffness_matrix_row_major: &[f64],
    gyrotropic_matrix_row_major: &[f64],
    mass_matrix_row_major: &[f64],
    floquet_periodic_pairs: &[native_fem::NativeModalEigenFloquetPeriodicPair<'_>],
) -> NativeModalMagneticPencilPayload {
    let mut digest =
        CanonicalDigestBuilder::new("fullmag:native-modal-magnetic-payload-dependency:v1");
    digest.add_double_slice("stiffness_matrix_row_major", stiffness_matrix_row_major);
    digest.add_double_slice("gyrotropic_matrix_row_major", gyrotropic_matrix_row_major);
    digest.add_double_slice("mass_matrix_row_major", mass_matrix_row_major);
    digest.add_double_slice("gamma0_m_per_a_s", &[plan.gyromagnetic_ratio]);
    digest.add_double_slice("alpha", &[plan.material.damping]);
    digest.add_u64("include_exchange", u64::from(plan.enable_exchange));
    digest.add_u64("include_demag", u64::from(plan.enable_demag));
    digest.add_string(
        "demag_realization",
        resolved_demag_realization(plan)
            .map(|value| value.provenance_name())
            .unwrap_or("none"),
    );
    digest.add_bytes(
        "spin_wave_bc",
        &serde_json::to_vec(&plan.spin_wave_bc)
            .expect("spin-wave boundary condition must serialize for native modal digest"),
    );
    digest.add_bytes(
        "k_sampling",
        &serde_json::to_vec(&plan.k_sampling)
            .expect("k sampling must serialize for native modal digest"),
    );
    for (index, pair) in floquet_periodic_pairs.iter().enumerate() {
        let prefix = format!("floquet_pair[{index}]");
        digest.add_string(&format!("{prefix}.id"), pair.pair_id.unwrap_or(""));
        digest.add_u64(&format!("{prefix}.node_a"), pair.node_a);
        digest.add_u64(&format!("{prefix}.node_b"), pair.node_b);
        let translation_m: &[f64] = match &pair.translation_m {
            Some(value) => value,
            None => &[],
        };
        digest.add_double_slice(&format!("{prefix}.translation_m"), translation_m);
        let phase_rad = pair.phase_rad.map_or_else(Vec::new, |value| vec![value]);
        digest.add_double_slice(&format!("{prefix}.phase_rad"), &phase_rad);
    }

    NativeModalMagneticPencilPayload {
        dependency_digest: digest.sha256_hex(),
        gamma0_m_per_a_s: plan.gyromagnetic_ratio,
    }
}

pub(super) fn native_modal_mfem_operator_problem<'a>(
    tangent_dof_count: u64,
    stiffness_matrix_row_major: &'a [f64],
    gyrotropic_matrix_row_major: &'a [f64],
    mass_matrix_row_major: &'a [f64],
    dynamic_demag_k_tangent_matrix_row_major: Option<&'a [f64]>,
    pencil: &'a NativeModalMagneticPencilPayload,
    floquet_periodic_pairs: &'a [native_fem::NativeModalEigenFloquetPeriodicPair<'a>],
) -> native_fem::NativeModalEigenMfemOperatorProblem<'a> {
    native_fem::NativeModalEigenMfemOperatorProblem {
        tangent_dof_count,
        stiffness_matrix_row_major: Some(stiffness_matrix_row_major),
        gyrotropic_matrix_row_major: Some(gyrotropic_matrix_row_major),
        mass_matrix_row_major: Some(mass_matrix_row_major),
        dynamic_demag_k_tangent_matrix_row_major,
        linearized_pencil_dependency_digest: Some(pencil.dependency_digest.as_str()),
        linearized_pencil_gamma0_m_per_a_s: pencil.gamma0_m_per_a_s,
        phase_convention: native_fem::FrequencyDomainPhaseConvention::ExpIOmegaT,
        floquet_periodic_pairs,
    }
}

pub(super) fn full_2x2_native_operator_diagnostics_json(
    plan: &FemEigenPlanIR,
    stiffness_field: &DMatrix<f64>,
    mass: &DMatrix<f64>,
    active_nodes: usize,
) -> serde_json::Value {
    let payload_kind = if native_cpu_modal_window_has_bloch_floquet_payload_path(plan) {
        "bloch_floquet_tangent_operator"
    } else {
        "rust_full_2x2_dense_operator"
    };
    let mut diagnostics = serde_json::json!({
        "schema_version": "frequency_domain_operator_diagnostics.v1",
        "payload_kind": payload_kind,
        "active_node_count": active_nodes,
        "tangent_dof_count": stiffness_field.nrows(),
        // The field-unit matrix is used only for the bounded diagnostic
        // spectrum below.  The native modal request receives K_omega.
        "stiffness_units": "rad_s_inv",
        "stiffness_field_units": "A_per_m_mass_weighted",
        "native_stiffness_input_units": "rad_s_inv",
        "gyrotropic_form": magnetic_gyrotropic_form(plan, "pencil_B=-G=[[0,M],[-M,0]]"),
        "stiffness_field_abs_max": matrix_abs_max(stiffness_field),
        "tangent_mass_abs_max": matrix_abs_max(mass),
    });

    let Some(object) = diagnostics.as_object_mut() else {
        return diagnostics;
    };
    // This spectrum is an optional diagnostic, not part of the native solve.
    // Running a dense Cholesky/inverse/eigendecomposition for a production
    // sized operator would duplicate the modal workload and can exhaust the
    // runner before SLEPc receives the request.  Keep the bounded diagnostic
    // for small contract cases and report the explicit omission otherwise.
    // The diagnostic runs for every k-sample and costs ~5 dense n^3 passes,
    // so the bound stays at contract-fixture scale (512^3 ~ 1.3e8 flops)
    // rather than mid-size production meshes (4096^3 ~ 6.9e10 per pass).
    const DIAGNOSTIC_SPECTRUM_MAX_DOF: usize = 512;
    if stiffness_field.nrows() > DIAGNOSTIC_SPECTRUM_MAX_DOF {
        object.insert(
            "generalized_field_spectrum_status".to_string(),
            serde_json::json!("skipped_large_operator"),
        );
        object.insert(
            "generalized_field_spectrum_max_dof".to_string(),
            serde_json::json!(DIAGNOSTIC_SPECTRUM_MAX_DOF),
        );
        return diagnostics;
    }
    let regularized_mass = regularize_periodic_mass_if_needed(mass.clone(), &plan.spin_wave_bc);
    let Some(cholesky) = regularized_mass.cholesky() else {
        object.insert(
            "generalized_field_spectrum_status".to_string(),
            serde_json::json!("mass_cholesky_failed"),
        );
        return diagnostics;
    };
    let l = cholesky.l();
    let Some(l_inv) = l.try_inverse() else {
        object.insert(
            "generalized_field_spectrum_status".to_string(),
            serde_json::json!("mass_cholesky_inverse_failed"),
        );
        return diagnostics;
    };
    let transformed = &l_inv * stiffness_field * l_inv.transpose();
    let spectrum = SymmetricEigen::new(transformed);
    let mut min_field = f64::INFINITY;
    let mut max_field = f64::NEG_INFINITY;
    let mut min_positive_frequency = f64::INFINITY;
    let mut max_positive_frequency = f64::NEG_INFINITY;
    let mut finite_count = 0_u64;
    let mut positive_count = 0_u64;
    for value in spectrum.eigenvalues.iter().copied() {
        if !value.is_finite() {
            continue;
        }
        finite_count += 1;
        min_field = min_field.min(value);
        max_field = max_field.max(value);
        if value > 0.0 {
            positive_count += 1;
            let frequency_hz = plan.gyromagnetic_ratio * value / std::f64::consts::TAU;
            min_positive_frequency = min_positive_frequency.min(frequency_hz);
            max_positive_frequency = max_positive_frequency.max(frequency_hz);
        }
    }
    object.insert(
        "generalized_field_spectrum_status".to_string(),
        serde_json::json!("available"),
    );
    object.insert(
        "generalized_field_eigenvalue_count".to_string(),
        serde_json::json!(finite_count),
    );
    object.insert(
        "generalized_field_positive_eigenvalue_count".to_string(),
        serde_json::json!(positive_count),
    );
    if finite_count > 0 {
        object.insert(
            "generalized_field_min_a_per_m".to_string(),
            serde_json::json!(min_field),
        );
        object.insert(
            "generalized_field_max_a_per_m".to_string(),
            serde_json::json!(max_field),
        );
    }
    if positive_count > 0 {
        object.insert(
            "generalized_positive_frequency_min_hz".to_string(),
            serde_json::json!(min_positive_frequency),
        );
        object.insert(
            "generalized_positive_frequency_max_hz".to_string(),
            serde_json::json!(max_positive_frequency),
        );
    }
    diagnostics
}

pub(super) fn gyrotropic_matrix_row_major_from_tangent_mass(
    mass: &DMatrix<f64>,
    active_nodes: usize,
) -> Result<Vec<f64>, RunError> {
    let dim = active_nodes.checked_mul(2).ok_or_else(|| RunError {
        message: "native modal gyrotropic matrix dimension overflow".to_string(),
    })?;
    if mass.nrows() != dim || mass.ncols() != dim {
        return Err(RunError {
            message: format!(
                "native modal full_2x2 mass matrix has shape {}x{}, expected {}x{}",
                mass.nrows(),
                mass.ncols(),
                dim,
                dim
            ),
        });
    }
    let mass_abs_max = mass
        .iter()
        .copied()
        .map(f64::abs)
        .fold(0.0_f64, f64::max);
    if !mass_abs_max.is_finite()
        || mass
            .iter()
            .copied()
            .any(|value| !value.is_finite())
    {
        return Err(RunError {
            message: "native modal tangent mass contains a nonfinite value".to_string(),
        });
    }
    // The 2N tangent mass is deliberately a repeated scalar FEM mass block.
    // Do not silently discard a cross-component block or a different second
    // diagonal block while constructing G; such a payload would represent a
    // different pencil and must fail before native execution.
    let block_tolerance = 1.0e-12 * mass_abs_max.max(1.0e-30);
    for row in 0..active_nodes {
        for col in 0..active_nodes {
            let upper_right = mass[(row, col + active_nodes)];
            let lower_left = mass[(row + active_nodes, col)];
            let repeated_block_delta = mass[(row, col)] - mass[(row + active_nodes, col + active_nodes)];
            if upper_right.abs() > block_tolerance || lower_left.abs() > block_tolerance {
                return Err(RunError {
                    message: "native modal tangent mass has nonzero cross-component block"
                        .to_string(),
                });
            }
            if repeated_block_delta.abs() > block_tolerance {
                return Err(RunError {
                    message: "native modal tangent mass diagonal blocks differ".to_string(),
                });
            }
        }
    }
    let mut gyrotropic = vec![0.0; dim * dim];
    for row in 0..active_nodes {
        for col in 0..active_nodes {
            let tangent_mass = mass[(row, col)];
            gyrotropic[row * dim + col + active_nodes] = tangent_mass;
            gyrotropic[(row + active_nodes) * dim + col] = -tangent_mass;
        }
    }
    Ok(gyrotropic)
}

pub(super) fn node_mass_weights_from_tangent_mass(
    mass: &DMatrix<f64>,
    active_nodes: usize,
) -> Option<Vec<f64>> {
    let dim = active_nodes.checked_mul(2)?;
    if active_nodes == 0 || mass.nrows() != dim || mass.ncols() != dim {
        return None;
    }
    let mut weights = Vec::with_capacity(active_nodes);
    for node in 0..active_nodes {
        let u = mass[(node, node)];
        let v = mass[(node + active_nodes, node + active_nodes)];
        if !(u.is_finite() && v.is_finite() && u > 0.0 && v > 0.0) {
            return None;
        }
        weights.push(0.5 * (u + v));
    }
    Some(weights)
}

pub(super) fn native_solver_diagnostics_json(
    plan: &FemEigenPlanIR,
    raw: &str,
    result_raw: Option<&str>,
    gpu_attestation: Option<&native_fem::NativeModalGpuAttestation>,
) -> Result<serde_json::Value, RunError> {
    native_solver_diagnostics_json_with_expected_digest(
        plan,
        raw,
        result_raw,
        gpu_attestation,
        None,
    )
}

pub(super) fn native_solver_diagnostics_json_with_expected_digest(
    plan: &FemEigenPlanIR,
    raw: &str,
    result_raw: Option<&str>,
    gpu_attestation: Option<&native_fem::NativeModalGpuAttestation>,
    expected_pencil_dependency_digest: Option<&str>,
) -> Result<serde_json::Value, RunError> {
    let mut diagnostics =
        serde_json::from_str::<serde_json::Value>(raw).map_err(|error| RunError {
            message: format!("failed to parse native modal diagnostics JSON: {error}"),
        })?;
    let Some(object) = diagnostics.as_object_mut() else {
        return Err(RunError {
            message: "native modal diagnostics JSON must be an object".to_string(),
        });
    };
    if let Some(expected) = expected_pencil_dependency_digest {
        validate_native_magnetic_pencil_digests(object, result_raw, expected)?;
    }
    object.insert(
        "schema_version".to_string(),
        serde_json::json!("frequency_domain_modal_solver_diagnostics.v1"),
    );
    object
        .entry("solver_model".to_string())
        .or_insert_with(|| serde_json::json!("contour_interval_production_cpu_dense"));
    object
        .entry("resolved_solver_family".to_string())
        .or_insert_with(|| serde_json::json!("contour_interval"));
    object
        .entry("spectral_transform".to_string())
        .or_insert_with(|| serde_json::json!("contour_integral"));
    object
        .entry("algebraic_form".to_string())
        .or_insert_with(|| serde_json::json!("linearized_llg_generalized"));
    object
        .entry("matrix_equation".to_string())
        .or_insert_with(|| serde_json::json!("L phi = lambda B phi"));
    object
        .entry("phasor_convention".to_string())
        .or_insert_with(|| serde_json::json!("exp_i_omega_t"));
    object
        .entry("eigenvalue_mapping".to_string())
        .or_insert_with(|| serde_json::json!("lambda_eq_i_omega"));
    object
        .entry("frequency_mapping".to_string())
        .or_insert_with(|| {
            serde_json::json!(
                "frequency_hz = Im(lambda)/(2*pi) for the accepted positive-frequency branch"
            )
        });
    object
        .entry("production_gyrotropic_mapping".to_string())
        .or_insert_with(|| serde_json::json!(true));
    object
        .entry("dense_reference_oracle".to_string())
        .or_insert_with(|| serde_json::json!(false));
    object
        .entry("residual_definition".to_string())
        .or_insert_with(|| {
            serde_json::json!(
                "relative_residual = ||K phi - lambda B phi||_2 / (||K phi||_2 + |lambda| * ||B phi||_2), B=-G"
            )
        });
    object
        .entry("tangent_leakage_definition".to_string())
        .or_insert_with(|| {
            serde_json::json!(
                "abs(m0 dot delta_m) over reconstructed real and imaginary mode vectors"
            )
        });
    object.entry("constants".to_string()).or_insert_with(|| {
        serde_json::json!({
            "gamma_rad_s_T": plan.gyromagnetic_ratio / MU0,
            "gamma0_rad_s_per_A_m": plan.gyromagnetic_ratio,
            "mu0_T_m_per_A": MU0,
        })
    });
    let requested_policy = plan.solver_policy.as_ref();
    object.insert(
        "modal_solver_policy".to_string(),
        serde_json::json!({
            "source": if requested_policy.is_some() {
                "resolved_fem_eigen_plan"
            } else {
                "native_petsc_slepc_defaults"
            },
            "delegates_to_native_defaults": requested_policy.is_none(),
            "requested_residual_tolerance": requested_policy.and_then(|policy| policy.residual_tolerance),
            "requested_max_outer_iterations": requested_policy.and_then(|policy| policy.max_outer_iterations),
            "requested_max_linear_iterations": requested_policy.and_then(|policy| policy.max_linear_iterations),
        }),
    );
    if matches!(
        plan.spin_wave_bc.kind(),
        fullmag_ir::SpinWaveBoundaryKindIR::Floquet
    ) && object
        .get("floquet_periodic_pair_count")
        .and_then(|value| value.as_u64())
        .is_some_and(|count| count > 0)
    {
        object.insert(
            "modal_periodic_pair_contract_available".to_string(),
            serde_json::json!(true),
        );
    }
    if matches!(
        plan.target,
        fullmag_ir::EigenTargetIR::FrequencyWindow { .. }
    ) {
        let requested_window_hz = serde_json::json!([
            native_modal_frequency_min_hz(&plan.target),
            native_modal_frequency_max_hz(&plan.target),
        ]);
        object
            .entry("requested_window_hz".to_string())
            .or_insert_with(|| requested_window_hz.clone());
        object
            .entry("resolved_search_window_hz".to_string())
            .or_insert(requested_window_hz);
        normalize_native_window_subwindows(object);
        object
            .entry("requested_mode_count".to_string())
            .or_insert_with(|| serde_json::json!(plan.count));
        let accepted_modes = object
            .get("accepted_mode_count_after_dedup")
            .or_else(|| object.get("accepted_mode_count"))
            .and_then(|value| value.as_u64())
            .unwrap_or(0);
        object
            .entry("mode_count".to_string())
            .or_insert_with(|| serde_json::json!(accepted_modes));
        object
            .entry("window_completeness".to_string())
            .or_insert_with(|| {
                serde_json::json!({
                    "policy": "best_effort",
                    "status": "not_certified",
                    "certification_method": "none",
                    "estimated_modes_in_window": accepted_modes,
                    "certified_modes_in_window": 0,
                    "additional_modes_may_exist": true,
                })
            });
    }
    if let Some(result_raw) = result_raw {
        merge_poisson_airbox_modal_result_diagnostics(object, result_raw)?;
    }
    // The native CPU window adapter reports its execution lane and solver
    // availability in the backend payload, but older payloads did not carry
    // the common execution attestation consumed by the artifact manifest.
    // Bind it only when both explicit production facts are present; absence
    // must remain an unqualified result rather than becoming a guessed claim.
    let native_production_cpu = object
        .get("production_solver_available")
        .and_then(serde_json::Value::as_bool)
        == Some(true)
        && object
            .get("execution_lane")
            .and_then(serde_json::Value::as_str)
            == Some("production_cpu")
        && object
            .get("validation_only")
            .and_then(serde_json::Value::as_bool)
            != Some(true);
    if native_production_cpu {
        object.insert(
            "production_native_solver_available".to_string(),
            serde_json::json!(true),
        );
        let solver_algorithm = object
            .get("solver_model")
            .cloned()
            .unwrap_or_else(|| serde_json::json!("native_cpu_modal_window"));
        let resolved = object
            .entry("resolved_execution".to_string())
            .or_insert_with(|| serde_json::json!({}));
        let resolved = resolved.as_object_mut().ok_or_else(|| RunError {
            message: "native resolved_execution diagnostics must be an object".to_string(),
        })?;
        resolved
            .entry("backend".to_string())
            .or_insert_with(|| serde_json::json!("fem"));
        resolved
            .entry("device".to_string())
            .or_insert_with(|| serde_json::json!("cpu"));
        resolved
            .entry("precision".to_string())
            .or_insert_with(|| serde_json::json!("double"));
        resolved
            .entry("engine".to_string())
            .or_insert_with(|| serde_json::json!("petsc_slepc"));
        resolved
            .entry("native_backend".to_string())
            .or_insert_with(|| serde_json::json!("native_cpu"));
        resolved
            .entry("reference_or_production".to_string())
            .or_insert_with(|| serde_json::json!("production"));
        resolved
            .entry("solver_library".to_string())
            .or_insert_with(|| serde_json::json!("petsc_slepc"));
        resolved
            .entry("solver_algorithm".to_string())
            .or_insert(solver_algorithm);
        resolved
            .entry("solve_kind".to_string())
            .or_insert_with(|| serde_json::json!("modal_eigen"));
        resolved
            .entry("fallback_used".to_string())
            .or_insert_with(|| serde_json::json!(false));
    }
    insert_native_poisson_airbox_hardened_contract(object, plan, gpu_attestation)?;
    // The hardened contract normalizes the lane-specific execution object;
    // enrich it last so native provenance fields cannot be discarded by that
    // normalization step.
    insert_native_poisson_airbox_execution_provenance(object, plan, gpu_attestation)?;
    if plan.magnetostatic_bc == fullmag_ir::MagnetostaticBoundaryConditionIR::OpenAirboxK0 {
        object
            .entry("finite_sample_mode".to_string())
            .or_insert_with(|| serde_json::json!(true));
    }
    if let Some(provenance) = object
        .get("shared_domain_operator_provenance")
        .and_then(serde_json::Value::as_object)
        .cloned()
    {
        for key in [
            "magnetization_order",
            "potential_order",
            "q_dof_count",
            "phi_dof_count",
            "static_demag_p1_max_transverse_torque_a_per_m",
            "static_demag_max_transverse_torque_node",
            "static_demag_max_transverse_torque_xyz",
        ] {
            if let Some(value) = provenance.get(key) {
                object.entry(key.to_string()).or_insert_with(|| value.clone());
            }
        }
    }
    Ok(diagnostics)
}

fn validate_native_magnetic_pencil_digests(
    diagnostics: &serde_json::Map<String, serde_json::Value>,
    result_raw: Option<&str>,
    expected_dependency_digest: &str,
) -> Result<(), RunError> {
    const DEPENDENCY_DIGEST_KEY: &str = "linearized_dynamic_pencil_dependency_digest";
    const PENCIL_DIGEST_KEY: &str = "linearized_dynamic_pencil_digest";
    if !is_native_sha256_hex(expected_dependency_digest) {
        return Err(RunError {
            message: "native magnetic pencil expected dependency digest is invalid".to_string(),
        });
    }
    let diagnostics_dependency = required_native_sha256_field(
        diagnostics,
        DEPENDENCY_DIGEST_KEY,
        "diagnostics_json",
    )?;
    let diagnostics_pencil =
        required_native_sha256_field(diagnostics, PENCIL_DIGEST_KEY, "diagnostics_json")?;
    let result_raw = result_raw.ok_or_else(|| RunError {
        message: "native magnetic pencil result digest is missing result_json".to_string(),
    })?;
    let result = serde_json::from_str::<serde_json::Value>(result_raw).map_err(|error| {
        RunError {
            message: format!("failed to parse native magnetic pencil result JSON: {error}"),
        }
    })?;
    let result_object = result.as_object().ok_or_else(|| RunError {
        message: "native magnetic pencil result JSON must be an object".to_string(),
    })?;
    let result_dependency = required_native_sha256_field(
        result_object,
        DEPENDENCY_DIGEST_KEY,
        "result_json",
    )?;
    let result_pencil =
        required_native_sha256_field(result_object, PENCIL_DIGEST_KEY, "result_json")?;
    if diagnostics_dependency != expected_dependency_digest
        || result_dependency != expected_dependency_digest
    {
        return Err(RunError {
            message: format!(
                "native magnetic pencil dependency digest mismatch: expected={expected_dependency_digest}, diagnostics={diagnostics_dependency}, result={result_dependency}"
            ),
        });
    }
    if diagnostics_pencil != result_pencil {
        return Err(RunError {
            message: format!(
                "native magnetic pencil digest differs between diagnostics_json and result_json: diagnostics={diagnostics_pencil}, result={result_pencil}"
            ),
        });
    }
    Ok(())
}

fn required_native_sha256_field<'a>(
    object: &'a serde_json::Map<String, serde_json::Value>,
    key: &str,
    source: &str,
) -> Result<&'a str, RunError> {
    let value = object
        .get(key)
        .and_then(serde_json::Value::as_str)
        .filter(|value| is_native_sha256_hex(value))
        .ok_or_else(|| RunError {
            message: format!("native magnetic pencil {source} is missing valid {key}"),
        })?;
    Ok(value)
}

fn is_native_sha256_hex(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct NativePoissonAirboxExecutionContract {
    magnetostatic_bc: &'static str,
    production_periodic_airbox_claim: bool,
    validated_scope: Option<&'static str>,
}

#[derive(Debug, Clone)]
struct NativeOpenAirboxBoundaryIdentity {
    boundary_gauge_digest: String,
    boundary_kind: String,
    outer_boundary_kind: &'static str,
    boundary_marker: u32,
    robin_beta: f64,
}

fn native_open_airbox_boundary_identity(
    problem: &native_fem::NativeModalEigenSharedDomainProblem<'_>,
) -> Result<NativeOpenAirboxBoundaryIdentity, RunError> {
    let binding = &problem.certificate_binding_v6;
    let supported_kind = matches!(
        problem.boundary_kind.as_str(),
        "robin" | "robin_local" | "dirichlet"
    );
    let beta_valid = if problem.boundary_kind == "dirichlet" {
        problem.robin_beta.is_finite() && problem.robin_beta >= 0.0
    } else {
        problem.robin_beta.is_finite() && problem.robin_beta > 0.0
    };
    if !problem.mesh.periodic_node_pairs.is_empty()
        || !problem.mesh.periodic_boundary_pairs.is_empty()
        || problem.magnetic_pair_count != 0
        || problem.airbox_pair_count != 0
        || !supported_kind
        || binding.boundary_kind != problem.boundary_kind
        || problem.boundary_marker != binding.boundary_marker
        || problem.robin_beta.to_bits() != binding.robin_beta.to_bits()
        || !beta_valid
        || !binding.boundary_gauge_digest.starts_with("sha256:")
        || binding.boundary_gauge_digest.len() != 71
    {
        return Err(RunError {
            message: "open_airbox_k0 runner v6 boundary identity is incomplete or contradictory"
                .to_string(),
        });
    }
    Ok(NativeOpenAirboxBoundaryIdentity {
        boundary_gauge_digest: binding.boundary_gauge_digest.clone(),
        outer_boundary_kind:
            super::eigen_shared_domain_geometry::shared_domain_outer_boundary_kind_label(
                &problem.boundary_kind,
            ),
        boundary_kind: problem.boundary_kind.clone(),
        boundary_marker: problem.boundary_marker,
        robin_beta: problem.robin_beta,
    })
}

fn verified_open_airbox_diagnostics_json(
    raw: &str,
    identity: &NativeOpenAirboxBoundaryIdentity,
) -> Result<String, RunError> {
    let mut diagnostics = serde_json::from_str::<serde_json::Value>(raw).map_err(|error| {
        RunError {
            message: format!("failed to parse native open-airbox diagnostics JSON: {error}"),
        }
    })?;
    let object = diagnostics.as_object_mut().ok_or_else(|| RunError {
        message: "native open-airbox diagnostics JSON must be an object".to_string(),
    })?;
    // The result JSON and, on GPU, the attestation have already matched this
    // accepted v6 identity. Populate details that the native result binds
    // inside the digest but intentionally omits as standalone result fields.
    for (key, value) in [
        ("demag_kind", serde_json::json!("open_airbox_k0")),
        ("magnetostatic_bc", serde_json::json!("open_airbox_k0")),
        (
            "outer_boundary_kind",
            serde_json::json!(identity.outer_boundary_kind),
        ),
        ("boundary_kind", serde_json::json!(identity.boundary_kind)),
        (
            "boundary_marker",
            serde_json::json!(identity.boundary_marker),
        ),
        ("robin_beta", serde_json::json!(identity.robin_beta)),
        (
            "boundary_gauge_digest",
            serde_json::json!(identity.boundary_gauge_digest),
        ),
    ] {
        object.entry(key.to_string()).or_insert(value);
    }
    Ok(diagnostics.to_string())
}

fn is_native_k0_poisson_airbox_modal_adapter(adapter: &str) -> bool {
    matches!(
        adapter,
        "k0_poisson_airbox_cpu_full_coupled_slepc"
            | "k0_poisson_airbox_cpu_schur_slepc"
            | "k0_poisson_airbox_gpu_petsc_slepc"
            | "k0_poisson_airbox_gpu_modal_device_krylov"
            | "k0_poisson_airbox_gpu_augmented_cudss"
    )
}

/// Bind the native adapter name to the plan's physical boundary contract.
///
/// Adapter text alone is insufficient: a K0 adapter name must not turn a
/// nonzero Floquet plan into a K0 claim, and a Floquet adapter name must not
/// be accepted for a plan that failed the complete shared-domain/nonzero-k
/// predicate.  A recognized adapter/plan mismatch is a run error rather than
/// an unqualified result: allowing the lower normalizer to continue would
/// still let a later mode publisher observe a physically incompatible result.
fn native_poisson_airbox_execution_contract(
    plan: &FemEigenPlanIR,
    adapter: &str,
    gpu: bool,
) -> Result<NativePoissonAirboxExecutionContract, RunError> {
    let floquet_plan = native_cpu_modal_window_has_floquet_dynamic_demag_path(plan);
    let floquet_gpu_plan = native_gpu_modal_window_has_floquet_dynamic_demag_path(plan);
    if adapter == "floquet_airbox_cpu_schur_slepc" {
        if !floquet_plan {
            return Err(RunError {
                message: "native_poisson_airbox_floquet_adapter_plan_mismatch".to_string(),
            });
        }
        return Ok(NativePoissonAirboxExecutionContract {
            magnetostatic_bc: "floquet_airbox",
            production_periodic_airbox_claim: false,
            validated_scope: None,
        });
    }
    if adapter == "floquet_airbox_gpu_augmented_cudss" {
        if !gpu || !floquet_gpu_plan {
            return Err(RunError {
                message: "native_poisson_airbox_floquet_gpu_adapter_plan_mismatch".to_string(),
            });
        }
        return Ok(NativePoissonAirboxExecutionContract {
            magnetostatic_bc: "floquet_airbox",
            production_periodic_airbox_claim: false,
            validated_scope: None,
        });
    }
    if is_native_k0_poisson_airbox_modal_adapter(adapter) {
        if !native_shared_domain_cpu_modal_supported(plan) {
            return Err(RunError {
                message: "native_poisson_airbox_k0_adapter_plan_mismatch".to_string(),
            });
        }
        let cpu_schur = adapter == "k0_poisson_airbox_cpu_schur_slepc";
        if open_airbox_k0_modal_requested(plan) {
            let expected_gpu_adapter = matches!(adapter, "k0_poisson_airbox_gpu_petsc_slepc" | "k0_poisson_airbox_gpu_augmented_cudss");
            if (gpu && !expected_gpu_adapter) || (!gpu && !cpu_schur) {
                return Err(RunError {
                    message: "native_open_airbox_k0_adapter_mismatch".to_string(),
                });
            }
            return Ok(NativePoissonAirboxExecutionContract {
                magnetostatic_bc: "open_airbox_k0",
                production_periodic_airbox_claim: false,
                validated_scope: None,
            });
        }
        if !gpu && adapter == "k0_poisson_airbox_gpu_augmented_cudss" {
            return Err(RunError {
                message: "native_open_airbox_k0_adapter_mismatch".to_string(),
            });
        }
        return Ok(NativePoissonAirboxExecutionContract {
            magnetostatic_bc: "periodic_airbox_k0",
            production_periodic_airbox_claim: true,
            validated_scope: (!gpu && cpu_schur)
                .then_some("fem_k0_periodic_airbox_p1_double_cpu_slepc"),
        });
    }
    Err(RunError {
        message: format!("native_poisson_airbox_unknown_adapter={adapter}"),
    })
}

fn require_poisson_airbox_gpu_operator(
    adapter: &str,
    attestation: Option<&native_fem::NativeModalGpuAttestation>,
    interrupted: bool,
) -> Result<(), RunError> {
    let Some(typed) = attestation else {
        if interrupted && adapter == "floquet_airbox_gpu_augmented_cudss" {
            return Ok(());
        }
        return Err(RunError {
            message: "k0_poisson_airbox_gpu_attestation_missing".to_string(),
        });
    };
    let expected = if adapter == "k0_poisson_airbox_gpu_augmented_cudss" {
        native_fem::NativeModalGpuOperatorKind::AugmentedRobinCudssCuda
    } else if adapter == "floquet_airbox_gpu_augmented_cudss" {
        native_fem::NativeModalGpuOperatorKind::AugmentedFloquetCudssCuda
    } else {
        native_fem::NativeModalGpuOperatorKind::MatrixFreeSchurCuda
    };
    if typed.operator_kind != expected {
        return Err(RunError {
            message: "k0_poisson_airbox_gpu_attestation_solver_adapter_mismatch".to_string(),
        });
    }
    Ok(())
}

fn insert_native_poisson_airbox_execution_provenance(
    diagnostics: &mut serde_json::Map<String, serde_json::Value>,
    plan: &FemEigenPlanIR,
    gpu_attestation: Option<&native_fem::NativeModalGpuAttestation>,
) -> Result<(), RunError> {
    let Some(adapter) = diagnostics
        .get("solver_adapter")
        .and_then(|value| value.as_str())
        .map(str::to_owned)
    else {
        return Ok(());
    };
    if !is_native_poisson_airbox_modal_adapter(Some(adapter.as_str())) {
        return Ok(());
    }
    let gpu = matches!(
        adapter.as_str(),
        "k0_poisson_airbox_gpu_petsc_slepc"
            | "k0_poisson_airbox_gpu_modal_device_krylov"
            | "k0_poisson_airbox_gpu_augmented_cudss"
            | "floquet_airbox_gpu_augmented_cudss"
    );
    let contract = native_poisson_airbox_execution_contract(plan, &adapter, gpu)?;
    if gpu {
        let interrupted = diagnostics
            .get("status")
            .and_then(serde_json::Value::as_str)
            == Some("interrupted");
        require_poisson_airbox_gpu_operator(&adapter, gpu_attestation, interrupted)?;
    }
    let cudss = matches!(
        adapter.as_str(),
        "k0_poisson_airbox_gpu_augmented_cudss" | "floquet_airbox_gpu_augmented_cudss"
    );

    let mut requested = diagnostics
        .get("requested_execution")
        .cloned()
        .unwrap_or_else(|| serde_json::json!({}));
    if let Some(requested_object) = requested.as_object_mut() {
        requested_object
            .entry("backend".to_string())
            .or_insert_with(|| serde_json::json!("fem"));
        requested_object
            .entry("device".to_string())
            .or_insert_with(|| serde_json::json!(if gpu { "gpu" } else { "cpu" }));
        requested_object
            .entry("precision".to_string())
            .or_insert_with(|| serde_json::json!("double"));
        requested_object
            .entry("include_demag".to_string())
            .or_insert_with(|| serde_json::json!(plan.operator.include_demag));
        requested_object
            .entry("solver_family".to_string())
            .or_insert_with(|| serde_json::json!("modal_eigen"));
        requested_object.insert(
            "magnetostatic_bc".to_string(),
            serde_json::json!(contract.magnetostatic_bc),
        );
    }
    diagnostics.insert("requested_execution".to_string(), requested);

    let mut resolved = diagnostics
        .get("resolved_execution")
        .cloned()
        .unwrap_or_else(|| serde_json::json!({}));
    if let Some(resolved_object) = resolved.as_object_mut() {
        resolved_object
            .entry("backend".to_string())
            .or_insert_with(|| serde_json::json!("fem"));
        resolved_object
            .entry("device".to_string())
            .or_insert_with(|| serde_json::json!(if gpu { "gpu" } else { "cpu" }));
        resolved_object
            .entry("precision".to_string())
            .or_insert_with(|| serde_json::json!("double"));
        resolved_object
            .entry("engine".to_string())
            .or_insert_with(|| {
                serde_json::json!(if cudss {
                    if adapter == "floquet_airbox_gpu_augmented_cudss" {
                        "gpu_cudss_augmented_floquet_cuda"
                    } else {
                        "gpu_cudss_augmented_robin_cuda"
                    }
                } else if gpu {
                    "gpu_petsc_slepc_cuda"
                } else {
                    "cpu_slepc_schur_targeted"
                })
            });
        resolved_object
            .entry("native_backend".to_string())
            .or_insert_with(|| serde_json::json!(if gpu { "native_gpu" } else { "native_cpu" }));
        resolved_object
            .entry("reference_or_production".to_string())
            .or_insert_with(|| serde_json::json!("production"));
        resolved_object
            .entry("demag_realization".to_string())
            .or_insert_with(|| {
                serde_json::json!(resolved_demag_realization(plan)
                    .map(|value| value.provenance_name())
                    .unwrap_or("none"))
            });
        resolved_object
            .entry("solver_algorithm".to_string())
            .or_insert_with(|| serde_json::json!(adapter));
        resolved_object
            .entry("solve_kind".to_string())
            .or_insert_with(|| serde_json::json!("modal_eigen"));
        resolved_object
            .entry("device_residency".to_string())
            .or_insert_with(|| serde_json::json!(if gpu { "gpu_device_resident" } else { "host" }));
        resolved_object
            .entry("fallback_used".to_string())
            .or_insert_with(|| serde_json::json!(false));
    }
    diagnostics.insert("resolved_execution".to_string(), resolved);
    if let Some(attestation) = gpu_attestation {
        let mut artifact = attestation.artifact_json();
        if cudss {
            let observed = diagnostics
                .get("gpu_execution_attestation")
                .and_then(serde_json::Value::as_object)
                .ok_or_else(|| RunError {
                    message: "native cuDSS execution observations are missing".to_string(),
                })?;
            for key in ["native_trace_window", "native_scope"] {
                let value = observed.get(key).ok_or_else(|| RunError {
                    message: format!("native cuDSS execution observations are missing {key}"),
                })?;
                artifact[key] = value.clone();
            }
        }
        diagnostics.insert("gpu_execution_attestation".to_string(), artifact);
    }
    Ok(())
}

// The K0 Schur adapter reports production_implication and a certified
// descriptor residual. Use its explicit evidence for the same availability
// flags as the signed Floquet samples in a path through Gamma.
fn bind_periodic_schur_availability(diagnostics: &mut serde_json::Map<String, serde_json::Value>) {
    let flag = |name: &str| diagnostics.get(name).and_then(serde_json::Value::as_bool);
    let text = |name: &str| diagnostics.get(name).and_then(serde_json::Value::as_str);
    if text("solver_adapter") == Some("k0_poisson_airbox_cpu_schur_slepc")
        && text("execution_lane") == Some("production_cpu")
        && text("demag_kind") == Some("periodic_airbox_k0")
        && text("assembly_kind") == Some("mfem_weak_form_shared_domain")
        && text("status") == Some("ok")
        && flag("production_implication") == Some(true)
        && flag("validation_only") == Some(false)
        && flag("solve_succeeded") == Some(true)
        && flag("full_residual_certified") == Some(true)
        && flag("fallback_used") != Some(true)
        && !diagnostics.contains_key("production_solver_available")
        && !diagnostics.contains_key("production_native_solver_available")
    {
        diagnostics.insert("production_solver_available".into(), serde_json::json!(true));
        diagnostics.insert("production_native_solver_available".into(), serde_json::json!(true));
    }
}

fn insert_native_poisson_airbox_hardened_contract(
    diagnostics: &mut serde_json::Map<String, serde_json::Value>,
    plan: &FemEigenPlanIR,
    gpu_attestation: Option<&native_fem::NativeModalGpuAttestation>,
) -> Result<(), RunError> {
    let Some(adapter) = diagnostics
        .get("solver_adapter")
        .and_then(|value| value.as_str())
        .map(str::to_owned)
    else {
        return Ok(());
    };
    if !is_native_poisson_airbox_modal_adapter(Some(adapter.as_str())) {
        return Ok(());
    }
    let floquet_gpu = adapter == "floquet_airbox_gpu_augmented_cudss";
    let interrupted = diagnostics
        .get("status")
        .and_then(serde_json::Value::as_str)
        == Some("interrupted");
    let production_implication = !interrupted
        && diagnostics
        .get("production_implication")
        .and_then(|value| value.as_bool())
        .unwrap_or(false);
    if floquet_gpu && !production_implication && !interrupted {
        return Err(RunError {
            message: "native GPU Floquet diagnostics lack production implication".to_string(),
        });
    }
    if interrupted {
        diagnostics.insert("production_implication".to_string(), serde_json::json!(false));
        diagnostics.insert("full_residual_certified".to_string(), serde_json::json!(false));
    }
    if production_implication {
        let required_string_fields = [
            "assembly_kind",
            "outer_boundary_kind",
            "gauge_policy",
            "gauge_reason",
        ];
        for field in required_string_fields {
            let valid = diagnostics
                .get(field)
                .and_then(|value| value.as_str())
                .is_some_and(|value| !value.is_empty() && value != "unknown");
            if !valid {
                return Err(RunError {
                    message: format!(
                        "native production Poisson-airbox diagnostics missing {field}"
                    ),
                });
            }
        }
        let assembly_kind = diagnostics
            .get("assembly_kind")
            .and_then(|value| value.as_str())
            .unwrap_or_default();
        if assembly_kind != "mfem_weak_form_shared_domain" {
            return Err(RunError {
                message: format!(
                    "native production Poisson-airbox diagnostics have unsupported assembly_kind={assembly_kind:?}"
                ),
            });
        }
        let outer_boundary_kind = diagnostics
            .get("outer_boundary_kind")
            .and_then(|value| value.as_str())
            .unwrap_or_default();
        if matches!(
            outer_boundary_kind,
            "poisson_robin" | "poisson_robin_local" | "poisson_dtn_robin"
        ) {
            let robin_beta = diagnostics
                .get("robin_beta")
                .and_then(|value| value.as_f64())
                .unwrap_or(f64::NAN);
            if !robin_beta.is_finite() || robin_beta <= 0.0 {
                return Err(RunError {
                    message: format!(
                        "native production Poisson-airbox diagnostics have invalid robin_beta={robin_beta:?}"
                    ),
                });
            }
        }
        let mut required_residual_fields = vec![
            "magnetic_block_backward_error",
            "poisson_block_backward_error",
        ];
        if !floquet_gpu {
            required_residual_fields.push("gauge_constraint_backward_error");
        } else if diagnostics
            .get("gauge_constraint_backward_error")
            .is_none_or(|value| !value.is_null())
        {
            return Err(RunError {
                message: "native GPU Floquet diagnostics must represent the absent gauge residual as null"
                    .to_string(),
            });
        }
        for field in required_residual_fields {
            let value = diagnostics_number(diagnostics, field).unwrap_or(f64::NAN);
            if !value.is_finite() || value < 0.0 {
                return Err(RunError {
                    message: format!(
                        "native production Poisson-airbox diagnostics missing finite {field}"
                    ),
                });
            }
        }
        if diagnostics
            .get("full_residual_certified")
            .and_then(|value| value.as_bool())
            != Some(true)
        {
            return Err(RunError {
                message: "native production Poisson-airbox diagnostics missing full_residual_certified=true"
                    .to_string(),
            });
        }
    }
    let gpu = matches!(
        adapter.as_str(),
        "k0_poisson_airbox_gpu_petsc_slepc"
            | "k0_poisson_airbox_gpu_modal_device_krylov"
            | "k0_poisson_airbox_gpu_augmented_cudss"
            | "floquet_airbox_gpu_augmented_cudss"
    );
    let contract = native_poisson_airbox_execution_contract(plan, &adapter, gpu)?;
    if contract.production_periodic_airbox_claim && production_implication && !gpu {
        bind_periodic_schur_availability(diagnostics);
    }
    if gpu {
        require_poisson_airbox_gpu_operator(&adapter, gpu_attestation, interrupted)?;
    }
    let cudss = matches!(
        adapter.as_str(),
        "k0_poisson_airbox_gpu_augmented_cudss" | "floquet_airbox_gpu_augmented_cudss"
    );
    let cpu_schur = adapter == "k0_poisson_airbox_cpu_schur_slepc";
    let eps_q = diagnostics_number(diagnostics, "magnetic_block_backward_error");
    let eps_phi = diagnostics_number(diagnostics, "poisson_block_backward_error");
    let eps_gauge = diagnostics_number(diagnostics, "gauge_constraint_backward_error");
    let eps_full = match (eps_q, eps_phi, eps_gauge) {
        (Some(q), Some(phi), Some(gauge))
            if [q, phi, gauge]
                .iter()
                .all(|value| value.is_finite() && *value >= 0.0) =>
        {
            Some(q.max(phi).max(gauge))
        }
        (Some(q), Some(phi), None)
            if floquet_gpu
                && [q, phi]
                    .iter()
                    .all(|value| value.is_finite() && *value >= 0.0) =>
        {
            Some(q.max(phi))
        }
        _ => None,
    };
    let certification_tolerance = diagnostics_number(diagnostics, "residual_tolerance")
        .filter(|value| value.is_finite() && *value > 0.0)
        .unwrap_or(1.0e-8_f64);
    let outer_boundary_kind = diagnostics
        .get("outer_boundary_kind")
        .and_then(|value| value.as_str())
        .unwrap_or("unknown")
        .to_owned();
    let gauge_policy = diagnostics
        .get("gauge_policy")
        .and_then(|value| value.as_str())
        .unwrap_or("unknown")
        .to_owned();
    let gauge_reason = diagnostics
        .get("gauge_reason")
        .and_then(|value| value.as_str())
        .unwrap_or("unknown")
        .to_owned();
    let target_omega = diagnostics_number(diagnostics, "target_omega_rad_s")
        .unwrap_or_else(|| native_modal_target_frequency_hz(&plan.target) * std::f64::consts::TAU);
    let requested_device = if gpu { "gpu" } else { "cpu" };
    let engine = if floquet_gpu {
        "gpu_cudss_augmented_floquet_cuda"
    } else if cudss {
        "gpu_cudss_augmented_robin_cuda"
    } else if gpu {
        "gpu_petsc_slepc_cuda"
    } else if cpu_schur {
        "cpu_slepc_schur_targeted"
    } else {
        "cpu_slepc_shift_invert"
    };
    let solver_library = if cudss {
        "cuDSS/cuSPARSE/cuSOLVER/cuBLAS"
    } else if gpu {
        "SLEPc/PETSc/hypre CUDA"
    } else {
        "SLEPc/PETSc"
    };
    let status = diagnostics
        .get("status")
        .and_then(|value| value.as_str())
        .unwrap_or("unknown")
        .to_owned();
    let fallback_used = diagnostics
        .get("fallback_used")
        .and_then(|value| value.as_bool())
        .unwrap_or(false);
    let fallback_reason = diagnostics
        .get("fallback_reason")
        .cloned()
        .unwrap_or(serde_json::Value::Null);
    let robin_beta = diagnostics
        .get("robin_beta")
        .cloned()
        .unwrap_or(serde_json::json!(0.0));
    let spectral_transform = diagnostics
        .get("spectral_transform")
        .cloned()
        .unwrap_or_else(|| {
            serde_json::json!(if gpu {
                "shift_invert"
            } else if cpu_schur {
                "shift_invert"
            } else {
                "shift_invert"
            })
        });
    let spectral_pencil_kind = diagnostics
        .get("spectral_pencil_kind")
        .cloned()
        .unwrap_or_else(|| serde_json::json!("real_frequency_rotated"));
    let target_representation = diagnostics
        .get("target_representation")
        .cloned()
        .unwrap_or_else(|| serde_json::json!("tau=omega_target"));
    let target_tau_rad_s = diagnostics
        .get("target_tau_rad_s")
        .and_then(|value| value.as_f64())
        .filter(|value| value.is_finite() && *value >= 0.0)
        .unwrap_or(target_omega);
    let linear_control_d2h_transfer_count = gpu_attestation
        .map(|value| value.hot_loop_scalar_telemetry_syncs)
        .or_else(|| {
            diagnostics_number(diagnostics, "linear_control_d2h_transfer_count")
                .map(|value| value.max(0.0) as u64)
        })
        .unwrap_or(0);
    let setup_h2d_transfer_count = gpu_attestation
        .map(|value| value.setup_h2d_count)
        .or_else(|| {
            diagnostics_number(diagnostics, "setup_h2d_transfer_count")
                .or_else(|| diagnostics_number(diagnostics, "setup_h2d_block_transfers"))
                .map(|value| value.max(0.0) as u64)
        })
        .unwrap_or(0);
    let final_d2h_transfer_count = gpu_attestation
        .map(|value| value.export_d2h_count)
        .or_else(|| {
            diagnostics_number(diagnostics, "final_d2h_transfer_count")
                .or_else(|| diagnostics_number(diagnostics, "final_d2h_vector_transfers"))
                .map(|value| value.max(0.0) as u64)
        })
        .unwrap_or(0);
    diagnostics.insert(
        "physics_contract_version".to_string(),
        serde_json::json!("micromagnetics_frequency_domain_v5"),
    );
    diagnostics.insert(
        "operator_dictionary_version".to_string(),
        serde_json::json!("FrequencyOperatorDictionary.v1"),
    );
    diagnostics.insert(
        "implementation_state".to_string(),
        serde_json::json!("executable"),
    );
    diagnostics.insert(
        "validation_state".to_string(),
        serde_json::json!("unvalidated"),
    );
    diagnostics.insert(
        "execution_lane".to_string(),
        serde_json::json!(if gpu {
            "production_gpu"
        } else {
            "production_cpu"
        }),
    );
    diagnostics.insert(
        "production_periodic_airbox_claim".to_string(),
        serde_json::json!(contract.production_periodic_airbox_claim),
    );
    diagnostics.insert(
        "validated_scope".to_string(),
        contract
            .validated_scope
            .map_or(serde_json::Value::Null, |value| serde_json::json!(value)),
    );
    let magnetostatic_bc = contract.magnetostatic_bc;
    diagnostics.insert(
        "requested_execution".to_string(),
        serde_json::json!({
            "backend": "fem",
            "device": requested_device,
            "precision": "double",
            "execution_mode": "strict",
            "study_product": "modal_eigen",
            "solver_method": if gpu || !cpu_schur {
                "shift_invert"
            } else {
                "targeted_spectrum"
            },
            "preconditioner": if gpu { "shifted_schur_device" } else { "lu" },
            "include_demag": plan.enable_demag && plan.operator.include_demag,
            "magnetostatic_bc": magnetostatic_bc,
        }),
    );
    diagnostics.insert(
        "resolved_execution".to_string(),
        serde_json::json!({
            "backend": "fem",
            "device": requested_device,
            "precision": "double",
            "engine": engine,
            "implementation_id": adapter,
            "solver_library": solver_library,
            "operator_residency": if gpu { "device" } else { "host" },
            "vector_residency": if gpu { "device" } else { "host" },
            "krylov_residency": if gpu { "device" } else { "host" },
            "preconditioner_residency": if gpu { "device" } else { "host" },
            "fallback_used": fallback_used,
            "fallback_reason": fallback_reason,
            "status": status,
        }),
    );
    diagnostics.insert(
        "boundary_gauge".to_string(),
        serde_json::json!({
            "magnetostatic_bc": magnetostatic_bc,
            "outer_boundary_kind": outer_boundary_kind,
            "robin_beta": robin_beta,
            "robin_beta_unit": "1/m",
            "gauge_policy": gauge_policy,
            "gauge_reason": gauge_reason,
            "eta_row_present": gauge_policy == "mean_zero_augmented",
        }),
    );
    diagnostics.insert(
        "spectral".to_string(),
        serde_json::json!({
            "spectral_transform": spectral_transform,
            "spectral_pencil_kind": spectral_pencil_kind,
            "spectral_scalar_mode": if cudss { "complex" } else { "real_split" },
            "target_representation": target_representation,
            "tau_rad_per_s": target_tau_rad_s,
        }),
    );
    let backend_reported_residual =
        diagnostics_number(diagnostics, "slepc_reported_backward_error")
            .or_else(|| diagnostics_number(diagnostics, "last_residual_relative"))
            .filter(|value| value.is_finite() && *value >= 0.0);
    diagnostics.insert(
        "block_residuals".to_string(),
        serde_json::json!({
            "eps_q": eps_q,
            "eps_phi": eps_phi,
            "eps_gauge": eps_gauge,
            "eps_full": eps_full,
            "backend_reported_residual": backend_reported_residual,
            "certification_tolerance": certification_tolerance,
            "certified": eps_full.is_some_and(|value| value <= certification_tolerance),
        }),
    );
    diagnostics.insert(
        "device_transfer_audit".to_string(),
        serde_json::json!({
            "setup_h2d_transfer_count": setup_h2d_transfer_count,
            "final_d2h_transfer_count": final_d2h_transfer_count,
            "hot_loop_h2d_bytes": gpu_attestation.map(|value| value.hot_loop_computational_h2d_bytes),
            "hot_loop_d2h_bytes": gpu_attestation.map(|value| value.hot_loop_computational_d2h_bytes),
            "hot_loop_host_sync_count": linear_control_d2h_transfer_count,
            "control_scalar_d2h_bytes": gpu_attestation.map(|value| value.hot_loop_scalar_telemetry_d2h_bytes),
            "device_resident_claim": gpu_attestation.map(|value| value.device_residency_verified).unwrap_or(false),
        }),
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{native_poisson_airbox_execution_contract, require_poisson_airbox_gpu_operator};
    use crate::fem::eigen_tests::{
        bounded_floquet_gpu_execution_plan, bounded_open_airbox_k0_execution_plan,
    };

    #[test]
    fn bdmm_gamma_uses_the_certified_schur_lane_and_preserves_explicit_rejections() {
        let native = serde_json::json!({
            "solver_adapter":"k0_poisson_airbox_cpu_schur_slepc",
            "execution_lane":"production_cpu", "demag_kind":"periodic_airbox_k0",
            "assembly_kind":"mfem_weak_form_shared_domain", "status":"ok",
            "production_implication":true, "validation_only":false,
            "solve_succeeded":true, "full_residual_certified":true,
        });
        let mut verified = native.clone();
        super::bind_periodic_schur_availability(verified.as_object_mut().unwrap());
        assert_eq!(verified["production_solver_available"], true);
        assert_eq!(verified["production_native_solver_available"], true);
        for key in ["production_implication", "validation_only", "full_residual_certified",
                    "solve_succeeded", "assembly_kind", "solver_adapter", "demag_kind"] {
            let mut missing = native.clone();
            let fields = missing.as_object_mut().unwrap();
            fields.remove(key);
            super::bind_periodic_schur_availability(fields);
            assert!(!fields.contains_key("production_solver_available"), "{key}");
        }
        let mut rejected = native;
        rejected["production_solver_available"] = serde_json::json!(false);
        super::bind_periodic_schur_availability(rejected.as_object_mut().unwrap());
        assert_eq!(rejected["production_solver_available"], false);
    }

    #[test]
    fn native_open_airbox_gpu_contract_never_makes_periodic_validation_claim() {
        let plan = bounded_open_airbox_k0_execution_plan();
        for adapter in [
            "k0_poisson_airbox_gpu_petsc_slepc",
            "k0_poisson_airbox_gpu_augmented_cudss",
        ] {
            let contract = native_poisson_airbox_execution_contract(&plan, adapter, true)
                .expect("GPU adapter should bind the open-airbox K0 result");
            assert_eq!(contract.magnetostatic_bc, "open_airbox_k0");
            assert!(!contract.production_periodic_airbox_claim);
            assert_eq!(contract.validated_scope, None);
        }
        assert!(native_poisson_airbox_execution_contract(
            &plan,
            "k0_poisson_airbox_gpu_modal_device_krylov",
            true,
        )
        .is_err());
    }

    #[test]
    fn native_floquet_gpu_contract_keeps_signed_k_lane_unqualified() {
        let plan = bounded_floquet_gpu_execution_plan();
        let contract = native_poisson_airbox_execution_contract(
            &plan,
            "floquet_airbox_gpu_augmented_cudss",
            true,
        )
        .expect("bounded nonzero-k Floquet cuDSS adapter should bind to its plan");
        assert_eq!(contract.magnetostatic_bc, "floquet_airbox");
        assert!(!contract.production_periodic_airbox_claim);
        assert_eq!(contract.validated_scope, None);

        // O-2: GPU Floquet cuDSS admits FrequencyWindow; Lowest remains rejected.
        let mut window_plan = plan.clone();
        window_plan.target = fullmag_ir::EigenTargetIR::FrequencyWindow {
            frequency_min_hz: 1.0e8,
            frequency_max_hz: 5.0e9,
        };
        assert!(native_poisson_airbox_execution_contract(
            &window_plan,
            "floquet_airbox_gpu_augmented_cudss",
            true,
        )
        .is_ok());

        let mut lowest_plan = plan.clone();
        lowest_plan.target = fullmag_ir::EigenTargetIR::Lowest;
        assert!(native_poisson_airbox_execution_contract(
            &lowest_plan,
            "floquet_airbox_gpu_augmented_cudss",
            true,
        )
        .is_err());
        assert!(native_poisson_airbox_execution_contract(
            &plan,
            "floquet_airbox_gpu_augmented_cudss",
            false,
        )
        .is_err());
    }

    #[test]
    fn unattested_gpu_floquet_is_allowed_only_for_an_interrupted_result() {
        assert!(require_poisson_airbox_gpu_operator(
            "floquet_airbox_gpu_augmented_cudss",
            None,
            true,
        )
        .is_ok());
        assert!(require_poisson_airbox_gpu_operator(
            "floquet_airbox_gpu_augmented_cudss",
            None,
            false,
        )
        .is_err());
        assert!(require_poisson_airbox_gpu_operator(
            "k0_poisson_airbox_gpu_augmented_cudss",
            None,
            true,
        )
        .is_err());
    }
}
