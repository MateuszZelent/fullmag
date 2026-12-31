use fullmag_ir::{
    BackendPlanIR, BackendTarget, CommonPlanMeta, DiscretizationHintsIR, DomainFrameIR,
    EnergyTermIR, ExchangeBoundaryCondition, ExecutionPlanIR, ExecutionPrecision,
    FemEigenBiasFieldSamplePlanIR, FemEigenDispersionValidationIR, FemEigenEngineIR,
    FemEigenExecutionResolutionIR, FemEigenK0KittelValidationIR, FemEigenPlanIR,
    FemEigenSolverPolicyIR, FemFrequencyDomainEquilibriumProvenanceIR, FemFrequencyResponsePlanIR,
    FemMagnetoelasticPlanIR, FemMechanicalModeIR, FemMechanicalPlanIR, FemPlanIR, GeometryEntryIR,
    MagnetostrictionLawIR, MechanicalLoadIR, OutputPlanIR, ProblemIR, ProvenancePlanIR, SeedPolicy,
    ThermalSeedConfig, TimeDependenceIR, IR_VERSION,
};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) mod p2;

use crate::antenna_zeeman::{has_prescribed_zeeman_mask_source, resolve_prescribed_zeeman_masks};
use crate::current_transport::{
    has_mqs_antenna_field_source, resolve_current_transports, CurrentTransportExecutableLane,
};
use crate::error::PlanError;
use crate::mesh::{
    build_air_box_config, build_mesh_parts_from_segments, compatible_fem_material,
    geometry_object_translation, geometry_texture_target_bounds_in_object_space,
    initial_vectors_for_magnet, load_mesh_from_source,
    merge_fem_meshes, mesh_bounds, mesh_has_air_elements_for_report, object_space_sample_points,
    reject_unsupported_mixed_topology, resolve_fem_domain_mesh_asset, resolve_object_region_marker,
    resolved_domain_mesh_mode_for_report, study_universe_planner_note, MagnetPlanningEntry,
    AIR_OBJECT_SEGMENT_ID,
};
use crate::oersted::{resolve_fem_oersted_term, ResolvedOerstedTerm};
use crate::spin_torque::{
    resolve_legacy_spin_torque, resolve_sot_fields, LegacySpinTorqueFields,
    SpinTorqueExecutableLane,
};
use crate::spin_transport::resolve_fem_charge_only_transport;
use crate::util::{
    mesh_workflow_metadata, problem_domain_frame, runtime_device_request, runtime_requests_cuda,
    shared_domain_mesh_requested, MU0,
};
use crate::validate::{
    planned_study_controls, validate_eigen_outputs,
    validate_frequency_response_outputs,
};

#[derive(Debug)]
struct ResolvedFemTextureRegion<'a> {
    region: &'a fullmag_ir::ObjectRegionIR,
    entry_index: usize,
    predicate: crate::GeometryPredicate,
}

#[derive(Debug)]
struct ResolvedFemRegionTextureOwnership<'a> {
    owner_masks: Vec<Vec<bool>>,
    resolved_regions: Vec<ResolvedFemTextureRegion<'a>>,
    ownership: crate::region_textures::RegionTextureOwnership,
}

fn magnet_entry_index_for_reference(
    problem: &ProblemIR,
    entries: &[MagnetPlanningEntry],
    reference: &str,
    reference_kind: &str,
) -> Result<Option<usize>, PlanError> {
    let mut canonical_names = BTreeSet::new();
    if let Some(duplicate) = entries
        .iter()
        .find(|entry| !canonical_names.insert(entry.magnet_name.as_str()))
    {
        return Err(PlanError {
            reasons: vec![format!(
                "{reference_kind} '{reference}' cannot resolve duplicate canonical FEM magnet label '{}'",
                duplicate.magnet_name
            )],
        });
    }
    let matches = entries
        .iter()
        .enumerate()
        .filter_map(|(index, entry)| {
            let stable_id = problem
                .magnets
                .iter()
                .find(|magnet| magnet.name == entry.magnet_name)
                .and_then(|magnet| magnet.object_id.as_deref());
            let exact = stable_id == Some(reference)
                || entry.magnet_name == reference
                || entry.geometry_name == reference;
            // `_geom` normalization is a compatibility alias for authored
            // names; stable object IDs remain exact and are never suffix-folded.
            let compatible_alias = plan_object_ids_match(&entry.magnet_name, reference)
                || plan_object_ids_match(&entry.geometry_name, reference);
            (exact || compatible_alias).then_some(index)
        })
        .collect::<Vec<_>>();
    match matches.as_slice() {
        [] => Ok(None),
        [index] => Ok(Some(*index)),
        _ => Err(PlanError {
            reasons: vec![format!(
                "{reference_kind} '{reference}' is ambiguous across FEM magnets [{}]",
                matches
                    .iter()
                    .map(|index| entries[*index].magnet_name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )],
        }),
    }
}

fn magnet_entry_index_for_region_owner(
    problem: &ProblemIR,
    entries: &[MagnetPlanningEntry],
    owner_object: &str,
) -> Result<Option<usize>, PlanError> {
    magnet_entry_index_for_reference(problem, entries, owner_object, "object region owner")
}

fn fem_owner_node_mask(
    mesh: &fullmag_ir::MeshIR,
    mesh_parts: &[fullmag_ir::FemMeshPartIR],
    object_segments: &[fullmag_ir::FemObjectSegmentIR],
    entry: &MagnetPlanningEntry,
) -> Result<Vec<bool>, PlanError> {
    let matching_segments = object_segments
        .iter()
        .filter(|segment| segment_matches_magnet_entry(segment, entry))
        .collect::<Vec<_>>();
    if matching_segments.is_empty() {
        return Err(PlanError {
            reasons: vec![format!(
                "FEM region texture owner '{}' has no resolved object segment for geometry '{}'",
                entry.magnet_name, entry.geometry_name
            )],
        });
    }

    let mut mask = vec![false; mesh.nodes.len()];
    for segment in matching_segments {
        for node_index in domain_initial_node_indices(mesh, mesh_parts, segment)? {
            mask[node_index] = true;
        }
    }
    if !mask.iter().any(|selected| *selected) {
        return Err(PlanError {
            reasons: vec![format!(
                "FEM region texture owner '{}' resolves no magnetic nodes",
                entry.magnet_name
            )],
        });
    }
    Ok(mask)
}

fn resolve_fem_region_texture_ownership<'a>(
    problem: &'a ProblemIR,
    mesh: &fullmag_ir::MeshIR,
    magnet_entries: &[MagnetPlanningEntry],
    owner_masks: Vec<Vec<bool>>,
) -> Result<ResolvedFemRegionTextureOwnership<'a>, PlanError> {
    let mut resolved_regions = Vec::new();
    for region in problem
        .object_regions
        .iter()
        .filter(|region| region.enabled)
    {
        let Some(entry_index) =
            magnet_entry_index_for_region_owner(problem, magnet_entries, &region.owner_object)?
        else {
            if region.texture_override.is_some() {
                return Err(PlanError {
                    reasons: vec![format!(
                        "object_region '{}' has texture_override but owner '{}' is not a resolved magnetic FEM object",
                        region.region_id, region.owner_object
                    )],
                });
            }
            continue;
        };
        let predicate = crate::GeometryPredicate::from_object_region(
            region,
            crate::AffineTransform3 {
                translation_m: magnet_entries[entry_index].object_translation,
                ..crate::AffineTransform3::identity()
            },
            crate::BoundaryMembership::inclusive(),
        )
        .map_err(|error| PlanError {
            reasons: vec![format!(
                "object_region '{}' texture predicate is invalid: {error}",
                region.region_id
            )],
        })?;
        resolved_regions.push(ResolvedFemTextureRegion {
            region,
            entry_index,
            predicate,
        });
    }

    let candidates = resolved_regions
        .iter()
        .map(|resolved| crate::region_textures::RegionTextureCandidate {
            region_id: &resolved.region.region_id,
            priority: resolved.region.priority,
            owner_mask: &owner_masks[resolved.entry_index],
            predicate: &resolved.predicate,
        })
        .collect::<Vec<_>>();
    let ownership =
        crate::region_textures::resolve_region_texture_ownership(&mesh.nodes, &candidates)
            .map_err(|reason| PlanError {
                reasons: vec![reason],
            })?;

    Ok(ResolvedFemRegionTextureOwnership {
        owner_masks,
        resolved_regions,
        ownership,
    })
}

fn fem_magnet_planning_entries(problem: &ProblemIR) -> Result<Vec<MagnetPlanningEntry>, PlanError> {
    let geometry_by_name: BTreeMap<&str, &GeometryEntryIR> = problem
        .geometry
        .entries
        .iter()
        .map(|entry| (entry.name(), entry))
        .collect();
    let region_to_geometry: BTreeMap<&str, &str> = problem
        .regions
        .iter()
        .map(|region| (region.name.as_str(), region.geometry.as_str()))
        .collect();

    problem
        .magnets
        .iter()
        .map(|magnet| {
            let geometry_name = region_to_geometry
                .get(magnet.region.as_str())
                .copied()
                .ok_or_else(|| PlanError {
                    reasons: vec![format!(
                        "magnet '{}' references region '{}' with no geometry binding",
                        magnet.name, magnet.region
                    )],
                })?;
            let geometry_entry = geometry_by_name
                .get(geometry_name)
                .copied()
                .ok_or_else(|| PlanError {
                    reasons: vec![format!(
                        "magnet '{}' references geometry '{}' which is missing from geometry.entries",
                        magnet.name, geometry_name
                    )],
                })?;
            let texture_target_bounds =
                geometry_texture_target_bounds_in_object_space(geometry_entry);
            Ok(MagnetPlanningEntry {
                magnet_name: magnet.name.clone(),
                geometry_name: geometry_name.to_string(),
                object_translation: geometry_object_translation(geometry_entry),
                texture_region_center_object: texture_target_bounds.map(|(center, _)| center),
                texture_target_bounds_extent: texture_target_bounds.map(|(_, extent)| extent),
                initial_magnetization: magnet.initial_magnetization.clone(),
            })
        })
        .collect()
}

fn fem_magnet_entry_index_for_object_id(
    problem: &ProblemIR,
    object_id: &str,
) -> Result<usize, PlanError> {
    let matches = problem
        .magnets
        .iter()
        .enumerate()
        .filter_map(|(index, magnet)| {
            // Legacy IRs without a stable object_id use the magnet name as the
            // planner's canonical object identity.
            let actual_id = magnet.object_id.as_deref().unwrap_or(magnet.name.as_str());
            (actual_id == object_id).then_some(index)
        })
        .collect::<Vec<_>>();
    match matches.as_slice() {
        [index] => Ok(*index),
        [] => Err(PlanError {
            reasons: vec![format!(
                "FEM magnetization overlay object_id '{object_id}' is not a resolved magnetic object"
            )],
        }),
        _ => Err(PlanError {
            reasons: vec![format!(
                "FEM magnetization overlay object_id '{object_id}' is ambiguous across magnetic objects"
            )],
        }),
    }
}

/// Resolve the FEM true-DOF support affected by authored magnetization scopes.
///
/// Object scopes select the planner's magnetic node mask. Region scopes select
/// only nodes won by that region under the same ownership and priority resolver
/// used by FEM texture sampling. The returned mask has one entry per final mesh
/// node.
pub(crate) fn fem_study_magnetization_overlay_mask(
    problem: &ProblemIR,
    plan: &fullmag_ir::FemPlanIR,
    scopes: &[fullmag_ir::RegionRefIR],
) -> Result<Vec<bool>, PlanError> {
    let node_count = plan.mesh.nodes.len();
    if plan.initial_magnetization.len() != node_count {
        return Err(PlanError {
            reasons: vec![format!(
                "FEM magnetization overlay plan has {} initial vectors but {} final mesh nodes",
                plan.initial_magnetization.len(),
                node_count
            )],
        });
    }
    let mut selected = vec![false; node_count];
    if scopes.is_empty() {
        return Ok(selected);
    }

    let magnet_entries = fem_magnet_planning_entries(problem)?;
    let mut active_regions = Vec::new();
    for scope in scopes {
        let entry_index = fem_magnet_entry_index_for_object_id(problem, &scope.object_id)?;
        if entry_index >= magnet_entries.len() {
            return Err(PlanError {
                reasons: vec![format!(
                    "FEM magnetization overlay object_id '{}' has no matching planner entry",
                    scope.object_id
                )],
            });
        }
        let Some(region_id) = scope.region_id.as_deref() else {
            let owner_mask = fem_owner_node_mask(
                &plan.mesh,
                &plan.mesh_parts,
                &plan.object_segments,
                &magnet_entries[entry_index],
            )?;
            for (selected, owner) in selected.iter_mut().zip(&owner_mask) {
                *selected |= *owner;
            }
            continue;
        };

        let regions = problem
            .object_regions
            .iter()
            .filter(|region| region.region_id == region_id)
            .collect::<Vec<_>>();
        if regions.is_empty() {
            return Err(PlanError {
                reasons: vec![format!(
                    "FEM magnetization overlay region_id '{region_id}' is not present on object_id '{}'",
                    scope.object_id
                )],
            });
        }
        let mut matching_regions = Vec::new();
        for region in regions {
            if magnet_entry_index_for_region_owner(
                problem,
                &magnet_entries,
                &region.owner_object,
            )? == Some(entry_index)
            {
                matching_regions.push(region);
            }
        }
        let region = match matching_regions.as_slice() {
            [region] => *region,
            [] => {
                return Err(PlanError {
                    reasons: vec![format!(
                        "FEM magnetization overlay region_id '{region_id}' is not owned by object_id '{}'",
                        scope.object_id
                    )],
                });
            }
            _ => {
                return Err(PlanError {
                    reasons: vec![format!(
                        "FEM magnetization overlay region_id '{region_id}' is ambiguous for object_id '{}'",
                        scope.object_id
                    )],
                });
            }
        };
        if !region.enabled {
            continue;
        }
        active_regions.push((region, entry_index));
    }

    if active_regions.is_empty() {
        return Ok(selected);
    }
    let owner_masks = magnet_entries
        .iter()
        .map(|entry| {
            fem_owner_node_mask(
                &plan.mesh,
                &plan.mesh_parts,
                &plan.object_segments,
                entry,
            )
        })
        .collect::<Result<Vec<_>, _>>()?;
    let resolved = resolve_fem_region_texture_ownership(
        problem,
        &plan.mesh,
        &magnet_entries,
        owner_masks,
    )?;
    for (region, entry_index) in active_regions {
        let resolved_index = resolved
            .resolved_regions
            .iter()
            .position(|candidate| {
                candidate.entry_index == entry_index && std::ptr::eq(candidate.region, region)
            })
            .ok_or_else(|| PlanError {
                reasons: vec![format!(
                    "FEM magnetization overlay region_id '{}' has no resolved ownership candidate",
                    region.region_id
                )],
            })?;
        for (selected, winner) in selected.iter_mut().zip(&resolved.ownership.winners) {
            *selected |= *winner == Some(resolved_index);
        }
    }

    Ok(selected)
}

/// Apply object-region texture overrides to the final FEM nodal vector.
///
/// Region ownership is resolved on the final merged/shared-domain mesh. The
/// texture transform changes only the sampled analytic profile; it never changes
/// the owner mask. Therefore any translated or rotated profile is clipped at the
/// winning region boundary before it reaches the solver.
fn apply_fem_region_texture_overrides(
    problem: &ProblemIR,
    mesh: &fullmag_ir::MeshIR,
    mesh_parts: &[fullmag_ir::FemMeshPartIR],
    object_segments: &[fullmag_ir::FemObjectSegmentIR],
    magnet_entries: &[MagnetPlanningEntry],
    initial_magnetization: &mut [[f64; 3]],
) -> Result<(), PlanError> {
    if !problem
        .object_regions
        .iter()
        .any(|region| region.enabled && region.texture_override.is_some())
    {
        return Ok(());
    }
    if initial_magnetization.len() != mesh.nodes.len() {
        return Err(PlanError {
            reasons: vec![format!(
                "FEM region texture target has {} vectors but the final mesh has {} nodes",
                initial_magnetization.len(),
                mesh.nodes.len()
            )],
        });
    }

    let owner_masks = magnet_entries
        .iter()
        .map(|entry| fem_owner_node_mask(mesh, mesh_parts, object_segments, entry))
        .collect::<Result<Vec<_>, _>>()?;
    let object_points = magnet_entries
        .iter()
        .map(|entry| {
            object_space_sample_points(&mesh.nodes, entry.object_translation).map_err(|reason| {
                PlanError {
                    reasons: vec![format!(
                        "FEM region texture owner '{}': {reason}",
                        entry.magnet_name
                    )],
                }
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let resolved = resolve_fem_region_texture_ownership(
        problem,
        mesh,
        magnet_entries,
        owner_masks,
    )?;

    for (region_index, resolved_region) in resolved.resolved_regions.iter().enumerate() {
        let Some(texture_override) = resolved_region.region.texture_override.as_ref() else {
            continue;
        };
        if resolved.ownership.matched_counts[region_index] == 0 {
            return Err(PlanError {
                reasons: vec![format!(
                    "object_region '{}' texture_override selects no magnetic FEM nodes",
                    resolved_region.region.region_id
                )],
            });
        }
        let selected = resolved
            .ownership
            .winners
            .iter()
            .map(|winner| *winner == Some(region_index))
            .collect::<Vec<_>>();
        if !selected.iter().any(|selected| *selected) {
            continue;
        }
        let points = mesh
            .nodes
            .iter()
            .zip(&object_points[resolved_region.entry_index])
            .zip(&resolved.owner_masks[resolved_region.entry_index])
            .map(
                |((world, object), owner)| crate::magnetization_textures::TextureSamplePoint {
                    position_world: *world,
                    position_object: *object,
                    position_region: None,
                    active: *owner,
                },
            )
            .collect::<Vec<_>>();
        let owner_entry = &magnet_entries[resolved_region.entry_index];
        let object_transform = crate::selection::geometry::AffineTransform3 {
            translation_m: owner_entry.object_translation,
            ..crate::selection::geometry::AffineTransform3::identity()
        };
        let object_bounds_local = problem
            .geometry
            .entries
            .iter()
            .find(|geom| geom.name() == owner_entry.geometry_name)
            .and_then(|geom| crate::selection::geometry::geometry_entry_bounds(geom).ok())
            .map(|(min_w, max_w)| {
                (
                    [
                        min_w[0] - owner_entry.object_translation[0],
                        min_w[1] - owner_entry.object_translation[1],
                        min_w[2] - owner_entry.object_translation[2],
                    ],
                    [
                        max_w[0] - owner_entry.object_translation[0],
                        max_w[1] - owner_entry.object_translation[1],
                        max_w[2] - owner_entry.object_translation[2],
                    ],
                )
            });
        let region_bounds_object = crate::selection::geometry::object_region_bounds_in_object_space(
            resolved_region.region,
            object_transform,
            object_bounds_local,
        )
        .ok();
        let values = crate::region_textures::sample_region_initial_on_mask_with_bounds(
            &format!(
                "object_region '{}' FEM texture_override",
                resolved_region.region.region_id
            ),
            &texture_override.initial_magnetization,
            &points,
            &selected,
            region_bounds_object,
        )
        .map_err(|reason| PlanError {
            reasons: vec![reason],
        })?;
        for (index, selected) in selected.iter().copied().enumerate() {
            if selected {
                initial_magnetization[index] = values[index];
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod fem_region_texture_tests {
    use std::collections::{BTreeMap, HashMap};

    use fullmag_ir::{
        FemCellMeshPartIR, FemCellTypeIR, FemConnectivityIR, FemFacetConnectivityIR,
        FemObjectSegmentIR, InitialMagnetizationIR, MeshIR, ObjectRegionIR, RegionFrameIR,
        RegionRealizationPolicyIR, RegionShapeIR, RegionTextureOverrideIR, TextureMappingIR,
        TextureTransform3DIR,
    };

    use super::*;

    fn region(
        region_id: &str,
        center_x: f64,
        initial_magnetization: InitialMagnetizationIR,
    ) -> ObjectRegionIR {
        ObjectRegionIR {
            region_id: region_id.to_string(),
            owner_object: "strip".to_string(),
            name: region_id.to_string(),
            shape: RegionShapeIR::Box {
                size: [0.5, 4.0, 4.0],
                center: [center_x, 0.0, 0.0],
            },
            frame: RegionFrameIR::Object,
            enabled: true,
            priority: 1,
            mesh_policy: None,
            material_overrides: Vec::new(),
            texture_override: Some(RegionTextureOverrideIR {
                initial_magnetization,
            }),
            realization_policy: RegionRealizationPolicyIR::Inherit,
            material_transition: None,
        }
    }

    fn overlay_plan(
        mesh: &MeshIR,
        mesh_parts: &[fullmag_ir::FemMeshPartIR],
        object_segments: &[FemObjectSegmentIR],
        vector_count: usize,
    ) -> fullmag_ir::FemPlanIR {
        let mut plan = fullmag_ir::FemPlanIR::default();
        plan.mesh = mesh.clone();
        plan.mesh_parts = mesh_parts.to_vec();
        plan.object_segments = object_segments.to_vec();
        plan.initial_magnetization = vec![[1.0, 0.0, 0.0]; vector_count];
        plan
    }

    #[test]
    fn fem_region_textures_are_independent_and_strictly_clipped() {
        let mesh = MeshIR {
            quadratic_geometry: None,
            mesh_name: "region-texture-test".to_string(),
            nodes: vec![
                [-1.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, 0.0, 1.0],
            ],
            cells: FemConnectivityIR {
                types: vec![FemCellTypeIR::Tet4],
                offsets: vec![0, 4],
                nodes: vec![0, 1, 2, 3],
                global_ordinals: vec![0],
                mesh_parts: vec![FemCellMeshPartIR::Magnetic],
            },
            element_markers: vec![1],
            facets: FemFacetConnectivityIR::empty(),
            boundary_markers: Vec::new(),
            periodic_boundary_pairs: Vec::new(),
            periodic_node_pairs: Vec::new(),
            per_domain_quality: HashMap::new(),
        };
        let segment = FemObjectSegmentIR {
            object_id: "strip".to_string(),
            geometry_id: Some("strip".to_string()),
            node_start: 0,
            node_count: 4,
            element_start: 0,
            element_count: 1,
            boundary_face_start: 0,
            boundary_face_count: 0,
        };
        let object_segments = vec![segment];
        let mesh_parts = build_mesh_parts_from_segments(
            &mesh,
            &object_segments,
            fullmag_ir::FemDomainMeshModeIR::MergedMagneticMesh,
        );
        let entries = vec![MagnetPlanningEntry {
            magnet_name: "strip".to_string(),
            geometry_name: "strip".to_string(),
            object_translation: [0.0; 3],
            texture_region_center_object: None,
            texture_target_bounds_extent: None,
            initial_magnetization: None,
        }];

        let mut problem = ProblemIR::bootstrap_example();
        problem.object_regions = vec![
            region(
                "strip:left",
                -1.0,
                InitialMagnetizationIR::PresetTexture {
                    preset_kind: "vortex".to_string(),
                    preset_params: BTreeMap::from([
                        ("core_radius".to_string(), serde_json::json!(0.25)),
                        ("core_polarity".to_string(), serde_json::json!(1)),
                        ("circulation".to_string(), serde_json::json!(1)),
                        ("plane".to_string(), serde_json::json!("xy")),
                    ]),
                    mapping: TextureMappingIR::default(),
                    texture_transform: TextureTransform3DIR {
                        translation: [-1.0, 0.0, 0.0],
                        ..TextureTransform3DIR::default()
                    },
                    preset_version: 2,
                },
            ),
            region(
                "strip:right",
                1.0,
                InitialMagnetizationIR::Uniform {
                    value: [0.0, 1.0, 0.0],
                },
            ),
        ];

        let mut initial = vec![[1.0, 0.0, 0.0]; mesh.nodes.len()];
        apply_fem_region_texture_overrides(
            &problem,
            &mesh,
            &mesh_parts,
            &object_segments,
            &entries,
            &mut initial,
        )
        .unwrap();

        assert!((initial[0][2] - 1.0).abs() < 1.0e-12);
        assert_eq!(initial[1], [0.0, 1.0, 0.0]);
        assert_eq!(initial[2], [1.0, 0.0, 0.0]);
        assert_eq!(initial[3], [1.0, 0.0, 0.0]);
    }

    #[test]
    fn fem_study_magnetization_scopes_use_exact_object_and_winning_region_masks() {
        let mesh = MeshIR {
            quadratic_geometry: None,
            mesh_name: "overlay-mask-test".to_string(),
            nodes: vec![
                [-1.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, 0.0, 1.0],
            ],
            cells: FemConnectivityIR {
                types: vec![FemCellTypeIR::Tet4],
                offsets: vec![0, 4],
                nodes: vec![0, 1, 2, 3],
                global_ordinals: vec![0],
                mesh_parts: vec![FemCellMeshPartIR::Magnetic],
            },
            element_markers: vec![1],
            facets: FemFacetConnectivityIR::empty(),
            boundary_markers: Vec::new(),
            periodic_boundary_pairs: Vec::new(),
            periodic_node_pairs: Vec::new(),
            per_domain_quality: HashMap::new(),
        };
        let object_segments = vec![FemObjectSegmentIR {
            object_id: "strip".to_string(),
            geometry_id: Some("strip".to_string()),
            node_start: 0,
            node_count: 4,
            element_start: 0,
            element_count: 1,
            boundary_face_start: 0,
            boundary_face_count: 0,
        }];
        let mesh_parts = build_mesh_parts_from_segments(
            &mesh,
            &object_segments,
            fullmag_ir::FemDomainMeshModeIR::MergedMagneticMesh,
        );
        let plan = overlay_plan(&mesh, &mesh_parts, &object_segments, mesh.nodes.len());
        let stable_object_id = "magnet-strip-stable-id";

        let mut problem = ProblemIR::bootstrap_example();
        problem.magnets[0].object_id = Some(stable_object_id.to_string());
        problem.object_regions = vec![
            region(
                "strip:left",
                -1.0,
                InitialMagnetizationIR::Uniform {
                    value: [0.0, 1.0, 0.0],
                },
            ),
            region(
                "strip:right",
                1.0,
                InitialMagnetizationIR::Uniform {
                    value: [0.0, 0.0, 1.0],
                },
            ),
        ];

        let object_scope = [fullmag_ir::RegionRefIR {
            object_id: stable_object_id.to_string(),
            region_id: None,
        }];
        let object_mask = fem_study_magnetization_overlay_mask(&problem, &plan, &object_scope)
            .expect("exact magnetic object scope should resolve");
        assert_eq!(object_mask, vec![true; mesh.nodes.len()]);

        let left_scope = [fullmag_ir::RegionRefIR {
            object_id: stable_object_id.to_string(),
            region_id: Some("strip:left".to_string()),
        }];
        let left_mask = fem_study_magnetization_overlay_mask(&problem, &plan, &left_scope)
            .expect("region scope should use the winning support");
        assert_eq!(left_mask, vec![true, false, false, false]);

        let wrong_object_id = [fullmag_ir::RegionRefIR {
            object_id: "strip".to_string(),
            region_id: None,
        }];
        assert!(
            fem_study_magnetization_overlay_mask(&problem, &plan, &wrong_object_id).is_err()
        );

        let wrong_dimensions = overlay_plan(&mesh, &mesh_parts, &object_segments, 3);
        assert!(
            fem_study_magnetization_overlay_mask(&problem, &wrong_dimensions, &object_scope)
                .is_err()
        );

        let mut disabled = problem.clone();
        disabled.object_regions[0].enabled = false;
        assert_eq!(
            fem_study_magnetization_overlay_mask(&disabled, &plan, &left_scope).unwrap(),
            vec![false; mesh.nodes.len()]
        );

        let mut shadowed = region(
            "strip:cleared",
            -1.0,
            InitialMagnetizationIR::Uniform {
                value: [0.0, 0.0, 1.0],
            },
        );
        shadowed.priority = 1;
        shadowed.texture_override = None;
        let mut winner = region(
            "strip:winner",
            -1.0,
            InitialMagnetizationIR::Uniform {
                value: [0.0, 1.0, 0.0],
            },
        );
        winner.priority = 2;
        let mut overlapping_object_regions = problem.clone();
        overlapping_object_regions.object_regions = vec![shadowed, winner];
        let shadowed_scope = [fullmag_ir::RegionRefIR {
            object_id: stable_object_id.to_string(),
            region_id: Some("strip:cleared".to_string()),
        }];
        assert_eq!(
            fem_study_magnetization_overlay_mask(
                &overlapping_object_regions,
                &plan,
                &shadowed_scope
            )
            .unwrap(),
            vec![false; mesh.nodes.len()]
        );

        let mut equal_priority_overlap = problem;
        let overlap_shape = equal_priority_overlap.object_regions[0].shape.clone();
        equal_priority_overlap.object_regions[1].shape = overlap_shape;
        assert_eq!(
            fem_study_magnetization_overlay_mask(
                &equal_priority_overlap,
                &plan,
                &object_scope
            )
            .unwrap(),
            vec![true; mesh.nodes.len()],
            "object-only scopes must not resolve irrelevant region conflicts"
        );
    }
}

/// Lower authored frozen-spin constraints onto FEM nodal true DOFs.
///
/// P1 FEM nodes are the canonical true-DOF carrier in the current planner.
/// Incidence is materialized once from the final merged mesh: a node is
/// magnetic when at least one incident element belongs to a magnetic segment;
/// interface nodes retain every incident object/region identity.
fn resolve_fem_frozen_spins(
    problem: &ProblemIR,
    mesh: &fullmag_ir::MeshIR,
    object_segments: &[fullmag_ir::FemObjectSegmentIR],
    initial_magnetization: &[[f64; 3]],
    fe_order: u32,
) -> Result<Option<fullmag_ir::ResolvedFrozenSpinsPlanIR>, PlanError> {
    let constraints: Vec<_> = problem
        .magnetization_constraints
        .iter()
        .filter_map(|constraint| {
            let frozen = constraint.frozen_spins();
            let active = match &frozen.activation {
                fullmag_ir::ConstraintActivationIR::AllStages {} => true,
                fullmag_ir::ConstraintActivationIR::StageIds { stage_ids } => {
                    crate::util::active_stage_id(problem)
                        .is_some_and(|stage| stage_ids.iter().any(|candidate| candidate == stage))
                }
            };
            (frozen.enabled && active).then_some(frozen.clone())
        })
        .collect();
    if constraints.is_empty() {
        return Ok(None);
    }
    if initial_magnetization.len() != mesh.nodes.len() {
        return Err(PlanError {
            reasons: vec![format!(
                "frozen_spins_fem_reference_size_mismatch: initial magnetization has {} nodes, resolved mesh has {}",
                initial_magnetization.len(),
                mesh.nodes.len()
            )],
        });
    }

    let mesh_fingerprint = mesh
        .mixed_topology_fingerprint_v3()
        .map_err(|error| PlanError {
            reasons: vec![format!(
                "frozen_spins_fem_topology_fingerprint_failed: {error}"
            )],
        })?;

    let magnetic_object_ids: BTreeSet<String> = object_segments
        .iter()
        .filter(|segment| segment.object_id != AIR_OBJECT_SEGMENT_ID)
        .map(|segment| segment.object_id.clone())
        .collect();
    let known_entities = fullmag_ir::SelectionValidationContext::new(
        magnetic_object_ids.iter().cloned().collect::<Vec<_>>(),
        problem
            .object_regions
            .iter()
            .filter(|region| region.enabled)
            .map(|region| (region.owner_object.clone(), region.region_id.clone()))
            .collect::<Vec<_>>(),
    );
    let object_transforms = magnetic_object_ids
        .iter()
        .map(|object_id| (object_id.clone(), crate::AffineTransform3::identity()))
        .collect::<BTreeMap<_, _>>();

    let region_predicates = problem
        .object_regions
        .iter()
        .filter(|region| region.enabled && magnetic_object_ids.contains(&region.owner_object))
        .map(|region| {
            crate::GeometryPredicate::from_object_region(
                region,
                crate::AffineTransform3::identity(),
                crate::BoundaryMembership::inclusive(),
            )
            .map(|predicate| {
                (
                    region.owner_object.clone(),
                    region.region_id.clone(),
                    predicate,
                )
            })
            .map_err(|error| PlanError {
                reasons: vec![format!(
                    "frozen_spins_fem_region_predicate_invalid: region '{}': {error}",
                    region.region_id
                )],
            })
        })
        .collect::<Result<Vec<_>, _>>()?;

    let mut incident_elements = vec![Vec::new(); mesh.nodes.len()];
    for cell in mesh.cells.iter() {
        let segment = object_segments.iter().find(|segment| {
            let start = segment.element_start as usize;
            let end = start.saturating_add(segment.element_count as usize);
            (start..end).contains(&cell.ordinal)
        });
        let Some(segment) = segment else {
            return Err(PlanError {
                reasons: vec![format!(
                    "frozen_spins_fem_segment_missing_for_element: element ordinal {} has no object segment",
                    cell.ordinal
                )],
            });
        };
        let magnetic = segment.object_id != AIR_OBJECT_SEGMENT_ID;
        for &node in cell.nodes {
            let node_index = usize::try_from(node).map_err(|_| PlanError {
                reasons: vec![format!(
                    "frozen_spins_fem_node_index_invalid: node {} does not fit usize",
                    node
                )],
            })?;
            let Some(point) = mesh.nodes.get(node_index).copied() else {
                return Err(PlanError {
                    reasons: vec![format!(
                        "frozen_spins_fem_node_index_out_of_bounds: node {} exceeds {} mesh nodes",
                        node,
                        mesh.nodes.len()
                    )],
                });
            };
            let region_ids = if magnetic {
                region_predicates
                    .iter()
                    .filter(|(owner, _, _)| owner == &segment.object_id)
                    .filter_map(|(_, region_id, predicate)| {
                        match predicate.contains(point) {
                            Ok(true) => Some(Ok(region_id.clone())),
                            Ok(false) => None,
                            Err(error) => Some(Err(PlanError {
                                reasons: vec![format!(
                                    "frozen_spins_fem_region_membership_failed: region '{}': {error}",
                                    region_id
                                )],
                            })),
                        }
                    })
                    .collect::<Result<Vec<_>, _>>()?
            } else {
                Vec::new()
            };
            incident_elements[node_index].push(if magnetic {
                crate::selection::FemIncidentElement {
                    magnetic: true,
                    object_id: Some(segment.object_id.clone()),
                    region_ids,
                }
            } else {
                crate::selection::FemIncidentElement::air()
            });
        }
    }

    let source_state_revision =
        crate::util::frozen_spins_source_state_revision(problem).map_err(|reason| PlanError {
            reasons: vec![reason],
        })?;
    let references = constraints
        .iter()
        .map(|constraint| crate::ResolvedFrozenSpinsReference {
            constraint_id: constraint.id.as_str(),
            values: initial_magnetization,
            source_state_revision,
            topology_fingerprint: &mesh_fingerprint,
        })
        .collect::<Vec<_>>();
    let request = crate::selection::FrozenSpinsCompileRequest {
        constraints: &constraints,
        selections: &problem.selections,
        activation_stage_id: crate::util::active_stage_id(problem),
        object_transforms: &object_transforms,
        known_entities: &known_entities,
        state_snapshot: None,
        resolved_references: &references,
        expected_source_state_revision: source_state_revision,
        expected_grid_or_mesh_fingerprint: &mesh_fingerprint,
    };
    crate::selection::compile_fem_frozen_spins(
        &crate::selection::FemTrueDofDomain {
            fe_order,
            true_dof_points_m: &mesh.nodes,
            incident_elements: &incident_elements,
            mesh_fingerprint: &mesh_fingerprint,
        },
        &request,
    )
    .map(Some)
    .map_err(|error| PlanError {
        reasons: vec![format!("frozen_spins_fem_lowering_failed: {error}")],
    })
}

const FEM_AIRBOX_DEMAG_REQUIRED_MESSAGE: &str = "FEM demag requires a conformal shared-domain mesh with air and a Poisson airbox realization (Robin or Dirichlet).";
const CUBIC_AXIS_ORTHOGONALITY_DOT_TOL: f64 = 1e-3;
const CUBIC_AXIS_ORTHOGONALITY_CROSS_MIN_NORM: f64 = 1e-6;
const CUBIC_AXIS_VALIDATION_ERROR: &str =
    "cubic anisotropy axes must be finite, normalized and mutually orthogonal";
const FEM_DIRECT_MINIMIZER_DEMAG_RTOL_MAX: f64 = 1.0e-12;

/// Resolve one FEM magnetization true DOF using the accepted any-incident
/// magnetic policy. Air-only incidence remains inactive; shared interface DOFs
/// retain every incident magnetic object/region identity.
pub(crate) fn resolve_true_dof_incident_magnetic_membership(
    incident_elements: &[crate::selection::FemIncidentElement],
) -> Result<(bool, crate::selection::SelectionDofMembership), crate::SelectionError> {
    let mut membership = crate::selection::SelectionDofMembership::default();
    for element in incident_elements.iter().filter(|element| element.magnetic) {
        let Some(object_id) = element.object_id.as_ref() else {
            return Err(crate::SelectionError::new(
                "selection_invalid_geometry",
                "magnetic FEM incident element is missing object identity",
            ));
        };
        membership.object_ids.push(object_id.clone());
        membership.region_ids.extend(
            element
                .region_ids
                .iter()
                .map(|region_id| (object_id.clone(), region_id.clone())),
        );
    }
    membership.object_ids.sort();
    membership.object_ids.dedup();
    membership.region_ids.sort();
    membership.region_ids.dedup();
    Ok((!membership.object_ids.is_empty(), membership))
}

fn is_direct_relaxation_minimizer(algorithm: fullmag_ir::RelaxationAlgorithmIR) -> bool {
    matches!(
        algorithm,
        fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb
            | fullmag_ir::RelaxationAlgorithmIR::NonlinearCg
            | fullmag_ir::RelaxationAlgorithmIR::TangentPlaneImplicit
    )
}

fn fem_plan_has_uniaxial_anisotropy(plan: &FemPlanIR) -> bool {
    plan.material.uniaxial_anisotropy.is_some()
        || plan.material.uniaxial_anisotropy_k2.is_some()
        || plan.material.ku_field.is_some()
        || plan.material.ku2_field.is_some()
}

fn fem_plan_has_cubic_anisotropy(plan: &FemPlanIR) -> bool {
    plan.material.cubic_anisotropy_kc1.is_some()
        || plan.material.cubic_anisotropy_kc2.is_some()
        || plan.material.cubic_anisotropy_kc3.is_some()
        || plan.material.kc1_field.is_some()
        || plan.material.kc2_field.is_some()
        || plan.material.kc3_field.is_some()
}

fn fem_plan_has_slonczewski_stt(plan: &FemPlanIR) -> bool {
    plan.current_density.is_some()
        && plan.stt_degree.is_some()
        && plan.stt_spin_polarization.is_some()
        && plan.stt_lambda.is_some()
}

fn fem_plan_has_zhang_li_stt(plan: &FemPlanIR) -> bool {
    plan.current_density.is_some()
        && plan.stt_degree.is_some()
        && !fem_plan_has_slonczewski_stt(plan)
}

const PRESCRIBED_SOT_FORMULA_VERSION: &str = "prescribed_sot.fullmag.v1";

fn fem_plan_has_prescribed_sot(plan: &FemPlanIR) -> bool {
    plan.spin_torque_contract
        .as_ref()
        .is_some_and(|contract| contract.formula_version == PRESCRIBED_SOT_FORMULA_VERSION)
}

fn first_unsupported_elementwise_ms_owner(plan: &FemPlanIR, gpu: bool) -> Option<&'static str> {
    // Keep this order aligned with fem_material_fields.cpp. Lumped-moment DG0
    // Ms is supported on both CPU and GPU across exchange, Poisson demag,
    // Zeeman, relaxation, MTJ interfaces, and observable reductions; consistent-mass
    // exchange remains CPU-only without native relaxation.
    if !plan.enable_exchange {
        return Some("exchange-disabled plan");
    }
    if gpu && plan.use_consistent_mass == Some(true) {
        return Some("GPU consistent-mass exchange projection");
    }
    if plan.enable_demag
        && plan.demag_realization == Some(fullmag_ir::ResolvedFemDemagIR::FredkinKoehler)
    {
        return Some("FEM-BEM demag");
    }
    if plan.relaxation.is_some() && plan.use_consistent_mass == Some(true) {
        return Some("native FEM relaxation algorithms");
    }
    if fem_plan_has_uniaxial_anisotropy(plan) {
        return Some("uniaxial anisotropy");
    }
    if fem_plan_has_cubic_anisotropy(plan) {
        return Some("cubic anisotropy");
    }
    if plan.interfacial_dmi.is_some() || plan.dind_field.is_some() {
        return Some("interfacial DMI");
    }
    if plan.rotated_interfacial_dmi.is_some() {
        return Some("rotated interfacial DMI");
    }
    if plan.bulk_dmi.is_some() || plan.dbulk_field.is_some() {
        return Some("bulk DMI");
    }
    if fem_plan_has_zhang_li_stt(plan) {
        return Some("Zhang-Li STT");
    }
    if fem_plan_has_slonczewski_stt(plan) {
        return Some("Slonczewski STT");
    }
    // The prescribed-SOT RHS divides by a nodal Ms (or the scalar); a node
    // shared by two DG0 elements has no single Ms value.
    if fem_plan_has_prescribed_sot(plan) {
        return Some("prescribed SOT");
    }
    if plan.has_oersted_cylinder
        || plan
            .oersted_field_xyz
            .as_ref()
            .is_some_and(|field| !field.is_empty())
    {
        return Some("Oersted interaction");
    }
    if plan.magnetoelastic.is_some() {
        return Some("magnetoelastic interaction");
    }
    None
}

pub(crate) fn elementwise_material_legality_error(
    fem_plan: &FemPlanIR,
    gpu: bool,
) -> Option<String> {
    let device = if gpu { "gpu" } else { "cpu" };

    if fem_plan.ms_element_field.is_some() {
        if let Some(owner) = first_unsupported_elementwise_ms_owner(fem_plan, gpu) {
            return Some(format!(
                "Ms_element_field is unsupported for {owner} on resolved device '{device}': this owner does not consume the common element/quadrature material accessor"
            ));
        }
    }

    if fem_plan.a_element_field.is_some() {
        if !fem_plan.enable_exchange {
            return Some(format!(
                "A_element_field is unsupported for exchange-disabled plan on resolved device '{device}': this runtime has no exchange weak form to consume the sharp coefficient"
            ));
        }
        if gpu && fem_plan.use_consistent_mass == Some(true) {
            return Some(format!(
                "A_element_field is unsupported for GPU consistent-mass exchange projection on resolved device '{device}': consistent-mass exchange is CPU-only"
            ));
        }
    }
    None
}

/// Reject Ms realizations that the bounded FEM spin-transport descriptor cannot
/// represent. Its torque coefficient `-gamma_e hbar / (2 e Ms)` uses the one
/// scalar `material.saturation_magnetisation`, so DG0 Ms and a nodal field that
/// differs from that scalar would silently produce a wrong torque.
pub(crate) fn fem_spin_transport_ms_realization_error(
    has_spin_transport: bool,
    material: &fullmag_ir::MaterialIR,
    ms_element_field: Option<&[f64]>,
) -> Option<String> {
    if !has_spin_transport {
        return None;
    }
    if ms_element_field.is_some() {
        return Some("bounded FEM steady spin transport requires uniform saturation magnetization; per-element Ms is not supported by the native descriptor".to_string());
    }
    let scalar = material.saturation_magnetisation;
    if material
        .ms_field
        .as_deref()
        .is_some_and(|values| values_differ(values, scalar))
    {
        return Some(format!(
            "bounded FEM steady spin transport uses one scalar saturation magnetization (Ms={scalar:e} A/m) in its torque coefficient; a spatially varying nodal 'material.ms_field' is not supported by the native descriptor"
        ));
    }
    None
}

fn exclusive_coefficient_realization_error(
    material: &fullmag_ir::MaterialIR,
    ms_element_field: &Option<Vec<f64>>,
    a_element_field: &Option<Vec<f64>>,
) -> Option<String> {
    if material.ms_field.is_some() && ms_element_field.is_some() {
        return Some(
            "FEM material coefficient 'Ms' has conflicting nodal P1 'material.ms_field' and element DG0 'ms_element_field' realizations"
                .to_string(),
        );
    }
    if material.a_field.is_some() && a_element_field.is_some() {
        return Some(
            "FEM material coefficient 'A' has conflicting nodal P1 'material.a_field' and element DG0 'a_element_field' realizations"
                .to_string(),
        );
    }
    None
}

fn rotated_dmi_exchange_stiffness_error(
    rotated_interfacial_dmi: Option<f64>,
    has_open_magnetic_boundary: bool,
    enable_exchange: bool,
    mesh: &fullmag_ir::MeshIR,
    material: &fullmag_ir::MaterialIR,
    a_element_field: Option<&[f64]>,
) -> Option<String> {
    if !rotated_interfacial_dmi.is_some_and(|d| d != 0.0) || !has_open_magnetic_boundary {
        return None;
    }
    if !enable_exchange {
        return Some(
            "RotatedInterfacialDmi with open magnetic boundaries requires Exchange for the coupled natural boundary condition"
                .to_string(),
        );
    }
    let has_resolved_spatial_exchange = material.a_field.is_some() || a_element_field.is_some();
    if !has_resolved_spatial_exchange
        && !(material.exchange_stiffness.is_finite() && material.exchange_stiffness > 0.0)
    {
        return Some(
            "RotatedInterfacialDmi with open magnetic boundaries requires a strictly positive finite resolved FEM exchange stiffness A"
                .to_string(),
        );
    }

    if let Some(values) = a_element_field {
        if values.len() != mesh.cells.len() {
            return Some(
                "RotatedInterfacialDmi with open magnetic boundaries requires A_element_field to cover every FEM cell"
                    .to_string(),
            );
        }
    }

    let classified = match mesh.cells.mesh_parts.len() {
        0 => false,
        count if count == mesh.cells.len() => true,
        _ => {
            return Some(
                "RotatedInterfacialDmi with open magnetic boundaries requires complete FEM cell material-part classification to resolve exchange stiffness A"
                    .to_string(),
            )
        }
    };
    let mut magnetic_nodes = BTreeSet::new();
    let mut magnetic_cells = 0usize;
    for cell in mesh.cells.iter() {
        let magnetic = !classified
            || matches!(
                mesh.cells.mesh_parts.get(cell.ordinal),
                Some(fullmag_ir::FemCellMeshPartIR::Magnetic)
            );
        if !magnetic {
            continue;
        }
        magnetic_cells += 1;
        for node in cell.nodes.iter().copied() {
            magnetic_nodes.insert(node as usize);
        }
        if let Some(values) = a_element_field {
            let Some(value) = values.get(cell.ordinal) else {
                return Some(
                    "RotatedInterfacialDmi with open magnetic boundaries requires an A_element_field value for every magnetic FEM cell"
                        .to_string(),
                );
            };
            if !(value.is_finite() && *value > 0.0) {
                return Some(
                    "RotatedInterfacialDmi with open magnetic boundaries requires strictly positive finite A_element_field values on every magnetic FEM cell"
                        .to_string(),
                );
            }
        }
    }
    if magnetic_cells == 0 {
        return Some(
            "RotatedInterfacialDmi with open magnetic boundaries requires at least one magnetic FEM cell with resolved exchange stiffness A"
                .to_string(),
        );
    }
    if let Some(values) = material.a_field.as_deref() {
        if values.len() != mesh.nodes.len() {
            return Some(
                "RotatedInterfacialDmi with open magnetic boundaries requires a nodal material.a_field covering every FEM node"
                    .to_string(),
            );
        }
        if magnetic_nodes.iter().any(|node| {
            values
                .get(*node)
                .is_none_or(|value| !(value.is_finite() && *value > 0.0))
        }) {
            return Some(
                "RotatedInterfacialDmi with open magnetic boundaries requires strictly positive finite material.a_field values on every magnetic boundary support"
                    .to_string(),
            );
        }
    }
    None
}

/// Conservative explicit-exchange stiffness estimate for the resolved FEM mesh.
///
/// The native FEM plan stores the reduced gyromagnetic factor `gamma_mu0` in
/// `m/(A s)`, while the exchange field is `2 A / (mu0 Ms) laplacian(m)`.  The
/// estimate therefore uses `omega_ex = 2 gamma_mu0 A / (mu0 Ms h_min^2)` and a
/// deliberately conservative safety factor.  It is advisory until the full
/// integrator-selection and benchmark contract from FEM-CPU-NUM-002 is closed.
const FEM_EXCHANGE_STABILITY_SAFETY_FACTOR: f64 = 0.1;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct FemExchangeStiffnessEstimate {
    pub h_min_m: f64,
    pub max_exchange_stiffness_j_per_m: f64,
    pub min_saturation_magnetisation_a_per_m: f64,
    pub gyromagnetic_ratio_m_per_a_s: f64,
    pub exchange_angular_rate_per_s: f64,
    pub explicit_dt_limit_s: f64,
}

pub(crate) fn estimate_fem_exchange_stiffness(
    mesh: &fullmag_ir::MeshIR,
    material: &fullmag_ir::MaterialIR,
    ms_element_field: Option<&[f64]>,
    a_element_field: Option<&[f64]>,
    gyromagnetic_ratio: f64,
) -> Option<FemExchangeStiffnessEstimate> {
    // A spatial A realization is the resolved exchange coefficient for the
    // mesh.  Do not reject it merely because the legacy scalar field is zero
    // (or otherwise absent); the scalar is required only when no spatial
    // realization was supplied.  The per-cell/per-node values are validated
    // below before they can contribute to the estimate.
    let has_spatial_exchange = a_element_field.is_some() || material.a_field.is_some();
    if !(gyromagnetic_ratio.is_finite() && gyromagnetic_ratio > 0.0)
        || !(material.saturation_magnetisation.is_finite()
            && material.saturation_magnetisation > 0.0)
        || (!has_spatial_exchange
            && !(material.exchange_stiffness.is_finite() && material.exchange_stiffness > 0.0))
    {
        return None;
    }

    let has_cell_part_classification = match mesh.cells.mesh_parts.len() {
        0 => false,
        count if count == mesh.cells.len() => true,
        _ => return None,
    };
    let mut h_min_m = f64::INFINITY;
    let mut max_exchange_stiffness_j_per_m = if has_spatial_exchange {
        0.0
    } else {
        material.exchange_stiffness
    };
    let mut min_saturation_magnetisation_a_per_m = material.saturation_magnetisation;
    let mut magnetic_cell_count = 0_usize;

    for cell in mesh.cells.iter() {
        let magnetic = if has_cell_part_classification {
            matches!(
                mesh.cells.mesh_parts.get(cell.ordinal),
                Some(fullmag_ir::FemCellMeshPartIR::Magnetic)
            )
        } else {
            true
        };
        if !magnetic {
            continue;
        }
        magnetic_cell_count += 1;

        let mut cell_h_min_m = f64::INFINITY;
        for (left_index, left_node) in cell.nodes.iter().enumerate() {
            let left = mesh.nodes.get(*left_node as usize)?;
            if !left.iter().all(|value| value.is_finite()) {
                return None;
            }
            for right_node in cell.nodes.iter().skip(left_index + 1) {
                let right = mesh.nodes.get(*right_node as usize)?;
                if !right.iter().all(|value| value.is_finite()) {
                    return None;
                }
                let distance_squared = left
                    .iter()
                    .zip(right)
                    .map(|(left, right)| (left - right).powi(2))
                    .sum::<f64>();
                if distance_squared.is_finite() && distance_squared > 0.0 {
                    cell_h_min_m = cell_h_min_m.min(distance_squared.sqrt());
                }
            }
        }
        if !cell_h_min_m.is_finite() {
            return None;
        }
        h_min_m = h_min_m.min(cell_h_min_m);

        if let Some(values) = a_element_field {
            let value = *values.get(cell.ordinal)?;
            if !(value.is_finite() && value > 0.0) {
                return None;
            }
            max_exchange_stiffness_j_per_m = max_exchange_stiffness_j_per_m.max(value);
        } else if let Some(values) = material.a_field.as_deref() {
            for node in cell.nodes {
                let value = *values.get(*node as usize)?;
                if !(value.is_finite() && value > 0.0) {
                    return None;
                }
                max_exchange_stiffness_j_per_m = max_exchange_stiffness_j_per_m.max(value);
            }
        }
        if let Some(values) = ms_element_field {
            let value = *values.get(cell.ordinal)?;
            if !(value.is_finite() && value > 0.0) {
                return None;
            }
            min_saturation_magnetisation_a_per_m = min_saturation_magnetisation_a_per_m.min(value);
        } else if let Some(values) = material.ms_field.as_deref() {
            for node in cell.nodes {
                let value = *values.get(*node as usize)?;
                if !(value.is_finite() && value > 0.0) {
                    return None;
                }
                min_saturation_magnetisation_a_per_m =
                    min_saturation_magnetisation_a_per_m.min(value);
            }
        }
    }

    if magnetic_cell_count == 0 || !h_min_m.is_finite() || !(h_min_m > 0.0) {
        return None;
    }
    let exchange_angular_rate_per_s = 2.0 * gyromagnetic_ratio * max_exchange_stiffness_j_per_m
        / (MU0 * min_saturation_magnetisation_a_per_m * h_min_m.powi(2));
    if !(exchange_angular_rate_per_s.is_finite() && exchange_angular_rate_per_s > 0.0) {
        return None;
    }
    let explicit_dt_limit_s = FEM_EXCHANGE_STABILITY_SAFETY_FACTOR / exchange_angular_rate_per_s;
    explicit_dt_limit_s
        .is_finite()
        .then_some(FemExchangeStiffnessEstimate {
            h_min_m,
            max_exchange_stiffness_j_per_m,
            min_saturation_magnetisation_a_per_m,
            gyromagnetic_ratio_m_per_a_s: gyromagnetic_ratio,
            exchange_angular_rate_per_s,
            explicit_dt_limit_s,
        })
}

#[cfg(test)]
mod fem_exchange_stiffness_tests {
    use std::collections::HashMap;

    use fullmag_ir::{FemCellMeshPartIR, FemConnectivityIR, FemFacetConnectivityIR, MeshIR};

    use super::*;

    fn tet_mesh(edge: f64) -> MeshIR {
        MeshIR {
            quadratic_geometry: None,
            mesh_name: "exchange-stiffness-test".to_string(),
            nodes: vec![
                [0.0, 0.0, 0.0],
                [edge, 0.0, 0.0],
                [0.0, edge, 0.0],
                [0.0, 0.0, edge],
            ],
            cells: FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3]]),
            element_markers: vec![1],
            facets: FemFacetConnectivityIR::empty(),
            boundary_markers: Vec::new(),
            periodic_boundary_pairs: Vec::new(),
            periodic_node_pairs: Vec::new(),
            per_domain_quality: HashMap::new(),
        }
    }

    #[test]
    fn exchange_stiffness_limit_scales_with_inverse_h_min_squared() {
        let material = ProblemIR::bootstrap_example().materials[0].clone();
        let coarse =
            estimate_fem_exchange_stiffness(&tet_mesh(1.0), &material, None, None, 2.211e5)
                .expect("coarse magnetic tet should have a stiffness estimate");
        let refined =
            estimate_fem_exchange_stiffness(&tet_mesh(0.5), &material, None, None, 2.211e5)
                .expect("refined magnetic tet should have a stiffness estimate");

        assert!((coarse.h_min_m - 1.0).abs() < 1.0e-12);
        assert!((refined.h_min_m - 0.5).abs() < 1.0e-12);
        assert!(
            (refined.exchange_angular_rate_per_s / coarse.exchange_angular_rate_per_s - 4.0).abs()
                < 1.0e-12
        );
        assert!((coarse.explicit_dt_limit_s / refined.explicit_dt_limit_s - 4.0).abs() < 1.0e-12);
    }

    #[test]
    fn exchange_stiffness_uses_only_magnetic_cells_and_local_coefficients() {
        let mut mesh = tet_mesh(1.0);
        mesh.nodes.extend([
            [3.0, 0.0, 0.0],
            [4.0, 0.0, 0.0],
            [3.0, 1.0, 0.0],
            [3.0, 0.0, 1.0],
        ]);
        mesh.cells = FemConnectivityIR {
            types: vec![
                fullmag_ir::FemCellTypeIR::Tet4,
                fullmag_ir::FemCellTypeIR::Tet4,
            ],
            offsets: vec![0, 4, 8],
            nodes: vec![0, 1, 2, 3, 4, 5, 6, 7],
            global_ordinals: vec![0, 1],
            mesh_parts: vec![
                FemCellMeshPartIR::Magnetic,
                FemCellMeshPartIR::TransitionAir,
            ],
        };
        mesh.element_markers = vec![1, 0];
        let material = ProblemIR::bootstrap_example().materials[0].clone();
        let estimate = estimate_fem_exchange_stiffness(
            &mesh,
            &material,
            Some(&[700.0e3, 1.0]),
            Some(&[20.0e-12, 1.0]),
            2.211e5,
        )
        .expect("classified mesh with one magnetic cell should be estimable");

        assert!((estimate.h_min_m - 1.0).abs() < 1.0e-12);
        assert!((estimate.max_exchange_stiffness_j_per_m - 20.0e-12).abs() < 1.0e-24);
        assert!((estimate.min_saturation_magnetisation_a_per_m - 700.0e3).abs() < 1.0e-6);
    }

    #[test]
    fn exchange_stiffness_estimate_accepts_nodal_a_field_without_positive_scalar() {
        let mesh = tet_mesh(1.0);
        let mut material = ProblemIR::bootstrap_example().materials[0].clone();
        material.exchange_stiffness = 0.0;
        material.a_field = Some(vec![2.0e-12, 3.0e-12, 4.0e-12, 5.0e-12]);

        let estimate = estimate_fem_exchange_stiffness(&mesh, &material, None, None, 2.211e5)
            .expect("a valid nodal A field must supply the exchange estimate");

        assert!((estimate.max_exchange_stiffness_j_per_m - 5.0e-12).abs() < 1.0e-24);
        assert!(estimate.explicit_dt_limit_s.is_finite());
    }

    #[test]
    fn rotated_dmi_open_boundary_requires_positive_resolved_exchange() {
        let mesh = tet_mesh(1.0);
        let material = ProblemIR::bootstrap_example().materials[0].clone();
        assert!(rotated_dmi_exchange_stiffness_error(
            Some(3e-3),
            true,
            true,
            &mesh,
            &material,
            Some(&[material.exchange_stiffness]),
        )
        .is_none());
        let error = rotated_dmi_exchange_stiffness_error(
            Some(3e-3),
            true,
            true,
            &mesh,
            &material,
            Some(&[0.0]),
        )
        .expect("zero A must be rejected for open-boundary rotated DMI");
        assert!(error.contains("strictly positive"));
    }
}

fn domain_mesh_workflow_mode(problem: &ProblemIR) -> Option<String> {
    mesh_workflow_metadata(problem)
        .and_then(|workflow| workflow.get("domain_mesh_mode"))
        .and_then(|value| value.as_str())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
}

fn frequency_response_equilibrium_provenance(
    problem: &ProblemIR,
) -> Result<Option<FemFrequencyDomainEquilibriumProvenanceIR>, PlanError> {
    let Some(value) = problem
        .problem_meta
        .runtime_metadata
        .get("frequency_response_m5_equilibrium_provenance")
    else {
        return Ok(None);
    };
    parse_frequency_response_equilibrium_provenance(value).map(Some)
}

fn parse_frequency_response_equilibrium_provenance(
    value: &serde_json::Value,
) -> Result<FemFrequencyDomainEquilibriumProvenanceIR, PlanError> {
    // This identity is assigned only after the accepted Relax artifact has
    // been verified and bound directly to the execution plan by the runner.
    // Authored metadata cannot establish that proof.
    if value.get("source_kind").and_then(serde_json::Value::as_str)
        == Some("accepted_fem_relax_stage_handoff")
    {
        return Err(PlanError {
            reasons: vec!["runtime_metadata.frequency_response_m5_equilibrium_provenance uses a reserved accepted Relax source kind".into()],
        });
    }
    serde_json::from_value::<FemFrequencyDomainEquilibriumProvenanceIR>(value.clone())
        .map_err(|error| PlanError {
            reasons: vec![format!(
                "runtime_metadata.frequency_response_m5_equilibrium_provenance is invalid: {error}"
            )],
        })
}

#[cfg(test)]
mod frequency_response_provenance_tests {
    use super::parse_frequency_response_equilibrium_provenance;

    #[test]
    fn authored_provenance_cannot_claim_an_accepted_relax_handoff() {
        let mut value = serde_json::json!({
            "schema_version": "fem_frequency_domain_equilibrium_provenance.v1",
            "acceptance_gate": "relax_converged", "accepted": true,
            "source_kind": "accepted_fem_relax_stage_handoff",
            "source_artifact_root": "run", "equilibrium_field_path": "m0",
            "seam_diagnostics_path": "", "z_padding_report_path": "",
            "supercell_report_path": "", "magnetostatic_bc": "open", "pbc_axes": []
        });
        assert!(parse_frequency_response_equilibrium_provenance(&value).is_err());
        value["source_kind"] = serde_json::json!("m5_equilibrium_artifact");
        assert!(parse_frequency_response_equilibrium_provenance(&value).is_ok());
    }
}

fn eigen_dispersion_validation(
    problem: &ProblemIR,
) -> Result<Option<FemEigenDispersionValidationIR>, PlanError> {
    let Some(value) = problem
        .problem_meta
        .runtime_metadata
        .get("dispersion_validation")
    else {
        return Ok(None);
    };
    let validation = serde_json::from_value::<FemEigenDispersionValidationIR>(value.clone())
        .map_err(|error| PlanError {
            reasons: vec![format!(
                "runtime_metadata.dispersion_validation is invalid: {error}"
            )],
        })?;
    validate_eigen_dispersion_validation(&validation)?;
    Ok(Some(validation))
}

fn eigen_k0_kittel_validation(
    problem: &ProblemIR,
) -> Result<Option<FemEigenK0KittelValidationIR>, PlanError> {
    let Some(value) = problem
        .problem_meta
        .runtime_metadata
        .get("k0_kittel_validation")
    else {
        return Ok(None);
    };
    let validation = serde_json::from_value::<FemEigenK0KittelValidationIR>(value.clone())
        .map_err(|error| PlanError {
            reasons: vec![format!(
                "runtime_metadata.k0_kittel_validation is invalid: {error}"
            )],
        })?;
    validate_eigen_k0_kittel_validation(&validation)?;
    Ok(Some(validation))
}

fn eigen_solver_policy(problem: &ProblemIR) -> Result<Option<FemEigenSolverPolicyIR>, PlanError> {
    let Some(value) = problem
        .problem_meta
        .runtime_metadata
        .get("modal_solver_policy")
    else {
        return Ok(None);
    };
    let policy =
        serde_json::from_value::<FemEigenSolverPolicyIR>(value.clone()).map_err(|error| {
            PlanError {
                reasons: vec![format!(
                    "runtime_metadata.modal_solver_policy is invalid: {error}"
                )],
            }
        })?;
    if policy.residual_tolerance.is_none()
        && policy.max_outer_iterations.is_none()
        && policy.max_linear_iterations.is_none()
    {
        // An empty policy requests no overrides, so preserve native defaults.
        return Ok(None);
    }
    let mut errors = Vec::new();
    if let Some(tolerance) = policy.residual_tolerance {
        if !tolerance.is_finite() || tolerance <= 0.0 {
            errors.push(
                "runtime_metadata.modal_solver_policy.residual_tolerance must be finite and > 0"
                    .to_string(),
            );
        }
    }
    if policy.max_outer_iterations == Some(0) {
        errors.push(
            "runtime_metadata.modal_solver_policy.max_outer_iterations must be > 0 when supplied"
                .to_string(),
        );
    }
    if policy
        .max_outer_iterations
        .is_some_and(|value| value > i32::MAX as u32)
    {
        errors.push(
            "runtime_metadata.modal_solver_policy.max_outer_iterations must fit the native signed iteration limit"
                .to_string(),
        );
    }
    if policy.max_linear_iterations == Some(0) {
        errors.push(
            "runtime_metadata.modal_solver_policy.max_linear_iterations must be > 0 when supplied"
                .to_string(),
        );
    }
    if policy
        .max_linear_iterations
        .is_some_and(|value| value > i32::MAX as u32)
    {
        errors.push(
            "runtime_metadata.modal_solver_policy.max_linear_iterations must fit the native signed iteration limit"
                .to_string(),
        );
    }
    if errors.is_empty() {
        Ok(Some(policy))
    } else {
        Err(PlanError { reasons: errors })
    }
}

const FEM_EIGEN_POLICY_GAMMA_K_TOLERANCE_RAD_PER_M: f64 = 1.0e-12;

fn eigen_policy_gamma_sampling(k_sampling: Option<&fullmag_ir::KSamplingIR>) -> bool {
    match k_sampling {
        None => true,
        Some(fullmag_ir::KSamplingIR::Single { k_vector }) => k_vector.iter().all(|value| {
            value.is_finite() && value.abs() <= FEM_EIGEN_POLICY_GAMMA_K_TOLERANCE_RAD_PER_M
        }),
        Some(fullmag_ir::KSamplingIR::Path { points, .. }) => {
            !points.is_empty()
                && points.iter().all(|point| {
                    point.k_vector.iter().all(|value| {
                        value.is_finite()
                            && value.abs() <= FEM_EIGEN_POLICY_GAMMA_K_TOLERANCE_RAD_PER_M
                    })
                })
        }
    }
}

fn eigen_policy_single_k0(k_sampling: Option<&fullmag_ir::KSamplingIR>) -> bool {
    let Some(fullmag_ir::KSamplingIR::Single { k_vector }) = k_sampling else {
        return false;
    };
    k_vector.iter().all(|value| {
        value.is_finite() && value.abs() <= FEM_EIGEN_POLICY_GAMMA_K_TOLERANCE_RAD_PER_M
    })
}

fn eigen_policy_k0_kittel_validation_requested(plan: &FemEigenPlanIR) -> bool {
    plan.k0_kittel_validation
        .as_ref()
        .is_some_and(|validation| {
            validation.kind == "k0_kittel_field_sweep"
                && validation.case_id.as_deref() == Some("K0-3")
                && validation.demag_kind.as_deref() == Some("periodic_airbox_k0")
        })
}

fn eigen_policy_native_target_frequency_hz(target: &fullmag_ir::EigenTargetIR) -> f64 {
    match target {
        fullmag_ir::EigenTargetIR::Lowest => 0.0,
        fullmag_ir::EigenTargetIR::Nearest { frequency_hz } => *frequency_hz,
        fullmag_ir::EigenTargetIR::FrequencyWindow {
            frequency_min_hz,
            frequency_max_hz,
        } => frequency_min_hz + 0.5 * (frequency_max_hz - frequency_min_hz),
    }
}

fn eigen_policy_floquet_pair_sets_match(plan: &FemEigenPlanIR) -> bool {
    let requested = plan.spin_wave_bc.boundary_pair_ids();
    let requested_set = requested.iter().copied().collect::<BTreeSet<_>>();
    let node_set = plan
        .mesh
        .periodic_node_pairs
        .iter()
        .map(|pair| pair.pair_id.as_str())
        .collect::<BTreeSet<_>>();
    let boundary_set = plan
        .mesh
        .periodic_boundary_pairs
        .iter()
        .map(|pair| pair.pair_id.as_str())
        .collect::<BTreeSet<_>>();
    // Shared-domain magnetic assembly identifies all mesh periodic pairs.
    // An empty authoring selector means all; a proper subset needs a separate
    // assembly realization, unlike the generic scalar Floquet reduction.
    !node_set.is_empty()
        && node_set == boundary_set
        && requested_set.len() == requested.len()
        && (requested_set.is_empty() || requested_set == node_set)
}

pub(super) fn eigen_policy_floquet_pair_translation(
    plan: &FemEigenPlanIR,
    pair: &fullmag_ir::MeshPeriodicBoundaryPairIR,
) -> Option<[f64; 3]> {
    if let Some(translation) = pair.translation {
        if translation.iter().all(|value| value.is_finite()) {
            return Some(translation);
        }
    }
    let node_pair = plan
        .mesh
        .periodic_node_pairs
        .iter()
        .find(|np| np.pair_id == pair.pair_id)?;
    let a = *plan.mesh.nodes.get(node_pair.node_a as usize)?;
    let b = *plan.mesh.nodes.get(node_pair.node_b as usize)?;
    let delta = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    delta.iter().all(|value| value.is_finite()).then_some(delta)
}

fn eigen_policy_floquet_k_has_nontrivial_phase(
    plan: &FemEigenPlanIR,
    k_vector: [f64; 3],
) -> bool {
    let requested = plan.spin_wave_bc.boundary_pair_ids();
    let phase_tolerance = 1.0e-12;
    plan.mesh.periodic_boundary_pairs.iter().any(|pair| {
        (requested.is_empty() || requested.contains(&pair.pair_id.as_str()))
            && eigen_policy_floquet_pair_translation(plan, pair).is_some_and(|translation| {
                if !k_vector.iter().all(|value| value.is_finite())
                    || !translation.iter().all(|value| value.is_finite())
                {
                    return false;
                }
                let angle = -k_vector
                    .iter()
                    .zip(translation)
                    .map(|(k, distance)| k * distance)
                    .sum::<f64>();
                let wrapped = (angle + std::f64::consts::PI)
                    .rem_euclid(std::f64::consts::TAU)
                    - std::f64::consts::PI;
                wrapped.abs() > phase_tolerance
            })
    })
}

/// Both planner and runner admit only paths whose nonzero emitted samples have
/// nontrivial seam phase. A true Gamma sample uses the dedicated k=0 route.
pub fn eigen_policy_floquet_phase_is_nontrivial(plan: &FemEigenPlanIR) -> bool {
    match plan.k_sampling.as_ref() {
        Some(fullmag_ir::KSamplingIR::Single { k_vector }) => {
            eigen_policy_floquet_k_has_nontrivial_phase(plan, *k_vector)
        }
        Some(fullmag_ir::KSamplingIR::Path { points, samples_per_segment, closed }) => {
            if points.len() < 2 || samples_per_segment.len() != points.len() - usize::from(!*closed) {
                return false;
            }
            let mut has_nonzero = false;
            for (segment, &count) in samples_per_segment.iter().enumerate() {
                if count == 0 { return false; }
                let start = &points[segment];
                let end = &points[(segment + 1) % points.len()];
                for step in u32::from(segment != 0)..=count {
                    let k = start.interpolate(end, f64::from(step) / f64::from(count));
                    if k != [0.0; 3] {
                        if !eigen_policy_floquet_k_has_nontrivial_phase(plan, k) { return false; }
                        has_nonzero = true;
                    }
                }
            }
            has_nonzero
        }
        None => false,
    }
}

fn eigen_policy_floquet_dynamic_demag_path(plan: &FemEigenPlanIR, planned_path: bool) -> bool {
    planned_path
        && plan.enable_demag
        && plan.operator.include_demag
        && plan.operator.kind.is_fem_full_tangent()
        && matches!(
            plan.spin_wave_bc.kind(),
            fullmag_ir::SpinWaveBoundaryKindIR::Floquet
        )
        && plan.magnetostatic_bc == fullmag_ir::MagnetostaticBoundaryConditionIR::FloquetAirbox
        && plan.domain_mesh_mode == fullmag_ir::FemDomainMeshModeIR::SharedDomainMeshWithAir
        && plan.air_box_config.is_some()
        && plan
            .demag_realization
            .is_some_and(|realization| realization.is_poisson())
        && floquet_airbox_dynamic_demag_target_supported(&plan.target)
        && eigen_policy_floquet_pair_sets_match(plan)
}

fn selected_floquet_pairs_have_finite_payload<'a>(
    requested_pair_ids: impl IntoIterator<Item = &'a str>,
    has_node_pair: impl Fn(&str) -> bool,
    translation_for: impl Fn(&str) -> Option<[f64; 3]>,
) -> bool {
    let mut found_selected_pair = false;
    for pair_id in requested_pair_ids {
        found_selected_pair = true;
        if !has_node_pair(pair_id)
            || translation_for(pair_id)
                .is_none_or(|translation| !translation.iter().all(|value| value.is_finite()))
        {
            return false;
        }
    }
    found_selected_pair
}

/// Classify only structural native solver families. Runtime provider and
/// assembly availability remain a separate fail-closed admission check.
fn fem_eigen_solver_policy_has_native_path(
    plan: &FemEigenPlanIR,
    requested_gpu: bool,
    floquet_airbox_dynamic_demag_cpu_path: bool,
    floquet_airbox_dynamic_demag_gpu_path: bool,
) -> bool {
    let full_2x2 = plan.operator.kind.is_fem_full_tangent();
    let damping_ignored = matches!(
        plan.damping_policy,
        fullmag_ir::EigenDampingPolicyIR::Ignore
    );
    let gamma_sampling = eigen_policy_gamma_sampling(plan.k_sampling.as_ref());

    if requested_gpu {
        let target_frequency_hz = eigen_policy_native_target_frequency_hz(&plan.target);
        let periodic_k0 = matches!(
            plan.spin_wave_bc.kind(),
            fullmag_ir::SpinWaveBoundaryKindIR::Periodic
        ) && gamma_sampling
            && !plan.mesh.periodic_node_pairs.is_empty()
            && !plan.mesh.periodic_boundary_pairs.is_empty();
        let open_k0 = plan.magnetostatic_bc
            == fullmag_ir::MagnetostaticBoundaryConditionIR::OpenAirboxK0
            && matches!(
                plan.spin_wave_bc.kind(),
                fullmag_ir::SpinWaveBoundaryKindIR::Free
                    | fullmag_ir::SpinWaveBoundaryKindIR::SurfaceAnisotropy
            )
            && gamma_sampling
            && plan.mesh.periodic_node_pairs.is_empty()
            && plan.mesh.periodic_boundary_pairs.is_empty();
        let floquet_gpu =
            eigen_policy_floquet_dynamic_demag_path(plan, floquet_airbox_dynamic_demag_gpu_path);
        // GPU shared-domain cuDSS & PETSc/SLEPc families (periodic_airbox_k0,
        // open_airbox_k0, floquet_airbox) all consume modal solver controls.
        return plan.precision == ExecutionPrecision::Double
            && plan.enable_demag
            && plan.operator.include_demag
            && full_2x2
            && (periodic_k0 || open_k0 || floquet_gpu)
            && plan.air_box_config.is_some()
            && plan.count > 0
            && target_frequency_hz.is_finite()
            && target_frequency_hz >= 0.0;
    }

    let k0_kittel_validation = eigen_policy_k0_kittel_validation_requested(plan);
    let shared_domain_k0_requested = plan.enable_demag
        && plan.operator.include_demag
        && (full_2x2 || k0_kittel_validation)
        && (matches!(
            plan.spin_wave_bc.kind(),
            fullmag_ir::SpinWaveBoundaryKindIR::Periodic
        ) || k0_kittel_validation
            || plan.magnetostatic_bc
                == fullmag_ir::MagnetostaticBoundaryConditionIR::OpenAirboxK0)
        && (gamma_sampling || k0_kittel_validation)
        && (plan.air_box_config.is_some() || k0_kittel_validation)
        && plan.count > 0
        && eigen_policy_native_target_frequency_hz(&plan.target).is_finite()
        && eigen_policy_native_target_frequency_hz(&plan.target) >= 0.0;
    let floquet_airbox_dynamic_demag_cpu_path =
        eigen_policy_floquet_dynamic_demag_path(plan, floquet_airbox_dynamic_demag_cpu_path);
    if shared_domain_k0_requested || floquet_airbox_dynamic_demag_cpu_path {
        return true;
    }

    let target_window = matches!(
        plan.target,
        fullmag_ir::EigenTargetIR::FrequencyWindow { .. }
    );
    let periodic_k0_runner_operator = target_window
        && full_2x2
        && damping_ignored
        && !plan.enable_demag
        && !plan.operator.include_demag
        && matches!(
            plan.spin_wave_bc.kind(),
            fullmag_ir::SpinWaveBoundaryKindIR::Periodic
        )
        && eigen_policy_single_k0(plan.k_sampling.as_ref());
    if periodic_k0_runner_operator {
        return true;
    }

    let floquet_payload_path = !plan.operator.include_demag
        && matches!(
            plan.spin_wave_bc.kind(),
            fullmag_ir::SpinWaveBoundaryKindIR::Floquet
        )
        && matches!(
            plan.k_sampling.as_ref(),
            Some(fullmag_ir::KSamplingIR::Single { .. })
                | Some(fullmag_ir::KSamplingIR::Path { .. })
        )
        && {
            let requested_pair_ids = plan.spin_wave_bc.boundary_pair_ids();
            selected_floquet_pairs_have_finite_payload(
                requested_pair_ids.iter().copied(),
                |pair_id| {
                    plan.mesh
                        .periodic_node_pairs
                        .iter()
                        .any(|pair| pair.pair_id == pair_id)
                },
                |pair_id| {
                    plan.mesh
                        .periodic_boundary_pairs
                        .iter()
                        .find(|pair| pair.pair_id == pair_id)
                        .and_then(|pair| pair.translation)
                },
            )
        };

    target_window
        && full_2x2
        && damping_ignored
        && ((matches!(
            plan.spin_wave_bc.kind(),
            fullmag_ir::SpinWaveBoundaryKindIR::Free
        ) && gamma_sampling)
            || floquet_payload_path)
}

#[cfg(test)]
mod fem_eigen_floquet_payload_tests {
    use super::selected_floquet_pairs_have_finite_payload;

    fn payload_is_complete(
        translations: &[(&str, Option<[f64; 3]>)],
        node_pair_ids: &[&str],
    ) -> bool {
        selected_floquet_pairs_have_finite_payload(
            ["left", "right"],
            |pair_id| node_pair_ids.contains(&pair_id),
            |pair_id| {
                translations
                    .iter()
                    .find(|(candidate, _)| *candidate == pair_id)
                    .and_then(|(_, translation)| *translation)
            },
        )
    }

    #[test]
    fn native_floquet_payload_requires_finite_translation_for_every_selected_pair() {
        let node_pair_ids = ["left", "right"];
        assert!(payload_is_complete(
            &[
                ("left", Some([1.0, 0.0, 0.0])),
                ("right", Some([0.0, 1.0, 0.0])),
            ],
            &node_pair_ids,
        ));
        assert!(!payload_is_complete(
            &[
                ("left", Some([1.0, 0.0, 0.0])),
                ("right", Some([0.0, 1.0, 0.0])),
            ],
            &["left"],
        ));
        assert!(!payload_is_complete(
            &[("left", Some([1.0, 0.0, 0.0])), ("right", None)],
            &node_pair_ids,
        ));
        assert!(!payload_is_complete(
            &[
                ("left", Some([1.0, 0.0, 0.0])),
                ("right", Some([f64::NAN, 0.0, 0.0])),
            ],
            &node_pair_ids,
        ));
        assert!(!payload_is_complete(
            &[
                ("left", Some([1.0, 0.0, 0.0])),
                ("right", Some([f64::INFINITY, 0.0, 0.0])),
            ],
            &node_pair_ids,
        ));
        assert!(!selected_floquet_pairs_have_finite_payload(
            std::iter::empty(),
            |_| true,
            |_| Some([0.0; 3]),
        ));
    }
}

fn validate_eigen_k0_kittel_validation(
    validation: &FemEigenK0KittelValidationIR,
) -> Result<(), PlanError> {
    let mut errors = Vec::new();
    if validation.kind != "k0_kittel_field_sweep" {
        errors.push(
            "runtime_metadata.k0_kittel_validation.kind must be 'k0_kittel_field_sweep'"
                .to_string(),
        );
    }
    if validation
        .case_id
        .as_deref()
        .is_some_and(|value| value.trim().is_empty())
    {
        errors.push("runtime_metadata.k0_kittel_validation.case_id must be non-empty".to_string());
    }
    if let Some(demag_kind) = validation.demag_kind.as_deref() {
        match demag_kind {
            "none" | "periodic_airbox_k0" | "synthetic_demag_factor" => {}
            _ => errors.push(
                "runtime_metadata.k0_kittel_validation.demag_kind must be 'none', 'periodic_airbox_k0', or 'synthetic_demag_factor'"
                    .to_string(),
            ),
        }
    }
    match validation.model.as_str() {
        "macrospin_larmor" => {}
        "thin_film_in_plane" => {
            let effective = validation.material.effective_magnetisation;
            if !effective.is_some_and(|value| value.is_finite() && value > 0.0) {
                errors.push(
                    "runtime_metadata.k0_kittel_validation.material.effective_magnetisation must be finite and positive for thin_film_in_plane"
                        .to_string(),
                );
            }
        }
        _ => errors.push(
            "runtime_metadata.k0_kittel_validation.model must be 'macrospin_larmor' or 'thin_film_in_plane'"
                .to_string(),
        ),
    }
    if validation.field_units != "A_per_m" {
        errors.push(
            "runtime_metadata.k0_kittel_validation.field_units must be 'A_per_m'".to_string(),
        );
    }
    if !(validation.relative_tolerance.is_finite()
        && validation.relative_tolerance > 0.0
        && validation.relative_tolerance <= 0.25)
    {
        errors.push(
            "runtime_metadata.k0_kittel_validation.relative_tolerance must be in (0, 0.25]"
                .to_string(),
        );
    }
    if validation.samples.len() < 3 {
        errors.push(
            "runtime_metadata.k0_kittel_validation.samples must contain at least three samples"
                .to_string(),
        );
    }
    let mut sample_indices = BTreeSet::new();
    for (index, sample) in validation.samples.iter().enumerate() {
        if !sample_indices.insert(sample.sample_index) {
            errors.push(format!(
                "runtime_metadata.k0_kittel_validation.samples[{index}].sample_index is duplicated"
            ));
        }
        if !sample.bias_field.iter().all(|value| value.is_finite())
            || vector_norm(sample.bias_field) <= 0.0
        {
            errors.push(format!(
                "runtime_metadata.k0_kittel_validation.samples[{index}].bias_field must be finite and non-zero"
            ));
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(PlanError { reasons: errors })
    }
}

fn bias_field_sweep_kittel_mapping_errors(
    sweep: &fullmag_ir::BiasFieldSweepIR,
    validation: &FemEigenK0KittelValidationIR,
) -> Vec<String> {
    let mut errors = Vec::new();
    if sweep.samples_a_per_m.len() != validation.samples.len() {
        errors.push(format!(
            concat!(
                "eigenmodes.bias_field_sweep_kittel_sample_count_mismatch: ",
                "bias_field_sweep has {} samples but k0_kittel_validation has {}; ",
                "fallback=none",
            ),
            sweep.samples_a_per_m.len(),
            validation.samples.len(),
        ));
    }
    for (position, field_a_per_m) in sweep.samples_a_per_m.iter().enumerate() {
        let Some(validation_sample) = validation.samples.get(position) else {
            continue;
        };
        if validation_sample.sample_index as usize != position {
            errors.push(format!(
                concat!(
                    "eigenmodes.bias_field_sweep_kittel_sample_index_mismatch: ",
                    "position {} has k0 sample_index {}; fallback=none",
                ),
                position, validation_sample.sample_index,
            ));
        }
        if validation_sample.bias_field != *field_a_per_m {
            errors.push(format!(
                concat!(
                    "eigenmodes.bias_field_sweep_kittel_field_mismatch: position {} ",
                    "bias_field_sweep={:?}, ",
                    "k0_kittel_validation={:?}; fallback=none",
                ),
                position, field_a_per_m, validation_sample.bias_field,
            ));
        }
    }
    errors
}

fn validate_eigen_dispersion_validation(
    validation: &FemEigenDispersionValidationIR,
) -> Result<(), PlanError> {
    let mut errors = Vec::new();
    if validation.kind != "thin_film_de_bv_low_k" {
        errors.push(
            "runtime_metadata.dispersion_validation.kind must be 'thin_film_de_bv_low_k'"
                .to_string(),
        );
    }
    if validation.analytic_model != "kalinikos_slab_n0" {
        errors.push(
            "runtime_metadata.dispersion_validation.analytic_model must be 'kalinikos_slab_n0'"
                .to_string(),
        );
    }
    if !(validation.film_thickness_m.is_finite() && validation.film_thickness_m > 0.0) {
        errors.push(
            "runtime_metadata.dispersion_validation.film_thickness_m must be finite and positive"
                .to_string(),
        );
    }
    if !(validation.max_k_rad_per_m.is_finite() && validation.max_k_rad_per_m > 0.0) {
        errors.push(
            "runtime_metadata.dispersion_validation.max_k_rad_per_m must be finite and positive"
                .to_string(),
        );
    }
    if !(validation.max_relative_error.is_finite()
        && validation.max_relative_error > 0.0
        && validation.max_relative_error <= 0.25)
    {
        errors.push(
            "runtime_metadata.dispersion_validation.max_relative_error must be in (0, 0.25]"
                .to_string(),
        );
    }
    let window = &validation.frequency_window_hz;
    if !(window.min.is_finite()
        && window.max.is_finite()
        && window.min >= 0.0
        && window.max > window.min)
    {
        errors.push(
            "runtime_metadata.dispersion_validation.frequency_window_hz must be finite, ordered, and non-negative"
                .to_string(),
        );
    }

    let m0_norm = vector_norm(validation.equilibrium_magnetization);
    let film_normal_norm = vector_norm(validation.film_normal);
    if !(m0_norm.is_finite() && m0_norm > 0.0) {
        errors.push(
            "runtime_metadata.dispersion_validation.equilibrium_magnetization must be finite and non-zero"
                .to_string(),
        );
    }
    if !(film_normal_norm.is_finite() && film_normal_norm > 0.0) {
        errors.push(
            "runtime_metadata.dispersion_validation.film_normal must be finite and non-zero"
                .to_string(),
        );
    }
    if m0_norm.is_finite()
        && m0_norm > 0.0
        && film_normal_norm.is_finite()
        && film_normal_norm > 0.0
    {
        let cos_angle = vector_dot(validation.equilibrium_magnetization, validation.film_normal)
            .abs()
            / (m0_norm * film_normal_norm);
        if cos_angle > 1.0e-6 {
            errors.push(
                "runtime_metadata.dispersion_validation.equilibrium_magnetization must be in-plane"
                    .to_string(),
            );
        }
    }

    let mut geometries = BTreeSet::new();
    for (index, scenario) in validation.scenarios.iter().enumerate() {
        match scenario.geometry.as_str() {
            "damon_eshbach" | "backward_volume" => {
                geometries.insert(scenario.geometry.as_str());
            }
            _ => errors.push(format!(
                "runtime_metadata.dispersion_validation.scenarios[{index}].geometry must be damon_eshbach or backward_volume"
            )),
        }
        if scenario.branch_id.trim().is_empty() {
            errors.push(format!(
                "runtime_metadata.dispersion_validation.scenarios[{index}].branch_id must not be empty"
            ));
        }
        if scenario.sample_indices.len() < 3 {
            errors.push(format!(
                "runtime_metadata.dispersion_validation.scenarios[{index}].sample_indices must contain at least three samples"
            ));
        }
    }
    if !(geometries.contains("damon_eshbach") && geometries.contains("backward_volume")) {
        errors.push(
            "runtime_metadata.dispersion_validation.scenarios must include both damon_eshbach and backward_volume"
                .to_string(),
        );
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(PlanError { reasons: errors })
    }
}

fn k_sampling_is_gamma_only(k_sampling: &Option<fullmag_ir::KSamplingIR>) -> bool {
    k_sampling.as_ref().is_none_or(|sampling| match sampling {
        fullmag_ir::KSamplingIR::Single { k_vector } => k_vector
            .iter()
            .all(|component| component.is_finite() && component.abs() <= 1.0e-12),
        fullmag_ir::KSamplingIR::Path { points, .. } => {
            !points.is_empty()
                && points.iter().all(|point| {
                    point
                        .k_vector
                        .iter()
                        .all(|component| component.is_finite() && component.abs() <= 1.0e-12)
                })
        }
    })
}

fn allows_k0_kittel_synthetic_demag_factor(
    validation: &Option<FemEigenK0KittelValidationIR>,
    k_sampling: &Option<fullmag_ir::KSamplingIR>,
) -> bool {
    validation.as_ref().is_some_and(|validation| {
        validation.kind == "k0_kittel_field_sweep"
            && validation.case_id.as_deref() == Some("K0-3")
            && validation.demag_kind.as_deref() == Some("synthetic_demag_factor")
            && validation.model == "thin_film_in_plane"
            && k_sampling_is_gamma_only(k_sampling)
    })
}

/// Keep the planner target boundary identical to the native Floquet Schur
/// provider.  A nearest-frequency request is a selected-only diagnostic: it
/// has one finite positive global target and does not claim a complete window
/// or spectrum.  The native provider applies the same boundary before
/// materializing the request, so the planner must not reject it earlier.
fn floquet_airbox_dynamic_demag_target_supported(target: &fullmag_ir::EigenTargetIR) -> bool {
    match target {
        fullmag_ir::EigenTargetIR::FrequencyWindow {
            frequency_min_hz,
            frequency_max_hz,
        } => {
            frequency_min_hz.is_finite()
                && frequency_max_hz.is_finite()
                && *frequency_min_hz >= 0.0
                && *frequency_max_hz > *frequency_min_hz
        }
        fullmag_ir::EigenTargetIR::Nearest { frequency_hz } => {
            frequency_hz.is_finite() && *frequency_hz > 0.0
        }
        fullmag_ir::EigenTargetIR::Lowest => false,
    }
}

/// Return whether the narrow, production-owned nonzero-k Floquet demag lane
/// is explicitly requested by the problem.  The native runner owns a bounded
/// Poisson-airbox Schur provider for this slice; all other combinations stay
/// fail-closed until their operator and runtime contracts are qualified.
fn floquet_airbox_dynamic_demag_cpu_plan_supported(
    problem: &ProblemIR,
    operator: &fullmag_ir::EigenOperatorConfigIR,
    target: &fullmag_ir::EigenTargetIR,
    _damping_policy: fullmag_ir::EigenDampingPolicyIR,
    spin_wave_bc: &fullmag_ir::SpinWaveBoundaryConditionIR,
    magnetostatic_bc: fullmag_ir::MagnetostaticBoundaryConditionIR,
    k_sampling: &Option<fullmag_ir::KSamplingIR>,
    enable_demag: bool,
    requested_demag_realization: fullmag_ir::RequestedFemDemagIR,
) -> bool {
    let nonzero_k = match k_sampling {
        Some(fullmag_ir::KSamplingIR::Single { k_vector }) => {
            k_vector.iter().all(|value| value.is_finite())
                && k_vector.iter().any(|value| value.abs() > 1.0e-12)
        }
        Some(fullmag_ir::KSamplingIR::Path { points, .. }) => {
            !points.is_empty()
                && points
                    .iter()
                    .all(|point| point.k_vector.iter().all(|value| value.is_finite()))
                && points
                    .iter()
                    .any(|point| point.k_vector.iter().any(|value| value.abs() > 1.0e-12))
        }
        None => false,
    };

    operator.include_demag
        && enable_demag
        && operator.kind.is_fem_full_tangent()
        && floquet_airbox_dynamic_demag_target_supported(target)
        && spin_wave_bc.kind() == fullmag_ir::SpinWaveBoundaryKindIR::Floquet
        && magnetostatic_bc == fullmag_ir::MagnetostaticBoundaryConditionIR::FloquetAirbox
        && nonzero_k
        && problem.backend_policy.execution_precision == ExecutionPrecision::Double
        && problem.validation_profile.execution_mode == fullmag_ir::ExecutionMode::Strict
        && !runtime_requests_cuda(problem)
        && requested_demag_realization.requires_airbox()
}

/// GPU Floquet cuDSS admission (O-2, C-2): supports explicit GPU requests and
/// auto + runtime GPU override, single-k and KPath, Nearest and FrequencyWindow
/// (including f_min == 0), all conservative Hermitian interactions, alpha >= 0
/// under Ignore, and 1st-order perturbative damping under Include.
fn floquet_airbox_dynamic_demag_gpu_plan_supported(
    problem: &ProblemIR,
    operator: &fullmag_ir::EigenOperatorConfigIR,
    target: &fullmag_ir::EigenTargetIR,
    _damping_policy: fullmag_ir::EigenDampingPolicyIR,
    spin_wave_bc: &fullmag_ir::SpinWaveBoundaryConditionIR,
    magnetostatic_bc: fullmag_ir::MagnetostaticBoundaryConditionIR,
    k_sampling: &Option<fullmag_ir::KSamplingIR>,
    enable_demag: bool,
    requested_demag_realization: fullmag_ir::RequestedFemDemagIR,
    fe_order: u32,
) -> bool {
    let requested_device = problem
        .problem_meta
        .runtime_metadata
        .get("runtime_selection")
        .and_then(|value| value.get("device"))
        .and_then(serde_json::Value::as_str);
    let runtime_device = problem
        .problem_meta
        .runtime_metadata
        .get("runtime_device_override")
        .and_then(|value| value.get("device"))
        .and_then(serde_json::Value::as_str);
    let gpu_selected = matches!(
        (requested_device, runtime_device),
        (Some("gpu" | "cuda"), _) | (None | Some("auto"), Some("gpu" | "cuda"))
    );
    let nonzero_k = match k_sampling {
        Some(fullmag_ir::KSamplingIR::Single { k_vector }) => {
            k_vector.iter().all(|value| value.is_finite())
                && k_vector.iter().any(|value| value.abs() > 1.0e-12)
        }
        Some(fullmag_ir::KSamplingIR::Path { points, .. }) => {
            !points.is_empty()
                && points
                    .iter()
                    .all(|point| point.k_vector.iter().all(|value| value.is_finite()))
                && points
                    .iter()
                    .any(|point| point.k_vector.iter().any(|value| value.abs() > 1.0e-12))
        }
        None => false,
    };
    gpu_selected
        && fe_order == 1
        && operator.include_demag
        && enable_demag
        && matches!(operator.kind, fullmag_ir::EigenOperatorIR::Full2x2)
        && floquet_airbox_dynamic_demag_target_supported(target)
        && spin_wave_bc.kind() == fullmag_ir::SpinWaveBoundaryKindIR::Floquet
        && magnetostatic_bc == fullmag_ir::MagnetostaticBoundaryConditionIR::FloquetAirbox
        && nonzero_k
        && problem.backend_policy.execution_precision == ExecutionPrecision::Double
        && problem.validation_profile.execution_mode == fullmag_ir::ExecutionMode::Strict
        && requested_demag_realization.requires_airbox()
}

/// Validate that all local interaction parameters on the shared-domain Floquet
/// operator are finite and well-formed (C-2 unifies all conservative interactions:
/// spatial Aex/Ms, Ku1/Ku2, Kc1..3 + nodal fields, bulk/interfacial DMI + nodal
/// fields, surface anisotropy Ks, and damping).
fn first_unsupported_floquet_airbox_local_interaction(
    material: &fullmag_ir::MaterialIR,
    interfacial_dmi: Option<f64>,
    bulk_dmi: Option<f64>,
    _spin_wave_bc: &fullmag_ir::SpinWaveBoundaryConditionIR,
    _allow_uniform_ku1: bool,
) -> Option<&'static str> {
    let all_scalar_anisotropy_finite = [
        material.uniaxial_anisotropy,
        material.uniaxial_anisotropy_k2,
        material.cubic_anisotropy_kc1,
        material.cubic_anisotropy_kc2,
        material.cubic_anisotropy_kc3,
    ]
    .into_iter()
    .flatten()
    .all(f64::is_finite);
    let all_nodal_anisotropy_finite = [
        &material.ku_field,
        &material.ku2_field,
        &material.kc1_field,
        &material.kc2_field,
        &material.kc3_field,
    ]
    .into_iter()
    .flatten()
    .flatten()
    .all(|v| v.is_finite());
    if !all_scalar_anisotropy_finite || !all_nodal_anisotropy_finite {
        return Some("non-finite anisotropy");
    }
    if material
        .a_field
        .as_ref()
        .is_some_and(|values| values.iter().any(|v| !v.is_finite() || *v < 0.0))
    {
        return Some("invalid exchange stiffness field");
    }
    if interfacial_dmi.is_some_and(|v| !v.is_finite())
        || bulk_dmi.is_some_and(|v| !v.is_finite())
        || material
            .dind_field
            .as_ref()
            .is_some_and(|values| values.iter().any(|v| !v.is_finite()))
        || material
            .dbulk_field
            .as_ref()
            .is_some_and(|values| values.iter().any(|v| !v.is_finite()))
    {
        return Some("non-finite DMI");
    }
    None
}

fn vector_dot(lhs: [f64; 3], rhs: [f64; 3]) -> f64 {
    lhs[0] * rhs[0] + lhs[1] * rhs[1] + lhs[2] * rhs[2]
}

fn vector_norm(value: [f64; 3]) -> f64 {
    vector_dot(value, value).sqrt()
}

fn requested_fem_demag_realization(problem: &ProblemIR) -> fullmag_ir::RequestedFemDemagIR {
    problem
        .energy_terms
        .iter()
        .find_map(|term| match term {
            EnergyTermIR::Demag { realization } => Some(realization.normalized()),
            _ => None,
        })
        .unwrap_or(fullmag_ir::RequestedFemDemagIR::Auto)
}

fn validate_fem_demag_accuracy_contract(
    problem: &ProblemIR,
    mesh: &fullmag_ir::MeshIR,
    resolved_demag: Option<fullmag_ir::ResolvedFemDemagIR>,
) -> Result<(), PlanError> {
    const KEY: &str = "fem_demag_accuracy_contract";
    const SCHEMA: &str = "fullmag.fem.demag_accuracy.v1";

    let Some(raw) = problem.problem_meta.runtime_metadata.get(KEY) else {
        return Ok(());
    };
    let Some(contract) = raw.as_object() else {
        return Err(PlanError {
            reasons: vec![format!("runtime_metadata.{KEY} must be an object")],
        });
    };
    let allowed_keys = BTreeSet::from([
        "schema_version",
        "profile",
        "required_potential_order",
        "required_topology",
    ]);
    let unknown_keys = contract
        .keys()
        .filter(|key| !allowed_keys.contains(key.as_str()))
        .cloned()
        .collect::<Vec<_>>();
    if !unknown_keys.is_empty() {
        return Err(PlanError {
            reasons: vec![format!(
                "runtime_metadata.{KEY} contains unsupported keys: {}",
                unknown_keys.join(", ")
            )],
        });
    }

    let schema = contract
        .get("schema_version")
        .and_then(serde_json::Value::as_str);
    if schema != Some(SCHEMA) {
        return Err(PlanError {
            reasons: vec![format!(
                "runtime_metadata.{KEY}.schema_version must be '{SCHEMA}'"
            )],
        });
    }
    let profile = contract
        .get("profile")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if profile.is_none() {
        return Err(PlanError {
            reasons: vec![format!(
                "runtime_metadata.{KEY}.profile must be a non-empty string"
            )],
        });
    }
    if contract
        .get("required_potential_order")
        .and_then(serde_json::Value::as_u64)
        != Some(2)
    {
        return Err(PlanError {
            reasons: vec![format!(
                "runtime_metadata.{KEY}.required_potential_order must be 2 for schema v1"
            )],
        });
    }
    if contract
        .get("required_topology")
        .and_then(serde_json::Value::as_str)
        != Some("all_tet")
    {
        return Err(PlanError {
            reasons: vec![format!(
                "runtime_metadata.{KEY}.required_topology must be 'all_tet' for schema v1"
            )],
        });
    }
    if !resolved_demag.is_some_and(|realization| realization.is_poisson()) {
        return Err(PlanError {
            reasons: vec![format!(
                "fem_demag_accuracy_contract_failed: profile={} requires Poisson airbox demag",
                profile.expect("validated above")
            )],
        });
    }

    let non_tet_count = mesh
        .cells
        .types
        .iter()
        .filter(|cell_type| !matches!(cell_type, fullmag_ir::FemCellTypeIR::Tet4))
        .count();
    if non_tet_count != 0 {
        return Err(PlanError {
            reasons: vec![format!(
                "fem_demag_accuracy_contract_failed: profile={} requires all_tet for independent P2 potential; non_tet_cells={non_tet_count}",
                profile.expect("validated above")
            )],
        });
    }
    Ok(())
}

#[cfg(test)]
mod fem_demag_accuracy_contract_tests {
    use super::*;

    fn problem_with_contract() -> ProblemIR {
        let mut problem = ProblemIR::bootstrap_example();
        problem.problem_meta.runtime_metadata.insert(
            "fem_demag_accuracy_contract".to_string(),
            serde_json::json!({
                "schema_version": "fullmag.fem.demag_accuracy.v1",
                "profile": "mumax3_sp4_v1",
                "required_potential_order": 2,
                "required_topology": "all_tet",
            }),
        );
        problem
    }

    fn tet_mesh() -> fullmag_ir::MeshIR {
        fullmag_ir::MeshIR {
            quadratic_geometry: None,
            mesh_name: "demag-accuracy-contract".to_string(),
            nodes: vec![
                [0.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, 0.0, 1.0],
            ],
            cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3]]),
            element_markers: vec![1],
            facets: fullmag_ir::FemFacetConnectivityIR::empty(),
            boundary_markers: Vec::new(),
            periodic_boundary_pairs: Vec::new(),
            periodic_node_pairs: Vec::new(),
            per_domain_quality: std::collections::HashMap::new(),
        }
    }

    #[test]
    fn p2_accuracy_contract_accepts_nonperiodic_all_tet_poisson() {
        validate_fem_demag_accuracy_contract(
            &problem_with_contract(),
            &tet_mesh(),
            Some(fullmag_ir::ResolvedFemDemagIR::PoissonRobin),
        )
        .expect("nonperiodic all-tet Poisson must satisfy the P2 contract");
    }

    #[test]
    fn p2_accuracy_contract_accepts_periodic_all_tet_poisson() {
        let mut mesh = tet_mesh();
        mesh.periodic_node_pairs.push(fullmag_ir::MeshPeriodicNodePairIR {
            pair_id: "x_seam".to_string(),
            node_a: 0,
            node_b: 1,
        });
        validate_fem_demag_accuracy_contract(
            &problem_with_contract(),
            &mesh,
            Some(fullmag_ir::ResolvedFemDemagIR::PoissonRobin),
        )
        .expect("periodic all-tet Poisson resolves to P2 and must satisfy the P2 contract");
    }

    #[test]
    fn p2_accuracy_contract_rejects_pyramid_before_native_downgrade() {
        let mut mesh = tet_mesh();
        mesh.nodes.push([1.0, 1.0, 0.0]);
        mesh.cells = fullmag_ir::FemConnectivityIR {
            types: vec![fullmag_ir::FemCellTypeIR::Pyramid5],
            offsets: vec![0, 5],
            nodes: vec![0, 1, 4, 2, 3],
            global_ordinals: vec![0],
            mesh_parts: vec![fullmag_ir::FemCellMeshPartIR::Magnetic],
        };
        let error = validate_fem_demag_accuracy_contract(
            &problem_with_contract(),
            &mesh,
            Some(fullmag_ir::ResolvedFemDemagIR::PoissonRobin),
        )
        .expect_err("a pyramid must not silently lower a required P2 solve to P1");
        assert!(error.reasons.iter().any(|reason| {
            reason.contains("fem_demag_accuracy_contract_failed")
                && reason.contains("requires all_tet")
                && reason.contains("non_tet_cells=1")
        }));
    }

    #[test]
    fn p2_accuracy_contract_rejects_non_poisson_demag() {
        let error = validate_fem_demag_accuracy_contract(
            &problem_with_contract(),
            &tet_mesh(),
            Some(fullmag_ir::ResolvedFemDemagIR::FredkinKoehler),
        )
        .expect_err("the P2 airbox contract must not be attached to FEM/BEM");
        assert!(error
            .reasons
            .iter()
            .any(|reason| reason.contains("requires Poisson airbox demag")));
    }
}

// Check this explicit strategy before routing studies that do not consume the Poisson policy.
pub(crate) fn validate_cudss_fp32_request(problem: &ProblemIR) -> Result<(), PlanError> {
    let Some(policy) = problem
        .backend_policy
        .discretization_hints
        .as_ref()
        .and_then(|hints| hints.fem.as_ref())
        .and_then(|fem| fem.demag_solver_policy.as_ref())
        .filter(|policy| policy.gpu_strategy.trim().eq_ignore_ascii_case("cudss_fp32"))
    else {
        return Ok(());
    };

    // A launcher override or a narrowed auto profile is not an explicit GPU request.
    let metadata = &problem.problem_meta.runtime_metadata;
    let explicit_gpu = metadata.get("runtime_selection").is_some_and(|selection| {
        matches!(selection["device"].as_str(), Some("gpu" | "cuda"))
            && selection.get("backend").is_none_or(|value| value == "fem")
            && selection.get("execution_mode").is_none_or(|value| value == "strict")
            && selection.get("execution_precision").is_none_or(|value| value == "double")
            && selection.get("precision").is_none_or(|value| value == "double")
    });
    let bound_gpu = metadata.get("execution_materialization").is_none_or(|binding| {
        binding["requested"]["device"] == "gpu" && binding["requested"]["backend"] == "fem"
    });
    if problem.backend_policy.requested_backend != BackendTarget::Fem
        || !explicit_gpu
        || !bound_gpu
        || problem.backend_policy.execution_precision != ExecutionPrecision::Double
        || problem.validation_profile.execution_mode != fullmag_ir::ExecutionMode::Strict
        || !matches!(
            problem.study,
            fullmag_ir::StudyIR::TimeEvolution { .. } | fullmag_ir::StudyIR::Relaxation { .. }
        )
        || !problem.energy_terms.iter().any(|term| {
            matches!(term, EnergyTermIR::Demag { realization } if realization.requires_airbox())
        })
    {
        return Err(PlanError {
            reasons: vec![format!(
                "gpu_strategy='{}' requires explicit FEM GPU, strict mode, precision='double' and Poisson airbox demag for time evolution or relaxation. No fallback is allowed.",
                policy.gpu_strategy
            )],
        });
    }
    Ok(())
}

fn fem_single_precision_rejection(requested_cuda: bool, context: &str) -> String {
    if requested_cuda {
        format!(
            "execution_precision='single' is not executable in the {context} GPU path; single-precision CUDA kernels are not yet implemented"
        )
    } else {
        format!(
            "execution_precision='single' is not executable in the {context} CPU path; current FEM CPU execution supports only 'double'"
        )
    }
}

fn periodic_axis_from_label(value: &str) -> Option<usize> {
    let normalized = value.trim().to_ascii_lowercase().replace('-', "_");
    if normalized.starts_with("x") {
        Some(0)
    } else if normalized.starts_with("y") {
        Some(1)
    } else if normalized.starts_with("z") {
        Some(2)
    } else {
        None
    }
}

fn periodic_boundary_axes(mesh: &fullmag_ir::MeshIR) -> BTreeSet<usize> {
    let mut axes = BTreeSet::new();
    for pair in &mesh.periodic_boundary_pairs {
        if let Some(axis) = pair
            .axis_hint
            .as_deref()
            .and_then(periodic_axis_from_label)
            .or_else(|| periodic_axis_from_label(&pair.pair_id))
        {
            axes.insert(axis);
            continue;
        }
        if let Some(translation) = pair.translation {
            let mut dominant_axis = None;
            let mut dominant_abs = 0.0;
            for (axis, value) in translation.iter().enumerate() {
                let abs_value = value.abs();
                if abs_value > dominant_abs {
                    dominant_abs = abs_value;
                    dominant_axis = Some(axis);
                }
            }
            if dominant_abs > 0.0 {
                if let Some(axis) = dominant_axis {
                    axes.insert(axis);
                }
            }
        }
    }
    axes
}

fn requested_problem_pbc_axes(problem: &ProblemIR) -> BTreeSet<usize> {
    let mut axes = BTreeSet::new();
    if let Some(pbc) = &problem.pbc {
        for (axis, boundary) in pbc.axes.iter().enumerate() {
            if *boundary == fullmag_ir::AxisBoundary::Periodic {
                axes.insert(axis);
            }
        }
    }
    axes
}

fn axis_set_label(axes: &BTreeSet<usize>) -> String {
    if axes.is_empty() {
        return "none".to_string();
    }
    axes.iter()
        .map(|axis| match axis {
            0 => "x",
            1 => "y",
            2 => "z",
            _ => "?",
        })
        .collect::<Vec<_>>()
        .join(",")
}

fn resolve_fem_magnetoelastic_plan(
    problem: &ProblemIR,
) -> Result<Option<(FemMagnetoelasticPlanIR, FemMechanicalPlanIR)>, PlanError> {
    if problem.study.disables_mechanics() { return Ok(None); }
    let mut terms = problem.energy_terms.iter().filter_map(|term| {
        if let EnergyTermIR::Magnetoelastic { body, law, .. } = term {
            Some((body.as_str(), law.as_str()))
        } else {
            None
        }
    });
    let Some((body_name, law_name)) = terms.next() else {
        return Ok(None);
    };
    if terms.next().is_some() {
        return Err(PlanError {
            reasons: vec![
                "current native FEM prescribed-strain magnetoelastic path supports exactly one Magnetoelastic energy term"
                    .to_string(),
            ],
        });
    }

    match problem.study.mechanics() {
        Some(fullmag_ir::MechanicsIR::QuasistaticElasticity { .. }) => {
            return Err(PlanError {
                reasons: vec![
                    "FEM quasistatic magnetoelasticity is not executable yet; current native FEM supports only prescribed-strain magnetoelastic coupling"
                        .to_string(),
                ],
            });
        }
        Some(fullmag_ir::MechanicsIR::Elastodynamics { .. }) => {
            return Err(PlanError {
                reasons: vec![
                    "FEM elastodynamic magnetoelasticity is not executable yet; current native FEM supports only prescribed-strain magnetoelastic coupling"
                        .to_string(),
                ],
            });
        }
        Some(fullmag_ir::MechanicsIR::Disabled) => return Ok(None),
        Some(fullmag_ir::MechanicsIR::PrescribedStrain) | None => {}
    }

    let prescribed_strain = problem.mechanical_loads.iter().find_map(|load| {
        if let MechanicalLoadIR::PrescribedStrain { strain } = load {
            Some(*strain)
        } else {
            None
        }
    });
    let Some(prescribed_strain) = prescribed_strain else {
        return Err(PlanError {
            reasons: vec![
                "current native FEM magnetoelastic execution requires MechanicalLoadIR::PrescribedStrain; quasistatic/dynamic mechanics are not executable yet"
                    .to_string(),
            ],
        });
    };

    let Some(body) = problem
        .elastic_bodies
        .iter()
        .find(|candidate| candidate.name == body_name)
        .cloned()
    else {
        return Err(PlanError {
            reasons: vec![format!(
                "Magnetoelastic references unknown elastic body '{body_name}'"
            )],
        });
    };
    let Some(elastic_material) = problem
        .elastic_materials
        .iter()
        .find(|candidate| candidate.name == body.elastic_material)
        .cloned()
    else {
        return Err(PlanError {
            reasons: vec![format!(
                "Magnetoelastic elastic body '{}' references unknown elastic material '{}'",
                body.name, body.elastic_material
            )],
        });
    };
    let Some(law_ir) = problem
        .magnetostriction_laws
        .iter()
        .find(|law| law.name() == law_name)
        .cloned()
    else {
        return Err(PlanError {
            reasons: vec![format!(
                "Magnetoelastic references unknown magnetostriction law '{law_name}'"
            )],
        });
    };
    let (b1, b2) = match &law_ir {
        MagnetostrictionLawIR::Cubic { b1, b2, .. } => (*b1, *b2),
        MagnetostrictionLawIR::Isotropic { lambda_s, .. } => {
            return Err(PlanError {
                reasons: vec![format!(
                    "isotropic magnetostriction (lambda_s={lambda_s}) is not executable for FEM without a physically justified B1/B2 mapping; refusing lossy fallback"
                )],
            });
        }
        MagnetostrictionLawIR::Hexagonal { name, .. } => {
            return Err(PlanError {
                reasons: vec![format!(
                    "hexagonal magnetostriction law '{name}' is not executable in legacy one-way prescribed-strain FEM; requires v2 multidomain magnetoelastic planner"
                )],
            });
        }
    };
    Ok(Some((
        FemMagnetoelasticPlanIR {
            b1,
            b2,
            prescribed_strain: Some(prescribed_strain),
        },
        FemMechanicalPlanIR {
            mode: FemMechanicalModeIR::PrescribedStrain,
            mech_object_ids: vec![body.name.clone()],
            body,
            elastic_material,
            magnetostriction_law: law_ir,
            boundary_conditions: problem.mechanical_bcs.clone(),
            loads: problem.mechanical_loads.clone(),
            same_mesh_only: true,
            max_picard_iterations: None,
            picard_tolerance: None,
            mechanical_dt: None,
            rho_inf: None,
            materials_voigt_lab: Vec::new(),
            acoustic_drives: Vec::new(),
            time_scheme: fullmag_ir::FemMechanicalTimeSchemeIR::PrescribedStrain,
            requested_linear_solver: fullmag_ir::FemMechanicalSolverKindIR::Auto,
            resolved_linear_solver: fullmag_ir::FemMechanicalSolverKindIR::ExplicitLumpedMass,
            use_mitc6_ans_eas: false,
            use_b_bar_sri: false,
            exclude_air_elements: true,
            free_component_count: 0,
            expected_rbm_nullspace_dim: 0,
            thermal_temperature_k: 0.0,
            thermal_rng_seed: 0,
            absorbing_boundaries: Vec::new(),
            displacement_order: 1,
            use_taylor_hood_p2_p1: false,
            mechanical_interfaces: Vec::new(),
            kinematics: fullmag_ir::ElasticKinematicsIR::SmallStrain,
            nonlinear_solver: None,
            has_piezoelectricity: false,
            electric_bcs: Vec::new(),
            floating_electrode_count: 0,
            unpinned_piezo_component_count: 0,
            potential_order: 1,
        },
    )))
}

fn geometry_to_object_id_map(
    magnet_entries: &[crate::mesh::MagnetPlanningEntry],
) -> BTreeMap<&str, &str> {
    magnet_entries
        .iter()
        .map(|entry| (entry.geometry_name.as_str(), entry.magnet_name.as_str()))
        .collect()
}

fn geometry_to_object_id_map_with_solids<'a>(
    problem: &'a ProblemIR,
    magnet_entries: &'a [crate::mesh::MagnetPlanningEntry],
) -> BTreeMap<&'a str, &'a str> {
    let mut map = geometry_to_object_id_map(magnet_entries);
    let has_tier2_spin_transport = problem.spin_transport_modules.iter().any(|module| {
        module.solver.operator_version == crate::spin_transport::FEM_TIER2_BROKEN_H1_OPERATOR_VERSION
    });
    if crate::mechanics::problem_has_v2_mechanics(problem) || has_tier2_spin_transport {
        for obj in &problem.physics_objects {
            map.entry(obj.geometry_id.as_str())
                .or_insert(obj.object_id.as_str());
            map.entry(obj.name.as_str())
                .or_insert(obj.object_id.as_str());
            map.entry(obj.object_id.as_str())
                .or_insert(obj.object_id.as_str());
        }
    }
    if has_tier2_spin_transport {
        for module in &problem.spin_transport_modules {
            for region in &module.domain {
                map.entry(region.object_id.as_str())
                    .or_insert(region.object_id.as_str());
            }
        }
        for current_module in &problem.current_modules {
            if let fullmag_ir::CurrentModuleIR::CurrentTransport {
                definition: Some(def),
                ..
            } = current_module
            {
                for region in &def.domain {
                    map.entry(region.object_id.as_str())
                        .or_insert(region.object_id.as_str());
                }
            }
        }
    }
    map
}

fn plan_object_ids_match(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    let clean_a = a.strip_suffix("_geom").unwrap_or(a);
    let clean_b = b.strip_suffix("_geom").unwrap_or(b);
    clean_a == clean_b
}

fn remap_segment_object_ids(
    segments: &[fullmag_ir::FemObjectSegmentIR],
    geometry_to_object_id: &BTreeMap<&str, &str>,
) -> Result<Vec<fullmag_ir::FemObjectSegmentIR>, PlanError> {
    segments
        .iter()
        .map(|segment| {
            if segment.object_id == AIR_OBJECT_SEGMENT_ID {
                return Ok(segment.clone());
            }
            let seg_id = segment.object_id.as_str();
            // Authored shared-domain segments carry a stable object ID and a
            // separate geometry ID. Only the latter names the planner input.
            let mut mapped_object_id = segment
                .geometry_id
                .as_deref()
                .and_then(|geometry_id| geometry_to_object_id.get(geometry_id).copied())
                .or_else(|| geometry_to_object_id.get(seg_id).copied());
            if mapped_object_id.is_none() && seg_id.ends_with("_geom") {
                mapped_object_id = geometry_to_object_id
                    .get(&seg_id[..seg_id.len() - 5])
                    .copied();
            }
            if mapped_object_id.is_none() {
                mapped_object_id =
                    geometry_to_object_id
                        .iter()
                        .find_map(|(geometry_id, object_id)| {
                            if plan_object_ids_match(seg_id, geometry_id)
                                || plan_object_ids_match(seg_id, object_id)
                            {
                                Some(*object_id)
                            } else {
                                None
                            }
                        });
            }
            let Some(mapped_object_id) = mapped_object_id else {
                return Err(PlanError {
                    reasons: vec![format!(
                        "FEM object segment '{}' does not map to any magnet/object id",
                        segment.object_id
                    )],
                });
            };
            Ok(fullmag_ir::FemObjectSegmentIR {
                object_id: mapped_object_id.to_string(),
                geometry_id: segment
                    .geometry_id
                    .clone()
                    .or_else(|| Some(segment.object_id.clone())),
                node_start: segment.node_start,
                node_count: segment.node_count,
                element_start: segment.element_start,
                element_count: segment.element_count,
                boundary_face_start: segment.boundary_face_start,
                boundary_face_count: segment.boundary_face_count,
            })
        })
        .collect()
}

#[test]
fn fem_segment_remap_accepts_authored_geometry_with_a_distinct_object_id() {
    let magnetic = fullmag_ir::FemObjectSegmentIR {
        object_id: "pt-co-ir-disk-abc".into(),
        geometry_id: Some("Pt-Co-Ir disk_geom".into()),
        node_start: 1,
        node_count: 4,
        element_start: 2,
        element_count: 1,
        boundary_face_start: 3,
        boundary_face_count: 2,
    };
    let air = fullmag_ir::FemObjectSegmentIR {
        object_id: AIR_OBJECT_SEGMENT_ID.into(),
        geometry_id: None,
        ..magnetic.clone()
    };
    let objects = BTreeMap::from([("Pt-Co-Ir disk_geom", "Pt-Co-Ir disk")]);

    let expected = fullmag_ir::FemObjectSegmentIR {
        object_id: "Pt-Co-Ir disk".into(),
        ..magnetic.clone()
    };
    let mapped = remap_segment_object_ids(&[magnetic, air.clone()], &objects).unwrap();
    assert_eq!(mapped, vec![expected, air]);
}

fn segment_matches_magnet_entry(
    segment: &fullmag_ir::FemObjectSegmentIR,
    entry: &MagnetPlanningEntry,
) -> bool {
    plan_object_ids_match(&segment.object_id, &entry.geometry_name)
        || plan_object_ids_match(&segment.object_id, &entry.magnet_name)
        || segment
            .geometry_id
            .as_deref()
            .map(|geometry_id| plan_object_ids_match(geometry_id, &entry.geometry_name))
            .unwrap_or(false)
}

fn segment_node_indices_from_parts(
    mesh_parts: &[fullmag_ir::FemMeshPartIR],
    segment: &fullmag_ir::FemObjectSegmentIR,
) -> Option<Vec<usize>> {
    let matching_part = segment
        .geometry_id
        .as_deref()
        .and_then(|segment_geometry_id| {
            mesh_parts.iter().find(|part| {
                part.role == fullmag_ir::FemMeshPartRole::MagneticObject
                    && part.geometry_id.as_deref().is_some_and(|part_geometry_id| {
                        plan_object_ids_match(part_geometry_id, segment_geometry_id)
                    })
                    && !part.node_indices.is_empty()
            })
        })
        .or_else(|| {
            mesh_parts.iter().find(|part| {
                part.role == fullmag_ir::FemMeshPartRole::MagneticObject
                    && part
                        .object_id
                        .as_deref()
                        .is_some_and(|id| plan_object_ids_match(id, segment.object_id.as_str()))
                    && !part.node_indices.is_empty()
            })
        });

    matching_part.map(|part| {
        part.node_indices
            .iter()
            .map(|index| *index as usize)
            .collect()
    })
}

fn segment_node_indices(
    mesh_parts: &[fullmag_ir::FemMeshPartIR],
    segment: &fullmag_ir::FemObjectSegmentIR,
    total_nodes: usize,
) -> Result<Vec<usize>, PlanError> {
    if let Some(indices) = segment_node_indices_from_parts(mesh_parts, segment) {
        if let Some(index) = indices.iter().copied().find(|index| *index >= total_nodes) {
            return Err(PlanError {
                reasons: vec![format!(
                    "FEM object segment '{}' references node index {} outside mesh node count {}",
                    segment.object_id, index, total_nodes
                )],
            });
        }
        return Ok(indices);
    }

    let start = segment.node_start as usize;
    let end = start.saturating_add(segment.node_count as usize);
    if end > total_nodes {
        return Err(PlanError {
            reasons: vec![format!(
                "FEM object segment '{}' node range {}..{} exceeds mesh node count {}",
                segment.object_id, start, end, total_nodes
            )],
        });
    }
    Ok((start..end).collect())
}

fn materialize_fem_spin_torque_target_masks(
    target: &fullmag_ir::RegionRefIR,
    problem: &ProblemIR,
    magnet_entries: &[MagnetPlanningEntry],
    mesh: &fullmag_ir::MeshIR,
    object_segments: &[fullmag_ir::FemObjectSegmentIR],
) -> Result<(Vec<bool>, Vec<bool>), PlanError> {
    if let Some(region_id) = target.region_id.as_deref() {
        return Err(PlanError {
            reasons: vec![format!(
                "FEM spin-torque target region_id '{region_id}' is fail_closed until an exact FEM object-region realization is available"
            )],
        });
    }
    let entry_index = magnet_entry_index_for_reference(
        problem,
        magnet_entries,
        &target.object_id,
        "FEM spin-torque target object_id",
    )?
    .ok_or_else(|| PlanError {
        reasons: vec![format!(
            "FEM spin-torque target object_id '{}' is not present in the resolved magnetic mesh",
            target.object_id
        )],
    })?;
    let entry = &magnet_entries[entry_index];
    // Segment IDs are canonicalized to magnet names by remap_segment_object_ids.
    // Match that canonical key only; stable-ID or geometry aliases here could
    // accidentally select another magnet whose label equals the target ID.
    let matching = object_segments
        .iter()
        .filter(|segment| {
            segment.object_id != AIR_OBJECT_SEGMENT_ID && segment.object_id == entry.magnet_name
        })
        .collect::<Vec<_>>();
    if matching.is_empty() {
        return Err(PlanError {
            reasons: vec![format!(
                "FEM spin-torque target object_id '{}' is not present in the resolved magnetic mesh",
                target.object_id
            )],
        });
    }

    let mut node_mask = vec![false; mesh.nodes.len()];
    let mut element_mask = vec![false; mesh.cell_count()];
    for segment in matching {
        let start = segment.element_start as usize;
        let end = start.saturating_add(segment.element_count as usize);
        if end > mesh.cell_count() {
            return Err(PlanError {
                reasons: vec![format!(
                    "FEM spin-torque target object '{}' element range {}..{} exceeds mesh element count {}",
                    target.object_id, start, end, mesh.cell_count()
                )],
            });
        }
        element_mask[start..end].fill(true);
        for node in segment_element_node_indices(mesh, segment)? {
            node_mask[node] = true;
        }
    }
    if !node_mask.iter().any(|selected| *selected) || !element_mask.iter().any(|selected| *selected)
    {
        return Err(PlanError {
            reasons: vec![format!(
                "FEM spin-torque target object_id '{}' selects no magnetic nodes or elements",
                target.object_id
            )],
        });
    }
    Ok((node_mask, element_mask))
}

#[cfg(test)]
mod spin_torque_target_tests {
    use super::*;

    fn problem_and_entries() -> (ProblemIR, Vec<MagnetPlanningEntry>) {
        let mut problem = ProblemIR::bootstrap_example();
        let mut free = problem.magnets[0].clone();
        free.name = "free layer".to_string();
        free.object_id = Some("free".to_string());
        free.region = "free layer".to_string();
        let mut fixed = free.clone();
        fixed.name = "fixed layer".to_string();
        fixed.object_id = Some("fixed".to_string());
        fixed.region = "fixed layer".to_string();
        problem.magnets = vec![free.clone(), fixed.clone()];
        let entry = |magnet_name: &str,
                     geometry_name: &str,
                     initial_magnetization: Option<fullmag_ir::InitialMagnetizationIR>| {
            MagnetPlanningEntry {
                magnet_name: magnet_name.to_string(),
                geometry_name: geometry_name.to_string(),
                object_translation: [0.0; 3],
                texture_region_center_object: None,
                texture_target_bounds_extent: None,
                initial_magnetization,
            }
        };
        let entries = vec![
            entry(
                &free.name,
                "free layer_geom",
                free.initial_magnetization.clone(),
            ),
            entry(
                &fixed.name,
                "fixed layer_geom",
                fixed.initial_magnetization.clone(),
            ),
        ];
        (problem, entries)
    }

    fn mesh_with_two_tets() -> fullmag_ir::MeshIR {
        fullmag_ir::MeshIR {
            quadratic_geometry: None,
            mesh_name: "two-disjoint-tets".to_string(),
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
            element_markers: vec![1, 2],
            facets: fullmag_ir::FemFacetConnectivityIR::empty(),
            boundary_markers: Vec::new(),
            periodic_boundary_pairs: Vec::new(),
            periodic_node_pairs: Vec::new(),
            per_domain_quality: std::collections::HashMap::new(),
        }
    }

    fn segment(
        object_id: &str,
        node_start: u32,
        node_count: u32,
        element_start: u32,
        element_count: u32,
    ) -> fullmag_ir::FemObjectSegmentIR {
        fullmag_ir::FemObjectSegmentIR {
            object_id: object_id.to_string(),
            geometry_id: None,
            node_start,
            node_count,
            element_start,
            element_count,
            boundary_face_start: 0,
            boundary_face_count: 0,
        }
    }

    #[test]
    fn fem_spin_torque_object_target_materializes_node_and_element_masks() {
        let target = fullmag_ir::RegionRefIR {
            object_id: "free".to_string(),
            region_id: None,
        };
        let (problem, entries) = problem_and_entries();
        let segments = vec![
            segment("fixed layer", 4, 4, 1, 1),
            segment("free layer", 0, 4, 0, 1),
        ];
        let mesh = mesh_with_two_tets();

        let (nodes, elements) = materialize_fem_spin_torque_target_masks(
            &target, &problem, &entries, &mesh, &segments,
        )
        .expect("stable ID resolves to the renamed magnet only");

        assert_eq!(
            nodes,
            vec![true, true, true, true, false, false, false, false]
        );
        assert_eq!(elements, vec![true, false]);
    }

    #[test]
    fn fem_spin_torque_target_rejects_name_and_geom_alias_collisions() {
        let (mut problem, mut entries) = problem_and_entries();
        problem.magnets[1].name = "free".to_string();
        entries[1].magnet_name = "free".to_string();
        let name_collision = magnet_entry_index_for_reference(
            &problem,
            &entries,
            "free",
            "FEM spin-torque target object_id",
        )
        .expect_err("stable ID cannot collide with another magnet label");
        assert!(name_collision.reasons[0].contains("ambiguous across FEM magnets"));

        let (problem, mut entries) = problem_and_entries();
        entries[1].geometry_name = "free_geom".to_string();
        let suffix_collision = magnet_entry_index_for_reference(
            &problem,
            &entries,
            "free",
            "FEM spin-torque target object_id",
        )
        .expect_err("stable ID cannot collide with another magnet's _geom alias");
        assert!(suffix_collision.reasons[0].contains("ambiguous across FEM magnets"));

        let (mut duplicate_label, mut entries) = problem_and_entries();
        duplicate_label.magnets[1].name = "free layer".to_string();
        entries[1].magnet_name = "free layer".to_string();
        let duplicate_label = magnet_entry_index_for_reference(
            &duplicate_label,
            &entries,
            "free",
            "FEM spin-torque target object_id",
        )
        .expect_err("canonical segment labels must be unique");
        assert!(duplicate_label.reasons[0].contains("duplicate canonical FEM magnet label"));

        let (mut suffix_stable_id, unambiguous_entries) = problem_and_entries();
        suffix_stable_id.magnets[1].object_id = Some("free_geom".to_string());
        assert_eq!(
            magnet_entry_index_for_reference(
                &suffix_stable_id,
                &unambiguous_entries,
                "free",
                "FEM spin-torque target object_id",
            )
            .expect("stable IDs are compared exactly"),
            Some(0)
        );
    }

    #[test]
    fn fem_spin_torque_target_keeps_air_false_for_zero_air_marker() {
        let target = fullmag_ir::RegionRefIR {
            object_id: "free".to_string(),
            region_id: None,
        };
        let (problem, entries) = problem_and_entries();
        let mut mesh = mesh_with_two_tets();
        mesh.element_markers = vec![1, 0];
        let segments = vec![
            segment("free layer", 0, 4, 0, 1),
            segment(AIR_OBJECT_SEGMENT_ID, 4, 4, 1, 1),
        ];

        let (nodes, elements) = materialize_fem_spin_torque_target_masks(
            &target, &problem, &entries, &mesh, &segments,
        )
        .expect("stable magnetic target in a mesh with an air element");

        assert_eq!(nodes, vec![true, true, true, true, false, false, false, false]);
        assert_eq!(elements, vec![true, false]);
    }

    #[test]
    fn fem_spin_torque_region_target_fails_closed_without_region_realization() {
        let target = fullmag_ir::RegionRefIR {
            object_id: "free".to_string(),
            region_id: Some("contact".to_string()),
        };
        let (problem, entries) = problem_and_entries();
        let mesh = mesh_with_two_tets();
        let err = materialize_fem_spin_torque_target_masks(
            &target,
            &problem,
            &entries,
            &mesh,
            &[segment("free layer", 0, 4, 0, 1)],
        )
        .expect_err("FEM region target must not broaden silently to its object");
        assert!(err.reasons.iter().any(|reason| {
            reason.contains("region_id 'contact'") && reason.contains("fail_closed")
        }));
    }
}

fn segment_element_node_indices(
    mesh: &fullmag_ir::MeshIR,
    segment: &fullmag_ir::FemObjectSegmentIR,
) -> Result<Vec<usize>, PlanError> {
    let element_start = segment.element_start as usize;
    let element_end = element_start.saturating_add(segment.element_count as usize);
    if element_end > mesh.cell_count() {
        return Err(PlanError {
            reasons: vec![format!(
                "FEM object segment '{}' element range {}..{} exceeds mesh element count {}",
                segment.object_id,
                element_start,
                element_end,
                mesh.cell_count()
            )],
        });
    }

    let mut indices = (element_start..element_end)
        .filter_map(|index| mesh.cells.item_nodes(index))
        .flat_map(|element| element.iter().copied())
        .map(|index| index as usize)
        .collect::<Vec<_>>();
    indices.sort_unstable();
    indices.dedup();
    if let Some(index) = indices
        .iter()
        .copied()
        .find(|index| *index >= mesh.nodes.len())
    {
        return Err(PlanError {
            reasons: vec![format!(
                "FEM object segment '{}' references node index {} outside mesh node count {}",
                segment.object_id,
                index,
                mesh.nodes.len()
            )],
        });
    }
    Ok(indices)
}

fn domain_initial_node_indices(
    mesh: &fullmag_ir::MeshIR,
    mesh_parts: &[fullmag_ir::FemMeshPartIR],
    segment: &fullmag_ir::FemObjectSegmentIR,
) -> Result<Vec<usize>, PlanError> {
    let mut indices = segment_node_indices(mesh_parts, segment, mesh.nodes.len())?;
    indices.extend(segment_element_node_indices(mesh, segment)?);
    indices.sort_unstable();
    indices.dedup();
    Ok(indices)
}

#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn assign_domain_initial_for_segment(
    target: &mut [[f64; 3]],
    mesh: &fullmag_ir::MeshIR,
    mesh_parts: &[fullmag_ir::FemMeshPartIR],
    segment: &fullmag_ir::FemObjectSegmentIR,
    entry: &MagnetPlanningEntry,
) -> Result<(), PlanError> {
    assign_domain_initial_for_segments(target, mesh, mesh_parts, &[segment], entry)
}

pub(crate) fn assign_domain_initial_for_segments(
    target: &mut [[f64; 3]],
    mesh: &fullmag_ir::MeshIR,
    mesh_parts: &[fullmag_ir::FemMeshPartIR],
    segments: &[&fullmag_ir::FemObjectSegmentIR],
    entry: &MagnetPlanningEntry,
) -> Result<(), PlanError> {
    let mut node_indices = Vec::new();
    for segment in segments {
        node_indices.extend(domain_initial_node_indices(mesh, mesh_parts, segment)?);
    }
    node_indices.sort_unstable();
    node_indices.dedup();

    if let Some(fullmag_ir::InitialMagnetizationIR::SampledField { values }) =
        entry.initial_magnetization.as_ref()
    {
        if values.len() == mesh.nodes.len() {
            for node_index in node_indices {
                target[node_index] = values[node_index];
            }
            return Ok(());
        }
    }

    let sample_points = node_indices
        .iter()
        .map(|index| mesh.nodes[*index])
        .collect::<Vec<_>>();
    let sample_points_object = object_space_sample_points(&sample_points, entry.object_translation)
        .map_err(|reason| PlanError {
            reasons: vec![reason],
        })?;
    let values = initial_vectors_for_magnet(
        &entry.magnet_name,
        &mesh.mesh_name,
        entry.initial_magnetization.as_ref(),
        sample_points.len(),
        Some(&sample_points),
        Some(&sample_points_object),
        entry.texture_region_center_object,
        entry.texture_target_bounds_extent,
    )
    .map_err(|message| PlanError {
        reasons: vec![message],
    })?;
    for (node_index, value) in node_indices.into_iter().zip(values.into_iter()) {
        target[node_index] = value;
    }
    Ok(())
}

fn assign_material_ids_to_mesh_parts(
    mesh_parts: &mut [fullmag_ir::FemMeshPartIR],
    magnet_entries: &[MagnetPlanningEntry],
    magnet_materials: &BTreeMap<String, fullmag_ir::MaterialIR>,
) {
    let geometry_to_magnet = magnet_entries
        .iter()
        .map(|entry| (entry.geometry_name.as_str(), entry.magnet_name.as_str()))
        .collect::<BTreeMap<_, _>>();

    for part in mesh_parts {
        let Some(candidate_object_id) = part.object_id.as_deref() else {
            continue;
        };
        let matches_object = magnet_entries
            .iter()
            .any(|entry| plan_object_ids_match(&entry.magnet_name, candidate_object_id));
        let matches_geometry = part
            .geometry_id
            .as_deref()
            .and_then(|geometry_id| {
                geometry_to_magnet.get(geometry_id).copied().or_else(|| {
                    let clean_geo = geometry_id.strip_suffix("_geom").unwrap_or(geometry_id);
                    geometry_to_magnet.get(clean_geo).copied()
                })
            })
            .is_some();
        if matches_object || matches_geometry {
            let material_name = magnet_materials
                .get(candidate_object_id)
                .or_else(|| {
                    let clean_candidate = candidate_object_id
                        .strip_suffix("_geom")
                        .unwrap_or(candidate_object_id);
                    magnet_materials.get(clean_candidate)
                })
                .map(|material| material.name.clone())
                .or_else(|| {
                    part.geometry_id
                        .as_deref()
                        .and_then(|geometry_id| {
                            geometry_to_magnet.get(geometry_id).copied().or_else(|| {
                                let clean_geo =
                                    geometry_id.strip_suffix("_geom").unwrap_or(geometry_id);
                                geometry_to_magnet.get(clean_geo).copied()
                            })
                        })
                        .and_then(|magnet_name| magnet_materials.get(magnet_name))
                        .map(|material| material.name.clone())
                });
            part.material_id = material_name;
        }
    }
}

fn heterogeneous_fem_material_shape_supported(
    reference: &fullmag_ir::MaterialIR,
    candidate: &fullmag_ir::MaterialIR,
) -> bool {
    compatible_axis_for_region_material_field(
        reference.cubic_anisotropy_axis1,
        candidate.cubic_anisotropy_axis1,
        has_active_cubic_anisotropy(reference),
        has_active_cubic_anisotropy(candidate),
        [1.0, 0.0, 0.0],
    ) && compatible_axis_for_region_material_field(
        reference.cubic_anisotropy_axis2,
        candidate.cubic_anisotropy_axis2,
        has_active_cubic_anisotropy(reference),
        has_active_cubic_anisotropy(candidate),
        [0.0, 1.0, 0.0],
    )
}

fn compatible_axis_for_region_material_field(
    reference_axis: Option<[f64; 3]>,
    candidate_axis: Option<[f64; 3]>,
    reference_active: bool,
    candidate_active: bool,
    default_axis: [f64; 3],
) -> bool {
    match (reference_active, candidate_active) {
        (true, true) => {
            reference_axis.unwrap_or(default_axis) == candidate_axis.unwrap_or(default_axis)
        }
        _ => true,
    }
}

fn segment_element_marker(
    mesh: &fullmag_ir::MeshIR,
    segment: &fullmag_ir::FemObjectSegmentIR,
) -> u32 {
    if segment.element_count == 0 {
        return 0;
    }
    mesh.element_markers
        .get(segment.element_start as usize)
        .copied()
        .unwrap_or(0)
}

fn build_region_materials(
    mesh: &fullmag_ir::MeshIR,
    object_segments: &[fullmag_ir::FemObjectSegmentIR],
    magnet_materials: &BTreeMap<String, fullmag_ir::MaterialIR>,
) -> Vec<fullmag_ir::FemRegionMaterialIR> {
    object_segments
        .iter()
        .filter(|segment| segment.object_id != AIR_OBJECT_SEGMENT_ID)
        .filter_map(|segment| {
            magnet_materials.get(&segment.object_id).map(|material| {
                fullmag_ir::FemRegionMaterialIR {
                    object_id: segment.object_id.clone(),
                    material: material.clone(),
                    element_marker: segment_element_marker(mesh, segment),
                }
            })
        })
        .collect()
}

fn values_differ(values: &[f64], reference: f64) -> bool {
    values.iter().any(|value| {
        let scale = value.abs().max(reference.abs());
        (*value - reference).abs() > 64.0 * f64::EPSILON * scale
    })
}

fn axes_differ(values: &[[f64; 3]], reference: [f64; 3]) -> bool {
    values.iter().any(|value| {
        (value[0] - reference[0]).abs() > 1e-18
            || (value[1] - reference[1]).abs() > 1e-18
            || (value[2] - reference[2]).abs() > 1e-18
    })
}

fn has_cubic_anisotropy(material: &fullmag_ir::MaterialIR) -> bool {
    material.cubic_anisotropy_kc1.is_some()
        || material.cubic_anisotropy_kc2.is_some()
        || material.cubic_anisotropy_kc3.is_some()
        || material.kc1_field.is_some()
        || material.kc2_field.is_some()
        || material.kc3_field.is_some()
}

fn has_active_uniaxial_anisotropy(material: &fullmag_ir::MaterialIR) -> bool {
    has_nonzero_optional(material.uniaxial_anisotropy)
        || has_nonzero_optional(material.uniaxial_anisotropy_k2)
        || has_nonzero_field(&material.ku_field)
        || has_nonzero_field(&material.ku2_field)
}

fn has_active_cubic_anisotropy(material: &fullmag_ir::MaterialIR) -> bool {
    has_nonzero_optional(material.cubic_anisotropy_kc1)
        || has_nonzero_optional(material.cubic_anisotropy_kc2)
        || has_nonzero_optional(material.cubic_anisotropy_kc3)
        || has_nonzero_field(&material.kc1_field)
        || has_nonzero_field(&material.kc2_field)
        || has_nonzero_field(&material.kc3_field)
}

fn has_active_anisotropy(material: &fullmag_ir::MaterialIR) -> bool {
    has_active_uniaxial_anisotropy(material) || has_active_cubic_anisotropy(material)
}

fn should_promote_fem_material_template(
    reference: &fullmag_ir::MaterialIR,
    candidate: &fullmag_ir::MaterialIR,
) -> bool {
    (!has_active_cubic_anisotropy(reference) && has_active_cubic_anisotropy(candidate))
        || (!has_active_anisotropy(reference) && has_active_anisotropy(candidate))
}

fn has_nonzero_optional(value: Option<f64>) -> bool {
    value.is_some_and(|value| value.abs() > 1e-30)
}

fn has_nonzero_field(values: &Option<Vec<f64>>) -> bool {
    values
        .as_ref()
        .is_some_and(|values| values.iter().any(|value| value.abs() > 1e-30))
}

fn validate_cubic_anisotropy_axes(material: &fullmag_ir::MaterialIR) -> Option<String> {
    if !has_cubic_anisotropy(material) {
        return None;
    }

    let axis1 = material.cubic_anisotropy_axis1.unwrap_or([1.0, 0.0, 0.0]);
    let axis2 = material.cubic_anisotropy_axis2.unwrap_or([0.0, 1.0, 0.0]);
    if !axis1.iter().all(|component| component.is_finite())
        || !axis2.iter().all(|component| component.is_finite())
    {
        return Some(format!(
            "material '{}' {CUBIC_AXIS_VALIDATION_ERROR}",
            material.name
        ));
    }

    let norm1 = (axis1[0] * axis1[0] + axis1[1] * axis1[1] + axis1[2] * axis1[2]).sqrt();
    let norm2 = (axis2[0] * axis2[0] + axis2[1] * axis2[1] + axis2[2] * axis2[2]).sqrt();
    if !(norm1 > 1e-30 && norm1.is_finite() && norm2 > 1e-30 && norm2.is_finite()) {
        return Some(format!(
            "material '{}' {CUBIC_AXIS_VALIDATION_ERROR}",
            material.name
        ));
    }

    let c1 = [axis1[0] / norm1, axis1[1] / norm1, axis1[2] / norm1];
    let c2 = [axis2[0] / norm2, axis2[1] / norm2, axis2[2] / norm2];
    let dot = c1[0] * c2[0] + c1[1] * c2[1] + c1[2] * c2[2];
    let cross = [
        c1[1] * c2[2] - c1[2] * c2[1],
        c1[2] * c2[0] - c1[0] * c2[2],
        c1[0] * c2[1] - c1[1] * c2[0],
    ];
    let cross_norm = (cross[0] * cross[0] + cross[1] * cross[1] + cross[2] * cross[2]).sqrt();
    if !dot.is_finite()
        || !cross_norm.is_finite()
        || dot.abs() > CUBIC_AXIS_ORTHOGONALITY_DOT_TOL
        || cross_norm < CUBIC_AXIS_ORTHOGONALITY_CROSS_MIN_NORM
    {
        return Some(format!(
            "material '{}' {CUBIC_AXIS_VALIDATION_ERROR}",
            material.name
        ));
    }

    None
}

fn validate_uniaxial_anisotropy_axis(material: &fullmag_ir::MaterialIR) -> Option<String> {
    if !has_active_uniaxial_anisotropy(material) {
        return None;
    }
    let axis = material.anisotropy_axis.unwrap_or([0.0, 0.0, 1.0]);
    match normalize_nonzero_vector3(axis, "anisotropy_axis") {
        Ok(_) => None,
        Err(reason) => Some(format!("material '{}' {}", material.name, reason)),
    }
}

fn normalize_nonzero_vector3(value: [f64; 3], field_name: &str) -> Result<[f64; 3], String> {
    if value.iter().any(|component| !component.is_finite()) {
        return Err(format!("{field_name} must contain finite values"));
    }
    let norm_sq = value[0] * value[0] + value[1] * value[1] + value[2] * value[2];
    if norm_sq <= 1e-30 {
        return Err(format!("{field_name} must be non-zero"));
    }
    let inv_norm = norm_sq.sqrt().recip();
    Ok([
        value[0] * inv_norm,
        value[1] * inv_norm,
        value[2] * inv_norm,
    ])
}

fn resolve_interfacial_dmi_normal(
    requested_normal: Option<[f64; 3]>,
) -> Result<Option<[f64; 3]>, String> {
    let Some(raw_normal) = requested_normal else {
        return Ok(Some([0.0, 0.0, 1.0]));
    };
    normalize_nonzero_vector3(raw_normal, "InterfacialDmi.interface_normal").map(Some)
}

/// Resolve the same nodal Gilbert coefficient as a FEM plan, on an already
/// packed Build Mesh domain whose segments carry immutable scene object IDs.
pub fn damping_on_geometry_mesh(
    problem: &ProblemIR,
    mesh: &fullmag_ir::MeshIR,
    built_segments: &[fullmag_ir::FemObjectSegmentIR],
) -> Result<Vec<f64>, PlanError> {
    let invalid = |reason: &str| PlanError { reasons: vec![reason.to_owned()] };
    let mut owners = BTreeMap::new();
    let mut materials = BTreeMap::new();
    let mut base = None;
    for magnet in &problem.magnets {
        let owner = magnet.object_id.as_deref().ok_or_else(|| invalid("missing FEM object ID"))?;
        let material = problem.materials.iter().find(|m| m.name == magnet.material)
            .ok_or_else(|| invalid("missing FEM magnet material"))?;
        if owners.insert(owner, magnet.name.as_str()).is_some()
            || materials.insert(magnet.name.clone(), material.clone()).is_some()
        {
            return Err(invalid("ambiguous FEM material owner"));
        }
        if base.is_none_or(|previous| should_promote_fem_material_template(previous, material)) {
            base = Some(material);
        }
    }

    let mut segments = built_segments.to_vec();
    let mut matched = BTreeSet::new();
    for segment in &mut segments {
        if segment.object_id == AIR_OBJECT_SEGMENT_ID {
            continue;
        }
        let name = *owners.get(segment.object_id.as_str())
            .ok_or_else(|| invalid("unknown FEM mesh material owner"))?;
        matched.insert(name);
        segment.object_id = name.to_owned();
    }
    if matched.len() != owners.len() {
        return Err(invalid("FEM magnet has no mesh segment"));
    }
    let base = base.ok_or_else(|| invalid("missing FEM base material"))?;
    let resolved = build_region_material_fields(
        problem,
        base,
        mesh,
        &segments,
        &materials,
        None,
        None,
        None,
    )?
    .material;
    Ok(resolved.alpha_field.unwrap_or_else(|| vec![resolved.damping; mesh.nodes.len()]))
}

/// FEM carries one magnetic cubic frame. The stress-free correction may activate a
/// previously isotropic region, so check the frame after adding each object's shift.
fn apply_fem_stress_free_reference(
    problem: &ProblemIR,
    material: &mut fullmag_ir::MaterialIR,
    lowered: &crate::mechanics::FemMechanicsLoweringOutput,
) -> Result<(), PlanError> {
    if lowered.delta_kc1_by_object.is_empty() {
        return Ok(());
    }
    let mut frame = None;
    for (index, magnet) in problem.magnets.iter().enumerate() {
        let owner = magnet.object_id.as_deref().unwrap_or(&magnet.name);
        let shift = lowered.delta_kc1_by_object.get(owner)
            .or_else(|| lowered.delta_kc1_by_object.get(&magnet.name)).copied().unwrap_or(0.0);
        if index == 0 && shift != 0.0 {
            material.cubic_anisotropy_kc1 = Some(material.cubic_anisotropy_kc1.unwrap_or(0.0) + shift);
        }
        let Some(source) = problem.materials.iter().find(|m| m.name == magnet.material) else { continue };
        if shift == 0.0 && !has_active_cubic_anisotropy(source) { continue; }
        let axes = lowered.cubic_axes_by_object.get(owner)
            .or_else(|| lowered.cubic_axes_by_object.get(&magnet.name)).copied().unwrap_or([
                source.cubic_anisotropy_axis1.unwrap_or([1.0, 0.0, 0.0]),
                source.cubic_anisotropy_axis2.unwrap_or([0.0, 1.0, 0.0]),
            ]);
        let triad = crate::mechanics::cubic_axis_triad(axes);
        if let Some(first) = frame {
            if !crate::mechanics::triads_equivalent_under_cubic_symmetry(first, triad) {
                return Err(PlanError { reasons: vec![format!(
                    "stress_free_crystal_orientation_mismatch_with_magnetic_cubic_axes: FEM object '{}' requires a different cubic frame after the stress-free correction", magnet.name
                )] });
            }
        } else {
            material.cubic_anisotropy_axis1 = Some(triad[0]);
            material.cubic_anisotropy_axis2 = Some(triad[1]);
            frame = Some(triad);
        }
    }
    Ok(())
}

/// Resolve the five anisotropy coefficients on parent vertices. Source arrays may span
/// the parent mesh or the owning material's vertices in ascending parent index order.
/// A stress-free shift belongs to the owner and is added after selecting its Kc1 value.
pub(super) fn pack_fem_nodal_anisotropy(
    problem: &ProblemIR,
    mesh: &fullmag_ir::MeshIR,
    segments: &[fullmag_ir::FemObjectSegmentIR],
    material: &mut fullmag_ir::MaterialIR,
    reference_shifts: Option<&BTreeMap<String, f64>>,
) -> Result<(), PlanError> {
    let n = mesh.nodes.len();
    if n == 0 || problem.magnets.is_empty() {
        return Ok(());
    }
    let any_shift = reference_shifts.is_some_and(|shifts| !shifts.is_empty());
    let has_coefficients = problem.materials.iter().any(|m| {
        coefficients(m).into_iter().any(|(scalar, field)| field.is_some() || scalar != 0.0)
    });
    if !any_shift && !has_coefficients {
        return Ok(());
    }
    let mut owners = BTreeMap::new();
    for (index, magnet) in problem.magnets.iter().enumerate() {
        owners.insert(magnet.name.as_str(), index);
        if let Some(id) = magnet.object_id.as_deref() {
            owners.insert(id, index);
        }
    }
    let mut vertices_by_magnet = BTreeMap::<usize, BTreeSet<usize>>::new();
    for segment in segments {
        if let Some(owner) = owners.get(segment.object_id.as_str()) {
            vertices_by_magnet.entry(*owner).or_default().extend(segment_element_node_indices(mesh, segment)?);
        }
    }
    if segments.is_empty() && problem.magnets.len() == 1 {
        vertices_by_magnet.insert(0, (0..n).collect());
    }
    fn coefficients(m: &fullmag_ir::MaterialIR) -> [(f64, Option<&[f64]>); 5] {
        [
            (m.uniaxial_anisotropy.unwrap_or(0.0), m.ku_field.as_deref()),
            (m.uniaxial_anisotropy_k2.unwrap_or(0.0), m.ku2_field.as_deref()),
            (m.cubic_anisotropy_kc1.unwrap_or(0.0), m.kc1_field.as_deref()),
            (m.cubic_anisotropy_kc2.unwrap_or(0.0), m.kc2_field.as_deref()),
            (m.cubic_anisotropy_kc3.unwrap_or(0.0), m.kc3_field.as_deref()),
        ]
    }
    let defaults = coefficients(material);
    let mut packed = defaults.map(|(scalar, field)| match field {
        Some(values) if values.len() == n => values.to_vec(),
        _ => vec![scalar; n],
    });
    let names = ["ku_field", "ku2_field", "kc1_field", "kc2_field", "kc3_field"];
    for (owner, vertices) in vertices_by_magnet {
        let magnet = &problem.magnets[owner];
        let Some(source) = problem.materials.iter().find(|m| m.name == magnet.material) else {
            return Err(PlanError { reasons: vec![format!("missing FEM material '{}' for '{}'", magnet.material, magnet.name)] });
        };
        let shift = reference_shifts.and_then(|shifts| {
            magnet.object_id.as_deref().and_then(|id| shifts.get(id)).or_else(|| shifts.get(&magnet.name))
        }).copied().unwrap_or(0.0);
        for (i, (scalar, field)) in coefficients(source).into_iter().enumerate() {
            if let Some(values) = field {
                if values.len() != n && values.len() != vertices.len() {
                    return Err(PlanError { reasons: vec![format!(
                        "material '{}' {} contains {} values, expected {} parent vertices or {} vertices of '{}'",
                        source.name, names[i], values.len(), n, vertices.len(), magnet.name
                    )] });
                }
            }
            for (local, &parent) in vertices.iter().enumerate() {
                let value = field.map_or(scalar, |v| v[if v.len() == n { parent } else { local }]);
                let resolved = if i == 2 { value + shift } else { value };
                if !resolved.is_finite() {
                    return Err(PlanError { reasons: vec![format!(
                        "material '{}' {} is non-finite at FEM parent vertex {}", source.name, names[i], parent
                    )] });
                }
                packed[i][parent] = resolved;
            }
        }
    }
    let [ku1, ku2, kc1, kc2, kc3] = packed;
    let reference = defaults.map(|(value, _)| value);
    material.ku_field = values_differ(&ku1, reference[0]).then_some(ku1);
    material.ku2_field = values_differ(&ku2, reference[1]).then_some(ku2);
    material.kc1_field = values_differ(&kc1, reference[2]).then_some(kc1);
    material.kc2_field = values_differ(&kc2, reference[3]).then_some(kc2);
    material.kc3_field = values_differ(&kc3, reference[4]).then_some(kc3);
    Ok(())
}

struct RegionMaterialBuildOutput {
    material: fullmag_ir::MaterialIR,
    anisotropy_axis_field: Option<Vec<[f64; 3]>>,
    exchange_normal_field: Option<Vec<[f64; 3]>>,
    dmi_normal_field: Option<Vec<[f64; 3]>>,
    voronoi_realizations: Vec<fullmag_ir::VoronoiRealizationProvenanceIR>,
    voronoi_grain_ids_by_object: BTreeMap<String, Vec<Option<u32>>>,
    a_values: Vec<f64>,
}

fn build_region_material_fields(
    problem: &ProblemIR,
    base_material: &fullmag_ir::MaterialIR,
    mesh: &fullmag_ir::MeshIR,
    object_segments: &[fullmag_ir::FemObjectSegmentIR],
    magnet_materials: &BTreeMap<String, fullmag_ir::MaterialIR>,
    interfacial_dmi: Option<f64>,
    interfacial_dmi_normal: Option<[f64; 3]>,
    interfacial_dmi_normal_field: Option<&fullmag_ir::MaterialParameterFieldIR>,
) -> Result<RegionMaterialBuildOutput, PlanError> {
    let node_count = mesh.nodes.len();
    if node_count == 0 {
        return Ok(RegionMaterialBuildOutput {
            material: base_material.clone(),
            anisotropy_axis_field: None,
            exchange_normal_field: None,
            dmi_normal_field: None,
            voronoi_realizations: Vec::new(),
            voronoi_grain_ids_by_object: BTreeMap::new(),
            a_values: Vec::new(),
        });
    }

    let mut material = base_material.clone();
    let node_spacings = crate::material::fem_node_spacings(mesh);
    let base_axis = normalize_nonzero_vector3(
        base_material.anisotropy_axis.unwrap_or([0.0, 0.0, 1.0]),
        "anisotropy_axis",
    )
    .map_err(|e| PlanError { reasons: vec![e] })?;
    let base_dmi_normal = normalize_nonzero_vector3(
        interfacial_dmi_normal.unwrap_or([0.0, 0.0, 1.0]),
        "dmi_interface_normal",
    )
    .map_err(|e| PlanError { reasons: vec![e] })?;
    let mut ms_values = vec![base_material.saturation_magnetisation; node_count];
    let mut a_values = vec![base_material.exchange_stiffness; node_count];
    let base_a_perp = base_material
        .exchange_stiffness_perp
        .unwrap_or(base_material.exchange_stiffness);
    let mut a_perp_values = vec![base_a_perp; node_count];
    let mut a_perp_touched =
        base_material.exchange_stiffness_perp.is_some() || base_material.a_perp_field.is_some();
    let mut alpha_values = vec![base_material.damping; node_count];
    let mut anisotropy_axis_values = vec![base_axis; node_count];
    let mut dmi_normal_values = vec![base_dmi_normal; node_count];
    let mut dmi_normal_field_authored = interfacial_dmi_normal_field.is_some();
    let base_dind = base_material.interfacial_dmi.or(interfacial_dmi).unwrap_or(0.0);
    let mut dind_values = vec![base_dind; node_count];
    let mut dind_touched =
        base_material.interfacial_dmi.is_some() || base_material.dind_field.is_some();
    let mut dbulk_values = vec![base_material.bulk_dmi.unwrap_or(0.0); node_count];
    let base_tc = base_material
        .curie_temperature
        .or_else(|| {
            problem
                .thermodynamics
                .as_ref()
                .and_then(|t| t.scaling.as_ref().map(|s| s.tc0_k))
        })
        .unwrap_or(0.0);
    let mut tc_values = vec![base_tc; node_count];
    let mut tc_touched =
        base_material.curie_temperature.is_some() || base_material.curie_temperature_field.is_some();
    let mut magnetic_node_touched = vec![false; node_count];

    let sharp_conformal_aex_regions =
        sharp_conformal_parameter_regions(problem, fullmag_ir::MaterialParameterNameIR::Aex)?;
    let sharp_conformal_ms_regions =
        sharp_conformal_parameter_regions(problem, fullmag_ir::MaterialParameterNameIR::Ms)?;

    let mut node_indices_by_object = BTreeMap::<String, BTreeSet<usize>>::new();
    let mut element_ranges_by_object = BTreeMap::<String, (usize, usize)>::new();
    for segment in object_segments {
        if segment.object_id == AIR_OBJECT_SEGMENT_ID {
            continue;
        }
        if !magnet_materials.contains_key(&segment.object_id) {
            continue;
        }
        // Conformal segments can share an owner/geometry identity. The first
        // matching mesh part may belong to another segment of that owner;
        // element connectivity is the authoritative node membership here.
        let node_indices = segment_element_node_indices(mesh, segment)?;
        if node_indices.is_empty() {
            continue;
        }
        node_indices_by_object
            .entry(segment.object_id.clone())
            .or_default()
            .extend(node_indices);
        element_ranges_by_object
            .entry(segment.object_id.clone())
            .and_modify(|(start, end)| {
                *start = (*start).min(segment.element_start as usize);
                *end = (*end).max(segment.element_start as usize + segment.element_count as usize);
            })
            .or_insert((
                segment.element_start as usize,
                segment.element_start as usize + segment.element_count as usize,
            ));
    }

    if node_indices_by_object.is_empty() && problem.magnets.len() == 1 {
        let single_magnet = &problem.magnets[0];
        let key = if magnet_materials.contains_key(&single_magnet.name) {
            Some(single_magnet.name.clone())
        } else {
            single_magnet
                .object_id
                .as_ref()
                .filter(|id| magnet_materials.contains_key(id.as_str()))
                .cloned()
        };
        if let Some(key) = key {
            node_indices_by_object.insert(key.clone(), (0..node_count).collect());
            element_ranges_by_object.insert(key, (0, mesh.cells.len()));
        }
    }

    let mut ku1_override_values = vec![base_material.uniaxial_anisotropy.unwrap_or(0.0); node_count];
    let mut ku2_override_values = vec![base_material.uniaxial_anisotropy_k2.unwrap_or(0.0); node_count];
    let mut ku1_override_mask = vec![false; node_count];
    let mut ku2_override_mask = vec![false; node_count];
    let mut ku1_touched = false;
    let mut ku2_touched = false;
    let mut voronoi_realizations = Vec::<fullmag_ir::VoronoiRealizationProvenanceIR>::new();
    let mut voronoi_grain_ids_by_object = BTreeMap::<String, Vec<Option<u32>>>::new();

    for (object_id, node_index_set) in node_indices_by_object {
        let Some(region_material) = magnet_materials.get(&object_id) else {
            continue;
        };
        let node_indices = node_index_set.into_iter().collect::<Vec<_>>();
        let region_axis = normalize_nonzero_vector3(
            region_material.anisotropy_axis.unwrap_or([0.0, 0.0, 1.0]),
            "anisotropy_axis",
        )
        .map_err(|e| PlanError {
            reasons: vec![format!("material '{}' {}", region_material.name, e)],
        })?;

        let points: Vec<[f64; 3]> = node_indices.iter().map(|&idx| mesh.nodes[idx]).collect();
        let point_spacings = node_indices
            .iter()
            .map(|&idx| node_spacings[idx])
            .collect::<Vec<_>>();
        let object_translation = crate::material::object_translation(problem, &object_id);

        let mut ms_resolved = crate::material::resolve_spatial_parameter_excluding_regions(
            problem,
            &object_id,
            fullmag_ir::MaterialParameterNameIR::Ms,
            region_material.saturation_magnetisation,
            &points,
            crate::material::MaterialSampling::Nodes { spacings: &point_spacings },
            object_translation,
            &sharp_conformal_ms_regions,
        )
        .map_err(|e| PlanError { reasons: vec![e] })?;

        let aex_resolved = crate::material::resolve_spatial_parameter_excluding_regions(
            problem,
            &object_id,
            fullmag_ir::MaterialParameterNameIR::Aex,
            region_material.exchange_stiffness,
            &points,
            crate::material::MaterialSampling::Nodes { spacings: &point_spacings },
            object_translation,
            &sharp_conformal_aex_regions,
        )
        .map_err(|e| PlanError { reasons: vec![e] })?;

        let alpha_resolved = crate::material::resolve_spatial_parameter(
            problem,
            &object_id,
            fullmag_ir::MaterialParameterNameIR::Alpha,
            region_material.damping,
            &points,
            crate::material::MaterialSampling::Nodes { spacings: &point_spacings },
            object_translation,
        )
        .map_err(|e| PlanError { reasons: vec![e] })?;

        let mut owner_names: Vec<&str> = vec![object_id.as_str()];
        let magnet_entry = problem.magnets.iter().find(|m| {
            m.name == object_id || m.object_id.as_deref() == Some(object_id.as_str())
        });
        if let Some(m) = magnet_entry {
            if !owner_names.contains(&m.name.as_str()) {
                owner_names.push(m.name.as_str());
            }
            if let Some(oid) = m.object_id.as_deref() {
                if !owner_names.contains(&oid) {
                    owner_names.push(oid);
                }
            }
        }
        let has_param_override = |param: fullmag_ir::MaterialParameterNameIR| {
            problem.object_regions.iter().any(|r| {
                r.enabled
                    && owner_names.contains(&r.owner_object.as_str())
                    && r.material_overrides.iter().any(|o| o.parameter == param)
            }) || problem.material_parameter_fields.iter().any(|f| {
                owner_names.contains(&f.owner_object.as_str())
                    && f.parameter == param
                    && f.region_id.as_deref().is_none_or(|rid| {
                        problem.object_regions.iter().any(|r| r.enabled && r.region_id == rid)
                    })
            })
        };
        let ku1_has_override = has_param_override(fullmag_ir::MaterialParameterNameIR::Ku1);
        let ku2_has_override = has_param_override(fullmag_ir::MaterialParameterNameIR::Ku2);
        let dind_has_override = has_param_override(fullmag_ir::MaterialParameterNameIR::Dind);
        let a_perp_has_override = has_param_override(fullmag_ir::MaterialParameterNameIR::AexPerp);
        let tc_has_override = has_param_override(fullmag_ir::MaterialParameterNameIR::Tc);
        let mut ku1_resolved = if ku1_has_override {
            crate::material::resolve_spatial_parameter_for_owners(
                problem,
                magnet_entry.map(|m| m.name.as_str()).unwrap_or(&object_id),
                &owner_names,
                fullmag_ir::MaterialParameterNameIR::Ku1,
                region_material.uniaxial_anisotropy.unwrap_or(0.0),
                &points,
                crate::material::MaterialSampling::Nodes { spacings: &point_spacings },
                object_translation,
            )
            .map_err(|e| PlanError { reasons: vec![e] })?
        } else {
            vec![region_material.uniaxial_anisotropy.unwrap_or(0.0); node_indices.len()]
        };
        let ku2_resolved = if ku2_has_override {
            crate::material::resolve_spatial_parameter_for_owners(
                problem,
                magnet_entry.map(|m| m.name.as_str()).unwrap_or(&object_id),
                &owner_names,
                fullmag_ir::MaterialParameterNameIR::Ku2,
                region_material.uniaxial_anisotropy_k2.unwrap_or(0.0),
                &points,
                crate::material::MaterialSampling::Nodes { spacings: &point_spacings },
                object_translation,
            )
            .map_err(|e| PlanError { reasons: vec![e] })?
        } else {
            vec![region_material.uniaxial_anisotropy_k2.unwrap_or(0.0); node_indices.len()]
        };
        let region_dind_base = region_material
            .interfacial_dmi
            .or(interfacial_dmi)
            .unwrap_or(0.0);
        let dind_resolved = if dind_has_override {
            dind_touched = true;
            crate::material::resolve_spatial_parameter_for_owners(
                problem,
                magnet_entry.map(|m| m.name.as_str()).unwrap_or(&object_id),
                &owner_names,
                fullmag_ir::MaterialParameterNameIR::Dind,
                region_dind_base,
                &points,
                crate::material::MaterialSampling::Nodes { spacings: &point_spacings },
                object_translation,
            )
            .map_err(|e| PlanError { reasons: vec![e] })?
        } else if let Some(ref pre) = region_material.dind_field {
            if pre.len() == node_count {
                dind_touched = true;
                node_indices.iter().map(|&idx| pre[idx]).collect()
            } else {
                vec![region_dind_base; node_indices.len()]
            }
        } else {
            vec![region_dind_base; node_indices.len()]
        };
        let region_a_perp_base = region_material
            .exchange_stiffness_perp
            .unwrap_or(region_material.exchange_stiffness);
        let a_perp_resolved = if a_perp_has_override {
            a_perp_touched = true;
            crate::material::resolve_spatial_parameter_for_owners(
                problem,
                magnet_entry.map(|m| m.name.as_str()).unwrap_or(&object_id),
                &owner_names,
                fullmag_ir::MaterialParameterNameIR::AexPerp,
                region_a_perp_base,
                &points,
                crate::material::MaterialSampling::Nodes { spacings: &point_spacings },
                object_translation,
            )
            .map_err(|e| PlanError { reasons: vec![e] })?
        } else if let Some(ref pre) = region_material.a_perp_field {
            if pre.len() == node_count {
                a_perp_touched = true;
                node_indices.iter().map(|&idx| pre[idx]).collect()
            } else {
                if region_material.exchange_stiffness_perp.is_some() {
                    a_perp_touched = true;
                }
                vec![region_a_perp_base; node_indices.len()]
            }
        } else {
            if region_material.exchange_stiffness_perp.is_some() {
                a_perp_touched = true;
            }
            vec![region_a_perp_base; node_indices.len()]
        };
        let region_tc_base = region_material.curie_temperature.unwrap_or(base_tc);
        let tc_resolved = if tc_has_override {
            tc_touched = true;
            crate::material::resolve_spatial_parameter_for_owners(
                problem,
                magnet_entry.map(|m| m.name.as_str()).unwrap_or(&object_id),
                &owner_names,
                fullmag_ir::MaterialParameterNameIR::Tc,
                region_tc_base,
                &points,
                crate::material::MaterialSampling::Nodes { spacings: &point_spacings },
                object_translation,
            )
            .map_err(|e| PlanError { reasons: vec![e] })?
        } else if let Some(ref pre) = region_material.curie_temperature_field {
            if pre.len() == node_count {
                tc_touched = true;
                node_indices.iter().map(|&idx| pre[idx]).collect()
            } else {
                if region_material.curie_temperature.is_some() {
                    tc_touched = true;
                }
                vec![region_tc_base; node_indices.len()]
            }
        } else {
            if region_material.curie_temperature.is_some() {
                tc_touched = true;
            }
            vec![region_tc_base; node_indices.len()]
        };
        let (elem_start, elem_end) = element_ranges_by_object
            .get(&object_id)
            .copied()
            .unwrap_or((0, mesh.cells.len()));
        let fem_normal_context = crate::surface_normal::SurfaceNormalContext::FemMesh {
            mesh,
            node_indices: &node_indices,
            element_start: elem_start,
            element_count: elem_end.saturating_sub(elem_start),
        };
        let mut axis_resolved =
            crate::material::resolve_spatial_vector_parameter_for_owners_with_context(
                problem,
                &owner_names,
                fullmag_ir::MaterialParameterNameIR::AnisotropyAxis,
                region_axis,
                &points,
                crate::material::MaterialSampling::Nodes {
                    spacings: &point_spacings,
                },
                object_translation,
                &std::collections::BTreeSet::new(),
                fem_normal_context,
            )
            .map_err(|e| PlanError { reasons: vec![e] })?;

        let obj_has_dmi_normal_override =
            has_param_override(fullmag_ir::MaterialParameterNameIR::DmiInterfaceNormal);
        let dmi_normals_resolved: Option<Vec<[f64; 3]>> =
            if let Some(field) = interfacial_dmi_normal_field {
                dmi_normal_field_authored = true;
                Some(
                    crate::material::resolve_single_vector_field_for_owners(
                        problem,
                        &owner_names,
                        fullmag_ir::MaterialParameterNameIR::DmiInterfaceNormal,
                        field,
                        &points,
                        object_translation,
                        fem_normal_context,
                    )
                    .map_err(|e| PlanError { reasons: vec![e] })?,
                )
            } else if obj_has_dmi_normal_override {
                dmi_normal_field_authored = true;
                Some(
                    crate::material::resolve_spatial_vector_parameter_for_owners_with_context(
                        problem,
                        &owner_names,
                        fullmag_ir::MaterialParameterNameIR::DmiInterfaceNormal,
                        base_dmi_normal,
                        &points,
                        crate::material::MaterialSampling::Nodes {
                            spacings: &point_spacings,
                        },
                        object_translation,
                        &std::collections::BTreeSet::new(),
                        fem_normal_context,
                    )
                    .map_err(|e| PlanError { reasons: vec![e] })?,
                )
            } else {
                None
            };

        let mut voronoi_applied = false;
        if let Some(spec) = problem
            .voronoi_fields
            .iter()
            .find(|v| owner_names.contains(&v.object_id.as_str()))
        {
            let syn = crate::voronoi::synthesize_voronoi_points(
                spec,
                &points,
                None,
                &ms_resolved,
                &axis_resolved,
            )
            .map_err(|e| PlanError { reasons: vec![e] })?;
            ms_resolved = syn.ms_values;
            ku1_resolved = syn.ku1_values;
            axis_resolved = syn.axis_values;
            voronoi_realizations.push(syn.provenance);
            let mut global_gids = vec![None; node_count];
            for (local_i, &global_idx) in node_indices.iter().enumerate() {
                global_gids[global_idx] = syn.grain_ids[local_i];
            }
            voronoi_grain_ids_by_object.insert(spec.object_id.clone(), global_gids);
            voronoi_applied = true;
        }

        for (i, &index) in node_indices.iter().enumerate() {
            magnetic_node_touched[index] = true;
            ms_values[index] = ms_resolved[i];
            a_values[index] = aex_resolved[i];
            a_perp_values[index] = a_perp_resolved[i];
            alpha_values[index] = alpha_resolved[i];
            anisotropy_axis_values[index] = axis_resolved[i];
            if let Some(ref dmi_norms) = dmi_normals_resolved {
                dmi_normal_values[index] = dmi_norms[i];
            }
            dind_values[index] = dind_resolved[i];
            dbulk_values[index] = region_material.bulk_dmi.unwrap_or(0.0);
            tc_values[index] = tc_resolved[i];
            if ku1_has_override || voronoi_applied {
                ku1_override_values[index] = ku1_resolved[i];
                ku1_override_mask[index] = true;
                ku1_touched = true;
            }
            if ku2_has_override {
                ku2_override_values[index] = ku2_resolved[i];
                ku2_override_mask[index] = true;
                ku2_touched = true;
            }
        }
    }

    // Backfill non-magnetic (vacuum airbox) nodes with valid positive/neutral values from
    // magnetic nodes so shared-domain airbox meshes never carry Tc == 0.0 or spurious
    // airbox-vs-body variation in nodal material arrays.
    if tc_touched {
        let tc_fallback = tc_values
            .iter()
            .enumerate()
            .find_map(|(idx, &v)| {
                (magnetic_node_touched[idx] && v.is_finite() && v > 0.0).then_some(v)
            })
            .unwrap_or_else(|| if base_tc > 0.0 { base_tc } else { 300.0 });
        for idx in 0..node_count {
            if !magnetic_node_touched[idx] {
                tc_values[idx] = tc_fallback;
            }
        }
    }
    if a_perp_touched {
        let a_perp_fallback = a_perp_values
            .iter()
            .enumerate()
            .find_map(|(idx, &v)| (magnetic_node_touched[idx] && v.is_finite() && v >= 0.0).then_some(v))
            .unwrap_or(base_a_perp);
        for idx in 0..node_count {
            if !magnetic_node_touched[idx] {
                a_perp_values[idx] = a_perp_fallback;
            }
        }
    }

    // Level 4A thermodynamic Callen-Callen / Kuz'min rescaling (skip when Level 4B LLB evolves |m| dynamically).
    let is_llb = problem
        .study
        .optional_dynamics()
        .is_some_and(fullmag_ir::DynamicsIR::is_llb);
    let mut thermo_scaled_ku1 = false;
    let mut thermo_scaled_ku2 = false;
    let mut thermo_scaled_dind = false;
    if !is_llb {
        if let Some(law) = problem
            .thermodynamics
            .as_ref()
            .and_then(|t| t.scaling.as_ref())
        {
            let temp_k = crate::material::resolve_thermodynamic_temperature_k(problem, law)
                .map_err(|e| PlanError { reasons: vec![e] })?;
            let has_ku1 = ku1_touched || base_material.uniaxial_anisotropy.is_some();
            let has_ku2 = ku2_touched || base_material.uniaxial_anisotropy_k2.is_some();
            let has_dind = dind_touched || interfacial_dmi.is_some();
            for idx in 0..node_count {
                let tc_i = if tc_touched && tc_values[idx] > 0.0 {
                    tc_values[idx]
                } else {
                    law.tc0_k
                };
                let me = crate::material::evaluate_kuzmin_me(
                    temp_k / tc_i,
                    law.kuzmin_s,
                    law.kuzmin_beta,
                );
                ms_values[idx] *= me;
                a_values[idx] *= me.powf(law.nu_a);
                if a_perp_touched {
                    a_perp_values[idx] *= me.powf(law.nu_a);
                }
                if has_ku1 {
                    let base_ku1 = if ku1_override_mask[idx] {
                        ku1_override_values[idx]
                    } else {
                        base_material.uniaxial_anisotropy.unwrap_or(0.0)
                    };
                    ku1_override_values[idx] = base_ku1 * me.powf(law.nu_k);
                    ku1_override_mask[idx] = true;
                    thermo_scaled_ku1 = true;
                }
                if has_ku2 {
                    let base_ku2 = if ku2_override_mask[idx] {
                        ku2_override_values[idx]
                    } else {
                        base_material.uniaxial_anisotropy_k2.unwrap_or(0.0)
                    };
                    ku2_override_values[idx] = base_ku2 * me.powf(law.nu_k);
                    ku2_override_mask[idx] = true;
                    thermo_scaled_ku2 = true;
                }
                if has_dind {
                    dind_values[idx] *= me.powf(law.nu_d);
                    thermo_scaled_dind = true;
                }
            }
            if thermo_scaled_ku1 {
                ku1_touched = true;
            }
            if thermo_scaled_ku2 {
                ku2_touched = true;
            }
            if thermo_scaled_dind {
                dind_touched = true;
            }
        }
    }

    material.ms_field =
        values_differ(&ms_values, base_material.saturation_magnetisation).then_some(ms_values);
    let a_values_snapshot = a_values.clone();
    material.a_field =
        values_differ(&a_values, base_material.exchange_stiffness).then_some(a_values);
    if a_perp_touched {
        if values_differ(&a_perp_values, a_perp_values[0]) {
            material.exchange_stiffness_perp = Some(a_perp_values[0]);
            material.a_perp_field = Some(a_perp_values);
        } else {
            material.exchange_stiffness_perp = Some(a_perp_values[0]);
            material.a_perp_field = None;
        }
    }
    if tc_touched {
        material.curie_temperature = Some(tc_values[0]);
        material.curie_temperature_field =
            values_differ(&tc_values, tc_values[0]).then_some(tc_values);
    }
    material.alpha_field =
        values_differ(&alpha_values, base_material.damping).then_some(alpha_values);
    pack_fem_nodal_anisotropy(problem, mesh, object_segments, &mut material, None)?;
    if ku1_touched {
        let mut merged = material
            .ku_field
            .take()
            .unwrap_or_else(|| vec![base_material.uniaxial_anisotropy.unwrap_or(0.0); node_count]);
        for idx in 0..node_count {
            if ku1_override_mask[idx] {
                merged[idx] = ku1_override_values[idx];
            }
        }
        let uniform_ref = base_material.uniaxial_anisotropy.unwrap_or(0.0);
        if values_differ(&merged, uniform_ref) {
            material.ku_field = Some(merged);
        } else if merged[0] != 0.0 || thermo_scaled_ku1 {
            material.uniaxial_anisotropy = Some(merged[0]);
        }
    }
    if ku2_touched {
        let mut merged = material
            .ku2_field
            .take()
            .unwrap_or_else(|| vec![base_material.uniaxial_anisotropy_k2.unwrap_or(0.0); node_count]);
        for idx in 0..node_count {
            if ku2_override_mask[idx] {
                merged[idx] = ku2_override_values[idx];
            }
        }
        let uniform_ref = base_material.uniaxial_anisotropy_k2.unwrap_or(0.0);
        if values_differ(&merged, uniform_ref) {
            material.ku2_field = Some(merged);
        } else if merged[0] != 0.0 || thermo_scaled_ku2 {
            material.uniaxial_anisotropy_k2 = Some(merged[0]);
        }
    }
    material.dind_field = if dind_touched
        && (values_differ(&dind_values, base_material.interfacial_dmi.unwrap_or(0.0))
            || values_differ(&dind_values, base_dind))
    {
        Some(dind_values)
    } else {
        None
    };
    material.dbulk_field =
        values_differ(&dbulk_values, base_material.bulk_dmi.unwrap_or(0.0)).then_some(dbulk_values);
    let anisotropy_axis_field =
        axes_differ(&anisotropy_axis_values, base_axis).then_some(anisotropy_axis_values);
    let dmi_normal_field = (dmi_normal_field_authored
        && axes_differ(&dmi_normal_values, base_dmi_normal))
    .then_some(dmi_normal_values);
    let exchange_normal_field =
        if material.exchange_stiffness_perp.is_some() || material.a_perp_field.is_some() {
            anisotropy_axis_field
                .clone()
                .or_else(|| dmi_normal_field.clone())
        } else {
            None
        };
    if material.ku_field.is_some()
        || material.ku2_field.is_some()
        || anisotropy_axis_field.is_some()
    {
        material.anisotropy_axis.get_or_insert(base_axis);
    }
    Ok(RegionMaterialBuildOutput {
        material,
        anisotropy_axis_field,
        exchange_normal_field,
        dmi_normal_field,
        voronoi_realizations,
        voronoi_grain_ids_by_object,
        a_values: a_values_snapshot,
    })
}

fn sharp_conformal_parameter_regions(
    problem: &ProblemIR,
    parameter: fullmag_ir::MaterialParameterNameIR,
) -> Result<BTreeSet<String>, PlanError> {
    let mut region_ids = BTreeSet::new();
    for region in problem
        .object_regions
        .iter()
        .filter(|region| region.enabled)
    {
        if region.realization_policy != fullmag_ir::RegionRealizationPolicyIR::Project
            && crate::validate::region_is_conformal(problem, region)
            && sharp_constant_region_parameter(problem, region, parameter)?.is_some()
        {
            region_ids.insert(region.region_id.clone());
        }
    }
    Ok(region_ids)
}

fn material_field_constant_value(field: &fullmag_ir::MaterialParameterFieldIR) -> Option<f64> {
    match field {
        fullmag_ir::MaterialParameterFieldIR::Constant { value, .. } => value
            .as_f64()
            .or_else(|| value.as_i64().map(|value| value as f64)),
        _ => None,
    }
}

fn sharp_constant_region_parameter(
    problem: &ProblemIR,
    region: &fullmag_ir::ObjectRegionIR,
    parameter: fullmag_ir::MaterialParameterNameIR,
) -> Result<Option<f64>, PlanError> {
    if !crate::material_transition::region_transition_is_sharp(region, parameter) {
        return Ok(None);
    }
    let mut candidates: Vec<(i32, f64, String)> = Vec::new();
    for material_override in &region.material_overrides {
        if material_override.parameter != parameter {
            continue;
        }
        if let Some(value) = material_field_constant_value(&material_override.value) {
            candidates.push((
                material_override.priority,
                value,
                format!("region_override:{}", region.region_id),
            ));
        }
    }
    for assignment in &problem.material_parameter_fields {
        if assignment.owner_object != region.owner_object
            || assignment.region_id.as_deref() != Some(region.region_id.as_str())
            || assignment.parameter != parameter
        {
            continue;
        }
        if let Some(value) = material_field_constant_value(&assignment.value) {
            candidates.push((
                assignment.priority,
                value,
                format!("assignment:{}", assignment.assignment_id),
            ));
        }
    }
    if candidates.is_empty() {
        return Ok(None);
    }
    candidates.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| left.2.cmp(&right.2)));
    let priority = candidates[0].0;
    let winners = candidates
        .iter()
        .filter(|candidate| candidate.0 == priority)
        .collect::<Vec<_>>();
    let value = winners[0].1;
    if winners
        .iter()
        .any(|candidate| (candidate.1 - value).abs() > 1e-18)
    {
        return Err(PlanError {
            reasons: vec![format!(
                "conflicting sharp constant {:?} values at priority {} for conformal region '{}': {}",
                parameter,
                priority,
                region.region_id,
                winners
                    .iter()
                    .map(|candidate| candidate.2.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )],
        });
    }
    Ok(Some(value))
}

fn detect_conformal_shared_node_jumps(
    mesh: &fullmag_ir::MeshIR,
    object_segments: &[fullmag_ir::FemObjectSegmentIR],
    magnet_materials: &BTreeMap<String, fullmag_ir::MaterialIR>,
) -> Result<(bool, bool), PlanError> {
    let mut node_body_materials = BTreeMap::<usize, BTreeMap<&str, (u64, u64)>>::new();
    for segment in object_segments {
        if segment.object_id == AIR_OBJECT_SEGMENT_ID {
            continue;
        }
        let Some(material) = magnet_materials.get(&segment.object_id) else {
            continue;
        };
        let ms_bits = material.saturation_magnetisation.to_bits();
        let a_bits = material.exchange_stiffness.to_bits();
        for node_idx in segment_element_node_indices(mesh, segment)? {
            node_body_materials
                .entry(node_idx)
                .or_default()
                .insert(segment.object_id.as_str(), (ms_bits, a_bits));
        }
    }
    let mut shared_ms_jump = false;
    let mut shared_a_jump = false;
    for bodies in node_body_materials.values() {
        if bodies.len() <= 1 {
            continue;
        }
        let mut iter = bodies.values().copied();
        if let Some((first_ms, first_a)) = iter.next() {
            for (ms_bits, a_bits) in iter {
                if ms_bits != first_ms {
                    shared_ms_jump = true;
                }
                if a_bits != first_a {
                    shared_a_jump = true;
                }
            }
        }
    }
    Ok((shared_ms_jump, shared_a_jump))
}

fn build_conformal_region_element_fields(
    problem: &ProblemIR,
    base_material: &fullmag_ir::MaterialIR,
    mesh: &fullmag_ir::MeshIR,
    object_segments: &[fullmag_ir::FemObjectSegmentIR],
    magnet_materials: &BTreeMap<String, fullmag_ir::MaterialIR>,
) -> Result<(Option<Vec<f64>>, Option<Vec<f64>>), PlanError> {
    let element_count = mesh.cell_count();
    if element_count == 0 || mesh.element_markers.len() != element_count {
        return Ok((None, None));
    }

    let (shared_ms_jump, shared_a_jump) =
        detect_conformal_shared_node_jumps(mesh, object_segments, magnet_materials)?;

    let mut ms_values = vec![base_material.saturation_magnetisation; element_count];
    let mut a_values = vec![base_material.exchange_stiffness; element_count];
    for segment in object_segments {
        if segment.object_id == AIR_OBJECT_SEGMENT_ID {
            continue;
        }
        let Some(material) = magnet_materials.get(&segment.object_id) else {
            continue;
        };
        let start = segment.element_start as usize;
        let end = start.saturating_add(segment.element_count as usize);
        if end > element_count {
            return Err(PlanError {
                reasons: vec![format!(
                    "FEM object segment '{}' element range {}..{} exceeds mesh element count {}",
                    segment.object_id, start, end, element_count
                )],
            });
        }
        for element_index in start..end {
            ms_values[element_index] = material.saturation_magnetisation;
            a_values[element_index] = material.exchange_stiffness;
        }
    }

    let mut marker_to_region = BTreeMap::new();
    if let Some(domain_asset) = problem
        .geometry_assets
        .as_ref()
        .and_then(|assets| assets.fem_domain_mesh_asset.as_ref())
    {
        for marker in &domain_asset.object_region_markers {
            if mesh
                .element_markers
                .iter()
                .any(|mesh_marker| *mesh_marker == marker.marker)
            {
                let Some(region) = resolve_object_region_marker(problem, &marker.geometry_name)
                    .map_err(|message| PlanError {
                        reasons: vec![message],
                    })?
                else {
                    return Err(PlanError {
                        reasons: vec![format!(
                            "FEM object-region marker '{}' does not resolve to an enabled region",
                            marker.geometry_name
                        )],
                    });
                };
                marker_to_region.insert(marker.marker, region);
            }
        }
    }

    let mut ms_changed = shared_ms_jump;
    let mut a_changed = shared_a_jump;
    if !marker_to_region.is_empty() {
        for (element_index, marker) in mesh.element_markers.iter().copied().enumerate() {
            let Some(region) = marker_to_region.get(&marker) else {
                continue;
            };
            let owner_material = magnet_materials
                .get(&region.owner_object)
                .unwrap_or(base_material);
            ms_values[element_index] = owner_material.saturation_magnetisation;
            a_values[element_index] = owner_material.exchange_stiffness;
            // Explicit Project remains a nodal approximation even if a conformal
            // marker is available. DG0 is reserved for non-Project conformal
            // realizations, otherwise one authored coefficient acquires both
            // public realizations.
            if region.realization_policy != fullmag_ir::RegionRealizationPolicyIR::Project {
                if let Some(value) = sharp_constant_region_parameter(
                    problem,
                    region,
                    fullmag_ir::MaterialParameterNameIR::Ms,
                )? {
                    ms_values[element_index] = value;
                    ms_changed = true;
                }
                if let Some(value) = sharp_constant_region_parameter(
                    problem,
                    region,
                    fullmag_ir::MaterialParameterNameIR::Aex,
                )? {
                    a_values[element_index] = value;
                    a_changed = true;
                }
            }
        }
    }

    Ok((
        ms_changed.then_some(ms_values),
        a_changed.then_some(a_values),
    ))
}

fn gather_fem_material_field_plans(
    problem: &ProblemIR,
    material: &fullmag_ir::MaterialIR,
    node_count: usize,
    ms_element_field: Option<&[f64]>,
    a_element_field: Option<&[f64]>,
) -> Vec<fullmag_ir::MaterialFieldPlan> {
    let mut material_field_plans = Vec::new();
    let is_extended =
        problem.validation_profile.execution_mode == fullmag_ir::ExecutionMode::Extended;
    for magnet in &problem.magnets {
        let mut plans = crate::material::build_material_field_plans(
            problem,
            &magnet.name,
            fullmag_ir::MaterialFieldLocationIR::Node,
        );
        for plan in &mut plans {
            if is_extended
                && (plan.parameter == fullmag_ir::MaterialParameterNameIR::Ms
                    || plan.parameter == fullmag_ir::MaterialParameterNameIR::Aex)
            {
                for region in &problem.object_regions {
                    if region.enabled && region.owner_object == magnet.name {
                        let has_sharp =
                            region.material_overrides.iter().any(|over| {
                                over.parameter == plan.parameter
                                    && matches!(
                                        over.value,
                                        fullmag_ir::MaterialParameterFieldIR::Constant { .. }
                                    )
                                    && crate::material_transition::region_transition_is_sharp(
                                        region,
                                        over.parameter,
                                    )
                            }) || problem.material_parameter_fields.iter().any(|assignment| {
                                assignment.region_id.as_deref() == Some(region.region_id.as_str())
                                    && assignment.parameter == plan.parameter
                                    && matches!(
                                        assignment.value,
                                        fullmag_ir::MaterialParameterFieldIR::Constant { .. }
                                    )
                                    && crate::material_transition::region_transition_is_sharp(
                                        region,
                                        assignment.parameter,
                                    )
                            });
                        if has_sharp {
                            let has_conformal_marker =
                                crate::validate::region_is_conformal(problem, region);
                            if region.realization_policy
                                == fullmag_ir::RegionRealizationPolicyIR::Project
                            {
                                let reason = if has_conformal_marker {
                                    "explicit project policy was requested despite an available conformal domain marker"
                                } else {
                                    "no domain marker was found in the mesh"
                                };
                                plan.warnings.push(format!(
                                    "sharp parameter override for {:?} in region '{}' requires conformal boundary, but {reason}; projected approximation will be used",
                                    plan.parameter, region.region_id
                                ));
                            } else if !has_conformal_marker {
                                plan.warnings.push(format!(
                                    "sharp parameter override for {:?} in region '{}' requires conformal boundary, but no domain marker was found in the mesh; projected approximation will be used",
                                    plan.parameter, region.region_id
                                ));
                            }
                        }
                    }
                }
            }
            let (nodal_values, element_values, fallback) = match plan.parameter {
                fullmag_ir::MaterialParameterNameIR::Ms => (
                    material.ms_field.as_deref(),
                    ms_element_field,
                    material.saturation_magnetisation,
                ),
                fullmag_ir::MaterialParameterNameIR::Aex => (
                    material.a_field.as_deref(),
                    a_element_field,
                    material.exchange_stiffness,
                ),
                fullmag_ir::MaterialParameterNameIR::Alpha => {
                    (material.alpha_field.as_deref(), None, material.damping)
                }
                fullmag_ir::MaterialParameterNameIR::Ku1 => (
                    material.ku_field.as_deref(),
                    None,
                    material.uniaxial_anisotropy.unwrap_or(0.0),
                ),
                fullmag_ir::MaterialParameterNameIR::Ku2 => (
                    material.ku2_field.as_deref(),
                    None,
                    material.uniaxial_anisotropy_k2.unwrap_or(0.0),
                ),
                _ => (None, None, 0.0),
            };
            let values = element_values.or(nodal_values);
            plan.realization_location = if element_values.is_some() {
                fullmag_ir::MaterialFieldLocationIR::Element
            } else {
                fullmag_ir::MaterialFieldLocationIR::Node
            };
            let (sample_count, min, max, mean) = if let Some(values) = values {
                let min = values.iter().copied().fold(f64::INFINITY, f64::min);
                let max = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
                let mean = values.iter().sum::<f64>() / values.len() as f64;
                (values.len(), min, max, mean)
            } else {
                (node_count, fallback, fallback, fallback)
            };
            plan.realization_method = Some(
                if element_values.is_some() {
                    "conformal_domain_element_sampling"
                } else if plan
                    .warnings
                    .iter()
                    .any(|warning| warning.contains("projected approximation"))
                {
                    "projected_nodal_sampling"
                } else if problem.object_regions.iter().any(|region| {
                    region.enabled
                        && region.owner_object == magnet.name
                        && region.realization_policy
                            == fullmag_ir::RegionRealizationPolicyIR::Conformal
                }) {
                    "conformal_domain_nodal_sampling"
                } else {
                    "nodal_sampling"
                }
                .to_string(),
            );
            plan.statistics = Some(fullmag_ir::MaterialFieldStatisticsIR {
                sample_count,
                min,
                max,
                mean,
            });
        }
        material_field_plans.extend(plans);
    }
    material_field_plans
}

fn elastic_only_placeholder_material() -> fullmag_ir::MaterialIR {
    fullmag_ir::MaterialIR {
        name: "elastic_only".to_string(),
        ..Default::default()
    }
}

fn collect_elastic_only_fem_mesh_parts(
    problem: &ProblemIR,
    errors: &mut Vec<String>,
) -> (Vec<(String, fullmag_ir::MeshIR)>, Vec<Option<String>>) {
    let mut seen_geoms = BTreeSet::new();
    let mut mesh_parts = Vec::new();
    let mut mesh_sources = Vec::new();
    for module in &problem.elasticity_modules {
        let Some(geometry_name) =
            crate::mechanics::resolve_object_geometry_name(problem, &module.object_id)
        else {
            errors.push(format!(
                "elastic object '{}' has no resolvable geometry entry",
                module.object_id
            ));
            continue;
        };
        if !seen_geoms.insert(geometry_name.clone()) {
            continue;
        }
        let mesh_asset = problem
            .geometry_assets
            .as_ref()
            .and_then(|assets| {
                assets
                    .fem_mesh_assets
                    .iter()
                    .find(|asset| asset.geometry_name == geometry_name)
            })
            .cloned();
        let Some(mesh_asset) = mesh_asset else {
            errors.push(format!(
                "elastic_only geometry '{}' requires a precomputed FEM mesh asset or shared fem_domain_mesh_asset; no MeshIR was provided",
                geometry_name
            ));
            continue;
        };
        let mesh = match (&mesh_asset.mesh, &mesh_asset.mesh_source) {
            (Some(mesh), _) => mesh.clone(),
            (None, Some(source)) => match load_mesh_from_source(source) {
                Ok(mesh) => mesh,
                Err(message) => {
                    errors.push(message);
                    continue;
                }
            },
            (None, None) => {
                errors.push(format!(
                    "geometry '{}' requires a FEM mesh asset with inline mesh or mesh_source",
                    geometry_name
                ));
                continue;
            }
        };
        mesh_parts.push((geometry_name, mesh));
        mesh_sources.push(mesh_asset.mesh_source);
    }
    (mesh_parts, mesh_sources)
}

pub(crate) fn plan_fem(
    problem: &ProblemIR,
    resolved_backend: BackendTarget,
) -> Result<ExecutionPlanIR, PlanError> {
    let magnetic_p2 = p2::validate_request(problem)?;
    if problem.energy_terms.iter().any(|term| matches!(term,
        EnergyTermIR::RotatedInterfacialDmi { object_ids: Some(_), .. })) {
        return Err(PlanError { reasons: vec![
            "object-scoped RotatedInterfacialDmi is not implemented for FEM CPU/GPU; use FDM or global rDMI".to_string()
        ] });
    }
    let mut errors = Vec::new();
    crate::mtj::validate_mtj_problem_legality(problem, resolved_backend, false)?;

    let fem_hints = match &problem.backend_policy.discretization_hints {
        Some(DiscretizationHintsIR { fem: Some(fem), .. }) => fem,
        _ => {
            errors.push(
                "FEM discretization hints (order + hmax) are required for backend='fem'"
                    .to_string(),
            );
            if !errors.is_empty() {
                return Err(PlanError { reasons: errors });
            }
            unreachable!();
        }
    };

    let geometry_by_name: BTreeMap<&str, &GeometryEntryIR> = problem
        .geometry
        .entries
        .iter()
        .map(|entry| (entry.name(), entry))
        .collect();
    let region_to_geometry: BTreeMap<&str, &str> = problem
        .regions
        .iter()
        .map(|region| (region.name.as_str(), region.geometry.as_str()))
        .collect();

    let resolved_domain_mesh_asset =
        resolve_fem_domain_mesh_asset(problem, true).map_err(|message| PlanError {
            reasons: vec![message],
        })?;
    let requested_demag_realization = requested_fem_demag_realization(problem);
    // Commit 4: fail early when study_universe requires a shared domain mesh
    // but no fem_domain_mesh_asset was provided.
    if resolved_domain_mesh_asset.is_none()
        && shared_domain_mesh_requested(problem, requested_demag_realization)
    {
        return Err(PlanError {
            reasons: vec![format!(
                "{} Shared-domain FEM mesh (fem_domain_mesh_asset) was not provided. \
                     Call study.build_domain_mesh() or study.domain_mesh(...) before solving.",
                FEM_AIRBOX_DEMAG_REQUIRED_MESSAGE
            )],
        });
    }
    if resolved_domain_mesh_asset.is_none()
        && problem
            .energy_terms
            .iter()
            .any(|term| matches!(term, EnergyTermIR::Demag { .. }))
        && requested_demag_realization.requires_airbox()
    {
        return Err(PlanError {
            reasons: vec![format!(
                "{} Missing shared-domain FEM mesh with air.",
                FEM_AIRBOX_DEMAG_REQUIRED_MESSAGE
            )],
        });
    }
    let mut merged_initial_magnetization = Vec::new();
    let mut mesh_parts = Vec::with_capacity(problem.magnets.len());
    let mut mesh_sources = Vec::with_capacity(problem.magnets.len());
    let mut selected_material: Option<fullmag_ir::MaterialIR> = None;
    let mut has_heterogeneous_materials = false;
    let mut magnet_materials = BTreeMap::<String, fullmag_ir::MaterialIR>::new();
    let mut magnet_entries = Vec::with_capacity(problem.magnets.len());

    for magnet in &problem.magnets {
        let Some(geometry_name) = region_to_geometry.get(magnet.region.as_str()).copied() else {
            errors.push(format!(
                "magnet '{}' references region '{}' with no geometry binding",
                magnet.name, magnet.region
            ));
            continue;
        };
        let Some(geometry_entry) = geometry_by_name.get(geometry_name).copied() else {
            errors.push(format!(
                "magnet '{}' references geometry '{}' which is missing from geometry.entries",
                magnet.name, geometry_name
            ));
            continue;
        };
        let Some(material) = problem
            .materials
            .iter()
            .find(|candidate| candidate.name == magnet.material)
            .cloned()
        else {
            errors.push(format!(
                "magnet '{}' references missing material '{}'",
                magnet.name, magnet.material
            ));
            continue;
        };
        if let Some(reason) = validate_cubic_anisotropy_axes(&material) {
            errors.push(reason);
        }
        if let Some(reason) = validate_uniaxial_anisotropy_axis(&material) {
            errors.push(reason);
        }
        if let Some(reference_material) = selected_material.as_ref() {
            if !compatible_fem_material(reference_material, &material) {
                if !heterogeneous_fem_material_shape_supported(reference_material, &material) {
                    errors.push(format!(
                        "current multi-body FEM baseline requires shared anisotropy axes/material-law shape across magnets; '{}' is incompatible with '{}'",
                        magnet.name,
                        problem.magnets[0].name
                    ));
                } else {
                    has_heterogeneous_materials = true;
                    if should_promote_fem_material_template(reference_material, &material) {
                        selected_material = Some(material.clone());
                    }
                }
            }
        } else {
            selected_material = Some(material.clone());
        }
        magnet_materials.insert(magnet.name.clone(), material.clone());

        let texture_target_bounds =
            geometry_texture_target_bounds_in_object_space(geometry_entry);
        magnet_entries.push(MagnetPlanningEntry {
            magnet_name: magnet.name.clone(),
            geometry_name: geometry_name.to_string(),
            object_translation: geometry_object_translation(geometry_entry),
            texture_region_center_object: texture_target_bounds.map(|(center, _)| center),
            texture_target_bounds_extent: texture_target_bounds.map(|(_, extent)| extent),
            initial_magnetization: magnet.initial_magnetization.clone(),
        });

        if resolved_domain_mesh_asset.is_some() {
            continue;
        }

        let mesh_asset = problem
            .geometry_assets
            .as_ref()
            .and_then(|assets| {
                assets
                    .fem_mesh_assets
                    .iter()
                    .find(|asset| asset.geometry_name == geometry_name)
            })
            .cloned();

        let mesh_asset = match mesh_asset {
            Some(asset) => asset,
            None => {
                errors.push(format!(
                    "geometry '{}' requires a precomputed FEM mesh asset; no MeshIR was provided",
                    geometry_name
                ));
                continue;
            }
        };

        let mesh = match (&mesh_asset.mesh, &mesh_asset.mesh_source) {
            (Some(mesh), _) => mesh.clone(),
            (None, Some(source)) => match load_mesh_from_source(source) {
                Ok(mesh) => mesh,
                Err(message) => {
                    errors.push(message);
                    continue;
                }
            },
            (None, None) => {
                errors.push(format!(
                    "geometry '{}' requires a FEM mesh asset with inline mesh or mesh_source",
                    geometry_name
                ));
                continue;
            }
        };

        let sample_points_object = match object_space_sample_points(
            &mesh.nodes,
            geometry_object_translation(geometry_entry),
        ) {
            Ok(points) => points,
            Err(message) => {
                errors.push(message);
                continue;
            }
        };
        match initial_vectors_for_magnet(
            &magnet.name,
            &mesh.mesh_name,
            magnet.initial_magnetization.as_ref(),
            mesh.nodes.len(),
            Some(&mesh.nodes),
            Some(&sample_points_object),
            texture_target_bounds.map(|(center, _)| center),
            texture_target_bounds.map(|(_, extent)| extent),
        ) {
            Ok(initial_magnetization) => merged_initial_magnetization.extend(initial_magnetization),
            Err(message) => errors.push(message),
        }
        mesh_parts.push((geometry_name.to_string(), mesh));
        mesh_sources.push(mesh_asset.mesh_source);
    }
    if problem.is_elastic_only() {
        selected_material = Some(elastic_only_placeholder_material());
        if resolved_domain_mesh_asset.is_none() {
            let (elastic_parts, elastic_sources) =
                collect_elastic_only_fem_mesh_parts(problem, &mut errors);
            mesh_parts.extend(elastic_parts);
            mesh_sources.extend(elastic_sources);
        }
    }

    // Validate owner aliases before field packing. In particular, a stable
    // object ID must not also resolve to another magnet label or to an
    // ambiguous `_geom`-normalized geometry alias.
    for assignment in &problem.material_parameter_fields {
        let _ = magnet_entry_index_for_reference(
            problem,
            &magnet_entries,
            &assignment.owner_object,
            "material parameter owner_object",
        )?;
    }
    for region in problem.object_regions.iter().filter(|region| region.enabled) {
        let _ = magnet_entry_index_for_reference(
            problem,
            &magnet_entries,
            &region.owner_object,
            "object region owner",
        )?;
    }

    let mut enable_exchange = false;
    let mut enable_demag = false;
    let mut external_field = None;
    let mut demag_realization = fullmag_ir::RequestedFemDemagIR::Auto;
    let mut interfacial_dmi: Option<f64> = None;
    let mut interfacial_dmi_normal: Option<[f64; 3]> = None;
    let mut interfacial_dmi_normal_field: Option<&fullmag_ir::MaterialParameterFieldIR> = None;
    let mut rotated_interfacial_dmi: Option<f64> = None;
    let mut bulk_dmi: Option<f64> = None;
    let mut has_magnetoelastic = false;
    let mut has_oersted = false;
    let mut has_dipolar_tip_field = false;
    let mut has_thermal_noise = false;
    let mut thermal_seed_config = None;
    let mut thermal_temperature = problem.temperature;
    for term in &problem.energy_terms {
        match term {
            fullmag_ir::EnergyTermIR::Exchange => {
                if enable_exchange {
                    errors.push("Exchange is declared more than once".to_string());
                }
                enable_exchange = true;
            }
            fullmag_ir::EnergyTermIR::ThermalNoise { temperature, seed } => {
                if has_thermal_noise {
                    errors.push("ThermalNoise is declared more than once".to_string());
                }
                has_thermal_noise = true;
                if let Some(problem_temperature) = thermal_temperature {
                    if (problem_temperature - *temperature).abs() > 1.0e-6 {
                        errors.push(
                            "ThermalNoise temperature disagrees with Problem temperature"
                                .to_string(),
                        );
                    }
                }
                thermal_temperature = Some(*temperature);
                if *seed == Some(0) {
                    errors.push("ThermalNoise seed must be positive; use system entropy for an unspecified seed".to_string());
                }
                thermal_seed_config = Some(ThermalSeedConfig {
                    runtime_stream: None,
                    policy: if seed.is_some() {
                        SeedPolicy::Fixed
                    } else {
                        SeedPolicy::SystemEntropy
                    },
                    seed: *seed,
                });
            }
            fullmag_ir::EnergyTermIR::Demag { realization } => {
                if enable_demag {
                    errors.push("Demag is declared more than once".to_string());
                }
                enable_demag = true;
                demag_realization = *realization;
            }
            fullmag_ir::EnergyTermIR::Zeeman { b } => {
                if external_field.is_some() {
                    errors.push("Zeeman is declared more than once".to_string());
                }
                external_field = Some([b[0] / MU0, b[1] / MU0, b[2] / MU0]);
            }
            fullmag_ir::EnergyTermIR::InterfacialDmi {
                d,
                interface_normal,
                interface_normal_field,
            } => {
                if interfacial_dmi.is_some() {
                    errors.push("InterfacialDmi is declared more than once".to_string());
                }
                interfacial_dmi = Some(*d);
                interfacial_dmi_normal = *interface_normal;
                interfacial_dmi_normal_field = interface_normal_field.as_ref();
            }
            fullmag_ir::EnergyTermIR::BulkDmi { d } => {
                if bulk_dmi.is_some() {
                    errors.push("BulkDmi is declared more than once".to_string());
                }
                bulk_dmi = Some(*d);
            }
            fullmag_ir::EnergyTermIR::RotatedInterfacialDmi { d, .. } => {
                if rotated_interfacial_dmi.replace(*d).is_some() {
                    errors.push("RotatedInterfacialDmi is declared more than once".to_string());
                }
            }
            fullmag_ir::EnergyTermIR::OerstedCylinder { .. }
            | fullmag_ir::EnergyTermIR::OerstedField { .. } => {
                // Oersted field: extracted separately below.
                has_oersted = true;
            }
            fullmag_ir::EnergyTermIR::StaticFieldMap { .. } => {
                errors.push(
                    "StaticFieldMap is not executable in the current FEM path; use the qualified single-grid FDM lane"
                        .to_string(),
                );
            }
            fullmag_ir::EnergyTermIR::Magnetoelastic { .. } => {
                if has_magnetoelastic && !problem.study.disables_mechanics() {
                    errors.push("Magnetoelastic is declared more than once".to_string());
                }
                has_magnetoelastic = true;
            }
            fullmag_ir::EnergyTermIR::DipolarTipField { .. } => {
                has_dipolar_tip_field = true;
            }
        }
    }
    if thermal_temperature.is_some_and(|t| t > 0.0) && thermal_seed_config.is_none() {
        thermal_seed_config = Some(ThermalSeedConfig {
            runtime_stream: None,
            policy: SeedPolicy::SystemEntropy,
            seed: None,
        });
    }
    if interfacial_dmi.is_some() {
        match resolve_interfacial_dmi_normal(interfacial_dmi_normal) {
            Ok(normal) => interfacial_dmi_normal = normal,
            Err(reason) => errors.push(reason),
        }
    } else {
        interfacial_dmi_normal = None;
    }
    let has_material_interfacial_dmi = magnet_materials.values().any(|material| {
        material.interfacial_dmi.is_some()
            || material
                .dind_field
                .as_ref()
                .is_some_and(|values: &Vec<f64>| !values.is_empty())
    }) || problem
        .material_parameter_fields
        .iter()
        .any(|f| f.parameter == fullmag_ir::MaterialParameterNameIR::Dind)
        || problem.object_regions.iter().any(|r| {
            r.enabled
                && r.material_overrides
                    .iter()
                    .any(|o| o.parameter == fullmag_ir::MaterialParameterNameIR::Dind)
        });
    let has_material_bulk_dmi = magnet_materials.values().any(|material| {
        material.bulk_dmi.is_some()
            || material
                .dbulk_field
                .as_ref()
                .is_some_and(|values: &Vec<f64>| !values.is_empty())
    });
    if rotated_interfacial_dmi.is_some()
        && (interfacial_dmi.is_some()
            || bulk_dmi.is_some()
            || has_material_interfacial_dmi
            || has_material_bulk_dmi)
    {
        errors.push(
            "RotatedInterfacialDmi cannot be combined with InterfacialDmi or BulkDmi until independent native field and energy channels are implemented"
                .to_string(),
        );
    }
    let has_any_mechanics =
        has_magnetoelastic || crate::mechanics::problem_has_v2_mechanics(problem);
    if !(enable_exchange
        || enable_demag
        || external_field.is_some()
        || interfacial_dmi.is_some()
        || rotated_interfacial_dmi.is_some()
        || bulk_dmi.is_some()
        || has_material_interfacial_dmi
        || has_material_bulk_dmi
        || has_any_mechanics
        || has_oersted
        || has_dipolar_tip_field)
    {
        errors.push(
            "the current FEM planning baseline requires at least one of Exchange, Demag, Zeeman, InterfacialDmi, RotatedInterfacialDmi, BulkDmi, Oersted, or Magnetoelastic"
                .to_string(),
        );
    }
    let has_open_magnetic_boundary = problem.pbc.as_ref().is_none_or(|pbc| {
        pbc.axes
            .iter()
            .any(|axis| matches!(axis, fullmag_ir::AxisBoundary::Open))
    });
    if rotated_interfacial_dmi.is_some_and(|d| d != 0.0)
        && has_open_magnetic_boundary
        && !enable_exchange
    {
        errors.push(
            "RotatedInterfacialDmi with open magnetic boundaries requires Exchange for the coupled natural boundary condition"
                .to_string(),
        );
    }

    let has_fem_mtj_tunnel_transport = resolved_backend == BackendTarget::Fem
        && problem.tunnel_barriers.iter().any(|tb| {
            tb.enabled && crate::mtj::is_fem_supported_barrier_formulation(tb.barrier_formulation)
        });
    let has_fem_mtj_circuit_rf = has_fem_mtj_tunnel_transport
        && (matches!(problem.study, fullmag_ir::StudyIR::RfFrequencySweep { .. })
            || problem
                .external_circuits
                .iter()
                .any(|circ| circ.enabled && circ.rf_power_dbm.is_some()));
    let has_fem_mtj_oersted = has_fem_mtj_tunnel_transport
        && (problem.energy_terms.iter().any(|term| {
            matches!(
                term,
                fullmag_ir::EnergyTermIR::OerstedField {
                    model: fullmag_ir::OerstedFieldModelIR::FromCurrentSolution,
                    ..
                }
            )
        }) || problem.external_circuits.iter().any(|circ| {
            circ.enabled
                && (circ.topology == fullmag_ir::ExternalCircuitTopologyIR::SeriesRectenna
                    || circ.field_line_drive.is_some())
        }));

    crate::validate::validate_executable_outputs_with_mtj(
        &problem.study.sampling().outputs,
        enable_exchange,
        enable_demag,
        external_field.is_some(),
        has_fem_mtj_oersted
            || problem.energy_terms.iter().any(|term| {
                matches!(
                    term,
                    fullmag_ir::EnergyTermIR::OerstedCylinder { .. }
                        | fullmag_ir::EnergyTermIR::OerstedField { .. }
                )
            }),
        interfacial_dmi.is_some() || has_material_interfacial_dmi,
        bulk_dmi.is_some() || has_material_bulk_dmi,
        false,
        rotated_interfacial_dmi.is_some(),
        true,
        has_any_mechanics && !problem.study.disables_mechanics(),
        crate::validate::MechanicalOutputMode::for_problem(problem, resolved_backend),
        problem
            .energy_terms
            .iter()
            .any(|term| matches!(term, fullmag_ir::EnergyTermIR::ThermalNoise { .. })),
        has_mqs_antenna_field_source(problem) || has_prescribed_zeeman_mask_source(problem),
        problem.field_drives.iter().any(|drive| crate::util::field_drive_is_active(drive, problem))
            || !crate::mask_field::active_mask_field_drives(problem).is_empty()
            || problem.solved_antenna_drives.iter().any(|drive| {
                drive.peak_current_a.is_finite()
                    && drive.peak_current_a != 0.0
                    && crate::util::drive_activation_is_active(&drive.activation, problem)
            }),
        !problem.spin_transport_modules.is_empty(),
        has_fem_mtj_tunnel_transport,
        has_fem_mtj_circuit_rf,
        !problem.magnets.is_empty(),
        &mut errors,
    );
    if problem.backend_policy.execution_precision != ExecutionPrecision::Double {
        errors.push(fem_single_precision_rejection(
            runtime_requests_cuda(problem),
            "native FEM time-domain",
        ));
    }

    let controls = planned_study_controls(problem, resolved_backend, &mut errors);
    let requested_integrator = controls.requested_integrator;
    let integrator = controls.integrator;
    let fixed_timestep = controls.fixed_timestep;
    let gyromagnetic_ratio = controls.gyromagnetic_ratio;
    let relaxation = controls.relaxation;
    let adaptive_timestep = controls.adaptive_timestep;
    let field_refresh = controls.field_refresh;

    if thermal_temperature.is_some_and(|t| t > 0.0)
        && adaptive_timestep.is_some()
        && runtime_requests_cuda(problem)
    {
        errors.push(
            "FEM GPU thermal noise requires a fixed timestep (e.g., Heun with fixed dt); adaptive thermal SDE stepping is unsupported on strict GPU"
                .to_string(),
        );
        if problem.tunnel_barriers.iter().any(|tb| tb.enabled) {
            errors.push(format!(
                "{}: forced GPU thermal FEM MTJ requires a fixed timestep",
                crate::mtj::ERR_MTJ_FORCED_GPU_FALLBACK_FORBIDDEN
            ));
        }
    }

    if fem_hints.gpu_bb_preconditioner.is_some()
        && (!runtime_requests_cuda(problem)
            || (!relaxation.as_ref().is_some_and(|control| {
                control.algorithm == fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb
            }) && !problem.study.uses_projected_gradient_bb()))
    {
        errors.push(
            "fem.gpu_bb_preconditioner requires explicit GPU projected_gradient_bb execution"
                .to_string(),
        );
    }

    if let Some(policy) = fem_hints.demag_solver_policy.as_ref() {
        let strategy = policy.gpu_strategy.trim().to_ascii_lowercase();
        if !matches!(strategy.as_str(), "auto" | "cg_amg" | "cudss" | "cudss_fp32") {
            errors.push(format!(
                "fem.demag_solver_policy.gpu_strategy must be one of 'auto', 'cg_amg', 'cudss', or 'cudss_fp32'; got '{}'",
                policy.gpu_strategy
            ));
        }
    }

    let requested_static_pbc = problem
        .pbc
        .as_ref()
        .is_some_and(|pbc| pbc.has_any_periodic());

    if !errors.is_empty() {
        return Err(PlanError { reasons: errors });
    }

    let requested_demag_solver_policy = fem_hints.demag_solver_policy.clone();
    let mut demag_solver_policy = requested_demag_solver_policy.clone();
    let mut direct_minimizer_demag_policy_note = None;
    if enable_demag
        && relaxation
            .as_ref()
            .is_some_and(|control| is_direct_relaxation_minimizer(control.algorithm))
    {
        let algorithm = relaxation
            .as_ref()
            .expect("checked direct-minimizer relaxation")
            .algorithm;
        match demag_solver_policy.as_mut() {
            Some(policy) if policy.rtol > FEM_DIRECT_MINIMIZER_DEMAG_RTOL_MAX => {
                return Err(PlanError {
                    reasons: vec![format!(
                        "FEM {} with demag requires demag_solver_policy.rtol <= 1e-12 for strict Armijo energy resolution; requested rtol={:.6e}",
                        algorithm.as_str(),
                        policy.rtol,
                    )],
                });
            }
            Some(policy) => {
                direct_minimizer_demag_policy_note = Some(format!(
                    "FEM direct-minimizer demag solver policy: algorithm={} requested_rtol={:.6e} resolved_rtol={:.6e}",
                    algorithm.as_str(),
                    policy.rtol,
                    policy.rtol,
                ));
            }
            None => {
                let mut policy = fullmag_ir::FemLinearSolverPolicy::default();
                policy.rtol = FEM_DIRECT_MINIMIZER_DEMAG_RTOL_MAX;
                direct_minimizer_demag_policy_note = Some(format!(
                    "FEM direct-minimizer demag solver policy: algorithm={} requested=default resolved_rtol={:.6e}",
                    algorithm.as_str(),
                    policy.rtol,
                ));
                demag_solver_policy = Some(policy);
            }
        }
    }

    let (legacy_magnetoelastic, legacy_mechanics) = if crate::mechanics::problem_has_v2_mechanics(problem) {
        (None, None)
    } else {
        resolve_fem_magnetoelastic_plan(problem)?
            .map(|(magnetoelastic, mechanics)| (Some(magnetoelastic), Some(mechanics)))
            .unwrap_or((None, None))
    };
    let current_transports =
        resolve_current_transports(problem, CurrentTransportExecutableLane::Fem)?;
    let spin_torque = if crate::mtj::has_fem_mtj_tunnel_transport(problem)
        && crate::spin_torque::has_only_mtj_interface_cpp_spin_torque_modules(problem)?
    {
        LegacySpinTorqueFields::default()
    } else {
        resolve_legacy_spin_torque(problem, SpinTorqueExecutableLane::Fem, &current_transports)?
    };
    let sot = resolve_sot_fields(problem, &current_transports, true)?;

    let base_material = selected_material.unwrap_or_else(elastic_only_placeholder_material);
    let geometry_to_object_id = geometry_to_object_id_map_with_solids(problem, &magnet_entries);
    let (mesh, raw_object_segments, mesh_source, mut initial_magnetization) =
        if let Some(domain_asset) = resolved_domain_mesh_asset.as_ref() {
            let mut initial = if problem.is_elastic_only() {
                Vec::new()
            } else {
                vec![[0.0, 0.0, 0.0]; domain_asset.mesh.nodes.len()]
            };
            for entry in &magnet_entries {
                let matching_segments = domain_asset
                    .object_segments
                    .iter()
                    .filter(|segment| segment_matches_magnet_entry(segment, entry))
                    .collect::<Vec<_>>();
                if matching_segments.is_empty() {
                    return Err(PlanError {
                        reasons: vec![format!(
                            "shared-domain FEM mesh asset is missing a segment for geometry '{}'",
                            entry.geometry_name
                        )],
                    });
                };
                assign_domain_initial_for_segments(
                    &mut initial,
                    &domain_asset.mesh,
                    &domain_asset.mesh_parts,
                    &matching_segments,
                    entry,
                )?;
            }
            (
                domain_asset.mesh.clone(),
                domain_asset.object_segments.clone(),
                domain_asset.mesh_source.clone(),
                initial,
            )
        } else {
            let (mesh, object_segments) =
                merge_fem_meshes(&mesh_parts).map_err(|message| PlanError {
                    reasons: vec![message],
                })?;
            let mesh_source = if mesh_parts.len() == 1 {
                mesh_sources.first().cloned().flatten()
            } else {
                None
            };
            (
                mesh,
                object_segments,
                mesh_source,
                merged_initial_magnetization,
            )
        };
    let object_segments = remap_segment_object_ids(&raw_object_segments, &geometry_to_object_id)?;
    let mesh_build_report = resolved_domain_mesh_asset
        .as_ref()
        .and_then(|asset| asset.build_report.clone());
    reject_unsupported_mixed_topology(problem, &mesh, mesh_build_report.as_ref()).map_err(
        |reason| PlanError {
            reasons: vec![reason],
        },
    )?;
    let n_nodes = mesh.nodes.len();
    let n_elements = mesh.cell_count();
    let mesh_name = mesh.mesh_name.clone();
    let domain_mesh_mode = resolved_domain_mesh_mode_for_report(&mesh, mesh_build_report.as_ref());
    let mut periodic_mesh_certificate_v6 = None;
    if !requested_static_pbc && !mesh.periodic_node_pairs.is_empty() {
        return Err(PlanError {
            reasons: vec![
                "FEM static/time-domain mesh.periodic_node_pairs require ProblemIR.pbc to declare \
                 the physical PBC intent; mesh periodic-pair metadata is topology only and must not \
                 enable periodic physics implicitly."
                    .to_string(),
            ],
        });
    }
    if rotated_interfacial_dmi.is_some_and(|d| d != 0.0) && !mesh.periodic_node_pairs.is_empty() {
        return Err(PlanError {
            reasons: vec![
                "FEM RotatedInterfacialDmi with periodic node pairs is unsupported until the weak residual and mass projection are reduced over periodic node classes"
                    .to_string(),
            ],
        });
    }
    if requested_static_pbc && mesh.periodic_node_pairs.is_empty() {
        return Err(PlanError {
            reasons: vec![
                "FEM static/time-domain PBC requires mesh.periodic_node_pairs metadata; provide a \
                 periodic FEM mesh or use the FEM eigen solver with spin_wave_bc='periodic'/'floquet'."
                    .to_string(),
            ],
        });
    }
    if requested_static_pbc {
        let requested_axes = requested_problem_pbc_axes(problem);
        let mesh_axes = periodic_boundary_axes(&mesh);
        if mesh_axes.is_empty() {
            return Err(PlanError {
                reasons: vec![format!(
                    "FEM static/time-domain PBC requires mesh periodic axes to be inferable from \
                     mesh.periodic_boundary_pairs axis_hint, pair_id, or translation; ProblemIR.pbc \
                     axes are {}.",
                    axis_set_label(&requested_axes)
                )],
            });
        }
        if mesh_axes != requested_axes {
            return Err(PlanError {
                reasons: vec![format!(
                    "FEM static/time-domain PBC mesh periodic axes ({}) must match ProblemIR.pbc \
                     axes ({}); mesh periodic-pair metadata is topology only and must not add or \
                     replace physical PBC axes.",
                    axis_set_label(&mesh_axes),
                    axis_set_label(&requested_axes)
                )],
            });
        }
    }
    if !mesh.periodic_node_pairs.is_empty() && enable_demag {
        if !problem
            .pbc
            .as_ref()
            .is_some_and(|pbc| pbc.demag == fullmag_ir::FdmDemagPeriodicityIR::PeriodicAirboxK0)
        {
            return Err(PlanError {
                reasons: vec![
                    "FEM static/time-domain demag PBC requires ProblemIR.pbc.demag='periodic_airbox_k0'; \
                     use study.pbc(..., demag='periodic_airbox_k0') so the dipolar boundary condition \
                     is explicit instead of relying on mesh metadata or an open demag contract."
                        .to_string(),
                ],
            });
        }
        if mesh.periodic_boundary_pairs.is_empty() {
            return Err(PlanError {
                reasons: vec![format!(
                    "FEM demag PBC requires mesh.periodic_boundary_pairs metadata (needed to \
                     identify open vs periodic seam faces for Robin boundary assembly); mesh '{}' \
                     has {} periodic_node_pairs but no periodic_boundary_pairs. Regenerate the \
                     mesh with periodic boundary pair metadata.",
                    mesh_name,
                    mesh.periodic_node_pairs.len()
                )],
            });
        }
        if periodic_boundary_axes(&mesh).len() >= 3 {
            return Err(PlanError {
                reasons: vec![
                    "fully periodic 3D FEM demag is not supported in the static/time-domain \
                     airbox slice; use at least one open axis with an explicit airbox boundary \
                     policy or disable periodic demag"
                        .to_string(),
                ],
            });
        }
        periodic_mesh_certificate_v6 = Some(mesh.periodic_mesh_certificate_v6().map_err(
            |certificate_errors| {
                PlanError {
                    reasons: certificate_errors
                        .into_iter()
                        .map(|reason| format!("FEM periodic mesh certificate v6: {reason}"))
                        .collect(),
                }
            },
        )?);
        // Demag PBC with open boundary: allowed (P^T A P reduction via Rust reference path).
        // Fully 3D periodic demag is not supported in v1.
    }
    if enable_demag
        && shared_domain_mesh_requested(problem, demag_realization)
        && domain_mesh_mode != fullmag_ir::FemDomainMeshModeIR::SharedDomainMeshWithAir
    {
        return Err(PlanError {
            reasons: vec![format!(
                "{} Shared-domain FEM was requested, but the resolved final FEM mesh has no air region. Materialize a conformal domain mesh with air via study.build_domain_mesh() / study.domain_mesh(...).",
                FEM_AIRBOX_DEMAG_REQUIRED_MESSAGE
            )],
        });
    }
    let mut resolved_mesh_parts = if let Some(domain_asset) = resolved_domain_mesh_asset.as_ref() {
        let mut parts = domain_asset.mesh_parts.clone();
        // Remap geometry-name object_ids to magnet/object-name object_ids so that
        // the frontend can match them against the selected object id (e.g. "nanoflower_left"
        // instead of "nanoflower_left_geom").
        for part in &mut parts {
            if let Some(ref geo_id) = part.object_id.clone() {
                let mut mapped = geometry_to_object_id.get(geo_id.as_str()).copied();
                if mapped.is_none() && geo_id.ends_with("_geom") {
                    mapped = geometry_to_object_id
                        .get(&geo_id[..geo_id.len() - 5])
                        .copied();
                }
                if let Some(mapped) = mapped {
                    part.object_id = Some(mapped.to_string());
                }
            }
        }
        parts
    } else {
        build_mesh_parts_from_segments(&mesh, &object_segments, domain_mesh_mode)
    };
    assign_material_ids_to_mesh_parts(&mut resolved_mesh_parts, &magnet_entries, &magnet_materials);
    apply_fem_region_texture_overrides(
        problem,
        &mesh,
        &resolved_mesh_parts,
        &object_segments,
        &magnet_entries,
        &mut initial_magnetization,
    )?;
    // Populate region_materials whenever multiple magnetic bodies are present (not only for
    // heterogeneous materials), because the runner uses region_materials to resolve which
    // element markers are magnetic vs. air when multiple non-zero markers exist.
    let needs_region_materials = has_heterogeneous_materials || magnet_entries.len() > 1;
    let region_materials = if needs_region_materials {
        build_region_materials(&mesh, &object_segments, &magnet_materials)
    } else {
        Vec::new()
    };

    let region_build = build_region_material_fields(
        problem,
        &base_material,
        &mesh,
        &object_segments,
        &magnet_materials,
        interfacial_dmi,
        interfacial_dmi_normal,
        interfacial_dmi_normal_field,
    )?;
    let mut material = region_build.material;
    let anisotropy_axis_field = region_build.anisotropy_axis_field;
    let exchange_normal_field = region_build.exchange_normal_field;
    let dmi_normal_field = region_build.dmi_normal_field;
    let voronoi_realizations = region_build.voronoi_realizations;
    let voronoi_grain_ids_by_object = region_build.voronoi_grain_ids_by_object;
    let region_a_values = region_build.a_values;
    if magnetic_p2 && problem.magnets.len() > 1 && mesh.quadratic_geometry.is_none() {
        return Err(PlanError { reasons: vec![
            "Multi-material P2 relaxation requires a verified quadratic mesh. fallback=none".into(),
        ] });
    }
    let mapped_dg0 = mesh.quadratic_geometry.is_some() && problem.magnets.len() > 1;
    let (ms_element_field, mut a_element_field, mapped_regions) = if mapped_dg0 {
        p2::validate_mapped_request(problem, &mesh).map_err(|reason| PlanError {
            reasons: vec![reason],
        })?;
        // Never discard an authored nodal field. The legacy conformal builder
        // fills air from the template material and cannot be used for Q2.
        if problem.allows_zero_ms()
            || !problem.material_parameter_fields.is_empty()
            || magnet_materials.values().any(|m| m.ms_field.is_some() || m.a_field.is_some())
        {
            return Err(PlanError { reasons: vec![
                "Mapped DG0 requires uniquely defined positive Ms and A per body. fallback=none".into(),
            ] });
        }
        let data = mapped_rf_material(problem, &mesh, &resolved_mesh_parts, material.damping)?;
        let (ms, a) = data.cell_fields(&mesh, material.damping)
            .map_err(|reason| PlanError { reasons: vec![reason] })?;
        // Generated nodal samples at an interface cannot represent this jump.
        material.ms_field = None;
        material.a_field = None;
        (Some(ms), Some(a), Some(data.regions))
    } else {
        let (ms, a) = build_conformal_region_element_fields(
            problem,
            &base_material,
            &mesh,
            &object_segments,
            &magnet_materials,
        )?;
        (ms, a, None)
    };
    if !voronoi_grain_ids_by_object.is_empty() {
        let has_gb_scaling = problem.voronoi_fields.iter().any(|spec| {
            voronoi_grain_ids_by_object.contains_key(&spec.object_id)
                && (spec.gb_exchange_scale - 1.0).abs() > 1e-12
        });
        if has_gb_scaling {
            let mut elem_a = a_element_field.unwrap_or_else(|| {
                (0..mesh.cell_count())
                    .map(|elem_idx| {
                        let Some(nodes) = mesh.cells.item_nodes(elem_idx) else {
                            return base_material.exchange_stiffness;
                        };
                        if nodes.is_empty() {
                            return base_material.exchange_stiffness;
                        }
                        let sum: f64 = nodes
                            .iter()
                            .map(|&nid| region_a_values[nid as usize])
                            .sum();
                        sum / nodes.len() as f64
                    })
                    .collect()
            });
            for spec in &problem.voronoi_fields {
                if (spec.gb_exchange_scale - 1.0).abs() <= 1e-12 {
                    continue;
                }
                let Some(node_gids) = voronoi_grain_ids_by_object.get(&spec.object_id) else {
                    continue;
                };
                let mut owner_names: Vec<&str> = vec![spec.object_id.as_str()];
                if let Some(m) = problem.magnets.iter().find(|m| {
                    m.name == spec.object_id || m.object_id.as_deref() == Some(spec.object_id.as_str())
                }) {
                    if !owner_names.contains(&m.name.as_str()) {
                        owner_names.push(m.name.as_str());
                    }
                    if let Some(oid) = m.object_id.as_deref() {
                        if !owner_names.contains(&oid) {
                            owner_names.push(oid);
                        }
                    }
                }
                let matching_segments: Vec<&fullmag_ir::FemObjectSegmentIR> = object_segments
                    .iter()
                    .filter(|seg| {
                        seg.object_id != AIR_OBJECT_SEGMENT_ID
                            && owner_names.contains(&seg.object_id.as_str())
                    })
                    .collect();
                let owned_elements: Vec<usize> = if !matching_segments.is_empty() {
                    matching_segments
                        .into_iter()
                        .flat_map(|seg| {
                            let start = (seg.element_start as usize).min(mesh.cell_count());
                            let end = start
                                .saturating_add(seg.element_count as usize)
                                .min(mesh.cell_count());
                            start..end
                        })
                        .filter(|&elem_idx| {
                            mesh.element_markers.get(elem_idx).copied().unwrap_or(1) != 0
                        })
                        .collect()
                } else if object_segments
                    .iter()
                    .all(|seg| seg.object_id == AIR_OBJECT_SEGMENT_ID)
                    && problem.magnets.len() == 1
                {
                    (0..mesh.cell_count())
                        .filter(|&elem_idx| {
                            mesh.element_markers.get(elem_idx).copied().unwrap_or(1) != 0
                        })
                        .collect()
                } else {
                    Vec::new()
                };
                for elem_idx in owned_elements {
                    let Some(nodes) = mesh.cells.item_nodes(elem_idx) else {
                        continue;
                    };
                    let mut first_gid: Option<u32> = None;
                    let mut spans_grains = false;
                    for &nid in nodes {
                        if let Some(gid) = node_gids.get(nid as usize).copied().flatten() {
                            match first_gid {
                                None => first_gid = Some(gid),
                                Some(prev) if prev != gid => {
                                    spans_grains = true;
                                    break;
                                }
                                _ => {}
                            }
                        }
                    }
                    if spans_grains {
                        elem_a[elem_idx] *= spec.gb_exchange_scale;
                    }
                }
            }
            material.a_field = None;
            a_element_field = Some(elem_a);
        }
    }
    let (shared_ms_jump, shared_a_jump) =
        detect_conformal_shared_node_jumps(&mesh, &object_segments, &magnet_materials)?;
    let has_explicit_nodal_override = |parameter: fullmag_ir::MaterialParameterNameIR| {
        problem
            .material_parameter_fields
            .iter()
            .any(|assignment| assignment.region_id.is_none() && assignment.parameter == parameter)
    };
    if shared_ms_jump
        && ms_element_field.is_some()
        && !has_explicit_nodal_override(fullmag_ir::MaterialParameterNameIR::Ms)
    {
        material.ms_field = None;
    }
    if shared_a_jump
        && a_element_field.is_some()
        && !has_explicit_nodal_override(fullmag_ir::MaterialParameterNameIR::Aex)
    {
        material.a_field = None;
    }
    if let Some(reason) =
        exclusive_coefficient_realization_error(&material, &ms_element_field, &a_element_field)
    {
        return Err(PlanError {
            reasons: vec![reason],
        });
    }
    if let Some(reason) = rotated_dmi_exchange_stiffness_error(
        rotated_interfacial_dmi,
        has_open_magnetic_boundary,
        enable_exchange,
        &mesh,
        &material,
        a_element_field.as_deref(),
    ) {
        return Err(PlanError {
            reasons: vec![reason],
        });
    }
    let requires_consistent_mass_exchange = false;

    if periodic_mesh_certificate_v6.is_some() {
        periodic_mesh_certificate_v6 = Some(
            mesh.periodic_mesh_certificate_v6_with_material_and_nodal_fields(
                ms_element_field.as_deref(),
                a_element_field.as_deref(),
                material.ms_field.as_deref(),
                material.a_field.as_deref(),
            )
            .map(|certificate| {
                fullmag_ir::MeshIR::periodic_certificate_with_region_identity(
                    certificate,
                    &problem.object_regions,
                )
            })
            .map_err(|certificate_errors| PlanError {
                reasons: certificate_errors
                    .into_iter()
                    .map(|reason| format!("FEM periodic region/material certificate v6: {reason}"))
                    .collect(),
            })?,
        );
    }

    if interfacial_dmi.is_none() {
        interfacial_dmi = material.interfacial_dmi;
    }
    if bulk_dmi.is_none() {
        bulk_dmi = material.bulk_dmi;
    }
    if interfacial_dmi.is_some()
        || material
            .dind_field
            .as_ref()
            .is_some_and(|values| !values.is_empty())
    {
        match resolve_interfacial_dmi_normal(interfacial_dmi_normal) {
            Ok(normal) => interfacial_dmi_normal = normal,
            Err(reason) => {
                return Err(PlanError {
                    reasons: vec![reason],
                });
            }
        }
    }
    let domain_frame = problem_domain_frame(problem)
        .map(|frame| frame.with_mesh_bounds(mesh_bounds(&mesh)))
        .and_then(DomainFrameIR::finalized);

    // S07: Auto-resolve demag realization.
    // Phase-1A: normalize legacy variants and reject unimplemented models.
    let demag_realization = demag_realization.normalized();
    if !demag_realization.is_implemented() {
        return Err(PlanError {
            reasons: vec![format!(
                "Demag model '{}' is not yet implemented. Currently supported: airbox and fredkin_koehler.",
                demag_realization.model_name(),
            )],
        });
    }

    let resolved_demag_realization: Option<fullmag_ir::ResolvedFemDemagIR> = if enable_demag {
        let has_air_elements = mesh_has_air_elements_for_report(&mesh, mesh_build_report.as_ref());
        if demag_realization.requires_airbox() && !has_air_elements {
            return Err(PlanError {
                reasons: vec![format!(
                    "{} The resolved FEM mesh has no air elements.",
                    FEM_AIRBOX_DEMAG_REQUIRED_MESSAGE
                )],
            });
        }
        Some(match demag_realization {
            fullmag_ir::RequestedFemDemagIR::PoissonDirichlet => {
                fullmag_ir::ResolvedFemDemagIR::PoissonDirichlet
            }
            fullmag_ir::RequestedFemDemagIR::PoissonRobin => {
                fullmag_ir::ResolvedFemDemagIR::PoissonRobin
            }
            fullmag_ir::RequestedFemDemagIR::Auto => fullmag_ir::ResolvedFemDemagIR::PoissonRobin,
            // Unimplemented models are already rejected above.
            fullmag_ir::RequestedFemDemagIR::Bem => fullmag_ir::ResolvedFemDemagIR::Bem,
            fullmag_ir::RequestedFemDemagIR::FredkinKoehler => {
                fullmag_ir::ResolvedFemDemagIR::FredkinKoehler
            }
            fullmag_ir::RequestedFemDemagIR::Fmm => fullmag_ir::ResolvedFemDemagIR::Fmm,
        })
    } else {
        None
    };
    validate_fem_demag_accuracy_contract(problem, &mesh, resolved_demag_realization)?;
    if enable_demag {
        if let Some(cert_v3) = mesh_build_report
            .as_ref()
            .and_then(|report| report.mixed_layer_topology_certificate_v3.as_ref())
            .filter(|cert| {
                cert.body_separation_pairs
                    .iter()
                    .any(|pair| pair.contact_state == "touching_split_interface")
            })
        {
            let is_airbox = matches!(
                resolved_demag_realization,
                Some(
                    fullmag_ir::ResolvedFemDemagIR::PoissonRobin
                        | fullmag_ir::ResolvedFemDemagIR::PoissonDirichlet
                )
            );
            let has_ties = !cert_v3.scalar_potential_tie_pairs.is_empty();
            if problem.backend_policy.execution_precision
                != fullmag_ir::ExecutionPrecision::Double
                || !is_airbox
                || !has_ties
                || !mesh.periodic_node_pairs.is_empty()
            {
                return Err(PlanError {
                    reasons: vec![
                        "fem_mtj_touching_split_interface_demag_unsupported: touching_split_interface demag requires FEM FP64 Airbox (PoissonRobin/PoissonDirichlet) with non-empty scalar_potential_tie_pairs and non-periodic mesh; fallback=none"
                            .to_string(),
                    ],
                });
            }
        }
    }
    let air_box_config =
        build_air_box_config(problem, &mesh, resolved_demag_realization).map_err(|reason| {
            PlanError {
                reasons: vec![reason],
            }
        })?;
    let universe_note = study_universe_planner_note(
        problem,
        &mesh,
        resolved_demag_realization,
        air_box_config.as_ref(),
    );

    let allow_order_2_mechanics =
        crate::mechanics::problem_has_v2_mechanics(problem) && fem_hints.order == 2;
    if fem_hints.order != 1 && !allow_order_2_mechanics && !magnetic_p2 {
        return Err(PlanError {
            reasons: vec![format!(
                "Unsupported FEM order {} for this study",
                fem_hints.order,
            )],
        });
    }

    let dind_field = material.dind_field.clone();
    if dind_field.is_some() && interfacial_dmi.is_none() {
        interfacial_dmi = Some(0.0);
    }
    let dbulk_field = material.dbulk_field.clone();
    let allow_zero_ms = problem.allows_zero_ms();
    let llb = crate::material::resolve_llb_plan(
        problem,
        material.curie_temperature,
        material.curie_temperature_field.clone(),
        problem.backend_policy.execution_precision,
    )
    .map_err(|e| PlanError { reasons: vec![e] })?;
    if (material.exchange_stiffness_perp.is_some()
        || material.a_perp_field.is_some()
        || allow_zero_ms
        || llb.is_some())
        && problem.backend_policy.execution_precision != fullmag_ir::ExecutionPrecision::Double
    {
        return Err(PlanError {
            reasons: vec![
                "fem_vdw_thermo_llb_requires_fp64: vdW anisotropic exchange (A_perp), paramagnetic zero-Ms masking, and LLB dynamics require execution_precision='double'"
                    .to_string(),
            ],
        });
    }
    let antenna_zeeman_masks = resolve_prescribed_zeeman_masks(problem, &mesh.nodes, None)?;
    let active_field_drives: Vec<_> = problem
        .field_drives
        .iter()
        .filter(|drive| crate::util::field_drive_is_active(drive, problem))
        .cloned()
        .collect();
    let field_drive_geometry_masks = active_field_drives
        .iter()
        .filter_map(|drive| {
            let fullmag_ir::FieldSpatialProfileIR::GeometryMask { object_id, .. } =
                &drive.spatial_profile
            else {
                return None;
            };
            problem
                .geometry
                .entries
                .iter()
                .find(|entry| entry.name() == object_id)
                .cloned()
        })
        .collect();
    let spin_torque_target = spin_torque
        .slonczewski_target
        .as_ref()
        .or(spin_torque.zhang_li_target.as_ref());
    let (stt_active_node_mask, stt_active_element_mask) = match spin_torque_target {
        Some(target) => {
            let (nodes, elements) = materialize_fem_spin_torque_target_masks(
                target,
                problem,
                &magnet_entries,
                &mesh,
                &object_segments,
            )?;
            (Some(nodes), Some(elements))
        }
        None => (None, None),
    };
    let stt_contract = spin_torque
        .slonczewski_formula_version
        .as_ref()
        .or(spin_torque.zhang_li_formula_version.as_ref())
        .map(|formula_version| fullmag_ir::FemSpinTorquePlanIR {
            formula_version: formula_version.clone(),
            operator_version: spin_torque.zhang_li_operator_version.clone(),
            realization_version: spin_torque.slonczewski_realization_version.clone(),
            target: spin_torque_target.cloned(),
            stack_normal: spin_torque.slonczewski_stack_normal,
            lande_g: spin_torque.zhang_li_lande_g,
            active_node_mask: stt_active_node_mask,
            active_element_mask: stt_active_element_mask,
            sot_current_density: None,
            sot_xi_dl: None,
            sot_xi_fl: None,
            sot_sigma: None,
            sot_thickness: None,
            sot_envelope: None,
            sot_drive: None,
        });
    let sot_active_node_mask = sot
        .target
        .as_ref()
        .map(|target| {
            materialize_fem_spin_torque_target_masks(
                target,
                problem,
                &magnet_entries,
                &mesh,
                &object_segments,
            )
            .map(|(nodes, _elements)| nodes)
        })
        .transpose()?;
    let spin_torque_contract = stt_contract.or_else(|| {
        sot.formula_version
            .map(|formula_version| fullmag_ir::FemSpinTorquePlanIR {
                formula_version: formula_version.to_string(),
                operator_version: None,
                realization_version: None,
                target: sot.target.clone(),
                stack_normal: None,
                lande_g: None,
                active_node_mask: sot_active_node_mask.clone(),
                active_element_mask: None,
                sot_current_density: sot.current_density,
                sot_xi_dl: sot.xi_dl,
                sot_xi_fl: sot.xi_fl,
                sot_sigma: sot.sigma,
                sot_thickness: sot.thickness,
                sot_envelope: sot.envelope.clone(),
                sot_drive: sot.drive.clone(),
            })
    });

    let has_conforming_h1_spin_transport = problem.spin_transport_modules.iter().any(|module| {
        module.solver.operator_version
            != crate::spin_transport::FEM_TIER2_BROKEN_H1_OPERATOR_VERSION
    });
    if let Some(reason) = fem_spin_transport_ms_realization_error(
        has_conforming_h1_spin_transport,
        &material,
        ms_element_field.as_deref(),
    ) {
        return Err(PlanError {
            reasons: vec![reason],
        });
    }
    let charge_transport_plans = resolve_fem_charge_only_transport(
        problem,
        &mesh,
        &object_segments,
        &resolved_mesh_parts,
        false,
    )?;
    let mut mtj_interfaces = crate::mtj::resolve_fem_mtj_interfaces(
        problem,
        &mesh,
        mesh_build_report.as_ref(),
        &object_segments,
        &magnet_materials,
    )?;
    let cert_v3_ref = mesh_build_report
        .as_ref()
        .and_then(|report| report.mixed_layer_topology_certificate_v3.as_ref());
    let effective_ms_for_spin = ms_element_field.as_deref().or_else(|| {
        mtj_interfaces
            .as_ref()
            .and_then(|mtj| mtj.ms_element_field.as_deref())
    });
    let spin_transport_plans = crate::spin_transport::resolve_m1_fem_spin_transport_with_cert(
        problem,
        &mesh,
        &object_segments,
        &resolved_mesh_parts,
        &initial_magnetization,
        material.saturation_magnetisation,
        gyromagnetic_ratio,
        cert_v3_ref,
        effective_ms_for_spin,
    )?;
    if !spin_transport_plans.is_empty() && relaxation.is_some() {
        return Err(PlanError {
            reasons: vec!["FEM steady spin transport is not stage-coupled to relaxation; the plan fails closed before runtime provenance".to_string()],
        });
    }
    let frozen_spins = resolve_fem_frozen_spins(
        problem,
        &mesh,
        &object_segments,
        &initial_magnetization,
        fem_hints.order,
    )?;
    let tier2_owns_tunnel = spin_transport_plans.iter().any(|plan| {
        plan.fem_tier2_broken_h1
            .as_ref()
            .is_some_and(|tier2| tier2.tunnel_coupling.is_some())
    });
    if !tier2_owns_tunnel {
        if let Some(cert_v3) = cert_v3_ref {
            if let Some(tunnel_transport) =
                crate::mtj::resolve_fem_mtj_tunnel_transport(problem, &mesh, cert_v3)?
            {
                mtj_interfaces
                    .get_or_insert_with(Default::default)
                    .tunnel_transport = Some(tunnel_transport);
            }
        }
    }
    if mapped_dg0 {
        if mtj_interfaces.as_ref().is_some_and(|fields| {
            !fields.interlayer_couplings.is_empty() || !fields.exchange_bias_interfaces.is_empty()
                || !fields.interfacial_anisotropies.is_empty() || fields.tunnel_transport.is_some()
                || fields.use_consistent_mass == Some(true)
                || fields.ms_element_field != ms_element_field
                || fields.a_element_field != a_element_field
        }) {
            return Err(PlanError { reasons: vec![
                "Mapped DG0 requires identical cell fields without MTJ couplings. fallback=none".into(),
            ] });
        }
        mtj_interfaces = None;
    }
    if let Some(mtj) = mtj_interfaces.as_mut() {
        mtj.use_consistent_mass = Some(false);
    }

    let mut material = material;
    let mut region_materials = mapped_regions.unwrap_or(region_materials);
    let (magnetoelastic, mechanics) = if crate::mechanics::problem_has_v2_mechanics(problem) {
        let lowered = crate::mechanics::lower_fem_v2_mechanics(
            problem,
            &mesh,
            &object_segments,
            &resolved_mesh_parts,
            fem_hints.order,
            false,
        )?;
        apply_fem_stress_free_reference(problem, &mut material, &lowered)?;
        for rm in &mut region_materials {
            if let Some(&delta_kc1) = lowered.delta_kc1_by_object.get(rm.object_id.as_str()) {
                if delta_kc1 != 0.0 {
                    rm.material.cubic_anisotropy_kc1 =
                        Some(rm.material.cubic_anisotropy_kc1.unwrap_or(0.0) + delta_kc1);
                    if let Some(values) = &mut rm.material.kc1_field {
                        for value in values { *value += delta_kc1; }
                    }
                    if let Some(&axes) = lowered.cubic_axes_by_object.get(rm.object_id.as_str()) {
                        if rm.material.cubic_anisotropy_axis1.is_none() {
                            rm.material.cubic_anisotropy_axis1 = Some(axes[0]);
                        }
                        if rm.material.cubic_anisotropy_axis2.is_none() {
                            rm.material.cubic_anisotropy_axis2 = Some(axes[1]);
                        }
                    }
                }
            }
        }
        if !lowered.delta_kc1_by_object.is_empty() {
            pack_fem_nodal_anisotropy(problem, &mesh, &object_segments, &mut material, Some(&lowered.delta_kc1_by_object))?;
        }
        (lowered.magnetoelastic, lowered.mechanics)
    } else {
        (legacy_magnetoelastic, legacy_mechanics)
    };

    if magnetic_p2 || mesh.quadratic_geometry.is_some() {
        if (!mapped_dg0 && (ms_element_field.is_some() || a_element_field.is_some()))
            || requires_consistent_mass_exchange
        {
            return Err(PlanError {
                reasons: vec![if problem.requests_lagrange_consistent() {
                    "lagrange_consistent requires uniform scalar material coefficients".into()
                } else {
                    "P2 magnetization requires scalar material coefficients and lumped mass".into()
                }],
            });
        }
        p2::validate_space(&mesh, &material, resolved_demag_realization, problem.requests_lagrange_consistent())?;
    }
    let mut fem_plan = FemPlanIR {
        gpu_bb_preconditioner: fem_hints.gpu_bb_preconditioner,
        mesh_name: mesh_name.clone(),
        mesh_source,
        mesh,
        object_segments,
        mesh_parts: resolved_mesh_parts,
        mesh_build_report,
        domain_mesh_mode,
        domain_frame,
        fe_order: fem_hints.order,
        hmax: fem_hints.hmax,
        initial_magnetization,
        frozen_spins,
        material,
        anisotropy_axis_field,
        exchange_normal_field,
        ms_element_field,
        a_element_field,
        region_materials,
        enable_exchange,
        enable_demag,
        external_field,
        antenna_zeeman_masks,
        field_drives: active_field_drives,
        solved_antenna_drive_bases: Vec::new(),
        mask_field_term_bases: Vec::new(),
        field_drive_geometry_masks,
        time_stage: crate::util::time_stage_context(problem)?,
        current_modules: problem.current_modules.clone(),
        charge_transport_plans,
        spin_transport_plans,
        gyromagnetic_ratio,
        precision: problem.backend_policy.execution_precision,
        exchange_bc: ExchangeBoundaryCondition::Neumann,
        integrator,
        fixed_timestep,
        adaptive_timestep,
        field_refresh,
        relaxation,
        demag_realization: resolved_demag_realization,
        air_box_config,
        interfacial_dmi,
        rotated_interfacial_dmi,
        dmi_interface_normal: interfacial_dmi_normal,
        dmi_normal_field,
        bulk_dmi,
        dind_field,
        dbulk_field,
        temperature: thermal_temperature,
        current_density: spin_torque.current_density,
        stt_degree: spin_torque.stt_degree,
        stt_beta: spin_torque.stt_beta,
        stt_spin_polarization: spin_torque.stt_spin_polarization,
        stt_lambda: spin_torque.stt_lambda,
        stt_epsilon_prime: spin_torque.stt_epsilon_prime,
        stt_thickness: spin_torque.stt_thickness,
        stt_fixed_layer_position: spin_torque.stt_fixed_layer_position.clone(),
        spin_torque_contract,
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
        magnetoelastic,
        mechanics,
        demag_solver_policy,
        thermal_seed_config,
        oersted_realization: None,
        gpu_device_index: problem
            .problem_meta
            .runtime_metadata
            .get("runtime_selection")
            .and_then(|selection| selection.get("device_index"))
            .and_then(|value| value.as_i64())
            .and_then(|ordinal| i32::try_from(ordinal).ok())
            .filter(|ordinal| *ordinal >= 0),
        mfem_device_string: None,
        use_consistent_mass: if requires_consistent_mass_exchange {
            Some(true)
        } else {
            None
        },
        mtj_interfaces,
        voronoi_realizations,
        allow_zero_ms,
        llb,
    };

    if magnetic_p2 || fem_plan.mesh.quadratic_geometry.is_some() {
        fem_plan.gpu_device_index = None;
        fem_plan.mfem_device_string = Some("cpu".into());
        fem_plan.use_consistent_mass = Some(problem.requests_lagrange_consistent());
    }

    // Hand-written mask terms at the mesh nodes (physics note 0922, section 8.3).
    fem_plan.mask_field_term_bases =
        crate::mask_field::resolve_fem_mask_field_terms(problem, &fem_plan)?;
    if has_dipolar_tip_field {
        let mut periodic_periods = [None; 3];
        if let Some(pbc) = problem.pbc.as_ref() {
            for pair in &fem_plan.mesh.periodic_boundary_pairs {
                if let Some(translation) = pair.translation {
                    let mut dominant_axis = None;
                    let mut dominant_abs = 0.0;
                    for (ax, &val) in translation.iter().enumerate() {
                        let abs_val = val.abs();
                        if abs_val > dominant_abs {
                            dominant_abs = abs_val;
                            dominant_axis = Some(ax);
                        }
                    }
                    if let Some(ax) = dominant_axis {
                        if dominant_abs > 0.0
                            && pbc.axes[ax] == fullmag_ir::AxisBoundary::Periodic
                            && (0..3).all(|other| {
                                other == ax || translation[other].abs() <= 1.0e-12 * dominant_abs
                            })
                        {
                            periodic_periods[ax] = Some(dominant_abs);
                        }
                    }
                }
            }
            if !fem_plan.mesh.nodes.is_empty() {
                let mut mins = [f64::INFINITY; 3];
                let mut maxs = [f64::NEG_INFINITY; 3];
                for node in &fem_plan.mesh.nodes {
                    for ax in 0..3 {
                        mins[ax] = mins[ax].min(node[ax]);
                        maxs[ax] = maxs[ax].max(node[ax]);
                    }
                }
                for ax in 0..3 {
                    if periodic_periods[ax].is_none()
                        && pbc.axes[ax] == fullmag_ir::AxisBoundary::Periodic
                        && maxs[ax] > mins[ax]
                    {
                        periodic_periods[ax] = Some(maxs[ax] - mins[ax]);
                    }
                }
            }
        }
        // Restrict dipolar tip evaluation to magnetic nodes on shared-domain airbox meshes so
        // vacuum airbox nodes near the tip never trigger false singularities or seam mismatches.
        let mut magnetic_nodes = vec![false; fem_plan.mesh.nodes.len()];
        let mut has_explicit_magnetic_segments = false;
        let is_magnet_segment = |segment: &fullmag_ir::FemObjectSegmentIR| -> bool {
            if segment.object_id == AIR_OBJECT_SEGMENT_ID {
                return false;
            }
            if problem.magnets.is_empty() {
                return true;
            }
            problem.magnets.iter().any(|magnet| {
                magnet.name == segment.object_id
                    || magnet.region == segment.object_id
                    || magnet.object_id.as_deref() == Some(segment.object_id.as_str())
            })
        };
        for segment in &fem_plan.object_segments {
            if !is_magnet_segment(segment) {
                continue;
            }
            if let Ok(node_indices) = segment_element_node_indices(&fem_plan.mesh, segment) {
                if !node_indices.is_empty() {
                    has_explicit_magnetic_segments = true;
                    for node_idx in node_indices {
                        if let Some(slot) = magnetic_nodes.get_mut(node_idx) {
                            *slot = true;
                        }
                    }
                }
            }
        }
        if !has_explicit_magnetic_segments {
            for segment in &fem_plan.object_segments {
                if segment.object_id == AIR_OBJECT_SEGMENT_ID {
                    continue;
                }
                if let Ok(node_indices) = segment_element_node_indices(&fem_plan.mesh, segment) {
                    if !node_indices.is_empty() {
                        has_explicit_magnetic_segments = true;
                        for node_idx in node_indices {
                            if let Some(slot) = magnetic_nodes.get_mut(node_idx) {
                                *slot = true;
                            }
                        }
                    }
                }
            }
        }
        let active_mask = has_explicit_magnetic_segments.then_some(magnetic_nodes);
        let tip_bases = crate::material::resolve_dipolar_tip_field_bases(
            problem,
            &fem_plan.mesh.nodes,
            active_mask.as_deref(),
            periodic_periods,
            &fem_plan.mesh.periodic_node_pairs,
        )
        .map_err(|e| PlanError { reasons: vec![e] })?;
        fem_plan.mask_field_term_bases.extend(tip_bases);
    }

    // ── Extract Oersted realizations from energy terms ──
    for (term_index, term) in problem.energy_terms.iter().enumerate() {
        if fem_plan
            .mtj_interfaces
            .as_ref()
            .and_then(|mtj| mtj.tunnel_transport.as_ref())
            .is_some()
            && matches!(
                term,
                fullmag_ir::EnergyTermIR::OerstedField {
                    model: fullmag_ir::OerstedFieldModelIR::FromCurrentSolution,
                    ..
                }
            )
        {
            continue;
        }
        if let Some(oersted) = resolve_fem_oersted_term(
            problem,
            term_index,
            term,
            &current_transports,
            &fem_plan.charge_transport_plans,
            &fem_plan.mesh,
            &fem_plan.object_segments,
            &fem_plan.mesh_parts,
        )? {
            match oersted {
                ResolvedOerstedTerm::Cylinder(oersted) => {
                    fem_plan.has_oersted_cylinder = true;
                    fem_plan.oersted_current = Some(oersted.current);
                    fem_plan.oersted_radius = Some(oersted.radius);
                    fem_plan.oersted_center = Some(oersted.center);
                    fem_plan.oersted_axis = Some(oersted.axis);
                    fem_plan.oersted_realization =
                        Some(fullmag_ir::OerstedRealization::InfiniteCylinder);
                    if let Some(td) = &oersted.time_dependence {
                        match td {
                            TimeDependenceIR::Constant => {
                                fem_plan.oersted_time_dep_kind = 0;
                            }
                            TimeDependenceIR::Sinusoidal {
                                frequency_hz,
                                phase_rad,
                                offset,
                            } => {
                                fem_plan.oersted_time_dep_kind = 1;
                                fem_plan.oersted_time_dep_freq = *frequency_hz;
                                fem_plan.oersted_time_dep_phase = *phase_rad;
                                fem_plan.oersted_time_dep_offset = *offset;
                            }
                            TimeDependenceIR::Pulse { t_on, t_off } => {
                                fem_plan.oersted_time_dep_kind = 2;
                                fem_plan.oersted_time_dep_t_on = *t_on;
                                fem_plan.oersted_time_dep_t_off = *t_off;
                            }
                            TimeDependenceIR::PiecewiseLinear { .. }
                            | TimeDependenceIR::SincPulse { .. } => {
                                return Err(PlanError {
                                    reasons: vec![
                                        "Oersted time dependence supports only 'Constant', 'Sinusoidal', or 'Pulse' on the FEM backend; use prescribed_zeeman_mask antenna sources for sinc-pulse spin-wave drives"
                                            .to_string(),
                                    ],
                                });
                            }
                        }
                    }
                }
                ResolvedOerstedTerm::Field(field) => {
                    fem_plan.oersted_field_xyz = Some(field.field_xyz);
                    fem_plan.oersted_realization =
                        Some(fullmag_ir::OerstedRealization::BiotSavartMidpoint);
                }
                ResolvedOerstedTerm::SolvedCurrent {
                    requested_realization,
                    ..
                } => {
                    // The steady transport runtime solves charge first and
                    // derives the nodal Oersted field using either OE-F2
                    // (bounded H(curl) x H1 vector potential, default) or
                    // OE-F1 (direct tetrahedral Biot-Savart quadrature) before
                    // constructing the LLG backend.
                    fem_plan.oersted_realization = Some(
                        requested_realization
                            .unwrap_or(fullmag_ir::OerstedRealization::FemVectorPotential),
                    );
                }
            }
            break;
        }
    }

    if let Some(reason) =
        elementwise_material_legality_error(&fem_plan, runtime_requests_cuda(problem))
    {
        return Err(PlanError {
            reasons: vec![reason],
        });
    }

    let study_note = if let Some(control) = fem_plan.relaxation.as_ref() {
        format!(
            "study: relaxation algorithm={} torque_tolerance={} energy_tolerance={} max_steps={}",
            control.algorithm.as_str(),
            control
                .stop
                .torque_tolerance_apm
                .map(|value| format!("{value:.6e}"))
                .unwrap_or_else(|| "none".to_string()),
            control
                .stop
                .energy_tolerance_j
                .map(|value| format!("{value:.6e}"))
                .unwrap_or_else(|| "none".to_string()),
            control
                .stop
                .max_steps
                .map(|value| value.to_string())
                .unwrap_or_else(|| "none".to_string())
        )
    } else {
        "study: time_evolution".to_string()
    };
    let mut provenance_notes = vec![
        if resolved_domain_mesh_asset.is_some() {
            "Bootstrap FEM planner using study-level shared-domain mesh asset".to_string()
        } else if mesh_parts.len() == 1 {
            "Bootstrap FEM planner with precomputed MeshIR asset".to_string()
        } else {
            format!(
                "Bootstrap multi-body FEM planner merged {} disjoint mesh assets into one FEM plan",
                mesh_parts.len()
            )
        },
        format!("mesh asset: {mesh_name} ({n_nodes} nodes, {n_elements} elements)"),
        format!(
            "active terms: exchange={}, demag={}, zeeman={}",
            enable_exchange,
            enable_demag,
            external_field.is_some()
        ),
        study_note,
        "Executable time-domain FEM requires the native MFEM/libCEED/hypre backend; the Rust FEM baseline remains internal-only for preview and validation helpers"
            .to_string(),
    ];
    if fem_plan.enable_exchange {
        if let Some(estimate) = estimate_fem_exchange_stiffness(
            &fem_plan.mesh,
            &fem_plan.material,
            fem_plan.ms_element_field.as_deref(),
            fem_plan.a_element_field.as_deref(),
            fem_plan.gyromagnetic_ratio,
        ) {
            provenance_notes.push(format!(
                "FEM-CPU-NUM-002 exchange stiffness estimate: h_min_m={:.6e} A_max_J_per_m={:.6e} Ms_min_A_per_m={:.6e} gamma_mu0_m_per_A_s={:.6e} omega_ex_max_per_s={:.6e} explicit_dt_limit_s={:.6e} safety_factor={:.3} basis=2A/(mu0*Ms*h_min^2) policy=reject_strict_warn_extended",
                estimate.h_min_m,
                estimate.max_exchange_stiffness_j_per_m,
                estimate.min_saturation_magnetisation_a_per_m,
                estimate.gyromagnetic_ratio_m_per_a_s,
                estimate.exchange_angular_rate_per_s,
                estimate.explicit_dt_limit_s,
                FEM_EXCHANGE_STABILITY_SAFETY_FACTOR,
            ));
            if let Some(fixed_timestep) = fem_plan.fixed_timestep {
                let exceeds_limit = fixed_timestep > estimate.explicit_dt_limit_s;
                let status = if exceeds_limit {
                    "above_conservative_limit"
                } else {
                    "within_conservative_limit"
                };
                provenance_notes.push(format!(
                    "FEM-CPU-NUM-002 fixed timestep advisory: dt_s={fixed_timestep:.6e} status={status}"
                ));
                if exceeds_limit && fem_plan.integrator.is_some() {
                    let requested = requested_integrator
                        .map(fullmag_ir::RequestedIntegratorIR::as_str)
                        .unwrap_or("none");
                    let resolved = format!("{:?}", fem_plan.integrator);
                    let reason = format!(
                        "FEM-CPU-NUM-002 fixed timestep dt_s={fixed_timestep:.6e} exceeds conservative exchange limit dt_limit_s={:.6e} for requested integrator '{}' (resolved={resolved}); choose a smaller fixed_timestep or an implicit/IMEX execution lane",
                        estimate.explicit_dt_limit_s, requested
                    );
                    if problem.validation_profile.execution_mode
                        == fullmag_ir::ExecutionMode::Strict
                    {
                        return Err(PlanError {
                            reasons: vec![format!("{reason}; rejected in execution_mode='strict'")],
                        });
                    }
                    provenance_notes.push(format!(
                        "FEM-CPU-NUM-002 stiffness warning: {reason}; admitted only in execution_mode='extended'"
                    ));
                }
            }
        } else {
            provenance_notes.push(
                "FEM-CPU-NUM-002 exchange stiffness estimate unavailable: resolved magnetic cells or positive finite A/Ms/gamma_mu0 coefficients were not available; planner remains fail-open for this advisory"
                    .to_string(),
            );
        }
    }
    if let Some(certificate) = periodic_mesh_certificate_v6.as_ref() {
        provenance_notes.push(format!(
            "periodic mesh certificate: schema={} topology={} marker_map={} material_realization={} region_classes={} max_material_residual={:.6e} magnetic_classes={} scalar_classes={} translation_residual_max_m={:.6e} normal_mismatch_max={:.6e}",
            certificate.schema_version,
            certificate.topology_fingerprint,
            certificate.marker_map_fingerprint,
            certificate.material_realization_fingerprint,
            certificate.region_class_count,
            certificate.max_material_residual,
            certificate.magnetic_class_count,
            certificate.scalar_class_count,
            certificate.translation_residual_max_m,
            certificate.normal_mismatch_max,
        ));
    }
    if fem_plan.relaxation.as_ref().is_some_and(|control| {
        control.algorithm == fullmag_ir::RelaxationAlgorithmIR::TangentPlaneImplicit
    }) {
        provenance_notes.push(
            "tangent_plane_implicit resolved to the CPU/MFEM development lane; this fallback is not production-qualified"
                .to_string(),
        );
    }
    if let Some(ref tt) = fem_plan
        .mtj_interfaces
        .as_ref()
        .and_then(|mtj| mtj.tunnel_transport.as_ref())
    {
        for id in &tt.provenance_identifiers {
            provenance_notes.push(format!("mtj:{id}"));
        }
    }
    if let Some(note) = direct_minimizer_demag_policy_note {
        provenance_notes.push(note);
    }
    if let Some(note) = universe_note {
        provenance_notes.push(note);
    }
    let material_field_plans = gather_fem_material_field_plans(
        problem,
        &fem_plan.material,
        n_nodes,
        fem_plan.ms_element_field.as_deref(),
        fem_plan.a_element_field.as_deref(),
    );
    for field_plan in &material_field_plans {
        if let Some(statistics) = &field_plan.statistics {
            provenance_notes.push(format!(
                "material field {:?} on '{}': method={} samples={} min={:.6e} max={:.6e} mean={:.6e}",
                field_plan.parameter,
                field_plan.object_id,
                field_plan.realization_method.as_deref().unwrap_or("unknown"),
                statistics.sample_count,
                statistics.min,
                statistics.max,
                statistics.mean,
            ));
        }
        provenance_notes.extend(field_plan.warnings.iter().cloned());
    }

    Ok(ExecutionPlanIR {
        common: CommonPlanMeta {
            ir_version: IR_VERSION.to_string(),
            requested_backend: problem.backend_policy.requested_backend,
            resolved_backend,
            execution_mode: problem.validation_profile.execution_mode,
            material_field_plans,
        },
        backend_plan: BackendPlanIR::Fem(fem_plan),
        output_plan: OutputPlanIR {
            outputs: crate::sampling::runtime_outputs(problem),
        },
        provenance: ProvenancePlanIR {
            notes: provenance_notes,
            integrator_resolution: requested_integrator.map(|requested_integrator| {
                fullmag_ir::IntegratorResolutionProvenanceIR {
                    requested_integrator: Some(requested_integrator),
                    resolved_integrator: integrator,
                }
            }),
            ..Default::default()
        },
    })
}

fn parse_fem_eigen_runtime_device(
    value: Option<&str>,
    metadata_key: &str,
) -> Result<fullmag_ir::ExecutionDevice, PlanError> {
    match value.unwrap_or("auto") {
        "auto" => Ok(fullmag_ir::ExecutionDevice::Auto),
        "cpu" => Ok(fullmag_ir::ExecutionDevice::Cpu),
        "cuda" | "gpu" => Ok(fullmag_ir::ExecutionDevice::Gpu),
        value => Err(PlanError {
            reasons: vec![format!(
                "fem_eigen.k0_periodic_airbox_unsupported_device: {metadata_key}.device='{value}'; expected auto, cpu, cuda, or gpu; fallback=none"
            )],
        }),
    }
}

fn resolve_k0_periodic_airbox_execution(
    problem: &ProblemIR,
) -> Result<FemEigenExecutionResolutionIR, PlanError> {
    const GPU_UNAVAILABLE_FALLBACK_REASON: &str = "gpu_modal_device_krylov_unavailable";
    if problem.validation_profile.execution_mode != fullmag_ir::ExecutionMode::Strict {
        return Err(PlanError {
            reasons: vec![
                "fem_eigen.k0_periodic_airbox_requires_strict_execution_mode; fallback=none"
                    .to_string(),
            ],
        });
    }
    if problem.backend_policy.execution_precision != ExecutionPrecision::Double {
        return Err(PlanError {
            reasons: vec![
                "fem_eigen.k0_periodic_airbox_requires_double_precision; fallback=none".to_string(),
            ],
        });
    }

    let requested_device = parse_fem_eigen_runtime_device(
        problem
            .problem_meta
            .runtime_metadata
            .get("runtime_selection")
            .and_then(|value| value.get("device"))
            .and_then(serde_json::Value::as_str),
        "runtime_selection",
    )?;
    let runtime_device = parse_fem_eigen_runtime_device(
        problem
            .problem_meta
            .runtime_metadata
            .get("runtime_device_override")
            .and_then(|value| value.get("device"))
            .and_then(serde_json::Value::as_str),
        "runtime_device_override",
    )?;
    let runtime_fallback_reason = problem
        .problem_meta
        .runtime_metadata
        .get("runtime_device_override")
        .and_then(|value| value.get("fallback_reason"))
        .and_then(serde_json::Value::as_str);

    let (resolved_device, resolved_engine, fallback_reason, selection_reason) =
        match requested_device {
            fullmag_ir::ExecutionDevice::Cpu => (
                fullmag_ir::ExecutionDevice::Cpu,
                FemEigenEngineIR::K0PoissonAirboxCpuSchurSlepc,
                None,
                "fem_eigen.k0_periodic_airbox.explicit_cpu",
            ),
            fullmag_ir::ExecutionDevice::Gpu => (
                fullmag_ir::ExecutionDevice::Gpu,
                FemEigenEngineIR::GpuModalDeviceKrylov,
                None,
                "fem_eigen.k0_periodic_airbox.explicit_gpu",
            ),
            fullmag_ir::ExecutionDevice::Auto => match runtime_device {
                fullmag_ir::ExecutionDevice::Gpu => (
                    fullmag_ir::ExecutionDevice::Gpu,
                    FemEigenEngineIR::GpuModalDeviceKrylov,
                    None,
                    "fem_eigen.k0_periodic_airbox.auto_runtime_gpu",
                ),
                fullmag_ir::ExecutionDevice::Cpu => match runtime_fallback_reason {
                    None => (
                        fullmag_ir::ExecutionDevice::Cpu,
                        FemEigenEngineIR::K0PoissonAirboxCpuSchurSlepc,
                        None,
                        "fem_eigen.k0_periodic_airbox.auto_runtime_cpu",
                    ),
                    Some(GPU_UNAVAILABLE_FALLBACK_REASON) => (
                        fullmag_ir::ExecutionDevice::Cpu,
                        FemEigenEngineIR::K0PoissonAirboxCpuSchurSlepc,
                        Some(GPU_UNAVAILABLE_FALLBACK_REASON.to_string()),
                        "fem_eigen.k0_periodic_airbox.auto_gpu_unavailable_cpu_fallback",
                    ),
                    Some(reason) => {
                        return Err(PlanError {
                            reasons: vec![format!(
                                "fem_eigen.k0_periodic_airbox_unsupported_fallback_reason: '{reason}'; fallback=none"
                            )],
                        });
                    }
                },
                fullmag_ir::ExecutionDevice::Auto => (
                    fullmag_ir::ExecutionDevice::Cpu,
                    FemEigenEngineIR::K0PoissonAirboxCpuSchurSlepc,
                    None,
                    "fem_eigen.k0_periodic_airbox.auto_default_cpu",
                ),
            },
        };

    Ok(FemEigenExecutionResolutionIR {
        requested_device,
        resolved_device,
        requested_precision: problem.backend_policy.execution_precision,
        resolved_precision: ExecutionPrecision::Double,
        requested_engine: FemEigenEngineIR::Auto,
        resolved_engine,
        fallback_used: fallback_reason.is_some(),
        fallback_reason,
        selection_reason: selection_reason.to_string(),
    })
}

fn resolve_floquet_airbox_dynamic_demag_execution(
    problem: &ProblemIR,
    explicit_gpu: bool,
) -> Result<FemEigenExecutionResolutionIR, PlanError> {
    const GPU_UNAVAILABLE_FALLBACK_REASON: &str = "gpu_modal_device_krylov_unavailable";
    if problem.validation_profile.execution_mode != fullmag_ir::ExecutionMode::Strict {
        return Err(PlanError {
            reasons: vec![
                "fem_eigen.floquet_airbox_dynamic_demag_requires_strict_execution_mode; fallback=none"
                    .to_string(),
            ],
        });
    }
    if problem.backend_policy.execution_precision != ExecutionPrecision::Double {
        return Err(PlanError {
            reasons: vec![
                "fem_eigen.floquet_airbox_dynamic_demag_requires_double_precision; fallback=none"
                    .to_string(),
            ],
        });
    }

    let requested_device = parse_fem_eigen_runtime_device(
        problem
            .problem_meta
            .runtime_metadata
            .get("runtime_selection")
            .and_then(|value| value.get("device"))
            .and_then(serde_json::Value::as_str),
        "runtime_selection",
    )?;
    let runtime_device = parse_fem_eigen_runtime_device(
        problem
            .problem_meta
            .runtime_metadata
            .get("runtime_device_override")
            .and_then(|value| value.get("device"))
            .and_then(serde_json::Value::as_str),
        "runtime_device_override",
    )?;
    let runtime_fallback_reason = problem
        .problem_meta
        .runtime_metadata
        .get("runtime_device_override")
        .and_then(|value| value.get("fallback_reason"))
        .and_then(serde_json::Value::as_str);

    if explicit_gpu {
        let selection_reason = match requested_device {
            fullmag_ir::ExecutionDevice::Gpu => {
                if runtime_device == fullmag_ir::ExecutionDevice::Cpu
                    || runtime_fallback_reason.is_some()
                {
                    return Err(PlanError {
                        reasons: vec![
                            "fem_eigen.floquet_airbox_dynamic_demag_explicit_gpu_rejects_runtime_override_or_fallback; fallback=none"
                                .to_string(),
                        ],
                    });
                }
                "fem_eigen.floquet_airbox_dynamic_demag.explicit_gpu"
            }
            fullmag_ir::ExecutionDevice::Auto
                if runtime_device == fullmag_ir::ExecutionDevice::Gpu =>
            {
                if runtime_fallback_reason.is_some() {
                    return Err(PlanError {
                        reasons: vec![
                            "fem_eigen.floquet_airbox_dynamic_demag_auto_gpu_rejects_fallback_reason; fallback=none"
                                .to_string(),
                        ],
                    });
                }
                "fem_eigen.floquet_airbox_dynamic_demag.auto_runtime_gpu"
            }
            _ => {
                return Err(PlanError {
                    reasons: vec![
                        "fem_eigen.floquet_airbox_dynamic_demag_gpu_requires_gpu_request_or_auto_runtime_gpu; fallback=none"
                            .to_string(),
                    ],
                });
            }
        };
        return Ok(FemEigenExecutionResolutionIR {
            requested_device,
            resolved_device: fullmag_ir::ExecutionDevice::Gpu,
            requested_precision: problem.backend_policy.execution_precision,
            resolved_precision: ExecutionPrecision::Double,
            requested_engine: FemEigenEngineIR::Auto,
            resolved_engine: FemEigenEngineIR::GpuModalDeviceKrylov,
            fallback_used: false,
            fallback_reason: None,
            selection_reason: selection_reason.to_string(),
        });
    }

    let fallback_reason = match (requested_device, runtime_device, runtime_fallback_reason) {
        (fullmag_ir::ExecutionDevice::Cpu, fullmag_ir::ExecutionDevice::Gpu, _) => {
            return Err(PlanError {
                reasons: vec![
                    "fem_eigen.floquet_airbox_dynamic_demag_explicit_cpu_conflicts_with_gpu_override; fallback=none"
                        .to_string(),
                ],
            });
        }
        (fullmag_ir::ExecutionDevice::Gpu, _, _) => {
            return Err(PlanError {
                reasons: vec![
                    "fem_eigen.floquet_airbox_dynamic_demag_cpu_only_rejects_explicit_gpu; fallback=none"
                        .to_string(),
                ],
            });
        }
        (fullmag_ir::ExecutionDevice::Auto, fullmag_ir::ExecutionDevice::Gpu, _) => {
            return Err(PlanError {
                reasons: vec![
                    "fem_eigen.floquet_airbox_dynamic_demag_cpu_only_rejects_gpu_runtime; fallback=none"
                        .to_string(),
                ],
            });
        }
        (fullmag_ir::ExecutionDevice::Cpu, _, Some(reason)) => {
            return Err(PlanError {
                reasons: vec![format!(
                    "fem_eigen.floquet_airbox_dynamic_demag_explicit_cpu_rejects_fallback_reason: '{reason}'; fallback=none"
                )],
            });
        }
        (fullmag_ir::ExecutionDevice::Cpu, _, None) => None,
        (fullmag_ir::ExecutionDevice::Auto, fullmag_ir::ExecutionDevice::Cpu, None) => None,
        (fullmag_ir::ExecutionDevice::Auto, fullmag_ir::ExecutionDevice::Cpu, Some(reason))
            if reason == GPU_UNAVAILABLE_FALLBACK_REASON =>
        {
            Some(GPU_UNAVAILABLE_FALLBACK_REASON.to_string())
        }
        (fullmag_ir::ExecutionDevice::Auto, _, Some(reason)) => {
            return Err(PlanError {
                reasons: vec![format!(
                    "fem_eigen.floquet_airbox_dynamic_demag_unsupported_fallback_reason: '{reason}'; fallback=none"
                )],
            });
        }
        (fullmag_ir::ExecutionDevice::Auto, _, None) => None,
    };

    let selection_reason = match (requested_device, runtime_device, fallback_reason.is_some()) {
        (fullmag_ir::ExecutionDevice::Cpu, _, _) => {
            "fem_eigen.floquet_airbox_dynamic_demag.explicit_cpu"
        }
        (fullmag_ir::ExecutionDevice::Auto, fullmag_ir::ExecutionDevice::Cpu, true) => {
            "fem_eigen.floquet_airbox_dynamic_demag.auto_gpu_unavailable_cpu_fallback"
        }
        (fullmag_ir::ExecutionDevice::Auto, fullmag_ir::ExecutionDevice::Cpu, false) => {
            "fem_eigen.floquet_airbox_dynamic_demag.auto_runtime_cpu"
        }
        _ => "fem_eigen.floquet_airbox_dynamic_demag.auto_default_cpu",
    };

    Ok(FemEigenExecutionResolutionIR {
        requested_device,
        resolved_device: fullmag_ir::ExecutionDevice::Cpu,
        requested_precision: problem.backend_policy.execution_precision,
        resolved_precision: ExecutionPrecision::Double,
        requested_engine: FemEigenEngineIR::Auto,
        resolved_engine: FemEigenEngineIR::FloquetAirboxCpuSchurSlepc,
        fallback_used: fallback_reason.is_some(),
        fallback_reason,
        selection_reason: selection_reason.to_string(),
    })
}

/// Return whether a FEM eigen plan needs the bounded periodic-airbox K0
/// execution contract even when the study-level magnetostatic boundary token
/// remains `open`.
///
/// The K0-3 field sweep is represented by validation metadata on the stage
/// and is deliberately accepted by the runner as a shared-domain modal
/// request. Keep the planner predicate identical to the runner predicate so
/// the typed execution resolution is always present before dispatch.
fn k0_kittel_periodic_airbox_execution_requested(
    magnetostatic_bc: fullmag_ir::MagnetostaticBoundaryConditionIR,
    validation: Option<&FemEigenK0KittelValidationIR>,
) -> bool {
    magnetostatic_bc == fullmag_ir::MagnetostaticBoundaryConditionIR::PeriodicAirboxK0
        || validation.is_some_and(|validation| {
            validation.kind == "k0_kittel_field_sweep"
                && validation.case_id.as_deref() == Some("K0-3")
                && validation.demag_kind.as_deref() == Some("periodic_airbox_k0")
        })
}

/// Isolated-body K0 modal lane: Robin airbox on the whole outer boundary and
/// no periodic seams (note 0830, "Otwarte pudełko powietrza").
fn open_airbox_k0_execution_requested(
    magnetostatic_bc: fullmag_ir::MagnetostaticBoundaryConditionIR,
) -> bool {
    magnetostatic_bc == fullmag_ir::MagnetostaticBoundaryConditionIR::OpenAirboxK0
}

pub fn resolved_open_airbox_potential_order(mesh: &fullmag_ir::MeshIR) -> u32 {
    if mesh
        .cells
        .types
        .iter()
        .any(|cell_type| matches!(cell_type, fullmag_ir::FemCellTypeIR::Pyramid5))
    {
        1
    } else {
        2
    }
}

fn validate_open_airbox_k0_plan_inputs(
    mesh: &fullmag_ir::MeshIR,
    operator: &fullmag_ir::EigenOperatorConfigIR,
    demag: Option<fullmag_ir::ResolvedFemDemagIR>,
    air_box_config: Option<&fullmag_ir::AirBoxConfigIR>,
    k_sampling: Option<&fullmag_ir::KSamplingIR>,
) -> Result<(), PlanError> {
    let mut reasons = Vec::new();
    if !matches!(operator.kind, fullmag_ir::EigenOperatorIR::Full2x2) {
        reasons.push("fem_eigen.open_airbox_k0_requires_full_2x2_operator; fallback=none".to_string());
    }
    if !matches!(
        demag,
        Some(fullmag_ir::ResolvedFemDemagIR::PoissonRobin)
            | Some(fullmag_ir::ResolvedFemDemagIR::PoissonDirichlet)
    ) {
        reasons.push(
            "fem_eigen.open_airbox_k0_requires_poisson_airbox_demag; fallback=none".to_string(),
        );
    }
    if air_box_config.is_none() {
        reasons.push("fem_eigen.open_airbox_k0_requires_airbox_mesh; fallback=none".to_string());
    }
    if !mesh.periodic_node_pairs.is_empty() || !mesh.periodic_boundary_pairs.is_empty() {
        reasons.push(
            "fem_eigen.open_airbox_k0_rejects_periodic_mesh_pairs; use magnetostatic_bc='periodic_airbox_k0' for periodic meshes; fallback=none"
                .to_string(),
        );
    }
    match k_sampling {
        None => {}
        Some(fullmag_ir::KSamplingIR::Single { k_vector }) => {
            if !k_vector
                .iter()
                .all(|component| component.is_finite() && component.abs() <= 1.0e-12)
            {
                reasons.push(
                    "fem_eigen.open_airbox_k0_requires_zero_k_vector; use FourierProjection on outputs for finite-sample spatial k analysis; fallback=none"
                        .to_string(),
                );
            }
        }
        Some(fullmag_ir::KSamplingIR::Path { .. }) => {
            reasons.push(
                "fem_eigen.open_airbox_k0_rejects_periodic_k_path; use FourierProjection on outputs for finite-sample spatial k analysis; fallback=none"
                    .to_string(),
            );
        }
    }
    if reasons.is_empty() {
        Ok(())
    } else {
        Err(PlanError { reasons })
    }
}

/// Keep auto on the CPU unless runtime_device_override selects GPU, and route
/// an explicit GPU request to modal Krylov/cuDSS (harmonized with
/// resolve_k0_periodic_airbox_execution, R-10).
fn resolve_open_airbox_k0_execution(
    problem: &ProblemIR,
) -> Result<FemEigenExecutionResolutionIR, PlanError> {
    const GPU_UNAVAILABLE_FALLBACK_REASON: &str = "gpu_modal_device_krylov_unavailable";
    if problem.validation_profile.execution_mode != fullmag_ir::ExecutionMode::Strict {
        return Err(PlanError {
            reasons: vec![
                "fem_eigen.open_airbox_k0_requires_strict_execution_mode; fallback=none".to_string(),
            ],
        });
    }
    if problem.backend_policy.execution_precision != ExecutionPrecision::Double {
        return Err(PlanError {
            reasons: vec![
                "fem_eigen.open_airbox_k0_requires_double_precision; fallback=none".to_string(),
            ],
        });
    }
    let requested_device = parse_fem_eigen_runtime_device(
        problem
            .problem_meta
            .runtime_metadata
            .get("runtime_selection")
            .and_then(|value| value.get("device"))
            .and_then(serde_json::Value::as_str),
        "runtime_selection",
    )?;
    let runtime_device = parse_fem_eigen_runtime_device(
        problem
            .problem_meta
            .runtime_metadata
            .get("runtime_device_override")
            .and_then(|value| value.get("device"))
            .and_then(serde_json::Value::as_str),
        "runtime_device_override",
    )?;
    let runtime_fallback_reason = problem
        .problem_meta
        .runtime_metadata
        .get("runtime_device_override")
        .and_then(|value| value.get("fallback_reason"))
        .and_then(serde_json::Value::as_str);

    use fullmag_ir::ExecutionDevice;
    let (resolved_device, resolved_engine, fallback_reason, selection_reason) =
        match requested_device {
            ExecutionDevice::Cpu => (
                ExecutionDevice::Cpu,
                FemEigenEngineIR::K0PoissonAirboxCpuSchurSlepc,
                None,
                "fem_eigen.open_airbox_k0.explicit_cpu",
            ),
            ExecutionDevice::Gpu => (
                ExecutionDevice::Gpu,
                FemEigenEngineIR::GpuModalDeviceKrylov,
                None,
                "fem_eigen.open_airbox_k0.explicit_gpu",
            ),
            ExecutionDevice::Auto => match runtime_device {
                ExecutionDevice::Gpu => (
                    ExecutionDevice::Gpu,
                    FemEigenEngineIR::GpuModalDeviceKrylov,
                    None,
                    "fem_eigen.open_airbox_k0.auto_runtime_gpu",
                ),
                ExecutionDevice::Cpu => match runtime_fallback_reason {
                    None => (
                        ExecutionDevice::Cpu,
                        FemEigenEngineIR::K0PoissonAirboxCpuSchurSlepc,
                        None,
                        "fem_eigen.open_airbox_k0.auto_runtime_cpu",
                    ),
                    Some(GPU_UNAVAILABLE_FALLBACK_REASON) => (
                        ExecutionDevice::Cpu,
                        FemEigenEngineIR::K0PoissonAirboxCpuSchurSlepc,
                        Some(GPU_UNAVAILABLE_FALLBACK_REASON.to_string()),
                        "fem_eigen.open_airbox_k0.auto_gpu_unavailable_cpu_fallback",
                    ),
                    Some(reason) => {
                        return Err(PlanError {
                            reasons: vec![format!(
                                "fem_eigen.open_airbox_k0_unsupported_fallback_reason: '{reason}'; fallback=none"
                            )],
                        });
                    }
                },
                ExecutionDevice::Auto => (
                    ExecutionDevice::Cpu,
                    FemEigenEngineIR::K0PoissonAirboxCpuSchurSlepc,
                    None,
                    "fem_eigen.open_airbox_k0.auto_default_cpu",
                ),
            },
        };
    Ok(FemEigenExecutionResolutionIR {
        requested_device,
        resolved_device,
        requested_precision: problem.backend_policy.execution_precision,
        resolved_precision: ExecutionPrecision::Double,
        requested_engine: FemEigenEngineIR::Auto,
        resolved_engine,
        fallback_used: fallback_reason.is_some(),
        fallback_reason,
        selection_reason: selection_reason.to_string(),
    })
}

#[cfg(test)]
mod open_airbox_modal_execution_tests {
    use super::*;
    use fullmag_ir::{ExecutionDevice, ExecutionMode};

    #[test]
    fn selects_explicit_gpu_and_preserves_cpu_default() {
        let mut problem = ProblemIR::bootstrap_example();
        problem.validation_profile.execution_mode = ExecutionMode::Strict;
        problem.backend_policy.execution_precision = ExecutionPrecision::Double;

        for (requested, expected_device, expected_engine, reason) in [
            (
                "gpu",
                ExecutionDevice::Gpu,
                FemEigenEngineIR::GpuModalDeviceKrylov,
                "fem_eigen.open_airbox_k0.explicit_gpu",
            ),
            (
                "cpu",
                ExecutionDevice::Cpu,
                FemEigenEngineIR::K0PoissonAirboxCpuSchurSlepc,
                "fem_eigen.open_airbox_k0.explicit_cpu",
            ),
            (
                "auto",
                ExecutionDevice::Cpu,
                FemEigenEngineIR::K0PoissonAirboxCpuSchurSlepc,
                "fem_eigen.open_airbox_k0.auto_default_cpu",
            ),
        ] {
            problem.problem_meta.runtime_metadata.insert(
                "runtime_selection".into(),
                serde_json::json!({ "device": requested }),
            );
            let resolution = resolve_open_airbox_k0_execution(&problem).unwrap();
            assert_eq!(resolution.resolved_device, expected_device);
            assert_eq!(resolution.resolved_engine, expected_engine);
            assert_eq!(resolution.resolved_precision, ExecutionPrecision::Double);
            assert_eq!(resolution.selection_reason, reason);
            assert!(!resolution.fallback_used);
            assert!(resolution.fallback_reason.is_none());
        }
    }

    #[test]
    fn explicit_gpu_rejects_unsupported_mode_and_precision() {
        let mut problem = ProblemIR::bootstrap_example();
        problem.problem_meta.runtime_metadata.insert(
            "runtime_selection".into(),
            serde_json::json!({ "device": "gpu" }),
        );
        problem.validation_profile.execution_mode = ExecutionMode::Extended;
        problem.backend_policy.execution_precision = ExecutionPrecision::Double;
        let error = resolve_open_airbox_k0_execution(&problem).unwrap_err();
        assert!(error.reasons[0].contains("open_airbox_k0_requires_strict_execution_mode"));

        problem.validation_profile.execution_mode = ExecutionMode::Strict;
        problem.backend_policy.execution_precision = ExecutionPrecision::Single;
        let error = resolve_open_airbox_k0_execution(&problem).unwrap_err();
        assert!(error.reasons[0].contains("open_airbox_k0_requires_double_precision"));
    }

    #[test]
    fn open_airbox_k0_rejects_periodic_k_path_and_resolves_potential_order() {
        let mut mesh = fullmag_ir::MeshIR {
            quadratic_geometry: None,
            mesh_name: "open-airbox-k0-test".to_string(),
            nodes: vec![
                [0.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, 0.0, 1.0],
            ],
            cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3]]),
            element_markers: vec![1],
            facets: fullmag_ir::FemFacetConnectivityIR::empty(),
            boundary_markers: Vec::new(),
            periodic_boundary_pairs: Vec::new(),
            periodic_node_pairs: Vec::new(),
            per_domain_quality: std::collections::HashMap::new(),
        };
        assert_eq!(resolved_open_airbox_potential_order(&mesh), 2);
        mesh.cells.types.push(fullmag_ir::FemCellTypeIR::Pyramid5);
        assert_eq!(resolved_open_airbox_potential_order(&mesh), 1);

        let operator = fullmag_ir::EigenOperatorConfigIR {
            kind: fullmag_ir::EigenOperatorIR::Full2x2,
            include_demag: true,
        };
        let airbox = fullmag_ir::AirBoxConfigIR {
            factor: 3.0,
            grading: 1.4,
            boundary_marker: 99,
            bc_kind: Some("robin".to_string()),
            robin_beta_mode: Some("dipole".to_string()),
            robin_beta_factor: None,
            shape: Some("bbox".to_string()),
            factor_source: Some("user".to_string()),
            boundary_marker_source: Some("certified_gamma_out".to_string()),
        };
        let nonzero_k = fullmag_ir::KSamplingIR::Single {
            k_vector: [1.0e6, 0.0, 0.0],
        };
        let err_k = validate_open_airbox_k0_plan_inputs(
            &mesh,
            &operator,
            Some(fullmag_ir::ResolvedFemDemagIR::PoissonRobin),
            Some(&airbox),
            Some(&nonzero_k),
        )
        .unwrap_err();
        assert!(err_k
            .reasons
            .iter()
            .any(|reason| reason.contains("open_airbox_k0_requires_zero_k_vector")));

        let path_k = fullmag_ir::KSamplingIR::Path {
            points: vec![fullmag_ir::KPointIR::gamma()],
            samples_per_segment: vec![1],
            closed: false,
        };
        let err_path = validate_open_airbox_k0_plan_inputs(
            &mesh,
            &operator,
            Some(fullmag_ir::ResolvedFemDemagIR::PoissonRobin),
            Some(&airbox),
            Some(&path_k),
        )
        .unwrap_err();
        assert!(err_path
            .reasons
            .iter()
            .any(|reason| reason.contains("open_airbox_k0_rejects_periodic_k_path")));
    }
}

pub(crate) fn plan_fem_eigen(
    problem: &ProblemIR,
    resolved_backend: BackendTarget,
) -> Result<ExecutionPlanIR, PlanError> {
    plan_fem_eigen_with_mechanics_proxy(problem, resolved_backend, false, false, None)
}

fn plan_fem_eigen_with_mechanics_proxy(
    problem: &ProblemIR,
    resolved_backend: BackendTarget,
    allow_coupled_mechanics_proxy: bool,
    magnetic_p2_response: bool,
    response_source: Option<&ProblemIR>,
) -> Result<ExecutionPlanIR, PlanError> {
    let mut errors = Vec::new();
    crate::mtj::validate_mtj_problem_legality(problem, resolved_backend, false)?;
    if crate::mtj::has_mtj_m1_fdm_interfaces(problem)
        && (problem.current_density.is_some()
            || !problem.spin_torque_modules.is_empty()
            || problem.stt_degree.is_some()
            || problem.stt_spin_polarization.is_some())
    {
        return Err(PlanError {
            reasons: vec![
                "FEM MTJ shared-domain modal Eigenmodes do not yet support current-driven STT without linearized stt_facets; fallback=none".to_string(),
            ],
        });
    }

    let fem_hints = match &problem.backend_policy.discretization_hints {
        Some(DiscretizationHintsIR { fem: Some(fem), .. }) => fem,
        _ => {
            return Err(PlanError {
                reasons: vec![
                    "FEM discretization hints (order + hmax) are required for backend='fem'"
                        .to_string(),
                ],
            });
        }
    };

    let fullmag_ir::StudyIR::Eigenmodes {
        dynamics,
        operator,
        count,
        target,
        equilibrium,
        k_sampling,
        bias_field_sweep,
        normalization,
        damping_policy,
        spin_wave_bc,
        magnetostatic_bc,
        mode_tracking,
        include_mechanics,
        equilibrium_mechanics,
        mechanical_damping_policy,
        ..
    } = &problem.study
    else {
        unreachable!("plan_fem_eigen is only called for StudyIR::Eigenmodes");
    };

    // C-7: Fail-closed on active non-zero STT/SOT or spin/current transport drives.
    let stt_errors = fullmag_ir::eigenmodes_spin_torque_errors(problem);
    if !stt_errors.is_empty() {
        return Err(PlanError {
            reasons: stt_errors,
        });
    }

    if !*include_mechanics && (equilibrium_mechanics.is_some() || mechanical_damping_policy.is_some())
    {
        return Err(PlanError {
            reasons: vec![
                "equilibrium_mechanics and mechanical_damping_policy require include_mechanics=true"
                    .to_string(),
            ],
        });
    }
    let certified_equilibrium_mechanics = if *include_mechanics {
        crate::mechanics::validate_deferred_v2_1_flags_and_gpu(problem)?;
        let eq_required = !problem.is_elastic_only() || !problem.mechanical_loads.is_empty();
        crate::mechanics::validate_certified_equilibrium_mechanical_state(
            equilibrium_mechanics.as_ref(),
            problem.equilibrium_mechanical_state.as_ref(),
            eq_required,
        )?
    } else {
        None
    };

    if bias_field_sweep.is_some() {
        let mut reasons = Vec::new();
        if let Some(sweep) = bias_field_sweep.as_ref() {
            if sweep.equilibrium_policy == fullmag_ir::BiasFieldSweepEquilibriumPolicyIR::RelaxEach
                && sweep.continuation_seed
                    == fullmag_ir::BiasFieldSweepContinuationSeedIR::PreviousAcceptedEquilibrium
            {
                reasons.push(
                    "eigenmodes.bias_field_sweep_relax_each_requires_initial_state_seed; fallback=none"
                        .to_string(),
                );
            }
        }
        if !operator.include_demag
            || !problem
                .energy_terms
                .iter()
                .any(|term| matches!(term, EnergyTermIR::Demag { .. }))
        {
            reasons.push("eigenmodes.bias_field_sweep_requires_demag; fallback=none".to_string());
        }
        if *magnetostatic_bc != fullmag_ir::MagnetostaticBoundaryConditionIR::PeriodicAirboxK0 {
            reasons.push(
                "eigenmodes.bias_field_sweep_requires_periodic_airbox_k0; fallback=none"
                    .to_string(),
            );
        }
        if !matches!(
            k_sampling,
            Some(fullmag_ir::KSamplingIR::Single {
                k_vector: [0.0, 0.0, 0.0]
            })
        ) {
            reasons.push(
                "eigenmodes.bias_field_sweep_requires_single_gamma; fallback=none".to_string(),
            );
        }
        if *damping_policy != fullmag_ir::EigenDampingPolicyIR::Ignore {
            reasons
                .push("eigenmodes.bias_field_sweep_requires_alpha_zero; fallback=none".to_string());
        }
        if problem.backend_policy.execution_precision != ExecutionPrecision::Double {
            reasons.push(
                "eigenmodes.bias_field_sweep_requires_double_precision; fallback=none".to_string(),
            );
        }
        if problem.validation_profile.execution_mode != fullmag_ir::ExecutionMode::Strict {
            reasons.push(
                "eigenmodes.bias_field_sweep_requires_strict_execution_mode; fallback=none"
                    .to_string(),
            );
        }
        match &problem.pbc {
            Some(periodicity)
                if periodicity.axes
                    == [
                        fullmag_ir::AxisBoundary::Periodic,
                        fullmag_ir::AxisBoundary::Periodic,
                        fullmag_ir::AxisBoundary::Open,
                    ] => {}
            Some(periodicity) if periodicity.axes[2] == fullmag_ir::AxisBoundary::Periodic => {
                reasons.push(
                    "eigenmodes.bias_field_sweep_rejects_fully_periodic_3d; fallback=none"
                        .to_string(),
                );
            }
            _ => reasons.push(
                "eigenmodes.bias_field_sweep_requires_xy_periodic_open_z; fallback=none"
                    .to_string(),
            ),
        }
        if !reasons.is_empty() {
            return Err(PlanError { reasons });
        }
    }

    let geometry_by_name: BTreeMap<&str, &GeometryEntryIR> = problem
        .geometry
        .entries
        .iter()
        .map(|entry| (entry.name(), entry))
        .collect();
    let region_to_geometry: BTreeMap<&str, &str> = problem
        .regions
        .iter()
        .map(|region| (region.name.as_str(), region.geometry.as_str()))
        .collect();

    let resolved_domain_mesh_asset =
        crate::mesh::resolve_fem_domain_mesh_asset_for_study(problem, true, response_source)
            .map_err(|message| PlanError {
                reasons: vec![message],
            })?;
    let requested_demag_realization = requested_fem_demag_realization(problem);
    // Commit 4: fail early when study_universe requires a shared domain mesh
    // but no fem_domain_mesh_asset was provided (eigen path).
    if resolved_domain_mesh_asset.is_none()
        && shared_domain_mesh_requested(problem, requested_demag_realization)
    {
        return Err(PlanError {
            reasons: vec![format!(
                "{} Shared-domain FEM mesh (fem_domain_mesh_asset) was not provided. \
                     Call study.build_domain_mesh() or study.domain_mesh(...) before solving.",
                FEM_AIRBOX_DEMAG_REQUIRED_MESSAGE
            )],
        });
    }
    if resolved_domain_mesh_asset.is_none()
        && problem
            .energy_terms
            .iter()
            .any(|term| matches!(term, EnergyTermIR::Demag { .. }))
        && requested_demag_realization.requires_airbox()
    {
        return Err(PlanError {
            reasons: vec![format!(
                "{} Missing shared-domain FEM mesh with air.",
                FEM_AIRBOX_DEMAG_REQUIRED_MESSAGE
            )],
        });
    }
    let mut merged_equilibrium = Vec::new();
    let mut mesh_parts = Vec::with_capacity(problem.magnets.len());
    let mut mesh_sources = Vec::with_capacity(problem.magnets.len());
    let mut selected_material: Option<fullmag_ir::MaterialIR> = None;
    let mut magnet_materials = BTreeMap::<String, fullmag_ir::MaterialIR>::new();
    let mut magnet_entries = Vec::with_capacity(problem.magnets.len());
    let has_mixed_v3 = resolved_domain_mesh_asset
        .as_ref()
        .and_then(|asset| asset.build_report.as_ref())
        .and_then(|report| report.mixed_layer_topology_certificate_v3.as_ref())
        .is_some();

    for magnet in &problem.magnets {
        let Some(geometry_name) = region_to_geometry.get(magnet.region.as_str()).copied() else {
            errors.push(format!(
                "magnet '{}' references region '{}' with no geometry binding",
                magnet.name, magnet.region
            ));
            continue;
        };
        let Some(geometry_entry) = geometry_by_name.get(geometry_name).copied() else {
            errors.push(format!(
                "magnet '{}' references geometry '{}' which is missing from geometry.entries",
                magnet.name, geometry_name
            ));
            continue;
        };
        let Some(material) = problem
            .materials
            .iter()
            .find(|candidate| candidate.name == magnet.material)
            .cloned()
        else {
            errors.push(format!(
                "magnet '{}' references missing material '{}'",
                magnet.name, magnet.material
            ));
            continue;
        };
        magnet_materials.insert(magnet.name.clone(), material.clone());
        if let Some(reference_material) = selected_material.as_ref() {
            if !has_mixed_v3 && !compatible_fem_material(reference_material, &material) {
                if !heterogeneous_fem_material_shape_supported(reference_material, &material) {
                    errors.push(format!(
                        "current multi-body FEM eigen baseline requires shared anisotropy axes/material-law shape across magnets; '{}' is incompatible with '{}'",
                        magnet.name,
                        problem.magnets[0].name
                    ));
                } else if should_promote_fem_material_template(reference_material, &material) {
                    selected_material = Some(material.clone());
                }
            }
        } else {
            selected_material = Some(material.clone());
        }
        magnet_materials.insert(magnet.name.clone(), material.clone());

        let texture_target_bounds =
            geometry_texture_target_bounds_in_object_space(geometry_entry);
        magnet_entries.push(MagnetPlanningEntry {
            magnet_name: magnet.name.clone(),
            geometry_name: geometry_name.to_string(),
            object_translation: geometry_object_translation(geometry_entry),
            texture_region_center_object: texture_target_bounds.map(|(center, _)| center),
            texture_target_bounds_extent: texture_target_bounds.map(|(_, extent)| extent),
            initial_magnetization: magnet.initial_magnetization.clone(),
        });

        if resolved_domain_mesh_asset.is_some() {
            continue;
        }

        let mesh_asset = problem
            .geometry_assets
            .as_ref()
            .and_then(|assets| {
                assets
                    .fem_mesh_assets
                    .iter()
                    .find(|asset| asset.geometry_name == geometry_name)
            })
            .cloned();

        let mesh_asset = match mesh_asset {
            Some(asset) => asset,
            None => {
                errors.push(format!(
                    "geometry '{}' requires a precomputed FEM mesh asset; no MeshIR was provided",
                    geometry_name
                ));
                continue;
            }
        };

        let mesh = match (&mesh_asset.mesh, &mesh_asset.mesh_source) {
            (Some(mesh), _) => mesh.clone(),
            (None, Some(source)) => match load_mesh_from_source(source) {
                Ok(mesh) => mesh,
                Err(message) => {
                    errors.push(message);
                    continue;
                }
            },
            (None, None) => {
                errors.push(format!(
                    "geometry '{}' requires a FEM mesh asset with inline mesh or mesh_source",
                    geometry_name
                ));
                continue;
            }
        };

        let sample_points_object = match object_space_sample_points(
            &mesh.nodes,
            geometry_object_translation(geometry_entry),
        ) {
            Ok(points) => points,
            Err(message) => {
                errors.push(message);
                continue;
            }
        };
        match initial_vectors_for_magnet(
            &magnet.name,
            &mesh.mesh_name,
            magnet.initial_magnetization.as_ref(),
            mesh.nodes.len(),
            Some(&mesh.nodes),
            Some(&sample_points_object),
            texture_target_bounds.map(|(center, _)| center),
            texture_target_bounds.map(|(_, extent)| extent),
        ) {
            Ok(values) => merged_equilibrium.extend(values),
            Err(message) => errors.push(message),
        }
        mesh_parts.push((geometry_name.to_string(), mesh));
        mesh_sources.push(mesh_asset.mesh_source);
    }
    if problem.is_elastic_only() {
        selected_material = Some(elastic_only_placeholder_material());
        if resolved_domain_mesh_asset.is_none() {
            let (elastic_parts, elastic_sources) =
                collect_elastic_only_fem_mesh_parts(problem, &mut errors);
            mesh_parts.extend(elastic_parts);
            mesh_sources.extend(elastic_sources);
        }
    }

    let mut enable_exchange = false;
    let mut enable_demag = false;
    let mut external_field = None;
    let mut demag_realization = fullmag_ir::RequestedFemDemagIR::Auto;
    let mut interfacial_dmi: Option<f64> = None;
    let mut interfacial_dmi_normal: Option<[f64; 3]> = None;
    let mut bulk_dmi: Option<f64> = None;
    for term in &problem.energy_terms {
        match term {
            fullmag_ir::EnergyTermIR::Exchange => {
                if enable_exchange {
                    errors.push("Exchange is declared more than once".to_string());
                }
                enable_exchange = true;
            }
            fullmag_ir::EnergyTermIR::Demag { realization } => {
                if enable_demag {
                    errors.push("Demag is declared more than once".to_string());
                }
                enable_demag = true;
                demag_realization = *realization;
            }
            fullmag_ir::EnergyTermIR::Zeeman { b } => {
                if external_field.is_some() {
                    errors.push("Zeeman is declared more than once".to_string());
                }
                external_field = Some([b[0] / MU0, b[1] / MU0, b[2] / MU0]);
            }
            fullmag_ir::EnergyTermIR::InterfacialDmi {
                d,
                interface_normal,
                interface_normal_field,
            } => {
                if interfacial_dmi.is_some() {
                    errors.push("InterfacialDmi is declared more than once".to_string());
                }
                if interface_normal_field.is_some() {
                    errors.push(
                        "curvilinear InterfacialDmi interface_normal_field is not yet executable in the FEM eigen baseline; use time_evolution or relaxation"
                            .to_string(),
                    );
                }
                interfacial_dmi = Some(*d);
                interfacial_dmi_normal = *interface_normal;
            }
            fullmag_ir::EnergyTermIR::BulkDmi { d } => {
                if bulk_dmi.is_some() {
                    errors.push("BulkDmi is declared more than once".to_string());
                }
                bulk_dmi = Some(*d);
            }
            fullmag_ir::EnergyTermIR::RotatedInterfacialDmi { .. } => {
                errors.push(
                    "RotatedInterfacialDmi is not implemented for eigen execution".to_string(),
                );
            }
            fullmag_ir::EnergyTermIR::Magnetoelastic { .. }
                if *include_mechanics || allow_coupled_mechanics_proxy => {}
            other => {
                errors.push(format!(
                    "energy term '{:?}' is not yet executable in the FEM eigen baseline",
                    other
                ));
            }
        }
    }
    if interfacial_dmi.is_some() {
        match resolve_interfacial_dmi_normal(interfacial_dmi_normal) {
            Ok(normal) => interfacial_dmi_normal = normal,
            Err(reason) => errors.push(reason),
        }
    } else {
        interfacial_dmi_normal = None;
    }
    if !(enable_exchange
        || enable_demag
        || external_field.is_some()
        || interfacial_dmi.is_some()
        || bulk_dmi.is_some()
        || (problem.is_elastic_only() && (*include_mechanics || allow_coupled_mechanics_proxy)))
    {
        errors.push(
            "the current FEM eigen baseline requires at least one of Exchange, Demag, Zeeman, InterfacialDmi, or BulkDmi"
                .to_string(),
        );
    }
    if operator.include_demag && !enable_demag {
        errors.push(
            "eigen operator requested include_demag=true but the problem does not declare Demag()"
                .to_string(),
        );
    }
    let dispersion_validation = match eigen_dispersion_validation(problem) {
        Ok(validation) => validation,
        Err(error) => {
            errors.extend(error.reasons);
            None
        }
    };
    let k0_kittel_validation = match eigen_k0_kittel_validation(problem) {
        Ok(validation) => validation,
        Err(error) => {
            errors.extend(error.reasons);
            None
        }
    };
    let solver_policy = match eigen_solver_policy(problem) {
        Ok(policy) => policy,
        Err(error) => {
            errors.extend(error.reasons);
            None
        }
    };
    if let (Some(sweep), Some(validation)) =
        (bias_field_sweep.as_ref(), k0_kittel_validation.as_ref())
    {
        errors.extend(bias_field_sweep_kittel_mapping_errors(sweep, validation));
    }
    if dispersion_validation.is_some()
        && allows_k0_kittel_synthetic_demag_factor(&k0_kittel_validation, &k_sampling)
    {
        errors.push(
            "eigenmodes.dispersion_validation cannot be combined with the synthetic K0 demag-factor solver; dispersion validation requires a numeric FEM solve and postsolve analytic comparison"
                .to_string(),
        );
    }
    let floquet_airbox_dynamic_demag_cpu_path = floquet_airbox_dynamic_demag_cpu_plan_supported(
        problem,
        operator,
        target,
        *damping_policy,
        spin_wave_bc,
        *magnetostatic_bc,
        k_sampling,
        enable_demag,
        requested_demag_realization,
    );
    let floquet_airbox_dynamic_demag_gpu_candidate =
        floquet_airbox_dynamic_demag_gpu_plan_supported(
            problem,
            operator,
            target,
            *damping_policy,
            spin_wave_bc,
            *magnetostatic_bc,
            k_sampling,
            enable_demag,
            requested_demag_realization,
            fem_hints.order,
        );
    let floquet_airbox_dynamic_demag_gpu_path = floquet_airbox_dynamic_demag_gpu_candidate
        && selected_material.as_ref().is_some_and(|material| {
            first_unsupported_floquet_airbox_local_interaction(
                material,
                interfacial_dmi,
                bulk_dmi,
                spin_wave_bc,
                true,
            )
            .is_none()
        });
    // C-5: Fail-closed on inconsistent (FloquetAirbox, !Floquet) or missing demag.
    if *magnetostatic_bc == fullmag_ir::MagnetostaticBoundaryConditionIR::FloquetAirbox {
        if spin_wave_bc.kind() != fullmag_ir::SpinWaveBoundaryKindIR::Floquet {
            errors.push(
                "eigenmodes.floquet_airbox_requires_floquet_spin_wave_bc; fallback=none"
                    .to_string(),
            );
        }
        if !operator.include_demag || !enable_demag {
            errors.push(
                "eigenmodes.floquet_airbox_requires_demag; fallback=none".to_string(),
            );
        }
    }
    // C-5: Reject k != 0 and KPath on non-periodic finite-sample spin-wave BCs.
    if matches!(
        spin_wave_bc.kind(),
        fullmag_ir::SpinWaveBoundaryKindIR::Free
            | fullmag_ir::SpinWaveBoundaryKindIR::Pinned
            | fullmag_ir::SpinWaveBoundaryKindIR::SurfaceAnisotropy
    ) {
        match k_sampling {
            Some(fullmag_ir::KSamplingIR::Path { .. }) => {
                errors.push(format!(
                    "eigenmodes.nonperiodic_spin_wave_bc_rejects_k_path: spin_wave_bc={:?} represents a finite non-periodic sample and cannot use k_sampling=Path; fallback=none",
                    spin_wave_bc.kind()
                ));
            }
            Some(fullmag_ir::KSamplingIR::Single { k_vector })
                if k_vector
                    .iter()
                    .any(|component| !component.is_finite() || component.abs() > 1.0e-12) =>
            {
                errors.push(format!(
                    "eigenmodes.nonperiodic_spin_wave_bc_rejects_nonzero_k: spin_wave_bc={:?} represents a finite non-periodic sample and requires k=[0,0,0]; fallback=none",
                    spin_wave_bc.kind()
                ));
            }
            _ => {}
        }
    }
    if operator.include_demag
        && matches!(
            spin_wave_bc.kind(),
            fullmag_ir::SpinWaveBoundaryKindIR::Floquet
        )
        && !allows_k0_kittel_synthetic_demag_factor(&k0_kittel_validation, &k_sampling)
        && !floquet_airbox_dynamic_demag_cpu_path
        && !floquet_airbox_dynamic_demag_gpu_path
    {
        if *magnetostatic_bc == fullmag_ir::MagnetostaticBoundaryConditionIR::FloquetAirbox {
            errors.push(
                "magnetostatic_bc=floquet_airbox dynamic demag requires the strict double-precision CPU or explicit GPU P1 Floquet lane, with operator.kind='full_2x2' and an airbox Poisson Demag realization"
                    .to_string(),
            );
            if floquet_airbox_dynamic_demag_gpu_candidate
                && !floquet_airbox_dynamic_demag_gpu_path
            {
                errors.push(
                    "fem_eigen.floquet_airbox_dynamic_demag_gpu_requires_supported_local_terms; fallback=none"
                        .to_string(),
                );
            }
        } else {
            errors.push(
                "dynamic demag for Floquet periodic FEM requires magnetostatic_bc='floquet_airbox' and the validated Poisson-airbox path; disable demag or provide a numeric supported lane"
                    .to_string(),
            );
        }
    }
    match spin_wave_bc.kind() {
        fullmag_ir::SpinWaveBoundaryKindIR::Periodic => {
            let requested_pair_ids = spin_wave_bc.boundary_pair_ids();
            let has_pairs = if requested_pair_ids.is_empty() {
                if let Some(domain_asset) = resolved_domain_mesh_asset.as_ref() {
                    !domain_asset.mesh.periodic_node_pairs.is_empty()
                } else {
                    mesh_parts
                        .iter()
                        .any(|(_, mesh)| !mesh.periodic_node_pairs.is_empty())
                }
            } else {
                requested_pair_ids.iter().all(|pair_id| {
                    mesh_parts.iter().any(|(_, mesh)| {
                        mesh.periodic_node_pairs
                            .iter()
                            .any(|pair| pair.pair_id == *pair_id)
                    }) || resolved_domain_mesh_asset
                        .as_ref()
                        .is_some_and(|domain_asset| {
                            domain_asset
                                .mesh
                                .periodic_node_pairs
                                .iter()
                                .any(|pair| pair.pair_id == *pair_id)
                        })
                })
            };
            if !has_pairs {
                errors.push(
                    "spin_wave_bc.kind='periodic' requires mesh.periodic_node_pairs metadata"
                        .to_string(),
                );
            }
        }
        fullmag_ir::SpinWaveBoundaryKindIR::Floquet => {
            let requested_pair_ids = spin_wave_bc.boundary_pair_ids();
            let has_pairs = if requested_pair_ids.is_empty() {
                if let Some(domain_asset) = resolved_domain_mesh_asset.as_ref() {
                    !domain_asset.mesh.periodic_node_pairs.is_empty()
                } else {
                    mesh_parts
                        .iter()
                        .any(|(_, mesh)| !mesh.periodic_node_pairs.is_empty())
                }
            } else {
                requested_pair_ids.iter().all(|pair_id| {
                    mesh_parts.iter().any(|(_, mesh)| {
                        mesh.periodic_node_pairs
                            .iter()
                            .any(|pair| pair.pair_id == *pair_id)
                    }) || resolved_domain_mesh_asset
                        .as_ref()
                        .is_some_and(|domain_asset| {
                            domain_asset
                                .mesh
                                .periodic_node_pairs
                                .iter()
                                .any(|pair| pair.pair_id == *pair_id)
                        })
                })
            };
            if !has_pairs {
                errors.push(
                    "spin_wave_bc.kind='floquet' requires mesh.periodic_node_pairs metadata"
                        .to_string(),
                );
            }
            if !matches!(
                k_sampling,
                Some(fullmag_ir::KSamplingIR::Single { .. })
                    | Some(fullmag_ir::KSamplingIR::Path { .. })
            ) {
                errors.push(
                    "spin_wave_bc.kind='floquet' requires k_sampling=Single{ k_vector = [...] }"
                        .to_string(),
                );
            }
        }
        fullmag_ir::SpinWaveBoundaryKindIR::SurfaceAnisotropy => {
            if spin_wave_bc
                .surface_anisotropy_ks()
                .is_none_or(|ks| !ks.is_finite() || ks <= 0.0)
            {
                errors.push(
                    "spin_wave_bc.kind='surface_anisotropy' requires surface_anisotropy_ks > 0"
                        .to_string(),
                );
            }
            if spin_wave_bc
                .surface_anisotropy_axis()
                .is_none_or(|axis| axis.iter().all(|component| component.abs() <= 1e-30))
            {
                errors.push(
                    "spin_wave_bc.kind='surface_anisotropy' requires a non-zero surface_anisotropy_axis"
                        .to_string(),
                );
            }
        }
        _ => {}
    }

    validate_eigen_outputs(
        &problem.study.sampling().outputs,
        k_sampling.as_ref(),
        bias_field_sweep.is_some() && eigen_policy_single_k0(k_sampling.as_ref()),
        &mut errors,
    );
    if problem.backend_policy.execution_precision != ExecutionPrecision::Double {
        errors.push(fem_single_precision_rejection(
            runtime_requests_cuda(problem),
            "FEM eigen",
        ));
    }

    let gyromagnetic_ratio = dynamics.gyromagnetic_ratio();

    if !errors.is_empty() {
        return Err(PlanError { reasons: errors });
    }

    let material = selected_material.unwrap_or_else(elastic_only_placeholder_material);
    if floquet_airbox_dynamic_demag_cpu_path || floquet_airbox_dynamic_demag_gpu_path {
        if let Some(interaction) = first_unsupported_floquet_airbox_local_interaction(
            &material,
            interfacial_dmi,
            bulk_dmi,
            spin_wave_bc,
            floquet_airbox_dynamic_demag_cpu_path,
        ) {
            return Err(PlanError {
                reasons: vec![format!(
                    "fem_eigen.floquet_airbox_dynamic_demag_unsupported_local_interaction: '{interaction}'; fallback=none"
                )],
            });
        }
    }
    if bias_field_sweep.is_some() && material.damping != 0.0 {
        return Err(PlanError {
            reasons: vec![
                "eigenmodes.bias_field_sweep_requires_alpha_zero; fallback=none".to_string(),
            ],
        });
    }
    let geometry_to_object_id = geometry_to_object_id_map_with_solids(problem, &magnet_entries);
    let (mesh, raw_object_segments, mesh_source, mut equilibrium_magnetization) =
        if let Some(domain_asset) = resolved_domain_mesh_asset.as_ref() {
            let mut equilibrium = if problem.is_elastic_only() {
                Vec::new()
            } else {
                vec![[0.0, 0.0, 0.0]; domain_asset.mesh.nodes.len()]
            };
            for entry in &magnet_entries {
                let matching_segments = domain_asset
                    .object_segments
                    .iter()
                    .filter(|segment| segment_matches_magnet_entry(segment, entry))
                    .collect::<Vec<_>>();
                if matching_segments.is_empty() {
                    return Err(PlanError {
                        reasons: vec![format!(
                            "shared-domain FEM mesh asset is missing a segment for geometry '{}'",
                            entry.geometry_name
                        )],
                    });
                };
                assign_domain_initial_for_segments(
                    &mut equilibrium,
                    &domain_asset.mesh,
                    &domain_asset.mesh_parts,
                    &matching_segments,
                    entry,
                )?;
            }
            (
                domain_asset.mesh.clone(),
                domain_asset.object_segments.clone(),
                domain_asset.mesh_source.clone(),
                equilibrium,
            )
        } else {
            let (mesh, object_segments) =
                merge_fem_meshes(&mesh_parts).map_err(|message| PlanError {
                    reasons: vec![message],
                })?;
            let mesh_source = if mesh_parts.len() == 1 {
                mesh_sources.first().cloned().flatten()
            } else {
                None
            };
            (mesh, object_segments, mesh_source, merged_equilibrium)
        };
    let object_segments = remap_segment_object_ids(&raw_object_segments, &geometry_to_object_id)?;
    let mesh_build_report = resolved_domain_mesh_asset
        .as_ref()
        .and_then(|asset| asset.build_report.clone());
    let scope = response_source.filter(|rf| mesh.quadratic_geometry.is_some() || rf.requests_lagrange_consistent())
        .unwrap_or(problem);
    reject_unsupported_mixed_topology(scope, &mesh, mesh_build_report.as_ref()).map_err(
        |reason| PlanError {
            reasons: vec![reason],
        },
    )?;
    let mesh_name = mesh.mesh_name.clone();
    let n_nodes = mesh.nodes.len();
    let n_elements = mesh.cell_count();
    let domain_mesh_mode = resolved_domain_mesh_mode_for_report(&mesh, mesh_build_report.as_ref());
    if enable_demag
        && operator.include_demag
        && mesh_build_report
            .as_ref()
            .and_then(|report| report.mixed_layer_topology_certificate_v3.as_ref())
            .is_some_and(|cert| {
                cert.body_separation_pairs
                    .iter()
                    .any(|pair| pair.contact_state == "touching_split_interface")
            })
    {
        return Err(PlanError {
            reasons: vec![
                "fem_mtj_touching_split_interface_demag_unsupported: touching_split_interface requires scalar-potential tie reduction for H1 magnetostatic continuity; fallback=none"
                    .to_string(),
            ],
        });
    }
    if enable_demag
        && shared_domain_mesh_requested(problem, demag_realization)
        && domain_mesh_mode != fullmag_ir::FemDomainMeshModeIR::SharedDomainMeshWithAir
    {
        return Err(PlanError {
            reasons: vec![format!(
                "{} Shared-domain FEM was requested, but the resolved final FEM mesh has no air region. Attach a conformal shared-domain mesh asset.",
                FEM_AIRBOX_DEMAG_REQUIRED_MESSAGE
            )],
        });
    }
    let mut resolved_mesh_parts = if let Some(domain_asset) = resolved_domain_mesh_asset.as_ref() {
        let mut parts = domain_asset.mesh_parts.clone();
        for part in &mut parts {
            if let Some(ref geo_id) = part.object_id.clone() {
                let mut mapped = geometry_to_object_id.get(geo_id.as_str()).copied();
                if mapped.is_none() && geo_id.ends_with("_geom") {
                    mapped = geometry_to_object_id
                        .get(&geo_id[..geo_id.len() - 5])
                        .copied();
                }
                if let Some(mapped) = mapped {
                    part.object_id = Some(mapped.to_string());
                }
            }
        }
        parts
    } else {
        build_mesh_parts_from_segments(&mesh, &object_segments, domain_mesh_mode)
    };
    assign_material_ids_to_mesh_parts(
        &mut resolved_mesh_parts,
        &magnet_entries,
        &magnet_materials,
    );
    apply_fem_region_texture_overrides(
        problem,
        &mesh,
        &resolved_mesh_parts,
        &object_segments,
        &magnet_entries,
        &mut equilibrium_magnetization,
    )?;
    let base_material_nodal = material.clone();
    let mut material = build_region_material_fields(
        problem,
        &material,
        &mesh,
        &object_segments,
        &magnet_materials,
        interfacial_dmi,
        interfacial_dmi_normal,
        None,
    )?
    .material;
    // Preserve non-uniform nodal fields explicitly pre-attached on MaterialIR
    // when neither spatial material_parameter_fields nor heterogeneous magnets
    // materialized a replacement field (anisotropy fields are already resolved
    // and normalized inside build_region_material_fields via pack_fem_nodal_anisotropy).
    if material.ms_field.is_none() {
        material.ms_field = base_material_nodal
            .ms_field
            .filter(|values| values_differ(values, material.saturation_magnetisation));
    }
    if material.a_field.is_none() {
        material.a_field = base_material_nodal
            .a_field
            .filter(|values| values_differ(values, material.exchange_stiffness));
    }
    if material.alpha_field.is_none() {
        material.alpha_field = base_material_nodal
            .alpha_field
            .filter(|values| values_differ(values, material.damping));
    }
    if material.dind_field.is_none() {
        material.dind_field = base_material_nodal
            .dind_field
            .filter(|values| values_differ(values, material.interfacial_dmi.unwrap_or(0.0)));
    }
    if material.dbulk_field.is_none() {
        material.dbulk_field = base_material_nodal
            .dbulk_field
            .filter(|values| values_differ(values, material.bulk_dmi.unwrap_or(0.0)));
    }
    if has_mixed_v3 && !magnet_materials.is_empty() {
        let (shared_ms_jump, shared_a_jump) =
            detect_conformal_shared_node_jumps(&mesh, &object_segments, &magnet_materials)?;
        let has_explicit_nodal_override = |parameter: fullmag_ir::MaterialParameterNameIR| {
            problem
                .material_parameter_fields
                .iter()
                .any(|assignment| assignment.region_id.is_none() && assignment.parameter == parameter)
        };
        if shared_ms_jump
            && !has_explicit_nodal_override(fullmag_ir::MaterialParameterNameIR::Ms)
        {
            material.ms_field = None;
        }
        if shared_a_jump
            && !has_explicit_nodal_override(fullmag_ir::MaterialParameterNameIR::Aex)
        {
            material.a_field = None;
        }
    }
    if interfacial_dmi.is_none() {
        interfacial_dmi = material.interfacial_dmi;
    }
    if bulk_dmi.is_none() {
        bulk_dmi = material.bulk_dmi;
    }
    if interfacial_dmi.is_some()
        || material
            .dind_field
            .as_ref()
            .is_some_and(|values| !values.is_empty())
    {
        match resolve_interfacial_dmi_normal(interfacial_dmi_normal) {
            Ok(normal) => interfacial_dmi_normal = normal,
            Err(reason) => {
                return Err(PlanError {
                    reasons: vec![reason],
                });
            }
        }
    }
    if floquet_airbox_dynamic_demag_cpu_path || floquet_airbox_dynamic_demag_gpu_path {
        if let Some(interaction) = first_unsupported_floquet_airbox_local_interaction(
            &material,
            interfacial_dmi,
            bulk_dmi,
            spin_wave_bc,
            floquet_airbox_dynamic_demag_cpu_path,
        ) {
            return Err(PlanError {
                reasons: vec![format!(
                    "fem_eigen.floquet_airbox_dynamic_demag_unsupported_local_interaction: '{interaction}'; fallback=none"
                )],
            });
        }
    }
    let domain_frame = problem_domain_frame(problem)
        .map(|frame| frame.with_mesh_bounds(mesh_bounds(&mesh)))
        .and_then(DomainFrameIR::finalized);

    // Phase-1A: normalize and reject unimplemented models (eigen path).
    let demag_realization = demag_realization.normalized();
    if !demag_realization.is_implemented() {
        return Err(PlanError {
            reasons: vec![format!(
                "Demag model '{}' is not yet implemented. Currently supported: airbox and fredkin_koehler.",
                demag_realization.model_name(),
            )],
        });
    }

    let resolved_demag_realization: Option<fullmag_ir::ResolvedFemDemagIR> = if enable_demag
        && operator.include_demag
    {
        let has_air_elements = mesh_has_air_elements_for_report(&mesh, mesh_build_report.as_ref());
        if demag_realization.requires_airbox() && !has_air_elements {
            return Err(PlanError {
                reasons: vec![format!(
                    "{} The resolved FEM mesh has no air elements.",
                    FEM_AIRBOX_DEMAG_REQUIRED_MESSAGE
                )],
            });
        }
        Some(match demag_realization {
            fullmag_ir::RequestedFemDemagIR::PoissonDirichlet => {
                fullmag_ir::ResolvedFemDemagIR::PoissonDirichlet
            }
            fullmag_ir::RequestedFemDemagIR::PoissonRobin => {
                fullmag_ir::ResolvedFemDemagIR::PoissonRobin
            }
            fullmag_ir::RequestedFemDemagIR::Auto => fullmag_ir::ResolvedFemDemagIR::PoissonRobin,
            fullmag_ir::RequestedFemDemagIR::Bem => fullmag_ir::ResolvedFemDemagIR::Bem,
            fullmag_ir::RequestedFemDemagIR::FredkinKoehler => {
                fullmag_ir::ResolvedFemDemagIR::FredkinKoehler
            }
            fullmag_ir::RequestedFemDemagIR::Fmm => fullmag_ir::ResolvedFemDemagIR::Fmm,
        })
    } else {
        None
    };
    let air_box_config =
        build_air_box_config(problem, &mesh, resolved_demag_realization).map_err(|reason| {
            PlanError {
                reasons: vec![reason],
            }
        })?;
    if !errors.is_empty() {
        return Err(PlanError { reasons: errors });
    }

    // Only the validated driven-response proxy may carry P2 magnetic coefficients.
    let allow_order_2_mechanics = (*include_mechanics || allow_coupled_mechanics_proxy)
        && crate::mechanics::problem_has_v2_mechanics(problem)
        && fem_hints.order == 2;
    if fem_hints.order != 1 && !allow_order_2_mechanics && !magnetic_p2_response {
        return Err(PlanError {
            reasons: vec![format!(
                "Magnetic FEM eigenmodes require first-order (P1) magnetization, requested fe_order = {}.",
                fem_hints.order,
            )],
        });
    }

    // C-5: An isolated finite body with Demag, Full2x2, Free/SurfaceAnisotropy
    // at k=0 on a shared-domain airbox mesh must route through open_airbox_k0
    // so dynamic demag is never silently dropped into legacy eigen_operator.rs.
    let promote_isolated_open_demag_to_open_airbox_k0 =
        *magnetostatic_bc == fullmag_ir::MagnetostaticBoundaryConditionIR::Open
            && enable_demag
            && operator.include_demag
            && matches!(operator.kind, fullmag_ir::EigenOperatorIR::Full2x2)
            && matches!(
                spin_wave_bc.kind(),
                fullmag_ir::SpinWaveBoundaryKindIR::Free
                    | fullmag_ir::SpinWaveBoundaryKindIR::SurfaceAnisotropy
            )
            && k_sampling_is_gamma_only(k_sampling)
            && domain_mesh_mode == fullmag_ir::FemDomainMeshModeIR::SharedDomainMeshWithAir
            && air_box_config.is_some()
            && mesh.periodic_node_pairs.is_empty()
            && mesh.periodic_boundary_pairs.is_empty()
            && problem.validation_profile.execution_mode == fullmag_ir::ExecutionMode::Strict
            && problem.backend_policy.execution_precision == ExecutionPrecision::Double
            && resolved_demag_realization.is_some_and(|r| r.is_poisson())
            && !matches!(target, fullmag_ir::EigenTargetIR::Lowest);
    let effective_magnetostatic_bc = if promote_isolated_open_demag_to_open_airbox_k0 {
        fullmag_ir::MagnetostaticBoundaryConditionIR::OpenAirboxK0
    } else {
        *magnetostatic_bc
    };
    let mut effective_k_sampling = if promote_isolated_open_demag_to_open_airbox_k0
        && k_sampling.is_none()
    {
        Some(fullmag_ir::KSamplingIR::Single {
            k_vector: [0.0, 0.0, 0.0],
        })
    } else {
        k_sampling.clone()
    };

    let execution_resolution = if open_airbox_k0_execution_requested(effective_magnetostatic_bc) {
        validate_open_airbox_k0_plan_inputs(
            &mesh,
            operator,
            resolved_demag_realization,
            air_box_config.as_ref(),
            effective_k_sampling.as_ref(),
        )?;
        // Audit M5: Canonicalize accepted near-zero k_vector (<= 1e-12) to exact
        // [0.0, 0.0, 0.0] so downstream strict zero checks always agree.
        if let Some(fullmag_ir::KSamplingIR::Single { k_vector }) = &mut effective_k_sampling {
            if k_vector
                .iter()
                .all(|component| component.is_finite() && component.abs() <= 1.0e-12)
            {
                *k_vector = [0.0, 0.0, 0.0];
            }
        }
        Some(resolve_open_airbox_k0_execution(problem)?)
    } else if k0_kittel_periodic_airbox_execution_requested(
        effective_magnetostatic_bc,
        k0_kittel_validation.as_ref(),
    ) {
        Some(resolve_k0_periodic_airbox_execution(problem)?)
    } else if floquet_airbox_dynamic_demag_gpu_path {
        Some(resolve_floquet_airbox_dynamic_demag_execution(problem, true)?)
    } else if floquet_airbox_dynamic_demag_cpu_path {
        Some(resolve_floquet_airbox_dynamic_demag_execution(problem, false)?)
    } else if matches!(operator.kind, fullmag_ir::EigenOperatorIR::Bdmm(_)) && !operator.include_demag {
        Some(FemEigenExecutionResolutionIR {
            requested_device: fullmag_ir::ExecutionDevice::Cpu,
            resolved_device: fullmag_ir::ExecutionDevice::Cpu,
            requested_precision: problem.backend_policy.execution_precision,
            resolved_precision: ExecutionPrecision::Double,
            requested_engine: FemEigenEngineIR::Auto,
            resolved_engine: FemEigenEngineIR::FloquetCpuSlepc,
            fallback_used: false,
            fallback_reason: None,
            selection_reason: "fem_eigen.bdmm_floquet.explicit_cpu".into(),
        })
    } else {
        None
    };
    let bias_execution = bias_field_sweep.as_ref().map(|_| {
        execution_resolution
            .as_ref()
            .expect("validated bias-field sweeps always resolve periodic-airbox K0 execution")
            .clone()
    });
    let bias_field_samples = bias_field_sweep
        .as_ref()
        .map(|sweep| {
            sweep
                .samples_a_per_m
                .iter()
                .enumerate()
                .map(
                    |(sample_index, field_a_per_m)| FemEigenBiasFieldSamplePlanIR {
                        sample_index: sample_index as u32,
                        field_a_per_m: *field_a_per_m,
                        equilibrium_policy: sweep.equilibrium_policy,
                        continuation_seed: sweep.continuation_seed,
                        execution: bias_execution
                            .clone()
                            .expect("bias-field sample has an execution binding"),
                    },
                )
                .collect()
        })
        .unwrap_or_default();

    let mut mtj_interfaces = crate::mtj::resolve_fem_mtj_interfaces(
        problem,
        &mesh,
        mesh_build_report.as_ref(),
        &object_segments,
        &magnet_materials,
    )?;
    if let Some(mtj) = mtj_interfaces.as_mut() {
        mtj.use_consistent_mass = Some(false);
    }
    let mechanical_plan = if *include_mechanics {
        let lowered = crate::mechanics::lower_fem_v2_mechanics(
            problem,
            &mesh,
            &object_segments,
            &resolved_mesh_parts,
            fem_hints.order,
            true,
        )?;
        apply_fem_stress_free_reference(problem, &mut material, &lowered)?;
        pack_fem_nodal_anisotropy(problem, &mesh, &object_segments, &mut material, Some(&lowered.delta_kc1_by_object))?;
        lowered.mechanics
    } else {
        None
    };

    if response_source.is_some() && problem.magnets.len() > 1 {
        if magnetic_p2_response && mesh.quadratic_geometry.is_none() {
            return Err(PlanError { reasons: vec![
                "Multi-material P2 response requires a mapped Tet4 mesh. fallback=none".into(),
            ] });
        }
        if mesh.quadratic_geometry.is_some() {
            // Discard only the proxy's derived nodal representation. The
            // original, independently resolved materials below are required.
            if !problem.material_parameter_fields.is_empty() || magnet_materials.values()
                .any(|m| m.ms_field.is_some() || m.a_field.is_some())
            {
                return Err(PlanError { reasons: vec![
                    "DG0 RF cannot combine cell coefficients with nodal overrides".into(),
                ] });
            }
            material.ms_field = None;
            material.a_field = None;
        }
    }
    if magnetic_p2_response || mesh.quadratic_geometry.is_some() {
        p2::validate_space(&mesh, &material, resolved_demag_realization, problem.requests_lagrange_consistent())?;
    }
    let fem_plan = FemEigenPlanIR {
        mesh_name: mesh_name.clone(),
        mesh_source,
        mesh,
        object_segments,
        mesh_parts: resolved_mesh_parts,
        mesh_build_report,
        domain_mesh_mode,
        domain_frame,
        fe_order: fem_hints.order,
        hmax: fem_hints.hmax,
        equilibrium_magnetization,
        material,
        operator: operator.clone(),
        count: *count,
        target: target.clone(),
        equilibrium: equilibrium.clone(),
        k_sampling: effective_k_sampling,
        bias_field_samples,
        normalization: *normalization,
        damping_policy: *damping_policy,
        enable_exchange,
        enable_demag: enable_demag && operator.include_demag,
        interfacial_dmi,
        dmi_interface_normal: interfacial_dmi_normal,
        bulk_dmi,
        external_field,
        gyromagnetic_ratio,
        precision: problem.backend_policy.execution_precision,
        exchange_bc: ExchangeBoundaryCondition::Neumann,
        spin_wave_bc: spin_wave_bc.clone(),
        demag_realization: resolved_demag_realization,
        air_box_config,
        mode_tracking: mode_tracking.clone(),
        dispersion_validation,
        k0_kittel_validation,
        solver_policy,
        magnetostatic_bc: effective_magnetostatic_bc,
        mtj_interfaces,
        include_mechanics: *include_mechanics,
        mechanical_plan,
        equilibrium_mechanics: certified_equilibrium_mechanics,
        mechanical_damping_policy: *mechanical_damping_policy,
    };

    if matches!(fem_plan.operator.kind, fullmag_ir::EigenOperatorIR::Bdmm(_)) {
        crate::fem_bdmm::lattice(&fem_plan).map_err(|message| PlanError {
            reasons: vec![message],
        })?;
    }

    if (floquet_airbox_dynamic_demag_cpu_path || floquet_airbox_dynamic_demag_gpu_path)
        && !eigen_policy_floquet_pair_sets_match(&fem_plan)
    {
        return Err(PlanError {
            reasons: vec![
                "floquet_airbox_dynamic_demag_pair_selection_unsupported: shared-domain assembly requires all mesh periodic pairs and matching boundary metadata; use an empty selector (all) or the explicit full pair set; no fallback was selected".to_string(),
            ],
        });
    }

    if floquet_airbox_dynamic_demag_cpu_path
        && !eigen_policy_floquet_phase_is_nontrivial(&fem_plan)
    {
        return Err(PlanError {
            reasons: vec![
                "fem_eigen.floquet_airbox_dynamic_demag_cpu_requires_nontrivial_seam_phase; fallback=none"
                    .to_string(),
            ],
        });
    }

    if floquet_airbox_dynamic_demag_gpu_path
        && !eigen_policy_floquet_phase_is_nontrivial(&fem_plan)
    {
        return Err(PlanError {
            reasons: vec![
                "fem_eigen.floquet_airbox_dynamic_demag_gpu_requires_nontrivial_seam_phase; fallback=none"
                    .to_string(),
            ],
        });
    }

    if fem_plan.solver_policy.is_some()
        && !fem_eigen_solver_policy_has_native_path(
            &fem_plan,
            runtime_requests_cuda(problem),
            floquet_airbox_dynamic_demag_cpu_path,
            floquet_airbox_dynamic_demag_gpu_path,
        )
    {
        return Err(PlanError {
            reasons: vec![
                "runtime_metadata.modal_solver_policy requires a structurally selected native PETSc/SLEPc FEM modal path; reference dense/LOBPCG paths do not implement solver overrides"
                    .to_string(),
            ],
        });
    }

    let study_note = format!(
        "study: eigenmodes operator={:?} count={} normalization={:?} damping_policy={:?}",
        fem_plan.operator.kind, fem_plan.count, fem_plan.normalization, fem_plan.damping_policy
    );
    let material_field_plans = gather_fem_material_field_plans(
        problem,
        &fem_plan.material,
        fem_plan.mesh.nodes.len(),
        None,
        None,
    );
    let mut provenance_notes = vec![
        if resolved_domain_mesh_asset.is_some() {
            "Bootstrap FEM eigen planner using study-level shared-domain mesh asset".to_string()
        } else {
            "Bootstrap FEM eigen planner with separate FemEigenPlanIR".to_string()
        },
        format!("mesh asset: {mesh_name} ({n_nodes} nodes, {n_elements} elements)"),
        format!(
            "active terms: exchange={}, demag={}, zeeman={}",
            enable_exchange,
            enable_demag && operator.include_demag,
            external_field.is_some()
        ),
        study_note,
        execution_resolution.as_ref().map_or_else(
            || "FEM eigen execution currently targets the transitional CPU FEM baseline; native MFEM/SLEPc integration remains future work".to_string(),
            |resolution| format!(
                "FEM eigen execution resolved: requested_device={:?}, resolved_device={:?}, requested_engine={:?}, resolved_engine={:?}, fallback_used={}, selection_reason={}",
                resolution.requested_device,
                resolution.resolved_device,
                resolution.requested_engine,
                resolution.resolved_engine,
                resolution.fallback_used,
                resolution.selection_reason,
            ),
        ),
    ];
    if floquet_airbox_dynamic_demag_gpu_path {
        provenance_notes.push(
            "FEM nonzero-k Floquet dynamic demag resolved to the GPU cuDSS Hermitian augmented modal solver"
                .to_string(),
        );
    } else if floquet_airbox_dynamic_demag_cpu_path {
        provenance_notes.push(
            "FEM nonzero-k Floquet dynamic demag resolved to the CPU Poisson-airbox Schur/MUMPS modal solver; non-airbox realizations remain fail-closed"
                .to_string(),
        );
    }
    for field_plan in &material_field_plans {
        provenance_notes.extend(field_plan.warnings.iter().cloned());
    }

    Ok(ExecutionPlanIR {
        common: CommonPlanMeta {
            ir_version: IR_VERSION.to_string(),
            requested_backend: problem.backend_policy.requested_backend,
            resolved_backend,
            execution_mode: problem.validation_profile.execution_mode,
            material_field_plans,
        },
        backend_plan: BackendPlanIR::FemEigen(fem_plan),
        output_plan: OutputPlanIR {
            outputs: problem.study.sampling().outputs.clone(),
        },
        provenance: ProvenancePlanIR {
            notes: provenance_notes,
            fem_eigen_execution_resolution: execution_resolution,
            ..Default::default()
        },
    })
}

/// Bind material identities to the actual packed element selectors. A
/// shared node cannot supply either of the two one-sided coefficients.
pub(crate) fn mapped_rf_material(
    problem: &ProblemIR,
    mesh: &fullmag_ir::MeshIR,
    parts: &[fullmag_ir::FemMeshPartIR],
    damping: f64,
) -> Result<fullmag_ir::FemFrequencyResponseDg0IR, PlanError> {
    use fullmag_ir::{FemMeshPartRole, FemMeshPartSelector as Selector, FemRegionMaterialIR};
    let reject = |reason: &str| PlanError {
        reasons: vec![format!("Mapped DG0 RF: {reason}. fallback=none")],
    };
    if mesh.element_markers.len() != mesh.cell_count() {
        return Err(reject("expected one marker per packed cell"));
    }
    let mut regions = BTreeMap::<u32, FemRegionMaterialIR>::new();
    let mut owners = std::collections::BTreeSet::new();
    let mut assigned = vec![false; mesh.cell_count()];
    for part in parts.iter().filter(|p| p.role == FemMeshPartRole::MagneticObject) {
        let key = part.object_id.as_deref().ok_or_else(|| reject("missing object identity"))?;
        // The eigen proxy remaps geometry IDs to the authored magnet name.
        // Persist the immutable ID when available, rejecting alias collisions.
        let mut matches = problem.magnets.iter().filter(|magnet| {
            magnet.object_id.as_deref() == Some(key) || magnet.name == key
        });
        let owner = matches.next().ok_or_else(|| reject("missing magnetic owner"))?;
        let id = owner.object_id.as_deref().unwrap_or(&owner.name);
        if matches.next().is_some() || part.material_id.as_ref().is_some_and(|v| v != &owner.material) {
            return Err(reject("ambiguous owner or inconsistent material identity"));
        }
        let mut materials = problem.materials.iter().filter(|mat| mat.name == owner.material);
        let material = materials.next().ok_or_else(|| reject("missing material"))?;
        if materials.next().is_some() {
            return Err(reject("ambiguous material"));
        }
        owners.insert(id);
        let mut visit = |cell: usize| -> Result<(), PlanError> {
            let marker = mesh.element_markers.get(cell).copied()
                .ok_or_else(|| reject("cell selector exceeds packed mesh"))?;
            if marker == 0 || std::mem::replace(&mut assigned[cell], true) {
                return Err(reject("overlapping cell assignment or magnetic selection in air"));
            }
            let region = regions.entry(marker).or_insert_with(|| FemRegionMaterialIR {
                element_marker: marker, object_id: id.to_owned(), material: material.clone(),
            });
            if region.object_id != id {
                return Err(reject("one marker refers to multiple materials"));
            }
            Ok(())
        };
        match &part.element_selector {
            Selector::ElementMarkerSet { markers } if !markers.is_empty() => {
                if markers.iter().any(|m| !mesh.element_markers.contains(m)) {
                    return Err(reject("unknown magnetic marker"));
                }
                for (i, mark) in mesh.element_markers.iter().enumerate() {
                    if markers.contains(mark) { visit(i)?; }
                }
            }
            Selector::ElementRange { start, count } if *count > 0 => {
                let end = (*start as usize).checked_add(*count as usize)
                    .filter(|&end| end <= mesh.cell_count()).ok_or_else(|| reject("invalid cell range"))?;
                for i in *start as usize..end { visit(i)?; }
            }
            _ => return Err(reject("expected complete cell ranges or marker sets")),
        }
    }
    if owners.len() != problem.magnets.len() || assigned.iter().zip(&mesh.element_markers)
        .any(|(&active, &marker)| active != (marker != 0))
    {
        return Err(reject("incomplete object or cell coverage"));
    }
    fullmag_ir::FemFrequencyResponseDg0IR::bind(mesh, regions.into_values().collect(), damping)
        .map_err(|why| reject(&why))
}

pub(crate) fn validate_magnetic_response_material_transfer(
    eigen: &FemEigenPlanIR,
) -> Result<(), PlanError> {
    // Called only when no explicit DG0 transfer was resolved.
    if eigen.mtj_interfaces.as_ref().is_some_and(|fields| {
        fields.ms_element_field.is_some()
            || (eigen.enable_exchange && fields.a_element_field.is_some())
    }) {
        return Err(PlanError {
            reasons: vec!["Magnetic FEM frequency response cannot preserve DG0 Ms or active DG0 exchange coefficients on a conformal interface.".into()],
        });
    }
    Ok(())
}

pub(crate) fn plan_fem_frequency_response(
    problem: &ProblemIR,
    resolved_backend: BackendTarget,
) -> Result<ExecutionPlanIR, PlanError> {
    let magnetic_p2 = p2::validate_request(problem)?;
    if problem
        .energy_terms
        .iter()
        .any(|term| matches!(term, EnergyTermIR::RotatedInterfacialDmi { .. }))
    {
        return Err(PlanError {
            reasons: vec![
                "RotatedInterfacialDmi is not implemented for frequency-domain execution"
                    .to_string(),
            ],
        });
    }
    let fullmag_ir::StudyIR::FrequencyResponse {
        dynamics,
        operator,
        equilibrium,
        k_sampling,
        normalization,
        damping_policy,
        spin_wave_bc,
        magnetostatic_bc,
        excitation,
        frequencies_hz,
        solver_policy,
        sampling,
        include_mechanics,
        equilibrium_mechanics,
        mechanical_damping_policy,
    } = &problem.study
    else {
        unreachable!("plan_fem_frequency_response is only called for StudyIR::FrequencyResponse");
    };

    if !*include_mechanics && (equilibrium_mechanics.is_some() || mechanical_damping_policy.is_some())
    {
        return Err(PlanError {
            reasons: vec![
                "equilibrium_mechanics and mechanical_damping_policy require include_mechanics=true"
                    .to_string(),
            ],
        });
    }
    let certified_equilibrium_mechanics = if *include_mechanics {
        crate::mechanics::validate_deferred_v2_1_flags_and_gpu(problem)?;
        crate::mechanics::validate_certified_equilibrium_mechanical_state(
            equilibrium_mechanics.as_ref(),
            problem.equilibrium_mechanical_state.as_ref(),
            false,
        )?
    } else {
        None
    };

    let mut errors = Vec::new();
    validate_frequency_response_outputs(&sampling.outputs, &mut errors);
    if problem.field_drives.iter().any(|drive| drive.enabled) {
        errors.push(
            "FEM frequency response does not apply time-domain field_drives; configure the harmonic RF excitation via study.excitation"
                .to_string(),
        );
    }
    if !problem.mask_field_drives.is_empty() {
        errors.push(
            "FEM frequency response does not apply mask_field_drives; configure the harmonic RF excitation via study.excitation"
                .to_string(),
        );
    }
    if !problem.current_modules.is_empty() {
        errors.push(
            "FEM frequency response does not apply current_modules (STT/SOT/Oersted/antenna current drives)"
                .to_string(),
        );
    }
    if !problem.antenna_field_solve_stages.is_empty()
        || !problem.antenna_target_projections.is_empty()
    {
        errors.push(
            "FEM frequency response does not bridge solved antenna field projections yet; configure study.excitation directly"
                .to_string(),
        );
    }
    if !problem.magnetization_constraints.is_empty() {
        errors.push(
            "FEM frequency response does not apply magnetization_constraints (e.g. frozen_spins)"
                .to_string(),
        );
    }
    if problem
        .temperature
        .is_some_and(|temp| !temp.is_finite() || temp > 0.0)
    {
        errors.push(
            "FEM frequency response is a zero-temperature linearized harmonic study and does not apply finite temperature thermal noise"
                .to_string(),
        );
    }
    if matches!(operator.kind, fullmag_ir::EigenOperatorIR::Bdmm(_)) {
        errors.push(
            "FEM frequency response does not implement BDMM dynamic-matrix operators; use operator='full_2x2'; fallback=none"
                .to_string(),
        );
    }
    if spin_wave_bc
        .surface_anisotropy_ks()
        .is_some_and(|ks| !ks.is_finite() || ks.abs() > 1.0e-30)
    {
        errors.push(
            "FEM frequency response does not implement boundary surface_anisotropy_ks yet; fallback=none"
                .to_string(),
        );
    }
    let bernstein_kind = match solver_policy.as_ref().and_then(|p| p.preconditioner) {
        Some(fullmag_ir::FrequencyResponsePreconditionerIR::BernsteinTwoLevel) => Some("bernstein_two_level"),
        Some(fullmag_ir::FrequencyResponsePreconditionerIR::BernsteinPoisson) => Some("bernstein_poisson"),
        Some(fullmag_ir::FrequencyResponsePreconditionerIR::BernsteinPoissonRas) => {
            Some("bernstein_poisson_ras")
        }
        Some(fullmag_ir::FrequencyResponsePreconditionerIR::BernsteinPoissonFp32) => {
            Some("bernstein_poisson_fp32")
        }
        _ => None,
    };
    if bernstein_kind.is_some()
        && (!magnetic_p2 || frequencies_hz.values_hz.len() != 1 || !operator.include_demag
            || solver_policy.as_ref().and_then(|policy| policy.method)
                .is_some_and(|method| method != fullmag_ir::FrequencyResponseSolverMethodIR::Auto))
    {
        errors.push(
            format!("{} requires CPU double P2, auto, one frequency and open demagnetization. fallback=none",
                bernstein_kind.unwrap_or_default()),
        );
    }
    if let Some(method) = solver_policy.as_ref().and_then(|policy| policy.method) {
        if matches!(
            method,
            fullmag_ir::FrequencyResponseSolverMethodIR::CpuSparseDirect
                | fullmag_ir::FrequencyResponseSolverMethodIR::FullCoupledFieldSplit
                | fullmag_ir::FrequencyResponseSolverMethodIR::ModalReduced
                | fullmag_ir::FrequencyResponseSolverMethodIR::GpuDeviceKrylov
        ) {
            errors.push(format!(
                "FEM frequency response solver_policy.method={method:?} is not implemented in the native runtime; fallback=none"
            ));
        }
    }
    if !*include_mechanics {
        if problem
            .voronoi_fields
            .iter()
            .any(|spec| !spec.gb_exchange_scale.is_finite() || (spec.gb_exchange_scale - 1.0).abs() > 1.0e-12)
        {
            errors.push(
                "FEM frequency response does not implement Voronoi grain-boundary exchange scaling yet; fallback=none"
                    .to_string(),
            );
        }
        if has_prescribed_zeeman_mask_source(problem) {
            errors.push(
                "FEM frequency response does not implement spatial prescribed_zeeman masks yet; fallback=none"
                    .to_string(),
            );
        }
        if problem.material_parameter_fields.iter().any(|field| {
            matches!(
                field.parameter,
                fullmag_ir::MaterialParameterNameIR::AnisotropyAxis
                    | fullmag_ir::MaterialParameterNameIR::DmiInterfaceNormal
            )
        }) {
            errors.push(
                "FEM frequency response does not implement spatially varying anisotropy_axis or dmi_interface_normal fields yet; fallback=none"
                    .to_string(),
            );
        }
        for mat in &problem.materials {
            if mat
                .exchange_stiffness_perp
                .is_some_and(|v| !v.is_finite() || (v - mat.exchange_stiffness).abs() > 1.0e-30)
                || mat.a_perp_field.is_some()
            {
                errors.push(
                    "FEM frequency response does not implement anisotropic exchange scaling yet; fallback=none"
                        .to_string(),
                );
                break;
            }
        }
    }
    let requested_device = match runtime_device_request(problem) {
        Some("gpu" | "cuda") => fullmag_ir::ExecutionDevice::Gpu,
        Some("cpu") => fullmag_ir::ExecutionDevice::Cpu,
        None | Some("auto") => fullmag_ir::ExecutionDevice::Auto,
        Some(other) => {
            errors.push(format!(
                "FEM frequency response received unsupported runtime device '{other}'; expected auto, cpu, gpu, or cuda"
            ));
            fullmag_ir::ExecutionDevice::Auto
        }
    };
    if problem.backend_policy.execution_precision != ExecutionPrecision::Double {
        errors.push(fem_single_precision_rejection(
            runtime_requests_cuda(problem),
            "FEM frequency response",
        ));
    }
    let has_nonzero_k = !k_sampling
        .as_ref()
        .is_none_or(fullmag_ir::KSamplingIR::is_single_gamma);
    let has_floquet_dynamic_demag = operator.include_demag
        && spin_wave_bc.kind() == fullmag_ir::SpinWaveBoundaryKindIR::Floquet
        && has_nonzero_k;
    if *magnetostatic_bc == fullmag_ir::MagnetostaticBoundaryConditionIR::FloquetAirbox {
        if !operator.include_demag {
            errors.push(
                "magnetostatic_bc=floquet_airbox requires include_demag=true and a Demag energy term"
                    .to_string(),
            );
        }
        if spin_wave_bc.kind() != fullmag_ir::SpinWaveBoundaryKindIR::Floquet {
            errors.push(
                "magnetostatic_bc=floquet_airbox requires spin_wave_bc=floquet for the dynamic magnetization"
                    .to_string(),
            );
        }
        if !has_nonzero_k {
            errors.push("magnetostatic_bc=floquet_airbox requires nonzero k".to_string());
        }
        if has_floquet_dynamic_demag && requested_device != fullmag_ir::ExecutionDevice::Gpu {
            errors.push(
                "magnetostatic_bc=floquet_airbox demag-k operator is not implemented for FEM frequency response; keep demag disabled for the narrow GPU Floquet slice until the coupled delta_m/delta_phi Bloch airbox operator is validated"
                    .to_string(),
            );
        }
    } else if has_floquet_dynamic_demag {
        errors.push(
            "Floquet/Bloch dynamic demag for FEM frequency response requires magnetostatic_bc=floquet_airbox and a validated demag-k operator"
                .to_string(),
        );
    }
    if *magnetostatic_bc == fullmag_ir::MagnetostaticBoundaryConditionIR::PeriodicAirboxK0 {
        if spin_wave_bc.kind() != fullmag_ir::SpinWaveBoundaryKindIR::Periodic {
            errors.push(
                "magnetostatic_bc=periodic_airbox_k0 requires spin_wave_bc=periodic for the dynamic magnetization"
                    .to_string(),
            );
        }
        if has_nonzero_k {
            errors.push("magnetostatic_bc=periodic_airbox_k0 requires k=0".to_string());
        }
    }
    if *magnetostatic_bc == fullmag_ir::MagnetostaticBoundaryConditionIR::OpenAirboxK0 {
        errors.push(
            "magnetostatic_bc=open_airbox_k0 is a modal eigensolve boundary; FEM frequency response does not implement it; fallback=none"
                .to_string(),
        );
    }
    if !errors.is_empty() {
        return Err(PlanError { reasons: errors });
    }

    let use_floquet_airbox_gpu_unavailable_boundary = *magnetostatic_bc
        == fullmag_ir::MagnetostaticBoundaryConditionIR::FloquetAirbox
        && has_floquet_dynamic_demag
        && requested_device == fullmag_ir::ExecutionDevice::Gpu;
    let eigen_proxy_k_sampling = if use_floquet_airbox_gpu_unavailable_boundary
        || (has_nonzero_k
            && spin_wave_bc.kind() != fullmag_ir::SpinWaveBoundaryKindIR::Floquet)
    {
        Some(fullmag_ir::KSamplingIR::Single {
            k_vector: [0.0, 0.0, 0.0],
        })
    } else {
        k_sampling.clone()
    };
    let eigen_proxy_spin_wave_bc = if use_floquet_airbox_gpu_unavailable_boundary {
        fullmag_ir::SpinWaveBoundaryConditionIR::Config(fullmag_ir::SpinWaveBoundaryConfigIR {
            kind: fullmag_ir::SpinWaveBoundaryKindIR::Periodic,
            boundary_pair_id: None,
            pair_ids: spin_wave_bc
                .boundary_pair_ids()
                .into_iter()
                .map(str::to_string)
                .collect(),
            phase_convention: fullmag_ir::PhaseConventionIR::default(),
            surface_anisotropy_ks: None,
            surface_anisotropy_axis: None,
        })
    } else {
        spin_wave_bc.clone()
    };

    let mut eigen_proxy = problem.clone();
    eigen_proxy.study = fullmag_ir::StudyIR::Eigenmodes {
        dynamics: dynamics.clone(),
        operator: operator.clone(),
        count: 1,
        target: fullmag_ir::EigenTargetIR::Lowest,
        equilibrium: equilibrium.clone(),
        k_sampling: eigen_proxy_k_sampling,
        bias_field_sweep: None,
        normalization: fullmag_ir::EigenNormalizationIR::UnitL2,
        damping_policy: *damping_policy,
        spin_wave_bc: eigen_proxy_spin_wave_bc,
        magnetostatic_bc: if use_floquet_airbox_gpu_unavailable_boundary {
            fullmag_ir::MagnetostaticBoundaryConditionIR::Open
        } else {
            *magnetostatic_bc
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

    let eigen_plan = plan_fem_eigen_with_mechanics_proxy(
        &eigen_proxy,
        resolved_backend,
        *include_mechanics,
        magnetic_p2,
        Some(problem),
    )?;
    let BackendPlanIR::FemEigen(mut eigen) = eigen_plan.backend_plan else {
        unreachable!("FEM eigen proxy must produce BackendPlanIR::FemEigen");
    };
    if let Some(kind) = bernstein_kind {
        // All three coupled corrections share one uniform magnetic material.
        if problem.magnets.len() != 1
            && solver_policy.as_ref().and_then(|p| p.preconditioner)
                .is_some_and(fullmag_ir::FrequencyResponsePreconditionerIR::is_bernstein_poisson)
        {
            return Err(PlanError {
                reasons: vec![format!("{kind} requires one uniform magnetic material. fallback=none")],
            });
        }
        if eigen.mesh.quadratic_geometry.is_none()
            || !eigen.enable_exchange
            || !eigen.enable_demag
            || !eigen.demag_realization.is_some_and(|demag| demag.is_poisson())
            || !eigen.mesh.element_markers.contains(&0)
        {
            return Err(PlanError {
                reasons: vec![format!(
                    "{kind} requires mapped tetrahedra, exchange and a shared Poisson airbox. fallback=none"
                )],
            });
        }
    }
    let dg0_material = if eigen.mesh.quadratic_geometry.is_some() && problem.magnets.len() > 1 {
        let data = mapped_rf_material(problem, &eigen.mesh, &eigen.mesh_parts, eigen.material.damping)?;
        if let Some(fields) = eigen.mtj_interfaces.as_ref() {
            let (ms, a) = data.cell_fields(&eigen.mesh, eigen.material.damping)
                .map_err(|why| PlanError { reasons: vec![why] })?;
            if !fields.interlayer_couplings.is_empty() || !fields.exchange_bias_interfaces.is_empty()
                || !fields.interfacial_anisotropies.is_empty() || fields.tunnel_transport.is_some()
                || fields.use_consistent_mass == Some(true)
                || fields.ms_element_field.as_ref() != Some(&ms)
                || fields.a_element_field.as_ref() != Some(&a)
            {
                return Err(PlanError { reasons: vec![
                    "Mapped RF requires identical DG0 coefficients without MTJ couplings. fallback=none".into(),
                ] });
            }
        }
        Some(data)
    } else {
        if eigen.mtj_interfaces.is_some() {
            return Err(PlanError { reasons: vec![
                "FEM frequency response does not implement MTJ interface couplings (IEC/SAF); fallback=none".into(),
            ] });
        }
        None
    };
    if !*include_mechanics {
        if dg0_material.is_none() {
            validate_magnetic_response_material_transfer(&eigen)?;
        }
        let mut post_proxy_errors = Vec::new();
        if eigen.material.dind_field.is_some() || eigen.material.dbulk_field.is_some() {
            post_proxy_errors.push(
                "FEM frequency response does not implement spatially inhomogeneous DMI fields (dind_field / dbulk_field) yet; fallback=none"
                    .to_string(),
            );
        }
        if eigen
            .material
            .uniaxial_anisotropy_k2
            .is_some_and(|v| !v.is_finite() || v.abs() > 1.0e-30)
            || eigen
                .material
                .cubic_anisotropy_kc1
                .is_some_and(|v| !v.is_finite() || v.abs() > 1.0e-30)
            || eigen
                .material
                .cubic_anisotropy_kc2
                .is_some_and(|v| !v.is_finite() || v.abs() > 1.0e-30)
            || eigen
                .material
                .cubic_anisotropy_kc3
                .is_some_and(|v| !v.is_finite() || v.abs() > 1.0e-30)
            || eigen.material.ku_field.is_some()
            || eigen.material.ku2_field.is_some()
            || eigen.material.kc1_field.is_some()
            || eigen.material.kc2_field.is_some()
            || eigen.material.kc3_field.is_some()
        {
            post_proxy_errors.push(
                "FEM frequency response currently implements uniform first-order uniaxial anisotropy (Ku1) only; higher-order, cubic, or spatial anisotropy fields are not supported; fallback=none"
                    .to_string(),
            );
        }
        // Detect conformal shared-node multi-material Ms/Aex jumps cleared by mixed_v3 element lowering.
        let mut distinct_ms = Vec::<f64>::new();
        let mut distinct_aex = Vec::<f64>::new();
        for magnet in &problem.magnets {
            if let Some(mat) = problem
                .materials
                .iter()
                .find(|candidate| candidate.name == magnet.material)
            {
                if !distinct_ms
                    .iter()
                    .any(|&v| (v - mat.saturation_magnetisation).abs() <= 1.0e-12 * v.abs().max(1.0))
                {
                    distinct_ms.push(mat.saturation_magnetisation);
                }
                if !distinct_aex
                    .iter()
                    .any(|&v| (v - mat.exchange_stiffness).abs() <= 1.0e-12 * v.abs().max(1.0e-30))
                {
                    distinct_aex.push(mat.exchange_stiffness);
                }
            }
        }
        if dg0_material.is_none() && ((distinct_ms.len() > 1 && eigen.material.ms_field.is_none())
            || (distinct_aex.len() > 1 && eigen.material.a_field.is_none()))
        {
            post_proxy_errors.push(
                "FEM frequency response does not implement conformal multi-region element-wise Ms/Aex jumps yet; fallback=none"
                    .to_string(),
            );
        }
        if !post_proxy_errors.is_empty() {
            return Err(PlanError {
                reasons: post_proxy_errors,
            });
        }
    }

    let mechanical_plan = if *include_mechanics {
        let lowered = crate::mechanics::lower_fem_v2_mechanics(
            problem,
            &eigen.mesh,
            &eigen.object_segments,
            &eigen.mesh_parts,
            eigen.fe_order,
            true,
        )?;
        apply_fem_stress_free_reference(problem, &mut eigen.material, &lowered)?;
        pack_fem_nodal_anisotropy(problem, &eigen.mesh, &eigen.object_segments, &mut eigen.material, Some(&lowered.delta_kc1_by_object))?;
        lowered.mechanics
    } else {
        None
    };

    let response_spin_wave_bc =
        normalize_frequency_response_gamma_floquet_spin_wave_bc(spin_wave_bc, k_sampling.as_ref());
    let mut response_plan = FemFrequencyResponsePlanIR {
        dg0_material,
        mapped_uniform_handoff_sha256: None,
        mesh_name: eigen.mesh_name,
        mesh_source: eigen.mesh_source,
        mesh: eigen.mesh,
        object_segments: eigen.object_segments,
        mesh_parts: eigen.mesh_parts,
        mesh_build_report: eigen.mesh_build_report,
        domain_mesh_mode: eigen.domain_mesh_mode,
        domain_mesh_workflow_mode: domain_mesh_workflow_mode(problem),
        domain_frame: eigen.domain_frame,
        fe_order: eigen.fe_order,
        hmax: eigen.hmax,
        equilibrium_magnetization: eigen.equilibrium_magnetization,
        material: eigen.material,
        operator: operator.clone(),
        equilibrium: equilibrium.clone(),
        k_sampling: k_sampling.clone(),
        normalization: *normalization,
        damping_policy: *damping_policy,
        spin_wave_bc: response_spin_wave_bc,
        magnetostatic_bc: *magnetostatic_bc,
        excitation: excitation.clone(),
        frequencies_hz: frequencies_hz.clone(),
        solver_policy: solver_policy.clone(),
        enable_exchange: eigen.enable_exchange,
        enable_demag: eigen.enable_demag,
        interfacial_dmi: eigen.interfacial_dmi,
        dmi_interface_normal: eigen.dmi_interface_normal,
        bulk_dmi: eigen.bulk_dmi,
        external_field: eigen.external_field,
        gyromagnetic_ratio: eigen.gyromagnetic_ratio,
        precision: eigen.precision,
        requested_device,
        exchange_bc: eigen.exchange_bc,
        demag_realization: eigen.demag_realization,
        air_box_config: eigen.air_box_config,
        demag_solver_policy: {
            let policy = problem
                .backend_policy
                .discretization_hints
                .as_ref()
                .and_then(|hints| hints.fem.as_ref())
                .and_then(|fem| fem.demag_solver_policy.clone());
            if let Some(ref p) = policy {
                let strategy = p.gpu_strategy.trim().to_ascii_lowercase();
                if !matches!(strategy.as_str(), "auto" | "cg_amg" | "cudss") {
                    return Err(PlanError {
                        reasons: vec![format!(
                            "fem.demag_solver_policy.gpu_strategy must be one of 'auto', 'cg_amg', or 'cudss'; got '{}'",
                            p.gpu_strategy
                        )],
                    });
                }
            }
            policy
        },
        periodic_constraint_sets: Vec::new(),
        equilibrium_provenance: frequency_response_equilibrium_provenance(problem)?,
        include_mechanics: *include_mechanics,
        mechanical_plan,
        equilibrium_mechanics: certified_equilibrium_mechanics,
        mechanical_damping_policy: *mechanical_damping_policy,
    };
    response_plan.periodic_constraint_sets =
        frequency_response_periodic_constraint_sets(&response_plan);

    if let Some(reason) = fem_frequency_response_production_slice_rejection_reason(&response_plan) {
        return Err(PlanError {
            reasons: vec![format!(
                "FEM frequency response is currently executable only for the native MFEM production CPU/GPU supported frequency-domain slices: {reason}"
            )],
        });
    }

    let mut provenance_notes = eigen_plan.provenance.notes;
    provenance_notes.push(format!(
        "study: frequency_response operator={:?} frequencies={} normalization={:?} damping_policy={:?}",
        response_plan.operator.kind,
        response_plan.frequencies_hz.values_hz.len(),
        response_plan.normalization,
        response_plan.damping_policy
    ));
    if let Some(data) = &response_plan.dg0_material {
        provenance_notes.push(format!(
            "Mapped FEM CPU RF DG0 assembly only. Material identity {}. Solve requires qualified equilibrium and driven-response validation. fallback=none",
            data.material_fingerprint,
        ));
    }
    provenance_notes.push(
        "FEM frequency response plans to the native frequency-domain family; execution remains gated by native driven-solver availability"
            .to_string(),
    );

    Ok(ExecutionPlanIR {
        common: CommonPlanMeta {
            ir_version: IR_VERSION.to_string(),
            requested_backend: problem.backend_policy.requested_backend,
            resolved_backend,
            execution_mode: problem.validation_profile.execution_mode,
            material_field_plans: eigen_plan.common.material_field_plans,
        },
        backend_plan: BackendPlanIR::FemFrequencyResponse(response_plan),
        output_plan: OutputPlanIR {
            outputs: sampling.outputs.clone(),
        },
        provenance: ProvenancePlanIR {
            notes: provenance_notes,
            ..Default::default()
        },
    })
}

fn fem_frequency_response_production_slice_rejection_reason(
    plan: &FemFrequencyResponsePlanIR,
) -> Option<&'static str> {
    if !plan.include_mechanics {
        if let Err(reason) = plan.uniaxial_response_ms() {
            return Some(reason);
        }
    }
    if plan.magnetostatic_bc == fullmag_ir::MagnetostaticBoundaryConditionIR::FloquetAirbox {
        if plan.requested_device != fullmag_ir::ExecutionDevice::Gpu {
            return Some(
                "magnetostatic_bc=floquet_airbox demag-k is currently allowed only for explicit production GPU requests that publish native unavailable artifacts",
            );
        }
        if plan.domain_mesh_mode != fullmag_ir::FemDomainMeshModeIR::SharedDomainMeshWithAir {
            return Some("magnetostatic_bc=floquet_airbox requires a shared-domain airbox mesh");
        }
        if !plan.enable_demag || plan.demag_realization.is_none() {
            return Some(
                "magnetostatic_bc=floquet_airbox requires include_demag=true and a Demag energy term",
            );
        }
        if plan.spin_wave_bc.kind() != fullmag_ir::SpinWaveBoundaryKindIR::Floquet {
            return Some(
                "magnetostatic_bc=floquet_airbox requires spin_wave_bc=floquet for the dynamic magnetization",
            );
        }
        if plan
            .k_sampling
            .as_ref()
            .is_none_or(fullmag_ir::KSamplingIR::is_single_gamma)
        {
            return Some("magnetostatic_bc=floquet_airbox requires nonzero k");
        }
        if !plan.periodic_constraint_sets.iter().any(|constraint| {
            constraint.unknown_family == fullmag_ir::PeriodicUnknownFamilyIR::MagnetizationDynamic
                && constraint.domain_scope == fullmag_ir::PeriodicDomainScopeIR::MagneticDomain
                && matches!(
                    constraint.phase_policy,
                    fullmag_ir::PeriodicPhasePolicyIR::BlochPhase { .. }
                )
        }) {
            return Some("magnetostatic_bc=floquet_airbox requires a delta_m Bloch constraint set");
        }
        if !plan.periodic_constraint_sets.iter().any(|constraint| {
            constraint.unknown_family
                == fullmag_ir::PeriodicUnknownFamilyIR::MagnetostaticPotentialDynamic
                && constraint.domain_scope
                    == fullmag_ir::PeriodicDomainScopeIR::MagnetostaticDomainWithAir
                && matches!(
                    constraint.phase_policy,
                    fullmag_ir::PeriodicPhasePolicyIR::BlochPhase { .. }
                )
        }) {
            return Some(
                "magnetostatic_bc=floquet_airbox requires a delta_phi Bloch constraint set",
            );
        }
        return None;
    }
    if plan.magnetostatic_bc == fullmag_ir::MagnetostaticBoundaryConditionIR::PeriodicAirboxK0 {
        if plan.domain_mesh_mode != fullmag_ir::FemDomainMeshModeIR::SharedDomainMeshWithAir {
            return Some(
                "magnetostatic_bc=periodic_airbox_k0 requires a shared-domain airbox mesh",
            );
        }
        if !plan.enable_demag || plan.demag_realization.is_none() {
            return Some(
                "magnetostatic_bc=periodic_airbox_k0 requires include_demag=true and a Demag energy term",
            );
        }
        if plan.spin_wave_bc.kind() != fullmag_ir::SpinWaveBoundaryKindIR::Periodic {
            return Some(
                "magnetostatic_bc=periodic_airbox_k0 requires spin_wave_bc=periodic for the dynamic magnetization",
            );
        }
        if !plan
            .k_sampling
            .as_ref()
            .is_none_or(fullmag_ir::KSamplingIR::is_single_gamma)
        {
            return Some("magnetostatic_bc=periodic_airbox_k0 requires k=0");
        }
        if !plan.periodic_constraint_sets.iter().any(|constraint| {
            constraint.unknown_family == fullmag_ir::PeriodicUnknownFamilyIR::MagnetizationDynamic
                && constraint.domain_scope == fullmag_ir::PeriodicDomainScopeIR::MagneticDomain
        }) {
            return Some(
                "magnetostatic_bc=periodic_airbox_k0 requires a delta_m periodic constraint set",
            );
        }
        if !plan.periodic_constraint_sets.iter().any(|constraint| {
            constraint.unknown_family
                == fullmag_ir::PeriodicUnknownFamilyIR::MagnetostaticPotentialDynamic
                && constraint.domain_scope
                    == fullmag_ir::PeriodicDomainScopeIR::MagnetostaticDomainWithAir
        }) {
            return Some(
                "magnetostatic_bc=periodic_airbox_k0 requires a delta_phi periodic constraint set",
            );
        }
        return None;
    }
    if plan.domain_mesh_mode != fullmag_ir::FemDomainMeshModeIR::MergedMagneticMesh
        && plan.domain_mesh_mode != fullmag_ir::FemDomainMeshModeIR::SharedDomainMeshWithAir
    {
        return Some(
            "frequency-response dynamic demag requires a magnetic-body or shared-domain airbox mesh",
        );
    }
    if plan.enable_demag != plan.demag_realization.is_some() {
        return Some(
            "frequency-response dynamic demag requires include_demag=true and a resolved Demag energy term",
        );
    }
    match plan.spin_wave_bc.kind() {
        fullmag_ir::SpinWaveBoundaryKindIR::Free => {
            if !plan
                .k_sampling
                .as_ref()
                .is_none_or(fullmag_ir::KSamplingIR::is_single_gamma)
            {
                return Some(
                    "nonzero-k Floquet/Bloch driven response requires spin_wave_bc=floquet",
                );
            }
        }
        fullmag_ir::SpinWaveBoundaryKindIR::Periodic => {
            if !plan
                .k_sampling
                .as_ref()
                .is_none_or(fullmag_ir::KSamplingIR::is_single_gamma)
            {
                return Some(
                    "nonzero-k Floquet/Bloch driven response requires spin_wave_bc=floquet",
                );
            }
            if plan.mesh.periodic_node_pairs.is_empty() {
                return Some(
                    "static periodic driven response requires mesh.periodic_node_pairs metadata",
                );
            }
        }
        fullmag_ir::SpinWaveBoundaryKindIR::Floquet => {
            if plan.mesh.periodic_boundary_pairs.is_empty() {
                return Some(
                    "nonzero-k Floquet/Bloch driven response requires mesh.periodic_boundary_pairs metadata with translations",
                );
            }
            if plan.mesh.periodic_node_pairs.is_empty() {
                return Some(
                    "nonzero-k Floquet/Bloch driven response requires mesh.periodic_node_pairs metadata",
                );
            }
            if plan.mesh.periodic_boundary_pairs.iter().any(|pair| {
                pair.translation
                    .is_none_or(|translation| !translation.iter().all(|value| value.is_finite()))
            }) {
                return Some(
                    "nonzero-k Floquet/Bloch driven response requires finite periodic boundary pair translations",
                );
            }
        }
        _ => {
            return Some(
                "the requested spin-wave boundary condition is not enforced by the driven response operator",
            );
        }
    }
    None
}

fn normalize_frequency_response_gamma_floquet_spin_wave_bc(
    spin_wave_bc: &fullmag_ir::SpinWaveBoundaryConditionIR,
    k_sampling: Option<&fullmag_ir::KSamplingIR>,
) -> fullmag_ir::SpinWaveBoundaryConditionIR {
    if spin_wave_bc.kind() != fullmag_ir::SpinWaveBoundaryKindIR::Floquet
        || !k_sampling.is_none_or(fullmag_ir::KSamplingIR::is_single_gamma)
    {
        return spin_wave_bc.clone();
    }
    match spin_wave_bc {
        fullmag_ir::SpinWaveBoundaryConditionIR::Legacy(_) => {
            fullmag_ir::SpinWaveBoundaryConditionIR::Legacy(
                fullmag_ir::SpinWaveBoundaryKindIR::Periodic,
            )
        }
        fullmag_ir::SpinWaveBoundaryConditionIR::Config(config) => {
            let mut normalized = config.clone();
            normalized.kind = fullmag_ir::SpinWaveBoundaryKindIR::Periodic;
            fullmag_ir::SpinWaveBoundaryConditionIR::Config(normalized)
        }
    }
}

pub(crate) fn frequency_response_periodic_constraint_sets(
    plan: &FemFrequencyResponsePlanIR,
) -> Vec<fullmag_ir::PeriodicConstraintSetIR> {
    let mut constraint_sets = Vec::new();
    if plan.spin_wave_bc.kind() == fullmag_ir::SpinWaveBoundaryKindIR::Periodic {
        let pair_ids = selected_frequency_response_periodic_pair_ids(plan);
        if !pair_ids.is_empty() {
            constraint_sets.push(fullmag_ir::PeriodicConstraintSetIR {
                unknown_family: fullmag_ir::PeriodicUnknownFamilyIR::MagnetizationDynamic,
                domain_scope: fullmag_ir::PeriodicDomainScopeIR::MagneticDomain,
                pair_ids,
                phase_policy: fullmag_ir::PeriodicPhasePolicyIR::ZeroPhase,
                phase_loop_diagnostics: None,
            });
        }
    }
    if plan.spin_wave_bc.kind() == fullmag_ir::SpinWaveBoundaryKindIR::Floquet {
        let pair_ids = selected_frequency_response_periodic_pair_ids(plan);
        if !pair_ids.is_empty() {
            if let Some(k_vector_rad_per_m) =
                frequency_response_single_k_vector_rad_per_m(plan.k_sampling.as_ref())
            {
                let phase_loop_diagnostics =
                    frequency_response_phase_loop_diagnostics(plan, &pair_ids, k_vector_rad_per_m);
                let phase_policy = fullmag_ir::PeriodicPhasePolicyIR::BlochPhase {
                    phase_convention: plan.spin_wave_bc.phase_convention(),
                    k_vector_rad_per_m,
                    real_imag_mixing: true,
                };
                constraint_sets.push(fullmag_ir::PeriodicConstraintSetIR {
                    unknown_family: fullmag_ir::PeriodicUnknownFamilyIR::MagnetizationDynamic,
                    domain_scope: fullmag_ir::PeriodicDomainScopeIR::MagneticDomain,
                    pair_ids: pair_ids.clone(),
                    phase_policy: phase_policy.clone(),
                    phase_loop_diagnostics: phase_loop_diagnostics.clone(),
                });
                if plan.magnetostatic_bc
                    == fullmag_ir::MagnetostaticBoundaryConditionIR::FloquetAirbox
                {
                    constraint_sets.push(fullmag_ir::PeriodicConstraintSetIR {
                        unknown_family:
                            fullmag_ir::PeriodicUnknownFamilyIR::MagnetostaticPotentialDynamic,
                        domain_scope: fullmag_ir::PeriodicDomainScopeIR::MagnetostaticDomainWithAir,
                        pair_ids,
                        phase_policy,
                        phase_loop_diagnostics,
                    });
                }
            }
        }
    }
    if plan.magnetostatic_bc == fullmag_ir::MagnetostaticBoundaryConditionIR::PeriodicAirboxK0 {
        let pair_ids = selected_frequency_response_periodic_pair_ids(plan);
        if !pair_ids.is_empty() {
            constraint_sets.push(fullmag_ir::PeriodicConstraintSetIR {
                unknown_family: fullmag_ir::PeriodicUnknownFamilyIR::MagnetostaticPotentialDynamic,
                domain_scope: fullmag_ir::PeriodicDomainScopeIR::MagnetostaticDomainWithAir,
                pair_ids,
                phase_policy: fullmag_ir::PeriodicPhasePolicyIR::ZeroPhase,
                phase_loop_diagnostics: None,
            });
        }
    }
    constraint_sets
}

fn frequency_response_phase_loop_diagnostics(
    plan: &FemFrequencyResponsePlanIR,
    pair_ids: &[String],
    k_vector_rad_per_m: [f64; 3],
) -> Option<fullmag_ir::PeriodicPhaseLoopDiagnosticsIR> {
    let translations = pair_ids
        .iter()
        .filter_map(|pair_id| {
            plan.mesh
                .periodic_boundary_pairs
                .iter()
                .find(|pair| pair.pair_id == *pair_id)
                .and_then(|pair| pair.translation)
        })
        .filter(|translation| translation.iter().all(|value| value.is_finite()))
        .collect::<Vec<_>>();
    if translations.len() < 2 {
        return None;
    }

    let mut checked_loop_count = 0_u64;
    let mut max_phase_loop_residual_rad = 0.0_f64;
    for first in 0..translations.len() {
        for second in (first + 1)..translations.len() {
            let phase_first_then_second =
                bloch_phase_angle_rad(k_vector_rad_per_m, translations[first])
                    + bloch_phase_angle_rad(k_vector_rad_per_m, translations[second]);
            let phase_second_then_first =
                bloch_phase_angle_rad(k_vector_rad_per_m, translations[second])
                    + bloch_phase_angle_rad(k_vector_rad_per_m, translations[first]);
            let residual =
                canonical_phase_residual_rad(phase_first_then_second - phase_second_then_first);
            max_phase_loop_residual_rad = max_phase_loop_residual_rad.max(residual.abs());
            checked_loop_count += 1;
        }
    }

    Some(fullmag_ir::PeriodicPhaseLoopDiagnosticsIR {
        checked_loop_count,
        max_phase_loop_residual_rad,
    })
}

fn bloch_phase_angle_rad(k_vector_rad_per_m: [f64; 3], translation_m: [f64; 3]) -> f64 {
    -k_vector_rad_per_m[0] * translation_m[0]
        - k_vector_rad_per_m[1] * translation_m[1]
        - k_vector_rad_per_m[2] * translation_m[2]
}

fn canonical_phase_residual_rad(phase_rad: f64) -> f64 {
    let two_pi = 2.0 * std::f64::consts::PI;
    let mut value = (phase_rad + std::f64::consts::PI).rem_euclid(two_pi) - std::f64::consts::PI;
    if value <= -std::f64::consts::PI {
        value += two_pi;
    }
    value
}

fn frequency_response_single_k_vector_rad_per_m(
    k_sampling: Option<&fullmag_ir::KSamplingIR>,
) -> Option<[f64; 3]> {
    match k_sampling {
        None => Some([0.0, 0.0, 0.0]),
        Some(fullmag_ir::KSamplingIR::Single { k_vector }) => Some(*k_vector),
        Some(fullmag_ir::KSamplingIR::Path { .. }) => None,
    }
}

fn selected_frequency_response_periodic_pair_ids(plan: &FemFrequencyResponsePlanIR) -> Vec<String> {
    let requested_pair_ids = plan.spin_wave_bc.boundary_pair_ids();
    if requested_pair_ids.is_empty() {
        plan.mesh
            .periodic_boundary_pairs
            .iter()
            .map(|pair| pair.pair_id.clone())
            .collect()
    } else {
        requested_pair_ids.into_iter().map(str::to_string).collect()
    }
}
