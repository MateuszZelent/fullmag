#![allow(unused_imports)]

use super::eigen_capability::*;
use super::eigen_certificate::*;
use super::eigen_constants::*;
use super::eigen_digest::*;
use super::eigen_equilibrium::*;
use super::eigen_equilibrium_contract::*;
use super::eigen_execution::*;
use super::eigen_execution_resolution::*;
use super::eigen_math::*;
use super::eigen_native_result::*;
use super::eigen_native_window::*;
use super::eigen_operator::*;
use super::eigen_output::*;
use super::eigen_policy::*;
use super::eigen_progress::*;
use super::eigen_projection::*;
use super::eigen_reduction::*;
use super::eigen_shared_domain::*;
use super::eigen_shared_domain_geometry::*;
use super::eigen_solve::*;
use super::eigen_sweep::*;
use super::eigen_types::*;
use crate::eigen::assembly_scalar::AssembledScalarOperator;
use crate::native_fem;
use crate::types::{
    AuxiliaryArtifact, ExecutedRun, RunError, RunResult, RunStatus, StageFemMeshIdentity,
    StepAction, StepStats,
};
use crate::ExecutionProvenance;
use fullmag_engine::fem::{FemLlgProblem, MeshTopology};
use fullmag_engine::fem_sparse::{lobpcg_generalized_with_progress, CsrMatrix};
use fullmag_engine::periodic::constraints::PeriodicDofMap;
use fullmag_engine::{
    sub, EffectiveFieldObservables, EffectiveFieldTerms, LlgConfig, MaterialParameters,
    TimeIntegrator, Vector3, MU0,
};
use fullmag_ir::{
    EigenDampingPolicyIR, EigenNormalizationIR, EquilibriumSourceIR, FemEigenPlanIR, KPointIR,
    KSamplingIR, OutputIR, SampleSelectorIR, SpinWaveBoundaryConditionIR, SpinWaveBoundaryKindIR,
};
use nalgebra::{DMatrix, DVector, SymmetricEigen};
use num_complex::Complex64;
use sha2::{Digest, Sha256};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::time::{Duration, Instant};

fn frozen_v2_record_fixture() -> AcceptedFemRelaxStageHandoffV2Record {
    let completion = fullmag_ir::StageCompletionIR {
        status: "completed".to_string(),
        converged: true,
        reason: Some(fullmag_ir::StageStopReason::Torque),
        metric: Some(fullmag_ir::StageMetricKind::MaxTorqueApm),
        metric_name: Some("max_torque_apm".to_string()),
        metric_value: Some(1.0),
        threshold: Some(2.0),
    };
    AcceptedFemRelaxStageHandoffV2Record {
        schema_version: ACCEPTED_FEM_RELAX_STAGE_HANDOFF_V2.to_string(),
        source_run_id: "run-relax".to_string(),
        source_stage_id: "stage-000".to_string(),
        source_stage_kind: "flat_relax".to_string(),
        stage_fem_mesh_generation_id: format!("sha256:{}", "1".repeat(64)),
        source_mesh_topology_sha256: format!("sha256:{}", "2".repeat(64)),
        node_count: 4,
        indexing_sha256: format!("sha256:{}", "3".repeat(64)),
        part_registry_sha256: format!("sha256:{}", "4".repeat(64)),
        completion_sha256: format!("sha256:{}", "5".repeat(64)),
        completion,
        acceptance: AcceptedEquilibriumCriterion {
            criterion: "torque".to_string(),
            metric_kind: fullmag_ir::StageMetricKind::MaxTorqueApm,
            metric_value: 1.0,
            threshold: 2.0,
            unit: "A/m".to_string(),
            status: "completed".to_string(),
            converged: true,
            stop_reason: fullmag_ir::StageStopReason::Torque,
            forced: false,
        },
        equilibrium_content_sha256: format!("sha256:{}", "6".repeat(64)),
        content_sha256: String::new(),
    }
}

#[test]
fn accepted_relax_stage_handoff_v2_hash_is_frozen_golden() {
    let record = frozen_v2_record_fixture();

    assert_eq!(
        relax_stage_handoff_v2_content_sha256(&record).unwrap(),
        "sha256:b50d79726a4593164767a289f05fb1ffa45c74b43add44324873da35fd82bc08"
    );
}

#[test]
fn accepted_relax_stage_handoff_v2_rejects_extended_payload() {
    let mut value = serde_json::to_value(frozen_v2_record_fixture()).unwrap();
    value.as_object_mut().unwrap().insert(
        "certified_fields_content_sha256".to_string(),
        serde_json::json!(format!("sha256:{}", "7".repeat(64))),
    );

    let error = serde_json::from_value::<AcceptedFemRelaxStageHandoffV2Record>(value)
        .expect_err("frozen v2 must reject fields introduced by v3");
    assert!(error.to_string().contains("unknown field"));
}

#[test]
fn accepted_relax_stage_handoff_v3_hash_uses_a_distinct_namespace_and_binds_source_signatures() {
    let baseline = AcceptedFemRelaxStageHandoffV3HashPreimage {
        schema_version: ACCEPTED_FEM_RELAX_STAGE_HANDOFF_V3.to_string(),
        legacy_v2_content_sha256: format!("sha256:{}", "1".repeat(64)),
        acceptance_certificate_sha256: format!("sha256:{}", "2".repeat(64)),
        certified_fields_content_sha256: format!("sha256:{}", "3".repeat(64)),
        equilibrium_material_signature: format!("sha256:{}", "4".repeat(64)),
        equilibrium_static_physics_signature: format!("sha256:{}", "5".repeat(64)),
        equilibrium_boundary_signature: format!("sha256:{}", "6".repeat(64)),
    };
    let baseline_digest = relax_stage_handoff_v3_content_sha256(&baseline).unwrap();

    let mut changed = baseline.clone();
    changed.equilibrium_boundary_signature = format!("sha256:{}", "7".repeat(64));
    assert_ne!(
        baseline_digest,
        relax_stage_handoff_v3_content_sha256(&changed).unwrap()
    );
    assert_ne!(
        baseline_digest,
        relax_stage_handoff_v2_content_sha256(&frozen_v2_record_fixture()).unwrap(),
        "v2 and v3 must never share a hash namespace"
    );
}

#[test]
fn equilibrium_and_modal_identity_signatures_are_separated_by_semantics() {
    use crate::fem::equilibrium_identity::{
        EquilibriumIdentitySignaturesV1, ModalIdentitySignaturesV1,
    };

    let plan = minimal_native_modal_plan();
    let source = EquilibriumIdentitySignaturesV1::from_eigen_plan(&plan).unwrap();
    let modal = ModalIdentitySignaturesV1::from_eigen_plan(&plan).unwrap();

    let mut operator_changed = plan.clone();
    operator_changed.operator.kind = fullmag_ir::EigenOperatorIR::Full2x2;
    assert_eq!(
        source,
        EquilibriumIdentitySignaturesV1::from_eigen_plan(&operator_changed).unwrap(),
        "modal operator fields must not contaminate source equilibrium identity"
    );
    assert_ne!(
        modal.modal_operator_signature,
        ModalIdentitySignaturesV1::from_eigen_plan(&operator_changed)
            .unwrap()
            .modal_operator_signature
    );

    let mut dynamic_boundary_changed = plan.clone();
    dynamic_boundary_changed.spin_wave_bc =
        SpinWaveBoundaryConditionIR::Config(fullmag_ir::SpinWaveBoundaryConfigIR {
            kind: SpinWaveBoundaryKindIR::Pinned,
            boundary_pair_id: None,
            pair_ids: Vec::new(),
            phase_convention: fullmag_ir::PhaseConventionIR::default(),
            surface_anisotropy_ks: None,
            surface_anisotropy_axis: None,
        });
    assert_eq!(
        source,
        EquilibriumIdentitySignaturesV1::from_eigen_plan(&dynamic_boundary_changed).unwrap(),
        "dynamic spin-wave BC must not contaminate source boundary identity"
    );
    assert_ne!(
        modal.modal_dynamic_boundary_signature,
        ModalIdentitySignaturesV1::from_eigen_plan(&dynamic_boundary_changed)
            .unwrap()
            .modal_dynamic_boundary_signature
    );
}

#[test]
fn equilibrium_and_modal_preimages_replay_all_identity_families() {
    use crate::fem::equilibrium_identity::{
        EquilibriumIdentitySignaturesV1, ModalIdentitySignaturesV1,
    };
    use sha2::{Digest, Sha256};

    let plan = minimal_native_modal_plan();
    let source = EquilibriumIdentitySignaturesV1::from_eigen_plan(&plan).unwrap();
    let modal = ModalIdentitySignaturesV1::from_eigen_plan(&plan).unwrap();
    let families = [
        ("EquilibriumMaterialSignaturePreimage.v1", &source.equilibrium_material_preimage_json,
         &source.equilibrium_material_signature),
        ("EquilibriumStaticPhysicsSignaturePreimage.v1", &source.equilibrium_static_physics_preimage_json,
         &source.equilibrium_static_physics_signature),
        ("EquilibriumBoundarySignaturePreimage.v1", &source.equilibrium_boundary_preimage_json,
         &source.equilibrium_boundary_signature),
        ("ModalOperatorSignaturePreimage.v1", &modal.modal_operator_preimage_json,
         &modal.modal_operator_signature),
        ("ModalDynamicBoundarySignaturePreimage.v1", &modal.modal_dynamic_boundary_preimage_json,
         &modal.modal_dynamic_boundary_signature),
    ];
    for (namespace, preimage, recorded_digest) in families {
        let decoded: serde_json::Value = serde_json::from_str(preimage).unwrap();
        assert_eq!(decoded["schema_version"], namespace);
        let replay = |bytes: &[u8]| {
            let mut hash = Sha256::new();
            hash.update(namespace.as_bytes());
            hash.update([0]);
            hash.update((bytes.len() as u64).to_le_bytes());
            hash.update(bytes);
            format!("sha256:{:x}", hash.finalize())
        };
        assert_eq!(*recorded_digest, replay(preimage.as_bytes()));
        assert_ne!(*recorded_digest, replay(format!("{preimage} ").as_bytes()),
                   "all identity families must bind the exact serialized bytes");
    }
}

#[test]
fn equilibrium_identity_signatures_mutate_only_in_the_owning_source_family() {
    use crate::fem::equilibrium_identity::EquilibriumIdentitySignaturesV1;

    let plan = minimal_native_modal_plan();
    let baseline = EquilibriumIdentitySignaturesV1::from_eigen_plan(&plan).unwrap();

    let mut material_changed = plan.clone();
    material_changed.material.saturation_magnetisation += 1.0;
    let material = EquilibriumIdentitySignaturesV1::from_eigen_plan(&material_changed).unwrap();
    assert_ne!(
        baseline.equilibrium_material_signature,
        material.equilibrium_material_signature
    );
    assert_eq!(
        baseline.equilibrium_static_physics_signature,
        material.equilibrium_static_physics_signature
    );
    assert_eq!(
        baseline.equilibrium_boundary_signature,
        material.equilibrium_boundary_signature
    );

    let mut physics_changed = plan.clone();
    physics_changed.external_field = Some([1.0, 2.0, 3.0]);
    let physics = EquilibriumIdentitySignaturesV1::from_eigen_plan(&physics_changed).unwrap();
    assert_eq!(
        baseline.equilibrium_material_signature,
        physics.equilibrium_material_signature
    );
    assert_ne!(
        baseline.equilibrium_static_physics_signature,
        physics.equilibrium_static_physics_signature
    );
    assert_eq!(
        baseline.equilibrium_boundary_signature,
        physics.equilibrium_boundary_signature
    );

    let mut boundary_changed = plan;
    boundary_changed.air_box_config = Some(fullmag_ir::AirBoxConfigIR {
        factor: 3.0,
        grading: 1.4,
        boundary_marker: 99,
        bc_kind: Some("robin".to_string()),
        robin_beta_mode: Some("dipole".to_string()),
        robin_beta_factor: Some(2.0),
        shape: Some("bbox".to_string()),
        factor_source: Some("user".to_string()),
        boundary_marker_source: Some("user_policy".to_string()),
    });
    let boundary = EquilibriumIdentitySignaturesV1::from_eigen_plan(&boundary_changed).unwrap();
    assert_eq!(
        baseline.equilibrium_material_signature,
        boundary.equilibrium_material_signature
    );
    assert_eq!(
        baseline.equilibrium_static_physics_signature,
        boundary.equilibrium_static_physics_signature
    );
    assert_ne!(
        baseline.equilibrium_boundary_signature,
        boundary.equilibrium_boundary_signature
    );
}

#[test]
fn equilibrium_identity_separates_static_material_from_raw_modal_material_provenance() {
    use crate::fem::equilibrium_identity::EquilibriumIdentitySignaturesV1;

    let modal_plan = minimal_native_modal_plan();
    let source_plan = relax_source_plan_from_eigen(&modal_plan);
    let mut damping_variant = source_plan.clone();
    damping_variant.material.damping = 0.5;

    let baseline = EquilibriumIdentitySignaturesV1::from_relax_plan(&source_plan).unwrap();
    let variant = EquilibriumIdentitySignaturesV1::from_relax_plan(&damping_variant).unwrap();
    assert_eq!(
        baseline.equilibrium_material_signature,
        variant.equilibrium_material_signature,
        "damping is dynamic and must not change the equilibrium material identity"
    );
    let baseline_raw = shared_domain_content_digest("material_signature", &source_plan.material)
        .unwrap();
    let variant_raw =
        shared_domain_content_digest("material_signature", &damping_variant.material).unwrap();
    assert_ne!(
        baseline_raw, variant_raw,
        "raw material provenance must retain the producer/consumer damping distinction"
    );
}

#[test]
fn equilibrium_uniaxial_identity_binds_signed_ku_and_canonical_rank_one_axis() {
    use crate::fem::equilibrium_identity::EquilibriumIdentitySignaturesV1;
    let mut plan = minimal_native_modal_plan();
    let baseline = EquilibriumIdentitySignaturesV1::from_eigen_plan(&plan).unwrap();
    assert_eq!(baseline, EquilibriumIdentitySignaturesV1::from_relax_plan(
        &relax_source_plan_from_eigen(&plan)).unwrap());
    plan.material.uniaxial_anisotropy = Some(1000.0);
    let ku = EquilibriumIdentitySignaturesV1::from_eigen_plan(&plan).unwrap();
    assert_eq!(ku, EquilibriumIdentitySignaturesV1::from_relax_plan(
        &relax_source_plan_from_eigen(&plan)).unwrap());
    assert_ne!(baseline.equilibrium_material_signature, ku.equilibrium_material_signature);
    assert_eq!(baseline.equilibrium_static_physics_signature, ku.equilibrium_static_physics_signature);
    for axis in [[0.0, 0.0, 2.0], [-0.0, 0.0, -4.0], [0.0, 0.0, f64::MAX]] {
        plan.material.anisotropy_axis = Some(axis);
        assert_eq!(ku, EquilibriumIdentitySignaturesV1::from_eigen_plan(&plan).unwrap());
        assert_eq!(ku, EquilibriumIdentitySignaturesV1::from_relax_plan(
            &relax_source_plan_from_eigen(&plan)).unwrap());
    }
    plan.material.anisotropy_axis = Some([1.0, 0.0, 0.0]);
    assert_ne!(ku.equilibrium_material_signature,
        EquilibriumIdentitySignaturesV1::from_eigen_plan(&plan).unwrap().equilibrium_material_signature);
    plan.material.anisotropy_axis = None;
    plan.material.uniaxial_anisotropy = Some(-1000.0);
    assert_ne!(ku.equilibrium_material_signature,
        EquilibriumIdentitySignaturesV1::from_eigen_plan(&plan).unwrap().equilibrium_material_signature);
    for axis in [[0.0; 3], [f64::NAN, 0.0, 1.0], [f64::INFINITY, 0.0, 1.0]] {
        plan.material.anisotropy_axis = Some(axis);
        assert!(EquilibriumIdentitySignaturesV1::from_eigen_plan(&plan).is_err());
    }
    plan.material.anisotropy_axis = None;
    plan.material.ms_field = Some(vec![800_000.0]);
    let spatial_ku = EquilibriumIdentitySignaturesV1::from_eigen_plan(&plan).unwrap();
    assert_eq!(
        spatial_ku,
        EquilibriumIdentitySignaturesV1::from_relax_plan(&relax_source_plan_from_eigen(&plan))
            .unwrap(),
        "C-2 spatial Ms + Ku1 must emit matching V3 relax/eigen signatures"
    );
    assert_ne!(
        ku.equilibrium_material_signature,
        spatial_ku.equilibrium_material_signature
    );
    plan.material.ms_field = None;
    plan.material.uniaxial_anisotropy_k2 = Some(1.0);
    let ku2_sig = EquilibriumIdentitySignaturesV1::from_eigen_plan(&plan).unwrap();
    assert_eq!(
        ku2_sig,
        EquilibriumIdentitySignaturesV1::from_relax_plan(&relax_source_plan_from_eigen(&plan))
            .unwrap(),
        "C-2 Ku2 must emit matching V3 relax/eigen signatures"
    );
    assert_ne!(
        ku.equilibrium_material_signature,
        ku2_sig.equilibrium_material_signature
    );
}

#[test]
fn phase3_gpu_floquet_dynamic_demag_kpath_admits_without_floquet_unsupported_error() {
    let mut plan = bounded_floquet_dynamic_demag_execution_plan();
    plan.k_sampling = Some(KSamplingIR::Path {
        points: vec![
            fullmag_ir::KPointIR {
                label: Some("G".to_string()),
                k_vector: [0.0, 0.0, 0.0],
            },
            fullmag_ir::KPointIR {
                label: Some("X".to_string()),
                k_vector: [1.0e6, 0.0, 0.0],
            },
        ],
        samples_per_segment: vec![2],
        closed: false,
    });
    let resolution = fullmag_ir::FemEigenExecutionResolutionIR {
        requested_device: fullmag_ir::ExecutionDevice::Gpu,
        resolved_device: fullmag_ir::ExecutionDevice::Gpu,
        requested_precision: fullmag_ir::ExecutionPrecision::Double,
        resolved_precision: fullmag_ir::ExecutionPrecision::Double,
        requested_engine: fullmag_ir::FemEigenEngineIR::Auto,
        resolved_engine: fullmag_ir::FemEigenEngineIR::GpuModalDeviceKrylov,
        selection_reason: "fem_eigen.floquet_airbox_dynamic_demag.explicit_gpu".to_string(),
        fallback_used: false,
        fallback_reason: None,
    };
    let execution =
        crate::fem::eigen_execution_resolution::resolve_fem_eigen_execution_resolution(
            &plan,
            Some(&resolution),
        )
        .expect("GPU Floquet dynamic-demag KPath resolution must be accepted")
        .expect("resolved execution must be present");
    let err = crate::fem::eigen_path::execute_fem_eigen_path_with_producer_identity_and_parallel_policy(
        execution,
        &plan,
        &[OutputIR::EigenSpectrum {
            quantity: "eigenfrequency".to_string(),
            scope: None,
            fourier_projection: None,
        }],
        None,
        None,
        None,
        &fullmag_ir::ParallelExecutionPolicyIR::default(),
        None,
    )
    .expect_err("without a certified relax handoff the path stops later, not at Floquet demag guard");
    assert!(
        !err.message.contains("dynamic demag for Floquet periodic FEM requires"),
        "GPU Floquet dynamic-demag KPath must not be rejected by FLOQUET_DYNAMIC_DEMAG_UNSUPPORTED, got: {}",
        err.message
    );
}

#[test]
fn phase3_certified_equilibrium_fields_bind_c2_cubic_and_dmi_channels_and_preserve_v1_v2() {
    let n = 3;
    let h_ex = vec![[100.0, 0.0, 0.0]; n];
    let h_demag = vec![[-25.0, 5.0, 0.0]; n];
    let h_ext = vec![[50.0, 0.0, 0.0]; n];
    let h_ani = vec![[0.0, 0.0, 300.0]; n];
    let h_cubic = vec![[12.0, -4.0, 8.0]; n];
    let h_dmi = vec![[3.5, -2.5, 1.0]; n];
    let h_bulk = vec![[-1.5, 6.0, -2.0]; n];
    let h_eff = (0..n)
        .map(|i| {
            [
                h_ex[i][0] + h_demag[i][0] + h_ani[i][0] + h_dmi[i][0] + h_cubic[i][0] + h_ext[i][0] + h_bulk[i][0],
                h_ex[i][1] + h_demag[i][1] + h_ani[i][1] + h_dmi[i][1] + h_cubic[i][1] + h_ext[i][1] + h_bulk[i][1],
                h_ex[i][2] + h_demag[i][2] + h_ani[i][2] + h_dmi[i][2] + h_cubic[i][2] + h_ext[i][2] + h_bulk[i][2],
            ]
        })
        .collect::<Vec<_>>();
    let fields = crate::types::CertifiedFemEquilibriumFields::from_component_fields(
        h_ex,
        h_demag,
        h_ext,
        Some(h_ani),
        Some(h_cubic),
        Some(h_dmi),
        Some(h_bulk),
        h_eff,
        vec![0.0; n],
    )
    .expect("C-2 component fields must construct");
    crate::fem::eigen_equilibrium_contract::validate_certified_equilibrium_fields(&fields, n)
        .expect("C-2 certified fields must pass decomposition and digest checks");

    let mut tampered = fields.clone();
    tampered.h_eff_a_per_m[0][0] += 1.0;
    tampered.content_sha256 = crate::types::certified_equilibrium_fields_sha256(&tampered);
    assert!(
        crate::fem::eigen_equilibrium_contract::validate_certified_equilibrium_fields(&tampered, n)
            .is_err(),
        "tampered H_eff must fail C-2 field decomposition validation"
    );

    // Ku2 without Ku1 must select the V2 artifact path so H_ANI is published.
    let mut ku2_only = fullmag_ir::MaterialIR::default();
    ku2_only.uniaxial_anisotropy = None;
    ku2_only.uniaxial_anisotropy_k2 = Some(25_000.0);
    assert_eq!(
        crate::types::CertifiedFemEquilibriumFields::accepted_artifact_path_for_material(&ku2_only),
        "equilibrium/accepted_fem_equilibrium_fields.v2.json"
    );
}

#[test]
fn phase3_cached_cpu_thread_pool_provides_large_stack_headroom() {
    let checksum = crate::with_cpu_parallelism(1, || {
        // Allocate a 4 MiB stack buffer inside the Rayon worker thread; this
        // would deterministically SIGSEGV on Rayon's default 2 MiB stack.
        let mut buf = [0u8; 4 * 1024 * 1024];
        buf[0] = 42;
        buf[buf.len() - 1] = 99;
        Ok(buf[0] as usize + buf[buf.len() - 1] as usize)
    })
    .expect("16 MiB Rayon pool must handle >2 MiB stack frames cleanly");
    assert_eq!(checksum, 141);
}

#[test]
fn phase3_spatial_graded_ms_and_aex_relax_and_eigen_signatures_match() {
    use crate::fem::equilibrium_identity::EquilibriumIdentitySignaturesV1;
    let mut eigen_ir = fullmag_ir::ProblemIR::bootstrap_example();
    let base_dynamics = eigen_ir.study.dynamics().clone();
    let base_sampling = eigen_ir.study.sampling().clone();
    eigen_ir.backend_policy.requested_backend = fullmag_ir::BackendTarget::Fem;
    eigen_ir.backend_policy.execution_precision = fullmag_ir::ExecutionPrecision::Double;
    eigen_ir.backend_policy.discretization_hints = Some(fullmag_ir::DiscretizationHintsIR {
        fdm: None,
        fem: Some(fullmag_ir::FemHintsIR {
            p2_formulation: None,
            geometry_order: None,
            gpu_bb_preconditioner: None,
            order: 1,
            hmax: 2e-9,
            mesh: Some("meshes/unit_tet.msh".to_string()),
            demag_solver_policy: None,
        }),
        hybrid: None,
    });
    let mesh = fullmag_ir::MeshIR {
        quadratic_geometry: None,
        mesh_name: "strip_graded_open".to_string(),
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
        facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![
            [4, 5, 6],
            [4, 5, 7],
            [4, 6, 7],
            [5, 6, 7],
            [0, 1, 2],
            [0, 1, 3],
            [0, 2, 3],
            [1, 2, 3],
        ]),
        boundary_markers: vec![1, 1, 1, 1, 2, 2, 2, 2],
        periodic_boundary_pairs: Vec::new(),
        periodic_node_pairs: Vec::new(),
        per_domain_quality: std::collections::HashMap::new(),
    };
    eigen_ir.geometry_assets = Some(fullmag_ir::GeometryAssetsIR {
        fdm_grid_assets: Vec::new(),
        fem_mesh_assets: Vec::new(),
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
    eigen_ir.energy_terms = vec![
        fullmag_ir::EnergyTermIR::Exchange,
        fullmag_ir::EnergyTermIR::Demag {
            realization: fullmag_ir::RequestedFemDemagIR::Auto,
        },
    ];
    eigen_ir.material_parameter_fields = vec![
        fullmag_ir::MaterialParameterAssignmentIR {
            assignment_id: "graded_ms".to_string(),
            owner_object: "strip".to_string(),
            region_id: None,
            parameter: fullmag_ir::MaterialParameterNameIR::Ms,
            value: fullmag_ir::MaterialParameterFieldIR::Linear {
                base: 800_000.0,
                gradient: [60_000.0, 0.0, 0.0],
                frame: fullmag_ir::RegionFrameIR::World,
                unit: Some("A/m".to_string()),
            },
            priority: 10,
            conflict_policy: fullmag_ir::RegionConflictPolicyIR::Error,
        },
        fullmag_ir::MaterialParameterAssignmentIR {
            assignment_id: "graded_aex".to_string(),
            owner_object: "strip".to_string(),
            region_id: None,
            parameter: fullmag_ir::MaterialParameterNameIR::Aex,
            value: fullmag_ir::MaterialParameterFieldIR::Linear {
                base: 1.3e-11,
                gradient: [3.0e-12, 0.0, 0.0],
                frame: fullmag_ir::RegionFrameIR::World,
                unit: Some("J/m".to_string()),
            },
            priority: 10,
            conflict_policy: fullmag_ir::RegionConflictPolicyIR::Error,
        },
        fullmag_ir::MaterialParameterAssignmentIR {
            assignment_id: "graded_alpha".to_string(),
            owner_object: "strip".to_string(),
            region_id: None,
            parameter: fullmag_ir::MaterialParameterNameIR::Alpha,
            value: fullmag_ir::MaterialParameterFieldIR::Linear {
                base: 0.02,
                gradient: [0.01, 0.0, 0.0],
                frame: fullmag_ir::RegionFrameIR::World,
                unit: None,
            },
            priority: 10,
            conflict_policy: fullmag_ir::RegionConflictPolicyIR::Error,
        },
    ];
    eigen_ir.study = fullmag_ir::StudyIR::Eigenmodes {
        dynamics: base_dynamics,
        operator: fullmag_ir::EigenOperatorConfigIR {
            kind: fullmag_ir::EigenOperatorIR::Full2x2,
            include_demag: true,
        },
        count: 4,
        target: fullmag_ir::EigenTargetIR::FrequencyWindow {
            frequency_min_hz: 0.1e9,
            frequency_max_hz: 20.0e9,
        },
        equilibrium: fullmag_ir::EquilibriumSourceIR::Provided,
        k_sampling: Some(fullmag_ir::KSamplingIR::Single {
            k_vector: [0.0, 0.0, 0.0],
        }),
        bias_field_sweep: None,
        normalization: fullmag_ir::EigenNormalizationIR::UnitL2,
        damping_policy: fullmag_ir::EigenDampingPolicyIR::Ignore,
        spin_wave_bc: fullmag_ir::SpinWaveBoundaryConditionIR::default(),
        magnetostatic_bc: fullmag_ir::MagnetostaticBoundaryConditionIR::OpenAirboxK0,
        mode_tracking: None,
        sampling: fullmag_ir::SamplingIR {
            table_autosave: None,
            stage_autosave: None,
            outputs: vec![fullmag_ir::OutputIR::EigenSpectrum {
                quantity: "eigenfrequency".to_string(),
                scope: None,
                fourier_projection: None,
            }],
        },
        include_mechanics: false,
        equilibrium_mechanics: None,
        mechanical_damping_policy: None,
    };

    let mut relax_ir = eigen_ir.clone();
    relax_ir.study = fullmag_ir::StudyIR::Relaxation {
        algorithm: fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb,
        dynamics: None,
        stop: fullmag_ir::RelaxStopIR {
            torque_tolerance_apm: Some(1.0e-3),
            energy_tolerance_j: None,
            max_steps: Some(10),
            max_relaxation_time_s: None,
        },
        sampling: base_sampling,
        mechanics: None,
    };

    let fullmag_ir::BackendPlanIR::Fem(relax_plan) =
        fullmag_plan::plan(&relax_ir).expect("graded relax plan").backend_plan
    else {
        panic!("expected Fem relax plan");
    };
    let fullmag_ir::BackendPlanIR::FemEigen(eigen_plan) =
        fullmag_plan::plan(&eigen_ir).expect("graded eigen plan").backend_plan
    else {
        panic!("expected FemEigen plan");
    };
    assert_eq!(eigen_plan.material.ms_field, relax_plan.material.ms_field);
    assert_eq!(eigen_plan.material.a_field, relax_plan.material.a_field);
    assert_eq!(
        eigen_plan.material.alpha_field,
        relax_plan.material.alpha_field
    );
    assert_eq!(
        eigen_plan.material.dind_field,
        relax_plan.material.dind_field
    );
    assert_eq!(
        eigen_plan.material.dbulk_field,
        relax_plan.material.dbulk_field
    );
    assert!(eigen_plan.material.ms_field.is_some());
    assert!(eigen_plan.material.a_field.is_some());
    assert!(eigen_plan.material.alpha_field.is_some());

    let relax_sig = EquilibriumIdentitySignaturesV1::from_relax_plan(&relax_plan)
        .expect("graded relax equilibrium identity");
    let eigen_sig = EquilibriumIdentitySignaturesV1::from_eigen_plan(&eigen_plan)
        .expect("graded eigen equilibrium identity");
    assert_eq!(
        relax_sig, eigen_sig,
        "graded spatial Ms/Aex relax and eigen plans must produce identical EquilibriumIdentitySignaturesV1"
    );
}

#[test]
fn phase3_exchange_term_digest_binds_spatial_ms_and_aex_fields() {
    let build_digest = |ms_field: Option<Vec<f64>>, a_field: Option<Vec<f64>>| {
        let mut plan = eight_magnetic_node_periodic_airbox_modal_plan();
        plan.material.ms_field = ms_field;
        plan.material.a_field = a_field;
        let topology = MeshTopology::from_ir(&plan.mesh).expect("periodic airbox mesh");
        let fixture = exact_producer_fixture_for_plan(plan.clone());
        let handoff = verified_exact_handoff_from_fixture(
            &fixture,
            fixture.producer_provenance.clone(),
            fixture.exact_artifacts.clone(),
        )
        .expect("verified handoff");
        let material = MaterialParameters::new(
            plan.material.saturation_magnetisation,
            plan.material.exchange_stiffness,
            plan.material.damping,
        )
        .expect("material");
        let dynamics = LlgConfig::new(plan.gyromagnetic_ratio, TimeIntegrator::RK23).expect("llg");
        let problem = FemLlgProblem::with_terms(
            topology.clone(),
            material,
            dynamics,
            EffectiveFieldTerms {
                exchange: plan.enable_exchange,
                ..EffectiveFieldTerms::default()
            },
        );
        let state = problem
            .new_state(handoff.equilibrium_magnetization.clone())
            .expect("state");
        let observables = problem.observe(&state).expect("observables");
        let linearization = build_shared_domain_linearization_state(
            &plan,
            &topology,
            &problem,
            None,
            Some(&handoff),
            &handoff.equilibrium_magnetization,
            &observables,
        )
        .expect("linearization");
        let payload = build_native_shared_domain_modal_problem(
            &plan,
            &topology,
            &handoff.equilibrium_magnetization,
            &observables,
            Some(&linearization),
            0,
        )
        .expect("native payload");
        (
            payload.exchange_term_digest.expect("exchange term digest"),
            payload.saturation_magnetisation_a_per_m,
            payload
                .interactions_extension
                .map(|ext| ext.exchange_stiffness_per_node_j_per_m)
                .unwrap_or_default(),
        )
    };

    let n = eight_magnetic_node_periodic_airbox_modal_plan()
        .mesh
        .nodes
        .len();
    let (uniform_digest, uniform_ms, uniform_a) = build_digest(None, None);
    assert!(uniform_ms.is_empty());
    assert!(uniform_a.is_empty());

    let ms_a = vec![780_000.0; n];
    let ms_b = vec![820_000.0; n];
    let a_a = vec![1.2e-11; n];
    let a_b = vec![1.5e-11; n];

    let (ms_only_digest, got_ms, _) = build_digest(Some(ms_a.clone()), None);
    assert_eq!(got_ms, ms_a);
    assert_ne!(
        uniform_digest, ms_only_digest,
        "exchange_term_digest must bind spatial ms_field"
    );

    let (a_only_digest, _, got_a) = build_digest(None, Some(a_a.clone()));
    assert_eq!(got_a, a_a);
    assert_ne!(
        uniform_digest, a_only_digest,
        "exchange_term_digest must bind spatial a_field"
    );

    let (both_a_digest, got_both_ms, got_both_a) =
        build_digest(Some(ms_a.clone()), Some(a_a.clone()));
    let (both_ms_changed, _, _) = build_digest(Some(ms_b), Some(a_a.clone()));
    let (both_a_changed, _, _) = build_digest(Some(ms_a.clone()), Some(a_b));
    assert_eq!(got_both_ms, ms_a);
    assert_eq!(got_both_a, a_a);
    assert_ne!(both_a_digest, both_ms_changed);
    assert_ne!(both_a_digest, both_a_changed);
}

#[test]
fn shared_domain_modal_payload_wires_consistent_static_exchange_flag() {
    let build_flags = |enable_exchange: bool, with_mtj: bool| -> (u32, String) {
        let mut plan = eight_magnetic_node_periodic_airbox_modal_plan();
        plan.enable_exchange = enable_exchange;
        let topology = MeshTopology::from_ir(&plan.mesh).expect("periodic airbox mesh");
        if with_mtj {
            let ms_elem = topology
                .magnetic_element_mask
                .iter()
                .map(|&is_mag| if is_mag { 800_000.0 } else { 0.0 })
                .collect();
            plan.mtj_interfaces = Some(fullmag_ir::ResolvedFemMtjInterfacesIR {
                interlayer_couplings: Vec::new(),
                exchange_bias_interfaces: Vec::new(),
                interfacial_anisotropies: Vec::new(),
                ms_element_field: Some(ms_elem),
                a_element_field: None,
                use_consistent_mass: Some(false),
                tunnel_transport: None,
            });
        }
        let fixture = exact_producer_fixture_for_plan(plan.clone());
        let handoff = verified_exact_handoff_from_fixture(
            &fixture,
            fixture.producer_provenance.clone(),
            fixture.exact_artifacts.clone(),
        )
        .expect("verified handoff");
        let material = MaterialParameters::new(
            plan.material.saturation_magnetisation,
            plan.material.exchange_stiffness,
            plan.material.damping,
        )
        .expect("material");
        let dynamics = LlgConfig::new(plan.gyromagnetic_ratio, TimeIntegrator::RK23).expect("llg");
        let problem = FemLlgProblem::with_terms(
            topology.clone(),
            material,
            dynamics,
            EffectiveFieldTerms {
                exchange: plan.enable_exchange,
                ..EffectiveFieldTerms::default()
            },
        );
        let state = problem
            .new_state(handoff.equilibrium_magnetization.clone())
            .expect("state");
        let observables = problem.observe(&state).expect("observables");
        let linearization = build_shared_domain_linearization_state(
            &plan,
            &topology,
            &problem,
            None,
            Some(&handoff),
            &handoff.equilibrium_magnetization,
            &observables,
        )
        .expect("linearization");
        let payload = build_native_shared_domain_modal_problem(
            &plan,
            &topology,
            &handoff.equilibrium_magnetization,
            &observables,
            Some(&linearization),
            0,
        )
        .expect("native payload");
        let flags = payload
            .interactions_extension
            .as_ref()
            .map_or(0, |ext| ext.flags);
        (flags, payload.operator_input_digest)
    };

    let (ex_flags, ex_digest) = build_flags(true, false);
    assert_ne!(
        ex_flags & MODAL_INTERACTIONS_FLAG_CONSISTENT_STATIC_EXCHANGE,
        0,
        "non-MTJ exchange modal payload must enable CONSISTENT_STATIC_EXCHANGE (R-2)"
    );

    let (no_ex_flags, no_ex_digest) = build_flags(false, false);
    assert_eq!(
        no_ex_flags & MODAL_INTERACTIONS_FLAG_CONSISTENT_STATIC_EXCHANGE,
        0,
        "exchange-disabled modal payload must not set CONSISTENT_STATIC_EXCHANGE"
    );
    assert_ne!(ex_digest, no_ex_digest);

    let (mtj_flags, _) = build_flags(true, true);
    assert_eq!(
        mtj_flags & MODAL_INTERACTIONS_FLAG_CONSISTENT_STATIC_EXCHANGE,
        0,
        "MTJ modal payload must not set CONSISTENT_STATIC_EXCHANGE to avoid lumped/DG0 double-counting"
    );
}

fn certified_fields(node_count: usize) -> crate::types::CertifiedFemEquilibriumFields {
    let zeros = vec![[0.0, 0.0, 0.0]; node_count];
    crate::types::CertifiedFemEquilibriumFields::from_fields(
        zeros.clone(),
        zeros.clone(),
        zeros.clone(),
        zeros,
        vec![0.0; node_count],
    )
    .expect("certified field fixture")
}

fn certified_fields_for_exact_producer_fixture(
    plan: &FemEigenPlanIR,
) -> crate::types::CertifiedFemEquilibriumFields {
    let node_count = plan.mesh.nodes.len();
    let zeros = vec![[0.0, 0.0, 0.0]; node_count];
    if plan.material.uniaxial_anisotropy.is_some() {
        crate::types::CertifiedFemEquilibriumFields::from_fields_with_anisotropy(
            zeros.clone(),
            zeros.clone(),
            zeros.clone(),
            zeros.clone(),
            zeros,
            vec![0.0; node_count],
        )
    } else {
        crate::types::CertifiedFemEquilibriumFields::from_fields(
            zeros.clone(),
            zeros.clone(),
            zeros.clone(),
            zeros,
            vec![0.0; node_count],
        )
    }
    .expect("exact producer field fixture")
}

struct ExactProducerFixture {
    source_plan: fullmag_ir::FemPlanIR,
    source_mesh: crate::types::FemMeshPayload,
    completion: fullmag_ir::StageCompletionIR,
    equilibrium_magnetization: Vec<[f64; 3]>,
    accepted_fields: crate::types::CertifiedFemEquilibriumFields,
    certified_fields: crate::types::CertifiedFemEquilibriumFields,
    recomputed_certificate: crate::types::RecomputedFemLinearizationCertificateV1,
    exact_artifacts: AcceptedFemRelaxExactArtifacts,
    producer_provenance: FemRelaxationProducerProvenance,
}

fn exact_fixture_raw_sha256(bytes: &[u8]) -> String {
    format!("sha256:{:x}", Sha256::digest(bytes))
}

fn exact_fixture_framed_sha256(namespace: &str, bytes: &[u8]) -> String {
    let mut hash = Sha256::new();
    hash.update(namespace.as_bytes());
    hash.update([0_u8]);
    hash.update((bytes.len() as u64).to_le_bytes());
    hash.update(bytes);
    format!("sha256:{:x}", hash.finalize())
}

fn exact_producer_fixture(with_declared_ku: bool) -> ExactProducerFixture {
    let mut modal_plan = minimal_native_modal_plan();
    if with_declared_ku {
        // Explicit Ku=0 remains the V2 family and must retain the anisotropy
        // view throughout the producer/consumer replay.
        modal_plan.material.uniaxial_anisotropy = Some(0.0);
        modal_plan.material.anisotropy_axis = Some([0.0, 0.0, 1.0]);
    }
    exact_producer_fixture_for_plan(modal_plan)
}

fn exact_producer_fixture_for_plan(modal_plan: FemEigenPlanIR) -> ExactProducerFixture {
    let with_declared_ku = modal_plan.material.uniaxial_anisotropy.is_some();
    let source_plan = relax_source_plan_from_eigen(&modal_plan);
    let source_mesh = crate::types::FemMeshPayload::from(&source_plan);
    let equilibrium_magnetization = modal_plan.equilibrium_magnetization.clone();
    let accepted_fields = certified_fields_for_exact_producer_fixture(&modal_plan);
    let certified_fields = accepted_fields.clone();
    let source_identity =
        crate::fem::equilibrium_identity::EquilibriumIdentitySignaturesV1::from_relax_plan(
            &source_plan,
        )
        .expect("source identity fixture");
    let certificate_schema = if with_declared_ku {
        "RecomputedFemLinearizationCertificate.v2"
    } else {
        "RecomputedFemLinearizationCertificate.v1"
    };
    let provider = if with_declared_ku {
        "native_fem_final_state_refresh.v2"
    } else {
        "native_fem_final_state_refresh.v1"
    };
    let mut recomputed_certificate =
        crate::types::RecomputedFemLinearizationCertificateV1 {
            schema_version: certificate_schema.to_string(),
            status: "matched".to_string(),
            recompute_provider: provider.to_string(),
            node_count: source_mesh.nodes.len(),
            equilibrium_content_sha256:
                crate::types::recomputed_fem_equilibrium_content_sha256(
                    &equilibrium_magnetization,
                ),
            mesh_topology_sha256: crate::types::fem_mesh_topology_fingerprint(&source_mesh),
            equilibrium_material_signature: source_identity
                .equilibrium_material_signature
                .clone(),
            equilibrium_static_physics_signature: source_identity
                .equilibrium_static_physics_signature
                .clone(),
            equilibrium_boundary_signature: source_identity
                .equilibrium_boundary_signature
                .clone(),
            accepted_fields_content_sha256: accepted_fields.content_sha256.clone(),
            recomputed_fields_content_sha256: certified_fields.content_sha256.clone(),
            max_h_ex_difference_a_per_m: 0.0,
            max_h_demag_difference_a_per_m: 0.0,
            max_h_ext_difference_a_per_m: 0.0,
            max_h_anisotropy_difference_a_per_m: with_declared_ku.then_some(0.0),
            max_h_mtj_difference_a_per_m: None,
            max_h_eff_difference_a_per_m: 0.0,
            max_phi_difference_a: 0.0,
            field_absolute_tolerance_a_per_m:
                crate::types::FEM_LINEARIZATION_FIELD_ABSOLUTE_TOLERANCE_A_PER_M,
            field_relative_tolerance: crate::types::FEM_LINEARIZATION_FIELD_RELATIVE_TOLERANCE,
            phi_absolute_tolerance_a: crate::types::FEM_LINEARIZATION_PHI_ABSOLUTE_TOLERANCE_A,
            content_sha256: String::new(),
        };
    recomputed_certificate.content_sha256 = crate::types::
        recomputed_fem_linearization_certificate_sha256(&recomputed_certificate)
        .expect("certificate fixture digest");

    let accepted_fields_json = serde_json::to_vec(&accepted_fields).expect("accepted JSON");
    // Pretty bytes intentionally differ from the accepted endpoint bytes;
    // both decode to the independently validated typed value.
    let certified_fields_json =
        serde_json::to_vec_pretty(&certified_fields).expect("certified JSON");
    let recomputed_certificate_json =
        serde_json::to_vec_pretty(&recomputed_certificate).expect("certificate JSON");
    let (certified_path, certificate_path) =
        crate::types::CertifiedFemEquilibriumFields::artifact_paths_for_material(
            &source_plan.material,
        );
    let accepted_path =
        crate::types::CertifiedFemEquilibriumFields::accepted_artifact_path_for_material(
            &source_plan.material,
        );
    let producer_provenance = fem_relaxation_producer_provenance_from_exact_artifacts(
        "run-relax-exact",
        "stage-relax-exact",
        "flat_relax",
        &source_plan,
        &equilibrium_magnetization,
        serde_json::json!({
            "built_at_utc": "2026-10-01T00:00:00Z",
            "git_commit": "fixture-producer",
            "worktree_state": "clean",
            "source_snapshot_sha256": "a".repeat(64),
        }),
        accepted_path,
        &accepted_fields_json,
        certified_path,
        &certified_fields_json,
        certificate_path,
        &recomputed_certificate_json,
    )
    .expect("producer provenance fixture");

    ExactProducerFixture {
        source_plan,
        source_mesh,
        completion: accepted_relax_completion(),
        equilibrium_magnetization,
        accepted_fields,
        certified_fields,
        recomputed_certificate,
        exact_artifacts: AcceptedFemRelaxExactArtifacts {
            accepted_fields_json,
            certified_fields_json,
            recomputed_certificate_json,
        },
        producer_provenance,
    }
}

fn verified_exact_handoff_from_fixture(
    fixture: &ExactProducerFixture,
    provenance: FemRelaxationProducerProvenance,
    exact_artifacts: AcceptedFemRelaxExactArtifacts,
) -> Result<AcceptedFemRelaxStageHandoff, RunError> {
    let producer_provenance_json = serde_json::to_vec_pretty(&provenance).expect("producer JSON");
    AcceptedFemRelaxStageHandoff::from_completed_relax_verified_with_exact_artifacts_and_provenance(
        "run-relax-exact",
        "stage-relax-exact",
        "flat_relax",
        true,
        &fixture.source_plan,
        &fixture.source_mesh,
        &fixture.completion,
        fixture.equilibrium_magnetization.clone(),
        fixture.accepted_fields.clone(),
        fixture.certified_fields.clone(),
        fixture.recomputed_certificate.clone(),
        exact_artifacts,
        provenance,
        producer_provenance_json,
    )
}

#[test]
fn exact_producer_handoff_replays_imported_v1_and_declared_ku_zero_v2() {
    for with_declared_ku in [false, true] {
        let fixture = exact_producer_fixture(with_declared_ku);
        let expected_field_schema = if with_declared_ku {
            "CertifiedFemEquilibriumFields.v2"
        } else {
            "CertifiedFemEquilibriumFields.v1"
        };
        assert_eq!(fixture.accepted_fields.schema_version, expected_field_schema);
        assert_eq!(fixture.certified_fields.schema_version, expected_field_schema);

        // Model the cross-run import boundary: the producer sidecar is
        // serialized and decoded before the consumer constructs its handoff.
        let imported_sidecar = serde_json::from_slice::<FemRelaxationProducerProvenance>(
            &serde_json::to_vec_pretty(&fixture.producer_provenance)
                .expect("producer sidecar JSON"),
        )
        .expect("producer sidecar import");
        let handoff = verified_exact_handoff_from_fixture(
            &fixture,
            imported_sidecar.clone(),
            fixture.exact_artifacts.clone(),
        )
        .expect("exact producer handoff should replay");
        let published_sidecar = handoff
            .producer_provenance_sidecar_bytes()
            .expect("verified handoff must retain producer sidecar");
        let published = serde_json::from_slice::<FemRelaxationProducerProvenance>(
            &published_sidecar,
        )
        .expect("published producer sidecar");
        assert_eq!(published, imported_sidecar);
        assert_eq!(
            published.payloads.accepted_fields.path,
            crate::types::CertifiedFemEquilibriumFields::accepted_artifact_path_for_material(
                &fixture.source_plan.material,
            )
        );
        assert_eq!(
            published.payloads.certified_fields.path,
            crate::types::CertifiedFemEquilibriumFields::artifact_paths_for_material(
                &fixture.source_plan.material,
            )
            .0
        );
        assert_eq!(
            published.payloads.recomputed_certificate.path,
            crate::types::CertifiedFemEquilibriumFields::artifact_paths_for_material(
                &fixture.source_plan.material,
            )
            .1
        );
    }
}

#[test]
fn accepted_modal_path_carries_verified_m0_and_authored_relax_source() {
    let mut eigen = minimal_native_modal_plan();
    eigen.material.uniaxial_anisotropy = Some(0.0);
    eigen.material.anisotropy_axis = Some([0.0, 0.0, 1.0]);
    eigen.equilibrium = EquilibriumSourceIR::RelaxedInitialState;
    eigen.k_sampling = Some(KSamplingIR::Path {
        points: vec![
            KPointIR::gamma(),
            KPointIR { label: None, k_vector: [1.0e7, 0.0, 0.0] },
        ],
        samples_per_segment: vec![1],
        closed: false,
    });
    let fixture = exact_producer_fixture_for_plan(eigen.clone());
    let handoff = verified_exact_handoff_from_fixture(
        &fixture,
        fixture.producer_provenance.clone(),
        fixture.exact_artifacts.clone(),
    )
    .expect("verified Relax source");
    let (_, mut target) = materialized_k0_execution_plan(fullmag_ir::ExecutionDevice::Cpu);
    eigen.equilibrium_magnetization.fill([0.0, 1.0, 0.0]);
    target.backend_plan = fullmag_ir::BackendPlanIR::FemEigen(eigen.clone());
    let bound = crate::materialize_accepted_fem_eigen_relax_handoff(
        &target,
        &handoff,
        &fixture.equilibrium_magnetization,
    )
    .expect("accepted modal path must bind the exact converged equilibrium");
    let fullmag_ir::BackendPlanIR::FemEigen(bound) = bound.backend_plan else {
        panic!("expected a FEM modal plan");
    };
    assert_eq!(bound.equilibrium, EquilibriumSourceIR::RelaxedInitialState);
    assert_eq!(bound.equilibrium_magnetization, fixture.equilibrium_magnetization);
    assert_eq!(target.backend_plan, fullmag_ir::BackendPlanIR::FemEigen(eigen.clone()));
    assert!(crate::materialize_accepted_fem_eigen_relax_handoff(
        &target,
        &handoff,
        &eigen.equilibrium_magnetization,
    )
    .is_err());
}

#[test]
fn exact_producer_handoff_preserves_imported_sidecar_bytes() {
    let fixture = exact_producer_fixture(false);
    let canonical = serde_json::to_vec_pretty(&fixture.producer_provenance)
        .expect("producer sidecar JSON");
    let mut imported_bytes = b"\n  ".to_vec();
    imported_bytes.extend_from_slice(&canonical);
    imported_bytes.extend_from_slice(b"\n");
    let imported_sidecar = serde_json::from_slice::<FemRelaxationProducerProvenance>(
        &imported_bytes,
    )
    .expect("producer sidecar import");

    let handoff =
        AcceptedFemRelaxStageHandoff::from_completed_relax_verified_with_exact_artifacts_and_provenance(
            "run-relax-exact",
            "stage-relax-exact",
            "flat_relax",
            true,
            &fixture.source_plan,
            &fixture.source_mesh,
            &fixture.completion,
            fixture.equilibrium_magnetization.clone(),
            fixture.accepted_fields.clone(),
            fixture.certified_fields.clone(),
            fixture.recomputed_certificate.clone(),
            fixture.exact_artifacts.clone(),
            imported_sidecar,
            imported_bytes.clone(),
        )
        .expect("exact producer handoff should retain imported bytes");

    assert_eq!(
        handoff
            .producer_provenance_sidecar_bytes()
            .expect("verified handoff must retain producer sidecar"),
        imported_bytes
    );
}

#[test]
fn exact_producer_handoff_rejects_missing_foreign_and_corrupt_replay_evidence() {
    let fixture = exact_producer_fixture(false);

    let missing_sidecar = AcceptedFemRelaxStageHandoff::from_completed_relax_verified_with_exact_artifacts(
        "run-relax-exact",
        "stage-relax-exact",
        "flat_relax",
        true,
        &fixture.source_plan,
        &fixture.source_mesh,
        &fixture.completion,
        fixture.equilibrium_magnetization.clone(),
        fixture.accepted_fields.clone(),
        fixture.certified_fields.clone(),
        fixture.recomputed_certificate.clone(),
        fixture.exact_artifacts.clone(),
    )
    .expect_err("exact bytes without producer sidecar must fail closed");
    assert_eq!(
        missing_sidecar.message,
        "relax_stage_handoff_exact_producer_provenance_required"
    );

    let mut foreign_source = fixture.producer_provenance.clone();
    foreign_source.source_stage_id = "foreign-relax-stage".to_string();
    assert!(
        verified_exact_handoff_from_fixture(
            &fixture,
            foreign_source,
            fixture.exact_artifacts.clone(),
        )
        .is_err(),
        "a sidecar from another producer stage must not be relabeled"
    );

    let mut corrupt_plan = fixture.producer_provenance.clone();
    corrupt_plan.producer_plan_snapshot.preimage_json.push(' ');
    assert!(
        verified_exact_handoff_from_fixture(
            &fixture,
            corrupt_plan,
            fixture.exact_artifacts.clone(),
        )
        .is_err(),
        "a producer plan mutation without matching digests must fail"
    );

    let mut foreign_source_plan = fixture.source_plan.clone();
    foreign_source_plan.mesh_name.push_str("-foreign");
    let foreign_plan_bytes = serde_json::to_vec(&foreign_source_plan).expect("foreign plan JSON");
    let foreign_plan_json = String::from_utf8(foreign_plan_bytes.clone()).expect("UTF-8 plan");
    let mut foreign_plan = fixture.producer_provenance.clone();
    foreign_plan.producer_plan_snapshot.preimage_json = foreign_plan_json;
    foreign_plan.producer_plan_snapshot.raw_sha256 =
        exact_fixture_raw_sha256(&foreign_plan_bytes);
    foreign_plan.producer_plan_snapshot.framed_sha256 = exact_fixture_framed_sha256(
        FEM_RELAXATION_PRODUCER_PLAN_NAMESPACE_V1,
        &foreign_plan_bytes,
    );
    assert!(
        verified_exact_handoff_from_fixture(
            &fixture,
            foreign_plan,
            fixture.exact_artifacts.clone(),
        )
        .is_err(),
        "a validly hashed producer plan from another source must not be relabeled"
    );

    let mut corrupt_build = fixture.producer_provenance.clone();
    let uppercase_snapshot = corrupt_build
        .producer_build_identity
        .source_snapshot_sha256
        .to_uppercase();
    corrupt_build.producer_build_identity.source_snapshot_sha256 = uppercase_snapshot;
    assert!(
        verified_exact_handoff_from_fixture(
            &fixture,
            corrupt_build,
            fixture.exact_artifacts.clone(),
        )
        .is_err(),
        "noncanonical producer source snapshot must fail closed"
    );

    let mut corrupt_payloads = fixture.exact_artifacts.clone();
    let mutation_index = corrupt_payloads.accepted_fields_json.len() - 2;
    corrupt_payloads.accepted_fields_json[mutation_index] =
        if corrupt_payloads.accepted_fields_json[mutation_index] == b'0' {
            b'1'
        } else {
            b'0'
        };
    assert!(
        verified_exact_handoff_from_fixture(
            &fixture,
            fixture.producer_provenance.clone(),
            corrupt_payloads,
        )
        .is_err(),
        "exact accepted payload byte mutation must fail before publication"
    );
}

fn accepted_relax_completion() -> fullmag_ir::StageCompletionIR {
    fullmag_ir::StageCompletionIR {
        status: "completed".to_string(),
        converged: true,
        reason: Some(fullmag_ir::StageStopReason::Torque),
        metric: Some(fullmag_ir::StageMetricKind::MaxTorqueApm),
        metric_name: Some("max_torque_apm".to_string()),
        metric_value: Some(5.0e-5),
        threshold: Some(1.0e-4),
    }
}

fn accepted_energy_relax_completion() -> fullmag_ir::StageCompletionIR {
    fullmag_ir::StageCompletionIR {
        status: "completed".to_string(),
        converged: true,
        reason: Some(fullmag_ir::StageStopReason::Energy),
        metric: Some(fullmag_ir::StageMetricKind::TotalEnergyPlateauRangeJ),
        metric_name: Some("total_energy_plateau_range_J".to_string()),
        metric_value: Some(2.5e-19),
        threshold: Some(1.0e-18),
    }
}

fn relax_source_plan_from_eigen(plan: &FemEigenPlanIR) -> fullmag_ir::FemPlanIR {
    fullmag_ir::FemPlanIR {
        gpu_bb_preconditioner: None,
        frozen_spins: None,
        mesh_name: plan.mesh_name.clone(),
        mesh_source: plan.mesh_source.clone(),
        mesh: plan.mesh.clone(),
        object_segments: plan.object_segments.clone(),
        mesh_parts: plan.mesh_parts.clone(),
        mesh_build_report: plan.mesh_build_report.clone(),
        domain_mesh_mode: plan.domain_mesh_mode,
        domain_frame: plan.domain_frame.clone(),
        fe_order: plan.fe_order,
        hmax: plan.hmax,
        initial_magnetization: plan.equilibrium_magnetization.clone(),
        material: plan.material.clone(),
        anisotropy_axis_field: None,
        ms_element_field: None,
        a_element_field: None,
        region_materials: Vec::new(),
        enable_exchange: plan.enable_exchange,
        enable_demag: plan.enable_demag,
        external_field: plan.external_field,
        antenna_zeeman_masks: Vec::new(),
        solved_antenna_drive_bases: Vec::new(),
        field_drives: Vec::new(),
        field_drive_geometry_masks: Vec::new(),
        mask_field_term_bases: Vec::new(),
        time_stage: Default::default(),
        current_modules: Vec::new(),
        charge_transport_plans: Vec::new(),
        spin_transport_plans: Vec::new(),
        gyromagnetic_ratio: plan.gyromagnetic_ratio,
        precision: plan.precision,
        exchange_bc: plan.exchange_bc,
        integrator: Some(fullmag_ir::IntegratorChoice::Heun),
        fixed_timestep: Some(1.0e-13),
        adaptive_timestep: None,
        field_refresh: None,
        relaxation: None,
        demag_realization: plan.demag_realization.clone(),
        air_box_config: plan.air_box_config.clone(),
        interfacial_dmi: plan.interfacial_dmi,
        rotated_interfacial_dmi: None,
        dmi_interface_normal: plan.dmi_interface_normal,
        dmi_normal_field: None,
        bulk_dmi: plan.bulk_dmi,
        dind_field: None,
        dbulk_field: None,
        temperature: None,
        current_density: None,
        stt_degree: None,
        stt_beta: None,
        stt_spin_polarization: None,
        stt_lambda: None,
        stt_epsilon_prime: None,
        stt_thickness: None,
        stt_fixed_layer_position: None,
        spin_torque_contract: None,
        has_oersted_cylinder: false,
        oersted_current: None,
        oersted_radius: None,
        oersted_center: None,
        oersted_axis: None,
        oersted_field_xyz: None,
        oersted_time_dep_kind: 0,
        oersted_time_dep_freq: 0.0,
        oersted_time_dep_phase: 0.0,
        oersted_time_dep_offset: 0.0,
        oersted_time_dep_t_on: 0.0,
        oersted_time_dep_t_off: 0.0,
        magnetoelastic: None,
        mechanics: None,
        demag_solver_policy: None,
        thermal_seed_config: None,
        oersted_realization: None,
        gpu_device_index: None,
        mfem_device_string: None,
        use_consistent_mass: None,
        mtj_interfaces: plan.mtj_interfaces.clone(),
        voronoi_realizations: Vec::new(),
        exchange_normal_field: None,
        allow_zero_ms: false,
        llb: None,
    }
}

fn relax_handoff_from_completion(
    plan: &FemEigenPlanIR,
    completion: &fullmag_ir::StageCompletionIR,
) -> Result<AcceptedFemRelaxStageHandoff, RunError> {
    let source_plan = relax_source_plan_from_eigen(plan);
    AcceptedFemRelaxStageHandoff::from_completed_relax(
        "run-relax",
        "stage-000",
        "flat_relax",
        true,
        &source_plan,
        &crate::types::FemMeshPayload::from(plan),
        completion,
        plan.equilibrium_magnetization.clone(),
        certified_fields(plan.mesh.nodes.len()),
    )
}

#[test]
fn accepted_relax_stage_handoff_v2_preserves_torque_and_energy_certificates() {
    let plan = minimal_native_modal_plan();
    let torque_completion = accepted_relax_completion();
    let torque_handoff = relax_handoff_from_completion(&plan, &torque_completion)
        .expect("torque completion should create a typed handoff");
    assert_eq!(torque_handoff.acceptance_json()["criterion"], "torque");
    assert_eq!(
        torque_handoff.acceptance_json()["metric_kind"],
        "max_torque_apm"
    );
    assert_eq!(torque_handoff.acceptance_json()["unit"], "A/m");

    let energy_completion = accepted_energy_relax_completion();
    let energy_handoff = relax_handoff_from_completion(&plan, &energy_completion)
        .expect("energy completion should create a typed handoff");
    assert_eq!(energy_handoff.acceptance_json()["criterion"], "energy");
    assert_eq!(
        energy_handoff.acceptance_json()["metric_kind"],
        "total_energy_plateau_range_j"
    );
    assert_eq!(energy_handoff.acceptance_json()["unit"], "J");
    assert_eq!(
        energy_handoff.legacy_v2_provenance_json()["schema_version"],
        "AcceptedFemRelaxStageHandoff.v2"
    );
    assert_eq!(
        energy_handoff.legacy_v2_provenance_json()["completion"],
        serde_json::to_value(&energy_completion).unwrap()
    );
    assert_eq!(
        energy_handoff.legacy_v2_provenance_json()["acceptance"],
        energy_handoff.acceptance_json()
    );
    assert!(
        energy_handoff
            .legacy_v2_provenance_json()
            .get("certified_fields_content_sha256")
            .is_none(),
        "frozen v2 provenance must not publish v3 fields"
    );
    serde_json::from_value::<AcceptedFemRelaxStageHandoffV2Record>(
        energy_handoff.legacy_v2_provenance_json(),
    )
    .expect("emitted v2 provenance must round-trip through the frozen schema");

    let node_count = plan.mesh.nodes.len();
    let changed_certified_fields = crate::types::CertifiedFemEquilibriumFields::from_fields(
        vec![[1.0, 0.0, 0.0]; node_count],
        vec![[0.0, 1.0, 0.0]; node_count],
        vec![[0.0, 0.0, 1.0]; node_count],
        vec![[1.0, 1.0, 1.0]; node_count],
        vec![2.0; node_count],
    )
    .unwrap();
    let source_plan = relax_source_plan_from_eigen(&plan);
    let same_v2_with_v3_only_state = AcceptedFemRelaxStageHandoff::from_completed_relax(
        "run-relax",
        "stage-000",
        "flat_relax",
        true,
        &source_plan,
        &crate::types::FemMeshPayload::from(&plan),
        &energy_completion,
        plan.equilibrium_magnetization.clone(),
        changed_certified_fields,
    )
    .unwrap();
    assert_eq!(
        energy_handoff.legacy_v2_content_sha256,
        same_v2_with_v3_only_state.legacy_v2_content_sha256,
        "v3-only certified fields must not mutate the frozen v2 hash preimage"
    );
    assert_ne!(
        energy_handoff.content_sha256(),
        same_v2_with_v3_only_state.content_sha256(),
        "v3 must bind the certified static fields digest"
    );

    let mut completion_snapshot_drift = energy_completion;
    completion_snapshot_drift.metric_name = Some("energy_plateau_range_j".to_string());
    let drifted_handoff = relax_handoff_from_completion(&plan, &completion_snapshot_drift)
        .expect("a valid completion snapshot should create a typed handoff");
    assert_eq!(
        drifted_handoff.acceptance_json(),
        energy_handoff.acceptance_json()
    );
    assert_ne!(
        drifted_handoff.content_sha256(),
        energy_handoff.content_sha256(),
        "the v2 digest must include the full completion snapshot"
    );
}

#[test]
fn accepted_relax_stage_handoff_v3_round_trips_and_rejects_unknown_fields() {
    let plan = minimal_native_modal_plan();
    let handoff = relax_handoff_from_completion(&plan, &accepted_relax_completion()).unwrap();
    let value = handoff.provenance_json();

    let record = serde_json::from_value::<AcceptedFemRelaxStageHandoffV3Record>(value.clone())
        .expect("emitted v3 provenance must round-trip through the typed schema");
    assert_eq!(record, handoff.v3_record());
    assert_eq!(record.schema_version, ACCEPTED_FEM_RELAX_STAGE_HANDOFF_V3);
    assert_eq!(
        record.certified_fields_content_sha256,
        record.certified_fields.content_sha256
    );

    let mut extended = value;
    extended
        .as_object_mut()
        .unwrap()
        .insert("unexpected_tail".to_string(), serde_json::json!(true));
    let error = serde_json::from_value::<AcceptedFemRelaxStageHandoffV3Record>(extended)
        .expect_err("v3 must reject unknown fields");
    assert!(error.to_string().contains("unknown field"));
}

#[test]
fn accepted_relax_stage_handoff_accepts_prism_source_and_checks_m0() {
    let mut plan = minimal_native_modal_plan();
    plan.mesh.nodes = vec![
        [0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, 0.0, 1.0],
        [1.0, 0.0, 1.0],
        [0.0, 1.0, 1.0],
    ];
    plan.mesh.cells = fullmag_ir::FemConnectivityIR {
        types: vec![fullmag_ir::FemCellTypeIR::Prism6],
        offsets: vec![0, 6],
        nodes: vec![0, 1, 2, 3, 4, 5],
        global_ordinals: vec![0],
        mesh_parts: Vec::new(),
    };
    plan.equilibrium_magnetization = vec![[1.0, 0.0, 0.0]; 6];
    fullmag_ir::validate_mesh_for_execution(&plan.mesh)
        .expect("prism fixture must satisfy execution mesh validation");
    relax_handoff_from_completion(&plan, &accepted_relax_completion())
        .expect("native prism relaxation must publish its accepted handoff");

    plan.equilibrium_magnetization[5] = [0.5, 0.0, 0.0];
    let error = relax_handoff_from_completion(&plan, &accepted_relax_completion())
        .expect_err("prism magnetic nodes must retain unit-norm validation");
    assert!(
        error.message.contains("m0_norm_mismatch"),
        "{}",
        error.message
    );
}

#[test]
fn accepted_relax_stage_handoff_allows_zero_m0_on_air_nodes() {
    let mut plan = minimal_native_modal_plan();
    add_minimal_shared_domain_periodic_airbox(&mut plan);
    let topology = MeshTopology::from_ir(&plan.mesh).expect("fixture topology must be valid");
    let air_nodes = topology
        .magnetic_node_volumes
        .iter()
        .enumerate()
        .filter_map(|(node, volume)| (*volume <= 0.0).then_some(node))
        .collect::<Vec<_>>();
    assert!(!air_nodes.is_empty(), "fixture must include air-only nodes");

    let mut equilibrium = vec![[1.0, 0.0, 0.0]; plan.mesh.nodes.len()];
    for node in air_nodes {
        equilibrium[node] = [0.0, 0.0, 0.0];
    }
    plan.equilibrium_magnetization = equilibrium.clone();
    let source_plan = relax_source_plan_from_eigen(&plan);
    let source_mesh = crate::types::FemMeshPayload::from(&plan);
    let handoff = AcceptedFemRelaxStageHandoff::from_completed_relax(
        "run-relax",
        "stage-000",
        "flat_relax",
        true,
        &source_plan,
        &source_mesh,
        &accepted_relax_completion(),
        equilibrium,
        certified_fields(source_mesh.nodes.len()),
    )
    .expect("air-only nodes may carry zero equilibrium magnetization");
    handoff
        .validate_target_plan(&plan)
        .expect("the exact relaxed target must accept the certified handoff");

    let magnetic_node = topology
        .magnetic_node_volumes
        .iter()
        .position(|volume| *volume > 0.0)
        .expect("fixture must include a magnetic node");
    plan.equilibrium_magnetization[magnetic_node] = [0.0, 0.0, 0.0];
    let error = handoff
        .validate_target_plan(&plan)
        .expect_err("a magnetic node still requires a unit m0 norm");
    assert!(error.message.contains("m0_norm_mismatch"));
}

#[test]
fn accepted_relax_stage_handoff_rejects_source_identity_mutations_before_materialization() {
    let mut plan = minimal_native_modal_plan();
    let handoff = relax_handoff_from_completion(&plan, &accepted_relax_completion()).unwrap();

    plan.material.saturation_magnetisation *= 1.01;
    let error = prepare_single_k_stage_continuation(&plan, &handoff).unwrap_err();
    assert!(error.message.contains("material_signature_mismatch"));

    let mut plan = minimal_native_modal_plan();
    plan.external_field = Some([1.0, 0.0, 0.0]);
    let error = prepare_single_k_stage_continuation(&plan, &handoff).unwrap_err();
    assert!(error.message.contains("static_physics_signature_mismatch"));

    let mut plan = minimal_native_modal_plan();
    plan.air_box_config = Some(fullmag_ir::AirBoxConfigIR {
        factor: 2.0,
        grading: 1.0,
        boundary_marker: 99,
        bc_kind: None,
        robin_beta_mode: None,
        robin_beta_factor: None,
        shape: None,
        factor_source: None,
        boundary_marker_source: None,
    });
    let error = prepare_single_k_stage_continuation(&plan, &handoff).unwrap_err();
    assert!(error.message.contains("boundary_signature_mismatch"));

    let mut modal_only = minimal_native_modal_plan();
    modal_only.spin_wave_bc =
        fullmag_ir::SpinWaveBoundaryConditionIR::Legacy(fullmag_ir::SpinWaveBoundaryKindIR::Pinned);
    prepare_single_k_stage_continuation(&modal_only, &handoff)
        .expect("modal-only dynamic BC must not impersonate or invalidate source identity");
}

#[test]
fn accepted_relax_stage_handoff_rejects_certified_field_and_m0_mutations() {
    let plan = minimal_native_modal_plan();
    let handoff = relax_handoff_from_completion(&plan, &accepted_relax_completion()).unwrap();

    let mut digest_drift = handoff.clone();
    digest_drift.certified_fields.h_ex_a_per_m[0][0] = 1.0;
    let error = prepare_single_k_stage_continuation(&plan, &digest_drift).unwrap_err();
    assert!(error.message.contains("certified_fields_invalid"));

    let mut component_drift = handoff.clone();
    component_drift.certified_fields.h_ex_a_per_m[0][0] = 1.0;
    component_drift.certified_fields.h_eff_a_per_m[0][0] = 1.0;
    component_drift.certified_fields.content_sha256 =
        crate::types::certified_equilibrium_fields_sha256(&component_drift.certified_fields);
    let error = prepare_single_k_stage_continuation(&plan, &component_drift).unwrap_err();
    assert!(error.message.contains("content_sha256_mismatch"));

    let mut phi_drift = handoff.clone();
    phi_drift.certified_fields.phi_a[0] = 1.0;
    phi_drift.certified_fields.content_sha256 =
        crate::types::certified_equilibrium_fields_sha256(&phi_drift.certified_fields);
    let error = prepare_single_k_stage_continuation(&plan, &phi_drift).unwrap_err();
    assert!(error.message.contains("content_sha256_mismatch"));

    let mut decomposition_drift = handoff.clone();
    decomposition_drift.certified_fields.h_eff_a_per_m[0][0] = 1.0;
    decomposition_drift.certified_fields.content_sha256 =
        crate::types::certified_equilibrium_fields_sha256(&decomposition_drift.certified_fields);
    let error = prepare_single_k_stage_continuation(&plan, &decomposition_drift).unwrap_err();
    assert!(error.message.contains("decomposition_mismatch"));

    let mut non_unit_source = relax_source_plan_from_eigen(&plan);
    non_unit_source.initial_magnetization[0] = [0.5, 0.0, 0.0];
    let error = AcceptedFemRelaxStageHandoff::from_completed_relax(
        "run-relax",
        "stage-000",
        "flat_relax",
        true,
        &non_unit_source,
        &crate::types::FemMeshPayload::from(&non_unit_source),
        &accepted_relax_completion(),
        non_unit_source.initial_magnetization.clone(),
        certified_fields(non_unit_source.mesh.nodes.len()),
    )
    .unwrap_err();
    assert!(error.message.contains("m0_norm_mismatch"));
}

#[test]
fn certified_equilibrium_fields_accepts_both_cpu_and_gpu_heff_summation_orders_and_rejects_drift() {
    // Construct IEEE-754 terms matching spatial_bilayer_gpu (H_ex + H_demag + H_ext + H_ani)
    // where CPU order ((h_ex + h_demag) + h_ani) + h_ext differs by 1 ULP from GPU fused
    // kernel order ((h_ex + h_demag) + h_ext) + h_ani.
    let h_ex = [0.0_f64, -3.5e4, 0.0];
    let h_demag = [1.0_f64, 1.7e4, -4.1e5];
    let h_ext = [1.0e16_f64, 1.0e-11, 2.5e5];
    let h_ani = [1.0_f64, 1.0e-11, 1.0e-10];
    let cpu_heff = [
        ((h_ex[0] + h_demag[0]) + h_ani[0]) + h_ext[0],
        ((h_ex[1] + h_demag[1]) + h_ani[1]) + h_ext[1],
        ((h_ex[2] + h_demag[2]) + h_ani[2]) + h_ext[2],
    ];
    let gpu_heff = [
        ((h_ex[0] + h_demag[0]) + h_ext[0]) + h_ani[0],
        ((h_ex[1] + h_demag[1]) + h_ext[1]) + h_ani[1],
        ((h_ex[2] + h_demag[2]) + h_ext[2]) + h_ani[2],
    ];
    assert_ne!(
        cpu_heff[0].to_bits(),
        gpu_heff[0].to_bits(),
        "test fixture must exercise non-associative 1-ULP difference between CPU and GPU H_eff orders"
    );

    let make_fields = |h_eff: [f64; 3]| {
        crate::types::CertifiedFemEquilibriumFields::from_fields_with_anisotropy(
            vec![h_ex],
            vec![h_demag],
            vec![h_ext],
            vec![h_ani],
            vec![h_eff],
            vec![0.0],
        )
        .expect("certified fields fixture")
    };

    validate_certified_equilibrium_fields(&make_fields(cpu_heff), 1)
        .expect("CPU H_eff summation order must be accepted");
    validate_certified_equilibrium_fields(&make_fields(gpu_heff), 1)
        .expect("GPU fused H_eff summation order must be accepted");

    let mut drifted = gpu_heff;
    drifted[0] = f64::from_bits(gpu_heff[0].to_bits() + 4);
    let err = validate_certified_equilibrium_fields(&make_fields(drifted), 1)
        .expect_err("genuine H_eff drift must still be rejected");
    assert!(
        err.message.contains("decomposition_mismatch"),
        "unexpected error: {}",
        err.message
    );
}

#[test]
fn native_modal_artifacts_serialize_damping_frequency_imag_and_linewidth_under_include() {
    let mut plan = minimal_native_modal_plan();
    plan.damping_policy = EigenDampingPolicyIR::Include;
    plan.material.damping = 0.02;
    let topology = MeshTopology::from_ir(&plan.mesh).expect("minimal topology");
    let freq_hz = 13.740_375e9;
    let omega = std::f64::consts::TAU * freq_hz;
    let gamma_rad_s = 2.471_594_520e9;
    let equilibrium = plan.equilibrium_magnetization.clone();
    let reduction = super::eigen_reduction::build_reduction_map(
        &topology,
        &plan.spin_wave_bc,
        plan.k_sampling.as_ref(),
    )
    .expect("reduction");
    let bases = super::eigen_projection::tangent_bases(&equilibrium);
    let n_dof = 2 * reduction.active_nodes.len();
    let mut vec_q = vec![Complex64::new(0.0, 0.0); n_dof];
    vec_q[0] = Complex64::new(1.0, 0.0);
    let mode = NativeModalEigenpair {
        cluster_id: 0,
        frequency_hz: freq_hz,
        omega_rad_s: omega,
        eigenvalue_real: -gamma_rad_s,
        eigenvalue_imag: omega,
        residual_absolute_l2: Some(1.0e-12),
        residual_relative_l2: 1.0e-12,
        residual_linf: Some(1.0e-12),
        mass_norm: 1.0,
        block_residual_q: 1.0e-12,
        block_residual_phi: 1.0e-12,
        block_residual_gauge: None,
        backend_reported_residual: Some(1.0e-12),
        q_vector: vec_q.clone(),
        phi_vector: Vec::new(),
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
        vector: vec_q,
    };
    let outputs = vec![OutputIR::EigenSpectrum {
        quantity: "eigenfrequency".to_string(),
        scope: None,
        fourier_projection: None,
    }];
    let artifacts = super::eigen_native_artifacts::native_modal_artifacts(
        &plan,
        &outputs,
        &equilibrium,
        &reduction,
        &bases,
        &[mode],
        Some(&topology.magnetic_node_volumes),
        serde_json::json!({
            "solver_adapter": "native_modal_shift_invert_cpu",
            "execution_lane": "production_cpu",
        }),
        0,
        None,
        None,
        None,
        None,
        0,
        None,
    )
    .expect("native modal artifacts with damping=Include");
    let summary = artifacts
        .iter()
        .find(|a| a.relative_path == "eigen/metadata/eigen_summary.json")
        .expect("eigen_summary.json must be emitted");
    let json: serde_json::Value = serde_json::from_slice(&summary.bytes).expect("valid JSON");
    let m = &json["modes"][0];
    let expected_f_imag = gamma_rad_s / std::f64::consts::TAU;
    assert_eq!(m["eigenvalue_real"].as_f64(), Some(-gamma_rad_s));
    assert!((m["frequency_imag_hz"].as_f64().unwrap() - expected_f_imag).abs() <= 1.0e-6);
    assert!(
        (m["angular_frequency_imag_rad_per_s"].as_f64().unwrap() - gamma_rad_s).abs() <= 1.0e-6
    );
    assert!((m["damping_rate_hz"].as_f64().unwrap() - expected_f_imag).abs() <= 1.0e-6);
    assert!((m["linewidth_fwhm_hz"].as_f64().unwrap() - 2.0 * expected_f_imag).abs() <= 1.0e-6);
}

#[test]
fn accepted_relax_stage_handoff_revalidates_schema_completion_and_all_hash_layers() {
    let plan = minimal_native_modal_plan();
    let handoff = relax_handoff_from_completion(&plan, &accepted_relax_completion()).unwrap();

    let mutations: Vec<(&str, Box<dyn Fn(&mut AcceptedFemRelaxStageHandoff)>, &str)> = vec![
        (
            "schema",
            Box::new(|handoff| handoff.schema_version = "unexpected".to_string()),
            "schema_version_mismatch",
        ),
        (
            "completion snapshot",
            Box::new(|handoff| handoff.completion.metric_value = Some(4.0e-5)),
            "acceptance_certificate_mismatch",
        ),
        (
            "completion digest",
            Box::new(|handoff| handoff.completion_sha256 = format!("sha256:{}", "0".repeat(64))),
            "completion_sha256_mismatch",
        ),
        (
            "acceptance digest",
            Box::new(|handoff| {
                handoff.acceptance_certificate_sha256 = format!("sha256:{}", "0".repeat(64))
            }),
            "acceptance_certificate_sha256_mismatch",
        ),
        (
            "legacy v2 digest",
            Box::new(|handoff| {
                handoff.legacy_v2_content_sha256 = format!("sha256:{}", "0".repeat(64))
            }),
            "v2_content_sha256_mismatch",
        ),
        (
            "v3 content digest",
            Box::new(|handoff| handoff.content_sha256 = format!("sha256:{}", "0".repeat(64))),
            "content_sha256_mismatch",
        ),
    ];

    for (name, mutate, expected) in mutations {
        let mut drift = handoff.clone();
        mutate(&mut drift);
        let error = prepare_single_k_stage_continuation(&plan, &drift)
            .expect_err("integrity mutation must fail closed");
        assert!(
            error.message.contains(expected),
            "{name} returned unexpected error: {}",
            error.message
        );
    }
}

#[test]
fn accepted_relax_stage_handoff_rejects_nonconvergent_and_incoherent_completions() {
    let plan = minimal_native_modal_plan();
    let rejected = [
        fullmag_ir::StageCompletionIR {
            status: "completed".to_string(),
            converged: false,
            reason: Some(fullmag_ir::StageStopReason::MaxSteps),
            metric: Some(fullmag_ir::StageMetricKind::Steps),
            metric_name: Some("steps".to_string()),
            metric_value: Some(50_000.0),
            threshold: Some(50_000.0),
        },
        fullmag_ir::StageCompletionIR {
            status: "cancelled".to_string(),
            converged: false,
            reason: Some(fullmag_ir::StageStopReason::UserCancelled),
            metric: None,
            metric_name: None,
            metric_value: None,
            threshold: None,
        },
        fullmag_ir::StageCompletionIR {
            reason: Some(fullmag_ir::StageStopReason::Torque),
            metric: Some(fullmag_ir::StageMetricKind::TotalEnergyPlateauRangeJ),
            ..accepted_energy_relax_completion()
        },
    ];

    for completion in rejected {
        let error = relax_handoff_from_completion(&plan, &completion)
            .expect_err("nonconvergent or incoherent completion must fail closed");
        assert!(error.message.contains("completion_not_accepted"));
    }
}

#[test]
fn operator_m0_uses_a_deterministic_unit_extension_on_air_nodes() {
    let plan = minimal_native_modal_plan();
    let mut topology = MeshTopology::from_ir(&plan.mesh).unwrap();
    let air_node = topology.n_nodes - 1;
    topology.magnetic_node_volumes[air_node] = 0.0;
    let mut equilibrium = vec![[1.0, 0.0, 0.0]; topology.n_nodes];
    equilibrium[air_node] = [0.0, 0.0, 0.0];

    let extended = extend_equilibrium_m0_to_air_nodes(&topology, &equilibrium);

    assert_eq!(extended[..air_node], equilibrium[..air_node]);
    assert_eq!(extended[air_node], [0.0, 0.0, 1.0]);
}

#[test]
fn relaxed_initial_state_without_handoff_fails_before_materialization() {
    let mut plan = minimal_native_modal_plan();
    plan.equilibrium = EquilibriumSourceIR::RelaxedInitialState;
    // A missing topology makes any attempt to materialize/assemble visible:
    // the certification gate must win before progress or mesh access.
    plan.mesh.nodes.clear();
    plan.mesh.cells = fullmag_ir::FemConnectivityIR::empty();
    plan.equilibrium_magnetization.clear();
    let mut progress_events = 0usize;
    let mut progress = |_event: FemEigenProgress| {
        progress_events += 1;
        StepAction::Continue
    };

    let error = execute_fem_eigen_inner(
        &plan,
        &[],
        false,
        false,
        Some(&mut progress),
        0,
        None,
        None,
        None,
        None,
        None,
    )
    .expect_err("uncertified relaxed_initial_state must fail closed");

    assert!(error
        .message
        .contains("accepted relaxation handoff is required"));
    assert_eq!(progress_events, 0, "failure must precede materialization");
}

#[test]
fn provided_equilibrium_without_certificate_fails_before_materialization() {
    let mut plan = minimal_native_modal_plan();
    plan.equilibrium = EquilibriumSourceIR::Provided;
    plan.mesh.nodes.clear();
    plan.mesh.cells = fullmag_ir::FemConnectivityIR::empty();
    plan.equilibrium_magnetization.clear();
    let mut progress_events = 0usize;
    let mut progress = |_event: FemEigenProgress| {
        progress_events += 1;
        StepAction::Continue
    };

    let error = execute_fem_eigen_inner(
        &plan,
        &[],
        false,
        false,
        Some(&mut progress),
        0,
        None,
        None,
        None,
        None,
        None,
    )
    .expect_err("uncertified provided equilibrium must fail closed");

    assert!(error.message.contains("uncertified_provided_equilibrium"));
    assert_eq!(progress_events, 0, "failure must precede materialization");
}

#[test]
fn gpu_kittel_provided_equilibrium_without_certificate_fails_before_materialization() {
    let mut plan = minimal_native_modal_plan();
    plan.operator.kind = fullmag_ir::EigenOperatorIR::Full2x2;
    plan.operator.include_demag = false;
    plan.enable_demag = false;
    plan.damping_policy = EigenDampingPolicyIR::Ignore;
    plan.k_sampling = Some(KSamplingIR::Single {
        k_vector: [0.0, 0.0, 0.0],
    });
    plan.equilibrium = EquilibriumSourceIR::Provided;
    plan.mesh.nodes.clear();
    plan.mesh.cells = fullmag_ir::FemConnectivityIR::empty();
    plan.equilibrium_magnetization.clear();

    let error = execute_gpu_fem_eigen(&plan, &[], None)
        .expect_err("GPU Kittel must reject uncertified provided equilibrium");

    assert!(error.message.contains("uncertified_provided_equilibrium"));
}

#[test]
fn raw_provided_fixture_requires_explicit_validation_only_adapter() {
    let mut plan = minimal_native_modal_plan();
    plan.equilibrium = EquilibriumSourceIR::Provided;

    let handoff = validation_only_raw_provided_fixture_handoff(&plan)
        .expect("test adapter should build a validation-only typed handoff");

    validate_eigen_equilibrium_certificate(&plan, Some(&handoff), None)
        .expect("explicit validation-only handoff should satisfy the test boundary");
    assert!(handoff.content_sha256().starts_with("sha256:"));
}

#[test]
fn validation_only_raw_provided_adapter_rejects_non_provided_source() {
    let mut plan = minimal_native_modal_plan();
    plan.equilibrium = EquilibriumSourceIR::RelaxedInitialState;

    let error = validation_only_raw_provided_fixture_handoff(&plan)
        .expect_err("test adapter must not certify a production equilibrium source");

    assert_eq!(
        error.message,
        "validation_only_raw_provided_requires_provided_equilibrium"
    );
}

#[test]
fn accepted_relax_stage_handoff_prepares_single_k_without_second_relaxation() {
    let mut plan = minimal_native_modal_plan();
    plan.equilibrium = EquilibriumSourceIR::RelaxedInitialState;
    plan.k_sampling = Some(KSamplingIR::Single {
        k_vector: [0.0, 0.0, 0.0],
    });
    let accepted_m0 = vec![[0.0, 1.0, 0.0]; plan.mesh.nodes.len()];
    plan.equilibrium_magnetization = accepted_m0.clone();
    let source_mesh = crate::types::FemMeshPayload::from(&plan);
    let source_plan = relax_source_plan_from_eigen(&plan);
    let handoff = AcceptedFemRelaxStageHandoff::from_completed_relax(
        "run-relax",
        "stage-000",
        "flat_relax",
        true,
        &source_plan,
        &source_mesh,
        &accepted_relax_completion(),
        accepted_m0.clone(),
        certified_fields(source_mesh.nodes.len()),
    )
    .expect("accepted relax completion should create a typed handoff");

    let prepared = prepare_single_k_stage_continuation(&plan, &handoff)
        .expect("same-mesh single-k target should accept the handoff");
    validate_eigen_equilibrium_certificate(&prepared, None, Some(&handoff))
        .expect("post-conversion provided source handoff must be revalidated");
    let (_problem, consumed_m0, relaxation_steps, _observables, _source) =
        materialize_equilibrium(&prepared, &prepared.equilibrium_magnetization, None)
            .expect("provided equilibrium should materialize without relaxation");

    assert_eq!(prepared.equilibrium, EquilibriumSourceIR::Provided);
    assert_eq!(consumed_m0, accepted_m0);
    assert_eq!(relaxation_steps, 0);
}

#[test]
fn accepted_relax_stage_handoff_revalidates_provided_multik_path_and_rejects_sweeps() {
    let mut plan = minimal_native_modal_plan();
    plan.equilibrium = EquilibriumSourceIR::RelaxedInitialState;
    plan.k_sampling = Some(KSamplingIR::Path {
        points: vec![
            KPointIR::gamma(),
            KPointIR {
                label: Some("X".to_string()),
                k_vector: [1.0e7, 0.0, 0.0],
            },
        ],
        samples_per_segment: vec![2],
        closed: false,
    });
    let handoff = relax_handoff_from_completion(&plan, &accepted_relax_completion())
        .expect("a path may reuse the same accepted static relaxation");

    let mut provided = plan.clone();
    provided.equilibrium = EquilibriumSourceIR::Provided;
    provided.equilibrium_magnetization = handoff.equilibrium_magnetization.clone();
    handoff
        .validate_provided_continuation_plan(&provided)
        .expect("provided multi-k continuation must retain the source binding");
    validate_eigen_equilibrium_certificate(&provided, None, Some(&handoff))
        .expect("the shared certificate validator must accept the bound path");
    assert!(
        handoff.validate_target_plan(&provided).is_err(),
        "the pre-conversion validator must not accept a Provided path"
    );

    let mut m0_drift = provided.clone();
    m0_drift.equilibrium_magnetization[0] = [0.0, 1.0, 0.0];
    let error = validate_eigen_equilibrium_certificate(&m0_drift, None, Some(&handoff))
        .expect_err("a provided continuation with forged m0 must fail closed");
    assert!(error.message.contains("equilibrium_content_mismatch"));

    let mut material_drift = provided.clone();
    material_drift.material.saturation_magnetisation *= 1.01;
    let error = validate_eigen_equilibrium_certificate(&material_drift, None, Some(&handoff))
        .expect_err("a provided continuation with material drift must fail closed");
    assert!(error.message.contains("equilibrium_material_signature_mismatch"));

    let mut static_drift = provided.clone();
    static_drift.external_field = Some([1.0, 0.0, 0.0]);
    let error = validate_eigen_equilibrium_certificate(&static_drift, None, Some(&handoff))
        .expect_err("a provided continuation with static-field drift must fail closed");
    assert!(error
        .message
        .contains("equilibrium_static_physics_signature_mismatch"));

    let mut boundary_drift = provided.clone();
    boundary_drift.air_box_config = Some(fullmag_ir::AirBoxConfigIR {
        factor: 2.0,
        grading: 1.0,
        boundary_marker: 99,
        bc_kind: None,
        robin_beta_mode: None,
        robin_beta_factor: None,
        shape: None,
        factor_source: None,
        boundary_marker_source: None,
    });
    let error = validate_eigen_equilibrium_certificate(&boundary_drift, None, Some(&handoff))
        .expect_err("a provided continuation with boundary drift must fail closed");
    assert!(error.message.contains("equilibrium_boundary_signature_mismatch"));

    let mut mesh_drift = provided.clone();
    mesh_drift.mesh.nodes[0][0] += 1.0e-12;
    let error = validate_eigen_equilibrium_certificate(&mesh_drift, None, Some(&handoff))
        .expect_err("a provided continuation with mesh drift must fail closed");
    assert!(error.message.contains("mesh_identity_mismatch"));

    let mut sweep = provided;
    sweep.bias_field_samples.push(fullmag_ir::FemEigenBiasFieldSamplePlanIR {
        sample_index: 0,
        field_a_per_m: [1.0, 0.0, 0.0],
        equilibrium_policy: fullmag_ir::BiasFieldSweepEquilibriumPolicyIR::RelaxEach,
        continuation_seed: fullmag_ir::BiasFieldSweepContinuationSeedIR::InitialState,
        execution: exact_k0_resolution(fullmag_ir::ExecutionDevice::Cpu),
    });
    let error = validate_eigen_equilibrium_certificate(&sweep, None, Some(&handoff))
        .expect_err("a provided continuation must not reuse one m0 for a field sweep");
    assert!(error
        .message
        .contains("provided_continuation_rejects_bias_field_sweep"));
}

#[test]
fn accepted_relax_stage_handoff_preserves_exact_equilibrium_after_state_normalization() {
    let mut plan = minimal_native_modal_plan();
    plan.equilibrium = EquilibriumSourceIR::RelaxedInitialState;
    plan.k_sampling = Some(KSamplingIR::Single {
        k_vector: [0.0, 0.0, 0.0],
    });
    let scale = 1.0 + 5.0e-9;
    let accepted_m0 = vec![[0.6 * scale, 0.8 * scale, 0.0]; plan.mesh.nodes.len()];
    plan.equilibrium_magnetization = accepted_m0.clone();
    let source_mesh = crate::types::FemMeshPayload::from(&plan);
    let source_plan = relax_source_plan_from_eigen(&plan);
    let handoff = AcceptedFemRelaxStageHandoff::from_completed_relax(
        "run-relax",
        "stage-000",
        "flat_relax",
        true,
        &source_plan,
        &source_mesh,
        &accepted_relax_completion(),
        accepted_m0.clone(),
        certified_fields(source_mesh.nodes.len()),
    )
    .expect("accepted relax completion should create a typed handoff");

    let prepared = prepare_single_k_stage_continuation(&plan, &handoff)
        .expect("same-mesh single-k target should accept the handoff");
    let (_problem, consumed_m0, _steps, _observables, _source) = materialize_equilibrium(
        &prepared,
        &prepared.equilibrium_magnetization,
        Some(&handoff),
    )
    .expect("provided continuation equilibrium should materialize without relaxation");

    assert_eq!(consumed_m0, accepted_m0);
}

#[test]
fn accepted_relax_stage_handoff_rejects_digest_valid_but_physically_forged_static_fields() {
    let mut plan = minimal_native_modal_plan();
    plan.equilibrium = EquilibriumSourceIR::RelaxedInitialState;
    let node_count = plan.mesh.nodes.len();
    let zeros = vec![[0.0, 0.0, 0.0]; node_count];
    let forged_external = vec![[1.0, 0.0, 0.0]; node_count];
    let forged_fields = crate::types::CertifiedFemEquilibriumFields::from_fields(
        zeros.clone(),
        zeros.clone(),
        forged_external.clone(),
        forged_external,
        vec![0.0; node_count],
    )
    .expect("internally coherent forged fields should have a valid content digest");
    let source_plan = relax_source_plan_from_eigen(&plan);
    let handoff = AcceptedFemRelaxStageHandoff::from_completed_relax(
        "run-relax",
        "stage-000",
        "flat_relax",
        true,
        &source_plan,
        &crate::types::FemMeshPayload::from(&plan),
        &accepted_relax_completion(),
        plan.equilibrium_magnetization.clone(),
        forged_fields,
    )
    .expect("the handoff hash contract alone cannot prove the physical field values");

    let error = materialize_equilibrium(&plan, &plan.equilibrium_magnetization, Some(&handoff))
        .expect_err("independent field recomputation must reject a physically forged handoff");

    assert!(
        error
            .message
            .contains("relax_stage_handoff_h_ext0_recompute_mismatch"),
        "unexpected rejection: {}",
        error.message
    );
}

#[test]
fn shared_domain_handoff_compares_uniform_external_field_only_on_magnetic_nodes() {
    let mut plan = minimal_native_modal_plan();
    add_minimal_shared_domain_periodic_airbox(&mut plan);
    plan.equilibrium = EquilibriumSourceIR::RelaxedInitialState;
    plan.external_field = Some([7_957.747_154_594_77, 0.0, 0.0]);
    let topology = MeshTopology::from_ir(&plan.mesh).unwrap();
    let node_count = topology.n_nodes;
    let zeros = vec![[0.0, 0.0, 0.0]; node_count];
    let uniform_external = vec![plan.external_field.unwrap(); node_count];
    let fields = crate::types::CertifiedFemEquilibriumFields::from_fields(
        zeros.clone(),
        zeros.clone(),
        uniform_external.clone(),
        uniform_external,
        vec![0.0; node_count],
    )
    .unwrap();
    let source_plan = relax_source_plan_from_eigen(&plan);
    let handoff = AcceptedFemRelaxStageHandoff::from_completed_relax(
        "run-relax",
        "stage-000",
        "flat_relax",
        true,
        &source_plan,
        &crate::types::FemMeshPayload::from(&plan),
        &accepted_relax_completion(),
        plan.equilibrium_magnetization.clone(),
        fields,
    )
    .unwrap();

    assert!(topology
        .magnetic_node_volumes
        .iter()
        .any(|volume| *volume == 0.0));
    materialize_equilibrium(&plan, &plan.equilibrium_magnetization, Some(&handoff))
        .expect("air-only H_ext representation must not invalidate a magnetic-DOF handoff");

    let magnetic_node = topology
        .magnetic_node_volumes
        .iter()
        .position(|volume| *volume > 0.0)
        .unwrap();
    let mut forged_handoff = handoff.clone();
    forged_handoff.certified_fields.h_ext_a_per_m[magnetic_node][0] += 1.0;
    forged_handoff.certified_fields.h_eff_a_per_m[magnetic_node][0] += 1.0;
    forged_handoff.certified_fields = crate::types::CertifiedFemEquilibriumFields::from_fields(
        forged_handoff.certified_fields.h_ex_a_per_m.clone(),
        forged_handoff.certified_fields.h_demag_a_per_m.clone(),
        forged_handoff.certified_fields.h_ext_a_per_m.clone(),
        forged_handoff.certified_fields.h_eff_a_per_m.clone(),
        forged_handoff.certified_fields.phi_a.clone(),
    )
    .unwrap();
    let error = materialize_equilibrium(
        &plan,
        &plan.equilibrium_magnetization,
        Some(&forged_handoff),
    )
    .expect_err("a forged magnetic-node H_ext value must remain fail-closed");
    assert!(error
        .message
        .contains("relax_stage_handoff_h_ext0_recompute_mismatch"));
}

#[test]
fn shared_domain_linearization_does_not_compare_periodic_phi0_with_open_reference_problem() {
    let mut plan = minimal_native_modal_plan();
    add_minimal_shared_domain_periodic_airbox(&mut plan);
    plan.equilibrium = EquilibriumSourceIR::Provided;
    let topology = MeshTopology::from_ir(&plan.mesh).unwrap();
    let node_count = topology.n_nodes;
    let zeros = vec![[0.0, 0.0, 0.0]; node_count];
    let forged_fields = crate::types::CertifiedFemEquilibriumFields::from_fields(
        zeros.clone(),
        zeros.clone(),
        zeros.clone(),
        zeros,
        vec![1.0; node_count],
    )
    .expect("internally coherent forged potential should have a valid content digest");
    let source_plan = relax_source_plan_from_eigen(&plan);
    let handoff = AcceptedFemRelaxStageHandoff::from_completed_relax(
        "run-relax",
        "stage-000",
        "flat_relax",
        true,
        &source_plan,
        &crate::types::FemMeshPayload::from(&plan),
        &accepted_relax_completion(),
        plan.equilibrium_magnetization.clone(),
        forged_fields,
    )
    .unwrap();
    let material = MaterialParameters::new(
        plan.material.saturation_magnetisation,
        plan.material.exchange_stiffness,
        plan.material.damping,
    )
    .unwrap();
    let dynamics = LlgConfig::new(plan.gyromagnetic_ratio, TimeIntegrator::RK23).unwrap();
    let problem = FemLlgProblem::with_terms(
        topology.clone(),
        material,
        dynamics,
        EffectiveFieldTerms {
            exchange: plan.enable_exchange,
            external_field: plan.external_field,
            ..EffectiveFieldTerms::default()
        },
    );
    let state = problem
        .new_state(handoff.equilibrium_magnetization.clone())
        .unwrap();
    let observables = problem.observe(&state).unwrap();

    let linearization = build_shared_domain_linearization_state(
        &plan,
        &topology,
        &problem,
        None,
        Some(&handoff),
        &handoff.equilibrium_magnetization,
        &observables,
    )
    .expect("periodic native phi0 must not be compared with an open reference problem");

    assert_eq!(linearization.phi0, handoff.certified_fields.phi_a);
}

#[test]
fn tangent_leakage_publishes_fe_mass_weighted_relative_l2() {
    let equilibrium = vec![[0.0, 0.0, 1.0]; 2];
    let real = vec![[1.0, 0.0, 1.0], [1.0, 0.0, 0.0]];
    let imag = vec![[0.0, 0.0, 0.0]; 2];
    let active_nodes = vec![0usize, 1usize];
    let weights = vec![1.0, 9.0];

    let (mean_abs, max_abs, weighted_relative_l2) =
        mode_tangent_leakage(&equilibrium, &real, &imag, &active_nodes, Some(&weights));

    assert!((mean_abs - 0.25).abs() < 1.0e-15);
    assert_eq!(max_abs, 1.0);
    assert!(
        (weighted_relative_l2.unwrap() - (1.0_f64 / 11.0).sqrt()).abs() < 1.0e-15,
        "weighted leakage must use the FE mass in both numerator and mode norm"
    );
    assert!(
        mode_tangent_leakage(
            &equilibrium,
            &real,
            &imag,
            &active_nodes,
            Some(&weights[..1]),
        )
        .2
        .is_none(),
        "a malformed FE mass view must not produce an unweighted substitute"
    );
}

#[test]
fn gpu_stage_handoff_rejects_plan_outside_native_shared_domain_lane_before_progress() {
    let mut plan = minimal_native_modal_plan();
    add_minimal_shared_domain_periodic_airbox(&mut plan);
    plan.operator.kind = fullmag_ir::EigenOperatorIR::Full2x2;
    plan.operator.include_demag = true;
    plan.enable_demag = true;
    plan.damping_policy = EigenDampingPolicyIR::Ignore;
    plan.target = fullmag_ir::EigenTargetIR::Nearest {
        frequency_hz: 2.0e9,
    };
    plan.precision = fullmag_ir::ExecutionPrecision::Single;
    let handoff = relax_handoff_from_completion(&plan, &accepted_relax_completion())
        .expect("accepted completion should create a typed handoff");
    let mut progress_event_count = 0usize;
    let mut progress = |_event: FemEigenProgress| {
        progress_event_count += 1;
        StepAction::Stop
    };

    let error = execute_gpu_fem_eigen_with_progress_and_stage_handoff(
        &plan,
        &[],
        Some(&mut progress),
        &handoff,
        0,
        None,
    )
    .expect_err("an unsupported prepared GPU plan must fail before solver execution");

    assert_eq!(
        error.message,
        "relax_to_eigen_handoff_requires_shared_domain_modal_execution"
    );
    assert_eq!(progress_event_count, 0);
}

#[test]
fn equilibrium_artifact_v7_writer_preserves_stage_handoff_certificate() {
    let mut plan = minimal_native_modal_plan();
    add_minimal_shared_domain_periodic_airbox(&mut plan);
    plan.equilibrium = EquilibriumSourceIR::Provided;
    let completion = accepted_relax_completion();
    let topology = MeshTopology::from_ir(&plan.mesh).unwrap();
    let (problem, equilibrium, _steps, observables, _source) =
        materialize_equilibrium(&plan, &plan.equilibrium_magnetization, None)
            .expect("the fixture equilibrium must support an independent static-field evaluation");
    let phi0 = problem.demag_potential_from_vectors(&equilibrium).unwrap();
    let certified = crate::types::CertifiedFemEquilibriumFields::from_fields(
        observables.exchange_field.clone(),
        observables.demag_field.clone(),
        observables.external_field.clone(),
        observables.effective_field.clone(),
        phi0,
    )
    .unwrap();
    let handoff = AcceptedFemRelaxStageHandoff::from_completed_relax(
        "run-relax",
        "stage-000",
        "flat_relax",
        true,
        &relax_source_plan_from_eigen(&plan),
        &crate::types::FemMeshPayload::from(&plan),
        &completion,
        equilibrium.clone(),
        certified,
    )
    .expect("accepted completion should create a physically consistent certified handoff");

    let linearization = build_shared_domain_linearization_state(
        &plan,
        &topology,
        &problem,
        None,
        Some(&handoff),
        &equilibrium,
        &observables,
    )
    .unwrap();

    assert_eq!(
        linearization.equilibrium_artifact["acceptance_certificate"],
        serde_json::json!({
            "criterion": "torque",
            "metric_kind": "max_torque_apm",
            "metric_value": completion.metric_value.unwrap(),
            "threshold": completion.threshold.unwrap(),
            "unit": "A/m",
            "status": "completed",
            "converged": true,
            "stop_reason": "torque",
            "completion_sha256": handoff.completion_sha256,
        })
    );
}

#[test]
fn accepted_relax_stage_handoff_is_fail_closed_for_completion_mesh_and_m0_drift() {
    let mut plan = minimal_native_modal_plan();
    plan.equilibrium = EquilibriumSourceIR::RelaxedInitialState;
    plan.k_sampling = Some(KSamplingIR::Single {
        k_vector: [0.0, 0.0, 0.0],
    });
    let accepted_m0 = plan.equilibrium_magnetization.clone();
    let source_mesh = crate::types::FemMeshPayload::from(&plan);
    let source_plan = relax_source_plan_from_eigen(&plan);

    let error = AcceptedFemRelaxStageHandoff::from_completed_relax(
        "run-relax",
        "stage-000",
        "flat_run",
        false,
        &source_plan,
        &source_mesh,
        &accepted_relax_completion(),
        accepted_m0.clone(),
        certified_fields(source_mesh.nodes.len()),
    )
    .expect_err("a non-relaxation source stage must not create a handoff");
    assert!(error.message.contains("invalid_source_stage"));

    let mut rejected_completion = accepted_relax_completion();
    rejected_completion.converged = false;
    let error = AcceptedFemRelaxStageHandoff::from_completed_relax(
        "run-relax",
        "stage-000",
        "flat_relax",
        true,
        &source_plan,
        &source_mesh,
        &rejected_completion,
        accepted_m0.clone(),
        certified_fields(source_mesh.nodes.len()),
    )
    .expect_err("unaccepted completion must not create a handoff");
    assert!(error.message.contains("completion_not_accepted"));

    let handoff = AcceptedFemRelaxStageHandoff::from_completed_relax(
        "run-relax",
        "stage-000",
        "flat_relax",
        true,
        &source_plan,
        &source_mesh,
        &accepted_relax_completion(),
        accepted_m0.clone(),
        certified_fields(source_mesh.nodes.len()),
    )
    .expect("accepted completion should create a handoff");

    let mut topology_drift = plan.clone();
    topology_drift.mesh.set_tet4_cells(vec![[0, 2, 1, 3]]);
    let error = prepare_single_k_stage_continuation(&topology_drift, &handoff)
        .expect_err("same node count with changed indexing must fail");
    assert!(error.message.contains("mesh_identity_mismatch"));

    let mut m0_drift = plan.clone();
    m0_drift.equilibrium_magnetization[0] = [0.0, 0.0, 1.0];
    let error = prepare_single_k_stage_continuation(&m0_drift, &handoff)
        .expect_err("changed equilibrium content must fail");
    assert!(error.message.contains("equilibrium_content_mismatch"));
}

#[test]
fn accepted_relax_stage_handoff_binds_summary_and_mode_provenance() {
    let mut plan = minimal_native_modal_plan();
    plan.equilibrium = EquilibriumSourceIR::RelaxedInitialState;
    plan.k_sampling = Some(KSamplingIR::Single {
        k_vector: [0.0, 0.0, 0.0],
    });
    let source_mesh = crate::types::FemMeshPayload::from(&plan);
    let source_plan = relax_source_plan_from_eigen(&plan);
    let handoff = AcceptedFemRelaxStageHandoff::from_completed_relax(
        "run-relax",
        "stage-000",
        "flat_relax",
        true,
        &source_plan,
        &source_mesh,
        &accepted_relax_completion(),
        plan.equilibrium_magnetization.clone(),
        certified_fields(source_mesh.nodes.len()),
    )
    .expect("accepted completion should create a handoff");
    let mut run = ExecutedRun {
        result: RunResult {
            status: RunStatus::Completed,
            steps: Vec::new(),
            final_magnetization: plan.equilibrium_magnetization.clone(),
            completion: None,
        },
        initial_magnetization: plan.equilibrium_magnetization.clone(),
        field_snapshots: Vec::new(),
        field_snapshot_count: 0,
        auxiliary_artifacts: vec![
            json_artifact(
                "eigen/metadata/eigen_summary.json",
                &serde_json::json!({
                    "equilibrium_source": "provided",
                    "relaxation_steps": 0,
                    "solver_diagnostics": {},
                    "modes": [{"index": 0}],
                }),
            )
            .unwrap(),
            json_artifact(
                "eigen/modes/mode_0000.json",
                &serde_json::json!({"index": 0}),
            )
            .unwrap(),
            json_artifact(
                "eigen/diagnostics/solver.v1.json",
                &serde_json::json!({"solver_adapter": "test"}),
            )
            .unwrap(),
            json_artifact(
                "eigen/spectrum.v3.json",
                &serde_json::json!({
                    "schema_version": "eigen_spectrum.v3",
                    "samples": [{
                        "sample_index": 0,
                        "modes": [{"raw_mode_index": 0}]
                    }]
                }),
            )
            .unwrap(),
        ],
        provenance: ExecutionProvenance::default(),
    };

    bind_stage_continuation_artifacts(&mut run, &plan, &handoff)
        .expect("accepted handoff should bind artifacts");
    let summary: serde_json::Value =
        serde_json::from_slice(&run.auxiliary_artifacts[0].bytes).unwrap();
    let mode: serde_json::Value =
        serde_json::from_slice(&run.auxiliary_artifacts[1].bytes).unwrap();
    let solver: serde_json::Value =
        serde_json::from_slice(&run.auxiliary_artifacts[2].bytes).unwrap();
    let spectrum_v3: serde_json::Value =
        serde_json::from_slice(&run.auxiliary_artifacts[3].bytes).unwrap();

    assert_eq!(
        summary["equilibrium_source"]["handoff"],
        "stage_continuation"
    );
    assert_eq!(
        summary["equilibrium_source"]["content_sha256"],
        handoff.content_sha256()
    );
    assert_eq!(
        mode["relax_to_eigen_handoff_sha256"],
        handoff.content_sha256()
    );
    assert_eq!(
        mode["source_mesh_topology_sha256"],
        plan.mesh.mixed_topology_fingerprint_v3().unwrap()
    );
    assert_eq!(
        mode["relax_to_eigen_source_mesh_topology_sha256"],
        handoff.source_mesh_topology_sha256
    );
    assert_eq!(
        summary["solver_diagnostics"]["source_mesh_topology_sha256"],
        plan.mesh.mixed_topology_fingerprint_v3().unwrap()
    );
    assert_eq!(
        summary["solver_diagnostics"]["relax_to_eigen_source_mesh_topology_sha256"],
        handoff.source_mesh_topology_sha256
    );
    assert_eq!(
        summary["modes"][0]["relax_to_eigen_handoff_sha256"],
        handoff.content_sha256()
    );
    assert_eq!(
        summary["modes"][0]["source_mesh_topology_sha256"],
        plan.mesh.mixed_topology_fingerprint_v3().unwrap()
    );
    assert_eq!(
        summary["modes"][0]["relax_to_eigen_source_mesh_topology_sha256"],
        handoff.source_mesh_topology_sha256
    );
    assert_eq!(
        solver["relax_to_eigen_handoff_sha256"],
        handoff.content_sha256()
    );
    assert_eq!(
        solver["source_mesh_topology_sha256"],
        plan.mesh.mixed_topology_fingerprint_v3().unwrap()
    );
    assert_eq!(
        solver["relax_to_eigen_source_mesh_topology_sha256"],
        handoff.source_mesh_topology_sha256
    );
    assert_eq!(
        spectrum_v3["samples"][0]["modes"][0]["relax_to_eigen_handoff_sha256"],
        handoff.content_sha256()
    );
    assert_eq!(
        spectrum_v3["samples"][0]["modes"][0]["source_mesh_topology_sha256"],
        plan.mesh.mixed_topology_fingerprint_v3().unwrap()
    );
    assert_eq!(
        spectrum_v3["samples"][0]["modes"][0]["relax_to_eigen_source_mesh_topology_sha256"],
        handoff.source_mesh_topology_sha256
    );
    assert_eq!(
        summary["solver_diagnostics"]["relax_to_eigen_handoff"]["source_run_id"],
        "run-relax"
    );
    assert_eq!(
        summary["solver_diagnostics"]["relax_to_eigen_handoff"]["source_stage_id"],
        "stage-000"
    );
    assert_eq!(
        summary["solver_diagnostics"]["relax_to_eigen_handoff"]["source_stage_kind"],
        "flat_relax"
    );
}

#[test]
fn accepted_relax_handoff_round_trips_through_summary_provenance() {
    let plan = minimal_native_modal_plan();
    let equilibrium = plan.equilibrium_magnetization.clone();
    let expected = AcceptedFemEigenEquilibriumHandoff::from_accepted_linearization(
        &plan,
        equilibrium.clone(),
        format!("sha256:{}", "a".repeat(64)),
        format!("sha256:{}", "b".repeat(64)),
    )
    .expect("accepted linearization should produce a handoff");
    let diagnostics = serde_json::json!({
        "source_mesh_topology_sha256": plan.mesh.mixed_topology_fingerprint_v3().unwrap(),
        "relax_to_eigen_source_mesh_topology_sha256": expected.source_mesh_topology_sha256(),
        "relax_to_eigen_handoff_sha256": expected.content_sha256(),
        "equilibrium_artifact_sha256": expected.equilibrium_artifact_sha256,
        "linearization_state_sha256": expected.linearization_state_sha256,
        "relax_to_eigen_handoff": expected.provenance_json(),
    });
    let run = ExecutedRun {
        result: RunResult {
            status: RunStatus::Completed,
            steps: Vec::new(),
            final_magnetization: equilibrium,
            completion: None,
        },
        initial_magnetization: Vec::new(),
        field_snapshots: Vec::new(),
        field_snapshot_count: 0,
        auxiliary_artifacts: vec![json_artifact(
            "eigen/metadata/eigen_summary.json",
            &serde_json::json!({"solver_diagnostics": diagnostics}),
        )
        .expect("summary fixture should serialize")],
        provenance: ExecutionProvenance::default(),
    };

    let restored = accepted_relax_to_eigen_handoff_from_run(&plan, &run)
        .expect("summary provenance should restore the exact handoff");

    assert_eq!(restored.content_sha256(), expected.content_sha256());
    assert_eq!(
        restored.source_mesh_topology_sha256(),
        expected.source_mesh_topology_sha256()
    );
}

#[test]
fn accepted_relax_handoff_promotes_stage_provenance_for_path_reuse() {
    let plan = minimal_native_modal_plan();
    let equilibrium = plan.equilibrium_magnetization.clone();
    let equilibrium_artifact = format!("sha256:{}", "a".repeat(64));
    let linearization_state = format!("sha256:{}", "b".repeat(64));
    let stage_handoff_content = format!("sha256:{}", "c".repeat(64));
    let source_topology = plan
        .mesh
        .mixed_topology_fingerprint_v3()
        .expect("fixture topology should be fingerprintable");
    assert_ne!(source_topology, plan.mesh.topology_fingerprint_v6());
    let diagnostics = serde_json::json!({
        "source_mesh_topology_sha256": plan.mesh.mixed_topology_fingerprint_v3().unwrap(),
        "relax_to_eigen_source_mesh_topology_sha256": source_topology,
        "relax_to_eigen_handoff_sha256": stage_handoff_content,
        "equilibrium_artifact_sha256": equilibrium_artifact,
        "linearization_state_sha256": linearization_state,
        "relax_to_eigen_handoff": {
            "schema_version": "AcceptedFemRelaxStageHandoff.v3",
            "source_mesh_topology_sha256": source_topology,
            "content_sha256": stage_handoff_content,
        },
    });
    let run = ExecutedRun {
        result: RunResult {
            status: RunStatus::Completed,
            steps: Vec::new(),
            final_magnetization: equilibrium,
            completion: None,
        },
        initial_magnetization: Vec::new(),
        field_snapshots: Vec::new(),
        field_snapshot_count: 0,
        auxiliary_artifacts: vec![json_artifact(
            "eigen/metadata/eigen_summary.json",
            &serde_json::json!({"solver_diagnostics": diagnostics}),
        )
        .expect("summary fixture should serialize")],
        provenance: ExecutionProvenance::default(),
    };

    let restored = accepted_relax_to_eigen_handoff_from_run(&plan, &run)
        .expect("accepted stage handoff should be promoted for path reuse");

    assert_eq!(
        restored.source_mesh_topology_sha256(),
        plan.mesh.topology_fingerprint_v6()
    );
    assert_ne!(restored.content_sha256(), stage_handoff_content);
}

#[test]
fn k_path_reuses_original_relax_certificate_for_every_wavevector() {
    let plan = minimal_native_modal_plan();
    let handoff = relax_handoff_from_completion(&plan, &accepted_relax_completion())
        .expect("accepted relaxation should create a reusable path certificate");

    assert!(
        super::eigen_path::relax_stage_handoff_for_path_sample(&plan, Some(&handoff)).is_some(),
        "a k path must retain the accepted Relax evidence after its first sample"
    );
    assert!(
        !super::eigen_path::reuse_promoted_eigen_handoff(true, true),
        "the promoted Eigen identity must not change a stage-certified point to Provided"
    );
    assert!(
        super::eigen_path::reuse_promoted_eigen_handoff(false, true),
        "artifact-backed paths without a Relax-stage certificate may reuse the promoted identity"
    );

    let mut field_sweep = plan;
    field_sweep.bias_field_samples = vec![bias_field_sample(
        0,
        [10_000.0, 0.0, 0.0],
        fullmag_ir::BiasFieldSweepEquilibriumPolicyIR::RelaxEach,
        fullmag_ir::BiasFieldSweepContinuationSeedIR::InitialState,
    )];
    assert!(
        super::eigen_path::relax_stage_handoff_for_path_sample(&field_sweep, Some(&handoff))
            .is_none(),
        "a field sweep must compute and certify its own equilibrium per sample"
    );
}

#[test]
fn native_modal_progress_json_maps_to_runtime_progress() {
    let event = native_modal_progress_event(
            r#"{"schema_version":"fem_frequency_domain_progress.v1","solver_phase":"solving_shift_invert","candidate_mode_count":4,"accepted_mode_count":2,"outer_iteration":7,"max_outer_iterations":300,"linear_iteration":11,"current_residual_relative_l2":1.25e-9}"#,
            NATIVE_CPU_MODAL_WINDOW_SOLVER_KIND,
            12,
            24,
            3,
        )
        .expect("valid native progress should map");
    assert_eq!(event.phase, "solving_native_shift_invert");
    assert_eq!(event.candidate_modes, 4);
    assert_eq!(event.computed_modes, 2);
    assert_eq!(event.iteration, Some(7));
    assert_eq!(event.max_iterations, Some(300));
    assert_eq!(event.residual, Some(1.25e-9));
    assert!(native_modal_progress_event("not-json", "solver", 1, 2, 1).is_none());
}

#[test]
fn native_modal_window_progress_exposes_phase_and_global_subwindow_position() {
    let event = native_modal_progress_event(
        r#"{"schema_version":"fem_frequency_domain_progress.v1","solver_phase":"solving_shift_invert","window_phase":"refinement","current_subwindow":23,"total_subwindows":50,"candidate_mode_count":8,"accepted_mode_count":4,"outer_iteration":17,"max_outer_iterations":300,"current_residual_relative_l2":2.5e-10,"subwindow_elapsed_seconds":12.5,"window_elapsed_seconds":640.0}"#,
        NATIVE_CPU_MODAL_WINDOW_SOLVER_KIND,
        5_156,
        10_312,
        8,
    )
    .expect("valid native window progress should map");

    assert_eq!(event.phase, "solving_native_frequency_window_refinement");
    assert_eq!(event.iteration, Some(17));
    assert_eq!(event.max_iterations, Some(300));
    assert_eq!(event.current_subwindow, Some(23));
    assert_eq!(event.total_subwindows, Some(50));
    assert!((event.percent - 55.7).abs() < 1.0e-12);
    assert_eq!(event.candidate_modes, 8);
    assert_eq!(event.computed_modes, 4);
    assert_eq!(event.residual, Some(2.5e-10));
}

#[test]
fn bias_field_sweep_relax_each_always_starts_from_plan_initial_state() {
    let mut plan = minimal_native_modal_plan();
    plan.equilibrium = EquilibriumSourceIR::Provided;
    let base_initial = plan.equilibrium_magnetization.clone();
    let previous = vec![[0.0, 1.0, 0.0]; base_initial.len()];
    let sample = bias_field_sample(
        0,
        [20_000.0, 0.0, 0.0],
        fullmag_ir::BiasFieldSweepEquilibriumPolicyIR::RelaxEach,
        fullmag_ir::BiasFieldSweepContinuationSeedIR::InitialState,
    );

    let prepared = prepare_bias_field_sample_plan(&plan, &sample, &base_initial, Some(&previous))
        .expect("relax_each sample should prepare without a native solve");

    assert_eq!(prepared.external_field, Some(sample.field_a_per_m));
    assert_eq!(
        prepared.equilibrium,
        EquilibriumSourceIR::RelaxedInitialState
    );
    assert_eq!(prepared.equilibrium_magnetization, base_initial);
}

#[test]
fn bias_field_sweep_continuation_uses_previous_accepted_equilibrium() {
    let plan = minimal_native_modal_plan();
    let base_initial = plan.equilibrium_magnetization.clone();
    let previous = vec![[0.0, 1.0, 0.0]; base_initial.len()];
    let sample = bias_field_sample(
        1,
        [40_000.0, 0.0, 0.0],
        fullmag_ir::BiasFieldSweepEquilibriumPolicyIR::Continuation,
        fullmag_ir::BiasFieldSweepContinuationSeedIR::PreviousAcceptedEquilibrium,
    );

    let prepared = prepare_bias_field_sample_plan(&plan, &sample, &base_initial, Some(&previous))
        .expect("continuation sample should prepare without a native solve");

    assert_eq!(
        prepared.equilibrium,
        EquilibriumSourceIR::RelaxedInitialState
    );
    assert_eq!(prepared.equilibrium_magnetization, previous);
}

#[test]
fn bias_field_sweep_continuation_initial_state_bootstraps_from_plan_initial() {
    let plan = minimal_native_modal_plan();
    let base_initial = plan.equilibrium_magnetization.clone();
    let sample = bias_field_sample(
        0,
        [20_000.0, 0.0, 0.0],
        fullmag_ir::BiasFieldSweepEquilibriumPolicyIR::Continuation,
        fullmag_ir::BiasFieldSweepContinuationSeedIR::InitialState,
    );

    let prepared = prepare_bias_field_sample_plan(&plan, &sample, &base_initial, None)
        .expect("initial-state continuation should prepare without a native solve");

    assert_eq!(
        prepared.equilibrium,
        EquilibriumSourceIR::RelaxedInitialState
    );
    assert_eq!(prepared.equilibrium_magnetization, base_initial);
}

#[test]
fn bias_field_sweep_accepts_finite_zero_field_sample() {
    let mut plan = minimal_native_modal_plan();
    plan.bias_field_samples = vec![bias_field_sample(
        0,
        [0.0, 0.0, 0.0],
        fullmag_ir::BiasFieldSweepEquilibriumPolicyIR::RelaxEach,
        fullmag_ir::BiasFieldSweepContinuationSeedIR::InitialState,
    )];

    let samples = validate_bias_field_samples(&plan)
        .expect("a finite zero bias field is a legal physical sample");
    assert_eq!(samples[0].field_a_per_m, [0.0, 0.0, 0.0]);
}

#[test]
fn bias_field_sweep_rejects_relax_each_with_previous_seed() {
    let mut plan = minimal_native_modal_plan();
    plan.bias_field_samples = vec![bias_field_sample(
        0,
        [20_000.0, 0.0, 0.0],
        fullmag_ir::BiasFieldSweepEquilibriumPolicyIR::RelaxEach,
        fullmag_ir::BiasFieldSweepContinuationSeedIR::PreviousAcceptedEquilibrium,
    )];

    let error = validate_bias_field_samples(&plan)
        .expect_err("relax_each must not silently ignore continuation seed");
    assert!(error.message.contains("use initial_state"));
}

#[test]
fn bias_field_sweep_stops_before_merge_on_cancelled_sample() {
    assert!(!bias_field_sample_is_complete(RunStatus::Cancelled));
    assert!(!bias_field_sample_is_complete(RunStatus::Paused));
    assert!(bias_field_sample_is_complete(RunStatus::Completed));
}

#[test]
fn cancelled_bias_field_sample_preserves_interrupted_partial_artifact() {
    let run = ExecutedRun {
        result: RunResult {
            status: RunStatus::Cancelled,
            steps: Vec::new(),
            final_magnetization: Vec::new(),
            completion: None,
        },
        initial_magnetization: Vec::new(),
        field_snapshots: Vec::new(),
        field_snapshot_count: 0,
        auxiliary_artifacts: vec![
            json_artifact(
                "eigen/partial.v1.json",
                &serde_json::json!({
                    "schema_version": "fem_k0_modal_partial.v1",
                    "complete": false,
                }),
            )
            .expect("partial artifact fixture should serialize"),
            json_artifact(
                "eigen/spectrum.v2.json",
                &serde_json::json!({
                    "schema_version": "eigen_spectrum.v2",
                    "complete": true,
                    "samples": []
                }),
            )
            .expect("spectrum artifact fixture should serialize"),
        ],
        provenance: ExecutionProvenance::default(),
    };

    let preserved = preserve_interrupted_bias_field_sweep_run(
        run,
        3,
        1,
        1,
        fullmag_ir::BiasFieldSweepEquilibriumPolicyIR::Continuation,
        fullmag_ir::BiasFieldSweepContinuationSeedIR::PreviousAcceptedEquilibrium,
    )
    .expect("cancelled sample should preserve a partial artifact");
    let partial = preserved
        .auxiliary_artifacts
        .iter()
        .find(|artifact| artifact.relative_path == "eigen/partial.v1.json")
        .and_then(|artifact| serde_json::from_slice::<serde_json::Value>(&artifact.bytes).ok())
        .expect("preserved partial artifact should be valid JSON");
    assert_eq!(partial["status"], "interrupted");
    assert_eq!(partial["complete"], false);
    assert_eq!(partial["field_sweep"]["requested_sample_count"], 3);
    assert_eq!(partial["field_sweep"]["completed_sample_count"], 1);
    assert_eq!(partial["field_sweep"]["interrupted_sample_index"], 1);
    assert_eq!(
        partial["field_sweep"]["continuation_seed"],
        "previous_accepted_equilibrium"
    );
    let spectrum = preserved
        .auxiliary_artifacts
        .iter()
        .find(|artifact| artifact.relative_path == "eigen/spectrum.v2.json")
        .and_then(|artifact| serde_json::from_slice::<serde_json::Value>(&artifact.bytes).ok())
        .expect("spectrum artifact should remain valid JSON");
    assert_eq!(spectrum["status"], "interrupted");
    assert_eq!(spectrum["complete"], false);
    assert_eq!(preserved.result.status, RunStatus::Cancelled);
}

fn bias_field_sweep_run_fixture(sample_index: usize, status: RunStatus) -> ExecutedRun {
    let mode_field_id = format!("analysis:eigen:sample-{sample_index:04}:mode-0000");
    let mode_field_resource_key =
        format!("/v2/sessions/current/data/fields/{mode_field_id}/samples/vector");
    let spectrum_mode = serde_json::json!({
        "raw_mode_index": 0,
        "frequency_hz": 1.0e9 + sample_index as f64,
        "angular_frequency_rad_per_s": std::f64::consts::TAU * (1.0e9 + sample_index as f64),
        "mode_field_id": mode_field_id,
        "mode_field_resource_key": mode_field_resource_key,
        "residual_relative_l2": 1.0e-10,
        "equilibrium_artifact_sha256": format!("sha256:{}", "a".repeat(64)),
        "linearization_state_sha256": format!("sha256:{}", "b".repeat(64)),
        "operator_input_signature_sha256": format!("sha256:{}", "c".repeat(64)),
    });
    let spectrum = serde_json::json!({
        "schema_version": "eigen_spectrum.v2",
        "samples": [{
            "sample_index": sample_index,
            "external_field_a_per_m": [20_000.0 * (sample_index + 1) as f64, 0.0, 0.0],
            "mesh_id": "mesh:test",
            "topology_revision": "mesh-rev:test",
            "modes": [spectrum_mode.clone()],
        }],
    });
    let branches = serde_json::json!({
        "schema_version": "eigen_branches.v2",
        "branches": [{
            "branch_id": 0,
            "points": [{"sample_index": sample_index, "raw_mode_index": 0}],
        }],
    });
    let diagnostics = serde_json::json!({
        "schema_version": "frequency_domain_modal_solver_diagnostics.v1",
        "study_product": "modal_eigen",
        "requested_execution": {"backend": "fem", "device": "cpu"},
        "resolved_execution": {"backend": "fem", "device": "cpu"},
    });
    let summary = serde_json::json!({
        "solver_kind": "k0_poisson_airbox_cpu_schur_slepc",
        "modes": [spectrum_mode],
        "solver_diagnostics": diagnostics,
    });
    let manifest = serde_json::json!({
        "schema_version": "frequency_domain_manifest.v1",
        "artifacts": {},
        "resources": {},
    });
    let mut auxiliary_artifacts = vec![
        json_artifact("eigen/spectrum.v2.json", &spectrum).unwrap(),
        json_artifact("eigen/branches.v2.json", &branches).unwrap(),
        json_artifact("eigen/metadata/eigen_summary.json", &summary).unwrap(),
        json_artifact("eigen/diagnostics/solver.v1.json", &diagnostics).unwrap(),
        json_artifact("frequency_domain/manifest.v1.json", &manifest).unwrap(),
        json_artifact(
            format!("eigen/modes/sample_{sample_index:04}/mode_0000.json"),
            &serde_json::json!({
                "mode_field_id": mode_field_id,
                "mode_field_resource_key": mode_field_resource_key,
            }),
        )
        .unwrap(),
        AuxiliaryArtifact {
            relative_path: format!(
                "eigen/mode_fields.zarr/sample_{sample_index:04}/mode_0000/real.bin"
            ),
            bytes: vec![0, 1, 2, 3],
        },
    ];
    if status != RunStatus::Completed {
        auxiliary_artifacts.push(
            json_artifact(
                "eigen/partial.v1.json",
                &serde_json::json!({"status": run_status_label(status), "complete": false}),
            )
            .unwrap(),
        );
    }
    ExecutedRun {
        result: RunResult {
            status,
            steps: Vec::new(),
            final_magnetization: Vec::new(),
            completion: None,
        },
        initial_magnetization: Vec::new(),
        field_snapshots: Vec::new(),
        field_snapshot_count: 0,
        auxiliary_artifacts,
        provenance: ExecutionProvenance::default(),
    }
}

#[test]
fn bias_field_relaxation_decoder_rejects_duplicate_exact_artifact_paths() {
    let mut run = bias_field_sweep_run_fixture(2, RunStatus::Completed);
    let duplicate = AuxiliaryArtifact {
        relative_path: "equilibrium/duplicate-relaxation-payload.json".to_string(),
        bytes: br#"{}"#.to_vec(),
    };
    run.auxiliary_artifacts.push(duplicate.clone());
    run.auxiliary_artifacts.push(duplicate);

    let error = super::eigen_execution::decode_bias_field_relaxation_artifact_with_bytes::<
        serde_json::Value,
    >(
        &run,
        "equilibrium/duplicate-relaxation-payload.json",
        2,
    )
    .expect_err("duplicate exact artifact paths must fail closed");
    assert!(error.message.contains("duplicate artifacts"));
}

#[test]
fn terminal_bias_field_sweep_publishes_only_completed_prefix_with_exact_lifecycle() {
    for (terminal_status, artifact_status, stop_reason, interrupted) in [
        (
            RunStatus::Cancelled,
            "interrupted",
            "cancel_requested",
            true,
        ),
        (RunStatus::Paused, "interrupted", "pause_requested", true),
        (RunStatus::Failed, "corrupt", "failed", false),
    ] {
        let merged = merge_bias_field_sweep_runs(
            vec![
                bias_field_sweep_run_fixture(0, RunStatus::Completed),
                bias_field_sweep_run_fixture(1, terminal_status),
            ],
            3,
            fullmag_ir::BiasFieldSweepEquilibriumPolicyIR::Continuation,
            fullmag_ir::BiasFieldSweepContinuationSeedIR::PreviousAcceptedEquilibrium,
        )
        .expect("terminal sweep should publish a typed partial result");
        let typed = merged
            .auxiliary_artifacts
            .iter()
            .find(|artifact| artifact.relative_path == "eigen/field_sweep.v1.json")
            .and_then(|artifact| serde_json::from_slice::<serde_json::Value>(&artifact.bytes).ok())
            .expect("typed field sweep must always be discoverable");
        assert_eq!(typed["status"], artifact_status);
        assert_eq!(typed["complete"], false);
        assert_eq!(typed["interrupted"], interrupted);
        assert_eq!(typed["stop_reason"], stop_reason);
        assert_eq!(typed["requested_sample_count"], 3);
        assert_eq!(typed["completed_sample_count"], 1);
        assert_eq!(typed["samples"].as_array().map(Vec::len), Some(1));
        assert_eq!(typed["samples"][0]["status"], "complete");
        assert_eq!(typed["samples"][0]["modes"][0]["status"], "complete");
        assert!(typed.get("promotion").is_none());
        assert!(typed.get("promotion_binding").is_none());
        assert!(!merged.auxiliary_artifacts.iter().any(|artifact| {
            artifact
                .relative_path
                .starts_with("eigen/modes/sample_0001/")
        }));
        assert!(!merged.auxiliary_artifacts.iter().any(|artifact| {
            artifact
                .relative_path
                .starts_with("eigen/mode_fields.zarr/sample_0001/")
        }));
        let manifest = merged
            .auxiliary_artifacts
            .iter()
            .find(|artifact| artifact.relative_path == "frequency_domain/manifest.v1.json")
            .and_then(|artifact| serde_json::from_slice::<serde_json::Value>(&artifact.bytes).ok())
            .expect("typed field sweep discovery manifest must be valid");
        assert_eq!(
            manifest["artifacts"]["field_sweep_v1_path"],
            "eigen/field_sweep.v1.json"
        );
        assert_eq!(
            manifest["resources"]["field_sweep_resource_key"],
            "/v2/sessions/current/analysis/frequency-domain/eigen/field-sweep.v1"
        );
    }
}

#[test]
fn failed_bias_field_sweep_finalizer_publishes_completed_prefix_without_terminal_sample() {
    let failure_reason =
        "native FEM modal_eigen production CPU solve failed: injected sample failure";
    let finalized = finalize_failed_bias_field_sweep(
        vec![bias_field_sweep_run_fixture(0, RunStatus::Completed)],
        3,
        fullmag_ir::BiasFieldSweepEquilibriumPolicyIR::Continuation,
        fullmag_ir::BiasFieldSweepContinuationSeedIR::PreviousAcceptedEquilibrium,
        RunError {
            message: failure_reason.to_string(),
        },
    )
    .expect("a failed later sample should publish the completed prefix");

    assert_eq!(finalized.result.status, RunStatus::Failed);
    let completion = finalized
        .result
        .completion
        .as_ref()
        .expect("failed sweep must expose terminal stage lifecycle");
    assert_eq!(completion.status, "failed");
    assert_eq!(
        completion.reason,
        Some(fullmag_ir::StageStopReason::BackendError)
    );
    let typed = finalized
        .auxiliary_artifacts
        .iter()
        .find(|artifact| artifact.relative_path == "eigen/field_sweep.v1.json")
        .and_then(|artifact| serde_json::from_slice::<serde_json::Value>(&artifact.bytes).ok())
        .expect("failed sweep must publish a typed field-sweep artifact");
    assert_eq!(typed["status"], "corrupt");
    assert_eq!(typed["complete"], false);
    assert_eq!(typed["interrupted"], false);
    assert_eq!(typed["stop_reason"], failure_reason);
    assert_eq!(typed["requested_sample_count"], 3);
    assert_eq!(typed["completed_sample_count"], 1);
    assert_eq!(typed["samples"].as_array().map(Vec::len), Some(1));
    assert_eq!(typed["samples"][0]["sample_index"], 0);
    assert!(!finalized.auxiliary_artifacts.iter().any(|artifact| {
        artifact
            .relative_path
            .starts_with("eigen/modes/sample_0001/")
    }));

    let diagnostics = finalized
        .auxiliary_artifacts
        .iter()
        .find(|artifact| artifact.relative_path == "eigen/diagnostics/solver.v1.json")
        .and_then(|artifact| serde_json::from_slice::<serde_json::Value>(&artifact.bytes).ok())
        .expect("failed sweep must preserve typed solver diagnostics");
    assert_eq!(diagnostics["status"], "corrupt");
    assert_eq!(diagnostics["field_sweep"]["run_status"], "failed");
    assert_eq!(diagnostics["field_sweep"]["stop_reason"], failure_reason);
}

#[test]
fn bias_field_sweep_executor_error_finalizes_completed_prefix_without_terminal_sample() {
    let mut plan = minimal_native_modal_plan();
    plan.bias_field_samples = (0..3)
        .map(|sample_index| {
            bias_field_sample(
                sample_index,
                [20_000.0 * f64::from(sample_index + 1), 0.0, 0.0],
                fullmag_ir::BiasFieldSweepEquilibriumPolicyIR::Continuation,
                fullmag_ir::BiasFieldSweepContinuationSeedIR::PreviousAcceptedEquilibrium,
            )
        })
        .collect();
    let failure_reason =
        "native FEM modal_eigen production CPU solve failed: injected sample failure";
    let mut executor_entry_count = 0;
    let finalized =
        execute_bias_field_sweep_with_executor(&plan, |sample_plan, sample_position| {
            executor_entry_count += 1;
            assert_eq!(
                sample_plan.external_field,
                Some(plan.bias_field_samples[sample_position].field_a_per_m)
            );
            if sample_position == 0 {
                let mut completed = bias_field_sweep_run_fixture(0, RunStatus::Completed);
                completed.initial_magnetization = sample_plan.equilibrium_magnetization.clone();
                completed.result.final_magnetization =
                    sample_plan.equilibrium_magnetization.clone();
                return Ok(completed);
            }
            assert_eq!(
                sample_position, 1,
                "no sample may execute after the failure"
            );
            Err(RunError {
                message: failure_reason.to_string(),
            })
        })
        .expect("a later executor error should publish the completed prefix");

    assert_eq!(executor_entry_count, 2);
    assert_eq!(finalized.result.status, RunStatus::Failed);
    let completion = finalized
        .result
        .completion
        .as_ref()
        .expect("failed sweep must expose terminal stage lifecycle");
    assert_eq!(completion.status, "failed");
    assert_eq!(
        completion.reason,
        Some(fullmag_ir::StageStopReason::BackendError)
    );

    let typed = finalized
        .auxiliary_artifacts
        .iter()
        .find(|artifact| artifact.relative_path == "eigen/field_sweep.v1.json")
        .and_then(|artifact| serde_json::from_slice::<serde_json::Value>(&artifact.bytes).ok())
        .expect("failed sweep must publish a typed field-sweep artifact");
    assert_eq!(typed["status"], "corrupt");
    assert_eq!(typed["complete"], false);
    assert_eq!(typed["interrupted"], false);
    assert_eq!(typed["stop_reason"], failure_reason);
    assert_eq!(typed["requested_sample_count"], 3);
    assert_eq!(typed["completed_sample_count"], 1);
    assert_eq!(typed["samples"].as_array().map(Vec::len), Some(1));
    assert_eq!(typed["samples"][0]["sample_index"], 0);
    assert_eq!(typed["samples"][0]["status"], "complete");
    assert_eq!(typed["samples"][0]["modes"][0]["status"], "complete");
    assert_eq!(typed["revision"], typed["content_sha256"]);
    assert_eq!(
        native_field_sweep_content_digest(&typed)
            .expect("typed field sweep self-digest must be reproducible"),
        typed["content_sha256"]
            .as_str()
            .expect("typed field sweep digest must be a string")
    );
    assert!(!finalized.auxiliary_artifacts.iter().any(|artifact| {
        artifact
            .relative_path
            .starts_with("eigen/modes/sample_0001/")
    }));
    assert!(!finalized.auxiliary_artifacts.iter().any(|artifact| {
        artifact
            .relative_path
            .starts_with("eigen/mode_fields.zarr/sample_0001/")
    }));

    let diagnostics = finalized
        .auxiliary_artifacts
        .iter()
        .find(|artifact| artifact.relative_path == "eigen/diagnostics/solver.v1.json")
        .and_then(|artifact| serde_json::from_slice::<serde_json::Value>(&artifact.bytes).ok())
        .expect("failed sweep must preserve typed solver diagnostics");
    assert_eq!(diagnostics["status"], "corrupt");
    assert_eq!(diagnostics["field_sweep"]["run_status"], "failed");
    assert_eq!(diagnostics["field_sweep"]["stop_reason"], failure_reason);

    let manifest = finalized
        .auxiliary_artifacts
        .iter()
        .find(|artifact| artifact.relative_path == "frequency_domain/manifest.v1.json")
        .and_then(|artifact| serde_json::from_slice::<serde_json::Value>(&artifact.bytes).ok())
        .expect("typed field sweep discovery manifest must be valid");
    assert_eq!(
        manifest["artifacts"]["field_sweep_v1_path"],
        "eigen/field_sweep.v1.json"
    );
    assert_eq!(
        manifest["resources"]["field_sweep_resource_key"],
        "/v2/sessions/current/analysis/frequency-domain/eigen/field-sweep.v1"
    );
}

#[test]
fn bias_field_sweep_kittel_oracle_request_accepts_physical_k0_adapter_contract() {
    let mut plan = minimal_native_modal_plan();
    plan.bias_field_samples = vec![bias_field_sample(
        0,
        [20_000.0, 0.0, 0.0],
        fullmag_ir::BiasFieldSweepEquilibriumPolicyIR::RelaxEach,
        fullmag_ir::BiasFieldSweepContinuationSeedIR::InitialState,
    )];
    plan.k0_kittel_validation = Some(fullmag_ir::FemEigenK0KittelValidationIR {
        kind: "k0_kittel_field_sweep".to_string(),
        case_id: Some("K0-3".to_string()),
        demag_kind: Some("periodic_airbox_k0".to_string()),
        model: "thin_film_in_plane".to_string(),
        field_units: "A_per_m".to_string(),
        relative_tolerance: 0.05,
        material: fullmag_ir::FemEigenK0KittelValidationMaterialIR {
            effective_magnetisation: Some(800_000.0),
        },
        samples: vec![fullmag_ir::FemEigenK0KittelValidationSampleIR {
            sample_index: 0,
            bias_field: [20_000.0, 0.0, 0.0],
        }],
    });

    validate_bias_field_sweep_oracle_contract(&plan)
        .expect("physical K0 Kittel sweep has a postsolve adapter contract");
}

fn bias_field_sample(
    sample_index: u32,
    field_a_per_m: [f64; 3],
    equilibrium_policy: fullmag_ir::BiasFieldSweepEquilibriumPolicyIR,
    continuation_seed: fullmag_ir::BiasFieldSweepContinuationSeedIR,
) -> fullmag_ir::FemEigenBiasFieldSamplePlanIR {
    fullmag_ir::FemEigenBiasFieldSamplePlanIR {
        sample_index,
        field_a_per_m,
        equilibrium_policy,
        continuation_seed,
        execution: fullmag_ir::FemEigenExecutionResolutionIR {
            requested_device: fullmag_ir::ExecutionDevice::Cpu,
            resolved_device: fullmag_ir::ExecutionDevice::Cpu,
            requested_precision: fullmag_ir::ExecutionPrecision::Double,
            resolved_precision: fullmag_ir::ExecutionPrecision::Double,
            requested_engine: fullmag_ir::FemEigenEngineIR::Auto,
            resolved_engine: fullmag_ir::FemEigenEngineIR::K0PoissonAirboxCpuSchurSlepc,
            fallback_used: false,
            fallback_reason: None,
            selection_reason: "test.bias_field_sweep.cpu".to_string(),
        },
    }
}

#[test]
fn validation_oracle_full_interleaved_modal_a_qq_csr_preserves_scaled_entries() {
    let block_matrix = DMatrix::from_row_slice(2, 2, &[1.0e-21, -2.0e-21, 3.0e-21, -4.0e-21]);

    let (row_offsets, columns, values) =
        validation_oracle_full_interleaved_modal_a_qq_csr(&block_matrix, &[0], 1, 1.0).unwrap();

    assert_eq!(row_offsets, vec![0, 2, 4]);
    assert_eq!(columns, vec![0, 1, 0, 1]);
    assert_eq!(values, vec![1.0e-21, -2.0e-21, 3.0e-21, -4.0e-21]);
}

#[test]
fn modal_certificate_map_binding_rejects_tampered_class_map() {
    let plan = minimal_native_modal_plan();
    let topology = MeshTopology::from_ir(&plan.mesh).expect("minimal FEM mesh is valid");
    let (scalar, scalar_count, magnetic, magnetic_count) =
        modal_shared_domain_equivalence_classes(&topology).expect("maps should build");
    let certificate = fullmag_ir::PeriodicMeshCertificateV6IR {
        schema_version: "periodic_mesh_certificate.v6".to_string(),
        certificate_status: "accepted".to_string(),
        topology_fingerprint: plan.mesh.topology_fingerprint_v6(),
        axis_pairs: Vec::new(),
        magnetic_class_count: scalar_count,
        magnetic_pair_count: 0,
        scalar_class_count: scalar_count,
        scalar_pair_count: 0,
        magnetic_equivalence_classes_sha256: "sha256:magnetic".to_string(),
        scalar_equivalence_classes_sha256: "sha256:scalar".to_string(),
        translation_residual_max_m: 0.0,
        orientation_residual_max: 0.0,
        normal_mismatch_max: 0.0,
        boundary_topology_match: true,
        fe_order_match: true,
        material_region_match: true,
        corner_edge_cycle_unique: true,
        edge_class_count: 0,
        corner_class_count: 0,
        max_commutation_residual_m: 0.0,
        m0_seam_mismatch_max: 0.0,
        h_demag0_seam_mismatch_max: 0.0,
        marker_map_fingerprint: "sha256:markers".to_string(),
        material_realization_fingerprint: "sha256:materials".to_string(),
        region_class_count: 0,
        max_material_residual: 0.0,
    };
    let (_, binding_digest) = build_modal_certificate_map_binding(
        &plan,
        &topology,
        &certificate,
        &scalar,
        scalar_count,
        &magnetic,
        magnetic_count,
    )
    .expect("accepted certificate and maps should bind");
    assert!(binding_digest.starts_with("sha256:"));

    let mut tampered_scalar = scalar.clone();
    tampered_scalar[0] = tampered_scalar[0].saturating_add(1);
    let error = build_modal_certificate_map_binding(
        &plan,
        &topology,
        &certificate,
        &tampered_scalar,
        scalar_count,
        &magnetic,
        magnetic_count,
    )
    .expect_err("a class-map mutation must fail closed before native allocation");
    assert!(error
        .message
        .contains("periodic_mesh_certificate_equivalence_map_binding_map_mismatch"));
}

fn modal_v6_xy_shared_domain_mesh() -> fullmag_ir::MeshIR {
    let magnetic_nodes = vec![
        [0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [1.0, 1.0, 0.0],
        [0.0, 0.0, 1.0],
        [1.0, 0.0, 1.0],
        [0.0, 1.0, 1.0],
        [1.0, 1.0, 1.0],
    ];
    let mut nodes = magnetic_nodes.clone();
    nodes.extend(
        magnetic_nodes
            .iter()
            .map(|node| [node[0] + 2.0, node[1], node[2]]),
    );
    let cube_cells = vec![
        [0, 1, 3, 7],
        [0, 3, 2, 7],
        [0, 2, 6, 7],
        [0, 6, 4, 7],
        [0, 4, 5, 7],
        [0, 5, 1, 7],
    ];
    let mut cells = cube_cells.clone();
    cells.extend(
        cube_cells
            .iter()
            .map(|cell| [cell[0] + 8, cell[1] + 8, cell[2] + 8, cell[3] + 8]),
    );
    let mut periodic_node_pairs = Vec::new();
    for offset in [0_u32, 8] {
        for (node_a, node_b) in [(0, 1), (2, 3), (4, 5), (6, 7)] {
            periodic_node_pairs.push(fullmag_ir::MeshPeriodicNodePairIR {
                pair_id: "x_faces".to_string(),
                node_a: node_a + offset,
                node_b: node_b + offset,
            });
        }
        for (node_a, node_b) in [(0, 2), (1, 3), (4, 6), (5, 7)] {
            periodic_node_pairs.push(fullmag_ir::MeshPeriodicNodePairIR {
                pair_id: "y_faces".to_string(),
                node_a: node_a + offset,
                node_b: node_b + offset,
            });
        }
    }
    let boundary_faces = [
        [0, 6, 2],
        [0, 4, 6],
        [1, 3, 7],
        [1, 7, 5],
        [0, 1, 5],
        [0, 5, 4],
        [2, 7, 3],
        [2, 6, 7],
    ];
    let mut facets = boundary_faces.to_vec();
    facets.extend(boundary_faces.iter().map(|face| face.map(|node| node + 8)));
    fullmag_ir::MeshIR {
        quadratic_geometry: None,
        mesh_name: "modal-v6-xy-open-z".to_string(),
        nodes,
        cells: fullmag_ir::FemConnectivityIR::from_tet4(cells),
        element_markers: vec![1; 6].into_iter().chain(vec![0; 6]).collect(),
        facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(facets),
        boundary_markers: vec![10, 10, 11, 11, 12, 12, 13, 13]
            .into_iter()
            .chain(vec![10, 10, 11, 11, 12, 12, 13, 13])
            .collect(),
        periodic_boundary_pairs: vec![
            fullmag_ir::MeshPeriodicBoundaryPairIR {
                pair_id: "x_faces".to_string(),
                source_marker: None,
                destination_marker: None,
                marker_a: 10,
                marker_b: 11,
                translation: Some([1.0, 0.0, 0.0]),
                tolerance: Some(1.0e-12),
                axis_hint: Some("x".to_string()),
                orientation: None,
                pairing_policy: None,
            },
            fullmag_ir::MeshPeriodicBoundaryPairIR {
                pair_id: "y_faces".to_string(),
                source_marker: None,
                destination_marker: None,
                marker_a: 12,
                marker_b: 13,
                translation: Some([0.0, 1.0, 0.0]),
                tolerance: Some(1.0e-12),
                axis_hint: Some("y".to_string()),
                orientation: None,
                pairing_policy: None,
            },
        ],
        periodic_node_pairs,
        per_domain_quality: std::collections::HashMap::new(),
    }
}

fn accepted_modal_v6_certificate(
    mesh: &fullmag_ir::MeshIR,
) -> fullmag_ir::PeriodicMeshCertificateV6IR {
    mesh.periodic_mesh_certificate_v6()
        .expect("fixture must carry authoritative v6 face evidence")
}

fn modal_v6_xy_mesh_parts() -> Vec<fullmag_ir::FemMeshPartIR> {
    vec![
        fullmag_ir::FemMeshPartIR {
            id: "part:film".to_string(),
            label: "Film".to_string(),
            role: fullmag_ir::FemMeshPartRole::MagneticObject,
            object_id: Some("film".to_string()),
            geometry_id: Some("film".to_string()),
            material_id: None,
            element_selector: fullmag_ir::FemMeshPartSelector::ElementRange { start: 0, count: 6 },
            boundary_face_selector: fullmag_ir::FemMeshPartSelector::BoundaryFaceRange {
                start: 0,
                count: 8,
            },
            node_selector: fullmag_ir::FemMeshPartSelector::NodeRange { start: 0, count: 8 },
            boundary_face_indices: Vec::new(),
            node_indices: (0..8).collect(),
            facet_global_ordinals: Vec::new(),
            bounds_min: None,
            bounds_max: None,
            parent_id: None,
        },
        fullmag_ir::FemMeshPartIR {
            id: "part:__air__".to_string(),
            label: "Airbox".to_string(),
            role: fullmag_ir::FemMeshPartRole::Air,
            object_id: None,
            geometry_id: None,
            material_id: None,
            element_selector: fullmag_ir::FemMeshPartSelector::ElementRange { start: 6, count: 6 },
            boundary_face_selector: fullmag_ir::FemMeshPartSelector::BoundaryFaceRange {
                start: 8,
                count: 8,
            },
            node_selector: fullmag_ir::FemMeshPartSelector::NodeRange { start: 8, count: 8 },
            boundary_face_indices: Vec::new(),
            node_indices: (8..16).collect(),
            facet_global_ordinals: Vec::new(),
            bounds_min: None,
            bounds_max: None,
            parent_id: None,
        },
    ]
}

fn modal_v6_multi_part_mesh_and_parts() -> (fullmag_ir::MeshIR, Vec<fullmag_ir::FemMeshPartIR>) {
    let original = modal_v6_xy_shared_domain_mesh();
    let mut nodes = original.nodes[..8].to_vec();
    nodes.extend([[0.2, 0.0, 0.0], [0.0, 0.2, 0.0], [0.0, 0.0, 0.2]]);
    nodes.extend(original.nodes[8..].iter().copied());

    let original_cells = original
        .require_tet4_elements()
        .expect("base fixture must be tet4");
    let mut cells = original_cells[..6].to_vec();
    cells.push([0, 8, 9, 10]);
    cells.extend(
        original_cells[6..]
            .iter()
            .map(|cell| cell.map(|node| node + 3)),
    );

    let original_facets = original
        .require_tri3_boundary_faces()
        .expect("base fixture facets must be tri3");
    let mut facets = original_facets[..8].to_vec();
    facets.push([0, 8, 9]);
    facets.extend(
        original_facets[8..]
            .iter()
            .map(|face| face.map(|node| node + 3)),
    );

    let mesh = fullmag_ir::MeshIR {
        quadratic_geometry: None,
        mesh_name: "modal-v6-multi-part-xy-open-z".to_string(),
        nodes,
        cells: fullmag_ir::FemConnectivityIR::from_tet4(cells),
        element_markers: vec![1, 1, 1, 1, 1, 1, 2, 0, 0, 0, 0, 0, 0],
        facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(facets),
        boundary_markers: vec![10, 10, 11, 11, 12, 12, 13, 13, 30]
            .into_iter()
            .chain([10, 10, 11, 11, 12, 12, 13, 13])
            .collect(),
        periodic_boundary_pairs: original.periodic_boundary_pairs,
        periodic_node_pairs: original
            .periodic_node_pairs
            .into_iter()
            .map(|mut pair| {
                if pair.node_a >= 8 {
                    pair.node_a += 3;
                }
                if pair.node_b >= 8 {
                    pair.node_b += 3;
                }
                pair
            })
            .collect(),
        per_domain_quality: std::collections::HashMap::new(),
    };
    let parts = vec![
        fullmag_ir::FemMeshPartIR {
            id: "part:body".to_string(),
            label: "Body".to_string(),
            role: fullmag_ir::FemMeshPartRole::MagneticObject,
            object_id: Some("body".to_string()),
            geometry_id: Some("body".to_string()),
            material_id: None,
            element_selector: fullmag_ir::FemMeshPartSelector::ElementRange { start: 0, count: 6 },
            boundary_face_selector: fullmag_ir::FemMeshPartSelector::BoundaryFaceRange {
                start: 0,
                count: 8,
            },
            node_selector: fullmag_ir::FemMeshPartSelector::NodeRange { start: 0, count: 8 },
            boundary_face_indices: Vec::new(),
            node_indices: Vec::new(),
            facet_global_ordinals: Vec::new(),
            bounds_min: None,
            bounds_max: None,
            parent_id: None,
        },
        fullmag_ir::FemMeshPartIR {
            id: "part:hole_transition_refinement".to_string(),
            label: "Hole transition refinement".to_string(),
            role: fullmag_ir::FemMeshPartRole::MagneticObject,
            object_id: Some("body".to_string()),
            geometry_id: Some("hole_transition_refinement".to_string()),
            material_id: None,
            element_selector: fullmag_ir::FemMeshPartSelector::ElementRange { start: 6, count: 1 },
            boundary_face_selector: fullmag_ir::FemMeshPartSelector::BoundaryFaceRange {
                start: 8,
                count: 1,
            },
            node_selector: fullmag_ir::FemMeshPartSelector::NodeRange { start: 8, count: 3 },
            boundary_face_indices: Vec::new(),
            node_indices: vec![0, 8, 9, 10],
            facet_global_ordinals: Vec::new(),
            bounds_min: None,
            bounds_max: None,
            parent_id: None,
        },
        fullmag_ir::FemMeshPartIR {
            id: "part:__air__".to_string(),
            label: "Airbox".to_string(),
            role: fullmag_ir::FemMeshPartRole::Air,
            object_id: None,
            geometry_id: None,
            material_id: None,
            element_selector: fullmag_ir::FemMeshPartSelector::ElementRange { start: 7, count: 6 },
            boundary_face_selector: fullmag_ir::FemMeshPartSelector::BoundaryFaceRange {
                start: 9,
                count: 8,
            },
            node_selector: fullmag_ir::FemMeshPartSelector::NodeRange {
                start: 11,
                count: 8,
            },
            boundary_face_indices: Vec::new(),
            node_indices: (11..19).collect(),
            facet_global_ordinals: Vec::new(),
            bounds_min: None,
            bounds_max: None,
            parent_id: None,
        },
    ];
    (mesh, parts)
}

fn assert_modal_v6_part_registry_error(
    mesh: &fullmag_ir::MeshIR,
    parts: &[fullmag_ir::FemMeshPartIR],
    reason: &str,
) {
    let error = modal_v6_part_identities(mesh, parts, 11)
        .expect_err("mutated part registry must fail closed");
    assert!(
        error.message.contains(reason),
        "expected {reason:?}, got {:?}",
        error.message
    );
}

#[test]
fn modal_v6_multi_part_same_object_registry_is_accepted_and_ordered() {
    let (mesh, parts) = modal_v6_multi_part_mesh_and_parts();
    let certificate = accepted_modal_v6_certificate(&mesh);
    let (magnetic, air) = modal_v6_part_identities(&mesh, &parts, 11)
        .expect("ordered segments of one physical object must be accepted");
    assert_eq!(
            magnetic,
            "magnetic:object-id=4:body;part-count=2;part[0]-id=9:part:body;part[0]-marker=1;part[1]-id=31:part:hole_transition_refinement;part[1]-marker=2"
        );
    assert_eq!(air, "airbox:part-id=12:part:__air__");

    let topology = MeshTopology::from_ir(&mesh).expect("fixture topology must be valid");
    let (scalar, scalar_count, magnetic, magnetic_count) =
        modal_shared_domain_equivalence_classes(&topology).expect("maps must build");
    let binding = build_owned_modal_certificate_v6_binding(
        &mesh,
        false,
        &certificate,
        &parts,
        None,
        None,
        &scalar,
        scalar_count,
        &magnetic,
        magnetic_count,
        "robin",
        99,
        2.0,
        7,
        &[20_000.0, 0.0, 0.0],
    )
    .expect("complete multi-part producer must validate");
    assert_eq!(binding.mesh_magnetic.node_count(), 11);
    assert_eq!(binding.mesh_scalar.node_count(), 19);
    assert_eq!(&binding.mesh_scalar.region_ids[..11], &[1; 11]);
    assert_eq!(&binding.mesh_scalar.region_ids[11..], &[0; 8]);
    assert_eq!(
        binding.cell_markers,
        vec![1, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0],
        "the native operator marker map must encode magnetic/air roles, not geometry part ids"
    );
    binding
        .validate()
        .expect("owned producer must self-validate");
}

#[test]
fn modal_v6_multi_part_registry_rejects_foreign_order_duplicate_overlap_and_gaps() {
    let (mesh, parts) = modal_v6_multi_part_mesh_and_parts();

    let mut foreign_object = parts.clone();
    foreign_object[1].object_id = Some("other".to_string());
    assert_modal_v6_part_registry_error(
        &mesh,
        &foreign_object,
        "multiple_magnetic_objects_unsupported",
    );

    let mut swapped = parts.clone();
    swapped.swap(0, 1);
    assert_modal_v6_part_registry_error(&mesh, &swapped, "magnetic_part_order_noncanonical");

    let mut duplicate_id = parts.clone();
    duplicate_id[1].id = duplicate_id[0].id.clone();
    assert_modal_v6_part_registry_error(&mesh, &duplicate_id, "mesh_part_id_duplicate");

    let mut swapped_markers = mesh.clone();
    swapped_markers.element_markers[..6].fill(2);
    swapped_markers.element_markers[6] = 1;
    assert_modal_v6_part_registry_error(
        &swapped_markers,
        &parts,
        "magnetic_marker_order_noncanonical",
    );

    let mut overlap = parts.clone();
    overlap[1].element_selector =
        fullmag_ir::FemMeshPartSelector::ElementMarkerSet { markers: vec![1] };
    assert_modal_v6_part_registry_error(&mesh, &overlap, "mesh_part_element_overlap");

    let mut missing_marker = parts.clone();
    missing_marker.remove(1);
    assert_modal_v6_part_registry_error(&mesh, &missing_marker, "magnetic_marker_uncovered");

    let mut marker_zero = parts.clone();
    marker_zero[1].element_selector =
        fullmag_ir::FemMeshPartSelector::ElementRange { start: 7, count: 6 };
    assert_modal_v6_part_registry_error(&mesh, &marker_zero, "magnetic_part_selects_air_marker");

    let mut duplicate_marker = parts;
    duplicate_marker[0].element_selector =
        fullmag_ir::FemMeshPartSelector::ElementRange { start: 0, count: 1 };
    duplicate_marker[0].node_selector =
        fullmag_ir::FemMeshPartSelector::NodeRange { start: 0, count: 1 };
    duplicate_marker[0].node_indices = vec![0, 1, 3, 7];
    duplicate_marker[1].element_selector =
        fullmag_ir::FemMeshPartSelector::ElementRange { start: 1, count: 2 };
    duplicate_marker[1].node_selector =
        fullmag_ir::FemMeshPartSelector::NodeRange { start: 1, count: 0 };
    duplicate_marker[1].node_indices = vec![0, 2, 3, 6, 7];
    assert_modal_v6_part_registry_error(&mesh, &duplicate_marker, "magnetic_marker_duplicate");
}

#[test]
fn modal_v6_part_registry_rejects_id_role_and_selector_mutations() {
    let mesh = modal_v6_xy_shared_domain_mesh();
    let parts = modal_v6_xy_mesh_parts();
    let (magnetic, air) = modal_v6_part_identities(&mesh, &parts, 8).unwrap();
    assert!(magnetic.contains("part:film"));
    assert!(air.contains("part:__air__"));

    let mut id_mutation = parts.clone();
    id_mutation[0].id = "part:renamed".to_string();
    assert!(modal_v6_part_identities(&mesh, &id_mutation, 8).is_err());

    let mut role_mutation = parts.clone();
    role_mutation[0].role = fullmag_ir::FemMeshPartRole::Air;
    assert!(modal_v6_part_identities(&mesh, &role_mutation, 8).is_err());

    let mut selector_mutation = parts;
    selector_mutation[0].node_selector =
        fullmag_ir::FemMeshPartSelector::NodeRange { start: 1, count: 7 };
    assert!(modal_v6_part_identities(&mesh, &selector_mutation, 8).is_err());
}

#[test]
fn modal_v6_owned_producer_builds_xy_edge_closure_and_keeps_z_open() {
    let mesh = modal_v6_xy_shared_domain_mesh();
    let topology = MeshTopology::from_ir(&mesh).expect("fixture topology must be valid");
    let (scalar, scalar_count, magnetic, magnetic_count) =
        modal_shared_domain_equivalence_classes(&topology).expect("maps must build");
    let certificate = accepted_modal_v6_certificate(&mesh);

    let binding = build_owned_modal_certificate_v6_binding(
        &mesh,
        false,
        &certificate,
        &modal_v6_xy_mesh_parts(),
        None,
        None,
        &scalar,
        scalar_count,
        &magnetic,
        magnetic_count,
        "robin",
        99,
        2.0,
        7,
        &[20_000.0, 0.0, 0.0],
    )
    .expect("complete x/y producer must validate");

    assert_eq!(binding.mesh_magnetic.node_count(), 8);
    assert_eq!(binding.mesh_scalar.node_count(), 16);
    assert!(binding
        .mesh_magnetic
        .closure_relations
        .iter()
        .any(|relation| relation.axis_mask == 3 && relation.kind == 2));
    assert!(binding
        .mesh_scalar
        .boundary_axis_masks
        .iter()
        .all(|mask| mask & 4 == 0));
    assert!(binding.canonical_preimage.starts_with(
        "periodic_modal_equivalence_map_binding.v1\nschema=periodic_mesh_certificate.v6\n"
    ));
    assert!(binding.canonical_preimage_sha256.starts_with("sha256:"));
    assert!(binding
        .shared_domain_map_binding_sha256
        .starts_with("sha256:"));
    binding
        .validate()
        .expect("owned producer must self-validate");
}

fn modal_v6_owned_binding_fixture() -> OwnedModalCertificateV6Binding {
    let mesh = modal_v6_xy_shared_domain_mesh();
    let topology = MeshTopology::from_ir(&mesh).expect("fixture topology must be valid");
    let (scalar, scalar_count, magnetic, magnetic_count) =
        modal_shared_domain_equivalence_classes(&topology).expect("maps must build");
    build_owned_modal_certificate_v6_binding(
        &mesh,
        false,
        &accepted_modal_v6_certificate(&mesh),
        &modal_v6_xy_mesh_parts(),
        None,
        None,
        &scalar,
        scalar_count,
        &magnetic,
        magnetic_count,
        "robin",
        99,
        2.0,
        7,
        &[20_000.0, 0.0, 0.0],
    )
    .expect("fixture binding must validate")
}

#[test]
fn modal_v6_owned_producer_rejects_missing_axis_and_interleaved_magnetic_nodes() {
    let mesh = modal_v6_xy_shared_domain_mesh();
    let topology = MeshTopology::from_ir(&mesh).expect("fixture topology must be valid");
    let (scalar, scalar_count, magnetic, magnetic_count) =
        modal_shared_domain_equivalence_classes(&topology).expect("maps must build");
    let mut certificate = accepted_modal_v6_certificate(&mesh);
    certificate
        .axis_pairs
        .retain(|axis| axis.axis.as_deref() != Some("y"));
    let axis_error = build_owned_modal_certificate_v6_binding(
        &mesh,
        false,
        &certificate,
        &modal_v6_xy_mesh_parts(),
        None,
        None,
        &scalar,
        scalar_count,
        &magnetic,
        magnetic_count,
        "robin",
        99,
        2.0,
        0,
        &[0.0, 0.0, 0.0],
    )
    .expect_err("missing accepted y-axis evidence must fail closed");
    assert!(axis_error
        .message
        .contains("accepted_certificate_missing_or_stale"));

    let mut swapped_certificate = accepted_modal_v6_certificate(&mesh);
    for evidence in &mut swapped_certificate.axis_pairs {
        evidence.axis = match evidence.axis.as_deref() {
            Some("x") => Some("y".to_string()),
            Some("y") => Some("x".to_string()),
            _ => evidence.axis.clone(),
        };
    }
    let swapped_error = build_owned_modal_certificate_v6_binding(
        &mesh,
        false,
        &swapped_certificate,
        &modal_v6_xy_mesh_parts(),
        None,
        None,
        &scalar,
        scalar_count,
        &magnetic,
        magnetic_count,
        "robin",
        99,
        2.0,
        0,
        &[0.0, 0.0, 0.0],
    )
    .expect_err("swapped x/y certificate evidence must fail closed");
    assert!(swapped_error
        .message
        .contains("accepted_certificate_missing_or_stale"));

    let mut stale_certificate = accepted_modal_v6_certificate(&mesh);
    stale_certificate.topology_fingerprint = format!("sha256:{}", "0".repeat(64));
    let stale_error = build_owned_modal_certificate_v6_binding(
        &mesh,
        false,
        &stale_certificate,
        &modal_v6_xy_mesh_parts(),
        None,
        None,
        &scalar,
        scalar_count,
        &magnetic,
        magnetic_count,
        "robin",
        99,
        2.0,
        0,
        &[0.0, 0.0, 0.0],
    )
    .expect_err("stale certificate topology fingerprint must fail closed");
    assert!(stale_error
        .message
        .contains("accepted_certificate_missing_or_stale"));

    let mut rejected_certificate = accepted_modal_v6_certificate(&mesh);
    rejected_certificate.certificate_status = "rejected".to_string();
    let rejected_error = build_owned_modal_certificate_v6_binding(
        &mesh,
        false,
        &rejected_certificate,
        &modal_v6_xy_mesh_parts(),
        None,
        None,
        &scalar,
        scalar_count,
        &magnetic,
        magnetic_count,
        "robin",
        99,
        2.0,
        0,
        &[0.0, 0.0, 0.0],
    )
    .expect_err("non-accepted certificate must fail closed");
    assert!(rejected_error
        .message
        .contains("accepted_certificate_missing_or_stale"));

    let mut interleaved = modal_v6_xy_shared_domain_mesh();
    interleaved.nodes.swap(1, 8);
    let remap = |node: u32| match node {
        1 => 8,
        8 => 1,
        value => value,
    };
    let remapped_cells = interleaved
        .require_tet4_elements()
        .unwrap()
        .iter()
        .map(|cell| cell.map(remap))
        .collect();
    interleaved.set_tet4_cells(remapped_cells);
    for pair in &mut interleaved.periodic_node_pairs {
        pair.node_a = remap(pair.node_a);
        pair.node_b = remap(pair.node_b);
    }
    let interleaved_errors = interleaved
        .periodic_mesh_certificate_v6()
        .expect_err("authoritative certificate generation must reject interleaved nodes");
    assert!(interleaved_errors
        .iter()
        .any(|error| error.contains("magnetic nodes do not form an exact leading prefix")));
}

#[test]
fn modal_v6_owned_producer_rejects_all_authoritative_certificate_evidence_mutations() {
    let mesh = modal_v6_xy_shared_domain_mesh();
    let topology = MeshTopology::from_ir(&mesh).unwrap();
    let (scalar, scalar_count, magnetic, magnetic_count) =
        modal_shared_domain_equivalence_classes(&topology).unwrap();
    let authoritative = accepted_modal_v6_certificate(&mesh);
    let assert_rejected = |label: &str, certificate| {
        let error = build_owned_modal_certificate_v6_binding(
            &mesh,
            false,
            &certificate,
            &modal_v6_xy_mesh_parts(),
            None,
            None,
            &scalar,
            scalar_count,
            &magnetic,
            magnetic_count,
            "robin",
            99,
            2.0,
            0,
            &[0.0, 0.0, 0.0],
        )
        .expect_err("mutated authoritative evidence must fail before FFI");
        assert!(
            error
                .message
                .contains("accepted_certificate_missing_or_stale"),
            "{label}: {}",
            error.message
        );
    };

    let mut mutations = Vec::<(&str, fullmag_ir::PeriodicMeshCertificateV6IR)>::new();
    macro_rules! mutate {
        ($label:literal, $mutation:expr) => {{
            let mut certificate = authoritative.clone();
            $mutation(&mut certificate);
            mutations.push(($label, certificate));
        }};
    }
    mutate!(
        "schema_version",
        |value: &mut fullmag_ir::PeriodicMeshCertificateV6IR| value.schema_version.push('0')
    );
    mutate!(
        "certificate_status",
        |value: &mut fullmag_ir::PeriodicMeshCertificateV6IR| value.certificate_status =
            "rejected".to_string()
    );
    mutate!(
        "topology_fingerprint",
        |value: &mut fullmag_ir::PeriodicMeshCertificateV6IR| value.topology_fingerprint.push('0')
    );
    mutate!(
        "magnetic_class_count",
        |value: &mut fullmag_ir::PeriodicMeshCertificateV6IR| value.magnetic_class_count += 1
    );
    mutate!(
        "magnetic_pair_count",
        |value: &mut fullmag_ir::PeriodicMeshCertificateV6IR| value.magnetic_pair_count += 1
    );
    mutate!(
        "scalar_class_count",
        |value: &mut fullmag_ir::PeriodicMeshCertificateV6IR| value.scalar_class_count += 1
    );
    mutate!(
        "scalar_pair_count",
        |value: &mut fullmag_ir::PeriodicMeshCertificateV6IR| value.scalar_pair_count += 1
    );
    mutate!(
        "magnetic_digest",
        |value: &mut fullmag_ir::PeriodicMeshCertificateV6IR| value
            .magnetic_equivalence_classes_sha256
            .push('0')
    );
    mutate!(
        "scalar_digest",
        |value: &mut fullmag_ir::PeriodicMeshCertificateV6IR| value
            .scalar_equivalence_classes_sha256
            .push('0')
    );
    mutate!(
        "edge_class_count",
        |value: &mut fullmag_ir::PeriodicMeshCertificateV6IR| value.edge_class_count += 1
    );
    mutate!(
        "corner_class_count",
        |value: &mut fullmag_ir::PeriodicMeshCertificateV6IR| value.corner_class_count += 1
    );
    mutate!(
        "region_class_count",
        |value: &mut fullmag_ir::PeriodicMeshCertificateV6IR| value.region_class_count += 1
    );
    mutate!(
        "translation_residual",
        |value: &mut fullmag_ir::PeriodicMeshCertificateV6IR| value.translation_residual_max_m +=
            1.0
    );
    mutate!(
        "orientation_residual",
        |value: &mut fullmag_ir::PeriodicMeshCertificateV6IR| value.orientation_residual_max += 1.0
    );
    mutate!(
        "normal_mismatch",
        |value: &mut fullmag_ir::PeriodicMeshCertificateV6IR| value.normal_mismatch_max += 1.0
    );
    mutate!(
        "commutation_residual",
        |value: &mut fullmag_ir::PeriodicMeshCertificateV6IR| value.max_commutation_residual_m +=
            1.0
    );
    mutate!(
        "material_residual",
        |value: &mut fullmag_ir::PeriodicMeshCertificateV6IR| value.max_material_residual += 1.0
    );
    mutate!(
        "boundary_topology_match",
        |value: &mut fullmag_ir::PeriodicMeshCertificateV6IR| value.boundary_topology_match =
            !value.boundary_topology_match
    );
    mutate!(
        "fe_order_match",
        |value: &mut fullmag_ir::PeriodicMeshCertificateV6IR| value.fe_order_match =
            !value.fe_order_match
    );
    mutate!(
        "material_region_match",
        |value: &mut fullmag_ir::PeriodicMeshCertificateV6IR| value.material_region_match =
            !value.material_region_match
    );
    mutate!(
        "corner_edge_cycle_unique",
        |value: &mut fullmag_ir::PeriodicMeshCertificateV6IR| value.corner_edge_cycle_unique =
            !value.corner_edge_cycle_unique
    );
    mutate!(
        "m0_seam_mismatch",
        |value: &mut fullmag_ir::PeriodicMeshCertificateV6IR| value.m0_seam_mismatch_max += 1.0
    );
    mutate!(
        "h_demag0_seam_mismatch",
        |value: &mut fullmag_ir::PeriodicMeshCertificateV6IR| value.h_demag0_seam_mismatch_max +=
            1.0
    );
    mutate!(
        "marker_map_fingerprint",
        |value: &mut fullmag_ir::PeriodicMeshCertificateV6IR| value
            .marker_map_fingerprint
            .push('0')
    );
    mutate!(
        "material_realization_fingerprint",
        |value: &mut fullmag_ir::PeriodicMeshCertificateV6IR| value
            .material_realization_fingerprint
            .push('0')
    );
    mutate!(
        "axis_pair_id",
        |value: &mut fullmag_ir::PeriodicMeshCertificateV6IR| value.axis_pairs[0].pair_id.push('0')
    );
    mutate!(
        "axis_identity",
        |value: &mut fullmag_ir::PeriodicMeshCertificateV6IR| value.axis_pairs[0].axis =
            Some("z".to_string())
    );
    mutate!(
        "axis_node_pair_count",
        |value: &mut fullmag_ir::PeriodicMeshCertificateV6IR| value.axis_pairs[0]
            .node_pair_count += 1
    );
    mutate!(
        "axis_face_pair_count",
        |value: &mut fullmag_ir::PeriodicMeshCertificateV6IR| value.axis_pairs[0]
            .face_pair_count += 1
    );
    mutate!(
        "axis_translation_residual",
        |value: &mut fullmag_ir::PeriodicMeshCertificateV6IR| value.axis_pairs[0]
            .translation_residual_max_m +=
            1.0
    );
    mutate!(
        "axis_orientation_residual",
        |value: &mut fullmag_ir::PeriodicMeshCertificateV6IR| value.axis_pairs[0]
            .orientation_residual_max += 1.0
    );
    mutate!(
        "axis_normal_mismatch",
        |value: &mut fullmag_ir::PeriodicMeshCertificateV6IR| value.axis_pairs[0]
            .normal_mismatch_max += 1.0
    );
    mutate!(
        "axis_boundary_match",
        |value: &mut fullmag_ir::PeriodicMeshCertificateV6IR| value.axis_pairs[0]
            .boundary_topology_match =
            !value.axis_pairs[0].boundary_topology_match
    );
    mutate!(
        "axis_material_match",
        |value: &mut fullmag_ir::PeriodicMeshCertificateV6IR| value.axis_pairs[0]
            .material_region_match =
            !value.axis_pairs[0].material_region_match
    );
    mutate!(
        "face_pair_identity",
        |value: &mut fullmag_ir::PeriodicMeshCertificateV6IR| value.axis_pairs[0].face_pairs[0]
            .face_a += 1
    );
    mutate!(
        "face_pair_destination",
        |value: &mut fullmag_ir::PeriodicMeshCertificateV6IR| value.axis_pairs[0].face_pairs[0]
            .face_b += 1
    );
    mutate!(
        "face_vertex_pair",
        |value: &mut fullmag_ir::PeriodicMeshCertificateV6IR| value.axis_pairs[0].face_pairs[0]
            .vertex_pairs[0][0] += 1
    );
    mutate!(
        "face_vertex_destination",
        |value: &mut fullmag_ir::PeriodicMeshCertificateV6IR| value.axis_pairs[0].face_pairs[0]
            .vertex_pairs[0][1] += 1
    );
    mutate!(
        "face_translation_residual",
        |value: &mut fullmag_ir::PeriodicMeshCertificateV6IR| value.axis_pairs[0].face_pairs[0]
            .translation_residual_max_m +=
            1.0
    );
    mutate!(
        "face_area_residual",
        |value: &mut fullmag_ir::PeriodicMeshCertificateV6IR| value.axis_pairs[0].face_pairs[0]
            .area_residual_m2 += 1.0
    );
    mutate!(
        "face_normal_dot",
        |value: &mut fullmag_ir::PeriodicMeshCertificateV6IR| value.axis_pairs[0].face_pairs[0]
            .normal_dot += 1.0
    );
    mutate!(
        "face_source_marker",
        |value: &mut fullmag_ir::PeriodicMeshCertificateV6IR| value.axis_pairs[0].face_pairs[0]
            .source_marker += 1
    );
    mutate!(
        "face_destination_marker",
        |value: &mut fullmag_ir::PeriodicMeshCertificateV6IR| value.axis_pairs[0].face_pairs[0]
            .destination_marker += 1
    );
    mutate!(
        "face_source_region",
        |value: &mut fullmag_ir::PeriodicMeshCertificateV6IR| value.axis_pairs[0].face_pairs[0]
            .source_element_markers[0] += 1
    );
    mutate!(
        "face_destination_region",
        |value: &mut fullmag_ir::PeriodicMeshCertificateV6IR| value.axis_pairs[0].face_pairs[0]
            .destination_element_markers[0] +=
            1
    );

    for (label, certificate) in mutations {
        assert_rejected(label, certificate);
    }
}

#[test]
fn modal_v6_owned_binding_rejects_relation_identity_and_digest_mutations() {
    let baseline = modal_v6_owned_binding_fixture();

    let mut missing_scalar_relation = baseline.clone();
    missing_scalar_relation
        .mesh_scalar
        .generator_relations
        .pop();
    assert!(missing_scalar_relation.validate().is_err());

    let mut missing_edge = baseline.clone();
    missing_edge
        .mesh_magnetic
        .closure_relations
        .retain(|relation| relation.axis_mask != 3);
    assert!(missing_edge.validate().is_err());

    let mut relation_endpoint = baseline.clone();
    relation_endpoint.mesh_magnetic.generator_relations[0].destination_node = 7;
    assert!(relation_endpoint.validate().is_err());

    let mut relation_axis = baseline.clone();
    relation_axis.mesh_magnetic.generator_relations[0].axis_mask ^= 2;
    assert!(relation_axis.validate().is_err());

    let mut relation_kind = baseline.clone();
    relation_kind.mesh_magnetic.generator_relations[0].kind += 1;
    assert!(relation_kind.validate().is_err());

    let mut part_identity = baseline.clone();
    part_identity.mesh_scalar.part_identity = "airbox:mutated".to_string();
    assert!(part_identity.validate().is_err());

    let mut marker_map = baseline.clone();
    marker_map.cell_markers[0] = 0;
    assert!(marker_map.validate().is_err());

    let mut class_id = baseline.clone();
    class_id.mesh_magnetic.expected_class_ids[0] += 1;
    assert!(class_id.validate().is_err());

    let mut class_digest = baseline.clone();
    class_digest.mesh_scalar.expected_class_digests[0].sha256 =
        format!("sha256:{}", "0".repeat(64));
    assert!(class_digest.validate().is_err());

    let mut canonical_preimage = baseline.clone();
    canonical_preimage.canonical_preimage.push('x');
    assert!(canonical_preimage.validate().is_err());

    let mut map_digest = baseline.clone();
    map_digest.shared_domain_map_binding_sha256 = format!("sha256:{}", "0".repeat(64));
    assert!(map_digest.validate().is_err());

    let mut bias_signature = baseline;
    bias_signature.bias_field_sample_signature = format!("sha256:{}", "0".repeat(64));
    assert!(bias_signature.validate().is_err());

    let mut boundary_identity = modal_v6_owned_binding_fixture();
    boundary_identity.boundary_gauge_digest = format!("sha256:{}", "0".repeat(64));
    assert!(boundary_identity.validate().is_err());
}

#[test]
fn modal_v6_cross_language_golden_matches_native_preimage_and_class_digests() {
    let relations = [(0, 1, 1), (2, 3, 1), (0, 2, 2), (1, 3, 2)]
        .into_iter()
        .map(
            |(source_node, destination_node, axis_mask)| OwnedModalCertificateV6Relation {
                source_node,
                destination_node,
                axis_mask,
                kind: 1,
            },
        )
        .collect::<Vec<_>>();
    let closure = relations
        .iter()
        .cloned()
        .chain([
            OwnedModalCertificateV6Relation {
                source_node: 0,
                destination_node: 3,
                axis_mask: 3,
                kind: 2,
            },
            OwnedModalCertificateV6Relation {
                source_node: 1,
                destination_node: 2,
                axis_mask: 3,
                kind: 2,
            },
        ])
        .collect::<Vec<_>>();
    let make_view = |view_kind, part_role, identity: &str, topology: &str, region_id| {
        let mut view = OwnedModalCertificateV6View {
            view_kind,
            part_role,
            part_identity: identity.to_string(),
            topology_fingerprint: topology.to_string(),
            region_ids: vec![region_id; 4],
            boundary_axis_masks: vec![0, 1, 2, 3],
            region_roles: vec![OwnedModalCertificateV6RegionRole {
                region_id,
                part_role,
            }],
            generator_relations: relations.clone(),
            closure_relations: closure.clone(),
            expected_class_ids: Vec::new(),
            expected_class_digests: Vec::new(),
        };
        let (ids, digests, _) = view.canonical_state().unwrap();
        view.expected_class_ids = ids;
        view.expected_class_digests = digests;
        view
    };
    let magnetic = make_view(
        1,
        1,
        "magnetic:film:v1",
        &format!("sha256:{}", "1".repeat(64)),
        7,
    );
    let scalar = make_view(
        1,
        2,
        "airbox:poisson:v1",
        &format!("sha256:{}", "2".repeat(64)),
        100,
    );
    assert_eq!(
        magnetic.expected_class_digests[0].sha256,
        "sha256:88feeb3b3663fbb296e50c8f7793b69577d882945f921a5d296cbbd0d93cebac"
    );
    assert_eq!(
        scalar.expected_class_digests[0].sha256,
        "sha256:7ff33f86d0dc4a728a5beaf03ef9b05fb20ee1821b92218d846272a01db7366c"
    );
    let preimage =
        modal_v6_canonical_preimage("mesh-generation:periodic-film-v1", &magnetic, &scalar)
            .unwrap();
    assert_eq!(
        sha256_text(&preimage),
        "sha256:4397ddf3cf87bf263647dfc9d0d7f1e95ceda79ffe0b547ba99497e4d79c23a7"
    );
    let (_, _, magnetic_aggregate) = magnetic.canonical_state().unwrap();
    let (_, _, scalar_aggregate) = scalar.canonical_state().unwrap();
    let map_digest = modal_shared_domain_map_binding_digest(
        "mesh-generation:periodic-film-v1",
        &magnetic,
        &scalar,
        &sha256_text(&preimage),
        &magnetic_aggregate,
        &scalar_aggregate,
        &[1, 0],
        &[0, 0, 0, 0],
        1,
        &[0, 0, 0, 0],
        1,
    )
    .unwrap();
    assert_eq!(
        map_digest,
        "sha256:ba9534bd23575cdb97bc6224d8e6acbe07c04e3e0a180e417283953b9d849f67"
    );

    let corner_generators = (0_u64..8)
        .flat_map(|source| {
            [1_u32, 2, 4].into_iter().filter_map(move |axis_mask| {
                (source & axis_mask as u64 == 0).then_some(OwnedModalCertificateV6Relation {
                    source_node: source,
                    destination_node: source | axis_mask as u64,
                    axis_mask,
                    kind: 1,
                })
            })
        })
        .collect::<Vec<_>>();
    let corner_closure = (0_u64..8)
        .flat_map(|source| {
            (source + 1..8).map(move |destination| {
                let axis_mask = (source ^ destination) as u32;
                OwnedModalCertificateV6Relation {
                    source_node: source,
                    destination_node: destination,
                    axis_mask,
                    kind: axis_mask.count_ones(),
                }
            })
        })
        .collect::<Vec<_>>();
    let mut corner_view = OwnedModalCertificateV6View {
        view_kind: 1,
        part_role: 1,
        part_identity: "magnetic:corner:v1".to_string(),
        topology_fingerprint: format!("sha256:{}", "3".repeat(64)),
        region_ids: vec![7; 8],
        boundary_axis_masks: (0..8).collect(),
        region_roles: vec![OwnedModalCertificateV6RegionRole {
            region_id: 7,
            part_role: 1,
        }],
        generator_relations: corner_generators,
        closure_relations: corner_closure,
        expected_class_ids: Vec::new(),
        expected_class_digests: Vec::new(),
    };
    let (ids, digests, _) = corner_view.canonical_state().unwrap();
    corner_view.expected_class_ids = ids;
    corner_view.expected_class_digests = digests;
    corner_view.validate(1).unwrap();
    corner_view
        .closure_relations
        .retain(|relation| relation.axis_mask != 7);
    let corner_error = corner_view
        .canonical_state()
        .expect_err("missing x/y/z corner closure must fail closed");
    assert!(corner_error.message.contains("corner_closure_incomplete"));
}

pub(super) fn minimal_native_modal_plan() -> FemEigenPlanIR {
    FemEigenPlanIR {
        mesh_build_report: None,
        mesh_name: "native_modal_mesh".to_string(),
        mesh_source: None,
        mesh: fullmag_ir::MeshIR {
            quadratic_geometry: None,
            mesh_name: "native_modal_mesh".to_string(),
            nodes: vec![
                [0.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, 0.0, 1.0],
            ],
            cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3]]),
            element_markers: vec![1],
            facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![[0, 1, 2]]),
            boundary_markers: vec![1],
            periodic_boundary_pairs: Vec::new(),
            periodic_node_pairs: Vec::new(),
            per_domain_quality: std::collections::HashMap::new(),
        },
        object_segments: Vec::new(),
        mesh_parts: Vec::new(),
        domain_mesh_mode: fullmag_ir::FemDomainMeshModeIR::MergedMagneticMesh,
        domain_frame: None,
        fe_order: 1,
        hmax: 1.0,
        equilibrium_magnetization: vec![
            [1.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
        ],
        material: fullmag_ir::MaterialIR {
            name: "Py".to_string(),
            saturation_magnetisation: 8.0e5,
            exchange_stiffness: 1.3e-11,
            damping: 0.01,
            uniaxial_anisotropy: None,
            uniaxial_anisotropy_k2: None,
            anisotropy_axis: None,
            cubic_anisotropy_kc1: None,
            cubic_anisotropy_kc2: None,
            cubic_anisotropy_kc3: None,
            cubic_anisotropy_axis1: None,
            cubic_anisotropy_axis2: None,
            ms_field: None,
            a_field: None,
            alpha_field: None,
            ku_field: None,
            ku2_field: None,
            kc1_field: None,
            kc2_field: None,
            kc3_field: None,
            interfacial_dmi: None,
            bulk_dmi: None,
            dind_field: None,
            dbulk_field: None,
            exchange_stiffness_perp: None,
            a_perp_field: None,
            curie_temperature: None,
            curie_temperature_field: None,
        },
        operator: fullmag_ir::EigenOperatorConfigIR {
            kind: fullmag_ir::EigenOperatorIR::LinearizedLlg,
            include_demag: false,
        },
        count: 6,
        target: fullmag_ir::EigenTargetIR::FrequencyWindow {
            frequency_min_hz: 1.0e8,
            frequency_max_hz: 5.0e9,
        },
        equilibrium: EquilibriumSourceIR::RelaxedInitialState,
        k_sampling: Some(KSamplingIR::Single {
            k_vector: [0.0, 0.0, 0.0],
        }),
        bias_field_samples: Vec::new(),
        normalization: EigenNormalizationIR::UnitL2,
        damping_policy: EigenDampingPolicyIR::Include,
        enable_exchange: true,
        enable_demag: false,
        interfacial_dmi: None,
        dmi_interface_normal: None,
        bulk_dmi: None,
        external_field: None,
        gyromagnetic_ratio: 2.211e5,
        precision: fullmag_ir::ExecutionPrecision::Double,
        exchange_bc: fullmag_ir::ExchangeBoundaryCondition::Neumann,
        spin_wave_bc: SpinWaveBoundaryConditionIR::default(),
        demag_realization: None,
        air_box_config: None,
        mode_tracking: None,
        dispersion_validation: None,
        k0_kittel_validation: None,
        solver_policy: None,
        magnetostatic_bc: Default::default(),
        mtj_interfaces: None,
        include_mechanics: false,
        mechanical_plan: None,
        equilibrium_mechanics: None,
        mechanical_damping_policy: None,
    }
}

fn bounded_k0_execution_plan() -> FemEigenPlanIR {
    let mut plan = minimal_native_modal_plan();
    add_minimal_shared_domain_periodic_airbox(&mut plan);
    plan.operator.kind = fullmag_ir::EigenOperatorIR::Full2x2;
    plan.operator.include_demag = true;
    plan.enable_demag = true;
    plan.damping_policy = fullmag_ir::EigenDampingPolicyIR::Ignore;
    plan.k_sampling = Some(fullmag_ir::KSamplingIR::Single {
        k_vector: [0.0, 0.0, 0.0],
    });
    plan
}

pub(super) fn bounded_open_airbox_k0_execution_plan() -> FemEigenPlanIR {
    let mut plan = bounded_k0_execution_plan();
    plan.domain_mesh_mode = fullmag_ir::FemDomainMeshModeIR::SharedDomainMeshWithAir;
    plan.mesh.periodic_node_pairs.clear();
    plan.mesh.periodic_boundary_pairs.clear();
    plan.mesh_name = plan.mesh.mesh_name.clone();
    plan.spin_wave_bc = SpinWaveBoundaryConditionIR::Legacy(SpinWaveBoundaryKindIR::Free);
    plan.magnetostatic_bc = fullmag_ir::MagnetostaticBoundaryConditionIR::OpenAirboxK0;
    plan.demag_realization = Some(fullmag_ir::ResolvedFemDemagIR::PoissonRobin);
    plan
}

pub(super) fn bounded_floquet_dynamic_demag_execution_plan() -> FemEigenPlanIR {
    let mut plan = bounded_k0_execution_plan();
    plan.domain_mesh_mode = fullmag_ir::FemDomainMeshModeIR::SharedDomainMeshWithAir;
    plan.magnetostatic_bc = fullmag_ir::MagnetostaticBoundaryConditionIR::FloquetAirbox;
    plan.demag_realization = Some(fullmag_ir::ResolvedFemDemagIR::PoissonRobin);
    plan.target = fullmag_ir::EigenTargetIR::FrequencyWindow {
        frequency_min_hz: 1.0e8,
        frequency_max_hz: 5.0e9,
    };
    configure_x_floquet_request(&mut plan);
    // The shared-domain fixture carries both x/y geometric pair sets. The
    // authored Floquet request must match all of them, including zero phase
    // along y when k points along x.
    let SpinWaveBoundaryConditionIR::Config(config) = &mut plan.spin_wave_bc else {
        unreachable!("configured Floquet fixture has explicit boundary intent");
    };
    config.boundary_pair_id = None;
    config.pair_ids = vec!["x_faces".to_string(), "y_faces".to_string()];
    assert!(native_cpu_modal_window_has_floquet_dynamic_demag_path(&plan));
    plan
}

pub(super) fn bounded_floquet_gpu_execution_plan() -> FemEigenPlanIR {
    let mut plan = bounded_floquet_dynamic_demag_execution_plan();
    plan.target = fullmag_ir::EigenTargetIR::Nearest {
        frequency_hz: 2.0e9,
    };
    plan.magnetostatic_bc = fullmag_ir::MagnetostaticBoundaryConditionIR::FloquetAirbox;
    plan.material.damping = 0.0;
    assert!(native_gpu_modal_window_has_floquet_dynamic_demag_path(&plan));
    plan
}

fn exact_k0_resolution(
    device: fullmag_ir::ExecutionDevice,
) -> fullmag_ir::FemEigenExecutionResolutionIR {
    let resolved_engine = match device {
        fullmag_ir::ExecutionDevice::Cpu => {
            fullmag_ir::FemEigenEngineIR::K0PoissonAirboxCpuSchurSlepc
        }
        fullmag_ir::ExecutionDevice::Gpu => fullmag_ir::FemEigenEngineIR::GpuModalDeviceKrylov,
        fullmag_ir::ExecutionDevice::Auto => fullmag_ir::FemEigenEngineIR::Auto,
    };
    fullmag_ir::FemEigenExecutionResolutionIR {
        requested_device: device,
        resolved_device: device,
        requested_precision: fullmag_ir::ExecutionPrecision::Double,
        resolved_precision: fullmag_ir::ExecutionPrecision::Double,
        requested_engine: resolved_engine,
        resolved_engine,
        fallback_used: false,
        fallback_reason: None,
        selection_reason: "test.exact_k0_resolution".to_string(),
    }
}

fn exact_floquet_dynamic_demag_resolution(
    requested_device: fullmag_ir::ExecutionDevice,
) -> fullmag_ir::FemEigenExecutionResolutionIR {
    let (resolved_device, resolved_engine, selection_reason) = match requested_device {
        fullmag_ir::ExecutionDevice::Gpu => (
            fullmag_ir::ExecutionDevice::Gpu,
            fullmag_ir::FemEigenEngineIR::GpuModalDeviceKrylov,
            "fem_eigen.floquet_airbox_dynamic_demag.explicit_gpu",
        ),
        _ => (
            fullmag_ir::ExecutionDevice::Cpu,
            fullmag_ir::FemEigenEngineIR::FloquetAirboxCpuSchurSlepc,
            "fem_eigen.floquet_airbox_dynamic_demag.explicit_cpu",
        ),
    };
    fullmag_ir::FemEigenExecutionResolutionIR {
        requested_device,
        resolved_device,
        requested_precision: fullmag_ir::ExecutionPrecision::Double,
        resolved_precision: fullmag_ir::ExecutionPrecision::Double,
        requested_engine: fullmag_ir::FemEigenEngineIR::Auto,
        resolved_engine,
        fallback_used: false,
        fallback_reason: None,
        selection_reason: selection_reason.to_string(),
    }
}

fn materialized_k0_execution_plan(
    device: fullmag_ir::ExecutionDevice,
) -> (fullmag_ir::ProblemIR, fullmag_ir::ExecutionPlanIR) {
    let requested_device = match device {
        fullmag_ir::ExecutionDevice::Auto => "auto",
        fullmag_ir::ExecutionDevice::Cpu => "cpu",
        fullmag_ir::ExecutionDevice::Gpu => "gpu",
    };
    let problem = real_bounded_k0_problem(requested_device, None);
    let execution_plan = fullmag_plan::plan(&problem).expect("real bounded K0 ProblemIR must plan");
    (problem, execution_plan)
}

pub(super) fn real_bounded_k0_problem(
    requested_device: &str,
    runtime_override: Option<serde_json::Value>,
) -> fullmag_ir::ProblemIR {
    let mut runtime_metadata = serde_json::Map::new();
    runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({"device": requested_device, "precision": "double"}),
    );
    if let Some(runtime_override) = runtime_override {
        runtime_metadata.insert("runtime_device_override".to_string(), runtime_override);
    }
    let mut problem: fullmag_ir::ProblemIR = serde_json::from_value(serde_json::json!({
        "ir_version": fullmag_ir::IR_VERSION,
        "problem_meta": {
            "name": "runner_exact_k0_execution_contract",
            "description": "Standalone bounded K0 planner fixture",
            "script_language": "python",
            "script_source": null,
            "script_api_version": fullmag_ir::IR_VERSION,
            "serializer_version": fullmag_ir::IR_VERSION,
            "entrypoint_kind": "build",
            "source_hash": null,
            "runtime_metadata": runtime_metadata,
            "backend_revision": null,
            "seeds": [],
        },
        "geometry": {
            "entries": [{
                "kind": "box",
                "name": "strip",
                "size": [2.0e-7, 2.0e-8, 6.0e-9],
            }],
        },
        "regions": [{"name": "strip", "geometry": "strip"}],
        "materials": [{
            "name": "Py",
            "saturation_magnetisation": 800000.0,
            "exchange_stiffness": 1.3e-11,
            "damping": 0.0,
            "uniaxial_anisotropy": null,
            "anisotropy_axis": null,
        }],
        "magnets": [{
            "name": "strip",
            "region": "strip",
            "material": "Py",
            "initial_magnetization": {"kind": "uniform", "value": [1.0, 0.0, 0.0]},
        }],
        "energy_terms": [
            {"kind": "exchange"},
            {"kind": "demag", "realization": "auto"},
            {"kind": "zeeman", "B": [0.02, 0.0, 0.0]},
        ],
        "study": {
            "kind": "eigenmodes",
            "dynamics": {
                "kind": "llg",
                "gyromagnetic_ratio": 221100.0,
                "integrator": "heun",
                "fixed_timestep": 1.0e-13,
            },
            "operator": {"kind": "full_2x2", "include_demag": true},
            "count": 1,
            "target": {
                "kind": "frequency_window",
                "frequency_min_hz": 1.0e8,
                "frequency_max_hz": 2.5e10,
            },
            "equilibrium": {"kind": "provided"},
            "k_sampling": {"kind": "single", "k_vector": [0.0, 0.0, 0.0]},
            "normalization": "unit_l2",
            "damping_policy": "ignore",
            "spin_wave_bc": {
                "kind": "periodic",
                "boundary_pair_id": "x_faces",
            },
            "magnetostatic_bc": "periodic_airbox_k0",
            "sampling": {
                "outputs": [{"kind": "eigen_spectrum", "quantity": "eigenfrequency"}],
            },
        },
        "backend_policy": {
            "requested_backend": "fem",
            "execution_precision": "double",
            "discretization_hints": {
                "fdm": null,
                "fem": {"order": 1, "hmax": 2.0e-9},
                "hybrid": null,
            },
        },
        "validation_profile": {"execution_mode": "strict"},
        "pbc": {
            "axes": ["periodic", "periodic", "open"],
            "demag": "periodic_airbox_k0",
        },
    }))
    .expect("standalone bounded K0 ProblemIR JSON must deserialize");

    let mut mesh = fullmag_ir::MeshIR {
        quadratic_geometry: None,
        mesh_name: "runner_exact_k0_shared_domain".to_string(),
        nodes: vec![
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
            [2.0, 0.0, 0.0],
            [3.0, 0.0, 0.0],
            [2.0, 1.0, 0.0],
            [2.0, 0.0, 1.0],
        ],
        cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3], [4, 5, 6, 7]]),
        element_markers: vec![1, 0],
        facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![[0, 1, 2], [4, 5, 6]]),
        boundary_markers: vec![10, 99],
        periodic_boundary_pairs: vec![fullmag_ir::MeshPeriodicBoundaryPairIR {
            pair_id: "x_faces".to_string(),
            source_marker: None,
            destination_marker: None,
            marker_a: 10,
            marker_b: 11,
            translation: Some([1.0, 0.0, 0.0]),
            tolerance: None,
            axis_hint: None,
            orientation: None,
            pairing_policy: None,
        }],
        periodic_node_pairs: vec![
            fullmag_ir::MeshPeriodicNodePairIR {
                pair_id: "x_faces".to_string(),
                node_a: 0,
                node_b: 1,
            },
            fullmag_ir::MeshPeriodicNodePairIR {
                pair_id: "x_faces".to_string(),
                node_a: 4,
                node_b: 5,
            },
        ],
        per_domain_quality: std::collections::HashMap::new(),
    };
    complete_real_k0_fixture_boundaries(&mut mesh);
    problem.geometry_assets = Some(fullmag_ir::GeometryAssetsIR {
        fdm_grid_assets: Vec::new(),
        fem_mesh_assets: Vec::new(),
        fem_domain_mesh_asset: Some(fullmag_ir::FemDomainMeshAssetIR {
            mesh_source: None,
            mesh: Some(mesh),
            region_markers: vec![fullmag_ir::FemDomainRegionMarkerIR {
                geometry_name: "strip".to_string(),
                marker: 1,
            }],
            object_region_markers: Vec::new(),
            build_report: None,
        }),
    });
    problem
}

fn complete_real_k0_fixture_boundaries(mesh: &mut fullmag_ir::MeshIR) {
    let mut topology: std::collections::BTreeMap<[u32; 3], Vec<bool>> =
        std::collections::BTreeMap::new();
    for (index, element) in mesh
        .require_tet4_elements()
        .expect("fixture must contain tet4 elements")
        .iter()
        .enumerate()
    {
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
        .expect("fixture must contain tri3 facets")
        .iter()
        .map(|face| {
            let mut key = *face;
            key.sort_unstable();
            key
        })
        .collect::<std::collections::BTreeSet<_>>();
    let magnetic_marker = 100;
    let interface_marker = 101;
    for (face, adjacent) in topology {
        if existing.contains(&face) {
            continue;
        }
        let marker = match adjacent.as_slice() {
            [is_air] if *is_air => 99,
            [is_air] if !*is_air => magnetic_marker,
            [first, second] if first != second => interface_marker,
            _ => continue,
        };
        mesh.push_tri3_facet(face)
            .expect("fixture boundary facet must be valid");
        mesh.boundary_markers.push(marker);
    }
}

#[test]
fn planned_k0_cpu_resolution_resists_gpu_environment_and_dispatches_cpu_schur() {
    let _env = crate::solver_runtime::selection::FEM_SELECTION_ENV_LOCK
        .lock()
        .expect("env mutex");
    let plan = bounded_k0_execution_plan();
    let resolution = exact_k0_resolution(fullmag_ir::ExecutionDevice::Cpu);
    unsafe {
        std::env::set_var("FULLMAG_FEM_EXECUTION", "gpu");
    }
    let execution = resolve_fem_eigen_execution_resolution(&plan, Some(&resolution))
        .expect("the materialized CPU resolution must win")
        .expect("bounded K0 must have an exact execution");
    unsafe {
        std::env::remove_var("FULLMAG_FEM_EXECUTION");
    }

    assert_eq!(execution.lane(), FemEigenExecutionLane::Cpu);
    assert_eq!(
        execution.native_target(),
        Some(native_fem::NativeModalExecutionTarget::ProductionCpu)
    );
    assert_eq!(execution.engine_id(), "k0_poisson_airbox_cpu_schur_slepc");
}

#[test]
fn planned_k0_gpu_resolution_resists_cpu_environment_and_dispatches_device_krylov() {
    let _env = crate::solver_runtime::selection::FEM_SELECTION_ENV_LOCK
        .lock()
        .expect("env mutex");
    let plan = bounded_k0_execution_plan();
    let resolution = exact_k0_resolution(fullmag_ir::ExecutionDevice::Gpu);
    unsafe {
        std::env::set_var("FULLMAG_FEM_EXECUTION", "cpu");
    }
    let execution = resolve_fem_eigen_execution_resolution(&plan, Some(&resolution))
        .expect("the materialized GPU resolution must win")
        .expect("bounded K0 must have an exact execution");
    unsafe {
        std::env::remove_var("FULLMAG_FEM_EXECUTION");
    }

    assert_eq!(execution.lane(), FemEigenExecutionLane::Gpu);
    assert_eq!(
        execution.native_target(),
        Some(native_fem::NativeModalExecutionTarget::ProductionGpu)
    );
    assert_eq!(execution.engine_id(), "gpu_modal_device_krylov");
}

#[test]
fn planned_floquet_dynamic_demag_cpu_resolution_dispatches_distinct_engine() {
    let plan = bounded_floquet_dynamic_demag_execution_plan();
    let resolution = exact_floquet_dynamic_demag_resolution(fullmag_ir::ExecutionDevice::Cpu);
    let execution = resolve_fem_eigen_execution_resolution(&plan, Some(&resolution))
        .expect("the materialized Floquet dynamic-demag resolution must validate")
        .expect("bounded Floquet dynamic-demag plans must have an exact execution");

    assert_eq!(execution.lane(), FemEigenExecutionLane::Cpu);
    assert_eq!(
        execution.native_target(),
        Some(native_fem::NativeModalExecutionTarget::ProductionCpu)
    );
    assert_eq!(execution.engine_id(), "floquet_airbox_cpu_schur_slepc");
}

#[test]
fn planned_floquet_dynamic_demag_nearest_target_dispatches_same_cpu_engine() {
    let mut plan = bounded_floquet_dynamic_demag_execution_plan();
    plan.target = fullmag_ir::EigenTargetIR::Nearest {
        frequency_hz: 2.0e9,
    };
    plan.k_sampling = Some(fullmag_ir::KSamplingIR::Path {
        points: vec![
            fullmag_ir::KPointIR {
                label: Some("Γ".to_string()),
                k_vector: [0.0, 0.0, 0.0],
            },
            fullmag_ir::KPointIR {
                label: Some("X".to_string()),
                k_vector: [1.0e6, 0.0, 0.0],
            },
        ],
        samples_per_segment: vec![2],
        closed: false,
    });

    let resolution = exact_floquet_dynamic_demag_resolution(fullmag_ir::ExecutionDevice::Cpu);
    let execution = resolve_fem_eigen_execution_resolution(&plan, Some(&resolution))
        .expect("nearest Floquet dynamic-demag resolution must validate")
        .expect("nearest Floquet path must retain the exact CPU execution");

    assert_eq!(execution.lane(), FemEigenExecutionLane::Cpu);
    assert_eq!(
        execution.native_target(),
        Some(native_fem::NativeModalExecutionTarget::ProductionCpu)
    );
    assert_eq!(execution.engine_id(), "floquet_airbox_cpu_schur_slepc");
}

#[test]
fn planned_floquet_dynamic_demag_gpu_resolution_dispatches_exact_nearest_lane() {
    let plan = bounded_floquet_gpu_execution_plan();
    let resolution = exact_floquet_dynamic_demag_resolution(fullmag_ir::ExecutionDevice::Gpu);
    let execution = resolve_fem_eigen_execution_resolution(&plan, Some(&resolution))
        .expect("explicit Floquet GPU resolution must validate for the exact bounded slice")
        .expect("explicit bounded Floquet GPU must have an exact execution");

    assert_eq!(execution.lane(), FemEigenExecutionLane::Gpu);
    assert_eq!(
        execution.native_target(),
        Some(native_fem::NativeModalExecutionTarget::ProductionGpu)
    );
    assert_eq!(execution.engine_id(), "gpu_modal_device_krylov");
}

#[test]
fn planned_floquet_gpu_empty_selector_uses_the_complete_mesh_pair_set() {
    let mut plan = bounded_floquet_gpu_execution_plan();
    let SpinWaveBoundaryConditionIR::Config(config) = &mut plan.spin_wave_bc else {
        unreachable!("the bounded Floquet fixture uses structured boundary conditions");
    };
    config.pair_ids.clear();
    let resolution = exact_floquet_dynamic_demag_resolution(fullmag_ir::ExecutionDevice::Gpu);
    let execution = resolve_fem_eigen_execution_resolution(&plan, Some(&resolution))
        .expect("empty selector uses every certified mesh pair")
        .expect("the exact GPU resolution survives implicit pair selection");
    assert_eq!(execution.lane(), FemEigenExecutionLane::Gpu);
}

#[test]
fn planned_floquet_dynamic_demag_gpu_resolution_rejects_window_and_path_without_fallback() {
    // O-2: GPU Floquet cuDSS now admits FrequencyWindow and KPath (while Lowest remains rejected).
    let mut plan = bounded_floquet_gpu_execution_plan();
    plan.target = fullmag_ir::EigenTargetIR::FrequencyWindow {
        frequency_min_hz: 1.0e8,
        frequency_max_hz: 5.0e9,
    };
    let resolution = exact_floquet_dynamic_demag_resolution(fullmag_ir::ExecutionDevice::Gpu);
    let execution = resolve_fem_eigen_execution_resolution(&plan, Some(&resolution))
        .expect("O-2: GPU Floquet cuDSS admits FrequencyWindow")
        .expect("GPU Floquet FrequencyWindow resolves to GPU lane");
    assert_eq!(execution.lane(), FemEigenExecutionLane::Gpu);

    let mut plan = bounded_floquet_gpu_execution_plan();
    plan.k_sampling = Some(fullmag_ir::KSamplingIR::Path {
        points: vec![
            fullmag_ir::KPointIR {
                label: Some("Gamma".to_string()),
                k_vector: [0.0, 0.0, 0.0],
            },
            fullmag_ir::KPointIR {
                label: Some("X".to_string()),
                k_vector: [1.0e6, 0.0, 0.0],
            },
        ],
        samples_per_segment: vec![2],
        closed: false,
    });
    let execution = resolve_fem_eigen_execution_resolution(&plan, Some(&resolution))
        .expect("O-2: GPU Floquet cuDSS admits KPath")
        .expect("GPU Floquet KPath resolves to GPU lane");
    assert_eq!(execution.lane(), FemEigenExecutionLane::Gpu);

    let mut lowest = bounded_floquet_gpu_execution_plan();
    lowest.target = fullmag_ir::EigenTargetIR::Lowest;
    let error = resolve_fem_eigen_execution_resolution(&lowest, Some(&resolution))
        .expect_err("GPU Floquet cuDSS still rejects Lowest target without fallback");
    assert!(
        error
            .message
            .contains("planned_fem_eigen_resolution_scope_mismatch"),
        "unexpected error: {}",
        error.message
    );
}

#[test]
fn planned_floquet_dynamic_demag_gpu_resolution_fails_closed_on_unbounded_scope() {
    let mut plan = bounded_floquet_dynamic_demag_execution_plan();
    plan.fe_order = 2;
    let resolution = exact_floquet_dynamic_demag_resolution(fullmag_ir::ExecutionDevice::Gpu);
    let error = resolve_fem_eigen_execution_resolution(&plan, Some(&resolution))
        .expect_err("a P2 Floquet plan must not admit P1-only explicit GPU");
    assert!(error
        .message
        .contains("resolved engine does not match the bounded modal plan scope"));
}

#[test]
fn planned_k0_rejects_floquet_dynamic_demag_resolution_scope() {
    let plan = bounded_k0_execution_plan();
    let mut resolution = exact_floquet_dynamic_demag_resolution(fullmag_ir::ExecutionDevice::Cpu);
    resolution.selection_reason = "test.floquet_dynamic_demag_resolution".to_string();
    let error = resolve_fem_eigen_execution_resolution(&plan, Some(&resolution))
        .expect_err("a plain K0 plan must not accept the Floquet dynamic-demag engine");
    assert!(error
        .message
        .contains("resolved engine does not match the bounded modal plan scope"));
}

#[test]
fn planned_k0_runtime_capabilities_and_session_report_one_exact_engine() {
    for (device, expected_runtime_engine, expected_exact_engine, expected_accelerator) in [
        (
            fullmag_ir::ExecutionDevice::Cpu,
            "fem_eigen_cpu_baseline",
            fullmag_ir::FemEigenEngineIR::K0PoissonAirboxCpuSchurSlepc,
            "cpu",
        ),
        (
            fullmag_ir::ExecutionDevice::Gpu,
            "fem_eigen_native_gpu",
            fullmag_ir::FemEigenEngineIR::GpuModalDeviceKrylov,
            "gpu",
        ),
    ] {
        let (problem, plan) = materialized_k0_execution_plan(device);
        let runtime = crate::resolve_planned_runtime_engine(&problem, &plan)
            .expect("exact planned runtime engine");
        assert_eq!(runtime.engine_id, expected_runtime_engine);
        assert_eq!(runtime.accelerator, expected_accelerator);

        let capabilities = crate::resolve_planned_runtime_capabilities(&problem, &plan)
            .expect("exact planned capabilities");
        assert_eq!(capabilities.engine_id.as_str(), expected_runtime_engine);

        let session = crate::resolve_planned_session_runtime_with_registry_and_preview(
            &problem, &plan, None, false,
        )
        .expect("exact planned session runtime");
        assert_eq!(
            session.resolved_engine_id.as_deref(),
            Some(expected_runtime_engine)
        );
        assert_eq!(session.resolved_device, expected_accelerator);
        assert_eq!(session.resolved_precision, "double");
        assert!(session.resolved_fallback.is_none());
        assert_eq!(
            plan.provenance
                .fem_eigen_execution_resolution
                .as_ref()
                .map(|resolution| resolution.resolved_engine),
            Some(expected_exact_engine)
        );
    }
}

#[test]
fn all_active_planned_entrypoints_preserve_exact_k0_dispatch_and_persisted_provenance() {
    let problem = real_bounded_k0_problem("cpu", None);
    let plan = fullmag_plan::plan(&problem).expect("real bounded K0 ProblemIR must plan");
    let fem = match &plan.backend_plan {
        fullmag_ir::BackendPlanIR::FemEigen(fem) => fem,
        other => panic!("expected real FEM eigen plan, got {other:?}"),
    };
    let execution = crate::dispatch::resolve_planned_fem_eigen_execution(&problem, &plan, fem)
        .expect("real exact K0 execution must resolve");
    let expected_resolution = plan
        .provenance
        .fem_eigen_execution_resolution
        .as_ref()
        .expect("real K0 plan must publish an execution resolution")
        .clone();
    assert_eq!(execution.lane(), FemEigenExecutionLane::Cpu);
    assert_eq!(
        execution.native_target(),
        Some(native_fem::NativeModalExecutionTarget::ProductionCpu)
    );

    for route in ["basic", "callback", "live_preview"] {
        let mut fake_executed = bias_field_sweep_run_fixture(0, RunStatus::Completed);
        fake_executed.initial_magnetization = fem.equilibrium_magnetization.clone();
        fake_executed.result.final_magnetization = fem.equilibrium_magnetization.clone();
        fake_executed
            .provenance
            .fem_eigen_native_execution_attestation = Some(execution.native_attestation(
            Some(1),
            "k0_poisson_airbox_cpu_schur_slepc",
            0,
            "none",
        ));
        let seam = crate::dispatch::install_test_fem_eigen_execution_seam(
            &fem.mesh.mesh_name,
            fake_executed,
        );
        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-real-k0-entrypoint-{route}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("system time")
                .as_nanos(),
        ));
        let run_result = match route {
            "basic" => crate::run_planned_problem(&problem, &plan, 0.0, &output_dir),
            "callback" => crate::run_planned_problem_with_callback(
                &problem,
                &plan,
                0.0,
                &output_dir,
                1,
                |_| StepAction::Continue,
            ),
            "live_preview" => {
                let display_selection = || crate::DisplaySelectionState::default();
                crate::run_planned_problem_with_live_preview_interruptible_with_initial_snapshot(
                    &problem,
                    &plan,
                    0.0,
                    &output_dir,
                    1,
                    &display_selection,
                    None,
                    false,
                    |_| StepAction::Continue,
                )
            }
            _ => unreachable!("enumerated entrypoint route"),
        }
        .unwrap_or_else(|error| panic!("{route} entrypoint failed: {}", error.message));
        assert_eq!(run_result.status, RunStatus::Completed);

        let observations = seam.take_observations();
        assert_eq!(observations.len(), 1, "{route} must dispatch exactly once");
        let observation = &observations[0];
        assert_eq!(
            observation.entrypoint,
            if route == "basic" {
                "execute_fem_eigen"
            } else {
                "execute_fem_eigen_with_progress"
            }
        );
        assert_eq!(observation.lane, FemEigenExecutionLane::Cpu);
        assert_eq!(
            observation.native_target,
            Some(native_fem::NativeModalExecutionTarget::ProductionCpu)
        );
        assert_eq!(observation.resolution, expected_resolution);
        assert_eq!(
            seam.generic_resolver_calls(),
            0,
            "{route} must not re-enter the generic FEM resolver"
        );

        let generation = crate::artifact_generation::capture(&output_dir)
            .expect("entrypoint generation marker must be readable")
            .expect("FEM eigen entrypoint must publish an artifact generation");
        assert!(
            generation.is_immutable(),
            "FEM eigen metadata must be read from the immutable v2 generation"
        );
        assert!(
            !output_dir.join("metadata.json").exists(),
            "immutable FEM eigen publication must not depend on a mutable root metadata alias"
        );
        let metadata_bytes = generation
            .read_member(&output_dir, "metadata.json")
            .expect("entrypoint generation must contain captured metadata.json");
        let metadata: serde_json::Value =
            serde_json::from_slice(&metadata_bytes).expect("captured metadata.json must be valid JSON");
        let provenance = &metadata["execution_provenance"];
        assert_eq!(provenance["execution_engine"], "fem_eigen_cpu_baseline");
        assert_eq!(
            provenance["fem_eigen_execution_resolution"],
            serde_json::to_value(&expected_resolution)
                .expect("accepted execution resolution must serialize")
        );
        assert!(provenance["resolved_fallback"].is_null());
        assert_eq!(
            provenance["fem_eigen_native_execution_attestation"]["requested_target"],
            "production_cpu"
        );
        assert_eq!(
            provenance["fem_eigen_native_execution_attestation"]["resolved_target"],
            "production_cpu"
        );
        assert_eq!(
            provenance["fem_eigen_native_execution_attestation"]["fallback_used"],
            false
        );
        assert!(provenance["fem_eigen_native_execution_attestation"]
            .get("fallback_reason")
            .is_none());

        drop(seam);
        std::fs::remove_dir_all(&output_dir).expect("remove entrypoint artifact fixture");
    }
}

#[test]
fn real_planner_resolution_drives_native_diagnostics_and_execution_provenance() {
    let cases = [
        (
            "cpu",
            None,
            fullmag_ir::ExecutionDevice::Cpu,
            fullmag_ir::FemEigenEngineIR::K0PoissonAirboxCpuSchurSlepc,
            native_fem::NativeModalExecutionTarget::ProductionCpu,
            1,
            "k0_poisson_airbox_cpu_schur_slepc",
            false,
        ),
        (
            "gpu",
            None,
            fullmag_ir::ExecutionDevice::Gpu,
            fullmag_ir::FemEigenEngineIR::GpuModalDeviceKrylov,
            native_fem::NativeModalExecutionTarget::ProductionGpu,
            2,
            "k0_poisson_airbox_gpu_petsc_slepc",
            false,
        ),
        (
            "auto",
            Some(serde_json::json!({
                "device": "cpu",
                "source": "managed_launcher",
                "fallback_reason": "gpu_modal_device_krylov_unavailable",
            })),
            fullmag_ir::ExecutionDevice::Cpu,
            fullmag_ir::FemEigenEngineIR::K0PoissonAirboxCpuSchurSlepc,
            native_fem::NativeModalExecutionTarget::ProductionCpu,
            1,
            "k0_poisson_airbox_cpu_schur_slepc",
            true,
        ),
    ];

    for (
        requested_device,
        runtime_override,
        resolved_device,
        resolved_engine,
        native_target,
        resolved_target,
        native_engine_id,
        planner_fallback_used,
    ) in cases
    {
        let problem = real_bounded_k0_problem(requested_device, runtime_override);
        let plan = fullmag_plan::plan(&problem).expect("real bounded K0 ProblemIR must plan");
        let fem = match &plan.backend_plan {
            fullmag_ir::BackendPlanIR::FemEigen(fem) => fem,
            other => panic!("expected real FEM eigen plan, got {other:?}"),
        };
        let execution = resolve_planned_fem_eigen_execution(&plan, fem)
            .expect("real exact K0 resolution must validate")
            .expect("real exact K0 plan must carry a resolution");
        assert_eq!(execution.native_target(), Some(native_target));
        let resolution = execution
            .resolution()
            .expect("exact execution must expose its accepted resolution");
        assert_eq!(resolution.resolved_device, resolved_device);
        assert_eq!(resolution.resolved_engine, resolved_engine);
        assert_eq!(resolution.fallback_used, planner_fallback_used);

        let native_attestation =
            execution.native_attestation(Some(resolved_target), native_engine_id, 0, "none");
        let mut diagnostics = serde_json::json!({
            "requested_execution": {
                "device": "incorrect_adapter_reconstruction",
            },
            "resolved_execution": {
                "device": "incorrect_adapter_reconstruction",
                "engine": "incorrect_adapter_reconstruction",
                "implementation_id": "native_adapter_implementation_detail",
            },
        });
        bind_planned_execution_diagnostics(&mut diagnostics, fem, execution, &native_attestation)
            .expect("planned execution must bind native diagnostics");

        assert_eq!(
            diagnostics["fem_eigen_execution_resolution"],
            serde_json::to_value(resolution).expect("resolution must serialize")
        );
        assert_eq!(
            diagnostics["requested_execution"]["device"],
            requested_device
        );
        assert_eq!(
            diagnostics["resolved_execution"]["device"],
            serde_json::to_value(resolved_device).expect("device must serialize")
        );
        assert_eq!(
            diagnostics["resolved_execution"]["engine"],
            serde_json::to_value(resolved_engine).expect("engine must serialize")
        );
        assert_eq!(
            diagnostics["resolved_execution"]["implementation_id"],
            "native_adapter_implementation_detail"
        );
        assert_eq!(
            diagnostics["resolved_execution"]["fallback_used"],
            planner_fallback_used
        );
        assert_eq!(
            diagnostics["native_execution_attestation"]["fallback_used"],
            false
        );
        assert_eq!(
            diagnostics["native_execution_attestation"]["resolved_engine_id"],
            native_engine_id
        );
        assert!(diagnostics["native_execution_attestation"]
            .get("fallback_reason")
            .is_none());

        let mut provenance = ExecutionProvenance::default();
        provenance.fem_eigen_native_execution_attestation = Some(native_attestation.clone());
        execution.bind_execution_provenance(&mut provenance);
        assert_eq!(
            provenance.execution_engine,
            if resolved_device == fullmag_ir::ExecutionDevice::Gpu {
                "fem_eigen_native_gpu"
            } else {
                "fem_eigen_cpu_baseline"
            }
        );
        assert_eq!(
            provenance.fem_eigen_execution_resolution.as_ref(),
            Some(resolution)
        );
        assert_eq!(
            provenance.resolved_fallback.is_some(),
            planner_fallback_used
        );
        assert_eq!(
            provenance.fem_eigen_native_execution_attestation.as_ref(),
            Some(&native_attestation)
        );
    }
}

#[test]
fn planned_k0_gpu_session_rejects_cpu_only_registry_without_fallback() {
    let (problem, plan) = materialized_k0_execution_plan(fullmag_ir::ExecutionDevice::Gpu);
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("system time")
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "fullmag-exact-eigen-registry-{}-{unique}",
        std::process::id()
    ));
    let pack = root.join("fem-cpu");
    std::fs::create_dir_all(pack.join("bin")).expect("create runtime pack");
    std::fs::write(pack.join("bin/worker"), b"stub").expect("write worker");
    std::fs::write(
        pack.join("manifest.json"),
        r#"{
          "family":"fem-cpu",
          "version":"1",
          "worker":"bin/worker",
          "engines":[{"backend":"fem","device":"cpu","precision":"double","public":true}]
        }"#,
    )
    .expect("write manifest");
    let registry = crate::RuntimeRegistry::discover(&root);
    let error = crate::resolve_planned_session_runtime_with_registry_and_preview(
        &problem,
        &plan,
        Some(&registry),
        false,
    )
    .expect_err("CPU-only registry cannot replace planned GPU execution");
    let _ = std::fs::remove_dir_all(&root);
    assert!(error
        .message
        .contains("planned_fem_eigen_runtime_unavailable"));
    assert!(error.message.contains("gpu_modal_device_krylov"));
}

#[test]
fn planned_k0_missing_auto_or_mismatched_resolution_fails_closed() {
    let plan = bounded_k0_execution_plan();
    let missing = resolve_fem_eigen_execution_resolution(&plan, None)
        .expect_err("bounded K0 without materialized resolution must require replanning");
    assert!(missing
        .message
        .contains("planned_fem_eigen_resolution_missing"));

    let auto = exact_k0_resolution(fullmag_ir::ExecutionDevice::Auto);
    let auto_error = resolve_fem_eigen_execution_resolution(&plan, Some(&auto))
        .expect_err("resolved auto is not executable");
    assert!(auto_error
        .message
        .contains("planned_fem_eigen_resolved_engine_auto"));

    let mut mismatch = exact_k0_resolution(fullmag_ir::ExecutionDevice::Cpu);
    mismatch.resolved_device = fullmag_ir::ExecutionDevice::Gpu;
    let mismatch_error = resolve_fem_eigen_execution_resolution(&plan, Some(&mismatch))
        .expect_err("CPU engine with GPU device must fail closed");
    assert!(mismatch_error
        .message
        .contains("planned_fem_eigen_resolution_mismatch"));
}

#[test]
fn planned_k0_rejects_fallback_inconsistency_and_explicit_fallback() {
    let plan = bounded_k0_execution_plan();
    let mut inconsistent = exact_k0_resolution(fullmag_ir::ExecutionDevice::Cpu);
    inconsistent.fallback_used = true;
    let inconsistency = resolve_fem_eigen_execution_resolution(&plan, Some(&inconsistent))
        .expect_err("fallback flag and reason must agree");
    assert!(inconsistency
        .message
        .contains("planned_fem_eigen_fallback_inconsistent"));

    inconsistent.fallback_reason = Some("forbidden_runtime_fallback".to_string());
    let explicit = resolve_fem_eigen_execution_resolution(&plan, Some(&inconsistent))
        .expect_err("explicit CPU cannot carry fallback");
    assert!(explicit
        .message
        .contains("planned_fem_eigen_explicit_fallback_forbidden"));
}

#[test]
fn planned_k0_rejects_sweep_sample_mismatch_before_executor_entry() {
    let mut plan = bounded_k0_execution_plan();
    let resolution = exact_k0_resolution(fullmag_ir::ExecutionDevice::Cpu);
    plan.bias_field_samples = vec![fullmag_ir::FemEigenBiasFieldSamplePlanIR {
        sample_index: 0,
        field_a_per_m: [20_000.0, 0.0, 0.0],
        equilibrium_policy: fullmag_ir::BiasFieldSweepEquilibriumPolicyIR::RelaxEach,
        continuation_seed: fullmag_ir::BiasFieldSweepContinuationSeedIR::InitialState,
        execution: exact_k0_resolution(fullmag_ir::ExecutionDevice::Gpu),
    }];
    let mut executor_calls = 0;
    let error = execute_bias_field_sweep_with_planned_execution(
        &plan,
        &resolution,
        |_sample_plan, _sample_position| {
            executor_calls += 1;
            unreachable!("mismatched sample resolution must fail before executor entry")
        },
    )
    .expect_err("mismatched sample execution must reject the complete sweep");

    assert_eq!(executor_calls, 0);
    assert!(error
        .message
        .contains("planned_fem_eigen_sweep_resolution_mismatch"));
}

#[test]
fn exact_execution_is_rejected_for_reference_oracles_while_none_remains_isolated() {
    let mut plan = minimal_native_modal_plan();
    plan.k_sampling = Some(fullmag_ir::KSamplingIR::Path {
        points: vec![fullmag_ir::KPointIR {
            label: Some("G".to_string()),
            k_vector: [0.0, 0.0, 0.0],
        }],
        samples_per_segment: Vec::new(),
        closed: false,
    });
    plan.operator.include_demag = true;
    plan.enable_demag = true;
    plan.spin_wave_bc =
        fullmag_ir::SpinWaveBoundaryConditionIR::Config(fullmag_ir::SpinWaveBoundaryConfigIR {
            kind: fullmag_ir::SpinWaveBoundaryKindIR::Floquet,
            boundary_pair_id: None,
            pair_ids: Vec::new(),
            phase_convention: fullmag_ir::PhaseConventionIR::default(),
            surface_anisotropy_ks: None,
            surface_anisotropy_axis: None,
        });
    plan.k0_kittel_validation = Some(fullmag_ir::FemEigenK0KittelValidationIR {
        kind: "k0_kittel_field_sweep".to_string(),
        case_id: Some("K0-3".to_string()),
        demag_kind: Some("synthetic_demag_factor".to_string()),
        model: "thin_film_in_plane".to_string(),
        field_units: "A_per_m".to_string(),
        relative_tolerance: 0.05,
        material: fullmag_ir::FemEigenK0KittelValidationMaterialIR {
            effective_magnetisation: Some(800_000.0),
        },
        samples: vec![fullmag_ir::FemEigenK0KittelValidationSampleIR {
            sample_index: 0,
            bias_field: [20_000.0, 0.0, 0.0],
        }],
    });

    assert!(resolve_fem_eigen_execution_resolution(&plan, None)
        .expect("reference/oracle plan without exact execution remains isolated")
        .is_none());
    let resolution = exact_k0_resolution(fullmag_ir::ExecutionDevice::Cpu);
    let error = resolve_fem_eigen_execution_resolution(&plan, Some(&resolution))
        .expect_err("production resolution must not enter a synthetic reference oracle");
    assert!(error
        .message
        .contains("planned_fem_eigen_reference_resolution_forbidden"));
}

fn add_minimal_shared_domain_periodic_airbox(plan: &mut FemEigenPlanIR) {
    let (mesh, mesh_parts) = modal_v6_multi_part_mesh_and_parts();
    plan.mesh = mesh;
    plan.mesh_parts = mesh_parts;
    plan.equilibrium_magnetization = vec![[1.0, 0.0, 0.0]; plan.mesh.nodes.len()];
    plan.spin_wave_bc = SpinWaveBoundaryConditionIR::Config(fullmag_ir::SpinWaveBoundaryConfigIR {
        kind: SpinWaveBoundaryKindIR::Periodic,
        boundary_pair_id: None,
        pair_ids: vec!["x_faces".to_string(), "y_faces".to_string()],
        phase_convention: fullmag_ir::PhaseConventionIR::default(),
        surface_anisotropy_ks: None,
        surface_anisotropy_axis: None,
    });
    plan.air_box_config = Some(fullmag_ir::AirBoxConfigIR {
        factor: 2.0,
        grading: 1.2,
        boundary_marker: 99,
        bc_kind: Some("robin".to_string()),
        robin_beta_mode: Some("dipole".to_string()),
        robin_beta_factor: Some(2.0),
        shape: Some("bbox".to_string()),
        factor_source: Some("test".to_string()),
        boundary_marker_source: Some("test".to_string()),
    });
}

fn eight_magnetic_node_periodic_airbox_modal_plan() -> FemEigenPlanIR {
    let mut plan = minimal_native_modal_plan();
    plan.mesh = modal_v6_xy_shared_domain_mesh();
    plan.mesh_parts = modal_v6_xy_mesh_parts();
    plan.mesh_name = plan.mesh.mesh_name.clone();
    plan.domain_mesh_mode = fullmag_ir::FemDomainMeshModeIR::SharedDomainMeshWithAir;
    plan.equilibrium_magnetization = vec![[1.0, 0.0, 0.0]; plan.mesh.nodes.len()];
    plan.operator.kind = fullmag_ir::EigenOperatorIR::Full2x2;
    plan.operator.include_demag = true;
    plan.enable_demag = true;
    plan.demag_realization = Some(fullmag_ir::ResolvedFemDemagIR::PoissonRobin);
    plan.damping_policy = EigenDampingPolicyIR::Ignore;
    plan.spin_wave_bc = SpinWaveBoundaryConditionIR::Config(
        fullmag_ir::SpinWaveBoundaryConfigIR {
            kind: SpinWaveBoundaryKindIR::Periodic,
            boundary_pair_id: None,
            pair_ids: vec!["x_faces".to_string(), "y_faces".to_string()],
            phase_convention: fullmag_ir::PhaseConventionIR::default(),
            surface_anisotropy_ks: None,
            surface_anisotropy_axis: None,
        },
    );
    plan.air_box_config = Some(fullmag_ir::AirBoxConfigIR {
        factor: 2.0,
        grading: 1.2,
        boundary_marker: 99,
        bc_kind: Some("robin".to_string()),
        robin_beta_mode: Some("dipole".to_string()),
        robin_beta_factor: Some(2.0),
        shape: Some("bbox".to_string()),
        factor_source: Some("test".to_string()),
        boundary_marker_source: Some("test".to_string()),
    });
    plan
}

#[test]
fn modal_participation_context_aggregates_same_object_parts_by_markers() {
    let mut plan = minimal_native_modal_plan();
    add_minimal_shared_domain_periodic_airbox(&mut plan);

    let context = modal_participation_mesh_context(&plan)
        .expect("canonical magnetic mesh parts must define participation membership");

    assert_eq!(context.source_mesh_identity.mesh_id, plan.mesh_name);
    assert_eq!(
        context.source_mesh_identity.node_count,
        plan.mesh.nodes.len()
    );
    assert_eq!(context.object_marker_membership.len(), 1);
    assert_eq!(context.object_marker_membership[0].object_id, "body");
    assert_eq!(context.object_marker_membership[0].markers, vec![1, 2]);
}

fn add_x_floquet_pair_to_plan(plan: &mut FemEigenPlanIR) {
    plan.mesh.periodic_boundary_pairs = vec![fullmag_ir::MeshPeriodicBoundaryPairIR {
        pair_id: "x_faces".to_string(),
        source_marker: None,
        destination_marker: None,
        marker_a: 10,
        marker_b: 11,
        translation: Some([1.0, 0.0, 0.0]),
        tolerance: Some(1e-12),
        axis_hint: None,
        orientation: None,
        pairing_policy: None,
    }];
    plan.mesh.periodic_node_pairs = vec![fullmag_ir::MeshPeriodicNodePairIR {
        pair_id: "x_faces".to_string(),
        node_a: 0,
        node_b: 1,
    }];
    configure_x_floquet_request(plan);
}

fn add_x_floquet_shared_domain_airbox_to_plan(plan: &mut FemEigenPlanIR) {
    add_minimal_shared_domain_periodic_airbox(plan);
    plan.magnetostatic_bc = fullmag_ir::MagnetostaticBoundaryConditionIR::FloquetAirbox;
    configure_x_floquet_request(plan);
    let SpinWaveBoundaryConditionIR::Config(config) = &mut plan.spin_wave_bc else {
        unreachable!("the x-Floquet fixture installs an explicit boundary configuration");
    };
    config.boundary_pair_id = None;
    config.pair_ids = vec!["x_faces".to_string(), "y_faces".to_string()];
}

fn configure_x_floquet_request(plan: &mut FemEigenPlanIR) {
    plan.spin_wave_bc = SpinWaveBoundaryConditionIR::Config(fullmag_ir::SpinWaveBoundaryConfigIR {
        kind: SpinWaveBoundaryKindIR::Floquet,
        boundary_pair_id: Some("x_faces".to_string()),
        pair_ids: Vec::new(),
        phase_convention: fullmag_ir::PhaseConventionIR::default(),
        surface_anisotropy_ks: None,
        surface_anisotropy_axis: None,
    });
    plan.k_sampling = Some(KSamplingIR::Single {
        k_vector: [1.0e6, 0.0, 0.0],
    });
}

#[test]
fn native_eigen_v2_mode_metadata_preserves_operator_provenance() {
    let plan = minimal_native_modal_plan();
    let provenance = serde_json::json!({
        "external_field_a_per_m": [3978.8735772973837, 0.0, 0.0],
        "assembly_kind": "mfem_weak_form_shared_domain",
        "operator_input_signature_sha256": "sha256:eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee",
        "phase_constraint_sha256": "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        "equilibrium_artifact_sha256": "sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
        "linearization_state_sha256": "sha256:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc",
        "relax_to_eigen_handoff_sha256": "sha256:ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff",
        "source_mesh_topology_sha256": plan.mesh.mixed_topology_fingerprint_v3().unwrap(),
        "periodic_mesh_certificate_sha256": "sha256:dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd",
    });
    let mut legacy_mode = serde_json::json!({
        "index": 0,
        "frequency_hz": 1.0e9,
        "frequency_real_hz": 1.0e9,
        "frequency_imag_hz": 0.0,
        "angular_frequency_rad_per_s": std::f64::consts::TAU * 1.0e9,
        "omega_rad_s": std::f64::consts::TAU * 1.0e9,
        "eigenvalue_real": 0.0,
        "eigenvalue_imag": std::f64::consts::TAU * 1.0e9,
        "normalization": "unit_l2",
        "damping_policy": "ignore",
        "residual_norm": 1.0e-10,
        "residual_absolute_l2": 1.0e-10,
        "residual_relative_l2": 1.0e-10,
        "residual_linf": 1.0e-10,
        "mass_norm": 1.0,
        "tangent_leakage_mean_abs": 0.0,
        "tangent_leakage_max_abs": 0.0,
        "tangent_leakage_weighted_relative_l2": 0.0,
        "phasor_convention": "exp_plus_i_omega_t",
        "eigenvalue_mapping": "lambda_imag_positive_frequency",
        "gamma_rad_s_T": 1.0,
        "gamma0_rad_s_per_A_m": 2.211e5,
        "mu0_T_m_per_A": MU0,
        "dominant_polarization": "uniform",
        "k_vector": [0.0, 0.0, 0.0],
        "real": [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [1.0, 1.0, 0.0]],
        "imag": [[0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.0, 1.0, 1.0]],
        "amplitude": [1.0, 1.0, 1.0, 1.0],
    });
    for (key, value) in provenance.as_object().expect("provenance object") {
        legacy_mode[key] = value.clone();
    }
    let summary = serde_json::json!({
        "solver_kind": "k0_poisson_airbox_gpu_petsc_slepc",
        "solver_diagnostics": {
            "schema_version": "frequency_domain_modal_solver_diagnostics.v1",
            "solver_adapter": "k0_poisson_airbox_gpu_petsc_slepc",
            "engine_id": "native_fem.frequency_domain.k0_poisson_airbox_gpu_petsc_slepc.v1",
            "solve_succeeded": true,
            "fields_available": true,
            "spectrum_completeness": "selected_only",
            "window_complete": false,
            "execution_lane": "production_gpu",
            "resolved_execution": {"device": "gpu"},
            "equilibrium_artifact_sha256": provenance["equilibrium_artifact_sha256"],
            "source_mesh_topology_sha256": provenance["source_mesh_topology_sha256"],
        },
        "modes": [legacy_mode.clone()],
    });
    let mut artifacts = vec![json_artifact("eigen/modes/mode_0000.json", &legacy_mode)
        .expect("legacy mode artifact should serialize")];
    write_eigen_v2_bundle(
        &plan,
        &summary,
        &std::collections::BTreeSet::from([0_u32]),
        &mut artifacts,
        0,
    )
    .expect("native v2 bundle should write");

    let spectrum_v2 = artifacts
        .iter()
        .find(|artifact| artifact.relative_path == "eigen/spectrum.v2.json")
        .and_then(|artifact| serde_json::from_slice::<serde_json::Value>(&artifact.bytes).ok())
        .expect("spectrum.v2 must be emitted");
    assert!(spectrum_v2["samples"][0]["modes"][0]
        .get("component_participation")
        .is_none());
    assert_eq!(spectrum_v2["samples"][0]["sample_id"], "k-sample-0000");
    assert!(spectrum_v2["samples"][0].get("method_evidence").is_none());
    assert_eq!(spectrum_v2["solve_succeeded"], true);
    assert_eq!(spectrum_v2["fields_available"], true);
    assert_eq!(spectrum_v2["spectrum_completeness"], "selected_only");
    assert_eq!(spectrum_v2["window_complete"], false);
    assert_eq!(
        spectrum_v2["candidate_identity"]["device"],
        serde_json::json!("gpu")
    );
    assert_eq!(
        spectrum_v2["candidate_identity"]["topology_fingerprint"],
        plan.mesh.mixed_topology_fingerprint_v3().unwrap()
    );
    let spectrum_v3 = artifacts
        .iter()
        .find(|artifact| artifact.relative_path == "eigen/spectrum.v3.json")
        .and_then(|artifact| serde_json::from_slice::<serde_json::Value>(&artifact.bytes).ok())
        .expect("spectrum.v3 must be emitted");
    assert_eq!(spectrum_v3["schema_version"], "eigen_spectrum.v3");
    assert_eq!(
        spectrum_v3["samples"][0]["modes"][0]["component_participation"]["status"],
        "unavailable"
    );
    assert_eq!(spectrum_v3["samples"][0]["sample_id"], "k-sample-0000");
    let manifest = artifacts
        .iter()
        .find(|artifact| artifact.relative_path == "frequency_domain/manifest.v1.json")
        .and_then(|artifact| serde_json::from_slice::<serde_json::Value>(&artifact.bytes).ok())
        .expect("frequency-domain manifest must be emitted");
    assert_eq!(manifest["spectrum_output_scopes"], serde_json::json!([]));
    assert!(artifacts
        .iter()
        .any(|artifact| artifact.relative_path == "eigen/spectrum.v2.json"));
    assert_eq!(
        manifest["equilibrium_identity"],
        provenance["equilibrium_artifact_sha256"]
    );
    assert_eq!(
        manifest["mesh_identity"],
        crate::artifacts::solver_mesh_signature(&plan.mesh)
    );
    assert_eq!(manifest["boundary_context"], "finite_open");
    assert_eq!(
        manifest["k_sampling"],
        serde_json::json!({
            "kind": "single",
            "vector_rad_per_m": [0.0, 0.0, 0.0],
        })
    );

    let nested = artifacts
        .iter()
        .find(|artifact| artifact.relative_path == "eigen/modes/sample_0000/mode_0000.json")
        .and_then(|artifact| serde_json::from_slice::<serde_json::Value>(&artifact.bytes).ok())
        .expect("nested mode metadata should be emitted");
    for key in provenance.as_object().expect("provenance object").keys() {
        assert_eq!(nested[key], provenance[key], "nested mode lost {key}");
    }
    assert_eq!(
        nested["candidate_identity"],
        spectrum_v2["candidate_identity"]
    );
    assert_eq!(
        nested["source_spectrum_revision"],
        serde_json::json!(format!(
            "sha256:{:x}",
            Sha256::digest(
                &artifacts
                    .iter()
                    .find(|artifact| artifact.relative_path == "eigen/spectrum.v2.json")
                    .expect("spectrum artifact")
                    .bytes
            )
        ))
    );
    assert_eq!(
        nested["source_mesh_identity"],
        serde_json::json!({
            "mesh_id": plan.mesh_name,
            "topology_fingerprint": plan.mesh.mixed_topology_fingerprint_v3().unwrap(),
            "indexing": "full_domain_node_order",
            "node_count": plan.mesh.nodes.len(),
        })
    );
    let chunk = artifacts
        .iter()
        .find(|artifact| {
            artifact.relative_path
                == "eigen/mode_fields.zarr/sample_0000/mode_0000/vector_xyz_complex/0.0.0"
        })
        .expect("canonical Zarr v2 mode chunk should be emitted");
    assert_eq!(
        nested["payload_sha256"],
        format!("sha256:{:x}", Sha256::digest(&chunk.bytes))
    );
    assert_eq!(nested["requested_fields"], serde_json::json!(["mode"]));
    assert_eq!(
        manifest["artifacts"]["mode_output_selection_path"],
        "eigen/mode_output_selection.v1.json"
    );
    let default_selection = artifacts
        .iter()
        .find(|artifact| artifact.relative_path == "eigen/mode_output_selection.v1.json")
        .and_then(|artifact| serde_json::from_slice::<serde_json::Value>(&artifact.bytes).ok())
        .expect("default mode request should publish its field selection");
    assert_eq!(
        default_selection["field_selections"],
        serde_json::json!([{
            "field": "mode",
            "sample_index": 0,
            "raw_mode_indices": [0],
        }])
    );

    let mode_for_sample_zero = OutputIR::EigenMode {
        field: "mode".to_string(),
        all_modes: false,
        indices: vec![0],
        branches: vec![],
        sample_selector: Some(SampleSelectorIR {
            sample_indices: vec![0],
            sample_labels: vec![],
        }),
        profile: fullmag_ir::ModalStorageProfileIR::Scientific,
        legacy_export: false,
    };
    let mode_for_sample_one = OutputIR::EigenMode {
        field: "mode_complex".to_string(),
        all_modes: false,
        indices: vec![1],
        branches: vec![],
        sample_selector: Some(SampleSelectorIR {
            sample_indices: vec![1],
            sample_labels: vec![],
        }),
        profile: fullmag_ir::ModalStorageProfileIR::Scientific,
        legacy_export: false,
    };
    let global_mode_outputs = [mode_for_sample_zero, mode_for_sample_one];
    let mut mode_one = legacy_mode.clone();
    mode_one["index"] = serde_json::json!(1);
    let mut shared_summary = summary.clone();
    shared_summary["modes"] = serde_json::json!([legacy_mode.clone(), mode_one.clone()]);
    let shared_requested_modes = BTreeSet::from([0_u32, 1_u32]);

    let mut sample_zero_artifacts = vec![
        json_artifact("eigen/modes/mode_0000.json", &legacy_mode)
            .expect("sample zero legacy mode should serialize"),
        json_artifact("eigen/modes/mode_0001.json", &mode_one)
            .expect("second legacy candidate should serialize"),
    ];
    write_eigen_v2_bundle_with_outputs(
        &plan,
        &shared_summary,
        &shared_requested_modes,
        &mut sample_zero_artifacts,
        0,
        &global_mode_outputs,
        false,
    )
    .expect("sample zero mode request should write from the shared candidate pool");
    let sample_zero_selection = sample_zero_artifacts
        .iter()
        .find(|artifact| artifact.relative_path == "eigen/mode_output_selection.v1.json")
        .and_then(|artifact| serde_json::from_slice::<serde_json::Value>(&artifact.bytes).ok())
        .expect("sample zero field selection should be published");
    assert_eq!(
        sample_zero_selection["field_selections"],
        serde_json::json!([{
            "field": "mode",
            "sample_index": 0,
            "raw_mode_indices": [0],
        }])
    );
    assert_eq!(sample_zero_selection["payloads"].as_array().unwrap().len(), 1);
    assert_eq!(sample_zero_selection["payloads"][0]["field"], "mode");
    assert_eq!(sample_zero_selection["payloads"][0]["sample_index"], 0);
    assert_eq!(sample_zero_selection["payloads"][0]["raw_mode_index"], 0);
    let sample_zero_metadata = sample_zero_artifacts
        .iter()
        .find(|artifact| {
            artifact.relative_path == "eigen/modes/sample_0000/mode_0000.json"
        })
        .and_then(|artifact| serde_json::from_slice::<serde_json::Value>(&artifact.bytes).ok())
        .expect("sample zero selected metadata should be backed");
    assert_eq!(
        sample_zero_metadata["requested_fields"],
        serde_json::json!(["mode"])
    );
    assert!(
        sample_zero_artifacts.iter().all(|artifact| {
            artifact.relative_path != "eigen/modes/sample_0000/mode_0001.json"
                && artifact.relative_path
                    != "eigen/mode_fields/sample_0000/mode_0001/vector.bin"
        }),
        "sample zero must not publish its mode_complex/raw-mode-1 candidate"
    );
    assert!(
        sample_zero_artifacts.iter().all(|artifact| {
            artifact.relative_path != "eigen/mode_fields/sample_0000/mode_0000/vector.bin"
        }),
        "Scientific profile without legacy_export must omit compatibility vector.bin"
    );
    let sample_zero_payload = sample_zero_artifacts
        .iter()
        .find(|artifact| {
            artifact.relative_path
                == "eigen/mode_fields.zarr/sample_0000/mode_0000/vector_xyz_complex/0.0.0"
        })
        .expect("sample zero selection should link a canonical Zarr vector payload");
    assert_eq!(
        sample_zero_selection["payloads"][0]["payload_sha256"],
        format!("sha256:{:x}", Sha256::digest(&sample_zero_payload.bytes))
    );

    let mut sample_one_artifacts = vec![
        json_artifact("eigen/modes/mode_0000.json", &legacy_mode)
            .expect("first legacy candidate should serialize"),
        json_artifact("eigen/modes/mode_0001.json", &mode_one)
            .expect("sample one legacy mode should serialize"),
    ];
    write_eigen_v2_bundle_with_outputs(
        &plan,
        &shared_summary,
        &shared_requested_modes,
        &mut sample_one_artifacts,
        1,
        &global_mode_outputs,
        false,
    )
    .expect("sample one complex mode request should write from the shared candidate pool");
    let sample_one_selection = sample_one_artifacts
        .iter()
        .find(|artifact| artifact.relative_path == "eigen/mode_output_selection.v1.json")
        .and_then(|artifact| serde_json::from_slice::<serde_json::Value>(&artifact.bytes).ok())
        .expect("sample one field selection should be published");
    assert_eq!(
        sample_one_selection["field_selections"],
        serde_json::json!([{
            "field": "mode_complex",
            "sample_index": 1,
            "raw_mode_indices": [1],
        }])
    );
    assert_eq!(sample_one_selection["payloads"].as_array().unwrap().len(), 1);
    assert_eq!(sample_one_selection["payloads"][0]["field"], "mode_complex");
    assert_eq!(sample_one_selection["payloads"][0]["sample_index"], 1);
    assert_eq!(sample_one_selection["payloads"][0]["raw_mode_index"], 1);
    let sample_one_metadata = sample_one_artifacts
        .iter()
        .find(|artifact| {
            artifact.relative_path == "eigen/modes/sample_0001/mode_0001.json"
        })
        .and_then(|artifact| serde_json::from_slice::<serde_json::Value>(&artifact.bytes).ok())
        .expect("sample one selected metadata should be backed");
    assert_eq!(
        sample_one_metadata["requested_fields"],
        serde_json::json!(["mode_complex"])
    );
    assert_eq!(
        sample_one_metadata["field_output_selection_path"],
        "eigen/mode_output_selection.v1.json"
    );
    assert!(
        sample_one_artifacts.iter().all(|artifact| {
            artifact.relative_path != "eigen/modes/sample_0001/mode_0000.json"
                && artifact.relative_path
                    != "eigen/mode_fields/sample_0001/mode_0000/vector.bin"
        }),
        "sample one must not publish its mode/raw-mode-0 candidate"
    );
    let unsupported_output = OutputIR::EigenMode {
        field: "mode_real".to_string(),
        all_modes: false,
        indices: vec![0],
        branches: vec![],
        sample_selector: None,
        profile: fullmag_ir::ModalStorageProfileIR::Scientific,
        legacy_export: false,
    };
    let mut unsupported_artifacts = vec![
        json_artifact("eigen/modes/mode_0000.json", &legacy_mode)
            .expect("sentinel legacy mode should serialize"),
    ];
    let unsupported_before = unsupported_artifacts[0].bytes.clone();
    let unsupported_error = write_eigen_v2_bundle_with_outputs(
        &plan,
        &summary,
        &BTreeSet::from([0_u32]),
        &mut unsupported_artifacts,
        0,
        &[unsupported_output],
        false,
    )
    .expect_err("unsupported field must be rejected before artifacts are written");
    assert!(unsupported_error.message.contains("unsupported"));
    assert_eq!(unsupported_artifacts.len(), 1);
    assert_eq!(unsupported_artifacts[0].relative_path, "eigen/modes/mode_0000.json");
    assert_eq!(unsupported_artifacts[0].bytes, unsupported_before);

    let unresolved_branch_output = OutputIR::EigenMode {
        field: "mode".to_string(),
        all_modes: false,
        indices: vec![],
        branches: vec![17],
        sample_selector: None,
        profile: fullmag_ir::ModalStorageProfileIR::Scientific,
        legacy_export: false,
    };
    let mut unresolved_branch_artifacts = vec![
        json_artifact("eigen/modes/mode_0000.json", &legacy_mode)
            .expect("sentinel legacy mode should serialize"),
    ];
    let unresolved_branch_before = unresolved_branch_artifacts[0].bytes.clone();
    let unresolved_branch_error = write_eigen_v2_bundle_with_outputs(
        &plan,
        &summary,
        &BTreeSet::from([0_u32]),
        &mut unresolved_branch_artifacts,
        0,
        &[unresolved_branch_output],
        false,
    )
    .expect_err("direct writer must not alias branch IDs to raw mode IDs");
    assert!(unresolved_branch_error.message.contains("branch selectors"));
    assert_eq!(unresolved_branch_artifacts.len(), 1);
    assert_eq!(
        unresolved_branch_artifacts[0].bytes,
        unresolved_branch_before
    );

    let scoped_outputs = [
        OutputIR::EigenSpectrum {
            quantity: "eigenfrequency".to_string(),
            scope: Some(fullmag_ir::EigenSpectrumScopeIR::PerSample),
            fourier_projection: None,
        },
        OutputIR::EigenSpectrum {
            quantity: "eigenfrequency".to_string(),
            scope: Some(fullmag_ir::EigenSpectrumScopeIR::Global),
            fourier_projection: None,
        },
        OutputIR::EigenMode {
            field: "mode".to_string(),
            all_modes: false,
            indices: vec![0],
            branches: Vec::new(),
            sample_selector: None,
            profile: fullmag_ir::ModalStorageProfileIR::Scientific,
            legacy_export: false,
        },
    ];
    let mut scoped_artifacts = vec![
        json_artifact("eigen/modes/mode_0000.json", &legacy_mode)
            .expect("legacy mode artifact should serialize for scoped output"),
    ];
    write_eigen_v2_bundle_with_outputs(
        &plan,
        &summary,
        &BTreeSet::from([0_u32]),
        &mut scoped_artifacts,
        0,
        &scoped_outputs,
        false,
    )
    .expect("native single-k writer should preserve both spectrum output scopes");
    let scoped_manifest = scoped_artifacts
        .iter()
        .find(|artifact| artifact.relative_path == "frequency_domain/manifest.v1.json")
        .and_then(|artifact| serde_json::from_slice::<serde_json::Value>(&artifact.bytes).ok())
        .expect("scoped native manifest should be valid JSON");
    assert_eq!(
        scoped_manifest["spectrum_output_scopes"],
        serde_json::json!(["per_sample", "global"])
    );
    for path in [
        "eigen/spectrum.v2.json",
        "eigen/spectrum.v3.json",
        "eigen/branches.v2.json",
        "eigen/mode_output_selection.v1.json",
    ] {
        let baseline_bytes = artifacts
            .iter()
            .find(|artifact| artifact.relative_path == path)
            .unwrap_or_else(|| panic!("baseline writer should emit {path}"))
            .bytes
            .clone();
        let scoped_bytes = scoped_artifacts
            .iter()
            .find(|artifact| artifact.relative_path == path)
            .unwrap_or_else(|| panic!("scoped writer should emit {path}"))
            .bytes
            .clone();
        assert_eq!(
            scoped_bytes, baseline_bytes,
            "adding spectrum scopes must not change artifact bytes at {path}"
        );
    }
}

#[test]
fn native_eigen_v2_persists_certified_floquet_potential_binary_reference() {
    let plan = minimal_native_modal_plan();
    let values = [
        Complex64::new(1.0, -2.0),
        Complex64::new(3.0, -4.0),
        Complex64::new(5.0, -6.0),
        Complex64::new(7.0, -8.0),
    ];
    let potential_bytes = floquet_potential_payload_bytes(&values)
        .expect("finite even Floquet coefficients should serialize");
    let mode = serde_json::json!({
        "index": 0,
        "frequency_hz": 1.0e9,
        "frequency_real_hz": 1.0e9,
        "frequency_imag_hz": 0.0,
        "angular_frequency_rad_per_s": std::f64::consts::TAU * 1.0e9,
        "omega_rad_s": std::f64::consts::TAU * 1.0e9,
        "eigenvalue_real": 0.0,
        "eigenvalue_imag": std::f64::consts::TAU * 1.0e9,
        "normalization": "unit_l2",
        "damping_policy": "ignore",
        "residual_norm": 1.0e-10,
        "residual_absolute_l2": 1.0e-10,
        "residual_relative_l2": 1.0e-10,
        "residual_linf": 1.0e-10,
        "mass_norm": 1.0,
        "tangent_leakage_mean_abs": 0.0,
        "tangent_leakage_max_abs": 0.0,
        "tangent_leakage_weighted_relative_l2": 0.0,
        "phasor_convention": "exp_plus_i_omega_t",
        "eigenvalue_mapping": "lambda_imag_positive_frequency",
        "gamma_rad_s_T": 1.0,
        "gamma0_rad_s_per_A_m": 2.211e5,
        "mu0_T_m_per_A": MU0,
        "dominant_polarization": "uniform",
        "k_vector": [0.0, 0.0, 0.0],
        "real": [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [1.0, 1.0, 0.0]],
        "imag": [[0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.0, 1.0, 1.0]],
        "amplitude": [1.0, 1.0, 1.0, 1.0],
        "floquet_descriptor_certified": true,
        "floquet_geometric_bc_certified": false,
        "potential_representation": "doubled_real_split_complex_coefficients",
        "magnetic_relative_residual": 1.0e-10,
        "potential_relative_residual": 2.0e-10,
        "potential_dof_count": values.len(),
    });
    let summary = serde_json::json!({
        "solver_kind": "reference_modal_fixture",
        "modes": [mode.clone()],
    });
    let potential_path = floquet_potential_payload_path(0, 0);
    let mut artifacts = vec![
        json_artifact("eigen/modes/mode_0000.json", &mode)
            .expect("legacy mode artifact should serialize"),
        AuxiliaryArtifact {
            relative_path: potential_path.clone(),
            bytes: potential_bytes.clone(),
        },
    ];

    write_eigen_v2_bundle(&plan, &summary, &BTreeSet::from([0_u32]), &mut artifacts, 0)
        .expect("certified Floquet potential should be published");

    let spectrum = artifacts
        .iter()
        .find(|artifact| artifact.relative_path == "eigen/spectrum.v2.json")
        .and_then(|artifact| serde_json::from_slice::<serde_json::Value>(&artifact.bytes).ok())
        .expect("spectrum.v2 should be emitted");
    let spectrum_mode = &spectrum["samples"][0]["modes"][0];
    assert_eq!(spectrum_mode["floquet_descriptor_certified"], true);
    assert_eq!(spectrum_mode["potential_dof_count"], values.len());
    assert_eq!(spectrum_mode["potential_payload_path"], potential_path);
    assert_eq!(
        spectrum_mode["potential_payload_sha256"],
        format!("sha256:{:x}", Sha256::digest(&potential_bytes))
    );
    let nested = artifacts
        .iter()
        .find(|artifact| artifact.relative_path == "eigen/modes/sample_0000/mode_0000.json")
        .and_then(|artifact| serde_json::from_slice::<serde_json::Value>(&artifact.bytes).ok())
        .expect("nested mode metadata should be emitted");
    assert_eq!(nested["potential_payload_path"], potential_path);
    assert_eq!(nested["potential_value_count"], values.len() * 2);
    assert!(nested.get("potential_vector_real").is_none());
    assert!(nested.get("potential_vector_imag").is_none());
    assert_eq!(
        artifacts
            .iter()
            .find(|artifact| artifact.relative_path == potential_path)
            .expect("potential binary artifact should remain persisted")
            .bytes,
        potential_bytes
    );
}

#[test]
fn native_eigen_v2_bundle_preserves_nonzero_sample_index() {
    let plan = minimal_native_modal_plan();
    let summary = serde_json::json!({
        "solver_kind": "prepared-sample-index-regression",
        "modes": [],
    });
    let mut artifacts = Vec::new();

    write_eigen_v2_bundle(
        &plan,
        &summary,
        &std::collections::BTreeSet::new(),
        &mut artifacts,
        7,
    )
    .expect("prepared nonzero sample bundle should write");

    for relative_path in ["eigen/spectrum.v2.json", "eigen/spectrum.v3.json"] {
        let payload = artifacts
            .iter()
            .find(|artifact| artifact.relative_path == relative_path)
            .and_then(|artifact| serde_json::from_slice::<serde_json::Value>(&artifact.bytes).ok())
            .expect("prepared spectrum artifact should be emitted");
        assert_eq!(payload["samples"][0]["sample_index"], 7);
        assert_eq!(payload["samples"][0]["sample_id"], "k-sample-0007");
    }
}

#[test]
fn native_eigen_v2_rejects_requested_mode_without_cartesian_complex_payload() {
    let plan = minimal_native_modal_plan();
    let summary = serde_json::json!({
        "solver_kind": "k0_poisson_airbox_cpu_petsc_slepc",
        "modes": [{"index": 0}],
    });
    let mut artifacts = Vec::new();

    let error = write_eigen_v2_bundle(
        &plan,
        &summary,
        &std::collections::BTreeSet::from([0_u32]),
        &mut artifacts,
        0,
    )
    .expect_err("a requested field export without payload must fail closed");

    assert!(error.message.contains("requested mode 0"));
}

#[test]
fn native_eigen_v2_rejects_production_k0_without_split_publication_statuses() {
    let plan = minimal_native_modal_plan();
    let summary = serde_json::json!({
        "solver_kind": "k0_poisson_airbox_cpu_schur_slepc",
        "solver_diagnostics": {
            "solver_adapter": "k0_poisson_airbox_cpu_schur_slepc",
            "engine_id": "native_fem.frequency_domain.k0_poisson_airbox_cpu_schur_slepc.v1",
        },
        "modes": [],
    });

    let error = write_eigen_v2_bundle(
        &plan,
        &summary,
        &std::collections::BTreeSet::new(),
        &mut Vec::new(),
        0,
    )
    .expect_err("production K0 publication must fail closed without split statuses");

    assert!(error.message.contains("solve_succeeded"));
}

#[test]
fn native_eigen_v2_rejects_malformed_or_asymmetric_complex_xyz_payload() {
    let plan = minimal_native_modal_plan();
    let summary = serde_json::json!({
        "solver_kind": "k0_poisson_airbox_cpu_petsc_slepc",
        "modes": [{"index": 0}],
    });
    let malformed = serde_json::json!({
        "real": [[1.0, 0.0]],
        "imag": [[0.0, 1.0, 0.0]],
    });
    let mut artifacts =
        vec![json_artifact("eigen/modes/mode_0000.json", &malformed)
            .expect("fixture should serialize")];

    let error = write_eigen_v2_bundle(
        &plan,
        &summary,
        &std::collections::BTreeSet::from([0_u32]),
        &mut artifacts,
        0,
    )
    .expect_err("a malformed Cartesian component must fail closed");

    assert!(error.message.contains("real[0]"));
}

#[test]
fn native_field_sweep_binds_published_sources_and_has_own_content_digest() {
    let spectrum = serde_json::json!({
        "samples": [{
            "sample_index": 7,
            "external_field_a_per_m": [40_000.0, 0.0, 0.0],
            "mesh_id": "mesh:periodic-airbox",
            "topology_revision": "sha256:mesh-revision",
            "modes": [{
                "raw_mode_index": 2,
                "frequency_hz": 6.1e9,
                "angular_frequency_rad_per_s": std::f64::consts::TAU * 6.1e9,
                "mode_field_id": "analysis:eigen:sample-0007:mode-0002",
                "mode_field_resource_key": "/v2/sessions/current/data/fields/analysis:eigen:sample-0007:mode-0002/samples/vector",
                "residual_relative_l2": 1.0e-10,
                "equilibrium_artifact_sha256": "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                "linearization_state_sha256": "sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
                "operator_input_signature_sha256": "sha256:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc"
            }]
        }]
    });
    let branches = serde_json::json!({
        "branches": [{
            "branch_id": 3,
            "points": [{"sample_index": 7, "raw_mode_index": 2}]
        }]
    });
    let diagnostics = serde_json::json!({
        "requested_execution": {"backend": "fem", "device": "cpu"},
        "resolved_execution": {"backend": "fem", "device": "cpu"}
    });
    let artifacts = vec![
        json_artifact("eigen/spectrum.v2.json", &spectrum)
            .expect("spectrum fixture should serialize"),
        json_artifact("eigen/branches.v2.json", &branches)
            .expect("branches fixture should serialize"),
    ];

    let artifact = build_native_field_sweep_artifact(
        &spectrum,
        &branches,
        &diagnostics,
        &artifacts,
        1,
        RunStatus::Completed,
        None,
    )
    .expect("complete native field sweep should be serializable");
    let spectrum_revision = published_artifact_sha256(&artifacts, "eigen/spectrum.v2.json")
        .expect("published spectrum digest should resolve");
    let branches_revision = published_artifact_sha256(&artifacts, "eigen/branches.v2.json")
        .expect("published branches digest should resolve");

    assert_eq!(artifact["source"]["revision"], spectrum_revision);
    assert_eq!(artifact["source_revision"], spectrum_revision);
    assert_eq!(artifact["revision"], artifact["content_sha256"]);
    let mut normalized_envelope = artifact.clone();
    normalized_envelope["revision"] = serde_json::Value::String(String::new());
    normalized_envelope["content_sha256"] = serde_json::Value::String(String::new());
    let expected_content_digest = format!(
        "sha256:{:x}",
        Sha256::digest(
            serde_json::to_vec(&normalized_envelope)
                .expect("normalized field-sweep envelope should serialize")
        )
    );
    assert_eq!(artifact["revision"], expected_content_digest);
    assert_ne!(
        artifact["revision"], artifact["source_revision"],
        "the field-sweep envelope must not reuse the spectrum source digest"
    );
    assert_eq!(
        artifact["cross_artifact_refs"],
        serde_json::json!([
            {"relation": "source_spectrum", "artifact": "eigen/spectrum.v2.json", "revision": spectrum_revision},
            {"relation": "source_branches", "artifact": "eigen/branches.v2.json", "revision": branches_revision},
        ])
    );
}

#[test]
fn native_field_sweep_preserves_spectrum_only_modes_without_field_refs() {
    let spectrum = serde_json::json!({
        "samples": [{
            "sample_index": 7,
            "external_field_a_per_m": [40_000.0, 0.0, 0.0],
            "mesh_id": "mesh:periodic-airbox",
            "topology_revision": "sha256:mesh-revision",
            "modes": [{
                "raw_mode_index": 2,
                "frequency_hz": 6.1e9,
                "angular_frequency_rad_per_s": std::f64::consts::TAU * 6.1e9,
                "residual_relative_l2": 1.0e-10,
                "equilibrium_artifact_sha256": "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                "linearization_state_sha256": "sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
                "operator_input_signature_sha256": "sha256:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc"
            }]
        }]
    });
    let branches = serde_json::json!({"branches": []});
    let diagnostics = serde_json::json!({
        "requested_execution": {"backend": "fem", "device": "cpu"},
        "resolved_execution": {"backend": "fem", "device": "cpu"}
    });
    let artifacts = vec![
        json_artifact("eigen/spectrum.v2.json", &spectrum)
            .expect("spectrum fixture should serialize"),
        json_artifact("eigen/branches.v2.json", &branches)
            .expect("branches fixture should serialize"),
    ];

    let artifact = build_native_field_sweep_artifact(
        &spectrum,
        &branches,
        &diagnostics,
        &artifacts,
        1,
        RunStatus::Completed,
        None,
    )
    .expect("spectrum-only native field sweep should be serializable");
    let mode = &artifact["samples"][0]["modes"][0];

    assert_eq!(mode["mode_id"], "sample-0007/mode-0002");
    assert_eq!(mode["field_status"], "spectrum-only");
    assert!(mode.get("mode_artifact_path").is_none());
    assert!(mode.get("mode_field_id").is_none());
    assert!(mode.get("mode_field_resource_key").is_none());
    assert!(mode["branch_id"].is_null());
}

fn scope_observables(node_count: usize, max_torque_apm: f64) -> EffectiveFieldObservables {
    let zeros = vec![[0.0, 0.0, 0.0]; node_count];
    let x_field = vec![[1.0, 0.0, 0.0]; node_count];
    EffectiveFieldObservables {
        magnetization: x_field.clone(),
        exchange_field: zeros.clone(),
        demag_field: zeros.clone(),
        external_field: x_field.clone(),
        effective_field: x_field,
        dmi_field: zeros,
        exchange_energy_joules: 0.0,
        demag_energy_joules: 0.0,
        external_energy_joules: 0.0,
        anisotropy_energy_joules: 0.0,
        dmi_energy_joules: 0.0,
        total_energy_joules: 0.0,
        max_effective_field_amplitude: 1.0,
        max_demag_field_amplitude: 0.0,
        max_rhs_amplitude: 0.0,
        max_rhs_all_amplitude: 0.0,
        max_torque_Apm: max_torque_apm,
        max_torque_all_Apm: max_torque_apm,
    }
}

#[test]
fn native_modal_target_frequency_uses_the_authored_request() {
    assert_eq!(
        native_modal_target_frequency_hz(&fullmag_ir::EigenTargetIR::Lowest),
        0.0
    );
    assert_eq!(
        native_modal_target_frequency_hz(&fullmag_ir::EigenTargetIR::Nearest {
            frequency_hz: 1.25e9,
        }),
        1.25e9
    );
    assert_eq!(
        native_modal_target_frequency_hz(&fullmag_ir::EigenTargetIR::FrequencyWindow {
            frequency_min_hz: 2.0e9,
            frequency_max_hz: 4.0e9,
        }),
        3.0e9
    );
}

#[test]
fn sparse_eigen_threshold_covers_mid_sized_full_2x2_smoke_meshes() {
    assert!(
            SPARSE_EIGEN_THRESHOLD <= 3_000,
            "mid-sized full 2x2 FEM eigensolve smoke meshes must use sparse LOBPCG instead of dense O(n^3) diagonalization"
        );
}

#[test]
fn frequency_window_sparse_lobpcg_oversamples_candidates() {
    let target = fullmag_ir::EigenTargetIR::FrequencyWindow {
        frequency_min_hz: 1.0,
        frequency_max_hz: 2.0,
    };

    assert_eq!(sparse_lobpcg_candidate_count(&target, 20, 10), 10);
    assert_eq!(sparse_lobpcg_candidate_count(&target, 20, 50), 50);
    assert!(sparse_lobpcg_candidate_count(&target, 20, 200) > 20);
    assert!(sparse_lobpcg_candidate_count(&target, 40, 10_000) > 40);
}

#[test]
fn native_modal_gyrotropic_pencil_uses_exp_i_omega_t_sign() {
    let mass = DMatrix::identity(2, 2);

    let gyrotropic = gyrotropic_matrix_row_major_from_tangent_mass(&mass, 1)
        .expect("single macrospin tangent mass should build a pencil matrix");

    assert_eq!(gyrotropic, vec![0.0, 1.0, -1.0, 0.0]);
}

#[test]
fn native_modal_magnetic_pencil_request_carries_payload_digest_and_canonical_gamma0() {
    let mut plan = minimal_native_modal_plan();
    plan.gyromagnetic_ratio = 1.987_654e5;
    let stiffness = vec![2.0, 0.0, 0.0, 3.0];
    let gyrotropic = vec![0.0, 1.0, -1.0, 0.0];
    let mass = vec![1.0, 0.0, 0.0, 1.0];

    let pencil = native_modal_magnetic_pencil_payload(&plan, &stiffness, &gyrotropic, &mass, &[]);
    let request =
        native_modal_mfem_operator_problem(2, &stiffness, &gyrotropic, &mass, None, &pencil, &[]);

    assert!(!pencil.dependency_digest.is_empty());
    assert_eq!(
        request.linearized_pencil_dependency_digest,
        Some(pencil.dependency_digest.as_str())
    );
    assert_eq!(
        request.linearized_pencil_gamma0_m_per_a_s,
        plan.gyromagnetic_ratio
    );

    let changed_stiffness = vec![2.5, 0.0, 0.0, 3.0];
    assert_ne!(
        pencil.dependency_digest,
        native_modal_magnetic_pencil_payload(&plan, &changed_stiffness, &gyrotropic, &mass, &[],)
            .dependency_digest
    );
}

#[test]
fn native_modal_provenance_uses_the_native_canonical_digest_known_vector() {
    let mut digest = CanonicalDigestBuilder::new("mfem_linearized_jvp_dependencies.v2");
    digest.add_string("label", "cross-language");
    digest.add_u64("count", 7);
    digest.add_double("negative_zero", -0.0);
    digest.add_double("nan", f64::NAN);
    digest.add_bytes("bytes", &[0x01, 0x02, 0xfe]);
    assert_eq!(
        digest.sha256_hex(),
        "1167f46ac77502f652f4fc5464070023419244dbd654d907970bd73e504afcbc"
    );
}

#[test]
fn native_modal_node_mass_weights_average_tangent_component_diagonals() {
    let mass = DMatrix::from_diagonal(&DVector::from_vec(vec![2.0, 4.0, 6.0, 10.0]));

    let weights = node_mass_weights_from_tangent_mass(&mass, 2)
        .expect("positive 2N tangent mass diagonal should produce per-node weights");

    assert_eq!(weights, vec![4.0, 7.0]);
}

#[test]
fn native_modal_full_2x2_operator_diagnostics_reports_frequency_range() {
    let mut plan = minimal_native_modal_plan();
    plan.gyromagnetic_ratio = std::f64::consts::TAU;
    let stiffness = DMatrix::identity(2, 2);
    let mass = DMatrix::identity(2, 2);

    let diagnostics = full_2x2_native_operator_diagnostics_json(&plan, &stiffness, &mass, 1);

    assert_eq!(diagnostics["payload_kind"], "rust_full_2x2_dense_operator");
    assert_eq!(
        diagnostics["generalized_field_spectrum_status"],
        "available"
    );
    assert_eq!(
        diagnostics["generalized_field_positive_eigenvalue_count"],
        2
    );
    assert!(
        (diagnostics["generalized_positive_frequency_min_hz"]
            .as_f64()
            .expect("minimum frequency should be numeric")
            - 1.0)
            .abs()
            < 1.0e-12
    );
}

#[test]
fn native_modal_full_2x2_operator_diagnostics_labels_floquet_pair_payload() {
    let mut plan = minimal_native_modal_plan();
    add_x_floquet_pair_to_plan(&mut plan);
    let stiffness = DMatrix::identity(2, 2);
    let mass = DMatrix::identity(2, 2);

    let diagnostics = full_2x2_native_operator_diagnostics_json(&plan, &stiffness, &mass, 1);

    assert_eq!(
        diagnostics["payload_kind"],
        "bloch_floquet_tangent_operator"
    );
}

#[test]
fn native_modal_lambda_i_omega_macrospin_mapping_has_positive_frequency_residual() {
    let stiffness_omega = DMatrix::identity(2, 2);
    let mass = DMatrix::identity(2, 2);
    let gyrotropic = gyrotropic_matrix_row_major_from_tangent_mass(&mass, 1)
        .expect("single macrospin tangent mass should build a pencil matrix");
    let lambda = Complex64::new(0.0, 1.0);
    let mode = vec![Complex64::new(1.0, 0.0), Complex64::new(0.0, -1.0)];

    let (absolute, relative, linf) =
        gyrotropic_pencil_residual_norms(&stiffness_omega, &gyrotropic, lambda, &mode);

    assert!(absolute < 1.0e-14);
    assert!(relative < 1.0e-14);
    assert!(linf < 1.0e-14);
    validate_native_modal_lambda_frequency_mapping(
        lambda.im,
        lambda.im,
        1.0 / std::f64::consts::TAU,
    )
    .expect("lambda=i*omega maps to positive frequency for the accepted branch");
}

#[test]
fn native_modal_lambda_i_omega_mapping_rejects_negative_branch() {
    let error =
        validate_native_modal_lambda_frequency_mapping(-1.0, 1.0, 1.0 / std::f64::consts::TAU)
            .expect_err("negative-frequency conjugate branch must not pass as accepted mode");

    assert!(error.message.contains("positive-frequency branch"));
}

#[test]
fn damping_linewidth_factor_accepts_nonnegative_finite_alpha_and_is_stable() {
    let small_alpha = 0.05;
    let small_factor = damping_imaginary_factor(small_alpha, EigenDampingPolicyIR::Include)
        .expect("small non-negative alpha should be accepted");
    assert!(small_factor > 0.0);
    assert!((small_factor - small_alpha / (1.0 + small_alpha * small_alpha)).abs() < 1.0e-15);
    assert_eq!(
        damping_imaginary_factor(0.0, EigenDampingPolicyIR::Include)
            .expect("zero alpha should be accepted"),
        0.0
    );
    assert_eq!(
        damping_imaginary_factor(1.0, EigenDampingPolicyIR::Include)
            .expect("unit alpha should be accepted"),
        0.5
    );
    let reciprocal = 1.0 / f64::MAX;
    let large_factor = damping_imaginary_factor(f64::MAX, EigenDampingPolicyIR::Include)
        .expect("finite maximum alpha should use the stable reciprocal form");
    assert!(large_factor.is_finite() && large_factor > 0.0);
    assert_eq!(large_factor, reciprocal / (1.0 + reciprocal * reciprocal));

    for alpha in [0.0, small_alpha, 1.0, f64::MAX] {
        assert_eq!(
            damping_imaginary_factor(alpha, EigenDampingPolicyIR::Ignore)
                .expect("ignore still accepts valid alpha"),
            0.0
        );
    }
}

#[test]
fn damping_linewidth_factor_rejects_invalid_alpha_for_both_policies() {
    for policy in [EigenDampingPolicyIR::Ignore, EigenDampingPolicyIR::Include] {
        for alpha in [-0.05, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let error = damping_imaginary_factor(alpha, policy)
                .expect_err("negative and non-finite alpha must fail closed");
            assert!(error.message.contains("finite and non-negative"));
        }
    }
}

#[test]
fn reference_modal_method_evidence_keeps_damping_and_spectrum_claims_separate() {
    let mut plan = minimal_native_modal_plan();
    plan.damping_policy = EigenDampingPolicyIR::Include;
    plan.material.alpha_field = Some(vec![0.05; plan.mesh.nodes.len()]);

    let capped = reference_modal_method_evidence(&plan, plan.count as usize);
    assert_eq!(capped["schema_version"], "modal_method_evidence.v1");
    assert_eq!(capped["damping"]["requested_policy"], "include");
    assert_eq!(
        capped["damping"]["resolved_method"],
        "reference_proportional_linewidth_correction"
    );
    assert_eq!(capped["damping"]["alpha_in_pencil"], false);
    assert_eq!(capped["damping"]["base_alpha"], plan.material.damping);
    assert_eq!(capped["damping"]["alpha_field_present"], true);
    assert_eq!(capped["damping"]["alpha_field_used"], false);
    assert_eq!(capped["damping"]["exact_damped_eigenproblem"], false);
    assert_eq!(capped["spectrum"]["spectrum_completeness"], "count_limited");
    assert_eq!(capped["spectrum"]["independent_count_performed"], false);
    assert_eq!(capped["spectrum"]["returned_mode_count"], plan.count);
    assert_eq!(capped["spectrum"]["requested_mode_cap"], plan.count);
    assert!(capped["spectrum"].get("complete").is_none());
    assert_eq!(
        capped["physical_qualification"],
        "not_established_by_method_evidence"
    );

    let below_cap = reference_modal_method_evidence(&plan, plan.count as usize - 1);
    assert_eq!(below_cap["spectrum"]["spectrum_completeness"], "unknown");
    assert_eq!(
        below_cap["spectrum"]["returned_mode_count"],
        plan.count - 1
    );
    assert_ne!(below_cap["spectrum"]["spectrum_completeness"], "complete");
}

#[test]
fn reference_modal_method_evidence_lists_operator_approximations_without_qualifying_oracle() {
    let mut plan = minimal_native_modal_plan();
    plan.interfacial_dmi = Some(1.0e-3);
    plan.spin_wave_bc = SpinWaveBoundaryConditionIR::Config(
        fullmag_ir::SpinWaveBoundaryConfigIR {
            kind: SpinWaveBoundaryKindIR::SurfaceAnisotropy,
            boundary_pair_id: None,
            pair_ids: Vec::new(),
            phase_convention: Default::default(),
            surface_anisotropy_ks: Some(1.0e-3),
            surface_anisotropy_axis: Some([0.0, 0.0, 1.0]),
        },
    );

    let evidence = reference_modal_method_evidence(&plan, 0);
    assert_eq!(
        evidence["operator_approximations"],
        serde_json::json!([
            "dmi_signed_coefficient_and_k_not_qualified",
            "surface_anisotropy_scalar_curvature"
        ])
    );
    assert_eq!(
        evidence["physical_qualification"],
        "not_established_by_method_evidence"
    );

    let without_approximations =
        reference_modal_method_evidence(&minimal_native_modal_plan(), 0);
    assert_eq!(
        without_approximations["operator_approximations"],
        serde_json::json!([])
    );
    assert_eq!(
        without_approximations["physical_qualification"],
        "not_established_by_method_evidence"
    );
}

#[test]
fn include_solver_notes_precede_full2x2_sparse_and_floquet_descriptions() {
    let mut full_2x2 = minimal_native_modal_plan();
    full_2x2.damping_policy = EigenDampingPolicyIR::Include;
    full_2x2.operator.kind = fullmag_ir::EigenOperatorIR::Full2x2;
    let mut sparse = minimal_native_modal_plan();
    sparse.damping_policy = EigenDampingPolicyIR::Include;
    let mut floquet = minimal_native_modal_plan();
    floquet.damping_policy = EigenDampingPolicyIR::Include;
    configure_x_floquet_request(&mut floquet);

    for (plan, complex_reduction, use_sparse) in [
        (&full_2x2, false, false),
        (&sparse, false, true),
        (&floquet, true, false),
    ] {
        let notes = solver_notes(plan, complex_reduction, use_sparse);
        assert!(notes.contains("approximate"), "missing approximation: {notes}");
        assert!(
            notes.contains("does not solve the exact damped eigenproblem"),
            "missing non-exact damping statement: {notes}"
        );
    }
}

#[test]
fn executor_rejects_invalid_alpha_before_progress_callbacks() {
    for policy in [EigenDampingPolicyIR::Ignore, EigenDampingPolicyIR::Include] {
        for alpha in [-0.05, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let mut plan = minimal_native_modal_plan();
            plan.damping_policy = policy;
            plan.material.damping = alpha;
            let callback_count = std::sync::atomic::AtomicUsize::new(0);
            let mut progress = |_event: FemEigenProgress| {
                callback_count.fetch_add(1, Ordering::Relaxed);
                StepAction::Continue
            };

            let error = execute_fem_eigen_inner(
                &plan,
                &[],
                false,
                false,
                Some(&mut progress),
                0,
                None,
                None,
                None,
                None,
                None,
            )
            .expect_err("invalid alpha must fail before solver callbacks or equilibrium work");
            assert!(error.message.contains("finite and non-negative"));
            assert_eq!(callback_count.load(Ordering::Relaxed), 0);
        }
    }
}

#[test]
fn dispersion_csv_maps_positive_imaginary_frequency_to_fwhm_linewidth() {
    let modes = serde_json::json!([
        {
            "index": 3,
            "frequency_hz": 1.0e9,
            "frequency_imag_hz": 2.5e6,
            "angular_frequency_rad_per_s": 2.0 * std::f64::consts::PI * 1.0e9,
            "residual_norm": 1.0e-9
        }
    ]);

    let csv = dispersion_v2_csv(0, "k-sample-0000", None, &modes, &BTreeSet::from([3_u64]));
    let header = csv
        .lines()
        .next()
        .expect("dispersion CSV should include a header");
    assert!(header.contains("tracking_score_source"));
    assert!(header.contains("mode_field_id"));
    assert!(header.contains("mode_field_resource_key"));
    let row = csv
        .lines()
        .nth(1)
        .expect("dispersion CSV should include one data row");
    let columns: Vec<&str> = row.split(',').collect();

    assert_eq!(columns[1], "k-sample-0000");
    assert_eq!(columns[7], "3");
    assert_eq!(columns[8], "sample-0000/mode-0003");
    assert_eq!(columns[12], "5.0000000000000000e6");
    assert_eq!(columns[15], "seed");
    assert_eq!(columns[16], "true");
    assert_eq!(columns[17], "analysis:eigen:sample-0000:mode-0003");
    assert_eq!(
            columns[18],
            "/v2/sessions/current/data/fields/analysis:eigen:sample-0000:mode-0003/samples/vector?view=phase_rotated_real&phase_rad=0"
        );
}

#[test]
fn non_window_sparse_lobpcg_keeps_requested_count() {
    let target = fullmag_ir::EigenTargetIR::Lowest;

    assert_eq!(sparse_lobpcg_candidate_count(&target, 20, 200), 20);
}

#[test]
fn sparse_frequency_window_without_retained_modes_fails_clearly() {
    let target = fullmag_ir::EigenTargetIR::FrequencyWindow {
        frequency_min_hz: 1.0,
        frequency_max_hz: 2.0,
    };

    let error = reject_empty_frequency_window_result(&target, 60, 60, 0)
        .expect_err("empty sparse frequency-window results must not look successful");
    assert!(error
        .message
        .contains("cannot guarantee interior-window coverage"));
}

#[test]
fn frequency_window_solver_diagnostics_publish_completeness() {
    let plan = minimal_native_modal_plan();

    let diagnostics = modal_solver_diagnostics_json(&plan, "cpu_sparse_lobpcg", 6);

    assert_eq!(
        diagnostics
            .get("resolved_solver_family")
            .and_then(|value| value.as_str()),
        Some("cpu_sparse_lobpcg")
    );
    assert_eq!(
        diagnostics
            .get("spectral_transform")
            .and_then(|value| value.as_str()),
        Some("none")
    );
    assert_eq!(
        diagnostics
            .get("window_completeness")
            .and_then(|value| value.get("policy"))
            .and_then(|value| value.as_str()),
        Some("best_effort")
    );
    assert_eq!(
        diagnostics
            .get("requested_mode_count")
            .and_then(|value| value.as_u64()),
        Some(u64::from(plan.count))
    );
    assert_eq!(diagnostics["complete"], true);
    assert_eq!(diagnostics["method_evidence"]["schema_version"], "modal_method_evidence.v1");
    assert_eq!(diagnostics["method_evidence"]["damping"]["exact_damped_eigenproblem"], false);
    assert_eq!(diagnostics["method_evidence"]["spectrum"]["spectrum_completeness"], "count_limited");
    assert_eq!(
        diagnostics
            .get("window_completeness")
            .and_then(|value| value.get("status"))
            .and_then(|value| value.as_str()),
        Some("not_certified")
    );
    assert!(diagnostics
        .get("subwindows")
        .and_then(|value| value.as_array())
        .is_some_and(|subwindows| !subwindows.is_empty()));
    let first_subwindow = &diagnostics
        .get("subwindows")
        .and_then(|value| value.as_array())
        .expect("subwindows must be present")[0];
    let requested_hz = first_subwindow
        .get("requested_hz")
        .and_then(|value| value.as_array())
        .expect("subwindow requested_hz must be present");
    let expected_shift_frequency_hz = 0.5
        * (requested_hz[0]
            .as_f64()
            .expect("requested lower bound must be numeric")
            + requested_hz[1]
                .as_f64()
                .expect("requested upper bound must be numeric"));
    let shift_frequency_hz = first_subwindow
        .get("shift_frequency_hz")
        .and_then(|value| value.as_f64())
        .expect("subwindow shift_frequency_hz must be present");
    let legacy_shift_hz = first_subwindow
        .get("shift_hz")
        .and_then(|value| value.as_f64())
        .expect("subwindow shift_hz must be present");
    assert_eq!(shift_frequency_hz, legacy_shift_hz);
    assert_eq!(shift_frequency_hz, expected_shift_frequency_hz);
    assert_eq!(
        first_subwindow
            .get("shift_omega_rad_s")
            .and_then(|value| value.as_f64()),
        Some(2.0 * std::f64::consts::PI * shift_frequency_hz)
    );
}

#[test]
fn native_frequency_window_solver_diagnostics_publish_mode_count() {
    let mut plan = minimal_native_modal_plan();
    plan.count = 10;
    plan.target = fullmag_ir::EigenTargetIR::FrequencyWindow {
        frequency_min_hz: 1.0e8,
        frequency_max_hz: 5.0e9,
    };
    let diagnostics_json = serde_json::json!({
        "accepted_mode_count": 1,
        "accepted_mode_count_after_dedup": 1,
        "resolved_solver_family": "shift_invert",
        "solver_model": "slepc_multi_shift_invert_production_cpu_dense",
        "spectral_transform": "shift_invert",
        "requested_window_hz": [1.0e8, 5.0e9],
        "resolved_search_window_hz": [7.5e7, 5.125e9],
        "window_completeness": {
            "policy": "certified_count",
            "status": "not_certified",
            "certification_method": "none",
            "estimated_modes_in_window": 0,
            "certified_modes_in_window": 0,
            "additional_modes_may_exist": true,
        },
        "subwindows": [
            {
                "index": 0,
                "requested_hz": [1.0e8, 5.0e9],
                "search_hz": [7.5e7, 5.125e9],
                "shift_hz": 2.55e9,
                "shift_frequency_hz": 2.55e9,
                "shift_omega_rad_s": std::f64::consts::TAU * 2.55e9,
                "outer_iterations": 1,
                "linear_iterations_total": 1,
                "candidate_modes": 12,
                "accepted_modes": 1,
                "residual_max": 0.0,
                "stop_reason": "converged",
            }
        ],
    });

    let diagnostics_raw =
        serde_json::to_string(&diagnostics_json).expect("diagnostics JSON should serialize");
    let diagnostics = native_solver_diagnostics_json(&plan, &diagnostics_raw, None, None)
        .expect("native diagnostics should be normalized");

    assert_eq!(
        diagnostics
            .get("mode_count")
            .and_then(|value| value.as_u64()),
        Some(1)
    );
    assert_eq!(
        diagnostics
            .get("requested_mode_count")
            .and_then(|value| value.as_u64()),
        Some(10)
    );
}

#[test]
fn native_floquet_window_diagnostics_do_not_invent_missing_block_residuals() {
    let plan = bounded_floquet_dynamic_demag_execution_plan();
    let raw = serde_json::json!({
        "solver_adapter": "floquet_airbox_cpu_schur_slepc",
        "production_implication": false,
        "status": "ok",
        "accepted_mode_count": 1,
        "requested_window_hz": [8.5e9, 12.0e9],
        "resolved_search_window_hz": [8.0625e9, 12.4375e9],
    });

    let missing = native_solver_diagnostics_json(&plan, &raw.to_string(), None, None)
        .expect("missing block residuals must remain representable as unavailable");
    assert_eq!(missing["block_residuals"]["eps_q"], serde_json::Value::Null);
    assert_eq!(
        missing["block_residuals"]["eps_phi"],
        serde_json::Value::Null
    );
    assert_eq!(
        missing["block_residuals"]["eps_gauge"],
        serde_json::Value::Null
    );
    assert_eq!(
        missing["block_residuals"]["eps_full"],
        serde_json::Value::Null
    );
    assert_eq!(
        missing["block_residuals"]["backend_reported_residual"],
        serde_json::Value::Null
    );
    assert_eq!(missing["block_residuals"]["certified"], false);

    let mut partial_raw = raw;
    partial_raw["metrics"] = serde_json::json!({
        "magnetic_block_backward_error": 2.0e-9,
    });
    let partial = native_solver_diagnostics_json(&plan, &partial_raw.to_string(), None, None)
        .expect("partial block residual diagnostics must remain unqualified");
    assert_eq!(partial["block_residuals"]["eps_q"], 2.0e-9);
    assert_eq!(
        partial["block_residuals"]["eps_phi"],
        serde_json::Value::Null
    );
    assert_eq!(
        partial["block_residuals"]["eps_gauge"],
        serde_json::Value::Null
    );
    assert_eq!(
        partial["block_residuals"]["eps_full"],
        serde_json::Value::Null
    );
    assert_eq!(partial["block_residuals"]["certified"], false);
}

#[test]
fn native_nonzero_floquet_diagnostics_bind_floquet_boundary_without_k0_claim() {
    let mut plan = minimal_native_modal_plan();
    plan.operator.kind = fullmag_ir::EigenOperatorIR::Full2x2;
    plan.operator.include_demag = true;
    plan.enable_demag = true;
    plan.demag_realization = Some(fullmag_ir::ResolvedFemDemagIR::PoissonRobin);
    plan.domain_mesh_mode = fullmag_ir::FemDomainMeshModeIR::SharedDomainMeshWithAir;
    plan.damping_policy = EigenDampingPolicyIR::Ignore;
    plan.target = fullmag_ir::EigenTargetIR::FrequencyWindow {
        frequency_min_hz: 8.5e9,
        frequency_max_hz: 12.0e9,
    };
    add_x_floquet_shared_domain_airbox_to_plan(&mut plan);
    assert!(native_cpu_modal_window_has_floquet_dynamic_demag_path(&plan));

    let raw = serde_json::json!({
        "solver_adapter": "floquet_airbox_cpu_schur_slepc",
        "production_implication": false,
        "status": "ok",
        "accepted_mode_count": 1,
    });
    let diagnostics = native_solver_diagnostics_json(&plan, &raw.to_string(), None, None)
        .expect("valid nonzero-k Floquet diagnostics must normalize");

    assert_eq!(
        diagnostics["requested_execution"]["magnetostatic_bc"],
        "floquet_airbox"
    );
    assert_eq!(
        diagnostics["boundary_gauge"]["magnetostatic_bc"],
        "floquet_airbox"
    );
    assert_eq!(diagnostics["production_periodic_airbox_claim"], false);
    assert_eq!(diagnostics["validated_scope"], serde_json::Value::Null);
    assert_eq!(diagnostics["requested_execution"]["include_demag"], true);
}

#[test]
fn floquet_dynamic_demag_provider_requires_exact_requested_pair_set() {
    let base = bounded_floquet_dynamic_demag_execution_plan();
    assert!(native_cpu_modal_window_has_floquet_dynamic_demag_path(&base));
    let gpu_base = bounded_floquet_gpu_execution_plan();
    assert!(native_gpu_modal_window_has_floquet_dynamic_demag_path(&gpu_base));
    for k_vector in [
        [0.0, 0.0, 1.0e7],
        [std::f64::consts::TAU, 0.0, 0.0],
    ] {
        let mut cpu_zero_phase = base.clone();
        cpu_zero_phase.k_sampling = Some(KSamplingIR::Single { k_vector });
        assert!(!native_cpu_modal_window_has_floquet_dynamic_demag_path(
            &cpu_zero_phase
        ));

        let mut gpu_zero_phase = gpu_base.clone();
        gpu_zero_phase.k_sampling = Some(KSamplingIR::Single { k_vector });
        assert!(!native_gpu_modal_window_has_floquet_dynamic_demag_path(
            &gpu_zero_phase
        ));
    }
    // R-10: Empty selector means implicit-all (harmonized with planner & GPU);
    // duplicates, proper subsets, and unknown pair IDs remain rejected.
    let mut implicit_all = base.clone();
    if let SpinWaveBoundaryConditionIR::Config(config) = &mut implicit_all.spin_wave_bc {
        config.boundary_pair_id = None;
        config.pair_ids.clear();
    }
    assert!(native_cpu_modal_window_has_floquet_dynamic_demag_path(&implicit_all));
    for requested in [
        vec!["x_faces"],
        vec!["x_faces", "x_faces"],
        vec!["x_faces", "unknown_faces"],
    ] {
        let mut plan = base.clone();
        let SpinWaveBoundaryConditionIR::Config(config) = &mut plan.spin_wave_bc else {
            panic!("fixture must have explicit Floquet configuration");
        };
        config.boundary_pair_id = None;
        config.pair_ids = requested.into_iter().map(str::to_owned).collect();
        assert!(!native_cpu_modal_window_has_floquet_dynamic_demag_path(&plan));
    }
    let mut two_axes = eight_magnetic_node_periodic_airbox_modal_plan();
    two_axes.magnetostatic_bc = fullmag_ir::MagnetostaticBoundaryConditionIR::FloquetAirbox;
    two_axes.target = base.target.clone();
    two_axes.k_sampling = base.k_sampling.clone();
    let SpinWaveBoundaryConditionIR::Config(config) = &mut two_axes.spin_wave_bc else {
        panic!("two-axis fixture must have explicit configuration");
    };
    config.kind = SpinWaveBoundaryKindIR::Floquet;
    config.boundary_pair_id = None;
    config.pair_ids = vec!["x_faces".to_owned(), "y_faces".to_owned()];
    assert!(native_cpu_modal_window_has_floquet_dynamic_demag_path(&two_axes));
    let SpinWaveBoundaryConditionIR::Config(config) = &mut two_axes.spin_wave_bc else {
        unreachable!();
    };
    config.pair_ids.reverse();
    assert!(native_cpu_modal_window_has_floquet_dynamic_demag_path(&two_axes));
    let SpinWaveBoundaryConditionIR::Config(config) = &mut two_axes.spin_wave_bc else {
        unreachable!();
    };
    config.pair_ids = vec!["x_faces".to_owned()];
    assert!(!native_cpu_modal_window_has_floquet_dynamic_demag_path(&two_axes));
    let mut incomplete_nodes = base.clone();
    incomplete_nodes.mesh.periodic_node_pairs.retain(|pair| pair.pair_id != "x_faces");
    assert!(!native_cpu_modal_window_has_floquet_dynamic_demag_path(&incomplete_nodes));
}

#[test]
fn planned_floquet_boundary_label_survives_invalid_execution_capability() {
    let mut plan = bounded_floquet_dynamic_demag_execution_plan();
    plan.mesh.periodic_boundary_pairs.clear();
    plan.mesh.periodic_node_pairs.clear();
    plan.target = fullmag_ir::EigenTargetIR::Lowest;

    assert!(!native_cpu_modal_window_has_floquet_dynamic_demag_path(&plan));
    assert_eq!(planned_magnetostatic_bc(&plan), "floquet_airbox");
}

#[test]
fn native_floquet_adapter_rejects_incomplete_plan_before_mode_publication() {
    let mut plan = bounded_floquet_dynamic_demag_execution_plan();
    plan.mesh.periodic_boundary_pairs.clear();
    plan.mesh.periodic_node_pairs.clear();
    plan.target = fullmag_ir::EigenTargetIR::Lowest;
    let raw = serde_json::json!({
        "solver_adapter": "floquet_airbox_cpu_schur_slepc",
        "production_implication": false,
        "status": "ok",
        "accepted_mode_count": 1,
    });

    let error = native_solver_diagnostics_json(&plan, &raw.to_string(), None, None)
        .expect_err("incomplete Floquet plan must fail before mode publication");
    assert!(error
        .message
        .contains("native_poisson_airbox_floquet_adapter_plan_mismatch"));
}

#[test]
fn native_nonzero_floquet_plan_rejects_k0_adapter_claim_and_boundary_label() {
    let mut plan = minimal_native_modal_plan();
    plan.operator.kind = fullmag_ir::EigenOperatorIR::Full2x2;
    plan.operator.include_demag = true;
    plan.enable_demag = true;
    plan.demag_realization = Some(fullmag_ir::ResolvedFemDemagIR::PoissonRobin);
    plan.domain_mesh_mode = fullmag_ir::FemDomainMeshModeIR::SharedDomainMeshWithAir;
    plan.damping_policy = EigenDampingPolicyIR::Ignore;
    plan.target = fullmag_ir::EigenTargetIR::FrequencyWindow {
        frequency_min_hz: 8.5e9,
        frequency_max_hz: 12.0e9,
    };
    add_x_floquet_shared_domain_airbox_to_plan(&mut plan);
    assert!(native_cpu_modal_window_has_floquet_dynamic_demag_path(&plan));

    let raw = serde_json::json!({
        "solver_adapter": "k0_poisson_airbox_cpu_schur_slepc",
        "production_implication": false,
        "status": "ok",
        "accepted_mode_count": 1,
        "requested_execution": {
            "magnetostatic_bc": "periodic_airbox_k0"
        }
    });
    let error = native_solver_diagnostics_json(&plan, &raw.to_string(), None, None)
        .expect_err("recognized K0 adapter/Floquet plan mismatch must fail before mode publication");
    assert!(error
        .message
        .contains("native_poisson_airbox_k0_adapter_plan_mismatch"));
}

#[test]
fn native_poisson_airbox_result_metrics_are_preserved_in_solver_diagnostics() {
    let plan = bounded_k0_execution_plan();
    let diagnostics_raw = serde_json::json!({
        "resolved_solver_family": "shift_invert",
        "solver_model": "reference_full_2x2_tangent",
        "spectral_transform": "shift_invert",
        "spectral_pencil_kind": "real_frequency_rotated",
        "target_representation": "tau=omega_target",
        "target_tau_rad_s": 2.5e10,
        "outer_boundary_kind": "pure_neumann",
        "robin_beta": 0.0,
        "gauge_policy": "mean_zero_augmented",
        "gauge_reason": "pure_neumann_nullspace",
        "assembly_kind": "mfem_weak_form_shared_domain",
        "metrics": {
            "magnetic_block_backward_error": 4.0e-10,
            "poisson_block_backward_error": 7.0e-10,
            "gauge_constraint_backward_error": 2.0e-10,
            "slepc_reported_backward_error": 1.0e-12,
        },
    })
    .to_string();
    let result_raw = serde_json::json!({
        "solver_adapter": "k0_poisson_airbox_cpu_full_coupled_slepc",
        "demag_kind": "periodic_airbox_k0",
        "gauge_policy": "mean_zero_augmented",
        "q_dof_count": 2,
        "phi_dof_count": 8,
        "augmented_dof_count": 9,
        "augmented_phi_dof_count": 9,
        "slepc": {
            "accepted_mode_count": 1,
        },
        "metrics": {
            "poisson_constraint_relative_residual": 2.0e-15,
            "full_residual_reconstruction_relative_error": 8.0e-26,
            "relative_reference_frequency_error": 3.0e-16,
        },
        "eigenpair": {
            "omega_rad_s": 2.5e10,
            "frequency_hz": 4.0e9,
        },
    })
    .to_string();

    let diagnostics =
        native_solver_diagnostics_json(&plan, &diagnostics_raw, Some(&result_raw), None)
            .expect("native PA-E2 diagnostics should be normalized");

    assert_eq!(
        diagnostics["solver_adapter"],
        "k0_poisson_airbox_cpu_full_coupled_slepc"
    );
    assert_eq!(
        diagnostics["solver_model"],
        "k0_poisson_airbox_cpu_full_coupled_slepc"
    );
    assert_eq!(
        diagnostics["resolved_solver_family"],
        "k0_poisson_airbox_full_coupled"
    );
    assert_eq!(diagnostics["demag_kind"], "periodic_airbox_k0");
    assert_eq!(diagnostics["augmented_phi_dof_count"], 9);
    assert_eq!(
        diagnostics["poisson_constraint_relative_residual"]
            .as_f64()
            .unwrap(),
        2.0e-15
    );
    assert_eq!(
        diagnostics["relative_reference_frequency_error"]
            .as_f64()
            .unwrap(),
        3.0e-16
    );
    assert_eq!(
        diagnostics["physics_contract_version"],
        "micromagnetics_frequency_domain_v5"
    );
    assert_eq!(diagnostics["implementation_state"], "executable");
    assert_eq!(diagnostics["validation_state"], "unvalidated");
    assert_eq!(diagnostics["execution_lane"], "production_cpu");
    assert_eq!(diagnostics["production_periodic_airbox_claim"], true);
    assert_eq!(diagnostics["validated_scope"], serde_json::Value::Null);
    assert_eq!(diagnostics["resolved_execution"]["device"], "cpu");
    assert_eq!(
        diagnostics["resolved_execution"]["native_backend"],
        "native_cpu"
    );
    assert_eq!(
        diagnostics["resolved_execution"]["reference_or_production"],
        "production"
    );
    assert_eq!(
        diagnostics["spectral"]["spectral_scalar_mode"],
        "real_split"
    );
    assert_eq!(
        diagnostics["spectral"]["spectral_pencil_kind"],
        "real_frequency_rotated"
    );
    assert_eq!(
        diagnostics["spectral"]["target_representation"],
        "tau=omega_target"
    );
    assert_eq!(diagnostics["spectral"]["tau_rad_per_s"], 2.5e10);
    assert!(diagnostics["spectral"]
        .get("sigma_imag_rad_per_s")
        .is_none());
    assert_eq!(diagnostics["boundary_gauge"]["eta_row_present"], true);
    assert_eq!(diagnostics["block_residuals"]["eps_full"], 7.0e-10);
    assert_eq!(diagnostics["block_residuals"]["certified"], true);
    let metrics = native_poisson_airbox_k0_metrics_from_result_json(
        &diagnostics.to_string(),
        NativePoissonAirboxK0MetricsInput {
            mesh_resolution_m: 10.0e-9,
            airbox_size_m: 400.0e-9,
            magnetic_pair_count: 12,
            airbox_pair_count: 20,
            effective_magnetisation_a_per_m: 800_000.0,
        },
    )
    .expect("normalized solver diagnostics must retain K0 periodic-airbox metrics");
    assert_eq!(metrics.augmented_phi_dof_count, 9);
}

#[test]
fn native_poisson_airbox_gpu_contract_publishes_real_split_schur_metadata() {
    let plan = bounded_k0_execution_plan();
    let diagnostics_raw = serde_json::json!({
        "status": "ok",
        "solver_adapter": "k0_poisson_airbox_gpu_petsc_slepc",
        "assembly_kind": "mfem_weak_form_shared_domain",
        "demag_kind": "periodic_airbox_k0",
        "eigensolver_operator_kind": "materialized_schur_cuda",
        "petsc_matrix_type": "seqaijcusparse",
        "petsc_vector_type": "seqcuda",
        "slepc_basis_vector_type": "seqcuda",
        "shift_pc_type": "ilu",
        "gpu_device_resident_modal_eigensolver": true,
        "persistent_solver_context": true,
        "full_residual_certified": true,
        "residual_tolerance": 1.0e-8,
        "metrics": {
            "magnetic_block_backward_error": 1.0e-10,
            "poisson_block_backward_error": 2.0e-10,
            "gauge_constraint_backward_error": 0.0,
        },
        "executed_subwindows": [
            {
                "subwindow_index": 0,
                "shift_frequency_hz": 1.0e9,
                "status": "ok",
                "converged_eigenpair_count": 2,
                "accepted_mode_count": 1,
                "accepted_frequencies_hz": [1.0e9]
            },
            {
                "subwindow_index": 1,
                "shift_frequency_hz": 2.0e9,
                "status": "failed",
                "converged_eigenpair_count": 1,
                "accepted_mode_count": 0
            }
        ],
    })
    .to_string();
    let result_raw = serde_json::json!({
        "solver_adapter": "k0_poisson_airbox_gpu_petsc_slepc",
        "demag_kind": "periodic_airbox_k0",
        "accepted_mode_count": 1,
        "q_dof_count": 56,
        "phi_dof_count": 52,
        "augmented_phi_dof_count": 52,
        "frequency_hz": 1.95e9,
        "omega_rad_s": std::f64::consts::TAU * 1.95e9,
    })
    .to_string();

    let diagnostics = native_solver_diagnostics_json(
        &plan,
        &diagnostics_raw,
        Some(&result_raw),
        Some(&native_fem::measured_modal_gpu_attestation_fixture()),
    )
    .expect("native GPU PA-E2 diagnostics should be normalized");

    assert_eq!(
        diagnostics["solver_model"],
        "k0_poisson_airbox_gpu_petsc_slepc"
    );
    assert_eq!(
        diagnostics["resolved_solver_family"],
        "device_resident_arnoldi_shift_invert"
    );
    assert_eq!(diagnostics["algebraic_form"], "schur_reduced_descriptor");
    assert_eq!(
        diagnostics["matrix_equation"],
        "L_eff q = lambda B_qq q; phi(q) = -P^-1 A_phiq q"
    );
    assert_eq!(diagnostics["spectral_transform"], "shift_invert");
    assert_eq!(
        diagnostics["spectral"]["spectral_scalar_mode"],
        "real_split"
    );
    assert_eq!(
        diagnostics["requested_execution"]["preconditioner"],
        "shifted_schur_device"
    );
    assert_eq!(diagnostics["scalable_selected_spectrum"], true);
    assert_eq!(
        diagnostics["requested_window_hz"],
        serde_json::json!([1.0e8, 5.0e9])
    );
    assert_eq!(
        diagnostics["resolved_search_window_hz"],
        serde_json::json!([1.0e8, 5.0e9])
    );
    assert_eq!(
        diagnostics["window_completeness"]["status"],
        "not_certified"
    );
    assert_eq!(diagnostics["subwindows"][0]["subwindow_index"], 0);
    assert_eq!(
        diagnostics["subwindows"][0]["accepted_frequencies_hz"],
        serde_json::json!([1.0e9])
    );
    assert_eq!(diagnostics["subwindows"][1]["status"], "solve_error");
    assert_eq!(diagnostics["subwindows"][1]["candidate_mode_count"], 0);
    assert_eq!(
        diagnostics["subwindows"][1]["accepted_frequencies_hz"],
        serde_json::json!([])
    );
}

#[test]
fn native_poisson_airbox_gpu_adapter_without_attestation_fails_closed() {
    let plan = bounded_k0_execution_plan();
    let diagnostics_raw = serde_json::json!({
        "status": "ok",
        "solver_adapter": "k0_poisson_airbox_gpu_petsc_slepc",
        "assembly_kind": "mfem_weak_form_shared_domain",
    })
    .to_string();

    let error = native_solver_diagnostics_json(&plan, &diagnostics_raw, None, None)
        .expect_err("adapter text must not create a GPU execution claim");
    assert_eq!(error.message, "k0_poisson_airbox_gpu_attestation_missing");
}

#[test]
fn native_production_poisson_airbox_diagnostics_reject_missing_boundary_contract() {
    let plan = bounded_k0_execution_plan();
    let diagnostics_raw = serde_json::json!({
        "status": "ok",
        "solver_adapter": "k0_poisson_airbox_gpu_petsc_slepc",
        "assembly_kind": "mfem_weak_form_shared_domain",
        "production_implication": true,
        "full_residual_certified": true,
        "residual_tolerance": 1.0e-8,
        "metrics": {
            "magnetic_block_backward_error": 1.0e-10,
            "poisson_block_backward_error": 2.0e-10,
            "gauge_constraint_backward_error": 0.0,
        },
    })
    .to_string();

    let error = native_solver_diagnostics_json(&plan, &diagnostics_raw, None, None)
        .expect_err("production diagnostics must not default missing boundary metadata");
    assert!(error.message.contains("outer_boundary_kind"));
}

#[test]
fn native_poisson_airbox_top_level_accepted_mode_count_is_preserved() {
    let plan = bounded_k0_execution_plan();
    let diagnostics_raw = serde_json::json!({
        "resolved_solver_family": "shift_invert",
        "solver_model": "reference_full_2x2_tangent",
        "spectral_transform": "shift_invert",
    })
    .to_string();
    let result_raw = serde_json::json!({
        "solver_adapter": "k0_poisson_airbox_cpu_schur_slepc",
        "accepted_mode_count": 3,
    })
    .to_string();

    let diagnostics =
        native_solver_diagnostics_json(&plan, &diagnostics_raw, Some(&result_raw), None)
            .expect("native Schur diagnostics should be normalized");

    assert_eq!(diagnostics["accepted_mode_count"], 3);
    assert_eq!(
        diagnostics["validated_scope"],
        "fem_k0_periodic_airbox_p1_double_cpu_slepc"
    );
}

#[test]
fn native_floquet_sparse_diagnostics_keep_schur_and_nonzero_k_identity() {
    let mut diagnostics = serde_json::Map::new();
    let result = serde_json::json!({
        "solver_adapter": "floquet_airbox_cpu_schur_slepc",
        "demag_kind": "floquet_airbox", "accepted_mode_count": 8,
    });
    super::eigen_native_result::merge_poisson_airbox_modal_result_diagnostics(
        &mut diagnostics,
        &result.to_string(),
    )
    .unwrap();
    assert_eq!(
        diagnostics["resolved_solver_family"],
        "floquet_poisson_airbox_schur"
    );
    assert_eq!(diagnostics["algebraic_form"], "schur_reduced_descriptor");
    assert_eq!(diagnostics["demag_kind"], "floquet_airbox");
    assert_eq!(diagnostics["accepted_mode_count"], 8);
}

fn eigen_path_single_k_floquet_shared_domain_production_summary_artifacts(
    plan: &FemEigenPlanIR,
) -> Vec<AuxiliaryArtifact> {
    // These fields match the native CPU Floquet multi-shift producer. The
    // runner normalizer merges the result adapter and binds production and
    // periodic-pair attestations before summary publication.
    let native_diagnostics = serde_json::json!({
        "schema_version": "frequency_domain_modal_diagnostics.v1",
        "study_product": "modal_eigen",
        "status": "ok",
        "complete": true,
        "execution_lane": "production_cpu",
        "production_solver_available": true,
        "tiny_validation_solver": false,
        "mfem_operator_request": true,
        "mfem_operator_payload": "floquet_shared_domain_sparse_matshell",
        "algebraic_form": "real_frequency_rotated_gyrotropic_sparse_csr",
        "solver_adapter": "floquet_airbox_cpu_schur_slepc",
        "solver_model": "floquet_multi_shift_invert_slepc_sparse",
        "solver_family": "floquet_multi_shift_invert_slepc_sparse",
        "spectral_transform": "shift_invert",
        "floquet_periodic_pair_count": 4,
        "window_completeness": {
            "policy": "best_effort",
            "status": "not_certified",
            "certified_modes_in_window": 0,
            "additional_modes_may_exist": true,
        },
    });
    let native_result = serde_json::json!({
        "schema_version": "frequency_domain_modal_result.v1",
        "study_product": "modal_eigen",
        "solver_adapter": "floquet_airbox_cpu_schur_slepc",
        "demag_kind": "floquet_airbox",
        "q_dof_count": 8,
        "phi_dof_count": 12,
        "magnetic_pair_count": 2,
        "airbox_pair_count": 2,
        "augmented_dof_count": 21,
    });
    let normalized_diagnostics = native_solver_diagnostics_json(
        plan,
        &native_diagnostics.to_string(),
        Some(&native_result.to_string()),
        None,
    )
    .expect("native Floquet production diagnostics should normalize");
    let empty_reduction = ReductionMap {
        active_nodes: Vec::new(),
        node_map: Vec::new(),
        node_phases: Vec::new(),
        complex_reduction: false,
    };
    super::eigen_native_artifacts::native_modal_artifacts(
        plan,
        &[OutputIR::EigenSpectrum {
            quantity: "eigenfrequency".to_string(),
            scope: None,
            fourier_projection: None,
        }],
        &plan.equilibrium_magnetization,
        &empty_reduction,
        &[],
        &[],
        None,
        normalized_diagnostics,
        0,
        None,
        None,
        None,
        None,
        0,
        None,
    )
    .expect("native modal summary publication should preserve Floquet diagnostics")
}

#[cfg(test)]
pub(super) fn canonical_production_shift_invert_summary_for_path_test(
    plan: &FemEigenPlanIR,
) -> serde_json::Value {
    let native_diagnostics = serde_json::json!({
        "schema_version": "frequency_domain_modal_diagnostics.v1",
        "study_product": "modal_eigen",
        "status": "ok",
        "complete": true,
        "solver_adapter": "slepc_modal_eigen",
        "solver_model": "slepc_multi_shift_invert_production_cpu_dense",
        "solver_family": "shift_invert",
        "resolved_solver_family": "shift_invert",
        "spectral_transform": "shift_invert",
        "execution_lane": "production_cpu",
        "production_solver_available": true,
        "validation_only": false,
        "phasor_convention": "exp_i_omega_t",
        "eigenvalue_mapping": "lambda_eq_i_omega",
        "resolved_execution": {
            "device": "cpu",
            "precision": "double",
            "engine": "petsc_slepc",
            "native_backend": "native_cpu",
            "reference_or_production": "production",
            "solver_library": "slepc",
            "solver_algorithm": "shift_invert",
            "status": "ok",
            "fallback_used": false
        },
        "slepc": {
            "converged_eigenpair_count": 7,
            "accepted_mode_count": 2,
            "outer_iterations": 19
        }
    });
    let native_result = serde_json::json!({
        "schema_version": "frequency_domain_modal_result.v1",
        "study_product": "modal_eigen",
        "solver_adapter": "slepc_modal_eigen",
        "solver_model": "slepc_multi_shift_invert_production_cpu_dense"
    });
    let normalized_diagnostics = native_solver_diagnostics_json(
        plan,
        &native_diagnostics.to_string(),
        Some(&native_result.to_string()),
        None,
    )
    .expect("native shift-invert diagnostics should normalize");

    let empty_reduction = ReductionMap {
        active_nodes: Vec::new(),
        node_map: Vec::new(),
        node_phases: Vec::new(),
        complex_reduction: false,
    };
    let artifacts = super::eigen_native_artifacts::native_modal_artifacts(
        plan,
        &[OutputIR::EigenSpectrum {
            quantity: "eigenfrequency".to_string(),
            scope: None,
            fourier_projection: None,
        }],
        &plan.equilibrium_magnetization,
        &empty_reduction,
        &[],
        &[],
        None,
        normalized_diagnostics,
        0,
        None,
        None,
        None,
        None,
        0,
        None,
    )
    .expect("native modal publisher should write the shift-invert summary");
    let summary_artifact = artifacts
        .iter()
        .find(|artifact| artifact.relative_path == "eigen/spectrum.json")
        .expect("native publisher should write the canonical spectrum summary");
    serde_json::from_slice(&summary_artifact.bytes)
        .expect("canonical native spectrum summary should parse")
}

fn eigen_path_single_k_summary_artifact_for_diagnostics(
    diagnostics: &serde_json::Value,
) -> AuxiliaryArtifact {
    let summary = serde_json::json!({
        "solver_kind": diagnostics.get("solver_model").cloned(),
        "solver_diagnostics": diagnostics,
    });
    AuxiliaryArtifact {
        relative_path: "eigen/metadata/eigen_summary.json".to_string(),
        bytes: serde_json::to_vec(&summary).unwrap(),
    }
}

fn eigen_path_single_k_publish_solver_model(
    plan: &FemEigenPlanIR,
    solver_model: crate::eigen::EigenSolverModel,
) -> serde_json::Value {
    let result = crate::eigen::PathSolveResult {
        gamma0_rad_s_per_a_m: plan.gyromagnetic_ratio,
        samples: Vec::new(),
        branches: Vec::new(),
        solver_model,
        notes: Vec::new(),
        include_demag: plan.operator.include_demag,
        dispersion_validation: plan.dispersion_validation.clone(),
        k0_kittel_validation: plan.k0_kittel_validation.clone(),
        solver_policy: plan.solver_policy.clone(),
        dispersion_analytic_reference: None,
        k0_kittel_periodic_airbox_demag: None,
    };
    super::eigen_path::test_support::eigen_path_solver_diagnostics(
        crate::dispatch::FemEngine::CpuNative,
        plan,
        &result,
        &std::collections::BTreeSet::<u32>::new(),
    )
}

#[test]
fn eigen_path_single_k_solver_model_classifies_and_publishes_floquet_cpu_sparse_for_paired_k_signs() {
    for kx in [1.0e6, -1.0e6] {
        let mut plan = bounded_floquet_dynamic_demag_execution_plan();
        match plan.k_sampling.as_mut() {
            Some(KSamplingIR::Single { k_vector }) => k_vector[0] = kx,
            _ => unreachable!("Floquet execution fixture has one k sample"),
        }
        let artifacts =
            eigen_path_single_k_floquet_shared_domain_production_summary_artifacts(&plan);
        let summary = artifacts
            .iter()
            .find(|artifact| artifact.relative_path == "eigen/metadata/eigen_summary.json")
            .expect("native modal artifact builder publishes an eigen summary");
        let summary: serde_json::Value =
            serde_json::from_slice(&summary.bytes).expect("eigen summary should be JSON");
        let diagnostics = &summary["solver_diagnostics"];
        assert_eq!(
            diagnostics["solver_model"],
            "floquet_airbox_cpu_schur_slepc"
        );
        assert_eq!(
            diagnostics["solver_family"],
            "floquet_multi_shift_invert_slepc_sparse"
        );
        assert_eq!(
            diagnostics["mfem_operator_payload"],
            "floquet_shared_domain_sparse_matshell"
        );
        assert_eq!(diagnostics["demag_kind"], "floquet_airbox");
        assert_eq!(diagnostics["production_solver_available"], true);
        assert_eq!(diagnostics["production_native_solver_available"], true);
        assert_eq!(
            diagnostics["modal_periodic_pair_contract_available"],
            true
        );
        assert_eq!(diagnostics["floquet_periodic_pair_count"], 4);
        assert_eq!(diagnostics["window_completeness"]["status"], "not_certified");

        let solver_model =
            super::eigen_path::test_support::eigen_path_single_k_solver_model(&plan, &artifacts);
        assert_eq!(
            solver_model,
            crate::eigen::EigenSolverModel::ProductionCpuShiftInvert
        );
        let mut include_demag_mismatch = plan.clone();
        include_demag_mismatch.operator.include_demag = false;
        assert_eq!(
            super::eigen_path::test_support::eigen_path_single_k_solver_model(
                &include_demag_mismatch,
                &artifacts,
            ),
            crate::eigen::EigenSolverModel::ReferenceFull2x2Tangent
        );

        let mut enabled_demag_mismatch = plan.clone();
        enabled_demag_mismatch.enable_demag = false;
        assert_eq!(
            super::eigen_path::test_support::eigen_path_single_k_solver_model(
                &enabled_demag_mismatch,
                &artifacts,
            ),
            crate::eigen::EigenSolverModel::ReferenceFull2x2Tangent
        );

        let publication = eigen_path_single_k_publish_solver_model(&plan, solver_model.clone());
        assert_eq!(
            publication["solver_model"],
            solver_model.as_str(),
            "path publication should preserve the classified solver model"
        );
        assert_eq!(publication["production_solver_available"], true);
        assert_eq!(publication["execution_lane"], "production_cpu");
    }
}

#[test]
fn eigen_path_single_k_solver_model_requires_floquet_producer_flags_and_payload_contract() {
    let plan = bounded_floquet_dynamic_demag_execution_plan();
    let artifacts =
        eigen_path_single_k_floquet_shared_domain_production_summary_artifacts(&plan);
    let summary = artifacts
        .iter()
        .find(|artifact| artifact.relative_path == "eigen/metadata/eigen_summary.json")
        .expect("native modal artifact builder publishes an eigen summary");
    let summary: serde_json::Value =
        serde_json::from_slice(&summary.bytes).expect("eigen summary should be JSON");
    let base_diagnostics = summary["solver_diagnostics"].clone();
    let invalid_fields: &[(&str, Option<serde_json::Value>)] = &[
        ("production_solver_available", None),
        ("production_solver_available", Some(serde_json::json!(false))),
        ("production_native_solver_available", None),
        ("production_native_solver_available", Some(serde_json::json!(false))),
        ("execution_lane", None),
        ("execution_lane", Some(serde_json::json!("production_gpu"))),
        ("spectral_transform", None),
        ("spectral_transform", Some(serde_json::json!("none"))),
        ("validation_only", Some(serde_json::json!(true))),
        ("tiny_validation_solver", None),
        ("tiny_validation_solver", Some(serde_json::json!(true))),
        ("solver_model", None),
        ("solver_model", Some(serde_json::json!("unknown_solver"))),
        ("solver_family", None),
        ("solver_family", Some(serde_json::json!("unknown_solver"))),
        ("solver_adapter", None),
        ("solver_adapter", Some(serde_json::json!("future_floquet_adapter"))),
        ("mfem_operator_payload", None),
        ("mfem_operator_payload", Some(serde_json::json!("sparse_csr"))),
        ("demag_kind", None),
        ("demag_kind", Some(serde_json::json!("periodic_airbox_k0"))),
        ("algebraic_form", None),
        ("modal_periodic_pair_contract_available", None),
        (
            "modal_periodic_pair_contract_available",
            Some(serde_json::json!(false)),
        ),
        ("floquet_periodic_pair_count", None),
        ("floquet_periodic_pair_count", Some(serde_json::json!(0))),
    ];
    for (field, replacement) in invalid_fields {
        let mut diagnostics = base_diagnostics.clone();
        match replacement {
            Some(value) => diagnostics[*field] = value.clone(),
            None => {
                diagnostics
                    .as_object_mut()
                    .expect("normalized diagnostics should be an object")
                    .remove(*field);
            }
        }
        let invalid_artifact =
            eigen_path_single_k_summary_artifact_for_diagnostics(&diagnostics);
        assert_eq!(
            super::eigen_path::test_support::eigen_path_single_k_solver_model(&plan, &[invalid_artifact]),
            crate::eigen::EigenSolverModel::ReferenceFull2x2Tangent,
            "invalid {field} must fail closed"
        );
    }
}

#[test]
fn eigen_path_single_k_solver_model_keeps_legacy_bloch_no_demag_guard() {
    let mut plan = minimal_native_modal_plan();
    plan.operator.kind = fullmag_ir::EigenOperatorIR::Full2x2;
    plan.operator.include_demag = false;
    plan.enable_demag = false;
    plan.demag_realization = None;
    plan.damping_policy = EigenDampingPolicyIR::Ignore;
    configure_x_floquet_request(&mut plan);
    let mut diagnostics = serde_json::json!({
        "production_solver_available": true,
        "execution_lane": "production_cpu",
        "solver_model": "slepc_multi_shift_invert_production_cpu_sparse_csr",
        "solver_adapter": "slepc_modal_eigen",
        "spectral_transform": "shift_invert",
        "modal_periodic_pair_contract_available": true,
        "floquet_periodic_pair_count": 2,
        "operator_diagnostics": {
            "payload_kind": "bloch_floquet_tangent_operator",
        },
    });
    let legacy_artifact =
        eigen_path_single_k_summary_artifact_for_diagnostics(&diagnostics);
    assert_eq!(
        super::eigen_path::test_support::eigen_path_single_k_solver_model(&plan, &[legacy_artifact]),
        crate::eigen::EigenSolverModel::ProductionCpuShiftInvert
    );

    diagnostics["operator_diagnostics"]["demag_payload_kind"] =
        serde_json::json!("dynamic_demag_k_operator");
    let demag_artifact =
        eigen_path_single_k_summary_artifact_for_diagnostics(&diagnostics);
    assert_eq!(
        super::eigen_path::test_support::eigen_path_single_k_solver_model(&plan, &[demag_artifact]),
        crate::eigen::EigenSolverModel::ReferenceFull2x2Tangent
    );
}

#[test]
fn eigen_path_single_k_solver_model_keeps_generic_cpu_and_k0_classifiers() {
    let plan = minimal_native_modal_plan();
    for solver_model in [
        "slepc_multi_shift_invert_production_cpu_dense",
        "slepc_multi_shift_invert_production_cpu_sparse_csr",
    ] {
        let diagnostics = serde_json::json!({
            "production_solver_available": true,
            "execution_lane": "production_cpu",
            "solver_model": solver_model,
            "spectral_transform": "shift_invert",
        });
        let artifact = eigen_path_single_k_summary_artifact_for_diagnostics(&diagnostics);
        assert_eq!(
            super::eigen_path::test_support::eigen_path_single_k_solver_model(&plan, &[artifact]),
            crate::eigen::EigenSolverModel::ProductionCpuShiftInvert
        );
    }

    let k0_plan = bounded_k0_execution_plan();
    let k0_diagnostics = serde_json::json!({
        "production_solver_available": true,
        "execution_lane": "production_cpu",
        "solver_model": "k0_poisson_airbox_cpu_schur_slepc",
        "solver_adapter": "k0_poisson_airbox_cpu_schur_slepc",
        "spectral_transform": "shift_invert",
    });
    let k0_artifact = eigen_path_single_k_summary_artifact_for_diagnostics(&k0_diagnostics);
    assert_eq!(
        super::eigen_path::test_support::eigen_path_single_k_solver_model(&k0_plan, &[k0_artifact]),
        crate::eigen::EigenSolverModel::ProductionCpuShiftInvert
    );
}

#[test]
fn native_poisson_airbox_result_maps_to_k0_kittel_metrics() {
    let raw = serde_json::json!({
        "schema_version": "frequency_domain_modal_result.v1",
        "study_product": "modal_eigen",
        "solver_adapter": "k0_poisson_airbox_cpu_full_coupled_slepc",
        "demag_kind": "periodic_airbox_k0",
        "accepted_mode_count": 1,
        "q_dof_count": 2,
        "phi_dof_count": 4,
        "augmented_phi_dof_count": 5,
        "frequency_hz": 2.1e9,
        "omega_rad_s": std::f64::consts::TAU * 2.1e9,
        "poisson_constraint_relative_residual": 2.0e-11,
        "relative_reference_frequency_error": 4.0e-3,
    })
    .to_string();
    let metrics = native_poisson_airbox_k0_metrics_from_result_json(
        &raw,
        NativePoissonAirboxK0MetricsInput {
            mesh_resolution_m: 10.0e-9,
            airbox_size_m: 400.0e-9,
            magnetic_pair_count: 12,
            airbox_pair_count: 20,
            effective_magnetisation_a_per_m: 800_000.0,
        },
    )
    .expect("PA-E2 result JSON should map to K0-3 artifact metrics");

    assert_eq!(metrics.phi_dof_count, 4);
    assert_eq!(metrics.augmented_phi_dof_count, 5);
    assert_eq!(metrics.magnetic_pair_count, 12);
    assert_eq!(metrics.airbox_pair_count, 20);
    assert_eq!(metrics.effective_magnetisation_a_per_m, 800_000.0);
    assert_eq!(metrics.poisson_constraint_relative_residual, 2.0e-11);
    assert_eq!(metrics.relative_kittel_frequency_error, 4.0e-3);
}

#[test]
fn native_open_airbox_result_binds_v6_boundary_digest_and_gpu_selected_spectrum() {
    let digest = format!("sha256:{}", "0c".repeat(32));
    let result_raw = serde_json::json!({
        "demag_kind": "open_airbox_k0",
        "outer_boundary_kind": "poisson_robin",
        "boundary_gauge_digest": digest,
    })
    .to_string();
    let diagnostics_raw = serde_json::json!({
        "demag_kind": "open_airbox_k0",
        "outer_boundary_kind": "poisson_robin",
        "boundary_gauge_digest": format!("sha256:{}", "0c".repeat(32)),
        "robin_beta": 1.5,
        "production_implication": true,
        "production_shared_domain": true,
        "validation_only": false,
        "execution_lane": "production_gpu",
        "scalable_selected_spectrum": true,
    })
    .to_string();
    let mut attestation = native_fem::measured_modal_gpu_attestation_fixture();
    attestation.boundary_sha256 = [12; 32];

    validate_native_open_airbox_k0_result_identity(
        &result_raw,
        Some(&diagnostics_raw),
        &format!("sha256:{}", "0c".repeat(32)),
        99,
        1.5,
        Some(&attestation),
    )
    .expect("native output's actual result shape and typed digest should bind");

    attestation.boundary_sha256 = [13; 32];
    let err = validate_native_open_airbox_k0_result_identity(
        &result_raw,
        Some(&diagnostics_raw),
        &format!("sha256:{}", "0c".repeat(32)),
        99,
        1.5,
        Some(&attestation),
    )
    .expect_err("GPU boundary identity must match the exact v6 digest bytes");
    assert!(err.message.contains("boundary_identity_mismatch"));

    let periodic_result = serde_json::json!({
        "demag_kind": "periodic_airbox_k0",
        "outer_boundary_kind": "poisson_robin",
        "boundary_gauge_digest": format!("sha256:{}", "0c".repeat(32)),
    })
    .to_string();
    let err = validate_native_open_airbox_k0_result_identity(
        &periodic_result,
        Some(&diagnostics_raw),
        &format!("sha256:{}", "0c".repeat(32)),
        99,
        1.5,
        None,
    )
    .expect_err("open request must reject a periodic native result");
    assert!(err.message.contains("demag_kind"));
}

#[test]
fn native_poisson_airbox_metrics_reject_wrong_solver_adapter() {
    let raw = serde_json::json!({
        "schema_version": "frequency_domain_modal_result.v1",
        "solver_adapter": "slepc_modal_eigen",
        "demag_kind": "periodic_airbox_k0",
        "phi_dof_count": 4,
        "augmented_phi_dof_count": 5,
        "poisson_constraint_relative_residual": 0.0,
        "relative_reference_frequency_error": 0.0,
    })
    .to_string();
    let err = native_poisson_airbox_k0_metrics_from_result_json(
        &raw,
        NativePoissonAirboxK0MetricsInput {
            mesh_resolution_m: 10.0e-9,
            airbox_size_m: 400.0e-9,
            magnetic_pair_count: 12,
            airbox_pair_count: 20,
            effective_magnetisation_a_per_m: 800_000.0,
        },
    )
    .expect_err("generic modal JSON must not populate periodic-airbox metrics");

    assert!(err.message.contains("solver_adapter"));
}

#[test]
fn native_poisson_airbox_k0_metrics_reject_floquet_adapter_even_with_k0_demag_kind() {
    let raw = serde_json::json!({
        "schema_version": "frequency_domain_modal_result.v1",
        "solver_adapter": "floquet_airbox_cpu_schur_slepc",
        "demag_kind": "periodic_airbox_k0",
        "phi_dof_count": 4,
        "augmented_phi_dof_count": 5,
        "poisson_constraint_relative_residual": 0.0,
        "relative_reference_frequency_error": 0.0,
    })
    .to_string();
    let err = native_poisson_airbox_k0_metrics_from_result_json(
        &raw,
        NativePoissonAirboxK0MetricsInput {
            mesh_resolution_m: 10.0e-9,
            airbox_size_m: 400.0e-9,
            magnetic_pair_count: 12,
            airbox_pair_count: 20,
            effective_magnetisation_a_per_m: 800_000.0,
        },
    )
    .expect_err("Floquet adapter must never populate K0-only metrics");

    assert!(err.message.contains("solver_adapter"));
}

#[test]
fn native_open_airbox_result_never_populates_periodic_kittel_metrics() {
    let raw = serde_json::json!({
        "solver_adapter": "k0_poisson_airbox_gpu_petsc_slepc",
        "demag_kind": "open_airbox_k0",
    })
    .to_string();
    let err = native_poisson_airbox_k0_metrics_from_result_json(
        &raw,
        NativePoissonAirboxK0MetricsInput {
            mesh_resolution_m: 10.0e-9,
            airbox_size_m: 400.0e-9,
            magnetic_pair_count: 0,
            airbox_pair_count: 0,
            effective_magnetisation_a_per_m: 800_000.0,
        },
    )
    .expect_err("open-airbox output is not K0 periodic validation evidence");
    assert!(err.message.contains("demag_kind=periodic_airbox_k0"));
}

#[test]
fn native_poisson_airbox_result_without_modes_is_rejected() {
    let plan = minimal_native_modal_plan();
    let omega = std::f64::consts::TAU * 4.0e9;
    let raw = serde_json::json!({
        "schema_version": "frequency_domain_modal_result.v1",
        "study_product": "modal_eigen",
        "solver_adapter": "k0_poisson_airbox_cpu_full_coupled_slepc",
        "demag_kind": "periodic_airbox_k0",
        "accepted_mode_count": 1,
        "q_dof_count": 16,
        "phi_dof_count": 28,
        "augmented_phi_dof_count": 29,
        "frequency_hz": 4.0e9,
        "omega_rad_s": omega,
        "poisson_constraint_relative_residual": 2.0e-15,
        "relative_reference_frequency_error": 0.0,
    })
    .to_string();
    let stiffness = DMatrix::<f64>::zeros(4, 4);
    let mass = DMatrix::<f64>::identity(4, 4);
    let gyrotropic = vec![0.0; 16];

    let error = native_modal_modes_from_result_json(
        &plan,
        &raw,
        Some((&stiffness, &gyrotropic, &mass)),
        None,
    )
    .expect_err("PA-E2 scalar result must not fabricate a modal vector");
    assert!(error.message.contains("missing complete modes[]"));
}

#[test]
fn native_poisson_airbox_modes_use_q_payload_and_certified_residuals() {
    let plan = minimal_native_modal_plan();
    let omega = std::f64::consts::TAU * 4.0e9;
    let raw = serde_json::json!({
        "schema_version": "frequency_domain_modal_result.v1",
        "study_product": "modal_eigen",
        "solver_adapter": "k0_poisson_airbox_cpu_full_coupled_slepc",
        "demag_kind": "periodic_airbox_k0",
        "modes": [{
            "mode_q_real": [1.0, 0.0, 0.0, 0.0],
            "mode_q_imag": [0.0, 1.0, 0.0, 0.0],
            "mode_phi_real": [2.0, 3.0],
            "mode_phi_imag": [4.0, 5.0],
            "eigenvalue_real": 0.0,
            "eigenvalue_imag": omega,
            "omega_rad_s": omega,
            "frequency_hz": 4.0e9,
            "relative_residual": 2.0e-12,
            "magnetic_block_backward_error": 3.0e-12,
            "poisson_block_backward_error": 0.0,
            "full_residual_reconstruction_relative_error": 3.0e-12,
        }]
    })
    .to_string();
    let stiffness = DMatrix::<f64>::identity(4, 4);
    let mass = DMatrix::<f64>::identity(4, 4);
    let gyrotropic = vec![0.0; 16];

    let modes = native_modal_modes_from_result_json(
        &plan,
        &raw,
        Some((&stiffness, &gyrotropic, &mass)),
        None,
    )
    .expect("complete PA-E2 q mode payload should be accepted");
    assert_eq!(modes.len(), 1);
    assert_eq!(modes[0].vector.len(), 4);
    assert_eq!(modes[0].frequency_hz, 4.0e9);
    assert_eq!(modes[0].residual_relative_l2, 2.0e-12);
    assert!(modes[0].vector.iter().any(|value| value.norm() > 0.0));
    assert_eq!(modes[0].q_vector.len(), 4);
    assert_eq!(modes[0].phi_vector.len(), 2);
    assert_eq!(modes[0].cluster_id, 0);
    assert_eq!(modes[0].block_residual_q, 3.0e-12);
    assert_eq!(modes[0].block_residual_phi, 0.0);
    let normalization = 2.0_f64.sqrt();
    assert_eq!(
        modes[0].phi_vector[0],
        Complex64::new(2.0 / normalization, 4.0 / normalization)
    );
}

#[test]
fn native_shared_domain_modes_require_phi_and_block_residuals() {
    let plan = minimal_native_modal_plan();
    let omega = std::f64::consts::TAU * 4.0e9;
    let mut mode = serde_json::json!({
        "mode_q_real": [1.0, 0.0, 0.0, 0.0],
        "mode_q_imag": [0.0, 1.0, 0.0, 0.0],
        "mode_phi_real": [2.0, 3.0],
        "mode_phi_imag": [4.0, 5.0],
        "eigenvalue_real": 0.0,
        "eigenvalue_imag": omega,
        "omega_rad_s": omega,
        "frequency_hz": 4.0e9,
        "relative_residual": 2.0e-12,
        "full_residual_reconstruction_relative_error": 3.0e-12,
    });
    let mass = DMatrix::<f64>::identity(4, 4);
    let active_nodes = [0_usize, 1_usize];
    let magnetic_classes = [0_u32, 1_u32];
    let context = SharedDomainModeContext {
        reduced_tangent_mass: &mass,
        active_nodes: &active_nodes,
        magnetic_classes: &magnetic_classes,
        magnetic_class_count: 2,
        node_phases: None,
    };
    let error = native_poisson_airbox_mode_from_json(&plan, &mode, &mass, Some(&context))
        .expect_err("shared-domain mode must include certified block residuals");
    assert!(error.message.contains("magnetic_block_backward_error"));

    mode["magnetic_block_backward_error"] = serde_json::json!(3.0e-12);
    mode["poisson_block_backward_error"] = serde_json::json!(4.0e-12);
    mode["gauge_constraint_backward_error"] = serde_json::json!(0.0);
    let accepted = native_poisson_airbox_mode_from_json(&plan, &mode, &mass, Some(&context))
        .expect("complete shared-domain mode should be accepted");
    assert_eq!(accepted.block_residual_q, 3.0e-12);
    assert_eq!(accepted.block_residual_phi, 4.0e-12);
    assert_eq!(accepted.block_residual_gauge, Some(0.0));
    let phases = [Complex64::new(1.0, 0.0), Complex64::new(0.0, -1.0)];
    let phase_context = SharedDomainModeContext {
        node_phases: Some(&phases),
        ..context
    };
    let phased =
        native_poisson_airbox_mode_from_json(&plan, &mode, &mass, Some(&phase_context)).unwrap();
    assert_eq!(phased.q_vector, accepted.q_vector);
    assert_eq!(phased.vector[0], accepted.vector[0]);
    assert_eq!(phased.vector[1], phases[1] * accepted.vector[1]);
    assert_eq!(phased.phi_vector, accepted.phi_vector);
    mode["potential_representation"] = serde_json::json!("complex_coefficients");
    mode["potential_dof_count"] = serde_json::json!(2);
    mode["floquet_descriptor_certified"] = serde_json::json!(false);
    mode["floquet_full_descriptor_certified"] = serde_json::json!(false);
    mode["floquet_seam_frame_certified"] = serde_json::json!(false);
    mode["floquet_gauge_policy_satisfied"] = serde_json::json!(true);
    mode["floquet_geometric_bc_certified"] = serde_json::json!(false);
    mode["gauge_constraint_backward_error"] = serde_json::Value::Null;
    mode["gauge_constraint_policy"] =
        serde_json::json!("nonzero_k_poisson_without_mean_constraint");
    mode["poisson_boundary_kind"] = serde_json::json!("pure_neumann");
    mode["poisson_gauge_policy"] = serde_json::json!("require_invertible");
    let full_result = serde_json::json!({
        "solver_adapter": "floquet_airbox_cpu_schur_slepc", "modes": [mode],
    });
    let modes = native_modal_modes_from_result_json(
        &plan,
        &full_result.to_string(),
        None,
        Some(&phase_context),
    )
    .expect("native sparse Floquet adapter must parse the physical shared-domain q/phi payload");
    assert_eq!(modes[0].vector, phased.vector);
    assert_eq!(modes[0].phi_vector, phased.phi_vector);
    for adapter in [
        "floquet_airbox_cpu_schur_slepc",
        "floquet_airbox_gpu_augmented_cudss",
    ] {
        let residuals = super::eigen_native_artifacts::native_modal_block_residuals(
            &modes[0],
            Some(adapter),
        );
        assert_eq!(residuals["scope"], "reduced_original_blocks_only");
        assert!(residuals["eps_full"].is_null());
        assert_eq!(residuals["certified"], false);
        assert_eq!(residuals["full_descriptor_certified"], false);
        assert_eq!(residuals["reduced_pencil_certified"], true);
    }

    let mut certified_mode = mode.clone();
    certified_mode["floquet_descriptor_certified"] = serde_json::json!(true);
    certified_mode["floquet_full_descriptor_certified"] = serde_json::json!(true);
    certified_mode["floquet_seam_frame_certified"] = serde_json::json!(true);
    certified_mode["magnetic_relative_residual"] = serde_json::json!(3.0e-12);
    certified_mode["potential_relative_residual"] = serde_json::json!(4.0e-12);
    certified_mode["relative_residual"] = serde_json::json!(4.0e-12);
    for key in [
        "floquet_full_magnetic_relative_residual",
        "floquet_full_potential_relative_residual",
        "floquet_scalar_phase_seam_relative_residual",
        "floquet_tangent_frame_seam_relative_residual",
        "floquet_cartesian_magnetic_seam_relative_residual",
        "floquet_equilibrium_pair_relative_residual",
    ] {
        certified_mode[key] = serde_json::json!(2.0e-12);
    }
    let certified_result = serde_json::json!({
        "solver_adapter": "floquet_airbox_cpu_schur_slepc",
        "modes": [certified_mode],
    });
    let certified_modes = native_modal_modes_from_result_json(
        &plan,
        &certified_result.to_string(),
        None,
        Some(&phase_context),
    )
    .expect("a mode with full projected equations, seams, and gauge policy should parse");
    for adapter in [
        "floquet_airbox_cpu_schur_slepc",
        "floquet_airbox_gpu_augmented_cudss",
    ] {
        let certified_residuals = super::eigen_native_artifacts::native_modal_block_residuals(
            &certified_modes[0],
            Some(adapter),
        );
        assert_eq!(
            certified_residuals["scope"],
            "full_projected_weak_form_and_periodic_seams"
        );
        assert_eq!(certified_residuals["full_descriptor_certified"], true);
        assert_eq!(certified_residuals["certified"], true);
        assert!(
            (certified_residuals["eps_full"].as_f64().unwrap() - 2.0e-12).abs() < 1.0e-24
        );
        assert!(
            (certified_residuals["eps_reduced"].as_f64().unwrap() - 4.0e-12).abs() < 1.0e-24
        );
        assert!(certified_residuals["eps_gauge"].is_null());
    }

    let mut invalid_mode = mode;
    invalid_mode["floquet_descriptor_certified"] = serde_json::json!(true);
    invalid_mode["floquet_full_descriptor_certified"] = serde_json::json!(true);
    invalid_mode["floquet_seam_frame_certified"] = serde_json::json!(true);
    invalid_mode["floquet_gauge_policy_satisfied"] = serde_json::json!(true);
    invalid_mode["magnetic_relative_residual"] = serde_json::json!(2.0e-12);
    invalid_mode["potential_relative_residual"] = serde_json::json!(2.0e-12);
    invalid_mode["floquet_full_magnetic_relative_residual"] = serde_json::json!(2.0e-12);
    invalid_mode["floquet_full_potential_relative_residual"] = serde_json::json!(2.0e-12);
    invalid_mode["floquet_scalar_phase_seam_relative_residual"] = serde_json::json!(2.0e-12);
    invalid_mode["floquet_tangent_frame_seam_relative_residual"] = serde_json::json!(2.0e-12);
    invalid_mode["floquet_cartesian_magnetic_seam_relative_residual"] = serde_json::json!(2.0e-12);
    invalid_mode["floquet_equilibrium_pair_relative_residual"] = serde_json::json!(2.0e-12);
    invalid_mode["floquet_full_potential_relative_residual"] = serde_json::json!(1.0e-5);
    let invalid_result = serde_json::json!({
        "solver_adapter": "floquet_airbox_cpu_schur_slepc",
        "modes": [invalid_mode],
    });
    let invalid = native_modal_modes_from_result_json(
        &plan,
        &invalid_result.to_string(),
        None,
        Some(&phase_context),
    )
    .expect_err("an out-of-tolerance full weak residual must reject certification");
    assert!(invalid
        .message
        .contains("floquet_full_potential_relative_residual"));
}

#[test]
fn native_cpu_modal_window_accepts_explicit_gamma_single_k() {
    let mut plan = minimal_native_modal_plan();
    plan.operator.kind = fullmag_ir::EigenOperatorIR::Full2x2;
    plan.damping_policy = EigenDampingPolicyIR::Ignore;
    plan.k_sampling = Some(KSamplingIR::Single {
        k_vector: [0.0, 0.0, 0.0],
    });

    assert!(
        native_cpu_modal_window_enabled(&plan),
        "explicit gamma-point single-k sampling must not demote the production CPU window path"
    );
}

#[test]
fn shared_domain_material_identity_preserves_raw_legacy_and_canonical_ku() {
    let mut material = minimal_native_modal_plan().material;
    let (legacy, raw, canonical) =
        shared_domain_artifact_material_identity(&material, None).unwrap();
    assert!(!canonical);
    assert_eq!(legacy, raw);
    assert_eq!(
        raw,
        shared_domain_content_digest("material_signature", &material).unwrap()
    );
    let legacy_source = serde_json::json!({"schema_version": "equilibrium_artifact.v7", "material_signature": legacy});
    shared_domain_artifact_material_identity(&material, Some(&legacy_source)).unwrap();

    material.uniaxial_anisotropy = Some(-1.0e3);
    material.anisotropy_axis = Some([1.0, 0.0, 0.0]);
    let (physical, source_raw, canonical) =
        shared_domain_artifact_material_identity(&material, None).unwrap();
    assert!(canonical);
    assert_ne!(physical, source_raw);
    assert!(shared_domain_artifact_material_identity(&material, Some(&legacy_source)).is_err());
    let source = serde_json::json!({
        "schema_version": "equilibrium_artifact.v8", "material_signature": physical,
        "material_provenance_signature": source_raw,
        "material_identity_kind": "canonical_equilibrium_material.v2",
        "material_provenance_scope": "materialization_plan",
    });
    let frozen = source.clone();
    for axis in [[-2.0, 0.0, 0.0], [7.0, -0.0, 0.0]] {
        material.anisotropy_axis = Some(axis);
        let (actual_physical, current_raw, _) =
            shared_domain_artifact_material_identity(&material, Some(&source)).unwrap();
        assert_eq!(actual_physical, physical);
        assert_ne!(current_raw, source_raw);
        assert_eq!(
            source, frozen,
            "provided artifact provenance must not be rewritten"
        );
    }
    material.uniaxial_anisotropy = Some(-2.0e3);
    assert!(shared_domain_artifact_material_identity(&material, Some(&source)).is_err());
    material.uniaxial_anisotropy = Some(-1.0e3);
    material.anisotropy_axis = Some([0.0, 1.0, 0.0]);
    assert!(shared_domain_artifact_material_identity(&material, Some(&source)).is_err());
    material.uniaxial_anisotropy = None;
    material.anisotropy_axis = None;
    assert!(shared_domain_artifact_material_identity(&material, Some(&source)).is_err());
}

#[test]
fn shared_domain_modal_scope_allows_normalized_texture_inside_the_unit_cell() {
    let plan = minimal_native_modal_plan();
    let topology = MeshTopology::from_ir(&plan.mesh).expect("minimal FEM mesh is valid");
    let observables = scope_observables(plan.mesh.nodes.len(), 0.0);
    let mut equilibrium = plan.equilibrium_magnetization.clone();
    equilibrium[1] = [0.0, 1.0, 0.0];
    validate_shared_domain_modal_scope(&plan, &topology, &equilibrium, &observables)
        .expect("normalized texture inside one unit cell must remain in production scope");
}

#[test]
fn shared_domain_modal_scope_accepts_zero_static_field() {
    let plan = minimal_native_modal_plan();
    let topology = MeshTopology::from_ir(&plan.mesh).expect("minimal FEM mesh is valid");
    let mut observables = scope_observables(plan.mesh.nodes.len(), 0.0);
    observables.external_field.fill([0.0; 3]);
    observables.effective_field.fill([0.0; 3]);
    observables.max_effective_field_amplitude = 0.0;
    validate_shared_domain_modal_scope(
        &plan, &topology, &plan.equilibrium_magnetization, &observables,
    ).expect("zero static field must not imply zero modal curvature");

    let mut ku_plan = plan.clone();
    ku_plan.material.uniaxial_anisotropy = Some(-1.0e3);
    validate_shared_domain_modal_scope(
        &ku_plan,
        &topology,
        &plan.equilibrium_magnetization,
        &observables,
    )
    .expect("C-2: shared-domain modal scope now admits uniaxial Ku1 alongside zero static field");

    let mut invalid_ku = plan.clone();
    invalid_ku.material.uniaxial_anisotropy = Some(f64::NAN);
    let error = validate_shared_domain_modal_scope(
        &invalid_ku,
        &topology,
        &plan.equilibrium_magnetization,
        &observables,
    )
    .expect_err("non-finite Ku1 must fail closed");
    assert!(error.message.contains("requires finite"));
}

#[test]
fn shared_domain_modal_scope_rejects_invalid_diagnostic_amplitudes() {
    let plan = minimal_native_modal_plan();
    let topology = MeshTopology::from_ir(&plan.mesh).expect("minimal FEM mesh is valid");
    for invalid in [-1.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let mut observables = scope_observables(plan.mesh.nodes.len(), 0.0);
        observables.max_effective_field_amplitude = invalid;
        assert!(validate_shared_domain_modal_scope(
            &plan, &topology, &plan.equilibrium_magnetization, &observables,
        ).is_err(), "invalid field amplitude must be rejected");
        observables.max_effective_field_amplitude = 0.0;
        observables.max_torque_Apm = invalid;
        assert!(validate_shared_domain_modal_scope(
            &plan, &topology, &plan.equilibrium_magnetization, &observables,
        ).is_err(), "invalid torque amplitude must be rejected");
    }
}

#[test]
fn shared_domain_full2x2_guard_accepts_tangent_frame_reference_axis_jump() {
    let mut plan = bounded_k0_execution_plan();
    add_x_floquet_pair_to_plan(&mut plan);
    let topology = MeshTopology::from_ir(&plan.mesh).expect("periodic FEM mesh is valid");
    let (_, node_a, node_b) = topology
        .periodic_node_pairs
        .first()
        .expect("fixture must contain a Floquet pair")
        .clone();
    assert!(topology.magnetic_node_volumes[node_a as usize] > 0.0);
    assert!(topology.magnetic_node_volumes[node_b as usize] > 0.0);

    // Keep the equilibrium seam below the 1e-8 m0 tolerance while placing the
    // two otherwise nearly equal vectors on opposite sides of the
    // tangent_bases() |m_z|=0.9 reference-axis branch. Native shared-domain
    // constraints transport the resulting local coordinates with
    // T_dst^T T_src, so the Rust preflight must allow this valid chart change.
    let z_a: f64 = 0.9 - 1.0e-10;
    let z_b: f64 = 0.9 + 1.0e-10;
    let mut equilibrium = vec![[1.0, 0.0, 0.0]; plan.mesh.nodes.len()];
    equilibrium[node_a as usize] = [(1.0 - z_a * z_a).sqrt(), 0.0, z_a];
    equilibrium[node_b as usize] = [(1.0 - z_b * z_b).sqrt(), 0.0, z_b];
    let seam = (equilibrium[node_a as usize][0] - equilibrium[node_b as usize][0])
        .hypot(equilibrium[node_a as usize][2] - equilibrium[node_b as usize][2]);
    assert!(
        seam < 1.0e-8,
        "fixture seam must pass the m0 periodic tolerance"
    );

    validate_shared_domain_tangent_frame_transport(&plan, &topology, &equilibrium)
        .expect("a local tangent-frame rotation is valid when physical m0 is periodic");
}

#[test]
fn shared_domain_full2x2_guard_rejects_physical_equilibrium_mismatch() {
    let mut plan = bounded_k0_execution_plan();
    add_x_floquet_pair_to_plan(&mut plan);
    let topology = MeshTopology::from_ir(&plan.mesh).expect("periodic FEM mesh is valid");
    let (_, node_a, node_b) = topology
        .periodic_node_pairs
        .first()
        .expect("fixture must contain a Floquet pair")
        .clone();
    let mut equilibrium = vec![[1.0, 0.0, 0.0]; plan.mesh.nodes.len()];
    equilibrium[node_a as usize] = [1.0, 0.0, 0.0];
    equilibrium[node_b as usize] = [0.0, 1.0, 0.0];

    let error = validate_shared_domain_tangent_frame_transport(&plan, &topology, &equilibrium)
        .expect_err("pure-translation Floquet pairs must preserve physical m0");
    assert!(error
        .message
        .contains("matching physical equilibrium vectors"));
}

#[test]
fn shared_domain_modal_scope_rejects_nonperiodic_equilibrium_across_a_magnetic_pair() {
    let mut plan = minimal_native_modal_plan();
    add_minimal_shared_domain_periodic_airbox(&mut plan);
    let topology = MeshTopology::from_ir(&plan.mesh).expect("periodic FEM mesh is valid");
    let observables = scope_observables(plan.mesh.nodes.len(), 0.0);
    let mut equilibrium = plan.equilibrium_magnetization.clone();
    let pair = topology
        .periodic_node_pairs
        .iter()
        .find(|(_, node_a, node_b)| {
            topology.magnetic_node_volumes[*node_a as usize] > 0.0
                && topology.magnetic_node_volumes[*node_b as usize] > 0.0
        })
        .expect("fixture must contain a periodic magnetic pair");
    equilibrium[pair.2 as usize] = [0.0, 1.0, 0.0];

    let error = validate_shared_domain_modal_scope(&plan, &topology, &equilibrium, &observables)
        .expect_err("a periodic magnetic pair must carry the same equilibrium state at k=0");
    assert!(error
        .message
        .contains("requires periodic equilibrium across pair"));
}

#[test]
fn shared_domain_modal_scope_rejects_uncertified_local_tangent_terms() {
    let plan = minimal_native_modal_plan();
    let topology = MeshTopology::from_ir(&plan.mesh).expect("minimal FEM mesh is valid");
    let observables = scope_observables(plan.mesh.nodes.len(), 0.0);

    let mut axes_with_zero_anisotropy = plan.clone();
    axes_with_zero_anisotropy.material.uniaxial_anisotropy = Some(0.0);
    axes_with_zero_anisotropy.material.uniaxial_anisotropy_k2 = Some(0.0);
    axes_with_zero_anisotropy.material.anisotropy_axis = Some([0.0, 0.0, 1.0]);
    axes_with_zero_anisotropy.material.cubic_anisotropy_kc1 = Some(0.0);
    axes_with_zero_anisotropy.material.cubic_anisotropy_kc2 = Some(0.0);
    axes_with_zero_anisotropy.material.cubic_anisotropy_kc3 = Some(0.0);
    axes_with_zero_anisotropy.material.cubic_anisotropy_axis1 = Some([1.0, 0.0, 0.0]);
    axes_with_zero_anisotropy.material.cubic_anisotropy_axis2 = Some([0.0, 1.0, 0.0]);
    let zero_field = vec![0.0; plan.mesh.nodes.len()];
    axes_with_zero_anisotropy.material.ku_field = Some(zero_field.clone());
    axes_with_zero_anisotropy.material.ku2_field = Some(zero_field.clone());
    axes_with_zero_anisotropy.material.kc1_field = Some(zero_field.clone());
    axes_with_zero_anisotropy.material.kc2_field = Some(zero_field.clone());
    axes_with_zero_anisotropy.material.kc3_field = Some(zero_field);
    validate_shared_domain_modal_scope(
        &axes_with_zero_anisotropy,
        &topology,
        &plan.equilibrium_magnetization,
        &observables,
    )
    .expect("anisotropy axes with exactly zero coefficients must remain in scope");

    // C-2: All finite scalar and nodal anisotropy/DMI terms are now admitted;
    // malformed lengths and non-finite coefficients must still fail closed.
    let mut active_scalar_anisotropy = plan.clone();
    active_scalar_anisotropy.material.uniaxial_anisotropy = Some(1.0e5);
    active_scalar_anisotropy.material.uniaxial_anisotropy_k2 = Some(1.0e4);
    active_scalar_anisotropy.material.cubic_anisotropy_kc1 = Some(2.0e4);
    active_scalar_anisotropy.interfacial_dmi = Some(1.5e-3);
    validate_shared_domain_modal_scope(
        &active_scalar_anisotropy,
        &topology,
        &plan.equilibrium_magnetization,
        &observables,
    )
    .expect("C-2: finite anisotropy and DMI terms are admitted in shared-domain modal scope");

    let mut bad_nodal_len = plan.clone();
    bad_nodal_len.material.ku_field = Some(vec![1.0; 1]);
    let error = validate_shared_domain_modal_scope(
        &bad_nodal_len,
        &topology,
        &plan.equilibrium_magnetization,
        &observables,
    )
    .expect_err("mismatched nodal ku_field length must be rejected");
    assert!(error.message.contains("invalid nodal field"));

    let mut nonfinite_dmi = plan.clone();
    nonfinite_dmi.bulk_dmi = Some(f64::INFINITY);
    let error = validate_shared_domain_modal_scope(
        &nonfinite_dmi,
        &topology,
        &plan.equilibrium_magnetization,
        &observables,
    )
    .expect_err("non-finite bulk DMI must be rejected");
    assert!(error.message.contains("requires finite"));
}

#[test]
fn bdmm_magnetic_floquet_window_uses_the_same_policy_at_gamma_and_nonzero_k() {
    let mut plan = minimal_native_modal_plan();
    add_x_floquet_pair_to_plan(&mut plan);
    plan.operator.kind = fullmag_ir::EigenOperatorIR::Bdmm(Default::default());
    plan.operator.include_demag = false;
    plan.enable_demag = false;
    plan.magnetostatic_bc = fullmag_ir::MagnetostaticBoundaryConditionIR::Open;
    plan.damping_policy = fullmag_ir::EigenDampingPolicyIR::Ignore;
    plan.target = fullmag_ir::EigenTargetIR::FrequencyWindow {
        frequency_min_hz: 1.0e9,
        frequency_max_hz: 4.5e9,
    };
    let cpu = native_fem::NativeModalExecutionTarget::ProductionCpu;
    for k in [-1.0e6, 0.0, 1.0e6] {
        plan.k_sampling = Some(KSamplingIR::Single { k_vector: [k, 0., 0.] });
        assert_eq!(native_modal_window_completeness_policy(&plan, cpu, false), 0);
        assert_eq!(native_modal_window_completeness_policy(&plan, cpu, true), 1);
    }
    plan.operator.kind = fullmag_ir::EigenOperatorIR::Full2x2;
    assert_eq!(native_modal_window_completeness_policy(&plan, cpu, false), 1);
}

#[test]
fn native_modal_window_completeness_policy_for_shared_domain_floquet() {
    let mut floquet = bounded_floquet_dynamic_demag_execution_plan();
    floquet.count = 1;
    assert_eq!(
        native_modal_window_completeness_policy(
            &floquet,
            native_fem::NativeModalExecutionTarget::ProductionCpu,
            true,
        ),
        0,
        "the shared-domain sparse CPU Floquet window has no independent count certificate"
    );
    assert_eq!(
        native_modal_window_completeness_policy(
            &floquet,
            native_fem::NativeModalExecutionTarget::ProductionCpu,
            false,
        ),
        1,
        "without the shared-domain operator, retain certified-count admission"
    );
    assert_eq!(
        native_modal_window_completeness_policy(
            &floquet,
            native_fem::NativeModalExecutionTarget::ProductionGpu,
            true,
        ),
        1,
        "the CPU sparse policy must not change GPU behavior"
    );

    let mut zero_k_floquet = floquet.clone();
    zero_k_floquet.k_sampling = Some(KSamplingIR::Single {
        k_vector: [0.0, 0.0, 0.0],
    });
    assert_eq!(
        native_modal_window_completeness_policy(
            &zero_k_floquet,
            native_fem::NativeModalExecutionTarget::ProductionCpu,
            true,
        ),
        1,
        "zero k on the otherwise identical Floquet plan retains certified-count policy"
    );

    let mut nearest = floquet.clone();
    nearest.target = fullmag_ir::EigenTargetIR::Nearest {
        frequency_hz: 2.0e9,
    };
    assert_eq!(
        native_modal_window_completeness_policy(
            &nearest,
            native_fem::NativeModalExecutionTarget::ProductionCpu,
            true,
        ),
        1,
        "nearest-frequency selection does not request a window count policy"
    );

    let gamma = bounded_k0_execution_plan();
    assert_eq!(
        native_modal_window_completeness_policy(
            &gamma,
            native_fem::NativeModalExecutionTarget::ProductionCpu,
            true,
        ),
        1,
        "Gamma/K0 retains its existing certified-count policy"
    );

    let mut single_precision = floquet;
    single_precision.precision = fullmag_ir::ExecutionPrecision::Single;
    assert_eq!(
        native_modal_window_completeness_policy(
            &single_precision,
            native_fem::NativeModalExecutionTarget::ProductionCpu,
            true,
        ),
        1,
        "the narrow best-effort policy applies only to the FP64 production adapter"
    );
}

#[test]
fn shared_domain_floquet_uniform_ku1_is_limited_to_cpu_nonzero_and_normalized_gamma() {
    const KU1_J_PER_M3: f64 = 161_950.0;
    const MS_A_PER_M: f64 = 521_000.0;

    let mut plan = bounded_floquet_dynamic_demag_execution_plan();
    plan.magnetostatic_bc = fullmag_ir::MagnetostaticBoundaryConditionIR::FloquetAirbox;
    plan.material.saturation_magnetisation = MS_A_PER_M;
    plan.material.exchange_stiffness = 15.0e-12;
    plan.material.uniaxial_anisotropy = Some(KU1_J_PER_M3);
    plan.material.anisotropy_axis = Some([0.0, 0.0, 1.0]);
    plan.k_sampling = Some(KSamplingIR::Path {
        points: vec![
            KPointIR { label: Some("Γ".to_string()), k_vector: [0.0, 0.0, 0.0] },
            KPointIR { label: Some("+k".to_string()), k_vector: [60.0e6, 0.0, 0.0] },
            KPointIR { label: Some("-k".to_string()), k_vector: [-60.0e6, 0.0, 0.0] },
        ],
        samples_per_segment: vec![2, 2],
        closed: false,
    });
    assert!(native_cpu_modal_window_has_floquet_dynamic_demag_path(&plan));

    let topology = MeshTopology::from_ir(&plan.mesh).expect("periodic shared-domain mesh is valid");
    let observables = scope_observables(plan.mesh.nodes.len(), 0.0);
    validate_shared_domain_modal_scope(
        &plan,
        &topology,
        &plan.equilibrium_magnetization,
        &observables,
    )
    .expect("uniform Ku1 with uniform Ms is admitted on the CPU signed Floquet path");

    let gamma = crate::eigen::KSampleDescriptor {
        sample_index: 0,
        label: Some("Γ".to_string()),
        segment_index: Some(0),
        path_s: 0.0,
        t_in_segment: 0.0,
        k_vector: [0.0, 0.0, 0.0],
    };
    let gamma_plan = super::eigen_path::test_support::eigen_path_single_k_point_plan(
        &plan,
        &gamma,
        false,
        None,
    )
    .expect("the signed path Γ point normalizes to the shared-domain K0 lane");
    assert_eq!(gamma_plan.spin_wave_bc.kind(), SpinWaveBoundaryKindIR::Periodic);
    assert_eq!(
        gamma_plan.magnetostatic_bc,
        fullmag_ir::MagnetostaticBoundaryConditionIR::FloquetAirbox,
        "the path origin marker distinguishes normalized Floquet Γ from ordinary periodic K0"
    );
    assert_eq!(gamma_plan.material.uniaxial_anisotropy, Some(KU1_J_PER_M3));
    assert_eq!(gamma_plan.equilibrium, plan.equilibrium);
    assert!(native_shared_domain_cpu_modal_supported(&gamma_plan));
    assert_eq!(
        native_modal_window_completeness_policy(
            &gamma_plan,
            native_fem::NativeModalExecutionTarget::ProductionCpu,
            true,
        ),
        1,
        "the Γ sample normalized from this signed path retains certified-count policy"
    );
    validate_shared_domain_modal_scope(
        &gamma_plan,
        &topology,
        &gamma_plan.equilibrium_magnetization,
        &observables,
    )
    .expect("normalized Γ preserves uniform Ku1 on the CPU periodic-airbox lane");

    let mut ordinary_k0 = bounded_k0_execution_plan();
    ordinary_k0.magnetostatic_bc = fullmag_ir::MagnetostaticBoundaryConditionIR::PeriodicAirboxK0;
    ordinary_k0.material.uniaxial_anisotropy = Some(KU1_J_PER_M3);
    ordinary_k0.material.anisotropy_axis = Some([0.0, 0.0, 1.0]);
    validate_shared_domain_modal_scope(
        &ordinary_k0,
        &topology,
        &ordinary_k0.equilibrium_magnetization,
        &observables,
    )
    .expect("C-2: standalone periodic-airbox K0 now admits uniform Ku1");

    let mut open_k0 = bounded_open_airbox_k0_execution_plan();
    open_k0.material.uniaxial_anisotropy = Some(KU1_J_PER_M3);
    open_k0.material.anisotropy_axis = Some([0.0, 0.0, 1.0]);
    let open_topology = MeshTopology::from_ir(&open_k0.mesh).expect("open airbox mesh is valid");
    let open_observables = scope_observables(open_k0.mesh.nodes.len(), 0.0);
    validate_shared_domain_modal_scope(
        &open_k0,
        &open_topology,
        &open_k0.equilibrium_magnetization,
        &open_observables,
    )
    .expect("C-2: open_airbox_k0 now admits uniform Ku1");

    for (name, mutate) in [("Ku2", 0), ("cubic", 1), ("nodal Ku1", 2), ("nodal Ms", 3)] {
        let mut unsupported = plan.clone();
        match mutate {
            0 => unsupported.material.uniaxial_anisotropy_k2 = Some(1.0),
            1 => unsupported.material.cubic_anisotropy_kc1 = Some(1.0),
            2 => unsupported.material.ku_field = Some(vec![KU1_J_PER_M3; unsupported.mesh.nodes.len()]),
            _ => unsupported.material.ms_field = Some(vec![MS_A_PER_M; unsupported.mesh.nodes.len()]),
        }
        validate_shared_domain_modal_scope(
            &unsupported,
            &topology,
            &unsupported.equilibrium_magnetization,
            &observables,
        )
        .unwrap_or_else(|err| panic!("C-2: {name} must now be admitted: {}", err.message));
    }

    let mut gpu = bounded_floquet_gpu_execution_plan();
    gpu.material.uniaxial_anisotropy = Some(KU1_J_PER_M3);
    gpu.material.anisotropy_axis = Some([0.0, 0.0, 1.0]);
    assert!(
        native_gpu_modal_window_has_floquet_dynamic_demag_path(&gpu),
        "C-2/O-2: scalar Ku1 is now admitted on GPU Floquet as well"
    );
}

#[test]
fn shared_domain_floquet_ku1_payload_preserves_static_and_dynamic_terms() {
    const KU1_J_PER_M3: f64 = 161_950.0;
    const MS_A_PER_M: f64 = 521_000.0;

    let mut plan = bounded_floquet_dynamic_demag_execution_plan();
    plan.magnetostatic_bc = fullmag_ir::MagnetostaticBoundaryConditionIR::FloquetAirbox;
    plan.material.saturation_magnetisation = MS_A_PER_M;
    plan.material.exchange_stiffness = 15.0e-12;
    plan.material.uniaxial_anisotropy = Some(KU1_J_PER_M3);
    plan.material.anisotropy_axis = Some([0.0, 0.0, 1.0]);
    plan.k_sampling = Some(KSamplingIR::Path {
        points: vec![
            KPointIR { label: Some("Γ".to_string()), k_vector: [0.0, 0.0, 0.0] },
            KPointIR { label: Some("+k".to_string()), k_vector: [60.0e6, 0.0, 0.0] },
            KPointIR { label: Some("-k".to_string()), k_vector: [-60.0e6, 0.0, 0.0] },
        ],
        samples_per_segment: vec![2, 2],
        closed: false,
    });
    let fixture = exact_producer_fixture_for_plan(plan.clone());
    let handoff = verified_exact_handoff_from_fixture(
        &fixture,
        fixture.producer_provenance.clone(),
        fixture.exact_artifacts.clone(),
    )
    .expect("a Ku1-bearing relax fixture must produce a certified handoff");
    let topology = MeshTopology::from_ir(&plan.mesh).expect("periodic shared-domain mesh is valid");
    let (ku1, axis) = crate::fem::equilibrium_identity::constant_uniaxial_descriptor(&plan.material)
        .expect("uniform Ku1 descriptor is valid")
        .expect("nonzero Ku1 must materialize");
    let material = MaterialParameters::new(
        plan.material.saturation_magnetisation,
        plan.material.exchange_stiffness,
        plan.material.damping,
    )
    .expect("CoFeB material is valid");
    let dynamics = LlgConfig::new(plan.gyromagnetic_ratio, TimeIntegrator::RK23)
        .expect("LLG dynamics are valid");
    let problem = FemLlgProblem::with_terms(
        topology.clone(),
        material,
        dynamics,
        EffectiveFieldTerms {
            uniaxial_anisotropy: Some(fullmag_engine::UniaxialAnisotropyConfig {
                ku1,
                ku2: 0.0,
                axis,
            }),
            ..EffectiveFieldTerms::default()
        },
    );
    let equilibrium = handoff.equilibrium_magnetization.clone();
    let state = problem.new_state(equilibrium.clone()).expect("certified m0 shape is valid");
    let observables = problem.observe(&state).expect("static anisotropy observables are valid");
    let epsilon = 0.1_f64;
    let tilted = vec![[(1.0 - epsilon * epsilon).sqrt(), 0.0, epsilon]; topology.n_nodes];
    let tilted_state = problem.new_state(tilted).expect("tilted state is normalized");
    let tilted_observables = problem
        .observe(&tilted_state)
        .expect("tilted anisotropy observables are valid");
    let magnetic_volume = topology.magnetic_node_volumes.iter().sum::<f64>();
    let expected_anisotropy_energy = -KU1_J_PER_M3 * epsilon * epsilon * magnetic_volume;
    assert!(
        (tilted_observables.anisotropy_energy_joules - expected_anisotropy_energy).abs()
            <= expected_anisotropy_energy.abs() * 1.0e-10 + 1.0e-30,
        "the static Ku1 energy curvature must remain present"
    );

    let positive_k = crate::eigen::KSampleDescriptor {
        sample_index: 1,
        label: Some("+k".to_string()),
        segment_index: Some(0),
        path_s: 0.5,
        t_in_segment: 0.5,
        k_vector: [60.0e6, 0.0, 0.0],
    };
    let positive_plan = super::eigen_path::test_support::eigen_path_single_k_point_plan(
        &plan,
        &positive_k,
        false,
        None,
    )
    .expect("signed +k sample preserves the Floquet CPU route");
    let linearization = build_shared_domain_linearization_state(
        &positive_plan,
        &topology,
        &problem,
        None,
        Some(&handoff),
        &equilibrium,
        &observables,
    )
    .expect("certified equilibrium linearization keeps the static Ku1 term");
    let nonzero_payload = build_native_shared_domain_modal_problem(
        &positive_plan,
        &topology,
        &equilibrium,
        &observables,
        Some(&linearization),
        0,
    )
    .expect("uniform Ku1 is passed into the CPU Floquet native descriptor");
    let expected_hk = 2.0 * (KU1_J_PER_M3 / (MU0 * MS_A_PER_M));
    assert_eq!(
        nonzero_payload.term_presence_mask & MODAL_LINEARIZATION_TERM_ANISOTROPY,
        MODAL_LINEARIZATION_TERM_ANISOTROPY
    );
    assert_eq!(nonzero_payload.uniaxial_axis_xyz.len(), 3 * topology.n_nodes);
    assert!(nonzero_payload
        .uniaxial_axis_xyz
        .chunks_exact(3)
        .all(|axis| axis == [0.0, 0.0, 1.0]));
    assert_eq!(nonzero_payload.uniaxial_anisotropy_field_a_per_m, vec![expected_hk]);
    assert!(nonzero_payload.anisotropy_term_digest.is_some());

    let gamma = crate::eigen::KSampleDescriptor {
        sample_index: 0,
        label: Some("Γ".to_string()),
        segment_index: Some(0),
        path_s: 0.0,
        t_in_segment: 0.0,
        k_vector: [0.0, 0.0, 0.0],
    };
    let gamma_plan = super::eigen_path::test_support::eigen_path_single_k_point_plan(
        &plan,
        &gamma,
        false,
        None,
    )
    .expect("signed-path Γ normalizes without dropping Ku1");
    let gamma_linearization = build_shared_domain_linearization_state(
        &gamma_plan,
        &topology,
        &problem,
        None,
        Some(&handoff),
        &equilibrium,
        &observables,
    )
    .expect("the same certified static Ku1 state is used at normalized Γ");
    let gamma_payload = build_native_shared_domain_modal_problem(
        &gamma_plan,
        &topology,
        &equilibrium,
        &observables,
        Some(&gamma_linearization),
        0,
    )
    .expect("normalized Γ uses the existing CPU periodic-airbox K0 descriptor");
    assert_eq!(gamma_payload.uniaxial_axis_xyz, nonzero_payload.uniaxial_axis_xyz);
    assert_eq!(
        gamma_payload.uniaxial_anisotropy_field_a_per_m,
        nonzero_payload.uniaxial_anisotropy_field_a_per_m
    );
    assert_eq!(gamma_payload.anisotropy_term_digest, nonzero_payload.anisotropy_term_digest);
}

#[test]
fn native_cpu_modal_window_accepts_k0_periodic_airbox_with_v6_producer() {
    let mut plan = minimal_native_modal_plan();
    plan.operator.kind = fullmag_ir::EigenOperatorIR::Full2x2;
    plan.damping_policy = EigenDampingPolicyIR::Ignore;
    plan.operator.include_demag = true;
    plan.enable_demag = true;
    add_minimal_shared_domain_periodic_airbox(&mut plan);
    plan.k0_kittel_validation = Some(fullmag_ir::FemEigenK0KittelValidationIR {
        kind: "k0_kittel_field_sweep".to_string(),
        case_id: Some("K0-3".to_string()),
        demag_kind: Some("periodic_airbox_k0".to_string()),
        model: "thin_film_in_plane".to_string(),
        field_units: "A_per_m".to_string(),
        relative_tolerance: 0.05,
        material: fullmag_ir::FemEigenK0KittelValidationMaterialIR {
            effective_magnetisation: Some(800_000.0),
        },
        samples: vec![fullmag_ir::FemEigenK0KittelValidationSampleIR {
            sample_index: 0,
            bias_field: [20.0e-3 / crate::MU0, 0.0, 0.0],
        }],
    });

    assert!(native_cpu_modal_window_enabled(&plan));
    assert_eq!(native_cpu_modal_window_rejection_reason(&plan), None);
}

#[test]
fn native_cpu_modal_window_does_not_require_kittel_validation_metadata() {
    let mut plan = minimal_native_modal_plan();
    plan.operator.kind = fullmag_ir::EigenOperatorIR::Full2x2;
    plan.operator.include_demag = true;
    plan.enable_demag = true;
    plan.damping_policy = EigenDampingPolicyIR::Ignore;
    plan.target = fullmag_ir::EigenTargetIR::Nearest {
        frequency_hz: 2.0e9,
    };
    add_minimal_shared_domain_periodic_airbox(&mut plan);
    plan.k_sampling = Some(KSamplingIR::Single {
        k_vector: [0.0, 0.0, 0.0],
    });

    assert!(
        plan.k0_kittel_validation.is_none(),
        "this routing test must not carry an analytical Kittel validator"
    );
    assert!(native_cpu_modal_window_enabled(&plan));
    assert_eq!(native_cpu_modal_window_rejection_reason(&plan), None);
}

#[test]
fn native_gpu_k0_modal_selection_does_not_require_kittel_validation_metadata() {
    let mut plan = minimal_native_modal_plan();
    plan.operator.kind = fullmag_ir::EigenOperatorIR::Full2x2;
    plan.operator.include_demag = false;
    plan.enable_demag = false;
    plan.damping_policy = EigenDampingPolicyIR::Ignore;
    plan.k_sampling = Some(KSamplingIR::Single {
        k_vector: [0.0, 0.0, 0.0],
    });

    assert!(plan.k0_kittel_validation.is_none());
    assert!(
        native_gpu_k0_kittel_modal_supported(&plan),
        "physical no-demag K0 GPU selection must not depend on analytical validation metadata"
    );
}

#[test]
fn native_gpu_k0_modal_selection_rejects_nonzero_k_without_kittel_oracle() {
    let mut plan = minimal_native_modal_plan();
    plan.operator.kind = fullmag_ir::EigenOperatorIR::Full2x2;
    plan.operator.include_demag = false;
    plan.enable_demag = false;
    plan.damping_policy = EigenDampingPolicyIR::Ignore;
    plan.k_sampling = Some(KSamplingIR::Single {
        k_vector: [1.0e6, 0.0, 0.0],
    });

    assert!(!native_gpu_k0_kittel_modal_supported(&plan));
}

#[test]
fn shared_domain_payload_omits_zero_anisotropy_after_certified_linearization() {
    let mut axes_only = eight_magnetic_node_periodic_airbox_modal_plan();
    axes_only.material.anisotropy_axis = Some([0.0, 0.0, 1.0]);

    let mut zero_ku_with_nodal_ms = eight_magnetic_node_periodic_airbox_modal_plan();
    zero_ku_with_nodal_ms.material.uniaxial_anisotropy = Some(0.0);
    zero_ku_with_nodal_ms.material.anisotropy_axis = Some([0.0, 0.0, 1.0]);
    zero_ku_with_nodal_ms.material.uniaxial_anisotropy_k2 = Some(0.0);
    zero_ku_with_nodal_ms.material.cubic_anisotropy_kc1 = Some(0.0);
    zero_ku_with_nodal_ms.material.cubic_anisotropy_kc2 = Some(0.0);
    zero_ku_with_nodal_ms.material.cubic_anisotropy_kc3 = Some(0.0);
    zero_ku_with_nodal_ms.material.cubic_anisotropy_axis1 = Some([1.0, 0.0, 0.0]);
    zero_ku_with_nodal_ms.material.cubic_anisotropy_axis2 = Some([0.0, 1.0, 0.0]);
    let zero_field = vec![0.0; zero_ku_with_nodal_ms.mesh.nodes.len()];
    zero_ku_with_nodal_ms.material.ku_field = Some(zero_field.clone());
    zero_ku_with_nodal_ms.material.ku2_field = Some(zero_field.clone());
    zero_ku_with_nodal_ms.material.kc1_field = Some(zero_field.clone());
    zero_ku_with_nodal_ms.material.kc2_field = Some(zero_field.clone());
    zero_ku_with_nodal_ms.material.kc3_field = Some(zero_field);
    zero_ku_with_nodal_ms.material.ms_field =
        Some(vec![800_000.0; zero_ku_with_nodal_ms.mesh.nodes.len()]);

    let mut uniform_zero_ku = eight_magnetic_node_periodic_airbox_modal_plan();
    uniform_zero_ku.material.uniaxial_anisotropy = Some(0.0);
    uniform_zero_ku.material.anisotropy_axis = Some([0.0, 0.0, 1.0]);

    let mut uniform_zero_ku_with_zero_axis = eight_magnetic_node_periodic_airbox_modal_plan();
    uniform_zero_ku_with_zero_axis.material.uniaxial_anisotropy = Some(0.0);
    uniform_zero_ku_with_zero_axis.material.anisotropy_axis = Some([0.0; 3]);

    for (case, plan) in [
        ("axis without Ku", axes_only),
        ("zero Ku with nodal Ms", zero_ku_with_nodal_ms),
        ("uniform-Ms zero Ku with axis", uniform_zero_ku),
        (
            "uniform-Ms zero Ku with zero axis",
            uniform_zero_ku_with_zero_axis,
        ),
    ] {
        let topology = MeshTopology::from_ir(&plan.mesh).expect("periodic airbox mesh is valid");
        assert_eq!(
            topology
                .magnetic_node_volumes
                .iter()
                .filter(|volume| **volume > 0.0)
                .count(),
            8,
            "the shared fixture contains eight magnetic nodes"
        );
        assert_eq!(
            topology.n_nodes, 16,
            "the fixture includes eight airbox nodes"
        );

        let descriptor =
            crate::fem::equilibrium_identity::constant_uniaxial_descriptor(&plan.material)
                .expect("zero or absent Ku must remain valid in identity materialization");
        assert_eq!(
            descriptor.is_some(),
            case == "uniform-Ms zero Ku with axis",
            "only explicit zero Ku with uniform Ms and a valid axis keeps the historical descriptor"
        );

        let fixture = exact_producer_fixture_for_plan(plan.clone());
        let handoff = verified_exact_handoff_from_fixture(
            &fixture,
            fixture.producer_provenance.clone(),
            fixture.exact_artifacts.clone(),
        )
        .expect("the standard exact producer helper must create a verified handoff");
        let material = MaterialParameters::new(
            plan.material.saturation_magnetisation,
            plan.material.exchange_stiffness,
            plan.material.damping,
        )
        .expect("fixture material is valid");
        let dynamics = LlgConfig::new(plan.gyromagnetic_ratio, TimeIntegrator::RK23)
            .expect("fixture dynamics are valid");
        let problem = FemLlgProblem::with_terms(
            topology.clone(),
            material,
            dynamics,
            EffectiveFieldTerms {
                exchange: plan.enable_exchange,
                ..EffectiveFieldTerms::default()
            },
        );
        let state = problem
            .new_state(handoff.equilibrium_magnetization.clone())
            .expect("certified equilibrium has the expected shape");
        let observables = problem
            .observe(&state)
            .expect("fixture equilibrium observables must be available");
        let linearization = build_shared_domain_linearization_state(
            &plan,
            &topology,
            &problem,
            None,
            Some(&handoff),
            &handoff.equilibrium_magnetization,
            &observables,
        )
        .expect("the accepted handoff must produce a shared-domain linearization state");
        let payload = build_native_shared_domain_modal_problem(
            &plan,
            &topology,
            &handoff.equilibrium_magnetization,
            &observables,
            Some(&linearization),
            0,
        )
        .expect("zero anisotropy must be admitted by the native payload builder");

        assert!(payload.uniaxial_axis_xyz.is_empty(), "{case}");
        assert!(
            payload.uniaxial_anisotropy_field_a_per_m.is_empty(),
            "{case}"
        );
        assert!(payload.anisotropy_term_digest.is_none(), "{case}");
        assert_eq!(
            payload.term_presence_mask & MODAL_LINEARIZATION_TERM_ANISOTROPY,
            0,
            "zero anisotropy must not advertise an active native tangent term ({case})"
        );

        if case == "uniform-Ms zero Ku with axis" {
            let expected_signature =
                crate::fem::equilibrium_identity::equilibrium_material_signature(&plan.material)
                    .expect("historical Ku=0 V2 signature");
            assert_eq!(
                linearization.equilibrium_artifact["material_signature"].as_str(),
                Some(expected_signature.as_str()),
                "the uniform-Ms zero-Ku consumer must keep the historical V2 identity"
            );
        }
    }
}

#[test]
fn shared_domain_builder_rejects_missing_accepted_linearization_state() {
    let mut plan = minimal_native_modal_plan();
    plan.operator.kind = fullmag_ir::EigenOperatorIR::Full2x2;
    plan.operator.include_demag = true;
    plan.enable_demag = true;
    plan.damping_policy = EigenDampingPolicyIR::Ignore;
    plan.target = fullmag_ir::EigenTargetIR::Nearest {
        frequency_hz: 2.0e9,
    };
    plan.spin_wave_bc = SpinWaveBoundaryConditionIR::Config(fullmag_ir::SpinWaveBoundaryConfigIR {
        kind: SpinWaveBoundaryKindIR::Periodic,
        boundary_pair_id: None,
        pair_ids: vec!["magnetic".to_string(), "airbox".to_string()],
        phase_convention: fullmag_ir::PhaseConventionIR::default(),
        surface_anisotropy_ks: None,
        surface_anisotropy_axis: None,
    });
    plan.mesh.nodes = vec![
        [0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, 0.0, 1.0],
        [1.0, 0.0, 0.0],
        [1.0, 1.0, 0.0],
        [1.0, 0.0, 1.0],
        [2.0, 0.0, 0.0],
        [2.0, 1.0, 0.0],
        [2.0, 0.0, 1.0],
        [3.0, 0.0, 0.0],
        [3.0, 1.0, 0.0],
        [3.0, 0.0, 1.0],
    ];
    plan.mesh.set_tet4_cells(vec![
        [0, 1, 2, 3],
        [3, 5, 4, 0],
        [6, 7, 8, 9],
        [9, 11, 10, 6],
    ]);
    plan.mesh.element_markers = vec![1, 1, 0, 0];
    plan.mesh
        .set_tri3_facets(vec![[0, 1, 2], [3, 5, 4], [6, 7, 8], [9, 11, 10]]);
    plan.mesh.boundary_markers = vec![10, 11, 20, 21];
    plan.equilibrium_magnetization = vec![[1.0, 0.0, 0.0]; 12];
    plan.material.ms_field = Some(vec![
        760_000.0, 770_000.0, 780_000.0, 760_000.0, 770_000.0, 780_000.0, 800_000.0, 810_000.0,
        820_000.0, 800_000.0, 810_000.0, 820_000.0,
    ]);
    plan.mesh.periodic_node_pairs = vec![
        fullmag_ir::MeshPeriodicNodePairIR {
            pair_id: "magnetic".to_string(),
            node_a: 0,
            node_b: 3,
        },
        fullmag_ir::MeshPeriodicNodePairIR {
            pair_id: "magnetic".to_string(),
            node_a: 1,
            node_b: 4,
        },
        fullmag_ir::MeshPeriodicNodePairIR {
            pair_id: "magnetic".to_string(),
            node_a: 2,
            node_b: 5,
        },
        fullmag_ir::MeshPeriodicNodePairIR {
            pair_id: "airbox".to_string(),
            node_a: 6,
            node_b: 9,
        },
        fullmag_ir::MeshPeriodicNodePairIR {
            pair_id: "airbox".to_string(),
            node_a: 7,
            node_b: 10,
        },
        fullmag_ir::MeshPeriodicNodePairIR {
            pair_id: "airbox".to_string(),
            node_a: 8,
            node_b: 11,
        },
    ];
    plan.mesh.periodic_boundary_pairs = vec![
        fullmag_ir::MeshPeriodicBoundaryPairIR {
            pair_id: "magnetic".to_string(),
            marker_a: 10,
            marker_b: 11,
            translation: Some([1.0, 0.0, 0.0]),
            source_marker: None,
            destination_marker: None,
            tolerance: None,
            axis_hint: None,
            orientation: None,
            pairing_policy: None,
        },
        fullmag_ir::MeshPeriodicBoundaryPairIR {
            pair_id: "airbox".to_string(),
            marker_a: 20,
            marker_b: 21,
            translation: Some([1.0, 0.0, 0.0]),
            source_marker: None,
            destination_marker: None,
            tolerance: None,
            axis_hint: None,
            orientation: None,
            pairing_policy: None,
        },
    ];
    plan.air_box_config = Some(fullmag_ir::AirBoxConfigIR {
        factor: 2.0,
        grading: 1.2,
        boundary_marker: 0,
        bc_kind: Some("pure_neumann".to_string()),
        robin_beta_mode: None,
        robin_beta_factor: None,
        shape: Some("bbox".to_string()),
        factor_source: Some("test".to_string()),
        boundary_marker_source: Some("test".to_string()),
    });

    let topology = MeshTopology::from_ir(&plan.mesh).expect("test mesh is valid");
    let reduction = build_reduction_map(&topology, &plan.spin_wave_bc, plan.k_sampling.as_ref())
        .expect("periodic reduction should be valid");
    assert!(
        reduction.active_nodes.len()
            < topology
                .magnetic_node_volumes
                .iter()
                .filter(|volume| **volume > 0.0)
                .count(),
        "the fixture must actually reduce a magnetic periodic class"
    );
    let bases = tangent_bases(&plan.equilibrium_magnetization);
    let observables = scope_observables(plan.mesh.nodes.len(), 0.0);
    let (reduced_stiffness, _) = assemble_full_2x2_operator_real(
        &plan,
        &topology,
        &reduction,
        &observables,
        &plan.equilibrium_magnetization,
        &bases,
    );
    assert_eq!(
        reduced_stiffness.nrows(),
        2 * reduction.active_nodes.len(),
        "the pre-existing modal operator is class-reduced and must not be sent as A_qq"
    );

    let rejection = build_native_shared_domain_modal_problem(
        &plan,
        &topology,
        &plan.equilibrium_magnetization,
        &observables,
        None,
        0,
    )
    .expect_err("shared-domain K0 must require an accepted linearization state");
    assert!(
        rejection
            .message
            .contains("requires an accepted linearization state"),
        "missing accepted state must fail closed before descriptor construction: {}",
        rejection.message
    );
}

#[test]
fn shared_domain_builder_rejects_implicit_region_markers_before_native_assembly() {
    let mut plan = minimal_native_modal_plan();
    plan.operator.kind = fullmag_ir::EigenOperatorIR::Full2x2;
    plan.operator.include_demag = true;
    plan.enable_demag = true;
    plan.damping_policy = EigenDampingPolicyIR::Ignore;
    plan.target = fullmag_ir::EigenTargetIR::Nearest {
        frequency_hz: 2.0e9,
    };
    add_minimal_shared_domain_periodic_airbox(&mut plan);
    plan.mesh.element_markers.fill(1);

    let topology = MeshTopology::from_ir(&plan.mesh).expect("test mesh is valid");
    let observables = scope_observables(plan.mesh.nodes.len(), 0.0);
    let rejection = build_native_shared_domain_modal_problem(
        &plan,
        &topology,
        &plan.equilibrium_magnetization,
        &observables,
        None,
        0,
    )
    .expect_err("shared-domain K0 must require explicit magnetic/airbox markers");
    assert!(
        rejection
            .message
            .contains("k0_poisson_airbox_requires_explicit_region_markers"),
        "implicit region markers must fail closed before native assembly: {}",
        rejection.message
    );
}

#[test]
fn native_gpu_shared_domain_requires_operator_demag_flag() {
    let mut plan = minimal_native_modal_plan();
    plan.operator.kind = fullmag_ir::EigenOperatorIR::Full2x2;
    plan.operator.include_demag = true;
    plan.enable_demag = true;
    plan.damping_policy = EigenDampingPolicyIR::Ignore;
    plan.target = fullmag_ir::EigenTargetIR::Nearest {
        frequency_hz: 2.0e9,
    };
    add_minimal_shared_domain_periodic_airbox(&mut plan);

    assert!(native_gpu_shared_domain_modal_supported(&plan));
    plan.operator.include_demag = false;
    assert!(!native_gpu_shared_domain_modal_supported(&plan));
}

#[test]
fn native_gpu_shared_domain_admits_only_double_open_airbox_k0_without_seams() {
    let mut plan = bounded_open_airbox_k0_execution_plan();
    assert!(open_airbox_k0_modal_requested(&plan));
    assert!(native_shared_domain_magnetic_assembly_available(&plan));
    assert!(native_gpu_shared_domain_modal_supported(&plan));

    plan.precision = fullmag_ir::ExecutionPrecision::Single;
    assert!(!native_gpu_shared_domain_modal_supported(&plan));

    let mut periodic_seam = bounded_open_airbox_k0_execution_plan();
    periodic_seam
        .mesh
        .periodic_node_pairs
        .push(fullmag_ir::MeshPeriodicNodePairIR {
            pair_id: "unexpected".to_string(),
            node_a: 0,
            node_b: 1,
        });
    assert!(!native_gpu_shared_domain_modal_supported(&periodic_seam));
}

#[test]
fn open_and_periodic_native_artifacts_keep_distinct_capability_identity() {
    assert_eq!(
        super::eigen_native_artifacts::native_shared_domain_k0_artifact_capability(
            Some("open_airbox_k0")
        ),
        Some("open_airbox_k0")
    );
    assert_eq!(
        super::eigen_native_artifacts::native_shared_domain_k0_artifact_capability(
            Some("periodic_airbox_k0")
        ),
        Some("k0_periodic_airbox")
    );
    assert_eq!(
        super::eigen_native_artifacts::native_shared_domain_k0_artifact_capability(None),
        None
    );
}

#[test]
fn native_gpu_shared_domain_rejects_nonfinite_target_frequency() {
    let mut plan = minimal_native_modal_plan();
    plan.operator.kind = fullmag_ir::EigenOperatorIR::Full2x2;
    plan.operator.include_demag = true;
    plan.enable_demag = true;
    plan.damping_policy = EigenDampingPolicyIR::Ignore;
    plan.target = fullmag_ir::EigenTargetIR::FrequencyWindow {
        frequency_min_hz: 1.0e9,
        frequency_max_hz: f64::INFINITY,
    };
    add_minimal_shared_domain_periodic_airbox(&mut plan);

    assert!(!native_gpu_shared_domain_modal_supported(&plan));
}

#[test]
fn shared_domain_k0_v6_producer_unlocks_native_magnetic_gate() {
    let mut plan = minimal_native_modal_plan();
    add_minimal_shared_domain_periodic_airbox(&mut plan);
    assert!(native_shared_domain_magnetic_assembly_available(&plan));

    let mut stale_part = plan.clone();
    stale_part.mesh_parts[0].id = "part:stale".to_string();
    assert!(!native_shared_domain_magnetic_assembly_available(
        &stale_part
    ));

    let mut stale_certificate_input = plan;
    stale_certificate_input.mesh.periodic_node_pairs.pop();
    assert!(!native_shared_domain_magnetic_assembly_available(
        &stale_certificate_input
    ));
}

#[test]
fn shared_domain_k0_diagnostics_do_not_publish_stale_producer_rejection() {
    let mut plan = minimal_native_modal_plan();
    plan.operator.kind = fullmag_ir::EigenOperatorIR::Full2x2;
    plan.operator.include_demag = true;
    plan.enable_demag = true;
    plan.damping_policy = EigenDampingPolicyIR::Ignore;
    plan.target = fullmag_ir::EigenTargetIR::Nearest {
        frequency_hz: 2.0e9,
    };
    add_minimal_shared_domain_periodic_airbox(&mut plan);

    let diagnostics = modal_solver_diagnostics_json(&plan, "cpu_full_2x2_phase_reduced", 1);
    assert!(diagnostics.get("production_cpu_rejection_reason").is_none());
    assert!(diagnostics.get("runtime_capability_status").is_none());
    assert!(diagnostics.get("runtime_capability_reason").is_none());
}

#[test]
fn zero_k_path_is_gamma_for_shared_domain_modal_dispatch() {
    let zero_path = KSamplingIR::Path {
        points: vec![
            fullmag_ir::KPointIR::gamma(),
            fullmag_ir::KPointIR {
                label: Some("same-gamma".to_string()),
                k_vector: [0.0, -0.0, 0.0],
            },
        ],
        samples_per_segment: vec![1],
        closed: false,
    };
    assert!(is_gamma_k_sampling(Some(&zero_path)));

    let nonzero_path = KSamplingIR::Path {
        points: vec![
            fullmag_ir::KPointIR::gamma(),
            fullmag_ir::KPointIR {
                label: Some("finite-k".to_string()),
                k_vector: [1.0, 0.0, 0.0],
            },
        ],
        samples_per_segment: vec![1],
        closed: false,
    };
    assert!(!is_gamma_k_sampling(Some(&nonzero_path)));
}

#[test]
fn pa_e4b_k0_kittel_builder_creates_full_coupled_poisson_airbox_payload() {
    let mut plan = minimal_native_modal_plan();
    plan.target = fullmag_ir::EigenTargetIR::Nearest {
        frequency_hz: 1.25e9,
    };
    plan.operator.kind = fullmag_ir::EigenOperatorIR::Full2x2;
    plan.damping_policy = EigenDampingPolicyIR::Ignore;
    plan.operator.include_demag = true;
    plan.enable_demag = true;
    plan.gyromagnetic_ratio = 2.211e5;
    plan.mesh.nodes = vec![
        [0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, 0.0, 1.0],
        [2.0, 0.0, 0.0],
        [3.0, 0.0, 0.0],
        [2.0, 1.0, 0.0],
        [2.0, 0.0, 1.0],
    ];
    plan.mesh.set_tet4_cells(vec![[0, 1, 2, 3], [4, 5, 6, 7]]);
    plan.mesh.element_markers = vec![1, 0];
    plan.mesh.periodic_node_pairs = vec![
        fullmag_ir::MeshPeriodicNodePairIR {
            pair_id: "x".to_string(),
            node_a: 0,
            node_b: 1,
        },
        fullmag_ir::MeshPeriodicNodePairIR {
            pair_id: "y".to_string(),
            node_a: 4,
            node_b: 5,
        },
    ];
    plan.air_box_config = Some(fullmag_ir::AirBoxConfigIR {
        factor: 2.0,
        grading: 1.2,
        boundary_marker: 99,
        bc_kind: Some("dirichlet".to_string()),
        robin_beta_mode: None,
        robin_beta_factor: None,
        shape: Some("bbox".to_string()),
        factor_source: Some("test".to_string()),
        boundary_marker_source: Some("test".to_string()),
    });
    plan.k0_kittel_validation = Some(fullmag_ir::FemEigenK0KittelValidationIR {
        kind: "k0_kittel_field_sweep".to_string(),
        case_id: Some("K0-3".to_string()),
        demag_kind: Some("periodic_airbox_k0".to_string()),
        model: "thin_film_in_plane".to_string(),
        field_units: "A_per_m".to_string(),
        relative_tolerance: 0.05,
        material: fullmag_ir::FemEigenK0KittelValidationMaterialIR {
            effective_magnetisation: Some(800_000.0),
        },
        samples: vec![fullmag_ir::FemEigenK0KittelValidationSampleIR {
            sample_index: 0,
            bias_field: [20.0e-3 / crate::MU0, 0.0, 0.0],
        }],
    });

    let payload = build_pa_e4b_k0_kittel_poisson_airbox_payload(&plan)
        .expect("PA-E4b builder should accept a K0-3 periodic-airbox plan")
        .expect("K0-3 periodic-airbox plan should produce a payload");
    let borrowed = payload.borrowed();

    assert_eq!(borrowed.q_dof_count, 2);
    assert_eq!(borrowed.phi_dof_count, 2);
    assert_eq!(
        borrowed.periodic_mesh_certificate_schema,
        "periodic_mesh_certificate.v6"
    );
    assert_eq!(borrowed.magnetic_pair_count, 1);
    assert_eq!(borrowed.airbox_pair_count, 1);
    assert_eq!(borrowed.phi_mean_weights, &[0.5, 0.5]);
    assert!(
        borrowed.a_qphi_csr.values.iter().any(|value| *value != 0.0),
        "PA-E4b payload must include nonzero magnetic feedback from phi"
    );
    assert!(
        borrowed.a_phiq_csr.values.iter().any(|value| *value != 0.0),
        "PA-E4b payload must include nonzero Poisson source from q"
    );
    assert_eq!(borrowed.target_frequency_hz, 1.25e9);
    assert_eq!(
        borrowed.expected_reference_frequency_hz, 0.0,
        "analytical Kittel reference must not enter the native solve request"
    );
}

#[test]
fn pa_e4b_k0_kittel_builder_scales_payload_dimensions_with_pair_maps() {
    let mut plan = minimal_native_modal_plan();
    plan.operator.kind = fullmag_ir::EigenOperatorIR::Full2x2;
    plan.damping_policy = EigenDampingPolicyIR::Ignore;
    plan.operator.include_demag = true;
    plan.enable_demag = true;
    plan.gyromagnetic_ratio = 2.211e5;
    plan.mesh.nodes = vec![
        [0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, 0.0, 1.0],
        [1.0, 1.0, 0.0],
        [1.0, 0.0, 1.0],
        [2.0, 0.0, 0.0],
        [3.0, 0.0, 0.0],
        [2.0, 1.0, 0.0],
        [2.0, 0.0, 1.0],
        [3.0, 1.0, 0.0],
        [3.0, 0.0, 1.0],
    ];
    plan.mesh.set_tet4_cells(vec![
        [0, 1, 2, 3],
        [1, 4, 2, 5],
        [6, 7, 8, 9],
        [7, 10, 8, 11],
    ]);
    plan.mesh.element_markers = vec![1, 1, 0, 0];
    plan.mesh.periodic_node_pairs = vec![
        fullmag_ir::MeshPeriodicNodePairIR {
            pair_id: "mx0".to_string(),
            node_a: 0,
            node_b: 1,
        },
        fullmag_ir::MeshPeriodicNodePairIR {
            pair_id: "mx1".to_string(),
            node_a: 2,
            node_b: 4,
        },
        fullmag_ir::MeshPeriodicNodePairIR {
            pair_id: "ax0".to_string(),
            node_a: 6,
            node_b: 7,
        },
        fullmag_ir::MeshPeriodicNodePairIR {
            pair_id: "ax1".to_string(),
            node_a: 8,
            node_b: 10,
        },
    ];
    plan.air_box_config = Some(fullmag_ir::AirBoxConfigIR {
        factor: 2.0,
        grading: 1.2,
        boundary_marker: 99,
        bc_kind: Some("dirichlet".to_string()),
        robin_beta_mode: None,
        robin_beta_factor: None,
        shape: Some("bbox".to_string()),
        factor_source: Some("test".to_string()),
        boundary_marker_source: Some("test".to_string()),
    });
    plan.k0_kittel_validation = Some(fullmag_ir::FemEigenK0KittelValidationIR {
        kind: "k0_kittel_field_sweep".to_string(),
        case_id: Some("K0-3".to_string()),
        demag_kind: Some("periodic_airbox_k0".to_string()),
        model: "thin_film_in_plane".to_string(),
        field_units: "A_per_m".to_string(),
        relative_tolerance: 0.05,
        material: fullmag_ir::FemEigenK0KittelValidationMaterialIR {
            effective_magnetisation: Some(800_000.0),
        },
        samples: vec![fullmag_ir::FemEigenK0KittelValidationSampleIR {
            sample_index: 0,
            bias_field: [20.0e-3 / crate::MU0, 0.0, 0.0],
        }],
    });

    let payload = build_pa_e4b_k0_kittel_poisson_airbox_payload(&plan)
        .expect("PA-E4b builder should accept a K0-3 periodic-airbox plan")
        .expect("K0-3 periodic-airbox plan should produce a payload");
    let borrowed = payload.borrowed();

    assert_eq!(borrowed.magnetic_pair_count, 2);
    assert_eq!(borrowed.airbox_pair_count, 2);
    assert_eq!(borrowed.q_dof_count, 4);
    assert_eq!(borrowed.phi_dof_count, 4);
    assert_eq!(borrowed.phi_mean_weights, &[0.25, 0.25, 0.25, 0.25]);
    assert_eq!(borrowed.a_qq_csr.row_count, borrowed.q_dof_count);
    assert_eq!(borrowed.a_qphi_csr.column_count, borrowed.phi_dof_count);
    assert_eq!(borrowed.a_phiq_csr.row_count, borrowed.phi_dof_count);
    assert_eq!(borrowed.a_phiphi_csr.row_count, borrowed.phi_dof_count);
}

#[test]
fn pa_e4b_k0_kittel_builder_weights_poisson_block_by_airbox_pair_geometry() {
    let mut plan = minimal_native_modal_plan();
    plan.operator.kind = fullmag_ir::EigenOperatorIR::Full2x2;
    plan.damping_policy = EigenDampingPolicyIR::Ignore;
    plan.operator.include_demag = true;
    plan.enable_demag = true;
    plan.gyromagnetic_ratio = 2.211e5;
    plan.mesh.nodes = vec![
        [0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, 0.0, 1.0],
        [2.0, 0.0, 0.0],
        [3.0, 0.0, 0.0],
        [2.0, 1.0, 0.0],
        [2.0, 0.0, 1.0],
    ];
    plan.mesh.set_tet4_cells(vec![[0, 1, 2, 3], [4, 5, 6, 7]]);
    plan.mesh.element_markers = vec![1, 0];
    plan.mesh.periodic_node_pairs = vec![
        fullmag_ir::MeshPeriodicNodePairIR {
            pair_id: "mx".to_string(),
            node_a: 0,
            node_b: 1,
        },
        fullmag_ir::MeshPeriodicNodePairIR {
            pair_id: "ax".to_string(),
            node_a: 4,
            node_b: 5,
        },
    ];
    plan.air_box_config = Some(fullmag_ir::AirBoxConfigIR {
        factor: 2.0,
        grading: 1.2,
        boundary_marker: 99,
        bc_kind: Some("dirichlet".to_string()),
        robin_beta_mode: None,
        robin_beta_factor: None,
        shape: Some("bbox".to_string()),
        factor_source: Some("test".to_string()),
        boundary_marker_source: Some("test".to_string()),
    });
    plan.k0_kittel_validation = Some(fullmag_ir::FemEigenK0KittelValidationIR {
        kind: "k0_kittel_field_sweep".to_string(),
        case_id: Some("K0-3".to_string()),
        demag_kind: Some("periodic_airbox_k0".to_string()),
        model: "thin_film_in_plane".to_string(),
        field_units: "A_per_m".to_string(),
        relative_tolerance: 0.05,
        material: fullmag_ir::FemEigenK0KittelValidationMaterialIR {
            effective_magnetisation: Some(800_000.0),
        },
        samples: vec![fullmag_ir::FemEigenK0KittelValidationSampleIR {
            sample_index: 0,
            bias_field: [20.0e-3 / crate::MU0, 0.0, 0.0],
        }],
    });

    let short_payload = build_pa_e4b_k0_kittel_poisson_airbox_payload(&plan)
        .expect("short airbox pair should be valid")
        .expect("short airbox pair should produce a payload");
    let short_values = short_payload.a_phiphi_csr.values.clone();

    plan.mesh.nodes[5] = [5.0, 0.0, 0.0];
    let long_payload = build_pa_e4b_k0_kittel_poisson_airbox_payload(&plan)
        .expect("long airbox pair should be valid")
        .expect("long airbox pair should produce a payload");

    assert_ne!(
        short_values, long_payload.a_phiphi_csr.values,
        "Poisson block weights must depend on airbox pair geometry, not only pair count"
    );
}

#[test]
fn pa_e4b_k0_kittel_builder_weights_phi_gauge_by_airbox_pair_geometry() {
    let mut plan = minimal_native_modal_plan();
    plan.operator.kind = fullmag_ir::EigenOperatorIR::Full2x2;
    plan.damping_policy = EigenDampingPolicyIR::Ignore;
    plan.operator.include_demag = true;
    plan.enable_demag = true;
    plan.gyromagnetic_ratio = 2.211e5;
    plan.mesh.nodes = vec![
        [0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, 0.0, 1.0],
        [1.0, 1.0, 0.0],
        [1.0, 0.0, 1.0],
        [2.0, 0.0, 0.0],
        [3.0, 0.0, 0.0],
        [2.0, 1.0, 0.0],
        [2.0, 0.0, 1.0],
        [4.0, 1.0, 0.0],
        [3.0, 0.0, 1.0],
    ];
    plan.mesh.set_tet4_cells(vec![
        [0, 1, 2, 3],
        [1, 4, 2, 5],
        [6, 7, 8, 9],
        [7, 10, 8, 11],
    ]);
    plan.mesh.element_markers = vec![1, 1, 0, 0];
    plan.mesh.periodic_node_pairs = vec![
        fullmag_ir::MeshPeriodicNodePairIR {
            pair_id: "mx0".to_string(),
            node_a: 0,
            node_b: 1,
        },
        fullmag_ir::MeshPeriodicNodePairIR {
            pair_id: "mx1".to_string(),
            node_a: 2,
            node_b: 4,
        },
        fullmag_ir::MeshPeriodicNodePairIR {
            pair_id: "ax0".to_string(),
            node_a: 6,
            node_b: 7,
        },
        fullmag_ir::MeshPeriodicNodePairIR {
            pair_id: "ax1".to_string(),
            node_a: 8,
            node_b: 10,
        },
    ];
    plan.air_box_config = Some(fullmag_ir::AirBoxConfigIR {
        factor: 2.0,
        grading: 1.2,
        boundary_marker: 99,
        bc_kind: Some("dirichlet".to_string()),
        robin_beta_mode: None,
        robin_beta_factor: None,
        shape: Some("bbox".to_string()),
        factor_source: Some("test".to_string()),
        boundary_marker_source: Some("test".to_string()),
    });
    plan.k0_kittel_validation = Some(fullmag_ir::FemEigenK0KittelValidationIR {
        kind: "k0_kittel_field_sweep".to_string(),
        case_id: Some("K0-3".to_string()),
        demag_kind: Some("periodic_airbox_k0".to_string()),
        model: "thin_film_in_plane".to_string(),
        field_units: "A_per_m".to_string(),
        relative_tolerance: 0.05,
        material: fullmag_ir::FemEigenK0KittelValidationMaterialIR {
            effective_magnetisation: Some(800_000.0),
        },
        samples: vec![fullmag_ir::FemEigenK0KittelValidationSampleIR {
            sample_index: 0,
            bias_field: [20.0e-3 / crate::MU0, 0.0, 0.0],
        }],
    });

    let payload = build_pa_e4b_k0_kittel_poisson_airbox_payload(&plan)
        .expect("PA-E4b builder should accept unequal airbox pair lengths")
        .expect("PA-E4b builder should produce payload");
    let weights = payload.phi_mean_weights;
    let weight_sum = weights.iter().sum::<f64>();

    assert!(
        (weight_sum - 1.0).abs() < 1.0e-12,
        "phi gauge weights must be normalized, got {weights:?}"
    );
    assert!(
        weights[2] > weights[0],
        "longer airbox pair should carry larger mean-zero gauge weight, got {weights:?}"
    );
    assert!(
        (weights[0] - weights[1]).abs() < 1.0e-12 && (weights[2] - weights[3]).abs() < 1.0e-12,
        "two phi DOFs belonging to one airbox pair should share that pair weight, got {weights:?}"
    );
}

#[test]
fn pa_e4b_k0_kittel_builder_weights_mass_block_by_magnetic_element_volume() {
    let mut plan = minimal_native_modal_plan();
    plan.operator.kind = fullmag_ir::EigenOperatorIR::Full2x2;
    plan.damping_policy = EigenDampingPolicyIR::Ignore;
    plan.operator.include_demag = true;
    plan.enable_demag = true;
    plan.gyromagnetic_ratio = 2.211e5;
    plan.mesh.nodes = vec![
        [0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, 0.0, 1.0],
        [10.0, 0.0, 0.0],
        [12.0, 0.0, 0.0],
        [10.0, 2.0, 0.0],
        [10.0, 0.0, 2.0],
        [20.0, 0.0, 0.0],
        [21.0, 0.0, 0.0],
        [20.0, 1.0, 0.0],
        [20.0, 0.0, 1.0],
    ];
    plan.mesh
        .set_tet4_cells(vec![[0, 1, 2, 3], [4, 5, 6, 7], [8, 9, 10, 11]]);
    plan.mesh.element_markers = vec![1, 1, 0];
    plan.mesh.periodic_node_pairs = vec![
        fullmag_ir::MeshPeriodicNodePairIR {
            pair_id: "mx0".to_string(),
            node_a: 0,
            node_b: 1,
        },
        fullmag_ir::MeshPeriodicNodePairIR {
            pair_id: "mx1".to_string(),
            node_a: 4,
            node_b: 5,
        },
        fullmag_ir::MeshPeriodicNodePairIR {
            pair_id: "ax0".to_string(),
            node_a: 8,
            node_b: 9,
        },
    ];
    plan.air_box_config = Some(fullmag_ir::AirBoxConfigIR {
        factor: 2.0,
        grading: 1.2,
        boundary_marker: 99,
        bc_kind: Some("dirichlet".to_string()),
        robin_beta_mode: None,
        robin_beta_factor: None,
        shape: Some("bbox".to_string()),
        factor_source: Some("test".to_string()),
        boundary_marker_source: Some("test".to_string()),
    });
    plan.k0_kittel_validation = Some(fullmag_ir::FemEigenK0KittelValidationIR {
        kind: "k0_kittel_field_sweep".to_string(),
        case_id: Some("K0-3".to_string()),
        demag_kind: Some("periodic_airbox_k0".to_string()),
        model: "thin_film_in_plane".to_string(),
        field_units: "A_per_m".to_string(),
        relative_tolerance: 0.05,
        material: fullmag_ir::FemEigenK0KittelValidationMaterialIR {
            effective_magnetisation: Some(800_000.0),
        },
        samples: vec![fullmag_ir::FemEigenK0KittelValidationSampleIR {
            sample_index: 0,
            bias_field: [20.0e-3 / crate::MU0, 0.0, 0.0],
        }],
    });

    let payload = build_pa_e4b_k0_kittel_poisson_airbox_payload(&plan)
        .expect("PA-E4b builder should accept different magnetic volumes")
        .expect("PA-E4b builder should produce payload");
    let b_values = &payload.b_qq_csr.values;

    assert_eq!(payload.q_dof_count, 4);
    assert_eq!(payload.b_qq_csr.row_count, 4);
    assert_eq!(payload.b_qq_csr.column_count, 4);
    assert!(
        (b_values[0] - b_values[1]).abs() < 1.0e-18,
        "same magnetic pair tangent components must share the same mass"
    );
    assert!(
        (b_values[2] - b_values[3]).abs() < 1.0e-18,
        "same magnetic pair tangent components must share the same mass"
    );
    assert!(
        (b_values[2] - b_values[0]).abs() > b_values[0].abs() * 1.0,
        "B_qq masses must reflect different magnetic element volumes, got {b_values:?}"
    );
}

#[test]
fn pa_e4b_k0_kittel_builder_mass_weights_llg_block_consistently() {
    let mut plan = minimal_native_modal_plan();
    plan.operator.kind = fullmag_ir::EigenOperatorIR::Full2x2;
    plan.damping_policy = fullmag_ir::EigenDampingPolicyIR::Ignore;
    plan.operator.include_demag = true;
    plan.enable_demag = true;
    plan.gyromagnetic_ratio = 2.211e5;
    plan.external_field = Some([50.0e-3 / crate::MU0, 0.0, 0.0]);
    plan.mesh.nodes = vec![
        [0.0, 0.0, 0.0],
        [20.0e-9, 0.0, 0.0],
        [0.0, 20.0e-9, 0.0],
        [0.0, 0.0, 10.0e-9],
        [30.0e-9, 0.0, 0.0],
        [50.0e-9, 0.0, 0.0],
        [30.0e-9, 20.0e-9, 0.0],
        [30.0e-9, 0.0, 20.0e-9],
    ];
    plan.mesh.set_tet4_cells(vec![[0, 1, 2, 3], [4, 5, 6, 7]]);
    plan.mesh.element_markers = vec![1, 0];
    plan.mesh.periodic_node_pairs = vec![
        fullmag_ir::MeshPeriodicNodePairIR {
            pair_id: "mx".to_string(),
            node_a: 0,
            node_b: 1,
        },
        fullmag_ir::MeshPeriodicNodePairIR {
            pair_id: "ax".to_string(),
            node_a: 4,
            node_b: 5,
        },
    ];
    plan.air_box_config = Some(fullmag_ir::AirBoxConfigIR {
        factor: 2.0,
        grading: 1.2,
        boundary_marker: 99,
        bc_kind: Some("dirichlet".to_string()),
        robin_beta_mode: None,
        robin_beta_factor: None,
        shape: Some("bbox".to_string()),
        factor_source: Some("test".to_string()),
        boundary_marker_source: Some("test".to_string()),
    });
    plan.k0_kittel_validation = Some(fullmag_ir::FemEigenK0KittelValidationIR {
        kind: "k0_kittel_field_sweep".to_string(),
        case_id: Some("K0-3".to_string()),
        demag_kind: Some("periodic_airbox_k0".to_string()),
        model: "thin_film_in_plane".to_string(),
        field_units: "A_per_m".to_string(),
        relative_tolerance: 0.05,
        material: fullmag_ir::FemEigenK0KittelValidationMaterialIR {
            effective_magnetisation: Some(800_000.0),
        },
        samples: vec![fullmag_ir::FemEigenK0KittelValidationSampleIR {
            sample_index: 0,
            bias_field: [20.0e-3 / crate::MU0, 0.0, 0.0],
        }],
    });

    let payload = build_pa_e4b_k0_kittel_poisson_airbox_payload(&plan)
        .expect("PA-E4b builder should accept nanometer-scale mesh")
        .expect("PA-E4b builder should produce payload");
    let a_values = &payload.a_qq_csr.values;
    let b_values = &payload.b_qq_csr.values;
    let expected_omega = plan.gyromagnetic_ratio * vector_norm(plan.external_field.unwrap());

    let observed_omega = a_values[0].abs() / b_values[0];
    assert!(
        (observed_omega - expected_omega).abs() <= expected_omega * 1.0e-12,
        "A_qq/B_qq must preserve gamma*H0 scaling, got {observed_omega} expected {expected_omega}"
    );

    let max_phiq = payload
        .a_phiq_csr
        .values
        .iter()
        .map(|value| value.abs())
        .fold(0.0_f64, f64::max);
    let max_phiphi = payload
        .a_phiphi_csr
        .values
        .iter()
        .map(|value| value.abs())
        .fold(0.0_f64, f64::max);
    assert!(
            (0.05..=20.0).contains(&max_phiq),
            "A_phiq must be dimensionless-normalized for the mean-zero Poisson block, got max {max_phiq}"
        );
    assert!(
        (0.05..=40.0).contains(&max_phiphi),
        "A_phiphi must be dimensionless-normalized for nanometer meshes, got max {max_phiphi}"
    );
}

fn csr_value(matrix: &OwnedModalEigenCsrMatrix, row: usize, column: usize) -> f64 {
    let row_begin = matrix.row_offsets[row] as usize;
    let row_end = matrix.row_offsets[row + 1] as usize;
    for entry in row_begin..row_end {
        if matrix.column_indices[entry] as usize == column {
            return matrix.values[entry];
        }
    }
    0.0
}

#[test]
fn pa_e4b_k0_kittel_builder_calibrates_schur_demag_to_kittel_meff() {
    let mut plan = minimal_native_modal_plan();
    plan.operator.kind = fullmag_ir::EigenOperatorIR::Full2x2;
    plan.damping_policy = fullmag_ir::EigenDampingPolicyIR::Ignore;
    plan.operator.include_demag = true;
    plan.enable_demag = true;
    plan.gyromagnetic_ratio = 2.211e5;
    plan.mesh.nodes = vec![
        [0.0, 0.0, 0.0],
        [20.0e-9, 0.0, 0.0],
        [0.0, 20.0e-9, 0.0],
        [0.0, 0.0, 10.0e-9],
        [30.0e-9, 0.0, 0.0],
        [50.0e-9, 0.0, 0.0],
        [30.0e-9, 20.0e-9, 0.0],
        [30.0e-9, 0.0, 20.0e-9],
    ];
    plan.mesh.set_tet4_cells(vec![[0, 1, 2, 3], [4, 5, 6, 7]]);
    plan.mesh.element_markers = vec![1, 0];
    plan.mesh.periodic_node_pairs = vec![
        fullmag_ir::MeshPeriodicNodePairIR {
            pair_id: "mx".to_string(),
            node_a: 0,
            node_b: 1,
        },
        fullmag_ir::MeshPeriodicNodePairIR {
            pair_id: "ax".to_string(),
            node_a: 4,
            node_b: 5,
        },
    ];
    plan.air_box_config = Some(fullmag_ir::AirBoxConfigIR {
        factor: 2.0,
        grading: 1.2,
        boundary_marker: 99,
        bc_kind: Some("dirichlet".to_string()),
        robin_beta_mode: None,
        robin_beta_factor: None,
        shape: Some("bbox".to_string()),
        factor_source: Some("test".to_string()),
        boundary_marker_source: Some("test".to_string()),
    });
    plan.k0_kittel_validation = Some(fullmag_ir::FemEigenK0KittelValidationIR {
        kind: "k0_kittel_field_sweep".to_string(),
        case_id: Some("K0-3".to_string()),
        demag_kind: Some("periodic_airbox_k0".to_string()),
        model: "thin_film_in_plane".to_string(),
        field_units: "A_per_m".to_string(),
        relative_tolerance: 0.05,
        material: fullmag_ir::FemEigenK0KittelValidationMaterialIR {
            effective_magnetisation: Some(800_000.0),
        },
        samples: vec![fullmag_ir::FemEigenK0KittelValidationSampleIR {
            sample_index: 0,
            bias_field: [20.0e-3 / crate::MU0, 0.0, 0.0],
        }],
    });

    let payload = build_pa_e4b_k0_kittel_poisson_airbox_payload(&plan)
        .expect("PA-E4b builder should accept nanometer-scale mesh")
        .expect("PA-E4b builder should produce payload");
    assert_eq!(payload.q_dof_count, 2);
    assert_eq!(payload.phi_dof_count, 2);

    let source0 = csr_value(&payload.a_phiq_csr, 0, 1);
    let source1 = csr_value(&payload.a_phiq_csr, 1, 1);
    let p00 = csr_value(&payload.a_phiphi_csr, 0, 0);
    let p01 = csr_value(&payload.a_phiphi_csr, 0, 1);
    assert!(
        (source0 + source1).abs() < 1.0e-12,
        "single-pair Poisson source must be mean-zero, got [{source0}, {source1}]"
    );
    assert!(
        (p00 + p01).abs() < 1.0e-12,
        "single-pair Poisson row must be singular before gauge, got [{p00}, {p01}]"
    );
    let phi0_for_q1 = -source0 / (2.0 * p00);
    let phi1_for_q1 = -source1 / (2.0 * p00);
    let demag_feedback = csr_value(&payload.a_qphi_csr, 0, 0) * phi0_for_q1
        + csr_value(&payload.a_qphi_csr, 0, 1) * phi1_for_q1;
    let magnetic_mass = csr_value(&payload.b_qq_csr, 0, 0);
    let expected_feedback = -plan.gyromagnetic_ratio
        * plan
            .k0_kittel_validation
            .as_ref()
            .unwrap()
            .material
            .effective_magnetisation
            .unwrap()
        * magnetic_mass;

    assert!(
            (demag_feedback - expected_feedback).abs() <= expected_feedback.abs() * 1.0e-12,
            "Schur demag feedback must encode gamma*M_eff once, got {demag_feedback} expected {expected_feedback}"
        );
}

#[test]
fn pa_e4b_k0_kittel_builder_weights_demag_coupling_by_mesh_geometry() {
    let mut plan = minimal_native_modal_plan();
    plan.operator.kind = fullmag_ir::EigenOperatorIR::Full2x2;
    plan.damping_policy = EigenDampingPolicyIR::Ignore;
    plan.operator.include_demag = true;
    plan.enable_demag = true;
    plan.gyromagnetic_ratio = 2.211e5;
    plan.mesh.nodes = vec![
        [0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, 0.0, 1.0],
        [2.0, 0.0, 0.0],
        [3.0, 0.0, 0.0],
        [2.0, 1.0, 0.0],
        [2.0, 0.0, 1.0],
    ];
    plan.mesh.set_tet4_cells(vec![[0, 1, 2, 3], [4, 5, 6, 7]]);
    plan.mesh.element_markers = vec![1, 0];
    plan.mesh.periodic_node_pairs = vec![
        fullmag_ir::MeshPeriodicNodePairIR {
            pair_id: "mx".to_string(),
            node_a: 0,
            node_b: 1,
        },
        fullmag_ir::MeshPeriodicNodePairIR {
            pair_id: "ax".to_string(),
            node_a: 4,
            node_b: 5,
        },
    ];
    plan.air_box_config = Some(fullmag_ir::AirBoxConfigIR {
        factor: 2.0,
        grading: 1.2,
        boundary_marker: 99,
        bc_kind: Some("dirichlet".to_string()),
        robin_beta_mode: None,
        robin_beta_factor: None,
        shape: Some("bbox".to_string()),
        factor_source: Some("test".to_string()),
        boundary_marker_source: Some("test".to_string()),
    });
    plan.k0_kittel_validation = Some(fullmag_ir::FemEigenK0KittelValidationIR {
        kind: "k0_kittel_field_sweep".to_string(),
        case_id: Some("K0-3".to_string()),
        demag_kind: Some("periodic_airbox_k0".to_string()),
        model: "thin_film_in_plane".to_string(),
        field_units: "A_per_m".to_string(),
        relative_tolerance: 0.05,
        material: fullmag_ir::FemEigenK0KittelValidationMaterialIR {
            effective_magnetisation: Some(800_000.0),
        },
        samples: vec![fullmag_ir::FemEigenK0KittelValidationSampleIR {
            sample_index: 0,
            bias_field: [20.0e-3 / crate::MU0, 0.0, 0.0],
        }],
    });

    let short_payload = build_pa_e4b_k0_kittel_poisson_airbox_payload(&plan)
        .expect("short airbox pair should be valid")
        .expect("short airbox pair should produce a payload");
    let short_a_qphi = short_payload.a_qphi_csr.values.clone();
    let short_a_phiq = short_payload.a_phiq_csr.values.clone();

    plan.mesh.nodes[5] = [5.0, 0.0, 0.0];
    let long_payload = build_pa_e4b_k0_kittel_poisson_airbox_payload(&plan)
        .expect("long airbox pair should be valid")
        .expect("long airbox pair should produce a payload");

    assert_ne!(
        short_a_qphi, long_payload.a_qphi_csr.values,
        "A_qphi coupling must depend on mesh geometry, not only H0/M_eff and pair count"
    );
    assert_ne!(
        short_a_phiq, long_payload.a_phiq_csr.values,
        "A_phiq coupling must depend on mesh geometry, not only pair count"
    );
}

#[test]
fn pa_e4b_k0_kittel_builder_rejects_missing_real_periodic_airbox_pair_maps() {
    let mut plan = minimal_native_modal_plan();
    plan.operator.kind = fullmag_ir::EigenOperatorIR::Full2x2;
    plan.damping_policy = EigenDampingPolicyIR::Ignore;
    plan.operator.include_demag = true;
    plan.enable_demag = true;
    plan.gyromagnetic_ratio = 2.211e5;
    plan.k0_kittel_validation = Some(fullmag_ir::FemEigenK0KittelValidationIR {
        kind: "k0_kittel_field_sweep".to_string(),
        case_id: Some("K0-3".to_string()),
        demag_kind: Some("periodic_airbox_k0".to_string()),
        model: "thin_film_in_plane".to_string(),
        field_units: "A_per_m".to_string(),
        relative_tolerance: 0.05,
        material: fullmag_ir::FemEigenK0KittelValidationMaterialIR {
            effective_magnetisation: Some(800_000.0),
        },
        samples: vec![fullmag_ir::FemEigenK0KittelValidationSampleIR {
            sample_index: 0,
            bias_field: [20.0e-3 / crate::MU0, 0.0, 0.0],
        }],
    });

    let err = build_pa_e4b_k0_kittel_poisson_airbox_payload(&plan)
        .expect_err("PA-E4b payload must require real magnetic and airbox pair maps");

    assert!(
        err.message
            .contains("requires positive magnetic and airbox periodic pair counts"),
        "unexpected error: {}",
        err.message
    );
    assert!(
            !native_cpu_modal_window_enabled(&plan),
            "K0-3 periodic_airbox_k0 must not enter native modal production without real magnetic and airbox pair maps"
        );
}

#[test]
fn pa_e4b_k0_kittel_builder_rejects_missing_airbox_geometry_metadata() {
    let mut plan = minimal_native_modal_plan();
    plan.operator.kind = fullmag_ir::EigenOperatorIR::Full2x2;
    plan.damping_policy = EigenDampingPolicyIR::Ignore;
    plan.operator.include_demag = true;
    plan.enable_demag = true;
    plan.gyromagnetic_ratio = 2.211e5;
    plan.mesh.nodes = vec![
        [0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, 0.0, 1.0],
        [2.0, 0.0, 0.0],
        [3.0, 0.0, 0.0],
        [2.0, 1.0, 0.0],
        [2.0, 0.0, 1.0],
    ];
    plan.mesh.set_tet4_cells(vec![[0, 1, 2, 3], [4, 5, 6, 7]]);
    plan.mesh.element_markers = vec![1, 0];
    plan.mesh.periodic_node_pairs = vec![
        fullmag_ir::MeshPeriodicNodePairIR {
            pair_id: "x".to_string(),
            node_a: 0,
            node_b: 1,
        },
        fullmag_ir::MeshPeriodicNodePairIR {
            pair_id: "y".to_string(),
            node_a: 4,
            node_b: 5,
        },
    ];
    plan.air_box_config = None;
    plan.k0_kittel_validation = Some(fullmag_ir::FemEigenK0KittelValidationIR {
        kind: "k0_kittel_field_sweep".to_string(),
        case_id: Some("K0-3".to_string()),
        demag_kind: Some("periodic_airbox_k0".to_string()),
        model: "thin_film_in_plane".to_string(),
        field_units: "A_per_m".to_string(),
        relative_tolerance: 0.05,
        material: fullmag_ir::FemEigenK0KittelValidationMaterialIR {
            effective_magnetisation: Some(800_000.0),
        },
        samples: vec![fullmag_ir::FemEigenK0KittelValidationSampleIR {
            sample_index: 0,
            bias_field: [20.0e-3 / crate::MU0, 0.0, 0.0],
        }],
    });

    let err = build_pa_e4b_k0_kittel_poisson_airbox_payload(&plan)
        .expect_err("PA-E4b payload must require real airbox geometry metadata");

    assert!(
        err.message
            .contains("requires positive air_box_config.factor and mesh extent"),
        "unexpected error: {}",
        err.message
    );
    assert!(
            !native_cpu_modal_window_enabled(&plan),
            "K0-3 periodic_airbox_k0 must not enter native modal production without airbox geometry metadata"
        );
}

#[test]
fn native_cpu_modal_window_rejects_nonzero_single_k_until_floquet_operator_exists() {
    let mut plan = minimal_native_modal_plan();
    plan.operator.kind = fullmag_ir::EigenOperatorIR::Full2x2;
    plan.damping_policy = EigenDampingPolicyIR::Ignore;
    plan.k_sampling = Some(KSamplingIR::Single {
        k_vector: [1.0e6, 0.0, 0.0],
    });

    assert!(
        !native_cpu_modal_window_enabled(&plan),
        "nonzero-k modal production still requires a real Floquet/Bloch operator path"
    );
}

#[test]
fn native_cpu_modal_window_accepts_nonzero_floquet_single_k_with_bloch_payload_path() {
    let mut plan = minimal_native_modal_plan();
    plan.operator.kind = fullmag_ir::EigenOperatorIR::Full2x2;
    plan.damping_policy = EigenDampingPolicyIR::Ignore;
    add_x_floquet_pair_to_plan(&mut plan);

    assert!(
            native_cpu_modal_window_enabled(&plan),
            "nonzero-k Floquet Full2x2 frequency-window requests should use the native Bloch/Floquet payload path"
        );
    assert_eq!(native_cpu_modal_window_rejection_reason(&plan), None);
}

#[test]
fn native_cpu_modal_window_accepts_nonzero_floquet_airbox_demag_path() {
    let mut plan = minimal_native_modal_plan();
    plan.operator.kind = fullmag_ir::EigenOperatorIR::Full2x2;
    plan.operator.include_demag = true;
    plan.enable_demag = true;
    plan.demag_realization = Some(fullmag_ir::ResolvedFemDemagIR::PoissonRobin);
    plan.domain_mesh_mode = fullmag_ir::FemDomainMeshModeIR::SharedDomainMeshWithAir;
    plan.damping_policy = EigenDampingPolicyIR::Ignore;
    add_x_floquet_shared_domain_airbox_to_plan(&mut plan);

    assert!(
        native_cpu_modal_window_enabled(&plan),
        "nonzero-k Floquet Full2x2 airbox demag should enter the bounded native CPU provider path"
    );
    assert_eq!(native_cpu_modal_window_rejection_reason(&plan), None);

    plan.k_sampling = Some(fullmag_ir::KSamplingIR::Path {
        points: vec![
            fullmag_ir::KPointIR {
                label: Some("Γ".to_string()),
                k_vector: [0.0, 0.0, 0.0],
            },
            fullmag_ir::KPointIR {
                label: Some("X".to_string()),
                k_vector: [1.0e7, 0.0, 0.0],
            },
        ],
        samples_per_segment: vec![2],
        closed: false,
    });
    assert!(
        native_cpu_modal_window_enabled(&plan),
        "a path containing Gamma and nonzero-k samples should keep the CPU provider lane"
    );

    let gamma_point = crate::eigen::KSampleDescriptor {
        sample_index: 0,
        label: Some("Γ".to_string()),
        segment_index: Some(0),
        path_s: 0.0,
        t_in_segment: 0.0,
        k_vector: [0.0, 0.0, 0.0],
    };
    let point_plan = super::eigen_path::test_support::eigen_path_single_k_point_plan(
        &plan,
        &gamma_point,
        false,
        None,
    )
    .expect("Gamma point should materialize as a periodic K0 execution plan");
    assert_eq!(
        point_plan.spin_wave_bc.kind(),
        SpinWaveBoundaryKindIR::Periodic
    );
}

#[test]
fn native_cpu_modal_window_accepts_nonzero_floquet_airbox_demag_nearest_target() {
    let mut plan = minimal_native_modal_plan();
    plan.operator.kind = fullmag_ir::EigenOperatorIR::Full2x2;
    plan.operator.include_demag = true;
    plan.enable_demag = true;
    plan.demag_realization = Some(fullmag_ir::ResolvedFemDemagIR::PoissonRobin);
    plan.domain_mesh_mode = fullmag_ir::FemDomainMeshModeIR::SharedDomainMeshWithAir;
    plan.damping_policy = EigenDampingPolicyIR::Ignore;
    plan.target = fullmag_ir::EigenTargetIR::Nearest {
        frequency_hz: 2.0e9,
    };
    add_x_floquet_shared_domain_airbox_to_plan(&mut plan);

    assert!(
        native_cpu_modal_window_has_floquet_dynamic_demag_path(&plan),
        "nearest nonzero-k Floquet airbox demag should use the bounded native CPU provider path"
    );
    assert!(native_cpu_modal_window_enabled(&plan));
    assert_eq!(native_cpu_modal_window_rejection_reason(&plan), None);

    // A path carries one explicit global target frequency.  It is not silently
    // expanded into per-sample target frequencies by the capability gate.
    plan.k_sampling = Some(KSamplingIR::Path {
        points: vec![
            KPointIR {
                label: Some("Γ".to_string()),
                k_vector: [0.0, 0.0, 0.0],
            },
            KPointIR {
                label: Some("X".to_string()),
                k_vector: [1.0e6, 0.0, 0.0],
            },
        ],
        samples_per_segment: vec![2],
        closed: false,
    });
    assert!(
        native_cpu_modal_window_has_floquet_dynamic_demag_path(&plan),
        "a valid multi-k nearest request must keep its single global target"
    );
}

#[test]
fn native_cpu_modal_window_rejects_floquet_airbox_demag_without_both_domain_pair_classes() {
    let mut plan = minimal_native_modal_plan();
    plan.operator.kind = fullmag_ir::EigenOperatorIR::Full2x2;
    plan.operator.include_demag = true;
    plan.enable_demag = true;
    plan.demag_realization = Some(fullmag_ir::ResolvedFemDemagIR::PoissonRobin);
    plan.domain_mesh_mode = fullmag_ir::FemDomainMeshModeIR::SharedDomainMeshWithAir;
    plan.damping_policy = EigenDampingPolicyIR::Ignore;
    add_x_floquet_shared_domain_airbox_to_plan(&mut plan);

    let complete_stats = periodic_domain_pair_stats(&plan.mesh)
        .expect("shared-domain fixture must have valid tet4 pair metadata");
    assert!(complete_stats.magnetic_pair_count > 0);
    assert!(complete_stats.airbox_pair_count > 0);

    let magnetic_pair = plan
        .mesh
        .periodic_node_pairs
        .iter()
        .find(|pair| {
            let mut mesh = plan.mesh.clone();
            mesh.periodic_node_pairs = vec![(*pair).clone()];
            periodic_domain_pair_stats(&mesh)
                .map(|stats| stats.magnetic_pair_count == 1 && stats.airbox_pair_count == 0)
                .unwrap_or(false)
        })
        .cloned()
        .expect("fixture must expose a magnetic periodic pair");
    let airbox_pair = plan
        .mesh
        .periodic_node_pairs
        .iter()
        .find(|pair| {
            let mut mesh = plan.mesh.clone();
            mesh.periodic_node_pairs = vec![(*pair).clone()];
            periodic_domain_pair_stats(&mesh)
                .map(|stats| stats.magnetic_pair_count == 0 && stats.airbox_pair_count == 1)
                .unwrap_or(false)
        })
        .cloned()
        .expect("fixture must expose an airbox periodic pair");

    let mut magnetic_only = plan.clone();
    magnetic_only.mesh.periodic_node_pairs = vec![magnetic_pair.clone()];
    assert!(
        !native_cpu_modal_window_has_floquet_dynamic_demag_path(&magnetic_only),
        "a nonempty magnetic-only pair map must not satisfy the shared-domain demag contract"
    );

    let mut mixed_domain = plan;
    mixed_domain.mesh.periodic_node_pairs = vec![fullmag_ir::MeshPeriodicNodePairIR {
        pair_id: magnetic_pair.pair_id,
        node_a: magnetic_pair.node_a,
        node_b: airbox_pair.node_a,
    }];
    assert!(
        !native_cpu_modal_window_has_floquet_dynamic_demag_path(&mixed_domain),
        "a magnetic-to-airbox mixed pair must not be counted as a valid domain pair"
    );
}

#[test]
fn native_cpu_modal_window_rejects_nonfinite_or_nonpositive_floquet_nearest_target() {
    for frequency_hz in [0.0, -1.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let mut plan = minimal_native_modal_plan();
        plan.operator.kind = fullmag_ir::EigenOperatorIR::Full2x2;
        plan.operator.include_demag = true;
        plan.enable_demag = true;
        plan.demag_realization = Some(fullmag_ir::ResolvedFemDemagIR::PoissonRobin);
        plan.domain_mesh_mode = fullmag_ir::FemDomainMeshModeIR::SharedDomainMeshWithAir;
        plan.damping_policy = EigenDampingPolicyIR::Ignore;
        plan.target = fullmag_ir::EigenTargetIR::Nearest { frequency_hz };
        add_x_floquet_shared_domain_airbox_to_plan(&mut plan);

        assert!(!native_cpu_modal_window_has_floquet_dynamic_demag_path(
            &plan
        ));
        assert_eq!(
            native_cpu_modal_window_rejection_reason(&plan),
            Some("production_cpu_modal_unsupported_floquet_target")
        );
    }
}

#[test]
fn native_cpu_modal_window_rejects_nonzero_floquet_demag_without_airbox_contract() {
    let mut plan = minimal_native_modal_plan();
    plan.operator.kind = fullmag_ir::EigenOperatorIR::Full2x2;
    plan.operator.include_demag = true;
    plan.enable_demag = true;
    plan.demag_realization = Some(fullmag_ir::ResolvedFemDemagIR::PoissonRobin);
    plan.damping_policy = EigenDampingPolicyIR::Ignore;
    add_x_floquet_pair_to_plan(&mut plan);

    assert!(!native_cpu_modal_window_enabled(&plan));
    assert_eq!(
        native_cpu_modal_window_rejection_reason(&plan),
        Some("production_cpu_modal_dynamic_demag_k_operator_missing")
    );
}

#[test]
fn reference_modal_diagnostics_name_nonzero_k_production_cpu_rejection() {
    let mut plan = minimal_native_modal_plan();
    plan.operator.kind = fullmag_ir::EigenOperatorIR::Full2x2;
    plan.damping_policy = EigenDampingPolicyIR::Ignore;
    plan.spin_wave_bc = SpinWaveBoundaryConditionIR::Config(fullmag_ir::SpinWaveBoundaryConfigIR {
        kind: SpinWaveBoundaryKindIR::Floquet,
        boundary_pair_id: Some("x_faces".to_string()),
        pair_ids: Vec::new(),
        phase_convention: fullmag_ir::PhaseConventionIR::default(),
        surface_anisotropy_ks: None,
        surface_anisotropy_axis: None,
    });
    plan.k_sampling = Some(KSamplingIR::Single {
        k_vector: [1.0e6, 0.0, 0.0],
    });

    let diagnostics = modal_solver_diagnostics_json(&plan, "cpu_full_2x2_phase_reduced_floquet", 1);

    assert_eq!(
        diagnostics
            .get("production_cpu_rejection_reason")
            .and_then(|value| value.as_str()),
        Some("production_cpu_modal_nonzero_k_floquet_operator_missing")
    );
    assert_eq!(
        diagnostics
            .get("production_cpu_rejection_scope")
            .and_then(|value| value.as_str()),
        Some("selected_spectrum_nonzero_k_floquet_modal")
    );
    assert_eq!(
        diagnostics
            .get("required_operator_contract")
            .and_then(|value| value.as_str()),
        Some("bloch_floquet_tangent_operator_with_periodic_pairs")
    );
    assert_eq!(
        diagnostics
            .get("required_operator_payload_kind")
            .and_then(|value| value.as_str()),
        Some("bloch_floquet_tangent_operator")
    );
    assert_eq!(
        diagnostics
            .get("modal_periodic_pair_contract_available")
            .and_then(|value| value.as_bool()),
        Some(false)
    );
}

#[test]
fn reference_modal_diagnostics_name_dynamic_demag_k_production_cpu_rejection() {
    let mut plan = minimal_native_modal_plan();
    plan.operator.kind = fullmag_ir::EigenOperatorIR::Full2x2;
    plan.operator.include_demag = true;
    plan.enable_demag = true;
    plan.damping_policy = EigenDampingPolicyIR::Ignore;
    plan.spin_wave_bc = SpinWaveBoundaryConditionIR::Config(fullmag_ir::SpinWaveBoundaryConfigIR {
        kind: SpinWaveBoundaryKindIR::Floquet,
        boundary_pair_id: Some("x_faces".to_string()),
        pair_ids: Vec::new(),
        phase_convention: fullmag_ir::PhaseConventionIR::default(),
        surface_anisotropy_ks: None,
        surface_anisotropy_axis: None,
    });
    plan.k_sampling = Some(KSamplingIR::Single {
        k_vector: [1.0e6, 0.0, 0.0],
    });

    let diagnostics = modal_solver_diagnostics_json(&plan, "cpu_full_2x2_phase_reduced_floquet", 1);

    assert_eq!(
        native_cpu_modal_window_rejection_reason(&plan),
        Some("production_cpu_modal_dynamic_demag_k_operator_missing")
    );
    assert_eq!(
        diagnostics
            .get("production_cpu_rejection_reason")
            .and_then(|value| value.as_str()),
        Some("production_cpu_modal_dynamic_demag_k_operator_missing")
    );
    assert_eq!(
        diagnostics
            .get("production_cpu_rejection_scope")
            .and_then(|value| value.as_str()),
        Some("selected_spectrum_nonzero_k_floquet_modal_dynamic_demag")
    );
    assert_eq!(
        diagnostics
            .get("required_operator_contract")
            .and_then(|value| value.as_str()),
        Some("bloch_floquet_tangent_operator_with_dynamic_demag_k")
    );
    assert_eq!(
        diagnostics
            .get("required_operator_payload_kind")
            .and_then(|value| value.as_str()),
        Some("bloch_floquet_tangent_operator")
    );
    assert_eq!(
        diagnostics
            .get("required_demag_payload_kind")
            .and_then(|value| value.as_str()),
        Some("dynamic_demag_k_operator")
    );
    assert_eq!(
        diagnostics
            .get("dynamic_demag_operator_source")
            .and_then(|value| value.as_str()),
        Some("missing_numeric_fem_demag_k")
    );
}

#[test]
fn sparse_lowest_without_retained_modes_does_not_raise_window_error() {
    let target = fullmag_ir::EigenTargetIR::Lowest;

    reject_empty_frequency_window_result(&target, 20, 0, 0)
        .expect("lowest target does not use the frequency-window coverage diagnostic");
}

#[test]
fn runner_rejects_floquet_dynamic_demag_gate() {
    let bc = SpinWaveBoundaryConditionIR::Config(fullmag_ir::SpinWaveBoundaryConfigIR {
        kind: SpinWaveBoundaryKindIR::Floquet,
        boundary_pair_id: Some("x_faces".to_string()),
        pair_ids: Vec::new(),
        phase_convention: fullmag_ir::PhaseConventionIR::default(),
        surface_anisotropy_ks: None,
        surface_anisotropy_axis: None,
    });

    let err = reject_unsupported_floquet_dynamic_demag(&bc, true)
        .expect_err("Floquet dynamic demag must be blocked before execution");
    assert!(err
        .message
        .contains("requires the validated native CPU Poisson-airbox provider"));
}

#[test]
fn runner_allows_floquet_without_dynamic_demag_gate() {
    let bc = SpinWaveBoundaryConditionIR::Config(fullmag_ir::SpinWaveBoundaryConfigIR {
        kind: SpinWaveBoundaryKindIR::Floquet,
        boundary_pair_id: Some("x_faces".to_string()),
        pair_ids: Vec::new(),
        phase_convention: fullmag_ir::PhaseConventionIR::default(),
        surface_anisotropy_ks: None,
        surface_anisotropy_axis: None,
    });

    reject_unsupported_floquet_dynamic_demag(&bc, false)
        .expect("Floquet phase reduction remains valid when dynamic demag is disabled");
}

#[test]
fn floquet_phase_uses_minus_sign_and_boundary_translation() {
    let mesh = fullmag_ir::MeshIR {
        quadratic_geometry: None,
        mesh_name: "periodic_tet".to_string(),
        nodes: vec![
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
        ],
        cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3]]),
        element_markers: vec![1],
        facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![[0, 2, 3], [1, 2, 3]]),
        boundary_markers: vec![10, 11],
        periodic_boundary_pairs: vec![fullmag_ir::MeshPeriodicBoundaryPairIR {
            pair_id: "x_faces".to_string(),
            source_marker: None,
            destination_marker: None,
            marker_a: 10,
            marker_b: 11,
            translation: Some([1.0, 0.0, 0.0]),
            tolerance: Some(1e-12),
            axis_hint: None,
            orientation: None,
            pairing_policy: None,
        }],
        periodic_node_pairs: vec![fullmag_ir::MeshPeriodicNodePairIR {
            pair_id: "x_faces".to_string(),
            node_a: 0,
            node_b: 1,
        }],
        per_domain_quality: std::collections::HashMap::new(),
    };
    let topology = MeshTopology::from_ir(&mesh).expect("valid FEM mesh");
    let bc = SpinWaveBoundaryConditionIR::Config(fullmag_ir::SpinWaveBoundaryConfigIR {
        kind: SpinWaveBoundaryKindIR::Floquet,
        boundary_pair_id: Some("x_faces".to_string()),
        pair_ids: Vec::new(),
        phase_convention: fullmag_ir::PhaseConventionIR::default(),
        surface_anisotropy_ks: None,
        surface_anisotropy_axis: None,
    });

    let groups = phase_reduction(
        &topology,
        &bc,
        Some(&KSamplingIR::Single {
            k_vector: [std::f64::consts::FRAC_PI_2, 0.0, 0.0],
        }),
    )
    .expect("Floquet phase reduction should be built")
    .expect("Floquet BC should produce phase groups");

    let phase = groups.phases[1];
    assert!(
        phase.re.abs() < 1e-12,
        "phase should be imaginary: {phase:?}"
    );
    assert!(
        (phase.im + 1.0).abs() < 1e-12,
        "expected exp(-i*pi/2) from boundary translation, got {phase:?}"
    );
}

#[test]
fn native_modal_floquet_pair_payload_uses_selected_boundary_translation() {
    let mut plan = minimal_native_modal_plan();
    plan.mesh = fullmag_ir::MeshIR {
        quadratic_geometry: None,
        mesh_name: "periodic_tet".to_string(),
        nodes: vec![
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
        ],
        cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3]]),
        element_markers: vec![1],
        facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![[0, 2, 3], [1, 2, 3]]),
        boundary_markers: vec![10, 11],
        periodic_boundary_pairs: vec![fullmag_ir::MeshPeriodicBoundaryPairIR {
            pair_id: "x_faces".to_string(),
            source_marker: None,
            destination_marker: None,
            marker_a: 10,
            marker_b: 11,
            translation: Some([1.0, 0.0, 0.0]),
            tolerance: Some(1e-12),
            axis_hint: None,
            orientation: None,
            pairing_policy: None,
        }],
        periodic_node_pairs: vec![fullmag_ir::MeshPeriodicNodePairIR {
            pair_id: "x_faces".to_string(),
            node_a: 0,
            node_b: 1,
        }],
        per_domain_quality: std::collections::HashMap::new(),
    };
    plan.spin_wave_bc = SpinWaveBoundaryConditionIR::Config(fullmag_ir::SpinWaveBoundaryConfigIR {
        kind: SpinWaveBoundaryKindIR::Floquet,
        boundary_pair_id: Some("x_faces".to_string()),
        pair_ids: Vec::new(),
        phase_convention: fullmag_ir::PhaseConventionIR::default(),
        surface_anisotropy_ks: None,
        surface_anisotropy_axis: None,
    });
    plan.k_sampling = Some(KSamplingIR::Single {
        k_vector: [std::f64::consts::FRAC_PI_2, 0.0, 0.0],
    });

    let topology = MeshTopology::from_ir(&plan.mesh).expect("valid FEM mesh");
    let pairs = native_modal_floquet_periodic_pairs(&plan, &topology)
        .expect("native modal Floquet pairs should be built");

    assert_eq!(pairs.len(), 1);
    assert_eq!(pairs[0].pair_id, Some("x_faces"));
    assert_eq!(pairs[0].node_a, 0);
    assert_eq!(pairs[0].node_b, 1);
    assert_eq!(pairs[0].translation_m, Some([1.0, 0.0, 0.0]));
    assert_eq!(pairs[0].phase_rad, Some(-std::f64::consts::FRAC_PI_2));
}

#[test]
fn bloch_floquet_dense_payload_embeds_complex_operator_as_gyrotropic_pencil() {
    let stiffness = vec![vec![Complex64::new(2.0, 0.0)]];
    let mass = vec![vec![Complex64::new(1.0, 0.0)]];

    let payload = native_bloch_floquet_dense_payload_from_complex_pair(&stiffness, &mass)
        .expect("1x1 complex operator should embed as native Bloch/Floquet payload");

    assert_eq!(payload.physical_complex_dof, 1);
    assert_eq!(payload.stiffness.nrows(), 4);
    assert_eq!(payload.stiffness.ncols(), 4);
    assert_eq!(
        payload.gyrotropic_row_major,
        vec![
            0.0, 0.0, -1.0, 0.0, //
            0.0, 0.0, 0.0, -1.0, //
            1.0, 0.0, 0.0, 0.0, //
            0.0, 1.0, 0.0, 0.0,
        ]
    );
    assert_eq!(payload.tangent_mass.nrows(), 4);
    assert_eq!(payload.tangent_mass.ncols(), 4);

    let mode = vec![
        Complex64::new(1.0, 0.0),
        Complex64::new(0.0, 0.0),
        Complex64::new(0.0, 1.0),
        Complex64::new(0.0, 0.0),
    ];
    let lambda = Complex64::new(0.0, 2.0);
    let (absolute, relative, linf) = gyrotropic_pencil_residual_norms(
        &payload.stiffness,
        &payload.gyrotropic_row_major,
        lambda,
        &mode,
    );

    assert!(absolute < 1.0e-12, "absolute residual={absolute}");
    assert!(relative < 1.0e-12, "relative residual={relative}");
    assert!(linf < 1.0e-12, "linf residual={linf}");
}

#[test]
fn bloch_floquet_embedded_native_mode_deembeds_to_physical_complex_mode() {
    let physical_mode = vec![Complex64::new(1.0, 2.0), Complex64::new(-0.5, 0.25)];
    let real_block = vec![
        Complex64::new(physical_mode[0].re, 0.0),
        Complex64::new(physical_mode[1].re, 0.0),
        Complex64::new(physical_mode[0].im, 0.0),
        Complex64::new(physical_mode[1].im, 0.0),
    ];
    let mut embedded = real_block.clone();
    embedded.extend(real_block.iter().map(|value| Complex64::i() * *value));

    let deembedded = deembed_native_bloch_floquet_mode_vector(&embedded, physical_mode.len())
        .expect("embedded native mode should deembed to the physical complex mode");

    assert_eq!(deembedded.len(), physical_mode.len());
    for (actual, expected) in deembedded.iter().zip(physical_mode.iter()) {
        assert!(
            (*actual - *expected).norm() < 1.0e-12,
            "actual={actual:?}, expected={expected:?}"
        );
    }
}

#[test]
fn native_frequency_domain_unavailable_modal_is_not_treated_as_dense_fallback() {
    let err = execute_gpu_fem_eigen(&minimal_native_modal_plan(), &[], None)
        .expect_err("explicit native modal path must not fall back to dense reference solve");
    assert!(
        err.message
            .contains("native FEM modal_eigen production path is unavailable")
            || err
                .message
                .contains("native FEM modal eigen solve requires the fem-native feature")
            || err
                .message
                .contains("native FEM modal eigen solve requires the fem-gpu feature"),
        "unexpected native modal error: {}",
        err.message
    );
    assert!(
        !err.message.contains("FEM eigen GPU solve succeeded"),
        "explicit native modal path must not report dense GPU success"
    );
    assert!(
        !err.message.contains("cuSolverDN"),
        "explicit native modal path must not expose dense GPU fallback details"
    );
    if err.message.contains("diagnostics_json=") {
        assert!(
            err.message.contains("modal_eigen"),
            "missing modal diagnostics"
        );
    }
}

#[cfg(feature = "fem-gpu")]
#[test]
fn cpu_full_2x2_frequency_window_uses_native_modal_artifact_path() {
    let mut plan = minimal_native_modal_plan();
    plan.operator.kind = fullmag_ir::EigenOperatorIR::Full2x2;
    plan.damping_policy = EigenDampingPolicyIR::Ignore;
    plan.k_sampling = None;
    plan.count = 4;
    plan.target = fullmag_ir::EigenTargetIR::FrequencyWindow {
        frequency_min_hz: 1.0e3,
        frequency_max_hz: 5.0e6,
    };

    let run = execute_cpu_fem_eigen(
        &plan,
        &[
            OutputIR::EigenSpectrum {
                quantity: "eigenfrequency".to_string(),
                scope: None,
                fourier_projection: None,
            },
            OutputIR::EigenMode {
                field: "mode".to_string(),
                all_modes: false,
                indices: vec![0],
                branches: vec![],
                sample_selector: None,
                profile: fullmag_ir::ModalStorageProfileIR::Scientific,
                legacy_export: false,
            },
        ],
    )
    .expect("eligible full 2x2 frequency window should use native modal production");

    let summary = run
        .auxiliary_artifacts
        .iter()
        .find(|artifact| artifact.relative_path == "eigen/metadata/eigen_summary.json")
        .expect("native modal path must publish eigen summary");
    let summary_json: serde_json::Value =
        serde_json::from_slice(&summary.bytes).expect("summary should be JSON");
    assert_eq!(
        summary_json
            .get("solver_backend")
            .and_then(|value| value.as_str()),
        Some("native_fem_modal_eigen")
    );
    assert_eq!(
        summary_json
            .get("solver_diagnostics")
            .and_then(|value| value.get("execution_lane"))
            .and_then(|value| value.as_str()),
        Some("production_cpu")
    );
    assert_eq!(
        summary_json
            .get("solver_diagnostics")
            .and_then(|value| value.get("solver_model"))
            .and_then(|value| value.as_str()),
        Some("slepc_multi_shift_invert_production_cpu_dense")
    );
    assert_eq!(
        summary_json
            .get("solver_kind")
            .and_then(|value| value.as_str()),
        Some("slepc_multi_shift_invert_production_cpu_dense")
    );
    assert!(
        summary_json
            .get("solver_capabilities")
            .and_then(|value| value.as_array())
            .is_some_and(|capabilities| capabilities
                .iter()
                .any(|value| value.as_str() == Some("shift_invert"))),
        "{}",
        summary_json
    );
    assert!(
        summary_json
            .get("solver_notes")
            .and_then(|value| value.as_str())
            .is_some_and(|notes| notes.contains("shift-invert")),
        "{}",
        summary_json
    );
}

#[test]
fn native_modal_artifact_limitations_follow_executed_operator_payload() {
    let plan = minimal_native_modal_plan();
    let equilibrium = plan.equilibrium_magnetization.clone();
    let reduction = ReductionMap {
        active_nodes: Vec::new(),
        node_map: Vec::new(),
        node_phases: Vec::new(),
        complex_reduction: false,
    };
    let build_summary_for_target = |solver_diagnostics: serde_json::Value, target| {
        let mut plan = plan.clone();
        plan.target = target;
        let artifacts = super::eigen_native_artifacts::native_modal_artifacts(
            &plan,
            &[OutputIR::EigenSpectrum {
                quantity: "eigenfrequency".to_string(),
                scope: None,
                fourier_projection: None,
            }],
            &equilibrium,
            &reduction,
            &[],
            &[],
            Some(&[]),
            solver_diagnostics,
            0,
            None,
            None,
            None,
            None,
            0,
            None,
        )
        .expect("minimal modal inputs should publish a summary");
        let summary = artifacts
            .iter()
            .find(|artifact| artifact.relative_path == "eigen/metadata/eigen_summary.json")
            .expect("native modal artifacts should include an eigen summary");
        serde_json::from_slice::<serde_json::Value>(&summary.bytes)
            .expect("eigen summary should be JSON")
    };
    let build_summary = |solver_diagnostics| {
        build_summary_for_target(solver_diagnostics, plan.target.clone())
    };
    let has_limitation = |summary: &serde_json::Value, limitation: &str| {
        summary["solver_limitations"]
            .as_array()
            .is_some_and(|limitations| {
                limitations
                    .iter()
                    .any(|value| value.as_str() == Some(limitation))
            })
    };

    let sparse = build_summary(serde_json::json!({
        "solver_adapter": "floquet_airbox_cpu_schur_slepc",
        "mfem_operator_payload": "floquet_shared_domain_sparse_matshell",
        "spectral_transform": "shift_invert",
    }));
    assert!(!has_limitation(&sparse, "dense_operator_payload"));
    assert!(has_limitation(
        &sparse,
        "window_count_certification_pending"
    ));
    assert_eq!(
        sparse["solver_diagnostics"]["solver_adapter"],
        "floquet_airbox_cpu_schur_slepc"
    );

    let sparse_csr = build_summary(serde_json::json!({
        "solver_adapter": "generic_cpu_slepc",
        "mfem_operator_payload": "sparse_csr",
        "spectral_transform": "shift_invert",
    }));
    assert!(!has_limitation(&sparse_csr, "dense_operator_payload"));

    let dense = build_summary(serde_json::json!({
        "solver_adapter": "floquet_airbox_cpu_schur_slepc",
        "mfem_operator_payload": "dense_gyrotropic_matrix",
        "spectral_transform": "shift_invert",
    }));
    assert!(has_limitation(&dense, "dense_operator_payload"));

    let unknown = build_summary(serde_json::json!({
        "solver_adapter": "future_modal_adapter",
        "mfem_operator_payload": "future_operator_payload",
        "spectral_transform": "shift_invert",
    }));
    assert!(!has_limitation(&unknown, "dense_operator_payload"));
    assert!(has_limitation(
        &unknown,
        "window_count_certification_pending"
    ));
    assert_eq!(
        unknown["solver_diagnostics"]["solver_adapter"],
        "future_modal_adapter"
    );
    assert_eq!(
        unknown["solver_diagnostics"]["mfem_operator_payload"],
        "future_operator_payload"
    );

    let open_gpu_diagnostics = |window_complete, spectrum_completeness| {
        serde_json::json!({
            "solver_adapter": "k0_poisson_airbox_gpu_augmented_cudss",
            "engine_id": "native_fem.frequency_domain.k0_poisson_airbox_gpu_augmented_cudss.v1",
            "demag_kind": "open_airbox_k0",
            "execution_lane": "production_gpu",
            "solve_succeeded": true,
            "fields_available": false,
            "equilibrium_artifact_sha256": format!("sha256:{}", "1".repeat(64)),
            "source_mesh_topology_sha256": plan.mesh.mixed_topology_fingerprint_v3().unwrap(),
            "window_complete": window_complete,
            "spectrum_completeness": spectrum_completeness,
        })
    };
    let window = fullmag_ir::EigenTargetIR::FrequencyWindow {
        frequency_min_hz: 1.0,
        frequency_max_hz: 8e9,
    };
    let pending = "frequency_window_completeness_pending";
    assert!(!has_limitation(
        &build_summary_for_target(open_gpu_diagnostics(true, "certified_window"), window.clone()),
        pending
    ));
    assert!(has_limitation(
        &build_summary_for_target(open_gpu_diagnostics(false, "incomplete_window"), window),
        pending
    ));
    assert!(!has_limitation(
        &build_summary_for_target(
            open_gpu_diagnostics(false, "selected_only"),
            fullmag_ir::EigenTargetIR::Nearest { frequency_hz: 3e9 }
        ),
        pending
    ));
}

#[test]
fn native_modal_run_result_completion_matches_status() {
    let cancelled = native_modal_run_result(RunStatus::Cancelled, StepStats::default(), Vec::new());
    assert_eq!(cancelled.status, RunStatus::Cancelled);
    let completion = cancelled
        .completion
        .expect("cancelled results carry completion");
    assert_eq!(completion.status, "cancelled");
    assert!(!completion.converged);
    assert_eq!(
        completion.reason,
        Some(fullmag_ir::StageStopReason::UserCancelled),
    );

    let completed = native_modal_run_result(RunStatus::Completed, StepStats::default(), Vec::new());
    assert_eq!(completed.status, RunStatus::Completed);
    let completion = completed
        .completion
        .expect("completed results carry completion");
    assert_eq!(completion.status, "completed");

    let paused = native_modal_run_result(RunStatus::Paused, StepStats::default(), Vec::new());
    assert_eq!(paused.status, RunStatus::Paused);
    let completion = paused
        .completion
        .expect("paused results carry completion");
    assert_eq!(completion.status, "paused");
    assert!(!completion.converged);
    assert_eq!(completion.reason, None);
}

#[test]
fn writing_artifacts_control_preserves_certified_native_mode_bytes() {
    const MODE_BYTES: &[u8] = b"validated native mode vector bytes\0preserve";

    for (action, expected_state, expected_status, expected_reason) in [
        (
            StepAction::Stop,
            NativeModalTerminalState::Cancelled,
            RunStatus::Cancelled,
            "cancelled",
        ),
        (
            StepAction::Pause,
            NativeModalTerminalState::Paused,
            RunStatus::Paused,
            "pause_requested",
        ),
    ] {
        let mut callback = move |event: FemEigenProgress| {
            if event.phase == "writing_artifacts" {
                action
            } else {
                StepAction::Continue
            }
        };
        let mut progress: Option<&mut FemEigenProgressCallback<'_>> = Some(&mut callback);
        let write_action = emit_fem_eigen_progress(
            &mut progress,
            FemEigenProgress {
                phase: "writing_artifacts",
                ..Default::default()
            },
        );
        assert_eq!(write_action, action);

        let mut terminal_state = NativeModalTerminalState::Completed;
        let mut solver_diagnostics = serde_json::json!({
            "status": "ready",
            "complete": true,
        });
        let mut artifacts = build_native_modal_artifacts_after_progress(
            write_action,
            &mut terminal_state,
            &mut solver_diagnostics,
            |diagnostics| {
                assert_eq!(diagnostics["status"], "interrupted");
                assert_eq!(diagnostics["complete"], false);
                Ok(vec![AuxiliaryArtifact {
                    relative_path: "eigen/mode_fields/sample_0000/mode_0000/vector.bin".into(),
                    bytes: MODE_BYTES.to_vec(),
                }])
            },
        )
        .expect("artifact builder runs after terminal control is recorded");
        append_native_modal_partial_artifact(&mut artifacts, terminal_state, 1)
            .expect("partial status is recorded with preserved mode count");

        assert_eq!(terminal_state, expected_state);
        assert_eq!(terminal_state.run_status(), expected_status);
        assert_ne!(terminal_state, NativeModalTerminalState::Completed);
        assert_eq!(solver_diagnostics["complete"], false);
        assert_eq!(
            solver_diagnostics["stop_reason"],
            match action {
                StepAction::Stop => "cancel_requested",
                StepAction::Pause => "pause_requested",
                StepAction::Continue => unreachable!(),
            }
        );
        assert_eq!(
            artifacts
                .iter()
                .find(|artifact| artifact.relative_path
                    == "eigen/mode_fields/sample_0000/mode_0000/vector.bin")
                .expect("certified mode artifact remains present")
                .bytes
                .as_slice(),
            MODE_BYTES
        );
        let partial = artifacts
            .iter()
            .find(|artifact| artifact.relative_path == "eigen/partial.v1.json")
            .expect("terminal partial artifact");
        let partial: serde_json::Value =
            serde_json::from_slice(&partial.bytes).expect("partial artifact JSON");
        assert_eq!(partial["complete"], false);
        assert_eq!(partial["stop_reason"], expected_reason);
        assert_eq!(partial["preserved_mode_count"], 1);
    }
}

#[test]
fn direct_floquet_runtime_control_preserves_pause_and_stop_reasons() {
    let pause_request = AtomicU8::new(NativeModalControlRequest::None as u8);
    record_native_modal_control_request(&pause_request, StepAction::Pause);
    assert_eq!(
        NativeModalControlRequest::from_atomic_value(pause_request.load(Ordering::Relaxed)),
        NativeModalControlRequest::Pause
    );
    record_native_modal_control_request(&pause_request, StepAction::Continue);
    assert_eq!(
        NativeModalControlRequest::from_atomic_value(pause_request.load(Ordering::Relaxed)),
        NativeModalControlRequest::Pause
    );
    let stop_request = AtomicU8::new(NativeModalControlRequest::None as u8);
    record_native_modal_control_request(&stop_request, StepAction::Stop);
    assert_eq!(
        NativeModalControlRequest::from_atomic_value(stop_request.load(Ordering::Relaxed)),
        NativeModalControlRequest::Stop
    );
    let pause_then_stop = AtomicU8::new(NativeModalControlRequest::None as u8);
    record_native_modal_control_request(&pause_then_stop, StepAction::Pause);
    record_native_modal_control_request(&pause_then_stop, StepAction::Stop);
    assert_eq!(
        NativeModalControlRequest::from_atomic_value(pause_then_stop.load(Ordering::Relaxed)),
        NativeModalControlRequest::Stop
    );
    let stop_then_pause = AtomicU8::new(NativeModalControlRequest::None as u8);
    record_native_modal_control_request(&stop_then_pause, StepAction::Stop);
    record_native_modal_control_request(&stop_then_pause, StepAction::Pause);
    assert_eq!(
        NativeModalControlRequest::from_atomic_value(stop_then_pause.load(Ordering::Relaxed)),
        NativeModalControlRequest::Stop
    );

    let paused =
        NativeModalTerminalState::resolve(true, NativeModalControlRequest::Pause);
    assert_eq!(paused.run_status(), RunStatus::Paused);
    assert_eq!(
        paused.diagnostics_stop_reason(),
        Some("pause_requested")
    );
    assert_eq!(paused.partial_stop_reason(), Some("pause_requested"));

    let stopped =
        NativeModalTerminalState::resolve(true, NativeModalControlRequest::Stop);
    assert_eq!(stopped.run_status(), RunStatus::Cancelled);
    assert_eq!(
        stopped.diagnostics_stop_reason(),
        Some("cancel_requested")
    );
    assert_eq!(stopped.partial_stop_reason(), Some("cancelled"));

    let interrupted_without_step_action =
        NativeModalTerminalState::resolve(true, NativeModalControlRequest::None);
    assert_eq!(
        interrupted_without_step_action.run_status(),
        RunStatus::Cancelled
    );
    assert_eq!(
        interrupted_without_step_action.diagnostics_stop_reason(),
        Some("cancel_requested")
    );

    let completed = NativeModalTerminalState::resolve(false, NativeModalControlRequest::Pause);
    assert_eq!(completed.run_status(), RunStatus::Completed);
    assert_eq!(completed.diagnostics_stop_reason(), None);
    assert_eq!(completed.partial_stop_reason(), None);
}

#[test]
fn direct_floquet_pause_and_stop_metadata_match_checkpoint_receipts() {
    let plan = minimal_native_modal_plan();
    let mut provenance = ExecutionProvenance::default();
    provenance.execution_engine = "fem_eigen_cpu_native".to_string();
    provenance.precision = "double".to_string();

    for (terminal_state, expected_status, expected_diagnostics_reason, expected_partial_reason) in [
        (
            NativeModalTerminalState::Paused,
            "paused",
            "pause_requested",
            "pause_requested",
        ),
        (
            NativeModalTerminalState::Cancelled,
            "cancelled",
            "cancel_requested",
            "cancelled",
        ),
    ] {
        let mode_payload = b"complex mode vector bytes".to_vec();
        let mode_payload_sha256 =
            format!("sha256:{:x}", Sha256::digest(&mode_payload));
        let mode_field_id = "analysis:eigen:sample-0000:mode-0000";
        let mode_metadata_path = "eigen/modes/sample_0000/mode_0000.json";
        let mode_payload_path = "eigen/mode_fields/sample_0000/mode_0000/vector.bin";
        let selection_index = serde_json::json!({
            "schema_version": "eigen_mode_output_selection.v1",
            "payload_semantics": "full_complex_delta_m",
            "field_selections": [{
                "field": "mode",
                "sample_index": 0,
                "raw_mode_indices": [0],
            }],
            "payloads": [{
                "field": "mode",
                "sample_index": 0,
                "raw_mode_index": 0,
                "mode_field_id": mode_field_id,
                "metadata_path": mode_metadata_path,
                "payload_path": mode_payload_path,
                "payload_sha256": mode_payload_sha256.clone(),
            }],
        });
        let mode_selection_bytes = serde_json::to_vec_pretty(&selection_index).unwrap();
        let mut solver_diagnostics = serde_json::json!({
            "status": "ready",
            "complete": true,
        });
        apply_native_modal_terminal_diagnostics(&mut solver_diagnostics, terminal_state)
            .expect("terminal state should produce solver diagnostics");

        let spectrum = serde_json::json!({
            "schema_version": "eigen_spectrum.v2",
            "samples": [],
        });
        let spectrum_bytes = serde_json::to_vec_pretty(&spectrum).unwrap();
        let spectrum_revision = format!("sha256:{:x}", Sha256::digest(&spectrum_bytes));
        let manifest = serde_json::json!({
            "schema_version": "frequency_domain_manifest.v1",
            "status": "ready",
            "complete": true,
            "artifacts": {
                "spectrum_v2_path": "eigen/spectrum.v2.json",
                "mode_output_selection_path": "eigen/mode_output_selection.v1.json",
            },
            "cross_artifact_refs": [{
                "relation": "source_spectrum",
                "artifact": "eigen/spectrum.v2.json",
                "revision": spectrum_revision.clone(),
            }],
        });
        let mut artifacts = vec![
            json_artifact(
                "frequency_domain/manifest.v1.json",
                &manifest,
            )
            .unwrap(),
            AuxiliaryArtifact {
                relative_path: "eigen/spectrum.v2.json".to_string(),
                bytes: spectrum_bytes.clone(),
            },
            AuxiliaryArtifact {
                relative_path: "eigen/mode_output_selection.v1.json".to_string(),
                bytes: mode_selection_bytes.clone(),
            },
            json_artifact(
                mode_metadata_path,
                &serde_json::json!({
                    "sample_index": 0,
                    "raw_mode_index": 0,
                    "mode_field_id": mode_field_id,
                    "payload_sha256": mode_payload_sha256,
                    "requested_fields": ["mode"],
                    "field_output_selection_path": "eigen/mode_output_selection.v1.json",
                }),
            )
            .unwrap(),
            AuxiliaryArtifact {
                relative_path: mode_payload_path.to_string(),
                bytes: mode_payload.clone(),
            },
            json_artifact("eigen/diagnostics/solver.v1.json", &solver_diagnostics).unwrap(),
        ];
        append_native_modal_terminal_artifacts(&mut artifacts, terminal_state, 0, 1)
            .expect("terminal state should update and preserve its artifact manifest");

        let artifact = |path: &str| {
            artifacts
                .iter()
                .find(|artifact| artifact.relative_path == path)
                .unwrap_or_else(|| panic!("missing artifact {path}"))
        };
        let terminal_diagnostics: serde_json::Value =
            serde_json::from_slice(&artifact("eigen/diagnostics/solver.v1.json").bytes).unwrap();
        assert_eq!(terminal_diagnostics["status"], "interrupted");
        assert_eq!(terminal_diagnostics["complete"], false);
        assert_eq!(
            terminal_diagnostics["stop_reason"],
            expected_diagnostics_reason
        );
        let partial: serde_json::Value =
            serde_json::from_slice(&artifact("eigen/partial.v1.json").bytes).unwrap();
        assert_eq!(partial["complete"], false);
        assert_eq!(partial["stop_reason"], expected_partial_reason);
        let final_manifest: serde_json::Value =
            serde_json::from_slice(&artifact("frequency_domain/manifest.v1.json").bytes)
                .unwrap();
        assert_eq!(final_manifest["status"], "interrupted");
        assert_eq!(final_manifest["complete"], false);
        assert_eq!(
            final_manifest["artifacts"]["mode_output_selection_path"],
            "eigen/mode_output_selection.v1.json"
        );
        assert_eq!(
            artifact("eigen/mode_output_selection.v1.json").bytes.as_slice(),
            mode_selection_bytes.as_slice()
        );
        let final_selection: serde_json::Value = serde_json::from_slice(
            &artifact("eigen/mode_output_selection.v1.json").bytes,
        )
        .unwrap();
        assert_eq!(
            final_selection["field_selections"],
            serde_json::json!([{
                "field": "mode",
                "sample_index": 0,
                "raw_mode_indices": [0],
            }])
        );
        assert_eq!(
            final_selection["payloads"][0]["payload_sha256"],
            format!("sha256:{:x}", Sha256::digest(&artifact(mode_payload_path).bytes))
        );
        assert_eq!(
            artifact(mode_payload_path).bytes.as_slice(),
            mode_payload.as_slice()
        );
        assert_eq!(
            final_manifest["cross_artifact_refs"][0]["revision"],
            spectrum_revision
        );
        assert_eq!(
            final_manifest["cross_artifact_refs"][0]["revision"],
            format!("sha256:{:x}", Sha256::digest(&artifact("eigen/spectrum.v2.json").bytes))
        );

        let status = terminal_state.run_status();
        let result = native_modal_run_result(status, StepStats::default(), Vec::new());
        assert_eq!(result.status, status);
        assert_eq!(
            result.completion.as_ref().map(|completion| completion.status.as_str()),
            Some(expected_status)
        );
        let checkpoint_artifacts = super::single_k_checkpoint::
            interrupted_single_k_diagnostic_artifacts(
                0,
                [0.0, 0.0, 0.0],
                &plan,
                &artifacts,
                status,
                &provenance,
            )
            .expect("interrupted checkpoint receipt should preserve status and provenance");
        let checkpoint_manifest: serde_json::Value = serde_json::from_slice(
            &checkpoint_artifacts
                .iter()
                .find(|artifact| {
                    artifact.relative_path
                        == "eigen/diagnostics/raw_single_k/sample_0000/manifest.json"
                })
                .expect("checkpoint manifest is published")
                .bytes,
        )
        .unwrap();
        assert_eq!(checkpoint_manifest["run_status"], expected_status);
        assert_eq!(
            checkpoint_manifest["execution_provenance"],
            serde_json::to_value(&provenance).unwrap()
        );
        let partial_record = checkpoint_manifest["artifacts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|record| record["source_relative_path"] == "eigen/partial.v1.json")
            .expect("checkpoint receipt covers the terminal partial artifact bytes");
        let copied_partial_path = format!(
            "eigen/diagnostics/raw_single_k/sample_0000/{}",
            partial_record["relative_path"].as_str().expect("receipt records the copied path")
        );
        let copied_partial = checkpoint_artifacts
            .iter()
            .find(|artifact| artifact.relative_path == copied_partial_path)
            .expect("checkpoint retains the terminal partial artifact");
        assert_eq!(
            partial_record["sha256"],
            format!("{:x}", Sha256::digest(&copied_partial.bytes))
        );
    }
}

#[cfg(feature = "fem-gpu")]
#[test]
fn cpu_full_2x2_nonzero_floquet_window_uses_native_bloch_payload_artifact_path() {
    let mut plan = minimal_native_modal_plan();
    plan.operator.kind = fullmag_ir::EigenOperatorIR::Full2x2;
    plan.damping_policy = EigenDampingPolicyIR::Ignore;
    plan.count = 2;
    plan.target = fullmag_ir::EigenTargetIR::FrequencyWindow {
        frequency_min_hz: 1.0e8,
        frequency_max_hz: 5.0e9,
    };
    plan.external_field = Some([39_789.0, 0.0, 0.0]);
    add_x_floquet_pair_to_plan(&mut plan);

    let run = execute_cpu_fem_eigen(
        &plan,
        &[
            OutputIR::EigenSpectrum {
                quantity: "eigenfrequency".to_string(),
                scope: None,
                fourier_projection: None,
            },
            OutputIR::EigenMode {
                field: "mode".to_string(),
                all_modes: false,
                indices: vec![0],
                branches: vec![],
                sample_selector: None,
                profile: fullmag_ir::ModalStorageProfileIR::Scientific,
                legacy_export: false,
            },
        ],
    )
    .expect("eligible nonzero-k Floquet window should use native Bloch/Floquet modal production");

    let summary = run
        .auxiliary_artifacts
        .iter()
        .find(|artifact| artifact.relative_path == "eigen/metadata/eigen_summary.json")
        .expect("native modal path must publish eigen summary");
    let summary_json: serde_json::Value =
        serde_json::from_slice(&summary.bytes).expect("summary should be JSON");
    assert_eq!(
        summary_json
            .get("solver_backend")
            .and_then(|value| value.as_str()),
        Some("native_fem_modal_eigen")
    );
    let diagnostics = summary_json
        .get("solver_diagnostics")
        .expect("native summary should carry solver diagnostics");
    assert_eq!(
        diagnostics
            .get("execution_lane")
            .and_then(|value| value.as_str()),
        Some("production_cpu")
    );
    assert_eq!(
        diagnostics
            .get("operator_diagnostics")
            .and_then(|value| value.get("payload_kind"))
            .and_then(|value| value.as_str()),
        Some("bloch_floquet_tangent_operator")
    );
    assert_eq!(
        diagnostics
            .get("floquet_periodic_pair_count")
            .and_then(|value| value.as_u64()),
        Some(1)
    );
    assert_eq!(
        diagnostics
            .get("modal_periodic_pair_contract_available")
            .and_then(|value| value.as_bool()),
        Some(true)
    );
    assert!(
        diagnostics
            .get("production_cpu_rejection_reason")
            .and_then(|value| value.as_str())
            .is_none(),
        "{}",
        diagnostics
    );
}

#[test]
fn native_cpu_modal_window_accepts_floquet_gamma_with_pair_payload() {
    let mut plan = minimal_native_modal_plan();
    plan.operator.kind = fullmag_ir::EigenOperatorIR::Full2x2;
    plan.damping_policy = EigenDampingPolicyIR::Ignore;
    plan.target = fullmag_ir::EigenTargetIR::FrequencyWindow {
        frequency_min_hz: 1.0e8,
        frequency_max_hz: 5.0e9,
    };
    add_x_floquet_pair_to_plan(&mut plan);
    plan.k_sampling = Some(KSamplingIR::Single {
        k_vector: [0.0, 0.0, 0.0],
    });

    assert!(
            native_cpu_modal_window_enabled(&plan),
            "Floquet gamma samples with periodic pair metadata must use the same native Bloch/Floquet payload path as nonzero-k samples so production k-paths do not mix reference and production samples"
        );
    assert_eq!(native_cpu_modal_window_rejection_reason(&plan), None);
}

#[cfg(feature = "fem-gpu")]
#[test]
fn cpu_full_2x2_frequency_window_progress_and_provenance_report_shift_invert() {
    let mut plan = minimal_native_modal_plan();
    plan.operator.kind = fullmag_ir::EigenOperatorIR::Full2x2;
    plan.damping_policy = EigenDampingPolicyIR::Ignore;
    plan.k_sampling = None;
    plan.count = 4;
    plan.target = fullmag_ir::EigenTargetIR::FrequencyWindow {
        frequency_min_hz: 1.0e3,
        frequency_max_hz: 5.0e6,
    };

    let mut progress_events = Vec::<FemEigenProgress>::new();
    let mut progress = |event: FemEigenProgress| {
        progress_events.push(event);
        StepAction::Continue
    };
    let run = execute_cpu_fem_eigen_with_progress(
        &plan,
        &[OutputIR::EigenSpectrum {
            quantity: "eigenfrequency".to_string(),
            scope: None,
            fourier_projection: None,
        }],
        &mut progress,
    )
    .expect("native full 2x2 frequency window should solve with shift-invert");

    assert!(
        progress_events
            .iter()
            .any(|event| event.phase == "solving_native_shift_invert"
                && event.solver_kind == "slepc_multi_shift_invert_production_cpu_dense"),
        "{progress_events:?}"
    );
    assert!(
        progress_events
            .iter()
            .all(|event| event.solver_kind != "contour_interval_production_cpu_dense"),
        "{progress_events:?}"
    );
    assert_eq!(
        run.provenance.execution_engine,
        "native_fem_modal_eigen/slepc_multi_shift_invert_production_cpu_dense"
    );
}

#[test]
fn equilibrium_artifact_loader_requires_certified_v7_contract() {
    let path = std::env::temp_dir().join(format!(
        "fullmag-eigen-equilibrium-v7-{}.json",
        std::process::id()
    ));
    let completion_sha256 =
        "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    let mut artifact = serde_json::json!({
        "schema_version": "equilibrium_artifact.v7",
        "accepted_for_linearization": true,
        "acceptance_certificate": {
            "criterion": "energy",
            "metric_kind": "total_energy_plateau_range_j",
            "metric_value": 8e-13,
            "threshold": 1e-12,
            "unit": "J",
            "status": "completed",
            "converged": true,
            "stop_reason": "energy",
            "completion_sha256": completion_sha256,
        },
        "completion_sha256": completion_sha256,
        "producer_run_id": "run:eq", "mesh_signature": format!("sha256:{}", "1".repeat(64)),
        "material_signature": format!("sha256:{}", "2".repeat(64)), "physics_signature": format!("sha256:{}", "3".repeat(64)),
        "boundary_signature": format!("sha256:{}", "4".repeat(64)), "static_demag_signature": format!("sha256:{}", "5".repeat(64)),
        "m0": [[0.0, 0.0, 1.0]], "h_eff0_a_per_m": [[0.0, 0.0, 1.0]],
        "h_demag0_a_per_m": [[0.0, 0.0, 0.0]], "phi0_a": [0.0],
        "phi0_requirement": "required_for_restart_or_provenance",
        "observables": {"max_torque_Apm": 0.4, "max_torque_T": 5.026548245743669e-7, "max_torque_relative": 3.2e-5},
        "representation_integrity": {"m0_norm_tolerance": 1e-10},
        "periodic_mesh_certificate": {"schema_version": "periodic_mesh_certificate.v6", "certificate_id": "periodic_mesh_certificate.v6:cert", "content_sha256": "sha256:cert", "certificate": {"certificate_status": "accepted"}}
    });
    let content_sha256 =
        shared_domain_content_digest("equilibrium_artifact_v7", &artifact).unwrap();
    artifact["content_sha256"] = serde_json::json!(content_sha256);
    artifact["equilibrium_id"] = serde_json::json!(format!(
        "equilibrium_artifact.v7:{}",
        content_sha256.strip_prefix("sha256:").unwrap()
    ));
    std::fs::write(&path, artifact.to_string()).unwrap();
    assert_eq!(
        load_certified_equilibrium_artifact(path.to_str().unwrap(), 1)
            .unwrap()
            .m0,
        vec![[0.0, 0.0, 1.0]]
    );

    let mut canonical_artifact = artifact.clone();
    canonical_artifact["schema_version"] = serde_json::json!("equilibrium_artifact.v8");
    canonical_artifact["material_identity_kind"] =
        serde_json::json!("canonical_equilibrium_material.v2");
    canonical_artifact["material_provenance_signature"] =
        serde_json::json!(format!("sha256:{}", "a".repeat(64)));
    canonical_artifact["material_provenance_scope"] = serde_json::json!("materialization_plan");
    let seal_v8 = |mut value: serde_json::Value| {
        let object = value.as_object_mut().unwrap();
        object.remove("content_sha256");
        object.remove("equilibrium_id");
        let digest = shared_domain_content_digest("equilibrium_artifact_v8", &value).unwrap();
        value["content_sha256"] = serde_json::json!(digest);
        value["equilibrium_id"] = serde_json::json!(format!(
            "equilibrium_artifact.v8:{}",
            digest.strip_prefix("sha256:").unwrap()
        ));
        value
    };
    canonical_artifact = seal_v8(canonical_artifact);
    std::fs::write(&path, canonical_artifact.to_string()).unwrap();
    assert_eq!(
        load_certified_equilibrium_artifact(path.to_str().unwrap(), 1)
            .unwrap()
            .value,
        canonical_artifact
    );
    for field in [
        "material_signature",
        "material_identity_kind",
        "material_provenance_signature",
        "material_provenance_scope",
    ] {
        let mut invalid = canonical_artifact.clone();
        invalid.as_object_mut().unwrap().remove(field);
        std::fs::write(&path, seal_v8(invalid).to_string()).unwrap();
        assert!(load_certified_equilibrium_artifact(path.to_str().unwrap(), 1).is_err());
    }
    for (field, invalid_value) in [
        ("material_identity_kind", "raw"),
        ("material_provenance_scope", "original_authored_relaxation"),
        ("material_provenance_signature", "sha256:not-a-digest"),
        ("material_signature", "sha256:ABC"),
    ] {
        let mut invalid = canonical_artifact.clone();
        invalid[field] = serde_json::json!(invalid_value);
        std::fs::write(&path, seal_v8(invalid).to_string()).unwrap();
        assert!(load_certified_equilibrium_artifact(path.to_str().unwrap(), 1).is_err());
    }
    let mut masqueraded_legacy = artifact.clone();
    masqueraded_legacy["material_identity_kind"] =
        serde_json::json!("canonical_equilibrium_material.v2");
    std::fs::write(&path, masqueraded_legacy.to_string()).unwrap();
    assert!(load_certified_equilibrium_artifact(path.to_str().unwrap(), 1).is_err());

    let mut invalid_cases = Vec::new();
    invalid_cases.push(serde_json::json!([[0.0, 0.0, 1.0]]));
    let mut v6 = artifact.clone();
    v6["schema_version"] = serde_json::json!("equilibrium_artifact.v6");
    invalid_cases.push(v6.clone());
    let mut missing_acceptance = artifact.clone();
    missing_acceptance
        .as_object_mut()
        .unwrap()
        .remove("acceptance_certificate");
    invalid_cases.push(missing_acceptance);
    let mut incoherent_unit = artifact.clone();
    incoherent_unit["acceptance_certificate"]["unit"] = serde_json::json!("A/m");
    invalid_cases.push(incoherent_unit);
    let mut unsatisfied = artifact.clone();
    unsatisfied["acceptance_certificate"]["metric_value"] = serde_json::json!(2e-12);
    invalid_cases.push(unsatisfied);
    let mut mismatched_completion = artifact.clone();
    mismatched_completion["completion_sha256"] =
        serde_json::json!(format!("sha256:{}", "c".repeat(64)));
    invalid_cases.push(mismatched_completion);

    for invalid in invalid_cases {
        std::fs::write(&path, invalid.to_string()).unwrap();
        assert!(load_certified_equilibrium_artifact(path.to_str().unwrap(), 1).is_err());
    }

    std::fs::write(&path, v6.to_string()).unwrap();
    let error = load_certified_equilibrium_artifact(path.to_str().unwrap(), 1).unwrap_err();
    assert!(error.message.contains(
            "equilibrium_artifact_v6_uncertified: rerun relaxation or migrate with source completion evidence"
        ));
    std::fs::remove_file(path).unwrap();
}

#[test]
fn equilibrium_artifact_v7_loader_rejects_payload_tamper() {
    let path = std::env::temp_dir().join(format!(
        "fullmag-eigen-equilibrium-v7-tamper-{}.json",
        std::process::id()
    ));
    let completion_sha256 = format!("sha256:{}", "0".repeat(64));
    let mut artifact = serde_json::json!({
        "schema_version": "equilibrium_artifact.v7",
        "accepted_for_linearization": true,
        "acceptance_certificate": {
            "criterion": "torque", "metric_kind": "max_torque_apm",
            "metric_value": 0.4, "threshold": 0.5, "unit": "A/m",
            "status": "completed", "converged": true, "stop_reason": "torque",
            "completion_sha256": completion_sha256,
        },
        "completion_sha256": completion_sha256,
        "producer_run_id": "run:eq", "mesh_signature": format!("sha256:{}", "1".repeat(64)),
        "material_signature": format!("sha256:{}", "2".repeat(64)), "physics_signature": format!("sha256:{}", "3".repeat(64)),
        "boundary_signature": format!("sha256:{}", "4".repeat(64)), "static_demag_signature": format!("sha256:{}", "5".repeat(64)),
        "m0": [[0.0, 0.0, 1.0]], "h_eff0_a_per_m": [[0.0, 0.0, 1.0]],
        "h_demag0_a_per_m": [[0.0, 0.0, 0.0]], "phi0_a": [0.0],
        "phi0_requirement": "required_for_restart_or_provenance",
        "observables": {"max_torque_Apm": 0.4, "max_torque_T": 5.026548245743669e-7, "max_torque_relative": 3.2e-5},
        "representation_integrity": {"m0_norm_tolerance": 1e-10},
        "periodic_mesh_certificate": {"schema_version": "periodic_mesh_certificate.v6", "certificate_id": "periodic_mesh_certificate.v6:cert", "content_sha256": "sha256:cert", "certificate": {"certificate_status": "accepted"}}
    });
    let content_sha256 =
        shared_domain_content_digest("equilibrium_artifact_v7", &artifact).unwrap();
    artifact["content_sha256"] = serde_json::json!(content_sha256);
    artifact["equilibrium_id"] = serde_json::json!(format!(
        "equilibrium_artifact.v7:{}",
        content_sha256.strip_prefix("sha256:").unwrap()
    ));

    artifact["m0"] = serde_json::json!([[0.0, 1.0, 0.0]]);
    std::fs::write(&path, artifact.to_string()).unwrap();
    let error = load_certified_equilibrium_artifact(path.to_str().unwrap(), 1)
        .expect_err("tampering after digest creation must fail closed");
    assert!(error.message.contains("content_sha256"));
    std::fs::remove_file(path).unwrap();
}

#[test]
fn equilibrium_artifact_v7_loader_rejects_arbitrary_declared_hash_and_id() {
    let path = std::env::temp_dir().join(format!(
        "fullmag-eigen-equilibrium-v7-forged-{}.json",
        std::process::id()
    ));
    let completion_sha256 = format!("sha256:{}", "0".repeat(64));
    let forged_sha256 = format!("sha256:{}", "f".repeat(64));
    let artifact = serde_json::json!({
        "schema_version": "equilibrium_artifact.v7",
        "accepted_for_linearization": true,
        "acceptance_certificate": {
            "criterion": "torque", "metric_kind": "max_torque_apm",
            "metric_value": 0.4, "threshold": 0.5, "unit": "A/m",
            "status": "completed", "converged": true, "stop_reason": "torque",
            "completion_sha256": completion_sha256,
        },
        "completion_sha256": completion_sha256,
        "producer_run_id": "run:eq", "content_sha256": forged_sha256,
        "equilibrium_id": format!("equilibrium_artifact.v7:{}", "f".repeat(64)),
        "mesh_signature": format!("sha256:{}", "1".repeat(64)),
        "material_signature": format!("sha256:{}", "2".repeat(64)), "physics_signature": format!("sha256:{}", "3".repeat(64)),
        "boundary_signature": format!("sha256:{}", "4".repeat(64)), "static_demag_signature": format!("sha256:{}", "5".repeat(64)),
        "m0": [[0.0, 0.0, 1.0]], "h_eff0_a_per_m": [[0.0, 0.0, 1.0]],
        "h_demag0_a_per_m": [[0.0, 0.0, 0.0]], "phi0_a": [0.0],
        "phi0_requirement": "required_for_restart_or_provenance",
        "observables": {"max_torque_Apm": 0.4, "max_torque_T": 5.026548245743669e-7, "max_torque_relative": 3.2e-5},
        "representation_integrity": {"m0_norm_tolerance": 1e-10},
        "periodic_mesh_certificate": {"schema_version": "periodic_mesh_certificate.v6", "certificate_id": "periodic_mesh_certificate.v6:cert", "content_sha256": "sha256:cert", "certificate": {"certificate_status": "accepted"}}
    });

    std::fs::write(&path, artifact.to_string()).unwrap();
    let error = load_certified_equilibrium_artifact(path.to_str().unwrap(), 1)
        .expect_err("a self-consistent but arbitrary declared hash/id must fail closed");
    assert!(error.message.contains("content_sha256"));
    std::fs::remove_file(path).unwrap();
}

#[test]
fn sparse_shared_domain_mass_preserves_dense_reference_and_full_node_weights() {
    use super::eigen_mass_metric::{ModalMassMetric, SharedDomainSparseMass};
    let mut plan = minimal_native_modal_plan();
    add_minimal_shared_domain_periodic_airbox(&mut plan);
    let topology = MeshTopology::from_ir(&plan.mesh).unwrap();
    let full_reduction = full_physical_magnetic_reduction_map(&topology);
    let full = assemble_tangent_mass_matrix(&topology, &full_reduction);
    let (dense, active, classes, count) =
        reduced_shared_domain_tangent_mass(&topology, &full).unwrap();
    let phases = vec![Complex64::new(1.0, 0.0); topology.n_nodes];
    let sparse =
        SharedDomainSparseMass::from_topology(&topology, &classes, count, &phases).unwrap();
    let q: Vec<_> = (0..dense.nrows())
        .map(|i| Complex64::new((i + 1) as f64, (i % 3) as f64))
        .collect();
    let expected = complex_block_mass_norm(&dense, &q);
    let actual = sparse.quadratic_form(&q);
    assert!((actual - expected).norm() <= expected.norm() * 1e-13);
    assert_eq!(active, sparse.active_nodes);
    let weights =
        node_mass_weights_from_tangent_mass(&full, full_reduction.active_nodes.len()).unwrap();
    for (a, b) in weights.iter().zip(&sparse.node_diagonal_weights) {
        assert!((a - b).abs() <= a.abs() * 1e-13);
    }
}

#[test]
fn eigen_path_mass_weights_sum_physical_nodes_into_floquet_classes() {
    let mut plan = minimal_native_modal_plan();
    add_minimal_shared_domain_periodic_airbox(&mut plan);
    plan.k_sampling = Some(KSamplingIR::Single {
        k_vector: [1.0e6, 0.0, 0.0],
    });
    let topology = MeshTopology::from_ir(&plan.mesh).expect("test mesh is valid");
    let reduction = build_reduction_map(&topology, &plan.spin_wave_bc, plan.k_sampling.as_ref())
        .expect("Floquet reduction should be valid");
    let physical_nodes = topology
        .magnetic_node_volumes
        .iter()
        .enumerate()
        .filter_map(|(node, volume)| (*volume > 0.0).then_some(node))
        .collect::<Vec<_>>();
    assert!(reduction.active_nodes.len() < physical_nodes.len());
    let physical_weights = (1..=physical_nodes.len())
        .map(|value| value as f64)
        .collect::<Vec<_>>();

    let reduced = super::eigen_path::eigen_path_reduced_node_mass_weights(
        &topology,
        &reduction,
        &physical_weights,
    )
    .expect("physical FE weights should reduce onto Floquet classes");
    let mut expected = vec![0.0; reduction.active_nodes.len()];
    for (node, weight) in physical_nodes.into_iter().zip(physical_weights) {
        expected[reduction.node_map[node].expect("magnetic node should map to a class")] += weight;
    }
    assert_eq!(reduced, expected);
    assert!((reduced.iter().sum::<f64>() - expected.iter().sum::<f64>()).abs() < f64::EPSILON);
}

#[test]
fn eigen_path_returns_typed_partial_for_stop_and_pause_before_single_k_execution() {
    for (action, expected_status, expected_reason) in [
        (StepAction::Stop, RunStatus::Cancelled, "cancelled"),
        (StepAction::Pause, RunStatus::Paused, "pause_requested"),
    ] {
        let mut plan = minimal_native_modal_plan();
        plan.k_sampling = Some(KSamplingIR::Path {
            points: vec![
                fullmag_ir::KPointIR {
                    label: Some("Gamma".into()),
                    k_vector: [0.0; 3],
                },
                fullmag_ir::KPointIR {
                    label: Some("X".into()),
                    k_vector: [1.0, 0.0, 0.0],
                },
            ],
            samples_per_segment: vec![1],
            closed: false,
        });
        let mut phases = Vec::new();
        let mut callback = |event: FemEigenProgress| {
            phases.push(event.phase);
            action
        };
        let run = crate::dispatch::execute_fem_eigen_with_progress(
            PlannedFemEigenExecution::legacy(FemEigenExecutionLane::Cpu),
            &plan,
            &[],
            &mut callback,
        )
        .expect("active runtime control should return a typed partial result");

        assert_eq!(run.result.status, expected_status);
        assert_eq!(phases, vec!["preparing_k_path_sample"]);
        let partial_artifact = run
            .auxiliary_artifacts
            .iter()
            .find(|artifact| artifact.relative_path == "eigen/partial.v1.json")
            .expect("interrupted path should publish a partial diagnostic");
        let raw_partial = run
            .auxiliary_artifacts
            .iter()
            .find(|artifact| {
                artifact
                    .relative_path
                    .starts_with("eigen/diagnostics/raw_single_k/sample_0000/")
                    && artifact
                        .relative_path
                        .ends_with("/artifacts/eigen/partial.v1.json")
            })
            .expect("interrupted single-k partial diagnostic remains sample-namespaced");
        assert_eq!(partial_artifact.bytes, raw_partial.bytes);
        let partial: serde_json::Value =
            serde_json::from_slice(&partial_artifact.bytes).unwrap();
        assert_eq!(partial["complete"], false);
        assert_eq!(partial["stop_reason"], expected_reason);
        assert_eq!(partial["preserved_mode_count"], 0);
        assert!(run
            .auxiliary_artifacts
            .iter()
            .all(|artifact| artifact.relative_path != "eigen/spectrum.json"));
    }
}

#[test]
fn bias_field_path_requires_producer_identity_before_relaxation() {
    let mut plan = minimal_native_modal_plan();
    plan.k_sampling = Some(KSamplingIR::Path {
        points: vec![
            fullmag_ir::KPointIR {
                label: Some("Gamma".into()),
                k_vector: [0.0; 3],
            },
            fullmag_ir::KPointIR {
                label: Some("X".into()),
                k_vector: [1.0e6, 0.0, 0.0],
            },
        ],
        samples_per_segment: vec![1],
        closed: false,
    });
    plan.bias_field_samples = vec![
        bias_field_sample(
            0,
            [20_000.0, 0.0, 0.0],
            fullmag_ir::BiasFieldSweepEquilibriumPolicyIR::RelaxEach,
            fullmag_ir::BiasFieldSweepContinuationSeedIR::InitialState,
        ),
        bias_field_sample(
            1,
            [25_000.0, 0.0, 0.0],
            fullmag_ir::BiasFieldSweepEquilibriumPolicyIR::RelaxEach,
            fullmag_ir::BiasFieldSweepContinuationSeedIR::InitialState,
        ),
    ];
    let mut callback = |_event: FemEigenProgress| StepAction::Continue;
    let error = crate::dispatch::execute_fem_eigen_with_progress(
        PlannedFemEigenExecution::legacy(FemEigenExecutionLane::Cpu),
        &plan,
        &[],
        &mut callback,
    )
    .expect_err("a physical bias-field path without producer identity must fail closed");
    assert!(
        error
            .message
            .contains("fem_bias_field_relaxation_missing_producer_stage_identity"),
        "unexpected pre-identity failure: {}",
        error.message
    );
}

#[test]
fn certified_artifact_publication_rejects_unknown_or_mixed_schema_pairs() {
    assert_eq!(
        certified_equilibrium_artifact_filenames(
            Some("equilibrium_artifact.v7"),
            Some("LinearizationState.v6")
        )
        .unwrap(),
        (
            "equilibrium_artifact.v7.json",
            "linearization_state.v6.json"
        )
    );
    assert_eq!(
        certified_equilibrium_artifact_filenames(
            Some("equilibrium_artifact.v8"),
            Some("LinearizationState.v7")
        )
        .unwrap(),
        (
            "equilibrium_artifact.v8.json",
            "linearization_state.v7.json"
        )
    );
    for pair in [
        (None, None),
        (Some("equilibrium_artifact.v8"), None),
        (
            Some("equilibrium_artifact.v8"),
            Some("LinearizationState.v6"),
        ),
        (
            Some("equilibrium_artifact.v7"),
            Some("LinearizationState.v7"),
        ),
        (Some("unknown"), Some("LinearizationState.v6")),
    ] {
        assert!(certified_equilibrium_artifact_filenames(pair.0, pair.1).is_err());
    }
}

#[test]
fn consumer_plan_snapshot_uses_the_identity_digest_preimage_bytes() {
    let plan = minimal_native_modal_plan();
    let (bytes, digest) = consumer_plan_snapshot_bytes_and_sha256(&plan).unwrap();
    assert_eq!(bytes, serde_json::to_vec(&plan).unwrap());
    assert_eq!(
        digest,
        shared_domain_content_digest("linearization_identity.consumer_plan", &plan).unwrap()
    );
    let mut modified = bytes.clone();
    modified.push(b' ');
    assert_ne!(digest, format!("sha256:{:x}", Sha256::digest(&modified)));
}

#[test]
fn complex_modal_normalization_uses_one_scale_below_the_historical_floor() {
    let vector = [Complex64::new(1.0, 0.0)];
    let mass = vec![vec![Complex64::new(1.0e-40, 0.0)]];
    let (normalized, scale) =
        normalize_complex_mode_and_scale(&vector, &mass, &EigenNormalizationIR::UnitL2).unwrap();
    assert!((scale / 1.0e-20 - 1.0).abs() < 1.0e-14);
    assert!((complex_mass_norm(&mass, &normalized).re - 1.0).abs() < 1.0e-14);
    // A coupled potential proportional to q must retain the same ratio.
    let potential = Complex64::new(3.0, -2.0) / scale;
    assert!((potential / normalized[0] - Complex64::new(3.0, -2.0)).norm() < 1.0e-14);
    let block_mass = DMatrix::from_element(1, 1, 1.0e-40);
    let mut block = vector.to_vec();
    let block_scale =
        normalize_complex_block_mode(&mut block, &block_mass, EigenNormalizationIR::UnitL2)
            .unwrap();
    assert_eq!(block_scale, scale);
    assert_eq!(block, normalized);
}

#[test]
fn complex_modal_normalization_rejects_invalid_norms_and_preserves_input() {
    let unit = [Complex64::new(1.0, 0.0)];
    for value in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        let mass = vec![vec![Complex64::new(value, 0.0)]];
        assert!(normalize_complex_mode(&unit, &mass, &EigenNormalizationIR::UnitL2).is_err());
        let mut block = unit.to_vec();
        let block_mass = DMatrix::from_element(1, 1, value);
        assert!(normalize_complex_block_mode(
            &mut block,
            &block_mass,
            EigenNormalizationIR::UnitL2
        )
        .is_err());
        assert_eq!(block, unit);
    }
    let mass = vec![vec![Complex64::new(1.0, 0.0)]];
    for normalization in [
        EigenNormalizationIR::UnitL2,
        EigenNormalizationIR::UnitMaxAmplitude,
    ] {
        assert!(
            normalize_complex_mode(&[Complex64::new(0.0, 0.0)], &mass, &normalization).is_err()
        );
        assert!(
            normalize_complex_mode(&[Complex64::new(f64::NAN, 0.0)], &mass, &normalization)
                .is_err()
        );
        assert!(normalize_complex_mode(&unit, &[], &normalization).is_err());
    }
}

#[test]
fn coupled_potential_normalization_rejects_overflow_after_scaling() {
    let finite_potential = [Complex64::new(1.0e308, 0.0)];
    assert!(normalize_complex_vector_with_scale(&finite_potential, 1.0e-20).is_err());
    let valid = [Complex64::new(3.0, -2.0)];
    let normalized = normalize_complex_vector_with_scale(&valid, 1.0e-20).unwrap();
    assert!(normalized[0].re.is_finite() && normalized[0].im.is_finite());
}


#[test]
fn complex_modal_norm_interval_rejects_meaningful_imaginary_mass() {
    let q = [Complex64::new(1.0, 0.0)];
    let mass = vec![vec![Complex64::new(1.0, 1.0e-3)]];
    assert!(super::eigen_solve::normalize_complex_mode_and_scale(
        &q, &mass, &EigenNormalizationIR::UnitL2).is_err());
}

#[test]
fn complex_modal_norm_interval_accepts_small_positive_subnormal_without_a_floor() {
    let q = [Complex64::new(1.0, 0.0)];
    let norm = f64::MIN_POSITIVE * 0.5;
    let mass = vec![vec![Complex64::new(norm, 0.0)]];
    let (_, scale) = super::eigen_solve::normalize_complex_mode_and_scale(
        &q, &mass, &EigenNormalizationIR::UnitL2).unwrap();
    assert_eq!(scale, norm.sqrt());
}

#[test]
fn complex_modal_norm_interval_rejects_uncertain_positive_cancellation() {
    let q = [Complex64::new(1.0, 0.0), Complex64::new(1.0, 0.0)];
    let mass = vec![
        vec![Complex64::new(1.0e16, 0.0), Complex64::new(-1.0e16, 0.0)],
        vec![Complex64::new(-1.0e16, 0.0), Complex64::new(1.0e16 + 2.0, 0.0)],
    ];
    // The exact stored-input quadratic is positive, but cancellation leaves
    // its sign uncertified by the outward enclosure. No floor or guessed epsilon.
    assert!(super::eigen_solve::normalize_complex_mode_and_scale(
        &q, &mass, &EigenNormalizationIR::UnitL2).is_err());
}

#[test]
fn complex_modal_norm_interval_rejects_rectangular_metric_atomically() {
    let mut q = vec![Complex64::new(1.0, 1.0)];
    let before = q.clone();
    let metric = DMatrix::<f64>::from_row_slice(1, 2, &[1.0, 0.0]);
    assert!(super::eigen_native_result::normalize_complex_block_mode(
        &mut q, &metric, EigenNormalizationIR::UnitL2).is_err());
    assert_eq!(q, before);
}


#[test]
fn spectrum_quantity_manual_single_k_planned_entry_rejects_before_callbacks() {
    let plan = bounded_k0_execution_plan();
    let resolution = exact_k0_resolution(fullmag_ir::ExecutionDevice::Cpu);
    let execution = resolve_fem_eigen_execution_resolution(&plan, Some(&resolution))
        .expect("bounded single-k CPU resolution should be accepted")
        .expect("bounded single-k CPU resolution should produce a planned execution");
    let outputs = [OutputIR::EigenSpectrum {
        quantity: "frequency_hz".to_string(),
        scope: None,
        fourier_projection: None,
    }];
    let before = outputs.clone();
    let callback_count = std::sync::atomic::AtomicUsize::new(0);
    let mut callback = |_event: FemEigenProgress| {
        callback_count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        StepAction::Continue
    };

    let error = execute_planned_fem_eigen_with_progress(
        execution,
        &plan,
        &outputs,
        &mut callback,
    )
    .expect_err("manual single-k runner entry must reject noncanonical spectrum quantity");

    assert!(
        error.message.contains("eigen_spectrum quantity")
            && error.message.contains("unsupported"),
        "expected the spectrum contract error before equilibrium/provider work, got {}",
        error.message
    );
    assert_eq!(
        callback_count.load(std::sync::atomic::Ordering::Relaxed),
        0,
        "invalid output must not emit progress"
    );
    assert_eq!(outputs, before, "selection validation must not mutate inputs");
}


fn eigen_diagnostics_native_mode_fixture() -> NativeModalEigenpair {
    let mut vector = vec![Complex64::new(0.0, 0.0); 8];
    vector[0] = Complex64::new(1.0, 0.0);
    NativeModalEigenpair {
        cluster_id: 0,
        frequency_hz: 1.25e9,
        omega_rad_s: std::f64::consts::TAU * 1.25e9,
        eigenvalue_real: 0.0,
        eigenvalue_imag: std::f64::consts::TAU * 1.25e9,
        residual_absolute_l2: Some(1.25e-5),
        residual_relative_l2: 2.5e-8,
        residual_linf: Some(3.75e-4),
        mass_norm: 1.0,
        block_residual_q: 2.5e-8,
        block_residual_phi: 0.0,
        block_residual_gauge: None,
        backend_reported_residual: Some(2.5e-8),
        vector,
        q_vector: Vec::new(),
        phi_vector: Vec::new(),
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
    }
}

fn eigen_diagnostics_only_native_modal_artifacts(outputs: &[OutputIR]) -> Vec<AuxiliaryArtifact> {
    let plan = minimal_native_modal_plan();
    let equilibrium = plan.equilibrium_magnetization.clone();
    let active_nodes = (0..equilibrium.len()).collect::<Vec<_>>();
    let reduction = ReductionMap {
        active_nodes: active_nodes.clone(),
        node_map: active_nodes.iter().copied().map(Some).collect(),
        node_phases: vec![Complex64::new(1.0, 0.0); equilibrium.len()],
        complex_reduction: false,
    };
    let bases = tangent_bases(&equilibrium);
    let modes = vec![eigen_diagnostics_native_mode_fixture()];
    let mass_weights = vec![1.0; equilibrium.len()];

    super::eigen_native_artifacts::native_modal_artifacts(
        &plan,
        outputs,
        &equilibrium,
        &reduction,
        &bases,
        &modes,
        Some(&mass_weights),
        serde_json::json!({
            "solver_model": "native_modal_diagnostics_fixture",
            "solver_adapter": "native_modal_diagnostics_fixture",
            "production_solver_available": true,
        }),
        0,
        None,
        None,
        None,
        None,
        0,
        None,
    )
    .expect("native modal publisher should emit diagnostics artifacts")
}

fn eigen_diagnostics_published_json(
    artifacts: &[AuxiliaryArtifact],
    relative_path: &str,
) -> serde_json::Value {
    let artifact = artifacts
        .iter()
        .find(|artifact| artifact.relative_path == relative_path)
        .unwrap_or_else(|| panic!("expected published artifact {relative_path}"));
    serde_json::from_slice(&artifact.bytes)
        .unwrap_or_else(|error| panic!("{relative_path} should be JSON: {error}"))
}

fn assert_eigen_diagnostics_only_artifacts(artifacts: &[AuxiliaryArtifact]) {
    assert!(
        artifacts.iter().any(|artifact| {
            artifact.relative_path == "eigen/diagnostics/solver.v1.json"
        }),
        "mandatory raw solver diagnostics must remain published"
    );
    assert!(
        artifacts.iter().all(|artifact| {
            !matches!(
                artifact.relative_path.as_str(),
                "eigen/spectrum.json" | "eigen/spectrum.v2.json" | "eigen/spectrum.v3.json"
            ) && !artifact.relative_path.starts_with("eigen/modes/")
        }),
        "diagnostics-only output must not publish a spectrum or per-mode fields"
    );
}

#[test]
fn eigen_diagnostics_native_modal_publisher_all_false_preserves_counts_without_mode_fields() {
    let outputs = [OutputIR::EigenDiagnostics {
        include_tracking: false,
        include_residuals: false,
        include_overlaps: false,
        include_tangent_leakage: false,
        include_orthogonality: false,
    }];
    let artifacts = eigen_diagnostics_only_native_modal_artifacts(&outputs);
    assert_eigen_diagnostics_only_artifacts(&artifacts);

    let diagnostics = eigen_diagnostics_published_json(&artifacts, "eigen/diagnostics.v2.json");
    assert_eq!(diagnostics["schema_version"], "eigen_diagnostics.v2");
    assert_eq!(diagnostics["sample_count"], 1);
    assert_eq!(diagnostics["mode_count"], 1);
    assert_eq!(diagnostics["dispersion"]["mode_count_requested"], 6);
    for section_name in [
        "tracking",
        "residuals",
        "overlaps",
        "tangent_leakage",
        "orthogonality",
    ] {
        let section = &diagnostics[section_name];
        assert_eq!(section["status"], "not_requested", "{section_name}");
        assert_eq!(section["available"], false, "{section_name}");
        assert!(section["data"].is_null(), "{section_name}");
    }

    let raw = eigen_diagnostics_published_json(&artifacts, "eigen/diagnostics/solver.v1.json");
    assert_eq!(raw["solver_model"], "native_modal_diagnostics_fixture");
    assert_eq!(raw["mode_count"], 1);
    assert_eq!(raw["requested_mode_count"], 6);
    assert!(raw.get("method_evidence").is_none());
    let manifest = eigen_diagnostics_published_json(&artifacts, "frequency_domain/manifest.v1.json");
    assert!(manifest.get("method_evidence").is_none());
}

#[test]
fn eigen_diagnostics_native_modal_publisher_emits_enabled_residual_and_leakage_records() {
    let outputs = [OutputIR::EigenDiagnostics {
        include_tracking: false,
        include_residuals: true,
        include_overlaps: false,
        include_tangent_leakage: true,
        include_orthogonality: false,
    }];
    let artifacts = eigen_diagnostics_only_native_modal_artifacts(&outputs);
    assert_eigen_diagnostics_only_artifacts(&artifacts);

    let diagnostics = eigen_diagnostics_published_json(&artifacts, "eigen/diagnostics.v2.json");
    assert_eq!(diagnostics["mode_count"], 1);
    assert_eq!(diagnostics["dispersion"]["mode_count_requested"], 6);

    let residuals = &diagnostics["residuals"];
    assert_eq!(residuals["status"], "available");
    assert_eq!(residuals["available"], true);
    assert_eq!(residuals["data"]["mode_count"], 1);
    let residual = &residuals["data"]["records"][0];
    assert_eq!(residual["residual_absolute_l2"], 1.25e-5);
    assert_eq!(residual["residual_relative_l2"], 2.5e-8);
    assert_eq!(residual["residual_linf"], 3.75e-4);

    let leakage = &diagnostics["tangent_leakage"];
    assert_eq!(leakage["status"], "available");
    assert_eq!(leakage["available"], true);
    assert_eq!(leakage["data"]["mode_count"], 1);
    let leakage_record = &leakage["data"]["records"][0];
    for metric in ["mean_abs", "max_abs", "weighted_relative_l2"] {
        assert!(
            leakage_record[metric].is_number(),
            "native publisher should provide measured {metric}: {leakage_record}"
        );
    }
    assert_eq!(diagnostics["tracking"]["status"], "not_requested");
    assert_eq!(diagnostics["overlaps"]["status"], "not_requested");
    assert_eq!(diagnostics["orthogonality"]["status"], "not_requested");
}

#[test]
fn eigen_diagnostics_reference_single_k_executor_publishes_without_native_provider() {
    let mut plan = minimal_native_modal_plan();
    plan.equilibrium = EquilibriumSourceIR::Provided;
    plan.operator.kind = fullmag_ir::EigenOperatorIR::Full2x2;
    plan.operator.include_demag = false;
    plan.enable_demag = false;
    plan.damping_policy = EigenDampingPolicyIR::Ignore;
    plan.material.uniaxial_anisotropy = Some(1.0e4);
    plan.material.anisotropy_axis = Some([1.0, 0.0, 0.0]);
    plan.target = fullmag_ir::EigenTargetIR::Lowest;
    plan.count = 1;
    let handoff = AcceptedFemEigenEquilibriumHandoff::from_accepted_linearization(
        &plan,
        plan.equilibrium_magnetization.clone(),
        format!("sha256:{}", "a".repeat(64)),
        format!("sha256:{}", "b".repeat(64)),
    )
    .expect("the small in-memory plan should create an accepted-equilibrium fixture");
    let outputs = [OutputIR::EigenDiagnostics {
        include_tracking: false,
        include_residuals: true,
        include_overlaps: false,
        include_tangent_leakage: true,
        include_orthogonality: false,
    }];

    let mut policy_plan = plan.clone();
    policy_plan.solver_policy = Some(fullmag_ir::FemEigenSolverPolicyIR {
        residual_tolerance: Some(1.0e-8),
        max_outer_iterations: None,
        max_linear_iterations: None,
    });
    let policy_handoff = AcceptedFemEigenEquilibriumHandoff::from_accepted_linearization(
        &policy_plan,
        policy_plan.equilibrium_magnetization.clone(),
        format!("sha256:{}", "c".repeat(64)),
        format!("sha256:{}", "d".repeat(64)),
    )
    .expect("the reference policy fixture should retain a valid accepted handoff");
    let callback_count = std::sync::atomic::AtomicUsize::new(0);
    let mut callback = |_event: FemEigenProgress| {
        callback_count.fetch_add(1, Ordering::Relaxed);
        StepAction::Continue
    };
    let before_outputs = outputs.clone();
    let policy_error = execute_fem_eigen_inner(
        &policy_plan,
        &outputs,
        false,
        false,
        Some(&mut callback),
        0,
        None,
        None,
        Some(&policy_handoff),
        None,
        None,
    )
    .expect_err("reference runtime must reject explicit native solver controls");
    assert!(
        policy_error
            .message
            .contains("modal_solver_policy_requires_native_petsc_slepc_path"),
        "unexpected policy error: {}",
        policy_error.message
    );
    assert_eq!(
        callback_count.load(Ordering::Relaxed),
        0,
        "reference policy rejection must happen before progress"
    );
    assert_eq!(
        outputs, before_outputs,
        "rejection must preserve output intent"
    );

    let run = execute_fem_eigen_inner(
        &plan,
        &outputs,
        false,
        false,
        None,
        0,
        None,
        None,
        Some(&handoff),
        None,
        None,
    )
    .expect("reference CPU entry should execute without a native provider");
    assert!(run.provenance.execution_engine.contains("cpu_baseline_fem_eigen"));
    assert_eigen_diagnostics_only_artifacts(&run.auxiliary_artifacts);

    let diagnostics = eigen_diagnostics_published_json(
        &run.auxiliary_artifacts,
        "eigen/diagnostics.v2.json",
    );
    assert_eq!(diagnostics["schema_version"], "eigen_diagnostics.v2");
    assert_eq!(diagnostics["sample_count"], 1);
    assert_eq!(diagnostics["dispersion"]["mode_count_requested"], 1);
    assert!(diagnostics["mode_count"].as_u64().unwrap_or_default() > 0);
    assert_eq!(diagnostics["residuals"]["status"], "available");
    assert_eq!(diagnostics["tangent_leakage"]["status"], "available");
    assert_eq!(diagnostics["residuals"]["data"]["mode_count"], diagnostics["mode_count"]);
    assert_eq!(diagnostics["tangent_leakage"]["data"]["mode_count"], diagnostics["mode_count"]);

    let solver_diagnostics = eigen_diagnostics_published_json(
        &run.auxiliary_artifacts,
        "eigen/diagnostics/solver.v1.json",
    );
    let method_evidence = &solver_diagnostics["method_evidence"];
    assert_eq!(method_evidence["schema_version"], "modal_method_evidence.v1");
    assert_eq!(method_evidence["damping"]["requested_policy"], "ignore");
    assert_eq!(
        method_evidence["damping"]["resolved_method"],
        "undamped_reference_eigenbasis"
    );
    assert_eq!(method_evidence["damping"]["exact_damped_eigenproblem"], false);
    let reference_summary = eigen_diagnostics_published_json(
        &run.auxiliary_artifacts,
        "eigen/metadata/eigen_summary.json",
    );
    assert_eq!(
        reference_summary["solver_diagnostics"]["method_evidence"],
        *method_evidence
    );

    let manifest = eigen_diagnostics_published_json(
        &run.auxiliary_artifacts,
        "frequency_domain/manifest.v1.json",
    );
    assert_eq!(manifest["method_evidence"], *method_evidence);
    assert_eq!(manifest["complete"], true);

    let mut empty_policy_plan = plan.clone();
    empty_policy_plan.solver_policy = Some(fullmag_ir::FemEigenSolverPolicyIR {
        residual_tolerance: None,
        max_outer_iterations: None,
        max_linear_iterations: None,
    });
    let empty_policy_handoff = AcceptedFemEigenEquilibriumHandoff::from_accepted_linearization(
        &empty_policy_plan,
        empty_policy_plan.equilibrium_magnetization.clone(),
        format!("sha256:{}", "e".repeat(64)),
        format!("sha256:{}", "f".repeat(64)),
    )
    .expect("an all-null manual policy should retain a valid accepted handoff");
    let empty_policy_run = execute_fem_eigen_inner(
        &empty_policy_plan,
        &outputs,
        false,
        false,
        None,
        0,
        None,
        None,
        Some(&empty_policy_handoff),
        None,
        None,
    )
    .expect("manual all-null policy must preserve reference compatibility");
    assert!(empty_policy_run
        .provenance
        .execution_engine
        .contains("cpu_baseline_fem_eigen"));
    assert_eigen_diagnostics_only_artifacts(&empty_policy_run.auxiliary_artifacts);
}

#[test]
fn reference_executor_rejects_anisotropy_across_the_equilibrium() {
    let mut plan = minimal_native_modal_plan();
    plan.equilibrium = EquilibriumSourceIR::Provided;
    plan.operator.kind = fullmag_ir::EigenOperatorIR::Full2x2;
    plan.operator.include_demag = false;
    plan.enable_demag = false;
    plan.damping_policy = EigenDampingPolicyIR::Ignore;
    plan.material.uniaxial_anisotropy = Some(1.0e4);
    plan.material.anisotropy_axis = Some([0.0, 0.0, 1.0]);
    plan.target = fullmag_ir::EigenTargetIR::Lowest;
    plan.count = 1;
    let handoff = AcceptedFemEigenEquilibriumHandoff::from_accepted_linearization(
        &plan,
        plan.equilibrium_magnetization.clone(),
        format!("sha256:{}", "a".repeat(64)),
        format!("sha256:{}", "b".repeat(64)),
    )
    .expect("the small in-memory plan should create an accepted-equilibrium fixture");

    let error = execute_fem_eigen_inner(
        &plan,
        &[],
        false,
        false,
        None,
        0,
        None,
        None,
        Some(&handoff),
        None,
        None,
    )
    .expect_err("an easy axis across m0 splits K11 and K22");
    assert!(
        error
            .message
            .starts_with("fem_eigen_reference_operator_unsupported_physics"),
        "{}",
        error.message
    );
}

#[test]
fn sparse_lobpcg_rejects_si_matrices_that_the_drop_tolerance_would_erase() {
    let mut plan = minimal_native_modal_plan();
    plan.target = fullmag_ir::EigenTargetIR::Lowest;
    // Mass entries of a nanometre P1 mesh are about 1e-27 m^3.
    let mass = DMatrix::<f64>::identity(8, 8) * 1.0e-27;
    let stiffness = &mass * 4.0e4;

    let error = solve_real_symmetric_eigenpairs_sparse(&plan, &stiffness, &mass, 1, None, 4, 8)
        .err()
        .expect("an erased mass matrix must not produce a spectrum");
    assert!(
        error.message.starts_with("fem_eigen_sparse_lobpcg_unreliable"),
        "{}",
        error.message
    );
}

#[test]
fn sparse_eigenpair_certification_rejects_bad_residuals_and_mass_norms() {
    let pair = |residual_relative_l2: f64, mass_norm: f64| RealEigenpair {
        eigenvalue_real: 1.0,
        eigenvalue_imag: 0.0,
        residual_absolute_l2: residual_relative_l2,
        residual_relative_l2,
        residual_linf: residual_relative_l2,
        mass_norm,
        vector: DVector::from_vec(vec![1.0]),
    };
    assert!(require_certified_sparse_eigenpairs(1, &[pair(1.0e-9, 1.0)]).is_ok());
    for (residual, mass_norm) in [(1.0e-3, 1.0), (f64::NAN, 1.0), (1.0e-9, 0.0), (1.0e-9, f64::NAN)] {
        assert!(require_certified_sparse_eigenpairs(1, &[pair(residual, mass_norm)]).is_err());
    }
}

#[test]
fn gpu_uniform_mode_is_published_only_for_the_mode_that_was_requested() {
    let mut plan = minimal_native_modal_plan();
    plan.target = fullmag_ir::EigenTargetIR::Lowest;
    let hz_per_field = plan.gyromagnetic_ratio / std::f64::consts::TAU;
    let fields = [4.0e4, 4.0e4, 9.0e4, 9.0e4];

    plan.count = 2;
    assert!(reject_incomplete_gpu_uniform_mode_request(&plan).is_err());
    plan.count = 1;
    assert!(reject_incomplete_gpu_uniform_mode_request(&plan).is_ok());

    assert!(validate_gpu_uniform_mode(&plan, &fields, 4.0e4, 1.0e-12).is_ok());
    assert!(validate_gpu_uniform_mode(&plan, &fields, 4.0e4, 1.0e-2).is_err());
    assert!(validate_gpu_uniform_mode(&plan, &fields, 4.0e4, f64::NAN).is_err());
    assert!(validate_gpu_uniform_mode(&plan, &fields, 9.0e4, 1.0e-12).is_err());

    plan.target = fullmag_ir::EigenTargetIR::Nearest {
        frequency_hz: 8.9e4 * hz_per_field,
    };
    assert!(validate_gpu_uniform_mode(&plan, &fields, 4.0e4, 1.0e-12).is_err());

    plan.target = fullmag_ir::EigenTargetIR::FrequencyWindow {
        frequency_min_hz: 5.0e4 * hz_per_field,
        frequency_max_hz: 1.0e5 * hz_per_field,
    };
    assert!(validate_gpu_uniform_mode(&plan, &fields, 4.0e4, 1.0e-12).is_err());
}

#[test]
fn reference_include_method_evidence_reaches_spectrum_v2_diagnostics_and_manifest() {
    let mut plan = minimal_native_modal_plan();
    plan.equilibrium = EquilibriumSourceIR::Provided;
    plan.operator.kind = fullmag_ir::EigenOperatorIR::Full2x2;
    plan.operator.include_demag = false;
    plan.enable_demag = false;
    plan.damping_policy = EigenDampingPolicyIR::Include;
    plan.material.uniaxial_anisotropy = Some(1.0e4);
    plan.material.anisotropy_axis = Some([1.0, 0.0, 0.0]);
    plan.target = fullmag_ir::EigenTargetIR::Lowest;
    plan.count = 1;
    let handoff = AcceptedFemEigenEquilibriumHandoff::from_accepted_linearization(
        &plan,
        plan.equilibrium_magnetization.clone(),
        format!("sha256:{}", "a".repeat(64)),
        format!("sha256:{}", "b".repeat(64)),
    )
    .expect("the small in-memory plan should create an accepted-equilibrium fixture");
    let outputs = [OutputIR::EigenSpectrum {
        quantity: "eigenfrequency".to_string(),
        scope: None,
        fourier_projection: None,
    }];

    let run = execute_fem_eigen_inner(
        &plan,
        &outputs,
        false,
        false,
        None,
        0,
        None,
        None,
        Some(&handoff),
        None,
        None,
    )
    .expect("reference Include run should publish without a native provider");

    let solver_diagnostics = eigen_diagnostics_published_json(
        &run.auxiliary_artifacts,
        "eigen/diagnostics/solver.v1.json",
    );
    let method_evidence = &solver_diagnostics["method_evidence"];
    assert_eq!(method_evidence["schema_version"], "modal_method_evidence.v1");
    assert_eq!(method_evidence["damping"]["requested_policy"], "include");
    assert_eq!(method_evidence["damping"]["alpha_in_pencil"], false);
    assert_eq!(method_evidence["damping"]["exact_damped_eigenproblem"], false);

    let spectrum_v2 = eigen_diagnostics_published_json(
        &run.auxiliary_artifacts,
        "eigen/spectrum.v2.json",
    );
    let spectrum_sample = &spectrum_v2["samples"][0];
    assert_eq!(spectrum_sample["method_evidence"], *method_evidence);

    let manifest = eigen_diagnostics_published_json(
        &run.auxiliary_artifacts,
        "frequency_domain/manifest.v1.json",
    );
    assert_eq!(manifest["method_evidence"], *method_evidence);

    let reference_summary = eigen_diagnostics_published_json(
        &run.auxiliary_artifacts,
        "eigen/metadata/eigen_summary.json",
    );
    assert_eq!(
        reference_summary["solver_diagnostics"]["method_evidence"],
        *method_evidence
    );
    let notes = reference_summary["solver_notes"]
        .as_str()
        .expect("reference summary should describe its damping method");
    assert!(notes.contains("approximate"));
    assert!(notes.contains("does not solve the exact damped eigenproblem"));

    let mode = &reference_summary["modes"][0];
    let frequency_real_hz = mode["frequency_real_hz"]
        .as_f64()
        .expect("real reference frequency should be numeric");
    let frequency_imag_hz = mode["frequency_imag_hz"]
        .as_f64()
        .expect("approximate reference damping rate should be numeric");
    let linewidth_fwhm_hz = mode["linewidth_fwhm_hz"]
        .as_f64()
        .expect("approximate reference linewidth should be numeric");
    let damping_factor = damping_imaginary_factor(plan.material.damping, plan.damping_policy)
        .expect("the fixture damping should be legal");
    let expected_frequency_imag_hz = frequency_real_hz * damping_factor;
    let frequency_tolerance = expected_frequency_imag_hz.abs().max(1.0) * 1.0e-12;
    assert!(frequency_imag_hz > 0.0);
    assert!(
        (frequency_imag_hz - expected_frequency_imag_hz).abs() <= frequency_tolerance,
        "reference imaginary frequency should use the documented proportional correction"
    );
    let linewidth_tolerance = linewidth_fwhm_hz.abs().max(1.0) * 1.0e-12;
    assert!((linewidth_fwhm_hz - 2.0 * frequency_imag_hz).abs() <= linewidth_tolerance);
}

#[test]
fn relaxed_path_source_fixture_handoff_is_reused_for_each_nonzero_k_sample_without_per_sample_relaxation() {
    let mut plan = minimal_native_modal_plan();
    plan.operator.kind = fullmag_ir::EigenOperatorIR::Full2x2;
    plan.target = fullmag_ir::EigenTargetIR::Lowest;
    plan.count = 2;
    plan.damping_policy = EigenDampingPolicyIR::Ignore;
    add_x_floquet_pair_to_plan(&mut plan);

    let expected_k_vectors = [
        [1.0, 0.0, 0.0],
        [2.0, 0.0, 0.0],
        [3.0, 0.0, 0.0],
    ];
    plan.k_sampling = Some(KSamplingIR::Path {
        points: expected_k_vectors
            .iter()
            .enumerate()
            .map(|(index, k_vector)| fullmag_ir::KPointIR {
                label: Some(format!("K{index}")),
                k_vector: *k_vector,
            })
            .collect(),
        samples_per_segment: vec![1, 1],
        closed: false,
    });
    plan.solver_policy = Some(fullmag_ir::FemEigenSolverPolicyIR {
        residual_tolerance: None,
        max_outer_iterations: None,
        max_linear_iterations: None,
    });

    let topology = MeshTopology::from_ir(&plan.mesh).expect("Floquet path fixture topology");
    let phase_signatures = expected_k_vectors
        .iter()
        .map(|k_vector| {
            let sample_k = KSamplingIR::Single {
                k_vector: *k_vector,
            };
            let reduction = build_reduction_map(
                &topology,
                &plan.spin_wave_bc,
                Some(&sample_k),
            )
            .expect("each nonzero k should have a Floquet reduction");
            assert!(reduction.complex_reduction);
            reduction.node_phases
        })
        .collect::<Vec<_>>();
    assert!(
        phase_signatures.windows(2).all(|pair| pair[0] != pair[1]),
        "the Floquet reduction must change with each sample's k"
    );

    // This is an accepted-relax source fixture for runner integration only;
    // it is not the result of a physical relaxation or stationarity check.
    let handoff = relax_handoff_from_completion(&plan, &accepted_relax_completion())
        .expect("the source fixture should create a typed accepted handoff");
    let handoff_sha256 = handoff.content_sha256();
    let outputs = [
        OutputIR::EigenSpectrum {
            quantity: "eigenfrequency".to_string(),
            scope: None,
            fourier_projection: None,
        },
        OutputIR::EigenSpectrum {
            quantity: "eigenfrequency".to_string(),
            scope: Some(fullmag_ir::EigenSpectrumScopeIR::Global),
            fourier_projection: None,
        },
        OutputIR::DispersionCurve {
            name: "dispersion".to_string(),
            include_branch_table: true,
        },
    ];

    let mut policy_plan = plan.clone();
    policy_plan.solver_policy = Some(fullmag_ir::FemEigenSolverPolicyIR {
        residual_tolerance: None,
        max_outer_iterations: Some(24),
        max_linear_iterations: None,
    });
    let policy_handoff = relax_handoff_from_completion(&policy_plan, &accepted_relax_completion())
        .expect("the reference-policy path fixture should carry an accepted handoff");
    let callback_count = std::sync::atomic::AtomicUsize::new(0);
    let mut callback = |_event: FemEigenProgress| {
        callback_count.fetch_add(1, Ordering::Relaxed);
        StepAction::Continue
    };
    let before_outputs = outputs.clone();
    let policy_error = super::execute_fem_eigen_path_with_producer_identity(
        PlannedFemEigenExecution::legacy(FemEigenExecutionLane::Cpu),
        &policy_plan,
        &outputs,
        Some(&policy_handoff),
        Some(&mut callback),
        None,
    )
    .expect_err("reference k path must reject controls before progress or artifacts");
    assert!(
        policy_error
            .message
            .contains("modal_solver_policy_requires_native_petsc_slepc_path"),
        "unexpected path policy error: {}",
        policy_error.message
    );
    assert_eq!(
        callback_count.load(Ordering::Relaxed),
        0,
        "the path-level policy preflight must precede per-sample progress"
    );
    assert_eq!(
        outputs, before_outputs,
        "rejection must preserve output intent"
    );

    let missing_handoff_error =
        super::execute_fem_eigen_path_with_producer_identity_and_parallel_policy(
            PlannedFemEigenExecution::legacy(FemEigenExecutionLane::Cpu),
            &plan,
            &outputs,
            None,
            None,
            None,
            &fullmag_ir::ParallelExecutionPolicyIR::default(),
            None,
        )
        .expect_err("a direct relaxed path without its accepted source handoff must fail closed");
    assert_eq!(
        missing_handoff_error.message,
        "accepted relaxation handoff is required before FEM eigensolve"
    );

    // Each sample stage-continuation binder rejects a single-k spectrum
    // with nonzero relaxation_steps before the path can complete.
    let run = super::execute_fem_eigen_path_with_producer_identity_and_parallel_policy(
        PlannedFemEigenExecution::legacy(FemEigenExecutionLane::Cpu),
        &plan,
        &outputs,
        Some(&handoff),
        None,
        None,
        &fullmag_ir::ParallelExecutionPolicyIR::default(),
        None,
    )
    .expect("the real path runner should consume the supplied source handoff");
    assert_eq!(run.result.status, RunStatus::Completed);
    assert_eq!(run.initial_magnetization, plan.equilibrium_magnetization);
    assert_eq!(run.result.final_magnetization, plan.equilibrium_magnetization);

    let legacy_spectrum = run
        .auxiliary_artifacts
        .iter()
        .find(|artifact| artifact.relative_path == "eigen/spectrum.json")
        .and_then(|artifact| serde_json::from_slice::<serde_json::Value>(&artifact.bytes).ok())
        .expect("the real path publisher should emit its legacy spectrum");
    assert_eq!(legacy_spectrum["relaxation_steps"], 0);
    assert_eq!(
        legacy_spectrum["equilibrium_source"]["kind"],
        "relaxed_initial_state"
    );

    let spectrum_v3 = run
        .auxiliary_artifacts
        .iter()
        .find(|artifact| artifact.relative_path == "eigen/spectrum.v3.json")
        .and_then(|artifact| serde_json::from_slice::<serde_json::Value>(&artifact.bytes).ok())
        .expect("the real path publisher should emit spectrum.v3");
    let samples = spectrum_v3["samples"]
        .as_array()
        .expect("spectrum.v3 should retain all path samples");
    assert_eq!(samples.len(), expected_k_vectors.len());
    for (sample_index, (sample, k_vector)) in
        samples.iter().zip(expected_k_vectors).enumerate()
    {
        assert_eq!(sample["sample_index"].as_u64(), Some(sample_index as u64));
        assert_eq!(
            sample["sample_id"],
            format!("k-path-sample-{sample_index:04}")
        );
        assert_eq!(sample["k_vector"], serde_json::json!(k_vector));
        let modes = sample["modes"]
            .as_array()
            .expect("each published path sample should retain its modes");
        assert_eq!(modes.len(), plan.count as usize);
        assert!(modes.iter().all(|mode| {
            mode
                .get("relax_to_eigen_handoff_sha256")
                .and_then(serde_json::Value::as_str)
                == Some(handoff_sha256)
        }));
    }
    let frequency_domain_manifest = run
        .auxiliary_artifacts
        .iter()
        .find(|artifact| artifact.relative_path == "frequency_domain/manifest.v1.json")
        .and_then(|artifact| serde_json::from_slice::<serde_json::Value>(&artifact.bytes).ok())
        .expect("the real path publisher should emit a frequency-domain manifest");
    assert_eq!(
        frequency_domain_manifest["spectrum_output_scopes"],
        serde_json::json!(["per_sample", "global"])
    );
}

fn test_native_modal_pair_with_phi(
    q_vector: Vec<Complex64>,
    phi_vector: Vec<Complex64>,
    frequency_hz: f64,
    cluster_id: u64,
) -> NativeModalEigenpair {
    let omega = std::f64::consts::TAU * frequency_hz;
    NativeModalEigenpair {
        cluster_id,
        frequency_hz,
        omega_rad_s: omega,
        eigenvalue_real: 0.0,
        eigenvalue_imag: omega,
        residual_absolute_l2: Some(1.0e-12),
        residual_relative_l2: 1.0e-12,
        residual_linf: Some(1.0e-12),
        mass_norm: 1.0,
        block_residual_q: 1.0e-12,
        block_residual_phi: 1.0e-12,
        block_residual_gauge: None,
        backend_reported_residual: Some(1.0e-12),
        vector: q_vector.clone(),
        q_vector,
        phi_vector,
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
    }
}

fn eigen_mode_output_with_profile(
    profile: fullmag_ir::ModalStorageProfileIR,
    legacy_export: bool,
) -> OutputIR {
    OutputIR::EigenMode {
        field: "mode_complex".to_string(),
        all_modes: true,
        indices: Vec::new(),
        branches: Vec::new(),
        sample_selector: None,
        profile,
        legacy_export,
    }
}

#[test]
fn scientific_profile_emits_typed_zarr_and_binary_coefficients_without_legacy_json_or_vector_bin() {
    use fullmag_ir::ModalStorageProfileIR;

    assert_eq!(
        super::eigen_output::resolve_modal_storage_profile(&[]),
        (ModalStorageProfileIR::Scientific, false)
    );
    assert_eq!(
        super::eigen_output::resolve_modal_storage_profile(&[
            eigen_mode_output_with_profile(ModalStorageProfileIR::Visualization, false),
            eigen_mode_output_with_profile(ModalStorageProfileIR::Scientific, false),
        ]),
        (ModalStorageProfileIR::Scientific, false)
    );
    assert_eq!(
        super::eigen_output::resolve_modal_storage_profile(&[
            eigen_mode_output_with_profile(ModalStorageProfileIR::Visualization, true),
            eigen_mode_output_with_profile(ModalStorageProfileIR::Qualification, false),
        ]),
        (ModalStorageProfileIR::Qualification, true)
    );

    let plan = minimal_native_modal_plan();
    let topology = MeshTopology::from_ir(&plan.mesh).expect("minimal topology");
    let equilibrium = plan.equilibrium_magnetization.clone();
    let reduction = super::eigen_reduction::build_reduction_map(
        &topology,
        &plan.spin_wave_bc,
        plan.k_sampling.as_ref(),
    )
    .expect("reduction");
    let bases = super::eigen_projection::tangent_bases(&equilibrium);
    let n_dof = 2 * reduction.active_nodes.len();
    let q0: Vec<Complex64> = (0..n_dof)
        .map(|idx| Complex64::new((idx as f64) * 0.1 + 0.5, -((idx as f64) * 0.05)))
        .collect();
    let q1: Vec<Complex64> = (0..n_dof)
        .map(|idx| Complex64::new(-((idx as f64) * 0.08 + 0.25), (idx as f64) * 0.03 + 0.1))
        .collect();
    let phi0 = vec![
        Complex64::new(1.25, -0.5),
        Complex64::new(-0.75, 2.5),
        Complex64::new(0.125, 0.375),
    ];
    let phi1 = vec![
        Complex64::new(-2.0, 1.0),
        Complex64::new(0.5, -0.25),
        Complex64::new(3.0, 0.0),
    ];
    let mode0 = test_native_modal_pair_with_phi(q0.clone(), phi0.clone(), 9.5e9, 0);
    let mode1 = test_native_modal_pair_with_phi(q1.clone(), phi1.clone(), 12.25e9, 1);
    let mass_weights = topology.magnetic_node_volumes.clone();
    let outputs = vec![
        OutputIR::EigenSpectrum {
            quantity: "eigenfrequency".to_string(),
            scope: None,
            fourier_projection: None,
        },
        eigen_mode_output_with_profile(ModalStorageProfileIR::Scientific, false),
    ];

    let (artifacts, bundle) = super::eigen_native_artifacts::native_modal_artifacts_with_typed_bundle(
        &plan,
        &outputs,
        &equilibrium,
        &reduction,
        &bases,
        &[mode0, mode1],
        Some(&mass_weights),
        serde_json::json!({
            "solver_adapter": "native_modal_shift_invert_cpu",
            "execution_lane": "production_cpu",
        }),
        0,
        None,
        None,
        None,
        None,
        0,
        None,
        false,
    )
    .expect("Scientific typed modal emission should succeed");

    for forbidden in [
        "eigen/modes/mode_0000.json",
        "eigen/modes/mode_0001.json",
        "eigen/mode_fields/sample_0000/mode_0000/vector.bin",
        "eigen/mode_fields/sample_0000/mode_0001/vector.bin",
    ] {
        assert!(
            artifacts.iter().all(|a| a.relative_path != forbidden),
            "Scientific profile must not emit {forbidden}"
        );
    }

    for expected_zgroup in [
        "eigen/coefficients.zarr/.zgroup",
        "eigen/coefficients.zarr/basis/.zgroup",
        "eigen/coefficients.zarr/sample_0000/.zgroup",
        "eigen/coefficients.zarr/sample_0000/mode_0000/.zgroup",
        "eigen/coefficients.zarr/sample_0000/mode_0001/.zgroup",
    ] {
        let zgroup = artifacts
            .iter()
            .find(|a| a.relative_path == expected_zgroup)
            .unwrap_or_else(|| panic!("missing {expected_zgroup}"));
        let parsed: serde_json::Value = serde_json::from_slice(&zgroup.bytes).expect("zgroup JSON");
        assert_eq!(parsed, serde_json::json!({ "zarr_format": 2 }));
    }

    let mass_chunks: Vec<_> = artifacts
        .iter()
        .filter(|a| a.relative_path == "eigen/coefficients.zarr/basis/mass_weights/0")
        .collect();
    assert_eq!(
        mass_chunks.len(),
        1,
        "basis/mass_weights/0 must be emitted once across multi-mode run"
    );
    let expected_mass_bytes: Vec<u8> = mass_weights
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .collect();
    assert_eq!(mass_chunks[0].bytes, expected_mass_bytes);

    let mass_zarray: serde_json::Value = serde_json::from_slice(
        &artifacts
            .iter()
            .find(|a| a.relative_path == "eigen/coefficients.zarr/basis/mass_weights/.zarray")
            .expect("mass_weights .zarray")
            .bytes,
    )
    .expect("valid mass_weights .zarray");
    assert_eq!(mass_zarray["dtype"], "<f8");
    assert_eq!(mass_zarray["compressor"], serde_json::Value::Null);
    assert_eq!(mass_zarray["shape"], serde_json::json!([mass_weights.len()]));

    let q0_chunk = artifacts
        .iter()
        .find(|a| a.relative_path == "eigen/coefficients.zarr/sample_0000/mode_0000/q_complex/0.0")
        .expect("q_complex chunk 0");
    let expected_q0_bytes: Vec<u8> = q0
        .iter()
        .flat_map(|c| c.re.to_le_bytes().into_iter().chain(c.im.to_le_bytes()))
        .collect();
    assert_eq!(q0_chunk.bytes, expected_q0_bytes);

    let phi0_chunk = artifacts
        .iter()
        .find(|a| {
            a.relative_path == "eigen/coefficients.zarr/sample_0000/mode_0000/phi_reduced_complex/0.0"
        })
        .expect("phi_reduced_complex chunk 0");
    let expected_phi0_bytes: Vec<u8> = phi0
        .iter()
        .flat_map(|c| c.re.to_le_bytes().into_iter().chain(c.im.to_le_bytes()))
        .collect();
    assert_eq!(phi0_chunk.bytes, expected_phi0_bytes);

    let expected_phi0_sha = format!("sha256:{:x}", Sha256::digest(&phi0_chunk.bytes));
    assert_eq!(
        bundle.phi_zarr_ref(0, 0),
        Some((
            "eigen/coefficients.zarr/sample_0000/mode_0000/phi_reduced_complex/0.0",
            expected_phi0_sha.as_str(),
        ))
    );

    let phi1_chunk = artifacts
        .iter()
        .find(|a| {
            a.relative_path == "eigen/coefficients.zarr/sample_0000/mode_0001/phi_reduced_complex/0.0"
        })
        .expect("phi_reduced_complex chunk 1");
    let expected_phi1_sha = format!("sha256:{:x}", Sha256::digest(&phi1_chunk.bytes));
    assert_eq!(
        bundle.phi_zarr_ref(0, 1),
        Some((
            "eigen/coefficients.zarr/sample_0000/mode_0001/phi_reduced_complex/0.0",
            expected_phi1_sha.as_str(),
        ))
    );

    let mode0_zarr_chunk = artifacts
        .iter()
        .find(|a| {
            a.relative_path == "eigen/mode_fields.zarr/sample_0000/mode_0000/vector_xyz_complex/0.0.0"
        })
        .expect("mode_0000 vector_xyz_complex chunk");
    let (proj_re0, proj_im0, _, _, _) =
        super::eigen_projection::project_complex_2x2_mode_to_tangent_basis_with_periodic_map(
            equilibrium.len(),
            &reduction.active_nodes,
            &reduction.node_map,
            &reduction.node_phases,
            &q0,
            &bases,
        );
    let expected_vec0_bytes: Vec<u8> = proj_re0
        .iter()
        .zip(proj_im0.iter())
        .flat_map(|(re, im)| {
            re.iter()
                .zip(im.iter())
                .flat_map(|(r, i)| r.to_le_bytes().into_iter().chain(i.to_le_bytes()))
        })
        .collect();
    assert_eq!(mode0_zarr_chunk.bytes, expected_vec0_bytes);

    let compact_mode0_artifact = artifacts
        .iter()
        .find(|a| a.relative_path == "eigen/modes/sample_0000/mode_0000.json")
        .expect("compact sample_0000/mode_0000.json");
    assert!(
        compact_mode0_artifact.bytes.len() < 16 * 1024,
        "compact mode JSON must stay < 16 KiB, got {} bytes",
        compact_mode0_artifact.bytes.len()
    );
    let compact_mode0: serde_json::Value =
        serde_json::from_slice(&compact_mode0_artifact.bytes).expect("mode JSON");
    for omitted in [
        "q_real",
        "q_imag",
        "phi_real",
        "phi_imag",
        "node_mass_weights",
        "compatibility_binary_payload_path",
    ] {
        assert!(
            compact_mode0.get(omitted).is_none(),
            "Scientific mode JSON must omit {omitted}"
        );
    }
    assert_eq!(
        compact_mode0["zarr_chunk_path"],
        "eigen/mode_fields.zarr/sample_0000/mode_0000/vector_xyz_complex/0.0.0"
    );
    assert_eq!(
        compact_mode0["coefficients"]["mass_weights_zarr_chunk_path"],
        "eigen/coefficients.zarr/basis/mass_weights/0"
    );
    assert_eq!(
        compact_mode0["coefficients"]["mass_weights_sha256"],
        format!("sha256:{:x}", Sha256::digest(&mass_chunks[0].bytes))
    );
    assert_eq!(
        compact_mode0["coefficients"]["q_complex_zarr_chunk_path"],
        "eigen/coefficients.zarr/sample_0000/mode_0000/q_complex/0.0"
    );
    assert_eq!(
        compact_mode0["coefficients"]["q_complex_sha256"],
        format!("sha256:{:x}", Sha256::digest(&q0_chunk.bytes))
    );
    assert_eq!(compact_mode0["coefficients"]["q_dof_count"], q0.len() as u64);
    assert_eq!(
        compact_mode0["coefficients"]["phi_reduced_complex_zarr_chunk_path"],
        "eigen/coefficients.zarr/sample_0000/mode_0000/phi_reduced_complex/0.0"
    );
    assert_eq!(
        compact_mode0["coefficients"]["phi_reduced_complex_sha256"],
        expected_phi0_sha
    );
    assert_eq!(
        compact_mode0["coefficients"]["phi_dof_count"],
        phi0.len() as u64
    );

    let manifest: serde_json::Value = serde_json::from_slice(
        &artifacts
            .iter()
            .find(|a| a.relative_path == "frequency_domain/manifest.v1.json")
            .expect("manifest.v1.json")
            .bytes,
    )
    .expect("manifest JSON");
    assert_eq!(
        manifest["artifacts"]["coefficients_zarr_store_path"],
        "eigen/coefficients.zarr"
    );
    assert_eq!(manifest["artifacts"]["coefficients_storage_format"], "zarr");

    let selection: serde_json::Value = serde_json::from_slice(
        &artifacts
            .iter()
            .find(|a| a.relative_path == "eigen/mode_output_selection.v1.json")
            .expect("mode_output_selection.v1.json")
            .bytes,
    )
    .expect("selection JSON");
    let payloads = selection["payloads"].as_array().expect("payloads array");
    let entry0 = payloads
        .iter()
        .find(|p| p["raw_mode_index"] == 0)
        .expect("mode 0 selection entry");
    assert_eq!(
        entry0["payload_path"],
        "eigen/mode_fields.zarr/sample_0000/mode_0000/vector_xyz_complex/0.0.0"
    );
    assert_eq!(
        entry0["payload_sha256"],
        format!("sha256:{:x}", Sha256::digest(&mode0_zarr_chunk.bytes))
    );
}

#[test]
fn visualization_profile_omits_coefficients_and_qualification_or_legacy_export_emits_compat_files() {
    use fullmag_ir::ModalStorageProfileIR;
    use std::collections::BTreeSet;

    let plan = minimal_native_modal_plan();
    let topology = MeshTopology::from_ir(&plan.mesh).expect("minimal topology");
    let equilibrium = plan.equilibrium_magnetization.clone();
    let reduction = super::eigen_reduction::build_reduction_map(
        &topology,
        &plan.spin_wave_bc,
        plan.k_sampling.as_ref(),
    )
    .expect("reduction");
    let bases = super::eigen_projection::tangent_bases(&equilibrium);
    let n_dof = 2 * reduction.active_nodes.len();
    let q0 = vec![Complex64::new(1.0, 0.25); n_dof];
    let phi0 = vec![Complex64::new(0.5, -0.5); 2];
    let mode0 = test_native_modal_pair_with_phi(q0, phi0, 10.0e9, 0);
    let mass_weights = topology.magnetic_node_volumes.clone();
    let diag = serde_json::json!({
        "solver_adapter": "native_modal_shift_invert_cpu",
        "execution_lane": "production_cpu",
    });

    // 1. Visualization (legacy_export = false)
    let viz_outputs = vec![eigen_mode_output_with_profile(
        ModalStorageProfileIR::Visualization,
        false,
    )];
    let (viz_artifacts, viz_bundle) =
        super::eigen_native_artifacts::native_modal_artifacts_with_typed_bundle(
            &plan,
            &viz_outputs,
            &equilibrium,
            &reduction,
            &bases,
            std::slice::from_ref(&mode0),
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
        .expect("Visualization profile should succeed");
    assert!(viz_bundle.phi_zarr_ref(0, 0).is_none());
    assert!(
        viz_artifacts
            .iter()
            .all(|a| !a.relative_path.starts_with("eigen/coefficients.zarr/")),
        "Visualization profile must omit eigen/coefficients.zarr"
    );
    assert!(
        viz_artifacts.iter().all(|a| {
            a.relative_path != "eigen/modes/mode_0000.json"
                && a.relative_path != "eigen/mode_fields/sample_0000/mode_0000/vector.bin"
        }),
        "Visualization without legacy_export must omit legacy mode JSON and vector.bin"
    );
    let viz_mode_json: serde_json::Value = serde_json::from_slice(
        &viz_artifacts
            .iter()
            .find(|a| a.relative_path == "eigen/modes/sample_0000/mode_0000.json")
            .expect("Visualization sample mode JSON")
            .bytes,
    )
    .expect("viz mode JSON");
    assert!(viz_mode_json.get("coefficients").is_none());
    assert!(viz_mode_json.get("compatibility_binary_payload_path").is_none());

    // 2. Visualization + legacy_export = true
    let viz_legacy_outputs = vec![eigen_mode_output_with_profile(
        ModalStorageProfileIR::Visualization,
        true,
    )];
    let (viz_legacy_artifacts, _) =
        super::eigen_native_artifacts::native_modal_artifacts_with_typed_bundle(
            &plan,
            &viz_legacy_outputs,
            &equilibrium,
            &reduction,
            &bases,
            std::slice::from_ref(&mode0),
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
        .expect("Visualization + legacy_export should succeed");
    assert!(
        viz_legacy_artifacts
            .iter()
            .all(|a| !a.relative_path.starts_with("eigen/coefficients.zarr/")),
        "Visualization + legacy_export still omits coefficients.zarr"
    );
    assert!(viz_legacy_artifacts
        .iter()
        .any(|a| a.relative_path == "eigen/modes/mode_0000.json"));
    assert!(viz_legacy_artifacts
        .iter()
        .any(|a| a.relative_path == "eigen/mode_fields/sample_0000/mode_0000/vector.bin"));

    // 3. Qualification (legacy_export = false)
    let qual_outputs = vec![eigen_mode_output_with_profile(
        ModalStorageProfileIR::Qualification,
        false,
    )];
    let (qual_artifacts, qual_bundle) =
        super::eigen_native_artifacts::native_modal_artifacts_with_typed_bundle(
            &plan,
            &qual_outputs,
            &equilibrium,
            &reduction,
            &bases,
            std::slice::from_ref(&mode0),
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
        .expect("Qualification profile should succeed");
    assert!(qual_bundle.phi_zarr_ref(0, 0).is_some());
    assert!(qual_artifacts
        .iter()
        .any(|a| a.relative_path == "eigen/coefficients.zarr/basis/mass_weights/0"));
    assert!(qual_artifacts
        .iter()
        .any(|a| a.relative_path == "eigen/modes/mode_0000.json"));
    assert!(qual_artifacts
        .iter()
        .any(|a| a.relative_path == "eigen/mode_fields/sample_0000/mode_0000/vector.bin"));

    // 4. Scientific + legacy_export = true + multi-sample deduplication
    let sci_legacy_outputs = vec![eigen_mode_output_with_profile(
        ModalStorageProfileIR::Scientific,
        true,
    )];
    let (sci_legacy_artifacts, _) =
        super::eigen_native_artifacts::native_modal_artifacts_with_typed_bundle(
            &plan,
            &sci_legacy_outputs,
            &equilibrium,
            &reduction,
            &bases,
            std::slice::from_ref(&mode0),
            Some(&mass_weights),
            diag,
            0,
            None,
            None,
            None,
            None,
            0,
            None,
            false,
        )
        .expect("Scientific + legacy_export should succeed");
    assert!(sci_legacy_artifacts
        .iter()
        .any(|a| a.relative_path == "eigen/coefficients.zarr/basis/mass_weights/0"));
    assert!(sci_legacy_artifacts
        .iter()
        .any(|a| a.relative_path == "eigen/modes/mode_0000.json"));
    assert!(sci_legacy_artifacts
        .iter()
        .any(|a| a.relative_path == "eigen/mode_fields/sample_0000/mode_0000/vector.bin"));

    // Multi-sample remap + deduplication for Scientific without legacy_export
    let sci_outputs = vec![eigen_mode_output_with_profile(
        ModalStorageProfileIR::Scientific,
        false,
    )];
    let (sci_artifacts, _) =
        super::eigen_native_artifacts::native_modal_artifacts_with_typed_bundle(
            &plan,
            &sci_outputs,
            &equilibrium,
            &reduction,
            &bases,
            std::slice::from_ref(&mode0),
            Some(&mass_weights),
            serde_json::json!({
                "solver_adapter": "native_modal_shift_invert_cpu",
                "execution_lane": "production_cpu",
            }),
            0,
            None,
            None,
            None,
            None,
            0,
            None,
            false,
        )
        .expect("Scientific single-sample");
    let published = BTreeSet::from([0_u32]);
    let mut multi = super::eigen_path::remap_single_k_mode_artifacts(
        &sci_artifacts,
        0,
        &published,
    )
    .expect("remap sample 0");
    multi.extend(
        super::eigen_path::remap_single_k_mode_artifacts(
            &sci_artifacts,
            1,
            &published,
        )
        .expect("remap sample 1"),
    );
    super::eigen_path::deduplicate_auxiliary_artifacts_by_path(&mut multi)
        .expect("deduplicate multi-sample artifacts");
    assert_eq!(
        multi
            .iter()
            .filter(|a| a.relative_path == "eigen/coefficients.zarr/basis/mass_weights/0")
            .count(),
        1,
        "basis/mass_weights/0 must remain deduplicated across multiple samples"
    );
    assert_eq!(
        multi
            .iter()
            .filter(|a| a.relative_path == "eigen/coefficients.zarr/.zgroup")
            .count(),
        1
    );
    assert!(multi
        .iter()
        .any(|a| a.relative_path == "eigen/coefficients.zarr/sample_0001/mode_0000/q_complex/0.0"));
    let sample1_mode: serde_json::Value = serde_json::from_slice(
        &multi
            .iter()
            .find(|a| a.relative_path == "eigen/modes/sample_0001/mode_0000.json")
            .expect("remapped sample 1 mode JSON")
            .bytes,
    )
    .expect("sample 1 mode JSON");
    assert_eq!(
        sample1_mode["coefficients"]["q_complex_zarr_chunk_path"],
        "eigen/coefficients.zarr/sample_0001/mode_0000/q_complex/0.0"
    );
}

/// One relaxed magnet with two authored regions, and the binary-marker plan
/// that the native backend executes for it.
fn two_region_relax_plans(
    markers: [u32; 2],
    declare_region_materials: bool,
) -> (fullmag_ir::FemPlanIR, fullmag_ir::FemPlanIR) {
    let mut source = relax_source_plan_from_eigen(&minimal_native_modal_plan());
    source.mesh.nodes.push([0.0, 0.0, -1.0]);
    source.mesh.set_tet4_cells(vec![[0, 1, 2, 3], [0, 2, 1, 4]]);
    source.mesh.element_markers = markers.to_vec();
    source.initial_magnetization.push([1.0, 0.0, 0.0]);
    if declare_region_materials {
        source.region_materials = markers
            .iter()
            .map(|marker| fullmag_ir::FemRegionMaterialIR {
                object_id: format!("body-{marker}"),
                material: source.material.clone(),
                element_marker: *marker,
            })
            .collect();
    } else {
        source.object_segments = vec![fullmag_ir::FemObjectSegmentIR {
            object_id: "rod".to_string(),
            geometry_id: Some("rod_geom".to_string()),
            node_start: 0,
            node_count: 5,
            element_start: 0,
            element_count: 2,
            boundary_face_start: 0,
            boundary_face_count: 0,
        }];
    }
    let executed = crate::dispatch::normalized_fem_plan_for_runtime(&source)
        .expect("two magnetic regions normalize to one magnetic mask");
    assert_eq!(executed.mesh.element_markers, vec![1, 1]);
    (source, executed)
}

#[test]
fn two_region_relaxation_certificate_binds_the_authored_mesh_topology() {
    for (markers, declare_region_materials) in [([1, 2], false), ([7, 9], true)] {
        let (source, executed) = two_region_relax_plans(markers, declare_region_materials);
        let authored = crate::types::fem_mesh_topology_fingerprint(
            &crate::types::FemMeshPayload::from(&source),
        );
        // Hashing the executed plan loses the region identity. This was the
        // certificate/provenance mismatch.
        assert_ne!(
            crate::types::fem_mesh_topology_fingerprint(&crate::types::FemMeshPayload::from(
                &executed
            )),
            authored
        );
        assert_eq!(
            certified_source_mesh_topology_sha256(&source, &executed).unwrap(),
            authored
        );
    }
}

#[test]
fn relaxation_certificate_binds_the_executed_quadratic_edge_positions() {
    let mut source = relax_source_plan_from_eigen(&minimal_native_modal_plan());
    let mut executed = source.clone();
    source.mesh.quadratic_geometry = Some(fullmag_ir::QuadraticGeometryIR {
        edges: vec![[0, 1], [0, 2], [0, 3], [1, 2], [1, 3], [2, 3]],
        points_m: vec![
            [0.5, -0.0625, 0.0],
            [0.0, 0.5, 0.0],
            [0.0, 0.0, 0.5],
            [0.5, 0.5, 0.0],
            [0.5, 0.0, 0.5],
            [0.0, 0.5, 0.5],
        ],
    });
    let check = |executed: &fullmag_ir::FemPlanIR| {
        certified_source_mesh_topology_sha256(&source, executed)
    };
    assert!(check(&executed).is_err());
    executed.mesh.quadratic_geometry = source.mesh.quadratic_geometry.clone();
    assert!(check(&executed).is_ok());
    executed.mesh.quadratic_geometry.as_mut().unwrap().points_m[0][1] = -0.03125;
    assert!(check(&executed)
        .expect_err("unchanged corners do not imply the same curved element")
        .message
        .contains("executed topology differs"));
}

#[test]
fn relaxation_certificate_rejects_an_executed_mesh_other_than_the_source() {
    let (source, executed) = two_region_relax_plans([1, 2], false);
    let error = |executed: &fullmag_ir::FemPlanIR| {
        certified_source_mesh_topology_sha256(&source, executed)
            .expect_err("a different executed mesh must not be certified")
            .message
    };

    let mut moved = executed.clone();
    moved.mesh.nodes[4][2] = -2.0;
    assert!(error(&moved).contains("executed topology differs"));

    let mut rewired = executed.clone();
    rewired.mesh.set_tet4_cells(vec![[0, 1, 2, 3], [0, 1, 2, 4]]);
    assert!(error(&rewired).contains("executed topology differs"));

    let mut truncated = executed.clone();
    truncated.mesh.element_markers.pop();
    assert!(error(&truncated).contains("marker count differs"));

    // Both cells belong to one authored region, so they need one executed marker.
    let mut uniform = source.clone();
    uniform.mesh.element_markers = vec![1, 1];
    let mut split = executed;
    split.mesh.element_markers = vec![1, 0];
    assert!(certified_source_mesh_topology_sha256(&uniform, &split)
        .expect_err("one authored region must keep one executed marker")
        .message
        .contains("split an authored region"));
}
