use super::*;
use crate::geometry::{
    cell_for_magnet, fdm_default_cell, ir_to_shape, shape_local_bounds, voxelize_shape,
};
use std::collections::BTreeMap;

#[test]
fn multilayer_pair_kernel_footprint_counts_every_abi_v2_pair_payload() {
    assert_eq!(
        checked_multilayer_pair_kernel_footprint([4, 5, 6], 3)
            .expect("small ABI v2 tensor footprint should be representable"),
        829_440
    );
}

mod frozen_spins_selection_compiler_tests {
    use std::{collections::BTreeMap, sync::OnceLock};

    use fullmag_ir::{
        BoundaryMembershipIR, ConstraintActivationIR, EmptySelectionPolicyIR,
        FrozenReferencePolicyIR, FrozenSpinsIR, GeometryPredicateIR, InactiveSelectionPolicyIR,
        ResolvedFrozenSpinsPlanIR, SelectionDefinitionIR, SelectionExprIR, SelectionFrameIR,
        SelectionMembershipPolicyIR, SelectionSamplingIR, SelectionValidationContext,
        FROZEN_SPINS_SCHEMA_VERSION, SELECTION_EXPR_SCHEMA_VERSION,
    };

    use crate::{
        compile_fdm_frozen_spins, compile_fem_frozen_spins, AffineTransform3, FdmFrozenSpinsDomain,
        FemIncidentElement, FemTrueDofDomain, FrozenSpinsCompileRequest, FrozenSpinsStateSnapshot,
        ResolvedFrozenSpinsReference, SelectionDofMembership,
    };

    fn constraint(id: &str, selector: SelectionExprIR) -> FrozenSpinsIR {
        FrozenSpinsIR {
            schema_version: FROZEN_SPINS_SCHEMA_VERSION.to_string(),
            id: id.to_string(),
            name: id.to_string(),
            enabled: true,
            selector,
            reference: FrozenReferencePolicyIR::CaptureCurrentAtActivation {},
            membership: SelectionMembershipPolicyIR::Static {},
            activation: ConstraintActivationIR::AllStages {},
            empty_selection: EmptySelectionPolicyIR::Error,
            inactive_selection: InactiveSelectionPolicyIR::WarnAndIntersect,
        }
    }

    fn membership(objects: &[&str], regions: &[(&str, &str)]) -> SelectionDofMembership {
        SelectionDofMembership {
            object_ids: objects.iter().map(|value| (*value).to_string()).collect(),
            region_ids: regions
                .iter()
                .map(|(object, region)| ((*object).to_string(), (*region).to_string()))
                .collect(),
        }
    }

    fn known_entities() -> &'static SelectionValidationContext {
        static KNOWN: OnceLock<SelectionValidationContext> = OnceLock::new();
        KNOWN.get_or_init(|| {
            SelectionValidationContext::new(
                ["magnet", "a", "b"],
                [
                    ("magnet", "left"),
                    ("magnet", "overlap"),
                    ("magnet", "right"),
                    ("b", "rim"),
                ],
            )
        })
    }

    fn compile_selector_error_code(
        selector: SelectionExprIR,
        selections: &[SelectionDefinitionIR],
    ) -> String {
        compile_selector_error_code_with_membership(
            selector,
            selections,
            SelectionMembershipPolicyIR::Static {},
        )
    }

    fn compile_selector_error_code_with_membership(
        selector: SelectionExprIR,
        selections: &[SelectionDefinitionIR],
        membership_policy: SelectionMembershipPolicyIR,
    ) -> String {
        let mut authored_constraint = constraint("selection", selector);
        authored_constraint.membership = membership_policy;
        let constraints = [authored_constraint];
        let memberships = [membership(&["magnet"], &[])];
        let active_mask = [true];
        let domain = FdmFrozenSpinsDomain {
            origin_m: [0.0; 3],
            counts: [1, 1, 1],
            cell_m: [1.0; 3],
            active_mask: &active_mask,
            memberships: &memberships,
            grid_fingerprint: "fdm-grid-v1",
        };
        let values = [[1.0, 0.0, 0.0]];
        let references = [ResolvedFrozenSpinsReference {
            constraint_id: "selection",
            values: &values,
            source_state_revision: Some(1),
            topology_fingerprint: "fdm-grid-v1",
        }];
        let transforms = BTreeMap::new();
        let request = FrozenSpinsCompileRequest {
            constraints: &constraints,
            selections,
            activation_stage_id: None,
            object_transforms: &transforms,
            known_entities: known_entities(),
            state_snapshot: None,
            resolved_references: &references,
            expected_source_state_revision: Some(1),
            expected_grid_or_mesh_fingerprint: "fdm-grid-v1",
        };
        compile_fdm_frozen_spins(&domain, &request)
            .expect_err("invalid selector must fail closed")
            .code()
            .to_string()
    }

    #[test]
    fn frozen_spins_fdm_exact_mask_intersects_inactive_cells_and_unions_overlaps() {
        let constraints = vec![
            constraint(
                "left",
                SelectionExprIR::InRegion {
                    object_id: "magnet".to_string(),
                    region_id: "left".to_string(),
                },
            ),
            constraint(
                "overlap",
                SelectionExprIR::InRegion {
                    object_id: "magnet".to_string(),
                    region_id: "overlap".to_string(),
                },
            ),
        ];
        let memberships = vec![
            membership(&["magnet"], &[("magnet", "left"), ("magnet", "overlap")]),
            membership(&["magnet"], &[("magnet", "overlap")]),
            membership(&["magnet"], &[("magnet", "right")]),
        ];
        let active_mask = vec![true, false, true];
        let domain = FdmFrozenSpinsDomain {
            origin_m: [0.0, 0.0, 0.0],
            counts: [3, 1, 1],
            cell_m: [1.0, 1.0, 1.0],
            active_mask: &active_mask,
            memberships: &memberships,
            grid_fingerprint: "fdm-grid-v1",
        };
        let current = vec![[1.0, 0.0, 0.0]; 3];
        let references = vec![
            ResolvedFrozenSpinsReference {
                constraint_id: "left",
                values: &current,
                source_state_revision: Some(7),
                topology_fingerprint: "fdm-grid-v1",
            },
            ResolvedFrozenSpinsReference {
                constraint_id: "overlap",
                values: &current,
                source_state_revision: Some(7),
                topology_fingerprint: "fdm-grid-v1",
            },
        ];
        let transforms = BTreeMap::<String, AffineTransform3>::new();
        let request = FrozenSpinsCompileRequest {
            constraints: &constraints,
            selections: &[],
            activation_stage_id: None,
            object_transforms: &transforms,
            known_entities: known_entities(),
            state_snapshot: None,
            resolved_references: &references,
            expected_source_state_revision: Some(7),
            expected_grid_or_mesh_fingerprint: "fdm-grid-v1",
        };

        let resolved = compile_fdm_frozen_spins(&domain, &request).unwrap();

        assert_eq!(resolved.frozen_mask, vec![true, false, false]);
        assert_eq!(resolved.frozen_dof_count, 1);
        assert_eq!(resolved.free_dof_count, 1);
        assert_eq!(resolved.source_state_revision, Some(7));
        assert_eq!(resolved.certificate.raw_candidate_dof_count, 2);
        assert_eq!(resolved.certificate.inactive_candidate_dof_count, 1);
        assert_eq!(resolved.certificate.bounds_m, Some([[0.5, 0.5, 0.5]; 2]));
        assert_eq!(resolved.mask_sha256.len(), 64);
        assert_eq!(resolved.certificate.mask_sha256, resolved.mask_sha256);
        assert_eq!(resolved.certificate.resolved_reference_sha256.len(), 64);
        assert_eq!(resolved.certificate.authored_fingerprints.len(), 2);
        assert!(resolved
            .certificate
            .authored_fingerprints
            .iter()
            .all(|fingerprint| fingerprint.selector_sha256.len() == 64));
        assert_eq!(
            compile_fdm_frozen_spins(&domain, &request).unwrap(),
            resolved,
            "same authored input, topology, revision, and references must be deterministic"
        );
        resolved.validate_against_active_mask(&active_mask).unwrap();
    }

    #[test]
    fn frozen_spins_overlap_compares_resolved_values_not_authored_reference_policy() {
        let mut constraints = vec![
            constraint("first", SelectionExprIR::AllMagnetic {}),
            constraint("second", SelectionExprIR::AllMagnetic {}),
        ];
        constraints[0].reference = FrozenReferencePolicyIR::InitialState {};
        constraints[1].reference = FrozenReferencePolicyIR::ExplicitFieldAsset {
            asset_id: "different-policy".to_string(),
        };
        let memberships = vec![membership(&["magnet"], &[])];
        let active_mask = vec![true];
        let domain = FdmFrozenSpinsDomain {
            origin_m: [0.0; 3],
            counts: [1, 1, 1],
            cell_m: [1.0; 3],
            active_mask: &active_mask,
            memberships: &memberships,
            grid_fingerprint: "fdm-grid-v1",
        };
        let first = [[1.0, 0.0, 0.0]];
        let second = [[0.0, 1.0, 0.0]];
        let references = vec![
            ResolvedFrozenSpinsReference {
                constraint_id: "first",
                values: &first,
                source_state_revision: None,
                topology_fingerprint: "fdm-grid-v1",
            },
            ResolvedFrozenSpinsReference {
                constraint_id: "second",
                values: &second,
                source_state_revision: None,
                topology_fingerprint: "fdm-grid-v1",
            },
        ];
        let transforms = BTreeMap::new();
        let request = FrozenSpinsCompileRequest {
            constraints: &constraints,
            selections: &[],
            activation_stage_id: None,
            object_transforms: &transforms,
            known_entities: known_entities(),
            state_snapshot: None,
            resolved_references: &references,
            expected_source_state_revision: None,
            expected_grid_or_mesh_fingerprint: "fdm-grid-v1",
        };

        let error = compile_fdm_frozen_spins(&domain, &request).unwrap_err();

        assert_eq!(error.code(), "frozen_reference_conflict");
        let message = error.to_string();
        assert!(message.contains("first"));
        assert!(message.contains("second"));
        assert!(message.contains("conflict_count=1"));
        assert!(message.contains("sample_dof_indices=[0]"));
    }

    #[test]
    fn frozen_spins_overlap_allows_different_policies_with_equal_resolved_values() {
        let mut constraints = vec![
            constraint("initial", SelectionExprIR::AllMagnetic {}),
            constraint("asset", SelectionExprIR::AllMagnetic {}),
        ];
        constraints[0].reference = FrozenReferencePolicyIR::InitialState {};
        constraints[1].reference = FrozenReferencePolicyIR::ExplicitFieldAsset {
            asset_id: "reference-field".to_string(),
        };
        let memberships = [membership(&["magnet"], &[])];
        let active_mask = [true];
        let domain = FdmFrozenSpinsDomain {
            origin_m: [0.0; 3],
            counts: [1, 1, 1],
            cell_m: [1.0; 3],
            active_mask: &active_mask,
            memberships: &memberships,
            grid_fingerprint: "fdm-grid-v1",
        };
        let values = [[1.0, 0.0, 0.0]];
        let references = [
            ResolvedFrozenSpinsReference {
                constraint_id: "initial",
                values: &values,
                source_state_revision: None,
                topology_fingerprint: "fdm-grid-v1",
            },
            ResolvedFrozenSpinsReference {
                constraint_id: "asset",
                values: &values,
                source_state_revision: None,
                topology_fingerprint: "fdm-grid-v1",
            },
        ];
        let transforms = BTreeMap::new();
        let request = FrozenSpinsCompileRequest {
            constraints: &constraints,
            selections: &[],
            activation_stage_id: None,
            object_transforms: &transforms,
            known_entities: known_entities(),
            state_snapshot: None,
            resolved_references: &references,
            expected_source_state_revision: None,
            expected_grid_or_mesh_fingerprint: "fdm-grid-v1",
        };

        let resolved = compile_fdm_frozen_spins(&domain, &request)
            .expect("resolved values, not authored policies, govern overlap legality");

        assert_eq!(resolved.frozen_mask, vec![true]);
        assert_eq!(resolved.constraint_ids, vec!["initial", "asset"]);
    }

    #[test]
    fn frozen_spins_capture_rejects_mixed_reference_revisions_before_publication() {
        let constraints = vec![
            constraint("first", SelectionExprIR::AllMagnetic {}),
            constraint("second", SelectionExprIR::AllMagnetic {}),
        ];
        let memberships = vec![membership(&["magnet"], &[])];
        let active_mask = vec![true];
        let domain = FdmFrozenSpinsDomain {
            origin_m: [0.0; 3],
            counts: [1, 1, 1],
            cell_m: [1.0; 3],
            active_mask: &active_mask,
            memberships: &memberships,
            grid_fingerprint: "fdm-grid-v1",
        };
        let captured = [[1.0, 0.0, 0.0]];
        let references = [
            ResolvedFrozenSpinsReference {
                constraint_id: "first",
                values: &captured,
                source_state_revision: Some(7),
                topology_fingerprint: "fdm-grid-v1",
            },
            ResolvedFrozenSpinsReference {
                constraint_id: "second",
                values: &captured,
                source_state_revision: Some(8),
                topology_fingerprint: "fdm-grid-v1",
            },
        ];
        let transforms = BTreeMap::new();
        let request = FrozenSpinsCompileRequest {
            constraints: &constraints,
            selections: &[],
            activation_stage_id: None,
            object_transforms: &transforms,
            known_entities: known_entities(),
            state_snapshot: None,
            resolved_references: &references,
            expected_source_state_revision: Some(7),
            expected_grid_or_mesh_fingerprint: "fdm-grid-v1",
        };

        let error = compile_fdm_frozen_spins(&domain, &request)
            .expect_err("mixed capture revisions must reject the whole activation");

        assert_eq!(error.code(), "selection_stale_revision");
    }

    #[test]
    fn frozen_spins_canonical_hash_preserves_typed_selector_errors() {
        let invalid_geometry = SelectionExprIR::InsideGeometry {
            geometry: GeometryPredicateIR::Box {
                center_m: [0.0; 3],
                size_m: [0.0, 1.0, 1.0],
            },
            frame: SelectionFrameIR::World {},
            sampling: SelectionSamplingIR::DofPoint {},
            boundary: BoundaryMembershipIR::default(),
        };
        assert_eq!(
            compile_selector_error_code(invalid_geometry, &[]),
            "selection_invalid_geometry"
        );

        let imported = SelectionExprIR::InsideGeometry {
            geometry: GeometryPredicateIR::ImportedSolid {
                asset_id: "mesh.stl".to_string(),
            },
            frame: SelectionFrameIR::World {},
            sampling: SelectionSamplingIR::DofPoint {},
            boundary: BoundaryMembershipIR::default(),
        };
        assert_eq!(
            compile_selector_error_code(imported, &[]),
            "selection_imported_solid_unqualified"
        );

        let cycle = vec![
            SelectionDefinitionIR {
                schema_version: SELECTION_EXPR_SCHEMA_VERSION.to_string(),
                id: "a".to_string(),
                name: None,
                expression: SelectionExprIR::Ref {
                    selection_id: "b".to_string(),
                },
            },
            SelectionDefinitionIR {
                schema_version: SELECTION_EXPR_SCHEMA_VERSION.to_string(),
                id: "b".to_string(),
                name: None,
                expression: SelectionExprIR::Ref {
                    selection_id: "a".to_string(),
                },
            },
        ];
        assert_eq!(
            compile_selector_error_code(
                SelectionExprIR::Ref {
                    selection_id: "a".to_string(),
                },
                &cycle,
            ),
            "selection_reference_cycle"
        );

        let mut too_deep = SelectionExprIR::AllMagnetic {};
        for _ in 0..65 {
            too_deep = SelectionExprIR::Not {
                expression: Box::new(too_deep),
            };
        }
        assert_eq!(
            compile_selector_error_code(too_deep, &[]),
            "selection_complexity_exceeded"
        );

        assert_eq!(
            compile_selector_error_code(
                SelectionExprIR::Ref {
                    selection_id: "missing".to_string(),
                },
                &[],
            ),
            "selection_unknown_reference"
        );

        assert_eq!(
            compile_selector_error_code(
                SelectionExprIR::Between {
                    value: fullmag_ir::SelectionScalarExprIR::Constant { value: 0.0 },
                    lower: f64::NAN,
                    upper: 1.0,
                    closed: fullmag_ir::ClosedIntervalIR::Both,
                },
                &[],
            ),
            "selection_invalid_constant"
        );

        let invalid_boundary = SelectionExprIR::InsideGeometry {
            geometry: GeometryPredicateIR::Sphere {
                center_m: [0.0; 3],
                radius_m: 1.0,
            },
            frame: SelectionFrameIR::World {},
            sampling: SelectionSamplingIR::DofPoint {},
            boundary: BoundaryMembershipIR::Inclusive {
                absolute_tolerance_m: -1.0,
                relative_tolerance: 0.0,
            },
        };
        assert_eq!(
            compile_selector_error_code(invalid_boundary, &[]),
            "selection_invalid_boundary"
        );

        let invalid_axis = SelectionExprIR::Compare {
            lhs: fullmag_ir::SelectionScalarExprIR::MagnetizationDot {
                axis: [2.0, 0.0, 0.0],
            },
            op: fullmag_ir::ComparisonOpIR::Gt,
            rhs: fullmag_ir::SelectionScalarExprIR::Constant { value: 0.0 },
            tolerance: fullmag_ir::ComparisonToleranceIR::default(),
        };
        assert_eq!(
            compile_selector_error_code_with_membership(
                invalid_axis,
                &[],
                SelectionMembershipPolicyIR::SnapshotAtActivation {},
            ),
            "selection_invalid_axis"
        );
    }

    #[test]
    fn frozen_spins_compare_rejects_nonzero_ignored_tolerance() {
        let selector = SelectionExprIR::Compare {
            lhs: fullmag_ir::SelectionScalarExprIR::Coordinate {
                component: fullmag_ir::CartesianComponentIR::X,
                frame: SelectionFrameIR::World {},
            },
            op: fullmag_ir::ComparisonOpIR::Gt,
            rhs: fullmag_ir::SelectionScalarExprIR::Constant { value: 0.0 },
            tolerance: fullmag_ir::ComparisonToleranceIR {
                atol: 1.0e-9,
                rtol: 0.0,
            },
        };

        assert_eq!(
            compile_selector_error_code(selector, &[]),
            "selection_compare_tolerance_unsupported"
        );
    }

    #[test]
    fn frozen_spins_zero_dof_rejects_singular_geometry_and_coordinate_frames() {
        let selectors = [
            SelectionExprIR::InsideGeometry {
                geometry: GeometryPredicateIR::Sphere {
                    center_m: [0.0; 3],
                    radius_m: 1.0,
                },
                frame: SelectionFrameIR::Object {
                    object_id: "magnet".to_string(),
                },
                sampling: SelectionSamplingIR::DofPoint {},
                boundary: BoundaryMembershipIR::default(),
            },
            SelectionExprIR::Compare {
                lhs: fullmag_ir::SelectionScalarExprIR::Coordinate {
                    component: fullmag_ir::CartesianComponentIR::X,
                    frame: SelectionFrameIR::Object {
                        object_id: "magnet".to_string(),
                    },
                },
                op: fullmag_ir::ComparisonOpIR::Gt,
                rhs: fullmag_ir::SelectionScalarExprIR::Constant { value: 0.0 },
                tolerance: Default::default(),
            },
        ];
        let transforms = BTreeMap::from([(
            "magnet".to_string(),
            AffineTransform3 {
                scale: [1.0, 0.0, 1.0],
                ..AffineTransform3::identity()
            },
        )]);
        let points = Vec::<[f64; 3]>::new();
        let incidents = Vec::<Vec<FemIncidentElement>>::new();
        let domain = FemTrueDofDomain {
            fe_order: 2,
            true_dof_points_m: &points,
            incident_elements: &incidents,
            mesh_fingerprint: "fem-mesh-v1",
        };
        let values = Vec::<[f64; 3]>::new();

        for (index, selector) in selectors.into_iter().enumerate() {
            let mut frozen = constraint("singular", selector);
            frozen.empty_selection = EmptySelectionPolicyIR::AllowNoop;
            let constraints = [frozen];
            let references = [ResolvedFrozenSpinsReference {
                constraint_id: "singular",
                values: &values,
                source_state_revision: Some(1),
                topology_fingerprint: "fem-mesh-v1",
            }];
            let request = FrozenSpinsCompileRequest {
                constraints: &constraints,
                selections: &[],
                activation_stage_id: None,
                object_transforms: &transforms,
                known_entities: known_entities(),
                state_snapshot: None,
                resolved_references: &references,
                expected_source_state_revision: Some(1),
                expected_grid_or_mesh_fingerprint: "fem-mesh-v1",
            };

            let error = compile_fem_frozen_spins(&domain, &request)
                .expect_err("singular frame must fail before an empty mask loop");
            assert_eq!(error.code(), "selection_singular_transform", "case {index}");
        }
    }

    #[test]
    fn frozen_spins_known_zero_dof_region_uses_empty_selection_policy() {
        let mut frozen = constraint(
            "empty-region",
            SelectionExprIR::InRegion {
                object_id: "magnet".to_string(),
                region_id: "authored-but-empty".to_string(),
            },
        );
        frozen.empty_selection = EmptySelectionPolicyIR::AllowNoop;
        let constraints = [frozen];
        let memberships = [membership(&["magnet"], &[])];
        let active_mask = [true];
        let domain = FdmFrozenSpinsDomain {
            origin_m: [0.0; 3],
            counts: [1, 1, 1],
            cell_m: [1.0; 3],
            active_mask: &active_mask,
            memberships: &memberships,
            grid_fingerprint: "fdm-grid-v1",
        };
        let values = [[1.0, 0.0, 0.0]];
        let references = [ResolvedFrozenSpinsReference {
            constraint_id: "empty-region",
            values: &values,
            source_state_revision: Some(1),
            topology_fingerprint: "fdm-grid-v1",
        }];
        let transforms = BTreeMap::new();
        let known_entities =
            SelectionValidationContext::new(["magnet"], [("magnet", "authored-but-empty")]);
        let request = FrozenSpinsCompileRequest {
            constraints: &constraints,
            selections: &[],
            activation_stage_id: None,
            object_transforms: &transforms,
            known_entities: &known_entities,
            state_snapshot: None,
            resolved_references: &references,
            expected_source_state_revision: Some(1),
            expected_grid_or_mesh_fingerprint: "fdm-grid-v1",
        };

        let resolved = compile_fdm_frozen_spins(&domain, &request)
            .expect("known region without realized DOFs is a valid no-op");

        assert_eq!(resolved.frozen_mask, vec![false]);
        assert_eq!(resolved.frozen_dof_count, 0);
        assert_eq!(resolved.free_dof_count, 1);
    }

    #[test]
    fn frozen_spins_state_membership_requires_current_matching_snapshot_revision() {
        let mut state_constraint = constraint(
            "positive_x",
            SelectionExprIR::Compare {
                lhs: fullmag_ir::SelectionScalarExprIR::MagnetizationComponent {
                    component: fullmag_ir::CartesianComponentIR::X,
                },
                op: fullmag_ir::ComparisonOpIR::Gt,
                rhs: fullmag_ir::SelectionScalarExprIR::Constant { value: 0.0 },
                tolerance: Default::default(),
            },
        );
        state_constraint.membership = SelectionMembershipPolicyIR::SnapshotAtActivation {};
        let constraints = vec![state_constraint];
        let memberships = vec![membership(&["magnet"], &[])];
        let active_mask = vec![true];
        let state = [[1.0, 0.0, 0.0]];
        let domain = FdmFrozenSpinsDomain {
            origin_m: [0.0; 3],
            counts: [1, 1, 1],
            cell_m: [1.0; 3],
            active_mask: &active_mask,
            memberships: &memberships,
            grid_fingerprint: "fdm-grid-v1",
        };
        let references = [ResolvedFrozenSpinsReference {
            constraint_id: "positive_x",
            values: &state,
            source_state_revision: Some(9),
            topology_fingerprint: "fdm-grid-v1",
        }];
        let transforms = BTreeMap::new();
        let request = FrozenSpinsCompileRequest {
            constraints: &constraints,
            selections: &[],
            activation_stage_id: None,
            object_transforms: &transforms,
            known_entities: known_entities(),
            state_snapshot: Some(FrozenSpinsStateSnapshot {
                magnetization: &state,
                revision: 8,
            }),
            resolved_references: &references,
            expected_source_state_revision: Some(9),
            expected_grid_or_mesh_fingerprint: "fdm-grid-v1",
        };

        let error = compile_fdm_frozen_spins(&domain, &request).unwrap_err();

        assert_eq!(error.code(), "selection_stale_revision");
    }

    #[test]
    fn frozen_spins_state_snapshot_materializes_exact_mask_at_matching_revision() {
        let mut state_constraint = constraint(
            "positive_x",
            SelectionExprIR::Compare {
                lhs: fullmag_ir::SelectionScalarExprIR::MagnetizationComponent {
                    component: fullmag_ir::CartesianComponentIR::X,
                },
                op: fullmag_ir::ComparisonOpIR::Gt,
                rhs: fullmag_ir::SelectionScalarExprIR::Constant { value: 0.0 },
                tolerance: Default::default(),
            },
        );
        state_constraint.membership = SelectionMembershipPolicyIR::SnapshotAtActivation {};
        let constraints = vec![state_constraint];
        let memberships = vec![membership(&["magnet"], &[]); 2];
        let active_mask = vec![true, true];
        let state = [[1.0, 0.0, 0.0], [-1.0, 0.0, 0.0]];
        let domain = FdmFrozenSpinsDomain {
            origin_m: [0.0; 3],
            counts: [2, 1, 1],
            cell_m: [1.0; 3],
            active_mask: &active_mask,
            memberships: &memberships,
            grid_fingerprint: "fdm-grid-v1",
        };
        let references = [ResolvedFrozenSpinsReference {
            constraint_id: "positive_x",
            values: &state,
            source_state_revision: Some(9),
            topology_fingerprint: "fdm-grid-v1",
        }];
        let transforms = BTreeMap::new();
        let request = FrozenSpinsCompileRequest {
            constraints: &constraints,
            selections: &[],
            activation_stage_id: None,
            object_transforms: &transforms,
            known_entities: known_entities(),
            state_snapshot: Some(FrozenSpinsStateSnapshot {
                magnetization: &state,
                revision: 9,
            }),
            resolved_references: &references,
            expected_source_state_revision: Some(9),
            expected_grid_or_mesh_fingerprint: "fdm-grid-v1",
        };

        let resolved = compile_fdm_frozen_spins(&domain, &request).unwrap();

        assert_eq!(resolved.frozen_mask, vec![true, false]);
        assert_eq!(resolved.source_state_revision, Some(9));
    }

    #[test]
    fn frozen_spins_inside_geometry_adapts_canonical_ir_in_object_frame() {
        let constraints = vec![constraint(
            "object_box",
            SelectionExprIR::InsideGeometry {
                geometry: GeometryPredicateIR::Box {
                    center_m: [0.0; 3],
                    size_m: [1.0; 3],
                },
                frame: SelectionFrameIR::Object {
                    object_id: "magnet".to_string(),
                },
                sampling: SelectionSamplingIR::DofPoint {},
                boundary: BoundaryMembershipIR::default(),
            },
        )];
        let memberships = vec![membership(&["magnet"], &[])];
        let active_mask = vec![true];
        let values = [[1.0, 0.0, 0.0]];
        let domain = FdmFrozenSpinsDomain {
            origin_m: [10.0, 0.0, 0.0],
            counts: [1, 1, 1],
            cell_m: [1.0; 3],
            active_mask: &active_mask,
            memberships: &memberships,
            grid_fingerprint: "fdm-grid-v1",
        };
        let references = [ResolvedFrozenSpinsReference {
            constraint_id: "object_box",
            values: &values,
            source_state_revision: Some(1),
            topology_fingerprint: "fdm-grid-v1",
        }];
        let transforms = BTreeMap::from([(
            "magnet".to_string(),
            AffineTransform3 {
                translation_m: [10.0, 0.0, 0.0],
                ..AffineTransform3::identity()
            },
        )]);
        let request = FrozenSpinsCompileRequest {
            constraints: &constraints,
            selections: &[],
            activation_stage_id: None,
            object_transforms: &transforms,
            known_entities: known_entities(),
            state_snapshot: None,
            resolved_references: &references,
            expected_source_state_revision: Some(1),
            expected_grid_or_mesh_fingerprint: "fdm-grid-v1",
        };

        let resolved = compile_fdm_frozen_spins(&domain, &request).unwrap();

        assert_eq!(resolved.frozen_mask, vec![true]);
        assert_eq!(
            resolved.certificate.evaluator_id,
            "selection.fdm_cell_center.v1"
        );
    }

    #[test]
    fn frozen_spins_topology_mismatch_fails_before_mask_materialization() {
        let constraints = vec![constraint("all", SelectionExprIR::AllMagnetic {})];
        let memberships = vec![membership(&["magnet"], &[])];
        let active_mask = vec![true];
        let values = [[1.0, 0.0, 0.0]];
        let references = [ResolvedFrozenSpinsReference {
            constraint_id: "all",
            values: &values,
            source_state_revision: Some(1),
            topology_fingerprint: "old-grid",
        }];
        let domain = FdmFrozenSpinsDomain {
            origin_m: [0.0; 3],
            counts: [1, 1, 1],
            cell_m: [1.0; 3],
            active_mask: &active_mask,
            memberships: &memberships,
            grid_fingerprint: "new-grid",
        };
        let transforms = BTreeMap::new();
        let request = FrozenSpinsCompileRequest {
            constraints: &constraints,
            selections: &[],
            activation_stage_id: None,
            object_transforms: &transforms,
            known_entities: known_entities(),
            state_snapshot: None,
            resolved_references: &references,
            expected_source_state_revision: Some(1),
            expected_grid_or_mesh_fingerprint: "old-grid",
        };

        let error = compile_fdm_frozen_spins(&domain, &request).unwrap_err();

        assert_eq!(error.code(), "selection_topology_mismatch");
    }

    #[test]
    fn frozen_spins_fdm_topology_and_size_fail_before_point_materialization() {
        use crate::selection::{
            fdm_point_materialization_count, reset_fdm_point_materialization_count,
        };

        let constraints = vec![constraint("all", SelectionExprIR::AllMagnetic {})];
        let memberships = vec![membership(&["magnet"], &[])];
        let active_mask = vec![true];
        let values = [[1.0, 0.0, 0.0]];
        let references = [ResolvedFrozenSpinsReference {
            constraint_id: "all",
            values: &values,
            source_state_revision: Some(1),
            topology_fingerprint: "expected-grid",
        }];
        let transforms = BTreeMap::new();
        let request = FrozenSpinsCompileRequest {
            constraints: &constraints,
            selections: &[],
            activation_stage_id: None,
            object_transforms: &transforms,
            known_entities: known_entities(),
            state_snapshot: None,
            resolved_references: &references,
            expected_source_state_revision: Some(1),
            expected_grid_or_mesh_fingerprint: "expected-grid",
        };

        reset_fdm_point_materialization_count();
        let topology_domain = FdmFrozenSpinsDomain {
            origin_m: [0.0; 3],
            counts: [1, 1, 1],
            cell_m: [1.0; 3],
            active_mask: &active_mask,
            memberships: &memberships,
            grid_fingerprint: "different-grid",
        };
        let error = compile_fdm_frozen_spins(&topology_domain, &request).unwrap_err();
        assert_eq!(error.code(), "selection_topology_mismatch");
        assert_eq!(fdm_point_materialization_count(), 0);

        let size_domain = FdmFrozenSpinsDomain {
            origin_m: [0.0; 3],
            counts: [2, 1, 1],
            cell_m: [1.0; 3],
            active_mask: &active_mask,
            memberships: &memberships,
            grid_fingerprint: "expected-grid",
        };
        let error = compile_fdm_frozen_spins(&size_domain, &request).unwrap_err();
        assert_eq!(error.code(), "selection_domain_size_mismatch");
        assert_eq!(fdm_point_materialization_count(), 0);
    }

    #[test]
    fn frozen_spins_fem_p1_p2_use_any_incident_magnetic_true_dof_policy() {
        let constraints = vec![constraint(
            "object_a",
            SelectionExprIR::InObject {
                object_id: "a".to_string(),
            },
        )];
        let points = vec![
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [2.0, 0.0, 0.0],
            [3.0, 0.0, 0.0],
            [4.0, 0.0, 0.0],
        ];
        let incidents = vec![
            vec![FemIncidentElement::magnetic("a", &[])],
            vec![
                FemIncidentElement::magnetic("a", &[]),
                FemIncidentElement::air(),
            ],
            vec![FemIncidentElement::air()],
            vec![FemIncidentElement::magnetic("b", &["rim"])],
            vec![
                FemIncidentElement::magnetic("a", &[]),
                FemIncidentElement::magnetic("b", &[]),
            ],
        ];
        let reference_values = vec![[1.0, 0.0, 0.0]; points.len()];
        let references = [ResolvedFrozenSpinsReference {
            constraint_id: "object_a",
            values: &reference_values,
            source_state_revision: Some(4),
            topology_fingerprint: "fem-mesh-v1",
        }];
        let transforms = BTreeMap::new();
        let request = FrozenSpinsCompileRequest {
            constraints: &constraints,
            selections: &[],
            activation_stage_id: None,
            object_transforms: &transforms,
            known_entities: known_entities(),
            state_snapshot: None,
            resolved_references: &references,
            expected_source_state_revision: Some(4),
            expected_grid_or_mesh_fingerprint: "fem-mesh-v1",
        };

        for fe_order in [1, 2] {
            let domain = FemTrueDofDomain {
                fe_order,
                true_dof_points_m: &points,
                incident_elements: &incidents,
                mesh_fingerprint: "fem-mesh-v1",
            };
            let resolved = compile_fem_frozen_spins(&domain, &request).unwrap();
            assert_eq!(
                resolved.frozen_mask,
                vec![true, true, false, false, true],
                "P{fe_order} true-DOF mask"
            );
            assert_eq!(resolved.frozen_dof_count, 3);
            assert_eq!(resolved.free_dof_count, 1);
        }
    }

    #[test]
    fn frozen_spins_fem_p2_edge_and_face_true_dofs_preserve_incident_membership() {
        // Q2 hexahedral Lagrange nodes are the tensor product of the local
        // shape-function abscissae {0, 1/2, 1}. Build global true DOFs by
        // deduplicating those nodes across adjacent element topology.
        let elements = [
            ([0_i32, 0, 0], Some("a")),
            ([1_i32, 0, 0], Some("b")),
            ([0_i32, 1, 0], None),
        ];
        let mut topology = BTreeMap::<[i32; 3], Vec<FemIncidentElement>>::new();
        for (origin, object_id) in elements {
            for local_z in 0..=2 {
                for local_y in 0..=2 {
                    for local_x in 0..=2 {
                        let key = [
                            2 * origin[0] + local_x,
                            2 * origin[1] + local_y,
                            2 * origin[2] + local_z,
                        ];
                        topology.entry(key).or_default().push(match object_id {
                            Some(object_id) => FemIncidentElement::magnetic(object_id, &[]),
                            None => FemIncidentElement::air(),
                        });
                    }
                }
            }
        }
        let (points, incidents): (Vec<_>, Vec<_>) = topology
            .into_iter()
            .map(|(key, incident)| (key.map(|value| f64::from(value) * 0.5), incident))
            .unzip();
        let constraints = vec![constraint(
            "object_a",
            SelectionExprIR::InObject {
                object_id: "a".to_string(),
            },
        )];
        let values = vec![[1.0, 0.0, 0.0]; points.len()];
        let references = [ResolvedFrozenSpinsReference {
            constraint_id: "object_a",
            values: &values,
            source_state_revision: Some(4),
            topology_fingerprint: "fem-p2-mesh-v1",
        }];
        let transforms = BTreeMap::new();
        let request = FrozenSpinsCompileRequest {
            constraints: &constraints,
            selections: &[],
            activation_stage_id: None,
            object_transforms: &transforms,
            known_entities: known_entities(),
            state_snapshot: None,
            resolved_references: &references,
            expected_source_state_revision: Some(4),
            expected_grid_or_mesh_fingerprint: "fem-p2-mesh-v1",
        };
        let domain = FemTrueDofDomain {
            fe_order: 2,
            true_dof_points_m: &points,
            incident_elements: &incidents,
            mesh_fingerprint: "fem-p2-mesh-v1",
        };

        let resolved = compile_fem_frozen_spins(&domain, &request).unwrap();

        let expected_mask: Vec<_> = points
            .iter()
            .map(|point| {
                point
                    .iter()
                    .all(|coordinate| (0.0..=1.0).contains(coordinate))
            })
            .collect();
        assert_eq!(resolved.frozen_mask, expected_mask);
        assert_eq!(resolved.frozen_dof_count, 27);
        assert_eq!(resolved.free_dof_count, 18);

        let selected_at = |point: [f64; 3]| {
            let index = points
                .iter()
                .position(|candidate| *candidate == point)
                .expect("Q2 topology must contain requested shape-function carrier");
            resolved.frozen_mask[index]
        };
        assert!(selected_at([0.5, 0.0, 0.0])); // Q2 edge, object a only
        assert!(selected_at([1.0, 0.5, 0.5])); // Q2 face, magnetic a/b
        assert!(selected_at([0.5, 1.0, 0.5])); // Q2 face, magnetic a/air
        assert!(!selected_at([1.5, 0.0, 0.0])); // Q2 edge, object b only
        assert!(!selected_at([0.0, 1.5, 0.0])); // Q2 edge, air only
    }

    #[test]
    fn frozen_spins_fem_topology_mismatch_fails_before_membership_materialization() {
        use crate::selection::{
            fem_membership_materialization_count, reset_fem_membership_materialization_count,
        };

        let constraints = vec![constraint("all", SelectionExprIR::AllMagnetic {})];
        let points = [[0.0, 0.0, 0.0]];
        let incidents = [vec![FemIncidentElement::magnetic("magnet", &[])]];
        let values = [[1.0, 0.0, 0.0]];
        let references = [ResolvedFrozenSpinsReference {
            constraint_id: "all",
            values: &values,
            source_state_revision: Some(1),
            topology_fingerprint: "expected-mesh",
        }];
        let transforms = BTreeMap::new();
        let request = FrozenSpinsCompileRequest {
            constraints: &constraints,
            selections: &[],
            activation_stage_id: None,
            object_transforms: &transforms,
            known_entities: known_entities(),
            state_snapshot: None,
            resolved_references: &references,
            expected_source_state_revision: Some(1),
            expected_grid_or_mesh_fingerprint: "expected-mesh",
        };
        let domain = FemTrueDofDomain {
            fe_order: 2,
            true_dof_points_m: &points,
            incident_elements: &incidents,
            mesh_fingerprint: "stale-mesh",
        };

        reset_fem_membership_materialization_count();
        let error = compile_fem_frozen_spins(&domain, &request).unwrap_err();

        assert_eq!(error.code(), "selection_topology_mismatch");
        assert_eq!(fem_membership_materialization_count(), 0);
    }

    #[test]
    fn frozen_spins_adapter_covers_world_object_affine_and_composite_geometry() {
        let object_selector = SelectionExprIR::InsideGeometry {
            geometry: GeometryPredicateIR::Ellipsoid {
                center_m: [1.0, 0.0, 0.0],
                radii_m: [0.3; 3],
            },
            frame: SelectionFrameIR::Object {
                object_id: "magnet".to_string(),
            },
            sampling: SelectionSamplingIR::DofPoint {},
            boundary: BoundaryMembershipIR::default(),
        };
        let world_selector = SelectionExprIR::InsideGeometry {
            geometry: GeometryPredicateIR::Complement {
                geometry: Box::new(GeometryPredicateIR::Xor {
                    a: Box::new(GeometryPredicateIR::Ellipsoid {
                        center_m: [11.0, 0.0, 0.0],
                        radii_m: [0.3; 3],
                    }),
                    b: Box::new(GeometryPredicateIR::Sphere {
                        center_m: [13.0, 0.0, 0.0],
                        radius_m: 0.3,
                    }),
                }),
                domain: Box::new(GeometryPredicateIR::Box {
                    center_m: [12.0, 0.0, 0.0],
                    size_m: [3.0, 1.0, 1.0],
                }),
            },
            frame: SelectionFrameIR::World {},
            sampling: SelectionSamplingIR::DofPoint {},
            boundary: BoundaryMembershipIR::default(),
        };
        let constraints = vec![
            constraint("object-affine", object_selector),
            constraint("world-composite", world_selector),
        ];
        let memberships = vec![membership(&["magnet"], &[]); 3];
        let active_mask = vec![true; 3];
        let domain = FdmFrozenSpinsDomain {
            origin_m: [10.5, -0.5, -0.5],
            counts: [3, 1, 1],
            cell_m: [1.0; 3],
            active_mask: &active_mask,
            memberships: &memberships,
            grid_fingerprint: "fdm-affine-v1",
        };
        let values = vec![[1.0, 0.0, 0.0]; 3];
        let references = [
            ResolvedFrozenSpinsReference {
                constraint_id: "object-affine",
                values: &values,
                source_state_revision: Some(2),
                topology_fingerprint: "fdm-affine-v1",
            },
            ResolvedFrozenSpinsReference {
                constraint_id: "world-composite",
                values: &values,
                source_state_revision: Some(2),
                topology_fingerprint: "fdm-affine-v1",
            },
        ];
        let transforms = BTreeMap::from([(
            "magnet".to_string(),
            AffineTransform3 {
                translation_m: [10.0, 0.0, 0.0],
                rotation_xyzw: [
                    0.0,
                    0.0,
                    std::f64::consts::FRAC_1_SQRT_2,
                    std::f64::consts::FRAC_1_SQRT_2,
                ],
                scale: [2.0, 0.5, 1.0],
                pivot_m: [1.0, 0.0, 0.0],
            },
        )]);
        let request = FrozenSpinsCompileRequest {
            constraints: &constraints,
            selections: &[],
            activation_stage_id: None,
            object_transforms: &transforms,
            known_entities: known_entities(),
            state_snapshot: None,
            resolved_references: &references,
            expected_source_state_revision: Some(2),
            expected_grid_or_mesh_fingerprint: "fdm-affine-v1",
        };

        let resolved = compile_fdm_frozen_spins(&domain, &request).unwrap();

        assert_eq!(resolved.frozen_mask, vec![true, true, false]);
    }

    #[test]
    fn frozen_spins_public_adapter_materializes_direct_affine_ir_in_world_and_object_frames() {
        let direct_affine = |translation_m| GeometryPredicateIR::Affine {
            geometry: Box::new(GeometryPredicateIR::Sphere {
                center_m: [0.0; 3],
                radius_m: 0.2,
            }),
            translation_m,
            rotation_xyzw: [
                0.0,
                0.0,
                std::f64::consts::FRAC_1_SQRT_2,
                std::f64::consts::FRAC_1_SQRT_2,
            ],
            scale: [2.0, 0.5, 1.0],
            pivot_m: [0.25, 0.25, 0.0],
        };
        let constraints = vec![
            constraint(
                "world-direct-affine",
                SelectionExprIR::InsideGeometry {
                    geometry: direct_affine([0.125, 0.75, 0.5]),
                    frame: SelectionFrameIR::World {},
                    sampling: SelectionSamplingIR::DofPoint {},
                    boundary: BoundaryMembershipIR::default(),
                },
            ),
            constraint(
                "object-direct-affine",
                SelectionExprIR::InsideGeometry {
                    geometry: direct_affine([0.0, 0.0, 0.5]),
                    frame: SelectionFrameIR::Object {
                        object_id: "magnet".to_string(),
                    },
                    sampling: SelectionSamplingIR::DofPoint {},
                    boundary: BoundaryMembershipIR::default(),
                },
            ),
        ];
        let memberships = vec![membership(&["magnet"], &[]); 3];
        let active_mask = vec![true; 3];
        let domain = FdmFrozenSpinsDomain {
            origin_m: [0.0; 3],
            counts: [3, 1, 1],
            cell_m: [1.0; 3],
            active_mask: &active_mask,
            memberships: &memberships,
            grid_fingerprint: "fdm-direct-affine-v1",
        };
        let values = vec![[1.0, 0.0, 0.0]; 3];
        let references = [
            ResolvedFrozenSpinsReference {
                constraint_id: "world-direct-affine",
                values: &values,
                source_state_revision: Some(2),
                topology_fingerprint: "fdm-direct-affine-v1",
            },
            ResolvedFrozenSpinsReference {
                constraint_id: "object-direct-affine",
                values: &values,
                source_state_revision: Some(2),
                topology_fingerprint: "fdm-direct-affine-v1",
            },
        ];
        let transforms = BTreeMap::from([(
            "magnet".to_string(),
            AffineTransform3 {
                translation_m: [1.0, 0.0, 0.0],
                rotation_xyzw: [
                    0.0,
                    0.0,
                    std::f64::consts::FRAC_1_SQRT_2,
                    std::f64::consts::FRAC_1_SQRT_2,
                ],
                scale: [2.0, 0.5, 1.0],
                pivot_m: [0.25, 0.25, 0.0],
            },
        )]);
        let request = FrozenSpinsCompileRequest {
            constraints: &constraints,
            selections: &[],
            activation_stage_id: None,
            object_transforms: &transforms,
            known_entities: known_entities(),
            state_snapshot: None,
            resolved_references: &references,
            expected_source_state_revision: Some(2),
            expected_grid_or_mesh_fingerprint: "fdm-direct-affine-v1",
        };

        let resolved = compile_fdm_frozen_spins(&domain, &request).unwrap();

        assert_eq!(resolved.frozen_mask, vec![true, true, false]);

        for (constraint_index, expected_mask) in
            [(0, vec![true, false, false]), (1, vec![false, true, false])]
        {
            let one_constraint = [constraints[constraint_index].clone()];
            let one_reference = [references[constraint_index]];
            let one_request = FrozenSpinsCompileRequest {
                constraints: &one_constraint,
                selections: &[],
                activation_stage_id: None,
                object_transforms: &transforms,
                known_entities: known_entities(),
                state_snapshot: None,
                resolved_references: &one_reference,
                expected_source_state_revision: Some(2),
                expected_grid_or_mesh_fingerprint: "fdm-direct-affine-v1",
            };
            assert_eq!(
                compile_fdm_frozen_spins(&domain, &one_request)
                    .unwrap()
                    .frozen_mask,
                expected_mask
            );
        }
    }

    #[test]
    fn frozen_spins_all_active_dofs_frozen_is_a_finite_counted_noop_plan() {
        let constraints = vec![constraint("all", SelectionExprIR::AllMagnetic {})];
        let memberships = vec![membership(&["magnet"], &[]); 2];
        let active_mask = vec![true, true];
        let values = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        let domain = FdmFrozenSpinsDomain {
            origin_m: [0.0; 3],
            counts: [2, 1, 1],
            cell_m: [1.0; 3],
            active_mask: &active_mask,
            memberships: &memberships,
            grid_fingerprint: "fdm-grid-v1",
        };
        let references = [ResolvedFrozenSpinsReference {
            constraint_id: "all",
            values: &values,
            source_state_revision: Some(3),
            topology_fingerprint: "fdm-grid-v1",
        }];
        let transforms = BTreeMap::new();
        let request = FrozenSpinsCompileRequest {
            constraints: &constraints,
            selections: &[],
            activation_stage_id: None,
            object_transforms: &transforms,
            known_entities: known_entities(),
            state_snapshot: None,
            resolved_references: &references,
            expected_source_state_revision: Some(3),
            expected_grid_or_mesh_fingerprint: "fdm-grid-v1",
        };

        let ResolvedFrozenSpinsPlanIR {
            frozen_dof_count,
            free_dof_count,
            all_active_dofs_frozen,
            ..
        } = compile_fdm_frozen_spins(&domain, &request).unwrap();

        assert_eq!(frozen_dof_count, 2);
        assert_eq!(free_dof_count, 0);
        assert!(all_active_dofs_frozen);
    }
}

#[test]
fn multilayer_pair_kernel_footprint_exposes_l_squared_cost_beyond_shift_telemetry() {
    let abi_v2_bytes = checked_multilayer_pair_kernel_footprint([262_144, 1, 1], 8)
        .expect("ABI v2 tensor footprint should be representable");
    let shift_only_bytes = 2_097_152_u64 * 6 * 16 * 15;

    assert_eq!(abi_v2_bytes, 12 * 1024 * 1024 * 1024);
    assert!(shift_only_bytes < FDM_GRID_MAX_BYTES);
    assert!(abi_v2_bytes > FDM_GRID_MAX_BYTES);
}

#[test]
fn multilayer_pair_kernel_footprint_rejects_pair_count_above_abi_v2_u32_limit() {
    let error = checked_multilayer_pair_kernel_footprint([1, 1, 1], 65_536)
        .expect_err("ABI v2 must reject L squared above its u32 pair-count limit");
    assert!(error
        .reasons
        .iter()
        .any(|reason| reason.contains("u32 limit")));
}

#[test]
fn multilayer_pair_kernel_footprint_rejects_padded_and_byte_overflow() {
    let padded_error = checked_multilayer_pair_kernel_footprint([u32::MAX, u32::MAX, 1], 1)
        .expect_err("padded cell product must not wrap");
    assert!(padded_error
        .reasons
        .iter()
        .any(|reason| reason.contains("padded cell count overflow")));

    let bytes_error = checked_multilayer_pair_kernel_footprint([u32::MAX, 1, 1], 65_535)
        .expect_err("ABI v2 byte product must not wrap");
    assert!(bytes_error
        .reasons
        .iter()
        .any(|reason| reason.contains("payload byte overflow")));
}

fn resolved_stage_autosave(
    stage_id: &str,
    format: AutosaveFormatIR,
    layout: AutosaveLayoutIR,
    clock: ResolvedAutosaveClock,
) -> ResolvedStageAutosave {
    ResolvedStageAutosave {
        stage_id: stage_id.into(),
        target: "main".into(),
        layout,
        format,
        table_quantities: vec!["step".into(), "mx".into()],
        field_quantities: vec!["m".into()],
        mesh_identity: "mesh-v1".into(),
        component_count: 3,
        clock,
        requested: serde_json::from_value(serde_json::json!({
            "target": "main",
            "layout": layout,
            "format": format,
            "table": {"every_steps": 10, "quantities": ["step", "mx"]},
            "fields": [{"quantity": "m", "every_steps": 10}]
        }))
        .unwrap(),
    }
}

#[test]
fn stage_autosave_planning_accepts_relax_and_run_in_one_continuous_target() {
    let relax = resolved_stage_autosave(
        "relax",
        AutosaveFormatIR::Zarr,
        AutosaveLayoutIR::Continuous,
        ResolvedAutosaveClock::AcceptedStep,
    );
    let mut run = relax.clone();
    run.stage_id = "run".into();
    run.clock = ResolvedAutosaveClock::PhysicalTime;

    validate_continuous_autosave_targets(&[relax, run])
        .expect("stage indexes preserve each clock kind without schema drift");
}

#[test]
fn stage_autosave_planning_reports_every_continuous_schema_conflict() {
    let baseline = resolved_stage_autosave(
        "first",
        AutosaveFormatIR::Zarr,
        AutosaveLayoutIR::Continuous,
        ResolvedAutosaveClock::AcceptedStep,
    );
    let mut conflicting = baseline.clone();
    conflicting.stage_id = "second".into();
    conflicting.format = AutosaveFormatIR::Hdf5;
    conflicting.table_quantities = vec!["step".into(), "my".into()];
    conflicting.field_quantities = vec!["H_demag".into()];
    conflicting.mesh_identity = "mesh-v2".into();
    conflicting.component_count = 1;

    let error = validate_continuous_autosave_targets(&[baseline, conflicting])
        .expect_err("continuous schema drift must fail closed");
    for expected in [
        "format differs",
        "table schema differs",
        "field set differs",
        "mesh identity differs",
        "component count differs",
    ] {
        assert!(
            error.reasons.iter().any(|reason| reason.contains(expected)),
            "missing {expected:?} in {:?}",
            error.reasons
        );
    }
}

#[test]
fn stage_autosave_planning_keeps_separate_targets_independent() {
    let first = resolved_stage_autosave(
        "first",
        AutosaveFormatIR::Zarr,
        AutosaveLayoutIR::Separate,
        ResolvedAutosaveClock::AcceptedStep,
    );
    let mut second = first.clone();
    second.stage_id = "second".into();
    second.format = AutosaveFormatIR::Txt;
    second.table_quantities = vec!["step".into()];
    second.field_quantities.clear();

    validate_continuous_autosave_targets(&[first, second])
        .expect("separate layouts do not share a schema registry");
}

#[test]
fn stage_autosave_hdf5_capability_fails_closed_when_unavailable() {
    let stage = resolved_stage_autosave(
        "run",
        AutosaveFormatIR::Hdf5,
        AutosaveLayoutIR::Continuous,
        ResolvedAutosaveClock::PhysicalTime,
    );
    let error = validate_stage_autosave_capabilities(&[stage.clone()], false)
        .expect_err("missing HDF5 capability must fail closed");
    assert!(error.reasons[0].contains("stage_autosave_hdf5"));
    validate_stage_autosave_capabilities(&[stage], true)
        .expect("available HDF5 capability should accept the stage");
}

#[test]
fn run_stage_autosave_fields_are_added_to_runtime_outputs_without_duplicates() {
    let mut problem = ProblemIR::bootstrap_example();
    problem.study.sampling_mut().outputs = vec![OutputIR::Field {
        name: "m".into(),
        every_seconds: 5e-12,
    }];
    problem.study.sampling_mut().stage_autosave = Some(
        serde_json::from_value(serde_json::json!({
            "kind": "stage_autosave",
            "target": "main",
            "layout": "continuous",
            "format": "zarr",
            "fields": [{"quantity": "m", "every_seconds": 2e-12}]
        }))
        .unwrap(),
    );
    let outputs = crate::sampling::runtime_outputs(&problem);
    assert_eq!(
        outputs
            .iter()
            .filter(|output| matches!(output, OutputIR::Field { name, .. } if name == "m"))
            .count(),
        1
    );
    assert!(matches!(
        outputs.as_slice(),
        [OutputIR::Field {
            name,
            every_seconds
        }] if name == "m" && *every_seconds == 2e-12
    ));
}

fn auto_sampling_problem(cutoffs_hz: &[f64], active_stage_id: Option<&str>) -> ProblemIR {
    let mut problem = ProblemIR::bootstrap_example();
    if let Some(stage_id) = active_stage_id {
        problem
            .problem_meta
            .runtime_metadata
            .insert("active_stage_id".into(), serde_json::json!(stage_id));
    }
    problem.study.sampling_mut().table_autosave = Some(TableAutosaveIR {
        kind: "table_autosave".into(),
        table_id: "default".into(),
        sample_period_s: None,
        sample_period_policy: Some(SamplingPeriodPolicyIR::AutoSincCutoff {
            nyquist_guard_factor: AUTO_SINC_NYQUIST_GUARD_FACTOR,
        }),
        resolved_sample_period_s: None,
        every_steps: None,
        quantities: vec!["t".into(), "my".into()],
        expressions: vec![],
    });
    problem.study.sampling_mut().outputs = vec![
        OutputIR::FieldAuto {
            name: "m".into(),
            sample_period_policy: SamplingPeriodPolicyIR::AutoSincCutoff {
                nyquist_guard_factor: AUTO_SINC_NYQUIST_GUARD_FACTOR,
            },
        },
        OutputIR::ScalarAuto {
            name: "E_total".into(),
            sample_period_policy: SamplingPeriodPolicyIR::AutoSincCutoff {
                nyquist_guard_factor: AUTO_SINC_NYQUIST_GUARD_FACTOR,
            },
        },
    ];
    problem.field_drives = cutoffs_hz
        .iter()
        .enumerate()
        .map(|(index, cutoff_hz)| RegionalFieldDriveIR {
            id: format!("drive-{}", index + 1),
            name: format!("Drive {}", index + 1),
            kind: FieldDriveKindIR::Regional,
            enabled: true,
            target: FieldTargetIR::Global {},
            amplitude_b_t: 1.0e-3,
            direction: [0.0, 1.0, 0.0],
            spatial_profile: FieldSpatialProfileIR::Uniform {},
            waveform: TimeDependenceIR::SincPulse {
                cutoff_hz: *cutoff_hz,
                t0: 50.0e-12,
                amplitude: 1.0,
            },
            time_origin: FieldTimeOriginIR::StageLocal,
            activation: DriveActivationIR::StageIds {
                stage_ids: vec!["excite".into()],
            },
            migration: None,
        })
        .collect();
    problem
}

#[test]
fn auto_sampling_uses_maximum_active_sinc_cutoff_with_guard() {
    let mut problem = auto_sampling_problem(&[3.0e9, 5.0e9], Some("excite"));
    let resolution = resolve_auto_sampling_for_stage(&mut problem)
        .expect("automatic sampling should resolve")
        .expect("automatic policy should produce provenance");

    assert_eq!(resolution.maximum_cutoff_hz, 5.0e9);
    assert_eq!(resolution.target_nyquist_hz, 6.5e9);
    assert_eq!(resolution.sampling_frequency_hz, 13.0e9);
    assert!((resolution.sample_period_s - 1.0 / 13.0e9).abs() < 1e-24);
    assert_eq!(resolution.source_drive_ids, ["drive-1", "drive-2"]);
    assert_eq!(resolution.target_stage_id, "excite");
    assert_eq!(resolution.schema_version, "sampling_resolution.v1");

    let sampling = problem.study.sampling();
    assert_eq!(
        sampling
            .table_autosave
            .as_ref()
            .and_then(|table| table.resolved_sample_period_s),
        Some(1.0 / 13.0e9)
    );
    assert!(matches!(
        sampling.outputs.as_slice(),
        [OutputIR::FieldResolvedAuto { every_seconds: field_period, .. }, OutputIR::ScalarResolvedAuto { every_seconds: scalar_period, .. }]
            if *field_period == 1.0 / 13.0e9 && *scalar_period == 1.0 / 13.0e9
    ));
    assert_eq!(
        problem.problem_meta.runtime_metadata["sampling_resolution"],
        serde_json::to_value(&resolution).expect("resolution must serialize")
    );
}

#[test]
fn auto_sampling_accepts_all_time_evolution_drive_for_anonymous_run_stage() {
    let mut problem = auto_sampling_problem(&[3.0e9], Some("run-1"));
    problem.field_drives[0].activation = DriveActivationIR::AllTimeEvolution {};

    let resolution = resolve_auto_sampling_for_stage(&mut problem)
        .expect("all-time-evolution drive must be active for an anonymous Run stage")
        .expect("automatic policy should produce provenance");

    assert_eq!(resolution.maximum_cutoff_hz, 3.0e9);
    assert_eq!(resolution.source_drive_ids, ["drive-1"]);
    assert_eq!(resolution.target_stage_id, "run-1");
}

#[test]
fn auto_sampling_filters_disabled_inactive_and_non_sinc_drives() {
    let mut problem = auto_sampling_problem(&[3.0e9, 5.0e9], Some("excite"));
    problem.field_drives[0].enabled = false;
    problem.field_drives[1].activation = DriveActivationIR::StageIds {
        stage_ids: vec!["other".into()],
    };
    let mut constant = problem.field_drives[0].clone();
    constant.id = "constant".into();
    constant.enabled = true;
    constant.activation = DriveActivationIR::StageIds {
        stage_ids: vec!["excite".into()],
    };
    constant.waveform = TimeDependenceIR::Constant;
    problem.field_drives.push(constant);

    let error = resolve_auto_sampling_for_stage(&mut problem)
        .expect_err("automatic sampling must fail without an applicable active sinc drive");
    assert!(error
        .reasons
        .iter()
        .any(|reason| { reason.contains("active sinc") && reason.contains("excite") }));
}

#[test]
fn auto_sampling_rejects_standalone_time_evolution_without_stage_context() {
    let mut problem = auto_sampling_problem(&[5.0e9], None);
    let error = resolve_auto_sampling_for_stage(&mut problem)
        .expect_err("standalone automatic sampling must fail closed");
    assert!(error.reasons.iter().any(|reason| {
        reason.contains("active_stage_id") && reason.contains("automatic sampling")
    }));
}

#[test]
fn explicit_sampling_does_not_require_a_stage_or_drive() {
    let mut problem = ProblemIR::bootstrap_example();
    let before = problem.clone();
    assert_eq!(resolve_auto_sampling_for_stage(&mut problem).unwrap(), None);
    assert_eq!(problem, before);
}

#[test]
fn fem_top_surface_selector_resolves_bbox_faces() {
    let mesh = MeshIR {
        mesh_name: "box".to_string(),
        nodes: vec![
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
            [1.0, 0.0, 1.0],
            [0.0, 1.0, 1.0],
        ],
        cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3]]),
        element_markers: vec![1],
        facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![[0, 1, 2], [3, 4, 5]]),
        boundary_markers: vec![10, 20],
        periodic_boundary_pairs: Vec::new(),
        periodic_node_pairs: Vec::new(),
        per_domain_quality: std::collections::HashMap::new(),
    };
    let mesh_parts = vec![fullmag_ir::FemMeshPartIR {
        id: "part:film".to_string(),
        label: "film".to_string(),
        role: fullmag_ir::FemMeshPartRole::MagneticObject,
        object_id: Some("film".to_string()),
        geometry_id: Some("film".to_string()),
        material_id: None,
        element_selector: fullmag_ir::FemMeshPartSelector::ElementRange { start: 0, count: 1 },
        boundary_face_selector: fullmag_ir::FemMeshPartSelector::BoundaryFaceRange {
            start: 0,
            count: 2,
        },
        node_selector: fullmag_ir::FemMeshPartSelector::NodeRange { start: 0, count: 6 },
        boundary_face_indices: Vec::new(),
        node_indices: Vec::new(),
        facet_global_ordinals: Vec::new(),
        bounds_min: Some([0.0, 0.0, 0.0]),
        bounds_max: Some([1.0, 1.0, 1.0]),
        parent_id: None,
    }];

    let resolved = resolve_fem_surface_selector(&mesh, &mesh_parts, "film", "top", None)
        .expect("top selector should resolve");

    assert_eq!(resolved.selector, "top");
    assert_eq!(resolved.boundary_face_indices, vec![1]);
    assert_eq!(resolved.facet_global_ordinals, vec![1]);
    assert_eq!(resolved.node_indices, vec![3, 4, 5]);
    assert!((resolved.area - 0.5).abs() < 1e-12);
}

#[test]
fn fem_surface_selector_rejects_unknown_bbox_face() {
    let mesh = MeshIR {
        mesh_name: "box".to_string(),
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
    };

    let error = resolve_fem_surface_selector(&mesh, &[], "film", "named_face", None)
        .expect_err("v1 must reject named faces");

    assert!(error.contains("named_face"));
    assert!(error.contains("top/bottom/left/right/front/back"));
}

#[test]
fn shared_domain_segmentation_remaps_periodic_node_pairs() {
    let mesh = MeshIR {
        mesh_name: "periodic_shared_domain".to_string(),
        nodes: vec![
            [10.0, 0.0, 0.0],
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [10.0, 1.0, 0.0],
            [10.0, 0.0, 1.0],
            [11.0, 1.0, 1.0],
            [0.0, 0.0, 1.0],
        ],
        cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 4, 5, 6], [1, 2, 3, 7]]),
        element_markers: vec![0, 1],
        facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![[1, 2, 3], [0, 4, 5]]),
        boundary_markers: vec![11, 99],
        periodic_boundary_pairs: vec![fullmag_ir::MeshPeriodicBoundaryPairIR {
            pair_id: "x_faces".to_string(),
            source_marker: None,
            destination_marker: None,
            marker_a: 11,
            marker_b: 12,
            translation: Some([1.0, 0.0, 0.0]),
            tolerance: Some(1e-12),
            axis_hint: None,
            orientation: None,
            pairing_policy: None,
        }],
        periodic_node_pairs: vec![fullmag_ir::MeshPeriodicNodePairIR {
            pair_id: "x_faces".to_string(),
            node_a: 1,
            node_b: 2,
        }],
        per_domain_quality: std::collections::HashMap::new(),
    };
    let analysis = crate::mesh::analyze_shared_domain_mesh(
        &mesh,
        &[fullmag_ir::FemDomainRegionMarkerIR {
            geometry_name: "film".to_string(),
            marker: 1,
        }],
    )
    .expect("shared-domain mesh should analyze");

    let (packed, _, _) = crate::mesh::pack_mesh_by_analysis(&mesh, &analysis)
        .expect("periodic pairs should remap during packing");

    assert_eq!(packed.periodic_node_pairs.len(), 1);
    assert_eq!(packed.periodic_node_pairs[0].node_a, 0);
    assert_eq!(packed.periodic_node_pairs[0].node_b, 1);
    packed
        .validate()
        .expect("remapped periodic node pair should satisfy translation residual");
}

#[test]
fn fem_domain_full_sampled_field_copies_by_global_node_indices() {
    let mesh = MeshIR {
        mesh_name: "shared".to_string(),
        nodes: vec![
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [2.0, 0.0, 0.0],
            [3.0, 0.0, 0.0],
            [4.0, 0.0, 0.0],
        ],
        cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3]]),
        element_markers: vec![1],
        facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![[0, 1, 2]]),
        boundary_markers: vec![1],
        periodic_boundary_pairs: Vec::new(),
        periodic_node_pairs: Vec::new(),
        per_domain_quality: std::collections::HashMap::new(),
    };
    let segment = fullmag_ir::FemObjectSegmentIR {
        object_id: "free_geom".to_string(),
        geometry_id: Some("free_geom".to_string()),
        node_start: 0,
        node_count: 2,
        element_start: 0,
        element_count: 1,
        boundary_face_start: 0,
        boundary_face_count: 1,
    };
    let mesh_parts = vec![fullmag_ir::FemMeshPartIR {
        id: "part:free".to_string(),
        label: "free".to_string(),
        role: fullmag_ir::FemMeshPartRole::MagneticObject,
        object_id: Some("free_geom".to_string()),
        geometry_id: Some("free_geom".to_string()),
        material_id: None,
        element_selector: fullmag_ir::FemMeshPartSelector::ElementRange { start: 0, count: 1 },
        boundary_face_selector: fullmag_ir::FemMeshPartSelector::BoundaryFaceRange {
            start: 0,
            count: 1,
        },
        node_selector: fullmag_ir::FemMeshPartSelector::NodeRange { start: 0, count: 2 },
        boundary_face_indices: Vec::new(),
        node_indices: vec![3, 1],
        facet_global_ordinals: Vec::new(),
        bounds_min: None,
        bounds_max: None,
        parent_id: None,
    }];
    let entry = crate::mesh::MagnetPlanningEntry {
        magnet_name: "free".to_string(),
        geometry_name: "free_geom".to_string(),
        object_translation: [0.0, 0.0, 0.0],
        texture_region_center_object: None,
        texture_target_bounds_extent: None,
        initial_magnetization: Some(InitialMagnetizationIR::SampledField {
            values: vec![
                [0.0, 10.0, 100.0],
                [1.0, 11.0, 101.0],
                [2.0, 12.0, 102.0],
                [3.0, 13.0, 103.0],
                [4.0, 14.0, 104.0],
            ],
        }),
    };
    let mut target = vec![[0.0, 0.0, 0.0]; mesh.nodes.len()];

    crate::fem::assign_domain_initial_for_segment(
        &mut target,
        &mesh,
        &mesh_parts,
        &segment,
        &entry,
    )
    .expect("full-domain sampled field should copy by global indices");

    assert_eq!(target[3], [3.0, 13.0, 103.0]);
    assert_eq!(target[1], [1.0, 11.0, 101.0]);
    assert_eq!(target[0], [0.0, 10.0, 100.0]);
    assert_eq!(target[2], [2.0, 12.0, 102.0]);
    assert_eq!(target[4], [0.0, 0.0, 0.0]);
}

#[test]
fn fem_domain_preset_texture_samples_final_mesh_node_order() {
    let mesh = MeshIR {
        mesh_name: "shared".to_string(),
        nodes: vec![
            [0.0, 1.0, 0.0],
            [10.0, 10.0, 0.0],
            [1.0, 0.0, 0.0],
            [20.0, 20.0, 0.0],
        ],
        cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3]]),
        element_markers: vec![1],
        facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![[0, 1, 2]]),
        boundary_markers: vec![1],
        periodic_boundary_pairs: Vec::new(),
        periodic_node_pairs: Vec::new(),
        per_domain_quality: std::collections::HashMap::new(),
    };
    let segment = fullmag_ir::FemObjectSegmentIR {
        object_id: "free_geom".to_string(),
        geometry_id: Some("free_geom".to_string()),
        node_start: 0,
        node_count: 2,
        element_start: 0,
        element_count: 1,
        boundary_face_start: 0,
        boundary_face_count: 1,
    };
    let mesh_parts = vec![fullmag_ir::FemMeshPartIR {
        id: "part:free".to_string(),
        label: "free".to_string(),
        role: fullmag_ir::FemMeshPartRole::MagneticObject,
        object_id: Some("free_geom".to_string()),
        geometry_id: Some("free_geom".to_string()),
        material_id: None,
        element_selector: fullmag_ir::FemMeshPartSelector::ElementRange { start: 0, count: 1 },
        boundary_face_selector: fullmag_ir::FemMeshPartSelector::BoundaryFaceRange {
            start: 0,
            count: 1,
        },
        node_selector: fullmag_ir::FemMeshPartSelector::NodeRange { start: 0, count: 2 },
        boundary_face_indices: Vec::new(),
        node_indices: vec![2, 0],
        facet_global_ordinals: Vec::new(),
        bounds_min: None,
        bounds_max: None,
        parent_id: None,
    }];
    let entry = crate::mesh::MagnetPlanningEntry {
        magnet_name: "free".to_string(),
        geometry_name: "free_geom".to_string(),
        object_translation: [0.0, 0.0, 0.0],
        texture_region_center_object: None,
        texture_target_bounds_extent: None,
        initial_magnetization: Some(InitialMagnetizationIR::PresetTexture {
            preset_kind: "vortex".to_string(),
            preset_version: 1,
            preset_params: std::collections::BTreeMap::from([
                ("circulation".to_string(), serde_json::json!(1)),
                ("core_polarity".to_string(), serde_json::json!(1)),
                ("core_radius".to_string(), serde_json::json!(1e-12)),
            ]),
            mapping: fullmag_ir::TextureMappingIR::default(),
            texture_transform: fullmag_ir::TextureTransform3DIR::default(),
        }),
    };
    let mut target = vec![[0.0, 0.0, 0.0]; mesh.nodes.len()];

    crate::fem::assign_domain_initial_for_segment(
        &mut target,
        &mesh,
        &mesh_parts,
        &segment,
        &entry,
    )
    .expect("preset texture should sample final mesh nodes");

    assert!(target[2][0].abs() <= 1e-12);
    assert!((target[2][1] - 1.0).abs() <= 1e-12);
    assert!((target[0][0] + 1.0).abs() <= 1e-12);
    assert!(target[0][1].abs() <= 1e-12);
    assert!(
        target[1].iter().map(|v| v * v).sum::<f64>() > 0.99,
        "element-neighbor node 1 must receive an initial texture value"
    );
    assert!(
        target[3].iter().map(|v| v * v).sum::<f64>() > 0.99,
        "element-neighbor node 3 must receive an initial texture value"
    );
}

#[test]
fn mesh_parts_from_shared_domain_produces_air_and_magnetic() {
    let mesh = MeshIR {
        mesh_name: "shared".to_string(),
        nodes: vec![
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
            [2.0, 0.0, 0.0],
            [2.0, 1.0, 0.0],
            [2.0, 0.0, 1.0],
            [3.0, 0.0, 0.0],
        ],
        cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3], [4, 5, 6, 7]]),
        element_markers: vec![1, 0],
        facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![[0, 1, 2], [4, 5, 6]]),
        boundary_markers: vec![1, 99],
        periodic_boundary_pairs: Vec::new(),
        periodic_node_pairs: Vec::new(),
        per_domain_quality: std::collections::HashMap::new(),
    };
    let object_segments = vec![
        fullmag_ir::FemObjectSegmentIR {
            object_id: "flower".to_string(),
            geometry_id: Some("flower_geom".to_string()),
            node_start: 0,
            node_count: 4,
            element_start: 0,
            element_count: 1,
            boundary_face_start: 0,
            boundary_face_count: 1,
        },
        fullmag_ir::FemObjectSegmentIR {
            object_id: crate::mesh::AIR_OBJECT_SEGMENT_ID.to_string(),
            geometry_id: None,
            node_start: 4,
            node_count: 4,
            element_start: 1,
            element_count: 1,
            boundary_face_start: 1,
            boundary_face_count: 1,
        },
    ];

    let parts = crate::mesh::build_mesh_parts_from_segments(
        &mesh,
        &object_segments,
        fullmag_ir::FemDomainMeshModeIR::SharedDomainMeshWithAir,
    );

    assert_eq!(parts.len(), 2);
    assert_eq!(parts[0].role, fullmag_ir::FemMeshPartRole::MagneticObject);
    assert_eq!(parts[0].object_id.as_deref(), Some("flower"));
    assert_eq!(parts[1].role, fullmag_ir::FemMeshPartRole::Air);
    assert_eq!(parts[1].object_id, None);
}

#[test]
fn mesh_part_node_indices_cover_air_elements_with_shared_interface_nodes() {
    let mesh = MeshIR {
        mesh_name: "shared_air_interface".to_string(),
        nodes: vec![
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
            [0.0, 0.0, -1.0],
        ],
        cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3], [0, 2, 1, 4]]),
        element_markers: vec![1, 0],
        facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![[0, 1, 3], [0, 1, 4]]),
        boundary_markers: vec![10, 99],
        periodic_boundary_pairs: Vec::new(),
        periodic_node_pairs: Vec::new(),
        per_domain_quality: std::collections::HashMap::new(),
    };
    let object_segments = vec![
        fullmag_ir::FemObjectSegmentIR {
            object_id: "flower".to_string(),
            geometry_id: Some("flower_geom".to_string()),
            node_start: 0,
            node_count: 4,
            element_start: 0,
            element_count: 1,
            boundary_face_start: 0,
            boundary_face_count: 1,
        },
        fullmag_ir::FemObjectSegmentIR {
            object_id: crate::mesh::AIR_OBJECT_SEGMENT_ID.to_string(),
            geometry_id: None,
            node_start: 4,
            node_count: 1,
            element_start: 1,
            element_count: 1,
            boundary_face_start: 1,
            boundary_face_count: 1,
        },
    ];

    let parts = crate::mesh::build_mesh_parts_from_segments(
        &mesh,
        &object_segments,
        fullmag_ir::FemDomainMeshModeIR::SharedDomainMeshWithAir,
    );

    let air_part = parts
        .iter()
        .find(|part| part.role == fullmag_ir::FemMeshPartRole::Air)
        .expect("airbox part should exist");
    assert_eq!(air_part.node_indices, vec![0, 1, 2, 4]);
    assert_eq!(air_part.bounds_min, Some([0.0, 0.0, -1.0]));
    assert_eq!(air_part.bounds_max, Some([1.0, 1.0, 0.0]));
}

#[test]
fn mesh_parts_from_merged_magnetic_has_no_air() {
    let mesh = MeshIR {
        mesh_name: "merged".to_string(),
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
    };
    let object_segments = vec![fullmag_ir::FemObjectSegmentIR {
        object_id: "flower".to_string(),
        geometry_id: Some("flower_geom".to_string()),
        node_start: 0,
        node_count: 4,
        element_start: 0,
        element_count: 1,
        boundary_face_start: 0,
        boundary_face_count: 1,
    }];

    let parts = crate::mesh::build_mesh_parts_from_segments(
        &mesh,
        &object_segments,
        fullmag_ir::FemDomainMeshModeIR::MergedMagneticMesh,
    );

    assert_eq!(parts.len(), 1);
    assert_eq!(parts[0].role, fullmag_ir::FemMeshPartRole::MagneticObject);
    assert!(parts
        .iter()
        .all(|part| part.role != fullmag_ir::FemMeshPartRole::Air));
}

#[test]
fn mesh_parts_bounds_are_correct() {
    let mesh = MeshIR {
        mesh_name: "bounds".to_string(),
        nodes: vec![
            [-1.0, 2.0, 3.0],
            [4.0, -5.0, 6.0],
            [0.5, 1.5, -2.5],
            [9.0, 9.0, 9.0],
        ],
        cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3]]),
        element_markers: vec![1],
        facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![[0, 1, 2]]),
        boundary_markers: vec![1],
        periodic_boundary_pairs: Vec::new(),
        periodic_node_pairs: Vec::new(),
        per_domain_quality: std::collections::HashMap::new(),
    };
    let object_segments = vec![fullmag_ir::FemObjectSegmentIR {
        object_id: "sample".to_string(),
        geometry_id: Some("sample_geom".to_string()),
        node_start: 0,
        node_count: 3,
        element_start: 0,
        element_count: 1,
        boundary_face_start: 0,
        boundary_face_count: 1,
    }];

    let parts = crate::mesh::build_mesh_parts_from_segments(
        &mesh,
        &object_segments,
        fullmag_ir::FemDomainMeshModeIR::MergedMagneticMesh,
    );

    assert_eq!(parts[0].bounds_min, Some([-1.0, -5.0, -2.5]));
    assert_eq!(parts[0].bounds_max, Some([4.0, 2.0, 6.0]));
}

#[test]
fn analyze_detects_interface_between_touching_markers() {
    let mesh = MeshIR {
        mesh_name: "touching".to_string(),
        nodes: vec![
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
            [0.0, 0.0, -1.0],
        ],
        cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3], [0, 2, 1, 4]]),
        element_markers: vec![1, 2],
        facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![[0, 1, 3], [0, 1, 4]]),
        boundary_markers: vec![10, 20],
        periodic_boundary_pairs: Vec::new(),
        periodic_node_pairs: Vec::new(),
        per_domain_quality: std::collections::HashMap::new(),
    };
    let analysis = crate::mesh::analyze_shared_domain_mesh(
        &mesh,
        &[
            fullmag_ir::FemDomainRegionMarkerIR {
                geometry_name: "left".to_string(),
                marker: 1,
            },
            fullmag_ir::FemDomainRegionMarkerIR {
                geometry_name: "right".to_string(),
                marker: 2,
            },
        ],
    )
    .expect("analysis should succeed for touching markers");

    assert_eq!(
        analysis.ordered_regions,
        vec![
            crate::mesh::SharedDomainRegionEntry {
                object_id: "left".to_string(),
                geometry_id: "left".to_string(),
                marker: 1,
            },
            crate::mesh::SharedDomainRegionEntry {
                object_id: "right".to_string(),
                geometry_id: "right".to_string(),
                marker: 2,
            },
        ]
    );
    assert_eq!(analysis.shared_interface_nodes.len(), 3);
    assert!(analysis
        .shared_interface_nodes
        .iter()
        .all(|(_node, owners)| owners == &vec![1, 2]));
}

#[test]
fn reorder_shared_domain_mesh_materializes_interface_and_outer_boundary_parts() {
    let mut mesh = MeshIR {
        mesh_name: "shared_with_air".to_string(),
        nodes: vec![
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
            [0.0, 0.0, -1.0],
        ],
        cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3], [0, 2, 1, 4]]),
        element_markers: vec![1, 0],
        facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![
            [0, 1, 3],
            [0, 2, 3],
            [1, 2, 3],
            [0, 1, 4],
            [0, 2, 4],
            [1, 2, 4],
            [0, 1, 2],
        ]),
        boundary_markers: vec![10, 10, 10, 99, 99, 99, 77],
        periodic_boundary_pairs: Vec::new(),
        periodic_node_pairs: Vec::new(),
        per_domain_quality: std::collections::HashMap::new(),
    };
    mesh.facets.roles[6] = fullmag_ir::FemFacetRoleIR::MaterialInterface;

    let (_reordered, _segments, parts) = crate::mesh::reorder_shared_domain_mesh(
        &mesh,
        &[fullmag_ir::FemDomainRegionMarkerIR {
            geometry_name: "flower".to_string(),
            marker: 1,
        }],
        true,
    )
    .expect("shared-domain reorder should succeed");

    let interface_part = parts
        .iter()
        .find(|part| part.role == fullmag_ir::FemMeshPartRole::Interface)
        .expect("expected a materialized interface part");
    assert_eq!(interface_part.label, "Air ↔ flower");
    assert_eq!(interface_part.object_id.as_deref(), Some("flower"));
    assert_eq!(interface_part.geometry_id.as_deref(), Some("flower"));
    assert_eq!(interface_part.parent_id.as_deref(), Some("part:flower"));
    assert!(!interface_part.node_indices.is_empty());
    assert_eq!(interface_part.facet_global_ordinals.len(), 1);
    assert!(interface_part.bounds_min.is_some());

    let boundary_part = parts
        .iter()
        .find(|part| part.role == fullmag_ir::FemMeshPartRole::OuterBoundary)
        .expect("expected a materialized outer-boundary part");
    assert_eq!(boundary_part.parent_id.as_deref(), Some("part:__air__"));
    assert_eq!(boundary_part.boundary_face_indices.len(), 3);
    assert!(!boundary_part.node_indices.is_empty());
    assert!(boundary_part.bounds_max.is_some());
}

#[test]
fn analyze_classifies_air_nodes() {
    let mesh = MeshIR {
        mesh_name: "air".to_string(),
        nodes: vec![
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
            [3.0, 0.0, 0.0],
            [4.0, 0.0, 0.0],
            [3.0, 1.0, 0.0],
            [3.0, 0.0, 1.0],
        ],
        cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3], [4, 5, 6, 7]]),
        element_markers: vec![1, 0],
        facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![[0, 1, 2], [4, 5, 6]]),
        boundary_markers: vec![10, 99],
        periodic_boundary_pairs: Vec::new(),
        periodic_node_pairs: Vec::new(),
        per_domain_quality: std::collections::HashMap::new(),
    };
    let analysis = crate::mesh::analyze_shared_domain_mesh(
        &mesh,
        &[fullmag_ir::FemDomainRegionMarkerIR {
            geometry_name: "flower".to_string(),
            marker: 1,
        }],
    )
    .expect("analysis should succeed");

    assert_eq!(&analysis.node_owner[..4], &[1, 1, 1, 1]);
    assert_eq!(&analysis.node_owner[4..], &[0, 0, 0, 0]);
}

#[test]
fn pack_mixed_topology_keeps_each_type_connectivity_role_and_marker_together() {
    let mesh = MeshIR {
        mesh_name: "mixed_pack".to_string(),
        nodes: vec![
            [3.0, 0.0, 0.0],
            [4.0, 0.0, 0.0],
            [3.0, 1.0, 0.0],
            [3.0, 0.0, 1.0],
            [4.0, 0.0, 1.0],
            [3.0, 1.0, 1.0],
            [6.0, 0.0, 0.0],
            [7.0, 0.0, 0.0],
            [7.0, 1.0, 0.0],
            [6.0, 1.0, 0.0],
            [6.5, 0.5, 1.0],
            [9.0, 0.0, 0.0],
            [10.0, 0.0, 0.0],
            [9.0, 1.0, 0.0],
            [9.0, 0.0, 1.0],
        ],
        cells: fullmag_ir::FemConnectivityIR {
            types: vec![
                fullmag_ir::FemCellTypeIR::Prism6,
                fullmag_ir::FemCellTypeIR::Pyramid5,
                fullmag_ir::FemCellTypeIR::Tet4,
            ],
            offsets: vec![0, 6, 11, 15],
            nodes: vec![0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14],
            global_ordinals: vec![91, 12, 44],
            mesh_parts: vec![
                fullmag_ir::FemCellMeshPartIR::Magnetic,
                fullmag_ir::FemCellMeshPartIR::TransitionAir,
                fullmag_ir::FemCellMeshPartIR::FarAir,
            ],
        },
        element_markers: vec![2, 1, 0],
        facets: fullmag_ir::FemFacetConnectivityIR {
            types: vec![
                fullmag_ir::FemFacetTypeIR::Quad4,
                fullmag_ir::FemFacetTypeIR::Quad4,
                fullmag_ir::FemFacetTypeIR::Tri3,
            ],
            roles: vec![
                fullmag_ir::FemFacetRoleIR::Exterior,
                fullmag_ir::FemFacetRoleIR::MaterialInterface,
                fullmag_ir::FemFacetRoleIR::Exterior,
            ],
            offsets: vec![0, 4, 8, 11],
            nodes: vec![0, 1, 4, 3, 6, 9, 8, 7, 11, 13, 12],
            global_ordinals: vec![90, 11, 45],
        },
        boundary_markers: vec![20, 10, 99],
        periodic_boundary_pairs: Vec::new(),
        periodic_node_pairs: Vec::new(),
        per_domain_quality: std::collections::HashMap::new(),
    };
    let analysis = crate::mesh::analyze_shared_domain_mesh(
        &mesh,
        &[
            fullmag_ir::FemDomainRegionMarkerIR {
                geometry_name: "pyramid".to_string(),
                marker: 1,
            },
            fullmag_ir::FemDomainRegionMarkerIR {
                geometry_name: "prism".to_string(),
                marker: 2,
            },
        ],
    )
    .expect("mixed analysis should succeed");

    let (packed, segments, _) =
        crate::mesh::pack_mesh_by_analysis(&mesh, &analysis).expect("mixed packing should succeed");

    assert_eq!(
        packed.cells.types,
        vec![
            fullmag_ir::FemCellTypeIR::Pyramid5,
            fullmag_ir::FemCellTypeIR::Prism6,
            fullmag_ir::FemCellTypeIR::Tet4,
        ]
    );
    assert_eq!(packed.element_markers, vec![1, 2, 0]);
    assert_eq!(packed.cells.global_ordinals, vec![12, 91, 44]);
    assert_eq!(
        packed.cells.mesh_parts,
        vec![
            fullmag_ir::FemCellMeshPartIR::TransitionAir,
            fullmag_ir::FemCellMeshPartIR::Magnetic,
            fullmag_ir::FemCellMeshPartIR::FarAir,
        ]
    );
    assert_eq!(packed.cells.offsets, vec![0, 5, 11, 15]);
    assert_eq!(
        packed.facets.types,
        vec![
            fullmag_ir::FemFacetTypeIR::Quad4,
            fullmag_ir::FemFacetTypeIR::Quad4,
            fullmag_ir::FemFacetTypeIR::Tri3,
        ]
    );
    assert_eq!(
        packed.facets.roles,
        vec![
            fullmag_ir::FemFacetRoleIR::MaterialInterface,
            fullmag_ir::FemFacetRoleIR::Exterior,
            fullmag_ir::FemFacetRoleIR::Exterior,
        ]
    );
    assert_eq!(packed.boundary_markers, vec![10, 20, 99]);
    assert_eq!(packed.facets.global_ordinals, vec![11, 90, 45]);
    assert_eq!(segments[0].element_start, 0);
    assert_eq!(segments[1].element_start, 1);
}

fn adjacent_hex_interface_mesh(right_marker: u32) -> MeshIR {
    MeshIR {
        mesh_name: format!("hex_interface_{right_marker}"),
        nodes: vec![
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [1.0, 1.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
            [1.0, 0.0, 1.0],
            [1.0, 1.0, 1.0],
            [0.0, 1.0, 1.0],
            [2.0, 0.0, 0.0],
            [2.0, 1.0, 0.0],
            [2.0, 0.0, 1.0],
            [2.0, 1.0, 1.0],
        ],
        cells: fullmag_ir::FemConnectivityIR {
            types: vec![
                fullmag_ir::FemCellTypeIR::Hex8,
                fullmag_ir::FemCellTypeIR::Hex8,
            ],
            offsets: vec![0, 8, 16],
            nodes: vec![0, 1, 2, 3, 4, 5, 6, 7, 1, 8, 9, 2, 5, 10, 11, 6],
            global_ordinals: vec![501, 902],
            mesh_parts: Vec::new(),
        },
        element_markers: vec![1, right_marker],
        facets: fullmag_ir::FemFacetConnectivityIR {
            types: vec![fullmag_ir::FemFacetTypeIR::Quad4],
            roles: vec![fullmag_ir::FemFacetRoleIR::MaterialInterface],
            offsets: vec![0, 4],
            nodes: vec![1, 2, 6, 5],
            global_ordinals: vec![700],
        },
        boundary_markers: vec![27],
        periodic_boundary_pairs: Vec::new(),
        periodic_node_pairs: Vec::new(),
        per_domain_quality: std::collections::HashMap::new(),
    }
}

#[test]
fn packing_preserves_magnetic_magnetic_quad_interface_once() {
    let mesh = adjacent_hex_interface_mesh(2);
    let analysis = crate::mesh::analyze_shared_domain_mesh(
        &mesh,
        &[
            fullmag_ir::FemDomainRegionMarkerIR {
                geometry_name: "left".into(),
                marker: 1,
            },
            fullmag_ir::FemDomainRegionMarkerIR {
                geometry_name: "right".into(),
                marker: 2,
            },
        ],
    )
    .unwrap();
    let (packed, _, parts) = crate::mesh::pack_mesh_by_analysis(&mesh, &analysis).unwrap();
    assert_eq!(packed.facets.types, vec![fullmag_ir::FemFacetTypeIR::Quad4]);
    assert_eq!(
        packed.facets.roles,
        vec![fullmag_ir::FemFacetRoleIR::MaterialInterface]
    );
    assert_eq!(packed.facets.global_ordinals, vec![700]);
    let interface = parts
        .iter()
        .find(|part| part.role == fullmag_ir::FemMeshPartRole::Interface)
        .unwrap();
    assert_eq!(interface.boundary_face_indices, vec![0]);
}

#[test]
fn packing_preserves_air_magnetic_quad_interface_once() {
    let mesh = adjacent_hex_interface_mesh(0);
    let analysis = crate::mesh::analyze_shared_domain_mesh(
        &mesh,
        &[fullmag_ir::FemDomainRegionMarkerIR {
            geometry_name: "film".into(),
            marker: 1,
        }],
    )
    .unwrap();
    let (packed, _, parts) = crate::mesh::pack_mesh_by_analysis(&mesh, &analysis).unwrap();
    assert_eq!(packed.facets.types, vec![fullmag_ir::FemFacetTypeIR::Quad4]);
    assert_eq!(packed.facets.global_ordinals, vec![700]);
    let interface = parts
        .iter()
        .find(|part| part.role == fullmag_ir::FemMeshPartRole::Interface)
        .unwrap();
    assert_eq!(interface.boundary_face_indices, vec![0]);
    assert_eq!(interface.object_id.as_deref(), Some("film"));
}

#[test]
fn mixed_mesh_part_slice_retains_global_ordinals_and_variable_arity() {
    let mesh = MeshIR {
        mesh_name: "mixed_slice".to_string(),
        nodes: vec![[0.0, 0.0, 0.0]; 15],
        cells: fullmag_ir::FemConnectivityIR {
            types: vec![
                fullmag_ir::FemCellTypeIR::Prism6,
                fullmag_ir::FemCellTypeIR::Tet4,
                fullmag_ir::FemCellTypeIR::Pyramid5,
            ],
            offsets: vec![0, 6, 10, 15],
            nodes: (0..15).collect(),
            global_ordinals: vec![80, 12, 44],
            mesh_parts: vec![fullmag_ir::FemCellMeshPartIR::TransitionAir],
        },
        element_markers: vec![1, 0, 0],
        facets: fullmag_ir::FemFacetConnectivityIR::empty(),
        boundary_markers: Vec::new(),
        periodic_boundary_pairs: Vec::new(),
        periodic_node_pairs: Vec::new(),
        per_domain_quality: std::collections::HashMap::new(),
    };
    let segment = fullmag_ir::FemObjectSegmentIR {
        object_id: "__air__".to_string(),
        geometry_id: None,
        node_start: 6,
        node_count: 9,
        element_start: 1,
        element_count: 2,
        boundary_face_start: 0,
        boundary_face_count: 0,
    };
    let parts = crate::mesh::build_mesh_parts_from_segments(
        &mesh,
        std::slice::from_ref(&segment),
        fullmag_ir::FemDomainMeshModeIR::SharedDomainMeshWithAir,
    );
    let part = &parts[0];
    let fullmag_ir::FemMeshPartSelector::ElementRange { start, count } = part.element_selector
    else {
        panic!("mesh part should retain an element range")
    };
    let sliced = mesh
        .cells
        .iter()
        .skip(start as usize)
        .take(count as usize)
        .collect::<Vec<_>>();
    assert_eq!(
        sliced
            .iter()
            .map(|cell| cell.global_ordinal)
            .collect::<Vec<_>>(),
        vec![12, 44]
    );
    assert_eq!(
        sliced.iter().map(|cell| cell.cell_type).collect::<Vec<_>>(),
        vec![
            fullmag_ir::FemCellTypeIR::Tet4,
            fullmag_ir::FemCellTypeIR::Pyramid5,
        ]
    );
    assert_eq!(sliced[0].nodes, &[6, 7, 8, 9]);
    assert_eq!(sliced[1].nodes, &[10, 11, 12, 13, 14]);
    assert!(part.node_indices.is_empty());
    assert_eq!(
        part.node_selector,
        fullmag_ir::FemMeshPartSelector::NodeRange { start: 6, count: 9 }
    );
}

#[test]
fn merge_mixed_meshes_preserves_input_order_and_typed_offsets() {
    let prism = MeshIR {
        mesh_name: "prism".to_string(),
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
            global_ordinals: vec![40],
            mesh_parts: vec![fullmag_ir::FemCellMeshPartIR::Magnetic],
        },
        element_markers: vec![1],
        facets: fullmag_ir::FemFacetConnectivityIR {
            types: vec![fullmag_ir::FemFacetTypeIR::Quad4],
            roles: vec![fullmag_ir::FemFacetRoleIR::Exterior],
            offsets: vec![0, 4],
            nodes: vec![0, 1, 4, 3],
            global_ordinals: vec![70],
        },
        boundary_markers: vec![3],
        periodic_boundary_pairs: Vec::new(),
        periodic_node_pairs: Vec::new(),
        per_domain_quality: std::collections::HashMap::new(),
    };
    let pyramid = MeshIR {
        mesh_name: "pyramid".to_string(),
        nodes: vec![
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [1.0, 1.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.5, 0.5, 1.0],
        ],
        cells: fullmag_ir::FemConnectivityIR {
            types: vec![fullmag_ir::FemCellTypeIR::Pyramid5],
            offsets: vec![0, 5],
            nodes: vec![0, 1, 2, 3, 4],
            global_ordinals: vec![40],
            mesh_parts: vec![fullmag_ir::FemCellMeshPartIR::TransitionAir],
        },
        element_markers: vec![1],
        facets: fullmag_ir::FemFacetConnectivityIR {
            types: vec![fullmag_ir::FemFacetTypeIR::Tri3],
            roles: vec![fullmag_ir::FemFacetRoleIR::MaterialInterface],
            offsets: vec![0, 3],
            nodes: vec![0, 1, 4],
            global_ordinals: vec![70],
        },
        boundary_markers: vec![4],
        periodic_boundary_pairs: Vec::new(),
        periodic_node_pairs: Vec::new(),
        per_domain_quality: std::collections::HashMap::new(),
    };

    let (merged, segments) = crate::mesh::merge_fem_meshes(&[
        ("left".to_string(), prism),
        ("right".to_string(), pyramid),
    ])
    .expect("mixed merge should succeed");

    assert_eq!(
        merged.cells.types,
        vec![
            fullmag_ir::FemCellTypeIR::Prism6,
            fullmag_ir::FemCellTypeIR::Pyramid5,
        ]
    );
    assert_eq!(merged.cells.offsets, vec![0, 6, 11]);
    assert_eq!(merged.cells.global_ordinals, vec![0, 1]);
    assert_eq!(
        merged.cells.mesh_parts,
        vec![
            fullmag_ir::FemCellMeshPartIR::Magnetic,
            fullmag_ir::FemCellMeshPartIR::TransitionAir,
        ]
    );
    assert_eq!(merged.cells.item_nodes(0), Some(&[0, 1, 2, 3, 4, 5][..]));
    assert_eq!(merged.cells.item_nodes(1), Some(&[6, 7, 8, 9, 10][..]));
    assert_eq!(
        merged.facets.types,
        vec![
            fullmag_ir::FemFacetTypeIR::Quad4,
            fullmag_ir::FemFacetTypeIR::Tri3,
        ]
    );
    assert_eq!(
        merged.facets.roles,
        vec![
            fullmag_ir::FemFacetRoleIR::Exterior,
            fullmag_ir::FemFacetRoleIR::MaterialInterface,
        ]
    );
    assert_eq!(merged.boundary_markers, vec![3, 4]);
    assert_eq!(merged.facets.global_ordinals, vec![0, 1]);
    assert_eq!(segments[0].element_start, 0);
    assert_eq!(segments[1].element_start, 1);
    assert_eq!(segments[1].node_start, 6);
}

#[test]
fn validate_rejects_shared_nodes_for_now() {
    let mesh = MeshIR {
        mesh_name: "touching".to_string(),
        nodes: vec![
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
            [0.0, 0.0, -1.0],
        ],
        cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3], [0, 2, 1, 4]]),
        element_markers: vec![1, 2],
        facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![[0, 1, 3], [0, 1, 4]]),
        boundary_markers: vec![10, 20],
        periodic_boundary_pairs: Vec::new(),
        periodic_node_pairs: Vec::new(),
        per_domain_quality: std::collections::HashMap::new(),
    };
    let analysis = crate::mesh::analyze_shared_domain_mesh(
        &mesh,
        &[
            fullmag_ir::FemDomainRegionMarkerIR {
                geometry_name: "left".to_string(),
                marker: 1,
            },
            fullmag_ir::FemDomainRegionMarkerIR {
                geometry_name: "right".to_string(),
                marker: 2,
            },
        ],
    )
    .expect("analysis should succeed");

    let error = crate::mesh::validate_packing_constraints(&analysis, &mesh.mesh_name, false)
        .expect_err("shared nodes should still be rejected");
    assert!(error.contains("disjoint node ownership"));
}

#[test]
fn validate_accepts_shared_nodes_when_solver_supports_conformal() {
    let mesh = MeshIR {
        mesh_name: "touching".to_string(),
        nodes: vec![
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
            [0.0, 0.0, -1.0],
        ],
        cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3], [0, 2, 1, 4]]),
        element_markers: vec![1, 2],
        facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![[0, 1, 3], [0, 1, 4]]),
        boundary_markers: vec![10, 20],
        periodic_boundary_pairs: Vec::new(),
        periodic_node_pairs: Vec::new(),
        per_domain_quality: std::collections::HashMap::new(),
    };
    let analysis = crate::mesh::analyze_shared_domain_mesh(
        &mesh,
        &[
            fullmag_ir::FemDomainRegionMarkerIR {
                geometry_name: "left".to_string(),
                marker: 1,
            },
            fullmag_ir::FemDomainRegionMarkerIR {
                geometry_name: "right".to_string(),
                marker: 2,
            },
        ],
    )
    .expect("analysis should succeed");

    crate::mesh::validate_packing_constraints(&analysis, &mesh.mesh_name, true)
        .expect("conformal-native path should accept shared interface nodes");
}

#[test]
fn pack_duplicates_shared_interface_nodes_per_region() {
    let mut mesh = MeshIR {
        mesh_name: "touching".to_string(),
        nodes: vec![
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
            [0.0, 0.0, -1.0],
        ],
        cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3], [0, 2, 1, 4]]),
        element_markers: vec![1, 2],
        facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![
            [0, 1, 3],
            [0, 1, 4],
            [0, 1, 2],
        ]),
        boundary_markers: vec![10, 20, 30],
        periodic_boundary_pairs: Vec::new(),
        periodic_node_pairs: Vec::new(),
        per_domain_quality: std::collections::HashMap::new(),
    };
    mesh.facets.roles[2] = fullmag_ir::FemFacetRoleIR::MaterialInterface;
    let region_markers = vec![
        fullmag_ir::FemDomainRegionMarkerIR {
            geometry_name: "left".to_string(),
            marker: 1,
        },
        fullmag_ir::FemDomainRegionMarkerIR {
            geometry_name: "right".to_string(),
            marker: 2,
        },
    ];
    let analysis = crate::mesh::analyze_shared_domain_mesh(&mesh, &region_markers)
        .expect("analysis should succeed");

    let (packed, segments, mesh_parts) = crate::mesh::pack_mesh_by_analysis(&mesh, &analysis)
        .expect("packing should duplicate shared interface nodes");

    assert_eq!(packed.nodes.len(), 8);
    assert_eq!(
        packed.require_tet4_elements().unwrap(),
        vec![[0, 1, 2, 3], [4, 6, 5, 7]]
    );
    assert_eq!(segments.len(), 2);
    assert_eq!(segments[0].object_id, "left");
    assert_eq!(segments[0].node_count, 4);
    assert_eq!(segments[1].object_id, "right");
    assert_eq!(segments[1].node_count, 4);
    assert_eq!(packed.nodes[0], packed.nodes[4]);
    assert_eq!(packed.nodes[1], packed.nodes[5]);
    assert_eq!(packed.nodes[2], packed.nodes[6]);
    assert!(mesh_parts
        .iter()
        .any(|part| part.role == fullmag_ir::FemMeshPartRole::Interface));
}

#[test]
fn pack_preserves_shared_interface_nodes_within_one_object() {
    let mut mesh = MeshIR {
        mesh_name: "object_with_region".to_string(),
        nodes: vec![
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
            [0.0, 0.0, -1.0],
        ],
        cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3], [0, 2, 1, 4]]),
        element_markers: vec![1, 2],
        facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![[0, 1, 2]]),
        boundary_markers: vec![10],
        periodic_boundary_pairs: Vec::new(),
        periodic_node_pairs: Vec::new(),
        per_domain_quality: std::collections::HashMap::new(),
    };
    mesh.facets.roles[0] = fullmag_ir::FemFacetRoleIR::MaterialInterface;
    let analysis = crate::mesh::SharedDomainAnalysis {
        node_owner: vec![1, 1, 1, 1, 2],
        face_owner: [([0, 1, 2].to_vec(), 1)].into_iter().collect(),
        ordered_regions: vec![
            crate::mesh::SharedDomainRegionEntry {
                object_id: "body".to_string(),
                geometry_id: "body_geom".to_string(),
                marker: 1,
            },
            crate::mesh::SharedDomainRegionEntry {
                object_id: "body".to_string(),
                geometry_id: "body:refinement".to_string(),
                marker: 2,
            },
        ],
        shared_interface_nodes: vec![(0, vec![1, 2]), (1, vec![1, 2]), (2, vec![1, 2])],
        interface_faces: vec![crate::mesh::SharedInterfaceFace {
            facet_global_ordinal: 0,
            facet_type: fullmag_ir::FemFacetTypeIR::Tri3,
            markers: vec![1, 2],
        }],
    };

    let (packed, segments, mesh_parts) = crate::mesh::pack_mesh_by_analysis(&mesh, &analysis)
        .expect("packing should preserve one H1 field within an object");

    assert_eq!(packed.nodes.len(), 5);
    assert_eq!(
        packed.require_tet4_elements().unwrap(),
        vec![[0, 1, 2, 3], [0, 2, 1, 4]]
    );
    assert_eq!(segments.len(), 2);
    assert_eq!(segments[0].object_id, "body");
    assert_eq!(segments[1].object_id, "body");
    let region_part = mesh_parts
        .iter()
        .find(|part| part.geometry_id.as_deref() == Some("body:refinement"))
        .expect("region mesh part should exist");
    assert_eq!(region_part.node_indices, vec![0, 1, 2, 4]);
    let interface_part = mesh_parts
        .iter()
        .find(|part| part.id == "part:interface:1:2")
        .expect("same-object interface mesh part should exist");
    assert_eq!(interface_part.object_id.as_deref(), Some("body"));
    assert_eq!(interface_part.parent_id.as_deref(), Some("part:body"));

    let entry = crate::mesh::MagnetPlanningEntry {
        magnet_name: "body".to_string(),
        geometry_name: "body_geom".to_string(),
        object_translation: [0.0, 0.0, 0.0],
        texture_region_center_object: None,
        texture_target_bounds_extent: None,
        initial_magnetization: Some(InitialMagnetizationIR::RandomSeeded { seed: 17 }),
    };
    let expected = crate::mesh::initial_vectors_for_magnet(
        "body",
        &packed.mesh_name,
        entry.initial_magnetization.as_ref(),
        packed.nodes.len(),
        Some(&packed.nodes),
        Some(&packed.nodes),
        None,
        None,
    )
    .expect("whole-object initial texture should sample");
    let mut actual = vec![[0.0, 0.0, 0.0]; packed.nodes.len()];
    crate::fem::assign_domain_initial_for_segments(
        &mut actual,
        &packed,
        &mesh_parts,
        &segments.iter().collect::<Vec<_>>(),
        &entry,
    )
    .expect("segmented object initial texture should sample once");
    assert_eq!(actual, expected);

    let textured_entry = crate::mesh::MagnetPlanningEntry {
        magnet_name: "body".to_string(),
        geometry_name: "body_geom".to_string(),
        object_translation: [0.0, 0.0, 0.0],
        texture_region_center_object: None,
        texture_target_bounds_extent: None,
        initial_magnetization: Some(InitialMagnetizationIR::PresetTexture {
            preset_version: 1,
            preset_kind: "neel_skyrmion".to_string(),
            preset_params: std::collections::BTreeMap::from([
                ("core_polarity".to_string(), serde_json::json!(1)),
                ("chirality".to_string(), serde_json::json!(1)),
                ("plane".to_string(), serde_json::json!("xy")),
                ("radius".to_string(), serde_json::json!(0.75)),
                ("wall_width".to_string(), serde_json::json!(0.2)),
            ]),
            mapping: fullmag_ir::TextureMappingIR::default(),
            texture_transform: fullmag_ir::TextureTransform3DIR::default(),
        }),
    };
    let expected_texture = crate::mesh::initial_vectors_for_magnet(
        "body",
        &packed.mesh_name,
        textured_entry.initial_magnetization.as_ref(),
        packed.nodes.len(),
        Some(&packed.nodes),
        Some(&packed.nodes),
        None,
        None,
    )
    .expect("whole-object preset texture should sample");
    let mut actual_texture = vec![[0.0, 0.0, 0.0]; packed.nodes.len()];
    crate::fem::assign_domain_initial_for_segments(
        &mut actual_texture,
        &packed,
        &mesh_parts,
        &segments.iter().collect::<Vec<_>>(),
        &textured_entry,
    )
    .expect("segmented object preset texture should sample once");
    assert_eq!(actual_texture, expected_texture);
}

#[test]
fn pack_merges_coincident_interface_nodes_within_one_object() {
    let mesh = MeshIR {
        mesh_name: "object_region_with_duplicated_interface_nodes".to_string(),
        nodes: vec![
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, -1.0],
        ],
        cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3], [4, 6, 5, 7]]),
        element_markers: vec![1, 2],
        facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(Vec::new()),
        boundary_markers: Vec::new(),
        periodic_boundary_pairs: Vec::new(),
        periodic_node_pairs: Vec::new(),
        per_domain_quality: std::collections::HashMap::new(),
    };
    let analysis = crate::mesh::SharedDomainAnalysis {
        node_owner: vec![1, 1, 1, 1, 2, 2, 2, 2],
        face_owner: std::collections::BTreeMap::new(),
        ordered_regions: vec![
            crate::mesh::SharedDomainRegionEntry {
                object_id: "body".to_string(),
                geometry_id: "body_geom".to_string(),
                marker: 1,
            },
            crate::mesh::SharedDomainRegionEntry {
                object_id: "body".to_string(),
                geometry_id: "body:refinement".to_string(),
                marker: 2,
            },
        ],
        shared_interface_nodes: Vec::new(),
        interface_faces: Vec::new(),
    };

    let (packed, segments, mesh_parts) = crate::mesh::pack_mesh_by_analysis(&mesh, &analysis)
        .expect("same-object coincident region nodes should merge");

    assert_eq!(packed.nodes.len(), 5);
    assert_eq!(
        packed.require_tet4_elements().unwrap(),
        vec![[0, 1, 2, 3], [0, 2, 1, 4]]
    );
    assert_eq!(segments.len(), 2);
    assert_eq!(segments[0].object_id, "body");
    assert_eq!(segments[1].object_id, "body");
    let region_part = mesh_parts
        .iter()
        .find(|part| part.geometry_id.as_deref() == Some("body:refinement"))
        .expect("region mesh part should exist");
    assert_eq!(region_part.node_indices, vec![0, 1, 2, 4]);
}

#[test]
fn fem_plan_maps_geometry_and_object_region_to_one_continuous_object() {
    let mut ir = fem_minimal_test_ir();
    ir.geometry.entries[0] = GeometryEntryIR::Box {
        name: "strip_geom".to_string(),
        size: [1.0, 1.0, 1.0],
    };
    ir.regions[0].geometry = "strip_geom".to_string();
    ir.object_regions.push(fullmag_ir::ObjectRegionIR {
        region_id: "strip:refinement".to_string(),
        owner_object: "strip".to_string(),
        name: "refinement".to_string(),
        shape: fullmag_ir::RegionShapeIR::Box {
            size: [0.5, 0.5, 0.5],
            center: [0.0, 0.0, 0.0],
        },
        frame: fullmag_ir::RegionFrameIR::Object,
        enabled: true,
        priority: 10,
        mesh_policy: None,
        material_overrides: Vec::new(),
        texture_override: None,
        material_transition: None,
        realization_policy: fullmag_ir::RegionRealizationPolicyIR::Conformal,
    });
    let domain_asset = ir
        .geometry_assets
        .as_mut()
        .and_then(|assets| assets.fem_domain_mesh_asset.as_mut())
        .expect("FEM domain asset should exist");
    domain_asset.mesh = Some(MeshIR {
        mesh_name: "strip_with_refinement".to_string(),
        nodes: vec![
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
            [0.0, 0.0, -1.0],
        ],
        cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3], [0, 2, 1, 4]]),
        element_markers: vec![1, 2],
        facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(Vec::new()),
        boundary_markers: Vec::new(),
        periodic_boundary_pairs: Vec::new(),
        periodic_node_pairs: Vec::new(),
        per_domain_quality: std::collections::HashMap::new(),
    });
    domain_asset.region_markers[0].geometry_name = "strip_geom".to_string();
    domain_asset
        .object_region_markers
        .push(fullmag_ir::FemDomainRegionMarkerIR {
            geometry_name: "strip:refinement".to_string(),
            marker: 2,
        });

    let planned = plan(&ir).expect("mesh-only region should preserve one continuous FEM object");
    let BackendPlanIR::Fem(fem) = planned.backend_plan else {
        panic!("expected FEM plan");
    };

    assert_eq!(fem.mesh.nodes.len(), 5);
    assert_eq!(
        fem.mesh.require_tet4_elements().unwrap(),
        vec![[0, 1, 2, 3], [0, 2, 1, 4]]
    );
    assert_eq!(fem.initial_magnetization.len(), 5);
    assert_eq!(fem.object_segments.len(), 2);
    assert!(fem
        .object_segments
        .iter()
        .all(|segment| segment.object_id == "strip"));
    assert!(
        fem.ms_element_field.is_none(),
        "mesh-only object region must not introduce a discontinuous Ms element field"
    );
    assert!(
        fem.a_element_field.is_none(),
        "mesh-only object region must not introduce a discontinuous Aex element field"
    );
    assert!(
        fem.material.ms_field.is_none(),
        "mesh-only object region must not introduce a nodal Ms field"
    );
    assert!(
        fem.material.a_field.is_none(),
        "mesh-only object region must not introduce a nodal Aex field"
    );
    assert!(
        fem.region_materials.is_empty(),
        "mesh-only object region must not create a separate FEM region material"
    );
}

#[test]
fn fem_inherited_mesh_policy_region_does_not_change_physics_contract() {
    let mut ir = fem_minimal_test_ir();
    let baseline_plan = plan(&ir).expect("baseline FEM plan should succeed");
    let BackendPlanIR::Fem(baseline_fem) = baseline_plan.backend_plan else {
        panic!("expected baseline FEM plan");
    };

    ir.object_regions.push(fullmag_ir::ObjectRegionIR {
        region_id: "strip:local_refinement".to_string(),
        owner_object: "strip".to_string(),
        name: "local_refinement".to_string(),
        shape: fullmag_ir::RegionShapeIR::Cylinder {
            radius: 0.25,
            height: 1.0,
            center: [0.0, 0.0, 0.0],
            axis: [0.0, 0.0, 1.0],
        },
        frame: fullmag_ir::RegionFrameIR::Object,
        enabled: true,
        priority: 10,
        mesh_policy: Some(fullmag_ir::RegionMeshPolicyIR {
            maximum_element_size: Some(0.1),
            minimum_element_size: Some(0.05),
            transition_distance: Some(0.5),
            order: Some(1),
        }),
        material_overrides: Vec::new(),
        texture_override: None,
        material_transition: None,
        realization_policy: fullmag_ir::RegionRealizationPolicyIR::Inherit,
    });

    let planned = plan(&ir).expect("inherited mesh-only region should plan");
    let BackendPlanIR::Fem(fem) = planned.backend_plan else {
        panic!("expected FEM plan");
    };

    assert_eq!(
        fem.object_segments
            .iter()
            .filter(|segment| segment.object_id == "strip")
            .count(),
        1,
        "inherited mesh-only region must not become a separate magnetic segment"
    );
    assert!(
        fem.region_materials.is_empty(),
        "single-object inherited mesh-only region must not create region_materials"
    );
    assert!(
        fem.ms_element_field.is_none() && fem.a_element_field.is_none(),
        "inherited mesh-only region must not create discontinuous element coefficient fields"
    );
    assert!(
        fem.material.ms_field.is_none()
            && fem.material.a_field.is_none()
            && fem.material.alpha_field.is_none(),
        "inherited mesh-only region must not create nodal material fields"
    );
    assert!(
        fem.initial_magnetization == baseline_fem.initial_magnetization,
        "inherited mesh-only region must preserve the parent initial texture"
    );
}

#[test]
fn pack_produces_same_result_as_before() {
    let mesh = MeshIR {
        mesh_name: "shared_ok".to_string(),
        nodes: vec![
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
            [3.0, 0.0, 0.0],
            [4.0, 0.0, 0.0],
            [3.0, 1.0, 0.0],
            [3.0, 0.0, 1.0],
            [8.0, 0.0, 0.0],
            [9.0, 0.0, 0.0],
            [8.0, 1.0, 0.0],
            [8.0, 0.0, 1.0],
        ],
        cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![
            [0, 1, 2, 3],
            [4, 5, 6, 7],
            [8, 9, 10, 11],
        ]),
        element_markers: vec![1, 2, 0],
        facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![
            [0, 1, 2],
            [4, 5, 6],
            [8, 9, 10],
        ]),
        boundary_markers: vec![10, 20, 99],
        periodic_boundary_pairs: Vec::new(),
        periodic_node_pairs: Vec::new(),
        per_domain_quality: std::collections::HashMap::new(),
    };
    let region_markers = vec![
        fullmag_ir::FemDomainRegionMarkerIR {
            geometry_name: "left".to_string(),
            marker: 1,
        },
        fullmag_ir::FemDomainRegionMarkerIR {
            geometry_name: "right".to_string(),
            marker: 2,
        },
    ];

    let analysis = crate::mesh::analyze_shared_domain_mesh(&mesh, &region_markers)
        .expect("analysis should succeed");
    crate::mesh::validate_packing_constraints(&analysis, &mesh.mesh_name, false)
        .expect("disjoint mesh should validate");
    let packed_via_analysis = crate::mesh::pack_mesh_by_analysis(&mesh, &analysis)
        .expect("packing via analysis should succeed");
    let packed_via_public = crate::mesh::reorder_shared_domain_mesh(&mesh, &region_markers, false)
        .expect("public reorder should succeed");

    assert_eq!(packed_via_analysis, packed_via_public);
}

#[test]
fn bootstrap_example_plans_successfully() {
    let ir = ProblemIR::bootstrap_example();
    let plan = plan(&ir).expect("bootstrap example should plan successfully");

    match &plan.backend_plan {
        BackendPlanIR::Fdm(fdm) => {
            // Box(200e-9, 20e-9, 6e-9) with cell(2e-9, 2e-9, 2e-9)
            assert_eq!(fdm.grid.cells, [100, 10, 3]);
            assert_eq!(fdm.cell_size, [2e-9, 2e-9, 2e-9]);
            assert_eq!(fdm.material.name, "Py");
            assert_eq!(fdm.material.exchange_stiffness, 13e-12);
            assert_eq!(fdm.gyromagnetic_ratio, 2.211e5);
            assert_eq!(fdm.precision, ExecutionPrecision::Double);
            assert_eq!(fdm.initial_magnetization.len(), (100 * 10 * 3) as usize);
        }
        _ => panic!("expected FDM plan"),
    }
}

fn fdm_fft_policy_problem(fft_backend: &str) -> ProblemIR {
    let mut ir = ProblemIR::bootstrap_example();
    ir.energy_terms.push(fullmag_ir::EnergyTermIR::Demag {
        realization: fullmag_ir::RequestedFemDemagIR::default(),
    });
    let fdm = ir
        .backend_policy
        .discretization_hints
        .as_mut()
        .and_then(|hints| hints.fdm.as_mut())
        .expect("bootstrap FDM hints");
    fdm.demag = Some(fullmag_ir::FdmDemagHintsIR {
        strategy: "single_grid".to_string(),
        mode: "three_d".to_string(),
        fft_backend: fft_backend.to_string(),
        common_cells: None,
        common_cells_xy: None,
        common_cell_size: None,
    });
    ir
}

#[test]
fn fdm_fft_request_reaches_the_executable_plan_without_resolution_drift() {
    let planned = plan(&fdm_fft_policy_problem("rustfft"))
        .expect("qualified RustFFT request should plan for CPU FDM");
    let BackendPlanIR::Fdm(fdm) = planned.backend_plan else {
        panic!("expected single-grid FDM plan");
    };

    assert_eq!(
        fdm.fft.as_ref().map(|fft| fft.requested_backend.as_str()),
        Some("rustfft")
    );
}

#[test]
fn fdm_fft_planner_rejects_unavailable_vendor_backend() {
    let error = plan(&fdm_fft_policy_problem("fftw"))
        .expect_err("unavailable FFTW request must fail before runtime dispatch");

    assert!(error.reasons.iter().any(|reason| {
        reason.contains("fdm.demag.fft_backend='fftw'")
            && reason.contains("not available in this build")
    }));
}

#[test]
fn fdm_fft_planner_rejects_explicit_device_mismatches() {
    for (backend, device) in [("rustfft", "gpu"), ("cufft", "cpu")] {
        let mut ir = fdm_fft_policy_problem(backend);
        ir.problem_meta.runtime_metadata.insert(
            "runtime_selection".to_string(),
            serde_json::json!({"device": device}),
        );

        let error = plan(&ir).expect_err("FFT backend/device mismatch must fail in the planner");
        assert!(error.reasons.iter().any(|reason| {
            reason.contains(&format!("fdm.demag.fft_backend='{backend}'"))
                && reason.contains("incompatible")
        }));
    }
}

#[test]
fn fdm_plan_materializes_frozen_spins_from_problem_ir() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.magnets[0].object_id = Some("strip-object".to_string());
    ir.magnetization_constraints
        .push(MagnetizationConstraintIR::FrozenSpins(FrozenSpinsIR {
            schema_version: FROZEN_SPINS_SCHEMA_VERSION.to_string(),
            id: "pin-strip".to_string(),
            name: "Pinned strip".to_string(),
            enabled: true,
            selector: SelectionExprIR::InObject {
                object_id: "strip-object".to_string(),
            },
            reference: FrozenReferencePolicyIR::CaptureCurrentAtActivation {},
            membership: SelectionMembershipPolicyIR::Static {},
            activation: ConstraintActivationIR::AllStages {},
            empty_selection: EmptySelectionPolicyIR::Error,
            inactive_selection: InactiveSelectionPolicyIR::WarnAndIntersect,
        }));

    let plan = plan(&ir).expect("canonical FDM lowering must materialize frozen spins");
    let BackendPlanIR::Fdm(fdm) = plan.backend_plan else {
        panic!("expected FDM plan");
    };
    let frozen = fdm
        .frozen_spins
        .expect("FDM plan must carry the resolved frozen-spin certificate");
    assert_eq!(frozen.constraint_ids, vec!["pin-strip"]);
    assert_eq!(frozen.frozen_mask.len(), fdm.initial_magnetization.len());
    assert_eq!(frozen.frozen_dof_count, frozen.active_dof_count);
    assert_eq!(frozen.free_dof_count, 0);
    assert!(frozen.all_active_dofs_frozen);
    assert_eq!(
        frozen.grid_or_mesh_fingerprint,
        fdm.grid_certificate
            .as_ref()
            .expect("FDM plan must carry grid certificate")
            .grid_fingerprint
    );
    assert!(frozen
        .certificate
        .warnings
        .iter()
        .any(|warning| warning.starts_with("frozen_reference_deferred:")));
}

#[test]
fn fdm_plan_preserves_signed_uniaxial_easy_plane_anisotropy() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.materials[0].uniaxial_anisotropy = Some(-0.5e6);

    let plan = plan(&ir).expect("signed Ku1 material must remain plannable");
    let BackendPlanIR::Fdm(fdm) = plan.backend_plan else {
        panic!("expected FDM plan");
    };
    assert_eq!(fdm.material.uniaxial_anisotropy_ku1, Some(-0.5e6));
}

#[test]
fn fdm_planner_lowers_ku_field_and_rejects_unimplemented_spatial_fields() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.materials[0].ku_field = Some(vec![5.0e4; 3000]);

    let planned = plan(&ir).expect("ku_field is now lowered into FdmMaterialIR");
    let BackendPlanIR::Fdm(fdm) = planned.backend_plan else {
        panic!("expected FDM plan");
    };
    assert_eq!(
        fdm.material.ku1_field.as_deref(),
        Some(&vec![5.0e4; 3000][..])
    );

    let mut wrong_len = ProblemIR::bootstrap_example();
    wrong_len.materials[0].ku_field = Some(vec![5.0e4; 8]);
    let len_err = plan(&wrong_len).expect_err("mismatched ku_field length must be rejected");
    assert!(
        len_err
            .reasons
            .iter()
            .any(|reason| reason.contains("ku_field length/values invalid")),
        "unexpected length mismatch error: {:?}",
        len_err.reasons
    );

    let mut unsupported = ProblemIR::bootstrap_example();
    unsupported.materials[0].kc1_field = Some(vec![5.0e4; 8]);
    let err = plan(&unsupported).expect_err("unimplemented FDM material field inputs must not be silently dropped");
    assert!(
        err.reasons.iter().any(|reason| {
            reason.contains("per-cell material fields")
                && reason.contains("kc1_field")
                && reason.contains("FDM")
        }),
        "unexpected planner errors: {:?}",
        err.reasons
    );
}

fn default_test_object_region() -> fullmag_ir::ObjectRegionIR {
    fullmag_ir::ObjectRegionIR {
        region_id: "strip:core".to_string(),
        owner_object: "strip".to_string(),
        name: "core".to_string(),
        shape: fullmag_ir::RegionShapeIR::Cylinder {
            radius: 20e-9,
            height: 6e-9,
            center: [0.0, 0.0, 0.0],
            axis: [0.0, 0.0, 1.0],
        },
        frame: fullmag_ir::RegionFrameIR::Object,
        enabled: true,
        priority: 10,
        mesh_policy: None,
        material_overrides: Vec::new(),
        texture_override: None,
        material_transition: None,
        realization_policy: fullmag_ir::RegionRealizationPolicyIR::Inherit,
    }
}

fn test_box_region(
    region_id: &str,
    name: &str,
    center: [f64; 3],
    priority: i32,
) -> fullmag_ir::ObjectRegionIR {
    fullmag_ir::ObjectRegionIR {
        region_id: region_id.to_string(),
        owner_object: "strip".to_string(),
        name: name.to_string(),
        shape: fullmag_ir::RegionShapeIR::Box {
            size: [100e-9, 20e-9, 6e-9],
            center,
        },
        frame: fullmag_ir::RegionFrameIR::Object,
        enabled: true,
        priority,
        mesh_policy: None,
        material_overrides: Vec::new(),
        texture_override: None,
        material_transition: None,
        realization_policy: fullmag_ir::RegionRealizationPolicyIR::Inherit,
    }
}

#[test]
fn object_region_mesh_policy_blocks_until_runtime_materialization_exists() {
    let mut ir = ProblemIR::bootstrap_example();
    let mut region = default_test_object_region();
    region.mesh_policy = Some(fullmag_ir::RegionMeshPolicyIR {
        maximum_element_size: Some(1.0e-9),
        minimum_element_size: Some(0.5e-9),
        transition_distance: Some(20.0e-9),
        order: Some(1),
    });
    ir.object_regions.push(region);

    let err = plan(&ir).expect_err("region mesh policy must not be silently dropped");
    assert!(
        err.reasons.iter().any(|reason| {
            reason.contains("object region mesh_policy")
                && reason.contains("backend='fdm'")
                && reason.contains("must not silently ignore region mesh controls")
        }),
        "unexpected planner errors: {:?}",
        err.reasons
    );
}

#[test]
fn csg_region_mesh_policy_rejected_for_fem() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fem;
    let mut region = default_test_object_region();
    region.shape = fullmag_ir::RegionShapeIR::Csg {
        expression: std::boxed::Box::new(fullmag_ir::GeometryEntryIR::Box {
            name: "csg_part".to_string(),
            size: [10e-9, 10e-9, 6e-9],
        }),
    };
    region.mesh_policy = Some(fullmag_ir::RegionMeshPolicyIR {
        maximum_element_size: Some(1.0e-9),
        minimum_element_size: Some(0.5e-9),
        transition_distance: Some(20.0e-9),
        order: Some(1),
    });
    ir.object_regions.push(region);

    let err = plan(&ir).expect_err("CSG region mesh policy must be blocked for FEM");
    assert!(
        err.reasons.iter().any(|reason| {
            reason.contains("has CSG shape, which is not supported for mesh_policy")
                && reason.contains("CSG region mesh policies are not implemented")
        }),
        "unexpected planner errors: {:?}",
        err.reasons
    );
}

#[test]
fn unsupported_object_region_material_override_still_blocks_planning() {
    let mut ir = ProblemIR::bootstrap_example();
    let mut region = default_test_object_region();
    region.material_overrides = vec![fullmag_ir::RegionMaterialOverrideIR {
        parameter: fullmag_ir::MaterialParameterNameIR::Kc1,
        value: fullmag_ir::MaterialParameterFieldIR::Constant {
            value: serde_json::json!(5.0e4),
            unit: Some("J/m^3".to_string()),
        },
        priority: 10,
        conflict_policy: fullmag_ir::RegionConflictPolicyIR::Error,
    }];
    ir.object_regions.push(region);

    let err = plan(&ir).expect_err("region material overrides must not be silently dropped");
    assert!(
        err.reasons.iter().any(|reason| {
            reason.contains("object region material_overrides")
                && reason.contains("backend='fdm'")
                && reason.contains("must not silently ignore region material overrides")
        }),
        "unexpected planner errors: {:?}",
        err.reasons
    );
}

#[test]
fn fdm_object_region_material_overrides_materialize_to_cell_fields() {
    let mut ir = ProblemIR::bootstrap_example();
    let mut region = default_test_object_region();
    region.material_overrides = vec![fullmag_ir::RegionMaterialOverrideIR {
        parameter: fullmag_ir::MaterialParameterNameIR::Ms,
        value: fullmag_ir::MaterialParameterFieldIR::Constant {
            value: serde_json::json!(750e3),
            unit: Some("A/m".to_string()),
        },
        priority: 10,
        conflict_policy: fullmag_ir::RegionConflictPolicyIR::Error,
    }];
    let region_id = region.region_id.clone();
    ir.object_regions.push(region);

    let plan = plan(&ir).expect("FDM should materialize supported region material overrides");
    assert_eq!(plan.common.material_field_plans.len(), 1);
    assert_eq!(
        plan.common.material_field_plans[0].parameter,
        fullmag_ir::MaterialParameterNameIR::Ms
    );
    assert!(
        plan.common.material_field_plans[0].requires_sampling,
        "smooth region transition must require sampling even for constant overrides"
    );
    assert!(
        plan.common.material_field_plans[0].requires_mesh_revision,
        "mesh_relative region transition must depend on the mesh revision"
    );
    let fullmag_ir::BackendPlanIR::Fdm(fdm) = plan.backend_plan else {
        panic!("expected FDM plan");
    };
    let legend = &fdm
        .grid_certificate
        .as_ref()
        .expect("FDM plan should carry a grid certificate")
        .region_legend;
    assert!(
        fdm.grid_certificate
            .as_ref()
            .expect("FDM plan should carry a grid certificate")
            .object_ids
            .iter()
            .any(|object_id| object_id == &legend[0].object_id),
        "grid certificate must bind the realized single-grid object identity"
    );
    let round_tripped: fullmag_ir::FdmPlanIR =
        serde_json::from_value(serde_json::to_value(&fdm).expect("FDM plan should serialize"))
            .expect("FDM plan should deserialize");
    round_tripped
        .grid_certificate
        .as_ref()
        .expect("round-tripped plan should retain the grid certificate")
        .validate_against_masks(
            round_tripped.active_mask.as_deref(),
            &round_tripped.region_mask,
        )
        .expect("serialized execution-plan membership must retain its certificate identity");
    assert_eq!(legend.len(), 1);
    assert_eq!(legend[0].numeric_id, 1);
    assert_eq!(legend[0].region_id, region_id);
    assert!(fdm
        .grid_certificate
        .as_ref()
        .and_then(|certificate| certificate.region_legend_fingerprint.as_deref())
        .is_some_and(|value| value.starts_with("sha256:")));
    let ms_field = fdm
        .material
        .ms_field
        .expect("region Ms override must produce a non-uniform Ms field");
    assert!(
        ms_field.iter().any(|value| (*value - 750e3).abs() <= 1e-12),
        "region cells should receive the override value"
    );
    assert!(
        ms_field.iter().any(|value| (*value - 800e3).abs() <= 1e-12),
        "parent cells should keep the base material value"
    );
}

#[test]
fn fdm_regional_damping_uses_the_object_id_when_the_magnet_name_differs() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.magnets[0].name = "YIG film".to_string();
    ir.magnets[0].object_id = Some("yig".to_string());
    let base_damping = ir.materials[0].damping;
    let regional_damping = 0.32;
    let mut region = default_test_object_region();
    region.owner_object = "yig".to_string();
    region.region_id = "yig:edge".to_string();
    region.material_overrides = vec![fullmag_ir::RegionMaterialOverrideIR {
        parameter: fullmag_ir::MaterialParameterNameIR::Alpha,
        value: fullmag_ir::MaterialParameterFieldIR::Constant {
            value: serde_json::json!(regional_damping),
            unit: None,
        },
        priority: 10,
        conflict_policy: fullmag_ir::RegionConflictPolicyIR::Error,
    }];
    ir.object_regions.push(region);

    let plan = plan(&ir).expect("FDM should resolve regional damping");
    assert_eq!(plan.common.material_field_plans.len(), 1);
    let field_plan = &plan.common.material_field_plans[0];
    assert_eq!(field_plan.object_id, "yig");
    assert_eq!(
        field_plan.parameter,
        fullmag_ir::MaterialParameterNameIR::Alpha
    );
    assert_eq!(
        field_plan.realization_location,
        fullmag_ir::MaterialFieldLocationIR::Cell
    );
    let fullmag_ir::BackendPlanIR::Fdm(fdm) = plan.backend_plan else {
        panic!("expected FDM plan");
    };
    let damping = fdm
        .material
        .alpha_field
        .expect("missing regional damping field");
    assert_eq!(damping.len(), fdm.region_mask.len());
    assert!(fdm.region_mask.contains(&0));
    assert!(fdm.region_mask.contains(&1));
    for (value, marker) in damping.iter().zip(fdm.region_mask) {
        let expected = if marker == 1 {
            regional_damping
        } else {
            base_damping
        };
        assert!((*value - expected).abs() < 1e-12);
    }
}

#[test]
fn fdm_cuda_region_material_fields_plan_cellwise_ms() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({"device": "cuda", "device_index": 0}),
    );
    let mut region = default_test_object_region();
    region.material_overrides = vec![fullmag_ir::RegionMaterialOverrideIR {
        parameter: fullmag_ir::MaterialParameterNameIR::Ms,
        value: fullmag_ir::MaterialParameterFieldIR::Constant {
            value: serde_json::json!(750e3),
            unit: Some("A/m".to_string()),
        },
        priority: 10,
        conflict_policy: fullmag_ir::RegionConflictPolicyIR::Error,
    }];
    ir.object_regions.push(region);

    let plan = plan(&ir).expect("single-grid CUDA consumes cellwise Ms");
    let fullmag_ir::BackendPlanIR::Fdm(fdm) = plan.backend_plan else {
        panic!("expected FDM plan");
    };
    assert!(fdm.material.ms_field.is_some());
}

#[test]
fn fdm_cuda_region_material_fields_with_thermal_noise_plan_at_planning() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({"device": "cuda", "device_index": 0}),
    );
    let mut region = default_test_object_region();
    region.material_overrides = vec![fullmag_ir::RegionMaterialOverrideIR {
        parameter: fullmag_ir::MaterialParameterNameIR::Ms,
        value: fullmag_ir::MaterialParameterFieldIR::Constant {
            value: serde_json::json!(750e3),
            unit: Some("A/m".to_string()),
        },
        priority: 10,
        conflict_policy: fullmag_ir::RegionConflictPolicyIR::Error,
    }];
    ir.object_regions.push(region);
    ir.temperature = Some(300.0);

    let planned = plan(&ir).expect("forced CUDA must accept cellwise Ms with thermal noise");
    let fullmag_ir::BackendPlanIR::Fdm(fdm) = planned.backend_plan else {
        panic!("expected FDM plan");
    };
    assert!(fdm.material.ms_field.is_some());
    assert_eq!(fdm.temperature, Some(300.0));
}

#[test]
fn fdm_cuda_absorbing_boundary_plans_cellwise_damping() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({"device": "cuda", "device_index": 0}),
    );
    ir.magnets[0].absorbing_boundary = Some(fullmag_ir::AbsorbingBoundaryLayerIR {
        total_width_m: 4.0e-7,
        ramp_width_m: 3.0e-7,
        max_damping: 0.5,
        faces: vec![fullmag_ir::AbsorbingBoundaryFaceIR::XPlus],
        profile: fullmag_ir::AbsorbingBoundaryProfileIR::Smootherstep,
        frame: fullmag_ir::AbsorbingBoundaryFrameIR::Object,
        expression: None,
    }.into());

    let plan = plan(&ir).expect("single-grid CUDA consumes cellwise damping");
    let fullmag_ir::BackendPlanIR::Fdm(fdm) = plan.backend_plan else {
        panic!("expected FDM plan");
    };
    assert!(fdm.material.alpha_field.is_some());
}

#[test]
fn fdm_absorbing_boundary_uses_magnetic_support() {
    use fullmag_ir::{AbsorbingBoundaryFaceIR, AbsorbingBoundaryFrameIR, AbsorbingBoundaryProfileIR};

    for multilayer in [false, true] {
        let mut ir = if multilayer {
            stacked_two_body_multilayer_problem()
        } else {
            ProblemIR::bootstrap_example()
        };
        // Both rows have right padding. The last kept column has one magnetic
        // cell and one hole, including after the multilayer grid is cropped.
        let mask = [
            true, true, true, true, false, false, false, false,
            true, true, true, false, false, false, false, false,
        ];
        ir.geometry_assets = Some(fullmag_ir::GeometryAssetsIR {
            fdm_grid_assets: ir.regions.iter().enumerate().map(|(index, region)| {
                fullmag_ir::FdmGridAssetIR {
                    geometry_name: region.geometry.clone(),
                    cells: [8, 2, 1],
                    cell_size: [2e-9; 3],
                    origin: [0.0, 0.0, index as f64 * 4e-9],
                    active_mask: mask.to_vec(),
                }
            }).collect(),
            fem_mesh_assets: vec![],
            fem_domain_mesh_asset: None,
        });

        for (frame, explicit_universe) in [
            (AbsorbingBoundaryFrameIR::Object, false),
            (AbsorbingBoundaryFrameIR::Universe, false),
            (AbsorbingBoundaryFrameIR::Universe, true),
        ] {
            ir.magnets[0].absorbing_boundary = Some(fullmag_ir::AbsorbingBoundaryLayerIR {
                total_width_m: 4e-9,
                ramp_width_m: 4e-9,
                max_damping: 0.5,
                faces: vec![AbsorbingBoundaryFaceIR::XPlus],
                profile: AbsorbingBoundaryProfileIR::Custom,
                frame,
                expression: Some("u**3".into()),
            }.into());
            if explicit_universe {
                // x+ is 2 nm beyond the rightmost magnetic cell centre.
                ir.problem_meta.runtime_metadata.insert(
                    "study_universe".into(),
                    serde_json::json!({"center": [0.0, 0.0, 0.0], "size": [18e-9, 40e-9, 40e-9]}),
                );
            } else {
                ir.problem_meta.runtime_metadata.remove("study_universe");
            }
            let planned = plan(&ir).expect("masked ABL should plan");
            let (material, row_width) = match planned.backend_plan {
                BackendPlanIR::Fdm(grid) => (grid.material, grid.grid.cells[0] as usize),
                BackendPlanIR::FdmMultilayer(stack) => {
                    let mut layers = stack.layers.into_iter();
                    let film = layers.next().expect("magnetic layer");
                    assert!(layers.next().unwrap().material.alpha_field.is_none());
                    (film.material, film.native_grid[0] as usize)
                }
                _ => panic!("expected FDM plan"),
            };
            let alpha = material.alpha_field.expect("cellwise ABL");
            let base = material.damping;
            let max_face = if explicit_universe { 9e-9 } else { 7e-9 };
            for (index, value) in alpha.iter().enumerate() {
                let x = index % row_width;
                let y = index / row_width;
                let center = (x as f64 + 0.5) * 2e-9;
                let u = (1.0_f64 - (max_face - center) / 4e-9).clamp(0.0, 1.0);
                let expected = if mask[y * 8 + x] { base + 0.5 * u.powi(3) } else { base };
                assert!((value - expected).abs() < 1e-12,
                    "multilayer={multilayer} frame={frame:?} universe={explicit_universe} cell={index}: {value} vs {expected}");
            }
        }
    }
}

#[test]
fn disabled_object_region_policies_do_not_block_executable_planning() {
    let mut ir = ProblemIR::bootstrap_example();
    let mut region = default_test_object_region();
    region.enabled = false;
    region.mesh_policy = Some(fullmag_ir::RegionMeshPolicyIR {
        maximum_element_size: Some(1.0e-9),
        minimum_element_size: Some(0.5e-9),
        transition_distance: Some(20.0e-9),
        order: Some(1),
    });
    region.material_overrides = vec![fullmag_ir::RegionMaterialOverrideIR {
        parameter: fullmag_ir::MaterialParameterNameIR::Ms,
        value: fullmag_ir::MaterialParameterFieldIR::Constant {
            value: serde_json::json!(750e3),
            unit: Some("A/m".to_string()),
        },
        priority: 10,
        conflict_policy: fullmag_ir::RegionConflictPolicyIR::Error,
    }];
    region.realization_policy = fullmag_ir::RegionRealizationPolicyIR::Conformal;
    ir.object_regions.push(region);

    plan(&ir).expect("disabled object region policies must not affect executable planning");
}

#[test]
fn disabled_object_region_material_parameter_fields_do_not_block_planning() {
    let mut ir = ProblemIR::bootstrap_example();
    let mut region = default_test_object_region();
    region.enabled = false;
    ir.object_regions.push(region);
    ir.material_parameter_fields
        .push(fullmag_ir::MaterialParameterAssignmentIR {
            assignment_id: "disabled_region_ms".to_string(),
            owner_object: "strip".to_string(),
            region_id: Some("strip:core".to_string()),
            parameter: fullmag_ir::MaterialParameterNameIR::Ms,
            value: fullmag_ir::MaterialParameterFieldIR::Constant {
                value: serde_json::json!(750e3),
                unit: Some("A/m".to_string()),
            },
            priority: 10,
            conflict_policy: fullmag_ir::RegionConflictPolicyIR::Error,
        });

    plan(&ir).expect("material fields scoped to disabled regions must be runtime-inert");
}

#[test]
fn fdm_region_texture_override_updates_initial_magnetization_inside_region_only() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.magnets[0].initial_magnetization = Some(InitialMagnetizationIR::Uniform {
        value: [1.0, 0.0, 0.0],
    });
    let mut region = fullmag_ir::ObjectRegionIR {
        shape: fullmag_ir::RegionShapeIR::Box {
            size: [100e-9, 20e-9, 6e-9],
            center: [-50e-9, 0.0, 0.0],
        },
        ..default_test_object_region()
    };
    region.texture_override = Some(fullmag_ir::RegionTextureOverrideIR {
        initial_magnetization: fullmag_ir::InitialMagnetizationIR::Uniform {
            value: [0.0, 0.0, 1.0],
        },
    });
    ir.object_regions.push(region);

    let plan = plan(&ir).expect("FDM should materialize region texture overrides");
    let fullmag_ir::BackendPlanIR::Fdm(fdm) = plan.backend_plan else {
        panic!("expected FDM plan");
    };

    let mut region_cells = 0usize;
    let mut base_cells = 0usize;
    for (index, region_index) in fdm.region_mask.iter().enumerate() {
        if *region_index == 1 {
            region_cells += 1;
            assert_eq!(fdm.initial_magnetization[index], [0.0, 0.0, 1.0]);
        } else {
            base_cells += 1;
            assert_eq!(fdm.initial_magnetization[index], [1.0, 0.0, 0.0]);
        }
    }
    assert!(
        region_cells > 0,
        "region should cover at least one FDM cell"
    );
    assert!(base_cells > 0, "region should not cover the whole FDM grid");
}

#[test]
fn disabled_fdm_region_does_not_materialize_mask_or_texture_override() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.magnets[0].initial_magnetization = Some(InitialMagnetizationIR::Uniform {
        value: [1.0, 0.0, 0.0],
    });
    let mut region = fullmag_ir::ObjectRegionIR {
        enabled: false,
        shape: fullmag_ir::RegionShapeIR::Box {
            size: [100e-9, 20e-9, 6e-9],
            center: [-50e-9, 0.0, 0.0],
        },
        ..default_test_object_region()
    };
    region.texture_override = Some(fullmag_ir::RegionTextureOverrideIR {
        initial_magnetization: fullmag_ir::InitialMagnetizationIR::Uniform {
            value: [0.0, 0.0, 1.0],
        },
    });
    ir.object_regions.push(region);

    let plan = plan(&ir).expect("disabled FDM region should be runtime-inert");
    let fullmag_ir::BackendPlanIR::Fdm(fdm) = plan.backend_plan else {
        panic!("expected FDM plan");
    };

    assert!(
        fdm.region_mask.iter().all(|region| *region == 0),
        "disabled region must not allocate a FDM region mask id"
    );
    assert!(
        fdm.initial_magnetization
            .iter()
            .all(|value| *value == [1.0, 0.0, 0.0]),
        "disabled region texture override must not modify initial magnetization"
    );
}

#[test]
fn fem_region_texture_override_materializes_on_selected_nodes_only() {
    let baseline_ir = fem_minimal_test_ir();
    let baseline_plan = plan(&baseline_ir).expect("baseline FEM plan should succeed");
    let fullmag_ir::BackendPlanIR::Fem(baseline_fem) = baseline_plan.backend_plan else {
        panic!("expected baseline FEM plan");
    };

    let mut ir = baseline_ir;
    let mut region = default_test_object_region();
    region.texture_override = Some(fullmag_ir::RegionTextureOverrideIR {
        initial_magnetization: fullmag_ir::InitialMagnetizationIR::Uniform {
            value: [0.0, 0.0, 1.0],
        },
    });
    ir.object_regions.push(region);

    let plan = plan(&ir).expect("FEM should materialize region texture overrides");
    let fullmag_ir::BackendPlanIR::Fem(fem) = plan.backend_plan else {
        panic!("expected FEM plan");
    };

    let changed_indices = fem
        .initial_magnetization
        .iter()
        .zip(&baseline_fem.initial_magnetization)
        .enumerate()
        .filter_map(|(index, (actual, baseline))| (actual != baseline).then_some(index))
        .collect::<Vec<_>>();
    assert_eq!(changed_indices, vec![0]);
    assert_eq!(fem.initial_magnetization[0], [0.0, 0.0, 1.0]);
    assert_eq!(
        &fem.initial_magnetization[1..],
        &baseline_fem.initial_magnetization[1..],
        "nodes outside the winning region must preserve the base texture"
    );
}

#[test]
fn object_region_explicit_realization_policy_blocks_until_runtime_materialization_exists() {
    let mut ir = ProblemIR::bootstrap_example();
    let mut region = default_test_object_region();
    region.realization_policy = fullmag_ir::RegionRealizationPolicyIR::Conformal;
    ir.object_regions.push(region);

    let err = plan(&ir).expect_err("region realization policy must not be silently pretended");
    assert!(
        err.reasons.iter().any(|reason| {
            reason.contains("object region realization_policy")
                && reason.contains("backend='fdm'")
                && reason.contains("must not silently pretend")
        }),
        "unexpected planner errors: {:?}",
        err.reasons
    );
}

#[test]
fn fdm_region_region_explicit_exchange_lowers_to_region_mask_and_pair_override() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({"device": "cuda", "device_index": 0}),
    );
    ir.object_regions
        .push(test_box_region("strip:left", "left", [-50e-9, 0.0, 0.0], 1));
    ir.object_regions.push(test_box_region(
        "strip:right",
        "right",
        [50e-9, 0.0, 0.0],
        2,
    ));
    ir.couplings.push(CouplingIR {
        coupling_id: "left_right_exchange".to_string(),
        kind: CouplingKindIR::Exchange,
        source: CouplingEndpointIR::Region {
            object: "strip".to_string(),
            region_id: "strip:left".to_string(),
        },
        target: CouplingEndpointIR::Region {
            object: "strip".to_string(),
            region_id: "strip:right".to_string(),
        },
        enabled: true,
        parameters: CouplingParametersIR::Exchange {
            mode: ExchangeCouplingModeIR::Explicit,
            scale: None,
            inter_exchange: Some(4.0e-12),
        },
        capability_policy: CouplingCapabilityPolicyIR::RequireRuntime,
    });

    let plan = plan(&ir).expect("region-region explicit exchange should be executable for FDM");
    let fullmag_ir::BackendPlanIR::Fdm(fdm) = plan.backend_plan else {
        panic!("expected FDM plan");
    };
    assert!(fdm.region_mask.iter().any(|region| *region == 1));
    assert!(fdm.region_mask.iter().any(|region| *region == 2));
    assert_eq!(
        fdm.inter_region_exchange,
        vec![fullmag_ir::FdmExchangePairRuleIR {
            region_i: 1,
            region_j: 2,
            mode: fullmag_ir::FdmExchangePairModeIR::Explicit {
                exchange_stiffness: 4.0e-12
            },
        }]
    );
}

#[test]
fn fdm_region_region_explicit_exchange_executes_on_cpu_reference() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.object_regions
        .push(test_box_region("strip:left", "left", [-50e-9, 0.0, 0.0], 1));
    ir.object_regions.push(test_box_region(
        "strip:right",
        "right",
        [50e-9, 0.0, 0.0],
        2,
    ));
    ir.couplings.push(CouplingIR {
        coupling_id: "left_right_exchange".to_string(),
        kind: CouplingKindIR::Exchange,
        source: CouplingEndpointIR::Region {
            object: "strip".to_string(),
            region_id: "strip:left".to_string(),
        },
        target: CouplingEndpointIR::Region {
            object: "strip".to_string(),
            region_id: "strip:right".to_string(),
        },
        enabled: true,
        parameters: CouplingParametersIR::Exchange {
            mode: ExchangeCouplingModeIR::Explicit,
            scale: None,
            inter_exchange: Some(4.0e-12),
        },
        capability_policy: CouplingCapabilityPolicyIR::RequireRuntime,
    });

    let plan = plan(&ir).expect("CPU reference resolves region rules through the shared operator");
    let fullmag_ir::BackendPlanIR::Fdm(fdm) = plan.backend_plan else {
        panic!("expected FDM plan");
    };
    assert_eq!(fdm.inter_region_exchange.len(), 1);
}

#[test]
fn fdm_equal_priority_overlapping_regions_fail_closed_without_hidden_region_id_tie_break() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.object_regions.push(test_box_region(
        "strip:overlap_a",
        "overlap_a",
        [-50e-9, 0.0, 0.0],
        10,
    ));
    ir.object_regions.push(test_box_region(
        "strip:overlap_b",
        "overlap_b",
        [-50e-9, 0.0, 0.0],
        10,
    ));

    let err = plan(&ir).expect_err(
        "equal-priority overlapping regions must not be resolved by lexicographic region id",
    );
    assert!(
        err.reasons.iter().any(|reason| {
            reason.contains("overlapping object regions")
                && reason.contains("strip:overlap_a")
                && reason.contains("strip:overlap_b")
                && reason.contains("equal priority")
        }),
        "unexpected planner errors: {:?}",
        err.reasons
    );
}

#[test]
fn intra_object_region_exchange_defaults_harmonic_mean() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.object_regions
        .push(test_box_region("strip:left", "left", [-50e-9, 0.0, 0.0], 1));
    ir.object_regions.push(test_box_region(
        "strip:right",
        "right",
        [50e-9, 0.0, 0.0],
        2,
    ));

    let plan = plan(&ir).expect("intra-object region exchange should plan for FDM");
    let fullmag_ir::BackendPlanIR::Fdm(fdm) = plan.backend_plan else {
        panic!("expected FDM plan");
    };
    assert!(fdm.region_mask.iter().any(|region| *region == 1));
    assert!(fdm.region_mask.iter().any(|region| *region == 2));
    assert!(
        fdm.inter_region_exchange.is_empty(),
        "FDM plan should carry no zero/free-surface override; regions of one owner default to the guarded harmonic mean"
    );
}

#[test]
fn pure_inherited_region_preserves_parent_material_and_continuous_exchange() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.object_regions.push(default_test_object_region());

    let plan = plan(&ir).expect("pure inherited object region should remain plannable");
    let fullmag_ir::BackendPlanIR::Fdm(fdm) = plan.backend_plan else {
        panic!("expected FDM plan");
    };
    assert!(
        fdm.region_mask.iter().any(|region| *region == 1),
        "authored region may be materialized as a selector mask"
    );
    assert_eq!(
        fdm.inter_region_exchange,
        Vec::<fullmag_ir::FdmExchangePairRuleIR>::new(),
        "a region that only inherits parent properties must not create an explicit free-surface or material-interface exchange override"
    );
    assert_eq!(
        fdm.material.exchange_stiffness, ir.materials[0].exchange_stiffness,
        "pure region must keep the parent exchange stiffness; continuity is resolved by the native harmonic default"
    );
    assert_eq!(
        fdm.material.saturation_magnetisation, ir.materials[0].saturation_magnetisation,
        "pure region must keep the parent saturation magnetization"
    );
}

#[test]
fn exchange_scale_zero_disables_interface_exchange() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({"device": "cuda", "device_index": 0}),
    );
    ir.object_regions
        .push(test_box_region("strip:left", "left", [-50e-9, 0.0, 0.0], 1));
    ir.object_regions.push(test_box_region(
        "strip:right",
        "right",
        [50e-9, 0.0, 0.0],
        2,
    ));
    ir.couplings.push(CouplingIR {
        coupling_id: "left_right_disabled_exchange".to_string(),
        kind: CouplingKindIR::Exchange,
        source: CouplingEndpointIR::Region {
            object: "strip".to_string(),
            region_id: "strip:left".to_string(),
        },
        target: CouplingEndpointIR::Region {
            object: "strip".to_string(),
            region_id: "strip:right".to_string(),
        },
        enabled: true,
        parameters: CouplingParametersIR::Exchange {
            mode: ExchangeCouplingModeIR::Disabled,
            scale: Some(0.0),
            inter_exchange: None,
        },
        capability_policy: CouplingCapabilityPolicyIR::RequireRuntime,
    });

    let plan = plan(&ir).expect("disabled region exchange override should plan for FDM");
    let fullmag_ir::BackendPlanIR::Fdm(fdm) = plan.backend_plan else {
        panic!("expected FDM plan");
    };
    assert_eq!(
        fdm.inter_region_exchange,
        vec![fullmag_ir::FdmExchangePairRuleIR {
            region_i: 1,
            region_j: 2,
            mode: fullmag_ir::FdmExchangePairModeIR::Disabled,
        }]
    );
}

#[test]
fn explicit_exchange_coupling_blocks_until_runtime_materialization_exists() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.couplings.push(CouplingIR {
        coupling_id: "strip_self_exchange".to_string(),
        kind: CouplingKindIR::Exchange,
        source: CouplingEndpointIR::Surface {
            object: "strip".to_string(),
            selector: "top".to_string(),
        },
        target: CouplingEndpointIR::Surface {
            object: "strip".to_string(),
            selector: "bottom".to_string(),
        },
        enabled: true,
        parameters: CouplingParametersIR::Exchange {
            mode: ExchangeCouplingModeIR::HarmonicMean,
            scale: Some(0.5),
            inter_exchange: None,
        },
        capability_policy: CouplingCapabilityPolicyIR::RequireRuntime,
    });

    let err = plan(&ir).expect_err("explicit coupling must not be silently dropped");
    assert!(
        err.reasons.iter().any(|reason| {
            reason.contains("strip_self_exchange")
                && reason.contains("requires runtime support")
                && reason.contains("must not silently drop authored coupling intent")
        }),
        "unexpected planner errors: {:?}",
        err.reasons
    );
}

#[test]
fn authored_only_coupling_blocks_strict_executable_planning() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.couplings.push(CouplingIR {
        coupling_id: "strip_authored_note".to_string(),
        kind: CouplingKindIR::Exchange,
        source: CouplingEndpointIR::Surface {
            object: "strip".to_string(),
            selector: "top".to_string(),
        },
        target: CouplingEndpointIR::Surface {
            object: "strip".to_string(),
            selector: "bottom".to_string(),
        },
        enabled: true,
        parameters: CouplingParametersIR::Exchange {
            mode: ExchangeCouplingModeIR::Disabled,
            scale: Some(0.0),
            inter_exchange: None,
        },
        capability_policy: CouplingCapabilityPolicyIR::AuthoredOnly,
    });

    let err = plan(&ir).expect_err("authored-only coupling must not enter executable planning");
    assert!(
        err.reasons.iter().any(|reason| {
            reason.contains("strip_authored_note")
                && reason.contains("authored_only")
                && reason.contains("strict executable planning")
        }),
        "unexpected planner errors: {:?}",
        err.reasons
    );
}

#[test]
fn disabled_coupling_does_not_block_executable_planning() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.couplings.push(CouplingIR {
        coupling_id: "strip_disabled_exchange".to_string(),
        kind: CouplingKindIR::Exchange,
        source: CouplingEndpointIR::Surface {
            object: "strip".to_string(),
            selector: "top".to_string(),
        },
        target: CouplingEndpointIR::Surface {
            object: "strip".to_string(),
            selector: "bottom".to_string(),
        },
        enabled: false,
        parameters: CouplingParametersIR::Exchange {
            mode: ExchangeCouplingModeIR::HarmonicMean,
            scale: Some(1.0),
            inter_exchange: None,
        },
        capability_policy: CouplingCapabilityPolicyIR::RequireRuntime,
    });

    plan(&ir).expect("disabled coupling must not affect executable planning");
}

#[test]
fn rkky_unsupported_blocks_runtime_plan() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.couplings.push(CouplingIR {
        coupling_id: "strip_rkky".to_string(),
        kind: CouplingKindIR::Rkky,
        source: CouplingEndpointIR::Surface {
            object: "strip".to_string(),
            selector: "top".to_string(),
        },
        target: CouplingEndpointIR::Surface {
            object: "strip".to_string(),
            selector: "bottom".to_string(),
        },
        enabled: true,
        parameters: CouplingParametersIR::Rkky { j1: -0.3e-3 },
        capability_policy: CouplingCapabilityPolicyIR::RequireRuntime,
    });

    let err = plan(&ir).expect_err("unsupported RKKY must block runtime planning");
    assert!(
        err.reasons.iter().any(|reason| {
            reason.contains("strip_rkky")
                && reason.contains("requires runtime support")
                && reason.contains("must not silently drop authored coupling intent")
        }),
        "unexpected planner errors: {:?}",
        err.reasons
    );
}

#[test]
fn interlayer_exchange_unsupported_blocks_runtime_plan_with_public_kind() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.couplings.push(CouplingIR {
        coupling_id: "strip_interlayer".to_string(),
        kind: CouplingKindIR::InterlayerExchange,
        source: CouplingEndpointIR::Surface {
            object: "strip".to_string(),
            selector: "top".to_string(),
        },
        target: CouplingEndpointIR::Surface {
            object: "strip".to_string(),
            selector: "bottom".to_string(),
        },
        enabled: true,
        parameters: CouplingParametersIR::InterlayerExchange {
            j1: -0.3e-3,
            j2: Some(0.0),
        },
        capability_policy: CouplingCapabilityPolicyIR::RequireRuntime,
    });

    let err = plan(&ir).expect_err("unsupported interlayer exchange must block runtime planning");
    assert!(
        err.reasons.iter().any(|reason| {
            reason.contains("strip_interlayer")
                && reason.contains("interlayer_exchange")
                && reason.contains("requires runtime support")
                && reason.contains("must not silently drop authored coupling intent")
        }),
        "unexpected planner errors: {:?}",
        err.reasons
    );
}

#[test]
fn fdm_legacy_magnetoelastic_lowers_prescribed_strain_and_cubic_coupling() {
    let mut problem = fem_shared_domain_ir_for_magnetoelastic();
    problem.backend_policy.requested_backend = BackendTarget::Fdm;
    // The common strip is 6 nm thick; use a commensurate FDM grid.
    let hints = problem.backend_policy.discretization_hints.as_mut().unwrap();
    hints.fdm.as_mut().unwrap().cell[2] = 2e-9;

    problem.study.sampling_mut().outputs.clear();
    let plan = plan(&problem).expect("FDM supports legacy prescribed strain");
    let BackendPlanIR::Fdm(fdm) = plan.backend_plan else {
        panic!("expected a single-domain FDM plan");
    };
    assert_eq!(fdm.mel_b1, Some(1.1e6));
    assert_eq!(fdm.mel_b2, Some(-2.2e6));
    assert_eq!(
        fdm.mel_uniform_strain,
        Some([1.0e-4, 2.0e-4, 0.0, 3.0e-5, 0.0, 0.0])
    );
    assert!(fdm.elastodynamics.is_none());
}

#[test]
fn imported_geometry_without_grid_asset_is_rejected() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.geometry.entries = vec![GeometryEntryIR::ImportedGeometry {
        name: "mesh".to_string(),
        source: "sample.step".to_string(),
        format: "step".to_string(),
        scale: fullmag_ir::ImportedGeometryScaleIR::Uniform(1.0),
    }];
    ir.regions[0].geometry = "mesh".to_string();

    let err = plan(&ir).expect_err("imported geometry should be rejected");
    assert!(err
        .reasons
        .iter()
        .any(|r| r.contains("requires a precomputed FDM grid asset")));
}

#[test]
fn imported_geometry_with_grid_asset_plans_successfully() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.geometry.entries = vec![GeometryEntryIR::ImportedGeometry {
        name: "mesh".to_string(),
        source: "sample.stl".to_string(),
        format: "stl".to_string(),
        scale: fullmag_ir::ImportedGeometryScaleIR::Uniform(1.0),
    }];
    ir.regions[0].geometry = "mesh".to_string();
    ir.geometry_assets = Some(fullmag_ir::GeometryAssetsIR {
        fdm_grid_assets: vec![fullmag_ir::FdmGridAssetIR {
            geometry_name: "mesh".to_string(),
            cells: [4, 2, 1],
            cell_size: [2e-9, 2e-9, 2e-9],
            origin: [-4e-9, -2e-9, -1e-9],
            active_mask: vec![true, true, true, true, false, false, false, false],
        }],
        fem_mesh_assets: vec![],
        fem_domain_mesh_asset: None,
    });

    let plan = plan(&ir).expect("imported geometry with grid asset should plan");
    match plan.backend_plan {
        BackendPlanIR::Fdm(fdm) => {
            assert_eq!(fdm.grid.cells, [4, 2, 1]);
            assert_eq!(fdm.active_mask.unwrap().len(), 8);
        }
        _ => panic!("expected FDM plan"),
    }
}

fn fem_shared_domain_ir_for_magnetoelastic() -> ProblemIR {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fem;
    ir.backend_policy.discretization_hints = Some(fullmag_ir::DiscretizationHintsIR {
        fdm: Some(fullmag_ir::FdmHintsIR {
            cell: [2e-9, 2e-9, 5e-9],
            default_cell: None,
            per_magnet: None,
            demag: None,
            boundary_correction: None,
            boundary_phi_floor: None,
            boundary_delta_min: None,
            projection_policy: None,
        }),
        fem: Some(fullmag_ir::FemHintsIR {
            gpu_bb_preconditioner: None,
            order: 1,
            hmax: 2e-9,
            mesh: None,
            demag_solver_policy: None,
        }),
        hybrid: None,
    });
    ir.geometry_assets = Some(fullmag_ir::GeometryAssetsIR {
        fdm_grid_assets: vec![],
        fem_mesh_assets: vec![],
        fem_domain_mesh_asset: Some(fullmag_ir::FemDomainMeshAssetIR {
            mesh_source: None,
            mesh: Some(fullmag_ir::MeshIR {
                mesh_name: "strip".to_string(),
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
                facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![[0, 1, 2], [4, 5, 6]]),
                boundary_markers: vec![1, 99],
                periodic_boundary_pairs: Vec::new(),
                periodic_node_pairs: Vec::new(),
                per_domain_quality: std::collections::HashMap::new(),
            }),
            region_markers: vec![fullmag_ir::FemDomainRegionMarkerIR {
                geometry_name: "strip".to_string(),
                marker: 1,
            }],
            object_region_markers: Vec::new(),
            build_report: None,
        }),
    });
    ir.elastic_materials = vec![fullmag_ir::ElasticMaterialIR {
        name: "elastic".to_string(),
        c11: 2.0e11,
        c12: 1.2e11,
        c44: 8.0e10,
        density: 8700.0,
        mechanical_damping: None,
    }];
    ir.elastic_bodies = vec![fullmag_ir::ElasticBodyIR {
        name: "solid".to_string(),
        geometry: "strip".to_string(),
        elastic_material: "elastic".to_string(),
    }];
    ir.magnetostriction_laws = vec![fullmag_ir::MagnetostrictionLawIR::Cubic {
        name: "cubic".to_string(),
        b1: 1.1e6,
        b2: -2.2e6,
    }];
    ir.mechanical_loads = vec![fullmag_ir::MechanicalLoadIR::PrescribedStrain {
        strain: [1.0e-4, 2.0e-4, 0.0, 3.0e-5, 0.0, 0.0],
    }];
    ir.energy_terms = vec![fullmag_ir::EnergyTermIR::Magnetoelastic {
        magnet: "strip".to_string(),
        body: "solid".to_string(),
        law: "cubic".to_string(),
    }];
    ir.study = fullmag_ir::StudyIR::TimeEvolution {
        dynamics: fullmag_ir::DynamicsIR::Llg {
            gyromagnetic_ratio: 2.211e5,
            integrator: "heun".to_string(),
            fixed_timestep: Some(1e-13),
            adaptive_timestep: None,
            field_refresh: None,
            mechanics: Some(fullmag_ir::MechanicsIR::PrescribedStrain),
        },
        sampling: fullmag_ir::SamplingIR {
            table_autosave: None,
            stage_autosave: None,
            outputs: vec![
                fullmag_ir::OutputIR::Field {
                    name: "H_mel".to_string(),
                    every_seconds: 1e-12,
                },
                fullmag_ir::OutputIR::Scalar {
                    name: "E_mel".to_string(),
                    every_seconds: 1e-12,
                },
            ],
        },
        mechanics: None,
    };
    ir
}

#[test]
fn explicit_stage_mechanics_none_disables_v1_and_v2_then_the_next_stage_can_couple() {
    use fullmag_ir::{AnisotropyReferenceIR, MechanicalDampingIR, MechanicsIR,
        ObjectElasticityModuleIR, ObjectMagnetoelasticModuleIR, StiffnessTensorIR};

    for backend in [BackendTarget::Fdm, BackendTarget::Fem] {
        for modules in [false, true] {
            let mut problem = fem_shared_domain_ir_for_magnetoelastic();
            problem.backend_policy.requested_backend = backend;
            // The common strip is 6 nm thick. Use an exactly commensurate FDM grid.
            if backend == BackendTarget::Fdm {
                let hints = problem.backend_policy.discretization_hints.as_mut().unwrap();
                hints.fdm.as_mut().unwrap().cell[2] = 2e-9;
            }
            if modules {
                problem.energy_terms = vec![fullmag_ir::EnergyTermIR::Exchange];
                problem.elastic_bodies.clear();
                problem.elastic_materials.clear();
                problem.elasticity_modules.push(ObjectElasticityModuleIR {
                    id: "film:elastic".into(), object_id: "strip".into(), density_kg_m3: 8700.0,
                    stiffness: StiffnessTensorIR::Cubic { c11_pa: 2e11, c12_pa: 1.2e11, c44_pa: 8e10 },
                    damping: MechanicalDampingIR::None, crystal_rotation_so3: None,
                    absorbing_boundary: None, thermal_bath_enabled: false,
                    kinematics: fullmag_ir::ElasticKinematicsIR::SmallStrain,
                    constitutive_model: fullmag_ir::FiniteStrainConstitutiveModelIR::SaintVenantKirchhoff,
                });
                problem.magnetoelastic_modules.push(ObjectMagnetoelasticModuleIR {
                    id: "film:mel".into(), object_id: "strip".into(), law: problem.magnetostriction_laws.remove(0),
                    include_lattice_rotation: false, include_shape_rotation: false, include_barnett_gyromagnetic: false,
                    anisotropy_reference: AnisotropyReferenceIR::Clamped,
                    shape_normal: [0.0, 0.0, 1.0],
                });
            }
            for (stage, requested) in [(0, MechanicsIR::Disabled), (1, MechanicsIR::PrescribedStrain)] {
                let fullmag_ir::StudyIR::TimeEvolution { dynamics, mechanics, sampling, .. } = &mut problem.study else { unreachable!() };
                if let fullmag_ir::DynamicsIR::Llg { mechanics: legacy, .. } = dynamics {
                    *legacy = None;
                }
                *mechanics = Some(requested);
                sampling.outputs.clear();
                match plan(&problem).expect("stage should plan").backend_plan {
                    BackendPlanIR::Fdm(p) => {
                        assert_eq!(p.elastodynamics.is_some(), stage==1 && modules);
                        assert_eq!(p.mel_uniform_strain.is_some() && p.mel_b1.is_some(), stage==1 && !modules);
                    }
                    BackendPlanIR::Fem(p) => {
                        assert_eq!(p.mechanics.is_some(), stage==1);
                        assert_eq!(p.magnetoelastic.is_some(), stage==1);
                    }
                    _ => panic!("expected a single-domain FDM or FEM plan"),
                }
                // Mode 1 has a sample-density producer on the v2 FDM lanes.
                problem.study.sampling_mut().outputs = vec![
                    OutputIR::Field { name: "eden_mel".into(), every_seconds: 1e-12 },
                    OutputIR::Snapshot { field: "eden_mel".into(), component: "3D".into(), every_seconds: 1e-12, layer: None },
                ];
                let expected = stage == 1 && modules && backend == BackendTarget::Fdm;
                let result = plan(&problem);
                assert_eq!(result.is_ok(), expected, "eden_mel: {backend:?}, stage={stage}, v2={modules}: {:?}", result.err());
                if expected {
                    let mut coupled = problem.clone();
                    let fullmag_ir::StudyIR::TimeEvolution { mechanics, .. } = &mut coupled.study else { unreachable!() };
                    *mechanics = Some(MechanicsIR::Elastodynamics { mechanical_dt: Some(1e-14) });
                    // The preceding one-way stage prescribes strain. A displacement
                    // solve must not silently discard its load during the switch.
                    let err = plan(&coupled).unwrap_err();
                    assert!(err.reasons.join(" ").contains("mechanical_loads[0]"));
                    coupled.mechanical_loads.clear();
                    for (component, layer) in [("x", None), ("3D", Some("strip".into()))] {
                        let output = OutputIR::Snapshot {
                            field: "eden_mel".into(), component: component.into(), every_seconds: 1e-12, layer,
                        };
                        problem.study.sampling_mut().outputs = vec![output.clone()];
                        coupled.study.sampling_mut().outputs = vec![output];
                        assert!(plan(&problem).unwrap_err().reasons.iter().any(|r| r.contains("full scalar field")));
                        plan(&coupled).expect("preserve bidirectional snapshot admission");
                    }
                }
            }
        }
    }
}

#[test]
fn explicit_none_is_valid_without_elasticity_and_skips_multilayer_mechanics() {
    let mut problem = stacked_two_body_multilayer_problem();
    let fullmag_ir::StudyIR::TimeEvolution { mechanics, .. } = &mut problem.study else { unreachable!() };
    *mechanics = Some(serde_json::from_str(r#"{"kind":"none"}"#).unwrap());
    let BackendPlanIR::FdmMultilayer(first) = plan(&problem).unwrap().backend_plan else { panic!("expected multilayer") };
    assert!(first.elastodynamics.is_none());
    let row: fullmag_ir::ObjectElasticityModuleIR = serde_json::from_value(serde_json::json!({
        "id":"free:elastic", "object_id":"free", "density_kg_m3":8000., "thermal_bath_enabled":true,
        "stiffness":{"symmetry":"cubic", "c11_pa":200e9,"c12_pa":100e9,"c44_pa":80e9}
    })).unwrap();
    problem.elasticity_modules.push(row);
    assert!(!crate::mechanics::problem_has_elastic_thermal_bath(&problem));
    let BackendPlanIR::FdmMultilayer(second) = plan(&problem).unwrap().backend_plan else { panic!("expected multilayer") };
    assert!(second.elastodynamics.is_none());
}

#[test]
fn magnetoelastic_uniform_loads_require_a_compatible_solver() {
    use fullmag_ir::MechanicalLoadIR::{BodyForce, PrescribedStrain, PrescribedStress};
    let strain = PrescribedStrain { strain: [1.0e-5; 6] };
    let stress = PrescribedStress { stress: [1.0e6; 6] };
    let force = BodyForce { f: [1.0e7, 0.0, 0.0] };
    let mut ir = fem_shared_domain_ir_for_magnetoelastic();
    ir.mechanical_loads.push(stress.clone());
    let err = plan(&ir).unwrap_err();
    assert!(err.reasons.join(" ").contains("mechanical_loads[1]"));
    ir.energy_terms.clear();
    let err = crate::mechanics::validate_legacy_loads(&ir).unwrap_err();
    assert!(err.reasons.join(" ").contains("active mechanical model"));

    for backend in [BackendTarget::Fdm, BackendTarget::Fem] {
        let validate = |loads: &[fullmag_ir::MechanicalLoadIR], prescribed| {
            crate::mechanics::validate_module_loads(loads, prescribed, backend)
        };
        assert!(validate(&[stress.clone(), force.clone()], false).is_ok());
        assert!(validate(std::slice::from_ref(&strain), false).is_err());
        assert!(validate(std::slice::from_ref(&force), true).is_err());
        assert!(validate(std::slice::from_ref(&strain), true).is_ok());
        assert_eq!(
            validate(&[strain.clone(), stress.clone()], true).is_ok(),
            backend == BackendTarget::Fdm,
        );
        assert_eq!(validate(&[], true).is_ok(), backend == BackendTarget::Fdm);
    }
}

#[test]
fn fem_prescribed_strain_magnetoelastic_lowers_to_native_plan() {
    let ir = fem_shared_domain_ir_for_magnetoelastic();

    let planned = plan(&ir).expect("prescribed-strain FEM magnetoelastic should plan");
    let BackendPlanIR::Fem(fem) = planned.backend_plan else {
        panic!("expected FEM plan");
    };
    let mel = fem
        .magnetoelastic
        .expect("FemPlanIR should carry prescribed-strain magnetoelastic");
    assert_eq!(mel.b1, 1.1e6);
    assert_eq!(mel.b2, -2.2e6);
    assert_eq!(
        mel.prescribed_strain,
        Some([1.0e-4, 2.0e-4, 0.0, 3.0e-5, 0.0, 0.0])
    );
}

#[test]
fn fem_prescribed_strain_magnetoelastic_serializes_mechanics_contract() {
    let ir = fem_shared_domain_ir_for_magnetoelastic();

    let planned = plan(&ir).expect("prescribed-strain FEM magnetoelastic should plan");
    let BackendPlanIR::Fem(fem) = planned.backend_plan else {
        panic!("expected FEM plan");
    };
    let value = serde_json::to_value(&fem).expect("FemPlanIR should serialize");
    let mechanics = value
        .get("mechanics")
        .expect("FemPlanIR should carry a mechanics contract");

    assert_eq!(mechanics["mode"], "prescribed_strain");
    assert_eq!(mechanics["body"]["name"], "solid");
    assert_eq!(mechanics["elastic_material"]["name"], "elastic");
    assert_eq!(mechanics["magnetostriction_law"]["name"], "cubic");
    assert_eq!(
        mechanics["loads"],
        serde_json::json!([
            {
                "kind": "prescribed_strain",
                "strain": [1.0e-4, 2.0e-4, 0.0, 3.0e-5, 0.0, 0.0]
            }
        ])
    );
}

#[test]
fn fem_quasistatic_magnetoelastic_is_explicitly_rejected_until_mechanics_solver_exists() {
    let mut ir = fem_shared_domain_ir_for_magnetoelastic();
    ir.study = fullmag_ir::StudyIR::TimeEvolution {
        dynamics: fullmag_ir::DynamicsIR::Llg {
            gyromagnetic_ratio: 2.211e5,
            integrator: "heun".to_string(),
            fixed_timestep: Some(1e-13),
            adaptive_timestep: None,
            field_refresh: None,
            mechanics: Some(fullmag_ir::MechanicsIR::QuasistaticElasticity {
                max_picard_iterations: 2,
                picard_tolerance: 1e-6,
            }),
        },
        sampling: fullmag_ir::SamplingIR {
            table_autosave: None,
            stage_autosave: None,
            outputs: vec![fullmag_ir::OutputIR::Field {
                name: "H_mel".to_string(),
                every_seconds: 1e-12,
            }],
        },
        mechanics: None,
    };

    let err = plan(&ir).expect_err("quasistatic mechanics has no executable FEM solver yet");
    assert!(err
        .reasons
        .iter()
        .any(|reason| reason.contains("quasistatic magnetoelasticity is not executable yet")));
}

#[test]
fn fem_elastodynamic_magnetoelastic_is_explicitly_rejected_until_mechanics_solver_exists() {
    let mut ir = fem_shared_domain_ir_for_magnetoelastic();
    ir.study = fullmag_ir::StudyIR::TimeEvolution {
        dynamics: fullmag_ir::DynamicsIR::Llg {
            gyromagnetic_ratio: 2.211e5,
            integrator: "heun".to_string(),
            fixed_timestep: Some(1e-13),
            adaptive_timestep: None,
            field_refresh: None,
            mechanics: Some(fullmag_ir::MechanicsIR::Elastodynamics {
                mechanical_dt: Some(1e-13),
            }),
        },
        sampling: fullmag_ir::SamplingIR {
            table_autosave: None,
            stage_autosave: None,
            outputs: vec![fullmag_ir::OutputIR::Field {
                name: "H_mel".to_string(),
                every_seconds: 1e-12,
            }],
        },
        mechanics: None,
    };

    let err = plan(&ir).expect_err("elastodynamic mechanics has no executable FEM solver yet");
    assert!(err
        .reasons
        .iter()
        .any(|reason| reason.contains("elastodynamic magnetoelasticity is not executable yet")));
}

#[test]
fn fem_mechanics_observables_are_rejected_until_mechanics_solver_exists() {
    let mut ir = fem_shared_domain_ir_for_magnetoelastic();
    ir.study = fullmag_ir::StudyIR::TimeEvolution {
        dynamics: fullmag_ir::DynamicsIR::Llg {
            gyromagnetic_ratio: 2.211e5,
            integrator: "heun".to_string(),
            fixed_timestep: Some(1e-13),
            adaptive_timestep: None,
            field_refresh: None,
            mechanics: Some(fullmag_ir::MechanicsIR::PrescribedStrain),
        },
        sampling: fullmag_ir::SamplingIR {
            table_autosave: None,
            stage_autosave: None,
            outputs: vec![
                fullmag_ir::OutputIR::Field {
                    name: "u".to_string(),
                    every_seconds: 1e-12,
                },
                fullmag_ir::OutputIR::Scalar {
                    name: "E_el".to_string(),
                    every_seconds: 1e-12,
                },
            ],
        },
        mechanics: None,
    };

    let err = plan(&ir).expect_err("mechanics observables need an executable mechanics solver");
    assert!(err.reasons.iter().any(|reason| {
        reason.contains("field output 'u' requires the quasistatic/elastodynamic mechanics solver")
    }));
    assert!(err.reasons.iter().any(|reason| {
        reason.contains(
            "scalar output 'E_el' requires the quasistatic/elastodynamic mechanics solver",
        )
    }));
}

#[test]
fn fem_backend_with_mesh_asset_plans_successfully() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fem;
    ir.air_box_policy = Some(fullmag_ir::AirBoxPolicyIR {
        boundary_marker: Some(99),
        ..Default::default()
    });
    ir.backend_policy.discretization_hints = Some(fullmag_ir::DiscretizationHintsIR {
        fdm: Some(fullmag_ir::FdmHintsIR {
            cell: [2e-9, 2e-9, 5e-9],
            default_cell: None,
            per_magnet: None,
            demag: None,
            boundary_correction: None,
            boundary_phi_floor: None,
            boundary_delta_min: None,
            projection_policy: None,
        }),
        fem: Some(fullmag_ir::FemHintsIR {
            gpu_bb_preconditioner: None,
            order: 1,
            hmax: 2e-9,
            mesh: None,
            demag_solver_policy: None,
        }),
        hybrid: None,
    });
    ir.geometry_assets = Some(fullmag_ir::GeometryAssetsIR {
        fdm_grid_assets: vec![],
        fem_mesh_assets: vec![],
        fem_domain_mesh_asset: Some(fullmag_ir::FemDomainMeshAssetIR {
            mesh_source: None,
            mesh: Some(fullmag_ir::MeshIR {
                mesh_name: "strip".to_string(),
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
                facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![[0, 1, 2], [4, 5, 6]]),
                boundary_markers: vec![1, 99],
                periodic_boundary_pairs: Vec::new(),
                periodic_node_pairs: Vec::new(),
                per_domain_quality: std::collections::HashMap::new(),
            }),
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
        fullmag_ir::EnergyTermIR::InterfacialDmi {
            d: 3.0e-3,
            interface_normal: Some([0.0, 0.0, 2.0]),
            interface_normal_field: None,
        },
    ];

    let plan = plan(&ir).expect("FEM mesh asset should produce a FemPlanIR");
    match plan.backend_plan {
        BackendPlanIR::Fem(fem) => {
            assert_eq!(fem.mesh.mesh_name, "strip");
            assert_eq!(fem.material.name, "Py");
            assert_eq!(fem.initial_magnetization.len(), 8);
            assert!(fem.enable_exchange);
            assert!(!fem.enable_demag);
            let magnetic_part = fem
                .mesh_parts
                .iter()
                .find(|part| part.role == fullmag_ir::FemMeshPartRole::MagneticObject)
                .expect("shared-domain mesh should include the magnetic object part");
            assert_eq!(magnetic_part.material_id.as_deref(), Some("Py"));
            assert_eq!(fem.interfacial_dmi, Some(3.0e-3));
            let normal = fem
                .dmi_interface_normal
                .expect("planner should propagate normalized iDMI interface_normal");
            assert!(normal[0].abs() <= 1e-12);
            assert!(normal[1].abs() <= 1e-12);
            assert!((normal[2] - 1.0).abs() <= 1e-12);
        }
        _ => panic!("expected FEM plan"),
    }
}

#[test]
fn fem_static_time_domain_plans_exchange_only_periodic_mesh_pairs() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fem;
    ir.backend_policy.discretization_hints = Some(fullmag_ir::DiscretizationHintsIR {
        fdm: Some(fullmag_ir::FdmHintsIR {
            cell: [2e-9, 2e-9, 5e-9],
            default_cell: None,
            per_magnet: None,
            demag: None,
            boundary_correction: None,
            boundary_phi_floor: None,
            boundary_delta_min: None,
            projection_policy: None,
        }),
        fem: Some(fullmag_ir::FemHintsIR {
            gpu_bb_preconditioner: None,
            order: 1,
            hmax: 2e-9,
            mesh: None,
            demag_solver_policy: None,
        }),
        hybrid: None,
    });
    ir.geometry_assets = Some(fullmag_ir::GeometryAssetsIR {
        fdm_grid_assets: vec![],
        fem_mesh_assets: vec![],
        fem_domain_mesh_asset: Some(fullmag_ir::FemDomainMeshAssetIR {
            mesh_source: None,
            mesh: Some(fullmag_ir::MeshIR {
                mesh_name: "periodic_strip".to_string(),
                nodes: vec![
                    [0.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0],
                    [0.0, 0.0, 1.0],
                    [1.0, 0.0, 0.0],
                    [1.0, 1.0, 0.0],
                    [1.0, 0.0, 1.0],
                    [-2.0, -2.0, -2.0],
                    [2.0, -2.0, -2.0],
                    [-2.0, 2.0, -2.0],
                    [-2.0, -2.0, 2.0],
                ],
                cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![
                    [0, 1, 2, 3],
                    [3, 5, 4, 0],
                    [6, 7, 8, 9],
                ]),
                element_markers: vec![1, 1, 0],
                facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![[0, 1, 2], [3, 5, 4]]),
                boundary_markers: vec![10, 11],
                periodic_boundary_pairs: vec![fullmag_ir::MeshPeriodicBoundaryPairIR {
                    pair_id: "x_periodic".to_string(),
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
                periodic_node_pairs: vec![
                    fullmag_ir::MeshPeriodicNodePairIR {
                        pair_id: "x_periodic".to_string(),
                        node_a: 0,
                        node_b: 3,
                    },
                    fullmag_ir::MeshPeriodicNodePairIR {
                        pair_id: "x_periodic".to_string(),
                        node_a: 1,
                        node_b: 4,
                    },
                    fullmag_ir::MeshPeriodicNodePairIR {
                        pair_id: "x_periodic".to_string(),
                        node_a: 2,
                        node_b: 5,
                    },
                ],
                per_domain_quality: std::collections::HashMap::new(),
            }),
            region_markers: vec![fullmag_ir::FemDomainRegionMarkerIR {
                geometry_name: "strip".to_string(),
                marker: 1,
            }],
            object_region_markers: Vec::new(),
            build_report: None,
        }),
    });
    if let Some(mesh) = ir
        .geometry_assets
        .as_mut()
        .and_then(|assets| assets.fem_domain_mesh_asset.as_mut())
        .and_then(|asset| asset.mesh.as_mut())
    {
        complete_test_airbox_boundaries(mesh);
    }
    ir.energy_terms = vec![fullmag_ir::EnergyTermIR::Exchange];

    let err = plan(&ir)
        .expect_err("periodic FEM mesh pairs must not enable static PBC without ProblemIR.pbc");
    assert!(
        err.reasons.iter().any(|reason| {
            reason.contains("mesh.periodic_node_pairs require ProblemIR.pbc")
                && reason.contains("physical PBC intent")
        }),
        "unexpected missing-ProblemIR.pbc rejection reasons: {:?}",
        err.reasons
    );

    ir.pbc = Some(fullmag_ir::FdmPeriodicityIR {
        axes: [
            fullmag_ir::AxisBoundary::Periodic,
            fullmag_ir::AxisBoundary::Open,
            fullmag_ir::AxisBoundary::Open,
        ],
        demag: fullmag_ir::FdmDemagPeriodicityIR::Open,
        image_counts: None,
    });

    let planned = plan(&ir).expect("exchange-only FEM static PBC should plan");
    match planned.backend_plan {
        BackendPlanIR::Fem(fem) => {
            assert_eq!(fem.mesh.mesh_name, "periodic_strip");
            assert_eq!(fem.mesh.periodic_node_pairs.len(), 3);
            assert!(fem.enable_exchange);
            assert!(!fem.enable_demag);
        }
        other => panic!("expected FEM plan, got {:?}", other),
    }

    for d in [0.0_f64, -0.0_f64] {
        let mut zero_dmi = ir.clone();
        zero_dmi.energy_terms = vec![EnergyTermIR::RotatedInterfacialDmi { d, object_ids: None }];
        zero_dmi.study.sampling_mut().outputs = vec![OutputIR::Field {
            name: "m".to_string(),
            every_seconds: 1e-12,
        }];
        let planned = plan(&zero_dmi)
            .expect("zero rotated DMI must not require Exchange or periodic residual support");
        let BackendPlanIR::Fem(fem) = planned.backend_plan else {
            panic!("expected FEM plan");
        };
        assert!(!fem.enable_exchange);
        assert_eq!(fem.mesh.periodic_node_pairs.len(), 3);
        assert_eq!(fem.rotated_interfacial_dmi.unwrap().to_bits(), d.to_bits());
    }

    let mut z_pbc_with_x_mesh = ir.clone();
    z_pbc_with_x_mesh.pbc = Some(fullmag_ir::FdmPeriodicityIR {
        axes: [
            fullmag_ir::AxisBoundary::Open,
            fullmag_ir::AxisBoundary::Open,
            fullmag_ir::AxisBoundary::Periodic,
        ],
        demag: fullmag_ir::FdmDemagPeriodicityIR::Open,
        image_counts: None,
    });
    let err = plan(&z_pbc_with_x_mesh).expect_err(
        "FEM static PBC must reject meshes whose periodic axes do not match ProblemIR.pbc",
    );
    assert!(
        err.reasons.iter().any(|reason| {
            reason.contains("mesh periodic axes")
                && reason.contains("ProblemIR.pbc axes")
                && reason.contains("z")
        }),
        "unexpected z-PBC axis mismatch rejection reasons: {:?}",
        err.reasons
    );

    let mut demag_ir = ir.clone();
    demag_ir.energy_terms = vec![
        fullmag_ir::EnergyTermIR::Exchange,
        fullmag_ir::EnergyTermIR::Demag {
            realization: fullmag_ir::RequestedFemDemagIR::default(),
        },
    ];
    let sampling = match &mut demag_ir.study {
        fullmag_ir::StudyIR::FieldOnly { .. } => panic!("magnetic fixture cannot use FieldOnly"),
        fullmag_ir::StudyIR::TimeEvolution { sampling, .. }
        | fullmag_ir::StudyIR::Relaxation { sampling, .. }
        | fullmag_ir::StudyIR::Eigenmodes { sampling, .. }
        | fullmag_ir::StudyIR::FrequencyResponse { sampling, .. }
        | fullmag_ir::StudyIR::Hysteresis { sampling, .. }
        | fullmag_ir::StudyIR::IvSweep { sampling, .. }
        | fullmag_ir::StudyIR::BiasCurrentSweep { sampling, .. }
        | fullmag_ir::StudyIR::RfFrequencySweep { sampling, .. }
        | fullmag_ir::StudyIR::NonlinearDispersion { sampling, .. }
        | fullmag_ir::StudyIR::FloquetStability { sampling, .. }
        | fullmag_ir::StudyIR::DispersiveNep { sampling, .. }
        | fullmag_ir::StudyIR::AntennaFieldSolve { sampling, .. } => sampling,
    };
    sampling.outputs.push(fullmag_ir::OutputIR::Field {
        name: "demag_phi".to_string(),
        every_seconds: 1.0e-13,
    });
    let err = plan(&demag_ir)
        .expect_err("periodic FEM static demag must require explicit periodic-airbox PBC");
    assert!(
        err.reasons
            .iter()
            .any(|reason| { reason.contains("ProblemIR.pbc.demag='periodic_airbox_k0'") }),
        "unexpected non-explicit demag PBC rejection reasons: {:?}",
        err.reasons
    );
    demag_ir
        .pbc
        .as_mut()
        .expect("demag fixture should carry PBC intent")
        .demag = fullmag_ir::FdmDemagPeriodicityIR::PeriodicAirboxK0;
    let demag_planned =
        plan(&demag_ir).expect("periodic FEM static demag with periodic-airbox PBC should plan");
    assert!(
        demag_planned.provenance.notes.iter().any(|note| note
            .contains("periodic mesh certificate: schema=periodic_mesh_certificate.v6")
            && note.contains("topology=sha256:")
            && note.contains("magnetic_classes=3")
            && note.contains("scalar_classes=3")),
        "periodic certificate identity was not preserved in planner provenance: {:?}",
        demag_planned.provenance.notes
    );
    match &demag_planned.backend_plan {
        BackendPlanIR::Fem(fem) => {
            assert!(fem.enable_demag);
            assert_eq!(fem.mesh.periodic_node_pairs.len(), 3);
            assert!(fem.air_box_config.is_some());
        }
        other => panic!("expected FEM plan, got {:?}", other),
    }

    let mut z_demag_ir = demag_ir.clone();
    z_demag_ir.pbc = Some(fullmag_ir::FdmPeriodicityIR {
        axes: [
            fullmag_ir::AxisBoundary::Open,
            fullmag_ir::AxisBoundary::Open,
            fullmag_ir::AxisBoundary::Periodic,
        ],
        demag: fullmag_ir::FdmDemagPeriodicityIR::PeriodicAirboxK0,
        image_counts: None,
    });
    let mesh = z_demag_ir
        .geometry_assets
        .as_mut()
        .and_then(|assets| assets.fem_domain_mesh_asset.as_mut())
        .and_then(|asset| asset.mesh.as_mut())
        .expect("test problem should carry an inline FEM domain mesh");
    for point in &mut mesh.nodes {
        *point = [point[2], point[1], point[0]];
    }
    let mut elements = mesh.require_tet4_elements().unwrap();
    for element in &mut elements {
        element.swap(1, 2);
    }
    mesh.set_tet4_cells(elements);
    mesh.periodic_boundary_pairs = vec![fullmag_ir::MeshPeriodicBoundaryPairIR {
        pair_id: "z_periodic".to_string(),
        source_marker: None,
        destination_marker: None,
        marker_a: 10,
        marker_b: 11,
        translation: Some([0.0, 0.0, 1.0]),
        tolerance: Some(1e-12),
        axis_hint: Some("z".to_string()),
        orientation: None,
        pairing_policy: None,
    }];
    mesh.periodic_node_pairs = vec![
        fullmag_ir::MeshPeriodicNodePairIR {
            pair_id: "z_periodic".to_string(),
            node_a: 0,
            node_b: 3,
        },
        fullmag_ir::MeshPeriodicNodePairIR {
            pair_id: "z_periodic".to_string(),
            node_a: 1,
            node_b: 4,
        },
        fullmag_ir::MeshPeriodicNodePairIR {
            pair_id: "z_periodic".to_string(),
            node_a: 2,
            node_b: 5,
        },
    ];
    let z_demag_planned =
        plan(&z_demag_ir).expect("single-axis z FEM demag PBC with open x/y airbox should plan");
    match z_demag_planned.backend_plan {
        BackendPlanIR::Fem(fem) => {
            assert!(fem.enable_demag);
            assert_eq!(fem.mesh.periodic_boundary_pairs.len(), 1);
            assert_eq!(fem.mesh.periodic_boundary_pairs[0].pair_id, "z_periodic");
            assert!(fem.air_box_config.is_some());
        }
        other => panic!("expected FEM plan, got {:?}", other),
    }

    let mut missing_boundary_pairs = demag_ir.clone();
    missing_boundary_pairs
        .geometry_assets
        .as_mut()
        .and_then(|assets| assets.fem_domain_mesh_asset.as_mut())
        .and_then(|asset| asset.mesh.as_mut())
        .expect("test problem should carry an inline FEM domain mesh")
        .periodic_boundary_pairs
        .clear();
    let err = plan(&missing_boundary_pairs)
        .expect_err("periodic FEM demag without boundary-pair metadata should reject");
    assert!(
        err.reasons.iter().any(|reason| {
            reason.contains("mesh.periodic_boundary_pairs")
                || reason.contains("references unknown pair_id 'x_periodic'")
        }),
        "unexpected missing-boundary-pairs rejection reasons: {:?}",
        err.reasons
    );

    let mut missing_air = demag_ir.clone();
    let mesh = missing_air
        .geometry_assets
        .as_mut()
        .and_then(|assets| assets.fem_domain_mesh_asset.as_mut())
        .and_then(|asset| asset.mesh.as_mut())
        .expect("test problem should carry an inline FEM domain mesh");
    mesh.element_markers = vec![1; mesh.cell_count()];
    let err = plan(&missing_air).expect_err("periodic FEM demag without air should reject");
    assert!(
        err.reasons.iter().any(|reason| {
            reason.contains("Shared-domain FEM") && reason.contains("no air region")
        }),
        "unexpected missing-air rejection reasons: {:?}",
        err.reasons
    );

    let mut fully_periodic = demag_ir.clone();
    let mesh = fully_periodic
        .geometry_assets
        .as_mut()
        .and_then(|assets| assets.fem_domain_mesh_asset.as_mut())
        .and_then(|asset| asset.mesh.as_mut())
        .expect("test problem should carry an inline FEM domain mesh");
    fully_periodic.pbc = Some(fullmag_ir::FdmPeriodicityIR {
        axes: [
            fullmag_ir::AxisBoundary::Periodic,
            fullmag_ir::AxisBoundary::Periodic,
            fullmag_ir::AxisBoundary::Periodic,
        ],
        demag: fullmag_ir::FdmDemagPeriodicityIR::PeriodicAirboxK0,
        image_counts: None,
    });
    mesh.periodic_boundary_pairs.extend([
        fullmag_ir::MeshPeriodicBoundaryPairIR {
            pair_id: "y_periodic".to_string(),
            source_marker: None,
            destination_marker: None,
            marker_a: 12,
            marker_b: 13,
            translation: Some([0.0, 1.0, 0.0]),
            tolerance: Some(1e-12),
            axis_hint: Some("y".to_string()),
            orientation: None,
            pairing_policy: None,
        },
        fullmag_ir::MeshPeriodicBoundaryPairIR {
            pair_id: "z_periodic".to_string(),
            source_marker: None,
            destination_marker: None,
            marker_a: 14,
            marker_b: 15,
            translation: Some([0.0, 0.0, 1.0]),
            tolerance: Some(1e-12),
            axis_hint: Some("z".to_string()),
            orientation: None,
            pairing_policy: None,
        },
    ]);
    let err = plan(&fully_periodic).expect_err("fully periodic 3D FEM demag should reject");
    assert!(
        err.reasons.iter().any(|reason| {
            reason.contains("fully periodic 3D FEM demag")
                && reason.contains("at least one open axis")
        }),
        "unexpected fully-periodic rejection reasons: {:?}",
        err.reasons
    );
}

#[test]
fn fem_backend_interfacial_dmi_defaults_interface_normal_to_z_in_strict_mode() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fem;
    ir.backend_policy.discretization_hints = Some(fullmag_ir::DiscretizationHintsIR {
        fdm: Some(fullmag_ir::FdmHintsIR {
            cell: [2e-9, 2e-9, 5e-9],
            default_cell: None,
            per_magnet: None,
            demag: None,
            boundary_correction: None,
            boundary_phi_floor: None,
            boundary_delta_min: None,
            projection_policy: None,
        }),
        fem: Some(fullmag_ir::FemHintsIR {
            gpu_bb_preconditioner: None,
            order: 1,
            hmax: 2e-9,
            mesh: None,
            demag_solver_policy: None,
        }),
        hybrid: None,
    });
    ir.geometry_assets = Some(fullmag_ir::GeometryAssetsIR {
        fdm_grid_assets: vec![],
        fem_mesh_assets: vec![],
        fem_domain_mesh_asset: Some(fullmag_ir::FemDomainMeshAssetIR {
            mesh_source: None,
            mesh: Some(fullmag_ir::MeshIR {
                mesh_name: "strip".to_string(),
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
                facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![[0, 1, 2], [4, 5, 6]]),
                boundary_markers: vec![1, 99],
                periodic_boundary_pairs: Vec::new(),
                periodic_node_pairs: Vec::new(),
                per_domain_quality: std::collections::HashMap::new(),
            }),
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
        fullmag_ir::EnergyTermIR::InterfacialDmi {
            d: 3.0e-3,
            interface_normal: None,
            interface_normal_field: None,
        },
    ];

    let plan = plan(&ir).expect("strict FEM planning should default missing iDMI normal to +z");
    match plan.backend_plan {
        BackendPlanIR::Fem(fem) => {
            assert_eq!(fem.interfacial_dmi, Some(3.0e-3));
            assert_eq!(fem.dmi_interface_normal, Some([0.0, 0.0, 1.0]));
        }
        other => panic!("expected FEM plan, got {other:?}"),
    }
}

#[test]
fn fem_plan_serializes_mesh_parts() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fem;
    ir.backend_policy.discretization_hints = Some(fullmag_ir::DiscretizationHintsIR {
        fdm: Some(fullmag_ir::FdmHintsIR {
            cell: [2e-9, 2e-9, 5e-9],
            default_cell: None,
            per_magnet: None,
            demag: None,
            boundary_correction: None,
            boundary_phi_floor: None,
            boundary_delta_min: None,
            projection_policy: None,
        }),
        fem: Some(fullmag_ir::FemHintsIR {
            gpu_bb_preconditioner: None,
            order: 1,
            hmax: 2e-9,
            mesh: None,
            demag_solver_policy: None,
        }),
        hybrid: None,
    });
    ir.geometry_assets = Some(fullmag_ir::GeometryAssetsIR {
        fdm_grid_assets: vec![],
        fem_mesh_assets: vec![],
        fem_domain_mesh_asset: Some(fullmag_ir::FemDomainMeshAssetIR {
            mesh_source: None,
            mesh: Some(fullmag_ir::MeshIR {
                mesh_name: "strip".to_string(),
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
                facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![[0, 1, 2], [4, 5, 6]]),
                boundary_markers: vec![1, 99],
                periodic_boundary_pairs: Vec::new(),
                periodic_node_pairs: Vec::new(),
                per_domain_quality: std::collections::HashMap::new(),
            }),
            region_markers: vec![fullmag_ir::FemDomainRegionMarkerIR {
                geometry_name: "strip".to_string(),
                marker: 1,
            }],
            object_region_markers: Vec::new(),
            build_report: None,
        }),
    });

    let plan = plan(&ir).expect("FEM mesh asset should produce a FemPlanIR");
    let json =
        serde_json::to_value(&plan).expect("execution plan with mesh_parts should serialize");
    let mesh_parts = json
        .get("backend_plan")
        .and_then(|value| value.get("mesh_parts"))
        .and_then(serde_json::Value::as_array)
        .expect("FemPlanIR JSON should include mesh_parts");
    assert!(!mesh_parts.is_empty());
}

fn certified_airbox_test_mesh(outer_marker: u32) -> fullmag_ir::MeshIR {
    fullmag_ir::MeshIR {
        mesh_name: "strip".to_string(),
        nodes: vec![
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
            [1.0, 0.0, 1.0],
        ],
        cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3], [1, 2, 3, 4]]),
        element_markers: vec![1, 0],
        facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![
            [0, 1, 2],
            [0, 1, 3],
            [0, 2, 3],
            [1, 2, 4],
            [1, 3, 4],
            [2, 3, 4],
            [1, 2, 3],
        ]),
        boundary_markers: vec![1, 1, 1, outer_marker, outer_marker, outer_marker, 10],
        periodic_boundary_pairs: Vec::new(),
        periodic_node_pairs: Vec::new(),
        per_domain_quality: std::collections::HashMap::new(),
    }
}

fn complete_test_airbox_boundaries(mesh: &mut fullmag_ir::MeshIR) {
    use std::collections::BTreeMap;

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
    let mut next_marker = mesh
        .boundary_markers
        .iter()
        .copied()
        .max()
        .unwrap_or(0)
        .saturating_add(1);
    let outer_marker = if mesh.boundary_markers.contains(&99) {
        99
    } else {
        let marker = next_marker;
        next_marker = next_marker.saturating_add(1);
        marker
    };
    let magnetic_marker = next_marker;
    next_marker = next_marker.saturating_add(1);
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

#[test]
fn fem_backend_with_air_elements_lowers_study_universe_to_air_box_config() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fem;
    ir.air_box_policy = Some(fullmag_ir::AirBoxPolicyIR {
        boundary_marker: Some(99),
        ..Default::default()
    });
    ir.problem_meta.runtime_metadata.insert(
        "study_universe".to_string(),
        serde_json::json!({
            "mode": "manual",
            "size": [8.0, 6.0, 4.0],
            "center": [0.5, 0.25, -0.125],
        }),
    );
    ir.energy_terms = vec![
        fullmag_ir::EnergyTermIR::Exchange,
        fullmag_ir::EnergyTermIR::Demag {
            realization: fullmag_ir::RequestedFemDemagIR::Auto,
        },
    ];
    ir.backend_policy.discretization_hints = Some(fullmag_ir::DiscretizationHintsIR {
        fdm: Some(fullmag_ir::FdmHintsIR {
            cell: [2e-9, 2e-9, 5e-9],
            default_cell: None,
            per_magnet: None,
            demag: None,
            boundary_correction: None,
            boundary_phi_floor: None,
            boundary_delta_min: None,
            projection_policy: None,
        }),
        fem: Some(fullmag_ir::FemHintsIR {
            gpu_bb_preconditioner: None,
            order: 1,
            hmax: 2e-9,
            mesh: None,
            demag_solver_policy: None,
        }),
        hybrid: None,
    });
    ir.geometry_assets = Some(fullmag_ir::GeometryAssetsIR {
        fdm_grid_assets: vec![],
        fem_mesh_assets: vec![],
        fem_domain_mesh_asset: Some(fullmag_ir::FemDomainMeshAssetIR {
            mesh_source: None,
            mesh: Some(fullmag_ir::MeshIR {
                mesh_name: "strip".to_string(),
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
                facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![[0, 1, 2], [4, 5, 6]]),
                boundary_markers: vec![1, 99],
                periodic_boundary_pairs: Vec::new(),
                periodic_node_pairs: Vec::new(),
                per_domain_quality: std::collections::HashMap::new(),
            }),
            region_markers: vec![fullmag_ir::FemDomainRegionMarkerIR {
                geometry_name: "strip".to_string(),
                marker: 1,
            }],
            object_region_markers: Vec::new(),
            build_report: None,
        }),
    });

    let mesh = ir
        .geometry_assets
        .as_mut()
        .and_then(|assets| assets.fem_domain_mesh_asset.as_mut())
        .and_then(|asset| asset.mesh.as_mut())
        .expect("airbox fixture mesh");
    mesh.extend_tri3_facets([
        [0, 1, 3],
        [0, 2, 3],
        [1, 2, 3],
        [4, 5, 7],
        [4, 6, 7],
        [5, 6, 7],
    ])
    .unwrap();
    mesh.boundary_markers.extend([1, 1, 1, 99, 99, 99]);
    let plan = plan(&ir).expect("FEM air-box mesh asset should produce an air-box config");
    match plan.backend_plan {
        BackendPlanIR::Fem(fem) => {
            assert_eq!(
                fem.demag_realization,
                Some(fullmag_ir::ResolvedFemDemagIR::PoissonRobin)
            );
            let air_box = fem
                .air_box_config
                .as_ref()
                .expect("shared-domain poisson demag should lower an air-box config");
            assert_eq!(air_box.boundary_marker, 99);
            assert_eq!(
                air_box.boundary_marker_source.as_deref(),
                Some("user_policy")
            );
        }
        _ => panic!("expected FEM plan"),
    }
    assert!(plan
        .provenance
        .notes
        .iter()
        .any(|note| note.contains("FEM air-box configuration")));
}

/// A complete airbox certifies the outer marker independently of its numeric ID.
#[test]
fn fem_backend_with_air_elements_accepts_marker_99_in_strict_mode() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fem;
    ir.problem_meta.runtime_metadata.insert(
        "study_universe".to_string(),
        serde_json::json!({
            "mode": "manual",
            "size": [8.0, 6.0, 4.0],
            "center": [0.5, 0.25, -0.125],
        }),
    );
    ir.energy_terms = vec![
        fullmag_ir::EnergyTermIR::Exchange,
        fullmag_ir::EnergyTermIR::Demag {
            realization: fullmag_ir::RequestedFemDemagIR::Auto,
        },
    ];
    ir.backend_policy.discretization_hints = Some(fullmag_ir::DiscretizationHintsIR {
        fdm: Some(fullmag_ir::FdmHintsIR {
            cell: [2e-9, 2e-9, 5e-9],
            default_cell: None,
            per_magnet: None,
            demag: None,
            boundary_correction: None,
            boundary_phi_floor: None,
            boundary_delta_min: None,
            projection_policy: None,
        }),
        fem: Some(fullmag_ir::FemHintsIR {
            gpu_bb_preconditioner: None,
            order: 1,
            hmax: 2e-9,
            mesh: None,
            demag_solver_policy: None,
        }),
        hybrid: None,
    });
    ir.geometry_assets = Some(fullmag_ir::GeometryAssetsIR {
        fdm_grid_assets: vec![],
        fem_mesh_assets: vec![],
        fem_domain_mesh_asset: Some(fullmag_ir::FemDomainMeshAssetIR {
            mesh_source: None,
            mesh: Some(fullmag_ir::MeshIR {
                mesh_name: "strip".to_string(),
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
                facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![[0, 1, 2], [4, 5, 6]]),
                boundary_markers: vec![1, 99],
                periodic_boundary_pairs: Vec::new(),
                periodic_node_pairs: Vec::new(),
                per_domain_quality: std::collections::HashMap::new(),
            }),
            region_markers: vec![fullmag_ir::FemDomainRegionMarkerIR {
                geometry_name: "strip".to_string(),
                marker: 1,
            }],
            object_region_markers: Vec::new(),
            build_report: None,
        }),
    });

    let mesh = ir
        .geometry_assets
        .as_mut()
        .and_then(|assets| assets.fem_domain_mesh_asset.as_mut())
        .and_then(|asset| asset.mesh.as_mut())
        .expect("airbox fixture mesh");
    mesh.extend_tri3_facets([
        [0, 1, 3],
        [0, 2, 3],
        [1, 2, 3],
        [4, 5, 7],
        [4, 6, 7],
        [5, 6, 7],
    ])
    .unwrap();
    mesh.boundary_markers.extend([1, 1, 1, 99, 99, 99]);
    let result = plan(&ir).expect(
        "strict mode should accept marker 99 (well-known gmsh convention) without explicit air_box_policy",
    );
    let fem = match &result.backend_plan {
        fullmag_ir::BackendPlanIR::Fem(fem) => fem,
        _ => panic!("expected FEM plan"),
    };
    let air_box = fem
        .air_box_config
        .as_ref()
        .expect("air_box_config should be present");
    assert_eq!(air_box.boundary_marker, 99);
    assert_eq!(
        air_box.boundary_marker_source.as_deref(),
        Some("certified_gamma_out")
    );
}

/// An un-certified marker must be rejected even when the mesh contains air.
#[test]
fn fem_backend_with_air_elements_rejects_unknown_boundary_marker_in_strict_mode() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fem;
    ir.air_box_policy = Some(fullmag_ir::AirBoxPolicyIR {
        boundary_marker: Some(99),
        ..Default::default()
    });
    ir.problem_meta.runtime_metadata.insert(
        "study_universe".to_string(),
        serde_json::json!({
            "mode": "manual",
            "size": [8.0, 6.0, 4.0],
            "center": [0.5, 0.25, -0.125],
        }),
    );
    ir.energy_terms = vec![
        fullmag_ir::EnergyTermIR::Exchange,
        fullmag_ir::EnergyTermIR::Demag {
            realization: fullmag_ir::RequestedFemDemagIR::Auto,
        },
    ];
    ir.backend_policy.discretization_hints = Some(fullmag_ir::DiscretizationHintsIR {
        fdm: Some(fullmag_ir::FdmHintsIR {
            cell: [2e-9, 2e-9, 5e-9],
            default_cell: None,
            per_magnet: None,
            demag: None,
            boundary_correction: None,
            boundary_phi_floor: None,
            boundary_delta_min: None,
            projection_policy: None,
        }),
        fem: Some(fullmag_ir::FemHintsIR {
            gpu_bb_preconditioner: None,
            order: 1,
            hmax: 2e-9,
            mesh: None,
            demag_solver_policy: None,
        }),
        hybrid: None,
    });
    ir.geometry_assets = Some(fullmag_ir::GeometryAssetsIR {
        fdm_grid_assets: vec![],
        fem_mesh_assets: vec![],
        fem_domain_mesh_asset: Some(fullmag_ir::FemDomainMeshAssetIR {
            mesh_source: None,
            mesh: Some(certified_airbox_test_mesh(42)),
            region_markers: vec![fullmag_ir::FemDomainRegionMarkerIR {
                geometry_name: "strip".to_string(),
                marker: 1,
            }],
            object_region_markers: Vec::new(),
            build_report: None,
        }),
    });

    let error = plan(&ir).expect_err(
        "strict FEM air-box planning should reject when marker 99 is absent and no explicit boundary_marker",
    );
    assert!(error
        .reasons
        .iter()
        .any(|reason| reason.contains("Gamma_out") || reason.contains("certified")));
}

#[test]
fn fem_backend_without_air_elements_rejects_missing_shared_airbox_mesh() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fem;
    ir.problem_meta.runtime_metadata.insert(
        "study_universe".to_string(),
        serde_json::json!({
            "mode": "manual",
            "size": [8.0, 6.0, 4.0],
            "center": [0.0, 0.0, 0.0],
        }),
    );
    ir.energy_terms = vec![
        fullmag_ir::EnergyTermIR::Exchange,
        fullmag_ir::EnergyTermIR::Demag {
            realization: fullmag_ir::RequestedFemDemagIR::Auto,
        },
    ];
    ir.backend_policy.discretization_hints = Some(fullmag_ir::DiscretizationHintsIR {
        fdm: Some(fullmag_ir::FdmHintsIR {
            cell: [2e-9, 2e-9, 5e-9],
            default_cell: None,
            per_magnet: None,
            demag: None,
            boundary_correction: None,
            boundary_phi_floor: None,
            boundary_delta_min: None,
            projection_policy: None,
        }),
        fem: Some(fullmag_ir::FemHintsIR {
            gpu_bb_preconditioner: None,
            order: 1,
            hmax: 2e-9,
            mesh: None,
            demag_solver_policy: None,
        }),
        hybrid: None,
    });
    ir.geometry_assets = Some(fullmag_ir::GeometryAssetsIR {
        fdm_grid_assets: vec![],
        fem_mesh_assets: vec![fullmag_ir::FemMeshAssetIR {
            geometry_name: "strip".to_string(),
            mesh_source: None,
            mesh: Some(fullmag_ir::MeshIR {
                mesh_name: "strip".to_string(),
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
                facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![[0, 1, 2], [4, 5, 6]]),
                boundary_markers: vec![10, 99],
                periodic_boundary_pairs: Vec::new(),
                periodic_node_pairs: Vec::new(),
                per_domain_quality: std::collections::HashMap::new(),
            }),
        }],
        fem_domain_mesh_asset: None,
    });

    let err = plan(&ir).expect_err("FEM mesh without air elements must be rejected");
    assert!(
        err.reasons.iter().any(|reason| {
            reason.contains("FEM demag requires a conformal shared-domain mesh")
                && (reason.contains("Shared-domain FEM mesh")
                    || reason.contains("shared-domain FEM mesh")
                    || reason.contains("no air elements"))
        }),
        "unexpected planner reasons: {:?}",
        err.reasons
    );
}

#[test]
fn fem_backend_fredkin_koehler_demag_plans_on_body_only_mesh_without_airbox() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fem;
    ir.energy_terms = vec![
        fullmag_ir::EnergyTermIR::Exchange,
        fullmag_ir::EnergyTermIR::Demag {
            realization: fullmag_ir::RequestedFemDemagIR::FredkinKoehler,
        },
    ];
    ir.backend_policy.discretization_hints = Some(fullmag_ir::DiscretizationHintsIR {
        fdm: Some(fullmag_ir::FdmHintsIR {
            cell: [2e-9, 2e-9, 5e-9],
            default_cell: None,
            per_magnet: None,
            demag: None,
            boundary_correction: None,
            boundary_phi_floor: None,
            boundary_delta_min: None,
            projection_policy: None,
        }),
        fem: Some(fullmag_ir::FemHintsIR {
            gpu_bb_preconditioner: None,
            order: 1,
            hmax: 2e-9,
            mesh: None,
            demag_solver_policy: None,
        }),
        hybrid: None,
    });
    ir.geometry_assets = Some(fullmag_ir::GeometryAssetsIR {
        fdm_grid_assets: vec![],
        fem_mesh_assets: vec![fullmag_ir::FemMeshAssetIR {
            geometry_name: "strip".to_string(),
            mesh_source: None,
            mesh: Some(fullmag_ir::MeshIR {
                mesh_name: "strip_body_only".to_string(),
                nodes: vec![
                    [0.0, 0.0, 0.0],
                    [1.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0],
                    [0.0, 0.0, 1.0],
                ],
                cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3]]),
                element_markers: vec![1],
                facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![
                    [0, 2, 1],
                    [0, 1, 3],
                    [0, 3, 2],
                    [1, 2, 3],
                ]),
                boundary_markers: vec![1, 1, 1, 1],
                periodic_boundary_pairs: Vec::new(),
                periodic_node_pairs: Vec::new(),
                per_domain_quality: std::collections::HashMap::new(),
            }),
        }],
        fem_domain_mesh_asset: None,
    });

    let planned = plan(&ir).expect("Fredkin-Koehler FEM/BEM demag should plan on a body-only mesh");
    let BackendPlanIR::Fem(fem) = planned.backend_plan else {
        panic!("expected FEM plan");
    };
    assert!(fem.enable_demag);
    assert_eq!(
        fem.demag_realization,
        Some(fullmag_ir::ResolvedFemDemagIR::FredkinKoehler)
    );
    assert_eq!(
        fem.domain_mesh_mode,
        fullmag_ir::FemDomainMeshModeIR::MergedMagneticMesh
    );
    assert!(
        fem.air_box_config.is_none(),
        "Fredkin-Koehler FEM/BEM demag must not materialize an airbox"
    );
}

#[test]
fn fem_backend_rejects_requested_shared_domain_without_air_elements() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fem;
    ir.problem_meta.runtime_metadata.insert(
        "study_universe".to_string(),
        serde_json::json!({
            "mode": "manual",
            "size": [8.0, 6.0, 4.0],
            "center": [0.0, 0.0, 0.0],
        }),
    );
    ir.problem_meta.runtime_metadata.insert(
        "mesh_workflow".to_string(),
        serde_json::json!({
            "build_target": "domain",
            "domain_mesh_mode": "generated_shared_domain_mesh",
        }),
    );
    ir.energy_terms = vec![
        fullmag_ir::EnergyTermIR::Exchange,
        fullmag_ir::EnergyTermIR::Demag {
            realization: fullmag_ir::RequestedFemDemagIR::Auto,
        },
    ];
    ir.backend_policy.discretization_hints = Some(fullmag_ir::DiscretizationHintsIR {
        fdm: Some(fullmag_ir::FdmHintsIR {
            cell: [2e-9, 2e-9, 5e-9],
            default_cell: None,
            per_magnet: None,
            demag: None,
            boundary_correction: None,
            boundary_phi_floor: None,
            boundary_delta_min: None,
            projection_policy: None,
        }),
        fem: Some(fullmag_ir::FemHintsIR {
            gpu_bb_preconditioner: None,
            order: 1,
            hmax: 2e-9,
            mesh: None,
            demag_solver_policy: None,
        }),
        hybrid: None,
    });
    ir.geometry_assets = Some(fullmag_ir::GeometryAssetsIR {
        fdm_grid_assets: vec![],
        fem_mesh_assets: vec![fullmag_ir::FemMeshAssetIR {
            geometry_name: "strip".to_string(),
            mesh_source: None,
            mesh: Some(fullmag_ir::MeshIR {
                mesh_name: "strip".to_string(),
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
                facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![[0, 1, 2], [4, 5, 6]]),
                boundary_markers: vec![10, 99],
                periodic_boundary_pairs: Vec::new(),
                periodic_node_pairs: Vec::new(),
                per_domain_quality: std::collections::HashMap::new(),
            }),
        }],
        fem_domain_mesh_asset: None,
    });

    let error = plan(&ir).expect_err("shared-domain FEM without air should fail");
    assert!(error
        .reasons
        .iter()
        .any(|reason| reason.contains("shared-domain FEM")
            || reason.contains("study.build_domain_mesh()")));
}

#[test]
fn fem_backend_populates_domain_frame_and_domain_mesh_mode() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fem;
    ir.problem_meta.runtime_metadata.insert(
        "domain_frame".to_string(),
        serde_json::json!({
            "declared_universe": {
                "mode": "manual",
                "size": [8.0, 6.0, 4.0],
                "center": [0.5, 0.25, -0.125],
            },
            "object_bounds_min": [0.0, 0.0, 0.0],
            "object_bounds_max": [1.0, 1.0, 1.0],
            "effective_extent": [8.0, 6.0, 4.0],
            "effective_center": [0.5, 0.25, -0.125],
            "effective_source": "declared_universe_manual",
        }),
    );
    ir.backend_policy.discretization_hints = Some(fullmag_ir::DiscretizationHintsIR {
        fdm: Some(fullmag_ir::FdmHintsIR {
            cell: [2e-9, 2e-9, 5e-9],
            default_cell: None,
            per_magnet: None,
            demag: None,
            boundary_correction: None,
            boundary_phi_floor: None,
            boundary_delta_min: None,
            projection_policy: None,
        }),
        fem: Some(fullmag_ir::FemHintsIR {
            gpu_bb_preconditioner: None,
            order: 1,
            hmax: 2e-9,
            mesh: None,
            demag_solver_policy: None,
        }),
        hybrid: None,
    });
    ir.geometry_assets = Some(fullmag_ir::GeometryAssetsIR {
        fdm_grid_assets: vec![],
        fem_mesh_assets: vec![fullmag_ir::FemMeshAssetIR {
            geometry_name: "strip".to_string(),
            mesh_source: None,
            mesh: Some(fullmag_ir::MeshIR {
                mesh_name: "strip".to_string(),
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
            }),
        }],
        fem_domain_mesh_asset: None,
    });

    let plan = plan(&ir).expect("FEM plan should populate domain_frame");
    match plan.backend_plan {
        BackendPlanIR::Fem(fem) => {
            assert_eq!(
                fem.domain_mesh_mode,
                fullmag_ir::FemDomainMeshModeIR::MergedMagneticMesh
            );
            let domain_frame = fem
                .domain_frame
                .expect("domain_frame should be carried into FemPlanIR");
            assert_eq!(
                domain_frame.effective_source.as_deref(),
                Some("declared_universe_manual")
            );
            assert_eq!(domain_frame.effective_extent, Some([8.0, 6.0, 4.0]));
            assert_eq!(domain_frame.mesh_bounds_min, Some([0.0, 0.0, 0.0]));
            assert_eq!(domain_frame.mesh_bounds_max, Some([1.0, 1.0, 1.0]));
        }
        _ => panic!("expected FEM plan"),
    }
}

#[test]
fn fem_backend_prefers_domain_frame_declared_universe_over_legacy_study_universe() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fem;
    ir.problem_meta.runtime_metadata.insert(
        "domain_frame".to_string(),
        serde_json::json!({
            "declared_universe": {
                "mode": "manual",
                "size": [9.0, 7.0, 5.0],
                "center": [1.0, 2.0, 3.0],
                "airbox_hmax": 7.5,
                "airbox_hmin": 1.5,
            },
            "object_bounds_min": [0.0, 0.0, 0.0],
            "object_bounds_max": [1.0, 1.0, 1.0],
            "effective_extent": [9.0, 7.0, 5.0],
            "effective_center": [1.0, 2.0, 3.0],
            "effective_source": "declared_universe_manual",
        }),
    );
    ir.problem_meta.runtime_metadata.insert(
        "study_universe".to_string(),
        serde_json::json!({
            "mode": "manual",
            "size": [99.0, 99.0, 99.0],
            "center": [0.0, 0.0, 0.0],
            "airbox_hmax": 0.5,
            "airbox_hmin": 0.25,
        }),
    );
    ir.backend_policy.discretization_hints = Some(fullmag_ir::DiscretizationHintsIR {
        fdm: Some(fullmag_ir::FdmHintsIR {
            cell: [2e-9, 2e-9, 5e-9],
            default_cell: None,
            per_magnet: None,
            demag: None,
            boundary_correction: None,
            boundary_phi_floor: None,
            boundary_delta_min: None,
            projection_policy: None,
        }),
        fem: Some(fullmag_ir::FemHintsIR {
            gpu_bb_preconditioner: None,
            order: 1,
            hmax: 2e-9,
            mesh: None,
            demag_solver_policy: None,
        }),
        hybrid: None,
    });
    ir.geometry_assets = Some(fullmag_ir::GeometryAssetsIR {
        fdm_grid_assets: vec![],
        fem_mesh_assets: vec![fullmag_ir::FemMeshAssetIR {
            geometry_name: "strip".to_string(),
            mesh_source: None,
            mesh: Some(fullmag_ir::MeshIR {
                mesh_name: "strip".to_string(),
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
            }),
        }],
        fem_domain_mesh_asset: None,
    });

    let plan = plan(&ir).expect("FEM plan should respect declared_universe from domain_frame");
    match plan.backend_plan {
        BackendPlanIR::Fem(fem) => {
            let domain_frame = fem
                .domain_frame
                .expect("domain_frame should be carried into FemPlanIR");
            let declared_universe = domain_frame
                .declared_universe
                .expect("declared_universe should be preserved");
            assert_eq!(declared_universe.size, Some([9.0, 7.0, 5.0]));
            assert_eq!(declared_universe.center, Some([1.0, 2.0, 3.0]));
            assert_eq!(declared_universe.airbox_hmax, Some(7.5));
            assert_eq!(declared_universe.airbox_hmin, Some(1.5));
        }
        _ => panic!("expected FEM plan"),
    }
}

#[test]
fn fem_backend_with_mesh_source_json_plans_successfully() {
    let mesh_path = std::env::temp_dir().join(format!(
        "fullmag-plan-test-mesh-{}.json",
        std::process::id()
    ));
    let mesh_json = serde_json::json!({
        "mesh_name": "strip",
        "nodes": [
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0]
        ],
        "elements": [[0, 1, 2, 3]],
        "element_markers": [1],
        "boundary_faces": [[0, 1, 2]],
        "boundary_markers": [1]
    });
    std::fs::write(&mesh_path, serde_json::to_string(&mesh_json).unwrap()).unwrap();

    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fem;
    ir.backend_policy.discretization_hints = Some(fullmag_ir::DiscretizationHintsIR {
        fdm: Some(fullmag_ir::FdmHintsIR {
            cell: [2e-9, 2e-9, 5e-9],
            default_cell: None,
            per_magnet: None,
            demag: None,
            boundary_correction: None,
            boundary_phi_floor: None,
            boundary_delta_min: None,
            projection_policy: None,
        }),
        fem: Some(fullmag_ir::FemHintsIR {
            gpu_bb_preconditioner: None,
            order: 1,
            hmax: 2e-9,
            mesh: Some(mesh_path.display().to_string()),
            demag_solver_policy: None,
        }),
        hybrid: None,
    });
    ir.geometry_assets = Some(fullmag_ir::GeometryAssetsIR {
        fdm_grid_assets: vec![],
        fem_mesh_assets: vec![fullmag_ir::FemMeshAssetIR {
            geometry_name: "strip".to_string(),
            mesh_source: Some(mesh_path.display().to_string()),
            mesh: None,
        }],
        fem_domain_mesh_asset: None,
    });

    let plan = plan(&ir).expect("FEM mesh_source JSON should produce a FemPlanIR");
    match plan.backend_plan {
        BackendPlanIR::Fem(fem) => {
            assert_eq!(fem.mesh.mesh_name, "strip");
            assert_eq!(fem.mesh.nodes.len(), 4);
            assert_eq!(fem.mesh.cell_count(), 1);
        }
        _ => panic!("expected FEM plan"),
    }

    let _ = std::fs::remove_file(mesh_path);
}

#[test]
fn fem_backend_multibody_merges_disjoint_mesh_assets() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fem;
    ir.backend_policy.discretization_hints = Some(fullmag_ir::DiscretizationHintsIR {
        fdm: Some(fullmag_ir::FdmHintsIR {
            cell: [2e-9, 2e-9, 2e-9],
            default_cell: None,
            per_magnet: None,
            demag: None,
            boundary_correction: None,
            boundary_phi_floor: None,
            boundary_delta_min: None,
            projection_policy: None,
        }),
        fem: Some(fullmag_ir::FemHintsIR {
            gpu_bb_preconditioner: None,
            order: 1,
            hmax: 2e-9,
            mesh: None,
            demag_solver_policy: None,
        }),
        hybrid: None,
    });
    ir.geometry.entries = vec![
        GeometryEntryIR::Box {
            name: "free_geom".to_string(),
            size: [2.0, 1.0, 1.0],
        },
        GeometryEntryIR::Box {
            name: "ref_geom".to_string(),
            size: [2.0, 1.0, 1.0],
        },
    ];
    ir.regions = vec![
        fullmag_ir::RegionIR {
            name: "free".to_string(),
            geometry: "free_geom".to_string(),
        },
        fullmag_ir::RegionIR {
            name: "ref".to_string(),
            geometry: "ref_geom".to_string(),
        },
    ];
    ir.magnets = vec![
        fullmag_ir::MagnetIR {
            object_id: None,
            name: "free".to_string(),
            region: "free".to_string(),
            material: "Py".to_string(),
            initial_magnetization: Some(InitialMagnetizationIR::Uniform {
                value: [1.0, 0.0, 0.0],
            }),
            absorbing_boundary: None,
        },
        fullmag_ir::MagnetIR {
            object_id: None,
            name: "ref".to_string(),
            region: "ref".to_string(),
            material: "Py".to_string(),
            initial_magnetization: Some(InitialMagnetizationIR::Uniform {
                value: [0.0, 1.0, 0.0],
            }),
            absorbing_boundary: None,
        },
    ];
    ir.energy_terms = vec![fullmag_ir::EnergyTermIR::Exchange];
    ir.geometry_assets = Some(fullmag_ir::GeometryAssetsIR {
        fdm_grid_assets: vec![],
        fem_mesh_assets: vec![
            fullmag_ir::FemMeshAssetIR {
                geometry_name: "free_geom".to_string(),
                mesh_source: None,
                mesh: Some(fullmag_ir::MeshIR {
                    mesh_name: "free".to_string(),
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
                }),
            },
            fullmag_ir::FemMeshAssetIR {
                geometry_name: "ref_geom".to_string(),
                mesh_source: None,
                mesh: Some(fullmag_ir::MeshIR {
                    mesh_name: "ref".to_string(),
                    nodes: vec![
                        [0.0, 0.0, 2.0],
                        [1.0, 0.0, 2.0],
                        [0.0, 1.0, 2.0],
                        [0.0, 0.0, 3.0],
                    ],
                    cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3]]),
                    element_markers: vec![1],
                    facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![[0, 1, 2]]),
                    boundary_markers: vec![1],
                    periodic_boundary_pairs: Vec::new(),
                    periodic_node_pairs: Vec::new(),
                    per_domain_quality: std::collections::HashMap::new(),
                }),
            },
        ],
        fem_domain_mesh_asset: None,
    });

    let plan = plan(&ir).expect("multi-body FEM should plan successfully");
    match plan.backend_plan {
        BackendPlanIR::Fem(fem) => {
            assert_eq!(fem.mesh.nodes.len(), 8);
            assert_eq!(fem.mesh.cell_count(), 2);
            assert_eq!(fem.initial_magnetization.len(), 8);
            assert_eq!(fem.object_segments.len(), 2);
            assert_eq!(fem.object_segments[0].object_id, "free");
            assert_eq!(
                fem.object_segments[0].geometry_id.as_deref(),
                Some("free_geom")
            );
            assert_eq!(fem.object_segments[0].node_start, 0);
            assert_eq!(fem.object_segments[0].node_count, 4);
            assert_eq!(fem.object_segments[0].element_start, 0);
            assert_eq!(fem.object_segments[0].element_count, 1);
            assert_eq!(fem.object_segments[0].boundary_face_start, 0);
            assert_eq!(fem.object_segments[0].boundary_face_count, 1);
            assert_eq!(fem.object_segments[1].object_id, "ref");
            assert_eq!(
                fem.object_segments[1].geometry_id.as_deref(),
                Some("ref_geom")
            );
            assert_eq!(fem.object_segments[1].node_start, 4);
            assert_eq!(fem.object_segments[1].node_count, 4);
            assert_eq!(fem.object_segments[1].element_start, 1);
            assert_eq!(fem.object_segments[1].element_count, 1);
            assert_eq!(fem.object_segments[1].boundary_face_start, 1);
            assert_eq!(fem.object_segments[1].boundary_face_count, 1);
            assert!(fem.enable_exchange);
            assert!(!fem.enable_demag);
        }
        _ => panic!("expected FEM plan"),
    }
}

#[test]
fn fem_backend_multibody_rejects_incompatible_cubic_anisotropy_axes() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fem;
    ir.materials[0].cubic_anisotropy_kc1 = Some(1.0e5);
    ir.materials[0].cubic_anisotropy_axis1 = Some([1.0, 0.0, 0.0]);
    ir.materials[0].cubic_anisotropy_axis2 = Some([0.0, 1.0, 0.0]);
    ir.materials.push(fullmag_ir::MaterialIR {
        name: "Co".to_string(),
        saturation_magnetisation: 1.1e6,
        exchange_stiffness: 20e-12,
        damping: 0.02,
        uniaxial_anisotropy: None,
        anisotropy_axis: None,
        uniaxial_anisotropy_k2: None,
        cubic_anisotropy_kc1: Some(1.0e5),
        cubic_anisotropy_kc2: None,
        cubic_anisotropy_kc3: None,
        cubic_anisotropy_axis1: Some([0.0, 1.0, 0.0]),
        cubic_anisotropy_axis2: Some([1.0, 0.0, 0.0]),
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
        ..Default::default()
    });
    ir.geometry.entries.push(GeometryEntryIR::Box {
        name: "second".to_string(),
        size: [1.0, 1.0, 1.0],
    });
    ir.regions.push(fullmag_ir::RegionIR {
        name: "second".to_string(),
        geometry: "second".to_string(),
    });
    ir.magnets.push(fullmag_ir::MagnetIR {
        object_id: None,
        name: "second".to_string(),
        region: "second".to_string(),
        material: "Co".to_string(),
        initial_magnetization: Some(InitialMagnetizationIR::Uniform {
            value: [0.0, 1.0, 0.0],
        }),
        absorbing_boundary: None,
    });
    ir.geometry_assets = Some(fullmag_ir::GeometryAssetsIR {
        fdm_grid_assets: vec![],
        fem_mesh_assets: vec![
            fullmag_ir::FemMeshAssetIR {
                geometry_name: "strip".to_string(),
                mesh_source: None,
                mesh: Some(fullmag_ir::MeshIR {
                    mesh_name: "strip".to_string(),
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
                }),
            },
            fullmag_ir::FemMeshAssetIR {
                geometry_name: "second".to_string(),
                mesh_source: None,
                mesh: Some(fullmag_ir::MeshIR {
                    mesh_name: "second".to_string(),
                    nodes: vec![
                        [0.0, 0.0, 2.0],
                        [1.0, 0.0, 2.0],
                        [0.0, 1.0, 2.0],
                        [0.0, 0.0, 3.0],
                    ],
                    cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3]]),
                    element_markers: vec![1],
                    facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![[0, 1, 2]]),
                    boundary_markers: vec![1],
                    periodic_boundary_pairs: Vec::new(),
                    periodic_node_pairs: Vec::new(),
                    per_domain_quality: std::collections::HashMap::new(),
                }),
            },
        ],
        fem_domain_mesh_asset: None,
    });

    let error = plan(&ir).expect_err(
        "multi-body FEM must reject cubic anisotropy with incompatible crystallographic axes",
    );
    assert!(error
        .reasons
        .iter()
        .any(|reason| reason.contains("shared anisotropy axes/material-law shape")));
}

#[test]
fn fem_plan_rejects_invalid_cubic_anisotropy_axes() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fem;
    ir.energy_terms = vec![EnergyTermIR::Exchange];
    ir.materials[0].cubic_anisotropy_kc1 = Some(-1.0e5);
    ir.materials[0].cubic_anisotropy_axis1 = Some([1.0, 0.0, 0.0]);
    ir.materials[0].cubic_anisotropy_axis2 = Some([2.0, 0.0, 0.0]);
    ir.geometry_assets = Some(fullmag_ir::GeometryAssetsIR {
        fdm_grid_assets: vec![],
        fem_mesh_assets: vec![fullmag_ir::FemMeshAssetIR {
            geometry_name: "strip".to_string(),
            mesh_source: None,
            mesh: Some(fullmag_ir::MeshIR {
                mesh_name: "strip".to_string(),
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
            }),
        }],
        fem_domain_mesh_asset: None,
    });

    let err = plan(&ir).expect_err("parallel cubic axes must fail FEM planning");

    assert!(
        err.reasons.iter().any(|reason| {
            reason.contains(
                "cubic anisotropy axes must be finite, normalized and mutually orthogonal",
            )
        }),
        "unexpected FEM planning errors: {:?}",
        err.reasons
    );
}

#[test]
fn fem_plan_heterogeneous_materials_populates_region_materials_for_cuda() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fem;
    ir.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({"device": "cuda", "device_index": 0}),
    );
    ir.materials.push(fullmag_ir::MaterialIR {
        name: "Co".to_string(),
        saturation_magnetisation: 1.1e6,
        exchange_stiffness: 20e-12,
        damping: 0.02,
        uniaxial_anisotropy: Some(5.0e4),
        anisotropy_axis: Some([0.0, 0.0, 1.0]),
        uniaxial_anisotropy_k2: None,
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
        interfacial_dmi: Some(2.0e-3),
        bulk_dmi: Some(-1.5e-3),
        dind_field: None,
        dbulk_field: None,
        ..Default::default()
    });
    ir.materials[0].uniaxial_anisotropy = Some(2.5e4);
    ir.materials[0].damping = 0.5;
    ir.materials[0].anisotropy_axis = Some([0.0, 0.0, 1.0]);
    ir.materials[0].interfacial_dmi = Some(1.0e-3);
    ir.materials[0].bulk_dmi = Some(-0.5e-3);
    ir.geometry.entries.push(GeometryEntryIR::Box {
        name: "second".to_string(),
        size: [1.0, 1.0, 1.0],
    });
    ir.regions.push(fullmag_ir::RegionIR {
        name: "second".to_string(),
        geometry: "second".to_string(),
    });
    ir.magnets.push(fullmag_ir::MagnetIR {
        object_id: None,
        name: "second".to_string(),
        region: "second".to_string(),
        material: "Co".to_string(),
        initial_magnetization: Some(InitialMagnetizationIR::Uniform {
            value: [0.0, 1.0, 0.0],
        }),
        absorbing_boundary: None,
    });
    ir.geometry_assets = Some(fullmag_ir::GeometryAssetsIR {
        fdm_grid_assets: vec![],
        fem_mesh_assets: vec![
            fullmag_ir::FemMeshAssetIR {
                geometry_name: "strip".to_string(),
                mesh_source: None,
                mesh: Some(fullmag_ir::MeshIR {
                    mesh_name: "strip".to_string(),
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
                }),
            },
            fullmag_ir::FemMeshAssetIR {
                geometry_name: "second".to_string(),
                mesh_source: None,
                mesh: Some(fullmag_ir::MeshIR {
                    mesh_name: "second".to_string(),
                    nodes: vec![
                        [0.0, 0.0, 2.0],
                        [1.0, 0.0, 2.0],
                        [0.0, 1.0, 2.0],
                        [0.0, 0.0, 3.0],
                    ],
                    cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3]]),
                    element_markers: vec![1],
                    facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![[0, 1, 2]]),
                    boundary_markers: vec![1],
                    periodic_boundary_pairs: Vec::new(),
                    periodic_node_pairs: Vec::new(),
                    per_domain_quality: std::collections::HashMap::new(),
                }),
            },
        ],
        fem_domain_mesh_asset: None,
    });

    let planned = plan(&ir).expect("heterogeneous FEM should plan on CUDA");
    let BackendPlanIR::Fem(fem) = planned.backend_plan else {
        panic!("expected FEM plan");
    };

    assert_eq!(fem.region_materials.len(), 2);
    assert_eq!(fem.region_materials[0].object_id, "strip");
    assert_eq!(fem.region_materials[1].object_id, "second");
    assert_eq!(fem.mesh_parts.len(), 2);
    assert_eq!(fem.mesh_parts[0].material_id.as_deref(), Some("Py"));
    assert_eq!(fem.mesh_parts[1].material_id.as_deref(), Some("Co"));
    assert!(fem.material.ms_field.is_some());
    assert_eq!(fem.interfacial_dmi, Some(1.0e-3));
    assert_eq!(fem.bulk_dmi, Some(-0.5e-3));
    assert_eq!(
        fem.dind_field.as_ref().map(|values| values.as_slice()),
        Some([1.0e-3, 1.0e-3, 1.0e-3, 1.0e-3, 2.0e-3, 2.0e-3, 2.0e-3, 2.0e-3].as_slice())
    );
    assert_eq!(
        fem.dbulk_field.as_ref().map(|values| values.as_slice()),
        Some([-0.5e-3, -0.5e-3, -0.5e-3, -0.5e-3, -1.5e-3, -1.5e-3, -1.5e-3, -1.5e-3].as_slice())
    );
}

#[test]
fn fem_plan_promotes_active_anisotropy_axis_material_for_heterogeneous_regions() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fem;
    ir.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({"device": "cuda", "device_index": 0}),
    );
    ir.materials[0].uniaxial_anisotropy = Some(0.0);
    ir.materials[0].anisotropy_axis = Some([0.0, 1.0, 0.0]);
    ir.materials.push(fullmag_ir::MaterialIR {
        name: "CoFeB".to_string(),
        saturation_magnetisation: 1.1e6,
        exchange_stiffness: 15e-12,
        damping: 0.1,
        uniaxial_anisotropy: Some(1.0e6),
        anisotropy_axis: Some([0.0, 0.0, 1.0]),
        uniaxial_anisotropy_k2: None,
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
        ..Default::default()
    });
    ir.geometry.entries.push(GeometryEntryIR::Box {
        name: "cofeb_top_ring".to_string(),
        size: [1.0, 1.0, 1.0],
    });
    ir.regions.push(fullmag_ir::RegionIR {
        name: "cofeb_top_ring".to_string(),
        geometry: "cofeb_top_ring".to_string(),
    });
    ir.magnets.push(fullmag_ir::MagnetIR {
        object_id: None,
        name: "cofeb_top_ring".to_string(),
        region: "cofeb_top_ring".to_string(),
        material: "CoFeB".to_string(),
        initial_magnetization: Some(InitialMagnetizationIR::Uniform {
            value: [0.0, 1.0, 0.0],
        }),
        absorbing_boundary: None,
    });
    ir.geometry_assets = Some(fullmag_ir::GeometryAssetsIR {
        fdm_grid_assets: vec![],
        fem_mesh_assets: vec![
            fullmag_ir::FemMeshAssetIR {
                geometry_name: "strip".to_string(),
                mesh_source: None,
                mesh: Some(fullmag_ir::MeshIR {
                    mesh_name: "strip".to_string(),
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
                }),
            },
            fullmag_ir::FemMeshAssetIR {
                geometry_name: "cofeb_top_ring".to_string(),
                mesh_source: None,
                mesh: Some(fullmag_ir::MeshIR {
                    mesh_name: "cofeb_top_ring".to_string(),
                    nodes: vec![
                        [0.0, 0.0, 2.0],
                        [1.0, 0.0, 2.0],
                        [0.0, 1.0, 2.0],
                        [0.0, 0.0, 3.0],
                    ],
                    cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3]]),
                    element_markers: vec![1],
                    facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![[0, 1, 2]]),
                    boundary_markers: vec![1],
                    periodic_boundary_pairs: Vec::new(),
                    periodic_node_pairs: Vec::new(),
                    per_domain_quality: std::collections::HashMap::new(),
                }),
            },
        ],
        fem_domain_mesh_asset: None,
    });

    let planned = plan(&ir).expect(
        "active anisotropy in a later region must not be blocked by an inactive first material",
    );
    let BackendPlanIR::Fem(fem) = planned.backend_plan else {
        panic!("expected FEM plan");
    };

    assert_eq!(fem.region_materials.len(), 2);
    assert_eq!(fem.region_materials[0].object_id, "strip");
    assert_eq!(fem.region_materials[1].object_id, "cofeb_top_ring");
    assert!(fem.material.ms_field.is_some());
    assert!(fem.material.a_field.is_some());
    assert!(fem.material.alpha_field.is_some());
    assert_eq!(fem.material.anisotropy_axis, Some([0.0, 0.0, 1.0]));
    assert_eq!(
        fem.anisotropy_axis_field
            .as_ref()
            .map(|values| values.as_slice()),
        Some(
            [
                [0.0, 1.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, 0.0, 1.0],
                [0.0, 0.0, 1.0],
                [0.0, 0.0, 1.0],
                [0.0, 0.0, 1.0],
            ]
            .as_slice(),
        )
    );
    assert_eq!(
        fem.material
            .ku_field
            .as_ref()
            .map(|values| values.as_slice()),
        Some([0.0, 0.0, 0.0, 0.0, 1.0e6, 1.0e6, 1.0e6, 1.0e6].as_slice())
    );
}

#[test]
fn fem_plan_conformal_shared_domain_rejects_unsupported_split_contact_for_cuda() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fem;
    ir.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({"device": "cuda", "device_index": 0}),
    );
    ir.geometry.entries.push(GeometryEntryIR::Box {
        name: "second".to_string(),
        size: [1.0, 1.0, 1.0],
    });
    ir.regions.push(fullmag_ir::RegionIR {
        name: "second".to_string(),
        geometry: "second".to_string(),
    });
    ir.magnets.push(fullmag_ir::MagnetIR {
        object_id: None,
        name: "second".to_string(),
        region: "second".to_string(),
        material: "Py".to_string(),
        initial_magnetization: Some(InitialMagnetizationIR::Uniform {
            value: [0.0, 1.0, 0.0],
        }),
        absorbing_boundary: None,
    });
    ir.geometry_assets = Some(fullmag_ir::GeometryAssetsIR {
        fdm_grid_assets: vec![],
        fem_mesh_assets: vec![],
        fem_domain_mesh_asset: Some(fullmag_ir::FemDomainMeshAssetIR {
            mesh_source: None,
            mesh: Some(fullmag_ir::MeshIR {
                mesh_name: "touching".to_string(),
                nodes: vec![
                    [0.0, 0.0, 0.0],
                    [1.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0],
                    [0.0, 0.0, 1.0],
                    [0.0, 0.0, -1.0],
                ],
                cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3], [0, 2, 1, 4]]),
                element_markers: vec![1, 2],
                facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![[0, 1, 3], [0, 1, 4]]),
                boundary_markers: vec![10, 20],
                periodic_boundary_pairs: Vec::new(),
                periodic_node_pairs: Vec::new(),
                per_domain_quality: std::collections::HashMap::new(),
            }),
            region_markers: vec![
                fullmag_ir::FemDomainRegionMarkerIR {
                    geometry_name: "strip".to_string(),
                    marker: 1,
                },
                fullmag_ir::FemDomainRegionMarkerIR {
                    geometry_name: "second".to_string(),
                    marker: 2,
                },
            ],
            object_region_markers: Vec::new(),
            build_report: None,
        }),
    });
    ir.energy_terms = vec![fullmag_ir::EnergyTermIR::Exchange];

    let error = plan(&ir).expect_err("unsupported split contact must fail before native admission");
    assert!(error.reasons.iter().any(|reason| reason.contains("fem_shared_domain_object_contact_unsupported")));
}

#[test]
fn fem_plan_four_body_shared_domain_populates_region_materials_on_cuda() {
    // Reproducer for: "ambiguous FEM magnetic region contract: mesh uses
    // multiple non-zero element markers {1, 2, 3, 4} without region_materials"
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fem;
    ir.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({"device": "cuda", "device_index": 0}),
    );

    // Add 3 more bodies (bootstrap already has 1)
    for idx in 1..4u32 {
        let geom_name = format!("nanoflower_{idx}_geom");
        let magnet_name = format!("nanoflower_{idx}");
        ir.geometry.entries.push(GeometryEntryIR::Box {
            name: geom_name.clone(),
            size: [1.0, 1.0, 1.0],
        });
        ir.regions.push(fullmag_ir::RegionIR {
            name: magnet_name.clone(),
            geometry: geom_name.clone(),
        });
        ir.magnets.push(fullmag_ir::MagnetIR {
            object_id: None,
            name: magnet_name.clone(),
            region: magnet_name.clone(),
            material: "Py".to_string(),
            initial_magnetization: Some(InitialMagnetizationIR::Uniform {
                value: [0.0, 0.0, 1.0],
            }),
            absorbing_boundary: None,
        });
    }

    // Rename the bootstrap body for consistency
    ir.geometry.entries[0] = GeometryEntryIR::Box {
        name: "nanoflower_0_geom".to_string(),
        size: [1.0, 1.0, 1.0],
    };
    ir.regions[0] = fullmag_ir::RegionIR {
        name: "strip".to_string(),
        geometry: "nanoflower_0_geom".to_string(),
    };
    ir.magnets[0].initial_magnetization = Some(InitialMagnetizationIR::Uniform {
        value: [0.0, 0.0, 1.0],
    });

    // Build a shared-domain mesh with 4 bodies + air
    // 5 tets: 4 magnetic (markers 1,2,3,4) + 1 air (marker 0)
    // Distinct magnetic bodies have disjoint volume faces; only the first
    // body shares a face with air. This fixture tests material ownership,
    // without relying on the unsupported split-contact native contract.
    let mut nodes = Vec::new();
    let mut elements = Vec::new();
    for body in 0..4_u32 {
        let x = f64::from(body) * 3.0;
        nodes.extend([[x, 0.0, 0.0], [x + 1.0, 0.0, 0.0], [x, 1.0, 0.0], [x, 0.0, 1.0]]);
        let first = body * 4;
        elements.push([first, first + 1, first + 2, first + 3]);
    }
    nodes.push([0.0, 0.0, -1.0]);
    elements.push([0, 2, 1, 16]);
    let element_markers = vec![1, 2, 3, 4, 0];

    ir.geometry_assets = Some(fullmag_ir::GeometryAssetsIR {
        fdm_grid_assets: vec![],
        fem_mesh_assets: vec![],
        fem_domain_mesh_asset: Some(fullmag_ir::FemDomainMeshAssetIR {
            mesh_source: None,
            mesh: Some(fullmag_ir::MeshIR {
                mesh_name: "study_domain".to_string(),
                nodes,
                cells: fullmag_ir::FemConnectivityIR::from_tet4(elements),
                element_markers,
                facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![[0, 1, 2]]),
                boundary_markers: vec![1],
                periodic_boundary_pairs: Vec::new(),
                periodic_node_pairs: Vec::new(),
                per_domain_quality: std::collections::HashMap::new(),
            }),
            region_markers: vec![
                fullmag_ir::FemDomainRegionMarkerIR {
                    geometry_name: "nanoflower_0_geom".to_string(),
                    marker: 1,
                },
                fullmag_ir::FemDomainRegionMarkerIR {
                    geometry_name: "nanoflower_1_geom".to_string(),
                    marker: 2,
                },
                fullmag_ir::FemDomainRegionMarkerIR {
                    geometry_name: "nanoflower_2_geom".to_string(),
                    marker: 3,
                },
                fullmag_ir::FemDomainRegionMarkerIR {
                    geometry_name: "nanoflower_3_geom".to_string(),
                    marker: 4,
                },
            ],
            object_region_markers: Vec::new(),
            build_report: None,
        }),
    });
    ir.energy_terms = vec![fullmag_ir::EnergyTermIR::Exchange];

    let planned = plan(&ir).expect("4-body shared-domain FEM should plan on CUDA");
    let BackendPlanIR::Fem(fem) = planned.backend_plan else {
        panic!("expected FEM plan");
    };

    // Must have 4 object segments + implicit air
    assert!(
        fem.object_segments.len() >= 4,
        "expected >=4 object_segments, got {}",
        fem.object_segments.len()
    );
    // Must have region_materials so the runner knows which markers are magnetic
    assert_eq!(
        fem.region_materials.len(),
        4,
        "expected 4 region_materials, got {}: {:?}",
        fem.region_materials.len(),
        fem.region_materials
    );
}

#[test]
fn random_seeded_generates_correct_count() {
    let vectors = generate_random_unit_vectors(42, 100);
    assert_eq!(vectors.len(), 100);
    for v in &vectors {
        let norm = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        assert!((norm - 1.0).abs() < 1e-10, "vector not unit: norm={}", norm);
    }
}

#[test]
fn inactive_term_output_is_rejected_for_execution() {
    let mut ir = ProblemIR::bootstrap_example();
    let mut outputs = ir.study.sampling().outputs.clone();
    outputs.push(OutputIR::Field {
        name: "H_demag".to_string(),
        every_seconds: 1e-12,
    });
    ir.study = fullmag_ir::StudyIR::TimeEvolution {
        dynamics: ir.study.dynamics().clone(),
        sampling: fullmag_ir::SamplingIR {
            table_autosave: None,
            stage_autosave: None,
            outputs,
        },
        mechanics: None,
    };

    let err = plan(&ir).expect_err("output requiring inactive term should be rejected");
    assert!(err
        .reasons
        .iter()
        .any(|reason| reason.contains("requires Demag()")));
}

fn attach_unit_fem_domain_mesh(ir: &mut ProblemIR) {
    ir.geometry_assets = Some(fullmag_ir::GeometryAssetsIR {
        fdm_grid_assets: vec![],
        fem_mesh_assets: vec![],
        fem_domain_mesh_asset: Some(fullmag_ir::FemDomainMeshAssetIR {
            mesh_source: None,
            mesh: Some(fullmag_ir::MeshIR {
                mesh_name: "strip".to_string(),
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
            }),
            region_markers: vec![fullmag_ir::FemDomainRegionMarkerIR {
                geometry_name: "strip".to_string(),
                marker: 1,
            }],
            object_region_markers: Vec::new(),
            build_report: None,
        }),
    });
}

#[test]
fn fem_exchange_stiffness_rejects_unsafe_fixed_step_in_strict_mode() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fem;
    attach_unit_fem_domain_mesh(&mut ir);
    let mesh = ir
        .geometry_assets
        .as_mut()
        .and_then(|assets| assets.fem_domain_mesh_asset.as_mut())
        .and_then(|asset| asset.mesh.as_mut())
        .expect("unit FEM domain mesh");
    for node in &mut mesh.nodes {
        for coordinate in node {
            *coordinate *= 1.0e-9;
        }
    }
    if let fullmag_ir::StudyIR::TimeEvolution {
        dynamics: fullmag_ir::DynamicsIR::Llg { fixed_timestep, .. },
        ..
    } = &mut ir.study
    {
        *fixed_timestep = Some(1.0e-12);
    } else {
        panic!("bootstrap example must use LLG time evolution");
    }

    let error = plan(&ir).expect_err("strict FEM planning must reject an unsafe fixed step");
    assert!(error.reasons.iter().any(|reason| {
        reason.contains("FEM-CPU-NUM-002")
            && reason.contains("exceeds conservative exchange limit")
            && reason.contains("execution_mode='strict'")
    }));
}

#[test]
fn fem_exchange_stiffness_warns_for_unsafe_fixed_step_in_extended_mode() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fem;
    ir.validation_profile.execution_mode = fullmag_ir::ExecutionMode::Extended;
    attach_unit_fem_domain_mesh(&mut ir);
    let mesh = ir
        .geometry_assets
        .as_mut()
        .and_then(|assets| assets.fem_domain_mesh_asset.as_mut())
        .and_then(|asset| asset.mesh.as_mut())
        .expect("unit FEM domain mesh");
    for node in &mut mesh.nodes {
        for coordinate in node {
            *coordinate *= 1.0e-9;
        }
    }
    if let fullmag_ir::StudyIR::TimeEvolution {
        dynamics: fullmag_ir::DynamicsIR::Llg { fixed_timestep, .. },
        ..
    } = &mut ir.study
    {
        *fixed_timestep = Some(1.0e-12);
    } else {
        panic!("bootstrap example must use LLG time evolution");
    }

    let planned = plan(&ir).expect("extended FEM planning should retain an explicit warning");
    assert!(planned.provenance.notes.iter().any(|note| {
        note.contains("FEM-CPU-NUM-002 stiffness warning")
            && note.contains("admitted only in execution_mode='extended'")
    }));
}

#[test]
fn fem_dmi_field_outputs_require_matching_dmi_terms() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fem;
    attach_unit_fem_domain_mesh(&mut ir);
    ir.study = fullmag_ir::StudyIR::TimeEvolution {
        dynamics: ir.study.dynamics().clone(),
        sampling: fullmag_ir::SamplingIR {
            table_autosave: None,
            stage_autosave: None,
            outputs: vec![
                OutputIR::Field {
                    name: "H_dmi".to_string(),
                    every_seconds: 1e-12,
                },
                OutputIR::Field {
                    name: "H_dmi_bulk".to_string(),
                    every_seconds: 1e-12,
                },
            ],
        },
        mechanics: None,
    };

    let err = plan(&ir).expect_err("DMI field outputs require active DMI terms");
    assert!(err
        .reasons
        .iter()
        .any(|reason| reason.contains("field output 'H_dmi' requires InterfacialDmi")));
    assert!(err
        .reasons
        .iter()
        .any(|reason| reason.contains("field output 'H_dmi_bulk' requires BulkDmi")));
}

#[test]
fn rotated_interfacial_dmi_plans_for_fdm_cpu_and_cuda_time_domain() {
    for device in [None, Some("cuda")] {
        let mut ir = ProblemIR::bootstrap_example();
        ir.backend_policy.requested_backend = BackendTarget::Fdm;
        ir.energy_terms = vec![
            EnergyTermIR::Exchange,
            EnergyTermIR::RotatedInterfacialDmi { d: 3.0e-3, object_ids: None },
        ];
        if let Some(device) = device {
            ir.problem_meta.runtime_metadata.insert(
                "runtime_selection".to_string(),
                serde_json::json!({"device": device, "device_index": 0}),
            );
        }

        let planned = plan(&ir).expect("rotated DMI must plan for FDM time-domain");
        let BackendPlanIR::Fdm(fdm) = planned.backend_plan else {
            panic!("expected FDM plan");
        };
        assert_eq!(fdm.rotated_interfacial_dmi, Some(3.0e-3));
    }
}

#[test]
fn rotated_interfacial_dmi_plans_for_fem_cpu_and_gpu_time_domain() {
    for device in ["cpu", "gpu"] {
        let mut ir = ProblemIR::bootstrap_example();
        ir.backend_policy.requested_backend = BackendTarget::Fem;
        attach_unit_fem_domain_mesh(&mut ir);
        ir.energy_terms = vec![
            EnergyTermIR::Exchange,
            EnergyTermIR::RotatedInterfacialDmi { d: 3.0e-3, object_ids: None },
        ];
        ir.problem_meta.runtime_metadata.insert(
            "runtime_selection".to_string(),
            serde_json::json!({"device": device, "precision": "double"}),
        );

        let planned = plan(&ir).expect("rotated DMI must plan for FEM time-domain");
        let BackendPlanIR::Fem(fem) = planned.backend_plan else {
            panic!("expected FEM plan");
        };
        assert_eq!(fem.rotated_interfacial_dmi, Some(3.0e-3));
    }
}

#[test]
fn rotated_interfacial_dmi_rejects_open_boundary_without_exchange() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fdm;
    ir.energy_terms = vec![EnergyTermIR::RotatedInterfacialDmi { d: 3.0e-3, object_ids: None }];

    let error = plan(&ir).expect_err("open-boundary rotated DMI requires exchange");
    assert!(error.reasons.iter().any(|reason| {
        reason.contains("RotatedInterfacialDmi")
            && reason.contains("open magnetic boundaries")
            && reason.contains("Exchange")
    }));
}

#[test]
fn rotated_interfacial_dmi_rejects_active_mask_boundary_without_exchange() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fdm;
    ir.geometry.entries = vec![GeometryEntryIR::ImportedGeometry {
        name: "strip".to_string(),
        source: "strip.stl".to_string(),
        format: "stl".to_string(),
        scale: fullmag_ir::ImportedGeometryScaleIR::Uniform(1.0),
    }];
    ir.regions[0].geometry = "strip".to_string();
    ir.geometry_assets = Some(fullmag_ir::GeometryAssetsIR {
        fdm_grid_assets: vec![fullmag_ir::FdmGridAssetIR {
            geometry_name: "strip".to_string(),
            cells: [2, 1, 1],
            cell_size: [2e-9, 2e-9, 2e-9],
            origin: [0.0, 0.0, 0.0],
            active_mask: vec![true, false],
        }],
        fem_mesh_assets: vec![],
        fem_domain_mesh_asset: None,
    });
    ir.energy_terms = vec![EnergyTermIR::RotatedInterfacialDmi { d: 3.0e-3, object_ids: None }];

    let error = plan(&ir).expect_err("active-mask rotated DMI requires exchange");
    assert!(error.reasons.iter().any(|reason| {
        reason.contains("RotatedInterfacialDmi")
            && reason.contains("active-mask material boundary")
            && reason.contains("Exchange")
    }));
}

#[test]
fn rotated_interfacial_dmi_rejects_zero_resolved_aex_on_open_boundary() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fdm;
    ir.energy_terms = vec![
        EnergyTermIR::Exchange,
        EnergyTermIR::RotatedInterfacialDmi { d: 3.0e-3, object_ids: None },
    ];
    ir.materials[0].exchange_stiffness = 0.0;

    let error = plan(&ir).expect_err("zero boundary Aex must fail closed for rotated DMI");
    assert!(
        error.reasons.iter().any(|reason| {
            reason.contains("RotatedInterfacialDmi")
                && reason.contains("resolved Aex")
                && reason.contains("active boundary")
        }),
        "unexpected planner reasons: {:?}",
        error.reasons
    );
}

#[test]
fn rotated_interfacial_dmi_zero_is_noop_for_open_boundary_validation() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fdm;
    ir.energy_terms = vec![EnergyTermIR::RotatedInterfacialDmi { d: 0.0, object_ids: None }];
    ir.materials[0].exchange_stiffness = 0.0;
    if let fullmag_ir::StudyIR::TimeEvolution { sampling, .. } = &mut ir.study {
        sampling.outputs.clear();
    }

    let planned = plan(&ir).expect("zero rotated DMI must not require an open-boundary stencil");
    let BackendPlanIR::Fdm(fdm) = planned.backend_plan else {
        panic!("expected a single-grid FDM plan");
    };
    assert_eq!(fdm.rotated_interfacial_dmi, Some(0.0));
}

#[test]
fn rotated_interfacial_dmi_allows_zero_resolved_aex_away_from_open_boundary() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fdm;
    ir.energy_terms = vec![
        EnergyTermIR::Exchange,
        EnergyTermIR::RotatedInterfacialDmi { d: 3.0e-3, object_ids: None },
    ];
    ir.material_parameter_fields
        .push(fullmag_ir::MaterialParameterAssignmentIR {
            assignment_id: "central_zero_aex".to_string(),
            owner_object: "strip".to_string(),
            region_id: None,
            parameter: fullmag_ir::MaterialParameterNameIR::Aex,
            value: fullmag_ir::MaterialParameterFieldIR::Radial {
                center: [0.0, 0.0, 0.0],
                radius: 1.9e-9,
                inside: 0.0,
                outside: 13.0e-12,
                frame: fullmag_ir::RegionFrameIR::Object,
                unit: Some("J/m".to_string()),
            },
            priority: 10,
            conflict_policy: fullmag_ir::RegionConflictPolicyIR::Error,
        });

    let planned = plan(&ir).expect("zero Aex away from an open boundary must be legal");
    let BackendPlanIR::Fdm(fdm) = planned.backend_plan else {
        panic!("expected a single-grid FDM plan");
    };
    let aex = fdm
        .material
        .a_field
        .as_ref()
        .expect("non-uniform Aex field must be retained in the plan");
    assert!(
        aex.iter().any(|value| *value == 0.0),
        "fixture must contain a zero-Aex interior cell"
    );
    assert!(
        aex.iter().any(|value| *value > 0.0),
        "fixture must contain positive boundary Aex cells"
    );
}

#[test]
fn rotated_interfacial_dmi_rejects_zero_resolved_aex_on_active_mask_boundary() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fdm;
    ir.geometry.entries = vec![GeometryEntryIR::ImportedGeometry {
        name: "strip".to_string(),
        source: "strip.stl".to_string(),
        format: "stl".to_string(),
        scale: fullmag_ir::ImportedGeometryScaleIR::Uniform(1.0),
    }];
    ir.regions[0].geometry = "strip".to_string();
    ir.geometry_assets = Some(fullmag_ir::GeometryAssetsIR {
        fdm_grid_assets: vec![fullmag_ir::FdmGridAssetIR {
            geometry_name: "strip".to_string(),
            cells: [3, 1, 1],
            cell_size: [2e-9, 2e-9, 2e-9],
            origin: [0.0, 0.0, 0.0],
            active_mask: vec![true, false, true],
        }],
        fem_mesh_assets: vec![],
        fem_domain_mesh_asset: None,
    });
    ir.pbc = Some(fullmag_ir::FdmPeriodicityIR {
        axes: [
            fullmag_ir::AxisBoundary::Periodic,
            fullmag_ir::AxisBoundary::Periodic,
            fullmag_ir::AxisBoundary::Periodic,
        ],
        demag: fullmag_ir::FdmDemagPeriodicityIR::Open,
        image_counts: None,
    });
    ir.energy_terms = vec![
        EnergyTermIR::Exchange,
        EnergyTermIR::RotatedInterfacialDmi { d: 3.0e-3, object_ids: None },
    ];
    ir.materials[0].exchange_stiffness = 0.0;

    let error = plan(&ir).expect_err("zero Aex at an active-mask boundary must fail closed");
    assert!(
        error.reasons.iter().any(|reason| {
            reason.contains("RotatedInterfacialDmi")
                && reason.contains("active-mask boundaries")
                && reason.contains("resolved Aex")
        }),
        "unexpected planner reasons: {:?}",
        error.reasons
    );
}

#[test]
fn rotated_interfacial_dmi_allows_zero_resolved_aex_on_fully_periodic_grid() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fdm;
    ir.pbc = Some(fullmag_ir::FdmPeriodicityIR {
        axes: [
            fullmag_ir::AxisBoundary::Periodic,
            fullmag_ir::AxisBoundary::Periodic,
            fullmag_ir::AxisBoundary::Periodic,
        ],
        demag: fullmag_ir::FdmDemagPeriodicityIR::Open,
        image_counts: None,
    });
    ir.energy_terms = vec![
        EnergyTermIR::Exchange,
        EnergyTermIR::RotatedInterfacialDmi { d: 3.0e-3, object_ids: None },
    ];
    ir.materials[0].exchange_stiffness = 0.0;

    let planned = plan(&ir).expect("a fully periodic grid has no natural open boundary");
    let BackendPlanIR::Fdm(fdm) = planned.backend_plan else {
        panic!("expected a single-grid FDM plan");
    };
    assert!(
        fdm.material
            .a_field
            .as_ref()
            .is_none_or(|field| field.iter().all(|value| *value == 0.0)),
        "uniform zero Aex should remain represented as the material constant"
    );
}

#[test]
fn rotated_interfacial_dmi_allows_zero_resolved_aex_with_open_film_surfaces() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fdm;
    ir.pbc = Some(fullmag_ir::FdmPeriodicityIR {
        axes: [
            fullmag_ir::AxisBoundary::Periodic,
            fullmag_ir::AxisBoundary::Periodic,
            fullmag_ir::AxisBoundary::Open,
        ],
        demag: fullmag_ir::FdmDemagPeriodicityIR::Open,
        image_counts: None,
    });
    ir.energy_terms = vec![
        fullmag_ir::EnergyTermIR::Exchange,
        fullmag_ir::EnergyTermIR::RotatedInterfacialDmi { d: 3.0e-3, object_ids: None },
    ];
    ir.materials[0].exchange_stiffness = 0.0;

    let planned =
        plan(&ir).expect("zero in-plane Aex is legal when only the film surfaces are open");
    let BackendPlanIR::Fdm(fdm) = planned.backend_plan else {
        panic!("expected a single-grid FDM plan");
    };
    assert_eq!(fdm.rotated_interfacial_dmi, Some(3.0e-3));
}

#[test]
fn multilayer_rotated_interfacial_dmi_rejects_zero_resolved_aex_on_open_boundary() {
    let mut ir = stacked_two_body_multilayer_problem();
    ir.energy_terms = vec![
        fullmag_ir::EnergyTermIR::Exchange,
        fullmag_ir::EnergyTermIR::RotatedInterfacialDmi { d: 3.0e-3, object_ids: None },
    ];
    ir.materials[0].exchange_stiffness = 0.0;

    let error = plan(&ir).expect_err("zero multilayer boundary Aex must fail closed");
    assert!(
        error.reasons.iter().any(|reason| {
            reason.contains("RotatedInterfacialDmi")
                && reason.contains("resolved Aex")
                && reason.contains("active boundary")
        }),
        "unexpected multilayer planner reasons: {:?}",
        error.reasons
    );
}

#[test]
fn multilayer_rotated_interfacial_dmi_accepts_positive_open_boundary_aex() {
    let mut ir = stacked_two_body_multilayer_problem();
    ir.energy_terms = vec![
        fullmag_ir::EnergyTermIR::Exchange,
        fullmag_ir::EnergyTermIR::RotatedInterfacialDmi { d: 3.0e-3, object_ids: None },
    ];

    let planned = plan(&ir).expect("positive multilayer boundary Aex must remain legal");
    let BackendPlanIR::FdmMultilayer(multilayer) = planned.backend_plan else {
        panic!("expected a multilayer FDM plan");
    };
    assert_eq!(multilayer.rotated_interfacial_dmi, Some(3.0e-3));
}

#[test]
fn fem_zero_rotated_interfacial_dmi_is_preserved_without_exchange() {
    for d in [0.0_f64, -0.0_f64] {
        let mut ir = ProblemIR::bootstrap_example();
        ir.backend_policy.requested_backend = BackendTarget::Fem;
        attach_unit_fem_domain_mesh(&mut ir);
        ir.energy_terms = vec![EnergyTermIR::RotatedInterfacialDmi { d, object_ids: None }];
        ir.study.sampling_mut().outputs = vec![OutputIR::Field {
            name: "m".to_string(),
            every_seconds: 1e-12,
        }];

        let planned = plan(&ir).expect("zero rotated DMI is a no-op at open boundaries");
        let BackendPlanIR::Fem(fem) = planned.backend_plan else {
            panic!("expected FEM plan");
        };
        assert!(!fem.enable_exchange);
        assert_eq!(fem.rotated_interfacial_dmi.unwrap().to_bits(), d.to_bits());
    }
}

#[test]
fn fem_rotated_interfacial_dmi_rejects_periodic_node_pairs() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fem;
    attach_unit_fem_domain_mesh(&mut ir);
    let mesh = ir
        .geometry_assets
        .as_mut()
        .and_then(|assets| assets.fem_domain_mesh_asset.as_mut())
        .and_then(|asset| asset.mesh.as_mut())
        .expect("unit FEM domain mesh");
    mesh.facets = fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![[0, 2, 3], [1, 2, 3]]);
    mesh.boundary_markers = vec![10, 11];
    mesh.periodic_boundary_pairs = vec![fullmag_ir::MeshPeriodicBoundaryPairIR {
        pair_id: "x_periodic".to_string(),
        source_marker: None,
        destination_marker: None,
        marker_a: 10,
        marker_b: 11,
        translation: Some([1.0, 0.0, 0.0]),
        tolerance: Some(1e-12),
        axis_hint: Some("x".to_string()),
        orientation: None,
        pairing_policy: None,
    }];
    mesh.periodic_node_pairs = vec![fullmag_ir::MeshPeriodicNodePairIR {
        pair_id: "x_periodic".to_string(),
        node_a: 0,
        node_b: 1,
    }];
    ir.pbc = Some(fullmag_ir::FdmPeriodicityIR {
        axes: [
            fullmag_ir::AxisBoundary::Periodic,
            fullmag_ir::AxisBoundary::Open,
            fullmag_ir::AxisBoundary::Open,
        ],
        demag: fullmag_ir::FdmDemagPeriodicityIR::Open,
        image_counts: None,
    });
    ir.energy_terms = vec![
        EnergyTermIR::Exchange,
        EnergyTermIR::RotatedInterfacialDmi { d: 3.0e-3, object_ids: None },
    ];

    let error = plan(&ir).expect_err("periodic FEM rotated DMI must fail closed");
    assert!(error.reasons.iter().any(|reason| {
        reason.contains("FEM RotatedInterfacialDmi")
            && reason.contains("periodic node pairs")
            && reason.contains("periodic node classes")
    }));
}

#[test]
fn rotated_interfacial_dmi_rejects_mixed_dmi_energy_channels() {
    for conventional in [
        EnergyTermIR::InterfacialDmi {
            d: 1.0e-3,
            interface_normal: None,
            interface_normal_field: None,
        },
        EnergyTermIR::BulkDmi { d: 1.0e-3 },
    ] {
        let mut ir = ProblemIR::bootstrap_example();
        ir.energy_terms = vec![
            EnergyTermIR::Exchange,
            conventional,
            EnergyTermIR::RotatedInterfacialDmi { d: 3.0e-3, object_ids: None },
        ];
        let error = plan(&ir).expect_err("mixed DMI must fail closed");
        assert!(error
            .reasons
            .iter()
            .any(|reason| reason.contains("cannot be combined")));
    }
}

#[test]
fn fem_rotated_interfacial_dmi_ignores_unreferenced_material_dmi() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fem;
    attach_unit_fem_domain_mesh(&mut ir);
    ir.energy_terms = vec![
        EnergyTermIR::Exchange,
        EnergyTermIR::RotatedInterfacialDmi { d: 3.0e-3, object_ids: None },
    ];
    let mut unused_material = ir.materials[0].clone();
    unused_material.name = "unused".to_string();
    unused_material.interfacial_dmi = Some(1.0e-3);
    ir.materials.push(unused_material);

    let planned = plan(&ir).expect(
        "an unreferenced conventional material DMI must not conflict with active FEM rotated DMI",
    );
    let BackendPlanIR::Fem(fem) = planned.backend_plan else {
        panic!("expected FEM plan");
    };
    assert_eq!(fem.rotated_interfacial_dmi, Some(3.0e-3));
    assert_eq!(fem.interfacial_dmi, None);
}

#[test]
fn fem_rotated_dmi_field_outputs_fail_until_materialized() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fem;
    attach_unit_fem_domain_mesh(&mut ir);
    ir.energy_terms = vec![
        EnergyTermIR::Exchange,
        EnergyTermIR::RotatedInterfacialDmi { d: 3.0e-3, object_ids: None },
    ];
    ir.study = fullmag_ir::StudyIR::TimeEvolution {
        dynamics: ir.study.dynamics().clone(),
        sampling: fullmag_ir::SamplingIR {
            table_autosave: None,
            stage_autosave: None,
            outputs: vec![OutputIR::Field {
                name: "H_rotated_dmi".to_string(),
                every_seconds: 1e-12,
            }],
        },
        mechanics: None,
    };

    let error = plan(&ir).expect_err("FEM rotated DMI field is not materialized");
    assert!(error
        .reasons
        .iter()
        .any(|reason| reason.contains("H_rotated_dmi")));
}

#[test]
fn fem_rotated_dmi_energy_output_is_allowed_without_rotated_field_materialization() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fem;
    attach_unit_fem_domain_mesh(&mut ir);
    ir.energy_terms = vec![
        EnergyTermIR::Exchange,
        EnergyTermIR::RotatedInterfacialDmi { d: 3.0e-3, object_ids: None },
    ];
    ir.study = fullmag_ir::StudyIR::TimeEvolution {
        dynamics: ir.study.dynamics().clone(),
        sampling: fullmag_ir::SamplingIR {
            table_autosave: None,
            stage_autosave: None,
            outputs: vec![OutputIR::Scalar {
                name: "E_rotated_dmi".to_string(),
                every_seconds: 1e-12,
            }],
        },
        mechanics: None,
    };

    let planned = plan(&ir).expect(
        "FEM must allow the global rotated-DMI energy output even when H_rotated_dmi is not materialized",
    );
    let BackendPlanIR::Fem(fem) = planned.backend_plan else {
        panic!("expected FEM plan");
    };
    assert_eq!(fem.rotated_interfacial_dmi, Some(3.0e-3));
}

#[test]
fn rotated_dmi_energy_density_snapshot_is_rejected_until_scalar_field_scheduling_exists() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.energy_terms = vec![
        EnergyTermIR::Exchange,
        EnergyTermIR::RotatedInterfacialDmi { d: 3.0e-3, object_ids: None },
    ];
    ir.study = fullmag_ir::StudyIR::TimeEvolution {
        dynamics: ir.study.dynamics().clone(),
        sampling: fullmag_ir::SamplingIR {
            table_autosave: None,
            stage_autosave: None,
            outputs: vec![OutputIR::Snapshot {
                field: "eden_rotated_dmi".to_string(),
                component: "3D".to_string(),
                every_seconds: 1e-12,
                layer: None,
            }],
        },
        mechanics: None,
    };

    let error = plan(&ir).expect_err(
        "rotated-DMI energy density snapshots must fail closed until scalar-field scheduling exists",
    );
    assert!(error.reasons.iter().any(|reason| {
        reason.contains("eden_rotated_dmi") && reason.contains("not executable")
    }));
}

#[test]
fn rotated_interfacial_dmi_rejects_eigen_and_frequency_domain_execution() {
    let mut frequency = fem_frequency_response_mesh_asset_problem();
    frequency
        .energy_terms
        .push(EnergyTermIR::RotatedInterfacialDmi { d: 3.0e-3, object_ids: None });
    let error = plan(&frequency).expect_err("frequency-domain rotated DMI must fail closed");
    assert!(error.reasons.iter().any(|reason| {
        reason.contains("RotatedInterfacialDmi")
            && reason.contains("not implemented for frequency-domain execution")
    }));

    let mut eigen = fem_frequency_response_mesh_asset_problem();
    eigen
        .energy_terms
        .push(EnergyTermIR::RotatedInterfacialDmi { d: 3.0e-3, object_ids: None });
    eigen.study = fullmag_ir::StudyIR::Eigenmodes {
        dynamics: eigen.study.dynamics().clone(),
        operator: fullmag_ir::EigenOperatorConfigIR {
            kind: fullmag_ir::EigenOperatorIR::LinearizedLlg,
            include_demag: false,
        },
        count: 5,
        target: fullmag_ir::EigenTargetIR::Lowest,
        equilibrium: fullmag_ir::EquilibriumSourceIR::Provided,
        k_sampling: None,
        bias_field_sweep: None,
        normalization: fullmag_ir::EigenNormalizationIR::UnitL2,
        damping_policy: fullmag_ir::EigenDampingPolicyIR::Ignore,
        spin_wave_bc: fullmag_ir::SpinWaveBoundaryConditionIR::default(),
        magnetostatic_bc: fullmag_ir::MagnetostaticBoundaryConditionIR::default(),
        sampling: fullmag_ir::SamplingIR {
            table_autosave: None,
            stage_autosave: None,
            outputs: vec![fullmag_ir::OutputIR::EigenSpectrum {
                quantity: "eigenfrequency".to_string(),
                scope: None,
                fourier_projection: None,
            }],
        },
        mode_tracking: None,
        include_mechanics: false,
        equilibrium_mechanics: None,
        mechanical_damping_policy: None,
    };
    let error = plan(&eigen).expect_err("eigen rotated DMI must fail closed");
    assert!(
        error.reasons.iter().any(|reason| {
            reason.contains("RotatedInterfacialDmi")
                && reason.contains("not implemented for eigen execution")
        }),
        "unexpected eigen rejection reasons: {:?}",
        error.reasons
    );
}

#[test]
fn rotated_interfacial_dmi_field_output_requires_active_term() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.study = fullmag_ir::StudyIR::TimeEvolution {
        dynamics: ir.study.dynamics().clone(),
        sampling: fullmag_ir::SamplingIR {
            table_autosave: None,
            stage_autosave: None,
            outputs: vec![OutputIR::Field {
                name: "H_rotated_dmi".to_string(),
                every_seconds: 1e-12,
            }],
        },
        mechanics: None,
    };

    let error = plan(&ir).expect_err("rotated DMI field requires active interaction");
    assert!(error.reasons.iter().any(|reason| {
        reason.contains("field output 'H_rotated_dmi' requires RotatedInterfacialDmi(...)")
    }));
}

#[test]
fn fem_bulk_dmi_field_output_plans_when_bulk_dmi_is_active() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fem;
    attach_unit_fem_domain_mesh(&mut ir);
    ir.energy_terms = vec![
        fullmag_ir::EnergyTermIR::Exchange,
        fullmag_ir::EnergyTermIR::BulkDmi { d: 2.0e-3 },
    ];
    ir.study = fullmag_ir::StudyIR::TimeEvolution {
        dynamics: ir.study.dynamics().clone(),
        sampling: fullmag_ir::SamplingIR {
            table_autosave: None,
            stage_autosave: None,
            outputs: vec![OutputIR::Field {
                name: "H_dmi_bulk".to_string(),
                every_seconds: 1e-12,
            }],
        },
        mechanics: None,
    };

    let planned = plan(&ir).expect("active bulk DMI should allow H_dmi_bulk field output");
    let BackendPlanIR::Fem(fem) = planned.backend_plan else {
        panic!("expected FEM plan");
    };
    assert_eq!(fem.bulk_dmi, Some(2.0e-3));
}

#[test]
fn fem_material_dmi_constants_lower_to_native_plan() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fem;
    attach_unit_fem_domain_mesh(&mut ir);
    ir.materials[0].interfacial_dmi = Some(-1.5e-3);
    ir.materials[0].bulk_dmi = Some(2.5e-3);
    ir.study = fullmag_ir::StudyIR::TimeEvolution {
        dynamics: ir.study.dynamics().clone(),
        sampling: fullmag_ir::SamplingIR {
            table_autosave: None,
            stage_autosave: None,
            outputs: vec![
                OutputIR::Field {
                    name: "H_dmi".to_string(),
                    every_seconds: 1e-12,
                },
                OutputIR::Field {
                    name: "H_dmi_bulk".to_string(),
                    every_seconds: 1e-12,
                },
            ],
        },
        mechanics: None,
    };

    let planned = plan(&ir).expect("material DMI constants should lower into FEM plan");
    let BackendPlanIR::Fem(fem) = planned.backend_plan else {
        panic!("expected FEM plan");
    };
    assert_eq!(fem.interfacial_dmi, Some(-1.5e-3));
    assert_eq!(fem.dmi_interface_normal, Some([0.0, 0.0, 1.0]));
    assert_eq!(fem.bulk_dmi, Some(2.5e-3));
}

#[test]
fn llg_overdamped_relaxation_lowers_to_relaxation_control() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.study = fullmag_ir::StudyIR::Relaxation {
        algorithm: fullmag_ir::RelaxationAlgorithmIR::LlgOverdamped,
        dynamics: Some(ir.study.dynamics().clone()),
        stop: fullmag_ir::RelaxStopIR {
            torque_tolerance_apm: Some(1e-3),
            energy_tolerance_j: Some(1e-12),
            max_steps: Some(250),
            max_relaxation_time_s: None,
        },
        sampling: ir.study.sampling().clone(),
        mechanics: None,
    };

    let plan = plan(&ir).expect("llg_overdamped relaxation should be plannable");
    match plan.backend_plan {
        BackendPlanIR::Fdm(fdm) => {
            let control = fdm.relaxation.expect("relaxation control");
            assert_eq!(
                control.algorithm,
                fullmag_ir::RelaxationAlgorithmIR::LlgOverdamped
            );
            assert_eq!(control.stop.max_steps, Some(250));
            assert_eq!(control.stop.energy_tolerance_j, Some(1e-12));
        }
        _ => panic!("expected FDM plan"),
    }
}

fn mixed_poisson_gpu_problem() -> ProblemIR {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fem;
    ir.problem_meta.runtime_metadata.insert(
        "runtime_selection".into(),
        serde_json::json!({"device": "gpu"}),
    );
    ir.air_box_policy = Some(fullmag_ir::AirBoxPolicyIR {
        boundary_marker: Some(99),
        ..Default::default()
    });
    attach_unit_fem_domain_mesh(&mut ir);
    ir.geometry_assets
        .as_mut()
        .and_then(|assets| assets.fem_domain_mesh_asset.as_mut())
        .unwrap()
        .mesh = Some(certified_airbox_test_mesh(99));
    ir.energy_terms.push(fullmag_ir::EnergyTermIR::Demag {
        realization: fullmag_ir::RequestedFemDemagIR::PoissonRobin,
    });
    let fem = ir.backend_policy
        .discretization_hints
        .as_mut()
        .and_then(|hints| hints.fem.as_mut())
        .unwrap();
    fem.demag_solver_policy = Some(fullmag_ir::FemLinearSolverPolicy {
        gpu_strategy: "cudss_fp32".into(),
        rtol: 1e-12,
        ..Default::default()
    });
    ir
}

#[test]
fn cudss_fp32_preserves_double_state_for_gpu_poisson_time_evolution_and_relaxation() {
    let time = mixed_poisson_gpu_problem();
    let mut relax = time.clone();
    relax.study = fem_demag_relaxation_policy_ir(
        fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb,
    )
    .study;
    *relax.energy_terms.last_mut().unwrap() = fullmag_ir::EnergyTermIR::Demag {
        realization: fullmag_ir::RequestedFemDemagIR::PoissonDirichlet,
    };
    for ir in [time, relax] {
        let BackendPlanIR::Fem(fem) = plan(&ir).expect("GPU Poisson").backend_plan else {
            panic!("expected FEM plan");
        };
        assert_eq!(fem.precision, fullmag_ir::ExecutionPrecision::Double);
        assert_eq!(fem.demag_solver_policy.unwrap().gpu_strategy, "cudss_fp32");
    }
}

#[test]
fn cudss_fp32_rejects_implicit_gpu_and_studies_without_device_poisson() {
    let reject = |ir: ProblemIR| {
        let error = plan(&ir).expect_err("must reject unsupported cudss_fp32");
        assert!(error.reasons.iter().any(|r| r.contains("cudss_fp32")), "{error:?}");
    };
    for device in ["auto", "cpu"] {
        let mut ir = mixed_poisson_gpu_problem();
        ir.problem_meta.runtime_metadata.insert(
            "runtime_selection".into(),
            serde_json::json!({"device": device}),
        );
        ir.problem_meta.runtime_metadata.insert(
            "runtime_device_override".into(),
            serde_json::json!({"device": "gpu"}),
        );
        reject(ir);
    }
    let mut ir = mixed_poisson_gpu_problem();
    ir.energy_terms = vec![fullmag_ir::EnergyTermIR::Exchange];
    reject(ir.clone());
    ir.energy_terms.push(fullmag_ir::EnergyTermIR::Demag {
        realization: fullmag_ir::RequestedFemDemagIR::FredkinKoehler,
    });
    reject(ir);
    let mut ir = mixed_poisson_gpu_problem();
    ir.backend_policy.requested_backend = BackendTarget::Auto;
    reject(ir);
    let mut ir = mixed_poisson_gpu_problem();
    ir.validation_profile.execution_mode = fullmag_ir::ExecutionMode::Extended;
    reject(ir);
    let mut ir = mixed_poisson_gpu_problem();
    ir.backend_policy.execution_precision = fullmag_ir::ExecutionPrecision::Single;
    reject(ir);
    let mut ir = mixed_poisson_gpu_problem();
    ir.problem_meta.runtime_metadata.insert(
        "runtime_selection".into(),
        serde_json::json!({"device": "gpu", "precision": "single"}),
    );
    reject(ir);
    let mut ir = mixed_poisson_gpu_problem();
    ir.study = fem_eigen_shared_domain_open_airbox_test_problem(false).study;
    reject(ir);
}

fn fem_demag_relaxation_policy_ir(algorithm: fullmag_ir::RelaxationAlgorithmIR) -> ProblemIR {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fem;
    ir.validation_profile.execution_mode = fullmag_ir::ExecutionMode::Extended;
    attach_unit_fem_domain_mesh(&mut ir);
    ir.energy_terms.push(fullmag_ir::EnergyTermIR::Demag {
        realization: fullmag_ir::RequestedFemDemagIR::FredkinKoehler,
    });
    ir.study = fullmag_ir::StudyIR::Relaxation {
        algorithm,
        dynamics: (algorithm == fullmag_ir::RelaxationAlgorithmIR::LlgOverdamped)
            .then(|| ir.study.dynamics().clone()),
        stop: fullmag_ir::RelaxStopIR {
            torque_tolerance_apm: Some(1e-3),
            energy_tolerance_j: None,
            max_steps: Some(10),
            max_relaxation_time_s: None,
        },
        sampling: ir.study.sampling().clone(),
        mechanics: None,
    };
    ir
}

#[test]
fn fem_demag_direct_minimizer_resolves_missing_solver_policy_to_armijo_accuracy() {
    for algorithm in [
        fullmag_ir::RelaxationAlgorithmIR::NonlinearCg,
        fullmag_ir::RelaxationAlgorithmIR::TangentPlaneImplicit,
    ] {
        let planned = plan(&fem_demag_relaxation_policy_ir(algorithm))
            .expect("missing FEM demag policy must resolve for a direct minimizer");
        let BackendPlanIR::Fem(fem) = planned.backend_plan else {
            panic!("expected FEM plan");
        };
        let policy = fem
            .demag_solver_policy
            .expect("direct minimizer must carry its resolved demag policy");
        assert_eq!(policy.rtol, 1.0e-12, "algorithm={algorithm:?}");
        assert!(planned.provenance.notes.iter().any(|note| {
            note.contains("requested=default") && note.contains("resolved_rtol=1.000000e-12")
        }));
    }
}

#[test]
fn fem_demag_projected_gradient_bb_resolves_strict_armijo_policy() {
    let planned = plan(&fem_demag_relaxation_policy_ir(
        fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb,
    ))
    .expect("FEM PG-BB with qualified demag must plan successfully");
    let BackendPlanIR::Fem(fem) = planned.backend_plan else {
        panic!("expected FEM plan");
    };
    assert_eq!(
        fem.demag_solver_policy.expect("resolved demag policy").rtol,
        1.0e-12
    );
    assert!(planned.provenance.notes.iter().any(|note| {
        note.contains("projected_gradient_bb") && note.contains("resolved_rtol=1.000000e-12")
    }));
}

#[test]
fn fem_demag_direct_minimizer_rejects_explicit_solver_policy_too_loose_for_armijo() {
    let mut ir = fem_demag_relaxation_policy_ir(fullmag_ir::RelaxationAlgorithmIR::NonlinearCg);
    ir.backend_policy
        .discretization_hints
        .as_mut()
        .and_then(|hints| hints.fem.as_mut())
        .expect("FEM hints")
        .demag_solver_policy = Some(fullmag_ir::FemLinearSolverPolicy {
        rtol: 1.0e-8,
        ..Default::default()
    });

    let error = plan(&ir).expect_err("loose explicit demag policy must fail before runtime");
    assert!(error.reasons.iter().any(|reason| {
        reason.contains("nonlinear_cg")
            && reason.contains("demag_solver_policy.rtol")
            && reason.contains("1e-12")
            && reason.contains("strict Armijo")
    }));
}

#[test]
fn fem_demag_llg_keeps_global_missing_and_explicit_solver_policy_semantics() {
    let missing = plan(&fem_demag_relaxation_policy_ir(
        fullmag_ir::RelaxationAlgorithmIR::LlgOverdamped,
    ))
    .expect("LLG FEM demag default remains valid");
    let BackendPlanIR::Fem(missing_fem) = missing.backend_plan else {
        panic!("expected FEM plan");
    };
    assert!(missing_fem.demag_solver_policy.is_none());

    let mut explicit_ir =
        fem_demag_relaxation_policy_ir(fullmag_ir::RelaxationAlgorithmIR::LlgOverdamped);
    explicit_ir
        .backend_policy
        .discretization_hints
        .as_mut()
        .and_then(|hints| hints.fem.as_mut())
        .expect("FEM hints")
        .demag_solver_policy = Some(fullmag_ir::FemLinearSolverPolicy::default());
    let explicit = plan(&explicit_ir).expect("explicit global LLG demag policy remains valid");
    let BackendPlanIR::Fem(explicit_fem) = explicit.backend_plan else {
        panic!("expected FEM plan");
    };
    assert_eq!(
        explicit_fem
            .demag_solver_policy
            .expect("explicit policy")
            .rtol,
        1.0e-8
    );
}

#[test]
fn projected_gradient_bb_is_now_plannable() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.study = fullmag_ir::StudyIR::Relaxation {
        algorithm: fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb,
        dynamics: None,
        stop: fullmag_ir::RelaxStopIR {
            torque_tolerance_apm: Some(1e-3),
            energy_tolerance_j: None,
            max_steps: Some(250),
            max_relaxation_time_s: None,
        },
        sampling: ir.study.sampling().clone(),
        mechanics: None,
    };

    let plan = plan(&ir).expect("projected_gradient_bb should now plan successfully");
    match plan.backend_plan {
        BackendPlanIR::Fdm(fdm) => {
            let control = fdm.relaxation.expect("relaxation control");
            assert_eq!(
                control.algorithm,
                fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb
            );
        }
        _ => panic!("expected FDM plan"),
    }
}

#[test]
fn nonlinear_cg_is_now_plannable() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.study = fullmag_ir::StudyIR::Relaxation {
        algorithm: fullmag_ir::RelaxationAlgorithmIR::NonlinearCg,
        dynamics: None,
        stop: fullmag_ir::RelaxStopIR {
            torque_tolerance_apm: Some(1e-3),
            energy_tolerance_j: None,
            max_steps: Some(250),
            max_relaxation_time_s: None,
        },
        sampling: ir.study.sampling().clone(),
        mechanics: None,
    };

    let plan = plan(&ir).expect("nonlinear_cg should now plan successfully");
    match plan.backend_plan {
        BackendPlanIR::Fdm(fdm) => {
            let control = fdm.relaxation.expect("relaxation control");
            assert_eq!(
                control.algorithm,
                fullmag_ir::RelaxationAlgorithmIR::NonlinearCg
            );
        }
        _ => panic!("expected FDM plan"),
    }
}

#[test]
fn direct_minimizer_rejects_relaxation_time_stop_budget() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.study = fullmag_ir::StudyIR::Relaxation {
        algorithm: fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb,
        dynamics: None,
        stop: fullmag_ir::RelaxStopIR {
            torque_tolerance_apm: Some(1e-3),
            energy_tolerance_j: None,
            max_steps: Some(250),
            max_relaxation_time_s: Some(1e-9),
        },
        sampling: ir.study.sampling().clone(),
        mechanics: None,
    };

    let err = plan(&ir).expect_err("direct minimizers do not advance physical time");
    assert!(err.reasons.iter().any(|reason| {
        reason.contains("projected_gradient_bb")
            && reason.contains("direct minimizer")
            && reason.contains("max_relaxation_time_s")
    }));
}

#[test]
fn direct_minimizer_rejects_dynamics_and_relaxation_time() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.study = fullmag_ir::StudyIR::Relaxation {
        algorithm: fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb,
        dynamics: Some(ir.study.dynamics().clone()),
        stop: fullmag_ir::RelaxStopIR {
            torque_tolerance_apm: Some(1e-3),
            energy_tolerance_j: None,
            max_steps: Some(250),
            max_relaxation_time_s: Some(1e-9),
        },
        sampling: ir.study.sampling().clone(),
        mechanics: None,
    };

    let err = plan(&ir).expect_err("direct minimizers reject LLG dynamics and time budgets");
    assert!(
        err.reasons
            .iter()
            .any(|reason| reason.contains("dynamics") && reason.contains("direct minimizer")),
        "missing direct-minimizer dynamics rejection: {:?}",
        err.reasons
    );
    assert!(
        err.reasons.iter().any(|reason| {
            reason.contains("max_relaxation_time_s") && reason.contains("direct minimizer")
        }),
        "missing direct-minimizer relaxation-time rejection: {:?}",
        err.reasons
    );
}

#[test]
fn direct_minimizer_resolves_no_integrator() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.study = fullmag_ir::StudyIR::Relaxation {
        algorithm: fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb,
        dynamics: None,
        stop: fullmag_ir::RelaxStopIR {
            torque_tolerance_apm: Some(1e-3),
            energy_tolerance_j: None,
            max_steps: Some(250),
            max_relaxation_time_s: None,
        },
        sampling: ir.study.sampling().clone(),
        mechanics: None,
    };

    let mut errors = Vec::new();
    let planned = validate::planned_study_controls(&ir, BackendTarget::Fdm, &mut errors);
    assert!(errors.is_empty(), "unexpected planner errors: {errors:?}");
    assert_eq!(planned.integrator, None);
    assert_eq!(planned.fixed_timestep, None);
    assert_eq!(planned.adaptive_timestep, None);
}

#[test]
fn direct_minimizer_final_plan_has_no_integrator() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.study = fullmag_ir::StudyIR::Relaxation {
        algorithm: fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb,
        dynamics: None,
        stop: fullmag_ir::RelaxStopIR {
            torque_tolerance_apm: Some(1e-3),
            energy_tolerance_j: None,
            max_steps: Some(250),
            max_relaxation_time_s: None,
        },
        sampling: ir.study.sampling().clone(),
        mechanics: None,
    };

    let planned = plan(&ir).expect("direct minimizer should plan");
    let BackendPlanIR::Fdm(fdm) = planned.backend_plan else {
        panic!("expected FDM plan");
    };
    let serialized = serde_json::to_value(fdm).expect("FDM plan should serialize");
    assert!(
        serialized
            .get("integrator")
            .is_none_or(serde_json::Value::is_null),
        "direct-minimizer final plans must not manufacture an integrator: {serialized}"
    );
}

#[test]
fn relaxation_rejects_zhang_li_slonczewski_sot_and_thermal() {
    let relaxation = |ir: &mut ProblemIR| {
        ir.study = fullmag_ir::StudyIR::Relaxation {
            algorithm: fullmag_ir::RelaxationAlgorithmIR::LlgOverdamped,
            dynamics: Some(ir.study.dynamics().clone()),
            stop: fullmag_ir::RelaxStopIR {
                torque_tolerance_apm: Some(1e-3),
                energy_tolerance_j: None,
                max_steps: Some(250),
                max_relaxation_time_s: None,
            },
            sampling: ir.study.sampling().clone(),
            mechanics: None,
        };
    };

    let cases = vec![
        (
            fullmag_ir::SpinTorqueModuleIR::ZhangLi {
                schema_version: None,
                id: None,
                target: None,
                formula_version: "zhang_li.legacy_fullmag.v0".to_string(),
                operator_version: None,
                current_density: Some([1e10, 0.0, 0.0]),
                current_source: None,
                degree: 0.5,
                beta: 0.1,
                lande_g: None,
            },
            "zhang_li",
        ),
        (
            fullmag_ir::SpinTorqueModuleIR::Slonczewski {
                schema_version: None,
                id: None,
                target: None,
                formula_version: "slonczewski.legacy_fullmag.v0".to_string(),
                current_density: Some([0.0, 0.0, 1e10]),
                current_source: None,
                degree: 0.5,
                spin_polarization: [0.0, 0.0, 1.0],
                stack_normal: None,
                lambda_asymmetry: 1.0,
                epsilon_prime: 0.0,
                free_layer_thickness_m: Some(1e-9),
                fixed_layer_position: Some("top".to_string()),
                time_expression: None,
                realization: None,
            },
            "slonczewski",
        ),
        (
            fullmag_ir::SpinTorqueModuleIR::PrescribedSot {
                schema_version: "prescribed_sot.v1".to_string(),
                id: "sot".to_string(),
                target: Some(fullmag_ir::RegionRefIR {
                    object_id: "strip".to_string(),
                    region_id: None,
                }),
                formula: fullmag_ir::PrescribedSotFormulaIR::FullmagV1 {
                    drive: fullmag_ir::PrescribedSotV1DriveIR::SignedScalar {
                        current_density_apm2: 1e10,
                        sigma_hat: [0.0, 1.0, 0.0],
                        envelope: None,
                    },
                    xi_dl: 0.1,
                    xi_fl: 0.0,
                    free_layer_thickness_m: 1e-9,
                },
            },
            "prescribed_sot",
        ),
    ];
    for (module, expected) in cases {
        let mut ir = ProblemIR::bootstrap_example();
        relaxation(&mut ir);
        ir.spin_torque_modules = vec![module];
        let err = plan(&ir).expect_err("direct torque must be rejected during relaxation");
        assert!(
            err.reasons
                .iter()
                .any(|reason| reason.contains(expected)
                    && reason.contains("conservative equilibrium")),
            "missing {expected} relaxation diagnostic: {:?}",
            err.reasons
        );
    }

    let mut thermal = ProblemIR::bootstrap_example();
    relaxation(&mut thermal);
    thermal.temperature = Some(300.0);
    let err = plan(&thermal).expect_err("thermal relaxation must be rejected");
    assert!(err.reasons.iter().any(|reason| {
        reason.contains("thermal noise") && reason.contains("conservative equilibrium")
    }));
}

#[test]
fn fem_canonical_zhang_li_plan_preserves_identity_and_target_masks() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fem;
    attach_unit_fem_domain_mesh(&mut ir);
    ir.spin_torque_modules = vec![fullmag_ir::SpinTorqueModuleIR::ZhangLi {
        schema_version: Some("zhang_li_torque.v1".to_string()),
        id: Some("cip".to_string()),
        target: Some(fullmag_ir::RegionRefIR {
            object_id: "strip".to_string(),
            region_id: None,
        }),
        formula_version: "zhang_li.fullmag.v1".to_string(),
        operator_version: Some("zl_central_reference_v1".to_string()),
        current_density: Some([-1e11, 0.0, 0.0]),
        current_source: None,
        degree: 0.4,
        beta: 0.02,
        lande_g: Some(1.9),
    }];

    let planned = plan(&ir).expect("canonical FEM Zhang-Li should plan");
    let BackendPlanIR::Fem(fem) = planned.backend_plan else {
        panic!("expected FEM plan");
    };
    let contract = fem
        .spin_torque_contract
        .expect("versioned FEM STT contract");
    assert_eq!(contract.formula_version, "zhang_li.fullmag.v1");
    assert_eq!(
        contract.operator_version.as_deref(),
        Some("zl_central_reference_v1")
    );
    assert_eq!(contract.lande_g, Some(1.9));
    assert_eq!(
        contract
            .target
            .as_ref()
            .map(|target| target.object_id.as_str()),
        Some("strip")
    );
    assert!(contract
        .active_node_mask
        .as_ref()
        .is_some_and(|mask| !mask.is_empty() && mask.iter().all(|selected| *selected)));
    assert!(contract
        .active_element_mask
        .as_ref()
        .is_some_and(|mask| !mask.is_empty() && mask.iter().all(|selected| *selected)));
}

#[test]
fn fem_prescribed_sot_gpu_plan_materializes_constant_envelope() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fem;
    attach_unit_fem_domain_mesh(&mut ir);
    ir.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({"device": "cuda", "device_index": 0}),
    );
    ir.spin_torque_modules = vec![fullmag_ir::SpinTorqueModuleIR::PrescribedSot {
        schema_version: "prescribed_sot.v1".to_string(),
        id: "sot_gpu".to_string(),
        target: Some(fullmag_ir::RegionRefIR {
            object_id: "strip".to_string(),
            region_id: None,
        }),
        formula: fullmag_ir::PrescribedSotFormulaIR::FullmagV1 {
            drive: fullmag_ir::PrescribedSotV1DriveIR::SignedScalar {
                current_density_apm2: 1.0e11,
                sigma_hat: [0.0, 1.0, 0.0],
                envelope: None,
            },
            xi_dl: 0.12,
            xi_fl: -0.02,
            free_layer_thickness_m: 1.5e-9,
        },
    }];

    let planned = crate::fem::plan_fem(&ir, BackendTarget::Fem)
        .expect("FEM GPU prescribed SOT should use the qualified native reference slice");
    let BackendPlanIR::Fem(fem) = planned.backend_plan else {
        panic!("expected FEM plan");
    };
    let contract = fem
        .spin_torque_contract
        .expect("versioned FEM GPU SOT contract");
    assert_eq!(contract.formula_version, "prescribed_sot.fullmag.v1");
    assert_eq!(
        contract.sot_envelope, None,
        "an omitted envelope is the canonical unit constant"
    );
}

#[test]
fn fem_stage_time_prescribed_sot_plans_and_fdm_rejects_it() {
    let mut fem_ir = ProblemIR::bootstrap_example();
    fem_ir.backend_policy.requested_backend = BackendTarget::Fem;
    attach_unit_fem_domain_mesh(&mut fem_ir);
    fem_ir.spin_torque_modules = vec![fullmag_ir::SpinTorqueModuleIR::PrescribedSot {
        schema_version: "prescribed_sot.v1".to_string(),
        id: "sot_stage".to_string(),
        target: Some(fullmag_ir::RegionRefIR {
            object_id: "strip".to_string(),
            region_id: None,
        }),
        formula: fullmag_ir::PrescribedSotFormulaIR::FullmagV1 {
            drive: fullmag_ir::PrescribedSotV1DriveIR::SignedScalar {
                current_density_apm2: 1.0e11,
                sigma_hat: [0.0, 1.0, 0.0],
                envelope: Some(fullmag_ir::TimeEnvelopeIR::Sinusoidal {
                    amplitude: 0.5,
                    frequency_hz: 1.0e12,
                    phase_rad: 0.0,
                    offset: 1.0,
                }),
            },
            xi_dl: 0.12,
            xi_fl: -0.02,
            free_layer_thickness_m: 1.5e-9,
        },
    }];

    let planned = crate::fem::plan_fem(&fem_ir, BackendTarget::Fem)
        .expect("FEM should admit the bounded stage-time SOT descriptor");
    let BackendPlanIR::Fem(fem) = planned.backend_plan else {
        panic!("expected FEM plan");
    };
    assert!(matches!(
        fem.spin_torque_contract
            .and_then(|contract| contract.sot_envelope),
        Some(fullmag_ir::TimeEnvelopeIR::Sinusoidal { .. })
    ));

    let mut fdm_ir = fem_ir;
    fdm_ir.backend_policy.requested_backend = BackendTarget::Fdm;
    let error = plan(&fdm_ir).expect_err("FDM must remain fail-closed for stage-time SOT");
    assert!(
        error.reasons.iter().any(|reason| {
            reason.contains("non-constant TimeEnvelope") && reason.contains("stage_time_execution")
        }),
        "unexpected FDM stage-time SOT reasons: {:?}",
        error.reasons
    );
}

#[test]
fn fem_prescribed_sot_cpu_plan_materializes_signed_fields_and_target_mask() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fem;
    attach_unit_fem_domain_mesh(&mut ir);
    ir.spin_torque_modules = vec![fullmag_ir::SpinTorqueModuleIR::PrescribedSot {
        schema_version: "prescribed_sot.v1".to_string(),
        id: "sot_cpu".to_string(),
        target: Some(fullmag_ir::RegionRefIR {
            object_id: "strip".to_string(),
            region_id: None,
        }),
        formula: fullmag_ir::PrescribedSotFormulaIR::FullmagV1 {
            drive: fullmag_ir::PrescribedSotV1DriveIR::SignedScalar {
                current_density_apm2: -1.0e11,
                sigma_hat: [0.0, 2.0, 0.0],
                envelope: Some(fullmag_ir::TimeEnvelopeIR::Constant { value: 0.25 }),
            },
            xi_dl: 0.12,
            xi_fl: -0.02,
            free_layer_thickness_m: 1.5e-9,
        },
    }];

    let planned = plan(&ir).expect("canonical FEM CPU SOT should plan");
    let BackendPlanIR::Fem(fem) = planned.backend_plan else {
        panic!("expected FEM plan");
    };
    let contract = fem
        .spin_torque_contract
        .expect("versioned FEM SOT contract");
    assert_eq!(contract.formula_version, "prescribed_sot.fullmag.v1");
    assert_eq!(contract.sot_current_density, Some(-1.0e11));
    assert_eq!(contract.sot_xi_dl, Some(0.12));
    assert_eq!(contract.sot_xi_fl, Some(-0.02));
    assert_eq!(contract.sot_thickness, Some(1.5e-9));
    assert_eq!(contract.sot_sigma, Some([0.0, 1.0, 0.0]));
    assert_eq!(
        contract.sot_envelope,
        Some(fullmag_ir::TimeEnvelopeIR::Constant { value: 0.25 })
    );
    assert!(contract.sot_drive.is_some());
    assert!(contract
        .active_node_mask
        .as_ref()
        .is_some_and(|mask| !mask.is_empty() && mask.iter().any(|selected| *selected)));
}

#[test]
fn fdm_mumax3_zhang_li_plan_preserves_identity_and_operator() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fdm;
    ir.spin_torque_modules = vec![fullmag_ir::SpinTorqueModuleIR::ZhangLi {
        schema_version: Some("zhang_li_torque.v1".to_string()),
        id: Some("sp5_zhang_li".to_string()),
        target: Some(fullmag_ir::RegionRefIR {
            object_id: "strip".to_string(),
            region_id: None,
        }),
        formula_version: "zhang_li.mumax3.v1".to_string(),
        operator_version: Some("zl_mumax3_central_v1".to_string()),
        current_density: Some([1e12, 0.0, 0.0]),
        current_source: None,
        degree: 1.0,
        beta: 0.05,
        lande_g: Some(2.0),
    }];

    let planned = plan(&ir).expect("MuMax3 Zhang-Li FDM plan should be executable");
    let BackendPlanIR::Fdm(fdm) = planned.backend_plan else {
        panic!("expected FDM plan");
    };
    assert_eq!(
        fdm.zhang_li_formula_version.as_deref(),
        Some("zhang_li.mumax3.v1")
    );
    assert_eq!(
        fdm.zhang_li_operator_version.as_deref(),
        Some("zl_mumax3_central_v1")
    );
    assert_eq!(fdm.zhang_li_lande_g, Some(2.0));
    assert_eq!(
        fdm.zhang_li_target
            .as_ref()
            .map(|target| target.object_id.as_str()),
        Some("strip")
    );
}

#[test]
fn fdm_canonical_fullmag_zhang_li_fails_closed_instead_of_using_legacy_stencil() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fdm;
    ir.spin_torque_modules = vec![fullmag_ir::SpinTorqueModuleIR::ZhangLi {
        schema_version: Some("zhang_li_torque.v1".to_string()),
        id: Some("canonical_cip".to_string()),
        target: Some(fullmag_ir::RegionRefIR {
            object_id: "strip".to_string(),
            region_id: None,
        }),
        formula_version: "zhang_li.fullmag.v1".to_string(),
        operator_version: Some("zl_central_reference_v1".to_string()),
        current_density: Some([1e12, 0.0, 0.0]),
        current_source: None,
        degree: 1.0,
        beta: 0.05,
        lande_g: Some(2.0),
    }];

    let err = plan(&ir).expect_err("FDM must not silently substitute the legacy stencil");
    assert!(err.reasons.iter().any(|reason| {
        reason.contains("zhang_li.fullmag.v1") && reason.contains("not executable on FDM")
    }));
}

#[test]
fn relaxation_rejects_time_dependent_and_unpaired_oersted_sources() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.study = fullmag_ir::StudyIR::Relaxation {
        algorithm: fullmag_ir::RelaxationAlgorithmIR::LlgOverdamped,
        dynamics: Some(ir.study.dynamics().clone()),
        stop: fullmag_ir::RelaxStopIR {
            torque_tolerance_apm: Some(1e-3),
            energy_tolerance_j: None,
            max_steps: Some(250),
            max_relaxation_time_s: None,
        },
        sampling: ir.study.sampling().clone(),
        mechanics: None,
    };
    ir.energy_terms.push(EnergyTermIR::OerstedCylinder {
        id: None,
        current: 1.0,
        radius: 5e-9,
        center: [0.0, 0.0, 0.0],
        axis: [0.0, 0.0, 1.0],
        time_dependence: Some(fullmag_ir::TimeDependenceIR::Sinusoidal {
            frequency_hz: 1e9,
            phase_rad: 0.0,
            offset: 0.0,
        }),
    });

    let err = plan(&ir).expect_err("relaxation must reject time-dependent and unpaired Oersted");
    assert!(err.reasons.iter().any(|reason| {
        reason.contains("time-dependent Oersted") && reason.contains("conservative equilibrium")
    }));
    assert!(err
        .reasons
        .iter()
        .any(|reason| { reason.contains("Oersted") && reason.contains("field-energy parity") }));
}

#[test]
fn strict_planner_rejects_tpi_and_extended_cpu_marks_development() {
    let mut strict = ProblemIR::bootstrap_example();
    strict.backend_policy.requested_backend = BackendTarget::Fem;
    attach_unit_fem_domain_mesh(&mut strict);
    strict.study = fullmag_ir::StudyIR::Relaxation {
        algorithm: fullmag_ir::RelaxationAlgorithmIR::TangentPlaneImplicit,
        dynamics: None,
        stop: fullmag_ir::RelaxStopIR {
            torque_tolerance_apm: Some(1e-3),
            energy_tolerance_j: None,
            max_steps: Some(250),
            max_relaxation_time_s: None,
        },
        sampling: strict.study.sampling().clone(),
        mechanics: None,
    };
    let err = plan(&strict).expect_err("strict TPI planning must reject development capability");
    assert!(err.reasons.iter().any(|reason| {
        reason.contains("tangent_plane_implicit")
            && reason.contains("development-only")
            && reason.contains("strict")
    }));

    let mut extended = strict.clone();
    extended.backend_policy.requested_backend = BackendTarget::Auto;
    extended.validation_profile.execution_mode = fullmag_ir::ExecutionMode::Extended;
    let planned = plan(&extended).expect("extended automatic TPI should resolve to CPU/MFEM");
    assert_eq!(planned.common.requested_backend, BackendTarget::Auto);
    assert_eq!(planned.common.resolved_backend, BackendTarget::Fem);
    assert!(planned.provenance.notes.iter().any(|note| {
        note.contains("tangent_plane_implicit")
            && note.contains("development")
            && note.contains("CPU/MFEM")
    }));

    extended.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({"device": "gpu"}),
    );
    let err = plan(&extended).expect_err("forced GPU TPI must reject");
    assert!(err.reasons.iter().any(|reason| {
        reason.contains("tangent_plane_implicit")
            && reason.contains("GPU")
            && reason.contains("unsupported")
    }));
}

#[test]
fn tangent_plane_implicit_is_now_plannable_for_fem() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fem;
    ir.validation_profile.execution_mode = fullmag_ir::ExecutionMode::Extended;
    attach_unit_fem_domain_mesh(&mut ir);
    ir.study = fullmag_ir::StudyIR::Relaxation {
        algorithm: fullmag_ir::RelaxationAlgorithmIR::TangentPlaneImplicit,
        dynamics: None,
        stop: fullmag_ir::RelaxStopIR {
            torque_tolerance_apm: Some(1e-3),
            energy_tolerance_j: None,
            max_steps: Some(250),
            max_relaxation_time_s: None,
        },
        sampling: ir.study.sampling().clone(),
        mechanics: None,
    };

    let plan = plan(&ir).expect("tangent_plane_implicit should now plan on FEM");
    match plan.backend_plan {
        BackendPlanIR::Fem(fem) => {
            let control = fem.relaxation.expect("relaxation control");
            assert_eq!(
                control.algorithm,
                fullmag_ir::RelaxationAlgorithmIR::TangentPlaneImplicit
            );
            assert_eq!(control.stop.max_steps, Some(250));
        }
        _ => panic!("expected FEM plan"),
    }
}

#[test]
fn tangent_plane_implicit_is_rejected_for_fdm() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.study = fullmag_ir::StudyIR::Relaxation {
        algorithm: fullmag_ir::RelaxationAlgorithmIR::TangentPlaneImplicit,
        dynamics: None,
        stop: fullmag_ir::RelaxStopIR {
            torque_tolerance_apm: Some(1e-3),
            energy_tolerance_j: None,
            max_steps: Some(250),
            max_relaxation_time_s: None,
        },
        sampling: ir.study.sampling().clone(),
        mechanics: None,
    };

    let err = plan(&ir).expect_err("tangent_plane_implicit should be FEM-only");
    assert!(err.reasons.iter().any(|reason| {
        reason.contains("tangent_plane_implicit")
            && reason.contains("FEM-only")
            && reason.contains("backend='fem'")
            && reason.contains("extended")
    }));
}

#[test]
fn single_precision_is_rejected_for_phase_one_cpu_execution() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fem;
    ir.backend_policy.discretization_hints = Some(fullmag_ir::DiscretizationHintsIR {
        fdm: Some(fullmag_ir::FdmHintsIR {
            cell: [2e-9, 2e-9, 5e-9],
            default_cell: None,
            per_magnet: None,
            demag: None,
            boundary_correction: None,
            boundary_phi_floor: None,
            boundary_delta_min: None,
            projection_policy: None,
        }),
        fem: Some(fullmag_ir::FemHintsIR {
            gpu_bb_preconditioner: None,
            order: 1,
            hmax: 2e-9,
            mesh: None,
            demag_solver_policy: None,
        }),
        hybrid: None,
    });
    ir.geometry_assets = Some(fullmag_ir::GeometryAssetsIR {
        fdm_grid_assets: vec![],
        fem_mesh_assets: vec![],
        fem_domain_mesh_asset: Some(fullmag_ir::FemDomainMeshAssetIR {
            mesh_source: None,
            mesh: Some(fullmag_ir::MeshIR {
                mesh_name: "strip".to_string(),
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
                facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![[0, 1, 2], [4, 5, 6]]),
                boundary_markers: vec![1, 99],
                periodic_boundary_pairs: Vec::new(),
                periodic_node_pairs: Vec::new(),
                per_domain_quality: std::collections::HashMap::new(),
            }),
            region_markers: vec![fullmag_ir::FemDomainRegionMarkerIR {
                geometry_name: "strip".to_string(),
                marker: 1,
            }],
            object_region_markers: Vec::new(),
            build_report: None,
        }),
    });
    ir.energy_terms = vec![fullmag_ir::EnergyTermIR::Exchange];
    ir.backend_policy.execution_precision = ExecutionPrecision::Single;

    let err = crate::fem::plan_fem(&ir, BackendTarget::Fem)
        .expect_err("single precision should not be executable on FEM CPU path");
    assert!(
        err.reasons.iter().any(|reason| {
            reason.contains("execution_precision='single'")
                && reason.contains("CPU path")
                && reason.contains("supports only 'double'")
        }),
        "unexpected FEM CPU reasons: {:?}",
        err.reasons
    );
}

#[test]
fn single_precision_is_rejected_with_gpu_specific_reason_when_cuda_device_requested() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fem;
    ir.backend_policy.discretization_hints = Some(fullmag_ir::DiscretizationHintsIR {
        fdm: Some(fullmag_ir::FdmHintsIR {
            cell: [2e-9, 2e-9, 5e-9],
            default_cell: None,
            per_magnet: None,
            demag: None,
            boundary_correction: None,
            boundary_phi_floor: None,
            boundary_delta_min: None,
            projection_policy: None,
        }),
        fem: Some(fullmag_ir::FemHintsIR {
            gpu_bb_preconditioner: None,
            order: 1,
            hmax: 2e-9,
            mesh: None,
            demag_solver_policy: None,
        }),
        hybrid: None,
    });
    ir.geometry_assets = Some(fullmag_ir::GeometryAssetsIR {
        fdm_grid_assets: vec![],
        fem_mesh_assets: vec![],
        fem_domain_mesh_asset: Some(fullmag_ir::FemDomainMeshAssetIR {
            mesh_source: None,
            mesh: Some(fullmag_ir::MeshIR {
                mesh_name: "strip".to_string(),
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
                facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![[0, 1, 2], [4, 5, 6]]),
                boundary_markers: vec![1, 99],
                periodic_boundary_pairs: Vec::new(),
                periodic_node_pairs: Vec::new(),
                per_domain_quality: std::collections::HashMap::new(),
            }),
            region_markers: vec![fullmag_ir::FemDomainRegionMarkerIR {
                geometry_name: "strip".to_string(),
                marker: 1,
            }],
            object_region_markers: Vec::new(),
            build_report: None,
        }),
    });
    ir.energy_terms = vec![fullmag_ir::EnergyTermIR::Exchange];
    ir.backend_policy.execution_precision = ExecutionPrecision::Single;
    ir.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({"device": "cuda", "device_index": 0}),
    );

    let err = crate::fem::plan_fem(&ir, BackendTarget::Fem)
        .expect_err("single precision should be rejected honestly on FEM GPU");
    assert!(
        err.reasons.iter().any(|reason| {
            reason.contains("execution_precision='single'")
                && reason.contains("GPU path")
                && reason.contains("single-precision CUDA kernels are not yet implemented")
        }),
        "unexpected FEM GPU reasons: {:?}",
        err.reasons
    );
}

#[test]
fn multilayer_single_precision_is_rejected_without_cuda_device_request() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.geometry.entries = vec![
        GeometryEntryIR::Translate {
            name: "free_geom".to_string(),
            base: std::boxed::Box::new(GeometryEntryIR::Box {
                name: "free_base".to_string(),
                size: [40e-9, 20e-9, 2e-9],
            }),
            by: [0.0, 0.0, 0.0],
        },
        GeometryEntryIR::Translate {
            name: "ref_geom".to_string(),
            base: std::boxed::Box::new(GeometryEntryIR::Box {
                name: "ref_base".to_string(),
                size: [40e-9, 20e-9, 2e-9],
            }),
            by: [0.0, 0.0, 4e-9],
        },
    ];
    ir.regions = vec![
        fullmag_ir::RegionIR {
            name: "free_region".to_string(),
            geometry: "free_geom".to_string(),
        },
        fullmag_ir::RegionIR {
            name: "ref_region".to_string(),
            geometry: "ref_geom".to_string(),
        },
    ];
    ir.magnets = vec![
        fullmag_ir::MagnetIR {
            object_id: None,
            name: "free".to_string(),
            region: "free_region".to_string(),
            material: "Py".to_string(),
            initial_magnetization: Some(InitialMagnetizationIR::Uniform {
                value: [1.0, 0.0, 0.0],
            }),
            absorbing_boundary: None,
        },
        fullmag_ir::MagnetIR {
            object_id: None,
            name: "ref".to_string(),
            region: "ref_region".to_string(),
            material: "Py".to_string(),
            initial_magnetization: Some(InitialMagnetizationIR::Uniform {
                value: [0.0, 1.0, 0.0],
            }),
            absorbing_boundary: None,
        },
    ];
    ir.energy_terms = vec![
        fullmag_ir::EnergyTermIR::Exchange,
        fullmag_ir::EnergyTermIR::Demag {
            realization: fullmag_ir::RequestedFemDemagIR::Auto,
        },
    ];
    ir.backend_policy.execution_precision = ExecutionPrecision::Single;
    ir.backend_policy.discretization_hints = Some(fullmag_ir::DiscretizationHintsIR {
        fdm: Some(fullmag_ir::FdmHintsIR {
            cell: [2e-9, 2e-9, 2e-9],
            default_cell: Some([2e-9, 2e-9, 2e-9]),
            per_magnet: None,
            demag: Some(fullmag_ir::FdmDemagHintsIR {
                strategy: "multilayer_convolution".to_string(),
                mode: "two_d_stack".to_string(),
                fft_backend: "auto".to_string(),
                common_cells: None,
                common_cells_xy: None,
                common_cell_size: None,
            }),
            boundary_correction: None,
            boundary_phi_floor: None,
            boundary_delta_min: None,
            projection_policy: None,
        }),
        fem: None,
        hybrid: None,
    });

    let err = plan(&ir).expect_err("multilayer single precision should be rejected on CPU");
    assert!(err.reasons.iter().any(|reason| {
        reason.contains("execution_precision='single'")
            && reason.contains("CPU reference multilayer FDM runner")
    }));
}

#[test]
fn multilayer_single_precision_is_accepted_when_cuda_device_requested() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.geometry.entries = vec![
        GeometryEntryIR::Translate {
            name: "free_geom".to_string(),
            base: std::boxed::Box::new(GeometryEntryIR::Box {
                name: "free_base".to_string(),
                size: [40e-9, 20e-9, 2e-9],
            }),
            by: [0.0, 0.0, 0.0],
        },
        GeometryEntryIR::Translate {
            name: "ref_geom".to_string(),
            base: std::boxed::Box::new(GeometryEntryIR::Box {
                name: "ref_base".to_string(),
                size: [40e-9, 20e-9, 2e-9],
            }),
            by: [0.0, 0.0, 4e-9],
        },
    ];
    ir.regions = vec![
        fullmag_ir::RegionIR {
            name: "free_region".to_string(),
            geometry: "free_geom".to_string(),
        },
        fullmag_ir::RegionIR {
            name: "ref_region".to_string(),
            geometry: "ref_geom".to_string(),
        },
    ];
    ir.magnets = vec![
        fullmag_ir::MagnetIR {
            object_id: None,
            name: "free".to_string(),
            region: "free_region".to_string(),
            material: "Py".to_string(),
            initial_magnetization: Some(InitialMagnetizationIR::Uniform {
                value: [1.0, 0.0, 0.0],
            }),
            absorbing_boundary: None,
        },
        fullmag_ir::MagnetIR {
            object_id: None,
            name: "ref".to_string(),
            region: "ref_region".to_string(),
            material: "Py".to_string(),
            initial_magnetization: Some(InitialMagnetizationIR::Uniform {
                value: [0.0, 1.0, 0.0],
            }),
            absorbing_boundary: None,
        },
    ];
    ir.energy_terms = vec![
        fullmag_ir::EnergyTermIR::Exchange,
        fullmag_ir::EnergyTermIR::Demag {
            realization: fullmag_ir::RequestedFemDemagIR::Auto,
        },
    ];
    ir.backend_policy.execution_precision = ExecutionPrecision::Single;
    ir.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({"device": "cuda", "device_index": 0}),
    );
    ir.backend_policy.discretization_hints = Some(fullmag_ir::DiscretizationHintsIR {
        fdm: Some(fullmag_ir::FdmHintsIR {
            cell: [2e-9, 2e-9, 2e-9],
            default_cell: Some([2e-9, 2e-9, 2e-9]),
            per_magnet: None,
            demag: Some(fullmag_ir::FdmDemagHintsIR {
                strategy: "multilayer_convolution".to_string(),
                mode: "two_d_stack".to_string(),
                fft_backend: "auto".to_string(),
                common_cells: None,
                common_cells_xy: None,
                common_cell_size: None,
            }),
            boundary_correction: None,
            boundary_phi_floor: None,
            boundary_delta_min: None,
            projection_policy: None,
        }),
        fem: None,
        hybrid: None,
    });

    let result = plan(&ir);
    assert!(
        result.is_ok()
            || !result
                .as_ref()
                .unwrap_err()
                .reasons
                .iter()
                .any(|reason| reason.contains("execution_precision='single'")),
        "planner should not reject multilayer single precision when CUDA device is requested"
    );
}

fn stacked_two_body_multilayer_problem() -> ProblemIR {
    let mut ir = ProblemIR::bootstrap_example();
    ir.geometry.entries = vec![
        GeometryEntryIR::Translate {
            name: "free_geom".to_string(),
            base: std::boxed::Box::new(GeometryEntryIR::Box {
                name: "free_base".to_string(),
                size: [40e-9, 20e-9, 2e-9],
            }),
            by: [0.0, 0.0, 0.0],
        },
        GeometryEntryIR::Translate {
            name: "ref_geom".to_string(),
            base: std::boxed::Box::new(GeometryEntryIR::Box {
                name: "ref_base".to_string(),
                size: [40e-9, 20e-9, 2e-9],
            }),
            by: [0.0, 0.0, 4e-9],
        },
    ];
    ir.regions = vec![
        fullmag_ir::RegionIR {
            name: "free_region".to_string(),
            geometry: "free_geom".to_string(),
        },
        fullmag_ir::RegionIR {
            name: "ref_region".to_string(),
            geometry: "ref_geom".to_string(),
        },
    ];
    ir.magnets = vec![
        fullmag_ir::MagnetIR {
            object_id: None,
            name: "free".to_string(),
            region: "free_region".to_string(),
            material: "Py".to_string(),
            initial_magnetization: Some(InitialMagnetizationIR::Uniform {
                value: [1.0, 0.0, 0.0],
            }),
            absorbing_boundary: None,
        },
        fullmag_ir::MagnetIR {
            object_id: None,
            name: "ref".to_string(),
            region: "ref_region".to_string(),
            material: "Py".to_string(),
            initial_magnetization: Some(InitialMagnetizationIR::Uniform {
                value: [0.0, 1.0, 0.0],
            }),
            absorbing_boundary: None,
        },
    ];
    ir.energy_terms = vec![
        fullmag_ir::EnergyTermIR::Exchange,
        fullmag_ir::EnergyTermIR::Demag {
            realization: fullmag_ir::RequestedFemDemagIR::Auto,
        },
    ];
    ir.backend_policy.discretization_hints = Some(fullmag_ir::DiscretizationHintsIR {
        fdm: Some(fullmag_ir::FdmHintsIR {
            cell: [2e-9, 2e-9, 2e-9],
            default_cell: Some([2e-9, 2e-9, 2e-9]),
            per_magnet: None,
            demag: Some(fullmag_ir::FdmDemagHintsIR {
                strategy: "multilayer_convolution".to_string(),
                mode: "two_d_stack".to_string(),
                fft_backend: "auto".to_string(),
                common_cells: None,
                common_cells_xy: None,
                common_cell_size: None,
            }),
            boundary_correction: None,
            boundary_phi_floor: None,
            boundary_delta_min: None,
            projection_policy: None,
        }),
        fem: None,
        hybrid: None,
    });
    ir
}

#[test]
fn multilayer_fdm_lowers_frozen_spins_in_native_layer_order() {
    let mut ir = stacked_two_body_multilayer_problem();
    ir.magnets[0].object_id = Some("free".to_string());
    ir.magnets[1].object_id = Some("ref".to_string());
    ir.magnetization_constraints
        .push(MagnetizationConstraintIR::FrozenSpins(FrozenSpinsIR {
            schema_version: FROZEN_SPINS_SCHEMA_VERSION.to_string(),
            id: "pin-stack".to_string(),
            name: "Pinned stack".to_string(),
            enabled: true,
            selector: SelectionExprIR::InObject {
                object_id: "free".to_string(),
            },
            reference: FrozenReferencePolicyIR::CaptureCurrentAtActivation {},
            membership: SelectionMembershipPolicyIR::Static {},
            activation: ConstraintActivationIR::AllStages {},
            empty_selection: EmptySelectionPolicyIR::Error,
            inactive_selection: InactiveSelectionPolicyIR::WarnAndIntersect,
        }));

    let execution = plan(&ir).expect("multilayer Frozen Spins must lower");
    let BackendPlanIR::FdmMultilayer(multilayer) = execution.backend_plan else {
        panic!("expected multilayer FDM plan");
    };
    let frozen = multilayer
        .frozen_spins
        .expect("multilayer plan must carry the resolved mask");
    let first_layer_len = multilayer.layers[0].initial_magnetization.len();
    assert_eq!(frozen.frozen_mask.len(), 2 * first_layer_len);
    assert!(frozen.frozen_mask[..first_layer_len]
        .iter()
        .all(|value| *value));
    assert!(frozen.frozen_mask[first_layer_len..]
        .iter()
        .all(|value| !*value));
    assert_eq!(frozen.frozen_dof_count as usize, first_layer_len);
}

#[test]
fn regular_three_layer_planner_uses_deduplicated_cpu_catalog_memory() {
    let mut ir = stacked_two_body_multilayer_problem();
    ir.geometry.entries.push(GeometryEntryIR::Translate {
        name: "third_geom".to_string(),
        base: std::boxed::Box::new(GeometryEntryIR::Box {
            name: "third_base".to_string(),
            size: [40e-9, 20e-9, 2e-9],
        }),
        by: [0.0, 0.0, 8e-9],
    });
    ir.regions.push(fullmag_ir::RegionIR {
        name: "third_region".to_string(),
        geometry: "third_geom".to_string(),
    });
    ir.magnets.push(fullmag_ir::MagnetIR {
        object_id: None,
        name: "third".to_string(),
        region: "third_region".to_string(),
        material: "Py".to_string(),
        initial_magnetization: Some(InitialMagnetizationIR::Uniform {
            value: [1.0, 0.0, 0.0],
        }),
        absorbing_boundary: None,
    });

    let planned = plan(&ir).expect("regular three-layer CPU stack should plan");
    let BackendPlanIR::FdmMultilayer(multilayer) = planned.backend_plan else {
        panic!("regular three-layer fixture must resolve to multilayer FDM");
    };

    assert_eq!(multilayer.common_cells, [20, 10, 1]);
    assert_eq!(multilayer.planner_summary.estimated_pair_kernels, 9);
    assert_eq!(multilayer.planner_summary.estimated_unique_kernels, 5);
    assert_eq!(multilayer.planner_summary.estimated_kernel_bytes, 384_108);
    assert_eq!(
        multilayer.planner_summary.estimated_kernel_bytes,
        5 * 40 * 20 * 6 * 16 + 9 * 12
    );
}

#[test]
fn fdm_common_cell_size_resolves_heterogeneous_native_grids_without_rounding() {
    let mut ir = stacked_two_body_multilayer_problem();
    for (entry, z) in ir.geometry.entries.iter_mut().zip([0.0, 20e-9]) {
        let GeometryEntryIR::Translate { base, by, .. } = entry else {
            panic!("fixture geometry must be translated boxes");
        };
        let GeometryEntryIR::Box { size, .. } = base.as_mut() else {
            panic!("fixture geometry base must be a box");
        };
        *size = [100e-9, 50e-9, 10e-9];
        *by = [0.0, 0.0, z];
    }
    let fdm = ir
        .backend_policy
        .discretization_hints
        .as_mut()
        .and_then(|hints| hints.fdm.as_mut())
        .expect("fixture must provide FDM hints");
    fdm.cell = [0.0; 3];
    fdm.default_cell = None;
    fdm.per_magnet = Some(std::collections::BTreeMap::from([
        (
            "free".to_string(),
            fullmag_ir::FdmGridHintsIR {
                cell: [2e-9, 2e-9, 10e-9],
            },
        ),
        (
            "ref".to_string(),
            fullmag_ir::FdmGridHintsIR {
                cell: [5e-9, 5e-9, 10e-9],
            },
        ),
    ]));
    fdm.demag = Some(fullmag_ir::FdmDemagHintsIR {
        strategy: "auto".to_string(),
        mode: "auto".to_string(),
        fft_backend: "auto".to_string(),
        common_cells: None,
        common_cells_xy: None,
        common_cell_size: Some([2e-9, 2e-9, 2.5e-9]),
    });

    let planned = plan(&ir).expect("requested common cell size should plan");
    let BackendPlanIR::FdmMultilayer(multilayer) = planned.backend_plan else {
        panic!("heterogeneous magnetic objects must use multilayer convolution");
    };

    assert_eq!(multilayer.common_cells, [50, 25, 4]);
    assert_eq!(
        multilayer.requested_common_cell_size,
        Some([2e-9, 2e-9, 2.5e-9])
    );
    assert_eq!(multilayer.mode, "three_d");
    assert!(multilayer
        .layers
        .iter()
        .all(|layer| { layer.convolution_cell_size == [2e-9, 2e-9, 2.5e-9] }));
    assert!(multilayer
        .layers
        .iter()
        .any(|layer| layer.transfer_kind == "push_pull"));
}

fn eight_layer_multilayer_problem_for_kernel_budget() -> ProblemIR {
    let mut ir = stacked_two_body_multilayer_problem();
    for index in 2..8 {
        let name = format!("layer_{index}");
        let geometry_name = format!("{name}_geom");
        let region_name = format!("{name}_region");
        ir.geometry.entries.push(GeometryEntryIR::Translate {
            name: geometry_name.clone(),
            base: std::boxed::Box::new(GeometryEntryIR::Box {
                name: format!("{name}_base"),
                size: [40e-9, 20e-9, 2e-9],
            }),
            by: [0.0, 0.0, index as f64 * 4e-9],
        });
        ir.regions.push(fullmag_ir::RegionIR {
            name: region_name.clone(),
            geometry: geometry_name,
        });
        ir.magnets.push(fullmag_ir::MagnetIR {
            object_id: None,
            name,
            region: region_name,
            material: "Py".to_string(),
            initial_magnetization: Some(InitialMagnetizationIR::Uniform {
                value: [1.0, 0.0, 0.0],
            }),
            absorbing_boundary: None,
        });
    }
    let fdm = ir
        .backend_policy
        .discretization_hints
        .as_mut()
        .and_then(|hints| hints.fdm.as_mut())
        .expect("stacked fixture must provide FDM hints");
    fdm.demag = Some(fullmag_ir::FdmDemagHintsIR {
        strategy: "multilayer_convolution".to_string(),
        mode: "three_d".to_string(),
        fft_backend: "auto".to_string(),
        common_cells: Some([262_144, 1, 1]),
        common_cells_xy: None,
        common_cell_size: None,
    });
    ir
}

fn three_layer_catalog_problem(thicknesses_m: [f64; 3]) -> ProblemIR {
    let mut ir = stacked_two_body_multilayer_problem();
    ir.geometry.entries.push(GeometryEntryIR::Translate {
        name: "layer_2_geom".to_string(),
        base: std::boxed::Box::new(GeometryEntryIR::Box {
            name: "layer_2_base".to_string(),
            size: [40e-9, 20e-9, thicknesses_m[2]],
        }),
        by: [0.0, 0.0, 16e-9],
    });
    ir.regions.push(fullmag_ir::RegionIR {
        name: "layer_2_region".to_string(),
        geometry: "layer_2_geom".to_string(),
    });
    ir.magnets.push(fullmag_ir::MagnetIR {
        object_id: None,
        name: "layer_2".to_string(),
        region: "layer_2_region".to_string(),
        material: "Py".to_string(),
        initial_magnetization: Some(InitialMagnetizationIR::Uniform {
            value: [0.0, 0.0, 1.0],
        }),
        absorbing_boundary: None,
    });
    for (entry, (z, thickness)) in ir
        .geometry
        .entries
        .iter_mut()
        .zip([0.0, 8e-9, 16e-9].into_iter().zip(thicknesses_m))
    {
        let GeometryEntryIR::Translate { base, by, .. } = entry else {
            panic!("catalog fixture geometry must be translated");
        };
        let GeometryEntryIR::Box { size, .. } = base.as_mut() else {
            panic!("catalog fixture base must be a box");
        };
        size[2] = thickness;
        by[2] = z;
    }
    let fdm = ir
        .backend_policy
        .discretization_hints
        .as_mut()
        .and_then(|hints| hints.fdm.as_mut())
        .expect("catalog fixture must provide FDM hints");
    fdm.default_cell = None;
    fdm.per_magnet = Some(BTreeMap::from([
        (
            "free".to_string(),
            fullmag_ir::FdmGridHintsIR {
                cell: [2e-9, 2e-9, thicknesses_m[0]],
            },
        ),
        (
            "ref".to_string(),
            fullmag_ir::FdmGridHintsIR {
                cell: [2e-9, 2e-9, thicknesses_m[1]],
            },
        ),
        (
            "layer_2".to_string(),
            fullmag_ir::FdmGridHintsIR {
                cell: [2e-9, 2e-9, thicknesses_m[2]],
            },
        ),
    ]));
    fdm.demag = Some(fullmag_ir::FdmDemagHintsIR {
        strategy: "multilayer_convolution".to_string(),
        mode: "two_d_stack".to_string(),
        fft_backend: "auto".to_string(),
        common_cells: None,
        common_cells_xy: Some([20, 10]),
        common_cell_size: None,
    });
    ir
}

#[test]
fn multilayer_planner_regular_three_layer_catalog_matches_runtime_count() {
    let planned = plan(&three_layer_catalog_problem([2e-9, 2e-9, 2e-9]))
        .expect("regular three-layer catalog should plan");
    let BackendPlanIR::FdmMultilayer(multilayer) = planned.backend_plan else {
        panic!("regular fixture must produce a multilayer plan");
    };
    assert_eq!(multilayer.planner_summary.estimated_unique_kernels, 5);
    assert_eq!(multilayer.planner_summary.estimated_pair_kernels, 9);
}

#[test]
fn multilayer_planner_unequal_three_layer_catalog_matches_runtime_count() {
    let planned = plan(&three_layer_catalog_problem([2e-9, 3e-9, 4e-9]))
        .expect("unequal three-layer catalog should plan");
    let BackendPlanIR::FdmMultilayer(multilayer) = planned.backend_plan else {
        panic!("unequal fixture must produce a multilayer plan");
    };
    assert_eq!(multilayer.planner_summary.estimated_unique_kernels, 9);
    assert_eq!(multilayer.planner_summary.estimated_pair_kernels, 9);
}

#[test]
fn multilayer_cpu_planner_admits_deduplicated_catalog_below_memory_budget() {
    let planned = plan(&eight_layer_multilayer_problem_for_kernel_budget())
        .expect("CPU FP64 must admit the deduplicated catalog rather than the ABI v2 pair payload");
    let BackendPlanIR::FdmMultilayer(multilayer) = planned.backend_plan else {
        panic!("eight-layer fixture must produce a multilayer plan");
    };
    assert_eq!(multilayer.planner_summary.estimated_unique_kernels, 15);
    assert!(multilayer.planner_summary.estimated_kernel_bytes < FDM_GRID_MAX_BYTES);
}

#[test]
fn multilayer_cuda_planner_retains_abi_v2_pair_payload_memory_budget() {
    let mut ir = eight_layer_multilayer_problem_for_kernel_budget();
    ir.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({"device": "cuda", "device_index": 0}),
    );
    let error = plan(&ir)
        .expect_err("full CUDA ABI v2 pair payload must fail planner admission before allocation");
    assert!(error.reasons.iter().any(|reason| {
        reason.contains("multilayer_convolution aggregate memory budget exceeded")
            && reason.contains("admission_model=cuda_abi_v2_pair_payload")
    }));
}

#[test]
fn multilayer_planner_rejects_abi_v2_pair_payload_above_memory_budget() {
    let mut ir = eight_layer_multilayer_problem_for_kernel_budget();
    ir.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({"device": "cuda", "device_index": 0}),
    );
    let error = plan(&ir)
        .expect_err("full ABI v2 pair payload must fail planner admission before allocation");
    assert!(error.reasons.iter().any(|reason| {
        reason.contains("admission_model=cuda_abi_v2_pair_payload")
            && reason.contains("multilayer_convolution aggregate memory budget exceeded")
            && reason.contains("kernel_bytes=12884902656")
            && reason.contains("estimated_bytes=12952421120")
    }));
}

#[test]
fn multilayer_planner_skips_inactive_demag_kernel_payload_admission() {
    let mut ir = eight_layer_multilayer_problem_for_kernel_budget();
    ir.energy_terms
        .retain(|term| !matches!(term, fullmag_ir::EnergyTermIR::Demag { .. }));

    let planned =
        plan(&ir).expect("inactive demag must not admit the potential ABI v2 pair-kernel payload");
    let BackendPlanIR::FdmMultilayer(multilayer) = planned.backend_plan else {
        panic!("eight-layer fixture must produce a multilayer plan");
    };
    assert!(!multilayer.enable_demag);
    assert_eq!(multilayer.planner_summary.estimated_kernel_bytes, 0);
}

fn stacked_two_body_multilayer_problem_with_dmi() -> ProblemIR {
    let mut ir = stacked_two_body_multilayer_problem();
    ir.energy_terms = vec![
        fullmag_ir::EnergyTermIR::Exchange,
        fullmag_ir::EnergyTermIR::InterfacialDmi {
            d: 1.5e-3,
            interface_normal: None,
            interface_normal_field: None,
        },
        fullmag_ir::EnergyTermIR::Demag {
            realization: fullmag_ir::RequestedFemDemagIR::Auto,
        },
    ];
    ir
}

fn cuda_three_d_identity_multilayer_problem() -> ProblemIR {
    let mut ir = stacked_two_body_multilayer_problem();
    ir.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({"device": "cuda", "device_index": 0}),
    );
    let fdm = ir
        .backend_policy
        .discretization_hints
        .as_mut()
        .and_then(|hints| hints.fdm.as_mut())
        .expect("stacked fixture must provide FDM hints");
    fdm.demag = Some(fullmag_ir::FdmDemagHintsIR {
        strategy: "multilayer_convolution".to_string(),
        mode: "three_d".to_string(),
        fft_backend: "auto".to_string(),
        common_cells: Some([20, 10, 1]),
        common_cells_xy: None,
        common_cell_size: None,
    });
    ir
}

fn assert_cuda_multilayer_rejects_reason(ir: &ProblemIR, reason_code: &str) {
    let error = plan(ir).expect_err("unqualified CUDA multilayer operator must fail closed");
    assert!(
        error
            .reasons
            .iter()
            .any(|reason| reason.contains(reason_code)),
        "missing reason code {reason_code}: {:?}",
        error.reasons
    );
}

fn cuda_qualified_extended_multilayer_operator_cases() -> Vec<(ProblemIR, &'static str)> {
    let mut cases = Vec::new();

    let mut two_d_stack = cuda_three_d_identity_multilayer_problem();
    let demag = two_d_stack
        .backend_policy
        .discretization_hints
        .as_mut()
        .and_then(|hints| hints.fdm.as_mut())
        .and_then(|fdm| fdm.demag.as_mut())
        .expect("CUDA fixture must provide demag hints");
    demag.mode = "two_d_stack".to_string();
    demag.common_cells = None;
    demag.common_cells_xy = Some([20, 10]);
    cases.push((two_d_stack, "two_d_stack"));

    let mut push_pull = cuda_three_d_identity_multilayer_problem();
    let GeometryEntryIR::Translate { base, .. } = &mut push_pull.geometry.entries[1] else {
        panic!("stacked fixture reference geometry must be translated");
    };
    let GeometryEntryIR::Box { size, .. } = base.as_mut() else {
        panic!("stacked fixture reference geometry must be a box");
    };
    size[0] = 18e-9;
    cases.push((push_pull, "push_pull"));

    let mut heterogeneous_hz = cuda_three_d_identity_multilayer_problem();
    let fdm = heterogeneous_hz
        .backend_policy
        .discretization_hints
        .as_mut()
        .and_then(|hints| hints.fdm.as_mut())
        .expect("CUDA fixture must provide FDM hints");
    fdm.per_magnet = Some(BTreeMap::from([
        (
            "free".to_string(),
            fullmag_ir::FdmGridHintsIR {
                cell: [2e-9, 2e-9, 2e-9],
            },
        ),
        (
            "ref".to_string(),
            fullmag_ir::FdmGridHintsIR {
                cell: [2e-9, 2e-9, 1e-9],
            },
        ),
    ]));
    cases.push((heterogeneous_hz, "heterogeneous_hz"));

    let mut xy_offset = cuda_three_d_identity_multilayer_problem();
    let GeometryEntryIR::Translate { by, .. } = &mut xy_offset.geometry.entries[1] else {
        panic!("stacked fixture reference geometry must be translated");
    };
    by[0] = 10e-9;
    cases.push((xy_offset, "xy_offset"));

    let mut fp32 = cuda_three_d_identity_multilayer_problem();
    fp32.backend_policy.execution_precision = fullmag_ir::ExecutionPrecision::Single;
    cases.push((fp32, "cuda_fp32"));

    cases
}

#[test]
fn cuda_multilayer_admits_two_d_stack_push_pull_heterogeneous_hz_xy_offset_and_fp32() {
    for (ir, label) in cuda_qualified_extended_multilayer_operator_cases() {
        let planned = plan(&ir).unwrap_or_else(|error| {
            panic!(
                "qualified CUDA multilayer class {label} must now be admitted: {:?}",
                error.reasons
            )
        });
        let BackendPlanIR::FdmMultilayer(multilayer) = planned.backend_plan else {
            panic!("forced CUDA multi-body fixture {label} must remain a multilayer plan");
        };
        assert!(multilayer.enable_demag, "{label}");
    }

    let mut fp32_spatial = cuda_three_d_identity_multilayer_problem();
    fp32_spatial.backend_policy.execution_precision = fullmag_ir::ExecutionPrecision::Single;
    fp32_spatial
        .material_parameter_fields
        .push(fullmag_ir::MaterialParameterAssignmentIR {
            assignment_id: "free_linear_ms_field".to_string(),
            owner_object: "free".to_string(),
            region_id: None,
            parameter: fullmag_ir::MaterialParameterNameIR::Ms,
            value: fullmag_ir::MaterialParameterFieldIR::Linear {
                base: 800e3,
                gradient: [1.0e10, 0.0, 0.0],
                frame: fullmag_ir::RegionFrameIR::Object,
                unit: Some("A/m".to_string()),
            },
            priority: 10,
            conflict_policy: fullmag_ir::RegionConflictPolicyIR::Error,
        });
    assert_cuda_multilayer_rejects_reason(
        &fp32_spatial,
        "fdm_cuda_multilayer_material_field_unqualified",
    );
}

#[test]
fn forced_cuda_multilayer_without_demag_allows_extended_operator_classes() {
    for (mut ir, label) in cuda_qualified_extended_multilayer_operator_cases() {
        ir.energy_terms
            .retain(|term| !matches!(term, fullmag_ir::EnergyTermIR::Demag { .. }));
        let planned = plan(&ir).unwrap_or_else(|error| {
            panic!(
                "inactive demag must not reject CUDA multilayer class {label}: {:?}",
                error.reasons
            )
        });
        let BackendPlanIR::FdmMultilayer(multilayer) = planned.backend_plan else {
            panic!("forced CUDA multi-body fixture must remain a multilayer plan");
        };
        assert!(!multilayer.enable_demag);
    }
}

#[test]
fn cuda_multilayer_containment_reason_codes_have_stable_order_when_classes_overlap() {
    let planned = plan(&cuda_three_d_identity_multilayer_problem())
        .expect("qualified CUDA fixture must produce multilayer layers");
    let BackendPlanIR::FdmMultilayer(mut multilayer) = planned.backend_plan else {
        panic!("qualified CUDA fixture must produce a multilayer plan");
    };
    assert!(
        fdm_multilayer_cuda_containment_reason_codes(true, "two_d_stack", &multilayer.layers)
            .is_empty(),
        "nz==1 two_d_stack with identity/push_pull is now qualified"
    );
    multilayer.layers[0].native_grid[2] = 2;
    multilayer.layers[0].transfer_kind = "unknown_transfer".to_string();

    assert_eq!(
        fdm_multilayer_cuda_containment_reason_codes(true, "two_d_stack", &multilayer.layers),
        vec![
            FDM_CUDA_MULTILAYER_TWO_D_STACK_UNQUALIFIED,
            FDM_CUDA_MULTILAYER_PUSH_PULL_UNQUALIFIED,
        ]
    );
}

#[test]
fn cuda_multilayer_containment_exact_center_accepts_canonical_centered_extents() {
    let mut ir = cuda_three_d_identity_multilayer_problem();
    ir.problem_meta.runtime_metadata.remove("runtime_selection");
    let GeometryEntryIR::Translate { base, .. } = &mut ir.geometry.entries[1] else {
        panic!("stacked fixture reference geometry must be translated");
    };
    let GeometryEntryIR::Box { size, .. } = base.as_mut() else {
        panic!("stacked fixture reference geometry must be a box");
    };
    size[0] = 20e-9;

    let planned = plan(&ir).expect("CPU fixture must expose planner-resolved layer descriptors");
    let BackendPlanIR::FdmMultilayer(multilayer) = planned.backend_plan else {
        panic!("multi-body fixture must produce a multilayer plan");
    };
    assert_eq!(
        fdm_multilayer_cuda_containment_reason_codes(true, "three_d", &multilayer.layers),
        Vec::<&str>::new()
    );
}

#[test]
fn cpu_multilayer_preserves_two_d_push_pull_heterogeneous_hz_and_xy_offset() {
    let mut cases = Vec::new();

    let mut two_d_stack = cuda_three_d_identity_multilayer_problem();
    let demag = two_d_stack
        .backend_policy
        .discretization_hints
        .as_mut()
        .and_then(|hints| hints.fdm.as_mut())
        .and_then(|fdm| fdm.demag.as_mut())
        .expect("CUDA fixture must provide demag hints");
    demag.mode = "two_d_stack".to_string();
    demag.common_cells = None;
    demag.common_cells_xy = Some([20, 10]);
    cases.push(two_d_stack);

    let mut push_pull = cuda_three_d_identity_multilayer_problem();
    let GeometryEntryIR::Translate { base, .. } = &mut push_pull.geometry.entries[1] else {
        panic!("stacked fixture reference geometry must be translated");
    };
    let GeometryEntryIR::Box { size, .. } = base.as_mut() else {
        panic!("stacked fixture reference geometry must be a box");
    };
    size[0] = 20e-9;
    cases.push(push_pull);

    let mut heterogeneous_hz = cuda_three_d_identity_multilayer_problem();
    heterogeneous_hz
        .backend_policy
        .discretization_hints
        .as_mut()
        .and_then(|hints| hints.fdm.as_mut())
        .expect("CUDA fixture must provide FDM hints")
        .per_magnet = Some(BTreeMap::from([
        (
            "free".to_string(),
            fullmag_ir::FdmGridHintsIR {
                cell: [2e-9, 2e-9, 2e-9],
            },
        ),
        (
            "ref".to_string(),
            fullmag_ir::FdmGridHintsIR {
                cell: [2e-9, 2e-9, 1e-9],
            },
        ),
    ]));
    cases.push(heterogeneous_hz);

    let mut xy_offset = cuda_three_d_identity_multilayer_problem();
    let GeometryEntryIR::Translate { by, .. } = &mut xy_offset.geometry.entries[1] else {
        panic!("stacked fixture reference geometry must be translated");
    };
    by[0] = 10e-9;
    cases.push(xy_offset);

    for mut ir in cases {
        ir.problem_meta.runtime_metadata.remove("runtime_selection");
        plan(&ir).expect("CPU multilayer containment scope must remain executable");
    }
}

#[test]
fn explicit_single_layer_multilayer_strategy_uses_multilayer_plan() {
    let mut ir = ProblemIR::bootstrap_example();
    let fdm = ir
        .backend_policy
        .discretization_hints
        .as_mut()
        .and_then(|hints| hints.fdm.as_mut())
        .expect("bootstrap example must provide FDM hints");
    fdm.demag = Some(fullmag_ir::FdmDemagHintsIR {
        strategy: "multilayer_convolution".to_string(),
        mode: "auto".to_string(),
        fft_backend: "auto".to_string(),
        common_cells: None,
        common_cells_xy: None,
        common_cell_size: None,
    });

    let planned = plan(&ir).expect("explicit multilayer strategy must be executable for L=1");
    let BackendPlanIR::FdmMultilayer(multilayer) = planned.backend_plan else {
        panic!("explicit multilayer strategy must lower through FdmMultilayerPlanIR");
    };
    assert_eq!(multilayer.layers.len(), 1);
    assert_eq!(
        multilayer.planner_summary.requested_strategy,
        "multilayer_convolution"
    );
}

#[test]
fn multilayer_planner_accepts_exactly_neutral_boundary_intent() {
    for boundary_correction in [None, Some("none".to_string())] {
        let mut ir = stacked_two_body_multilayer_problem();
        let fdm = ir
            .backend_policy
            .discretization_hints
            .as_mut()
            .and_then(|hints| hints.fdm.as_mut())
            .expect("stacked fixture must provide FDM hints");
        fdm.boundary_correction = boundary_correction;
        fdm.boundary_phi_floor = None;
        fdm.boundary_delta_min = None;

        plan(&ir).expect("neutral boundary intent must remain executable for multilayer FDM");
    }
}

#[test]
fn multilayer_planner_rejects_every_non_neutral_boundary_intent() {
    let cases = [
        ("boundary_correction=volume", Some("volume"), None, None),
        ("boundary_correction=full", Some("full"), None, None),
        ("boundary_phi_floor=0", None, Some(0.0), None),
        ("boundary_phi_floor=positive", None, Some(0.1), None),
        ("boundary_delta_min=0", None, None, Some(0.0)),
        ("boundary_delta_min=positive", None, None, Some(1.0e-12)),
    ];

    for (case_name, boundary_correction, boundary_phi_floor, boundary_delta_min) in cases {
        for explicit_single_layer in [false, true] {
            let mut ir = if explicit_single_layer {
                let mut ir = ProblemIR::bootstrap_example();
                ir.backend_policy
                    .discretization_hints
                    .as_mut()
                    .and_then(|hints| hints.fdm.as_mut())
                    .expect("bootstrap example must provide FDM hints")
                    .demag = Some(fullmag_ir::FdmDemagHintsIR {
                    strategy: "multilayer_convolution".to_string(),
                    mode: "auto".to_string(),
                    fft_backend: "auto".to_string(),
                    common_cells: None,
                    common_cells_xy: None,
                    common_cell_size: None,
                });
                ir
            } else {
                stacked_two_body_multilayer_problem()
            };
            let fdm = ir
                .backend_policy
                .discretization_hints
                .as_mut()
                .and_then(|hints| hints.fdm.as_mut())
                .expect("multilayer fixture must provide FDM hints");
            fdm.boundary_correction = boundary_correction.map(str::to_string);
            fdm.boundary_phi_floor = boundary_phi_floor;
            fdm.boundary_delta_min = boundary_delta_min;

            let error = plan(&ir).expect_err(
                "multilayer FDM must reject boundary intent that its plan cannot preserve",
            );
            assert!(
                error.reasons.iter().any(|reason| {
                    reason.contains("boundary intent") && reason.contains("FdmMultilayerPlanIR")
                }),
                "case={case_name} explicit_single_layer={explicit_single_layer} errors={:?}",
                error.reasons
            );
        }
    }
}

#[test]
fn multilayer_planner_resolves_common_grid_modes_without_overriding_explicit_mode() {
    let mut common_cells_auto = stacked_two_body_multilayer_problem();
    let fdm = common_cells_auto
        .backend_policy
        .discretization_hints
        .as_mut()
        .and_then(|hints| hints.fdm.as_mut())
        .expect("stacked fixture must provide FDM hints");
    fdm.demag = Some(fullmag_ir::FdmDemagHintsIR {
        strategy: "multilayer_convolution".to_string(),
        mode: "auto".to_string(),
        fft_backend: "auto".to_string(),
        common_cells: Some([20, 10, 1]),
        common_cells_xy: None,
        common_cell_size: None,
    });
    let planned = plan(&common_cells_auto).expect("common_cells auto mode should resolve");
    let BackendPlanIR::FdmMultilayer(multilayer) = planned.backend_plan else {
        panic!("expected multilayer plan");
    };
    assert_eq!(multilayer.planner_summary.requested_mode, "auto");
    assert_eq!(multilayer.planner_summary.resolved_mode, "three_d");
    assert_eq!(multilayer.mode, "three_d");

    let mut common_cells_xy_auto = stacked_two_body_multilayer_problem();
    let fdm = common_cells_xy_auto
        .backend_policy
        .discretization_hints
        .as_mut()
        .and_then(|hints| hints.fdm.as_mut())
        .expect("stacked fixture must provide FDM hints");
    fdm.demag = Some(fullmag_ir::FdmDemagHintsIR {
        strategy: "multilayer_convolution".to_string(),
        mode: "auto".to_string(),
        fft_backend: "auto".to_string(),
        common_cells: None,
        common_cells_xy: Some([20, 10]),
        common_cell_size: None,
    });
    let planned = plan(&common_cells_xy_auto).expect("common_cells_xy auto mode should resolve");
    let BackendPlanIR::FdmMultilayer(multilayer) = planned.backend_plan else {
        panic!("expected multilayer plan");
    };
    assert_eq!(multilayer.planner_summary.requested_mode, "auto");
    assert_eq!(multilayer.planner_summary.resolved_mode, "two_d_stack");
    assert_eq!(multilayer.common_cells[2], 1);

    let mut conflict = stacked_two_body_multilayer_problem();
    let fdm = conflict
        .backend_policy
        .discretization_hints
        .as_mut()
        .and_then(|hints| hints.fdm.as_mut())
        .expect("stacked fixture must provide FDM hints");
    fdm.demag = Some(fullmag_ir::FdmDemagHintsIR {
        strategy: "multilayer_convolution".to_string(),
        mode: "two_d_stack".to_string(),
        fft_backend: "auto".to_string(),
        common_cells: Some([20, 10, 1]),
        common_cells_xy: None,
        common_cell_size: None,
    });
    let error = plan(&conflict).expect_err("common_cells must reject explicit two_d_stack");
    assert!(error
        .reasons
        .iter()
        .any(|reason| reason.contains("common_cells") && reason.contains("two_d_stack")));
}

#[test]
fn multilayer_planner_records_stable_layer_identity_and_transfer_kind() {
    let planned =
        plan(&stacked_two_body_multilayer_problem()).expect("stacked fixture should plan");
    let BackendPlanIR::FdmMultilayer(multilayer) = planned.backend_plan else {
        panic!("expected multilayer plan");
    };
    assert_eq!(multilayer.layers[0].layer_id, "layer:free");
    assert_eq!(multilayer.layers[0].object_id, "free");
    assert_eq!(multilayer.layers[1].layer_id, "layer:ref");
    assert_eq!(multilayer.layers[1].object_id, "ref");
    for layer in &multilayer.layers {
        assert!(matches!(
            layer.transfer_kind.as_str(),
            "identity" | "push_pull" | "unsupported"
        ));
        assert_eq!(layer.native_grid[2], 1);
        assert_eq!(layer.convolution_grid[2], 1);
    }
}

#[test]
fn two_d_stack_fails_closed_for_native_thickness_without_moment_preserving_average() {
    let mut ir = stacked_two_body_multilayer_problem();
    let fdm = ir
        .backend_policy
        .discretization_hints
        .as_mut()
        .and_then(|hints| hints.fdm.as_mut())
        .expect("stacked fixture must provide FDM hints");
    fdm.default_cell = Some([2e-9, 2e-9, 1e-9]);
    fdm.cell = [2e-9, 2e-9, 1e-9];
    fdm.demag = Some(fullmag_ir::FdmDemagHintsIR {
        strategy: "multilayer_convolution".to_string(),
        mode: "two_d_stack".to_string(),
        fft_backend: "auto".to_string(),
        common_cells: None,
        common_cells_xy: Some([20, 10]),
        common_cell_size: None,
    });
    let error = plan(&ir).expect_err("2D mode must not copy a native z slice");
    assert!(error
        .reasons
        .iter()
        .any(|reason| { reason.contains("moment_preserving") || reason.contains("two_d_stack") }));
}

#[test]
fn staged_multilayer_reaches_rk4_and_rejects_rk45() {
    let mut cpu = stacked_two_body_multilayer_problem();
    let fullmag_ir::StudyIR::TimeEvolution { dynamics, .. } = &mut cpu.study else {
        panic!("bootstrap study should be time evolution");
    };
    *dynamics.integrator_mut() = "rk4".to_string();
    let planned = plan(&cpu).expect("staged CPU multilayer must reach RK4");
    let BackendPlanIR::FdmMultilayer(multilayer) = planned.backend_plan else {
        panic!("expected multilayer plan");
    };
    assert_eq!(multilayer.integrator, IntegratorChoice::Rk4);

    let mut cuda = cpu;
    let mut second_material = cuda.materials[0].clone();
    second_material.name = "Py2".to_string();
    second_material.damping = 0.02;
    cuda.materials.push(second_material);
    cuda.magnets[1].material = "Py2".to_string();
    cuda.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({"device": "cuda"}),
    );
    let fullmag_ir::StudyIR::TimeEvolution { dynamics, .. } = &mut cuda.study else {
        panic!("bootstrap study should be time evolution");
    };
    *dynamics.integrator_mut() = "rk45".to_string();
    let err = plan(&cuda).expect_err("non-native staged CUDA multilayer rejects RK45");
    assert!(err.reasons.iter().any(|reason| {
        reason.contains("staged") && reason.contains("CUDA") && reason.contains("rk23")
    }));
}

#[test]
fn staged_cpu_multilayer_selects_stateful_abm3() {
    let mut ir = stacked_two_body_multilayer_problem();
    let fullmag_ir::StudyIR::TimeEvolution { dynamics, .. } = &mut ir.study else {
        panic!("bootstrap study should be time evolution");
    };
    *dynamics.integrator_mut() = "abm3".to_string();

    let planned = plan(&ir).expect("staged CPU multilayer must select ABM3");
    let BackendPlanIR::FdmMultilayer(multilayer) = planned.backend_plan else {
        panic!("expected multilayer FDM plan");
    };
    assert_eq!(multilayer.integrator, IntegratorChoice::Abm3);
}

#[test]
fn staged_multilayer_rejects_adaptive_rk23() {
    let mut ir = stacked_two_body_multilayer_problem();
    ir.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({"device": "cpu"}),
    );
    let fullmag_ir::StudyIR::TimeEvolution { dynamics, .. } = &mut ir.study else {
        panic!("bootstrap study should be time evolution");
    };
    *dynamics.integrator_mut() = "rk23".to_string();
    *dynamics.fixed_timestep_mut() = None;
    *dynamics.adaptive_timestep_mut() = Some(fullmag_ir::AdaptiveTimeStepIR {
        tolerance_mode: fullmag_ir::AdaptiveToleranceModeIR::Advanced,
        atol: 1.0e-6,
        rtol: 1.0e-4,
        dt_initial: Some(1.0e-13),
        dt_min: 1.0e-16,
        dt_max: Some(1.0e-11),
        safety: 0.9,
        growth_limit: 2.0,
        shrink_limit: 0.2,
        max_spin_rotation: None,
        norm_tolerance: None,
    });

    let err = plan(&ir).expect_err("staged CPU multilayer must reject adaptive RK23");
    assert!(err
        .reasons
        .iter()
        .any(|reason| reason.contains("multilayer") && reason.contains("adaptive_timestep")));
}

#[test]
fn staged_multilayer_rejects_adaptive_rk23_max_error_convenience() {
    let mut ir = stacked_two_body_multilayer_problem();
    ir.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({"device": "cpu"}),
    );
    let fullmag_ir::StudyIR::TimeEvolution { dynamics, .. } = &mut ir.study else {
        unreachable!()
    };
    *dynamics.integrator_mut() = "rk23".to_string();
    *dynamics.fixed_timestep_mut() = None;
    *dynamics.adaptive_timestep_mut() = Some(fullmag_ir::AdaptiveTimeStepIR {
        tolerance_mode: fullmag_ir::AdaptiveToleranceModeIR::MaxError,
        atol: 1e-6,
        rtol: 0.0,
        dt_initial: Some(1e-15),
        dt_min: 1e-16,
        dt_max: Some(1e-14),
        safety: 0.9,
        growth_limit: 2.0,
        shrink_limit: 0.2,
        max_spin_rotation: None,
        norm_tolerance: None,
    });
    let err = plan(&ir).expect_err("staged CPU multilayer must reject max-error RK23");
    assert!(err
        .reasons
        .iter()
        .any(|reason| reason.contains("multilayer") && reason.contains("adaptive_timestep")));
}

fn set_adaptive_rk45(problem: &mut ProblemIR, mode: fullmag_ir::AdaptiveToleranceModeIR) {
    let dynamics = match &mut problem.study {
        fullmag_ir::StudyIR::TimeEvolution { dynamics, .. }
        | fullmag_ir::StudyIR::Eigenmodes { dynamics, .. }
        | fullmag_ir::StudyIR::FrequencyResponse { dynamics, .. } => dynamics,
        fullmag_ir::StudyIR::Relaxation {
            dynamics: Some(dynamics),
            ..
        } => dynamics,
        _ => panic!("fixture must have dynamics"),
    };
    *dynamics.integrator_mut() = "rk45".to_string();
    *dynamics.fixed_timestep_mut() = None;
    *dynamics.adaptive_timestep_mut() = Some(fullmag_ir::AdaptiveTimeStepIR {
        tolerance_mode: mode,
        atol: 1e-6,
        rtol: 1e-4,
        dt_initial: Some(1e-15),
        dt_min: 1e-16,
        dt_max: Some(1e-14),
        safety: 0.9,
        growth_limit: 2.0,
        shrink_limit: 0.2,
        max_spin_rotation: None,
        norm_tolerance: None,
    });
}

#[test]
fn adaptive_fdm_requires_explicit_cpu_and_rejects_auto_or_cuda_routes() {
    for device in [None, Some("auto")] {
        let mut ir = ProblemIR::bootstrap_example();
        set_adaptive_rk45(&mut ir, fullmag_ir::AdaptiveToleranceModeIR::Advanced);
        if let Some(device) = device {
            ir.problem_meta.runtime_metadata.insert(
                "runtime_selection".into(),
                serde_json::json!({"device": device}),
            );
        }
        let err = plan(&ir).expect_err("automatic adaptive FDM route must fail");
        assert!(err
            .reasons
            .iter()
            .any(|reason| reason.contains("requires explicit") && reason.contains("device='cpu'")));
    }
    let mut cpu = ProblemIR::bootstrap_example();
    set_adaptive_rk45(&mut cpu, fullmag_ir::AdaptiveToleranceModeIR::Advanced);
    cpu.problem_meta.runtime_metadata.insert(
        "runtime_selection".into(),
        serde_json::json!({"device": "cpu"}),
    );
    plan(&cpu).expect("explicit CPU adaptive FDM should remain legal");
    for device in ["cuda", "gpu"] {
        let mut cuda = ProblemIR::bootstrap_example();
        set_adaptive_rk45(&mut cuda, fullmag_ir::AdaptiveToleranceModeIR::Advanced);
        cuda.problem_meta.runtime_metadata.insert(
            "runtime_selection".into(),
            serde_json::json!({"device": device}),
        );
        plan(&cuda).expect("single-grid FDM CUDA adaptive has an executable v2 timestep identity");
    }
}

#[test]
fn adaptive_fdm_geometry_guards_are_cuda_only_and_preserved() {
    let mut cuda = ProblemIR::bootstrap_example();
    set_adaptive_rk45(&mut cuda, fullmag_ir::AdaptiveToleranceModeIR::Advanced);
    cuda.problem_meta.runtime_metadata.insert(
        "runtime_selection".into(),
        serde_json::json!({"device": "cuda"}),
    );
    let fullmag_ir::StudyIR::TimeEvolution { dynamics, .. } = &mut cuda.study else {
        unreachable!()
    };
    let adaptive = dynamics.adaptive_timestep_mut().as_mut().expect("adaptive policy");
    adaptive.max_spin_rotation = Some(0.2);
    adaptive.norm_tolerance = Some(1.0e-6);
    let planned = plan(&cuda).expect("CUDA FDM must preserve enforced geometry guards");
    let BackendPlanIR::Fdm(fdm_plan) = planned.backend_plan else {
        panic!("bootstrap CUDA fixture must produce a single-grid FDM plan");
    };
    let resolved = fdm_plan.adaptive_timestep.expect("planned adaptive policy");
    assert_eq!(resolved.max_spin_rotation, Some(0.2));
    assert_eq!(resolved.norm_tolerance, Some(1.0e-6));

    cuda.problem_meta.runtime_metadata.insert(
        "runtime_selection".into(),
        serde_json::json!({"device": "cpu"}),
    );
    let error = plan(&cuda).expect_err("CPU FDM must reject CUDA-only geometry guards");
    assert!(error.reasons.iter().any(|reason| {
        reason.contains("max_spin_rotation") && reason.contains("unsupported by CPU FDM")
    }));
    assert!(error.reasons.iter().any(|reason| {
        reason.contains("norm_tolerance") && reason.contains("unsupported by CPU FDM")
    }));
}

#[test]
fn adaptive_fdm_accepts_auto_intent_with_managed_device_override_without_mutating_provenance() {
    for override_device in ["gpu", "cpu"] {
        let mut ir = ProblemIR::bootstrap_example();
        set_adaptive_rk45(&mut ir, fullmag_ir::AdaptiveToleranceModeIR::Advanced);
        ir.problem_meta.runtime_metadata.insert(
            "runtime_selection".into(),
            serde_json::json!({"device": "auto"}),
        );
        ir.problem_meta.runtime_metadata.insert(
            "runtime_device_override".into(),
            serde_json::json!({
                "device": override_device,
                "source": "managed_launcher",
            }),
        );
        let planned = plan(&ir).expect("managed device override should qualify auto adaptive FDM");
        assert_eq!(
            ir.problem_meta.runtime_metadata["runtime_selection"]["device"],
            "auto",
            "authored runtime_selection.device='auto' must be preserved in provenance",
        );
        assert_eq!(
            ir.problem_meta.runtime_metadata["runtime_device_override"]["device"],
            override_device,
        );
        let BackendPlanIR::Fdm(fdm_plan) = planned.backend_plan else {
            panic!("bootstrap fixture must plan to FDM");
        };
        assert!(fdm_plan.adaptive_timestep.is_some());
        assert_eq!(
            crate::util::runtime_device_request(&ir),
            Some(override_device),
        );
        assert_eq!(
            crate::util::runtime_requests_cuda(&ir),
            override_device == "gpu",
            "resolved lane must match managed override={override_device}",
        );
    }

    let mut auto_cpu_with_cuda_guards = ProblemIR::bootstrap_example();
    set_adaptive_rk45(
        &mut auto_cpu_with_cuda_guards,
        fullmag_ir::AdaptiveToleranceModeIR::Advanced,
    );
    auto_cpu_with_cuda_guards
        .problem_meta
        .runtime_metadata
        .insert(
            "runtime_selection".into(),
            serde_json::json!({"device": "auto"}),
        );
    auto_cpu_with_cuda_guards
        .problem_meta
        .runtime_metadata
        .insert(
            "runtime_device_override".into(),
            serde_json::json!({"device": "cpu", "source": "managed_launcher"}),
        );
    let fullmag_ir::StudyIR::TimeEvolution { dynamics, .. } =
        &mut auto_cpu_with_cuda_guards.study
    else {
        unreachable!()
    };
    let adaptive = dynamics.adaptive_timestep_mut().as_mut().expect("adaptive policy");
    adaptive.max_spin_rotation = Some(0.2);
    adaptive.norm_tolerance = Some(1.0e-6);
    let cpu_guard_err = plan(&auto_cpu_with_cuda_guards)
        .expect_err("auto+CPU override must reject CUDA-only adaptive guards");
    assert!(cpu_guard_err.reasons.iter().any(|reason| {
        reason.contains("max_spin_rotation") && reason.contains("unsupported by CPU FDM")
    }));
    assert!(cpu_guard_err.reasons.iter().any(|reason| {
        reason.contains("norm_tolerance") && reason.contains("unsupported by CPU FDM")
    }));

    let mut authored_gpu_with_cpu_override = ProblemIR::bootstrap_example();
    set_adaptive_rk45(
        &mut authored_gpu_with_cpu_override,
        fullmag_ir::AdaptiveToleranceModeIR::Advanced,
    );
    authored_gpu_with_cpu_override
        .problem_meta
        .runtime_metadata
        .insert(
            "runtime_selection".into(),
            serde_json::json!({"device": "gpu"}),
        );
    authored_gpu_with_cpu_override
        .problem_meta
        .runtime_metadata
        .insert(
            "runtime_device_override".into(),
            serde_json::json!({"device": "cpu", "source": "managed_launcher"}),
        );
    let fullmag_ir::StudyIR::TimeEvolution { dynamics, .. } =
        &mut authored_gpu_with_cpu_override.study
    else {
        unreachable!()
    };
    dynamics
        .adaptive_timestep_mut()
        .as_mut()
        .expect("adaptive policy")
        .max_spin_rotation = Some(0.2);
    let planned_gpu = plan(&authored_gpu_with_cpu_override)
        .expect("authored device='gpu' must not silently fall back to CPU from launcher override");
    let BackendPlanIR::Fdm(gpu_fdm_plan) = planned_gpu.backend_plan else {
        panic!("bootstrap fixture must plan to FDM");
    };
    assert_eq!(
        gpu_fdm_plan
            .adaptive_timestep
            .as_ref()
            .and_then(|policy| policy.max_spin_rotation),
        Some(0.2),
    );
    assert_eq!(
        crate::util::runtime_device_request(&authored_gpu_with_cpu_override),
        Some("gpu"),
    );
    assert!(crate::util::runtime_requests_cuda(
        &authored_gpu_with_cpu_override
    ));
}

#[test]
fn adaptive_fdm_rejects_brown_thermal_noise_until_sde_replay_is_qualified() {
    let mut ir = ProblemIR::bootstrap_example();
    set_adaptive_rk45(&mut ir, fullmag_ir::AdaptiveToleranceModeIR::Advanced);
    ir.problem_meta.runtime_metadata.insert(
        "runtime_selection".into(),
        serde_json::json!({"device": "cpu"}),
    );
    ir.temperature = Some(300.0);

    let err = plan(&ir).expect_err("adaptive Brown dynamics must fail closed");
    assert!(err.reasons.iter().any(|reason| {
        reason.contains("adaptive_timestep")
            && reason.contains("Brown thermal noise")
            && reason.contains("fixed-step Heun")
    }));
}

#[test]
fn fem_gpu_thermal_noise_plans_fixed_heun_and_rejects_adaptive_rk45() {
    let mut base = ProblemIR::bootstrap_example();
    base.backend_policy.requested_backend = BackendTarget::Fem;
    base.backend_policy.execution_precision = ExecutionPrecision::Double;
    attach_unit_fem_domain_mesh(&mut base);
    base.problem_meta.runtime_metadata.insert(
        "runtime_selection".into(),
        serde_json::json!({"device": "cuda"}),
    );
    base.energy_terms.push(fullmag_ir::EnergyTermIR::ThermalNoise {
        temperature: 300.0,
        seed: None,
    });

    let mut fixed = base.clone();
    let StudyIR::TimeEvolution { dynamics, .. } = &mut fixed.study else {
        panic!("FEM thermal test requires TimeEvolution");
    };
    *dynamics.integrator_mut() = "heun".to_string();
    *dynamics.fixed_timestep_mut() = Some(1.0e-14);
    *dynamics.adaptive_timestep_mut() = None;

    let planned = plan(&fixed).expect("FEM GPU fixed-step Heun ThermalNoise must plan cleanly");
    let BackendPlanIR::Fem(fem) = planned.backend_plan else {
        panic!("expected FEM plan");
    };
    assert_eq!(fem.temperature, Some(300.0));
    assert_eq!(
        fem.thermal_seed_config,
        Some(fullmag_ir::ThermalSeedConfig {
            policy: fullmag_ir::SeedPolicy::SystemEntropy,
            seed: None,
        })
    );

    let mut adaptive = base;
    set_adaptive_rk45(&mut adaptive, fullmag_ir::AdaptiveToleranceModeIR::Advanced);
    let err = plan(&adaptive).expect_err("FEM GPU adaptive rk45 ThermalNoise must fail closed");
    assert!(
        err.reasons
            .iter()
            .any(|reason| reason.contains("FEM GPU thermal noise requires a fixed timestep")),
        "unexpected reasons: {:?}",
        err.reasons
    );
}

fn select_fixed_step_abm3(ir: &mut ProblemIR) {
    let StudyIR::TimeEvolution { dynamics, .. } = &mut ir.study else {
        panic!("ABM3 test requires time evolution");
    };
    *dynamics.integrator_mut() = "abm3".to_string();
    *dynamics.fixed_timestep_mut() = Some(1.0e-15);
    *dynamics.adaptive_timestep_mut() = None;
}

#[test]
fn fixed_step_abm3_rejects_brown_thermal_noise_until_replay_is_qualified() {
    let mut ir = ProblemIR::bootstrap_example();
    select_fixed_step_abm3(&mut ir);
    ir.temperature = Some(300.0);

    let error = plan(&ir).expect_err("ABM3 Brown dynamics must fail closed");
    assert!(error.reasons.iter().any(|reason| {
        reason.contains("ABM3")
            && reason.contains("Brown thermal noise")
            && reason.contains("fixed-step Heun")
    }));
}

#[test]
fn fixed_step_abm3_lowers_frozen_spins_for_combined_checkpoint_execution() {
    let mut ir = ProblemIR::bootstrap_example();
    select_fixed_step_abm3(&mut ir);
    ir.magnets[0].object_id = Some("strip-object".to_string());
    ir.magnetization_constraints
        .push(MagnetizationConstraintIR::FrozenSpins(FrozenSpinsIR {
            schema_version: FROZEN_SPINS_SCHEMA_VERSION.to_string(),
            id: "pin-strip".to_string(),
            name: "Pinned strip".to_string(),
            enabled: true,
            selector: SelectionExprIR::InObject {
                object_id: "strip-object".to_string(),
            },
            reference: FrozenReferencePolicyIR::CaptureCurrentAtActivation {},
            membership: SelectionMembershipPolicyIR::Static {},
            activation: ConstraintActivationIR::AllStages {},
            empty_selection: EmptySelectionPolicyIR::Error,
            inactive_selection: InactiveSelectionPolicyIR::WarnAndIntersect,
        }));

    let execution =
        plan(&ir).expect("ABM3 Frozen Spins must lower after combined checkpoint support");
    let BackendPlanIR::Fdm(fdm) = execution.backend_plan else {
        panic!("expected single-grid FDM plan");
    };
    assert_eq!(fdm.integrator, Some(IntegratorChoice::Abm3));
    let frozen = fdm
        .frozen_spins
        .expect("planner must retain the resolved Frozen Spins carrier");
    assert_eq!(frozen.constraint_ids, vec!["pin-strip"]);
    assert!(frozen.all_active_dofs_frozen);
}

#[test]
fn fem_adaptive_modes_and_geometry_guards_reach_native_plan_controls() {
    for zero_field in ["atol", "rtol"] {
        let mut ir = ProblemIR::bootstrap_example();
        ir.backend_policy.requested_backend = fullmag_ir::BackendTarget::Fem;
        set_adaptive_rk45(&mut ir, fullmag_ir::AdaptiveToleranceModeIR::Advanced);
        let fullmag_ir::StudyIR::TimeEvolution { dynamics, .. } = &mut ir.study else {
            unreachable!()
        };
        let adaptive = dynamics.adaptive_timestep_mut().as_mut().unwrap();
        if zero_field == "atol" {
            adaptive.atol = 0.0;
        } else {
            adaptive.rtol = 0.0;
        }
        adaptive.safety = 1.0;
        adaptive.max_spin_rotation = Some(0.2);
        adaptive.norm_tolerance = Some(1.0e-3);
        let mut errors = Vec::new();
        let controls = validate::planned_study_controls(&ir, BackendTarget::Fem, &mut errors);
        assert!(errors.is_empty(), "{zero_field}: {errors:?}");
        let resolved = controls.adaptive_timestep.expect("adaptive controls");
        assert_eq!(resolved.max_spin_rotation, Some(0.2));
        assert_eq!(resolved.norm_tolerance, Some(1.0e-3));
    }

    let mut max_error = ProblemIR::bootstrap_example();
    max_error.backend_policy.requested_backend = fullmag_ir::BackendTarget::Fem;
    set_adaptive_rk45(
        &mut max_error,
        fullmag_ir::AdaptiveToleranceModeIR::MaxError,
    );
    let fullmag_ir::StudyIR::TimeEvolution { dynamics, .. } = &mut max_error.study else {
        unreachable!()
    };
    let adaptive = dynamics.adaptive_timestep_mut().as_mut().expect("adaptive policy");
    adaptive.rtol = 0.0;
    let mut errors = Vec::new();
    validate::planned_study_controls(&max_error, BackendTarget::Fem, &mut errors);
    assert!(errors.is_empty(), "maximum-error FEM controls: {errors:?}");
}

#[test]
fn native_cuda_three_d_identity_multilayer_keeps_supported_non_heun_integrators() {
    let mut ir = cuda_three_d_identity_multilayer_problem();
    let fullmag_ir::StudyIR::TimeEvolution { dynamics, .. } = &mut ir.study else {
        panic!("bootstrap study should be time evolution");
    };
    *dynamics.integrator_mut() = "rk4".to_string();
    let planned = plan(&ir).expect("native CUDA multilayer v2 supports three_d identity RK4");
    let BackendPlanIR::FdmMultilayer(plan) = planned.backend_plan else {
        panic!("expected multilayer plan");
    };
    assert_eq!(plan.integrator, IntegratorChoice::Rk4);
}

#[test]
fn native_stacked_cuda_shape_does_not_admit_abi_v2_pair_payload() {
    let mut ir = cuda_three_d_identity_multilayer_problem();
    ir.backend_policy
        .discretization_hints
        .as_mut()
        .and_then(|hints| hints.fdm.as_mut())
        .and_then(|fdm| fdm.demag.as_mut())
        .expect("CUDA fixture must provide demag hints")
        .strategy = "auto".to_string();
    let fullmag_ir::StudyIR::TimeEvolution { dynamics, .. } = &mut ir.study else {
        panic!("bootstrap study should be time evolution");
    };
    *dynamics.integrator_mut() = "rk4".to_string();

    let planned = plan(&ir).expect("RK4 auto stack must resolve to native single-grid CUDA");
    let BackendPlanIR::FdmMultilayer(plan) = planned.backend_plan else {
        panic!("expected multilayer plan");
    };
    assert_eq!(plan.integrator, IntegratorChoice::Rk4);
    assert_eq!(plan.planner_summary.estimated_pair_kernels, 0);
    assert_eq!(plan.planner_summary.estimated_unique_kernels, 0);
    assert_eq!(plan.planner_summary.estimated_kernel_bytes, 0);
    assert!(plan
        .planner_summary
        .warnings
        .iter()
        .all(|warning| !warning.contains("cuda_abi_v2_l_squared_pair_payload")));
}

#[test]
fn device_resident_d07_shape_retains_abi_v2_pair_payload_admission() {
    let mut ir = cuda_three_d_identity_multilayer_problem();
    ir.backend_policy
        .discretization_hints
        .as_mut()
        .and_then(|hints| hints.fdm.as_mut())
        .and_then(|fdm| fdm.demag.as_mut())
        .expect("CUDA fixture must provide demag hints")
        .strategy = "auto".to_string();

    let planned = plan(&ir).expect("FP64 Heun auto stack must resolve to D-07 ABI v2");
    let BackendPlanIR::FdmMultilayer(plan) = planned.backend_plan else {
        panic!("expected multilayer plan");
    };
    assert_eq!(plan.integrator, IntegratorChoice::Heun);
    assert_eq!(plan.planner_summary.estimated_pair_kernels, 4);
    assert!(plan.planner_summary.estimated_unique_kernels > 0);
    assert!(plan.planner_summary.estimated_kernel_bytes > 0);
    assert!(plan
        .planner_summary
        .warnings
        .iter()
        .any(|warning| warning.contains("cuda_abi_v2_l_squared_pair_payload")));
}

#[test]
fn checked_multilayer_aggregate_memory_accepts_exact_boundary_and_rejects_next_byte() {
    assert_eq!(
        crate::checked_multilayer_aggregate_memory_bytes(crate::FDM_GRID_MAX_BYTES - 2, 1, 1,)
            .expect("exact aggregate boundary"),
        crate::FDM_GRID_MAX_BYTES
    );
    let error =
        crate::checked_multilayer_aggregate_memory_bytes(crate::FDM_GRID_MAX_BYTES - 1, 1, 1)
            .expect_err("one byte above aggregate boundary must fail");
    assert!(error
        .reasons
        .iter()
        .any(|reason| reason.contains("aggregate memory budget exceeded")));

    let overflow = crate::checked_multilayer_aggregate_memory_bytes(u64::MAX, 1, 0)
        .expect_err("aggregate addition overflow must fail closed");
    assert!(overflow
        .reasons
        .iter()
        .any(|reason| reason.contains("aggregate memory overflow")));
}

#[test]
fn multilayer_planner_rejects_thermal_noise_until_rhs_coverage_exists() {
    let mut ir = stacked_two_body_multilayer_problem();
    ir.temperature = Some(300.0);

    let planned = plan(&ir).expect("multilayer FP64 fixed-Heun thermal noise must plan in M3.3b");
    let BackendPlanIR::FdmMultilayer(ml) = planned.backend_plan else {
        panic!("expected FdmMultilayer plan");
    };
    assert_eq!(ml.temperature, Some(300.0));
    assert_eq!(
        ml.thermal_seed_config,
        Some(fullmag_ir::ThermalSeedConfig {
            policy: fullmag_ir::SeedPolicy::SystemEntropy,
            seed: None,
        })
    );

    let mut with_term = stacked_two_body_multilayer_problem();
    with_term.temperature = Some(300.0);
    with_term
        .energy_terms
        .push(fullmag_ir::EnergyTermIR::ThermalNoise {
            temperature: 300.0,
            seed: Some(77),
        });
    let planned_term = plan(&with_term).expect("multilayer ThermalNoise fixed seed must plan");
    let BackendPlanIR::FdmMultilayer(ml_term) = planned_term.backend_plan else {
        panic!("expected FdmMultilayer plan");
    };
    assert_eq!(
        ml_term.thermal_seed_config,
        Some(fullmag_ir::ThermalSeedConfig {
            policy: fullmag_ir::SeedPolicy::Fixed,
            seed: Some(77),
        })
    );

    for bad_integrator in ["abm3", "rk4"] {
        let mut bad = ir.clone();
        if let fullmag_ir::StudyIR::TimeEvolution {
            dynamics: fullmag_ir::DynamicsIR::Llg { integrator, .. },
            ..
        } = &mut bad.study
        {
            *integrator = bad_integrator.to_string();
        }
        assert!(
            plan(&bad).is_err(),
            "multilayer thermal noise must reject non-Heun integrator '{bad_integrator}'"
        );
    }

    let mut adaptive = ir.clone();
    if let fullmag_ir::StudyIR::TimeEvolution {
        dynamics:
            fullmag_ir::DynamicsIR::Llg {
                integrator,
                fixed_timestep,
                adaptive_timestep,
                ..
            },
        ..
    } = &mut adaptive.study
    {
        *integrator = "rk23".to_string();
        *fixed_timestep = None;
        *adaptive_timestep = Some(fullmag_ir::AdaptiveTimeStepIR {
            tolerance_mode: fullmag_ir::AdaptiveToleranceModeIR::Advanced,
            atol: 1.0e-6,
            rtol: 1.0e-4,
            dt_initial: Some(1.0e-15),
            dt_min: 1.0e-16,
            dt_max: Some(1.0e-14),
            safety: 0.9,
            growth_limit: 2.0,
            shrink_limit: 0.2,
            max_spin_rotation: None,
            norm_tolerance: None,
        });
    }
    assert!(
        plan(&adaptive).is_err(),
        "multilayer thermal noise must reject adaptive timestep"
    );

    let mut fp32 = ir.clone();
    fp32.backend_policy.execution_precision = fullmag_ir::ExecutionPrecision::Single;
    fp32.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({"device": "cuda"}),
    );
    assert!(
        plan(&fp32).is_err(),
        "multilayer thermal noise must reject FP32"
    );

    let mut relax = stacked_two_body_multilayer_problem();
    relax.temperature = Some(300.0);
    relax.study = fullmag_ir::StudyIR::Relaxation {
        algorithm: fullmag_ir::RelaxationAlgorithmIR::LlgOverdamped,
        dynamics: Some(fullmag_ir::DynamicsIR::Llg {
            gyromagnetic_ratio: 2.211e5,
            integrator: "heun".to_string(),
            fixed_timestep: Some(1.0e-13),
            adaptive_timestep: None,
            field_refresh: None,
            mechanics: None,
        }),
        sampling: relax.study.sampling().clone(),
        stop: fullmag_ir::RelaxStopIR {
            torque_tolerance_apm: Some(1e-4),
            energy_tolerance_j: None,
            max_steps: Some(10),
            max_relaxation_time_s: None,
        },
        mechanics: None,
    };
    assert!(
        plan(&relax).is_err(),
        "multilayer thermal noise must reject Relaxation"
    );
}

#[test]
fn multilayer_planner_rejects_spatial_material_fields_until_rhs_coverage_exists() {
    let mut ir = stacked_two_body_multilayer_problem();
    ir.materials[0].kc1_field = Some(vec![1.0e4; 4]);

    let err = plan(&ir).expect_err("multilayer material fields must not be silently ignored");
    assert!(
        err.reasons.iter().any(|reason| {
            reason.contains("per-cell material fields")
                && reason.contains("kc1_field")
                && reason.contains("multilayer FDM")
        }),
        "unexpected planner errors: {:?}",
        err.reasons
    );
}

#[test]
fn multilayer_planner_materializes_region_membership_and_linear_ms_per_layer() {
    let mut ir = stacked_two_body_multilayer_problem();
    let mut region = fullmag_ir::ObjectRegionIR {
        owner_object: "free".to_string(),
        region_id: "free:core".to_string(),
        ..default_test_object_region()
    };
    region.shape = fullmag_ir::RegionShapeIR::Box {
        size: [20e-9, 20e-9, 2e-9],
        center: [0.0, 0.0, 0.0],
    };
    ir.object_regions.push(region);
    ir.material_parameter_fields
        .push(fullmag_ir::MaterialParameterAssignmentIR {
            assignment_id: "free_linear_ms".to_string(),
            owner_object: "free".to_string(),
            region_id: None,
            parameter: fullmag_ir::MaterialParameterNameIR::Ms,
            value: fullmag_ir::MaterialParameterFieldIR::Linear {
                base: 800e3,
                gradient: [1e12, 0.0, 0.0],
                frame: fullmag_ir::RegionFrameIR::Object,
                unit: Some("A/m".to_string()),
            },
            priority: 10,
            conflict_policy: fullmag_ir::RegionConflictPolicyIR::Error,
        });
    for (assignment_id, parameter, base, gradient, unit) in [
        (
            "free_linear_aex",
            fullmag_ir::MaterialParameterNameIR::Aex,
            13e-12,
            1e-4,
            "J/m",
        ),
        (
            "free_linear_alpha",
            fullmag_ir::MaterialParameterNameIR::Alpha,
            0.1,
            1e-5,
            "1",
        ),
    ] {
        ir.material_parameter_fields
            .push(fullmag_ir::MaterialParameterAssignmentIR {
                assignment_id: assignment_id.to_string(),
                owner_object: "free".to_string(),
                region_id: None,
                parameter,
                value: fullmag_ir::MaterialParameterFieldIR::Linear {
                    base,
                    gradient: [gradient, 0.0, 0.0],
                    frame: fullmag_ir::RegionFrameIR::Object,
                    unit: Some(unit.to_string()),
                },
                priority: 10,
                conflict_policy: fullmag_ir::RegionConflictPolicyIR::Error,
            });
    }

    let planned = plan(&ir).expect("multilayer regions and linear Ms must lower per layer");
    let BackendPlanIR::FdmMultilayer(multilayer) = planned.backend_plan else {
        panic!("expected multilayer FDM plan");
    };
    let free = multilayer
        .layers
        .iter()
        .find(|layer| layer.object_id == "free")
        .expect("free layer");
    assert_eq!(free.native_region_mask.as_ref().map(Vec::len), Some(200));
    let legend = free.native_region_legend.as_ref().expect("region legend");
    assert_eq!(legend.len(), 1);
    assert_eq!(legend[0].numeric_id, 1);
    assert_eq!(legend[0].object_id, "free");
    assert_eq!(legend[0].region_id, "free:core");
    let ms_field = free.material.ms_field.as_ref().expect("linear Ms field");
    assert_eq!(ms_field.len(), 200);
    assert_ne!(ms_field[0], ms_field[19]);
    let a_field = free
        .material
        .a_field
        .as_ref()
        .expect("sub-absolute-tolerance Aex gradient must remain non-uniform");
    assert_eq!(a_field.len(), 200);
    assert_ne!(a_field[0], a_field[19]);
    let alpha_field = free
        .material
        .alpha_field
        .as_ref()
        .expect("sub-absolute-tolerance Alpha gradient must remain non-uniform");
    assert_eq!(alpha_field.len(), 200);
    assert_ne!(alpha_field[0], alpha_field[19]);
    assert!(planned.common.material_field_plans.iter().any(|field| {
        field.object_id == "free" && field.parameter == fullmag_ir::MaterialParameterNameIR::Ms
    }));
}

#[test]
fn forced_cuda_multilayer_admits_fp64_and_rejects_fp32_cellwise_material_fields_with_layer_identity() {
    for (parameter, field_name, base, gradient, unit) in [
        (
            fullmag_ir::MaterialParameterNameIR::Ms,
            "ms_field",
            800e3,
            1e12,
            "A/m",
        ),
        (
            fullmag_ir::MaterialParameterNameIR::Aex,
            "a_field",
            13e-12,
            1e-4,
            "J/m",
        ),
        (
            fullmag_ir::MaterialParameterNameIR::Alpha,
            "alpha_field",
            0.1,
            1e-5,
            "1",
        ),
    ] {
        let mut ir = stacked_two_body_multilayer_problem();
        ir.backend_policy
            .discretization_hints
            .as_mut()
            .and_then(|hints| hints.fdm.as_mut())
            .and_then(|fdm| fdm.demag.as_mut())
            .expect("multilayer fixture must provide FDM demag hints")
            .mode = "three_d".to_string();
        ir.problem_meta.runtime_metadata.insert(
            "runtime_selection".to_string(),
            serde_json::json!({"device": "cuda"}),
        );
        ir.material_parameter_fields
            .push(fullmag_ir::MaterialParameterAssignmentIR {
                assignment_id: format!("free_linear_{field_name}"),
                owner_object: "free".to_string(),
                region_id: None,
                parameter,
                value: fullmag_ir::MaterialParameterFieldIR::Linear {
                    base,
                    gradient: [gradient, 0.0, 0.0],
                    frame: fullmag_ir::RegionFrameIR::Object,
                    unit: Some(unit.to_string()),
                },
                priority: 10,
                conflict_policy: fullmag_ir::RegionConflictPolicyIR::Error,
            });

        assert!(
            plan(&ir).is_ok(),
            "forced CUDA FP64 multilayer must admit cellwise {field_name}"
        );

        let mut fp32_ir = ir;
        fp32_ir.backend_policy.execution_precision = ExecutionPrecision::Single;
        let error = plan(&fp32_ir).expect_err("forced CUDA FP32 must reject cellwise material fields");
        let diagnostic = error.reasons.join("\n");
        for expected in [
            "fdm_cuda_multilayer_material_field_unqualified",
            field_name,
            "layer:free",
            "free",
        ] {
            assert!(
                diagnostic.contains(expected),
                "missing {expected:?} in planner diagnostic: {diagnostic}"
            );
        }
    }
}

#[test]
fn forced_cuda_explicit_single_magnet_multilayer_uses_multilayer_material_field_reason_in_fp32() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({"device": "cuda"}),
    );
    ir.backend_policy
        .discretization_hints
        .as_mut()
        .and_then(|hints| hints.fdm.as_mut())
        .expect("bootstrap fixture must provide FDM hints")
        .demag = Some(fullmag_ir::FdmDemagHintsIR {
        strategy: "multilayer_convolution".to_string(),
        mode: "three_d".to_string(),
        fft_backend: "auto".to_string(),
        common_cells: None,
        common_cells_xy: None,
        common_cell_size: None,
    });
    ir.material_parameter_fields
        .push(fullmag_ir::MaterialParameterAssignmentIR {
            assignment_id: "strip_linear_ms".to_string(),
            owner_object: "strip".to_string(),
            region_id: None,
            parameter: fullmag_ir::MaterialParameterNameIR::Ms,
            value: fullmag_ir::MaterialParameterFieldIR::Linear {
                base: 800e3,
                gradient: [1e9, 0.0, 0.0],
                frame: fullmag_ir::RegionFrameIR::Object,
                unit: Some("A/m".to_string()),
            },
            priority: 10,
            conflict_policy: fullmag_ir::RegionConflictPolicyIR::Error,
        });

    assert!(
        plan(&ir).is_ok(),
        "explicit multilayer CUDA FP64 must admit cellwise Ms"
    );

    ir.backend_policy.execution_precision = ExecutionPrecision::Single;
    let error = plan(&ir).expect_err("explicit multilayer CUDA FP32 must reject cellwise Ms");
    let diagnostic = error.reasons.join("\n");
    for expected in [
        "fdm_cuda_multilayer_material_field_unqualified",
        "ms_field",
        "layer:strip",
        "object 'strip'",
    ] {
        assert!(
            diagnostic.contains(expected),
            "missing {expected:?} in planner diagnostic: {diagnostic}"
        );
    }
}

#[test]
fn multilayer_planner_materializes_translated_object_frame_region_membership() {
    let mut ir = stacked_two_body_multilayer_problem();
    let GeometryEntryIR::Translate { by, .. } = &mut ir.geometry.entries[0] else {
        panic!("fixture free geometry must be translated");
    };
    *by = [30e-9, 0.0, 0.0];
    let mut region = fullmag_ir::ObjectRegionIR {
        owner_object: "free".to_string(),
        region_id: "free:translated_core".to_string(),
        ..default_test_object_region()
    };
    region.shape = fullmag_ir::RegionShapeIR::Box {
        size: [20e-9, 20e-9, 2e-9],
        center: [0.0, 0.0, 0.0],
    };
    ir.object_regions.push(region);

    let planned = plan(&ir).expect("object-frame region must follow its translated owner");
    let overlay = study_magnetization_overlay_mask(
        &ir, &planned, &[fullmag_ir::RegionRefIR {
            object_id: "free".into(), region_id: Some("free:translated_core".into()),
        }],
    ).expect("overlay uses the native layer and its winning region IDs");
    let BackendPlanIR::FdmMultilayer(multilayer) = planned.backend_plan else {
        panic!("expected multilayer FDM plan");
    };
    let free = multilayer
        .layers
        .iter()
        .find(|layer| layer.object_id == "free")
        .expect("free layer");
    assert!(free
        .native_region_mask
        .as_deref()
        .is_some_and(|mask| mask.iter().any(|numeric_id| *numeric_id == 1)));
    assert!(free.native_region_legend.as_deref().is_some_and(|legend| {
        legend.iter().any(|entry| {
            entry.numeric_id == 1
                && entry.object_id == "free"
                && entry.region_id == "free:translated_core"
        })
    }));
    let mut offset = 0;
    for layer in &multilayer.layers {
        let end = offset + layer.initial_magnetization.len();
        let native_regions = layer.native_region_mask.as_ref().unwrap();
        for (index, &selected) in overlay[offset..end].iter().enumerate() {
            let active = layer.native_active_mask.as_ref().is_none_or(|mask| mask[index]);
            assert_eq!(selected, layer.object_id == "free" && active && native_regions[index] == 1);
        }
        offset = end;
    }
    assert_eq!(offset, overlay.len());
}

#[test]
fn multilayer_planner_allows_coplanar_bodies_with_disjoint_xy_projections() {
    let mut ir = stacked_two_body_multilayer_problem();
    let GeometryEntryIR::Translate { by, .. } = &mut ir.geometry.entries[1] else {
        panic!("fixture reference geometry must be translated");
    };
    *by = [50e-9, 0.0, 0.0];

    plan(&ir).expect("disjoint XY bodies may share their z interval");
}

#[test]
fn multilayer_planner_allows_diagonally_disjoint_cylinders_with_overlapping_aabbs() {
    let mut ir = stacked_two_body_multilayer_problem();
    ir.geometry.entries = vec![
        GeometryEntryIR::Translate {
            name: "free_geom".to_string(),
            base: std::boxed::Box::new(GeometryEntryIR::Cylinder {
                name: "free_base".to_string(),
                radius: 10e-9,
                height: 2e-9,
                axis: [0.0, 0.0, 1.0],
            }),
            by: [0.0, 0.0, 0.0],
        },
        GeometryEntryIR::Translate {
            name: "ref_geom".to_string(),
            base: std::boxed::Box::new(GeometryEntryIR::Cylinder {
                name: "ref_base".to_string(),
                radius: 10e-9,
                height: 2e-9,
                axis: [0.0, 0.0, 1.0],
            }),
            by: [15e-9, 15e-9, 0.0],
        },
    ];

    plan(&ir).expect("diagonally disjoint cylinders may share their z interval");
}

#[test]
fn multilayer_planner_rejects_positive_xy_and_z_volume_overlap() {
    let mut ir = stacked_two_body_multilayer_problem();
    let GeometryEntryIR::Translate { by, .. } = &mut ir.geometry.entries[1] else {
        panic!("fixture reference geometry must be translated");
    };
    *by = [10e-9, 0.0, 0.0];

    let err = plan(&ir).expect_err("positive physical volume overlap must fail closed");
    assert!(err
        .reasons
        .iter()
        .any(|reason| reason.contains("overlapping bodies")));
}

#[test]
fn multilayer_planner_rejects_translated_sphere_box_volume_overlap() {
    let mut ir = stacked_two_body_multilayer_problem();
    ir.geometry.entries = vec![
        GeometryEntryIR::Translate {
            name: "free_geom".to_string(),
            base: std::boxed::Box::new(GeometryEntryIR::Sphere {
                name: "free_sphere".to_string(),
                radius: 8e-9,
            }),
            by: [0.0, 0.0, 0.0],
        },
        GeometryEntryIR::Translate {
            name: "ref_geom".to_string(),
            base: std::boxed::Box::new(GeometryEntryIR::Box {
                name: "ref_box".to_string(),
                size: [20e-9, 20e-9, 2e-9],
            }),
            by: [2e-9, 0.0, 0.0],
        },
    ];

    let err = plan(&ir).expect_err("translated sphere and box volume overlap must fail closed");
    assert!(err
        .reasons
        .iter()
        .any(|reason| reason.contains("overlapping bodies")));
}

#[test]
fn multilayer_planner_fails_closed_for_csg_body_overlap() {
    let mut ir = stacked_two_body_multilayer_problem();
    ir.geometry.entries[0] = GeometryEntryIR::Difference {
        name: "free_geom".to_string(),
        base: std::boxed::Box::new(GeometryEntryIR::Box {
            name: "free_base".to_string(),
            size: [40e-9, 20e-9, 2e-9],
        }),
        tool: std::boxed::Box::new(GeometryEntryIR::Cylinder {
            name: "free_hole".to_string(),
            radius: 2e-9,
            height: 2e-9,
            axis: [0.0, 0.0, 1.0],
        }),
    };
    let GeometryEntryIR::Translate { by, .. } = &mut ir.geometry.entries[1] else {
        panic!("fixture reference geometry must be translated");
    };
    *by = [0.0, 0.0, 0.0];

    let err = plan(&ir).expect_err("CSG overlap must not be guessed from a bounding box");
    assert!(err
        .reasons
        .iter()
        .any(|reason| reason.contains("cannot safely classify overlap")));
}

#[test]
fn multilayer_planner_materializes_supported_csg_region_and_rejects_unsupported_coupling() {
    let mut region_problem = stacked_two_body_multilayer_problem();
    let mut region = default_test_object_region();
    region.owner_object = "free".to_string();
    region.region_id = "free:csg".to_string();
    region.shape = fullmag_ir::RegionShapeIR::Csg {
        expression: std::boxed::Box::new(GeometryEntryIR::Box {
            name: "unsupported_region_shape".to_string(),
            size: [10e-9, 10e-9, 2e-9],
        }),
    };
    region_problem.object_regions.push(region);
    let region_plan = plan(&region_problem).expect("supported CSG region must materialize");
    let BackendPlanIR::FdmMultilayer(multilayer) = region_plan.backend_plan else {
        panic!("expected multilayer FDM plan");
    };
    let free = multilayer
        .layers
        .iter()
        .find(|layer| layer.object_id == "free")
        .expect("free layer");
    assert!(free
        .native_region_mask
        .as_deref()
        .is_some_and(|mask| { mask.iter().any(|numeric_id| *numeric_id == 1) }));
    assert!(free.native_region_legend.as_deref().is_some_and(|legend| {
        legend
            .iter()
            .any(|entry| entry.region_id == "free:csg" && entry.numeric_id == 1)
    }));

    let mut coupling_problem = stacked_two_body_multilayer_problem();
    coupling_problem.couplings.push(fullmag_ir::CouplingIR {
        coupling_id: "free-ref-exchange".to_string(),
        kind: fullmag_ir::CouplingKindIR::Exchange,
        enabled: true,
        source: fullmag_ir::CouplingEndpointIR::Object {
            object: "free".to_string(),
        },
        target: fullmag_ir::CouplingEndpointIR::Object {
            object: "ref".to_string(),
        },
        parameters: fullmag_ir::CouplingParametersIR::Exchange {
            mode: fullmag_ir::ExchangeCouplingModeIR::Explicit,
            scale: None,
            inter_exchange: Some(1e-12),
        },
        capability_policy: fullmag_ir::CouplingCapabilityPolicyIR::RequireRuntime,
    });
    let coupling_error = plan(&coupling_problem).expect_err("unsupported coupling must fail");
    assert!(coupling_error
        .reasons
        .iter()
        .any(|reason| reason.contains("coupling")));
}

#[test]
fn multilayer_planner_ignores_disabled_object_regions() {
    let mut ir = stacked_two_body_multilayer_problem();
    let mut region = default_test_object_region();
    region.owner_object = "free".to_string();
    region.region_id = "free:r1".to_string();
    region.enabled = false;
    ir.object_regions.push(region);

    plan(&ir).expect("disabled object regions must not affect multilayer FDM planning");
}

#[test]
fn multilayer_planner_rejects_legacy_stt_until_rhs_coverage_exists() {
    let mut ir = stacked_two_body_multilayer_problem();
    ir.current_density = Some([1.0e12, 0.0, 0.0]);
    ir.stt_degree = Some(0.4);
    ir.stt_beta = Some(0.1);

    let err = plan(&ir).expect_err("multilayer STT must not be silently ignored");
    assert!(
        err.reasons
            .iter()
            .any(|reason| reason.contains("spin_torque") && reason.contains("multilayer FDM")),
        "unexpected planner errors: {:?}",
        err.reasons
    );
}

#[test]
fn multilayer_planner_rejects_oersted_until_rhs_coverage_exists() {
    let mut ir = stacked_two_body_multilayer_problem();
    ir.energy_terms.push(EnergyTermIR::OerstedCylinder {
        id: None,
        current: 1.5e-3,
        radius: 20e-9,
        center: [20e-9, 10e-9, 0.0],
        axis: [0.0, 0.0, 1.0],
        time_dependence: None,
    });

    let err = plan(&ir).expect_err("multilayer Oersted must not be silently ignored");
    assert!(
        err.reasons.iter().any(|reason| {
            reason.contains("Oersted")
                && reason.contains("multilayer FDM")
                && reason.contains("RHS coverage")
        }),
        "unexpected planner errors: {:?}",
        err.reasons
    );
    assert!(
        !err.reasons
            .iter()
            .any(|reason| reason.contains("semantic-only")),
        "Oersted rejection must use an explicit executable-coverage diagnostic: {:?}",
        err.reasons
    );
}

#[test]
fn multilayer_planner_rejects_field_drives_until_plan_owns_them() {
    let mut ir = stacked_two_body_multilayer_problem();
    ir.field_drives.push(RegionalFieldDriveIR {
        id: "multilayer-drive".to_string(),
        name: "Multilayer drive".to_string(),
        kind: FieldDriveKindIR::Regional,
        enabled: true,
        target: FieldTargetIR::Global {},
        amplitude_b_t: 1.0e-3,
        direction: [0.0, 1.0, 0.0],
        spatial_profile: FieldSpatialProfileIR::Uniform {},
        waveform: TimeDependenceIR::Constant,
        time_origin: FieldTimeOriginIR::StageLocal,
        activation: DriveActivationIR::AllTimeEvolution {},
        migration: None,
    });

    let error = plan(&ir).expect_err("multilayer FDM must not drop an authored field drive");

    assert!(
        error.reasons.iter().any(
            |reason| reason.contains("RegionalFieldDrive") && reason.contains("multilayer FDM")
        ),
        "unexpected planner errors: {:?}",
        error.reasons
    );
}

#[test]
fn stacked_two_body_problem_lowers_to_multilayer_plan() {
    let mut ir = stacked_two_body_multilayer_problem_with_dmi();
    ir.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({"device": "cuda"}),
    );
    let fdm = ir
        .backend_policy
        .discretization_hints
        .as_mut()
        .and_then(|hints| hints.fdm.as_mut())
        .expect("stacked fixture must provide FDM hints");
    fdm.demag = Some(fullmag_ir::FdmDemagHintsIR {
        strategy: "multilayer_convolution".to_string(),
        mode: "three_d".to_string(),
        fft_backend: "auto".to_string(),
        common_cells: Some([20, 10, 1]),
        common_cells_xy: None,
        common_cell_size: None,
    });
    if let fullmag_ir::StudyIR::TimeEvolution {
        dynamics:
            fullmag_ir::DynamicsIR::Llg {
                integrator,
                fixed_timestep,
                ..
            },
        ..
    } = &mut ir.study
    {
        *integrator = "rk4".to_string();
        *fixed_timestep = Some(2e-13);
    }

    let planned = plan(&ir).expect("stacked two-body problem should lower");
    match planned.backend_plan {
        BackendPlanIR::FdmMultilayer(multilayer) => {
            assert_eq!(multilayer.layers.len(), 2);
            assert_eq!(multilayer.integrator, fullmag_ir::IntegratorChoice::Rk4);
            assert_eq!(multilayer.fixed_timestep, Some(2e-13));
            assert_eq!(multilayer.common_cells, [20, 10, 1]);
            for (actual, expected) in multilayer.layers[0]
                .native_origin
                .iter()
                .zip([-20e-9, -10e-9, -1e-9].iter())
            {
                assert!((actual - expected).abs() < 1e-18);
            }
            for (actual, expected) in multilayer.layers[1]
                .native_origin
                .iter()
                .zip([-20e-9, -10e-9, 3e-9].iter())
            {
                assert!((actual - expected).abs() < 1e-18);
            }
            assert_eq!(
                multilayer.planner_summary.selected_strategy,
                "multilayer_convolution"
            );
            assert_eq!(multilayer.interfacial_dmi, Some(1.5e-3));
            assert_eq!(multilayer.bulk_dmi, None);
        }
        other => panic!("expected FDM multilayer plan, got {other:?}"),
    }

    if let fullmag_ir::StudyIR::TimeEvolution {
        dynamics:
            fullmag_ir::DynamicsIR::Llg {
                integrator,
                fixed_timestep,
                ..
            },
        ..
    } = &mut ir.study
    {
        *integrator = "rk45".to_string();
        *fixed_timestep = Some(1e-13);
    }
    let explicit_error = plan(&ir).expect_err(
        "explicit multilayer_convolution must not use the native single-grid fast path",
    );
    assert!(explicit_error
        .reasons
        .iter()
        .any(|reason| { reason.contains("staged CUDA") && reason.contains("rk45") }));

    ir.backend_policy
        .discretization_hints
        .as_mut()
        .and_then(|hints| hints.fdm.as_mut())
        .and_then(|fdm| fdm.demag.as_mut())
        .expect("stacked fixture must provide demag hints")
        .strategy = "auto".to_string();
    let auto_plan = plan(&ir).expect("auto strategy preserves the legal native CUDA fast path");
    let BackendPlanIR::FdmMultilayer(multilayer) = auto_plan.backend_plan else {
        panic!("expected FDM multilayer plan");
    };
    assert_eq!(multilayer.integrator, fullmag_ir::IntegratorChoice::Rk45);

    ir.backend_policy
        .discretization_hints
        .as_mut()
        .and_then(|hints| hints.fdm.as_mut())
        .and_then(|fdm| fdm.demag.as_mut())
        .expect("stacked fixture must provide demag hints")
        .strategy = "multilayer_convolution".to_string();

    ir.materials.push(fullmag_ir::MaterialIR {
        name: "CoFeB".to_string(),
        saturation_magnetisation: 1.1e6,
        exchange_stiffness: 20e-12,
        damping: 0.03,
        ..ir.materials[0].clone()
    });
    ir.magnets[1].material = "CoFeB".to_string();
    if let fullmag_ir::StudyIR::TimeEvolution {
        dynamics:
            fullmag_ir::DynamicsIR::Llg {
                integrator,
                fixed_timestep,
                ..
            },
        ..
    } = &mut ir.study
    {
        *integrator = "rk23".to_string();
        *fixed_timestep = Some(1e-13);
    }
    let staged = plan(&ir).expect("heterogeneous-material CUDA multilayer RK23 should lower");
    match staged.backend_plan {
        BackendPlanIR::FdmMultilayer(multilayer) => {
            assert_eq!(multilayer.integrator, fullmag_ir::IntegratorChoice::Rk23);
        }
        other => panic!("expected FDM multilayer plan, got {other:?}"),
    }
}

#[test]
fn multilayer_planner_materializes_xy_offset_in_common_scratch_transfer() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.geometry.entries = vec![
        GeometryEntryIR::Translate {
            name: "free_geom".to_string(),
            base: std::boxed::Box::new(GeometryEntryIR::Box {
                name: "free_base".to_string(),
                size: [40e-9, 20e-9, 2e-9],
            }),
            by: [0.0, 0.0, 0.0],
        },
        GeometryEntryIR::Translate {
            name: "ref_geom".to_string(),
            base: std::boxed::Box::new(GeometryEntryIR::Box {
                name: "ref_base".to_string(),
                size: [40e-9, 20e-9, 2e-9],
            }),
            by: [10e-9, 0.0, 4e-9],
        },
    ];
    ir.regions = vec![
        fullmag_ir::RegionIR {
            name: "free_region".to_string(),
            geometry: "free_geom".to_string(),
        },
        fullmag_ir::RegionIR {
            name: "ref_region".to_string(),
            geometry: "ref_geom".to_string(),
        },
    ];
    ir.magnets = vec![
        fullmag_ir::MagnetIR {
            object_id: None,
            name: "free".to_string(),
            region: "free_region".to_string(),
            material: "Py".to_string(),
            initial_magnetization: None,
            absorbing_boundary: None,
        },
        fullmag_ir::MagnetIR {
            object_id: None,
            name: "ref".to_string(),
            region: "ref_region".to_string(),
            material: "Py".to_string(),
            initial_magnetization: None,
            absorbing_boundary: None,
        },
    ];
    ir.energy_terms = vec![
        fullmag_ir::EnergyTermIR::Exchange,
        fullmag_ir::EnergyTermIR::Demag {
            realization: fullmag_ir::RequestedFemDemagIR::Auto,
        },
    ];

    let planned =
        plan(&ir).expect("XY-offset multilayer geometry should lower to scratch transfer");
    let BackendPlanIR::FdmMultilayer(multilayer) = planned.backend_plan else {
        panic!("expected FDM multilayer plan");
    };
    assert_eq!(multilayer.common_cells, [25, 10, 1]);
    for (actual, expected) in multilayer.layers[0]
        .convolution_origin
        .into_iter()
        .zip([-20e-9, -10e-9, -1e-9])
    {
        assert!((actual - expected).abs() < 1e-24);
    }
    for (actual, expected) in multilayer.layers[1]
        .convolution_origin
        .into_iter()
        .zip([-20e-9, -10e-9, 3e-9])
    {
        assert!((actual - expected).abs() < 1e-24);
    }
    assert!(multilayer
        .layers
        .iter()
        .all(|layer| layer.transfer_kind == "push_pull"));
    assert!(multilayer
        .planner_summary
        .warnings
        .iter()
        .any(|warning| warning.contains("xy_geometry_uses_common_scratch_transfer")));
}

#[test]
fn multilayer_planner_lowers_distinct_xy_extents_and_centers() {
    let mut ir = stacked_two_body_multilayer_problem();
    let GeometryEntryIR::Translate { base, by, .. } = &mut ir.geometry.entries[1] else {
        panic!("stacked fixture reference geometry must be translated");
    };
    let GeometryEntryIR::Box { size, .. } = base.as_mut() else {
        panic!("stacked fixture reference geometry must be a box");
    };
    *size = [20e-9, 10e-9, 2e-9];
    *by = [10e-9, 5e-9, 4e-9];

    let planned = plan(&ir).expect(
        "planner must lower distinct XY extents/centers into a multilayer descriptor before runtime qualification",
    );
    let BackendPlanIR::FdmMultilayer(multilayer) = planned.backend_plan else {
        panic!("expected FDM multilayer plan");
    };
    assert_ne!(
        multilayer.layers[0].native_grid,
        multilayer.layers[1].native_grid
    );
    assert_ne!(
        multilayer.layers[0].native_origin,
        multilayer.layers[1].native_origin
    );
}

#[test]
fn xy_transfer_does_not_promote_native_cuda_integrator_lane() {
    let mut ir = stacked_two_body_multilayer_problem();
    let GeometryEntryIR::Translate { by, .. } = &mut ir.geometry.entries[1] else {
        panic!("stacked fixture reference geometry must be translated");
    };
    by[0] = 10e-9;
    ir.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({"device": "cuda", "device_index": 0}),
    );
    if let fullmag_ir::StudyIR::TimeEvolution {
        dynamics:
            fullmag_ir::DynamicsIR::Llg {
                integrator,
                fixed_timestep,
                ..
            },
        ..
    } = &mut ir.study
    {
        *integrator = "rk45".to_string();
        *fixed_timestep = Some(1e-13);
    }

    let error = plan(&ir).expect_err(
        "native CUDA multilayer must remain fail-closed when XY transfer descriptors are required",
    );
    assert!(error.reasons.iter().any(|reason| {
        reason.contains("staged CUDA multilayer FDM runner supports only")
            && reason.contains("rk45")
    }));
}

#[test]
fn fem_eigen_backend_with_mesh_asset_plans_successfully() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fem;
    ir.backend_policy.discretization_hints = Some(fullmag_ir::DiscretizationHintsIR {
        fdm: Some(fullmag_ir::FdmHintsIR {
            cell: [2e-9, 2e-9, 5e-9],
            default_cell: None,
            per_magnet: None,
            demag: None,
            boundary_correction: None,
            boundary_phi_floor: None,
            boundary_delta_min: None,
            projection_policy: None,
        }),
        fem: Some(fullmag_ir::FemHintsIR {
            gpu_bb_preconditioner: None,
            order: 1,
            hmax: 2e-9,
            mesh: Some("meshes/unit_tet.msh".to_string()),
            demag_solver_policy: None,
        }),
        hybrid: None,
    });
    ir.geometry_assets = Some(fullmag_ir::GeometryAssetsIR {
        fdm_grid_assets: vec![],
        fem_mesh_assets: vec![fullmag_ir::FemMeshAssetIR {
            geometry_name: "strip".to_string(),
            mesh_source: Some("meshes/unit_tet.msh".to_string()),
            mesh: Some(fullmag_ir::MeshIR {
                mesh_name: "strip".to_string(),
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
            }),
        }],
        fem_domain_mesh_asset: None,
    });
    ir.energy_terms = vec![
        fullmag_ir::EnergyTermIR::Exchange,
        fullmag_ir::EnergyTermIR::InterfacialDmi {
            d: 2.5e-3,
            interface_normal: Some([0.0, 3.0, 4.0]),
            interface_normal_field: None,
        },
    ];
    ir.study = fullmag_ir::StudyIR::Eigenmodes {
        dynamics: ir.study.dynamics().clone(),
        operator: fullmag_ir::EigenOperatorConfigIR {
            kind: fullmag_ir::EigenOperatorIR::LinearizedLlg,
            include_demag: false,
        },
        count: 5,
        target: fullmag_ir::EigenTargetIR::Lowest,
        equilibrium: fullmag_ir::EquilibriumSourceIR::Provided,
        k_sampling: Some(fullmag_ir::KSamplingIR::Single {
            k_vector: [0.0, 0.0, 0.0],
        }),
        bias_field_sweep: None,
        normalization: fullmag_ir::EigenNormalizationIR::UnitL2,
        damping_policy: fullmag_ir::EigenDampingPolicyIR::Ignore,
        spin_wave_bc: fullmag_ir::SpinWaveBoundaryConditionIR::default(),
        magnetostatic_bc: fullmag_ir::MagnetostaticBoundaryConditionIR::default(),
        sampling: fullmag_ir::SamplingIR {
            table_autosave: None,
            stage_autosave: None,
            outputs: vec![
                fullmag_ir::OutputIR::EigenSpectrum {
                    quantity: "eigenfrequency".to_string(),
                    scope: None,
                    fourier_projection: None,
                },
                fullmag_ir::OutputIR::EigenMode {
                    field: "mode".to_string(),
                    all_modes: false,
                    indices: vec![0, 1],
                    branches: vec![],
                    sample_selector: None,
                    profile: fullmag_ir::ModalStorageProfileIR::Scientific,
                    legacy_export: false,
                },
            ],
        },
        mode_tracking: None,
        include_mechanics: false,
        equilibrium_mechanics: None,
        mechanical_damping_policy: None,
    };
    let dispersion_validation = serde_json::json!({
        "kind": "thin_film_de_bv_low_k",
        "analytic_model": "kalinikos_slab_n0",
        "film_thickness_m": 80.0e-9,
        "equilibrium_magnetization": [1.0, 0.0, 0.0],
        "film_normal": [0.0, 0.0, 1.0],
        "max_k_rad_per_m": 3.0e6,
        "max_relative_error": 0.10,
        "frequency_window_hz": {
            "min": 0.0,
            "max": 5.0e9
        },
        "scenarios": [
            {
                "geometry": "backward_volume",
                "branch_id": "branch_0",
                "sample_indices": [0, 1, 2]
            },
            {
                "geometry": "damon_eshbach",
                "branch_id": "branch_0",
                "sample_indices": [0, 3, 4]
            }
        ]
    });
    ir.problem_meta.runtime_metadata.insert(
        "dispersion_validation".to_string(),
        dispersion_validation.clone(),
    );

    let planned = plan(&ir).expect("FEM eigen mesh asset should produce a FemEigenPlanIR");
    match planned.backend_plan {
        BackendPlanIR::FemEigen(fem) => {
            assert_eq!(fem.mesh.mesh_name, "strip");
            assert_eq!(fem.mesh.nodes.len(), 4);
            assert_eq!(fem.count, 5);
            assert_eq!(fem.target, fullmag_ir::EigenTargetIR::Lowest);
            assert!(fem.enable_exchange);
            assert!(!fem.enable_demag);
            assert_eq!(fem.normalization, fullmag_ir::EigenNormalizationIR::UnitL2);
            assert_eq!(fem.interfacial_dmi, Some(2.5e-3));
            let normal = fem
                .dmi_interface_normal
                .expect("planner should propagate normalized iDMI interface_normal");
            assert!(normal[0].abs() <= 1e-12);
            assert!((normal[1] - 0.6).abs() <= 1e-12);
            assert!((normal[2] - 0.8).abs() <= 1e-12);
            let planned_validation = serde_json::to_value(&fem.dispersion_validation)
                .expect("dispersion_validation should serialize");
            assert_eq!(planned_validation, serde_json::json!(dispersion_validation));
        }
        other => panic!("expected FEM eigen plan, got {other:?}"),
    }

    let mut c1 = ir.clone();
    let mut c1_validation = dispersion_validation.clone();
    c1_validation["film_thickness_m"] = serde_json::json!(10e-9);
    c1_validation["max_k_rad_per_m"] = serde_json::json!(std::f64::consts::PI / 200e-9);
    c1_validation["frequency_window_hz"]["max"] = serde_json::json!(15e9);
    c1.problem_meta
        .runtime_metadata
        .insert("dispersion_validation".to_string(), c1_validation.clone());
    let c1_plan = plan(&c1).expect("C1 comparison range must not be capped by the low-k preset");
    match c1_plan.backend_plan {
        BackendPlanIR::FemEigen(fem) => assert_eq!(
            serde_json::to_value(fem.dispersion_validation).unwrap(),
            c1_validation
        ),
        other => panic!("expected FEM eigen plan, got {other:?}"),
    }

    let mut invalid = ir;
    invalid.problem_meta.runtime_metadata.insert(
        "dispersion_validation".to_string(),
        serde_json::json!({
            "kind": "thin_film_de_bv_low_k",
            "analytic_model": "kalinikos_slab_n0",
            "film_thickness_m": 80.0e-9,
            "equilibrium_magnetization": [1.0, 0.0, 0.0],
            "film_normal": [0.0, 0.0, 1.0],
            "max_k_rad_per_m": -1.0,
            "frequency_window_hz": {
                "min": 0.0,
                "max": 5.0e9
            },
            "scenarios": [
                {
                    "geometry": "backward_volume",
                    "branch_id": "branch_0",
                    "sample_indices": [0, 1, 2]
                },
                {
                    "geometry": "damon_eshbach",
                    "branch_id": "branch_0",
                    "sample_indices": [0, 3, 4]
                }
            ]
        }),
    );
    let err = plan(&invalid)
        .expect_err("FEM eigen dispersion validation must reject nonpositive k range");
    assert!(err
        .reasons
        .iter()
        .any(|reason| reason.contains("max_k_rad_per_m")));
}

#[test]
fn fem_eigen_carries_k0_kittel_validation_from_runtime_metadata() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fem;
    ir.geometry_assets = Some(fullmag_ir::GeometryAssetsIR {
        fdm_grid_assets: Vec::new(),
        fem_mesh_assets: vec![fullmag_ir::FemMeshAssetIR {
            geometry_name: "strip".to_string(),
            mesh_source: None,
            mesh: Some(fullmag_ir::MeshIR {
                mesh_name: "uniform_layer".to_string(),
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
            }),
        }],
        fem_domain_mesh_asset: None,
    });
    ir.energy_terms = vec![
        fullmag_ir::EnergyTermIR::Exchange,
        fullmag_ir::EnergyTermIR::Zeeman { b: [0.1, 0.0, 0.0] },
    ];
    ir.study = fullmag_ir::StudyIR::Eigenmodes {
        dynamics: ir.study.dynamics().clone(),
        operator: fullmag_ir::EigenOperatorConfigIR {
            kind: fullmag_ir::EigenOperatorIR::LinearizedLlg,
            include_demag: false,
        },
        count: 1,
        target: fullmag_ir::EigenTargetIR::Lowest,
        equilibrium: fullmag_ir::EquilibriumSourceIR::Provided,
        k_sampling: Some(fullmag_ir::KSamplingIR::Single {
            k_vector: [0.0, 0.0, 0.0],
        }),
        bias_field_sweep: None,
        normalization: fullmag_ir::EigenNormalizationIR::UnitL2,
        damping_policy: fullmag_ir::EigenDampingPolicyIR::Ignore,
        spin_wave_bc: fullmag_ir::SpinWaveBoundaryConditionIR::default(),
        magnetostatic_bc: fullmag_ir::MagnetostaticBoundaryConditionIR::default(),
        sampling: fullmag_ir::SamplingIR {
            table_autosave: None,
            stage_autosave: None,
            outputs: vec![fullmag_ir::OutputIR::EigenSpectrum {
                quantity: "eigenfrequency".to_string(),
                scope: None,
                fourier_projection: None,
            }],
        },
        mode_tracking: None,
        include_mechanics: false,
        equilibrium_mechanics: None,
        mechanical_damping_policy: None,
    };
    let k0_kittel_validation = serde_json::json!({
        "kind": "k0_kittel_field_sweep",
        "model": "thin_film_in_plane",
        "field_units": "A_per_m",
        "relative_tolerance": 0.05,
        "material": {
            "effective_magnetisation": 800000.0
        },
        "samples": [
            {"sample_index": 0, "bias_field": [40000.0, 0.0, 0.0]},
            {"sample_index": 1, "bias_field": [80000.0, 0.0, 0.0]},
            {"sample_index": 2, "bias_field": [120000.0, 0.0, 0.0]}
        ]
    });
    ir.problem_meta.runtime_metadata.insert(
        "k0_kittel_validation".to_string(),
        k0_kittel_validation.clone(),
    );

    let planned = plan(&ir).expect("FEM eigen plan should carry k0 Kittel validation");
    match planned.backend_plan {
        BackendPlanIR::FemEigen(fem) => {
            let planned_validation = serde_json::to_value(&fem.k0_kittel_validation)
                .expect("k0_kittel_validation should serialize");
            assert_eq!(planned_validation, serde_json::json!(k0_kittel_validation));
        }
        other => panic!("expected FEM eigen plan, got {other:?}"),
    }

    let mut invalid = ir;
    invalid.problem_meta.runtime_metadata.insert(
        "k0_kittel_validation".to_string(),
        serde_json::json!({
            "kind": "k0_kittel_field_sweep",
            "model": "macrospin_larmor",
            "field_units": "A_per_m",
            "relative_tolerance": 0.05,
            "samples": [
                {"sample_index": 0, "bias_field": [40000.0, 0.0, 0.0]},
                {"sample_index": 1, "bias_field": [80000.0, 0.0, 0.0]}
            ]
        }),
    );
    let err =
        plan(&invalid).expect_err("FEM eigen k0 Kittel validation must require three samples");
    assert!(err
        .reasons
        .iter()
        .any(|reason| reason.contains("k0_kittel_validation.samples")));

    let mut unsupported_demag_kind = invalid;
    unsupported_demag_kind.problem_meta.runtime_metadata.insert(
        "k0_kittel_validation".to_string(),
        serde_json::json!({
            "kind": "k0_kittel_field_sweep",
            "case_id": "K0-3",
            "demag_kind": "unvalidated_airbox",
            "model": "thin_film_in_plane",
            "field_units": "A_per_m",
            "relative_tolerance": 0.02,
            "material": {
                "effective_magnetisation": 800000.0
            },
            "samples": [
                {"sample_index": 0, "bias_field": [40000.0, 0.0, 0.0]},
                {"sample_index": 1, "bias_field": [80000.0, 0.0, 0.0]},
                {"sample_index": 2, "bias_field": [120000.0, 0.0, 0.0]}
            ]
        }),
    );
    let err = plan(&unsupported_demag_kind).expect_err("unknown K0 Kittel demag_kind must fail");
    assert!(err
        .reasons
        .iter()
        .any(|reason| reason.contains("demag_kind") && reason.contains("periodic_airbox_k0")));
}

#[test]
fn fem_eigen_allows_k0_kittel_synthetic_demag_factor_floquet_path() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fem;
    ir.geometry_assets = Some(fullmag_ir::GeometryAssetsIR {
        fdm_grid_assets: Vec::new(),
        fem_mesh_assets: Vec::new(),
        fem_domain_mesh_asset: Some(fullmag_ir::FemDomainMeshAssetIR {
            mesh_source: None,
            mesh: Some(fullmag_ir::MeshIR {
                mesh_name: "uniform_layer".to_string(),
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
                periodic_node_pairs: vec![fullmag_ir::MeshPeriodicNodePairIR {
                    pair_id: "x_faces".to_string(),
                    node_a: 0,
                    node_b: 1,
                }],
                per_domain_quality: std::collections::HashMap::new(),
            }),
            region_markers: vec![fullmag_ir::FemDomainRegionMarkerIR {
                geometry_name: "strip".to_string(),
                marker: 1,
            }],
            object_region_markers: Vec::new(),
            build_report: None,
        }),
    });
    if let Some(mesh) = ir
        .geometry_assets
        .as_mut()
        .and_then(|assets| assets.fem_domain_mesh_asset.as_mut())
        .and_then(|asset| asset.mesh.as_mut())
    {
        complete_test_airbox_boundaries(mesh);
    }
    ir.energy_terms = vec![
        fullmag_ir::EnergyTermIR::Exchange,
        fullmag_ir::EnergyTermIR::Demag {
            realization: fullmag_ir::RequestedFemDemagIR::default(),
        },
        fullmag_ir::EnergyTermIR::Zeeman {
            b: [0.02, 0.0, 0.0],
        },
    ];
    ir.problem_meta.runtime_metadata.insert(
        "k0_kittel_validation".to_string(),
        serde_json::json!({
            "kind": "k0_kittel_field_sweep",
            "case_id": "K0-3",
            "demag_kind": "synthetic_demag_factor",
            "model": "thin_film_in_plane",
            "field_units": "A_per_m",
            "relative_tolerance": 0.02,
            "material": {
                "effective_magnetisation": 800000.0
            },
            "samples": [
                {"sample_index": 0, "bias_field": [15915.494309189535, 0.0, 0.0]},
                {"sample_index": 1, "bias_field": [39788.735772973836, 0.0, 0.0]},
                {"sample_index": 2, "bias_field": [79577.47154594767, 0.0, 0.0]}
            ]
        }),
    );
    ir.study = fullmag_ir::StudyIR::Eigenmodes {
        dynamics: ir.study.dynamics().clone(),
        operator: fullmag_ir::EigenOperatorConfigIR {
            kind: fullmag_ir::EigenOperatorIR::LinearizedLlg,
            include_demag: true,
        },
        count: 1,
        target: fullmag_ir::EigenTargetIR::FrequencyWindow {
            frequency_min_hz: 100.0e6,
            frequency_max_hz: 25.0e9,
        },
        equilibrium: fullmag_ir::EquilibriumSourceIR::Provided,
        k_sampling: Some(fullmag_ir::KSamplingIR::Path {
            points: vec![
                fullmag_ir::KPointIR {
                    label: Some("H20mT".to_string()),
                    k_vector: [0.0, 0.0, 0.0],
                },
                fullmag_ir::KPointIR {
                    label: Some("H100mT".to_string()),
                    k_vector: [0.0, 0.0, 0.0],
                },
            ],
            samples_per_segment: vec![2],
            closed: false,
        }),
        bias_field_sweep: None,
        normalization: fullmag_ir::EigenNormalizationIR::UnitL2,
        damping_policy: fullmag_ir::EigenDampingPolicyIR::Ignore,
        spin_wave_bc: fullmag_ir::SpinWaveBoundaryConditionIR::Config(
            fullmag_ir::SpinWaveBoundaryConfigIR {
                kind: fullmag_ir::SpinWaveBoundaryKindIR::Floquet,
                boundary_pair_id: Some("x_faces".to_string()),
                pair_ids: Vec::new(),
                phase_convention: fullmag_ir::PhaseConventionIR::default(),
                surface_anisotropy_ks: None,
                surface_anisotropy_axis: None,
            },
        ),
        magnetostatic_bc: fullmag_ir::MagnetostaticBoundaryConditionIR::default(),
        sampling: fullmag_ir::SamplingIR {
            table_autosave: None,
            stage_autosave: None,
            outputs: vec![fullmag_ir::OutputIR::EigenSpectrum {
                quantity: "eigenfrequency".to_string(),
                scope: None,
                fourier_projection: None,
            }],
        },
        mode_tracking: None,
        include_mechanics: false,
        equilibrium_mechanics: None,
        mechanical_damping_policy: None,
    };

    let planned = plan(&ir).expect("K0-3 synthetic demag-factor Floquet field sweep is k=0");
    match planned.backend_plan {
        BackendPlanIR::FemEigen(fem) => {
            assert!(fem.operator.include_demag);
            assert_eq!(
                fem.k0_kittel_validation
                    .as_ref()
                    .and_then(|validation| validation.demag_kind.as_deref()),
                Some("synthetic_demag_factor")
            );
        }
        other => panic!("expected FEM eigen plan, got {other:?}"),
    }

    let mut mixed = ir;
    mixed.problem_meta.runtime_metadata.insert(
        "dispersion_validation".to_string(),
        serde_json::json!({
            "kind": "thin_film_de_bv_low_k",
            "analytic_model": "kalinikos_slab_n0",
            "film_thickness_m": 10.0e-9,
            "equilibrium_magnetization": [1.0, 0.0, 0.0],
            "film_normal": [0.0, 0.0, 1.0],
            "max_k_rad_per_m": 1.0e7,
            "max_relative_error": 0.10,
            "frequency_window_hz": {"min": 0.0, "max": 15.0e9},
            "scenarios": [
                {"geometry": "backward_volume", "branch_id": "branch_0", "sample_indices": [0, 1, 2]},
                {"geometry": "damon_eshbach", "branch_id": "branch_0", "sample_indices": [0, 1, 2]}
            ]
        }),
    );
    let err = plan(&mixed)
        .expect_err("synthetic K0 demag and dispersion validation must not share one plan");
    assert!(err
        .reasons
        .iter()
        .any(|reason| { reason.contains("dispersion_validation cannot be combined") }), "{err:?}");
}

fn k0_periodic_airbox_fem_eigen_ir() -> ProblemIR {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fem;
    ir.geometry_assets = Some(fullmag_ir::GeometryAssetsIR {
        fdm_grid_assets: Vec::new(),
        fem_mesh_assets: Vec::new(),
        fem_domain_mesh_asset: Some(fullmag_ir::FemDomainMeshAssetIR {
            mesh_source: None,
            mesh: Some(fullmag_ir::MeshIR {
                mesh_name: "uniform_layer_airbox".to_string(),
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
            }),
            region_markers: vec![fullmag_ir::FemDomainRegionMarkerIR {
                geometry_name: "strip".to_string(),
                marker: 1,
            }],
            object_region_markers: Vec::new(),
            build_report: None,
        }),
    });
    if let Some(mesh) = ir
        .geometry_assets
        .as_mut()
        .and_then(|assets| assets.fem_domain_mesh_asset.as_mut())
        .and_then(|asset| asset.mesh.as_mut())
    {
        complete_test_airbox_boundaries(mesh);
    }
    ir.energy_terms = vec![
        fullmag_ir::EnergyTermIR::Exchange,
        fullmag_ir::EnergyTermIR::Demag {
            realization: fullmag_ir::RequestedFemDemagIR::default(),
        },
        fullmag_ir::EnergyTermIR::Zeeman {
            b: [0.02, 0.0, 0.0],
        },
    ];
    ir.problem_meta.runtime_metadata.insert(
        "k0_kittel_validation".to_string(),
        serde_json::json!({
            "kind": "k0_kittel_field_sweep",
            "case_id": "K0-3",
            "demag_kind": "periodic_airbox_k0",
            "model": "thin_film_in_plane",
            "field_units": "A_per_m",
            "relative_tolerance": 0.02,
            "material": {
                "effective_magnetisation": 800000.0
            },
            "samples": [
                {"sample_index": 0, "bias_field": [15915.494309189535, 0.0, 0.0]},
                {"sample_index": 1, "bias_field": [39788.735772973836, 0.0, 0.0]},
                {"sample_index": 2, "bias_field": [79577.47154594767, 0.0, 0.0]}
            ]
        }),
    );
    ir.study = fullmag_ir::StudyIR::Eigenmodes {
        dynamics: ir.study.dynamics().clone(),
        operator: fullmag_ir::EigenOperatorConfigIR {
            kind: fullmag_ir::EigenOperatorIR::Full2x2,
            include_demag: true,
        },
        count: 1,
        target: fullmag_ir::EigenTargetIR::FrequencyWindow {
            frequency_min_hz: 100.0e6,
            frequency_max_hz: 25.0e9,
        },
        equilibrium: fullmag_ir::EquilibriumSourceIR::Provided,
        k_sampling: Some(fullmag_ir::KSamplingIR::Path {
            points: vec![
                fullmag_ir::KPointIR {
                    label: Some("H20mT".to_string()),
                    k_vector: [0.0, 0.0, 0.0],
                },
                fullmag_ir::KPointIR {
                    label: Some("H100mT".to_string()),
                    k_vector: [0.0, 0.0, 0.0],
                },
            ],
            samples_per_segment: vec![2],
            closed: false,
        }),
        bias_field_sweep: None,
        normalization: fullmag_ir::EigenNormalizationIR::UnitL2,
        damping_policy: fullmag_ir::EigenDampingPolicyIR::Ignore,
        spin_wave_bc: fullmag_ir::SpinWaveBoundaryConditionIR::Config(
            fullmag_ir::SpinWaveBoundaryConfigIR {
                kind: fullmag_ir::SpinWaveBoundaryKindIR::Periodic,
                boundary_pair_id: Some("x_faces".to_string()),
                pair_ids: Vec::new(),
                phase_convention: fullmag_ir::PhaseConventionIR::default(),
                surface_anisotropy_ks: None,
                surface_anisotropy_axis: None,
            },
        ),
        magnetostatic_bc: fullmag_ir::MagnetostaticBoundaryConditionIR::default(),
        sampling: fullmag_ir::SamplingIR {
            table_autosave: None,
            stage_autosave: None,
            outputs: vec![fullmag_ir::OutputIR::EigenSpectrum {
                quantity: "eigenfrequency".to_string(),
                scope: None,
                fourier_projection: None,
            }],
        },
        mode_tracking: None,
        include_mechanics: false,
        equilibrium_mechanics: None,
        mechanical_damping_policy: None,
    };

    ir.pbc = Some(fullmag_ir::FdmPeriodicityIR {
        axes: [
            fullmag_ir::AxisBoundary::Periodic,
            fullmag_ir::AxisBoundary::Periodic,
            fullmag_ir::AxisBoundary::Open,
        ],
        demag: fullmag_ir::FdmDemagPeriodicityIR::PeriodicAirboxK0,
        image_counts: None,
    });
    let fullmag_ir::StudyIR::Eigenmodes {
        k_sampling,
        magnetostatic_bc,
        ..
    } = &mut ir.study
    else {
        unreachable!("fixture must remain an eigenmode study")
    };
    *k_sampling = Some(fullmag_ir::KSamplingIR::Single {
        k_vector: [0.0, 0.0, 0.0],
    });
    *magnetostatic_bc = fullmag_ir::MagnetostaticBoundaryConditionIR::PeriodicAirboxK0;
    ir
}

fn branch_selector_fem_eigen_ir(k_sampling: Option<fullmag_ir::KSamplingIR>) -> ProblemIR {
    let is_path = matches!(
        k_sampling.as_ref(),
        Some(fullmag_ir::KSamplingIR::Path { .. })
    );
    let mut ir = k0_periodic_airbox_fem_eigen_ir();
    ir.problem_meta
        .runtime_metadata
        .remove("k0_kittel_validation");
    ir.pbc = None;
    ir.energy_terms = vec![fullmag_ir::EnergyTermIR::Exchange];
    let fullmag_ir::StudyIR::Eigenmodes {
        operator,
        k_sampling: study_k_sampling,
        spin_wave_bc,
        magnetostatic_bc,
        sampling,
        ..
    } = &mut ir.study
    else {
        unreachable!("fixture must remain an eigenmode study")
    };
    operator.kind = fullmag_ir::EigenOperatorIR::LinearizedLlg;
    operator.include_demag = false;
    *study_k_sampling = k_sampling;
    *spin_wave_bc = if is_path {
        fullmag_ir::SpinWaveBoundaryConditionIR::Config(fullmag_ir::SpinWaveBoundaryConfigIR {
            kind: fullmag_ir::SpinWaveBoundaryKindIR::Floquet,
            boundary_pair_id: Some("x_faces".to_string()),
            pair_ids: Vec::new(),
            phase_convention: fullmag_ir::PhaseConventionIR::default(),
            surface_anisotropy_ks: None,
            surface_anisotropy_axis: None,
        })
    } else {
        fullmag_ir::SpinWaveBoundaryConditionIR::default()
    };
    *magnetostatic_bc = fullmag_ir::MagnetostaticBoundaryConditionIR::Open;
    sampling.outputs = vec![fullmag_ir::OutputIR::EigenSpectrum {
        quantity: "eigenfrequency".to_string(),
        scope: None,
        fourier_projection: None,
    }];
    ir
}

fn free_gamma_modal_policy_fixture(
    operator_kind: fullmag_ir::EigenOperatorIR,
    target: fullmag_ir::EigenTargetIR,
    damping_policy: fullmag_ir::EigenDampingPolicyIR,
) -> ProblemIR {
    let mut ir = branch_selector_fem_eigen_ir(Some(fullmag_ir::KSamplingIR::Single {
        k_vector: [0.0, 0.0, 0.0],
    }));
    ir.energy_terms = vec![fullmag_ir::EnergyTermIR::Exchange];
    if let fullmag_ir::StudyIR::Eigenmodes {
        operator,
        target: planned_target,
        damping_policy: planned_damping_policy,
        spin_wave_bc,
        magnetostatic_bc,
        ..
    } = &mut ir.study
    {
        operator.kind = operator_kind;
        operator.include_demag = false;
        *planned_target = target;
        *planned_damping_policy = damping_policy;
        *spin_wave_bc = fullmag_ir::SpinWaveBoundaryConditionIR::default();
        *magnetostatic_bc = fullmag_ir::MagnetostaticBoundaryConditionIR::Open;
    } else {
        unreachable!("fixture must remain an eigenmode study");
    }
    ir
}

fn eigen_mode_output(indices: Vec<u32>, branches: Vec<u32>) -> fullmag_ir::OutputIR {
    fullmag_ir::OutputIR::EigenMode {
        field: "mode".to_string(),
        all_modes: false,
        indices,
        branches,
        sample_selector: None,
        profile: fullmag_ir::ModalStorageProfileIR::Scientific,
        legacy_export: false,
    }
}

fn set_eigen_mode_outputs(ir: &mut ProblemIR, outputs: Vec<fullmag_ir::OutputIR>) {
    let fullmag_ir::StudyIR::Eigenmodes { sampling, .. } = &mut ir.study else {
        unreachable!("fixture must remain an eigenmode study")
    };
    sampling.outputs = vec![fullmag_ir::OutputIR::EigenSpectrum {
        quantity: "eigenfrequency".to_string(),
        scope: None,
        fourier_projection: None,
    }];
    sampling.outputs.extend(outputs);
}

#[test]
fn fem_eigen_allows_k0_kittel_periodic_airbox_shared_domain_path() {
    let ir = k0_periodic_airbox_fem_eigen_ir();
    let planned = plan(&ir).expect("K0-3 periodic_airbox_k0 should plan with shared-domain airbox");
    match planned.backend_plan {
        BackendPlanIR::FemEigen(fem) => {
            assert_eq!(
                fem.k0_kittel_validation
                    .as_ref()
                    .and_then(|validation| validation.demag_kind.as_deref()),
                Some("periodic_airbox_k0")
            );
            assert_eq!(
                fem.domain_mesh_mode,
                fullmag_ir::FemDomainMeshModeIR::SharedDomainMeshWithAir
            );
            assert!(fem.enable_demag);
        }
        other => panic!("expected FEM eigen plan, got {other:?}"),
    }
}

#[test]
fn fem_eigen_bias_field_sweep_plans_declared_samples_with_resolved_execution() {
    let mut encoded = serde_json::to_value(k0_periodic_airbox_fem_eigen_ir())
        .expect("bounded K0 fixture serializes");
    encoded["problem_meta"]["runtime_metadata"]
        .as_object_mut()
        .expect("fixture runtime metadata should be an object")
        .remove("k0_kittel_validation");
    encoded["materials"][0]["damping"] = serde_json::json!(0.0);
    encoded["study"]["bias_field_sweep"] = serde_json::json!({
        "samples_a_per_m": [[12500.0, 0.0, 0.0], [25000.0, 0.0, 0.0]],
        "equilibrium_policy": "continuation",
        "ordering": "declared",
        "continuation_seed": "previous_accepted_equilibrium"
    });
    let ir: ProblemIR = serde_json::from_value(encoded).expect("bias sweep IR deserializes");
    let mut ir = ir;
    set_eigen_mode_outputs(&mut ir, vec![eigen_mode_output(Vec::new(), vec![1])]);

    let planned = plan(&ir).expect("legal K0 bias sweep plans before CPU/GPU resolution");
    let value = serde_json::to_value(planned).expect("planned sweep serializes");
    assert_eq!(
        value["backend_plan"]["bias_field_samples"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        value["backend_plan"]["bias_field_samples"][0]["sample_index"],
        0
    );
    assert_eq!(
        value["backend_plan"]["bias_field_samples"][1]["field_a_per_m"],
        serde_json::json!([25000.0, 0.0, 0.0])
    );
    assert_eq!(
        value["provenance"]["fem_eigen_execution_resolution"]["resolved_device"],
        "cpu"
    );
}

#[test]
fn fem_eigen_bias_field_sweep_kittel_metadata_requires_sample_field_mapping() {
    let mut encoded = serde_json::to_value(k0_periodic_airbox_fem_eigen_ir())
        .expect("bounded K0 fixture serializes");
    encoded["materials"][0]["damping"] = serde_json::json!(0.0);
    encoded["study"]["bias_field_sweep"] = serde_json::json!({
        "samples_a_per_m": [
            [15915.494309189535, 0.0, 0.0],
            [39788.735772973836, 0.0, 0.0],
            [79577.47154594767, 0.0, 0.0]
        ],
        "equilibrium_policy": "continuation",
        "ordering": "declared",
        "continuation_seed": "previous_accepted_equilibrium"
    });

    let mut field_mismatch = encoded.clone();
    field_mismatch["problem_meta"]["runtime_metadata"]["k0_kittel_validation"]["samples"][1]
        ["bias_field"] = serde_json::json!([41_000.0, 0.0, 0.0]);
    let ir: ProblemIR = serde_json::from_value(field_mismatch).unwrap();
    let error = plan(&ir).expect_err("mismatched oracle field must fail closed");
    assert!(error
        .reasons
        .iter()
        .any(|reason| { reason.contains("eigenmodes.bias_field_sweep_kittel_field_mismatch") }));

    let mut index_mismatch = encoded;
    index_mismatch["problem_meta"]["runtime_metadata"]["k0_kittel_validation"]["samples"][2]
        ["sample_index"] = serde_json::json!(7);
    let ir: ProblemIR = serde_json::from_value(index_mismatch).unwrap();
    let error = plan(&ir).expect_err("mismatched oracle sample index must fail closed");
    assert!(error.reasons.iter().any(|reason| {
        reason.contains("eigenmodes.bias_field_sweep_kittel_sample_index_mismatch")
    }));
}

#[test]
fn fem_eigen_bias_field_sweep_rejects_relax_each_previous_seed() {
    let mut encoded = serde_json::to_value(k0_periodic_airbox_fem_eigen_ir())
        .expect("bounded K0 fixture serializes");
    encoded["materials"][0]["damping"] = serde_json::json!(0.0);
    encoded["problem_meta"]["runtime_metadata"]
        .as_object_mut()
        .expect("fixture runtime metadata should be an object")
        .remove("k0_kittel_validation");
    encoded["study"]["bias_field_sweep"] = serde_json::json!({
        "samples_a_per_m": [[12500.0, 0.0, 0.0]],
        "equilibrium_policy": "relax_each",
        "ordering": "declared",
        "continuation_seed": "previous_accepted_equilibrium"
    });
    let ir: ProblemIR = serde_json::from_value(encoded).unwrap();
    let error = plan(&ir).expect_err("relax_each must not ignore continuation seed");
    assert!(error.reasons.iter().any(|reason| {
        reason.contains("eigenmodes.bias_field_sweep_relax_each_requires_initial_state_seed")
    }));
}


fn fdm_bloch_slab_problem() -> ProblemIR {
    let mut encoded = serde_json::to_value(ProblemIR::bootstrap_example()).unwrap();
    encoded["backend_policy"]["discretization_hints"]["fdm"]["cell"] =
        serde_json::json!([200e-9, 20e-9, 2e-9]);
    encoded["backend_policy"]["discretization_hints"]["fdm"]["default_cell"] =
        serde_json::json!([200e-9, 20e-9, 2e-9]);
    encoded["problem_meta"]["runtime_metadata"]["runtime_selection"] =
        serde_json::json!({"device": "cpu", "precision": "double"});
    encoded["pbc"] = serde_json::json!({
        "axes": ["periodic", "periodic", "open"],
        "demag": "open"
    });
    encoded["energy_terms"] = serde_json::json!([
        {"kind": "exchange"},
        {"kind": "demag"},
        {"kind": "zeeman", "B": [0.0, 0.0, 2.0]}
    ]);
    encoded["study"] = serde_json::json!({
        "kind": "eigenmodes",
        "dynamics": {"kind": "llg", "gyromagnetic_ratio": 221100.0, "integrator": "heun"},
        "operator": {"kind": "full_2x2", "include_demag": true},
        "count": 2,
        "target": {"kind": "lowest"},
        "equilibrium": {"kind": "provided"},
        "k_sampling": {"kind": "single", "k_vector": [-1e7,0.0,0.0]},
        "normalization": "unit_l2",
        "damping_policy": "ignore",
        "spin_wave_bc": "floquet",
        "magnetostatic_bc": "open",
        "sampling": {"outputs": [{"kind": "eigen_spectrum", "quantity": "eigenfrequency", "scope": "per_sample"}]}
    });
    serde_json::from_value(encoded).expect("FDM Bloch slab input round-trips through canonical IR")
}

#[test]
fn fdm_bloch_slab_plans_signed_magnetic_spectrum_and_rejects_gpu_or_kz() {
    let problem = fdm_bloch_slab_problem();
    let planned = plan(&problem).expect("bounded signed Bloch slab must plan");
    let BackendPlanIR::FdmEigen(eigen) = planned.backend_plan else {
        panic!("expected an FDM magnetic spectrum");
    };
    assert_eq!(eigen.fdm_base.grid.cells, [1, 1, 3]);
    assert!(eigen.elastodynamics.is_none());
    assert!(eigen.fdm_base.enable_demag);
    assert!(eigen.fdm_base.fft.is_none());
    assert_eq!(
        eigen.k_sampling,
        Some(fullmag_ir::KSamplingIR::Single {
            k_vector: [-1e7, 0.0, 0.0]
        })
    );

    let mut gpu = problem.clone();
    gpu.problem_meta.runtime_metadata.insert(
        "runtime_selection".into(),
        serde_json::json!({"device": "gpu", "precision": "double"}),
    );
    let error = plan(&gpu).expect_err("explicit GPU must not route to the CPU slab solver");
    assert!(error
        .reasons
        .iter()
        .any(|reason| reason.contains("fallback=none")));

    let mut invalid_sector = problem;
    let StudyIR::Eigenmodes { k_sampling, .. } = &mut invalid_sector.study else {
        unreachable!();
    };
    *k_sampling = Some(fullmag_ir::KSamplingIR::Single {
        k_vector: [-1e7, 0.0, 1.0],
    });
    let error = plan(&invalid_sector).expect_err("open vertical axis must reject kz");
    assert!(error
        .reasons
        .iter()
        .any(|reason| reason.contains("in-plane")));
}

#[test]
fn fdm_bloch_slab_rejects_material_owned_dmi_and_anisotropy() {
    let mut dmi = fdm_bloch_slab_problem();
    dmi.materials[0].interfacial_dmi = Some(1.0e-3);
    let error = plan(&dmi).expect_err("material-owned DMI cannot be ignored");
    assert!(error.reasons.iter().any(|reason| {
        reason.contains("Dzyaloshinskii–Moriya") && reason.contains("fallback=none")
    }));

    let mut anisotropy = fdm_bloch_slab_problem();
    anisotropy.materials[0].cubic_anisotropy_kc2 = Some(1.0e4);
    let error = plan(&anisotropy).expect_err("second-order cubic anisotropy cannot be ignored");
    assert!(error.reasons.iter().any(|reason| {
        reason.contains("material anisotropy") && reason.contains("fallback=none")
    }));
}

#[test]
fn bdmm_plans_signed_stripe_basis_and_rejects_unsupported_requests() {
    let mut problem = fdm_bloch_slab_problem();
    let hints = problem.backend_policy.discretization_hints.as_mut().unwrap().fdm.as_mut().unwrap();
    hints.cell = [25e-9, 20e-9, 2e-9];
    hints.default_cell = Some(hints.cell);
    let StudyIR::Eigenmodes { operator, target, k_sampling, sampling, .. } = &mut problem.study else {
        unreachable!();
    };
    operator.kind = EigenOperatorIR::Bdmm(BlochBasisIR {
        harmonics: Some(1),
        thickness_modes: Some(2),
    });
    *target = EigenTargetIR::Nearest { frequency_hz: 0.0 };
    *k_sampling = Some(KSamplingIR::Path {
        points: vec![
            KPointIR { label: None, k_vector: [-1e7, 0.0, 0.0] },
            KPointIR { label: None, k_vector: [1e7, 0.0, 0.0] },
        ],
        samples_per_segment: vec![4],
        closed: false,
    });
    sampling.outputs.push(OutputIR::DispersionCurve {
        name: "stripe".into(),
        include_branch_table: true,
    });
    let planned = plan(&problem).expect("signed BDMM stripe should plan");
    let BackendPlanIR::FdmEigen(eigen) = planned.backend_plan else {
        panic!("expected an FDM eigen plan");
    };
    assert_eq!(eigen.fdm_base.grid.cells, [8, 1, 3]);
    assert_eq!(eigen.validate_bdmm(), Ok(()));

    let mut gpu = problem.clone();
    gpu.problem_meta.runtime_metadata.insert(
        "runtime_selection".into(), serde_json::json!({"device": "gpu"}),
    );
    assert!(plan(&gpu).is_err());
    let StudyIR::Eigenmodes { operator, .. } = &mut problem.study else { unreachable!() };
    operator.kind = EigenOperatorIR::Bdmm(BlochBasisIR {
        harmonics: Some(4),
        thickness_modes: None,
    });
    assert!(plan(&problem).is_err());
}

#[test]
fn bdmm_preserves_direct_material_fields() {
    let mut problem = fdm_bloch_slab_problem();
    let StudyIR::Eigenmodes { operator, .. } = &mut problem.study else { unreachable!() };
    operator.kind = EigenOperatorIR::Bdmm(BlochBasisIR::default());
    problem.materials[0].ms_field = Some(vec![790e3, 800e3, 810e3]);
    problem.materials[0].a_field = Some(vec![12e-12, 13e-12, 14e-12]);
    let BackendPlanIR::FdmEigen(eigen) = plan(&problem).expect("direct cell fields should plan").backend_plan else {
        panic!("expected an FDM eigen plan");
    };
    assert_eq!(eigen.fdm_base.material.ms_field, problem.materials[0].ms_field);
    assert_eq!(eigen.fdm_base.material.a_field, problem.materials[0].a_field);
    assert_eq!(eigen.validate_bdmm(), Ok(()));
}

#[test]
fn bdmm_resolves_complete_iec_surfaces_and_decouples_unlinked_objects() {
    let mut problem = stacked_two_body_multilayer_problem();
    let GeometryEntryIR::Translate { by, .. } = &mut problem.geometry.entries[1] else {
        unreachable!();
    };
    by[2] = 2e-9;
    let hints = problem.backend_policy.discretization_hints.as_mut().unwrap().fdm.as_mut().unwrap();
    hints.cell = [5e-9, 20e-9, 2e-9];
    hints.default_cell = Some(hints.cell);
    problem.problem_meta.runtime_metadata.insert(
        "runtime_selection".into(), serde_json::json!({"device": "cpu"}),
    );
    problem.pbc = fdm_bloch_slab_problem().pbc;
    problem.study = fdm_bloch_slab_problem().study;
    let StudyIR::Eigenmodes { operator, .. } = &mut problem.study else { unreachable!() };
    operator.kind = EigenOperatorIR::Bdmm(BlochBasisIR::default());
    problem.mtj_schema_version = Some("1.0.0".into());
    problem.couplings.push(CouplingIR {
        coupling_id: "iec".into(),
        kind: CouplingKindIR::InterlayerExchange,
        source: CouplingEndpointIR::Surface { object: "free".into(), selector: "top".into() },
        target: CouplingEndpointIR::Surface { object: "ref".into(), selector: "bottom".into() },
        enabled: true,
        parameters: CouplingParametersIR::InterlayerExchange { j1: -0.65e-3, j2: Some(-0.05e-3) },
        capability_policy: CouplingCapabilityPolicyIR::RequireRuntime,
    });
    let BackendPlanIR::FdmEigen(eigen) = plan(&problem).expect("touching IEC layers should plan").backend_plan else {
        panic!("expected an FDM eigen plan");
    };
    assert_eq!(eigen.fdm_base.grid.cells, [8, 1, 2]);
    assert_eq!(eigen.bdmm_interfaces, vec![BdmmInterfaceIR {
        lower: 0, upper: 1, j1: -0.65e-3, j2: -0.05e-3,
    }]);
    problem.couplings.clear();
    let BackendPlanIR::FdmEigen(eigen) = plan(&problem).expect("unlinked layers should plan").backend_plan else {
        panic!("expected an FDM eigen plan");
    };
    assert_eq!(eigen.bdmm_interfaces, vec![BdmmInterfaceIR {
        lower: 0, upper: 1, j1: 0.0, j2: 0.0,
    }]);
}

#[test]
fn fdm_eigenmodes_remain_explicitly_not_executable() {
    let mut encoded = serde_json::to_value(k0_periodic_airbox_fem_eigen_ir()).unwrap();
    encoded["materials"][0]["damping"] = serde_json::json!(0.0);
    encoded["study"]["bias_field_sweep"] = serde_json::json!({
        "samples_a_per_m": [[12500.0, 0.0, 0.0]],
        "equilibrium_policy": "relax_each",
        "ordering": "declared",
        "continuation_seed": "initial_state"
    });
    let mut ir: ProblemIR = serde_json::from_value(encoded).unwrap();
    ir.backend_policy.requested_backend = fullmag_ir::BackendTarget::Fdm;

    let error = plan(&ir).expect_err("FDM bias-field sweep must fail closed");
    assert!(error.reasons.iter().any(|reason| {
        reason == "eigenmodes.bias_field_sweep_requires_fem_backend; fallback=none"
    }));
}

#[test]
fn fem_eigen_bias_field_samples_bind_cpu_and_gpu_execution() {
    for device in ["cpu", "gpu"] {
        let mut encoded = serde_json::to_value(k0_periodic_airbox_fem_eigen_ir()).unwrap();
        encoded["materials"][0]["damping"] = serde_json::json!(0.0);
        encoded["problem_meta"]["runtime_metadata"]
            .as_object_mut()
            .expect("fixture runtime metadata should be an object")
            .remove("k0_kittel_validation");
        encoded["study"]["bias_field_sweep"] = serde_json::json!({
            "samples_a_per_m": [[12500.0, 0.0, 0.0], [25000.0, 0.0, 0.0]],
            "equilibrium_policy": "relax_each",
            "ordering": "declared",
            "continuation_seed": "initial_state"
        });
        let mut ir: ProblemIR = serde_json::from_value(encoded).unwrap();
        ir.problem_meta.runtime_metadata.insert(
            "runtime_selection".to_string(),
            serde_json::json!({"device": device, "precision": "double"}),
        );
        let value = serde_json::to_value(plan(&ir).unwrap()).unwrap();
        for sample in value["backend_plan"]["bias_field_samples"]
            .as_array()
            .unwrap()
        {
            assert_eq!(sample["execution"]["requested_device"], device);
            assert_eq!(sample["execution"]["resolved_device"], device);
            assert_eq!(sample["execution"]["requested_precision"], "double");
            assert_eq!(sample["execution"]["resolved_precision"], "double");
        }
    }
}

fn planned_k0_eigen_execution_resolution(
    requested_device: &str,
    runtime_override: Option<&str>,
) -> serde_json::Value {
    let mut ir = k0_periodic_airbox_fem_eigen_ir();
    ir.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({"device": requested_device, "precision": "double"}),
    );
    if let Some(device) = runtime_override {
        ir.problem_meta.runtime_metadata.insert(
            "runtime_device_override".to_string(),
            serde_json::json!({"device": device, "source": "managed_launcher"}),
        );
    }
    let planned = plan(&ir).expect("bounded K0 periodic-airbox execution must plan");
    serde_json::to_value(
        planned
            .provenance
            .fem_eigen_execution_resolution
            .expect("bounded K0 plan must publish typed execution resolution"),
    )
    .expect("FEM eigen execution resolution must serialize")
}

#[test]
fn fem_eigen_k0_execution_resolution_selects_exact_cpu_and_gpu_engines() {
    for (device, engine, reason) in [
        (
            "cpu",
            "k0_poisson_airbox_cpu_schur_slepc",
            "fem_eigen.k0_periodic_airbox.explicit_cpu",
        ),
        (
            "gpu",
            "gpu_modal_device_krylov",
            "fem_eigen.k0_periodic_airbox.explicit_gpu",
        ),
    ] {
        let resolution = planned_k0_eigen_execution_resolution(device, None);
        assert_eq!(resolution["requested_device"], device);
        assert_eq!(resolution["resolved_device"], device);
        assert_eq!(resolution["requested_precision"], "double");
        assert_eq!(resolution["resolved_precision"], "double");
        assert_eq!(resolution["requested_engine"], "auto");
        assert_eq!(resolution["resolved_engine"], engine);
        assert_eq!(resolution["fallback_used"], false);
        assert!(resolution.get("fallback_reason").is_none());
        assert_eq!(resolution["selection_reason"], reason);
    }
}

#[test]
fn fem_eigen_k0_kittel_validation_resolves_execution_when_study_bc_is_open() {
    let mut ir = k0_periodic_airbox_fem_eigen_ir();
    let fullmag_ir::StudyIR::Eigenmodes {
        magnetostatic_bc, ..
    } = &mut ir.study
    else {
        unreachable!("fixture must remain an eigenmode study")
    };
    *magnetostatic_bc = fullmag_ir::MagnetostaticBoundaryConditionIR::Open;

    let planned = plan(&ir)
        .expect("K0-3 validation metadata must bind the periodic-airbox execution contract");
    let resolution = serde_json::to_value(
        planned
            .provenance
            .fem_eigen_execution_resolution
            .expect("K0-3 validation must publish typed execution resolution"),
    )
    .expect("K0-3 execution resolution must serialize");

    assert_eq!(resolution["requested_device"], "auto");
    assert_eq!(resolution["resolved_device"], "cpu");
    assert_eq!(
        resolution["resolved_engine"],
        "k0_poisson_airbox_cpu_schur_slepc"
    );
    assert_eq!(
        resolution["selection_reason"],
        "fem_eigen.k0_periodic_airbox.auto_default_cpu"
    );
}

#[test]
fn fem_eigen_k0_auto_uses_managed_runtime_selection_without_marking_fallback() {
    for (device, engine, reason) in [
        (
            "cpu",
            "k0_poisson_airbox_cpu_schur_slepc",
            "fem_eigen.k0_periodic_airbox.auto_runtime_cpu",
        ),
        (
            "gpu",
            "gpu_modal_device_krylov",
            "fem_eigen.k0_periodic_airbox.auto_runtime_gpu",
        ),
    ] {
        let resolution = planned_k0_eigen_execution_resolution("auto", Some(device));
        assert_eq!(resolution["requested_device"], "auto");
        assert_eq!(resolution["resolved_device"], device);
        assert_eq!(resolution["resolved_engine"], engine);
        assert_eq!(resolution["fallback_used"], false);
        assert!(resolution.get("fallback_reason").is_none());
        assert_eq!(resolution["selection_reason"], reason);
    }
}

#[test]
fn fem_eigen_k0_auto_records_identical_physics_cpu_fallback() {
    let mut ir = k0_periodic_airbox_fem_eigen_ir();
    ir.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({"device": "auto", "precision": "double"}),
    );
    ir.problem_meta.runtime_metadata.insert(
        "runtime_device_override".to_string(),
        serde_json::json!({
            "device": "cpu",
            "source": "managed_launcher",
            "fallback_reason": "gpu_modal_device_krylov_unavailable",
        }),
    );

    let planned = plan(&ir)
        .expect("auto may fall back to the CPU engine only for the identical K0 physical contract");
    let resolution = serde_json::to_value(
        planned
            .provenance
            .fem_eigen_execution_resolution
            .expect("K0 fallback must publish typed execution resolution"),
    )
    .expect("K0 fallback resolution must serialize");

    assert_eq!(resolution["requested_device"], "auto");
    assert_eq!(resolution["resolved_device"], "cpu");
    assert_eq!(
        resolution["resolved_engine"],
        "k0_poisson_airbox_cpu_schur_slepc"
    );
    assert_eq!(resolution["fallback_used"], true);
    assert_eq!(
        resolution["fallback_reason"],
        "gpu_modal_device_krylov_unavailable"
    );
    assert_eq!(
        resolution["selection_reason"],
        "fem_eigen.k0_periodic_airbox.auto_gpu_unavailable_cpu_fallback"
    );
}

#[test]
fn fem_eigen_k0_strict_gpu_ignores_conflicting_cpu_override_without_fallback() {
    let mut ir = k0_periodic_airbox_fem_eigen_ir();
    ir.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({"device": "gpu", "precision": "double"}),
    );
    ir.problem_meta.runtime_metadata.insert(
        "runtime_device_override".to_string(),
        serde_json::json!({
            "device": "cpu",
            "source": "managed_launcher",
            "fallback_reason": "gpu_modal_device_krylov_unavailable",
        }),
    );
    let planned = plan(&ir).expect("strict GPU intent must ignore CPU fallback metadata");
    let resolution = serde_json::to_value(
        planned
            .provenance
            .fem_eigen_execution_resolution
            .expect("strict GPU K0 plan must publish execution resolution"),
    )
    .expect("strict GPU K0 resolution must serialize");
    assert_eq!(resolution["requested_device"], "gpu");
    assert_eq!(resolution["resolved_device"], "gpu");
    assert_eq!(resolution["resolved_engine"], "gpu_modal_device_krylov");
    assert_eq!(resolution["fallback_used"], false);
    assert!(resolution.get("fallback_reason").is_none());
}

#[test]
fn fem_eigen_k0_auto_without_runtime_override_resolves_deterministically_to_cpu() {
    let resolution = planned_k0_eigen_execution_resolution("auto", None);
    assert_eq!(resolution["requested_device"], "auto");
    assert_eq!(resolution["resolved_device"], "cpu");
    assert_eq!(
        resolution["resolved_engine"],
        "k0_poisson_airbox_cpu_schur_slepc"
    );
    assert_eq!(
        resolution["selection_reason"],
        "fem_eigen.k0_periodic_airbox.auto_default_cpu"
    );
    assert_eq!(resolution["fallback_used"], false);
}

#[test]
fn fem_eigen_k0_rejects_non_strict_execution_without_fallback() {
    let mut ir = k0_periodic_airbox_fem_eigen_ir();
    ir.validation_profile.execution_mode = fullmag_ir::ExecutionMode::Extended;
    let error = plan(&ir).expect_err("bounded K0 production engines require strict mode");
    assert!(error.reasons.iter().any(|reason| {
        reason.contains("fem_eigen.k0_periodic_airbox_requires_strict_execution_mode")
            && reason.contains("fallback=none")
    }));
}

#[test]
fn fem_eigen_k0_rejects_illegal_precision_and_nonzero_k_before_engine_resolution() {
    let mut single = k0_periodic_airbox_fem_eigen_ir();
    single.backend_policy.execution_precision = ExecutionPrecision::Single;
    let single_error = plan(&single).expect_err("K0 periodic-airbox single precision is illegal");
    assert!(single_error.reasons.iter().any(|reason| {
        reason.contains("eigenmodes.k0_periodic_airbox_requires_double_precision")
    }));

    let mut nonzero_k = k0_periodic_airbox_fem_eigen_ir();
    let fullmag_ir::StudyIR::Eigenmodes { k_sampling, .. } = &mut nonzero_k.study else {
        unreachable!("fixture must remain an eigenmode study")
    };
    *k_sampling = Some(fullmag_ir::KSamplingIR::Single {
        k_vector: [1.0, 0.0, 0.0],
    });
    let k_error = plan(&nonzero_k).expect_err("K0 engine must reject nonzero-k intent");
    assert!(k_error
        .reasons
        .iter()
        .any(|reason| reason.contains("eigenmodes.k0_periodic_airbox_requires_exact_zero_k")));
}

#[test]
fn fem_eigen_k0_plan_deserializes_without_optional_execution_resolution() {
    let mut ir = k0_periodic_airbox_fem_eigen_ir();
    ir.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({"device": "cpu", "precision": "double"}),
    );
    let planned = plan(&ir).expect("bounded K0 CPU plan must serialize");
    let mut encoded = serde_json::to_value(planned.provenance).expect("plan provenance serializes");
    encoded
        .as_object_mut()
        .expect("plan provenance serializes as an object")
        .remove("fem_eigen_execution_resolution");
    let legacy: fullmag_ir::ProvenancePlanIR =
        serde_json::from_value(encoded).expect("legacy plan without provenance deserializes");
    assert!(legacy.fem_eigen_execution_resolution.is_none());
}

#[test]
fn fem_eigen_modal_solver_policy_rejects_unknown_metadata() {
    for (description, policy) in [
        (
            "unknown field alone",
            serde_json::json!({"residual_tolerence": 1.0e-8}),
        ),
        (
            "unknown field alongside a valid field",
            serde_json::json!({
                "residual_tolerence": 1.0e-8,
                "max_outer_iterations": 12,
            }),
        ),
    ] {
        let mut ir = k0_periodic_airbox_fem_eigen_ir();
        ir.problem_meta
            .runtime_metadata
            .insert("modal_solver_policy".to_string(), policy);
        let error = plan(&ir).expect_err(&format!(
            "planner must reject modal solver policy with {description}"
        ));
        assert!(
            error
                .reasons
                .iter()
                .any(|reason| reason.contains("modal_solver_policy")),
            "unexpected error for {description}: {error:?}"
        );
    }
}

#[test]
fn fem_eigen_modal_solver_policy_absence_and_empty_metadata_keep_native_defaults() {
    for policy in [
        None,
        Some(serde_json::json!({})),
        Some(serde_json::json!({
            "residual_tolerance": null,
            "max_outer_iterations": null,
            "max_linear_iterations": null,
        })),
    ] {
        let mut ir = k0_periodic_airbox_fem_eigen_ir();
        if let Some(policy) = policy {
            ir.problem_meta
                .runtime_metadata
                .insert("modal_solver_policy".to_string(), policy);
        }
        let planned = plan(&ir).expect("absent/empty modal policy leaves native defaults selected");
        let BackendPlanIR::FemEigen(fem) = planned.backend_plan else {
            panic!("expected FEM eigen plan")
        };
        assert!(fem.solver_policy.is_none());
    }
}

#[test]
fn fem_eigen_modal_solver_policy_rejects_each_control_on_reference_solver_families() {
    let window = || fullmag_ir::EigenTargetIR::FrequencyWindow {
        frequency_min_hz: 100.0e6,
        frequency_max_hz: 25.0e9,
    };
    let variants = [
        (
            "full2x2 lowest",
            fullmag_ir::EigenOperatorIR::Full2x2,
            fullmag_ir::EigenTargetIR::Lowest,
            fullmag_ir::EigenDampingPolicyIR::Ignore,
        ),
        (
            "projected scalar",
            fullmag_ir::EigenOperatorIR::LinearizedLlg,
            window(),
            fullmag_ir::EigenDampingPolicyIR::Ignore,
        ),
        (
            "damping included",
            fullmag_ir::EigenOperatorIR::Full2x2,
            window(),
            fullmag_ir::EigenDampingPolicyIR::Include,
        ),
    ];
    let controls = [
        serde_json::json!({"residual_tolerance": 1.0e-8}),
        serde_json::json!({"max_outer_iterations": 24}),
        serde_json::json!({"max_linear_iterations": 96}),
    ];

    for (variant, operator, target, damping_policy) in variants {
        for control in &controls {
            let mut ir =
                free_gamma_modal_policy_fixture(operator.clone(), target.clone(), damping_policy);
            ir.problem_meta
                .runtime_metadata
                .insert("modal_solver_policy".to_string(), (*control).clone());

            let error = plan(&ir).expect_err(&format!(
                "reference {variant} must reject explicit modal controls"
            ));
            assert!(
                error.reasons.iter().any(|reason| {
                    reason.contains("runtime_metadata.modal_solver_policy requires a structurally selected native PETSc/SLEPc FEM modal path")
                }),
                "unexpected reference-policy error for {variant}: {error:?}"
            );
            assert_eq!(
                ir.problem_meta.runtime_metadata["modal_solver_policy"], *control,
                "planning refusal must preserve the authored policy"
            );
        }
    }
}

#[test]
fn fem_eigen_modal_solver_policy_keeps_empty_reference_and_native_lane_compatibility() {
    for policy in [
        None,
        Some(serde_json::json!({})),
        Some(serde_json::json!({
            "residual_tolerance": null,
            "max_outer_iterations": null,
            "max_linear_iterations": null,
        })),
    ] {
        let mut ir = free_gamma_modal_policy_fixture(
            fullmag_ir::EigenOperatorIR::Full2x2,
            fullmag_ir::EigenTargetIR::Lowest,
            fullmag_ir::EigenDampingPolicyIR::Ignore,
        );
        if let Some(policy) = policy {
            ir.problem_meta
                .runtime_metadata
                .insert("modal_solver_policy".to_string(), policy);
        }
        let planned = plan(&ir).expect("empty policy keeps reference defaults");
        let BackendPlanIR::FemEigen(fem) = planned.backend_plan else {
            panic!("expected FEM eigen plan");
        };
        assert!(fem.solver_policy.is_none());
    }

    let mut cpu = free_gamma_modal_policy_fixture(
        fullmag_ir::EigenOperatorIR::Full2x2,
        fullmag_ir::EigenTargetIR::FrequencyWindow {
            frequency_min_hz: 100.0e6,
            frequency_max_hz: 25.0e9,
        },
        fullmag_ir::EigenDampingPolicyIR::Ignore,
    );
    cpu.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({"device": "cpu", "precision": "double"}),
    );
    cpu.problem_meta.runtime_metadata.insert(
        "modal_solver_policy".to_string(),
        serde_json::json!({"max_linear_iterations": 96}),
    );
    let cpu_plan = plan(&cpu).expect("Free Gamma native CPU window supports a partial policy");
    assert!(
        cpu_plan.provenance.fem_eigen_execution_resolution.is_none(),
        "Free Gamma FrequencyWindow is structurally native even without an execution-resolution object"
    );
    let BackendPlanIR::FemEigen(cpu_fem) = cpu_plan.backend_plan else {
        panic!("expected FEM eigen plan");
    };
    assert_eq!(
        cpu_fem
            .solver_policy
            .as_ref()
            .and_then(|policy| policy.max_linear_iterations),
        Some(96)
    );

    let mut gpu = k0_periodic_airbox_fem_eigen_ir();
    gpu.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({"device": "gpu", "precision": "double"}),
    );
    gpu.problem_meta.runtime_metadata.insert(
        "modal_solver_policy".to_string(),
        serde_json::json!({"residual_tolerance": 1.0e-8}),
    );
    let gpu_plan = plan(&gpu).expect("native GPU shared-domain Krylov supports partial policy");
    assert_eq!(
        gpu_plan
            .provenance
            .fem_eigen_execution_resolution
            .as_ref()
            .map(|resolution| resolution.resolved_engine),
        Some(fullmag_ir::FemEigenEngineIR::GpuModalDeviceKrylov)
    );
    let BackendPlanIR::FemEigen(gpu_fem) = gpu_plan.backend_plan else {
        panic!("expected FEM eigen plan");
    };
    assert_eq!(
        gpu_fem
            .solver_policy
            .as_ref()
            .and_then(|policy| policy.residual_tolerance),
        Some(1.0e-8)
    );

    let mut forced_gpu_reference = free_gamma_modal_policy_fixture(
        fullmag_ir::EigenOperatorIR::Full2x2,
        fullmag_ir::EigenTargetIR::FrequencyWindow {
            frequency_min_hz: 100.0e6,
            frequency_max_hz: 25.0e9,
        },
        fullmag_ir::EigenDampingPolicyIR::Ignore,
    );
    forced_gpu_reference.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({"device": "gpu", "precision": "double"}),
    );
    forced_gpu_reference.problem_meta.runtime_metadata.insert(
        "modal_solver_policy".to_string(),
        serde_json::json!({"max_outer_iterations": 24}),
    );
    let error = plan(&forced_gpu_reference)
        .expect_err("CPU native support must not become a forced-GPU fallback");
    assert!(error.reasons.iter().any(|reason| {
        reason.contains("modal_solver_policy requires a structurally selected native PETSc/SLEPc")
    }));
    assert_eq!(
        forced_gpu_reference.problem_meta.runtime_metadata["runtime_selection"]["device"], "gpu",
        "the planner must preserve forced GPU intent"
    );
}

#[test]
fn fem_eigen_modal_solver_policy_preserves_partial_values_through_planning() {
    let mut ir = k0_periodic_airbox_fem_eigen_ir();
    ir.problem_meta.runtime_metadata.insert(
        "modal_solver_policy".to_string(),
        serde_json::json!({
            "residual_tolerance": 1.0e-8,
            "max_outer_iterations": 24,
        }),
    );

    let planned = plan(&ir).expect("valid partial modal solver policy should plan");
    let BackendPlanIR::FemEigen(fem) = &planned.backend_plan else {
        panic!("expected FEM eigen plan")
    };
    let policy = fem
        .solver_policy
        .as_ref()
        .expect("explicit partial policy must be carried into the plan");
    assert_eq!(policy.residual_tolerance, Some(1.0e-8));
    assert_eq!(policy.max_outer_iterations, Some(24));
    assert_eq!(policy.max_linear_iterations, None);

    let encoded = serde_json::to_value(&planned).expect("planned execution serializes");
    let decoded: fullmag_ir::ExecutionPlanIR =
        serde_json::from_value(encoded).expect("planned execution round-trips");
    let BackendPlanIR::FemEigen(fem) = decoded.backend_plan else {
        panic!("round-tripped plan must remain FEM eigen")
    };
    assert_eq!(fem.solver_policy.as_ref(), Some(policy));
}

#[test]
fn fem_eigen_branch_selectors_require_path_sampling() {
    for k_sampling in [
        None,
        Some(fullmag_ir::KSamplingIR::Single {
            k_vector: [0.0, 0.0, 0.0],
        }),
    ] {
        let mut ir = branch_selector_fem_eigen_ir(k_sampling);
        set_eigen_mode_outputs(&mut ir, vec![eigen_mode_output(Vec::new(), vec![0])]);
        let error = plan(&ir).expect_err("branch selection requires a multi-k path");
        assert_eq!(
            error.reasons.len(),
            1,
            "unexpected planner errors: {error:?}"
        );
        assert!(error.reasons[0].contains("branch tracking requires k_sampling=Path"));
    }

    let mut mixed_single = branch_selector_fem_eigen_ir(Some(fullmag_ir::KSamplingIR::Single {
        k_vector: [0.0, 0.0, 0.0],
    }));
    set_eigen_mode_outputs(&mut mixed_single, vec![eigen_mode_output(vec![0], vec![0])]);
    let error = plan(&mixed_single)
        .expect_err("mixed raw-index and branch selection must reject ignored branches");
    assert!(error
        .reasons
        .iter()
        .any(|reason| reason.contains("branch tracking requires k_sampling=Path")));
}

#[test]
fn fem_eigen_raw_mode_indices_remain_valid_without_path_sampling() {
    for k_sampling in [
        None,
        Some(fullmag_ir::KSamplingIR::Single {
            k_vector: [0.0, 0.0, 0.0],
        }),
    ] {
        let mut ir = branch_selector_fem_eigen_ir(k_sampling);
        set_eigen_mode_outputs(&mut ir, vec![eigen_mode_output(vec![0], Vec::new())]);
        let planned = plan(&ir).expect("raw mode indices remain valid for single-k studies");
        assert!(matches!(planned.backend_plan, BackendPlanIR::FemEigen(_)));
    }
}

#[test]
fn fem_eigen_branch_only_and_mixed_selectors_remain_valid_for_paths() {
    let path = fullmag_ir::KSamplingIR::Path {
        points: vec![
            fullmag_ir::KPointIR {
                label: Some("Gamma".to_string()),
                k_vector: [0.0, 0.0, 0.0],
            },
            fullmag_ir::KPointIR {
                label: Some("X".to_string()),
                k_vector: [1.0e7, 0.0, 0.0],
            },
        ],
        samples_per_segment: vec![2],
        closed: false,
    };

    for output in [
        eigen_mode_output(Vec::new(), vec![0]),
        eigen_mode_output(vec![0], vec![0]),
    ] {
        let mut ir = branch_selector_fem_eigen_ir(Some(path.clone()));
        set_eigen_mode_outputs(&mut ir, vec![output]);
        let planned = plan(&ir).expect("branch selectors remain valid for path sampling");
        let BackendPlanIR::FemEigen(fem) = planned.backend_plan else {
            panic!("expected FEM eigen plan")
        };
        assert!(matches!(
            fem.k_sampling,
            Some(fullmag_ir::KSamplingIR::Path { .. })
        ));
    }
}

#[test]
fn object_object_exchange_without_coupling_defaults_none() {
    let ir = stacked_two_body_multilayer_problem();
    assert!(
        ir.couplings.is_empty(),
        "separate objects must not synthesize authored coupling intent"
    );

    let planned = plan(&ir).expect("stacked two-body problem should lower");
    let BackendPlanIR::FdmMultilayer(multilayer) = planned.backend_plan else {
        panic!("expected FDM multilayer plan");
    };
    assert!(multilayer.enable_exchange);
    assert_eq!(multilayer.layers.len(), 2);
    assert_eq!(multilayer.layers[0].material.name, "Py");
    assert_eq!(multilayer.layers[1].material.name, "Py");

    let serialized =
        serde_json::to_value(&multilayer).expect("FdmMultilayerPlanIR should serialize");
    assert!(
        serialized.get("inter_region_exchange").is_none(),
        "object-object exchange must remain a free surface unless a coupling is explicit"
    );
    assert!(
        serialized.get("couplings").is_none(),
        "planner must not synthesize hidden object-object couplings"
    );
    assert!(serialized.get("rkky").is_none());
    assert!(serialized.get("interlayer_exchange").is_none());
}

#[test]
fn fem_eigen_shared_domain_region_samples_equilibrium_once_per_object() {
    let mut ir = fem_minimal_test_ir();
    ir.magnets[0].initial_magnetization = Some(InitialMagnetizationIR::RandomSeeded { seed: 17 });
    ir.geometry_assets = Some(fullmag_ir::GeometryAssetsIR {
        fdm_grid_assets: vec![],
        fem_mesh_assets: vec![],
        fem_domain_mesh_asset: Some(fullmag_ir::FemDomainMeshAssetIR {
            mesh_source: None,
            mesh: Some(fullmag_ir::MeshIR {
                mesh_name: "strip_with_region".to_string(),
                nodes: vec![
                    [0.0, 0.0, 0.0],
                    [1.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0],
                    [0.0, 0.0, 1.0],
                    [1.0, 1.0, 1.0],
                ],
                cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3], [0, 1, 2, 4]]),
                element_markers: vec![1, 2],
                facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![[0, 1, 3], [1, 2, 4]]),
                boundary_markers: vec![10, 10],
                periodic_boundary_pairs: Vec::new(),
                periodic_node_pairs: Vec::new(),
                per_domain_quality: std::collections::HashMap::new(),
            }),
            region_markers: vec![fullmag_ir::FemDomainRegionMarkerIR {
                geometry_name: "strip".to_string(),
                marker: 1,
            }],
            object_region_markers: vec![fullmag_ir::FemDomainRegionMarkerIR {
                geometry_name: "strip:refinement".to_string(),
                marker: 2,
            }],
            build_report: None,
        }),
    });
    ir.object_regions.push(fullmag_ir::ObjectRegionIR {
        region_id: "strip:refinement".to_string(),
        owner_object: "strip".to_string(),
        name: "refinement".to_string(),
        shape: fullmag_ir::RegionShapeIR::Box {
            size: [0.5, 0.5, 0.5],
            center: [0.0, 0.0, 0.0],
        },
        frame: fullmag_ir::RegionFrameIR::Object,
        priority: 0,
        enabled: true,
        mesh_policy: None,
        material_overrides: Vec::new(),
        texture_override: None,
        material_transition: None,
        realization_policy: fullmag_ir::RegionRealizationPolicyIR::Conformal,
    });
    ir.study = fullmag_ir::StudyIR::Eigenmodes {
        dynamics: ir.study.dynamics().clone(),
        operator: fullmag_ir::EigenOperatorConfigIR {
            kind: fullmag_ir::EigenOperatorIR::LinearizedLlg,
            include_demag: false,
        },
        count: 3,
        target: fullmag_ir::EigenTargetIR::Lowest,
        equilibrium: fullmag_ir::EquilibriumSourceIR::Provided,
        k_sampling: Some(fullmag_ir::KSamplingIR::Single {
            k_vector: [0.0, 0.0, 0.0],
        }),
        bias_field_sweep: None,
        normalization: fullmag_ir::EigenNormalizationIR::UnitL2,
        damping_policy: fullmag_ir::EigenDampingPolicyIR::Ignore,
        spin_wave_bc: fullmag_ir::SpinWaveBoundaryConditionIR::default(),
        magnetostatic_bc: fullmag_ir::MagnetostaticBoundaryConditionIR::default(),
        sampling: fullmag_ir::SamplingIR {
            table_autosave: None,
            stage_autosave: None,
            outputs: vec![fullmag_ir::OutputIR::EigenSpectrum {
                quantity: "eigenfrequency".to_string(),
                scope: None,
                fourier_projection: None,
            }],
        },
        mode_tracking: None,
        include_mechanics: false,
        equilibrium_mechanics: None,
        mechanical_damping_policy: None,
    };

    let planned = plan(&ir).expect("shared-domain region FEM eigen planning should succeed");
    let BackendPlanIR::FemEigen(fem) = planned.backend_plan else {
        panic!("expected FEM eigen plan");
    };
    let expected = crate::mesh::initial_vectors_for_magnet(
        "strip",
        &fem.mesh.mesh_name,
        ir.magnets[0].initial_magnetization.as_ref(),
        fem.mesh.nodes.len(),
        Some(&fem.mesh.nodes),
        Some(&fem.mesh.nodes),
        None,
        None,
    )
    .expect("whole-object equilibrium should sample");

    assert_eq!(fem.object_segments.len(), 2);
    assert_eq!(fem.object_segments[0].object_id, "strip");
    assert_eq!(fem.object_segments[1].object_id, "strip");
    assert_eq!(fem.equilibrium_magnetization, expected);
}

#[test]
fn fem_eigen_backend_interfacial_dmi_defaults_interface_normal_to_z_in_strict_mode() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fem;
    ir.backend_policy.discretization_hints = Some(fullmag_ir::DiscretizationHintsIR {
        fdm: Some(fullmag_ir::FdmHintsIR {
            cell: [2e-9, 2e-9, 5e-9],
            default_cell: None,
            per_magnet: None,
            demag: None,
            boundary_correction: None,
            boundary_phi_floor: None,
            boundary_delta_min: None,
            projection_policy: None,
        }),
        fem: Some(fullmag_ir::FemHintsIR {
            gpu_bb_preconditioner: None,
            order: 1,
            hmax: 2e-9,
            mesh: Some("meshes/unit_tet.msh".to_string()),
            demag_solver_policy: None,
        }),
        hybrid: None,
    });
    ir.geometry_assets = Some(fullmag_ir::GeometryAssetsIR {
        fdm_grid_assets: vec![],
        fem_mesh_assets: vec![fullmag_ir::FemMeshAssetIR {
            geometry_name: "strip".to_string(),
            mesh_source: Some("meshes/unit_tet.msh".to_string()),
            mesh: Some(fullmag_ir::MeshIR {
                mesh_name: "strip".to_string(),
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
            }),
        }],
        fem_domain_mesh_asset: None,
    });
    ir.energy_terms = vec![
        fullmag_ir::EnergyTermIR::Exchange,
        fullmag_ir::EnergyTermIR::InterfacialDmi {
            d: 3.0e-3,
            interface_normal: None,
            interface_normal_field: None,
        },
    ];
    ir.study = fullmag_ir::StudyIR::Eigenmodes {
        dynamics: ir.study.dynamics().clone(),
        operator: fullmag_ir::EigenOperatorConfigIR {
            kind: fullmag_ir::EigenOperatorIR::LinearizedLlg,
            include_demag: false,
        },
        count: 5,
        target: fullmag_ir::EigenTargetIR::Lowest,
        equilibrium: fullmag_ir::EquilibriumSourceIR::Provided,
        k_sampling: Some(fullmag_ir::KSamplingIR::Single {
            k_vector: [0.0, 0.0, 0.0],
        }),
        bias_field_sweep: None,
        normalization: fullmag_ir::EigenNormalizationIR::UnitL2,
        damping_policy: fullmag_ir::EigenDampingPolicyIR::Ignore,
        spin_wave_bc: fullmag_ir::SpinWaveBoundaryConditionIR::default(),
        magnetostatic_bc: fullmag_ir::MagnetostaticBoundaryConditionIR::default(),
        sampling: fullmag_ir::SamplingIR {
            table_autosave: None,
            stage_autosave: None,
            outputs: vec![fullmag_ir::OutputIR::EigenSpectrum {
                quantity: "eigenfrequency".to_string(),
                scope: None,
                fourier_projection: None,
            }],
        },
        mode_tracking: None,
        include_mechanics: false,
        equilibrium_mechanics: None,
        mechanical_damping_policy: None,
    };

    let plan =
        plan(&ir).expect("strict FEM eigen planning should default missing iDMI normal to +z");
    match plan.backend_plan {
        BackendPlanIR::FemEigen(fem) => {
            assert_eq!(fem.interfacial_dmi, Some(3.0e-3));
            assert_eq!(fem.dmi_interface_normal, Some([0.0, 0.0, 1.0]));
        }
        other => panic!("expected FEM eigen plan, got {other:?}"),
    }
}

#[test]
fn fem_eigen_auto_demag_resolves_to_poisson_robin_on_shared_domain_mesh_with_air() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fem;
    ir.backend_policy.discretization_hints = Some(fullmag_ir::DiscretizationHintsIR {
        fdm: Some(fullmag_ir::FdmHintsIR {
            cell: [2e-9, 2e-9, 5e-9],
            default_cell: None,
            per_magnet: None,
            demag: None,
            boundary_correction: None,
            boundary_phi_floor: None,
            boundary_delta_min: None,
            projection_policy: None,
        }),
        fem: Some(fullmag_ir::FemHintsIR {
            gpu_bb_preconditioner: None,
            order: 1,
            hmax: 2e-9,
            mesh: Some("meshes/unit_tet.msh".to_string()),
            demag_solver_policy: None,
        }),
        hybrid: None,
    });
    ir.geometry_assets = Some(fullmag_ir::GeometryAssetsIR {
        fdm_grid_assets: vec![],
        fem_mesh_assets: vec![],
        fem_domain_mesh_asset: Some(fullmag_ir::FemDomainMeshAssetIR {
            mesh_source: Some("meshes/unit_tet.msh".to_string()),
            mesh: Some(fullmag_ir::MeshIR {
                mesh_name: "strip_air".to_string(),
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
                facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![[0, 1, 2], [4, 5, 6]]),
                boundary_markers: vec![10, 99],
                periodic_boundary_pairs: Vec::new(),
                periodic_node_pairs: Vec::new(),
                per_domain_quality: std::collections::HashMap::new(),
            }),
            region_markers: vec![fullmag_ir::FemDomainRegionMarkerIR {
                geometry_name: "strip".to_string(),
                marker: 1,
            }],
            object_region_markers: Vec::new(),
            build_report: None,
        }),
    });
    if let Some(mesh) = ir
        .geometry_assets
        .as_mut()
        .and_then(|assets| assets.fem_domain_mesh_asset.as_mut())
        .and_then(|asset| asset.mesh.as_mut())
    {
        complete_test_airbox_boundaries(mesh);
    }
    ir.energy_terms = vec![
        fullmag_ir::EnergyTermIR::Exchange,
        fullmag_ir::EnergyTermIR::Demag {
            realization: fullmag_ir::RequestedFemDemagIR::Auto,
        },
    ];
    ir.study = fullmag_ir::StudyIR::Eigenmodes {
        dynamics: ir.study.dynamics().clone(),
        operator: fullmag_ir::EigenOperatorConfigIR {
            kind: fullmag_ir::EigenOperatorIR::LinearizedLlg,
            include_demag: true,
        },
        count: 3,
        target: fullmag_ir::EigenTargetIR::Lowest,
        equilibrium: fullmag_ir::EquilibriumSourceIR::Provided,
        k_sampling: None,
        bias_field_sweep: None,
        normalization: fullmag_ir::EigenNormalizationIR::UnitL2,
        damping_policy: fullmag_ir::EigenDampingPolicyIR::Ignore,
        spin_wave_bc: fullmag_ir::SpinWaveBoundaryConditionIR::default(),
        magnetostatic_bc: fullmag_ir::MagnetostaticBoundaryConditionIR::default(),
        sampling: fullmag_ir::SamplingIR {
            table_autosave: None,
            stage_autosave: None,
            outputs: vec![fullmag_ir::OutputIR::EigenSpectrum {
                quantity: "eigenfrequency".to_string(),
                scope: None,
                fourier_projection: None,
            }],
        },
        mode_tracking: None,
        include_mechanics: false,
        equilibrium_mechanics: None,
        mechanical_damping_policy: None,
    };

    let plan = plan(&ir).expect("shared-domain FEM eigen mesh should now plan");
    match plan.backend_plan {
        BackendPlanIR::FemEigen(fem) => {
            assert_eq!(
                fem.domain_mesh_mode,
                fullmag_ir::FemDomainMeshModeIR::SharedDomainMeshWithAir
            );
            assert_eq!(
                fem.demag_realization,
                Some(fullmag_ir::ResolvedFemDemagIR::PoissonRobin)
            );
            assert_eq!(fem.object_segments.len(), 2);
            assert_eq!(fem.object_segments[0].object_id, "strip");
            assert_eq!(fem.object_segments[0].geometry_id.as_deref(), Some("strip"));
            assert_eq!(fem.object_segments[0].node_count, 4);
            assert_eq!(fem.object_segments[1].object_id, "__air__");
            assert_eq!(fem.object_segments[1].geometry_id, None);
            assert_eq!(fem.object_segments[1].node_count, 4);
            assert_eq!(fem.equilibrium_magnetization.len(), 8);
            let magnetic_start = fem.object_segments[0].node_start as usize;
            let magnetic_end = magnetic_start + fem.object_segments[0].node_count as usize;
            assert!(fem.equilibrium_magnetization[magnetic_start..magnetic_end]
                .iter()
                .all(|value| value.iter().any(|component| component.abs() > 0.0)));
            assert!(fem
                .equilibrium_magnetization
                .iter()
                .enumerate()
                .filter(|(index, _)| *index < magnetic_start || *index >= magnetic_end)
                .all(|(_, value)| *value == [0.0, 0.0, 0.0]));
        }
        other => panic!("expected FEM eigen plan, got {other:?}"),
    }
}

#[test]
fn fem_eigen_periodic_bc_requires_periodic_node_pairs() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fem;
    ir.backend_policy.discretization_hints = Some(fullmag_ir::DiscretizationHintsIR {
        fdm: None,
        fem: Some(fullmag_ir::FemHintsIR {
            gpu_bb_preconditioner: None,
            order: 1,
            hmax: 2e-9,
            mesh: Some("meshes/unit_tet.msh".to_string()),
            demag_solver_policy: None,
        }),
        hybrid: None,
    });
    ir.geometry_assets = Some(fullmag_ir::GeometryAssetsIR {
        fdm_grid_assets: vec![],
        fem_mesh_assets: vec![fullmag_ir::FemMeshAssetIR {
            geometry_name: "strip".to_string(),
            mesh_source: Some("meshes/unit_tet.msh".to_string()),
            mesh: Some(fullmag_ir::MeshIR {
                mesh_name: "strip".to_string(),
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
                periodic_boundary_pairs: vec![],
                periodic_node_pairs: vec![],
                per_domain_quality: std::collections::HashMap::new(),
            }),
        }],
        fem_domain_mesh_asset: None,
    });
    ir.energy_terms = vec![fullmag_ir::EnergyTermIR::Exchange];
    ir.study = fullmag_ir::StudyIR::Eigenmodes {
        dynamics: ir.study.dynamics().clone(),
        operator: fullmag_ir::EigenOperatorConfigIR {
            kind: fullmag_ir::EigenOperatorIR::LinearizedLlg,
            include_demag: false,
        },
        count: 3,
        target: fullmag_ir::EigenTargetIR::Lowest,
        equilibrium: fullmag_ir::EquilibriumSourceIR::Provided,
        k_sampling: Some(fullmag_ir::KSamplingIR::Single {
            k_vector: [0.0, 0.0, 0.0],
        }),
        bias_field_sweep: None,
        normalization: fullmag_ir::EigenNormalizationIR::UnitL2,
        damping_policy: fullmag_ir::EigenDampingPolicyIR::Ignore,
        spin_wave_bc: fullmag_ir::SpinWaveBoundaryConditionIR::Legacy(
            fullmag_ir::SpinWaveBoundaryKindIR::Periodic,
        ),
        magnetostatic_bc: fullmag_ir::MagnetostaticBoundaryConditionIR::default(),
        sampling: fullmag_ir::SamplingIR {
            table_autosave: None,
            stage_autosave: None,
            outputs: vec![fullmag_ir::OutputIR::EigenSpectrum {
                quantity: "eigenfrequency".to_string(),
                scope: None,
                fourier_projection: None,
            }],
        },
        mode_tracking: None,
        include_mechanics: false,
        equilibrium_mechanics: None,
        mechanical_damping_policy: None,
    };

    let err = plan(&ir).expect_err("periodic FEM eigen without pairing metadata must fail");
    assert!(err
        .reasons
        .iter()
        .any(|reason| reason.contains("mesh.periodic_node_pairs")));
}

#[test]
fn fem_eigen_periodic_bc_with_pairs_plans_successfully() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fem;
    ir.backend_policy.discretization_hints = Some(fullmag_ir::DiscretizationHintsIR {
        fdm: None,
        fem: Some(fullmag_ir::FemHintsIR {
            gpu_bb_preconditioner: None,
            order: 1,
            hmax: 2e-9,
            mesh: Some("meshes/unit_tet.msh".to_string()),
            demag_solver_policy: None,
        }),
        hybrid: None,
    });
    ir.geometry_assets = Some(fullmag_ir::GeometryAssetsIR {
        fdm_grid_assets: vec![],
        fem_mesh_assets: vec![fullmag_ir::FemMeshAssetIR {
            geometry_name: "strip".to_string(),
            mesh_source: Some("meshes/unit_tet.msh".to_string()),
            mesh: Some(fullmag_ir::MeshIR {
                mesh_name: "strip".to_string(),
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
                periodic_boundary_pairs: vec![fullmag_ir::MeshPeriodicBoundaryPairIR {
                    pair_id: "x_faces".to_string(),
                    source_marker: None,
                    destination_marker: None,
                    marker_a: 10,
                    marker_b: 11,
                    translation: None,
                    tolerance: None,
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
            }),
        }],
        fem_domain_mesh_asset: None,
    });
    ir.energy_terms = vec![fullmag_ir::EnergyTermIR::Exchange];
    ir.study = fullmag_ir::StudyIR::Eigenmodes {
        dynamics: ir.study.dynamics().clone(),
        operator: fullmag_ir::EigenOperatorConfigIR {
            kind: fullmag_ir::EigenOperatorIR::LinearizedLlg,
            include_demag: false,
        },
        count: 3,
        target: fullmag_ir::EigenTargetIR::Lowest,
        equilibrium: fullmag_ir::EquilibriumSourceIR::Provided,
        k_sampling: Some(fullmag_ir::KSamplingIR::Single {
            k_vector: [0.0, 0.0, 0.0],
        }),
        bias_field_sweep: None,
        normalization: fullmag_ir::EigenNormalizationIR::UnitL2,
        damping_policy: fullmag_ir::EigenDampingPolicyIR::Ignore,
        spin_wave_bc: fullmag_ir::SpinWaveBoundaryConditionIR::Config(
            fullmag_ir::SpinWaveBoundaryConfigIR {
                kind: fullmag_ir::SpinWaveBoundaryKindIR::Periodic,
                boundary_pair_id: Some("x_faces".to_string()),
                pair_ids: Vec::new(),
                phase_convention: fullmag_ir::PhaseConventionIR::default(),
                surface_anisotropy_ks: None,
                surface_anisotropy_axis: None,
            },
        ),
        magnetostatic_bc: fullmag_ir::MagnetostaticBoundaryConditionIR::default(),
        sampling: fullmag_ir::SamplingIR {
            table_autosave: None,
            stage_autosave: None,
            outputs: vec![fullmag_ir::OutputIR::EigenSpectrum {
                quantity: "eigenfrequency".to_string(),
                scope: None,
                fourier_projection: None,
            }],
        },
        mode_tracking: None,
        include_mechanics: false,
        equilibrium_mechanics: None,
        mechanical_damping_policy: None,
    };

    let plan = plan(&ir).expect("periodic FEM eigen with pairing metadata should plan");
    assert!(matches!(plan.backend_plan, BackendPlanIR::FemEigen(_)));
}

#[test]
fn fem_eigen_floquet_bc_with_pairs_and_k_sampling_plans_successfully() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fem;
    ir.backend_policy.discretization_hints = Some(fullmag_ir::DiscretizationHintsIR {
        fdm: None,
        fem: Some(fullmag_ir::FemHintsIR {
            gpu_bb_preconditioner: None,
            order: 1,
            hmax: 2e-9,
            mesh: Some("meshes/unit_tet.msh".to_string()),
            demag_solver_policy: None,
        }),
        hybrid: None,
    });
    ir.geometry_assets = Some(fullmag_ir::GeometryAssetsIR {
        fdm_grid_assets: vec![],
        fem_mesh_assets: vec![fullmag_ir::FemMeshAssetIR {
            geometry_name: "strip".to_string(),
            mesh_source: Some("meshes/unit_tet.msh".to_string()),
            mesh: Some(fullmag_ir::MeshIR {
                mesh_name: "strip".to_string(),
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
                periodic_boundary_pairs: vec![fullmag_ir::MeshPeriodicBoundaryPairIR {
                    pair_id: "x_faces".to_string(),
                    source_marker: None,
                    destination_marker: None,
                    marker_a: 10,
                    marker_b: 11,
                    translation: None,
                    tolerance: None,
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
            }),
        }],
        fem_domain_mesh_asset: None,
    });
    ir.energy_terms = vec![fullmag_ir::EnergyTermIR::Exchange];
    ir.study = fullmag_ir::StudyIR::Eigenmodes {
        dynamics: ir.study.dynamics().clone(),
        operator: fullmag_ir::EigenOperatorConfigIR {
            kind: fullmag_ir::EigenOperatorIR::LinearizedLlg,
            include_demag: false,
        },
        count: 3,
        target: fullmag_ir::EigenTargetIR::Lowest,
        equilibrium: fullmag_ir::EquilibriumSourceIR::Provided,
        k_sampling: Some(fullmag_ir::KSamplingIR::Single {
            k_vector: [1.0e7, 0.0, 0.0],
        }),
        bias_field_sweep: None,
        normalization: fullmag_ir::EigenNormalizationIR::UnitL2,
        damping_policy: fullmag_ir::EigenDampingPolicyIR::Ignore,
        spin_wave_bc: fullmag_ir::SpinWaveBoundaryConditionIR::Config(
            fullmag_ir::SpinWaveBoundaryConfigIR {
                kind: fullmag_ir::SpinWaveBoundaryKindIR::Floquet,
                boundary_pair_id: Some("x_faces".to_string()),
                pair_ids: Vec::new(),
                phase_convention: fullmag_ir::PhaseConventionIR::default(),
                surface_anisotropy_ks: None,
                surface_anisotropy_axis: None,
            },
        ),
        magnetostatic_bc: fullmag_ir::MagnetostaticBoundaryConditionIR::default(),
        sampling: fullmag_ir::SamplingIR {
            table_autosave: None,
            stage_autosave: None,
            outputs: vec![fullmag_ir::OutputIR::EigenSpectrum {
                quantity: "eigenfrequency".to_string(),
                scope: None,
                fourier_projection: None,
            }],
        },
        mode_tracking: None,
        include_mechanics: false,
        equilibrium_mechanics: None,
        mechanical_damping_policy: None,
    };

    let plan =
        plan(&ir).expect("floquet FEM eigen with pairing metadata and k_sampling should plan");
    assert!(matches!(plan.backend_plan, BackendPlanIR::FemEigen(_)));
}

#[test]
fn fem_eigen_floquet_dynamic_demag_requires_explicit_airbox_cpu_path() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fem;
    ir.backend_policy.discretization_hints = Some(fullmag_ir::DiscretizationHintsIR {
        fdm: None,
        fem: Some(fullmag_ir::FemHintsIR {
            gpu_bb_preconditioner: None,
            order: 1,
            hmax: 2e-9,
            mesh: Some("meshes/unit_tet.msh".to_string()),
            demag_solver_policy: None,
        }),
        hybrid: None,
    });
    ir.geometry_assets = Some(fullmag_ir::GeometryAssetsIR {
        fdm_grid_assets: vec![],
        fem_mesh_assets: vec![],
        fem_domain_mesh_asset: Some(fullmag_ir::FemDomainMeshAssetIR {
            mesh_source: Some("meshes/unit_tet.msh".to_string()),
            mesh: Some(fullmag_ir::MeshIR {
                mesh_name: "strip_air_periodic".to_string(),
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
                facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![[0, 1, 2], [4, 5, 6]]),
                boundary_markers: vec![10, 11],
                periodic_boundary_pairs: vec![fullmag_ir::MeshPeriodicBoundaryPairIR {
                    pair_id: "x_faces".to_string(),
                    source_marker: None,
                    destination_marker: None,
                    marker_a: 10,
                    marker_b: 11,
                    translation: None,
                    tolerance: None,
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
            }),
            region_markers: vec![fullmag_ir::FemDomainRegionMarkerIR {
                geometry_name: "strip".to_string(),
                marker: 1,
            }],
            object_region_markers: Vec::new(),
            build_report: None,
        }),
    });
    if let Some(mesh) = ir
        .geometry_assets
        .as_mut()
        .and_then(|assets| assets.fem_domain_mesh_asset.as_mut())
        .and_then(|asset| asset.mesh.as_mut())
    {
        complete_test_airbox_boundaries(mesh);
    }
    ir.energy_terms = vec![
        fullmag_ir::EnergyTermIR::Exchange,
        fullmag_ir::EnergyTermIR::Demag {
            realization: fullmag_ir::RequestedFemDemagIR::Auto,
        },
    ];
    ir.materials[0].ms_field = Some(vec![
        760_000.0, 760_000.0, 780_000.0, 790_000.0, 800_000.0, 810_000.0, 820_000.0, 830_000.0,
    ]);
    ir.study = fullmag_ir::StudyIR::Eigenmodes {
        dynamics: ir.study.dynamics().clone(),
        operator: fullmag_ir::EigenOperatorConfigIR {
            kind: fullmag_ir::EigenOperatorIR::LinearizedLlg,
            include_demag: true,
        },
        count: 3,
        target: fullmag_ir::EigenTargetIR::Lowest,
        equilibrium: fullmag_ir::EquilibriumSourceIR::Provided,
        k_sampling: Some(fullmag_ir::KSamplingIR::Single {
            k_vector: [1.0e7, 0.0, 0.0],
        }),
        bias_field_sweep: None,
        normalization: fullmag_ir::EigenNormalizationIR::UnitL2,
        damping_policy: fullmag_ir::EigenDampingPolicyIR::Ignore,
        spin_wave_bc: fullmag_ir::SpinWaveBoundaryConditionIR::Config(
            fullmag_ir::SpinWaveBoundaryConfigIR {
                kind: fullmag_ir::SpinWaveBoundaryKindIR::Floquet,
                boundary_pair_id: Some("x_faces".to_string()),
                pair_ids: Vec::new(),
                phase_convention: fullmag_ir::PhaseConventionIR::default(),
                surface_anisotropy_ks: None,
                surface_anisotropy_axis: None,
            },
        ),
        magnetostatic_bc: fullmag_ir::MagnetostaticBoundaryConditionIR::default(),
        sampling: fullmag_ir::SamplingIR {
            table_autosave: None,
            stage_autosave: None,
            outputs: vec![fullmag_ir::OutputIR::EigenSpectrum {
                quantity: "eigenfrequency".to_string(),
                scope: None,
                fourier_projection: None,
            }],
        },
        mode_tracking: None,
        include_mechanics: false,
        equilibrium_mechanics: None,
        mechanical_damping_policy: None,
    };

    let err = plan(&ir).expect_err("Floquet FEM eigen with dynamic demag is unsupported");
    assert!(err.reasons.iter().any(|reason| {
        reason.contains("dynamic demag for Floquet periodic FEM requires magnetostatic_bc")
    }));

    if let fullmag_ir::StudyIR::Eigenmodes {
        operator,
        target,
        magnetostatic_bc,
        ..
    } = &mut ir.study
    {
        operator.kind = fullmag_ir::EigenOperatorIR::Full2x2;
        *target = fullmag_ir::EigenTargetIR::FrequencyWindow {
            frequency_min_hz: 100.0e6,
            frequency_max_hz: 25.0e9,
        };
        *magnetostatic_bc = fullmag_ir::MagnetostaticBoundaryConditionIR::FloquetAirbox;
    }
    let planned = plan(&ir)
        .expect("explicit nonzero-k CPU Floquet airbox demag should pass the planner gate");
    let resolution = planned
        .provenance
        .fem_eigen_execution_resolution
        .as_ref()
        .expect("nonzero-k Floquet airbox plans must publish an exact CPU execution resolution");
    assert_eq!(
        resolution.resolved_engine,
        fullmag_ir::FemEigenEngineIR::FloquetAirboxCpuSchurSlepc
    );
    assert_eq!(resolution.resolved_device, fullmag_ir::ExecutionDevice::Cpu);
    assert!(!resolution.fallback_used);

    for (label, k_vector) in [
        ("transverse to the selected x seam", [0.0, 1.0e7, 0.0]),
        ("reciprocal-lattice phase", [std::f64::consts::TAU, 0.0, 0.0]),
    ] {
        let mut zero_phase_cpu_ir = ir.clone();
        if let fullmag_ir::StudyIR::Eigenmodes { k_sampling, .. } =
            &mut zero_phase_cpu_ir.study
        {
            *k_sampling = Some(fullmag_ir::KSamplingIR::Single { k_vector });
        }
        let err = match plan(&zero_phase_cpu_ir) {
            Ok(_) => panic!("CPU Floquet route accepted {label}"),
            Err(err) => err,
        };
        assert!(err.reasons.iter().any(|reason| {
            reason.contains(
                "fem_eigen.floquet_airbox_dynamic_demag_cpu_requires_nontrivial_seam_phase"
            )
        }));
    }

    for (first, last, expected_supported) in [(0., 1., true), (1., 3., false)] {
        let mut path_ir = ir.clone();
        let fullmag_ir::StudyIR::Eigenmodes { k_sampling, .. } = &mut path_ir.study else {
            unreachable!();
        };
        *k_sampling = Some(fullmag_ir::KSamplingIR::Path {
            points: [first, last].map(|factor| fullmag_ir::KPointIR {
                label: None, k_vector: [factor * std::f64::consts::PI, 0., 0.],
            }).into(),
            samples_per_segment: vec![2],
            closed: false,
        });
        let result = plan(&path_ir);
        if expected_supported {
            result.expect("Gamma, pi/2 and pi are supported samples");
        } else {
            let error = result.expect_err("the path pi to 3*pi emits unsupported reciprocal point 2*pi");
            assert!(error.reasons.iter().any(|reason| reason.contains("requires_nontrivial_seam_phase")));
        }
    }

    let mut uniform_ku1_ir = ir.clone();
    uniform_ku1_ir.materials[0].ms_field = None;
    uniform_ku1_ir.materials[0].uniaxial_anisotropy = Some(161_950.0);
    uniform_ku1_ir.materials[0].anisotropy_axis = Some([0.0, 0.0, 1.0]);
    let uniform_ku1_plan = plan(&uniform_ku1_ir)
        .expect("uniform Ku1 must pass the bounded CPU Floquet airbox gate");
    let ku1_resolution = uniform_ku1_plan
        .provenance
        .fem_eigen_execution_resolution
        .as_ref()
        .expect("uniform Ku1 keeps explicit execution provenance");
    assert_eq!(
        ku1_resolution.resolved_engine,
        fullmag_ir::FemEigenEngineIR::FloquetAirboxCpuSchurSlepc
    );
    assert_eq!(ku1_resolution.resolved_device, fullmag_ir::ExecutionDevice::Cpu);
    assert!(!ku1_resolution.fallback_used);
    match &uniform_ku1_plan.backend_plan {
        BackendPlanIR::FemEigen(fem) => {
            assert_eq!(fem.material.uniaxial_anisotropy, Some(161_950.0));
            assert_eq!(fem.material.anisotropy_axis, Some([0.0, 0.0, 1.0]));
            assert!(fem.material.ms_field.is_none());
        }
        other => panic!("expected FEM eigen plan, got {other:?}"),
    }

    for (name, mutate) in [
        ("Ku2", 0),
        ("cubic anisotropy", 1),
        ("nodal Ku1", 2),
    ] {
        let mut extended = uniform_ku1_ir.clone();
        match mutate {
            0 => extended.materials[0].uniaxial_anisotropy_k2 = Some(1.0),
            1 => extended.materials[0].cubic_anisotropy_kc1 = Some(1.0),
            _ => extended.materials[0].ku_field = Some(vec![161_950.0; 8]),
        }
        let planned_extended = plan(&extended)
            .unwrap_or_else(|err| panic!("C-2: {name} must now be admitted on Floquet airbox: {err:?}"));
        let ext_res = planned_extended
            .provenance
            .fem_eigen_execution_resolution
            .as_ref()
            .expect("C-2 extended interaction keeps explicit execution provenance");
        assert_eq!(
            ext_res.resolved_engine,
            fullmag_ir::FemEigenEngineIR::FloquetAirboxCpuSchurSlepc
        );
    }

    let mut explicit_gpu_ku1 = uniform_ku1_ir.clone();
    explicit_gpu_ku1.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({"device": "gpu"}),
    );
    if let fullmag_ir::StudyIR::Eigenmodes { target, .. } = &mut explicit_gpu_ku1.study {
        *target = fullmag_ir::EigenTargetIR::Nearest {
            frequency_hz: 2.0e9,
        };
    }
    let gpu_ku1_plan = plan(&explicit_gpu_ku1)
        .expect("C-2/O-2: explicit GPU Floquet must admit uniform Ku1");
    let gpu_ku1_res = gpu_ku1_plan
        .provenance
        .fem_eigen_execution_resolution
        .as_ref()
        .expect("GPU Ku1 plan must publish execution resolution");
    assert_eq!(
        gpu_ku1_res.resolved_engine,
        fullmag_ir::FemEigenEngineIR::GpuModalDeviceKrylov
    );
    assert_eq!(gpu_ku1_res.resolved_device, fullmag_ir::ExecutionDevice::Gpu);
    assert!(!gpu_ku1_res.fallback_used);

    let mut policy_ir = ir.clone();
    policy_ir.problem_meta.runtime_metadata.insert(
        "modal_solver_policy".to_string(),
        serde_json::json!({"max_linear_iterations": 4}),
    );
    let policy_plan = plan(&policy_ir)
        .expect("the exact bounded Floquet-airbox SLEPc route accepts solver controls");
    match &policy_plan.backend_plan {
        BackendPlanIR::FemEigen(fem) => assert_eq!(
            fem.solver_policy
                .as_ref()
                .and_then(|policy| policy.max_linear_iterations),
            Some(4)
        ),
        other => panic!("expected FEM eigen plan, got {other:?}"),
    }

    let mut all_pairs_ir = policy_ir.clone();
    if let fullmag_ir::StudyIR::Eigenmodes { spin_wave_bc, .. } = &mut all_pairs_ir.study {
        if let fullmag_ir::SpinWaveBoundaryConditionIR::Config(config) = spin_wave_bc {
            config.boundary_pair_id = None;
            config.pair_ids.clear();
        }
    }
    let all_pairs_plan = plan(&all_pairs_ir)
        .expect("empty Floquet selector means all and must retain native solver controls");
    let all_pairs_resolution = all_pairs_plan.provenance.fem_eigen_execution_resolution.as_ref().unwrap();
    assert_eq!(all_pairs_resolution.resolved_engine,
        fullmag_ir::FemEigenEngineIR::FloquetAirboxCpuSchurSlepc);
    assert!(!all_pairs_resolution.fallback_used);
    if let BackendPlanIR::FemEigen(fem) = &all_pairs_plan.backend_plan {
        assert!(fem.spin_wave_bc.boundary_pair_ids().is_empty());
        assert_eq!(fem.solver_policy.as_ref().unwrap().max_linear_iterations, Some(4));
    } else { panic!("expected FEM eigen all-pairs plan"); }

    let mut subset_ir = ir.clone();
    let subset_mesh = subset_ir.geometry_assets.as_mut().unwrap()
        .fem_domain_mesh_asset.as_mut().unwrap().mesh.as_mut().unwrap();
    let mut extra_nodes = subset_mesh.periodic_node_pairs[0].clone();
    extra_nodes.pair_id = "extra_faces".to_string();
    subset_mesh.periodic_node_pairs.push(extra_nodes);
    let mut extra_boundary = subset_mesh.periodic_boundary_pairs[0].clone();
    extra_boundary.pair_id = "extra_faces".to_string();
    subset_mesh.periodic_boundary_pairs.push(extra_boundary);
    for controls in [false, true] {
        if controls {
            subset_ir.problem_meta.runtime_metadata.insert(
                "modal_solver_policy".to_string(),
                serde_json::json!({"max_linear_iterations": 4}),
            );
        }
        let error = plan(&subset_ir)
            .expect_err("shared-domain Floquet subset is unsupported even without solver controls");
        assert!(error.reasons.iter().any(|reason|
            reason.contains("floquet_airbox_dynamic_demag_pair_selection_unsupported")));
    }

    match planned.backend_plan {
        BackendPlanIR::FemEigen(fem) => {
            assert_eq!(fem.operator.kind, fullmag_ir::EigenOperatorIR::Full2x2);
            assert_eq!(
                fem.demag_realization,
                Some(fullmag_ir::ResolvedFemDemagIR::PoissonRobin)
            );
            assert_eq!(
                fem.domain_mesh_mode,
                fullmag_ir::FemDomainMeshModeIR::SharedDomainMeshWithAir
            );
            assert_eq!(
                fem.material.ms_field.as_ref().map(Vec::len),
                Some(8),
                "the bounded shared-domain provider must retain nodal Ms"
            );
        }
        other => panic!("expected FEM eigen plan, got {other:?}"),
    }

    let mut inactive_anisotropy = ir.clone();
    let inactive_material = &mut inactive_anisotropy.materials[0];
    inactive_material.uniaxial_anisotropy = Some(0.0);
    inactive_material.uniaxial_anisotropy_k2 = Some(-0.0);
    inactive_material.anisotropy_axis = Some([0.0, 0.0, 1.0]);
    inactive_material.cubic_anisotropy_kc1 = Some(0.0);
    inactive_material.cubic_anisotropy_kc2 = Some(0.0);
    inactive_material.cubic_anisotropy_kc3 = Some(0.0);
    inactive_material.cubic_anisotropy_axis1 = Some([1.0, 0.0, 0.0]);
    inactive_material.cubic_anisotropy_axis2 = Some([0.0, 1.0, 0.0]);
    for field in [
        &mut inactive_material.ku_field,
        &mut inactive_material.ku2_field,
        &mut inactive_material.kc1_field,
        &mut inactive_material.kc2_field,
        &mut inactive_material.kc3_field,
    ] {
        *field = Some(vec![0.0; 8]);
    }
    let inactive_plan = plan(&inactive_anisotropy)
        .expect("zero coefficients and axis metadata must keep the Floquet airbox lane legal");
    let inactive_resolution = inactive_plan.provenance.fem_eigen_execution_resolution
        .expect("inactive anisotropy retains execution provenance");
    assert_eq!(inactive_resolution.resolved_engine,
        fullmag_ir::FemEigenEngineIR::FloquetAirboxCpuSchurSlepc);
    assert!(!inactive_resolution.fallback_used);

    // C-2: all conservative local interactions (anisotropy, spatial fields, DMI) are now admitted.
    let mut active_anisotropy = inactive_anisotropy.clone();
    active_anisotropy.materials[0].uniaxial_anisotropy = Some(1.0e5);
    let active_ani_plan = plan(&active_anisotropy)
        .expect("C-2: Floquet airbox Schur lane must admit Ku1 alongside ms_field");
    assert_eq!(
        active_ani_plan
            .provenance
            .fem_eigen_execution_resolution
            .as_ref()
            .unwrap()
            .resolved_engine,
        fullmag_ir::FemEigenEngineIR::FloquetAirboxCpuSchurSlepc
    );
    active_anisotropy.materials[0].uniaxial_anisotropy = Some(0.0);
    active_anisotropy.materials[0].kc3_field.as_mut().unwrap()[7] = -1.0e3;
    let nodal_kc3_plan = plan(&active_anisotropy)
        .expect("C-2: Floquet airbox Schur lane must admit nodal Kc3");
    assert_eq!(
        nodal_kc3_plan
            .provenance
            .fem_eigen_execution_resolution
            .as_ref()
            .unwrap()
            .resolved_engine,
        fullmag_ir::FemEigenEngineIR::FloquetAirboxCpuSchurSlepc
    );

    let mut active_bulk_dmi = ir.clone();
    active_bulk_dmi
        .energy_terms
        .push(fullmag_ir::EnergyTermIR::BulkDmi { d: 1.0e-3 });
    let bulk_dmi_plan = plan(&active_bulk_dmi)
        .expect("C-2: Floquet airbox Schur lane must admit bulk DMI");
    match bulk_dmi_plan.backend_plan {
        BackendPlanIR::FemEigen(fem) => assert_eq!(fem.bulk_dmi, Some(1.0e-3)),
        other => panic!("expected FEM eigen plan, got {other:?}"),
    }

    let mut zero_scalar_dmi = ir.clone();
    zero_scalar_dmi.energy_terms.extend([
        fullmag_ir::EnergyTermIR::InterfacialDmi {
            d: -0.0,
            interface_normal: None,
            interface_normal_field: None,
        },
        fullmag_ir::EnergyTermIR::BulkDmi { d: 0.0 },
    ]);
    let zero_scalar_dmi_plan = plan(&zero_scalar_dmi)
        .expect("zero scalar DMI coefficients do not activate unsupported Floquet terms");
    match zero_scalar_dmi_plan.backend_plan {
        BackendPlanIR::FemEigen(fem) => {
            assert_eq!(fem.interfacial_dmi, Some(-0.0));
            assert_eq!(fem.bulk_dmi, Some(0.0));
        }
        other => panic!("expected FEM eigen plan, got {other:?}"),
    }

    let mut active_interfacial_dmi = ir.clone();
    active_interfacial_dmi
        .energy_terms
        .push(fullmag_ir::EnergyTermIR::InterfacialDmi {
            d: 1.0e-3,
            interface_normal: None,
            interface_normal_field: None,
        });
    let interfacial_dmi_plan = plan(&active_interfacial_dmi)
        .expect("C-2: Floquet airbox Schur lane must admit nonzero interfacial DMI");
    match interfacial_dmi_plan.backend_plan {
        BackendPlanIR::FemEigen(fem) => assert_eq!(fem.interfacial_dmi, Some(1.0e-3)),
        other => panic!("expected FEM eigen plan, got {other:?}"),
    }

    let mut nodal_interfacial_dmi = ir.clone();
    nodal_interfacial_dmi.materials[0].dind_field = Some(vec![1.0e-3; 8]);
    let _ = plan(&nodal_interfacial_dmi)
        .expect("C-2: Floquet airbox Schur lane must admit nodal interfacial DMI");

    let mut nodal_bulk_dmi = ir.clone();
    nodal_bulk_dmi.materials[0].dbulk_field = Some(vec![1.0e-3; 8]);
    let _ = plan(&nodal_bulk_dmi)
        .expect("C-2: Floquet airbox Schur lane must admit nodal bulk DMI");

    if let fullmag_ir::StudyIR::Eigenmodes { k_sampling, .. } = &mut ir.study {
        *k_sampling = Some(fullmag_ir::KSamplingIR::Path {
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
    }
    let path_planned =
        plan(&ir).expect("Γ-to-X Floquet airbox path should keep Gamma on the qualified K0 lane");
    match path_planned.backend_plan {
        BackendPlanIR::FemEigen(fem) => assert!(matches!(
            fem.k_sampling,
            Some(fullmag_ir::KSamplingIR::Path { .. })
        )),
        other => panic!("expected FEM eigen path plan, got {other:?}"),
    }

    let mut forced_gpu = ir.clone();
    forced_gpu.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({"device": "gpu", "precision": "double"}),
    );
    let gpu_planned = plan(&forced_gpu)
        .expect("O-2: forced GPU must resolve to the GPU Floquet provider without CPU fallback");
    let gpu_res = gpu_planned
        .provenance
        .fem_eigen_execution_resolution
        .as_ref()
        .expect("GPU Floquet path must publish execution resolution");
    assert_eq!(gpu_res.resolved_device, fullmag_ir::ExecutionDevice::Gpu);
    assert_eq!(
        gpu_res.resolved_engine,
        fullmag_ir::FemEigenEngineIR::GpuModalDeviceKrylov
    );
    assert!(!gpu_res.fallback_used);

    ir.problem_meta.runtime_metadata.insert(
        "dispersion_validation".to_string(),
        serde_json::json!({
            "kind": "thin_film_de_bv_low_k",
            "analytic_model": "kalinikos_slab_n0",
            "film_thickness_m": 80.0e-9,
            "equilibrium_magnetization": [1.0, 0.0, 0.0],
            "film_normal": [0.0, 0.0, 1.0],
            "max_k_rad_per_m": 2.0e6,
            "frequency_window_hz": {
                "min": 0.0,
                "max": 5.0e9
            },
            "max_relative_error": 0.08,
            "scenarios": [
                {
                    "geometry": "backward_volume",
                    "branch_id": "branch_0",
                    "sample_indices": [0, 1, 2]
                },
                {
                    "geometry": "damon_eshbach",
                    "branch_id": "branch_0",
                    "sample_indices": [3, 4, 5]
                }
            ]
        }),
    );
    if let fullmag_ir::StudyIR::Eigenmodes { k_sampling, .. } = &mut ir.study {
        *k_sampling = Some(fullmag_ir::KSamplingIR::Path {
            points: vec![
                fullmag_ir::KPointIR {
                    label: Some("G".to_string()),
                    k_vector: [0.0, 0.0, 0.0],
                },
                fullmag_ir::KPointIR {
                    label: Some("BV".to_string()),
                    k_vector: [2.0e6, 0.0, 0.0],
                },
                fullmag_ir::KPointIR {
                    label: Some("G".to_string()),
                    k_vector: [0.0, 0.0, 0.0],
                },
                fullmag_ir::KPointIR {
                    label: Some("DE".to_string()),
                    k_vector: [0.0, 2.0e6, 0.0],
                },
            ],
            samples_per_segment: vec![2, 1, 2],
            closed: false,
        });
    }
    let transverse_error = plan(&ir)
        .expect_err("a transverse DE wavevector has zero seam phase on this x-only strip");
    assert!(transverse_error.reasons.iter().any(|reason|
        reason.contains("requires_nontrivial_seam_phase")));

    // The two comparison directions require real x and y seam maps. Use the
    // checked-in periodic FEM fixture; its refinement region has the same material.
    let mut reference_mesh: fullmag_ir::MeshIR = serde_json::from_slice(include_bytes!(
        "../../../examples/assets/fem_periodic_antidot_llg_qualification.mesh.json"
    )).unwrap();
    for marker in &mut reference_mesh.element_markers {
        if *marker == 2 {
            *marker = 1;
        }
    }
    ir.materials[0].ms_field = None;
    ir.geometry_assets.as_mut().unwrap().fem_domain_mesh_asset.as_mut().unwrap().mesh =
        Some(reference_mesh);
    if let fullmag_ir::StudyIR::Eigenmodes {
        spin_wave_bc: fullmag_ir::SpinWaveBoundaryConditionIR::Config(config), ..
    } = &mut ir.study {
        config.boundary_pair_id = None;
        config.pair_ids = vec!["x_faces".to_string(), "y_faces".to_string()];
    }
    let planned = plan(&ir).expect(
        "DE/BV analytic metadata should remain a postsolve comparison on the numeric Floquet-airbox lane",
    );
    match planned.backend_plan {
        BackendPlanIR::FemEigen(fem) => {
            assert!(fem.operator.include_demag);
            assert!(fem.dispersion_validation.is_some());
        }
        other => panic!("expected FEM eigen plan, got {other:?}"),
    }
}

#[test]
fn fem_eigen_floquet_dynamic_demag_explicit_gpu_single_k_nearest_contract() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fem;
    ir.backend_policy.execution_precision = fullmag_ir::ExecutionPrecision::Double;
    ir.validation_profile.execution_mode = fullmag_ir::ExecutionMode::Strict;
    ir.backend_policy.discretization_hints = Some(fullmag_ir::DiscretizationHintsIR {
        fdm: None,
        fem: Some(fullmag_ir::FemHintsIR {
            gpu_bb_preconditioner: None,
            order: 1,
            hmax: 2e-9,
            mesh: Some("meshes/unit_tet.msh".to_string()),
            demag_solver_policy: None,
        }),
        hybrid: None,
    });
    ir.geometry_assets = Some(fullmag_ir::GeometryAssetsIR {
        fdm_grid_assets: vec![],
        fem_mesh_assets: vec![],
        fem_domain_mesh_asset: Some(fullmag_ir::FemDomainMeshAssetIR {
            mesh_source: Some("meshes/unit_tet.msh".to_string()),
            mesh: Some(fullmag_ir::MeshIR {
                mesh_name: "strip_air_periodic_gpu".to_string(),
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
                facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![[0, 1, 2], [4, 5, 6]]),
                boundary_markers: vec![10, 11],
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
                periodic_node_pairs: vec![fullmag_ir::MeshPeriodicNodePairIR {
                    pair_id: "x_faces".to_string(),
                    node_a: 0,
                    node_b: 1,
                }],
                per_domain_quality: std::collections::HashMap::new(),
            }),
            region_markers: vec![fullmag_ir::FemDomainRegionMarkerIR {
                geometry_name: "strip".to_string(),
                marker: 1,
            }],
            object_region_markers: Vec::new(),
            build_report: None,
        }),
    });
    if let Some(mesh) = ir
        .geometry_assets
        .as_mut()
        .and_then(|assets| assets.fem_domain_mesh_asset.as_mut())
        .and_then(|asset| asset.mesh.as_mut())
    {
        complete_test_airbox_boundaries(mesh);
    }
    ir.energy_terms = vec![
        fullmag_ir::EnergyTermIR::Exchange,
        fullmag_ir::EnergyTermIR::Demag {
            realization: fullmag_ir::RequestedFemDemagIR::Auto,
        },
    ];
    ir.materials[0].damping = 0.0;
    ir.materials[0].alpha_field = None;
    ir.materials[0].uniaxial_anisotropy = None;
    ir.materials[0].uniaxial_anisotropy_k2 = None;
    ir.materials[0].cubic_anisotropy_kc1 = None;
    ir.materials[0].cubic_anisotropy_kc2 = None;
    ir.materials[0].cubic_anisotropy_kc3 = None;
    ir.study = fullmag_ir::StudyIR::Eigenmodes {
        dynamics: ir.study.dynamics().clone(),
        operator: fullmag_ir::EigenOperatorConfigIR {
            kind: fullmag_ir::EigenOperatorIR::Full2x2,
            include_demag: true,
        },
        count: 1,
        target: fullmag_ir::EigenTargetIR::Nearest {
            frequency_hz: 3.0e9,
        },
        equilibrium: fullmag_ir::EquilibriumSourceIR::Provided,
        k_sampling: Some(fullmag_ir::KSamplingIR::Single {
            k_vector: [-0.25, 0.0, 0.0],
        }),
        bias_field_sweep: None,
        normalization: fullmag_ir::EigenNormalizationIR::UnitL2,
        damping_policy: fullmag_ir::EigenDampingPolicyIR::Ignore,
        spin_wave_bc: fullmag_ir::SpinWaveBoundaryConditionIR::Config(
            fullmag_ir::SpinWaveBoundaryConfigIR {
                kind: fullmag_ir::SpinWaveBoundaryKindIR::Floquet,
                boundary_pair_id: Some("x_faces".to_string()),
                pair_ids: Vec::new(),
                phase_convention: fullmag_ir::PhaseConventionIR::default(),
                surface_anisotropy_ks: None,
                surface_anisotropy_axis: None,
            },
        ),
        magnetostatic_bc: fullmag_ir::MagnetostaticBoundaryConditionIR::FloquetAirbox,
        sampling: fullmag_ir::SamplingIR {
            table_autosave: None,
            stage_autosave: None,
            outputs: vec![fullmag_ir::OutputIR::EigenSpectrum {
                quantity: "eigenfrequency".to_string(),
                scope: None,
                fourier_projection: None,
            }],
        },
        mode_tracking: None,
        include_mechanics: false,
        equilibrium_mechanics: None,
        mechanical_damping_policy: None,
    };
    ir.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({"device": "gpu", "precision": "double"}),
    );

    let planned = plan(&ir)
        .expect("explicit GPU single-k nearest P1 Hermitian Floquet should pass planning");
    let resolution = planned
        .provenance
        .fem_eigen_execution_resolution
        .as_ref()
        .expect("explicit GPU Floquet plan must publish execution resolution");
    assert_eq!(resolution.requested_device, fullmag_ir::ExecutionDevice::Gpu);
    assert_eq!(resolution.resolved_device, fullmag_ir::ExecutionDevice::Gpu);
    assert_eq!(
        resolution.resolved_engine,
        fullmag_ir::FemEigenEngineIR::GpuModalDeviceKrylov
    );
    assert!(!resolution.fallback_used);
    assert_eq!(
        resolution.selection_reason,
        "fem_eigen.floquet_airbox_dynamic_demag.explicit_gpu"
    );

    let mut nonzero_alpha = ir.clone();
    nonzero_alpha.materials[0].damping = 0.01;
    let alpha_plan = plan(&nonzero_alpha)
        .expect("O-2/C-2: explicit GPU Floquet lane admits nonzero material alpha");
    let alpha_res = alpha_plan
        .provenance
        .fem_eigen_execution_resolution
        .as_ref()
        .expect("GPU Floquet nonzero alpha plan must publish execution resolution");
    assert_eq!(
        alpha_res.resolved_engine,
        fullmag_ir::FemEigenEngineIR::GpuModalDeviceKrylov
    );
    assert_eq!(alpha_res.resolved_device, fullmag_ir::ExecutionDevice::Gpu);

    let mut trivial_phase = ir.clone();
    if let fullmag_ir::StudyIR::Eigenmodes { k_sampling, .. } = &mut trivial_phase.study {
        *k_sampling = Some(fullmag_ir::KSamplingIR::Single {
            k_vector: [0.0, -0.25, 0.0],
        });
    }
    let trivial_phase_error = plan(&trivial_phase)
        .expect_err("explicit GPU Floquet lane must reject trivial Bloch seam phase");
    assert!(trivial_phase_error.reasons.iter().any(|reason| {
        reason.contains("fem_eigen.floquet_airbox_dynamic_demag_gpu_requires_nontrivial_seam_phase")
    }));

    let mut p2_order = ir.clone();
    p2_order
        .backend_policy
        .discretization_hints
        .as_mut()
        .unwrap()
        .fem
        .as_mut()
        .unwrap()
        .order = 2;
    let p2_error = plan(&p2_order).expect_err("explicit GPU Floquet lane must reject FE order > 1");
    assert!(p2_error.reasons.iter().any(|reason| {
        reason.contains("explicit GPU P1 Floquet lane")
    }));

    let mut cpu_override = ir.clone();
    cpu_override.problem_meta.runtime_metadata.insert(
        "runtime_device_override".to_string(),
        serde_json::json!({"device": "cpu", "source": "managed_launcher"}),
    );
    let override_error = plan(&cpu_override)
        .expect_err("explicit GPU Floquet lane must reject CPU runtime override without fallback");
    assert!(
        override_error.reasons.iter().any(|reason| {
            reason.contains(
                "fem_eigen.floquet_airbox_dynamic_demag_explicit_gpu_rejects_runtime_override_or_fallback",
            )
        }),
        "unexpected override error: {override_error:?}"
    );

    let mut auto_runtime_gpu = ir.clone();
    auto_runtime_gpu.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({"device": "auto", "precision": "double"}),
    );
    auto_runtime_gpu.problem_meta.runtime_metadata.insert(
        "runtime_device_override".to_string(),
        serde_json::json!({"device": "gpu", "source": "managed_launcher"}),
    );
    let auto_gpu_plan = plan(&auto_runtime_gpu)
        .expect("auto device with GPU runtime override must route P1 Floquet to GPU cuDSS");
    let auto_gpu_res = auto_gpu_plan
        .provenance
        .fem_eigen_execution_resolution
        .as_ref()
        .expect("auto+GPU Floquet plan must publish execution resolution");
    assert_eq!(
        auto_gpu_res.requested_device,
        fullmag_ir::ExecutionDevice::Auto
    );
    assert_eq!(
        auto_gpu_res.resolved_device,
        fullmag_ir::ExecutionDevice::Gpu
    );
    assert_eq!(
        auto_gpu_res.resolved_engine,
        fullmag_ir::FemEigenEngineIR::GpuModalDeviceKrylov
    );
    assert!(!auto_gpu_res.fallback_used);
    assert_eq!(
        auto_gpu_res.selection_reason,
        "fem_eigen.floquet_airbox_dynamic_demag.auto_runtime_gpu"
    );
}

#[test]
fn fem_eigen_surface_anisotropy_requires_positive_ks_and_axis() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fem;
    ir.backend_policy.discretization_hints = Some(fullmag_ir::DiscretizationHintsIR {
        fdm: None,
        fem: Some(fullmag_ir::FemHintsIR {
            gpu_bb_preconditioner: None,
            order: 1,
            hmax: 2e-9,
            mesh: Some("meshes/unit_tet.msh".to_string()),
            demag_solver_policy: None,
        }),
        hybrid: None,
    });
    ir.geometry_assets = Some(fullmag_ir::GeometryAssetsIR {
        fdm_grid_assets: vec![],
        fem_mesh_assets: vec![fullmag_ir::FemMeshAssetIR {
            geometry_name: "strip".to_string(),
            mesh_source: Some("meshes/unit_tet.msh".to_string()),
            mesh: Some(fullmag_ir::MeshIR {
                mesh_name: "strip".to_string(),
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
                periodic_boundary_pairs: vec![],
                periodic_node_pairs: vec![],
                per_domain_quality: std::collections::HashMap::new(),
            }),
        }],
        fem_domain_mesh_asset: None,
    });
    ir.energy_terms = vec![fullmag_ir::EnergyTermIR::Exchange];
    ir.study = fullmag_ir::StudyIR::Eigenmodes {
        dynamics: ir.study.dynamics().clone(),
        operator: fullmag_ir::EigenOperatorConfigIR {
            kind: fullmag_ir::EigenOperatorIR::LinearizedLlg,
            include_demag: false,
        },
        count: 3,
        target: fullmag_ir::EigenTargetIR::Lowest,
        equilibrium: fullmag_ir::EquilibriumSourceIR::Provided,
        k_sampling: None,
        bias_field_sweep: None,
        normalization: fullmag_ir::EigenNormalizationIR::UnitL2,
        damping_policy: fullmag_ir::EigenDampingPolicyIR::Ignore,
        spin_wave_bc: fullmag_ir::SpinWaveBoundaryConditionIR::Config(
            fullmag_ir::SpinWaveBoundaryConfigIR {
                kind: fullmag_ir::SpinWaveBoundaryKindIR::SurfaceAnisotropy,
                boundary_pair_id: None,
                pair_ids: Vec::new(),
                phase_convention: fullmag_ir::PhaseConventionIR::default(),
                surface_anisotropy_ks: Some(0.0),
                surface_anisotropy_axis: Some([0.0, 0.0, 0.0]),
            },
        ),
        magnetostatic_bc: fullmag_ir::MagnetostaticBoundaryConditionIR::default(),
        sampling: fullmag_ir::SamplingIR {
            table_autosave: None,
            stage_autosave: None,
            outputs: vec![fullmag_ir::OutputIR::EigenSpectrum {
                quantity: "eigenfrequency".to_string(),
                scope: None,
                fourier_projection: None,
            }],
        },
        mode_tracking: None,
        include_mechanics: false,
        equilibrium_mechanics: None,
        mechanical_damping_policy: None,
    };

    let err = plan(&ir).expect_err("invalid surface anisotropy config must fail planning");
    assert!(err
        .reasons
        .iter()
        .any(|reason| reason.contains("surface_anisotropy_ks > 0")));
    assert!(err
        .reasons
        .iter()
        .any(|reason| reason.contains("surface_anisotropy_axis")));
}

#[test]
fn driven_frc_plans_damped_fem_p1_on_cpu_and_strict_gpu_only() {
    let mut ir = fem_frequency_response_mesh_asset_problem();
    ir.backend_policy.execution_precision = fullmag_ir::ExecutionPrecision::Double;
    for material in &mut ir.materials {
        material.damping = 0.02;
        material.alpha_field = None;
    }
    ir.study = fullmag_ir::StudyIR::NonlinearDispersion {
        dynamics: ir.study.dynamics().clone(),
        orbit: serde_json::from_value(serde_json::json!({
            "method": "hbm_s2", "regime": "driven_frc", "harmonics": 1,
            "output_phase_count": 8, "llg_residual_rtol": 1e-8,
            "driven_response": {
                "frequency_start_hz": 4.0e9, "frequency_stop_hz": 3.0e9,
                "excitation_field_a_per_m": [500.0, 0.0, 0.0]
            }
        })).unwrap(),
        sampling: fullmag_ir::SamplingIR {
            outputs: Vec::new(), table_autosave: None, stage_autosave: None,
        },
    };
    let planned = plan(&ir).expect("damped native FEM driven FRC");
    let BackendPlanIR::Fem(fem) = planned.backend_plan else {
        panic!("the FRC must retain the nonlinear field carrier");
    };
    assert_eq!(fem.material.damping, 0.02);
    assert!(planned.provenance.notes.iter().any(|note| note.contains("regime=driven_frc")));

    ir.validation_profile.execution_mode = fullmag_ir::ExecutionMode::Strict;
    ir.problem_meta.runtime_metadata.insert(
        "runtime_selection".into(), serde_json::json!({
            "device": "gpu", "execution_precision": "double", "execution_mode": "strict"
        }),
    );
    let planned = plan(&ir).expect("strict GPU 2B requires a native FEM P1 plan");
    assert!(planned.provenance.notes.iter().any(|note| {
        note.contains("requested_device=gpu")
            && note.contains("resolved_device=gpu")
            && note.contains("regime=driven_frc")
    }));
    let mut invalid = ir.clone();
    invalid.validation_profile.execution_mode = fullmag_ir::ExecutionMode::Extended;
    assert!(plan(&invalid)
        .unwrap_err()
        .reasons
        .iter()
        .any(|reason| reason.contains("strict")));
    let mut single = ir.clone();
    single.backend_policy.execution_precision = fullmag_ir::ExecutionPrecision::Single;
    assert!(plan(&single)
        .unwrap_err()
        .reasons
        .iter()
        .any(|reason| reason.contains("conflicts with backend_policy.execution_precision")));
    single.problem_meta.runtime_metadata.insert(
        "runtime_selection".into(), serde_json::json!({
            "device": "gpu", "execution_precision": "single", "execution_mode": "strict"
        }),
    );
    assert!(plan(&single)
        .unwrap_err()
        .reasons
        .iter()
        .any(|reason| reason.contains("nonlinear_dispersion FEM GPU requires strict FP64")));
    for material in &mut ir.materials {
        material.damping = 0.0;
    }
    assert!(plan(&ir)
        .unwrap_err()
        .reasons
        .iter()
        .any(|message| message.contains("positive value")));
    ir.problem_meta.runtime_metadata.remove("runtime_selection");
    assert!(plan(&ir)
        .unwrap_err()
        .reasons
        .iter()
        .any(|message| message.contains("positive value")));
}

#[test]
fn nonlinear_gpu_planning_preserves_strict_finite_conservative_2a() {
    let mut ir = fem_frequency_response_mesh_asset_problem();
    ir.backend_policy.execution_precision = fullmag_ir::ExecutionPrecision::Double;
    for material in &mut ir.materials {
        material.damping = 0.0;
        material.alpha_field = None;
    }
    ir.study = fullmag_ir::StudyIR::NonlinearDispersion {
        dynamics: ir.study.dynamics().clone(),
        orbit: serde_json::from_value(serde_json::json!({
            "method": "hbm_s2", "regime": "conservative_nnm", "harmonics": 1,
            "output_phase_count": 8, "llg_residual_rtol": 1e-8,
            "seed_angle_rad": 0.65, "frequency_seed_rad_s": 1.0e9,
            "action_target_j_s": 1.0e-26
        })).unwrap(),
        sampling: fullmag_ir::SamplingIR {
            outputs: Vec::new(), table_autosave: None, stage_autosave: None,
        },
    };
    ir.validation_profile.execution_mode = fullmag_ir::ExecutionMode::Strict;
    ir.problem_meta.runtime_metadata.insert(
        "runtime_selection".into(), serde_json::json!({
            "device": "gpu", "execution_precision": "double", "execution_mode": "strict"
        }),
    );
    let planned = plan(&ir).expect("forced GPU 2A should retain a native FEM plan");
    assert!(planned.provenance.notes.iter().any(|note| {
        note.contains("requested_device=gpu") && note.contains("resolved_device=gpu")
    }));

    ir.problem_meta.runtime_metadata.insert(
        "runtime_selection".into(), serde_json::json!({
            "device": "gpu", "execution_precision": "double", "execution_mode": "extended"
        }),
    );
    ir.validation_profile.execution_mode = fullmag_ir::ExecutionMode::Extended;
    let error = plan(&ir).expect_err("forced GPU requires strict validation mode");
    assert!(error.reasons.iter().any(|message| message.contains("strict")));
}

fn auto_oscillator_problem(torque: fullmag_ir::SpinTorqueModuleIR) -> ProblemIR {
    let mut ir = fem_frequency_response_mesh_asset_problem();
    ir.backend_policy.execution_precision = fullmag_ir::ExecutionPrecision::Double;
    for material in &mut ir.materials {
        material.damping = 0.02;
        material.alpha_field = None;
    }
    ir.backend_policy
        .discretization_hints
        .as_mut()
        .and_then(|hints| hints.fem.as_mut())
        .expect("2C fixture has FEM discretization hints")
        .mesh = None;
    ir.geometry.entries = vec![
        GeometryEntryIR::Box {
            name: "free layer_geom".to_string(),
            size: [2.0, 1.0, 1.0],
        },
        GeometryEntryIR::Translate {
            name: "fixed layer_geom".to_string(),
            base: std::boxed::Box::new(GeometryEntryIR::Box {
                name: "fixed layer_base".to_string(),
                size: [2.0, 1.0, 1.0],
            }),
            by: [3.0, 0.0, 0.0],
        },
    ];
    ir.regions = vec![
        fullmag_ir::RegionIR {
            name: "free layer".to_string(),
            geometry: "free layer_geom".to_string(),
        },
        fullmag_ir::RegionIR {
            name: "fixed layer".to_string(),
            geometry: "fixed layer_geom".to_string(),
        },
    ];
    let mut free = ir.magnets[0].clone();
    free.object_id = Some("free".to_string());
    free.name = "free layer".to_string();
    free.region = "free layer".to_string();
    free.initial_magnetization = Some(InitialMagnetizationIR::Uniform {
        value: [0.0, 0.0, 1.0],
    });
    let mut fixed = free.clone();
    fixed.object_id = Some("fixed".to_string());
    fixed.name = "fixed layer".to_string();
    fixed.region = "fixed layer".to_string();
    ir.magnets = vec![free, fixed];
    let mesh_asset = |geometry_name: &str, mesh_name: &str, x_offset: f64| {
        fullmag_ir::FemMeshAssetIR {
            geometry_name: geometry_name.to_string(),
            mesh_source: None,
            mesh: Some(fullmag_ir::MeshIR {
                mesh_name: mesh_name.to_string(),
                nodes: vec![
                    [x_offset, 0.0, 0.0],
                    [x_offset + 1.0, 0.0, 0.0],
                    [x_offset, 1.0, 0.0],
                    [x_offset, 0.0, 1.0],
                ],
                cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3]]),
                element_markers: vec![1],
                facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![[0, 1, 2]]),
                boundary_markers: vec![1],
                periodic_boundary_pairs: Vec::new(),
                periodic_node_pairs: Vec::new(),
                per_domain_quality: std::collections::HashMap::new(),
            }),
        }
    };
    let assets = ir.geometry_assets.as_mut().expect("fixture has geometry assets");
    assets.fem_mesh_assets = vec![
        mesh_asset("free layer_geom", "free layer", 0.0),
        mesh_asset("fixed layer_geom", "fixed layer", 3.0),
    ];
    ir.energy_terms = vec![fullmag_ir::EnergyTermIR::Exchange];
    ir.material_parameter_fields
        .push(fullmag_ir::MaterialParameterAssignmentIR {
            assignment_id: "free_ku1_gradient".to_string(),
            owner_object: "free".to_string(),
            region_id: None,
            parameter: fullmag_ir::MaterialParameterNameIR::Ku1,
            value: fullmag_ir::MaterialParameterFieldIR::Linear {
                base: 1.0e4,
                gradient: [1.0e3, 0.0, 0.0],
                frame: fullmag_ir::RegionFrameIR::Object,
                unit: Some("J/m^3".to_string()),
            },
            priority: 10,
            conflict_policy: fullmag_ir::RegionConflictPolicyIR::Error,
        });
    let dynamics = ir.study.dynamics().clone();
    ir.study = fullmag_ir::StudyIR::NonlinearDispersion {
        dynamics,
        orbit: serde_json::from_value(serde_json::json!({
            "method":"hbm_s2", "regime":"auto_oscillator",
            "seed_angle_rad":0.25, "frequency_seed_rad_s":1.2e9,
            "harmonics":1, "output_phase_count":8, "llg_residual_rtol":1e-8,
            "auto_oscillator":{"current_density_a_per_m2":-2.0e11}
        }))
        .unwrap(),
        sampling: fullmag_ir::SamplingIR {
            outputs: Vec::new(),
            table_autosave: None,
            stage_autosave: None,
        },
    };
    ir.spin_torque_modules = vec![torque];
    ir
}

fn auto_oscillator_cpp(current_density: [f64; 3]) -> fullmag_ir::SpinTorqueModuleIR {
    fullmag_ir::SpinTorqueModuleIR::Slonczewski {
        schema_version: Some("slonczewski_torque.v1".to_string()),
        id: Some("cpp".to_string()),
        target: Some(fullmag_ir::RegionRefIR {
            object_id: "free".to_string(),
            region_id: None,
        }),
        formula_version: "slonczewski.fullmag.v2".to_string(),
        current_density: Some(current_density),
        current_source: None,
        degree: 0.4,
        spin_polarization: [1.0, 0.0, 0.0],
        stack_normal: Some([0.0, 0.0, 1.0]),
        lambda_asymmetry: 1.0,
        epsilon_prime: 0.0,
        free_layer_thickness_m: Some(1.0e-9),
        fixed_layer_position: None,
        realization: Some(fullmag_ir::SlonczewskiRealizationIR::ThinLayerHomogenized {
            realization_version: "slonczewski_thin_layer_homogenized.v1".to_string(),
        }),
        time_expression: None,
    }
}

fn auto_oscillator_sot(
    envelope: Option<fullmag_ir::TimeEnvelopeIR>,
) -> fullmag_ir::SpinTorqueModuleIR {
    fullmag_ir::SpinTorqueModuleIR::PrescribedSot {
        schema_version: "prescribed_sot.v1".to_string(),
        id: "sot".to_string(),
        target: Some(fullmag_ir::RegionRefIR {
            object_id: "free".to_string(),
            region_id: None,
        }),
        formula: fullmag_ir::PrescribedSotFormulaIR::FullmagV1 {
            drive: fullmag_ir::PrescribedSotV1DriveIR::SignedScalar {
                current_density_apm2: -2.0e11,
                sigma_hat: [0.0, 1.0, 0.0],
                envelope,
            },
            xi_dl: 0.1,
            xi_fl: 0.0,
            free_layer_thickness_m: 1.0e-9,
        },
    }
}

#[test]
fn auto_oscillator_plans_signed_cpp_and_sot_with_lumped_exchange() {
    for (torque, expected_formula) in [
        (
            auto_oscillator_cpp([0.0, 0.0, -2.0e11]),
            "slonczewski.fullmag.v2",
        ),
        (
            auto_oscillator_sot(None),
            "prescribed_sot.fullmag.v1",
        ),
    ] {
        let ir = auto_oscillator_problem(torque);
        let planned = plan(&ir).expect("signed direct CPP/SOT auto-oscillator source");
        let fullmag_ir::BackendPlanIR::Fem(fem) = planned.backend_plan else {
            panic!("auto-oscillator requires the native FEM carrier");
        };
        assert_eq!(fem.precision, fullmag_ir::ExecutionPrecision::Double);
        assert_eq!(fem.fe_order, 1);
        assert_eq!(fem.use_consistent_mass, Some(false));
        let contract = fem.spin_torque_contract.as_ref().unwrap();
        assert_eq!(contract.formula_version, expected_formula);
        assert_eq!(
            contract.active_node_mask,
            Some(vec![true, true, true, true, false, false, false, false])
        );
        let ku1 = fem
            .material
            .ku_field
            .as_ref()
            .expect("stable owner ID must materialize its Ku1 gradient");
        assert_eq!(ku1.len(), 8);
        assert_ne!(ku1[0], ku1[1], "free-layer nodes must receive the gradient");
        let base_ku1 = fem.material.uniaxial_anisotropy.unwrap_or(0.0);
        assert!(
            ku1[4..].iter().all(|value| *value == base_ku1),
            "the free-layer gradient must not leak onto the disjoint fixed layer"
        );
        if expected_formula == "slonczewski.fullmag.v2" {
            assert_eq!(fem.current_density, Some([0.0, 0.0, -2.0e11]));
            assert_eq!(contract.stack_normal, Some([0.0, 0.0, 1.0]));
            assert_eq!(contract.active_element_mask, Some(vec![true, false]));
        } else {
            assert_eq!(fem.current_density, None);
            assert_eq!(contract.sot_current_density, Some(-2.0e11));
            assert!(matches!(
                contract.sot_drive.as_ref(),
                Some(fullmag_ir::PrescribedSotV1DriveIR::SignedScalar {
                    current_density_apm2,
                    envelope: None,
                    ..
                }) if *current_density_apm2 == -2.0e11
            ));
        }
    }
}

#[test]
fn auto_oscillator_floquet_reuses_and_authenticates_the_accepted_fem_plan() {
    let mut source = auto_oscillator_problem(auto_oscillator_cpp([0.0, 0.0, -2.0e11]));
    source
        .problem_meta
        .runtime_metadata
        .insert("active_stage_id".into(), serde_json::json!("orbit-2c"));
    let source_plan = plan(&source).expect("validated 2C source plan");
    let (dynamics, sampling) = match &source.study {
        fullmag_ir::StudyIR::NonlinearDispersion {
            dynamics, sampling, ..
        } => (dynamics.clone(), sampling.clone()),
        _ => unreachable!(),
    };

    let mut analysis = source.clone();
    analysis.problem_meta.runtime_metadata.insert(
        "active_stage_id".into(),
        serde_json::json!("orbit-2c-stability"),
    );
    analysis
        .problem_meta
        .runtime_metadata
        .insert("stage_start_time_s".into(), serde_json::json!(4.0e-9));
    analysis.study = fullmag_ir::StudyIR::FloquetStability {
        dynamics,
        stability: serde_json::from_value(serde_json::json!({
            "orbit_stage_id": "orbit-2c",
            "orbit_method": "hbm_s2",
            "arc_step_selector": "last",
            "modulation_q_grid": [[0.0, 0.0, 0.0]],
            "hill_harmonics": 1
        }))
        .unwrap(),
        sampling,
    };

    let planned = plan_floquet_stability_from_auto_oscillator_source(
        &analysis,
        &source,
        "orbit-2c",
        &source_plan,
        None,
    )
    .expect("2C Floquet should use the exact accepted source carrier");
    let fullmag_ir::BackendPlanIR::Fem(planned_fem) = &planned.backend_plan else {
        panic!("Floquet must preserve the accepted source FEM carrier");
    };
    let fullmag_ir::BackendPlanIR::Fem(source_fem) = &source_plan.backend_plan else {
        panic!("the accepted orbit must provide a FEM source carrier");
    };
    let mut expected_fem = source_fem.clone();
    expected_fem.time_stage = planned_fem.time_stage.clone();
    assert_eq!(planned_fem, &expected_fem);
    assert_eq!(
        planned_fem.time_stage.study_kind,
        fullmag_ir::StudyKindIR::FloquetStability
    );
    assert_eq!(planned_fem.time_stage.start_time_s, 4.0e-9);
    assert_ne!(&planned_fem.time_stage, &source_fem.time_stage);
    assert!(planned.provenance.notes.iter().any(|note| {
        note.contains("source_regime=auto_oscillator")
            && note.contains("goldstone=autonomous_source")
    }));

    let gpu_selection = serde_json::json!({
        "device": "gpu",
        "device_index": 0,
        "execution_precision": "double",
        "execution_mode": "strict",
    });
    let mut source_gpu = source.clone();
    source_gpu
        .problem_meta
        .runtime_metadata
        .insert("runtime_selection".into(), gpu_selection.clone());
    source_gpu.validation_profile.execution_mode = fullmag_ir::ExecutionMode::Strict;
    let source_gpu_plan = plan(&source_gpu).expect("strict FP64 2C GPU source plan");
    let mut analysis_gpu = analysis.clone();
    analysis_gpu
        .problem_meta
        .runtime_metadata
        .insert("runtime_selection".into(), gpu_selection);
    analysis_gpu.validation_profile.execution_mode = fullmag_ir::ExecutionMode::Strict;
    let gpu_plan = plan_floquet_stability_from_auto_oscillator_source(
        &analysis_gpu,
        &source_gpu,
        "orbit-2c",
        &source_gpu_plan,
        None,
    )
    .expect("2C GPU Floquet must admit the same strict source lane");
    let fullmag_ir::BackendPlanIR::Fem(gpu_fem) = &gpu_plan.backend_plan else {
        panic!("GPU Floquet must retain the FEM source carrier");
    };
    assert_eq!(gpu_fem.mfem_device_string, None);
    assert_eq!(gpu_fem.gpu_device_index, Some(0));
    assert_eq!(
        gpu_plan.provenance.gpu_selection,
        source_gpu_plan.provenance.gpu_selection
    );
    let mut other_gpu = analysis_gpu.clone();
    other_gpu
        .problem_meta
        .runtime_metadata
        .get_mut("runtime_selection")
        .unwrap()["device_index"] = serde_json::json!(1);
    let mismatch = plan_floquet_stability_from_auto_oscillator_source(
        &other_gpu,
        &source_gpu,
        "orbit-2c",
        &source_gpu_plan,
        None,
    )
    .expect_err("a changed device request must be rejected before analysis");
    assert!(mismatch.reasons.iter().any(|r| r.contains("same strict GPU selection")));
    let mut wrong_device = source_gpu_plan.clone();
    if let fullmag_ir::BackendPlanIR::Fem(fem) = &mut wrong_device.backend_plan {
        fem.mfem_device_string = Some("cpu".into());
    }
    assert!(plan_floquet_stability_from_auto_oscillator_source(
        &analysis_gpu,
        &source_gpu,
        "orbit-2c",
        &wrong_device,
        None,
    )
    .is_err());
    assert!(
        plan_floquet_stability_from_auto_oscillator_source(
            &analysis,
            &source_gpu,
            "orbit-2c",
            &source_gpu_plan,
            None,
        )
        .is_err(),
        "CPU analysis must not consume a GPU source"
    );

    let mut mismatched = analysis.clone();
    mismatched
        .energy_terms
        .push(fullmag_ir::EnergyTermIR::Zeeman {
            b: [0.01, 0.0, 0.0],
        });
    let error = plan_floquet_stability_from_auto_oscillator_source(
        &mismatched,
        &source,
        "orbit-2c",
        &source_plan,
        None,
    )
    .expect_err("a modified field model must not borrow the source orbit");
    assert!(error
        .reasons
        .iter()
        .any(|reason| reason.contains("physical snapshot differs")));

    let mut nonzero_q = analysis.clone();
    if let fullmag_ir::StudyIR::FloquetStability { stability, .. } = &mut nonzero_q.study {
        stability.modulation_q_grid = vec![[1.0, 0.0, 0.0]];
    }
    let error = plan_floquet_stability_from_auto_oscillator_source(
        &nonzero_q,
        &source,
        "orbit-2c",
        &source_plan,
        None,
    )
    .expect_err("2C Floquet is restricted to Q=0");
    assert!(error
        .reasons
        .iter()
        .any(|reason| reason.contains("exactly one Q=0")));
}

#[test]
fn auto_oscillator_rejects_transverse_cpp_and_sot_envelopes() {
    let transverse = auto_oscillator_problem(auto_oscillator_cpp([1.0e10, 0.0, -2.0e11]));
    let error = plan(&transverse).expect_err("CPP source must equal signed J times unit normal");
    assert!(error.reasons.iter().any(|reason| reason.contains("parallel") || reason.contains("full signed vector")));

    let enveloped = auto_oscillator_problem(auto_oscillator_sot(Some(
        fullmag_ir::TimeEnvelopeIR::Constant { value: 1.0 },
    )));
    let error = plan(&enveloped).expect_err("auto-oscillator SOT must be a stationary signed scalar");
    assert!(error.reasons.iter().any(|reason| reason.contains("without envelope")));
}

fn mixed_marker_auto_oscillator_fem_plan(
    torque_kind: crate::spin_torque::AutoOscillatorTorqueKind,
) -> fullmag_ir::FemPlanIR {
    let mut fem = fullmag_ir::FemPlanIR::default();
    fem.mesh = fullmag_ir::MeshIR {
        mesh_name: "magnetic-plus-air".to_string(),
        nodes: vec![
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
            [3.0, 0.0, 0.0],
            [4.0, 0.0, 0.0],
            [3.0, 1.0, 0.0],
            [3.0, 0.0, 1.0],
        ],
        cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3], [4, 5, 6, 7]]),
        element_markers: vec![1, 0],
        facets: fullmag_ir::FemFacetConnectivityIR::empty(),
        boundary_markers: Vec::new(),
        periodic_boundary_pairs: Vec::new(),
        periodic_node_pairs: Vec::new(),
        per_domain_quality: std::collections::HashMap::new(),
    };
    let part = |id: &str, role, start: u32| fullmag_ir::FemMeshPartIR {
        id: id.to_string(),
        label: id.to_string(),
        role,
        object_id: Some(id.to_string()),
        geometry_id: None,
        material_id: None,
        element_selector: fullmag_ir::FemMeshPartSelector::ElementRange { start, count: 1 },
        boundary_face_selector: fullmag_ir::FemMeshPartSelector::BoundaryFaceRange {
            start: 0,
            count: 0,
        },
        node_selector: fullmag_ir::FemMeshPartSelector::NodeRange {
            start: start * 4,
            count: 4,
        },
        boundary_face_indices: Vec::new(),
        node_indices: Vec::new(),
        facet_global_ordinals: Vec::new(),
        bounds_min: None,
        bounds_max: None,
        parent_id: None,
    };
    fem.mesh_parts = vec![
        part("strip", fullmag_ir::FemMeshPartRole::MagneticObject, 0),
        part("air", fullmag_ir::FemMeshPartRole::Air, 1),
    ];
    fem.material.damping = 0.02;
    fem.precision = fullmag_ir::ExecutionPrecision::Double;
    fem.fe_order = 1;

    let target = Some(fullmag_ir::RegionRefIR {
        object_id: "strip".to_string(),
        region_id: None,
    });
    let mut contract = fullmag_ir::FemSpinTorquePlanIR {
        formula_version: match torque_kind {
            crate::spin_torque::AutoOscillatorTorqueKind::Slonczewski => {
                "slonczewski.fullmag.v2".to_string()
            }
            crate::spin_torque::AutoOscillatorTorqueKind::PrescribedSot => {
                "prescribed_sot.fullmag.v1".to_string()
            }
        },
        operator_version: None,
        realization_version: None,
        target,
        stack_normal: None,
        lande_g: None,
        active_node_mask: Some(vec![true, true, true, true, false, false, false, false]),
        active_element_mask: None,
        sot_current_density: None,
        sot_xi_dl: None,
        sot_xi_fl: None,
        sot_sigma: None,
        sot_thickness: None,
        sot_envelope: None,
        sot_drive: None,
    };
    match torque_kind {
        crate::spin_torque::AutoOscillatorTorqueKind::Slonczewski => {
            contract.realization_version =
                Some("slonczewski_thin_layer_homogenized.v1".to_string());
            contract.stack_normal = Some([0.0, 0.0, 1.0]);
            contract.active_element_mask = Some(vec![true, false]);
            fem.current_density = Some([0.0, 0.0, -2.0e11]);
        }
        crate::spin_torque::AutoOscillatorTorqueKind::PrescribedSot => {
            contract.sot_current_density = Some(-2.0e11);
            contract.sot_xi_dl = Some(0.1);
            contract.sot_xi_fl = Some(0.0);
            contract.sot_sigma = Some([0.0, 1.0, 0.0]);
            contract.sot_thickness = Some(1.0e-9);
            contract.sot_drive = Some(fullmag_ir::PrescribedSotV1DriveIR::SignedScalar {
                current_density_apm2: -2.0e11,
                sigma_hat: [0.0, 1.0, 0.0],
                envelope: None,
            });
        }
    }
    fem.spin_torque_contract = Some(contract);
    fem
}

#[test]
fn auto_oscillator_rejects_resolved_mechanics_before_native_execution() {
    let planned = plan(&fem_shared_domain_ir_for_magnetoelastic())
        .expect("static strain is valid for regular FEM");
    let BackendPlanIR::Fem(strain) = planned.backend_plan else {
        panic!("expected FEM plan with prescribed strain");
    };
    let kind = crate::spin_torque::AutoOscillatorTorqueKind::Slonczewski;
    let mut cpp = mixed_marker_auto_oscillator_fem_plan(kind);
    assert!(validate_resolved_auto_oscillator_plan(&cpp, -2.0e11, kind).is_ok());
    cpp.mechanics = Some(strain.mechanics.expect("mechanical plan"));
    assert!(validate_resolved_auto_oscillator_plan(&cpp, -2.0e11, kind)
        .unwrap_err()
        .contains("mechanics"));
    cpp.mechanics = None;
    cpp.magnetoelastic = Some(strain.magnetoelastic.expect("magnetoelastic plan"));
    assert!(validate_resolved_auto_oscillator_plan(&cpp, -2.0e11, kind)
        .unwrap_err()
        .contains("magnetoelastic"));
}

#[test]
fn auto_oscillator_cpp_and_sot_masks_exclude_marker_zero_air() {
    let cpp = mixed_marker_auto_oscillator_fem_plan(
        crate::spin_torque::AutoOscillatorTorqueKind::Slonczewski,
    );
    assert!(validate_resolved_auto_oscillator_plan(
        &cpp,
        -2.0e11,
        crate::spin_torque::AutoOscillatorTorqueKind::Slonczewski,
    )
    .is_ok());
    assert_eq!(
        cpp.spin_torque_contract.as_ref().unwrap().active_element_mask,
        Some(vec![true, false])
    );
    assert_eq!(
        cpp.spin_torque_contract.as_ref().unwrap().active_node_mask,
        Some(vec![true, true, true, true, false, false, false, false])
    );

    let mut invalid_cpp = cpp;
    invalid_cpp
        .spin_torque_contract
        .as_mut()
        .unwrap()
        .active_element_mask = Some(vec![true, true]);
    assert!(validate_resolved_auto_oscillator_plan(
        &invalid_cpp,
        -2.0e11,
        crate::spin_torque::AutoOscillatorTorqueKind::Slonczewski,
    )
    .unwrap_err()
    .contains("nonmagnetic element"));

    let sot = mixed_marker_auto_oscillator_fem_plan(
        crate::spin_torque::AutoOscillatorTorqueKind::PrescribedSot,
    );
    assert!(validate_resolved_auto_oscillator_plan(
        &sot,
        -2.0e11,
        crate::spin_torque::AutoOscillatorTorqueKind::PrescribedSot,
    )
    .is_ok());
    assert_eq!(sot.current_density, None);
}

#[test]
fn fem_frequency_response_with_mesh_asset_plans_successfully() {
    let ir = fem_frequency_response_mesh_asset_problem();

    let planned = plan(&ir).expect("FEM frequency response mesh asset should plan");
    match planned.backend_plan {
        BackendPlanIR::FemFrequencyResponse(fem) => {
            assert_eq!(fem.mesh_name, "strip");
            assert_eq!(fem.frequencies_hz.values_hz, vec![1.0e9, 2.0e9]);
            assert_eq!(fem.excitation.field_au_per_m, [0.0, 0.0, 1.0]);
            assert_eq!(fem.excitation.phase_rad, 0.375);
            assert!(fem.enable_exchange);
            assert!(!fem.enable_demag);
            assert_eq!(
                fem.operator.kind,
                fullmag_ir::EigenOperatorIR::LinearizedLlg
            );
        }
        other => panic!("expected FemFrequencyResponse plan, got {other:?}"),
    }
}

#[test]
fn fem_frequency_response_carries_m5_equilibrium_provenance_from_runtime_metadata() {
    let mut ir = fem_frequency_response_mesh_asset_problem();
    ir.problem_meta.runtime_metadata.insert(
        "frequency_response_m5_equilibrium_provenance".to_string(),
        serde_json::json!({
            "schema_version": "fem_frequency_domain_equilibrium_provenance.v1",
            "acceptance_gate": "M5_static_pbc_demag_equilibrium",
            "accepted": true,
            "source_kind": "m5_static_pbc_demag_equilibrium",
            "source_artifact_root": ".fullmag/reports/fem-static-pbc-demag-equilibrium-runtime/artifacts",
            "equilibrium_field_path": "m_final.json",
            "seam_diagnostics_path": "diagnostics/fem_static_pbc_demag_seams.v1.json",
            "z_padding_report_path": "reports/z_padding_validation.v1.json",
            "supercell_report_path": "reports/supercell_validation.v1.json",
            "magnetostatic_bc": "periodic_airbox_k0",
            "pbc_axes": ["x", "y"],
        }),
    );

    let planned =
        plan(&ir).expect("FEM frequency response with M5 equilibrium provenance should plan");
    match planned.backend_plan {
        BackendPlanIR::FemFrequencyResponse(fem) => {
            let provenance = fem
                .equilibrium_provenance
                .expect("M5 equilibrium provenance should be preserved in the backend plan");
            assert_eq!(
                provenance.schema_version,
                "fem_frequency_domain_equilibrium_provenance.v1"
            );
            assert_eq!(
                provenance.acceptance_gate,
                "M5_static_pbc_demag_equilibrium"
            );
            assert!(provenance.accepted);
            assert_eq!(provenance.source_kind, "m5_static_pbc_demag_equilibrium");
            assert_eq!(provenance.magnetostatic_bc, "periodic_airbox_k0");
            assert_eq!(provenance.pbc_axes, vec!["x".to_string(), "y".to_string()]);
        }
        other => panic!("expected FemFrequencyResponse plan, got {other:?}"),
    }
}

#[test]
fn fem_frequency_response_carries_solver_policy_into_backend_plan() {
    let mut ir = fem_frequency_response_mesh_asset_problem();
    if let fullmag_ir::StudyIR::FrequencyResponse { solver_policy, .. } = &mut ir.study {
        *solver_policy = Some(fullmag_ir::FrequencyResponseSolverPolicyIR {
            method: Some(fullmag_ir::FrequencyResponseSolverMethodIR::SchurReduced),
            preconditioner: Some(fullmag_ir::FrequencyResponsePreconditionerIR::BlockJacobi),
            rtol: Some(1.0e-2),
            max_iterations: Some(128),
            restart_iterations: Some(32),
        });
    }

    let planned = plan(&ir).expect("FEM frequency response with solver policy should plan");
    match planned.backend_plan {
        BackendPlanIR::FemFrequencyResponse(fem) => {
            let policy = fem
                .solver_policy
                .expect("frequency-response solver policy should be preserved");
            assert_eq!(policy.rtol, Some(1.0e-2));
            assert_eq!(
                policy.method,
                Some(fullmag_ir::FrequencyResponseSolverMethodIR::SchurReduced)
            );
            assert_eq!(
                policy.preconditioner,
                Some(fullmag_ir::FrequencyResponsePreconditionerIR::BlockJacobi)
            );
            assert_eq!(policy.max_iterations, Some(128));
            assert_eq!(policy.restart_iterations, Some(32));
        }
        other => panic!("expected FemFrequencyResponse plan, got {other:?}"),
    }
}

#[test]
fn fem_frequency_response_rejects_unsupported_production_slice_cases() {
    let mut demag = fem_frequency_response_mesh_asset_problem();
    demag.energy_terms = vec![
        fullmag_ir::EnergyTermIR::Exchange,
        fullmag_ir::EnergyTermIR::Demag {
            realization: fullmag_ir::RequestedFemDemagIR::FredkinKoehler,
        },
    ];
    if let fullmag_ir::StudyIR::FrequencyResponse { operator, .. } = &mut demag.study {
        operator.include_demag = true;
    }
    let planned = plan(&demag).expect("CPU frequency-response demag should plan");
    match planned.backend_plan {
        BackendPlanIR::FemFrequencyResponse(fem) => {
            assert!(fem.enable_demag);
            assert_eq!(
                fem.demag_realization,
                Some(fullmag_ir::ResolvedFemDemagIR::FredkinKoehler)
            );
            assert_eq!(fem.requested_device, fullmag_ir::ExecutionDevice::Cpu);
        }
        other => panic!("expected FemFrequencyResponse plan, got {other:?}"),
    }

    let mut gpu_demag = demag.clone();
    gpu_demag.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({"device": "gpu", "precision": "double"}),
    );
    let planned = plan(&gpu_demag).expect("GPU frequency-response demag should plan");
    match planned.backend_plan {
        BackendPlanIR::FemFrequencyResponse(fem) => {
            assert!(fem.enable_demag);
            assert_eq!(
                fem.demag_realization,
                Some(fullmag_ir::ResolvedFemDemagIR::FredkinKoehler)
            );
            assert_eq!(fem.requested_device, fullmag_ir::ExecutionDevice::Gpu);
        }
        other => panic!("expected FemFrequencyResponse plan, got {other:?}"),
    }

    let mut shared_domain = fem_frequency_response_mesh_asset_problem();
    let geometry_assets = shared_domain
        .geometry_assets
        .as_mut()
        .expect("test problem should carry FEM mesh assets");
    let mut domain_mesh = geometry_assets
        .fem_mesh_assets
        .first()
        .and_then(|asset| asset.mesh.as_ref())
        .expect("test problem should carry an inline FEM mesh")
        .clone();
    domain_mesh.nodes.extend([
        [-2.0, -2.0, -2.0],
        [2.0, -2.0, -2.0],
        [-2.0, 2.0, -2.0],
        [-2.0, -2.0, 2.0],
    ]);
    domain_mesh.push_tet4_cell([4, 5, 6, 7]).unwrap();
    domain_mesh.element_markers.push(0);
    geometry_assets.fem_domain_mesh_asset = Some(fullmag_ir::FemDomainMeshAssetIR {
        mesh_source: None,
        mesh: Some(domain_mesh),
        region_markers: vec![fullmag_ir::FemDomainRegionMarkerIR {
            geometry_name: "strip".to_string(),
            marker: 1,
        }],
        object_region_markers: Vec::new(),
        build_report: None,
    });
    let planned = plan(&shared_domain)
        .expect("CPU no-demag shared-domain response should plan as a magnetic slice");
    match planned.backend_plan {
        BackendPlanIR::FemFrequencyResponse(fem) => {
            assert_eq!(fem.requested_device, fullmag_ir::ExecutionDevice::Cpu);
            assert_eq!(
                fem.domain_mesh_mode,
                fullmag_ir::FemDomainMeshModeIR::SharedDomainMeshWithAir
            );
            assert!(!fem.enable_demag);
        }
        other => panic!("expected FemFrequencyResponse plan, got {other:?}"),
    }

    let mut gpu_shared_domain_no_demag = shared_domain.clone();
    gpu_shared_domain_no_demag
        .problem_meta
        .runtime_metadata
        .insert(
            "runtime_selection".to_string(),
            serde_json::json!({"device": "gpu", "precision": "double"}),
        );
    let planned = plan(&gpu_shared_domain_no_demag)
        .expect("explicit GPU no-demag shared-domain response should plan as a magnetic slice");
    match planned.backend_plan {
        BackendPlanIR::FemFrequencyResponse(fem) => {
            assert_eq!(fem.requested_device, fullmag_ir::ExecutionDevice::Gpu);
            assert_eq!(
                fem.domain_mesh_mode,
                fullmag_ir::FemDomainMeshModeIR::SharedDomainMeshWithAir
            );
            assert!(!fem.enable_demag);
            assert_eq!(
                fem.magnetostatic_bc,
                fullmag_ir::MagnetostaticBoundaryConditionIR::Open
            );
        }
        other => panic!("expected FemFrequencyResponse plan, got {other:?}"),
    }

    let mut nonzero_k = fem_frequency_response_mesh_asset_problem();
    if let fullmag_ir::StudyIR::FrequencyResponse { k_sampling, .. } = &mut nonzero_k.study {
        *k_sampling = Some(fullmag_ir::KSamplingIR::Single {
            k_vector: [1.0e6, 0.0, 0.0],
        });
    }
    let err = plan(&nonzero_k).expect_err("nonzero-k response should be gated");
    assert!(err.reasons.iter().any(|reason| {
        reason.contains("supported frequency-domain slices")
            && reason
                .contains("nonzero-k Floquet/Bloch driven response requires spin_wave_bc=floquet")
    }));

    let mut periodic_without_pairs = fem_frequency_response_mesh_asset_problem();
    if let fullmag_ir::StudyIR::FrequencyResponse { spin_wave_bc, .. } =
        &mut periodic_without_pairs.study
    {
        *spin_wave_bc =
            fullmag_ir::SpinWaveBoundaryConditionIR::Config(fullmag_ir::SpinWaveBoundaryConfigIR {
                kind: fullmag_ir::SpinWaveBoundaryKindIR::Periodic,
                boundary_pair_id: Some("x_faces".to_string()),
                pair_ids: Vec::new(),
                phase_convention: fullmag_ir::PhaseConventionIR::default(),
                surface_anisotropy_ks: None,
                surface_anisotropy_axis: None,
            });
    }
    let err = plan(&periodic_without_pairs)
        .expect_err("periodic response without mesh pairs should gate");
    assert!(
        err.reasons
            .iter()
            .any(|reason| reason.contains("mesh.periodic_node_pairs")),
        "unexpected periodic-without-pairs rejection reasons: {:?}",
        err.reasons
    );

    let mut periodic = fem_frequency_response_mesh_asset_problem();
    let periodic_mesh = periodic
        .geometry_assets
        .as_mut()
        .and_then(|assets| assets.fem_mesh_assets.first_mut())
        .and_then(|asset| asset.mesh.as_mut())
        .expect("test problem should carry an inline FEM mesh");
    periodic_mesh.periodic_boundary_pairs = vec![
        fullmag_ir::MeshPeriodicBoundaryPairIR {
            pair_id: "x_faces".to_string(),
            source_marker: None,
            destination_marker: None,
            marker_a: 1,
            marker_b: 2,
            translation: Some([1.0, 0.0, 0.0]),
            tolerance: Some(1.0e-12),
            axis_hint: None,
            orientation: None,
            pairing_policy: None,
        },
        fullmag_ir::MeshPeriodicBoundaryPairIR {
            pair_id: "y_faces".to_string(),
            source_marker: None,
            destination_marker: None,
            marker_a: 3,
            marker_b: 4,
            translation: Some([0.0, 1.0, 0.0]),
            tolerance: Some(1.0e-12),
            axis_hint: None,
            orientation: None,
            pairing_policy: None,
        },
    ];
    periodic_mesh.periodic_node_pairs = vec![
        fullmag_ir::MeshPeriodicNodePairIR {
            pair_id: "x_faces".to_string(),
            node_a: 0,
            node_b: 1,
        },
        fullmag_ir::MeshPeriodicNodePairIR {
            pair_id: "y_faces".to_string(),
            node_a: 0,
            node_b: 2,
        },
    ];
    if let fullmag_ir::StudyIR::FrequencyResponse {
        spin_wave_bc,
        k_sampling,
        ..
    } = &mut periodic.study
    {
        *spin_wave_bc =
            fullmag_ir::SpinWaveBoundaryConditionIR::Config(fullmag_ir::SpinWaveBoundaryConfigIR {
                kind: fullmag_ir::SpinWaveBoundaryKindIR::Floquet,
                boundary_pair_id: None,
                pair_ids: vec!["x_faces".to_string(), "y_faces".to_string()],
                phase_convention: fullmag_ir::PhaseConventionIR::ExpMinusIKDotDeltaR,
                surface_anisotropy_ks: None,
                surface_anisotropy_axis: None,
            });
        *k_sampling = Some(fullmag_ir::KSamplingIR::Single {
            k_vector: [1.0e6, 0.0, 0.0],
        });
    }
    periodic.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({"device": "gpu", "precision": "double"}),
    );
    let planned =
        plan(&periodic).expect("nonzero-k Floquet no-demag response should plan for GPU execution");
    match planned.backend_plan {
        BackendPlanIR::FemFrequencyResponse(fem) => {
            assert_eq!(
                fem.spin_wave_bc.kind(),
                fullmag_ir::SpinWaveBoundaryKindIR::Floquet
            );
            assert!(
                fem.periodic_constraint_sets.iter().any(|constraint| {
                    constraint.unknown_family
                        == fullmag_ir::PeriodicUnknownFamilyIR::MagnetizationDynamic
                        && matches!(
                            constraint.phase_policy,
                            fullmag_ir::PeriodicPhasePolicyIR::BlochPhase { .. }
                        )
                }),
                "nonzero-k Floquet response should carry Bloch dynamic-magnetization constraints: {:?}",
                fem.periodic_constraint_sets
            );
        }
        other => panic!("expected FemFrequencyResponse plan, got {other:?}"),
    }

    let mut cpu_periodic = periodic.clone();
    cpu_periodic.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({"device": "cpu", "precision": "double"}),
    );
    let cpu_planned = plan(&cpu_periodic)
        .expect("nonzero-k Floquet no-demag response should plan for CPU execution");
    match cpu_planned.backend_plan {
        BackendPlanIR::FemFrequencyResponse(fem) => {
            assert_eq!(fem.requested_device, fullmag_ir::ExecutionDevice::Cpu);
            assert_eq!(
                fem.spin_wave_bc.kind(),
                fullmag_ir::SpinWaveBoundaryKindIR::Floquet
            );
            assert!(
                fem.periodic_constraint_sets.iter().any(|constraint| {
                    constraint.unknown_family
                        == fullmag_ir::PeriodicUnknownFamilyIR::MagnetizationDynamic
                        && matches!(
                            constraint.phase_policy,
                            fullmag_ir::PeriodicPhasePolicyIR::BlochPhase { .. }
                        )
                }),
                "CPU nonzero-k Floquet response should carry Bloch dynamic-magnetization constraints: {:?}",
                fem.periodic_constraint_sets
            );
        }
        other => panic!("expected CPU FemFrequencyResponse plan, got {other:?}"),
    }

    let mut floquet_demag = periodic.clone();
    floquet_demag.energy_terms = vec![
        fullmag_ir::EnergyTermIR::Exchange,
        fullmag_ir::EnergyTermIR::Demag {
            realization: fullmag_ir::RequestedFemDemagIR::PoissonRobin,
        },
    ];
    if let fullmag_ir::StudyIR::FrequencyResponse { operator, .. } = &mut floquet_demag.study {
        operator.include_demag = true;
    }
    let err = plan(&floquet_demag)
        .expect_err("nonzero-k Floquet dynamic-demag response requires a gated demag-k model");
    assert!(
        err.reasons.iter().any(|reason| {
            reason.contains("Floquet/Bloch dynamic demag")
                && reason.contains("magnetostatic_bc=floquet_airbox")
        }),
        "unexpected Floquet dynamic-demag rejection reasons: {:?}",
        err.reasons
    );

    let mut floquet_airbox_demag = fem_frequency_response_periodic_airbox_domain_problem();
    if let fullmag_ir::StudyIR::FrequencyResponse {
        spin_wave_bc,
        k_sampling,
        magnetostatic_bc,
        ..
    } = &mut floquet_airbox_demag.study
    {
        *spin_wave_bc =
            fullmag_ir::SpinWaveBoundaryConditionIR::Config(fullmag_ir::SpinWaveBoundaryConfigIR {
                kind: fullmag_ir::SpinWaveBoundaryKindIR::Floquet,
                boundary_pair_id: None,
                pair_ids: vec!["x_faces".to_string()],
                phase_convention: fullmag_ir::PhaseConventionIR::ExpMinusIKDotDeltaR,
                surface_anisotropy_ks: None,
                surface_anisotropy_axis: None,
            });
        *k_sampling = Some(fullmag_ir::KSamplingIR::Single {
            k_vector: [1.0e6, 0.0, 0.0],
        });
        *magnetostatic_bc = fullmag_ir::MagnetostaticBoundaryConditionIR::FloquetAirbox;
    }
    let err = plan(&floquet_airbox_demag)
        .expect_err("floquet_airbox remains gated until the demag-k operator exists");
    assert!(
        err.reasons.iter().any(|reason| {
            reason.contains("magnetostatic_bc=floquet_airbox")
                && reason.contains("demag-k operator is not implemented")
        }),
        "unexpected Floquet airbox rejection reasons: {:?}",
        err.reasons
    );

    floquet_airbox_demag.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({"device": "gpu", "precision": "double"}),
    );
    let planned = plan(&floquet_airbox_demag)
        .expect("forced-GPU floquet_airbox should reach the native unavailable artifact boundary");
    match planned.backend_plan {
        BackendPlanIR::FemFrequencyResponse(fem) => {
            assert_eq!(
                fem.spin_wave_bc.kind(),
                fullmag_ir::SpinWaveBoundaryKindIR::Floquet
            );
            assert_eq!(
                fem.magnetostatic_bc,
                fullmag_ir::MagnetostaticBoundaryConditionIR::FloquetAirbox
            );
            assert!(
                fem.periodic_constraint_sets.iter().any(|constraint| {
                    constraint.unknown_family
                        == fullmag_ir::PeriodicUnknownFamilyIR::MagnetizationDynamic
                        && matches!(
                            constraint.phase_policy,
                            fullmag_ir::PeriodicPhasePolicyIR::BlochPhase { .. }
                        )
                }),
                "forced-GPU floquet_airbox should retain delta_m Bloch constraints: {:?}",
                fem.periodic_constraint_sets
            );
            assert!(
                fem.periodic_constraint_sets.iter().any(|constraint| {
                    constraint.unknown_family
                        == fullmag_ir::PeriodicUnknownFamilyIR::MagnetostaticPotentialDynamic
                        && matches!(
                            constraint.phase_policy,
                            fullmag_ir::PeriodicPhasePolicyIR::BlochPhase { .. }
                        )
                }),
                "forced-GPU floquet_airbox should retain delta_phi Bloch constraints: {:?}",
                fem.periodic_constraint_sets
            );
        }
        other => panic!("expected FemFrequencyResponse plan, got {other:?}"),
    }

    if let fullmag_ir::StudyIR::FrequencyResponse {
        spin_wave_bc,
        k_sampling,
        ..
    } = &mut periodic.study
    {
        *spin_wave_bc =
            fullmag_ir::SpinWaveBoundaryConditionIR::Config(fullmag_ir::SpinWaveBoundaryConfigIR {
                kind: fullmag_ir::SpinWaveBoundaryKindIR::Floquet,
                boundary_pair_id: None,
                pair_ids: vec!["x_faces".to_string(), "y_faces".to_string()],
                phase_convention: fullmag_ir::PhaseConventionIR::ExpMinusIKDotDeltaR,
                surface_anisotropy_ks: None,
                surface_anisotropy_axis: None,
            });
        *k_sampling = Some(fullmag_ir::KSamplingIR::Single {
            k_vector: [0.0, 0.0, 0.0],
        });
    }
    let planned = plan(&periodic).expect("k=0 Floquet response should plan as static-periodic");
    match planned.backend_plan {
        BackendPlanIR::FemFrequencyResponse(fem) => {
            assert_eq!(
                fem.spin_wave_bc.kind(),
                fullmag_ir::SpinWaveBoundaryKindIR::Periodic
            );
            assert_eq!(fem.spin_wave_bc.boundary_pair_ids(), ["x_faces", "y_faces"]);
            assert!(
                fem.periodic_constraint_sets.iter().any(|constraint| {
                    constraint.unknown_family
                        == fullmag_ir::PeriodicUnknownFamilyIR::MagnetizationDynamic
                        && constraint.phase_policy == fullmag_ir::PeriodicPhasePolicyIR::ZeroPhase
                        && constraint.pair_ids == ["x_faces".to_string(), "y_faces".to_string()]
                }),
                "k=0 Floquet alias should plan zero-phase magnetic periodic constraints: {:?}",
                fem.periodic_constraint_sets
            );
        }
        other => panic!("expected FemFrequencyResponse plan, got {other:?}"),
    }
    if let fullmag_ir::StudyIR::FrequencyResponse {
        spin_wave_bc,
        k_sampling,
        ..
    } = &mut periodic.study
    {
        *spin_wave_bc =
            fullmag_ir::SpinWaveBoundaryConditionIR::Config(fullmag_ir::SpinWaveBoundaryConfigIR {
                kind: fullmag_ir::SpinWaveBoundaryKindIR::Periodic,
                boundary_pair_id: Some("x_faces".to_string()),
                pair_ids: Vec::new(),
                phase_convention: fullmag_ir::PhaseConventionIR::default(),
                surface_anisotropy_ks: None,
                surface_anisotropy_axis: None,
            });
        *k_sampling = Some(fullmag_ir::KSamplingIR::Single {
            k_vector: [0.0, 0.0, 0.0],
        });
    }
    let planned = plan(&periodic).expect("static-periodic k=0 driven response should plan");
    match planned.backend_plan {
        BackendPlanIR::FemFrequencyResponse(mut fem) => {
            assert_eq!(fem.mesh.periodic_node_pairs.len(), 2);
            assert_eq!(
                fem.spin_wave_bc.kind(),
                fullmag_ir::SpinWaveBoundaryKindIR::Periodic
            );
            fem.spin_wave_bc = fullmag_ir::SpinWaveBoundaryConditionIR::Config(
                fullmag_ir::SpinWaveBoundaryConfigIR {
                    kind: fullmag_ir::SpinWaveBoundaryKindIR::Floquet,
                    boundary_pair_id: None,
                    pair_ids: vec!["x_faces".to_string(), "y_faces".to_string()],
                    phase_convention: fullmag_ir::PhaseConventionIR::ExpMinusIKDotDeltaR,
                    surface_anisotropy_ks: None,
                    surface_anisotropy_axis: None,
                },
            );
            fem.k_sampling = Some(fullmag_ir::KSamplingIR::Single {
                k_vector: [1.0e6, 0.0, 0.0],
            });
            let constraint_sets = crate::fem::frequency_response_periodic_constraint_sets(&fem);
            let bloch_constraint = constraint_sets
                .iter()
                .find(|constraint| {
                    constraint.unknown_family
                        == fullmag_ir::PeriodicUnknownFamilyIR::MagnetizationDynamic
                        && matches!(
                            constraint.phase_policy,
                            fullmag_ir::PeriodicPhasePolicyIR::BlochPhase { .. }
                        )
                })
                .expect("Floquet response should emit a dynamic-magnetization Bloch constraint");
            assert_eq!(
                bloch_constraint.unknown_family,
                fullmag_ir::PeriodicUnknownFamilyIR::MagnetizationDynamic
            );
            let phase_loop = bloch_constraint
                .phase_loop_diagnostics
                .as_ref()
                .expect("Floquet constraint set should carry phase-loop diagnostics");
            assert_eq!(phase_loop.checked_loop_count, 1);
            assert!(phase_loop.max_phase_loop_residual_rad < 1.0e-12);
            match &bloch_constraint.phase_policy {
                fullmag_ir::PeriodicPhasePolicyIR::BlochPhase {
                    phase_convention,
                    k_vector_rad_per_m,
                    real_imag_mixing,
                } => {
                    assert_eq!(
                        *phase_convention,
                        fullmag_ir::PhaseConventionIR::ExpMinusIKDotDeltaR
                    );
                    assert_eq!(*k_vector_rad_per_m, [1.0e6, 0.0, 0.0]);
                    assert!(*real_imag_mixing);
                }
                other => panic!("expected BlochPhase periodic phase policy, got {other:?}"),
            }
        }
        other => panic!("expected FemFrequencyResponse plan, got {other:?}"),
    }

    let mut floquet = periodic;
    if let fullmag_ir::StudyIR::FrequencyResponse { spin_wave_bc, .. } = &mut floquet.study {
        *spin_wave_bc =
            fullmag_ir::SpinWaveBoundaryConditionIR::Config(fullmag_ir::SpinWaveBoundaryConfigIR {
                kind: fullmag_ir::SpinWaveBoundaryKindIR::Floquet,
                boundary_pair_id: Some("x_faces".to_string()),
                pair_ids: Vec::new(),
                phase_convention: fullmag_ir::PhaseConventionIR::default(),
                surface_anisotropy_ks: None,
                surface_anisotropy_axis: None,
            });
    }
    let planned = plan(&floquet).expect("gamma Floquet driven response should alias to Periodic");
    match planned.backend_plan {
        BackendPlanIR::FemFrequencyResponse(fem) => {
            assert_eq!(
                fem.spin_wave_bc.kind(),
                fullmag_ir::SpinWaveBoundaryKindIR::Periodic
            );
            assert_eq!(fem.spin_wave_bc.boundary_pair_ids(), ["x_faces"]);
            assert!(
                fem.periodic_constraint_sets.iter().any(|constraint| {
                    constraint.unknown_family
                        == fullmag_ir::PeriodicUnknownFamilyIR::MagnetizationDynamic
                        && constraint.phase_policy == fullmag_ir::PeriodicPhasePolicyIR::ZeroPhase
                        && constraint.pair_ids == ["x_faces".to_string()]
                }),
                "gamma Floquet alias should plan zero-phase x-face constraints: {:?}",
                fem.periodic_constraint_sets
            );
        }
        other => panic!("expected FemFrequencyResponse plan, got {other:?}"),
    }
}

#[test]
fn fem_frequency_response_periodic_airbox_magnetostatic_bc_requires_periodic_gamma_slice() {
    let mut free_bc = fem_frequency_response_mesh_asset_problem();
    if let fullmag_ir::StudyIR::FrequencyResponse {
        operator,
        magnetostatic_bc,
        ..
    } = &mut free_bc.study
    {
        operator.include_demag = true;
        *magnetostatic_bc = fullmag_ir::MagnetostaticBoundaryConditionIR::PeriodicAirboxK0;
    }
    free_bc.energy_terms = vec![
        fullmag_ir::EnergyTermIR::Exchange,
        fullmag_ir::EnergyTermIR::Demag {
            realization: fullmag_ir::RequestedFemDemagIR::PoissonRobin,
        },
    ];
    let err = plan(&free_bc).expect_err("periodic-airbox magnetostatics require periodic m");
    assert!(
        err.reasons.iter().any(|reason| {
            reason.contains("magnetostatic_bc=periodic_airbox_k0")
                && reason.contains("spin_wave_bc=periodic")
        }),
        "unexpected free-bc rejection reasons: {:?}",
        err.reasons
    );

    let mut nonzero_k = free_bc.clone();
    if let fullmag_ir::StudyIR::FrequencyResponse {
        spin_wave_bc,
        k_sampling,
        ..
    } = &mut nonzero_k.study
    {
        *spin_wave_bc =
            fullmag_ir::SpinWaveBoundaryConditionIR::Config(fullmag_ir::SpinWaveBoundaryConfigIR {
                kind: fullmag_ir::SpinWaveBoundaryKindIR::Periodic,
                boundary_pair_id: Some("x_faces".to_string()),
                pair_ids: Vec::new(),
                phase_convention: fullmag_ir::PhaseConventionIR::default(),
                surface_anisotropy_ks: None,
                surface_anisotropy_axis: None,
            });
        *k_sampling = Some(fullmag_ir::KSamplingIR::Single {
            k_vector: [1.0e6, 0.0, 0.0],
        });
    }
    let err = plan(&nonzero_k).expect_err("periodic-airbox k0 magnetostatics require gamma k");
    assert!(
        err.reasons.iter().any(|reason| {
            reason.contains("magnetostatic_bc=periodic_airbox_k0") && reason.contains("k=0")
        }),
        "unexpected nonzero-k rejection reasons: {:?}",
        err.reasons
    );
}

#[test]
fn fem_frequency_response_preserves_periodic_airbox_bc_through_eigen_proxy() {
    let ir = fem_frequency_response_periodic_airbox_domain_problem();
    let planned = plan(&ir).expect("periodic-airbox response must lower through its eigen proxy");
    match planned.backend_plan {
        BackendPlanIR::FemFrequencyResponse(fem) => assert_eq!(
            fem.magnetostatic_bc,
            fullmag_ir::MagnetostaticBoundaryConditionIR::PeriodicAirboxK0
        ),
        other => panic!("expected FemFrequencyResponse plan, got {other:?}"),
    }
}

#[test]
fn fem_frequency_response_periodic_airbox_plans_separate_periodic_constraint_sets() {
    let ir = fem_frequency_response_periodic_airbox_domain_problem();

    let planned = plan(&ir).expect("periodic-airbox k=0 response should lower to a P3 plan");
    match planned.backend_plan {
        BackendPlanIR::FemFrequencyResponse(fem) => {
            assert_eq!(
                fem.periodic_constraint_sets,
                vec![
                    fullmag_ir::PeriodicConstraintSetIR {
                        unknown_family: fullmag_ir::PeriodicUnknownFamilyIR::MagnetizationDynamic,
                        domain_scope: fullmag_ir::PeriodicDomainScopeIR::MagneticDomain,
                        pair_ids: vec!["x_faces".to_string()],
                        phase_policy: fullmag_ir::PeriodicPhasePolicyIR::ZeroPhase,
                        phase_loop_diagnostics: None,
                    },
                    fullmag_ir::PeriodicConstraintSetIR {
                        unknown_family:
                            fullmag_ir::PeriodicUnknownFamilyIR::MagnetostaticPotentialDynamic,
                        domain_scope: fullmag_ir::PeriodicDomainScopeIR::MagnetostaticDomainWithAir,
                        pair_ids: vec!["x_faces".to_string()],
                        phase_policy: fullmag_ir::PeriodicPhasePolicyIR::ZeroPhase,
                        phase_loop_diagnostics: None,
                    },
                ]
            );
        }
        other => panic!("expected FemFrequencyResponse plan, got {other:?}"),
    }
}

#[test]
fn fem_frequency_response_preserves_generated_frozen_domain_mesh_workflow_mode() {
    let mut ir = fem_frequency_response_periodic_airbox_domain_problem();
    ir.problem_meta.runtime_metadata.insert(
        "mesh_workflow".to_string(),
        serde_json::json!({
            "build_target": "domain",
            "domain_mesh_mode": "generated_frozen_magnetic_submesh",
        }),
    );

    let planned = plan(&ir).expect("periodic-airbox response should preserve mesh workflow");
    match planned.backend_plan {
        BackendPlanIR::FemFrequencyResponse(fem) => {
            assert_eq!(
                fem.domain_mesh_workflow_mode.as_deref(),
                Some("generated_frozen_magnetic_submesh")
            );
        }
        other => panic!("expected FemFrequencyResponse plan, got {other:?}"),
    }
}

#[test]
fn fem_frequency_response_floquet_airbox_plans_delta_phi_bloch_constraint_set() {
    let ir = fem_frequency_response_periodic_airbox_domain_problem();

    let planned = plan(&ir).expect("periodic-airbox k=0 response should lower to a P3 plan");
    match planned.backend_plan {
        BackendPlanIR::FemFrequencyResponse(mut fem) => {
            fem.spin_wave_bc = fullmag_ir::SpinWaveBoundaryConditionIR::Config(
                fullmag_ir::SpinWaveBoundaryConfigIR {
                    kind: fullmag_ir::SpinWaveBoundaryKindIR::Floquet,
                    boundary_pair_id: None,
                    pair_ids: vec!["x_faces".to_string()],
                    phase_convention: fullmag_ir::PhaseConventionIR::ExpMinusIKDotDeltaR,
                    surface_anisotropy_ks: None,
                    surface_anisotropy_axis: None,
                },
            );
            fem.k_sampling = Some(fullmag_ir::KSamplingIR::Single {
                k_vector: [1.0e6, 0.0, 0.0],
            });
            fem.magnetostatic_bc = fullmag_ir::MagnetostaticBoundaryConditionIR::FloquetAirbox;

            let constraint_sets = crate::fem::frequency_response_periodic_constraint_sets(&fem);
            let delta_phi_constraint = constraint_sets
                .iter()
                .find(|constraint| {
                    constraint.unknown_family
                        == fullmag_ir::PeriodicUnknownFamilyIR::MagnetostaticPotentialDynamic
                        && constraint.domain_scope
                            == fullmag_ir::PeriodicDomainScopeIR::MagnetostaticDomainWithAir
                })
                .expect(
                    "floquet_airbox should emit a dynamic magnetostatic-potential Bloch constraint",
                );

            assert_eq!(delta_phi_constraint.pair_ids, vec!["x_faces".to_string()]);
            match &delta_phi_constraint.phase_policy {
                fullmag_ir::PeriodicPhasePolicyIR::BlochPhase {
                    phase_convention,
                    k_vector_rad_per_m,
                    real_imag_mixing,
                } => {
                    assert_eq!(
                        *phase_convention,
                        fullmag_ir::PhaseConventionIR::ExpMinusIKDotDeltaR
                    );
                    assert_eq!(*k_vector_rad_per_m, [1.0e6, 0.0, 0.0]);
                    assert!(*real_imag_mixing);
                }
                other => panic!("expected BlochPhase periodic phase policy, got {other:?}"),
            }
        }
        other => panic!("expected FemFrequencyResponse plan, got {other:?}"),
    }
}

fn fem_frequency_response_mesh_asset_problem() -> ProblemIR {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = fullmag_ir::BackendTarget::Fem;
    ir.backend_policy.discretization_hints = Some(fullmag_ir::DiscretizationHintsIR {
        fdm: None,
        fem: Some(fullmag_ir::FemHintsIR {
            gpu_bb_preconditioner: None,
            order: 1,
            hmax: 2e-9,
            mesh: Some("meshes/unit_tet.msh".to_string()),
            demag_solver_policy: None,
        }),
        hybrid: None,
    });
    ir.geometry_assets = Some(fullmag_ir::GeometryAssetsIR {
        fdm_grid_assets: vec![],
        fem_mesh_assets: vec![fullmag_ir::FemMeshAssetIR {
            geometry_name: "strip".to_string(),
            mesh_source: Some("meshes/unit_tet.msh".to_string()),
            mesh: Some(fullmag_ir::MeshIR {
                mesh_name: "strip".to_string(),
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
            }),
        }],
        fem_domain_mesh_asset: None,
    });
    ir.energy_terms = vec![fullmag_ir::EnergyTermIR::Exchange];
    ir.study = fullmag_ir::StudyIR::FrequencyResponse {
        dynamics: ir.study.dynamics().clone(),
        operator: fullmag_ir::EigenOperatorConfigIR {
            kind: fullmag_ir::EigenOperatorIR::LinearizedLlg,
            include_demag: false,
        },
        equilibrium: fullmag_ir::EquilibriumSourceIR::Provided,
        k_sampling: Some(fullmag_ir::KSamplingIR::Single {
            k_vector: [0.0, 0.0, 0.0],
        }),
        normalization: fullmag_ir::FrequencyResponseNormalizationIR::UnitL2,
        damping_policy: fullmag_ir::EigenDampingPolicyIR::Include,
        spin_wave_bc: fullmag_ir::SpinWaveBoundaryConditionIR::default(),
        magnetostatic_bc: fullmag_ir::MagnetostaticBoundaryConditionIR::default(),
        excitation: fullmag_ir::FrequencyExcitationIR {
            field_au_per_m: [0.0, 0.0, 1.0],
            phase_rad: 0.375,
            spatial_profile: None,
        },
        frequencies_hz: fullmag_ir::FrequencySweepIR {
            values_hz: vec![1.0e9, 2.0e9],
        },
        solver_policy: None,
        sampling: fullmag_ir::SamplingIR {
            table_autosave: None,
            stage_autosave: None,
            outputs: vec![fullmag_ir::OutputIR::FrequencyResponseOutput {
                observable: fullmag_ir::FrequencyResponseOutputIR::SusceptibilityTensor,
            }],
        },
        include_mechanics: false,
        equilibrium_mechanics: None,
        mechanical_damping_policy: None,
    };
    ir
}

fn fem_frequency_response_periodic_airbox_domain_problem() -> ProblemIR {
    let mut ir = fem_frequency_response_mesh_asset_problem();
    let geometry_assets = ir
        .geometry_assets
        .as_mut()
        .expect("test problem should carry geometry assets");
    geometry_assets.fem_mesh_assets.clear();
    geometry_assets.fem_domain_mesh_asset = Some(fullmag_ir::FemDomainMeshAssetIR {
        mesh_source: None,
        mesh: Some(fullmag_ir::MeshIR {
            mesh_name: "periodic_airbox_strip".to_string(),
            nodes: vec![
                [0.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, 0.0, 1.0],
                [-1.0, -1.0, -1.0],
                [2.0, -1.0, -1.0],
                [-1.0, 2.0, -1.0],
                [-1.0, -1.0, 2.0],
            ],
            cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3], [4, 5, 6, 7]]),
            element_markers: vec![1, 0],
            facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![
                [0, 1, 2],
                [1, 2, 3],
                [4, 5, 6],
            ]),
            boundary_markers: vec![10, 11, 99],
            periodic_boundary_pairs: vec![fullmag_ir::MeshPeriodicBoundaryPairIR {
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
            }],
            periodic_node_pairs: vec![fullmag_ir::MeshPeriodicNodePairIR {
                pair_id: "x_faces".to_string(),
                node_a: 0,
                node_b: 1,
            }],
            per_domain_quality: std::collections::HashMap::new(),
        }),
        region_markers: vec![fullmag_ir::FemDomainRegionMarkerIR {
            geometry_name: "strip".to_string(),
            marker: 1,
        }],
        object_region_markers: Vec::new(),
        build_report: None,
    });
    if let Some(mesh) = geometry_assets
        .fem_domain_mesh_asset
        .as_mut()
        .and_then(|asset| asset.mesh.as_mut())
    {
        complete_test_airbox_boundaries(mesh);
    }
    ir.energy_terms = vec![
        fullmag_ir::EnergyTermIR::Exchange,
        fullmag_ir::EnergyTermIR::Demag {
            realization: fullmag_ir::RequestedFemDemagIR::PoissonRobin,
        },
    ];
    if let fullmag_ir::StudyIR::FrequencyResponse {
        operator,
        spin_wave_bc,
        magnetostatic_bc,
        ..
    } = &mut ir.study
    {
        operator.include_demag = true;
        *spin_wave_bc =
            fullmag_ir::SpinWaveBoundaryConditionIR::Config(fullmag_ir::SpinWaveBoundaryConfigIR {
                kind: fullmag_ir::SpinWaveBoundaryKindIR::Periodic,
                boundary_pair_id: Some("x_faces".to_string()),
                pair_ids: Vec::new(),
                phase_convention: fullmag_ir::PhaseConventionIR::default(),
                surface_anisotropy_ks: None,
                surface_anisotropy_axis: None,
            });
        *magnetostatic_bc = fullmag_ir::MagnetostaticBoundaryConditionIR::PeriodicAirboxK0;
    }
    ir
}

#[test]
fn fdm_frequency_response_remains_explicitly_not_executable() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = fullmag_ir::BackendTarget::Fdm;
    ir.study = fullmag_ir::StudyIR::FrequencyResponse {
        dynamics: ir.study.dynamics().clone(),
        operator: fullmag_ir::EigenOperatorConfigIR {
            kind: fullmag_ir::EigenOperatorIR::LinearizedLlg,
            include_demag: false,
        },
        equilibrium: fullmag_ir::EquilibriumSourceIR::Provided,
        k_sampling: Some(fullmag_ir::KSamplingIR::Single {
            k_vector: [0.0, 0.0, 0.0],
        }),
        normalization: fullmag_ir::FrequencyResponseNormalizationIR::UnitL2,
        damping_policy: fullmag_ir::EigenDampingPolicyIR::Include,
        spin_wave_bc: fullmag_ir::SpinWaveBoundaryConditionIR::default(),
        magnetostatic_bc: fullmag_ir::MagnetostaticBoundaryConditionIR::default(),
        excitation: fullmag_ir::FrequencyExcitationIR {
            field_au_per_m: [0.0, 0.0, 1.0],
            phase_rad: 0.0,
            spatial_profile: None,
        },
        frequencies_hz: fullmag_ir::FrequencySweepIR {
            values_hz: vec![1.0e9, 2.0e9],
        },
        solver_policy: None,
        sampling: fullmag_ir::SamplingIR {
            table_autosave: None,
            stage_autosave: None,
            outputs: vec![fullmag_ir::OutputIR::FrequencyResponseOutput {
                observable: fullmag_ir::FrequencyResponseOutputIR::SusceptibilityTensor,
            }],
        },
        include_mechanics: false,
        equilibrium_mechanics: None,
        mechanical_damping_policy: None,
    };

    let err = plan(&ir).expect_err("FDM frequency response is not executable");
    assert!(err.reasons.iter().any(|reason| {
        reason.contains("StudyIR::FrequencyResponse is not executable on backend='fdm'")
            && reason.contains("dense validation frequency-response path")
    }));
}

#[test]
fn frequency_response_planner_controls_do_not_validate_time_integrator_settings() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = fullmag_ir::BackendTarget::Fem;
    let dynamics = fullmag_ir::DynamicsIR::Llg {
        gyromagnetic_ratio: 2.211e5,
        integrator: "heun".to_string(),
        fixed_timestep: Some(1.0e-13),
        adaptive_timestep: Some(fullmag_ir::AdaptiveTimeStepIR {
            tolerance_mode: fullmag_ir::AdaptiveToleranceModeIR::Advanced,
            atol: 1.0e-6,
            rtol: 1.0e-6,
            dt_initial: Some(1.0e-13),
            dt_min: 1.0e-18,
            dt_max: Some(1.0e-12),
            safety: 0.9,
            growth_limit: 2.0,
            shrink_limit: 0.2,
            max_spin_rotation: None,
            norm_tolerance: None,
        }),
        field_refresh: None,
        mechanics: None,
    };
    ir.study = fullmag_ir::StudyIR::FrequencyResponse {
        dynamics,
        operator: fullmag_ir::EigenOperatorConfigIR {
            kind: fullmag_ir::EigenOperatorIR::LinearizedLlg,
            include_demag: true,
        },
        equilibrium: fullmag_ir::EquilibriumSourceIR::Provided,
        k_sampling: Some(fullmag_ir::KSamplingIR::Single {
            k_vector: [0.0, 0.0, 0.0],
        }),
        normalization: fullmag_ir::FrequencyResponseNormalizationIR::UnitL2,
        damping_policy: fullmag_ir::EigenDampingPolicyIR::Include,
        spin_wave_bc: fullmag_ir::SpinWaveBoundaryConditionIR::default(),
        magnetostatic_bc: fullmag_ir::MagnetostaticBoundaryConditionIR::default(),
        excitation: fullmag_ir::FrequencyExcitationIR {
            field_au_per_m: [0.0, 0.0, 1.0],
            phase_rad: 0.0,
            spatial_profile: None,
        },
        frequencies_hz: fullmag_ir::FrequencySweepIR {
            values_hz: vec![1.0e9, 2.0e9],
        },
        solver_policy: None,
        sampling: fullmag_ir::SamplingIR {
            table_autosave: None,
            stage_autosave: None,
            outputs: vec![fullmag_ir::OutputIR::FrequencyResponseOutput {
                observable: fullmag_ir::FrequencyResponseOutputIR::SusceptibilityTensor,
            }],
        },
        include_mechanics: false,
        equilibrium_mechanics: None,
        mechanical_damping_policy: None,
    };

    let mut errors = Vec::new();
    let controls = validate::planned_study_controls(&ir, BackendTarget::Fem, &mut errors);

    assert!(
        errors.is_empty(),
        "frequency response is a direct harmonic solve and must not fail planner controls on time-integrator-only settings: {errors:?}"
    );
    assert!(
        controls.integrator.is_none(),
        "frequency response is a direct harmonic solve and must not resolve a time integrator"
    );
}

#[test]
fn frequency_response_planner_controls_ignore_invalid_time_integrator_alias() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = fullmag_ir::BackendTarget::Fem;
    let dynamics = fullmag_ir::DynamicsIR::Llg {
        gyromagnetic_ratio: 2.211e5,
        integrator: "not-a-time-integrator-for-frequency-response".to_string(),
        fixed_timestep: None,
        adaptive_timestep: None,
        field_refresh: None,
        mechanics: None,
    };
    ir.study = fullmag_ir::StudyIR::FrequencyResponse {
        dynamics,
        operator: fullmag_ir::EigenOperatorConfigIR {
            kind: fullmag_ir::EigenOperatorIR::LinearizedLlg,
            include_demag: true,
        },
        equilibrium: fullmag_ir::EquilibriumSourceIR::Provided,
        k_sampling: Some(fullmag_ir::KSamplingIR::Single {
            k_vector: [0.0, 0.0, 0.0],
        }),
        normalization: fullmag_ir::FrequencyResponseNormalizationIR::UnitL2,
        damping_policy: fullmag_ir::EigenDampingPolicyIR::Include,
        spin_wave_bc: fullmag_ir::SpinWaveBoundaryConditionIR::default(),
        magnetostatic_bc: fullmag_ir::MagnetostaticBoundaryConditionIR::default(),
        excitation: fullmag_ir::FrequencyExcitationIR {
            field_au_per_m: [0.0, 0.0, 1.0],
            phase_rad: 0.0,
            spatial_profile: None,
        },
        frequencies_hz: fullmag_ir::FrequencySweepIR {
            values_hz: vec![1.0e9],
        },
        solver_policy: None,
        sampling: fullmag_ir::SamplingIR {
            table_autosave: None,
            stage_autosave: None,
            outputs: vec![fullmag_ir::OutputIR::FrequencyResponseOutput {
                observable: fullmag_ir::FrequencyResponseOutputIR::SusceptibilityTensor,
            }],
        },
        include_mechanics: false,
        equilibrium_mechanics: None,
        mechanical_damping_policy: None,
    };

    let mut errors = Vec::new();
    let controls = validate::planned_study_controls(&ir, BackendTarget::Fem, &mut errors);

    assert!(
        errors.is_empty(),
        "frequency response planner controls must ignore time-integrator-only aliases: {errors:?}"
    );
    assert!(
        controls.integrator.is_none(),
        "frequency response must keep time integrator non-applicable even when an invalid alias is present"
    );
}

// ---------------------------------------------------------------------------
// Commit 7 — acceptance tests for build contract invariants
// ---------------------------------------------------------------------------

#[test]
fn fem_plan_fails_when_shared_domain_requested_but_no_domain_mesh_asset() {
    // study_universe + mesh_workflow build_target=domain but no fem_domain_mesh_asset
    // → the Commit 4 invariant in plan_fem() should reject this.
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fem;
    ir.problem_meta.runtime_metadata.insert(
        "study_universe".to_string(),
        serde_json::json!({
            "mode": "manual",
            "size": [8.0, 6.0, 4.0],
            "center": [0.0, 0.0, 0.0],
        }),
    );
    ir.problem_meta.runtime_metadata.insert(
        "mesh_workflow".to_string(),
        serde_json::json!({
            "build_target": "domain",
            "domain_mesh_mode": "generated_shared_domain_mesh",
        }),
    );
    ir.energy_terms = vec![fullmag_ir::EnergyTermIR::Exchange];
    ir.backend_policy.discretization_hints = Some(fullmag_ir::DiscretizationHintsIR {
        fdm: Some(fullmag_ir::FdmHintsIR {
            cell: [2e-9, 2e-9, 5e-9],
            default_cell: None,
            per_magnet: None,
            demag: None,
            boundary_correction: None,
            boundary_phi_floor: None,
            boundary_delta_min: None,
            projection_policy: None,
        }),
        fem: Some(fullmag_ir::FemHintsIR {
            gpu_bb_preconditioner: None,
            order: 1,
            hmax: 2e-9,
            mesh: None,
            demag_solver_policy: None,
        }),
        hybrid: None,
    });
    // Per-object mesh but NO shared domain mesh asset
    ir.geometry_assets = Some(fullmag_ir::GeometryAssetsIR {
        fdm_grid_assets: vec![],
        fem_mesh_assets: vec![fullmag_ir::FemMeshAssetIR {
            geometry_name: "strip".to_string(),
            mesh_source: None,
            mesh: Some(fullmag_ir::MeshIR {
                mesh_name: "strip".to_string(),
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
            }),
        }],
        fem_domain_mesh_asset: None,
    });

    let error = plan(&ir)
        .expect_err("shared-domain mesh requested with no fem_domain_mesh_asset should fail");
    assert!(
        error.reasons.iter().any(|reason| {
            reason.contains("shared-domain FEM mesh")
                || reason.contains("study.build_domain_mesh()")
        }),
        "expected error to mention shared-domain or build_domain_mesh, got: {:?}",
        error.reasons,
    );
}

#[test]
fn fem_plan_succeeds_when_shared_domain_has_domain_mesh_asset() {
    // Same setup as above but WITH a fem_domain_mesh_asset → should succeed
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fem;
    ir.air_box_policy = Some(fullmag_ir::AirBoxPolicyIR {
        boundary_marker: Some(99),
        ..Default::default()
    });
    ir.problem_meta.runtime_metadata.insert(
        "study_universe".to_string(),
        serde_json::json!({
            "mode": "manual",
            "size": [8.0, 6.0, 4.0],
            "center": [0.0, 0.0, 0.0],
        }),
    );
    ir.problem_meta.runtime_metadata.insert(
        "mesh_workflow".to_string(),
        serde_json::json!({
            "build_target": "domain",
            "domain_mesh_mode": "generated_shared_domain_mesh",
        }),
    );
    ir.energy_terms = vec![
        fullmag_ir::EnergyTermIR::Exchange,
        fullmag_ir::EnergyTermIR::Demag {
            realization: fullmag_ir::RequestedFemDemagIR::Auto,
        },
    ];
    ir.backend_policy.discretization_hints = Some(fullmag_ir::DiscretizationHintsIR {
        fdm: Some(fullmag_ir::FdmHintsIR {
            cell: [2e-9, 2e-9, 5e-9],
            default_cell: None,
            per_magnet: None,
            demag: None,
            boundary_correction: None,
            boundary_phi_floor: None,
            boundary_delta_min: None,
            projection_policy: None,
        }),
        fem: Some(fullmag_ir::FemHintsIR {
            gpu_bb_preconditioner: None,
            order: 1,
            hmax: 2e-9,
            mesh: None,
            demag_solver_policy: None,
        }),
        hybrid: None,
    });
    ir.geometry_assets = Some(fullmag_ir::GeometryAssetsIR {
        fdm_grid_assets: vec![],
        fem_mesh_assets: vec![fullmag_ir::FemMeshAssetIR {
            geometry_name: "strip".to_string(),
            mesh_source: None,
            mesh: Some(fullmag_ir::MeshIR {
                mesh_name: "strip".to_string(),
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
            }),
        }],
        // Provide the shared domain mesh asset
        fem_domain_mesh_asset: Some(fullmag_ir::FemDomainMeshAssetIR {
            mesh: Some(fullmag_ir::MeshIR {
                mesh_name: "shared_domain".to_string(),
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
                facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![[0, 1, 2], [4, 5, 6]]),
                boundary_markers: vec![1, 99],
                periodic_boundary_pairs: Vec::new(),
                periodic_node_pairs: Vec::new(),
                per_domain_quality: std::collections::HashMap::new(),
            }),
            region_markers: vec![fullmag_ir::FemDomainRegionMarkerIR {
                marker: 1,
                geometry_name: "strip".to_string(),
            }],
            mesh_source: None,
            object_region_markers: Vec::new(),
            build_report: None,
        }),
    });
    if let Some(mesh) = ir
        .geometry_assets
        .as_mut()
        .and_then(|assets| assets.fem_domain_mesh_asset.as_mut())
        .and_then(|asset| asset.mesh.as_mut())
    {
        complete_test_airbox_boundaries(mesh);
    }

    let result = plan(&ir);
    assert!(
        result.is_ok(),
        "plan should succeed when fem_domain_mesh_asset is provided, but got: {:?}",
        result.err(),
    );
    match result.unwrap().backend_plan {
        BackendPlanIR::Fem(fem) => {
            assert!(
                fem.mesh_parts.len() >= 2,
                "shared-domain should produce at least magnetic + air parts, got {}",
                fem.mesh_parts.len(),
            );
        }
        other => panic!("expected FEM plan, got {other:?}"),
    }
}

// ------------------------------------------------------------------
// Regression tests for audit findings (2026-04-08)
// ------------------------------------------------------------------

/// Homogeneous multi-body (same material) must still emit region_materials
/// so the runner can distinguish magnetic markers from air.
#[test]
fn fem_plan_homogeneous_multi_body_populates_region_materials() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fem;
    ir.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({"device": "cuda", "device_index": 0}),
    );

    // Add a second body with the SAME material (Py)
    ir.geometry.entries.push(GeometryEntryIR::Box {
        name: "second_geom".to_string(),
        size: [1.0, 1.0, 1.0],
    });
    ir.regions.push(fullmag_ir::RegionIR {
        name: "second".to_string(),
        geometry: "second_geom".to_string(),
    });
    ir.magnets.push(fullmag_ir::MagnetIR {
        object_id: None,
        name: "second".to_string(),
        region: "second".to_string(),
        material: "Py".to_string(), // same as the first body
        initial_magnetization: Some(InitialMagnetizationIR::Uniform {
            value: [0.0, 1.0, 0.0],
        }),
        absorbing_boundary: None,
    });
    ir.geometry_assets = Some(fullmag_ir::GeometryAssetsIR {
        fdm_grid_assets: vec![],
        fem_mesh_assets: vec![
            fullmag_ir::FemMeshAssetIR {
                geometry_name: "strip".to_string(),
                mesh_source: None,
                mesh: Some(fullmag_ir::MeshIR {
                    mesh_name: "strip".to_string(),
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
                }),
            },
            fullmag_ir::FemMeshAssetIR {
                geometry_name: "second_geom".to_string(),
                mesh_source: None,
                mesh: Some(fullmag_ir::MeshIR {
                    mesh_name: "second".to_string(),
                    nodes: vec![
                        [0.0, 0.0, 2.0],
                        [1.0, 0.0, 2.0],
                        [0.0, 1.0, 2.0],
                        [0.0, 0.0, 3.0],
                    ],
                    cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3]]),
                    element_markers: vec![1],
                    facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![[0, 1, 2]]),
                    boundary_markers: vec![1],
                    periodic_boundary_pairs: Vec::new(),
                    periodic_node_pairs: Vec::new(),
                    per_domain_quality: std::collections::HashMap::new(),
                }),
            },
        ],
        fem_domain_mesh_asset: None,
    });

    let planned = plan(&ir).expect("homogeneous multi-body FEM should plan on CUDA");
    let BackendPlanIR::Fem(fem) = planned.backend_plan else {
        panic!("expected FEM plan");
    };
    // Even though material is the same, region_materials must be populated
    // for 2 magnetic bodies so the runner can distinguish them from air.
    assert_eq!(
        fem.region_materials.len(),
        2,
        "homogeneous multi-body must still emit region_materials, got {}: {:?}",
        fem.region_materials.len(),
        fem.region_materials,
    );
}

/// Reorder must preserve per_domain_quality from the original mesh.
#[test]
fn reorder_shared_domain_mesh_preserves_per_domain_quality() {
    let mut quality_map = std::collections::HashMap::new();
    quality_map.insert(
        1u32,
        fullmag_ir::MeshQualityIR {
            n_elements: 1,
            sicn_min: 0.5,
            sicn_max: 0.9,
            sicn_mean: 0.7,
            sicn_p5: 0.55,
            sicn_histogram: vec![],
            gamma_min: 0.4,
            gamma_mean: 0.6,
            gamma_histogram: vec![],
            volume_min: 1e-27,
            volume_max: 2e-27,
            volume_mean: 1.5e-27,
            volume_std: 0.5e-27,
            avg_quality: 0.7,
        },
    );

    let mesh = MeshIR {
        mesh_name: "quality_test".to_string(),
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
        facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![[0, 1, 2], [4, 5, 6]]),
        boundary_markers: vec![1, 99],
        periodic_boundary_pairs: Vec::new(),
        periodic_node_pairs: Vec::new(),
        per_domain_quality: quality_map,
    };
    let region_markers = vec![FemDomainRegionMarkerIR {
        geometry_name: "obj".to_string(),
        marker: 1,
    }];

    let (reordered, _segments, _parts) =
        crate::mesh::reorder_shared_domain_mesh(&mesh, &region_markers, false)
            .expect("reorder should succeed");
    assert!(
        !reordered.per_domain_quality.is_empty(),
        "per_domain_quality must be preserved after reorder",
    );
    assert!(
        reordered.per_domain_quality.contains_key(&1),
        "quality for marker 1 must survive reorder",
    );
    assert_eq!(
        reordered.per_domain_quality[&1].sicn_mean, 0.7,
        "quality metrics must stay unchanged",
    );
}

/// Merge must carry forward per_domain_quality from sub-meshes.
#[test]
fn merge_multibody_mesh_preserves_per_domain_quality() {
    let mut q1 = std::collections::HashMap::new();
    q1.insert(
        1u32,
        fullmag_ir::MeshQualityIR {
            n_elements: 1,
            sicn_min: 0.5,
            sicn_max: 0.9,
            sicn_mean: 0.7,
            sicn_p5: 0.55,
            sicn_histogram: vec![],
            gamma_min: 0.4,
            gamma_mean: 0.6,
            gamma_histogram: vec![],
            volume_min: 1e-27,
            volume_max: 2e-27,
            volume_mean: 1.5e-27,
            volume_std: 0.5e-27,
            avg_quality: 0.7,
        },
    );

    let mesh_a = MeshIR {
        mesh_name: "a".to_string(),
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
        per_domain_quality: q1,
    };
    let mesh_b = MeshIR {
        mesh_name: "b".to_string(),
        nodes: vec![
            [0.0, 0.0, 2.0],
            [1.0, 0.0, 2.0],
            [0.0, 1.0, 2.0],
            [0.0, 0.0, 3.0],
        ],
        cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3]]),
        element_markers: vec![1],
        facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![[0, 1, 2]]),
        boundary_markers: vec![1],
        periodic_boundary_pairs: Vec::new(),
        periodic_node_pairs: Vec::new(),
        per_domain_quality: std::collections::HashMap::new(),
    };

    let meshes = vec![("obj_a".to_string(), mesh_a), ("obj_b".to_string(), mesh_b)];
    let (merged, _segments) = crate::mesh::merge_fem_meshes(&meshes).expect("merge should succeed");
    assert!(
        !merged.per_domain_quality.is_empty(),
        "per_domain_quality must be carried forward after merge",
    );
    assert!(
        merged.per_domain_quality.contains_key(&1),
        "quality for marker 1 must survive merge",
    );
}

/// FemDomainMeshAssetIR should accept an optional build_report field.
#[test]
fn fem_domain_mesh_asset_accepts_optional_build_report() {
    let asset = fullmag_ir::FemDomainMeshAssetIR {
        mesh_source: None,
        mesh: Some(fullmag_ir::MeshIR {
            mesh_name: "report_test".to_string(),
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
        }),
        region_markers: vec![],
        object_region_markers: Vec::new(),
        build_report: Some(fullmag_ir::FemSharedDomainBuildReportIR {
            build_mode: "component_aware".to_string(),
            fallbacks_triggered: Some(vec![]),
            effective_airbox_target: None,
            effective_airbox_hmax: Some(100e-9),
            effective_per_object_targets: std::collections::HashMap::new(),
            region_markers: vec![],
            object_region_markers: vec![],
            used_size_field_kinds: vec!["ComponentVolumeConstant".to_string()],
            size_fields_realized: vec![],
            operation_statuses: vec![],
            thin_film_diagnostics: vec![],
            degraded: false,
            authored_regions_count: None,
            realized_regions_count: None,
            magnetic_submesh_signatures: Vec::new(),
            selector_resolution: Vec::new(),
            orphan_entities: Vec::new(),
            rejected_element_types: Vec::new(),
            mixed_layer_topology_certificate: None,
            mixed_layer_topology_certificate_v2: None,
            mixed_layer_topology_certificate_v3: None,
            pure_prism_topology_certificate: None,
            mixed_topology_provenance: None,
            mesh_statistics: None,
        }),
    };
    assert!(asset.validate().is_ok());
    assert!(asset.build_report.is_some());
    let report = asset.build_report.unwrap();
    assert_eq!(report.build_mode, "component_aware");
    assert!(!report.degraded);

    // Also verify None works
    let asset_no_report = fullmag_ir::FemDomainMeshAssetIR {
        mesh_source: None,
        mesh: Some(fullmag_ir::MeshIR {
            mesh_name: "no_report".to_string(),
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
        }),
        region_markers: vec![],
        object_region_markers: Vec::new(),
        build_report: None,
    };
    assert!(asset_no_report.validate().is_ok());
    assert!(asset_no_report.build_report.is_none());
}

// ═══════════════════════════════════════════════════════════════════════════
// Boundary parameter passthrough regression tests
// ═══════════════════════════════════════════════════════════════════════════

#[test]
fn fdm_boundary_params_passthrough_phi_floor_and_delta_min() {
    let mut ir = ProblemIR::bootstrap_example();
    // Use a Cylinder geometry so boundary_correction SDF is available.
    ir.geometry.entries = vec![GeometryEntryIR::Cylinder {
        name: "disk".to_string(),
        radius: 50e-9,
        height: 6e-9,
        axis: [0.0, 0.0, 1.0],
    }];
    ir.regions[0].geometry = "disk".to_string();
    ir.backend_policy.discretization_hints = Some(DiscretizationHintsIR {
        fdm: Some(fullmag_ir::FdmHintsIR {
            cell: [2e-9, 2e-9, 2e-9],
            default_cell: None,
            per_magnet: None,
            demag: None,
            boundary_correction: Some("full".to_string()),
            boundary_phi_floor: Some(0.1),
            boundary_delta_min: Some(0.5e-9),
            projection_policy: None,
        }),
        fem: None,
        hybrid: None,
    });
    let plan = plan(&ir).expect("cylinder with boundary params should plan successfully");
    match &plan.backend_plan {
        BackendPlanIR::Fdm(fdm) => {
            assert_eq!(
                fdm.boundary_correction.as_deref(),
                Some("full"),
                "boundary_correction should pass through"
            );
            assert_eq!(
                fdm.boundary_phi_floor,
                Some(0.1),
                "boundary_phi_floor must not be dropped by the planner"
            );
            assert_eq!(
                fdm.boundary_delta_min,
                Some(0.5e-9),
                "boundary_delta_min must not be dropped by the planner"
            );
            assert!(
                fdm.boundary_geometry.is_some(),
                "boundary_geometry should be computed for Cylinder"
            );
        }
        _ => panic!("expected FDM plan"),
    }
}

#[test]
fn fdm_projected_rk_policy_is_resolved_into_backend_plan() {
    let mut ir = ProblemIR::bootstrap_example();
    let fdm = ir
        .backend_policy
        .discretization_hints
        .as_mut()
        .and_then(|hints| hints.fdm.as_mut())
        .expect("bootstrap example must provide FDM hints");
    fdm.projection_policy = Some(fullmag_ir::FdmProjectionPolicyIR::UnitSphere);

    let planned = plan(&ir).expect("explicit projected-RK policy should be plannable");
    let BackendPlanIR::Fdm(fdm_plan) = planned.backend_plan else {
        panic!("bootstrap example should resolve to an FDM plan");
    };
    assert_eq!(
        fdm_plan.projection_policy,
        Some(fullmag_ir::FdmProjectionPolicyIR::UnitSphere)
    );
}

#[test]
fn fdm_boundary_correction_rejects_geometry_without_supported_sdf() {
    for tier in ["volume", "full"] {
        let mut ir = ProblemIR::bootstrap_example();
        ir.geometry.entries = vec![GeometryEntryIR::Box {
            name: "box".to_string(),
            size: [100e-9, 50e-9, 10e-9],
        }];
        ir.regions[0].geometry = "box".to_string();
        ir.backend_policy.discretization_hints = Some(DiscretizationHintsIR {
            fdm: Some(fullmag_ir::FdmHintsIR {
                cell: [2e-9, 2e-9, 2e-9],
                default_cell: None,
                per_magnet: None,
                demag: None,
                boundary_correction: Some(tier.to_string()),
                boundary_phi_floor: None,
                boundary_delta_min: None,
                projection_policy: None,
            }),
            fem: None,
            hybrid: None,
        });

        let error = plan(&ir).expect_err("unsupported boundary SDF must fail closed");
        assert!(
            error
                .reasons
                .iter()
                .any(|reason| reason.contains("boundary_correction")
                    && reason.contains("does not have a supported SDF")),
            "tier={tier}, reasons={:?}",
            error.reasons
        );
    }
}

#[test]
fn fdm_translated_difference_keeps_boundary_sdf_realization() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.geometry.entries = vec![GeometryEntryIR::Difference {
        name: "ring".to_string(),
        base: Box::new(GeometryEntryIR::Cylinder {
            name: "outer".to_string(),
            radius: 50e-9,
            height: 6e-9,
            axis: [0.0, 0.0, 1.0],
        }),
        tool: Box::new(GeometryEntryIR::Translate {
            name: "offset_hole".to_string(),
            base: Box::new(GeometryEntryIR::Cylinder {
                name: "inner".to_string(),
                radius: 15e-9,
                height: 2e-9,
                axis: [0.0, 0.0, 1.0],
            }),
            by: [20e-9, 0.0, 0.0],
        }),
    }];
    ir.regions[0].geometry = "ring".to_string();
    ir.backend_policy.discretization_hints = Some(DiscretizationHintsIR {
        fdm: Some(fullmag_ir::FdmHintsIR {
            cell: [2e-9, 2e-9, 2e-9],
            default_cell: None,
            per_magnet: None,
            demag: None,
            boundary_correction: Some("full".to_string()),
            boundary_phi_floor: None,
            boundary_delta_min: None,
            projection_policy: None,
        }),
        fem: None,
        hybrid: None,
    });

    let plan = plan(&ir).expect("translated CSG with boundary correction should plan");
    let BackendPlanIR::Fdm(fdm) = plan.backend_plan else {
        panic!("expected FDM plan");
    };
    assert!(
        fdm.boundary_geometry.is_some(),
        "translated finite-cylinder CSG must retain a boundary SDF"
    );
}

#[test]
fn fdm_translated_base_boundary_sdf_matches_active_mask_coordinates() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.geometry.entries = vec![GeometryEntryIR::Translate {
        name: "shifted_pillar".to_string(),
        base: Box::new(GeometryEntryIR::Cylinder {
            name: "pillar".to_string(),
            radius: 20e-9,
            height: 4e-9,
            axis: [0.0, 0.0, 1.0],
        }),
        by: [20e-9, 0.0, 0.0],
    }];
    ir.regions[0].geometry = "shifted_pillar".to_string();
    ir.backend_policy.discretization_hints = Some(DiscretizationHintsIR {
        fdm: Some(fullmag_ir::FdmHintsIR {
            cell: [10e-9, 10e-9, 2e-9],
            default_cell: None,
            per_magnet: None,
            demag: None,
            boundary_correction: Some("full".to_string()),
            boundary_phi_floor: None,
            boundary_delta_min: None,
            projection_policy: None,
        }),
        fem: None,
        hybrid: None,
    });

    let plan = plan(&ir).expect("translated base with boundary correction should plan");
    let BackendPlanIR::Fdm(fdm) = plan.backend_plan else {
        panic!("expected FDM plan");
    };
    assert_eq!(fdm.origin_m, [0.0, -20e-9, -2e-9]);
    let serialized = serde_json::to_value(&fdm).expect("FDM plan should serialize");
    assert_eq!(
        serialized["origin_m"],
        serde_json::json!([0.0, -20e-9, -2e-9])
    );
    let boundary = fdm
        .boundary_geometry
        .expect("translated base must retain SDF");
    let active_mask = fdm
        .active_mask
        .expect("cylinder should have an active mask");
    let active_index = active_mask
        .iter()
        .position(|active| *active)
        .expect("translated cylinder should contain active cells");
    assert!(
        boundary.volume_fraction[active_index] > 0.0,
        "boundary volume fraction must be non-zero wherever translated active mask is set"
    );
}

#[test]
fn fdm_translated_single_grid_asset_matches_multilayer_origin() {
    let mut ir = ProblemIR::bootstrap_example();
    let translation = [30e-9, -10e-9, 4e-9];
    ir.geometry.entries = vec![GeometryEntryIR::Translate {
        name: "shifted_asset".to_string(),
        base: Box::new(GeometryEntryIR::Box {
            name: "asset_base".to_string(),
            size: [4e-9, 4e-9, 2e-9],
        }),
        by: translation,
    }];
    ir.regions[0].geometry = "shifted_asset".to_string();
    // FdmGridAssetIR origins are Cartesian/world-space coordinates.  The
    // translated geometry is already materialized before planner lowering.
    let asset_origin = [28e-9, -12e-9, 3e-9];
    ir.geometry_assets = Some(fullmag_ir::GeometryAssetsIR {
        fdm_grid_assets: vec![fullmag_ir::FdmGridAssetIR {
            geometry_name: "shifted_asset".to_string(),
            cells: [2, 2, 1],
            cell_size: [2e-9, 2e-9, 2e-9],
            origin: asset_origin,
            active_mask: vec![true, true, true, false],
        }],
        fem_mesh_assets: vec![],
        fem_domain_mesh_asset: None,
    });

    let planned = plan(&ir).expect("translated single-grid asset should plan");
    let BackendPlanIR::Fdm(single) = planned.backend_plan else {
        panic!("expected single-grid FDM plan");
    };
    assert_eq!(single.origin_m, asset_origin);
    let first_active_cell: [f64; 3] =
        std::array::from_fn(|axis| single.origin_m[axis] + 0.5 * single.cell_size[axis]);
    for (actual, expected) in first_active_cell.into_iter().zip([29e-9, -11e-9, 4e-9]) {
        assert!((actual - expected).abs() < 1e-21);
    }
    assert!(single.active_mask.as_ref().expect("asset mask")[0]);
    assert!(!single.active_mask.as_ref().expect("asset mask")[3]);
}

#[test]
fn cylinder_axis_controls_oriented_bounds_and_containment() {
    let cylinder = GeometryEntryIR::Cylinder {
        name: "oriented".to_string(),
        radius: 1.0,
        height: 4.0,
        axis: [1.0, 0.0, 0.0],
    };
    let shape = ir_to_shape(&cylinder).expect("cylinder should lower");
    let predicate = shape.compile().expect("cylinder should compile");
    let (min, max) = shape_local_bounds(&shape).expect("cylinder bounds should be analytic");
    assert_eq!(min, [-2.0, -1.0, -1.0]);
    assert_eq!(max, [2.0, 1.0, 1.0]);
    assert!(predicate.contains([1.5, 0.0, 0.0]).unwrap());
    assert!(!predicate.contains([0.0, 1.1, 0.0]).unwrap());

    let y_axis = GeometryEntryIR::Cylinder {
        name: "y_axis".to_string(),
        radius: 1.0,
        height: 4.0,
        axis: [0.0, 1.0, 0.0],
    };
    let y_shape = ir_to_shape(&y_axis).expect("y-axis cylinder should lower");
    let y_predicate = y_shape.compile().expect("y-axis cylinder should compile");
    let (y_min, y_max) = shape_local_bounds(&y_shape).expect("y-axis bounds should be analytic");
    assert_eq!(y_min, [-1.0, -2.0, -1.0]);
    assert_eq!(y_max, [1.0, 2.0, 1.0]);
    assert!(y_predicate.contains([0.0, 1.5, 0.0]).unwrap());
    assert!(!y_predicate.contains([1.1, 0.0, 0.0]).unwrap());

    let diagonal = GeometryEntryIR::Cylinder {
        name: "diagonal".to_string(),
        radius: 1.0,
        height: 4.0,
        axis: [1.0, 1.0, 1.0],
    };
    let diagonal_shape = ir_to_shape(&diagonal).expect("diagonal cylinder should lower");
    let diagonal_predicate = diagonal_shape
        .compile()
        .expect("diagonal cylinder should compile");
    let (diagonal_min, diagonal_max) =
        shape_local_bounds(&diagonal_shape).expect("diagonal bounds should be analytic");
    let extent = (1.0_f64 * (1.0_f64 - 1.0_f64 / 3.0_f64)
        + 4.0_f64 * 4.0_f64 / 4.0_f64 * (1.0_f64 / 3.0_f64))
        .sqrt();
    for component in diagonal_min.iter().chain(diagonal_max.iter()) {
        assert!((component.abs() - extent).abs() < 1e-12);
    }
    assert!(diagonal_predicate.contains([1.0, 1.0, 1.0]).unwrap());
    assert!(!diagonal_predicate.contains([2.0, -2.0, 0.0]).unwrap());
}

#[test]
fn cylinder_axis_lowering_rejects_zero_and_nonfinite_axes() {
    for axis in [[0.0, 0.0, 0.0], [f64::NAN, 0.0, 1.0]] {
        let cylinder = GeometryEntryIR::Cylinder {
            name: "invalid_axis".to_string(),
            radius: 1.0,
            height: 2.0,
            axis,
        };
        let error = ir_to_shape(&cylinder).expect_err("invalid cylinder axis must fail closed");
        assert!(error.contains("cylinder axis"));
    }
}

#[test]
fn cylinder_axis_lowering_accepts_huge_finite_axis() {
    let cylinder = GeometryEntryIR::Cylinder {
        name: "huge_axis".to_string(),
        radius: 1.0,
        height: 4.0,
        axis: [1.0e308, 1.0e308, 0.0],
    };

    let shape = ir_to_shape(&cylinder).expect("huge finite cylinder axis must normalize");
    let predicate = shape.compile().expect("huge finite cylinder must compile");

    assert!(predicate.contains([1.0, 1.0, 0.0]).unwrap());
    assert!(!predicate.contains([1.0, -1.0, 0.0]).unwrap());
}

#[test]
fn fdm_boundary_params_none_when_not_set() {
    let ir = ProblemIR::bootstrap_example();
    let plan = plan(&ir).expect("bootstrap example should plan successfully");
    match &plan.backend_plan {
        BackendPlanIR::Fdm(fdm) => {
            assert!(fdm.boundary_phi_floor.is_none());
            assert!(fdm.boundary_delta_min.is_none());
            assert!(fdm.boundary_correction.is_none());
        }
        _ => panic!("expected FDM plan"),
    }
}

// ═══════════════════════════════════════════════════════════════════════════
// FDM PBC planner regression tests
// ═══════════════════════════════════════════════════════════════════════════

#[test]
fn fdm_pbc_demag_resolution_matrix_is_lane_independent() {
    let axes = [
        [AxisBoundary::Open, AxisBoundary::Open, AxisBoundary::Open],
        [
            AxisBoundary::Periodic,
            AxisBoundary::Open,
            AxisBoundary::Open,
        ],
        [
            AxisBoundary::Periodic,
            AxisBoundary::Periodic,
            AxisBoundary::Open,
        ],
        [
            AxisBoundary::Periodic,
            AxisBoundary::Periodic,
            AxisBoundary::Periodic,
        ],
    ];
    for device in [None, Some("cuda")] {
        for axis_set in axes {
            for demag in [
                FdmDemagPeriodicityIR::Open,
                FdmDemagPeriodicityIR::TruncatedImages,
            ] {
                let mut ir = ProblemIR::bootstrap_example();
                ir.energy_terms.push(EnergyTermIR::Demag {
                    realization: fullmag_ir::RequestedFemDemagIR::Auto,
                });
                if let Some(device) = device {
                    ir.problem_meta.runtime_metadata.insert(
                        "runtime_selection".to_string(),
                        serde_json::json!({"device": device, "device_index": 0}),
                    );
                }
                ir.pbc = Some(FdmPeriodicityIR {
                    axes: axis_set,
                    demag,
                    image_counts: Some([4, 4, 4]),
                });
                let result = plan(&ir);
                let has_periodic_axis = axis_set.iter().any(|axis| *axis == AxisBoundary::Periodic);
                if demag == FdmDemagPeriodicityIR::Open && has_periodic_axis {
                    let error = result.expect_err("periodic + open demag must fail closed");
                    assert!(
                        error.reasons.iter().any(|reason| {
                            reason.contains(
                                "FDM periodic demag requires pbc.demag='truncated_images'",
                            )
                        }),
                        "unexpected rejection for device={device:?}, axes={axis_set:?}: {:?}",
                        error.reasons
                    );
                } else {
                    let plan = result.expect("legal FDM PBC matrix case should plan");
                    assert!(matches!(plan.backend_plan, BackendPlanIR::Fdm(_)));
                }
            }
        }
    }
}

#[test]
fn fdm_cuda_fp32_periodic_exchange_is_capability_gated_until_parity() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.execution_precision = ExecutionPrecision::Single;
    ir.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({"device": "cuda", "device_index": 0}),
    );
    ir.pbc = Some(FdmPeriodicityIR {
        axes: [
            AxisBoundary::Periodic,
            AxisBoundary::Open,
            AxisBoundary::Open,
        ],
        demag: FdmDemagPeriodicityIR::Open,
        image_counts: None,
    });

    let error = plan(&ir).expect_err("unqualified CUDA FP32 periodic exchange must fail closed");
    assert!(error.reasons.iter().any(|reason| {
        reason.contains("single")
            && reason.contains("periodic axes")
            && reason.contains("FP32 seam exchange parity")
    }));
}

#[test]
fn fdm_cuda_fp32_resolves_complete_numeric_policy() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.execution_precision = ExecutionPrecision::Single;
    ir.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({"device": "cuda", "device_index": 0}),
    );

    let planned = plan(&ir).expect("bounded CUDA FP32 plan should resolve");
    let BackendPlanIR::Fdm(fdm) = planned.backend_plan else {
        panic!("expected a single-grid FDM plan");
    };
    assert_eq!(fdm.precision_policy.storage, ExecutionPrecision::Single);
    assert_eq!(fdm.precision_policy.compute, ExecutionPrecision::Single);
    assert_eq!(fdm.precision_policy.fft, ExecutionPrecision::Single);
    assert_eq!(fdm.precision_policy.reduction, ExecutionPrecision::Double);
    assert_eq!(
        fdm.precision_policy.realization_id,
        fullmag_ir::FdmPrecisionPolicyIR::SINGLE_STORAGE_FP64_REDUCTION_REALIZATION_ID
    );
}

#[test]
fn fdm_cuda_rejects_authored_precision_policy_that_conflicts_with_precision() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.execution_precision = ExecutionPrecision::Single;
    ir.backend_policy.fdm_precision_policy = Some(fullmag_ir::FdmPrecisionPolicyIR::default());
    ir.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({"device": "cuda", "device_index": 0}),
    );

    let error = plan(&ir).expect_err("conflicting authored precision policy must fail closed");
    assert!(error.reasons.iter().any(|reason| {
        reason.contains("not a qualified realization")
            && reason.contains("fdm_precision_policy_mismatch")
    }));
}

#[test]
fn fdm_cuda_fp32_subcell_boundary_is_capability_gated_until_field_energy_parity() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.geometry.entries = vec![GeometryEntryIR::Cylinder {
        name: "disk".to_string(),
        radius: 50e-9,
        height: 6e-9,
        axis: [0.0, 0.0, 1.0],
    }];
    ir.regions[0].geometry = "disk".to_string();
    ir.backend_policy.execution_precision = ExecutionPrecision::Single;
    ir.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({"device": "cuda", "device_index": 0}),
    );
    ir.backend_policy.discretization_hints = Some(DiscretizationHintsIR {
        fdm: Some(fullmag_ir::FdmHintsIR {
            cell: [2e-9, 2e-9, 2e-9],
            default_cell: None,
            per_magnet: None,
            demag: None,
            boundary_correction: Some("full".to_string()),
            boundary_phi_floor: None,
            boundary_delta_min: None,
            projection_policy: None,
        }),
        fem: None,
        hybrid: None,
    });

    let error = plan(&ir).expect_err("unqualified CUDA FP32 T0/T1 must fail closed");
    assert!(error.reasons.iter().any(|reason| {
        reason.contains("execution_precision='single'")
            && reason.contains("boundary_correction='full'")
            && reason.contains("FP32 sub-cell field/energy parity")
    }));
}

fn fdm_multilayer_xy_periodic_bb_problem() -> ProblemIR {
    let mut ir = cuda_three_d_identity_multilayer_problem();
    let GeometryEntryIR::Translate { base, .. } = &mut ir.geometry.entries[1] else {
        panic!("expected translated upper object");
    };
    let GeometryEntryIR::Box { size, .. } = base.as_mut() else {
        panic!("expected upper box");
    };
    *size = [32e-9, 12e-9, 2e-9];
    ir.magnets[0].object_id = Some("film".into());
    ir.magnets[1].object_id = Some("upper".into());
    ir.energy_terms.push(EnergyTermIR::RotatedInterfacialDmi {
        d: 0.004,
        object_ids: Some(vec!["film".into()]),
    });
    ir.study = StudyIR::Relaxation {
        algorithm: RelaxationAlgorithmIR::ProjectedGradientBb,
        dynamics: None,
        stop: RelaxStopIR {
            torque_tolerance_apm: Some(1e-4),
            energy_tolerance_j: None,
            max_steps: Some(6000),
            max_relaxation_time_s: None,
        },
        sampling: ir.study.sampling().clone(),
        mechanics: None,
    };
    ir.pbc = Some(FdmPeriodicityIR {
        axes: [AxisBoundary::Periodic, AxisBoundary::Periodic, AxisBoundary::Open],
        demag: FdmDemagPeriodicityIR::TruncatedImages,
        image_counts: Some([2, 3, 0]),
    });
    ir
}

#[test]
fn fdm_multilayer_periodic_xy_lowers_aligned_fp64_cuda_bb() {
    let ir = fdm_multilayer_xy_periodic_bb_problem();
    let planned = plan(&ir).expect("centered XY periodic CUDA PG-BB should plan");
    let BackendPlanIR::FdmMultilayer(multilayer) = planned.backend_plan else {
        panic!("expected native multilayer plan");
    };
    let images = multilayer.resolved_periodic_images.as_ref().expect("resolved image policy");
    assert_eq!(images.padded_counts, [20, 10, 2]);
    assert_eq!(images.resolved_image_counts, [2, 3, 0]);
    assert_eq!(multilayer.layers[0].native_grid, [20, 10, 1]);
    assert_eq!(multilayer.layers[1].native_grid, [16, 6, 1]);
    assert_eq!(multilayer.layers[0].rotated_interfacial_dmi, Some(0.004));
    assert_eq!(multilayer.layers[1].rotated_interfacial_dmi, Some(0.0));
    assert_eq!(multilayer.relaxation.as_ref().unwrap().stop.max_steps, Some(6000));
    assert!(fdm_multilayer_projected_bb_error(&multilayer).is_some());
}

#[test]
fn fdm_multilayer_periodic_xy_rejects_other_lanes_and_periodic_z() {
    let periodic = fdm_multilayer_xy_periodic_bb_problem();
    let mut cpu = periodic.clone();
    cpu.problem_meta.runtime_metadata.insert(
        "runtime_selection".into(),
        serde_json::json!({"device": "cpu"}),
    );
    let mut single = periodic.clone();
    single.backend_policy.execution_precision = ExecutionPrecision::Single;
    let mut xyz = periodic.clone();
    xyz.pbc.as_mut().unwrap().axes[2] = AxisBoundary::Periodic;
    let mut llg = periodic.clone();
    llg.study = cuda_three_d_identity_multilayer_problem().study;
    for ir in [cpu, single, xyz, llg] {
        let error = plan(&ir).expect_err("only XY periodic FP64 CUDA PG-BB is supported");
        assert!(
            error.reasons.iter().any(|reason| reason.contains("multilayer periodic axes")),
            "{:?}",
            error.reasons,
        );
    }
}

#[test]
fn fdm_periodic_boundary_correction_fails_closed_until_seam_parity() {
    // T0 ("volume") now supports periodic seam wrapping via compute_boundary_geometry_periodic
    // on curved SDF geometries such as WrinkleShell.
    {
        let mut ir = ProblemIR::bootstrap_example();
        ir.geometry.entries[0] = GeometryEntryIR::WrinkleShell {
            name: "strip".to_string(),
            width: 200e-9,
            period_y: 40e-9,
            thickness: 20e-9,
            profile_expr: "20e-9 * exp(-(x*x) / (2.0 * (80e-9)**2))".to_string(),
            membrane_strain: 0.0,
            c13_over_c33: 0.25,
            z0: 0.0,
        };
        let fdm = ir
            .backend_policy
            .discretization_hints
            .as_mut()
            .and_then(|hints| hints.fdm.as_mut())
            .expect("bootstrap must carry FDM hints");
        fdm.cell = [10e-9, 10e-9, 10e-9];
        fdm.boundary_correction = Some("volume".to_string());
        ir.pbc = Some(FdmPeriodicityIR {
            axes: [
                AxisBoundary::Open,
                AxisBoundary::Periodic,
                AxisBoundary::Open,
            ],
            demag: FdmDemagPeriodicityIR::Open,
            image_counts: None,
        });
        let planned = plan(&ir).expect("periodic T0 ('volume') must plan with seam-aware apertures");
        let BackendPlanIR::Fdm(fdm_plan) = planned.backend_plan else {
            panic!("expected FDM plan");
        };
        assert_eq!(fdm_plan.boundary_correction.as_deref(), Some("volume"));
        assert!(fdm_plan.boundary_geometry.is_some());
    }

    // T1 ("full") remains fail-closed under PBC.
    {
        let mut ir = ProblemIR::bootstrap_example();
        let fdm = ir
            .backend_policy
            .discretization_hints
            .as_mut()
            .and_then(|hints| hints.fdm.as_mut())
            .expect("bootstrap must carry FDM hints");
        fdm.boundary_correction = Some("full".to_string());
        ir.pbc = Some(FdmPeriodicityIR {
            axes: [
                AxisBoundary::Periodic,
                AxisBoundary::Open,
                AxisBoundary::Open,
            ],
            demag: FdmDemagPeriodicityIR::Open,
            image_counts: None,
        });

        let error = plan(&ir).expect_err("periodic T1 ('full') must fail closed");
        assert!(error.reasons.iter().any(|reason| {
            reason.contains("boundary_correction")
                && reason.contains("full")
                && reason.contains("periodic")
        }));
    }
}

#[test]
fn fdm_pbc_with_exchange_plans() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.pbc = Some(FdmPeriodicityIR {
        axes: [
            AxisBoundary::Periodic,
            AxisBoundary::Open,
            AxisBoundary::Open,
        ],
        demag: FdmDemagPeriodicityIR::Open,
        image_counts: None,
    });
    let plan = plan(&ir).expect("FDM + PBC + exchange should plan");
    match &plan.backend_plan {
        BackendPlanIR::Fdm(fdm) => assert_eq!(fdm.periodicity, ir.pbc),
        _ => panic!("expected FDM plan"),
    }
}

#[test]
fn fdm_cpu_pbc_truncated_images_demag_plans() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.energy_terms.push(EnergyTermIR::Demag {
        realization: fullmag_ir::RequestedFemDemagIR::Auto,
    });
    ir.pbc = Some(FdmPeriodicityIR {
        axes: [
            AxisBoundary::Periodic,
            AxisBoundary::Periodic,
            AxisBoundary::Open,
        ],
        demag: FdmDemagPeriodicityIR::TruncatedImages,
        image_counts: Some([4, 4, 0]),
    });
    let plan = plan(&ir).expect("CPU FDM + PBC TruncatedImages demag should plan");
    match &plan.backend_plan {
        BackendPlanIR::Fdm(fdm) => {
            assert_eq!(
                fdm.periodicity.as_ref().and_then(|pbc| pbc.image_counts),
                Some([4, 4, 0])
            );
            let resolved = fdm
                .resolved_periodic_images
                .as_ref()
                .expect("planner must persist resolved periodic workspace cost");
            assert_eq!(resolved.resolved_image_counts, [4, 4, 0]);
            assert_eq!(resolved.padded_counts[0], u64::from(fdm.grid.cells[0]));
            assert_eq!(resolved.padded_counts[1], u64::from(fdm.grid.cells[1]));
            assert_eq!(resolved.padded_counts[2], u64::from(fdm.grid.cells[2]) * 2);
        }
        _ => panic!("expected FDM plan"),
    }
}

#[test]
fn fdm_rejects_fem_periodic_airbox_pbc_demag() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.energy_terms.push(EnergyTermIR::Demag {
        realization: fullmag_ir::RequestedFemDemagIR::Auto,
    });
    ir.pbc = Some(FdmPeriodicityIR {
        axes: [
            AxisBoundary::Periodic,
            AxisBoundary::Periodic,
            AxisBoundary::Open,
        ],
        demag: FdmDemagPeriodicityIR::PeriodicAirboxK0,
        image_counts: None,
    });

    let err = plan(&ir).expect_err("FDM must reject FEM periodic-airbox demag PBC");
    assert!(
        err.reasons
            .iter()
            .any(|reason| reason.contains("pbc.demag='periodic_airbox_k0'")),
        "unexpected FDM periodic-airbox rejection reasons: {:?}",
        err.reasons
    );
}

#[test]
fn fdm_cuda_pbc_truncated_images_demag_plans() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.energy_terms.push(EnergyTermIR::Demag {
        realization: fullmag_ir::RequestedFemDemagIR::Auto,
    });
    ir.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({"device": "cuda", "device_index": 0}),
    );
    ir.pbc = Some(FdmPeriodicityIR {
        axes: [
            AxisBoundary::Periodic,
            AxisBoundary::Periodic,
            AxisBoundary::Open,
        ],
        demag: FdmDemagPeriodicityIR::TruncatedImages,
        image_counts: Some([4, 4, 0]),
    });
    let plan = plan(&ir).expect("CUDA FDM + PBC TruncatedImages demag should plan");
    match &plan.backend_plan {
        BackendPlanIR::Fdm(fdm) => {
            assert_eq!(
                fdm.periodicity.as_ref().and_then(|pbc| pbc.image_counts),
                Some([4, 4, 0])
            );
            assert!(
                fdm.resolved_periodic_images.is_some(),
                "CUDA plan must carry the same resolved workspace contract"
            );
        }
        _ => panic!("expected FDM plan"),
    }
}

#[test]
fn fdm_cuda_pbc_dmi_plans() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.energy_terms.push(EnergyTermIR::BulkDmi { d: 1.0e-3 });
    ir.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({"device": "cuda", "device_index": 0}),
    );
    ir.pbc = Some(FdmPeriodicityIR {
        axes: [
            AxisBoundary::Periodic,
            AxisBoundary::Periodic,
            AxisBoundary::Periodic,
        ],
        demag: FdmDemagPeriodicityIR::Open,
        image_counts: None,
    });

    let plan = plan(&ir).expect("CUDA FDM + PBC DMI should plan");
    match &plan.backend_plan {
        BackendPlanIR::Fdm(fdm) => assert_eq!(fdm.periodicity, ir.pbc),
        _ => panic!("expected FDM plan"),
    }
}

#[test]
fn fdm_bulk_dmi_rejects_open_boundaries_until_natural_boundary_is_qualified() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.energy_terms.push(EnergyTermIR::BulkDmi { d: 1.0e-3 });

    let error = plan(&ir)
        .expect_err("open-boundary BulkDmi must not plan without its natural boundary condition");
    assert!(
        error.reasons.iter().any(|reason| {
            reason.contains("BulkDmi")
                && reason.contains("natural exchange+DMI free-surface boundary condition")
        }),
        "unexpected planner errors: {:?}",
        error.reasons
    );
}

#[test]
fn fdm_interfacial_dmi_accepts_non_z_normal_in_fp64_and_rejects_in_cuda_fp32() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.execution_precision = ExecutionPrecision::Double;
    ir.energy_terms.push(EnergyTermIR::InterfacialDmi {
        d: 1.0e-3,
        interface_normal: Some([1.0, 0.0, 0.0]),
        interface_normal_field: None,
    });

    let planned = plan(&ir).expect("FDM FP64 Bond-Moriya accepts arbitrary uniform normal");
    let BackendPlanIR::Fdm(fdm) = planned.backend_plan else {
        panic!("expected FDM plan");
    };
    assert_eq!(fdm.dmi_interface_normal, Some([1.0, 0.0, 0.0]));

    let mut ir_fp32 = ir.clone();
    ir_fp32.backend_policy.execution_precision = ExecutionPrecision::Single;
    ir_fp32.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({"requested_device": "gpu", "device": "gpu"}),
    );
    let err = plan(&ir_fp32).expect_err("forced FDM CUDA FP32 must reject non-+z iDMI normal");
    assert!(
        err.reasons
            .iter()
            .any(|reason| reason.contains("spatial_material_requires_fp64")),
        "unexpected planner errors: {:?}",
        err.reasons
    );
}

#[test]
fn fdm_rejects_spatial_dmi_material_fields_before_the_native_abi() {
    // Spatial bulk DMI field remains unexecutable before the native ABI.
    let mut ir = ProblemIR::bootstrap_example();
    ir.materials[0].dbulk_field = Some(vec![1.0e-3; 8]);
    let error = plan(&ir).expect_err("FDM must reject dbulk_field it cannot materialize");
    assert!(
        error
            .reasons
            .iter()
            .any(|reason| reason.contains("dbulk_field") && reason.contains("not executable")),
        "unexpected planner errors: {:?}",
        error.reasons
    );

    // Spatial interfacial DMI field is now lowered into Bond-Moriya dmi_vector_field in FP64,
    // and remains fail-closed under forced FP32 CUDA or mismatched length.
    let mut ir_fp32 = ProblemIR::bootstrap_example();
    ir_fp32.backend_policy.execution_precision = ExecutionPrecision::Single;
    ir_fp32.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({"requested_device": "gpu", "device": "gpu"}),
    );
    ir_fp32.materials[0].dind_field = Some(vec![1.0e-3; 3000]);
    let err_fp32 = plan(&ir_fp32).expect_err("FDM FP32 GPU must fail closed on spatial dind_field");
    assert!(
        err_fp32
            .reasons
            .iter()
            .any(|reason| {
                reason.contains("dind_field")
                    || reason.contains("spatial_material_requires_fp64")
                    || reason.contains("Double")
            }),
        "unexpected FP32 planner errors: {:?}",
        err_fp32.reasons
    );
}

#[test]
fn fdm_cuda_general_oersted_field_plans() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.geometry.entries[0] = GeometryEntryIR::Box {
        name: "wire".to_string(),
        size: [8e-9, 4e-9, 2e-9],
    };
    ir.regions[0].geometry = "wire".to_string();
    ir.current_modules.push(CurrentModuleIR::CurrentTransport {
        name: "drive".to_string(),
        model: CurrentTransportModelIR::PrescribedDensity,
        current_density: Some([1.0e10, 0.0, 0.0]),
        solve_region: Some("strip".to_string()),
        conductivity_s_per_m: None,
        coupling: TransportCouplingIR::OneWay,
        time_envelope: None,
        definition: None,
    });
    ir.energy_terms.push(EnergyTermIR::OerstedField {
        id: None,
        model: OerstedFieldModelIR::FromCurrentSolution,
        source: "drive".to_string(),
        realization: None,
    });
    ir.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({"device": "cuda", "device_index": 0}),
    );

    let plan = plan(&ir).expect("CUDA FDM generalized Oersted field should plan");
    match &plan.backend_plan {
        BackendPlanIR::Fdm(fdm) => {
            assert_eq!(
                fdm.oersted_realization,
                Some(OerstedRealization::BiotSavartMidpoint)
            );
            let field = fdm
                .oersted_field_xyz
                .as_ref()
                .expect("midpoint Oersted field should be lowered onto the FDM grid");
            assert_eq!(field.len(), fdm.initial_magnetization.len());
            assert!(field.iter().any(|value| *value != [0.0, 0.0, 0.0]));
        }
        _ => panic!("expected FDM plan"),
    }
}

#[test]
fn fdm_prescribed_zeeman_mask_antenna_plans_with_extra_geometry() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.geometry.entries.push(GeometryEntryIR::Translate {
        name: "antenna_box".to_string(),
        base: Box::new(GeometryEntryIR::Box {
            name: "antenna_box_base".to_string(),
            size: [50e-9, 1.0e-6, 10e-9],
        }),
        by: [0.0, 0.0, 0.0],
    });
    ir.current_modules
        .push(CurrentModuleIR::AntennaFieldSource {
            name: "center_microstrip".to_string(),
            model: AntennaFieldSourceModelIR::PrescribedZeemanMask,
            solver: None,
            antenna: None,
            drive: None,
            air_box_factor: None,
            object: Some("antenna_box".to_string()),
            field: Some(AntennaFieldIR {
                amplitude_b_t: 1.0e-3,
                direction: [0.0, 1.0, 0.0],
            }),
            spatial_profile: Some(AntennaSpatialProfileIR::Uniform),
            waveform: Some(TimeDependenceIR::SincPulse {
                cutoff_hz: 20.0e9,
                t0: 0.0,
                amplitude: 1.0,
            }),
        });
    let output = OutputIR::Field {
        name: "H_ant".to_string(),
        every_seconds: 1.0e-12,
    };
    match &mut ir.study {
        StudyIR::FieldOnly { .. } => panic!("magnetic fixture cannot use FieldOnly"),
        StudyIR::TimeEvolution { sampling, .. }
        | StudyIR::Relaxation { sampling, .. }
        | StudyIR::Eigenmodes { sampling, .. }
        | StudyIR::FrequencyResponse { sampling, .. }
        | StudyIR::Hysteresis { sampling, .. }
        | StudyIR::IvSweep { sampling, .. }
        | StudyIR::BiasCurrentSweep { sampling, .. }
        | StudyIR::RfFrequencySweep { sampling, .. }
        | StudyIR::NonlinearDispersion { sampling, .. }
        | StudyIR::FloquetStability { sampling, .. }
        | StudyIR::DispersiveNep { sampling, .. }
        | StudyIR::AntennaFieldSolve { sampling, .. } => sampling.outputs.push(output),
    }

    let plan = plan(&ir).expect("prescribed Zeeman antenna mask should plan");
    match &plan.backend_plan {
        BackendPlanIR::Fdm(fdm) => {
            assert_eq!(fdm.antenna_zeeman_masks.len(), 1);
            let mask = &fdm.antenna_zeeman_masks[0];
            assert_eq!(mask.source, "center_microstrip");
            assert_eq!(mask.object, "antenna_box");
            assert_eq!(mask.field_xyz.len(), fdm.initial_magnetization.len());
            assert!(mask.field_xyz.iter().any(|value| *value != [0.0, 0.0, 0.0]));
            assert!(matches!(
                mask.waveform,
                Some(TimeDependenceIR::SincPulse { .. })
            ));
        }
        _ => panic!("expected FDM plan"),
    }
}

#[test]
fn fdm_regional_field_drive_is_carried_as_canonical_plan_input() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.field_drives.push(RegionalFieldDriveIR {
        id: "pulse".to_string(),
        name: "Pulse".to_string(),
        kind: FieldDriveKindIR::Regional,
        enabled: true,
        target: FieldTargetIR::Global {},
        amplitude_b_t: 1.0e-3,
        direction: [0.0, 1.0, 0.0],
        spatial_profile: FieldSpatialProfileIR::Uniform {},
        waveform: TimeDependenceIR::SincPulse {
            cutoff_hz: 20.0e9,
            t0: 50.0e-12,
            amplitude: 1.0,
        },
        time_origin: FieldTimeOriginIR::StageLocal,
        activation: DriveActivationIR::AllTimeEvolution {},
        migration: None,
    });
    match &mut ir.study {
        StudyIR::FieldOnly { .. } => panic!("magnetic fixture cannot use FieldOnly"),
        StudyIR::TimeEvolution { sampling, .. }
        | StudyIR::Relaxation { sampling, .. }
        | StudyIR::Eigenmodes { sampling, .. }
        | StudyIR::FrequencyResponse { sampling, .. }
        | StudyIR::Hysteresis { sampling, .. }
        | StudyIR::IvSweep { sampling, .. }
        | StudyIR::BiasCurrentSweep { sampling, .. }
        | StudyIR::RfFrequencySweep { sampling, .. }
        | StudyIR::NonlinearDispersion { sampling, .. }
        | StudyIR::FloquetStability { sampling, .. }
        | StudyIR::DispersiveNep { sampling, .. }
        | StudyIR::AntennaFieldSolve { sampling, .. } => {
            sampling.outputs.push(OutputIR::Field {
                name: "H_drive".into(),
                every_seconds: 1e-12,
            });
            sampling.outputs.push(OutputIR::Scalar {
                name: "E_drive".into(),
                every_seconds: 1e-12,
            });
        }
    }

    let execution = plan(&ir).expect("canonical regional drive should plan on FDM");
    match execution.backend_plan {
        BackendPlanIR::Fdm(fdm) => {
            assert_eq!(fdm.field_drives, ir.field_drives);
            assert!(fdm.antenna_zeeman_masks.is_empty());
            assert_eq!(fdm.regional_field_drive_bases.len(), 1);
            let expected_h = 1.0e-3 / crate::util::MU0;
            for value in &fdm.regional_field_drive_bases[0].field_xyz {
                assert_eq!(*value, [0.0, expected_h, 0.0]);
            }
        }
        other => panic!("expected FDM plan, got {other:?}"),
    }
}

#[test]
fn fdm_regional_field_drive_activation_is_resolved_for_active_stage() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.problem_meta.runtime_metadata.insert(
        "study_pipeline".into(),
        serde_json::json!({"version":"study_pipeline.v1","nodes":[
            {"id":"relax","enabled":true}, {"id":"excite","enabled":true}
        ]}),
    );
    ir.problem_meta
        .runtime_metadata
        .insert("active_stage_id".into(), serde_json::json!("relax"));
    ir.problem_meta
        .runtime_metadata
        .insert("stage_start_time_s".into(), serde_json::json!(2e-12));
    ir.field_drives.push(RegionalFieldDriveIR {
        id: "excite-only".into(),
        name: "Excite only".into(),
        kind: FieldDriveKindIR::Regional,
        enabled: true,
        target: FieldTargetIR::Global {},
        amplitude_b_t: 1e-3,
        direction: [0.0, 1.0, 0.0],
        spatial_profile: FieldSpatialProfileIR::Uniform {},
        waveform: TimeDependenceIR::Constant,
        time_origin: FieldTimeOriginIR::StageLocal,
        activation: DriveActivationIR::StageIds {
            stage_ids: vec!["excite".into()],
        },
        migration: None,
    });
    let relaxed = plan(&ir).expect("inactive drive should plan");
    let BackendPlanIR::Fdm(relaxed) = relaxed.backend_plan else {
        panic!("expected FDM")
    };
    assert!(relaxed.field_drives.is_empty());
    assert!(relaxed.regional_field_drive_bases.is_empty());
    assert_eq!(relaxed.time_stage.active_stage_id.as_deref(), Some("relax"));
    assert_eq!(relaxed.time_stage.start_time_s, 2e-12);

    ir.problem_meta
        .runtime_metadata
        .insert("active_stage_id".into(), serde_json::json!("excite"));
    let excited = plan(&ir).expect("active drive should plan");
    let BackendPlanIR::Fdm(excited) = excited.backend_plan else {
        panic!("expected FDM")
    };
    assert_eq!(excited.field_drives.len(), 1);
    assert_eq!(excited.regional_field_drive_bases.len(), 1);
}

#[test]
fn all_time_evolution_drive_is_planned_only_for_time_evolution() {
    let mut ir = ProblemIR::bootstrap_example();
    let time_evolution = ir.study.clone();
    let sampling = ir.study.sampling().clone();
    ir.study = StudyIR::Relaxation {
        algorithm: RelaxationAlgorithmIR::ProjectedGradientBb,
        dynamics: None,
        stop: RelaxStopIR {
            torque_tolerance_apm: None,
            energy_tolerance_j: None,
            max_steps: Some(2),
            max_relaxation_time_s: None,
        },
        sampling,
        mechanics: None,
    };
    ir.field_drives.push(RegionalFieldDriveIR {
        id: "time-evolution-only".into(),
        name: "Time evolution only".into(),
        kind: FieldDriveKindIR::Regional,
        enabled: true,
        target: FieldTargetIR::Global {},
        amplitude_b_t: 1e-3,
        direction: [0.0, 1.0, 0.0],
        spatial_profile: FieldSpatialProfileIR::Uniform {},
        waveform: TimeDependenceIR::Constant,
        time_origin: FieldTimeOriginIR::StageLocal,
        activation: DriveActivationIR::AllTimeEvolution {},
        migration: None,
    });

    let relaxed = plan(&ir).expect("inactive drive should not invalidate relaxation");
    let BackendPlanIR::Fdm(relaxed) = relaxed.backend_plan else {
        panic!("expected FDM plan");
    };
    assert!(relaxed.field_drives.is_empty());
    assert!(relaxed.regional_field_drive_bases.is_empty());

    ir.study = time_evolution;
    let evolved = plan(&ir).expect("drive should be active during time evolution");
    let BackendPlanIR::Fdm(evolved) = evolved.backend_plan else {
        panic!("expected FDM plan");
    };
    assert_eq!(evolved.field_drives.len(), 1);
    assert_eq!(evolved.regional_field_drive_bases.len(), 1);
}

#[test]
fn fdm_regional_field_drive_rejects_abm3_without_exact_stage_time_contract() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.field_drives.push(RegionalFieldDriveIR {
        id: "pulse".into(),
        name: "Pulse".into(),
        kind: FieldDriveKindIR::Regional,
        enabled: true,
        target: FieldTargetIR::Global {},
        amplitude_b_t: 1e-3,
        direction: [0.0, 1.0, 0.0],
        spatial_profile: FieldSpatialProfileIR::Uniform {},
        waveform: TimeDependenceIR::SincPulse {
            cutoff_hz: 20e9,
            t0: 50e-12,
            amplitude: 1.0,
        },
        time_origin: FieldTimeOriginIR::StageLocal,
        activation: DriveActivationIR::AllTimeEvolution {},
        migration: None,
    });
    if let StudyIR::TimeEvolution {
        dynamics: DynamicsIR::Llg { integrator, .. },
        ..
    } = &mut ir.study
    {
        *integrator = "abm3".to_string();
    }

    let error = plan(&ir).expect_err("ABM3 drive must fail before runtime");
    assert!(error
        .reasons
        .iter()
        .any(|reason| reason.contains("ABM3") && reason.contains("RegionalFieldDrive")));
}

#[test]
fn fdm_cuda_regional_field_drive_is_plannable_for_native_runtime() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({"device": "cuda", "device_index": 0}),
    );
    ir.field_drives.push(RegionalFieldDriveIR {
        id: "drive".into(),
        name: "Drive".into(),
        kind: FieldDriveKindIR::Regional,
        enabled: true,
        target: FieldTargetIR::Global {},
        amplitude_b_t: 1e-3,
        direction: [0.0, 1.0, 0.0],
        spatial_profile: FieldSpatialProfileIR::Uniform {},
        waveform: TimeDependenceIR::Constant,
        time_origin: FieldTimeOriginIR::StageLocal,
        activation: DriveActivationIR::AllTimeEvolution {},
        migration: None,
    });
    let planned = plan(&ir).expect("CUDA FDM regional drive should reach native runtime");
    let fullmag_ir::BackendPlanIR::Fdm(fdm) = planned.backend_plan else {
        panic!("FDM plan");
    };
    assert_eq!(fdm.regional_field_drive_bases.len(), 1);
    let cell_count = fdm
        .grid
        .cells
        .iter()
        .map(|&value| value as usize)
        .product::<usize>();
    assert_eq!(
        fdm.regional_field_drive_bases[0].field_xyz.len(),
        cell_count
    );
}

fn fem_minimal_test_ir() -> ProblemIR {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fem;
    ir.backend_policy.discretization_hints = Some(fullmag_ir::DiscretizationHintsIR {
        fdm: None,
        fem: Some(fullmag_ir::FemHintsIR {
            gpu_bb_preconditioner: None,
            order: 1,
            hmax: 2e-9,
            mesh: None,
            demag_solver_policy: None,
        }),
        hybrid: None,
    });
    ir.geometry_assets = Some(fullmag_ir::GeometryAssetsIR {
        fdm_grid_assets: vec![],
        fem_mesh_assets: vec![],
        fem_domain_mesh_asset: Some(fullmag_ir::FemDomainMeshAssetIR {
            mesh_source: None,
            mesh: Some(fullmag_ir::MeshIR {
                mesh_name: "strip".to_string(),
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
            }),
            region_markers: vec![fullmag_ir::FemDomainRegionMarkerIR {
                geometry_name: "strip".to_string(),
                marker: 1,
            }],
            object_region_markers: Vec::new(),
            build_report: None,
        }),
    });
    ir
}

fn valid_mixed_certificate_asset_for_version(
    fingerprint_version: &str,
) -> fullmag_ir::FemDomainMeshAssetIR {
    use fullmag_ir::{
        FemCellMeshPartIR, FemCellTypeIR, FemConnectivityIR, FemFacetConnectivityIR,
        FemFacetRoleIR, FemFacetTypeIR, MeshIR,
    };

    let cells = vec![
        (
            FemCellTypeIR::Prism6,
            vec![0, 1, 2, 4, 5, 6],
            FemCellMeshPartIR::Magnetic,
            1,
        ),
        (
            FemCellTypeIR::Prism6,
            vec![0, 2, 3, 4, 6, 7],
            FemCellMeshPartIR::Magnetic,
            1,
        ),
        (
            FemCellTypeIR::Pyramid5,
            vec![1, 2, 6, 5, 8],
            FemCellMeshPartIR::TransitionAir,
            0,
        ),
        (
            FemCellTypeIR::Pyramid5,
            vec![0, 4, 7, 3, 9],
            FemCellMeshPartIR::TransitionAir,
            0,
        ),
        (
            FemCellTypeIR::Pyramid5,
            vec![2, 3, 7, 6, 10],
            FemCellMeshPartIR::TransitionAir,
            0,
        ),
        (
            FemCellTypeIR::Pyramid5,
            vec![0, 1, 5, 4, 11],
            FemCellMeshPartIR::TransitionAir,
            0,
        ),
        (
            FemCellTypeIR::Tet4,
            vec![4, 5, 6, 12],
            FemCellMeshPartIR::TransitionAir,
            0,
        ),
        (
            FemCellTypeIR::Tet4,
            vec![4, 6, 7, 12],
            FemCellMeshPartIR::TransitionAir,
            0,
        ),
        (
            FemCellTypeIR::Tet4,
            vec![0, 2, 1, 13],
            FemCellMeshPartIR::TransitionAir,
            0,
        ),
        (
            FemCellTypeIR::Tet4,
            vec![0, 3, 2, 13],
            FemCellMeshPartIR::TransitionAir,
            0,
        ),
        (
            FemCellTypeIR::Tet4,
            vec![1, 2, 8, 14],
            FemCellMeshPartIR::FarAir,
            0,
        ),
        (
            FemCellTypeIR::Tet4,
            vec![15, 17, 16, 18],
            FemCellMeshPartIR::FarAir,
            0,
        ),
        (
            FemCellTypeIR::Tet4,
            vec![19, 21, 20, 22],
            FemCellMeshPartIR::FarAir,
            0,
        ),
        (
            FemCellTypeIR::Tet4,
            vec![23, 25, 24, 26],
            FemCellMeshPartIR::FarAir,
            0,
        ),
    ];
    let mut cell_offsets = vec![0];
    let mut cell_nodes = Vec::new();
    for (_, nodes, _, _) in &cells {
        cell_nodes.extend(nodes);
        cell_offsets.push(cell_nodes.len() as u32);
    }
    let mut mesh = MeshIR {
        mesh_name: "mixed-certified-reorder".to_string(),
        nodes: vec![
            [-1.0, -1.0, -1.0],
            [1.0, -1.0, -1.0],
            [1.0, 1.0, -1.0],
            [-1.0, 1.0, -1.0],
            [-1.0, -1.0, 1.0],
            [1.0, -1.0, 1.0],
            [1.0, 1.0, 1.0],
            [-1.0, 1.0, 1.0],
            [2.0, 0.0, 0.0],
            [-2.0, 0.0, 0.0],
            [0.0, 2.0, 0.0],
            [0.0, -2.0, 0.0],
            [0.0, 0.0, 2.0],
            [0.0, 0.0, -2.0],
            [2.0, 0.0, -2.0],
            [-2.0, -2.0, -2.0],
            [2.0, 2.0, -2.0],
            [2.0, -2.0, 2.0],
            [-2.0, 1.0, 1.0],
            [-2.0, -2.0, -2.0],
            [2.0, 2.0, -2.0],
            [2.0, -2.0, 2.0],
            [-2.0, 1.0, 1.0],
            [-2.0, -2.0, -2.0],
            [2.0, 2.0, -2.0],
            [2.0, -2.0, 2.0],
            [-2.0, 0.875, 0.875],
        ],
        cells: FemConnectivityIR {
            types: cells.iter().map(|cell| cell.0).collect(),
            offsets: cell_offsets,
            nodes: cell_nodes,
            global_ordinals: (0..cells.len() as u64).collect(),
            mesh_parts: cells.iter().map(|cell| cell.2).collect(),
        },
        element_markers: cells.iter().map(|cell| cell.3).collect(),
        facets: FemFacetConnectivityIR::empty(),
        boundary_markers: Vec::new(),
        periodic_boundary_pairs: Vec::new(),
        periodic_node_pairs: Vec::new(),
        per_domain_quality: std::collections::HashMap::new(),
    };
    let local_faces: &[&[&[usize]]] = &[
        &[&[0, 2, 1], &[0, 1, 3], &[1, 2, 3], &[2, 0, 3]],
        &[
            &[0, 2, 1],
            &[3, 4, 5],
            &[0, 1, 4, 3],
            &[1, 2, 5, 4],
            &[2, 0, 3, 5],
        ],
        &[
            &[0, 3, 2, 1],
            &[0, 1, 4],
            &[1, 2, 4],
            &[2, 3, 4],
            &[3, 0, 4],
        ],
        &[
            &[0, 3, 2, 1],
            &[4, 5, 6, 7],
            &[0, 1, 5, 4],
            &[1, 2, 6, 5],
            &[2, 3, 7, 6],
            &[3, 0, 4, 7],
        ],
    ];
    let mut adjacency = BTreeMap::<Vec<u32>, Vec<(usize, u32)>>::new();
    for (ordinal, cell_type) in mesh.cells.types.iter().enumerate() {
        let family = match cell_type {
            FemCellTypeIR::Tet4 => local_faces[0],
            FemCellTypeIR::Prism6 => local_faces[1],
            FemCellTypeIR::Pyramid5 => local_faces[2],
            FemCellTypeIR::Hex8 => local_faces[3],
        };
        let nodes = mesh.cells.item_nodes(ordinal).unwrap();
        for face in family {
            let mut key = face.iter().map(|index| nodes[*index]).collect::<Vec<_>>();
            key.sort_unstable();
            adjacency
                .entry(key)
                .or_default()
                .push((ordinal, mesh.element_markers[ordinal]));
        }
    }
    let mut offsets = vec![0];
    for (face, owners) in adjacency {
        let role_marker = if owners.len() == 1 {
            Some((FemFacetRoleIR::Exterior, 3))
        } else if owners.len() == 2 && owners[0].1 != owners[1].1 {
            Some((FemFacetRoleIR::MaterialInterface, 2))
        } else {
            None
        };
        if let Some((role, marker)) = role_marker {
            mesh.facets.types.push(if face.len() == 3 {
                FemFacetTypeIR::Tri3
            } else {
                FemFacetTypeIR::Quad4
            });
            mesh.facets.roles.push(role);
            mesh.facets.nodes.extend(face);
            offsets.push(mesh.facets.nodes.len() as u32);
            mesh.boundary_markers.push(marker);
        }
    }
    mesh.facets.offsets = offsets;
    mesh.facets.global_ordinals = (0..mesh.facets.types.len() as u64).collect();
    let fingerprint = mesh
        .mixed_topology_fingerprint_for_version(fingerprint_version)
        .unwrap();
    let mut certificate: serde_json::Value = serde_json::from_str(
        r#"{
            "schema_version":"mixed_layer_topology_certificate.v1","certificate_status":"accepted",
            "requested_sweep_direction":"z","resolved_sweep_direction":"z",
            "requested_layer_count":1,"realized_layer_count":1,
            "magnetic_plane_coordinates_m":[-1.0,1.0],"plane_tolerance_m":2.0e-8,
            "transition_shell_thickness_m":1.0,"transition_shell_interface_tri3_count":1,
            "interface_marker":2,"outer_boundary_marker":3,
            "magnetic_bounds_min_m":[-1.0,-1.0,-1.0],"magnetic_bounds_max_m":[1.0,1.0,1.0],
            "airbox_bounds_min_m":[-2.0,-2.0,-2.0],"airbox_bounds_max_m":[2.0,2.0,2.0],
            "magnetic_bounds_relative_error":0.0,"airbox_bounds_relative_error":0.0,
            "cell_family_counts_by_marker":{"0":{"pyramid5":4,"tet4":8},"1":{"prism6":2}},
            "cell_family_counts_by_part":{"far_air":{"tet4":4},"magnetic":{"prism6":2},"transition_air":{"pyramid5":4,"tet4":4}},
            "facet_family_counts_by_role_marker":{"exterior:3":{"tri3":38},"material_interface:2":{"quad4":4,"tri3":4}},
            "jacobian_minima_m3_by_family":{"prism6":3.999999999999999,"pyramid5":0.20779754131836622,"tet4":4.0},
            "quality_metric":"mixed_topology_scaled_jacobian.v1",
            "scaled_jacobian_minima_by_family":{"prism6":0.7071067811865475,"pyramid5":0.7745966692414832,"tet4":0.40824829046386296},
            "scaled_jacobian_p05_by_family":{"prism6":0.7071067811865475,"pyramid5":0.7745966692414832,"tet4":0.40824829046386296},
            "magnetic_volume_m3":8.0,"expected_magnetic_volume_m3":8.0,
            "magnetic_relative_volume_error":0.0,"air_volume_m3":56.0,
            "shared_domain_volume_m3":64.0,"expected_shared_domain_volume_m3":64.0,
            "shared_domain_relative_volume_error":0.0,"marker_coverage_complete":true,
            "nonconforming_face_count":0,"orphan_face_count":0,"nonmanifold_face_count":0,
            "coincident_interface_face_count":0,"topology_fingerprint_version":"v3",
            "topology_fingerprint":"placeholder","gmsh_version":"4.15.2",
            "strategy":"shared_geo_extrusion_partitioned_pyramid_tet.v2","effective_gmsh_thread_count":1,
            "deterministic_inputs":{"algorithm_2d":6,"algorithm_3d":1,"element_order":1,"gmsh_version":"4.15.2","random_factor":0.0,"thread_count":1,"transition_partition":"cartesian_3x3x3_minus_magnetic_center","transition_volume_count":26,"pyramid_apex_optimizer":"bounded_per_apex_outward_scale_line_search","pyramid_apex_scale_step":0.001,"pyramid_apex_scale_max":1.25,"scaled_jacobian_p05_min":0.1},
            "fallbacks_triggered":[]
        }"#,
    )
    .unwrap();
    certificate["topology_fingerprint_version"] = serde_json::json!(fingerprint_version);
    certificate["topology_fingerprint"] = serde_json::json!(fingerprint);
    let certificate = serde_json::from_value(certificate).unwrap();
    let region_markers = vec![fullmag_ir::FemDomainRegionMarkerIR {
        geometry_name: "strip".to_string(),
        marker: 1,
    }];
    fullmag_ir::FemDomainMeshAssetIR {
        mesh_source: None,
        mesh: Some(mesh),
        region_markers: region_markers.clone(),
        object_region_markers: Vec::new(),
        build_report: Some(fullmag_ir::FemSharedDomainBuildReportIR {
            build_mode: "shared_domain".to_string(),
            fallbacks_triggered: Some(Vec::new()),
            effective_airbox_target: None,
            effective_airbox_hmax: None,
            effective_per_object_targets: std::collections::HashMap::new(),
            region_markers,
            object_region_markers: Vec::new(),
            used_size_field_kinds: Vec::new(),
            size_fields_realized: Vec::new(),
            operation_statuses: Vec::new(),
            thin_film_diagnostics: Vec::new(),
            magnetic_submesh_signatures: Vec::new(),
            selector_resolution: Vec::new(),
            orphan_entities: Vec::new(),
            rejected_element_types: Vec::new(),
            degraded: false,
            authored_regions_count: Some(1),
            realized_regions_count: Some(1),
            mixed_layer_topology_certificate: Some(certificate),
            mixed_layer_topology_certificate_v2: None,
            mixed_layer_topology_certificate_v3: None,
            pure_prism_topology_certificate: None,
            mixed_topology_provenance: None,
            mesh_statistics: None,
        }),
    }
}

fn valid_mixed_certificate_asset() -> fullmag_ir::FemDomainMeshAssetIR {
    valid_mixed_certificate_asset_for_version("v3")
}

fn python_mixed_certificate_asset_for_layers(layer_count: u32) -> fullmag_ir::FemDomainMeshAssetIR {
    let payload: serde_json::Value = serde_json::from_str(match layer_count {
        2 => include_str!(
            "../../fullmag-ir/tests/fixtures/mixed_layer_topology_certificate_v1_layers_2_python_golden.json"
        ),
        3 => include_str!(
            "../../fullmag-ir/tests/fixtures/mixed_layer_topology_certificate_v1_layers_3_python_golden.json"
        ),
        4 => include_str!(
            "../../fullmag-ir/tests/fixtures/mixed_layer_topology_certificate_v1_layers_4_python_golden.json"
        ),
        _ => panic!("layered Python fixture exists only for layer counts 2 through 4"),
    })
    .expect("layered mixed topology fixture must be valid JSON");
    let mesh: fullmag_ir::MeshIR = serde_json::from_value(payload["mesh"].clone())
        .expect("layered mixed topology mesh must deserialize");
    let certificate: fullmag_ir::MixedLayerTopologyCertificateV1IR =
        serde_json::from_value(payload["certificate"].clone())
            .expect("layered mixed topology certificate must deserialize");
    let region_markers = vec![fullmag_ir::FemDomainRegionMarkerIR {
        geometry_name: "strip".to_string(),
        marker: 1,
    }];
    fullmag_ir::FemDomainMeshAssetIR {
        mesh_source: None,
        mesh: Some(mesh),
        region_markers: region_markers.clone(),
        object_region_markers: Vec::new(),
        build_report: Some(fullmag_ir::FemSharedDomainBuildReportIR {
            build_mode: "shared_domain".to_string(),
            fallbacks_triggered: Some(Vec::new()),
            effective_airbox_target: None,
            effective_airbox_hmax: None,
            effective_per_object_targets: std::collections::HashMap::new(),
            region_markers,
            object_region_markers: Vec::new(),
            used_size_field_kinds: Vec::new(),
            size_fields_realized: Vec::new(),
            operation_statuses: Vec::new(),
            thin_film_diagnostics: Vec::new(),
            magnetic_submesh_signatures: Vec::new(),
            selector_resolution: Vec::new(),
            orphan_entities: Vec::new(),
            rejected_element_types: Vec::new(),
            degraded: false,
            authored_regions_count: Some(1),
            realized_regions_count: Some(1),
            mixed_layer_topology_certificate: Some(certificate),
            mixed_layer_topology_certificate_v2: None,
            mixed_layer_topology_certificate_v3: None,
            pure_prism_topology_certificate: None,
            mixed_topology_provenance: None,
            mesh_statistics: None,
        }),
    }
}

fn mixed_cpu_relaxation_ir(
    algorithm: fullmag_ir::RelaxationAlgorithmIR,
    demag_realization: fullmag_ir::RequestedFemDemagIR,
) -> ProblemIR {
    let mut ir = fem_minimal_test_ir();
    ir.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({"device": "cpu"}),
    );
    let dynamics = ir.study.dynamics().clone();
    let sampling = ir.study.sampling().clone();
    ir.energy_terms = vec![
        fullmag_ir::EnergyTermIR::Exchange,
        fullmag_ir::EnergyTermIR::Demag {
            realization: demag_realization,
        },
    ];
    ir.study = fullmag_ir::StudyIR::Relaxation {
        algorithm,
        dynamics: (algorithm == fullmag_ir::RelaxationAlgorithmIR::LlgOverdamped)
            .then_some(dynamics),
        stop: fullmag_ir::RelaxStopIR {
            torque_tolerance_apm: Some(1.0e-4),
            energy_tolerance_j: None,
            max_steps: Some(16),
            max_relaxation_time_s: None,
        },
        sampling,
        mechanics: None,
    };
    ir.geometry_assets
        .as_mut()
        .expect("geometry assets")
        .fem_domain_mesh_asset = Some(valid_mixed_certificate_asset());
    ir
}

#[test]
fn fem_planner_accepts_certified_mixed_p1_cpu_double_and_rebinds_packed_certificate() {
    for (algorithm, demag_realization) in [
        (
            fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb,
            fullmag_ir::RequestedFemDemagIR::PoissonRobin,
        ),
        (
            fullmag_ir::RelaxationAlgorithmIR::NonlinearCg,
            fullmag_ir::RequestedFemDemagIR::PoissonDirichlet,
        ),
        (
            fullmag_ir::RelaxationAlgorithmIR::LlgOverdamped,
            fullmag_ir::RequestedFemDemagIR::PoissonRobin,
        ),
        (
            fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb,
            fullmag_ir::RequestedFemDemagIR::Auto,
        ),
    ] {
        let ir = mixed_cpu_relaxation_ir(algorithm, demag_realization);
        let asset = ir
            .geometry_assets
            .as_ref()
            .and_then(|assets| assets.fem_domain_mesh_asset.as_ref())
            .expect("mixed fixture must carry a domain asset");
        asset
            .validate()
            .expect("mixed certificate fixture must be valid");
        let source_mesh = asset
            .mesh
            .as_ref()
            .expect("fixture must carry an inline mesh");
        let source_fingerprint = source_mesh.mixed_topology_fingerprint_v3().unwrap();
        let analysis = crate::mesh::analyze_shared_domain_mesh(source_mesh, &asset.region_markers)
            .expect("valid mixed fixture must be analyzable");
        let (packed_mesh, _, _) = crate::mesh::pack_mesh_by_analysis(source_mesh, &analysis)
            .expect("valid mixed fixture must be packable");
        assert_ne!(
            source_mesh.topology_fingerprint_v6(),
            packed_mesh.topology_fingerprint_v6()
        );
        ir.validate()
            .expect("problem with valid mixed certificate must pass IR validation");

        let planned = plan(&ir).expect("qualified mixed P1 CPU relaxation must plan");
        let BackendPlanIR::Fem(fem) = planned.backend_plan else {
            panic!("qualified mixed P1 relaxation must resolve to FEM");
        };
        if demag_realization == fullmag_ir::RequestedFemDemagIR::Auto {
            assert_eq!(
                fem.demag_realization,
                Some(fullmag_ir::ResolvedFemDemagIR::PoissonRobin),
                "mixed P1 auto demag must preserve requested intent and resolve to Poisson Robin",
            );
        }
        let final_fingerprint = fem.mesh.mixed_topology_fingerprint_v3().unwrap();
        assert_ne!(source_fingerprint, final_fingerprint);
        let report = fem
            .mesh_build_report
            .expect("qualified mixed P1 plan must preserve its build report");
        assert_eq!(report.fallbacks_triggered.as_deref(), Some([].as_slice()));
        assert!(!report.degraded);
        let certificate = report
            .mixed_layer_topology_certificate
            .expect("qualified mixed P1 plan must carry a final certificate");
        assert_eq!(certificate.topology_fingerprint, final_fingerprint);
        fullmag_ir::validate_mixed_layer_topology_certificate_against_mesh(&fem.mesh, &certificate)
            .expect("rebound certificate must validate against the final packed mesh");
        let provenance = report
            .mixed_topology_provenance
            .expect("qualified mixed P1 plan must bind requested and resolved intent");
        assert_eq!(
            provenance.requested_topology,
            fullmag_ir::FemMeshTopologyFamilyIR::MixedP1
        );
        assert_eq!(
            provenance.resolved_topology,
            fullmag_ir::FemMeshTopologyFamilyIR::MixedP1
        );
        assert_eq!(
            provenance.accepted_certificate_fingerprint,
            final_fingerprint
        );
        assert_eq!(
            provenance.requested_device,
            fullmag_ir::ExecutionDevice::Cpu
        );
        assert_eq!(
            provenance.capability_status,
            fullmag_ir::FemMixedTopologyCapabilityStatusIR::Implemented
        );
        assert_eq!(
            source_fingerprint,
            ir.geometry_assets
                .as_ref()
                .and_then(|assets| assets.fem_domain_mesh_asset.as_ref())
                .and_then(|asset| asset.mesh.as_ref())
                .as_ref()
                .expect("source asset remains present")
                .mixed_topology_fingerprint_v3()
                .unwrap(),
            "planning must pack a clone and never mutate the certified source asset",
        );
    }
}

#[test]
fn fem_planner_accepts_certified_cpu_and_gpu_exact_layer_matrix() {
    for device in ["cpu", "gpu"] {
        for layer_count in [1, 2, 3] {
            let mut ir = mixed_cpu_relaxation_ir(
                fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb,
                fullmag_ir::RequestedFemDemagIR::PoissonRobin,
            );
            ir.problem_meta.runtime_metadata.insert(
                "runtime_selection".to_string(),
                serde_json::json!({"device": device, "precision": "double"}),
            );
            let asset = if layer_count == 1 {
                valid_mixed_certificate_asset()
            } else {
                python_mixed_certificate_asset_for_layers(layer_count)
            };
            asset
                .validate()
                .expect("certified stacked prism fixture must bind to its certificate");
            ir.geometry_assets
                .as_mut()
                .expect("geometry assets")
                .fem_domain_mesh_asset = Some(asset);

            let planned = plan(&ir).unwrap_or_else(|error| {
                panic!(
                    "qualified {device} exact layer {layer_count} mixed P1 relaxation must plan: {error:?}"
                )
            });
            let BackendPlanIR::Fem(fem) = planned.backend_plan else {
                panic!("qualified mixed P1 relaxation must resolve to FEM");
            };
            let certificate = fem
                .mesh_build_report
                .as_ref()
                .and_then(|report| report.mixed_layer_topology_certificate.as_ref())
                .expect("qualified multi-layer plan must retain its certificate");
            assert_eq!(certificate.requested_layer_count, layer_count);
            assert_eq!(certificate.realized_layer_count, layer_count);
            assert_eq!(
                certificate.magnetic_plane_coordinates_m.len(),
                layer_count as usize + 1
            );
            assert_eq!(
                fem.mesh
                    .cells
                    .types
                    .iter()
                    .filter(|family| **family == fullmag_ir::FemCellTypeIR::Prism6)
                    .count(),
                2 * layer_count as usize,
                "fixture must contain genuine stacked prism topology",
            );
            fullmag_ir::validate_mixed_layer_topology_certificate_against_mesh(
                &fem.mesh,
                certificate,
            )
            .expect("packed multi-layer certificate must remain bound to the mesh");
            let provenance = fem
                .mesh_build_report
                .as_ref()
                .and_then(|report| report.mixed_topology_provenance.as_ref())
                .expect("qualified matrix entry must retain topology provenance");
            assert_eq!(
                provenance.requested_device,
                if device == "cpu" {
                    fullmag_ir::ExecutionDevice::Cpu
                } else {
                    fullmag_ir::ExecutionDevice::Gpu
                },
            );
        }
    }
}

#[test]
fn fem_planner_rejects_correctly_bound_exact_four_layer_cpu_and_gpu_before_backend() {
    for device in ["cpu", "gpu"] {
        let mut ir = mixed_cpu_relaxation_ir(
            fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb,
            fullmag_ir::RequestedFemDemagIR::PoissonRobin,
        );
        ir.problem_meta.runtime_metadata.insert(
            "runtime_selection".to_string(),
            serde_json::json!({"device": device, "precision": "double"}),
        );
        let asset = python_mixed_certificate_asset_for_layers(4);
        asset
            .validate()
            .expect("the L=4 rejection fixture must be correctly certificate-bound");
        ir.geometry_assets
            .as_mut()
            .expect("geometry assets")
            .fem_domain_mesh_asset = Some(asset);

        let reason = plan(&ir)
            .expect_err("exact L=4 must reject before backend selection")
            .reasons
            .join("\n");
        assert!(reason.contains("fem_mixed_p1_scope_rejected"), "{reason}");
        assert!(reason.contains("exact_1_to_3_layers"), "{reason}");
        assert!(reason.contains("fallback=none"), "{reason}");
    }
}

#[test]
fn fem_planner_accepts_certified_mixed_p1_gpu_double_and_binds_gpu_provenance() {
    let mut ir = mixed_cpu_relaxation_ir(
        fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb,
        fullmag_ir::RequestedFemDemagIR::PoissonRobin,
    );
    ir.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({"device": "gpu", "precision": "double"}),
    );

    let planned = plan(&ir).expect("qualified mixed P1 GPU relaxation must plan");
    let BackendPlanIR::Fem(fem) = planned.backend_plan else {
        panic!("qualified mixed P1 GPU relaxation must resolve to FEM")
    };
    let report = fem
        .mesh_build_report
        .as_ref()
        .expect("qualified mixed P1 GPU plan must preserve its build report");
    let certificate = report
        .mixed_layer_topology_certificate
        .as_ref()
        .expect("qualified mixed P1 GPU plan must carry its accepted certificate");
    let provenance = report
        .mixed_topology_provenance
        .as_ref()
        .expect("qualified mixed P1 GPU plan must bind mixed-topology provenance");

    assert_eq!(
        provenance.requested_device,
        fullmag_ir::ExecutionDevice::Gpu
    );
    assert_eq!(
        provenance.accepted_certificate_fingerprint,
        certificate.topology_fingerprint
    );
    assert_eq!(
        provenance.capability_status,
        fullmag_ir::FemMixedTopologyCapabilityStatusIR::Implemented
    );
}

#[test]
fn fem_planner_accepts_uniform_uniaxial_anisotropy_on_certified_mixed_p1() {
    for device in ["cpu", "gpu"] {
        let mut ir = mixed_cpu_relaxation_ir(
            fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb,
            fullmag_ir::RequestedFemDemagIR::PoissonRobin,
        );
        ir.problem_meta.runtime_metadata.insert(
            "runtime_selection".to_string(),
            serde_json::json!({"device": device, "precision": "double"}),
        );
        ir.materials[0].uniaxial_anisotropy = Some(1.0e5);
        ir.materials[0].uniaxial_anisotropy_k2 = Some(2.0e4);
        ir.materials[0].anisotropy_axis = Some([0.0, 0.0, 1.0]);
        let node_count = ir
            .geometry_assets
            .as_ref()
            .and_then(|assets| assets.fem_domain_mesh_asset.as_ref())
            .and_then(|asset| asset.mesh.as_ref())
            .expect("mixed fixture must carry an inline mesh")
            .nodes
            .len();
        ir.materials[0].ku_field = Some(vec![1.0e5; node_count]);
        ir.materials[0].ku2_field = Some(vec![2.0e4; node_count]);
        ir.materials[0].cubic_anisotropy_kc1 = Some(3.0e4);
        ir.materials[0].cubic_anisotropy_kc2 = Some(4.0e3);
        ir.materials[0].cubic_anisotropy_kc3 = Some(5.0e2);
        ir.materials[0].cubic_anisotropy_axis1 = Some([1.0, 0.0, 0.0]);
        ir.materials[0].cubic_anisotropy_axis2 = Some([0.0, 1.0, 0.0]);
        ir.materials[0].kc1_field = Some(vec![3.0e4; node_count]);
        ir.materials[0].kc2_field = Some(vec![4.0e3; node_count]);
        ir.materials[0].kc3_field = Some(vec![5.0e2; node_count]);

        let planned = plan(&ir).unwrap_or_else(|error| {
            panic!("uniform uniaxial anisotropy must plan on mixed P1 {device}: {error:?}")
        });
        let BackendPlanIR::Fem(fem) = planned.backend_plan else {
            panic!("qualified mixed P1 anisotropy must resolve to FEM")
        };
        assert_eq!(fem.material.uniaxial_anisotropy, Some(1.0e5));
        assert_eq!(fem.material.uniaxial_anisotropy_k2, Some(2.0e4));
        assert_eq!(fem.material.anisotropy_axis, Some([0.0, 0.0, 1.0]));
    }
}

#[test]
fn fem_planner_accepts_cpu_dmi_terms_and_nodal_d_fields_on_certified_mixed_p1() {
    let mut ir = mixed_cpu_relaxation_ir(
        fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb,
        fullmag_ir::RequestedFemDemagIR::Auto,
    );
    let node_count = ir
        .geometry_assets
        .as_ref()
        .and_then(|assets| assets.fem_domain_mesh_asset.as_ref())
        .and_then(|asset| asset.mesh.as_ref())
        .expect("mixed fixture must carry an inline mesh")
        .nodes
        .len();
    ir.energy_terms.extend([
        fullmag_ir::EnergyTermIR::InterfacialDmi {
            d: 2.0e-3,
            interface_normal: None,
            interface_normal_field: None,
        },
        fullmag_ir::EnergyTermIR::BulkDmi { d: 3.0e-3 },
    ]);
    ir.materials[0].interfacial_dmi = Some(2.0e-3);
    ir.materials[0].bulk_dmi = Some(3.0e-3);
    ir.materials[0].dind_field = Some(vec![2.0e-3; node_count]);
    ir.materials[0].dbulk_field = Some(vec![3.0e-3; node_count]);

    let planned = plan(&ir).expect("mixed P1 CPU DMI must plan");
    let BackendPlanIR::Fem(fem) = planned.backend_plan else {
        panic!("mixed P1 CPU DMI must resolve to FEM")
    };
    assert_eq!(fem.interfacial_dmi, Some(2.0e-3));
    assert_eq!(fem.bulk_dmi, Some(3.0e-3));
}

#[test]
fn fem_planner_accepts_gpu_dmi_on_certified_mixed_p1() {
    let mut ir = mixed_cpu_relaxation_ir(
        fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb,
        fullmag_ir::RequestedFemDemagIR::Auto,
    );
    ir.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({"device": "gpu", "precision": "double"}),
    );
    let mut rotated_ir = ir.clone();
    ir.energy_terms.extend([
        fullmag_ir::EnergyTermIR::InterfacialDmi {
            d: 2.0e-3,
            interface_normal: None,
            interface_normal_field: None,
        },
        fullmag_ir::EnergyTermIR::BulkDmi { d: 3.0e-3 },
    ]);

    let planned = plan(&ir).expect("mixed P1 GPU interfacial+bulk DMI must plan via unified CSR DMI");
    let BackendPlanIR::Fem(fem) = planned.backend_plan else {
        panic!("mixed P1 GPU DMI must resolve to FEM")
    };
    assert_eq!(fem.interfacial_dmi, Some(2.0e-3));
    assert_eq!(fem.bulk_dmi, Some(3.0e-3));

    rotated_ir
        .energy_terms
        .push(fullmag_ir::EnergyTermIR::RotatedInterfacialDmi {
            d: 1.5e-3,
            object_ids: None,
        });
    let rotated_planned =
        plan(&rotated_ir).expect("mixed P1 GPU rotated interfacial DMI must plan via unified CSR DMI");
    let BackendPlanIR::Fem(rotated_fem) = rotated_planned.backend_plan else {
        panic!("mixed P1 GPU rotated DMI must resolve to FEM")
    };
    assert_eq!(rotated_fem.rotated_interfacial_dmi, Some(1.5e-3));
}

fn valid_pure_prism_certificate_asset_for_layers(
    layer_count: u32,
) -> fullmag_ir::FemDomainMeshAssetIR {
    let base_xy = [
        [-1.0_f64, -1.0],
        [1.0, -1.0],
        [1.0, 1.0],
        [-1.0, 1.0],
        [-2.0, -2.0],
        [2.0, -2.0],
        [2.0, 2.0],
        [-2.0, 2.0],
    ];
    let mut z_planes = Vec::with_capacity(layer_count as usize + 3);
    z_planes.push(-2.0_f64);
    let mut magnetic_planes = Vec::with_capacity(layer_count as usize + 1);
    for k in 0..=layer_count {
        let z = -1.0 + 2.0 * (k as f64) / (layer_count as f64);
        magnetic_planes.push(z);
        z_planes.push(z);
    }
    z_planes.push(2.0_f64);

    let mut nodes = Vec::with_capacity(z_planes.len() * 8);
    for &z in &z_planes {
        for xy in &base_xy {
            nodes.push([xy[0], xy[1], z]);
        }
    }
    let inner_tris: [[u32; 3]; 2] = [[0, 1, 2], [0, 2, 3]];
    let outer_tris: [[u32; 3]; 8] = [
        [4, 5, 1],
        [4, 1, 0],
        [5, 6, 2],
        [5, 2, 1],
        [6, 7, 3],
        [6, 3, 2],
        [7, 4, 0],
        [7, 0, 3],
    ];
    let mut cell_types = Vec::new();
    let mut cell_offsets = vec![0u32];
    let mut cell_nodes = Vec::new();
    let mut cell_parts = Vec::new();
    let mut element_markers = Vec::new();
    let total_layers = layer_count as usize + 2;
    for layer in 0..total_layers {
        let lo = (layer * 8) as u32;
        let hi = ((layer + 1) * 8) as u32;
        let is_mag = layer >= 1 && layer <= layer_count as usize;
        for [a, b, c] in inner_tris {
            cell_types.push(fullmag_ir::FemCellTypeIR::Prism6);
            cell_nodes.extend([lo + a, lo + b, lo + c, hi + a, hi + b, hi + c]);
            cell_offsets.push(cell_nodes.len() as u32);
            cell_parts.push(if is_mag {
                fullmag_ir::FemCellMeshPartIR::Magnetic
            } else {
                fullmag_ir::FemCellMeshPartIR::FarAir
            });
            element_markers.push(if is_mag { 1 } else { 0 });
        }
        for [a, b, c] in outer_tris {
            cell_types.push(fullmag_ir::FemCellTypeIR::Prism6);
            cell_nodes.extend([lo + a, lo + b, lo + c, hi + a, hi + b, hi + c]);
            cell_offsets.push(cell_nodes.len() as u32);
            cell_parts.push(fullmag_ir::FemCellMeshPartIR::FarAir);
            element_markers.push(0);
        }
    }

    let mut facet_types = Vec::new();
    let mut facet_roles = Vec::new();
    let mut facet_offsets = vec![0u32];
    let mut facet_nodes = Vec::new();
    let mut boundary_markers = Vec::new();
    let mut push_facet = |role: fullmag_ir::FemFacetRoleIR, marker: u32, nodes: &[u32]| {
        facet_types.push(if nodes.len() == 3 {
            fullmag_ir::FemFacetTypeIR::Tri3
        } else {
            fullmag_ir::FemFacetTypeIR::Quad4
        });
        facet_roles.push(role);
        facet_nodes.extend_from_slice(nodes);
        facet_offsets.push(facet_nodes.len() as u32);
        boundary_markers.push(marker);
    };
    let top_off = (total_layers * 8) as u32;
    for [a, b, c] in inner_tris.iter().chain(outer_tris.iter()).copied() {
        push_facet(fullmag_ir::FemFacetRoleIR::Exterior, 3, &[a, c, b]);
        push_facet(
            fullmag_ir::FemFacetRoleIR::Exterior,
            3,
            &[top_off + a, top_off + b, top_off + c],
        );
    }
    for layer in 0..total_layers {
        let lo = (layer * 8) as u32;
        let hi = ((layer + 1) * 8) as u32;
        for [a, b] in [[4u32, 5], [5, 6], [6, 7], [7, 4]] {
            push_facet(
                fullmag_ir::FemFacetRoleIR::Exterior,
                3,
                &[lo + a, lo + b, hi + b, hi + a],
            );
        }
    }
    let mag_bot_off = 8u32;
    let mag_top_off = ((layer_count as usize + 1) * 8) as u32;
    for [a, b, c] in inner_tris {
        push_facet(
            fullmag_ir::FemFacetRoleIR::MaterialInterface,
            2,
            &[mag_bot_off + a, mag_bot_off + b, mag_bot_off + c],
        );
        push_facet(
            fullmag_ir::FemFacetRoleIR::MaterialInterface,
            2,
            &[mag_top_off + a, mag_top_off + b, mag_top_off + c],
        );
    }
    for layer in 1..=layer_count as usize {
        let lo = (layer * 8) as u32;
        let hi = ((layer + 1) * 8) as u32;
        for [a, b] in [[0u32, 1], [1, 2], [2, 3], [3, 0]] {
            push_facet(
                fullmag_ir::FemFacetRoleIR::MaterialInterface,
                2,
                &[lo + a, lo + b, hi + b, hi + a],
            );
        }
    }

    let cell_count = cell_types.len();
    let facet_count = facet_types.len();
    let mesh = fullmag_ir::MeshIR {
        mesh_name: format!("pure-prism-plan-l{layer_count}"),
        nodes,
        cells: fullmag_ir::FemConnectivityIR {
            types: cell_types,
            offsets: cell_offsets,
            nodes: cell_nodes,
            global_ordinals: (0..cell_count as u64).collect(),
            mesh_parts: cell_parts,
        },
        element_markers,
        facets: fullmag_ir::FemFacetConnectivityIR {
            types: facet_types,
            roles: facet_roles,
            offsets: facet_offsets,
            nodes: facet_nodes,
            global_ordinals: (0..facet_count as u64).collect(),
        },
        boundary_markers,
        periodic_boundary_pairs: Vec::new(),
        periodic_node_pairs: Vec::new(),
        per_domain_quality: std::collections::HashMap::new(),
    };
    let mag_cells = 2u64 * u64::from(layer_count);
    let air_cells = 20u64 + 8u64 * u64::from(layer_count);
    let jac_min = 1.0_f64.min(2.0 / f64::from(layer_count));
    let scaled_min = 1.0 / 10.0_f64.sqrt();
    let certificate = fullmag_ir::PurePrismTopologyCertificateV1IR {
        schema_version: "pure_prism_topology_certificate.v1".to_string(),
        certificate_status: "accepted".to_string(),
        requested_sweep_direction: "z".to_string(),
        resolved_sweep_direction: "z".to_string(),
        requested_layer_count: layer_count,
        realized_layer_count: layer_count,
        lower_air_layer_count: 1,
        upper_air_layer_count: 1,
        magnetic_plane_coordinates_m: magnetic_planes,
        plane_tolerance_m: 2.0e-8,
        interface_marker: 2,
        outer_boundary_marker: 3,
        magnetic_bounds_min_m: [-1.0, -1.0, -1.0],
        magnetic_bounds_max_m: [1.0, 1.0, 1.0],
        airbox_bounds_min_m: [-2.0, -2.0, -2.0],
        airbox_bounds_max_m: [2.0, 2.0, 2.0],
        magnetic_bounds_relative_error: 0.0,
        airbox_bounds_relative_error: 0.0,
        cell_family_counts_by_marker: std::collections::BTreeMap::from([
            (
                "0".to_string(),
                std::collections::BTreeMap::from([("prism6".to_string(), air_cells)]),
            ),
            (
                "1".to_string(),
                std::collections::BTreeMap::from([("prism6".to_string(), mag_cells)]),
            ),
        ]),
        cell_family_counts_by_part: std::collections::BTreeMap::from([
            (
                "far_air".to_string(),
                std::collections::BTreeMap::from([("prism6".to_string(), air_cells)]),
            ),
            (
                "magnetic".to_string(),
                std::collections::BTreeMap::from([("prism6".to_string(), mag_cells)]),
            ),
        ]),
        facet_family_counts_by_role_marker: std::collections::BTreeMap::from([
            (
                "exterior:3".to_string(),
                std::collections::BTreeMap::from([
                    ("quad4".to_string(), 4u64 * (u64::from(layer_count) + 2)),
                    ("tri3".to_string(), 20u64),
                ]),
            ),
            (
                "material_interface:2".to_string(),
                std::collections::BTreeMap::from([
                    ("quad4".to_string(), 4u64 * u64::from(layer_count)),
                    ("tri3".to_string(), 4u64),
                ]),
            ),
        ]),
        jacobian_minima_m3_by_family: std::collections::BTreeMap::from([(
            "prism6".to_string(),
            jac_min,
        )]),
        quality_metric: "mixed_topology_scaled_jacobian.v1".to_string(),
        scaled_jacobian_minima_by_family: std::collections::BTreeMap::from([(
            "prism6".to_string(),
            scaled_min,
        )]),
        scaled_jacobian_p05_by_family: std::collections::BTreeMap::from([(
            "prism6".to_string(),
            scaled_min,
        )]),
        magnetic_volume_m3: 8.0,
        expected_magnetic_volume_m3: 8.0,
        magnetic_relative_volume_error: 0.0,
        air_volume_m3: 56.0,
        shared_domain_volume_m3: 64.0,
        expected_shared_domain_volume_m3: 64.0,
        shared_domain_relative_volume_error: 0.0,
        marker_coverage_complete: true,
        nonconforming_face_count: 0,
        orphan_face_count: 0,
        nonmanifold_face_count: 0,
        coincident_interface_face_count: 0,
        topology_fingerprint_version: "v3".to_string(),
        topology_fingerprint: mesh.mixed_topology_fingerprint_v3().unwrap(),
        gmsh_version: "4.15.2".to_string(),
        strategy: "pure_prism_extruded_shared_domain".to_string(),
        effective_gmsh_thread_count: 1,
        deterministic_inputs: serde_json::from_value(serde_json::json!({
            "algorithm_2d": 6,
            "element_order": 1,
            "gmsh_version": "4.15.2",
            "random_factor": 0.0,
            "thread_count": 1,
            "extrusion_stages": 3,
            "lateral_grading": "math_eval_distance_linear",
            "airbox_growth_rate": 1.9,
            "scaled_jacobian_p05_min": 0.1
        }))
        .unwrap(),
        fallbacks_triggered: Vec::new(),
    };
    let region_markers = vec![fullmag_ir::FemDomainRegionMarkerIR {
        geometry_name: "strip".to_string(),
        marker: 1,
    }];
    fullmag_ir::FemDomainMeshAssetIR {
        mesh_source: None,
        mesh: Some(mesh),
        region_markers: region_markers.clone(),
        object_region_markers: Vec::new(),
        build_report: Some(fullmag_ir::FemSharedDomainBuildReportIR {
            build_mode: "pure_prism_extruded_shared_domain".to_string(),
            fallbacks_triggered: Some(Vec::new()),
            effective_airbox_target: None,
            effective_airbox_hmax: None,
            effective_per_object_targets: std::collections::HashMap::new(),
            region_markers,
            object_region_markers: Vec::new(),
            used_size_field_kinds: Vec::new(),
            size_fields_realized: Vec::new(),
            operation_statuses: Vec::new(),
            thin_film_diagnostics: Vec::new(),
            magnetic_submesh_signatures: Vec::new(),
            selector_resolution: Vec::new(),
            orphan_entities: Vec::new(),
            rejected_element_types: Vec::new(),
            degraded: false,
            authored_regions_count: Some(1),
            realized_regions_count: Some(1),
            mixed_layer_topology_certificate: None,
            mixed_layer_topology_certificate_v2: None,
            mixed_layer_topology_certificate_v3: None,
            pure_prism_topology_certificate: Some(certificate),
            mixed_topology_provenance: None,
            mesh_statistics: None,
        }),
    }
}

#[test]
fn fem_planner_accepts_certified_pure_prism_p2_cpu_and_gpu_with_dmi_and_rebinds_certificate() {
    for device in ["cpu", "gpu"] {
        for layer_count in [1u32, 4u32] {
            let mut ir = mixed_cpu_relaxation_ir(
                fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb,
                fullmag_ir::RequestedFemDemagIR::PoissonRobin,
            );
            ir.problem_meta.runtime_metadata.insert(
                "runtime_selection".to_string(),
                serde_json::json!({"device": device, "precision": "double"}),
            );
            let asset = valid_pure_prism_certificate_asset_for_layers(layer_count);
            asset
                .validate()
                .expect("pure prism fixture asset must validate");
            ir.geometry_assets
                .as_mut()
                .expect("geometry assets")
                .fem_domain_mesh_asset = Some(asset);
            let mut rotated_ir = ir.clone();
            ir.energy_terms.extend([
                fullmag_ir::EnergyTermIR::InterfacialDmi {
                    d: 2.0e-3,
                    interface_normal: None,
                    interface_normal_field: None,
                },
                fullmag_ir::EnergyTermIR::BulkDmi { d: 3.0e-3 },
            ]);

            let planned = plan(&ir).unwrap_or_else(|error| {
                panic!(
                    "pure_prism_p2 {device} L={layer_count} with interfacial+bulk DMI must plan: {error:?}"
                )
            });
            let BackendPlanIR::Fem(fem) = planned.backend_plan else {
                panic!("pure_prism_p2 must resolve to FEM");
            };
            assert_eq!(fem.interfacial_dmi, Some(2.0e-3));
            assert_eq!(fem.bulk_dmi, Some(3.0e-3));
            let report = fem
                .mesh_build_report
                .as_ref()
                .expect("pure_prism_p2 plan must retain build report");
            let certificate = report
                .pure_prism_topology_certificate
                .as_ref()
                .expect("pure_prism_p2 plan must retain rebound certificate");
            assert_eq!(certificate.requested_layer_count, layer_count);
            assert_eq!(certificate.topology_fingerprint_version, "v3");
            let packed_fp = fem.mesh.mixed_topology_fingerprint_v3().unwrap();
            assert_eq!(certificate.topology_fingerprint, packed_fp);
            fullmag_ir::validate_pure_prism_topology_certificate_against_mesh(
                &fem.mesh,
                certificate,
            )
            .expect("rebound pure prism certificate must validate against packed mesh");
            let provenance = report
                .mixed_topology_provenance
                .as_ref()
                .expect("pure_prism_p2 plan must bind provenance");
            assert_eq!(
                provenance.requested_topology,
                fullmag_ir::FemMeshTopologyFamilyIR::PurePrismP2
            );
            assert_eq!(
                provenance.resolved_topology,
                fullmag_ir::FemMeshTopologyFamilyIR::PurePrismP2
            );
            assert_eq!(provenance.accepted_certificate_fingerprint, packed_fp);
            assert_eq!(
                provenance.capability_status,
                fullmag_ir::FemMixedTopologyCapabilityStatusIR::Implemented
            );

            rotated_ir
                .energy_terms
                .push(fullmag_ir::EnergyTermIR::RotatedInterfacialDmi {
                    d: 1.5e-3,
                    object_ids: None,
                });
            let rotated_planned = plan(&rotated_ir).unwrap_or_else(|error| {
                panic!(
                    "pure_prism_p2 {device} L={layer_count} with rotated DMI must plan: {error:?}"
                )
            });
            let BackendPlanIR::Fem(rotated_fem) = rotated_planned.backend_plan else {
                panic!("pure_prism_p2 rotated DMI must resolve to FEM");
            };
            assert_eq!(rotated_fem.rotated_interfacial_dmi, Some(1.5e-3));
            let rotated_provenance = rotated_fem
                .mesh_build_report
                .as_ref()
                .and_then(|report| report.mixed_topology_provenance.as_ref())
                .expect("pure_prism_p2 rotated DMI plan must bind provenance");
            assert_eq!(
                rotated_provenance.requested_topology,
                fullmag_ir::FemMeshTopologyFamilyIR::PurePrismP2
            );
            assert_eq!(
                rotated_provenance.resolved_topology,
                fullmag_ir::FemMeshTopologyFamilyIR::PurePrismP2
            );
        }
    }
}

#[test]
fn fem_planner_rejects_pure_prism_p2_missing_certificate_or_unqualified_physics_fail_closed() {
    // Missing certificate must fail closed.
    let mut missing = mixed_cpu_relaxation_ir(
        fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb,
        fullmag_ir::RequestedFemDemagIR::PoissonRobin,
    );
    let mut missing_asset = valid_pure_prism_certificate_asset_for_layers(2);
    missing_asset
        .build_report
        .as_mut()
        .unwrap()
        .pure_prism_topology_certificate = None;
    missing.geometry_assets.as_mut().unwrap().fem_domain_mesh_asset = Some(missing_asset);
    let reason = plan(&missing)
        .expect_err("pure prism mesh without certificate must fail closed")
        .reasons
        .join("\n");
    assert!(
        reason.contains("fem_pure_prism_p2_certificate_required"),
        "{reason}"
    );
    assert!(reason.contains("fallback=none"), "{reason}");

    // Zhang-Li STT must fail closed on pure_prism_p2.
    let mut stt = mixed_cpu_relaxation_ir(
        fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb,
        fullmag_ir::RequestedFemDemagIR::PoissonRobin,
    );
    stt.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({"device": "gpu", "precision": "double"}),
    );
    stt.current_density = Some([1.0e11, 0.0, 0.0]);
    stt.stt_degree = Some(0.5);
    stt.geometry_assets.as_mut().unwrap().fem_domain_mesh_asset =
        Some(valid_pure_prism_certificate_asset_for_layers(2));
    let reason = plan(&stt)
        .expect_err("pure prism GPU Zhang-Li STT must fail closed")
        .reasons
        .join("\n");
    assert!(
        reason.contains("fem_pure_prism_p2_scope_rejected"),
        "{reason}"
    );
    assert!(
        reason.contains("unsupported_extended_module"),
        "{reason}"
    );
    assert!(reason.contains("fallback=none"), "{reason}");
}

#[test]
fn fem_planner_preserves_legacy_v2_when_rebinding_packed_certificate() {
    let mut ir = mixed_cpu_relaxation_ir(
        fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb,
        fullmag_ir::RequestedFemDemagIR::PoissonRobin,
    );
    ir.geometry_assets.as_mut().unwrap().fem_domain_mesh_asset =
        Some(valid_mixed_certificate_asset_for_version("v2"));

    let planned = plan(&ir).expect("legacy v2 mixed certificate must remain plannable");
    let BackendPlanIR::Fem(fem) = planned.backend_plan else {
        panic!("mixed relaxation must resolve to FEM")
    };
    let certificate = fem
        .mesh_build_report
        .as_ref()
        .and_then(|report| report.mixed_layer_topology_certificate.as_ref())
        .expect("packed plan must retain a certificate");
    assert_eq!(certificate.topology_fingerprint_version, "v2");
    assert_eq!(
        certificate.topology_fingerprint,
        fem.mesh.topology_fingerprint_v6()
    );
}

#[test]
fn fem_planner_uses_managed_cpu_and_gpu_overrides_without_erasing_authored_device_request() {
    for (device, expected) in [
        ("cpu", fullmag_ir::ExecutionDevice::Cpu),
        ("gpu", fullmag_ir::ExecutionDevice::Gpu),
    ] {
        let mut ir = mixed_cpu_relaxation_ir(
            fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb,
            fullmag_ir::RequestedFemDemagIR::PoissonRobin,
        );
        ir.problem_meta.runtime_metadata.insert(
            "runtime_selection".to_string(),
            serde_json::json!({"device": "auto", "precision": "double"}),
        );
        ir.problem_meta.runtime_metadata.insert(
            "runtime_device_override".to_string(),
            serde_json::json!({"device": device, "source": "managed_launcher"}),
        );

        let planned = plan(&ir).expect("managed override must feed the effective plan request");
        let BackendPlanIR::Fem(fem) = planned.backend_plan else {
            panic!("mixed relaxation must resolve to FEM")
        };
        let provenance = fem
            .mesh_build_report
            .as_ref()
            .and_then(|report| report.mixed_topology_provenance.as_ref())
            .expect("mixed plan must bind effective execution provenance");
        assert_eq!(
            ir.problem_meta.runtime_metadata["runtime_selection"]["device"], "auto",
            "planning must not rewrite authored script intent",
        );
        assert_eq!(
            ir.problem_meta.runtime_metadata["runtime_device_override"]["source"],
            "managed_launcher",
        );
        assert_eq!(
            provenance.requested_device, expected,
            "plan provenance must bind the effective launcher request for {device}",
        );
    }
}

#[test]
fn fem_planner_rejects_valid_mixed_certificate_when_build_report_is_degraded() {
    for case in ["report_fallback", "degraded"] {
        let mut ir = mixed_cpu_relaxation_ir(
            fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb,
            fullmag_ir::RequestedFemDemagIR::PoissonRobin,
        );
        {
            let report = ir
                .geometry_assets
                .as_mut()
                .and_then(|assets| assets.fem_domain_mesh_asset.as_mut())
                .and_then(|asset| asset.build_report.as_mut())
                .expect("mixed fixture must carry a build report");
            match case {
                "report_fallback" => {
                    report.fallbacks_triggered =
                        Some(vec!["mesh_size_field_simplified".to_string()]);
                }
                "degraded" => report.degraded = true,
                _ => unreachable!(),
            }
        }
        let report = ir
            .geometry_assets
            .as_ref()
            .and_then(|assets| assets.fem_domain_mesh_asset.as_ref())
            .and_then(|asset| asset.build_report.as_ref())
            .expect("mixed fixture must carry a build report");
        let certificate = report
            .mixed_layer_topology_certificate
            .as_ref()
            .expect("mixed fixture must retain a valid certificate");
        let mesh = ir
            .geometry_assets
            .as_ref()
            .and_then(|assets| assets.fem_domain_mesh_asset.as_ref())
            .and_then(|asset| asset.mesh.as_ref())
            .expect("mixed fixture must retain its source mesh");
        fullmag_ir::validate_mixed_layer_topology_certificate_against_mesh(mesh, certificate)
            .expect("the regression must isolate enclosing build-report state");

        let error = plan(&ir).expect_err("strict mixed planning must reject a degraded report");
        assert!(
            error
                .reasons
                .iter()
                .any(|reason| reason.contains("fem_mixed_p1_build_report_rejected")),
            "case={case}: {:?}",
            error.reasons
        );
    }
}

#[test]
fn fem_planner_rejects_every_mixed_p1_execution_tuple_outside_bounded_strict_sp4_scope() {
    for case in [
        "backend_auto",
        "device_auto",
        "single",
        "extended",
        "missing_exchange",
        "ms_field",
        "fem_bem",
        "high_order",
        "non_box",
        "pbc",
    ] {
        let mut ir = mixed_cpu_relaxation_ir(
            fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb,
            fullmag_ir::RequestedFemDemagIR::PoissonRobin,
        );
        match case {
            "backend_auto" => ir.backend_policy.requested_backend = BackendTarget::Auto,
            "device_auto" => {
                ir.problem_meta.runtime_metadata.insert(
                    "runtime_selection".to_string(),
                    serde_json::json!({"device": "auto"}),
                );
            }
            "single" => {
                ir.backend_policy.execution_precision = fullmag_ir::ExecutionPrecision::Single;
            }
            "extended" => {
                ir.validation_profile.execution_mode = fullmag_ir::ExecutionMode::Extended;
            }
            "missing_exchange" => {
                ir.energy_terms
                    .retain(|term| !matches!(term, fullmag_ir::EnergyTermIR::Exchange));
            }
            "ms_field" => ir.materials[0].ms_field = Some(vec![8.0e5; 8]),
            "fem_bem" => {
                ir.energy_terms = vec![
                    fullmag_ir::EnergyTermIR::Exchange,
                    fullmag_ir::EnergyTermIR::Demag {
                        realization: fullmag_ir::RequestedFemDemagIR::FredkinKoehler,
                    },
                ];
            }
            "high_order" => {
                ir.backend_policy
                    .discretization_hints
                    .as_mut()
                    .and_then(|hints| hints.fem.as_mut())
                    .expect("mixed fixture has FEM hints")
                    .order = 2;
            }
            "non_box" => {
                ir.geometry.entries = vec![fullmag_ir::GeometryEntryIR::Cylinder {
                    name: "strip".to_string(),
                    radius: 10e-9,
                    height: 6e-9,
                    axis: [0.0, 0.0, 1.0],
                }];
            }
            "pbc" => {
                ir.pbc = Some(fullmag_ir::FdmPeriodicityIR {
                    axes: [
                        fullmag_ir::AxisBoundary::Periodic,
                        fullmag_ir::AxisBoundary::Open,
                        fullmag_ir::AxisBoundary::Open,
                    ],
                    demag: fullmag_ir::FdmDemagPeriodicityIR::PeriodicAirboxK0,
                    image_counts: None,
                });
            }
            _ => unreachable!(),
        }

        let reason = plan(&ir)
            .expect_err("unsupported mixed P1 tuple must fail closed")
            .reasons
            .join("\n");
        assert!(
            reason.contains("fem_mixed_p1_scope_rejected"),
            "case={case}: {reason}"
        );
        assert!(reason.contains("fallback=none"), "case={case}: {reason}");
    }
}

#[test]
fn fem_planner_accepts_mixed_p1_time_evolution_with_uniform_regional_drive() {
    let mut ir = mixed_cpu_relaxation_ir(
        fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb,
        fullmag_ir::RequestedFemDemagIR::PoissonRobin,
    );
    let sampling = ir.study.sampling().clone();
    ir.study = fullmag_ir::StudyIR::TimeEvolution {
        dynamics: fullmag_ir::DynamicsIR::Llg {
            gyromagnetic_ratio: 2.211e5,
            integrator: "rk45".to_string(),
            fixed_timestep: None,
            adaptive_timestep: None,
            field_refresh: None,
            mechanics: None,
        },
        sampling,
        mechanics: None,
    };
    ir.field_drives.push(fullmag_ir::RegionalFieldDriveIR {
        id: "pulse".to_string(),
        name: "Pulse".to_string(),
        kind: fullmag_ir::FieldDriveKindIR::Regional,
        enabled: true,
        target: fullmag_ir::FieldTargetIR::Global {},
        amplitude_b_t: 1.0e-3,
        direction: [0.0, 1.0, 0.0],
        spatial_profile: fullmag_ir::FieldSpatialProfileIR::Uniform {},
        waveform: fullmag_ir::TimeDependenceIR::SincPulse {
            cutoff_hz: 10.0e9,
            t0: 2.0e-9,
            amplitude: 1.0,
        },
        time_origin: fullmag_ir::FieldTimeOriginIR::StageLocal,
        activation: fullmag_ir::DriveActivationIR::AllTimeEvolution {},
        migration: None,
    });

    let planned =
        plan(&ir).expect("qualified mixed P1 time evolution with a regional drive must plan");
    let BackendPlanIR::Fem(fem) = planned.backend_plan else {
        panic!("mixed P1 time evolution must resolve to FEM");
    };
    assert_eq!(fem.field_drives.len(), 1);
    assert!(matches!(
        fem.field_drives[0].waveform,
        fullmag_ir::TimeDependenceIR::SincPulse { .. }
    ));
}

#[test]
fn fem_planner_reports_every_failed_mixed_p1_scope_predicate() {
    let mut ir = mixed_cpu_relaxation_ir(
        fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb,
        fullmag_ir::RequestedFemDemagIR::PoissonRobin,
    );
    ir.energy_terms
        .retain(|term| !matches!(term, fullmag_ir::EnergyTermIR::Exchange));
    ir.materials[0].ms_field = Some(vec![8.0e5; 8]);

    let reason = plan(&ir)
        .expect_err("mixed P1 must report every failed scope predicate")
        .reasons
        .join("\n");

    assert!(reason.contains("fem_mixed_p1_scope_rejected"), "{reason}");
    assert!(reason.contains("missing_exchange"), "{reason}");
    assert!(
        reason.contains("auto_or_poisson_open_boundary_order_one"),
        "{reason}"
    );
    assert!(
        reason.contains("unsupported_material_field_or_dmi"),
        "{reason}"
    );
}

#[test]
fn fem_planner_rejects_uncertified_mixed_topology_before_backend_startup() {
    let mut ir = fem_minimal_test_ir();
    let mut asset = valid_mixed_certificate_asset();
    asset
        .build_report
        .as_mut()
        .expect("fixture build report")
        .mixed_layer_topology_certificate = None;
    ir.geometry_assets.as_mut().unwrap().fem_domain_mesh_asset = Some(asset);
    ir.validate()
        .expect("typed mixed topology without a certificate is valid IR intent");

    let error = plan(&ir).expect_err("uncertified mixed topology must fail closed in planning");
    let reason = error.reasons.join("\n");
    assert!(
        reason.contains("fem_mixed_p1_certificate_required"),
        "{reason}"
    );
    assert!(reason.contains("prism6"), "{reason}");
    assert!(reason.contains("pyramid5"), "{reason}");
    assert!(reason.contains("fallback=none"), "{reason}");
}

#[test]
fn fem_planner_rejects_uncertified_mixed_per_object_asset_before_backend_startup() {
    let mut ir = fem_minimal_test_ir();
    let mesh = valid_mixed_certificate_asset()
        .mesh
        .expect("fixture carries inline mixed mesh");
    let assets = ir.geometry_assets.as_mut().expect("geometry assets");
    assets.fem_domain_mesh_asset = None;
    assets.fem_mesh_assets = vec![fullmag_ir::FemMeshAssetIR {
        geometry_name: "strip".to_string(),
        mesh_source: None,
        mesh: Some(mesh),
    }];
    ir.validate()
        .expect("typed per-object mixed topology is valid IR intent");

    let reason = plan(&ir)
        .expect_err("per-object mixed topology must not bypass the shared-domain guard")
        .reasons
        .join("\n");
    assert!(
        reason.contains("fem_mixed_p1_certificate_required"),
        "{reason}"
    );
    assert!(reason.contains("prism6"), "{reason}");
    assert!(reason.contains("pyramid5"), "{reason}");
}

#[test]
fn fem_planner_rejects_auto_mixed_p1_requested_device_without_fallback() {
    for device in ["auto"] {
        let mut ir = mixed_cpu_relaxation_ir(
            fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb,
            fullmag_ir::RequestedFemDemagIR::PoissonRobin,
        );
        ir.problem_meta.runtime_metadata.insert(
            "runtime_selection".to_string(),
            serde_json::json!({"device": device}),
        );

        let reason = plan(&ir)
            .expect_err("automatic mixed P1 execution must fail closed")
            .reasons
            .join("\n");
        assert!(
            reason.contains("fem_mixed_p1_scope_rejected"),
            "device={device}: {reason}"
        );
        assert!(
            reason.contains(&format!("requested_device={device}")),
            "device={device}: {reason}"
        );
        assert!(reason.contains("fallback=none"), "{reason}");
    }
}

#[test]
fn auto_backend_rejects_mixed_fem_topology_for_all_modes_and_devices() {
    let fdm_hint = ProblemIR::bootstrap_example()
        .backend_policy
        .discretization_hints
        .and_then(|hints| hints.fdm)
        .expect("bootstrap fixture carries an FDM hint");

    for mode in [
        fullmag_ir::ExecutionMode::Strict,
        fullmag_ir::ExecutionMode::Extended,
    ] {
        for device in ["cpu", "gpu", "auto"] {
            let mut ir = mixed_cpu_relaxation_ir(
                fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb,
                fullmag_ir::RequestedFemDemagIR::PoissonRobin,
            );
            ir.backend_policy.requested_backend = BackendTarget::Auto;
            ir.backend_policy
                .discretization_hints
                .as_mut()
                .expect("FEM fixture carries discretization hints")
                .fdm = Some(fdm_hint.clone());
            ir.validation_profile.execution_mode = mode;
            ir.problem_meta.runtime_metadata.insert(
                "runtime_selection".to_string(),
                serde_json::json!({"device": device}),
            );
            let reason = plan(&ir)
                .expect_err("backend=auto must not route mixed FEM topology into FDM")
                .reasons
                .join("\n");
            assert!(
                reason.contains("fem_mixed_p1_scope_rejected"),
                "mode={mode:?}, device={device}: {reason}"
            );
            assert!(
                reason.contains(&format!("requested_device={device}")),
                "mode={mode:?}, device={device}: {reason}"
            );
            assert!(reason.contains("fallback=none"), "{reason}");
        }
    }
}

#[test]
fn fem_planner_does_not_mislabel_hex8_as_qualified_mixed_p1() {
    let mut mesh = fem_minimal_test_ir()
        .geometry_assets
        .and_then(|assets| assets.fem_domain_mesh_asset)
        .and_then(|asset| asset.mesh)
        .expect("baseline FEM mesh");
    mesh.cells.types = vec![fullmag_ir::FemCellTypeIR::Hex8];
    mesh.facets.types = vec![fullmag_ir::FemFacetTypeIR::Quad4];

    let reason =
        crate::mesh::reject_unsupported_mixed_topology(&fem_minimal_test_ir(), &mesh, None)
            .expect_err("hex8 must remain fail-closed without mixed-P1 diagnostics");
    assert!(reason.contains("fem_typed_topology_unsupported_before_backend"));
    assert!(!reason.contains("mesh.transition.pyramid_tet"));
}

#[test]
fn legacy_tetrahedral_plan_remains_compatible_without_mixed_topology_provenance() {
    let plan = plan(&fem_minimal_test_ir()).expect("tetrahedral FEM baseline must plan");
    let encoded = serde_json::to_value(&plan).expect("plan serializes");
    let decoded: ExecutionPlanIR =
        serde_json::from_value(encoded).expect("legacy-compatible plan deserializes");
    let BackendPlanIR::Fem(fem) = decoded.backend_plan else {
        panic!("expected FEM plan");
    };
    assert!(fem.mesh_build_report.is_none());
}

#[test]
fn fem_planner_elementwise_material_legality_distinguishes_a_from_ms() {
    let planned = plan(&fem_minimal_test_ir()).expect("baseline FEM plan must be legal");
    let BackendPlanIR::Fem(base) = planned.backend_plan else {
        panic!("expected FEM plan");
    };

    struct Case {
        name: &'static str,
        include_ms: bool,
        include_a: bool,
        gpu: bool,
        configure: fn(&mut FemPlanIR),
        expected: Option<(&'static str, &'static str, &'static str)>,
    }

    let cases = [
        Case {
            name: "CPU Ms Zeeman",
            include_ms: true,
            include_a: false,
            gpu: false,
            configure: |fem| fem.external_field = Some([1.0, 0.0, 0.0]),
            expected: None,
        },
        Case {
            name: "CPU Ms demag",
            include_ms: true,
            include_a: false,
            gpu: false,
            configure: |fem| fem.enable_demag = true,
            expected: None,
        },
        Case {
            name: "CPU Ms lumped mass",
            include_ms: true,
            include_a: false,
            gpu: false,
            configure: |fem| fem.use_consistent_mass = None,
            expected: None,
        },
        Case {
            name: "CPU Ms FEM-BEM demag",
            include_ms: true,
            include_a: false,
            gpu: false,
            configure: |fem| {
                fem.enable_demag = true;
                fem.demag_realization = Some(fullmag_ir::ResolvedFemDemagIR::FredkinKoehler);
            },
            expected: Some(("Ms_element_field", "FEM-BEM demag", "cpu")),
        },
        Case {
            name: "CPU Ms Zeeman-only",
            include_ms: true,
            include_a: false,
            gpu: false,
            configure: |fem| {
                fem.enable_exchange = false;
                fem.external_field = Some([1.0, 0.0, 0.0]);
            },
            expected: Some(("Ms_element_field", "exchange-disabled plan", "cpu")),
        },
        Case {
            name: "CPU Ms demag-only",
            include_ms: true,
            include_a: false,
            gpu: false,
            configure: |fem| {
                fem.enable_exchange = false;
                fem.enable_demag = true;
            },
            expected: Some(("Ms_element_field", "exchange-disabled plan", "cpu")),
        },
        Case {
            name: "CPU Ms uniaxial anisotropy",
            include_ms: true,
            include_a: false,
            gpu: false,
            configure: |fem| fem.material.uniaxial_anisotropy = Some(1.0e5),
            expected: Some(("Ms_element_field", "uniaxial anisotropy", "cpu")),
        },
        Case {
            name: "CPU Ms cubic anisotropy",
            include_ms: true,
            include_a: false,
            gpu: false,
            configure: |fem| fem.material.cubic_anisotropy_kc1 = Some(1.0e5),
            expected: Some(("Ms_element_field", "cubic anisotropy", "cpu")),
        },
        Case {
            name: "CPU Ms interfacial DMI",
            include_ms: true,
            include_a: false,
            gpu: false,
            configure: |fem| fem.interfacial_dmi = Some(1.0e-3),
            expected: Some(("Ms_element_field", "interfacial DMI", "cpu")),
        },
        Case {
            name: "CPU Ms bulk DMI",
            include_ms: true,
            include_a: false,
            gpu: false,
            configure: |fem| fem.bulk_dmi = Some(1.0e-3),
            expected: Some(("Ms_element_field", "bulk DMI", "cpu")),
        },
        Case {
            name: "CPU Ms thermal Brown",
            include_ms: true,
            include_a: false,
            gpu: false,
            configure: |fem| fem.temperature = Some(300.0),
            expected: None,
        },
        Case {
            name: "GPU Ms thermal Brown",
            include_ms: true,
            include_a: false,
            gpu: true,
            configure: |fem| {
                fem.use_consistent_mass = None;
                fem.temperature = Some(300.0);
            },
            expected: None,
        },
        Case {
            name: "CPU Ms Zhang-Li STT",
            include_ms: true,
            include_a: false,
            gpu: false,
            configure: |fem| {
                fem.current_density = Some([1.0e11, 0.0, 0.0]);
                fem.stt_degree = Some(0.5);
            },
            expected: Some(("Ms_element_field", "Zhang-Li STT", "cpu")),
        },
        Case {
            name: "CPU Ms Slonczewski STT",
            include_ms: true,
            include_a: false,
            gpu: false,
            configure: |fem| {
                fem.current_density = Some([1.0e11, 0.0, 0.0]);
                fem.stt_degree = Some(0.5);
                fem.stt_spin_polarization = Some([0.0, 0.0, 1.0]);
                fem.stt_lambda = Some(1.0);
            },
            expected: Some(("Ms_element_field", "Slonczewski STT", "cpu")),
        },
        Case {
            name: "CPU Ms prescribed SOT",
            include_ms: true,
            include_a: false,
            gpu: false,
            configure: |fem| {
                fem.spin_torque_contract = Some(fullmag_ir::FemSpinTorquePlanIR {
                    formula_version: "prescribed_sot.fullmag.v1".to_string(),
                    operator_version: None,
                    realization_version: None,
                    target: None,
                    stack_normal: None,
                    lande_g: None,
                    active_node_mask: None,
                    active_element_mask: None,
                    sot_current_density: Some(1.0e11),
                    sot_xi_dl: Some(0.12),
                    sot_xi_fl: Some(-0.02),
                    sot_sigma: Some([0.0, 1.0, 0.0]),
                    sot_thickness: Some(1.5e-9),
                    sot_envelope: None,
                    sot_drive: None,
                });
            },
            expected: Some(("Ms_element_field", "prescribed SOT", "cpu")),
        },
        Case {
            name: "CPU nodal Ms prescribed SOT",
            include_ms: false,
            include_a: false,
            gpu: false,
            configure: |fem| {
                fem.material.ms_field = Some(vec![400e3, 800e3]);
                fem.spin_torque_contract = Some(fullmag_ir::FemSpinTorquePlanIR {
                    formula_version: "prescribed_sot.fullmag.v1".to_string(),
                    operator_version: None,
                    realization_version: None,
                    target: None,
                    stack_normal: None,
                    lande_g: None,
                    active_node_mask: None,
                    active_element_mask: None,
                    sot_current_density: Some(1.0e11),
                    sot_xi_dl: Some(0.12),
                    sot_xi_fl: Some(-0.02),
                    sot_sigma: Some([0.0, 1.0, 0.0]),
                    sot_thickness: Some(1.5e-9),
                    sot_envelope: None,
                    sot_drive: None,
                });
            },
            expected: None,
        },
        Case {
            name: "CPU Ms Oersted",
            include_ms: true,
            include_a: false,
            gpu: false,
            configure: |fem| fem.has_oersted_cylinder = true,
            expected: Some(("Ms_element_field", "Oersted interaction", "cpu")),
        },
        Case {
            name: "CPU Ms magnetoelastic",
            include_ms: true,
            include_a: false,
            gpu: false,
            configure: |fem| {
                fem.magnetoelastic = Some(fullmag_ir::FemMagnetoelasticPlanIR {
                    b1: 1.0e6,
                    b2: 0.0,
                    prescribed_strain: Some([0.0; 6]),
                });
            },
            expected: Some(("Ms_element_field", "magnetoelastic interaction", "cpu")),
        },
        Case {
            name: "CPU Ms lifecycle fallback",
            include_ms: true,
            include_a: false,
            gpu: false,
            configure: |fem| fem.enable_exchange = false,
            expected: Some(("Ms_element_field", "exchange-disabled plan", "cpu")),
        },
        Case {
            name: "GPU Ms lumped-moment upload",
            include_ms: true,
            include_a: false,
            gpu: true,
            configure: |fem| {
                fem.use_consistent_mass = None;
                fem.external_field = Some([1.0, 0.0, 0.0]);
                fem.enable_demag = true;
            },
            expected: None,
        },
        Case {
            name: "GPU Ms consistent-mass rejected",
            include_ms: true,
            include_a: false,
            gpu: true,
            configure: |fem| {
                fem.use_consistent_mass = Some(true);
                fem.external_field = Some([1.0, 0.0, 0.0]);
                fem.enable_demag = true;
            },
            expected: Some(("Ms_element_field", "GPU consistent-mass exchange projection", "gpu")),
        },
        Case {
            name: "CPU A Zeeman",
            include_ms: false,
            include_a: true,
            gpu: false,
            configure: |fem| fem.external_field = Some([1.0, 0.0, 0.0]),
            expected: None,
        },
        Case {
            name: "CPU A exchange-disabled",
            include_ms: false,
            include_a: true,
            gpu: false,
            configure: |fem| fem.enable_exchange = false,
            expected: Some(("A_element_field", "exchange-disabled plan", "cpu")),
        },
        Case {
            name: "GPU A lumped-mass exchange",
            include_ms: false,
            include_a: true,
            gpu: true,
            configure: |_| {},
            expected: None,
        },
        Case {
            name: "GPU A consistent-mass exchange rejected",
            include_ms: false,
            include_a: true,
            gpu: true,
            configure: |fem| fem.use_consistent_mass = Some(true),
            expected: Some((
                "A_element_field",
                "GPU consistent-mass exchange projection",
                "gpu",
            )),
        },
        Case {
            name: "CPU Ms reusable handle",
            include_ms: true,
            include_a: false,
            gpu: false,
            configure: |_| {},
            expected: None,
        },
        Case {
            name: "CPU Ms lumped relaxation allowed",
            include_ms: true,
            include_a: false,
            gpu: false,
            configure: |fem| {
                fem.use_consistent_mass = None;
                fem.relaxation = Some(fullmag_ir::RelaxationControlIR {
                    algorithm: fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb,
                    stop: fullmag_ir::RelaxStopIR {
                        torque_tolerance_apm: Some(1e-3),
                        energy_tolerance_j: None,
                        max_steps: Some(1),
                        max_relaxation_time_s: None,
                    },
                })
            },
            expected: None,
        },
        Case {
            name: "CPU Ms consistent-mass relaxation rejected",
            include_ms: true,
            include_a: false,
            gpu: false,
            configure: |fem| {
                fem.relaxation = Some(fullmag_ir::RelaxationControlIR {
                    algorithm: fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb,
                    stop: fullmag_ir::RelaxStopIR {
                        torque_tolerance_apm: Some(1e-3),
                        energy_tolerance_j: None,
                        max_steps: Some(1),
                        max_relaxation_time_s: None,
                    },
                })
            },
            expected: Some((
                "Ms_element_field",
                "native FEM relaxation algorithms",
                "cpu",
            )),
        },
    ];

    for case in cases {
        let mut fem = base.clone();
        fem.ms_element_field = case.include_ms.then_some(vec![0.8e6]);
        fem.a_element_field = case.include_a.then_some(vec![13e-12]);
        fem.use_consistent_mass = case.include_ms.then_some(true);
        (case.configure)(&mut fem);

        match (
            case.expected,
            crate::fem::elementwise_material_legality_error(&fem, case.gpu),
        ) {
            (None, None) => {}
            (Some((field, term, device)), Some(error)) => {
                assert!(
                    error.contains(field)
                        && error.contains(term)
                        && error.contains(&format!("resolved device '{device}'")),
                    "{} returned unexpected planner error: {error}",
                    case.name
                );
                if field == "Ms_element_field" {
                    assert_eq!(
                        error,
                        format!(
                            "Ms_element_field is unsupported for {term} on resolved device '{device}': this owner does not consume the common element/quadrature material accessor"
                        ),
                        "{} must preserve the native elementwise-Ms diagnostic convention",
                        case.name
                    );
                }
            }
            (expected, actual) => panic!(
                "{} expected planner legality {:?}, got {:?}",
                case.name, expected, actual
            ),
        }
    }
}

#[test]
fn fem_spin_transport_ms_realization_admits_only_the_scalar_torque_coefficient() {
    let planned = plan(&fem_minimal_test_ir()).expect("baseline FEM plan must be legal");
    let BackendPlanIR::Fem(base) = planned.backend_plan else {
        panic!("expected FEM plan");
    };
    let mut material = base.material.clone();
    material.saturation_magnetisation = 800e3;
    material.ms_field = None;

    assert_eq!(
        crate::fem::fem_spin_transport_ms_realization_error(true, &material, None),
        None,
        "scalar Ms is the coefficient the transport descriptor carries"
    );

    material.ms_field = Some(vec![400e3, 800e3, 800e3, 400e3]);
    assert_eq!(
        crate::fem::fem_spin_transport_ms_realization_error(false, &material, None),
        None,
        "spatial Ms stays legal when no spin transport module is planned"
    );

    // T_tr = -(gamma_e / Ms) (hbar / 2e) (R_J + R_phi): at the 400 kA/m nodes
    // the scalar 800 kA/m coefficient would halve the torque instead of
    // doubling it, so the plan must fail closed.
    let reason = crate::fem::fem_spin_transport_ms_realization_error(true, &material, None)
        .expect("heterogeneous nodal Ms must be rejected with spin transport");
    assert!(
        reason.contains("spin transport")
            && reason.contains("material.ms_field")
            && reason.contains("scalar saturation magnetization"),
        "unexpected transport Ms reason: {reason}"
    );

    material.ms_field = Some(vec![800e3; 4]);
    assert_eq!(
        crate::fem::fem_spin_transport_ms_realization_error(true, &material, None),
        None,
        "a uniform nodal field equal to the scalar is the same coefficient"
    );

    material.ms_field = Some(vec![400e3; 4]);
    assert!(
        crate::fem::fem_spin_transport_ms_realization_error(true, &material, None).is_some(),
        "a uniform nodal field that differs from the scalar must be rejected"
    );

    material.ms_field = None;
    let element_ms = [400e3, 800e3];
    let reason = crate::fem::fem_spin_transport_ms_realization_error(
        true,
        &material,
        Some(&element_ms[..]),
    )
    .expect("element DG0 Ms must stay rejected with spin transport");
    assert!(reason.contains("per-element Ms"), "unexpected DG0 reason: {reason}");
}

#[test]
fn fdm_linear_ms_field_plans_cell_sampling() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.material_parameter_fields
        .push(fullmag_ir::MaterialParameterAssignmentIR {
            assignment_id: "linear_ms".to_string(),
            owner_object: "strip".to_string(),
            region_id: None,
            parameter: fullmag_ir::MaterialParameterNameIR::Ms,
            value: fullmag_ir::MaterialParameterFieldIR::Linear {
                base: 800e3,
                gradient: [1e9, 0.0, 0.0],
                frame: fullmag_ir::RegionFrameIR::Object,
                unit: Some("A/m".to_string()),
            },
            priority: 10,
            conflict_policy: fullmag_ir::RegionConflictPolicyIR::Error,
        });

    let planned = plan(&ir).expect("FDM planning with linear Ms should succeed");

    assert!(planned.common.material_field_plans.iter().any(|p| {
        p.parameter == fullmag_ir::MaterialParameterNameIR::Ms
            && p.source_kind == fullmag_ir::MaterialFieldSourceKind::Gradient
            && p.realization_location == fullmag_ir::MaterialFieldLocationIR::Cell
            && p.requires_sampling
    }));

    let BackendPlanIR::Fdm(fdm_plan) = &planned.backend_plan else {
        panic!("expected FDM plan");
    };
    let ms_field = fdm_plan
        .material
        .ms_field
        .as_ref()
        .expect("expected ms_field to be populated");
    assert_eq!(ms_field.len(), 3000); // 100 * 10 * 3
    assert!(ms_field[0] != ms_field[2999]);
}

#[test]
fn fem_linear_ms_field_plans_coefficient_sampling() {
    let mut ir = fem_minimal_test_ir();
    ir.material_parameter_fields
        .push(fullmag_ir::MaterialParameterAssignmentIR {
            assignment_id: "linear_ms".to_string(),
            owner_object: "strip".to_string(),
            region_id: None,
            parameter: fullmag_ir::MaterialParameterNameIR::Ms,
            value: fullmag_ir::MaterialParameterFieldIR::Linear {
                base: 800e3,
                gradient: [1e9, 0.0, 0.0],
                frame: fullmag_ir::RegionFrameIR::Object,
                unit: Some("A/m".to_string()),
            },
            priority: 10,
            conflict_policy: fullmag_ir::RegionConflictPolicyIR::Error,
        });

    let planned = plan(&ir).expect("FEM planning with linear Ms should succeed");

    assert!(planned.common.material_field_plans.iter().any(|p| {
        p.parameter == fullmag_ir::MaterialParameterNameIR::Ms
            && p.source_kind == fullmag_ir::MaterialFieldSourceKind::Gradient
            && p.realization_location == fullmag_ir::MaterialFieldLocationIR::Node
            && p.requires_sampling
    }));

    let BackendPlanIR::Fem(fem_plan) = &planned.backend_plan else {
        panic!("expected FEM plan");
    };
    let ms_field = fem_plan
        .material
        .ms_field
        .as_ref()
        .expect("expected ms_field to be populated");
    assert_eq!(ms_field.len(), 4); // 4 nodes
    assert_eq!(ms_field[0], 800e3);
    assert_eq!(ms_field[1], 800e3 + 1e9);
}

#[test]
fn fem_cpu_exchange_preserves_nodal_ms_and_conformal_element_a_payloads() {
    let mut ir = fem_minimal_test_ir();
    ir.materials[0].exchange_stiffness = 8e-12;
    ir.material_parameter_fields
        .push(fullmag_ir::MaterialParameterAssignmentIR {
            assignment_id: "linear_ms".to_string(),
            owner_object: "strip".to_string(),
            region_id: None,
            parameter: fullmag_ir::MaterialParameterNameIR::Ms,
            value: fullmag_ir::MaterialParameterFieldIR::Linear {
                base: 800e3,
                gradient: [1e9, 0.0, 0.0],
                frame: fullmag_ir::RegionFrameIR::Object,
                unit: Some("A/m".to_string()),
            },
            priority: 10,
            conflict_policy: fullmag_ir::RegionConflictPolicyIR::Error,
        });
    ir.object_regions.push(fullmag_ir::ObjectRegionIR {
        region_id: "strip:conformal_aex".to_string(),
        owner_object: "strip".to_string(),
        name: "conformal_aex".to_string(),
        shape: fullmag_ir::RegionShapeIR::Box {
            size: [0.2, 0.2, 0.2],
            center: [0.0, 0.0, 0.0],
        },
        frame: fullmag_ir::RegionFrameIR::Object,
        enabled: true,
        priority: 20,
        mesh_policy: None,
        material_overrides: vec![fullmag_ir::RegionMaterialOverrideIR {
            parameter: fullmag_ir::MaterialParameterNameIR::Aex,
            value: fullmag_ir::MaterialParameterFieldIR::Constant {
                value: serde_json::json!(13e-12),
                unit: Some("J/m".to_string()),
            },
            priority: 20,
            conflict_policy: fullmag_ir::RegionConflictPolicyIR::Error,
        }],
        texture_override: None,
        material_transition: Some(fullmag_ir::MaterialTransitionSpecIR::Sharp),
        realization_policy: fullmag_ir::RegionRealizationPolicyIR::Conformal,
    });
    if let Some(assets) = ir.geometry_assets.as_mut() {
        if let Some(domain_asset) = assets.fem_domain_mesh_asset.as_mut() {
            if let Some(mesh) = domain_asset.mesh.as_mut() {
                mesh.nodes.push([0.0, 0.0, -1.0]);
                mesh.set_tet4_cells(vec![[0, 2, 1, 4], [0, 1, 2, 3]]);
                mesh.element_markers = vec![1, 2];
                mesh.set_tri3_facets(vec![[0, 1, 3], [0, 2, 4]]);
                mesh.boundary_markers = vec![1, 2];
            }
            domain_asset
                .object_region_markers
                .push(fullmag_ir::FemDomainRegionMarkerIR {
                    geometry_name: "strip:conformal_aex".to_string(),
                    marker: 2,
                });
        }
    }

    let planned = plan(&ir)
        .expect("CPU exchange must accept distinct nodal Ms and conformal element A realizations");
    let BackendPlanIR::Fem(fem_plan) = planned.backend_plan else {
        panic!("expected FEM plan");
    };
    assert_eq!(
        fem_plan.material.ms_field.as_deref(),
        Some(&[800e3, 800e3 + 1e9, 800e3, 800e3, 800e3][..]),
        "the nodal P1 Ms payload must survive planning"
    );
    assert_eq!(
        fem_plan.a_element_field.as_deref(),
        Some(&[8e-12, 13e-12][..]),
        "the conformal DG0 A payload must survive planning"
    );
}

#[test]
fn fem_cpu_exchange_and_zeeman_plan_preserves_conformal_dg0_ms() {
    let mut ir = fem_minimal_test_ir();
    ir.materials[0].saturation_magnetisation = 0.7e6;
    ir.energy_terms = vec![
        fullmag_ir::EnergyTermIR::Exchange,
        fullmag_ir::EnergyTermIR::Zeeman {
            b: [0.02, 0.0, 0.0],
        },
    ];
    ir.object_regions.push(fullmag_ir::ObjectRegionIR {
        region_id: "strip:conformal_ms".to_string(),
        owner_object: "strip".to_string(),
        name: "conformal_ms".to_string(),
        shape: fullmag_ir::RegionShapeIR::Box {
            size: [0.2, 0.2, 0.2],
            center: [0.0, 0.0, 0.0],
        },
        frame: fullmag_ir::RegionFrameIR::Object,
        enabled: true,
        priority: 20,
        mesh_policy: None,
        material_overrides: vec![fullmag_ir::RegionMaterialOverrideIR {
            parameter: fullmag_ir::MaterialParameterNameIR::Ms,
            value: fullmag_ir::MaterialParameterFieldIR::Constant {
                value: serde_json::json!(1.1e6),
                unit: Some("A/m".to_string()),
            },
            priority: 20,
            conflict_policy: fullmag_ir::RegionConflictPolicyIR::Error,
        }],
        texture_override: None,
        material_transition: Some(fullmag_ir::MaterialTransitionSpecIR::Sharp),
        realization_policy: fullmag_ir::RegionRealizationPolicyIR::Conformal,
    });
    let domain_asset = ir
        .geometry_assets
        .as_mut()
        .and_then(|assets| assets.fem_domain_mesh_asset.as_mut())
        .expect("inline FEM domain asset");
    let mesh = domain_asset.mesh.as_mut().expect("inline FEM mesh");
    mesh.nodes.push([0.0, 0.0, -1.0]);
    mesh.set_tet4_cells(vec![[0, 2, 1, 4], [0, 1, 2, 3]]);
    mesh.element_markers = vec![1, 2];
    mesh.set_tri3_facets(vec![[0, 1, 3], [0, 2, 4]]);
    mesh.boundary_markers = vec![1, 2];
    domain_asset
        .object_region_markers
        .push(fullmag_ir::FemDomainRegionMarkerIR {
            geometry_name: "strip:conformal_ms".to_string(),
            marker: 2,
        });
    ir.validation_profile.execution_mode = fullmag_ir::ExecutionMode::Strict;

    let planned = plan(&ir).expect(
        "canonical CPU planner must admit conformal DG0 Ms for the qualified exchange+Zeeman owner set",
    );
    let BackendPlanIR::Fem(fem_plan) = planned.backend_plan else {
        panic!("expected FEM plan");
    };
    assert!(fem_plan.material.ms_field.is_none());
    assert_eq!(
        fem_plan.ms_element_field.as_deref(),
        Some(&[0.7e6, 1.1e6][..])
    );
    assert!(fem_plan.enable_exchange);
    assert_ne!(
        fem_plan.use_consistent_mass,
        Some(true),
        "canonical conformal DG0 Ms planning must use lumped-moment projection"
    );
    assert_eq!(
        fem_plan.external_field,
        Some([0.02 / crate::util::MU0, 0.0, 0.0])
    );
}

#[test]
fn fem_object_frame_material_field_uses_owner_translation() {
    let mut ir = fem_minimal_test_ir();
    ir.geometry.entries = vec![fullmag_ir::GeometryEntryIR::Translate {
        name: "strip_geom".to_string(),
        base: Box::new(fullmag_ir::GeometryEntryIR::Box {
            name: "strip_base".to_string(),
            size: [1.0, 1.0, 1.0],
        }),
        by: [10.0, 0.0, 0.0],
    }];
    ir.regions = vec![fullmag_ir::RegionIR {
        name: "strip_region".to_string(),
        geometry: "strip_geom".to_string(),
    }];
    ir.magnets[0].region = "strip_region".to_string();
    if let Some(assets) = ir.geometry_assets.as_mut() {
        let domain_asset = assets
            .fem_domain_mesh_asset
            .as_mut()
            .expect("expected shared FEM domain asset");
        domain_asset.region_markers[0].geometry_name = "strip_geom".to_string();
        let mesh = domain_asset.mesh.as_mut().expect("expected inline mesh");
        mesh.nodes = vec![
            [10.0, 0.0, 0.0],
            [11.0, 0.0, 0.0],
            [10.0, 1.0, 0.0],
            [10.0, 0.0, 1.0],
        ];
    }
    ir.material_parameter_fields
        .push(fullmag_ir::MaterialParameterAssignmentIR {
            assignment_id: "translated_linear_ms".to_string(),
            owner_object: "strip".to_string(),
            region_id: None,
            parameter: fullmag_ir::MaterialParameterNameIR::Ms,
            value: fullmag_ir::MaterialParameterFieldIR::Linear {
                base: 800e3,
                gradient: [1e9, 0.0, 0.0],
                frame: fullmag_ir::RegionFrameIR::Object,
                unit: Some("A/m".to_string()),
            },
            priority: 10,
            conflict_policy: fullmag_ir::RegionConflictPolicyIR::Error,
        });

    let planned = plan(&ir).expect("translated object-frame field should plan");
    let BackendPlanIR::Fem(fem_plan) = &planned.backend_plan else {
        panic!("expected FEM plan");
    };
    let ms_field = fem_plan
        .material
        .ms_field
        .as_ref()
        .expect("expected translated Ms field");
    assert_eq!(ms_field[0], 800e3);
    assert_eq!(ms_field[1], 800e3 + 1e9);
}

#[test]
fn fem_sampled_ms_must_remain_positive_on_every_node() {
    let mut ir = fem_minimal_test_ir();
    ir.material_parameter_fields
        .push(fullmag_ir::MaterialParameterAssignmentIR {
            assignment_id: "invalid_linear_ms".to_string(),
            owner_object: "strip".to_string(),
            region_id: None,
            parameter: fullmag_ir::MaterialParameterNameIR::Ms,
            value: fullmag_ir::MaterialParameterFieldIR::Linear {
                base: 1.0,
                gradient: [-2.0, 0.0, 0.0],
                frame: fullmag_ir::RegionFrameIR::Object,
                unit: Some("A/m".to_string()),
            },
            priority: 10,
            conflict_policy: fullmag_ir::RegionConflictPolicyIR::Error,
        });

    let err = plan(&ir).expect_err("sampled Ms <= 0 must block FEM planning");
    assert!(
        err.reasons.iter().any(|reason| {
            reason.contains("resolved region-owned material parameter Ms")
                && reason.contains("invalid value")
        }),
        "unexpected planner errors: {:?}",
        err.reasons
    );
}

#[test]
fn fem_sharp_assignment_requires_conformal_in_strict() {
    let mut ir = fem_minimal_test_ir();
    ir.object_regions.push(fullmag_ir::ObjectRegionIR {
        region_id: "strip:assigned_defect".to_string(),
        owner_object: "strip".to_string(),
        name: "assigned_defect".to_string(),
        shape: fullmag_ir::RegionShapeIR::Box {
            size: [0.2, 0.2, 0.2],
            center: [0.5, 0.5, 0.5],
        },
        frame: fullmag_ir::RegionFrameIR::Object,
        enabled: true,
        priority: 20,
        mesh_policy: None,
        material_overrides: Vec::new(),
        texture_override: None,
        material_transition: Some(fullmag_ir::MaterialTransitionSpecIR::Sharp),
        realization_policy: fullmag_ir::RegionRealizationPolicyIR::Inherit,
    });
    ir.material_parameter_fields
        .push(fullmag_ir::MaterialParameterAssignmentIR {
            assignment_id: "assigned_aex".to_string(),
            owner_object: "strip".to_string(),
            region_id: Some("strip:assigned_defect".to_string()),
            parameter: fullmag_ir::MaterialParameterNameIR::Aex,
            value: fullmag_ir::MaterialParameterFieldIR::Constant {
                value: serde_json::json!(5e-12),
                unit: Some("J/m".to_string()),
            },
            priority: 20,
            conflict_policy: fullmag_ir::RegionConflictPolicyIR::Error,
        });
    ir.validation_profile.execution_mode = fullmag_ir::ExecutionMode::Strict;

    let err = plan(&ir)
        .expect_err("sharp region-scoped assignment must require conformal FEM realization");
    assert!(
        err.reasons.iter().any(|reason| {
            reason.contains("sharp parameter override for Aex/Ms")
                && reason.contains("strip:assigned_defect")
        }),
        "unexpected planner errors: {:?}",
        err.reasons
    );
}

#[test]
fn fem_default_region_ms_transition_does_not_require_conformal_boundary() {
    let mut ir = fem_minimal_test_ir();
    ir.object_regions.push(fullmag_ir::ObjectRegionIR {
        region_id: "strip:smooth_defect".to_string(),
        owner_object: "strip".to_string(),
        name: "smooth_defect".to_string(),
        shape: fullmag_ir::RegionShapeIR::Box {
            size: [0.2, 0.2, 0.2],
            center: [0.5, 0.5, 0.5],
        },
        frame: fullmag_ir::RegionFrameIR::Object,
        enabled: true,
        priority: 20,
        mesh_policy: None,
        material_overrides: vec![fullmag_ir::RegionMaterialOverrideIR {
            parameter: fullmag_ir::MaterialParameterNameIR::Ms,
            value: fullmag_ir::MaterialParameterFieldIR::Constant {
                value: serde_json::json!(700e3),
                unit: Some("A/m".to_string()),
            },
            priority: 20,
            conflict_policy: fullmag_ir::RegionConflictPolicyIR::Error,
        }],
        texture_override: None,
        material_transition: None,
        realization_policy: fullmag_ir::RegionRealizationPolicyIR::Inherit,
    });
    ir.validation_profile.execution_mode = fullmag_ir::ExecutionMode::Strict;

    let planned =
        plan(&ir).expect("default smooth Ms transition must not require a conformal FEM boundary");
    let ms_plan = planned
        .common
        .material_field_plans
        .iter()
        .find(|plan| plan.parameter == fullmag_ir::MaterialParameterNameIR::Ms)
        .expect("smooth region Ms override must produce a material field plan");
    assert!(
        ms_plan.requires_sampling,
        "smooth region Ms override must be realized by sampling"
    );
    assert!(
        ms_plan.requires_mesh_revision,
        "mesh_relative smooth region Ms override must depend on the mesh revision"
    );
}

#[test]
fn fem_equal_priority_overlapping_ms_overrides_block_planning() {
    let mut ir = fem_minimal_test_ir();
    for (region_id, value) in [
        ("strip:defect_a", serde_json::json!(700e3)),
        ("strip:defect_b", serde_json::json!(750e3)),
    ] {
        ir.object_regions.push(fullmag_ir::ObjectRegionIR {
            region_id: region_id.to_string(),
            owner_object: "strip".to_string(),
            name: region_id.rsplit(':').next().unwrap().to_string(),
            shape: fullmag_ir::RegionShapeIR::Sphere {
                radius: 2.0,
                center: [0.0, 0.0, 0.0],
            },
            frame: fullmag_ir::RegionFrameIR::Object,
            enabled: true,
            priority: 20,
            mesh_policy: None,
            material_overrides: vec![fullmag_ir::RegionMaterialOverrideIR {
                parameter: fullmag_ir::MaterialParameterNameIR::Ms,
                value: fullmag_ir::MaterialParameterFieldIR::Constant {
                    value,
                    unit: Some("A/m".to_string()),
                },
                priority: 20,
                conflict_policy: fullmag_ir::RegionConflictPolicyIR::Error,
            }],
            texture_override: None,
            material_transition: None,
            realization_policy: fullmag_ir::RegionRealizationPolicyIR::Inherit,
        });
    }

    let err = plan(&ir).expect_err("equal-priority overlapping Ms overrides must block planning");
    assert!(
        err.reasons.iter().any(|reason| {
            reason.contains("region-owned material parameter conflict")
                && reason.contains("overlapping regions assign different values for Ms")
                && reason.contains("priority 20")
        }),
        "unexpected planner errors: {:?}",
        err.reasons
    );
}

#[test]
fn fem_sharp_aex_region_requires_conformal_in_strict() {
    let mut ir = fem_minimal_test_ir();
    let region = fullmag_ir::ObjectRegionIR {
        region_id: "strip:defect".to_string(),
        owner_object: "strip".to_string(),
        name: "defect".to_string(),
        shape: fullmag_ir::RegionShapeIR::Sphere {
            radius: 0.1,
            center: [0.5, 0.5, 0.5],
        },
        frame: fullmag_ir::RegionFrameIR::Object,
        enabled: true,
        priority: 20,
        mesh_policy: None,
        material_overrides: vec![
            fullmag_ir::RegionMaterialOverrideIR {
                parameter: fullmag_ir::MaterialParameterNameIR::Aex,
                value: fullmag_ir::MaterialParameterFieldIR::Constant {
                    value: serde_json::json!(5e-12),
                    unit: Some("J/m".to_string()),
                },
                priority: 20,
                conflict_policy: fullmag_ir::RegionConflictPolicyIR::Error,
            },
            fullmag_ir::RegionMaterialOverrideIR {
                parameter: fullmag_ir::MaterialParameterNameIR::Ms,
                value: fullmag_ir::MaterialParameterFieldIR::Constant {
                    value: serde_json::json!(700e3),
                    unit: Some("A/m".to_string()),
                },
                priority: 20,
                conflict_policy: fullmag_ir::RegionConflictPolicyIR::Error,
            },
        ],
        texture_override: None,
        material_transition: Some(fullmag_ir::MaterialTransitionSpecIR::Sharp),
        realization_policy: fullmag_ir::RegionRealizationPolicyIR::Inherit,
    };
    ir.object_regions.push(region);
    ir.validation_profile.execution_mode = fullmag_ir::ExecutionMode::Strict;

    let err =
        plan(&ir).expect_err("sharp Aex override in non-conformal region must fail in strict mode");
    assert!(
        err.reasons.iter().any(|reason| {
            reason.contains("sharp parameter override for Aex/Ms in region 'strip:defect' requires a conformal boundary (domain marker) in strict mode")
        }),
        "unexpected planner errors: {:?}",
        err.reasons
    );
}

#[test]
fn fem_sharp_conformal_ms_and_aex_use_exclusive_cpu_dg0_realizations() {
    let mut ir = fem_minimal_test_ir();
    ir.materials[0].saturation_magnetisation = 0.7e6;
    ir.materials[0].exchange_stiffness = 8e-12;
    let region = fullmag_ir::ObjectRegionIR {
        region_id: "strip:conformal_defect".to_string(),
        owner_object: "strip".to_string(),
        name: "conformal_defect".to_string(),
        shape: fullmag_ir::RegionShapeIR::Box {
            size: [0.2, 0.2, 0.2],
            center: [0.0, 0.0, 0.0],
        },
        frame: fullmag_ir::RegionFrameIR::Object,
        enabled: true,
        priority: 20,
        mesh_policy: None,
        material_overrides: vec![
            fullmag_ir::RegionMaterialOverrideIR {
                parameter: fullmag_ir::MaterialParameterNameIR::Aex,
                value: fullmag_ir::MaterialParameterFieldIR::Constant {
                    value: serde_json::json!(13e-12),
                    unit: Some("J/m".to_string()),
                },
                priority: 20,
                conflict_policy: fullmag_ir::RegionConflictPolicyIR::Error,
            },
            fullmag_ir::RegionMaterialOverrideIR {
                parameter: fullmag_ir::MaterialParameterNameIR::Ms,
                value: fullmag_ir::MaterialParameterFieldIR::Constant {
                    value: serde_json::json!(1.1e6),
                    unit: Some("A/m".to_string()),
                },
                priority: 20,
                conflict_policy: fullmag_ir::RegionConflictPolicyIR::Error,
            },
        ],
        texture_override: None,
        material_transition: Some(fullmag_ir::MaterialTransitionSpecIR::Sharp),
        realization_policy: fullmag_ir::RegionRealizationPolicyIR::Conformal,
    };
    ir.object_regions.push(region);
    if let Some(assets) = ir.geometry_assets.as_mut() {
        if let Some(domain_asset) = assets.fem_domain_mesh_asset.as_mut() {
            if let Some(mesh) = domain_asset.mesh.as_mut() {
                mesh.nodes = vec![
                    [0.0, 0.0, 0.0],
                    [1.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0],
                    [0.0, 0.0, 1.0],
                    [0.0, 0.0, -1.0],
                ];
                // The two region markers meet at the shared face (0, 1, 2).
                mesh.set_tet4_cells(vec![[0, 2, 1, 4], [0, 1, 2, 3]]);
                mesh.element_markers = vec![1, 2];
                mesh.set_tri3_facets(vec![[0, 1, 3], [0, 2, 4]]);
                mesh.boundary_markers = vec![1, 2];
            }
            domain_asset
                .object_region_markers
                .push(fullmag_ir::FemDomainRegionMarkerIR {
                    geometry_name: "strip:conformal_defect".to_string(),
                    marker: 2,
                });
        }
    }
    ir.validation_profile.execution_mode = fullmag_ir::ExecutionMode::Strict;

    let planned = plan(&ir).expect("conformal CPU Ms/Aex must remain exclusively DG0");
    let BackendPlanIR::Fem(fem) = planned.backend_plan else {
        panic!("expected FEM plan");
    };
    assert!(fem.material.ms_field.is_none());
    assert!(fem.material.a_field.is_none());
    assert_eq!(fem.ms_element_field.as_deref(), Some(&[0.7e6, 1.1e6][..]));
    assert_eq!(fem.a_element_field.as_deref(), Some(&[8e-12, 13e-12][..]));

    ir.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({"device": "gpu"}),
    );
    let planned_gpu = plan(&ir).expect("conformal GPU lumped-moment Ms/Aex must plan cleanly");
    let BackendPlanIR::Fem(fem_gpu) = planned_gpu.backend_plan else {
        panic!("expected GPU FEM plan");
    };
    assert_eq!(fem_gpu.ms_element_field.as_deref(), Some(&[0.7e6, 1.1e6][..]));
    assert_eq!(fem_gpu.a_element_field.as_deref(), Some(&[8e-12, 13e-12][..]));
    assert_ne!(fem_gpu.use_consistent_mass, Some(true));
}

#[test]
fn fem_planner_rejects_conflicting_nodal_and_element_coefficient_realizations() {
    for (parameter, nodal_location, element_location, value, unit) in [
        (
            fullmag_ir::MaterialParameterNameIR::Ms,
            "material.ms_field",
            "ms_element_field",
            serde_json::json!(1.1e6),
            "A/m",
        ),
        (
            fullmag_ir::MaterialParameterNameIR::Aex,
            "material.a_field",
            "a_element_field",
            serde_json::json!(8e-12),
            "J/m",
        ),
    ] {
        let mut ir = fem_minimal_test_ir();
        let parameter_name = match parameter {
            fullmag_ir::MaterialParameterNameIR::Ms => "Ms",
            fullmag_ir::MaterialParameterNameIR::Aex => "A",
            _ => unreachable!("this test only covers Ms and Aex"),
        };
        let (nodal_base, nodal_gradient) = match parameter {
            fullmag_ir::MaterialParameterNameIR::Ms => (800e3, 1e9),
            fullmag_ir::MaterialParameterNameIR::Aex => (13e-12, 1e-12),
            _ => unreachable!("this test only covers Ms and Aex"),
        };
        ir.material_parameter_fields
            .push(fullmag_ir::MaterialParameterAssignmentIR {
                assignment_id: format!("nodal_{parameter_name}"),
                owner_object: "strip".to_string(),
                region_id: None,
                parameter,
                value: fullmag_ir::MaterialParameterFieldIR::Linear {
                    base: nodal_base,
                    gradient: [nodal_gradient, 0.0, 0.0],
                    frame: fullmag_ir::RegionFrameIR::Object,
                    unit: Some(unit.to_string()),
                },
                priority: 10,
                conflict_policy: fullmag_ir::RegionConflictPolicyIR::Error,
            });
        ir.object_regions.push(fullmag_ir::ObjectRegionIR {
            region_id: format!("strip:sharp_{parameter_name}"),
            owner_object: "strip".to_string(),
            name: format!("sharp_{parameter_name}"),
            shape: fullmag_ir::RegionShapeIR::Box {
                size: [0.2, 0.2, 0.2],
                center: [0.0, 0.0, 0.0],
            },
            frame: fullmag_ir::RegionFrameIR::Object,
            enabled: true,
            priority: 20,
            mesh_policy: None,
            material_overrides: vec![fullmag_ir::RegionMaterialOverrideIR {
                parameter,
                value: fullmag_ir::MaterialParameterFieldIR::Constant {
                    value,
                    unit: Some(unit.to_string()),
                },
                priority: 20,
                conflict_policy: fullmag_ir::RegionConflictPolicyIR::Error,
            }],
            texture_override: None,
            material_transition: Some(fullmag_ir::MaterialTransitionSpecIR::Sharp),
            realization_policy: fullmag_ir::RegionRealizationPolicyIR::Conformal,
        });
        let domain_asset = ir
            .geometry_assets
            .as_mut()
            .and_then(|assets| assets.fem_domain_mesh_asset.as_mut())
            .expect("conflicting-realization test needs an inline domain mesh");
        let mesh = domain_asset
            .mesh
            .as_mut()
            .expect("conflicting-realization test mesh is inline");
        mesh.nodes.push([0.0, 0.0, -1.0]);
        mesh.push_tet4_cell([0, 2, 1, 4]).unwrap();
        mesh.element_markers.push(2);
        mesh.push_tri3_facet([0, 2, 4]).unwrap();
        mesh.boundary_markers.push(2);
        domain_asset
            .object_region_markers
            .push(fullmag_ir::FemDomainRegionMarkerIR {
                geometry_name: format!("strip:sharp_{parameter_name}"),
                marker: 2,
            });
        ir.validation_profile.execution_mode = fullmag_ir::ExecutionMode::Strict;

        let error = plan(&ir).expect_err(
            "a nodal P1 and element DG0 payload for one FEM coefficient must be rejected",
        );
        assert!(
            error.reasons.iter().any(|reason| {
                reason.contains(parameter_name)
                    && reason.contains(nodal_location)
                    && reason.contains(element_location)
            }),
            "{parameter_name} conflict must name the coefficient and both locations: {:?}",
            error.reasons
        );
    }
}

#[test]
fn fem_cpu_relaxation_rejects_conflicting_nodal_and_element_ms_before_native_create() {
    let mut ir = fem_minimal_test_ir();
    ir.materials.push(fullmag_ir::MaterialIR {
        name: "Co".to_string(),
        saturation_magnetisation: 1.1e6,
        exchange_stiffness: 13e-12,
        damping: 0.02,
        uniaxial_anisotropy: None,
        anisotropy_axis: None,
        uniaxial_anisotropy_k2: None,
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
        ..Default::default()
    });
    ir.geometry.entries.push(GeometryEntryIR::Box {
        name: "second".to_string(),
        size: [1.0, 1.0, 1.0],
    });
    ir.regions.push(fullmag_ir::RegionIR {
        name: "second".to_string(),
        geometry: "second".to_string(),
    });
    ir.magnets.push(fullmag_ir::MagnetIR {
        object_id: None,
        name: "second".to_string(),
        region: "second".to_string(),
        material: "Co".to_string(),
        initial_magnetization: None,
        absorbing_boundary: None,
    });
    ir.object_regions.push(fullmag_ir::ObjectRegionIR {
        region_id: "second:conformal_material".to_string(),
        owner_object: "second".to_string(),
        name: "conformal_material".to_string(),
        shape: fullmag_ir::RegionShapeIR::Box {
            size: [1.0, 1.0, 1.0],
            center: [0.0, 0.0, 0.0],
        },
        frame: fullmag_ir::RegionFrameIR::Object,
        enabled: true,
        priority: 1,
        mesh_policy: None,
        material_overrides: vec![
            fullmag_ir::RegionMaterialOverrideIR {
                parameter: fullmag_ir::MaterialParameterNameIR::Ms,
                value: fullmag_ir::MaterialParameterFieldIR::Constant {
                    value: serde_json::json!(1.2e6),
                    unit: Some("A/m".to_string()),
                },
                priority: 1,
                conflict_policy: fullmag_ir::RegionConflictPolicyIR::Error,
            },
            fullmag_ir::RegionMaterialOverrideIR {
                parameter: fullmag_ir::MaterialParameterNameIR::Aex,
                value: fullmag_ir::MaterialParameterFieldIR::Constant {
                    value: serde_json::json!(15e-12),
                    unit: Some("J/m".to_string()),
                },
                priority: 1,
                conflict_policy: fullmag_ir::RegionConflictPolicyIR::Error,
            },
        ],
        texture_override: None,
        material_transition: Some(fullmag_ir::MaterialTransitionSpecIR::Sharp),
        realization_policy: fullmag_ir::RegionRealizationPolicyIR::Conformal,
    });
    let domain_asset = ir
        .geometry_assets
        .as_mut()
        .and_then(|assets| assets.fem_domain_mesh_asset.as_mut())
        .expect("shared-domain test needs an inline mesh");
    let mesh = domain_asset
        .mesh
        .as_mut()
        .expect("shared-domain mesh is inline");
    mesh.nodes.extend([
        [0.0, 0.0, 2.0],
        [1.0, 0.0, 2.0],
        [0.0, 1.0, 2.0],
        [0.0, 0.0, 3.0],
        [0.0, 0.0, 4.0],
        [1.0, 0.0, 4.0],
        [0.0, 1.0, 4.0],
        [0.0, 0.0, 5.0],
    ]);
    mesh.push_tet4_cell([4, 5, 6, 7]).unwrap();
    mesh.element_markers.push(2);
    mesh.push_tri3_facet([4, 5, 6]).unwrap();
    mesh.boundary_markers.push(2);
    mesh.push_tet4_cell([8, 9, 10, 11]).unwrap();
    mesh.element_markers.push(3);
    mesh.push_tri3_facet([8, 9, 10]).unwrap();
    mesh.boundary_markers.push(3);
    domain_asset
        .region_markers
        .push(fullmag_ir::FemDomainRegionMarkerIR {
            geometry_name: "second".to_string(),
            marker: 2,
        });
    domain_asset
        .object_region_markers
        .push(fullmag_ir::FemDomainRegionMarkerIR {
            geometry_name: "second:conformal_material".to_string(),
            marker: 3,
        });
    ir.validation_profile.execution_mode = fullmag_ir::ExecutionMode::Strict;

    ir.study = fullmag_ir::StudyIR::Relaxation {
        algorithm: fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb,
        dynamics: None,
        stop: fullmag_ir::RelaxStopIR {
            torque_tolerance_apm: Some(1e-3),
            energy_tolerance_j: None,
            max_steps: Some(1),
            max_relaxation_time_s: None,
        },
        sampling: ir.study.sampling().clone(),
        mechanics: None,
    };
    let error = plan(&ir)
        .expect_err("public CPU relaxation payload must reject conflicting Ms realizations");
    assert!(
        error.reasons.iter().any(|reason| {
            reason.contains("Ms")
                && reason.contains("material.ms_field")
                && reason.contains("ms_element_field")
        }),
        "unexpected planner errors: {:?}",
        error.reasons
    );
}

#[test]
fn fem_sharp_aex_conformal_marker_metadata_without_mesh_domain_still_blocks() {
    let mut ir = fem_minimal_test_ir();
    ir.object_regions.push(fullmag_ir::ObjectRegionIR {
        region_id: "strip:fake_conformal_defect".to_string(),
        owner_object: "strip".to_string(),
        name: "fake_conformal_defect".to_string(),
        shape: fullmag_ir::RegionShapeIR::Box {
            size: [0.2, 0.2, 0.2],
            center: [0.0, 0.0, 0.0],
        },
        frame: fullmag_ir::RegionFrameIR::Object,
        enabled: true,
        priority: 20,
        mesh_policy: None,
        material_overrides: vec![fullmag_ir::RegionMaterialOverrideIR {
            parameter: fullmag_ir::MaterialParameterNameIR::Aex,
            value: fullmag_ir::MaterialParameterFieldIR::Constant {
                value: serde_json::json!(5e-12),
                unit: Some("J/m".to_string()),
            },
            priority: 20,
            conflict_policy: fullmag_ir::RegionConflictPolicyIR::Error,
        }],
        texture_override: None,
        material_transition: Some(fullmag_ir::MaterialTransitionSpecIR::Sharp),
        realization_policy: fullmag_ir::RegionRealizationPolicyIR::Conformal,
    });
    if let Some(assets) = ir.geometry_assets.as_mut() {
        if let Some(domain_asset) = assets.fem_domain_mesh_asset.as_mut() {
            domain_asset
                .object_region_markers
                .push(fullmag_ir::FemDomainRegionMarkerIR {
                    geometry_name: "strip:fake_conformal_defect".to_string(),
                    marker: 2,
                });
        }
    }
    ir.validation_profile.execution_mode = fullmag_ir::ExecutionMode::Strict;

    let err = plan(&ir)
        .expect_err("metadata-only object_region_marker must not satisfy strict conformal policy");
    assert!(
        err.reasons.iter().any(|reason| {
            reason.contains("sharp parameter override for Aex/Ms")
                && reason.contains("requires a conformal boundary")
        }),
        "unexpected planner errors: {:?}",
        err.reasons
    );
}

#[test]
fn fem_sharp_aex_region_requires_project_policy_in_extended_without_conformal_marker() {
    let mut ir = fem_minimal_test_ir();
    let region = fullmag_ir::ObjectRegionIR {
        region_id: "strip:defect".to_string(),
        owner_object: "strip".to_string(),
        name: "defect".to_string(),
        shape: fullmag_ir::RegionShapeIR::Sphere {
            radius: 0.1,
            center: [0.5, 0.5, 0.5],
        },
        frame: fullmag_ir::RegionFrameIR::Object,
        enabled: true,
        priority: 20,
        mesh_policy: None,
        material_overrides: vec![fullmag_ir::RegionMaterialOverrideIR {
            parameter: fullmag_ir::MaterialParameterNameIR::Aex,
            value: fullmag_ir::MaterialParameterFieldIR::Constant {
                value: serde_json::json!(5e-12),
                unit: Some("J/m".to_string()),
            },
            priority: 20,
            conflict_policy: fullmag_ir::RegionConflictPolicyIR::Error,
        }],
        texture_override: None,
        material_transition: Some(fullmag_ir::MaterialTransitionSpecIR::Sharp),
        realization_policy: fullmag_ir::RegionRealizationPolicyIR::Inherit,
    };
    ir.object_regions.push(region);
    ir.validation_profile.execution_mode = fullmag_ir::ExecutionMode::Extended;

    let err = plan(&ir)
        .expect_err("extended FEM projection must require explicit realization_policy='project'");
    assert!(
        err.reasons.iter().any(|reason| {
            reason.contains("requires conformal boundary")
                && reason.contains("to allow projection, set realization_policy='project'")
        }),
        "unexpected planner errors: {:?}",
        err.reasons
    );
}

#[test]
fn fem_sharp_aex_region_allows_projection_in_extended_with_warning() {
    let mut ir = fem_minimal_test_ir();
    let region = fullmag_ir::ObjectRegionIR {
        region_id: "strip:defect".to_string(),
        owner_object: "strip".to_string(),
        name: "defect".to_string(),
        shape: fullmag_ir::RegionShapeIR::Sphere {
            radius: 0.1,
            center: [0.5, 0.5, 0.5],
        },
        frame: fullmag_ir::RegionFrameIR::Object,
        enabled: true,
        priority: 20,
        mesh_policy: None,
        material_overrides: vec![fullmag_ir::RegionMaterialOverrideIR {
            parameter: fullmag_ir::MaterialParameterNameIR::Aex,
            value: fullmag_ir::MaterialParameterFieldIR::Constant {
                value: serde_json::json!(5e-12),
                unit: Some("J/m".to_string()),
            },
            priority: 20,
            conflict_policy: fullmag_ir::RegionConflictPolicyIR::Error,
        }],
        texture_override: None,
        material_transition: Some(fullmag_ir::MaterialTransitionSpecIR::Sharp),
        realization_policy: fullmag_ir::RegionRealizationPolicyIR::Project,
    };
    ir.object_regions.push(region);
    ir.validation_profile.execution_mode = fullmag_ir::ExecutionMode::Extended;

    let planned = plan(&ir).expect("sharp Aex override in non-conformal region must be allowed in extended mode with project policy");

    let aex_plan = planned
        .common
        .material_field_plans
        .iter()
        .find(|p| p.parameter == fullmag_ir::MaterialParameterNameIR::Aex)
        .expect("expected material field plan for Aex");
    assert!(
        aex_plan.warnings.iter().any(|warning| {
            warning.contains("sharp parameter override for Aex")
                && warning.contains("in region 'strip:defect' requires conformal boundary, but no domain marker was found in the mesh; projected approximation will be used")
        }),
        "expected projection warning in Aex plan, got warnings: {:?}",
        aex_plan.warnings
    );
    assert_eq!(
        aex_plan.realization_method.as_deref(),
        Some("projected_nodal_sampling")
    );
    let statistics = aex_plan
        .statistics
        .as_ref()
        .expect("projected nodal field must expose realization statistics");
    assert_eq!(statistics.sample_count, 4);
    assert!(
        planned
            .provenance
            .notes
            .iter()
            .any(|note| { note.contains("projected approximation will be used") }),
        "projection warning must be preserved in execution provenance: {:?}",
        planned.provenance.notes
    );
}

#[test]
fn fem_sharp_aex_project_policy_with_real_marker_still_uses_projection_warning() {
    let mut ir = fem_minimal_test_ir();
    let region = fullmag_ir::ObjectRegionIR {
        region_id: "strip:projected_conformal_defect".to_string(),
        owner_object: "strip".to_string(),
        name: "projected_conformal_defect".to_string(),
        shape: fullmag_ir::RegionShapeIR::Box {
            size: [0.2, 0.2, 0.2],
            center: [0.0, 0.0, 0.0],
        },
        frame: fullmag_ir::RegionFrameIR::Object,
        enabled: true,
        priority: 20,
        mesh_policy: None,
        material_overrides: vec![fullmag_ir::RegionMaterialOverrideIR {
            parameter: fullmag_ir::MaterialParameterNameIR::Aex,
            value: fullmag_ir::MaterialParameterFieldIR::Constant {
                value: serde_json::json!(5e-12),
                unit: Some("J/m".to_string()),
            },
            priority: 20,
            conflict_policy: fullmag_ir::RegionConflictPolicyIR::Error,
        }],
        texture_override: None,
        material_transition: Some(fullmag_ir::MaterialTransitionSpecIR::Sharp),
        realization_policy: fullmag_ir::RegionRealizationPolicyIR::Project,
    };
    ir.object_regions.push(region);
    if let Some(assets) = ir.geometry_assets.as_mut() {
        if let Some(domain_asset) = assets.fem_domain_mesh_asset.as_mut() {
            if let Some(mesh) = domain_asset.mesh.as_mut() {
                mesh.nodes = vec![
                    [1.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0],
                    [0.0, 0.0, 1.0],
                    [1.0, 1.0, 1.0],
                    [0.0, 0.0, 0.0],
                    [0.05, 0.0, 0.0],
                    [0.0, 0.05, 0.0],
                    [0.0, 0.0, 0.05],
                ];
                mesh.set_tet4_cells(vec![[0, 1, 2, 3], [4, 5, 6, 7]]);
                mesh.element_markers = vec![1, 2];
                mesh.set_tri3_facets(vec![[0, 1, 2], [4, 5, 6]]);
                mesh.boundary_markers = vec![1, 2];
            }
            domain_asset
                .object_region_markers
                .push(fullmag_ir::FemDomainRegionMarkerIR {
                    geometry_name: "strip:projected_conformal_defect".to_string(),
                    marker: 2,
                });
        }
    }
    ir.validation_profile.execution_mode = fullmag_ir::ExecutionMode::Extended;

    let planned = plan(&ir).expect(
        "explicit Project policy must be allowed in extended mode even when a real marker exists",
    );
    let aex_plan = planned
        .common
        .material_field_plans
        .iter()
        .find(|p| p.parameter == fullmag_ir::MaterialParameterNameIR::Aex)
        .expect("expected material field plan for Aex");
    assert_eq!(
        aex_plan.realization_method.as_deref(),
        Some("projected_nodal_sampling")
    );
    assert!(
        aex_plan.warnings.iter().any(|warning| {
            warning.contains("explicit project policy was requested despite an available conformal domain marker")
                && warning.contains("projected approximation will be used")
        }),
        "expected explicit-project warning, got warnings: {:?}",
        aex_plan.warnings
    );
    assert!(
        !aex_plan
            .warnings
            .iter()
            .any(|warning| warning.contains("no domain marker was found")),
        "projected conformal-marker warning must not claim that the marker is missing: {:?}",
        aex_plan.warnings
    );
    assert!(
        planned.provenance.notes.iter().any(|note| {
            note.contains("explicit project policy was requested despite an available conformal domain marker")
        }),
        "explicit-project warning must be preserved in execution provenance: {:?}",
        planned.provenance.notes
    );
}

fn minimal_hysteresis_study() -> StudyIR {
    StudyIR::Hysteresis {
        field_min_mT: Some(-10.0),
        field_max_mT: Some(10.0),
        field_step_mT: Some(10.0),
        field_values_mT: None,
        direction: Some([0.0, 0.0, 1.0]),
        orientation: Some(fullmag_ir::FieldOrientationIR::Preset {
            preset_name: "oop_positive".to_string(),
        }),
        measurement_axis: fullmag_ir::MeasurementAxisIR::field_axis(),
        angular_family: None,
        initial_protocol: "as_authored".to_string(),
        initial_state_ref: None,
        saturation: None,
        branch_mode: "major_loop".to_string(),
        settle_pipeline: Some(fullmag_ir::SettlePipelineIR::Sequence {
            steps: vec![fullmag_ir::SettleStepIR::Relax {
                method: "llg_overdamped".to_string(),
                alpha: 1.0,
                torque_tolerance: 1.0e-5,
                max_steps: 25,
                applies_to: None,
                stop_criteria: None,
                timestep_s: None,
                max_pseudotime_s: None,
                max_physical_time_s: None,
                on_non_convergence: "continue_with_warning".to_string(),
                retry_timestep_scale: None,
                retry_max_attempts: None,
            }],
        }),
        storage: Some(fullmag_ir::HysteresisStorageIR {
            scalar_history: true,
            magnetization: "none".to_string(),
            every_n: 1,
            key_events: false,
            key_event_threshold_dm: 0.02,
        }),
        field_schedule: None,
        field_unit_provenance: None,
        schedule_refinements: None,
        adaptive_refinement: None,
        minor_loops: None,
        record_electrical: false,
        per_layer_magnetization: false,
        dc_bias_current: 0.0,
        circuit_id: None,
        sampling: SamplingIR {
            table_autosave: None,
            stage_autosave: None,
            outputs: vec![OutputIR::Scalar {
                name: "mx".to_string(),
                every_seconds: 1.0e-12,
            }],
        },
    }
}

#[test]
fn hysteresis_fdm_study_plans_as_canonical_hysteresis_workflow() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.study = minimal_hysteresis_study();

    let planned = plan(&ir).expect("canonical FDM hysteresis stage should plan");

    match planned.backend_plan {
        BackendPlanIR::Fdm(fdm) => {
            assert!(
                fdm.relaxation.is_none(),
                "hysteresis settle pipeline must remain owned by the hysteresis workflow, not lowered as a global relaxation control"
            );
            assert!(
                fdm.external_field.is_none(),
                "per-point hysteresis fields must be injected by the hysteresis runtime, not frozen in the base FDM plan"
            );
        }
        other => panic!("expected FDM plan for bootstrap hysteresis study, got {other:?}"),
    }
}

#[test]
fn hysteresis_fem_study_plans_as_canonical_hysteresis_workflow() {
    let mut ir = fem_minimal_test_ir();
    ir.study = minimal_hysteresis_study();

    let planned = plan(&ir).expect("canonical FEM hysteresis stage should plan");

    match planned.backend_plan {
        BackendPlanIR::Fem(fem) => {
            assert!(
                fem.relaxation.is_none(),
                "hysteresis settle pipeline must remain owned by the hysteresis workflow, not lowered as a global FEM relaxation control"
            );
            assert!(
                fem.external_field.is_none(),
                "per-point hysteresis fields must be injected by the hysteresis runtime, not frozen in the base FEM plan"
            );
        }
        other => panic!("expected FEM plan for FEM hysteresis study, got {other:?}"),
    }
}

#[test]
fn hysteresis_planner_reports_ir_validation_errors() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.study = minimal_hysteresis_study();
    if let StudyIR::Hysteresis { field_step_mT, .. } = &mut ir.study {
        *field_step_mT = Some(0.0);
    }

    let error = plan(&ir).expect_err("zero hysteresis field step must fail planning");

    assert!(
        error
            .reasons
            .iter()
            .any(|reason| reason.contains("field_step_mT must not be zero")),
        "planner must surface hysteresis IR validation errors, got {:?}",
        error.reasons
    );
}

#[test]
fn fdm_grid_count_overflow_is_rejected() {
    let counts = [u32::MAX, u32::MAX, 2];
    let error = crate::geometry::checked_fdm_grid_cost(counts, 1)
        .expect_err("grid cell-count multiplication must reject u64 overflow");

    assert!(error
        .reasons
        .iter()
        .any(|reason| reason.contains("fdm_grid_count_overflow")));
    assert!(error
        .reasons
        .iter()
        .any(|reason| { reason.contains("4294967295") && reason.contains("requested_counts") }));
}

#[test]
fn fdm_grid_memory_budget_is_rejected() {
    let counts = [1_000, 1_000, 1_000];
    let error = crate::geometry::checked_fdm_grid_cost(counts, 16)
        .expect_err("grid allocation must reject a cost above the lane budget");

    assert!(error
        .reasons
        .iter()
        .any(|reason| reason.contains("fdm_grid_memory_budget_exceeded")));
    assert!(error
        .reasons
        .iter()
        .any(|reason| { reason.contains("1000") && reason.contains("requested_counts") }));
}

#[test]
fn fdm_per_magnet_cells_resolve_without_hidden_fallback() {
    let mut per_magnet = BTreeMap::new();
    per_magnet.insert(
        "left".to_string(),
        fullmag_ir::FdmGridHintsIR {
            cell: [1e-9, 2e-9, 3e-9],
        },
    );
    per_magnet.insert(
        "right".to_string(),
        fullmag_ir::FdmGridHintsIR {
            cell: [2e-9, 2e-9, 3e-9],
        },
    );
    let hints = fullmag_ir::FdmHintsIR {
        cell: [0.0; 3],
        default_cell: None,
        per_magnet: Some(per_magnet),
        demag: None,
        boundary_correction: None,
        boundary_phi_floor: None,
        boundary_delta_min: None,
        projection_policy: None,
    };

    assert_eq!(cell_for_magnet(&hints, "left").unwrap(), [1e-9, 2e-9, 3e-9]);
    assert!(cell_for_magnet(&hints, "missing")
        .unwrap_err()
        .contains("missing"));
    assert!(fdm_default_cell(&hints).is_err());
}

#[test]
fn fdm_single_grid_plan_uses_per_magnet_cell_without_default() {
    let mut ir = ProblemIR::bootstrap_example();
    let magnet_name = ir.magnets[0].name.clone();
    let mut per_magnet = BTreeMap::new();
    per_magnet.insert(
        magnet_name,
        fullmag_ir::FdmGridHintsIR {
            cell: [1e-9, 2e-9, 3e-9],
        },
    );
    let fdm = ir
        .backend_policy
        .discretization_hints
        .as_mut()
        .and_then(|hints| hints.fdm.as_mut())
        .expect("bootstrap must carry FDM hints");
    fdm.cell = [0.0; 3];
    fdm.default_cell = None;
    fdm.per_magnet = Some(per_magnet);

    let planned = plan(&ir).expect("single-grid per-magnet cell should plan");
    match planned.backend_plan {
        BackendPlanIR::Fdm(single) => {
            assert_eq!(single.cell_size, [1e-9, 2e-9, 3e-9]);
        }
        other => panic!("expected FDM single-grid plan, got {other:?}"),
    }
}

#[test]
fn fdm_multilayer_plan_resolves_complete_per_magnet_map_without_default() {
    let mut ir = stacked_two_body_multilayer_problem();
    let mut per_magnet = BTreeMap::new();
    for magnet in &ir.magnets {
        per_magnet.insert(
            magnet.name.clone(),
            fullmag_ir::FdmGridHintsIR {
                cell: [2e-9, 2e-9, 2e-9],
            },
        );
    }
    let fdm = ir
        .backend_policy
        .discretization_hints
        .as_mut()
        .and_then(|hints| hints.fdm.as_mut())
        .expect("stacked fixture must carry FDM hints");
    fdm.cell = [0.0; 3];
    fdm.default_cell = None;
    fdm.per_magnet = Some(per_magnet);

    let planned = plan(&ir).expect("complete per-magnet map should plan");
    match planned.backend_plan {
        BackendPlanIR::FdmMultilayer(multilayer) => {
            assert_eq!(multilayer.layers.len(), 2);
            assert!(multilayer
                .layers
                .iter()
                .all(|layer| layer.native_cell_size == [2e-9, 2e-9, 2e-9]));
        }
        other => panic!("expected FDM multilayer plan, got {other:?}"),
    }
}

#[test]
fn fdm_multilayer_plan_rejects_missing_or_conflicting_per_magnet_cells() {
    let mut missing = stacked_two_body_multilayer_problem();
    let mut only_free = BTreeMap::new();
    only_free.insert(
        "free".to_string(),
        fullmag_ir::FdmGridHintsIR {
            cell: [2e-9, 2e-9, 2e-9],
        },
    );
    let fdm = missing
        .backend_policy
        .discretization_hints
        .as_mut()
        .and_then(|hints| hints.fdm.as_mut())
        .expect("stacked fixture must carry FDM hints");
    fdm.cell = [0.0; 3];
    fdm.default_cell = None;
    fdm.per_magnet = Some(only_free);
    let error = plan(&missing).expect_err("missing layer override must fail closed");
    assert!(
        error
            .reasons
            .iter()
            .any(|reason| { reason.contains("ref") && reason.contains("missing cell override") }),
        "unexpected reasons: {:?}",
        error.reasons
    );

    let mut conflicting = stacked_two_body_multilayer_problem();
    let mut per_magnet = BTreeMap::new();
    per_magnet.insert(
        "free".to_string(),
        fullmag_ir::FdmGridHintsIR {
            cell: [1e-9, 2e-9, 2e-9],
        },
    );
    per_magnet.insert(
        "ref".to_string(),
        fullmag_ir::FdmGridHintsIR {
            cell: [2e-9, 2e-9, 2e-9],
        },
    );
    let fdm = conflicting
        .backend_policy
        .discretization_hints
        .as_mut()
        .and_then(|hints| hints.fdm.as_mut())
        .expect("stacked fixture must carry FDM hints");
    fdm.cell = [0.0; 3];
    fdm.default_cell = None;
    fdm.per_magnet = Some(per_magnet);
    let error = plan(&conflicting).expect_err("conflicting native cells must fail closed");
    assert!(error.reasons.iter().any(|reason| {
        reason.contains("requires default_cell when per_magnet cell overrides differ")
    }));
}

#[test]
fn fdm_difference_preserves_translated_operand_and_finite_height() {
    let base = fullmag_ir::GeometryEntryIR::Box {
        name: "base".to_string(),
        size: [4.0, 4.0, 4.0],
    };
    let tool = fullmag_ir::GeometryEntryIR::Translate {
        name: "tool".to_string(),
        base: Box::new(fullmag_ir::GeometryEntryIR::Cylinder {
            name: "tool_base".to_string(),
            radius: 1.0,
            height: 2.0,
            axis: [0.0, 0.0, 1.0],
        }),
        by: [1.0, 0.0, 0.0],
    };
    let shape = ir_to_shape(&fullmag_ir::GeometryEntryIR::Difference {
        name: "difference".to_string(),
        base: Box::new(base.clone()),
        tool: Box::new(tool),
    })
    .expect("difference should lower");
    let mut errors = Vec::new();
    let (_size, mask, cells, origin) = voxelize_shape(&shape, [1.0; 3], &mut errors);
    assert!(
        errors.is_empty(),
        "unexpected voxelization errors: {errors:?}"
    );
    assert_eq!(cells, [4, 4, 4]);
    assert_eq!(origin, [-2.0, -2.0, -2.0]);
    let mask = mask.expect("bounded CSG should produce a mask");
    let removed: Vec<usize> = mask
        .iter()
        .enumerate()
        .filter_map(|(index, active)| (!active).then_some(index))
        .collect();
    assert_eq!(
        removed,
        vec![22, 23, 26, 27, 38, 39, 42, 43],
        "translated cylinder must only cut its x/y footprint and finite z span"
    );

    let box_tool = fullmag_ir::GeometryEntryIR::Translate {
        name: "box_tool".to_string(),
        base: Box::new(fullmag_ir::GeometryEntryIR::Box {
            name: "box_tool_base".to_string(),
            size: [2.0, 2.0, 2.0],
        }),
        by: [1.0, 0.0, 0.0],
    };
    let box_shape = ir_to_shape(&fullmag_ir::GeometryEntryIR::Difference {
        name: "box_difference".to_string(),
        base: Box::new(base),
        tool: Box::new(box_tool),
    })
    .expect("box difference should lower");
    let mut box_errors = Vec::new();
    let (_, box_mask, _, _) = voxelize_shape(&box_shape, [1.0; 3], &mut box_errors);
    assert!(
        box_errors.is_empty(),
        "unexpected box CSG errors: {box_errors:?}"
    );
    let box_removed: Vec<usize> = box_mask
        .expect("bounded CSG should produce a mask")
        .iter()
        .enumerate()
        .filter_map(|(index, active)| (!active).then_some(index))
        .collect();
    assert_eq!(
        box_removed, removed,
        "translated box and cylinder fixtures must share the canonical active-cell fingerprint"
    );
}

mod eigen_output_validation_tests {
    use crate::validate::validate_eigen_outputs;
    use fullmag_ir::{OutputIR, SampleSelectorIR};

    #[test]
    fn all_modes_is_valid_and_conflicting_or_duplicate_requests_are_rejected() {
        let output = OutputIR::EigenMode {
            field: "mode".into(),
            all_modes: true,
            indices: vec![],
            branches: vec![],
            sample_selector: None,
            profile: fullmag_ir::ModalStorageProfileIR::Scientific,
            legacy_export: false,
        };
        let mut errors = Vec::new();
        validate_eigen_outputs(&[output.clone()], None, false, &mut errors);
        assert!(errors.is_empty(), "{errors:?}");
        validate_eigen_outputs(&[output.clone(), output.clone()], None, false, &mut errors);
        assert!(errors.iter().any(|error| error.contains("all modes more than once")));
        errors.clear();
        let mut conflicting = output;
        if let OutputIR::EigenMode { indices, .. } = &mut conflicting { indices.push(64); }
        validate_eigen_outputs(&[conflicting], None, false, &mut errors);
        assert!(errors.iter().any(|error| error.contains("all_modes cannot be combined")));
    }

    fn mode_output_with_selector(index: u32, sample_selector: SampleSelectorIR) -> OutputIR {
        OutputIR::EigenMode {
            field: "mode".to_string(),
            all_modes: false,
            indices: vec![index],
            branches: Vec::new(),
            sample_selector: Some(sample_selector),
            profile: fullmag_ir::ModalStorageProfileIR::Scientific,
            legacy_export: false,
        }
    }

    fn mode_output(index: u32, sample_indices: &[u32]) -> OutputIR {
        mode_output_with_selector(
            index,
            SampleSelectorIR {
                sample_indices: sample_indices.to_vec(),
                sample_labels: Vec::new(),
            },
        )
    }

    #[test]
    fn repeated_mode_requests_for_disjoint_samples_compose_as_a_union() {
        let outputs = [mode_output(2, &[0]), mode_output(2, &[1])];
        let mut errors = Vec::new();

        validate_eigen_outputs(&outputs, None, false, &mut errors);

        assert!(
            errors.is_empty(),
            "unexpected validation errors: {errors:?}"
        );
    }

    #[test]
    fn repeated_mode_requests_with_overlapping_samples_compose_idempotently() {
        let outputs = [mode_output(2, &[0, 1]), mode_output(2, &[1, 2])];
        let mut errors = Vec::new();

        validate_eigen_outputs(&outputs, None, false, &mut errors);

        assert!(
            errors.is_empty(),
            "unexpected validation errors: {errors:?}"
        );
    }

    #[test]
    fn semantically_duplicate_mode_requests_remain_invalid() {
        let outputs = [
            mode_output_with_selector(
                2,
                SampleSelectorIR {
                    sample_indices: vec![1, 0],
                    sample_labels: vec![" X ".to_string()],
                },
            ),
            mode_output_with_selector(
                2,
                SampleSelectorIR {
                    sample_indices: vec![0, 1],
                    sample_labels: vec!["X".to_string()],
                },
            ),
        ];
        let mut errors = Vec::new();

        validate_eigen_outputs(&outputs, None, false, &mut errors);

        assert!(
            errors
                .iter()
                .any(|error| error.contains("requests mode 2 more than once")),
            "expected duplicate mode error, got {errors:?}"
        );
    }
}

mod eigen_spectrum_quantity_validation_tests {
    use crate::validate::validate_eigen_outputs;
    use fullmag_ir::OutputIR;

    fn spectrum(quantity: &str) -> OutputIR {
        OutputIR::EigenSpectrum {
            quantity: quantity.to_string(),
            scope: None,
            fourier_projection: None,
        }
    }

    #[test]
    fn canonical_spectrum_quantity_passes_without_mutating_outputs() {
        let outputs = [spectrum("eigenfrequency")];
        let before = outputs.clone();
        let mut errors = Vec::new();

        validate_eigen_outputs(&outputs, None, false, &mut errors);

        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(outputs, before);
    }

    #[test]
    fn unsupported_spectrum_quantities_and_mixed_outputs_are_rejected() {
        for quantity in ["", "eigenvalue", "amplitude", "frequency_hz"] {
            let outputs = [spectrum(quantity)];
            let before = outputs.clone();
            let mut errors = Vec::new();

            validate_eigen_outputs(&outputs, None, false, &mut errors);

            assert!(
                errors.iter().any(|error| {
                    error.contains("eigen_spectrum quantity")
                        && error.contains("unsupported")
                }),
                "expected unsupported quantity {quantity:?}, got {errors:?}"
            );
            assert_eq!(outputs, before);
        }

        let mixed = [spectrum("eigenfrequency"), spectrum("amplitude")];
        let before = mixed.clone();
        let mut errors = Vec::new();

        validate_eigen_outputs(&mixed, None, false, &mut errors);

        assert!(
            errors.iter().any(|error| {
                error.contains("eigen_spectrum quantity") && error.contains("unsupported")
            }),
            "mixed canonical and unsupported quantities must fail: {errors:?}"
        );
        assert_eq!(mixed, before);
    }
}


#[test]
fn eigen_spectrum_distinct_scopes_plan_without_losing_authored_intent() {
    use fullmag_ir::EigenSpectrumScopeIR;
    let mut ir = branch_selector_fem_eigen_ir(None);
    let outputs = vec![
        fullmag_ir::OutputIR::EigenSpectrum {
            quantity: "eigenfrequency".into(),
            scope: Some(EigenSpectrumScopeIR::PerSample),
            fourier_projection: None,
        },
        fullmag_ir::OutputIR::EigenSpectrum {
            quantity: "eigenfrequency".into(),
            scope: Some(EigenSpectrumScopeIR::Global),
            fourier_projection: None,
        },
    ];
    if let fullmag_ir::StudyIR::Eigenmodes { sampling, .. } = &mut ir.study {
        sampling.outputs = outputs.clone();
    }
    let planned = plan(&ir).expect("distinct publication scopes must coexist in one eigenproblem");
    assert_eq!(planned.output_plan.outputs, outputs);
    let roundtrip: fullmag_ir::ExecutionPlanIR = serde_json::from_value(
        serde_json::to_value(&planned).unwrap(),
    ).unwrap();
    assert_eq!(roundtrip.output_plan.outputs, outputs);
}

#[test]
fn eigen_spectrum_same_effective_scope_remains_duplicate() {
    use fullmag_ir::EigenSpectrumScopeIR;
    for scopes in [
        [None, Some(EigenSpectrumScopeIR::PerSample)],
        [Some(EigenSpectrumScopeIR::Global), Some(EigenSpectrumScopeIR::Global)],
    ] {
        let mut ir = branch_selector_fem_eigen_ir(None);
        if let fullmag_ir::StudyIR::Eigenmodes { sampling, .. } = &mut ir.study {
            sampling.outputs = scopes.into_iter().map(|scope| fullmag_ir::OutputIR::EigenSpectrum {
                quantity: "eigenfrequency".into(),
                scope,
                fourier_projection: None,
            }).collect();
        }
        let errors = plan(&ir).expect_err("duplicates of the same effective scope remain invalid");
        assert!(errors.reasons.iter().any(|error| error.contains("declared more than once")), "{errors:?}");
    }
}

#[test]
fn fem_eigen_branch_tracking_rejects_prism_topologies_in_planner_guard() {
    let path = fullmag_ir::KSamplingIR::Path {
        points: vec![
            fullmag_ir::KPointIR {
                label: Some("Gamma".to_string()),
                k_vector: [0.0, 0.0, 0.0],
            },
            fullmag_ir::KPointIR {
                label: Some("X".to_string()),
                k_vector: [1.0e7, 0.0, 0.0],
            },
        ],
        samples_per_segment: vec![2],
        closed: false,
    };
    for include_tet in [false, true] {
        let mut mesh = valid_mixed_certificate_asset()
            .mesh
            .expect("existing mixed fixture has typed connectivity");
        // Exercise the early family-admission guard, not a physical remeshing
        // or an execution certificate for the extracted connectivity.
        let retained = mesh
            .cells
            .iter()
            .enumerate()
            .filter(|(_, cell)| {
                cell.cell_type == fullmag_ir::FemCellTypeIR::Prism6
                    || (include_tet && cell.cell_type == fullmag_ir::FemCellTypeIR::Tet4)
            })
            .map(|(index, cell)| {
                (
                    cell.cell_type,
                    cell.nodes.to_vec(),
                    cell.global_ordinal,
                    mesh.cells.mesh_parts[index],
                    mesh.element_markers[index],
                )
            })
            .collect::<Vec<_>>();
        let mut cells = fullmag_ir::FemConnectivityIR {
            types: Vec::new(),
            offsets: vec![0],
            nodes: Vec::new(),
            global_ordinals: Vec::new(),
            mesh_parts: Vec::new(),
        };
        let mut markers = Vec::new();
        for (kind, nodes, ordinal, part, marker) in retained {
            cells.types.push(kind);
            cells.nodes.extend(nodes);
            cells.offsets.push(cells.nodes.len() as u32);
            cells.global_ordinals.push(ordinal);
            cells.mesh_parts.push(part);
            markers.push(marker);
        }
        mesh.cells = cells;
        mesh.element_markers = markers;
        for sampling in [
            fullmag_ir::KSamplingIR::Single {
                k_vector: [0.0, 0.0, 0.0],
            },
            path.clone(),
        ] {
            let ir = branch_selector_fem_eigen_ir(Some(sampling));
            let reason = crate::mesh::reject_unsupported_mixed_topology(&ir, &mesh, None)
                .expect_err("prism6 eigen intent must fail before a tetra-only tracking consumer");
            let expected_code = if include_tet {
                "fem_typed_topology_unsupported_before_backend"
            } else {
                "fem_pure_prism_p2_certificate_required"
            };
            assert!(reason.contains(expected_code), "{reason}");
            assert!(reason.contains("prism6"), "{reason}");
            let expected_families = if include_tet {
                "actual_topology=cells=[prism6,tet4]"
            } else {
                "actual_topology=cells=[prism6]"
            };
            assert!(reason.contains(expected_families), "{reason}");
            assert!(reason.contains("fallback=none"), "{reason}");
        }
    }
}

#[test]
fn fem_eigen_branch_tracking_rejects_certified_mixed_eigen_study() {
    let mut ir = mixed_cpu_relaxation_ir(
        fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb,
        fullmag_ir::RequestedFemDemagIR::PoissonRobin,
    );
    let asset = ir
        .geometry_assets
        .as_ref()
        .expect("mixed fixture has geometry assets")
        .fem_domain_mesh_asset
        .as_ref()
        .expect("mixed fixture has a certified shared-domain asset");
    let mesh = asset.mesh.as_ref().expect("fixture has inline mixed mesh");
    crate::mesh::reject_unsupported_mixed_topology(&ir, mesh, asset.build_report.as_ref())
        .expect("control: certified mixed relaxation remains admitted");
    ir.study = branch_selector_fem_eigen_ir(Some(fullmag_ir::KSamplingIR::Single {
        k_vector: [0.0, 0.0, 0.0],
    }))
    .study;
    let reason = crate::mesh::reject_unsupported_mixed_topology(&ir, mesh, asset.build_report.as_ref())
        .expect_err("a valid topology certificate does not admit the unsupported eigen study");
    assert!(reason.contains("fem_mixed_p1_scope_rejected"), "{reason}");
    assert!(reason.contains("unsupported_study"), "{reason}");
    assert!(reason.contains("fallback=none"), "{reason}");

    // Certified pure_prism_p2 must equally fail closed on eigen studies.
    let mut pure_prism_ir = mixed_cpu_relaxation_ir(
        fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb,
        fullmag_ir::RequestedFemDemagIR::PoissonRobin,
    );
    let pure_prism_asset = valid_pure_prism_certificate_asset_for_layers(1);
    let pure_prism_mesh = pure_prism_asset
        .mesh
        .as_ref()
        .expect("pure prism fixture has inline mesh");
    crate::mesh::reject_unsupported_mixed_topology(
        &pure_prism_ir,
        pure_prism_mesh,
        pure_prism_asset.build_report.as_ref(),
    )
    .expect("control: certified pure_prism_p2 relaxation remains admitted");
    pure_prism_ir.study = ir.study.clone();
    let pure_prism_reason = crate::mesh::reject_unsupported_mixed_topology(
        &pure_prism_ir,
        pure_prism_mesh,
        pure_prism_asset.build_report.as_ref(),
    )
    .expect_err("a valid pure prism certificate must not admit the unsupported eigen study");
    assert!(
        pure_prism_reason.contains("fem_pure_prism_p2_scope_rejected"),
        "{pure_prism_reason}"
    );
    assert!(
        pure_prism_reason.contains("unsupported_study"),
        "{pure_prism_reason}"
    );
    assert!(
        pure_prism_reason.contains("fallback=none"),
        "{pure_prism_reason}"
    );
}

#[test]
fn fem_eigen_branch_tracking_tetra_single_and_path_remain_plannable() {
    let path = fullmag_ir::KSamplingIR::Path {
        points: vec![
            fullmag_ir::KPointIR {
                label: Some("Gamma".to_string()),
                k_vector: [0.0, 0.0, 0.0],
            },
            fullmag_ir::KPointIR {
                label: Some("X".to_string()),
                k_vector: [1.0e7, 0.0, 0.0],
            },
        ],
        samples_per_segment: vec![2],
        closed: false,
    };
    for sampling in [
        fullmag_ir::KSamplingIR::Single {
            k_vector: [0.0, 0.0, 0.0],
        },
        path,
    ] {
        let planned = plan(&branch_selector_fem_eigen_ir(Some(sampling)))
            .expect("existing tetra-only Single and Path eigen lanes remain legal");
        assert!(matches!(planned.backend_plan, BackendPlanIR::FemEigen(_)));
    }
}

#[test]
fn scoped_rotated_dmi_is_resolved_per_object_and_survives_plan_roundtrip() {
    for d in [0.004, -0.004, 0.0] {
        let mut ir = stacked_two_body_multilayer_problem();
        ir.magnets[0].object_id = Some("film-id".into());
        ir.magnets[1].object_id = Some("cylinder-id".into());
        ir.energy_terms.push(EnergyTermIR::RotatedInterfacialDmi {
            d, object_ids: Some(vec!["film-id".into()]),
        });
        let planned = plan(&ir).expect("object-scoped rDMI must plan");
        let BackendPlanIR::FdmMultilayer(layers) = planned.backend_plan else { panic!("expected multilayer"); };
        assert_eq!(layers.rotated_interfacial_dmi, None);
        let film = layers.layers.iter().find(|l| l.object_id == "film-id").unwrap();
        let cylinder = layers.layers.iter().find(|l| l.object_id == "cylinder-id").unwrap();
        assert_eq!(film.rotated_interfacial_dmi, Some(d));
        assert_eq!(cylinder.rotated_interfacial_dmi, Some(0.0));
        let json = serde_json::to_value(&layers).unwrap();
        let restored: fullmag_ir::FdmMultilayerPlanIR = serde_json::from_value(json).unwrap();
        assert_eq!(restored, layers);
    }
}

#[test]
fn scoped_rotated_dmi_fem_fails_closed_even_for_zero_coefficient() {
    for d in [0.004, 0.0] {
        let mut ir = ProblemIR::bootstrap_example();
        ir.backend_policy.requested_backend = BackendTarget::Fem;
        attach_unit_fem_domain_mesh(&mut ir);
        let id = ir.magnets[0].object_id.clone().unwrap_or_else(|| ir.magnets[0].name.clone());
        ir.energy_terms = vec![EnergyTermIR::Exchange, EnergyTermIR::RotatedInterfacialDmi { d, object_ids: Some(vec![id]) }];
        let errors = plan(&ir).expect_err("FEM scope must never become global");
        assert!(errors.reasons.iter().any(|e| e.contains("object-scoped RotatedInterfacialDmi")), "{:?}", errors.reasons);
    }
}

#[test]
fn scoped_rotated_dmi_single_grid_uses_selected_object_coefficient() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fdm;
    let id = ir.magnets[0].object_id.clone().unwrap_or_else(|| ir.magnets[0].name.clone());
    ir.energy_terms = vec![EnergyTermIR::Exchange, EnergyTermIR::RotatedInterfacialDmi { d: 0.004, object_ids: Some(vec![id]) }];
    let planned = plan(&ir).expect("single selected magnet");
    let BackendPlanIR::Fdm(fdm) = planned.backend_plan else { panic!("expected FDM"); };
    assert_eq!(fdm.rotated_interfacial_dmi, Some(0.004));
}

#[test]
fn multilayer_material_parameters_remain_object_local() {
    let mut ir = stacked_two_body_multilayer_problem();
    let mut other = ir.materials[0].clone();
    other.name = "different-material".into();
    other.saturation_magnetisation *= 1.5;
    other.exchange_stiffness *= 0.75;
    other.damping = 0.6;
    other.uniaxial_anisotropy = Some(0.0);
    other.uniaxial_anisotropy_k2 = Some(1200.0);
    other.anisotropy_axis = Some([1.0, 0.0, 0.0]);
    ir.magnets[1].material = other.name.clone();
    ir.materials.push(other.clone());
    let planned = plan(&ir).expect("asymmetric layer materials");
    let BackendPlanIR::FdmMultilayer(p) = planned.backend_plan else { panic!("expected multilayer"); };
    let free = p.layers.iter().find(|l| l.magnet_name == "free").unwrap();
    let reference = p.layers.iter().find(|l| l.magnet_name == "ref").unwrap();
    assert_ne!(free.material, reference.material);
    assert_eq!(reference.material.saturation_magnetisation, other.saturation_magnetisation);
    assert_eq!(reference.material.exchange_stiffness, other.exchange_stiffness);
    assert_eq!(reference.material.damping, other.damping);
    assert_eq!(reference.material.uniaxial_anisotropy_ku2, Some(1200.0));
    assert_eq!(reference.material.anisotropy_axis, Some([1.0, 0.0, 0.0]));
}

#[test]
fn fdm_material_dmi_rejects_bleed_and_preserves_uniform_material_value() {
    let mut ir = stacked_two_body_multilayer_problem();
    let mut other = ir.materials[0].clone();
    other.name = "no-dmi".into();
    other.interfacial_dmi = Some(0.0);
    ir.magnets[1].material = other.name.clone();
    ir.materials[0].interfacial_dmi = Some(0.003);
    ir.materials.push(other);
    let error = plan(&ir).expect_err("different material DMI cannot become global");
    assert!(error.reasons.iter().any(|e| e.contains("material-owned interfacial")), "{:?}", error.reasons);
    ir.materials[1].interfacial_dmi = Some(0.003);
    let planned = plan(&ir).expect("uniform material-owned DMI lowers without an explicit term");
    let BackendPlanIR::FdmMultilayer(multilayer) = planned.backend_plan else {
        panic!("expected multilayer FDM plan");
    };
    assert_eq!(multilayer.interfacial_dmi, Some(0.003));
}


fn centered_cuda_embedding_fixture() -> fullmag_ir::FdmMultilayerPlanIR {
    let BackendPlanIR::FdmMultilayer(mut plan) =
        plan(&cuda_three_d_identity_multilayer_problem()).unwrap().backend_plan
    else { panic!("expected multilayer fixture"); };
    let common = plan.common_cells;
    assert!(common[0] > 2 && common[1] > 2);
    let layer = &mut plan.layers[1];
    layer.transfer_kind = "push_pull".into();
    layer.native_grid[0] = common[0] - 2;
    layer.native_grid[1] = common[1] - 2;
    layer.native_origin[0] = layer.convolution_origin[0] + layer.native_cell_size[0];
    layer.native_origin[1] = layer.convolution_origin[1] + layer.native_cell_size[1];
    let cells = layer.native_grid.iter().map(|n| *n as usize).product();
    layer.initial_magnetization = vec![[1.0, 0.0, 0.0]; cells];
    layer.native_active_mask = None;
    plan.precision = fullmag_ir::ExecutionPrecision::Double;
    plan.integrator = fullmag_ir::IntegratorChoice::Heun;
    plan.fixed_timestep = Some(1e-15);
    plan.periodicity = None;
    plan
}

#[test]
fn cuda_centered_embedding_is_exact_and_rejects_resampling_or_displacement() {
    let plan = centered_cuda_embedding_fixture();
    assert!(fdm_multilayer_cuda_aligned_embedding_eligible(&plan.layers));
    assert!(fdm_multilayer_cuda_aligned_embedding_error(&plan).is_none());
    for malformed in 0..5 {
        let mut layers = plan.layers.clone();
        let cell = layers[1].native_cell_size;
        match malformed {
            0 => layers[1].native_origin[0] += 0.25 * cell[0],
            1 => layers[1].native_cell_size[0] *= 0.5,
            2 => layers[1].native_grid[0] += 1,
            3 => layers[1].convolution_origin[2] += cell[2],
            _ => layers[1].native_origin[0] = f64::MAX,
        }
        assert!(!fdm_multilayer_cuda_aligned_embedding_eligible(&layers), "case {malformed}");
    }
    let mut unequal_z = plan.layers.clone();
    unequal_z[0].native_grid[2] = 1;
    unequal_z[0].transfer_kind = "push_pull".into();
    assert!(fdm_multilayer_cuda_aligned_embedding_eligible(&unequal_z));
}

#[test]
fn cuda_centered_embedding_admits_fixed_step_rk_and_rejects_unsupported_controls() {
    use fullmag_ir::{ExecutionPrecision, IntegratorChoice};

    let mut plan = centered_cuda_embedding_fixture();
    for precision in [ExecutionPrecision::Single, ExecutionPrecision::Double] {
        plan.precision = precision;
        for integrator in [
            IntegratorChoice::Heun,
            IntegratorChoice::Rk4,
            IntegratorChoice::Rk23,
        ] {
            plan.integrator = integrator;
            assert_eq!(
                fdm_multilayer_cuda_aligned_embedding_error(&plan),
                None,
                "fixed-step {precision:?} {integrator:?}"
            );
        }
    }

    for integrator in [IntegratorChoice::Rk45, IntegratorChoice::Abm3] {
        plan.integrator = integrator;
        assert!(
            fdm_multilayer_cuda_aligned_embedding_error(&plan).is_some(),
            "unexpected admission of {integrator:?}"
        );
    }
    plan.integrator = IntegratorChoice::Heun;
    plan.fixed_timestep = None;
    assert!(fdm_multilayer_cuda_aligned_embedding_error(&plan).is_some());
}
mod material_audit_fdm;
mod material_audit_fem;
mod material_boundary_stt;

fn fem_gpu_bb_policy_test_problem(policy: fullmag_ir::FemGpuBbPreconditionerIR) -> ProblemIR {
    let mut ir = fem_minimal_test_ir();
    ir.backend_policy
        .discretization_hints
        .as_mut()
        .unwrap()
        .fem
        .as_mut()
        .unwrap()
        .gpu_bb_preconditioner = Some(policy);
    ir.problem_meta
        .runtime_metadata
        .insert("runtime_selection".into(), serde_json::json!({"device": "gpu"}));
    ir.study = fullmag_ir::StudyIR::Relaxation {
        algorithm: fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb,
        dynamics: None,
        stop: fullmag_ir::RelaxStopIR {
            torque_tolerance_apm: Some(1e-6),
            energy_tolerance_j: None,
            max_steps: Some(10),
            max_relaxation_time_s: None,
        },
        sampling: ir.study.sampling().clone(),
        mechanics: None,
    };
    ir
}

#[test]
fn gpu_bb_policy_is_typed_and_preserved_in_fem_plan() {
    use fullmag_ir::FemGpuBbPreconditionerIR as Policy;
    for policy in [Policy::Auto, Policy::None, Policy::ExchangeMass] {
        let ir = fem_gpu_bb_policy_test_problem(policy);
        let planned = plan(&ir).expect("explicit GPU BB policy should plan");
        let BackendPlanIR::Fem(fem) = planned.backend_plan else {
            panic!("expected FEM");
        };
        assert_eq!(fem.gpu_bb_preconditioner, Some(policy));
    }
}

#[test]
fn gpu_bb_policy_rejects_cpu_other_algorithm_and_fdm() {
    let base = fem_gpu_bb_policy_test_problem(fullmag_ir::FemGpuBbPreconditionerIR::None);
    let mut cpu = base.clone();
    cpu.problem_meta
        .runtime_metadata
        .insert("runtime_selection".into(), serde_json::json!({"device": "cpu"}));
    assert!(plan(&cpu)
        .unwrap_err()
        .reasons
        .iter()
        .any(|reason| reason.contains("gpu_bb_preconditioner")));
    let mut ncg = base.clone();
    if let fullmag_ir::StudyIR::Relaxation { algorithm, .. } = &mut ncg.study {
        *algorithm = fullmag_ir::RelaxationAlgorithmIR::NonlinearCg;
    }
    assert!(plan(&ncg)
        .unwrap_err()
        .reasons
        .iter()
        .any(|reason| reason.contains("gpu_bb_preconditioner")));
    let mut fdm = base;
    fdm.backend_policy.requested_backend = BackendTarget::Fdm;
    assert!(plan(&fdm)
        .unwrap_err()
        .reasons
        .iter()
        .any(|reason| reason.contains("gpu_bb_preconditioner")));
}

#[test]
fn gpu_bb_policy_nonexecuted_pipeline_carrier_cannot_be_planned_as_llg() {
    let mut ir = fem_gpu_bb_policy_test_problem(fullmag_ir::FemGpuBbPreconditionerIR::ExchangeMass);
    ir.study = ProblemIR::bootstrap_example().study;
    ir.problem_meta.entrypoint_kind = "flat_workspace".into();
    let cases: serde_json::Value = serde_json::from_str(include_str!("../../fullmag-ir/tests/fixtures/gpu_bb_pipeline_cases.json")).unwrap();
    ir.problem_meta.runtime_metadata.insert("study_pipeline".into(), cases[0]["pipeline"].clone());
    ir.validate().expect("nonexecuted carrier preserves intent");
    assert!(plan(&ir).unwrap_err().reasons.iter().any(|reason| reason.contains("gpu_bb_preconditioner")));
}

mod mtj_m21_audit_plan_tests {
    use super::*;
    use std::collections::{BTreeMap, BTreeSet};

    fn prism6_jac_and_vol(pts: &[[f64; 3]]) -> (Vec<f64>, Vec<f64>, f64) {
        let q = 1.0 / 3.0_f64.sqrt();
        let gauss = [
            (1.0 / 6.0, 1.0 / 6.0, -q),
            (2.0 / 3.0, 1.0 / 6.0, -q),
            (1.0 / 6.0, 2.0 / 3.0, -q),
            (1.0 / 6.0, 1.0 / 6.0, q),
            (2.0 / 3.0, 1.0 / 6.0, q),
            (1.0 / 6.0, 2.0 / 3.0, q),
        ];
        let mut dets = Vec::with_capacity(6);
        let mut scaled = Vec::with_capacity(6);
        for (r, s, t) in gauss {
            let derivs = [
                [-(1.0 - t) / 2.0, -(1.0 - t) / 2.0, -(1.0 - r - s) / 2.0],
                [(1.0 - t) / 2.0, 0.0, -r / 2.0],
                [0.0, (1.0 - t) / 2.0, -s / 2.0],
                [-(1.0 + t) / 2.0, -(1.0 + t) / 2.0, (1.0 - r - s) / 2.0],
                [(1.0 + t) / 2.0, 0.0, r / 2.0],
                [0.0, (1.0 + t) / 2.0, s / 2.0],
            ];
            let mut jac = [[0.0; 3]; 3];
            for (coord, d) in pts.iter().zip(&derivs) {
                for pa in 0..3 {
                    for ra in 0..3 {
                        jac[pa][ra] += coord[pa] * d[ra];
                    }
                }
            }
            let det = jac[0][0] * (jac[1][1] * jac[2][2] - jac[1][2] * jac[2][1])
                - jac[0][1] * (jac[1][0] * jac[2][2] - jac[1][2] * jac[2][0])
                + jac[0][2] * (jac[1][0] * jac[2][1] - jac[1][1] * jac[2][0]);
            let denom: f64 = (0..3)
                .map(|ra| (0..3).map(|pa| jac[pa][ra].powi(2)).sum::<f64>().sqrt())
                .product();
            dets.push(det);
            scaled.push(if denom == 0.0 { 0.0 } else { det.abs() / denom });
        }
        let vol = dets.iter().sum::<f64>().abs() / 6.0;
        (dets, scaled, vol)
    }

    fn tri_area(mesh: &fullmag_ir::MeshIR, tri: [u32; 3]) -> f64 {
        let a = mesh.nodes[tri[0] as usize];
        let b = mesh.nodes[tri[1] as usize];
        let c = mesh.nodes[tri[2] as usize];
        let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let ac = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
        let cr = [
            ab[1] * ac[2] - ab[2] * ac[1],
            ab[2] * ac[0] - ab[0] * ac[2],
            ab[0] * ac[1] - ab[1] * ac[0],
        ];
        0.5 * (cr[0] * cr[0] + cr[1] * cr[1] + cr[2] * cr[2]).sqrt()
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum StackMode {
        BodyOnlySpacer,
        TouchingSplit,
        TouchingConformalDg0,
    }

    fn build_two_body_v3_problem(mode: StackMode, with_demag: Option<fullmag_ir::RequestedFemDemagIR>) -> ProblemIR {
        let s = 1.0e-8;
        let mut ir = ProblemIR::bootstrap_example();
        ir.validation_profile.execution_mode = fullmag_ir::ExecutionMode::Strict;
        if let fullmag_ir::StudyIR::TimeEvolution {
            dynamics: fullmag_ir::DynamicsIR::Llg { fixed_timestep, .. },
            ..
        } = &mut ir.study
        {
            *fixed_timestep = Some(1.0e-14);
        }
        ir.backend_policy.requested_backend = BackendTarget::Fem;
        ir.backend_policy.execution_precision = fullmag_ir::ExecutionPrecision::Double;
        ir.backend_policy.discretization_hints = Some(fullmag_ir::DiscretizationHintsIR {
            fdm: None,
            fem: Some(
                serde_json::from_value(serde_json::json!({"order": 1, "hmax": 5.0e-9}))
                    .expect("valid FemHintsIR"),
            ),
            hybrid: None,
        });
        let (rl_z0, rl_z1) = match mode {
            StackMode::BodyOnlySpacer => (0.3 * s, 0.56 * s),
            StackMode::TouchingSplit | StackMode::TouchingConformalDg0 => (0.2 * s, 0.46 * s),
        };
        ir.regions = vec![
            fullmag_ir::RegionIR { name: "pl_reg".to_string(), geometry: "pl".to_string() },
            fullmag_ir::RegionIR { name: "rl_reg".to_string(), geometry: "rl".to_string() },
        ];
        ir.geometry = fullmag_ir::GeometryIR {
            entries: vec![
                fullmag_ir::GeometryEntryIR::Translate {
                    name: "pl".to_string(),
                    base: Box::new(fullmag_ir::GeometryEntryIR::Box {
                        name: "pl_box".to_string(),
                        size: [s, s, 0.2 * s],
                    }),
                    by: [0.0, 0.0, 0.1 * s],
                },
                fullmag_ir::GeometryEntryIR::Translate {
                    name: "rl".to_string(),
                    base: Box::new(fullmag_ir::GeometryEntryIR::Box {
                        name: "rl_box".to_string(),
                        size: [s, s, rl_z1 - rl_z0],
                    }),
                    by: [0.0, 0.0, 0.5 * (rl_z0 + rl_z1)],
                },
            ],
        };
        ir.materials = vec![
            fullmag_ir::MaterialIR {
                name: "M_PL".to_string(),
                saturation_magnetisation: 1.25e6,
                exchange_stiffness: 22.0e-12,
                damping: 0.01,
                ..Default::default()
            },
            fullmag_ir::MaterialIR {
                name: "M_RL".to_string(),
                saturation_magnetisation: 0.85e6,
                exchange_stiffness: 14.0e-12,
                damping: 0.02,
                ..Default::default()
            },
        ];
        ir.magnets = vec![
            fullmag_ir::MagnetIR {
                name: "pl".to_string(),
                object_id: Some("pl".to_string()),
                region: "pl_reg".to_string(),
                material: "M_PL".to_string(),
                initial_magnetization: Some(fullmag_ir::InitialMagnetizationIR::Uniform { value: [0.0, 1.0, 0.0] }),
                absorbing_boundary: None,
            },
            fullmag_ir::MagnetIR {
                name: "rl".to_string(),
                object_id: Some("rl".to_string()),
                region: "rl_reg".to_string(),
                material: "M_RL".to_string(),
                initial_magnetization: Some(fullmag_ir::InitialMagnetizationIR::Uniform { value: [0.0, 1.0, 0.0] }),
                absorbing_boundary: None,
            },
        ];
        ir.energy_terms = vec![fullmag_ir::EnergyTermIR::Exchange];
        if let Some(realization) = with_demag {
            ir.energy_terms.push(fullmag_ir::EnergyTermIR::Demag { realization });
        }
        ir.mtj_schema_version = Some("1.0.0".to_string());
        ir.exchange_bias_interfaces = vec![fullmag_ir::ExchangeBiasInterfaceIR {
            id: "eb_pl".to_string(),
            schema_version: "mtj_exchange_bias.v1".to_string(),
            formula_version: "exchange_bias_unidirectional.fullmag.v1".to_string(),
            surface_selector: fullmag_ir::SurfaceSelectorIR::BoxFace {
                object_id: "pl".to_string(),
                face: fullmag_ir::BoxFaceSelectorIR::Bottom,
            },
            j_eb: 0.5e-3,
            k_rot: 0.0,
            direction: [0.0, 1.0, 0.0],
            af_model: fullmag_ir::ExchangeBiasAfModelIR::StaticUnidirectional,
            af_thickness_m: None,
            af_anisotropy_j_per_m3: None,
            af_grain_size_m: None,
            af_seed: None,
            enabled: true,
        }];
        ir.problem_meta.runtime_metadata.insert(
            "runtime_selection".to_string(),
            serde_json::json!({"device": "cpu"}),
        );

        let (nodes, cell_nodes_raw, cell_parts, elem_markers, facet_types, facet_roles, facet_offsets, facet_nodes, boundary_markers, tie_pairs, z_end) =
            match mode {
                StackMode::BodyOnlySpacer => {
                    let nodes = vec![
                        [0.0, 0.0, 0.0], [s, 0.0, 0.0], [0.0, s, 0.0],
                        [0.0, 0.0, 0.2 * s], [s, 0.0, 0.2 * s], [0.0, s, 0.2 * s],
                        [0.0, 0.0, 0.3 * s], [s, 0.0, 0.3 * s], [0.0, s, 0.3 * s],
                        [0.0, 0.0, 0.56 * s], [s, 0.0, 0.56 * s], [0.0, s, 0.56 * s],
                    ];
                    let cn = vec![0, 1, 2, 3, 4, 5, 3, 4, 5, 6, 7, 8, 6, 7, 8, 9, 10, 11];
                    let cp = vec![
                        fullmag_ir::FemCellMeshPartIR::Magnetic,
                        fullmag_ir::FemCellMeshPartIR::TransitionAir,
                        fullmag_ir::FemCellMeshPartIR::Magnetic,
                    ];
                    let em = vec![1, 0, 2];
                    let ft = vec![
                        fullmag_ir::FemFacetTypeIR::Tri3, fullmag_ir::FemFacetTypeIR::Tri3,
                        fullmag_ir::FemFacetTypeIR::Tri3, fullmag_ir::FemFacetTypeIR::Tri3,
                        fullmag_ir::FemFacetTypeIR::Quad4, fullmag_ir::FemFacetTypeIR::Quad4, fullmag_ir::FemFacetTypeIR::Quad4,
                        fullmag_ir::FemFacetTypeIR::Quad4, fullmag_ir::FemFacetTypeIR::Quad4, fullmag_ir::FemFacetTypeIR::Quad4,
                        fullmag_ir::FemFacetTypeIR::Quad4, fullmag_ir::FemFacetTypeIR::Quad4, fullmag_ir::FemFacetTypeIR::Quad4,
                    ];
                    let fr = vec![
                        fullmag_ir::FemFacetRoleIR::MaterialInterface, fullmag_ir::FemFacetRoleIR::MaterialInterface,
                        fullmag_ir::FemFacetRoleIR::MaterialInterface, fullmag_ir::FemFacetRoleIR::Exterior,
                        fullmag_ir::FemFacetRoleIR::Exterior, fullmag_ir::FemFacetRoleIR::Exterior, fullmag_ir::FemFacetRoleIR::Exterior,
                        fullmag_ir::FemFacetRoleIR::Exterior, fullmag_ir::FemFacetRoleIR::Exterior, fullmag_ir::FemFacetRoleIR::Exterior,
                        fullmag_ir::FemFacetRoleIR::Exterior, fullmag_ir::FemFacetRoleIR::Exterior, fullmag_ir::FemFacetRoleIR::Exterior,
                    ];
                    let fo = vec![0, 3, 6, 9, 12, 16, 20, 24, 28, 32, 36, 40, 44, 48];
                    let f_nodes = vec![
                        0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11,
                        0, 1, 4, 3, 1, 2, 5, 4, 2, 0, 3, 5,
                        3, 4, 7, 6, 4, 5, 8, 7, 5, 3, 6, 8,
                        6, 7, 10, 9, 7, 8, 11, 10, 8, 6, 9, 11,
                    ];
                    let bm = vec![101, 102, 103, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2];
                    (nodes, cn, cp, em, ft, fr, fo, f_nodes, bm, Vec::new(), 0.56 * s)
                }
                StackMode::TouchingSplit => {
                    let nodes = vec![
                        [0.0, 0.0, 0.0], [s, 0.0, 0.0], [0.0, s, 0.0],
                        [0.0, 0.0, 0.2 * s], [s, 0.0, 0.2 * s], [0.0, s, 0.2 * s],
                        [0.0, 0.0, 0.2 * s], [s, 0.0, 0.2 * s], [0.0, s, 0.2 * s],
                        [0.0, 0.0, 0.46 * s], [s, 0.0, 0.46 * s], [0.0, s, 0.46 * s],
                    ];
                    let cn = vec![0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
                    let cp = vec![fullmag_ir::FemCellMeshPartIR::Magnetic, fullmag_ir::FemCellMeshPartIR::Magnetic];
                    let em = vec![1, 2];
                    let ft = vec![
                        fullmag_ir::FemFacetTypeIR::Tri3, fullmag_ir::FemFacetTypeIR::Tri3,
                        fullmag_ir::FemFacetTypeIR::Tri3, fullmag_ir::FemFacetTypeIR::Tri3,
                        fullmag_ir::FemFacetTypeIR::Quad4, fullmag_ir::FemFacetTypeIR::Quad4, fullmag_ir::FemFacetTypeIR::Quad4,
                        fullmag_ir::FemFacetTypeIR::Quad4, fullmag_ir::FemFacetTypeIR::Quad4, fullmag_ir::FemFacetTypeIR::Quad4,
                    ];
                    let fr = vec![
                        fullmag_ir::FemFacetRoleIR::MaterialInterface, fullmag_ir::FemFacetRoleIR::MaterialInterface,
                        fullmag_ir::FemFacetRoleIR::MaterialInterface, fullmag_ir::FemFacetRoleIR::Exterior,
                        fullmag_ir::FemFacetRoleIR::Exterior, fullmag_ir::FemFacetRoleIR::Exterior, fullmag_ir::FemFacetRoleIR::Exterior,
                        fullmag_ir::FemFacetRoleIR::Exterior, fullmag_ir::FemFacetRoleIR::Exterior, fullmag_ir::FemFacetRoleIR::Exterior,
                    ];
                    let fo = vec![0, 3, 6, 9, 12, 16, 20, 24, 28, 32, 36];
                    let f_nodes = vec![
                        0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11,
                        0, 1, 4, 3, 1, 2, 5, 4, 2, 0, 3, 5,
                        6, 7, 10, 9, 7, 8, 11, 10, 8, 6, 9, 11,
                    ];
                    let bm = vec![101, 102, 103, 2, 2, 2, 2, 2, 2, 2];
                    (nodes, cn, cp, em, ft, fr, fo, f_nodes, bm, vec![[3, 6], [4, 7], [5, 8]], 0.46 * s)
                }
                StackMode::TouchingConformalDg0 => {
                    let nodes = vec![
                        [0.0, 0.0, 0.0], [s, 0.0, 0.0], [0.0, s, 0.0],
                        [0.0, 0.0, 0.2 * s], [s, 0.0, 0.2 * s], [0.0, s, 0.2 * s],
                        [0.0, 0.0, 0.46 * s], [s, 0.0, 0.46 * s], [0.0, s, 0.46 * s],
                    ];
                    let cn = vec![0, 1, 2, 3, 4, 5, 3, 4, 5, 6, 7, 8];
                    let cp = vec![fullmag_ir::FemCellMeshPartIR::Magnetic, fullmag_ir::FemCellMeshPartIR::Magnetic];
                    let em = vec![1, 2];
                    let ft = vec![
                        fullmag_ir::FemFacetTypeIR::Tri3, fullmag_ir::FemFacetTypeIR::Tri3,
                        fullmag_ir::FemFacetTypeIR::Tri3,
                        fullmag_ir::FemFacetTypeIR::Quad4, fullmag_ir::FemFacetTypeIR::Quad4, fullmag_ir::FemFacetTypeIR::Quad4,
                        fullmag_ir::FemFacetTypeIR::Quad4, fullmag_ir::FemFacetTypeIR::Quad4, fullmag_ir::FemFacetTypeIR::Quad4,
                    ];
                    let fr = vec![
                        fullmag_ir::FemFacetRoleIR::MaterialInterface, fullmag_ir::FemFacetRoleIR::MaterialInterface,
                        fullmag_ir::FemFacetRoleIR::Exterior,
                        fullmag_ir::FemFacetRoleIR::Exterior, fullmag_ir::FemFacetRoleIR::Exterior, fullmag_ir::FemFacetRoleIR::Exterior,
                        fullmag_ir::FemFacetRoleIR::Exterior, fullmag_ir::FemFacetRoleIR::Exterior, fullmag_ir::FemFacetRoleIR::Exterior,
                    ];
                    let fo = vec![0, 3, 6, 9, 13, 17, 21, 25, 29, 33];
                    let f_nodes = vec![
                        0, 1, 2, 3, 4, 5, 6, 7, 8,
                        0, 1, 4, 3, 1, 2, 5, 4, 2, 0, 3, 5,
                        3, 4, 7, 6, 4, 5, 8, 7, 5, 3, 6, 8,
                    ];
                    let bm = vec![101, 102, 2, 2, 2, 2, 2, 2, 2];
                    (nodes, cn, cp, em, ft, fr, fo, f_nodes, bm, Vec::new(), 0.46 * s)
                }
            };

        let n_cells = cell_parts.len();
        let cells = fullmag_ir::FemConnectivityIR {
            types: vec![fullmag_ir::FemCellTypeIR::Prism6; n_cells],
            offsets: (0..=n_cells).map(|i| (i * 6) as u32).collect(),
            nodes: cell_nodes_raw,
            global_ordinals: (0..n_cells as u64).collect(),
            mesh_parts: cell_parts,
        };
        let n_facets = facet_types.len();
        let facets = fullmag_ir::FemFacetConnectivityIR {
            types: facet_types,
            roles: facet_roles,
            offsets: facet_offsets,
            nodes: facet_nodes,
            global_ordinals: (0..n_facets as u64).collect(),
        };
        let mesh = fullmag_ir::MeshIR {
            mesh_name: "m21-audit-v3".to_string(),
            nodes,
            cells,
            element_markers: elem_markers,
            facets,
            boundary_markers,
            periodic_boundary_pairs: Vec::new(),
            periodic_node_pairs: Vec::new(),
            per_domain_quality: std::collections::HashMap::new(),
        };
        let topo = mesh.mixed_topology_fingerprint_v3().unwrap();
        let nodes_pl: BTreeSet<u32> = [0, 1, 2, 3, 4, 5].into_iter().collect();
        let nodes_rl: BTreeSet<u32> = if mode == StackMode::TouchingConformalDg0 {
            [3, 4, 5, 6, 7, 8].into_iter().collect()
        } else {
            [6, 7, 8, 9, 10, 11].into_iter().collect()
        };
        let nod_pl = fullmag_ir::mixed_v3_node_order_digest(&nodes_pl);
        let nod_rl = fullmag_ir::mixed_v3_node_order_digest(&nodes_rl);
        let rl_elem: u64 = if mode == StackMode::BodyOnlySpacer { 2 } else { 1 };
        let eod_pl = fullmag_ir::mixed_v3_element_order_digest(&[0]);
        let eod_rl = fullmag_ir::mixed_v3_element_order_digest(&[rl_elem]);

        let mut all_d = Vec::new();
        let mut all_s = Vec::new();
        let mut vols = Vec::with_capacity(n_cells);
        for c in 0..n_cells {
            let pts: Vec<[f64; 3]> = mesh.cells.item_nodes(c).unwrap().iter().map(|&n| mesh.nodes[n as usize]).collect();
            let (d, sc, v) = prism6_jac_and_vol(&pts);
            all_d.extend(d);
            all_s.extend(sc);
            vols.push(v);
        }
        all_s.sort_by(f64::total_cmp);
        let jmin = all_d.iter().copied().min_by(f64::total_cmp).unwrap();
        let sjmin = all_s[0];
        let sjp05 = all_s[0];
        let v0 = vols[0];
        let v1 = *vols.last().unwrap();
        let vs = if mode == StackMode::BodyOnlySpacer { vols[1] } else { 0.0 };

        let area0 = tri_area(&mesh, [0, 1, 2]);
        let mut gamma_eb = fullmag_ir::InterfaceMarkerV3IR {
            marker_name: "Gamma_IrMn".to_string(),
            minus_facet_marker: 101,
            plus_facet_marker: None,
            minus_object_id: "pl".to_string(),
            plus_object_id: None,
            unit_normal: [0.0, 0.0, -1.0],
            pairing_kind: "single_sided".to_string(),
            facet_count: 1,
            area_m2: area0,
            max_in_plane_offset_m: 0.0,
            facet_pairs: Vec::new(),
            single_sided_facets: vec![fullmag_ir::InterfaceSingleFacetV3IR {
                facet_global_ordinal: 0,
                nodes: [0, 1, 2],
                area_m2: area0,
            }],
            interface_topology_digest: String::new(),
        };
        gamma_eb.interface_topology_digest = fullmag_ir::mixed_v3_interface_marker_digest(&gamma_eb).unwrap();

        let area_mid = tri_area(&mesh, [3, 4, 5]);
        let mut gamma_mid = match mode {
            StackMode::BodyOnlySpacer => fullmag_ir::InterfaceMarkerV3IR {
                marker_name: "Gamma_Ru".to_string(),
                minus_facet_marker: 102,
                plus_facet_marker: Some(103),
                minus_object_id: "pl".to_string(),
                plus_object_id: Some("rl".to_string()),
                unit_normal: [0.0, 0.0, 1.0],
                pairing_kind: "matched_facet_pair".to_string(),
                facet_count: 1,
                area_m2: area_mid,
                max_in_plane_offset_m: 0.0,
                facet_pairs: vec![fullmag_ir::InterfaceFacetPairV3IR {
                    minus_facet_global_ordinal: 1,
                    plus_facet_global_ordinal: 2,
                    minus_nodes: [3, 4, 5],
                    plus_nodes: [6, 7, 8],
                    area_m2: area_mid,
                }],
                single_sided_facets: Vec::new(),
                interface_topology_digest: String::new(),
            },
            StackMode::TouchingSplit => fullmag_ir::InterfaceMarkerV3IR {
                marker_name: "Gamma_Split".to_string(),
                minus_facet_marker: 102,
                plus_facet_marker: Some(103),
                minus_object_id: "pl".to_string(),
                plus_object_id: Some("rl".to_string()),
                unit_normal: [0.0, 0.0, 1.0],
                pairing_kind: "split_coincident_pair".to_string(),
                facet_count: 1,
                area_m2: area_mid,
                max_in_plane_offset_m: 0.0,
                facet_pairs: vec![fullmag_ir::InterfaceFacetPairV3IR {
                    minus_facet_global_ordinal: 1,
                    plus_facet_global_ordinal: 2,
                    minus_nodes: [3, 4, 5],
                    plus_nodes: [6, 7, 8],
                    area_m2: area_mid,
                }],
                single_sided_facets: Vec::new(),
                interface_topology_digest: String::new(),
            },
            StackMode::TouchingConformalDg0 => fullmag_ir::InterfaceMarkerV3IR {
                marker_name: "Gamma_Conf".to_string(),
                minus_facet_marker: 102,
                plus_facet_marker: None,
                minus_object_id: "pl".to_string(),
                plus_object_id: Some("rl".to_string()),
                unit_normal: [0.0, 0.0, 1.0],
                pairing_kind: "conformal_shared".to_string(),
                facet_count: 1,
                area_m2: area_mid,
                max_in_plane_offset_m: 0.0,
                facet_pairs: Vec::new(),
                single_sided_facets: vec![fullmag_ir::InterfaceSingleFacetV3IR {
                    facet_global_ordinal: 1,
                    nodes: [3, 4, 5],
                    area_m2: area_mid,
                }],
                interface_topology_digest: String::new(),
            },
        };
        gamma_mid.interface_topology_digest = fullmag_ir::mixed_v3_interface_marker_digest(&gamma_mid).unwrap();

        let basis_name = if mode == StackMode::TouchingConformalDg0 { "element_dg0" } else { "body_owned_p1" };
        let make_mat = |object_id: &str, nod: &str, eod: &str, marker: u32, mat: &fullmag_ir::MaterialIR| {
            let mut field = fullmag_ir::BodyMaterialFieldV3IR {
                object_id: object_id.to_string(),
                field_basis: basis_name.to_string(),
                coefficient_domains: vec![
                    "Ms".to_string(), "Aex".to_string(), "alpha".to_string(),
                    "Ku1".to_string(), "anisotropy_axis".to_string(),
                ],
                air_interpolation_policy: "forbidden".to_string(),
                cross_body_interpolation_policy: "forbidden".to_string(),
                node_order_digest: nod.to_string(),
                element_order_digest: eod.to_string(),
                field_digest: String::new(),
                values: BTreeMap::from([
                    ("Ms".to_string(), serde_json::json!(mat.saturation_magnetisation)),
                    ("Aex".to_string(), serde_json::json!(mat.exchange_stiffness)),
                    ("alpha".to_string(), serde_json::json!(mat.damping)),
                    ("Ku1".to_string(), serde_json::json!(0.0)),
                    ("anisotropy_axis".to_string(), serde_json::json!([0.0, 0.0, 1.0])),
                ]),
            };
            field.field_digest = fullmag_ir::mixed_v3_body_material_field_digest(&field, "v3", &topo, marker, marker).unwrap();
            field
        };

        let mut cell_marker_map = BTreeMap::from([
            ("1".to_string(), BTreeMap::from([("prism6".to_string(), 1u64)])),
            ("2".to_string(), BTreeMap::from([("prism6".to_string(), 1u64)])),
        ]);
        let mut cell_part_map = BTreeMap::from([
            ("magnetic".to_string(), BTreeMap::from([("prism6".to_string(), 2u64)])),
        ]);
        let mut facet_map = BTreeMap::from([
            ("exterior:2".to_string(), BTreeMap::from([("quad4".to_string(), if mode == StackMode::BodyOnlySpacer { 9 } else { 6 }), ("tri3".to_string(), 1)])),
            ("material_interface:101".to_string(), BTreeMap::from([("tri3".to_string(), 1)])),
            ("material_interface:102".to_string(), BTreeMap::from([("tri3".to_string(), 1)])),
        ]);
        if mode != StackMode::TouchingConformalDg0 {
            facet_map.insert("material_interface:103".to_string(), BTreeMap::from([("tri3".to_string(), 1)]));
        }
        if mode == StackMode::BodyOnlySpacer {
            cell_marker_map.insert("0".to_string(), BTreeMap::from([("prism6".to_string(), 1)]));
            cell_part_map.insert("transition_air".to_string(), BTreeMap::from([("prism6".to_string(), 1)]));
        }

        let tie_digest = (!tie_pairs.is_empty()).then(|| fullmag_ir::mixed_v3_scalar_tie_pairs_digest(&tie_pairs));
        let mut cert = fullmag_ir::MixedLayerTopologyCertificateV3IR {
            schema_version: fullmag_ir::MIXED_CERTIFICATE_V3_SCHEMA_VERSION.to_string(),
            certificate_status: "accepted".to_string(),
            magnetic_regions: vec![
                fullmag_ir::MagneticRegionV3IR {
                    object_id: "pl".to_string(),
                    body_marker: 1,
                    material_marker: 1,
                    geometry_kind: "box".to_string(),
                    frustum_radii_m: None,
                    material_basis: basis_name.to_string(),
                    cell_family_counts: BTreeMap::from([("prism6".to_string(), 1)]),
                    node_count: 6,
                    element_count: 1,
                    volume_m3: v0,
                    node_order_digest: nod_pl.clone(),
                    element_order_digest: eod_pl.clone(),
                    exact_sweep: Some(fullmag_ir::ExactSweepEvidenceV3IR {
                        sweep_direction_requested: "z".to_string(),
                        sweep_direction_resolved: "z".to_string(),
                        requested_layer_count: 1,
                        realized_layer_count: 1,
                        magnetic_plane_coordinates_m: vec![0.0, 0.2 * s],
                        plane_tolerance_m: 1.0e-12,
                        topology_fingerprint_version: "v3".to_string(),
                        topology_fingerprint: topo.clone(),
                        node_order_digest: nod_pl.clone(),
                    }),
                },
                fullmag_ir::MagneticRegionV3IR {
                    object_id: "rl".to_string(),
                    body_marker: 2,
                    material_marker: 2,
                    geometry_kind: "box".to_string(),
                    frustum_radii_m: None,
                    material_basis: basis_name.to_string(),
                    cell_family_counts: BTreeMap::from([("prism6".to_string(), 1)]),
                    node_count: 6,
                    element_count: 1,
                    volume_m3: v1,
                    node_order_digest: nod_rl.clone(),
                    element_order_digest: eod_rl.clone(),
                    exact_sweep: Some(fullmag_ir::ExactSweepEvidenceV3IR {
                        sweep_direction_requested: "z".to_string(),
                        sweep_direction_resolved: "z".to_string(),
                        requested_layer_count: 1,
                        realized_layer_count: 1,
                        magnetic_plane_coordinates_m: vec![rl_z0, rl_z1],
                        plane_tolerance_m: 1.0e-12,
                        topology_fingerprint_version: "v3".to_string(),
                        topology_fingerprint: topo.clone(),
                        node_order_digest: nod_rl.clone(),
                    }),
                },
            ],
            spacer_regions: if mode == StackMode::BodyOnlySpacer {
                vec![fullmag_ir::SpacerRegionV3IR {
                    spacer_id: "ru_spacer".to_string(),
                    spacer_kind: "metallic_ohmic".to_string(),
                    lower_object_id: "pl".to_string(),
                    upper_object_id: "rl".to_string(),
                    thickness_m: 0.1 * s,
                    z_bounds_m: [0.2 * s, 0.3 * s],
                    prism_element_count: 1,
                    volume_m3: vs,
                    interface_marker_name: "Gamma_Ru".to_string(),
                }]
            } else {
                Vec::new()
            },
            body_separation_pairs: vec![fullmag_ir::BodyPairContactV3IR {
                body_a: "pl".to_string(),
                body_b: "rl".to_string(),
                contact_state: match mode {
                    StackMode::BodyOnlySpacer => "spacer_coupled".to_string(),
                    StackMode::TouchingSplit => "touching_split_interface".to_string(),
                    StackMode::TouchingConformalDg0 => "touching_conformal".to_string(),
                },
                min_gap_m: if mode == StackMode::BodyOnlySpacer { 0.1 * s } else { 0.0 },
                shared_node_count: if mode == StackMode::TouchingConformalDg0 { 3 } else { 0 },
                spacer_id: (mode == StackMode::BodyOnlySpacer).then(|| "ru_spacer".to_string()),
                interface_marker_name: Some(gamma_mid.marker_name.clone()),
            }],
            interface_markers: vec![gamma_eb, gamma_mid],
            body_material_fields: vec![
                make_mat("pl", &nod_pl, &eod_pl, 1, &ir.materials[0]),
                make_mat("rl", &nod_rl, &eod_rl, 2, &ir.materials[1]),
            ],
            scalar_potential_tie_pairs: tie_pairs,
            scalar_potential_tie_pairs_digest: tie_digest,
            requested_algorithm_3d: 1,
            transition_algorithm_3d: 1,
            tetrahedral_algorithm_3d: 1,
            optimizer: None,
            optimizer_iterations: 0,
            requested_sweep_direction: "z".to_string(),
            resolved_sweep_direction: "z".to_string(),
            transition_shell_thickness_m: 0.0,
            transition_shell_interface_tri3_count: 0,
            interface_marker: 10,
            outer_boundary_marker: 2,
            magnetic_bounds_min_m: [0.0, 0.0, 0.0],
            magnetic_bounds_max_m: [s, s, z_end],
            airbox_bounds_min_m: [0.0, 0.0, 0.0],
            airbox_bounds_max_m: [s, s, z_end],
            magnetic_bounds_relative_error: 0.0,
            airbox_bounds_relative_error: 0.0,
            jacobian_minima_m3_by_family: BTreeMap::from([("prism6".to_string(), jmin)]),
            quality_metric: fullmag_ir::MIXED_V3_QUALITY_METRIC.to_string(),
            scaled_jacobian_minima_by_family: BTreeMap::from([("prism6".to_string(), sjmin)]),
            scaled_jacobian_p05_by_family: BTreeMap::from([("prism6".to_string(), sjp05)]),
            magnetic_volume_m3: v0 + v1,
            expected_magnetic_volume_m3: v0 + v1,
            magnetic_relative_volume_error: 0.0,
            air_volume_m3: vs,
            shared_domain_volume_m3: v0 + vs + v1,
            expected_shared_domain_volume_m3: v0 + vs + v1,
            shared_domain_relative_volume_error: 0.0,
            marker_coverage_complete: true,
            nonconforming_face_count: 0,
            orphan_face_count: 0,
            nonmanifold_face_count: 0,
            coincident_interface_face_count: 0,
            deterministic_inputs: fullmag_ir::mixed_v3_deterministic_inputs(
                fullmag_ir::MIXED_V3_STRATEGY_BODY_ONLY, 1, 1, 1, None, 0,
            ),
            fallbacks_triggered: Vec::new(),
            topology_fingerprint_version: "v3".to_string(),
            topology_fingerprint: topo,
            certificate_digest: String::new(),
            gmsh_version: fullmag_ir::MIXED_V3_GMSH_VERSION.to_string(),
            strategy: fullmag_ir::MIXED_V3_STRATEGY_BODY_ONLY.to_string(),
            effective_gmsh_thread_count: 1,
            cell_family_counts_by_marker: cell_marker_map,
            cell_family_counts_by_part: cell_part_map,
            facet_family_counts_by_role_marker: facet_map,
        };
        cert.certificate_digest = fullmag_ir::mixed_v3_certificate_digest(&cert).unwrap();

        let region_markers = vec![
            fullmag_ir::FemDomainRegionMarkerIR { geometry_name: "pl".to_string(), marker: 1 },
            fullmag_ir::FemDomainRegionMarkerIR { geometry_name: "rl".to_string(), marker: 2 },
        ];
        ir.geometry_assets = Some(fullmag_ir::GeometryAssetsIR {
            fem_mesh_assets: Vec::new(),
            fem_domain_mesh_asset: Some(fullmag_ir::FemDomainMeshAssetIR {
                mesh_source: None,
                mesh: Some(mesh),
                region_markers: region_markers.clone(),
                object_region_markers: Vec::new(),
                build_report: Some(fullmag_ir::FemSharedDomainBuildReportIR {
                    build_mode: "shared_domain".to_string(),
                    fallbacks_triggered: Some(Vec::new()),
                    effective_airbox_target: None,
                    effective_airbox_hmax: None,
                    effective_per_object_targets: std::collections::HashMap::new(),
                    region_markers,
                    object_region_markers: Vec::new(),
                    used_size_field_kinds: Vec::new(),
                    size_fields_realized: Vec::new(),
                    operation_statuses: Vec::new(),
                    thin_film_diagnostics: Vec::new(),
                    magnetic_submesh_signatures: Vec::new(),
                    selector_resolution: Vec::new(),
                    orphan_entities: Vec::new(),
                    rejected_element_types: Vec::new(),
                    degraded: false,
                    authored_regions_count: Some(2),
                    realized_regions_count: Some(2),
                    mixed_layer_topology_certificate: None,
                    mixed_layer_topology_certificate_v2: None,
                    mixed_layer_topology_certificate_v3: Some(cert),
                    pure_prism_topology_certificate: None,
                    mixed_topology_provenance: None,
                    mesh_statistics: None,
                }),
            }),
            fdm_grid_assets: Vec::new(),
        });
        ir
    }

    #[test]
    fn fem_body_only_v3_spacer_marker_zero_not_misclassified_as_airbox() {
        let robin_ir = build_two_body_v3_problem(
            StackMode::BodyOnlySpacer,
            Some(fullmag_ir::RequestedFemDemagIR::PoissonRobin),
        );
        let robin_err = plan(&robin_ir).expect_err(
            "body_only stack with marker-0 spacer must NOT treat spacer as external airbox for PoissonRobin",
        );
        assert!(
            robin_err
                .reasons
                .iter()
                .any(|r| r.contains("no air elements") || r.contains("no air region")),
            "unexpected reasons: {:?}",
            robin_err.reasons
        );

        let no_demag_ir = build_two_body_v3_problem(StackMode::BodyOnlySpacer, None);
        let planned = plan(&no_demag_ir)
            .expect("body_only spacer stack without demag should plan");
        let BackendPlanIR::Fem(fem) = planned.backend_plan else {
            panic!("expected FEM plan");
        };
        assert_eq!(
            fem.domain_mesh_mode,
            fullmag_ir::FemDomainMeshModeIR::MergedMagneticMesh
        );
        assert!(
            fem.air_box_config.is_none(),
            "body_only marker-0 spacer must not synthesize an external airbox config"
        );
    }

    #[test]
    fn fem_touching_split_interface_with_demag_fails_closed() {
        // Helper: extend build_two_body_v3_problem(TouchingSplit, ...) into a shared-airbox mesh
        // with marker-0 air prism + exterior:2 outer faces and recomputed v3 digests.
        let s = 1.0e-8;
        let make_split_airbox = |demag: fullmag_ir::RequestedFemDemagIR| {
            let mut ir = build_two_body_v3_problem(StackMode::TouchingSplit, Some(demag));
            let assets = ir.geometry_assets.as_mut().unwrap();
            let domain = assets.fem_domain_mesh_asset.as_mut().unwrap();
            let mesh = domain.mesh.as_mut().unwrap();
            mesh.nodes.extend_from_slice(&[
                [0.0, 0.0, s],
                [s, 0.0, s],
                [0.0, s, s],
                [0.0, 0.0, -s],
                [0.5 * s, -s, 0.33 * s],
            ]);

            let tet_specs: [([u32; 4], fullmag_ir::FemCellMeshPartIR); 4] = [
                ([9, 10, 11, 12], fullmag_ir::FemCellMeshPartIR::TransitionAir),
                ([10, 11, 12, 13], fullmag_ir::FemCellMeshPartIR::TransitionAir),
                ([11, 12, 13, 14], fullmag_ir::FemCellMeshPartIR::FarAir),
                ([0, 1, 2, 15], fullmag_ir::FemCellMeshPartIR::FarAir),
            ];
            let mut air_vol = 0.0_f64;
            let mut tet_j = Vec::new();
            let mut tet_sj = Vec::new();
            for (mut tet, part) in tet_specs {
                let mut pts: Vec<[f64; 3]> = tet.iter().map(|&n| mesh.nodes[n as usize]).collect();
                if fullmag_ir::cell_jacobian_determinants(fullmag_ir::FemCellTypeIR::Tet4, &pts)[0] <= 0.0 {
                    tet.swap(2, 3);
                    pts = tet.iter().map(|&n| mesh.nodes[n as usize]).collect();
                }
                tet_j.extend(fullmag_ir::cell_jacobian_determinants(fullmag_ir::FemCellTypeIR::Tet4, &pts));
                tet_sj.extend(fullmag_ir::cell_scaled_jacobians(fullmag_ir::FemCellTypeIR::Tet4, &pts));
                air_vol += fullmag_ir::cell_volume(fullmag_ir::FemCellTypeIR::Tet4, &pts).unwrap();
                mesh.cells.types.push(fullmag_ir::FemCellTypeIR::Tet4);
                mesh.cells.nodes.extend_from_slice(&tet);
                let next_off = mesh.cells.offsets.last().copied().unwrap() + 4;
                mesh.cells.offsets.push(next_off);
                let next_ord = mesh.cells.global_ordinals.len() as u64;
                mesh.cells.global_ordinals.push(next_ord);
                mesh.cells.mesh_parts.push(part);
                mesh.element_markers.push(0);
            }

            let mut pyr = [6u32, 7, 10, 9, 16];
            let mut pyr_pts: Vec<[f64; 3]> = pyr.iter().map(|&n| mesh.nodes[n as usize]).collect();
            let mut pyr_j = fullmag_ir::cell_jacobian_determinants(fullmag_ir::FemCellTypeIR::Pyramid5, &pyr_pts);
            if pyr_j.iter().any(|&v| v <= 0.0) {
                pyr.swap(1, 3);
                pyr_pts = pyr.iter().map(|&n| mesh.nodes[n as usize]).collect();
                pyr_j = fullmag_ir::cell_jacobian_determinants(fullmag_ir::FemCellTypeIR::Pyramid5, &pyr_pts);
            }
            let mut pyr_sj = fullmag_ir::cell_scaled_jacobians(fullmag_ir::FemCellTypeIR::Pyramid5, &pyr_pts);
            air_vol += fullmag_ir::cell_volume(fullmag_ir::FemCellTypeIR::Pyramid5, &pyr_pts).unwrap();
            mesh.cells.types.push(fullmag_ir::FemCellTypeIR::Pyramid5);
            mesh.cells.nodes.extend_from_slice(&pyr);
            let pyr_off = mesh.cells.offsets.last().copied().unwrap() + 5;
            mesh.cells.offsets.push(pyr_off);
            let pyr_ord = mesh.cells.global_ordinals.len() as u64;
            mesh.cells.global_ordinals.push(pyr_ord);
            mesh.cells.mesh_parts.push(fullmag_ir::FemCellMeshPartIR::TransitionAir);
            mesh.element_markers.push(0);

            // Turn top of RL [9, 10, 11] (facet 3) and lateral RL quad [6, 7, 10, 9] (facet 7)
            // from Exterior(2) into MaterialInterface(10), and add 14 exterior(2) Tri3 faces on air outer boundary.
            mesh.facets.roles[3] = fullmag_ir::FemFacetRoleIR::MaterialInterface;
            mesh.boundary_markers[3] = 10;
            mesh.facets.roles[7] = fullmag_ir::FemFacetRoleIR::MaterialInterface;
            mesh.boundary_markers[7] = 10;
            for fnodes in [
                [12u32, 13, 14],
                [9, 10, 12],
                [10, 12, 13],
                [10, 11, 13],
                [11, 13, 14],
                [9, 11, 12],
                [11, 12, 14],
                [0, 1, 15],
                [1, 2, 15],
                [0, 2, 15],
                [6, 7, 16],
                [7, 10, 16],
                [10, 9, 16],
                [9, 6, 16],
            ] {
                mesh.facets.types.push(fullmag_ir::FemFacetTypeIR::Tri3);
                mesh.facets.roles.push(fullmag_ir::FemFacetRoleIR::Exterior);
                mesh.facets.nodes.extend_from_slice(&fnodes);
                let next_fo = mesh.facets.nodes.len() as u32;
                mesh.facets.offsets.push(next_fo);
                let next_ford = mesh.facets.global_ordinals.len() as u64;
                mesh.facets.global_ordinals.push(next_ford);
                mesh.boundary_markers.push(2);
            }

            let new_topo = mesh.mixed_topology_fingerprint_v3().unwrap();
            let tet_jmin = tet_j.iter().copied().min_by(f64::total_cmp).unwrap();
            let pyr_jmin = pyr_j.iter().copied().min_by(f64::total_cmp).unwrap();
            let p05_of = |vals: &mut Vec<f64>| -> (f64, f64) {
                vals.sort_by(f64::total_cmp);
                let smin = vals[0];
                let pos = (vals.len() - 1) as f64 * 0.05;
                let lo = pos.floor() as usize;
                let hi = pos.ceil() as usize;
                let w = pos - lo as f64;
                (smin, vals[lo] * (1.0 - w) + vals[hi] * w)
            };
            let (tet_sjmin, tet_sjp05) = p05_of(&mut tet_sj);
            let (pyr_sjmin, pyr_sjp05) = p05_of(&mut pyr_sj);

            let cert = domain
                .build_report
                .as_mut()
                .unwrap()
                .mixed_layer_topology_certificate_v3
                .as_mut()
                .unwrap();
            cert.strategy = fullmag_ir::MIXED_V3_STRATEGY_SHARED_AIRBOX.to_string();
            cert.topology_fingerprint = new_topo.clone();
            for region in &mut cert.magnetic_regions {
                if let Some(ref mut sweep) = region.exact_sweep {
                    sweep.topology_fingerprint = new_topo.clone();
                }
            }
            cert.deterministic_inputs = fullmag_ir::mixed_v3_deterministic_inputs(
                fullmag_ir::MIXED_V3_STRATEGY_SHARED_AIRBOX,
                1,
                1,
                1,
                None,
                0,
            );
            cert.cell_family_counts_by_marker
                .insert("0".to_string(), BTreeMap::from([("pyramid5".to_string(), 1), ("tet4".to_string(), 4)]));
            cert.cell_family_counts_by_part
                .insert("transition_air".to_string(), BTreeMap::from([("pyramid5".to_string(), 1), ("tet4".to_string(), 2)]));
            cert.cell_family_counts_by_part
                .insert("far_air".to_string(), BTreeMap::from([("tet4".to_string(), 2)]));
            cert.facet_family_counts_by_role_marker
                .insert("exterior:2".to_string(), BTreeMap::from([("quad4".to_string(), 5), ("tri3".to_string(), 14)]));
            cert.facet_family_counts_by_role_marker
                .insert("material_interface:10".to_string(), BTreeMap::from([("quad4".to_string(), 1), ("tri3".to_string(), 1)]));
            cert.jacobian_minima_m3_by_family.insert("tet4".to_string(), tet_jmin);
            cert.jacobian_minima_m3_by_family.insert("pyramid5".to_string(), pyr_jmin);
            cert.scaled_jacobian_minima_by_family.insert("tet4".to_string(), tet_sjmin);
            cert.scaled_jacobian_minima_by_family.insert("pyramid5".to_string(), pyr_sjmin);
            cert.scaled_jacobian_p05_by_family.insert("tet4".to_string(), tet_sjp05);
            cert.scaled_jacobian_p05_by_family.insert("pyramid5".to_string(), pyr_sjp05);
            cert.airbox_bounds_min_m = [0.0, -s, -s];
            cert.airbox_bounds_max_m = [s, s, s];
            cert.air_volume_m3 = air_vol;
            cert.shared_domain_volume_m3 = cert.magnetic_volume_m3 + air_vol;
            cert.expected_shared_domain_volume_m3 = cert.shared_domain_volume_m3;
            cert.transition_shell_thickness_m = 0.54 * s;
            cert.transition_shell_interface_tri3_count = 1;
            for (idx, field) in cert.body_material_fields.iter_mut().enumerate() {
                let marker = cert.magnetic_regions[idx].body_marker;
                field.field_digest = fullmag_ir::mixed_v3_body_material_field_digest(
                    field, "v3", &new_topo, marker, marker,
                )
                .unwrap();
            }
            cert.certificate_digest = fullmag_ir::mixed_v3_certificate_digest(cert).unwrap();
            ir
        };

        // 1. CPU Airbox (PoissonRobin / PoissonDirichlet) with non-empty tie_pairs succeeds.
        for demag in [
            fullmag_ir::RequestedFemDemagIR::PoissonRobin,
            fullmag_ir::RequestedFemDemagIR::PoissonDirichlet,
        ] {
            let ok = plan(&make_split_airbox(demag))
                .expect("touching_split_interface with FEM CPU Airbox and tie_pairs must plan");
            assert!(matches!(ok.backend_plan, BackendPlanIR::Fem(_)));
        }

        // 2. Forced GPU FP64 Airbox (PoissonRobin / PoissonDirichlet) with non-empty tie_pairs succeeds,
        // while forced GPU FP32 and forced GPU FredkinKoehler fail closed without CPU fallback.
        for demag in [
            fullmag_ir::RequestedFemDemagIR::PoissonRobin,
            fullmag_ir::RequestedFemDemagIR::PoissonDirichlet,
        ] {
            let mut gpu = make_split_airbox(demag);
            gpu.validation_profile.execution_mode = fullmag_ir::ExecutionMode::Strict;
            gpu.problem_meta.runtime_metadata.insert(
                "runtime_selection".to_string(),
                serde_json::json!({"device": "cuda"}),
            );
            let ok = plan(&gpu)
                .expect("touching_split_interface with FEM GPU FP64 Airbox and tie_pairs must plan");
            assert!(matches!(ok.backend_plan, BackendPlanIR::Fem(_)));
        }

        let mut gpu_fp32 = make_split_airbox(fullmag_ir::RequestedFemDemagIR::PoissonRobin);
        gpu_fp32.backend_policy.execution_precision = fullmag_ir::ExecutionPrecision::Single;
        gpu_fp32.validation_profile.execution_mode = fullmag_ir::ExecutionMode::Strict;
        gpu_fp32.problem_meta.runtime_metadata.insert(
            "runtime_selection".to_string(),
            serde_json::json!({"device": "cuda"}),
        );
        let gpu_fp32_err =
            plan(&gpu_fp32).expect_err("touching_split_interface on forced GPU FP32 must fail closed");
        assert!(
            gpu_fp32_err
                .reasons
                .iter()
                .any(|r| r.contains("fem_mtj_touching_split_interface_demag_unsupported")
                    || r.contains("mtj_forced_gpu_fallback_forbidden")
                    || r.contains("single")
                    || r.contains("fem_gpu")),
            "unexpected GPU FP32 reasons: {:?}",
            gpu_fp32_err.reasons
        );

        let mut gpu_fk = make_split_airbox(fullmag_ir::RequestedFemDemagIR::FredkinKoehler);
        gpu_fk.validation_profile.execution_mode = fullmag_ir::ExecutionMode::Strict;
        gpu_fk.problem_meta.runtime_metadata.insert(
            "runtime_selection".to_string(),
            serde_json::json!({"device": "cuda"}),
        );
        let gpu_fk_err =
            plan(&gpu_fk).expect_err("touching_split_interface forced GPU FredkinKoehler must fail closed");
        assert!(
            gpu_fk_err.reasons.iter().any(|r| {
                r.contains("fem_mtj_touching_split_interface_demag_unsupported")
                    || r.contains("fem_mixed_p1_v3_scope_rejected")
            }),
            "unexpected GPU FK reasons: {:?}",
            gpu_fk_err.reasons
        );

        // 3. FredkinKoehler with touching_split_interface must fail closed.
        let fk_err = plan(&make_split_airbox(fullmag_ir::RequestedFemDemagIR::FredkinKoehler))
            .expect_err("touching_split_interface with FredkinKoehler must fail closed");
        assert!(
            fk_err.reasons.iter().any(|r| {
                r.contains("fem_mtj_touching_split_interface_demag_unsupported")
                    || r.contains("fem_mixed_p1_v3_scope_rejected")
            }),
            "unexpected FK reasons: {:?}",
            fk_err.reasons
        );

        // 4. Empty tie_pairs must fail closed.
        let mut empty_ties = make_split_airbox(fullmag_ir::RequestedFemDemagIR::PoissonRobin);
        if let Some(assets) = empty_ties.geometry_assets.as_mut() {
            if let Some(domain) = assets.fem_domain_mesh_asset.as_mut() {
                if let Some(report) = domain.build_report.as_mut() {
                    if let Some(cert) = report.mixed_layer_topology_certificate_v3.as_mut() {
                        cert.scalar_potential_tie_pairs.clear();
                        cert.scalar_potential_tie_pairs_digest = None;
                    }
                }
            }
        }
        let tie_err = plan(&empty_ties).expect_err("touching_split_interface with empty tie_pairs must fail closed");
        assert!(
            tie_err.reasons.iter().any(|r| {
                r.contains("fem_mtj_touching_split_interface_demag_unsupported")
                    || r.contains("scalar_potential_tie_pair")
            }),
            "unexpected empty-tie reasons: {:?}",
            tie_err.reasons
        );

        // 5. Eigenmodes with include_demag=true continues to fail closed.
        let mut eig_demag = make_split_airbox(fullmag_ir::RequestedFemDemagIR::PoissonRobin);
        eig_demag.study = fullmag_ir::StudyIR::Eigenmodes {
            dynamics: eig_demag.study.dynamics().clone(),
            operator: fullmag_ir::EigenOperatorConfigIR {
                kind: fullmag_ir::EigenOperatorIR::Full2x2,
                include_demag: true,
            },
            count: 1,
            target: fullmag_ir::EigenTargetIR::Lowest,
            equilibrium: fullmag_ir::EquilibriumSourceIR::Provided,
            k_sampling: Some(fullmag_ir::KSamplingIR::Single { k_vector: [0.0, 0.0, 0.0] }),
            bias_field_sweep: None,
            normalization: fullmag_ir::EigenNormalizationIR::UnitL2,
            damping_policy: fullmag_ir::EigenDampingPolicyIR::Ignore,
            spin_wave_bc: fullmag_ir::SpinWaveBoundaryConditionIR::default(),
            magnetostatic_bc: fullmag_ir::MagnetostaticBoundaryConditionIR::default(),
            sampling: fullmag_ir::SamplingIR {
                table_autosave: None,
                stage_autosave: None,
                outputs: vec![fullmag_ir::OutputIR::EigenSpectrum {
                    quantity: "eigenfrequency".to_string(),
                    scope: None,
                    fourier_projection: None,
                }],
            },
            mode_tracking: None,
            include_mechanics: false,
            equilibrium_mechanics: None,
            mechanical_damping_policy: None,
        };
        let eig_err = plan(&eig_demag).expect_err("touching_split_interface with Eigenmodes demag must fail closed");
        assert!(
            eig_err
                .reasons
                .iter()
                .any(|r| r.contains("fem_mtj_touching_split_interface_demag_unsupported")),
            "unexpected reasons: {:?}",
            eig_err.reasons
        );

        let mut eig_nodemag = build_two_body_v3_problem(StackMode::TouchingSplit, None);
        eig_nodemag.study = eig_demag.study.clone();
        if let fullmag_ir::StudyIR::Eigenmodes { operator, .. } = &mut eig_nodemag.study {
            operator.include_demag = false;
        }
        plan(&eig_nodemag).expect("touching_split_interface without demag should plan");
    }

    #[test]
    fn fem_plan_eigen_conformal_v3_remaps_mesh_parts_and_preserves_dg0_jump() {
        let mut ir = build_two_body_v3_problem(StackMode::TouchingConformalDg0, None);
        ir.study = fullmag_ir::StudyIR::Eigenmodes {
            dynamics: ir.study.dynamics().clone(),
            operator: fullmag_ir::EigenOperatorConfigIR {
                kind: fullmag_ir::EigenOperatorIR::Full2x2,
                include_demag: false,
            },
            count: 1,
            target: fullmag_ir::EigenTargetIR::Lowest,
            equilibrium: fullmag_ir::EquilibriumSourceIR::Provided,
            k_sampling: Some(fullmag_ir::KSamplingIR::Single { k_vector: [0.0, 0.0, 0.0] }),
            bias_field_sweep: None,
            normalization: fullmag_ir::EigenNormalizationIR::UnitL2,
            damping_policy: fullmag_ir::EigenDampingPolicyIR::Ignore,
            spin_wave_bc: fullmag_ir::SpinWaveBoundaryConditionIR::default(),
            magnetostatic_bc: fullmag_ir::MagnetostaticBoundaryConditionIR::default(),
            sampling: fullmag_ir::SamplingIR {
                table_autosave: None,
                stage_autosave: None,
                outputs: vec![fullmag_ir::OutputIR::EigenSpectrum {
                    quantity: "eigenfrequency".to_string(),
                    scope: None,
                    fourier_projection: None,
                }],
            },
            mode_tracking: None,
            include_mechanics: false,
            equilibrium_mechanics: None,
            mechanical_damping_policy: None,
        };
        let planned = plan(&ir).expect("conformal DG0 v3 Eigenmodes must plan");
        let BackendPlanIR::FemEigen(eigen) = planned.backend_plan else {
            panic!("expected FemEigen plan");
        };
        let mtj = eigen
            .mtj_interfaces
            .as_ref()
            .expect("planned Eigenmodes must carry mtj_interfaces");
        assert_eq!(mtj.ms_element_field.as_deref(), Some([1.25e6, 0.85e6].as_slice()));
        assert_eq!(mtj.a_element_field.as_deref(), Some([22.0e-12, 14.0e-12].as_slice()));
        assert!(
            eigen.material.ms_field.is_none() && eigen.material.a_field.is_none(),
            "conformal DG0 shared nodes must clear aliased nodal Ms/A_ex fields"
        );
    }

    #[test]
    fn m3_2a_spatial_ku1_and_anisotropy_axis_sampled_plan_across_fdm_fem() {
        let mut ir = ProblemIR::bootstrap_example();
        ir.geometry.entries = vec![GeometryEntryIR::Box {
            name: "strip".to_string(),
            size: [20e-9, 10e-9, 4e-9],
        }];
        ir.backend_policy
            .discretization_hints
            .as_mut()
            .unwrap()
            .fdm
            .as_mut()
            .unwrap()
            .cell = [10e-9, 5e-9, 2e-9];
        let object_id = ir.magnets[0].object_id.clone().unwrap_or_else(|| "strip".to_string());
        ir.materials[0].uniaxial_anisotropy = Some(1.0e4);
        ir.materials[0].anisotropy_axis = Some([0.0, 0.0, 1.0]);

        let ku1_values = vec![1.0e4, 2.0e4, 3.0e4, 4.0e4, 1.5e4, 2.5e4, 3.5e4, 4.5e4];
        let axis_values = vec![
            1.0, 0.0, 0.0,
            0.0, 1.0, 0.0,
            0.0, 0.0, 1.0,
            1.0, 1.0, 0.0,
            0.0, 1.0, 1.0,
            1.0, 0.0, 1.0,
            2.0, 0.0, 0.0,
            0.0, 0.0, 3.0,
        ];
        ir.material_field_assets.push(fullmag_ir::MaterialFieldAssetIR {
            asset_id: "ku1_sampled".to_string(),
            artifact_path: None,
            parameter: fullmag_ir::MaterialParameterNameIR::Ku1,
            owner_object_id: object_id.clone(),
            source_region_id: None,
            mesh_id: String::new(),
            mesh_generation_id: String::new(),
            location: fullmag_ir::MaterialFieldLocationIR::Cell,
            component_count: 1,
            unit: "J/m^3".to_string(),
            values: ku1_values.clone(),
            min: 1.0e4,
            max: 4.5e4,
            mean: 2.75e4,
            provenance: fullmag_ir::MaterialFieldProvenanceIR::default(),
        });
        ir.material_field_assets.push(fullmag_ir::MaterialFieldAssetIR {
            asset_id: "axis_sampled".to_string(),
            artifact_path: None,
            parameter: fullmag_ir::MaterialParameterNameIR::AnisotropyAxis,
            owner_object_id: object_id.clone(),
            source_region_id: None,
            mesh_id: String::new(),
            mesh_generation_id: String::new(),
            location: fullmag_ir::MaterialFieldLocationIR::Cell,
            component_count: 3,
            unit: "1".to_string(),
            values: axis_values.clone(),
            min: 0.0,
            max: 3.0,
            mean: 0.5,
            provenance: fullmag_ir::MaterialFieldProvenanceIR::default(),
        });
        ir.material_parameter_fields.push(fullmag_ir::MaterialParameterAssignmentIR {
            assignment_id: "ku1_assign".to_string(),
            owner_object: object_id.clone(),
            region_id: None,
            parameter: fullmag_ir::MaterialParameterNameIR::Ku1,
            priority: 10,
            conflict_policy: fullmag_ir::RegionConflictPolicyIR::HigherPriorityWins,
            value: fullmag_ir::MaterialParameterFieldIR::Sampled {
                asset_id: "ku1_sampled".to_string(),
                component_count: 1,
                location: fullmag_ir::MaterialFieldLocationIR::Cell,
                unit: "J/m^3".to_string(),
            },
        });
        ir.material_parameter_fields.push(fullmag_ir::MaterialParameterAssignmentIR {
            assignment_id: "axis_assign".to_string(),
            owner_object: object_id.clone(),
            region_id: None,
            parameter: fullmag_ir::MaterialParameterNameIR::AnisotropyAxis,
            priority: 10,
            conflict_policy: fullmag_ir::RegionConflictPolicyIR::HigherPriorityWins,
            value: fullmag_ir::MaterialParameterFieldIR::Sampled {
                asset_id: "axis_sampled".to_string(),
                component_count: 3,
                location: fullmag_ir::MaterialFieldLocationIR::Cell,
                unit: "1".to_string(),
            },
        });

        let planned = plan(&ir).expect("FDM sampled Ku1 and AnisotropyAxis must plan");
        let BackendPlanIR::Fdm(fdm) = planned.backend_plan else {
            panic!("expected single-grid FDM plan");
        };
        assert_eq!(fdm.material.ku1_field.as_deref(), Some(ku1_values.as_slice()));
        let axes = fdm.material.anisotropy_axis_field.as_ref().expect("axis field");
        assert_eq!(axes.len(), 8);
        assert!((axes[3][0] - std::f64::consts::FRAC_1_SQRT_2).abs() < 1e-12);
        assert!((axes[6][0] - 1.0).abs() < 1e-12);

        // FEM on a single-body domain mesh asset with 4 vertices matching the sampled length
        let mut fem_ir = fem_minimal_test_ir();
        fem_ir.materials[0].uniaxial_anisotropy = Some(1.0e4);
        fem_ir.materials[0].anisotropy_axis = Some([0.0, 0.0, 1.0]);
        let fem_ku1 = vec![1.0e4, 2.0e4, 3.0e4, 4.0e4];
        let fem_axis = vec![
            1.0, 0.0, 0.0,
            0.0, 1.0, 0.0,
            0.0, 0.0, 1.0,
            1.0, 1.0, 0.0,
        ];
        fem_ir.material_field_assets = vec![
            fullmag_ir::MaterialFieldAssetIR {
                asset_id: "fem_ku1".to_string(),
                artifact_path: None,
                parameter: fullmag_ir::MaterialParameterNameIR::Ku1,
                owner_object_id: object_id.clone(),
                source_region_id: None,
                mesh_id: String::new(),
                mesh_generation_id: String::new(),
                location: fullmag_ir::MaterialFieldLocationIR::Node,
                component_count: 1,
                unit: "J/m^3".to_string(),
                values: fem_ku1.clone(),
                min: 1.0e4,
                max: 4.0e4,
                mean: 2.5e4,
                provenance: fullmag_ir::MaterialFieldProvenanceIR::default(),
            },
            fullmag_ir::MaterialFieldAssetIR {
                asset_id: "fem_axis".to_string(),
                artifact_path: None,
                parameter: fullmag_ir::MaterialParameterNameIR::AnisotropyAxis,
                owner_object_id: object_id.clone(),
                source_region_id: None,
                mesh_id: String::new(),
                mesh_generation_id: String::new(),
                location: fullmag_ir::MaterialFieldLocationIR::Node,
                component_count: 3,
                unit: "1".to_string(),
                values: fem_axis,
                min: 0.0,
                max: 1.0,
                mean: 0.4,
                provenance: fullmag_ir::MaterialFieldProvenanceIR::default(),
            },
        ];
        fem_ir.material_parameter_fields = vec![
            fullmag_ir::MaterialParameterAssignmentIR {
                assignment_id: "fem_ku1_assign".to_string(),
                owner_object: object_id.clone(),
                region_id: None,
                parameter: fullmag_ir::MaterialParameterNameIR::Ku1,
                priority: 10,
                conflict_policy: fullmag_ir::RegionConflictPolicyIR::HigherPriorityWins,
                value: fullmag_ir::MaterialParameterFieldIR::Sampled {
                    asset_id: "fem_ku1".to_string(),
                    component_count: 1,
                    location: fullmag_ir::MaterialFieldLocationIR::Node,
                    unit: "J/m^3".to_string(),
                },
            },
            fullmag_ir::MaterialParameterAssignmentIR {
                assignment_id: "fem_axis_assign".to_string(),
                owner_object: object_id,
                region_id: None,
                parameter: fullmag_ir::MaterialParameterNameIR::AnisotropyAxis,
                priority: 10,
                conflict_policy: fullmag_ir::RegionConflictPolicyIR::HigherPriorityWins,
                value: fullmag_ir::MaterialParameterFieldIR::Sampled {
                    asset_id: "fem_axis".to_string(),
                    component_count: 3,
                    location: fullmag_ir::MaterialFieldLocationIR::Node,
                    unit: "1".to_string(),
                },
            },
        ];
        let fem_planned = plan(&fem_ir).expect("FEM sampled Ku1 and AnisotropyAxis must plan");
        let BackendPlanIR::Fem(fem) = fem_planned.backend_plan else {
            panic!("expected FEM plan");
        };
        assert_eq!(fem.material.ku_field.as_deref(), Some(fem_ku1.as_slice()));
        let fem_axes = fem.anisotropy_axis_field.as_ref().expect("FEM axis field");
        assert!((fem_axes[3][0] - std::f64::consts::FRAC_1_SQRT_2).abs() < 1e-12);
    }

    #[test]
    fn m3_2a_missing_sampled_asset_fails_closed() {
        let mut ir = ProblemIR::bootstrap_example();
        let object_id = ir.magnets[0].object_id.clone().unwrap_or_else(|| "strip".to_string());
        ir.material_parameter_fields.push(fullmag_ir::MaterialParameterAssignmentIR {
            assignment_id: "missing_ku1".to_string(),
            owner_object: object_id,
            region_id: None,
            parameter: fullmag_ir::MaterialParameterNameIR::Ku1,
            priority: 10,
            conflict_policy: fullmag_ir::RegionConflictPolicyIR::HigherPriorityWins,
            value: fullmag_ir::MaterialParameterFieldIR::Sampled {
                asset_id: "does_not_exist".to_string(),
                component_count: 1,
                location: fullmag_ir::MaterialFieldLocationIR::Cell,
                unit: "J/m^3".to_string(),
            },
        });
        let err = plan(&ir).expect_err("missing sampled material_field_asset must fail closed");
        assert!(
            err.reasons.iter().any(|r| r.contains("does_not_exist")),
            "unexpected reasons: {:?}",
            err.reasons
        );
    }

    #[test]
    fn m3_2a_voronoi_granular_plan_lowers_fem_and_fdm() {
        let mut ir = ProblemIR::bootstrap_example();
        let object_id = ir.magnets[0].object_id.clone().unwrap_or_else(|| "strip".to_string());
        let vf = fullmag_ir::VoronoiParameterFieldIR {
            kind: "voronoi_granular".to_string(),
            schema_version: "voronoi_granular_field.v1".to_string(),
            object_id: object_id.clone(),
            grain_size: 10.0e-9,
            seed: 20261128,
            ms_std: 0.05,
            ku1_mean: 2.0e3,
            ku1_std: 8.0e2,
            axis_distribution: fullmag_ir::VoronoiAxisDistributionIR::UniformInPlane,
            gb_exchange_scale: 0.80,
            cone_angle_rad: None,
            cone_axis: None,
        };
        ir.voronoi_fields.push(vf.clone());
        let planned = plan(&ir).expect("single-grid FDM Voronoi plan must succeed");
        let BackendPlanIR::Fdm(fdm) = planned.backend_plan else {
            panic!("expected FDM plan");
        };
        assert_eq!(fdm.voronoi_realizations.len(), 1);
        assert_eq!(fdm.voronoi_realizations[0].voronoi_realization_sha256.len(), 64);
        assert!(fdm.material.ms_field.is_some());
        assert!(fdm.material.ku1_field.is_some());
        assert!(fdm.material.anisotropy_axis_field.is_some());
        assert!(fdm.material.exchange_face_x_plus.is_some());

        // Forced multilayer FDM CPU works in M3.2a; forced CUDA is blocked until M3.2b; FP32 is blocked.
        let mut ml = stacked_two_body_multilayer_problem();
        let mut ml_vf = vf.clone();
        ml_vf.object_id = "free".to_string();
        ml.voronoi_fields.push(ml_vf.clone());
        let ml_plan = plan(&ml).expect("multilayer CPU Voronoi plan must succeed in M3.2a");
        let BackendPlanIR::FdmMultilayer(ml_ir) = ml_plan.backend_plan else {
            panic!("expected multilayer plan");
        };
        assert_eq!(ml_ir.voronoi_realizations.len(), 1);
        assert!(ml_ir.layers[0].material.ku1_field.is_some());
        assert!(ml_ir.layers[0].material.exchange_face_x_plus.is_some());

        let mut ml_cuda = cuda_three_d_identity_multilayer_problem();
        ml_cuda.voronoi_fields.push(ml_vf.clone());
        let ml_cuda_plan = plan(&ml_cuda).expect("FP64 multilayer CUDA Voronoi plan must succeed in M3.2b");
        let BackendPlanIR::FdmMultilayer(ml_cuda_ir) = ml_cuda_plan.backend_plan else {
            panic!("expected multilayer plan for FP64 CUDA");
        };
        assert_eq!(ml_cuda_ir.voronoi_realizations.len(), 1);
        assert!(ml_cuda_ir.layers[0].material.ku1_field.is_some());
        assert!(ml_cuda_ir.layers[0].material.exchange_face_x_plus.is_some());

        let mut ml_fp32 = ml_cuda.clone();
        ml_fp32.backend_policy.execution_precision = ExecutionPrecision::Single;
        assert!(plan(&ml_fp32).is_err(), "FP32 multilayer Voronoi must be rejected");

        // Also check FEM Voronoi lowering on fem_minimal_test_ir() scaled to nanometer dimensions
        let mut fem_ir = fem_minimal_test_ir();
        if let Some(domain_asset) = fem_ir
            .geometry_assets
            .as_mut()
            .and_then(|ga| ga.fem_domain_mesh_asset.as_mut())
        {
            if let Some(mesh) = domain_asset.mesh.as_mut() {
                mesh.nodes = vec![
                    [0.0, 0.0, 0.0],
                    [40.0e-9, 0.0, 0.0],
                    [0.0, 40.0e-9, 0.0],
                    [0.0, 0.0, 4.0e-9],
                ];
            }
        }
        fem_ir.voronoi_fields.push(vf);
        let fem_planned = plan(&fem_ir).expect("FEM Voronoi plan must succeed");
        let BackendPlanIR::Fem(fem) = fem_planned.backend_plan else {
            panic!("expected FEM plan");
        };
        assert_eq!(fem.voronoi_realizations.len(), 1);
        assert!(fem.material.ms_field.is_some());
        assert!(fem.material.ku_field.is_some());
        assert!(fem.anisotropy_axis_field.is_some());
        assert!(fem.a_element_field.is_some());
    }
}

fn fem_eigen_shared_domain_open_airbox_test_problem(periodic: bool) -> ProblemIR {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fem;
    ir.backend_policy.discretization_hints = Some(fullmag_ir::DiscretizationHintsIR {
        fdm: None,
        fem: Some(fullmag_ir::FemHintsIR {
            gpu_bb_preconditioner: None,
            order: 1,
            hmax: 2e-9,
            mesh: Some("meshes/unit_tet.msh".to_string()),
            demag_solver_policy: None,
        }),
        hybrid: None,
    });
    let mut mesh = fullmag_ir::MeshIR {
        mesh_name: if periodic { "strip_air_pbc" } else { "strip_air_open" }.to_string(),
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
        facets: if periodic {
            fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![[0, 1, 2], [4, 5, 6]])
        } else {
            fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![])
        },
        boundary_markers: if periodic { vec![10, 11] } else { vec![] },
        periodic_boundary_pairs: if periodic {
            vec![fullmag_ir::MeshPeriodicBoundaryPairIR {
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
            }]
        } else {
            Vec::new()
        },
        periodic_node_pairs: if periodic {
            vec![fullmag_ir::MeshPeriodicNodePairIR {
                pair_id: "x_faces".to_string(),
                node_a: 0,
                node_b: 1,
            }]
        } else {
            Vec::new()
        },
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
        count: 4,
        target: fullmag_ir::EigenTargetIR::FrequencyWindow {
            frequency_min_hz: 0.0,
            frequency_max_hz: 20.0e9,
        },
        equilibrium: fullmag_ir::EquilibriumSourceIR::Provided,
        k_sampling: Some(fullmag_ir::KSamplingIR::Single {
            k_vector: if periodic { [0.25, 0.0, 0.0] } else { [0.0, 0.0, 0.0] },
        }),
        bias_field_sweep: None,
        normalization: fullmag_ir::EigenNormalizationIR::UnitL2,
        damping_policy: fullmag_ir::EigenDampingPolicyIR::Ignore,
        spin_wave_bc: if periodic {
            fullmag_ir::SpinWaveBoundaryConditionIR::Config(fullmag_ir::SpinWaveBoundaryConfigIR {
                kind: fullmag_ir::SpinWaveBoundaryKindIR::Floquet,
                boundary_pair_id: Some("x_faces".to_string()),
                pair_ids: Vec::new(),
                phase_convention: fullmag_ir::PhaseConventionIR::default(),
                surface_anisotropy_ks: None,
                surface_anisotropy_axis: None,
            })
        } else {
            fullmag_ir::SpinWaveBoundaryConditionIR::default()
        },
        magnetostatic_bc: if periodic {
            fullmag_ir::MagnetostaticBoundaryConditionIR::FloquetAirbox
        } else {
            fullmag_ir::MagnetostaticBoundaryConditionIR::OpenAirboxK0
        },
        sampling: fullmag_ir::SamplingIR {
            table_autosave: None,
            stage_autosave: None,
            outputs: vec![fullmag_ir::OutputIR::EigenSpectrum {
                quantity: "eigenfrequency".to_string(),
                scope: None,
                fourier_projection: None,
            }],
        },
        mode_tracking: None,
        include_mechanics: false,
        equilibrium_mechanics: None,
        mechanical_damping_policy: None,
    };
    ir
}

#[test]
fn fem_eigen_c7_rejects_active_stt_sot_and_allows_zero_or_disabled() {
    let base = fem_eigen_shared_domain_open_airbox_test_problem(false);
    plan(&base).expect("clean open_airbox_k0 problem plans");

    let mut active_zl = base.clone();
    active_zl.spin_torque_modules.push(fullmag_ir::SpinTorqueModuleIR::ZhangLi {
        schema_version: None,
        id: None,
        target: None,
        formula_version: "zhang_li.legacy_fullmag.v0".to_string(),
        operator_version: None,
        current_density: Some([1.0e11, 0.0, 0.0]),
        current_source: None,
        degree: 0.7,
        beta: 0.02,
        lande_g: None,
    });
    let err = plan(&active_zl).expect_err("C-7: active Zhang-Li STT must fail planning");
    assert!(err.reasons.iter().any(|r| r.contains("spin_torque")), "{err:?}");

    let mut zero_zl = active_zl.clone();
    if let fullmag_ir::SpinTorqueModuleIR::ZhangLi { current_density, .. } = &mut zero_zl.spin_torque_modules[0] {
        *current_density = Some([0.0, 0.0, 0.0]);
    }
    plan(&zero_zl).expect("C-7: J == 0 Zhang-Li STT must be allowed");

    let mut active_sot = base.clone();
    active_sot.spin_torque_modules.push(fullmag_ir::SpinTorqueModuleIR::PrescribedSot {
        schema_version: "prescribed_sot.v1".to_string(),
        id: "sot".to_string(),
        target: Some(fullmag_ir::RegionRefIR {
            object_id: "strip".to_string(),
            region_id: None,
        }),
        formula: fullmag_ir::PrescribedSotFormulaIR::FullmagV1 {
            drive: fullmag_ir::PrescribedSotV1DriveIR::SignedScalar {
                current_density_apm2: 5.0e10,
                sigma_hat: [0.0, 1.0, 0.0],
                envelope: None,
            },
            xi_dl: 0.1,
            xi_fl: 0.0,
            free_layer_thickness_m: 2.0e-9,
        },
    });
    let sot_err = plan(&active_sot).expect_err("C-7: active SOT must fail planning");
    assert!(sot_err.reasons.iter().any(|r| r.contains("spin_torque")), "{sot_err:?}");

    let mut zero_sot = active_sot;
    if let fullmag_ir::SpinTorqueModuleIR::PrescribedSot {
        formula:
            fullmag_ir::PrescribedSotFormulaIR::FullmagV1 {
                drive:
                    fullmag_ir::PrescribedSotV1DriveIR::SignedScalar {
                        current_density_apm2,
                        ..
                    },
                ..
            },
        ..
    } = &mut zero_sot.spin_torque_modules[0]
    {
        *current_density_apm2 = 0.0;
    }
    plan(&zero_sot).expect("C-7: J == 0 SOT must be allowed");

    let mut legacy_stt = base;
    legacy_stt.current_density = Some([1.0e10, 0.0, 0.0]);
    legacy_stt.stt_degree = Some(0.5);
    legacy_stt.stt_beta = Some(0.05);
    let legacy_err = plan(&legacy_stt).expect_err("C-7: non-zero legacy STT must fail planning");
    assert!(legacy_err.reasons.iter().any(|r| r.contains("stt") || r.contains("spin_torque")), "{legacy_err:?}");
}

#[test]
fn fem_eigen_c5_rejects_invalid_bc_k_combinations_and_auto_promotes_finite_demag_k0() {
    let mut open_auto = fem_eigen_shared_domain_open_airbox_test_problem(false);
    if let fullmag_ir::StudyIR::Eigenmodes { magnetostatic_bc, .. } = &mut open_auto.study {
        *magnetostatic_bc = fullmag_ir::MagnetostaticBoundaryConditionIR::Open;
    }
    let promoted = plan(&open_auto).expect("C-5: isolated finite film with Open+Free+Demag+Full2x2+k=0 auto-promotes to OpenAirboxK0");
    match &promoted.backend_plan {
        BackendPlanIR::FemEigen(fem) => {
            assert_eq!(fem.magnetostatic_bc, fullmag_ir::MagnetostaticBoundaryConditionIR::OpenAirboxK0);
        }
        other => panic!("expected FemEigen, got {other:?}"),
    }

    let mut nonzero_free = fem_eigen_shared_domain_open_airbox_test_problem(false);
    if let fullmag_ir::StudyIR::Eigenmodes { k_sampling, .. } = &mut nonzero_free.study {
        *k_sampling = Some(fullmag_ir::KSamplingIR::Single { k_vector: [1.0e6, 0.0, 0.0] });
    }
    let err = plan(&nonzero_free).expect_err("C-5: Free BC with k != 0 must fail");
    assert!(err.reasons.iter().any(|r| r.contains("nonzero_k")), "{err:?}");

    let mut bad_floquet = fem_eigen_shared_domain_open_airbox_test_problem(false);
    if let fullmag_ir::StudyIR::Eigenmodes { magnetostatic_bc, .. } = &mut bad_floquet.study {
        *magnetostatic_bc = fullmag_ir::MagnetostaticBoundaryConditionIR::FloquetAirbox;
    }
    let err2 = plan(&bad_floquet).expect_err("C-5: (FloquetAirbox, Free) must fail");
    assert!(err2.reasons.iter().any(|r| r.contains("floquet_airbox")), "{err2:?}");
}

#[test]
fn fem_eigen_r3_r10_o2_c2_admits_dirichlet_local_robin_override_gpu_kpath_window_and_ku1() {
    // R-3: poisson_dirichlet + local_dipole Robin + C-2 uniform Ku1 on open_airbox_k0
    let mut open_dir = fem_eigen_shared_domain_open_airbox_test_problem(false);
    open_dir.energy_terms = vec![
        fullmag_ir::EnergyTermIR::Exchange,
        fullmag_ir::EnergyTermIR::Demag {
            realization: fullmag_ir::RequestedFemDemagIR::PoissonDirichlet,
        },
    ];
    open_dir.materials[0].uniaxial_anisotropy = Some(1.6e5);
    open_dir.materials[0].anisotropy_axis = Some([0.0, 0.0, 1.0]);
    if let fullmag_ir::StudyIR::Eigenmodes { damping_policy, .. } = &mut open_dir.study {
        *damping_policy = fullmag_ir::EigenDampingPolicyIR::Include;
    }
    open_dir.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({"device": "gpu"}),
    );
    open_dir.problem_meta.runtime_metadata.insert(
        "modal_solver_policy".to_string(),
        serde_json::json!({"max_linear_iterations": 8}),
    );
    let planned_dir = plan(&open_dir)
        .expect("R-3/R-10/C-2: open_airbox_k0 admits PoissonDirichlet, Ku1, Include damping, GPU, and solver_policy");
    let res_dir = planned_dir.provenance.fem_eigen_execution_resolution.as_ref().unwrap();
    assert_eq!(res_dir.resolved_device, fullmag_ir::ExecutionDevice::Gpu);
    assert_eq!(res_dir.resolved_engine, fullmag_ir::FemEigenEngineIR::GpuModalDeviceKrylov);

    // R-10: runtime_device_override honored in open_airbox_k0
    let mut open_override = fem_eigen_shared_domain_open_airbox_test_problem(false);
    open_override.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({"device": "auto"}),
    );
    open_override.problem_meta.runtime_metadata.insert(
        "runtime_device_override".to_string(),
        serde_json::json!({"device": "gpu", "source": "managed_launcher"}),
    );
    let planned_override = plan(&open_override)
        .expect("R-10: open_airbox_k0 must honor runtime_device_override=gpu when requested=auto");
    let res_override = planned_override.provenance.fem_eigen_execution_resolution.as_ref().unwrap();
    assert_eq!(res_override.resolved_device, fullmag_ir::ExecutionDevice::Gpu);

    // O-2: GPU Floquet FrequencyWindow (with f_min == 0) + KPath + solver_policy + Ku1
    let mut gpu_floquet = fem_eigen_shared_domain_open_airbox_test_problem(true);
    gpu_floquet.materials[0].uniaxial_anisotropy = Some(1.6e5);
    gpu_floquet.materials[0].anisotropy_axis = Some([0.0, 0.0, 1.0]);
    gpu_floquet.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({"device": "gpu"}),
    );
    gpu_floquet.problem_meta.runtime_metadata.insert(
        "modal_solver_policy".to_string(),
        serde_json::json!({"max_linear_iterations": 12}),
    );
    if let fullmag_ir::StudyIR::Eigenmodes { k_sampling, target, .. } = &mut gpu_floquet.study {
        *target = fullmag_ir::EigenTargetIR::FrequencyWindow {
            frequency_min_hz: 0.0,
            frequency_max_hz: 25.0e9,
        };
        *k_sampling = Some(fullmag_ir::KSamplingIR::Path {
            points: vec![
                fullmag_ir::KPointIR { label: Some("G".to_string()), k_vector: [0.0, 0.0, 0.0] },
                fullmag_ir::KPointIR { label: Some("X".to_string()), k_vector: [0.25, 0.0, 0.0] },
            ],
            samples_per_segment: vec![3],
            closed: false,
        });
    }
    let planned_gpu_kpath = plan(&gpu_floquet)
        .expect("O-2/R-10/C-2: GPU Floquet admits FrequencyWindow(f_min=0), KPath, solver_policy, and Ku1");
    let res_gpu = planned_gpu_kpath.provenance.fem_eigen_execution_resolution.as_ref().unwrap();
    assert_eq!(res_gpu.resolved_device, fullmag_ir::ExecutionDevice::Gpu);
    assert_eq!(res_gpu.resolved_engine, fullmag_ir::FemEigenEngineIR::GpuModalDeviceKrylov);
}

#[test]
fn fem_eigen_spatial_graded_ms_and_aex_matches_relax_plan_fields() {
    let mut eigen_ir = fem_eigen_shared_domain_open_airbox_test_problem(false);
    eigen_ir.materials[0].uniaxial_anisotropy = Some(1.0e5);
    eigen_ir.materials[0].anisotropy_axis = Some([0.0, 0.0, 1.0]);
    // Redundant uniform ku_field matching scalar Ku1 must collapse to None on both plans.
    eigen_ir.materials[0].ku_field = Some(vec![1.0e5; 8]);
    eigen_ir.material_parameter_fields.push(
        fullmag_ir::MaterialParameterAssignmentIR {
            assignment_id: "graded_ms".to_string(),
            owner_object: "strip".to_string(),
            region_id: None,
            parameter: fullmag_ir::MaterialParameterNameIR::Ms,
            value: fullmag_ir::MaterialParameterFieldIR::Linear {
                base: 800_000.0,
                gradient: [50_000.0, 0.0, 0.0],
                frame: fullmag_ir::RegionFrameIR::World,
                unit: Some("A/m".to_string()),
            },
            priority: 10,
            conflict_policy: fullmag_ir::RegionConflictPolicyIR::Error,
        },
    );
    eigen_ir.material_parameter_fields.push(
        fullmag_ir::MaterialParameterAssignmentIR {
            assignment_id: "graded_aex".to_string(),
            owner_object: "strip".to_string(),
            region_id: None,
            parameter: fullmag_ir::MaterialParameterNameIR::Aex,
            value: fullmag_ir::MaterialParameterFieldIR::Linear {
                base: 1.3e-11,
                gradient: [2.0e-12, 0.0, 0.0],
                frame: fullmag_ir::RegionFrameIR::World,
                unit: Some("J/m".to_string()),
            },
            priority: 10,
            conflict_policy: fullmag_ir::RegionConflictPolicyIR::Error,
        },
    );
    eigen_ir.material_parameter_fields.push(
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
    );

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
        sampling: fullmag_ir::ProblemIR::bootstrap_example()
            .study
            .sampling()
            .clone(),
        mechanics: None,
    };

    let planned_relax = plan(&relax_ir).expect("graded FEM relax plan must succeed");
    let planned_eigen = plan(&eigen_ir).expect("graded FEM eigen plan must succeed");
    let fullmag_ir::BackendPlanIR::Fem(relax_plan) = planned_relax.backend_plan else {
        panic!("expected Fem relax plan");
    };
    let fullmag_ir::BackendPlanIR::FemEigen(eigen_plan) = planned_eigen.backend_plan else {
        panic!("expected FemEigen plan");
    };
    assert!(
        relax_plan.material.ms_field.is_some(),
        "relax plan must materialize spatial Ms field"
    );
    assert!(
        relax_plan.material.a_field.is_some(),
        "relax plan must materialize spatial Aex field"
    );
    assert!(
        relax_plan.material.alpha_field.is_some(),
        "relax plan must materialize spatial Alpha field"
    );
    assert_eq!(
        eigen_plan.material.ms_field, relax_plan.material.ms_field,
        "FemEigenPlanIR must materialize the exact same nodal Ms field as FemPlanIR"
    );
    assert_eq!(
        eigen_plan.material.a_field, relax_plan.material.a_field,
        "FemEigenPlanIR must materialize the exact same nodal Aex field as FemPlanIR"
    );
    assert_eq!(
        eigen_plan.material.alpha_field, relax_plan.material.alpha_field,
        "FemEigenPlanIR must materialize the exact same nodal Alpha field as FemPlanIR"
    );
    assert_eq!(
        eigen_plan.material.dind_field, relax_plan.material.dind_field,
        "FemEigenPlanIR must match FemPlanIR dind_field"
    );
    assert_eq!(
        eigen_plan.material.dbulk_field, relax_plan.material.dbulk_field,
        "FemEigenPlanIR must match FemPlanIR dbulk_field"
    );
    assert_eq!(
        eigen_plan.material.ku_field, None,
        "uniform ku_field equal to scalar Ku1 must collapse to None on eigen plan"
    );
    assert_eq!(
        eigen_plan.material.ku_field, relax_plan.material.ku_field,
        "FemEigenPlanIR must match FemPlanIR normalized ku_field"
    );
    let ms = eigen_plan.material.ms_field.as_ref().unwrap();
    assert!(
        (ms[1] - ms[0]).abs() > 1.0e4,
        "spatial Ms gradient along x must produce distinct nodal values: {ms:?}"
    );
    let aex = eigen_plan.material.a_field.as_ref().unwrap();
    assert!(
        (aex[1] - aex[0]).abs() > 1.0e-12,
        "spatial Aex gradient along x must produce distinct nodal values: {aex:?}"
    );
    let alpha = eigen_plan.material.alpha_field.as_ref().unwrap();
    assert!(
        (alpha[1] - alpha[0]).abs() > 5.0e-3,
        "spatial Alpha gradient along x must produce distinct nodal values: {alpha:?}"
    );
}

#[test]
fn fem_eigen_heterogeneous_magnets_match_relax_material_fields() {
    let mut relax_ir = ProblemIR::bootstrap_example();
    relax_ir.backend_policy.requested_backend = BackendTarget::Fem;
    relax_ir.backend_policy.execution_precision = fullmag_ir::ExecutionPrecision::Double;
    relax_ir.backend_policy.discretization_hints = Some(fullmag_ir::DiscretizationHintsIR {
        fdm: None,
        fem: Some(fullmag_ir::FemHintsIR {
            gpu_bb_preconditioner: None,
            order: 1,
            hmax: 2e-9,
            mesh: Some("meshes/strip.msh".to_string()),
            demag_solver_policy: None,
        }),
        hybrid: None,
    });
    relax_ir.energy_terms = vec![
        fullmag_ir::EnergyTermIR::Exchange,
        fullmag_ir::EnergyTermIR::Zeeman {
            b: [0.0, 0.0, 0.1],
        },
    ];
    relax_ir.geometry.entries.push(GeometryEntryIR::Box {
        name: "second".to_string(),
        size: [20e-9, 10e-9, 5e-9],
    });
    relax_ir.regions.push(RegionIR {
        name: "second".to_string(),
        geometry: "second".to_string(),
    });
    relax_ir.materials[0].damping = 0.01;
    relax_ir.materials[0].interfacial_dmi = Some(1.0e-3);
    relax_ir.materials[0].bulk_dmi = Some(-0.5e-3);
    relax_ir.materials.push(fullmag_ir::MaterialIR {
        name: "Co".to_string(),
        saturation_magnetisation: 1.4e6,
        exchange_stiffness: 2.5e-11,
        damping: 0.05,
        uniaxial_anisotropy: None,
        uniaxial_anisotropy_k2: None,
        anisotropy_axis: None,
        cubic_anisotropy_kc1: None,
        cubic_anisotropy_kc2: None,
        cubic_anisotropy_kc3: None,
        cubic_anisotropy_axis1: None,
        cubic_anisotropy_axis2: None,
        interfacial_dmi: Some(2.0e-3),
        bulk_dmi: Some(-1.5e-3),
        ms_field: None,
        a_field: None,
        alpha_field: None,
        ku_field: None,
        ku2_field: None,
        kc1_field: None,
        kc2_field: None,
        kc3_field: None,
        dind_field: None,
        dbulk_field: None,
        ..Default::default()
    });
    relax_ir.magnets.push(MagnetIR {
        object_id: None,
        name: "second".to_string(),
        region: "second".to_string(),
        material: "Co".to_string(),
        initial_magnetization: Some(InitialMagnetizationIR::Uniform {
            value: [0.0, 0.0, 1.0],
        }),
        absorbing_boundary: None,
    });
    relax_ir.geometry_assets = Some(fullmag_ir::GeometryAssetsIR {
        fdm_grid_assets: vec![],
        fem_mesh_assets: vec![
            fullmag_ir::FemMeshAssetIR {
                geometry_name: "strip".to_string(),
                mesh_source: None,
                mesh: Some(fullmag_ir::MeshIR {
                    mesh_name: "strip".to_string(),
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
                }),
            },
            fullmag_ir::FemMeshAssetIR {
                geometry_name: "second".to_string(),
                mesh_source: None,
                mesh: Some(fullmag_ir::MeshIR {
                    mesh_name: "second".to_string(),
                    nodes: vec![
                        [0.0, 0.0, 2.0],
                        [1.0, 0.0, 2.0],
                        [0.0, 1.0, 2.0],
                        [0.0, 0.0, 3.0],
                    ],
                    cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3]]),
                    element_markers: vec![1],
                    facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![[0, 1, 2]]),
                    boundary_markers: vec![1],
                    periodic_boundary_pairs: Vec::new(),
                    periodic_node_pairs: Vec::new(),
                    per_domain_quality: std::collections::HashMap::new(),
                }),
            },
        ],
        fem_domain_mesh_asset: None,
    });

    let mut eigen_ir = relax_ir.clone();
    eigen_ir.study = fullmag_ir::StudyIR::Eigenmodes {
        dynamics: relax_ir.study.dynamics().clone(),
        operator: fullmag_ir::EigenOperatorConfigIR {
            kind: fullmag_ir::EigenOperatorIR::Full2x2,
            include_demag: false,
        },
        count: 4,
        target: fullmag_ir::EigenTargetIR::Lowest,
        equilibrium: fullmag_ir::EquilibriumSourceIR::Provided,
        k_sampling: None,
        bias_field_sweep: None,
        normalization: fullmag_ir::EigenNormalizationIR::UnitL2,
        damping_policy: fullmag_ir::EigenDampingPolicyIR::Ignore,
        spin_wave_bc: fullmag_ir::SpinWaveBoundaryConditionIR::default(),
        magnetostatic_bc: fullmag_ir::MagnetostaticBoundaryConditionIR::Open,
        sampling: fullmag_ir::SamplingIR {
            table_autosave: None,
            stage_autosave: None,
            outputs: vec![fullmag_ir::OutputIR::EigenSpectrum {
                quantity: "eigenfrequency".to_string(),
                scope: None,
                fourier_projection: None,
            }],
        },
        mode_tracking: None,
        include_mechanics: false,
        equilibrium_mechanics: None,
        mechanical_damping_policy: None,
    };

    let fullmag_ir::BackendPlanIR::Fem(relax_plan) =
        plan(&relax_ir).expect("heterogeneous FEM relax plan").backend_plan
    else {
        panic!("expected Fem plan");
    };
    let fullmag_ir::BackendPlanIR::FemEigen(eigen_plan) =
        plan(&eigen_ir).expect("heterogeneous FEM eigen plan").backend_plan
    else {
        panic!("expected FemEigen plan");
    };

    assert!(eigen_plan.material.ms_field.is_some());
    assert!(eigen_plan.material.a_field.is_some());
    assert!(eigen_plan.material.alpha_field.is_some());
    assert!(eigen_plan.material.dind_field.is_some());
    assert!(eigen_plan.material.dbulk_field.is_some());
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
    assert_eq!(eigen_plan.interfacial_dmi, relax_plan.interfacial_dmi);
    assert_eq!(eigen_plan.bulk_dmi, relax_plan.bulk_dmi);
    assert_eq!(
        eigen_plan.dmi_interface_normal,
        relax_plan.dmi_interface_normal
    );
}

#[test]
fn curvilinear_spherical_shell_surface_normal_resolves_radial_anisotropy_and_dmi_in_fdm() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.execution_precision = ExecutionPrecision::Double;
    ir.geometry.entries = vec![GeometryEntryIR::Difference {
        name: "shell".to_string(),
        base: Box::new(GeometryEntryIR::Sphere {
            name: "outer".to_string(),
            radius: 10e-9,
        }),
        tool: Box::new(GeometryEntryIR::Sphere {
            name: "inner".to_string(),
            radius: 6e-9,
        }),
    }];
    ir.regions[0].geometry = "shell".to_string();
    ir.backend_policy.discretization_hints = Some(DiscretizationHintsIR {
        fdm: Some(fullmag_ir::FdmHintsIR {
            cell: [2e-9, 2e-9, 2e-9],
            default_cell: None,
            per_magnet: None,
            demag: None,
            boundary_correction: Some("volume".to_string()),
            boundary_phi_floor: Some(0.05),
            boundary_delta_min: None,
            projection_policy: None,
        }),
        fem: None,
        hybrid: None,
    });
    ir.materials[0].uniaxial_anisotropy = Some(4.5e5);
    ir.material_parameter_fields.push(MaterialParameterAssignmentIR {
        assignment_id: "shell:object:anisotropy_axis".to_string(),
        owner_object: ir.magnets[0].name.clone(),
        region_id: None,
        parameter: MaterialParameterNameIR::AnisotropyAxis,
        value: MaterialParameterFieldIR::SurfaceNormal {
            polarity: SurfaceNormalPolarityIR::Outward,
            source: SurfaceNormalSourceIR::AnalyticSdf,
            unit: None,
        },
        priority: 0,
        conflict_policy: RegionConflictPolicyIR::Error,
    });
    ir.energy_terms.push(EnergyTermIR::InterfacialDmi {
        d: 1.5e-3,
        interface_normal: None,
        interface_normal_field: Some(MaterialParameterFieldIR::SurfaceNormal {
            polarity: SurfaceNormalPolarityIR::Outward,
            source: SurfaceNormalSourceIR::Auto,
            unit: None,
        }),
    });

    let planned = plan(&ir).expect("hollow spherical shell with surface_normal PMA+iDMI must plan");
    let BackendPlanIR::Fdm(fdm) = planned.backend_plan else {
        panic!("expected FDM plan");
    };
    let mask = fdm.active_mask.as_ref().expect("shell must have active_mask");
    let anis = fdm
        .material
        .anisotropy_axis_field
        .as_ref()
        .expect("shell must resolve anisotropy_axis_field");
    let dmi = fdm
        .material
        .dmi_vector_field
        .as_ref()
        .expect("shell must resolve dmi_vector_field");
    let bg = fdm
        .boundary_geometry
        .as_ref()
        .expect("spherical shell must resolve cut-cell boundary_geometry");

    let [nx, ny, nz] = [
        fdm.grid.cells[0] as usize,
        fdm.grid.cells[1] as usize,
        fdm.grid.cells[2] as usize,
    ];
    let mut checked_active = 0usize;
    for iz in 0..nz {
        for iy in 0..ny {
            for ix in 0..nx {
                let idx = ix + nx * (iy + ny * iz);
                if !mask[idx] {
                    assert_eq!(bg.face_link_xp[idx], 0.0);
                    assert_eq!(bg.face_link_xm[idx], 0.0);
                    continue;
                }
                checked_active += 1;
                let x = fdm.origin_m[0] + (ix as f64 + 0.5) * fdm.cell_size[0];
                let y = fdm.origin_m[1] + (iy as f64 + 0.5) * fdm.cell_size[1];
                let z = fdm.origin_m[2] + (iz as f64 + 0.5) * fdm.cell_size[2];
                let r = (x * x + y * y + z * z).sqrt();
                let expected = [x / r, y / r, z / r];
                for c in 0..3 {
                    assert!(
                        (anis[idx][c] - expected[c]).abs() < 1e-12,
                        "radial PMA mismatch at cell ({ix},{iy},{iz})"
                    );
                    assert!(
                        (dmi[idx][c] - 1.5e-3 * expected[c]).abs() < 1e-12,
                        "radial iDMI vector mismatch at cell ({ix},{iy},{iz})"
                    );
                }
            }
        }
    }
    assert!(checked_active > 0, "shell must contain active cells");
}

#[test]
fn curvilinear_solid_sphere_surface_normal_fails_closed_at_origin() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.geometry.entries = vec![GeometryEntryIR::Sphere {
        name: "ball".to_string(),
        radius: 5e-9,
    }];
    ir.regions[0].geometry = "ball".to_string();
    // Odd cell count (5x5x5) places the center cell directly at (0, 0, 0).
    ir.backend_policy.discretization_hints = Some(DiscretizationHintsIR {
        fdm: Some(fullmag_ir::FdmHintsIR {
            cell: [2e-9, 2e-9, 2e-9],
            default_cell: None,
            per_magnet: None,
            demag: None,
            boundary_correction: None,
            boundary_phi_floor: None,
            boundary_delta_min: None,
            projection_policy: None,
        }),
        fem: None,
        hybrid: None,
    });
    ir.material_parameter_fields.push(MaterialParameterAssignmentIR {
        assignment_id: "ball:object:anisotropy_axis".to_string(),
        owner_object: ir.magnets[0].name.clone(),
        region_id: None,
        parameter: MaterialParameterNameIR::AnisotropyAxis,
        value: MaterialParameterFieldIR::SurfaceNormal {
            polarity: SurfaceNormalPolarityIR::Outward,
            source: SurfaceNormalSourceIR::AnalyticSdf,
            unit: None,
        },
        priority: 0,
        conflict_policy: RegionConflictPolicyIR::Error,
    });

    let err = plan(&ir).expect_err("solid sphere containing origin must fail closed");
    assert!(
        err.reasons
            .iter()
            .any(|reason| reason.contains("degenerate_normal_field")),
        "expected degenerate_normal_field, got {:?}",
        err.reasons
    );
}

#[test]
fn curvilinear_vector_function_resolves_in_fdm_and_fem() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.execution_precision = ExecutionPrecision::Double;
    ir.materials[0].uniaxial_anisotropy = Some(1.0e5);
    ir.material_parameter_fields.push(MaterialParameterAssignmentIR {
        assignment_id: "vf:axis".to_string(),
        owner_object: ir.magnets[0].name.clone(),
        region_id: None,
        parameter: MaterialParameterNameIR::AnisotropyAxis,
        value: MaterialParameterFieldIR::VectorFunction {
            function: FunctionIR {
                expression_version: "field_expr.v1".to_string(),
                name: None,
                parameters: vec![],
                locals: vec![],
                outputs: vec!["1.0".to_string(), "0.0".to_string(), "1.0".to_string()],
            },
            frame: RegionFrameIR::Object,
            unit: None,
        },
        priority: 0,
        conflict_policy: RegionConflictPolicyIR::Error,
    });
    let planned = plan(&ir).expect("vector_function AnisotropyAxis must plan");
    let BackendPlanIR::Fdm(fdm) = planned.backend_plan else {
        panic!("expected FDM plan");
    };
    let anis = fdm
        .material
        .anisotropy_axis_field
        .as_ref()
        .expect("tilted constant vector_function must populate anisotropy_axis_field");
    let inv_s2 = std::f64::consts::FRAC_1_SQRT_2;
    assert!((anis[0][0] - inv_s2).abs() < 1e-12);
    assert!(anis[0][1].abs() < 1e-12);
    assert!((anis[0][2] - inv_s2).abs() < 1e-12);
}

#[test]
fn boundary_geometry_periodic_wraps_seam_apertures() {
    let sdf = |_x: f64, _y: f64, z: f64| (z - 10.0e-9).abs() - 5.0e-9;
    let bg_open = crate::boundary_geometry::compute_boundary_geometry_periodic(
        &sdf,
        4,
        4,
        4,
        5.0e-9,
        5.0e-9,
        5.0e-9,
        false,
        [false, false, false],
    );
    let bg_pbc_y = crate::boundary_geometry::compute_boundary_geometry_periodic(
        &sdf,
        4,
        4,
        4,
        5.0e-9,
        5.0e-9,
        5.0e-9,
        false,
        [false, true, false],
    );
    let idx_y0 = 1 + 4 * (0 + 4 * 2);
    let idx_ymax = 1 + 4 * (3 + 4 * 2);
    assert_eq!(bg_open.face_link_ym[idx_y0], 0.0);
    assert_eq!(bg_open.face_link_yp[idx_ymax], 0.0);
    assert!(bg_pbc_y.face_link_ym[idx_y0] > 0.0);
    assert_eq!(bg_pbc_y.face_link_ym[idx_y0], bg_pbc_y.face_link_yp[idx_ymax]);
}

#[test]
fn dind_function_field_resolves_in_fem_and_fdm_fp64() {
    let make_problem = |backend: BackendTarget| {
        let mut ir = ProblemIR::bootstrap_example();
        ir.backend_policy.requested_backend = backend;
        ir.backend_policy.execution_precision = ExecutionPrecision::Double;
        if backend == BackendTarget::Fem {
            attach_unit_fem_domain_mesh(&mut ir);
        }
        ir.energy_terms.push(fullmag_ir::EnergyTermIR::InterfacialDmi {
            d: 3.0e-4,
            interface_normal: Some([0.0, 0.0, 1.0]),
            interface_normal_field: None,
        });
        ir.material_parameter_fields.push(MaterialParameterAssignmentIR {
            assignment_id: "fn:dind".to_string(),
            owner_object: ir.magnets[0].name.clone(),
            region_id: None,
            parameter: MaterialParameterNameIR::Dind,
            value: MaterialParameterFieldIR::Function {
                function: FunctionIR {
                    expression_version: "field_expr.v1".to_string(),
                    name: None,
                    parameters: vec![],
                    locals: vec![],
                    outputs: vec!["3.0e-4 * (1.0 + x / 1.0e-6)".to_string()],
                },
                frame: RegionFrameIR::Object,
                unit: Some("J/m^2".to_string()),
            },
            priority: 0,
            conflict_policy: RegionConflictPolicyIR::Error,
        });
        ir
    };

    let fem_exec = plan(&make_problem(BackendTarget::Fem)).expect("FEM spatial Dind must plan");
    let BackendPlanIR::Fem(fem) = fem_exec.backend_plan else {
        panic!("expected FEM plan");
    };
    assert!(fem.dind_field.as_ref().is_some_and(|v| !v.is_empty()));

    let mut fdm_ir = make_problem(BackendTarget::Fdm);
    fdm_ir.material_parameter_fields.push(MaterialParameterAssignmentIR {
        assignment_id: "fn:aex".to_string(),
        owner_object: fdm_ir.magnets[0].name.clone(),
        region_id: None,
        parameter: MaterialParameterNameIR::Aex,
        value: MaterialParameterFieldIR::Function {
            function: FunctionIR {
                expression_version: "field_expr.v1".to_string(),
                name: None,
                parameters: vec![],
                locals: vec![],
                outputs: vec!["1.3e-11 * (1.0 + 0.1 * x / 1.0e-6)".to_string()],
            },
            frame: RegionFrameIR::Object,
            unit: Some("J/m".to_string()),
        },
        priority: 0,
        conflict_policy: RegionConflictPolicyIR::Error,
    });
    fdm_ir.problem_meta.runtime_metadata.insert(
        "runtime_selection".into(),
        serde_json::json!({"device": "cuda"}),
    );
    let fdm_exec = plan(&fdm_ir).expect("FDM CUDA FP64 spatial Dind + variable Aex must plan");
    let BackendPlanIR::Fdm(fdm) = fdm_exec.backend_plan else {
        panic!("expected FDM plan");
    };
    let dvec = fdm
        .material
        .dmi_vector_field
        .as_ref()
        .expect("FDM must pack spatial Dind into dmi_vector_field");
    assert!(dvec.iter().any(|v| (v[2] - dvec[0][2]).abs() > 1e-9));
    assert_eq!(fdm.cuda_heterogeneous_material_error(), None);

    let mut fdm_fp32 = fdm_ir;
    fdm_fp32.backend_policy.execution_precision = ExecutionPrecision::Single;
    assert!(plan(&fdm_fp32).is_err(), "FP32 spatial Dind must fail closed");
}

#[test]
fn vdw_anisotropic_exchange_a_perp_and_fdm_monotonicity_diagnostic() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.execution_precision = ExecutionPrecision::Double;
    ir.materials[0].exchange_stiffness = 2.0e-12;
    ir.materials[0].exchange_stiffness_perp = Some(2.0e-13);
    ir.materials[0].anisotropy_axis = Some([1.0, 0.0, 1.0]);
    let planned = plan(&ir).expect("FDM FP64 vdW A_perp must plan");
    let BackendPlanIR::Fdm(fdm) = planned.backend_plan else {
        panic!("expected FDM plan");
    };
    assert_eq!(fdm.material.exchange_stiffness_perp, Some(2.0e-13));
    let mono = fdm
        .vdw_exchange_monotonicity
        .expect("FDM vdW plan must record monotonicity diagnostic");
    assert!(mono.min_axial_margin.is_finite());
}

#[test]
fn strain_thermodynamic_law_callen_callen_and_zero_ms_mask() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.execution_precision = ExecutionPrecision::Double;
    ir.materials[0].curie_temperature = Some(61.0);
    ir.thermodynamics = Some(fullmag_ir::ThermodynamicsIR {
        scaling: Some(fullmag_ir::StrainThermodynamicLawIR {
            tc0_k: 61.0,
            nu_a: 1.8,
            nu_k: 3.0,
            nu_d: 1.8,
            kuzmin_s: 1.6,
            kuzmin_beta: 0.36,
            temperature_k: Some(75.0),
            allow_zero_ms: true,
            chi_pm_curie_constant_k: 0.0,
        }),
        allow_zero_ms: true,
    });
    ir.material_parameter_fields.push(MaterialParameterAssignmentIR {
        assignment_id: "fn:tc".to_string(),
        owner_object: ir.magnets[0].name.clone(),
        region_id: None,
        parameter: MaterialParameterNameIR::Tc,
        value: MaterialParameterFieldIR::Function {
            function: FunctionIR {
                expression_version: "field_expr.v1".to_string(),
                name: None,
                parameters: vec![],
                locals: vec![],
                outputs: vec!["61.0 + 200.0 * exp(-(x*x)/(2.0*(5.0e-8)*(5.0e-8)))".to_string()],
            },
            frame: RegionFrameIR::Object,
            unit: Some("K".to_string()),
        },
        priority: 0,
        conflict_policy: RegionConflictPolicyIR::Error,
    });
    let planned = plan(&ir).expect("Callen-Callen scaling with PM zero-Ms mask must plan");
    let BackendPlanIR::Fdm(fdm) = planned.backend_plan else {
        panic!("expected FDM plan");
    };
    assert!(fdm.allow_zero_ms);
    let ms = fdm.material.ms_field.as_ref().expect("rescaled ms_field");
    assert!(ms.iter().any(|&v| v > 0.0), "crest must remain ferromagnetic");
    assert!(ms.iter().all(|&v| v >= 0.0 && v.is_finite()));
}

#[test]
fn llb_dynamics_plans_fp64_and_rejects_fp32() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.execution_precision = ExecutionPrecision::Double;
    ir.materials[0].curie_temperature = Some(61.0);
    let sampling = ir.study.sampling().clone();
    ir.study = StudyIR::TimeEvolution {
        dynamics: DynamicsIR::Llb {
            gyromagnetic_ratio: 2.211e5,
            integrator: "heun".to_string(),
            fixed_timestep: Some(2.0e-14),
            adaptive_timestep: None,
            field_refresh: None,
            temperature_k: 100.0,
            spin_s: 1.5,
            lambda_damp: 0.02,
            mu_at: None,
            stochastic: false,
            thermal_seed: None,
            m_reg: 1.0e-12,
        },
        sampling,
        mechanics: None,
    };
    let planned = plan(&ir).expect("FP64 LLB must plan");
    let BackendPlanIR::Fdm(fdm) = planned.backend_plan else {
        panic!("expected FDM plan");
    };
    let llb = fdm.llb.as_ref().expect("resolved LLB plan");
    assert_eq!(llb.temperature_k, 100.0);
    assert_eq!(llb.spin_s, 1.5);
    assert_eq!(fdm.projection_policy, Some(fullmag_ir::FdmProjectionPolicyIR::Unprojected));
    assert!(fdm.allow_zero_ms);

    ir.backend_policy.execution_precision = ExecutionPrecision::Single;
    assert!(plan(&ir).is_err(), "FP32 LLB must fail closed");
}

#[test]
fn dipolar_tip_field_lowers_to_periodic_mask_field_bases() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.execution_precision = ExecutionPrecision::Double;
    ir.energy_terms.push(fullmag_ir::EnergyTermIR::DipolarTipField {
        id: Some("mfm_tip".to_string()),
        position_m: [0.0, 0.0, 50.0e-9],
        moment_am2: [0.0, 0.0, 1.0e-16],
        monopole_am: 0.0,
    });
    let planned = plan(&ir).expect("DipolarTipField must plan in FDM");
    let BackendPlanIR::Fdm(fdm) = planned.backend_plan else {
        panic!("expected FDM plan");
    };
    let tip = fdm
        .mask_field_term_bases
        .iter()
        .find(|b| b.drive_id == "mfm_tip")
        .expect("DipolarTipField must lower into mask_field_term_bases");
    assert_eq!(tip.field_xyz.len(), fdm.initial_magnetization.len());
    assert!(tip.field_xyz.iter().any(|h| h[2].abs() > 0.0));
}

#[test]
fn dipolar_tip_field_periodic_seam_is_symmetric_and_canonicalized() {
    let period_y = 80.0e-9;
    let mut ir = ProblemIR::bootstrap_example();
    ir.energy_terms.push(fullmag_ir::EnergyTermIR::DipolarTipField {
        id: Some("mfm_tip_centered".to_string()),
        position_m: [0.0, 0.0, 92.5e-9],
        moment_am2: [0.0, 0.0, -2.5e-16],
        monopole_am: 0.0,
    });
    ir.energy_terms.push(fullmag_ir::EnergyTermIR::DipolarTipField {
        id: Some("mfm_tip_shifted".to_string()),
        position_m: [15.0e-9, 17.0e-9, 92.5e-9],
        moment_am2: [0.0, 0.0, 2.5e-16],
        monopole_am: 1.0e-9,
    });
    ir.energy_terms.push(fullmag_ir::EnergyTermIR::DipolarTipField {
        id: Some("mfm_tip_on_seam".to_string()),
        position_m: [0.0, -0.5 * period_y, 92.5e-9],
        moment_am2: [0.0, 0.0, -2.5e-16],
        monopole_am: 0.0,
    });

    // Exact periodic seam pairs (y_b = y_a + period_y, using a dyadic offset so binary float
    // representation of +/-0.5*period_y +/- eps is exact on both sides of the rem_euclid wrap)
    // plus one vacuum airbox node sitting directly on the tip position.
    let eps = period_y * 2.0_f64.powi(-20);
    let points = vec![
        [10.0e-9, -0.5 * period_y, 50.0e-9],       // 0: y- seam
        [10.0e-9, 0.5 * period_y, 50.0e-9],        // 1: y+ seam (exact)
        [-25.0e-9, -0.5 * period_y + eps, 42.0e-9], // 2: +eps side of wrap
        [-25.0e-9, 0.5 * period_y + eps, 42.0e-9],  // 3: periodic image (+period_y)
        [-25.0e-9, -0.5 * period_y - eps, 42.0e-9], // 4: -eps side of wrap
        [-25.0e-9, 0.5 * period_y - eps, 42.0e-9],  // 5: periodic image (+period_y)
        [0.0, 0.0, 92.5e-9],                       // 6: inactive airbox node coinciding with tip
    ];
    let active_mask = [true, true, true, true, true, true, false];

    // Layer 1: smooth C^2 tapered periodic sum agrees to < 1e-12 even without canonicalization.
    let raw_bases = crate::material::resolve_dipolar_tip_field_bases(
        &ir,
        &points,
        Some(&active_mask),
        [None, Some(period_y), None],
        &[],
    )
    .expect("periodic dipolar tip field resolution must succeed");
    assert_eq!(raw_bases.len(), 3);
    for basis in &raw_bases {
        assert_eq!(basis.field_xyz[6], [0.0, 0.0, 0.0]);
        for (a, b) in [(0usize, 1usize), (2usize, 3usize), (4usize, 5usize)] {
            for c in 0..3 {
                let lhs = basis.field_xyz[a][c];
                let rhs = basis.field_xyz[b][c];
                let tol = 1.0e-12 * lhs.abs().max(rhs.abs()).max(1.0);
                assert!(
                    (lhs - rhs).abs() <= tol,
                    "drive '{}' pair ({a},{b}) component {c} mismatch: lhs={lhs:e}, rhs={rhs:e}",
                    basis.drive_id
                );
            }
        }
    }
    // Centered tip at y=0 must produce symmetric zero Hy on the y = +/- L_y/2 seam.
    let centered = &raw_bases[0];
    assert!(
        centered.field_xyz[0][1].abs() <= 1.0e-12 * centered.field_xyz[0][2].abs().max(1.0),
        "centered tip Hy on half-period seam must vanish by symmetry, got {:e}",
        centered.field_xyz[0][1]
    );

    // Layer 2: Gmsh OCC mesh coordinate jitter (1e-11 m) is canonicalized to bitwise equality.
    let jittered_points = vec![
        [10.0e-9, -0.5 * period_y, 50.0e-9],
        [10.0e-9 + 1.0e-11, 0.5 * period_y - 1.0e-11, 50.0e-9 + 1.0e-11],
    ];
    let pairs = vec![fullmag_ir::MeshPeriodicNodePairIR {
        pair_id: "y_faces".to_string(),
        node_a: 0,
        node_b: 1,
    }];
    let canonical_bases = crate::material::resolve_dipolar_tip_field_bases(
        &ir,
        &jittered_points,
        None,
        [None, Some(period_y), None],
        &pairs,
    )
    .expect("canonicalized periodic dipolar tip field must succeed");
    for basis in &canonical_bases {
        assert_eq!(
            basis.field_xyz[0], basis.field_xyz[1],
            "canonicalized periodic pair for '{}' must be bitwise identical",
            basis.drive_id
        );
    }
}
